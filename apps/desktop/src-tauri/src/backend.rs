//! 界面背后的全部东西。一个进程一份，桌面窗口和网页面板都一样。
//! Everything behind the UI, once per process, the same for the desktop window and the panel.

use std::sync::{Arc, OnceLock};

use mc_bamboo_server::timeline::Timeline;
use tokio::sync::broadcast::error::RecvError;

use crate::{
    controller::ServerController,
    host::{self, AppHandle, emit},
    jobs::Jobs,
    live::Watchers,
    log_bridge::LogHub,
    metrics::MetricsHub,
    text::Answer,
};

const TIMELINE_EVENT: &str = "bamboo://event";

#[derive(Default)]
pub struct Backend {
    pub server: ServerController,
    pub logs: Arc<LogHub>,
    pub metrics: MetricsHub,
    pub jobs: Arc<Jobs>,
    pub watchers: Watchers,
    timeline: OnceLock<Timeline>,
}

impl Backend {
    pub fn new(logs: Arc<LogHub>) -> Self {
        Self {
            logs,
            ..Self::default()
        }
    }

    /// 这个服务器目录的大事记，第一次用到时打开。
    /// The timeline of this server directory, opened on first use.
    pub fn timeline(&self, host: &AppHandle) -> Answer<&Timeline> {
        if let Some(timeline) = self.timeline.get() {
            return Ok(timeline);
        }
        let directory = host::server_directory(host)?;
        Ok(self.timeline.get_or_init(|| Timeline::open(&directory)))
    }
}

/// 起常驻的后台工作：转发日志、采样性能、推送大事记。
/// Start what runs for as long as the app: log forwarding, sampling and timeline events.
pub fn spawn_background(host: &AppHandle, backend: &Arc<Backend>) {
    crate::log_bridge::spawn_forwarder(host.clone(), &backend.logs);
    crate::metrics::spawn_sampler(host.clone(), backend);
    match backend.timeline(host) {
        Ok(timeline) => {
            backend.server.recall(host);
            let mut changes = timeline.subscribe();
            let host = host.clone();
            host::spawn(async move {
                loop {
                    match changes.recv().await {
                        Ok(entry) => drop(emit(&host, TIMELINE_EVENT, entry)),
                        Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => return,
                    }
                }
            });
        }
        Err(error) => tracing::warn!("读不了大事记，这次运行不推送：{error}"),
    }
}
