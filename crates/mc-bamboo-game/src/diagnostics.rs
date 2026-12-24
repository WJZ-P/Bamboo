//! 日志归档和崩溃报告的文件机制，放在这一层是为了让世界线程的判死点也能直接写报告。
//!
//! panic 钩子在出事的线程上同步写报告（进程可能马上就没了，必须当场落盘）；判死报告
//! 在世界线程上只拼好文本，交给启动时登记的后台写入口（日志写线程）落盘，世界线程不等
//! 磁盘。在线玩家位置随移动发布，钩子只用 `try_lock` 读，拿不到就跳过。
//! 文件日志本身的非阻塞写入在 `mc-bamboo-server::logging`。
//!
//! File mechanics for log archiving and crash reports. This lives at this layer
//! so the world thread's island-death point can write a report directly. The
//! panic hook writes its report synchronously on the failing thread (the process
//! may be gone a moment later, so it must hit the disk at once); the island-death
//! report is only formatted on the world thread and handed to the background
//! sink registered at startup (the log writer thread), so the world thread never
//! waits for the disk. Online player positions are published on movement; the hook reads them with `try_lock` only and skips them when
//! it cannot. The non-blocking file *log* writer lives in
//! `mc-bamboo-server::logging`.

use std::{
    backtrace::Backtrace,
    cell::Cell,
    collections::BTreeMap,
    fs,
    io::{self, Write},
    panic::PanicHookInfo,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{self, AtomicU64, Ordering},
    },
    time::SystemTime,
};

use chrono::NaiveDate;
use mc_bamboo_core::Vec3;

pub(crate) mod native;

/// 崩溃报告目录和版本信息，启动时由 `mc-bamboo-server::logging` 配置一次。
///
/// The crash-report directory and build info, configured once at startup by
/// `mc-bamboo-server::logging`.
struct CrashState {
    dir: PathBuf,
    build_info: String,
}

static STATE: OnceLock<CrashState> = OnceLock::new();

/// 日志写线程提供的两个入口：后台写一份报告（返回 `false` 表示没接下，调用方自己写），
/// 以及把已经排队的日志行刷到磁盘（最多等一小会儿）。
///
/// The two entry points the log writer thread provides: write a report in the
/// background (`false` means it was not taken and the caller writes it itself),
/// and flush queued log lines to disk (waiting a short while at most).
pub struct Background {
    pub write_report: Box<dyn Fn(PathBuf, String) -> bool + Send + Sync>,
    pub flush: Box<dyn Fn() + Send + Sync>,
}

static BACKGROUND: OnceLock<Background> = OnceLock::new();

/// 登记后台入口，只有第一次生效。
///
/// Register the background entry points; only the first call takes effect.
pub fn set_background(background: Background) {
    let _ = BACKGROUND.set(background);
}

/// 启动时配置崩溃报告目录并装 panic 钩子。重复调用只有第一次生效。
///
/// Configure the crash-report directory and install the panic hook at startup.
/// Only the first call takes effect.
pub fn configure(dir: &Path, build_info: &str) {
    let _ = fs::create_dir_all(dir);
    native::install(dir, build_info);
    let _ = STATE.set(CrashState {
        dir: dir.to_path_buf(),
        build_info: build_info.to_owned(),
    });
    install_panic_hook();
}

thread_local! {
    /// 这条线程正在钩子里：钩子自己再 panic 时不再写第二份，直接交给原来的钩子。
    ///
    /// This thread is inside the hook: a panic raised by the hook itself writes
    /// no second report and goes straight to the previous hook.
    static IN_HOOK: Cell<bool> = const { Cell::new(false) };
}

/// 装 panic 钩子：panic 时先写一份崩溃报告，再往日志里记一条 ERROR 并把日志刷出去，
/// 然后照常展开/退出。日志写线程在时那条 ERROR 已经经非阻塞写入器到了控制台，就不再
/// 调原来的缺省钩子：它同步写 stderr，控制台卡住（Windows 上选中文字）时会把 panic 的
/// 线程一直卡住，岛的 tick 线程因此会被判死。没有写线程、或者钩子自己 panic 时才交给
/// 缺省钩子。用 Once 保证重复调用只装一次，不会串成多层钩子。
///
/// Install the panic hook: a panic first writes a crash report, then logs one
/// ERROR line and flushes the logs, then unwinds/exits as usual. With the log
/// writer threads present that ERROR line already reaches the console through
/// the non-blocking writer, so the previous default hook is not called: it
/// writes stderr synchronously and would hold the panicking thread for as long
/// as the console is stalled (text selected in a Windows console), getting an
/// island tick thread declared dead. Only without writer threads, or when the
/// hook itself panics, does the default hook run. A Once guards against
/// repeated calls chaining multiple hooks.
pub fn install_panic_hook() {
    static HOOK: OnceLock<()> = OnceLock::new();
    HOOK.get_or_init(|| {
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if IN_HOOK.replace(true) {
                default(info);
                return;
            }
            report_panic(info);
            IN_HOOK.set(false);
            if BACKGROUND.get().is_none() {
                default(info);
            }
        }));
    });
}

/// 把上一份 `logs/latest.log` 按官方 Log4j 的命名归档成 `logs/YYYY-MM-DD-N.log.gz`。
/// 日期取那份文件最后修改的本地日期（Log4j 用的是旧文件的时间，不是启动时刻），读不到
/// 就用今天。空文件不归档（Log4j `OnStartupTriggeringPolicy` 的 `minSize` 缺省是 1）。
///
/// Archive the previous `logs/latest.log` as `logs/YYYY-MM-DD-N.log.gz`, matching
/// the official Log4j naming. The date is the local date the file was last
/// modified (Log4j names the archive after the old file's time, not the startup
/// time), or today when that cannot be read. An empty file is not archived
/// (Log4j's `OnStartupTriggeringPolicy` has a default `minSize` of 1).
pub fn archive_latest_log(logs_dir: &Path) {
    let latest = logs_dir.join("latest.log");
    let Ok(metadata) = fs::metadata(&latest) else {
        return;
    };
    let date = metadata
        .modified()
        .map(local_date)
        .unwrap_or_else(|_| chrono::Local::now().date_naive());
    archive_latest_log_dated(logs_dir, date);
}

fn local_date(time: SystemTime) -> NaiveDate {
    chrono::DateTime::<chrono::Local>::from(time).date_naive()
}

/// 归档的主体，日期由调用方给（跨日滚动时是刚过去的那一天）。N 取那天还没用过的最小
/// 正整数。流式压缩，不把整份日志读进内存。gzip 失败时退一步改名成不压缩的
/// `YYYY-MM-DD-N.log`；连改名也失败就原样留着 `latest.log`，由调用方接着往后追加，
/// 任何情况下都不丢旧日志。调用时 `latest.log` 不能还开着（Windows 上删不掉）。
///
/// The archiving body; the caller supplies the date (the day that just ended
/// for a midnight rollover). N is the smallest positive integer unused that
/// day. Compression is streamed, never reading the whole log into memory. When
/// gzip fails it falls back to renaming to an uncompressed `YYYY-MM-DD-N.log`;
/// when even that fails `latest.log` stays as it is and the caller appends to
/// it, so the old log is never lost. `latest.log` must not be open when this is
/// called (Windows could not remove it).
pub fn archive_latest_log_dated(logs_dir: &Path, date: NaiveDate) {
    let latest = logs_dir.join("latest.log");
    match fs::metadata(&latest) {
        Ok(metadata) if metadata.len() > 0 => {}
        _ => return,
    }
    let date = date.format("%Y-%m-%d").to_string();
    let mut index = 1usize;
    let (compressed, plain) = loop {
        let compressed = logs_dir.join(format!("{date}-{index}.log.gz"));
        let plain = logs_dir.join(format!("{date}-{index}.log"));
        if !compressed.exists() && !plain.exists() {
            break (compressed, plain);
        }
        index += 1;
    };
    if gzip_file(&latest, &compressed).is_ok() {
        let _ = fs::remove_file(&latest);
    } else {
        let _ = fs::remove_file(&compressed);
        let _ = fs::rename(&latest, &plain);
    }
}

fn gzip_file(source: &Path, destination: &Path) -> io::Result<()> {
    let mut input = fs::File::open(source)?;
    let output = io::BufWriter::new(fs::File::create(destination)?);
    let mut encoder = flate2::write::GzEncoder::new(output, flate2::Compression::default());
    io::copy(&mut input, &mut encoder)?;
    encoder.finish()?.flush()
}

/// 岛判死时写一份 `crash-reports/island-dead-*.txt`：`log_body` 是判死日志的内容，
/// 后面附上所有 tick 线程的信标和在线玩家位置。文本在调用线程上拼好，落盘交给后台。
/// 返回报告的文件名。
///
/// Write a `crash-reports/island-dead-*.txt` when an island is declared dead:
/// `log_body` is the death log's content, followed by every tick thread's
/// beacon and the online player positions. The text is built on the calling
/// thread; the disk write goes to the background. Returns the report's file name.
pub fn write_island_dead_report(log_body: &str) -> Option<String> {
    let mut body = String::from("---- Bamboo Island Death Report ----\n\n");
    body.push_str(&format!("Time: {}\n", timestamp()));
    body.push_str(&format!("Build: {}\n\n", build_info()));
    body.push_str(log_body);
    body.push_str("\n\n-- All island progress beacons --\n");
    push_beacons(&mut body);
    push_plugins(&mut body);
    body.push_str("\n-- Online player positions --\n");
    push_players(&mut body);
    let path = report_path("island-dead")?;
    let name = path.file_name()?.to_str()?.to_owned();
    let body = match BACKGROUND.get() {
        Some(background) => {
            // 文件名先占住（空文件），同一秒里的下一份报告才会换序号。
            // Claim the name first (an empty file) so the next report in the
            // same second picks another suffix.
            let _ = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path);
            if (background.write_report)(path.clone(), body.clone()) {
                return Some(name);
            }
            body
        }
        None => body,
    };
    fs::write(path, body).ok().map(|()| name)
}

/// 区块错误保留诊断信息，世界线程只投递到已有的报告写线程。
/// Preserve chunk IO diagnostics through the existing report writer off the world thread.
pub(crate) fn chunk_io_failure(
    io: &mc_bamboo_storage::chunk_io::ChunkIo,
    pos: mc_bamboo_core::ChunkPos,
    operation: &str,
    storage: &str,
    error: &str,
) {
    let (Some(state), Some(background)) = (STATE.get(), BACKGROUND.get()) else {
        return;
    };
    let Some(root) = state.dir.parent() else {
        return;
    };
    let (file, body) = chunk_report(
        io.level_id(),
        io.dim(),
        pos,
        operation,
        storage,
        error,
        &timestamp(),
    );
    let _ = (background.write_report)(root.join("debug").join(file), body);
}

fn chunk_report(
    level: &str,
    dim: mc_bamboo_core::DimId,
    pos: mc_bamboo_core::ChunkPos,
    operation: &str,
    storage: &str,
    error: &str,
    stamp: &str,
) -> (String, String) {
    let clean = level.replace(
        [
            '/', '\n', '\r', '\t', '\0', '\x0c', '`', '?', '*', '\\', '<', '>', '|', '"', ':', '.',
        ],
        "_",
    );
    let file = format!("chunk-{clean}-{stamp}-server.txt");
    let body = format!(
        "---- Minecraft Chunk IO Error Report ----\n\nTime: {stamp}\nDescription: Chunk {operation} failure\n\n{error}\n\n-- Chunk Info --\nLevel: {level}\nDimension: {}\nStorage: {storage}\nPosition: [{}, {}]\n",
        dim.key(),
        pos.x,
        pos.z
    );
    (file, body)
}

/// panic 钩子的主体：写报告、记一条 ERROR、把日志刷盘。
///
/// The panic hook body: write the report, log one ERROR line, flush the log.
fn report_panic(info: &PanicHookInfo<'_>) {
    let thread = std::thread::current();
    let thread_name = thread.name().unwrap_or("<unnamed>");
    let message = panic_text(info.payload());
    let location = info
        .location()
        .map(|location| {
            format!(
                "{}:{}:{}",
                location.file(),
                location.line(),
                location.column()
            )
        })
        .unwrap_or_else(|| "<unknown>".to_owned());
    let path = write_panic_report(thread_name, &location, message);
    let report = path
        .as_deref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "<not written>".to_owned());
    tracing::error!(
        thread = thread_name,
        location = %location,
        report = %report,
        "panic: {message}"
    );
    flush_log();
}

/// 把已经排队的日志行刷到磁盘，最多等一小会儿。panic 钩子里、`std::process::exit`
/// 之前调用（那条路不跑析构，日志守卫来不及刷）。没装文件日志时什么也不做。
///
/// Flush queued log lines to disk, waiting a short while at most. Called from
/// the panic hook and before `std::process::exit` (which runs no destructors,
/// so the log guard would not get to flush). A no-op without file logging.
pub fn flush_log() {
    if let Some(background) = BACKGROUND.get() {
        (background.flush)();
    }
}

/// panic 载荷里的文字（`&str` 或 `String`），别的类型给一个占位。
///
/// The text of a panic payload (`&str` or `String`), or a placeholder for any
/// other type.
pub(crate) fn panic_text(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("<non-string panic payload>")
}

/// 收集消息、位置、线程名、backtrace、版本、信标和玩家位置，同步写报告。
///
/// Gather message, location, thread name, backtrace, build info, beacons and
/// player positions, then write the report synchronously.
fn write_panic_report(thread_name: &str, location: &str, message: &str) -> Option<PathBuf> {
    // force_capture 无视 RUST_BACKTRACE，崩溃报告里总有一份回溯。
    // force_capture ignores RUST_BACKTRACE, so the report always has a trace.
    let backtrace = Backtrace::force_capture();

    let mut body = String::from("---- Bamboo Crash Report ----\n\n");
    body.push_str(&format!("Time: {}\n", timestamp()));
    body.push_str(&format!("Build: {}\n", build_info()));
    body.push_str(&format!("Thread: {thread_name}\n"));
    body.push_str(&format!("Location: {location}\n"));
    body.push_str(&format!("Message: {message}\n\n"));
    body.push_str("-- Backtrace --\n");
    body.push_str(&format!("{backtrace}\n"));
    body.push_str("\n-- Island progress beacons --\n");
    push_beacons(&mut body);
    push_plugins(&mut body);
    body.push_str("\n-- Online player positions --\n");
    push_players(&mut body);
    let path = report_path("crash")?;
    // 写报告失败（磁盘满、权限）也不能再 panic，否则钩子会递归。
    // A failed write must not panic again or the hook would recurse.
    fs::write(&path, body).ok().map(|()| path)
}

/// 保存整服超时现场，复用岛进度和玩家快照；结束进程前同步写盘。
/// Persist the master timeout with island progress and player snapshots before exiting.
pub(crate) fn write_watchdog_report(message: &str) {
    let mut body = format!(
        "---- Bamboo Server Watchdog ----\nTime: {}\nBuild: {}\n{}\n\n-- Island progress --\n",
        timestamp(),
        build_info(),
        message
    );
    push_beacons(&mut body);
    push_plugins(&mut body);
    body.push_str("\n-- Online players --\n");
    push_players(&mut body);
    if let Some(path) = report_path("crash") {
        match fs::write(&path, body) {
            Ok(()) => tracing::error!(?path, "saved watchdog crash report"),
            Err(error) => tracing::error!(?path, %error, "could not save watchdog crash report"),
        }
    }
}

/// 卡死时服主最想知道是哪个插件：列出进去了还没回来的回调。没有就不写这一段。
/// A hang is often one plugin: list the callbacks entered but not returned, or write nothing.
fn push_plugins(body: &mut String) {
    let running = mc_bamboo_plugin::running_callbacks();
    if running.is_empty() {
        return;
    }
    body.push_str("\n-- Plugin callbacks still running --\n");
    for (plugin, callback, count) in running {
        body.push_str(&format!("{plugin}: {callback} x{count}\n"));
    }
    if let Some((plugin, callback)) = mc_bamboo_plugin::current_callback() {
        body.push_str(&format!("On this thread: {plugin} {callback}\n"));
    }
}

fn push_beacons(body: &mut String) {
    for line in crate::island_beacon::snapshot_lines() {
        body.push_str(&line);
        body.push('\n');
    }
}

/// 只有玩家所属的线程写坐标。交替写两份，写完才发布，线程中途停住也能读上一份。
/// One player owner writes alternating slots. A stalled writer leaves the last complete slot readable.
#[derive(Debug)]
pub(crate) struct PlayerSpot {
    name: String,
    positions: [[AtomicU64; 3]; 2],
    published: AtomicU64,
}

impl PlayerSpot {
    fn new(name: &str, pos: Vec3) -> Self {
        Self {
            name: name.to_owned(),
            positions: std::array::from_fn(|_| {
                [pos.x, pos.y, pos.z].map(|x| AtomicU64::new(x.to_bits()))
            }),
            published: AtomicU64::new(0),
        }
    }

    pub(crate) fn update(&self, pos: Vec3) {
        let next = self.published.load(Ordering::Relaxed).wrapping_add(1);
        // 若读者看到下一轮覆盖的分量，末尾复查也必须看到中间的版本变化。
        // A reader seeing an overwritten component must also see the intervening publication.
        atomic::fence(Ordering::Release);
        for (slot, value) in self.positions[next as usize & 1]
            .iter()
            .zip([pos.x, pos.y, pos.z])
        {
            slot.store(value.to_bits(), Ordering::Relaxed);
        }
        self.published.store(next, Ordering::Release);
    }

    fn read(&self) -> Option<[f64; 3]> {
        for _ in 0..3 {
            let before = self.published.load(Ordering::Acquire);
            let values = self.positions[before as usize & 1]
                .each_ref()
                .map(|x| f64::from_bits(x.load(Ordering::Relaxed)));
            atomic::fence(Ordering::Acquire);
            if self.published.load(Ordering::Relaxed) == before {
                return Some(values);
            }
        }
        None
    }
}

#[derive(Default)]
struct PlayerBoard {
    islands: Mutex<BTreeMap<u32, Vec<Weak<PlayerSpot>>>>,
}

static PLAYERS: PlayerBoard = PlayerBoard {
    islands: Mutex::new(BTreeMap::new()),
};

impl PlayerBoard {
    fn publish(&self, living: &[u32], parked: Vec<(u32, Vec<Weak<PlayerSpot>>)>) {
        let Ok(mut islands) = self.islands.try_lock() else {
            return;
        };
        islands.retain(|island, _| living.contains(island));
        islands.extend(parked);
    }

    fn describe(&self, body: &mut String) {
        let Ok(islands) = self.islands.try_lock() else {
            body.push_str("(player snapshot busy; positions unavailable)\n");
            return;
        };
        let mut seen = std::collections::BTreeSet::new();
        for (island, spots) in islands.iter() {
            for spot in spots.iter().filter_map(Weak::upgrade) {
                if !seen.insert(Arc::as_ptr(&spot)) {
                    continue;
                }
                let Some([x, y, z]) = spot.read() else {
                    body.push_str(&format!(
                        "{} on island {island}, position changing\n",
                        spot.name
                    ));
                    continue;
                };
                body.push_str(&format!(
                    "{} at ({x:.2}, {y:.2}, {z:.2}) on island {island}\n",
                    spot.name
                ));
            }
        }
        if seen.is_empty() {
            body.push_str("(no players in the last snapshot)\n");
        }
    }
}

pub(crate) fn enabled() -> bool {
    STATE.get().is_some()
}

/// 进服时立即登记，玩家离开后弱引用自然失效。
/// Register on join. A departing player leaves only expired weak references.
pub(crate) fn track_player(player: &mut crate::player::Player, island: u32) {
    if !enabled() {
        return;
    }
    let spot = Arc::new(PlayerSpot::new(&player.name, player.position()));
    if let Ok(mut islands) = PLAYERS.islands.try_lock() {
        islands
            .entry(island)
            .or_default()
            .push(Arc::downgrade(&spot));
    }
    player.report_position = Some(spot);
}

/// 每秒只更新岛归属。正在运行的岛仍可通过弱引用读到玩家刚写入的位置。
/// Refresh only membership each second. Positions remain live on away islands.
pub(crate) fn publish_players(living: &[u32], parked: Vec<(u32, Vec<Weak<PlayerSpot>>)>) {
    PLAYERS.publish(living, parked);
}

fn push_players(body: &mut String) {
    PLAYERS.describe(body);
}

/// 崩溃报告文件名的时间部分，照官方 `yyyy-MM-dd_HH.mm.ss`。
///
/// The timestamp part of a crash-report filename, matching the official
/// `yyyy-MM-dd_HH.mm.ss`.
fn timestamp() -> String {
    chrono::Local::now().format("%Y-%m-%d_%H.%M.%S").to_string()
}

fn build_info() -> &'static str {
    STATE
        .get()
        .map(|state| state.build_info.as_str())
        .unwrap_or("<not configured>")
}

/// 选一个还没用过的 `crash-reports/<prefix>-<timestamp>-server.txt`。同一秒里已经有一份
/// 时加序号（几条线程同时 panic、或者一秒里判死几个岛），免得互相覆盖。
///
/// Pick an unused `crash-reports/<prefix>-<timestamp>-server.txt`. When one
/// already exists for the same second (several threads panicking at once, or
/// several islands declared dead within a second) a suffix keeps them from
/// overwriting each other.
fn report_path(prefix: &str) -> Option<PathBuf> {
    let state = STATE.get()?;
    let stamp = timestamp();
    let mut path = state.dir.join(format!("{prefix}-{stamp}-server.txt"));
    let mut index = 2usize;
    while path.exists() {
        path = state
            .dir
            .join(format!("{prefix}-{stamp}-{index}-server.txt"));
        index += 1;
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_io_report_keeps_the_level_and_sanitizes_only_the_file_name() {
        let (file, text) = chunk_report(
            "foo.bar/baz:?*",
            mc_bamboo_core::DimId::Nether,
            mc_bamboo_core::ChunkPos::new(3, -7),
            "load",
            "chunk",
            "truncated data",
            "2026-12-13_08.02.01",
        );
        assert_eq!(file, "chunk-foo_bar_baz___-2026-12-13_08.02.01-server.txt");
        for expected in [
            "Chunk load failure",
            "truncated data",
            "Level: foo.bar/baz:?*",
            "Dimension: minecraft:the_nether",
            "Storage: chunk",
            "Position: [3, -7]",
        ] {
            assert!(text.contains(expected), "{text}");
        }
    }

    fn spot(name: &str, x: f64) -> Arc<PlayerSpot> {
        Arc::new(PlayerSpot::new(name, Vec3::new(x, 64.0, -3.5)))
    }

    #[test]
    fn live_report_position_follows_an_away_player_and_expires_on_leave() {
        use crate::world::tests::Harness;
        let mut server = Harness::new(2);
        let client = server.join_and_settle("Alex");
        let board = PlayerBoard::default();
        let region = server.region();
        let tracked = spot("Alex", 1.0);
        board.publish(&[1], vec![(1, vec![Arc::downgrade(&tracked)])]);
        region.players.get_mut(&client.id).unwrap().report_position = Some(tracked);
        board.publish(&[1], vec![]);
        region.move_player(client.id, Vec3::new(18.25, 70.5, -21.75));
        let mut text = String::new();
        board.describe(&mut text);
        assert!(
            text.contains("Alex at (18.25, 70.50, -21.75) on island 1"),
            "{text}"
        );
        drop(region.remove_player(client.id));
        text.clear();
        board.describe(&mut text);
        assert!(!text.contains("Alex"), "{text}");
    }

    /// 停放着的岛换成新快照，不在手里的岛沿用旧的，没了的岛删掉。
    ///
    /// Parked islands get a new snapshot, islands that are away keep the old
    /// one, and islands that are gone are removed.
    #[test]
    fn the_player_board_keeps_absent_islands_and_forgets_dead_ones() {
        let board = PlayerBoard::default();
        let mut text = String::new();
        board.describe(&mut text);
        assert!(text.contains("no players in the last snapshot"), "{text}");

        let alex = spot("Alex", 1.0);
        let steve = spot("Steve", 2.0);
        let gone = spot("Gone", 3.0);
        let moved = spot("Alex", 9.25);
        board.publish(
            &[0, 1, 2],
            vec![
                (0, vec![Arc::downgrade(&alex)]),
                (1, vec![Arc::downgrade(&steve)]),
                (2, vec![Arc::downgrade(&gone)]),
            ],
        );
        // 岛 1 不在手里，岛 2 没了。
        // Island 1 is away and island 2 is gone.
        board.publish(&[0, 1], vec![(0, vec![Arc::downgrade(&moved)])]);
        let mut text = String::new();
        board.describe(&mut text);
        assert!(
            text.contains("Alex at (9.25, 64.00, -3.50) on island 0"),
            "{text}"
        );
        assert!(
            text.contains("Steve at (2.00, 64.00, -3.50) on island 1"),
            "{text}"
        );
        assert!(!text.contains("Gone"), "{text}");
    }

    /// 报告正在读的时候，发布直接跳过，不等锁。
    ///
    /// While a report is reading, publishing is skipped instead of waiting.
    #[test]
    fn publishing_never_waits_for_a_reader() {
        let board = PlayerBoard::default();
        let alex = spot("Alex", 1.0);
        let reader = board.islands.lock().unwrap();
        board.publish(&[0], vec![(0, vec![Arc::downgrade(&alex)])]);
        assert!(reader.is_empty());
        let mut text = String::new();
        board.describe(&mut text);
        assert!(text.contains("player snapshot busy"), "{text}");
    }
}
