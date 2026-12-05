//! 主控的多维度部分（多维度设计稿 2.2、2.3、3.3）：懒建下界 / 末地的宿主、按维度挂票、
//! 每个维度的 `emptyTime`。
//!
//! 三个维度一直存在（第 14 节，没有开关）。下界和末地的宿主在第一次有票时才建，之前它们
//! 每刻一点钱都不花：没有宿主就没有 Director 步进、IO 线程、Director 线程，也没有岛可派。
//! 建了以后宿主常驻（IO 线程和 Director 线程没活时在睡），岛空了就拆掉，不派空岛。
//!
//! The master's multi-dimension part (dimension design 2.2, 2.3, 3.3):
//! lazily built nether / end hosts, tickets per dimension and each
//! dimension's `emptyTime`. All three dimensions always exist (section 14, no
//! switch). The nether's and end's hosts are built on their first ticket and
//! cost nothing per tick before that: no host means no Director step, no IO
//! thread, no Director thread and no island to dispatch. Once built a host
//! stays (its IO and Director threads sleep when idle); islands are dropped
//! once empty, so no empty island is ever dispatched.

use mc_bamboo_core::{ChunkPos, DimId};
use mc_bamboo_storage::chunk_io::ChunkIo;
use mc_bamboo_world::director::{DirectorConfig, PipelineKind, TicketOp};
use tracing::error;

use super::World;
use crate::director_host::DirectorHost;

/// `ServerLevel.tick` 里 `emptyTime` 到这个数就不再跑龙战、实体和方块实体。
///
/// `ServerLevel.tick` stops the dragon fight, entities and block entities once
/// `emptyTime` reaches this.
pub(crate) const EMPTY_TIME_LIMIT: u32 = 300;

/// 测试专用：故意弄坏多维度主控的一处，确认对应的测试抓得到（`world/dimension_tests.rs`）。
///
/// Test only: break one part of the multi-dimension master on purpose so the
/// matching test is seen to catch it (`world/dimension_tests.rs`).
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DimBreak {
    /// 新宿主的 IO 线程开在主世界的目录上（`ChunkIo::open` 没吃维度）。
    OverworldIo,
    /// 空了的下界 / 末地的岛不拆。
    KeepEmptyIslands,
    /// 不在多岛模式时不按下界 / 末地宿主的信建岛。
    NoIslandsForOtherMail,
    /// 齐步多维度时仍一个岛一个岛跑完整刻（不拆世界段 / 玩家段）。
    UnsplitSegments,
    /// 下界、末地的生成器不生成结构（配置没按维度带上 `generate-structures`）。
    NoStructures,
}

/// 岛一刻的两段（测试里记先后用）。
///
/// The two segments of an island's tick (traced in tests).
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Segment {
    World,
    Players,
}

/// 测试专用：一个线程上记下的「哪个岛跑了哪一段」。
#[cfg(test)]
pub(crate) type SegmentTrace = Vec<(mc_bamboo_world::director::RegionId, Segment)>;

#[cfg(test)]
thread_local! {
    /// 测试专用：开着时记下这个线程上各岛跑世界段 / 玩家段的先后。
    pub(crate) static SEGMENT_TRACE: std::cell::RefCell<Option<SegmentTrace>> =
        const { std::cell::RefCell::new(None) };
    /// 测试专用：`emptyTime` 到了也照跑实体（改坏确认）。
    pub(crate) static NO_EMPTY_SKIP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 测试专用：记一段（[`SEGMENT_TRACE`] 开着时）。
#[cfg(test)]
pub(crate) fn trace_segment(id: mc_bamboo_world::director::RegionId, segment: Segment) {
    SEGMENT_TRACE.with(|trace| {
        if let Some(trace) = trace.borrow_mut().as_mut() {
            trace.push((id, segment));
        }
    });
}

/// 懒建下界 / 末地宿主时用的开服参数（和主世界宿主开服时的设置一样）。
///
/// The start-up parameters a lazily built nether / end host gets (the same
/// settings the overworld's host got at start-up).
pub(crate) struct HostSetup {
    pub(crate) view_distance: i32,
    pub(crate) world_gen: crate::world_options::WorldGenConfig,
    /// `director_mode = thread`：有计算池时给新宿主也起一条 Director 线程。
    pub(crate) director_thread: bool,
    /// 无限超平坦（测试 / 对拍）：只有主世界，不建别的宿主。
    pub(crate) infinite_flat: bool,
    /// 主世界没有计算池（超平坦）时，别的维度自己起计算池用的线程数（照噪声世界的缺省）。
    ///
    /// Thread count another dimension's host starts its own pool with when the
    /// overworld has none (superflat), following the noise-world default.
    pub(crate) compute_threads: usize,
    /// 内部钩子（不进配置文件）：下界、末地不跑真生成器，交付本维度高度的全空气区块。只测
    /// 主控骨架的测试用它，省掉调试构建里的真生成。
    ///
    /// Internal hook (not in any config file): the nether and end skip their
    /// real generators and deliver all-air chunks of their height. For tests of
    /// the master skeleton only, sparing debug builds real generation.
    pub(crate) template_other_dimensions: bool,
}

impl World {
    /// 维度 `dim` 的宿主，没有就照开服参数建一个（第一次有票时）。建不出来（无限超平坦，
    /// 或者维度目录 / IO 线程起不来）时返回 `false`，这次的票不挂。
    ///
    /// 下界和末地各自照 `LevelStem` 走真生成器（`NoiseGenerator`，`Staged` 流水线：地形、
    /// 群系、地表、雕刻、结构、地物、生成期光照和刷怪）。主世界是什么世界类型都一样
    /// （官方的世界预设给这两个维度的生成器都相同）。
    ///
    /// The host of `dim`, built from the start-up parameters if missing (on
    /// its first ticket). Returns `false` when it cannot be built (infinite
    /// flat, or the dimension's directory / IO thread fails); the ticket is
    /// then not placed. The nether and end each run their real generator from
    /// their `LevelStem` (`NoiseGenerator` on the `Staged` pipeline: terrain,
    /// biomes, surface, carvers, structures, features, generation light and
    /// spawning), whatever the overworld's level type (every vanilla world
    /// preset gives these two dimensions the same generators).
    pub(crate) fn ensure_host(&mut self, dim: DimId) -> bool {
        if self.master.host.contains(dim) {
            return true;
        }
        let setup = &self.master.host_setup;
        if setup.infinite_flat {
            return false;
        }
        let pipeline = if setup.template_other_dimensions {
            PipelineKind::Flat
        } else {
            PipelineKind::Staged
        };
        let mut host = Box::new(DirectorHost::new_in(
            dim,
            DirectorConfig {
                pipeline,
                ..DirectorConfig::default()
            },
        ));
        host.set_world_data(self.master.inbox.world_data());
        {
            let tickets = host.director_mut().tickets_mut();
            tickets.set_view_distance(setup.view_distance);
            tickets.set_simulation_distance(self.master.global.properties.simulation_distance);
        }
        #[allow(unused_mut)]
        let mut world_gen = setup.world_gen.for_dimension(dim);
        #[cfg(test)]
        if self.master.dim_break == Some(DimBreak::NoStructures) {
            world_gen.generate_structures = false;
        }
        if pipeline == PipelineKind::Staged {
            host.set_generator(std::sync::Arc::new(
                crate::chunk_generator::NoiseGenerator::new(world_gen.clone()),
            ));
        } else {
            host.set_generator(std::sync::Arc::new(crate::chunk_generator::FlatGenerator {
                dim,
                ..crate::chunk_generator::FlatGenerator::from_env()
            }));
        }
        host.set_world_gen_config(world_gen);
        // 计算池三个维度共用（设计稿 2.2）：有哪个宿主有计算池就领它的句柄；都没有（主世界
        // 是超平坦、内联）时真生成的维度自己起一个，后建的维度再共用它。
        // The compute pool is shared (design 2.2): take a handle on whichever
        // host has one; when none does (a superflat, inline overworld) a
        // dimension with a real generator starts its own, which later ones share.
        let shared = self
            .master
            .host
            .iter()
            .find_map(DirectorHost::share_compute_pool);
        match shared {
            Some(pool) => host.set_shared_compute_pool(pool),
            None if pipeline == PipelineKind::Staged => {
                host.set_compute_threads(self.master.host_setup.compute_threads);
            }
            None => {}
        }
        host.set_assemble_in_pool(self.master.host.assembles_in_pool());
        #[cfg(test)]
        let io_dim = if self.master.dim_break == Some(DimBreak::OverworldIo) {
            DimId::Overworld
        } else {
            dim
        };
        #[cfg(not(test))]
        let io_dim = dim;
        if let Some(save) = &self.master.save {
            let opened = save
                .dir()
                .create_dimension_layout(dim)
                .and_then(|()| ChunkIo::open_in(save.dir(), io_dim));
            match opened {
                Ok(io) if io_dim != dim => host.set_io_unchecked(io),
                Ok(io) => host.set_io(io),
                Err(error) => {
                    error!(%error, %dim, "could not start the chunk IO thread of a dimension; its tickets are dropped");
                    return false;
                }
            }
        }
        if self.master.host_setup.director_thread && host.has_compute_pool() {
            match crate::director_thread::DirectorRuntime::start(&mut host) {
                Ok(runtime) => self.directors[dim] = Some(runtime),
                Err(error) => {
                    // Director 线程起不来时这个维度照样按刻推进，不影响别的维度。
                    // Without its Director thread the dimension still advances per tick.
                    error!(%error, %dim, "could not start the Director thread of a dimension; it advances per tick");
                }
            }
        }
        self.master.host.insert(host);
        true
    }

    /// 一批票的操作交给维度 `dim` 的宿主（没有就先建）。主世界的就是
    /// [`Self::apply_ticket_ops`]。
    ///
    /// Hand a batch of ticket operations to `dim`'s host, building it first if
    /// needed. For the overworld this is [`Self::apply_ticket_ops`].
    pub(crate) fn apply_ticket_ops_in(
        &mut self,
        dim: DimId,
        ops: impl IntoIterator<Item = TicketOp>,
    ) {
        if dim == DimId::Overworld {
            self.apply_ticket_ops(ops);
            return;
        }
        let ops: Vec<TicketOp> = ops.into_iter().collect();
        if ops.is_empty() || !self.ensure_host(dim) {
            return;
        }
        self.note_ticket_centers(dim, &ops);
        let host = self.master.host.get_mut(dim).expect("刚建好");
        host.tickets(
            &mut super::island_access(self.master.drive, &mut self.islands),
            ops,
        );
        self.settle_islands();
    }

    /// 强制加载维度 `dim` 的一个区块（或者撤掉），权威副本和票一起改。现在命令层只认主世界
    /// （`/forceload` 带维度是命令任务的事），这个入口给测试和以后的命令用。
    ///
    /// Force-load one chunk of `dim` (or stop), changing the authoritative set
    /// and the ticket together. The command layer only knows the overworld
    /// today (dimension-aware `/forceload` belongs to the command task); this
    /// entry is for tests and future commands.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn force_chunk_in(&mut self, dim: DimId, pos: ChunkPos, forced: bool) {
        let changed = if forced {
            self.master.global.forced_in_mut(dim).insert(pos)
        } else {
            self.master.global.forced_in_mut(dim).remove(&pos)
        };
        if changed {
            self.apply_ticket_ops_in(dim, [TicketOp::Forced { pos, forced }]);
        }
    }

    /// 收走命令和读档压进来的别的维度的票操作（主世界的走 `Global::ticket_requests`）。
    ///
    /// Collect the other dimensions' ticket operations queued by commands and
    /// loading (the overworld's go through `Global::ticket_requests`).
    pub(super) fn consume_dimension_ticket_requests(&mut self) {
        if self.master.global.dim_ticket_requests.is_empty() {
            return;
        }
        let requests = std::mem::take(&mut self.master.global.dim_ticket_requests);
        for dim in [DimId::Overworld, DimId::Nether, DimId::End] {
            let ops: Vec<TicketOp> = requests
                .iter()
                .filter(|(at, _)| *at == dim)
                .map(|(_, op)| *op)
                .collect();
            if !ops.is_empty() {
                self.apply_ticket_ops_in(dim, ops);
            }
        }
    }

    /// 每个维度这一刻的 `emptyTime`（官方 `ServerLevel.tick` 在方块事件之后：有让维度保持
    /// 活动的票就清零，再加一）。没有宿主的维度一直算空。在维度前奏里、岛开跑之前算，
    /// 发布进快照；岛在实体阶段之前看它。
    ///
    /// Each dimension's `emptyTime` this tick (vanilla `ServerLevel.tick`,
    /// after block events: reset when a ticket keeps the dimension active, then
    /// count up). A dimension without a host is always empty. Computed in the
    /// dimension prelude before islands run and published in the snapshot; the
    /// island checks it before its entity phase.
    pub(super) fn tick_empty_time(&mut self) {
        for dim in DimId::iter() {
            let active = self
                .master
                .host
                .get(dim)
                .is_some_and(|host| host.director().tickets().keep_dimension_active());
            let empty = &mut self.master.global.empty_time[dim];
            if active {
                *empty = 0;
            }
            if self.master.global.tick_rate.snapshot.runs_normally {
                *empty = empty.saturating_add(1);
            }
        }
    }

    /// 拆掉空了的下界 / 末地的岛（多维度设计稿 3.3「不派空岛」）。多岛开着时
    /// `Islands::drop_empty` 也会拆它们；一个维度一个岛（`islands = false`）时只有这里拆。
    /// 拆掉以后只剩主世界的岛时，主世界回到单岛的路径，和以前逐字节相同。
    ///
    /// Drop empty nether / end islands (dimension design 3.3, "no empty
    /// island is dispatched"). With multi-island mode on `Islands::drop_empty`
    /// drops them too; with one island per dimension (`islands = false`) only
    /// this does. Once only overworld islands remain the overworld is back on
    /// the single-island path, byte for byte as before.
    pub(crate) fn drop_empty_dimension_islands(&mut self) {
        if !self.islands.spans_dimensions() {
            return;
        }
        // 龙战不能跟着空岛一起拆掉：先放回拥有 (0, 0) 的岛或者主控。
        // The dragon fight must not go with an empty island: put it back first.
        let _ = self.reconcile_dragon_fight();
        // 混合驱动下空岛排着的函数写先交给家岛（同 `Islands::drop_empty` 之前那一步）。
        // Under the hybrid drive an empty island's held function writes go to
        // home first (as before `Islands::drop_empty`).
        #[cfg(test)]
        if self.master.dim_break == Some(DimBreak::KeepEmptyIslands) {
            return;
        }
        if self.hybrid() {
            self.adopt_held_writes_of_empty_islands();
        }
        let hosts = &self.master.host;
        self.islands.drop_empty_elsewhere(|id| {
            hosts.get(crate::island::dim_of(id)).is_none_or(|host| {
                host.director().tickets().level_count() == 0 && host.posted_to(id) == 0
            })
        });
    }
}
