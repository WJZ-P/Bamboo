//! 玩过的地图上的实体刻固定负载。
//!
//! 地图由环境变量 `BENCH_PLAYED_MAP` 给出（一份飞过、存过盘的主世界存档，种子和生成设置
//! 都从存档读）。先把它整个复制进临时目录，再按存档开服：一个岛，区块读盘和解码都在世界
//! 线程上做（内联执行器），自然刷怪打开。实体驱动缺省是精确驱动，`BENCH_ENTITY_THREADS`
//! 给大于 1 的数时换成并行驱动。20 名创造模式假玩家按压测的 `spread` 飞行路线分在出生点
//! 周围 20 个方向上，离出生点 `BENCH_RADIUS` 格（缺省 320），停在空中不动。等区块和实体
//! 都读完、热身 `BENCH_WARMUP` 刻（缺省 400）以后量 `BENCH_TICKS` 刻（缺省 600）的进程
//! 指令数、世界线程分配次数和墙钟。每刻回确认、丢掉发出去的字节，和 `entity_phase_bench`
//! 一样。读完和热身阶段每一刻都先等区块 IO 做完手上的请求，所以每次跑的负载逐位相同，
//! 结尾打印的随机数种子和实体指纹可以拿来核对。
//!
//! 手工跑：
//! `BENCH_PLAYED_MAP=<存档> cargo test -p mc-bamboo-game --release --lib played_map_entities -- --ignored --nocapture --test-threads 1`
//!
//! Entity ticks on a played map, a fixed load. `BENCH_PLAYED_MAP` names an
//! overworld save that was flown over and saved (seed and generation
//! settings come from the save). The save is copied to a temporary directory
//! and opened: one island, chunk reads and decoding on the world thread (the
//! inline executor), natural spawning on. The exact entity driver is the
//! default; `BENCH_ENTITY_THREADS` above 1 switches to the parallel driver.
//! Twenty creative bots hover along the load test's `spread` flight
//! directions, `BENCH_RADIUS` blocks (default 320) from spawn. Once chunks and
//! entities are in and `BENCH_WARMUP` ticks (default 400) have warmed up,
//! `BENCH_TICKS` ticks (default 600) are measured: process instructions,
//! world-thread allocations and wall time. Loading and warm-up ticks wait for
//! chunk IO to finish its requests first, so every run carries the same load
//! bit for bit; the random seed and entity fingerprint printed at the end
//! check that.

use std::{
    f64::consts::TAU,
    path::{Path, PathBuf},
    time::Instant,
};

use mc_bamboo_blocks::LevelRandom;
use mc_bamboo_core::Vec3;
use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_protocol::packet::play::GameMode;

use super::{
    DirectorMode, World, WorldConfig,
    entity_phase_bench::{number_from_env, process_counters},
    tests::{Client, Harness, client_requesting},
};
use crate::{alloc_count, server_properties::ServerProperties};

const SEED: i64 = 0x5eed;
const VIEW: i32 = 10;
const BOTS: usize = 20;
/// 停在离地面足够高的地方，路线上的山和树都碰不到。
/// High enough above the route's hills and trees.
const HOVER_Y: f64 = 160.0;

pub(super) fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("建临时存档目录");
    for entry in std::fs::read_dir(from).expect("读存档目录") {
        let entry = entry.expect("读存档目录项");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("存档目录项的类型").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("复制存档文件");
        }
    }
}

/// 给这一刻收到的每一批回确认，返回这一刻收到的区块数。
/// Acknowledge every batch of this tick; returns the chunks received this tick.
fn acknowledge(server: &Harness, clients: &[Client]) -> usize {
    let mut chunks = 0;
    for client in clients {
        let ids = client.take_ids();
        chunks += ids
            .iter()
            .filter(|&&id| id == clientbound::LEVEL_CHUNK_WITH_LIGHT)
            .count();
        for _ in ids
            .iter()
            .filter(|&&id| id == clientbound::CHUNK_BATCH_FINISHED)
        {
            server.acknowledge_batch(client, 64.0);
        }
    }
    chunks
}

/// 等区块 IO 把手上的请求全部做完、回执都进了信箱，再推一刻。读盘的回执哪一刻到
/// 取决于 IO 线程跑得多快；不等的话，区块和实体哪一刻进世界每次不同，负载就不固定。
///
/// Wait until chunk IO has finished every request and posted its replies,
/// then tick. Without this, the tick a read reply lands in depends on the IO
/// thread's speed, and the load would differ from run to run.
pub(super) fn tick_after_io(server: &mut Harness) {
    for host in server.world.master.host.iter() {
        while host.io().is_some_and(|io| io.in_flight_requests() > 0) {
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
    }
    server.tick();
}

/// 实体表的指纹：个数、位置和朝向逐位混在一起。两次跑出来一样才说明负载是固定的。
/// A fingerprint of the entity table: count, positions and rotations bit by bit.
fn fingerprint(world: &World) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut mix = |value: u64| hash = (hash ^ value).wrapping_mul(0x100_0000_01b3);
    for public in world.islands.region.entities.iter_public() {
        mix(public.uid as u64);
        mix(public.position.x.to_bits());
        mix(public.position.y.to_bits());
        mix(public.position.z.to_bits());
        mix(u64::from(public.yaw.to_bits()));
    }
    hash
}

#[test]
#[ignore = "玩过的地图上的实体刻 / entity ticks on a played map"]
fn played_map_entities() {
    let map = PathBuf::from(std::env::var("BENCH_PLAYED_MAP").expect("BENCH_PLAYED_MAP 给出存档"));
    let radius = number_from_env("BENCH_RADIUS", 320) as f64;
    let copy = std::env::temp_dir().join(format!("played-map-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&copy);
    copy_dir(&map, &copy);
    let (inbox, receiver) = crate::inbound::channel();
    let config = WorldConfig {
        view_distance: VIEW,
        max_players: 64,
        online_mode: false,
        world_dir: Some(copy.clone()),
        islands: false,
        island_threads: 0,
        entity_threads: number_from_env("BENCH_ENTITY_THREADS", 0),
        chunk_worker_threads: 0,
        director_mode: DirectorMode::Tick,
        properties: ServerProperties {
            pause_when_empty_seconds: 0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut server = Harness::from_world(World::new(config, receiver), inbox);
    // 真地形的世界缺省把解码和生成放进计算池，回执哪一刻到取决于池子跑得多快。
    // 这里改回内联执行器：读盘解码都在世界线程上做完，每次同一刻进世界。
    // A real-terrain world decodes and generates in the compute pool by
    // default, so replies land whenever the pool gets there. Go back to the
    // inline executor: decoding finishes on the world thread, on the same tick
    // every run.
    server.world.master.host.set_compute_threads(0);
    // 测试世界默认关掉的自然刷怪在这里打开：玩过的地图上大半实体是刷出来的怪。
    // Natural spawning, off in test worlds, is back on: most entities on a
    // played map are spawned monsters.
    let _ = server
        .world
        .master
        .global
        .rules_mut()
        .assign(mc_bamboo_data::gamerules::SPAWN_MOBS, "true");
    server.world.publish_global();
    let region = &mut server.world.islands.region;
    region.random = LevelRandom::new(SEED);
    region.sound_seed_generator = LevelRandom::new(SEED);
    region.entities.set_entity_seeds(SEED);
    let spawn = server.world.master.global.state().spawn.pos;
    let clients: Vec<Client> = (0..BOTS)
        .map(|index| server.join_with(&format!("bot{index}"), client_requesting(VIEW as i8)))
        .collect();
    server.tick();
    for (index, client) in clients.iter().enumerate() {
        server.confirm_teleport(client);
        server.load_player(client);
        let angle = TAU * index as f64 / BOTS as f64;
        let position = Vec3::new(
            f64::from(spawn.x) + 0.5 + radius * angle.cos(),
            HOVER_Y,
            f64::from(spawn.z) + 0.5 + radius * angle.sin(),
        );
        server.move_to_position(client, position);
        server
            .region()
            .players
            .get_mut(&client.id)
            .expect("刚进服")
            .game_mode = GameMode::Creative;
    }
    // 每人都收齐视距里的区块，再连着 40 刻没有新区块，才算读完。
    // Every bot has its view's chunks and 40 ticks pass without new ones.
    let wanted = BOTS * ((2 * VIEW + 1) * (2 * VIEW + 1)) as usize;
    let mut received = 0;
    let mut quiet = 0;
    let mut settle = 0;
    while received < wanted || quiet < 40 {
        tick_after_io(&mut server);
        settle += 1;
        let chunks = acknowledge(&server, &clients);
        received += chunks;
        quiet = if chunks == 0 { quiet + 1 } else { 0 };
        assert!(settle < 20_000, "区块一直没发完：{received} / {wanted}");
        if std::env::var_os("BENCH_TRACE").is_some() {
            eprintln!(
                "trace settle={settle} chunks={received} entities={} rng={} print={:016x}",
                server.world.islands.region.entities.len(),
                server.world.islands.region.random.source().seed(),
                fingerprint(&server.world)
            );
        }
    }
    let warmup = number_from_env("BENCH_WARMUP", 400);
    for warm in 0..warmup {
        tick_after_io(&mut server);
        acknowledge(&server, &clients);
        for client in &clients {
            client.discard_frames();
        }
        if std::env::var_os("BENCH_TRACE").is_some() {
            eprintln!(
                "trace warm={warm} entities={} rng={} print={:016x}",
                server.world.islands.region.entities.len(),
                server.world.islands.region.random.source().seed(),
                fingerprint(&server.world)
            );
        }
    }
    let entities_before = server.world.islands.region.entities.len();
    eprintln!("played map ready settle={settle} chunks={received} entities={entities_before}");
    let before = process_counters();
    let start = Instant::now();
    let ticks = number_from_env("BENCH_TICKS", 600);
    let ((), alloc) = alloc_count::allocations(|| {
        for _ in 0..ticks {
            server.tick();
            acknowledge(&server, &clients);
            for client in &clients {
                client.discard_frames();
            }
        }
    });
    let us = start.elapsed().as_micros();
    let ins = before.zip(process_counters()).map(|(a, b)| b.0 - a.0);
    let region = &server.world.islands.region;
    eprintln!(
        "played ticks={ticks} ins={ins:?} alloc={alloc} us={us} entities={} rng={} print={:016x}",
        region.entities.len(),
        region.random.source().seed(),
        fingerprint(&server.world)
    );
    server.shut_down();
    let _ = std::fs::remove_dir_all(&copy);
}
