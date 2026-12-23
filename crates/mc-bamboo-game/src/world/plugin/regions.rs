//! 1.4 里归主控的那几样：区域表、等区块、几个人合着借、区块票存盘、运行状况。
//!
//! 插件交来的请求攒到下一刻发快照之前处理，所以「下一刻生效」对每座岛都是同一刻。
//!
//! The master's share of 1.4: the region table, chunk waits, joint borrows, saved chunk tickets
//! and metrics.
//!
//! Requests are handled just before the next tick's snapshot goes out, so "effective next tick"
//! means the same tick on every island.
use super::*;
use crate::plugin::regions::{Index, Notice, Request, Together, Wait, Watch};
use mc_bamboo_plugin::{
    RetireReason, TicketChange,
    abi::{self, Handle},
};
use std::{collections::BTreeSet, time::Duration};

/// 存着各插件的票，不混进官方的 `chunk_tickets.dat`：官方读不认识的种类会报错。
/// Holds plugins' tickets apart from vanilla's `chunk_tickets.dat`, whose codec rejects unknown
/// types.
pub(super) const SAVED_TICKETS: &str = "bamboo:plugin_chunk_tickets";
/// 要合着借的人暂时不在岛上（换维度、看片尾）或者岛没停下来，最多等这么多刻。
/// Ticks to wait for players who are between islands or in the credits, or whose islands are
/// running.
const GATHERING: u32 = super::super::transits::TRANSIT_TIMEOUT as u32;
const PUBLISH: Duration = Duration::from_secs(1);

/// 等着的一片区块。 / A square being waited for.
struct Waiting {
    wait: Wait,
    left: u32,
    /// 前面这么多块已经到了。票占着，到了就不会走。
    /// This many chunks have arrived; the ticket keeps them from leaving.
    ready: u32,
    /// 回调已经交给岛，跑完放票。 / The callback is with its island; release the ticket afterwards.
    done: bool,
}

/// 等着合起来的几个人。 / Players waiting to be brought together.
struct Gathering {
    work: Together,
    /// 延时之外再多等一阵。 / The delay plus the extra time players may take.
    left: u32,
}

/// 上一次公布的。 / What was published last.
struct Published {
    /// 这一秒从什么时候、第几刻算起。 / When and at which tick the current second began.
    at: Instant,
    ticks: i32,
    metrics: abi::ServerMetrics,
}

#[derive(Default)]
pub(super) struct Ground {
    index: Index,
    watches: BTreeMap<Handle, Arc<Watch>>,
    waits: Vec<Waiting>,
    gatherings: Vec<Gathering>,
    published: Option<Published>,
}

/// 这片的第 `index` 块。 / Chunk `index` of the square.
fn chunk_of(wait: &Wait, index: u32) -> ChunkPos {
    let side = wait.radius * 2 + 1;
    let index = index as i32;
    ChunkPos::new(
        wait.x - wait.radius + index / side,
        wait.z - wait.radius + index % side,
    )
}

fn owner(handle: Handle) -> usize {
    ((handle >> 32) as usize).saturating_sub(1)
}

impl World {
    /// 收下插件交来的，换上新的区域表。在发快照之前。
    /// Take what plugins handed over and put up the new region table, before the snapshot goes out.
    pub(in crate::world) fn take_plugin_requests(&mut self) {
        let Some(session) = self.plugins.clone() else {
            return;
        };
        let now = self.master.global.server_ticks();
        let ground = &mut self.plugin_tickets.ground;
        let before = ground.index.version;
        for request in std::mem::take(&mut self.master.global.plugin_requests) {
            match request {
                Request::Watch(watch) => {
                    if !session.hooks.plugins()[watch.plugin].disabled() {
                        ground.watches.insert(watch.handle, watch.clone());
                        ground.index.insert(watch);
                    }
                }
                Request::Unwatch(handle) => {
                    if let Some(watch) = ground.watches.remove(&handle) {
                        ground.index.remove(&watch);
                    }
                }
                Request::Wait(wait) => ground.waits.push(Waiting {
                    left: wait.timeout,
                    wait,
                    ready: 0,
                    done: false,
                }),
                Request::Read(read) => self.plugin_tickets.chunks.reads.push(read),
                Request::Discard(work) => {
                    let until = now.wrapping_add(chunks::SETTLING);
                    self.plugin_tickets.chunks.waiting.push_back((work, until));
                }
                Request::Together(work) => ground.gatherings.push(Gathering {
                    left: work.delay.max(1).saturating_add(GATHERING),
                    work,
                }),
            }
        }
        // 每个插件看一眼它最前面的那片，不用挨片看。
        // One look at each plugin's first region instead of walking them all.
        let mut from = 0;
        while let Some((&handle, _)) = ground.watches.range(from..).next() {
            let plugin = owner(handle);
            let next = (plugin as u64 + 2) << 32;
            if session.hooks.plugins()[plugin].disabled() {
                let rest = ground.watches.split_off(&next);
                let gone = ground.watches.split_off(&((plugin as u64 + 1) << 32));
                ground.watches.extend(rest);
                for watch in gone.values() {
                    ground.index.remove(watch);
                }
                session.regions.forget_watches(plugin);
            }
            from = next;
        }
        if ground.index.version != before {
            self.master.global.plugin_regions = Some(Arc::new(ground.index.clone()));
        }
        self.publish_plugin_board(&session);
    }

    /// 每秒算一次；中间有人进出就只换人数。 / Worked out every second, with players kept current.
    pub(super) fn publish_plugin_board(&mut self, session: &Session) {
        let now = Instant::now();
        let max_players = self.max_players().max(0) as u32;
        let ground = &mut self.plugin_tickets.ground;
        let global = &self.master.global;
        let (ticks, players) = (global.server_ticks(), global.online() as u32);
        let rate = &global.tick_rate;
        let target = f64::from(rate.snapshot.state.rate);
        let metrics = match &mut ground.published {
            Some(last) if now.duration_since(last.at) < PUBLISH => {
                if last.metrics.players == players {
                    return;
                }
                last.metrics.players = players;
                last.metrics
            }
            last => {
                let tps = last.as_ref().map_or(target, |last| {
                    let seconds = now.duration_since(last.at).as_secs_f64();
                    f64::from(ticks.wrapping_sub(last.ticks)) / seconds
                });
                // 一秒里数出 21 刻只是边界正好落在里面。
                // 21 ticks within a second only means both ends fit.
                let tps = if tps < target * 1.1 {
                    tps.min(target)
                } else {
                    tps
                };
                let (mean, peak) = rate.recent();
                let metrics = abi::ServerMetrics {
                    tps,
                    mean_mspt: mean.as_secs_f64() * 1e3,
                    peak_mspt: peak.as_secs_f64() * 1e3,
                    target_tps: target,
                    players,
                    max_players,
                    islands: self.islands.ids().len() as u32,
                    uptime_ticks: ticks.into(),
                    ..Default::default()
                };
                // 开服准备的时间不算进第一秒。 / Start-up does not count towards the first second.
                if ticks != 0 {
                    *last = Some(Published {
                        at: now,
                        ticks,
                        metrics,
                    });
                }
                metrics
            }
        };
        let state = global.state();
        session.regions.board.generated_by(&global.world_gen);
        session.regions.board.publish(
            now,
            Notice {
                metrics,
                difficulty: state.difficulty as i32,
                seed: state.seed,
            },
        );
    }

    /// 票挂好以后：到齐的交给岛，等太久的退回。
    /// Once tickets are placed: hand over what has arrived and give up on what took too long.
    pub(in crate::world) fn advance_plugin_waits(&mut self) {
        self.advance_plugin_chunks();
        self.advance_player_files();
        if self.plugin_tickets.ground.waits.is_empty()
            && self.plugin_tickets.ground.gatherings.is_empty()
        {
            return;
        }
        let Some(session) = self.plugins.clone() else {
            return;
        };
        let disabled = |plugin: usize| session.hooks.plugins()[plugin].disabled();
        let mut waits = std::mem::take(&mut self.plugin_tickets.ground.waits);
        let mut release = Vec::new();
        waits.retain_mut(|waiting| {
            let keep =
                !disabled(waiting.wait.receipt.plugin()) && self.advance_wait(&session, waiting);
            if !keep && !waiting.wait.keep {
                release.push(waiting.wait.ticket);
            }
            keep
        });
        self.plugin_tickets.ground.waits.append(&mut waits);
        for ticket in release {
            session.regions.release(ticket);
            let change = TicketChange::Release(ticket);
            self.master.global.plugin_ticket_changes.push(change);
        }

        let mut gatherings = std::mem::take(&mut self.plugin_tickets.ground.gatherings);
        gatherings.retain_mut(|gathering| {
            gathering.left -= 1;
            !disabled(gathering.work.receipt.plugin())
                && (gathering.left > GATHERING || !self.gather_players(&session, gathering))
        });
        self.plugin_tickets
            .ground
            .gatherings
            .append(&mut gatherings);
    }

    /// 返回还要不要接着等。 / Whether to keep waiting.
    fn advance_wait(&mut self, session: &Session, waiting: &mut Waiting) -> bool {
        let wait = &waiting.wait;
        let center = ChunkPos::new(wait.x, wait.z);
        let home = self.islands.island_of_chunk_in(wait.dim, center);
        // 岛还在跑，回来再说。 / Its island is still running; look again once it is back.
        if home.is_some_and(|id| !self.islands.is_parked(id)) {
            return true;
        }
        if waiting.done {
            // 岛把手上的任务都跑完了才放票，回调里那片地方一直在。
            // Release only once the island has run its tasks, so the callback finds the ground there.
            return home
                .and_then(|id| self.islands.get(id))
                .and_then(|island| island.region.plugins.as_ref())
                .is_some_and(|local| !local.due.is_empty());
        }
        let side = wait.radius as u32 * 2 + 1;
        let loaded = |ready| {
            home.and_then(|id| self.islands.get(id))
                .is_some_and(|island| island.region.chunks.is_loaded(chunk_of(wait, ready)))
        };
        while waiting.ready < side * side && loaded(waiting.ready) {
            waiting.ready += 1;
        }
        if waiting.ready == side * side {
            // 数的中间岛可能拆过，交出去之前整片再对一遍。
            // Islands may have split while counting, so check the whole square once more.
            if (0..side * side).all(loaded) {
                let target = Target::At(wait.dim.index() as u64, wait.x, wait.z);
                let task = wait.receipt.schedule(target, 1);
                let island = home.and_then(|id| self.islands.get_mut(id));
                let local = island.and_then(|island| island.region.plugins.as_mut());
                local.expect("刚查过的岛").due.push((task, 0));
                waiting.done = true;
                // 票归插件的话没有什么要等了。 / With the ticket kept there is nothing left to do.
                return !wait.keep;
            }
            waiting.ready = 0;
        }
        waiting.left -= 1;
        if waiting.left != 0 {
            return true;
        }
        let target = Target::At(wait.dim.index() as u64, wait.x, wait.z);
        let task = wait.receipt.schedule(target, 1);
        self.retire_plugin_task(session, task.because(RetireReason::TimedOut));
        false
    }

    pub(super) fn retire_plugin_task(&mut self, session: &Session, task: Scheduled) {
        self.with_global_plugin(|ctx| session.hooks.task(task, 0, true, ctx, None));
    }

    /// 返回这件事是不是了结了。 / Whether this one is settled.
    fn gather_players(&mut self, session: &Session, gathering: &mut Gathering) -> bool {
        let task = gathering.work.receipt.schedule(Target::Exclusive, 1);
        let mut islands = BTreeSet::new();
        let mut first = None;
        let mut ready = true;
        for uuid in &gathering.work.players {
            let uuid = uuid::Uuid::from_u64_pair(uuid.high, uuid.low);
            let Some(player) = self.master.global.player_with_uuid(uuid) else {
                self.retire_plugin_task(session, task.because(RetireReason::Offline));
                return true;
            };
            match self.islands.island_of_player(player) {
                Some(id) if self.islands.is_parked(id) && self.islands.acks_handed_back(id) => {
                    first.get_or_insert(id);
                    islands.insert(id);
                }
                _ => ready = false,
            }
        }
        if let (true, Some(into)) = (ready, first) {
            let borrow = Borrow::Islands(islands, BorrowClass::Other);
            let effects = self.on_master_world(into, borrow, |_, world| {
                crate::plugin::with_world(world, |ctx| {
                    session.hooks.task(task, 0, false, ctx, None);
                })
            });
            self.apply_plugin_effects(effects);
            return true;
        }
        if gathering.left == 0 {
            self.retire_plugin_task(session, task.because(RetireReason::TimedOut));
            return true;
        }
        false
    }

    /// 关服，插件停用之前：答应过两个回调必来一个的，都给个交代。
    /// Shutting down, before plugins are disabled: settle everything promised one of two callbacks.
    pub(in crate::world) fn retire_promised_tasks(&mut self) {
        let Some(session) = self.plugins.clone() else {
            return;
        };
        // 退役回调里可能又提交新的，来一轮收一轮，不会没完没了。
        // Retired callbacks may submit more; a few rounds settle those without going on forever.
        for _ in 0..4 {
            let answered = self.retire_plugin_errands();
            self.take_plugin_requests();
            let ground = &mut self.plugin_tickets.ground;
            let waits = std::mem::take(&mut ground.waits);
            let gatherings = std::mem::take(&mut ground.gatherings);
            let mut tasks: Vec<Scheduled> = waits
                .into_iter()
                .filter(|waiting| !waiting.done)
                .map(|waiting| waiting.wait.receipt)
                .chain(gatherings.into_iter().map(|g| g.work.receipt))
                .map(|receipt| receipt.schedule(Target::Global, 1))
                .collect();
            let timers = &mut self.master.global.plugin_timers;
            let due = std::mem::take(&mut timers.due).into_iter().map(|d| d.1);
            let queue = std::mem::take(&mut timers.queue).into_values();
            tasks.extend(due.chain(queue).filter(Scheduled::promised));
            self.collect_convoys();
            let convoys = std::mem::take(&mut self.master.dim_transits.convoys);
            tasks.extend(convoys.into_iter().map(|convoy| convoy.receipt));
            tasks.extend(self.stop_plugin_chunks(&session));
            tasks.extend(self.stop_player_files(&session));
            for island in self.islands.parked_mut() {
                if let Some(local) = &mut island.region.plugins {
                    let due = local.due.drain(..).map(|(task, _)| task);
                    tasks.extend(due.filter(Scheduled::promised));
                }
            }
            if tasks.is_empty() && !answered {
                return;
            }
            for task in tasks {
                // 已经定了办不成的，原因照旧。 / What had already failed keeps its reason.
                let task = if matches!(task.target, Target::Retired(_)) {
                    task
                } else {
                    task.because(RetireReason::Stopping)
                };
                self.retire_plugin_task(&session, task);
            }
        }
    }
}
