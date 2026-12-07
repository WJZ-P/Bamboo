//! 游戏事件分发的基准：一片不监听的方块实体（漏斗、熔炉）旁边有活塞机器和一圈牛，
//! 量每刻的指令数、耗时，以及在活塞处连发游戏事件时每个事件的开销。
//!
//! 场景（已加载模式、精确驱动、一个岛）：出生区块 (0, 1) 里摆 `BENCH_STORAGE` 个漏斗和
//! 熔炉（缺省 512，16×16 一层，从 y = -60 往上叠），都走正式的 `World::set_block`，
//! 方块实体由 `on_place` → `set_block_entity` 建出来；区块 (0, 0)、(1, 0) 里
//! `BENCH_PISTONS` 个朝上的黏性活塞（缺省 32）各顶一块石头，旁边的红石块每 6 刻放上、
//! 3 刻后拿走；西边一圈栅栏里 `BENCH_COWS` 头牛（缺省 100）。`BENCH_SENSORS` 个幽匿感测体
//! （缺省 0）放在活塞旁边 8 格内，表里就有真正的监听者。
//!
//! 每个计量刻是「按节拍拨红石块 + `Harness::tick`」，读整个进程的指令数和周期数，
//! 再取这一刻 `tick` 的耗时分位数。最后在活塞处用正式的 `World::game_event` 连发
//! `BENCH_EMITS` 次 `BLOCK_ACTIVATE`（缺省 20000），量每个事件的指令数和纳秒数。
//! 打开 `oracle-samples` 特性时另跑一段计数刻：数每刻发了多少游戏事件。
//!
//! 手工跑：
//! `cargo test -p mc-bamboo-game --release --lib game_event_bench -- --ignored --nocapture --test-threads 1`
//!
//! 环境变量还有 `BENCH_WARMUP`（缺省 120 刻）、`BENCH_TICKS`（缺省 600 刻）。
//!
//! Game-event dispatch benchmark: a field of non-listening block entities
//! (hoppers and furnaces) next to a piston machine and a pen of cows. Each
//! measured tick toggles the redstone blocks on schedule and runs
//! `Harness::tick`; process-wide instructions and cycles plus tick-time
//! quantiles are printed. Then `World::game_event` fires `BLOCK_ACTIVATE` at a
//! piston many times to give the per-event cost. With the `oracle-samples`
//! feature an extra counting window reports game events per tick. Loaded
//! mode, precise driver, one island. Run by hand in release with
//! `--ignored --nocapture`.

use std::time::Instant;

use mc_bamboo_blocks::{
    BlockState, World,
    entity::{Entity, mob::MobType},
    game_event::{GameEvent, dispatch::EventContext, registry::ListenerRef},
    state::FACING,
    world::UPDATE_ALL,
};
use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::{blocks, packets::play::clientbound};
use mc_bamboo_protocol::packet::play::GameMode;

use super::{
    entity_phase_bench::{number_from_env, process_counters, quantile_ms},
    tests::{Client, Harness, SPAWN_Y, client_requesting},
};

/// 服务端和假玩家的视距。
const VIEW: i32 = 8;
/// 地面上站人的那一层。
const FLOOR: i32 = SPAWN_Y as i32;
/// 红石块放上、拿走的节拍：第 0 刻放上，第 `PERIOD / 2` 刻拿走。
const PERIOD: usize = 6;

/// 摆好的场景。
struct Scene {
    server: Harness,
    clients: Vec<Client>,
    /// 每个活塞旁边那块红石块的位置。
    switches: Vec<BlockPos>,
    /// 活塞的位置，连发事件和摘要用。
    pistons: Vec<BlockPos>,
}

impl Scene {
    fn new(storage: usize, pistons: usize, cows: usize, sensors: usize) -> Self {
        let mut server = Harness::new_with_island_threads(VIEW, true, 0);
        let client = server.join_with("bot0", client_requesting(VIEW as i8));
        server.tick();
        server.confirm_teleport(&client);
        server.load_player(&client);
        server.move_to_position(&client, Vec3::new(8.5, f64::from(FLOOR), -20.5));
        server
            .region()
            .players
            .get_mut(&client.id)
            .expect("刚进服")
            .game_mode = GameMode::Creative;
        let mut scene = Self {
            server,
            clients: vec![client],
            switches: Vec::new(),
            pistons: Vec::new(),
        };
        scene.settle();

        // 漏斗和熔炉：区块 (0, 1) 里 16×16 一层，往上叠；上层的漏斗朝下对着下层。
        // Hoppers and furnaces: 16×16 per layer in chunk (0, 1), stacked upwards.
        for index in 0..storage {
            let layer = (index / 256) as i32;
            let within = (index % 256) as i32;
            let (x, z) = (within % 16, 16 + within / 16);
            let block = if (x + z + layer) % 2 == 0 {
                blocks::HOPPER
            } else {
                blocks::FURNACE
            };
            scene.place(BlockPos::new(x, FLOOR + layer, z), BlockState(block));
        }

        // 朝上的黏性活塞顶着石头，红石块放在北边一格。
        // Upward sticky pistons each holding a stone; the switch sits one block north.
        let piston = BlockState(blocks::STICKY_PISTON).with(FACING, Direction::Up);
        for index in 0..pistons {
            let x = 2 * (index % 16) as i32;
            let z = 2 + 4 * (index / 16) as i32;
            let at = BlockPos::new(x, FLOOR, z);
            scene.place(at, piston);
            scene.place(at.offset(0, 1, 0), BlockState(blocks::STONE));
            scene.pistons.push(at);
            scene.switches.push(at.offset(0, 0, -1));
        }

        // 幽匿感测体：活塞那一排南边，离最近的活塞不到 8 格。
        // Sculk sensors just south of the piston rows, within 8 blocks of a piston.
        for index in 0..sensors {
            let at = BlockPos::new(
                1 + 8 * (index % 4) as i32,
                FLOOR,
                -2 - 2 * (index / 4) as i32,
            );
            scene.place(at, BlockState(blocks::SCULK_SENSOR));
        }

        // 西边一圈两格高的栅栏，牛按网格站在里面。
        // A two-high fence ring to the west with cows on a grid inside.
        let (west, east, north, south) = (-26, -4, -12, 12);
        for y in [FLOOR, FLOOR + 1] {
            for x in west..=east {
                scene
                    .server
                    .set_block(BlockPos::new(x, y, north), blocks::OAK_FENCE);
                scene
                    .server
                    .set_block(BlockPos::new(x, y, south), blocks::OAK_FENCE);
            }
            for z in north..=south {
                scene
                    .server
                    .set_block(BlockPos::new(west, y, z), blocks::OAK_FENCE);
                scene
                    .server
                    .set_block(BlockPos::new(east, y, z), blocks::OAK_FENCE);
            }
        }
        let side = (cows as f64).sqrt().ceil().max(1.0) as usize;
        for index in 0..cows {
            let x = f64::from(west + 2) + (index % side) as f64 * 18.0 / side as f64;
            let z = f64::from(north + 2) + (index / side) as f64 * 20.0 / side as f64;
            scene.server.spawn_entity(Entity::by_mob_type(
                MobType::Cow,
                Vec3::new(x + 0.5, f64::from(FLOOR), z + 0.5),
            ));
        }
        scene
    }

    /// 走正式的 `World::set_block`（更新邻居、`on_place` 建方块实体），效果照常发出去。
    ///
    /// Place through the real `World::set_block` and send its effects.
    fn place(&mut self, pos: BlockPos, state: BlockState) {
        let region = self.server.region();
        let effects = {
            let (mut level, ticks) = region.block_level();
            let mut world = World::new(&mut level, ticks);
            world.set_block(pos, state, UPDATE_ALL);
            world.into_effects()
        };
        crate::interaction::send_effects(region, None, &effects);
    }

    /// 一直回确认，直到连着几刻既没有新的区块批次、也没有等着交付的区块。
    fn settle(&mut self) {
        let mut quiet = 0;
        for _ in 0..1200 {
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
            quiet = if batches == 0 && self.server.world.master.host.posted_len() == 0 {
                quiet + 1
            } else {
                0
            };
            if quiet >= 5 {
                return;
            }
        }
    }

    /// 计量的一刻：按节拍拨红石块，再跑一刻；返回 `tick` 本身的纳秒数。
    fn step(&mut self, tick: usize) -> u64 {
        let phase = tick % PERIOD;
        if phase == 0 || phase == PERIOD / 2 {
            let state = if phase == 0 {
                BlockState(blocks::REDSTONE_BLOCK)
            } else {
                BlockState::AIR
            };
            for index in 0..self.switches.len() {
                self.place(self.switches[index], state);
            }
        }
        let start = Instant::now();
        self.server.tick();
        let nanos = start.elapsed().as_nanos() as u64;
        for client in &self.clients {
            client.discard_frames();
        }
        nanos
    }

    /// 表里登记着的方块实体有几个、方块实体一共几个。
    ///
    /// How many block entities are registered as listeners, out of how many.
    fn registered_block_entities(&mut self) -> (usize, usize) {
        let region = self.server.region();
        let table = &region.game_event_listeners;
        let mut registered = 0;
        let mut total = 0;
        region.block_entities.visit(|pos, _| {
            total += 1;
            registered +=
                usize::from(table.contains(pos.chunk(), pos.y >> 4, ListenerRef::BlockEntity(pos)));
        });
        (registered, total)
    }

    /// 全部实体的位置、速度、朝向和活塞那几格的方块逐位折成一个数：两个版本跑出来必须相同。
    ///
    /// Entity positions, velocities and yaw plus the piston cells folded bit for
    /// bit into one number: two builds must print the same value.
    fn digest(&mut self) -> u64 {
        let fold = |hash: u64, bits: u64| {
            (hash ^ bits)
                .wrapping_mul(0x0000_0100_0000_01b3)
                .rotate_left(29)
        };
        let entities = self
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
                ]
                .into_iter()
                .fold(0xcbf2_9ce4_8422_2325_u64, fold)
            })
            .fold(0_u64, u64::wrapping_add);
        let region = self.server.world_region();
        self.pistons
            .iter()
            .flat_map(|&at| [at, at.offset(0, 1, 0), at.offset(0, 2, 0)])
            .map(|pos| u64::from(region.chunks.block(pos).unwrap_or(0)))
            .fold(entities, fold)
    }
}

#[test]
#[ignore = "基准，用 release 手动跑"]
fn game_event_dispatch_with_block_entities() {
    let storage = number_from_env("BENCH_STORAGE", 512);
    let pistons = number_from_env("BENCH_PISTONS", 32);
    let cows = number_from_env("BENCH_COWS", 100);
    let sensors = number_from_env("BENCH_SENSORS", 0);
    let warmup = number_from_env("BENCH_WARMUP", 120);
    let ticks = number_from_env("BENCH_TICKS", 600).max(1);
    let emits = number_from_env("BENCH_EMITS", 20_000).max(1);

    let setup = Instant::now();
    let mut scene = Scene::new(storage, pistons, cows, sensors);
    let setup = setup.elapsed();
    for tick in 0..warmup {
        scene.step(tick);
    }
    let (registered, block_entities) = scene.registered_block_entities();

    let mut times = Vec::with_capacity(ticks);
    let mut table_in_use = 0;
    let counters = process_counters();
    for tick in 0..ticks {
        times.push(scene.step(warmup + tick));
        table_in_use += usize::from(!scene.server.region().game_event_listeners.is_empty());
    }
    let counters = counters.zip(process_counters()).map(|(before, after)| {
        (
            (after.0 - before.0) as f64 / ticks as f64,
            (after.1 - before.1) as f64 / ticks as f64,
        )
    });
    let digest = scene.digest();
    times.sort_unstable();
    let mean = times.iter().sum::<u64>() as f64 / times.len() as f64 / 1e6;
    let (instructions, cycles) = counters.unwrap_or((0.0, 0.0));
    println!(
        "GE-BENCH storage={storage} pistons={pistons} cows={cows} sensors={sensors} \
         block_entities={block_entities} registered={registered} table_in_use={table_in_use}/{ticks} \
         digest={digest:016x} warm={warmup} ticks={ticks} \
         insn/tick={instructions:.0} cyc/tick={cycles:.0} \
         tick p50={:.3}ms p95={:.3}ms mean={mean:.3}ms setup={:.1}s",
        quantile_ms(&times, 0.5),
        quantile_ms(&times, 0.95),
        setup.as_secs_f64(),
    );

    // 在第一个活塞处连发：走 `World::game_event` 的完整入口，和方块发事件时一样。
    // Fire at the first piston through the full `World::game_event` entry.
    let source = scene
        .pistons
        .first()
        .map_or(Vec3::new(0.5, 0.5, 0.5), |at| {
            Vec3::new(
                f64::from(at.x) + 0.5,
                f64::from(at.y) + 0.5,
                f64::from(at.z) + 0.5,
            )
        });
    let context = EventContext::for_state(BlockState(blocks::STICKY_PISTON));
    let (nanos, counters) = {
        let region = scene.server.region();
        let (mut level, block_ticks) = region.block_level();
        let mut world = World::new(&mut level, block_ticks);
        let counters = process_counters();
        let start = Instant::now();
        for _ in 0..emits {
            world.game_event(GameEvent::BlockActivate, source, context);
        }
        let nanos = start.elapsed().as_nanos() as f64 / emits as f64;
        let counters = counters.zip(process_counters()).map(|(before, after)| {
            (
                (after.0 - before.0) as f64 / emits as f64,
                (after.1 - before.1) as f64 / emits as f64,
            )
        });
        drop(world.into_effects());
        (nanos, counters)
    };
    let (instructions, cycles) = counters.unwrap_or((0.0, 0.0));
    println!(
        "GE-EMIT storage={storage} sensors={sensors} emits={emits} \
         insn/event={instructions:.0} cyc/event={cycles:.0} ns/event={nanos:.1}",
    );

    #[cfg(feature = "oracle-samples")]
    {
        // 计数段：打开对拍观测器，每个游戏事件都进 `observed`；这段不计时。
        // Counting window: the oracle observer sees every game event; not timed.
        let count_ticks = 120;
        scene.server.region().game_event_listeners.observed = Some(Vec::new());
        for tick in 0..count_ticks {
            scene.step(warmup + ticks + tick);
        }
        let events = scene
            .server
            .region()
            .game_event_listeners
            .observed
            .take()
            .map_or(0, |events| events.len());
        println!(
            "GE-COUNT storage={storage} pistons={pistons} cows={cows} sensors={sensors} \
             ticks={count_ticks} events={events} events/tick={:.2}",
            events as f64 / f64::from(count_ticks),
        );
    }
}
