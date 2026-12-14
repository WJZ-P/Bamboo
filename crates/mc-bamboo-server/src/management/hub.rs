//! 主控只投递消息。网络任务维护连接层设置和广播队列。
//! The master only posts events. Connection settings and broadcasts live on the network side.

use super::ManagementConfig;
use crate::{ServerConfig, server::Shared};
use mc_bamboo_game::{
    Inbound,
    management::{Event, NetworkSettings, Request, Response, Service, notification},
};
use serde_json::Value;
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    time::{Instant, sleep_until},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

pub(crate) struct Hub {
    pub(super) bound: std::sync::Mutex<Option<super::Bound>>,
    config: watch::Sender<ServerConfig>,
    events: OnceLock<mpsc::UnboundedSender<Event>>,
    notices: broadcast::Sender<Arc<str>>,
    login: tokio::sync::Notify,
    pub(crate) ready: CancellationToken,
}

impl Shared {
    pub(crate) fn current<T>(&self, read: impl FnOnce(&ServerConfig) -> T) -> T {
        match &self.management {
            Some(hub) => read(&hub.config.borrow()),
            None => read(&self.config),
        }
    }
}

impl Hub {
    pub(crate) fn new(config: &ServerConfig, bound: super::Bound) -> Self {
        Self {
            bound: std::sync::Mutex::new(Some(bound)),
            config: watch::channel(config.clone()).0,
            events: OnceLock::new(),
            notices: broadcast::channel(256).0,
            login: tokio::sync::Notify::new(),
            ready: CancellationToken::new(),
        }
    }

    pub(super) fn ready(&self) -> bool {
        self.ready.is_cancelled()
    }

    pub(crate) fn service(&self) -> Service {
        self.ready.cancel();
        let config = self.config.borrow();
        let network = NetworkSettings {
            motd: config.motd.clone(),
            max_players: config.max_players.min(i32::MAX as u32) as i32,
            transfers: config.accepts_transfers,
            replies: config.enable_status,
            hide_players: config.hide_online_players,
            heartbeat: config.management.as_ref().map_or(0, |v| v.heartbeat),
        };
        let events = self.events.get().cloned();
        Service::new(network, move |event| {
            if let Some(sender) = &events {
                let _ = sender.send(event);
            }
        })
    }

    pub(crate) fn activity(&self) {
        self.login.notify_one();
    }

    pub(super) fn subscribe(&self) -> broadcast::Receiver<Arc<str>> {
        self.notices.subscribe()
    }

    fn broadcast(&self, event: Value) {
        if self.notices.receiver_count() > 0 {
            let _ = self.notices.send(Arc::from(event.to_string()));
        }
    }

    pub(super) fn start(
        self: &Arc<Self>,
        shared: &Arc<Shared>,
        cfg: &ManagementConfig,
        tasks: &TaskTracker,
        stop: CancellationToken,
    ) {
        let (tx, mut events) = mpsc::unbounded_channel();
        let _ = self.events.set(tx);
        let hub = self.clone();
        let shared = shared.clone();
        let mut seconds = cfg.heartbeat;
        tasks.spawn(async move{
            let mut next=heartbeat(seconds);
            let mut activity=None;
            let mut earliest=Instant::now();
            loop{
                tokio::select!{
                    biased;
                    event=events.recv()=>match event {
                        Some(Event::Settings(net))=>{
                            if seconds!=net.heartbeat{ seconds=net.heartbeat;next=heartbeat(seconds); }
                            hub.config.send_modify(|c|{
                                c.motd=net.motd;
                                c.max_players=net.max_players.max(0) as u32;
                                c.accepts_transfers=net.transfers;
                                c.enable_status=net.replies;
                                c.hide_online_players=net.hide_players;
                            });
                            shared.invalidate_status();
                        }
                        Some(Event::Notification(value))=>hub.broadcast(value),
                        None=>return,
                    },
                    ()=stop.cancelled()=>return,
                    ()=hub.login.notified()=>activity=Some(earliest),
                    ()=until(activity)=>{
                        activity=None;
                        earliest=Instant::now()+Duration::from_secs(30);
                        hub.broadcast(notification("server/activity",None));
                    }
                    ()=until(next)=>{
                        next=heartbeat(seconds);
                        if hub.ready() && hub.notices.receiver_count()>0 {
                            let sender=hub.events.get().cloned();
                            let _=shared.inbox.send(Inbound::Management(Box::new(Request{
                                method:"server/status",argument:Value::Null,
                                reply:Box::new(move |response|{
                                    if let (Some(sender),Ok(status))=(sender,response){
                                        let _=sender.send(Event::Notification(notification("server/status",Some(status))));
                                    }
                                }),
                            })));
                        }
                    }
                }
            }
        });
    }
}

async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(t) => sleep_until(t).await,
        None => std::future::pending().await,
    }
}

fn heartbeat(seconds: i32) -> Option<Instant> {
    (seconds > 0).then(|| Instant::now() + Duration::from_secs(seconds as u64))
}

pub(super) async fn invoke(shared: &Shared, method: &'static str, argument: Value) -> Response {
    let (tx, rx) = oneshot::channel();
    let request = Request {
        method,
        argument,
        reply: Box::new(move |response| {
            let _ = tx.send(response);
        }),
    };
    shared
        .inbox
        .send(Inbound::Management(Box::new(request)))
        .map_err(|_| "Server stopped")?;
    rx.await.map_err(|_| "Server stopped")?
}
