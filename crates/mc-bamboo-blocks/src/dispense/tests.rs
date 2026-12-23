//! 每种发射行为和失败分支，包括世界随机源的种子。
//!
//! Every dispense behaviour and its failure branch, including the world random seed.

use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::{
    blocks, items,
    registries::{data_component_type as kinds, entity_type},
    tags::item_tags,
};
use mc_bamboo_protocol::{
    components::{ComponentValue, defaults},
    item::ItemStack,
};

use super::dispense_from;
use crate::{
    Aabb, BlockTicks, Effect, LegacyRandom,
    entity::EntityKind,
    game_event::GameEvent,
    item_exchange::{set_component, water_potion_stack},
    item_use::{grow_crop, grow_water_plant},
    level::EquipTarget,
    state::{
        BlockState, FACING, LEVEL_HONEY, LIT, RESPAWN_ANCHOR_CHARGES, ROTATION_16, SLAB_TYPE,
        SlabType, WATERLOGGED, item_is_tagged,
    },
    testing::TestLevel,
    world::{UPDATE_ALL, World},
};

const POS: BlockPos = BlockPos::new(0, 64, 0);

fn empty(count: usize) -> Vec<ItemStack> {
    vec![ItemStack::empty(); count]
}

fn slot(world: &mut World, pos: BlockPos, index: usize) -> ItemStack {
    crate::hopper::query(world, pos, &mut |container| container.get(index)).expect("容器")
}

fn level_events(effects: &[Effect]) -> Vec<(i32, BlockPos, i32)> {
    effects
        .iter()
        .filter_map(|effect| match *effect {
            Effect::LevelEvent {
                event, pos, data, ..
            } => Some((event, pos, data)),
            _ => None,
        })
        .collect()
}

fn sound_ids(effects: &[Effect]) -> Vec<i32> {
    effects
        .iter()
        .filter_map(|effect| match *effect {
            Effect::Sound { sound, .. } => Some(sound),
            _ => None,
        })
        .collect()
}

/// 一次发射发出的游戏事件：事件、位置、受影响的状态；来源都是空，顺手查掉。
///
/// The game events of one shot: event, position and affected state; every source is null,
/// which is checked on the way.
fn game_events(level: &mut TestLevel) -> Vec<(GameEvent, Vec3, Option<BlockState>)> {
    level
        .take_game_event_log()
        .into_iter()
        .map(|(event, at, context)| {
            assert_eq!(context.source_entity, None, "{event:?}");
            (event, at, context.affected_state)
        })
        .collect()
}

fn centre(pos: BlockPos) -> Vec3 {
    Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.5,
        f64::from(pos.z) + 0.5,
    )
}

fn place_dispenser(world: &mut World, facing: Direction) {
    world.set_block(
        POS,
        BlockState(blocks::DISPENSER).with(FACING, facing),
        UPDATE_ALL,
    );
    let _ = world.drain_effects();
}

struct Shot {
    effects: Vec<Effect>,
    seed: i64,
    left: ItemStack,
    front: BlockState,
    primed: usize,
    arrows: Vec<(Vec3, Vec3, bool)>,
}

fn fire_one(level: &mut TestLevel, facing: Direction, item: ItemStack) -> Shot {
    let mut slots = empty(9);
    slots[0] = item;
    level.set_container(POS, slots);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(level, &mut ticks);
    place_dispenser(&mut world, facing);
    let state = world.block_state(POS);
    dispense_from(&mut world, POS, state);
    let front = world.block_state(POS.relative(facing));
    let left = slot(&mut world, POS, 0);
    let seed = world.random().seed();
    let effects = world.drain_effects();
    drop(world);
    let primed = level
        .entities()
        .iter()
        .filter(|entity| matches!(entity.kind, EntityKind::Tnt(_)))
        .count();
    let arrows = level
        .entities()
        .iter()
        .filter_map(|entity| match &entity.kind {
            EntityKind::Arrow(arrow) => Some((
                entity.position,
                entity.delta,
                arrow.pickup == crate::entity::arrow::Pickup::Allowed,
            )),
            _ => None,
        })
        .collect();
    Shot {
        left,
        seed,
        effects,
        front,
        primed,
        arrows,
    }
}

fn fire_id(level: &mut TestLevel, facing: Direction, item: i32) -> Shot {
    fire_one(level, facing, ItemStack::new(item, 1))
}

fn seed_after(draws: impl FnOnce(&LegacyRandom)) -> i64 {
    let random = LegacyRandom::new(0);
    draws(&random);
    random.seed()
}

fn slot_roll(random: &LegacyRandom) {
    let _ = random.next_int(1);
}

fn throw_draws(random: &LegacyRandom, facing: Direction) {
    let speed = random.next_double() * 0.1 + 0.2;
    let spread = 0.017_227_5 * 6.0;
    let (step_x, _, step_z) = facing.normal();
    let _ = random.triangle(f64::from(step_x) * speed, spread);
    let _ = random.triangle(0.2, spread);
    let _ = random.triangle(f64::from(step_z) * speed, spread);
}

/// `PrimedTnt` 构造函数里的朝向。
fn tnt_yaw(random: &LegacyRandom) {
    let _ = random.next_double();
}

/// `EntityType.create` 的朝向，加上 `Mob.finalizeSpawn` 的 `triangle` 和左手。
fn mob_spawn_draws(random: &LegacyRandom) {
    let _ = random.next_float();
    let _ = random.triangle(0.0, 0.114_850_000_000_000_01);
    let _ = random.next_float();
}

/// `Block.popResource` 的三次位置偏移。
fn pop_resource_offset(random: &LegacyRandom) {
    let _ = random.next_double();
    let _ = random.next_double();
    let _ = random.next_double();
}

fn assert_pair(events: &[(i32, BlockPos, i32)], sound: i32, facing: Direction) {
    let smoke = facing.id();
    assert!(
        events
            .windows(2)
            .any(|pair| pair[0] == (sound, POS, 0) && pair[1] == (2000, POS, smoke)),
        "缺少 {sound} 和 2000，实际 {events:?}"
    );
}

fn has_primed_sound(effects: &[Effect]) -> bool {
    let id = i32::from(mc_bamboo_data::sounds::sound_event(
        "minecraft:entity.tnt.primed",
    ));
    sound_ids(effects).contains(&id)
}

fn damage_of(stack: &ItemStack) -> i32 {
    match defaults::resolve(stack.item, &stack.patch(), kinds::DAMAGE) {
        Some(ComponentValue::Damage(value)) => *value,
        other => panic!("没有耐久组件 {other:?}"),
    }
}

/// 没写上耐久组件时是 0。耐久附魔把伤害减成 0 时官方不调用 `setDamageValue`。
fn damage_or_zero(stack: &ItemStack) -> i32 {
    match defaults::resolve(stack.item, &stack.patch(), kinds::DAMAGE) {
        Some(ComponentValue::Damage(value)) => *value,
        _ => 0,
    }
}

fn player_at(pos: BlockPos, spectator: bool, head: ItemStack) -> EquipTarget {
    let mut equipment = std::array::from_fn(|_| Some(ItemStack::empty()));
    equipment[4] = Some(head);
    EquipTarget {
        entity_id: 7,
        bounds: Aabb::new(
            f64::from(pos.x),
            f64::from(pos.y),
            f64::from(pos.z),
            f64::from(pos.x) + 1.0,
            f64::from(pos.y) + 1.0,
            f64::from(pos.z) + 1.0,
        ),
        spectator,
        entity_type: entity_type::PLAYER,
        baby: false,
        equipment,
    }
}

/// 前方格子里的一头狼：只有 BODY 槽（6）能装备。
fn wolf_at(pos: BlockPos) -> EquipTarget {
    let mut equipment: [Option<ItemStack>; 8] = std::array::from_fn(|_| None);
    equipment[6] = Some(ItemStack::empty());
    EquipTarget {
        entity_id: 7,
        bounds: Aabb::new(
            f64::from(pos.x),
            f64::from(pos.y),
            f64::from(pos.z),
            f64::from(pos.x) + 1.0,
            f64::from(pos.y) + 1.0,
            f64::from(pos.z) + 1.0,
        ),
        spectator: false,
        entity_type: crate::entity::mob::MobType::Wolf.entity_type(),
        baby: false,
        equipment,
    }
}

#[test]
fn an_empty_dispenser_plays_1001_and_draws_nothing() {
    let mut level = TestLevel::new();
    level.set_container(POS, empty(9));
    level.enable_game_event_log();
    let mut ticks = BlockTicks::new();
    let state = {
        let mut world = World::new(&mut level, &mut ticks);
        place_dispenser(&mut world, Direction::East);
        let state = world.block_state(POS);
        dispense_from(&mut world, POS, state);
        assert_eq!(level_events(&world.drain_effects()), [(1001, POS, 0)]);
        assert_eq!(world.random().seed(), LegacyRandom::new(0).seed());
        state
    };
    // 官方空槽分支在 1001 之后发 `BLOCK_ACTIVATE`，带发射器自己的状态。
    // The official empty branch posts `BLOCK_ACTIVATE` with the dispenser's own state.
    let events: Vec<_> = level
        .take_game_event_log()
        .into_iter()
        .map(|(event, source, context)| (event, source, context.affected_state))
        .collect();
    assert_eq!(
        events,
        [(
            crate::game_event::GameEvent::BlockActivate,
            Vec3::new(0.5, 64.5, 0.5),
            Some(state),
        )]
    );
}

#[test]
fn a_missing_block_entity_does_not_play_1001() {
    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    place_dispenser(&mut world, Direction::North);
    let state = world.block_state(POS);
    dispense_from(&mut world, POS, state);
    assert!(world.drain_effects().is_empty());
    assert_eq!(world.random().seed(), LegacyRandom::new(0).seed());
}

#[test]
fn a_plain_item_is_thrown_with_spawn_item_random() {
    let shot = fire_id(&mut TestLevel::new(), Direction::East, items::STONE);
    assert!(shot.left.is_empty());
    assert_pair(&level_events(&shot.effects), 1000, Direction::East);
    assert_eq!(
        shot.seed,
        seed_after(|random| {
            slot_roll(random);
            throw_draws(random, Direction::East);
        })
    );
}

/// 默认抛出真的生成物品实体：位置在方块中心沿朝向外 0.7 格，再按方向下移。
#[test]
fn a_default_throw_spawns_a_ground_item() {
    let mut level = TestLevel::new();
    let mut slots = empty(9);
    slots[0] = ItemStack::new(items::STONE, 2);
    level.set_container(POS, slots);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    place_dispenser(&mut world, Direction::East);
    let state = world.block_state(POS);
    dispense_from(&mut world, POS, state);
    let thrown: Vec<_> = world
        .entity_ids()
        .into_iter()
        .filter_map(|id| world.entity(id))
        .filter_map(|entity| {
            entity
                .ground()
                .map(|item| (entity.position, entity.delta, item.stack.clone()))
        })
        .collect();
    assert_eq!(thrown.len(), 1);
    let (position, delta, stack) = &thrown[0];
    assert_eq!(*stack, ItemStack::new(items::STONE, 1));
    assert!((position.x - 1.2).abs() < 1.0e-9);
    assert!((position.y - 64.5 + 0.15625).abs() < 1.0e-9);
    assert!((position.z - 0.5).abs() < 1.0e-9);
    assert!(delta.x > 0.0 && (delta.y - 0.2).abs() < 0.2 && delta.z.abs() < 0.2);
    assert_eq!(slot(&mut world, POS, 0), ItemStack::new(items::STONE, 1));
}

/// 塞不回发射器的余料也抛出真的物品实体，随机数只取一次。
#[test]
fn an_unplaceable_remainder_spawns_a_ground_item() {
    let mut level = TestLevel::new();
    level.set_container(POS, vec![ItemStack::new(items::WATER_BUCKET, 2); 9]);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    place_dispenser(&mut world, Direction::Up);
    let state = world.block_state(POS);
    dispense_from(&mut world, POS, state);
    let items: Vec<_> = world
        .entity_ids()
        .into_iter()
        .filter_map(|id| world.entity(id))
        .filter_map(|entity| {
            entity
                .ground()
                .map(|item| (entity.position, item.stack.clone()))
        })
        .collect();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].1, ItemStack::new(items::BUCKET, 1));
    assert!((items[0].0.y - 65.2 + 0.125).abs() < 1.0e-9);
}

#[test]
fn the_scheduled_tick_uses_the_same_dispense() {
    let mut level = TestLevel::new();
    let mut slots = empty(9);
    slots[0] = ItemStack::new(items::STONE, 1);
    level.set_container(POS, slots);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    place_dispenser(&mut world, Direction::South);
    let state = world.block_state(POS);
    state.tick(&mut world, POS);
    assert!(slot(&mut world, POS, 0).is_empty());
    assert_pair(
        &level_events(&world.drain_effects()),
        1000,
        Direction::South,
    );
}

#[test]
fn water_lava_and_powder_snow_pour_into_air() {
    let water = fire_id(&mut TestLevel::new(), Direction::Up, items::WATER_BUCKET);
    assert!(water.front.is(blocks::WATER));
    assert_eq!(water.left, ItemStack::new(items::BUCKET, 1));
    assert_pair(&level_events(&water.effects), 1000, Direction::Up);
    assert_eq!(water.seed, seed_after(slot_roll));

    let mut level = TestLevel::new();
    let lava = fire_id(&mut level, Direction::Up, items::LAVA_BUCKET);
    assert!(lava.front.is(blocks::LAVA));
    assert_eq!(lava.left, ItemStack::new(items::BUCKET, 1));

    // `SolidBucketItem.emptyContents` 放下细雪后发没有来源的 `FLUID_PLACE`。
    // `SolidBucketItem.emptyContents` posts `FLUID_PLACE` with no source after the placement.
    let mut level = TestLevel::new();
    level.enable_game_event_log();
    let snow = fire_id(&mut level, Direction::Up, items::POWDER_SNOW_BUCKET);
    assert!(snow.front.is(blocks::POWDER_SNOW));
    assert_eq!(snow.left, ItemStack::new(items::BUCKET, 1));
    assert_eq!(snow.seed, seed_after(slot_roll));
    assert_eq!(
        game_events(&mut level),
        [(
            GameEvent::FluidPlace,
            centre(POS.relative(Direction::Up)),
            None
        )]
    );
}

#[test]
fn a_blocked_filled_bucket_nests_a_default_throw() {
    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::STONE));
    let shot = fire_id(&mut level, Direction::East, items::WATER_BUCKET);
    assert!(shot.left.is_empty());
    assert!(shot.front.is(blocks::STONE));
    let events = level_events(&shot.effects);
    assert_eq!(events.iter().filter(|event| event.0 == 1000).count(), 2);
    assert_eq!(events.iter().filter(|event| event.0 == 2000).count(), 2);
    assert_eq!(
        shot.seed,
        seed_after(|random| {
            slot_roll(random);
            throw_draws(random, Direction::East);
        })
    );
}

#[test]
fn a_fish_bucket_pours_water_and_spawns_its_fish() {
    let mut level = TestLevel::new();
    let shot = fire_id(&mut level, Direction::Up, items::SALMON_BUCKET);
    assert!(shot.front.is(blocks::WATER));
    assert_eq!(shot.left, ItemStack::new(items::BUCKET, 1));
    assert_eq!(
        shot.seed,
        seed_after(|random| {
            slot_roll(random);
            mob_spawn_draws(random);
        })
    );
    // 水面上多一条鲑鱼；桶里的生物真的生成了，不再只取随机数。
    // A salmon now exists in the water: the mob is really spawned, not just modelled
    // through its random draws.
    assert_eq!(
        level
            .entities()
            .iter()
            .filter(|entity| matches!(
                &entity.kind,
                EntityKind::Mob(mob) if mob.mob_type == crate::entity::mob::MobType::Salmon
            ))
            .count(),
        1
    );

    // 美西螈现已建模、会放出实体；`BUCKET` 原因下 `finalizeSpawn` 直接返回，
    // 世界随机源只取朝向那一次 `nextFloat`，所以这里的种子和官方一致。
    // The axolotl is modelled now and is spawned; its `finalizeSpawn` returns early
    // for the `BUCKET` reason, so the world random draws only the one yaw `nextFloat`
    // and the seed still matches vanilla.
    let axolotl = fire_id(&mut TestLevel::new(), Direction::Up, items::AXOLOTL_BUCKET);
    assert!(axolotl.front.is(blocks::WATER));
    assert_eq!(
        axolotl.seed,
        seed_after(|random| {
            slot_roll(random);
            let _ = random.next_float();
        })
    );
}

#[test]
fn a_sulfur_cube_bucket_plays_the_empty_sound_and_places_nothing() {
    let shot = fire_id(
        &mut TestLevel::new(),
        Direction::Up,
        items::SULFUR_CUBE_BUCKET,
    );
    assert!(shot.front.is_air());
    assert_eq!(shot.left, ItemStack::new(items::BUCKET, 1));
    assert!(!sound_ids(&shot.effects).is_empty());
    assert_eq!(
        shot.seed,
        seed_after(|random| {
            slot_roll(random);
            mob_spawn_draws(random);
        })
    );
}

#[test]
fn an_empty_bucket_picks_up_water_powder_snow_and_a_waterlogged_slab() {
    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::WATER));
    let water = fire_id(&mut level, Direction::East, items::BUCKET);
    assert!(water.front.is_air());
    assert_eq!(water.left, ItemStack::new(items::WATER_BUCKET, 1));
    assert_pair(&level_events(&water.effects), 1000, Direction::East);

    // 舀到东西后发没有来源的 `FLUID_PICKUP`。
    // A pickup posts `FLUID_PICKUP` with no source.
    let mut level = TestLevel::new();
    level.enable_game_event_log();
    level.set(
        POS.relative(Direction::East),
        BlockState(blocks::POWDER_SNOW),
    );
    let snow = fire_id(&mut level, Direction::East, items::BUCKET);
    assert!(snow.front.is_air());
    assert_eq!(snow.left, ItemStack::new(items::POWDER_SNOW_BUCKET, 1));
    assert!(snow.effects.iter().any(|effect| matches!(
        effect,
        Effect::Destroyed { pos, .. } if *pos == POS.relative(Direction::East)
    )));
    assert_eq!(
        game_events(&mut level),
        [(
            GameEvent::FluidPickup,
            centre(POS.relative(Direction::East)),
            None
        )]
    );

    let mut level = TestLevel::new();
    let slab = BlockState(blocks::OAK_SLAB)
        .with(SLAB_TYPE, SlabType::Bottom)
        .with(WATERLOGGED, true);
    level.set(POS.relative(Direction::East), slab);
    let wet = fire_id(&mut level, Direction::East, items::BUCKET);
    assert!(!wet.front.get(WATERLOGGED));
    assert_eq!(wet.left, ItemStack::new(items::WATER_BUCKET, 1));

    let mut level = TestLevel::new();
    level.enable_game_event_log();
    level.set(POS.relative(Direction::East), BlockState(blocks::STONE));
    let miss = fire_id(&mut level, Direction::East, items::BUCKET);
    assert!(miss.left.is_empty());
    assert_eq!(game_events(&mut level), []);
    assert_eq!(
        level_events(&miss.effects)
            .iter()
            .filter(|event| event.0 == 1000)
            .count(),
        1
    );
    assert_eq!(
        miss.seed,
        seed_after(|random| {
            slot_roll(random);
            throw_draws(random, Direction::East);
        })
    );
}

#[test]
fn a_second_bucket_is_inserted_and_a_full_dispenser_throws_the_leftover() {
    let mut level = TestLevel::new();
    let mut slots = empty(9);
    slots[0] = ItemStack::new(items::WATER_BUCKET, 2);
    level.set_container(POS, slots);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    place_dispenser(&mut world, Direction::Up);
    let state = world.block_state(POS);
    dispense_from(&mut world, POS, state);
    assert_eq!(
        slot(&mut world, POS, 0),
        ItemStack::new(items::WATER_BUCKET, 1)
    );
    assert_eq!(slot(&mut world, POS, 1), ItemStack::new(items::BUCKET, 1));
    assert_eq!(
        level_events(&world.drain_effects())
            .iter()
            .filter(|event| event.0 == 1000)
            .count(),
        1
    );

    let mut level = TestLevel::new();
    let slots = vec![ItemStack::new(items::WATER_BUCKET, 2); 9];
    level.set_container(POS, slots);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    place_dispenser(&mut world, Direction::Up);
    let state = world.block_state(POS);
    dispense_from(&mut world, POS, state);
    let kept = (0..9)
        .filter(|&index| {
            let stack = slot(&mut world, POS, index);
            stack.item == items::WATER_BUCKET && stack.count == 1
        })
        .count();
    assert_eq!(kept, 1);
    assert_eq!(
        level_events(&world.drain_effects())
            .iter()
            .filter(|event| event.0 == 1000)
            .count(),
        2
    );
    assert_eq!(
        world.random().seed(),
        seed_after(|random| {
            for odds in 1..=9 {
                let _ = random.next_int(odds);
            }
            throw_draws(random, Direction::East);
        })
    );
}

#[test]
fn bone_meal_on_wheat_matches_grow_crop_and_stone_fails() {
    let target = POS.relative(Direction::East);
    let mut level = TestLevel::new();
    level.set(target.below(), BlockState(blocks::FARMLAND));
    level.set(target, BlockState(blocks::WHEAT));
    let shot = fire_id(&mut level, Direction::East, items::BONE_MEAL);
    let mut twin = TestLevel::new();
    twin.set(
        POS,
        BlockState(blocks::DISPENSER).with(FACING, Direction::East),
    );
    twin.set(target.below(), BlockState(blocks::FARMLAND));
    twin.set(target, BlockState(blocks::WHEAT));
    let mut ticks = BlockTicks::new();
    let mut twin_world = World::new(&mut twin, &mut ticks);
    twin_world.random().next_int(1);
    let grew = if grow_crop(&mut twin_world, target) {
        true
    } else {
        grow_water_plant(&mut twin_world, target, None)
    };
    assert!(grew);
    assert!(shot.left.is_empty());
    assert!(level_events(&shot.effects).contains(&(1505, target, 15)));
    assert_pair(&level_events(&shot.effects), 1000, Direction::East);
    assert_eq!(shot.seed, twin_world.random().seed());

    let mut level = TestLevel::new();
    level.set(target, BlockState(blocks::STONE));
    let miss = fire_id(&mut level, Direction::East, items::BONE_MEAL);
    assert_eq!(miss.left, ItemStack::new(items::BONE_MEAL, 1));
    assert_pair(&level_events(&miss.effects), 1001, Direction::East);
    assert_eq!(miss.seed, seed_after(slot_roll));
}

#[test]
fn bone_meal_grows_seagrass_in_water() {
    let target = POS.relative(Direction::East);
    let mut level = TestLevel::new();
    level.set(target, BlockState(blocks::WATER));
    let shot = fire_id(&mut level, Direction::East, items::BONE_MEAL);
    let mut twin = TestLevel::new();
    twin.set(
        POS,
        BlockState(blocks::DISPENSER).with(FACING, Direction::East),
    );
    twin.set(target, BlockState(blocks::WATER));
    let mut ticks = BlockTicks::new();
    let mut twin_world = World::new(&mut twin, &mut ticks);
    twin_world.random().next_int(1);
    assert!(!grow_crop(&mut twin_world, target));
    assert!(grow_water_plant(&mut twin_world, target, None));
    assert!(shot.left.is_empty());
    assert!(level_events(&shot.effects).contains(&(1505, target, 15)));
    assert_eq!(shot.seed, twin_world.random().seed());
    assert_eq!(shot.front, twin_world.block_state(target));
}

#[test]
fn flint_lights_fire_and_a_campfire_and_still_spends_durability_on_stone() {
    let target = POS.relative(Direction::East);
    let mut level = TestLevel::new();
    level.enable_game_event_log();
    level.set(target.below(), BlockState(blocks::STONE));
    let fire = fire_id(&mut level, Direction::East, items::FLINT_AND_STEEL);
    assert!(fire.front.is(blocks::FIRE));
    assert_eq!(damage_of(&fire.left), 1);
    assert_pair(&level_events(&fire.effects), 1000, Direction::East);
    // 生火发 `BLOCK_PLACE`，点营火发 `BLOCK_CHANGE`，都没有来源。
    // Placing fire posts `BLOCK_PLACE` and lighting a campfire `BLOCK_CHANGE`, both sourceless.
    assert_eq!(
        game_events(&mut level),
        [(GameEvent::BlockPlace, centre(target), None)]
    );
    let mut twin = TestLevel::new();
    twin.set(
        POS,
        BlockState(blocks::DISPENSER).with(FACING, Direction::East),
    );
    twin.set(target.below(), BlockState(blocks::STONE));
    let mut ticks = BlockTicks::new();
    let mut twin_world = World::new(&mut twin, &mut ticks);
    twin_world.random().next_int(1);
    if crate::behaviour::misc::fire::can_be_placed_at(&twin_world, target, Direction::East) {
        let fire_state = crate::behaviour::misc::fire::state_at(&twin_world, target);
        twin_world.set_block_and_update(target, fire_state);
    }
    assert_eq!(fire.seed, twin_world.random().seed());

    let mut level = TestLevel::new();
    level.enable_game_event_log();
    level.set(target, BlockState(blocks::CAMPFIRE).with(LIT, false));
    let campfire = fire_id(&mut level, Direction::East, items::FLINT_AND_STEEL);
    assert!(campfire.front.get(LIT));
    assert_eq!(damage_of(&campfire.left), 1);
    assert_eq!(
        game_events(&mut level),
        [(GameEvent::BlockChange, centre(target), None)]
    );

    let mut level = TestLevel::new();
    level.set(target, BlockState(blocks::TNT));
    let tnt = fire_id(&mut level, Direction::East, items::FLINT_AND_STEEL);
    assert!(tnt.front.is_air());
    assert_eq!(tnt.primed, 1);
    assert_eq!(damage_of(&tnt.left), 1);
    assert!(has_primed_sound(&tnt.effects));
    assert_pair(&level_events(&tnt.effects), 1000, Direction::East);
    assert_eq!(
        tnt.seed,
        seed_after(|random| {
            slot_roll(random);
            tnt_yaw(random);
        })
    );

    let mut level = TestLevel::new();
    level.set(target, BlockState(blocks::STONE));
    let stone = fire_id(&mut level, Direction::East, items::FLINT_AND_STEEL);
    assert!(stone.front.is(blocks::STONE));
    assert_eq!(damage_of(&stone.left), 1);
    assert_pair(&level_events(&stone.effects), 1000, Direction::East);
}

#[test]
fn unbreaking_flint_draws_one_float_after_the_slot_roll() {
    let unbreaking = crate::enchantment::core()
        .id("minecraft:unbreaking")
        .expect("unbreaking is a vanilla enchantment");
    assert!(!item_is_tagged(
        items::FLINT_AND_STEEL,
        item_tags::ENCHANTABLE_ARMOR
    ));
    let mut stack = ItemStack::new(items::FLINT_AND_STEEL, 1);
    set_component(
        &mut stack,
        kinds::ENCHANTMENTS,
        ComponentValue::Enchantments(vec![(unbreaking, 1)]),
    );
    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::STONE));
    let shot = fire_one(&mut level, Direction::East, stack);
    let random = LegacyRandom::new(0);
    slot_roll(&random);
    let saved = random.next_float() < 0.5;
    assert_eq!(shot.seed, random.seed());
    assert_eq!(damage_or_zero(&shot.left), i32::from(!saved));
    assert_eq!(shot.left.count, 1);
    assert_pair(&level_events(&shot.effects), 1000, Direction::East);
}

#[test]
fn tnt_stays_when_the_rule_is_off() {
    let mut level = TestLevel::new();
    level.rules.tnt_explodes = false;
    let item = fire_id(&mut level, Direction::East, items::TNT);
    assert_eq!(item.left, ItemStack::new(items::TNT, 1));
    assert_eq!(item.primed, 0);
    assert!(!has_primed_sound(&item.effects));
    assert_pair(&level_events(&item.effects), 1001, Direction::East);
    assert_eq!(item.seed, seed_after(slot_roll));

    let mut level = TestLevel::new();
    level.rules.tnt_explodes = false;
    level.set(POS.relative(Direction::East), BlockState(blocks::TNT));
    let flint = fire_id(&mut level, Direction::East, items::FLINT_AND_STEEL);
    assert!(flint.front.is(blocks::TNT));
    assert_eq!(flint.primed, 0);
    assert_eq!(flint.left.count, 1);
    assert_eq!(damage_or_zero(&flint.left), 0);
    assert!(!has_primed_sound(&flint.effects));
    assert_pair(&level_events(&flint.effects), 1001, Direction::East);
    assert_eq!(flint.seed, seed_after(slot_roll));
}

#[test]
fn a_shulker_box_places_into_air_and_stays_in_stone() {
    let placed = fire_id(&mut TestLevel::new(), Direction::East, items::SHULKER_BOX);
    assert!(placed.front.is(blocks::SHULKER_BOX));
    assert!(placed.left.is_empty());
    assert_pair(&level_events(&placed.effects), 1000, Direction::East);

    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::STONE));
    let blocked = fire_id(&mut level, Direction::East, items::SHULKER_BOX);
    assert_eq!(blocked.left, ItemStack::new(items::SHULKER_BOX, 1));
    assert!(blocked.front.is(blocks::STONE));
    assert_pair(&level_events(&blocked.effects), 1001, Direction::East);
    assert_eq!(blocked.seed, seed_after(slot_roll));
}

#[test]
fn a_pumpkin_needs_a_golem_base_and_a_wither_skull_needs_the_base() {
    let bare = fire_id(
        &mut TestLevel::new(),
        Direction::East,
        items::CARVED_PUMPKIN,
    );
    assert_eq!(bare.left, ItemStack::new(items::CARVED_PUMPKIN, 1));
    assert!(bare.front.is_air());
    assert_pair(&level_events(&bare.effects), 1001, Direction::East);
    assert_eq!(bare.seed, seed_after(slot_roll));

    // 南瓜和凋灵头放下后都发没有来源的 `BLOCK_PLACE`；南瓜的在 `onPlace` 清图案之后。
    // Both the pumpkin and the wither skull post a sourceless `BLOCK_PLACE` once placed; the
    // pumpkin's comes after `onPlace` cleared the pattern.
    let target = POS.relative(Direction::East);
    let mut level = TestLevel::new();
    level.enable_game_event_log();
    level.set(target.below(), BlockState(blocks::SNOW_BLOCK));
    level.set(target.below().below(), BlockState(blocks::SNOW_BLOCK));
    let snow = fire_id(&mut level, Direction::East, items::CARVED_PUMPKIN);
    assert!(snow.left.is_empty());
    assert!(snow.front.is_air());
    assert_pair(&level_events(&snow.effects), 1000, Direction::East);
    assert_eq!(
        game_events(&mut level),
        [(GameEvent::BlockPlace, centre(target), None)]
    );

    let skull = fire_id(
        &mut TestLevel::new(),
        Direction::East,
        items::WITHER_SKELETON_SKULL,
    );
    assert_eq!(skull.left, ItemStack::new(items::WITHER_SKELETON_SKULL, 1));
    assert_pair(&level_events(&skull.effects), 1001, Direction::East);

    // 图案原点在头颅这一格，向 +x 展开。`BlockPattern.find` 只往正方向搜。
    // The pattern origin is the skull cell and extends toward +x.
    // `BlockPattern.find` only searches the positive cube.
    let mut level = TestLevel::new();
    level.enable_game_event_log();
    for x in 1..4 {
        level.set(BlockPos::new(x, 63, 0), BlockState(blocks::SOUL_SAND));
    }
    level.set(BlockPos::new(2, 62, 0), BlockState(blocks::SOUL_SAND));
    let built = fire_id(&mut level, Direction::East, items::WITHER_SKELETON_SKULL);
    assert!(built.left.is_empty());
    assert_eq!(built.front.get(ROTATION_16), 12);
    assert_pair(&level_events(&built.effects), 1000, Direction::East);
    assert_eq!(
        game_events(&mut level),
        [(GameEvent::BlockPlace, centre(target), None)]
    );
}

/// 发射器放南瓜走 `onPlace` 的 `trySpawnGolem`，放凋灵头走 `WitherSkullBlock.checkSpawn`：
/// 图案对上时生成雪傀儡、带无敌期的凋灵，和玩家放置走同一条路。
///
/// A dispensed pumpkin runs `trySpawnGolem` from `onPlace` and a dispensed wither skull runs
/// `WitherSkullBlock.checkSpawn`: a completed pattern spawns the snow golem and the wither in
/// its invulnerable phase, the same path a player's placement takes.
#[test]
fn a_dispensed_pumpkin_and_wither_skull_spawn_their_mobs() {
    use crate::{entity::mob::MobType, level::Effect};
    fn mobs(level: &TestLevel, kind: MobType) -> Vec<(Vec3, i32, f32)> {
        level
            .entities()
            .iter()
            .filter_map(|entity| match &entity.kind {
                EntityKind::Mob(mob) if mob.mob_type == kind => {
                    Some((entity.position, mob.wither.invulnerable_ticks, mob.health))
                }
                _ => None,
            })
            .collect()
    }

    let target = POS.relative(Direction::East);
    let mut level = TestLevel::new();
    level.set(target.below(), BlockState(blocks::SNOW_BLOCK));
    level.set(target.below().below(), BlockState(blocks::SNOW_BLOCK));
    fire_id(&mut level, Direction::East, items::CARVED_PUMPKIN);
    let golems = mobs(&level, MobType::SnowGolem);
    assert_eq!(golems.len(), 1);
    assert_eq!(golems[0].0, Vec3::new(1.5, 62.05, 0.5));

    // 头颅放在图案最左上角，另外两个头和四块灵魂沙先摆好。
    // The dispensed skull is the pattern's top-left cell; the other two skulls and the four
    // soul sand blocks are already there.
    let mut level = TestLevel::new();
    for x in 1..4 {
        level.set(BlockPos::new(x, 63, 0), BlockState(blocks::SOUL_SAND));
    }
    level.set(BlockPos::new(2, 62, 0), BlockState(blocks::SOUL_SAND));
    for x in 2..4 {
        level.set(
            BlockPos::new(x, 64, 0),
            BlockState(blocks::WITHER_SKELETON_SKULL),
        );
    }
    let built = fire_id(&mut level, Direction::East, items::WITHER_SKELETON_SKULL);
    assert!(built.left.is_empty());
    assert!(built.front.is_air());
    let withers = mobs(&level, MobType::Wither);
    assert_eq!(withers, [(Vec3::new(2.5, 62.55, 0.5), 220, 100.0)]);
    for x in 1..4 {
        assert!(level.get(BlockPos::new(x, 64, 0)).is_air());
        assert!(level.get(BlockPos::new(x, 63, 0)).is_air());
    }
    assert!(level.get(BlockPos::new(2, 62, 0)).is_air());
    assert_eq!(
        built
            .effects
            .iter()
            .filter(|effect| matches!(effect, Effect::Destroyed { .. }))
            .count(),
        9
    );
    assert!(built.effects.iter().any(|effect| matches!(
        effect,
        Effect::SummonedEntity { entity: "minecraft:wither", position, radius }
            if *position == Vec3::new(2.5, 62.55, 0.5) && *radius == 50.0
    )));
}

#[test]
fn a_glass_bottle_fills_from_water_and_a_hive_and_throws_at_stone() {
    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::WATER));
    let water = fire_id(&mut level, Direction::East, items::GLASS_BOTTLE);
    assert!(water.front.is(blocks::WATER));
    assert_eq!(water.left, water_potion_stack());
    assert_pair(&level_events(&water.effects), 1000, Direction::East);
    assert_eq!(water.seed, seed_after(slot_roll));

    let mut level = TestLevel::new();
    level.set(
        POS.relative(Direction::East),
        BlockState(blocks::BEEHIVE).with(LEVEL_HONEY, 5),
    );
    let honey = fire_id(&mut level, Direction::East, items::GLASS_BOTTLE);
    assert_eq!(honey.front.get(LEVEL_HONEY), 0);
    assert_eq!(honey.left, ItemStack::new(items::HONEY_BOTTLE, 1));
    assert_pair(&level_events(&honey.effects), 1000, Direction::East);

    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::STONE));
    let miss = fire_id(&mut level, Direction::East, items::GLASS_BOTTLE);
    assert!(miss.left.is_empty());
    assert_pair(&level_events(&miss.effects), 1001, Direction::East);
    assert_eq!(
        miss.seed,
        seed_after(|random| {
            slot_roll(random);
            throw_draws(random, Direction::East);
        })
    );
}

#[test]
fn a_water_potion_makes_mud_and_anything_else_nests_a_throw() {
    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::DIRT));
    let mud = fire_one(&mut level, Direction::East, water_potion_stack());
    assert!(mud.front.is(blocks::MUD));
    assert_eq!(mud.left, ItemStack::new(items::GLASS_BOTTLE, 1));
    assert!(!sound_ids(&mud.effects).is_empty());
    assert_pair(&level_events(&mud.effects), 1000, Direction::East);
    assert_eq!(
        mud.seed,
        seed_after(|random| {
            slot_roll(random);
            for _ in 0..10 {
                let _ = random.next_double();
            }
        })
    );

    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::STONE));
    let stone = fire_one(&mut level, Direction::East, water_potion_stack());
    assert!(stone.front.is(blocks::STONE));
    assert!(stone.left.is_empty());
    assert_eq!(
        level_events(&stone.effects)
            .iter()
            .filter(|event| event.0 == 1000)
            .count(),
        2
    );

    let mut mundane = ItemStack::new(items::POTION, 1);
    set_component(
        &mut mundane,
        kinds::POTION_CONTENTS,
        ComponentValue::PotionContents {
            potion: Some(1),
            custom_color: None,
            custom_effects: Vec::new(),
            custom_name: None,
        },
    );
    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::DIRT));
    let other = fire_one(&mut level, Direction::East, mundane);
    assert!(other.front.is(blocks::DIRT));
    assert_eq!(
        level_events(&other.effects)
            .iter()
            .filter(|event| event.0 == 1000)
            .count(),
        2
    );
}

/// 浇泥时在发射器顶上一层发 5 个溅射粒子；带自定义效果的水瓶不算水（`PotionContents.is`），
/// 照常抛出去。
///
/// Making mud sends five splash particles one layer above the dispenser; a water potion with
/// custom effects is not water (`PotionContents.is`) and is thrown as usual.
#[test]
fn mud_splashes_above_the_dispenser_and_custom_effects_are_not_water() {
    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::DIRT));
    let mud = fire_one(&mut level, Direction::East, water_potion_stack());
    let splashes: Vec<_> = mud
        .effects
        .iter()
        .filter_map(|effect| match *effect {
            Effect::Particles {
                particle,
                position,
                count,
                speed,
                ..
            } => Some((particle, position, count, speed)),
            _ => None,
        })
        .collect();
    assert_eq!(splashes.len(), 5);
    for (particle, position, count, speed) in splashes {
        assert_eq!(particle, mc_bamboo_data::registries::particle_type::SPLASH);
        assert_eq!(position.y, f64::from(POS.y + 1));
        assert!((f64::from(POS.x)..f64::from(POS.x + 1)).contains(&position.x));
        assert!((f64::from(POS.z)..f64::from(POS.z + 1)).contains(&position.z));
        assert_eq!((count, speed), (1, 1.0));
    }

    let mut effect_water = water_potion_stack();
    let Some(ComponentValue::PotionContents {
        potion,
        custom_color,
        custom_name,
        ..
    }) = defaults::resolve(
        effect_water.item,
        &effect_water.patch(),
        kinds::POTION_CONTENTS,
    )
    .cloned()
    else {
        panic!("water potion contents");
    };
    set_component(
        &mut effect_water,
        kinds::POTION_CONTENTS,
        ComponentValue::PotionContents {
            potion,
            custom_color,
            custom_effects: vec![mc_bamboo_protocol::components::value::MobEffectInstance {
                effect: mc_bamboo_data::registries::mob_effect::SPEED,
                details: mc_bamboo_protocol::components::value::EffectDetails {
                    amplifier: 0,
                    duration: 20,
                    ambient: false,
                    show_particles: true,
                    show_icon: true,
                    hidden_effect: None,
                },
            }],
            custom_name,
        },
    );
    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::DIRT));
    let thrown = fire_one(&mut level, Direction::East, effect_water);
    assert!(thrown.front.is(blocks::DIRT));
    assert!(thrown.left.is_empty());
}

#[test]
fn honeycomb_waxes_copper_and_throws_at_stone_with_success_still_true() {
    let mut level = TestLevel::new();
    level.set(
        POS.relative(Direction::East),
        BlockState(blocks::COPPER_BLOCK),
    );
    let waxed = fire_id(&mut level, Direction::East, items::HONEYCOMB);
    assert!(!waxed.front.is(blocks::COPPER_BLOCK));
    assert!(waxed.left.is_empty());
    assert!(
        level_events(&waxed.effects)
            .iter()
            .any(|event| event.0 == 3003)
    );
    assert_pair(&level_events(&waxed.effects), 1000, Direction::East);

    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::STONE));
    let miss = fire_id(&mut level, Direction::East, items::HONEYCOMB);
    assert!(miss.left.is_empty());
    assert!(miss.front.is(blocks::STONE));
    assert_pair(&level_events(&miss.effects), 1000, Direction::East);
    assert_eq!(
        miss.seed,
        seed_after(|random| {
            slot_roll(random);
            throw_draws(random, Direction::East);
        })
    );
}

#[test]
fn glowstone_charges_an_anchor_until_it_is_full() {
    let mut level = TestLevel::new();
    level.set(
        POS.relative(Direction::East),
        BlockState(blocks::RESPAWN_ANCHOR),
    );
    let charged = fire_id(&mut level, Direction::East, items::GLOWSTONE);
    assert_eq!(charged.front.get(RESPAWN_ANCHOR_CHARGES), 1);
    assert!(charged.left.is_empty());
    assert!(!sound_ids(&charged.effects).is_empty());
    assert_pair(&level_events(&charged.effects), 1000, Direction::East);

    let mut level = TestLevel::new();
    level.set(
        POS.relative(Direction::East),
        BlockState(blocks::RESPAWN_ANCHOR).with(RESPAWN_ANCHOR_CHARGES, 4),
    );
    let full = fire_id(&mut level, Direction::East, items::GLOWSTONE);
    assert_eq!(full.front.get(RESPAWN_ANCHOR_CHARGES), 4);
    assert_eq!(full.left, ItemStack::new(items::GLOWSTONE, 1));
    assert_pair(&level_events(&full.effects), 1001, Direction::East);

    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::STONE));
    let miss = fire_id(&mut level, Direction::East, items::GLOWSTONE);
    assert!(miss.left.is_empty());
    assert_pair(&level_events(&miss.effects), 1000, Direction::East);
}

#[test]
fn shears_harvest_a_full_hive_and_draw_the_drop_offset() {
    let mut level = TestLevel::new();
    level.set(
        POS.relative(Direction::East),
        BlockState(blocks::BEEHIVE).with(LEVEL_HONEY, 5),
    );
    let hive = fire_id(&mut level, Direction::East, items::SHEARS);
    assert_eq!(hive.front.get(LEVEL_HONEY), 0);
    assert_eq!(damage_of(&hive.left), 1);
    assert!(!sound_ids(&hive.effects).is_empty());
    assert_pair(&level_events(&hive.effects), 1000, Direction::East);
    assert_eq!(
        hive.seed,
        seed_after(|random| {
            slot_roll(random);
            pop_resource_offset(random);
        })
    );

    // 蜜脾是一组真的物品实体，位置在蜂巢中心附近，三个位置偏移只取一次。
    let mut level = TestLevel::new();
    level.set(
        POS.relative(Direction::East),
        BlockState(blocks::BEEHIVE).with(LEVEL_HONEY, 5),
    );
    let hive_pos = POS.relative(Direction::East);
    level.set_container(POS, {
        let mut slots = empty(9);
        slots[0] = ItemStack::new(items::SHEARS, 1);
        slots
    });
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    place_dispenser(&mut world, Direction::East);
    let state = world.block_state(POS);
    dispense_from(&mut world, POS, state);
    let honeycomb: Vec<_> = world
        .entity_ids()
        .into_iter()
        .filter_map(|id| world.entity(id))
        .filter_map(|entity| {
            entity
                .ground()
                .map(|item| (entity.position, item.stack.clone()))
        })
        .collect();
    assert_eq!(honeycomb.len(), 1);
    assert_eq!(honeycomb[0].1, ItemStack::new(items::HONEYCOMB, 3));
    assert!((honeycomb[0].0.x - f64::from(hive_pos.x) - 0.5).abs() <= 0.25);
    assert!((honeycomb[0].0.z - f64::from(hive_pos.z) - 0.5).abs() <= 0.25);

    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::STONE));
    let miss = fire_id(&mut level, Direction::East, items::SHEARS);
    assert_eq!(damage_of(&miss.left), 0);
    assert_pair(&level_events(&miss.effects), 1001, Direction::East);
    assert_eq!(miss.seed, seed_after(slot_roll));
}

#[test]
fn a_brush_fails_when_nothing_is_in_front() {
    let shot = fire_id(&mut TestLevel::new(), Direction::East, items::BRUSH);
    assert_eq!(shot.left, ItemStack::new(items::BRUSH, 1));
    assert_pair(&level_events(&shot.effects), 1001, Direction::East);
    assert_eq!(shot.seed, seed_after(slot_roll));
}

#[test]
fn arrows_spawn_a_projectile_and_armour_stands_spawn_an_entity() {
    // `ProjectileDispenseBehavior`：箭真的生成实体，位置比抛出多 0.1 的 y，
    // 事件换成 1002，不取世界随机源。
    //
    // `ProjectileDispenseBehavior`: a real arrow entity 0.1 above the thrown
    // position, event 1002, and no world random draws.
    let arrow = fire_id(&mut TestLevel::new(), Direction::East, items::ARROW);
    assert!(arrow.left.is_empty());
    assert_eq!(arrow.arrows.len(), 1);
    let (position, delta, pickup) = arrow.arrows[0];
    assert_eq!(position, Vec3::new(1.2, 64.6, 0.5));
    assert!(pickup);
    // 方向是 (1, 0, 0)，散布按箭自己的随机源取。
    //
    // The direction is (1, 0, 0); the spread comes from the arrow's own random.
    assert!(delta.x > 1.0);
    assert!(delta.y.abs() < 0.3);
    assert_pair(&level_events(&arrow.effects), 1002, Direction::East);
    assert_eq!(arrow.seed, seed_after(slot_roll));

    // `DispenseItemBehavior$1`：生成盔甲架、扣一个、`EntityType.create` 取一次 `nextFloat`。
    //
    // `DispenseItemBehavior$1`: spawn the stand, shrink one, and draw one `nextFloat`
    // in `EntityType.create`.
    let stand = fire_id(&mut TestLevel::new(), Direction::East, items::ARMOR_STAND);
    assert!(stand.left.is_empty());
    assert_pair(&level_events(&stand.effects), 1000, Direction::East);
    assert_eq!(
        stand.seed,
        seed_after(|random| {
            slot_roll(random);
            let _ = random.next_float();
        })
    );

    let tnt = fire_id(&mut TestLevel::new(), Direction::East, items::TNT);
    assert!(tnt.left.is_empty());
    assert!(tnt.front.is_air());
    assert_eq!(tnt.primed, 1);
    assert!(has_primed_sound(&tnt.effects));
    assert_pair(&level_events(&tnt.effects), 1000, Direction::East);
    assert_eq!(
        tnt.seed,
        seed_after(|random| {
            slot_roll(random);
            tnt_yaw(random);
        })
    );
}

#[test]
fn a_boat_and_a_minecart_are_consumed_only_when_they_can_be_placed() {
    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::WATER));
    let boat = fire_id(&mut level, Direction::East, items::OAK_BOAT);
    assert!(boat.left.is_empty());
    assert!(boat.front.is(blocks::WATER));
    assert_eq!(
        level_events(&boat.effects)
            .iter()
            .filter(|event| event.0 == 1000)
            .count(),
        1
    );
    assert_eq!(boat.seed, seed_after(slot_roll));
    let boats: Vec<_> = level
        .entities()
        .iter()
        .filter(|entity| matches!(entity.kind, EntityKind::Boat(_)))
        .collect();
    assert_eq!(boats.len(), 1, "the dispenser spawns one boat");
    let EntityKind::Boat(plain) = &boats[0].kind else {
        unreachable!()
    };
    assert_eq!(plain.entity_type, entity_type::OAK_BOAT);
    assert_eq!(boats[0].position, Vec3::new(1.75, 65.5, 0.5));
    assert_eq!(boats[0].y_rot, 270.0, "Direction.East.toYRot()");

    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::STONE));
    let grounded = fire_id(&mut level, Direction::East, items::OAK_BOAT);
    assert!(grounded.left.is_empty());
    assert_eq!(
        level_events(&grounded.effects)
            .iter()
            .filter(|event| event.0 == 1000)
            .count(),
        2
    );
    assert!(
        level
            .entities()
            .iter()
            .all(|entity| !matches!(entity.kind, EntityKind::Boat(_))),
        "an unplaceable boat spawns nothing",
    );

    let mut level = TestLevel::new();
    level.set(
        POS.relative(Direction::East).below(),
        BlockState(blocks::STONE),
    );
    level.set(POS.relative(Direction::East), BlockState(blocks::RAIL));
    let cart = fire_id(&mut level, Direction::East, items::MINECART);
    assert!(cart.left.is_empty());
    assert!(cart.front.is(blocks::RAIL));
    assert_eq!(cart.seed, seed_after(slot_roll));
    let carts: Vec<_> = level
        .entities()
        .iter()
        .filter(|entity| matches!(entity.kind, EntityKind::Minecart(_)))
        .collect();
    assert_eq!(carts.len(), 1, "the dispenser spawns one minecart");
    assert_eq!(
        carts[0].position,
        Vec3::new(1.625, 64.1, 0.5),
        "1.125 cells east, 0.1 above the rail",
    );

    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::East), BlockState(blocks::STONE));
    let off = fire_id(&mut level, Direction::East, items::MINECART);
    assert!(off.left.is_empty());
    assert_eq!(
        level_events(&off.effects)
            .iter()
            .filter(|event| event.0 == 1000)
            .count(),
        2
    );
    assert!(
        level
            .entities()
            .iter()
            .all(|entity| !matches!(entity.kind, EntityKind::Minecart(_))),
        "an unplaceable minecart spawns nothing",
    );
}

/// 发射器把狼铠穿到前方格子里的狼身上（Body 槽 6）。
#[test]
fn wolf_armor_equips_the_wolf_in_the_front_cell() {
    let target = POS.relative(Direction::East);
    let mut level = TestLevel::new();
    level.living.push(wolf_at(target));
    let worn = fire_id(&mut level, Direction::East, items::WOLF_ARMOR);
    assert!(worn.left.is_empty());
    assert_eq!(
        level.living[0].equipment[6]
            .as_ref()
            .map(|stack| stack.item),
        Some(items::WOLF_ARMOR)
    );
    assert!(worn.effects.iter().any(|effect| matches!(
        effect,
        Effect::DispenserEquipped {
            entity_id: 7,
            menu_slot: 6
        }
    )));

    // 已经穿着狼铠时发射器穿不上，物品被抛出。
    let mut level = TestLevel::new();
    let mut occupied = wolf_at(target);
    occupied.equipment[6] = Some(ItemStack::new(items::WOLF_ARMOR, 1));
    level.living.push(occupied);
    let fired = fire_id(&mut level, Direction::East, items::WOLF_ARMOR);
    assert!(
        !fired
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::DispenserEquipped { .. }))
    );
}

/// 前方的盔甲架：六个人形 / 手槽可用，BODY / SADDLE 是 `None`。
fn armour_stand_at(pos: BlockPos) -> EquipTarget {
    let mut equipment: [Option<ItemStack>; 8] = std::array::from_fn(|_| Some(ItemStack::empty()));
    equipment[6] = None;
    equipment[7] = None;
    EquipTarget {
        entity_id: 7,
        bounds: Aabb::new(
            f64::from(pos.x),
            f64::from(pos.y),
            f64::from(pos.z),
            f64::from(pos.x) + 1.0,
            f64::from(pos.y) + 1.0,
            f64::from(pos.z) + 1.0,
        ),
        spectator: false,
        entity_type: crate::entity::mob::MobType::ArmorStand.entity_type(),
        baby: false,
        equipment,
    }
}

#[test]
fn a_dispenser_equips_an_armour_stand_head_slot() {
    let target = POS.relative(Direction::East);
    let mut level = TestLevel::new();
    level.living.push(armour_stand_at(target));
    let fired = fire_id(&mut level, Direction::East, items::DIAMOND_HELMET);
    assert!(fired.left.is_empty());
    assert_eq!(
        level.living[0].equipment[4]
            .as_ref()
            .map(|stack| stack.item),
        Some(items::DIAMOND_HELMET)
    );
}

#[test]
fn armour_equips_the_first_living_target_in_the_front_cell() {
    let target = POS.relative(Direction::East);
    let mut level = TestLevel::new();
    level
        .living
        .push(player_at(target, false, ItemStack::empty()));
    let worn = fire_id(&mut level, Direction::East, items::LEATHER_HELMET);
    assert!(worn.left.is_empty());
    assert_eq!(
        level.living[0].equipment[4]
            .as_ref()
            .map(|stack| stack.item),
        Some(items::LEATHER_HELMET)
    );
    assert!(worn.effects.iter().any(|effect| matches!(
        effect,
        Effect::DispenserEquipped {
            entity_id: 7,
            menu_slot: 4
        }
    )));
    assert_pair(&level_events(&worn.effects), 1000, Direction::East);
    assert_eq!(worn.seed, seed_after(slot_roll));

    let mut level = TestLevel::new();
    level
        .living
        .push(player_at(target, true, ItemStack::empty()));
    let spectator = fire_id(&mut level, Direction::East, items::LEATHER_HELMET);
    assert!(spectator.left.is_empty());
    assert!(
        spectator
            .effects
            .iter()
            .all(|effect| !matches!(effect, Effect::DispenserEquipped { .. }))
    );
    assert_eq!(
        spectator.seed,
        seed_after(|random| {
            slot_roll(random);
            throw_draws(random, Direction::East);
        })
    );

    let mut level = TestLevel::new();
    level
        .living
        .push(player_at(target, false, ItemStack::new(items::STONE, 1)));
    let occupied = fire_id(&mut level, Direction::East, items::LEATHER_HELMET);
    assert!(occupied.left.is_empty());
    assert_eq!(
        level.living[0].equipment[4]
            .as_ref()
            .map(|stack| stack.item),
        Some(items::STONE)
    );

    let mut level = TestLevel::new();
    level
        .living
        .push(player_at(POS.offset(4, 0, 0), false, ItemStack::empty()));
    let away = fire_id(&mut level, Direction::East, items::LEATHER_HELMET);
    assert!(away.left.is_empty());
    assert!(
        away.effects
            .iter()
            .all(|effect| !matches!(effect, Effect::DispenserEquipped { .. }))
    );
}

/// `EquipmentDispenseItemBehavior.canEquipWithDispenser`：成年快乐恶魂能穿挽具，
/// 幼年不能（`HappyGhast.canUseSlot(BODY)`）。
///
/// `EquipmentDispenseItemBehavior.canEquipWithDispenser`: an adult happy ghast
/// takes a harness from a dispenser, a baby does not.
#[test]
fn a_dispenser_equips_only_an_adult_happy_ghast() {
    use mc_bamboo_protocol::components::{ComponentValue, defaults};

    let stack = ItemStack::new(items::WHITE_HARNESS, 1);
    let equippable = match defaults::resolve(stack.item, &stack.patch(), kinds::EQUIPPABLE)
        .expect("harnesses are equippable")
    {
        ComponentValue::Equippable(value) => value.clone(),
        _ => panic!("expected an equippable component"),
    };
    assert!(equippable.dispensable);
    let target = |baby| {
        let mut equipment: [Option<ItemStack>; 8] = std::array::from_fn(|_| None);
        equipment[6] = Some(ItemStack::empty());
        EquipTarget {
            entity_id: 7,
            bounds: Aabb::new(1.0, 64.0, 0.0, 2.0, 65.0, 1.0),
            spectator: false,
            entity_type: crate::entity::mob::MobType::HappyGhast.entity_type(),
            baby,
            equipment,
        }
    };
    assert!(super::equipment::can_equip(&target(false), &equippable));
    assert!(!super::equipment::can_equip(&target(true), &equippable));
}

/// `DispenseItemBehavior$1`：正前方生成盔甲架、扣一个、取一次 `level.random` 的初始朝向、
/// 朝向按 `Direction.toYRot()`，外层放 1000 和 2000。
#[test]
fn a_dispenser_places_an_armour_stand_in_front() {
    use crate::entity::mob::MobType;

    let mut level = TestLevel::new();
    let mut slots = empty(9);
    slots[0] = ItemStack::new(items::ARMOR_STAND, 2);
    level.set_container(POS, slots);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    place_dispenser(&mut world, Direction::East);
    let state = world.block_state(POS);
    dispense_from(&mut world, POS, state);
    assert_pair(&level_events(&world.drain_effects()), 1000, Direction::East);
    assert_eq!(slot(&mut world, POS, 0).count, 1, "one item is consumed");
    assert_eq!(
        world.random().seed(),
        seed_after(|random| {
            slot_roll(random);
            let _ = random.next_float();
        }),
        "EntityType.create draws one nextFloat for the initial yaw"
    );
    drop(world);
    let stands: Vec<_> = level
        .entities()
        .iter()
        .filter(|entity| {
            entity
                .kind
                .mob()
                .is_some_and(|mob| mob.mob_type == MobType::ArmorStand)
        })
        .collect();
    assert_eq!(stands.len(), 1, "one armour stand is spawned");
    assert_eq!(stands[0].position, Vec3::new(1.5, 64.0, 0.5));
    assert_eq!(stands[0].y_rot, 270.0, "Direction.East.toYRot()");
}

/// `applyComponentsFromItemStack` 的 `CUSTOM_NAME` 和 `updateCustomEntityTag` 的
/// `ENTITY_DATA` 都作用到生成的盔甲架上；没有 `Rotation` 时朝向仍是发射器朝向。
#[test]
fn a_dispenser_applies_entity_data_and_custom_name_to_the_stand() {
    use mc_bamboo_nbt::Tag;
    use mc_bamboo_protocol::{
        components::{ComponentPatch, ComponentValue, PatchEntry, TypedEntityData},
        text::Component,
    };

    let mut stack = ItemStack::new(items::ARMOR_STAND, 1);
    let mut patch = ComponentPatch::new();
    patch.put(
        kinds::ENTITY_DATA,
        PatchEntry::Set(ComponentValue::EntityData(TypedEntityData {
            kind: entity_type::ARMOR_STAND,
            tag: vec![
                ("Small".to_owned(), Tag::Byte(1)),
                ("Marker".to_owned(), Tag::Byte(1)),
            ],
        })),
    );
    patch.put(
        kinds::CUSTOM_NAME,
        PatchEntry::Set(ComponentValue::CustomName(Component::text("Hall Monitor"))),
    );
    let (added, removed) = patch.to_opaque();
    stack.added = added;
    stack.removed = removed;

    let mut level = TestLevel::new();
    let mut slots = empty(9);
    slots[0] = stack;
    level.set_container(POS, slots);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    place_dispenser(&mut world, Direction::North);
    let state = world.block_state(POS);
    dispense_from(&mut world, POS, state);
    drop(world);
    let stands: Vec<_> = level
        .entities()
        .iter()
        .filter(|entity| {
            entity
                .kind
                .mob()
                .is_some_and(|mob| mob.mob_type == crate::entity::mob::MobType::ArmorStand)
        })
        .collect();
    assert_eq!(stands.len(), 1, "one armour stand is spawned");
    let mob = stands[0].kind.mob().expect("armour stand is a mob");
    assert!(mob.armor_stand.is_marker(), "ENTITY_DATA Marker is applied");
    assert_eq!(
        mob.custom_name,
        Some(Tag::String("Hall Monitor".to_owned())),
        "CUSTOM_NAME component is applied"
    );
    assert_eq!(stands[0].y_rot, 180.0, "Direction.North.toYRot()");
}

/// `BoatDispenseItemBehavior`：运输船和竹筏也生成实体，前方空气加下方水时 y 不加 1；
/// 物品上的 CUSTOM_NAME 和 ENTITY_DATA 都作用到船上，朝向仍是发射器朝向。
#[test]
fn a_dispenser_spawns_named_chest_boats_and_rafts_with_entity_data() {
    use mc_bamboo_nbt::Tag;
    use mc_bamboo_protocol::{
        components::{ComponentPatch, ComponentValue, PatchEntry, TypedEntityData},
        text::Component,
    };

    let mut stack = ItemStack::new(items::OAK_CHEST_BOAT, 2);
    let mut patch = ComponentPatch::new();
    patch.put(
        kinds::CUSTOM_NAME,
        PatchEntry::Set(ComponentValue::CustomName(Component::text("Cargo Ferry"))),
    );
    patch.put(
        kinds::ENTITY_DATA,
        PatchEntry::Set(ComponentValue::EntityData(TypedEntityData {
            kind: entity_type::OAK_CHEST_BOAT,
            tag: vec![("CustomNameVisible".to_owned(), Tag::Byte(1))],
        })),
    );
    let (added, removed) = patch.to_opaque();
    stack.added = added;
    stack.removed = removed;

    // 前方是空气、下面一格是水：`yOffset` 为 0，船落在发射器中心高度。
    let mut level = TestLevel::new();
    level.set(
        POS.relative(Direction::East).below(),
        BlockState(blocks::WATER),
    );
    let shot = fire_one(&mut level, Direction::East, stack.clone());
    assert_eq!(shot.left.count, 1);
    assert_pair(&level_events(&shot.effects), 1000, Direction::East);
    assert_eq!(shot.seed, seed_after(slot_roll), "船不取世界随机源");
    let boats: Vec<_> = level
        .entities()
        .iter()
        .filter(|entity| matches!(entity.kind, EntityKind::Boat(_)))
        .collect();
    assert_eq!(boats.len(), 1);
    let EntityKind::Boat(chest) = &boats[0].kind else {
        unreachable!()
    };
    assert_eq!(chest.entity_type, entity_type::OAK_CHEST_BOAT);
    assert!(chest.is_chest());
    assert_eq!(boats[0].position, Vec3::new(1.75, 64.5, 0.5));
    assert_eq!(boats[0].y_rot, 270.0);
    assert_eq!(
        chest.custom_name,
        Some(Tag::String("Cargo Ferry".to_owned()))
    );
    assert!(chest.custom_name_visible, "ENTITY_DATA 的键被载入");

    // 没有显式 ENTITY_DATA 的竹筏仍走注册表里的竹筏类型；`Rotation` 覆盖后朝向不变。
    let mut level = TestLevel::new();
    level.set(POS.relative(Direction::South), BlockState(blocks::WATER));
    let raft = fire_id(&mut level, Direction::South, items::BAMBOO_RAFT);
    assert!(raft.left.is_empty());
    let rafts: Vec<_> = level
        .entities()
        .iter()
        .filter(|entity| matches!(entity.kind, EntityKind::Boat(_)))
        .collect();
    assert_eq!(rafts.len(), 1);
    let EntityKind::Boat(boat) = &rafts[0].kind else {
        unreachable!()
    };
    assert_eq!(boat.entity_type, entity_type::BAMBOO_RAFT);
    assert_eq!(rafts[0].position, Vec3::new(0.5, 65.5, 1.75));
    assert_eq!(rafts[0].y_rot, 0.0, "Direction.South.toYRot()");
}

/// `SpawnEggItemBehavior`：按物品缺省的 ENTITY_DATA 生成对应生物，应用显式组件，
/// 扣一个并在发射器自己的格子投递 ENTITY_PLACE；类型不匹配时物品留着。
#[test]
fn a_dispenser_spawns_a_mob_from_the_spawn_egg_and_posts_entity_place() {
    use mc_bamboo_nbt::Tag;
    use mc_bamboo_protocol::{
        components::{ComponentPatch, ComponentValue, PatchEntry, TypedEntityData},
        text::Component,
    };

    let sensor = BlockPos::new(0, 64, 2);
    let mut level = TestLevel::new();
    level.set(sensor, BlockState(blocks::SCULK_SENSOR).default_state());
    let mut stack = ItemStack::new(items::COW_SPAWN_EGG, 1);
    let mut patch = ComponentPatch::new();
    patch.put(
        kinds::CUSTOM_NAME,
        PatchEntry::Set(ComponentValue::CustomName(Component::text("Bessie"))),
    );
    patch.put(
        kinds::ENTITY_DATA,
        PatchEntry::Set(ComponentValue::EntityData(TypedEntityData {
            kind: entity_type::COW,
            tag: vec![("Health".to_owned(), Tag::Float(5.0))],
        })),
    );
    let (added, removed) = patch.to_opaque();
    stack.added = added;
    stack.removed = removed;
    let mut slots = empty(9);
    slots[0] = stack;
    level.set_container(POS, slots);
    let mut ticks = BlockTicks::new();
    {
        let mut world = World::new(&mut level, &mut ticks);
        place_dispenser(&mut world, Direction::East);
        world.set_block_entity(crate::behaviour::misc::sculk_entity::create_block_entity(
            sensor, false,
        ));
        world.tick_block_entities();
        let state = world.block_state(POS);
        dispense_from(&mut world, POS, state);
        assert!(slot(&mut world, POS, 0).is_empty(), "扣一个");
        let event = world
            .with_block_entity::<crate::behaviour::misc::sculk_entity::SculkSensorEntity, _>(
                sensor,
                |entity, _| entity.candidate(),
            )
            .expect("感测体");
        assert_eq!(
            event.map(|(kind, position, _)| (kind, position)),
            Some((
                crate::game_event::GameEvent::EntityPlace,
                Vec3::new(0.5, 64.5, 0.5)
            )),
            "ENTITY_PLACE 在发射器自己的格子发出",
        );
    }
    let cows: Vec<_> = level
        .entities()
        .iter()
        .filter(|entity| {
            entity
                .kind
                .mob()
                .is_some_and(|mob| mob.mob_type == crate::entity::mob::MobType::Cow)
        })
        .collect();
    assert_eq!(cows.len(), 1, "生成一头牛");
    assert_eq!(cows[0].position, Vec3::new(1.5, 64.0, 0.5));
    let mob = cows[0].kind.mob().expect("牛");
    assert_eq!(mob.health, 5.0, "ENTITY_DATA 的 Health 被载入");
    assert_eq!(
        mob.custom_name,
        Some(Tag::String("Bessie".to_owned())),
        "CUSTOM_NAME 被应用",
    );

    // `getType` 是 null：物品留在发射器里，不生成生物。
    let mut level = TestLevel::new();
    let mut stack = ItemStack::new(items::ZOMBIE_SPAWN_EGG, 1);
    stack.removed.push(kinds::ENTITY_DATA);
    let none = fire_one(&mut level, Direction::East, stack);
    assert!(none.left.is_empty(), "没有 ENTITY_DATA 时默认抛出，扣一个");
    assert_pair(&level_events(&none.effects), 1000, Direction::East);
    assert_eq!(
        none.seed,
        seed_after(|random| {
            slot_roll(random);
            throw_draws(random, Direction::East);
        })
    );
    assert!(
        level
            .entities()
            .iter()
            .all(|entity| entity.kind.mob().is_none())
    );

    let stack_for = |kind| {
        let mut patch = ComponentPatch::new();
        patch.put(
            kinds::ENTITY_DATA,
            PatchEntry::Set(ComponentValue::EntityData(TypedEntityData {
                kind,
                tag: Vec::new(),
            })),
        );
        let (added, removed) = patch.to_opaque();
        let mut stack = ItemStack::new(items::ZOMBIE_SPAWN_EGG, 1);
        stack.added = added;
        stack.removed = removed;
        stack
    };
    let mut level = TestLevel::new();
    let giant = fire_one(&mut level, Direction::East, stack_for(entity_type::GIANT));
    assert!(giant.left.is_empty());
    let spawned = level.entities();
    assert_eq!(spawned.len(), 1);
    assert_eq!(
        spawned.iter().next().unwrap().kind.mob().unwrap().mob_type,
        crate::entity::mob::MobType::Giant
    );

    let mut level = TestLevel::new();
    let unknown = fire_one(&mut level, Direction::East, stack_for(entity_type::PLAYER));
    assert_eq!(unknown.left.count, 1);
    assert!(
        level
            .entities()
            .iter()
            .all(|entity| entity.kind.mob().is_none())
    );
}

/// `CHEST` 的发射行为（`DispenseItemBehavior$2`）：前方一格里按顺序找活着、没箱子、驯服了的
/// `AbstractChestedHorse`；野驴和马跳过，驯服的驴装上箱子（不出声、少一个、放 1000）。
/// 再发一次时谁都装不了，箱子照默认抛出，`success` 没被改过，仍放 1000。
///
/// The `CHEST` behaviour (`DispenseItemBehavior$2`): the first living, chestless, tamed
/// `AbstractChestedHorse` in the front cell. The wild donkey and the horse are skipped,
/// the tamed donkey takes the chest (no sound, one fewer, 1000). The next shot finds no one,
/// so the chest is thrown by default and `success`, never cleared, still plays 1000.
#[test]
fn a_chest_fits_the_first_tamed_donkey_and_is_thrown_otherwise() {
    use crate::entity::{Entity, mob::MobType};

    let mut level = TestLevel::new();
    let mut slots = empty(9);
    slots[0] = ItemStack::new(items::CHEST, 2);
    level.set_container(POS, slots);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    place_dispenser(&mut world, Direction::East);
    let at = Vec3::new(1.5, 64.0, 0.5);
    let tamed = |kind: MobType, tame: bool| {
        let mut entity = Entity::by_mob_type(kind, at);
        entity.with_mob(|_, mob| {
            mob.equine.as_mut().expect("马科").tame = tame;
        });
        entity
    };
    let wild = world.spawn_entity(tamed(MobType::Donkey, false));
    let horse = world.spawn_entity(tamed(MobType::Horse, true));
    let donkey = world.spawn_entity(tamed(MobType::Donkey, true));
    let _ = world.drain_effects();
    let chested = |world: &World, id: i32| {
        world
            .entity(id)
            .and_then(|entity| Some(entity.kind.mob()?.equine.as_ref()?.chested))
    };
    let thrown = |world: &World| {
        world
            .entity_ids()
            .into_iter()
            .filter_map(|id| world.entity(id))
            .filter(|entity| entity.ground().is_some())
            .count()
    };

    let state = world.block_state(POS);
    dispense_from(&mut world, POS, state);
    let effects = world.drain_effects();
    assert_eq!(chested(&world, wild), Some(false));
    assert_eq!(chested(&world, horse), Some(false));
    assert_eq!(chested(&world, donkey), Some(true));
    let inventory = world
        .entity(donkey)
        .and_then(|entity| Some(entity.kind.mob()?.equine.as_ref()?.chest_items.len()));
    assert_eq!(inventory, Some(15), "驴的箱子是 3 × 5 格");
    assert_eq!(thrown(&world), 0);
    assert!(sound_ids(&effects).is_empty(), "发射器装箱子不出声");
    assert_pair(&level_events(&effects), 1000, Direction::East);
    assert_eq!(slot(&mut world, POS, 0), ItemStack::new(items::CHEST, 1));

    dispense_from(&mut world, POS, state);
    let effects = world.drain_effects();
    assert_eq!(chested(&world, wild), Some(false));
    assert_eq!(thrown(&world), 1);
    assert_pair(&level_events(&effects), 1000, Direction::East);
    assert!(slot(&mut world, POS, 0).is_empty());
}
