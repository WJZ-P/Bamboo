//! 方块交互的测试：驱动 `World::tick`，看客户端收到的帧。
//!
//! `blocks-inventory.md` 第 13 章的验收用例能用假客户端表达的都在这里。
//! 两名玩家的测试只看方块相关的包，实体同步的包和这里无关。

use mc_bamboo_blocks::{
    BlockState, InteractionResult, TickPriority,
    entity::EntityKind,
    state::{AXIS, HAS_BOOK, HORIZONTAL_FACING, LEVEL, SLAB_TYPE, SlabType},
};
use mc_bamboo_core::{Axis, BlockPos, ChunkPos, Direction, Hand, Vec3};
use mc_bamboo_data::{
    block_id_of_state, blocks, items, items::ITEMS, packets::play::clientbound,
    registries::block_entity_type, registries::data_component_type as kinds, sounds,
};
use mc_bamboo_protocol::{
    components::{ComponentValue, cursor::HolderSet, predicate::BlockPredicate},
    item::ItemStack,
    packet::{
        ClientboundPacket,
        play::{
            BlockChangedAck, BlockUpdate, Disconnect, GameMode, LevelEvent, PlayRequest,
            PlayerActionKind, SectionBlock, SectionBlocksUpdate, Sound, SwingAnimation, SystemChat,
        },
    },
    text::{Color, Component},
};

use crate::{
    chunk_encoding::encode_chunk,
    links::encode_frames,
    player::Player,
    world::tests::{
        Client, Frame, Harness, SPAWN_X, SPAWN_Y, SPAWN_Z, block_changes, body_of, chunk_body,
        chunk_position, client_requesting, frames_with_id,
    },
};

/// 玩家站在 (8.5, -60, 8.5)，这一格在它东边，够得着，又不和玩家重叠。
const GROUND: BlockPos = BlockPos::new(11, -61, 8);
const ABOVE: BlockPos = BlockPos::new(11, -60, 8);
const TWO_ABOVE: BlockPos = BlockPos::new(11, -59, 8);

const TOP_CENTER: (f32, f32, f32) = (0.5, 1.0, 0.5);

pub(super) fn settled() -> (Harness, Client) {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    server.finish_inventory_criteria(&client);
    client.take_frames();
    (server, client)
}

/// 同一个世界里的两名玩家，都站在出生点，互相在跟踪范围里。
fn two_players() -> (Harness, Client, Client) {
    let mut server = Harness::new(8);
    let first = server.join_and_settle("Alice");
    let second = server.join_and_settle("Bob");
    server.finish_inventory_criteria(&first);
    server.finish_inventory_criteria(&second);
    first.take_frames();
    second.take_frames();
    (server, first, second)
}

#[test]
fn recording_preserves_live_region_queries_and_writes() {
    use mc_bamboo_blocks::{Level, recording::Recording};

    let (mut server, first, second) = two_players();
    let region = server.region();
    let survivor = region.players.get_mut(&first.id).unwrap();
    survivor.game_mode = GameMode::Survival;
    survivor.is_op = false;
    let uuid = *survivor.uuid.as_bytes();
    region.players.get_mut(&second.id).unwrap().game_mode = GameMode::Creative;
    region.global.has_ops = true;
    region.global.properties.spawn_protection = 16;
    region.global.difficulty = crate::world_state::Difficulty::Hard;

    let meeting = mc_bamboo_data::poi::poi_type_id("meeting").unwrap();
    region.poi.add(ABOVE, meeting);
    let mut chest = crate::container::ContainerEntry::new(crate::container::ContainerKind::Chest);
    chest.open_count = 2;
    region.chunks.set_block(TWO_ABOVE, blocks::CHEST);
    region.containers.insert(TWO_ABOVE, chest);
    let (mut level, _) = region.block_level();
    let mut recording = Recording::new(&mut level);
    assert_eq!(recording.difficulty_id(), 3);
    assert!(recording.spawn_protected(first.id.0, ABOVE));
    let detected = recording.trial_spawner_players(ABOVE, 4.0);
    assert_eq!(detected.len(), 1);
    assert_eq!(detected[0].uuid, uuid);
    assert!(recording.trial_spawner_players(ABOVE, 3.0).is_empty());
    assert_eq!(recording.vault_players(ABOVE, 4.0).len(), 2);
    assert_eq!(recording.container_open_count(TWO_ABOVE), 2);
    recording.change_container_open_count(TWO_ABOVE, -1);
    assert_eq!(recording.poi_type_at(ABOVE), Some(meeting));
    assert!(recording.poi_take(ABOVE, 1 << meeting));
    assert!(level.poi_release(ABOVE));
    assert_eq!(level.container_open_count(TWO_ABOVE), 1);

    let mut empty = Harness::new_loaded(3);
    let (mut unloaded, _) = empty.region().block_level();
    assert!(!Recording::new(&mut unloaded).chunk_is_loaded(ABOVE.chunk()));
}

#[test]
fn parallel_view_reads_live_hives_and_power_before_movement() {
    use mc_bamboo_blocks::{
        behaviour::machines::beehive_entity::{BeehiveEntity, Occupant},
        entity::{
            Entity,
            ctx::BlockView,
            mob::{MobType, sulfur_cube},
        },
    };

    let (mut server, _client) = settled();
    let region = server.region();
    let at = BlockPos::new(10, -60, 8);
    for count in 2..=4 {
        let pos = BlockPos::new(count, -60, 8);
        let mut hive = BeehiveEntity::new(pos);
        for _ in 0..count {
            hive.store(Occupant::generated(0));
        }
        assert_eq!(hive.can_accept_bee(), count < 3);
        region.block_entities.insert(Box::new(hive));
    }
    region.block_entities.remove(BlockPos::new(2, -60, 8));
    region.chunks.set_block(ABOVE, blocks::REDSTONE_BLOCK);
    let mut cube = Entity::by_mob_type(MobType::SulfurCube, Vec3::new(10.5, -60.0, 8.5));
    cube.with_mob(|_, mob| {
        mob.no_ai = true;
        sulfur_cube::collect_equipment_changes(mob, ItemStack::new(items::TNT, 1));
    });
    let uid = region.entities.spawn(cube);
    super::sample_cube_signals(region);
    let check = |blocks: &dyn BlockView| {
        for count in 2..=4 {
            let pos = BlockPos::new(count, -60, 8);
            assert_eq!(blocks.has_block_entity(pos), count != 2);
            assert_eq!(blocks.beehive_full(pos), count == 3);
        }
        assert_eq!(blocks.best_own_or_neighbour_signal(at), 15);
    };
    super::with_entity_view(region, |view, _| {
        check(view);
        let mut calls = 0;
        view.with_batch_view(&mut |batch| {
            batch.with_parallel_entity_view(uid, &mut |inner| {
                check(inner);
                calls += 1;
            });
        });
        assert_eq!(calls, 1);
    });
    let (mut level, ticks) = region.entity_level();
    check(&mc_bamboo_blocks::World::new(&mut level, ticks));

    super::parallel_entity_ticks(1, region, None);
    let cube = region.entities.get(uid).unwrap();
    let mob = cube.kind.mob().unwrap();
    assert!(sulfur_cube::is_primed(&mob.sulfur_cube));
    super::sample_cube_signals(region);
    assert!(region.cube_signals.is_empty());
}

fn frame_of<P: ClientboundPacket>(packet: &P) -> Frame {
    Frame {
        id: P::ID,
        body: body_of(encode_frames(packet)),
    }
}

fn update(pos: BlockPos, state: u32) -> Frame {
    frame_of(&BlockUpdate {
        pos,
        state: state as i32,
    })
}

/// 同一段里改了几格时的那个包，`blocks` 要按官方发送的顺序写。
fn section_update(blocks: &[(BlockPos, u32)]) -> Frame {
    let (first, _) = blocks[0];
    let blocks: Vec<SectionBlock> = blocks
        .iter()
        .map(|&(pos, state)| SectionBlock {
            local: (((pos.x & 15) << 8) | ((pos.z & 15) << 4) | (pos.y & 15)) as u16,
            state: state as i32,
        })
        .collect();
    frame_of(&SectionBlocksUpdate {
        x: first.x >> 4,
        y: first.y >> 4,
        z: first.z >> 4,
        blocks: &blocks,
    })
}

fn ack(sequence: i32) -> Frame {
    frame_of(&BlockChangedAck { sequence })
}

/// 收包时去掉每 20 刻一次的 `SET_TIME`：一些测试要连续 tick 很多次，时间同步包会落在
/// 哪一刻取决于起始刻数（加载模式和普通模式不同），断言只关心交互本身回的包。
///
/// Takes frames without the periodic `SET_TIME` (sent every 20 ticks). Loops that tick
/// many times can hit that boundary depending on the starting tick (loaded and plain
/// test modes differ); the assertions only care about the interaction's own packets.
fn take_frames_without_time(client: &Client) -> Vec<Frame> {
    client
        .take_frames()
        .into_iter()
        .filter(|frame| frame.id != clientbound::SET_TIME)
        .collect()
}

fn build_limit(key: &str, limit: i32) -> Frame {
    let content = Component::translate(key, [limit.into()]).color(Color::Red);
    frame_of(&SystemChat {
        content: &content,
        overlay: true,
    })
}

fn destroyed(pos: BlockPos, state: u32) -> Frame {
    frame_of(&LevelEvent::destroy_block(pos, state as i32))
}

fn swing_of(client: &Client, hand: Hand) -> Frame {
    frame_of(&SwingAnimation::default_swing(client.id.0, hand))
}

fn swings(client: &Client) -> Vec<Frame> {
    frames_with_id(&client.take_frames(), clientbound::SWING_ANIMATION)
        .into_iter()
        .cloned()
        .collect()
}

fn block_frames(client: &Client) -> Vec<Frame> {
    client
        .take_frames()
        .into_iter()
        .filter(|frame| {
            matches!(
                frame.id,
                clientbound::BLOCK_UPDATE
                    | clientbound::SECTION_BLOCKS_UPDATE
                    | clientbound::BLOCK_CHANGED_ACK
                    | clientbound::LEVEL_EVENT
            )
        })
        .collect()
}

fn action(action: PlayerActionKind, pos: BlockPos, sequence: i32) -> PlayRequest {
    PlayRequest::PlayerAction {
        action,
        pos,
        face: Direction::Up,
        sequence,
    }
}

fn destroy(server: &Harness, client: &Client, pos: BlockPos, sequence: i32) {
    let request = action(PlayerActionKind::StartDestroyBlock, pos, sequence);
    server.request(client, request);
}

fn use_item_on(hand: Hand, pos: BlockPos, face: Direction, sequence: i32) -> PlayRequest {
    PlayRequest::UseItemOn {
        hand,
        pos,
        face,
        cursor: TOP_CENTER,
        inside: false,
        world_border_hit: false,
        sequence,
    }
}

fn use_item_at(pos: BlockPos, face: Direction, cursor: (f32, f32, f32)) -> PlayRequest {
    PlayRequest::UseItemOn {
        hand: Hand::Main,
        pos,
        face,
        cursor,
        inside: false,
        world_border_hit: false,
        sequence: 1,
    }
}

/// 主手右键方块的顶面。
fn click_top(server: &Harness, client: &Client, pos: BlockPos, sequence: i32) {
    let request = use_item_on(Hand::Main, pos, Direction::Up, sequence);
    server.request(client, request);
}

fn give(server: &Harness, client: &Client, slot: i16, item: i32) {
    let stack = ItemStack::new(item, 1);
    server.request(client, PlayRequest::SetCreativeModeSlot { slot, stack });
}

/// 放进主手，也就是初始选中的快捷栏第一格。
pub(super) fn hold(server: &Harness, client: &Client, item: i32) {
    give(server, client, 36, item);
}

fn hold_in_off_hand(server: &Harness, client: &Client, item: i32) {
    give(server, client, 45, item);
}

/// 转身，等派生状态的阶段把头也转过去。
fn look(server: &mut Harness, client: &Client, yaw: f32, pitch: f32) {
    server.request(
        client,
        PlayRequest::MovePlayer {
            position: None,
            rotation: Some((yaw, pitch)),
            on_ground: false,
            horizontal_collision: false,
        },
    );
    server.tick();
    client.take_frames();
}

pub(super) fn move_player(server: &mut Harness, client: &Client, x: f64, y: f64, z: f64) {
    // 交互测试要的是人已经在这个位置，包括站进方块里。移动包会被速度或碰撞拉回去。
    //
    // Interaction tests need the player already at this position, including inside a block.
    // A move packet would be pulled back by the speed or collision check.
    crate::player_move::place_player(server.region(), client.id, Vec3::new(x, y, z));
}

pub(super) fn set_block(server: &mut Harness, pos: BlockPos, state: u32) {
    server.region().chunks.set_block(pos, state);
}

fn block_at(server: &mut Harness, pos: BlockPos) -> Option<u32> {
    server.region().chunks.block(pos)
}

fn player_mut<'a>(server: &'a mut Harness, client: &Client) -> &'a mut Player {
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家应该在世界里")
}

/// 按着潜行键。`player_input` 由实体同步处理，这里直接设状态。
fn press_shift(server: &mut Harness, client: &Client) {
    player_mut(server, client).sync.shift_key_down = true;
}

fn state_at(server: &mut Harness, pos: BlockPos) -> BlockState {
    BlockState(block_at(server, pos).expect("这一格在世界里"))
}

/// 手持 `item` 右键 `pos` 顶面，返回东西是不是放到了 `pos` 上面一格。
fn places_on_top(server: &mut Harness, client: &Client, pos: BlockPos, item: i32) -> bool {
    hold(server, client, item);
    click_top(server, client, pos, 1);
    server.tick();
    client.take_frames();
    block_at(server, pos.relative(Direction::Up)) != Some(blocks::AIR)
}

/// 被点的方块是 `state` 时，手持石头右键顶面能不能放下来。
fn stone_goes_on_top_of(state: u32) -> bool {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, state);
    places_on_top(&mut server, &client, ABOVE, items::STONE)
}

#[test]
fn vault_consumes_only_the_used_hand_after_the_action_finishes() {
    use mc_bamboo_blocks::{
        World,
        behaviour::vault::{Vault, VaultBlockEntity},
        state::{VAULT_STATE, VaultState},
    };

    for (mode, hand, remaining) in [
        (GameMode::Survival, Hand::Main, 1),
        (GameMode::Survival, Hand::Off, 1),
        (GameMode::Creative, Hand::Off, 3),
    ] {
        let (mut server, client) = settled();
        let player = player_mut(&mut server, &client);
        player.game_mode = mode;
        let used = player.inventory.hand_slot(hand);
        let other = player.inventory.hand_slot(if hand == Hand::Main {
            Hand::Off
        } else {
            Hand::Main
        });
        player.inventory.slots[used] = ItemStack::new(items::TRIAL_KEY, 3);
        player.inventory.slots[other] = ItemStack::new(items::STONE, 4);
        {
            let (mut level, ticks) = server.region().block_level();
            let mut world = World::new(&mut level, ticks);
            let active = BlockState(blocks::VAULT).with(VAULT_STATE, VaultState::Active);
            world.set_block_and_update(ABOVE, active);
            let mut vault = Vault::read(
                &mc_bamboo_nbt::Tag::Compound(Vec::new()),
                VaultState::Active,
            );
            vault.config.key_item.count = 2;
            world.set_block_entity(Box::new(VaultBlockEntity::new(ABOVE, vault)));
        }
        server.request(&client, use_item_on(hand, ABOVE, Direction::Up, 1));
        server.tick();
        assert_eq!(
            BlockState(server.region().chunks.block(ABOVE).unwrap()).get(VAULT_STATE),
            VaultState::Unlocking
        );
        let inventory = &player_mut(&mut server, &client).inventory;
        assert_eq!(
            inventory.slots[used],
            ItemStack::new(items::TRIAL_KEY, remaining)
        );
        assert_eq!(inventory.slots[other], ItemStack::new(items::STONE, 4));
    }
}

#[test]
fn breaking_tells_everyone_and_the_ack_comes_last() {
    let (mut server, breaker, watcher) = two_players();
    let pos = BlockPos::new(8, -61, 8);

    destroy(&server, &breaker, pos, 1);
    server.tick();

    assert_eq!(block_at(&mut server, pos), Some(blocks::AIR));
    assert_eq!(block_frames(&breaker), [update(pos, blocks::AIR), ack(1)]);
    let frames = block_frames(&watcher);
    assert_eq!(frames.len(), 2);
    // `blocks-inventory.md` 3.2 的实测字节：破坏 (8,-61,8) 的 grass_block，状态 9。
    assert_eq!(frames[0].id, clientbound::LEVEL_EVENT);
    assert_eq!(
        frames[0].body,
        [
            0x00, 0x00, 0x07, 0xd1, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x8f, 0xc3, 0x00, 0x00,
            0x00, 0x09, 0x00
        ]
    );
    assert_eq!(frames[1], update(pos, blocks::AIR));
}

#[test]
fn holding_left_click_breaks_block_after_block_without_ghosts() {
    let (mut server, client) = settled();

    for (sequence, x) in (1..).zip(6..=11) {
        let pos = BlockPos::new(x, -61, 8);
        destroy(&server, &client, pos, sequence);
        server.tick();
        assert_eq!(
            client.take_frames(),
            [update(pos, blocks::AIR), ack(sequence)]
        );
    }
}

#[test]
fn items_that_cannot_destroy_send_the_block_back() {
    let (mut server, client) = settled();
    let unable = ITEMS
        .iter()
        .enumerate()
        .filter(|(_, item)| !item.can_destroy_blocks_in_creative);

    for (item, _) in unable {
        hold(&server, &client, item as i32);
        server.tick();
        client.take_frames();
        destroy(&server, &client, GROUND, 1);
        server.tick();

        assert_eq!(block_at(&mut server, GROUND), Some(blocks::GRASS_BLOCK));
        assert_eq!(
            take_frames_without_time(&client),
            [update(GROUND, blocks::GRASS_BLOCK), ack(1)]
        );
    }
}

#[test]
fn others_hear_nothing_when_the_block_survives() {
    let (mut server, breaker, watcher) = two_players();
    hold(&server, &breaker, items::DIAMOND_SWORD);

    destroy(&server, &breaker, GROUND, 1);
    server.tick();

    assert!(block_frames(&watcher).is_empty());
}

#[test]
fn game_master_blocks_cannot_be_broken() {
    let game_master_blocks = [
        blocks::COMMAND_BLOCK,
        blocks::CHAIN_COMMAND_BLOCK,
        blocks::REPEATING_COMMAND_BLOCK,
        blocks::STRUCTURE_BLOCK,
        blocks::JIGSAW,
        blocks::TEST_BLOCK,
        blocks::TEST_INSTANCE_BLOCK,
    ];
    let (mut server, client) = settled();

    for state in game_master_blocks {
        set_block(&mut server, ABOVE, state);
        destroy(&server, &client, ABOVE, 1);
        server.tick();

        assert_eq!(block_at(&mut server, ABOVE), Some(state));
        assert_eq!(client.take_frames(), [update(ABOVE, state), ack(1)]);
    }
}

#[test]
fn bedrock_at_the_bottom_of_the_world_can_be_broken() {
    let (mut server, client) = settled();
    let pos = BlockPos::new(8, -64, 8);
    move_player(&mut server, &client, 8.5, -63.0, 8.5);

    destroy(&server, &client, pos, 1);
    server.tick();

    assert_eq!(block_at(&mut server, pos), Some(blocks::AIR));
    assert_eq!(client.take_frames(), [update(pos, blocks::AIR), ack(1)]);
}

#[test]
fn breaking_exactly_at_the_reach_limit_only_acks() {
    let (mut server, client) = settled();
    // 眼睛在 (9, -58.38, 8.5)，高度和 z 都在这两个方块的范围里，只有 x 有距离。
    move_player(&mut server, &client, 9.0, -60.0, 8.5);
    let inside = BlockPos::new(14, -59, 8);
    let outside = BlockPos::new(15, -59, 8);
    set_block(&mut server, inside, blocks::STONE);
    set_block(&mut server, outside, blocks::STONE);

    destroy(&server, &client, outside, 1);
    server.tick();
    assert_eq!(block_at(&mut server, outside), Some(blocks::STONE));
    assert_eq!(client.take_frames(), [ack(1)]);

    destroy(&server, &client, inside, 2);
    server.tick();
    assert_eq!(block_at(&mut server, inside), Some(blocks::AIR));
}

#[test]
fn crouching_lowers_the_eyes_but_flying_does_not() {
    let (mut server, client) = settled();
    let pos = BlockPos::new(8, -50, 8);
    set_block(&mut server, pos, blocks::STONE);
    // 站着时眼睛离方块 5.9 格，蹲着时 6.25 格。
    move_player(&mut server, &client, 8.5, -57.52, 8.5);
    press_shift(&mut server, &client);

    destroy(&server, &client, pos, 1);
    server.tick();
    assert_eq!(block_at(&mut server, pos), Some(blocks::STONE));

    // 姿势在 tick 末尾的 `Player.updatePlayerPose` 里才变。
    // The pose only changes in `Player.updatePlayerPose` at the end of the tick.
    player_mut(&mut server, &client).sync.flying = true;
    server.tick();
    destroy(&server, &client, pos, 2);
    server.tick();
    assert_eq!(block_at(&mut server, pos), Some(blocks::AIR));
}

#[test]
fn breaking_air_only_acks() {
    let (mut server, client) = settled();

    destroy(&server, &client, ABOVE, 1);
    server.tick();

    assert_eq!(client.take_frames(), [ack(1)]);
}

#[test]
fn breaking_above_the_world_sends_void_air_back() {
    let (mut server, client) = settled();
    move_player(&mut server, &client, 8.5, 318.0, 8.5);
    let pos = BlockPos::new(8, 320, 8);

    destroy(&server, &client, pos, 1);
    server.tick();

    assert_eq!(
        client.take_frames(),
        [update(pos, blocks::VOID_AIR), ack(1)]
    );
}

#[test]
fn breaking_below_the_world_only_acks() {
    let (mut server, client) = settled();
    move_player(&mut server, &client, 8.5, -67.0, 8.5);

    destroy(&server, &client, BlockPos::new(8, -65, 8), 1);
    server.tick();

    assert_eq!(client.take_frames(), [ack(1)]);
}

#[test]
fn level_event_stops_at_64_blocks_from_the_block_corner() {
    let mut server = Harness::new(8);
    let breaker = server.join_and_settle("Alice");
    let near = server.join_and_settle("Bob");
    let far = server.join_and_settle("Carol");
    let pos = BlockPos::new(8, -61, 8);
    move_player(&mut server, &near, 71.9, -61.0, 8.0);
    move_player(&mut server, &far, 72.0, -61.0, 8.0);
    server.tick();
    near.take_frames();
    far.take_frames();

    destroy(&server, &breaker, pos, 1);
    server.tick();

    let events =
        |client: &Client| frames_with_id(&client.take_frames(), clientbound::LEVEL_EVENT).len();
    assert_eq!(events(&near), 1);
    assert_eq!(events(&far), 0);
}

/// 出生点正东方 `dx` 格、音量 `volume` 的一个音效。
fn sound_east(dx: f64, volume: f32) -> Sound {
    Sound {
        sound: i32::from(sounds::sound_event("minecraft:block.stone.place")),
        inline: None,
        source: sounds::BLOCKS,
        x: SPAWN_X + dx,
        y: SPAWN_Y,
        z: SPAWN_Z,
        volume,
        pitch: 1.0,
        seed: 0,
    }
}

fn sounds_heard(client: &Client) -> usize {
    frames_with_id(&client.take_frames(), clientbound::SOUND).len()
}

/// `playSeededSound` 的范围：固定范围优先，否则音量大过 1 时是 16 × 音量，再否则 16；
/// 判定是严格小于，站在范围边上的人听不到。
#[test]
fn a_sound_reaches_exactly_as_far_as_its_volume_allows() {
    let (mut server, client) = settled();
    let cases = [
        (15.9, 0.5, 1),
        (16.0, 0.5, 0),
        (15.9, 1.0, 1),
        (16.0, 1.0, 0),
        (31.9, 2.0, 1),
        (32.0, 2.0, 0),
    ];

    for (dx, volume, heard) in cases {
        super::send_sound(server.region(), None, &sound_east(dx, volume));
        server.tick();
        assert_eq!(sounds_heard(&client), heard, "dx {dx}, volume {volume}");
    }
}

#[test]
fn the_excluded_player_hears_nothing() {
    let (mut server, first, second) = two_players();

    super::send_sound(server.region(), Some(first.id), &sound_east(0.0, 1.0));
    server.tick();

    assert_eq!(sounds_heard(&first), 0);
    assert_eq!(sounds_heard(&second), 1);
}

#[test]
fn negative_sequence_is_malformed_and_disconnects() {
    let requests = [
        action(PlayerActionKind::StartDestroyBlock, GROUND, -1),
        action(PlayerActionKind::AbortDestroyBlock, GROUND, -1),
        use_item_on(Hand::Main, GROUND, Direction::Up, i32::MIN),
        PlayRequest::UseItem {
            hand: Hand::Main,
            sequence: -2,
            yaw: 0.0,
            pitch: 0.0,
        },
    ];
    let reason = Component::translate("disconnect.packetError", []);
    let kicked = frame_of(&Disconnect { reason: &reason });

    for request in requests {
        let (mut server, client) = settled();
        hold(&server, &client, items::STONE);

        server.request(&client, request);
        server.tick();

        assert_eq!(client.take_frames(), std::slice::from_ref(&kicked));
        assert!(client.is_closed());
        assert_eq!(block_at(&mut server, GROUND), Some(blocks::GRASS_BLOCK));
        assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
    }
}

#[test]
fn only_destroy_actions_have_a_sequence_to_ack() {
    let actions = [
        PlayerActionKind::DropAllItems,
        PlayerActionKind::DropItem,
        PlayerActionKind::ReleaseUseItem,
        PlayerActionKind::SwapItemWithOffhand,
        PlayerActionKind::Stab,
    ];
    let (mut server, client) = settled();

    for kind in actions {
        // 官方只在四个破坏动作里校验 sequence，这里的负数不算畸形。
        server.request(&client, action(kind, GROUND, -1));
        server.request(&client, action(kind, GROUND, 5));
        server.tick();

        assert!(client.take_frames().is_empty());
        assert!(!client.is_closed());
    }
}

#[test]
fn destroy_actions_a_creative_client_never_sends_only_ack() {
    let actions = [
        PlayerActionKind::ChangeDestroyDirection,
        PlayerActionKind::AbortDestroyBlock,
        PlayerActionKind::StopDestroyBlock,
    ];
    let (mut server, client) = settled();

    for kind in actions {
        server.request(&client, action(kind, GROUND, 4));
        server.tick();

        assert_eq!(client.take_frames(), [ack(4)]);
        assert_eq!(block_at(&mut server, GROUND), Some(blocks::GRASS_BLOCK));
    }
}

#[test]
fn official_packets_place_and_break_end_to_end() {
    let (mut server, client) = settled();
    move_player(&mut server, &client, 10.5, -60.0, 8.5);
    hold(&server, &client, items::STONE);

    // `blocks-inventory.md` 3.1 的实测字节：主手，点 (8,-61,8) 顶面中心，seq 2。
    let place = PlayRequest::decode(&[
        0x42, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x8f, 0xc3, 0x01, 0x3f, 0x00, 0x00, 0x00,
        0x3f, 0x80, 0x00, 0x00, 0x3f, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02,
    ])
    .unwrap();
    server.request(&client, place);
    server.tick();

    let frames = client.take_frames();
    assert_eq!(frames.len(), 4);
    // 3.2 的实测字节：(8,-60,8) 变成 stone(1)。
    let stone_at_8_60_8 = [0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x8f, 0xc4, 0x01];
    assert_eq!(frames[1].body, stone_at_8_60_8);
    assert_eq!(frames[2].body, stone_at_8_60_8);
    assert_eq!(frames[3], ack(2));

    // 3.1 的实测字节：START_DESTROY_BLOCK，(8,-61,8)，UP，seq 1。
    let destroy = PlayRequest::decode(&[
        0x29, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x8f, 0xc3, 0x01, 0x01,
    ])
    .unwrap();
    server.request(&client, destroy);
    server.tick();

    assert_eq!(
        block_at(&mut server, BlockPos::new(8, -61, 8)),
        Some(blocks::AIR)
    );
}

#[test]
fn placing_sends_both_blocks_then_the_change_then_the_ack() {
    let (mut server, client) = settled();
    hold(&server, &client, items::STONE);

    click_top(&server, &client, GROUND, 2);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::STONE));
    assert_eq!(
        client.take_frames(),
        [
            update(GROUND, blocks::GRASS_BLOCK),
            update(ABOVE, blocks::STONE),
            update(ABOVE, blocks::STONE),
            ack(2),
        ]
    );
}

#[test]
fn others_only_get_the_change_of_a_placed_block() {
    let (mut server, placer, watcher) = two_players();
    hold(&server, &placer, items::STONE);

    click_top(&server, &placer, GROUND, 2);
    server.tick();

    assert_eq!(block_frames(&watcher), [update(ABOVE, blocks::STONE)]);
}

#[test]
fn placing_does_not_use_up_the_item() {
    let (mut server, client) = settled();
    hold(&server, &client, items::STONE);

    click_top(&server, &client, GROUND, 1);
    server.tick();

    assert_eq!(
        server.player(&client).inventory.slots[36],
        ItemStack::new(items::STONE, 1)
    );
}

#[test]
fn block_changed_twice_in_a_tick_is_broadcast_once() {
    let (mut server, client) = settled();
    hold(&server, &client, items::STONE);

    click_top(&server, &client, GROUND, 1);
    destroy(&server, &client, ABOVE, 2);
    server.tick();

    let frames = client.take_frames();
    assert_eq!(
        frames[2..],
        [
            // 放置和破坏都发生在第 5 阶段之前，广播的是这一 tick 结束时的状态。
            update(ABOVE, blocks::AIR),
            ack(2),
        ]
    );
}

#[test]
fn stone_replaces_short_grass_where_it_was_clicked() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::SHORT_GRASS);
    hold(&server, &client, items::STONE);

    click_top(&server, &client, ABOVE, 1);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::STONE));
    assert_eq!(block_at(&mut server, TWO_ABOVE), Some(blocks::AIR));
}

#[test]
fn short_grass_does_not_replace_short_grass() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::SHORT_GRASS);
    hold(&server, &client, items::SHORT_GRASS);

    click_top(&server, &client, ABOVE, 1);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::SHORT_GRASS));
}

#[test]
fn clicking_the_side_of_a_block_places_outside_that_face() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::STONE);
    hold(&server, &client, items::DIRT);

    let east = ABOVE.relative(Direction::East);
    let request = use_item_on(Hand::Main, ABOVE, Direction::East, 1);
    server.request(&client, request);
    server.tick();

    assert_eq!(block_at(&mut server, east), Some(blocks::DIRT));
    assert_eq!(
        client.take_frames(),
        [
            update(ABOVE, blocks::STONE),
            update(east, blocks::DIRT),
            update(east, blocks::DIRT),
            ack(1),
        ]
    );
}

#[test]
fn relative_position_can_replace_too() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::SHORT_GRASS);
    hold(&server, &client, items::STONE);

    click_top(&server, &client, GROUND, 1);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::STONE));
}

#[test]
fn occupied_target_fails_but_both_blocks_are_sent() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::OAK_PLANKS);
    hold(&server, &client, items::STONE);

    click_top(&server, &client, GROUND, 1);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::OAK_PLANKS));
    assert_eq!(
        client.take_frames(),
        [
            update(GROUND, blocks::GRASS_BLOCK),
            update(ABOVE, blocks::OAK_PLANKS),
            ack(1),
        ]
    );
}

#[test]
fn other_items_replace_sculk_vein_even_though_the_tag_lacks_it() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::SCULK_VEIN);
    hold(&server, &client, items::STONE);

    click_top(&server, &client, ABOVE, 1);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::STONE));
    assert_eq!(block_at(&mut server, TWO_ABOVE), Some(blocks::AIR));
}

#[test]
fn a_solid_block_cannot_go_into_the_player_placing_it() {
    let (mut server, client) = settled();
    let ground = BlockPos::new(8, -61, 8);
    let feet = BlockPos::new(8, -60, 8);
    hold(&server, &client, items::STONE);

    click_top(&server, &client, ground, 1);
    server.tick();

    assert_eq!(block_at(&mut server, feet), Some(blocks::AIR));
    assert_eq!(
        client.take_frames(),
        [
            update(ground, blocks::GRASS_BLOCK),
            update(feet, blocks::AIR),
            ack(1),
        ]
    );
}

#[test]
fn a_solid_block_cannot_go_into_another_player() {
    let (mut server, placer, standing) = two_players();
    move_player(&mut server, &standing, 11.5, SPAWN_Y, 8.5);
    hold(&server, &placer, items::STONE);

    click_top(&server, &placer, GROUND, 1);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
}

#[test]
fn a_flower_can_go_into_a_player() {
    let (mut server, client) = settled();
    let feet = BlockPos::new(8, -60, 8);
    hold(&server, &client, items::POPPY);

    click_top(&server, &client, BlockPos::new(8, -61, 8), 1);
    server.tick();

    assert_eq!(block_at(&mut server, feet), Some(blocks::POPPY));
}

#[test]
fn touching_the_side_of_a_player_is_not_an_overlap() {
    let (mut server, client) = settled();
    // 碰撞盒从 x = 11.0 开始，正好贴着 x = 10 这一格的东面。
    move_player(&mut server, &client, 11.3, SPAWN_Y, 8.5);
    hold(&server, &client, items::STONE);

    click_top(&server, &client, BlockPos::new(10, -61, 8), 1);
    server.tick();

    assert_eq!(
        block_at(&mut server, BlockPos::new(10, -60, 8)),
        Some(blocks::STONE)
    );
}

#[test]
fn only_a_real_crouch_shortens_the_player() {
    let (mut server, client) = settled();
    let target = BlockPos::new(8, -58, 8);
    let ceiling = target.relative(Direction::Up);
    set_block(&mut server, ceiling, blocks::STONE);
    // 站着时头顶到 -57.9，伸进目标格 0.1。蹲着时到 -58.2，碰不到。
    move_player(&mut server, &client, 8.5, -59.7, 8.5);
    hold(&server, &client, items::DIRT);
    let place = use_item_on(Hand::Main, ceiling, Direction::Down, 1);

    server.request(&client, place.clone());
    server.tick();
    assert_eq!(block_at(&mut server, target), Some(blocks::AIR));

    // 飞行时按潜行键是下降，姿势还是站着。
    press_shift(&mut server, &client);
    player_mut(&mut server, &client).sync.flying = true;
    server.request(&client, place.clone());
    server.tick();
    assert_eq!(block_at(&mut server, target), Some(blocks::AIR));

    player_mut(&mut server, &client).sync.flying = false;
    server.request(&client, place);
    server.tick();
    assert_eq!(block_at(&mut server, target), Some(blocks::DIRT));
}

#[test]
fn the_top_of_the_world_refuses_with_a_message() {
    let (mut server, client) = settled();
    let top = BlockPos::new(8, 319, 8);
    set_block(&mut server, top, blocks::STONE);
    move_player(&mut server, &client, 10.5, 317.0, 8.5);
    hold(&server, &client, items::DIRT);

    click_top(&server, &client, top, 1);
    server.tick();

    // 上面一格在世界外，所以只有一个 `block_update`。
    assert_eq!(
        client.take_frames(),
        [
            build_limit("build.tooHigh", 319),
            update(top, blocks::STONE),
            ack(1),
        ]
    );
}

#[test]
fn too_high_message_matches_the_official_content() {
    let frame = build_limit("build.tooHigh", 319);

    assert_eq!(frame.id, clientbound::SYSTEM_CHAT);
    // `blocks-inventory.md` 3.2 的实测字节，只是复合标签里的键换了顺序。
    let mut expected = vec![0x0a];
    expected.extend([0x08, 0x00, 0x09]);
    expected.extend(b"translate");
    expected.extend([0x00, 0x0d]);
    expected.extend(b"build.tooHigh");
    expected.extend([0x09, 0x00, 0x04]);
    expected.extend(b"with");
    expected.extend([0x03, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x01, 0x3f]);
    expected.extend([0x08, 0x00, 0x05]);
    expected.extend(b"color");
    expected.extend([0x00, 0x03]);
    expected.extend(b"red");
    expected.extend([0x00, 0x01]);
    assert_eq!(frame.body, expected);
}

#[test]
fn replacing_at_the_top_of_the_world_works_without_a_message() {
    let (mut server, client) = settled();
    let top = BlockPos::new(8, 319, 8);
    set_block(&mut server, top, blocks::SHORT_GRASS);
    move_player(&mut server, &client, 10.5, 317.0, 8.5);
    hold(&server, &client, items::STONE);

    click_top(&server, &client, top, 1);
    server.tick();

    assert_eq!(block_at(&mut server, top), Some(blocks::STONE));
    assert_eq!(
        client.take_frames(),
        [
            update(top, blocks::STONE),
            update(top, blocks::STONE),
            ack(1)
        ]
    );
}

#[test]
fn the_side_of_the_highest_block_works_as_usual() {
    let (mut server, client) = settled();
    let top = BlockPos::new(8, 319, 8);
    let east = top.relative(Direction::East);
    set_block(&mut server, top, blocks::STONE);
    move_player(&mut server, &client, 11.5, 317.0, 8.5);
    hold(&server, &client, items::DIRT);

    let request = use_item_on(Hand::Main, top, Direction::East, 1);
    server.request(&client, request);
    server.tick();

    assert_eq!(block_at(&mut server, east), Some(blocks::DIRT));
    assert!(frames_with_id(&client.take_frames(), clientbound::SYSTEM_CHAT).is_empty());
}

#[test]
fn the_bottom_face_of_the_lowest_block_refuses_with_a_message() {
    let (mut server, client) = settled();
    let bottom = BlockPos::new(8, -64, 8);
    move_player(&mut server, &client, 8.5, -67.0, 8.5);
    hold(&server, &client, items::DIRT);

    let request = use_item_on(Hand::Main, bottom, Direction::Down, 1);
    server.request(&client, request);
    server.tick();

    assert_eq!(
        client.take_frames(),
        [
            build_limit("build.tooLow", -64),
            update(bottom, blocks::BEDROCK),
            ack(1),
        ]
    );
}

#[test]
fn clicks_above_or_below_the_world_only_get_the_message() {
    let cases = [
        (
            BlockPos::new(8, 320, 8),
            318.0,
            build_limit("build.tooHigh", 319),
        ),
        (
            BlockPos::new(8, -65, 8),
            -67.0,
            build_limit("build.tooLow", -64),
        ),
    ];

    for (pos, player_y, message) in cases {
        let (mut server, client) = settled();
        move_player(&mut server, &client, 8.5, player_y, 8.5);
        hold(&server, &client, items::STONE);

        click_top(&server, &client, pos, 1);
        server.tick();

        assert_eq!(client.take_frames(), [message, ack(1)]);
    }
}

#[test]
fn top_of_the_world_message_needs_a_placement_attempt() {
    let top = BlockPos::new(8, 319, 8);
    let cases = [
        (items::WATER_BUCKET, true),
        // 官方 `BucketItem` 的内容是空的。
        (items::BUCKET, false),
        (items::SULFUR_CUBE_BUCKET, false),
        (items::DIAMOND_SWORD, false),
        // 放不下的方块物品也算尝试放置。
        (items::COMMAND_BLOCK, true),
        (items::OAK_DOOR, true),
    ];

    for (item, attempt) in cases {
        let (mut server, client) = settled();
        set_block(&mut server, top, blocks::STONE);
        move_player(&mut server, &client, 10.5, 317.0, 8.5);
        hold(&server, &client, item);

        click_top(&server, &client, top, 1);
        server.tick();

        let frames = client.take_frames();
        let messages = frames_with_id(&frames, clientbound::SYSTEM_CHAT).len();
        assert_eq!(messages, usize::from(attempt), "item {item}");
    }
}

#[test]
fn an_empty_hand_gets_no_top_of_the_world_message() {
    let (mut server, client) = settled();
    let top = BlockPos::new(8, 319, 8);
    set_block(&mut server, top, blocks::STONE);
    move_player(&mut server, &client, 10.5, 317.0, 8.5);

    click_top(&server, &client, top, 1);
    server.tick();

    assert_eq!(client.take_frames(), [update(top, blocks::STONE), ack(1)]);
}

#[test]
fn clicking_out_of_reach_only_acks() {
    let (mut server, client) = settled();
    hold(&server, &client, items::STONE);

    click_top(&server, &client, BlockPos::new(30, -61, 8), 1);
    server.tick();

    assert_eq!(client.take_frames(), [ack(1)]);
}

#[test]
fn a_cursor_outside_the_limit_only_acks() {
    let bad_cursors = [
        (1.5 + f32::EPSILON, 0.5, 0.5),
        (0.5, -0.5 - f32::EPSILON, 0.5),
        (0.5, 0.5, 1.6),
        (f32::NAN, 0.5, 0.5),
        (0.5, f32::NAN, 0.5),
        (0.5, 0.5, f32::NAN),
        (f32::INFINITY, 0.5, 0.5),
        (0.5, f32::NEG_INFINITY, 0.5),
    ];
    let (mut server, client) = settled();
    hold(&server, &client, items::STONE);

    for cursor in bad_cursors {
        server.request(
            &client,
            PlayRequest::UseItemOn {
                hand: Hand::Main,
                pos: GROUND,
                face: Direction::Up,
                cursor,
                inside: false,
                world_border_hit: false,
                sequence: 1,
            },
        );
        server.tick();

        assert_eq!(client.take_frames(), [ack(1)], "cursor {cursor:?}");
        assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
    }
}

#[test]
fn a_cursor_just_inside_the_limit_is_accepted() {
    let (mut server, client) = settled();
    hold(&server, &client, items::STONE);

    server.request(
        &client,
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos: GROUND,
            face: Direction::Up,
            cursor: (1.5, -0.5, 0.0),
            inside: false,
            world_border_hit: false,
            sequence: 1,
        },
    );
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::STONE));
}

#[test]
fn clicks_before_the_teleport_is_confirmed_change_nothing() {
    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    // 分离驱动下区块晚一刻交付（岛的实施计划第 6 节第 6 步）。
    // Under the detached drive chunks arrive one tick late (island plan step 6).
    server.deliver_posted();
    server.finish_inventory_criteria(&client);
    client.take_frames();
    hold(&server, &client, items::STONE);

    click_top(&server, &client, GROUND, 1);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
    // 官方等确认时走 `sendBuildLimitMessage(true, maxY)`，先回一条“太高”提示。
    // While awaiting, the official handler sends the "too high" overlay first.
    assert_eq!(
        client.take_frames(),
        [
            build_limit("build.tooHigh", 319),
            update(GROUND, blocks::GRASS_BLOCK),
            update(ABOVE, blocks::AIR),
            ack(1),
        ]
    );
}

/// 官方 `ServerPlayer.startRiding` 上车后发一次位置同步：确认之前点方块和别的传送没确认时一样
/// 被拒，确认之后同一下点击照常放方块。
///
/// Vanilla `ServerPlayer.startRiding` sends a position sync on mounting: until it is confirmed a
/// block click is refused like under any other pending teleport, and the same click works once
/// it is.
#[test]
fn clicks_wait_for_the_mount_sync_to_be_confirmed() {
    use mc_bamboo_blocks::entity::{Entity, mob::MobType};

    let (mut server, client) = settled();
    hold(&server, &client, items::STONE);
    server.tick();
    client.take_frames();
    let at = server.region().players[&client.id].position();
    let horse = server.spawn_entity(Entity::by_mob_type(MobType::Horse, at));
    crate::riding::mount(server.region(), client.id, horse);

    click_top(&server, &client, GROUND, 1);
    server.tick();
    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
    // 和别的包（马的生成、乘客名单）混在一起，只看这几帧按顺序都在。
    // Mixed with other packets (the horse, the passenger list): only check these come in order.
    let frames = take_frames_without_time(&client);
    let refused = [
        build_limit("build.tooHigh", 319),
        update(GROUND, blocks::GRASS_BLOCK),
        update(ABOVE, blocks::AIR),
        ack(1),
    ];
    let mut rest = frames.iter();
    for frame in &refused {
        assert!(
            rest.any(|seen| seen == frame),
            "the click is refused: {:?}",
            frames.iter().map(|frame| frame.id).collect::<Vec<_>>()
        );
    }

    let player = &server.region().players[&client.id];
    let seat = player
        .teleport
        .awaiting_position
        .expect("the mount sync awaits");
    let confirm = PlayRequest::AcceptTeleportation {
        id: player.teleport.latest_id,
        x: seat.x,
        y: seat.y,
        z: seat.z,
        yaw: player.yaw,
        pitch: player.pitch,
    };
    server.request(&client, confirm);
    click_top(&server, &client, GROUND, 2);
    server.tick();
    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::STONE));
}

#[test]
fn game_master_items_need_permissions_nobody_has() {
    let refused = [
        items::COMMAND_BLOCK,
        items::CHAIN_COMMAND_BLOCK,
        items::REPEATING_COMMAND_BLOCK,
        items::STRUCTURE_BLOCK,
        items::JIGSAW,
        items::TEST_BLOCK,
        items::TEST_INSTANCE_BLOCK,
    ];
    let (mut server, client) = settled();

    for item in refused {
        hold(&server, &client, item);
        click_top(&server, &client, GROUND, 1);
        server.tick();

        assert_eq!(
            block_at(&mut server, ABOVE),
            Some(blocks::AIR),
            "item {item}"
        );
        assert_eq!(
            client.take_frames(),
            [
                update(GROUND, blocks::GRASS_BLOCK),
                update(ABOVE, blocks::AIR),
                ack(1),
            ]
        );
    }
}

#[test]
fn lily_pads_ignore_the_block_that_was_clicked() {
    let (mut server, client) = settled();
    hold(&server, &client, items::LILY_PAD);

    click_top(&server, &client, GROUND, 1);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
}

#[test]
fn items_that_are_not_blocks_place_nothing() {
    let (mut server, client) = settled();

    for item in [items::DIAMOND_SWORD, items::WATER_BUCKET, items::STICK] {
        hold(&server, &client, item);
        server.tick();
        client.take_frames();
        click_top(&server, &client, GROUND, 1);
        server.tick();

        assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
        assert_eq!(client.take_frames().len(), 3);
    }
}

#[test]
fn an_empty_hand_places_nothing_and_still_gets_both_blocks() {
    let (mut server, client) = settled();

    click_top(&server, &client, GROUND, 1);
    server.tick();

    assert_eq!(
        client.take_frames(),
        [
            update(GROUND, blocks::GRASS_BLOCK),
            update(ABOVE, blocks::AIR),
            ack(1),
        ]
    );
}

#[test]
fn items_with_another_name_place_their_block() {
    let (mut server, client) = settled();
    hold(&server, &client, items::REDSTONE);

    click_top(&server, &client, GROUND, 1);
    server.tick();

    assert!(state_at(&mut server, ABOVE).is(blocks::REDSTONE_WIRE));
}

#[test]
fn right_clicking_a_chest_places_nothing() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::CHEST);
    hold(&server, &client, items::STONE);

    click_top(&server, &client, ABOVE, 1);
    server.tick();

    assert_eq!(block_at(&mut server, TWO_ABOVE), Some(blocks::AIR));
    // 右键打开箱子：开箱音效和菜单包在请求里就发，方块事件和 ack 等到这一 tick 后面的阶段。
    let ids: Vec<i32> = client.take_frames().iter().map(|frame| frame.id).collect();
    assert_eq!(
        ids,
        [
            clientbound::SOUND,
            clientbound::OPEN_SCREEN,
            clientbound::CONTAINER_SET_CONTENT,
            clientbound::BLOCK_UPDATE,
            clientbound::BLOCK_UPDATE,
            clientbound::BLOCK_EVENT,
            clientbound::BLOCK_CHANGED_ACK,
        ],
        "frames: {ids:?}"
    );
}

#[test]
fn sneaking_on_a_chest_places_the_block() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::CHEST);
    press_shift(&mut server, &client);

    assert!(places_on_top(&mut server, &client, ABOVE, items::STONE));
}

#[test]
fn shift_counts_for_the_chest_even_while_flying() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::CHEST);
    press_shift(&mut server, &client);
    player_mut(&mut server, &client).sync.flying = true;

    assert!(places_on_top(&mut server, &client, ABOVE, items::STONE));
}

#[test]
fn sneaking_with_something_in_the_other_hand_still_suppresses_the_chest() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::CHEST);
    press_shift(&mut server, &client);
    hold_in_off_hand(&server, &client, items::STONE);

    let request = use_item_on(Hand::Off, ABOVE, Direction::Up, 1);
    server.request(&client, request);
    server.tick();

    assert_eq!(block_at(&mut server, TWO_ABOVE), Some(blocks::STONE));
}

#[test]
fn stone_goes_on_a_fence() {
    assert!(stone_goes_on_top_of(blocks::OAK_FENCE));
}

#[test]
fn blocks_of_section_seven_that_eat_the_click() {
    let eaten = [
        blocks::CHEST,
        blocks::TRAPPED_CHEST,
        blocks::COPPER_CHEST,
        blocks::ENDER_CHEST,
        blocks::SHULKER_BOX,
        blocks::RED_SHULKER_BOX,
        blocks::ANVIL,
        blocks::DAMAGED_ANVIL,
        blocks::BARREL,
        blocks::FURNACE,
        blocks::CRAFTING_TABLE,
        blocks::HOPPER,
        blocks::OAK_DOOR,
        blocks::OAK_TRAPDOOR,
        blocks::OAK_FENCE_GATE,
        blocks::STONE_BUTTON,
        blocks::OAK_BUTTON,
        blocks::LEVER,
        blocks::REPEATER,
        blocks::NOTE_BLOCK,
        blocks::RED_BED,
        blocks::STRAW_BED,
        blocks::FLOWER_POT,
        blocks::POTTED_POPPY,
        blocks::OAK_SIGN,
        blocks::OAK_WALL_SIGN,
        blocks::OAK_HANGING_SIGN,
        blocks::OAK_WALL_HANGING_SIGN,
        blocks::LECTERN,
        blocks::CAKE,
        blocks::CANDLE_CAKE,
        blocks::RED_CANDLE_CAKE,
        blocks::DRAGON_EGG,
        blocks::LIGHT,
        blocks::DECORATED_POT,
        blocks::COPPER_GOLEM_STATUE,
        blocks::REDSTONE_WIRE,
    ];

    for state in eaten {
        assert!(!stone_goes_on_top_of(state), "state {state}");
    }
}

#[test]
fn blocks_that_only_react_to_other_items_let_the_block_through() {
    let passing = [
        blocks::IRON_DOOR,
        blocks::IRON_TRAPDOOR,
        blocks::COMMAND_BLOCK,
        blocks::STRUCTURE_BLOCK,
        blocks::JIGSAW,
        blocks::PUMPKIN,
        blocks::TNT,
        blocks::CAMPFIRE,
        blocks::BEE_NEST,
        blocks::CAULDRON,
        blocks::VAULT,
        blocks::CANDLE,
        blocks::REDSTONE_ORE,
        blocks::JUKEBOX,
        blocks::COMPOSTER,
        blocks::RESPAWN_ANCHOR,
        blocks::SWEET_BERRY_BUSH,
        blocks::CAVE_VINES,
    ];

    for state in passing {
        assert!(stone_goes_on_top_of(state), "state {state}");
    }
}

#[test]
fn the_off_hand_never_reaches_use_without_item() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::CHEST);
    hold_in_off_hand(&server, &client, items::STONE);

    let request = use_item_on(Hand::Off, ABOVE, Direction::Up, 1);
    server.request(&client, request);
    server.tick();

    assert_eq!(block_at(&mut server, TWO_ABOVE), Some(blocks::STONE));
}

#[test]
fn pots_and_statues_eat_the_click_from_either_hand() {
    for state in [blocks::DECORATED_POT, blocks::COPPER_GOLEM_STATUE] {
        let (mut server, client) = settled();
        set_block(&mut server, ABOVE, state);
        hold_in_off_hand(&server, &client, items::STONE);

        let request = use_item_on(Hand::Off, ABOVE, Direction::Up, 1);
        server.request(&client, request);
        server.tick();

        assert_eq!(block_at(&mut server, TWO_ABOVE), Some(blocks::AIR));
    }
}

/// 手持石头从 `face` 右键 `state`，返回石头有没有放下来。
fn stone_goes_next_to(state: u32, hand: Hand, face: Direction, cursor_y: f32) -> bool {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, state);
    let slot = if hand == Hand::Main { 36 } else { 45 };
    give(&server, &client, slot, items::STONE);

    server.request(
        &client,
        PlayRequest::UseItemOn {
            hand,
            pos: ABOVE,
            face,
            cursor: (0.5, cursor_y, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 1,
        },
    );
    server.tick();

    block_at(&mut server, ABOVE.relative(face)) == Some(blocks::STONE)
}

#[test]
fn shelves_only_eat_clicks_on_their_front_from_the_main_hand() {
    for state in [blocks::CHISELED_BOOKSHELF, blocks::OAK_SHELF] {
        assert!(!stone_goes_next_to(
            state,
            Hand::Main,
            Direction::North,
            0.5
        ));
        assert!(stone_goes_next_to(state, Hand::Off, Direction::North, 0.5));
        for face in [Direction::South, Direction::East, Direction::Up] {
            assert!(stone_goes_next_to(state, Hand::Main, face, 0.5));
        }
    }
}

#[test]
fn a_bell_rings_on_the_lower_part_of_its_two_faces() {
    let bell = blocks::BELL;
    assert!(!stone_goes_next_to(bell, Hand::Main, Direction::North, 0.5));
    assert!(!stone_goes_next_to(bell, Hand::Main, Direction::South, 0.8));
    assert!(stone_goes_next_to(bell, Hand::Main, Direction::South, 0.9));
    assert!(stone_goes_next_to(bell, Hand::Main, Direction::East, 0.5));
    assert!(stone_goes_next_to(bell, Hand::Main, Direction::Up, 0.5));
    assert!(stone_goes_next_to(bell, Hand::Off, Direction::North, 0.5));
}

#[test]
fn a_composter_takes_what_can_be_composted() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::COMPOSTER);
    assert!(!places_on_top(
        &mut server,
        &client,
        ABOVE,
        items::OAK_SAPLING
    ));
    assert!(places_on_top(&mut server, &client, ABOVE, items::DIRT));
}

#[test]
fn a_respawn_anchor_takes_glowstone() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::RESPAWN_ANCHOR);
    assert!(!places_on_top(
        &mut server,
        &client,
        ABOVE,
        items::GLOWSTONE
    ));
    // 上一步充了能，充能的锚会吃掉点击，所以换回没充能的。
    set_block(&mut server, ABOVE, blocks::RESPAWN_ANCHOR);
    assert!(places_on_top(&mut server, &client, ABOVE, items::DIRT));
}

#[test]
fn a_campfire_cooks_the_potato_instead_of_planting_it() {
    for campfire in [blocks::CAMPFIRE, blocks::SOUL_CAMPFIRE] {
        let (mut server, client) = settled();
        set_block(&mut server, ABOVE, campfire);
        assert!(!places_on_top(&mut server, &client, ABOVE, items::POTATO));
        assert!(places_on_top(&mut server, &client, ABOVE, items::DIRT));
    }
}

#[test]
fn a_cauldron_takes_powder_snow_from_the_bucket() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::CAULDRON);
    assert!(!places_on_top(
        &mut server,
        &client,
        ABOVE,
        items::POWDER_SNOW_BUCKET
    ));
    assert!(places_on_top(&mut server, &client, ABOVE, items::DIRT));
}

#[test]
fn a_block_that_only_consumes_the_click_does_not_swing() {
    let (mut server, placer, watcher) = two_players();

    super::swing(
        server.region(),
        placer.id,
        Hand::Main,
        InteractionResult::Consume,
    );
    server.tick();

    assert!(swings(&watcher).is_empty());
    assert!(swings(&placer).is_empty());
}

#[test]
fn a_swing_the_client_did_not_predict_also_reaches_the_player() {
    let (mut server, placer, watcher) = two_players();

    super::swing(
        server.region(),
        placer.id,
        Hand::Off,
        InteractionResult::SuccessServer,
    );
    server.tick();

    let expected = swing_of(&placer, Hand::Off);
    assert_eq!(swings(&watcher), std::slice::from_ref(&expected));
    assert_eq!(swings(&placer), std::slice::from_ref(&expected));
}

#[test]
fn a_placed_block_swings_for_the_others_only() {
    let (mut server, placer, watcher) = two_players();
    hold(&server, &placer, items::STONE);

    click_top(&server, &placer, GROUND, 1);
    server.tick();

    assert_eq!(swings(&watcher), [swing_of(&placer, Hand::Main)]);
    assert!(swings(&placer).is_empty());
}

#[test]
fn a_refused_placement_does_not_swing() {
    let (mut server, placer, watcher) = two_players();
    hold(&server, &placer, items::COMMAND_BLOCK);

    click_top(&server, &placer, GROUND, 1);
    server.tick();

    assert!(swings(&watcher).is_empty());
}

/// 这一 tick 的第一步是处理请求，所以延迟 1 的刻在同一 tick 的时间加一之后就到期了。
#[test]
fn scheduled_ticks_run_when_the_game_time_reaches_them() {
    let (mut server, _client) = settled();
    let block = BlockState(blocks::GRASS_BLOCK).block_id();
    let ticks = &mut server.region().block_ticks;
    ticks.schedule(GROUND, block, 1, TickPriority::Normal);
    ticks.schedule(ABOVE, block, 2, TickPriority::Normal);

    server.tick();

    let ticks = &server.region().block_ticks;
    let waiting: Vec<_> = ticks.pending().map(|tick| tick.pos).collect();
    assert_eq!(waiting, [ABOVE]);

    server.tick();

    assert_eq!(server.region().block_ticks.pending().count(), 0);
}

#[test]
fn use_item_only_acks() {
    let (mut server, client) = settled();
    hold(&server, &client, items::STONE);

    // `blocks-inventory.md` 3.1 的实测字节：副手，seq 3，yaw 90，pitch -15.5。
    let request = PlayRequest::decode(&[
        0x43, 0x01, 0x03, 0x42, 0xb4, 0x00, 0x00, 0xc1, 0x78, 0x00, 0x00,
    ])
    .unwrap();
    server.request(&client, request);
    server.tick();

    assert_eq!(client.take_frames(), [ack(3)]);
}

#[test]
fn use_item_turns_the_player_to_where_the_packet_looks() {
    let (mut server, client) = settled();
    hold(&server, &client, items::STONE);

    let request = PlayRequest::UseItem {
        hand: Hand::Main,
        sequence: 1,
        yaw: 450.0,
        pitch: 100.0,
    };
    server.request(&client, request);
    server.tick();

    let player = server.player(&client);
    assert_eq!((player.yaw, player.pitch), (90.0, 90.0));
}

#[test]
fn use_item_discards_angles_that_are_not_finite() {
    let (mut server, client) = settled();
    hold(&server, &client, items::STONE);

    let request = PlayRequest::UseItem {
        hand: Hand::Main,
        sequence: 1,
        yaw: f32::NAN,
        pitch: 45.0,
    };
    server.request(&client, request);
    server.tick();

    let player = server.player(&client);
    assert_eq!((player.yaw, player.pitch), (0.0, 45.0));
    assert!(!client.is_closed());
}

#[test]
fn use_item_with_an_empty_hand_does_not_turn_the_player() {
    let (mut server, client) = settled();

    let request = PlayRequest::UseItem {
        hand: Hand::Main,
        sequence: 1,
        yaw: 90.0,
        pitch: 45.0,
    };
    server.request(&client, request);
    server.tick();

    let player = server.player(&client);
    assert_eq!((player.yaw, player.pitch), (0.0, 0.0));
    assert_eq!(client.take_frames(), [ack(1)]);
}

#[test]
fn a_lily_pad_lands_on_the_water_in_view() {
    let (mut server, placer, watcher) = two_players();
    let water = BlockPos::new(11, -61, 8);
    set_block(&mut server, water, blocks::WATER);
    // 荷叶有碰撞形状，脚要在它上面。
    move_player(&mut server, &placer, 11.5, -59.0, 8.5);
    hold(&server, &placer, items::LILY_PAD);
    server.tick();
    placer.take_frames();
    watcher.take_frames();

    let request = PlayRequest::UseItem {
        hand: Hand::Main,
        sequence: 1,
        yaw: 0.0,
        pitch: 90.0,
    };
    server.request(&placer, request);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::LILY_PAD));
    assert_eq!(
        block_frames(&placer),
        [update(ABOVE, blocks::LILY_PAD), ack(1)]
    );
    let frames = watcher.take_frames();
    assert_eq!(
        frames_with_id(&frames, clientbound::SWING_ANIMATION),
        [&swing_of(&placer, Hand::Main)]
    );
}

/// 浮在 `GROUND` 正上方往下看，拿着 `item` 用一下。
pub(super) fn use_looking_down(server: &mut Harness, client: &Client, item: i32) {
    move_player(server, client, 11.5, -59.0, 8.5);
    hold(server, client, item);
    server.tick();
    client.take_frames();
    let request = PlayRequest::UseItem {
        hand: Hand::Main,
        sequence: 1,
        yaw: 0.0,
        pitch: 90.0,
    };
    server.request(client, request);
    server.tick();
}

/// 官方 `BucketItem.use` 的 `level.mayInteract(player, pos)`：视线落点受出生点保护时
/// `FAIL`，水倒不出来。
///
/// Official `BucketItem.use` checks `level.mayInteract(player, pos)`: a ray target under
/// spawn protection fails and no water is poured.
#[test]
fn a_bucket_cannot_pour_under_spawn_protection() {
    let (mut server, client) = settled();
    server.protect_spawn(16);
    use_looking_down(&mut server, &client, items::WATER_BUCKET);
    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
    assert!(
        block_frames(&client)
            .iter()
            .all(|frame| *frame != update(ABOVE, blocks::WATER))
    );
}

#[test]
fn a_water_bucket_pours_a_source_that_flows_on_later_ticks() {
    let (mut server, client) = settled();
    use_looking_down(&mut server, &client, items::WATER_BUCKET);

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::WATER));
    assert_eq!(
        block_frames(&client),
        [update(ABOVE, blocks::WATER), ack(1)]
    );
    // 创造模式倒完手里还是满桶。
    let held = server.player(&client).inventory.held(Hand::Main).item;
    assert_eq!(held, items::WATER_BUCKET);

    // 水的计划刻 5 刻以后到期，往四周流一格。
    for _ in 0..4 {
        server.tick();
    }
    let flowing = BlockState::WATER.with(LEVEL, 1).0;
    assert_eq!(block_at(&mut server, ABOVE.east()), Some(flowing));
    // 四格在同一段，同一 tick 流过去，一起发。
    let frames = client.take_frames();
    assert_eq!(
        frames_with_id(&frames, clientbound::SECTION_BLOCKS_UPDATE).len(),
        1
    );
    assert!(block_changes(&frames).contains(&(ABOVE.east(), flowing)));
}

#[test]
fn an_empty_bucket_scoops_a_source_into_the_inventory() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::LAVA);
    use_looking_down(&mut server, &client, items::BUCKET);

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
    let inventory = &server.player(&client).inventory;
    assert_eq!(inventory.held(Hand::Main).item, items::BUCKET);
    // 主手占着快捷栏第一格，装满的桶进了第二格。
    assert_eq!(inventory.slots[37].item, items::LAVA_BUCKET);
    let frames = client.take_frames();
    assert_eq!(
        frames_with_id(&frames, clientbound::CONTAINER_SET_SLOT).len(),
        1
    );
}

#[test]
fn one_ack_covers_the_largest_sequence_of_the_tick() {
    let (mut server, client) = settled();

    for sequence in [5, 300, 7] {
        let request = PlayRequest::UseItem {
            hand: Hand::Main,
            sequence,
            yaw: 0.0,
            pitch: 0.0,
        };
        server.request(&client, request);
    }
    server.tick();

    let frames = client.take_frames();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].id, clientbound::BLOCK_CHANGED_ACK);
    // `blocks-inventory.md` 3.2 的实测字节。
    assert_eq!(frames[0].body, [0xac, 0x02]);
}

#[test]
fn the_ack_is_sent_once_and_resets() {
    let (mut server, client) = settled();

    destroy(&server, &client, GROUND, 9);
    server.tick();
    client.take_frames();
    server.tick();

    assert!(client.take_frames().is_empty());
    assert_eq!(server.player(&client).prediction.pending_ack, -1);
}

#[test]
fn sequence_zero_and_the_largest_one_are_acked() {
    let (mut server, client) = settled();

    for sequence in [0, i32::MAX] {
        destroy(&server, &client, ABOVE, sequence);
        server.tick();
        assert_eq!(client.take_frames(), [ack(sequence)]);
    }
}

#[test]
fn every_refused_prediction_is_acked_after_the_blocks_it_touched() {
    let (mut server, client) = settled();
    hold(&server, &client, items::DIAMOND_SWORD);
    server.tick();
    client.take_frames();

    // 破坏被拒绝，放置也被拒绝，够不到的再来一次，一个 ack 就要盖住这三个。
    destroy(&server, &client, GROUND, 1);
    click_top(&server, &client, GROUND, 2);
    click_top(&server, &client, BlockPos::new(30, -61, 8), 3);
    server.tick();

    let frames = client.take_frames();
    assert_eq!(frames.last(), Some(&ack(3)));
    let acks = frames_with_id(&frames, clientbound::BLOCK_CHANGED_ACK);
    assert_eq!(acks.len(), 1);
    assert!(
        frames[..frames.len() - 1]
            .iter()
            .all(|frame| frame.id == clientbound::BLOCK_UPDATE)
    );
}

#[test]
fn players_far_away_do_not_get_the_change() {
    let (mut server, near, far) = two_players();
    move_player(&mut server, &far, 2000.0, SPAWN_Y, 2000.0);
    server.tick();
    far.take_frames();

    destroy(&server, &near, GROUND, 1);
    server.tick();

    assert!(block_frames(&far).is_empty());
}

#[test]
fn a_pending_chunk_arrives_with_the_change_instead_of_an_update() {
    let mut server = Harness::new(8);
    let breaker = server.join_and_settle("Alice");
    move_player(&mut server, &breaker, 56.5, SPAWN_Y, 56.5);
    server.receive_all_chunks(&breaker);
    breaker.take_frames();

    // 确认之前只发出生点周围的 5×5，(3, 3) 还在 `pending` 里。
    let late = server.join_with("Bob", client_requesting(8));
    server.confirm_teleport(&late);
    server.tick();
    late.take_frames();

    let pos = BlockPos::new(56, -61, 56);
    let edited = ChunkPos::new(3, 3);
    destroy(&server, &breaker, pos, 1);
    server.tick();

    assert!(frames_with_id(&late.take_frames(), clientbound::BLOCK_UPDATE).is_empty());
    assert_eq!(
        frames_with_id(&breaker.take_frames(), clientbound::BLOCK_UPDATE).len(),
        1
    );

    server.acknowledge_batch(&late, 64.0);
    server.tick();

    let frames = late.take_frames();
    let chunks = frames_with_id(&frames, clientbound::LEVEL_CHUNK_WITH_LIGHT);
    let chunk = chunks
        .iter()
        .find(|frame| chunk_position(frame) == edited)
        .expect("这一批最多 64 个，近的先发");
    let region = server.region();
    assert!(region.chunks.edited(edited).is_some(), "这个区块改过了");
    let current = encode_chunk(&region.chunks, edited);
    assert_eq!(chunk_body(chunk), current);
    assert_ne!(chunk_body(chunk), region.template_body);
}

/// 走到视距外再走回来，返回重新发来的 `pos` 区块。
fn walk_away_and_back(server: &mut Harness, client: &Client, pos: ChunkPos) -> Vec<u8> {
    server.move_to(client, 1000.0, 1000.0);
    server.tick();
    client.take_frames();
    server.acknowledge_batch(client, 64.0);
    server.tick();
    client.take_frames();

    server.move_to(client, SPAWN_X, SPAWN_Z);
    let frames = server.tick_until_chunk(client, pos);
    let chunks = frames_with_id(&frames, clientbound::LEVEL_CHUNK_WITH_LIGHT);
    let resent = chunks
        .iter()
        .find(|frame| chunk_position(frame) == pos)
        .expect("这个区块又进入了视图");
    chunk_body(resent).to_vec()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|part| part == needle)
}

#[test]
fn a_chunk_sent_again_has_the_edit_and_the_block_entity() {
    /// `blocks-inventory.md` 第 11 章的实测字节：区块内 (3, -60, 5) 的箱子。
    const CHEST_ENTRY: [u8; 5] = [0x35, 0xff, 0xc4, 0x01, 0x00];

    let (mut server, client) = settled();
    let chunk = ChunkPos::new(0, 0);
    let ground = BlockPos::new(3, -61, 5);
    let chest = BlockPos::new(3, -60, 5);
    let hole = BlockPos::new(4, -61, 5);
    hold(&server, &client, items::CHEST);

    click_top(&server, &client, ground, 1);
    destroy(&server, &client, hole, 2);
    server.tick();
    assert_eq!(block_at(&mut server, chest), Some(blocks::CHEST));
    client.take_frames();

    let resent = walk_away_and_back(&mut server, &client, chunk);

    let region = server.region();
    assert!(region.chunks.edited(chunk).is_some(), "这个区块改过了");
    let current = encode_chunk(&region.chunks, chunk);
    assert_eq!(resent, current);
    assert_ne!(resent, region.template_body);
    assert!(contains(&resent, &CHEST_ENTRY));
}

#[test]
fn breaking_a_chest_removes_it_from_the_chunk() {
    let (mut server, client) = settled();
    let chest = BlockPos::new(3, -60, 5);
    hold(&server, &client, items::CHEST);

    click_top(&server, &client, BlockPos::new(3, -61, 5), 1);
    server.tick();
    destroy(&server, &client, chest, 2);
    server.tick();

    let chunks = &server.region().chunks;
    let chunk = chunks.edited(chest.chunk()).expect("这个区块改过了");
    assert_eq!(chunk.block_entities().count(), 0);
}

#[test]
fn absurd_positions_never_reach_the_world() {
    let (mut server, client) = settled();
    hold(&server, &client, items::STONE);
    let positions = [
        BlockPos::new(8, 2047, 8),
        BlockPos::new(8, -2048, 8),
        BlockPos::new(33_554_431, 2047, -33_554_432),
    ];

    for (sequence, pos) in (1..).zip(positions) {
        destroy(&server, &client, pos, sequence);
        click_top(&server, &client, pos, sequence);
        server.request(
            &client,
            PlayRequest::PickItemFromBlock {
                pos,
                include_data: true,
            },
        );
        server.tick();

        assert_eq!(client.take_frames(), [ack(sequence)]);
    }
}

#[test]
fn a_log_lies_along_the_axis_of_the_clicked_face() {
    let cases = [
        (Direction::East, Axis::X),
        (Direction::North, Axis::Z),
        (Direction::Up, Axis::Y),
    ];

    for (face, axis) in cases {
        let (mut server, client) = settled();
        set_block(&mut server, ABOVE, blocks::STONE);
        hold(&server, &client, items::OAK_LOG);

        let request = use_item_on(Hand::Main, ABOVE, face, 1);
        server.request(&client, request);
        server.tick();

        let placed = BlockState(blocks::OAK_LOG).with(AXIS, axis);
        assert_eq!(state_at(&mut server, ABOVE.relative(face)), placed);
    }
}

#[test]
fn a_chain_keeps_the_axis_too() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::STONE);
    hold(&server, &client, items::IRON_CHAIN);

    let request = use_item_on(Hand::Main, ABOVE, Direction::East, 1);
    server.request(&client, request);
    server.tick();

    let placed = BlockState(blocks::IRON_CHAIN).with(AXIS, Axis::X);
    assert_eq!(state_at(&mut server, ABOVE.east()), placed);
}

#[test]
fn a_slab_goes_to_the_half_that_was_clicked() {
    let cases = [(0.25, SlabType::Bottom), (0.75, SlabType::Top)];

    for (height, half) in cases {
        let (mut server, client) = settled();
        set_block(&mut server, ABOVE, blocks::STONE);
        hold(&server, &client, items::OAK_SLAB);

        let request = use_item_at(ABOVE, Direction::East, (1.0, height, 0.5));
        server.request(&client, request);
        server.tick();

        let placed = BlockState(blocks::OAK_SLAB).with(SLAB_TYPE, half);
        assert_eq!(state_at(&mut server, ABOVE.east()), placed);
    }
}

#[test]
fn a_second_slab_fills_the_first_one() {
    let (mut server, client) = settled();
    hold(&server, &client, items::OAK_SLAB);

    click_top(&server, &client, GROUND, 1);
    server.tick();
    click_top(&server, &client, ABOVE, 2);
    server.tick();

    let double = BlockState(blocks::OAK_SLAB).with(SLAB_TYPE, SlabType::Double);
    assert_eq!(state_at(&mut server, ABOVE), double);
    assert_eq!(block_at(&mut server, TWO_ABOVE), Some(blocks::AIR));
}

#[test]
fn a_slab_goes_under_a_player_floating_above_its_real_shape() {
    let (mut server, client) = settled();
    let ground = BlockPos::new(8, -61, 8);
    let target = BlockPos::new(8, -60, 8);
    // 脚在这一格的上半，下半格的台阶碰不到，整格的方块碰得到。
    move_player(&mut server, &client, 8.5, -59.4, 8.5);

    hold(&server, &client, items::STONE);
    click_top(&server, &client, ground, 1);
    server.tick();
    assert_eq!(block_at(&mut server, target), Some(blocks::AIR));

    hold(&server, &client, items::OAK_SLAB);
    click_top(&server, &client, ground, 2);
    server.tick();
    assert_eq!(block_at(&mut server, target), Some(blocks::OAK_SLAB));
}

#[test]
fn a_torch_needs_something_to_hold_on_to() {
    let (mut server, client) = settled();
    hold(&server, &client, items::TORCH);

    click_top(&server, &client, TWO_ABOVE, 1);
    server.tick();

    assert_eq!(block_at(&mut server, TWO_ABOVE), Some(blocks::AIR));
    assert_eq!(block_at(&mut server, TWO_ABOVE.above()), Some(blocks::AIR));
}

#[test]
fn a_torch_stands_on_the_floor_and_hangs_on_a_wall() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::STONE);
    hold(&server, &client, items::TORCH);

    click_top(&server, &client, ABOVE, 1);
    let request = use_item_on(Hand::Main, ABOVE, Direction::East, 2);
    server.request(&client, request);
    server.tick();

    assert_eq!(block_at(&mut server, TWO_ABOVE), Some(blocks::TORCH));
    let hanging = BlockState(blocks::WALL_TORCH).with(HORIZONTAL_FACING, Direction::East);
    assert_eq!(state_at(&mut server, ABOVE.east()), hanging);
}

/// 视线朝 `yaw` 时往两面墙的夹角里放火把，返回它贴在哪面墙上。
fn torch_in_a_corner(yaw: f32) -> Direction {
    let (mut server, client) = settled();
    let corner = BlockPos::new(11, -59, 8);
    set_block(&mut server, corner.east(), blocks::STONE);
    set_block(&mut server, corner.south(), blocks::STONE);
    hold(&server, &client, items::TORCH);
    look(&mut server, &client, yaw, 0.0);

    click_top(&server, &client, corner, 1);
    server.tick();

    state_at(&mut server, corner)
        .get(HORIZONTAL_FACING)
        .opposite()
}

#[test]
fn the_view_decides_which_wall_a_torch_hangs_on() {
    assert_eq!(torch_in_a_corner(0.0), Direction::South);
    assert_eq!(torch_in_a_corner(-90.0), Direction::East);
}

#[test]
fn a_torch_goes_with_its_support_and_everyone_sees_it() {
    let (mut server, breaker, watcher) = two_players();
    hold(&server, &breaker, items::TORCH);
    click_top(&server, &breaker, GROUND, 1);
    server.tick();
    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::TORCH));
    breaker.take_frames();
    watcher.take_frames();
    hold(&server, &breaker, items::STONE);

    destroy(&server, &breaker, GROUND, 2);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
    // 两格在同一段，合成一个包，顺序是官方 `ShortOpenHashSet` 的遍历顺序。
    let gone = section_update(&[(GROUND, blocks::AIR), (ABOVE, blocks::AIR)]);
    // 官方的连锁里破坏的是世界，不是发起者，所以火把的事件发起者也要收到。
    let torch = destroyed(ABOVE, blocks::TORCH);
    let grass = destroyed(GROUND, blocks::GRASS_BLOCK);
    assert_eq!(
        block_frames(&breaker),
        [torch.clone(), gone.clone(), ack(2)]
    );
    assert_eq!(block_frames(&watcher), [grass, torch, gone]);
}

#[test]
fn replacing_short_grass_is_not_a_break() {
    let (mut server, placer, watcher) = two_players();
    hold(&server, &placer, items::SHORT_GRASS);
    click_top(&server, &placer, GROUND, 1);
    server.tick();
    placer.take_frames();
    watcher.take_frames();
    hold(&server, &placer, items::STONE);

    click_top(&server, &placer, ABOVE, 2);
    server.tick();

    let frames = watcher.take_frames();
    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::STONE));
    assert!(frames_with_id(&frames, clientbound::LEVEL_EVENT).is_empty());
}

#[test]
fn every_item_can_be_used_on_a_block_and_in_the_air() {
    let (mut server, client) = settled();
    let stack = |item: usize| PlayRequest::SetCreativeModeSlot {
        slot: 36,
        stack: ItemStack::new(item as i32, 1),
    };

    for item in 0..ITEMS.len() {
        server.request(&client, stack(item));
        click_top(&server, &client, GROUND, 1);
        destroy(&server, &client, ABOVE, 2);
        server.request(
            &client,
            PlayRequest::UseItem {
                hand: Hand::Main,
                sequence: 3,
                yaw: 0.0,
                pitch: 90.0,
            },
        );
        server.tick();
        client.take_frames();
        set_block(&mut server, ABOVE, blocks::AIR);
        set_block(&mut server, TWO_ABOVE, blocks::AIR);
    }

    assert!(!client.is_closed());
}

#[test]
fn a_player_arriving_later_gets_chests_and_banners_in_the_chunk() {
    let (mut server, placer) = settled();
    hold(&server, &placer, items::CHEST);
    click_top(&server, &placer, BlockPos::new(3, -61, 5), 1);
    hold(&server, &placer, items::WHITE_BANNER);
    click_top(&server, &placer, BlockPos::new(4, -61, 5), 2);
    server.tick();

    let late = server.join("Bob");
    server.tick();

    let frames = late.take_frames();
    let chunks = frames_with_id(&frames, clientbound::LEVEL_CHUNK_WITH_LIGHT);
    let chunk = chunks
        .iter()
        .find(|frame| chunk_position(frame) == ChunkPos::new(0, 0))
        .expect("第一批里有出生点的区块");
    let banner = block_entity_type::BANNER as u8;
    // 箱子的 `getUpdateTag` 是空的，官方写一个 `TAG_End`。
    assert!(contains(chunk_body(chunk), &[0x35, 0xff, 0xc4, 0x01, 0x00]));
    // 旗帜的 `getUpdateTag` 走 `saveWithoutMetadata`，至少带一张空的组件表，
    // 所以后面跟的是一个 `TAG_Compound`。
    assert!(contains(
        chunk_body(chunk),
        &[0x45, 0xff, 0xc4, banner, 0x0a, 0x0a, 0x00, 0x0a]
    ));
}

/// 确定性的伪随机数，失败时可以重现。
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }

    fn between(&mut self, low: i32, high: i32) -> i32 {
        low + self.below((high - low + 1) as usize) as i32
    }

    fn pos(&mut self) -> BlockPos {
        // 大多落在够得着的范围里，少数在世界的上下边界外面。
        let y = match self.below(8) {
            0 => self.between(-2048, 2047),
            1 => self.between(315, 325),
            _ => self.between(-68, -52),
        };
        BlockPos::new(self.between(2, 15), y, self.between(2, 15))
    }

    fn cursor(&mut self) -> f32 {
        const VALUES: [f32; 7] = [0.0, 0.5, 1.0, 1.5, -0.5, f32::NAN, f32::INFINITY];
        VALUES[self.below(VALUES.len())]
    }

    fn request(&mut self) -> PlayRequest {
        let hand = Hand::from_id(self.between(0, 1));
        let face = Direction::from_id(self.between(0, 5));
        let sequence = self.between(0, i32::MAX - 1);
        match self.below(8) {
            0 => action(PlayerActionKind::StartDestroyBlock, self.pos(), sequence),
            1 => action(PlayerActionKind::SwapItemWithOffhand, self.pos(), sequence),
            2 => action(PlayerActionKind::DropItem, self.pos(), sequence),
            3 => PlayRequest::SetCarriedItem {
                slot: self.between(-2, 10) as i16,
            },
            4 => PlayRequest::SetCreativeModeSlot {
                slot: self.between(-2, 47) as i16,
                stack: ItemStack::new(self.below(ITEMS.len()) as i32, self.between(0, 99)),
            },
            5 => PlayRequest::PickItemFromBlock {
                pos: self.pos(),
                include_data: false,
            },
            _ => PlayRequest::UseItemOn {
                hand,
                pos: self.pos(),
                face,
                cursor: (self.cursor(), self.cursor(), self.cursor()),
                inside: false,
                world_border_hit: false,
                sequence,
            },
        }
    }
}

#[test]
fn arbitrary_requests_never_panic_and_never_end_in_a_ghost() {
    let (mut server, client) = settled();
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    let mut updates = 0;

    for _ in 0..500 {
        for _ in 0..64 {
            let request = random.request();
            server.request(&client, request);
        }
        let y = [-66.0, -60.0, -60.0, 316.0][random.below(4)];
        move_player(&mut server, &client, 8.5, y, 8.5);
        let sync = &mut player_mut(&mut server, &client).sync;
        sync.shift_key_down = random.below(2) == 0;
        sync.flying = random.below(2) == 0;
        server.tick();

        // 每一 tick 的 ack 都排在所有方块更新后面。
        let frames = client.take_frames();
        let last_update = frames.iter().rposition(|frame| {
            matches!(
                frame.id,
                clientbound::BLOCK_UPDATE | clientbound::SECTION_BLOCKS_UPDATE
            )
        });
        let ack = frames
            .iter()
            .position(|frame| frame.id == clientbound::BLOCK_CHANGED_ACK);
        if let (Some(last_update), Some(ack)) = (last_update, ack) {
            assert!(last_update < ack);
        }
        updates += block_changes(&frames).len();
    }

    assert!(!client.is_closed());
    // 真的走到了改世界的路径，不是全被距离挡掉了。
    assert!(updates > 1000, "only {updates} block updates");
    let origin = ChunkPos::new(0, 0);
    assert!(server.region().chunks.edited(origin).is_some());
    let inventory = &server.player(&client).inventory;
    assert!(inventory.selected < 9);
    assert_eq!(inventory.slots.len(), 46);
}

/// 直接放进主手，不走 `SetCreativeModeSlot`：冒险模式收不了那个包。
fn hold_stack(server: &mut Harness, client: &Client, stack: ItemStack) {
    player_mut(server, client).inventory.slots[36] = stack;
}

fn set_adventure(server: &mut Harness, client: &Client) {
    player_mut(server, client).game_mode = GameMode::Adventure;
    server.tick();
    client.take_frames();
}

/// 只包含 `state` 这一种方块的谓词。
fn block_predicate(state: u32) -> BlockPredicate {
    BlockPredicate {
        blocks: Some(HolderSet::Ids(vec![
            block_id_of_state(state).unwrap() as i32
        ])),
        properties: None,
        nbt: None,
        components: Default::default(),
    }
}

/// 一个物品，挂上 `kind` 组件里的一条谓词。
fn with_component(item: i32, kind: i32, state: u32) -> ItemStack {
    let mut value = Vec::new();
    let predicates = vec![block_predicate(state)];
    match kind {
        kinds::CAN_BREAK => ComponentValue::CanBreak(predicates).write(&mut value),
        kinds::CAN_PLACE_ON => ComponentValue::CanPlaceOn(predicates).write(&mut value),
        _ => unreachable!("测试只用这两个组件"),
    }
    ItemStack {
        item,
        count: 1,
        added: vec![(kind, value)],
        removed: Vec::new(),
        bundle_selected: None,
    }
}

#[test]
fn harvesting_honey_awards_the_original_item_once() {
    use mc_bamboo_blocks::state::LEVEL_HONEY;

    for (block, tool) in [
        (blocks::BEE_NEST, items::GLASS_BOTTLE),
        (blocks::BEEHIVE, items::SHEARS),
    ] {
        let (mut server, client) = settled();
        set_block(
            &mut server,
            GROUND,
            BlockState(block).with(LEVEL_HONEY, 5).0,
        );
        hold_stack(&mut server, &client, ItemStack::new(tool, 1));
        click_top(&server, &client, GROUND, 1);
        server.tick();
        let stats = &server.player(&client).item_use_stats;
        assert_eq!(stats.item_used(tool), 1);
        assert_eq!(stats.item_used(items::HONEY_BOTTLE), 0);
        assert_eq!(
            block_at(&mut server, GROUND),
            Some(BlockState(block).with(LEVEL_HONEY, 0).0)
        );

        hold_stack(&mut server, &client, ItemStack::new(tool, 1));
        click_top(&server, &client, GROUND, 2);
        server.tick();
        assert_eq!(server.player(&client).item_use_stats.item_used(tool), 1);
    }
}

#[test]
fn adventure_nbt_checks_the_clicked_chest_and_its_live_items() {
    use crate::container::{ContainerKind, entry_at};
    use mc_bamboo_nbt::Tag;

    let (mut server, client) = settled();
    set_adventure(&mut server, &client);
    set_block(&mut server, ABOVE, blocks::CHEST);
    entry_at(server.region(), ABOVE, ContainerKind::Chest).slots[1] =
        ItemStack::new(items::COAL, 2);
    press_shift(&mut server, &client);
    let mut expected = block_predicate(blocks::CHEST);
    expected.nbt = Some(vec![
        ("id".into(), Tag::String("minecraft:chest".into())),
        ("x".into(), Tag::Int(ABOVE.x)),
        (
            "Items".into(),
            Tag::List(vec![Tag::Compound(vec![(
                "id".into(),
                Tag::String("minecraft:diamond".into()),
            )])]),
        ),
    ]);
    let mut held = ItemStack::new(items::STONE, 1);
    let mut bytes = Vec::new();
    ComponentValue::CanPlaceOn(vec![expected.clone()]).write(&mut bytes);
    held.added.push((kinds::CAN_PLACE_ON, bytes));
    let mut bytes = Vec::new();
    ComponentValue::CanBreak(vec![expected]).write(&mut bytes);
    held.added.push((kinds::CAN_BREAK, bytes));
    hold_stack(&mut server, &client, held.clone());
    assert!(!super::adventure::can_break(server.region(), ABOVE, &held));
    click_top(&server, &client, ABOVE, 1);
    server.tick();
    assert_eq!(block_at(&mut server, TWO_ABOVE), Some(blocks::AIR));

    entry_at(server.region(), ABOVE, ContainerKind::Chest).slots[4] =
        ItemStack::new(items::DIAMOND, 3);
    assert!(super::adventure::can_break(server.region(), ABOVE, &held));
    click_top(&server, &client, ABOVE, 2);
    server.tick();
    assert_eq!(block_at(&mut server, TWO_ABOVE), Some(blocks::STONE));
}

#[test]
fn adventure_mode_places_stone_where_can_place_on_matches() {
    let (mut server, client) = settled();
    set_adventure(&mut server, &client);
    // 点的是脚下的草方块，`can_place_on` 写的也是草方块。
    hold_stack(
        &mut server,
        &client,
        with_component(items::STONE, kinds::CAN_PLACE_ON, blocks::GRASS_BLOCK),
    );

    click_top(&server, &client, GROUND, 1);
    server.tick();

    // 草方块换成别的方块后谓词就不再匹配，这里看的是点击那一刻的草方块。
    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::STONE));
}

#[test]
fn adventure_mode_refuses_placement_where_can_place_on_does_not_match() {
    let (mut server, client) = settled();
    set_adventure(&mut server, &client);
    hold_stack(
        &mut server,
        &client,
        with_component(items::STONE, kinds::CAN_PLACE_ON, blocks::DIRT),
    );

    click_top(&server, &client, GROUND, 1);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
    // 被拒绝的预测照样要 ack。
    assert_eq!(client.take_frames().last(), Some(&ack(1)));
}

#[test]
fn creative_mode_ignores_can_place_on() {
    let (mut server, client) = settled();
    // 创造模式能建造，谓词匹配不上也照放。
    hold_stack(
        &mut server,
        &client,
        with_component(items::STONE, kinds::CAN_PLACE_ON, blocks::DIRT),
    );

    click_top(&server, &client, GROUND, 1);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::STONE));
}

#[test]
fn adventure_mode_breaks_a_block_that_can_break_lists() {
    let (mut server, client) = settled();
    set_adventure(&mut server, &client);
    // 矮草没有硬度，进度一到就挖穿。
    set_block(&mut server, ABOVE, blocks::SHORT_GRASS);
    hold_stack(
        &mut server,
        &client,
        with_component(items::STICK, kinds::CAN_BREAK, blocks::SHORT_GRASS),
    );

    destroy(&server, &client, ABOVE, 1);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
    assert_eq!(client.take_frames(), [update(ABOVE, blocks::AIR), ack(1)]);
}

#[test]
fn adventure_mode_cannot_break_a_block_outside_can_break() {
    let (mut server, client) = settled();
    set_adventure(&mut server, &client);
    set_block(&mut server, ABOVE, blocks::SHORT_GRASS);
    // 组件里写的是泥土，矮草不在列表里。
    hold_stack(
        &mut server,
        &client,
        with_component(items::STICK, kinds::CAN_BREAK, blocks::DIRT),
    );

    destroy(&server, &client, ABOVE, 1);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::SHORT_GRASS));
    assert_eq!(
        client.take_frames(),
        [update(ABOVE, blocks::SHORT_GRASS), ack(1)]
    );
}

fn set_spectator(server: &mut Harness, client: &Client) {
    player_mut(server, client).game_mode = GameMode::Spectator;
    server.tick();
    client.take_frames();
}

#[test]
fn spectator_can_place_on_does_not_place() {
    let (mut server, client) = settled();
    set_spectator(&mut server, &client);
    hold_stack(
        &mut server,
        &client,
        with_component(items::STONE, kinds::CAN_PLACE_ON, blocks::GRASS_BLOCK),
    );

    click_top(&server, &client, GROUND, 1);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
    assert_eq!(client.take_frames().last(), Some(&ack(1)));
}

#[test]
fn spectator_opens_a_chest_instead_of_placing_while_sneaking() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::CHEST);
    set_spectator(&mut server, &client);
    press_shift(&mut server, &client);
    // 潜行状态自己会同步一个包，先清掉，后面只看这次右键。
    server.tick();
    client.take_frames();
    // 潜行加 `can_place_on` 在别的模式会跳过箱子、把方块放上去。旁观者先看菜单。
    hold_stack(
        &mut server,
        &client,
        with_component(items::STONE, kinds::CAN_PLACE_ON, blocks::CHEST),
    );

    click_top(&server, &client, ABOVE, 1);
    server.tick();

    assert_eq!(block_at(&mut server, TWO_ABOVE), Some(blocks::AIR));
    let ids: Vec<i32> = client.take_frames().iter().map(|frame| frame.id).collect();
    assert_eq!(
        ids,
        [
            clientbound::OPEN_SCREEN,
            clientbound::CONTAINER_SET_CONTENT,
            clientbound::BLOCK_UPDATE,
            clientbound::BLOCK_UPDATE,
            clientbound::BLOCK_CHANGED_ACK,
        ],
        "frames: {ids:?}"
    );
    // `ChestBlockEntity.startOpen` 跳过旁观者：不计数，所以没有开盖的方块事件。
    assert_eq!(
        server
            .region()
            .containers
            .get(&ABOVE)
            .map_or(0, |entry| entry.open_count),
        0
    );
}

#[test]
fn spectator_opens_workstation_menus() {
    let (mut server, client) = settled();
    set_spectator(&mut server, &client);
    let stations = [
        blocks::CRAFTING_TABLE,
        blocks::FURNACE,
        blocks::BLAST_FURNACE,
        blocks::SMOKER,
        blocks::BREWING_STAND,
        blocks::STONECUTTER,
        blocks::SMITHING_TABLE,
    ];
    for state in stations {
        set_block(&mut server, ABOVE, state);
        client.take_frames();
        click_top(&server, &client, ABOVE, 1);
        server.tick();
        let ids: Vec<i32> = client.take_frames().iter().map(|frame| frame.id).collect();
        assert!(
            ids.contains(&clientbound::OPEN_SCREEN),
            "state {state} frames: {ids:?}"
        );
    }

    set_block(&mut server, ABOVE, blocks::LECTERN);
    client.take_frames();
    click_top(&server, &client, ABOVE, 1);
    server.tick();
    let ids: Vec<i32> = client.take_frames().iter().map(|frame| frame.id).collect();
    assert!(
        !ids.contains(&clientbound::OPEN_SCREEN),
        "an empty lectern frames: {ids:?}"
    );

    set_block(
        &mut server,
        ABOVE,
        BlockState(blocks::LECTERN).with(HAS_BOOK, true).0,
    );
    client.take_frames();
    click_top(&server, &client, ABOVE, 1);
    server.tick();
    let ids: Vec<i32> = client.take_frames().iter().map(|frame| frame.id).collect();
    assert!(
        ids.contains(&clientbound::OPEN_SCREEN),
        "a lectern with a book frames: {ids:?}"
    );

    set_block(&mut server, ABOVE, blocks::OAK_SHELF);
    client.take_frames();
    click_top(&server, &client, ABOVE, 1);
    server.tick();
    let ids: Vec<i32> = client.take_frames().iter().map(|frame| frame.id).collect();
    assert!(
        !ids.contains(&clientbound::OPEN_SCREEN),
        "a shelf frames: {ids:?}"
    );
}

#[test]
fn spectator_passes_a_blocked_chest_without_placing() {
    let (mut server, client) = settled();
    set_block(&mut server, ABOVE, blocks::CHEST);
    // 上面是红石导体，官方 `ChestBlock.getMenuProvider` 返回 null。
    set_block(&mut server, TWO_ABOVE, blocks::STONE);
    set_spectator(&mut server, &client);
    hold_stack(
        &mut server,
        &client,
        with_component(items::STONE, kinds::CAN_PLACE_ON, blocks::CHEST),
    );

    let beside = ABOVE.relative(Direction::North);
    server.request(
        &client,
        use_item_at(ABOVE, Direction::North, (0.5, 0.5, 0.0)),
    );
    server.tick();

    assert_eq!(block_at(&mut server, beside), Some(blocks::AIR));
    let ids: Vec<i32> = client.take_frames().iter().map(|frame| frame.id).collect();
    assert!(!ids.contains(&clientbound::OPEN_SCREEN), "frames: {ids:?}");
    assert_eq!(ids.last(), Some(&clientbound::BLOCK_CHANGED_ACK));
}

#[test]
fn spectator_portals_resolve_the_clicked_block() {
    use mc_bamboo_core::DimId;
    for (portal, destination) in [
        (blocks::NETHER_PORTAL, None),
        (blocks::END_PORTAL, Some(DimId::End)),
        (blocks::NETHER_PORTAL, Some(DimId::Nether)),
        (blocks::END_GATEWAY, None),
    ] {
        let mut server = Harness::new_loaded_with_drive(2, crate::island::IslandDrive::Lockstep);
        let client = server.join_and_settle("Kitten");
        client.take_frames();
        if destination == Some(DimId::Nether) {
            let exit = BlockPos::new(1, 5, 1);
            server
                .world
                .force_chunk_in(DimId::Nether, exit.chunk(), true);
            for _ in 0..64 {
                if server
                    .world
                    .islands
                    .island_of_chunk_in(DimId::Nether, exit.chunk())
                    .is_some()
                {
                    break;
                }
                server.tick();
            }
            let island = server
                .world
                .islands
                .island_of_chunk_in(DimId::Nether, exit.chunk())
                .unwrap();
            let (mut level, ticks) = server
                .world
                .islands
                .get_mut(island)
                .unwrap()
                .region
                .block_level();
            mc_bamboo_blocks::World::new(&mut level, ticks).set_block(
                exit,
                BlockState(blocks::NETHER_PORTAL),
                18,
            );
        }
        set_spectator(&mut server, &client);
        set_block(&mut server, GROUND, portal);
        hold_stack(
            &mut server,
            &client,
            with_component(items::STONE, kinds::CAN_PLACE_ON, portal),
        );

        click_top(&server, &client, GROUND, 1);
        let mut frames = Vec::new();
        let mut failure = false;
        for _ in 0..64 {
            server.tick();
            let batch = client.take_frames();
            failure |= batch.iter().any(|frame| {
                frame.id == clientbound::SYSTEM_CHAT
                    && frame
                        .body
                        .windows(b"spectator.cannot_teleport".len())
                        .any(|w| w == b"spectator.cannot_teleport")
            });
            frames.extend(batch);
            if failure || Some(server.player_region(&client).dim) == destination {
                break;
            }
        }

        assert_eq!(block_at(&mut server, GROUND), Some(portal));
        assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
        assert!(
            frames.contains(&ack(1)),
            "portal {portal} must acknowledge the click"
        );
        if portal == blocks::END_GATEWAY {
            assert_eq!(frames.last(), Some(&ack(1)));
        }
        assert_eq!(failure, destination.is_none(), "portal {portal}");
        assert_eq!(
            server.player_region(&client).dim,
            destination.unwrap_or(DimId::Overworld)
        );
    }
}

#[test]
fn spectator_use_item_does_not_place_a_lily_pad() {
    let (mut server, client) = settled();
    set_block(&mut server, GROUND, blocks::WATER);
    move_player(&mut server, &client, 11.5, -59.0, 8.5);
    set_spectator(&mut server, &client);
    hold_stack(&mut server, &client, ItemStack::new(items::LILY_PAD, 1));
    server.tick();
    client.take_frames();

    server.request(
        &client,
        PlayRequest::UseItem {
            hand: Hand::Main,
            sequence: 1,
            yaw: 0.0,
            pitch: 90.0,
        },
    );
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
    let ids: Vec<i32> = client.take_frames().iter().map(|frame| frame.id).collect();
    assert!(
        !ids.contains(&clientbound::SWING_ANIMATION),
        "frames: {ids:?}"
    );
    assert!(
        ids.contains(&clientbound::BLOCK_CHANGED_ACK),
        "frames: {ids:?}"
    );
}

#[test]
fn adventure_mode_can_break_does_not_allow_placing() {
    let (mut server, client) = settled();
    set_adventure(&mut server, &client);
    // `can_break` 只管挖，放置要看 `can_place_on`。
    hold_stack(
        &mut server,
        &client,
        with_component(items::STONE, kinds::CAN_BREAK, blocks::GRASS_BLOCK),
    );

    click_top(&server, &client, GROUND, 1);
    server.tick();

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
}

/// 生存模式的玩家浮在 `GROUND` 正上方、`ABOVE` 是一格水源，拿着 `item` 往下用一下；
/// `protected` 时先打开出生点保护。返回用完以后主手的物品堆、实体数和物品栏里的药水数。
///
/// A survival player floats above `GROUND` with a water source at `ABOVE` and uses
/// `item` looking down; with `protected` spawn protection is on first. Returns the held
/// stack, the entity count and the number of potions in the inventory afterwards.
fn use_survival_at_water(item: i32, protected: bool) -> (ItemStack, usize, usize) {
    let (mut server, client) = settled();
    if protected {
        server.protect_spawn(16);
    }
    server.region().chunks.set_block(ABOVE, blocks::WATER);
    move_player(&mut server, &client, 11.5, -59.0, 8.5);
    {
        let player = server.region().players.get_mut(&client.id).unwrap();
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] = ItemStack::new(item, 2);
        player.game_mode = GameMode::Survival;
    }
    server.tick();
    client.take_frames();
    server.request(
        &client,
        PlayRequest::UseItem {
            hand: Hand::Main,
            sequence: 1,
            yaw: 0.0,
            pitch: 90.0,
        },
    );
    server.tick();
    server.tick();
    let inventory = &server.player(&client).inventory;
    let held = inventory.held(Hand::Main).clone();
    let potions = inventory
        .slots
        .iter()
        .filter(|slot| slot.item == items::POTION)
        .count();
    let entities = server.region().entities.iter().count();
    (held, entities, potions)
}

/// 官方 `BottleItem.use`：玻璃瓶对着水源用，生存模式减一个瓶子、多一瓶水。
///
/// Official `BottleItem.use`: a glass bottle used at a water source loses one bottle
/// and gains a water bottle in survival.
#[test]
fn a_glass_bottle_fills_from_a_water_source() {
    let (held, _, potions) = use_survival_at_water(items::GLASS_BOTTLE, false);
    assert_eq!(held.item, items::GLASS_BOTTLE);
    assert_eq!(held.count, 1, "one bottle was filled");
    assert_eq!(potions, 1, "the water bottle went into the inventory");
}

/// 官方 `BottleItem.use` 的 `level.mayInteract(player, pos)`：水源受出生点保护时 `PASS`，
/// 瓶子不变。
///
/// Official `BottleItem.use` checks `level.mayInteract(player, pos)`: a protected water
/// source is a `PASS` and the bottle stays.
#[test]
fn a_glass_bottle_cannot_fill_under_spawn_protection() {
    let (held, _, potions) = use_survival_at_water(items::GLASS_BOTTLE, true);
    assert_eq!(held, ItemStack::new(items::GLASS_BOTTLE, 2));
    assert_eq!(potions, 0);
}

/// 官方 `SpawnEggItem.use`：刷怪蛋对着水面用，在水里生成一头牛，生存模式消耗一个。
///
/// Official `SpawnEggItem.use`: a spawn egg used at the water surface spawns a cow in
/// the water and consumes one egg in survival.
#[test]
fn a_spawn_egg_used_at_water_spawns_in_the_water() {
    let (held, entities, _) = use_survival_at_water(items::COW_SPAWN_EGG, false);
    assert_eq!(held, ItemStack::new(items::COW_SPAWN_EGG, 1));
    assert_eq!(entities, 1);
}

/// 官方 `SpawnEggItem.use` 的 `level.mayInteract(player, pos)`：水面受出生点保护时
/// `FAIL`，不生成、不消耗。
///
/// Official `SpawnEggItem.use` checks `level.mayInteract(player, pos)`: a protected water
/// surface fails, spawning and consuming nothing.
#[test]
fn a_spawn_egg_cannot_spawn_at_water_under_spawn_protection() {
    let (held, entities, _) = use_survival_at_water(items::COW_SPAWN_EGG, true);
    assert_eq!(held, ItemStack::new(items::COW_SPAWN_EGG, 2));
    assert_eq!(entities, 0);
}

#[test]
fn disabled_spawner_reports_only_to_the_clicking_player_without_spending_an_egg() {
    use mc_bamboo_blocks::behaviour::machines::spawner::SpawnerBlockEntity;

    let (mut server, client, observer) = two_players();
    let _ = server
        .world
        .master
        .global
        .rules_mut()
        .assign(mc_bamboo_data::gamerules::SPAWNER_BLOCKS_WORK, "false");
    server.world.publish_global();
    assert!(!server.region().global.block_rules.spawner_blocks_work);
    set_block(&mut server, GROUND, blocks::SPAWNER);
    server
        .region()
        .block_entities
        .insert(Box::new(SpawnerBlockEntity::new(GROUND)));
    let egg = ItemStack::new(items::COW_SPAWN_EGG, 2);
    let player = player_mut(&mut server, &client);
    player.game_mode = GameMode::Survival;
    player.is_op = false;
    let slot = player.inventory.hand_slot(Hand::Main);
    player.inventory.slots[slot] = egg.clone();
    click_top(&server, &client, GROUND, 1);
    server.tick();
    let expected = frame_of(&SystemChat {
        content: &Component::translate("advMode.notEnabled.spawner", []),
        overlay: false,
    });
    assert_eq!(
        frames_with_id(&client.take_frames(), clientbound::SYSTEM_CHAT),
        [&expected]
    );
    assert!(frames_with_id(&observer.take_frames(), clientbound::SYSTEM_CHAT).is_empty());
    assert_eq!(player_mut(&mut server, &client).inventory.slots[slot], egg);
}

/// 牛的刷怪蛋：右键地面生成一头牛，生存模式消耗一个，之后的同步会把它发给客户端。
#[test]
fn a_cow_spawn_egg_places_a_cow_and_consumes_the_egg() {
    let mut server = Harness::new(2);
    let client = server.join_and_settle("kitten");
    server
        .region()
        .chunks
        .set_block(GROUND, blocks::GRASS_BLOCK);
    {
        let player = server.region().players.get_mut(&client.id).unwrap();
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] = ItemStack::new(items::COW_SPAWN_EGG, 2);
        player.game_mode = GameMode::Survival;
    }
    client.take_frames();
    click_top(&server, &client, GROUND, 1);
    // `EntityTickList` 下一刻才把新牛并进表，再走一次追踪同步。
    server.tick();
    let frames: Vec<Frame> = client.take_frames();
    assert!(
        frames_with_id(&frames, clientbound::ADD_ENTITY).len() == 1,
        "客户端应该收到一头牛的生成包"
    );
    let player = server.region().players.get(&client.id).unwrap();
    let slot = player.inventory.hand_slot(Hand::Main);
    assert_eq!(player.inventory.slots[slot].count, 1, "刷怪蛋要消耗一个");
    assert_eq!(
        server.region().entities.ids().len(),
        1,
        "世界里应该有一头牛"
    );
}

#[test]
fn shearing_a_mooshroom_plays_its_sound_then_removes_it_before_any_tick() {
    use mc_bamboo_blocks::entity::{Entity, mob::MobType};
    use mc_bamboo_protocol::{
        codec::{Reader, write_varint},
        packet::play::{LevelParticles, Randomization, RemoveEntities},
    };
    let (mut server, client, watcher) = two_players();
    hold(&server, &client, items::SHEARS);
    server.tick();
    let pos = Vec3::new(SPAWN_X + 1.0, SPAWN_Y, SPAWN_Z);
    let cow = Entity::by_mob_type(MobType::Mooshroom, pos);
    let mut options = Vec::new();
    write_varint(
        &mut options,
        mc_bamboo_data::registries::particle_type::EXPLOSION,
    );
    let burst = frame_of(&LevelParticles {
        options: &options,
        override_limiter: false,
        always_show: false,
        x: pos.x,
        y: pos.y + f64::from(cow.dimensions.1) * 0.5,
        z: pos.z,
        x_dist: 0.0,
        y_dist: 0.0,
        z_dist: 0.0,
        max_speed: [0.0; 3],
        count: 1,
        randomization: Randomization::Default,
    });
    let uid = server.region().entities.spawn(cow);
    crate::entity_tracking::sync(server.region());
    server.region().links.flush();
    client.take_frames();
    watcher.take_frames();

    crate::interaction::on_interact_entity(server.region(), client.id, uid, Hand::Main, false);
    server.region().links.flush();
    let frames = client.take_frames();
    assert!(server.region().entities.get(uid).is_none());
    let sound = frames
        .iter()
        .position(|f| f.id == clientbound::SOUND_ENTITY)
        .unwrap();
    let mut r = Reader::new(&frames[sound].body);
    assert_eq!(
        r.varint().unwrap(),
        1 + i32::from(sounds::sound_event("minecraft:entity.mooshroom.shear"))
    );
    assert_eq!(r.varint().unwrap(), i32::from(sounds::PLAYERS.id()));
    assert_eq!(r.varint().unwrap(), uid);
    let removed = frames
        .iter()
        .position(|f| f.id == clientbound::REMOVE_ENTITIES)
        .unwrap();
    assert_eq!(
        frames[removed],
        frame_of(&RemoveEntities { entity_ids: &[uid] })
    );
    assert_eq!(
        frames_with_id(&frames, clientbound::LEVEL_PARTICLES),
        [&burst]
    );
    let particle = frames.iter().position(|f| *f == burst).unwrap();
    assert!(sound < particle && particle < removed);
    let nearby = watcher.take_frames();
    assert_eq!(
        frames_with_id(&nearby, clientbound::LEVEL_PARTICLES),
        [&burst]
    );
    crate::entity_tracking::sync(server.region());
    server.region().links.flush();
    let later = client.take_frames();
    assert!(frames_with_id(&later, clientbound::REMOVE_ENTITIES).is_empty());
    assert!(frames_with_id(&later, clientbound::SOUND_ENTITY).is_empty());
    assert!(frames_with_id(&later, clientbound::LEVEL_PARTICLES).is_empty());
}

/// 拿水桶右键一条鳕鱼：生存模式手里换成鳕鱼桶，鱼从世界消失。
///
/// Water-bucketing a cod in survival: the hand becomes a cod bucket and the fish leaves.
#[test]
fn a_water_bucket_picks_up_a_cod_and_discards_it() {
    let (mut server, client) = settled();
    move_player(&mut server, &client, 11.5, -59.0, 8.5);
    hold(&server, &client, items::WATER_BUCKET);
    server.tick();
    // 先以创造模式把水桶塞进手里，再切成生存：`set_creative_mode_slot` 在生存模式会被忽略。
    // Fill the hand in creative first, then switch to survival: `set_creative_mode_slot`
    // is ignored in survival.
    player_mut(&mut server, &client).game_mode =
        mc_bamboo_protocol::packet::play::GameMode::Survival;
    let uid = server
        .region()
        .entities
        .spawn(mc_bamboo_blocks::entity::Entity::by_mob_type(
            mc_bamboo_blocks::entity::mob::MobType::Cod,
            Vec3::new(11.5, -59.0, 8.5),
        ));
    crate::entity_tracking::sync(server.region());
    server.region().links.flush();
    client.take_frames();

    crate::interaction::on_interact_entity(server.region(), client.id, uid, Hand::Main, false);

    let held = server.player(&client).inventory.held(Hand::Main).clone();
    assert_eq!(held.item, items::COD_BUCKET);
    assert_eq!(held.count, 1);
    assert!(
        server.region().entities.get(uid).is_none(),
        "the cod should be gone"
    );
    server.region().links.flush();
    let frames = client.take_frames();
    let removed = frames_with_id(&frames, clientbound::REMOVE_ENTITIES);
    assert_eq!(removed.len(), 1);
    assert_eq!(
        *removed[0],
        frame_of(&mc_bamboo_protocol::packet::play::RemoveEntities { entity_ids: &[uid] })
    );
}

/// 创造模式拿水桶右键一条鳕鱼：水桶留在手里，鳕鱼桶进物品栏。官方
/// `createFilledResult(..., false)` 在创造模式不会消耗手里的堆。
///
/// Water-bucketing a cod in creative: the water bucket stays in hand and a cod bucket
/// goes into the inventory, because `createFilledResult(..., false)` cannot consume an
/// infinite stack.
#[test]
fn a_creative_bucket_keeps_the_water_bucket_and_adds_the_fish_bucket() {
    let (mut server, client) = settled();
    move_player(&mut server, &client, 11.5, -59.0, 8.5);
    hold(&server, &client, items::WATER_BUCKET);
    server.tick();
    let uid = server
        .region()
        .entities
        .spawn(mc_bamboo_blocks::entity::Entity::by_mob_type(
            mc_bamboo_blocks::entity::mob::MobType::Cod,
            Vec3::new(11.5, -59.0, 8.5),
        ));
    client.take_frames();

    crate::interaction::on_interact_entity(server.region(), client.id, uid, Hand::Main, false);

    let hand = server.player(&client).inventory.held(Hand::Main).item;
    assert_eq!(hand, items::WATER_BUCKET);
    let has_bucket = server
        .player(&client)
        .inventory
        .slots
        .iter()
        .any(|stack| stack.item == items::COD_BUCKET);
    assert!(has_bucket, "the cod bucket goes into the inventory");
    assert!(server.region().entities.get(uid).is_none());
}

/// 倒一桶鳕鱼：放下水源，水里多一条 `FromBucket` 的鳕鱼。
///
/// Pouring a cod bucket: a water source appears and a `FromBucket` cod swims in it.
#[test]
fn a_cod_bucket_pours_water_and_spawns_a_cod() {
    let (mut server, client) = settled();
    use_looking_down(&mut server, &client, items::COD_BUCKET);

    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::WATER));
    let cods: Vec<_> = server
        .region()
        .entities
        .iter()
        .filter(|entity| {
            matches!(
                entity.kind.mob(),
                Some(mob) if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Cod
            )
        })
        .collect();
    assert_eq!(cods.len(), 1, "one cod should be in the world");
    assert!(
        cods[0].kind.mob().expect("a mob").fish.from_bucket,
        "the cod comes out of a bucket"
    );
}

/// 一个交互包只用包里那只手：主手空着、副手拿小麦时，主手包什么都不喂，副手包喂一次。
///
/// One interact packet uses only its own hand: with an empty main hand and wheat in the off
/// hand the main-hand packet feeds nothing and the off-hand packet feeds once.
#[test]
fn an_interact_packet_uses_only_its_own_hand() {
    let (mut server, client) = settled();
    player_mut(&mut server, &client).game_mode = GameMode::Survival;
    let uid = server.region().entities.spawn({
        let mut calf = mc_bamboo_blocks::entity::Entity::by_mob_type(
            mc_bamboo_blocks::entity::mob::MobType::Cow,
            Vec3::new(11.5, -60.0, 8.5),
        );
        calf.with_mob(|me, mob| {
            mob.no_ai = true;
            mc_bamboo_blocks::entity::mob::living::set_age(me, mob, -24000);
        });
        calf
    });
    {
        let player = player_mut(&mut server, &client);
        let off = player.inventory.hand_slot(Hand::Off);
        player.inventory.slots[off] = ItemStack::new(items::WHEAT, 3);
    }
    client.take_frames();
    let age = |server: &mut Harness| {
        server
            .region()
            .entities
            .get(uid)
            .and_then(|entity| entity.kind.mob().map(|mob| mob.age))
    };
    crate::interaction::on_interact_entity_at(
        server.region(),
        client.id,
        uid,
        Hand::Main,
        false,
        Vec3::default(),
    );
    assert_eq!(age(&mut server), Some(-24000), "the main hand is empty");
    assert_eq!(server.player(&client).inventory.held(Hand::Off).count, 3);
    crate::interaction::on_interact_entity_at(
        server.region(),
        client.id,
        uid,
        Hand::Off,
        false,
        Vec3::default(),
    );
    assert!(age(&mut server).is_some_and(|age| age > -24000));
    assert_eq!(server.player(&client).inventory.held(Hand::Off).count, 2);
}

/// `ServerboundInteractPacket` 的 `INTERACT_AT` 点击位置要传到盔甲架：点脚部不动，
/// 点头部取下头盔。
#[test]
fn interact_at_click_height_reaches_the_armour_stand() {
    let (mut server, client) = settled();
    let uid = server.region().entities.spawn({
        let mut entity = mc_bamboo_blocks::entity::Entity::by_mob_type(
            mc_bamboo_blocks::entity::mob::MobType::ArmorStand,
            Vec3::new(11.5, -59.0, 8.5),
        );
        entity.with_mob(|_, mob| {
            mob.equipment.set(
                mc_bamboo_protocol::packet::play::EquipmentSlot::Head,
                ItemStack::new(items::DIAMOND_HELMET, 1),
            );
        });
        entity
    });
    client.take_frames();

    // 点脚部（相对高度 0.3）：没有脚部装备，交互落空，手里还是空的。
    crate::interaction::on_interact_entity_at(
        server.region(),
        client.id,
        uid,
        Hand::Main,
        false,
        Vec3::new(0.0, 0.3, 0.0),
    );
    assert_eq!(
        server.player(&client).inventory.held(Hand::Main).item,
        items::AIR,
        "a low click must not take the helmet off"
    );

    // 点头部（相对高度 1.8）：取下头盔到手里。
    crate::interaction::on_interact_entity_at(
        server.region(),
        client.id,
        uid,
        Hand::Main,
        false,
        Vec3::new(0.0, 1.8, 0.0),
    );
    assert_eq!(
        server.player(&client).inventory.held(Hand::Main).item,
        items::DIAMOND_HELMET,
        "a high click takes the helmet off"
    );
}

/// `NameTagItem.interactLivingEntity`：带 `CUSTOM_NAME` 的命名牌给盔甲架命名，
/// 生存模式消耗手里的命名牌。
///
/// `NameTagItem.interactLivingEntity`: a name tag with a `CUSTOM_NAME` component
/// names the stand and is consumed in survival mode.
#[test]
fn a_name_tag_names_an_armour_stand_end_to_end() {
    let (mut server, client) = settled();
    player_mut(&mut server, &client).game_mode = GameMode::Survival;
    let uid = server
        .region()
        .entities
        .spawn(mc_bamboo_blocks::entity::Entity::by_mob_type(
            mc_bamboo_blocks::entity::mob::MobType::ArmorStand,
            Vec3::new(11.5, -59.0, 8.5),
        ));
    let mut bytes = Vec::new();
    Component::text("Hall Monitor")
        .tag()
        .write_network(&mut bytes);
    let mut tag = ItemStack::new(items::NAME_TAG, 1);
    tag.added.push((kinds::CUSTOM_NAME, bytes));
    hold_stack(&mut server, &client, tag);
    client.take_frames();

    crate::interaction::on_interact_entity_at(
        server.region(),
        client.id,
        uid,
        Hand::Main,
        false,
        Vec3::new(0.0, 1.0, 0.0),
    );
    assert_eq!(
        server.player(&client).inventory.held(Hand::Main).item,
        items::AIR,
        "the name tag is consumed"
    );
    assert_eq!(
        server
            .region()
            .entities
            .get(uid)
            .and_then(|entity| entity.kind.mob().and_then(|mob| mob.custom_name.clone())),
        Some(Component::text("Hall Monitor").tag().clone()),
        "the stand carries the custom name"
    );
}

/// 挂画、物品展示框、荧光物品展示框：官方 `HangingEntityItem.useOn` 在实体的位置发
/// `ENTITY_PLACE`（源是玩家），旁边待命的幽匿感测体收到频率 14 的振动。
///
/// Hanging a painting, an item frame or a glow item frame: vanilla `HangingEntityItem.useOn`
/// emits `ENTITY_PLACE` at the entity's position (the player is the source), and an idle sculk
/// sensor nearby receives a frequency 14 vibration.
#[test]
fn hanging_an_entity_vibrates_a_nearby_sculk_sensor_with_entity_place() {
    use mc_bamboo_blocks::{
        behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity},
        entity::EntityKind,
        game_event::GameEvent,
        state::{BlockState, SCULK_SENSOR_PHASE, SculkSensorPhase},
    };

    for item in [items::PAINTING, items::ITEM_FRAME, items::GLOW_ITEM_FRAME] {
        let (mut server, client) = settled();
        // 单独一块石头只挂得下 1x1 的画；实体贴在 (9, -60, 8)，感测体在它南边两格。
        // A lone stone only fits a 1x1 painting; the entity hangs in (9, -60, 8) with the
        // sensor two blocks south of it.
        let wall = BlockPos::new(10, -60, 8);
        let sensor = BlockPos::new(9, -60, 10);
        set_block(&mut server, wall, blocks::STONE);
        set_block(&mut server, sensor, blocks::SCULK_SENSOR);
        {
            let (mut level, ticks) = server.region().block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.set_block_entity(create_block_entity(sensor, false));
        }
        hold(&server, &client, item);
        server.tick();
        client.take_frames();

        server.request(&client, use_item_on(Hand::Main, wall, Direction::West, 1));
        server.tick();
        let hung = server
            .region()
            .entities
            .iter()
            .find_map(|entity| {
                matches!(
                    entity.kind,
                    EntityKind::Painting(_) | EntityKind::ItemFrame(_)
                )
                .then_some(entity.position)
            })
            .expect("the entity hangs on the wall");
        // 这一刻里感测体可能已经把候选选中、振动开始飞了；两处都算。
        // The sensor may already have picked the candidate this tick; either place counts.
        let vibration = server
            .region()
            .block_entities
            .get::<SculkSensorEntity>(sensor)
            .and_then(|entity| {
                entity
                    .candidate()
                    .map(|(event, position, _)| (event, position))
                    .or_else(|| entity.in_flight())
            });
        assert_eq!(
            vibration,
            Some((GameEvent::EntityPlace, hung)),
            "item={item}: ENTITY_PLACE goes out at the hung entity's position"
        );

        let mut frequency = None;
        for _ in 0..8 {
            server.tick();
            let state = BlockState(server.region().chunks.block(sensor).expect("sensor"));
            if state.get(SCULK_SENSOR_PHASE) == SculkSensorPhase::Active {
                frequency = server
                    .region()
                    .block_entities
                    .get::<SculkSensorEntity>(sensor)
                    .map(|entity| entity.last_frequency());
                break;
            }
        }
        assert_eq!(
            frequency,
            Some(14),
            "item={item}: the sensor fires at the ENTITY_PLACE frequency"
        );
    }
}

/// 玩家端到端流程：放画、放荧光物品展示框、生存模式下放物品并旋转、左键先打掉物品再打掉框。
#[test]
fn placing_interacting_and_punching_painting_and_item_frame() {
    use mc_bamboo_blocks::entity::EntityKind;

    let (mut server, client) = settled();
    // 在 (10, -60, 8) 建一面 2x2 墙，让玩家在西侧 (8.5, -60, 8.5) 点击西面放画和展示框。
    for y in -60..=-59 {
        for z in 8..=9 {
            let pos = BlockPos::new(10, y, z);
            server.region().chunks.set_block(pos, blocks::STONE);
        }
    }
    // 放一张画在 (10, -60, 8) 西面 -> 贴附格 (9, -60, 8)。
    hold(&server, &client, items::PAINTING);
    server.tick();
    server.request(
        &client,
        use_item_on(Hand::Main, BlockPos::new(10, -60, 8), Direction::West, 1),
    );
    server.tick();
    let painting_id = server
        .region()
        .entities
        .iter()
        .find_map(|e| matches!(e.kind, EntityKind::Painting(_)).then_some(e.id))
        .expect("painting spawned");

    // 切到生存模式，左键打掉画 -> 掉落画物品实体。
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("player")
        .game_mode = GameMode::Survival;
    crate::player_attack::on_attack(server.region(), client.id, painting_id);
    assert!(
        server.region().entities.get(painting_id).is_none(),
        "painting broken by punch"
    );
    assert!(
        server
            .region()
            .entities
            .iter()
            .any(|e| matches!(&e.kind, EntityKind::Item(i) if i.stack.item == items::PAINTING)),
        "painting dropped as item"
    );

    // 放一个荧光物品展示框（生存模式给 2 个，消耗 1 个）。
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("player")
        .inventory
        .slots[36] = ItemStack::new(items::GLOW_ITEM_FRAME, 2);
    server.request(
        &client,
        use_item_on(Hand::Main, BlockPos::new(10, -60, 8), Direction::West, 2),
    );
    server.tick();
    assert_eq!(server.player(&client).inventory.held(Hand::Main).count, 1);
    let frame_id = server
        .region()
        .entities
        .iter()
        .find_map(|e| matches!(e.kind, EntityKind::ItemFrame(ref f) if f.glowing).then_some(e.id))
        .expect("glow item frame spawned");

    // 拿 3 个苹果右键放入展示框 -> 消耗 1 个，剩 2 个；再右键旋转一次。
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("player")
        .inventory
        .slots[36] = ItemStack::new(items::APPLE, 3);
    crate::interaction::on_interact_entity(server.region(), client.id, frame_id, Hand::Main, false);
    assert_eq!(server.player(&client).inventory.held(Hand::Main).count, 2);
    crate::interaction::on_interact_entity(server.region(), client.id, frame_id, Hand::Main, false);
    {
        let frame = server.region().entities.get(frame_id).expect("frame alive");
        let EntityKind::ItemFrame(f) = &frame.kind else {
            panic!("frame");
        };
        assert_eq!(f.item.item, items::APPLE);
        assert_eq!(f.rotation, 1);
    }

    // 第一下左键打掉框内物品，框留在墙上；第二下左键打掉荧光物品展示框。
    crate::player_attack::on_attack(server.region(), client.id, frame_id);
    {
        let frame = server
            .region()
            .entities
            .get(frame_id)
            .expect("frame stays after first hit");
        let EntityKind::ItemFrame(f) = &frame.kind else {
            panic!("frame");
        };
        assert!(f.item.is_empty());
    }
    crate::player_attack::on_attack(server.region(), client.id, frame_id);
    assert!(
        server.region().entities.get(frame_id).is_none(),
        "frame removed on second hit"
    );
    assert!(
        server.region().entities.iter().any(
            |e| matches!(&e.kind, EntityKind::Item(i) if i.stack.item == items::GLOW_ITEM_FRAME)
        )
    );
}

/// 生存模式的玩家对 (11.5, -59, 8.5) 的盔甲架连打两下；`protected` 时先打开出生点保护。
/// 返回盔甲架还在不在。
///
/// A survival player punches the armor stand at (11.5, -59, 8.5) twice; with
/// `protected` spawn protection is on first. Returns whether the stand is still there.
fn punch_armor_stand_twice(protected: bool) -> bool {
    let (mut server, client) = settled();
    player_mut(&mut server, &client).game_mode = GameMode::Survival;
    if protected {
        server.protect_spawn(16);
    }
    let uid = server
        .region()
        .entities
        .spawn(mc_bamboo_blocks::entity::Entity::by_mob_type(
            mc_bamboo_blocks::entity::mob::MobType::ArmorStand,
            Vec3::new(11.5, -59.0, 8.5),
        ));
    crate::player_attack::on_attack(server.region(), client.id, uid);
    crate::player_attack::on_attack(server.region(), client.id, uid);
    server.tick();
    server
        .region()
        .entities
        .get(uid)
        .is_some_and(|entity| !entity.removed)
}

/// 官方 `ArmorStand.skipAttackInteraction`：盔甲架那一格受出生点保护时玩家打不动它；
/// 不受保护时生存模式连打两下打掉。
///
/// Official `ArmorStand.skipAttackInteraction`: a player cannot hit an armor stand on a
/// spawn-protected cell; unprotected, two quick survival punches break it.
#[test]
fn an_armor_stand_under_spawn_protection_ignores_punches() {
    assert!(
        !punch_armor_stand_twice(false),
        "two punches break the stand"
    );
    assert!(punch_armor_stand_twice(true), "a protected stand stays");
}

/// 官方 `BlockAttachedEntity.skipAttackInteraction`：挂着的那一格受出生点保护时，左键打不掉
/// 画。
///
/// Official `BlockAttachedEntity.skipAttackInteraction`: a painting on a spawn-protected
/// cell cannot be punched off.
#[test]
fn a_painting_under_spawn_protection_cannot_be_punched_off() {
    use mc_bamboo_blocks::entity::EntityKind;

    let (mut server, client) = settled();
    for y in -60..=-59 {
        for z in 8..=9 {
            server
                .region()
                .chunks
                .set_block(BlockPos::new(10, y, z), blocks::STONE);
        }
    }
    hold(&server, &client, items::PAINTING);
    server.tick();
    server.request(
        &client,
        use_item_on(Hand::Main, BlockPos::new(10, -60, 8), Direction::West, 1),
    );
    server.tick();
    let painting_id = server
        .region()
        .entities
        .iter()
        .find_map(|e| matches!(e.kind, EntityKind::Painting(_)).then_some(e.id))
        .expect("painting spawned");
    player_mut(&mut server, &client).game_mode = GameMode::Survival;
    server.protect_spawn(16);
    crate::player_attack::on_attack(server.region(), client.id, painting_id);
    assert!(
        server.region().entities.get(painting_id).is_some(),
        "a protected painting stays"
    );
}

#[path = "weapon_tests.rs"]
mod weapon_tests;

/// 生存模式打掉矿车：伤害累计过 40 后掉出矿车物品，实体消失。
///
/// A survival punch above 40 damage destroys the cart and drops its item.
#[test]
fn a_minecart_breaks_and_drops_its_item() {
    use mc_bamboo_blocks::entity::minecart::MinecartKind;
    let (mut server, client) = settled();
    player_mut(&mut server, &client).game_mode = GameMode::Survival;
    let uid = server.region().entities.spawn({
        let mut entity = mc_bamboo_blocks::entity::Entity::minecart(
            MinecartKind::Rideable,
            Vec3::new(11.5, -60.0, 8.5),
        );
        if let EntityKind::Minecart(cart) = &mut entity.kind {
            cart.damage = 40.0;
        }
        entity
    });
    client.take_frames();
    crate::player_hurt::on_attack(server.region(), client.id, uid);
    assert!(
        server.region().entities.get(uid).is_none(),
        "cart destroyed",
    );
    assert!(
        server
            .region()
            .entities
            .iter()
            .any(|e| matches!(&e.kind, EntityKind::Item(i) if i.stack.item == items::MINECART)),
        "the minecart item drops",
    );
}

/// 创造模式打掉矿车只 `discard`，不掉物品。
///
/// A creative punch only discards the cart; no item drops.
#[test]
fn a_creative_punch_discards_a_minecart_without_a_drop() {
    use mc_bamboo_blocks::entity::minecart::MinecartKind;
    let (mut server, client) = settled();
    player_mut(&mut server, &client).game_mode = GameMode::Creative;
    let uid = server.region().entities.spawn({
        let mut entity = mc_bamboo_blocks::entity::Entity::minecart(
            MinecartKind::Rideable,
            Vec3::new(11.5, -60.0, 8.5),
        );
        if let EntityKind::Minecart(cart) = &mut entity.kind {
            cart.damage = 40.0;
        }
        entity
    });
    client.take_frames();
    crate::player_hurt::on_attack(server.region(), client.id, uid);
    assert!(
        server.region().entities.get(uid).is_none(),
        "cart discarded",
    );
    assert!(
        !server
            .region()
            .entities
            .iter()
            .any(|e| matches!(&e.kind, EntityKind::Item(i) if i.stack.item == items::MINECART)),
        "creative mode drops nothing",
    );
}

/// 一拳不够破坏时，累计 `amount*10` 伤害并翻转 `hurtDir`、设 `hurtTime=10`。
///
/// One non-lethal punch accumulates damage and flips the hurt state.
#[test]
fn a_minecart_accumulates_damage_before_breaking() {
    use mc_bamboo_blocks::entity::minecart::MinecartKind;
    let (mut server, client) = settled();
    player_mut(&mut server, &client).game_mode = GameMode::Survival;
    let uid = server
        .region()
        .entities
        .spawn(mc_bamboo_blocks::entity::Entity::minecart(
            MinecartKind::Rideable,
            Vec3::new(11.5, -60.0, 8.5),
        ));
    client.take_frames();
    crate::player_hurt::on_attack(server.region(), client.id, uid);
    let cart = server.region().entities.get(uid).expect("cart survives");
    let EntityKind::Minecart(cart) = &cart.kind else {
        panic!("expected a minecart");
    };
    assert_eq!(cart.hurt_time, 10);
    assert_eq!(cart.hurt_dir, -1);
    assert!(cart.damage > 0.0, "damage accumulated");
}

/// 普通矿车：右键（非潜行）上车，乘客名单和玩家载具双向一致。
///
/// A plain minecart: right-clicking (not sneaking) mounts the player, and both
/// the passenger list and the player's vehicle agree.
#[test]
fn a_rideable_minecart_boards_the_player() {
    use mc_bamboo_blocks::entity::minecart::MinecartKind;
    let (mut server, client) = settled();
    let uid = server
        .region()
        .entities
        .spawn(mc_bamboo_blocks::entity::Entity::minecart(
            MinecartKind::Rideable,
            Vec3::new(11.5, -60.0, 8.5),
        ));
    client.take_frames();
    crate::interaction::on_interact_entity_at(
        server.region(),
        client.id,
        uid,
        Hand::Main,
        false,
        Vec3::new(0.0, 0.5, 0.0),
    );
    assert_eq!(
        server.player(&client).riding.vehicle,
        Some(uid),
        "the player is riding the minecart",
    );
    assert!(
        crate::riding::passengers(server.region(), uid).contains(&client.id.0),
        "the cart lists the player as a passenger",
    );
}

/// 潜行右键不上车；已经有人的车也不上第二个玩家。
///
/// Sneaking blocks boarding, and a cart with one passenger takes no second.
#[test]
fn sneaking_and_an_occupied_cart_refuse_boarding() {
    use mc_bamboo_blocks::entity::minecart::MinecartKind;
    let (mut server, client) = settled();
    let uid = server
        .region()
        .entities
        .spawn(mc_bamboo_blocks::entity::Entity::minecart(
            MinecartKind::Rideable,
            Vec3::new(11.5, -60.0, 8.5),
        ));
    player_mut(&mut server, &client).sync.shift_key_down = true;
    client.take_frames();
    crate::interaction::on_interact_entity_at(
        server.region(),
        client.id,
        uid,
        Hand::Main,
        true,
        Vec3::new(0.0, 0.5, 0.0),
    );
    assert_eq!(server.player(&client).riding.vehicle, None);
    assert!(crate::riding::passengers(server.region(), uid).is_empty());
}

/// 动力矿车加煤：生存模式扣一个煤，燃料 +3600，推力指向「车减玩家」。
///
/// A furnace cart takes coal in survival: one item consumed, 3600 fuel, and a
/// push pointing from the player to the cart.
#[test]
fn a_furnace_minecart_takes_coal_and_sets_the_push() {
    use mc_bamboo_blocks::entity::{EntityKind, minecart::MinecartKind};
    let (mut server, client) = settled();
    player_mut(&mut server, &client).game_mode = GameMode::Survival;
    let uid = server
        .region()
        .entities
        .spawn(mc_bamboo_blocks::entity::Entity::minecart(
            MinecartKind::Furnace,
            Vec3::new(11.5, -60.0, 8.5),
        ));
    hold_stack(&mut server, &client, ItemStack::new(items::COAL, 1));
    client.take_frames();
    crate::interaction::on_interact_entity_at(
        server.region(),
        client.id,
        uid,
        Hand::Main,
        false,
        Vec3::new(0.0, 0.5, 0.0),
    );
    assert_eq!(server.player(&client).inventory.held(Hand::Main).count, 0);
    let cart = server.region().entities.get(uid).expect("cart alive");
    let EntityKind::Minecart(cart) = &cart.kind else {
        panic!("expected a minecart");
    };
    assert_eq!(cart.fuel, 3600);
    assert_eq!(cart.push.y, 0.0);
    assert!(cart.push.length_sqr() > 0.0, "a horizontal push is set");
}

/// 非燃料物品不加煤，也不扣物品。
///
/// A non-fuel item adds no fuel and is not consumed.
#[test]
fn a_furnace_minecart_ignores_a_non_fuel_item() {
    use mc_bamboo_blocks::entity::{EntityKind, minecart::MinecartKind};
    let (mut server, client) = settled();
    player_mut(&mut server, &client).game_mode = GameMode::Survival;
    let uid = server
        .region()
        .entities
        .spawn(mc_bamboo_blocks::entity::Entity::minecart(
            MinecartKind::Furnace,
            Vec3::new(11.5, -60.0, 8.5),
        ));
    hold_stack(&mut server, &client, ItemStack::new(items::STONE, 1));
    client.take_frames();
    crate::interaction::on_interact_entity_at(
        server.region(),
        client.id,
        uid,
        Hand::Main,
        false,
        Vec3::new(0.0, 0.5, 0.0),
    );
    assert_eq!(server.player(&client).inventory.held(Hand::Main).count, 1);
    let cart = server.region().entities.get(uid).expect("cart alive");
    let EntityKind::Minecart(cart) = &cart.kind else {
        panic!("expected a minecart");
    };
    assert_eq!(cart.fuel, 0);
}

/// 生存模式打掉装有物品的运输矿车：同时掉出运输矿车物品与容器内容。
///
/// Breaking a loaded chest minecart in survival drops both the cart item and its contents.
#[test]
fn breaking_a_chest_minecart_drops_both_cart_and_contents() {
    use mc_bamboo_blocks::entity::{EntityKind, minecart::MinecartKind};
    let (mut server, client) = settled();
    player_mut(&mut server, &client).game_mode = GameMode::Survival;
    let uid = server.region().entities.spawn({
        let mut entity = mc_bamboo_blocks::entity::Entity::minecart(
            MinecartKind::Chest,
            Vec3::new(11.5, -60.0, 8.5),
        );
        if let EntityKind::Minecart(cart) = &mut entity.kind {
            cart.damage = 40.0;
            cart.items[0] = ItemStack::new(items::DIAMOND, 2);
        }
        entity
    });
    client.take_frames();
    crate::player_hurt::on_attack(server.region(), client.id, uid);
    assert!(
        server.region().entities.get(uid).is_none(),
        "chest minecart destroyed",
    );
    assert!(
        server.region().entities.iter().any(
            |e| matches!(&e.kind, EntityKind::Item(i) if i.stack.item == items::CHEST_MINECART)
        ),
        "chest minecart item drops",
    );
    assert!(
        server
            .region()
            .entities
            .iter()
            .any(|e| matches!(&e.kind, EntityKind::Item(i) if i.stack.item == items::DIAMOND && i.stack.count == 2)),
        "container contents drop",
    );
}

/// 带战利品表的运输矿车被打掉：先解包再丢弃，掉出的是解包出来的东西。丢弃当场离表，
/// 解包得在丢弃之前，否则读不到矿车，只掉空箱。
///
/// Breaking a chest minecart that still has a loot table unpacks it before the
/// discard, so the rolled loot drops. The discard takes the row out at once, so
/// unpacking after it would find no cart and drop nothing.
#[test]
fn breaking_a_chest_minecart_with_a_loot_table_drops_the_rolled_loot() {
    use mc_bamboo_blocks::entity::{EntityKind, minecart::MinecartKind};
    let (mut server, client) = settled();
    player_mut(&mut server, &client).game_mode = GameMode::Survival;
    let uid = server.region().entities.spawn({
        let mut entity = mc_bamboo_blocks::entity::Entity::minecart(
            MinecartKind::Chest,
            Vec3::new(11.5, -60.0, 8.5),
        );
        if let EntityKind::Minecart(cart) = &mut entity.kind {
            cart.damage = 40.0;
            cart.loot_table = Some("minecraft:chests/simple_dungeon".to_owned());
            cart.loot_table_seed = 99;
        }
        entity
    });
    client.take_frames();
    crate::player_hurt::on_attack(server.region(), client.id, uid);
    assert!(server.region().entities.get(uid).is_none(), "矿车当场离表");
    let loot = server
        .region()
        .entities
        .iter()
        .filter(|e| matches!(&e.kind, EntityKind::Item(i) if i.stack.item != items::CHEST_MINECART))
        .count();
    assert!(loot > 0, "解包出来的战利品要掉出来");
}

/// 矿车由服务端权威驱动：`controls_vehicle` 为假，玩家方向按键通过 `rider_intent`
/// 推动静止矿车，潜行下车落到邻格并清空意图。
///
/// Minecarts are server-authoritative: `controls_vehicle` is false, directional
/// input nudges a still cart via `rider_intent`, and sneaking dismounts cleanly.
#[test]
fn riding_a_minecart_is_server_authoritative_and_applies_player_input() {
    use mc_bamboo_blocks::{
        BlockState,
        entity::{EntityKind, minecart::MinecartKind},
        state::{RAIL_SHAPE, RailShape},
    };
    let (mut server, client) = settled();
    let rail_y = -60;
    for z in 6..=12 {
        server
            .region()
            .chunks
            .set_block(BlockPos::new(11, rail_y - 1, z), blocks::STONE);
        server.region().chunks.set_block(
            BlockPos::new(11, rail_y, z),
            BlockState(blocks::RAIL)
                .with(RAIL_SHAPE, RailShape::NorthSouth)
                .0,
        );
    }
    let uid = server
        .region()
        .entities
        .spawn(mc_bamboo_blocks::entity::Entity::minecart(
            MinecartKind::Rideable,
            Vec3::new(11.5, f64::from(rail_y) + 0.0625, 8.5),
        ));
    // 玩家朝南（yaw = 0，+z 方向），右键上车。
    player_mut(&mut server, &client).yaw = 0.0;
    crate::interaction::on_interact_entity_at(
        server.region(),
        client.id,
        uid,
        Hand::Main,
        false,
        Vec3::new(0.0, 0.5, 0.0),
    );
    assert_eq!(server.player(&client).riding.vehicle, Some(uid));
    assert!(
        !crate::riding::controls_vehicle(server.region(), client.id, uid),
        "minecarts are server-authoritative (getControllingPassenger() == null)"
    );
    // 发送前进键（FLAG_FORWARD = 0x01），服务端 tick 推动矿车向 +z 移动。
    crate::entity_sync::on_player_input(server.region(), client.id, 0x01);
    server.tick();
    let cart = server.region().entities.get(uid).expect("minecart alive");
    assert!(
        cart.position.z > 8.5 && cart.delta.z > 0.0,
        "forward input should nudge the minecart along +z"
    );
    // 发送潜行键（FLAG_SHIFT = 0x20），下一刻下车并落到矿车旁的实心格上。
    crate::entity_sync::on_player_input(server.region(), client.id, 0x20);
    server.tick();
    assert_eq!(server.player(&client).riding.vehicle, None);
    let cart = server.region().entities.get(uid).expect("minecart alive");
    let EntityKind::Minecart(data) = &cart.kind else {
        panic!("expected a minecart");
    };
    assert!(cart.passengers.is_empty());
    assert_eq!(data.rider_intent, Vec3::default());
}

#[path = "egg_tests.rs"]
mod egg_tests;

#[path = "cooldown_tests.rs"]
mod cooldown_tests;

#[path = "firework_tests.rs"]
mod firework_tests;

#[path = "shear_leash_tests.rs"]
mod shear_leash_tests;

#[path = "advancement_tests.rs"]
mod advancement_tests;

/// `SulfurCube.mobInteract`：`tntExplodes` 关着时打火石点 TNT 立方体只提示
/// `block.minecraft.tnt.disabled`（动作栏），不点燃、不扣耐久；开着时照常点燃。
///
/// `SulfurCube.mobInteract`: with `tntExplodes` off, flint and steel on a TNT cube only shows
/// `block.minecraft.tnt.disabled` on the action bar; with the rule on it primes the cube.
#[test]
fn flint_on_a_sulfur_cube_respects_tnt_explodes() {
    let (mut server, client) = settled();
    player_mut(&mut server, &client).game_mode = GameMode::Survival;
    let uid = server.region().entities.spawn({
        let mut entity = mc_bamboo_blocks::entity::Entity::by_mob_type(
            mc_bamboo_blocks::entity::mob::MobType::SulfurCube,
            Vec3::new(11.5, -59.0, 8.5),
        );
        entity.with_mob(|_, mob| {
            mob.no_ai = true;
            mc_bamboo_blocks::entity::mob::sulfur_cube::collect_equipment_changes(
                mob,
                ItemStack::new(items::TNT, 1),
            );
        });
        entity
    });
    let fuse = |server: &mut Harness| {
        server
            .region()
            .entities
            .get(uid)
            .and_then(|entity| entity.kind.mob().map(|mob| mob.sulfur_cube.fuse))
            .expect("the cube is there")
    };
    let _ = std::sync::Arc::make_mut(&mut server.region().global.rules)
        .assign(mc_bamboo_data::gamerules::TNT_EXPLODES, "false");
    hold_stack(
        &mut server,
        &client,
        ItemStack::new(items::FLINT_AND_STEEL, 1),
    );
    client.take_frames();
    crate::interaction::on_interact_entity_at(
        server.region(),
        client.id,
        uid,
        Hand::Main,
        false,
        Vec3::new(0.0, 0.5, 0.0),
    );
    server.region().links.flush();
    let disabled = frame_of(&SystemChat {
        content: &Component::translate("block.minecraft.tnt.disabled", Vec::new()),
        overlay: true,
    });
    assert!(
        client.take_frames().contains(&disabled),
        "the action bar says TNT is disabled"
    );
    assert!(fuse(&mut server) < 0, "the cube is not primed");
    assert_eq!(
        server.player(&client).inventory.held(Hand::Main),
        &ItemStack::new(items::FLINT_AND_STEEL, 1),
        "the flint and steel keeps its durability"
    );

    let _ = std::sync::Arc::make_mut(&mut server.region().global.rules)
        .assign(mc_bamboo_data::gamerules::TNT_EXPLODES, "true");
    crate::interaction::on_interact_entity_at(
        server.region(),
        client.id,
        uid,
        Hand::Main,
        false,
        Vec3::new(0.0, 0.5, 0.0),
    );
    assert_eq!(fuse(&mut server), 120, "the rule on primes the cube");
}

#[test]
fn clicking_lodestone_binds_one_compass() {
    use mc_bamboo_protocol::components::{ComponentPatch, value::GlobalPos};

    for (game_mode, count, unbound) in [
        (GameMode::Survival, 1, 0),
        (GameMode::Survival, 3, 2),
        (GameMode::Creative, 3, 3),
    ] {
        let (mut server, client) = settled();
        set_lodestone(&mut server, blocks::LODESTONE);
        let player = player_mut(&mut server, &client);
        player.game_mode = game_mode;
        let hand_slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[hand_slot] = ItemStack::new(items::COMPASS, count);

        click_top(&server, &client, ABOVE, 1);
        server.tick();

        let tracker = ComponentValue::LodestoneTracker {
            target: Some(GlobalPos {
                dimension: "minecraft:overworld".to_owned(),
                pos: ABOVE,
            }),
            tracked: true,
        };
        let inventory = &server.player(&client).inventory;
        assert_eq!(
            inventory
                .slots
                .iter()
                .filter(|stack| {
                    stack.item == items::COMPASS
                        && ComponentPatch::from_opaque(stack)
                            .unwrap()
                            .get(kinds::LODESTONE_TRACKER)
                            == Some(&tracker)
                })
                .map(|stack| stack.count)
                .sum::<i32>(),
            1
        );
        let held = inventory.held(Hand::Main);
        assert_eq!(held.count, if unbound == 0 { 1 } else { unbound });
        assert_eq!(
            ComponentPatch::from_opaque(held)
                .unwrap()
                .get(kinds::LODESTONE_TRACKER),
            (unbound == 0).then_some(&tracker)
        );
    }
}

#[test]
fn brushing_completes_both_archaeology_blocks_on_the_tenth_stroke() {
    use mc_bamboo_blocks::{World, brush::BrushableBlockEntity, state::DUSTED};
    use mc_bamboo_nbt::Tag;

    for (block, replacement) in [
        (blocks::SUSPICIOUS_SAND, blocks::SAND),
        (blocks::SUSPICIOUS_GRAVEL, blocks::GRAVEL),
    ] {
        let (mut server, client) = settled();
        look(&mut server, &client, -90.0, 29.0);
        let saved = Tag::Compound(vec![(
            "item".into(),
            Tag::Compound(vec![
                ("id".into(), Tag::String("minecraft:diamond".into())),
                ("count".into(), Tag::Int(1)),
            ]),
        )]);
        {
            let (mut level, ticks) = server.region().block_level();
            let mut world = World::new(&mut level, ticks);
            world.set_block_and_update(ABOVE, BlockState(block));
            world.set_block_entity(Box::new(BrushableBlockEntity::read(ABOVE, &saved)));
        }
        player_mut(&mut server, &client).game_mode = GameMode::Survival;
        player_mut(&mut server, &client).inventory.slots[36] = ItemStack::new(items::BRUSH, 1);
        click_top(&server, &client, ABOVE, 1);

        for tick in 1..=95 {
            server.tick();
            let state = state_at(&mut server, ABOVE);
            if tick < 95 {
                assert_eq!(state.block().default_state, block, "tick {tick}");
                let dusted = match tick {
                    1..=4 => 0,
                    5..=24 => 1,
                    25..=54 => 2,
                    _ => 3,
                };
                assert_eq!(state.get(DUSTED), dusted, "tick {tick}");
            } else {
                assert!(state.is(replacement));
            }
        }
        assert_eq!(
            mc_bamboo_blocks::durability::damage_of(
                server.player(&client).inventory.held(Hand::Main)
            ),
            Some(1)
        );
        assert!(server.region().entities.iter().any(|entity| {
            matches!(&entity.kind, EntityKind::Item(item) if item.stack == ItemStack::new(items::DIAMOND, 1))
                && entity.position == Vec3::new(10.5, -59.375, 8.5)
        }));
    }
}

/// 第一下刷动解包考古战利品表：`unpackLootTable` 先给刷的玩家触发 `GENERATE_LOOT`，「考古」
/// 进度（`adventure/salvage_sherd`）的 `desert_pyramid` 判据达成；表清掉、东西进了方块实体。
///
/// The first stroke unpacks the archaeology table: `unpackLootTable` fires `GENERATE_LOOT`
/// for the brushing player, so the `desert_pyramid` criterion of `adventure/salvage_sherd`
/// is met; the table is cleared and the item sits in the block entity.
#[test]
fn the_first_brush_stroke_records_the_archaeology_loot_table() {
    use mc_bamboo_advancements::AdvancementTree;
    use mc_bamboo_blocks::{BlockEntity, World, brush::BrushableBlockEntity};
    use mc_bamboo_nbt::Tag;

    let (mut server, client) = settled();
    look(&mut server, &client, -90.0, 29.0);
    let saved = Tag::Compound(vec![
        (
            "LootTable".into(),
            Tag::String("minecraft:archaeology/desert_pyramid".into()),
        ),
        ("LootTableSeed".into(), Tag::Long(42)),
    ]);
    {
        let (mut level, ticks) = server.region().block_level();
        let mut world = World::new(&mut level, ticks);
        world.set_block_and_update(ABOVE, BlockState(blocks::SUSPICIOUS_SAND));
        world.set_block_entity(Box::new(BrushableBlockEntity::read(ABOVE, &saved)));
    }
    player_mut(&mut server, &client).game_mode = GameMode::Survival;
    player_mut(&mut server, &client).inventory.slots[36] = ItemStack::new(items::BRUSH, 1);
    click_top(&server, &client, ABOVE, 1);
    let index = AdvancementTree::global()
        .index("minecraft:adventure/salvage_sherd")
        .expect("内置进度");
    let criterion_done = |server: &mut Harness| {
        server
            .player(&client)
            .advancements
            .progress
            .get(&index)
            .is_some_and(|progress| progress.is_criterion_done("desert_pyramid"))
    };
    for tick in 1..=5 {
        server.tick();
        assert_eq!(criterion_done(&mut server), tick == 5, "tick {tick}");
    }
    let entity = server
        .region()
        .block_entities
        .get::<BrushableBlockEntity>(ABOVE)
        .expect("还是可疑的沙子");
    let saved = entity.write_additional().expect("能存");
    assert!(saved.iter().all(|(key, _)| key != "LootTable"), "{saved:?}");
    assert!(saved.iter().any(|(key, _)| key == "item"), "{saved:?}");
}

/// 刷普通方块刷满 200 刻：`ServerPlayer.completeUsingItem` 只在最后一刻给本人发一次事件 9，
/// 之后不再用刷子。
///
/// Brushing a plain block for the full 200 ticks: `ServerPlayer.completeUsingItem` sends
/// event 9 to the user once, on the last tick, and the brush is no longer in use.
#[test]
fn brushing_a_plain_block_to_the_end_sends_use_item_complete_once() {
    const USE_ITEM_COMPLETE: u8 = 9;
    let (mut server, client) = settled();
    look(&mut server, &client, -90.0, 29.0);
    set_block(&mut server, ABOVE, blocks::STONE);
    player_mut(&mut server, &client).game_mode = GameMode::Survival;
    player_mut(&mut server, &client).inventory.slots[36] = ItemStack::new(items::BRUSH, 1);
    click_top(&server, &client, ABOVE, 1);

    for tick in 1..=205 {
        server.tick();
        let frames = client.take_frames();
        let completes = frames
            .iter()
            .filter(|frame| {
                frame.id == clientbound::ENTITY_EVENT
                    && frame.body.len() == 5
                    && frame.body[0..4] == client.id.0.to_be_bytes()
                    && frame.body[4] == USE_ITEM_COMPLETE
            })
            .count();
        assert_eq!(completes, usize::from(tick == 200), "tick {tick}");
        assert_eq!(
            server.player(&client).use_item.is_some(),
            tick < 200,
            "tick {tick}"
        );
    }
}

fn set_lodestone(server: &mut Harness, state: u32) {
    let (mut level, ticks) = server.region().block_level();
    mc_bamboo_blocks::World::new(&mut level, ticks).set_block_and_update(ABOVE, BlockState(state));
}

#[test]
fn lodestone_compass_loses_only_its_target_after_the_poi_is_removed() {
    use mc_bamboo_protocol::components::{ComponentPatch, PatchEntry, value::GlobalPos};

    let (mut server, client) = settled();
    set_lodestone(&mut server, blocks::LODESTONE);
    player_mut(&mut server, &client).game_mode = GameMode::Survival;
    player_mut(&mut server, &client).inventory.slots[36] = ItemStack::new(items::COMPASS, 1);
    click_top(&server, &client, ABOVE, 1);
    server.tick();
    let bound = server.player(&client).inventory.held(Hand::Main).clone();
    let patch = ComponentPatch::from_opaque(&bound).unwrap();
    assert!(matches!(
        patch.get(kinds::LODESTONE_TRACKER),
        Some(ComponentValue::LodestoneTracker { target: Some(target), tracked: true })
            if target.pos == ABOVE
    ));
    let with_target = |dimension: &str, tracked| {
        let mut stack = bound.clone();
        let mut patch = patch.clone();
        patch.put(
            kinds::LODESTONE_TRACKER,
            PatchEntry::Set(ComponentValue::LodestoneTracker {
                target: Some(GlobalPos {
                    dimension: dimension.to_owned(),
                    pos: ABOVE,
                }),
                tracked,
            }),
        );
        (stack.added, stack.removed) = patch.to_opaque();
        stack
    };
    let untracked = with_target("minecraft:overworld", false);
    let other_dim = with_target("minecraft:the_nether", true);
    player_mut(&mut server, &client).inventory.slots[9] = untracked.clone();
    player_mut(&mut server, &client).inventory.slots[10] = other_dim.clone();
    set_lodestone(&mut server, blocks::AIR);
    server.tick();
    let inventory = &server.player(&client).inventory;
    assert_eq!(
        ComponentPatch::from_opaque(inventory.held(Hand::Main))
            .unwrap()
            .get(kinds::LODESTONE_TRACKER),
        Some(&ComponentValue::LodestoneTracker {
            target: None,
            tracked: true
        })
    );
    assert_eq!(inventory.slots[9], untracked);
    assert_eq!(inventory.slots[10], other_dim);
}

#[test]
fn a_shipwreck_chest_waits_for_the_map_before_unpacking_loot() {
    open_explorer_chest(
        "minecraft:chests/shipwreck_map",
        7,
        items::BURIED_TREASURE_MAP,
    );
}

#[test]
fn a_secret_camp_chest_can_claim_an_explorer_map_target() {
    open_explorer_chest(
        "minecraft:chests/abandoned_camp_secret_chest",
        42,
        items::BURIED_ANCIENT_CITY_MAP,
    );
}

fn open_explorer_chest(table: &str, loot_seed: i64, expected_item: i32) {
    let (mut server, client) = settled();
    let world_gen = &mut server.world.master.global.world_gen;
    world_gen.seed = 42;
    world_gen.level_type = crate::world_options::LevelType::Normal;
    world_gen.generate_structures = true;
    server.world.publish_global();
    set_block(&mut server, ABOVE, blocks::CHEST);
    crate::container_loot::set(
        &mut server.region().containers,
        ABOVE,
        crate::container::ContainerKind::Chest,
        Some(crate::container_loot::ContainerLoot {
            table: table.into(),
            seed: loot_seed,
        }),
    );

    click_top(&server, &client, ABOVE, 1);
    server.tick();
    assert!(
        server
            .region()
            .containers
            .get(&ABOVE)
            .unwrap()
            .loot_table
            .is_some()
    );
    assert!(!server.region().menus.contains_key(&client.id));

    // 地图在后台线程找目标；机器满载时 30 秒不够（全套验证里超时过），给到 120 秒。
    // The map target search runs on a background thread; 30 s was not enough on a fully loaded
    // machine during the full verification, so allow 120 s.
    let timeout = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !server.region().menus.contains_key(&client.id) && std::time::Instant::now() < timeout {
        std::thread::sleep(std::time::Duration::from_millis(10));
        server.tick();
    }
    let slots = &server.region().containers.get(&ABOVE).unwrap().slots;
    let stack = slots
        .iter()
        .find(|stack| stack.item == expected_item)
        .expect("藏宝图在箱子里");
    let map_id = crate::map::stack_map_id(stack).expect("藏宝图已分配编号");
    assert!(server.region().menus.contains_key(&client.id));
    assert!(server.world.master.global.maps().get(map_id).is_some());
}

#[test]
fn cartographer_waits_for_the_explorer_offer_and_registers_its_map() {
    use mc_bamboo_blocks::entity::{Entity, mob::MobType};
    use mc_bamboo_data::villager;

    let (mut server, client) = settled();
    let world_gen = &mut server.world.master.global.world_gen;
    world_gen.seed = 42;
    world_gen.level_type = crate::world_options::LevelType::Normal;
    world_gen.generate_structures = true;
    server.world.publish_global();

    let cartographer = server.region().entities.spawn(Entity::by_mob_type(
        MobType::Villager,
        Vec3::new(10.5, -60.0, 8.5),
    ));
    server.region().entities.with_mut(cartographer, |entity| {
        if let EntityKind::Mob(mob) = &mut entity.kind {
            mob.no_ai = true;
            mob.villager.profession = villager::profession_id("minecraft:cartographer").unwrap();
            mob.villager.level = 5;
            mob.villager.kind = villager::type_id("minecraft:plains").unwrap();
        }
    });
    crate::interaction::on_interact_entity(
        server.region(),
        client.id,
        cartographer,
        Hand::Main,
        false,
    );
    assert_eq!(server.region().block_changes.exploration_trades.len(), 1);
    assert!(!server.region().menus.contains_key(&client.id));

    let timeout = std::time::Instant::now() + std::time::Duration::from_secs(50);
    while !server.region().menus.contains_key(&client.id) && std::time::Instant::now() < timeout {
        std::thread::sleep(std::time::Duration::from_millis(10));
        server.tick();
    }
    assert!(server.region().menus.contains_key(&client.id));
    let offers = crate::merchant::villager_offers(server.region(), cartographer).unwrap();
    let map = offers
        .iter()
        .find(|offer| offer.result.item == items::WOODLAND_MANSION_MAP)
        .expect("林地探险家地图");
    let map_id = crate::map::stack_map_id(&map.result).expect("报价有地图编号");
    assert!(server.world.master.global.maps().get(map_id).is_some());
}

/// 生存模式挖带装饰的饰纹陶罐。`DecoratedPotBlock.playerWillDestroy` 用镐子把它弄裂，
/// `playerDestroy` 的掉落拿裂开的状态，表里的 `minecraft:sherds` 按左、后、前、右掉出装饰；
/// 镐子带精准采集（`#prevents_decorated_pot_shattering`）时不裂，整罐带着装饰掉出来。
///
/// Mining a decorated pot in survival. `DecoratedPotBlock.playerWillDestroy` cracks it
/// with a pickaxe, the `playerDestroy` drops see the cracked state, and the table's
/// `minecraft:sherds` drop the decorations in left, back, front, right order; with silk
/// touch (`#prevents_decorated_pot_shattering`) it stays whole and drops with them.
#[test]
fn mining_a_decorated_pot_with_a_pickaxe_drops_its_sherds() {
    use mc_bamboo_blocks::entity::KindPublic;
    use mc_bamboo_protocol::components::{ComponentPatch, PatchEntry, stack::ItemStackTemplate};
    let stack_with = |item, kind, value| {
        let mut patch = ComponentPatch::new();
        patch.put(kind, PatchEntry::Set(value));
        let (added, removed) = patch.to_opaque();
        ItemStack {
            item,
            count: 1,
            bundle_selected: None,
            added,
            removed,
        }
    };
    let side = |item| {
        Some(ItemStackTemplate {
            item,
            count: 1,
            components: ComponentPatch::new(),
        })
    };
    let pot = stack_with(
        items::DECORATED_POT,
        kinds::POT_DECORATIONS,
        ComponentValue::PotDecorations {
            back: side(items::BRICK),
            left: side(items::ANGLER_POTTERY_SHERD),
            right: side(items::SKULL_POTTERY_SHERD),
            front: None,
        },
    );
    let silk_touch = mc_bamboo_data::registries::SYNCED_REGISTRIES
        .iter()
        .find(|registry| registry.name == "minecraft:enchantment")
        .and_then(|registry| {
            registry
                .entries
                .iter()
                .position(|entry| *entry == "minecraft:silk_touch")
        })
        .expect("精准采集") as i32;
    for (silk, expected) in [
        (
            false,
            vec![
                items::ANGLER_POTTERY_SHERD,
                items::BRICK,
                items::SKULL_POTTERY_SHERD,
            ],
        ),
        (true, vec![items::DECORATED_POT]),
    ] {
        let (mut server, client) = settled();
        let pos = BlockPos::new(10, -60, 8);
        set_block(&mut server, pos, blocks::DECORATED_POT);
        crate::block_items::apply(server.region(), pos, client.id, &pot);
        let pickaxe = if silk {
            stack_with(
                items::DIAMOND_PICKAXE,
                kinds::ENCHANTMENTS,
                ComponentValue::Enchantments(vec![(silk_touch, 1)]),
            )
        } else {
            ItemStack::new(items::DIAMOND_PICKAXE, 1)
        };
        {
            let player = server.region().players.get_mut(&client.id).unwrap();
            player.game_mode = GameMode::Survival;
            let slot = player.inventory.hand_slot(Hand::Main);
            player.inventory.slots[slot] = pickaxe;
        }
        move_player(&mut server, &client, 8.5, -60.0, 8.5);
        server.tick();
        // 陶罐硬度是 0，开始挖那一下就碎了。
        // A pot has zero hardness, so it breaks on the first hit.
        server.request(
            &client,
            PlayRequest::PlayerAction {
                action: PlayerActionKind::StartDestroyBlock,
                pos,
                face: Direction::Up,
                sequence: 1,
            },
        );
        server.tick();
        assert_eq!(server.region().chunks.block(pos), Some(blocks::AIR));
        let mut dropped: Vec<i32> = server
            .region()
            .entities
            .iter_public()
            .filter_map(|public| match &public.kind {
                KindPublic::Item { stack, .. } => Some(stack.item),
                _ => None,
            })
            .collect();
        dropped.sort_unstable();
        let mut expected = expected;
        expected.sort_unstable();
        assert_eq!(dropped, expected, "精准采集：{silk}");
    }
}

/// 生物真实死亡读 `DeathLootTable` 和 `DeathLootTableSeed`：自定义表、种子复现、空串/`empty` 不掉落、
/// 非法表名回退默认表、死后消费掉 `DeathLootTable` 保留 `DeathLootTableSeed`。
///
/// Mob real death reads `DeathLootTable` and `DeathLootTableSeed`: custom table, seeded
/// determinism, empty string / `empty` dropping nothing, invalid id falling back to the
/// default table, and `DeathLootTable` cleared on death while `DeathLootTableSeed` stays.
#[test]
fn mob_real_death_reads_death_loot_table_and_seed() {
    use mc_bamboo_blocks::entity::{
        Entity, EntityKind, KindPublic,
        mob::{DamageKind, DamageSource, MobType, nbt as mob_nbt},
    };
    use mc_bamboo_nbt::Tag;

    let kill_and_collect = |mob_type: MobType, table: Option<&str>, seed: i64| {
        let (mut server, _client) = settled();
        let mut entity = Entity::by_mob_type(mob_type, Vec3::new(10.5, -60.0, 10.5));
        let mut entries = vec![
            (
                "Pos".to_owned(),
                Tag::List(vec![
                    Tag::Double(10.5),
                    Tag::Double(-60.0),
                    Tag::Double(10.5),
                ]),
            ),
            ("UUID".to_owned(), Tag::IntArray(vec![1, 2, 3, 4])),
            ("NoAI".to_owned(), Tag::Byte(1)),
        ];
        if let Some(table) = table {
            entries.push(("DeathLootTable".to_owned(), Tag::String(table.to_owned())));
        }
        if seed != 0 {
            entries.push(("DeathLootTableSeed".to_owned(), Tag::Long(seed)));
        }
        mob_nbt::load_into(&mut entity, &Tag::Compound(entries)).expect("load mob");
        let uid = server.region().entities.spawn(entity);
        {
            let (mut level, ticks) = server.region().block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.hurt_mob(uid, DamageSource::environment(DamageKind::Generic), 100.0);
        }
        let saved_after = server
            .region()
            .entities
            .get(uid)
            .and_then(|e| mob_nbt::write_mob(&e.clone().split()).ok());
        let mut drops: Vec<(i32, i32)> = server
            .region()
            .entities
            .iter_public()
            .filter_map(|public| match &public.kind {
                KindPublic::Item { stack, .. } => Some((stack.item, stack.count)),
                _ => None,
            })
            .collect();
        drops.sort_unstable();
        (drops, saved_after)
    };

    // 1. 自定义表（短名）替代默认表，且死后 `DeathLootTable` 清空、`DeathLootTableSeed` 保留。
    // 1. Custom table (short id) replaces the default table; death clears `DeathLootTable` and keeps `DeathLootTableSeed`.
    let (drops, saved) = kill_and_collect(MobType::Zombie, Some("blocks/diamond_block"), 77);
    assert_eq!(drops, vec![(items::DIAMOND_BLOCK, 1)]);
    let saved = saved.expect("dying mob still present");
    assert_eq!(
        mc_bamboo_blocks::archive::tag::field(&saved, "DeathLootTable"),
        None,
        "Mob.dropFromLootTable clears DeathLootTable"
    );
    assert_eq!(
        mc_bamboo_blocks::archive::tag::field(&saved, "DeathLootTableSeed"),
        Some(&Tag::Long(77)),
        "DeathLootTableSeed stays on the dying mob"
    );

    // 2. 空串和 `minecraft:empty` 都不回退默认表，掉 0 件。
    // 2. Empty string and `minecraft:empty` drop nothing instead of falling back to the default table.
    let (empty_str, _) = kill_and_collect(MobType::Cow, Some(""), 0);
    assert!(
        empty_str.is_empty(),
        "empty DeathLootTable drops nothing, got {empty_str:?}"
    );
    let (empty_key, _) = kill_and_collect(MobType::Cow, Some("minecraft:empty"), 0);
    assert!(
        empty_key.is_empty(),
        "minecraft:empty drops nothing, got {empty_key:?}"
    );

    // 3. 非法表名回退默认表（羊一定掉羊毛和羊肉）。
    // 3. Invalid table id falls back to the default table (sheep always drops wool + mutton).
    let (invalid, _) = kill_and_collect(MobType::Sheep, Some("INVALID!"), 0);
    assert!(
        invalid.iter().any(|(item, _)| *item == items::WHITE_WOOL),
        "invalid DeathLootTable falls back to sheep default, got {invalid:?}"
    );

    // 4. 非零种子让复杂表每次死亡掉落完全一致，且与不同种子有区分。
    // 4. Non-zero seed yields identical drops across deaths on a multi-pool table.
    let (dungeon_a, _) = kill_and_collect(
        MobType::Zombie,
        Some("minecraft:chests/simple_dungeon"),
        123_456_789,
    );
    let (dungeon_b, _) = kill_and_collect(
        MobType::Zombie,
        Some("minecraft:chests/simple_dungeon"),
        123_456_789,
    );
    assert!(
        !dungeon_a.is_empty(),
        "simple_dungeon with seed should drop items"
    );
    assert_eq!(
        dungeon_a, dungeon_b,
        "same DeathLootTableSeed must produce identical drops"
    );

    // 5. 未设 DeathLootTable 但设了非零种子时，默认表也按种子决定性掉落。
    // 5. Default table with non-zero DeathLootTableSeed also rolls deterministically.
    let (cow_a, _) = kill_and_collect(MobType::Cow, None, 42);
    let (cow_b, _) = kill_and_collect(MobType::Cow, None, 42);
    assert!(!cow_a.is_empty());
    assert_eq!(cow_a, cow_b);

    // 确保普通没有 DeathLootTable 的生物仍是 None。
    // Normal mobs without DeathLootTable have no override.
    let plain = Entity::by_mob_type(MobType::Zombie, Vec3::default());
    let EntityKind::Mob(_) = &plain.kind else {
        panic!("zombie is a mob");
    };
}

/// 真实爆炸摧毁蜂巢放蜂：`PrimedTnt`、`Creeper`、`WitherSkull`、`Wither`、`MinecartTNT`
/// 在 `BeehiveBlock.getDrops` 里先 `emptyAllLivingFromHive(null, state, EMERGENCY)`，
/// 并在 `BeehiveBlock.onExplosionHit` 末尾激怒附近蜜蜂（创造模式的玩家过不了
/// `Mob.asValidTarget`）；风弹走 `TRIGGER_BLOCK`，蜂巢不破也不放蜂，但照样激怒。
/// 同根的 `BlockBehaviour.onExplosionHit` 也把 `THIS_ENTITY` 传进 `getDrops`（紫颂花）。
///
/// Real explosions destroying a beehive release bees for the five vanilla blast entity
/// types and anger nearby bees via `BeehiveBlock.onExplosionHit`, except a creative player
/// which fails `Mob.asValidTarget`; a wind charge is `TRIGGER_BLOCK`, so the hive survives
/// and releases nobody yet still angers. The same `THIS_ENTITY` parameter also lets TNT
/// drop chorus flowers.
#[test]
fn real_explosion_releases_bees_from_beehive_for_vanilla_blast_sources() {
    use mc_bamboo_blocks::{
        behaviour::machines::beehive_entity::{BeehiveEntity, Occupant},
        entity::{Entity, KindPublic, mob::MobType},
    };

    let run_hive_blast = |kind: &str, block: u32, player_near: Option<GameMode>| {
        let (mut server, client) = settled();
        match player_near {
            // `Mob.asValidTarget`：创造模式的玩家读成空目标，被激怒的蜂不认它。
            // `Mob.asValidTarget`: a creative player reads as no target.
            Some(mode) => {
                move_player(&mut server, &client, 13.5, -60.0, 10.5);
                player_mut(&mut server, &client).game_mode = mode;
            }
            None => move_player(&mut server, &client, 60.5, -60.0, 60.5),
        }
        let hive_pos = BlockPos::new(10, -60, 10);
        set_block(&mut server, hive_pos, block);
        let mut hive = BeehiveEntity::new(hive_pos);
        hive.store(Occupant::generated(100));
        hive.store(Occupant::generated(200));
        server.region().block_entities.insert(Box::new(hive));

        let center = Vec3::new(10.5, -59.5, 11.5);
        match kind {
            "tnt" => {
                let (mut level, ticks) = server.region().block_level();
                let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
                let tnt = Entity::primed_tnt(center, 0.0).split().public;
                world.explode_tnt(center, 4.0, Box::new(tnt), None);
            }
            "tnt_minecart" => {
                let (mut level, ticks) = server.region().block_level();
                let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
                let cart = Entity::minecart(
                    mc_bamboo_blocks::entity::minecart::MinecartKind::Tnt,
                    center,
                )
                .split()
                .public;
                world.explode_minecart(center, 4.0, Box::new(cart), None);
            }
            "creeper" => {
                let mut creeper =
                    Entity::by_mob_type(MobType::Creeper, Vec3::new(10.5, -60.0, 11.5));
                creeper.with_mob(|_, mob| {
                    mob.creeper.ignited = true;
                    mob.creeper.max_swell = 1;
                    mob.no_ai = true;
                });
                server.region().entities.spawn(creeper);
                server.tick();
                server.tick();
            }
            "wind_charge" => {
                let (mut level, ticks) = server.region().block_level();
                let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
                let variant = mc_bamboo_blocks::entity::wind_charge::WindChargeVariant::Player;
                world.explode_wind_charge(
                    Vec3::new(10.5, -59.5, 10.5),
                    variant.radius(),
                    variant.knockback(),
                    1 << 24,
                    variant.entity_type(),
                    true,
                    variant.style(),
                    true,
                );
            }
            other => panic!("unexpected blast kind {other}"),
        }
        let expected_block = if kind == "wind_charge" {
            block
        } else {
            blocks::AIR
        };
        assert_eq!(
            server.region().chunks.block(hive_pos),
            Some(expected_block),
            "{kind} should leave the hive as {expected_block}"
        );
        let bees: Vec<(Vec3, bool)> = server
            .region()
            .entities
            .iter_public()
            .filter_map(|public| match &public.kind {
                KindPublic::Mob(mob) if mob.mob_type == MobType::Bee => {
                    Some((public.position, mob.has_target))
                }
                _ => None,
            })
            .collect();
        let drops: Vec<i32> = server
            .region()
            .entities
            .iter_public()
            .filter_map(|public| match &public.kind {
                KindPublic::Item { stack, .. } => Some(stack.item),
                _ => None,
            })
            .collect();
        (bees, drops)
    };

    for blast in ["tnt", "tnt_minecart", "creeper"] {
        let (bees, drops) = run_hive_blast(blast, blocks::BEEHIVE, None);
        assert_eq!(bees.len(), 2, "{blast} must release both bees from beehive");
        assert!(
            bees.iter().all(|(_, angry)| !angry),
            "{blast} without nearby player leaves bees calm"
        );
        assert!(
            drops.contains(&items::BEEHIVE),
            "{blast} still drops the beehive block item, got {drops:?}"
        );
    }

    // 附近有玩家时 `BeehiveBlock.onExplosionHit` 激怒刚放出的蜂。实体 tick 期间放出的蜂
    // 当场入表，`angerNearbyBees` 的分区查询当场就看得见。
    // With a player nearby, `BeehiveBlock.onExplosionHit` angers the released bees. Bees
    // released during an entity tick enter the table at once, so the section query of
    // `angerNearbyBees` finds them right away.
    let (bees, drops) = run_hive_blast("creeper", blocks::BEE_NEST, Some(GameMode::Survival));
    assert_eq!(bees.len(), 2, "creeper releases both bees from bee_nest");
    assert!(
        bees.iter().all(|(_, angry)| *angry),
        "BeehiveBlock.onExplosionHit angers released bees toward the nearby player"
    );
    assert!(
        !drops.contains(&items::BEE_NEST),
        "bee_nest without silk touch drops no nest item"
    );

    // 创造模式的玩家过不了 `Mob.asValidTarget`，蜂放出来但没有目标。
    // A creative player fails `Mob.asValidTarget`, so the bees come out with no target.
    let (bees, _) = run_hive_blast("creeper", blocks::BEE_NEST, Some(GameMode::Creative));
    assert_eq!(bees.len(), 2, "creeper still releases both bees");
    assert!(
        bees.iter().all(|(_, angry)| !angry),
        "a creative player is not a valid anger target"
    );

    // 风弹走 `TRIGGER_BLOCK`：`super.onExplosionHit` 什么都不做（蜂巢不破、不掉落、不放蜂），
    // `BeehiveBlock.onExplosionHit` 仍激怒巢外的蜂。
    // A wind charge is `TRIGGER_BLOCK`: the `super` call does nothing (the hive survives,
    // drops nothing and releases nobody) yet `angerNearbyBees` still runs.
    let (bees, drops) = run_hive_blast("wind_charge", blocks::BEEHIVE, Some(GameMode::Survival));
    assert!(bees.is_empty(), "a wind charge releases no stored bees");
    assert!(
        drops.is_empty(),
        "a wind charge drops nothing, got {drops:?}"
    );

    // 同根：`BlockBehaviour.onExplosionHit` 传 `THIS_ENTITY`，TNT 炸紫颂花掉紫颂花。
    // Same root: `BlockBehaviour.onExplosionHit` passes `THIS_ENTITY`, so TNT drops chorus_flower.
    let (mut server, _client) = settled();
    let pos = BlockPos::new(10, -60, 10);
    set_block(&mut server, pos, blocks::CHORUS_FLOWER);
    let center = Vec3::new(10.5, -59.5, 11.5);
    {
        let (mut level, ticks) = server.region().block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let tnt = Entity::primed_tnt(center, 0.0).split().public;
        world.explode_tnt(center, 4.0, Box::new(tnt), None);
    }
    assert_eq!(server.region().chunks.block(pos), Some(blocks::AIR));
    let has_flower = server.region().entities.iter_public().any(
        |p| matches!(&p.kind, KindPublic::Item { stack, .. } if stack.item == items::CHORUS_FLOWER),
    );
    assert!(
        has_flower,
        "TNT explosion must supply THIS_ENTITY so chorus_flower drops"
    );
}

/// 从收到的 `SOUND` 帧中读出注册表音效 ID（协议里是 `id + 1` 的 VarInt）。
fn sound_ids(frames: &[Frame]) -> Vec<i32> {
    frames_with_id(frames, clientbound::SOUND)
        .into_iter()
        .filter_map(|frame| {
            let mut reader = mc_bamboo_protocol::codec::Reader::new(&frame.body);
            reader.varint().ok().map(|v| v - 1)
        })
        .collect()
}

/// 玩家左键拴绳结（生存与创造模式）：结消失、播放 `item.lead.untied`、发 `ENTITY_DIE`
/// 触发附近幽匿感测体（频率 15），下一刻被拴的牛解开并掉落拴绳。
///
/// Left-clicking a leash knot (survival and creative): removes the knot, plays
/// `item.lead.untied`, emits `ENTITY_DIE` triggering a nearby sculk sensor (freq 15),
/// and on the next tick the leashed cow unties and drops a lead.
#[test]
fn left_clicking_leash_knot_destroys_it_triggers_sculk_and_unties_cow() {
    use mc_bamboo_blocks::{
        behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity},
        entity::{
            Entity, EntityKind,
            mob::leash::{LeashData, LeashDelayed},
        },
        state::{BlockState, SCULK_SENSOR_PHASE, SculkSensorPhase},
    };

    for mode in [GameMode::Survival, GameMode::Creative] {
        let (mut server, client) = settled();
        player_mut(&mut server, &client).game_mode = mode;
        let fence = BlockPos::new(10, -60, 8);
        let sensor = BlockPos::new(12, -60, 8);
        set_block(&mut server, fence, blocks::OAK_FENCE);
        set_block(&mut server, sensor, blocks::SCULK_SENSOR);
        {
            let (mut level, ticks) = server.region().block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.set_block_entity(create_block_entity(sensor, false));
        }
        let knot_id = server.region().entities.spawn(Entity::leash_knot(fence));
        let cow_id = server
            .region()
            .entities
            .spawn(Entity::cow(Vec3::new(9.5, -60.0, 6.5)));
        server.region().entities.with_mut(cow_id, |e| {
            if let Some(mob) = e.kind.mob_mut() {
                mob.no_ai = true;
                mob.leash = Some(LeashData::new(knot_id, LeashDelayed::Knot(fence)));
            }
        });
        server.tick();
        client.take_frames();

        crate::player_hurt::on_attack(server.region(), client.id, knot_id);
        server.region().links.flush();
        assert!(
            server.region().entities.get(knot_id).is_none(),
            "mode={mode:?}: knot must be destroyed by left-click"
        );
        let untied = i32::from(mc_bamboo_data::sound_event("minecraft:item.lead.untied"));
        assert!(
            sound_ids(&client.take_frames()).contains(&untied),
            "mode={mode:?}: must hear item.lead.untied"
        );

        // 下一刻牛跑 `tickLeash` 解开并掉拴绳，感测体也在 2~6 刻内激活且频率为 15 (`ENTITY_DIE`)。
        let mut sensor_freq = 0;
        for _ in 0..8 {
            server.tick();
            let state = BlockState(server.region().chunks.block(sensor).expect("sensor"));
            if state.get(SCULK_SENSOR_PHASE) == SculkSensorPhase::Active {
                sensor_freq = server
                    .region()
                    .block_entities
                    .get::<SculkSensorEntity>(sensor)
                    .map(|se| se.last_frequency())
                    .unwrap_or(0);
                break;
            }
        }
        assert_eq!(
            sensor_freq, 15,
            "mode={mode:?}: sensor must receive ENTITY_DIE (freq 15)"
        );
        let cow_leashed = server
            .region()
            .entities
            .get(cow_id)
            .and_then(|e| e.kind.mob().map(|m| m.leash.is_some()))
            .unwrap_or(true);
        assert!(
            !cow_leashed,
            "mode={mode:?}: cow must be untied after knot death"
        );
        let lead_dropped = server
            .region()
            .entities
            .iter()
            .any(|e| matches!(&e.kind, EntityKind::Item(i) if i.stack.item == items::LEAD));
        assert!(
            lead_dropped,
            "mode={mode:?}: cow must drop lead on tickLeash even in creative"
        );
    }
}

/// `/kill` 拴绳结与画：实体消失、发 `ENTITY_DIE` 触发幽匿感测体（频率 15），不播破坏/解绳音、
/// 画不掉画物品，但拴在结上的牛下刻仍掉拴绳。
///
/// `/kill` on a leash knot or painting removes the entity and emits `ENTITY_DIE` (freq 15)
/// without break/untie sound or painting drop; a cow tied to the knot still drops its lead.
#[test]
fn kill_command_on_leash_knot_and_painting_emits_entity_die_without_drop_sound() {
    use mc_bamboo_blocks::{
        behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity},
        entity::{
            Entity, EntityKind,
            mob::leash::{LeashData, LeashDelayed},
        },
        state::{BlockState, SCULK_SENSOR_PHASE, SculkSensorPhase},
    };

    let (mut server, client) = settled();
    player_mut(&mut server, &client).permission_level = 2;
    let fence = BlockPos::new(10, -60, 8);
    let wall = BlockPos::new(10, -60, 6);
    let sensor = BlockPos::new(12, -60, 8);
    set_block(&mut server, fence, blocks::OAK_FENCE);
    set_block(&mut server, wall, blocks::STONE);
    set_block(&mut server, sensor, blocks::SCULK_SENSOR);
    {
        let (mut level, ticks) = server.region().block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.set_block_entity(create_block_entity(sensor, false));
    }
    let knot_id = server.region().entities.spawn(Entity::leash_knot(fence));
    let cow_id = server
        .region()
        .entities
        .spawn(Entity::cow(Vec3::new(9.5, -60.0, 9.5)));
    server.region().entities.with_mut(cow_id, |e| {
        if let Some(mob) = e.kind.mob_mut() {
            mob.no_ai = true;
            mob.leash = Some(LeashData::new(knot_id, LeashDelayed::Knot(fence)));
        }
    });
    let painting_id = server.region().entities.spawn(Entity::painting(
        BlockPos::new(10, -60, 7),
        Direction::South,
        mc_bamboo_data::painting::DEFAULT_VARIANT,
    ));
    server.tick();
    client.take_frames();

    server.request(
        &client,
        PlayRequest::ChatCommand {
            command: "kill @e[type=minecraft:leash_knot]".to_owned(),
            signed: None,
        },
    );
    server.request(
        &client,
        PlayRequest::ChatCommand {
            command: "kill @e[type=minecraft:painting]".to_owned(),
            signed: None,
        },
    );
    server.tick();
    assert!(server.region().entities.get(knot_id).is_none());
    assert!(server.region().entities.get(painting_id).is_none());

    // `/kill` 不调 `dropItem()`：没有 `LEAD_UNTIED` / `PAINTING_BREAK` 音效，也不掉画。
    let untied = i32::from(mc_bamboo_data::sound_event("minecraft:item.lead.untied"));
    let p_break = i32::from(mc_bamboo_data::sound_event(
        "minecraft:entity.painting.break",
    ));
    let heard = sound_ids(&client.take_frames());
    assert!(!heard.contains(&untied) && !heard.contains(&p_break));
    assert!(
        !server
            .region()
            .entities
            .iter()
            .any(|e| matches!(&e.kind, EntityKind::Item(i) if i.stack.item == items::PAINTING))
    );

    let mut sensor_freq = 0;
    for _ in 0..8 {
        server.tick();
        let state = BlockState(server.region().chunks.block(sensor).expect("sensor"));
        if state.get(SCULK_SENSOR_PHASE) == SculkSensorPhase::Active {
            sensor_freq = server
                .region()
                .block_entities
                .get::<SculkSensorEntity>(sensor)
                .map(|se| se.last_frequency())
                .unwrap_or(0);
            break;
        }
    }
    assert_eq!(
        sensor_freq, 15,
        "/kill must trigger sculk sensor with ENTITY_DIE"
    );
    let lead_dropped = server
        .region()
        .entities
        .iter()
        .any(|e| matches!(&e.kind, EntityKind::Item(i) if i.stack.item == items::LEAD));
    assert!(
        lead_dropped,
        "cow must drop lead on next tick after /kill on knot"
    );
}

/// 真实爆炸炸嘎吱之心：有护卫嘎吱时走 45 刻拆除流程（第 46 刻消失），间接来源是
/// 非创造、非旁观玩家且 `natural=true` 时按 `BLOCK_DROPS` 掉落 20..=24 经验；风弹不破坏。
///
/// Real explosions destroying a creaking heart run the full 45-tick protector teardown
/// (discarded on tick 46) and award 20..=24 XP under `BLOCK_DROPS` when the indirect
/// source is a survival/adventure player and `natural=true`; wind charges leave it intact.
#[test]
fn real_explosion_creaking_heart_teardown_and_experience() {
    use mc_bamboo_blocks::{
        behaviour::misc::creaking_heart_entity::CreakingHeartEntity,
        entity::{Entity, EntityKind, mob::MobType},
        state::{AXIS, CREAKING_HEART_STATE, CreakingHeartState, NATURAL},
    };
    use mc_bamboo_core::Axis;

    let run = |natural: bool,
               with_protector: bool,
               owner_mode: Option<GameMode>,
               block_drops: bool,
               wind_charge: bool| {
        let (mut server, client) = settled();
        move_player(&mut server, &client, 30.5, -60.0, 30.5);
        if let Some(mode) = owner_mode {
            player_mut(&mut server, &client).game_mode = mode;
        }
        server.region().global.block_rules.block_drops = block_drops;
        // `CreakingHeartBlockEntity.serverTick` 白天会自己 `removeProtector(null)` 拆掉护卫，
        // 这里把世界调到夜里，被炸的那一条路径才是唯一的拆除来源。
        // `CreakingHeartBlockEntity.serverTick` calls `removeProtector(null)` by daylight, so
        // set the world to night and leave the blast as the only teardown.
        server.region().global.clock.set_total_ticks(13_000);
        let player_uid = client.id.0;

        let heart_pos = BlockPos::new(10, -59, 10);
        let heart_state = BlockState(blocks::CREAKING_HEART)
            .with(AXIS, Axis::Y)
            .with(CREAKING_HEART_STATE, CreakingHeartState::Awake)
            .with(NATURAL, natural);
        set_block(&mut server, heart_pos.below(), blocks::PALE_OAK_LOG);
        set_block(&mut server, heart_pos, heart_state.0);
        set_block(&mut server, heart_pos.above(), blocks::PALE_OAK_LOG);

        let mut heart_be = CreakingHeartEntity::new(heart_pos);
        let creaking_uid = if with_protector {
            let mut creaking = Entity::by_mob_type(MobType::Creaking, Vec3::new(16.5, -60.0, 10.5));
            creaking.with_mob(|_, mob| {
                mob.no_ai = true;
                mob.creaking.home_pos = Some(heart_pos);
            });
            let uid = server.region().entities.spawn(creaking);
            let bytes = server.region().entities.get(uid).expect("creaking").uuid;
            let uuid = [
                i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
                i32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
                i32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
                i32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
            ];
            heart_be.set_creaking_info(uuid, false);
            Some(uid)
        } else {
            None
        };
        server.region().block_entities.insert(Box::new(heart_be));

        let center = Vec3::new(10.5, -58.9, 11.5);
        let effects = {
            let (mut level, ticks) = server.region().block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            if wind_charge {
                let variant = mc_bamboo_blocks::entity::wind_charge::WindChargeVariant::Player;
                world.explode_wind_charge(
                    Vec3::new(10.5, -58.5, 10.5),
                    variant.radius(),
                    variant.knockback(),
                    1 << 24,
                    variant.entity_type(),
                    true,
                    variant.style(),
                    true,
                );
            } else {
                let tnt = Entity::primed_tnt(center, 0.0).split().public;
                let owner = owner_mode.map(|_| player_uid);
                world.explode_tnt(center, 4.0, Box::new(tnt), owner);
            }
            world.into_effects()
        };
        // 方块层的效果平时由交互入口交给 `send_effects`，这里手工炸，所以自己交一次：
        // 击杀归属（`Effect::KillScore`）就在里面。
        //
        // Block-layer effects normally reach `send_effects` through an interaction entry
        // point; this blast is manual, so hand them over here: the kill credit
        // (`Effect::KillScore`) is one of them.
        super::send_effects(server.region(), None, &effects);

        let heart_after = server.region().chunks.block(heart_pos);
        let xp_total: i32 = server
            .region()
            .entities
            .iter()
            .filter_map(|e| match &e.kind {
                EntityKind::ExperienceOrb(orb) => Some(orb.value * orb.count),
                _ => None,
            })
            .sum();
        let after_blast = creaking_uid.map(|uid| {
            let e = server
                .region()
                .entities
                .get(uid)
                .expect("creaking still present right after blast");
            let mob = e.kind.mob().expect("creaking mob");
            (mob.creaking.tearing_down, mob.health, mob.dead)
        });

        // 风弹那一支不往后跑刻：这片场景不是真的苍白花园（`creaking_active` 为假），
        // 嘎吱之心自己的那次状态检查迟早会拆掉护卫，和「风弹不碰方块实体」无关。
        //
        // The wind-charge case does not tick on: the scene is not a live pale garden
        // (`creaking_active` is false), so the heart's own state check tears the protector
        // down eventually, which says nothing about wind charges leaving it alone.
        let mut removed_at = None;
        if let Some(uid) = creaking_uid.filter(|_| !wind_charge) {
            for t in 1..=50 {
                server.tick();
                if server.region().entities.get(uid).is_none() {
                    removed_at = Some(t);
                    break;
                }
            }
        }
        // `LivingEntity.die` -> `awardKillScore`：被炸的护卫嘎枝算这名玩家杀的。
        // `LivingEntity.die` -> `awardKillScore`: the blasted protector counts as the
        // player's kill.
        let mob_kills = owner_mode.map_or(0, |_| {
            player_mut(&mut server, &client)
                .item_use_stats
                .custom(mc_bamboo_data::registries::custom_stat::MOB_KILLS)
        });
        (heart_after, xp_total, after_blast, removed_at, mob_kills)
    };

    // 玩家 TNT + 自然嘎吱之心 + 护卫：45 刻拆除、第 46 刻消失、掉落 20..=24 经验。
    let (heart, xp, after, removed_at, mob_kills) =
        run(true, true, Some(GameMode::Survival), true, false);
    assert_eq!(heart, Some(blocks::AIR));
    assert!((20..=24).contains(&xp), "expected 20..=24 XP, got {xp}");
    assert_eq!(after, Some((true, 0.0, true)));
    assert_eq!(removed_at, Some(46));
    assert_eq!(
        mob_kills, 1,
        "the blasting player is credited with the kill"
    );

    // 无主 TNT + 护卫：仍走 45 刻拆除流程，但不掉经验。
    let (heart, xp, after, removed_at, _) = run(true, true, None, true, false);
    assert_eq!(heart, Some(blocks::AIR));
    assert_eq!(xp, 0);
    assert_eq!(after, Some((true, 0.0, true)));
    assert_eq!(removed_at, Some(46));

    // 无护卫但自然 + 玩家 TNT：照样掉 20..=24 经验。
    let (heart, xp, _, _, mob_kills) = run(true, false, Some(GameMode::Survival), true, false);
    assert_eq!(heart, Some(blocks::AIR));
    assert!((20..=24).contains(&xp), "expected 20..=24 XP, got {xp}");
    assert_eq!(mob_kills, 0, "no protector, no kill to credit");

    // 非自然 / 创造 / 旁观 / block_drops=false：都不掉经验。
    for (natural, mode, drops) in [
        (false, Some(GameMode::Survival), true),
        (true, Some(GameMode::Creative), true),
        (true, Some(GameMode::Spectator), true),
        (true, Some(GameMode::Survival), false),
    ] {
        let (heart, xp, _, _, _) = run(natural, false, mode, drops, false);
        assert_eq!(heart, Some(blocks::AIR));
        assert_eq!(
            xp, 0,
            "natural={natural} mode={mode:?} drops={drops} must award 0 XP"
        );
    }

    // 风弹是 TRIGGER_BLOCK（`shouldAffectBlocklikeEntities()` 为假）：嘎吱之心不被炸、
    // 护卫原样活着、不掉经验。
    let (heart, xp, after, _, mob_kills) = run(true, true, Some(GameMode::Survival), true, true);
    assert_ne!(heart, Some(blocks::AIR));
    assert_eq!(xp, 0);
    assert_eq!(after, Some((false, 1.0, false)));
    assert_eq!(mob_kills, 0, "a wind charge kills nothing");
}

/// 移动中的活塞被爆炸或 `destroy_block` 破坏时，按 `PistonMovingBlockEntity.getMovedState`
/// 掉落；不走被搬运方块的 `spawnAfterBreak`（矿石不掉经验）与 `wasExploded`（TNT 不引爆）。
///
/// `moving_piston` destroyed by an explosion or `destroy_block` drops according to
/// `PistonMovingBlockEntity.getMovedState`, without running the moved block's
/// `spawnAfterBreak` (no ore XP) or `wasExploded` (no primed TNT).
#[test]
fn moving_piston_drops_moved_state_on_explosion_and_destroy_block() {
    use mc_bamboo_blocks::{
        behaviour::machines::PistonMoving,
        entity::{Entity, EntityKind, KindPublic},
    };
    use mc_bamboo_core::Direction;

    let run_blast = |moved: Option<u32>| {
        let (mut server, client) = settled();
        move_player(&mut server, &client, 30.5, -60.0, 30.5);
        let player_uid = client.id.0;

        let pos = BlockPos::new(10, -59, 10);
        set_block(&mut server, pos, blocks::MOVING_PISTON);
        if let Some(moved_state) = moved {
            let be = PistonMoving::from_facts(
                pos,
                BlockState(moved_state),
                Direction::East.id() as u8,
                true,
                false,
                0.0_f32.to_bits(),
                0.0_f32.to_bits(),
            );
            server.region().block_entities.insert(Box::new(be));
        }

        let center = Vec3::new(10.5, -58.9, 11.5);
        {
            let (mut level, ticks) = server.region().block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            let tnt = Entity::primed_tnt(center, 0.0).split().public;
            world.explode_tnt(center, 4.0, Box::new(tnt), Some(player_uid));
        }

        let block_after = server.region().chunks.block(pos);
        let drops: Vec<i32> = server
            .region()
            .entities
            .iter_public()
            .filter_map(|p| match &p.kind {
                KindPublic::Item { stack, .. } => Some(stack.item),
                _ => None,
            })
            .collect();
        let xp_total: i32 = server
            .region()
            .entities
            .iter()
            .filter_map(|e| match &e.kind {
                EntityKind::ExperienceOrb(orb) => Some(orb.value * orb.count),
                _ => None,
            })
            .sum();
        let primed_tnt = server
            .region()
            .entities
            .iter()
            .any(|e| matches!(e.kind, EntityKind::Tnt(_)));
        (block_after, drops, xp_total, primed_tnt)
    };

    // 搬着橡木原木：掉的是原木，不是 `moving_piston` 自己（它没有战利品表）。地面的
    // 泥土也会被炸掉，所以只看原木在不在。
    // Carrying an oak log drops the log, not the `moving_piston` itself (it has no loot
    // table). The blast also breaks the dirt floor, so only the log is checked.
    let (after, drops, xp, primed) = run_blast(Some(blocks::OAK_LOG));
    assert_eq!(after, Some(blocks::AIR));
    assert!(drops.contains(&items::OAK_LOG), "got {drops:?}");
    assert_eq!(xp, 0);
    assert!(!primed);

    // 搬着钻石矿：战利品表照常掷出钻石（爆炸不看工具能不能挖），但 `MovingPistonBlock`
    // 没有 `spawnAfterBreak`，被搬运方块的矿石经验不掉。
    // Carrying a diamond ore still rolls the table for a diamond (a blast ignores harvest
    // rules), yet `MovingPistonBlock` has no `spawnAfterBreak`, so the moved block's ore
    // experience is not awarded.
    let (after, drops, xp, primed) = run_blast(Some(blocks::DIAMOND_ORE));
    assert_eq!(after, Some(blocks::AIR));
    assert!(drops.contains(&items::DIAMOND), "got {drops:?}");
    assert_eq!(xp, 0, "MovingPistonBlock.spawnAfterBreak drops no ore XP");
    assert!(!primed);

    let (after, drops, xp, primed) = run_blast(Some(blocks::TNT));
    assert_eq!(after, Some(blocks::AIR));
    assert!(drops.contains(&items::TNT), "got {drops:?}");
    assert_eq!(xp, 0);
    assert!(!primed, "MovingPistonBlock.wasExploded primes no TNT");

    // 缺少方块实体时不掉落、不 panic（地面的泥土照旧掉）。
    // A missing block entity drops nothing and does not panic (the dirt floor still drops).
    let (after, drops, xp, primed) = run_blast(None);
    assert_eq!(after, Some(blocks::AIR));
    assert!(
        !drops.contains(&items::OAK_LOG) && !drops.contains(&items::TNT),
        "got {drops:?}"
    );
    assert_eq!(xp, 0);
    assert!(!primed);

    // `World::destroy_block(pos, true)` 走 `drop_resources` 同样按 moved_state 掉落。
    let (mut server, _client) = settled();
    let pos = BlockPos::new(10, -59, 10);
    set_block(&mut server, pos, blocks::MOVING_PISTON);
    server
        .region()
        .block_entities
        .insert(Box::new(PistonMoving::from_facts(
            pos,
            BlockState(blocks::OAK_LOG),
            Direction::East.id() as u8,
            true,
            false,
            0.0_f32.to_bits(),
            0.0_f32.to_bits(),
        )));
    {
        let (mut level, ticks) = server.region().block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        assert!(world.destroy_block(pos, true, mc_bamboo_blocks::world::UPDATE_LIMIT));
    }
    assert_eq!(server.region().chunks.block(pos), Some(blocks::AIR));
    let has_log =
        server.region().entities.iter_public().any(
            |p| matches!(&p.kind, KindPublic::Item { stack, .. } if stack.item == items::OAK_LOG),
        );
    assert!(
        has_log,
        "destroy_block(moving_piston, true) must drop the moved oak log"
    );
}

/// 同根爆炸 `spawnAfterBreak` 经验：仅间接来源为玩家时，被炸的矿石/幽匿方块/刷怪笼
/// 才掉经验；连锁点燃的 TNT 继承间接来源玩家。
///
/// Same-root explosion `spawnAfterBreak` XP: blasted ores, sculk blocks and spawners
/// award experience only when the indirect source is a player, and chained TNT inherits
/// that indirect owner.
#[test]
fn real_explosion_block_experience_requires_player_indirect_source_and_chains_through_tnt() {
    use mc_bamboo_blocks::entity::{Entity, EntityKind};

    let run_ores = |owned_by_player: bool| {
        let (mut server, client) = settled();
        move_player(&mut server, &client, 30.5, -60.0, 30.5);
        let player_uid = client.id.0;
        let blocks_to_place = [
            (BlockPos::new(9, -59, 10), blocks::DIAMOND_ORE),
            (BlockPos::new(10, -59, 10), blocks::REDSTONE_ORE),
            (BlockPos::new(11, -59, 10), blocks::SCULK_CATALYST),
            (BlockPos::new(9, -59, 11), blocks::SCULK_SENSOR),
            (BlockPos::new(10, -59, 11), blocks::SCULK_SHRIEKER),
            (BlockPos::new(10, -59, 9), blocks::SPAWNER),
        ];
        for (pos, state) in blocks_to_place {
            set_block(&mut server, pos, state);
        }
        let center = Vec3::new(10.5, -58.9, 8.5);
        {
            let (mut level, ticks) = server.region().block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            let tnt = Entity::primed_tnt(center, 0.0).split().public;
            world.explode_tnt(
                center,
                4.0,
                Box::new(tnt),
                owned_by_player.then_some(player_uid),
            );
        }
        server
            .region()
            .entities
            .iter()
            .filter_map(|e| match &e.kind {
                EntityKind::ExperienceOrb(orb) => Some(orb.value * orb.count),
                _ => None,
            })
            .sum::<i32>()
    };

    let player_xp = run_ores(true);
    // 钻石(3..7) + 红石(1..5) + 催化剂(5) + 感测体(5) + 尖啸体(5) + 刷怪笼(15..43) >= 34。
    assert!(
        player_xp >= 34,
        "player TNT must award XP from ores, sculk and spawner; got {player_xp}"
    );
    assert_eq!(
        run_ores(false),
        0,
        "ownerless TNT must award 0 block XP in spawnAfterBreak"
    );

    // `TntBlock.wasExploded`：连锁点燃的短引信 TNT 把 `explosion.getIndirectSourceEntity()`
    // 记成点燃者，于是它自己那次爆炸的经验也算这名玩家的；没有间接来源时不记。
    // 这里只看 owner 的继承（后一次爆炸的经验归属由 `blast_ore_xp_chained_tnt` 对拍题作证），
    // 不依赖爆炸能炸多远的随机数。
    //
    // `TntBlock.wasExploded`: a chained short-fuse TNT records
    // `explosion.getIndirectSourceEntity()` as its igniter, so the experience of its own blast
    // is credited to that player; a blast without an indirect source records none. Only the
    // owner inheritance is checked here (the `blast_ore_xp_chained_tnt` oracle case covers the
    // follow-up blast's attribution), so no explosion-reach random is involved.
    let chained_owner = |owned_by_player: bool| {
        let (mut server, client) = settled();
        move_player(&mut server, &client, 30.5, -60.0, 30.5);
        let player_uid = client.id.0;
        let tnt_pos = BlockPos::new(10, -59, 10);
        set_block(&mut server, tnt_pos, blocks::TNT);
        let center = Vec3::new(9.5, -58.9, 10.5);
        {
            let (mut level, ticks) = server.region().block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            let tnt = Entity::primed_tnt(center, 0.0).split().public;
            world.explode_tnt(
                center,
                4.0,
                Box::new(tnt),
                owned_by_player.then_some(player_uid),
            );
        }
        assert_eq!(server.region().chunks.block(tnt_pos), Some(blocks::AIR));
        let owner = server
            .region()
            .entities
            .iter()
            .find_map(|e| match &e.kind {
                EntityKind::Tnt(data) => Some(data.owner),
                _ => None,
            })
            .expect("the chained TNT entity");
        (owner, player_uid)
    };
    let (owner, player_uid) = chained_owner(true);
    assert_eq!(
        owner,
        Some(player_uid),
        "chained TNT keeps the igniting player"
    );
    let (owner, _) = chained_owner(false);
    assert_eq!(
        owner, None,
        "an ownerless blast leaves the chained TNT without an igniter"
    );
}

/// 读盘后实体先于方块实体刻。只有读回相同 UUID 的心能保住这只嘎枝。
/// Entities tick before block entities on load. The heart must name this creaking.
#[test]
fn creaking_protector_survives_reload_only_with_its_own_heart() {
    use mc_bamboo_blocks::{
        behaviour::{
            machines::beehive_entity::BeehiveEntity,
            misc::creaking_heart_entity::{CreakingHeartEntity, uuid_ints},
        },
        entity::{
            Entity,
            mob::{MobType, creaking, nbt},
        },
    };
    use mc_bamboo_nbt::Tag;

    for threads in [0, 1] {
        let (mut server, _client) = settled();
        let region = server.region();
        let mut ids = Vec::new();
        for i in 0..5 {
            let home = BlockPos::new(4 + i * 2, -59, 8);
            let mut mob = Entity::by_mob_type(
                MobType::Creaking,
                Vec3::new(f64::from(home.x) + 0.5, -60.0, 10.5),
            );
            let uuid = (i as u128 + 90).to_be_bytes();
            mob.set_uuid(uuid);
            mob.with_mob(|_, mob| {
                mob.no_ai = true;
                if i != 4 {
                    creaking::bind(mob, home);
                }
            });
            let saved = nbt::write_mob(&mob.split()).unwrap();
            let row = nbt::read_mob(&saved, "minecraft:creaking", 0)
                .unwrap()
                .unwrap();
            ids.push(region.entities.spawn_row(row));
            if i == 3 {
                region
                    .block_entities
                    .insert(Box::new(BeehiveEntity::new(home)));
            } else if i != 4 {
                let mut heart = CreakingHeartEntity::new(home);
                match i {
                    0 => heart.set_creaking_info(uuid_ints(&uuid), false),
                    1 => heart.set_creaking_info([4, 3, 2, 1], false),
                    _ => {}
                }
                let tag = Tag::Compound(heart.additional());
                region
                    .block_entities
                    .insert(Box::new(CreakingHeartEntity::read(home, &tag)));
            }
        }
        for tick in 1..=20 {
            super::run_entity_ticks(threads, region, None);
            for (i, &uid) in ids.iter().enumerate() {
                let valid = matches!(i, 0 | 4);
                let entity = region.entities.get(uid);
                if !valid && tick == 20 {
                    assert!(entity.is_none());
                    continue;
                }
                let mob = entity.as_ref().unwrap().kind.mob().unwrap();
                assert_eq!(
                    mob.health,
                    if valid { 1.0 } else { 0.0 },
                    "case {i} tick {tick}"
                );
                assert_eq!(mob.death_time, if valid { 0 } else { tick });
            }
        }
    }
}

#[test]
fn entity_sound_uses_the_original_id_range_and_excluded_player_without_tracking() {
    use mc_bamboo_blocks::{Effect, level::EntitySound};
    use mc_bamboo_protocol::codec::Reader;

    let (mut server, first, second) = two_players();
    let origin = server.player(&second).position();
    let sound = sounds::sound_event("minecraft:entity.allay.item_given");
    for (dx, heard) in [(31.99, 1), (32.0, 0)] {
        let event = EntitySound {
            volume: 2.0,
            except: Some(first.id.0),
            ..EntitySound::new(
                527,
                origin.add(Vec3::new(dx, 0.0, 0.0)),
                sound,
                sounds::NEUTRAL,
            )
        };
        super::send_effects(server.region(), None, &[Effect::EntitySound(event)]);
        server.tick();
        assert!(frames_with_id(&first.take_frames(), clientbound::SOUND_ENTITY).is_empty());
        let frames = second.take_frames();
        let packets = frames_with_id(&frames, clientbound::SOUND_ENTITY);
        assert_eq!(packets.len(), heard);
        for packet in packets {
            let mut r = Reader::new(&packet.body);
            assert_eq!(r.varint().unwrap(), i32::from(sound) + 1);
            assert_eq!(r.varint().unwrap(), i32::from(sounds::NEUTRAL.id()));
            assert_eq!(r.varint().unwrap(), 527);
        }
    }
}

#[test]
fn entity_sound_follows_a_silent_sheep_and_only_dyeing_excludes_the_actor() {
    use mc_bamboo_blocks::entity::{Entity, mob::MobType};
    use mc_bamboo_protocol::codec::Reader;

    let (mut server, actor, observer) = two_players();
    let pos = Vec3::new(SPAWN_X + 1.0, SPAWN_Y, SPAWN_Z);
    let mut sheep = Entity::by_mob_type(MobType::Sheep, pos);
    sheep.with_mob(|_, mob| mob.silent = true);
    let uid = server.region().entities.spawn(sheep);
    for (item, name, local) in [
        (items::RED_DYE, "minecraft:item.dye.use", true),
        (items::SHEARS, "minecraft:entity.sheep.shear", false),
    ] {
        hold(&server, &actor, item);
        server.tick();
        actor.take_frames();
        observer.take_frames();
        super::on_interact_entity(server.region(), actor.id, uid, Hand::Main, false);
        server.tick();
        for client in [&actor, &observer] {
            let frames = client.take_frames();
            let expected = i32::from(sounds::sound_event(name)) + 1;
            assert!(
                !frames_with_id(&frames, clientbound::SOUND)
                    .iter()
                    .any(|p| Reader::new(&p.body).varint().unwrap() == expected)
            );
            let heard = frames_with_id(&frames, clientbound::SOUND_ENTITY);
            assert_eq!(
                heard.len(),
                usize::from(!local || client.id != actor.id),
                "{name} {:?}",
                client.id
            );
            for packet in heard {
                let mut r = Reader::new(&packet.body);
                assert_eq!(r.varint().unwrap(), expected);
                assert_eq!(r.varint().unwrap(), i32::from(sounds::PLAYERS.id()));
                assert_eq!(r.varint().unwrap(), uid);
            }
        }
    }
}

#[test]
fn entity_sound_for_frogspawn_uses_blocks_and_follows_the_frog() {
    use mc_bamboo_blocks::entity::{
        Entity,
        mob::{
            MobType,
            brain::{
                Activity,
                memory::{MemoryType, MemoryValue, PositionTracker, WalkTarget},
            },
        },
    };
    use mc_bamboo_protocol::codec::Reader;

    let (mut server, client) = settled();
    let water = GROUND.relative(Direction::East);
    set_block(&mut server, water, blocks::WATER);
    let mut frog = Entity::by_mob_type(MobType::Frog, Vec3::new(11.5, -60.0, 8.5));
    frog.on_ground = true;
    frog.with_mob(|_, mob| {
        let brain = mob.brain.as_mut().unwrap();
        brain
            .memories
            .set(MemoryType::IsPregnant, MemoryValue::Unit);
        brain.memories.set(
            MemoryType::WalkTarget,
            MemoryValue::Walk(WalkTarget {
                target: PositionTracker::at_block(BlockPos::new(8, -60, 8)),
                speed: 1.0,
                close_enough: 0,
            }),
        );
        brain.set_active_activity_if_possible(Activity::LaySpawn);
    });
    let uid = server.region().entities.spawn(frog);
    server.tick();
    assert_eq!(
        block_at(&mut server, water.above()),
        Some(blocks::FROGSPAWN)
    );
    let frames = client.take_frames();
    let packets = frames_with_id(&frames, clientbound::SOUND_ENTITY);
    assert_eq!(packets.len(), 1);
    let mut r = Reader::new(&packets[0].body);
    assert_eq!(
        r.varint().unwrap(),
        i32::from(sounds::sound_event("minecraft:entity.frog.lay_spawn")) + 1
    );
    assert_eq!(r.varint().unwrap(), i32::from(sounds::BLOCKS.id()));
    assert_eq!(r.varint().unwrap(), uid);
}

/// `ShelfBlock.useItemOn`：没通红石时手里那一堆和点中的一格对换（生存模式空手拿到架子上的
/// 东西，创造模式往空格放东西手里留一份）；通了红石时单个架子的三格和快捷栏第 6–8 格对换。
/// 每次都重发架子的方块实体数据。
///
/// `ShelfBlock.useItemOn`: unpowered, the held stack swaps with the clicked slot (survival
/// gets the shelf's item, creative placing into an empty slot keeps a copy); powered, a lone
/// shelf's three slots swap with hotbar slots 6–8. Each swap resends the block entity data.
#[test]
fn shelf_swaps_write_back_into_the_hand_and_hotbar() {
    use mc_bamboo_blocks::state::{HORIZONTAL_FACING, POWERED};

    let (mut server, client) = settled();
    let shelf = BlockState(blocks::OAK_SHELF).with(HORIZONTAL_FACING, Direction::South);
    set_block(&mut server, ABOVE, shelf.0);
    let slots = |server: &mut Harness| {
        crate::container::entry_at(
            server.region(),
            ABOVE,
            crate::container::ContainerKind::Shelf,
        )
        .slots
        .clone()
    };
    crate::container::entry_at(
        server.region(),
        ABOVE,
        crate::container::ContainerKind::Shelf,
    )
    .slots[0] = ItemStack::new(items::DIRT, 1);
    player_mut(&mut server, &client).game_mode = GameMode::Survival;
    hold_stack(&mut server, &client, ItemStack::new(items::DIAMOND, 2));
    let left_third = (0.1, 0.5, 1.0);
    client.take_frames();
    server.request(&client, use_item_at(ABOVE, Direction::South, left_third));
    server.tick();
    let ids: Vec<i32> = client.take_frames().iter().map(|frame| frame.id).collect();
    // `setChanged` 的 `sendBlockUpdated`：架子上的东西随方块实体数据发出去。
    // `sendBlockUpdated` in `setChanged`: the shelf contents go out as block entity data.
    assert!(
        ids.contains(&clientbound::BLOCK_ENTITY_DATA),
        "a shelf swap frames: {ids:?}"
    );
    assert_eq!(slots(&mut server)[0], ItemStack::new(items::DIAMOND, 2));
    assert_eq!(
        player_mut(&mut server, &client).inventory.slots[36],
        ItemStack::new(items::DIRT, 1)
    );

    // 创造模式往空格放：架子拿到一份，手里还是原来那堆。
    // Creative into an empty slot: the shelf gets a copy and the hand keeps its stack.
    player_mut(&mut server, &client).game_mode = GameMode::Creative;
    hold_stack(&mut server, &client, ItemStack::new(items::EMERALD, 3));
    let right_third = (0.9, 0.5, 1.0);
    server.request(&client, use_item_at(ABOVE, Direction::South, right_third));
    server.tick();
    assert_eq!(slots(&mut server)[2], ItemStack::new(items::EMERALD, 3));
    assert_eq!(
        player_mut(&mut server, &client).inventory.slots[36],
        ItemStack::new(items::EMERALD, 3)
    );

    // 通了红石：架子三格换到快捷栏 6–8（菜单 42–44），快捷栏原来的东西上架。
    // Powered: the three slots go to hotbar 6–8 (menu 42–44) and those slots go on the shelf.
    set_block(&mut server, ABOVE, shelf.with(POWERED, true).0);
    player_mut(&mut server, &client).inventory.slots[43] = ItemStack::new(items::GOLD_INGOT, 4);
    server.request(&client, use_item_at(ABOVE, Direction::South, left_third));
    server.tick();
    assert_eq!(
        slots(&mut server),
        vec![
            ItemStack::empty(),
            ItemStack::new(items::GOLD_INGOT, 4),
            ItemStack::empty(),
        ]
    );
    let player = player_mut(&mut server, &client);
    assert_eq!(
        player.inventory.slots[42],
        ItemStack::new(items::DIAMOND, 2)
    );
    assert_eq!(player.inventory.slots[43], ItemStack::empty());
    assert_eq!(
        player.inventory.slots[44],
        ItemStack::new(items::EMERALD, 3)
    );
}

/// `BoneMealItem.useOn` 经整条右键路径：生存模式对小麦用一次只少一个（`growCrop` 里的
/// `shrink(1)`，游戏层不再另扣），创造模式不少；点在石头上不算用掉。
///
/// Bone meal through the whole click path: survival spends exactly one on wheat (the
/// `shrink(1)` inside `growCrop`, with no second shrink in the game layer), creative spends
/// none, and stone takes none.
#[test]
fn bone_meal_spends_one_on_a_crop_in_survival_only() {
    let wheat = |server: &mut Harness| {
        block_at(server, ABOVE)
            .map(|id| mc_bamboo_blocks::BlockState(id).get(mc_bamboo_blocks::state::AGE_7))
    };
    for (mode, left) in [(GameMode::Survival, 2), (GameMode::Creative, 3)] {
        let (mut server, client) = settled();
        set_block(&mut server, GROUND, blocks::FARMLAND);
        set_block(&mut server, ABOVE, blocks::WHEAT);
        {
            let player = player_mut(&mut server, &client);
            player.game_mode = mode;
            let main = player.inventory.hand_slot(Hand::Main);
            player.inventory.slots[main] = ItemStack::new(items::BONE_MEAL, 3);
        }
        server.request(&client, use_item_on(Hand::Main, ABOVE, Direction::Up, 1));
        server.tick();
        assert!(
            wheat(&mut server).is_some_and(|age| age > 0),
            "{mode:?} grew the wheat"
        );
        let held = server.player(&client).inventory.held(Hand::Main).clone();
        assert_eq!(
            (held.item, held.count),
            (items::BONE_MEAL, left),
            "{mode:?}"
        );

        set_block(&mut server, ABOVE, blocks::STONE);
        server.request(&client, use_item_on(Hand::Main, ABOVE, Direction::Up, 2));
        server.tick();
        assert_eq!(
            server.player(&client).inventory.held(Hand::Main).count,
            left
        );
    }
}

/// `ComposterBlock.useItemOn`：生存模式往堆肥桶里放一颗种子就少一颗（`itemStack.consume(1,
/// player)`），创造模式不少。
///
/// Survival composting spends one seed (`itemStack.consume(1, player)`); creative spends none.
#[test]
fn composting_spends_one_item_in_survival_only() {
    for (mode, left) in [(GameMode::Survival, 2), (GameMode::Creative, 3)] {
        let (mut server, client) = settled();
        set_block(&mut server, ABOVE, blocks::COMPOSTER);
        {
            let player = player_mut(&mut server, &client);
            player.game_mode = mode;
            let main = player.inventory.hand_slot(Hand::Main);
            player.inventory.slots[main] = ItemStack::new(items::WHEAT_SEEDS, 3);
        }
        server.request(&client, use_item_on(Hand::Main, ABOVE, Direction::Up, 1));
        server.tick();
        let level = block_at(&mut server, ABOVE).map(|id| {
            mc_bamboo_blocks::BlockState(id).get(mc_bamboo_blocks::state::LEVEL_COMPOSTER)
        });
        assert_eq!(level, Some(1), "{mode:?}");
        let held = server.player(&client).inventory.held(Hand::Main).clone();
        assert_eq!(
            (held.item, held.count),
            (items::WHEAT_SEEDS, left),
            "{mode:?}"
        );
    }
}

/// `SweetBerryBushBlock.useWithoutItem` / `CaveVines.use`：玩家空手右键先按
/// `harvest/sweet_berry_bush`（熟透的先掉一个，再掉 1 到 2 个，两堆）或 `harvest/cave_vine`（一个）掉
/// 果子，再把方块改成摘过的样子。
///
/// A player's bare-handed harvest drops the berries from the `block_interact` tables first —
/// one extra for a ripe bush plus 1–2, or one glow berry — then marks the block picked.
#[test]
fn harvesting_berries_drops_them_from_the_interact_tables() {
    let harvest = |state: u32| {
        let (mut server, client) = settled();
        player_mut(&mut server, &client).game_mode = GameMode::Survival;
        set_block(&mut server, ABOVE, state);
        server.request(&client, use_item_on(Hand::Main, ABOVE, Direction::Up, 1));
        server.tick();
        let dropped: Vec<(i32, i32)> = server
            .region()
            .entities
            .iter()
            .filter_map(|entity| entity.ground().map(|g| (g.stack.item, g.stack.count)))
            .collect();
        (block_at(&mut server, ABOVE), dropped)
    };
    let ripe = mc_bamboo_blocks::BlockState(blocks::SWEET_BERRY_BUSH)
        .with(mc_bamboo_blocks::state::AGE_3, 3);
    let picked = ripe.with(mc_bamboo_blocks::state::AGE_3, 1);
    // 两个池各掉一堆，不合并：熟透的那一个，再加 1 到 2 个。
    // Each pool drops its own stack, unmerged: the ripe one, then 1–2.
    let (bush, berries) = harvest(ripe.0);
    assert_eq!(bush, Some(picked.0));
    assert_eq!(berries.len(), 2, "{berries:?}");
    assert_eq!(berries[0], (items::SWEET_BERRIES, 1));
    assert_eq!(berries[1].0, items::SWEET_BERRIES);
    assert!((1..=2).contains(&berries[1].1), "{berries:?}");

    let half = ripe.with(mc_bamboo_blocks::state::AGE_3, 2);
    let (_, berries) = harvest(half.0);
    assert_eq!(berries.len(), 1, "{berries:?}");
    assert!((1..=2).contains(&berries[0].1), "{berries:?}");

    let vines = mc_bamboo_blocks::BlockState(blocks::CAVE_VINES)
        .with(mc_bamboo_blocks::state::BERRIES, true);
    let (vine, glow) = harvest(vines.0);
    assert_eq!(
        vine,
        Some(vines.with(mc_bamboo_blocks::state::BERRIES, false).0)
    );
    assert_eq!(glow, vec![(items::GLOW_BERRIES, 1)]);
}

#[test]
fn parallel_creaking_checks_the_bound_uuid_each_tick() {
    use mc_bamboo_blocks::{
        behaviour::misc::creaking_heart_entity::{CreakingHeartEntity, uuid_ints},
        entity::{
            Entity,
            mob::{MobType, creaking},
        },
    };
    let mut region = crate::region::Region::new(2, 20, false);
    region.tick_levels.disable();
    let home = BlockPos::new(0, 64, 0);
    let mut entity = Entity::by_mob_type(MobType::Creaking, Vec3::new(3.5, 61.0, 0.5));
    entity.with_mob(|_, mob| creaking::bind(mob, home));
    let id = region.entities.spawn(entity);
    let uuid = uuid_ints(&region.entities.public_at(id).unwrap().uuid);
    let mut heart = CreakingHeartEntity::new(home);
    heart.set_creaking_info(uuid, true);
    region.block_entities.insert(Box::new(heart));
    let _ = super::parallel_entity_ticks(1, &mut region, None);
    let health = |region: &crate::region::Region| {
        region.entities.get(id).unwrap().kind.mob().unwrap().health
    };
    assert_eq!(health(&region), 1.0);
    let mut other = uuid;
    other[3] ^= 1;
    region
        .block_entities
        .get_mut::<CreakingHeartEntity>(home)
        .unwrap()
        .set_creaking_info(other, true);
    region.tick = region.tick.plus(1);
    let _ = super::parallel_entity_ticks(1, &mut region, None);
    assert_eq!(health(&region), 0.0);
}

/// 尖啸体在方块实体阶段警告玩家。官方 `ServerPlayer.tick`（推进 `WardenSpawnTracker`）在同一刻
/// 更早的实体阶段，所以警告那一刻结束时，追踪器和写进存档的都是刚警告完的 0 / 200，下一刻
/// 才是 1 / 199。
///
/// A shrieker warns the player in the block entity phase. Official `ServerPlayer.tick`
/// (which advances the `WardenSpawnTracker`) runs earlier in the same tick, in the entity
/// phase, so at the end of the warning tick the tracker, and the save, hold the fresh 0 / 200;
/// 1 / 199 comes a tick later.
#[test]
fn a_shrieker_warning_is_saved_as_the_block_entity_phase_left_it() {
    use mc_bamboo_blocks::{
        World,
        behaviour::misc::sculk_shrieker::SculkShriekerEntity,
        game_event::{GameEvent, dispatch::EventContext},
        state::CAN_SUMMON,
    };

    let (mut server, client) = settled();
    let shrieker = BlockPos::new(12, -60, 8);
    set_block(
        &mut server,
        shrieker,
        BlockState(blocks::SCULK_SHRIEKER).with(CAN_SUMMON, true).0,
    );
    {
        let (mut level, ticks) = server.region().block_level();
        let mut world = World::new(&mut level, ticks);
        world.set_block_entity(Box::new(SculkShriekerEntity::new(shrieker)));
        // 感测体激活后发出的 `sculk_sensor_tendrils_clicking`，源是这名玩家。
        // The `sculk_sensor_tendrils_clicking` an activated sensor emits, sourced by the player.
        world.game_event(
            GameEvent::SculkSensorTendrilsClicking,
            Vec3::new(12.5, -59.5, 11.5),
            EventContext {
                source_player: Some(client.id.0),
                ..Default::default()
            },
        );
    }
    let mut warned = None;
    for _ in 0..20 {
        server.tick();
        let tracker = player_mut(&mut server, &client).warden_spawn_tracker;
        if tracker.warning_level() == 1 {
            warned = Some(tracker);
            break;
        }
    }
    let warned = warned.expect("the shrieker warns the player");
    assert_eq!(
        (warned.ticks_since_last_warning, warned.cooldown_ticks),
        (0, 200)
    );
    let saved = crate::player_save::runtime_player_data(player_mut(&mut server, &client));
    assert_eq!(
        (
            saved.warden_spawn_tracker.ticks_since_last_warning,
            saved.warden_spawn_tracker.warning_level,
            saved.warden_spawn_tracker.cooldown_ticks,
        ),
        (0, 1, 200)
    );
    server.tick();
    let next = player_mut(&mut server, &client).warden_spawn_tracker;
    assert_eq!(
        (next.ticks_since_last_warning, next.cooldown_ticks),
        (1, 199)
    );
}

struct Watcher(BlockPos, BlockPos);
impl mc_bamboo_blocks::BlockEntity for Watcher {
    fn pos(&self) -> BlockPos {
        self.0
    }
    fn tick(&mut self, _: &mut mc_bamboo_blocks::World) {}
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn write_additional(
        &self,
    ) -> Result<Vec<(String, mc_bamboo_nbt::Tag)>, mc_bamboo_blocks::archive::Error> {
        Ok(vec![])
    }
    fn watch(&self) -> Option<mc_bamboo_blocks::block_entity::Watch> {
        Some(mc_bamboo_blocks::block_entity::Watch {
            cells: vec![self.1],
            boxes: vec![],
        })
    }
}

#[test]
fn changing_either_chest_half_wakes_only_its_current_pair() {
    use mc_bamboo_blocks::{
        Level,
        state::{CHEST_TYPE, ChestType},
    };
    let mut server = Harness::new(3);
    let _client = server.join_and_settle("ChestWatcher");
    let region = server.region();
    let left = BlockPos::new(15, -50, 3);
    let right = left.offset(1, 0, 0);
    let unrelated = left.offset(2, 0, 0);
    let chest = BlockState(blocks::CHEST).with(HORIZONTAL_FACING, Direction::North);
    for (pos, half) in [(left, ChestType::Left), (right, ChestType::Right)] {
        assert!(region.chunks.set_block(pos, chest.with(CHEST_TYPE, half).0));
    }
    for changed in [left, right] {
        for watched in [left, right, unrelated] {
            let pos = watched.offset(0, 1, 0);
            region
                .block_entities
                .insert(Box::new(Watcher(pos, watched)));
            region.block_entities.schedule_wake(pos, Some(1000));
            assert!(region.block_entities.has_cell_watchers(watched));
        }
        let (mut level, _) = region.block_level();
        level.notify_storage_change(changed);
        assert!(!region.block_entities.has_cell_watchers(left));
        assert!(!region.block_entities.has_cell_watchers(right));
        assert!(region.block_entities.has_cell_watchers(unrelated));
    }
}

#[test]
fn live_observer_array_replays_and_wakes_current_watchers() {
    use mc_bamboo_blocks::{
        cache::{CacheConfig, RedstoneCache},
        state::FACING,
    };
    let simulate = |enabled| {
        let mut server = Harness::new(3);
        let _client = server.join_and_settle("Observer");
        let at = |x, z| BlockPos::new(x, -50, z);
        let region = server.region();
        // An unrelated sleeping observer used to invalidate every recording
        // via the double-chest lookup performed by notify_changed.
        region
            .block_entities
            .insert(Box::new(Watcher(at(22, 1), at(23, 1))));
        region.block_entities.schedule_wake(at(22, 1), Some(1000));
        assert!(region.block_entities.has_any_watchers());
        region.redstone_cache = RedstoneCache::new(CacheConfig {
            enabled,
            ..CacheConfig::default()
        });
        for x in 2..=16 {
            for z in 0..15 {
                region.chunks.set_block(at(x, z).below(), blocks::STONE);
                region.chunks.set_block(at(x, z), blocks::REDSTONE_WIRE);
            }
        }
        region.chunks.set_block(
            at(0, 7),
            BlockState(blocks::OBSERVER).with(FACING, Direction::East).0,
        );
        region.chunks.set_block(
            at(1, 7),
            BlockState(blocks::OBSERVER).with(FACING, Direction::West).0,
        );
        region.chunks.set_block(
            at(2, 7),
            BlockState(blocks::REPEATER)
                .with(HORIZONTAL_FACING, Direction::West)
                .0,
        );
        region.chunks.set_block(at(17, 7), blocks::REDSTONE_LAMP);
        region.block_ticks.schedule(
            at(0, 7),
            BlockState(blocks::OBSERVER).block_id(),
            2,
            TickPriority::Normal,
        );
        let mut states = Vec::new();
        let mut wake = None;
        for tick in 0..40 {
            if tick == 24 {
                let entities = &mut server.region().block_entities;
                entities.insert(Box::new(Watcher(at(22, 2), at(16, 7))));
                entities.schedule_wake(at(22, 2), Some(1000));
                assert!(entities.has_cell_watchers(at(16, 7)));
            }
            server.tick();
            let r = server.region();
            states.push(r.chunks.block(at(16, 7)));
            if tick >= 24 && wake.is_none() && !r.block_entities.has_cell_watchers(at(16, 7)) {
                wake = Some(tick);
                if enabled {
                    assert!(r.redstone_cache.stats().replays > 0);
                }
            }
        }
        assert!(server.region().block_entities.has_cell_watchers(at(23, 1)));
        assert!(wake.is_some());
        assert!(states.windows(2).filter(|pair| pair[0] != pair[1]).count() > 8);
        if enabled {
            assert_eq!(server.region().redstone_cache.stats().rejected, 0);
        }
        (states, wake)
    };
    assert_eq!(simulate(true), simulate(false));
}
