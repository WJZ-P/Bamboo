//! 数据包改动启动注册表时的配置握手：编号、两种回执和标签。
//!
//! 这个文件的测试会改进程里绑定的启动表，同一时刻只跑一个。
//!
//! The configuration handshake when data packs change startup registries: numbering, both replies
//! and tags.
//!
//! Tests in this file change the startup tables bound to the process, so they run one at a time.

mod common;

use std::{path::PathBuf, time::Duration};

use common::{Client, TestServer, frame, handshake, hello, official_known_packs, packet_id};
use mc_bamboo_data::packets::{configuration, login, play};
use mc_bamboo_protocol::{codec::Reader, components::cursor::Cursor};
use mc_bamboo_server::ServerConfig;
use uuid::Uuid;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("bamboo-registry-packs-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn world(&self) -> PathBuf {
        self.0.join("world")
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.world().join("datapacks").join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn config(&self) -> ServerConfig {
        ServerConfig {
            world_dir: Some(self.world()),
            view_distance: 2,
            ..ServerConfig::default()
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const PACK_META: &str =
    r#"{"pack":{"description":"Registry fixture","min_format":121,"max_format":121}}"#;

/// 设计稿第 7 节的 fixture 里和启动表有关的部分：加一幅排在最前面的画，把 kebab 改成 2×1。
/// The startup-registry part of the fixture in section 7 of the design: one painting sorting first
/// and kebab resized to 2×1.
fn paint_pack(scratch: &Scratch) {
    scratch.write("paint/pack.mcmeta", PACK_META);
    scratch.write(
        "paint/data/probe/painting_variant/aaa.json",
        r#"{"width":3,"height":1,"asset_id":"probe:added"}"#,
    );
    scratch.write(
        "paint/data/minecraft/painting_variant/kebab.json",
        r#"{"width":2,"height":1,"asset_id":"minecraft:kebab"}"#,
    );
}

type Table = (String, Vec<(String, bool)>);

/// 走到 `select_known_packs`，用给定的回执应答，读回 32 张表和标签帧，停在结束配置之前。
/// Reach `select_known_packs`, answer with the given reply, and read the 32 tables and the tag frame,
/// stopping before the end of configuration.
async fn configure(
    client: &mut Client,
    name: &str,
    reply: &[u8],
) -> (Vec<Table>, Vec<u8>, Vec<u8>) {
    client.send(&handshake(common::LOGIN_INTENT)).await;
    client.send(&hello(name)).await;
    client.read_until(login::clientbound::LOGIN_FINISHED).await;
    client
        .send(&frame(&[login::serverbound::LOGIN_ACKNOWLEDGED as u8]))
        .await;
    client
        .read_until(configuration::clientbound::SELECT_KNOWN_PACKS)
        .await;
    client.send(reply).await;
    let mut tables = Vec::new();
    let mut raw = Vec::new();
    loop {
        let payload = client.read_frame().await;
        raw.extend(frame(&payload));
        if packet_id(&payload) == configuration::clientbound::UPDATE_TAGS {
            return (tables, payload, raw);
        }
        let mut body = Cursor::new(&payload);
        assert_eq!(body.varint(), Ok(configuration::clientbound::REGISTRY_DATA));
        let name = body.identifier().unwrap();
        let mut entries = Vec::new();
        for _ in 0..body.varint().unwrap() {
            let key = body.identifier().unwrap();
            let content = body.bool().unwrap();
            if content {
                body.nbt_tag().unwrap();
            }
            entries.push((key, content));
        }
        body.finish().unwrap();
        tables.push((name, entries));
    }
}

fn empty_known_packs() -> Vec<u8> {
    frame(&[configuration::serverbound::SELECT_KNOWN_PACKS as u8, 0])
}

/// `update_tags` 里某个注册表某个标签的成员 ID。
/// The member ids of one tag of one registry in `update_tags`.
fn tag_members(payload: &[u8], registry: &str, tag: &str) -> Option<Vec<i32>> {
    let mut reader = Reader::new(payload);
    reader.varint().unwrap();
    for _ in 0..reader.varint().unwrap() {
        let group = reader.string(32767).unwrap().to_owned();
        for _ in 0..reader.varint().unwrap() {
            let name = reader.string(32767).unwrap().to_owned();
            let ids: Vec<i32> = (0..reader.varint().unwrap())
                .map(|_| reader.varint().unwrap())
                .collect();
            if group == registry && name == tag {
                return Some(ids);
            }
        }
    }
    None
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_painting_pack_renumbers_the_table_for_both_replies() {
    let _serial = SERIAL.lock().await;
    let scratch = Scratch::new();
    paint_pack(&scratch);
    let mut server = TestServer::start(scratch.config()).await;

    let mut client = server.connect().await;
    let (confirmed, tags, _) = configure(&mut client, "Confirmed", &official_known_packs()).await;
    let mut other = server.connect().await;
    let (full, _, _) = configure(&mut other, "Unconfirmed", &empty_known_packs()).await;

    for tables in [&confirmed, &full] {
        assert_eq!(tables.len(), 32);
        for (table, synced) in tables
            .iter()
            .zip(mc_bamboo_data::registries::SYNCED_REGISTRIES)
        {
            assert_eq!(table.0, synced.name);
            if synced.name != "minecraft:painting_variant" {
                let keys: Vec<&str> = table.1.iter().map(|(key, _)| key.as_str()).collect();
                assert_eq!(keys, synced.entries, "{}", synced.name);
            }
        }
        assert_eq!(tables.iter().map(|table| table.1.len()).sum::<usize>(), 433);
    }
    let content = |tables: &[Table]| -> Vec<String> {
        tables
            .iter()
            .flat_map(|table| &table.1)
            .filter(|(_, content)| *content)
            .map(|(key, _)| key.clone())
            .collect()
    };
    assert_eq!(content(&confirmed), ["probe:aaa", "minecraft:kebab"]);
    assert_eq!(content(&full).len(), 433);

    let paintings = &confirmed
        .iter()
        .find(|table| table.0 == "minecraft:painting_variant")
        .unwrap()
        .1;
    assert_eq!(paintings[0].0, "probe:aaa");
    assert_eq!(paintings[1].0, "minecraft:alban");
    assert_eq!(paintings[25].0, "minecraft:kebab");

    // 可摆放标签的文件没有变，成员跟着本世界的编号整体后移一位。
    // The placeable tag file is unchanged and its members shift by one with this world's numbering.
    let placeable =
        tag_members(&tags, "minecraft:painting_variant", "minecraft:placeable").unwrap();
    let core = mc_bamboo_data::tags::TAG_GROUPS
        .iter()
        .find(|group| group.registry == "minecraft:painting_variant")
        .and_then(|group| {
            group
                .tags
                .iter()
                .find(|tag| tag.name == "minecraft:placeable")
        })
        .unwrap()
        .ids;
    let shifted: Vec<i32> = core.iter().map(|id| id + 1).collect();
    assert_eq!(placeable, shifted);

    // 两个连接都能进入游戏。
    // Both connections can enter play.
    for client in [&mut client, &mut other] {
        client
            .read_until(configuration::clientbound::FINISH_CONFIGURATION)
            .await;
        client.finish_configuration().await;
        client.read_until(play::clientbound::LOGIN).await;
    }
    drop(client);
    drop(other);
    server.shutdown_within(Duration::from_secs(60)).await;
}

/// 给官方对拍程序留帧：`REGISTRY_CAPTURE_WORLD` 是已经放好 `datapacks` 的世界目录，
/// `REGISTRY_CAPTURE_OUT` 收 `confirmed.frames` 和 `unconfirmed.frames`（到 `update_tags` 为止的
/// 未压缩原帧）。见 `docs/datapack-registry-sync.md`。
///
/// Record frames for the official comparison program. `REGISTRY_CAPTURE_WORLD` is a world directory
/// with its `datapacks` in place and `REGISTRY_CAPTURE_OUT` receives `confirmed.frames` and
/// `unconfirmed.frames` (raw uncompressed frames up to `update_tags`). See
/// `docs/datapack-registry-sync.md`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "需要 REGISTRY_CAPTURE_WORLD 和 REGISTRY_CAPTURE_OUT"]
async fn capture_configuration_frames() {
    let _serial = SERIAL.lock().await;
    let world = PathBuf::from(std::env::var_os("REGISTRY_CAPTURE_WORLD").unwrap());
    let output = PathBuf::from(std::env::var_os("REGISTRY_CAPTURE_OUT").unwrap());
    let port = std::env::var("REGISTRY_CAPTURE_PORT")
        .ok()
        .and_then(|port| port.parse().ok())
        .unwrap_or(34782);
    std::fs::create_dir_all(&output).unwrap();
    let config = ServerConfig {
        world_dir: Some(world),
        view_distance: 2,
        ..ServerConfig::default()
    };
    let mut server = TestServer::start_on_port(Some(0), config, port).await;
    for (name, reply) in [
        ("confirmed", official_known_packs()),
        ("unconfirmed", empty_known_packs()),
    ] {
        let mut client = server.connect().await;
        let (_, _, raw) = configure(&mut client, name, &reply).await;
        std::fs::write(output.join(format!("{name}.frames")), raw).unwrap();
    }
    server.shutdown_within(Duration::from_secs(60)).await;
}
