//! 界面背后的全部东西。一个进程一份，桌面窗口和网页面板都一样。
//! Everything behind the UI, once per process, the same for the desktop window and the panel.

use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};

use mc_bamboo_server::{
    timeline::{Event, Timeline},
    world_map::WorldMap,
};
use tokio::sync::broadcast::error::RecvError;

use crate::{
    api::world::WorldHub,
    controller::ServerController,
    host::{self, AppHandle, emit},
    jobs::Jobs,
    live::Watchers,
    log_bridge::LogHub,
    metrics::MetricsHub,
    plugins::Desk,
    text::{Answer, text},
};

const TIMELINE_EVENT: &str = "bamboo://event";

#[derive(Default)]
pub struct Backend {
    pub server: ServerController,
    pub logs: Arc<LogHub>,
    pub metrics: MetricsHub,
    pub jobs: Arc<Jobs>,
    pub watchers: Watchers,
    pub world: WorldHub,
    pub map: WorldMap,
    pub plugins: Desk,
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

    /// 记一件从界面做的事。大事记打不开时只是不记，事情已经做完了。
    /// Record something done from the UI. It is already done, so a timeline that cannot be opened
    /// only means it is not recorded.
    pub fn note(&self, host: &AppHandle, event: &Event) {
        match self.timeline(host) {
            Ok(timeline) => drop(timeline.record(event)),
            Err(error) => tracing::warn!("读不了大事记，这件事没有记：{error}"),
        }
    }

    /// 同 [`Self::note`]，带到世界线程上去记：封人要记在他离开之前。
    /// Like [`Self::note`] to take along to the world thread, where a ban is recorded before the
    /// player leaves.
    pub fn notes(&self, host: &AppHandle) -> impl Fn(&Event) + Clone + Send + 'static {
        let timeline = self.timeline(host).cloned();
        move |event| match &timeline {
            Ok(timeline) => drop(timeline.record(event)),
            Err(error) => tracing::warn!("读不了大事记，这件事没有记：{error}"),
        }
    }
}

/// 接着做完一件要世界线程回答的事，最多等 `wait`。等不到就先告诉用户，事情照样在后台做完：做成
/// 了再记进大事记，不会因为界面不等了就漏掉。
///
/// Do something the world thread has to answer and wait `wait` for it at most. When that is not
/// enough the user is told, and the work still finishes in the background, so that what was done
/// is recorded even though the UI no longer waits.
pub async fn within<T: Send + 'static>(
    wait: Duration,
    work: impl Future<Output = Answer<T>> + Send + 'static,
) -> Answer<T> {
    match tokio::time::timeout(wait, host::spawn(work)).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(error)) => Err(text!(
            "这件事中途出错了：{error}",
            "This failed halfway: {error}"
        )),
        Err(_) => Err(text!(
            "服务器太忙，还没有回应。过一会儿再看看改好了没有。",
            "The server is too busy to answer. Look again in a moment to see whether it went \
             through."
        )),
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
