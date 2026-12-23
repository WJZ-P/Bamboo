//! 大事记：服务器身上发生过的、服主会想知道的事。开关服、谁来谁走、卡了、崩了、备份、
//! 谁改了什么。界面按时间倒着看。
//!
//! 只记数据，句子由界面按语言拼。一个服务器目录只有一份，桌面窗口、网页面板和命令行版
//! 写的都是它。
//!
//! The timeline: what happened to the server that its owner would want to know. Starts and
//! stops, who came and went, lag, crashes, backups, and who changed what. The UI reads it
//! newest first.
//!
//! It holds data only; the UI words it in its language. One server directory has one timeline,
//! written by the desktop window, the web panel and the CLI alike.

use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};

use mc_bamboo_game::lag::{LagPlace, LagSpot};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast;

use crate::{LagCause, Roster};

/// 内存里留这么多条。 / How many events stay in memory.
const KEPT: usize = 2_000;

/// 谁做的。 / Who did it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Who {
    /// 桌面窗口。 / The desktop window.
    App,
    /// 网页面板。 / The web panel.
    Panel,
    /// 控制台，包括远程控制台。 / The console, remote ones included.
    Console,
    /// 服务器自己：自动备份、没人时重启。 / The server itself.
    Auto,
    /// 游戏里的一个玩家。 / A player in the game.
    Player { uuid: String, name: String },
}

/// 一件事。界面上的 `TimelineEvent` 和它一一对应。
/// One event; `TimelineEvent` in the UI matches it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Event {
    Started {
        took_ms: u64,
        by: Who,
    },
    Stopped {
        by: Who,
        ran_ms: u64,
    },
    /// 不正常地没了。下次开服时补记的只知道最后活着的时刻。
    /// Gone without a clean stop. Found at the next start, only the last sign of life is known.
    Crashed {
        last_alive_ms: u64,
        reason: CrashReason,
        /// 崩溃报告的文件名。 / The crash report's file name.
        report: Option<String>,
        /// 当时在线的人。 / Who was online.
        online: Vec<String>,
    },
    Joined {
        uuid: String,
        name: String,
        first: bool,
    },
    Left {
        uuid: String,
        name: String,
        stayed_ms: u64,
        reason: LeaveReason,
        detail: Option<String>,
    },
    Refused {
        uuid: Option<String>,
        name: Option<String>,
        reason: RefuseReason,
        detail: Option<String>,
    },
    /// 一直在卡时 `ended_at_ms` 是空的，结束了用同一个编号改一次。
    /// `ended_at_ms` is empty while it goes on; the same id is updated at the end.
    Lag {
        ended_at_ms: Option<u64>,
        place: LagPlace,
        cause: LagCause,
        spot: Option<LagSpot>,
        worst_ms: f64,
    },
    Hitch {
        ms: f64,
        place: LagPlace,
    },
    /// 一个岛停了，其余的照常。 / One island stopped; the others go on.
    IslandDead {
        dim: String,
        x: i32,
        z: i32,
        players: Vec<String>,
        report: Option<String>,
    },
    Backup {
        ok: bool,
        auto: bool,
        name: Option<String>,
        bytes: u64,
        error: Option<String>,
    },
    Restored {
        name: String,
        /// 原来的世界改成了什么名字。 / What the previous world is called now.
        kept_as: Option<String>,
        by: Who,
    },
    /// `what` 是设置项、游戏规则或世界项的名字。 / `what` names the setting, rule or world value.
    Changed {
        by: Who,
        area: Area,
        what: String,
        from: String,
        to: String,
    },
    Roster {
        by: Who,
        list: Roster,
        add: bool,
        name: String,
    },
    Plugin {
        by: Who,
        id: String,
        what: PluginChange,
        detail: Option<String>,
    },
    Said {
        by: Who,
        text: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CrashReason {
    /// 进程被杀、断电。 / The process was killed or the power went out.
    Killed,
    /// 出错自己停了。 / Stopped because of a failure.
    Error,
    /// 一刻跑了太久，看门狗停的。 / The watchdog stopped a tick that never ended.
    Watchdog,
    /// 停下了，但有东西没存进盘里。 / Stopped with something not saved.
    Unsaved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LeaveReason {
    Quit,
    Kicked,
    Timeout,
    Error,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RefuseReason {
    Whitelist,
    Banned,
    Full,
    Version,
    Auth,
    Duplicate,
    Other,
}

/// 改的是哪一片。 / Which part was changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Area {
    Settings,
    Rule,
    World,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PluginChange {
    Installed,
    Updated,
    Removed,
    On,
    Off,
    Failed,
}

/// 记下的一条，已经是发给界面的样子（`id`、`atMs` 和事件自己的字段平铺）。
/// One entry as the UI gets it: `id`, `atMs` and the event's own fields side by side.
pub type Entry = Arc<Value>;

/// 一页，新的在前。 / One page, newest first.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Page {
    pub events: Vec<Entry>,
    pub more: bool,
}

/// 一个服务器目录的大事记。克隆出来的是同一份。
/// The timeline of one server directory; clones share it.
#[derive(Clone)]
pub struct Timeline {
    inner: Arc<Inner>,
}

struct Inner {
    entries: Mutex<Entries>,
    changes: broadcast::Sender<Entry>,
}

#[derive(Default)]
struct Entries {
    next: u64,
    /// 旧的在前。 / Oldest first.
    list: VecDeque<(u64, Entry)>,
}

impl Timeline {
    /// 打开一个服务器目录的大事记。读不了就从空的开始，不挡着开服。
    /// Open the timeline of a server directory. An unreadable one starts empty; it never keeps
    /// the server from starting.
    pub fn open(_server: &Path) -> Self {
        Self {
            inner: Arc::new(Inner {
                entries: Mutex::default(),
                changes: broadcast::channel(256).0,
            }),
        }
    }

    /// 记一件事，返回它的编号。 / Record an event and return its id.
    pub fn record(&self, event: &Event) -> u64 {
        let at = now_ms();
        let mut entries = self.lock();
        let id = entries.next.max(1);
        entries.next = id + 1;
        let entry = entry(id, at, event);
        if entries.list.len() == KEPT {
            entries.list.pop_front();
        }
        entries.list.push_back((id, Arc::clone(&entry)));
        let _ = self.inner.changes.send(entry);
        id
    }

    /// 同一件事有了下文，例如卡顿结束了。时刻不变。
    /// The same event went on, such as lag that ended. Its time stays.
    pub fn update(&self, id: u64, event: &Event) {
        let mut entries = self.lock();
        let Ok(index) = entries.list.binary_search_by_key(&id, |(id, _)| *id) else {
            return;
        };
        let at = entries.list[index].1["atMs"].as_u64().unwrap_or_default();
        let entry = entry(id, at, event);
        entries.list[index].1 = Arc::clone(&entry);
        let _ = self.inner.changes.send(entry);
    }

    /// 编号小于 `before` 的一页。`kinds` 只留这几种。
    /// One page of ids below `before`, of these kinds only.
    pub fn page(&self, before: Option<u64>, limit: usize, kinds: Option<&[String]>) -> Page {
        let entries = self.lock();
        let mut found = entries
            .list
            .iter()
            .rev()
            .filter(|(id, _)| before.is_none_or(|before| *id < before))
            .map(|(_, entry)| entry)
            .filter(|entry| {
                kinds.is_none_or(|kinds| kinds.iter().any(|kind| entry["kind"] == kind.as_str()))
            });
        let events = found.by_ref().take(limit).cloned().collect();
        Page {
            events,
            more: found.next().is_some(),
        }
    }

    /// 之后记下的和改过的。 / Entries recorded or updated from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<Entry> {
        self.inner.changes.subscribe()
    }

    fn lock(&self) -> MutexGuard<'_, Entries> {
        self.inner
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

fn entry(id: u64, at_ms: u64, event: &Event) -> Entry {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Line<'a> {
        id: u64,
        at_ms: u64,
        #[serde(flatten)]
        event: &'a Event,
    }
    Arc::new(serde_json::to_value(Line { id, at_ms, event }).unwrap_or_default())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(name: &str) -> Event {
        Event::Joined {
            uuid: String::new(),
            name: name.to_owned(),
            first: false,
        }
    }

    #[test]
    fn pages_run_from_the_newest_and_updates_keep_their_place() {
        let timeline = Timeline::open(Path::new("."));
        let mut changes = timeline.subscribe();
        for name in ["a", "b", "c"] {
            timeline.record(&joined(name));
        }
        let hitch = Event::Hitch {
            ms: 120.0,
            place: LagPlace::Server,
        };
        let id = timeline.record(&hitch);
        let page = timeline.page(None, 2, None);
        assert!(page.more);
        assert_eq!(page.events[0]["kind"], "hitch");
        assert_eq!(page.events[1]["name"], "c");
        let rest = timeline.page(page.events[1]["id"].as_u64(), 10, None);
        assert_eq!((rest.events.len(), rest.more), (2, false));

        let at = page.events[0]["atMs"].clone();
        timeline.update(
            id,
            &Event::Hitch {
                ms: 300.0,
                place: LagPlace::Server,
            },
        );
        let only = timeline.page(None, 10, Some(&["hitch".to_owned()]));
        assert_eq!(only.events.len(), 1);
        assert_eq!(only.events[0]["ms"], 300.0);
        assert_eq!(only.events[0]["atMs"], at);
        let seen = std::iter::from_fn(|| changes.try_recv().ok()).count();
        assert_eq!(seen, 5);
    }

    #[test]
    fn entries_read_like_the_types_of_the_ui() {
        let timeline = Timeline::open(Path::new("."));
        timeline.record(&Event::Roster {
            by: Who::Player {
                uuid: "u".into(),
                name: "Zhu".into(),
            },
            list: Roster::IpBans,
            add: true,
            name: "192.0.2.7".into(),
        });
        let entry = &timeline.page(None, 1, None).events[0];
        assert_eq!(entry["kind"], "roster");
        assert_eq!(entry["list"], "ipBans");
        assert_eq!(
            entry["by"],
            serde_json::json!({ "kind": "player", "uuid": "u", "name": "Zhu" })
        );
    }
}
