//! 性能监控：每秒读一次本进程和整机的 CPU、内存，推给界面。
//!
//! 服务端跑在这个进程里，所以“本进程”就是 Bamboo 服务端加上界面的宿主。
//! WebView2 的渲染进程是单独的进程，不算在里面。

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use mc_bamboo_server::{LagReport, TickPhase};
use serde::Serialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use crate::{
    backend::Backend,
    history::{Recorder, Second},
    host::{self, AppHandle, emit},
};

const METRICS_EVENT: &str = "bamboo://metrics";
const LAG_EVENT: &str = "bamboo://lag";
/// 采样间隔，和任务管理器默认的更新速度一样。
const INTERVAL: Duration = Duration::from_secs(1);
/// 界面的曲线显示最近 60 秒，打开界面时用这些补齐。
const RECENT_CAPACITY: usize = 60;

/// 一次采样。CPU 都按整机算，0 到 100；内存是字节。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricsSample {
    timestamp_ms: u64,
    process_cpu: f32,
    system_cpu: f32,
    /// 本进程的工作集，Windows 上是 `WorkingSetSize`，其它系统是常驻内存。
    process_memory: u64,
    system_memory_used: u64,
    system_memory_total: u64,
    /// 逻辑处理器个数。
    cpu_count: usize,
    /// 运行中的主控刻采样。没有开服或世界尚未完成首刻时为空。
    tick: Option<mc_bamboo_server::TickMetrics>,
}

/// 采样线程和命令共用的最近采样。
#[derive(Default)]
pub struct MetricsHub {
    recent: Mutex<VecDeque<MetricsSample>>,
    /// 现在卡不卡、为什么。没开服或者刚开服时是空的。
    /// Whether the server lags and why; empty while stopped or just started.
    lag: Mutex<Option<Arc<LagReport>>>,
    /// 几小时、几天的曲线。 / The charts over hours and days.
    pub history: Recorder,
}

impl MetricsHub {
    fn push(&self, sample: MetricsSample) {
        let mut recent = self.recent.lock().expect("性能采样的锁不应该中毒");
        if recent.len() == RECENT_CAPACITY {
            recent.pop_front();
        }
        recent.push_back(sample);
    }

    /// 换上新的卡顿报告，返回是不是真的变了。服务端只在有变化时才换一份新的。
    /// Take the latest lag report and say whether it changed; the server only makes a new one
    /// when something did.
    fn replace_lag(&self, report: Option<Arc<LagReport>>) -> bool {
        let mut lag = self.lag.lock().expect("卡顿报告的锁不应该中毒");
        let same = match (&*lag, &report) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        *lag = report;
        !same
    }

    pub fn lag(&self) -> Option<Arc<LagReport>> {
        self.lag.lock().expect("卡顿报告的锁不应该中毒").clone()
    }

    /// 最近的采样，从旧到新。
    pub fn recent(&self) -> Vec<MetricsSample> {
        let recent = self.recent.lock().expect("性能采样的锁不应该中毒");
        recent.iter().cloned().collect()
    }
}

/// 读系统信息的状态。CPU 使用率要两次读数相减才算得出来，所以要一直留着。
struct Sampler {
    system: System,
    pid: Pid,
    #[cfg(target_os = "linux")]
    previous: Option<(std::time::Instant, u64)>,
}

impl Sampler {
    fn new() -> Result<Self, sysinfo::Error> {
        let pid = sysinfo::get_current_pid()?;
        let mut sampler = Self {
            system: System::new()?,
            pid,
            #[cfg(target_os = "linux")]
            previous: None,
        };
        // 先读一次打底，第一次真正的采样才有差值可算。
        let _ = sampler.sample();
        Ok(sampler)
    }

    fn refresh(&mut self) {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[self.pid]),
            false,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
    }

    fn sample(&mut self) -> MetricsSample {
        self.refresh();
        let cpu_count = self.system.cpus().len().max(1);
        let process = self.system.process(self.pid);
        // Linux sysinfo skips the first interval if both initial CPU counters were zero.
        // Zero is a valid baseline immediately after exec. Keep it distinct from no sample.
        #[cfg(target_os = "linux")]
        let process_cpu = {
            let current = process.map(|p| (std::time::Instant::now(), p.accumulated_cpu_time()));
            let previous = std::mem::replace(&mut self.previous, current);
            match (previous, current) {
                (Some((start, old)), Some((end, new))) => cpu_share(
                    new.saturating_sub(old),
                    end.duration_since(start),
                    cpu_count,
                ),
                _ => 0.0,
            }
        };
        #[cfg(not(target_os = "linux"))]
        let process_cpu = process.map_or(0.0, |p| p.cpu_usage() / cpu_count as f32);
        MetricsSample {
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_millis() as u64),
            process_cpu,
            system_cpu: self.system.global_cpu_usage(),
            process_memory: process.map_or(0, |process| process.memory()),
            system_memory_used: self.system.used_memory(),
            system_memory_total: self.system.total_memory(),
            cpu_count,
            tick: None,
        }
    }
}

impl MetricsSample {
    /// 记进历史的那几个数。冲刺时的刻率没有上限，不画。
    /// The numbers kept in the history. The tick rate of a sprint has no limit and is left out.
    fn second(&self, players: usize) -> Second {
        let tick = self.tick.as_ref();
        let window = tick.and_then(|tick| tick.window);
        let steady = tick.is_some_and(|tick| tick.phase == TickPhase::Running);
        Second {
            tps: window.filter(|_| steady).map(|window| window.tps),
            mspt: window.map(|window| window.mean_mspt),
            mspt_peak: window.map(|window| window.peak_mspt),
            // 岛没有单独计时的时候，全在主线程上跑，最忙的一刻就是整刻。
            // Without islands timed apart everything runs in the main thread's own tick.
            island_peak: window.and_then(|window| {
                let whole = (!window.islands.hybrid).then_some(window.peak_mspt as f32);
                window.islands.peak_ms.or(whole)
            }),
            players,
            islands: window.map(|window| window.islands.occupied),
            cpu: self.process_cpu,
            system_cpu: self.system_cpu,
            memory: self.process_memory,
            system_memory: self.system_memory_used,
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn cpu_share(cpu_ms: u64, wall: Duration, cpus: usize) -> f32 {
    if wall.is_zero() {
        return 0.0;
    }
    (cpu_ms as f64 / (wall.as_secs_f64() * 1000.0 * cpus as f64) * 100.0).min(100.0) as f32
}

/// 启动采样线程。读不了系统信息时只记一条警告，界面上的面板保持空白。
pub fn spawn_sampler(app: AppHandle, backend: &Arc<Backend>) {
    let backend = Arc::clone(backend);
    let mut sampler = match Sampler::new() {
        Ok(sampler) => sampler,
        Err(error) => {
            tracing::warn!("读不了系统的 CPU 和内存信息，性能面板不会更新：{error}");
            return;
        }
    };
    match host::server_directory(&app) {
        Ok(directory) => backend.metrics.history.keep_in(&directory),
        Err(error) => tracing::warn!("性能历史没有地方存，只留最近 10 分钟：{error}"),
    }
    // 读系统信息是阻塞调用，放在自己的线程里，不占异步运行时。
    let spawned = thread::Builder::new()
        .name("metrics".to_owned())
        .spawn(move || {
            loop {
                thread::sleep(INTERVAL);
                let mut sample = sampler.sample();
                let server = backend.server.observe(|server| {
                    let players = server.player_count();
                    let tick = server.tick_metrics();
                    let tps = tick.and_then(|tick| tick.window).map_or(0.0, |now| now.tps);
                    let nanos = || server.plugin_nanos();
                    backend.plugins.second(Some((tps, nanos)));
                    (tick, server.lag_report(), players)
                });
                if server.is_none() && !backend.server.is_running() {
                    backend.plugins.second(None::<(f64, fn() -> Vec<_>)>);
                }
                let players = server.as_ref().map(|(_, _, players)| *players);
                let (tick, lag, _) = server.unwrap_or_default();
                sample.tick = tick;
                match players {
                    Some(players) => {
                        let second = sample.second(players);
                        backend.metrics.history.push(sample.timestamp_ms, &second);
                    }
                    None => backend.metrics.history.rest(),
                }
                backend.metrics.push(sample.clone());
                // 这里出错也不写日志：每秒一次，界面关着时会刷满日志。
                let _ = emit(&app, METRICS_EVENT, sample);
                if backend.metrics.replace_lag(lag.clone()) {
                    let _ = emit(&app, LAG_EVENT, lag);
                }
            }
        });
    if let Err(error) = spawned {
        tracing::warn!("性能采样线程启动失败：{error}");
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn cpu_time_is_a_fraction_of_all_cores_over_the_actual_interval() {
        assert_eq!(cpu_share(400, Duration::from_millis(400), 4), 25.0);
        assert_eq!(cpu_share(0, Duration::from_secs(1), 4), 0.0);
        assert_eq!(cpu_share(4500, Duration::from_secs(1), 4), 100.0);
    }

    #[test]
    fn a_sample_reads_this_process_and_the_machine() {
        let mut sampler = Sampler::new().expect("测试机器上应该读得到系统信息");
        // 忙一会儿，本进程的 CPU 占用才不会是 0。
        let busy = Instant::now();
        let mut spin = 0_u64;
        while busy.elapsed() < Duration::from_millis(400) {
            spin = std::hint::black_box(spin.wrapping_add(1));
        }
        let sample = sampler.sample();

        assert!(sample.cpu_count >= 1);
        assert!(sample.process_cpu > 0.0, "{sample:?}");
        assert!(sample.process_cpu <= 100.5, "{sample:?}");
        assert!((0.0..=100.5).contains(&sample.system_cpu), "{sample:?}");
        assert!(sample.process_memory > 0, "{sample:?}");
        assert!(
            sample.system_memory_used <= sample.system_memory_total,
            "{sample:?}"
        );
        assert!(
            sample.process_memory < sample.system_memory_total,
            "{sample:?}"
        );
    }

    #[test]
    fn the_hub_keeps_the_last_minute() {
        let hub = MetricsHub::default();
        for timestamp_ms in 0..(RECENT_CAPACITY as u64 + 5) {
            hub.push(MetricsSample {
                timestamp_ms,
                process_cpu: 0.0,
                system_cpu: 0.0,
                process_memory: 0,
                system_memory_used: 0,
                system_memory_total: 0,
                cpu_count: 1,
                tick: None,
            });
        }
        let recent = hub.recent();
        assert_eq!(recent.len(), RECENT_CAPACITY);
        assert_eq!(recent[0].timestamp_ms, 5);
        assert_eq!(recent.last().map(|sample| sample.timestamp_ms), Some(64));
    }

    #[test]
    fn the_lag_report_only_counts_as_new_when_the_server_made_another() {
        let hub = MetricsHub::default();
        assert!(!hub.replace_lag(None));
        let report = Arc::<LagReport>::default();
        assert!(hub.replace_lag(Some(Arc::clone(&report))));
        assert!(!hub.replace_lag(Some(report)));
        assert!(hub.replace_lag(Some(Arc::default())));
        assert!(hub.lag().is_some());
        assert!(hub.replace_lag(None));
    }
}
