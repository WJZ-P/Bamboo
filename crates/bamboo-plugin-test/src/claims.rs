//! 静态链接的插件在一个进程里只有一份实例，同一时间只能进一个世界。这里记着谁在用：别的线程
//! 在用就排队，自己这条线程已经占着就报错。
//!
//! A statically linked plugin has one instance per process and can be in one world at a time.
//! This keeps track of who has it: another thread's use is waited for, this thread's own use is
//! an error.

use std::{
    collections::HashMap,
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, ThreadId},
    time::{Duration, Instant},
};

/// 等别的测试这么久还没轮到，先说一声。 / Say something after waiting this long.
const NOTICE: Duration = Duration::from_secs(60);
/// 等到这时候就不等了。 / Give up after this long.
const LIMIT: Duration = Duration::from_secs(600);

/// 占用的东西：描述符的地址，或者插件 id（日志按它分到世界）。
/// What is claimed: a descriptor address, or a plugin id because logs are told apart by it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    Instance(usize),
    Id(String),
}

struct Holder {
    claim: u64,
    thread: ThreadId,
    test: String,
    /// 世界卡死或者崩了，永远不会还。 / Its world hung or crashed, so it never comes back.
    stuck: bool,
}

#[derive(Default)]
struct Claims {
    next: u64,
    held: HashMap<Key, Holder>,
    waiting: HashMap<ThreadId, Vec<Key>>,
}

static CLAIMS: Mutex<Option<Claims>> = Mutex::new(None);
static RETURNED: Condvar = Condvar::new();

fn claims() -> MutexGuard<'static, Option<Claims>> {
    let mut claims = CLAIMS.lock().unwrap_or_else(PoisonError::into_inner);
    claims.get_or_insert_default();
    claims
}

/// 一个世界占着的插件，析构时归还。 / The plugins one world has, returned on drop.
#[derive(Debug)]
pub(crate) struct Claim(u64);

impl Claims {
    /// 占着其中任何一个的人。 / Whoever holds any of them.
    fn holder(&self, keys: &[Key]) -> Option<&Holder> {
        keys.iter().find_map(|key| self.held.get(key))
    }

    /// 从占着它的线程一路问下去，会不会又等回 `me`。
    /// Whether following holders and what they wait for leads back to `me`.
    fn waits_for(&self, keys: &[Key], me: ThreadId) -> bool {
        let mut thread = match self.holder(keys) {
            Some(holder) => holder.thread,
            None => return false,
        };
        for _ in 0..=self.waiting.len() {
            if thread == me {
                return true;
            }
            let Some(next) = self.waiting.get(&thread).and_then(|keys| self.holder(keys)) else {
                return false;
            };
            thread = next.thread;
        }
        false
    }
}

/// 一次占齐；`names` 是报错时用的插件名。 / Claim all at once; `names` is for messages.
pub(crate) fn take(keys: Vec<Key>, names: &str) -> Result<Claim, String> {
    take_within(keys, names, LIMIT)
}

fn take_within(keys: Vec<Key>, names: &str, limit: Duration) -> Result<Claim, String> {
    let me = thread::current();
    let test = me.name().unwrap_or("an unnamed thread").to_owned();
    let begun = Instant::now();
    let mut told = false;
    let mut guard = claims();
    let result = loop {
        let claims = guard.as_mut().expect("just filled");
        let Some(holder) = claims.holder(&keys) else {
            claims.next += 1;
            let claim = claims.next;
            for key in keys {
                claims.held.insert(
                    key,
                    Holder {
                        claim,
                        thread: me.id(),
                        test: test.clone(),
                        stuck: false,
                    },
                );
            }
            break Ok(Claim(claim));
        };
        let owner = holder.test.clone();
        if holder.stuck {
            break Err(format!(
                "{names}: the world of `{owner}` hung or crashed with this plugin still in it, so no \
                 other world in this process can have it. Fix that test first"
            ));
        }
        if holder.thread == me.id() {
            break Err(format!(
                "{names} is already in another world opened by this test. A linked plugin has one \
                 instance per process: drop the first world before opening the second, or use \
                 `World::restart`"
            ));
        }
        if claims.waits_for(&keys, me.id()) {
            break Err(format!(
                "{names} is in a world of `{owner}`, which in turn waits for a plugin this test \
                 holds. Open worlds that need several plugins with one builder"
            ));
        }
        if begun.elapsed() >= limit {
            break Err(format!(
                "{names} has been in a world of `{owner}` for {} s; giving up",
                limit.as_secs()
            ));
        }
        if !told && begun.elapsed() >= NOTICE {
            told = true;
            println!("still waiting for {names}, which `{owner}` is using");
        }
        claims.waiting.insert(me.id(), keys.clone());
        let step = Duration::from_secs(1).min(limit);
        guard = RETURNED
            .wait_timeout(guard, step)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    };
    if let Some(claims) = guard.as_mut() {
        claims.waiting.remove(&me.id());
    }
    result
}

impl Claim {
    /// 世界卡死或者崩了，插件没有停用，再也还不回来。
    /// The world hung or crashed with its plugins still enabled; they never come back.
    pub(crate) fn abandon(self) {
        if let Some(claims) = claims().as_mut() {
            for holder in claims.held.values_mut().filter(|h| h.claim == self.0) {
                holder.stuck = true;
            }
        }
        RETURNED.notify_all();
        std::mem::forget(self);
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Some(claims) = claims().as_mut() {
            claims.held.retain(|_, holder| holder.claim != self.0);
        }
        RETURNED.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn key(name: &str) -> Vec<Key> {
        vec![Key::Id(format!("claims-test-{name}"))]
    }

    #[test]
    fn the_same_thread_is_refused_and_another_one_queues() {
        let first = take(key("queue"), "queue").unwrap();
        let error = take(key("queue"), "queue").unwrap_err();
        assert!(
            error.contains("already in another world opened by this test"),
            "{error}"
        );
        let (entered, order) = mpsc::channel();
        thread::scope(|scope| {
            let sender = entered.clone();
            scope.spawn(move || {
                let _claim = take(key("queue"), "queue").unwrap();
                sender.send("second").unwrap();
            });
            while !claims()
                .as_ref()
                .unwrap()
                .waiting
                .values()
                .any(|keys| *keys == key("queue"))
            {
                thread::yield_now();
            }
            entered.send("first done").unwrap();
            drop(first);
        });
        assert_eq!(
            order.try_iter().collect::<Vec<_>>(),
            ["first done", "second"]
        );
    }

    #[test]
    fn waiting_in_a_circle_is_an_error_instead_of_a_hang() {
        let mine = take(key("a"), "a").unwrap();
        let (ready, go) = mpsc::channel();
        thread::scope(|scope| {
            let other = scope.spawn(move || {
                let _theirs = take(key("b"), "b").unwrap();
                ready.send(()).unwrap();
                take(key("a"), "a").map(drop)
            });
            go.recv().unwrap();
            while !claims()
                .as_ref()
                .unwrap()
                .waiting
                .values()
                .any(|keys| *keys == key("a"))
            {
                thread::yield_now();
            }
            let error = take(key("b"), "b").unwrap_err();
            assert!(error.contains("in turn waits for"), "{error}");
            drop(mine);
            other.join().unwrap().unwrap();
        });
    }

    #[test]
    fn stuck_and_slow_holders_are_named() {
        let claim = take(key("stuck"), "stuck").unwrap();
        thread::scope(|scope| {
            let waited = scope.spawn(|| take_within(key("stuck"), "stuck", Duration::ZERO));
            let error = waited.join().unwrap().unwrap_err();
            assert!(
                error.contains("stuck_and_slow_holders_are_named"),
                "{error}"
            );
        });
        claim.abandon();
        let error = take(key("stuck"), "stuck").unwrap_err();
        assert!(error.contains("hung or crashed"), "{error}");
    }
}
