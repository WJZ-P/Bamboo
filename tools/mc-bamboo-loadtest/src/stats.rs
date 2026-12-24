//! 客户端一侧的统计。所有假玩家共用一个 tokio 运行时，统计只在每秒边界汇总。

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

/// 一秒里收到/发出的数据。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Second {
    pub bytes_in: u64,
    pub packets_in: u64,
    pub chunks_in: u64,
    pub bytes_out: u64,
    pub packets_out: u64,
    /// 这一秒里收到、并且同一连接上之前已经收到过一个的 `set_time` 个数。
    ///
    /// `set_time` packets received this second that had an earlier one on
    /// the same connection.
    pub set_times: u64,
    /// 上面这些 `set_time` 和各自前一个的到达间隔之和（微秒）。
    ///
    /// Sum of their arrival intervals from the previous one (microseconds).
    pub set_time_us: u64,
    /// 上面这些 `set_time` 和各自前一个的 `gameTime` 差之和。
    ///
    /// Sum of their `gameTime` differences from the previous one.
    pub game_ticks: u64,
    /// 这一秒里发出移动包的客户端刻数。
    ///
    /// Client ticks this second that sent a move.
    pub moves: u64,
    /// 这一秒里因为脚下区块还没收到而原地等着的客户端刻数（只在打开 `--wait-for-chunks` 时有）。
    ///
    /// Client ticks this second spent standing still because the chunk underfoot
    /// had not arrived (only with `--wait-for-chunks`).
    pub chunk_waits: u64,
    /// 这一秒里收到的方块变化格数（`block_update` 一格，`section_blocks_update` 一段多格）。
    ///
    /// Block changes received this second (one per `block_update`, several
    /// per `section_blocks_update`).
    pub block_changes: u64,
    /// 服务端打开了几次菜单（`live` 开箱子）。 / Menus the server opened.
    pub menus: u64,
}

/// 一次掉线。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drop {
    pub bot: usize,
    pub at: Duration,
    pub reason: String,
}

/// 一次 `set_time` 间隔：哪名假玩家、到达时刻（从运行开始算）、间隔和 `gameTime` 差。
///
/// One `set_time` interval: which bot, arrival time since the run started,
/// the interval and the `gameTime` difference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickSample {
    pub bot: usize,
    pub at: Duration,
    pub interval: Duration,
    pub game_ticks: i64,
}

/// 只统计 `[from, to)` 这段时间（从运行开始算）里的样本。
///
/// Only samples inside `[from, to)` (since the run started) are counted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    pub from: Duration,
    pub to: Duration,
}

impl Window {
    fn contains(&self, at: Duration) -> bool {
        at >= self.from && at < self.to
    }
}

/// 全体假玩家的共享统计。锁只在一秒一次和连接结束时碰，热路径不拿锁。
#[derive(Debug, Default)]
pub struct Stats {
    inner: Mutex<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    connected: u64,
    login_failures: BTreeMap<String, u64>,
    drops: Vec<Drop>,
    seconds: BTreeMap<u64, Second>,
    rtt_ms: Vec<u64>,
    join_times: Vec<Duration>,
    /// 带到达时刻的往返样本（微秒），给按窗口统计用。
    rtt_timed: Vec<(Duration, u64)>,
    /// 命令往返样本（微秒）和超时次数。
    command_rtt: Vec<(Duration, u64)>,
    command_timeouts: Vec<Duration>,
    /// 开始挖一格到收到确认的样本（微秒）和超时次数。
    ///
    /// Dig-to-acknowledgement samples (microseconds) and timeouts.
    dig_rtt: Vec<(Duration, u64)>,
    dig_timeouts: Vec<Duration>,
    ticks: Vec<TickSample>,
    /// 盯着的格子变了一次：到达时刻（从运行开始算）和它在 `--watch-blocks` 里的序号。
    watched: Vec<(Duration, usize)>,
    /// `--watch-blocks` 给了几格。
    watched_len: usize,
    entity_counts: Vec<(f64, u32)>,
}

/// 收集器的可克隆句柄。
pub type SharedStats = Arc<Stats>;

impl Stats {
    pub fn shared() -> SharedStats {
        Arc::new(Self::default())
    }

    /// 一名假玩家进入 Play 状态。
    pub fn connected(&self, elapsed: Duration, join_time: Duration) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.connected += 1;
        inner.join_times.push(join_time);
        let _ = elapsed;
    }

    /// 一名假玩家没走到 Play。
    pub fn login_failure(&self, reason: String) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        *inner.login_failures.entry(reason).or_default() += 1;
    }

    /// 一名假玩家中途掉线。
    pub fn dropped(&self, bot: usize, at: Duration, reason: String) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.drops.push(Drop { bot, at, reason });
    }

    /// 累加一秒的计数。
    pub fn second(&self, index: u64, sample: Second) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        let slot = inner.seconds.entry(index).or_default();
        slot.bytes_in += sample.bytes_in;
        slot.packets_in += sample.packets_in;
        slot.chunks_in += sample.chunks_in;
        slot.bytes_out += sample.bytes_out;
        slot.packets_out += sample.packets_out;
        slot.set_times += sample.set_times;
        slot.set_time_us += sample.set_time_us;
        slot.game_ticks += sample.game_ticks;
        slot.moves += sample.moves;
        slot.chunk_waits += sample.chunk_waits;
        slot.block_changes += sample.block_changes;
        slot.menus += sample.menus;
    }

    /// 要盯几格（`--watch-blocks`）。窗口报告按这个长度给每格的变化次数，没变过的是 0。
    ///
    /// How many blocks are watched (`--watch-blocks`); the window report gives
    /// one change count per watched block, 0 for those that never changed.
    pub fn watch(&self, len: usize) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.watched_len = len;
    }

    /// 盯着的第 `index` 格变了一次。
    ///
    /// The watched block `index` changed once.
    pub fn watched_change(&self, at: Duration, index: usize) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.watched.push((at, index));
    }

    /// 记一次心跳往返，单位毫秒。
    pub fn keep_alive_rtt(&self, millis: u64) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.rtt_ms.push(millis);
    }

    /// 记一次往返和它的到达时刻（从运行开始算），给按窗口统计用。
    ///
    /// Record a round trip with its arrival time since the run started, for
    /// windowed statistics.
    pub fn timed_rtt(&self, at: Duration, rtt: Duration) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.rtt_timed.push((at, rtt.as_micros() as u64));
    }

    /// 记一次命令往返（发出命令到收到约定的回执）。
    ///
    /// Record a command round trip (command sent to the agreed reply).
    pub fn command_rtt(&self, at: Duration, rtt: Duration) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.command_rtt.push((at, rtt.as_micros() as u64));
    }

    /// 一条命令到下一次该发时还没等到回执。
    ///
    /// A command got no reply before the next one was due.
    pub fn command_timeout(&self, at: Duration) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.command_timeouts.push(at);
    }

    /// 记一次挖方块往返（发出 `START_DESTROY_BLOCK` 到收到 `block_changed_ack`）。
    ///
    /// Record a dig round trip (`START_DESTROY_BLOCK` sent to its
    /// `block_changed_ack`).
    pub fn dig_rtt(&self, at: Duration, rtt: Duration) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.dig_rtt.push((at, rtt.as_micros() as u64));
    }

    /// 到下一次该挖时还没等到确认。
    ///
    /// No acknowledgement before the next dig was due.
    pub fn dig_timeout(&self, at: Duration) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.dig_timeouts.push(at);
    }

    /// 保留窗口两侧的样本，用于核对实测期间的实体数。
    /// Keep samples on both sides of the window to verify the population.
    pub fn entity_count(&self, at: Duration, count: u32) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.entity_counts.push((at.as_secs_f64(), count));
    }

    /// 记一次 `set_time` 间隔。
    ///
    /// Record one `set_time` interval.
    pub fn tick_sample(&self, sample: TickSample) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.ticks.push(sample);
    }

    /// 只看 `window` 里的样本：刻率（按包间隔和按 `gameTime` 两种）、每名假玩家刻率的分布、
    /// 往返、命令往返和挖方块往返的分位数、区块到达速率。
    ///
    /// Samples inside `window` only: tick rate (by packet interval and by
    /// `gameTime`), the per-bot tick-rate distribution, round-trip, command
    /// round-trip and dig round-trip percentiles, and the chunk arrival rate.
    pub fn window_report(&self, window: Window) -> serde_json::Value {
        let inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        let ticks: Vec<&TickSample> = inner
            .ticks
            .iter()
            .filter(|sample| window.contains(sample.at))
            .collect();
        let total_secs: f64 = ticks.iter().map(|s| s.interval.as_secs_f64()).sum();
        let total_game: i64 = ticks.iter().map(|s| s.game_ticks).sum();
        let tps_packets = if total_secs > 0.0 {
            20.0 * ticks.len() as f64 / total_secs
        } else {
            0.0
        };
        let tps_game = if total_secs > 0.0 {
            total_game as f64 / total_secs
        } else {
            0.0
        };
        let mut per_bot: BTreeMap<usize, (u64, f64)> = BTreeMap::new();
        for sample in &ticks {
            let entry = per_bot.entry(sample.bot).or_default();
            entry.0 += 1;
            entry.1 += sample.interval.as_secs_f64();
        }
        let mut bot_tps: Vec<f64> = per_bot
            .values()
            .filter(|(_, secs)| *secs > 0.0)
            .map(|(count, secs)| 20.0 * *count as f64 / secs)
            .collect();
        bot_tps.sort_by(f64::total_cmp);
        let quantile = |values: &[f64], q: f64| -> f64 {
            if values.is_empty() {
                return 0.0;
            }
            let rank = ((values.len() as f64 * q).ceil() as usize).saturating_sub(1);
            values[rank.min(values.len() - 1)]
        };
        let max_interval_ms = ticks
            .iter()
            .map(|s| s.interval.as_secs_f64() * 1000.0)
            .fold(0.0, f64::max);
        let micros = |samples: &[(Duration, u64)]| -> Vec<u64> {
            let mut values: Vec<u64> = samples
                .iter()
                .filter(|(at, _)| window.contains(*at))
                .map(|(_, us)| *us)
                .collect();
            values.sort_unstable();
            values
        };
        let rtt = micros(&inner.rtt_timed);
        let command = micros(&inner.command_rtt);
        let dig = micros(&inner.dig_rtt);
        let ms = |values: &[u64], percent: usize| -> f64 {
            if values.is_empty() {
                return 0.0;
            }
            let rank = (values.len() * percent).div_ceil(100).saturating_sub(1);
            values[rank.min(values.len() - 1)] as f64 / 1000.0
        };
        let within = |times: &[Duration]| times.iter().filter(|at| window.contains(**at)).count();
        let timeouts = within(&inner.command_timeouts);
        let first = window.from.as_secs();
        let last = window.to.as_secs();
        let seconds: Vec<&Second> = inner
            .seconds
            .range(first..last)
            .map(|(_, second)| second)
            .collect();
        let chunks: u64 = seconds.iter().map(|s| s.chunks_in).sum();
        let moves: u64 = seconds.iter().map(|s| s.moves).sum();
        let waits: u64 = seconds.iter().map(|s| s.chunk_waits).sum();
        let block_changes: u64 = seconds.iter().map(|s| s.block_changes).sum();
        let mut watched = vec![0_u64; inner.watched_len];
        for (at, index) in &inner.watched {
            if window.contains(*at)
                && let Some(count) = watched.get_mut(*index)
            {
                *count += 1;
            }
        }
        let span = (last - first).max(1) as f64;
        serde_json::json!({
            "from_secs": window.from.as_secs_f64(),
            "to_secs": window.to.as_secs_f64(),
            "tps_packets": tps_packets,
            "tps_game_time": tps_game,
            "tick_intervals": ticks.len(),
            "tick_interval_max_ms": max_interval_ms,
            "bots_with_ticks": bot_tps.len(),
            "bot_tps_min": bot_tps.first().copied().unwrap_or(0.0),
            "bot_tps_p05": quantile(&bot_tps, 0.05),
            "bot_tps_median": quantile(&bot_tps, 0.5),
            "bot_tps_max": bot_tps.last().copied().unwrap_or(0.0),
            "rtt_p50_ms": ms(&rtt, 50),
            "rtt_p99_ms": ms(&rtt, 99),
            "rtt_max_ms": ms(&rtt, 100),
            "rtt_samples": rtt.len(),
            "command_rtt_p50_ms": ms(&command, 50),
            "command_rtt_p99_ms": ms(&command, 99),
            "command_rtt_max_ms": ms(&command, 100),
            "command_samples": command.len(),
            "command_timeouts": timeouts,
            "dig_rtt_p50_ms": ms(&dig, 50),
            "dig_rtt_p99_ms": ms(&dig, 99),
            "dig_rtt_max_ms": ms(&dig, 100),
            "dig_samples": dig.len(),
            "dig_timeouts": within(&inner.dig_timeouts),
            "chunks": chunks,
            "chunks_per_sec": chunks as f64 / span,
            "moves": moves,
            "chunk_waits": waits,
            "chunk_wait_pct": if moves + waits == 0 {
                0.0
            } else {
                100.0 * waits as f64 / (moves + waits) as f64
            },
            "block_changes": block_changes,
            "menus": seconds.iter().map(|s| s.menus).sum::<u64>(),
            "block_changes_per_sec": block_changes as f64 / span,
            "watched_changes": watched,
            "entity_counts": inner.entity_counts,
        })
    }

    /// 打印人读的报告。基线脚本用 `--json` 再拿一份机器可读的结果。
    pub fn report(&self, bots: usize, duration: Duration) -> Report {
        let inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        let seconds: Vec<Second> = inner.seconds.values().copied().collect();
        let rtt = percentiles(&inner.rtt_ms);
        Report {
            bots,
            connected: inner.connected,
            login_failures: inner.login_failures.clone(),
            drops: inner.drops.clone(),
            seconds: seconds.clone(),
            mean_bytes_in: mean(seconds.iter().map(|s| s.bytes_in)),
            mean_packets_in: mean(seconds.iter().map(|s| s.packets_in)),
            mean_chunks_in: mean(seconds.iter().map(|s| s.chunks_in)),
            mean_bytes_out: mean(seconds.iter().map(|s| s.bytes_out)),
            rtt_p50: rtt[0],
            rtt_p95: rtt[1],
            rtt_p99: rtt[2],
            rtt_max: inner.rtt_ms.iter().copied().max().unwrap_or(0),
            rtt_samples: inner.rtt_ms.len(),
            duration_secs: duration.as_secs_f64(),
        }
    }
}

/// 一份完整的客户端报告。
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub bots: usize,
    pub connected: u64,
    pub login_failures: BTreeMap<String, u64>,
    pub drops: Vec<Drop>,
    pub seconds: Vec<Second>,
    pub mean_bytes_in: f64,
    pub mean_packets_in: f64,
    pub mean_chunks_in: f64,
    pub mean_bytes_out: f64,
    pub rtt_p50: u64,
    pub rtt_p95: u64,
    pub rtt_p99: u64,
    pub rtt_max: u64,
    pub rtt_samples: usize,
    pub duration_secs: f64,
}

impl Report {
    /// 人读的多行报告。
    pub fn text(&self) -> String {
        use std::fmt::Write;

        let mut out = String::new();
        let _ = writeln!(
            out,
            "loadtest clients: {} bots, {:.1}s",
            self.bots, self.duration_secs
        );
        let _ = writeln!(
            out,
            "connected={} login_failures={} dropped={}",
            self.connected,
            self.login_failures.values().sum::<u64>(),
            self.drops.len()
        );
        for (reason, count) in &self.login_failures {
            let _ = writeln!(out, "  login failure x{count}: {reason}");
        }
        for drop in &self.drops {
            let _ = writeln!(
                out,
                "  drop bot {} at {:.1}s: {}",
                drop.bot,
                drop.at.as_secs_f64(),
                drop.reason
            );
        }
        let _ = writeln!(
            out,
            "receive: mean {:.0} bytes/s, {:.0} packets/s, {:.0} chunks/s",
            self.mean_bytes_in, self.mean_packets_in, self.mean_chunks_in
        );
        let _ = writeln!(out, "send: mean {:.0} bytes/s", self.mean_bytes_out);
        let _ = writeln!(
            out,
            "keep-alive rtt: p50={} p95={} p99={} max={} ms ({} samples)",
            self.rtt_p50, self.rtt_p95, self.rtt_p99, self.rtt_max, self.rtt_samples
        );
        let _ = writeln!(out, "per-second receive:");
        for (index, second) in self.seconds.iter().enumerate() {
            let _ = writeln!(
                out,
                "  {:>3}s  bytes={:<12} packets={:<9} chunks={:<9} sent={}",
                index, second.bytes_in, second.packets_in, second.chunks_in, second.bytes_out
            );
        }
        out.pop();
        out
    }

    /// 机器可读的报告，基线脚本用它生成汇总表。
    pub fn json(&self) -> serde_json::Value {
        let failures: Vec<serde_json::Value> = self
            .login_failures
            .iter()
            .map(|(reason, count)| serde_json::json!({ "reason": reason, "count": count }))
            .collect();
        let drops: Vec<serde_json::Value> = self
            .drops
            .iter()
            .map(|drop| {
                serde_json::json!({
                    "bot": drop.bot,
                    "at_secs": drop.at.as_secs_f64(),
                    "reason": drop.reason,
                })
            })
            .collect();
        let seconds: Vec<serde_json::Value> = self
            .seconds
            .iter()
            .map(|second| {
                serde_json::json!({
                    "bytes_in": second.bytes_in,
                    "packets_in": second.packets_in,
                    "chunks_in": second.chunks_in,
                    "bytes_out": second.bytes_out,
                    "packets_out": second.packets_out,
                    "set_times": second.set_times,
                    "set_time_us": second.set_time_us,
                    "game_ticks": second.game_ticks,
                    "moves": second.moves,
                    "chunk_waits": second.chunk_waits,
                    "block_changes": second.block_changes,
                })
            })
            .collect();
        serde_json::json!({
            "bots": self.bots,
            "connected": self.connected,
            "login_failures": failures,
            "drops": drops,
            "seconds": seconds,
            "mean_bytes_in": self.mean_bytes_in,
            "mean_packets_in": self.mean_packets_in,
            "mean_chunks_in": self.mean_chunks_in,
            "mean_bytes_out": self.mean_bytes_out,
            "rtt_p50_ms": self.rtt_p50,
            "rtt_p95_ms": self.rtt_p95,
            "rtt_p99_ms": self.rtt_p99,
            "rtt_max_ms": self.rtt_max,
            "rtt_samples": self.rtt_samples,
            "duration_secs": self.duration_secs,
        })
    }
}

fn mean(values: impl Iterator<Item = u64>) -> f64 {
    let mut sum = 0_u64;
    let mut count = 0_u64;
    for value in values {
        sum = sum.saturating_add(value);
        count += 1;
    }
    if count == 0 {
        0.0
    } else {
        sum as f64 / count as f64
    }
}

/// 返回 p50 / p95 / p99，样本为空时全是 0。
fn percentiles(samples: &[u64]) -> [u64; 3] {
    if samples.is_empty() {
        return [0; 3];
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let at = |percent: usize| {
        let rank = (sorted.len() * percent).div_ceil(100).saturating_sub(1);
        sorted[rank.min(sorted.len() - 1)]
    };
    [at(50), at(95), at(99)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_are_nearest_rank() {
        assert_eq!(percentiles(&[]), [0, 0, 0]);
        assert_eq!(percentiles(&[7]), [7, 7, 7]);
        let values: Vec<u64> = (1..=100).collect();
        assert_eq!(percentiles(&values), [50, 95, 99]);
    }

    #[test]
    fn report_aggregates_seconds_and_drops() {
        let stats = Stats::shared();
        stats.connected(Duration::ZERO, Duration::from_millis(50));
        stats.connected(Duration::from_secs(1), Duration::from_millis(70));
        stats.second(
            0,
            Second {
                bytes_in: 100,
                packets_in: 5,
                chunks_in: 2,
                ..Second::default()
            },
        );
        stats.second(
            0,
            Second {
                bytes_in: 300,
                packets_in: 7,
                chunks_in: 3,
                ..Second::default()
            },
        );
        stats.second(
            1,
            Second {
                bytes_in: 200,
                packets_in: 4,
                ..Second::default()
            },
        );
        stats.keep_alive_rtt(10);
        stats.keep_alive_rtt(30);
        stats.dropped(3, Duration::from_secs(5), "closed".to_owned());
        stats.login_failure("full".to_owned());

        let report = stats.report(5, Duration::from_secs(2));
        assert_eq!(report.connected, 2);
        assert_eq!(report.seconds.len(), 2);
        assert_eq!(report.seconds[0].bytes_in, 400);
        assert_eq!(report.mean_bytes_in, 300.0);
        assert_eq!(report.mean_chunks_in, 2.5);
        assert_eq!(report.rtt_p50, 10);
        assert_eq!(report.rtt_p99, 30);
        assert_eq!(report.drops.len(), 1);
        assert_eq!(report.login_failures["full"], 1);

        let json = report.json();
        assert_eq!(json["connected"], 2);
        assert_eq!(json["mean_bytes_in"], 300.0);
        assert!(report.text().contains("dropped=1"));
    }

    #[test]
    fn window_report_counts_only_samples_inside_the_window() {
        let stats = Stats::shared();
        let second = Duration::from_secs(1);
        // 假玩家 0 每秒一个 `set_time`（20 TPS），假玩家 1 每两秒一个（10 TPS）。
        // Bot 0 gets one `set_time` a second (20 TPS), bot 1 one every two (10 TPS).
        for at in 1..=10_u64 {
            stats.tick_sample(TickSample {
                bot: 0,
                at: Duration::from_secs(at),
                interval: second,
                game_ticks: 20,
            });
            if at % 2 == 0 {
                stats.tick_sample(TickSample {
                    bot: 1,
                    at: Duration::from_secs(at),
                    interval: 2 * second,
                    game_ticks: 20,
                });
            }
        }
        stats.timed_rtt(Duration::from_secs(3), Duration::from_micros(500));
        stats.timed_rtt(Duration::from_secs(30), Duration::from_millis(900));
        stats.command_rtt(Duration::from_secs(5), Duration::from_millis(40));
        stats.command_timeout(Duration::from_secs(6));
        stats.dig_rtt(Duration::from_secs(5), Duration::from_millis(3));
        stats.dig_timeout(Duration::from_secs(20));
        stats.second(
            4,
            Second {
                chunks_in: 30,
                moves: 15,
                chunk_waits: 5,
                block_changes: 12,
                ..Second::default()
            },
        );
        stats.watch(3);
        stats.watched_change(Duration::from_secs(1), 0);
        stats.watched_change(Duration::from_secs(3), 0);
        stats.watched_change(Duration::from_secs(4), 2);
        stats.watched_change(Duration::from_secs(5), 2);
        let window = stats.window_report(Window {
            from: Duration::from_secs(2),
            to: Duration::from_secs(8),
        });
        // 窗口 [2, 8)：假玩家 0 有 6 个样本共 6 秒，假玩家 1 有 3 个样本共 6 秒。
        // Window [2, 8): bot 0 has 6 samples over 6 s, bot 1 has 3 over 6 s.
        assert_eq!(window["tick_intervals"], 9);
        assert_eq!(window["tps_packets"], 15.0);
        assert_eq!(window["tps_game_time"], 15.0);
        assert_eq!(window["bot_tps_min"], 10.0);
        assert_eq!(window["bot_tps_max"], 20.0);
        assert_eq!(window["rtt_samples"], 1);
        assert_eq!(window["rtt_p99_ms"], 0.5);
        assert_eq!(window["command_rtt_p50_ms"], 40.0);
        assert_eq!(window["command_timeouts"], 1);
        assert_eq!(window["dig_rtt_p50_ms"], 3.0);
        assert_eq!(window["dig_samples"], 1);
        assert_eq!(window["dig_timeouts"], 0);
        assert_eq!(window["chunks"], 30);
        assert_eq!(window["chunks_per_sec"], 5.0);
        assert_eq!(window["chunk_wait_pct"], 25.0);
        assert_eq!(window["block_changes"], 12);
        assert_eq!(window["block_changes_per_sec"], 2.0);
        // 第 1 秒那次在窗口外；第 1 格一次也没变，照样占一个 0。
        // The change at 1 s is outside; block 1 never changed and still gets a 0.
        assert_eq!(window["watched_changes"], serde_json::json!([1, 0, 2]));
    }
}
