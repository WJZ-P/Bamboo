//! 离开时存的三份文件和马上重进：重进用的一定是最新的，编码在哪条线程上做都一样。
//!
//! The three files saved on a leave, and rejoining at once: a rejoin always gets the latest, and
//! it makes no difference which thread encodes them.

use mc_bamboo_advancements::AdvancementTree;
use mc_bamboo_storage::{
    chunk_io::{ChunkIo, FileBytes},
    player_data::PlayerData,
    world_dir::{WorldDir, encode_player_data, player_uuid_string, read_player_data},
};
use uuid::Uuid;

use super::{
    player_files_of,
    tests::{Client, D6TempDir, Harness},
};
use crate::{
    inbound::PlayerId,
    island::IslandDrive,
    player_save::runtime_player_data,
    save_session::PlayerSaves,
    stats::{Stat, StatKind},
};

const MINED: Stat = Stat::new(StatKind::Mined, 1);

/// 三份文件各留一个认得出来的记号：经验等级、挖过的方块数、「石器时代」做没做完。
/// A recognisable mark in each of the three files: the experience level, how many blocks were
/// mined, and whether "Stone Age" is done.
fn set_marks(server: &mut Harness, id: PlayerId, level: i32, stone_age: bool) {
    let player = player(server, id);
    player.experience.level = level;
    player.item_use_stats.counter.set(MINED, level);
    if stone_age {
        let tree = AdvancementTree::global();
        let index = tree
            .index("minecraft:story/mine_stone")
            .expect("有这个进度");
        let criterion = &tree.nodes[index].advancement.criteria[0].0;
        assert!(player.advancements.award(tree, index, criterion));
    }
}

fn marks(server: &mut Harness, id: PlayerId) -> (i32, i32, bool) {
    let player = player(server, id);
    let tree = AdvancementTree::global();
    let index = tree
        .index("minecraft:story/mine_stone")
        .expect("有这个进度");
    (
        player.experience.level,
        player.item_use_stats.counter.get(MINED),
        player
            .advancements
            .progress
            .get(&index)
            .is_some_and(|progress| progress.is_done()),
    )
}

fn player(server: &mut Harness, id: PlayerId) -> &mut crate::player::Player {
    server
        .world
        .islands
        .parked_mut()
        .find_map(|island| island.region.players.get_mut(&id))
        .expect("玩家在一个停放着的岛上")
}

fn level_read(saves: &PlayerSaves) -> Option<i32> {
    saves.data.as_ref().map(|data| data.xp_level)
}

/// 推到这名玩家离开、三份文件都交给了 IO 线程为止，不等 IO。
/// Tick until the player has left and the three files are with the IO thread, without waiting
/// for it.
fn leave_without_waiting(server: &mut Harness, client: &Client, uuid: Uuid) {
    server.leave(client);
    let uuid = player_uuid_string(uuid.as_bytes());
    for _ in 0..40 {
        server.tick_without_waiting_for_io();
        if server.world.master.host.pending_player(&uuid).is_some() {
            return;
        }
    }
    panic!("离开没有存档");
}

/// 离开后写盘还没完就重进，连接任务从内存里读到离开时那份；连接任务读得更早（离开还没处理），
/// 进服消息却到得比「写完了」的回执还晚时，用的也得是离开时那份。官方在世界线程上同步写，没有
/// 这些窗口。
///
/// Rejoining before the write lands, the connection task reads what the player left with from
/// memory. When it read even earlier (the leave not handled yet) and its join arrives after the
/// receipt of the write, the player must still get what they left with. Vanilla writes
/// synchronously on the world thread and has none of these windows.
#[test]
fn a_rejoin_gets_the_latest_files_whenever_the_connection_task_read_them() {
    let tmp = D6TempDir::new("rejoin-receipt");
    let uuid = Uuid::from_u128(0x7e01);
    let uuid_text = player_uuid_string(uuid.as_bytes());
    let mut server =
        Harness::new_loaded_with_save_threads_and_drive(2, &tmp.0, 0, IslandDrive::Lockstep);
    let load = |server: &Harness| server.inbox.load_player(&tmp.0, uuid.as_bytes());
    let first = server.join_uuid("Kitten", uuid);
    server.tick();
    set_marks(&mut server, first.id, 3, false);
    leave_without_waiting(&mut server, &first, uuid);
    assert!(server.world.master.host.flush_io());
    server.tick();

    let saves = load(&server);
    assert_eq!(level_read(&saves), Some(3), "上一次的存档在盘上");
    let second = server.join_with_saves("Kitten", uuid, saves);
    server.tick();
    assert_eq!(marks(&mut server, second.id), (3, 3, false));
    set_marks(&mut server, second.id, 9, true);

    // 离开还没处理就读了：读到的是上一次的。
    // Read before the leave is handled: these are the previous files.
    let early = load(&server);
    assert_eq!(level_read(&early), Some(3));
    let io = server.world.master.host.io().expect("接了磁盘");
    let (ready, resume) = io.pause_for_test();
    ready.recv().unwrap();
    leave_without_waiting(&mut server, &second, uuid);
    // 处理了、还没落盘的时候读：从内存里读到最新的，盘上还是旧的。
    // Read once it is handled but not on disk: the latest from memory, the disk still old.
    let unwritten = load(&server);
    assert_eq!(level_read(&unwritten), Some(9));
    assert_eq!(unwritten.stats.unwrap().get(MINED), 9);
    let advancements = unwritten.advancements.unwrap();
    assert!(advancements.progress["minecraft:story/mine_stone"].has_progress());
    let dir = WorldDir::new(&tmp.0);
    let on_disk = |uuid| read_player_data(&dir, uuid).unwrap().xp_level;
    assert_eq!(on_disk(&uuid_text), 3);

    resume.send(()).unwrap();
    assert!(server.world.master.host.flush_io());
    for _ in 0..3 {
        server.tick();
    }
    assert!(
        server
            .world
            .master
            .host
            .pending_player(&uuid_text)
            .is_none(),
        "回执已经收到了"
    );
    assert_eq!(on_disk(&uuid_text), 9);
    let third = server.join_with_saves("Kitten", uuid, early);
    server.tick();
    assert_eq!(marks(&mut server, third.id), (9, 9, true));
    server.shut_down();
}

/// 离开排着队（玩家的岛还在外面跑）时，同一账号的新连接已经要进来：等那次离开做完、存好档
/// 再进，进来的是最新的那份，之后旧的那一个也不会再出现。
///
/// A leave is held (the player's island is away) while the same account's new connection already
/// wants in: it waits until that leave is done and saved, joins with the latest files, and the
/// old player is not seen again.
#[test]
fn a_join_waits_for_the_held_leave_of_the_same_account() {
    let tmp = D6TempDir::new("rejoin-held");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let uuid = Uuid::from_u128(0x7e02);
    let mut server = Harness::new_islands(2, 2);
    server
        .world
        .master
        .host
        .set_io(ChunkIo::open(&dir).unwrap());
    let old = server.join_uuid("Kitten", uuid);
    for _ in 0..8 {
        server.tick();
    }
    set_marks(&mut server, old.id, 9, true);
    let island = server.world.islands.island_of_player(old.id).unwrap();
    server.world.stall_island(island, 1, 4);
    server.tick();
    assert!(!server.world.islands.is_parked(island), "岛在外面");

    server.leave(&old);
    let stale = PlayerData {
        xp_level: 1,
        ..PlayerData::default()
    };
    let stale = encode_player_data(&stale).unwrap();
    let new = server.join_uuid_with_data("Kitten", uuid, Some(stale.clone()));
    server.tick();
    let islands = &server.world.islands;
    assert_eq!(islands.island_of_player(old.id), Some(island));
    assert_eq!(islands.island_of_player(new.id), None, "等着，没有先进来");

    // 还在等的时候又断开了：整个作废，不留下玩家。
    // Disconnected while still waiting: cancelled, leaving no player behind.
    server.leave(&new);
    let last = server.join_uuid_with_data("Kitten", uuid, Some(stale));
    for _ in 0..16 {
        server.tick();
    }
    let islands = &server.world.islands;
    assert_eq!(islands.island_of_player(old.id), None);
    assert_eq!(islands.island_of_player(new.id), None);
    // 这个世界没有存档目录，只有玩家存档经过 IO 线程。
    // This world has no save directory; only the player save goes through the IO thread.
    assert_eq!(marks(&mut server, last.id).0, 9);
    let global = &server.world.master.global;
    assert_eq!(global.player_with_uuid(uuid), Some(last.id));
}

/// 世界线程只拍快照，编码在别的线程上做：写出的字节和当场编的一样，快照之后的改动不会混
/// 进去。
///
/// The world thread only takes a snapshot and another thread encodes it: the bytes are those of
/// encoding on the spot, and later changes do not leak in.
#[test]
fn files_encoded_on_another_thread_match_the_moment_of_the_snapshot() {
    let mut server = Harness::new(2);
    let client = server.join_and_settle("Kitten");
    set_marks(&mut server, client.id, 7, true);
    let recipes: Vec<String> = crate::recipe_book::learnable()
        .take(40)
        .map(|recipe| recipe.id.to_owned())
        .collect();
    crate::recipe_book::award_by_key(server.region(), client.id, &recipes);
    let player = player(&mut server, client.id);
    let now = [
        encode_player_data(&runtime_player_data(player)).unwrap(),
        player.item_use_stats.counter.to_json().into_bytes(),
        crate::advancements::file_later(player)().into_bytes(),
    ];
    let files = player_files_of(player, None, Vec::new());

    player.item_use_stats.counter.set(MINED, 100);
    player.experience.level = 100;
    let tree = AdvancementTree::global();
    let index = tree.index("minecraft:story/mine_stone").unwrap();
    let criterion = &tree.nodes[index].advancement.criteria[0].0;
    assert!(player.advancements.revoke(tree, index, criterion));

    let files = std::thread::Builder::new()
        .name("bamboo-encode-test".to_owned())
        .spawn(move || files.map(|(_, bytes)| bytes.get().unwrap().to_vec()))
        .unwrap()
        .join()
        .unwrap();
    assert!(files == now);
    assert!(!marks(&mut server, client.id).2, "撤掉的只是现在的");
}

/// 连接任务解析存档、别的线程编码存档，用的都是这个世界的启动表：数据包里才有的旗帜图案不会丢。
///
/// The connection task reads the save and another thread encodes it with this world's startup
/// registries: a banner pattern that only a data pack defines survives both.
#[test]
fn items_are_read_and_encoded_off_the_world_thread_with_the_registries_of_the_world() {
    use mc_bamboo_data::{
        WorldData,
        keyed::{BANNER_PATTERN, KeyedData, KeyedTable},
        world_data::Shared,
        world_registries::{WorldRegistries, WorldTables},
    };
    use mc_bamboo_nbt::Tag;

    let tmp = D6TempDir::new("rejoin-registries");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let uuid = Uuid::from_u128(0x7e03);
    let text = |value: &str| Tag::String(value.to_owned());
    let compound = |entries: Vec<(&str, Tag)>| {
        Tag::Compound(
            entries
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        )
    };
    let layer = compound(vec![
        ("pattern", text("probe:zigzag")),
        ("color", text("red")),
    ]);
    let banner = compound(vec![
        ("Slot", Tag::Byte(0)),
        ("id", text("minecraft:white_banner")),
        ("count", Tag::Int(1)),
        (
            "components",
            compound(vec![("minecraft:banner_patterns", Tag::List(vec![layer]))]),
        ),
    ]);
    let Tag::Compound(mut root) = PlayerData::default().encode() else {
        panic!("根是复合标签");
    };
    root.retain(|(key, _)| key != "Inventory");
    root.push(("Inventory".to_owned(), Tag::List(vec![banner])));
    let bytes =
        mc_bamboo_nbt::write_compressed("", &Tag::Compound(root), mc_bamboo_nbt::Compression::Gzip)
            .unwrap();
    let path = dir.player_dat(&player_uuid_string(uuid.as_bytes()));
    std::fs::write(&path, bytes).unwrap();

    let tables = WorldTables {
        keyed: vec![KeyedTable::new(
            BANNER_PATTERN,
            vec!["probe:zigzag".into()],
            KeyedData::Keys,
        )],
        ..Default::default()
    };
    let world = WorldData {
        registries: WorldRegistries::new(&tables).unwrap().map(Into::into),
        ..Default::default()
    };
    let read = |world: &Shared| {
        let saves = PlayerSaves::load(&tmp.0, uuid.as_bytes(), world, &Default::default());
        saves.data.expect("读得出来")
    };
    let core = read(&Shared::default());
    assert_eq!(core.inventory.len(), 0, "核心表里没有这个图案");
    let world = Shared::new(world);
    let data = read(&world);
    assert_eq!(data.inventory.len(), 1);

    let file = {
        let _bound = world.bind();
        FileBytes::encoded_later(move || encode_player_data(&data))
    };
    let bytes = std::thread::Builder::new()
        .name("bamboo-encode-test".to_owned())
        .spawn(move || file.get().unwrap().to_vec())
        .unwrap()
        .join()
        .unwrap();
    std::fs::write(&path, bytes).unwrap();
    assert_eq!(read(&world).inventory.len(), 1);
}
