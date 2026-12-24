//! `/debug`、`/perf` 和 `/jfr`：官方 `DebugCommand`、`PerfCommand` 和 `JfrCommand`。
//!
//! `/debug start|stop` 量两次之间的墙上时间和服务器刻数（官方 `MinecraftServer.TimeProfiler`）。
//! `/perf start` 下一轮循环开始录，最长十秒；停下时向发起人报告时长和刻数，再在服务器目录的
//! `debug/profiling` 下写一份 zip 报告。报告的文件名照官方，内容是 Bamboo 自己量的每刻间隔，
//! 不是官方采样器的格式。没有 JVM 飞行记录器，`/jfr` 按官方记录器没在录时的路径失败。
//! `/debug function` 照官方 `DebugCommand.Tracer` 追踪函数，追踪文件在后台线程写进服务器目录的
//! `debug/` 下。
//!
//! `/debug`, `/perf` and `/jfr`: vanilla `DebugCommand`, `PerfCommand` and `JfrCommand`.
//! `/debug start|stop` measures wall time and server ticks in between (vanilla
//! `MinecraftServer.TimeProfiler`). `/perf start` records from the next loop for at most ten
//! seconds, reports duration and ticks to its source when it stops, then writes a zip report
//! under the server directory's `debug/profiling`. The file name is vanilla's; the content is
//! Bamboo's own tick intervals, not vanilla's sampler format. With no JVM flight recorder,
//! `/jfr` fails like vanilla's recorder when it is not recording. `/debug function` traces
//! functions like vanilla `DebugCommand.Tracer`, and a background thread writes the trace
//! under the server directory's `debug/`.

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use mc_bamboo_command::ParsedCommand;
use mc_bamboo_protocol::text::Component;

use super::{
    CommandWorld,
    feedback::{self, CommandFail, fail, fail_with},
    world_border::format_fixed,
};
use crate::{global::Global, inbound::PlayerId, region::Region};

/// 官方 `ActiveMetricsRecorder.PROFILING_MAX_DURATION_SECONDS`。
const PERF_MAX_DURATION: Duration = Duration::from_secs(10);

/// `/perf` 一次录制。 / One `/perf` recording.
struct PerfRun {
    source: PlayerId,
    start: Instant,
    last: Instant,
    ticks: i32,
    killed: bool,
    intervals: Vec<Duration>,
}

/// 写完的报告：发起人和文件名（写失败时为 `None`）。
/// A finished report: its source and file name (`None` when writing failed).
type Saved = Arc<Mutex<Vec<(PlayerId, Option<String>)>>>;

/// `/debug` 和 `/perf` 的状态，挂在 [`Global`] 上。都没在用时每轮只看几个字段。
///
/// `/debug` and `/perf` state on [`Global`]. When neither is in use a loop checks a few fields.
#[derive(Default)]
pub(crate) struct TickProfilers {
    /// 官方 `debugCommandProfilerDelayStart`。
    debug_delay_start: bool,
    /// 官方 `debugCommandProfiler`：开始的时刻和那时的 `tickCount`。
    debug: Option<(Instant, i32)>,
    /// 官方 `willStartRecordingMetrics` 和回调绑定的来源。
    perf_pending: Option<PlayerId>,
    perf: Option<PerfRun>,
    saved: Saved,
    saving: usize,
    /// 服务器目录；不存档的世界没有。 / The server directory; none for an unsaved world.
    pub(crate) server_dir: Option<PathBuf>,
}

/// `/perf` 停下时要发的东西。 / What a stopping `/perf` sends.
pub(crate) struct PerfStopped {
    pub(crate) source: PlayerId,
    pub(crate) message: Component,
    report: String,
}

impl TickProfilers {
    /// 这一轮有没有事要做。 / Whether this loop has anything to do.
    pub(crate) fn active(&self) -> bool {
        self.debug_delay_start
            || self.perf_pending.is_some()
            || self.perf.is_some()
            || self.saving > 0
    }

    /// 官方 `isTimeProfilerRunning`。
    fn debug_running(&self) -> bool {
        self.debug_delay_start || self.debug.is_some()
    }

    /// 官方 `stopTimeProfiler`：还没真正开始时是空结果，延迟开始的标记留着。
    ///
    /// Vanilla `stopTimeProfiler`: empty results before the real start, and the delayed
    /// start flag stays.
    fn stop_debug(&mut self, now: Instant, ticks: i32) -> (Duration, i32) {
        match self.debug.take() {
            Some((start, start_ticks)) => (
                now.saturating_duration_since(start),
                ticks.wrapping_sub(start_ticks),
            ),
            None => (Duration::ZERO, 0),
        }
    }

    /// 官方 `runServer` 一轮的开头：先结束上一轮该停的 `/perf`（官方在上一轮末尾的
    /// `endMetricsRecordingTick`，等完下一刻才查），再锁存 `/debug` 和 `/perf` 的开始，
    /// 最后给录制中的 `/perf` 记一刻。`ticks` 是这一轮 `++tickCount` 之前的值。
    ///
    /// The start of a vanilla `runServer` loop: first stop a `/perf` due since the last loop
    /// (vanilla checks in `endMetricsRecordingTick` after the wait for the next tick), then
    /// latch the `/debug` and `/perf` starts, then count a tick for a running `/perf`. `ticks`
    /// is the value before this loop's `++tickCount`.
    pub(crate) fn begin_tick(&mut self, now: Instant, ticks: i32) -> Option<PerfStopped> {
        let mut stopped = None;
        if self
            .perf
            .as_ref()
            .is_some_and(|run| run.killed || now > run.start + PERF_MAX_DURATION)
            && let Some(run) = self.perf.take()
        {
            stopped = Some(run.finish(now));
        }
        if self.debug_delay_start {
            self.debug_delay_start = false;
            self.debug = Some((now, ticks));
        }
        if let Some(source) = self.perf_pending.take() {
            self.perf = Some(PerfRun {
                source,
                start: now,
                last: now,
                ticks: 0,
                killed: false,
                intervals: Vec::new(),
            });
        }
        if let Some(run) = &mut self.perf {
            run.ticks = run.ticks.wrapping_add(1);
            if run.ticks > 1 {
                run.intervals.push(now.saturating_duration_since(run.last));
            }
            run.last = now;
        }
        stopped
    }

    /// 在后台线程写 `/perf` 的报告。`server_dir` 是 `None`（不存档的世界）时直接算失败。
    ///
    /// Write a `/perf` report on a background thread. With no `server_dir` (a world that is
    /// not saved) it simply fails.
    pub(crate) fn save_report(
        &mut self,
        stopped: PerfStopped,
        server_dir: Option<PathBuf>,
        level_name: String,
    ) {
        self.saving += 1;
        let saved = Arc::clone(&self.saved);
        let source = stopped.source;
        let stamp = chrono::Local::now().format("%Y-%m-%d_%H.%M.%S").to_string();
        let job = move || {
            let name = server_dir.and_then(|dir| {
                write_report(
                    &dir.join("debug").join("profiling"),
                    &format!(
                        "{stamp}-{level_name}-{}",
                        mc_bamboo_data::version::GAME_VERSION
                    ),
                    &stopped.report,
                )
                .inspect_err(|error| tracing::error!("Failed to save profiling report: {error}"))
                .ok()
            });
            if let Ok(mut saved) = saved.lock() {
                saved.push((source, name));
            }
        };
        if std::thread::Builder::new()
            .name("perf-report".into())
            .spawn(job)
            .is_err()
            && let Ok(mut saved) = self.saved.lock()
        {
            saved.push((source, None));
        }
    }

    /// 取走写完的报告。没在写时不碰锁。
    ///
    /// Take the finished reports. No lock is touched when nothing is being written.
    pub(crate) fn take_saved(&mut self) -> Vec<(PlayerId, Option<String>)> {
        if self.saving == 0 {
            return Vec::new();
        }
        let done = self
            .saved
            .lock()
            .map(|mut saved| std::mem::take(&mut *saved))
            .unwrap_or_default();
        self.saving = self.saving.saturating_sub(done.len());
        done
    }
}

impl PerfRun {
    /// 官方 `PerfCommand.whenStopped` 的消息和交给报告的内容。
    ///
    /// Vanilla `PerfCommand.whenStopped`'s message and the report content.
    fn finish(self, now: Instant) -> PerfStopped {
        let elapsed = now.saturating_duration_since(self.start);
        let seconds = elapsed.as_nanos() as f64 / 1e9;
        let rate = f64::from(self.ticks) / seconds;
        let mut report = format!(
            "// Bamboo tick intervals (ms)\n\nDuration: {} s\nTicks: {}\nTicks per second: {}\n\n",
            format_fixed(seconds, 2),
            self.ticks,
            format_fixed(rate, 2),
        );
        for (index, interval) in self.intervals.iter().enumerate() {
            report.push_str(&format!(
                "{}\t{}\n",
                index + 1,
                format_fixed(interval.as_nanos() as f64 / 1e6, 3)
            ));
        }
        PerfStopped {
            source: self.source,
            message: Component::translate(
                "commands.perf.stopped",
                [
                    format_fixed(seconds, 2).into(),
                    self.ticks.into(),
                    format_fixed(rate, 2).into(),
                ],
            ),
            report,
        }
    }
}

/// 官方 `FileUtil.sanitizeName`：非法文件名字符和 `.`、`/`、`"` 都换成 `_`。
///
/// Vanilla `FileUtil.sanitizeName`: illegal file name characters and `.`, `/`, `"` become `_`.
fn sanitize_name(name: &str) -> String {
    const ILLEGAL: &[char] = &[
        '/', '\n', '\r', '\t', '\0', '\x0c', '`', '?', '*', '\\', '<', '>', '|', '"', ':', '.',
    ];
    name.chars()
        .map(|c| if ILLEGAL.contains(&c) { '_' } else { c })
        .collect()
}

/// 官方 `PerfCommand.saveResults`：在 `dir` 下找一个没用过的 `名字.zip`（重名时加 ` (n)`），
/// 写进 `system.txt` 和 `profiling.txt`，返回文件名。
///
/// Vanilla `PerfCommand.saveResults`: find an unused `name.zip` under `dir` (adding ` (n)` on
/// a clash), write `system.txt` and `profiling.txt` into it and return the file name.
fn write_report(dir: &Path, name: &str, report: &str) -> std::io::Result<String> {
    std::fs::create_dir_all(dir)?;
    let name = sanitize_name(name);
    let mut counter = 0u32;
    let (file_name, file) = loop {
        let file_name = if counter == 0 {
            format!("{name}.zip")
        } else {
            format!("{name} ({counter}).zip")
        };
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(&file_name))
        {
            Ok(file) => break (file_name, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => counter += 1,
            Err(error) => return Err(error),
        }
    };
    let mut zip = Zip::new(std::io::BufWriter::new(file));
    zip.add("system.txt", system_report().as_bytes())?;
    zip.add("profiling.txt", report.as_bytes())?;
    zip.finish()?;
    Ok(file_name)
}

/// 报告里的 `system.txt`。 / The report's `system.txt`.
fn system_report() -> String {
    format!(
        "-- System Details --\nDetails:\n\tMinecraft Version: {}\n\tOperating System: {} ({})\n\tCPUs: {}\n",
        mc_bamboo_data::version::GAME_VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::thread::available_parallelism().map_or(1, usize::from),
    )
}

/// 只存不压的最小 zip 写入器，够写两个文本文件。
///
/// A minimal stored (uncompressed) zip writer, enough for two text files.
struct Zip<W: Write> {
    out: W,
    offset: u32,
    central: Vec<u8>,
    entries: u16,
}

fn too_big() -> std::io::Error {
    std::io::Error::other("profiling report too large")
}

impl<W: Write> Zip<W> {
    fn new(out: W) -> Self {
        Self {
            out,
            offset: 0,
            central: Vec::new(),
            entries: 0,
        }
    }

    fn add(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
        let size = u32::try_from(data.len()).map_err(|_| too_big())?;
        let name_len = u16::try_from(name.len()).map_err(|_| too_big())?;
        let crc = crc32(data);
        // 本地头和中央目录共有的一段：版本、标志、只存、时间、日期（1980-01-01）、
        // CRC、两个大小、名字长度、扩展字段长度。
        // The part shared by the local header and the central directory: version, flags,
        // stored, time, date (1980-01-01), CRC, both sizes, name length, extra length.
        let common = |out: &mut Vec<u8>| {
            for half in [20u16, 0, 0, 0, 0x21] {
                out.extend_from_slice(&half.to_le_bytes());
            }
            for word in [crc, size, size] {
                out.extend_from_slice(&word.to_le_bytes());
            }
            out.extend_from_slice(&name_len.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
        };
        let mut local = Vec::with_capacity(30 + name.len());
        local.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        common(&mut local);
        local.extend_from_slice(name.as_bytes());
        self.out.write_all(&local)?;
        self.out.write_all(data)?;

        self.central
            .extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        self.central.extend_from_slice(&20u16.to_le_bytes());
        common(&mut self.central);
        // 注释长度、磁盘号、内部属性、外部属性。
        // Comment length, disk number, internal and external attributes.
        self.central.extend_from_slice(&[0; 10]);
        self.central.extend_from_slice(&self.offset.to_le_bytes());
        self.central.extend_from_slice(name.as_bytes());

        let written = u32::try_from(local.len() + data.len()).map_err(|_| too_big())?;
        self.offset = self.offset.checked_add(written).ok_or_else(too_big)?;
        self.entries = self.entries.checked_add(1).ok_or_else(too_big)?;
        Ok(())
    }

    fn finish(mut self) -> std::io::Result<()> {
        let central_len = u32::try_from(self.central.len()).map_err(|_| too_big())?;
        self.out.write_all(&self.central)?;
        let mut end = Vec::with_capacity(22);
        end.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        end.extend_from_slice(&[0; 4]);
        end.extend_from_slice(&self.entries.to_le_bytes());
        end.extend_from_slice(&self.entries.to_le_bytes());
        end.extend_from_slice(&central_len.to_le_bytes());
        end.extend_from_slice(&self.offset.to_le_bytes());
        end.extend_from_slice(&0u16.to_le_bytes());
        self.out.write_all(&end)?;
        self.out.flush()
    }
}

/// zip 用的 CRC-32（IEEE，反射多项式 `0xEDB88320`）。
/// The CRC-32 zip uses (IEEE, reflected polynomial `0xEDB88320`).
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// 官方 `DebugCommand.start`。
pub(super) fn debug_start(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    if global.profilers.debug_running() {
        return Err(fail("commands.debug.alreadyRunning"));
    }
    global.profilers.debug_delay_start = true;
    feedback::success(
        region,
        id,
        Component::translate("commands.debug.started", []),
        true,
    );
    feedback::set_result(0);
    Ok(())
}

/// 官方 `DebugCommand.stop`：返回值是每秒刻数取整。
///
/// Vanilla `DebugCommand.stop`: the result is the ticks per second, truncated.
pub(super) fn debug_stop(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    if !global.profilers.debug_running() {
        return Err(fail("commands.debug.notRunning"));
    }
    let ticks_now = global.server_ticks();
    let (elapsed, ticks) = global.profilers.stop_debug(Instant::now(), ticks_now);
    let (message, result) = debug_stopped(elapsed, ticks);
    feedback::success(region, id, message, true);
    feedback::set_result(result);
    Ok(())
}

/// `commands.debug.stopped` 和命令的返回值。
/// `commands.debug.stopped` and the command result.
fn debug_stopped(elapsed: Duration, ticks: i32) -> (Component, i32) {
    let seconds = elapsed.as_nanos() as f64 / 1e9;
    let rate = f64::from(ticks) / seconds;
    (
        Component::translate(
            "commands.debug.stopped",
            [
                format_fixed(seconds, 2).into(),
                ticks.into(),
                format_fixed(rate, 2).into(),
            ],
        ),
        // Java 的 `d2i`：NaN 是 0，越界饱和，和 `as` 一样。
        // Java `d2i`: NaN is 0 and out-of-range saturates, the same as `as`.
        rate as i32,
    )
}

/// 官方 `DebugCommand.TraceCustomExecutor.runGuarded`：`return run` 里和已经在追踪时拒绝；
/// 给上下文装上追踪器，每个函数换成输出是追踪器、权限至少 2 的来源排一次调用，最后排一条
/// 给发起人的结果。没有服务器目录（不存档的世界）时走官方建文件失败的分支：报
/// `traceFailed`，不排函数，结果照发。
///
/// Vanilla `DebugCommand.TraceCustomExecutor.runGuarded`: refused under `return run` and
/// while already tracing. It installs a tracer on the context, queues one call per function
/// with the tracer as output and a permission of at least 2, and queues the result for the
/// sender last. Without a server directory (an unsaved world) it takes vanilla's failed file
/// branch: `traceFailed` is reported, no function is queued, and the result is still sent.
pub(super) fn debug_function(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    use crate::{
        datapack::{exec, trace::Tracer},
        global_port::GlobalPort,
    };
    if exec::tail_mode().returning {
        return Err(fail("commands.debug.function.noReturnRun"));
    }
    if exec::tracing() {
        return Err(fail("commands.debug.function.noRecursion"));
    }
    let text = parsed
        .get("name")
        .and_then(mc_bamboo_command::Value::as_str)
        .ok_or_else(|| fail("command.failed"))?;
    let named = super::function::named(region, text)?;
    let file = format!(
        "debug-trace-{}.txt",
        chrono::Local::now().format("%Y-%m-%d_%H.%M.%S")
    );
    let directory = global
        .profilers
        .server_dir
        .as_ref()
        .map(|dir| dir.join("debug"));
    let sender = exec::Bound::current(region, id);
    let traced = exec::Bound {
        traced: true,
        permission: Some(super::source::level(region, id).max(2)),
        function: false,
        ..sender
    };
    let mut port = GlobalPort::Direct(global);
    exec::in_context(&mut port, region, |_, region| {
        let mut functions = 0;
        let mut total = 0i32;
        let mut only = None;
        if let Some(directory) = directory {
            exec::start_trace(Tracer::new(directory.join(&file)));
            for function in named.functions.iter() {
                match function.instantiate(None) {
                    Ok(body) => {
                        functions += 1;
                        total = total.wrapping_add(body.len() as i32);
                        only = Some(function.id.to_string());
                        exec::queue_traced_call(&function.id, body, traced);
                    }
                    Err(failure) => {
                        sender.enter(|| feedback::send_failure(region, id, &failure.message));
                    }
                }
            }
        } else {
            tracing::warn!("Tracing failed: no server directory");
            let message = Component::translate("commands.debug.function.traceFailed", []);
            sender.enter(|| feedback::send_failure(region, id, &message));
        }
        // `CommandResponseTracker.dispatch`：正好一个函数用单数，否则复数。
        // `CommandResponseTracker.dispatch`: exactly one function is singular, else plural.
        let message = match (functions, only) {
            (1, Some(function)) => Component::translate(
                "commands.debug.function.success.single",
                [total.into(), function.into(), file.into()],
            ),
            _ => Component::translate(
                "commands.debug.function.success.multiple",
                [total.into(), functions.into(), file.into()],
            ),
        };
        exec::queue_message(sender, message);
    });
    Ok(())
}

/// 官方 `PerfCommand.startProfilingDedicatedServer`：下一轮循环才开始录，这条消息不通知 OP。
///
/// Vanilla `PerfCommand.startProfilingDedicatedServer`: recording starts with the next loop,
/// and this message is not broadcast to operators.
pub(super) fn perf_start(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    if global.profilers.perf.is_some() {
        return Err(fail("commands.perf.alreadyRunning"));
    }
    global.profilers.perf_pending = Some(id);
    feedback::success(
        region,
        id,
        Component::translate("commands.perf.started", []),
        false,
    );
    feedback::set_result(0);
    Ok(())
}

/// 官方 `PerfCommand.stopProfilingDedicatedServer`：只拉下开关，这一轮末尾才停。
///
/// Vanilla `PerfCommand.stopProfilingDedicatedServer`: only flips the kill switch; the
/// recording stops at the end of this loop.
pub(super) fn perf_stop(
    global: &mut Global,
    _region: &mut CommandWorld<'_>,
    _id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let Some(run) = &mut global.profilers.perf else {
        return Err(fail("commands.perf.notRunning"));
    };
    run.killed = true;
    feedback::set_result(0);
    Ok(())
}

/// 官方 `JfrCommand.startJfr`：没有飞行记录器可开。
///
/// Vanilla `JfrCommand.startJfr`: there is no flight recorder to start.
pub(super) fn jfr_start(
    _global: &mut Global,
    _region: &mut CommandWorld<'_>,
    _id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    Err(fail("commands.jfr.start.failed"))
}

/// 官方 `JfrCommand.stopJfr`：`JfrProfiler.stop` 没在录时抛 `Not currently profiling`。
///
/// Vanilla `JfrCommand.stopJfr`: `JfrProfiler.stop` throws `Not currently profiling` when
/// nothing is recording.
pub(super) fn jfr_stop(
    _global: &mut Global,
    _region: &mut CommandWorld<'_>,
    _id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    Err(fail_with(
        "commands.jfr.dump.failed",
        ["Not currently profiling".into()],
    ))
}

/// 发 `/perf` 停下和报告写完的消息（官方都是 `sendSuccess(.., false)`，写失败是 `sendFailure`）。
///
/// Send the `/perf` stopped and report messages (vanilla `sendSuccess(.., false)`, and
/// `sendFailure` when the write fails).
pub(crate) fn send_perf_messages(
    region: &mut Region,
    stopped: Option<(PlayerId, Component)>,
    saved: Vec<(PlayerId, Option<String>)>,
) {
    if let Some((source, message)) = stopped {
        feedback::success(region, source, message, false);
    }
    for (source, name) in saved {
        match name {
            Some(name) => feedback::success(
                region,
                source,
                Component::translate("commands.perf.reportSaved", [name.into()]),
                false,
            ),
            None => feedback::report(region, source, "", &fail("commands.perf.reportFailed")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::test_support::Scene;

    #[test]
    fn debug_start_waits_for_the_next_loop_and_stop_reports_seconds_ticks_and_rate() {
        let mut scene = Scene::new(&[("Admin", 3)]);
        assert_eq!(scene.run("debug stop").0, ["commands.debug.notRunning"]);
        assert_eq!(
            scene.run("debug start"),
            (vec!["commands.debug.started".into()], Some(0))
        );
        assert_eq!(
            scene.run("debug start").0,
            ["commands.debug.alreadyRunning"]
        );
        let start = Instant::now();
        assert!(scene.global.profilers.begin_tick(start, 7).is_none());
        assert_eq!(scene.global.profilers.debug, Some((start, 7)));
        let (elapsed, ticks) = scene
            .global
            .profilers
            .stop_debug(start + Duration::from_millis(2_500), 57);
        assert_eq!(
            debug_stopped(elapsed, ticks),
            (
                Component::translate(
                    "commands.debug.stopped",
                    ["2.50".into(), 50.into(), "20.00".into()]
                ),
                20
            )
        );
        assert!(!scene.global.profilers.debug_running());
        assert!(!scene.global.profilers.active());
    }

    #[test]
    fn debug_stop_before_the_next_loop_is_empty_and_keeps_the_delayed_start() {
        let mut scene = Scene::new(&[("Admin", 3)]);
        scene.run("debug start");
        assert_eq!(
            scene.run("debug stop"),
            (vec!["commands.debug.stopped(0.00, 0, NaN)".into()], Some(0))
        );
        // 官方 `stopTimeProfiler` 不清 `debugCommandProfilerDelayStart`。
        // Vanilla `stopTimeProfiler` leaves `debugCommandProfilerDelayStart` set.
        assert!(scene.global.profilers.debug_running());
    }

    #[test]
    fn perf_records_from_the_next_loop_until_stopped_or_ten_seconds() {
        let mut scene = Scene::new(&[("Owner", 4), ("Admin", 3)]);
        assert_eq!(scene.run("perf stop").0, ["commands.perf.notRunning"]);
        assert_eq!(
            scene.run("perf start"),
            (vec!["commands.perf.started".into()], Some(0))
        );
        // 还没开始录，官方 `isRecordingMetrics` 是假，可以再开一次。
        // Not recording yet: vanilla `isRecordingMetrics` is false, so it can start again.
        assert_eq!(scene.run("perf start").0, ["commands.perf.started"]);
        let start = Instant::now();
        for tick in 0..3 {
            let now = start + Duration::from_millis(50 * tick);
            assert!(scene.global.profilers.begin_tick(now, 0).is_none());
        }
        assert_eq!(scene.run("perf start").0, ["commands.perf.alreadyRunning"]);
        assert_eq!(scene.run("perf stop"), (vec![], Some(0)));
        let stopped = scene
            .global
            .profilers
            .begin_tick(start + Duration::from_millis(150), 0)
            .unwrap();
        assert_eq!(stopped.source, scene.id(0));
        assert_eq!(
            stopped.message,
            Component::translate(
                "commands.perf.stopped",
                ["0.15".into(), 3.into(), "20.00".into()]
            )
        );
        assert!(!scene.global.profilers.active());

        // 不叫停时第十秒之后那一轮停下，那一轮不算。
        // Without a stop it ends at the first loop past ten seconds, which is not counted.
        scene.run("perf start");
        for tick in 0..=200 {
            let now = start + Duration::from_millis(50 * tick);
            assert!(scene.global.profilers.begin_tick(now, 0).is_none());
        }
        let stopped = scene
            .global
            .profilers
            .begin_tick(start + Duration::from_millis(10_050), 0)
            .unwrap();
        assert_eq!(
            stopped.message,
            Component::translate(
                "commands.perf.stopped",
                ["10.05".into(), 201.into(), "20.00".into()]
            )
        );
    }

    #[test]
    fn perf_without_a_server_directory_reports_the_failed_report() {
        let mut scene = Scene::new(&[("Owner", 4)]);
        scene.run("perf start");
        let start = Instant::now();
        assert!(scene.global.profilers.begin_tick(start, 0).is_none());
        scene.run("perf stop");
        let stopped = scene.global.profilers.begin_tick(start, 0).unwrap();
        scene
            .global
            .profilers
            .save_report(stopped, None, "world".into());
        let saved = loop {
            let saved = scene.global.profilers.take_saved();
            if !saved.is_empty() {
                break saved;
            }
            std::thread::yield_now();
        };
        assert_eq!(saved, [(scene.id(0), None)]);
        assert!(!scene.global.profilers.active());
    }

    #[test]
    fn jfr_reports_the_vanilla_failures() {
        let mut scene = Scene::new(&[("Owner", 4)]);
        assert_eq!(scene.run("jfr start").0, ["commands.jfr.start.failed"]);
        assert_eq!(
            scene.run("jfr stop").0,
            ["commands.jfr.dump.failed(Not currently profiling)"]
        );
    }

    #[test]
    fn report_names_are_sanitized_and_numbered_and_the_zip_lists_both_files() {
        assert_eq!(
            sanitize_name("2026-12-02_10.11.12-my:world-26.3"),
            "2026-12-02_10_11_12-my_world-26_3"
        );
        let dir = std::env::temp_dir().join(format!("bamboo-perf-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(write_report(&dir, "a.b", "x").unwrap(), "a_b.zip");
        assert_eq!(write_report(&dir, "a.b", "x").unwrap(), "a_b (1).zip");
        let bytes = std::fs::read(dir.join("a_b.zip")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        // 结尾的目录记录：两项，中央目录紧接在两个本地项后面。
        // The end record: two entries, the central directory right after both local entries.
        let end = &bytes[bytes.len() - 22..];
        assert_eq!(&end[..4], &0x0605_4b50u32.to_le_bytes());
        assert_eq!(u16::from_le_bytes([end[10], end[11]]), 2);
        let offset = u32::from_le_bytes([end[16], end[17], end[18], end[19]]) as usize;
        assert_eq!(&bytes[offset..offset + 4], &0x0201_4b50u32.to_le_bytes());
        assert_eq!(&bytes[..4], &0x0403_4b50u32.to_le_bytes());
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
