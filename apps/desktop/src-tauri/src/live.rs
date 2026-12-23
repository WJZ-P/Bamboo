//! 实况：玩家在哪、各个岛忙不忙。只在有窗口正在看的时候才采，没人看时一点不花。
//!
//! 窗口每 10 秒说一声自己在看什么，15 秒没说就当走了，标签页崩了、手机切后台都不用善后。
//! 在线名单另走一路，有人进出、改模式、改权限时推，有没有人看都推。
//!
//! Live data: where players are and how busy each island is. It is only gathered while some
//! window is looking, and costs nothing otherwise.
//!
//! A window renews what it looks at every ten seconds and is forgotten after fifteen, so a
//! crashed tab or a phone in the background needs no cleanup. The list of who is online goes
//! separately, whenever it changes and whether anyone looks or not.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use mc_bamboo_server::{
    ServerHandle,
    live::{Cells, DIMENSIONS, Frame, IslandState, LiveIslands, LivePlayers, Online},
};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Value, json};
use tokio::sync::Notify;
use uuid::Uuid;

use crate::{
    backend::Backend,
    controller::now_ms,
    host::{AppHandle, emit},
};

pub const PLAYERS_EVENT: &str = "bamboo://players";
const LIVE_PLAYERS_EVENT: &str = "bamboo://live-players";
const ISLANDS_EVENT: &str = "bamboo://islands";

const LEASE: Duration = Duration::from_secs(15);
/// 名单最多这么勤地推：开服时几百人一起进来，每刻都推一整份就太多了。
/// The list goes out no more often than this: with hundreds coming in at once after a start, a
/// whole list per tick would be too much.
const LIST_EVERY: Duration = Duration::from_millis(200);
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
pub struct Watched {
    pub players: bool,
    pub islands: bool,
}

/// 各个窗口在看什么，和推给它们的最近一份。
/// What each window is looking at, and the latest that was pushed to them.
#[derive(Default)]
pub struct Watchers {
    windows: Mutex<HashMap<String, (Vec<Topic>, Instant)>>,
    /// 多了一个窗口在看，不等下一秒就先推一次。 / Someone started looking; push at once.
    pub joined: Notify,
    /// 有窗口手里没有岛的形状，下一次要给全的。
    /// Some window lacks the shapes of the islands; send them all next time.
    whole: AtomicBool,
    shown: Mutex<Shown>,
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
                self.send_whole();
            }
        }
    }

    pub fn watched(&self) -> Watched {
        self.watched_at(Instant::now())
    }

    fn watched_at(&self, now: Instant) -> Watched {
        let windows = self.windows.lock().unwrap_or_else(PoisonError::into_inner);
        let mut watched = Watched::default();
        for (topics, _) in windows.values().filter(|(_, until)| *until > now) {
            watched.players |= topics.contains(&Topic::Players);
            watched.islands |= topics.contains(&Topic::Islands);
        }
        watched
    }

    /// 有窗口刚来，或者可能漏了几帧：马上推一份全的。
    /// A window has just come, or may have missed frames: push everything at once.
    pub fn send_whole(&self) {
        self.whole.store(true, Ordering::Relaxed);
        self.joined.notify_waiters();
    }

    /// 谁在线，和最后推出去的那份一样。 / Who is online, the same as was pushed last.
    pub fn players(&self) -> PlayersFrame {
        self.shown().players.clone()
    }

    /// 几个人在线，给托盘用。 / How many are online, for the tray.
    #[cfg(feature = "desktop")]
    pub fn online(&self) -> usize {
        self.shown().players.players.len()
    }

    /// 掉队的标签页要补的：事件名和内容，合起来是现在的全部。
    /// What a tab that fell behind has to catch up on: events that together say it all.
    #[cfg_attr(not(feature = "panel"), allow(dead_code))]
    pub fn catch_up(&self) -> Vec<(&'static str, Value)> {
        let shown = self.shown();
        let mut events = vec![(PLAYERS_EVENT, json!(shown.players))];
        events.extend(
            shown
                .live
                .iter()
                .map(|live| (LIVE_PLAYERS_EVENT, json!(live))),
        );
        events.extend(shown.islands.iter().map(|all| (ISLANDS_EVENT, json!(all))));
        events
    }

    fn shown(&self) -> MutexGuard<'_, Shown> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 谁在线，界面上的 `PlayersFrame`。 / Who is online, `PlayersFrame` in the UI.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayersFrame {
    rev: u64,
    players: Vec<PlayerInfo>,
}

impl PlayersFrame {
    /// 在世界里的人的 UUID 和名字。 / UUID and name of everyone in the world.
    pub fn names(&self) -> Vec<(Uuid, String)> {
        let players = self.players.iter();
        players
            .filter_map(|player| Some((player.uuid.parse().ok()?, player.name.clone())))
            .collect()
    }
}

impl Default for PlayersFrame {
    /// 从现在的毫秒数起步，每换一份加一：面板重启以后的，也比一直开着的页面手里那份大。
    /// Starts from the current milliseconds and goes up by one a list, so that one from after a
    /// restart of the panel is still newer than what a page left open has.
    fn default() -> Self {
        Self {
            rev: now_ms(),
            players: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlayerInfo {
    n: i32,
    uuid: String,
    name: String,
    mode: &'static str,
    op_level: u8,
    joined_at_ms: i64,
}

impl PlayersFrame {
    /// 名单按编号排好了。 / The list is sorted by number.
    fn has(&self, n: i32) -> bool {
        let found = self.players.binary_search_by_key(&n, |player| player.n);
        found.is_ok()
    }
}

impl From<&Online> for PlayerInfo {
    fn from(online: &Online) -> Self {
        Self {
            n: online.id.0,
            uuid: online.uuid.to_string(),
            name: online.name.clone(),
            mode: online.mode,
            op_level: online.op_level,
            joined_at_ms: online.joined_ms,
        }
    }
}

/// 保留 `1/SCALE` 的精度，整数不带小数点。每秒都要发，能短就短。
/// Kept to `1/SCALE`, whole numbers without a point: this goes out every second.
#[derive(Debug, Clone, Copy)]
struct Short<const SCALE: u32>(f64);

impl<const SCALE: u32> Serialize for Short<SCALE> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let value = (self.0 * f64::from(SCALE)).round() / f64::from(SCALE);
        if value.fract() == 0.0 {
            serializer.serialize_i64(value as i64)
        } else {
            serializer.serialize_f64(value)
        }
    }
}

type Tenths = Short<10>;
type Hundredths = Short<100>;

fn millis(time: Duration) -> Hundredths {
    Short(time.as_secs_f64() * 1e3)
}

/// 界面上的 `LivePlayerRow`，先后一样。 / `LivePlayerRow` in the UI, in the same order.
type Row = (
    i32,
    usize,
    Tenths,
    Option<Tenths>,
    Tenths,
    Option<Tenths>,
    Option<Tenths>,
    Option<i32>,
    Option<i32>,
    i32,
    u32,
    u8,
);

const ASLEEP: u8 = 1;
const DEAD: u8 = 2;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct LivePlayersFrame {
    at_ms: i64,
    rev: u64,
    dims: [&'static str; DIMENSIONS.len()],
    rows: Vec<Row>,
    stale: Vec<(u32, u64)>,
}

impl LivePlayersFrame {
    /// 只留名单上有的人，这样和它写的 `rev` 永远对得上：帧是一秒前拼的，这中间可能有人走了。
    /// Keeps only who is on the list, so that `rev` always holds: the frame may be older than the
    /// last departure.
    fn new(at_ms: i64, live: &LivePlayers, list: &PlayersFrame) -> Self {
        let rows = live.rows.iter().filter(|row| list.has(row.id.0));
        Self {
            at_ms,
            rev: list.rev,
            dims: DIMENSIONS,
            rows: rows
                .map(|row| {
                    let known = !row.only_chunk;
                    let flags = u8::from(row.asleep) * ASLEEP + u8::from(row.dead) * DEAD;
                    (
                        row.id.0,
                        row.dim.index(),
                        Short(row.position.x),
                        known.then_some(Short(row.position.y)),
                        Short(row.position.z),
                        known.then(|| Short(row.health.into())),
                        known.then(|| Short(row.max_health.into())),
                        known.then_some(row.food),
                        known.then_some(row.level),
                        row.latency,
                        row.island,
                        flags,
                    )
                })
                .collect(),
            stale: live
                .stale
                .iter()
                .map(|&(island, age)| (island, age.as_millis() as u64))
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct IslandsFrame {
    at_ms: i64,
    budget_ms: Hundredths,
    threads: usize,
    dims: [&'static str; DIMENSIONS.len()],
    islands: Vec<Island>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Island {
    id: u32,
    dim: usize,
    players: Vec<i32>,
    tps: Tenths,
    busy_ms: Hundredths,
    peak_ms: Hundredths,
    queue_ms: Hundredths,
    debt: u32,
    entities: Option<usize>,
    chunks: usize,
    state: IslandState,
    age_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    cells: Option<Arc<str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<[i32; 2]>,
}

impl IslandsFrame {
    fn new(at_ms: i64, live: &LiveIslands, list: &PlayersFrame) -> Self {
        let islands = live.rows.iter().map(|row| {
            let shape = row.shape.as_ref().map(|chunks| Cells::of(chunks));
            let players = row.players.iter().map(|player| player.0);
            Island {
                id: row.id,
                dim: row.dim.index(),
                players: players.filter(|&n| list.has(n)).collect(),
                tps: Short(row.tps),
                busy_ms: millis(row.busy),
                peak_ms: millis(row.peak),
                queue_ms: millis(row.queued),
                debt: row.debt,
                entities: row.entities,
                chunks: row.chunks,
                state: row.state,
                age_ms: row.age.as_millis() as u64,
                origin: shape.as_ref().and_then(|cells| cells.origin),
                cells: shape.map(|cells| cells.data.into()),
            }
        });
        Self {
            at_ms,
            budget_ms: millis(live.budget),
            threads: live.threads,
            dims: DIMENSIONS,
            islands: islands.collect(),
        }
    }

    /// 去掉 `before` 里已经有、没变过的形状。 / Without the shapes that `before` had already.
    fn without_known(&self, before: &Self) -> Self {
        let known: HashMap<u32, &Island> = before.islands.iter().map(|all| (all.id, all)).collect();
        let mut news = self.clone();
        for island in &mut news.islands {
            if known.get(&island.id).is_some_and(|before| {
                (&before.cells, before.origin) == (&island.cells, island.origin)
            }) {
                (island.cells, island.origin) = (None, None);
            }
        }
        news
    }
}

/// 界面现在该看到的，都是全的。 / What the UI should be showing, all of it whole.
#[derive(Default)]
struct Shown {
    /// 第几次运行在往外推。开发重启时新旧两代会交叠一下，旧的不能擦掉新的。
    /// Which run is pushing. Two of them overlap for a moment in a dev restart, and the old one
    /// must not wipe what the new one pushed.
    run: u64,
    players: PlayersFrame,
    live: Option<LivePlayersFrame>,
    islands: Option<IslandsFrame>,
}

impl Shown {
    fn list(&mut self, host: &AppHandle, online: &[Online]) {
        self.players = PlayersFrame {
            rev: self.players.rev + 1,
            players: online.iter().map(PlayerInfo::from).collect(),
        };
        // 界面关着时推不出去是平常事。 / Nobody to push to is nothing unusual.
        let _ = emit(host, PLAYERS_EVENT, self.players.clone());
    }

    /// 推最近一帧里有人看的部分，`whole` 时岛的形状都带上。
    /// Push what is watched of the latest frame, with every island's shape for `whole`.
    fn frame(&mut self, host: &AppHandle, frame: Option<&Frame>, watched: Watched, whole: bool) {
        self.live = frame.filter(|_| watched.players).and_then(|frame| {
            let live = frame.players.as_ref()?;
            Some(LivePlayersFrame::new(frame.at_ms, live, &self.players))
        });
        if let Some(live) = &self.live {
            let _ = emit(host, LIVE_PLAYERS_EVENT, live.clone());
        }
        let before = self.islands.take();
        self.islands = frame.filter(|_| watched.islands).and_then(|frame| {
            let live = frame.islands.as_ref()?;
            Some(IslandsFrame::new(frame.at_ms, live, &self.players))
        });
        if let Some(islands) = &self.islands {
            let news = match before {
                Some(before) if !whole => islands.without_known(&before),
                _ => islands.clone(),
            };
            let _ = emit(host, ISLANDS_EVENT, news);
        }
    }
}

/// 一次运行推实况的那一段；跑完了（服务端停下时控制器会取消它）名单就空了。
/// One run's time of pushing. When it ends, cancelled by the controller as the server stops, the
/// list is empty.
struct Run<'a> {
    host: &'a AppHandle,
    watchers: &'a Watchers,
    number: u64,
}

impl<'a> Run<'a> {
    fn begin(host: &'a AppHandle, watchers: &'a Watchers) -> Self {
        let mut shown = watchers.shown();
        shown.run += 1;
        Self {
            host,
            watchers,
            number: shown.run,
        }
    }
}

impl Drop for Run<'_> {
    fn drop(&mut self) {
        let mut shown = self.watchers.shown();
        if shown.run == self.number {
            (shown.live, shown.islands) = (None, None);
            shown.list(self.host, &[]);
        }
    }
}

/// 跟着一次运行推实况：名单变了就推，有人看时约每秒推一次位置和各个岛。服务端停下时由
/// 控制器取消。
///
/// Push live data for one run: the player list when it changes, positions and islands about
/// once a second while watched. The controller cancels it when the server stops.
pub async fn follow(host: AppHandle, backend: Arc<Backend>, server: ServerHandle) {
    let watchers = &backend.watchers;
    let run = Run::begin(&host, watchers);
    let live = server.live();
    live.follow_roster();
    let mut roster: Option<Arc<Vec<Online>>> = None;
    let mut frame: Option<Arc<Frame>> = None;
    let mut list_due = Instant::now();
    loop {
        // 先登记再看，正好这时来的窗口才不会错过。
        // Registered before looking, so that a window coming right now is not missed.
        let joined = watchers.joined.notified();
        tokio::pin!(joined);
        joined.as_mut().enable();
        let watched = watchers.watched();
        live.watch(watched.players, watched.islands);
        let whole = watchers.whole.swap(false, Ordering::Relaxed);
        let latest = live.latest();
        let mut changed = roster.as_ref() != Some(&latest.roster);
        if changed && list_due <= Instant::now() {
            watchers.shown().list(run.host, &latest.roster);
            roster = Some(latest.roster);
            list_due = Instant::now() + LIST_EVERY;
            changed = false;
        }
        let same = match (&frame, &latest.frame) {
            (Some(before), Some(now)) => Arc::ptr_eq(before, now),
            (before, now) => before.is_none() && now.is_none(),
        };
        if whole || !same {
            let latest = latest.frame.as_deref();
            watchers.shown().frame(run.host, latest, watched, whole);
        }
        frame = latest.frame;
        tokio::select! {
            () = live.changed() => {}
            () = joined => {}
            () = tokio::time::sleep_until(list_due.into()), if changed => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_game::PlayerId;
    use mc_bamboo_server::live::{ChunkPos, DimId, IslandRow, PlayerRow, Vec3};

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

    /// 只有刚来的窗口、换了看的东西的窗口才要全的，每 10 秒续一次的不用。
    /// Only a new window, or one that looks at something else, needs everything; renewing does not.
    #[test]
    fn renewing_does_not_ask_for_everything_again() {
        let watchers = Watchers::default();
        let asked = || watchers.whole.swap(false, Ordering::Relaxed);
        watchers.renew("a".into(), vec![Topic::Islands]);
        assert!(asked());
        watchers.renew("a".into(), vec![Topic::Islands]);
        assert!(!asked());
        watchers.renew("a".into(), vec![Topic::Islands, Topic::Players]);
        assert!(asked());
        watchers.renew("a".into(), Vec::new());
        assert!(!asked());
    }

    fn online(ids: &[i32]) -> PlayersFrame {
        let player = |&n: &i32| PlayerInfo {
            n,
            uuid: "069a79f4-44e9-4726-a5be-fca90e38aaf5".to_owned(),
            name: "Steve".to_owned(),
            mode: "survival",
            op_level: 0,
            joined_at_ms: 1,
        };
        PlayersFrame {
            rev: 7,
            players: ids.iter().map(player).collect(),
        }
    }

    fn standing(id: i32) -> PlayerRow {
        PlayerRow {
            id: PlayerId(id),
            island: 0x1000_0002,
            dim: DimId::Nether,
            position: Vec3::new(-1234.56, 64.0, 0.04),
            only_chunk: false,
            health: 13.333,
            max_health: 20.0,
            food: 18,
            level: 30,
            latency: 42,
            asleep: false,
            dead: true,
        }
    }

    fn island(id: u32, chunks: &[(i32, i32)]) -> IslandRow {
        let shape = chunks.iter().map(|&(x, z)| ChunkPos::new(x, z)).collect();
        IslandRow {
            id,
            dim: DimId::Overworld,
            players: vec![PlayerId(3), PlayerId(4)],
            tps: 19.96,
            busy: Duration::from_micros(4567),
            peak: Duration::from_millis(12),
            queued: Duration::from_micros(3),
            debt: 0,
            entities: Some(57),
            chunks: chunks.len(),
            state: IslandState::Ok,
            age: Duration::ZERO,
            shape: Some(Arc::new(shape)),
        }
    }

    fn islands(rows: Vec<IslandRow>) -> IslandsFrame {
        let live = LiveIslands {
            budget: Duration::from_millis(50),
            threads: 7,
            rows,
        };
        IslandsFrame::new(1000, &live, &online(&[3]))
    }

    #[test]
    fn frames_read_like_the_types_of_the_ui() {
        let live = LivePlayers {
            rows: vec![standing(2), standing(3)],
            stale: vec![(0x1000_0002, Duration::from_millis(1234))],
        };
        // 2 号在这一帧拼好以后走了。 / Number 2 left after this frame was put together.
        let frame = LivePlayersFrame::new(1000, &live, &online(&[3]));
        let dims = json!([
            "minecraft:overworld",
            "minecraft:the_nether",
            "minecraft:the_end"
        ]);
        assert_eq!(
            json!(frame),
            json!({
                "atMs": 1000,
                "rev": 7,
                "dims": dims,
                "rows": [[3, 1, -1234.6, 64, 0, 13.3, 20, 18, 30, 42, 0x1000_0002, 2]],
                "stale": [[0x1000_0002, 1234]],
            })
        );
        // 岛早就卡住了，只知道人在哪个区块、岛占着哪些区块。
        // The island has been stuck for long: only chunks are known.
        let live = LivePlayers {
            rows: vec![PlayerRow {
                only_chunk: true,
                dead: false,
                ..standing(3)
            }],
            stale: Vec::new(),
        };
        let frame = json!(LivePlayersFrame::new(1000, &live, &online(&[3])));
        assert_eq!(
            frame["rows"],
            json!([[
                3,
                1,
                -1234.6,
                null,
                0,
                null,
                null,
                null,
                null,
                42,
                0x1000_0002,
                0
            ]])
        );
        let unknown = IslandRow {
            entities: None,
            ..island(5, &[(0, 0)])
        };
        assert_eq!(
            json!(islands(vec![unknown]))["islands"][0]["entities"],
            Value::Null
        );
        assert_eq!(
            json!(islands(vec![island(5, &[(0, 0), (1, 0)])])),
            json!({
                "atMs": 1000,
                "budgetMs": 50,
                "threads": 7,
                "dims": dims,
                "islands": [{
                    "id": 5, "dim": 0, "players": [3], "tps": 20, "busyMs": 4.57, "peakMs": 12,
                    "queueMs": 0, "debt": 0, "entities": 57, "chunks": 2, "state": "ok", "ageMs": 0,
                    "cells": "AAAAAAMA",
                }],
            })
        );
        assert_eq!(
            json!(online(&[3])),
            json!({ "rev": 7, "players": [{
                "n": 3, "uuid": "069a79f4-44e9-4726-a5be-fca90e38aaf5", "name": "Steve",
                "mode": "survival", "opLevel": 0, "joinedAtMs": 1,
            }] })
        );
        assert_eq!(json!(IslandState::Stuck), "stuck");
    }

    #[test]
    fn a_shape_goes_out_only_when_it_changed() {
        let far = 30_000_000 >> 4;
        let before = islands(vec![island(1, &[(0, 0)]), island(2, &[(far, 0)])]);
        // 1 号没变，2 号多了一块，3 号是新的。 / Number 1 is the same, 2 has grown, 3 is new.
        let now = islands(vec![
            island(1, &[(0, 0)]),
            island(2, &[(far, 0), (far, 1)]),
            island(3, &[(0, 0)]),
        ]);
        let news = now.without_known(&before);
        let sent = |frame: &IslandsFrame| {
            let islands = frame.islands.iter();
            islands
                .map(|island| (island.cells.is_some(), island.origin.is_some()))
                .collect::<Vec<_>>()
        };
        assert_eq!(sent(&news), [(false, false), (true, true), (true, false)]);
        assert_eq!(sent(&now), [(true, false), (true, true), (true, false)]);
        assert_eq!(sent(&now.without_known(&now)), [(false, false); 3]);
    }

    /// 面板那一边能造出收事件的一方，推送的先后在这里看。
    /// The panel's host can be made in a test, so the order of pushes is checked there.
    #[cfg(feature = "panel")]
    mod pushed {
        use tokio::sync::broadcast;

        use super::*;

        fn host() -> (AppHandle, broadcast::Receiver<axum::body::Bytes>) {
            let (events, receiver) = broadcast::channel(16);
            let root = std::env::temp_dir();
            (AppHandle { root, events }, receiver)
        }

        fn sent(receiver: &mut broadcast::Receiver<axum::body::Bytes>) -> Vec<(String, Value)> {
            let lines = std::iter::from_fn(|| receiver.try_recv().ok());
            lines
                .map(|line| serde_json::from_slice(&line).unwrap())
                .collect()
        }

        #[test]
        fn the_list_is_emptied_by_its_own_run_only() {
            let (host, mut events) = host();
            let watchers = Watchers::default();
            let start = watchers.players().rev;
            let list = |watchers: &Watchers| {
                let online = [Online {
                    id: PlayerId(1),
                    uuid: Default::default(),
                    name: "Steve".to_owned(),
                    mode: "survival",
                    op_level: 0,
                    joined_ms: 1,
                }];
                watchers.shown().list(&host, &online);
            };
            let old = Run::begin(&host, &watchers);
            list(&watchers);
            // 开发重启：新的一代已经在推了，旧的才收尾。
            // A dev restart: the new generation pushes already when the old one is done.
            let new = Run::begin(&host, &watchers);
            list(&watchers);
            let shown = || {
                let latest = watchers.players();
                (latest.rev - start, latest.players.len())
            };
            drop(old);
            assert_eq!(shown(), (2, 1));
            drop(new);
            assert_eq!(shown(), (3, 0));
            let revs: Vec<_> = sent(&mut events)
                .into_iter()
                .map(|(name, list)| {
                    assert_eq!(name, PLAYERS_EVENT);
                    list["rev"].as_u64().unwrap() - start
                })
                .collect();
            assert_eq!(revs, [1, 2, 3]);
        }

        #[test]
        fn a_tab_that_fell_behind_gets_every_shape() {
            let (host, mut events) = host();
            let watchers = Watchers::default();
            let watched = Watched {
                players: true,
                islands: true,
            };
            let push = |at_ms, whole| {
                let frame = Frame {
                    at_ms,
                    players: Some(LivePlayers::default()),
                    islands: Some(LiveIslands {
                        budget: Duration::from_millis(50),
                        threads: 1,
                        rows: vec![island(1, &[(0, 0)])],
                    }),
                };
                let mut shown = watchers.shown();
                shown.frame(&host, Some(&frame), watched, whole);
            };
            let has_shape = |frame: &Value| frame["islands"][0].get("cells").is_some();
            push(1, false);
            push(2, false);
            push(3, true);
            let events = sent(&mut events);
            let shapes: Vec<bool> = events
                .iter()
                .filter(|(name, _)| name == ISLANDS_EVENT)
                .map(|(_, frame)| has_shape(frame))
                .collect();
            assert_eq!(shapes, [true, false, true]);
            push(4, false);
            let caught_up = watchers.catch_up();
            let names: Vec<&str> = caught_up.iter().map(|(name, _)| *name).collect();
            assert_eq!(names, [PLAYERS_EVENT, LIVE_PLAYERS_EVENT, ISLANDS_EVENT]);
            assert!(has_shape(&caught_up[2].1) && caught_up[2].1["atMs"] == 4);
            // 没人看了，也就没有要补的。 / Once nobody looks there is nothing to catch up on.
            watchers
                .shown()
                .frame(&host, None, Watched::default(), false);
            assert_eq!(watchers.catch_up().len(), 1);
        }
    }
}
