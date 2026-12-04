//! 真实 Director 流水线的吞吐和阶段耗时测量（不是 `wg-perf` 的纯函数路径）。
//!
//! `cargo run --release -p mc-bamboo-game --example director_pipeline_bench -- \
//!     [--chunks N] [--threads T] [--seed S] [--no-structures] [--cold] [--label NAME]
//!     [--idle-secs S] [--second] [--terrain-mb M] [--feature-mb M] [--cache-idle-secs S]
//!     [--no-dependency-release] [--no-cold-tier] [--dump-blocks PATH] [--dump-light PATH]
//!     [--full-only] [--scopes]`
//!
//! `--features pipeline-bench ... --scopes`（不和 `--s0` 一起用）在 CSV 之后再打印一张
//! 按作用域拆开的表：各工序、各地物类型、各结构类型的独占墙钟、分配次数和字节数，
//! 都除以交付柱数。分配由本例子自己的全局分配器按线程当前作用域计。
//!
//! `--features pipeline-bench ... --scopes` (not with `--s0`) prints a per-scope table
//! after the CSV line: exclusive wall clock, allocation calls and bytes of each stage,
//! feature type and structure type, per delivered column. Allocations are counted by
//! this example's own global allocator under the thread's current scope.
//!
//! `--features pipeline-bench --example director_pipeline_bench -- --s0 reply|paced`
//! 启用独占世界线程计时和计算池空闲积分；每个模式都另起一个世界。
//! Enable exclusive world-thread timing and compute-pool idle accounting.
//!
//! `--s0 paced --paced-load-us N` 给每个整刻加 N 微秒的合成主线程忙等（缺省 0）。
//!
//! `--s0 paced --paced-load-us N` adds N microseconds of synthetic world-thread
//! busy waiting to each whole tick (default 0).
//!
//! `--full-only --dump-entities PATH` 导出不参加模拟的已交付区块的实体 NBT。
//!
//! `--full-only --dump-entities PATH` exports entity NBT from delivered, non-ticking chunks.
//!
//! `BAMBOO_POOL_DELAY_SEED=S` 给每个计算池任务按 `TaskId` + 种子注入 0–3 ms 睡眠，
//! 打乱回执到达顺序做乱序压力；不设时缺省不生效。是环境变量，不是命令行开关。
//!
//! `BAMBOO_POOL_DELAY_SEED=S` injects a 0–3 ms sleep per compute job from
//! `TaskId` + seed, scrambling reply arrival order for out-of-order stress;
//! inert by default when unset. It is an env var, not a CLI flag.
//!
//! `--director-thread`（和 `--s0 reply|paced` 一起用）= `director_mode = thread`：
//! 等待窗口里把宿主借给 Director 线程，整刻之前收回；完工组装同时进计算池。
//!
//! `--director-thread` (with `--s0 reply|paced`) is `director_mode = thread`: the
//! host is lent to the Director thread during the wait windows and recalled
//! before each whole tick; final assembly moves into the compute pool as well.
//!
//! `--terrain-mb 256 --feature-mb 64 --cache-idle-secs 0 --no-dependency-release
//! --no-cold-tier` 复现本轮改动之前的缓存行为（256 MiB / 64 MiB、不按依赖释放、
//! 不空闲释放、不压缩），用来做前后对比。
//!
//! Use those five options together to emulate the original cache policy
//! (256 MiB / 64 MiB, no dependency release, idle release or compression).
//!
//! 起一个 `World::new`（`normal` 世界、`Staged` 流水线、计算池），强加载一块
//! 正方形区块，不睡节拍器地 tick 到全部交付且计算池排空。默认先在远处跑一片同样
//! 大小的区域把计算线程暖起来（线程本地的生成器 / 结构状态只建一次），`--cold` 不暖。量每个交付区块的墙钟、
//! 进程 CPU 时间，以及 `worldgen_profile` 里各阶段（terrain / features / build_view /
//! run_features / light）、地形缓存命中、Director 快照命中、`cached_feature_run` 的
//! 命中与「每个中心被以多少个不同中心调用」。所有数字按一行 CSV 打印，方便同轮
//! 交替 A/B 比较。

use std::{
    env,
    fs::File,
    hint::black_box,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use mc_bamboo_core::ChunkPos;
use mc_bamboo_game::{
    DirectorMode, Inbound, MailBudget, World, WorldConfig,
    world_options::{LevelType, WorldGenConfig},
    worldgen::{clear_terrain_cache, terrain_cache_stats},
    worldgen_cache::{self, WorldgenCacheSettings},
    worldgen_features::{clear_feature_cache, feature_cache_usage},
    worldgen_profile,
};

#[derive(Debug)]
struct Options {
    side: usize,
    threads: Vec<usize>,
    seed: i64,
    structures: bool,
    warmup: bool,
    label: String,
    /// 交付完以后再按 50 ms 一刻空转多少秒，量闲置内存。
    /// Seconds to keep ticking at 50 ms after delivery, to measure idle memory.
    idle_secs: u64,
    /// 再强加载紧挨着的一片同样大小的区域，量边缘缓存复用后的吞吐。
    /// Also force the adjacent square, measuring throughput with frontier reuse.
    second: bool,
    /// 世界生成缓存的上限和空闲释放秒数（`--terrain-mb` / `--feature-mb` /
    /// `--cache-idle-secs`）。
    /// Worldgen cache limits and idle-release delay.
    cache: WorldgenCacheSettings,
    /// 将测区的方块状态按固定顺序写盘，供缓存策略逐字节比较。
    /// Write measured block states in fixed order for a bytewise policy comparison.
    dump_blocks: Option<PathBuf>,
    dump_light: Option<PathBuf>,
    #[cfg(feature = "pipeline-bench")]
    dump_entities: Option<PathBuf>,
    full_only: bool,
    /// `director_mode = thread`（缺省 `tick`）：`--s0` 驱动的等待窗口里把宿主借给
    /// Director 线程。
    ///
    /// `director_mode = thread` (default `tick`): lend the host to the Director
    /// thread during the `--s0` wait windows.
    director_thread: bool,
    /// 打印按作用域拆开的时间 / 分配表。
    /// Print the per-scope time / allocation table.
    #[cfg(feature = "pipeline-bench")]
    scopes: bool,
    #[cfg(feature = "pipeline-bench")]
    s0: Option<pipeline_s0::Mode>,
    #[cfg(feature = "pipeline-bench")]
    paced_load_us: u64,
}

/// 把每次分配报给 `scope_profile`；没打开记录时只多一次原子读。
///
/// Reports every allocation to `scope_profile`; one atomic load when recording is off.
#[cfg(feature = "pipeline-bench")]
mod counting_alloc {
    use std::alloc::{GlobalAlloc, Layout, System};

    use mc_bamboo_core::scope_profile::note_alloc;

    pub struct Counting;

    // SAFETY: 每个方法都原样转给 `System`，只在之前记一次数。
    // SAFETY: every method forwards to `System` unchanged after counting.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            note_alloc(layout.size());
            unsafe { System.alloc(layout) }
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            note_alloc(layout.size());
            unsafe { System.alloc_zeroed(layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            note_alloc(new_size);
            unsafe { System.realloc(ptr, layout, new_size) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }
}

#[cfg(feature = "pipeline-bench")]
#[global_allocator]
static ALLOCATOR: counting_alloc::Counting = counting_alloc::Counting;

/// 打印作用域表，按独占时间从大到小。
///
/// Print the scope table, largest exclusive time first.
#[cfg(feature = "pipeline-bench")]
fn print_scopes(label: &str, delivered: usize) {
    let mut rows = mc_bamboo_core::scope_profile::snapshot();
    rows.sort_by_key(|row| std::cmp::Reverse(row.nanos));
    let per = |value: u64| value as f64 / delivered.max(1) as f64;
    let total_ns: u64 = rows.iter().map(|row| row.nanos).sum();
    let total_allocs: u64 = rows.iter().map(|row| row.allocs).sum();
    let total_bytes: u64 = rows.iter().map(|row| row.bytes).sum();
    println!(
        "scopes,{label},delivered={delivered},total_ms_per_delivered={:.3},\
         total_allocs_per_delivered={:.0},total_kib_per_delivered={:.1}",
        per(total_ns) / 1e6,
        per(total_allocs),
        per(total_bytes) / 1024.0,
    );
    println!("scope,calls/col,excl_ms/col,time%,allocs/col,alloc%,KiB/col");
    for row in rows {
        println!(
            "{},{:.2},{:.4},{:.2},{:.1},{:.2},{:.1}",
            row.name,
            per(row.calls),
            per(row.nanos) / 1e6,
            row.nanos as f64 * 100.0 / total_ns.max(1) as f64,
            per(row.allocs),
            row.allocs as f64 * 100.0 / total_allocs.max(1) as f64,
            per(row.bytes) / 1024.0,
        );
    }
}

impl Options {
    fn parse() -> Self {
        let mut options = Self {
            side: 5,
            threads: vec![1, 2, 4, 8],
            seed: 2026,
            structures: true,
            warmup: true,
            label: "run".to_owned(),
            idle_secs: 0,
            second: false,
            cache: WorldgenCacheSettings::default(),
            dump_blocks: None,
            dump_light: None,
            #[cfg(feature = "pipeline-bench")]
            dump_entities: None,
            full_only: false,
            director_thread: false,
            #[cfg(feature = "pipeline-bench")]
            scopes: false,
            #[cfg(feature = "pipeline-bench")]
            s0: None,
            #[cfg(feature = "pipeline-bench")]
            paced_load_us: 0,
        };
        let mut args = env::args().skip(1);
        while let Some(arg) = args.next() {
            let mut value = || {
                args.next()
                    .unwrap_or_else(|| panic!("missing value for {arg}"))
            };
            match arg.as_str() {
                "--chunks" => options.side = value().parse().expect("number"),
                "--threads" => {
                    options.threads = value()
                        .split(',')
                        .map(|part| part.parse().expect("number"))
                        .collect();
                }
                "--seed" => options.seed = value().parse().expect("number"),
                "--no-structures" => options.structures = false,
                "--cold" => options.warmup = false,
                "--label" => options.label = value(),
                "--idle-secs" => options.idle_secs = value().parse().expect("number"),
                "--second" => options.second = true,
                "--terrain-mb" => options.cache.terrain_mb = value().parse().expect("number"),
                "--feature-mb" => options.cache.feature_mb = value().parse().expect("number"),
                "--cache-idle-secs" => {
                    options.cache.idle_seconds = value().parse().expect("number");
                }
                "--no-dependency-release" => worldgen_cache::set_dependency_release(false),
                "--no-cold-tier" => worldgen_cache::set_cold_tier(false),
                "--dump-blocks" => options.dump_blocks = Some(value().into()),
                "--dump-light" => options.dump_light = Some(value().into()),
                #[cfg(feature = "pipeline-bench")]
                "--dump-entities" => options.dump_entities = Some(value().into()),
                "--full-only" => options.full_only = true,
                "--director-thread" => options.director_thread = true,
                #[cfg(feature = "pipeline-bench")]
                "--scopes" => options.scopes = true,
                #[cfg(feature = "pipeline-bench")]
                "--paced-load-us" => options.paced_load_us = value().parse().expect("microseconds"),
                #[cfg(feature = "pipeline-bench")]
                "--s0" => {
                    options.s0 = Some(match value().as_str() {
                        "reply" => pipeline_s0::Mode::Reply,
                        "paced" => pipeline_s0::Mode::Paced,
                        _ => panic!("--s0 expects reply or paced"),
                    });
                }
                _ => panic!("unknown argument {arg}"),
            }
        }
        let wants_dump = options.dump_blocks.is_some() || options.dump_light.is_some();
        #[cfg(feature = "pipeline-bench")]
        let wants_dump = wants_dump || options.dump_entities.is_some();
        assert!(
            !wants_dump || options.threads.len() == 1,
            "a dump requires exactly one worker count"
        );
        #[cfg(feature = "pipeline-bench")]
        assert!(
            options.dump_entities.is_none() || options.full_only,
            "--dump-entities requires --full-only"
        );
        if options.full_only {
            assert!(
                wants_dump && !options.second,
                "--full-only requires a dump and excludes --second"
            );
        }
        #[cfg(feature = "pipeline-bench")]
        if options.s0.is_some() {
            assert!(options.side > 0, "S0 needs a nonempty square");
            assert!(
                !options.second && options.idle_secs == 0,
                "S0 measures only first delivery"
            );
            assert!(
                options.threads.iter().all(|&n| n > 0),
                "S0 needs compute workers"
            );
        }
        #[cfg(feature = "pipeline-bench")]
        assert!(
            !options.director_thread || options.s0.is_some(),
            "--director-thread requires --s0 reply|paced"
        );
        #[cfg(feature = "pipeline-bench")]
        assert!(
            options.paced_load_us == 0 || matches!(options.s0, Some(pipeline_s0::Mode::Paced)),
            "--paced-load-us requires --s0 paced"
        );
        #[cfg(feature = "pipeline-bench")]
        assert!(
            options.paced_load_us <= 1_000_000,
            "--paced-load-us cannot exceed 1000000"
        );
        #[cfg(not(feature = "pipeline-bench"))]
        assert!(
            !options.director_thread,
            "--director-thread requires the pipeline-bench feature"
        );
        options
    }
}

#[cfg(feature = "pipeline-bench")]
#[path = "support/pipeline_s0.rs"]
mod pipeline_s0;
#[path = "support/process_cpu.rs"]
mod process_cpu;
use process_cpu::process_cpu_ms;
#[path = "support/process_memory.rs"]
mod process_memory;
use process_memory::process_memory_mb;

/// 当前线程的累计 CPU 毫秒（不含等待）。
///
/// Accumulated CPU milliseconds of the current thread, excluding waits.
#[cfg(unix)]
fn thread_cpu_ms() -> f64 {
    let mut time: libc::timespec = unsafe { std::mem::zeroed() };
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut time) } != 0 {
        return 0.0;
    }
    time.tv_sec as f64 * 1000.0 + time.tv_nsec as f64 / 1_000_000.0
}

#[cfg(windows)]
fn thread_cpu_ms() -> f64 {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    process_cpu::filetime_cpu_ms(|created, exited, kernel, user| {
        // 当前线程的伪句柄无需释放。
        // The current thread pseudo-handle does not need closing.
        unsafe { GetThreadTimes(GetCurrentThread(), created, exited, kernel, user) }
    })
}

/// tick 到这批区块全部交付、计算池排空再多跑 4 刻；返回期间交付的区块数。
/// Tick until every position is delivered and the pool drained (+4 ticks).
fn settle(world: &mut World, positions: &[ChunkPos], threads: usize) -> usize {
    let mut delivered = 0usize;
    let mut quiet = 0usize;
    let deadline = Instant::now() + Duration::from_secs(1800);
    loop {
        delivered += world.tick_unpaced();
        let all_loaded = positions.iter().all(|&pos| world.is_chunk_loaded(pos));
        let idle = world.compute_in_flight() == 0;
        if all_loaded && idle {
            quiet += 1;
            if quiet >= 4 {
                return delivered;
            }
        } else {
            quiet = 0;
        }
        assert!(
            Instant::now() < deadline,
            "pipeline did not settle in 1800 s (threads={threads})"
        );
    }
}

fn request_chunks(world: &mut World, positions: &[ChunkPos], full_only: bool) {
    if full_only {
        // 对拍只交付，不让不同刻数的驱动跑不同数量的交付后模拟。
        // For parity, deliver without letting different tick counts run different simulation.
        world.load_chunks_unpaced(positions, mc_bamboo_world::ticket::FULL_CHUNK_LEVEL);
    } else {
        world.force_chunks_unpaced(positions);
    }
}

fn dump_blocks(world: &World, positions: &[ChunkPos], path: &Path) -> std::io::Result<()> {
    let mut out = BufWriter::new(File::create(path)?);
    for &pos in positions {
        for state in world.chunk_blocks_unpaced(pos).expect("delivered chunk") {
            out.write_all(&state.to_le_bytes())?;
        }
    }
    out.flush()
}

fn dump_light(world: &World, positions: &[ChunkPos], path: &Path) -> std::io::Result<()> {
    use mc_bamboo_nbt::Tag;
    let mut out = BufWriter::new(File::create(path)?);
    for &pos in positions {
        let Tag::Compound(mut root) = world
            .chunk_nbt_unpaced(pos)
            .expect("delivered chunk")
            .expect("encode delivered chunk")
        else {
            panic!("expected a compound chunk");
        };
        root.retain(|(key, _)| matches!(key.as_str(), "isLightOn" | "sections"));
        for (_, tag) in &mut root {
            if let Tag::List(sections) = tag {
                for section in sections {
                    let Tag::Compound(fields) = section else {
                        panic!("expected a compound section");
                    };
                    fields
                        .retain(|(key, _)| matches!(key.as_str(), "Y" | "BlockLight" | "SkyLight"));
                }
            }
        }
        let mut bytes = Vec::new();
        Tag::Compound(root).write_named("", &mut bytes);
        out.write_all(&bytes)?;
    }
    out.flush()
}

fn dump_requested(world: &World, positions: &[ChunkPos], options: &Options) {
    if let Some(path) = &options.dump_blocks {
        dump_blocks(world, positions, path).expect("write chunk block states");
    }
    if let Some(path) = &options.dump_light {
        dump_light(world, positions, path).expect("write chunk light");
    }
    #[cfg(feature = "pipeline-bench")]
    if let Some(path) = &options.dump_entities {
        dump_entities(world, positions, path).expect("write chunk entities");
    }
}

#[cfg(feature = "pipeline-bench")]
fn dump_entities(world: &World, positions: &[ChunkPos], path: &Path) -> std::io::Result<()> {
    let mut out = BufWriter::new(File::create(path)?);
    let mut nonempty = 0;
    for &pos in positions {
        let bytes = world
            .chunk_entity_bytes_unpaced(pos)
            .expect("delivered chunk")
            .expect("encode delivered chunk entities");
        nonempty += usize::from(!bytes.is_empty());
        let len = u32::try_from(bytes.len()).expect("entity NBT length fits in u32");
        out.write_all(&len.to_le_bytes())?;
        out.write_all(&bytes)?;
    }
    out.flush()?;
    println!(
        "entity dump: {nonempty}/{} nonempty columns",
        positions.len()
    );
    Ok(())
}

fn main() {
    let options = Options::parse();
    let total = options.side * options.side;
    let positions: Vec<ChunkPos> = (0..options.side)
        .flat_map(|x| (0..options.side).map(move |z| ChunkPos::new(x as i32, z as i32)))
        .collect();
    for &threads in &options.threads {
        clear_terrain_cache();
        clear_feature_cache();
        worldgen_profile::reset();
        #[cfg(feature = "pipeline-bench")]
        if options.s0.is_some() {
            worldgen_profile::disable();
        }
        let (inbox, receiver) = mc_bamboo_game::inbound_channel();
        let config = WorldConfig {
            view_distance: 4,
            world_gen: WorldGenConfig {
                seed: options.seed,
                level_type: LevelType::Normal,
                generate_structures: options.structures,
                ..WorldGenConfig::default()
            },
            chunk_worker_threads: threads,
            worldgen_cache: options.cache,
            // 测量不限制每刻交付数，交付节奏不成为吞吐瓶颈。
            // No per-tick delivery cap: the pacing is not part of the measurement.
            mail_budget: MailBudget {
                deliveries: 0,
                reclaims: 0,
            },
            director_mode: if options.director_thread {
                DirectorMode::Thread
            } else {
                DirectorMode::Tick
            },
            ..WorldConfig::default()
        };
        #[cfg(feature = "pipeline-bench")]
        let config = if options.s0.is_some() {
            // 只量唯一的世界线程；不让交付落到岛的 tick 线程。
            // Measure one world thread, keeping delivery off island tick workers.
            WorldConfig {
                island_threads: 0,
                islands: false,
                ..config
            }
        } else {
            config
        };
        let mut world = World::new(config, receiver);
        if options.dump_blocks.is_some() {
            // 跳过交付后的随机刻，避免墙钟时间不同引入草蔓延等变化。
            // Disable random ticks so post-delivery grass spread cannot affect parity.
            assert!(
                inbox
                    .send(Inbound::ConsoleCommand(
                        "gamerule random_tick_speed 0".into()
                    ))
                    .is_ok()
            );
            world.tick_unpaced();
        }
        let (start_rss_mb, _) = process_memory_mb();
        if options.warmup {
            // 每条计算线程第一次生成时要建自己的生成器、结构状态和模板表（一次性，
            // 长跑的服务器只付一次）。先在远处跑一片同样大小的区域把线程暖起来，
            // 再清掉全进程缓存，量的就是稳态。`--cold` 保留这笔一次性开销。
            // Each compute thread builds its own generator / structure state /
            // templates on first use (one-off in a long-running server). Warm the
            // pool on a far-away area of the same size, then clear the global
            // caches so the measurement is steady state. `--cold` keeps the cost.
            let far: Vec<ChunkPos> = positions
                .iter()
                .map(|pos| ChunkPos::new(pos.x + 4096, pos.z + 4096))
                .collect();
            request_chunks(&mut world, &far, options.full_only);
            #[cfg(feature = "pipeline-bench")]
            if options.s0.is_some() {
                pipeline_s0::warm(&mut world, &far, options.full_only);
            } else {
                settle(&mut world, &far, threads);
            }
            #[cfg(not(feature = "pipeline-bench"))]
            settle(&mut world, &far, threads);
            clear_terrain_cache();
            clear_feature_cache();
            worldgen_profile::reset();
        }
        #[cfg(feature = "pipeline-bench")]
        if let Some(mode) = options.s0 {
            worldgen_profile::disable();
            pipeline_s0::run(
                &mut world,
                &positions,
                threads,
                &options.label,
                options.full_only,
                pipeline_s0::Schedule {
                    mode,
                    director_thread: options.director_thread,
                    tick_load: Duration::from_micros(options.paced_load_us),
                },
            );
            dump_requested(&world, &positions, &options);
            continue;
        }
        let (warm_rss_mb, _) = process_memory_mb();
        #[cfg(feature = "pipeline-bench")]
        if options.scopes {
            mc_bamboo_core::scope_profile::reset();
        }
        request_chunks(&mut world, &positions, options.full_only);

        let wall_started = Instant::now();
        let cpu0 = process_cpu_ms();
        let world_cpu0 = thread_cpu_ms();
        let delivered = settle(&mut world, &positions, threads);
        let wall = wall_started.elapsed().as_secs_f64();
        let cpu_ms = process_cpu_ms() - cpu0;
        let world_cpu_ms = thread_cpu_ms() - world_cpu0;
        let p = worldgen_profile::stats();
        worldgen_profile::disable();
        #[cfg(feature = "pipeline-bench")]
        mc_bamboo_core::scope_profile::disable();
        let cache = terrain_cache_stats();
        let features = feature_cache_usage();
        let (rss_mb, _) = process_memory_mb();
        let second_per_s = if options.second {
            let side = options.side as i32;
            let next: Vec<ChunkPos> = positions
                .iter()
                .map(|pos| ChunkPos::new(pos.x + side, pos.z))
                .collect();
            world.force_chunks_unpaced(&next);
            let started = Instant::now();
            let count = settle(&mut world, &next, threads);
            count as f64 / started.elapsed().as_secs_f64()
        } else {
            0.0
        };
        let idle_until = Instant::now() + Duration::from_secs(options.idle_secs);
        while Instant::now() < idle_until {
            world.tick_unpaced();
            std::thread::sleep(Duration::from_millis(50));
        }
        let (idle_rss_mb, peak_rss_mb) = process_memory_mb();
        let after = terrain_cache_stats();
        let (idle_feature_entries, idle_feature_bytes) = feature_cache_usage();
        let ns = |v: u64| v as f64 / 1_000_000.0;
        println!(
            "{},structures={},warm={},threads={},requested={},delivered={},wall_s={:.3},\
             delivered_per_s={:.2},wall_per_delivered_ms={:.3},cpu_per_delivered_ms={:.3},\
             pool_cpu_per_delivered_ms={:.3},world_cpu_ms={:.1},\
             terrain_ms={:.3},features_ms={:.3},light_ms={:.3},\
             build_view_ms={:.3},run_features_ms={:.3},view_resolve_ms={:.3},\
             terrain_stage_calls={},feature_stage_calls={},light_stage_calls={},\
             cache_hits={},cache_misses={},cache_hit_rate={:.4},\
             snapshot_some={},snapshot_none={},snapshot_rate={:.4},\
             terrain_lookups={},terrain_hits={},terrain_misses={},\
             view_terrain_misses={},build_view_terrain_misses={},\
             feature_run_calls={},feature_run_hits={},feature_run_misses={},feature_run_hit_rate={:.4},\
             distinct_feature_centers={},feature_centers_called_once={},feature_centers_max_calls={},\
             build_view_calls={},build_view_cells={},run_features_calls={},\
             entries={},bytes_mb={:.1},cross_thread_duplicates={},\
             rss_mb={:.0},peak_rss_mb={:.0},idle_rss_mb={:.0},second_per_s={:.2},\
             cache_peak_mb={:.1},idle_entries={},idle_bytes_mb={:.1},\
             dependency_releases={},evictions={},feature_entries={},feature_mb={:.1},\
             idle_releases={},cold_entries={},cold_mb={:.1},cold_hits={},\
             start_rss_mb={:.0},warm_rss_mb={:.0},idle_feature_entries={},idle_feature_mb={:.1}",
            options.label,
            options.structures,
            options.warmup,
            threads,
            total,
            delivered,
            wall,
            delivered as f64 / wall,
            wall * 1000.0 / delivered as f64,
            cpu_ms / delivered as f64,
            (cpu_ms - world_cpu_ms) / delivered as f64,
            world_cpu_ms,
            ns(p.terrain_ns),
            ns(p.features_ns),
            ns(p.light_ns),
            ns(p.build_view_ns),
            ns(p.run_features_ns),
            ns(p.view_resolve_ns),
            p.terrain_calls,
            p.features_calls,
            p.light_calls,
            cache.hits,
            cache.misses,
            cache.hits as f64 / (cache.hits + cache.misses).max(1) as f64,
            p.snapshot_some,
            p.snapshot_none,
            p.snapshot_some as f64 / (p.snapshot_some + p.snapshot_none).max(1) as f64,
            p.terrain_lookups,
            p.terrain_hits,
            p.terrain_misses,
            p.view_terrain_misses,
            p.build_view_terrain_misses,
            p.feature_run_calls,
            p.feature_run_hits,
            p.feature_run_misses,
            p.feature_run_hits as f64 / p.feature_run_calls.max(1) as f64,
            p.distinct_feature_centers,
            p.feature_centers_called_once,
            p.feature_centers_max_calls,
            p.build_view_calls,
            p.build_view_cells,
            p.run_features_calls,
            cache.entries,
            cache.bytes as f64 / (1024.0 * 1024.0),
            cache.cross_thread_duplicates,
            rss_mb,
            peak_rss_mb,
            idle_rss_mb,
            second_per_s,
            after.peak_bytes as f64 / (1024.0 * 1024.0),
            after.entries,
            after.bytes as f64 / (1024.0 * 1024.0),
            cache.dependency_releases,
            cache.evictions,
            features.0,
            features.1 as f64 / (1024.0 * 1024.0),
            worldgen_cache::idle_releases(),
            cache.cold_entries,
            cache.cold_bytes as f64 / (1024.0 * 1024.0),
            cache.cold_hits,
            start_rss_mb,
            warm_rss_mb,
            idle_feature_entries,
            idle_feature_bytes as f64 / (1024.0 * 1024.0),
        );
        #[cfg(feature = "pipeline-bench")]
        if options.scopes {
            print_scopes(&options.label, delivered);
        }
        black_box(world.is_chunk_loaded(positions[0]));
        dump_requested(&world, &positions, &options);
    }
}
