//! 末影水晶：tick 放火、受伤爆炸和通知、无敌、`/kill`、存档往返、物品放置。

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{blocks, dimension::END, items};

use super::*;
use crate::{
    BlockState, BlockTicks,
    level::Effect,
    testing::{TestLevel, actor_holding, top_hit, use_item},
};

fn end_level() -> TestLevel {
    let mut level = TestLevel::new();
    level.dimension = &END;
    level
}

/// 放一颗水晶，返回它的编号。
fn spawn_crystal(world: &mut World<'_>, position: Vec3) -> EntityUid {
    world.spawn_entity(entity(position))
}

fn destroyed(effects: &[Effect]) -> Vec<EntityUid> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::EndCrystalDestroyed { uid, .. } => Some(*uid),
            _ => None,
        })
        .collect()
}

fn explosions(effects: &[Effect]) -> Vec<(Vec3, f32)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Explode { center, radius, .. } => Some((*center, *radius)),
            _ => None,
        })
        .collect()
}

/// 构造时取 UUID 和 `time`，底座缺省显示。
#[test]
fn spawning_draws_the_uuid_then_the_time() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let uid = spawn_crystal(&mut world, Vec3::new(0.5, 70.0, 0.5));
    let entity = world.entity(uid).expect("水晶在表里");
    let EntityKind::EndCrystal(crystal) = &entity.kind else {
        panic!("不是水晶");
    };
    assert_ne!(entity.uuid, [0; 16]);
    assert!((0..100_000).contains(&crystal.time));
    assert!(crystal.show_bottom);
    assert_eq!(crystal.beam_target, None);
}

/// 末地里所在格是空气就放火，主世界不放；`time` 每刻加一。
#[test]
fn a_crystal_in_the_end_lights_its_cell() {
    let pos = BlockPos::new(3, 70, 3);
    let mut level = end_level();
    level.set(pos.below(), BlockState(blocks::BEDROCK));
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let uid = spawn_crystal(&mut world, Vec3::new(3.5, 70.0, 3.5));
    let before = match &world.entity(uid).unwrap().kind {
        EntityKind::EndCrystal(crystal) => crystal.time,
        _ => unreachable!(),
    };
    world.tick_entities();
    assert!(world.block_state(pos).is(blocks::FIRE), "末地里放火");
    let after = match &world.entity(uid).unwrap().kind {
        EntityKind::EndCrystal(crystal) => crystal.time,
        _ => unreachable!(),
    };
    assert_eq!(after, before + 1);

    let mut overworld = TestLevel::new();
    overworld.set(pos.below(), BlockState(blocks::BEDROCK));
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut overworld, &mut ticks);
    spawn_crystal(&mut world, Vec3::new(3.5, 70.0, 3.5));
    world.tick_entities();
    assert!(world.block_state(pos).is_air(), "主世界不放火");
}

/// 玩家打一下：移除、原地强度 6 的爆炸、通知龙战。
#[test]
fn a_hit_removes_explodes_and_notifies() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let at = Vec3::new(0.5, 80.0, 0.5);
    let uid = spawn_crystal(&mut world, at);
    let source = DamageSource::player(1, Vec3::new(0.5, 80.0, 4.5), false);
    assert!(hurt(&mut world, uid, &source));
    assert!(world.entity(uid).is_none(), "被打掉了");
    let effects = world.drain_effects();
    assert_eq!(explosions(&effects), vec![(at, EXPLOSION_POWER)]);
    assert_eq!(destroyed(&effects), vec![uid]);
    // 已经移除的水晶 `isInvulnerableToBase` 为真。
    assert!(!hurt(&mut world, uid, &source));
}

/// 爆炸开始事件：被拒绝时照 Paper 水晶留着、这一下返回假、不炸也不通知；没人听时照常。
///
/// The explosion prime event: refused, the crystal stays, the hit returns false and nothing
/// explodes or is announced, as in Paper; unheard it goes as usual.
#[test]
fn a_refused_crystal_blast_keeps_the_crystal() {
    use crate::block_hooks::{EXPLOSION_PRIME, tests::listen};
    let mut level = end_level();
    let sink = listen(&mut level, EXPLOSION_PRIME, None);
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let at = Vec3::new(0.5, 80.0, 0.5);
    let uid = spawn_crystal(&mut world, at);
    let source = DamageSource::player(1, Vec3::new(0.5, 80.0, 4.5), false);
    assert!(!hurt(&mut world, uid, &source));
    assert!(world.entity(uid).is_some());
    let effects = world.drain_effects();
    assert!(explosions(&effects).is_empty());
    assert!(destroyed(&effects).is_empty());
    drop(world);
    assert_eq!(
        crate::block_hooks::tests::seen(&sink),
        vec![EXPLOSION_PRIME]
    );
}

/// 爆炸伤害只移除、不再炸；一颗水晶炸了，范围里的另一颗跟着没了但不连环爆炸。
#[test]
fn explosion_damage_removes_without_exploding() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let first = spawn_crystal(&mut world, Vec3::new(0.5, 80.0, 0.5));
    let second = spawn_crystal(&mut world, Vec3::new(4.5, 80.0, 0.5));
    let far = spawn_crystal(&mut world, Vec3::new(40.5, 80.0, 0.5));
    let source = DamageSource::player(1, Vec3::new(0.5, 80.0, 4.5), false);
    assert!(hurt(&mut world, first, &source));
    assert!(world.entity(second).is_none(), "范围里的水晶被炸掉");
    assert!(world.entity(far).is_some(), "远处的不受影响");
    let effects = world.drain_effects();
    assert_eq!(explosions(&effects).len(), 1, "只炸一次");
    assert_eq!(destroyed(&effects), vec![second, first]);
}

/// 重生龙收尾的水晶爆炸（`NONE`）：不碰方块、是小爆炸，打掉旁边的水晶（通知龙战）但不打自己；
/// 柱顶的爆炸（`BLOCK`、没有来源）炸得掉方块。
#[test]
fn the_respawn_blasts() {
    let mut level = end_level();
    let stone = BlockPos::new(2, 79, 0);
    level.set(stone, BlockState(blocks::STONE));
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let at = Vec3::new(0.5, 80.0, 0.5);
    let first = spawn_crystal(&mut world, at);
    let second = spawn_crystal(&mut world, Vec3::new(3.5, 80.0, 0.5));
    world.explode_respawn_crystal(Some(first), at);
    assert!(world.entity(first).is_some(), "不打自己");
    assert!(world.entity(second).is_none(), "旁边的被打掉");
    assert_eq!(
        world.block_state(stone),
        BlockState(blocks::STONE),
        "不碰方块"
    );
    let effects = world.drain_effects();
    assert_eq!(destroyed(&effects), vec![second]);
    let small: Vec<bool> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Explode { is_small, .. } => Some(*is_small),
            _ => None,
        })
        .collect();
    assert_eq!(small, vec![true]);
    world.explode_respawn_pillar(Vec3::new(2.5, 80.0, 0.5));
    assert!(world.block_state(stone).is_air(), "柱顶的爆炸炸掉方块");
    assert!(world.entity(first).is_none(), "也打掉水晶");
    assert_eq!(
        explosions(&world.drain_effects()),
        vec![(Vec3::new(2.5, 80.0, 0.5), 5.0)]
    );
}

/// 无敌的水晶挡住普通伤害，创造模式玩家打得掉；火对水晶无效。
#[test]
fn invulnerability_and_fire() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let uid = spawn_crystal(&mut world, Vec3::new(0.5, 80.0, 0.5));
    world.with_entity_mut(uid, &mut |entity| {
        if let EntityKind::EndCrystal(crystal) = &mut entity.kind {
            crystal.invulnerable = true;
        }
    });
    let survival = DamageSource::player(1, Vec3::new(0.5, 80.0, 4.5), false);
    assert!(!hurt(&mut world, uid, &survival));
    let fire = DamageSource::environment(DamageKind::InFire);
    assert!(!hurt(&mut world, uid, &fire));
    assert!(world.entity(uid).is_some());
    let creative = DamageSource::player(1, Vec3::new(0.5, 80.0, 4.5), true);
    assert!(hurt(&mut world, uid, &creative));
    assert!(world.entity(uid).is_none());
}

/// `/kill`：通知、移除，不爆炸。主世界的水晶不通知（没有龙战）。
#[test]
fn kill_notifies_without_exploding() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let uid = spawn_crystal(&mut world, Vec3::new(0.5, 80.0, 0.5));
    kill(&mut world, uid);
    assert!(world.entity(uid).is_none());
    let effects = world.drain_effects();
    assert!(explosions(&effects).is_empty());
    assert_eq!(destroyed(&effects), vec![uid]);

    let mut overworld = TestLevel::new();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut overworld, &mut ticks);
    let uid = spawn_crystal(&mut world, Vec3::new(0.5, 80.0, 0.5));
    kill(&mut world, uid);
    assert!(destroyed(&world.drain_effects()).is_empty());
}

/// 存档往返：`beam_target`（有才写）、`ShowBottom`、`Invulnerable`、`UUID`。
#[test]
fn save_round_trip() {
    let mut crystal = EndCrystal::new();
    crystal.beam_target = Some(BlockPos::new(1, -2, 3));
    crystal.show_bottom = false;
    crystal.invulnerable = true;
    let mut entity = Entity::new(
        EntityKind::EndCrystal(Box::new(crystal.clone())),
        Vec3::new(1.5, 70.0, -2.5),
    );
    entity.id = 5;
    entity.set_uuid([7; 16]);
    let tag = crate::archive::entity::write_entity(&entity.split()).expect("写得出来");
    let field = |key: &str| match &tag {
        mc_bamboo_nbt::Tag::Compound(entries) => entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone()),
        _ => None,
    };
    assert_eq!(
        field("id"),
        Some(mc_bamboo_nbt::Tag::String("minecraft:end_crystal".into()))
    );
    assert_eq!(
        field("beam_target"),
        Some(mc_bamboo_nbt::Tag::IntArray(vec![1, -2, 3]))
    );
    assert_eq!(field("ShowBottom"), Some(mc_bamboo_nbt::Tag::Byte(0)));
    assert_eq!(field("Invulnerable"), Some(mc_bamboo_nbt::Tag::Byte(1)));
    let row = crate::archive::entity::read_entity(&tag, 9)
        .expect("读得回来")
        .expect("认识");
    let back = row.into_entity();
    let EntityKind::EndCrystal(read) = &back.kind else {
        panic!("读回来不是水晶");
    };
    assert_eq!(back.uuid, [7; 16]);
    assert_eq!(read.beam_target, crystal.beam_target);
    assert_eq!(read.show_bottom, crystal.show_bottom);
    assert_eq!(read.invulnerable, crystal.invulnerable);
    assert_eq!(back.position, Vec3::new(1.5, 70.0, -2.5));

    // 没有光束目标就不写这个键，缺省底座是显示的。
    let plain = Entity::new(EntityKind::EndCrystal(Box::default()), Vec3::default());
    let tag = crate::archive::entity::write_entity(&plain.split()).expect("写得出来");
    assert!(!matches!(&tag, mc_bamboo_nbt::Tag::Compound(entries)
            if entries.iter().any(|(name, _)| name == "beam_target")));
}

/// `EndCrystalItem.useOn`：黑曜石和基岩上放得下（不显示底座、减一个），石头上和上面不是空气
/// 时不行，放置格里有实体时也不行。
#[test]
fn the_item_places_on_obsidian_and_bedrock_only() {
    let actor = {
        let mut actor = actor_holding(items::END_CRYSTAL);
        actor.position = Vec3::new(20.5, 70.0, 20.5);
        actor
    };
    for (base, expected) in [
        (blocks::OBSIDIAN, true),
        (blocks::BEDROCK, true),
        (blocks::STONE, false),
    ] {
        let mut level = end_level();
        let pos = BlockPos::new(0, 64, 0);
        level.set(pos, BlockState(base));
        let outcome = use_item(&mut level, &actor, top_hit(pos));
        let crystals: Vec<_> = level
            .entities()
            .iter_public()
            .filter_map(|public| match &public.kind {
                crate::entity::KindPublic::EndCrystal(crystal) => {
                    Some((public.position, crystal.show_bottom))
                }
                _ => None,
            })
            .collect();
        if expected {
            assert_eq!(outcome.result, crate::interact::InteractionResult::Success);
            assert_eq!(crystals, vec![(Vec3::new(0.5, 65.0, 0.5), false)]);
        } else {
            assert_eq!(outcome.result, crate::interact::InteractionResult::Fail);
            assert!(crystals.is_empty());
        }
    }

    // 上面不是空气。
    let mut level = end_level();
    let pos = BlockPos::new(0, 64, 0);
    level.set(pos, BlockState(blocks::OBSIDIAN));
    level.set(pos.above(), BlockState(blocks::STONE));
    let outcome = use_item(&mut level, &actor, top_hit(pos));
    assert_eq!(outcome.result, crate::interact::InteractionResult::Fail);

    // 第二颗放在同一格：第一颗挡着。
    let mut level = end_level();
    level.set(pos, BlockState(blocks::OBSIDIAN));
    assert_eq!(
        use_item(&mut level, &actor, top_hit(pos)).result,
        crate::interact::InteractionResult::Success
    );
    assert_eq!(
        use_item(&mut level, &actor, top_hit(pos)).result,
        crate::interact::InteractionResult::Fail
    );
}

/// 放下水晶以后：末地里报 `DragonRespawnTry`（龙战的 `tryRespawn`），主世界不报；放不下时不报。
#[test]
fn placing_in_the_end_asks_the_fight_to_respawn() {
    let actor = {
        let mut actor = actor_holding(items::END_CRYSTAL);
        actor.position = Vec3::new(20.5, 70.0, 20.5);
        actor
    };
    let pos = BlockPos::new(0, 64, 0);
    let tries = |effects: &[Effect]| {
        effects
            .iter()
            .filter(|effect| matches!(effect, Effect::DragonRespawnTry))
            .count()
    };
    let mut level = end_level();
    level.set(pos, BlockState(blocks::OBSIDIAN));
    assert_eq!(
        tries(&use_item(&mut level, &actor, top_hit(pos)).effects),
        1
    );
    assert_eq!(
        tries(&use_item(&mut level, &actor, top_hit(pos)).effects),
        0,
        "第二颗放不下"
    );
    let mut overworld = TestLevel::new();
    overworld.set(pos, BlockState(blocks::OBSIDIAN));
    let outcome = use_item(&mut overworld, &actor, top_hit(pos));
    assert_eq!(outcome.result, crate::interact::InteractionResult::Success);
    assert_eq!(tries(&outcome.effects), 0);
}

/// 重放柱子时的柱顶水晶：无敌、光束指向给的那一格、显示底座，朝向取自它自己的随机源。
#[test]
fn a_spike_crystal_is_invulnerable_and_beams() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let target = BlockPos::new(0, 128, 0);
    let uid = spawn_spike_crystal(&mut world, Vec3::new(42.5, 89.0, 0.5), Some(target), true);
    let entity = world.entity(uid).expect("生成了");
    let EntityKind::EndCrystal(crystal) = &entity.kind else {
        panic!("是水晶");
    };
    assert!(crystal.invulnerable);
    assert_eq!(crystal.beam_target, Some(target));
    assert!(crystal.show_bottom);
    assert!((0.0..360.0).contains(&entity.y_rot));
    assert_eq!(entity.position, Vec3::new(42.5, 89.0, 0.5));
}

/// 箭射中水晶：水晶炸掉（通知龙战），箭消失；没有击退和 `KILLED_BY_ARROW`。
#[test]
fn an_arrow_destroys_a_crystal() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let crystal = spawn_crystal(&mut world, Vec3::new(6.5, 70.0, 0.5));
    let mut arrow = Entity::arrow(Vec3::new(0.5, 70.5, 0.5));
    arrow.delta = Vec3::new(3.0, 0.0, 0.0);
    let arrow = world.spawn_entity(arrow);
    for _ in 0..4 {
        world.tick_entities();
    }
    assert!(world.entity(crystal).is_none(), "水晶被箭打掉");
    assert!(world.entity(arrow).is_none(), "箭命中后消失");
    let effects = world.drain_effects();
    assert_eq!(destroyed(&effects), vec![crystal]);
    assert_eq!(explosions(&effects).len(), 1);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::KilledByArrow { .. })),
        "水晶不是活体，不触发 KILLED_BY_ARROW"
    );
}

/// 雪球只打 0 点，水晶照样被打掉、爆炸、通知龙战。
#[test]
fn a_snowball_destroys_a_crystal() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let crystal = spawn_crystal(&mut world, Vec3::new(6.5, 70.0, 0.5));
    let mut snowball = Entity::thrown_egg(&crate::entity::thrown_egg::EggShot {
        position: Vec3::new(0.5, 70.5, 0.5),
        direction: Vec3::new(1.0, 0.0, 0.0),
        power: 1.5,
        uncertainty: 0.0,
        projectile: crate::entity::thrown_egg::ThrowableKind::Snowball,
        source_movement: None,
        owner: None,
        owner_uuid: None,
        item: mc_bamboo_protocol::item::ItemStack::new(items::SNOWBALL, 1),
    });
    snowball.delta = Vec3::new(1.5, 0.0, 0.0);
    let snowball = world.spawn_entity(snowball);
    for _ in 0..6 {
        world.tick_entities();
    }
    assert!(world.entity(crystal).is_none(), "水晶被雪球打掉");
    assert!(world.entity(snowball).is_none(), "雪球命中后消失");
    let effects = world.drain_effects();
    assert_eq!(destroyed(&effects), vec![crystal]);
    assert_eq!(explosions(&effects).len(), 1);
}
