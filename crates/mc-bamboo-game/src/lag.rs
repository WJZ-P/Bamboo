//! 「为什么卡」的取证：世界跟不上时，时间花在哪几类活上、哪一处最重、附近有谁。
//!
//! 平时只做加法和比较：每刻把主控这一刻的长短记进一个约 2 秒的窗口，岛落座时看它有没有
//! 超过一刻的时长。连着两个窗口跟不上才动真格：请最慢的几个岛在自己的下一刻里顺手数一遍
//! 实体、给方块侧的每次触发计时（`Survey`），再把证据交给 [`LagWatch::send`]。读系统信息、
//! 判断原因和写日志都在收的那一头做，世界线程不等。
//!
//! Evidence for "why is it lagging": when the world cannot keep up, which kinds of work took
//! the time, where the heaviest spot is, and who is near it.
//!
//! Normally this only adds and compares: each tick folds its length into a window of about two
//! seconds, and a returning island is checked against the length of one tick. Only after two
//! slow windows in a row does it look closer: the slowest islands count their entities and time
//! every block-side trigger during one of their own ticks (`Survey`), and the evidence goes to
//! [`LagWatch::send`]. Reading system load, judging and logging happen on the receiving side;
//! the world thread never waits.

use std::{
    cell::Cell,
    collections::{BTreeMap, HashMap},
    time::{Duration, Instant},
};

use mc_bamboo_core::{ChunkPos, DimId, Vec3};
use mc_bamboo_data::registries;
use mc_bamboo_world::director::RegionId;
use serde::Serialize;

use crate::{
    island::Island,
    profiler::{PhaseTimes, TriggerCost, TriggerKind},
    region::Region,
};

/// 一个窗口至少这么长；已经在报的时候放长，少打扰一点。
/// The least length of a window, longer once already reporting.
const WINDOW: Duration = Duration::from_secs(2);
const SLOW_WINDOW: Duration = Duration::from_secs(5);
/// 不卡时隔这么久报一次平安（带上延迟高的玩家和磁盘情况）。
/// While all is well, how often to say so (with laggy connections and disk load).
const CALM_EVERY: Duration = Duration::from_secs(10);
/// 岛的这么大一部分时间都在跑超时的刻，才算它跟不上。
/// An island counts as behind when over-long ticks fill this much of the window.
const ISLAND_SHARE: f64 = 0.6;
/// 主控的刻率低于目标的这个比例算跟不上（去掉最长的那一刻，偶尔顿一下不算）。
/// The master is behind below this share of its target rate, the longest tick left out so
/// that a single hiccup does not count.
const RATE_SHARE: f64 = 0.95;
/// 单独一刻到这么长，玩家感觉得到顿一下。 / A single tick this long is a visible hiccup.
const HITCH: Duration = Duration::from_millis(250);
/// 开服头这么久不报：读档、生成出生点和第一批玩家进服本来就忙。
/// Say nothing this long after start-up: loading, spawn generation and the first joins are busy.
const SETTLE: Duration = Duration::from_secs(20);
/// 玩家离最重的地方这么近（格，水平）算「附近」。 / "Near" a spot, in horizontal blocks.
const NEAR: f64 = 128.0;
/// 延迟到这么高才值得一提（毫秒）。 / Latency worth mentioning, in milliseconds.
const LAGGY: i32 = 300;
/// 磁盘平均一次读写这么久、或者一次卡了这么久，算慢。
/// A disk is slow at this mean time per access, or with one access stuck this long.
const SLOW_ACCESS: Duration = Duration::from_millis(50);
const STUCK_ACCESS: Duration = Duration::from_secs(1);
/// 一次最多看几个岛、报几处地方、每样列几个名字。
/// How many islands to look at, spots to report, and names to list.
const SUSPECTS: usize = 2;
const SPOTS: usize = 3;
const NAMES: usize = 5;
/// 一处每刻至少要这么多毫秒才列出来；用来解释卡顿的门槛高一些。
/// The milliseconds per tick a spot needs to be listed, more when it is to explain lag.
const LEAST_SPOT: f64 = 0.1;
const LAG_SPOT: f64 = 1.0;
/// 岛的一刻跑了这么久还没回来：日志开始报，界面上算卡住。
/// An island tick out for this long is logged, and shown as stuck.
pub(crate) const STUCK: Duration = Duration::from_secs(5);

/// 时间花在哪类活上。 / A kind of work the time went to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LagCost {
    /// 生物、掉落物、矿车等实体。 / Mobs, items, minecarts and other entities.
    Entities,
    /// 计划刻和方块事件：红石、活塞、水流、命令方块。
    /// Scheduled ticks and block events: redstone, pistons, water, command blocks.
    Redstone,
    /// 漏斗、熔炉这些会自己干活的方块。 / Hoppers, furnaces and other working blocks.
    Machines,
    /// 随机刻和自然刷怪。 / Random ticks and natural spawning.
    Growth,
    Light,
    /// 数据包函数。 / Data pack functions.
    Functions,
    Plugins,
    /// 玩家的操作和命令。 / Player actions and commands.
    Requests,
    /// 把变化发给玩家。 / Telling players what changed.
    Sending,
    Saving,
    /// 读取、生成和换进换出区块。 / Loading, generating and swapping chunks.
    Chunks,
    /// 等一条空着的线程：玩家分散的地方比 CPU 核多。
    /// Waiting for a free thread: more busy places than CPU cores.
    Queue,
    Other,
}

/// 卡在世界的哪一部分。 / The part of the world that is behind.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum LagPlace {
    /// 一片单独推进的地图和上面的玩家。 / One separately ticked area and the players in it.
    #[serde(rename_all = "camelCase")]
    Area {
        dimension: &'static str,
        players: Vec<String>,
        player_count: usize,
    },
    /// 全服公用的部分。 / The part every player shares.
    Server,
    /// 活不多，线程却没能按时开跑。 / Little to do, yet the thread could not start on time.
    Process,
}

/// 最重的一处。 / One of the heaviest spots.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LagSpot {
    pub dimension: &'static str,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    /// 估计每刻花的毫秒。 / Estimated milliseconds per tick.
    pub ms: f64,
    pub entities: usize,
    pub kinds: Vec<Counted>,
    /// 这一刻干了活的方块。 / Blocks that did something during the tick.
    pub blocks: Vec<Counted>,
    /// 附近的玩家，近的在前。 / Players nearby, closest first.
    pub players: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Counted {
    pub id: &'static str,
    pub count: usize,
}

/// 一刻里某个函数或插件花了多久。 / How long one function or plugin took per tick.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Named {
    pub name: String,
    pub ms: f64,
}

/// 持续跟不上时的证据。 / Evidence of continued lag.
#[derive(Clone, Debug)]
pub struct LagEvidence {
    pub tps: f64,
    pub target_tps: f64,
    pub place: LagPlace,
    /// 卡的是哪个岛；整台都卡时是空的。 / The slow island; `None` when it is the whole server.
    pub island: Option<RegionId>,
    /// 平均一刻多久。 / Mean length of a tick.
    pub tick_ms: f64,
    /// 其中线程真的在 CPU 上跑的比例；没量到是 `None`。
    /// The share of that the thread was actually running; `None` when not measured.
    pub on_cpu: Option<f64>,
    /// 每类活每刻几毫秒，多的在前。 / Milliseconds per tick by kind, largest first.
    pub costs: Vec<(LagCost, f64)>,
    pub spots: Vec<LagSpot>,
    pub entities: usize,
    pub functions: Vec<Named>,
    pub plugins: Vec<Named>,
    /// 等着生成或正在生成的区块。 / Chunks being generated or waiting for it.
    pub generating: usize,
    pub health: Health,
}

/// 单独一次长刻。 / One long tick.
#[derive(Clone, Debug)]
pub struct LagHitch {
    pub ms: f64,
    pub place: LagPlace,
    pub costs: Vec<(LagCost, f64)>,
}

/// 和刻无关的两件事：谁的网络差、磁盘跟不跟得上。
/// Two things apart from ticks: whose connection is bad and whether the disk keeps up.
#[derive(Clone, Debug, Default)]
pub struct Health {
    pub online: usize,
    /// 延迟高的玩家和毫秒数，高的在前。 / Players with high latency, worst first.
    pub laggy: Vec<(String, i32)>,
    pub disk: Option<SlowDisk>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlowDisk {
    /// 平均一次读写几毫秒。 / Milliseconds per access.
    pub ms: f64,
    pub waiting: usize,
}

/// 停止响应、被放弃的岛。 / An island that stopped responding and was given up.
#[derive(Clone, Debug)]
pub struct DeadIsland {
    pub dimension: &'static str,
    /// 它那一片的中间，方块坐标。 / The middle of its area, in blocks.
    pub x: i32,
    pub z: i32,
    pub players: Vec<String>,
    /// `crash-reports/` 里那份报告的文件名。 / The name of its report in `crash-reports/`.
    pub report: Option<String>,
}

/// 世界线程发出去的消息。 / What the world thread sends.
#[derive(Clone, Debug)]
pub enum LagEvent {
    /// 刚开始跟不上：收的一头可以先读一次系统负载打底。
    /// Just fell behind: the receiver can take its first reading of the system load.
    Began,
    Slow(Box<LagEvidence>),
    /// 报着的岛并进了别的岛：从现在起说的是 `into`，`place` 是合完以后的样子。
    /// The reported island was merged into another: from now on `into` is meant, and `place` is
    /// what it looks like after the merge.
    Merged {
        from: RegionId,
        into: RegionId,
        place: LagPlace,
    },
    Hitch(Box<LagHitch>),
    Calm(Health),
    IslandDead(Box<DeadIsland>),
}

/// 岛带着上路的便签：这一刻量一下 CPU 时间，`survey` 时再细看一遍，有 `sample` 就给界面抄一份。
/// The note an island takes along: measure this run's CPU time, look closer with `survey`, and
/// fill in the `sample` for the admin UI when there is one.
#[derive(Default)]
pub(crate) struct Errand {
    pub(crate) survey: bool,
    pub(crate) sample: Option<crate::live::Sample>,
    pub(crate) cpu: Option<Duration>,
    pub(crate) found: Option<Survey>,
}

impl Errand {
    /// 岛的这一刻开始之前。 / Before the island's tick begins.
    pub(crate) fn begin(&mut self, region: &mut Region) {
        if self.survey {
            region.profiler.begin_survey();
            crate::datapack::time_functions();
        }
        self.cpu = thread_cpu();
    }

    /// 同一条线程上，这一刻跑完以后。 / On the same thread, once the tick is over.
    pub(crate) fn finish(&mut self, region: &mut Region) {
        self.cpu = thread_cpu()
            .zip(self.cpu)
            .map(|(after, before)| after.saturating_sub(before));
        if self.survey {
            let functions = crate::datapack::take_function_times();
            let blocks = region.profiler.end_survey();
            self.found = Some(survey(region, blocks, functions));
        }
        if let Some(sample) = &mut self.sample {
            sample.take(region);
        }
    }
}

/// 岛在自己的一刻里数出来的东西。 / What an island found during one of its own ticks.
#[derive(Default)]
pub(crate) struct Survey {
    /// 细看的那一刻各段一共几毫秒。 / All phases of the surveyed tick, in milliseconds.
    ms: f64,
    entities: usize,
    /// 每种实体几个，多的在前。 / How many of each entity, most first.
    kinds: Vec<Counted>,
    spots: Vec<LagSpot>,
    functions: Vec<Named>,
}

impl Survey {
    /// 给点名要看这个岛的人。 / For whoever asked about this island.
    pub(crate) fn report(&self) -> crate::live::IslandSurvey {
        crate::live::IslandSurvey {
            at_ms: crate::admin::now_millis(),
            entities: self.entities,
            kinds: self.kinds.clone(),
            spots: self.spots.clone(),
        }
    }
}

/// 一个窗口里超时的刻的合计。 / The sum of the over-long ticks in one window.
#[derive(Default)]
struct Runs {
    count: u32,
    wall: Duration,
    longest: Duration,
    longest_costs: Vec<(LagCost, f64)>,
    queued: Duration,
    times: PhaseTimes,
    cpu: Duration,
    cpu_wall: Duration,
}

impl Runs {
    fn add(&mut self, wall: Duration, queued: Duration, times: &PhaseTimes, cpu: Option<Duration>) {
        self.count += 1;
        self.wall += wall;
        self.queued += queued;
        self.times.add(times);
        if let Some(cpu) = cpu {
            self.cpu += cpu;
            self.cpu_wall += wall.saturating_sub(queued);
        }
        if wall > self.longest {
            self.longest = wall;
            if wall >= HITCH {
                self.longest_costs = costs(times, wall, queued, 1);
            }
        }
    }

    fn tick_ms(&self) -> f64 {
        millis(self.wall) / f64::from(self.count.max(1))
    }

    fn costs(&self) -> Vec<(LagCost, f64)> {
        costs(&self.times, self.wall, self.queued, self.count)
    }

    fn on_cpu(&self) -> Option<f64> {
        (!self.cpu_wall.is_zero())
            .then(|| (self.cpu.as_secs_f64() / self.cpu_wall.as_secs_f64()).min(1.0))
    }
}

fn millis(time: Duration) -> f64 {
    time.as_secs_f64() * 1e3
}

/// 每类活平均每刻几毫秒，多的在前；剩下没有归类的算 [`LagCost::Other`]。
/// Mean milliseconds per tick by kind, largest first, the unaccounted rest as
/// [`LagCost::Other`].
fn costs(times: &PhaseTimes, wall: Duration, queued: Duration, count: u32) -> Vec<(LagCost, f64)> {
    let per = 1e-6 / f64::from(count.max(1));
    let mut list: Vec<(LagCost, f64)> = times
        .by_cost()
        .into_iter()
        .chain([(LagCost::Queue, queued.as_nanos() as u64)])
        .map(|(cost, nanos)| (cost, nanos as f64 * per))
        .collect();
    let known: f64 = list.iter().map(|(_, ms)| ms).sum();
    list.push((
        LagCost::Other,
        (wall.as_nanos() as f64 * per - known).max(0.0),
    ));
    list.retain(|(_, ms)| *ms >= 0.05);
    list.sort_by(|a, b| b.1.total_cmp(&a.1));
    list
}

/// 插件的事件回调夹在各类活中间跑，只抽样估得出来：估出来的比单独量到的多，就把差额从
/// 最大的几类里挪过来。
/// Plugin event callbacks run in the middle of other work and are only known from sampling:
/// when the estimate exceeds what was measured apart, take the difference out of the largest.
fn move_to_plugins(costs: &mut Vec<(LagCost, f64)>, estimate: f64) {
    let measured = costs
        .iter()
        .find(|(cost, _)| *cost == LagCost::Plugins)
        .map_or(0.0, |(_, ms)| *ms);
    let mut missing = estimate - measured;
    if missing <= 0.0 {
        return;
    }
    let mut moved = measured;
    for (cost, ms) in costs.iter_mut() {
        if !matches!(cost, LagCost::Plugins | LagCost::Functions | LagCost::Queue) {
            let taken = ms.min(missing);
            *ms -= taken;
            missing -= taken;
            moved += taken;
        }
    }
    costs.retain(|(cost, ms)| *cost != LagCost::Plugins && *ms >= 0.05);
    costs.push((LagCost::Plugins, moved));
    costs.sort_by(|a, b| b.1.total_cmp(&a.1));
}

/// 主控一刻的长短。 / How one master tick went.
pub(crate) struct Tick {
    pub(crate) expected: Instant,
    pub(crate) started: Instant,
    pub(crate) finished: Instant,
    /// 其中等岛的时间。 / The part spent waiting for islands.
    pub(crate) waited: Duration,
    /// 上一刻完了以后、这一刻开始之前做玩家和控制台请求的时间。
    /// Time spent on player and console requests since the last tick ended.
    pub(crate) between: Duration,
    pub(crate) interval: Duration,
}

struct Window {
    began: Instant,
    ticks: u32,
    last: Instant,
    longest_gap: Duration,
    work: Duration,
    server: Runs,
    areas: BTreeMap<RegionId, Runs>,
}

impl Window {
    fn starting(now: Instant) -> Self {
        Self {
            began: now,
            ticks: 0,
            last: now,
            longest_gap: Duration::ZERO,
            work: Duration::ZERO,
            server: Runs::default(),
            areas: BTreeMap::new(),
        }
    }
}

/// 窗口关上时主控补充的情况。 / What the master adds when a window closes.
pub(crate) struct Scene {
    /// 还在外面跑的岛，这一次已经跑了多久。 / Islands still running, and for how long.
    pub(crate) away: Vec<(RegionId, Duration)>,
    pub(crate) generating: usize,
    pub(crate) online: Vec<(String, i32)>,
    /// 各维度读写存档的线程。 / The save threads of each dimension.
    pub(crate) disks: Vec<mc_bamboo_storage::chunk_io::DiskLoad>,
    /// 主控线程上跑的插件回调，每刻几毫秒。 / Plugin callbacks on the master, per tick.
    pub(crate) server_plugins: Vec<Named>,
}

impl LagPlace {
    pub(crate) fn area(dim: DimId, mut players: Vec<String>) -> Self {
        let player_count = players.len();
        players.truncate(NAMES);
        Self::Area {
            dimension: dim.key(),
            players,
            player_count,
        }
    }
}

pub(crate) struct LagWatch {
    send: Box<dyn FnMut(LagEvent) + Send>,
    interval: Duration,
    quiet_until: Option<Instant>,
    window: Option<Window>,
    /// 连着几个窗口跟不上 / 跟得上。 / Slow and fine windows in a row.
    slow: u32,
    fine: u32,
    /// 已经告诉过对方跟不上了。 / The receiver knows we are behind.
    began: bool,
    /// 报出去说跟不上的岛，一个都没有是说整台；没在报就没有。
    /// The islands reported as behind, none of them for the whole server; `None` while nothing is
    /// reported.
    reported: Option<Vec<RegionId>>,
    last_calm: Option<Instant>,
    /// 下一次派出时要细看的岛。 / Islands to look closely at on their next run.
    suspects: Vec<RegionId>,
    found: BTreeMap<RegionId, Survey>,
    plugins: BTreeMap<RegionId, Vec<Named>>,
    /// 主控线程上的函数，量一刻。 / Functions on the master thread, timed for one tick.
    timing_functions: bool,
    server_functions: Vec<Named>,
    server_cpu: Option<Duration>,
    disks: Vec<mc_bamboo_storage::chunk_io::DiskLoad>,
    disk_strikes: u32,
    /// 上次取走以来，岛跑得最久的一刻。 / The longest island tick since it was last taken.
    peak: Cell<Duration>,
}

impl LagWatch {
    pub(crate) fn new(send: Box<dyn FnMut(LagEvent) + Send>) -> Self {
        Self {
            send,
            interval: Duration::from_millis(50),
            quiet_until: None,
            window: None,
            slow: 0,
            fine: 0,
            began: false,
            reported: None,
            last_calm: None,
            suspects: Vec::new(),
            found: BTreeMap::new(),
            plugins: BTreeMap::new(),
            timing_functions: false,
            server_functions: Vec::new(),
            server_cpu: None,
            disks: Vec::new(),
            disk_strikes: 0,
            peak: Cell::default(),
        }
    }

    /// 上次取走以来，最忙的岛一刻跑了多久（毫秒），不算等线程；没有岛跑过就是空的。
    /// The longest tick of any island since this was last taken, in milliseconds and without the
    /// wait for a thread; empty when none ran.
    pub(crate) fn take_peak(&self) -> Option<f32> {
        let peak = self.peak.take();
        (!peak.is_zero()).then_some((peak.as_secs_f64() * 1e3) as f32)
    }

    /// 放弃了一个停止响应的岛，`chunks` 是它拿着的区块。
    /// An island that stopped responding was given up; `chunks` are those it held.
    pub(crate) fn island_dead(
        &mut self,
        dim: DimId,
        chunks: &[ChunkPos],
        players: Vec<String>,
        report: Option<String>,
    ) {
        let middle = |axis: fn(&ChunkPos) -> i32| {
            let least = chunks.iter().map(axis).min().unwrap_or(0);
            let most = chunks.iter().map(axis).max().unwrap_or(0);
            (least + most + 1) * 8
        };
        (self.send)(LagEvent::IslandDead(Box::new(DeadIsland {
            dimension: dim.key(),
            x: middle(|chunk| chunk.x),
            z: middle(|chunk| chunk.z),
            players,
            report,
        })));
    }

    /// 派出岛之前：跟不上的时候让它量自己，被点名的再细看一遍。
    /// Before an island goes out: while behind it measures itself, and a suspect looks closer.
    pub(crate) fn errand(&mut self, id: RegionId) -> Option<Box<Errand>> {
        if !self.began {
            return None;
        }
        let survey = self.suspects.iter().position(|&suspect| suspect == id);
        if let Some(index) = survey {
            self.suspects.swap_remove(index);
        }
        Some(Box::new(Errand {
            survey: survey.is_some(),
            ..Errand::default()
        }))
    }

    /// 岛跑完一刻回来了。`queued` 是等线程的时间，`times` 只在这一刻超时的时候才取。
    /// An island is back from a tick. `queued` is the wait for a thread; `times` is only taken
    /// when the tick was over-long.
    pub(crate) fn island_ran(
        &mut self,
        id: RegionId,
        queued: Duration,
        busy: Duration,
        errand: Option<Box<Errand>>,
        region: &Region,
    ) {
        let peak = self.peak.get_mut();
        *peak = busy.max(*peak);
        let mut cpu = None;
        // 平时也可能有便签，那是界面要的。 / While all is well a note is the admin UI's.
        if let Some(errand) = errand.filter(|_| self.began) {
            cpu = errand.cpu;
            if let Some(mut found) = errand.found {
                found.spots.retain(|spot| spot.ms >= LAG_SPOT);
                self.found.insert(id, found);
            }
            // 插件的估算几十刻才更新一次，不能只在细看的那一刻取。
            // Plugin estimates only refresh every few dozen ticks: do not wait for a survey.
            self.plugins.insert(id, region.profiler.plugin_estimates());
        }
        if queued + busy > self.interval
            && let Some(window) = &mut self.window
        {
            window.areas.entry(id).or_default().add(
                queued + busy,
                queued,
                &region.profiler.times_this_tick(),
                cpu,
            );
        }
    }

    /// 现在是不是在说岛 `id` 卡；说整台都卡时每个岛都算。
    /// Whether island `id` is being reported as lagging, as all are when the whole server is.
    pub(crate) fn reports(&self, id: RegionId) -> bool {
        let reported = self.reported.as_ref();
        reported.is_some_and(|islands| islands.is_empty() || islands.contains(&id))
    }

    /// 岛 `from` 并进了 `into`，记着的都跟过去。`place` 只在正报着它的时候才问。
    /// Island `from` was merged into `into`, and all that is noted about it goes along. `place` is
    /// only asked while it is being reported.
    pub(crate) fn merged(
        &mut self,
        into: RegionId,
        from: RegionId,
        place: impl FnOnce() -> LagPlace,
    ) {
        if let Some(window) = &mut self.window
            && let Some(runs) = window.areas.remove(&from)
        {
            // 两个岛本来是同时跑的，加起来就多算了：留慢的那一个。
            // The two ran side by side and a sum would count twice: keep the slower one.
            let kept = window.areas.entry(into).or_default();
            if runs.wall > kept.wall {
                *kept = runs;
            }
        }
        for suspect in &mut self.suspects {
            if *suspect == from {
                *suspect = into;
            }
        }
        let Some(reported) = &mut self.reported else {
            return;
        };
        let Some(index) = reported.iter().position(|&id| id == from) else {
            return;
        };
        if reported.contains(&into) {
            reported.remove(index);
        } else {
            reported[index] = into;
        }
        (self.send)(LagEvent::Merged {
            from,
            into,
            place: place(),
        });
    }

    /// 这个窗口到现在几刻。 / Ticks in this window so far.
    pub(crate) fn ticks(&self) -> u32 {
        self.window.as_ref().map_or(0, |window| window.ticks)
    }

    #[cfg(test)]
    pub(crate) fn take_found(&mut self, id: RegionId) -> Option<(usize, Vec<LagSpot>)> {
        let survey = self.found.remove(&id)?;
        Some((survey.entities, survey.spots))
    }

    /// 空服暂停、冲刺：刻率本来就不按目标走，重新开始记。
    /// Paused or sprinting: the rate does not follow the target, so start over.
    pub(crate) fn restart(&mut self) {
        self.window = None;
    }

    /// 主控跑完一刻。返回真表示窗口该关了，调用方接着调 [`Self::close`]。
    /// The master finished a tick. True means the window is due: call [`Self::close`] next.
    pub(crate) fn tick(&mut self, tick: &Tick, times: impl FnOnce() -> PhaseTimes) -> bool {
        self.interval = tick.interval;
        if self.timing_functions {
            self.timing_functions = false;
            self.server_functions = crate::datapack::take_function_times();
        }
        let quiet_until = *self.quiet_until.get_or_insert(tick.started + SETTLE);
        if tick.finished < quiet_until {
            return false;
        }
        let Some(window) = &mut self.window else {
            self.window = Some(Window::starting(tick.finished));
            return false;
        };
        window.ticks += 1;
        // 上一刻跑完、又到了点，这一刻却迟迟没开始。上一刻太长造成的推迟不算。
        // How long this tick kept waiting although the last one was done and it was due; a delay
        // caused by the last tick itself does not count.
        let late = tick
            .started
            .saturating_duration_since(tick.expected.max(window.last + tick.between));
        window.longest_gap = window
            .longest_gap
            .max(tick.finished.saturating_duration_since(window.last));
        window.last = tick.finished;
        let work = tick
            .finished
            .saturating_duration_since(tick.started)
            .saturating_sub(tick.waited)
            + tick.between;
        window.work += work;
        if work * 2 > tick.interval {
            let mut times = times();
            times.add_requests(tick.between);
            window.server.add(work, Duration::ZERO, &times, None);
        }
        if late >= HITCH && late > window.server.longest {
            // 没在干活，就是没轮到跑。 / Not working, just not running.
            window.server.longest = late;
            window.server.longest_costs = Vec::new();
        }
        tick.finished.saturating_duration_since(window.began)
            >= if self.slow >= 2 { SLOW_WINDOW } else { WINDOW }
    }

    /// 关上窗口，判断这一段跟没跟上。 / Close the window and judge it.
    pub(crate) fn close(
        &mut self,
        now: Instant,
        scene: &Scene,
        place: &dyn Fn(RegionId) -> LagPlace,
    ) {
        let Some(mut window) = self.window.replace(Window::starting(now)) else {
            return;
        };
        let elapsed = now.saturating_duration_since(window.began);
        for &(id, running) in &scene.away {
            if running > self.interval {
                let run = window.areas.entry(id).or_default();
                run.wall += running.min(elapsed);
                run.count += 1;
            }
        }
        let target = 1.0 / self.interval.as_secs_f64();
        let tps = f64::from(window.ticks) / elapsed.as_secs_f64();
        let steady = if window.ticks >= 4 {
            f64::from(window.ticks - 1)
                / elapsed
                    .saturating_sub(window.longest_gap)
                    .as_secs_f64()
                    .max(1e-3)
        } else {
            tps
        };
        let mut behind: Vec<(RegionId, f64)> = window
            .areas
            .iter()
            .map(|(&id, runs)| (id, runs.wall.as_secs_f64() / elapsed.as_secs_f64()))
            .filter(|&(_, share)| share >= ISLAND_SHARE)
            .collect();
        behind.sort_by(|a, b| b.1.total_cmp(&a.1));
        let health = self.health(scene);
        // 主控的 CPU 时间按整个窗口量，比每刻读两次时钟便宜。
        // The master's CPU time is taken over the whole window, cheaper than per tick.
        let cpu = self.began.then(thread_cpu).flatten();
        let server_cpu = cpu
            .zip(self.server_cpu)
            .map(|(now, before)| now.saturating_sub(before).as_secs_f64());
        self.server_cpu = cpu;

        if behind.is_empty() && steady >= RATE_SHARE * target {
            self.all_well(now, window, health, place);
            return;
        }
        self.fine = 0;
        self.slow += 1;
        if !self.began {
            self.began = true;
            self.server_cpu = thread_cpu();
            (self.send)(LagEvent::Began);
        }
        if self.slow >= 2 {
            let mut evidence =
                self.evidence(&behind, window, scene, server_cpu, (tps, target), place);
            evidence.health = health;
            self.reported = Some(behind.iter().map(|&(id, _)| id).collect());
            (self.send)(LagEvent::Slow(Box::new(evidence)));
        }
        self.suspects = behind.iter().take(SUSPECTS).map(|&(id, _)| id).collect();
        self.timing_functions = true;
        crate::datapack::time_functions();
    }

    fn all_well(
        &mut self,
        now: Instant,
        mut window: Window,
        health: Health,
        place: &dyn Fn(RegionId) -> LagPlace,
    ) {
        self.fine += 1;
        self.slow = 0;
        if self.fine >= 2 && self.began {
            self.began = false;
            self.reported = None;
            self.suspects.clear();
            self.found.clear();
            self.plugins.clear();
            self.last_calm = None;
        }
        // 正从持续的卡里缓过来时不单独报：那几下长刻是同一件事。
        // Coming out of continued lag, the last long ticks are the same story.
        if !self.began {
            let area = window
                .areas
                .iter_mut()
                .max_by_key(|(_, runs)| runs.longest)
                .filter(|(_, runs)| runs.longest >= window.server.longest);
            let (place, runs) = match area {
                Some((&id, runs)) => (place(id), std::mem::take(runs)),
                None if window.server.longest_costs.is_empty() => {
                    (LagPlace::Process, window.server)
                }
                None => (LagPlace::Server, window.server),
            };
            if runs.longest >= HITCH {
                (self.send)(LagEvent::Hitch(Box::new(LagHitch {
                    ms: millis(runs.longest),
                    place,
                    costs: runs.longest_costs,
                })));
            }
        }
        if !self.began
            && self
                .last_calm
                .is_none_or(|last| now.saturating_duration_since(last) >= CALM_EVERY)
        {
            self.last_calm = Some(now);
            (self.send)(LagEvent::Calm(health));
        }
    }

    fn evidence(
        &mut self,
        behind: &[(RegionId, f64)],
        mut window: Window,
        scene: &Scene,
        server_cpu: Option<f64>,
        (tps, target_tps): (f64, f64),
        place: &dyn Fn(RegionId) -> LagPlace,
    ) -> LagEvidence {
        let elapsed = window.last.saturating_duration_since(window.began);
        let worst = behind.first().map(|&(id, _)| id);
        let survey = worst.and_then(|id| self.found.remove(&id));
        let (place, runs, on_cpu, plugins, functions) = if let Some(id) = worst {
            let runs = window.areas.remove(&id).unwrap_or_default();
            let survey = survey.as_ref();
            let on_cpu = runs.on_cpu();
            let plugins = self.plugins.get(&id).cloned().unwrap_or_default();
            let functions = survey.map_or_else(Vec::new, |survey| survey.functions.clone());
            (place(id), runs, on_cpu, plugins, functions)
        } else {
            let busy = window.work.as_secs_f64();
            let on_cpu = server_cpu.map(|cpu| (cpu / busy.max(1e-3)).min(1.0));
            let place = if busy >= 0.5 * elapsed.as_secs_f64() && window.server.count > 0 {
                LagPlace::Server
            } else {
                LagPlace::Process
            };
            (
                place,
                window.server,
                on_cpu,
                scene.server_plugins.clone(),
                self.server_functions.clone(),
            )
        };
        // 只细看了一刻，机器常常隔几刻忙一次：按比例换算成平均的一刻。
        // Only one tick was surveyed and machines often work in bursts: scale to a mean tick.
        let mut spots = survey
            .as_ref()
            .map_or_else(Vec::new, |survey| survey.spots.clone());
        if let Some(survey) = survey.as_ref().filter(|survey| survey.ms > 0.0) {
            for spot in &mut spots {
                spot.ms *= runs.tick_ms() / survey.ms;
            }
        }
        let mut costs = runs.costs();
        move_to_plugins(&mut costs, plugins.iter().map(|plugin| plugin.ms).sum());
        LagEvidence {
            tps: tps.min(target_tps),
            target_tps,
            tick_ms: if place == LagPlace::Process {
                1e3 / tps.max(0.1)
            } else {
                runs.tick_ms()
            },
            costs,
            place,
            island: worst,
            on_cpu,
            entities: survey.as_ref().map_or(0, |survey| survey.entities),
            spots,
            functions,
            plugins,
            generating: scene.generating,
            health: Health::default(),
        }
    }

    fn health(&mut self, scene: &Scene) -> Health {
        let mut laggy: Vec<(String, i32)> = scene
            .online
            .iter()
            .filter(|(_, latency)| *latency >= LAGGY)
            .cloned()
            .collect();
        laggy.sort_by_key(|(_, latency)| std::cmp::Reverse(*latency));
        let before = std::mem::replace(&mut self.disks, scene.disks.clone());
        let slow = scene
            .disks
            .iter()
            .enumerate()
            .filter_map(|(index, disk)| {
                // 少了一个维度时序号会错位，宁可这一次不准也不能下溢。
                // Indexes shift when a dimension goes away: better off once than underflowing.
                let last = before.get(index).copied().unwrap_or_default();
                let accesses = disk.accesses.saturating_sub(last.accesses);
                let busy = disk.busy.saturating_sub(last.busy);
                let mean = busy / u32::try_from(accesses.max(1)).unwrap_or(u32::MAX);
                let worst = mean.max(disk.current);
                (disk.waiting > 0 && (mean >= SLOW_ACCESS || disk.current >= STUCK_ACCESS)).then(
                    || SlowDisk {
                        ms: millis(worst),
                        waiting: disk.waiting,
                    },
                )
            })
            .max_by(|a, b| a.ms.total_cmp(&b.ms));
        self.disk_strikes = if slow.is_some() {
            self.disk_strikes + 1
        } else {
            0
        };
        Health {
            online: scene.online.len(),
            laggy,
            disk: slow.filter(|_| self.disk_strikes >= 2),
        }
    }
}

/// 当前线程到现在用了多少 CPU 时间。 / CPU time the current thread has used so far.
#[cfg(unix)]
pub(crate) fn thread_cpu() -> Option<Duration> {
    // SAFETY: 全零是合法的 `timespec`；成功时系统把它填好。
    // SAFETY: all zeroes is a valid `timespec`, filled in by the call on success.
    let mut time: libc::timespec = unsafe { std::mem::zeroed() };
    // SAFETY: 指针指向上面的局部变量。 / SAFETY: the pointer is to the local above.
    let done = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut time) };
    (done == 0).then(|| Duration::new(time.tv_sec as u64, time.tv_nsec as u32))
}

#[cfg(windows)]
pub(crate) fn thread_cpu() -> Option<Duration> {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentThread, GetThreadTimes},
    };
    const ZERO: FILETIME = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut times = [ZERO; 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: 四个指针都指向上面的局部变量。 / SAFETY: all four pointers are to locals above.
    let done = unsafe { GetThreadTimes(GetCurrentThread(), created, exited, kernel, user) };
    let ticks = |time: &FILETIME| {
        (u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)) * 100
    };
    (done != 0).then(|| Duration::from_nanos(ticks(kernel) + ticks(user)))
}

/// 在岛自己的线程上跑它的一刻，按便签量一量。没有便签就是直接跑。
/// Run an island's tick on its own thread, measuring as its note asks; without one, just run.
pub(crate) fn run_errand(island: &mut Island, run: impl FnOnce(&mut Island)) {
    let Some(mut errand) = island.errand.take() else {
        run(island);
        return;
    };
    errand.begin(&mut island.region);
    run(island);
    errand.finish(&mut island.region);
    island.errand = Some(errand);
}

/// 不跑刻，数一数停着的岛。 / Count what a parked island holds without running a tick.
pub(crate) fn count(region: &Region) -> Survey {
    survey(region, HashMap::new(), Vec::new())
}

/// 一个区块里的东西。 / What one chunk holds.
#[derive(Default)]
struct Pile {
    nanos: f64,
    entities: usize,
    /// 实体坐标之和，用来取中点。 / Sum of entity positions, for the middle.
    sum: Vec3,
    kinds: HashMap<i32, usize>,
    blocks: Vec<(TriggerKind, TriggerCost)>,
}

fn survey(
    region: &Region,
    blocks: HashMap<(ChunkPos, TriggerKind), TriggerCost>,
    functions: Vec<Named>,
) -> Survey {
    let mut piles: HashMap<ChunkPos, Pile> = HashMap::new();
    let mut entities = 0;
    for public in region.entities.iter_public() {
        entities += 1;
        let pile = piles.entry(public.chunk_position()).or_default();
        pile.entities += 1;
        pile.sum = Vec3::new(
            pile.sum.x + public.position.x,
            pile.sum.y + public.position.y,
            pile.sum.z + public.position.z,
        );
        *pile.kinds.entry(public.kind.entity_type()).or_default() += 1;
    }
    // 实体阶段没有逐个计时，按数量摊。 / Entities are not timed one by one: share by count.
    let total = region.profiler.times_this_tick().entities() as f64;
    for pile in piles.values_mut() {
        pile.nanos = total * pile.entities as f64 / entities.max(1) as f64;
    }
    // 触发之间的活（找到期的、数睡着的）没有单独计时，按各处触发的耗时补上；补得太多就不可信了。
    // Work between triggers (finding due ones, skipping sleeping ones) is not timed apart: add it
    // in proportion, up to a point beyond which it would be a guess.
    let timed: u64 = blocks.values().map(|cost| cost.nanos).sum();
    let whole = region.profiler.times_this_tick().blocks();
    let scale = (whole as f64 / timed.max(1) as f64).clamp(1.0, 4.0);
    for ((chunk, kind), mut cost) in blocks {
        cost.nanos = (cost.nanos as f64 * scale) as u64;
        let pile = piles.entry(chunk).or_default();
        pile.nanos += cost.nanos as f64;
        pile.blocks.push((kind, cost));
    }
    let mut kinds: HashMap<i32, usize> = HashMap::new();
    for (&kind, count) in piles.values().flat_map(|pile| &pile.kinds) {
        *kinds.entry(kind).or_default() += count;
    }
    let players: Vec<(&str, Vec3)> = region
        .players
        .values()
        .map(|player| (player.name.as_str(), player.position()))
        .collect();
    let mut spots = Vec::new();
    // 一处可能跨几个区块：以最重的区块为中心，连同周围一圈算一处。
    // One spot may span chunks: take the heaviest with the ring around it.
    while spots.len() < SPOTS {
        let Some(center) = piles
            .iter()
            .max_by(|a, b| {
                (a.1.nanos.total_cmp(&b.1.nanos)).then_with(|| (b.0.x, b.0.z).cmp(&(a.0.x, a.0.z)))
            })
            .map(|(&center, _)| center)
        else {
            break;
        };
        let mut around = Vec::new();
        for x in -1..=1 {
            for z in -1..=1 {
                around.extend(piles.remove(&ChunkPos::new(center.x + x, center.z + z)));
            }
        }
        let spot = spot_of(region.dim, around, &players);
        if spot.ms < LEAST_SPOT {
            break;
        }
        spots.push(spot);
    }
    // 几处加起来也只是零头时，东西是散开的，指哪一处都会误导。
    // When even the heaviest spot is a small part, the load is spread out: naming one misleads.
    let all = region.profiler.times_this_tick().total() as f64 * 1e-6;
    spots.retain(|spot| spot.ms >= 0.15 * all);
    Survey {
        ms: all,
        entities,
        kinds: counted(kinds),
        spots,
        functions,
    }
}

/// 每种实体几个，多的在前。 / How many of each entity, most first.
fn counted(kinds: HashMap<i32, usize>) -> Vec<Counted> {
    let mut kinds: Vec<(i32, usize)> = kinds.into_iter().collect();
    kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    kinds
        .into_iter()
        .filter_map(|(kind, count)| {
            let id = registries::entity_type::name_of(kind)?;
            Some(Counted { id, count })
        })
        .collect()
}

fn spot_of(dim: DimId, around: Vec<Pile>, players: &[(&str, Vec3)]) -> LagSpot {
    let mut kinds: HashMap<i32, usize> = HashMap::new();
    let mut blocks: HashMap<TriggerKind, TriggerCost> = HashMap::new();
    let (mut nanos, mut block_nanos, mut entities) = (0.0, 0_u64, 0);
    // 坐标取最重的那个区块（`around` 里最重的一个），不取几个区块的平均：平均可能落在空地上。
    // Coordinates come from the heaviest chunk, not the average of several, which may be empty.
    let mut heaviest: Option<(f64, Vec3)> = None;
    for pile in around {
        let busiest = pile.blocks.iter().max_by_key(|(_, cost)| cost.nanos);
        let of_blocks: u64 = pile.blocks.iter().map(|(_, cost)| cost.nanos).sum();
        let at = match busiest {
            Some((_, cost)) if of_blocks as f64 * 2.0 >= pile.nanos => Vec3::new(
                f64::from(cost.at.x) + 0.5,
                f64::from(cost.at.y),
                f64::from(cost.at.z) + 0.5,
            ),
            _ => {
                let n = pile.entities.max(1) as f64;
                Vec3::new(pile.sum.x / n, pile.sum.y / n, pile.sum.z / n)
            }
        };
        if heaviest.is_none_or(|(most, _)| pile.nanos > most) {
            heaviest = Some((pile.nanos, at));
        }
        nanos += pile.nanos;
        block_nanos += of_blocks;
        entities += pile.entities;
        for (kind, count) in pile.kinds {
            *kinds.entry(kind).or_default() += count;
        }
        for (kind, cost) in pile.blocks {
            let all = blocks.entry(kind).or_insert(TriggerCost {
                nanos: 0,
                count: 0,
                at: cost.at,
            });
            all.nanos += cost.nanos;
            all.count += cost.count;
        }
    }
    let at = heaviest.map_or(Vec3::new(0.0, 0.0, 0.0), |(_, at)| at);
    let mut near: Vec<(f64, &str)> = players
        .iter()
        .map(|(name, pos)| ((pos.x - at.x).hypot(pos.z - at.z), *name))
        .filter(|(distance, _)| *distance <= NEAR)
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    // 花不到这一处两成时间的只是碰巧在旁边，不列。
    // Whatever takes under a fifth of the spot's time merely happens to be there.
    let by_blocks = block_nanos as f64 >= 0.2 * nanos;
    let by_entities = nanos - block_nanos as f64 >= 0.2 * nanos;
    let mut kinds = if by_entities {
        counted(kinds)
    } else {
        Vec::new()
    };
    kinds.truncate(3);
    let mut blocks: Vec<(TriggerKind, TriggerCost)> =
        blocks.into_iter().filter(|_| by_blocks).collect();
    blocks.sort_by(|a, b| b.1.nanos.cmp(&a.1.nanos).then(a.0.cmp(&b.0)));
    LagSpot {
        dimension: dim.key(),
        x: at.x.floor() as i32,
        y: at.y.floor() as i32,
        z: at.z.floor() as i32,
        ms: nanos * 1e-6,
        entities: if by_entities { entities } else { 0 },
        kinds,
        blocks: blocks
            .into_iter()
            .take(3)
            .filter_map(|(kind, cost)| {
                let id = kind.name()?;
                Some(Counted {
                    id,
                    count: cost.count,
                })
            })
            .collect(),
        players: near
            .into_iter()
            .take(NAMES)
            .map(|(_, name)| name.to_owned())
            .collect(),
    }
}

#[cfg(test)]
#[path = "lag/tests.rs"]
mod tests;
