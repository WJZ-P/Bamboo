//! 查询的真实 UDP 往返。
//! Real UDP exchanges with the query listener.

mod common;

use common::TestServer;
use mc_bamboo_server::ServerConfig;
use tokio::{
    net::UdpSocket,
    time::{Duration, sleep, timeout},
};

async fn start(game: u16, query: u16) -> TestServer {
    TestServer::start_on_port(
        Some(0),
        ServerConfig {
            view_distance: 2,
            enable_query: true,
            level_name: "maps/竹".into(),
            query_port: query.into(),
            hide_online_players: true,
            motd: "竹林".into(),
            max_players: 20,
            ..Default::default()
        },
        game,
    )
    .await
}

async fn receive(socket: &UdpSocket) -> Vec<u8> {
    let mut buffer = [0; 2048];
    let len = timeout(Duration::from_secs(3), socket.recv(&mut buffer))
        .await
        .unwrap()
        .unwrap();
    buffer[..len].to_vec()
}

#[tokio::test]
async fn query_status_and_expiration() {
    let server = start(34270, 34271).await;
    let mut player = server.join("Kitten").await;
    player
        .read_until(mc_bamboo_data::packets::play::clientbound::LOGIN)
        .await;
    let socket = UdpSocket::bind(("127.0.0.1", 34272)).await.unwrap();
    socket.connect(("127.0.0.1", 34271)).await.unwrap();
    socket.send(b"\xfe\xfd\x09ABCD").await.unwrap();
    let challenge = receive(&socket).await;
    assert_eq!(&challenge[..5], b"\x09ABCD");
    assert_eq!(challenge.last(), Some(&0));
    let token = std::str::from_utf8(&challenge[5..challenge.len() - 1])
        .unwrap()
        .parse::<i32>()
        .unwrap();
    assert!((0..1 << 24).contains(&token));
    let mut status = b"\xfe\xfd\x00EFGH".to_vec();
    status.extend_from_slice(&token.to_be_bytes());
    socket.send(&status).await.unwrap();
    let mut wanted = "\0ABCD竹林\0SMP\0maps/竹\x001\x0020\0".as_bytes().to_vec();
    wanted.extend_from_slice(&34270u16.to_le_bytes());
    wanted.extend_from_slice(b"127.0.0.1\0");
    assert_eq!(receive(&socket).await, wanted);
    status.extend_from_slice(&[0; 4]);
    socket.send(&status).await.unwrap();
    let full = receive(&socket).await;
    assert!(full.starts_with(b"\0ABCDsplitnum\0\x80\0"));
    assert!(full.ends_with(b"\0\x01player_\0\0Kitten\0\0"));
    sleep(Duration::from_millis(30_100)).await;
    socket.send(&status).await.unwrap();
    socket.send(b"\xfe\xfd\x09NEXT").await.unwrap();
    assert!(receive(&socket).await.starts_with(b"\x09NEXT"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the extracted 26.3 server jar"]
async fn query_bytes_match_the_official_encoder() {
    let server = start(34273, 34274).await;
    let mut player = server.join("Kitten").await;
    player
        .read_until(mc_bamboo_data::packets::play::clientbound::LOGIN)
        .await;
    common::run_ops_oracle("QueryBytes", 34273, 34274);
}
