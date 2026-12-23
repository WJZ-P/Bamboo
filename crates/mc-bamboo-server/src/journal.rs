//! 一次运行的记事：连接、世界线程和卡顿诊断报来的事，在这里整理成[大事记](crate::timeline)，
//! 同时看着[运行标记](crate::run_marker)。
//!
//! 刷屏的在这里合并，免得把有用的挤掉：同一个人反复进不来只算一条，扫端口的有限额，时好时坏
//! 的卡顿接着上一条写，隔三差五的小顿只记第一次和更长的。
//!
//! Keeps the records of one run: what the connections, the world thread and the lag diagnosis
//! report becomes the [timeline](crate::timeline), and the [run marker](crate::run_marker) is
//! kept up to date.
//!
//! Whatever would flood the timeline is merged here: repeated attempts of one player are one
//! entry, port scanners get a budget, on-and-off lag continues its last entry, and of recurring
//! short hiccups only the first and the longer ones count.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use mc_bamboo_game::{
    WorldStop,
    admin::{NameAndId, Note, Noted, NotedArea},
    lag::{DeadIsland, LagPlace, LagSpot},
};
use tokio::{
    sync::Notify,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    HitchDetail, LagCause, LagDetail,
    connection::source_key,
    lag::same_cause,
    run_marker::{RunMarker, latest_report},
    timeline::{Area, CrashReason, Event, LeaveReason, RefuseReason, Timeline, Who, now_ms},
};

/// 运行标记隔这么久更新一次。 / How often the run marker is refreshed.
const REFRESH: Duration = Duration::from_secs(30);
/// 有人进出时等这么久再更新，一起进出的合成一次写。
/// The wait after someone came or went, so that several at once cost one write.
const SETTLE: Duration = Duration::from_secs(2);

/// 进不来的人隔这么久没再试，下一次才另记一条。
/// Attempts this long after the last one make a new entry.
const RETRY_GAP: Duration = Duration::from_secs(10 * 60);
/// 每小时最多另记这么多条，一个外面来的来源最多这么多；再多的按原因并成一条，只记次数。一个来源
/// 不等于一个人：宿舍、网吧共用一个出口，所以留到一半，一群朋友都看得到名字。
///
/// The most new entries per hour, in total and from one outside source. The rest is counted in
/// one entry per reason. A source is not one person: a dormitory shares an address, so it gets
/// half of the total and a group of friends keep their names.
const REFUSAL_WINDOW: Duration = Duration::from_secs(60 * 60);
const PER_WINDOW: usize = 30;
const PER_SOURCE: usize = 15;
/// 同一条改过几次之后开始放慢，从这么久一直加倍到约十分钟：一直有人试、一直时好时坏，也写不满
/// 文件。
///
/// After a few changes an entry is rewritten ever more slowly, from this gap doubling up to about
/// ten minutes, so that endless attempts or endless on-and-off lag cannot fill the file.
const REWRITE: Duration = Duration::from_secs(10);
const PROMPT_REWRITES: u32 = 3;
const SLOWEST_REWRITE: u32 = 6;

/// 刚好起来又卡，还是同一处的话，这么久之内算同一次。
/// Lag at the same place within this time of its end is still the same spell.
const LAG_AGAIN: Duration = Duration::from_secs(2 * 60);
/// 小顿记过一次之后，这么久之内只记长出这么多倍的。
/// After one hiccup is recorded, only one this many times longer counts for a while.
const HITCH_QUIET: Duration = Duration::from_secs(10 * 60);
const HITCH_WORSE: f64 = 1.5;

/// 没能进来的人。 / Someone who did not get in.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Refusal {
    pub(crate) uuid: Option<Uuid>,
    pub(crate) name: Option<String>,
    pub(crate) source: IpAddr,
    pub(crate) reason: RefuseReason,
    pub(crate) detail: Option<String>,
}

pub(crate) struct Journal {
    /// 嵌入用法没有服务器目录，什么都不记。 / Embedded use has no server directory and no records.
    timeline: Option<Timeline>,
    marker: OnceLock<RunMarker>,
    started_by: OnceLock<Who>,
    stopped_by: OnceLock<Who>,
    stopping: AtomicBool,
    began: (Instant, SystemTime),
    opened: OnceLock<Instant>,
    /// 有人进出，运行标记里的名单该更新了。 / Someone came or went; the marker's list is stale.
    moved: Notify,
    notes: Mutex<Notes>,
}

/// 记到一半、可能还有下文的事。 / What is recorded but may go on.
#[derive(Default)]
struct Notes {
    /// 在世界里的人，先来的在前。关服、崩溃时留着不减：那就是当时在线的人。
    /// Who is in the world, first come first. A stop or crash leaves it alone: these are the
    /// players who were online then.
    inside: Vec<(Uuid, String)>,
    refused: Vec<Repeated>,
    budget: Budget,
    lags: Vec<Spell>,
    hitch: Option<(Instant, f64)>,
}

impl Journal {
    pub(crate) fn new(timeline: Option<Timeline>) -> Self {
        Self {
            timeline,
            marker: OnceLock::new(),
            started_by: OnceLock::new(),
            stopped_by: OnceLock::new(),
            stopping: AtomicBool::new(false),
            began: (Instant::now(), SystemTime::now()),
            opened: OnceLock::new(),
            moved: Notify::new(),
            notes: Mutex::default(),
        }
    }

    /// 谁开的服。 / Who started the server.
    pub(crate) fn started_by(&self, who: Who) {
        let _ = self.started_by.set(who);
    }

    /// 谁要停服，先说的算。 / Who asked for the stop; the first one counts.
    pub(crate) fn stopped_by(&self, who: Who) {
        let _ = self.stopped_by.set(who);
    }

    /// 世界开始关服：之后断开的都是因为关服。世界线程上调用，不等锁、不写文件。
    /// The world begins to shut down, so whoever disconnects from now on does so because of it.
    /// Called on the world thread: no locks, no files.
    pub(crate) fn stopping(&self, by: Option<NameAndId>) {
        if let Some(player) = by {
            self.stopped_by(Who::Player {
                uuid: player.uuid.to_string(),
                name: player.name,
            });
        }
        self.stopping.store(true, Ordering::Release);
    }

    /// 从开服跑到停服：先写运行标记，世界打开了记一条，之后一直更新标记。
    /// Runs for as long as the server: the marker first, an entry once the world is open, then
    /// the marker again and again.
    pub(crate) async fn attend(self: Arc<Self>, ready: Option<CancellationToken>) {
        if self.timeline.is_none() {
            return;
        }
        let opened = async {
            if let Some(ready) = ready {
                ready.cancelled().await;
            }
            self.opened();
        };
        let alive = async {
            loop {
                let _ = timeout(REFRESH, self.moved.notified()).await;
                sleep(SETTLE).await;
                let journal = Arc::clone(&self);
                // 磁盘卡住时只占着阻塞线程，不拖住网络。
                // A stuck disk holds up a blocking thread, never the network.
                let _ = tokio::task::spawn_blocking(move || journal.refresh(Instant::now())).await;
            }
        };
        tokio::join!(opened, alive);
    }

    pub(crate) fn begin(&self) {
        if let Some(home) = self.timeline.as_ref().and_then(Timeline::home) {
            self.marker.get_or_init(|| RunMarker::begin(home));
        }
    }

    /// 世界打开了，能进人了。再调一次没有作用。
    /// The world is open and takes players. Calling it again does nothing.
    pub(crate) fn opened(&self) {
        if self.opened.set(Instant::now()).is_ok() {
            self.record(&Event::Started {
                took_ms: millis(self.began.0.elapsed()),
                by: self.started_by.get().cloned().unwrap_or(Who::Console),
            });
            self.moved.notify_one();
        }
    }

    fn refresh(&self, now: Instant) {
        let online = {
            let mut notes = self.notes();
            if let Some(timeline) = &self.timeline {
                notes.settle(timeline, now);
            }
            notes.online()
        };
        if let Some(marker) = self.marker.get() {
            marker.refresh(online);
        }
    }

    pub(crate) fn joined(&self, uuid: Uuid, name: &str, first: bool) {
        self.notes().inside.push((uuid, name.to_owned()));
        self.moved.notify_one();
        self.record(&Event::Joined {
            uuid: uuid.to_string(),
            name: name.to_owned(),
            first,
        });
    }

    pub(crate) fn left(
        &self,
        uuid: Uuid,
        name: &str,
        stayed: Duration,
        mut reason: LeaveReason,
        mut detail: Option<String>,
    ) {
        if self.stopping.load(Ordering::Acquire) {
            (reason, detail) = (LeaveReason::Shutdown, None);
        }
        if reason != LeaveReason::Shutdown {
            self.notes().inside.retain(|(id, _)| *id != uuid);
            self.moved.notify_one();
        }
        self.record(&Event::Left {
            uuid: uuid.to_string(),
            name: name.to_owned(),
            stayed_ms: millis(stayed),
            reason,
            detail,
        });
    }

    pub(crate) fn refused(&self, refusal: Refusal) {
        if let Some(timeline) = &self.timeline {
            self.notes().refused(timeline, refusal, Instant::now());
        }
    }

    /// 还在卡，这是最近几秒的情况。 / Still lagging; this is how the last few seconds went.
    pub(crate) fn lagging(&self, detail: &LagDetail) {
        if let Some(timeline) = &self.timeline {
            self.notes().lagging(timeline, detail, Instant::now());
        }
    }

    /// 不卡了。 / The lag is over.
    pub(crate) fn caught_up(&self) {
        if let Some(timeline) = &self.timeline {
            self.notes().caught_up(timeline, Instant::now());
        }
    }

    pub(crate) fn hitch(&self, hitch: &HitchDetail) {
        if self.notes().counts(hitch.ms, Instant::now()) {
            self.record(&Event::Hitch {
                ms: tenth(hitch.ms),
                place: hitch.place.clone(),
            });
        }
    }

    pub(crate) fn island_dead(&self, island: DeadIsland) {
        self.record(&Event::IslandDead {
            dim: island.dimension.to_owned(),
            x: island.x,
            z: island.z,
            players: island.players,
            report: island.report,
        });
    }

    /// 停下了。返回时都已经写进文件。 / Stopped; everything is in the file on return.
    pub(crate) fn ended(&self, stop: WorldStop) {
        let Some(timeline) = &self.timeline else {
            return;
        };
        let online = self.wrap_up(timeline);
        let report = || {
            let report = latest_report(timeline.home()?, self.began.1)?;
            Some(report.name)
        };
        let Some(opened) = self.opened.get() else {
            // 没开起来：当面告诉过开服的人了，只有真的崩了才记，也才留着提醒：定时重启、开机自启
            // 时没有人看着。
            // It never opened and whoever started it was told; only a real crash is recorded and
            // stays on show, since nobody watches a scheduled restart.
            let report = report();
            let crashed = report.is_some();
            if crashed {
                self.crashed(CrashReason::Error, report, online);
            }
            if let Some(marker) = self.marker.get() {
                if crashed {
                    marker.keep(CrashReason::Error);
                } else {
                    marker.abandon();
                }
            }
            timeline.flush();
            return;
        };
        let badly = match stop {
            WorldStop::Saved => None,
            WorldStop::Unsaved => Some(CrashReason::Unsaved),
            WorldStop::Failed => Some(CrashReason::Error),
        };
        match badly {
            None => self.record(&Event::Stopped {
                by: self.stopped_by.get().cloned().unwrap_or(Who::Console),
                ran_ms: millis(opened.elapsed()),
            }),
            Some(reason) => {
                let report = (reason == CrashReason::Error).then(report).flatten();
                self.crashed(reason, report, online);
            }
        }
        if let Some(marker) = self.marker.get() {
            badly.map_or_else(|| marker.clear(), |reason| marker.keep(reason));
        }
        timeline.flush();
    }

    /// 不等存盘，进程马上退出。 / The process exits right now without waiting for the save.
    pub(crate) fn forced(&self) {
        let Some(timeline) = &self.timeline else {
            return;
        };
        let online = self.wrap_up(timeline);
        let opened = self.opened.get().is_some();
        if opened {
            self.crashed(CrashReason::Unsaved, None, online);
        }
        if let Some(marker) = self.marker.get() {
            if opened {
                marker.keep(CrashReason::Unsaved);
            } else {
                marker.abandon();
            }
        }
        timeline.flush();
    }

    /// 不会再有下文了：还在卡的到现在为止，攒着没写的都写下来。返回当时在线的人。
    /// Nothing will follow any more: lag still going on ends now and whatever was held back is
    /// written. Returns who was online.
    fn wrap_up(&self, timeline: &Timeline) -> Vec<String> {
        self.caught_up();
        let mut notes = self.notes();
        notes.settle(timeline, Instant::now() + RETRY_GAP);
        notes.online()
    }

    fn crashed(&self, reason: CrashReason, report: Option<String>, online: Vec<String>) {
        self.record(&Event::Crashed {
            last_alive_ms: now_ms(),
            reason,
            report,
            online,
        });
    }

    /// 有人用命令改了东西。 / Someone changed something by command.
    pub(crate) fn noted(&self, note: Note) {
        let by = note.by.map_or(Who::Console, |player| Who::Player {
            uuid: player.uuid.to_string(),
            name: player.name,
        });
        self.record(&match note.what {
            Noted::Changed {
                area,
                what,
                from,
                to,
            } => Event::Changed {
                by,
                area: match area {
                    NotedArea::Settings => Area::Settings,
                    NotedArea::Rule => Area::Rule,
                    NotedArea::World => Area::World,
                },
                what: what.to_owned(),
                from,
                to,
            },
            Noted::Roster { list, add, name } => Event::Roster {
                by,
                list: list.into(),
                add,
                name,
            },
        });
    }

    pub(crate) fn record(&self, event: &Event) {
        if let Some(timeline) = &self.timeline {
            timeline.record(event);
        }
    }

    fn notes(&self) -> MutexGuard<'_, Notes> {
        self.notes.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 一条还会变的记录多久改写一次。 / How often an entry that keeps changing is rewritten.
struct Pace {
    written_at: Instant,
    rewrites: u32,
}

impl Pace {
    fn new(now: Instant) -> Self {
        Self {
            written_at: now,
            rewrites: 0,
        }
    }

    fn due(&self, now: Instant) -> bool {
        let gap = match self.rewrites.checked_sub(PROMPT_REWRITES) {
            Some(slowed) => REWRITE * (1 << slowed.min(SLOWEST_REWRITE)),
            None => Duration::ZERO,
        };
        now.saturating_duration_since(self.written_at) >= gap
    }

    fn wrote(&mut self, now: Instant) {
        self.written_at = now;
        self.rewrites = self.rewrites.saturating_add(1);
    }
}

/// 反复进不来的一个人，或者没有逐个记的那些。
/// One player who keeps being turned away, or those not listed one by one.
struct Repeated {
    id: u64,
    refusal: Refusal,
    times: u32,
    /// 文件里写着的次数。 / The count in the file.
    written: u32,
    pace: Pace,
    last: Instant,
}

impl Repeated {
    /// 同一个人、同一个原因。还没报名字的看细节（客户端的协议号）。
    /// The same player for the same reason; without a name, by the detail (the client's protocol).
    fn matches(&self, other: &Refusal) -> bool {
        let one = &self.refusal;
        one.reason == other.reason
            && one.name == other.name
            && (one.name.is_some() || one.detail == other.detail)
    }

    fn gave_up(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last) >= RETRY_GAP
    }

    fn settle(&mut self, timeline: &Timeline, now: Instant) {
        if self.times != self.written && (self.pace.due(now) || self.gave_up(now)) {
            timeline.update(self.id, &event(&self.refusal, self.times));
            self.written = self.times;
            self.pace.wrote(now);
        }
    }
}

fn event(refusal: &Refusal, times: u32) -> Event {
    Event::Refused {
        uuid: refusal.uuid.map(|uuid| uuid.to_string()),
        name: refusal.name.clone(),
        reason: refusal.reason,
        detail: refusal.detail.clone(),
        times,
    }
}

/// 这一小时里另记了几条。 / How many new entries this hour has seen.
#[derive(Default)]
struct Budget {
    began: Option<Instant>,
    used: usize,
    sources: HashMap<IpAddr, usize>,
}

impl Budget {
    fn take(&mut self, source: IpAddr, now: Instant) -> bool {
        let over = |began: Instant| now.saturating_duration_since(began) >= REFUSAL_WINDOW;
        if self.began.is_none_or(over) {
            *self = Self {
                began: Some(now),
                ..Self::default()
            };
        }
        // 先看总数：来源表因此也只有这么大。 / The total first, which also bounds the table.
        if self.used >= PER_WINDOW {
            return false;
        }
        if !is_shared(source) {
            let from_there = self.sources.entry(source_key(source)).or_default();
            if *from_there >= PER_SOURCE {
                return false;
            }
            *from_there += 1;
        }
        self.used += 1;
        true
    }
}

/// 本机、内网的地址：内网穿透和本机的转发把所有人都变成同一个，分不出谁是谁。
/// This machine or the local network: behind a tunnel or a local relay everyone has the same one,
/// so it tells nobody apart.
fn is_shared(source: IpAddr) -> bool {
    match source.to_canonical() {
        IpAddr::V4(address) => {
            let [a, b, ..] = address.octets();
            address.is_loopback()
                || address.is_private()
                || address.is_link_local()
                // 运营商和虚拟局域网用的一段。 / Used by carriers and virtual networks.
                || (a == 100 && b & 0xc0 == 64)
        }
        IpAddr::V6(address) => {
            address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local()
        }
    }
}

/// 一次卡顿。 / One spell of lag.
struct Spell {
    id: u64,
    place: LagPlace,
    cause: LagCause,
    spot: Option<LagSpot>,
    worst_ms: f64,
    ended: Option<(Instant, u64)>,
    /// 变了，还没写。 / Changed since it was last written.
    stale: bool,
    pace: Pace,
}

impl Spell {
    fn event(&self) -> Event {
        Event::Lag {
            ended_at_ms: self.ended.map(|(_, at_ms)| at_ms),
            place: self.place.clone(),
            cause: self.cause.clone(),
            spot: self.spot.clone(),
            worst_ms: tenth(self.worst_ms),
        }
    }

    /// 过去这么久了，再卡就是另一次。 / Over for so long that new lag is another spell.
    fn is_over(&self, now: Instant) -> bool {
        self.ended
            .is_some_and(|(ended, _)| now.saturating_duration_since(ended) >= LAG_AGAIN)
    }

    fn settle(&mut self, timeline: &Timeline, now: Instant) {
        if self.stale && (self.pace.due(now) || self.is_over(now)) {
            timeline.update(self.id, &self.event());
            self.stale = false;
            self.pace.wrote(now);
        }
    }
}

fn same_place(a: &LagPlace, b: &LagPlace) -> bool {
    match (a, b) {
        (
            LagPlace::Area {
                dimension: one,
                players: here,
                ..
            },
            LagPlace::Area {
                dimension: other,
                players: there,
                ..
            },
        ) => {
            one == other
                && (here.is_empty() && there.is_empty()
                    || here.iter().any(|name| there.contains(name)))
        }
        _ => std::mem::discriminant(a) == std::mem::discriminant(b),
    }
}

impl Notes {
    fn online(&self) -> Vec<String> {
        self.inside.iter().map(|(_, name)| name.clone()).collect()
    }

    fn refused(&mut self, timeline: &Timeline, mut refusal: Refusal, now: Instant) {
        self.settle(timeline, now);
        let known =
            |list: &[Repeated], refusal: &Refusal| list.iter().position(|one| one.matches(refusal));
        let mut at = known(&self.refused, &refusal);
        if at.is_none() && !self.budget.take(refusal.source, now) {
            refusal = Refusal {
                uuid: None,
                name: None,
                detail: None,
                ..refusal
            };
            at = known(&self.refused, &refusal);
        }
        let Some(one) = at.map(|at| &mut self.refused[at]) else {
            self.refused.push(Repeated {
                id: timeline.record(&event(&refusal, 1)),
                refusal,
                times: 1,
                written: 1,
                pace: Pace::new(now),
                last: now,
            });
            return;
        };
        one.times = one.times.saturating_add(1);
        one.last = now;
        one.settle(timeline, now);
    }

    /// 把攒着没写的变化写下来，不会再变的放掉。
    /// Write the changes held back so far, and let go of what will not change any more.
    fn settle(&mut self, timeline: &Timeline, now: Instant) {
        self.refused.retain_mut(|one| {
            one.settle(timeline, now);
            !one.gave_up(now)
        });
        self.lags.retain_mut(|spell| {
            spell.settle(timeline, now);
            !spell.is_over(now)
        });
    }

    fn lagging(&mut self, timeline: &Timeline, detail: &LagDetail, now: Instant) {
        let Some(cause) = detail.causes.first() else {
            return;
        };
        self.settle(timeline, now);
        let spot = detail.spots.first();
        // 还没结束的那次；没有就看刚结束的里有没有同一处的。
        // The spell going on, or one at the same place that ended only just now.
        let going = self.lags.iter().position(|spell| spell.ended.is_none());
        let again = || {
            let mut recent = self.lags.iter();
            recent.rposition(|spell| same_place(&spell.place, &detail.place))
        };
        let Some(at) = going.or_else(again) else {
            let mut spell = Spell {
                id: 0,
                place: detail.place.clone(),
                cause: cause.clone(),
                spot: spot.cloned(),
                worst_ms: detail.tick_ms,
                ended: None,
                stale: false,
                pace: Pace::new(now),
            };
            spell.id = timeline.record(&spell.event());
            self.lags.push(spell);
            return;
        };
        let spell = &mut self.lags[at];
        spell.stale |= spell.ended.take().is_some();
        spell.stale |= detail.tick_ms > spell.worst_ms * 1.25;
        // 原因、地方照最厉害的那几秒写：插件要攒一阵才点得出名字，快好的时候又看不出原因了。
        // The cause and place are those of the worst seconds: naming a plugin takes a while, and
        // near the end the cause fades.
        if detail.tick_ms >= spell.worst_ms * 0.8 {
            spell.stale |= !same_cause(&spell.cause, cause);
            spell.stale |= spell.spot.is_none() && spot.is_some();
            spell.place = detail.place.clone();
            spell.cause = cause.clone();
            if spot.is_some() {
                spell.spot = spot.cloned();
            }
        }
        spell.worst_ms = spell.worst_ms.max(detail.tick_ms);
        spell.settle(timeline, now);
    }

    fn caught_up(&mut self, timeline: &Timeline, now: Instant) {
        for spell in &mut self.lags {
            if spell.ended.is_none() {
                spell.ended = Some((now, now_ms()));
                spell.stale = true;
                spell.settle(timeline, now);
            }
        }
    }

    /// 这一下值不值得记。 / Whether this hiccup is worth an entry.
    fn counts(&mut self, ms: f64, now: Instant) -> bool {
        let quiet = self.hitch.is_some_and(|(at, before)| {
            now.saturating_duration_since(at) < HITCH_QUIET && ms < before * HITCH_WORSE
        });
        if !quiet {
            self.hitch = Some((now, ms));
        }
        !quiet
    }
}

fn millis(time: Duration) -> u64 {
    time.as_millis() as u64
}

/// 毫秒留一位小数。 / Milliseconds with one decimal.
fn tenth(ms: f64) -> f64 {
    (ms * 10.0).round() / 10.0
}

#[cfg(test)]
#[path = "journal/tests.rs"]
mod tests;
