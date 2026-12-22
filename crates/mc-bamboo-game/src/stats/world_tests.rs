//! 统计在整个世界里的行为：存档、进服和每个记统计的调用点。
//!
//! Statistics inside a whole world: saving, joining and every call site that awards one.

use mc_bamboo_data::registries::{custom_stat, stat_type};
use uuid::Uuid;

use super::*;
use crate::world::tests::{Client, D6TempDir, Harness};

fn stat_of(server: &mut Harness, client: &Client, stat: Stat) -> i32 {
    server.region().players[&client.id]
        .item_use_stats
        .counter
        .get(stat)
}

fn custom_of(server: &mut Harness, client: &Client, id: i32) -> i32 {
    stat_of(server, client, Stat::custom(id))
}

/// 官方 `ServerPlayer.doTick`：`PLAY_TIME` 和 `TOTAL_WORLD_TIME` 每刻加 1，活着才加
/// `TIME_SINCE_DEATH`，没睡觉才加 `TIME_SINCE_REST`，没按潜行键不加 `sneak_time`。
///
/// Official `ServerPlayer.doTick`: `PLAY_TIME` and `TOTAL_WORLD_TIME` gain 1 every tick,
/// `TIME_SINCE_DEATH` only while alive, `TIME_SINCE_REST` only while awake, and
/// `sneak_time` not without the sneak key.
#[test]
fn the_tick_timers_are_stored_without_any_objective() {
    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    let before = custom_of(&mut server, &client, custom_stat::PLAY_TIME);
    for _ in 0..5 {
        server.tick();
    }
    for stat in [
        custom_stat::PLAY_TIME,
        custom_stat::TOTAL_WORLD_TIME,
        custom_stat::TIME_SINCE_DEATH,
        custom_stat::TIME_SINCE_REST,
    ] {
        assert_eq!(custom_of(&mut server, &client, stat), before + 5);
    }
    assert_eq!(custom_of(&mut server, &client, custom_stat::SNEAK_TIME), 0);
    server
        .region()
        .players
        .get_mut(&client.id)
        .unwrap()
        .sync
        .shift_key_down = true;
    server.tick();
    assert_eq!(custom_of(&mut server, &client, custom_stat::SNEAK_TIME), 1);
}

/// 官方 `PlayerList.remove`：先 `awardStat(LEAVE_GAME)` 再存盘，文件在
/// `players/stats/<uuid>.json`。重进时读回来，`markAllDirty` 之后第一次请求全部发出。
///
/// Official `PlayerList.remove`: `awardStat(LEAVE_GAME)` and then the save, into
/// `players/stats/<uuid>.json`. A rejoin reads it back and, after `markAllDirty`, the
/// first request sends everything.
#[test]
fn leaving_saves_the_file_and_rejoining_restores_and_resends_it() {
    let tmp = D6TempDir::new("stats");
    let uuid = Uuid::from_u128(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef);
    let mut server = Harness::new(8);
    server.world.master.world_dir = Some(tmp.0.clone());
    let first = server.join_uuid("Kitten", uuid);
    server.tick();
    crate::item_use_stats::award_stat(server.region(), first.id, Stat::new(StatKind::Mined, 1), 3);
    server.leave(&first);
    server.tick();

    let text = crate::save_session::load_player_stats(&tmp.0, uuid.as_bytes())
        .expect("the stats file is written on leave");
    let saved = StatsCounter::parse(&text);
    assert_eq!(saved.get(Stat::custom(custom_stat::LEAVE_GAME)), 1);
    assert_eq!(saved.get(Stat::new(StatKind::Mined, 1)), 3);
    assert!(saved.get(Stat::custom(custom_stat::PLAY_TIME)) > 0);
    assert!(text.ends_with(&format!(
        "\"DataVersion\": {}\n}}",
        mc_bamboo_data::version::DATA_VERSION
    )));

    let again = server.join_uuid_with_files("Kitten", uuid, None, Some(text));
    server.tick();
    assert_eq!(
        stat_of(&mut server, &again, Stat::new(StatKind::Mined, 1)),
        3
    );
    again.take_frames();
    server.request(
        &again,
        mc_bamboo_protocol::packet::play::PlayRequest::ClientCommand {
            action: mc_bamboo_protocol::packet::play::ClientCommandKind::RequestStats,
        },
    );
    server.tick();
    let frames = again.take_frames();
    let sent = crate::world::tests::award_stats_entries(
        crate::world::tests::frames_with_id(
            &frames,
            mc_bamboo_data::packets::play::clientbound::AWARD_STATS,
        )[0],
    );
    assert!(sent.contains(&(stat_type::MINED, 1, 3)), "{sent:?}");
    assert!(
        sent.contains(&(stat_type::CUSTOM, custom_stat::LEAVE_GAME, 1)),
        "{sent:?}"
    );
}

/// 接了磁盘时统计和进度 JSON 交给 IO 线程写：世界线程不等它落盘，但在落盘之前
/// 重进的玩家读的是世界线程手里那份文本，不是盘上的旧文件；写完之后内存里就不留了。
///
/// With a disk attached the statistics and advancements JSON go to the IO thread:
/// the world thread does not wait for them, a rejoin before they land reads the text
/// it still holds instead of the stale file, and nothing is kept once they are written.
#[test]
fn the_io_thread_writes_the_json_and_a_rejoin_beats_the_disk() {
    use mc_bamboo_storage::world_dir::PlayerTextFile;

    let tmp = D6TempDir::new("stats-io");
    let uuid = Uuid::from_u128(0xfeed);
    let uuid_text = mc_bamboo_storage::world_dir::player_uuid_string(uuid.as_bytes());
    // 齐步驱动：离开在同一刻里就存档，不用等岛的线程，这样按住 IO 线程的那段窗口
    // 完全由测试控制。
    // The lockstep drive saves a leave within the same tick, so the window with the
    // IO thread held is entirely under the test's control.
    let mut server = Harness::new_loaded_with_save_threads_and_drive(
        2,
        &tmp.0,
        0,
        crate::island::IslandDrive::Lockstep,
    );
    let first = server.join_uuid("Kitten", uuid);
    server.tick();
    crate::item_use_stats::award_stat(server.region(), first.id, Stat::new(StatKind::Mined, 1), 7);
    let tree = mc_bamboo_advancements::AdvancementTree::global();
    let root = tree
        .index("minecraft:story/root")
        .expect("in the core tree");
    let criterion = &tree.nodes[root].advancement.criteria[0].0;
    let awarded = |server: &mut Harness, client: &Client| {
        server.region().players[&client.id]
            .advancements
            .progress
            .get(&root)
            .is_some_and(|progress| progress.is_criterion_done(criterion))
    };
    let player = server.region().players.get_mut(&first.id).unwrap();
    assert!(player.advancements.award(tree, root, criterion));
    // 离开时的两份写都排进 IO 队列，世界线程不等。
    let (ready, resume) = server
        .world
        .master
        .host
        .io()
        .expect("接了磁盘")
        .pause_for_test();
    ready.recv().unwrap();
    server.leave(&first);
    // IO 线程停着的这几刻不走 `Harness::tick` 开头的 `flush_io`（那会一直等到超时）。
    // While the IO thread is paused, skip the `flush_io` that `Harness::tick` starts
    // with: it would wait for its timeout.
    // 离开要先经过岛那一趟才存档，推到世界线程把文本交给 IO 为止（IO 停着，交出去的
    // 那份不会被回执清掉）。
    // A leave is saved after the island's own pass, so tick until the world thread
    // has handed the text over (the IO thread is paused, so no ack clears it).
    let held = (0..40)
        .find_map(|_| {
            server.tick_without_waiting_for_io();
            server
                .world
                .master
                .host
                .pending_player_text(&uuid_text, PlayerTextFile::Stats)
                .map(str::to_owned)
        })
        .expect("还没落盘的统计留在世界线程手里");
    assert_eq!(
        StatsCounter::parse(&held).get(Stat::new(StatKind::Mined, 1)),
        7
    );
    assert!(
        server
            .world
            .master
            .host
            .pending_player_text(&uuid_text, PlayerTextFile::Advancements)
            .is_some()
    );
    assert_eq!(
        crate::save_session::load_player_stats(&tmp.0, uuid.as_bytes()),
        None,
        "IO 线程停着，盘上还没有"
    );
    // 这时重进：连接层读不到文件（盘上没有），走世界线程手里那份。
    let again = server.join_uuid("Kitten", uuid);
    server.tick_without_waiting_for_io();
    assert_eq!(
        stat_of(&mut server, &again, Stat::new(StatKind::Mined, 1)),
        7
    );
    assert!(awarded(&mut server, &again), "进度也是");
    resume.send(()).unwrap();
    server.world.master.host.flush_io();
    let text =
        crate::save_session::load_player_stats(&tmp.0, uuid.as_bytes()).expect("IO 线程放行后落盘");
    assert_eq!(
        StatsCounter::parse(&text).get(Stat::new(StatKind::Mined, 1)),
        7
    );
    let saved = crate::save_session::load_player_advancements(&tmp.0, uuid.as_bytes())
        .expect("IO 线程放行后落盘");
    assert!(saved.progress["minecraft:story/root"].is_criterion_done(criterion));
    server.tick();
    assert_eq!(
        server
            .world
            .master
            .host
            .pending_player_text(&uuid_text, PlayerTextFile::Stats),
        None,
        "收到写完回执就不再留内存副本"
    );
    server.shut_down();
}

/// 自动保存和 `save-all` 走 `save_all_players`，在线玩家的统计也写盘。
///
/// Autosave and `save-all` go through `save_all_players`, which writes online players'
/// statistics too.
#[test]
fn saving_all_players_writes_online_statistics() {
    let tmp = D6TempDir::new("stats-all");
    let uuid = Uuid::from_u128(77);
    let mut server = Harness::new(8);
    server.world.master.world_dir = Some(tmp.0.clone());
    let client = server.join_uuid("Kitten", uuid);
    server.tick();
    server.world.save_all_players();
    let text = crate::save_session::load_player_stats(&tmp.0, uuid.as_bytes())
        .expect("the stats file is written by a full save");
    let saved = StatsCounter::parse(&text);
    assert_eq!(saved.get(Stat::custom(custom_stat::LEAVE_GAME)), 0);
    assert_eq!(
        saved.get(Stat::custom(custom_stat::PLAY_TIME)),
        custom_of(&mut server, &client, custom_stat::PLAY_TIME)
    );
}

fn settled_survival() -> (Harness, Client) {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    server
        .region()
        .players
        .get_mut(&client.id)
        .unwrap()
        .game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
    client.take_frames();
    (server, client)
}

/// `ServerPlayer.checkMovementStatistics`：站在地上走半格记 50 厘米 `walk_one_cm`。
///
/// `ServerPlayer.checkMovementStatistics`: half a block on the ground is 50 cm of
/// `walk_one_cm`.
#[test]
fn walking_on_the_ground_counts_centimetres() {
    let (mut server, client) = settled_survival();
    let start = server.player(&client).position();
    server.move_to_position(&client, start.add(mc_bamboo_core::Vec3::new(0.5, 0.0, 0.0)));
    server.tick();
    assert_eq!(
        custom_of(&mut server, &client, custom_stat::WALK_ONE_CM),
        50
    );
    assert_eq!(
        custom_of(&mut server, &client, custom_stat::SPRINT_ONE_CM),
        0
    );
}

/// `ServerPlayer.jumpFromGround`：每跳一次 `jump` 加 1。
///
/// `ServerPlayer.jumpFromGround`: every jump adds 1 to `jump`.
#[test]
fn jumping_from_the_ground_counts_a_jump() {
    let (mut server, client) = settled_survival();
    let player = server.region().players.get_mut(&client.id).unwrap();
    crate::player_move::jump_from_ground(player);
    crate::player_move::jump_from_ground(player);
    assert_eq!(custom_of(&mut server, &client, custom_stat::JUMP), 2);
}

/// `ServerPlayer.drop(stack, true, ...)`：按 Ctrl+Q 丢一整堆，`dropped` 记这一堆的个数，
/// `drop` 记一次。
///
/// `ServerPlayer.drop(stack, true, ...)`: Ctrl+Q throws the whole stack; `dropped` gains
/// the stack count and `drop` gains one.
#[test]
fn throwing_the_held_stack_counts_dropped_items_and_one_drop() {
    use mc_bamboo_protocol::packet::play::{PlayRequest, PlayerActionKind};

    let (mut server, client) = settled_survival();
    let stone = mc_bamboo_data::items::STONE;
    server
        .region()
        .players
        .get_mut(&client.id)
        .unwrap()
        .inventory
        .slots[36] = mc_bamboo_protocol::item::ItemStack::new(stone, 5);
    server.request(
        &client,
        PlayRequest::PlayerAction {
            action: PlayerActionKind::DropAllItems,
            pos: mc_bamboo_core::BlockPos::new(0, 0, 0),
            face: mc_bamboo_core::Direction::Down,
            sequence: 0,
        },
    );
    server.tick();
    assert_eq!(
        stat_of(&mut server, &client, Stat::new(StatKind::Dropped, stone)),
        5
    );
    assert_eq!(custom_of(&mut server, &client, custom_stat::DROP), 1);
}

/// `ItemEntity.playerTouch`：捡起地上的一堆，`picked_up` 记这一堆的个数。
///
/// `ItemEntity.playerTouch`: picking a stack up adds its count to `picked_up`.
#[test]
fn picking_an_item_up_counts_the_stack() {
    let (mut server, client) = settled_survival();
    let stone = mc_bamboo_data::items::STONE;
    let position = server.player(&client).position();
    server.spawn_entity(mc_bamboo_blocks::entity::Entity::ground_item(
        position,
        mc_bamboo_protocol::item::ItemStack::new(stone, 7),
    ));
    for _ in 0..60 {
        server.tick();
    }
    assert_eq!(
        stat_of(&mut server, &client, Stat::new(StatKind::PickedUp, stone)),
        7
    );
}

/// `Block.playerDestroy`：生存模式挖掉一个方块，`mined` 按方块记 1；创造模式不走
/// `playerDestroy`，不记。
///
/// `Block.playerDestroy`: a survival player breaking a block adds 1 to `mined` for that
/// block; creative mode never reaches `playerDestroy` and adds nothing.
#[test]
fn breaking_a_block_in_survival_counts_it_as_mined() {
    use mc_bamboo_protocol::packet::play::{GameMode, PlayRequest, PlayerActionKind};

    let (mut server, client) = settled_survival();
    let dandelion = mc_bamboo_data::block_by_name("minecraft:dandelion").unwrap();
    let block = mc_bamboo_data::block_id_of_state(dandelion.first_state).unwrap() as i32;
    let feet = mc_bamboo_core::BlockPos::containing(server.player(&client).position());
    let pos = mc_bamboo_core::BlockPos::new(feet.x + 1, feet.y, feet.z);
    let dig = |server: &mut Harness, sequence: i32| {
        server.set_block(pos, dandelion.first_state);
        server.request(
            &client,
            PlayRequest::PlayerAction {
                action: PlayerActionKind::StartDestroyBlock,
                pos,
                face: mc_bamboo_core::Direction::Up,
                sequence,
            },
        );
        server.tick();
    };
    dig(&mut server, 1);
    assert_eq!(
        stat_of(&mut server, &client, Stat::new(StatKind::Mined, block)),
        1
    );
    server
        .region()
        .players
        .get_mut(&client.id)
        .unwrap()
        .game_mode = GameMode::Creative;
    dig(&mut server, 2);
    assert_eq!(
        stat_of(&mut server, &client, Stat::new(StatKind::Mined, block)),
        1
    );
}

/// 只剩最后一点耐久的物品。
///
/// A stack on its last durability point.
fn almost_broken(item: i32) -> mc_bamboo_protocol::item::ItemStack {
    use mc_bamboo_data::registries::data_component_type as kinds;
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry, defaults};

    let Some(ComponentValue::MaxDamage(max)) = defaults::of_item(item).get(kinds::MAX_DAMAGE)
    else {
        panic!("{item} should have max_damage");
    };
    let mut patch = ComponentPatch::new();
    patch.put(
        kinds::DAMAGE,
        PatchEntry::Set(ComponentValue::Damage(max - 1)),
    );
    let (added, removed) = patch.to_opaque();
    mc_bamboo_protocol::item::ItemStack {
        item,
        count: 1,
        bundle_selected: None,
        added,
        removed,
    }
}

/// `ItemStack.mineBlock` 给带 `TOOL` 组件的剪刀记 `used`，耐久用完时
/// `onEquippedItemBroken` 记 `broken`。
///
/// `ItemStack.mineBlock` awards `used` for shears (they have the `TOOL` component), and
/// running out of durability awards `broken` through `onEquippedItemBroken`.
#[test]
fn shears_breaking_on_grass_count_used_and_broken() {
    use mc_bamboo_protocol::packet::play::{PlayRequest, PlayerActionKind};

    let (mut server, client) = settled_survival();
    let shears = mc_bamboo_data::items::SHEARS;
    {
        let player = server.region().players.get_mut(&client.id).unwrap();
        let slot = player.inventory.hand_slot(mc_bamboo_core::Hand::Main);
        player.inventory.slots[slot] = almost_broken(shears);
    }
    let feet = mc_bamboo_core::BlockPos::containing(server.player(&client).position());
    let pos = mc_bamboo_core::BlockPos::new(feet.x + 1, feet.y, feet.z);
    server.set_block(pos, mc_bamboo_data::blocks::SHORT_GRASS);
    server.request(
        &client,
        PlayRequest::PlayerAction {
            action: PlayerActionKind::StartDestroyBlock,
            pos,
            face: mc_bamboo_core::Direction::Up,
            sequence: 1,
        },
    );
    server.tick();
    assert_eq!(
        stat_of(&mut server, &client, Stat::new(StatKind::Broken, shears)),
        1
    );
    assert_eq!(
        stat_of(&mut server, &client, Stat::new(StatKind::Used, shears)),
        1
    );
}

/// 2×2 合成格取结果，`crafted` 记到玩家身上。
///
/// Taking the result of the 2×2 grid awards `crafted` to the player.
#[test]
fn crafting_in_the_inventory_counts_crafted_planks() {
    use mc_bamboo_protocol::packet::play::{ContainerInput, PlayRequest};

    use mc_bamboo_data::items::{OAK_LOG, OAK_PLANKS};
    use mc_bamboo_protocol::item::ItemStack;

    let (mut server, client) = settled_survival();
    let slots = &mut server
        .region()
        .players
        .get_mut(&client.id)
        .unwrap()
        .inventory
        .slots;
    // 结果格是 `slotsChanged` 算出来的，直接写格子时一起写上。
    // The result slot comes from `slotsChanged`; writing slots directly sets it too.
    slots[0] = ItemStack::new(OAK_PLANKS, 4);
    slots[1] = ItemStack::new(OAK_LOG, 1);
    server.request(
        &client,
        PlayRequest::ContainerClick {
            container_id: 0,
            state_id: 0,
            slot: 0,
            button: 0,
            input: ContainerInput::Pickup,
            changed_slots: std::collections::BTreeMap::new(),
            carried: mc_bamboo_protocol::packet::play::HashedStack::Empty,
        },
    );
    server.tick();
    assert_eq!(
        stat_of(
            &mut server,
            &client,
            Stat::new(StatKind::Crafted, mc_bamboo_data::items::OAK_PLANKS)
        ),
        4
    );
}

/// 右键放下一个方块：`BlockItem.useOn` 成功，`ItemStack.useOn` 给石头记一次 `used`。
/// 对着空气用石头不走 `useOn`，不记。
///
/// Placing a block: `BlockItem.useOn` succeeds and `ItemStack.useOn` awards one `used`
/// for stone. Using stone in the air never reaches `useOn` and awards nothing.
#[test]
fn placing_a_block_counts_the_item_as_used() {
    use mc_bamboo_core::{Direction, Hand};
    use mc_bamboo_protocol::packet::play::PlayRequest;

    let (mut server, client) = settled_survival();
    let stone = mc_bamboo_data::items::STONE;
    {
        let player = server.region().players.get_mut(&client.id).unwrap();
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] = mc_bamboo_protocol::item::ItemStack::new(stone, 4);
    }
    let feet = mc_bamboo_core::BlockPos::containing(server.player(&client).position());
    let below = mc_bamboo_core::BlockPos::new(feet.x + 2, feet.y - 1, feet.z);
    server.request(
        &client,
        PlayRequest::UseItem {
            hand: Hand::Main,
            sequence: 1,
            yaw: 0.0,
            pitch: 0.0,
        },
    );
    server.tick();
    assert_eq!(
        stat_of(&mut server, &client, Stat::new(StatKind::Used, stone)),
        0
    );
    server.request(
        &client,
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos: below,
            face: Direction::Up,
            cursor: (0.5, 1.0, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 2,
        },
    );
    server.tick();
    assert_eq!(
        server.region().chunks.block(below.above()),
        Some(mc_bamboo_data::blocks::STONE)
    );
    assert_eq!(
        stat_of(&mut server, &client, Stat::new(StatKind::Used, stone)),
        1
    );
}

/// 空手右键工作台：官方 `CraftingTableBlock.useWithoutItem` 里
/// `awardStat(Stats.INTERACT_WITH_CRAFTING_TABLE)`，只记这一项，不记音符盒的 `PLAY`。
///
/// Empty-hand right click on a crafting table: vanilla's
/// `CraftingTableBlock.useWithoutItem` calls
/// `awardStat(Stats.INTERACT_WITH_CRAFTING_TABLE)`, and only that stat (not the
/// note block's `PLAY_NOTEBLOCK`).
#[test]
fn using_a_crafting_table_awards_its_interaction_stat() {
    use mc_bamboo_core::{Direction, Hand};
    use mc_bamboo_protocol::packet::play::PlayRequest;

    let (mut server, client) = settled_survival();
    let feet = mc_bamboo_core::BlockPos::containing(server.player(&client).position());
    let pos = mc_bamboo_core::BlockPos::new(feet.x + 2, feet.y - 1, feet.z);
    server.set_block(pos, mc_bamboo_data::blocks::CRAFTING_TABLE);
    server.request(
        &client,
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos,
            face: Direction::Up,
            cursor: (0.5, 1.0, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 1,
        },
    );
    server.tick();
    assert_eq!(
        custom_of(
            &mut server,
            &client,
            custom_stat::INTERACT_WITH_CRAFTING_TABLE
        ),
        1
    );
    assert_eq!(
        custom_of(&mut server, &client, custom_stat::PLAY_NOTEBLOCK),
        0
    );
}

/// 放置容器方块后玩家脚边那格。上方是空气，官方守卫通过。
///
/// The block beside the player's feet where a container is placed; the space
/// above is air, so the vanilla guard passes.
fn container_pos(server: &Harness, client: &Client) -> mc_bamboo_core::BlockPos {
    let feet = mc_bamboo_core::BlockPos::containing(server.player(client).position());
    mc_bamboo_core::BlockPos::new(feet.x + 2, feet.y - 1, feet.z)
}

/// 空手右键 `pos`。
///
/// Empty-hand right click on `pos`.
fn right_click(server: &mut Harness, client: &Client, pos: mc_bamboo_core::BlockPos) {
    use mc_bamboo_core::{Direction, Hand};
    use mc_bamboo_protocol::packet::play::PlayRequest;

    server.request(
        client,
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos,
            face: Direction::Up,
            cursor: (0.5, 1.0, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 1,
        },
    );
    server.tick();
}

/// 官方各容器 `useWithoutItem` 里的 `awardStat`：每种容器只记自己那一条。
/// 陷阱箱覆盖成 `TRIGGER_TRAPPED_CHEST`、铜箱仍是 `OPEN_CHEST`、投掷器记
/// `INSPECT_DROPPER`。
///
/// Vanilla's `awardStat` in each container's `useWithoutItem`: every container
/// awards only its own stat. A trapped chest overrides to
/// `TRIGGER_TRAPPED_CHEST`, a copper chest still uses `OPEN_CHEST`, and a
/// dropper uses `INSPECT_DROPPER`.
#[test]
fn each_container_awards_its_official_stat() {
    use mc_bamboo_data::blocks;

    let cases = [
        (blocks::CHEST, custom_stat::OPEN_CHEST),
        (blocks::TRAPPED_CHEST, custom_stat::TRIGGER_TRAPPED_CHEST),
        (blocks::COPPER_CHEST, custom_stat::OPEN_CHEST),
        (blocks::BARREL, custom_stat::OPEN_BARREL),
        (blocks::ENDER_CHEST, custom_stat::OPEN_ENDERCHEST),
        (blocks::SHULKER_BOX, custom_stat::OPEN_SHULKER_BOX),
        (blocks::HOPPER, custom_stat::INSPECT_HOPPER),
        (blocks::DISPENSER, custom_stat::INSPECT_DISPENSER),
        (blocks::DROPPER, custom_stat::INSPECT_DROPPER),
    ];
    for (state, stat) in cases {
        let (mut server, client) = settled_survival();
        let pos = container_pos(&server, &client);
        server.set_block(pos, state);
        right_click(&mut server, &client, pos);
        assert_eq!(
            custom_of(&mut server, &client, stat),
            1,
            "state {state} should award {stat}"
        );
    }
}

/// 官方旁观者走 `ServerPlayerGameMode.useItemOn` 的 `getMenuProvider` 分支，
/// 打开菜单但不记统计。
///
/// Vanilla spectators take `ServerPlayerGameMode.useItemOn`'s `getMenuProvider`
/// branch: they open the menu but award no stat.
#[test]
fn a_spectator_opening_a_container_awards_nothing() {
    use mc_bamboo_protocol::packet::play::GameMode;

    let (mut server, client) = settled_survival();
    server
        .region()
        .players
        .get_mut(&client.id)
        .unwrap()
        .game_mode = GameMode::Spectator;
    let pos = container_pos(&server, &client);
    server.set_block(pos, mc_bamboo_data::blocks::CHEST);
    right_click(&mut server, &client, pos);
    assert_eq!(custom_of(&mut server, &client, custom_stat::OPEN_CHEST), 0);
}

/// 官方 `ChestBlock.getMenuProvider` 在上方被红石导体压住时返回 `null`，
/// 连 `openMenu` 都走不到，自然不记统计。
///
/// Vanilla `ChestBlock.getMenuProvider` returns `null` when a redstone
/// conductor sits above, so `openMenu` is never reached and no stat is awarded.
#[test]
fn a_blocked_chest_awards_nothing() {
    use mc_bamboo_data::blocks;

    let (mut server, client) = settled_survival();
    let pos = container_pos(&server, &client);
    server.set_block(pos, blocks::CHEST);
    server.set_block(pos.above(), blocks::STONE);
    right_click(&mut server, &client, pos);
    assert_eq!(custom_of(&mut server, &client, custom_stat::OPEN_CHEST), 0);
}

/// 官方锁在 `createMenu` → `canOpen` 里查，`awardStat` 紧跟 `openMenu` 无条件
/// 执行：锁住的箱子菜单打不开，但 `OPEN_CHEST` 照记。接线必须在锁检查之前。
///
/// Vanilla's lock is checked in `createMenu` → `canOpen`, while `awardStat`
/// runs unconditionally right after `openMenu`: a locked chest opens no menu yet
/// still awards `OPEN_CHEST`. The hook must sit before the lock check.
#[test]
fn a_locked_chest_still_awards_open_chest() {
    use mc_bamboo_data::{blocks, registries::data_component_type as kinds};
    use mc_bamboo_nbt::Tag;
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};

    let (mut server, client) = settled_survival();
    let pos = container_pos(&server, &client);
    server.set_block(pos, blocks::CHEST);
    let mut patch = ComponentPatch::new();
    patch.put(
        kinds::LOCK,
        PatchEntry::Set(ComponentValue::Lock(Tag::Compound(vec![(
            "items".to_owned(),
            Tag::String("minecraft:tripwire_hook".to_owned()),
        )]))),
    );
    server.region().block_items.insert(pos, patch);
    right_click(&mut server, &client, pos);
    assert_eq!(custom_of(&mut server, &client, custom_stat::OPEN_CHEST), 1);
}

#[test]
fn harvesting_honey_counts_the_original_held_item_only_on_success() {
    use mc_bamboo_blocks::{BlockState, state};
    use mc_bamboo_data::{blocks, items};
    use mc_bamboo_protocol::item::ItemStack;

    let (mut server, client) = settled_survival();
    let pos = container_pos(&server, &client);
    for (block, item) in [
        (blocks::BEE_NEST, items::GLASS_BOTTLE),
        (blocks::BEEHIVE, items::SHEARS),
    ] {
        let stat = Stat::new(StatKind::Used, item);
        for (level, expected) in [(4, 0), (5, 1)] {
            server.set_block(pos, BlockState(block).with(state::LEVEL_HONEY, level).0);
            let player = server.region().players.get_mut(&client.id).unwrap();
            let slot = player.inventory.hand_slot(mc_bamboo_core::Hand::Main);
            player.inventory.slots[slot] = ItemStack::new(item, 1);
            right_click(&mut server, &client, pos);
            assert_eq!(stat_of(&mut server, &client, stat), expected);
        }
    }
}

/// `CauldronInteractions.emptyBucket`：水桶倒进空锅记 `fill_cauldron` 和一次
/// `used:water_bucket`；再用空桶舀起来走 `fillBucket`，记 `use_cauldron` 和 `used:bucket`。
///
/// `CauldronInteractions.emptyBucket`: pouring a water bucket into an empty cauldron
/// awards `fill_cauldron` and one `used:water_bucket`; scooping it back with an empty
/// bucket goes through `fillBucket` and awards `use_cauldron` and `used:bucket`.
#[test]
fn filling_and_emptying_a_cauldron_awards_its_stats() {
    use mc_bamboo_data::items::{BUCKET, WATER_BUCKET};

    let (mut server, client) = settled_survival();
    let pos = container_pos(&server, &client);
    server.set_block(pos, mc_bamboo_data::blocks::CAULDRON);
    let hold = |server: &mut Harness, item: i32| {
        let player = server.region().players.get_mut(&client.id).unwrap();
        let slot = player.inventory.hand_slot(mc_bamboo_core::Hand::Main);
        player.inventory.slots[slot] = mc_bamboo_protocol::item::ItemStack::new(item, 1);
    };
    hold(&mut server, WATER_BUCKET);
    right_click(&mut server, &client, pos);
    assert_eq!(
        custom_of(&mut server, &client, custom_stat::FILL_CAULDRON),
        1
    );
    assert_eq!(
        stat_of(
            &mut server,
            &client,
            Stat::new(StatKind::Used, WATER_BUCKET)
        ),
        1
    );
    hold(&mut server, BUCKET);
    right_click(&mut server, &client, pos);
    assert_eq!(
        custom_of(&mut server, &client, custom_stat::USE_CAULDRON),
        1
    );
    assert_eq!(
        stat_of(&mut server, &client, Stat::new(StatKind::Used, BUCKET)),
        1
    );
}

/// `FlowerPotBlock.useItemOn`：拿着虞美人右键空花盆，记 `pot_flower`；不是物品的
/// `useOn`，所以虞美人不记 `used`。
///
/// `FlowerPotBlock.useItemOn`: right-clicking an empty pot with a poppy awards
/// `pot_flower`; it is not the item's `useOn`, so the poppy gains no `used`.
#[test]
fn potting_a_flower_awards_pot_flower() {
    let (mut server, client) = settled_survival();
    let pos = container_pos(&server, &client);
    server.set_block(pos, mc_bamboo_data::blocks::FLOWER_POT);
    let poppy = mc_bamboo_data::items::POPPY;
    {
        let player = server.region().players.get_mut(&client.id).unwrap();
        let slot = player.inventory.hand_slot(mc_bamboo_core::Hand::Main);
        player.inventory.slots[slot] = mc_bamboo_protocol::item::ItemStack::new(poppy, 1);
    }
    right_click(&mut server, &client, pos);
    assert_eq!(
        server.region().chunks.block(pos),
        Some(mc_bamboo_data::blocks::POTTED_POPPY)
    );
    assert_eq!(custom_of(&mut server, &client, custom_stat::POT_FLOWER), 1);
    assert_eq!(
        stat_of(&mut server, &client, Stat::new(StatKind::Used, poppy)),
        0
    );
}
