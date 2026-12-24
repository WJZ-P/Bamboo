//! 大事记：服务器身上发生过的、服主会想知道的事。开关服、谁来谁走、卡了、崩了、备份、
//! 谁改了什么。界面按时间倒着看。
//!
//! 只记数据，句子由界面按语言拼。一个服务器目录只有一份，桌面窗口、网页面板和命令行版
//! 写的都是它：`bamboo-timeline.jsonl`，一行一条，写满 1 MB 换一份，旧的只留一份
//! （`bamboo-timeline.1.jsonl`）。写盘在自己的线程上，记的一方不等。
//!
//! 记一条要拿锁、拼 JSON，所以不要在世界线程上直接调用。
//!
//! The timeline: what happened to the server that its owner would want to know. Starts and
//! stops, who came and went, lag, crashes, backups, and who changed what. The UI reads it
//! newest first.
//!
//! It holds data only; the UI words it in its language. One server directory has one timeline,
//! written by the desktop window, the web panel and the CLI alike: `bamboo-timeline.jsonl`, one
//! entry a line, replaced at 1 MB with one older file kept (`bamboo-timeline.1.jsonl`). A thread
//! of its own writes it and nobody who records waits.
//!
//! Recording takes a lock and builds JSON, so do not call it on the world thread.

use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, OpenOptions},
    io::{self, Read as _, Seek as _, SeekFrom, Write as _},
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        mpsc::{self, RecvTimeoutError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use mc_bamboo_game::lag::{LagPlace, LagSpot};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast;
use tracing::warn;

use crate::{
    LagCause, Roster,
    backup::{BackupInfo, Reason},
    claim::{Claim, claim},
    run_marker::{self, Lost, RunMarker},
};

const FILE: &str = "bamboo-timeline.jsonl";
const OLDER_FILE: &str = "bamboo-timeline.1.jsonl";
/// 写到这么大就换一份。 / A file this big is replaced.
const MAX_FILE: u64 = 1 << 20;
/// 内存里留最近这么多条的原文，翻得更早时读文件。
/// The text of this many entries stays in memory; older pages read the files.
const KEPT: usize = 1_000;
/// 退出前最多等写盘这么久，磁盘卡死不能把退出也卡死。
/// The longest an exit waits for the file; a stuck disk must not hang it.
const FLUSH_WAIT: Duration = Duration::from_secs(3);
/// 有人等着、却没写成时，隔这么久再试。 / The gap between attempts while someone waits.
const RETRY: Duration = Duration::from_millis(100);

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
    /// 系统信号：关机、服务管理器停的、终端里的 Ctrl+C。
    /// A signal: the machine shutting down, a service manager, Ctrl+C in the terminal.
    System,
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
    /// 名字空着的是还没报名字的，或者太多了没有逐个记的。
    /// No name when none was given yet, or when there were too many to list one by one.
    Refused {
        uuid: Option<String>,
        name: Option<String>,
        reason: RefuseReason,
        /// 封禁的理由、对方客户端的协议号、`auth` 没通过的环节（官方文字键的最后一节），
        /// `other` 是玩家看到的那句英文。自己断开的是空的。
        ///
        /// The ban's reason, the client's protocol number, the step `auth` failed at (the last
        /// part of the official text key), or for `other` the English sentence they were shown.
        /// Empty when they went away by themselves.
        detail: Option<String>,
        /// 接连试了几次；只有一次时不写。 / Attempts in a row, left out when there was one.
        #[serde(skip_serializing_if = "is_once")]
        times: u32,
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
        error: Option<Reason>,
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
    /// `plugin` 是插件的 id；这一条自己的编号也叫 `id`，不能重名。
    /// `plugin` is the plugin's id. The entry's own number is called `id` already.
    Plugin {
        by: Who,
        plugin: String,
        what: PluginChange,
        detail: Option<String>,
    },
    Said {
        by: Who,
        text: String,
    },
}

impl Event {
    /// 一次备份的成败。 / How a backup went.
    pub fn backup(auto: bool, made: &io::Result<BackupInfo>) -> Self {
        let file = made.as_ref().ok();
        Self::Backup {
            ok: file.is_some(),
            auto,
            name: file.map(|file| file.name.clone()),
            bytes: file.map_or(0, |file| file.size),
            error: made.as_ref().err().map(Reason::of),
        }
    }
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

/// 一个服务器目录的大事记。克隆出来的是同一份，同一个目录再打开也是。
/// The timeline of one server directory; clones share it, and so does opening the directory again.
#[derive(Clone)]
pub struct Timeline {
    inner: Arc<Inner>,
}

struct Inner {
    directory: PathBuf,
    entries: Mutex<Entries>,
    changes: broadcast::Sender<Entry>,
    files: Arc<Mutex<Files>>,
    /// 别的进程占着这个目录、或者目录写不了时没有：这时只记在内存里。
    /// None when another process has the directory or it cannot be written; entries then stay in
    /// memory only.
    writer: Option<Writer>,
}

struct Entries {
    next: u64,
    /// 旧的在前。 / Oldest first.
    list: VecDeque<Line>,
    /// 有更早的已经不在内存里了。 / Older ones are no longer in memory.
    cut: bool,
}

#[derive(Clone)]
struct Line {
    id: u64,
    at_ms: u64,
    /// 文件里的那一行。 / The line in the file.
    text: Arc<str>,
}

/// 从一行里先看这几样，不用整行解析。 / Read first, without parsing the whole line.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Head<'a> {
    id: u64,
    at_ms: u64,
    kind: &'a str,
}

impl Timeline {
    /// 打开一个服务器目录的大事记。读不了就从空的开始，不挡着开服。上一次没有好好停下的话，
    /// 在这里补记一条。
    ///
    /// Open the timeline of a server directory. An unreadable one starts empty; it never keeps
    /// the server from starting. A last run that did not end properly is recorded here.
    pub fn open(server: &Path) -> Self {
        static OPEN: Mutex<Vec<Weak<Inner>>> = Mutex::new(Vec::new());

        let directory = server
            .canonicalize()
            .unwrap_or_else(|_| server.to_path_buf());
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        open.retain(|inner| inner.strong_count() > 0);
        let known = open.iter().filter_map(Weak::upgrade);
        if let Some(inner) = known.into_iter().find(|inner| inner.directory == directory) {
            return Self { inner };
        }
        let path = directory.display();
        let claim = match claim(&directory) {
            Ok(Some(claim)) => Some(claim),
            Ok(None) => {
                warn!(%path, "another Bamboo process has this server directory open; what happens in this one is not kept in its timeline");
                None
            }
            Err(error) => {
                warn!(%error, %path, "cannot write to the server directory; the timeline will not be kept");
                None
            }
        };
        let files = Files {
            directory: directory.clone(),
            stuck: false,
        };
        let entries = Entries::load(&files);
        let files = Arc::new(Mutex::new(files));
        let timeline = Self {
            inner: Arc::new(Inner {
                writer: claim.and_then(|claim| Writer::start(claim, Arc::clone(&files))),
                directory,
                entries: Mutex::new(entries),
                changes: broadcast::channel(256).0,
                files,
            }),
        };
        // 认完上一次怎么没的才放开：同时打开的另一处不能抢在前面开服、写下新的标记。
        // The end of the last run is settled before letting go: nobody opening the directory at
        // the same time may start a run, with a marker of its own, before that.
        let last = timeline.lock().list.back().map_or(0, |line| line.at_ms);
        let lost = timeline
            .home()
            .and_then(|home| run_marker::recover(home, last));
        if let Some(lost) = lost {
            timeline.lost(lost);
        }
        open.push(Arc::downgrade(&timeline.inner));
        drop(open);
        timeline
    }

    /// 这份大事记的服务器目录，归这个进程写的时候才有。
    /// The server directory, if it is this process that writes there.
    pub(crate) fn home(&self) -> Option<&Path> {
        self.inner.writer.as_ref()?;
        Some(&self.inner.directory)
    }

    /// 记一件事，返回它的编号。 / Record an event and return its id.
    ///
    /// 只动内存，文件由另一条线程写，世界线程上也能叫。
    /// It only touches memory, with the file written by another thread, so the world thread may
    /// call it too.
    pub fn record(&self, event: &Event) -> u64 {
        // 拿到锁再看钟：几条线程同时记时，编号大的时刻才不会反而早。
        // The clock is read under the lock, so that among threads recording at once a later id
        // never has an earlier time.
        self.add(self.lock(), now_ms(), event)
    }

    /// 记一件早些时候发生的事。 / Record something that happened earlier.
    pub(crate) fn record_at(&self, at_ms: u64, event: &Event) -> u64 {
        self.add(self.lock(), at_ms, event)
    }

    fn add(&self, mut entries: MutexGuard<'_, Entries>, at_ms: u64, event: &Event) -> u64 {
        let id = entries.next;
        entries.next += 1;
        if entries.list.len() == KEPT {
            entries.list.pop_front();
            entries.cut = true;
        }
        let entry = entry(id, at_ms, event);
        let text = Arc::<str>::from(entry.to_string());
        entries.list.push_back(Line {
            id,
            at_ms,
            text: Arc::clone(&text),
        });
        self.publish(entry, text);
        id
    }

    /// 同一件事有了下文，例如卡顿结束了。时刻不变。
    /// The same event went on, such as lag that ended. Its time stays.
    pub fn update(&self, id: u64, event: &Event) {
        let kept = self.lock().find(id).map(|line| line.at_ms);
        // 卡了很久、期间又发生了上千件事：原来那条已经不在内存里了。
        // Long lag with a thousand events since: the entry has left the memory.
        let Some(at_ms) = kept.or_else(|| self.on_disk().get(&id).map(|line| line.at_ms)) else {
            return;
        };
        self.replace(id, entry(id, at_ms, event));
    }

    fn replace(&self, id: u64, entry: Value) {
        let text = Arc::<str>::from(entry.to_string());
        let mut entries = self.lock();
        if let Some(line) = entries.find(id) {
            line.text = Arc::clone(&text);
        }
        self.publish(entry, text);
    }

    /// 拿着 `entries` 的锁时调用，文件里、推给界面的先后才和编号一致。
    /// Called with `entries` locked, so that the file and the UI see entries in order.
    fn publish(&self, entry: Value, text: Arc<str>) {
        if let Some(writer) = &self.inner.writer {
            let _ = writer.sender.send(Message::Line(text));
        }
        let _ = self.inner.changes.send(Arc::new(entry));
    }

    /// 编号小于 `before` 的一页。`kinds` 只留这几种。翻到内存里没有的才读文件。
    ///
    /// One page of ids below `before`, of these kinds only. The files are read only for entries
    /// that have left the memory.
    pub fn page(&self, before: Option<u64>, limit: usize, kinds: Option<&[String]>) -> Page {
        let mut events = Vec::new();
        self.newest_first(before, |text| {
            let wanted = kinds.is_none_or(|kinds| {
                serde_json::from_str::<Head>(text)
                    .is_ok_and(|head| kinds.iter().any(|kind| kind == head.kind))
            });
            if wanted && let Ok(entry) = serde_json::from_str(text) {
                events.push(Arc::new(entry));
            }
            if events.len() > limit {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        let more = events.len() > limit;
        events.truncate(limit);
        Page { events, more }
    }

    /// 从最新的看起，直到 `visit` 说够了。要找和一个人有关的事、谁是什么时候第一次来的，用它。
    /// 会读文件，在能等的线程上调用。
    ///
    /// Look through the entries from the newest until `visit` has seen enough, to find what
    /// concerns one player or when each of them first came. It reads the files, so call it where
    /// waiting is fine.
    pub fn walk(&self, mut visit: impl FnMut(&Value) -> ControlFlow<()>) {
        self.newest_first(None, |text| match serde_json::from_str(text) {
            Ok(entry) => visit(&entry),
            Err(_) => ControlFlow::Continue(()),
        });
    }

    fn newest_first(&self, below: Option<u64>, mut visit: impl FnMut(&str) -> ControlFlow<()>) {
        let below = below.unwrap_or(u64::MAX);
        let (recent, oldest) = {
            let entries = self.lock();
            let recent = entries.list.iter().filter(|line| line.id < below);
            let oldest = entries.list.front().map(|line| line.id);
            (
                recent
                    .map(|line| Arc::clone(&line.text))
                    .collect::<Vec<_>>(),
                oldest.filter(|_| entries.cut),
            )
        };
        for text in recent.iter().rev() {
            if visit(text).is_break() {
                return;
            }
        }
        if let Some(oldest) = oldest {
            for line in self.on_disk().range(..oldest.min(below)).rev() {
                if visit(&line.1.text).is_break() {
                    return;
                }
            }
        }
    }

    fn on_disk(&self) -> BTreeMap<u64, Line> {
        let files = self.inner.files.lock();
        files.unwrap_or_else(PoisonError::into_inner).read()
    }

    /// 之后记下的和改过的。 / Entries recorded or updated from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<Entry> {
        self.inner.changes.subscribe()
    }

    /// 等记下的都写进文件，最多几秒，写不成就在日志里说。进程退出之前调。
    /// Wait a few seconds at most for everything recorded to reach the file, and say so in the
    /// log if it did not. Call it before the process exits.
    pub fn flush(&self) {
        let Some(writer) = &self.inner.writer else {
            return;
        };
        let (done, written) = mpsc::sync_channel(1);
        let until = Instant::now() + FLUSH_WAIT;
        let sent = writer.sender.send(Message::Flush { done, until });
        if sent.is_err() || written.recv_timeout(FLUSH_WAIT).is_err() {
            warn!("the latest entries of the timeline did not reach its file");
        }
    }

    /// 上一次没有好好停下：没说完的卡顿算到那时为止，再补记一条。
    /// The last run did not end properly: end the lag it left open and record what is known.
    fn lost(&self, lost: Lost) {
        warn!(
            last_alive = %run_marker::local_time(lost.last_alive_ms),
            report = lost.report.as_deref().unwrap_or("none"),
            online = ?lost.online,
            "the server did not stop properly last time"
        );
        let lags = self.page(None, KEPT, Some(&["lag".to_owned()])).events;
        for lag in lags.iter().filter(|lag| lag["endedAtMs"].is_null()) {
            let mut lag = Value::clone(lag);
            lag["endedAtMs"] = lost.last_alive_ms.into();
            self.replace(lag["id"].as_u64().unwrap_or_default(), lag);
        }
        self.record_at(
            lost.last_alive_ms,
            &Event::Crashed {
                last_alive_ms: lost.last_alive_ms,
                reason: lost.reason,
                report: lost.report,
                online: lost.online,
            },
        );
    }

    /// 为了重启停下，却没能再开起来，多半没有人看着：和出错停下一样记，界面下次打开还看得到。
    /// Stopped in order to restart, but did not come back, and probably nobody was watching. It is
    /// recorded like a failure, and the UI still shows it the next time it opens.
    ///
    /// 开到一半崩掉的已经记过了，带着报告，不再记一条。
    /// A crash on the way up has been recorded already, with its report.
    pub fn stayed_down(&self) {
        let known = self.home().and_then(run_marker::bad_end);
        if known.is_some_and(|end| end.reason == CrashReason::Error) {
            return;
        }
        self.record(&Event::Crashed {
            last_alive_ms: now_ms(),
            reason: CrashReason::Error,
            report: None,
            online: Vec::new(),
        });
        if let Some(home) = self.home() {
            RunMarker::begin(home).keep(CrashReason::Error);
        }
        self.flush();
    }

    fn lock(&self) -> MutexGuard<'_, Entries> {
        self.inner
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl Entries {
    fn load(files: &Files) -> Self {
        let mut lines = files.read();
        let next = lines.last_key_value().map_or(1, |(id, _)| id + 1);
        let cut = lines.len() > KEPT;
        while lines.len() > KEPT {
            lines.pop_first();
        }
        Self {
            next,
            list: lines.into_values().collect(),
            cut,
        }
    }

    fn find(&mut self, id: u64) -> Option<&mut Line> {
        let index = self.list.binary_search_by_key(&id, |line| line.id).ok()?;
        self.list.get_mut(index)
    }
}

/// 磁盘上的两份文件。换文件和翻旧账不能同时，所以整个放在锁里。
/// The two files on disk, kept behind a lock so that none is replaced while being read.
struct Files {
    directory: PathBuf,
    /// 写满了却换不了，已经说过了。 / It is full but could not be replaced, and that was said.
    stuck: bool,
}

impl Files {
    /// 两份文件里的全部条目；同一个编号留后写的，坏行跳过。
    /// All entries of both files; the later line wins for an id, damaged lines are skipped.
    fn read(&self) -> BTreeMap<u64, Line> {
        let mut lines = BTreeMap::new();
        for name in [OLDER_FILE, FILE] {
            let bytes = match fs::read(self.directory.join(name)) {
                Ok(bytes) => bytes,
                Err(error) => {
                    if error.kind() != io::ErrorKind::NotFound {
                        warn!(%error, file = name, "cannot read the timeline");
                    }
                    continue;
                }
            };
            for text in String::from_utf8_lossy(&bytes).lines() {
                if let Ok(head) = serde_json::from_str::<Head>(text) {
                    let line = Line {
                        id: head.id,
                        at_ms: head.at_ms,
                        text: text.into(),
                    };
                    lines.insert(head.id, line);
                }
            }
        }
        lines
    }

    /// 写进文件，写好的从 `lines` 里拿走。旧的那份正被别的程序占着、换不了时，接着写在这一份
    /// 后面，下一批再换。
    ///
    /// Write to the file and take out what is written. While another program holds the older file
    /// and it cannot be replaced, this one grows on and the next batch tries again.
    fn append(&mut self, lines: &mut Vec<Arc<str>>) -> io::Result<()> {
        let path = self.directory.join(FILE);
        let mut replace = true;
        while !lines.is_empty() {
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .read(true)
                .open(&path)?;
            let mut size = file.metadata()?.len();
            let mut text = String::new();
            // 上次断电或者磁盘满时可能停在半行上，另起一行，只坏那一条。
            // A power cut or a full disk can leave half a line; start afresh so that only that
            // one is lost.
            if size > 0 {
                let mut last = [0];
                file.seek(SeekFrom::End(-1))?;
                file.read_exact(&mut last)?;
                if last != *b"\n" {
                    text.push('\n');
                }
            }
            let mut count = 0;
            while count < lines.len()
                && (count == 0 || !replace || size + (text.len() as u64) < MAX_FILE)
            {
                text.push_str(&lines[count]);
                text.push('\n');
                count += 1;
            }
            file.write_all(text.as_bytes())?;
            lines.drain(..count);
            size += text.len() as u64;
            if replace && size >= MAX_FILE {
                // Windows 上要先关掉才能改名。 / Windows cannot rename an open file.
                drop(file);
                let replaced = fs::rename(&path, self.directory.join(OLDER_FILE));
                if let Err(error) = &replaced
                    && !self.stuck
                {
                    warn!(%error, "cannot replace {OLDER_FILE}; {FILE} grows until that works");
                }
                replace = replaced.is_ok();
                self.stuck = !replace;
            }
        }
        Ok(())
    }
}

enum Message {
    Line(Arc<str>),
    /// 前面的都写完了就回一声；到 `until` 还写不成，丢掉它。
    /// Answered once everything before it is written, and dropped if it is not by `until`.
    Flush {
        done: mpsc::SyncSender<()>,
        until: Instant,
    },
}

struct Writer {
    sender: mpsc::Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    fn start(claim: Claim, files: Arc<Mutex<Files>>) -> Option<Self> {
        let (sender, receiver) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("bamboo-timeline".to_owned())
            .spawn(move || {
                let _claim = claim;
                write_out(&files, &receiver);
            })
            .inspect_err(|error| warn!(%error, "cannot start the thread that keeps the timeline"))
            .ok()?;
        Some(Self {
            sender,
            thread: Some(thread),
        })
    }
}

fn write_out(files: &Mutex<Files>, receiver: &mpsc::Receiver<Message>) {
    let mut lines = Vec::new();
    let mut waiting = Vec::new();
    let mut failing = false;
    loop {
        // 没写成、又有人等着：过一会儿再试，不等下一件事。
        // Not written and someone is waiting: try again soon instead of with the next entry.
        let first = if waiting.is_empty() {
            receiver.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            receiver.recv_timeout(RETRY)
        };
        let closed = matches!(first, Err(RecvTimeoutError::Disconnected));
        for message in first.into_iter().chain(receiver.try_iter()) {
            match message {
                Message::Line(line) => lines.push(line),
                Message::Flush { done, until } => waiting.push((done, until)),
            }
        }
        let written = files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .append(&mut lines);
        match written {
            Ok(()) => {
                failing = false;
                for (done, _) in waiting.drain(..) {
                    let _ = done.send(());
                }
            }
            // 没写成的留着，下次一起写；磁盘一直满着时只留最近的。
            // Keep the rest for the next write, the latest ones only while the disk stays full.
            Err(error) => {
                if !failing {
                    warn!(%error, "cannot write the timeline, trying again with the next entry");
                }
                failing = true;
                lines.drain(..lines.len().saturating_sub(KEPT));
                waiting.retain(|(_, until)| *until > Instant::now());
            }
        }
        // 都关了：上面已经最后试过一次。 / Closed: that was the last attempt.
        if closed {
            return;
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(Writer { sender, thread }) = self.writer.take() {
            drop(sender);
            if let Some(thread) = thread {
                let _ = thread.join();
            }
        }
    }
}

fn entry(id: u64, at_ms: u64, event: &Event) -> Value {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Line<'a> {
        id: u64,
        at_ms: u64,
        #[serde(flatten)]
        event: &'a Event,
    }
    serde_json::to_value(Line { id, at_ms, event }).unwrap_or_default()
}

fn is_once(times: &u32) -> bool {
    *times == 1
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

#[cfg(test)]
#[path = "timeline/tests.rs"]
mod tests;
