//! 实体阶段和实体同步随「生物数 × 同岛玩家数」变化的基准（性能走查第 5 节第 0 步）。
//!
//! 场景：无限超平坦测试世界里铺一块 y = 62 的石台，牛和僵尸各一半按网格站在 y = 63
//! （碰撞盒跨 y = 64 的区段边界），P 名创造模式假玩家均匀站在石台上；时钟停在午夜，
//! 僵尸不会被晒。一切走正式的 `World::tick`，读岛剖析器每刻的 `entities`（`run_entity_ticks`
//! 和它前后的骑乘 / 镜头）和 `entity_sync_and_tracking`（`sync_entities` +
//! `entity_tracking::sync_with_port` + 装备 / 确认包）两段。精确驱动、一个岛、齐步。
//!
//! 手工跑：
//! `cargo test -p mc-bamboo-game --release --lib entity_phase_bench -- --ignored --nocapture --test-threads 1`
//!
//! 环境变量：`BENCH_PLAYERS`（缺省 `1,20,100`）、`BENCH_MOBS`（缺省 `500,1000`）、
//! `BENCH_WARMUP`（缺省 40 刻）、`BENCH_TICKS`（缺省 100 刻）。
//!
//! 用 `BENCH_ENTITY_THREADS` 和 `BENCH_ISLAND_THREADS` 分别指定实体和岛线程数，
//! 缺省都为 0。固定这两项和场景参数后，可用 `contend.py` 包住编好的测试程序。
//! Set both thread counts and scene parameters for repeatable runs under
//! contention. Both default to zero. Wrap the built test binary with `contend.py`.
//!
//! 第二个基准 `entity_phase_with_a_frozen_ring` 走已加载模式：20 名玩家站在中间，
//! 生物铺满整片已加载的区域（视距 + 2），模拟距离取 `BENCH_SIM`（缺省 `8,4`），
//! 模拟距离外的生物不在实体 tick 范围里。
//!
//! Entity phase and entity sync against mob count × players on the island
//! (step 0 of the performance review). Cows and zombies stand on a stone
//! platform at y = 63 (their boxes straddle the y = 64 section boundary), P
//! creative bots stand spread over it, and the clock is stopped at midnight.
//! Everything runs through `World::tick`; the island profiler's per-tick
//! `entities` and `entity_sync_and_tracking` laps are read. Exact driver, one
//! island, lockstep. Run by hand in release with `--ignored --nocapture`.

use std::time::Instant;

use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{blocks, packets::play::clientbound};
use mc_bamboo_protocol::packet::play::GameMode;

use super::tests::{Client, Harness, client_requesting};
use crate::profiler::Phase;

/// 服务端和假玩家的视距。
const VIEW: i32 = 8;
/// 生物和玩家站的范围：`-HALF..HALF`，两个方向都是。
const HALF: i32 = 96;
/// 石台比站人的范围每边多出来的格数，走到边上的生物不容易掉下去。
const MARGIN: i32 = 24;
/// 石台那一层。
const FLOOR_Y: i32 = 62;

/// 读一个逗号分隔的数列环境变量，没有时用缺省值。
pub(super) fn list_from_env(name: &str, default: &[usize]) -> Vec<usize> {
    std::env::var(name)
        .ok()
        .map(|text| {
            text.split(',')
                .filter_map(|part| part.trim().parse().ok())
                .collect()
        })
        .filter(|values: &Vec<usize>| !values.is_empty())
        .unwrap_or_else(|| default.to_vec())
}

pub(super) fn number_from_env(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(default)
}

/// 第 `index` 个格子的中心：`count` 个格子摆成尽量方的网格铺满站人的范围。
fn grid_point(index: usize, count: usize) -> (f64, f64) {
    let side = (count as f64).sqrt().ceil().max(1.0) as usize;
    let step = f64::from(2 * HALF) / side as f64;
    let (gx, gz) = (index % side, index / side);
    (
        f64::from(-HALF) + (gx as f64 + 0.5) * step,
        f64::from(-HALF) + (gz as f64 + 0.5) * step,
    )
}

/// 摆好的场景。
struct Scene {
    server: Harness,
    clients: Vec<Client>,
}

impl Scene {
    fn new(players: usize, mobs: usize) -> Self {
        let mut server = Harness::new_with_island_threads(
            VIEW,
            false,
            number_from_env("BENCH_ISLAND_THREADS", 0),
        );
        server.set_entity_threads(number_from_env("BENCH_ENTITY_THREADS", 0));
        server
            .world
            .master
            .global
            .clock_named_mut("minecraft:overworld")
            .expect("主世界时钟")
            .set_total_ticks(18_000);
        server.world.publish_global();
        for x in -(HALF + MARGIN)..(HALF + MARGIN) {
            for z in -(HALF + MARGIN)..(HALF + MARGIN) {
                server.set_block(BlockPos::new(x, FLOOR_Y, z), blocks::STONE);
            }
        }

        let clients: Vec<Client> = (0..players)
            .map(|index| server.join_with(&format!("bot{index}"), client_requesting(VIEW as i8)))
            .collect();
        server.tick();
        for (index, client) in clients.iter().enumerate() {
            server.confirm_teleport(client);
            server.load_player(client);
            let (x, z) = grid_point(index, players);
            server.move_to_position(client, Vec3::new(x, f64::from(FLOOR_Y + 1), z));
            server
                .region()
                .players
                .get_mut(&client.id)
                .expect("刚进服")
                .game_mode = GameMode::Creative;
        }
        for index in 0..mobs {
            let (x, z) = grid_point(index, mobs);
            let position = Vec3::new(x, f64::from(FLOOR_Y + 1), z);
            let entity = if index % 2 == 0 {
                Entity::cow(position)
            } else {
                Entity::zombie(position)
            };
            server.spawn_entity(entity);
        }

        let mut scene = Self { server, clients };
        scene.settle_chunks();
        scene
    }

    /// 一直回确认，直到这一刻谁都没收到新的一批区块。
    fn settle_chunks(&mut self) {
        for _ in 0..400 {
            self.server.tick();
            let mut batches = 0;
            for client in &self.clients {
                let finished = client
                    .take_ids()
                    .into_iter()
                    .filter(|&id| id == clientbound::CHUNK_BATCH_FINISHED)
                    .count();
                for _ in 0..finished {
                    self.server.acknowledge_batch(client, 64.0);
                }
                batches += finished;
            }
            if batches == 0 {
                return;
            }
        }
        panic!("区块一直没发完");
    }

    /// 跑一刻，扔掉这一刻发出去的字节；返回 (实体阶段, 同步阶段, 整刻) 的纳秒数。
    fn tick(&mut self) -> (u64, u64, u64) {
        let start = Instant::now();
        self.server.tick();
        let whole = start.elapsed().as_nanos() as u64;
        for client in &self.clients {
            client.discard_frames();
        }
        let profiler = &self.server.world.islands.region.profiler;
        (
            profiler.phase_nanos_this_tick(Phase::Entities)
                + profiler.phase_nanos_this_tick(Phase::EntityCompute)
                + profiler.phase_nanos_this_tick(Phase::EntityCommit),
            profiler.phase_nanos_this_tick(Phase::EntitySyncAndTracking),
            whole,
        )
    }
}

/// 中位数和均值，单位毫秒。
fn summary(mut samples: Vec<u64>) -> (f64, f64) {
    samples.sort_unstable();
    let median = samples[samples.len() / 2] as f64 / 1e6;
    let mean = samples.iter().sum::<u64>() as f64 / samples.len() as f64 / 1e6;
    (median, mean)
}

#[test]
#[ignore = "基准，用 release 手动跑"]
fn entity_phase_against_players_and_mobs() {
    let players = list_from_env("BENCH_PLAYERS", &[1, 20, 100]);
    let mobs = list_from_env("BENCH_MOBS", &[500, 1000]);
    let warmup = number_from_env("BENCH_WARMUP", 40);
    let ticks = number_from_env("BENCH_TICKS", 100).max(1);
    for &mob_count in &mobs {
        for &player_count in &players {
            let setup = Instant::now();
            let mut scene = Scene::new(player_count, mob_count);
            let setup = setup.elapsed();
            for _ in 0..warmup {
                scene.tick();
            }
            let before = scene.server.region().entities.len();
            let mut entity_phase = Vec::with_capacity(ticks);
            let mut sync_phase = Vec::with_capacity(ticks);
            let mut whole_tick = Vec::with_capacity(ticks);
            let start = process_counters();
            for _ in 0..ticks {
                let (entities, sync, whole) = scene.tick();
                entity_phase.push(entities);
                sync_phase.push(sync);
                whole_tick.push(whole);
            }
            let instructions = start
                .zip(process_counters())
                .map(|(a, b)| (b.0 - a.0) / ticks as u64);
            whole_tick.sort_unstable();
            let p99 = quantile_ms(&whole_tick, 0.99);
            println!("ticks={ticks} p99={p99:.3}ms instructions/tick={instructions:?}");
            let after = scene.server.region().entities.len();
            let pairs: usize = scene
                .server
                .region()
                .entity_tracking
                .pairs()
                .iter()
                .map(|(_, viewers)| viewers.len())
                .sum();
            let (entities_p50, entities_mean) = summary(entity_phase);
            let (sync_p50, sync_mean) = summary(sync_phase);
            let (tick_p50, tick_mean) = summary(whole_tick);
            println!(
                "BENCH players={player_count:3} mobs={mob_count:4} entities={before}->{after} \
                 tracked_pairs={pairs} \
                 entity_phase p50={entities_p50:.3}ms mean={entities_mean:.3}ms \
                 sync p50={sync_p50:.3}ms mean={sync_mean:.3}ms \
                 tick p50={tick_p50:.3}ms mean={tick_mean:.3}ms \
                 per_mob={:.2}us setup={:.1}s",
                entities_p50 * 1e3 / mob_count.max(1) as f64,
                setup.as_secs_f64(),
            );
        }
    }
}

/// 已加载模式的场景：`players` 名玩家站在出生点附近，模拟距离 `simulation`，
/// 生物按网格铺满已加载的区块，站在超平坦的地面上。
///
/// The loaded-mode scene: players near spawn, simulation distance
/// `simulation`, mobs on a grid over every loaded chunk, on the superflat ground.
fn ring_scene(players: usize, mobs: usize, simulation: i32) -> Scene {
    let mut server = Harness::new_with_island_threads(VIEW, true, 0);
    server
        .world
        .master
        .global
        .clock_named_mut("minecraft:overworld")
        .expect("主世界时钟")
        .set_total_ticks(18_000);
    server.world.publish_global();
    server.apply_ticket_for_test(mc_bamboo_world::director::TicketOp::SimulationDistance(
        simulation,
    ));
    let clients: Vec<Client> = (0..players)
        .map(|index| server.join_with(&format!("bot{index}"), client_requesting(VIEW as i8)))
        .collect();
    server.tick();
    for (index, client) in clients.iter().enumerate() {
        server.confirm_teleport(client);
        server.load_player(client);
        // 玩家挤在出生区块周围 32 格见方里，加载 / 模拟范围都以这几个区块为中心。
        let (x, z) = grid_point(index, players);
        let position = Vec3::new(8.5 + x / 6.0, super::tests::SPAWN_Y, 8.5 + z / 6.0);
        server.move_to_position(client, position);
        server
            .region()
            .players
            .get_mut(&client.id)
            .expect("刚进服")
            .game_mode = GameMode::Creative;
    }
    let mut scene = Scene { server, clients };
    // 一直回确认，直到连着几刻既没有新的区块批次、也没有等着交付的区块。
    let mut quiet = 0;
    for _ in 0..1200 {
        scene.server.tick();
        let mut batches = 0;
        for client in &scene.clients {
            let finished = client
                .take_ids()
                .into_iter()
                .filter(|&id| id == clientbound::CHUNK_BATCH_FINISHED)
                .count();
            for _ in 0..finished {
                scene.server.acknowledge_batch(client, 64.0);
            }
            batches += finished;
        }
        quiet = if batches == 0 && scene.server.world.master.host.posted_len() == 0 {
            quiet + 1
        } else {
            0
        };
        if quiet >= 5 {
            break;
        }
    }
    let reach = f64::from((VIEW + 2) * 16);
    let side = (mobs as f64).sqrt().ceil().max(1.0) as usize;
    let step = 2.0 * reach / side as f64;
    for index in 0..side * side {
        let (gx, gz) = (index % side, index / side);
        let x = 8.0 - reach + (gx as f64 + 0.5) * step;
        let z = 8.0 - reach + (gz as f64 + 0.5) * step;
        let position = Vec3::new(x, super::tests::SPAWN_Y, z);
        if !scene
            .server
            .world_region()
            .chunks
            .is_loaded(mc_bamboo_core::ChunkPos::containing(x, z))
        {
            continue;
        }
        let entity = if index % 2 == 0 {
            Entity::cow(position)
        } else {
            Entity::zombie(position)
        };
        scene.server.spawn_entity(entity);
    }
    scene
}

/// 实体表里所在区块能 tick 实体的有几个，所在区块在官方 `EntityTickList` 里（每刻跑
/// `checkDespawn`）的有几个。
///
/// How many entities sit in entity-ticking chunks, and how many in chunks of
/// vanilla's `EntityTickList` (which run `checkDespawn` every tick).
fn ticking_entities(server: &Harness) -> (usize, usize) {
    let region = server.world_region();
    let mut ticking = 0;
    let mut listed = 0;
    for public in region.entities.iter_public() {
        let chunk = mc_bamboo_core::ChunkPos::containing(public.position.x, public.position.z);
        ticking += usize::from(region.tick_levels.chunk_ticks_entities(chunk));
        listed += usize::from(region.tick_levels.has_entity_ticking_status(chunk));
    }
    (ticking, listed)
}

#[test]
#[ignore = "基准，用 release 手动跑"]
fn entity_phase_with_a_frozen_ring() {
    let simulations = list_from_env("BENCH_SIM", &[8, 4]);
    let mobs = number_from_env("BENCH_RING_MOBS", 1000);
    let warmup = number_from_env("BENCH_WARMUP", 40);
    let ticks = number_from_env("BENCH_TICKS", 100).max(1);
    for &simulation in &simulations {
        let setup = Instant::now();
        let mut scene = ring_scene(20, mobs, simulation as i32);
        let setup = setup.elapsed();
        for _ in 0..warmup {
            scene.tick();
        }
        let before = scene.server.world_region().entities.len();
        let (ticking, listed) = ticking_entities(&scene.server);
        let mut entity_phase = Vec::with_capacity(ticks);
        let mut whole_tick = Vec::with_capacity(ticks);
        for _ in 0..ticks {
            let (entities, _, whole) = scene.tick();
            entity_phase.push(entities);
            whole_tick.push(whole);
        }
        let after = scene.server.world_region().entities.len();
        let (entities_p50, entities_mean) = summary(entity_phase);
        let (tick_p50, tick_mean) = summary(whole_tick);
        println!(
            "BENCH-RING sim={simulation} entities={before}->{after} ticking={ticking} listed={listed} \
             entity_phase p50={entities_p50:.3}ms mean={entities_mean:.3}ms \
             tick p50={tick_p50:.3}ms mean={tick_mean:.3}ms setup={:.1}s",
            setup.as_secs_f64(),
        );
    }
}

/// 方案 13 分配计数基准：复刻 `mob_stress` 的 `pasture-500`（500 只牛羊猪鸡 + 围栏 + 1 名玩家），
/// 用 `mc-bamboo-game` 的计数分配器数精确驱动（`threads = 0`）每刻实体阶段的分配次数与耗时。
///
/// Plan 13 allocation benchmark: replicates `mob_stress`'s `pasture-500` (500 cow/sheep/pig/chicken
/// inside a fenced pasture + 1 player) and counts per-tick allocations and time of `run_entity_ticks`
/// (`threads = 0`) using `mc-bamboo-game`'s counting allocator.
#[test]
#[ignore = "基准，用 release 手动跑"]
fn pasture_500_alloc_count() {
    use mc_bamboo_blocks::entity::mob::MobType;

    let count = number_from_env("BENCH_PASTURE_MOBS", 500);
    let warmup = number_from_env("BENCH_WARMUP", 200);
    let ticks = number_from_env("BENCH_TICKS", 300).max(1);
    let floor = 64;
    let side = (count as f64).sqrt().ceil() as i32;
    let half = side + 8;

    let mut server = Harness::new_with_island_threads(VIEW, false, 0);
    for x in -half..=half {
        for z in -half..=half {
            server.set_block(BlockPos::new(x, floor - 1, z), blocks::GRASS_BLOCK);
        }
    }
    for x in -half..=half {
        for z in [-half, half] {
            for y in [floor, floor + 1] {
                server.set_block(BlockPos::new(x, y, z), blocks::OAK_FENCE);
            }
        }
    }
    for z in -half..=half {
        for x in [-half, half] {
            for y in [floor, floor + 1] {
                server.set_block(BlockPos::new(x, y, z), blocks::OAK_FENCE);
            }
        }
    }
    let client = server.join_with("bot0", client_requesting(VIEW as i8));
    server.tick();
    server.confirm_teleport(&client);
    server.load_player(&client);
    server.move_to_position(&client, Vec3::new(0.5, f64::from(floor), 0.5));
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("刚进服")
        .game_mode = GameMode::Creative;

    let kinds = [MobType::Cow, MobType::Sheep, MobType::Pig, MobType::Chicken];
    for i in 0..count {
        let x = (i as i32 % side) - side / 2;
        let z = (i as i32 / side) - side / 2;
        let pos = Vec3::new(f64::from(x) + 0.5, f64::from(floor), f64::from(z) + 0.5);
        server.spawn_entity(Entity::by_mob_type(kinds[i % kinds.len()], pos));
    }

    let mut scene = Scene {
        server,
        clients: vec![client],
    };
    scene.settle_chunks();

    for _ in 0..warmup {
        let region = scene.server.region();
        let _ = crate::interaction::run_entity_ticks(0, region, None);
    }

    let mut allocs = Vec::with_capacity(ticks);
    let mut times_ns = Vec::with_capacity(ticks);
    for _ in 0..ticks {
        let region = scene.server.region();
        let start = Instant::now();
        let (_, count_allocs) = crate::alloc_count::allocations(|| {
            let _ = crate::interaction::run_entity_ticks(0, region, None);
        });
        times_ns.push(start.elapsed().as_nanos() as u64);
        allocs.push(count_allocs);
    }
    let alive = scene.server.world_region().entities.len();
    let total_allocs: u64 = allocs.iter().sum();
    let mean_allocs = total_allocs as f64 / ticks as f64;
    let mut sorted_allocs = allocs;
    sorted_allocs.sort_unstable();
    let p50_allocs = sorted_allocs[sorted_allocs.len() / 2];
    let (p50_ms, mean_ms) = summary(times_ns);
    println!(
        "PASTURE-ALLOC mobs={count} alive={alive} warm={warmup} ticks={ticks} \
         allocs/tick p50={p50_allocs} mean={mean_allocs:.1} (per-mob={:.2}) \
         time p50={p50_ms:.3}ms mean={mean_ms:.3}ms",
        mean_allocs / alive.max(1) as f64,
    );
}

/// 三座实际拆开的岛，各自用两条实体线程。每刻都等所有实体阶段结束，
/// 只把这段时间内所有线程的分配计入，单独运行以免混入其他测试的分配。
///
/// Three split islands with two entity threads apiece. Count allocations on all
/// threads across the joined entity phases. Run alone to exclude unrelated tests.
#[test]
#[ignore = "进程级分配计数，单独用 release 跑"]
fn island_pasture_alloc_count() {
    use super::island_split_tests::{Y, at, region_at, set_up, with_stack};
    use mc_bamboo_blocks::entity::{
        mob::MobType,
        parallel::{Executor, WorkerPool},
    };
    use std::sync::atomic::{AtomicU64, Ordering};

    with_stack(|| {
        let warmup = number_from_env("BENCH_WARMUP", 200);
        let ticks = number_from_env("BENCH_TICKS", 300).max(1);
        let mut scene = set_up(21, Harness::new_islands(2, 3));
        let world = &mut scene.server.world;
        let kinds = [MobType::Cow, MobType::Sheep, MobType::Pig, MobType::Chicken];
        for (index, &center) in scene.centers.iter().enumerate() {
            let region = region_at(world, center);
            for player in region.players.values_mut() {
                player.game_mode = GameMode::Creative;
            }
            let (mut level, scheduled) = region.block_level();
            let mut island = mc_bamboo_blocks::World::new(&mut level, scheduled);
            for i in 0..[167, 167, 166][index] {
                let pos = at(center, 2 + i % 13, Y, 2 + i / 13);
                let feet = Vec3::new(f64::from(pos.x) + 0.5, f64::from(Y), f64::from(pos.z) + 0.5);
                island.spawn_entity(Entity::by_mob_type(kinds[i as usize % kinds.len()], feet));
            }
        }
        let drivers = WorkerPool::new("islands", 3).unwrap();
        let mut regions: Vec<_> = world
            .islands
            .iter_mut()
            .filter(|island| !island.region.players.is_empty())
            .map(|island| (&mut island.region, WorkerPool::new("entities", 2).unwrap()))
            .collect();
        assert_eq!(regions.len(), 3);
        let mut counts = Vec::with_capacity(ticks);
        let mut times = Vec::with_capacity(ticks);
        let callers = AtomicU64::new(0);
        for tick in 0..warmup + ticks {
            let jobs = regions
                .iter_mut()
                .map(|(region, pool)| {
                    let callers = &callers;
                    let job: Box<dyn FnOnce() + Send + '_> = Box::new(move || {
                        region.advance_tick();
                        region.block_ticks.set_time(region.tick.game_time());
                        let ((_, precise), local) = crate::alloc_count::allocations(|| {
                            crate::interaction::run_entity_ticks_with_mode(2, region, Some(pool))
                        });
                        assert!(!precise);
                        callers.fetch_add(local, Ordering::Relaxed);
                    });
                    job
                })
                .collect();
            if tick < warmup {
                drivers.run(jobs);
                callers.store(0, Ordering::Relaxed);
                continue;
            }
            let start = Instant::now();
            let total = crate::alloc_count::all_threads(|| drivers.run(jobs));
            times.push(start.elapsed().as_nanos() as u64);
            counts.push(total);
        }
        let alive: usize = regions.iter().map(|(r, _)| r.entities.len()).sum();
        assert_eq!(alive, 500);
        let total: u64 = counts.iter().sum();
        let local = callers.into_inner();
        assert!(total > local);
        counts.sort_unstable();
        let (p50, mean) = summary(times);
        println!(
            "ISLAND-ALLOC islands=3 entity_threads=2 alive={alive} warm={warmup} ticks={ticks} \
             total={total} callers={local} other={} allocs/tick p50={} mean={:.3} \
             time p50={p50:.3}ms mean={mean:.3}ms",
            total - local,
            counts[ticks / 2],
            total as f64 / ticks as f64,
        );
    });
}

/// 一直回确认，直到连着几刻既没有新的区块批次、也没有等着交付的区块。
///
/// Acknowledge batches until a few ticks in a row bring no new chunk batch and
/// nothing is waiting to be delivered.
fn settle_loaded(scene: &mut Scene) {
    let mut quiet = 0;
    for _ in 0..1200 {
        scene.server.tick();
        let mut batches = 0;
        for client in &scene.clients {
            let finished = client
                .take_ids()
                .into_iter()
                .filter(|&id| id == clientbound::CHUNK_BATCH_FINISHED)
                .count();
            for _ in 0..finished {
                scene.server.acknowledge_batch(client, 64.0);
            }
            batches += finished;
        }
        quiet = if batches == 0 && scene.server.world.master.host.posted_len() == 0 {
            quiet + 1
        } else {
            0
        };
        if quiet >= 5 {
            return;
        }
    }
}

/// 整个进程到现在退休的指令数和用掉的周期数（只有 macOS 读得到）。
///
/// Instructions retired and cycles used by the whole process so far (macOS only).
#[cfg(target_os = "macos")]
pub(crate) fn process_counters() -> Option<(u64, u64)> {
    // SAFETY: `rusage_info_v4` 全是整数，全零合法；内核只写这个结构。
    // SAFETY: `rusage_info_v4` is all integers, so all-zero is valid; the kernel only writes it.
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    // SAFETY: 指针指向上面这个活着的结构，大小和 `RUSAGE_INFO_V4` 对应。
    // SAFETY: the pointer is to the live struct above, sized for `RUSAGE_INFO_V4`.
    let status = unsafe {
        libc::proc_pid_rusage(
            std::process::id() as libc::c_int,
            libc::RUSAGE_INFO_V4,
            (&raw mut info).cast(),
        )
    };
    (status == 0).then_some((info.ri_instructions, info.ri_cycles))
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn process_counters() -> Option<(u64, u64)> {
    None
}

/// 已排好序的样本里的分位数，单位毫秒。
pub(super) fn quantile_ms(sorted: &[u64], q: f64) -> f64 {
    let index = ((sorted.len() as f64 - 1.0) * q).round() as usize;
    sorted[index] as f64 / 1e6
}

/// [`entity_driver_scenes`] 的三个场景，都在已加载模式的超平坦地面上、以出生区块为中心。
///
/// The three scenes of [`entity_driver_scenes`], on loaded-mode superflat
/// ground around the spawn chunk.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DriverScene {
    /// `mob_stress` 的 `pasture-500`：围栏里 500 只牛羊猪鸡游走。
    Pasture,
    /// `mob_stress` 的 `chase-obstacles`：200 只僵尸绕过石墙和坑追一名绕圈走的玩家。
    Chase,
    /// `mob_stress` 的 `tower-3x3`：350 头牛挤在 3×3 的石墙里，关掉挤压伤害。
    Tower,
}

impl DriverScene {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "pasture" => Self::Pasture,
            "chase" => Self::Chase,
            "tower" => Self::Tower,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Pasture => "pasture-500",
            Self::Chase => "chase-obstacles",
            Self::Tower => "tower-3x3",
        }
    }
}

/// 场景中心（出生区块中间）和生物脚下那一层。
const DRIVER_CENTER: (i32, i32) = (8, 8);
const DRIVER_FLOOR: i32 = super::tests::SPAWN_Y as i32;

/// 摆好一个场景，返回场景和生物数。玩家是生存模式、不会受伤（僵尸才会把他当目标）。
///
/// Build one scene. The player is in survival and takes no damage, so zombies
/// keep targeting them.
fn driver_scene(kind: DriverScene) -> (Scene, usize) {
    use mc_bamboo_blocks::entity::mob::MobType;

    let mut server = Harness::new_with_island_threads(VIEW, true, 0);
    server
        .world
        .master
        .global
        .clock_named_mut("minecraft:overworld")
        .expect("主世界时钟")
        .set_total_ticks(18_000);
    server.world.publish_global();
    let client = server.join_with("bot0", client_requesting(VIEW as i8));
    server.tick();
    server.confirm_teleport(&client);
    server.load_player(&client);
    let (cx, cz) = DRIVER_CENTER;
    let floor = DRIVER_FLOOR;
    let center = Vec3::new(f64::from(cx) + 0.5, f64::from(floor), f64::from(cz) + 0.5);
    server.move_to_position(&client, center);
    let mut scene = Scene {
        server,
        clients: vec![client],
    };
    settle_loaded(&mut scene);
    let id = scene.clients[0].id;
    {
        let player = scene.server.region().players.get_mut(&id).expect("刚进服");
        player.game_mode = GameMode::Survival;
        player.health.invulnerable_time = i32::MAX;
    }

    let at = |x: i32, y: i32, z: i32| BlockPos::new(cx + x, y, cz + z);
    let stand = |x: f64, z: f64| {
        Vec3::new(
            f64::from(cx) + x + 0.5,
            f64::from(floor),
            f64::from(cz) + z + 0.5,
        )
    };
    let mut mobs: Vec<(MobType, Vec3)> = Vec::new();
    match kind {
        DriverScene::Pasture => {
            let count = number_from_env("BENCH_PASTURE_MOBS", 500);
            let side = (count as f64).sqrt().ceil() as i32;
            let half = side + 8;
            for along in -half..=half {
                for edge in [-half, half] {
                    for y in [floor, floor + 1] {
                        scene
                            .server
                            .set_block(at(along, y, edge), blocks::OAK_FENCE);
                        scene
                            .server
                            .set_block(at(edge, y, along), blocks::OAK_FENCE);
                    }
                }
            }
            let kinds = [MobType::Cow, MobType::Sheep, MobType::Pig, MobType::Chicken];
            for i in 0..count {
                let x = (i as i32 % side) - side / 2;
                let z = (i as i32 / side) - side / 2;
                mobs.push((kinds[i % kinds.len()], stand(f64::from(x), f64::from(z))));
            }
        }
        DriverScene::Chase => {
            // 四道三格高的石墙，中间留缺口；几个 2×2、三格深的坑。
            // Four stone walls three high with a gap each, and a few 2×2 pits three deep.
            for along in -30_i32..=30 {
                if along.abs() < 6 {
                    continue;
                }
                for y in floor..floor + 3 {
                    for edge in [-16, 16] {
                        scene.server.set_block(at(along, y, edge), blocks::STONE);
                        scene.server.set_block(at(edge, y, along), blocks::STONE);
                    }
                }
            }
            for (x, z) in [(24, 0), (-24, 0), (0, 24), (0, -24)] {
                for dx in 0..2 {
                    for dz in 0..2 {
                        for depth in 1..=3 {
                            scene
                                .server
                                .set_block(at(x + dx, floor - depth, z + dz), blocks::AIR);
                        }
                    }
                }
            }
            for i in 0..200 {
                let angle = f64::from(i) * std::f64::consts::TAU / 200.0;
                let radius = 8.0 + f64::from(i % 9) * 9.0;
                mobs.push((
                    MobType::Zombie,
                    stand(angle.cos() * radius, angle.sin() * radius),
                ));
            }
        }
        DriverScene::Tower => {
            let side = 3;
            // 挤压伤害会把塔里的牛一批批打死，量不到稳定的推挤和碰撞。
            // Cramming damage would kill the cows off; turn it off for a steady load.
            let _ = scene
                .server
                .world
                .master
                .global
                .rules_mut()
                .assign(mc_bamboo_data::gamerules::MAX_ENTITY_CRAMMING, "0");
            scene.server.world.publish_global();
            for along in -1..=side {
                for edge in [-1, side] {
                    for y in floor..floor + 3 {
                        scene
                            .server
                            .set_block(at(along + 4, y, edge + 4), blocks::STONE);
                        scene
                            .server
                            .set_block(at(edge + 4, y, along + 4), blocks::STONE);
                    }
                }
            }
            for i in 0..350 {
                let x = i % side + 4;
                let z = i / side % side + 4;
                mobs.push((MobType::Cow, stand(f64::from(x), f64::from(z))));
            }
        }
    }
    let count = mobs.len();
    for (mob, position) in mobs {
        let uid = scene
            .server
            .spawn_entity(Entity::by_mob_type(mob, position));
        if kind == DriverScene::Chase {
            // 和 `mob_stress` 一样直接给目标：等价于「已经看见玩家」，A* 稳定有活干。
            // Set the target directly like `mob_stress`, so A* always has work.
            scene.server.region().entities.with_mut(uid, |entity| {
                entity.with_mob(|_, mob| mob.target = Some(id.0));
            });
        }
    }
    (scene, count)
}

/// 并行驱动读方块的基准：`mob_stress` 的牧场、绕障追逐、刷怪塔三个场景搬到正式服务端的
/// 区块表上（已加载模式），每刻推进岛的时钟后只跑实体阶段。
///
/// 环境变量：`BENCH_SCENE`（逗号分隔的 `pasture` / `chase` / `tower`，缺省三个都跑）、
/// `BENCH_ENTITY_THREADS`（缺省是 `bamboo.toml` 自动落到的线程数；0 = 精确驱动）、
/// `BENCH_WARMUP`（缺省 200 刻）、`BENCH_TICKS`（缺省 1000 刻）、
/// `BENCH_SERVER_DEFAULTS=1`（生物那几项换成 `bamboo.toml` 的缺省：推挤上限 8、降频 32 / 休眠 64、
/// 独立寻路阶段和失败冷却；不设时是官方逐位一致的那一套）。
///
/// The parallel driver's block reads: the pasture, obstacle chase and mob tower
/// scenes of `mob_stress` on the production chunk store (loaded mode); every
/// tick advances the island clock and runs the entity phase only.
#[test]
#[ignore = "基准，用 release 手动跑"]
fn entity_driver_scenes() {
    let scenes: Vec<DriverScene> = std::env::var("BENCH_SCENE")
        .unwrap_or_else(|_| "pasture,chase,tower".to_owned())
        .split(',')
        .filter_map(|name| DriverScene::parse(name.trim()))
        .collect();
    let threads = number_from_env(
        "BENCH_ENTITY_THREADS",
        crate::world::recommended_entity_threads(),
    );
    let warmup = number_from_env("BENCH_WARMUP", 200);
    let ticks = number_from_env("BENCH_TICKS", 1000).max(1);
    let server_defaults = std::env::var_os("BENCH_SERVER_DEFAULTS").is_some();
    for kind in scenes {
        let (mut scene, mobs) = driver_scene(kind);
        if server_defaults {
            // `bamboo.toml` 缺省的生物性能项（`BambooConfig::default`），和正式服务端同一套。
            // The mob performance keys of the `bamboo.toml` defaults, as on a real server.
            let region = scene.server.region();
            region.max_entity_collisions = 8;
            region.mob_throttle_distance = 32;
            region.mob_sleep_distance = 64;
            region.mob_wakeups_scale = 1;
            region.mob_pathfinding_phase = true;
            region.mob_pathfinding_budget = 0;
            region.mob_pathfinding_fail_cooldown = true;
        }
        let id = scene.clients[0].id;
        let (cx, cz) = DRIVER_CENTER;
        let step = |scene: &mut Scene, tick: usize| -> (u64, u64, u64) {
            let region = scene.server.region();
            region.advance_tick();
            // 正式的一刻在实体之前跑计划刻，那一步把计划刻队列的时钟拨到这一刻
            // （`BlockTicks::collect_due`）；精确驱动的 `getGameTime()` 读的就是这个时钟。
            // 这里只跑实体阶段，不拨的话精确驱动的时间一直停在开头：近战的 20 刻门闸
            // 再也不开，追逐的僵尸只追第一下。并行驱动读岛的时钟，不受影响。
            // A real tick runs scheduled ticks before entities, which moves the
            // scheduled-tick clock to this tick (`BlockTicks::collect_due`); the
            // precise driver's `getGameTime()` reads that clock. Without this
            // its time would stay frozen and the melee goal's 20-tick gate would
            // never reopen. The parallel driver reads the island clock.
            let now = region.tick.game_time();
            region.block_ticks.set_time(now);
            if kind == DriverScene::Chase {
                // 玩家绕半径 4 格的圈走，僵尸的目标一直在动。
                // The player walks a circle of radius 4, so the target keeps moving.
                let angle = tick as f64 * 0.05;
                let position = Vec3::new(
                    f64::from(cx) + 0.5 + angle.cos() * 4.0,
                    f64::from(DRIVER_FLOOR),
                    f64::from(cz) + 0.5 + angle.sin() * 4.0,
                );
                crate::player_move::place_player(region, id, position);
            }
            region.profiler.restart_lap();
            let start = Instant::now();
            let _ = crate::interaction::run_entity_ticks(threads, region, None);
            let whole = start.elapsed().as_nanos() as u64;
            if threads == 0 {
                (whole, whole, 0)
            } else {
                (
                    whole,
                    region.profiler.phase_nanos_this_tick(Phase::EntityCompute),
                    region.profiler.phase_nanos_this_tick(Phase::EntityCommit),
                )
            }
        };
        for tick in 0..warmup {
            step(&mut scene, tick);
        }
        let mut whole = Vec::with_capacity(ticks);
        let mut compute = Vec::with_capacity(ticks);
        let mut commit = Vec::with_capacity(ticks);
        let counters = process_counters();
        for tick in 0..ticks {
            let (all, computed, committed) = step(&mut scene, warmup + tick);
            whole.push(all);
            compute.push(computed);
            commit.push(committed);
        }
        let counters = counters.zip(process_counters()).map(|(before, after)| {
            (
                (after.0 - before.0) as f64 / ticks as f64,
                (after.1 - before.1) as f64 / ticks as f64,
            )
        });
        let alive = scene.server.world_region().entities.len();
        // 生物离场景中心的平均水平距离：看得出追逐的僵尸确实围上来了、牧场和塔没有散掉。
        // Mean horizontal distance from the scene centre: shows the chasing zombies
        // closed in and the pasture and tower stayed together.
        let spread = scene
            .server
            .world_region()
            .entities
            .iter_public()
            .map(|public| {
                (public.position.x - f64::from(cx) - 0.5)
                    .hypot(public.position.z - f64::from(cz) - 0.5)
            })
            .sum::<f64>()
            / alive.max(1) as f64;
        // 全部实体的位置、速度、朝向逐位折成一个数（和遍历顺序无关）：两个版本、不同线程数跑出来
        // 必须相同，不同就是行为变了。
        // Every entity's position, velocity and yaw folded bit for bit into
        // one number, independent of iteration order: two builds or thread
        // counts must print the same value, or behaviour changed.
        let digest = scene
            .server
            .world_region()
            .entities
            .iter_public()
            .map(|public| {
                [
                    public.position.x.to_bits(),
                    public.position.y.to_bits(),
                    public.position.z.to_bits(),
                    public.delta.x.to_bits(),
                    public.delta.y.to_bits(),
                    public.delta.z.to_bits(),
                    u64::from(public.yaw.to_bits()),
                    u64::from(public.on_ground),
                ]
                .into_iter()
                .fold(0xcbf2_9ce4_8422_2325_u64, |hash, bits| {
                    (hash ^ bits)
                        .wrapping_mul(0x0000_0100_0000_01b3)
                        .rotate_left(29)
                })
            })
            .fold(0_u64, u64::wrapping_add);
        whole.sort_unstable();
        compute.sort_unstable();
        commit.sort_unstable();
        let (instructions, cycles) = counters.unwrap_or((0.0, 0.0));
        println!(
            "DRIVER-READ scene={} threads={threads} defaults={server_defaults} mobs={mobs} alive={alive} spread={spread:.1} digest={digest:016x} warm={warmup} ticks={ticks} \
             insn/tick={instructions:.0} cyc/tick={cycles:.0} \
             entity p50={:.3}ms p95={:.3}ms compute p50={:.3}ms p95={:.3}ms commit p50={:.3}ms p95={:.3}ms",
            kind.name(),
            quantile_ms(&whole, 0.5),
            quantile_ms(&whole, 0.95),
            quantile_ms(&compute, 0.5),
            quantile_ms(&compute, 0.95),
            quantile_ms(&commit, 0.5),
            quantile_ms(&commit, 0.95),
        );
    }
}

/// 入段顺序的固定工作量。分别量单岛、四岛并行落地、单段碰撞箱筛选和精确驱动的行取还。
/// Fixed work for section entry order, parallel publication, box scans and row checkout.
#[test]
#[ignore = "manual release benchmark"]
fn section_entry_cost() {
    use crate::{interaction, region::Region};
    use mc_bamboo_blocks::{
        BlockState,
        entity::{EntityStore, parallel::WorkerPool},
    };
    use mc_bamboo_core::Aabb;
    use std::{hint::black_box, sync::Barrier};

    fn measure(label: &str, units: usize, work: impl FnOnce()) {
        let before = process_counters();
        let start = Instant::now();
        work();
        let wall = start.elapsed().as_micros();
        let counters = process_counters()
            .zip(before)
            .map(|((i, c), (i0, c0))| (i - i0, c - c0));
        eprintln!("section {label} units={units} retired/cycles={counters:?} wall_us={wall}");
    }

    const ROWS: usize = 2048;
    const TICKS: usize = 28;
    for islands in [1, 4] {
        let barrier = Barrier::new(islands + 1);
        std::thread::scope(|scope| {
            for island in 0..islands {
                let barrier = &barrier;
                scope.spawn(move || {
                    let mut region = Region::new(2, 20, false);
                    let pool = WorkerPool::new("entry", 2).unwrap();
                    for i in 0..ROWS {
                        let pos = BlockPos::new(
                            (island * 32768 + i % 64 * 3) as i32,
                            200,
                            (i / 64 * 3) as i32,
                        );
                        let mut sand = Entity::falling_block(pos, BlockState(blocks::SAND));
                        sand.delta.x = 32.0;
                        region.entities.spawn(sand);
                    }
                    let step = |region: &mut Region| {
                        let (_, precise) =
                            interaction::run_entity_ticks_with_mode(2, region, Some(&pool));
                        assert!(!precise);
                    };
                    for _ in 0..4 {
                        step(&mut region);
                    }
                    // 32 次阻尼之后速度仍超过每刻一段。/ Still more than one section per tick after 32 drag steps.
                    barrier.wait();
                    barrier.wait();
                    for _ in 0..TICKS {
                        step(&mut region);
                    }
                    barrier.wait();
                    barrier.wait();
                    assert_eq!(region.entities.len(), ROWS);
                    for (i, entity) in region.entities.iter_public().enumerate() {
                        assert!(entity.delta.x > 16.0);
                        assert!(entity.position.x > (island * 32768 + i % 64 * 3 + 700) as f64);
                    }
                });
            }
            barrier.wait();
            measure(
                if islands == 1 { "one" } else { "four" },
                islands * ROWS * TICKS,
                || {
                    barrier.wait();
                    barrier.wait();
                },
            );
            barrier.wait();
        });
    }

    let mut store = EntityStore::new();
    let mut ids = Vec::new();
    for i in 0..32768 {
        let pos = BlockPos::new(i % 8, 67, 3);
        ids.push(store.spawn(Entity::falling_block(pos, BlockState(blocks::SAND))));
    }
    let area = Aabb::new(12.0, 66.0, 2.0, 13.0, 69.0, 4.0);
    let scan = || store.for_each_in(black_box(area), &mut |_| unreachable!());
    scan();
    measure("boxes", 4096 * ids.len(), || {
        for _ in 0..4096 {
            scan();
        }
    });
    let mut store = EntityStore::new();
    ids.clear();
    for i in 0..4096 {
        ids.push(store.spawn(Entity::falling_block(
            BlockPos::new(i % 128 * 4, 67, i / 128 * 4),
            BlockState(blocks::SAND),
        )));
    }
    measure("checkout", 64 * ids.len(), || {
        for _ in 0..64 {
            for &uid in &ids {
                let row = store.take(uid).unwrap();
                store.put(black_box(row));
            }
        }
    });
}

#[path = "entity_phase_bench/registration.rs"]
mod registration;
