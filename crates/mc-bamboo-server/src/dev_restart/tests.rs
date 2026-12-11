use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use tracing_subscriber::{Layer, layer::SubscriberExt};

use super::*;

struct Count(Arc<AtomicUsize>);

impl<S: tracing::Subscriber> Layer<S> for Count {
    fn on_event(&self, _: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

fn error_text(result: io::Result<TcpListener>) -> (io::ErrorKind, String) {
    let error = result.expect_err("应当失败");
    (error.kind(), error.to_string())
}

/// 没有继承标记时和 `TcpListener::bind` 一模一样：同样的地址、同样的错误、不打日志。
/// Without a marker it is exactly `TcpListener::bind`: same address, errors, no logs.
#[test]
fn without_a_marker_it_is_exactly_bind() {
    assert!(std::env::var_os(LISTENER_ENV).is_none());
    let events = Arc::new(AtomicUsize::new(0));
    let subscriber = tracing_subscriber::registry().with(Count(Arc::clone(&events)));
    let _default = tracing::subscriber::set_default(subscriber);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let listener = inherited_or_bind("127.0.0.1:0").await.unwrap();
        let local = listener.local_addr().unwrap();
        assert!(local.ip().is_loopback() && local.port() != 0);

        let taken = local.to_string();
        assert_eq!(
            error_text(inherited_or_bind(&taken).await),
            error_text(TcpListener::bind(&taken).await)
        );
        for bad in ["not an address", "127.0.0.1", "127.0.0.1:99999", ""] {
            assert_eq!(
                error_text(inherited_or_bind(bad).await),
                error_text(TcpListener::bind(bad).await),
                "{bad}"
            );
        }
    });
    assert_eq!(events.load(Ordering::Relaxed), 0, "no log lines");
    assert!(can_reexec());
}

#[test]
fn transfers_need_accepted_transfers_and_no_proxy() {
    let local: SocketAddr = "0.0.0.0:25565".parse().unwrap();
    let mut config = ServerConfig::default();
    assert_eq!(transfer_target(&config, local), None);
    config.accepts_transfers = true;
    assert_eq!(
        transfer_target(&config, local),
        Some(("127.0.0.1".to_owned(), 25565))
    );
    assert_eq!(
        transfer_target(&config, "[::]:7".parse().unwrap()),
        Some(("::1".to_owned(), 7))
    );
    assert_eq!(
        transfer_target(&config, "192.168.3.4:9".parse().unwrap()),
        Some(("192.168.3.4".to_owned(), 9))
    );
    config.forwarding = ForwardingMode::Modern;
    assert_eq!(transfer_target(&config, local), None);
}

#[cfg(unix)]
mod adopt {
    use std::{
        ffi::OsString,
        net::{TcpListener, UdpSocket},
        os::fd::{AsRawFd, IntoRawFd},
    };

    use super::super::unix::{adopt, current_path};

    fn marker(fd: i32, pid: u32) -> OsString {
        format!("{fd}:{pid}").into()
    }

    #[test]
    fn the_previous_images_listener_is_adopted() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let local = listener.local_addr().unwrap();
        let fd = listener.into_raw_fd();
        let adopted = adopt(&marker(fd, std::process::id()), &local.to_string()).unwrap();
        assert_eq!(adopted.as_raw_fd(), fd);
        assert_eq!(adopted.local_addr().unwrap(), local);
        // 接过来以后重新带上 close-on-exec。 / Close-on-exec is restored after adoption.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        assert_ne!(flags & libc::FD_CLOEXEC, 0);
        // 端口 0 表示任意端口。 / Port 0 accepts any port.
        let fd = adopted.into_raw_fd();
        let again = adopt(&marker(fd, std::process::id()), "127.0.0.1:0").unwrap();
        drop(again);
    }

    #[test]
    fn foreign_or_wrong_descriptors_are_ignored() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let local = listener.local_addr().unwrap().to_string();
        let fd = listener.as_raw_fd();
        // 别的进程号：不碰这个描述符。 / Another pid: the descriptor is left alone.
        assert!(adopt(&marker(fd, std::process::id() + 1), &local).is_none());
        assert!(listener.local_addr().is_ok());
        for value in ["", "x", "3", "-1:1", "a:b", &format!("{fd}:")] {
            assert!(
                adopt(OsString::from(value).as_os_str(), &local).is_none(),
                "{value}"
            );
        }
        // 不是监听套接字。 / Not a listening socket.
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        assert!(adopt(&marker(udp.as_raw_fd(), std::process::id()), &local).is_none());
        assert!(udp.local_addr().is_ok());
        let stream = std::net::TcpStream::connect(&local).unwrap();
        assert!(adopt(&marker(stream.as_raw_fd(), std::process::id()), &local).is_none());
        assert!(stream.peer_addr().is_ok());
        // 地址和这次要的不一样：关掉它，回到普通 bind。
        // A different address: close it and bind normally.
        let fd = listener.into_raw_fd();
        assert!(adopt(&marker(fd, std::process::id()), "127.0.0.2:1").is_none());
    }

    #[test]
    fn a_replaced_executable_is_found_at_its_original_name() {
        let gone = std::path::PathBuf::from("/nonexistent-bamboo-dir/bamboo (deleted)");
        assert_eq!(
            current_path(gone),
            std::path::Path::new("/nonexistent-bamboo-dir/bamboo")
        );
        let here = std::env::current_exe().unwrap();
        assert_eq!(current_path(here.clone()), here);
    }
}
