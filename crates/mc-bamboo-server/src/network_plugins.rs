//! 连接要问插件的两件事：这个人能不能进服，服务器列表显示什么。各用自己的线程，和插件的后台
//! 任务互不占用。
//!
//! The two things connections ask plugins: whether a player may join and what the server list
//! shows. Each has its own threads, apart from the background work of plugins.
use mc_bamboo_auth::Profile;
use mc_bamboo_plugin::{HookTable, LISTING_CHECKS, LOGIN_CHECKS, Lease, LoginCheck, abi};
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use tokio::sync::{Semaphore, oneshot};
use tokio_util::sync::CancellationToken;
use tracing::warn;

/// 登录检查没查成时，被挡在外面的人看到的话。 / Shown to a player whose login check did not finish.
pub(crate) const UNFINISHED: &str = "登录检查没有及时完成，请稍后再试。\nThe login check did not finish in time. Please try again later.";

/// 轮到一次登录检查前最多等多久。加上检查本身，还在登录原有的 30 秒之内。
/// Longest wait for a turn. Together with the check it stays within the 30 seconds of a login.
const LOGIN_QUEUE: Duration = Duration::from_secs(15);
/// 一次登录检查的时限，够查一次远端数据库。 / Limit of one check, enough to ask a remote database.
const LOGIN_CHECK: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 });
/// 只有观察者时最多耽误进服这么久。 / Longest delay when listeners only observe.
const LOGIN_OBSERVED: Duration = Duration::from_secs(2);
const LISTING: Duration = Duration::from_millis(150);
/// 同一件事隔这么久才再记一条日志，免得被刷屏。 / Space between log lines about the same thing.
const QUIET: Duration = Duration::from_secs(5);

pub(crate) struct NetworkPlugins {
    pub(crate) hooks: HookTable,
    pub(crate) ready: CancellationToken,
    logins: Desk,
    listings: Desk,
}

/// 一种问题的名额和日志间隔。 / Turns for one kind of question, and its log spacing.
struct Desk {
    kind: u16,
    name: &'static str,
    turns: Arc<Semaphore>,
    /// 上一条日志，之后压下的条数。 / The last log line and how many were held back since.
    logged: Mutex<(Option<Instant>, u32)>,
}

impl Desk {
    fn new(kind: u16, name: &'static str, turns: usize) -> Self {
        Self {
            kind,
            name,
            turns: Arc::new(Semaphore::new(turns)),
            logged: Mutex::default(),
        }
    }

    /// 该记的时候返回压下的条数。 / The number held back when it is time to log again.
    fn log_now(&self) -> Option<u32> {
        let mut logged = self.logged.lock().unwrap_or_else(PoisonError::into_inner);
        if logged.0.is_some_and(|at| at.elapsed() < QUIET) {
            logged.1 += 1;
            return None;
        }
        logged.0 = Some(Instant::now());
        Some(std::mem::take(&mut logged.1))
    }
}

/// 不等答复了就收回权限，迟到的监听器改不了任何东西。
/// Revokes access once the answer is no longer awaited, so a late listener changes nothing.
struct Ticket(Arc<Lease>);
impl Drop for Ticket {
    fn drop(&mut self) {
        self.0.revoke();
    }
}

impl NetworkPlugins {
    pub(crate) fn new(hooks: HookTable) -> Self {
        Self {
            hooks,
            ready: CancellationToken::new(),
            logins: Desk::new(abi::PRE_LOGIN, "PreLogin", LOGIN_CHECKS),
            listings: Desk::new(abi::SERVER_LIST_PING, "ServerListPing", LISTING_CHECKS),
        }
    }

    pub(crate) fn listens(&self, kind: u16) -> bool {
        self.hooks.listens(kind)
    }

    /// 问插件这个人能不能进服。有能拒绝人的监听器时，没查成一律不放行：不然装着封禁插件也拦
    /// 不住被封的人，他多开些连接就能把检查挤超时。
    ///
    /// Ask plugins whether this player may join. With a listener able to refuse, an unfinished
    /// check never lets anyone in: otherwise a banned player could crowd the check out with
    /// connections.
    pub(crate) async fn check_login(&self, profile: &Profile, address: &str) -> LoginCheck {
        if !self.listens(abi::PRE_LOGIN) {
            return LoginCheck::Allow;
        }
        let guarded = self.hooks.guards_logins();
        let name = profile.name.clone();
        let (high, low) = profile.uuid.as_u64_pair();
        let address = address.to_owned();
        let (queue, limit) = if guarded {
            (LOGIN_QUEUE, LOGIN_CHECK)
        } else {
            (LOGIN_OBSERVED, LOGIN_OBSERVED)
        };
        let checked = self
            .ask(&self.logins, queue, limit, move |hooks, lease| {
                hooks.pre_login(abi::Uuid { high, low }, &name, &address, lease)
            })
            .await;
        match checked {
            Some(LoginCheck::Unfinished { plugin, status }) => {
                if let Some(suppressed) = self.logins.log_now() {
                    warn!(
                        plugin,
                        %status,
                        player = profile.name,
                        suppressed,
                        "refusing a login because this plugin could not check it; if the plugin is disabled, fix or remove it and restart"
                    );
                }
                LoginCheck::Unfinished { plugin, status }
            }
            Some(decided) => decided,
            None if guarded => LoginCheck::Unfinished {
                plugin: String::new(),
                status: abi::Status::REFUSED,
            },
            None => LoginCheck::Allow,
        }
    }

    /// 让插件改服务器列表；没有及时改完时是 `None`，照旧用缓存的那一份。
    /// Let plugins edit the listing; `None` when they did not finish and the cached one is used.
    pub(crate) async fn edit_listing<T: Send + 'static>(
        &self,
        work: impl FnOnce(&HookTable, &Lease) -> T + Send + 'static,
    ) -> Option<T> {
        self.ask(&self.listings, LISTING, LISTING, work).await
    }

    async fn ask<T: Send + 'static>(
        &self,
        desk: &Desk,
        queue: Duration,
        limit: Duration,
        work: impl FnOnce(&HookTable, &Lease) -> T + Send + 'static,
    ) -> Option<T> {
        let begun = Instant::now();
        let Ok(turn) = tokio::time::timeout(queue, desk.turns.clone().acquire_owned()).await else {
            self.report(desk, begun, "no turn came up");
            return None;
        };
        let ticket = Ticket(Arc::default());
        let lease = ticket.0.clone();
        let hooks = self.hooks.clone();
        let (send, recv) = oneshot::channel();
        let job = move || {
            // 名额跟着这条线程走，监听器没回来就一直占着。
            // The turn stays with this thread for as long as a listener has not returned.
            let _turn = turn;
            if !send.is_closed() {
                let _ = send.send(work(&hooks, &lease));
            }
        };
        if let Err(status) = self.hooks.submit_network(desk.kind, job) {
            // 关服时也走到这里，不值得一条警告。 / Also reached on shutdown, not worth a warning.
            tracing::debug!(event = desk.name, %status, "plugin check not started");
            return None;
        }
        match tokio::time::timeout(limit, recv).await {
            Ok(answer) => answer.ok(),
            Err(_) => {
                self.report(desk, begun, "the deadline passed");
                None
            }
        }
    }

    /// 写明是谁还没回来。 / Say which plugin has not returned.
    fn report(&self, desk: &Desk, begun: Instant, why: &str) {
        let Some(suppressed) = desk.log_now() else {
            return;
        };
        let busy = self.hooks.running().filter(|entry| entry.1 == desk.name);
        warn!(
            event = desk.name,
            waited = ?begun.elapsed(),
            busy = %mc_bamboo_plugin::describe(busy),
            suppressed,
            "plugins did not answer in time: {why}"
        );
    }
}
