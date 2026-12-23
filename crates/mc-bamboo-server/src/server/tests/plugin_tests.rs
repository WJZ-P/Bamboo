use super::*;
use mc_bamboo_plugin::{Loader, abi};
use std::{path::Path, sync::Mutex};

type Gate = (oneshot::Sender<()>, std::sync::mpsc::Receiver<()>);
static ENABLE_GATE: Mutex<Option<Gate>> = Mutex::new(None);

extern "C" fn enable() -> abi::Status {
    let (entered, release) = ENABLE_GATE.lock().unwrap().take().unwrap();
    let _ = entered.send(());
    let _ = release.recv_timeout(Duration::from_secs(10));
    abi::Status::OK
}

extern "C" fn disable() -> abi::Status {
    abi::Status::OK
}

unsafe extern "C" fn load(_: *const abi::HostTable, _: *const abi::LoadInfo) -> abi::Status {
    abi::Status::OK
}

unsafe extern "C" fn rules(host: *const abi::HostTable, _: *const abi::LoadInfo) -> abi::Status {
    let listen = unsafe { (*host).listen.unwrap() };
    for kind in [abi::PRE_LOGIN, abi::SERVER_LIST_PING] {
        let status = unsafe { listen(kind, abi::NORMAL, 0, Some(event), 0) };
        if status != abi::Status::OK {
            return status;
        }
    }
    abi::Status::OK
}

const LISTING: &str = r#"{"motd":"Open now","online":15,"sample":[{"id":"00000000-0000-0000-0000-000000000001","name":"Example"}]}"#;
unsafe extern "C" fn event(ptr: *mut abi::EventHeader, _: u64) -> abi::Status {
    if unsafe { (*ptr).kind } == abi::PRE_LOGIN {
        let e = unsafe { &mut *ptr.cast::<abi::PreLogin>() };
        if unsafe { e.name.as_str() } == Some("Denied") {
            e.header.flags |= abi::CANCELLED;
            return unsafe { e.reply.unwrap()(abi::Str::borrowed("not on list")) };
        }
    } else {
        let e = unsafe { &*ptr.cast::<abi::ServerListPing>() };
        return unsafe { e.reply.unwrap()(abi::Str::borrowed(LISTING)) };
    }
    abi::Status::OK
}

async fn open(address: SocketAddr, intent: u8, name: &str) -> TcpStream {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let mut h = vec![0];
    write_varint(&mut h, PROTOCOL_VERSION);
    write_string(&mut h, "localhost");
    h.extend_from_slice(&address.port().to_be_bytes());
    h.push(intent);
    let mut opening = frame(&h);
    let mut request = vec![0];
    if intent == 2 {
        write_string(&mut request, name);
        write_uuid(&mut request, Uuid::nil());
    }
    opening.extend(frame(&request));
    stream.write_all(&opening).await.unwrap();
    stream
}

#[tokio::test]
async fn login_waits_for_enable_and_keeps_its_connection_deadline() {
    for with_rules in [false, true] {
        let (entered, wait) = oneshot::channel();
        let (release, gate) = std::sync::mpsc::channel();
        *ENABLE_GATE.lock().unwrap() = Some((entered, gate));
        let mut loader = Loader::default();
        let desc = abi::PluginDescriptor {
            size: size_of::<abi::PluginDescriptor>() as u32,
            abi_major: abi::ABI_MAJOR,
            abi_minor: abi::ABI_MINOR,
            on_load: Some(if with_rules { rules } else { load }),
            on_enable: Some(enable),
            on_disable: Some(disable),
        };
        unsafe {
            loader.register("gate", Path::new("."), &desc).unwrap();
        }
        let (mut server, address) = test_server().await;
        Arc::get_mut(&mut server.shared)
            .unwrap()
            .config
            .pre_play_timeout = Duration::from_millis(400);
        server.plugins = loader.freeze();
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(server.run(async {
            let _ = stopped.await;
        }));
        timeout(DEADLINE, wait).await.unwrap().unwrap();
        let mut listing = open(address, 1, "").await;
        let status = timeout(DEADLINE, read_until(&mut listing, &mut Vec::new(), 0))
            .await
            .unwrap();
        assert!(!status.is_empty());
        assert!(!String::from_utf8_lossy(&status).contains("Open now"));
        let mut first = open(address, 2, "Slow").await;
        assert!(
            timeout(Duration::from_millis(60), first.read_exact(&mut [0]))
                .await
                .is_err(),
            "received data during enable"
        );
        let refused = timeout(
            DEADLINE,
            read_until(
                &mut first,
                &mut Vec::new(),
                login::clientbound::LOGIN_DISCONNECT,
            ),
        )
        .await
        .unwrap();
        assert!(String::from_utf8_lossy(&refused).contains("multiplayer.disconnect.slow_login"));
        let mut second = open(address, 2, "Denied").await;
        assert!(
            timeout(Duration::from_millis(60), second.read_exact(&mut [0]))
                .await
                .is_err()
        );
        release.send(()).unwrap();
        let expected = if with_rules {
            login::clientbound::LOGIN_DISCONNECT
        } else {
            login::clientbound::LOGIN_FINISHED
        };
        let body = timeout(DEADLINE, read_until(&mut second, &mut Vec::new(), expected))
            .await
            .unwrap();
        if with_rules {
            assert!(String::from_utf8_lossy(&body).contains("not on list"));
            let mut ping = open(address, 1, "").await;
            let body = timeout(DEADLINE, read_until(&mut ping, &mut Vec::new(), 0))
                .await
                .unwrap();
            let mut reader = Reader::new(&body);
            let status: Value = serde_json::from_str(reader.string(32767).unwrap()).unwrap();
            assert_eq!(status["description"]["text"], "Open now");
            assert_eq!(status["players"]["online"], 15);
            assert_eq!(status["players"]["sample"][0]["name"], "Example");
        }
        drop((listing, first, second));
        stop.send(()).unwrap();
        task.await.unwrap();
    }
}

#[tokio::test]
async fn startup_preserves_the_cached_status_and_first_login_frame() {
    let (server, address) = test_server().await;
    let status = server.shared.status_frame();
    let mut login = vec![login::clientbound::LOGIN_FINISHED as u8];
    write_uuid(
        &mut login,
        Uuid::from_u128(0xb50ad385829d3141a2167e7d7539ba7f),
    );
    write_string(&mut login, "Notch");
    write_varint(&mut login, 0);
    write_uuid(&mut login, server.shared.session_id);
    let (stop, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(server.run(async {
        let _ = stopped.await;
    }));
    for (intent, expected) in [(1, status.to_vec()), (2, frame(&login))] {
        let mut socket = open(address, intent, "Notch").await;
        let mut bytes = vec![0; expected.len()];
        timeout(DEADLINE, socket.read_exact(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(bytes, expected);
    }
    stop.send(()).unwrap();
    task.await.unwrap();
}

static SLOW_LOGIN: Mutex<Option<Gate>> = Mutex::new(None);
static SLOW_PING: Mutex<Option<Gate>> = Mutex::new(None);
unsafe extern "C" fn late_veto(event: *mut abi::EventHeader, _: u64) -> abi::Status {
    let header = unsafe { &mut *event };
    let gate = if header.kind == abi::PRE_LOGIN {
        &SLOW_LOGIN
    } else {
        &SLOW_PING
    };
    let (entered, wait) = gate.lock().unwrap().take().unwrap();
    let _ = entered.send(());
    let _ = wait.recv_timeout(Duration::from_secs(10));
    header.flags |= abi::CANCELLED;
    abi::Status::OK
}
unsafe extern "C" fn load_late(
    host: *const abi::HostTable,
    _: *const abi::LoadInfo,
) -> abi::Status {
    for kind in [abi::PRE_LOGIN, abi::SERVER_LIST_PING] {
        let s = unsafe { (*host).listen.unwrap()(kind, abi::NORMAL, 0, Some(late_veto), 0) };
        if s != abi::Status::OK {
            return s;
        }
    }
    abi::Status::OK
}

#[tokio::test]
async fn expired_plugin_requests_deliver_the_original_login_and_listing() {
    let (mut server, address) = test_server().await;
    let mut loader = Loader::default();
    let desc = abi::PluginDescriptor {
        size: size_of::<abi::PluginDescriptor>() as u32,
        abi_major: abi::ABI_MAJOR,
        abi_minor: abi::ABI_MINOR,
        on_load: Some(load_late),
        on_enable: Some(disable),
        on_disable: Some(disable),
    };
    unsafe { loader.register("late", Path::new("."), &desc).unwrap() };
    server.plugins = loader.freeze();
    let (stop, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(server.run(async {
        let _ = stopped.await;
    }));
    for (intent, id, gate) in [
        (2, login::clientbound::LOGIN_FINISHED, &SLOW_LOGIN),
        (1, 0, &SLOW_PING),
    ] {
        let (entered, wait) = oneshot::channel();
        let (release, block) = std::sync::mpsc::channel();
        *gate.lock().unwrap() = Some((entered, block));
        let mut socket = open(address, intent, "Late").await;
        timeout(DEADLINE, wait).await.unwrap().unwrap();
        let body = timeout(DEADLINE, read_until(&mut socket, &mut Vec::new(), id))
            .await
            .unwrap();
        assert!(!body.is_empty());
        release.send(()).unwrap();
    }
    stop.send(()).unwrap();
    task.await.unwrap();
}

static HOST: std::sync::atomic::AtomicPtr<abi::HostTable> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

unsafe extern "C" fn judge(event: *mut abi::EventHeader, _: u64) -> abi::Status {
    let verdict = unsafe { (*event).kind } == abi::LOGIN_VERDICT;
    let deny = || unsafe {
        let host = &*HOST.load(std::sync::atomic::Ordering::SeqCst);
        host.deny_login_json.unwrap()(abi::Str::borrowed(r#"{"text":"closed","color":"red"}"#))
    };
    if !verdict {
        let e = unsafe { &*event.cast::<abi::PreLogin>() };
        return match unsafe { e.name.as_str() } {
            Some("Early") => deny(),
            _ => abi::Status::OK,
        };
    }
    let e = unsafe { &mut *event.cast::<abi::LoginVerdict>() };
    let full = e.verdict == abi::VERDICT_FULL;
    assert_eq!(e.header.flags & abi::CANCELLED != 0, full);
    match unsafe { e.name.as_str() } {
        Some("Kitten") => e.header.flags &= !abi::CANCELLED,
        Some("Broken") => {
            e.header.flags &= !abi::CANCELLED;
            return abi::Status::INVALID;
        }
        Some("Other") => {
            let reply = e.reply.unwrap();
            let status = unsafe { reply(abi::Str::borrowed("not json")) };
            assert_eq!(status, abi::Status::INVALID);
            return unsafe { reply(abi::Str::borrowed(r#"{"text":"come back"}"#)) };
        }
        Some("Bad") => return deny(),
        _ => {}
    }
    abi::Status::OK
}

unsafe extern "C" fn load_judge(
    host: *const abi::HostTable,
    _: *const abi::LoadInfo,
) -> abi::Status {
    HOST.store(host.cast_mut(), std::sync::atomic::Ordering::SeqCst);
    for kind in [abi::PRE_LOGIN, abi::LOGIN_VERDICT] {
        let status = unsafe { (*host).listen.unwrap()(kind, abi::NORMAL, 0, Some(judge), 0) };
        assert_eq!(status, abi::Status::OK);
    }
    abi::Status::OK
}

#[tokio::test]
async fn plugins_have_the_last_word_on_the_vanilla_login_verdict() {
    for (slots, names) in [
        (
            0,
            &[
                ("Other", "come back"),
                ("Plain", "multiplayer.disconnect.server_full"),
                ("Broken", "multiplayer.disconnect.server_full"),
                ("Early", r#""color":"red""#),
            ][..],
        ),
        (5, &[("Bad", r#""text":"closed""#)][..]),
    ] {
        let mut loader = Loader::default();
        let desc = abi::PluginDescriptor {
            size: size_of::<abi::PluginDescriptor>() as u32,
            abi_major: abi::ABI_MAJOR,
            abi_minor: abi::ABI_MINOR,
            on_load: Some(load_judge),
            on_enable: Some(disable),
            on_disable: Some(disable),
        };
        unsafe { loader.register("judge", Path::new("."), &desc).unwrap() };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let config = ServerConfig {
            compression_threshold: -1,
            max_players: slots,
            ..ServerConfig::default()
        };
        let mut server = Server::new(listener, config).unwrap();
        server.plugins = loader.freeze();
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(server.run(async {
            let _ = stopped.await;
        }));
        for (name, expected) in names {
            let mut socket = open(address, 2, name).await;
            let id = login::clientbound::LOGIN_DISCONNECT;
            let body = timeout(DEADLINE, read_until(&mut socket, &mut Vec::new(), id))
                .await
                .unwrap();
            let body = String::from_utf8_lossy(&body);
            assert!(body.contains(expected), "{name}: {body}");
        }
        // 放行的人真的进得了世界，世界线程不再拿名单拦他。
        // An admitted player really enters the world; its own check of the lists does not object.
        let mut socket = TcpStream::connect(address).await.unwrap();
        let mut buffer = Vec::new();
        timeout(DEADLINE, join(&mut socket, &mut buffer))
            .await
            .unwrap();
        let id = mc_bamboo_data::packets::play::clientbound::LOGIN;
        timeout(DEADLINE, read_until(&mut socket, &mut buffer, id))
            .await
            .unwrap();
        stop.send(()).unwrap();
        task.await.unwrap();
    }
}
