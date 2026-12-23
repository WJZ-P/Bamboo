//! 主控只投递消息。网络任务维护连接层设置和广播队列。
//! The master only posts events. Connection settings and broadcasts live on the network side.

use super::ManagementConfig;
use crate::server::Shared;
use mc_bamboo_game::{
    Inbound,
    management::{Request, Response, Service, notification},
};
use serde_json::Value;
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    sync::{broadcast, mpsc, oneshot},
    time::{Instant, sleep_until},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

/// 交给网络任务的事。 / What the network task is told.
enum Event {
    /// 发给所有已认证连接。 / Broadcast to authenticated connections.
    Notification(Value),
    /// 心跳间隔改了，秒。 / A new heartbeat interval in seconds.
    Heartbeat(i32),
}

pub(crate) struct Hub {
    pub(super) bound: std::sync::Mutex<Option<super::Bound>>,
    events: OnceLock<mpsc::UnboundedSender<Event>>,
    notices: broadcast::Sender<Arc<str>>,
    login: tokio::sync::Notify,
    pub(crate) ready: CancellationToken,
}

impl Hub {
    pub(crate) fn new(bound: super::Bound) -> Self {
        Self {
            bound: std::sync::Mutex::new(Some(bound)),
            events: OnceLock::new(),
            notices: broadcast::channel(256).0,
            login: tokio::sync::Notify::new(),
            ready: CancellationToken::new(),
        }
    }

    pub(super) fn ready(&self) -> bool {
        self.ready.is_cancelled()
    }

    pub(crate) fn service(&self) -> Service {
        self.ready.cancel();
        let events = self.events.get().cloned();
        Service::new(move |notice| {
            if let Some(sender) = &events {
                let _ = sender.send(Event::Notification(notice));
            }
        })
    }

    pub(crate) fn set_heartbeat(&self, seconds: i32) {
        if let Some(sender) = self.events.get() {
            let _ = sender.send(Event::Heartbeat(seconds));
        }
    }

    pub(crate) fn activity(&self) {
        self.login.notify_one();
    }

    pub(super) fn subscribe(&self) -> broadcast::Receiver<Arc<str>> {
        self.notices.subscribe()
    }

    fn broadcast(&self, event: Value) {
        if self.notices.receiver_count() > 0 {
            let _ = self.notices.send(Arc::from(event.to_string()));
        }
    }

    pub(super) fn start(
        self: &Arc<Self>,
        shared: &Arc<Shared>,
        cfg: &ManagementConfig,
        tasks: &TaskTracker,
        stop: CancellationToken,
    ) {
        let (tx, mut events) = mpsc::unbounded_channel();
        let _ = self.events.set(tx);
        let hub = self.clone();
        let shared = shared.clone();
        let mut seconds = cfg.heartbeat;
        tasks.spawn(async move{
            let mut next=heartbeat(seconds);
            let mut activity=None;
            let mut earliest=Instant::now();
            loop{
                tokio::select!{
                    biased;
                    event=events.recv()=>match event {
                        Some(Event::Heartbeat(next_seconds))=>{ seconds=next_seconds;next=heartbeat(seconds); }
                        Some(Event::Notification(value))=>hub.broadcast(value),
                        None=>return,
                    },
                    ()=stop.cancelled()=>return,
                    ()=hub.login.notified()=>activity=Some(earliest),
                    ()=until(activity)=>{
                        activity=None;
                        earliest=Instant::now()+Duration::from_secs(30);
                        hub.broadcast(notification("server/activity",None));
                    }
                    ()=until(next)=>{
                        next=heartbeat(seconds);
                        if hub.ready() && hub.notices.receiver_count()>0 {
                            let sender=hub.events.get().cloned();
                            let _=shared.inbox.send(Inbound::Management(Box::new(Request{
                                method:"server/status",argument:Value::Null,
                                reply:Box::new(move |response|{
                                    if let (Some(sender),Ok(status))=(sender,response){
                                        let _=sender.send(Event::Notification(notification("server/status",Some(status))));
                                    }
                                }),
                            })));
                        }
                    }
                }
            }
        });
    }
}

async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(t) => sleep_until(t).await,
        None => std::future::pending().await,
    }
}

fn heartbeat(seconds: i32) -> Option<Instant> {
    (seconds > 0).then(|| Instant::now() + Duration::from_secs(seconds as u64))
}

pub(crate) async fn invoke(shared: &Shared, method: &'static str, argument: Value) -> Response {
    let (tx, rx) = oneshot::channel();
    let request = Request {
        method,
        argument,
        reply: Box::new(move |response| {
            let _ = tx.send(response);
        }),
    };
    shared
        .inbox
        .send(Inbound::Management(Box::new(request)))
        .map_err(|_| "Server stopped")?;
    rx.await.map_err(|_| "Server stopped")?
}
