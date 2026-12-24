//! 分多刻放模板：主控按区块挂票、等区块加载，把每一块交给拥有它的岛写，写完再叫 `done`。
//!
//! 一个区块先写方块，四周的方块都写好以后再放实体。同一片地方的两次放置按先后来，后一次等前一次
//! 做完。插件停用、关服和区块一直加载不出来时停下，已经写进去的留着。
//!
//! Placing structures over several ticks. The master holds tickets, waits for chunks to load, hands
//! each to the island owning it and calls `done` at the end.
//!
//! A chunk gets its blocks first and its entities once the blocks around it are in. Placements on
//! the same ground run in order. When the plugin is disabled, the server stops or a chunk never
//! loads, the placement ends and what was written stays.
use std::collections::BTreeMap;

use mc_bamboo_plugin::{Receipt, RetireReason, Target};
use mc_bamboo_world::ticket::{FULL_CHUNK_LEVEL, TicketType};

use super::*;
use crate::plugin::blocks::{
    Message, feedback,
    place::{Plan, Step, Work},
};

/// 一次放置同时开着几块。 / Chunks one placement keeps open.
const OPEN: usize = 64;
/// 全部放置加起来同时开着几块。 / Chunks all placements keep open together.
const OPEN_IN_ALL: usize = 256;
/// 这么多刻一块都没有进展就放弃。 / Ticks without any progress before giving up.
pub(super) const PATIENCE: u64 = 1200;
/// `done` 交出去以后票再留几刻，回调里还能用那片地方。
/// Ticks the tickets outlive `done`, so its callback can still use the place.
const LINGER: u64 = 4;

/// 还没做完的一块。 / A chunk not finished yet.
struct Open {
    step: Step,
    /// 这一刻在岛上。 / On an island this tick.
    away: bool,
}

pub(super) struct Job {
    id: u64,
    plan: Arc<Plan>,
    receipt: Receipt,
    /// `at` 那一块，从头持到尾，`done` 在它的岛上叫。
    /// The chunk of `at`, held throughout, on whose island `done` is called.
    home: ChunkPos,
    started: bool,
    /// 最小的区块和两个方向各有几块。 / The lowest chunk and the extent both ways.
    base: ChunkPos,
    wide: i32,
    long: i32,
    /// 下一块要开的。 / The next chunk to open.
    next: usize,
    open: BTreeMap<usize, Open>,
    /// 方块已经写好的。 / Chunks whose blocks are in.
    written: Vec<bool>,
    /// `done` 已经交给岛，等它说叫过了。 / `done` is with an island, which has yet to confirm the call.
    calling: bool,
    /// 上一次有进展是第几刻，排队等名额、等份额也算。
    /// When it last got anywhere; waiting its turn for slots or an island's share counts too.
    pub(super) moved: u64,
    /// 已经叫过 `done`，到这一刻放票。 / `done` was called; release the tickets at this tick.
    ended: Option<u64>,
}

impl Job {
    fn new(id: u64, plan: Arc<Plan>, receipt: Receipt, now: u64) -> Self {
        let base = plan.lo.chunk();
        let (wide, long) = if plan.is_empty() {
            (0, 0)
        } else {
            (
                ((plan.hi.x - 1) >> 4) - base.x + 1,
                ((plan.hi.z - 1) >> 4) - base.z + 1,
            )
        };
        Self {
            id,
            home: plan.at.chunk(),
            started: false,
            base,
            wide,
            long,
            next: 0,
            open: BTreeMap::new(),
            written: vec![false; wide as usize * long as usize],
            calling: false,
            moved: now,
            ended: None,
            plan,
            receipt,
        }
    }

    /// 装成一块都不会有回音、已经等够了。 / Pretend no chunk will answer and time is up.
    #[cfg(test)]
    pub(super) fn stall(&mut self) {
        self.open.values_mut().for_each(|open| open.away = true);
        self.moved = 0;
    }

    /// 装成把全部名额占着，返回原来开着的。 / Pretend to hold every slot; returns what was open.
    #[cfg(test)]
    pub(super) fn fill_window(&mut self) -> usize {
        let real = self.written.len();
        let step = Step::Blocks(None);
        for index in 0..OPEN_IN_ALL {
            self.open.insert(real + index, Open { step, away: true });
        }
        real
    }

    #[cfg(test)]
    pub(super) fn empty_window(&mut self, real: usize) {
        self.open.retain(|&index, _| index < real);
    }

    /// 一块都还没开。 / No chunk was opened yet.
    #[cfg(test)]
    pub(super) fn untouched(&self) -> bool {
        self.open.is_empty() && self.next == 0
    }

    fn chunk(&self, index: usize) -> ChunkPos {
        let index = index as i32;
        ChunkPos::new(
            self.base.x + index / self.long,
            self.base.z + index % self.long,
        )
    }

    fn index(&self, chunk: ChunkPos) -> usize {
        ((chunk.x - self.base.x) * self.long + chunk.z - self.base.z) as usize
    }

    fn overlaps(&self, other: &Self) -> bool {
        let (a, b) = (&self.plan, &other.plan);
        a.dim == b.dim
            && self.base.x < other.base.x + other.wide
            && other.base.x < self.base.x + self.wide
            && self.base.z < other.base.z + other.long
            && other.base.z < self.base.z + self.long
    }

    /// 四周在范围里的方块都写好了。 / The blocks around it that belong to the placement are in.
    fn surrounded(&self, index: usize) -> bool {
        let (x, z) = (index as i32 / self.long, index as i32 % self.long);
        let across = (x - 1).max(0)..=(x + 1).min(self.wide - 1);
        let mut along = across.flat_map(|x| {
            ((z - 1).max(0)..=(z + 1).min(self.long - 1)).map(move |z| (x * self.long + z) as usize)
        });
        along.all(|near| self.written[near])
    }

    /// 方块还没写好的才占名额；写好了等邻居的不占，不然窗口会自己堵死。
    /// Only chunks still waiting for blocks count, or those waiting for neighbours would fill the
    /// window for good.
    fn busy(&self) -> usize {
        let blocks = |open: &&Open| matches!(open.step, Step::Blocks(_));
        self.open.values().filter(blocks).count()
    }
}

/// 全部没做完的放置。 / Every unfinished placement.
#[derive(Default)]
pub(in crate::world) struct Placings {
    pub(super) jobs: Vec<Job>,
    pub(super) held: BTreeMap<(DimId, ChunkPos), u32>,
    serial: u64,
    pub(super) clock: u64,
    /// 已经收回过的插件。 / Plugins already reclaimed.
    gone: Vec<bool>,
}

type Ops = [Vec<TicketOp>; DimId::COUNT];

impl Placings {
    fn hold(&mut self, ops: &mut Ops, dim: DimId, pos: ChunkPos) {
        let count = self.held.entry((dim, pos)).or_default();
        *count += 1;
        if *count == 1 {
            // 比整块低一级：这一块和四周八块都加载好，光照能传过去；不带模拟，什么都不会跑起来。
            // One level below full: this chunk and the eight around it load, so light can spread.
            // The type does not simulate, so nothing starts running.
            ops[dim.index()].push(TicketOp::Add {
                ty: TicketType::PluginPlacing,
                pos,
                level: FULL_CHUNK_LEVEL - 1,
            });
        }
    }

    fn release(&mut self, ops: &mut Ops, dim: DimId, pos: ChunkPos) {
        let Some(count) = self.held.get_mut(&(dim, pos)) else {
            return;
        };
        *count -= 1;
        if *count == 0 {
            self.held.remove(&(dim, pos));
            ops[dim.index()].push(TicketOp::Remove {
                ty: TicketType::PluginPlacing,
                pos,
                level: FULL_CHUNK_LEVEL - 1,
            });
        }
    }

    fn close(&mut self, ops: &mut Ops, job: &Job) {
        for &index in job.open.keys() {
            self.release(ops, job.plan.dim, job.chunk(index));
        }
        if job.started {
            self.release(ops, job.plan.dim, job.home);
        }
    }

    /// 记下一块做到哪一步，做完的放票。整次放置这下算完了时返回它的插件。
    /// Note a chunk's step, releasing it when done. Returns the plugin when this settles the whole
    /// placement.
    fn report(&mut self, ops: &mut Ops, id: u64, chunk: ChunkPos, step: Step) -> Option<usize> {
        let now = self.clock;
        let job = self.jobs.iter_mut().find(|job| job.id == id)?;
        // 岛拿到手却没轮上，是份额用完了，不是卡住了。
        // An island that took it without progress had used up its share; nothing is stuck.
        job.moved = now;
        if std::mem::take(&mut job.calling) {
            if step != Step::Done {
                return None;
            }
            job.ended = Some(now + LINGER);
            return Some(job.receipt.plugin());
        }
        let index = job.index(chunk);
        let open = job.open.get_mut(&index)?;
        open.away = false;
        open.step = step;
        if !matches!(step, Step::Blocks(_)) {
            job.written[index] = true;
        }
        if step == Step::Done {
            job.open.remove(&index);
            let dim = job.plan.dim;
            self.release(ops, dim, chunk);
        }
        None
    }

    /// 开新的一批块。 / Open the next chunks.
    fn advance(&mut self, ops: &mut Ops) {
        let mut busy: usize = self.jobs.iter().map(Job::busy).sum();
        for at in 0..self.jobs.len() {
            let (before, rest) = self.jobs.split_at_mut(at);
            let job = &mut rest[0];
            let blocked = before
                .iter()
                .any(|earlier| earlier.ended.is_none() && earlier.overlaps(job));
            if blocked {
                job.moved = self.clock;
                continue;
            }
            let mut opened = Vec::new();
            if !job.started {
                job.started = true;
                opened.push(job.home);
            }
            if job.open.is_empty() && job.next < job.written.len() {
                job.moved = self.clock;
            }
            let mut mine = job.busy();
            while job.next < job.written.len() && mine < OPEN && busy < OPEN_IN_ALL {
                let step = Step::Blocks(None);
                job.open.insert(job.next, Open { step, away: false });
                opened.push(job.chunk(job.next));
                job.next += 1;
                mine += 1;
                busy += 1;
            }
            let dim = job.plan.dim;
            for chunk in opened {
                self.hold(ops, dim, chunk);
            }
        }
    }
}

impl World {
    /// 每刻一次：照做岛上排来的事，推进没做完的放置。没有插件用到时只读一个标志。
    /// Once a tick: do what islands queued and move placements along. Reads one flag when unused.
    pub(in crate::world) fn run_plugin_blocks(&mut self) {
        let Some(session) = self.plugins.clone() else {
            return;
        };
        self.reclaim_plugin_blocks(&session);
        let messages = session.blocks.take();
        if messages.is_empty() && self.placings.jobs.is_empty() {
            return;
        }
        self.placings.clock += 1;
        let mut ops = Ops::default();
        self.do_plugin_blocks(&session, messages, &mut ops);
        if self.placings.jobs.is_empty() {
            self.apply_placing_tickets(ops);
            return;
        }
        let now = self.placings.clock;
        let given_up: Vec<Job> = self
            .placings
            .jobs
            .extract_if(.., |job| {
                job.ended.is_none() && now - job.moved > PATIENCE
                    || session.hooks.plugins()[job.receipt.plugin()].disabled()
            })
            .collect();
        for job in given_up {
            self.placings.close(&mut ops, &job);
            self.retire_placing(&session, &job, RetireReason::NotLoaded);
        }
        let ended = |job: &mut Job| job.ended.is_some_and(|at| at <= now);
        let ended: Vec<Job> = self.placings.jobs.extract_if(.., ended).collect();
        for job in ended {
            self.placings.close(&mut ops, &job);
        }
        self.placings.advance(&mut ops);
        // 票可能要建新岛，那时停着的岛上不能有排好的事，所以票先放，活后排。
        // Tickets may create islands, which needs parked ones without queued work: tickets first.
        self.apply_placing_tickets(ops);
        self.finish_placings();
        self.hand_out_placings();
    }

    /// 照做岛上和主控上排来的事。 / Do what islands and the master queued.
    fn do_plugin_blocks(&mut self, session: &Arc<Session>, messages: Vec<Message>, ops: &mut Ops) {
        for message in messages {
            match message {
                Message::Place(plan, receipt) => {
                    if session.hooks.plugins()[receipt.plugin()].disabled() {
                        self.retire_receipt(session, receipt, RetireReason::Gone);
                        continue;
                    }
                    let placings = &mut self.placings;
                    placings.serial += 1;
                    let job = Job::new(placings.serial, plan, receipt, placings.clock);
                    placings.jobs.push(job);
                }
                Message::Report { job, chunk, step } => {
                    if let Some(plugin) = self.placings.report(ops, job, chunk, step) {
                        session.blocks.settled(plugin);
                    }
                }
                Message::Deliver(task) => self.route_plugin_delivery(task),
                Message::NewMap(id) => {
                    let maps = self.master.global.maps_mut();
                    maps.insert(id, feedback::blank_map());
                }
                Message::PaintMap(id, at, colors) => {
                    if let Some(map) = self.master.global.maps_mut().get_mut(id) {
                        feedback::paint(map, at, &colors);
                    }
                }
            }
        }
    }

    fn apply_placing_tickets(&mut self, ops: Ops) {
        for (dim, ops) in DimId::ALL.into_iter().zip(ops) {
            if !ops.is_empty() {
                self.apply_ticket_ops_in(dim, ops);
            }
        }
    }

    fn retire_placing(&mut self, session: &Arc<Session>, job: &Job, why: RetireReason) {
        if job.ended.is_none() {
            self.retire_receipt(session, job.receipt, why);
        }
    }

    /// 告诉插件没办成；停用了的不会被叫，但名额照样还。
    /// Tell the plugin it failed. A disabled one is not called, but its place is given back.
    fn retire_receipt(&mut self, session: &Arc<Session>, receipt: Receipt, why: RetireReason) {
        session.blocks.settled(receipt.plugin());
        let task = receipt.schedule(Target::Retired(why), 1);
        self.with_global_plugin(|ctx| session.hooks.task(task, 0, true, ctx, None));
    }

    /// 全写完的叫 `done`，在 `at` 那座岛上；它不在手里就等下一刻。岛说叫过了才算完，它要是
    /// 半路没了，等够了就改叫 `retired`。
    ///
    /// Call `done` for finished ones on the island of `at`, waiting a tick when that is away. It
    /// only counts once the island confirms; should that be lost, `retired` follows after the wait.
    fn finish_placings(&mut self) {
        for job in &mut self.placings.jobs {
            let whole = job.started && job.next == job.written.len() && job.open.is_empty();
            if !whole || job.calling || job.ended.is_some() {
                continue;
            }
            let (dim, chunk) = (job.plan.dim, job.home);
            let owner = self.islands.island_of_chunk_in(dim, chunk);
            let Some(island) = owner.and_then(|id| self.islands.get_mut(id)) else {
                continue;
            };
            if !island.region.chunks.is_loaded(chunk) {
                continue;
            }
            let Some(local) = &mut island.region.plugins else {
                continue;
            };
            let target = Target::At(dim.index() as u64, chunk.x, chunk.z);
            job.calling = true;
            local.placing.push(Work {
                job: job.id,
                plan: job.plan.clone(),
                chunk,
                step: Step::Done,
                done: Some(job.receipt.schedule(target, 1)),
            });
        }
    }

    /// 把加载好的块交给拥有它、又在主控手里的岛。 / Hand loaded chunks to parked islands owning them.
    fn hand_out_placings(&mut self) {
        for job in &mut self.placings.jobs {
            let (dim, long, base) = (job.plan.dim, job.long, job.base);
            let ready: Vec<usize> = job
                .open
                .iter()
                .filter(|&(&index, open)| match open.step {
                    _ if open.away => false,
                    Step::Blocks(_) => true,
                    Step::Entities => job.surrounded(index),
                    Step::Done => false,
                })
                .map(|(&index, _)| index)
                .collect();
            for index in ready {
                let at = index as i32;
                let chunk = ChunkPos::new(base.x + at / long, base.z + at % long);
                let Some(id) = self.islands.island_of_chunk_in(dim, chunk) else {
                    continue;
                };
                let Some(island) = self.islands.get_mut(id) else {
                    continue;
                };
                let around = (-1..=1).flat_map(|x| (-1..=1).map(move |z| (x, z)));
                let loaded = |(x, z)| {
                    let near = ChunkPos::new(chunk.x + x, chunk.z + z);
                    island.region.chunks.is_loaded(near)
                };
                if !around.into_iter().all(loaded) {
                    continue;
                }
                if let Some(local) = &mut island.region.plugins
                    && let Some(open) = job.open.get_mut(&index)
                {
                    open.away = true;
                    local.placing.push(Work {
                        job: job.id,
                        plan: job.plan.clone(),
                        chunk,
                        step: open.step,
                        done: None,
                    });
                }
            }
        }
    }

    /// 插件停用以后收回它的模板和假方块，每个插件一次。
    /// Reclaim a disabled plugin's structures and false blocks, once per plugin.
    fn reclaim_plugin_blocks(&mut self, session: &Session) {
        let plugins = session.hooks.plugins();
        let known = &mut self.placings.gone;
        known.resize(plugins.len(), false);
        let mut gone = Vec::new();
        for (index, plugin) in plugins.iter().enumerate() {
            if plugin.disabled() && !known[index] {
                known[index] = true;
                gone.push(index);
            }
        }
        if !gone.is_empty()
            && let Some(task) = session.blocks.reclaim(gone)
        {
            self.route_plugin_delivery(task);
        }
    }

    /// 关服：没做完的放置都不做了，告诉插件没办成，票全部放掉，从此不收新的。要在 `on_disable`
    /// 之前叫；停用以后再叫一次，把 `on_disable` 里画的地图也画上。岛不会再跑了，什么都不能再排给岛。
    ///
    /// Shutdown: drop every unfinished placement, telling its plugin it failed, release all tickets
    /// and take no more. Call it before `on_disable`, and once more after for maps painted there.
    /// Islands do not run again, so nothing may be queued on them.
    pub(in crate::world) fn stop_placings(&mut self) {
        let Some(session) = self.plugins.clone() else {
            return;
        };
        session.blocks.close();
        let mut ops = Ops::default();
        self.do_plugin_blocks(&session, session.blocks.take(), &mut ops);
        for job in std::mem::take(&mut self.placings.jobs) {
            self.placings.close(&mut ops, &job);
            self.retire_placing(&session, &job, RetireReason::Stopping);
        }
        self.apply_placing_tickets(ops);
    }
}
