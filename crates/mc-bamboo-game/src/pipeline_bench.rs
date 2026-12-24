//! 只编进基准的独占阶段计时与计算池空队列积分。
//!
//! Benchmark-only exclusive phase timing and pool empty-queue integration.

use std::{
    cell::Cell,
    sync::OnceLock,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(crate) enum Phase {
    Dispatch,
    Assemble,
    InstallLight,
    Spawn,
    Deliver,
    DeliverStorage,
}

const PHASES: usize = Phase::DeliverStorage as usize + 1;

#[derive(Clone, Copy, Default)]
pub struct WorldTimes([Duration; PHASES]);

impl WorldTimes {
    pub fn fields(self) -> [(&'static str, Duration); PHASES] {
        [
            ("dispatch", self.0[Phase::Dispatch as usize]),
            ("assemble_rest", self.0[Phase::Assemble as usize]),
            ("install_light", self.0[Phase::InstallLight as usize]),
            ("spawn", self.0[Phase::Spawn as usize]),
            ("deliver_rest", self.0[Phase::Deliver as usize]),
            ("deliver_storage", self.0[Phase::DeliverStorage as usize]),
        ]
    }
}

#[derive(Clone, Copy, Default)]
struct Measurement {
    totals: WorldTimes,
    active: Option<(Phase, Instant)>,
}

impl Measurement {
    fn switch(&mut self, phase: Option<Phase>, now: Instant) -> Option<Phase> {
        let previous = std::mem::replace(&mut self.active, phase.map(|p| (p, now)));
        previous.map(|(p, started)| {
            self.totals.0[p as usize] += now - started;
            p
        })
    }
}

thread_local! {
    static MEASUREMENT: Cell<Option<Measurement>> = const { Cell::new(None) };
}

pub fn start() {
    MEASUREMENT.set(Some(Measurement::default()));
}

pub fn stop() -> WorldTimes {
    let measure = MEASUREMENT.take().expect("measurement not started");
    assert!(measure.active.is_none());
    measure.totals
}

pub(crate) struct Scope {
    previous: Option<Phase>,
    enabled: bool,
}

pub(crate) fn enter(phase: Phase) -> Scope {
    let mut scope = Scope {
        previous: None,
        enabled: false,
    };
    // 用 get/set 而不是 Cell::update：后者 1.99 才稳定，超过项目 MSRV 1.96。
    // Use get/set instead of Cell::update, stabilized in 1.99, past the 1.96 MSRV.
    MEASUREMENT.with(|cell| {
        if let Some(mut m) = cell.get() {
            scope.previous = m.switch(Some(phase), Instant::now());
            scope.enabled = true;
            cell.set(Some(m));
        }
    });
    scope
}

impl Drop for Scope {
    fn drop(&mut self) {
        if self.enabled {
            MEASUREMENT.with(|cell| {
                if let Some(mut m) = cell.get() {
                    m.switch(self.previous, Instant::now());
                    cell.set(Some(m));
                }
            });
        }
    }
}

/// 压力对照用：环境变量 `BAMBOO_BENCH_JITTER_US` 设成 N 时，每个池任务在开跑前
/// （`phase` 0）和寄回执前（`phase` 1）各睡一段 0..N 微秒的伪随机时间，打乱任务开跑和
/// 回执到达的先后。时长由 `BAMBOO_BENCH_JITTER_SEED`、任务编号和 `phase` 决定。
/// 没设或设成 0 时什么都不做。
///
/// For stress comparisons: with `BAMBOO_BENCH_JITTER_US` set to N, every pool job
/// sleeps a pseudo-random 0..N microseconds before it runs (`phase` 0) and before
/// its reply is sent (`phase` 1), shuffling start and reply order. The length
/// comes from `BAMBOO_BENCH_JITTER_SEED`, the task id and `phase`. Unset or 0
/// does nothing.
pub(crate) fn jitter(id: u64, phase: u64) {
    static SETTING: OnceLock<(u64, u64)> = OnceLock::new();
    let &(max_us, seed) = SETTING.get_or_init(|| {
        let read = |name: &str| {
            std::env::var(name)
                .ok()
                .and_then(|value| value.trim().parse::<u64>().ok())
                .unwrap_or(0)
        };
        (
            read("BAMBOO_BENCH_JITTER_US"),
            read("BAMBOO_BENCH_JITTER_SEED"),
        )
    });
    if max_us > 0 {
        std::thread::sleep(Duration::from_micros(jitter_micros(
            seed, id, phase, max_us,
        )));
    }
}

/// splitmix64 的收尾混合，把 `(seed, id, phase)` 摊成 0..`max_us`。
/// The splitmix64 finalizer spreading `(seed, id, phase)` over 0..`max_us`.
fn jitter_micros(seed: u64, id: u64, phase: u64, max_us: u64) -> u64 {
    let mut x = seed ^ id.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (phase << 63);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    (x ^ (x >> 31)) % max_us
}

/// 在队列锁内积分：只累计队列为空且 worker 已进入 condvar 等待的时段。
///
/// Integrate under the queue lock, counting only condition-variable waiters
/// while the queue is empty.
pub(crate) struct QueueMeter {
    empty: bool,
    waiters: u32,
    last: Instant,
    total: Duration,
    /// worker 已寄出的回执数，和宿主已收走的回执数。
    /// Replies sent by workers and replies the host has collected.
    sent: u64,
    collected: u64,
    /// 有回执已寄出、宿主还没收走时的空队列等活（等世界线程），worker×时间。
    /// Empty-queue wait while a sent reply has not been collected (waiting on
    /// the world thread), in worker-time.
    unprocessed: Duration,
}

impl Default for QueueMeter {
    fn default() -> Self {
        Self {
            empty: true,
            waiters: 0,
            last: Instant::now(),
            total: Duration::ZERO,
            sent: 0,
            collected: 0,
            unprocessed: Duration::ZERO,
        }
    }
}

impl QueueMeter {
    fn at(&self, now: Instant) -> Duration {
        self.total
            + if self.empty {
                (now - self.last) * self.waiters
            } else {
                Duration::ZERO
            }
    }

    fn unprocessed_at(&self, now: Instant) -> Duration {
        self.unprocessed
            + if self.empty && self.sent > self.collected {
                (now - self.last) * self.waiters
            } else {
                Duration::ZERO
            }
    }

    fn advance(&mut self, now: Instant) {
        self.unprocessed = self.unprocessed_at(now);
        self.total = self.at(now);
        self.last = now;
    }

    /// worker 寄出一份回执之前调用。
    /// Called by a worker right before it sends a reply.
    pub(crate) fn reply_sent(&mut self) {
        self.advance(Instant::now());
        self.sent += 1;
    }

    /// 宿主收走了回执：`received` 是池子累计收到的回执数。
    /// The host collected replies: `received` is the pool's running total.
    pub(crate) fn replies_collected(&mut self, received: u64) {
        self.advance(Instant::now());
        self.collected = received;
    }

    pub(crate) fn unprocessed_wait(&self) -> Duration {
        self.unprocessed_at(Instant::now())
    }

    pub(crate) fn set_empty(&mut self, empty: bool) {
        if self.empty != empty {
            self.advance(Instant::now());
            self.empty = empty;
        }
    }

    pub(crate) fn begin_wait(&mut self) {
        self.advance(Instant::now());
        self.waiters += 1;
    }

    pub(crate) fn end_wait(&mut self) {
        self.advance(Instant::now());
        self.waiters -= 1;
    }

    pub(crate) fn empty_wait(&self) -> Duration {
        self.at(Instant::now())
    }
}

/// 在同一线程跑三个计算任务。邻居留空，缺的快照由正常的缓存路径补齐。
/// Run three worker jobs on one thread, letting the normal cache fill missing neighbors.
pub fn generate_column(
    config: &crate::world_options::WorldGenConfig,
    x: i32,
    z: i32,
) -> Result<(), String> {
    use crate::worldgen_features::{generate_features_stage, generate_terrain_stage};
    use std::hint::black_box;

    let terrain = generate_terrain_stage(config, x, z)?;
    let center = terrain.terrain;
    black_box(terrain.column);
    let time = Default::default();
    black_box(generate_features_stage(
        config,
        x,
        z,
        center.clone(),
        &[],
        time,
    )?);
    black_box(crate::worldgen_light::generate_light_stage(
        config,
        x,
        z,
        center,
        &[],
    )?);
    Ok(())
}

/// 单线程回放飞行任务。已生成的地形作为只读邻柱快照，样本外的缺口由生成器补齐。
/// Replay flight jobs on one thread, using completed terrain as snapshots and filling gaps on demand.
#[derive(Default)]
pub struct FlightReplay {
    snapshots: std::collections::HashMap<
        mc_bamboo_core::ChunkPos,
        std::sync::Arc<crate::worldgen::GeneratedChunk>,
    >,
}

impl FlightReplay {
    /// 按记录的次序执行一个任务，最后一个光照使用者结束时照常通知缓存。
    /// Run one recorded job and report completion to the caches after lighting.
    pub fn run(
        &mut self,
        config: &crate::world_options::WorldGenConfig,
        pos: mc_bamboo_core::ChunkPos,
        stage: mc_bamboo_world::ticket::ChunkStatus,
    ) -> Result<(), String> {
        use crate::worldgen_features::{generate_features_stage, generate_terrain_stage};
        use mc_bamboo_core::ChunkPos;
        use mc_bamboo_world::ticket::ChunkStatus;
        use std::hint::black_box;

        let (x, z) = (pos.x, pos.z);
        if stage == ChunkStatus::Terrain {
            let terrain = generate_terrain_stage(config, x, z)?;
            self.snapshots
                .insert(pos, terrain.terrain.ok_or("missing flight terrain")?);
            black_box(terrain.column);
            return Ok(());
        }
        let center = self
            .snapshots
            .get(&pos)
            .ok_or("flight terrain out of order")?;
        match stage {
            ChunkStatus::Features => {
                black_box(generate_features_stage(
                    config,
                    x,
                    z,
                    Some(center.clone()),
                    &[],
                    Default::default(),
                )?);
            }
            ChunkStatus::Light => {
                let neighbors: [_; 8] = std::array::from_fn(|index| {
                    let slot = index as i32 + i32::from(index >= 4);
                    let target = ChunkPos::new(x + slot % 3 - 1, z + slot / 3 - 1);
                    (target, self.snapshots.get(&target).cloned())
                });
                black_box(crate::worldgen_light::generate_light_stage(
                    config,
                    x,
                    z,
                    Some(center.clone()),
                    &neighbors,
                )?);
                crate::worldgen_cache::chunk_finished(config, pos);
            }
            _ => return Err("unexpected flight stage".into()),
        }
        Ok(())
    }
}

/// 内存基准使用正式生成与完工组装路径，保留方块、光照和结构。
/// Build an assembled column including blocks, light and structures for the memory benchmark.
pub fn assembled_column(
    config: &crate::world_options::WorldGenConfig,
    pos: mc_bamboo_core::ChunkPos,
) -> Result<Box<crate::region::RegionColumn>, String> {
    use crate::{
        chunk_assemble::{AssembleInputs, assemble},
        worldgen_features::{generate_features_stage, generate_terrain_stage},
        worldgen_light::generate_light_stage,
    };

    let (x, z) = (pos.x, pos.z);
    let center = generate_terrain_stage(config, x, z)?.terrain;
    let mut features =
        generate_features_stage(config, x, z, center.clone(), &[], Default::default())?;
    let light = generate_light_stage(config, x, z, center.clone(), &[])?;
    let (target, groups) = features.deltas.pop().ok_or("缺少地物写入")?;
    assert_eq!(target, pos);
    assert!(features.deltas.is_empty());
    let inputs = AssembleInputs {
        pos,
        carvers: center,
        feature_deltas: Some(groups),
        disk_saved_after_features: false,
        runs_spawn: false,
        disk_upper_bytes: None,
        saved_entities: None,
        generated_light: Some(light),
        generated_structures: features.structures,
        world_gen_config: config.clone(),
        spawn_mobs: false,
        spawn_monsters: false,
        generation_time: Default::default(),
    };
    Ok(assemble(features.column, inputs))
}

/// 只接收生成结果，不接受玩家或推进世界刻。
/// Receive generated columns without players or world ticks.
pub struct LoadedColumns(crate::region::Region);

impl Default for LoadedColumns {
    fn default() -> Self {
        Self(crate::region::Region::with_keys(
            8,
            500,
            false,
            false,
            crate::secure_chat::empty_keys(),
        ))
    }
}

impl LoadedColumns {
    /// 固定顺序交付，上一柱的光照必须先完成。
    /// Deliver in order after finishing the preceding light work.
    pub fn deliver(
        &mut self,
        config: &crate::world_options::WorldGenConfig,
        pos: mc_bamboo_core::ChunkPos,
        column: Box<crate::region::RegionColumn>,
    ) {
        assert!(!self.0.chunks.is_loaded(pos));
        crate::worldgen_cache::chunk_finished(config, pos);
        assert!(self.0.deliver_column(pos, column).is_ok());
        self.0.chunks.finish_light_updates();
    }

    /// 分开测交付后空队列、当刻预算和下次交付前的收尾。
    /// Measure empty drains, one tick of work and the backlog before the next delivery.
    pub fn measure_delivery_light(&mut self) -> Result<(), String> {
        use crate::world_options::{LevelType, WorldGenConfig};
        use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer, scope_profile::scope};
        use mc_bamboo_data::blocks;

        let config = WorldGenConfig {
            seed: 20261116,
            level_type: LevelType::Normal,
            generate_structures: true,
            ..Default::default()
        };
        let region = &mut self.0;
        for batch in 0..4 {
            for i in batch * 16..(batch + 1) * 16 {
                let pos = ChunkPos::new(i % 8, i / 8);
                let column = assembled_column(&config, pos)?;
                crate::worldgen_cache::chunk_finished(&config, pos);
                assert!(region.deliver_column(pos, column).is_ok());
            }
            {
                let _scope = scope("runtime.delivery_baked");
                region.chunks.finish_light_updates();
            }
            // 在新交付的两行柱内跨段放置光源，确保一刻后仍有可测的收尾。
            // Span several sections in the two new rows to leave work after one tick.
            let sources = || {
                (0..128).step_by(8).flat_map(|x| {
                    (0..32).step_by(8).flat_map(move |z| {
                        (240..288)
                            .step_by(8)
                            .map(move |y| BlockPos::new(x, y, batch * 32 + z))
                    })
                })
            };
            for pos in sources() {
                assert!(region.chunks.set_block(pos, blocks::GLOWSTONE));
            }
            {
                let _scope = scope("runtime.delivery_tick");
                crate::light_updates::run_light_updates(region);
            }
            assert!(!region.chunks.ready_to_move_columns());
            {
                let _scope = scope("runtime.delivery_finish");
                region.chunks.finish_light_updates();
            }
            assert!(region.chunks.ready_to_move_columns());
            for pos in sources() {
                assert_eq!(region.chunks.light_value(LightLayer::Block, pos), 15);
                let next = BlockPos::new(pos.x + 1, pos.y, pos.z);
                assert_eq!(region.chunks.light_value(LightLayer::Block, next), 14);
            }
        }
        assert_eq!(self.count(), 64);
        Ok(())
    }

    /// 交付后仍在内存的柱数。
    /// Number of delivered columns still loaded.
    pub fn count(&self) -> usize {
        self.0
            .chunks
            .loaded_count()
            .expect("内存基准使用已加载模式")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_phases_are_exclusive() {
        let t0 = Instant::now();
        let at = |n| t0 + Duration::from_millis(n);
        let mut m = Measurement::default();
        assert!(m.switch(Some(Phase::Dispatch), at(0)).is_none());
        let outer = m.switch(Some(Phase::Assemble), at(2));
        m.switch(outer, at(5));
        m.switch(None, at(7));
        assert_eq!(
            m.totals.0[Phase::Dispatch as usize],
            Duration::from_millis(4)
        );
        assert_eq!(
            m.totals.0[Phase::Assemble as usize],
            Duration::from_millis(3)
        );
    }

    #[test]
    fn waiters_do_not_count_while_jobs_are_queued() {
        let t0 = Instant::now();
        let at = |n| t0 + Duration::from_millis(n);
        let mut queue = QueueMeter {
            empty: true,
            waiters: 2,
            last: t0,
            ..QueueMeter::default()
        };
        queue.advance(at(3));
        queue.empty = false;
        queue.advance(at(8));
        queue.empty = true;
        queue.waiters = 1;
        assert_eq!(queue.at(at(10)), Duration::from_millis(8));
    }

    #[test]
    fn jitter_stays_below_the_limit_and_varies_by_task_seed_and_phase() {
        let lengths: Vec<u64> = (0..64).map(|id| jitter_micros(7, id, 0, 5000)).collect();
        assert!(lengths.iter().all(|&micros| micros < 5000));
        let distinct: std::collections::BTreeSet<u64> = lengths.iter().copied().collect();
        assert!(
            distinct.len() > 48,
            "only {} distinct lengths",
            distinct.len()
        );
        assert_ne!(jitter_micros(7, 3, 0, 5000), jitter_micros(7, 3, 1, 5000));
        assert_ne!(jitter_micros(7, 3, 0, 5000), jitter_micros(8, 3, 0, 5000));
    }

    #[test]
    fn unprocessed_wait_counts_only_while_a_reply_is_uncollected() {
        let t0 = Instant::now();
        let at = |n| t0 + Duration::from_millis(n);
        let mut queue = QueueMeter {
            empty: true,
            waiters: 3,
            last: t0,
            ..QueueMeter::default()
        };
        queue.advance(at(4));
        queue.sent = 1;
        queue.advance(at(6));
        queue.collected = 1;
        assert_eq!(queue.unprocessed_at(at(20)), Duration::from_millis(6));
        assert_eq!(queue.at(at(20)), Duration::from_millis(60));
    }
}
