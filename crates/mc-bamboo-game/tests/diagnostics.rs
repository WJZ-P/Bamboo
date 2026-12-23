//! 日志归档和崩溃报告的集成测试，单独一个测试二进制：`configure` 装的全局 panic
//! 钩子只在这个进程里生效，不会渗到别的测试二进制。
//!
//! Integration tests for log archiving and crash reports, in a dedicated test
//! binary so the global panic hook installed by `configure` stays isolated.

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
};

use mc_bamboo_game::diagnostics;
use mc_bamboo_plugin::{Loader, abi};

fn temp_dir() -> PathBuf {
    let path = std::env::temp_dir().join(format!("bamboo-diagnostics-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&path).unwrap();
    path
}

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        Self(temp_dir())
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// 启动时把上一份 latest.log 按官方命名 gzip 归档，内容逐字节还原。
///
/// Startup gzips the previous latest.log under the official name; the content
/// round-trips byte for byte.
#[test]
fn archiving_gzips_the_previous_latest_log() {
    let temp = Temp::new();
    let logs = temp.path().join("logs");
    fs::create_dir_all(&logs).unwrap();
    fs::write(
        logs.join("latest.log"),
        b"previous session log\nsecond line\n",
    )
    .unwrap();

    diagnostics::archive_latest_log(&logs);

    assert!(
        !logs.join("latest.log").exists(),
        "the old latest.log is moved away"
    );
    let gz = fs::read_dir(&logs)
        .unwrap()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .find(|path| path.extension().and_then(|ext| ext.to_str()) == Some("gz"))
        .expect("a .log.gz archive");
    let name = gz.file_name().unwrap().to_string_lossy();
    assert!(name.ends_with(".log.gz"), "{name}");
    assert!(
        name.chars()
            .take(10)
            .all(|ch| ch.is_ascii_digit() || ch == '-'),
        "name starts with a YYYY-MM-DD date: {name}"
    );
    assert_eq!(gunzip(&gz), "previous session log\nsecond line\n");
}

fn gunzip(path: &Path) -> String {
    let mut decoded = String::new();
    flate2::read::GzDecoder::new(fs::File::open(path).unwrap())
        .read_to_string(&mut decoded)
        .unwrap();
    decoded
}

/// 归档按给定的日期命名，同一天里序号从 1 往上取没用过的；空文件不归档。
///
/// An archive is named after the given date, with the smallest unused index
/// for that day; an empty file is not archived.
#[test]
fn archives_are_numbered_per_day_and_empty_logs_are_skipped() {
    let temp = Temp::new();
    let logs = temp.path().join("logs");
    fs::create_dir_all(&logs).unwrap();
    let day = chrono::NaiveDate::from_ymd_opt(2026, 11, 27).unwrap();

    fs::write(logs.join("latest.log"), b"first\n").unwrap();
    diagnostics::archive_latest_log_dated(&logs, day);
    fs::write(logs.join("latest.log"), b"second\n").unwrap();
    diagnostics::archive_latest_log_dated(&logs, day);
    assert_eq!(gunzip(&logs.join("2026-11-27-1.log.gz")), "first\n");
    assert_eq!(gunzip(&logs.join("2026-11-27-2.log.gz")), "second\n");
    assert!(!logs.join("latest.log").exists());

    fs::write(logs.join("latest.log"), b"").unwrap();
    diagnostics::archive_latest_log_dated(&logs, day);
    assert!(!logs.join("2026-11-27-3.log.gz").exists());
    assert!(logs.join("latest.log").exists());
}

/// 启动时的归档用旧文件最后修改的那一天命名，不是启动当天。
///
/// The startup archive is named after the day the old file was last modified,
/// not the day of the startup.
#[test]
fn the_startup_archive_is_dated_by_the_old_file() {
    let temp = Temp::new();
    let logs = temp.path().join("logs");
    fs::create_dir_all(&logs).unwrap();
    let latest = logs.join("latest.log");
    fs::write(&latest, b"three days ago\n").unwrap();
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 86_400);
    fs::File::options()
        .write(true)
        .open(&latest)
        .unwrap()
        .set_modified(then)
        .unwrap();
    let expected = chrono::DateTime::<chrono::Local>::from(then)
        .format("%Y-%m-%d-1.log.gz")
        .to_string();

    diagnostics::archive_latest_log(&logs);

    assert_eq!(gunzip(&logs.join(expected)), "three days ago\n");
}

type Gate = (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);
static GATE: Mutex<Option<Gate>> = Mutex::new(None);
/// 进了回调就卡住，直到测试放行。 / A plugin whose callback hangs until the test lets go.
static SLEEPY: abi::PluginDescriptor = {
    unsafe extern "C" fn stuck(_: *mut abi::EventHeader, _: u64) -> abi::Status {
        let (entered, gate) = GATE.lock().unwrap().take().unwrap();
        entered.send(()).unwrap();
        let _ = gate.recv();
        abi::Status::OK
    }
    unsafe extern "C" fn load(host: *const abi::HostTable, _: *const abi::LoadInfo) -> abi::Status {
        unsafe { (*host).listen.unwrap()(abi::BLOCK_PLACE, abi::NORMAL, 0, Some(stuck), 0) }
    }
    extern "C" fn nothing() -> abi::Status {
        abi::Status::OK
    }
    abi::PluginDescriptor {
        size: size_of::<abi::PluginDescriptor>() as u32,
        abi_major: abi::ABI_MAJOR,
        abi_minor: abi::ABI_MINOR,
        on_load: Some(load),
        on_enable: Some(nothing),
        on_disable: Some(nothing),
    }
};

/// panic 和岛判死各写一份报告，含消息、位置、线程、版本、信标。
///
/// A panic and an island death each write a report with message, location,
/// thread, build info and beacons.
#[test]
fn a_panic_and_an_island_death_each_write_a_report() {
    let temp = Temp::new();
    let crash = temp.path().join("crash-reports");
    diagnostics::configure(&crash, "Bamboo test (commit test)");
    assert!(crash.is_dir());

    // 只在测试里触发 panic，生产路径没有这个开关。
    // The panic is triggered only in this test; there is no such switch in the
    // production path.
    let result = std::panic::catch_unwind(|| panic!("diagnostics probe panic"));
    assert!(result.is_err());
    let report = find(&crash, "crash-");
    let text = fs::read_to_string(&report).unwrap();
    assert!(text.contains("diagnostics probe panic"), "{text}");
    assert!(text.contains("Thread:"), "{text}");
    assert!(text.contains("Location:"), "{text}");
    assert!(text.contains("Bamboo test (commit test)"), "{text}");
    assert!(text.contains("Island progress beacons"), "{text}");
    assert!(text.contains("Online player positions"), "{text}");
    assert!(
        text.contains("Backtrace") || text.contains("backtrace"),
        "{text}"
    );

    // 岛卡在插件的回调里时，报告点名是哪个插件的哪个回调。
    // With the island stuck in a plugin callback, the report names both.
    let mut loader = Loader::default();
    unsafe { loader.register("sleepy", temp.path(), &SLEEPY) }.unwrap();
    let hooks = loader.freeze().unwrap();
    let (entered, wait) = std::sync::mpsc::channel();
    let (release, gate) = std::sync::mpsc::channel();
    *GATE.lock().unwrap() = Some((entered, gate));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut event = abi::BlockPlace::default();
            unsafe { hooks.dispatch(&mut event, &mut (), None) }
        });
        wait.recv().unwrap();
        diagnostics::write_island_dead_report("island 3 declared dead: phase entities");
        release.send(()).unwrap();
    });
    let dead = find(&crash, "island-dead-");
    let text = fs::read_to_string(&dead).unwrap();
    assert!(text.contains("sleepy: BlockPlace x1"), "{text}");
    assert!(text.contains("island 3 declared dead"), "{text}");
    assert!(text.contains("All island progress beacons"), "{text}");
    assert!(text.contains("Bamboo test (commit test)"), "{text}");
}

/// 找出 crash-reports 目录里以 `prefix` 开头、以 -server.txt 结尾的一份报告。
///
/// Find one report in the crash-reports directory with the given prefix.
fn find(dir: &Path, prefix: &str) -> PathBuf {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(prefix) && name.ends_with("-server.txt"))
        })
        .unwrap_or_else(|| panic!("no {prefix} report in {}", dir.display()))
}
