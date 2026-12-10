use std::{
    collections::BTreeMap,
    sync::{Arc, Condvar, Mutex, mpsc},
    time::{Duration, Instant},
};

use mc_bamboo_command::SuggestionList;
use mc_bamboo_plugin::{SuggestionInput, abi};

use super::Session;
use crate::inbound::PlayerId;

const TIMEOUT: Duration = Duration::from_millis(250);

pub(crate) struct Request {
    pub plugin: usize,
    pub player: PlayerId,
    pub transaction: i32,
    pub input: SuggestionInput,
    pub providers: Vec<(usize, usize, Vec<mc_bamboo_plugin::Argument>)>,
    pub list: SuggestionList,
}

struct Job {
    request: Request,
    serial: u64,
    deadline: Instant,
}

pub(crate) struct Reply {
    pub player: PlayerId,
    pub uuid: abi::Uuid,
    pub transaction: i32,
    pub list: SuggestionList,
    serial: u64,
    finished: Instant,
}

#[derive(Default)]
struct Queue {
    pending: BTreeMap<PlayerId, Job>,
    stop: bool,
}

type Shared = Arc<(Mutex<Queue>, Condvar)>;

struct Worker(Shared);

impl Worker {
    fn spawn(
        plugin: usize,
        session: Arc<Session>,
        sender: mpsc::Sender<Reply>,
    ) -> std::io::Result<Self> {
        let queue = Shared::default();
        let receiving = queue.clone();
        std::thread::Builder::new()
            .name(format!(
                "bamboo-suggestions-{}",
                session.hooks.plugins()[plugin].id()
            ))
            .spawn(move || run(receiving, session, sender))?;
        Ok(Self(queue))
    }

    fn submit(&self, job: Job) {
        let (queue, wake) = &*self.0;
        queue
            .lock()
            .unwrap()
            .pending
            .insert(job.request.player, job);
        wake.notify_one();
    }

    fn forget(&self, player: PlayerId) {
        self.0.0.lock().unwrap().pending.remove(&player);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let (queue, wake) = &*self.0;
        let mut queue = queue.lock().unwrap();
        queue.stop = true;
        queue.pending.clear();
        wake.notify_one();
    }
}

fn next(queue: &Shared) -> Option<Job> {
    let (queue, wake) = &**queue;
    let mut state = queue.lock().unwrap();
    loop {
        if state.stop {
            return None;
        }
        if let Some((&player, _)) = state.pending.iter().min_by_key(|(_, job)| job.serial) {
            return state.pending.remove(&player);
        }
        state = wake.wait(state).unwrap();
    }
}

fn run(queue: Shared, session: Arc<Session>, sender: mpsc::Sender<Reply>) {
    while let Some(job) = next(&queue) {
        let Request {
            player,
            transaction,
            mut input,
            providers,
            mut list,
            ..
        } = job.request;
        for (tree, node, args) in providers {
            if Instant::now() >= job.deadline {
                break;
            }
            input.arguments = args;
            let mut values = Vec::new();
            session.hooks.suggest(tree, node, &input, &mut values);
            list.values.extend(values);
        }
        list.values
            .sort_unstable_by_key(|value| value.to_lowercase());
        list.values.dedup();
        let reply = Reply {
            player,
            uuid: input.uuid,
            transaction,
            list,
            serial: job.serial,
            finished: Instant::now(),
        };
        if sender.send(reply).is_err() {
            break;
        }
    }
}

struct Latest {
    plugin: usize,
    serial: u64,
    deadline: Instant,
}

pub(crate) struct Suggestions {
    workers: BTreeMap<usize, Worker>,
    latest: BTreeMap<PlayerId, Latest>,
    serial: u64,
    tx: mpsc::Sender<Reply>,
    rx: mpsc::Receiver<Reply>,
}

impl Default for Suggestions {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            workers: BTreeMap::new(),
            latest: BTreeMap::new(),
            serial: 0,
            tx,
            rx,
        }
    }
}

impl Suggestions {
    pub(crate) fn forget(&mut self, player: PlayerId) {
        if let Some(old) = self.latest.remove(&player)
            && let Some(worker) = self.workers.get(&old.plugin)
        {
            worker.forget(player);
        }
    }

    pub(crate) fn submit(&mut self, session: &Arc<Session>, request: Request) {
        if session.hooks.plugins()[request.plugin].disabled() {
            return;
        }
        let plugin = request.plugin;
        let player = request.player;
        let worker = match self.workers.entry(plugin) {
            std::collections::btree_map::Entry::Occupied(worker) => worker.into_mut(),
            std::collections::btree_map::Entry::Vacant(slot) => {
                let worker = match Worker::spawn(plugin, session.clone(), self.tx.clone()) {
                    Ok(worker) => worker,
                    Err(error) => {
                        tracing::warn!(plugin = session.hooks.plugins()[plugin].id(), %error, "could not start suggestion thread");
                        return;
                    }
                };
                slot.insert(worker)
            }
        };
        self.serial = self.serial.wrapping_add(1);
        let deadline = Instant::now() + TIMEOUT;
        self.latest.insert(
            player,
            Latest {
                plugin,
                serial: self.serial,
                deadline,
            },
        );
        worker.submit(Job {
            request,
            serial: self.serial,
            deadline,
        });
    }

    pub(crate) fn poll(&mut self, session: &Session) -> Vec<Reply> {
        let mut ready = Vec::new();
        for reply in self.rx.try_iter() {
            if self.latest.get(&reply.player).is_some_and(|latest| {
                latest.serial == reply.serial && reply.finished < latest.deadline
            }) {
                self.latest.remove(&reply.player);
                ready.push(reply);
            }
        }
        let now = Instant::now();
        self.latest.retain(|&player, latest| {
            if now < latest.deadline {
                return true;
            }
            if let Some(worker) = self.workers.get(&latest.plugin) {
                worker.forget(player);
            }
            tracing::warn!(
                plugin = session.hooks.plugins()[latest.plugin].id(),
                player = player.0,
                "plugin command suggestions expired"
            );
            false
        });
        ready
    }
}
