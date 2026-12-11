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
