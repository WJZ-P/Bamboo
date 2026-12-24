//! 「服务器为什么卡」：拿世界线程给的证据和整机的负载对一对，说出原因，写日志，也给面板读。
//!
//! 全在自己的一条线程上做，不卡的时候它一直睡着；读整机进程列表只在卡的时候发生。
//!
//! "Why is the server lagging": weigh the world thread's evidence against the load of the
//! machine, name the cause, log it, and keep it for the panel.
//!
//! All of it happens on a thread of its own that sleeps while there is no lag; the machine's
//! process list is only read during lag.

use std::{
    fmt::Write as _,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use mc_bamboo_game::lag::{
    Counted, Health, LagCost, LagEvent, LagEvidence, LagHitch, LagPlace, LagSpot, Named, SlowDisk,
};
use serde::Serialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tracing::{info, warn};

use crate::journal::Journal;

/// 一直卡着的时候隔这么久再写一行。 / While lag goes on, how often to log again.
const REPEAT: Duration = Duration::from_secs(60);
/// 主要原因变了（插件和函数要攒够了次数才点得出名）就提前再写，但也隔这么久。
/// A changed main cause is logged early (naming a plugin takes a while), no sooner than this.
const CHANGED: Duration = Duration::from_secs(15);
/// 单独一次顿住的日志最少隔这么久。 / The least time between lines about single long ticks.
const HITCH_REPEAT: Duration = Duration::from_secs(60);
/// 线程在 CPU 上的时间少于这个比例，就是没轮到它跑。
/// Below this share of time on the CPU, the thread was kept from running.
const STARVED: f64 = 0.6;
/// 整机忙到这个程度、而且别的程序占了这么多，才怪别的程序（占整机的百分比）。
/// Blame other programs only when the machine is this busy and they take this much of it.
const MACHINE_BUSY: f32 = 85.0;
const ELSEWHERE_BUSY: f32 = 25.0;
/// 一个插件或者数据包函数占到一刻的这么多，就点它的名。
/// Name a plugin or data pack function once it takes this share of a tick.
const NAMED_SHARE: f64 = 0.3;

/// 一条原因，重要的在前。 / One cause; the first in a list matters most.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum LagCause {
    /// 机器的 CPU 被别的程序占着。 / Other programs are using the machine's CPU.
    #[serde(rename_all = "camelCase")]
    CpuElsewhere {
        /// 别的程序占整机的百分比。 / Percent of the machine other programs use.
        percent: f32,
        /// 占得最多的程序和它占整机的百分比。 / The biggest of them and its percentage.
        program: Option<String>,
        program_percent: f32,
    },
    /// 服务端自己在生成地形，占满了 CPU。 / The server's own terrain generation fills the CPU.
    Generating {
        chunks: usize,
    },
    /// 线程没轮到跑，机器上又没有别的程序在忙：主机商限了 CPU，或者内存不够在换页。
    /// The thread was kept from running with nothing else busy: a CPU limit, or swapping.
    Starved,
    /// 磁盘慢，读写存档在等它。 / The disk is slow and save access waits for it.
    DiskSlow,
    Plugin {
        name: String,
    },
    Function {
        name: Option<String>,
    },
    /// 就是活太多，`cost` 是最多的那类。 / Simply too much to do, mostly `cost`.
    Work {
        cost: LagCost,
    },
}

/// 整机的负载，都是占整机的百分比。 / Load of the machine, in percent of all of it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineLoad {
    pub system: f32,
    pub server: f32,
    #[serde(skip)]
    top: Option<(String, f32)>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CostShare {
    pub kind: LagCost,
    pub ms: f64,
}

/// 一段持续的卡顿。 / One spell of continued lag.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LagDetail {
    /// 从什么时候开始卡（Unix 毫秒）。 / When it began, in Unix milliseconds.
    pub since_ms: u64,
    /// 到什么时候为止；还在卡就是空的。 / When it ended; empty while it goes on.
    pub until_ms: Option<u64>,
    pub causes: Vec<LagCause>,
    pub place: LagPlace,
    /// 卡的是哪个岛；整台都卡时是空的。 / The slow island; empty when it is the whole server.
    pub island: Option<u32>,
    pub tps: f64,
    pub target_tps: f64,
    pub tick_ms: f64,
    pub costs: Vec<CostShare>,
    pub spots: Vec<LagSpot>,
    pub entities: usize,
    pub functions: Vec<Named>,
    pub plugins: Vec<Named>,
    pub machine: Option<MachineLoad>,
}

/// 最近一次单独的长刻。 / The latest single long tick.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HitchDetail {
    pub at_ms: u64,
    pub ms: f64,
    pub place: LagPlace,
    pub costs: Vec<CostShare>,
}

#[derive(Clone, Debug, Serialize)]
pub struct LaggyPlayer {
    pub name: String,
    pub ms: i32,
}

/// 面板读的一份。 / What the panel reads.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LagReport {
    /// 正在卡的这一段。 / The spell going on now.
    pub now: Option<LagDetail>,
    /// 上一段已经过去的。 / The last one that is over.
    pub last: Option<LagDetail>,
    pub hitch: Option<HitchDetail>,
    pub online: usize,
    /// 网络延迟高的玩家，高的在前。 / Players with high latency, worst first.
    pub laggy: Vec<LaggyPlayer>,
    pub disk: Option<SlowDisk>,
}

#[derive(Clone, Default)]
pub(crate) struct Latest(Arc<Mutex<Option<Arc<LagReport>>>>);

impl Latest {
    pub(crate) fn snapshot(&self) -> Option<Arc<LagReport>> {
        self.0.lock().ok()?.clone()
    }

    fn publish(&self, report: &LagReport) {
        if let Ok(mut latest) = self.0.lock() {
            *latest = Some(Arc::new(report.clone()));
        }
    }
}

/// 起一条听证据的线程，返回给世界线程用的发送口。发送口丢掉之后线程自己结束，另一个返回值
/// 那时断开：最后几件事已经记进大事记了。
///
/// Start the thread that listens for evidence and return the sender for the world thread. The
/// thread ends once the sender is dropped, and the receiver disconnects then: the last events are
/// in the timeline.
pub(crate) fn listen(
    latest: Latest,
    journal: Arc<Journal>,
) -> (impl FnMut(LagEvent) + Send + 'static, mpsc::Receiver<()>) {
    let (sender, receiver) = mpsc::channel();
    let (working, done) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("lag".to_owned())
        .spawn(move || {
            let _working = working;
            let mut desk = Desk::new(latest);
            desk.journal = Some(journal);
            while let Ok(event) = receiver.recv() {
                desk.take(event, Instant::now());
            }
        });
    if let Err(error) = spawned {
        warn!(%error, "cannot start the thread that explains lag");
    }
    let send = move |event| {
        let _ = sender.send(event);
    };
    (send, done)
}

struct Desk {
    latest: Latest,
    report: LagReport,
    meter: Option<Meter>,
    /// 这一段卡顿上一次写日志的时间；一行都没写过就是空的。
    /// When this spell was last logged; empty if it never was.
    logged: Option<(Instant, LagCause)>,
    /// 上一次写「在卡」是什么时候，跨段算，免得时好时坏刷屏。
    /// The last line about lag across spells, so that flickering does not flood the log.
    quiet_until: Option<Instant>,
    hitch_logged: Option<Instant>,
    /// 大事记也要。 / The timeline wants it too.
    journal: Option<Arc<Journal>>,
}

impl Desk {
    fn new(latest: Latest) -> Self {
        Self {
            latest,
            report: LagReport::default(),
            meter: None,
            logged: None,
            quiet_until: None,
            hitch_logged: None,
            journal: None,
        }
    }

    fn take(&mut self, event: LagEvent, now: Instant) {
        match event {
            LagEvent::Began => {
                self.meter = Meter::new();
                return;
            }
            LagEvent::Merged { from, into, place } => {
                let now = self.report.now.as_mut();
                let Some(detail) = now.filter(|detail| detail.island == Some(from)) else {
                    return;
                };
                detail.island = Some(into);
                detail.place = place;
            }
            LagEvent::Slow(evidence) => {
                let machine = self.meter.as_mut().map(Meter::read);
                self.slow(*evidence, machine, now);
                if let (Some(journal), Some(detail)) = (&self.journal, &self.report.now) {
                    journal.lagging(detail);
                }
            }
            LagEvent::Hitch(hitch) => {
                self.hitch(*hitch, now);
                if let (Some(journal), Some(hitch)) = (&self.journal, &self.report.hitch) {
                    journal.hitch(hitch);
                }
            }
            LagEvent::Calm(health) => {
                self.meter = None;
                self.calm(now);
                self.health(health);
                if let Some(journal) = &self.journal {
                    journal.caught_up();
                }
            }
            LagEvent::IslandDead(island) => {
                if let Some(journal) = &self.journal {
                    journal.island_dead(*island);
                }
                return;
            }
        }
        self.latest.publish(&self.report);
    }

    fn slow(&mut self, evidence: LagEvidence, machine: Option<MachineLoad>, now: Instant) {
        let causes = judge(&evidence, machine.as_ref());
        let since_ms = self
            .report
            .now
            .as_ref()
            .map_or_else(unix_ms, |detail| detail.since_ms);
        let detail = LagDetail {
            since_ms,
            until_ms: None,
            causes,
            tps: evidence.tps.min(1e3 / evidence.tick_ms.max(1.0)),
            target_tps: evidence.target_tps,
            tick_ms: evidence.tick_ms,
            place: evidence.place,
            island: evidence.island,
            costs: shares(evidence.costs),
            spots: evidence.spots,
            entities: evidence.entities,
            functions: evidence.functions,
            plugins: evidence.plugins,
            machine,
        };
        self.health(evidence.health);
        let changed = self.logged.as_ref().is_some_and(|(last, cause)| {
            now.saturating_duration_since(*last) >= CHANGED && !same_cause(cause, &detail.causes[0])
        });
        if changed || self.quiet_until.is_none_or(|until| now >= until) {
            warn!("{}", describe(&detail, self.report.disk));
            self.logged = Some((now, detail.causes[0].clone()));
            self.quiet_until = Some(now + REPEAT);
        }
        self.report.now = Some(detail);
    }

    fn calm(&mut self, now: Instant) {
        let Some(mut detail) = self.report.now.take() else {
            return;
        };
        let until = unix_ms();
        detail.until_ms = Some(until);
        if self.logged.take().is_some() {
            let lasted = until.saturating_sub(detail.since_ms) / 1000;
            info!("No longer lagging; it lasted about {lasted} seconds");
            self.quiet_until = Some(now + REPEAT);
        }
        self.report.last = Some(detail);
    }

    fn hitch(&mut self, hitch: LagHitch, now: Instant) {
        let detail = HitchDetail {
            at_ms: unix_ms(),
            ms: hitch.ms,
            place: hitch.place,
            costs: shares(hitch.costs),
        };
        if self
            .hitch_logged
            .is_none_or(|last| now.saturating_duration_since(last) >= HITCH_REPEAT)
        {
            warn!("{}", describe_hitch(&detail));
            self.hitch_logged = Some(now);
        }
        self.report.hitch = Some(detail);
    }

    fn health(&mut self, health: Health) {
        self.report.online = health.online;
        self.report.laggy = health
            .laggy
            .into_iter()
            .map(|(name, ms)| LaggyPlayer { name, ms })
            .collect();
        if let Some(disk) = health.disk
            && self.report.disk.is_none()
        {
            warn!(
                "The disk is slow: each access to the world files takes about {:.0} ms and {} more are waiting. New chunks load late, but this is not what sets the tick rate",
                disk.ms, disk.waiting
            );
        }
        self.report.disk = health.disk;
    }
}

/// 是不是同一个原因；只是百分比变了不算变。 / Same cause, whatever the percentages.
pub(crate) fn same_cause(a: &LagCause, b: &LagCause) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
        && match (a, b) {
            (LagCause::Plugin { .. } | LagCause::Function { .. } | LagCause::Work { .. }, _) => {
                a == b
            }
            _ => true,
        }
}

fn shares(costs: Vec<(LagCost, f64)>) -> Vec<CostShare> {
    costs
        .into_iter()
        .map(|(kind, ms)| CostShare { kind, ms })
        .collect()
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// 卡的时候读整机负载。 / Reads the load of the machine during lag.
struct Meter {
    system: System,
    own: Pid,
}

impl Meter {
    fn new() -> Option<Self> {
        let mut meter = Self {
            system: System::new().ok()?,
            own: sysinfo::get_current_pid().ok()?,
        };
        meter.refresh();
        Some(meter)
    }

    fn refresh(&mut self) {
        self.system.refresh_cpu_usage();
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu().without_tasks(),
        );
    }

    /// 上一次读到现在的平均。 / The mean since the last reading.
    fn read(&mut self) -> MachineLoad {
        self.refresh();
        let cores = self.system.cpus().len().max(1) as f32;
        // 同名的进程算一个程序（编译器、转码这类常常一开就是一串）。
        // Processes of one name are one program: compilers and encoders come in droves.
        let mut programs = std::collections::HashMap::<String, f32>::new();
        let mut server = 0.0;
        for (pid, process) in self.system.processes() {
            let percent = process.cpu_usage() / cores;
            if *pid == self.own {
                server = percent;
            } else if percent > 0.0 {
                *programs
                    .entry(process.name().to_string_lossy().into_owned())
                    .or_default() += percent;
            }
        }
        MachineLoad {
            system: self.system.global_cpu_usage(),
            server,
            top: programs.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)),
        }
    }
}

/// 说出原因，重要的在前。 / Name the causes, the most important first.
fn judge(evidence: &LagEvidence, machine: Option<&MachineLoad>) -> Vec<LagCause> {
    let interval = 1e3 / evidence.target_tps;
    let on_cpu = evidence.on_cpu.unwrap_or(1.0);
    let idle = evidence.place == LagPlace::Process;
    let queued = evidence
        .costs
        .first()
        .is_some_and(|(cost, _)| *cost == LagCost::Queue);
    let kept_waiting = idle || queued || on_cpu < STARVED;

    let machine = kept_waiting.then(|| match machine {
        Some(load)
            if load.system >= MACHINE_BUSY && load.system - load.server >= ELSEWHERE_BUSY =>
        {
            let (program, program_percent) = load
                .top
                .clone()
                .map_or((None, 0.0), |(name, percent)| (Some(name), percent));
            Some(LagCause::CpuElsewhere {
                percent: load.system - load.server,
                program,
                program_percent,
            })
        }
        Some(load) if load.system >= MACHINE_BUSY && evidence.generating > 0 => {
            Some(LagCause::Generating {
                chunks: evidence.generating,
            })
        }
        // 活多到线程不够用，CPU 又是自己占的：那就是活太多。
        // More work than threads and the CPU is our own: simply too much work.
        _ if queued && on_cpu >= STARVED => None,
        _ if evidence.health.disk.is_some() => Some(LagCause::DiskSlow),
        _ => Some(LagCause::Starved),
    });
    let machine = machine.flatten();
    if idle {
        return vec![machine.unwrap_or(LagCause::Starved)];
    }
    let cost_of = |kind: LagCost| {
        let found = evidence.costs.iter().find(|(cost, _)| *cost == kind);
        found.map_or(0.0, |(_, ms)| *ms)
    };
    let queue = cost_of(LagCost::Queue);

    let share = |ms: f64| ms / evidence.tick_ms.max(1e-3);
    let plugins: f64 = evidence.plugins.iter().map(|plugin| plugin.ms).sum();
    let functions = cost_of(LagCost::Functions);
    // 插件在回调里等数据库、等文件时也不占 CPU。没在跑的时间都在插件里，就是它，不是机器。
    // A plugin that waits for a database or a file in its callback is off the CPU as well. When the
    // time off it was spent inside plugins, they are the cause and not the machine.
    let off_cpu = (evidence.tick_ms - queue) * (1.0 - on_cpu);
    let blocked = plugins.max(cost_of(LagCost::Plugins)) >= 0.8 * off_cpu;
    let machine = machine.filter(|cause| *cause != LagCause::Starved || !blocked);
    let work = if let Some(plugin) = evidence.plugins.first()
        && share(plugins) >= NAMED_SHARE
        && plugins >= functions
    {
        LagCause::Plugin {
            name: plugin.name.clone(),
        }
    } else if share(functions) >= NAMED_SHARE {
        LagCause::Function {
            name: evidence.functions.first().map(|named| named.name.clone()),
        }
    } else {
        LagCause::Work {
            cost: evidence
                .costs
                .iter()
                .find(|(cost, _)| machine.is_none() || *cost != LagCost::Queue)
                .map_or(LagCost::Other, |(cost, _)| *cost),
        }
    };
    let Some(machine) = machine else {
        return vec![work];
    };
    // 真正算的时间一刻装得下，没人抢 CPU 就不会卡。
    // The real work fits into one tick: without the contention there would be no lag.
    if (evidence.tick_ms - queue) * on_cpu <= interval {
        vec![machine]
    } else {
        vec![work, machine]
    }
}

fn label(cost: LagCost) -> &'static str {
    match cost {
        LagCost::Entities => "mobs and other entities",
        LagCost::Redstone => "redstone and other block updates",
        LagCost::Machines => "hoppers, furnaces and other working blocks",
        LagCost::Growth => "crop growth and mob spawning",
        LagCost::Light => "lighting",
        LagCost::Functions => "data pack functions",
        LagCost::Plugins => "plugins",
        LagCost::Requests => "player actions and commands",
        LagCost::Sending => "sending changes to players",
        LagCost::Saving => "saving",
        LagCost::Chunks => "loading chunks",
        LagCost::Queue => "waiting for a free thread",
        LagCost::Other => "other work",
    }
}

fn write_place(line: &mut String, place: &LagPlace) {
    let _ = match place {
        LagPlace::Area {
            dimension, players, ..
        } if players.is_empty() => write!(line, "an area without players in {dimension}"),
        LagPlace::Area {
            dimension,
            players,
            player_count,
        } => {
            let _ = write!(line, "the area of {}", players.join(", "));
            if *player_count > players.len() {
                let _ = write!(line, " and {} more", player_count - players.len());
            }
            write!(line, " in {dimension}")
        }
        LagPlace::Server | LagPlace::Process => write!(line, "the whole server"),
    };
}

fn write_costs(line: &mut String, costs: &[CostShare], tick_ms: f64) {
    let shown: Vec<String> = costs
        .iter()
        .map(|cost| (cost.kind, cost.ms / tick_ms.max(1e-3) * 100.0))
        .filter(|(_, percent)| *percent >= 5.0)
        .take(3)
        .map(|(kind, percent)| format!("{} {percent:.0}%", label(kind)))
        .collect();
    if !shown.is_empty() {
        let _ = write!(line, ". Time goes to: {}", shown.join(", "));
    }
}

fn counted(things: &[Counted]) -> String {
    things
        .iter()
        .map(|thing| {
            let name = thing.id.strip_prefix("minecraft:").unwrap_or(thing.id);
            format!("{name} x{}", thing.count)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// 控制台和日志文件里的一行。 / The line for the console and the log file.
fn describe(detail: &LagDetail, disk: Option<SlowDisk>) -> String {
    let mut line = "Lagging: ".to_owned();
    write_place(&mut line, &detail.place);
    let _ = write!(
        line,
        " runs at {:.1} of {:.0} ticks per second. Cause: ",
        detail.tps, detail.target_tps
    );
    for (index, cause) in detail.causes.iter().enumerate() {
        if index > 0 {
            line.push_str("; also ");
        }
        let _ = match cause {
            LagCause::CpuElsewhere {
                percent,
                program,
                program_percent,
            } => {
                let _ = write!(
                    line,
                    "other programs use {percent:.0}% of this machine's CPU"
                );
                match program {
                    Some(program) => write!(line, " ({program} {program_percent:.0}%)"),
                    None => Ok(()),
                }
            }
            LagCause::Generating { chunks } => write!(
                line,
                "generating new terrain keeps the CPU busy ({chunks} chunks to go)"
            ),
            LagCause::Starved => write!(
                line,
                "the server does not get the CPU time it needs although no other program here is busy; the host may limit the CPU, or memory is short"
            ),
            LagCause::DiskSlow => match disk {
                Some(disk) => write!(line, "the disk is slow ({:.0} ms per access)", disk.ms),
                None => write!(line, "the disk is slow"),
            },
            LagCause::Plugin { name } => write!(line, "the plugin {name}"),
            LagCause::Function { name: Some(name) } => {
                write!(line, "data pack functions, mostly {name}")
            }
            LagCause::Function { name: None } => write!(line, "data pack functions"),
            LagCause::Work { cost } => write!(line, "{}", label(*cost)),
        };
    }
    // 不是活多的时候，各类活的占比只会误导。
    // When work is not the cause, its breakdown would only mislead.
    let work = detail.causes.iter().any(|cause| {
        matches!(
            cause,
            LagCause::Work { .. } | LagCause::Plugin { .. } | LagCause::Function { .. }
        )
    });
    if !work {
        return line;
    }
    write_costs(&mut line, &detail.costs, detail.tick_ms);
    let named = |line: &mut String, title: &str, list: &[Named]| {
        if !list.is_empty() {
            let list: Vec<String> = list
                .iter()
                .take(3)
                .map(|named| format!("{} {:.1} ms", named.name, named.ms))
                .collect();
            let _ = write!(line, ". {title} per tick: {}", list.join(", "));
        }
    };
    named(&mut line, "Plugins", &detail.plugins);
    if detail
        .costs
        .iter()
        .any(|cost| cost.kind == LagCost::Functions && cost.ms >= 0.1 * detail.tick_ms)
    {
        named(&mut line, "Functions", &detail.functions);
    }
    if let Some(spot) = detail.spots.first() {
        let _ = write!(
            line,
            ". Heaviest spot: {} {} {} in {}, about {:.0} ms per tick",
            spot.x, spot.y, spot.z, spot.dimension, spot.ms
        );
        if spot.entities > 0 {
            let _ = write!(
                line,
                ", {} entities ({})",
                spot.entities,
                counted(&spot.kinds)
            );
        }
        if !spot.blocks.is_empty() {
            let _ = write!(line, ", working blocks: {}", counted(&spot.blocks));
        }
        if !spot.players.is_empty() {
            let _ = write!(line, ", near {}", spot.players.join(", "));
        }
    }
    line
}

fn describe_hitch(hitch: &HitchDetail) -> String {
    let mut line = format!("One tick took {:.0} ms in ", hitch.ms);
    write_place(&mut line, &hitch.place);
    if hitch.costs.is_empty() {
        line.push_str(": the machine did not run the server meanwhile");
    } else {
        write_costs(&mut line, &hitch.costs, hitch.ms);
    }
    line
}

#[cfg(test)]
#[path = "lag/tests.rs"]
mod tests;
