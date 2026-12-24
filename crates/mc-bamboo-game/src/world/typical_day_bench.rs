//! 平常生存服的一刻，固定负载。
//!
//! 地图是 `tools/mc-bamboo-loadtest/typical-day.py build` 建好的那份模板，六种基地各有玩家。
//! `BENCH_TYPICAL_DAY` 给出模板目录。先复制一份再开服：一个岛，读盘和解码都在世界线程上做，
//! 自然刷怪打开，实体驱动和生物的降频照 `bamboo.toml` 的缺省值（`BENCH_EXACT=1` 换成精确驱动）。
//! 前 `BENCH_PLAYERS` 名玩家（缺省 12，正好六种基地各一处）从存档里自己的位置进服，在两格宽的
//! 圈里走动，挖了又填，隔一会儿开一次箱子。同一份模板每次跑的负载逐位相同，`BENCH_DIGEST=1`
//! 把收到的全部字节、实体、容器和随机源折进指纹（这时不看耗时）。`BENCH_TIME` 是时刻（缺省
//! 14000，夜里）。
//!
//! `BENCH_TYPICAL_DAY=<模板> cargo test -p mc-bamboo-game --release --lib typical_day -- --ignored --nocapture --test-threads 1`
//!
//! One tick of an ordinary survival server, a fixed load: the map built by
//! `typical-day.py build`, one island, the default entity settings. The first `BENCH_PLAYERS`
//! players join where they were saved, walk, dig and refill, and open a chest now and then.
//! `BENCH_DIGEST=1` folds every received byte, entity, container and random source into a
//! fingerprint.

use std::{path::PathBuf, time::Instant};

use mc_bamboo_blocks::LevelRandom;
use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
use mc_bamboo_data::packets::play::{clientbound, serverbound};
use mc_bamboo_protocol::{
    codec::Reader,
    packet::play::{PlayRequest, PlayerActionKind},
};
use uuid::Uuid;

use super::{
    DirectorMode, World, WorldConfig,
    entity_phase_bench::{number_from_env, process_counters, quantile_ms},
    machine_bench::fold,
    played_map_bench::{copy_dir, tick_after_io},
    tests::{Client, Harness, client_requesting},
};
use crate::{bench::BenchWorld, server_properties::ServerProperties};

const SEED: i64 = 0x5eed;
const VIEW: i32 = 10;

struct Bot {
    client: Client,
    home: Vec3,
    digging: Option<BlockPos>,
}

/// 照客户端回该回的包，返回收到的区块数。
fn answer(server: &Harness, bots: &[Bot], hash: &mut Option<u64>) -> usize {
    let mut chunks = 0;
    for bot in bots {
        for frame in bot.client.take_frames() {
            if let Some(hash) = hash {
                *hash = fold(*hash, frame.id as u64);
                for chunk in frame.body.chunks(8) {
                    let mut word = [0; 8];
                    word[..chunk.len()].copy_from_slice(chunk);
                    *hash = fold(*hash, u64::from_le_bytes(word));
                }
            }
            match frame.id {
                clientbound::LEVEL_CHUNK_WITH_LIGHT => chunks += 1,
                clientbound::CHUNK_BATCH_FINISHED => server.acknowledge_batch(&bot.client, 64.0),
                clientbound::PLAYER_POSITION => {
                    let id = Reader::new(&frame.body).varint().expect("传送编号");
                    server.request(
                        &bot.client,
                        PlayRequest::AcceptTeleportation {
                            id,
                            x: bot.home.x,
                            y: bot.home.y,
                            z: bot.home.z,
                            yaw: 0.0,
                            pitch: 0.0,
                        },
                    );
                }
                _ => {}
            }
        }
    }
    chunks
}

fn use_on(server: &Harness, client: &Client, pos: BlockPos, sequence: i32) {
    server.request(
        client,
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos,
            face: Direction::Up,
            cursor: (0.5, 1.0, 0.5),
            inside: false,
            world_border_hit: false,
            sequence,
        },
    );
}

/// 一名玩家这一刻的输入。
fn play(server: &Harness, bot: &mut Bot, index: usize, tick: i32) {
    let t = tick + index as i32 * 7;
    let client = &bot.client;
    // 走八秒、停四秒。 / Walk for eight seconds, rest for four.
    if t % 240 < 160 || t % 20 == 0 {
        let angle = f64::from(t.min(t / 240 * 240 + 160)) * 0.1;
        server.request(
            client,
            PlayRequest::MovePlayer {
                position: Some(Vec3::new(
                    bot.home.x + 2.0 * angle.cos(),
                    bot.home.y,
                    bot.home.z + 2.0 * angle.sin(),
                )),
                rotation: Some((angle.to_degrees() as f32 % 360.0, 10.0)),
                on_ground: true,
                horizontal_collision: false,
            },
        );
    }
    let chest = BlockPos::containing(bot.home).below();
    let action = |action, pos| PlayRequest::PlayerAction {
        action,
        pos,
        face: Direction::Up,
        sequence: t,
    };
    let round = t / 40;
    match t % 40 {
        3 if round % 8 == 0 => use_on(server, client, chest, t),
        2 if round % 8 == 1 => {
            server.request(client, PlayRequest::ContainerClose { container_id: 1 });
        }
        5 if round % 8 != 0 => {
            let target = chest.offset(
                [3, -3, 0, 0][round as usize % 4],
                0,
                [0, 0, 3, -3][round as usize % 4],
            );
            bot.digging = Some(target);
            server.request(client, PlayRequest::SetCarriedItem { slot: 1 });
            server.request(client, action(PlayerActionKind::StartDestroyBlock, target));
        }
        9 => {
            if let Some(target) = bot.digging {
                server.request(client, action(PlayerActionKind::StopDestroyBlock, target));
            }
        }
        25 => {
            if let Some(target) = bot.digging.take() {
                server.request(client, PlayRequest::SetCarriedItem { slot: 0 });
                use_on(server, client, target.below(), t);
            }
        }
        _ => {}
    }
    server.request(client, PlayRequest::Other(serverbound::CLIENT_TICK_END));
}

fn fold_world(world: &World, mut hash: u64) -> u64 {
    let region = &world.islands.region;
    for public in region.entities.iter_public() {
        for bits in [
            public.uid as u64,
            public.position.x.to_bits(),
            public.position.y.to_bits(),
            public.position.z.to_bits(),
            public.delta.x.to_bits(),
            public.delta.y.to_bits(),
            public.delta.z.to_bits(),
            u64::from(public.yaw.to_bits()),
        ] {
            hash = fold(hash, bits);
        }
    }
    hash = fold(hash, region.random.source().seed() as u64);
    hash = fold(hash, region.sound_seed_generator.source().seed() as u64);
    for (pos, entry) in &region.containers {
        hash = fold(hash, pos.x as u64 ^ ((pos.z as u64) << 32));
        for slot in &entry.slots {
            hash = fold(hash, slot.item as u64 ^ ((slot.count as u64) << 32));
        }
    }
    hash
}

/// 存档里 `Bot0000` 起的玩家：UUID 和档案原文。
fn saved_players(root: &std::path::Path, count: usize) -> Vec<(String, Uuid, Vec<u8>)> {
    let cache = std::fs::read(root.join("usercache.json")).expect("usercache.json");
    let cache: serde_json::Value = serde_json::from_slice(&cache).expect("usercache.json");
    let mut found: Vec<_> = cache
        .as_array()
        .expect("名单")
        .iter()
        .filter_map(|entry| {
            let name = entry["name"].as_str()?;
            let uuid = entry["uuid"].as_str()?;
            let file = root.join(format!("world/players/data/{uuid}.dat"));
            let data = name
                .starts_with("Bot")
                .then(|| std::fs::read(file).ok())??;
            Some((name.to_owned(), Uuid::parse_str(uuid).ok()?, data))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found.truncate(count);
    found
}

#[test]
#[ignore = "平常生存服的一刻 / an ordinary survival tick"]
fn typical_day() {
    let root =
        PathBuf::from(std::env::var("BENCH_TYPICAL_DAY").expect("BENCH_TYPICAL_DAY 给出模板"));
    let copy = std::env::temp_dir().join(format!("typical-day-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&copy);
    copy_dir(&root.join("world"), &copy);
    let performance = number_from_env("BENCH_EXACT", 0) == 0;
    let digest = number_from_env("BENCH_DIGEST", 0) == 1;
    let (inbox, receiver) = crate::inbound::channel();
    let config = WorldConfig {
        view_distance: VIEW,
        max_players: 200,
        online_mode: false,
        enforce_secure_profile: false,
        world_dir: Some(copy.clone()),
        islands: false,
        island_threads: 0,
        entity_threads: if performance {
            number_from_env("BENCH_ENTITY_THREADS", 7)
        } else {
            0
        },
        max_entity_collisions: if performance { 8 } else { 0 },
        mob_throttle_distance: if performance { 32 } else { 0 },
        mob_sleep_distance: if performance { 64 } else { 0 },
        mob_pathfinding_phase: performance,
        mob_pathfinding_fail_cooldown: performance,
        villager_lobotomize: performance,
        villager_sleep_brain_interval: if performance { 5 } else { 0 },
        chunk_worker_threads: 0,
        director_mode: DirectorMode::Tick,
        properties: ServerProperties {
            pause_when_empty_seconds: 0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut server = Harness::from_world(World::new(config, receiver), inbox);
    // 读盘解码都在世界线程上做完，每次同一刻进世界（见 `played_map_bench`）。
    server.world.master.host.set_compute_threads(0);
    let rules = server.world.master.global.rules_mut();
    let _ = rules.assign(mc_bamboo_data::gamerules::SPAWN_MOBS, "true");
    server.world.publish_global();
    let time = number_from_env("BENCH_TIME", 14000);
    BenchWorld::new(&mut server.world).console_command(&format!("time set {time}"));
    let region = &mut server.world.islands.region;
    region.random = LevelRandom::new(SEED);
    region.sound_seed_generator = LevelRandom::new(SEED);
    region.entities.set_entity_seeds(SEED);
    let players = saved_players(&root, number_from_env("BENCH_PLAYERS", 12));
    let mut bots: Vec<Bot> = Vec::new();
    for (name, uuid, data) in players {
        let client = server.join_uuid_with_files(&name, uuid, Some(data), None);
        server.request(
            &client,
            PlayRequest::ClientInformation(client_requesting(VIEW as i8)),
        );
        bots.push(Bot {
            client,
            home: Vec3::default(),
            digging: None,
        });
    }
    server.tick();
    for bot in &mut bots {
        let player = &server.region().players[&bot.client.id];
        let at = player.position();
        // 箱子嵌在基地正中东西各四格的地里，玩家站在它上面走圈。
        let center = (at.x / 640.0).round() * 640.0 + 8.0;
        let side = if at.x < center { -4.0 } else { 4.0 };
        bot.home = Vec3::new(
            center + side + 0.5,
            70.0,
            (at.z / 640.0).round() * 640.0 + 8.5,
        );
        server.load_player(&bot.client);
    }
    let mut none = None;
    let wanted = bots.len() * ((2 * VIEW + 1) * (2 * VIEW + 1)) as usize;
    let (mut received, mut quiet, mut settle) = (0, 0, 0);
    while quiet < 40 {
        let chunks = answer(&server, &bots, &mut none);
        tick_after_io(&mut server);
        received += chunks;
        settle += 1;
        quiet = if chunks == 0 { quiet + 1 } else { 0 };
        assert!(settle < 20_000, "区块一直没发完");
    }
    assert!(received * 10 > wanted * 9, "只收到 {received} 个区块");
    let warmup = number_from_env("BENCH_WARMUP", 400) as i32;
    let ticks = number_from_env("BENCH_TICKS", 1200) as i32;
    for tick in 0..warmup {
        for (index, bot) in bots.iter_mut().enumerate() {
            play(&server, bot, index, tick);
        }
        tick_after_io(&mut server);
        answer(&server, &bots, &mut none);
    }
    let mut hash = digest.then_some(0xcbf2_9ce4_8422_2325_u64);
    let mut times = Vec::with_capacity(ticks as usize);
    let entities = server.world.islands.region.entities.len();
    let before = process_counters();
    for tick in warmup..warmup + ticks {
        for (index, bot) in bots.iter_mut().enumerate() {
            play(&server, bot, index, tick);
        }
        let start = Instant::now();
        server.tick();
        times.push(start.elapsed().as_nanos() as u64);
        answer(&server, &bots, &mut hash);
        if let Some(value) = hash {
            hash = Some(fold_world(&server.world, value));
        }
    }
    let after = process_counters();
    let mean = times.iter().sum::<u64>() as f64 / times.len() as f64 / 1e6;
    times.sort_unstable();
    let per_tick = |a: u64, b: u64| (b - a) as f64 / f64::from(ticks) / 1e6;
    let counters = before.zip(after).map_or(String::new(), |(a, b)| {
        format!(
            "ins/tick={:.3}M cycles/tick={:.3}M ",
            per_tick(a.0, b.0),
            per_tick(a.1, b.1)
        )
    });
    let world = &server.world;
    eprintln!(
        "typical day players={} entities={entities}->{} {counters}mean={mean:.3} p50={:.3} p99={:.3} max={:.3} rng={} digest={:016x}",
        bots.len(),
        world.islands.region.entities.len(),
        quantile_ms(&times, 0.5),
        quantile_ms(&times, 0.99),
        quantile_ms(&times, 1.0),
        world.islands.region.random.source().seed(),
        hash.unwrap_or(0),
    );
    // 停服写下的（和没写的）对不对：每个区块盘上读出来的和停服前内存里的比。
    // Did the shutdown write, and skip, the right chunks? Compare each one on disk
    // with what memory held.
    server.world.master.host.record_reclaimed(false);
    server.shut_down();
    let (compared, unloads) =
        super::unload_save_tests::compare_with_disk(&mut server, mc_bamboo_core::DimId::Overworld);
    eprintln!("shutdown {unloads:?}, {compared} chunks match the disk");
    let _ = std::fs::remove_dir_all(&copy);
}
