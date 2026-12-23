//! 实况：玩家在哪、各个岛忙不忙。只在有窗口正在看的时候才采，没人看时一点不花。
//!
//! 窗口每 10 秒说一声自己在看什么，15 秒没说就当走了，标签页崩了、手机切后台都不用善后。
//!
//! Live data: where players are and how busy each island is. It is only gathered while some
//! window is looking, and costs nothing otherwise.
//!
//! A window renews what it looks at every ten seconds and is forgotten after fifteen, so a
//! crashed tab or a phone in the background needs no cleanup.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use mc_bamboo_server::ServerHandle;
use serde::Deserialize;
use tokio::sync::Notify;

use crate::{backend::Backend, host::AppHandle};

const LEASE: Duration = Duration::from_secs(15);
/// 同时最多记这么多个窗口。 / The most windows remembered at once.
const MAX_WINDOWS: usize = 32;

/// 能看的实况。 / Live data a window can look at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Topic {
    Players,
    Islands,
}

/// 有人在看哪几样。 / What is being looked at.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "给推实况的任务用"))]
pub struct Watched {
    pub players: bool,
    pub islands: bool,
}

/// 各个窗口在看什么。 / What each window is looking at.
#[derive(Default)]
pub struct Watchers {
    windows: Mutex<HashMap<String, (Vec<Topic>, Instant)>>,
    /// 多了一个窗口在看，不等下一秒就先推一次。 / Someone started looking; push at once.
    pub joined: Notify,
}

impl Watchers {
    pub fn renew(&self, window: String, topics: Vec<Topic>) {
        self.renew_at(window, topics, Instant::now());
    }

    fn renew_at(&self, window: String, topics: Vec<Topic>, now: Instant) {
        let mut windows = self.windows.lock().unwrap_or_else(PoisonError::into_inner);
        windows.retain(|_, (_, until)| *until > now);
        if topics.is_empty() {
            windows.remove(&window);
        } else if windows.len() < MAX_WINDOWS || windows.contains_key(&window) {
            let before = windows.insert(window, (topics.clone(), now + LEASE));
            if before.is_none_or(|(before, _)| before != topics) {
                self.joined.notify_waiters();
            }
        }
    }

    #[expect(dead_code, reason = "给推实况的任务用")]
    pub fn watched(&self) -> Watched {
        self.watched_at(Instant::now())
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "给推实况的任务用"))]
    fn watched_at(&self, now: Instant) -> Watched {
        let windows = self.windows.lock().unwrap_or_else(PoisonError::into_inner);
        let mut watched = Watched::default();
        for (topics, _) in windows.values().filter(|(_, until)| *until > now) {
            watched.players |= topics.contains(&Topic::Players);
            watched.islands |= topics.contains(&Topic::Islands);
        }
        watched
    }
}

/// 跟着一次运行推实况：名单变了就推，有人看时约每秒推一次位置和各个岛。服务端停下时由
/// 控制器取消。
///
/// Push live data for one run: the player list when it changes, positions and islands about
/// once a second while watched. The controller cancels it when the server stops.
pub async fn follow(_host: AppHandle, _backend: Arc<Backend>, _server: ServerHandle) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_stops_renewing_is_forgotten() {
        let watchers = Watchers::default();
        let start = Instant::now();
        watchers.renew_at("a".into(), vec![Topic::Players], start);
        watchers.renew_at("b".into(), vec![Topic::Islands], start + LEASE / 2);
        let both = Watched {
            players: true,
            islands: true,
        };
        assert_eq!(watchers.watched_at(start + LEASE / 2), both);
        let later = watchers.watched_at(start + LEASE);
        assert_eq!((later.players, later.islands), (false, true));
        watchers.renew_at("b".into(), Vec::new(), start + LEASE);
        assert_eq!(watchers.watched_at(start + LEASE), Watched::default());
    }

    #[test]
    fn a_flood_of_windows_does_not_push_out_the_ones_already_looking() {
        let watchers = Watchers::default();
        let now = Instant::now();
        watchers.renew_at("mine".into(), vec![Topic::Islands], now);
        for n in 0..MAX_WINDOWS * 2 {
            watchers.renew_at(n.to_string(), vec![Topic::Players], now);
        }
        let later = now + LEASE / 2;
        watchers.renew_at("mine".into(), vec![Topic::Islands], later);
        assert!(watchers.watched_at(now + LEASE).islands);
    }
}
