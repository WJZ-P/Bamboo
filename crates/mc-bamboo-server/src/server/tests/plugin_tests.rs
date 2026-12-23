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

/// 读到这几种包里的随便一种 / Reads up to any one of these packets.
async fn read_one_of(stream: &mut TcpStream, buffer: &mut Vec<u8>, ids: &[i32]) -> (i32, Vec<u8>) {
    loop {
        while let Some(bounds) = find_frame(buffer, MAX_FRAME_LEN).unwrap() {
            let end = bounds.header_len + bounds.payload_len;
            let payload = buffer[bounds.header_len..end].to_vec();
            buffer.drain(..end);
            let mut reader = Reader::new(&payload);
            let id = reader.varint().unwrap();
            if ids.contains(&id) {
                return (id, reader.rest().to_vec());
            }
        }
        let read = stream.read_buf(buffer).await.unwrap();
        assert_ne!(read, 0, "server closed the connection before the frame");
    }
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

/// 装上一个插件开服，跑完 `work` 再关。 / Run `work` against a server with one plugin installed.
async fn with_plugin<F: Future<Output = ()>>(
    id: &str,
    load: abi::LoadFn,
    enable: abi::LifecycleFn,
    work: impl FnOnce(SocketAddr) -> F,
) {
    let (mut server, address) = test_server().await;
    let mut loader = Loader::default();
    let desc = abi::PluginDescriptor {
        size: size_of::<abi::PluginDescriptor>() as u32,
        abi_major: abi::ABI_MAJOR,
        abi_minor: abi::ABI_MINOR,
        on_load: Some(load),
        on_enable: Some(enable),
        on_disable: Some(disable),
    };
    unsafe { loader.register(id, Path::new("."), &desc).unwrap() };
    server.plugins = loader.freeze();
    let (stop, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(server.run(async {
        let _ = stopped.await;
    }));
    work(address).await;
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
        (
            5,
            &[
                ("Bad", r#""text":"closed""#),
                // 没查成的不放行，原版放行了也一样。 / Nobody gets in unchecked, whatever vanilla says.
                ("Broken", "did not finish in time"),
            ][..],
        ),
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
        timeout(DEADLINE, super::join(&mut socket, &mut buffer))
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

/// 登录的结局：进服了是 `None`，被拒时是原因。 / `None` once in, or the reason for a refusal.
async fn join(address: SocketAddr, name: &str) -> Option<String> {
    let mut socket = open(address, 2, name).await;
    let mut pending = Vec::new();
    let body = timeout(
        DEADLINE,
        read_one_of(
            &mut socket,
            &mut pending,
            &[
                login::clientbound::LOGIN_FINISHED,
                login::clientbound::LOGIN_DISCONNECT,
            ],
        ),
    )
    .await
    .unwrap();
    (body.0 == login::clientbound::LOGIN_DISCONNECT)
        .then(|| String::from_utf8_lossy(&body.1).into_owned())
}

#[tokio::test]
async fn an_unanswered_login_check_refuses_and_an_unanswered_listing_does_not() {
    with_plugin("late", load_late, disable, |address| async move {
        for (intent, id, gate) in [
            (2, login::clientbound::LOGIN_DISCONNECT, &SLOW_LOGIN),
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
            if intent == 2 {
                assert!(String::from_utf8_lossy(&body).contains("did not finish in time"));
            }
            release.send(()).unwrap();
        }
    })
    .await;
}

static RUN: std::sync::OnceLock<abi::RunAsyncFn> = std::sync::OnceLock::new();
static HOGS: Mutex<Option<std::sync::mpsc::Receiver<()>>> = Mutex::new(None);
extern "C" fn hog(_: u64, _: u64) -> abi::Status {
    // 第一件拿着通道等，别的等这把锁，一直等到测试放手。
    // The first waits on the channel and the rest on this lock, until the test lets go.
    if let Some(wait) = HOGS.lock().unwrap().as_ref() {
        let _ = wait.recv();
    }
    abi::Status::OK
}
extern "C" fn start_hogs() -> abi::Status {
    for user in 0..64 {
        let task = abi::Task {
            call: Some(hog),
            retired: None,
            user,
        };
        let status = unsafe { RUN.get().unwrap()(task) };
        if status != abi::Status::OK {
            return status;
        }
    }
    abi::Status::OK
}
unsafe extern "C" fn load_noisy(
    host: *const abi::HostTable,
    info: *const abi::LoadInfo,
) -> abi::Status {
    let _ = RUN.set(unsafe { (*host).run_async.unwrap() });
    unsafe { rules(host, info) }
}

#[tokio::test]
async fn background_work_never_holds_up_a_login_check() {
    let (release, wait) = std::sync::mpsc::channel();
    *HOGS.lock().unwrap() = Some(wait);
    with_plugin("noisy", load_noisy, start_hogs, |address| async move {
        for _ in 0..3 {
            let begun = std::time::Instant::now();
            assert!(
                join(address, "Denied")
                    .await
                    .unwrap()
                    .contains("not on list")
            );
            assert!(
                begun.elapsed() < Duration::from_secs(1),
                "{:?}",
                begun.elapsed()
            );
        }
        assert_eq!(join(address, "Allowed").await, None);
        drop(release);
    })
    .await;
}

unsafe extern "C" fn broken(_: *mut abi::EventHeader, _: u64) -> abi::Status {
    abi::Status::NOT_FOUND
}
unsafe extern "C" fn crashed(_: *mut abi::EventHeader, _: u64) -> abi::Status {
    abi::Status::PANICKED
}
unsafe extern "C" fn load_with<const PRIORITY: u8, const PANICS: bool>(
    host: *const abi::HostTable,
    _: *const abi::LoadInfo,
) -> abi::Status {
    let call = if PANICS { crashed } else { broken };
    unsafe { (*host).listen.unwrap()(abi::PRE_LOGIN, PRIORITY, 0, Some(call), 0) }
}

#[tokio::test]
async fn a_failing_check_refuses_unless_it_only_observes() {
    for (id, load, refused) in [
        (
            "broken",
            load_with::<{ abi::NORMAL }, false> as abi::LoadFn,
            true,
        ),
        // 第二次登录时插件已经停用，照样不放行。
        // By the second login the plugin is disabled, and still nobody gets in.
        ("crashed", load_with::<{ abi::NORMAL }, true>, true),
        ("observer", load_with::<{ abi::MONITOR }, false>, false),
        ("fallen", load_with::<{ abi::MONITOR }, true>, false),
    ] {
        with_plugin(id, load, disable, |address| async move {
            for name in ["First", "Second"] {
                let answer = join(address, name).await;
                assert_eq!(answer.is_some(), refused, "{id}: {answer:?}");
                if let Some(text) = answer {
                    assert!(text.contains("did not finish in time"), "{text}");
                }
            }
        })
        .await;
    }
}

static STUCK: Mutex<Option<std::sync::mpsc::Receiver<()>>> = Mutex::new(None);
/// 观察者看到的：名字、有没有被拒、原因。 / What observers saw: name, refusal and reason.
static OBSERVED: Mutex<Vec<(String, bool, String)>> = Mutex::new(Vec::new());
unsafe extern "C" fn stuck(_: *mut abi::EventHeader, _: u64) -> abi::Status {
    // 第一次拿着通道等，后面的等这把锁。 / The first waits on the channel, the rest on this lock.
    if let Some(wait) = STUCK.lock().unwrap().as_ref() {
        let _ = wait.recv();
    }
    abi::Status::OK
}
unsafe extern "C" fn observe(ptr: *mut abi::EventHeader, _: u64) -> abi::Status {
    let e = unsafe { &mut *ptr.cast::<abi::PreLogin>() };
    assert!(e.reply.is_none(), "observers cannot reply");
    let seen = |text: abi::Str| unsafe { text.as_str() }.unwrap().to_owned();
    let refused = e.header.flags & abi::CANCELLED != 0;
    OBSERVED
        .lock()
        .unwrap()
        .push((seen(e.name), refused, seen(e.reason)));
    // 观察者改不了结论。 / An observer cannot change the decision.
    e.header.flags ^= abi::CANCELLED;
    abi::Status::OK
}
unsafe extern "C" fn load_observers<const GUARDED: bool, const OBSERVER: bool>(
    host: *const abi::HostTable,
    info: *const abi::LoadInfo,
) -> abi::Status {
    if GUARDED {
        let status = unsafe { rules(host, info) };
        if status != abi::Status::OK {
            return status;
        }
    }
    let call = if OBSERVER { observe } else { stuck };
    unsafe { (*host).listen.unwrap()(abi::PRE_LOGIN, abi::MONITOR, 0, Some(call), 0) }
}

/// 观察者卡住多少次都不碍登录，也盖不住封禁的原因。
/// However often observers get stuck, logins go on and refusals keep their reason.
#[tokio::test]
async fn a_stuck_observer_holds_up_no_login() {
    for (guarded, load) in [
        (true, load_observers::<true, false> as abi::LoadFn),
        (false, load_observers::<false, false>),
    ] {
        let (release, wait) = std::sync::mpsc::channel();
        *STUCK.lock().unwrap() = Some(wait);
        with_plugin("watcher", load, disable, |address| async move {
            let begun = std::time::Instant::now();
            // 比登录检查的线程多。 / More than there are login threads.
            for round in 0..mc_bamboo_plugin::LOGIN_CHECKS + 8 {
                let name = if round % 2 == 0 { "Denied" } else { "Allowed" };
                let answer = join(address, name).await;
                assert_eq!(answer.is_some(), guarded && round % 2 == 0, "{answer:?}");
                if let Some(text) = answer {
                    assert!(text.contains("not on list"), "{text}");
                }
            }
            assert!(
                begun.elapsed() < Duration::from_secs(5),
                "{:?}",
                begun.elapsed()
            );
            drop(release);
        })
        .await;
    }
}

unsafe extern "C" fn load_failing_and_observed(
    host: *const abi::HostTable,
    info: *const abi::LoadInfo,
) -> abi::Status {
    let status = unsafe { load_with::<{ abi::NORMAL }, false>(host, info) };
    if status != abi::Status::OK {
        return status;
    }
    unsafe { load_observers::<false, true>(host, info) }
}

#[tokio::test]
async fn observers_see_how_a_login_was_decided() {
    for (load, expected) in [
        (
            load_observers::<true, true> as abi::LoadFn,
            [
                ("Allowed", false, "Login denied"),
                ("Denied", true, "not on list"),
            ],
        ),
        // 没查成也是没让进。 / A check that failed also kept the player out.
        (
            load_failing_and_observed,
            [
                ("Allowed", true, "Login denied"),
                ("Denied", true, "Login denied"),
            ],
        ),
    ] {
        OBSERVED.lock().unwrap().clear();
        with_plugin("audit", load, disable, |address| async move {
            for (name, refused, _) in expected {
                assert_eq!(join(address, name).await.is_some(), refused);
            }
            let begun = std::time::Instant::now();
            while OBSERVED.lock().unwrap().len() < 2 && begun.elapsed() < DEADLINE {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let mut seen = OBSERVED.lock().unwrap().clone();
            seen.sort();
            let expected =
                expected.map(|(name, refused, why)| (name.to_owned(), refused, why.to_owned()));
            assert_eq!(seen, expected);
        })
        .await;
    }
}
