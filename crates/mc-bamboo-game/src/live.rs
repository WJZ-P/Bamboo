//! 实况：谁在线、各人在哪、各个岛忙不忙，给管理界面看。
//!
//! 没人看的时候，世界线程每刻只多读一个原子数。有人看时约每秒拼一帧：岛在自己那一刻的末尾、
//! 在自己的线程上把玩家和区块抄一份（[`Sample`]，搭卡顿诊断的便签，见 [`crate::lag`]），回来时
//! 带给主控；主控补上延迟和忙不忙，放进 [`LiveFeed`]。不为它等岛，也不为它让岛多停一次：拼的
//! 时候还在外面跑的岛用它上一次抄的，注明是多久以前。
//!
//! 在线名单（[`Online`]）另走一路，有人进出、改模式、改权限时才换。
//!
//! Live data for the admin UI: who is online, where they are and how busy each island is.
//!
//! While nobody looks, the world thread reads one more atomic per tick. While someone does, a
//! frame is put together about once a second: each island copies its players and chunks at the end
//! of one of its own ticks, on its own thread ([`Sample`], riding on the note of the lag watch,
//! see [`crate::lag`]), and the master adds latency and load and puts the frame into the
//! [`LiveFeed`]. It neither waits for islands nor parks them once more: one still running is shown
//! as it last was, with how long ago that is.
//!
//! The list of who is online ([`Online`]) goes separately, only when it changes.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

// 帧里用到的类型，看的一方照这里的名字用。 / Types a frame is made of, named here for whoever reads it.
pub use mc_bamboo_core::{ChunkPos, DimId, Vec3};
use mc_bamboo_data::registries::attribute;
use mc_bamboo_world::director::RegionId;
use serde::Serialize;
use uuid::Uuid;

use crate::{
    global::Global,
    inbound::PlayerId,
    island::{Islands, dim_of},
    lag::{Counted, Errand, LagSpot, LagWatch, STUCK},
    player::Player,
    region::Region,
};

/// 两帧之间大约这么久。 / About how long between two frames.
const EVERY: Duration = Duration::from_secs(1);
/// 刚有人来看时第一帧来得快一点，够数出几刻就行。
/// The first frame comes sooner, once a few ticks have been counted.
const FIRST: Duration = Duration::from_millis(250);

const ROSTER: u32 = 1;
const PLAYERS: u32 = 2;
const ISLANDS: u32 = 4;
const SURVEYS: u32 = 8;
/// 世界线程已经走了，没人会再回答。 / The world thread is gone; nobody will answer.
const CLOSED: u32 = 16;

/// 名单上的一个人。 / One player on the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Online {
    /// 这个进程里不重用。 / Never reused within the process.
    pub id: PlayerId,
    pub uuid: Uuid,
    pub name: String,
    /// `survival` 这样的官方名字。 / The official name, such as `survival`.
    pub mode: &'static str,
    pub op_level: u8,
    /// 进到世界里的时刻（Unix 毫秒）。 / When they entered the world, in Unix milliseconds.
    pub joined_ms: i64,
}

/// 一名玩家这一秒在哪、怎么样。 / Where a player is this second, and how they do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerRow {
    pub id: PlayerId,
    pub island: RegionId,
    pub dim: DimId,
    pub position: Vec3,
    pub health: f32,
    pub max_health: f32,
    pub food: i32,
    pub level: i32,
    /// 毫秒。 / In milliseconds.
    pub latency: i32,
    pub asleep: bool,
    /// 死了，等着重生。 / Dead and not respawned yet.
    pub dead: bool,
}

impl PlayerRow {
    /// 岛和延迟由主控补。 / The master fills in the island and the latency.
    fn of(player: &Player) -> Self {
        Self {
            id: player.id,
            island: 0,
            dim: player.dim,
            position: player.position(),
            health: player.health.health,
            max_health: player.attributes.value(attribute::MAX_HEALTH) as f32,
            food: player.health.food.food_level,
            level: player.experience.level,
            latency: 0,
            asleep: player.sleep.is_some(),
            dead: player.dead,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum IslandState {
    Ok,
    /// 卡顿诊断正在报它。 / The lag watch is reporting it.
    Slow,
    /// 一刻跑了好几秒还没回来。 / One tick has been running for seconds.
    Stuck,
}

/// 一个岛这一秒怎么样。 / How an island did this second.
#[derive(Clone, Debug)]
pub struct IslandRow {
    pub id: RegionId,
    pub dim: DimId,
    pub players: Vec<PlayerId>,
    pub tps: f64,
    /// 每刻平均。 / Mean of a tick.
    pub busy: Duration,
    pub peak: Duration,
    /// 每刻平均等线程多久。 / Mean wait for a thread before a tick.
    pub queued: Duration,
    /// 落后几刻。 / Ticks behind.
    pub debt: u32,
    pub entities: usize,
    pub chunks: usize,
    pub state: IslandState,
    /// 实体、区块和形状是多久以前数的。 / How long ago entities, chunks and shape were taken.
    pub age: Duration,
    /// 加载着的区块，不排序；还没数过是空的。 / The loaded chunks, unsorted; `None` if never taken.
    pub shape: Option<Arc<Vec<ChunkPos>>>,
}

#[derive(Clone, Debug, Default)]
pub struct LivePlayers {
    pub rows: Vec<PlayerRow>,
    /// 还在外面跑的岛，和它上面的人是多久以前的样子。
    /// Islands still running, and how long ago their players looked like this.
    pub stale: Vec<(RegionId, Duration)>,
}

#[derive(Clone, Debug)]
pub struct LiveIslands {
    /// 一刻的上限。 / The time a tick may take.
    pub budget: Duration,
    /// 跑岛的线程有几条。 / How many threads run islands.
    pub threads: usize,
    pub rows: Vec<IslandRow>,
}

/// 一帧。没人看的那一半是空的。 / One frame; the half nobody watches is `None`.
#[derive(Clone, Debug)]
pub struct Frame {
    /// Unix 毫秒。 / Unix milliseconds.
    pub at_ms: i64,
    pub players: Option<LivePlayers>,
    pub islands: Option<LiveIslands>,
}

/// 一个岛里有什么。 / What is on an island.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IslandSurvey {
    pub at_ms: i64,
    pub entities: usize,
    /// 每种几个，多的在前。 / How many of each kind, most first.
    pub kinds: Vec<Counted>,
    /// 最重的几处，重的在前。 / The heaviest spots, worst first.
    pub spots: Vec<LagSpot>,
}

/// 最近一份名单和最近一帧。换了没有，比指针就知道。
/// The latest list and frame. Comparing pointers tells whether they changed.
#[derive(Clone, Default)]
pub struct Latest {
    pub roster: Arc<Vec<Online>>,
    pub frame: Option<Arc<Frame>>,
}

type Answer = Box<dyn FnOnce(Option<IslandSurvey>) + Send>;

/// 世界线程和看的一方之间的一格。世界线程只试着拿锁，拿不到就下次再说。
///
/// The slot between the world thread and whoever looks. The world thread only tries its locks and
/// comes back later when one is taken.
pub struct LiveFeed {
    /// 要什么，每刻读一次。 / What is asked for, read once per tick.
    asked: AtomicU32,
    latest: Mutex<Latest>,
    surveys: Mutex<Vec<(RegionId, Answer)>>,
    changed: Box<dyn Fn() + Send + Sync>,
}

impl LiveFeed {
    /// `changed` 在世界线程上被叫，不能等待也不能做 IO。
    /// `changed` is called on the world thread and must neither block nor do IO.
    pub fn new(changed: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            asked: AtomicU32::new(0),
            latest: Mutex::default(),
            surveys: Mutex::default(),
            changed: Box::new(changed),
        }
    }

    /// 从现在起跟着在线名单，变了就换一份。 / From now on, follow the list of who is online.
    pub fn follow_roster(&self) {
        self.asked.fetch_or(ROSTER, Ordering::Relaxed);
    }

    /// 现在有人在看哪几样；都没人看就停。 / What is being watched now; nothing stops the frames.
    pub fn watch(&self, players: bool, islands: bool) {
        let watched = u32::from(players) * PLAYERS + u32::from(islands) * ISLANDS;
        self.asked
            .update(Ordering::Relaxed, Ordering::Relaxed, |asked| {
                (asked & !(PLAYERS | ISLANDS)) | watched
            });
    }

    pub fn latest(&self) -> Latest {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 请岛 `id` 在自己的下一刻里数一数，不等别的岛。`answer` 在世界线程上叫；岛没了给 `None`，
    /// 世界停了就不叫、直接丢掉。
    ///
    /// Ask island `id` to count what it holds during its own next tick, whatever the others do.
    /// `answer` runs on the world thread, with `None` when the island is gone; it is dropped
    /// uncalled once the world has stopped.
    pub fn survey(&self, id: RegionId, answer: impl FnOnce(Option<IslandSurvey>) + Send + 'static) {
        let mut surveys = self.surveys.lock().unwrap_or_else(PoisonError::into_inner);
        // 位在锁里改，世界线程清它的时候才不会漏掉刚放进来的。
        // The bit changes under the lock, so clearing it never misses what was just put in.
        if self.asked.load(Ordering::Relaxed) & CLOSED == 0 {
            surveys.push((id, Box::new(answer)));
            self.asked.fetch_or(SURVEYS, Ordering::Relaxed);
        }
    }

    fn take_surveys(&self, into: &mut Vec<(RegionId, Answer)>) {
        if let Ok(mut surveys) = self.surveys.try_lock() {
            self.asked.fetch_and(!SURVEYS, Ordering::Relaxed);
            into.append(&mut surveys);
        }
    }

    /// 放进去了没有。 / Whether it went in.
    fn put(&self, change: impl FnOnce(&mut Latest)) -> bool {
        let Ok(mut latest) = self.latest.try_lock() else {
            return false;
        };
        change(&mut latest);
        drop(latest);
        (self.changed)();
        true
    }

    fn close(&self) {
        let mut surveys = self.surveys.lock().unwrap_or_else(PoisonError::into_inner);
        self.asked.fetch_or(CLOSED, Ordering::Relaxed);
        surveys.clear();
    }
}

/// 岛抄下来的样子。 / What an island looked like.
struct Seen {
    at: Instant,
    entities: usize,
    chunks: usize,
    /// 没人看岛的时候没抄。 / Not taken while nobody watches islands.
    shape: Option<Arc<Vec<ChunkPos>>>,
}

/// 岛在自己那一刻末尾抄的一份。 / What an island writes down at the end of one of its ticks.
pub(crate) struct Sample {
    asked: u32,
    rows: Vec<PlayerRow>,
    seen: Option<Seen>,
}

impl Sample {
    fn asking(asked: u32) -> Self {
        Self {
            asked,
            rows: Vec::new(),
            seen: None,
        }
    }

    pub(crate) fn take(&mut self, region: &Region) {
        if self.asked & PLAYERS != 0 {
            let players = region.players.values();
            self.rows
                .extend(players.map(|player| PlayerRow::of(player)));
        }
        let chunks = region.chunks.loaded_count().unwrap_or(0);
        self.seen = Some(Seen {
            at: Instant::now(),
            entities: region.entities.len(),
            chunks,
            shape: (self.asked & ISLANDS != 0).then(|| {
                let mut shape = Vec::with_capacity(chunks);
                shape.extend(region.chunks.loaded_unordered());
                Arc::new(shape)
            }),
        });
    }
}

/// 一个岛从上一帧到现在跑的刻。 / The ticks an island ran since the last frame.
#[derive(Clone, Copy)]
struct Runs {
    /// 第一刻是什么时候跑完的。 / When the first of them was done.
    first: Instant,
    ticks: u32,
    busy: Duration,
    peak: Duration,
    queued: Duration,
}

impl Runs {
    fn starting(first: Instant) -> Self {
        Self {
            first,
            ticks: 0,
            busy: Duration::ZERO,
            peak: Duration::ZERO,
            queued: Duration::ZERO,
        }
    }

    /// `since` 是这一段从什么时候开始；半路才有的岛没有，从它的第一刻算起，免得刚分出来就显得
    /// 很慢。
    ///
    /// `since` is when the span began. An island that appeared halfway has none and counts from its
    /// first tick, or it would look slow for having just split off.
    fn tps(&self, since: Option<Instant>, now: Instant, budget: Duration) -> f64 {
        let ran = match since {
            Some(since) => now.saturating_duration_since(since),
            None => now.saturating_duration_since(self.first) + budget,
        };
        f64::from(self.ticks) / ran.as_secs_f64().max(1e-3)
    }

    /// `total` 平均到每刻。 / `total` per tick.
    fn mean(&self, total: Duration) -> Duration {
        total / self.ticks.max(1)
    }
}

/// 拼一帧时的一个岛：停放着，或者已经在外面跑了 `running`。
/// An island while a frame is made: parked, or out for `running` by now.
struct Place<'a> {
    id: RegionId,
    region: Option<&'a Region>,
    running: Duration,
}

/// 主控手里的取样器，只由世界线程碰。 / The master's sampler, touched by the world thread only.
pub(crate) struct Sampler {
    feed: Arc<LiveFeed>,
    /// 上一次读到有人在看什么。 / What was being watched at the last read.
    asked: u32,
    /// 放出去的名单是第几版。 / The version of the list that was put out last.
    roster: Option<u64>,
    /// 上一帧的时刻，从这时起数刻。 / When the last frame was made; ticks are counted from here.
    since: Instant,
    due: Instant,
    /// 正在为下一帧请岛抄，从这时起；这之后抄的才算新。
    /// Islands are being asked for the next frame since this moment; only later copies are fresh.
    round: Option<Instant>,
    /// 最近一次拆合岛是什么时候：之前抄的不算新，免得同一块地画两次或者漏掉。
    /// When islands were last split or merged. Copies from before are not fresh, so that no area
    /// shows twice or not at all.
    regrouped: Option<Instant>,
    /// 最近一轮请过的岛，一轮都没开过就是空的。晚回来的岛要等它再派出去时才请得到。
    /// Islands asked in the latest round, `None` before the first. A late one is asked when it
    /// next goes out.
    invited: Option<BTreeSet<RegionId>>,
    /// 上一帧里的岛；新来的没有跑满这一段，刻率另算。
    /// Islands in the last frame. A new one has not run the whole time and its rate is worked out
    /// apart.
    known: BTreeSet<RegionId>,
    runs: BTreeMap<RegionId, Runs>,
    seen: BTreeMap<RegionId, Seen>,
    /// 按人记而不是按岛记：人换了岛、岛拆了合了都照样找得到。
    /// Kept by player rather than island, so crossings, splits and merges lose nobody.
    rows: BTreeMap<PlayerId, PlayerRow>,
    surveys: Vec<(RegionId, Answer)>,
    /// 测试专用：岛没带着抄好的回来、由主控抄了几次。
    /// Test only: how often the master had to copy an island that brought no copy back.
    #[cfg(test)]
    pub(crate) copied_by_master: usize,
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.feed.close();
    }
}

impl Sampler {
    pub(crate) fn new(feed: Arc<LiveFeed>) -> Self {
        let now = Instant::now();
        Self {
            feed,
            asked: 0,
            roster: None,
            since: now,
            due: now,
            round: None,
            regrouped: None,
            invited: None,
            known: BTreeSet::new(),
            runs: BTreeMap::new(),
            seen: BTreeMap::new(),
            rows: BTreeMap::new(),
            surveys: Vec::new(),
            #[cfg(test)]
            copied_by_master: 0,
        }
    }

    /// 主控跑完一刻。返回真就该拼一帧了（[`Self::publish`]）。
    /// The master finished a tick. True: put a frame together with [`Self::publish`].
    pub(crate) fn tick(&mut self, now: Instant, global: &Global) -> bool {
        // 没人看时，这一次读和几次比较就是全部。
        // While nobody looks, this read and a few comparisons are all there is.
        let asked = self.feed.asked.load(Ordering::Relaxed);
        if asked & SURVEYS != 0 {
            self.feed.take_surveys(&mut self.surveys);
        }
        if asked & ROSTER != 0 && self.roster != Some(global.roster_version()) {
            let online = Arc::new(global.online());
            if self.feed.put(|latest| latest.roster = online) {
                self.roster = Some(global.roster_version());
            }
        }
        let before = std::mem::replace(&mut self.asked, asked & (PLAYERS | ISLANDS));
        if self.asked & !before != 0 {
            // 开始看了，或者多看一样，手里的都没抄过它：重新来一轮。
            // Someone started to look, or at one more thing that nothing at hand has: begin a new
            // round.
            self.round = None;
            self.invited = None;
            self.due = now + FIRST;
        }
        if before == 0 {
            self.since = now;
        }
        if self.asked == 0 {
            if before != 0 {
                self.forget();
            }
            return false;
        }
        if self.round.is_some() {
            return true;
        }
        if self.due <= now + global.tick_rate.interval {
            // 从这时起派出去的岛，下一刻末尾带着抄好的回来。
            // Islands sent out from here are back with their copies by the end of the next tick.
            self.round = Some(now);
            self.invited = Some(BTreeSet::new());
        }
        false
    }

    /// 测试专用：下一帧马上就到点。 / Test only: the next frame is due now.
    #[cfg(test)]
    pub(crate) fn hurry(&mut self) {
        self.due = self.since;
    }

    #[cfg(test)]
    pub(crate) fn blank_sample(&self) -> Sample {
        Sample::asking(self.asked)
    }

    /// 没人看，也没有要数的岛。 / Nobody looks and no island waits to be counted.
    pub(crate) fn idle(&self) -> bool {
        self.asked == 0 && self.surveys.is_empty()
    }

    /// 没人看了：旧的一帧也收走，下次来看的人不会先看到它。
    /// Nobody looks any more. The old frame goes too, so that whoever looks next is not shown it.
    fn forget(&mut self) {
        self.round = None;
        self.invited = None;
        self.known.clear();
        self.runs.clear();
        self.seen.clear();
        self.rows.clear();
        self.feed.put(|latest| latest.frame = None);
    }

    /// 派岛之前：要抄的、要数的写进它的便签。
    /// Before an island goes out: note what it should write down or count.
    pub(crate) fn errand(
        &mut self,
        id: RegionId,
        errand: Option<Box<Errand>>,
    ) -> Option<Box<Errand>> {
        let copy = self
            .invited
            .as_mut()
            .is_some_and(|invited| invited.insert(id));
        let survey = self.surveys.iter().any(|&(asked, _)| asked == id);
        if !copy && !survey {
            return errand;
        }
        let mut errand = errand.unwrap_or_default();
        errand.survey |= survey;
        errand.sample = copy.then(|| Sample::asking(self.asked));
        Some(errand)
    }

    /// 岛跑完一刻回来了，`finished` 是跑完的时刻。
    /// An island is back from a tick that ended at `finished`.
    pub(crate) fn island_ran(
        &mut self,
        id: RegionId,
        queued: Duration,
        busy: Duration,
        finished: Instant,
        errand: Option<&mut Errand>,
    ) {
        if self.asked != 0 {
            let runs = self.runs.entry(id).or_insert(Runs::starting(finished));
            runs.ticks += 1;
            runs.busy += busy;
            runs.peak = runs.peak.max(busy);
            runs.queued += queued;
        }
        let Some(errand) = errand else {
            return;
        };
        if let Some(sample) = errand.sample.take() {
            self.keep(id, sample);
        }
        if let Some(found) = &errand.found {
            self.answer(id, || Some(found.report()));
        }
    }

    fn keep(&mut self, id: RegionId, sample: Sample) {
        if let Some(seen) = sample.seen
            && self.asked != 0
        {
            self.seen.insert(id, seen);
            let rows = sample.rows.into_iter();
            self.rows.extend(rows.map(|row| (row.id, row)));
        }
    }

    /// 刚拆合过：停放着的岛拼的时候重新抄。旧的留着，马上又派出去、迟迟不回来的岛还用得上。
    /// Islands were just split or merged, so the parked ones are copied again for the next frame.
    /// The old copies stay for an island that goes out again and is late.
    pub(crate) fn islands_changed(&mut self) {
        if self.asked != 0 {
            self.regrouped = Some(Instant::now());
        }
    }

    /// 拼一帧放出去，重新开始数。 / Put a frame together, send it and start counting anew.
    pub(crate) fn publish(
        &mut self,
        now: Instant,
        threads: usize,
        islands: &Islands,
        global: &Global,
        lag: Option<&LagWatch>,
    ) {
        let round = self.round.take().max(self.regrouped);
        let mut players = (self.asked & PLAYERS != 0).then(LivePlayers::default);
        let mut rows = (self.asked & ISLANDS != 0).then(Vec::new);
        for id in islands.ids() {
            let away = islands.away(id);
            let place = Place {
                id,
                region: match away {
                    Some(_) => None,
                    None => islands.get(id).map(|island| &island.region),
                },
                running: away.map_or(Duration::ZERO, |away| {
                    now.saturating_duration_since(away.dispatched)
                }),
            };
            let fresh = self.seen.get(&id).is_some_and(|seen| {
                round.is_some_and(|round| seen.at >= round)
                    && (seen.shape.is_some() || rows.is_none())
            });
            if let Some(region) = place.region
                && !fresh
            {
                // 没派出去过（空服暂停）、刚建的、刚拆合的：反正停放着，主控自己抄。
                // Not sent out (a paused server), just created, split or merged: it is parked
                // anyway, so the master copies it.
                let mut sample = Sample::asking(self.asked);
                sample.take(region);
                self.keep(id, sample);
                #[cfg(test)]
                {
                    self.copied_by_master += 1;
                }
            }
            let age = match self.seen.get(&id) {
                _ if place.region.is_some() => Duration::ZERO,
                Some(seen) => now.saturating_duration_since(seen.at),
                None => place.running,
            };
            // 刚走的人可能还没从岛上收拾掉，名单说了算。
            // Someone who just left may still be on the island for a moment; the list decides.
            let online = |&player: &PlayerId| global.is_online(player);
            let members: Vec<PlayerId> = match place.region {
                Some(region) => region.players.keys().copied().filter(online).collect(),
                None => {
                    let away = islands.players_away_on(id).iter();
                    away.copied().filter(online).collect()
                }
            };
            if let Some(live) = &mut players {
                let shown = members.iter();
                let shown = shown.filter_map(|&player| self.player_row(player, &place, global));
                live.rows.extend(shown);
                if place.region.is_none() && !fresh && !members.is_empty() {
                    live.stale.push((id, age));
                }
            }
            if let Some(rows) = &mut rows {
                let reported = lag.is_some_and(|lag| lag.reports(id));
                let row = IslandRow {
                    players: members,
                    debt: islands.debt(id),
                    age,
                    state: match place.running {
                        running if running >= STUCK => IslandState::Stuck,
                        _ if reported => IslandState::Slow,
                        _ => IslandState::Ok,
                    },
                    ..self.island_row(&place, now, global.tick_rate.interval)
                };
                // 家岛一直在，常常是空的。 / The home island always exists and is often empty.
                if !row.players.is_empty() || row.entities > 0 || row.chunks > 0 {
                    rows.push(row);
                }
            }
        }
        self.known = rows.iter().flatten().map(|row| row.id).collect();
        self.rows.retain(|&id, _| global.is_online(id));
        self.seen.retain(|&id, _| islands.contains(id));
        self.runs.clear();
        self.since = now;
        self.due = now + EVERY;
        let frame = Arc::new(Frame {
            at_ms: crate::admin::now_millis(),
            players,
            islands: rows.map(|rows| LiveIslands {
                budget: global.tick_rate.interval,
                threads,
                rows,
            }),
        });
        // 正好有人在读就算了，下一帧一秒后就到。
        // Skipped when someone happens to be reading: the next one is a second away.
        self.feed.put(|latest| latest.frame = Some(frame));
    }

    fn player_row(&self, id: PlayerId, place: &Place<'_>, global: &Global) -> Option<PlayerRow> {
        let dim = dim_of(place.id);
        // 刚换了维度的，抄下的坐标还是那一边的。
        // One who just changed dimension was copied with the other side's coordinates.
        let copied = self.rows.get(&id).filter(|row| row.dim == dim).copied();
        let row = copied.or_else(|| {
            // 抄完以后才来的。 / Came after the copy was taken.
            let player = place.region?.players.get(&id)?;
            Some(PlayerRow::of(player))
        })?;
        Some(PlayerRow {
            island: place.id,
            latency: global.latency(id)?,
            ..row
        })
    }

    /// 岛自己的那些数；谁在上面、慢不慢由调用方填。
    /// The island's own numbers; the caller fills in who is on it and how it is doing.
    fn island_row(&self, place: &Place<'_>, now: Instant, budget: Duration) -> IslandRow {
        let &Place { id, running, .. } = place;
        let seen = self.seen.get(&id);
        let runs = self.runs.get(&id);
        let since = self.known.contains(&id).then_some(self.since);
        IslandRow {
            id,
            dim: dim_of(id),
            players: Vec::new(),
            tps: runs.map_or(0.0, |runs| runs.tps(since, now, budget)),
            // 一刻都没跑完时，手上这一刻至少已经这么久了。
            // With no finished tick, the one under way has taken at least this long.
            busy: runs.map_or(running, |runs| runs.mean(runs.busy)),
            peak: runs.map_or(running, |runs| runs.peak.max(running)),
            queued: runs.map_or(Duration::ZERO, |runs| runs.mean(runs.queued)),
            debt: 0,
            entities: seen.map_or(0, |seen| seen.entities),
            chunks: seen.map_or(0, |seen| seen.chunks),
            state: IslandState::Ok,
            age: Duration::ZERO,
            shape: seen.and_then(|seen| seen.shape.clone()),
        }
    }

    fn answer(&mut self, id: RegionId, found: impl Fn() -> Option<IslandSurvey>) {
        for (_, answer) in self.surveys.extract_if(.., |(asked, _)| *asked == id) {
            answer(found());
        }
    }

    /// 等着数的岛：没了的马上说没了；空服暂停时岛不派出去，就地数。
    /// Islands waiting to be counted: say so at once when one is gone. While the server is paused
    /// none goes out, so count it where it stands.
    pub(crate) fn settle_surveys(&mut self, islands: &Islands, paused: bool) {
        if self.surveys.is_empty() {
            return;
        }
        let gone = |(id, _): &mut (RegionId, Answer)| !islands.contains(*id);
        for (_, answer) in self.surveys.extract_if(.., gone) {
            answer(None);
        }
        if paused {
            for id in islands.parked_ids() {
                self.answer(id, || {
                    let region = &islands.get(id)?.region;
                    Some(crate::lag::count(region).report())
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_island_that_appeared_halfway_is_not_slow_for_it() {
        let begin = Instant::now();
        let at = |ms: u64| begin + Duration::from_millis(ms);
        let budget = Duration::from_millis(50);
        let mut runs = Runs::starting(at(850));
        runs.ticks = 4;
        assert_eq!(runs.tps(None, at(1000), budget), 20.0);
        assert_eq!(runs.tps(Some(begin), at(1000), budget), 4.0);
        // 第一帧就是一个刚跑完一刻的岛。 / A frame made right after its very first tick.
        runs = Runs::starting(at(1000));
        runs.ticks = 1;
        assert_eq!(runs.tps(None, at(1000), budget), 20.0);
    }

    #[test]
    fn watching_something_else_keeps_the_other_requests() {
        let feed = LiveFeed::new(|| {});
        feed.follow_roster();
        feed.survey(1, |_| {});
        feed.watch(true, false);
        feed.watch(false, true);
        let asked = feed.asked.load(Ordering::Relaxed);
        assert_eq!(asked, ROSTER | SURVEYS | ISLANDS);
        let mut surveys = Vec::new();
        let reading = feed.surveys.lock().unwrap();
        feed.take_surveys(&mut surveys);
        assert!(surveys.is_empty(), "锁着就下次再拿");
        drop(reading);
        feed.take_surveys(&mut surveys);
        assert_eq!(surveys.len(), 1);
        assert_eq!(feed.asked.load(Ordering::Relaxed), ROSTER | ISLANDS);
        // 有人正在读的时候世界线程不等。 / The world thread does not wait for a reader.
        let reading = feed.latest.lock().unwrap();
        assert!(!feed.put(|_| panic!("没拿到锁")));
        drop(reading);
        assert!(feed.put(|_| {}));
    }
}
