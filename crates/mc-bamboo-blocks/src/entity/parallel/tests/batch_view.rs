//! 并行驱动给每批任务开一份自己的读视图（[`BlockView::with_batch_view`]）。
//!
//! 任务里读方块全走这一批的视图，不碰几条线程共享的那一份；视图只在建它的那条线程上
//! 被读，一批一份；有没有批视图，算出来的结果逐位相同。
//!
//! The parallel driver opens one block view per batch of jobs: jobs read
//! blocks through their batch's view and never through the shared one, a view
//! is only read on the thread that built it, one per batch, and results are
//! bit-identical with or without batch views.

use std::{
    cell::Cell,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    thread::ThreadId,
};

use super::*;
use crate::entity::{ctx::BlockView, parallel::with_batch_blocks, view::BlockSource};

/// 和 [`FlatSource`] 同一块平地。共享的这一份数自己被读了几次方块；每批的那一份
/// （[`BatchSource`]）数开了几份、一共读了几次。
///
/// The same flat ground as [`FlatSource`]. The shared source counts its own
/// block reads; batch sources count how many were opened and their reads.
struct CountingSource {
    floor_y: i32,
    shared_reads: AtomicUsize,
    batches: AtomicUsize,
    batch_reads: AtomicUsize,
    /// 同一时刻最多有几份批视图活着：不超过线程数，说明一批用完就放掉了。
    /// The most batch views alive at once: at most the thread count, so a
    /// batch's view is dropped when the batch ends.
    live: AtomicUsize,
    most_live: AtomicUsize,
}

impl CountingSource {
    fn new(floor_y: i32) -> Self {
        Self {
            floor_y,
            shared_reads: AtomicUsize::new(0),
            batches: AtomicUsize::new(0),
            batch_reads: AtomicUsize::new(0),
            live: AtomicUsize::new(0),
            most_live: AtomicUsize::new(0),
        }
    }

    fn state_at(&self, pos: mc_bamboo_core::BlockPos) -> BlockState {
        if pos.y == self.floor_y {
            BlockState(mc_bamboo_data::blocks::STONE)
        } else {
            BlockState::AIR
        }
    }
}

impl BlockSource for CountingSource {
    fn block_state(&self, pos: mc_bamboo_core::BlockPos) -> BlockState {
        self.shared_reads.fetch_add(1, Relaxed);
        self.state_at(pos)
    }

    fn facts(&self) -> ViewFacts {
        ViewFacts::default()
    }

    fn with_batch_source(&self, run: &mut dyn FnMut(&dyn BlockView)) {
        self.batches.fetch_add(1, Relaxed);
        let live = self.live.fetch_add(1, Relaxed) + 1;
        self.most_live.fetch_max(live, Relaxed);
        let batch = SourceView::new(BatchSource {
            parent: self,
            owner: std::thread::current().id(),
            reads: Cell::new(0),
        });
        run(&batch);
        self.batch_reads.fetch_add(batch.0.reads.get(), Relaxed);
        self.live.fetch_sub(1, Relaxed);
    }
}

/// 一批任务自己的视图。带 `Cell`，不是 `Sync`；每次读都核对读它的线程就是建它的那条。
///
/// One batch's own view. It holds a `Cell` and is not `Sync`; every read
/// checks that the reading thread is the one that built it.
struct BatchSource<'a> {
    parent: &'a CountingSource,
    owner: ThreadId,
    reads: Cell<usize>,
}

impl BlockSource for BatchSource<'_> {
    fn block_state(&self, pos: mc_bamboo_core::BlockPos) -> BlockState {
        assert_eq!(
            std::thread::current().id(),
            self.owner,
            "批视图只能在建它的线程上读"
        );
        self.reads.set(self.reads.get() + 1);
        self.parent.state_at(pos)
    }

    fn facts(&self) -> ViewFacts {
        ViewFacts::default()
    }
}

/// 两段式跑几刻，返回每刻算阶段的结果摘要和最后的世界状态。
///
/// Run a few ticks in two phases; returns the final world state.
fn run_with(
    blocks: &(dyn BlockView + Sync),
    level: &mut TestLevel,
    executor: &dyn Executor,
    ticks_to_run: usize,
) -> Vec<Entity> {
    let mut ticks = BlockTicks::new();
    for _ in 0..ticks_to_run {
        {
            let mut world = World::new(level, &mut ticks);
            world.begin_entity_tick();
        }
        let computed = compute(blocks, level.entities_mut_for_test(), executor);
        let mut world = World::new(level, &mut ticks);
        commit(computed, &mut world);
    }
    World::new(level, &mut ticks).live_entities()
}

/// 一片不会合并的掉落物（每个一种物品），各自下落、落地、和地面碰撞。
///
/// Ground items that never merge (one item kind each), each falling, landing
/// and colliding with the floor.
fn spawn_distinct_items(level: &mut TestLevel, count: i32) {
    let mut ticks = BlockTicks::new();
    let mut world = World::new(level, &mut ticks);
    for index in 0..count {
        let x = 0.5 + f64::from(index % 16) * 2.0;
        let z = 0.5 + f64::from(index / 16) * 2.0;
        world.spawn_entity(Entity::ground_item(
            Vec3::new(x, 66.0 + f64::from(index % 3) * 0.25, z),
            ItemStack::new(index + 1, 1),
        ));
    }
}

#[test]
fn jobs_read_blocks_through_their_own_batch_view() {
    const ITEMS: i32 = 200;
    const TICKS: usize = 30;
    let baseline = {
        let mut level = TestLevel::new();
        spawn_distinct_items(&mut level, ITEMS);
        run_with(&flat_blocks(), &mut level, &InlineExecutor, TICKS)
    };
    assert_eq!(baseline.len(), ITEMS as usize);
    assert!(
        baseline.iter().all(|entity| entity.position.y == 65.0),
        "掉落物都落在地面上，算阶段真的读过方块"
    );
    for threads in [1, 4] {
        let source = SourceView::new(CountingSource::new(64));
        let mut level = TestLevel::new();
        spawn_distinct_items(&mut level, ITEMS);
        let executor = WorkerPool::new("batch-view", threads).expect("起实体线程池");
        let result = run_with(&source, &mut level, &executor, TICKS);
        assert_eq!(
            format!("{result:?}"),
            format!("{baseline:?}"),
            "threads={threads}"
        );
        let counts = &source.0;
        // 200 个实体按 32 个一批切成 7 批（和线程数无关），每批开一份视图。
        // 200 entities are cut into seven batches of 32 whatever the thread
        // count, with one view opened per batch.
        let jobs = 7;
        assert_eq!(
            counts.batches.load(Relaxed),
            jobs * TICKS,
            "threads={threads}"
        );
        assert!(
            counts.batch_reads.load(Relaxed) > ITEMS as usize * TICKS,
            "threads={threads}: {}",
            counts.batch_reads.load(Relaxed)
        );
        assert_eq!(
            counts.shared_reads.load(Relaxed),
            0,
            "任务里读方块不该走共享视图，threads={threads}"
        );
        assert_eq!(counts.live.load(Relaxed), 0);
        assert!(
            (1..=threads).contains(&counts.most_live.load(Relaxed)),
            "threads={threads}: {}",
            counts.most_live.load(Relaxed)
        );
    }
}

/// 不给批视图的来源（缺省）照常跑、读的是共享视图；回调被多调一次也只跑一遍任务。
///
/// A source without batch views (the default) still runs, on the shared
/// view; a callback invoked twice still runs the batch once.
#[test]
fn a_batch_runs_exactly_once_whatever_the_source_does() {
    struct Twice;
    impl BlockSource for Twice {
        fn block_state(&self, _pos: mc_bamboo_core::BlockPos) -> BlockState {
            BlockState::AIR
        }
        fn facts(&self) -> ViewFacts {
            ViewFacts::default()
        }
        fn with_batch_source(&self, run: &mut dyn FnMut(&dyn BlockView)) {
            let batch = flat_blocks();
            run(&batch);
            run(&batch);
        }
    }

    let plain = flat_blocks();
    let mut runs = 0;
    let mut seen = None;
    with_batch_blocks(&plain, |blocks| {
        runs += 1;
        seen = Some(std::ptr::from_ref(blocks).cast::<()>());
    });
    assert_eq!(runs, 1);
    assert_eq!(
        seen,
        Some(std::ptr::from_ref(&plain).cast::<()>()),
        "缺省用共享视图"
    );

    let twice = SourceView::new(Twice);
    let mut runs = 0;
    with_batch_blocks(&twice, |_| runs += 1);
    assert_eq!(runs, 1);
}
