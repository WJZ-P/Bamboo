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
    let (entered, wait) = oneshot::channel();
    let (release, gate) = std::sync::mpsc::channel();
    *ENABLE_GATE.lock().unwrap() = Some((entered, gate));
    let mut loader = Loader::default();
    let desc = abi::PluginDescriptor {
        size: size_of::<abi::PluginDescriptor>() as u32,
        abi_major: abi::ABI_MAJOR,
        abi_minor: abi::ABI_MINOR,
        on_load: Some(load),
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
    let mut second = open(address, 2, "Ready").await;
    assert!(
        timeout(Duration::from_millis(60), second.read_exact(&mut [0]))
            .await
            .is_err()
    );
    release.send(()).unwrap();
    timeout(
        DEADLINE,
        read_until(
            &mut second,
            &mut Vec::new(),
            login::clientbound::LOGIN_FINISHED,
        ),
    )
    .await
    .unwrap();
    drop((listing, first, second));
    stop.send(()).unwrap();
    task.await.unwrap();
}
