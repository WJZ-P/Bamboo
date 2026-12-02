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
fn list_from_env(name: &str, default: &[usize]) -> Vec<usize> {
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

fn number_from_env(name: &str, default: usize) -> usize {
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
        let mut server = Harness::new_with_island_threads(VIEW, false, 0);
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
            profiler.phase_nanos_this_tick(Phase::Entities),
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
            for _ in 0..ticks {
                let (entities, sync, whole) = scene.tick();
                entity_phase.push(entities);
                sync_phase.push(sync);
                whole_tick.push(whole);
            }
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
