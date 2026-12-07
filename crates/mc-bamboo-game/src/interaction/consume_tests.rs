//! 放方块扣物品：官方 `BlockItem.place` 最后的 `itemStack.consume(1, player)`。
//!
//! 生存模式扣一个并把那一格发给客户端；创造模式（`hasInfiniteMaterials`）不扣也不发。
//! 台阶合并、叠蜡烛、海泡菜、双格方块都走同一个 `place`，细雪桶放完换成空桶。
//!
//! Placing takes one item: the final `itemStack.consume(1, player)` of vanilla
//! `BlockItem.place`. Survival takes one and sends that slot; creative
//! (`hasInfiniteMaterials`) neither shrinks nor sends.

use mc_bamboo_blocks::state::{SLAB_TYPE, SlabType};
use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
use mc_bamboo_data::{blocks, items, packets::play::clientbound, registries::data_component_type};
use mc_bamboo_protocol::{
    components::ComponentValue,
    item::ItemStack,
    packet::play::{GameMode, PlayRequest},
    text::Component,
};

use crate::world::tests::{Client, Frame, Harness, frames_with_id};

/// 玩家站在 (8.5, -60, 8.5)，这一格在它东边，够得着，又不和玩家重叠。
const GROUND: BlockPos = BlockPos::new(11, -61, 8);
const ABOVE: BlockPos = BlockPos::new(11, -60, 8);
/// 主手：初始选中的快捷栏第一格。
const MAIN: usize = 36;

fn settled(mode: GameMode) -> (Harness, Client) {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家刚进来")
        .game_mode = mode;
    server.tick();
    client.take_frames();
    (server, client)
}

fn hold(server: &mut Harness, client: &Client, stack: ItemStack) {
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家在世界里")
        .inventory
        .slots[MAIN] = stack;
}

/// 把一项组件的值编成线上的字节，放进物品。
fn with_component(mut stack: ItemStack, component: i32, value: &ComponentValue) -> ItemStack {
    let mut bytes = Vec::new();
    value.write(&mut bytes);
    stack.added.push((component, bytes));
    stack
}

fn held(server: &mut Harness, client: &Client) -> ItemStack {
    server.region().players[&client.id].inventory.slots[MAIN].clone()
}

/// 主手右键 `pos` 的 `face` 面，点在 `cursor` 上。
fn click(server: &mut Harness, client: &Client, pos: BlockPos, cursor: (f32, f32, f32)) {
    server.request(
        client,
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos,
            face: Direction::Up,
            cursor,
            inside: false,
            world_border_hit: false,
            sequence: 1,
        },
    );
    server.tick();
}

fn click_top(server: &mut Harness, client: &Client, pos: BlockPos) -> Vec<Frame> {
    click(server, client, pos, (0.5, 1.0, 0.5));
    client.take_frames()
}

/// 这一刻收到的 `container_set_slot`：容器 0、主手那一格的个数。没有就是空表。
fn main_hand_slot_counts(frames: &[Frame]) -> Vec<i32> {
    frames_with_id(frames, clientbound::CONTAINER_SET_SLOT)
        .into_iter()
        .filter_map(|frame| {
            let mut reader = mc_bamboo_protocol::codec::Reader::new(&frame.body);
            let container = reader.varint().ok()?;
            let _state = reader.varint().ok()?;
            let slot = reader.i16().ok()?;
            (container == 0 && slot == MAIN as i16).then(|| reader.varint().unwrap_or(-1))
        })
        .collect()
}

#[test]
fn survival_placement_takes_one_and_sends_the_slot() {
    let (mut server, client) = settled(GameMode::Survival);
    hold(&mut server, &client, ItemStack::new(items::DIRT, 5));

    let frames = click_top(&mut server, &client, GROUND);

    assert_eq!(server.region().chunks.block(ABOVE), Some(blocks::DIRT));
    assert_eq!(held(&mut server, &client).count, 4);
    assert_eq!(main_hand_slot_counts(&frames), [4]);
}

#[test]
fn creative_placement_keeps_the_stack_and_sends_nothing() {
    let (mut server, client) = settled(GameMode::Creative);
    hold(&mut server, &client, ItemStack::new(items::DIRT, 5));

    let frames = click_top(&mut server, &client, GROUND);

    assert_eq!(server.region().chunks.block(ABOVE), Some(blocks::DIRT));
    assert_eq!(held(&mut server, &client).count, 5);
    assert!(main_hand_slot_counts(&frames).is_empty());
}

#[test]
fn adventure_placement_also_takes_one() {
    // 冒险模式不是 `instabuild`。能不能放由 `can_place_on` 管，放下去照样扣。
    // Adventure is not `instabuild`; `can_place_on` decides, and a placed block still costs one.
    let (mut server, client) = settled(GameMode::Adventure);
    let predicate = mc_bamboo_protocol::components::predicate::BlockPredicate {
        blocks: None,
        properties: None,
        nbt: None,
        components: Default::default(),
    };
    let stack = with_component(
        ItemStack::new(items::DIRT, 2),
        data_component_type::CAN_PLACE_ON,
        &ComponentValue::CanPlaceOn(vec![predicate]),
    );
    hold(&mut server, &client, stack);

    click_top(&mut server, &client, GROUND);

    assert_eq!(server.region().chunks.block(ABOVE), Some(blocks::DIRT));
    assert_eq!(held(&mut server, &client).count, 1);
}

#[test]
fn a_refused_placement_takes_nothing() {
    let (mut server, client) = settled(GameMode::Survival);
    server.region().chunks.set_block(ABOVE, blocks::STONE);
    hold(&mut server, &client, ItemStack::new(items::DIRT, 5));

    let frames = click_top(&mut server, &client, GROUND);

    assert_eq!(server.region().chunks.block(ABOVE), Some(blocks::STONE));
    assert_eq!(held(&mut server, &client).count, 5);
    assert!(main_hand_slot_counts(&frames).is_empty());
}

#[test]
fn the_last_item_empties_the_hand_after_its_components_move_into_the_block() {
    // 官方先 `updateBlockEntityComponents` 再 `consume`：最后一个带名字的箱子放下去，名字留在箱子上。
    // Vanilla moves the components before `consume`: the last named chest keeps its name.
    let (mut server, client) = settled(GameMode::Survival);
    let chest = with_component(
        ItemStack::new(items::CHEST, 1),
        data_component_type::CUSTOM_NAME,
        &ComponentValue::CustomName(Component::text("Loot")),
    );
    hold(&mut server, &client, chest);

    let frames = click_top(&mut server, &client, GROUND);

    assert!(held(&mut server, &client).is_empty());
    assert_eq!(main_hand_slot_counts(&frames), [0]);
    assert_eq!(
        server.region().block_items[&ABOVE].get(data_component_type::CUSTOM_NAME),
        Some(&ComponentValue::CustomName(Component::text("Loot")))
    );
}

#[test]
fn merging_a_slab_takes_one() {
    let (mut server, client) = settled(GameMode::Survival);
    let bottom = mc_bamboo_blocks::BlockState(blocks::OAK_SLAB).with(SLAB_TYPE, SlabType::Bottom);
    server.region().chunks.set_block(ABOVE, bottom.0);
    hold(&mut server, &client, ItemStack::new(items::OAK_SLAB, 3));

    // 点下半台阶的顶面（y = 0.5），新台阶合进同一格。
    click(&mut server, &client, ABOVE, (0.5, 0.5, 0.5));

    let merged =
        mc_bamboo_blocks::BlockState(server.region().chunks.block(ABOVE).expect("这一格在世界里"));
    assert_eq!(merged.get(SLAB_TYPE), SlabType::Double);
    assert_eq!(held(&mut server, &client).count, 2);
}

#[test]
fn a_second_candle_takes_one() {
    let (mut server, client) = settled(GameMode::Survival);
    server.region().chunks.set_block(ABOVE, blocks::CANDLE);
    hold(&mut server, &client, ItemStack::new(items::CANDLE, 3));

    click(&mut server, &client, ABOVE, (0.5, 0.4, 0.5));

    let candles =
        mc_bamboo_blocks::BlockState(server.region().chunks.block(ABOVE).expect("这一格在世界里"));
    assert_eq!(candles.get(mc_bamboo_blocks::state::CANDLES), 2);
    assert_eq!(held(&mut server, &client).count, 2);
}

#[test]
fn a_door_takes_one_for_both_halves() {
    let (mut server, client) = settled(GameMode::Survival);
    hold(&mut server, &client, ItemStack::new(items::OAK_DOOR, 2));

    click_top(&mut server, &client, GROUND);

    assert!(
        mc_bamboo_blocks::BlockState(server.region().chunks.block(ABOVE).unwrap())
            .is(blocks::OAK_DOOR)
    );
    assert!(
        mc_bamboo_blocks::BlockState(server.region().chunks.block(ABOVE.above()).unwrap())
            .is(blocks::OAK_DOOR)
    );
    assert_eq!(held(&mut server, &client).count, 1);
}

#[test]
fn powder_snow_leaves_an_empty_bucket_in_survival_only() {
    let (mut server, client) = settled(GameMode::Survival);
    hold(
        &mut server,
        &client,
        ItemStack::new(items::POWDER_SNOW_BUCKET, 1),
    );
    let frames = click_top(&mut server, &client, GROUND);
    assert_eq!(
        server.region().chunks.block(ABOVE),
        Some(blocks::POWDER_SNOW)
    );
    assert_eq!(held(&mut server, &client), ItemStack::new(items::BUCKET, 1));
    assert_eq!(main_hand_slot_counts(&frames), [1]);

    let (mut server, client) = settled(GameMode::Creative);
    hold(
        &mut server,
        &client,
        ItemStack::new(items::POWDER_SNOW_BUCKET, 1),
    );
    click_top(&mut server, &client, GROUND);
    assert_eq!(
        server.region().chunks.block(ABOVE),
        Some(blocks::POWDER_SNOW)
    );
    assert_eq!(
        held(&mut server, &client),
        ItemStack::new(items::POWDER_SNOW_BUCKET, 1)
    );
}

#[test]
fn a_lily_pad_placed_from_the_air_takes_one() {
    // `PlaceOnWaterBlockItem.use` 走 `BlockItem.useOn`，同一个 `place`。
    // `PlaceOnWaterBlockItem.use` goes through `BlockItem.useOn` and the same `place`.
    let (mut server, client) = settled(GameMode::Survival);
    server.region().chunks.set_block(GROUND, blocks::WATER);
    crate::player_move::place_player(server.region(), client.id, Vec3::new(11.5, -59.0, 8.5));
    hold(&mut server, &client, ItemStack::new(items::LILY_PAD, 3));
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

    assert_eq!(server.region().chunks.block(ABOVE), Some(blocks::LILY_PAD));
    assert_eq!(held(&mut server, &client).count, 2);
}

/// `CakeBlock.eat`：`player.canEat(false)` 不成立（生存吃饱了）就是 `PASS`，蛋糕不动；
/// 饿着咬一口，`getFoodData().eat(2, 0.1F)` 加 2 点饱食度和 0.4 饱和度；创造模式吃饱也能咬。
///
/// `CakeBlock.eat`: `PASS` with the cake untouched while `player.canEat(false)` fails (full in
/// survival); a hungry bite feeds `getFoodData().eat(2, 0.1F)`, 2 food and 0.4 saturation;
/// creative bites even when full.
#[test]
fn cake_is_only_bitten_by_a_player_who_can_eat() {
    use mc_bamboo_blocks::state::{BITES, BlockState};

    fn bites(server: &mut Harness) -> i32 {
        BlockState(server.region().chunks.block(ABOVE).expect("区块已加载")).get(BITES)
    }
    fn food(server: &mut Harness, client: &Client) -> (i32, f32) {
        let food = &server.region().players[&client.id].health.food;
        (food.food_level, food.saturation)
    }

    let (mut server, client) = settled(GameMode::Survival);
    server.region().chunks.set_block(ABOVE, blocks::CAKE);
    hold(&mut server, &client, ItemStack::empty());
    {
        let food = &mut server
            .region()
            .players
            .get_mut(&client.id)
            .expect("玩家在世界里")
            .health
            .food;
        food.food_level = 20;
        food.saturation = 0.0;
    }
    click(&mut server, &client, ABOVE, (0.5, 0.5, 0.5));
    assert_eq!(bites(&mut server), 0);
    assert_eq!(food(&mut server, &client), (20, 0.0));

    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家在世界里")
        .health
        .food
        .food_level = 10;
    click(&mut server, &client, ABOVE, (0.5, 0.5, 0.5));
    assert_eq!(bites(&mut server), 1);
    assert_eq!(food(&mut server, &client), (12, 0.4));

    let player = server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家在世界里");
    player.game_mode = GameMode::Creative;
    player.health.food.food_level = 20;
    click(&mut server, &client, ABOVE, (0.5, 0.5, 0.5));
    assert_eq!(bites(&mut server), 2);
}
