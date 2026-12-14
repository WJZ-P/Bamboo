//! 管理服务器（JSON-RPC over WebSocket）端到端：认证、握手、方法调用和通知。
//! The management server (JSON-RPC over WebSocket) end to end: authentication, handshake,
//! method calls and notifications.

mod common;

use common::TestServer;
use mc_bamboo_server::{ManagementConfig, ServerConfig};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{Duration, sleep, timeout},
};

const SECRET: &str = "abcdefghijABCDEFGHIJ0123456789abcdefghij";

/// 名单文件放进每个测试自己的临时目录，测试结束删掉。
///
/// List files go to a per-test temporary directory, removed at the end.
struct Lists(std::path::PathBuf);

impl Lists {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("bamboo-management-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Lists {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn start(port: u16, lists: &Lists) -> TestServer {
    TestServer::start(ServerConfig {
        view_distance: 2,
        list_directory: lists.0.clone(),
        max_players: 20,
        management: Some(Box::new(ManagementConfig {
            host: "127.0.0.1".into(),
            port: i32::from(port),
            secret: SECRET.into(),
            tls_enabled: false,
            allowed_origins: "http://panel".into(),
            ..Default::default()
        })),
        ..Default::default()
    })
    .await
}

async fn connect(port: u16) -> TcpStream {
    timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(socket) = TcpStream::connect(("127.0.0.1", port)).await {
                return socket;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

/// 读到连接关闭为止的全部字节。 / Every byte until the connection closes.
async fn read_to_close(socket: &mut TcpStream) -> String {
    let mut out = Vec::new();
    timeout(Duration::from_secs(10), socket.read_to_end(&mut out))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8_lossy(&out).into_owned()
}

/// 读完 HTTP 回应头。 / Read the HTTP response head.
async fn read_head(socket: &mut TcpStream) -> String {
    let mut head = Vec::new();
    timeout(Duration::from_secs(10), async {
        while !head.ends_with(b"\r\n\r\n") {
            head.push(socket.read_u8().await.unwrap());
        }
    })
    .await
    .unwrap();
    String::from_utf8(head).unwrap()
}

async fn open(port: u16) -> TcpStream {
    let mut socket = connect(port).await;
    socket
        .write_all(
            format!(
                "GET / HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {SECRET}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let head = read_head(&mut socket).await;
    assert!(head.starts_with("HTTP/1.1 101 "), "{head}");
    assert!(head.contains("sec-websocket-accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"));
    socket
}

async fn send(socket: &mut TcpStream, text: &str) {
    let mask = [7, 1, 9, 3];
    let payload = text.as_bytes();
    let mut frame = vec![0x81];
    if payload.len() < 126 {
        frame.push(0x80 | payload.len() as u8);
    } else {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    socket.write_all(&frame).await.unwrap();
}

async fn receive(socket: &mut TcpStream) -> Value {
    timeout(Duration::from_secs(10), async {
        let first = socket.read_u8().await.unwrap();
        assert_eq!(first, 0x81, "文本帧");
        let length = match socket.read_u8().await.unwrap() {
            126 => usize::from(socket.read_u16().await.unwrap()),
            127 => socket.read_u64().await.unwrap() as usize,
            short => usize::from(short),
        };
        let mut payload = vec![0; length];
        socket.read_exact(&mut payload).await.unwrap();
        serde_json::from_slice(&payload).unwrap()
    })
    .await
    .unwrap()
}

/// 跳过通知，取回应。 / Skip notifications and take the response.
async fn call(socket: &mut TcpStream, request: Value) -> Value {
    send(socket, &request.to_string()).await;
    loop {
        let message = receive(socket).await;
        if message.get("id").is_some() {
            return message;
        }
    }
}

#[tokio::test]
async fn a_bad_secret_stops_the_server_from_starting() {
    let lists = Lists::new();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let error = mc_bamboo_server::Server::new(
        listener,
        ServerConfig {
            list_directory: lists.0.clone(),
            management: Some(Box::new(ManagementConfig {
                host: "127.0.0.1".into(),
                port: 0,
                secret: "not-forty-alphanumeric".into(),
                tls_enabled: false,
                allowed_origins: String::new(),
                ..Default::default()
            })),
            ..Default::default()
        },
    )
    .err()
    .expect("服务端不该起来");
    assert_eq!(
        error.to_string(),
        "Invalid management server secret, must be 40 alphanumeric characters"
    );
}

#[tokio::test]
async fn unauthenticated_requests_get_the_vanilla_401() {
    let lists = Lists::new();
    let mut server = start(39255, &lists).await;
    let mut socket = connect(39255).await;
    socket.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    let response = read_to_close(&mut socket).await;
    assert!(
        response.starts_with("HTTP/1.1 401 Unauthorized\r\n"),
        "{response}"
    );
    assert!(response.ends_with(r#"{"error":"Unauthorized","message":"Missing API key"}"#));

    let mut socket = connect(39255).await;
    socket
        .write_all(
            format!("GET / HTTP/1.1\r\nSec-WebSocket-Protocol: minecraft-v1,{SECRET}\r\nOrigin: http://evil\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
    assert!(
        read_to_close(&mut socket)
            .await
            .ends_with(r#""message":"Origin Not Allowed"}"#)
    );
    server.shutdown().await;
}

#[tokio::test]
async fn methods_answer_and_list_changes_notify() {
    let lists = Lists::new();
    let mut server = start(39256, &lists).await;
    let mut socket = open(39256).await;
    let mut watcher = open(39256).await;

    let reply = call(
        &mut socket,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "minecraft:allowlist/add", "params": [[{ "name": "Notch" }]] }),
    )
    .await;
    let uuid = reply["result"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        reply,
        json!({ "jsonrpc": "2.0", "id": 1, "result": [{ "id": uuid, "name": "Notch" }] })
    );
    // 另一条连接收到名单变化的通知。
    // The other connection gets the list change notification.
    assert_eq!(
        receive(&mut watcher).await,
        json!({
            "jsonrpc": "2.0",
            "method": "minecraft:notification/allowlist/added",
            "params": [{ "id": uuid, "name": "Notch" }],
        })
    );

    let reply = call(
        &mut socket,
        json!({ "jsonrpc": "2.0", "id": "max", "method": "minecraft:serversettings/max_players/set", "params": { "max": 7 } }),
    )
    .await;
    assert_eq!(reply["result"], json!(7));
    let reply = call(
        &mut socket,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "minecraft:server/status" }),
    )
    .await;
    assert_eq!(reply["result"]["started"], json!(true));
    assert_eq!(reply["result"].get("players"), None);

    let reply = call(
        &mut socket,
        json!({ "jsonrpc": "2.0", "id": 3, "method": "minecraft:nope" }),
    )
    .await;
    assert_eq!(
        reply["error"],
        json!({ "code": -32601, "message": "Method not found", "data": "Method not found: minecraft:nope" })
    );
    let reply = call(
        &mut socket,
        json!({ "jsonrpc": "2.0", "id": 4, "method": "minecraft:server/save", "params": [] }),
    )
    .await;
    assert_eq!(
        reply["error"]["data"],
        json!("Expected exactly one element in the params array")
    );
    send(&mut socket, "{oops").await;
    let reply = receive(&mut socket).await;
    assert_eq!(reply["error"]["code"], json!(-32700));
    assert_eq!(reply["id"], Value::Null);
    let reply = call(
        &mut socket,
        json!({ "jsonrpc": "2.0", "id": 5, "method": "rpc.discover" }),
    )
    .await;
    assert_eq!(
        reply["result"]["info"]["title"],
        json!("Minecraft Server JSON-RPC")
    );

    server.shutdown().await;
    // 关服前最后一条是 `server/stopping`。
    // The last message before shutdown is `server/stopping`.
    let mut last = Value::Null;
    while let Ok(Ok(first)) = timeout(Duration::from_secs(10), watcher.read_u8()).await {
        if first != 0x81 {
            break;
        }
        let length = usize::from(watcher.read_u8().await.unwrap());
        let mut payload = vec![0; length];
        watcher.read_exact(&mut payload).await.unwrap();
        last = serde_json::from_slice(&payload).unwrap();
    }
    assert_eq!(
        last,
        json!({ "jsonrpc": "2.0", "method": "minecraft:notification/server/stopping" })
    );
}
