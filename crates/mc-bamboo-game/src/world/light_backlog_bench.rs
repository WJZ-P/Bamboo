//! 一次改很多方块之后的光照积压：`/fill` 32,768 格、200 颗 TNT、插件那样逐格改，以及八千台
//! 一直在闪的时钟灯。量出事以后每一刻的耗时、其中光照占多少、几刻以后光照追平，再给最后的
//! 光照算一个校验值，两个版本应当相同。
//!
//! `BENCH_SCENE` 选场景（`fill-stone`、`fill-glow`、`fill-deep-air`、`fill-deep-glow`、
//! `fill-checker`、`roof`、`tnt`、`clocks`），`BENCH_REPEAT` 连着做几次，`BENCH_COUNT` 是时钟
//! 台数，`BENCH_TICKS` 是时钟场景量的刻数，`BENCH_CACHE=1` 打开红石缓存。`BENCH_FLY` 让玩家
//! 每刻飞这么多格，一直有区块进出；`BENCH_EAGER=1` 改完当场把光照全部算完，用来对校验值。
//!
//! `cargo test -p mc-bamboo-game --release --lib light_backlog_load -- --ignored --nocapture --test-threads 1`
//!
//! Light backlog after a large edit: `/fill` of 32,768 blocks, 200 TNT, a
//! block-by-block plugin edit, and eight thousand blinking clock lamps. Prints
//! each tick's time, the light share, how many ticks the light needs to catch
//! up, and a checksum of the final light. `BENCH_FLY` keeps chunks coming and
//! going; `BENCH_EAGER=1` finishes all light on the spot, for the checksum.

use std::time::Instant;

use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer, Vec3};
use mc_bamboo_data::{blocks, packets::play::clientbound};

use super::{
    DirectorMode, World, WorldConfig,
    entity_phase_bench::{number_from_env, process_counters, quantile_ms},
    tests::{Client, Harness, SPAWN_Y, client_requesting},
};
use crate::{bench::BenchWorld, profiler::Phase, server_properties::ServerProperties};

const VIEW: i32 = 8;
const FLOOR: i32 = SPAWN_Y as i32;

fn rss_mib() -> f64 {
    std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()
        .and_then(|out| {
            String::from_utf8_lossy(&out.stdout)
                .trim()
                .parse::<f64>()
                .ok()
        })
        .unwrap_or(0.0)
        / 1024.0
}

struct Scene {
    server: Harness,
    client: Client,
    light_bytes: usize,
    /// 每刻往南飞几格（`BENCH_FLY`），让每刻都有区块进出。
    ///
    /// Blocks flown south per tick (`BENCH_FLY`), so chunks come and go.
    fly: f64,
}

struct Sample {
    tick: u64,
    light: u64,
    pending: bool,
    /// 这一刻进出的区块。
    ///
    /// Chunks that came or went this tick.
    chunks: usize,
}

impl Scene {
    fn new() -> Self {
        let (inbox, receiver) = crate::inbound::channel();
        let config = WorldConfig {
            view_distance: VIEW,
            max_players: 20,
            online_mode: false,
            islands: false,
            island_threads: 0,
            chunk_worker_threads: 0,
            director_mode: DirectorMode::Tick,
            redstone_cache: number_from_env("BENCH_CACHE", 0) == 1,
            properties: ServerProperties {
                pause_when_empty_seconds: 0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut server = Harness::from_world(World::new(config, receiver), inbox);
        let client = server.join_with("bot", client_requesting(VIEW as i8));
        server.tick();
        server.confirm_teleport(&client);
        server.load_player(&client);
        server.move_to_position(&client, Vec3::new(24.5, 200.0, 8.5));
        server
            .region()
            .players
            .get_mut(&client.id)
            .expect("在场")
            .game_mode = mc_bamboo_protocol::packet::play::GameMode::Spectator;
        let mut scene = Self {
            server,
            client,
            light_bytes: 0,
            fly: 0.0,
        };
        let mut quiet = 0;
        while quiet < 10 {
            scene.server.tick();
            quiet = if scene.receive() == 0 { quiet + 1 } else { 0 };
        }
        scene
    }

    fn receive(&mut self) -> usize {
        let mut batches = 0;
        for frame in self.client.take_frames() {
            if frame.id == clientbound::CHUNK_BATCH_FINISHED {
                self.server.acknowledge_batch(&self.client, 64.0);
                batches += 1;
            } else if frame.id == clientbound::LIGHT_UPDATE {
                self.light_bytes += frame.body.len();
            }
        }
        batches
    }

    fn command(&mut self, line: &str) {
        BenchWorld::new(&mut self.server.world).console_command(line);
    }

    fn light_ns(&self) -> u128 {
        self.server
            .world
            .phase_totals_unpaced()
            .into_iter()
            .find(|(name, ..)| *name == Phase::LightUpdates.name())
            .map_or(0, |(_, _, sum)| sum)
    }

    fn tick(&mut self) -> Sample {
        if self.fly > 0.0 {
            let id = self.client.id;
            let mut at = self.server.region().players[&id].position();
            at.z += self.fly;
            crate::player_move::place_player(self.server.region(), id, at);
        }
        let light = self.light_ns();
        let started = Instant::now();
        self.server.tick();
        let tick = started.elapsed().as_nanos() as u64;
        self.receive();
        let (delivered, reclaimed) = self.server.world.islands.mailbox.counters_this_tick();
        Sample {
            tick,
            chunks: delivered + reclaimed,
            light: (self.light_ns() - light) as u64,
            pending: self.server.region().chunks.has_pending_light_updates(),
        }
    }

    fn checksum(&mut self) -> u64 {
        let region = self.server.region();
        let mut positions = region.chunks.loaded_positions();
        positions.sort_unstable();
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for pos in positions {
            for y in -5..=20 {
                for layer in [LightLayer::Sky, LightLayer::Block] {
                    let section = mc_bamboo_world::light::SectionPos::new(pos.x, y, pos.z);
                    let data = region.chunks.light().section(layer, section);
                    hash = hash.wrapping_mul(31).wrapping_add(1);
                    let Some(data) = data else { continue };
                    for index in 0..4096 {
                        let value = data.get(index & 15, index >> 8, (index >> 4) & 15);
                        hash = (hash ^ u64::from(value)).wrapping_mul(0x100_0000_01b3);
                    }
                }
            }
        }
        hash
    }
}

/// 一块 64×64 的实心石头，从地面往上 48 格，先算完光照。
fn hill(scene: &mut Scene) {
    let stone = blocks::STONE;
    for x in -8..56 {
        for z in -24..40 {
            for y in FLOOR..FLOOR + 48 {
                scene.server.set_block(BlockPos::new(x, y, z), stone);
            }
        }
    }
    scene.server.region().chunks.finish_light_updates();
    scene.server.region().chunks.take_light_changes();
    for _ in 0..3 {
        scene.tick();
    }
}

#[test]
#[ignore = "大批改方块后的光照积压 / light backlog after large edits"]
fn light_backlog_load() {
    let name = std::env::var("BENCH_SCENE").unwrap_or_else(|_| "fill-stone".to_owned());
    if name == "clocks" {
        return clocks();
    }
    let repeat = number_from_env("BENCH_REPEAT", 1);
    let mut scene = Scene::new();
    let (x, z) = (8, -8);
    let deep = FLOOR + 8;
    let open = FLOOR + 20;
    let cube = |y: i32, block: &str| {
        format!(
            "fill {x} {y} {z} {} {} {} minecraft:{block}",
            x + 31,
            y + 31,
            z + 31
        )
    };
    if name.starts_with("fill-deep") || name == "tnt" {
        hill(&mut scene);
    }
    scene.fly = number_from_env("BENCH_FLY", 0) as f64;
    if scene.fly > 0.0 {
        for _ in 0..20 {
            scene.tick();
        }
    }
    let mut samples = Vec::new();
    scene.server.world.reset_phase_totals_unpaced();
    let event = |scene: &mut Scene, round: usize| match name.as_str() {
        "fill-stone" => scene.command(&cube(open, ["stone", "air"][round % 2])),
        "fill-glow" => scene.command(&cube(open, ["glowstone", "air"][round % 2])),
        "fill-deep-air" => scene.command(&cube(deep, ["air", "stone"][round % 2])),
        "fill-deep-glow" => scene.command(&cube(deep, ["glowstone", "stone"][round % 2])),
        "roof" => scene.command(&format!(
            "fill -56 {open} -64 71 {} 63 minecraft:{}",
            open + 1,
            ["stone", "air"][round % 2]
        )),
        "fill-checker" => {
            let block = |on: bool| if on { blocks::GLOWSTONE } else { blocks::STONE };
            for i in 0..32_768 {
                let (dx, dy, dz) = (i & 31, i >> 10, (i >> 5) & 31);
                let pos = BlockPos::new(x + dx, open + dy, z + dz);
                let state = block((dx + dy + dz + round as i32) % 2 == 0);
                scene.server.set_block(pos, state);
                scene.server.region().block_changes.changed.push(pos);
            }
        }
        "tnt" => {
            for i in 0..200 {
                let (dx, dy, dz) = (i % 8, i / 64, (i / 8) % 8);
                scene.command(&format!(
                    "summon minecraft:tnt {}.5 {}.0 {}.5 {{fuse:1s}}",
                    x + dx * 4,
                    FLOOR + 48 - dy * 8,
                    z + dz * 4
                ));
            }
        }
        other => panic!("没有这个场景：{other}"),
    };
    for round in 0..repeat {
        let started = Instant::now();
        event(&mut scene, round);
        if number_from_env("BENCH_EAGER", 0) == 1 {
            scene.server.region().chunks.finish_light_updates();
        }
        let edit = started.elapsed().as_secs_f64() * 1e3;
        let before = process_counters();
        let mut settled = None;
        // 爆炸和掉落的方块过几刻才出现，安静几刻才算完。
        // Explosions come a few ticks later, so wait for some quiet ticks.
        let mut quiet = 0;
        // 飞的时候跑满固定刻数，停在同一处，校验值才能比。
        // While flying, a fixed number of ticks ends at the same place.
        while quiet < 8 || scene.fly > 0.0 && samples.len() < 40 {
            let sample = scene.tick();
            let busy = sample.pending;
            samples.push(sample);
            quiet = if busy { 0 } else { quiet + 1 };
            if !busy && settled.is_none() {
                settled = Some(samples.len());
            } else if busy {
                settled = None;
            }
        }
        let instructions = before.zip(process_counters()).map_or(0, |(a, b)| b.0 - a.0);
        println!(
            "light round={round} edit_ms={edit:.1} minstr={:.1}",
            instructions as f64 / 1e6
        );
        println!(
            "  ticks (total/light ms): {}",
            samples
                .iter()
                .map(|s| format!(
                    "{:.1}/{:.1}{}",
                    s.tick as f64 / 1e6,
                    s.light as f64 / 1e6,
                    match (s.pending, s.chunks) {
                        (false, 0) => String::new(),
                        (true, 0) => "*".to_owned(),
                        (pending, chunks) => format!("{}+{chunks}", if pending { "*" } else { "" }),
                    }
                ))
                .collect::<Vec<_>>()
                .join(" ")
        );
        // 没追平的刻按至少 50 ms 算，得到玩家看见最后一批光照的时间。
        let pending_ticks = settled.unwrap_or(samples.len());
        let latency: f64 = samples[..pending_ticks]
            .iter()
            .map(|s| (s.tick as f64 / 1e6).max(50.0))
            .sum();
        let max = samples.iter().map(|s| s.tick).max().unwrap_or(0);
        let light = samples.iter().map(|s| s.light).max().unwrap_or(0);
        let sum: u64 = samples.iter().map(|s| s.light).sum();
        println!(
            "light-backlog scene={name} round={round} max_tick_ms={:.1} max_light_ms={:.1} \
             light_total_ms={:.1} settled_ticks={pending_ticks} settled_wall_ms={latency:.0} \
             rss_mib={:.0}",
            max as f64 / 1e6,
            light as f64 / 1e6,
            sum as f64 / 1e6,
            rss_mib()
        );
        samples.clear();
    }
    if scene.fly > 0.0 {
        scene.fly = 0.0;
        for _ in 0..200 {
            scene.tick();
        }
    }
    println!(
        "light-backlog scene={name} checksum={:016x} light_update_bytes={}",
        scene.checksum(),
        scene.light_bytes
    );
}

/// `tools/bench-vs/stress.py` 的 `clocks`：每台由两个侦测器驱动 12 格红石线和一盏灯。
fn clocks() {
    let count = number_from_env("BENCH_COUNT", 8000) as i32;
    let ticks = number_from_env("BENCH_TICKS", 600);
    let mut scene = Scene::new();
    let chunks: Vec<ChunkPos> = (-4..=6)
        .flat_map(|x| (-4..=4).map(move |z| ChunkPos::new(x, z)))
        .collect();
    scene.server.ensure_loaded(&chunks);
    for i in 0..count {
        let x = 24 - 80 + 16 * (i % 10);
        let z = 8 - 60 + 3 * ((i / 10) % 40);
        let y = 220 + 5 * (i / 400);
        for line in [
            format!(
                "fill {} {} {z} {} {} {z} stone",
                x + 2,
                y - 1,
                x + 13,
                y - 1
            ),
            format!(
                "fill {} {y} {z} {} {y} {z} redstone_wire[east=side,west=side]",
                x + 2,
                x + 13
            ),
            format!("setblock {} {y} {z} redstone_lamp", x + 14),
            format!("setblock {} {y} {z} observer[facing=west]", x + 1),
            format!("setblock {x} {y} {z} observer[facing=east]"),
        ] {
            scene.command(&line);
        }
        if i % 200 == 199 {
            scene.tick();
        }
    }
    for _ in 0..200 {
        scene.tick();
    }
    scene.server.world.reset_phase_totals_unpaced();
    let before = process_counters();
    let mut peak = 0.0_f64;
    let mut pending = 0;
    let mut samples = Vec::new();
    for tick in 0..ticks {
        let sample = scene.tick();
        pending += usize::from(sample.pending);
        samples.push(sample);
        if tick % 20 == 0 {
            peak = peak.max(rss_mib());
        }
    }
    let instructions = before.zip(process_counters()).map_or(0, |(a, b)| b.0 - a.0);
    let mut total: Vec<u64> = samples.iter().map(|s| s.tick).collect();
    let mut light: Vec<u64> = samples.iter().map(|s| s.light).collect();
    let mean = |v: &[u64]| v.iter().sum::<u64>() as f64 / v.len() as f64 / 1e6;
    total.sort_unstable();
    light.sort_unstable();
    let started = Instant::now();
    scene.server.region().chunks.finish_light_updates();
    println!(
        "light-backlog scene=clocks count={count} ticks={ticks} mean_ms={:.2} p50_ms={:.2} \
         p99_ms={:.2} max_ms={:.2} light_mean_ms={:.2} light_max_ms={:.2} pending_ticks={pending} \
         peak_rss_mib={peak:.0} minstr={:.1} finish_ms={:.1}",
        mean(&total),
        quantile_ms(&total, 0.5),
        quantile_ms(&total, 0.99),
        quantile_ms(&total, 1.0),
        mean(&light),
        quantile_ms(&light, 1.0),
        instructions as f64 / ticks as f64 / 1e6,
        started.elapsed().as_secs_f64() * 1e3,
    );
    scene.settle_after_clocks();
}

impl Scene {
    /// 关灯：拆掉所有侦测器以后光照能追平。
    fn settle_after_clocks(&mut self) {
        let positions = self.server.region().chunks.loaded_positions();
        assert!(!positions.is_empty());
        self.settle_within(400);
    }

    fn settle_within(&mut self, ticks: usize) {
        for _ in 0..ticks {
            if !self.tick().pending {
                return;
            }
        }
    }
}
