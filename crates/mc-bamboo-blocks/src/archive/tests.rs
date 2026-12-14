//! 存档编解码的单元测试：每种方块实体写 → 按 id 读 → 再写，计划刻和实体往返回。

use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::{
    blocks,
    items::{STONE, WIND_CHARGE},
};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::item::ItemStack;

use super::{
    block_entity::{BlockEntityKind, create_block_entity, write_block_entity_additional},
    entity::{read_entity, read_entity_tree, uuid_tag, write_entity, write_entity_tree},
    tag::{self, field, put},
    ticks::{decode_chunk_ticks, encode_chunk_ticks},
};
use crate::{
    BlockEntity, BlockState, ChunkTicks, TickPriority,
    behaviour::machines::{
        BrewingStandEntity, CampfireEntity, FurnaceEntity, PistonMoving, ShulkerBoxEntity,
    },
    entity::{Entity, EntityKind, FallingBlock, GroundItem, PrimedTnt},
    hopper::HopperEntity,
    state::AXIS,
};

const POS: BlockPos = BlockPos::new(3, 64, 5);

fn entries(tag: &Tag, key: &str) -> Vec<(String, Tag)> {
    match field(tag, key) {
        Some(Tag::Compound(values)) => values.clone(),
        _ => Vec::new(),
    }
}

fn round_trip(entity: Box<dyn BlockEntity>, id: &str) -> Vec<(String, Tag)> {
    let first = write_block_entity_additional(entity.as_ref()).expect("写出成功");
    let tag = Tag::Compound(first);
    let rebuilt = create_block_entity(id, POS, BlockState(blocks::AIR), &tag)
        .expect("读回成功")
        .unwrap_or_else(|| panic!("{id} 没有构造分支"));
    assert_eq!(rebuilt.pos(), POS);
    write_block_entity_additional(rebuilt.as_ref()).expect("再写成功")
}

/// 每种会实例化的方块实体都有构造分支，写 → 读 → 写不变。
#[test]
fn every_block_entity_kind_round_trips() {
    for kind in BlockEntityKind::ALL {
        let entity: Box<dyn BlockEntity> = match kind {
            BlockEntityKind::Furnace => {
                let mut furnace = FurnaceEntity::new(POS, mc_bamboo_data::CookingKind::Smelting);
                furnace.write_item(0, ItemStack::new(STONE, 3));
                furnace.set_data(2, 77);
                Box::new(furnace)
            }
            BlockEntityKind::BlastFurnace => {
                let mut furnace = FurnaceEntity::new(POS, mc_bamboo_data::CookingKind::Blasting);
                furnace.set_data(0, 120);
                Box::new(furnace)
            }
            BlockEntityKind::Smoker => {
                let mut furnace = FurnaceEntity::new(POS, mc_bamboo_data::CookingKind::Smoking);
                furnace.set_data(3, 200);
                Box::new(furnace)
            }
            BlockEntityKind::BrewingStand => {
                let mut stand = BrewingStandEntity::new(POS);
                stand.set_item(3, ItemStack::new(STONE, 1));
                stand.set_data(0, 123);
                stand.set_data(2, 400);
                Box::new(stand)
            }
            BlockEntityKind::Hopper => {
                let mut hopper = HopperEntity::new(POS);
                hopper.set_cooldown(-1);
                Box::new(hopper)
            }
            BlockEntityKind::ShulkerBox => Box::new(ShulkerBoxEntity::new(POS)),
            BlockEntityKind::Campfire => {
                let mut fire = CampfireEntity::new(POS);
                fire.set_item(0, ItemStack::new(STONE, 1));
                fire.set_data(4, 100);
                Box::new(fire)
            }
            BlockEntityKind::Piston => {
                let mut piston = PistonMoving::new(
                    POS,
                    BlockState(blocks::STONE),
                    Direction::North,
                    true,
                    false,
                );
                piston.set_archive_progress(0.5);
                Box::new(piston)
            }
            BlockEntityKind::Beehive => {
                Box::new(crate::behaviour::machines::beehive_entity::BeehiveEntity::new(POS))
            }
            BlockEntityKind::CreakingHeart => Box::new(
                crate::behaviour::misc::creaking_heart_entity::CreakingHeartEntity::new(POS),
            ),
            BlockEntityKind::Spawner => {
                Box::new(crate::behaviour::machines::spawner::SpawnerBlockEntity::new(POS))
            }
            BlockEntityKind::Beacon => {
                let mut beacon = crate::behaviour::misc::beacon::BeaconBlockEntity::new(POS);
                beacon.set_data(
                    crate::behaviour::misc::beacon::DATA_PRIMARY,
                    crate::behaviour::misc::beacon::encode_effect(Some(
                        mc_bamboo_data::registries::mob_effect::SPEED,
                    )),
                    None,
                );
                Box::new(beacon)
            }
            BlockEntityKind::EndGateway => {
                let mut gateway =
                    crate::behaviour::misc::end_gateway::EndGatewayBlockEntity::new(POS);
                gateway.set_exit(BlockPos::new(-1000, 75, 50), true);
                Box::new(gateway)
            }
            BlockEntityKind::Conduit => {
                let mut conduit =
                    crate::behaviour::misc::conduit_entity::ConduitBlockEntity::new(POS);
                conduit.set_target(Some([7; 16]));
                Box::new(conduit)
            }
        };
        let first = write_block_entity_additional(entity.as_ref()).expect("写出成功");
        let second = round_trip(entity, kind.name());
        assert_eq!(first, second, "{:?}", kind);
    }
}

#[test]
fn hopper_cooldown_defaults_to_minus_one_and_absolute_time_is_not_saved() {
    let tag = Tag::Compound(Vec::new());
    let entity = create_block_entity("minecraft:hopper", POS, BlockState::AIR, &tag)
        .unwrap()
        .unwrap();
    let hopper = entity.as_any().downcast_ref::<HopperEntity>().unwrap();
    assert_eq!(hopper.cooldown_time(), -1);
    assert_eq!(hopper.ticked_game_time(), 0);
    assert_eq!(
        field(
            &Tag::Compound(round_trip(
                Box::new(HopperEntity::new(POS)),
                "minecraft:hopper"
            )),
            "TransferCooldown"
        ),
        Some(&Tag::Int(-1))
    );
}

#[test]
fn piston_writes_previous_progress_and_drops_absolute_time() {
    let mut piston = PistonMoving::new(
        POS,
        BlockState(blocks::STONE),
        Direction::South,
        false,
        true,
    );
    piston.set_archive_progress(0.5);
    let written = Tag::Compound(write_block_entity_additional(&piston).unwrap());
    assert_eq!(field(&written, "progress"), Some(&Tag::Float(0.5)));
    assert_eq!(field(&written, "facing"), Some(&Tag::Byte(3)));
    let tag = Tag::Compound(vec![
        (
            "blockState".to_owned(),
            Tag::String("minecraft:stone".to_owned()),
        ),
        ("facing".to_owned(), Tag::Byte(2)),
        ("progress".to_owned(), Tag::Float(0.5)),
        ("extending".to_owned(), Tag::Byte(1)),
        ("source".to_owned(), Tag::Byte(1)),
    ]);
    let rebuilt = create_block_entity("minecraft:piston", POS, BlockState::AIR, &tag)
        .unwrap()
        .unwrap();
    let piston = rebuilt.as_any().downcast_ref::<PistonMoving>().unwrap();
    assert_eq!(piston.observed_facts().4, 0.5f32.to_bits());
    assert_eq!(piston.observed_facts().5, 0.5f32.to_bits());
}

#[test]
fn block_state_codec_handles_properties() {
    let state = BlockState(blocks::OAK_LOG).with(AXIS, mc_bamboo_core::Axis::X);
    let tag = tag::encode_block_state(state);
    assert_eq!(tag::decode_block_state(&tag).unwrap(), state);
    assert_eq!(
        tag::decode_block_state(&Tag::String("minecraft:stone".to_owned())).unwrap(),
        BlockState(blocks::STONE)
    );
}

/// `FallingBlockEntity.readAdditionalSaveData`：没写 `HurtEntities` 时铁砧默认砸实体，
/// 别的方块不砸。
///
/// `FallingBlockEntity.readAdditionalSaveData`: without `HurtEntities` an anvil hurts by
/// default and other blocks do not.
#[test]
fn a_loaded_anvil_hurts_entities_by_default() {
    for (block, hurts) in [("minecraft:anvil", true), ("minecraft:sand", false)] {
        let tag = Tag::Compound(vec![
            (
                "id".to_owned(),
                Tag::String("minecraft:falling_block".to_owned()),
            ),
            ("BlockState".to_owned(), Tag::String(block.to_owned())),
            (
                "Pos".to_owned(),
                Tag::List(vec![Tag::Double(0.5), Tag::Double(70.0), Tag::Double(0.5)]),
            ),
        ]);
        let row = crate::archive::read_entity(&tag, 1 << 24)
            .unwrap()
            .expect("a falling block");
        let EntityKind::FallingBlock(falling) = row.into_entity().kind else {
            panic!("{block}: not a falling block");
        };
        assert_eq!(falling.hurt_entities, hurts, "{block}");
    }
}

/// 26.3 的 `BlockState.CODEC` 写 `{id, properties}`；旧的 `{Name, Properties}` 也读得回来。
///
/// The 26.3 `BlockState.CODEC` writes `{id, properties}`; the old `{Name, Properties}` still reads.
#[test]
fn block_state_codec_uses_the_26_3_keys() {
    let state = BlockState(blocks::OAK_LOG).with(AXIS, mc_bamboo_core::Axis::X);
    let tag = tag::encode_block_state(state);
    assert_eq!(
        tag,
        Tag::Compound(vec![
            ("id".to_owned(), Tag::String("minecraft:oak_log".to_owned())),
            (
                "properties".to_owned(),
                Tag::Compound(vec![("axis".to_owned(), Tag::String("x".to_owned()))]),
            ),
        ])
    );
    let legacy = Tag::Compound(vec![
        (
            "Name".to_owned(),
            Tag::String("minecraft:oak_log".to_owned()),
        ),
        (
            "Properties".to_owned(),
            Tag::Compound(vec![("axis".to_owned(), Tag::String("x".to_owned()))]),
        ),
    ]);
    assert_eq!(tag::decode_block_state(&legacy).unwrap(), state);
    // 缺的属性和不认识的值都取默认状态里的值（这里 `waterlogged` 默认是 false）。
    // Missing properties and unknown values take the default state's value.
    let partial = Tag::Compound(vec![
        ("id".to_owned(), Tag::String("minecraft:chest".to_owned())),
        (
            "properties".to_owned(),
            Tag::Compound(vec![
                ("facing".to_owned(), Tag::String("east".to_owned())),
                ("type".to_owned(), Tag::String("sideways".to_owned())),
            ]),
        ),
    ]);
    let chest = tag::decode_block_state(&partial).unwrap();
    assert_eq!(
        chest,
        BlockState(blocks::CHEST).with(
            crate::state::HORIZONTAL_FACING,
            mc_bamboo_core::Direction::East
        )
    );
}

#[test]
fn saved_ticks_round_trip_and_clamp_large_delays() {
    let mut ticks = ChunkTicks::empty();
    ticks.push_block(super::ticks::SavedEntry::Block {
        pos: POS,
        block: 1,
        priority: TickPriority::High,
        delay: 7,
    });
    ticks.push_block(super::ticks::SavedEntry::Block {
        pos: POS.above(),
        block: 2,
        priority: TickPriority::ExtremelyLow,
        delay: i64::MAX,
    });
    ticks.push_fluid(super::ticks::SavedEntry::Fluid {
        pos: POS,
        fluid: 2,
        priority: TickPriority::Normal,
        delay: -3,
    });
    let lists = encode_chunk_ticks(&ticks).unwrap();
    assert_eq!(lists.clamped, 1);
    assert_eq!(lists.blocks.len(), 2);
    assert_eq!(field(&lists.blocks[1], "t"), Some(&Tag::Int(i32::MAX)));
    let (decoded, problems) = decode_chunk_ticks(
        &Tag::List(lists.blocks.clone()),
        &Tag::List(lists.fluids.clone()),
    )
    .unwrap();
    assert!(problems.is_empty());
    let blocks: Vec<_> = decoded.block_ticks().collect();
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0].0, POS);
    assert_eq!(blocks[0].2, TickPriority::High);
    assert_eq!(blocks[1].3, i64::from(i32::MAX));
    let fluids: Vec<_> = decoded.fluid_ticks().collect();
    assert_eq!(fluids[0].2, TickPriority::Normal);
    assert_eq!(fluids[0].3, -3);
}

/// 每刻门控的搁置表会把到期但没跑上的刻装进盒子，延迟是负数或 0；
/// 官方 SavedTick.t 本来就允许负值，编码不能把它们丢掉或夹成 0。
#[test]
fn parked_negative_delays_round_trip() {
    let mut ticks = ChunkTicks::empty();
    for delay in [i64::MIN, -100, -1, 0, 1] {
        ticks.push_block(super::ticks::SavedEntry::Block {
            pos: POS,
            block: 1,
            priority: TickPriority::Normal,
            delay,
        });
    }
    let lists = encode_chunk_ticks(&ticks).unwrap();
    assert_eq!(lists.blocks.len(), 5);
    let clamped = lists
        .blocks
        .iter()
        .filter(|tag| matches!(field(tag, "t"), Some(Tag::Int(i32::MIN))))
        .count();
    assert_eq!(clamped, 1);
    let (decoded, problems) =
        decode_chunk_ticks(&Tag::List(lists.blocks), &Tag::List(Vec::new())).unwrap();
    assert!(problems.is_empty());
    let delays: Vec<i64> = decoded.block_ticks().map(|entry| entry.3).collect();
    assert_eq!(delays, [i32::MIN as i64, -100, -1, 0, 1]);
}

#[test]
fn saved_ticks_with_unknown_ids_are_skipped() {
    let mut value = Vec::new();
    put(
        &mut value,
        "i",
        Tag::String("minecraft:not_a_block".to_owned()),
    );
    put(&mut value, "x", Tag::Int(1));
    put(&mut value, "y", Tag::Int(2));
    put(&mut value, "z", Tag::Int(3));
    put(&mut value, "t", Tag::Int(4));
    put(&mut value, "p", Tag::Int(0));
    let (decoded, problems) = decode_chunk_ticks(
        &Tag::List(vec![Tag::Compound(value)]),
        &Tag::List(Vec::new()),
    )
    .unwrap();
    assert_eq!(decoded.block_ticks().count(), 0);
    assert_eq!(problems.len(), 1);
}

fn entity_row(kind: EntityKind, position: Vec3) -> crate::entity::EntityRow {
    let mut entity = Entity::new(kind, position);
    entity.id = 17;
    entity.set_uuid([0x17; 16]);
    entity.delta = Vec3::new(0.1, -0.2, 0.3);
    entity.on_ground = true;
    entity.fall_distance = 4.5;
    entity.remaining_fire_ticks = 12;
    entity.split()
}

#[test]
fn entity_uuid_matches_the_network_layer() {
    let bytes = 0x89abcdef_01234567_fedcba98_76543210_u128.to_be_bytes();
    assert_eq!(
        uuid_tag(&bytes),
        Tag::IntArray(vec![
            0x89abcdef_u32 as i32,
            0x01234567,
            0xfedcba98_u32 as i32,
            0x76543210
        ])
    );
}

#[test]
fn three_entity_kinds_round_trip() {
    let cases = [
        EntityKind::FallingBlock(FallingBlock::new(BlockState(blocks::SAND), POS)),
        EntityKind::Tnt(PrimedTnt::new()),
        EntityKind::Item(GroundItem {
            stack: ItemStack::new(STONE, 7),
            age: 123,
            pickup_delay: 10,
            health: 5,
            bob_offs: 0.0,
            roll_velocity: false,
            target: Some([7u8; 16]),
            thrower: Some([9u8; 16]),
            item_destroy_pending: false,
            invulnerable: false,
            invulnerable_time: 0,
            silent: false,
        }),
        EntityKind::OminousItemSpawner(Box::new(
            crate::entity::ominous_item_spawner::OminousItemSpawner {
                item: ItemStack::new(WIND_CHARGE, 2),
                invulnerable: false,
                spawn_item_after_ticks: 87,
            },
        )),
        EntityKind::EyeOfEnder(Box::new(crate::entity::eye_of_ender::EyeOfEnder {
            item: crate::entity::eye_of_ender::default_item(),
            target: None,
            life: 12,
            invulnerable: false,
            survive_after_death: true,
        })),
    ];
    for kind in cases {
        let row = entity_row(kind, Vec3::new(1.5, 64.25, -2.0));
        let tag = write_entity(&row).unwrap();
        let rebuilt = read_entity(&tag, 99).unwrap().unwrap();
        assert_eq!(rebuilt.public.position, row.public.position);
        assert_eq!(rebuilt.public.delta, row.public.delta);
        assert!(rebuilt.public.on_ground);
        assert_eq!(rebuilt.state.fall_distance, 4.5);
        assert_eq!(rebuilt.state.remaining_fire_ticks, 12);
        let again = write_entity(&rebuilt).unwrap();
        assert_eq!(tag, again);
    }
}

#[test]
fn explicit_uuid_survives_reload_and_a_new_network_id() {
    for kind in [
        "minecart",
        "item",
        "experience_orb",
        "tnt",
        "falling_block",
        "cow",
        "oak_boat",
    ] {
        for uuid in [[0; 16], *b"persistent uuid!"] {
            let source = Tag::Compound(vec![
                ("id".into(), Tag::String(format!("minecraft:{kind}"))),
                ("UUID".into(), uuid_tag(&uuid)),
                (
                    "Item".into(),
                    Tag::Compound(vec![("id".into(), Tag::String("minecraft:stone".into()))]),
                ),
            ]);
            let row = read_entity(&source, 1).unwrap().unwrap();
            assert_eq!(row.public.uuid, uuid, "{kind}");
            let stored = write_entity(&row).unwrap();
            assert_eq!(field(&stored, "UUID"), Some(&uuid_tag(&uuid)), "{kind}");
            let reloaded = read_entity(&stored, 42).unwrap().unwrap();
            let mut before = Vec::new();
            let mut after = Vec::new();
            stored.write_named("", &mut before);
            write_entity(&reloaded).unwrap().write_named("", &mut after);
            assert_eq!(before, after, "{kind}");
        }
    }
}

/// `Passengers` 嵌套在载具的存档里，乘客不单独成行；读回来两边关系一致，
/// 乘客自己的 `Pos` 用载具的 x/z 加自己的 y。
///
/// Passengers nest inside their vehicle's tag instead of becoming rows of their
/// own; the links come back and a passenger's `Pos` uses the vehicle's x/z.
#[test]
fn riders_are_saved_inside_their_vehicle() {
    use std::collections::BTreeMap;

    use crate::entity::{KindPublic, mob::MobType};

    let root_id = 1 << 24;
    let mut chicken = Entity::by_mob_type(MobType::Chicken, Vec3::new(4.5, 64.0, -3.5));
    chicken.id = root_id;
    let mut zombie = Entity::by_mob_type(MobType::Zombie, Vec3::new(9.0, 64.0, 9.0));
    zombie.id = root_id + 1;
    zombie.vehicle = Some(root_id);
    crate::entity::riding::add_passenger(&mut chicken.passengers, zombie.id, false);
    let rows: BTreeMap<i32, crate::entity::EntityRow> = [chicken.split(), zombie.split()]
        .into_iter()
        .map(|row| (row.public.uid, row))
        .collect();
    let lookup = |uid: i32| rows.get(&uid).cloned();
    let tag = write_entity_tree(&rows[&root_id], &lookup).unwrap();
    let passenger = match field(&tag, "Passengers") {
        Some(Tag::List(list)) => list.clone(),
        other => panic!("no Passengers list: {other:?}"),
    };
    assert_eq!(passenger.len(), 1);
    assert_eq!(
        field(&passenger[0], "id"),
        Some(&Tag::String("minecraft:zombie".to_owned()))
    );
    assert_eq!(
        field(&passenger[0], "Pos"),
        Some(&Tag::List(vec![
            Tag::Double(4.5),
            Tag::Double(64.0),
            Tag::Double(-3.5),
        ]))
    );

    let mut next = root_id;
    let tree = read_entity_tree(&tag, &mut next).unwrap().unwrap();
    assert_eq!(tree.len(), 2);
    assert_eq!(tree[0].public.vehicle, None);
    let KindPublic::Mob(_) = &tree[0].public.kind else {
        panic!("chicken is a mob");
    };
    assert_eq!(tree[0].public.passengers.as_slice(), [tree[1].public.uid]);
    assert_eq!(tree[1].public.vehicle, Some(tree[0].public.uid));

    // 读回来再写一遍：乘客仍然嵌在载具里，位置和 id 不变。
    let rebuilt: BTreeMap<i32, crate::entity::EntityRow> =
        tree.into_iter().map(|row| (row.public.uid, row)).collect();
    let uid = next - 2;
    let again = write_entity_tree(&rebuilt[&uid], &|id| rebuilt.get(&id).cloned()).unwrap();
    let passenger = match field(&again, "Passengers") {
        Some(Tag::List(list)) => list.clone(),
        other => panic!("no Passengers list after a reload: {other:?}"),
    };
    assert_eq!(passenger.len(), 1);
    assert_eq!(
        field(&passenger[0], "id"),
        Some(&Tag::String("minecraft:zombie".to_owned()))
    );
    assert_eq!(
        field(&passenger[0], "Pos"),
        Some(&Tag::List(vec![
            Tag::Double(4.5),
            Tag::Double(64.0),
            Tag::Double(-3.5),
        ]))
    );
}

/// 生成期刷出的行进世界前过一趟存读（官方 `ProtoChunk.addEntity` 存、
/// `postLoadProtoChunk` 读）：马构造时的 53 血夹到 `finalizeSpawn` 定的上限，野狼建出
/// `max_health` 实例，骑手仍在坐骑上，占位号不出原来的号段；再存读一遍不再变化。
///
/// Generated rows pass through one save and load before joining the world (vanilla
/// `ProtoChunk.addEntity` then `postLoadProtoChunk`): a horse's constructor health of
/// 53 is clamped to the maximum `finalizeSpawn` drew, a wild wolf gains its
/// `max_health` instance, riders stay mounted and placeholder ids stay in range. A
/// second pass changes nothing.
#[test]
fn generated_rows_pass_through_one_save_and_load() {
    use mc_bamboo_data::registries::attribute::MAX_HEALTH;

    use super::entity::reload_generated_rows;
    use crate::entity::{EntityRow, KindState, mob::MobType};

    // 占位号要在玩家号段之上，低于它的乘客写条目时会被当成玩家跳过。
    // Placeholder ids sit above the player range; a lower passenger would be skipped
    // as a player when the entry is written.
    let first = crate::entity::FIRST_ENTITY_ID;
    let build = |kind, index: i32, x: f64| {
        let mut entity = Entity::by_mob_type(kind, Vec3::new(x, 64.0, 2.5));
        entity.id = first + index;
        entity.set_uuid([index as u8 + 1; 16]);
        entity
    };
    let mut horse = build(MobType::Horse, 0, 1.5);
    horse.with_mob(|_, mob| {
        assert_eq!(mob.health, 53.0);
        mob.attributes.instance(MAX_HEALTH).unwrap().base = 19.0;
    });
    let wolf = build(MobType::Wolf, 1, 3.5);
    let mut strider = build(MobType::Strider, 2, 5.5);
    let mut rider = build(MobType::ZombifiedPiglin, 3, 5.5);
    rider.vehicle = Some(strider.id);
    crate::entity::riding::add_passenger(&mut strider.passengers, rider.id, false);
    let fresh = vec![horse.split(), wolf.split(), strider.split(), rider.split()];
    let mob = |row: &EntityRow| match &row.state.kind {
        KindState::Mob(mob) => mob.clone(),
        _ => panic!("generated rows are mobs"),
    };
    assert!(
        !mob(&fresh[1])
            .attributes
            .get(MAX_HEALTH)
            .unwrap()
            .instantiated
    );

    let loaded = reload_generated_rows(fresh.clone());
    assert_eq!(loaded.len(), 4);
    let mut ids: Vec<i32> = loaded.iter().map(|row| row.public.uid).collect();
    ids.sort_unstable();
    assert_eq!(ids, [first, first + 1, first + 2, first + 3]);
    for (before, after) in fresh.iter().zip(&loaded) {
        assert_eq!(before.public.uuid, after.public.uuid);
        assert_eq!(before.public.position, after.public.position);
    }
    assert_eq!(mob(&loaded[0]).health, 19.0);
    let wolf_health = mob(&loaded[1]).attributes.get(MAX_HEALTH).cloned().unwrap();
    assert!(wolf_health.instantiated);
    assert_eq!(wolf_health.base, 8.0);
    assert_eq!(
        loaded[2].public.passengers.as_slice(),
        [loaded[3].public.uid]
    );
    assert_eq!(loaded[3].public.vehicle, Some(loaded[2].public.uid));

    let save = |rows: &[EntityRow]| -> Vec<Tag> {
        let lookup = |uid: i32| rows.iter().find(|row| row.public.uid == uid).cloned();
        rows.iter()
            .filter(|row| row.public.vehicle.is_none())
            .map(|row| write_entity_tree(row, &lookup).unwrap())
            .collect()
    };
    assert_ne!(save(&fresh), save(&loaded));
    assert_eq!(save(&loaded), save(&reload_generated_rows(loaded.clone())));
}

/// 虚弱 / 懒惰熊猫的两条属性要建出实例：存下来、读回去仍是 10 血上限和 0.07 移速。
///
/// A weak or lazy panda's attributes are instantiated, so they are saved and a reload
/// keeps the maximum of 10 health and the speed of 0.07.
#[test]
fn weak_and_lazy_panda_attributes_survive_a_reload() {
    use mc_bamboo_data::registries::attribute::{MAX_HEALTH, MOVEMENT_SPEED};

    use crate::entity::{
        KindState,
        mob::{MobType, panda},
    };

    for (gene, id, base) in [
        (panda::Gene::Weak, MAX_HEALTH, 10.0),
        (panda::Gene::Lazy, MOVEMENT_SPEED, f64::from(0.07_f32)),
    ] {
        let mut entity = Entity::by_mob_type(MobType::Panda, Vec3::new(0.5, 64.0, 0.5));
        entity.id = crate::entity::FIRST_ENTITY_ID;
        entity.set_uuid([7; 16]);
        entity.with_mob(|_, mob| {
            mob.panda.main_gene = gene;
            mob.panda.hidden_gene = gene;
            panda::set_attributes(mob);
            assert_eq!(mob.health, 20.0);
        });
        let saved = write_entity(&entity.split()).unwrap();
        let loaded = read_entity(&saved, crate::entity::FIRST_ENTITY_ID)
            .unwrap()
            .unwrap();
        let KindState::Mob(mob) = &loaded.state.kind else {
            panic!("a panda is a mob");
        };
        assert_eq!(mob.attributes.value(id), base);
        assert_eq!(mob.health, if id == MAX_HEALTH { 10.0 } else { 20.0 });
    }
}

#[test]
fn unknown_entity_ids_are_left_to_the_caller() {
    // 玩家由单独的玩家存档载入。
    // Players load from their own save files.
    let tag = Tag::Compound(vec![(
        "id".to_owned(),
        Tag::String("minecraft:player".to_owned()),
    )]);
    assert!(read_entity(&tag, 1).unwrap().is_none());
    assert_eq!(
        field(&tag, "id"),
        Some(&Tag::String("minecraft:player".to_owned()))
    );
}

/// 牛是已经建模的实体：读盘进实体表，写盘时按官方的键写回。
///
/// Cows are modelled now: a disk entry becomes a live entity and is written
/// back with the vanilla keys.
#[test]
fn cow_entity_ids_are_read_and_written() {
    let tag = Tag::Compound(vec![
        ("id".to_owned(), Tag::String("minecraft:cow".to_owned())),
        (
            "Pos".to_owned(),
            Tag::List(vec![
                Tag::Double(1.5),
                Tag::Double(64.0),
                Tag::Double(-2.25),
            ]),
        ),
        ("UUID".to_owned(), Tag::IntArray(vec![1, 2, 3, 4])),
    ]);
    let row = read_entity(&tag, 1).unwrap().expect("牛能读进来");
    assert_eq!(row.public.position, Vec3::new(1.5, 64.0, -2.25));
    assert!(matches!(row.public.kind, crate::entity::KindPublic::Mob(_)));
    let again = write_entity(&row).unwrap();
    assert_eq!(
        field(&again, "id"),
        Some(&Tag::String("minecraft:cow".to_owned()))
    );
    assert_eq!(
        field(&again, "UUID"),
        Some(&Tag::IntArray(vec![1, 2, 3, 4]))
    );
}

#[test]
fn items_in_block_entities_are_slotted() {
    let mut fire = CampfireEntity::new(POS);
    fire.set_item(2, ItemStack::new(STONE, 4));
    let tag = Tag::Compound(write_block_entity_additional(&fire).unwrap());
    let Tag::List(items) = field(&tag, "Items").unwrap() else {
        panic!("campfire did not write an Items list");
    };
    assert_eq!(items.len(), 1);
    assert_eq!(field(&items[0], "Slot"), Some(&Tag::Byte(2)));
    assert_eq!(
        field(&items[0], "id"),
        Some(&Tag::String("minecraft:stone".to_owned()))
    );
    assert_eq!(field(&items[0], "count"), Some(&Tag::Int(4)));
}

#[test]
fn furnace_recipes_used_is_a_compound() {
    let mut furnace = FurnaceEntity::new(POS, mc_bamboo_data::CookingKind::Smelting);
    furnace.set_archive_values(1.5, vec![("minecraft:iron_ingot", 3)]);
    let tag = Tag::Compound(write_block_entity_additional(&furnace).unwrap());
    assert_eq!(field(&tag, "speed_multiplier"), Some(&Tag::Float(1.5)));
    assert_eq!(entries(&tag, "RecipesUsed").len(), 1);
}

/// 漏斗 `tickedGameTime` 改成相对量之后，跨刻、跨装盒、读盘都和官方的
/// 「每刻写世界时间 / 读盘回来是 0」完全一致。
#[test]
fn hopper_ticked_game_time_stays_relative_across_ticks_and_archive() {
    use crate::block_entity::set_block_entity_clock;
    use crate::hopper::push_items_tick;
    use mc_bamboo_core::BlockPos;

    let pos = BlockPos::new(1, 64, 2);
    let mut hopper = HopperEntity::new(pos);
    for now in 1..=12 {
        set_block_entity_clock(now);
        // `pushItemsTick` 只需要 `World` 来送 / 吸物品；这里直接验时间字段，
        // 用一个没有容器的假世界，冷却路径不会碰任何容器。
        let mut level = crate::testing::TestLevel::new();
        let mut ticks = crate::BlockTicks::new();
        ticks.set_time(now);
        let mut world = crate::World::new(&mut level, &mut ticks);
        world.set_block(
            pos,
            BlockState(mc_bamboo_data::blocks::HOPPER),
            crate::world::UPDATE_ALL,
        );
        push_items_tick(&mut world, pos, &mut hopper);
        assert_eq!(hopper.ticked_game_time(), now, "tick {now}");
        assert_eq!(hopper.ticked_game_time_age(), Some(0), "tick {now}");
        // 官方同一刻的字段等于世界时间；相对量在后面几刻会按公式增长。
    }
    // 官方安静刻里每刻都真跑过（时间字段跟世界时间）。休眠期间由公式现算，
    // 不落到字段里；这里显式推进到 15 再核对还原值。
    set_block_entity_clock(15);
    let mut level = crate::testing::TestLevel::new();
    let mut ticks = crate::BlockTicks::new();
    ticks.set_time(15);
    let mut world = crate::World::new(&mut level, &mut ticks);
    world.set_block(
        pos,
        BlockState(mc_bamboo_data::blocks::HOPPER),
        crate::world::UPDATE_ALL,
    );
    push_items_tick(&mut world, pos, &mut hopper);
    assert_eq!(hopper.ticked_game_time_age(), Some(0));
    assert_eq!(hopper.ticked_game_time(), 15);

    let tag = Tag::Compound(write_block_entity_additional(&hopper).unwrap());
    let rebuilt = create_block_entity("minecraft:hopper", pos, BlockState::AIR, &tag)
        .unwrap()
        .unwrap();
    let rebuilt = rebuilt.as_any().downcast_ref::<HopperEntity>().unwrap();
    assert_eq!(rebuilt.ticked_game_time(), 0, "官方不存这个字段");
    assert_eq!(rebuilt.ticked_game_time_age(), None);
    assert_eq!(field(&tag, "TransferCooldown"), Some(&Tag::Int(0)));
}

/// 四种只保留存档态的方块实体：只有 `id` / 坐标的条目也写全官方构造器的默认键，
/// 写 → 读 → 写不变；类型不会串。
#[test]
fn passive_block_entities_round_trip_their_default_keys() {
    use super::passive::PassiveKind;

    for kind in PassiveKind::ALL {
        let empty = Tag::Compound(Vec::new());
        let entity = create_block_entity(kind.name(), POS, BlockState::AIR, &empty)
            .expect("读回成功")
            .unwrap_or_else(|| panic!("{} 没有构造分支", kind.name()));
        let first = write_block_entity_additional(entity.as_ref()).expect("写出成功");
        assert_eq!(
            first,
            super::default_additional(kind.name()).expect("有默认键"),
            "{kind:?}"
        );
        let rebuilt = create_block_entity(
            kind.name(),
            POS,
            BlockState::AIR,
            &Tag::Compound(first.clone()),
        )
        .expect("再读成功")
        .unwrap_or_else(|| panic!("{} 再读没有构造分支", kind.name()));
        assert_eq!(
            write_block_entity_additional(rebuilt.as_ref()).expect("再写成功"),
            first,
            "{kind:?}"
        );
    }
    assert_eq!(
        super::default_additional("minecraft:vault"),
        Some(vec![
            (
                "config".to_owned(),
                Tag::Compound(vec![(
                    "key_item".to_owned(),
                    Tag::Compound(vec![
                        (
                            "id".to_owned(),
                            Tag::String("minecraft:trial_key".to_owned()),
                        ),
                        ("count".to_owned(), Tag::Int(1)),
                    ]),
                )]),
            ),
            ("shared_data".to_owned(), Tag::Compound(Vec::new())),
            ("server_data".to_owned(), Tag::Compound(Vec::new())),
        ])
    );
    for id in [
        "minecraft:sculk_sensor",
        "minecraft:calibrated_sculk_sensor",
    ] {
        assert_eq!(
            super::default_additional(id),
            Some(vec![
                ("last_vibration_frequency".to_owned(), Tag::Int(0)),
                (
                    "listener".to_owned(),
                    Tag::Compound(vec![
                        (
                            "selector".to_owned(),
                            Tag::Compound(vec![("tick".to_owned(), Tag::Long(-1))]),
                        ),
                        ("event_delay".to_owned(), Tag::Int(0)),
                    ]),
                ),
            ])
        );
    }
    assert_eq!(
        super::default_additional("minecraft:sculk_shrieker"),
        Some(vec![
            ("warning_level".to_owned(), Tag::Int(0)),
            (
                "listener".to_owned(),
                Tag::Compound(vec![
                    (
                        "selector".to_owned(),
                        Tag::Compound(vec![("tick".to_owned(), Tag::Long(-1))]),
                    ),
                    ("event_delay".to_owned(), Tag::Int(0)),
                ]),
            ),
        ])
    );
    assert_eq!(super::default_additional("minecraft:chest"), None);
}

/// `VaultConfig.CODEC` 的默认值省略、非默认值保留；`VaultServerData.set` 不搬
/// `totalEjectionsNeeded`，空列表和计数都被省掉。
#[test]
fn vault_codec_omits_defaults_and_keeps_non_defaults() {
    let uuid = Tag::IntArray(vec![1, 2, 3, 4]);
    let config = Tag::Compound(vec![
        (
            "loot_table".to_owned(),
            Tag::String("minecraft:chests/trial_chambers/reward".to_owned()),
        ),
        ("activation_range".to_owned(), Tag::Double(3.0)),
        ("deactivation_range".to_owned(), Tag::Double(4.5)),
        (
            "override_loot_table_to_display".to_owned(),
            Tag::String("minecraft:chests/trial_chambers/reward_ominous".to_owned()),
        ),
    ]);
    let shared = Tag::Compound(vec![
        (
            "connected_players".to_owned(),
            Tag::List(vec![uuid.clone()]),
        ),
        ("connected_particles_range".to_owned(), Tag::Double(4.5)),
    ]);
    let server = Tag::Compound(vec![
        ("state_updating_resumes_at".to_owned(), Tag::Long(123)),
        ("items_to_eject".to_owned(), Tag::List(Vec::new())),
        ("total_ejections_needed".to_owned(), Tag::Int(7)),
    ]);
    let tag = Tag::Compound(vec![
        ("config".to_owned(), config),
        ("shared_data".to_owned(), shared),
        ("server_data".to_owned(), server),
    ]);
    let entity = create_block_entity("minecraft:vault", POS, BlockState::AIR, &tag)
        .unwrap()
        .unwrap();
    let written = Tag::Compound(write_block_entity_additional(entity.as_ref()).unwrap());
    assert_eq!(
        field(&written, "config"),
        Some(&Tag::Compound(vec![
            ("activation_range".to_owned(), Tag::Double(3.0)),
            (
                "override_loot_table_to_display".to_owned(),
                Tag::String("minecraft:chests/trial_chambers/reward_ominous".to_owned()),
            ),
        ]))
    );
    assert_eq!(
        field(&written, "shared_data"),
        Some(&Tag::Compound(vec![(
            "connected_players".to_owned(),
            Tag::List(vec![uuid]),
        )]))
    );
    assert_eq!(
        field(&written, "server_data"),
        Some(&Tag::Compound(vec![(
            "state_updating_resumes_at".to_owned(),
            Tag::Long(123)
        ),]))
    );
    // 再读再写仍逐键相同。
    let rebuilt = create_block_entity("minecraft:vault", POS, BlockState::AIR, &written)
        .unwrap()
        .unwrap();
    assert_eq!(
        Tag::Compound(write_block_entity_additional(rebuilt.as_ref()).unwrap()),
        written
    );
}

/// `VibrationSystem.Data.CODEC`：`event_delay` 永远写、`selector.tick` 必写，
/// `event` 可省；坏条目让整个监听器回到新建默认值。
#[test]
fn vibration_listener_always_writes_its_required_keys() {
    let tag = Tag::Compound(vec![
        ("last_vibration_frequency".to_owned(), Tag::Int(3)),
        (
            "listener".to_owned(),
            Tag::Compound(vec![(
                "selector".to_owned(),
                Tag::Compound(vec![("tick".to_owned(), Tag::Long(42))]),
            )]),
        ),
    ]);
    let entity = create_block_entity("minecraft:sculk_sensor", POS, BlockState::AIR, &tag)
        .unwrap()
        .unwrap();
    let written = Tag::Compound(write_block_entity_additional(entity.as_ref()).unwrap());
    assert_eq!(
        field(&written, "last_vibration_frequency"),
        Some(&Tag::Int(3))
    );
    assert_eq!(
        field(&written, "listener"),
        Some(&Tag::Compound(vec![
            (
                "selector".to_owned(),
                Tag::Compound(vec![("tick".to_owned(), Tag::Long(-1))]),
            ),
            ("event_delay".to_owned(), Tag::Int(0)),
        ])),
        "`VibrationSelector.CODEC` 没有 `event` 时把 tick 折成 -1L"
    );
    let broken = Tag::Compound(vec![(
        "listener".to_owned(),
        Tag::Compound(vec![("event_delay".to_owned(), Tag::Int(-1))]),
    )]);
    let rebuilt = create_block_entity("minecraft:sculk_sensor", POS, BlockState::AIR, &broken)
        .unwrap()
        .unwrap();
    let default = Tag::Compound(write_block_entity_additional(rebuilt.as_ref()).unwrap());
    assert_eq!(
        field(&default, "listener"),
        super::default_additional("minecraft:sculk_sensor")
            .unwrap()
            .last()
            .map(|(_, value)| value)
    );
}

/// `GameEvent.CODEC` 是注册表 holder codec：语法合法但没注册过的 `game_event`
/// 解不开，整个 `VibrationInfo` 回到 `lenientOptionalFieldOf` 的缺省（不写 event）。
#[test]
fn vibration_events_are_looked_up_in_the_game_event_registry() {
    let selector = |event: &str| {
        Tag::Compound(vec![
            (
                "event".to_owned(),
                Tag::Compound(vec![
                    ("game_event".to_owned(), Tag::String(event.to_owned())),
                    ("distance".to_owned(), Tag::Float(2.0)),
                    (
                        "pos".to_owned(),
                        Tag::List(vec![Tag::Double(1.0), Tag::Double(2.0), Tag::Double(3.0)]),
                    ),
                ]),
            ),
            ("tick".to_owned(), Tag::Long(9)),
        ])
    };
    let tag = Tag::Compound(vec![(
        "listener".to_owned(),
        Tag::Compound(vec![
            ("selector".to_owned(), selector("minecraft:step")),
            ("event_delay".to_owned(), Tag::Int(0)),
        ]),
    )]);
    let entity = create_block_entity("minecraft:sculk_sensor", POS, BlockState::AIR, &tag)
        .unwrap()
        .unwrap();
    let written = Tag::Compound(write_block_entity_additional(entity.as_ref()).unwrap());
    let listener = Tag::Compound(
        field(&written, "listener")
            .and_then(|tag| match tag {
                Tag::Compound(values) => Some(values.clone()),
                _ => None,
            })
            .expect("listener is a compound"),
    );
    let selector_written = Tag::Compound(
        field(&listener, "selector")
            .and_then(|tag| match tag {
                Tag::Compound(values) => Some(values.clone()),
                _ => None,
            })
            .expect("selector is a compound"),
    );
    assert!(
        field(&selector_written, "event").is_some(),
        "a registered game event survives the round trip"
    );

    let unknown = Tag::Compound(vec![(
        "listener".to_owned(),
        Tag::Compound(vec![
            (
                "selector".to_owned(),
                selector("minecraft:not_a_real_event"),
            ),
            ("event_delay".to_owned(), Tag::Int(0)),
        ]),
    )]);
    let rebuilt = create_block_entity("minecraft:sculk_sensor", POS, BlockState::AIR, &unknown)
        .unwrap()
        .unwrap();
    let written = Tag::Compound(write_block_entity_additional(rebuilt.as_ref()).unwrap());
    let listener = Tag::Compound(
        field(&written, "listener")
            .and_then(|tag| match tag {
                Tag::Compound(values) => Some(values.clone()),
                _ => None,
            })
            .expect("listener is a compound"),
    );
    let selector_written = Tag::Compound(
        field(&listener, "selector")
            .and_then(|tag| match tag {
                Tag::Compound(values) => Some(values.clone()),
                _ => None,
            })
            .expect("selector is a compound"),
    );
    assert!(
        field(&selector_written, "event").is_none(),
        "an unregistered game event is dropped like vanilla's lenient codec"
    );
    assert_eq!(field(&selector_written, "tick"), Some(&Tag::Long(-1)));
}

/// 读盘的牛不是静止的展品：进实体表后每刻继续跑 AI、年龄和求爱计时。
#[test]
fn a_loaded_cow_keeps_running_from_its_saved_state() {
    use crate::{
        BlockTicks, World,
        entity::{ChunkEntities, EntityKind},
        testing::TestLevel,
    };

    let cow = |age: i32, love: i32, x: f64| {
        Tag::Compound(vec![
            ("id".to_owned(), Tag::String("minecraft:cow".to_owned())),
            (
                "Pos".to_owned(),
                Tag::List(vec![Tag::Double(x), Tag::Double(64.0), Tag::Double(-2.25)]),
            ),
            ("UUID".to_owned(), Tag::IntArray(vec![1, 2, 3, age + 9])),
            ("Age".to_owned(), Tag::Int(age)),
            ("InLove".to_owned(), Tag::Int(love)),
            (
                "Rotation".to_owned(),
                Tag::List(vec![Tag::Float(45.0), Tag::Float(0.0)]),
            ),
        ])
    };
    // 一头成年牛在求爱，一头幼年牛在长大；两者都要接着跑。
    let adult = read_entity(&cow(0, 500, 1.5), 99)
        .unwrap()
        .expect("成年牛能读进来");
    let baby = read_entity(&cow(-24000, 0, 5.5), 98)
        .unwrap()
        .expect("幼年牛能读进来");
    let mut level = TestLevel::new();
    level
        .entities_mut_for_test()
        .insert_chunk(ChunkEntities::from_parts(vec![adult, baby], Vec::new()));
    let ids = level.entities().ids();
    let (adult_id, baby_id) = (ids[0], ids[1]);
    let adult_before = level.entities().get(adult_id).expect("成年牛在表里");
    let baby_before = level.entities().get(baby_id).expect("幼年牛在表里");
    let EntityKind::Mob(adult_mob) = &adult_before.kind else {
        panic!("读进来的不是生物");
    };
    assert_eq!(adult_mob.in_love, 500);
    assert_eq!(adult_mob.age, 0);
    let EntityKind::Mob(baby_mob) = &baby_before.kind else {
        panic!("读进来的不是生物");
    };
    assert_eq!(baby_mob.age, -24000);
    // `Age != 0` 时官方把求爱计时清零，幼年牛的 InLove 本来就是 0。
    let adult_start = adult_before.position;

    let mut ticks = BlockTicks::new();
    for _ in 0..8 {
        let mut world = World::new(&mut level, &mut ticks);
        world.tick_entities();
    }
    let adult_after = level.entities().get(adult_id).expect("成年牛还活着");
    let baby_after = level.entities().get(baby_id).expect("幼年牛还活着");
    let EntityKind::Mob(adult_mob) = &adult_after.kind else {
        panic!("tick 之后还是生物");
    };
    let EntityKind::Mob(baby_mob) = &baby_after.kind else {
        panic!("tick 之后还是生物");
    };
    // 求爱计时每刻减一，幼年年龄每刻加一，位置被 AI 推着走。
    assert_eq!(adult_mob.in_love, 500 - 8);
    assert_eq!(baby_mob.age, -24000 + 8);
    assert!(adult_after.tick_count > 0);
    assert_ne!(adult_after.position, adult_start);
}

/// 风弹的官方存档键（Projectile + AbstractHurtingProjectile）写 → 读 → 写不变，
/// 两种注册表类型分别走 `minecraft:wind_charge` / `minecraft:breeze_wind_charge`。
#[test]
fn wind_charge_save_round_trip_keeps_variant_and_owner() {
    for variant in [
        crate::entity::wind_charge::WindChargeVariant::Player,
        crate::entity::wind_charge::WindChargeVariant::Breeze,
    ] {
        let mut charge = crate::entity::wind_charge::WindCharge::new(variant);
        charge.owner_uuid = Some([9_u8; 16]);
        charge.left_owner = true;
        charge.has_been_shot = true;
        charge.pitch = 12.5;
        let row = entity_row(
            EntityKind::WindCharge(Box::new(charge)),
            Vec3::new(1.5, 70.25, -2.0),
        );
        let tag = write_entity(&row).unwrap();
        let rebuilt = read_entity(&tag, 99).unwrap().unwrap();
        let again = write_entity(&rebuilt).unwrap();
        let normalize = |tag: Tag| match tag {
            Tag::Compound(mut values) => {
                values.retain(|(key, _)| key != "UUID");
                Tag::Compound(values)
            }
            other => other,
        };
        assert_eq!(normalize(tag), normalize(again));
        let restored = rebuilt.clone().into_entity();
        if let EntityKind::WindCharge(charge) = &restored.kind {
            assert_eq!(charge.variant, variant);
            assert!(charge.left_owner && charge.has_been_shot);
            assert_eq!(charge.pitch, 12.5);
        } else {
            panic!("wind charge round trip lost its kind");
        }
    }
}

/// 旋风人走通用生物存档，额外字段（Pose 之类客户端状态）不写。
#[test]
fn breeze_mob_save_round_trip_keeps_pose_default() {
    let mut entity = crate::entity::Entity::by_mob_type(
        crate::entity::mob::MobType::Breeze,
        Vec3::new(2.5, 64.0, 0.5),
    );
    entity.with_mob(|_, mob| mob.breeze.pose = crate::entity::mob::breeze::Pose::Shooting);
    let row = entity.split();
    let tag = write_entity(&row).unwrap();
    let rebuilt = read_entity(&tag, 99).unwrap().unwrap();
    let again = write_entity(&rebuilt).unwrap();
    let normalize = |tag: Tag| match tag {
        Tag::Compound(mut values) => {
            values.retain(|(key, _)| key != "UUID");
            Tag::Compound(values)
        }
        other => other,
    };
    assert_eq!(normalize(tag), normalize(again));
}

#[test]
fn boat_leash_round_trip_restores_attachment_without_runtime_holder() {
    use crate::entity::mob::leash::{LeashDelayed, set_leashed_to};
    for attachment in [
        LeashDelayed::Entity([42; 16]),
        LeashDelayed::Knot(BlockPos::new(-3, 64, 2)),
    ] {
        let mut entity = Entity::boat(
            mc_bamboo_data::registries::entity_type::OAK_BOAT,
            Vec3::default(),
        );
        entity.with_leashable(|_, boat| set_leashed_to(boat, 37, attachment.clone()));
        let row = entity.split();
        let crate::entity::KindPublic::Boat(public) = &row.public.kind else {
            unreachable!()
        };
        assert_eq!(public.leash_holder, Some(37));
        let tag = write_entity(&row).unwrap();
        let restored = read_entity(&tag, 99).unwrap().unwrap();
        assert_eq!(write_entity(&restored).unwrap(), tag);
        let crate::entity::KindState::Boat(boat) = restored.state.kind else {
            unreachable!()
        };
        let data = boat.leash.unwrap();
        assert_eq!(data.attachment, attachment);
        assert_eq!(data.holder, None);
    }
}

/// 运输船的物品栏存档往返：27 格里非零的槽位、物品和数量都回来。
#[test]
fn chest_boat_save_round_trip_keeps_items() {
    let mut entity = Entity::boat(
        mc_bamboo_data::registries::entity_type::OAK_CHEST_BOAT,
        Vec3::new(1.5, 63.0, -2.0),
    );
    if let EntityKind::Boat(boat) = &mut entity.kind {
        let chest = boat.chest.as_mut().unwrap();
        chest.items[0] = ItemStack::new(STONE, 3);
        chest.items[13] = ItemStack::new(WIND_CHARGE, 7);
    } else {
        panic!("boat constructor lost its kind");
    }
    let row = entity.split();
    let tag = write_entity(&row).unwrap();
    let rebuilt = read_entity(&tag, 99).unwrap().unwrap();
    let again = write_entity(&rebuilt).unwrap();
    let normalize = |tag: Tag| match tag {
        Tag::Compound(mut values) => {
            values.retain(|(key, _)| key != "UUID");
            Tag::Compound(values)
        }
        other => other,
    };
    assert_eq!(normalize(tag), normalize(again));
    let restored = rebuilt.into_entity();
    if let EntityKind::Boat(boat) = &restored.kind {
        let chest = boat.chest.as_ref().unwrap();
        assert_eq!(chest.items[0], ItemStack::new(STONE, 3));
        assert_eq!(chest.items[13], ItemStack::new(WIND_CHARGE, 7));
        assert!(chest.items[1..13].iter().all(ItemStack::is_empty));
        assert!(chest.loot_table.is_none());
    } else {
        panic!("boat round trip lost its kind");
    }
}

/// 运输船有战利品表时只写 LootTable / LootTableSeed，不写 Items。
#[test]
fn chest_boat_save_round_trip_keeps_loot_table() {
    let mut entity = Entity::boat(
        mc_bamboo_data::registries::entity_type::SPRUCE_CHEST_BOAT,
        Vec3::new(-4.0, 62.5, 8.0),
    );
    if let EntityKind::Boat(boat) = &mut entity.kind {
        let chest = boat.chest.as_mut().unwrap();
        chest.loot_table = Some("minecraft:chests/shipwreck_supply".to_owned());
        chest.loot_table_seed = 123_456_789;
    }
    let tag = write_entity(&entity.split()).unwrap();
    assert!(field(&tag, "Items").is_none());
    let rebuilt = read_entity(&tag, 99).unwrap().unwrap();
    let restored = rebuilt.into_entity();
    if let EntityKind::Boat(boat) = &restored.kind {
        let chest = boat.chest.as_ref().unwrap();
        assert_eq!(
            chest.loot_table.as_deref(),
            Some("minecraft:chests/shipwreck_supply")
        );
        assert_eq!(chest.loot_table_seed, 123_456_789);
    } else {
        panic!("boat round trip lost its kind");
    }
}

/// 船载着动物乘客时 `Passengers` 往返：船的乘客名单和乘客的 `vehicle` 都回来。
#[test]
fn boat_passenger_save_round_trip() {
    use std::collections::BTreeMap;

    let root_id = crate::entity::FIRST_ENTITY_ID;
    let mut boat = Entity::boat(
        mc_bamboo_data::registries::entity_type::OAK_BOAT,
        Vec3::new(4.5, 63.0, -3.5),
    );
    boat.id = root_id;
    let mut cow = Entity::by_mob_type(crate::entity::mob::MobType::Cow, Vec3::new(9.0, 64.0, 9.0));
    cow.id = root_id + 1;
    cow.vehicle = Some(root_id);
    crate::entity::riding::add_passenger(&mut boat.passengers, cow.id, false);
    let rows: BTreeMap<i32, crate::entity::EntityRow> = [boat.split(), cow.split()]
        .into_iter()
        .map(|row| (row.public.uid, row))
        .collect();
    let lookup = |uid: i32| rows.get(&uid).cloned();
    let tag = write_entity_tree(&rows[&root_id], &lookup).unwrap();
    let passenger = match field(&tag, "Passengers") {
        Some(Tag::List(list)) => list.clone(),
        other => panic!("no Passengers list: {other:?}"),
    };
    assert_eq!(passenger.len(), 1);
    assert_eq!(
        field(&passenger[0], "id"),
        Some(&Tag::String("minecraft:cow".to_owned()))
    );

    let mut next = root_id;
    let tree = read_entity_tree(&tag, &mut next).unwrap().unwrap();
    assert_eq!(tree.len(), 2);
    let crate::entity::KindPublic::Boat(_) = &tree[0].public.kind else {
        panic!("root is a boat");
    };
    assert_eq!(tree[0].public.passengers.as_slice(), [tree[1].public.uid]);
    assert_eq!(tree[1].public.vehicle, Some(tree[0].public.uid));
}

/// 船的 `Silent`：和矿车一样只在静音时写回，读档后岩浆烧伤声和划桨声都看它。改坏确认：船存档
/// 不读 `Silent` 时这条失败。
///
/// A boat's `Silent`: like a minecart's, written back only when set; after a reload the lava burn
/// sound and the paddle sound both read it.
#[test]
fn a_boat_keeps_its_silent_flag_across_a_reload() {
    use crate::entity::{KindPublic, KindState};

    for (kind, silent) in [
        ("oak_boat", true),
        ("oak_chest_boat", true),
        ("bamboo_raft", false),
    ] {
        let mut fields = vec![("id".into(), Tag::String(format!("minecraft:{kind}")))];
        if silent {
            fields.push(("Silent".into(), Tag::Byte(1)));
        }
        let row = read_entity(&Tag::Compound(fields), 1).unwrap().unwrap();
        let (KindPublic::Boat(public), KindState::Boat(state)) =
            (&row.public.kind, &row.state.kind)
        else {
            panic!("{kind} is a boat");
        };
        assert_eq!((public.silent, state.silent), (silent, silent), "{kind}");
        let stored = write_entity(&row).unwrap();
        assert_eq!(
            field(&stored, "Silent"),
            silent.then_some(&Tag::Byte(1)),
            "{kind}"
        );
        let reloaded = read_entity(&stored, 2).unwrap().unwrap();
        let KindPublic::Boat(public) = &reloaded.public.kind else {
            panic!("{kind} is a boat");
        };
        assert_eq!(public.silent, silent, "{kind}");
    }
}

/// 矿车的 `Silent`：`Entity.load` 读进来，`Entity.saveWithoutId` 只在静音时写回；不带这个键
/// 的矿车读进来不静音，写出去也没有这个键。改坏确认：矿车存档不读 `Silent` 时这条失败。
///
/// A minecart's `Silent`: `Entity.load` reads it and `Entity.saveWithoutId` writes it back only
/// when set; a cart without the key loads loud and saves without it.
#[test]
fn a_minecart_keeps_its_silent_flag_across_a_reload() {
    use crate::entity::{KindPublic, KindState};

    for (kind, silent) in [
        ("tnt_minecart", true),
        ("minecart", true),
        ("chest_minecart", false),
    ] {
        let mut fields = vec![("id".into(), Tag::String(format!("minecraft:{kind}")))];
        if silent {
            fields.push(("Silent".into(), Tag::Byte(1)));
        }
        let row = read_entity(&Tag::Compound(fields), 1).unwrap().unwrap();
        let (KindPublic::Minecart(public), KindState::Minecart(state)) =
            (&row.public.kind, &row.state.kind)
        else {
            panic!("{kind} is a minecart");
        };
        assert_eq!((public.silent, state.silent), (silent, silent), "{kind}");
        let stored = write_entity(&row).unwrap();
        assert_eq!(
            field(&stored, "Silent"),
            silent.then_some(&Tag::Byte(1)),
            "{kind}"
        );
        let reloaded = read_entity(&stored, 2).unwrap().unwrap();
        let KindPublic::Minecart(public) = &reloaded.public.kind else {
            panic!("{kind} is a minecart");
        };
        assert_eq!(public.silent, silent, "{kind}");
    }
}

/// 掉落物和烟花的 `Silent`：`Entity.load` 读进来，`Entity.saveWithoutId` 只在静音时写回；
/// 拴绳结的 `Invulnerable` 照写照读。改坏确认：这三种实体存档不读这两个键时这条失败。
///
/// `Silent` on dropped items and fireworks: `Entity.load` reads it and `Entity.saveWithoutId`
/// writes it back only when set; a leash knot reads and writes `Invulnerable`.
#[test]
fn items_fireworks_and_leash_knots_keep_silent_and_invulnerable_across_a_reload() {
    use crate::entity::KindPublic;

    let silent_of = |kind: &KindPublic| match kind {
        KindPublic::Item { silent, .. } => *silent,
        KindPublic::FireworkRocket(firework) => firework.silent,
        _ => panic!("an item or a firework"),
    };
    for flag in [false, true] {
        let mut item = Entity::ground_item(
            Vec3::new(0.5, 64.0, 0.5),
            ItemStack::new(mc_bamboo_data::items::STONE, 1),
        );
        if let EntityKind::Item(ground) = &mut item.kind {
            ground.silent = flag;
        }
        let mut firework = Entity::firework_rocket(&crate::entity::firework_rocket::FireworkShot {
            position: Vec3::new(0.5, 64.0, 0.5),
            owner: None,
            owner_uuid: None,
            item: ItemStack::new(mc_bamboo_data::items::FIREWORK_ROCKET, 1),
            shot_at_angle: false,
            attached_to_target: None,
            shoot: None,
        });
        if let EntityKind::FireworkRocket(rocket) = &mut firework.kind {
            rocket.silent = flag;
        }
        for entity in [item, firework] {
            let stored = write_entity(&entity.split()).unwrap();
            assert_eq!(field(&stored, "Silent"), flag.then_some(&Tag::Byte(1)));
            let reloaded = read_entity(&stored, 2).unwrap().unwrap();
            assert_eq!(silent_of(&reloaded.public.kind), flag);
        }

        let mut knot = Entity::leash_knot(BlockPos::new(0, 64, 0));
        if let EntityKind::LeashKnot(data) = &mut knot.kind {
            data.invulnerable = flag;
        }
        let stored = write_entity(&knot.split()).unwrap();
        assert_eq!(
            field(&stored, "Invulnerable"),
            Some(&Tag::Byte(i8::from(flag)))
        );
        let reloaded = read_entity(&stored, 2).unwrap().unwrap();
        let KindPublic::LeashKnot { invulnerable, .. } = reloaded.public.kind else {
            panic!("a leash knot");
        };
        assert_eq!(invulnerable, flag);
    }
}

/// 画和展示框的 `Invulnerable`：`Entity.load` 读进来，`Entity.saveWithoutId` 照写；不带这个键
/// 的读进来不是无敌。改坏确认：画和展示框存档不读 `Invulnerable` 时这条失败。
///
/// The `Invulnerable` flag of paintings and item frames: `Entity.load` reads it and
/// `Entity.saveWithoutId` writes it back; without the key they load vulnerable.
#[test]
fn paintings_and_item_frames_keep_their_invulnerable_flag_across_a_reload() {
    use crate::entity::KindState;

    let invulnerable_of = |state: &KindState| match state {
        KindState::Painting(painting) => painting.invulnerable,
        KindState::ItemFrame(frame) => frame.invulnerable,
        _ => panic!("a painting or an item frame"),
    };
    for invulnerable in [false, true] {
        let mut painting = Entity::painting(
            BlockPos::new(0, 64, 1),
            Direction::North,
            mc_bamboo_data::painting::DEFAULT_VARIANT,
        );
        if let EntityKind::Painting(p) = &mut painting.kind {
            p.invulnerable = invulnerable;
        }
        let mut frame = Entity::item_frame(BlockPos::new(0, 64, 1), Direction::North, true);
        if let EntityKind::ItemFrame(f) = &mut frame.kind {
            f.invulnerable = invulnerable;
        }
        for entity in [painting, frame] {
            let stored = write_entity(&entity.split()).unwrap();
            assert_eq!(
                field(&stored, "Invulnerable"),
                Some(&Tag::Byte(i8::from(invulnerable)))
            );
            let reloaded = read_entity(&stored, 2).unwrap().unwrap();
            assert_eq!(invulnerable_of(&reloaded.state.kind), invulnerable);
        }
    }
}

#[test]
fn a_distant_attached_block_position_is_ignored_without_overflow() {
    let frame = Entity::item_frame(POS, Direction::North, false);
    let position = frame.position;
    let mut tag = write_entity(&frame.split()).unwrap();
    let Tag::Compound(fields) = &mut tag else {
        panic!("展示框的数据是复合标签");
    };
    put(fields, "block_pos", Tag::IntArray(vec![i32::MIN; 3]));

    let decoded = read_entity(&tag, 42).unwrap().unwrap();
    assert_eq!(decoded.public.position, position);
}

/// 点燃的 TNT、下落方块、潜影弹和风弹的 `Invulnerable`：`Entity.load` 读进来，
/// `Entity.saveWithoutId` 照写；不带这个键的读进来不是无敌。改坏确认：这四种实体存档不读
/// `Invulnerable` 时这条失败。
///
/// The `Invulnerable` flag of primed TNT, falling blocks, shulker bullets and wind charges:
/// `Entity.load` reads it and `Entity.saveWithoutId` writes it back; without the key they load
/// vulnerable.
#[test]
fn tnt_falling_blocks_shulker_bullets_and_wind_charges_keep_invulnerable_across_a_reload() {
    use crate::entity::{
        KindState,
        shulker_bullet::ShulkerBullet,
        wind_charge::{WindCharge, WindChargeVariant},
    };

    let invulnerable_of = |state: &KindState| match state {
        KindState::Tnt { invulnerable, .. } => *invulnerable,
        KindState::FallingBlock(falling) => falling.invulnerable,
        KindState::ShulkerBullet(bullet) => bullet.invulnerable,
        KindState::WindCharge(charge) => charge.invulnerable,
        _ => panic!("TNT, a falling block, a shulker bullet or a wind charge"),
    };
    let at = Vec3::new(0.5, 64.0, 0.5);
    for invulnerable in [false, true] {
        let entities = [
            Entity::new(
                EntityKind::Tnt(PrimedTnt {
                    invulnerable,
                    ..PrimedTnt::new()
                }),
                at,
            ),
            Entity::new(
                EntityKind::FallingBlock(FallingBlock {
                    invulnerable,
                    ..FallingBlock::new(BlockState(blocks::SAND), POS)
                }),
                at,
            ),
            Entity::new(
                EntityKind::ShulkerBullet(Box::new(ShulkerBullet {
                    invulnerable,
                    ..ShulkerBullet::default()
                })),
                at,
            ),
            Entity::new(
                EntityKind::WindCharge(Box::new(WindCharge {
                    invulnerable,
                    ..WindCharge::new(WindChargeVariant::Player)
                })),
                at,
            ),
        ];
        for entity in entities {
            let stored = write_entity(&entity.split()).unwrap();
            assert_eq!(
                field(&stored, "Invulnerable"),
                Some(&Tag::Byte(i8::from(invulnerable)))
            );
            let reloaded = read_entity(&stored, 2).unwrap().unwrap();
            assert_eq!(invulnerable_of(&reloaded.state.kind), invulnerable);
        }
    }
}

/// 箭、口水、扔出的物品、药水、烟花和几种火球的 `Invulnerable`：`Entity.load` 读进来，
/// `Entity.saveWithoutId` 照写；不带这个键的读进来不是无敌。改坏确认：投射物存档不读
/// `Invulnerable` 时这条失败。
///
/// The `Invulnerable` flag of arrows, spit, thrown items, potions, fireworks and the fireball
/// family: `Entity.load` reads it and `Entity.saveWithoutId` writes it back; without the key
/// they load vulnerable.
#[test]
fn projectiles_and_fireballs_keep_invulnerable_across_a_reload() {
    use mc_bamboo_data::items;

    use crate::entity::{
        KindState, firework_rocket::FireworkShot, small_fireball::SmallFireball,
        splash_potion::SplashPotion, thrown_egg::ThrownEgg,
    };

    let invulnerable_of = |state: &KindState| match state {
        KindState::Arrow(arrow) => arrow.invulnerable,
        KindState::LlamaSpit(spit) => spit.invulnerable,
        KindState::Egg(egg) => egg.invulnerable,
        KindState::SplashPotion(potion) => potion.invulnerable,
        KindState::FireworkRocket(rocket) => rocket.invulnerable,
        KindState::SmallFireball(fireball) => fireball.invulnerable,
        KindState::LargeFireball(fireball) => fireball.core.invulnerable,
        KindState::WitherSkull(skull) => skull.invulnerable,
        KindState::DragonFireball(fireball) => fireball.invulnerable,
        _ => panic!("a projectile"),
    };
    let at = Vec3::new(0.5, 64.0, 0.5);
    for invulnerable in [false, true] {
        let mut entities = vec![
            Entity::new(EntityKind::Arrow(Box::default()), at),
            Entity::new(EntityKind::LlamaSpit(Box::default()), at),
            Entity::new(
                EntityKind::Egg(Box::new(ThrownEgg::new(&ItemStack::new(items::EGG, 1)))),
                at,
            ),
            Entity::new(
                EntityKind::SplashPotion(Box::new(SplashPotion::new(&ItemStack::new(
                    items::SPLASH_POTION,
                    1,
                )))),
                at,
            ),
            Entity::firework_rocket(&FireworkShot {
                position: at,
                owner: None,
                owner_uuid: None,
                item: ItemStack::new(items::FIREWORK_ROCKET, 1),
                shot_at_angle: false,
                attached_to_target: None,
                shoot: None,
            }),
            Entity::new(
                EntityKind::SmallFireball(Box::new(SmallFireball::new(&ItemStack::empty()))),
                at,
            ),
            Entity::new(EntityKind::LargeFireball(Box::default()), at),
            Entity::new(EntityKind::WitherSkull(Box::default()), at),
            Entity::new(EntityKind::DragonFireball(Box::default()), at),
        ];
        for entity in &mut entities {
            match &mut entity.kind {
                EntityKind::Arrow(arrow) => arrow.invulnerable = invulnerable,
                EntityKind::LlamaSpit(spit) => spit.invulnerable = invulnerable,
                EntityKind::Egg(egg) => egg.invulnerable = invulnerable,
                EntityKind::SplashPotion(potion) => potion.invulnerable = invulnerable,
                EntityKind::FireworkRocket(rocket) => rocket.invulnerable = invulnerable,
                EntityKind::SmallFireball(fireball) => fireball.invulnerable = invulnerable,
                EntityKind::LargeFireball(fireball) => fireball.core.invulnerable = invulnerable,
                EntityKind::WitherSkull(skull) => skull.invulnerable = invulnerable,
                EntityKind::DragonFireball(fireball) => fireball.invulnerable = invulnerable,
                _ => unreachable!(),
            }
        }
        for entity in entities {
            let stored = write_entity(&entity.split()).unwrap();
            assert_eq!(
                field(&stored, "Invulnerable"),
                Some(&Tag::Byte(i8::from(invulnerable)))
            );
            let reloaded = read_entity(&stored, 2).unwrap().unwrap();
            assert_eq!(invulnerable_of(&reloaded.state.kind), invulnerable);
        }
    }
}

#[test]
fn six_nonliving_entities_preserve_permanent_invulnerability_on_reload() {
    for name in [
        "item",
        "experience_orb",
        "eye_of_ender",
        "evoker_fangs",
        "area_effect_cloud",
        "ominous_item_spawner",
    ] {
        for (flag, value) in [("", 0), (",Invulnerable:0b", 0), (",Invulnerable:1b", 1)] {
            let tag = mc_bamboo_nbt::parse_snbt(&format!(
                "{{id:'minecraft:{name}',Item:{{id:'minecraft:stone',count:1}}{flag}}}"
            ))
            .unwrap();
            let row = read_entity(&tag, 3).unwrap().unwrap();
            let stored = write_entity(&row.into_entity().split()).unwrap();
            assert_eq!(
                field(&stored, "Invulnerable"),
                Some(&Tag::Byte(value)),
                "{name}{flag}"
            );
        }
    }
}
