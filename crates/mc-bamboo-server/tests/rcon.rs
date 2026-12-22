//! 远程控制台的认证、命令分发和应答。
//! Remote console authentication, command dispatch and responses.

mod common;
use common::TestServer;
use mc_bamboo_server::ServerConfig;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{Duration, sleep, timeout},
};

async fn start(remote: u16, password: &str) -> TestServer {
    TestServer::start(ServerConfig {
        enable_rcon: true,
        rcon_port: remote.into(),
        rcon_password: password.into(),
        view_distance: 2,
        max_players: 20,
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

async fn request(socket: &mut TcpStream, id: i32, kind: i32, text: &str) {
    let mut bytes = Vec::new();
    for field in [10 + text.len() as i32, id, kind] {
        bytes.extend(field.to_le_bytes());
    }
    bytes.extend(text.as_bytes());
    bytes.extend([0, 0]);
    socket.write_all(&bytes).await.unwrap();
}

async fn reply(socket: &mut TcpStream, id: i32, kind: i32) -> String {
    timeout(Duration::from_secs(10), async {
        let n = socket.read_i32_le().await.unwrap();
        assert!((10..=16400).contains(&n));
        assert_eq!(socket.read_i32_le().await.unwrap(), id);
        assert_eq!(socket.read_i32_le().await.unwrap(), kind);
        let mut text = vec![0; n as usize - 8];
        socket.read_exact(&mut text).await.unwrap();
        assert_eq!(text.split_off(text.len() - 2), [0, 0]);
        String::from_utf8(text).unwrap()
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn authentication_commands_and_fragmented_output() {
    let port = common::free_tcp_port();
    let mut server = start(port, "sesame").await;
    let (mut first, mut second) = tokio::join!(connect(port), connect(port));
    for (kind, text) in [(2, "list"), (3, "wrong")] {
        request(&mut first, 1, kind, text).await;
        assert_eq!(reply(&mut first, -1, 2).await, "");
    }
    for socket in [&mut first, &mut second] {
        request(socket, 2, 3, "sesame").await;
        assert_eq!(reply(socket, 2, 2).await, "");
    }
    request(&mut first, 3, 2, "list").await;
    request(&mut second, 4, 2, "data merge storage test:ops {v:[]}").await;
    let (list, update) = tokio::join!(reply(&mut first, 3, 0), reply(&mut second, 4, 0));
    assert_eq!(list, "There are 0 of a max of 20 players online: ");
    assert!(update.contains("test:ops"), "{update}");
    let value = "z".repeat(1000);
    for _ in 0..5 {
        request(
            &mut second,
            5,
            2,
            &format!("data modify storage test:ops v append value \"{value}\""),
        )
        .await;
        assert!(reply(&mut second, 5, 0).await.contains("test:ops"));
    }
    request(&mut first, 6, 2, "data get storage test:ops v").await;
    let mut output = reply(&mut first, 6, 0).await;
    assert_eq!(output.len(), 4096);
    output.push_str(&reply(&mut first, 6, 0).await);
    assert_eq!(output.matches(&value).count(), 5);
    request(&mut first, 7, 3, "wrong").await;
    assert_eq!(reply(&mut first, -1, 2).await, "");
    request(&mut first, 8, 2, "list").await;
    assert_eq!(reply(&mut first, -1, 2).await, "");
    first.write_all(&[0; 14]).await.unwrap();
    assert_eq!(first.read(&mut [0]).await.unwrap(), 0);
    server.shutdown().await;
    assert_eq!(second.read(&mut [0]).await.unwrap(), 0);
}

#[tokio::test]
async fn blank_password_leaves_the_port_unused() {
    let port = common::free_tcp_port();
    let server = start(port, "").await;
    server.join("Kitten").await;
    let _free = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the extracted 26.3 server jar"]
async fn frames_match_the_official_writer() {
    let port = common::free_tcp_port();
    let server = start(port, "sesame").await;
    common::run_ops_oracle("RconBytes", server.address.port(), port);
}
