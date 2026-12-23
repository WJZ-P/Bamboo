//! 假玩家压测工具和基线脚本用的内置服务端。
//!
//! ```text
//! bamboo-loadtest --addr 127.0.0.1:25565 --bots 50 --pattern walk --layout spread \
//!                 --duration 60 --ramp 5 [--speed 4.3] [--json <文件>]
//!     在 5 秒里陆续连上 50 名假玩家，跑 60 秒，结束时打印客户端一侧的统计
//! bamboo-loadtest --scenario dims-3 [--dim-bots 12,6,2] [--duration 90]
//!     跟运行同场景和人数分配的 serve 一起用，假玩家按三段人数分到三个维度
//! bamboo-loadtest serve --addr 127.0.0.1:25565 [--max-players 500] [--view-distance 8]
//!                       [--world-dir <目录>] [--chunk-worker-threads <N>]
//!                       [--scenario <名字>] [--dim-bots 12,6,2] [--director-mode tick|thread]
//!                       [--session-server <本机假会话服务的地址>]
//!                       [--server-defaults]
//!     用放开人数上限的 Bamboo 服务端起服，供基线脚本使用。缺省是嵌入用法的
//!     `ServerConfig::default()`（生物和实体按官方逐位一致的精确配置）；加
//!     `--server-defaults` 换成 `bamboo.toml` 的缺省（性能优先：实体线程自动、推挤上限、
//!     降频 / 休眠、寻路阶段、村民降频），用来量新旧缺省的差别
//! bamboo-loadtest tick-bench --scenario spread-16 [--warm 400] [--ticks 2400] [--redstone-cache]
//!     不连网、不睡节拍，在本进程里把场景推进固定刻数，报每刻墙钟、各阶段耗时和分配次数
//! bamboo-loadtest wait-join --addr 127.0.0.1:43001 [--timeout 600] [--client-view-distance 10]
//!     反复尝试进服，直到收到出生位置和第一个区块，打印一行 JSON（量冷启动用，任何服务端都行）
//! bamboo-loadtest join-bench --addr 127.0.0.1:43001 [--bots 1] [--ramp 0] [--rtt 100] [--mbps 10] \
//!                            [--client-view-distance 10] [--teleport 5000,5000] [--json <文件>]
//!                            [--together 'tp @a 0 90 0;each:spawnpoint;leave' [--every 4]]
//!     按原版客户端的限速和模拟的时延、带宽进服，报登录各段、地形各圈到齐和传送后的耗时（毫秒）；
//!     `--together` 让全员铺满以后同一时刻做同一件事，隔 `--every` 秒做下一件
//! ```
//!
//! 同机对比（`tools/bench-vs/`）另外用到的客户端选项，缺省都不打开、不改原有行为：
//! `--client-view-distance`、`--spots <区块间距>:<每处人数>`（`--spot-y`、`--spot-at`）、
//! `--probe-command` / `--probe-token` / `--probe-every`、`--probe-dig <秒>`（隔这么久挖一格，量到
//! `block_changed_ack` 的往返）、`--script <文件>`（`--script-rate`、`--script-at`）、`--window <起>,<止>`、`--wait-for-chunks`（脚下区块没到就原地等，和原版客户端一样）。
//!
//! `serve` 和假玩家是脚本里两个独立的进程，不共用一个 tokio 运行时。

mod bot;
mod chunk_trace;
mod dimensions;
mod join_bench;
mod link;
mod motion;
mod scenario;
mod stats;
mod tick_bench;
mod wire;

use std::{
    error::Error,
    future,
    path::PathBuf,
    time::{Duration, Instant},
};

use chunk_trace::ChunkTrace;
use dimensions::DimensionBots;
use motion::{Layout, Pattern};
use scenario::ScenarioKind;
use stats::Stats;
use tokio::task::JoinSet;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

/// 只在 `tick-bench` 的计时窗口里数分配，别的子命令只多一次原子读。
///
/// Counts allocations only inside the `tick-bench` timed window; other
/// subcommands pay one atomic load per allocation.
/// `scopes` 特性自带一个按作用域记分配的全局分配器，两个不能同时装。
/// The `scopes` feature installs its own per-scope counting allocator instead.
#[cfg(not(feature = "scopes"))]
#[global_allocator]
static ALLOCATOR: tick_bench::Counting = tick_bench::Counting;

const DEFAULT_ADDR: &str = "127.0.0.1:25565";
const DEFAULT_MAX_PLAYERS: u32 = 500;
/// 玩家名不超过 16 个可见 ASCII 字符，前缀留 4 位给编号。
const DEFAULT_NAME_PREFIX: &str = "Bot";

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        println!(
            "Usage:
  {name} [client options]
  {name} serve [server options]
  {name} describe <scenario> [--dim-bots <n,n,n>]
  {name} tick-bench --scenario <name> [--warm <ticks>] [--ticks <ticks>] [--redstone-cache]
  {name} wait-join [--addr <host:port>] [--name <player>] [--timeout <seconds>] [--client-view-distance <chunks>]
  {name} join-bench [--addr <host:port>] [--bots <count>] [--ramp <seconds>] [--rtt <ms>] [--mbps <Mbit/s>]
             [--client-view-distance <chunks>] [--server-view-distance <chunks>] [--settle <seconds>]
             [--teleport <x>,<z>] [--teleport-spacing <blocks>] [--teleport-y <y>] [--json <file>]
             [--together <step>;<step>...] [--every <seconds>]
             steps: leave | <command run by the first bot> | each:<command run by every bot, {{i}} is its number>

Common options for client and server
  --addr <host:port>  --scenario <name>  --dim-bots <n,n,n>

Client options
  --bots <count>  --pattern stand|walk|fly|wander|roam  --layout cluster|spread
  --speed <blocks/s>  --duration <seconds>  --ramp <seconds>  --name-prefix <text>
  --json <file>  --trace-json <file>  --chunk-trace
  --client-view-distance <chunks>  --window <from>,<to>
  --spots <spacing chunks>:<bots per spot>  --spot-y <y>  --spot-at <seconds>
  --probe-command <command>  --probe-token <text>  --probe-every <seconds>
  --probe-dig <seconds>
  --script <file>  --script-rate <commands/s>  --script-at <seconds>
  --wait-for-chunks  --watch-blocks <x,y,z;x,y,z;...>

Server options
  --max-players <count>  --view-distance <chunks>  --world-dir <path>
  --chunk-worker-threads <count>  --director-mode tick|thread  --server-defaults
  --session-server <url>

  -h, --help  Print this help and exit.",
            name = env!("CARGO_BIN_NAME")
        );
        return Ok(());
    }
    init_tracing();
    if args.first().is_some_and(|first| first == "serve") {
        return serve(&args[1..]);
    }
    if args.first().is_some_and(|first| first == "describe") {
        return describe(&args[1..]);
    }
    if args.first().is_some_and(|first| first == "tick-bench") {
        return tick_bench::run(&args[1..]);
    }
    if args.first().is_some_and(|first| first == "wait-join") {
        return wait_join(&args[1..]);
    }
    if args.first().is_some_and(|first| first == "join-bench") {
        return join_bench::run(&args[1..]);
    }
    loadtest(&args)
}

/// 给一键脚本读某个重负载场景的假玩家参数：`bots pattern layout seconds`。
fn describe(args: &[String]) -> Result<(), Box<dyn Error>> {
    let name = args.first().ok_or("describe needs a scenario name")?;
    let kind =
        scenario::ScenarioKind::parse(name).ok_or_else(|| format!("unknown scenario '{name}'"))?;
    let (bots, pattern, layout, seconds) = kind.bots();
    let bots = dimension_bots(args, Some(kind))?.map_or(bots, DimensionBots::total);
    println!("{bots} {pattern} {layout} {seconds}");
    Ok(())
}

fn scenario_option(args: &[String]) -> Result<Option<ScenarioKind>, String> {
    option(args, "--scenario")?
        .map(|name| ScenarioKind::parse(&name).ok_or_else(|| format!("unknown scenario '{name}'")))
        .transpose()
}

fn dimension_bots(
    args: &[String],
    kind: Option<ScenarioKind>,
) -> Result<Option<DimensionBots>, String> {
    let counts = option(args, "--dim-bots")?;
    match (kind, counts) {
        (Some(ScenarioKind::Dims3), Some(counts)) => DimensionBots::parse(&counts).map(Some),
        (Some(ScenarioKind::Dims3), None) => Ok(Some(dimensions::DEFAULT_BOTS)),
        (_, Some(_)) => Err("--dim-bots is only used with dims-3".to_owned()),
        (_, None) => Ok(None),
    }
}

/// 和命令行版一样的日志初始化：剖析报告是 `tracing::info!` 打出来的。
fn init_tracing() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
}

/// 起一个放开人数上限的 Bamboo 服务端。
///
/// 除了 `max_players` 和 `view_distance` 之外，配置是嵌入用法的 `ServerConfig::default()`；
/// `--server-defaults` 再套上 `bamboo.toml` 的缺省值，和命令行版 `bamboo` 第一次启动时一样。
/// D0 真实负载基准：每 2 秒读一次本进程的当前 / 峰值工作集，写进剖析日志。
/// Windows 的 `PeakWorkingSetSize` 是进程启动以来的累计最大值，取全部样本的最大即可。
///
/// D0 load benchmark: log this process's current / peak working set every
/// 2 seconds. Windows `PeakWorkingSetSize` is the cumulative maximum, so the
/// largest sample over the run is the peak.
#[cfg(windows)]
fn spawn_rss_logger() {
    use windows_sys::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    std::thread::Builder::new()
        .name("bamboo-rss".to_owned())
        .spawn(|| {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(2));
                let mut counters = PROCESS_MEMORY_COUNTERS::default();
                let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                // 当前进程的伪句柄无需释放。
                // The current process pseudo-handle needs no closing.
                if unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &raw mut counters, size) }
                    != 0
                {
                    let mb = |bytes: usize| bytes as f64 / (1024.0 * 1024.0);
                    info!(
                        "bench rss peak_mb={:.1} cur_mb={:.1}",
                        mb(counters.PeakWorkingSetSize),
                        mb(counters.WorkingSetSize)
                    );
                }
            }
        })
        .expect("rss logger thread");
}

#[cfg(not(windows))]
fn spawn_rss_logger() {}

/// 把每次分配报给 `scope_profile`；没打开记录时只多一次原子读。
///
/// Reports every allocation to `scope_profile`; one atomic load when recording is off.
#[cfg(feature = "scopes")]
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

#[cfg(feature = "scopes")]
#[global_allocator]
static ALLOCATOR: counting_alloc::Counting = counting_alloc::Counting;

/// 主线程区块工作拆分（特性 `scopes`）：打开作用域记录，每 5 秒把累计表打进日志，
/// 离线按窗口首尾相减。没开特性时什么都不做。
///
/// Master chunk-work breakdown (feature `scopes`): turn scope recording on and
/// log the cumulative table every 5 seconds; windows are diffed offline.
/// Does nothing without the feature.
fn spawn_scope_logger() {
    #[cfg(feature = "scopes")]
    {
        mc_bamboo_core::scope_profile::reset();
        std::thread::Builder::new()
            .name("bamboo-scopes".to_owned())
            .spawn(|| {
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(5));
                    let mut text = String::from("bench scopes (cumulative):");
                    for row in mc_bamboo_core::scope_profile::snapshot() {
                        text.push_str(&format!(
                            "\n  scope {} calls={} nanos={} allocs={} bytes={}",
                            row.name, row.calls, row.nanos, row.allocs, row.bytes
                        ));
                    }
                    info!("{text}");
                }
            })
            .expect("scope logger thread");
    }
}

#[tokio::main]
async fn serve(args: &[String]) -> Result<(), Box<dyn Error>> {
    spawn_rss_logger();
    spawn_scope_logger();
    let addr = option(args, "--addr")?.unwrap_or_else(|| DEFAULT_ADDR.to_owned());
    let max_players = number_option(args, "--max-players")?
        .unwrap_or(DEFAULT_MAX_PLAYERS)
        .max(1);
    let view_distance = number_option::<u8>(args, "--view-distance")?
        .unwrap_or_else(|| mc_bamboo_server::ServerConfig::default().view_distance);
    // 带世界目录跑压测时存档路径全部打开；不给就保持纯内存（默认）。
    let world_dir = option(args, "--world-dir")?.map(PathBuf::from);
    // 区块计算池的线程数，缺省 0（内联，和命令行版默认一致）；世界线程自己再夹上限。
    let chunk_worker_threads = number_option::<usize>(args, "--chunk-worker-threads")?.unwrap_or(0);
    // Director 的推进方式（实验）：缺省 tick = 现状；thread = Director 线程 + 完工组装进池。
    // How the Director advances (experimental): default tick = existing behaviour;
    // thread = Director thread plus in-pool final assembly.
    let director_mode = match option(args, "--director-mode")? {
        Some(value) => mc_bamboo_server::DirectorMode::parse(&value)
            .ok_or_else(|| format!("unknown --director-mode '{value}'"))?,
        None => mc_bamboo_server::DirectorMode::default(),
    };
    // 重负载场景：机器布局、真实地形和固定种子都由场景名决定，可重复生成。
    let kind = scenario_option(args)?;
    let counts = dimension_bots(args, kind)?;
    if let Some(kind) = kind {
        let hooks = if matches!(kind, ScenarioKind::Dims3 | ScenarioKind::DimsPortal) {
            dimensions::configure(kind, counts.unwrap_or(dimensions::DEFAULT_BOTS))
        } else {
            scenario::configure(kind)
        };
        mc_bamboo_game::bench::install(hooks);
    }
    let world_gen = match kind {
        Some(kind) if kind.normal() => mc_bamboo_game::WorldGenConfig {
            seed: 20261116,
            level_type: mc_bamboo_game::world_options::LevelType::Normal,
            ..mc_bamboo_game::WorldGenConfig::default()
        },
        _ => mc_bamboo_game::WorldGenConfig::default(),
    };
    // `bamboo.toml` 的缺省（性能优先）；不加时是嵌入用法的精确配置，和以前的基线可比。
    // `bamboo.toml` defaults (performance first); without it the embedded exact
    // configuration, comparable with earlier baselines.
    let server_defaults = args.iter().any(|arg| arg == "--server-defaults");
    let mut config = mc_bamboo_server::ServerConfig {
        max_players,
        view_distance,
        console_enabled: true,
        world_dir,
        world_gen,
        ..mc_bamboo_server::ServerConfig::default()
    };
    if server_defaults {
        mc_bamboo_server::config_files::BambooConfig::default().apply_to(&mut config);
    }
    config.chunk_worker_threads = chunk_worker_threads;
    config.director_mode = director_mode;
    // 正版登录（含加密），向给的地址核对；只该指到本机的假会话服务。
    // Online-mode login, encryption included, checked against this address; meant for a local
    // stand-in only.
    if let Some(url) = option(args, "--session-server")? {
        config.online_mode = true;
        config.session_server_url = url;
    }
    let island_threads = config.island_threads;
    let islands = config.islands;
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    info!(
        "loadtest server is listening on {} for Minecraft {} (max_players={max_players}, view_distance={view_distance}, chunk_worker_threads={chunk_worker_threads}, island_threads={island_threads}, islands={islands}, director_mode={}, scenario={}, defaults={}, entity_threads={}, max_entity_collisions={}, mob_throttle_distance={}, mob_sleep_distance={})",
        listener.local_addr()?,
        mc_bamboo_server::GAME_VERSION,
        director_mode.name(),
        kind.map(|k| k.name()).unwrap_or("none"),
        if server_defaults { "server" } else { "exact" },
        config.entity_threads,
        config.max_entity_collisions,
        config.mob_throttle_distance,
        config.mob_sleep_distance,
    );
    mc_bamboo_server::Server::new(listener, config)?
        .run(shutdown_signal())
        .await;
    info!("loadtest server stopped");
    Ok(())
}

async fn shutdown_signal() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        warn!(%error, "cannot listen for Ctrl+C");
        future::pending::<()>().await;
    }
}

/// 反复尝试进服，成功后打印一行 JSON：尝试次数和各个时刻（Unix 毫秒）。
///
/// Keep trying to join; on success print one JSON line with the attempt
/// count and the moments reached (Unix ms).
#[tokio::main]
async fn wait_join(args: &[String]) -> Result<(), Box<dyn Error>> {
    let addr = option(args, "--addr")?.unwrap_or_else(|| DEFAULT_ADDR.to_owned());
    let name = option(args, "--name")?.unwrap_or_else(|| "Probe".to_owned());
    if name.is_empty() || name.len() > 16 {
        return Err("--name must be 1 to 16 characters".into());
    }
    let timeout = number_option::<f64>(args, "--timeout")?.unwrap_or(600.0);
    if !timeout.is_finite() || timeout <= 0.0 {
        return Err("--timeout must be a positive number of seconds".into());
    }
    let view_distance = client_view_distance(args)?;
    let deadline = Instant::now() + Duration::from_secs_f64(timeout);
    let times = bot::wait_join(&addr, &name, view_distance, deadline).await?;
    println!(
        "{}",
        serde_json::json!({
            "attempts": times.attempts,
            "connected_unix_ms": times.connected_ms as u64,
            "play_unix_ms": times.play_ms as u64,
            "position_unix_ms": times.position_ms as u64,
            "chunk_unix_ms": times.chunk_ms as u64,
        })
    );
    Ok(())
}

/// `--client-view-distance`，缺省 8（和以前一样），限 2–32。
///
/// `--client-view-distance`, default 8 (as before), limited to 2–32.
fn client_view_distance(args: &[String]) -> Result<u8, String> {
    let value =
        number_option::<u8>(args, "--client-view-distance")?.unwrap_or(wire::VIEW_DISTANCE as u8);
    if !(2..=32).contains(&value) {
        return Err("--client-view-distance must be between 2 and 32".to_owned());
    }
    Ok(value)
}

/// `--spots <区块间距>:<每处人数>`。
///
/// `--spots <spacing in chunks>:<bots per spot>`.
fn spots_option(args: &[String]) -> Result<Option<(i32, usize)>, String> {
    let Some(value) = option(args, "--spots")? else {
        return Ok(None);
    };
    let parsed = value.split_once(':').and_then(|(spacing, per_spot)| {
        Some((
            spacing.trim().parse::<i32>().ok()?,
            per_spot.trim().parse::<usize>().ok()?,
        ))
    });
    match parsed {
        Some((spacing, per_spot)) if (1..=4096).contains(&spacing) && per_spot >= 1 => {
            Ok(Some((spacing, per_spot)))
        }
        _ => Err(format!(
            "--spots needs <spacing chunks 1-4096>:<bots per spot >= 1>, got '{value}'"
        )),
    }
}

/// `--window <起>,<止>`（秒，从运行开始算）。
///
/// `--window <from>,<to>` (seconds since the run started).
fn window_option(args: &[String]) -> Result<Option<stats::Window>, String> {
    let Some(value) = option(args, "--window")? else {
        return Ok(None);
    };
    let parsed = value.split_once(',').and_then(|(from, to)| {
        Some((
            from.trim().parse::<f64>().ok()?,
            to.trim().parse::<f64>().ok()?,
        ))
    });
    match parsed {
        Some((from, to)) if from.is_finite() && to.is_finite() && 0.0 <= from && from < to => {
            Ok(Some(stats::Window {
                from: Duration::from_secs_f64(from),
                to: Duration::from_secs_f64(to),
            }))
        }
        _ => Err(format!(
            "--window needs <from>,<to> seconds with from < to, got '{value}'"
        )),
    }
}

fn seconds_option(args: &[String], name: &str, default: f64) -> Result<Duration, String> {
    let value = number_option::<f64>(args, name)?.unwrap_or(default);
    if !value.is_finite() || value < 0.0 {
        return Err(format!("{name} must be a non-negative number of seconds"));
    }
    Ok(Duration::from_secs_f64(value))
}

#[tokio::main]
async fn loadtest(args: &[String]) -> Result<(), Box<dyn Error>> {
    let addr = option(args, "--addr")?.unwrap_or_else(|| DEFAULT_ADDR.to_owned());
    let kind = scenario_option(args)?;
    let counts = dimension_bots(args, kind)?;
    let defaults = kind.map_or((1, "stand", "cluster", 60), ScenarioKind::bots);
    let requested_bots = number_option::<usize>(args, "--bots")?;
    let bots = match counts {
        Some(counts) if requested_bots.is_some_and(|bots| bots != counts.total()) => {
            return Err("--bots must match the total in --dim-bots with dims-3".into());
        }
        Some(counts) => counts.total(),
        None => requested_bots.unwrap_or(defaults.0).max(1),
    };
    let pattern =
        Pattern::parse(&option(args, "--pattern")?.unwrap_or_else(|| defaults.1.to_owned()))?;
    let layout =
        Layout::parse(&option(args, "--layout")?.unwrap_or_else(|| defaults.2.to_owned()))?;
    let duration = number_option::<f64>(args, "--duration")?.unwrap_or(f64::from(defaults.3));
    let ramp = number_option::<f64>(args, "--ramp")?.unwrap_or(0.0);
    let default_speed = if kind == Some(ScenarioKind::Dims3) && pattern == Pattern::Fly {
        4.3
    } else {
        pattern.default_speed()
    };
    let speed = number_option::<f64>(args, "--speed")?.unwrap_or(default_speed);
    let json_path = option(args, "--json")?.map(PathBuf::from);
    let trace_json_path = option(args, "--trace-json")?.map(PathBuf::from);
    let chunk_trace = args.iter().any(|arg| arg == "--chunk-trace").then(|| {
        if trace_json_path.is_none() {
            eprintln!("--chunk-trace needs --trace-json <file> to write its report");
        }
        ChunkTrace::shared()
    });
    let name_prefix =
        option(args, "--name-prefix")?.unwrap_or_else(|| DEFAULT_NAME_PREFIX.to_owned());
    if !duration.is_finite() || duration <= 0.0 {
        return Err("--duration must be a positive number of seconds".into());
    }
    if !ramp.is_finite() || ramp < 0.0 {
        return Err("--ramp must be a non-negative number of seconds".into());
    }
    if !speed.is_finite() || speed < 0.0 || speed * (1.0 / 20.0) > 10.0 {
        return Err("--speed must be finite, non-negative, and under 200 blocks/s".into());
    }
    if name_prefix.len() + 4 > 16 {
        return Err("--name-prefix plus a 4-digit index must fit in 16 characters".into());
    }
    let view_distance = client_view_distance(args)?;
    let window = window_option(args)?;
    let spots = spots_option(args)?;
    let spot_y = number_option::<f64>(args, "--spot-y")?.unwrap_or(200.0);
    if !spot_y.is_finite() {
        return Err("--spot-y must be a finite height".into());
    }
    let spot_at = seconds_option(args, "--spot-at", 10.0)?;
    let probe = match option(args, "--probe-command")? {
        Some(command) => {
            let token = option(args, "--probe-token")?
                .filter(|token| !token.is_empty())
                .ok_or("--probe-command needs a non-empty --probe-token")?;
            let every = seconds_option(args, "--probe-every", 5.0)?;
            if every.is_zero() {
                return Err("--probe-every must be positive".into());
            }
            Some(bot::CommandProbe {
                command: command.into(),
                token: token.into_bytes().into(),
                every,
            })
        }
        None => None,
    };
    let dig_every = match option(args, "--probe-dig")? {
        Some(_) => {
            let every = seconds_option(args, "--probe-dig", 1.0)?;
            if every.is_zero() {
                return Err("--probe-dig must be positive".into());
            }
            Some(every)
        }
        None => None,
    };
    let script_lines: Option<std::sync::Arc<[String]>> = match option(args, "--script")? {
        Some(path) => Some(
            std::fs::read_to_string(&path)
                .map_err(|error| format!("cannot read --script {path}: {error}"))?
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .map(|line| line.trim_start_matches('/').to_owned())
                .collect(),
        ),
        None => None,
    };
    let script_rate = number_option::<f64>(args, "--script-rate")?.unwrap_or(50.0);
    if !script_rate.is_finite() || script_rate <= 0.0 {
        return Err("--script-rate must be a positive number".into());
    }
    let script_at = seconds_option(args, "--script-at", 5.0)?;
    let wait_for_chunks = args.iter().any(|arg| arg == "--wait-for-chunks");
    let watch: std::sync::Arc<[mc_bamboo_core::BlockPos]> = match option(args, "--watch-blocks")? {
        Some(text) => parse_watch_blocks(&text)?.into(),
        None => std::sync::Arc::from([]),
    };

    let duration = Duration::from_secs_f64(duration);
    let ramp = Duration::from_secs_f64(ramp);
    let stats = Stats::shared();
    stats.watch(watch.len());
    let start = Instant::now();
    let stop = start + duration;
    let name_prefix: std::sync::Arc<str> = name_prefix.into();
    info!(
        "starting {bots} bots against {addr}: pattern={} layout={} speed={speed:.2} duration={:.1}s ramp={:.1}s",
        pattern.name(),
        layout.name(),
        duration.as_secs_f64(),
        ramp.as_secs_f64()
    );

    let mut tasks = JoinSet::new();
    for index in 0..bots {
        // ramp 内均匀放人，既不一起冲击登录，也不会在最后一秒才连上。
        let delay = if bots <= 1 || ramp.is_zero() {
            Duration::ZERO
        } else {
            ramp.mul_f64(index as f64 / (bots - 1) as f64)
        };
        let portal_probe = kind == Some(ScenarioKind::DimsPortal) && index == 0;
        let config = bot::BotConfig {
            addr: addr.clone(),
            index,
            bots,
            pattern: if portal_probe {
                Pattern::Stand
            } else {
                pattern
            },
            layout,
            speed,
            start,
            stop,
            stats: stats.clone(),
            name_prefix: name_prefix.clone(),
            chunk_trace: chunk_trace.clone(),
            view_distance: i32::from(view_distance),
            portal_probe,
            wait_for_spawn: kind == Some(ScenarioKind::Dims3),
            spot: spots.map(|(spacing, per_spot)| {
                let (x, z) = bot::spot_center(index, per_spot, spacing);
                bot::Spot {
                    x,
                    z,
                    hover_y: spot_y,
                    at: start + spot_at,
                }
            }),
            probe: probe.clone(),
            dig_every,
            script: (index == 0)
                .then(|| {
                    script_lines.clone().map(|lines| bot::Script {
                        lines,
                        per_second: script_rate,
                        at: start + script_at,
                    })
                })
                .flatten(),
            wait_for_chunks,
            watch: if index == 0 {
                watch.clone()
            } else {
                std::sync::Arc::from([])
            },
        };
        tasks.spawn(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let outcome = bot::run(config).await;
            (index, outcome)
        });
    }

    while let Some(result) = tasks.join_next().await {
        match result {
            Ok((index, outcome)) => match outcome {
                bot::Outcome::Completed => {}
                bot::Outcome::JoinFailed(reason) => {
                    stats.login_failure(reason.clone());
                    warn!(bot = index, reason = %reason, "bot could not join");
                }
                bot::Outcome::Dropped(reason) => {
                    stats.dropped(index, start.elapsed(), reason.clone());
                    warn!(bot = index, reason = %reason, "bot ended early");
                }
            },
            Err(error) => warn!(%error, "a bot task panicked"),
        }
    }

    let report = stats.report(bots, duration);
    print!("{}", report.text());
    let window_report = window.map(|window| stats.window_report(window));
    if let Some(window) = &window_report {
        println!("\nwindow: {window}");
    }
    if let Some(path) = json_path {
        let mut json = report.json();
        if let Some(window) = window_report {
            json["window"] = window;
        }
        std::fs::write(&path, serde_json::to_string_pretty(&json)?)?;
        println!("json report: {}", path.display());
    }
    if let (Some(trace), Some(path)) = (chunk_trace.as_deref(), trace_json_path.as_deref()) {
        std::fs::write(path, serde_json::to_string_pretty(&trace.report())?)?;
        println!("chunk trace: {}", path.display());
    }
    Ok(())
}

/// `--watch-blocks`：分号隔开的若干个 `x,y,z`（整数方块坐标）。
///
/// `--watch-blocks`: `x,y,z` integer block positions separated by semicolons.
fn parse_watch_blocks(text: &str) -> Result<Vec<mc_bamboo_core::BlockPos>, String> {
    let positions = text
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            let numbers: Vec<i32> = part
                .split(',')
                .map(|n| n.trim().parse::<i32>())
                .collect::<Result<_, _>>()
                .map_err(|error| format!("--watch-blocks {part}: {error}"))?;
            match numbers[..] {
                [x, y, z] => Ok(mc_bamboo_core::BlockPos::new(x, y, z)),
                _ => Err(format!("--watch-blocks {part}: expected x,y,z")),
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    if positions.is_empty()
        || positions
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            != positions.len()
    {
        return Err("--watch-blocks needs distinct block positions".into());
    }
    Ok(positions)
}

/// 取一个 `--name value` 形式的参数。
fn option(args: &[String], name: &str) -> Result<Option<String>, String> {
    let mut found = None;
    for pair in args.windows(2) {
        if pair[0] == name {
            if found.is_some() {
                return Err(format!("{name} was given more than once"));
            }
            found = Some(pair[1].clone());
        }
    }
    if args.last().is_some_and(|last| last == name) {
        return Err(format!("{name} needs a value"));
    }
    Ok(found)
}

fn number_option<T: std::str::FromStr>(args: &[String], name: &str) -> Result<Option<T>, String> {
    option(args, name)?
        .map(|value| {
            value
                .parse::<T>()
                .map_err(|_| format!("{name} needs a number, got '{value}'"))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn watch_blocks_are_parsed() {
        assert_eq!(
            parse_watch_blocks("1,2,3; -4,260,-5;").unwrap(),
            vec![
                mc_bamboo_core::BlockPos::new(1, 2, 3),
                mc_bamboo_core::BlockPos::new(-4, 260, -5)
            ]
        );
        assert!(parse_watch_blocks("1,2").is_err());
        assert!(parse_watch_blocks(";").is_err());
        assert!(parse_watch_blocks("1,2,3;1,2,3").is_err());
        assert!(parse_watch_blocks("1,2,x").is_err());
    }

    #[test]
    fn options_are_parsed_and_validated() {
        let args = args(&[
            "--addr",
            "127.0.0.1:26000",
            "--bots",
            "50",
            "--duration",
            "60.5",
            "--ramp",
            "5",
        ]);
        assert_eq!(
            option(&args, "--addr").unwrap().as_deref(),
            Some("127.0.0.1:26000")
        );
        assert_eq!(number_option::<usize>(&args, "--bots").unwrap(), Some(50));
        assert_eq!(
            number_option::<f64>(&args, "--duration").unwrap(),
            Some(60.5)
        );
        assert_eq!(option(&args, "--json").unwrap(), None);
    }

    #[test]
    fn bad_options_are_reported_without_panicking() {
        let missing = args(&["--addr"]);
        assert!(option(&missing, "--addr").is_err());
        let duplicate = args(&["--bots", "1", "--bots", "2"]);
        assert!(option(&duplicate, "--bots").is_err());
        let not_a_number = args(&["--bots", "many"]);
        assert!(number_option::<usize>(&not_a_number, "--bots").is_err());
    }

    #[test]
    fn scenario_names_are_parsed() {
        assert_eq!(
            scenario::ScenarioKind::parse("spread-16"),
            Some(scenario::ScenarioKind::Spread16)
        );
        for (name, kind) in [
            ("dims-3", ScenarioKind::Dims3),
            ("dims-portal", ScenarioKind::DimsPortal),
        ] {
            assert_eq!(ScenarioKind::parse(name), Some(kind));
            assert_eq!(kind.name(), name);
        }
        assert_eq!(scenario::ScenarioKind::parse("nope"), None);
    }

    #[test]
    fn dimension_counts_are_only_used_by_dims_3() {
        assert_eq!(
            dimension_bots(&[], Some(ScenarioKind::Dims3)).unwrap(),
            Some(dimensions::DEFAULT_BOTS)
        );
        let custom = args(&["--dim-bots", "4,0,1"]);
        assert_eq!(
            dimension_bots(&custom, Some(ScenarioKind::Dims3))
                .unwrap()
                .unwrap()
                .total(),
            5
        );
        assert!(dimension_bots(&custom, Some(ScenarioKind::DimsPortal)).is_err());
        assert!(dimension_bots(&custom, None).is_err());
    }

    #[test]
    fn bench_options_are_parsed_and_validated() {
        assert_eq!(client_view_distance(&[]).unwrap(), 8);
        assert_eq!(
            client_view_distance(&args(&["--client-view-distance", "10"])).unwrap(),
            10
        );
        assert!(client_view_distance(&args(&["--client-view-distance", "1"])).is_err());
        assert_eq!(spots_option(&[]).unwrap(), None);
        assert_eq!(
            spots_option(&args(&["--spots", "64:4"])).unwrap(),
            Some((64, 4))
        );
        assert!(spots_option(&args(&["--spots", "64"])).is_err());
        assert!(spots_option(&args(&["--spots", "0:4"])).is_err());
        assert!(spots_option(&args(&["--spots", "64:0"])).is_err());
        let window = window_option(&args(&["--window", "30,90"]))
            .unwrap()
            .unwrap();
        assert_eq!(window.from, Duration::from_secs(30));
        assert_eq!(window.to, Duration::from_secs(90));
        assert!(window_option(&args(&["--window", "90,30"])).is_err());
        assert!(window_option(&args(&["--window", "x"])).is_err());
        assert!(seconds_option(&args(&["--spot-at", "-1"]), "--spot-at", 0.0).is_err());
    }

    #[test]
    fn patterns_and_layouts_have_the_expected_names() {
        assert_eq!(Pattern::parse("fly").unwrap(), Pattern::Fly);
        assert_eq!(Layout::parse("spread").unwrap(), Layout::Spread);
        assert!(Pattern::parse("swim").is_err());
        assert!(Layout::parse("grid").is_err());
        assert_eq!(Pattern::Fly.default_speed(), 33.0);
        assert_eq!(Pattern::Walk.default_speed(), 4.3);
    }
}
