//! 数据包改动启动注册表时的配置握手：编号、两种回执和标签。
//!
//! 这个文件的测试各开各的世界，为了不抢机器，同一时刻只跑一个。
//!
//! The configuration handshake when data packs change startup registries: numbering, both replies
//! and tags.
//!
//! Every test in this file opens worlds of its own; they run one at a time to keep the load down.

mod common;

use std::{
    fmt,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::Duration,
};

use common::{
    Client, TestServer, frame, handshake, hello, official_known_packs, packet_id,
    player::{Answers, Player},
    wire::{AddEntity, DisguisedChat, Frame, PlayerChat, chat, set_creative_mode_slot_raw},
};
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

/// `/reload` 只换可重载的数据：运行中加进包里的画要到重开世界才注册，新连接拿到的注册表帧
/// 和重载前逐字节相同；同一次重载里的物品标签当场生效。
///
/// `/reload` only swaps reloadable data: a painting added to the pack while running is registered
/// when the world reopens, and new connections get registry frames byte-identical to those before
/// the reload, while an item tag from the same reload applies at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reload_keeps_the_frozen_tables_until_the_world_reopens() {
    let _serial = SERIAL.lock().await;
    let scratch = Scratch::new();
    paint_pack(&scratch);
    let mut server = TestServer::start(scratch.config()).await;
    let mut first = server.connect().await;
    let (_, tags, before) = configure(&mut first, "Before", &empty_known_packs()).await;
    let registries = |raw: &[u8], tags: &[u8]| raw[..raw.len() - frame(tags).len()].to_vec();
    let before = registries(&before, &tags);
    assert!(tag_members(&tags, "minecraft:item", "probe:marker").is_none());

    scratch.write(
        "paint/data/probe/painting_variant/zzz.json",
        r#"{"width":1,"height":1,"asset_id":"probe:late"}"#,
    );
    scratch.write(
        "paint/data/minecraft/tags/painting_variant/placeable.json",
        r#"{"values":[{"id":"probe:zzz","required":false}]}"#,
    );
    scratch.write(
        "paint/data/probe/tags/item/marker.json",
        r#"{"values":["minecraft:stick"]}"#,
    );
    assert!(server.handle.console_command("reload"));
    let core_placeable = mc_bamboo_data::tags::TAG_GROUPS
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
    let shifted: Vec<i32> = core_placeable.iter().map(|id| id + 1).collect();
    let mut reloaded = false;
    for attempt in 0..100 {
        let mut client = server.connect().await;
        let (tables, tags, raw) = configure(
            &mut client,
            &format!("After{attempt}"),
            &empty_known_packs(),
        )
        .await;
        assert_eq!(registries(&raw, &tags), before);
        assert_eq!(tables.iter().map(|table| table.1.len()).sum::<usize>(), 433);
        let placeable =
            tag_members(&tags, "minecraft:painting_variant", "minecraft:placeable").unwrap();
        assert_eq!(placeable, shifted);
        if tag_members(&tags, "minecraft:item", "probe:marker").is_some() {
            reloaded = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(reloaded, "the reload never reached new connections");
    drop(first);
    server.shutdown_within(Duration::from_secs(60)).await;

    let mut server = TestServer::start(scratch.config()).await;
    let mut client = server.connect().await;
    let (tables, tags, _) = configure(&mut client, "Reopened", &official_known_packs()).await;
    let paintings = &tables
        .iter()
        .find(|table| table.0 == "minecraft:painting_variant")
        .unwrap()
        .1;
    assert_eq!(paintings.len(), 53);
    assert_eq!(paintings[52], ("probe:zzz".to_owned(), true));
    let placeable =
        tag_members(&tags, "minecraft:painting_variant", "minecraft:placeable").unwrap();
    let mut expected = shifted.clone();
    expected.push(52);
    assert_eq!(placeable, expected);
    drop(client);
    server.shutdown_within(Duration::from_secs(60)).await;
}

/// 世界线程打的聊天日志。订阅器整个进程只能装一次。
/// Chat lines logged by world threads. The subscriber can be installed once per process.
fn chat_log() -> &'static Mutex<Vec<String>> {
    struct Console;

    struct Line(String);

    impl tracing::field::Visit for Line {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn fmt::Debug) {
            if field.name() == "message" {
                self.0 = format!("{value:?}");
            }
        }
    }

    impl tracing::Subscriber for Console {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            metadata.target() == "mc_bamboo_game::chat"
        }

        fn event(&self, event: &tracing::Event<'_>) {
            let mut line = Line(String::new());
            event.record(&mut line);
            chat_log().lock().unwrap().push(line.0);
        }

        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn enter(&self, _span: &tracing::span::Id) {}

        fn exit(&self, _span: &tracing::span::Id) {}
    }

    static LINES: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    LINES.get_or_init(|| {
        tracing::subscriber::set_global_default(Console).unwrap();
        Mutex::new(Vec::new())
    })
}

/// 画的 `set_entity_data`：index 8 是朝向（序列化器 12），index 9 是变种（序列化器 34，
/// 线上是注册表 ID 加一）。返回实体 ID 和变种的线上值。
///
/// A painting's `set_entity_data`: index 8 is the direction (serializer 12) and index 9 the variant
/// (serializer 34, registry id plus one on the wire). Returns the entity id and the variant's wire
/// value.
fn painting_variant(frame: &Frame) -> Option<(i32, i32)> {
    if frame.id != play::clientbound::SET_ENTITY_DATA {
        return None;
    }
    let mut reader = Reader::new(&frame.body);
    let entity = reader.varint().ok()?;
    loop {
        let index = reader.u8().ok()?;
        if index == 0xff {
            return None;
        }
        let serializer = reader.varint().ok()?;
        match (index, serializer) {
            (8, 12) => {
                reader.varint().ok()?;
            }
            (9, 34) => return Some((entity, reader.varint().ok()?)),
            _ => return None,
        }
    }
}

/// 等到附近那幅画的变种到达，返回线上值。
/// Wait for the variant of the painting nearby and return its wire value.
async fn nearby_painting(player: &Player) -> i32 {
    let painting = |frames: &[Frame]| {
        let entity = frames
            .iter()
            .filter(|frame| frame.is::<AddEntity>())
            .map(Frame::decode::<AddEntity>)
            .find(|added| added.kind == mc_bamboo_data::registries::entity_type::PAINTING)?
            .id;
        frames
            .iter()
            .filter_map(painting_variant)
            .find(|(id, _)| *id == entity)
            .map(|(_, variant)| variant)
    };
    player
        .wait_until("the painting and its variant", |frames| {
            painting(frames).is_some()
        })
        .await;
    painting(&player.frames()).unwrap()
}

/// 物品上的 `painting/variant`：存档里的键在当前世界解析成的 ID，以及再存回去的键。
/// The `painting/variant` of an item: the id its saved key resolves to in the open world, and the key
/// written back.
fn painting_item(variant: &str) -> Option<(i32, String)> {
    use mc_bamboo_protocol::components::{
        ComponentValue,
        archive::stack::{decode_stack, encode_stack},
        cursor::Holder,
    };
    let saved = mc_bamboo_nbt::parse_snbt(&format!(
        r#"{{id:"minecraft:painting",count:1,components:{{"minecraft:painting/variant":"{variant}"}}}}"#
    ))
    .unwrap();
    let (item, count, patch) = decode_stack(&saved).ok()?;
    let kind = mc_bamboo_data::registries::data_component_type::PAINTING_VARIANT;
    let Some(ComponentValue::PaintingVariant(Holder::Id(id))) = patch.get(kind) else {
        panic!("the painting keeps its variant component");
    };
    let written = encode_stack(item, count, &patch).unwrap().to_tag();
    let mc_bamboo_nbt::Tag::Compound(fields) = &written else {
        panic!("a stack is a compound");
    };
    let components = fields.iter().find(|(key, _)| key == "components")?;
    let mc_bamboo_nbt::Tag::Compound(components) = &components.1 else {
        panic!("components are a compound");
    };
    match &components.first()?.1 {
        mc_bamboo_nbt::Tag::String(key) => Some((*id, key.clone())),
        other => panic!("the variant is saved by key, not {other:?}"),
    }
}

/// 两个消费者走一遍：画的编号、尺寸和存档往返，聊天类型的编号和日志里的装饰。
/// 重开时再插一幅排在前面的画，存档里的画仍然按键找回原来那一幅。
///
/// Both consumers end to end: painting numbering, size and save round trip, and chat type numbering
/// with the decoration in the log. A reopen inserts one more painting ahead, and the saved painting
/// still resolves to the same variant by key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paintings_and_chat_types_follow_the_pack_and_saves_keep_their_keys() {
    let _serial = SERIAL.lock().await;
    let log = chat_log();
    let scratch = Scratch::new();
    paint_pack(&scratch);
    scratch.write(
        "paint/data/probe/chat_type/aaa_first.json",
        r#"{"chat":{"translation_key":"chat.type.text","parameters":["sender","content"]},"narration":{"translation_key":"chat.type.text.narrate","parameters":["sender","content"]}}"#,
    );
    scratch.write(
        "paint/data/minecraft/chat_type/chat.json",
        r#"{"chat":{"translation_key":"[pack] %2$s: %1$s","parameters":["content","sender"],"style":{"color":"gold"}},"narration":{"translation_key":"chat.type.text.narrate","parameters":["sender","content"]}}"#,
    );
    scratch.write(
        "paint/data/probe/dialog/hello.json",
        r#"{"type":"minecraft:notice","title":"Hello"}"#,
    );
    let mut server = TestServer::start(scratch.config()).await;
    let mut alice = server.spawn_player("Alice", 2, Answers::default()).await;
    let mut bob = server.spawn_player("Bob", 2, Answers::default()).await;

    // 聊天类型：`probe:aaa_first` 排到 0，`minecraft:chat` 是 1，`minecraft:say_command` 是 5。
    // Chat types: `probe:aaa_first` takes 0, `minecraft:chat` is 1 and `minecraft:say_command` 5.
    alice.skip_received();
    bob.skip_received();
    alice.send(&chat("hello")).await;
    for viewer in [&mut alice, &mut bob] {
        let message = viewer.expect::<PlayerChat>(|_| true).await;
        assert_eq!(message.content, "hello");
        assert_eq!(message.chat_type, 2);
    }
    assert!(server.handle.console_command("say from the console"));
    let said = bob.expect::<DisguisedChat>(|_| true).await;
    assert_eq!(said.chat_type, 6);
    {
        let lines = log.lock().unwrap();
        assert!(
            lines
                .iter()
                .any(|line| line == "[Not Secure] [pack] Alice: hello"),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.ends_with("[Server] from the console")),
            "{lines:?}"
        );
    }

    // 对话框：`probe:hello` 排在 `custom_options` 之后是 1，`server_links` 从核心的 2 挪到 3；
    // `show_dialog` 写的是编号加 1。
    // Dialogs: `probe:hello` follows `custom_options` as 1 and `server_links` moves from core's 2
    // to 3; `show_dialog` writes the id plus one.
    let mark = alice.mark();
    assert!(
        server
            .handle
            .console_command("dialog show Alice probe:hello")
    );
    assert!(
        server
            .handle
            .console_command("dialog show Alice minecraft:server_links")
    );
    let show_dialog = mc_bamboo_data::packets::play::clientbound::SHOW_DIALOG;
    alice
        .wait_until("both show_dialog frames", |frames| {
            frames[mark..]
                .iter()
                .filter(|frame| frame.id == show_dialog)
                .count()
                >= 2
        })
        .await;
    let bodies: Vec<Vec<u8>> = alice.frames()[mark..]
        .iter()
        .filter(|frame| frame.id == show_dialog)
        .map(|frame| frame.body.clone())
        .collect();
    assert_eq!(bodies, [vec![2], vec![4]]);

    // 画：背后砌一面墙，挂一幅被包改成 2×1 的 kebab。本世界里它的 ID 是 25。
    // Paintings: build a wall and hang a kebab the pack resized to 2×1. Its id in this world is 25.
    assert!(
        server
            .handle
            .console_command("execute at Alice run fill ~-2 ~20 ~1 ~2 ~23 ~1 minecraft:stone")
    );
    assert!(server.handle.console_command(
        "execute at Alice run summon minecraft:painting ~ ~21 ~ {variant:\"minecraft:kebab\",facing:2b}"
    ));
    assert_eq!(nearby_painting(&alice).await, 26);
    // 服务端判定用的尺寸和物品组件都按本世界的表：新画排在 0，kebab 是 2×1。这条线程先绑上
    // 这个世界才读得到。
    // Server-side sizes and item components use this world's table: the new painting is 0 and
    // kebab is 2×1. This thread reads them once it binds the world.
    {
        let _bound = server.handle.bind_world_data();
        assert_eq!(mc_bamboo_data::painting::id_of("probe:aaa"), Some(0));
        assert_eq!(mc_bamboo_data::painting::size(0), Some((3, 1)));
        assert_eq!(mc_bamboo_data::painting::size(25), Some((2, 1)));
        assert_eq!(
            painting_item("minecraft:kebab"),
            Some((25, "minecraft:kebab".to_owned()))
        );
        assert_eq!(
            painting_item("probe:aaa"),
            Some((0, "probe:aaa".to_owned()))
        );
    }
    // 世界还开着，没绑它的线程读到的是核心表：表归世界，不对进程生效。
    // With the world still open a thread that did not bind it reads the core tables: the
    // tables belong to the world and are not in effect for the process.
    assert_eq!(mc_bamboo_data::painting::id_of("probe:aaa"), None);
    assert_eq!(mc_bamboo_data::painting::size(24), Some((1, 1)));
    drop(alice);
    drop(bob);
    server.shutdown_within(Duration::from_secs(60)).await;
    // 世界关了以后也一样：同一份存档数据解析成核心 ID，包里的键不存在。
    // The same after the world closed: the same saved data resolves to core ids and the pack's
    // key does not exist.
    assert_eq!(mc_bamboo_data::painting::size(24), Some((1, 1)));
    assert_eq!(
        painting_item("minecraft:kebab"),
        Some((24, "minecraft:kebab".to_owned()))
    );
    assert_eq!(painting_item("probe:aaa"), None);

    // 重开前再加一幅排在 kebab 之前的画：kebab 的 ID 变成 26，存档里的画跟着键走。
    // One more painting ahead of kebab before the reopen: kebab becomes 26 and the saved painting
    // follows its key.
    scratch.write(
        "paint/data/probe/painting_variant/aab.json",
        r#"{"width":1,"height":1,"asset_id":"probe:second"}"#,
    );
    let mut server = TestServer::start(scratch.config()).await;
    let alice = server.spawn_player("Alice", 2, Answers::default()).await;
    assert_eq!(nearby_painting(&alice).await, 27);
    {
        let _bound = server.handle.bind_world_data();
        assert_eq!(
            painting_item("minecraft:kebab"),
            Some((26, "minecraft:kebab".to_owned()))
        );
    }
    drop(alice);
    server.shutdown_within(Duration::from_secs(60)).await;
}

/// 同一个进程里同时开两个启动表不同的世界：第二个不再被拒绝，两个各按自己的表编号、
/// 发帧、解析存档里的键，互不影响。
///
/// Two worlds with different startup registries open at once in one process: the second is
/// no longer refused, and each numbers, sends frames and resolves saved keys by its own
/// tables without touching the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_worlds_with_different_startup_tables_open_side_by_side() {
    let _serial = SERIAL.lock().await;
    // 第一个世界：`probe:aaa` 排在最前，kebab 是 25。
    // The first world: `probe:aaa` sorts first and kebab is 25.
    let first = Scratch::new();
    paint_pack(&first);
    // 第二个世界：再多一幅排在 kebab 前面的画，kebab 是 26；聊天表也多一个排在最前的类型。
    // The second world: one more painting ahead of kebab, which becomes 26, and one more chat
    // type sorting first.
    let second = Scratch::new();
    paint_pack(&second);
    second.write(
        "paint/data/probe/painting_variant/aab.json",
        r#"{"width":1,"height":1,"asset_id":"probe:second"}"#,
    );
    second.write(
        "paint/data/probe/chat_type/aaa_first.json",
        r#"{"chat":{"translation_key":"chat.type.text","parameters":["sender","content"]},"narration":{"translation_key":"chat.type.text.narrate","parameters":["sender","content"]}}"#,
    );
    let mut server_a = TestServer::start(first.config()).await;
    let mut server_b = TestServer::start(second.config()).await;
    let mut alice = server_a.spawn_player("Alice", 2, Answers::default()).await;
    let mut bob = server_b.spawn_player("Bob", 2, Answers::default()).await;

    // 聊天类型的编号各按各的表：第一个世界 `minecraft:chat` 是 0（线上加 1），第二个是 1。
    // Chat type ids follow each world's table: `minecraft:chat` is 0 in the first world (plus
    // one on the wire) and 1 in the second.
    alice.skip_received();
    bob.skip_received();
    alice.send(&chat("hello")).await;
    bob.send(&chat("hello")).await;
    assert_eq!(alice.expect::<PlayerChat>(|_| true).await.chat_type, 1);
    assert_eq!(bob.expect::<PlayerChat>(|_| true).await.chat_type, 2);

    // 画：两个世界各挂一幅 kebab，发给客户端的编号各是 25、26（线上加 1）。
    // Paintings: a kebab in each world goes out as 25 and 26 (plus one on the wire).
    for server in [&server_a, &server_b] {
        let name = if std::ptr::eq(server, &server_a) {
            "Alice"
        } else {
            "Bob"
        };
        assert!(server.handle.console_command(&format!(
            "execute at {name} run fill ~-2 ~20 ~1 ~2 ~23 ~1 minecraft:stone"
        )));
        assert!(server.handle.console_command(&format!(
            "execute at {name} run summon minecraft:painting ~ ~21 ~ {{variant:\"minecraft:kebab\",facing:2b}}"
        )));
    }
    assert_eq!(nearby_painting(&alice).await, 26);
    assert_eq!(nearby_painting(&bob).await, 27);

    // 这条线程轮流绑两个世界：编号、存档里的键各读各的；不绑读核心表。
    // This thread binds the two worlds in turn: ids and saved keys follow the bound world, and
    // unbound it reads the core tables.
    for (server, kebab, added) in [(&server_a, 25, None), (&server_b, 26, Some(1))] {
        let _bound = server.handle.bind_world_data();
        assert_eq!(mc_bamboo_data::painting::id_of("probe:aaa"), Some(0));
        assert_eq!(mc_bamboo_data::painting::id_of("probe:aab"), added);
        assert_eq!(mc_bamboo_data::painting::size(kebab), Some((2, 1)));
        assert_eq!(
            painting_item("minecraft:kebab"),
            Some((kebab, "minecraft:kebab".to_owned()))
        );
    }
    assert_eq!(mc_bamboo_data::painting::id_of("probe:aaa"), None);
    assert_eq!(
        painting_item("minecraft:kebab"),
        Some((24, "minecraft:kebab".to_owned()))
    );
    drop(alice);
    drop(bob);
    server_a.shutdown_within(Duration::from_secs(60)).await;
    server_b.shutdown_within(Duration::from_secs(60)).await;
}

/// 客户端发来的物品在连接任务上解码，组件里的画编号照这个世界的表校验：包多加一幅画以后
/// 多出来的那个编号收得下，再往后一个和平时一样被忽略（那一格不变）。
///
/// An item sent by a client is decoded on the connection task, and a painting id in its
/// components is checked against the tables of this world: the one id the pack adds is
/// accepted, and the next one is ignored as usual (its slot stays as it was).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_item_is_decoded_against_the_tables_of_its_world() {
    let _serial = SERIAL.lock().await;
    let scratch = Scratch::new();
    paint_pack(&scratch);
    let mut server = TestServer::start(scratch.config()).await;
    let mut alice = server.spawn_player("Alice", 2, Answers::default()).await;
    alice.skip_received();

    // 不可信格式的一幅画：数量、物品、加 1 个组件、删 0 个，组件是类型、值的字节数、
    // `Holder` 的编号加一。
    // A painting in the untrusted format: count, item, one component added and none removed;
    // the component is its type, the byte length of its value and the `Holder` id plus one.
    let painting = |slot: i16, variant: i32| {
        let mut stack = Vec::new();
        for value in [
            1,
            mc_bamboo_data::items::PAINTING,
            1,
            0,
            mc_bamboo_data::registries::data_component_type::PAINTING_VARIANT,
            1,
            variant + 1,
        ] {
            mc_bamboo_protocol::codec::write_varint(&mut stack, value);
        }
        set_creative_mode_slot_raw(slot, &stack)
    };
    // 核心表的条目数就是这个世界里最后一幅画的编号。
    // The size of the core table is the id of the last painting in this world.
    let last = mc_bamboo_data::component_registries::sizes::PAINTING_VARIANT as i32;
    alice.send(&painting(36, last)).await;
    alice.send(&painting(37, last + 1)).await;
    // 聊天排在这两个包后面：收到回声时它们都处理过了。
    // The chat message queues behind both packets: its echo means they were handled.
    alice.send(&chat("done")).await;
    alice.expect::<PlayerChat>(|_| true).await;
    alice.skip_received();
    assert!(server.handle.console_command(
        "execute if items entity Alice hotbar.0 minecraft:painting unless items entity Alice hotbar.1 minecraft:painting run say checked"
    ));
    alice.expect::<DisguisedChat>(|_| true).await;
    drop(alice);
    server.shutdown_within(Duration::from_secs(60)).await;
}

/// 给官方对拍程序留帧：`REGISTRY_CAPTURE_WORLD` 是已经放好 `datapacks` 的世界目录，
/// `REGISTRY_CAPTURE_OUT` 收 `confirmed.frames` 和 `unconfirmed.frames`（到 `update_tags` 为止的
/// 未压缩原帧），以及 `play_tags.frame`（控制台 `/reload` 后 Play 阶段的 `update_tags` 那一帧）。
/// 见 `docs/datapack-registry-sync.md`。
///
/// Record frames for the official comparison program. `REGISTRY_CAPTURE_WORLD` is a world directory
/// with its `datapacks` in place and `REGISTRY_CAPTURE_OUT` receives `confirmed.frames` and
/// `unconfirmed.frames` (raw uncompressed frames up to `update_tags`), plus `play_tags.frame` (the
/// play-phase `update_tags` frame after a console `/reload`). See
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
    // 官方 `PlayerList.reloadResources` 给所有人发的那一个包。
    // The packet vanilla `PlayerList.reloadResources` sends everyone.
    let player = server.enter("Reloader").await;
    let mark = player.mark();
    assert!(server.handle.console_command("reload"));
    player
        .wait_until("play update_tags", |frames| {
            frames[mark..]
                .iter()
                .any(|frame| frame.id == play::clientbound::UPDATE_TAGS)
        })
        .await;
    let tags = player.frames()[mark..]
        .iter()
        .find(|frame| frame.id == play::clientbound::UPDATE_TAGS)
        .unwrap()
        .clone();
    let mut payload = Vec::new();
    mc_bamboo_protocol::codec::write_varint(&mut payload, tags.id);
    payload.extend_from_slice(&tags.body);
    std::fs::write(output.join("play_tags.frame"), frame(&payload)).unwrap();
    drop(player);
    server.shutdown_within(Duration::from_secs(60)).await;
}
