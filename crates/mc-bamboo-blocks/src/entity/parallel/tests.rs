//! 并行驱动的确定性和与精确模式的差异清单。

use mc_bamboo_core::{ChunkPos, Vec3};
use mc_bamboo_protocol::item::ItemStack;

mod batch_view;
mod ordered_damage;
mod shared_pickup;

use crate::{
    Aabb, BlockState, BlockTicks, BlockWeather, World,
    entity::{
        Entity,
        ctx::Command,
        parallel::{
            Computed, Executor, InlineExecutor, WorkerPool, commit, compute, shared_rows_in,
            tick_entities_parallel,
        },
        view::{FlatSource, SourceView, ViewFacts},
    },
    testing::TestLevel,
};

/// 只读的方块视图：一块平地，脚下是石头。天然 `Sync`，能给算阶段的线程共享。
fn flat_blocks() -> SourceView<FlatSource> {
    SourceView::new(FlatSource {
        floor_y: 64,
        facts: ViewFacts::default(),
    })
}

/// 和 `TestLevel::frozen_chunks` 同一份判断的只读视图，给并行算阶段用。
struct GatedSource {
    floor_y: i32,
    frozen: ChunkPos,
}

impl crate::entity::view::BlockSource for GatedSource {
    fn block_state(&self, pos: mc_bamboo_core::BlockPos) -> BlockState {
        if pos.y == self.floor_y {
            BlockState(mc_bamboo_data::blocks::STONE)
        } else {
            BlockState::AIR
        }
    }

    fn facts(&self) -> ViewFacts {
        ViewFacts::default()
    }

    fn chunk_ticks_entities(&self, chunk: ChunkPos) -> bool {
        chunk != self.frozen
    }
}

/// 跑若干刻，返回按 uid 升序的世界状态（位置、速度、类型、元数据）。
fn run_parallel(level: &mut TestLevel, executor: &dyn Executor) -> Vec<Entity> {
    let blocks = flat_blocks();
    let mut ticks = BlockTicks::new();
    for _ in 0..6 {
        let mut world = World::new(level, &mut ticks);
        tick_entities_parallel(&blocks, &mut world, executor);
    }
    let world = World::new(level, &mut ticks);
    world.live_entities()
}

/// 两段式：算阶段只借 `&EntityStore`，落地阶段重新构造 `World`。
fn run_split(level: &mut TestLevel, executor: &dyn Executor) -> Vec<Entity> {
    let blocks = flat_blocks();
    let mut ticks = BlockTicks::new();
    for _ in 0..6 {
        {
            let mut world = World::new(level, &mut ticks);
            world.begin_entity_tick();
        }
        // 算阶段拿不到 `World`，只读实体表和只读方块视图。
        let computed = compute(&blocks, level.entities_mut_for_test(), executor);
        let mut world = World::new(level, &mut ticks);
        commit(computed, &mut world);
    }
    World::new(level, &mut ticks).live_entities()
}

fn spawn_items(level: &mut TestLevel, count: i32) {
    let mut ticks = BlockTicks::new();
    let mut world = World::new(level, &mut ticks);
    for index in 0..count {
        let x = 0.5 + f64::from(index % 8) * 0.3;
        let z = 0.5 + f64::from(index / 8) * 0.3;
        world.spawn_entity(Entity::ground_item(
            Vec3::new(x, 70.0, z),
            ItemStack::new(1, 1),
        ));
    }
}

#[test]
fn the_executor_runs_every_job_and_keeps_the_partition_count() {
    for threads in [1, 2, 8] {
        let executor = WorkerPool::new("mob-stress", threads).expect("起实体线程池");
        assert_eq!(executor.parallelism(), threads);
        assert_eq!(executor.worker_count(), threads - 1, "常驻后台线程数");
        let seen = std::sync::Mutex::new(Vec::new());
        let seen_ref = &seen;
        let jobs: Vec<Box<dyn FnOnce() + Send + '_>> = (0..37)
            .map(|index| {
                Box::new(move || seen_ref.lock().unwrap().push(index))
                    as Box<dyn FnOnce() + Send + '_>
            })
            .collect();
        executor.run(jobs);
        let mut seen = seen.into_inner().unwrap();
        seen.sort_unstable();
        assert_eq!(seen, (0..37).collect::<Vec<_>>(), "threads={threads}");
    }
}

#[test]
fn one_two_and_eight_threads_produce_bit_identical_results() {
    let baseline = {
        let mut level = TestLevel::new();
        spawn_items(&mut level, 64);
        run_parallel(&mut level, &InlineExecutor)
    };
    assert!(
        !baseline.is_empty() && baseline.len() <= 64,
        "合并会减少实体数量"
    );
    assert!(
        baseline.iter().any(|entity| entity.position.y != 70.0),
        "算阶段必须真的跑过物理"
    );
    for threads in [1, 2, 8] {
        let mut level = TestLevel::new();
        spawn_items(&mut level, 64);
        let result = run_parallel(
            &mut level,
            &WorkerPool::new("mob-stress", threads).expect("起实体线程池"),
        );
        assert_eq!(
            format!("{result:?}"),
            format!("{baseline:?}"),
            "threads={threads}"
        );
    }
}

#[test]
fn splitting_state_into_more_jobs_only_allocates_the_closures() {
    // 在同一线程反向跑各份，计数覆盖所有任务，也能查出按领活顺序配错的行。
    // Run jobs in reverse on one thread to count all allocations and catch misplaced rows.
    struct Reverse(usize);
    impl Executor for Reverse {
        fn parallelism(&self) -> usize {
            self.0
        }

        fn run<'a>(&self, jobs: Vec<Box<dyn FnOnce() + Send + 'a>>) {
            for job in jobs.into_iter().rev() {
                job();
            }
        }
    }

    let blocks = SourceView::new(GatedSource {
        floor_y: 64,
        frozen: ChunkPos::new(0, 0),
    });
    let run = |width| {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        for index in 0..127 {
            let mut item = Entity::ground_item(Vec3::new(0.5, 70.0, 0.5), ItemStack::new(1, 1));
            item.tick_count = index;
            world.spawn_entity(item);
        }
        world.begin_entity_tick();
        let (computed, allocations) = crate::alloc_count::allocations(|| {
            compute(&blocks, level.entities_mut_for_test(), &Reverse(width))
        });
        assert_eq!(computed.uids().len(), 127);
        for (index, row) in computed.results.iter().enumerate() {
            let entity = row.entity.as_ref().unwrap();
            assert_eq!(entity.tick_count, index as i32);
            assert_eq!(entity.id, computed.uids()[index]);
        }
        allocations
    };
    // 预热线程局部表。127 行分成 4 份和 8 份，最后一份都短一行。
    // Warm thread-local tables. Both the four and eight jobs end one row short.
    run(1);
    let four = run(1);
    let eight = run(8);
    println!("four={four} eight={eight}");
    assert!(eight <= four + 4, "four={four}, eight={eight}");
}

/// 两段式接口：算和落地之间调用方重新构造 `World`，结果和一体式包装逐位相同。
/// 顺便钉住 `Computed` 的 uid 名单、命令条数和移除标记。
#[test]
fn compute_and_commit_match_the_one_step_wrapper() {
    let blocks = flat_blocks();
    let executor = WorkerPool::new("mob-test", 4).expect("起实体线程池");

    let split = {
        let mut level = TestLevel::new();
        spawn_items(&mut level, 64);
        run_split(&mut level, &executor)
    };
    let wrapper = {
        let mut level = TestLevel::new();
        spawn_items(&mut level, 64);
        run_parallel(&mut level, &executor)
    };
    assert!(!split.is_empty());
    assert_eq!(format!("{split:?}"), format!("{wrapper:?}"));

    // `Computed` 里带着 uid 名单和每行命令缓冲。算阶段不碰 World，落地前可以检查它。
    let mut level = TestLevel::new();
    spawn_items(&mut level, 6);
    let mut ticks = BlockTicks::new();
    {
        let mut world = World::new(&mut level, &mut ticks);
        world.begin_entity_tick();
    }
    let computed: Computed = compute(&blocks, level.entities_mut_for_test(), &executor);
    assert_eq!(computed.uids().len(), 6);
    assert_eq!(computed.command_counts().len(), 6);
    assert_eq!(computed.removed_count(), 0);
    let mut world = World::new(&mut level, &mut ticks);
    commit(computed, &mut world);
    assert_eq!(world.entity_ids().len(), 6);
}

/// 精确驱动和并行驱动在同一场景下的差别只应来自「实体看到的是阶段开始的快照」。
///
/// 两个相距很远、互不合并的物品，物理完全一致；这是差异清单的反面钉子：
/// 只要别的实体不参与判定，两种驱动逐位相同。
#[test]
fn isolated_entities_are_identical_in_precise_and_parallel_modes() {
    let blocks = flat_blocks();
    let precise = {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            for index in 0..8 {
                world.spawn_entity(Entity::ground_item(
                    Vec3::new(0.5 + f64::from(index) * 20.0, 70.0, 0.5),
                    ItemStack::new(1, 1),
                ));
            }
        }
        for _ in 0..6 {
            let mut world = World::new(&mut level, &mut ticks);
            world.tick_entities();
        }
        World::new(&mut level, &mut ticks).live_entities()
    };
    let parallel = {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            for index in 0..8 {
                world.spawn_entity(Entity::ground_item(
                    Vec3::new(0.5 + f64::from(index) * 20.0, 70.0, 0.5),
                    ItemStack::new(1, 1),
                ));
            }
        }
        for _ in 0..6 {
            let mut world = World::new(&mut level, &mut ticks);
            tick_entities_parallel(
                &blocks,
                &mut world,
                &WorkerPool::new("mob-test", 8).expect("起实体线程池"),
            );
        }
        World::new(&mut level, &mut ticks).live_entities()
    };
    assert_eq!(precise.len(), 8);
    assert_eq!(format!("{precise:?}"), format!("{parallel:?}"));
}

/// 相邻物品合并是第 13 节第 5 条的差异：两种模式看到对方的时机不同。
/// 这里只钉住「差异确实存在、且两种线程数下一致」，不锁死具体数值。
#[test]
fn merging_items_are_the_only_observable_difference_class() {
    let blocks = flat_blocks();
    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::new();
    {
        let mut world = World::new(&mut level, &mut ticks);
        for index in 0..4 {
            world.spawn_entity(Entity::ground_item(
                Vec3::new(0.5 + f64::from(index) * 0.2, 64.5, 0.5),
                ItemStack::new(1, 1),
            ));
        }
    }
    let mut world = World::new(&mut level, &mut ticks);
    tick_entities_parallel(
        &blocks,
        &mut world,
        &WorkerPool::new("mob-test", 2).expect("起实体线程池"),
    );
    let two = world.live_entities();

    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::new();
    {
        let mut world = World::new(&mut level, &mut ticks);
        for index in 0..4 {
            world.spawn_entity(Entity::ground_item(
                Vec3::new(0.5 + f64::from(index) * 0.2, 64.5, 0.5),
                ItemStack::new(1, 1),
            ));
        }
    }
    let mut world = World::new(&mut level, &mut ticks);
    tick_entities_parallel(
        &blocks,
        &mut world,
        &WorkerPool::new("mob-test", 8).expect("起实体线程池"),
    );
    let eight = world.live_entities();
    assert_eq!(format!("{two:?}"), format!("{eight:?}"));
}

/// 压测用的环境变量：逗号分隔的数列，没有时用缺省值。
fn env_list(name: &str, default: &[usize]) -> Vec<usize> {
    std::env::var(name)
        .ok()
        .map(|text| {
            text.split(',')
                .filter_map(|part| part.trim().parse().ok())
                .collect::<Vec<usize>>()
        })
        .filter(|values| !values.is_empty())
        .unwrap_or_else(|| default.to_vec())
}

/// 压力基准：几千个掉落物 + 几百个下落方块，量「算」「落地」「快照复制」和线程曲线。
///
/// 手工跑：`cargo test -p mc-bamboo-blocks --release --lib entity::parallel::tests::stress -- --ignored --nocapture`。
/// `STRESS_TICKS`（缺省 10）、`STRESS_THREADS`（缺省 `1,2,4,8`）调刻数和线程档。
#[test]
#[ignore = "压力基准，手工跑"]
fn stress_reports_compute_apply_and_clone_costs() {
    use std::time::Instant;

    let blocks = flat_blocks();
    let rounds = env_list("STRESS_TICKS", &[10])[0].max(1);
    for threads in env_list("STRESS_THREADS", &[1, 2, 4, 8]) {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            for index in 0..3000 {
                let x = 0.5 + f64::from(index % 60) * 8.0;
                let z = 0.5 + f64::from(index / 60) * 8.0;
                world.spawn_entity(Entity::ground_item(
                    Vec3::new(x, 70.0 + f64::from(index % 7), z),
                    ItemStack::new(1, 1),
                ));
            }
            for index in 0..300 {
                let x = f64::from(index % 20) * 24.0;
                let z = f64::from(index / 20) * 24.0;
                world.spawn_entity(Entity::falling_block(
                    mc_bamboo_core::BlockPos::new(x as i32, 90 + (index % 11), z as i32),
                    crate::state::BlockState(mc_bamboo_data::blocks::SAND),
                ));
            }
        }
        let executor = WorkerPool::new("mob-stress", threads).expect("起实体线程池");
        let mut totals = crate::entity::parallel::PhaseTimes::default();
        let start = Instant::now();
        for _ in 0..rounds {
            let mut world = World::new(&mut level, &mut ticks);
            let times = crate::entity::parallel::tick_entities_parallel_timed(
                &blocks, &mut world, &executor,
            );
            totals.clone += times.clone;
            totals.compute += times.compute;
            totals.publish += times.publish;
            totals.apply += times.apply;
        }
        println!(
            "threads={threads} total={:?} clone={:?} compute={:?} publish={:?} apply={:?}",
            start.elapsed(),
            totals.clone,
            totals.compute,
            totals.publish,
            totals.apply
        );
    }
}

/// 压力基准：密集掉落物合并。同一块平地每轮新放 `MERGE_COUNT`（缺省 500）个同类单件
/// 物品，按 `MERGE_SPACING`（缺省 `0.1,8` 两档交替）的间距铺成方阵，7 宽度并行驱动跑
/// `MERGE_TICKS`（缺省 80）刻，`MERGE_ROUNDS`（缺省 2）轮。报每刻墙上时间的
/// p50 / p99、四段累计和最后剩下的实体数。
///
/// Stress benchmark for dense item merging: `MERGE_COUNT` single items of one kind laid
/// out on a grid at `MERGE_SPACING` blocks, ticked by the 7-wide parallel driver.
#[test]
#[ignore = "压力基准，手工跑"]
fn item_merge_density_stress() {
    use std::time::{Duration, Instant};

    let blocks = flat_blocks();
    let count = env_list("MERGE_COUNT", &[500])[0];
    let ticks_per_round = env_list("MERGE_TICKS", &[80])[0].max(1);
    let rounds = env_list("MERGE_ROUNDS", &[2])[0].max(1);
    let threads = env_list("MERGE_THREADS", &[7])[0].max(1);
    let spacings: Vec<f64> = std::env::var("MERGE_SPACING")
        .ok()
        .map(|text| {
            text.split(',')
                .filter_map(|part| part.trim().parse().ok())
                .collect::<Vec<f64>>()
        })
        .filter(|values| !values.is_empty())
        .unwrap_or_else(|| vec![0.1, 8.0]);
    let executor = WorkerPool::new("merge-stress", threads).expect("起实体线程池");
    let side = (count as f64).sqrt().ceil() as usize;
    for round in 0..rounds {
        for &spacing in &spacings {
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::new();
            {
                let mut world = World::new(&mut level, &mut ticks);
                for index in 0..count {
                    let x = 0.5 + (index % side) as f64 * spacing;
                    let z = 0.5 + (index / side) as f64 * spacing;
                    world.spawn_entity(Entity::ground_item(
                        Vec3::new(x, 65.0, z),
                        ItemStack::new(1, 1),
                    ));
                }
            }
            let mut totals = crate::entity::parallel::PhaseTimes::default();
            let mut walls: Vec<Duration> = Vec::with_capacity(ticks_per_round);
            for _ in 0..ticks_per_round {
                let mut world = World::new(&mut level, &mut ticks);
                let start = Instant::now();
                let times = crate::entity::parallel::tick_entities_parallel_timed(
                    &blocks, &mut world, &executor,
                );
                walls.push(start.elapsed());
                totals.clone += times.clone;
                totals.compute += times.compute;
                totals.publish += times.publish;
                totals.apply += times.apply;
            }
            let alive = World::new(&mut level, &mut ticks).live_entities().len();
            walls.sort_unstable();
            let pick = |p: f64| walls[((walls.len() - 1) as f64 * p).round() as usize];
            println!(
                "round={round} spacing={spacing} threads={threads} alive={alive} \
                 tick-us p50={} p99={} compute={:?} publish={:?} apply={:?}",
                pick(0.5).as_micros(),
                pick(0.99).as_micros(),
                totals.compute,
                totals.publish,
                totals.apply
            );
        }
    }
}

#[test]
fn commands_are_applied_in_uid_order_within_one_entity() {
    // 直接验证 `apply` 的入口：两条命令按缓冲顺序落地，结果可复现。
    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    let me = Entity::falling_block(
        mc_bamboo_core::BlockPos::new(0, 70, 0),
        crate::state::BlockState(mc_bamboo_data::blocks::SAND),
    );
    let mut me = me;
    crate::entity::ctx::apply(
        Command::DropItem {
            stack: ItemStack::new(1, 1),
        },
        &mut me,
        &mut world,
    );
    // 两条同样的命令产生两个 ID 连续的新实体，顺序固定。
    crate::entity::ctx::apply(
        Command::DropItem {
            stack: ItemStack::new(1, 1),
        },
        &mut me,
        &mut world,
    );
    let ids = world.entity_ids();
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[1], ids[0] + 1);
}

/// 精确驱动和并行驱动用同一份「区块 0 冻结」的判断：跳过的是同一批实体；
/// 被跳过的实体仍在世界里，位置和年龄不动，别的实体照样查得到它。
#[test]
fn frozen_chunks_skip_the_same_entities_in_both_drivers() {
    let frozen = ChunkPos::new(0, 0);
    let gated = SourceView::new(GatedSource {
        floor_y: 64,
        frozen,
    });

    let spawn = |level: &mut TestLevel, ticks: &mut BlockTicks| {
        let mut world = World::new(level, ticks);
        // 0 号区块两个相邻物品，1 号区块一个；后者的物理会真的往下掉。
        world.spawn_entity(Entity::ground_item(
            Vec3::new(0.5, 70.0, 0.5),
            ItemStack::new(1, 1),
        ));
        world.spawn_entity(Entity::ground_item(
            Vec3::new(1.5, 70.0, 0.5),
            ItemStack::new(2, 1),
        ));
        world.spawn_entity(Entity::ground_item(
            Vec3::new(16.5, 70.0, 0.5),
            ItemStack::new(3, 1),
        ));
    };

    let precise = {
        let mut level = TestLevel::new();
        level.set_frozen(frozen, true);
        let mut ticks = BlockTicks::new();
        spawn(&mut level, &mut ticks);
        let mut world = World::new(&mut level, &mut ticks);
        world.tick_entities();
        world.live_entities()
    };
    let parallel = {
        let mut level = TestLevel::new();
        level.set_frozen(frozen, true);
        let mut ticks = BlockTicks::new();
        spawn(&mut level, &mut ticks);
        let mut world = World::new(&mut level, &mut ticks);
        tick_entities_parallel(
            &gated,
            &mut world,
            &WorkerPool::new("mob-test", 2).expect("起实体线程池"),
        );
        world.live_entities()
    };

    assert_eq!(precise.len(), 3, "跳过的实体仍留在世界里");
    assert_eq!(parallel.len(), 3);
    // 两个驱动跳过的是同一批：0 号区块的两件物品位置、tick 计数都没动。
    for (index, item) in precise.iter().take(2).enumerate() {
        assert_eq!(
            item.position,
            Vec3::new(0.5 + f64::from(index as i32), 70.0, 0.5)
        );
        assert_eq!(item.tick_count, 0, "冻结的实体年龄不前进");
        assert_eq!(parallel[index].position, item.position);
        assert_eq!(parallel[index].tick_count, item.tick_count);
        assert_eq!(parallel[index].id, item.id);
    }
    assert_ne!(precise[2].position.y, 70.0, "能 tick 的实体照常跑物理");
    assert_eq!(precise[2].position, parallel[2].position);
    assert_eq!(precise[2].tick_count, parallel[2].tick_count);
}

/// 冻结的实体仍在别的实体的视野里：一个能 tick 的物品靠过来时，
/// `entity_uids` 和范围查询都还能看到冻结的那一件。
#[test]
fn frozen_entities_stay_visible_to_other_entities() {
    let frozen = ChunkPos::new(0, 0);
    let gated = SourceView::new(GatedSource {
        floor_y: 64,
        frozen,
    });
    let mut level = TestLevel::new();
    level.set_frozen(frozen, true);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    world.spawn_entity(Entity::ground_item(
        Vec3::new(0.5, 70.0, 0.5),
        ItemStack::new(1, 1),
    ));
    world.spawn_entity(Entity::ground_item(
        Vec3::new(0.6, 70.0, 0.5),
        ItemStack::new(1, 2),
    ));
    tick_entities_parallel(
        &gated,
        &mut world,
        &WorkerPool::new("mob-test", 1).expect("起实体线程池"),
    );
    assert_eq!(world.entity_ids().len(), 2, "冻结的实体仍在实体名单里");
    assert_eq!(world.live_entities().len(), 2);
}

/// 并行算阶段跳过冻结的实体时，仍把它列进 `entity_uids` 和范围查询，
/// 让别的实体可以照常和它交互；两种驱动在这点上一致。
#[test]
fn skipped_entities_remain_in_the_compute_phase_snapshot() {
    let frozen = ChunkPos::new(0, 0);
    let gated = SourceView::new(GatedSource {
        floor_y: 64,
        frozen,
    });
    let mut level = TestLevel::new();
    level.set_frozen(frozen, true);
    let mut ticks = BlockTicks::new();
    {
        let mut world = World::new(&mut level, &mut ticks);
        world.spawn_entity(Entity::ground_item(
            Vec3::new(0.5, 70.0, 0.5),
            ItemStack::new(1, 1),
        ));
        world.spawn_entity(Entity::ground_item(
            Vec3::new(16.5, 70.0, 0.5),
            ItemStack::new(2, 1),
        ));
        world.begin_entity_tick();
    }
    let computed = compute(&gated, level.entities_mut_for_test(), &InlineExecutor);
    assert_eq!(computed.uids().len(), 2, "冻结的实体仍在这一刻的名单里");
    assert_eq!(computed.command_counts(), [0, 0], "跳过的实体不发命令");
    let mut world = World::new(&mut level, &mut ticks);
    // 范围查询看得见冻结的那一格。
    let area = Aabb::new(-1.0, 69.0, -1.0, 2.0, 72.0, 2.0);
    let mut seen = Vec::new();
    world.level().for_each_entity_in(area, &mut |public| {
        seen.push(public.uid);
    });
    assert_eq!(seen.len(), 1);
    commit(computed, &mut world);
    assert_eq!(world.entity_ids().len(), 2);
}

/// 期 0 的公共接缝：精确模式和并行只读视图对同一份难度、天色、时钟、
/// 光照读数一致。改动任何一边都要让这个用例失败。
#[test]
fn both_drives_read_the_same_global_facts() {
    use crate::entity::ctx::BlockView;
    use mc_bamboo_core::{BlockPos, LightLayer};

    let facts = ViewFacts {
        difficulty: 3,
        sky_darken: 4,
        game_time: 1234,
        sky_brightness: 12,
        block_brightness: 7,
        ..ViewFacts::default()
    };
    let view = SourceView::new(FlatSource { floor_y: 64, facts });
    assert_eq!(view.difficulty(), 3);
    assert_eq!(view.sky_darken(), 4);
    assert_eq!(view.game_time(), 1234);
    let pos = BlockPos::new(1, 70, 1);
    assert_eq!(view.brightness(LightLayer::Sky, pos), 12);
    assert_eq!(view.max_local_raw_brightness(pos, 4), 8);
    assert!(!view.can_see_sky(pos));
    assert!(!view.is_raining_at(pos));
    assert_eq!(view.level_random_float(), 0.0);
    assert!(!view.level_random_boolean());
    assert!(!view.is_bright_outside());
    assert!(view.monsters_burn());
    assert!(view.block_game_rules().spawn_monsters);
}

/// 雨天 / 夜晚 / 关掉 `MONSTERS_BURN` 的快照也要和精确 `World` 的读数一致。
/// 故意把雨强改回晴天，`isRainingAt` 必须跟着变。
#[test]
fn both_drives_read_the_same_weather_facts() {
    use crate::entity::ctx::BlockView;
    use mc_bamboo_core::BlockPos;

    let mut facts = ViewFacts {
        sky_brightness: 15,
        weather: BlockWeather {
            rain_level: 1.0,
            thunder_level: 0.0,
        },
        monsters_burn: false,
        ..ViewFacts::default()
    };
    let view = SourceView::new(FlatSource { floor_y: 64, facts });
    let open = BlockPos::new(1, 70, 1);
    assert!(view.is_raining_at(open));
    assert!(view.is_bright_outside());
    assert!(!view.monsters_burn());
    // 高度图是 65：64 这一格被地面挡着，雨落不到。
    assert!(!view.is_raining_at(BlockPos::new(1, 64, 1)));
    facts.weather = BlockWeather::CLEAR;
    let dry = SourceView::new(FlatSource { floor_y: 64, facts });
    assert!(!dry.is_raining_at(open));
}

/// 并行算阶段的只读快照里还留着当前实体那一行，但 `getEntities(this, ...)`
/// 不返回自己：范围查询要排除自己，剩下的按 uid 升序、一个不少。
#[test]
fn the_shared_snapshot_excludes_the_entity_being_ticked() {
    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::new();
    {
        let mut world = World::new(&mut level, &mut ticks);
        for index in 0..4 {
            world.spawn_entity(Entity::ground_item(
                Vec3::new(0.5 + f64::from(index) * 0.2, 70.0, 0.5),
                ItemStack::new(1, 1),
            ));
        }
    }
    let area = Aabb::new(-1.0, 60.0, -1.0, 2.0, 80.0, 2.0);
    let entities = level.entities_mut_for_test();
    let (uids, rows, states) = entities.take_states_for_tick();
    let seen = shared_rows_in(&uids, &rows, entities, area);
    assert_eq!(uids.len(), 4);
    for (index, seen) in seen.iter().enumerate() {
        assert_eq!(seen.len(), 3, "uid={}", uids[index]);
        assert!(!seen.contains(&uids[index]), "查到了自己");
        assert_eq!(
            seen,
            &uids
                .iter()
                .copied()
                .filter(|&uid| uid != uids[index])
                .collect::<Vec<_>>(),
            "剩下的按 uid 升序"
        );
    }
    // 私有状态只是借出来看了一眼，原样还回去。
    entities.restore_states(&rows, states);
}

/// 从实体的 `EntityCtx` 里看自己：`other(自己)`、`entity_uids()` 和范围查询
/// 三种入口都不返回自己，和精确驱动「当前实体已被 take 出去」的结果一致。
#[test]
fn an_entity_context_never_sees_itself() {
    use crate::entity::ctx::{EntityCtx, PreciseCtx};

    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::new();
    {
        let mut world = World::new(&mut level, &mut ticks);
        for index in 0..3 {
            world.spawn_entity(Entity::ground_item(
                Vec3::new(0.5 + f64::from(index) * 20.0, 70.0, 0.5),
                ItemStack::new(1, 1),
            ));
        }
    }
    let uids = World::new(&mut level, &mut ticks).entity_ids();
    let area = Aabb::new(-100.0, 60.0, -100.0, 100.0, 90.0, 100.0);

    // 精确驱动：把实体 take 出去之后，三种入口都只看得到另外两个。
    let precise = {
        let mut world = World::new(&mut level, &mut ticks);
        let me = uids[1];
        let taken = world.level_mut_for_test().take_entity(me);
        let result = {
            let ctx = PreciseCtx::new(&mut world, me);
            let mut seen = Vec::new();
            ctx.for_each_other_uid_in(area, &mut |uid| seen.push(uid));
            (ctx.other(me), ctx.entity_uids(), seen)
        };
        world
            .level_mut_for_test()
            .put_entity(taken.expect("实体在表里"));
        result
    };
    assert_eq!(precise.0, None);
    assert_eq!(precise.1, vec![uids[0], uids[2]]);
    assert_eq!(precise.2, vec![uids[0], uids[2]]);

    // 并行驱动：快照里还留着当前实体，也必须排除自己。
    let parallel = {
        let entities = level.entities_mut_for_test();
        let (all, rows, states) = entities.take_states_for_tick();
        let seen = shared_rows_in(&all, &rows, entities, area);
        entities.restore_states(&rows, states);
        seen
    };
    for (index, seen) in parallel.iter().enumerate() {
        assert_eq!(seen, &all_but(&uids, index), "并行查询 uid={}", uids[index]);
    }
}

fn all_but(uids: &[i32], index: usize) -> Vec<i32> {
    uids.iter()
        .enumerate()
        .filter(|(i, _)| *i != index)
        .map(|(_, &uid)| uid)
        .collect()
}

/// 常驻池跨刻复用同一批线程：每刻派一批活，线程 ID 不变，结果和逐刻起线程的
/// 旧执行器、以及精确串行逐位一致。
#[test]
fn worker_pool_reuses_its_threads_and_keeps_results_stable() {
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    let pool = WorkerPool::new("mob-pool-reuse", 4).expect("起实体线程池");
    let threads = Mutex::new(std::collections::BTreeSet::new());
    let alive = std::sync::Arc::new(AtomicUsize::new(0));
    for _ in 0..12 {
        let counter = std::sync::Arc::clone(&alive);
        let threads_ref = &threads;
        let jobs: Vec<Box<dyn FnOnce() + Send + '_>> = (0..7)
            .map(|_| {
                let counter = std::sync::Arc::clone(&counter);
                Box::new(move || {
                    counter.fetch_add(1, Ordering::Relaxed);
                    threads_ref
                        .lock()
                        .unwrap()
                        .insert(format!("{:?}", std::thread::current().id()));
                }) as Box<dyn FnOnce() + Send + '_>
            })
            .collect();
        pool.run(jobs);
    }
    assert_eq!(alive.load(Ordering::Relaxed), 12 * 7, "每份活恰好跑一次");
    let names = threads.lock().unwrap().clone();
    assert!(
        (1..=4).contains(&names.len()),
        "至多 3 条常驻线程加当前线程，实际 {} 条",
        names.len()
    );
    // 线程身份跨刻稳定：再多派几批，集合不能变大。
    for _ in 0..8 {
        let threads_ref = &threads;
        let jobs: Vec<Box<dyn FnOnce() + Send + '_>> = (0..7)
            .map(|_| {
                Box::new(move || {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    threads_ref
                        .lock()
                        .unwrap()
                        .insert(format!("{:?}", std::thread::current().id()));
                }) as Box<dyn FnOnce() + Send + '_>
            })
            .collect();
        pool.run(jobs);
    }
    // 动态认领下，活很轻时派活线程可能在后台线程醒来前就把一批领完，前 12 批里不一定
    // 每条常驻线程都露面；所以不比集合相等，只看 20 批下来出现过的线程仍不超过 3 条
    // 常驻线程加当前线程——每刻新开线程的话早就超了。
    // With dynamic claiming, light jobs may all be taken by the dispatcher before the
    // background threads wake, so not every resident thread shows up in the first 12
    // batches. Instead of set equality, check that across all 20 batches at most the 3
    // resident threads plus the current one ever ran a job; spawning per tick would
    // exceed that.
    let all = threads.lock().unwrap().clone();
    assert!(
        all.is_superset(&names) && all.len() <= 4,
        "跨刻复用同一批线程，没有新线程 ID：{all:?}"
    );
    // 池子 drop 之后不再有后台线程活着（JoinHandle 被 join）。
    drop(pool);

    let baseline = {
        let mut level = TestLevel::new();
        spawn_items(&mut level, 48);
        run_parallel(&mut level, &InlineExecutor)
    };
    for threads in [1, 2, 4] {
        let mut level = TestLevel::new();
        spawn_items(&mut level, 48);
        let pool = WorkerPool::new("mob-pool-results", threads).expect("起实体线程池");
        let result = run_parallel(&mut level, &pool);
        assert_eq!(
            format!("{result:?}"),
            format!("{baseline:?}"),
            "threads={threads}"
        );
    }
}

/// `max_entity_collisions`：每只生物每刻最多发这么多次推挤，计数下一刻归零。
/// 精确驱动、并行驱动和缺省（0 = 官方行为）都要对。
#[test]
fn the_push_cap_limits_commands_and_resets_each_tick() {
    use crate::entity::mob::MobType;

    /// 12 只牛挤在原点：一个 tick 里每只都看得到另外 11 只。
    /// 返回每刻结束每只牛身上的 `(刻号, 已处理次数)`。
    fn crowded(cap: usize, parallel: bool) -> Vec<Vec<(i64, usize)>> {
        let mut level = TestLevel::new();
        level.rules.max_entity_collisions = cap;
        let mut facts = ViewFacts::default();
        facts.rules.max_entity_collisions = cap;
        let mut ticks = BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            for _ in 0..12 {
                world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(0.5, 64.5, 0.5)));
            }
        }
        let mut all = Vec::new();
        for tick in 0..3 {
            ticks.set_time(tick);
            facts.game_time = tick;
            let blocks = SourceView::new(FlatSource { floor_y: 64, facts });
            let mut world = World::new(&mut level, &mut ticks);
            if parallel {
                tick_entities_parallel(&blocks, &mut world, &InlineExecutor);
            } else {
                world.tick_entities();
            }
            drop(world);
            let counts = World::new(&mut level, &mut ticks)
                .live_entities()
                .into_iter()
                .filter_map(|entity| entity.kind.mob().map(|mob| mob.push_count))
                .collect();
            all.push(counts);
        }
        all
    }

    for parallel in [false, true] {
        // 缺省（精确模式）：每只每刻都向另外 11 只发命令，三刻都是 11。
        let off = crowded(0, parallel);
        for (index, counts) in off.iter().enumerate() {
            assert_eq!(counts.len(), 12, "parallel={parallel} tick={index}");
            assert!(
                counts
                    .iter()
                    .all(|&(tick, used)| tick == index as i64 && used == 11),
                "parallel={parallel} tick={index}: {counts:?}"
            );
        }
        // 上限 8：查询在够数时就停，每只每刻最多 8 次；三刻都重新有 8 次额度。
        let on = crowded(8, parallel);
        for (index, counts) in on.iter().enumerate() {
            assert_eq!(counts.len(), 12, "parallel={parallel} tick={index}");
            assert!(
                counts
                    .iter()
                    .all(|&(tick, used)| tick == index as i64 && used == 8),
                "parallel={parallel} tick={index}: {counts:?}"
            );
        }
    }
}

/// 上限不能改 `maxEntityCramming` 的挤压伤害：名单被截断时，伤害判定仍按
/// 完整的候选数走。把 cramming 设成 3，牛就该挨打（随机源固定）。
#[test]
fn the_push_cap_does_not_change_cramming_damage() {
    use crate::entity::mob::MobType;

    /// 返回挨了挤压伤害的牛的头数。
    fn hurt_cows(cap: usize, cramming: i32) -> usize {
        let mut level = TestLevel::new();
        level.rules.max_entity_collisions = cap;
        level.rules.max_entity_cramming = cramming;
        let mut ticks = BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            for _ in 0..12 {
                world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(0.5, 64.5, 0.5)));
            }
        }
        let mut world = World::new(&mut level, &mut ticks);
        world.tick_entities();
        drop(world);
        World::new(&mut level, &mut ticks)
            .live_entities()
            .into_iter()
            .filter(|entity| entity.kind.mob().is_some_and(|mob| mob.health < 10.0))
            .count()
    }

    let off_hurt = hurt_cows(0, 3);
    let on_hurt = hurt_cows(8, 3);
    assert!(off_hurt > 0, "没上限时挤压伤害生效");
    assert!(on_hurt > 0, "有上限时挤压伤害照样生效");
    assert_eq!(off_hurt, on_hurt, "上限不该改伤害判定的结果");
}

#[test]
fn only_unclaimed_jobs_need_another_worker() {
    use std::sync::atomic::Ordering;

    let jobs = (0..3)
        .map(|_| Box::new(|| {}) as Box<dyn FnOnce() + Send>)
        .collect();
    let batch = super::SharedBatch::new(jobs);
    // 已领未完成的任务不能再分。领空时游标还可能越过末尾。
    // In-flight jobs cannot be shared again. The cursor can overshoot the end.
    for claimed in 0..=4 {
        batch.next.store(claimed, Ordering::Relaxed);
        assert_eq!(batch.has_parallel_work(), claimed < 2);
    }
}

/// 短批派活的固定工作量。检查派活线程和后台线程合起来恰好处理每一份。
/// Fixed work for short batches. Check every job ran exactly once across all threads.
#[test]
#[ignore = "压力基准，手工跑"]
fn short_batch_dispatch_cost() {
    let pool = WorkerPool::new("short-batch", 8).expect("起实体线程池");
    let mut counts = [0_u32; 14];
    let started = std::time::Instant::now();
    for round in 0..20000 {
        let len = if round % 2 == 0 { 8 } else { 14 };
        let jobs = counts[..len]
            .iter_mut()
            .map(|count| Box::new(move || *count += 1) as Box<dyn FnOnce() + Send + '_>)
            .collect();
        pool.run(jobs);
    }
    println!("batches=20000 jobs=220000 elapsed={:?}", started.elapsed());
    assert_eq!(&counts[..8], &[20000; 8]);
    assert_eq!(&counts[8..], &[10000; 6]);
}

/// 一条后台线程拿到了这一批却迟迟排不上（CPU 被占满）：别的线程把全部任务领走做完，
/// 派活线程不等它就返回；它后来醒了看到没有可领的，下一批照常参加。改前每条后台线程
/// 预分一份首块、派活线程要等每条线程跑完，这里会一直等到那条线程排上。
///
/// A background thread got the batch but cannot get scheduled (saturated CPUs): the
/// other threads claim and finish every job and the dispatcher returns without it; when
/// it wakes it finds nothing to claim and takes part in the next batch as usual. Before,
/// each background thread was seeded a first job and the dispatcher waited for every
/// thread, so this waited until that thread got scheduled.
#[test]
fn a_background_thread_that_cannot_run_does_not_hold_up_the_batch() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    };
    use std::time::Duration;

    let pool = Arc::new(WorkerPool::new("stalled-worker", 4).expect("起实体线程池"));
    let held = pool.workers[0].slot.hold.lock().unwrap();
    let ran = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = mpsc::channel();
    {
        let pool = Arc::clone(&pool);
        let ran = Arc::clone(&ran);
        std::thread::spawn(move || {
            let jobs: Vec<Box<dyn FnOnce() + Send + '_>> = (0..8)
                .map(|_| {
                    let ran = Arc::clone(&ran);
                    Box::new(move || {
                        ran.fetch_add(1, Ordering::Relaxed);
                    }) as Box<dyn FnOnce() + Send + '_>
                })
                .collect();
            pool.run(jobs);
            let _ = tx.send(());
        });
    }
    let returned = rx.recv_timeout(Duration::from_secs(10));
    drop(held);
    returned.expect("the batch must not wait for a background thread that cannot run");
    assert_eq!(ran.load(Ordering::Relaxed), 8, "每份活恰好跑一次");
    // 那条线程放开以后照常参加下一批。
    // The released thread takes part in the next batch as usual.
    for _ in 0..20 {
        let jobs: Vec<Box<dyn FnOnce() + Send + '_>> = (0..8)
            .map(|_| {
                let ran = Arc::clone(&ran);
                Box::new(move || {
                    ran.fetch_add(1, Ordering::Relaxed);
                }) as Box<dyn FnOnce() + Send + '_>
            })
            .collect();
        pool.run(jobs);
    }
    assert_eq!(ran.load(Ordering::Relaxed), 8 * 21);
}

/// 后台线程里的任务 panic：载荷交回派活线程，池子之后照常能用。
///
/// A job panicking on a background thread: the payload goes back to the dispatcher
/// and the pool keeps working afterwards.
#[test]
fn a_panicking_job_reaches_the_dispatcher_and_the_pool_survives() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let pool = WorkerPool::new("panicking-job", 4).expect("起实体线程池");
    let ran = AtomicUsize::new(0);
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let jobs: Vec<Box<dyn FnOnce() + Send + '_>> = (0..16)
            .map(|index| {
                let ran = &ran;
                Box::new(move || {
                    ran.fetch_add(1, Ordering::Relaxed);
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    if index == 11 {
                        panic!("job 11 failed");
                    }
                }) as Box<dyn FnOnce() + Send + '_>
            })
            .collect();
        pool.run(jobs);
    }));
    let payload = caught.expect_err("the panic reaches the dispatcher");
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"job 11 failed"));
    assert_eq!(ran.load(Ordering::Relaxed), 16, "其余的活照样跑完");
    let jobs: Vec<Box<dyn FnOnce() + Send + '_>> = (0..16)
        .map(|_| {
            let ran = &ran;
            Box::new(move || {
                ran.fetch_add(1, Ordering::Relaxed);
            }) as Box<dyn FnOnce() + Send + '_>
        })
        .collect();
    pool.run(jobs);
    assert_eq!(ran.load(Ordering::Relaxed), 32);
}

/// 线程池刚建好就丢掉，后台线程可能正处在「检查完停止标志、还没开始等」的空当。
/// 停止标志要在持有信箱锁时设置并唤醒，否则唤醒会丢、`drop` 永远等不到线程退出。
/// 反复建、派一次活、丢掉，覆盖这个空当；修之前这里会偶发卡死。
///
/// Dropping a freshly built pool can catch a worker between checking the stop flag
/// and starting to wait. The stop flag must be set and signalled under the slot lock,
/// otherwise the wakeup is lost and `drop` never sees the thread exit. Building,
/// dispatching once and dropping in a loop covers that window; before the fix this
/// hung intermittently.
#[test]
fn dropping_a_fresh_pool_never_loses_the_stop_wakeup() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for round in 0..500 {
        let pool = WorkerPool::new("drop-test", 4).expect("起实体线程池");
        if round % 2 == 0 {
            let ran = AtomicUsize::new(0);
            let jobs: Vec<Box<dyn FnOnce() + Send + '_>> = (0..4)
                .map(|_| {
                    let ran = &ran;
                    Box::new(move || {
                        ran.fetch_add(1, Ordering::Relaxed);
                    }) as Box<dyn FnOnce() + Send + '_>
                })
                .collect();
            pool.run(jobs);
            assert_eq!(ran.load(Ordering::Relaxed), 4, "四份活都跑了");
        }
        drop(pool);
    }
}

/// 一棵蜘蛛骑士树在精确驱动、并行驱动（多种线程数）里逐位一致：乘客只由根驱动
/// 跑 `rideTick`，位置跟着刚 tick 完的载具。
///
/// A spider-jockey tree is bit-identical across the precise driver and the
/// parallel driver with several thread counts: the passenger only runs its
/// `rideTick` from the root and follows the just-ticked vehicle.
#[test]
fn a_riding_tree_is_identical_in_precise_and_parallel_modes() {
    use crate::entity::mob::MobType;

    // 只用没有 AI、没有重力的实体，避开两种驱动已有的「别的实体看到的是本刻开头
    // 快照」这一类差异，专门比骑乘树的驱动顺序和乘客位置。
    fn setup(level: &mut TestLevel) {
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        let mut vehicle = world.prepare_entity(Entity::by_mob_type(
            MobType::Spider,
            Vec3::new(0.5, 64.0, 0.5),
        ));
        let mut rider = world.prepare_entity(Entity::by_mob_type(
            MobType::Skeleton,
            Vec3::new(0.5, 64.0, 0.5),
        ));
        let vehicle_id = vehicle.id;
        rider.vehicle = Some(vehicle_id);
        rider.with_mob(|_, mob| {
            mob.no_ai = true;
            mob.no_gravity = true;
        });
        vehicle.with_mob(|me, mob| {
            mob.no_ai = true;
            mob.no_gravity = true;
            me.passengers.push(rider.id);
        });
        world.add_prepared_entity(vehicle);
        world.add_prepared_entity(rider);
    }
    fn summary(entities: &[Entity]) -> Vec<(i32, Vec3, i32, Option<i32>)> {
        entities
            .iter()
            .map(|me| (me.id, me.position, me.tick_count, me.vehicle))
            .collect()
    }
    for threads in [1, 2, 8] {
        let executor = WorkerPool::new("riding-tree", threads).expect("起实体线程池");
        let mut level = TestLevel::new();
        setup(&mut level);
        let parallel = run_parallel(&mut level, &executor);
        let mut precise_level = TestLevel::new();
        setup(&mut precise_level);
        let mut ticks = BlockTicks::new();
        for _ in 0..6 {
            let mut world = World::new(&mut precise_level, &mut ticks);
            world.tick_entities();
        }
        let precise = World::new(&mut precise_level, &mut ticks).live_entities();
        assert_eq!(summary(&parallel), summary(&precise), "threads={threads}");
        // 乘客这一刻的位置跟着蜘蛛，两个驱动都落在同一个附着点上。
        let at = parallel.iter().find(|me| me.vehicle.is_some()).unwrap();
        assert!(
            (at.position.y - (64.0 + 0.765 - 0.7)).abs() < 1.0e-6,
            "{at:?}"
        );
    }
}

/// 载具所在区块不在实体 tick 范围时，官方 `ServerLevel.tick` 不进 `tickNonPassenger`，
/// 乘客的 `rideTick` 也就不跑：两个都不动、年龄不长。能 tick 的区块里同样一棵树照常跑，
/// 乘客落到附着点上。精确驱动和并行驱动逐项一致。改坏确认：精确驱动对不 tick 的载具
/// 照样调 `ride_tick_passengers` 时，冻结区块里乘客的年龄和位置都变了，这条失败。
///
/// Outside the entity-ticking range vanilla never reaches `tickNonPassenger`, so
/// the passenger's `rideTick` does not run either: both stay put and do not age.
/// The same tree in a ticking chunk runs as usual. Both drivers agree.
#[test]
fn a_frozen_vehicle_keeps_its_passengers_still_in_both_drivers() {
    use crate::entity::mob::MobType;

    let frozen = ChunkPos::new(0, 0);
    let gated = SourceView::new(GatedSource {
        floor_y: 63,
        frozen,
    });
    // 两棵蜘蛛骑士：一棵在冻结的 0 号区块，一棵在 1 号区块。都没有 AI 和重力，
    // 只看骑乘的驱动。
    // Two spider jockeys, one in the frozen chunk 0 and one in chunk 1, without
    // AI or gravity so only the riding drive shows.
    fn setup(level: &mut TestLevel) {
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        for x in [0.5, 16.5] {
            let mut vehicle = world.prepare_entity(Entity::by_mob_type(
                MobType::Spider,
                Vec3::new(x, 64.0, 0.5),
            ));
            let mut rider = world.prepare_entity(Entity::by_mob_type(
                MobType::Skeleton,
                Vec3::new(x, 64.0, 0.5),
            ));
            rider.vehicle = Some(vehicle.id);
            rider.with_mob(|_, mob| {
                mob.no_ai = true;
                mob.no_gravity = true;
            });
            vehicle.passengers.push(rider.id);
            vehicle.with_mob(|_, mob| {
                mob.no_ai = true;
                mob.no_gravity = true;
            });
            world.add_prepared_entity(vehicle);
            world.add_prepared_entity(rider);
        }
    }
    fn summary(entities: &[Entity]) -> Vec<(i32, Vec3, i32, Option<i32>)> {
        entities
            .iter()
            .map(|me| (me.id, me.position, me.tick_count, me.vehicle))
            .collect()
    }

    let precise = {
        let mut level = TestLevel::new();
        level.set_frozen(frozen, true);
        setup(&mut level);
        let mut ticks = BlockTicks::new();
        for _ in 0..3 {
            World::new(&mut level, &mut ticks).tick_entities();
        }
        World::new(&mut level, &mut ticks).live_entities()
    };
    let parallel = {
        let mut level = TestLevel::new();
        level.set_frozen(frozen, true);
        setup(&mut level);
        let mut ticks = BlockTicks::new();
        let executor = WorkerPool::new("frozen-tree", 2).expect("起实体线程池");
        for _ in 0..3 {
            let mut world = World::new(&mut level, &mut ticks);
            tick_entities_parallel(&gated, &mut world, &executor);
        }
        World::new(&mut level, &mut ticks).live_entities()
    };

    assert_eq!(summary(&precise), summary(&parallel));
    assert_eq!(precise.len(), 4);
    for me in &precise {
        let frozen_tree = me.position.x < 16.0;
        if frozen_tree {
            assert_eq!(me.tick_count, 0, "冻结的载具和乘客都不长年龄：{me:?}");
            assert_eq!(me.position, Vec3::new(0.5, 64.0, 0.5), "{me:?}");
        } else {
            assert_eq!(me.tick_count, 3, "能 tick 的树照常跑：{me:?}");
        }
    }
    let rider = precise
        .iter()
        .find(|me| me.vehicle.is_some() && me.position.x > 16.0)
        .expect("能 tick 的乘客");
    assert!(
        (rider.position.y - (64.0 + 0.765 - 0.7)).abs() < 1.0e-6,
        "{rider:?}"
    );
}

/// `tickPassenger` 只截断未入表的那一支，恢复后仍能按原有骑乘关系继续。
/// `tickPassenger` skips only the unlisted branch and keeps its links for resumption.
#[test]
fn an_unlisted_rider_keeps_motion_and_does_not_freeze_siblings() {
    for parallel in [false, true] {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let motion = Vec3::new(0.1, 0.2, 0.3);
        let [root, missing, child, sibling] = {
            let mut world = World::new(&mut level, &mut ticks);
            let mut tree = [0.5, 16.5, 32.5, 0.5].map(|x| {
                world.prepare_entity(Entity::ground_item_with_delta(
                    Vec3::new(x, 64.0, 0.5),
                    ItemStack::new(mc_bamboo_data::items::STONE, 64),
                    motion,
                ))
            });
            for (parent, rider) in [(0, 1), (1, 2), (0, 3)] {
                tree[parent].passengers.push(tree[rider].id);
                tree[rider].vehicle = Some(tree[parent].id);
            }
            tree.map(|item| world.add_prepared_entity(item))
        };
        for paused in [true, false] {
            let chunk = ChunkPos::new(1, 0);
            level.set_frozen(chunk, paused);
            let mut world = World::new(&mut level, &mut ticks);
            if parallel {
                let view = SourceView::new(GatedSource {
                    floor_y: 63,
                    frozen: if paused { chunk } else { ChunkPos::new(99, 99) },
                });
                tick_entities_parallel(&view, &mut world, &InlineExecutor);
            } else {
                world.tick_entities();
            }
            for id in [root, sibling] {
                assert_eq!(
                    world.entity(id).unwrap().tick_count,
                    if paused { 1 } else { 2 }
                );
            }
            for (id, vehicle) in [(missing, root), (child, missing)] {
                let rider = world.entity(id).unwrap();
                assert_eq!(rider.vehicle, Some(vehicle));
                assert_eq!(rider.tick_count, i32::from(!paused));
                if paused {
                    assert_eq!(rider.delta, motion);
                } else {
                    assert_eq!(rider.block_position().chunk(), ChunkPos::new(0, 0));
                }
            }
        }
    }
}

/// 官方 `ServerLevel.tick` 对 `EntityTickList` 里的每个实体先跑 `checkDespawn`，再看
/// `inEntityTickingRange`：模拟距离外、视距内的区块（名单里，但不 tick）里 128 格外的
/// 敌对生物当刻就被移除，骑在上面的乘客也一样；牛（`removeWhenFarAway` 为假）、凋灵
/// （`WitherBoss.checkDespawn` 覆写成不远离消失）、128 格以内的僵尸、名单外区块里的僵尸
/// 都留着，而且都不动。两种驱动逐项一致。改坏确认：精确驱动不补这次检查时，远处的僵尸
/// 和蜘蛛骑士都还在；去掉凋灵的覆写时凋灵被移除。两种情形这条都失败。
///
/// Vanilla runs `checkDespawn` on every `EntityTickList` entry before
/// `inEntityTickingRange`: in a listed chunk outside the simulation distance,
/// monsters beyond 128 blocks go at once, passengers included; a cow, a zombie
/// within 128 blocks and a zombie in an unlisted chunk stay and do not move.
/// Both drivers agree.
#[test]
fn listed_but_frozen_chunks_still_despawn_far_monsters_in_both_drivers() {
    use crate::entity::{
        ctx::PlayerView,
        mob::{MobType, throttle},
        view::BlockSource,
    };

    // 9 号区块（x 144..160）在名单里但不 tick，10 号区块不 tick 也不在名单里，
    // 2 号区块在名单里不 tick、离玩家不到 128 格。
    let listed = [ChunkPos::new(9, 0), ChunkPos::new(2, 0)];
    let unlisted = ChunkPos::new(10, 0);
    let player = throttle::test_player(1, Vec3::new(0.5, 64.0, 0.5));

    struct ListedSource {
        listed: Vec<ChunkPos>,
        unlisted: ChunkPos,
        players: Vec<PlayerView>,
    }
    impl BlockSource for ListedSource {
        fn block_state(&self, pos: mc_bamboo_core::BlockPos) -> BlockState {
            if pos.y == 63 {
                BlockState(mc_bamboo_data::blocks::STONE)
            } else {
                BlockState::AIR
            }
        }
        fn facts(&self) -> ViewFacts {
            ViewFacts::default()
        }
        fn chunk_ticks_entities(&self, chunk: ChunkPos) -> bool {
            !self.listed.contains(&chunk) && chunk != self.unlisted
        }
        fn chunk_has_entity_ticking_status(&self, chunk: ChunkPos) -> bool {
            chunk != self.unlisted
        }
        fn for_each_player(&self, visit: &mut dyn FnMut(&PlayerView)) {
            for player in &self.players {
                visit(player);
            }
        }
    }

    fn setup(level: &mut TestLevel, listed: &[ChunkPos], unlisted: ChunkPos, player: PlayerView) {
        for &chunk in listed {
            level.set_frozen(chunk, true);
            level.listed_frozen_chunks.insert(chunk);
        }
        level.set_frozen(unlisted, true);
        level.players.push(player);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        for (kind, x) in [
            (MobType::Zombie, 150.5),
            (MobType::Cow, 152.5),
            (MobType::Zombie, 165.5),
            (MobType::Zombie, 40.5),
            (MobType::Wither, 158.5),
        ] {
            world.spawn_entity(Entity::by_mob_type(kind, Vec3::new(x, 64.0, 0.5)));
        }
        let mut vehicle = world.prepare_entity(Entity::by_mob_type(
            MobType::Spider,
            Vec3::new(155.5, 64.0, 0.5),
        ));
        let mut rider = world.prepare_entity(Entity::by_mob_type(
            MobType::Skeleton,
            Vec3::new(155.5, 64.0, 0.5),
        ));
        rider.vehicle = Some(vehicle.id);
        vehicle.passengers.push(rider.id);
        world.add_prepared_entity(vehicle);
        world.add_prepared_entity(rider);
    }
    fn summary(entities: &[Entity]) -> Vec<(i32, Vec3, i32, Option<i32>)> {
        entities
            .iter()
            .map(|me| (me.id, me.position, me.tick_count, me.vehicle))
            .collect()
    }

    let precise = {
        let mut level = TestLevel::new();
        setup(&mut level, &listed, unlisted, player);
        let mut ticks = BlockTicks::new();
        for _ in 0..2 {
            World::new(&mut level, &mut ticks).tick_entities();
        }
        World::new(&mut level, &mut ticks).live_entities()
    };
    let parallel = {
        let mut level = TestLevel::new();
        setup(&mut level, &listed, unlisted, player);
        let source = SourceView::new(ListedSource {
            listed: listed.to_vec(),
            unlisted,
            players: vec![player],
        });
        let executor = WorkerPool::new("listed-frozen", 2).expect("起实体线程池");
        let mut ticks = BlockTicks::new();
        for _ in 0..2 {
            let mut world = World::new(&mut level, &mut ticks);
            tick_entities_parallel(&source, &mut world, &executor);
        }
        World::new(&mut level, &mut ticks).live_entities()
    };

    assert_eq!(summary(&precise), summary(&parallel));
    let left: Vec<f64> = precise.iter().map(|me| me.position.x).collect();
    assert_eq!(
        left,
        [152.5, 165.5, 40.5, 158.5],
        "远处的僵尸和蜘蛛骑士都没了，凋灵（覆写了 checkDespawn）还在：{precise:?}"
    );
    assert!(
        precise.iter().all(|me| me.tick_count == 0),
        "都不 tick：{precise:?}"
    );
}

/// 控制载具的骑手会借载具的导航/移动控制；借还只发生在同一棵树的这份活内部，
/// 精确驱动和 1/2/8 线程的并行驱动必须逐位一致。玩家在 6 格外让骷髅真的寻路。
///
/// A rider controlling its vehicle borrows the vehicle's navigation; the swap
/// happens inside the riding-tree job. Precise and 1/2/8-thread parallel results
/// must be bit-identical, with a nearby player so the zombie really pathfinds.
#[test]
fn controlling_rider_is_bit_identical_in_precise_and_parallel_modes() {
    use crate::entity::{
        ctx::PlayerView,
        mob::{MobType, throttle},
        view::BlockSource,
    };
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks;

    struct RidingSource {
        players: Vec<PlayerView>,
        time: i64,
    }

    impl BlockSource for RidingSource {
        fn block_state(&self, pos: BlockPos) -> BlockState {
            if pos.y == 63 {
                BlockState(blocks::GRASS_BLOCK)
            } else {
                BlockState::AIR
            }
        }
        fn facts(&self) -> ViewFacts {
            ViewFacts {
                sky_brightness: 0,
                block_brightness: 0,
                game_time: self.time,
                ..ViewFacts::default()
            }
        }
        fn for_each_player(&self, visit: &mut dyn FnMut(&PlayerView)) {
            for player in &self.players {
                visit(player);
            }
        }
    }

    fn build() -> (TestLevel, BlockTicks, Vec<PlayerView>) {
        let mut level = TestLevel::new();
        level.set_entities(crate::entity::EntityStore::with_next_id(
            crate::entity::FIRST_ENTITY_ID,
        ));
        level.light = Some((0, 0));
        let mut ticks = BlockTicks::new();
        ticks.set_time(5);
        let player = throttle::test_player(1, Vec3::new(16.0, 64.0, 0.5));
        level.players.push(player);
        let (spider, zombie) = {
            let mut world = World::new(&mut level, &mut ticks);
            for x in -40..=40 {
                for z in -8..=8 {
                    world.set_block(BlockPos::new(x, 63, z), BlockState(blocks::GRASS_BLOCK), 0);
                }
            }
            let spider = world.spawn_entity(Entity::by_mob_type(
                MobType::Spider,
                Vec3::new(0.5, 64.0, 0.5),
            ));
            let zombie = world.spawn_entity(Entity::by_mob_type(
                MobType::Zombie,
                Vec3::new(0.5, 64.0, 0.5),
            ));
            (spider, zombie)
        };
        level.entities_mut_for_test().end_tick();
        {
            let mut world = World::new(&mut level, &mut ticks);
            assert!(
                world.start_riding(zombie, spider),
                "rider mounts the spider"
            );
        }
        (level, ticks, vec![player])
    }

    let (mut precise_level, mut precise_ticks, _) = build();
    for _ in 0..12 {
        let mut world = World::new(&mut precise_level, &mut precise_ticks);
        world.tick_entities();
    }
    let precise = World::new(&mut precise_level, &mut precise_ticks).live_entities();
    assert_eq!(precise.len(), 2, "spider + zombie");
    // 借导航的字段内容（载具尺寸、owner uid、写回）由
    // `entity::riding::tests::a_controlling_rider_borrows_the_vehicle_navigation_and_move_control`
    // 逐项钉住；这里只钉住两种驱动 / 多种线程数下整棵乘客树逐位一致。
    // The borrowed state itself is asserted in the riding unit tests; here we
    // pin the whole tree's bit-identical behaviour across drivers/threads.
    let baseline = format!("{precise:?}");

    for threads in [1, 2, 8] {
        let (mut level, mut ticks, players) = build();
        let view = SourceView::new(RidingSource { players, time: 5 });
        {
            let mut world = World::new(&mut level, &mut ticks);
            tick_entities_parallel(
                &view,
                &mut world,
                &WorkerPool::new("mob-riding", threads).expect("起实体线程池"),
            );
            for _ in 1..12 {
                // 复用同一份只读视图，逐刻推进（时间固定为 5，和精确侧一致）。
                tick_entities_parallel(
                    &view,
                    &mut world,
                    &WorkerPool::new("mob-riding", threads).expect("起实体线程池"),
                );
            }
        }
        let parallel = World::new(&mut level, &mut ticks).live_entities();
        let got = format!("{parallel:?}");
        assert_eq!(
            got, baseline,
            "threads={threads}: precise and parallel must match with a borrowed navigation"
        );
    }
}

/// 并行模式的世界随机数按 `(game_time, uid, serial)` 哈希派生：不再退化成恒定 0，
/// 跨刻 / 跨实体 / 同刻连续调用各自不同，且任意线程数下含大脑生物（调 `level_random_*`）
/// 的整组实体状态逐位一致。
#[test]
fn parallel_world_random_hashes_deterministically_across_thread_counts() {
    use crate::entity::ctx::BlockView;
    use crate::entity::mob::MobType;
    use crate::entity::parallel::{ParallelBlockView, parallel_random_bits};
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks;

    // 哈希值本身在 (game_time, uid, serial) 三个维度上各不相同，且不再退化成 0。
    assert_ne!(
        parallel_random_bits(10, 100, 0),
        parallel_random_bits(10, 100, 1)
    );
    assert_ne!(
        parallel_random_bits(10, 100, 0),
        parallel_random_bits(10, 101, 0)
    );
    assert_ne!(
        parallel_random_bits(10, 100, 0),
        parallel_random_bits(11, 100, 0)
    );

    let base = SourceView::new(FlatSource {
        floor_y: 64,
        facts: ViewFacts {
            game_time: 42,
            ..ViewFacts::default()
        },
    });
    let view_a = ParallelBlockView::new(&base, 1001);
    let view_b = ParallelBlockView::new(&base, 1001);
    let ints_a: Vec<i32> = (0..16).map(|_| view_a.level_random_int(1000)).collect();
    let ints_b: Vec<i32> = (0..16).map(|_| view_b.level_random_int(1000)).collect();
    assert_eq!(ints_a, ints_b, "同 (tick, uid, serial) 必须逐位可复现");
    assert!(
        ints_a.iter().any(|&v| v != 0),
        "并行随机整数不能全退化成 0: {ints_a:?}"
    );
    let floats: Vec<f32> = (0..16).map(|_| view_a.level_random_float()).collect();
    assert!(floats.iter().all(|&f| (0.0..1.0).contains(&f)));
    assert!(floats.iter().any(|&f| f > 0.0));
    let bools: Vec<bool> = (0..32).map(|_| view_a.level_random_boolean()).collect();
    assert!(bools.iter().any(|&b| b) && bools.iter().any(|&b| !b));

    // 多只走大脑（DoNothing / 行为时长 / 视线间隔会调 `level_random_int`）和鹦鹉
    // （会调 `level_random_int` / `level_random_float`）在 1 / 2 / 4 / 8 线程和内联
    // 执行器下跑 30 刻，结束时所有实体状态逐位一致。
    fn run_scene(threads: usize) -> String {
        let mut level = TestLevel::new();
        level.set_entities(crate::entity::EntityStore::with_next_id(
            crate::entity::FIRST_ENTITY_ID,
        ));
        let mut ticks = BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            for x in -24..=24 {
                for z in -24..=24 {
                    world.set_block(BlockPos::new(x, 63, z), BlockState(blocks::GRASS_BLOCK), 0);
                }
            }
            let kinds = [
                MobType::Goat,
                MobType::Frog,
                MobType::Armadillo,
                MobType::Parrot,
                MobType::Camel,
                MobType::Fox,
            ];
            for i in 0..24 {
                let kind = kinds[i % kinds.len()];
                let x = ((i % 6) as f64 - 2.5) * 4.0 + 0.5;
                let z = ((i / 6) as f64 - 1.5) * 4.0 + 0.5;
                world.spawn_entity(Entity::by_mob_type(kind, Vec3::new(x, 64.0, z)));
            }
        }
        level.entities_mut_for_test().end_tick();

        let executor: Box<dyn Executor> = if threads == 0 {
            Box::new(InlineExecutor)
        } else {
            Box::new(WorkerPool::new("parallel-rng-test", threads).expect("起实体线程池"))
        };
        for tick in 1_i64..=30 {
            ticks.set_time(tick);
            let view = SourceView::new(FlatSource {
                floor_y: 63,
                facts: ViewFacts {
                    game_time: tick,
                    ..ViewFacts::default()
                },
            });
            let mut world = World::new(&mut level, &mut ticks);
            tick_entities_parallel(&view, &mut world, executor.as_ref());
        }
        let world = World::new(&mut level, &mut ticks);
        format!("{:?}", world.live_entities())
    }

    let baseline = run_scene(0);
    for threads in [1, 2, 4, 8] {
        assert_eq!(
            run_scene(threads),
            baseline,
            "threads={threads}: parallel world RNG must be bit-identical across thread counts"
        );
    }
}

/// 生物走步发出的 `STEP` 游戏事件在精确驱动里当场投递，在并行驱动里攒成
/// [`Command::GameEvent`]、落地阶段按 uid 顺序投递。这里让一头随机漫步的牛经过
/// 附近的幽匿感测体，逐刻记录感测体的相位 / 红石强度 / 比较器频率，证明两种驱动
/// 投递到感测体的振动逐位一致。
///
/// A mob's step emits the `STEP` game event: precise applies it at once, parallel
/// buffers it as a command and lands it in uid order. A randomly strolling cow passes
/// a nearby sculk sensor; recording the sensor's phase / redstone power / comparator
/// frequency per tick proves both drivers deliver the vibration bit-identically.
#[test]
fn step_events_reach_a_sensor_identically_in_precise_and_parallel_modes() {
    use crate::behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity};
    use crate::entity::mob::MobType;
    use crate::entity::view::BlockSource;
    use crate::state::{POWER, SCULK_SENSOR_PHASE, SculkSensorPhase};
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks;

    const SENSOR: BlockPos = BlockPos::new(2, 64, 0);
    const TICKS: i64 = 120;

    /// 算阶段只读方块视图：与 `setup` 里写的 `TestLevel` 方块一致，草地加感测体。
    struct SensorSource {
        time: i64,
        players: Vec<crate::entity::ctx::PlayerView>,
    }

    impl BlockSource for SensorSource {
        fn block_state(&self, pos: BlockPos) -> BlockState {
            if pos == SENSOR {
                BlockState(blocks::SCULK_SENSOR)
            } else if pos.y == 63 {
                BlockState(blocks::GRASS_BLOCK)
            } else {
                BlockState::AIR
            }
        }

        fn facts(&self) -> ViewFacts {
            ViewFacts {
                game_time: self.time,
                ..ViewFacts::default()
            }
        }

        fn for_each_player(&self, visit: &mut dyn FnMut(&crate::entity::ctx::PlayerView)) {
            for player in &self.players {
                visit(player);
            }
        }
    }

    /// 放一片草地、感测体和一头朝玩家走的僵尸：目标在正东 8 格，路径经过感测体。
    fn setup(level: &mut TestLevel, ticks: &mut BlockTicks) {
        ticks.set_time(0);
        level.set_entities(crate::entity::EntityStore::with_next_id(
            crate::entity::FIRST_ENTITY_ID,
        ));
        let player =
            crate::entity::mob::throttle::test_player(1, mc_bamboo_core::Vec3::new(8.5, 64.0, 0.5));
        level.players.push(player);
        let mut world = World::new(level, ticks);
        for x in -24..=24 {
            for z in -8..=8 {
                world.set_block(BlockPos::new(x, 63, z), BlockState(blocks::GRASS_BLOCK), 0);
            }
        }
        world.set_block(SENSOR, BlockState(blocks::SCULK_SENSOR), 0);
        world.set_block_entity(create_block_entity(SENSOR, false));
        world.spawn_entity(Entity::by_mob_type(
            MobType::Zombie,
            mc_bamboo_core::Vec3::new(0.5, 64.0, 0.5),
        ));
        world.tick_block_entities();
    }

    /// 每刻的感测体快照：(相位, 红石强度, 比较器频率)。
    fn snapshot(level: &mut TestLevel, ticks: &mut BlockTicks) -> (i32, i32, i32) {
        let world = World::new(level, ticks);
        let state = world.block_state(SENSOR);
        let frequency = world
            .block_entity::<SculkSensorEntity>(SENSOR)
            .map(|entity| entity.last_frequency())
            .unwrap_or(0);
        (
            match state.get(SCULK_SENSOR_PHASE) {
                SculkSensorPhase::Inactive => 0,
                SculkSensorPhase::Active => 1,
                SculkSensorPhase::Cooldown => 2,
            },
            state.get(POWER),
            frequency,
        )
    }

    fn run_precise(level: &mut TestLevel, ticks: &mut BlockTicks) -> Vec<(i32, i32, i32)> {
        let mut frames = Vec::new();
        for tick in 1..=TICKS {
            ticks.set_time(tick);
            let mut world = World::new(level, ticks);
            world.tick_entities();
            world.tick_block_entities();
            drop(world);
            frames.push(snapshot(level, ticks));
        }
        frames
    }

    fn run_parallel(level: &mut TestLevel, ticks: &mut BlockTicks) -> Vec<(i32, i32, i32)> {
        let executor = WorkerPool::new("mob-step-event", 4).expect("起实体线程池");
        let players = level.players.clone();
        let mut frames = Vec::new();
        for tick in 1..=TICKS {
            ticks.set_time(tick);
            let view = SourceView::new(SensorSource {
                time: tick,
                players: players.clone(),
            });
            let mut world = World::new(level, ticks);
            tick_entities_parallel(&view, &mut world, &executor);
            world.tick_block_entities();
            drop(world);
            frames.push(snapshot(level, ticks));
        }
        frames
    }

    let (mut precise_level, mut precise_ticks) = (TestLevel::new(), BlockTicks::new());
    setup(&mut precise_level, &mut precise_ticks);
    let precise = run_precise(&mut precise_level, &mut precise_ticks);

    let (mut parallel_level, mut parallel_ticks) = (TestLevel::new(), BlockTicks::new());
    setup(&mut parallel_level, &mut parallel_ticks);
    let parallel = run_parallel(&mut parallel_level, &mut parallel_ticks);

    assert_eq!(
        precise, parallel,
        "感测体逐刻状态在精确 / 并行驱动下必须逐位一致"
    );
    // 场景必须真的发生过激活，否则对拍是空的。
    assert!(
        precise
            .iter()
            .any(|&(phase, power, _)| phase == 1 && power > 0),
        "牛走过时感测体至少要激活一次: {precise:?}"
    );
}

/// 实体监听者的区段登记在精确 / 并行驱动下逐位一致：每刻把监听者推向不同区块，
/// 比较登记表快照（记录的区段 + 该区段里的监听者列表）。
///
/// Entity-listener registration is bit-identical in precise and parallel drives: the
/// listener is pushed across chunks each tick and the registry snapshot is compared.
#[test]
fn entity_listener_sync_matches_in_precise_and_parallel_modes() {
    use crate::entity::mob::MobType;
    use crate::game_event::dispatch::{DeliveryMode, EntityListener};
    use crate::game_event::registry::ListenerRef;
    use mc_bamboo_core::{BlockPos, ChunkPos};

    const TICKS: i64 = 40;
    type Frame = (Option<(ChunkPos, i32)>, Vec<ListenerRef>);

    fn setup(level: &mut TestLevel, ticks: &mut BlockTicks) -> i32 {
        ticks.set_time(0);
        level.set_entities(crate::entity::EntityStore::with_next_id(
            crate::entity::FIRST_ENTITY_ID,
        ));
        let mut world = World::new(level, ticks);
        for x in -24..=24 {
            for z in -8..=8 {
                world.set_block(
                    BlockPos::new(x, 63, z),
                    BlockState(mc_bamboo_data::blocks::STONE),
                    0,
                );
            }
        }
        let mut entity = Entity::by_mob_type(MobType::Cow, Vec3::new(0.5, 64.0, 0.5));
        entity.with_mob(|_, mob| {
            // 固定 y：精确驱动的世界地面有限，并行视图是无限平面，失重后两者只比 x 跨区段。
            // Fix y: the precise world has a finite floor while the parallel view is an
            // infinite plane; with no gravity both drives only differ by x across chunks.
            mob.no_gravity = true;
            mob.entity_listener = Some(EntityListener {
                radius: 16,
                delivery_mode: DeliveryMode::ByDistance,
                vibration: Default::default(),
            });
        });
        world.spawn_entity(entity)
    }

    fn snapshot(level: &mut TestLevel, ticks: &mut BlockTicks, uid: i32) -> Frame {
        let world = World::new(level, ticks);
        let table = world.level().game_event_listeners().unwrap();
        let section = table.entity_section(uid);
        let list = section
            .map(|(chunk, y)| table.section(chunk, y))
            .unwrap_or_default();
        (section, list)
    }

    fn run(
        level: &mut TestLevel,
        ticks: &mut BlockTicks,
        uid: i32,
        parallel: bool,
        executor: &WorkerPool,
    ) -> Vec<Frame> {
        let mut frames: Vec<Frame> = Vec::new();
        for tick in 1..=TICKS {
            ticks.set_time(tick);
            {
                let mut world = World::new(level, ticks);
                world.with_listed_entity_mut(uid, &mut |entity| {
                    entity.position.x = 0.5 + f64::from(tick as i32);
                });
            }
            let mut world = World::new(level, ticks);
            if parallel {
                let view = SourceView::new(FlatSource {
                    floor_y: 63,
                    facts: ViewFacts {
                        game_time: tick,
                        ..ViewFacts::default()
                    },
                });
                tick_entities_parallel(&view, &mut world, executor);
            } else {
                world.tick_entities();
            }
            drop(world);
            frames.push(snapshot(level, ticks, uid));
        }
        frames
    }

    let executor = WorkerPool::new("entity-listener-sync", 4).expect("起实体线程池");
    let (mut precise_level, mut precise_ticks) = (TestLevel::new(), BlockTicks::new());
    let precise_uid = setup(&mut precise_level, &mut precise_ticks);
    let precise = run(
        &mut precise_level,
        &mut precise_ticks,
        precise_uid,
        false,
        &executor,
    );
    let (mut parallel_level, mut parallel_ticks) = (TestLevel::new(), BlockTicks::new());
    let parallel_uid = setup(&mut parallel_level, &mut parallel_ticks);
    let parallel = run(
        &mut parallel_level,
        &mut parallel_ticks,
        parallel_uid,
        true,
        &executor,
    );

    assert_eq!(
        precise, parallel,
        "实体监听者登记表在精确 / 并行驱动下必须逐位一致"
    );
    let sections: std::collections::BTreeSet<(i32, i32, i32)> = precise
        .iter()
        .filter_map(|(section, _)| section.map(|(chunk, y)| (chunk.x, y, chunk.z)))
        .collect();
    assert!(sections.len() > 1, "监听者要跨过区段: {sections:?}");
}

/// 并行驱动的只读视图把 `getRaidAt` 原样交给数据源：以前 `SourceView` 和
/// `ParallelBlockView` 都落到缺省的「没有袭击」，`entity_threads ≥ 1` 时村民和袭击者
/// 读不到袭击。
///
/// The parallel driver's read-only view hands `getRaidAt` to the source unchanged: both
/// `SourceView` and `ParallelBlockView` used to fall back to the default "no raid", so
/// villagers and raiders saw no raid with `entity_threads >= 1`.
#[test]
fn the_parallel_view_answers_raids_from_its_source() {
    use crate::entity::{
        ctx::BlockView,
        parallel::ParallelBlockView,
        raid::{DIFFICULTY_HARD, Raid, Raids, view_near},
    };

    struct RaidSource(Vec<crate::entity::raid::RaidView>);

    impl crate::entity::view::BlockSource for RaidSource {
        fn block_state(&self, _pos: mc_bamboo_core::BlockPos) -> BlockState {
            BlockState::AIR
        }

        fn facts(&self) -> ViewFacts {
            ViewFacts::default()
        }

        fn raid_at(&self, pos: mc_bamboo_core::BlockPos) -> Option<crate::entity::raid::RaidView> {
            view_near(&self.0, pos)
        }
    }

    let mut raids = Raids::new();
    raids.raids.insert(
        4,
        Raid::new(mc_bamboo_core::BlockPos::new(0, 64, 0), DIFFICULTY_HARD),
    );
    let source = SourceView::new(RaidSource(raids.views(|_| true)));
    let view = ParallelBlockView::new(&source, 1001);
    let near = mc_bamboo_core::BlockPos::new(10, 64, 10);
    assert_eq!(view.raid_at(near).map(|raid| raid.id), Some(4));
    assert_eq!(source.raid_at(near).map(|raid| raid.id), Some(4));
    assert_eq!(
        view.raid_at(mc_bamboo_core::BlockPos::new(500, 64, 0)),
        None
    );
}

/// 并行算阶段的每实体适配器覆盖 `BlockView` 的每一个方法：漏掉的会静默落到 trait 缺省值
/// （以前 `raid_at` 就是这样），这个测试让它当场失败。
///
/// The per-entity adapter of the parallel compute phase overrides every `BlockView`
/// method: a missed one silently falls back to the trait default (as `raid_at` once did),
/// and this test fails then.
#[test]
fn the_parallel_adapter_overrides_every_block_view_method() {
    use crate::recording::forwarding_tests::{block_after, code_only, top_level_fns};

    let ctx = code_only(include_str!("../ctx.rs"));
    let parallel = code_only(include_str!("../parallel.rs"));
    let wanted = top_level_fns(block_after(&ctx, "pub trait BlockView"));
    let forwarded = top_level_fns(block_after(&parallel, "BlockView for ParallelBlockView"));
    assert!(wanted.len() > 20, "parsed {wanted:?}");
    let missing: Vec<_> = wanted.difference(&forwarded).collect();
    assert!(
        missing.is_empty(),
        "ParallelBlockView falls back to the trait default for {missing:?}"
    );
}

/// 两条生产路径只允许下列缺省方法。每实体随机数和装备损耗由最外层适配器接管。
/// Only these defaults are intentional. The outer adapter supplies per-entity randomness and durability.
#[test]
fn production_block_views_account_for_every_query() {
    use crate::recording::forwarding_tests::{block_after, code_only, top_level_fns};

    let ctx = code_only(include_str!("../ctx.rs"));
    let view = code_only(include_str!("../view.rs"));
    let game = code_only(include_str!(
        "../../../../mc-bamboo-game/src/entity_view.rs"
    ));
    let queries = top_level_fns(block_after(&ctx, "pub trait BlockView"));
    let shared_defaults = [
        "clip_visual",
        "cloud_height",
        "is_in_clouds",
        "read_states",
        "snow_layer_can_survive",
    ];
    for (source, header, defaults) in [
        (
            &ctx,
            "BlockView for World",
            &[
                "section_is_safe_path_neighbor",
                "with_batch_view",
                "with_parallel_entity_view",
            ][..],
        ),
        (
            &view,
            "BlockView for SourceView",
            &[
                "hurt_mob_equipment",
                "level_random_boolean",
                "level_random_double",
                "level_random_float",
                "level_random_int",
            ][..],
        ),
    ] {
        let overrides = top_level_fns(block_after(source, header));
        let actual: std::collections::BTreeSet<_> =
            queries.difference(&overrides).map(String::as_str).collect();
        let allowed = shared_defaults
            .into_iter()
            .chain(defaults.iter().copied())
            .collect();
        assert_eq!(actual, allowed, "unexpected defaults in {header}");
    }
    let source = top_level_fns(block_after(&view, "pub trait BlockSource"));
    let reads = top_level_fns(block_after(&game, "BlockSource for WorldReads"));
    assert!(source.len() > 20, "parsed {source:?}");
    assert_eq!(
        source, reads,
        "WorldReads must implement every block source query"
    );
}

/// 驱动先请视图按自己的具体类型套每实体那一层（[`SourceView`] 这么做），不套的视图由驱动按
/// `&dyn BlockView` 自己套：两条路给同一个实体的答案逐位相同（世界随机数按同样的
/// `(game_time, uid, serial)` 派生、读方块原样转发），`run` 恰好跑一次，套出来的那一层不会再
/// 往下套、也不会再要批视图。
///
/// The driver first asks the view to wrap its own concrete type in the
/// per-entity layer (as [`SourceView`] does) and wraps a `&dyn BlockView`
/// itself otherwise: both answer bit-identically for the same entity (level
/// random derived from the same `(game_time, uid, serial)`, block reads
/// forwarded unchanged), `run` runs exactly once, and the wrapped layer
/// neither wraps again nor offers a batch view.
#[test]
fn entity_views_wrapped_by_the_source_answer_like_the_dyn_fallback() {
    use crate::entity::{
        ctx::BlockView,
        parallel::{ParallelBlockView, with_entity_blocks},
    };
    use mc_bamboo_core::BlockPos;

    fn sample(view: &dyn BlockView, uid: i32) -> String {
        let mut nested = 0;
        view.with_parallel_entity_view(uid, &mut |_| nested += 1);
        view.with_batch_view(&mut |_| nested += 1);
        let ints: Vec<i32> = (0..12).map(|_| view.level_random_int(1000)).collect();
        let floats: Vec<u32> = (0..6)
            .map(|_| view.level_random_float().to_bits())
            .collect();
        let bools: Vec<bool> = (0..12).map(|_| view.level_random_boolean()).collect();
        let doubles: Vec<u64> = (0..4)
            .map(|_| view.level_random_double().to_bits())
            .collect();
        let blocks: Vec<_> = (60..68)
            .map(|y| {
                let pos = BlockPos::new(uid, y, -uid);
                (
                    view.block_state(pos),
                    view.fluid_state(pos),
                    view.is_loaded(pos),
                )
            })
            .collect();
        format!(
            "{nested} {} {ints:?} {floats:?} {bools:?} {doubles:?} {blocks:?}",
            view.game_time()
        )
    }

    let source = SourceView::new(FlatSource {
        floor_y: 64,
        facts: ViewFacts {
            game_time: 42,
            ..ViewFacts::default()
        },
    });
    // 不肯套的视图：每实体那一层本身就不再往下套，驱动只能自己按 `&dyn` 套。
    // A view that declines: the per-entity layer itself never wraps again, so
    // the driver has to wrap the `&dyn` itself.
    let declining = ParallelBlockView::new(&source, 77);
    for uid in [1, 7, 1001, -5] {
        let before = ParallelBlockView::new(&source as &dyn BlockView, uid);
        let expected = sample(&before, uid);
        assert!(expected.starts_with("0 42 "), "{expected}");

        let mut runs = 0;
        let wrapped = with_entity_blocks(&source, uid, |view| {
            runs += 1;
            sample(view, uid)
        });
        assert_eq!(runs, 1);
        assert_eq!(wrapped, expected, "uid {uid}: the source's own wrapping");

        let mut runs = 0;
        let fallback = with_entity_blocks(&declining, uid, |view| {
            runs += 1;
            sample(view, uid)
        });
        assert_eq!(runs, 1);
        assert_eq!(fallback, expected, "uid {uid}: the driver's dyn fallback");
    }
    // 不同实体的随机数不同：套出来的不是源视图本身。
    // Different entities draw differently: the wrapped view is not the source.
    let one = with_entity_blocks(&source, 1, |view| sample(view, 0));
    let two = with_entity_blocks(&source, 2, |view| sample(view, 0));
    assert_ne!(one, two);
}

/// 方案 16 确定性测试：高密度牛群（含大量推挤、空船、矿车屏障与工作窃取小块）
/// 在内联、4 线程、8 线程（同种子跑两遍）与 `ScopedThreads` 下结果逐位一致。
///
/// Plan 16 determinism test: a crowded cow pen (heavy pushes, an empty boat, a
/// minecart barrier and work-stealing chunks) yields bit-identical entities across
/// InlineExecutor, 4 threads, two repeated 8-thread runs and ScopedThreads.
#[test]
fn crowded_mob_tower_is_bit_identical_across_thread_counts_and_repeated_runs() {
    use crate::level::Level;
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks;

    struct PenSource {
        rules: crate::BlockGameRules,
    }
    impl crate::entity::view::BlockSource for PenSource {
        fn block_state(&self, pos: BlockPos) -> BlockState {
            let wall = pos.y < 67 && (!(0..=1).contains(&pos.x) || !(0..=1).contains(&pos.z));
            if pos.y < 64 || wall {
                BlockState(blocks::STONE)
            } else {
                BlockState::AIR
            }
        }
        fn facts(&self) -> ViewFacts {
            ViewFacts {
                rules: self.rules,
                ..ViewFacts::default()
            }
        }
    }

    fn run_once(executor: &dyn Executor) -> Vec<Entity> {
        let mut rules = crate::BlockGameRules::vanilla();
        rules.max_entity_cramming = 0;
        let mut level = TestLevel::new();
        level.rules = rules;
        for x in -2..=3 {
            for z in -2..=3 {
                level.write_block(BlockPos::new(x, 63, z), BlockState(blocks::STONE), 0);
                if !(0..=1).contains(&x) || !(0..=1).contains(&z) {
                    for y in 64..67 {
                        level.write_block(BlockPos::new(x, y, z), BlockState(blocks::STONE), 0);
                    }
                }
            }
        }
        let mut ticks = BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            for i in 0..96 {
                let x = 0.25 + f64::from(i % 8) * 0.2;
                let z = 0.25 + f64::from((i / 8) % 8) * 0.2;
                world.spawn_entity(Entity::cow(Vec3::new(x, 64.0, z)));
            }
            world.spawn_entity(Entity::minecart(
                crate::entity::minecart::MinecartKind::Rideable,
                Vec3::new(1.0, 64.0, 1.0),
            ));
        }
        let source = SourceView::new(PenSource { rules });
        for tick in 0..12 {
            ticks.set_time(tick);
            let mut world = World::new(&mut level, &mut ticks);
            tick_entities_parallel(&source, &mut world, executor);
        }
        World::new(&mut level, &mut ticks).live_entities()
    }

    let inline = run_once(&InlineExecutor);
    assert_eq!(inline.len(), 97);
    assert!(
        inline
            .iter()
            .any(|e| e.delta.x.abs() > 1e-6 || e.delta.z.abs() > 1e-6),
        "推挤必须真的产生速度"
    );
    let pool4 = WorkerPool::new("p16-det-4", 4).expect("pool 4");
    let pool8 = WorkerPool::new("p16-det-8", 8).expect("pool 8");
    let run4 = run_once(&pool4);
    let run8_a = run_once(&pool8);
    let run8_b = run_once(&pool8);
    let scoped8 = run_once(&crate::entity::parallel::ScopedThreads { threads: 8 });

    let baseline = format!("{inline:?}");
    assert_eq!(format!("{run4:?}"), baseline, "4 threads vs inline");
    assert_eq!(format!("{run8_a:?}"), baseline, "8 threads run A vs inline");
    assert_eq!(format!("{run8_b:?}"), baseline, "8 threads run B vs inline");
    assert_eq!(format!("{scoped8:?}"), baseline, "scoped 8 vs inline");
}

/// 方案 16 落地等价性测试：混合 `PushMob` / `LiftMob` / `AddMobDelta` / `SetMobDelta` /
/// `GameEvent` 与屏障命令时，按目标分桶并行落地与逐条串行 `ctx::apply` 逐位一致。
///
/// Plan 16 commit equivalence test: mixed target-local commands and barriers
/// produce bit-identical results between bucketed parallel commit and serial
/// `ctx::apply`.
#[test]
fn bucketed_commit_matches_serial_apply_bit_for_bit() {
    use crate::entity::ctx::{self, Command, CommandBuffer};
    use crate::entity::parallel::{Computed, PhaseTimes, RowResult, commit_with_executor};

    fn setup_world() -> (TestLevel, BlockTicks, Vec<i32>) {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut uids = Vec::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            for i in 0..40 {
                let x = 0.2 + f64::from(i % 7) * 0.15;
                let z = 0.2 + f64::from(i / 7) * 0.15;
                uids.push(world.spawn_entity(Entity::cow(Vec3::new(x, 64.0, z))));
            }
        }
        (level, ticks, uids)
    }

    fn build_commands(uids: &[i32]) -> Vec<CommandBuffer> {
        uids.iter()
            .enumerate()
            .map(|(i, &_uid)| {
                let mut buf = CommandBuffer::default();
                for (j, &other) in uids.iter().enumerate() {
                    if i == j {
                        continue;
                    }
                    buf.push(Command::PushMob {
                        other,
                        from: Vec3::default(),
                        self_pushable: i % 3 != 0,
                    });
                }
                if i % 5 == 0 {
                    buf.push(Command::LiftMob {
                        target: uids[(i + 7) % uids.len()],
                        lift: 0.4,
                    });
                    buf.push(Command::AddMobDelta {
                        target: uids[(i + 11) % uids.len()],
                        delta: Vec3::new(0.05, 0.0, -0.03),
                    });
                }
                if i == 8 {
                    // 打死后面还要被推的一头：之后来的推挤得看到它已经推不动，不能用屏障前查的行。
                    // Kill a cow still due pushes: the ones after this barrier must see it
                    // unpushable, not the row looked up before.
                    buf.push(Command::HurtMob {
                        target: uids[33],
                        source: crate::entity::mob::DamageSource::environment(
                            crate::entity::mob::DamageKind::GenericKill,
                        ),
                        amount: 1000.0,
                        on_hit: None,
                    });
                }
                if i == 10 {
                    // 骑到别的牛身上：自己换了位置，载具有了乘客，之后的推挤两头都要重查。
                    // Mount another cow: this one moves and the vehicle gains a passenger, so
                    // later pushes must look both rows up again.
                    buf.push(Command::MobStartRiding { vehicle: uids[6] });
                }
                if i == 15 {
                    // 插入一条改变世界的屏障命令（会写目标血量/击退），验证屏障前后不乱序。
                    buf.push(Command::HurtMob {
                        target: uids[3],
                        source: crate::entity::mob::DamageSource::environment(
                            crate::entity::mob::DamageKind::Generic,
                        ),
                        amount: 1.0,
                        on_hit: None,
                    });
                    buf.push(Command::PushMob {
                        other: uids[3],
                        from: Vec3::default(),
                        self_pushable: true,
                    });
                }
                if i == 25 {
                    buf.push(Command::SetMobDelta {
                        target: uids[2],
                        delta: Vec3::new(0.1, 0.2, 0.3),
                    });
                    buf.push(Command::PushMob {
                        other: uids[2],
                        from: Vec3::default(),
                        self_pushable: true,
                    });
                }
                buf
            })
            .collect()
    }

    // 1. 参照：直接逐条串行 `ctx::apply`。
    let serial = {
        let (mut level, mut ticks, uids) = setup_world();
        let buffers = build_commands(&uids);
        let mut world = World::new(&mut level, &mut ticks);
        world.begin_entity_tick();
        for (&uid, mut buf) in uids.iter().zip(buffers) {
            let Some(mut me) = world.entities_mut().take_entity(uid) else {
                continue;
            };
            for cmd in buf.commands.drain(..) {
                ctx::apply(cmd, &mut me, &mut world);
            }
            if !me.removed {
                world.entities_mut().put_entity(me);
            }
        }
        world.entities_mut().end_entity_tick();
        world.live_entities()
    };

    // 2. 分桶并行落地（8 线程）。
    let bucketed = {
        let (mut level, mut ticks, uids) = setup_world();
        let buffers = build_commands(&uids);
        let pool = WorkerPool::new("p16-eq", 8).expect("pool");
        let mut world = World::new(&mut level, &mut ticks);
        world.begin_entity_tick();
        let (store_uids, rows, states) = world
            .entities_mut()
            .entities_table_mut()
            .take_states_for_tick();
        assert_eq!(store_uids, uids);
        let results: Vec<RowResult> = rows
            .iter()
            .zip(states)
            .zip(buffers)
            .map(|((&row, state), commands)| {
                let public = &world
                    .entities_mut()
                    .entities_table()
                    .row_at(row)
                    .unwrap()
                    .public;
                let entity = Entity::from_public_ref_and_state(public, state);
                RowResult {
                    entity: Some(entity),
                    commands,
                    removed: false,
                }
            })
            .collect();
        let computed = Computed {
            uids: store_uids,
            rows,
            results,
            deferred_paths: false,
            times: PhaseTimes::default(),
        };
        commit_with_executor(computed, &mut world, &pool);
        world.live_entities()
    };

    assert!(
        serial.iter().any(|entity| !entity.passengers.is_empty()),
        "the mount must take"
    );
    assert_eq!(format!("{bucketed:?}"), format!("{serial:?}"));
}

#[test]
fn caravan_tail_contention_keeps_one_reciprocal_chain() {
    use crate::entity::mob::{
        MobType,
        leash::{LeashDelayed, set_leashed_to},
    };

    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    let spawn = |world: &mut World, kind, x| {
        world.spawn_entity(Entity::by_mob_type(kind, Vec3::new(x, 65.0, 0.5)))
    };
    let holder = spawn(&mut world, MobType::Cow, -1.5);
    let a = spawn(&mut world, MobType::Llama, 0.5);
    let b = spawn(&mut world, MobType::Llama, 4.5);
    let c = spawn(&mut world, MobType::TraderLlama, 8.5);
    let uuid = world.entity(holder).unwrap().uuid;
    world.with_entity_mut(a, &mut |e| {
        set_leashed_to(
            e.kind.mob_mut().unwrap(),
            holder,
            LeashDelayed::Entity(uuid),
        );
    });
    let links = |world: &World, id| {
        world
            .entity(id)
            .unwrap()
            .kind
            .mob()
            .unwrap()
            .equine
            .as_ref()
            .unwrap()
            .caravan
    };
    let blocks = flat_blocks();
    tick_entities_parallel(&blocks, &mut world, &InlineExecutor);
    assert_eq!(links(&world, a).tail, Some(b));
    assert_eq!(links(&world, b).head, Some(a));
    assert_eq!(links(&world, c).head, None);
    for _ in 0..4 {
        tick_entities_parallel(&blocks, &mut world, &InlineExecutor);
    }
    assert_eq!(links(&world, a).head, None);
    assert_eq!(links(&world, a).tail, Some(b));
    assert_eq!(links(&world, b).head, Some(a));
    assert_eq!(links(&world, b).tail, Some(c));
    assert_eq!(links(&world, c).head, Some(b));
    assert_eq!(links(&world, c).tail, None);
    world.remove_entity(b);
    assert_eq!(links(&world, a).tail, None);
    assert_eq!(links(&world, c).head, None);
}

/// 表里一行已经标成 removed（被别的实体或命令丢弃、却还没离表）时，并行驱动下一刻
/// 不能再跑它的 tick：官方 `ServerLevel.tick` 交给 `entityTickList.forEach` 的回调
/// 第一句就是 `if (entity.isRemoved()) return;`，`tickPassenger` 开头也一样。没有骑乘
/// 关系时的单实体路径、骑乘树的根和乘客三条路都守住；落地后这几行离表。改坏确认：
/// 去掉算阶段的 `!me.removed` 守卫，已移除的行 `tick_count` 变成 1，这条失败。
///
/// A row already marked removed (discarded by another entity or a command but
/// still in the table) must not tick again in the parallel driver: vanilla's
/// `entityTickList.forEach` callback starts with `if (entity.isRemoved())
/// return;`, and so does `tickPassenger`. Covers the single-entity path without
/// riders and a riding tree's root and passenger; all of them leave the table on
/// commit.
#[test]
fn removed_rows_are_never_ticked_by_the_parallel_driver() {
    use crate::entity::mob::MobType;

    // 绕开任何会当场摘表的路径，直接留下一行 removed：模拟上一刻落地阶段被丢弃却
    // 还留在表里的实体。
    // Leave a removed row behind directly, bypassing any path that would take it
    // out at once: an entity discarded during last tick's apply phase.
    fn mark_removed(level: &mut TestLevel, uids: &[i32]) {
        let store = level.entities_mut_for_test();
        for &uid in uids {
            let mut row = store.take_row(uid).expect("刚生成的行在表里");
            row.public.removed = true;
            store.insert_row_preserving(row);
        }
    }
    /// 算一刻，返回每个 uid 算完后的 `tick_count`，再落地，返回落地后还在表里的 uid。
    fn run(level: &mut TestLevel, ticks: &mut BlockTicks) -> (Vec<(i32, i32)>, Vec<i32>) {
        World::new(level, ticks).begin_entity_tick();
        let computed = compute(
            &flat_blocks(),
            level.entities_mut_for_test(),
            &InlineExecutor,
        );
        let counts = computed
            .uids()
            .iter()
            .zip(&computed.results)
            .map(|(&uid, result)| (uid, result.entity.as_ref().unwrap().tick_count))
            .collect();
        let mut world = World::new(level, ticks);
        commit(computed, &mut world);
        (counts, world.entity_ids())
    }

    // 没有骑乘关系：走单实体路径。
    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::new();
    let (item, kept) = {
        let mut world = World::new(&mut level, &mut ticks);
        let item = world.spawn_entity(Entity::ground_item(
            Vec3::new(0.5, 70.0, 0.5),
            ItemStack::new(1, 1),
        ));
        let kept = world.spawn_entity(Entity::ground_item(
            Vec3::new(20.5, 70.0, 0.5),
            ItemStack::new(1, 1),
        ));
        (item, kept)
    };
    mark_removed(&mut level, &[item]);
    let (counts, left) = run(&mut level, &mut ticks);
    assert_eq!(
        counts,
        [(item, 0), (kept, 1)],
        "单实体路径不再 tick 已移除的行"
    );
    assert_eq!(left, [kept]);

    // 有骑乘树：一棵树的根已移除，另一棵树的乘客已移除。
    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::new();
    let (vehicle, rider, lone_vehicle, lone_rider) = {
        let mut world = World::new(&mut level, &mut ticks);
        let mut pair = |x: f64| {
            let mut vehicle = world.prepare_entity(Entity::by_mob_type(
                MobType::Spider,
                Vec3::new(x, 64.0, 0.5),
            ));
            let mut rider = world.prepare_entity(Entity::by_mob_type(
                MobType::Skeleton,
                Vec3::new(x, 64.0, 0.5),
            ));
            rider.vehicle = Some(vehicle.id);
            rider.with_mob(|_, mob| mob.no_ai = true);
            vehicle.with_mob(|me, mob| {
                mob.no_ai = true;
                me.passengers.push(rider.id);
            });
            (
                world.add_prepared_entity(vehicle),
                world.add_prepared_entity(rider),
            )
        };
        let (vehicle, rider) = pair(0.5);
        let (lone_vehicle, lone_rider) = pair(40.5);
        (vehicle, rider, lone_vehicle, lone_rider)
    };
    mark_removed(&mut level, &[vehicle, lone_rider]);
    let (counts, left) = run(&mut level, &mut ticks);
    let count = |uid| counts.iter().find(|(id, _)| *id == uid).unwrap().1;
    assert_eq!(count(vehicle), 0, "骑乘树的根已移除时不 tick");
    assert_eq!(count(lone_rider), 0, "骑乘树里已移除的乘客不 tick");
    assert_eq!(count(lone_vehicle), 1);
    assert!(!left.contains(&vehicle) && !left.contains(&lone_rider));
    assert!(left.contains(&rider) && left.contains(&lone_vehicle));
}

/// 物品合并把 uid 更小的那一堆并掉（`ItemEntity.merge` 里 `from.discard()`）：官方当场
/// 从查询、追踪里摘掉它，这一刻结束时它已经不在世界里。精确驱动以前把它带着 removed
/// 放回表，要到下一刻轮到它才离表；并行驱动在落地阶段并掉它，同样多留一刻。两种驱动
/// 现在都在这一刻结束前让它离表，留下的那一堆数量相同。改坏确认：`with_mut` 不当场
/// 离表时，两种驱动下被并掉的那一堆都还在表里，这条失败。
///
/// An item merge that swallows the stack with the smaller uid (`from.discard()`
/// in `ItemEntity.merge`): vanilla takes it out of queries and tracking at once, so
/// it is gone by the end of the tick. Both drivers now drop it before the tick
/// ends, and the surviving stack has the same count.
#[test]
fn a_merged_away_item_leaves_the_table_in_the_same_tick_in_both_drivers() {
    // 两堆静止的同种物品：小 uid 那堆 1 个、这一刻不到合并周期；大 uid 那堆 2 个、
    // 这一刻正好到合并周期，把小的并进来。
    // Two resting stacks of one item: the smaller uid holds 1 and is off its merge
    // cadence this tick; the larger uid holds 2, merges this tick and swallows it.
    fn setup(level: &mut TestLevel, ticks: &mut BlockTicks) -> (i32, i32) {
        let mut world = World::new(level, ticks);
        let mut rest = |count: i32, tick_count: i32| {
            let uid = world.spawn_entity(Entity::ground_item(
                Vec3::new(0.5, 65.0, 0.5),
                ItemStack::new(1, count),
            ));
            world.with_entity_mut(uid, &mut |entity| {
                entity.delta = Vec3::default();
                entity.on_ground = true;
                entity.tick_count = tick_count;
                if let Some(item) = entity.ground_mut() {
                    item.pickup_delay = 0;
                }
            });
            uid
        };
        (rest(1, 0), rest(2, 39))
    }
    let check = |world: &World, small: i32, large: i32, driver: &str| {
        assert!(
            world.entity(small).is_none(),
            "{driver}：被并掉的那一堆当场离表"
        );
        assert!(!world.entity_ids().contains(&small), "{driver}");
        let survivor = world.entity(large).expect("留下的那一堆");
        assert_eq!(survivor.ground().unwrap().stack.count, 3, "{driver}");
    };

    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::new();
    let (small, large) = setup(&mut level, &mut ticks);
    let mut world = World::new(&mut level, &mut ticks);
    world.tick_entities();
    check(&world, small, large, "精确驱动");

    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::new();
    let (small, large) = setup(&mut level, &mut ticks);
    let mut world = World::new(&mut level, &mut ticks);
    tick_entities_parallel(&flat_blocks(), &mut world, &InlineExecutor);
    check(&world, small, large, "并行驱动");
}

/// 坐在船上的僵尸死透（`LivingEntity.tickDeath` 第 20 刻 `remove(KILLED)`）：`setRemoved` →
/// `stopRiding` → `removeVehicle` 从僵尸自己发一次 `ENTITY_DISMOUNT`，坐标是船这一刻的位置。
/// 精确驱动（`ride_tick_passengers` → `depart_taken_entity`）和并行驱动（落地时拿掉算阶段
/// 离场的行）一样。改坏确认：去掉 `depart_taken_entity` 或并行落地里的那次补发，对应的
/// 驱动这条失败。
///
/// A zombie dying in a boat (`LivingEntity.tickDeath` removes it on tick 20): `setRemoved` →
/// `stopRiding` → `removeVehicle` posts one `ENTITY_DISMOUNT` from the zombie at the boat's
/// current position, the same in the precise drive (`ride_tick_passengers` →
/// `depart_taken_entity`) and the parallel drive (dropping rows that left during compute).
#[test]
fn a_passenger_dying_in_a_boat_posts_its_own_dismount_in_both_drivers() {
    use crate::{entity::mob::MobType, game_event::GameEvent, level::LevelTables};

    fn setup(level: &mut TestLevel) -> (i32, i32) {
        for x in 0..=8 {
            for z in -2..=2 {
                level.set(
                    mc_bamboo_core::BlockPos::new(x, 64, z),
                    BlockState(mc_bamboo_data::blocks::STONE),
                );
            }
        }
        LevelTables::game_event_listeners_mut(level)
            .expect("测试世界有监听表")
            .observed = Some(Vec::new());
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        let at = Vec3::new(4.5, 65.0, 0.5);
        let boat = world.spawn_entity(Entity::boat(
            mc_bamboo_data::registries::entity_type::OAK_BOAT,
            at,
        ));
        let zombie = world.spawn_entity(Entity::by_mob_type(MobType::Zombie, at));
        world.with_entity_mut(zombie, &mut |entity| {
            if let Some(mob) = entity.kind.mob_mut() {
                mob.no_ai = true;
                mob.health = 0.0;
                mob.death_time = 19;
            }
        });
        assert!(world.start_riding_with_limit(zombie, boat, 2));
        (boat, zombie)
    }
    fn dismounts(level: &mut TestLevel) -> Vec<(Option<i32>, Vec3)> {
        LevelTables::game_event_listeners_mut(level)
            .expect("测试世界有监听表")
            .observed
            .take()
            .unwrap_or_default()
            .into_iter()
            .filter(|(event, _, _)| *event == GameEvent::EntityDismount)
            .map(|(_, at, context)| (context.source_entity, at))
            .collect()
    }

    let mut ticks = BlockTicks::new();
    let mut precise = TestLevel::new();
    let (boat, zombie) = setup(&mut precise);
    World::new(&mut precise, &mut ticks).tick_entities();
    let live = World::new(&mut precise, &mut ticks).live_entities();
    assert!(live.iter().all(|entity| entity.id != zombie), "{live:?}");
    let boat_at = live
        .iter()
        .find(|entity| entity.id == boat)
        .expect("船")
        .position;
    assert_eq!(
        dismounts(&mut precise),
        [(Some(zombie), boat_at)],
        "precise"
    );

    for threads in [1, 2] {
        let executor = WorkerPool::new("dismount", threads).expect("起实体线程池");
        let mut level = TestLevel::new();
        let (boat, zombie) = setup(&mut level);
        {
            let mut world = World::new(&mut level, &mut ticks);
            tick_entities_parallel(&flat_blocks(), &mut world, &executor);
        }
        let live = World::new(&mut level, &mut ticks).live_entities();
        assert!(live.iter().all(|entity| entity.id != zombie), "{live:?}");
        let parallel_at = live
            .iter()
            .find(|entity| entity.id == boat)
            .expect("船")
            .position;
        assert_eq!(parallel_at, boat_at, "threads {threads}");
        assert_eq!(
            dismounts(&mut level),
            [(Some(zombie), boat_at)],
            "threads {threads}"
        );
    }
}

/// 骑着骷髅的蜘蛛死透：`setRemoved` 让骷髅 `stopRiding`，骷髅从自己发一次 `ENTITY_DISMOUNT`，
/// 坐标是蜘蛛的。精确驱动走 `eject_passengers_of`，并行驱动在落地拿掉蜘蛛那一行时补发，两边
/// 一样。改坏确认：去掉并行落地里的乘客那一段，`threads` 两档都失败。
///
/// A spider carrying a skeleton dies: `setRemoved` makes the skeleton `stopRiding`, and the
/// skeleton posts one `ENTITY_DISMOUNT` at the spider's position. The precise drive does it in
/// `eject_passengers_of`, the parallel drive when its commit drops the spider's row; both agree.
#[test]
fn a_vehicle_dying_under_a_rider_posts_the_riders_dismount_in_both_drivers() {
    use crate::{entity::mob::MobType, game_event::GameEvent, level::LevelTables};

    fn setup(level: &mut TestLevel) -> (i32, i32) {
        for x in 0..=8 {
            for z in -2..=2 {
                level.set(
                    mc_bamboo_core::BlockPos::new(x, 64, z),
                    BlockState(mc_bamboo_data::blocks::STONE),
                );
            }
        }
        LevelTables::game_event_listeners_mut(level)
            .expect("测试世界有监听表")
            .observed = Some(Vec::new());
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        let at = Vec3::new(4.5, 65.0, 0.5);
        let spider = world.spawn_entity(Entity::by_mob_type(MobType::Spider, at));
        let skeleton = world.spawn_entity(Entity::by_mob_type(MobType::Skeleton, at));
        for (uid, dying) in [(spider, true), (skeleton, false)] {
            world.with_entity_mut(uid, &mut |entity| {
                if let Some(mob) = entity.kind.mob_mut() {
                    mob.no_ai = true;
                    if dying {
                        mob.health = 0.0;
                        mob.death_time = 19;
                    }
                }
            });
        }
        assert!(world.start_riding(skeleton, spider));
        (spider, skeleton)
    }
    fn dismounts(level: &mut TestLevel) -> Vec<(Option<i32>, Vec3)> {
        LevelTables::game_event_listeners_mut(level)
            .expect("测试世界有监听表")
            .observed
            .take()
            .unwrap_or_default()
            .into_iter()
            .filter(|(event, _, _)| *event == GameEvent::EntityDismount)
            .map(|(_, at, context)| (context.source_entity, at))
            .collect()
    }

    let mut ticks = BlockTicks::new();
    let mut precise = TestLevel::new();
    let (spider, skeleton) = setup(&mut precise);
    let spider_at = World::new(&mut precise, &mut ticks)
        .entity(spider)
        .expect("蜘蛛")
        .position;
    World::new(&mut precise, &mut ticks).tick_entities();
    let live = World::new(&mut precise, &mut ticks).live_entities();
    assert!(live.iter().all(|entity| entity.id != spider), "{live:?}");
    let expected = [(Some(skeleton), spider_at)];
    assert_eq!(dismounts(&mut precise), expected, "precise");

    for threads in [1, 2] {
        let executor = WorkerPool::new("dismount", threads).expect("起实体线程池");
        let mut level = TestLevel::new();
        setup(&mut level);
        {
            let mut world = World::new(&mut level, &mut ticks);
            tick_entities_parallel(&flat_blocks(), &mut world, &executor);
        }
        let live = World::new(&mut level, &mut ticks).live_entities();
        assert!(live.iter().all(|entity| entity.id != spider), "{live:?}");
        assert_eq!(dismounts(&mut level), expected, "threads {threads}");
    }
}

#[test]
fn piercing_arrow_uses_the_moved_target_for_the_first_and_following_segments() {
    use crate::entity::{EntityKind, mob::MobType};
    for parallel in [false, true] {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let targets = [2.0, 3.5, 5.5].map(|x| {
            let mut target = Entity::by_mob_type(MobType::Cow, Vec3::new(x, 65.0, 0.5));
            target.with_mob(|_, mob| mob.no_ai = x != 2.0);
            if x == 2.0 {
                target.delta = Vec3::new(0.0, 0.0, 2.0);
            }
            world.spawn_entity(target)
        });
        let mut arrow = Entity::arrow(Vec3::new(0.5, 66.0, 0.5));
        if let EntityKind::Arrow(data) = &mut arrow.kind {
            data.pierce = 1;
            data.base_damage = 0.5;
        }
        arrow.shoot_arrow(Vec3::new(1.0, 0.0, 0.0), 6.0, 0.0);
        world.spawn_entity(arrow);
        if parallel {
            tick_entities_parallel(&flat_blocks(), &mut world, &InlineExecutor);
        } else {
            world.tick_entities();
        }
        let moved = world.entity(targets[0]).unwrap().position;
        assert!(moved.z > 2.0, "{moved:?}, parallel={parallel}");
        let health = targets.map(|id| world.entity(id).unwrap().kind.mob().unwrap().health);
        assert_eq!(health, [10.0, 7.0, 7.0], "parallel={parallel}");
    }
}

#[test]
fn boat_leash_rotates_with_a_ghast_holder_only() {
    use crate::entity::mob::{MobType, leash};
    use mc_bamboo_data::registries::entity_type::OAK_BOAT;

    fn trace(parallel: bool, happy: bool, yaw: f32) -> Vec<Vec3> {
        let mut level = TestLevel::new();
        // 只让船跑刻，牵引者停在相邻区块，避免自身转向。
        // Keep the holder in a frozen adjacent chunk so its yaw cannot change.
        let frozen = ChunkPos::new(1, 0);
        level.set_frozen(frozen, true);
        let blocks = SourceView::new(GatedSource {
            floor_y: 64,
            frozen,
        });
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let at = Vec3::new(16.5, 75.0, 0.5);
        let mut holder = if happy {
            Entity::by_mob_type(MobType::HappyGhast, at)
        } else {
            Entity::boat(OAK_BOAT, at)
        };
        holder.with_mob(|_, mob| mob.no_ai = true);
        let id = world.spawn_entity(holder);
        world.with_entity_mut(id, &mut |entity| entity.y_rot = yaw);
        let uuid = world.entity(id).unwrap().uuid;
        let mut boat = Entity::boat(OAK_BOAT, Vec3::new(8.5, 75.0, 0.5));
        boat.with_leashable(|_, b| leash::set_leashed_to(b, id, leash::LeashDelayed::Entity(uuid)));
        let uid = world.spawn_entity(boat);
        let mut steps = Vec::new();
        for _ in 0..4 {
            if parallel {
                tick_entities_parallel(&blocks, &mut world, &InlineExecutor);
            } else {
                world.tick_entities();
            }
            let row = world.entity(uid).unwrap();
            assert!(row.delta.x > 0.0);
            steps.push(row.delta);
            if happy {
                let holder = world.entity(id).unwrap();
                assert_eq!(holder.kind.mob().unwrap().happy_ghast.leash_holder_time, 5);
            }
        }
        steps
    }
    for parallel in [false, true] {
        assert_eq!(trace(parallel, false, 0.0), trace(parallel, false, 45.0));
        assert_ne!(trace(parallel, true, 0.0), trace(parallel, true, 45.0));
    }
}

#[test]
fn hanging_bat_keeps_the_old_box_until_its_next_move() {
    use crate::entity::mob::MobType;
    for parallel in [false, true] {
        let mut level = TestLevel::new();
        level.set(
            mc_bamboo_core::BlockPos::new(0, 68, 0),
            BlockState(mc_bamboo_data::blocks::STONE),
        );
        let ceiling = SourceView::new(FlatSource {
            floor_y: 68,
            facts: ViewFacts::default(),
        });
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let start = Vec3::new(0.5, 67.0, 0.5);
        let mut bat = Entity::by_mob_type(MobType::Bat, start);
        bat.with_mob(|_, mob| mob.no_ai = true);
        let uid = world.spawn_entity(bat);
        for tick in 0..3 {
            if tick == 2 {
                world.with_entity_mut(uid, &mut |e| e.kind.mob_mut().unwrap().no_ai = false);
            }
            if parallel {
                tick_entities_parallel(&ceiling, &mut world, &InlineExecutor);
            } else {
                world.tick_entities();
            }
            let bat = world.entity(uid).unwrap();
            let height = f64::from(bat.dimensions.1);
            assert_eq!(bat.position.y, 68.0 - height);
            let y = if tick < 2 { start.y } else { bat.position.y };
            assert_eq!(bat.bounding_box().min_y, y);
            assert_eq!(
                world
                    .level()
                    .entity_public(uid)
                    .unwrap()
                    .bounding_box()
                    .min_y,
                y
            );
            assert_eq!(bat.make_bounding_box_at(bat.position).min_y, bat.position.y);
        }
    }
}

#[test]
fn trader_llama_checks_the_remaining_lead_after_base_tick() {
    use crate::entity::mob::{MobType, leash};
    for parallel in [false, true] {
        for (holder_kind, distance, tame, separate, expected) in [
            (MobType::WanderingTrader, 3.0, false, false, 122),
            (MobType::WanderingTrader, 49.0, false, false, 6),
            (MobType::WanderingTrader, 49.0, false, true, 6),
            (MobType::Cow, 3.0, false, false, 7),
            (MobType::Cow, 49.0, true, false, 7),
        ] {
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let mut llama = Entity::by_mob_type(MobType::TraderLlama, Vec3::new(0.5, 65.0, 0.5));
            llama.with_mob(|_, mob| {
                mob.no_ai = true;
                mob.trader_llama.despawn_delay = 7;
                mob.equine.as_mut().unwrap().tame = tame;
            });
            let uid = world.spawn_entity(llama);
            let mut holder = Entity::by_mob_type(holder_kind, Vec3::new(0.5 + distance, 65.0, 0.5));
            holder.with_mob(|_, mob| {
                mob.no_ai = true;
                mob.wandering_trader.despawn_delay = 123;
            });
            let id = world.spawn_entity(holder);
            let uuid = world.entity(id).unwrap().uuid;
            world.with_entity_mut(uid, &mut |e| {
                e.with_mob(|_, mob| {
                    leash::set_leashed_to(mob, id, leash::LeashDelayed::Entity(uuid))
                });
            });
            let _remote = separate.then(|| {
                world
                    .level_mut()
                    .entities_table_mut()
                    .split_off(&[ChunkPos::new(3, 0)].into(), 7)
                    .unwrap()
            });
            if parallel {
                tick_entities_parallel(&flat_blocks(), &mut world, &InlineExecutor);
            } else {
                world.tick_entities();
            }
            let llama = world.entity(uid).unwrap();
            let mob = llama.kind.mob().unwrap();
            assert_eq!(leash::is_leashed(mob), distance < 12.0);
            assert_eq!(
                mob.trader_llama.despawn_delay, expected,
                "{parallel} {holder_kind:?} {distance} {separate}"
            );
        }
    }
}

/// 船上的狐狸吃下紫颂果，在自己的 tick 里 `stopRiding` 后随机传送：`rideTick` 末尾的
/// `isPassenger()` 为假，不再按船定位；船的名单落地时摘掉它。两个驱动结果一样。
///
/// A fox in a boat eats a chorus fruit, stops riding in its own tick and teleports: the
/// trailing `isPassenger()` of `rideTick` is false, so it is not positioned at the boat, and
/// the boat's list drops it when the command lands. Both drivers agree.
#[test]
fn a_rider_teleporting_off_in_its_tick_is_not_pulled_back() {
    use crate::entity::mob::MobType;
    use mc_bamboo_protocol::packet::play::EquipmentSlot;

    fn setup(level: &mut TestLevel) -> (i32, i32) {
        for x in -12..=12 {
            for z in -12..=12 {
                level.set(
                    mc_bamboo_core::BlockPos::new(x, 64, z),
                    BlockState(mc_bamboo_data::blocks::STONE),
                );
            }
        }
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        let at = Vec3::new(0.5, 65.0, 0.5);
        let boat = world.spawn_entity(Entity::boat(
            mc_bamboo_data::registries::entity_type::OAK_BOAT,
            at,
        ));
        let fox = world.spawn_entity(Entity::by_mob_type(MobType::Fox, at));
        world.with_entity_mut(fox, &mut |entity| {
            entity.on_ground = true;
            if let Some(mob) = entity.kind.mob_mut() {
                mob.fox.ticks_since_eaten = 600;
                mob.equipment.set(
                    EquipmentSlot::MainHand,
                    ItemStack::new(mc_bamboo_data::items::CHORUS_FRUIT, 1),
                );
            }
        });
        assert!(world.start_riding(fox, boat));
        (boat, fox)
    }
    fn outcome(level: &mut TestLevel, boat: i32, fox: i32) -> (Vec<i32>, Option<i32>, Vec3) {
        let mut ticks = BlockTicks::new();
        let world = World::new(level, &mut ticks);
        let passengers = world.entity(boat).expect("船").passengers.to_vec();
        let fox = world.entity(fox).expect("狐狸");
        (passengers, fox.vehicle, fox.position)
    }

    let mut ticks = BlockTicks::new();
    let mut precise = TestLevel::new();
    let (boat, fox) = setup(&mut precise);
    World::new(&mut precise, &mut ticks).tick_entities();
    let expected = outcome(&mut precise, boat, fox);
    assert!(expected.0.is_empty(), "{expected:?}");
    assert_eq!(expected.1, None);
    let boat_at = World::new(&mut precise, &mut ticks)
        .entity(boat)
        .expect("船")
        .position;
    assert_ne!(expected.2, boat_at, "传送走了");

    for threads in [1, 2] {
        let executor = WorkerPool::new("chorus", threads).expect("起实体线程池");
        let mut level = TestLevel::new();
        setup(&mut level);
        {
            let mut world = World::new(&mut level, &mut ticks);
            tick_entities_parallel(&flat_blocks(), &mut world, &executor);
        }
        assert_eq!(
            outcome(&mut level, boat, fox),
            expected,
            "threads {threads}"
        );
    }
}

#[test]
fn a_locked_mailbox_never_stalls_the_dispatcher() {
    let pool = WorkerPool::new("preempted", 2).unwrap();
    let held = pool.workers[0].slot.lock();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut counts = [0; 8];
            pool.run(
                counts
                    .iter_mut()
                    .map(|n| Box::new(move || *n += 1) as Box<dyn FnOnce() + Send + '_>)
                    .collect(),
            );
            tx.send(counts).unwrap();
        });
        let result = rx.recv_timeout(std::time::Duration::from_secs(3));
        drop(held);
        assert_eq!(result.unwrap(), [1; 8]);
    });
}

#[test]
fn only_light_entity_work_stays_local() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountDispatches(AtomicUsize);
    impl Executor for CountDispatches {
        fn parallelism(&self) -> usize {
            7
        }

        fn run<'a>(&self, jobs: Vec<Box<dyn FnOnce() + Send + 'a>>) {
            self.0.fetch_add(1, Ordering::Relaxed);
            InlineExecutor.run(jobs);
        }
    }

    let dispatches = |count: usize, mobs: bool, first_tick: bool| {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        for index in 0..count {
            let pos = Vec3::new(8.0 * index as f64, 65.0, 0.5);
            let mut entity = if mobs {
                Entity::cow(pos)
            } else {
                Entity::ground_item(pos, ItemStack::new(1, 1))
            };
            entity.first_tick = first_tick;
            world.spawn_entity(entity);
        }
        let executor = CountDispatches(AtomicUsize::new(0));
        let result = compute(&flat_blocks(), level.entities_mut_for_test(), &executor);
        assert_eq!(result.uids().len(), count);
        executor.0.load(Ordering::Relaxed)
    };
    assert_eq!(dispatches(16, false, true), 0);
    assert_eq!(dispatches(16, true, false), 1);
    assert_eq!(dispatches(8, true, false), 0);
    assert_eq!(dispatches(8, true, true), 1);
    assert_eq!(dispatches(64, false, false), 1);
}

/// 两条船同一刻压着同一头牛：精确驱动按 uid 升序 tick，先轮到的船 A 把牛拉上去，后轮到的
/// 船 B 看到牛已经在骑，两个座位给身边另外三头牛里的前两头。并行驱动两条船都按刻初快照
/// 挑中这头牛，落地时按 uid 升序复核：A 先落地上船，B 落地发现牛已在骑，撤回并改为推挤，
/// 再由本来因满员落选的牛补上座位，第三头仍因满员只被推挤。1、2、4、7 线程的骑乘关系都和
/// 精确驱动一致，也没有一头牛同时挂在两条船的乘客表里。改坏确认：落地不复核对方是否在骑、
/// 不复核座位、落选的牛不补位，这条都失败。
///
/// Two boats touch the same cow in one tick. The precise driver ticks by ascending uid: boat
/// A goes first and takes the cow, boat B then sees it riding and seats the first two of the
/// three other cows next to it. On the parallel driver both boats pick the cow from the
/// tick-start snapshot; landing in uid order, A boards it, B finds it riding, withdraws and
/// pushes instead, a cow left out for lack of seats takes the free one and the third is
/// still only pushed. Riding at 1, 2, 4 and 7 threads matches the precise driver and no cow
/// is on two passenger lists.
#[test]
fn contested_boarding_follows_the_precise_tick_order() {
    use crate::entity::mob::MobType;

    fn setup(level: &mut TestLevel) -> [i32; 6] {
        for x in -4..=4 {
            for z in -4..=4 {
                level.set(
                    mc_bamboo_core::BlockPos::new(x, 64, z),
                    BlockState(mc_bamboo_data::blocks::STONE),
                );
            }
        }
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        let boat = |world: &mut World, x| {
            world.spawn_entity(Entity::boat(
                mc_bamboo_data::registries::entity_type::OAK_BOAT,
                Vec3::new(x, 65.0, 0.5),
            ))
        };
        let cow = |world: &mut World, x, z| {
            let id = world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(x, 65.0, z)));
            world.with_entity_mut(id, &mut |entity| {
                if let Some(mob) = entity.kind.mob_mut() {
                    mob.no_ai = true;
                }
            });
            id
        };
        let a = boat(&mut world, -0.1);
        let b = boat(&mut world, 1.1);
        // 两条船都够得着的牛，和只有 B 够得着的三头。 / One cow both boats reach, three only B reaches.
        let shared = cow(&mut world, 0.5, 0.5);
        let left = cow(&mut world, 2.2, -0.1);
        let middle = cow(&mut world, 2.2, 0.5);
        let right = cow(&mut world, 2.2, 1.1);
        [a, b, shared, left, middle, right]
    }
    fn riding(entities: &[Entity]) -> Vec<(i32, Option<i32>, Vec<i32>)> {
        entities
            .iter()
            .map(|me| (me.id, me.vehicle, me.passengers.iter().copied().collect()))
            .collect()
    }

    let mut precise_level = TestLevel::new();
    let [a, b, shared, left, middle, right] = setup(&mut precise_level);
    let mut ticks = BlockTicks::new();
    World::new(&mut precise_level, &mut ticks).tick_entities();
    let precise = riding(&World::new(&mut precise_level, &mut ticks).live_entities());
    let of = |id| precise.iter().find(|row| row.0 == id).unwrap().clone();
    assert_eq!(of(shared).1, Some(a), "{precise:?}");
    assert_eq!(of(a).2, [shared], "{precise:?}");
    let taken = of(b).2;
    assert_eq!(taken.len(), 2, "{precise:?}");
    assert!(
        taken.iter().all(|id| [left, middle, right].contains(id)),
        "{precise:?}"
    );
    for threads in [1, 2, 4, 7] {
        let executor = WorkerPool::new("boarding", threads).expect("起实体线程池");
        let mut level = TestLevel::new();
        setup(&mut level);
        let blocks = flat_blocks();
        let mut world = World::new(&mut level, &mut ticks);
        tick_entities_parallel(&blocks, &mut world, &executor);
        let parallel = riding(&world.live_entities());
        assert_eq!(parallel, precise, "threads={threads}");
    }
}

/// 两头互为伴侣的牛同一刻攒满繁殖时间。精确驱动按 uid 升序 tick：先轮到的那头生小牛、当场
/// 清掉伴侣的恋爱，伴侣随后 `canContinueToUse` 失败，只生一只。并行驱动两头都按刻初快照
/// 生了一次；落地按 uid 升序，先落地的那次生，后落地的发现双方本刻已经繁殖过，撤回。两种
/// 驱动和 1、2、4、7 线程都只多出一头小牛。
///
/// Two cows courting each other finish their breeding time in the same tick. The precise
/// driver ticks by ascending uid: the first cow breeds and clears its partner's love at
/// once, so the partner's `canContinueToUse` fails and one calf is born. On the parallel
/// driver both bred from the tick-start snapshot; landing in uid order, the first breeds and
/// the second finds the pair already bred this tick and withdraws. Every driver and thread
/// count ends with one calf.
#[test]
fn mutual_breeding_produces_one_calf_in_both_drivers() {
    use crate::entity::mob::MobType;

    fn setup(level: &mut TestLevel) {
        for x in -8..=8 {
            for z in -8..=8 {
                level.set(
                    mc_bamboo_core::BlockPos::new(x, 64, z),
                    BlockState(mc_bamboo_data::blocks::STONE),
                );
            }
        }
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        for x in [-0.5, 1.5] {
            // 中间隔一只不动的蝙蝠，两头牛的 uid 同奇偶，目标隔刻跑在同一拍上。
            // A still bat between them gives both cows uids of the same parity, so their
            // every-other-tick goals run on the same tick.
            if x > 0.0 {
                let bat = world
                    .spawn_entity(Entity::by_mob_type(MobType::Bat, Vec3::new(6.5, 66.0, 6.5)));
                world.with_entity_mut(bat, &mut |entity| {
                    entity.with_mob(|_, mob| mob.no_ai = true);
                });
            }
            let id = world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(x, 65.0, 0.5)));
            world.with_entity_mut(id, &mut |entity| {
                entity.with_mob(|_, mob| mob.in_love = 600);
            });
        }
    }
    fn calves(entities: &[Entity]) -> usize {
        entities
            .iter()
            .filter(|me| {
                me.kind
                    .mob()
                    .is_some_and(|mob| mob.mob_type == MobType::Cow && mob.age < 0)
            })
            .count()
    }

    let mut precise_level = TestLevel::new();
    setup(&mut precise_level);
    let mut ticks = BlockTicks::new();
    for _ in 0..80 {
        World::new(&mut precise_level, &mut ticks).tick_entities();
    }
    let precise = World::new(&mut precise_level, &mut ticks).live_entities();
    assert_eq!(calves(&precise), 1, "precise");
    for threads in [1, 2, 4, 7] {
        let executor = WorkerPool::new("breeding", threads).expect("起实体线程池");
        let mut level = TestLevel::new();
        setup(&mut level);
        let blocks = flat_blocks();
        for _ in 0..80 {
            let mut world = World::new(&mut level, &mut ticks);
            tick_entities_parallel(&blocks, &mut world, &executor);
        }
        let parallel = World::new(&mut level, &mut ticks).live_entities();
        assert_eq!(calves(&parallel), 1, "threads={threads}");
    }
}

/// 受了伤的村民各困在一格深坑里，都刚睡过，第 100 刻 `VillagerPanicTrigger` 一起
/// `spawnGolemIfNeeded(3)`。精确驱动按 uid 升序 tick：第一只召出铁傀儡、当场给范围内的村民
/// 记上 `GOLEM_DETECTED_RECENTLY`，它们不再想召唤，后 tick 的村民也不再算它们的票。并行驱动
/// 都按刻初快照凑票；落地按 uid 升序，被告知的召唤者撤回，扣掉被告知的投票者后票数不够的也
/// 撤回。第一组三只挨在一起；第二组最右的那只不在第一只的范围里，只靠中间那只凑够三票。两种
/// 驱动和 1、2、4、7 线程都只出一只铁傀儡。
///
/// Hurt villagers, each in its own pit and all recently slept, run
/// `spawnGolemIfNeeded(3)` together from `VillagerPanicTrigger` at tick 100. The precise
/// driver ticks by ascending uid: the first summons a golem and marks
/// `GOLEM_DETECTED_RECENTLY` on the villagers in range at once, so they no longer want one
/// and later villagers no longer count their votes. On the parallel driver every villager
/// counts from the tick-start snapshot; landing in uid order, a told summoner withdraws, and
/// so does one whose votes fall short once told voters are dropped. The first group stands
/// together; in the second the rightmost villager is out of the first one's range and
/// reaches three votes only through the middle one. Every driver and thread count ends with
/// one golem.
#[test]
fn panicking_villagers_summon_one_golem_in_both_drivers() {
    use crate::entity::mob::brain::memory::{MemoryType, MemoryValue};
    use crate::entity::mob::{DamageKind, DamageSource, MobType};
    use mc_bamboo_core::BlockPos;

    fn solid(cells: &[i32], pos: BlockPos) -> bool {
        pos.y == 64
            || ((pos.y == 65 || pos.y == 66)
                && pos.z.abs() <= 1
                && cells
                    .iter()
                    .any(|&x| (pos.x - x).abs() <= 1 && (pos.x, pos.z) != (x, 0)))
    }
    struct PitSource {
        cells: &'static [i32],
        facts: ViewFacts,
    }
    impl crate::entity::view::BlockSource for PitSource {
        fn block_state(&self, pos: BlockPos) -> BlockState {
            if solid(self.cells, pos) {
                BlockState(mc_bamboo_data::blocks::STONE)
            } else {
                BlockState::AIR
            }
        }

        fn facts(&self) -> ViewFacts {
            self.facts
        }
    }
    fn setup(level: &mut TestLevel, cells: &[i32]) -> Vec<crate::entity::EntityUid> {
        for x in -32..=32 {
            for z in -12..=12 {
                for y in 64..=66 {
                    let pos = BlockPos::new(x, y, z);
                    if solid(cells, pos) {
                        level.set(pos, BlockState(mc_bamboo_data::blocks::STONE));
                    }
                }
            }
        }
        let mut ticks = BlockTicks::new();
        let mut villagers = Vec::new();
        for &x in cells {
            let mut entity =
                Entity::by_mob_type(MobType::Villager, Vec3::new(f64::from(x) + 0.5, 65.0, 0.5));
            {
                let world = World::new(level, &mut ticks);
                entity.with_mob(|_, mob| {
                    crate::entity::mob::villager_ai::register_brain_goals(mob, &world, 0);
                    if let Some(brain) = mob.brain.as_mut() {
                        brain
                            .memories
                            .set(MemoryType::LastSlept, MemoryValue::Long(0));
                    }
                });
            }
            villagers.push(World::new(level, &mut ticks).spawn_entity(entity));
        }
        villagers
    }
    fn hurt(world: &mut World<'_>, villagers: &[crate::entity::EntityUid], now: i64) {
        for &uid in villagers {
            world.with_entity_mut(uid, &mut |entity| {
                entity.with_mob(|_, mob| {
                    mob.last_damage_source = Some(DamageSource::environment(DamageKind::Generic));
                    mob.last_damage_stamp = now;
                });
            });
        }
    }
    /// 铁傀儡数和每只村民有没有 `GOLEM_DETECTED_RECENTLY`。
    /// The golem count and whether each villager holds `GOLEM_DETECTED_RECENTLY`.
    fn outcome(entities: &[Entity]) -> (usize, Vec<bool>) {
        let golems = entities
            .iter()
            .filter(|me| {
                me.kind
                    .mob()
                    .is_some_and(|mob| mob.mob_type == MobType::IronGolem)
            })
            .count();
        let told = entities
            .iter()
            .filter_map(|me| me.kind.mob())
            .filter(|mob| mob.mob_type == MobType::Villager)
            .map(|mob| {
                mob.brain
                    .as_ref()
                    .is_some_and(|brain| brain.memories.has(MemoryType::GolemDetectedRecently))
            })
            .collect();
        (golems, told)
    }

    for cells in [&[-3, 0, 3][..], &[-6, -2, 3, 12, 14][..]] {
        let mut precise_level = TestLevel::new();
        let villagers = setup(&mut precise_level, cells);
        let mut ticks = BlockTicks::new();
        for now in 1..=160 {
            ticks.set_time(now);
            let mut world = World::new(&mut precise_level, &mut ticks);
            hurt(&mut world, &villagers, now);
            world.tick_entities();
        }
        let precise = outcome(&World::new(&mut precise_level, &mut ticks).live_entities());
        assert_eq!(precise.0, 1, "precise {cells:?}");
        for threads in [1, 2, 4, 7] {
            let executor = WorkerPool::new("golem", threads).expect("起实体线程池");
            let mut level = TestLevel::new();
            let villagers = setup(&mut level, cells);
            let mut facts = ViewFacts::default();
            for now in 1..=160 {
                ticks.set_time(now);
                facts.game_time = now;
                let blocks = SourceView::new(PitSource { cells, facts });
                let mut world = World::new(&mut level, &mut ticks);
                hurt(&mut world, &villagers, now);
                tick_entities_parallel(&blocks, &mut world, &executor);
            }
            let parallel = outcome(&World::new(&mut level, &mut ticks).live_entities());
            assert_eq!(parallel, precise, "threads={threads} {cells:?}");
        }
    }
}

/// 两只村民身边只有一张空床，`AcquirePoi(HOME)` 同一刻开跑。精确驱动按 uid 升序 tick：第一只
/// 寻路到床、扣掉床的那张票并记下 `HOME`，第二只按 `HAS_SPACE` 找不到空床。并行驱动两只都按
/// 刻初快照看到空床、都记下 `HOME`；落地按 uid 升序，后落地的扣票失败，撤回自己的 `HOME` 和
/// 高兴粒子。两种驱动和 1、2、4、7 线程都只有一只认这张床。
///
/// Two villagers share one free bed and run `AcquirePoi(HOME)` on the same tick. The precise
/// driver ticks by ascending uid: the first paths to the bed, takes its ticket and records
/// `HOME`, and the second finds no bed with `HAS_SPACE`. On the parallel driver both see the
/// free bed in the tick-start snapshot and record `HOME`; landing in uid order, the later
/// take fails and withdraws its `HOME` and the happy particles. Every driver and thread count
/// ends with one villager owning the bed.
#[test]
fn two_villagers_claim_one_bed_in_both_drivers() {
    use crate::entity::mob::MobType;
    use crate::entity::mob::brain::memory::MemoryType;
    use crate::state::{BED_PART, BedPart, HORIZONTAL_FACING, OCCUPIED};
    use mc_bamboo_core::{BlockPos, Direction};
    use mc_bamboo_world::poi::{Occupancy, PoiStore};

    const HEAD: BlockPos = BlockPos::new(2, 65, 0);
    const FOOT: BlockPos = BlockPos::new(2, 65, 1);
    fn block(pos: BlockPos) -> BlockState {
        let part = if pos == HEAD {
            BedPart::Head
        } else if pos == FOOT {
            BedPart::Foot
        } else if pos.y == 64 {
            return BlockState(mc_bamboo_data::blocks::STONE);
        } else {
            return BlockState::AIR;
        };
        BlockState(mc_bamboo_data::blocks::RED_BED)
            .with(HORIZONTAL_FACING, Direction::North)
            .with(BED_PART, part)
            .with(OCCUPIED, false)
    }
    fn occupancy(raw: u8) -> Option<Occupancy> {
        match raw {
            0 => Some(Occupancy::HasSpace),
            1 => Some(Occupancy::IsOccupied),
            2 => Some(Occupancy::Any),
            _ => None,
        }
    }
    /// 刻初的方块和 POI 快照，答案和 `TestLevel` 一样。
    /// The tick-start blocks and POI snapshot, answering as `TestLevel` does.
    struct BedSource {
        poi: PoiStore,
        facts: ViewFacts,
    }
    impl crate::entity::view::BlockSource for BedSource {
        fn block_state(&self, pos: BlockPos) -> BlockState {
            block(pos)
        }

        fn facts(&self) -> ViewFacts {
            self.facts
        }

        fn poi_type_at(&self, pos: BlockPos) -> Option<u8> {
            self.poi.get_type(pos)
        }

        fn poi_count_in_range(
            &self,
            center: BlockPos,
            radius: i32,
            kind: u8,
            occupancy_raw: u8,
        ) -> usize {
            occupancy(occupancy_raw).map_or(0, |occupancy| {
                self.poi
                    .get_count_in_range(|found| found == kind, center, radius, occupancy)
            })
        }

        fn poi_find_closest(
            &self,
            center: BlockPos,
            radius: i32,
            kind: u8,
            occupancy_raw: u8,
            position_filter: &dyn Fn(BlockPos) -> bool,
        ) -> Option<BlockPos> {
            let occupancy = occupancy(occupancy_raw)?;
            self.poi.find_closest(
                |found| found == kind,
                position_filter,
                center,
                radius,
                occupancy,
            )
        }

        fn poi_in_range(
            &self,
            center: BlockPos,
            radius: i32,
            type_mask: u32,
            occupancy_raw: u8,
        ) -> Vec<(u8, BlockPos)> {
            occupancy(occupancy_raw).map_or_else(Vec::new, |occupancy| {
                self.poi
                    .get_in_range(
                        |found| (type_mask & (1_u32 << found)) != 0,
                        center,
                        radius,
                        occupancy,
                    )
                    .into_iter()
                    .map(|record| (record.kind, record.pos))
                    .collect()
            })
        }

        fn poi_sections_to_village(&self, pos: BlockPos) -> i32 {
            self.poi
                .sections_to_village(mc_bamboo_world::light::SectionPos::of(pos))
        }

        fn poi_is_close_to_village(&self, pos: BlockPos, sections: i32) -> bool {
            self.poi.is_close_to_village(pos, sections)
        }
    }
    fn setup(level: &mut TestLevel) {
        for x in -12..=12 {
            for z in -12..=12 {
                level.set(BlockPos::new(x, 64, z), block(BlockPos::new(x, 64, z)));
            }
        }
        level.set(HEAD, block(HEAD));
        level.set(FOOT, block(FOOT));
        let mut ticks = BlockTicks::new();
        for x in [-1.5, 5.5] {
            let mut entity = Entity::by_mob_type(MobType::Villager, Vec3::new(x, 65.0, 0.5));
            {
                let world = World::new(level, &mut ticks);
                entity.with_mob(|_, mob| {
                    crate::entity::mob::villager_ai::register_brain_goals(mob, &world, 0);
                    // 两只的 `AcquirePoi` 都排在第 5 刻开跑。
                    // Both villagers' `AcquirePoi` are scheduled to start at tick 5.
                    for kind in mob
                        .brain
                        .as_mut()
                        .into_iter()
                        .flat_map(|brain| brain.kinds_mut())
                    {
                        if let crate::entity::mob::brain::behavior::Kind::Villager(
                            crate::entity::mob::villager_ai::Behavior::AcquirePoi(state),
                        ) = kind
                        {
                            state.next_scheduled_start = 5;
                        }
                    }
                });
            }
            World::new(level, &mut ticks).spawn_entity(entity);
        }
    }
    fn owners(entities: &[Entity]) -> usize {
        entities
            .iter()
            .filter_map(|me| me.kind.mob())
            .filter(|mob| {
                mob.brain.as_ref().is_some_and(|brain| {
                    brain
                        .memories
                        .global_pos(MemoryType::Home)
                        .is_some_and(|home| home.pos == HEAD)
                })
            })
            .count()
    }

    /// 带着高兴粒子（事件 14）的村民数。
    /// The villagers carrying happy particles (event 14).
    fn happy(entities: &[Entity]) -> usize {
        entities
            .iter()
            .filter_map(|me| me.kind.mob())
            .filter(|mob| {
                mob.events.iter().any(|event| {
                    matches!(
                        event,
                        crate::entity::mob::MobEvent::EntityEvent { event: 14 }
                    )
                })
            })
            .count()
    }

    let mut precise_level = TestLevel::new();
    setup(&mut precise_level);
    let mut ticks = BlockTicks::new();
    let mut precise_happy = 0;
    for now in 1..=80 {
        ticks.set_time(now);
        World::new(&mut precise_level, &mut ticks).tick_entities();
        precise_happy = precise_happy.max(happy(
            &World::new(&mut precise_level, &mut ticks).live_entities(),
        ));
    }
    let precise = owners(&World::new(&mut precise_level, &mut ticks).live_entities());
    assert_eq!((precise, precise_happy), (1, 1), "precise");
    for threads in [1, 2, 4, 7] {
        let executor = WorkerPool::new("bed", threads).expect("起实体线程池");
        let mut level = TestLevel::new();
        setup(&mut level);
        let mut facts = ViewFacts::default();
        let mut parallel_happy = 0;
        for now in 1..=80 {
            ticks.set_time(now);
            facts.game_time = now;
            let blocks = SourceView::new(BedSource {
                poi: level.poi.clone(),
                facts,
            });
            let mut world = World::new(&mut level, &mut ticks);
            tick_entities_parallel(&blocks, &mut world, &executor);
            parallel_happy =
                parallel_happy.max(happy(&World::new(&mut level, &mut ticks).live_entities()));
        }
        let parallel = owners(&World::new(&mut level, &mut ticks).live_entities());
        assert_eq!(
            (parallel, parallel_happy),
            (precise, precise_happy),
            "threads={threads}"
        );
    }
}

/// 村民生崽的落地复核，按并行驱动的落地顺序（uid 升序）逐条落地。精确驱动里先 tick 的一方
/// 生完，伴侣当场 `setAge(6000)`、不会再生；后 tick 的另一对找不到空床，双方冒怒气。这里
/// 两对村民同一刻都按刻初快照「抢到」唯一那张空床：第一对生一胎；伴侣自己那条撤回；第二对
/// 扣不到床票，按没床处理，年龄退回 0。只出一只幼崽。
///
/// Villager birth landings rechecked, landed one by one in the parallel driver's order
/// (ascending uid). On the precise driver the parent ticking first gives birth and its
/// partner's age becomes 6000 at once, so the partner does not give birth; a second pair
/// ticking later finds no free bed and both show anger. Here two pairs both "took" the only
/// free bed from the tick-start snapshot: the first pair has a child, the partner's own birth
/// withdraws, and the second pair fails to take the bed ticket, counts as having no bed and
/// returns to age 0. One child is born.
#[test]
fn villager_births_recheck_the_pair_and_the_bed_where_they_land() {
    use crate::entity::ctx::apply;
    use crate::entity::mob::villager::{Birth, OffspringType};
    use crate::entity::mob::{MobEvent, MobType, living::set_age};
    use crate::state::{BED_PART, BedPart, HORIZONTAL_FACING, OCCUPIED};
    use mc_bamboo_core::{BlockPos, Direction};

    let head = BlockPos::new(2, 65, 0);
    let foot = BlockPos::new(2, 65, 1);
    let mut level = TestLevel::new();
    for x in -8..=8 {
        for z in -8..=8 {
            level.set(
                BlockPos::new(x, 64, z),
                BlockState(mc_bamboo_data::blocks::STONE),
            );
        }
    }
    for (pos, part) in [(head, BedPart::Head), (foot, BedPart::Foot)] {
        level.set(
            pos,
            BlockState(mc_bamboo_data::blocks::RED_BED)
                .with(HORIZONTAL_FACING, Direction::North)
                .with(BED_PART, part)
                .with(OCCUPIED, false),
        );
    }
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    let parents: Vec<_> = [-2.5, -1.5, 4.5, 5.5]
        .into_iter()
        .map(|x| {
            world.spawn_entity(Entity::by_mob_type(
                MobType::Villager,
                Vec3::new(x, 65.0, 0.5),
            ))
        })
        .collect();
    world.begin_entity_tick();
    for (issuer, partner) in [(0, 1), (1, 0), (2, 3), (3, 2)] {
        let mut me = world
            .entities_mut()
            .take_entity(parents[issuer])
            .expect("父母在表里");
        // 算阶段的 `breed`：自己 `setAge(6000)`。
        // The compute's `breed`: the parent's own `setAge(6000)`.
        me.with_mob(|me, mob| set_age(me, mob, 6000));
        let birth = Birth {
            partner: parents[partner],
            kind: OffspringType::Fixed(0),
            position: me.position,
            bed: head,
        };
        apply(Command::VillagerBirth(Box::new(birth)), &mut me, &mut world);
        world.entities_mut().put_entity(me);
    }
    let live = world.live_entities();
    let age_and_anger = |uid| {
        live.iter()
            .find(|me| me.id == uid)
            .and_then(|me| me.kind.mob())
            .map(|mob| {
                let angry = mob
                    .events
                    .iter()
                    .any(|event| matches!(event, MobEvent::EntityEvent { event: 13 }));
                (mob.age, angry)
            })
    };
    let children = live
        .iter()
        .filter_map(|me| me.kind.mob())
        .filter(|mob| mob.mob_type == MobType::Villager && mob.age < 0)
        .count();
    assert_eq!(children, 1);
    assert_eq!(age_and_anger(parents[0]), Some((6000, false)));
    assert_eq!(age_and_anger(parents[1]), Some((6000, false)));
    assert_eq!(age_and_anger(parents[2]), Some((0, true)));
    assert_eq!(age_and_anger(parents[3]), Some((0, true)));
}

/// 玩家左肩已经站着一只鹦鹉，两只属于他的鹦鹉同一刻碰到他。`ServerPlayer.setEntityOnShoulder`
/// 先给第一只右肩，第二只两肩都满、返回 false，留在世界里接着试。玩家视图要到实体阶段之后
/// 才刷新，所以两种驱动里两只都按刻初视图看到一个空肩；落地按顺序复核这一刻已经上肩的数，
/// 第二只撤回、不被移除。第 4 刻左肩那只离开，留下的那只接着试、落上左肩。两种驱动和
/// 1、2、4、7 线程在第 3 刻都是上肩一只、世界里留下一只，最后两只都上了肩。
///
/// A parrot already sits on the player's left shoulder and two of his parrots touch him on
/// the same tick. `ServerPlayer.setEntityOnShoulder` gives the first the right shoulder and
/// returns false for the second, which stays in the world and keeps trying. Player views
/// refresh only after the entity phase, so on both drivers both parrots see one free
/// shoulder in the tick-start view; landings recheck the perches already made this tick in
/// order, and the second withdraws without being removed. At tick 4 the left-shoulder
/// parrot leaves and the remaining one keeps trying and takes the left shoulder. Every
/// driver and thread count has one parrot perched and one in the world at tick 3, and
/// both perched at the end.
#[test]
fn two_parrots_share_one_free_shoulder_in_both_drivers() {
    use crate::entity::ctx::PlayerView;
    use crate::entity::mob::MobType;

    const PLAYER: crate::entity::EntityUid = 900_000;
    const OWNER: [u8; 16] = [7; 16];
    struct PerchSource {
        players: Vec<PlayerView>,
        facts: ViewFacts,
    }
    impl crate::entity::view::BlockSource for PerchSource {
        fn block_state(&self, pos: mc_bamboo_core::BlockPos) -> BlockState {
            if pos.y == 64 {
                BlockState(mc_bamboo_data::blocks::STONE)
            } else {
                BlockState::AIR
            }
        }

        fn facts(&self) -> ViewFacts {
            self.facts
        }

        fn for_each_player(&self, visit: &mut dyn FnMut(&PlayerView)) {
            for player in &self.players {
                visit(player);
            }
        }
    }
    fn setup(level: &mut TestLevel) {
        for x in -6..=6 {
            for z in -6..=6 {
                level.set(
                    mc_bamboo_core::BlockPos::new(x, 64, z),
                    BlockState(mc_bamboo_data::blocks::STONE),
                );
            }
        }
        let mut player =
            crate::entity::mob::throttle::test_player(PLAYER, Vec3::new(0.5, 65.0, 0.5));
        player.uuid = Some(OWNER);
        player.shoulder_left = Some(0);
        level.players.push(player);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        for _ in 0..2 {
            let id = world.spawn_entity(Entity::by_mob_type(
                MobType::Parrot,
                Vec3::new(0.5, 65.0, 0.5),
            ));
            world.with_entity_mut(id, &mut |entity| {
                entity.with_mob(|_, mob| {
                    mob.tame.owner = Some(OWNER);
                    mob.tame.flags |= crate::entity::mob::tame::FLAG_TAME;
                    mob.parrot.ride_cooldown = 200;
                });
            });
        }
    }
    /// 游戏层在实体阶段之后做的事：把上肩效果写进玩家肩膀，下一刻的视图就看得到。
    /// What the game layer does after the entity phase: write perches into the player's
    /// shoulders so the next tick's view sees them.
    fn settle(world: &mut World<'_>, perched: &mut usize) -> Vec<crate::entity::EntityUid> {
        let mut filled = Vec::new();
        for effect in world.drain_effects() {
            if let crate::Effect::PlayerShoulder { player, .. } = effect {
                *perched += 1;
                filled.push(player);
            }
        }
        filled
    }
    fn fill(level: &mut TestLevel, filled: Vec<crate::entity::EntityUid>, now: i64) {
        if now == 3 {
            level.players[0].shoulder_left = None;
        }
        for uid in filled {
            if let Some(player) = level.players.iter_mut().find(|player| player.uid == uid) {
                if player.shoulder_left.is_none() {
                    player.shoulder_left = Some(0);
                } else if player.shoulder_right.is_none() {
                    player.shoulder_right = Some(0);
                }
            }
        }
    }
    fn parrots(entities: &[Entity]) -> usize {
        entities
            .iter()
            .filter(|me| {
                me.kind
                    .mob()
                    .is_some_and(|mob| mob.mob_type == MobType::Parrot)
            })
            .count()
    }

    let mut precise_level = TestLevel::new();
    setup(&mut precise_level);
    let mut ticks = BlockTicks::new();
    let mut precise_perched = 0;
    let mut precise_at_3 = (0, 0);
    for now in 1..=8 {
        ticks.set_time(now);
        let mut world = World::new(&mut precise_level, &mut ticks);
        world.tick_entities();
        let filled = settle(&mut world, &mut precise_perched);
        if now == 3 {
            precise_at_3 = (parrots(&world.live_entities()), precise_perched);
        }
        drop(world);
        fill(&mut precise_level, filled, now);
    }
    let precise = parrots(&World::new(&mut precise_level, &mut ticks).live_entities());
    assert_eq!(
        (precise_at_3, precise, precise_perched),
        ((1, 1), 0, 2),
        "precise"
    );
    for threads in [1, 2, 4, 7] {
        let executor = WorkerPool::new("perch", threads).expect("起实体线程池");
        let mut level = TestLevel::new();
        setup(&mut level);
        let mut facts = ViewFacts::default();
        let mut perched = 0;
        let mut at_3 = (0, 0);
        for now in 1..=8 {
            ticks.set_time(now);
            facts.game_time = now;
            let blocks = SourceView::new(PerchSource {
                players: level.players.clone(),
                facts,
            });
            let mut world = World::new(&mut level, &mut ticks);
            tick_entities_parallel(&blocks, &mut world, &executor);
            let filled = settle(&mut world, &mut perched);
            if now == 3 {
                at_3 = (parrots(&world.live_entities()), perched);
            }
            drop(world);
            fill(&mut level, filled, now);
        }
        let parallel = parrots(&World::new(&mut level, &mut ticks).live_entities());
        assert_eq!(
            (at_3, parallel, perched),
            (precise_at_3, precise, precise_perched),
            "threads={threads}"
        );
    }
}

/// 船这一刻拉一头牛上船，同时身下站着一名玩家。精确驱动的上船命令当场落地，推玩家时船已经
/// 载着牛，不再被推回去；并行驱动要到落地才挂上乘客，推玩家时也按「这一刻有生物上船」算。
/// 两种驱动和 1、2、4 线程里船的速度、位置和骑乘关系都一样。改坏确认：推玩家时只看乘客
/// 名单，并行驱动的船多吃一次反推，这条失败。
///
/// A boat pulls a cow aboard in the same tick a player stands against it. The precise driver
/// lands the boarding at once, so the boat already carries the cow when it pushes the player
/// and is not pushed back; the parallel driver links the rider at commit and counts the mob
/// boarding this tick when it pushes the player. The boat's motion, position and riders match
/// across both drivers at 1, 2 and 4 threads. Checking only the passenger list there gives the
/// parallel boat an extra push back and fails this test.
#[test]
fn a_boat_boarding_a_mob_is_not_pushed_back_by_a_player_in_either_driver() {
    use crate::entity::ctx::PlayerView;
    use crate::entity::mob::MobType;

    struct Players(Vec<PlayerView>);
    impl crate::entity::view::BlockSource for Players {
        fn block_state(&self, pos: mc_bamboo_core::BlockPos) -> BlockState {
            if pos.y == 64 {
                BlockState(mc_bamboo_data::blocks::STONE)
            } else {
                BlockState::AIR
            }
        }

        fn facts(&self) -> ViewFacts {
            ViewFacts::default()
        }

        fn for_each_player(&self, visit: &mut dyn FnMut(&PlayerView)) {
            for player in &self.0 {
                visit(player);
            }
        }
    }
    fn setup(level: &mut TestLevel) -> (i32, i32) {
        for x in -4..=4 {
            for z in -4..=4 {
                level.set(
                    mc_bamboo_core::BlockPos::new(x, 64, z),
                    BlockState(mc_bamboo_data::blocks::STONE),
                );
            }
        }
        level
            .players
            .push(crate::entity::mob::throttle::test_player(
                900_000,
                Vec3::new(0.9, 65.0, 0.5),
            ));
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        let boat = world.spawn_entity(Entity::boat(
            mc_bamboo_data::registries::entity_type::OAK_BOAT,
            Vec3::new(0.5, 65.0, 0.5),
        ));
        let cow = world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(1.5, 65.0, 0.5)));
        world.with_entity_mut(cow, &mut |entity| {
            entity.with_mob(|_, mob| mob.no_ai = true);
        });
        (boat, cow)
    }
    fn state(world: &World<'_>, boat: i32, cow: i32) -> (Vec3, Vec3, Option<i32>) {
        let row = world.entity(boat).unwrap();
        (row.delta, row.position, world.entity(cow).unwrap().vehicle)
    }

    let mut precise_level = TestLevel::new();
    let (boat, cow) = setup(&mut precise_level);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut precise_level, &mut ticks);
    world.tick_entities();
    let precise = state(&world, boat, cow);
    assert_eq!(precise.2, Some(boat), "{precise:?}");
    for threads in [1, 2, 4] {
        let executor = WorkerPool::new("boat-push", threads).expect("起实体线程池");
        let mut level = TestLevel::new();
        setup(&mut level);
        let blocks = SourceView::new(Players(level.players.clone()));
        let mut world = World::new(&mut level, &mut ticks);
        tick_entities_parallel(&blocks, &mut world, &executor);
        assert_eq!(state(&world, boat, cow), precise, "threads={threads}");
    }
}

/// 船 tick 里把贴在墙上的潜影贝拉上船：`Shulker.startRiding` 先 `setAttachFace(DOWN)`。上船
/// 改到落地复核之后，两种驱动落地时都要换贴面。改坏确认：落地复核不调
/// `shulker::on_start_riding`，这条失败。
///
/// A boat's tick pulls a wall-attached shulker aboard: `Shulker.startRiding` calls
/// `setAttachFace(DOWN)` first. Boarding now lands after the commit recheck, and both drivers
/// switch the face there. Leaving `shulker::on_start_riding` out of the recheck fails this.
#[test]
fn a_shulker_pulled_onto_a_boat_sits_on_its_bottom_face_in_both_drivers() {
    use crate::entity::mob::MobType;
    use mc_bamboo_core::Direction;

    fn setup(level: &mut TestLevel) -> (i32, i32) {
        for x in -4..=4 {
            for z in -4..=4 {
                level.set(
                    mc_bamboo_core::BlockPos::new(x, 64, z),
                    BlockState(mc_bamboo_data::blocks::STONE),
                );
            }
        }
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        let boat = world.spawn_entity(Entity::boat(
            mc_bamboo_data::registries::entity_type::OAK_BOAT,
            Vec3::new(0.5, 65.0, 0.5),
        ));
        let mut shulker = Entity::by_mob_type(MobType::Shulker, Vec3::new(1.5, 65.0, 0.5));
        shulker.with_mob(|_, mob| {
            mob.no_ai = true;
            mob.shulker.attach_face = Direction::North;
        });
        (boat, world.spawn_entity(shulker))
    }
    fn state(world: &World<'_>, shulker: i32) -> (Option<i32>, Option<Direction>) {
        let row = world.entity(shulker).unwrap();
        (
            row.vehicle,
            row.kind.mob().map(|mob| mob.shulker.attach_face),
        )
    }

    let mut precise_level = TestLevel::new();
    let (boat, shulker) = setup(&mut precise_level);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut precise_level, &mut ticks);
    world.tick_entities();
    let precise = state(&world, shulker);
    assert_eq!(precise, (Some(boat), Some(Direction::Down)));
    for threads in [1, 2, 4] {
        let executor = WorkerPool::new("shulker-boat", threads).expect("起实体线程池");
        let mut level = TestLevel::new();
        setup(&mut level);
        let mut world = World::new(&mut level, &mut ticks);
        tick_entities_parallel(&flat_blocks(), &mut world, &executor);
        assert_eq!(state(&world, shulker), precise, "threads={threads}");
    }
}
