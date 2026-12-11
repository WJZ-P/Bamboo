//! 插件开发重启在世界线程这一侧：控制台命令、关服时的状态标记和在线玩家的去向。
//!
//! 只在装了插件、服务端给了连线时生效；普通关服一个字节都不变。
//!
//! The world-thread side of a plugin dev restart: the console command, the state marker
//! at shutdown, and where online players go. Active only with plugins loaded and a link
//! from the server; a normal shutdown is unchanged.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// 控制台触发开发重启的命令（玩家、命令方块、RCON 都不能用）。
/// The console-only command that starts a dev restart (not players, command blocks or RCON).
pub const COMMAND: &str = "plugins dev-restart";

/// 不能转服时踢出玩家附的话。 / The kick text when a transfer is not possible.
pub(crate) const KICK_HINT: &str = "The server is restarting to reload its plugins. Reconnect in a moment. \
     (With accepts-transfers=true in server.properties you would reconnect automatically.)";

/// 服务端交给世界线程的连线：世界线程开始开发重启时置位并通知服务端（让它马上停止接受
/// 新连接，转服回来的客户端留在监听队列里等新的服务端），服务端关服后据此重启。
///
/// The link the server hands to the world thread: when a dev restart begins it is set
/// and the server is notified (so it stops accepting at once and reconnecting clients
/// wait in the backlog for the new server); after shutdown the server restarts.
#[derive(Clone)]
pub struct DevRestartLink {
    requested: Arc<AtomicBool>,
    notify: Arc<dyn Fn() + Send + Sync>,
    transfer: Option<(String, u16)>,
}

impl std::fmt::Debug for DevRestartLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DevRestartLink")
            .field("requested", &self.requested())
            .field("transfer", &self.transfer)
            .finish_non_exhaustive()
    }
}

impl DevRestartLink {
    /// `transfer` 是转服目标，`None` 时在线玩家被踢出并附提示；`notify` 在世界线程开始
    /// 开发重启时调用一次。
    /// `transfer` is where players are sent (`None` kicks them with a hint); `notify` runs
    /// once when the world thread starts a dev restart.
    pub fn new(transfer: Option<(String, u16)>, notify: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            requested: Arc::default(),
            notify: Arc::new(notify),
            transfer,
        }
    }

    /// 这次关服是不是开发重启。 / Whether this shutdown is a dev restart.
    pub fn requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }

    pub(crate) fn request(&self) {
        if !self.requested.swap(true, Ordering::AcqRel) {
            (self.notify)();
        }
    }

    pub(crate) fn transfer(&self) -> Option<(&str, u16)> {
        self.transfer
            .as_ref()
            .map(|(host, port)| (host.as_str(), *port))
    }
}

impl PartialEq for DevRestartLink {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.requested, &other.requested) && self.transfer == other.transfer
    }
}

impl Eq for DevRestartLink {}

/// 控制台的这一行是不是开发重启命令（可带一个前导 `/`）。
/// Whether a console line is the dev restart command (one leading `/` allowed).
pub(crate) fn is_command(line: &str) -> bool {
    line.strip_prefix('/').unwrap_or(line).trim() == COMMAND
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_console_line_matches() {
        assert!(is_command("plugins dev-restart"));
        assert!(is_command("/plugins dev-restart "));
        assert!(!is_command("plugins"));
        assert!(!is_command("plugins dev-restart now"));
        assert!(!is_command("//plugins dev-restart"));
    }

    #[test]
    fn links_compare_by_identity() {
        let notified = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&notified);
        let link = DevRestartLink::new(Some(("127.0.0.1".into(), 25565)), move || {
            counter.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(link, link.clone());
        assert_ne!(
            link,
            DevRestartLink::new(Some(("127.0.0.1".into(), 25565)), || {})
        );
        assert!(!link.requested());
        link.clone().request();
        link.request();
        assert!(link.requested());
        assert_eq!(notified.load(Ordering::Relaxed), 1, "notified once");
    }
}
