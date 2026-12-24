//! 插件改服务器列表，从真实的连接看客户端收到什么。
//! Plugins editing the server list, seen by a client on a real connection.
use super::*;
use mc_bamboo_plugin::{Loader, abi};
use std::path::Path;

/// 已经发布的 SDK 只认识这三项，整份读出来再写回去。
/// Released SDKs know these three fields and write back all they read.
#[derive(serde::Serialize, serde::Deserialize)]
struct Released {
    motd: String,
    online: i32,
    sample: Vec<Value>,
}

fn reply(event: &abi::ServerListPing, text: &str) -> abi::Status {
    unsafe { event.reply.unwrap()(abi::Str::borrowed(text)) }
}

unsafe extern "C" fn branded(event: *mut abi::EventHeader, _: u64) -> abi::Status {
    let event = unsafe { &*event.cast::<abi::ServerListPing>() };
    let shown: Value = serde_json::from_str(unsafe { event.listing.as_str() }.unwrap()).unwrap();
    assert_eq!(shown["motd"], "A Bamboo Server");
    assert_eq!(shown["address"], "127.0.0.1");
    // 有一项不合格就整份不收，接着写的照样算。 / A refused reply does not spoil the next one.
    let long = "x".repeat(32767);
    for bad in [
        json!({ "max": 7, "favicon": "icon.png" }),
        json!({ "max": 7, "motd": long }),
    ] {
        assert_eq!(reply(event, &bad.to_string()), abi::Status::INVALID);
    }
    let title = json!({ "text": shown["host"], "color": "gold" });
    let status = reply(event, &json!({ "description": title }).to_string());
    if shown["client_protocol"] == PROTOCOL_VERSION {
        return status;
    }
    // 两次各写几项，合在一起生效。 / Fields written in two replies add up.
    reply(event, r#"{"version":"26.3 only","max":0}"#)
}

unsafe extern "C" fn released(event: *mut abi::EventHeader, _: u64) -> abi::Status {
    let event = unsafe { &*event.cast::<abi::ServerListPing>() };
    let mut list: Released =
        serde_json::from_str(unsafe { event.listing.as_str() }.unwrap()).unwrap();
    list.online += 41;
    reply(event, &serde_json::to_string(&list).unwrap())
}

macro_rules! listens {
    ($name:ident, $call:ident) => {
        unsafe extern "C" fn $name(
            host: *const abi::HostTable,
            _: *const abi::LoadInfo,
        ) -> abi::Status {
            let listen = unsafe { (*host).listen.unwrap() };
            unsafe { listen(abi::SERVER_LIST_PING, abi::NORMAL, 0, Some($call), 0) }
        }
    };
}
listens!(load_branded, branded);
listens!(load_released, released);

extern "C" fn done() -> abi::Status {
    abi::Status::OK
}

/// 协议号是 `protocol` 的客户端用 `host` 查一次。 / One ping by a client of `protocol` to `host`.
async fn ping(address: SocketAddr, protocol: i32, host: &str) -> Value {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let mut handshake = vec![0];
    write_varint(&mut handshake, protocol);
    write_string(&mut handshake, host);
    handshake.extend_from_slice(&address.port().to_be_bytes());
    handshake.push(1);
    let mut opening = frame(&handshake);
    opening.extend(frame(&[0]));
    stream.write_all(&opening).await.unwrap();
    let body = timeout(DEADLINE, read_until(&mut stream, &mut Vec::new(), 0))
        .await
        .unwrap();
    serde_json::from_str(Reader::new(&body).string(32767).unwrap()).unwrap()
}

#[tokio::test]
async fn several_plugins_edit_one_listing_without_undoing_each_other() {
    let (mut server, address) = test_server().await;
    let mut loader = Loader::default();
    for (id, load) in [
        ("branded", load_branded as abi::LoadFn),
        ("released", load_released),
    ] {
        let desc = abi::PluginDescriptor {
            size: size_of::<abi::PluginDescriptor>() as u32,
            abi_major: abi::ABI_MAJOR,
            abi_minor: abi::ABI_MINOR,
            on_load: Some(load),
            on_enable: Some(done),
            on_disable: Some(done),
        };
        unsafe { loader.register(id, Path::new("."), &desc).unwrap() };
    }
    server.plugins = loader.freeze();
    let (stop, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(server.run(async {
        let _ = stopped.await;
    }));
    // 插件启用之前的请求直接用缓存。 / Requests before the plugins are enabled use the cache.
    let current = timeout(DEADLINE, async {
        loop {
            let status = ping(address, PROTOCOL_VERSION, "play.example.net.").await;
            if status["players"]["online"] == 41 {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let title = |host| json!({ "text": host, "color": "gold" });
    let version = |name: &str| json!({ "name": name, "protocol": PROTOCOL_VERSION });
    assert_eq!(current["description"], title("play.example.net"));
    assert_eq!(current["players"], json!({ "max": 20, "online": 41 }));
    assert_eq!(
        current["version"],
        version(&format!("Bamboo {GAME_VERSION}"))
    );
    assert_eq!(current["enforcesSecureChat"], false);

    let older = ping(address, 770, "mods.example.net\0FML3\0").await;
    assert_eq!(older["description"], title("mods.example.net"));
    assert_eq!(older["players"], json!({ "max": 0, "online": 41 }));
    assert_eq!(older["version"], version("26.3 only"));
    stop.send(()).unwrap();
    task.await.unwrap();
}
