//! 插件开发重启的服务端部分：监听套接字跨重启保留，命令行版重新执行自身，桌面版在进程内
//! 重起（库拷到新路径再装，旧映像留在内存里）。只在装了插件时启用；没触发时零开销。
//!
//! The server side of a plugin dev restart: the listening socket survives the restart;
//! the CLI re-executes itself and the desktop restarts in process (libraries are copied
//! to fresh paths, old images stay mapped). Enabled only with plugins loaded; free when
//! unused.
use std::{
    io,
    net::SocketAddr,
    sync::atomic::{AtomicBool, Ordering},
};

use tokio::net::TcpListener;
use tracing::error;

use crate::{ForwardingMode, Server, ServerConfig};

pub use mc_bamboo_game::dev_restart::COMMAND;

/// 重新执行时交给新进程的监听套接字：`<fd>:<pid>`。exec 不换进程号，进程号对得上才认，
/// 子进程继承到的旧变量不会被误用。
/// The listening socket handed to the re-executed process as `<fd>:<pid>`. exec keeps
/// the pid, so only a matching pid is trusted and a child inheriting the variable ignores it.
#[cfg(any(unix, test))]
const LISTENER_ENV: &str = "BAMBOO_DEV_RESTART_LISTENER";

/// 这个进程的监听套接字来自 [`inherited_or_bind`]，即命令行版：开发重启时可以重新执行自身。
/// The listener came from [`inherited_or_bind`], i.e. the CLI: a dev restart may re-exec.
static REEXEC: AtomicBool = AtomicBool::new(false);

/// 命令行入口取监听套接字：开发重启重新执行时接过上一个进程留下的套接字，否则和
/// `TcpListener::bind(address)` 完全相同（同样的地址、错误和日志）。
///
/// The CLI's listener: after a dev restart re-exec, adopt the socket the previous image
/// left; otherwise exactly `TcpListener::bind(address)` (same address, errors and logs).
pub async fn inherited_or_bind(address: &str) -> io::Result<TcpListener> {
    REEXEC.store(true, Ordering::Relaxed);
    #[cfg(unix)]
    if let Some(value) = std::env::var_os(LISTENER_ENV)
        && let Some(listener) = unix::adopt(&value, address)
    {
        tracing::info!("plugin dev restart: reusing the listening socket");
        return TcpListener::from_std(listener);
    }
    TcpListener::bind(address).await
}

pub(crate) fn can_reexec() -> bool {
    REEXEC.load(Ordering::Relaxed)
}

/// 转服目标：监听地址；监听在通配地址上时用同族的回环地址。要求接受转服、没开代理转发。
/// The transfer target: the listening address, or loopback of the same family for a
/// wildcard bind. Requires accepted transfers and no proxy forwarding.
pub(crate) fn transfer_target(config: &ServerConfig, local: SocketAddr) -> Option<(String, u16)> {
    if !config.accepts_transfers || config.forwarding != ForwardingMode::Off {
        return None;
    }
    // 命令行版在不能继承套接字的平台上重启时会放开端口，客户端回来时可能扑空。
    // Where the CLI cannot pass the socket on, the port closes during the restart.
    if can_reexec() && !cfg!(unix) {
        return None;
    }
    let ip = match local.ip() {
        std::net::IpAddr::V4(ip) if ip.is_unspecified() => std::net::Ipv4Addr::LOCALHOST.into(),
        std::net::IpAddr::V6(ip) if ip.is_unspecified() => std::net::Ipv6Addr::LOCALHOST.into(),
        ip => ip,
    };
    Some((ip.to_string(), local.port()))
}

/// 一次开发重启：服务端已经关好，监听套接字还开着。
/// A dev restart in progress: the server has shut down, the listener is still open.
pub struct DevRestart {
    pub(crate) listener: TcpListener,
}

/// [`Server::run`] 和 [`Server::run_until_stopped`] 的结果。
/// How [`Server::run`] and [`Server::run_until_stopped`] ended.
pub enum Stopped {
    /// 正常停止，该存的都落了盘。 / A normal stop with everything on disk.
    Normal,
    /// 停下了，但有东西没存进盘里，或者存档里有读不了的区块（日志里有 ERROR）。
    /// Stopped, but something was not saved or the save holds an unreadable chunk (logged
    /// as ERROR).
    Unsaved,
    /// 世界没启动成，或者因为崩溃、内部线程意外退出而停下。
    /// The world never started, or stopped because of a crash or a dead internal thread.
    Failed,
    /// 控制台要求了插件开发重启。 / The console asked for a plugin dev restart.
    DevRestart(DevRestart),
}

impl DevRestart {
    /// 在本进程里重起：重新发现插件，每个库先拷到新路径再装，改过的代码才会生效。旧的库
    /// 映像留在内存里（泄漏），只限开发用。
    ///
    /// Restart in this process: rediscover plugins, copying every library to a fresh path
    /// so changed code takes effect. Old images stay mapped (a leak); development only.
    pub fn into_server(self, config: ServerConfig) -> Result<Server, crate::StartError> {
        Server::build(self.listener, config, true)
    }

    /// 命令行版：把监听套接字交给重新执行的自己。成功时不返回。
    /// The CLI: hand the listener to a re-executed image of this process. Does not return
    /// on success.
    pub(crate) fn reexec(self) {
        mc_bamboo_game::diagnostics::flush_log();
        #[cfg(unix)]
        {
            let error = unix::reexec(self.listener);
            error!(%error, "plugin dev restart: cannot re-execute the server");
        }
        #[cfg(not(unix))]
        {
            // 没有套接字继承：放开端口，起一个新进程并等它结束。
            // No socket inheritance: release the port, run a new process and wait for it.
            drop(self.listener);
            crate::claim::hand_over();
            let status = std::env::current_exe().and_then(|exe| {
                std::process::Command::new(exe)
                    .args(std::env::args_os().skip(1))
                    .status()
            });
            match status {
                Ok(status) => std::process::exit(status.code().unwrap_or(1)),
                Err(error) => error!(%error, "plugin dev restart: cannot restart the server"),
            }
        }
    }
}

#[cfg(unix)]
mod unix {
    use std::{
        ffi::OsStr,
        net::{SocketAddr, TcpListener, ToSocketAddrs},
        os::{
            fd::{AsRawFd, FromRawFd, RawFd},
            unix::process::CommandExt,
        },
    };

    use super::LISTENER_ENV;

    /// 认出上一个映像留下的监听套接字：进程号对得上、是正在监听的套接字、地址和这次要的
    /// 一致。地址不符时关掉它，回到普通的 bind。
    /// Recognise the listener left by the previous image: matching pid, a listening socket,
    /// and the address asked for now. On an address mismatch close it and bind normally.
    pub(super) fn adopt(value: &OsStr, address: &str) -> Option<TcpListener> {
        let (fd, pid) = value.to_str()?.split_once(':')?;
        let fd: RawFd = fd.parse().ok()?;
        if pid.parse::<u32>().ok()? != std::process::id() || fd < 0 || !listening(fd) {
            return None;
        }
        // 进程号对得上：这个描述符是重启前的自己留下的，归我们所有。
        // The pid matches: the previous image of this process left this descriptor to us.
        let listener = unsafe { TcpListener::from_raw_fd(fd) };
        let local = listener.local_addr().ok()?;
        if !matches(address, local) {
            return None;
        }
        set_cloexec(fd, true);
        listener.set_nonblocking(true).ok()?;
        Some(listener)
    }

    /// 流式套接字、没有对端：只能是监听套接字（macOS 不支持查 `SO_ACCEPTCONN`）。
    /// A stream socket without a peer, i.e. a listener (macOS cannot query `SO_ACCEPTCONN`).
    fn listening(fd: RawFd) -> bool {
        let mut kind: libc::c_int = 0;
        let mut len = size_of::<libc::c_int>() as libc::socklen_t;
        let stream = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_TYPE,
                (&raw mut kind).cast(),
                &mut len,
            )
        } == 0
            && kind == libc::SOCK_STREAM;
        if !stream {
            return false;
        }
        let mut peer: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        let mut len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        let connected = unsafe { libc::getpeername(fd, (&raw mut peer).cast(), &mut len) } == 0;
        !connected
    }

    fn matches(address: &str, local: SocketAddr) -> bool {
        address.to_socket_addrs().is_ok_and(|mut addrs| {
            addrs.any(|addr| {
                addr.ip() == local.ip() && (addr.port() == local.port() || addr.port() == 0)
            })
        })
    }

    fn set_cloexec(fd: RawFd, on: bool) -> bool {
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags < 0 {
                return false;
            }
            let flags = if on {
                flags | libc::FD_CLOEXEC
            } else {
                flags & !libc::FD_CLOEXEC
            };
            libc::fcntl(fd, libc::F_SETFD, flags) == 0
        }
    }

    /// Linux 上可执行文件被重新编译替换后，`/proc/self/exe` 读出的名字带「 (deleted)」后缀；
    /// 去掉它就是新编译出来的那一份。
    /// On Linux a rebuilt executable leaves `/proc/self/exe` with a " (deleted)" suffix;
    /// without it the path names the freshly built file.
    pub(super) fn current_path(exe: std::path::PathBuf) -> std::path::PathBuf {
        match exe
            .to_str()
            .and_then(|path| path.strip_suffix(" (deleted)"))
        {
            Some(path) if !exe.exists() => std::path::PathBuf::from(path),
            _ => exe,
        }
    }

    pub(super) fn reexec(listener: tokio::net::TcpListener) -> std::io::Error {
        let listener = match listener.into_std() {
            Ok(listener) => listener,
            Err(error) => return error,
        };
        let fd = listener.as_raw_fd();
        if !set_cloexec(fd, false) {
            return std::io::Error::last_os_error();
        }
        let exe = match std::env::current_exe() {
            Ok(exe) => current_path(exe),
            Err(error) => return error,
        };
        let mut command = std::process::Command::new(exe);
        if let Some(arg0) = std::env::args_os().next() {
            command.arg0(arg0);
        }
        let error = command
            .args(std::env::args_os().skip(1))
            .env(LISTENER_ENV, format!("{fd}:{}", std::process::id()))
            .exec();
        // exec 失败：恢复标志，套接字随 listener 关掉。
        // exec failed: restore the flag; the socket closes with the listener.
        set_cloexec(fd, true);
        error
    }
}

#[cfg(test)]
mod tests;
