//! 占位末影龙：不动、不掉血、连占 9 个网络编号、存档三个键、`/kill` 报给龙战、龙战生成的龙。

use mc_bamboo_core::Vec3;
use mc_bamboo_data::dimension::END;
use mc_bamboo_nbt::Tag;

use super::*;
use crate::{
    BlockTicks,
    entity::mob::{DamageKind, DamageSource},
    level::Effect,
    testing::TestLevel,
};

fn end_level() -> TestLevel {
    let mut level = TestLevel::new();
    level.dimension = &END;
    level
}

fn dragon_at(position: Vec3) -> Entity {
    Entity::by_mob_type(MobType::EnderDragon, position)
}

fn mob_of(entity: &Entity) -> &Mob {
    match &entity.kind {
        EntityKind::Mob(mob) => mob,
        _ => panic!("不是生物"),
    }
}

/// 活着的龙悬在半空不动（没有重力和 AI），只数刻。
#[test]
fn a_living_dragon_stays_put() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let at = Vec3::new(0.5, 90.0, 0.5);
    let uid = world.spawn_entity(dragon_at(at));
    for _ in 0..10 {
        world.tick_entities();
    }
    let dragon = world.entity(uid).expect("龙还在");
    assert_eq!(dragon.position, at, "不掉下去也不飞");
    assert_eq!(dragon.tick_count, 10);
    assert_eq!(mob_of(&dragon).dragon.phase, HOVERING);
}

/// 占位的龙不受伤：玩家打、爆炸、`genericKill` 都不掉血。
#[test]
fn the_placeholder_takes_no_damage() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let uid = world.spawn_entity(dragon_at(Vec3::new(0.5, 90.0, 0.5)));
    let player = DamageSource::player(1, Vec3::new(0.5, 90.0, 4.5), false);
    assert!(!world.hurt_mob(uid, player, 10.0));
    assert!(!world.hurt_mob(
        uid,
        DamageSource::environment(DamageKind::GenericKill),
        f32::MAX
    ));
    let dragon = world.entity(uid).expect("龙还在");
    assert_eq!(mob_of(&dragon).health, 200.0);
}

/// 一条龙连取 9 个网络编号：后面的实体从龙的编号加 9 开始。
#[test]
fn a_dragon_takes_nine_network_ids() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let dragon = world.spawn_entity(dragon_at(Vec3::new(0.5, 90.0, 0.5)));
    let cow = world.spawn_entity(Entity::cow(Vec3::new(8.5, 90.0, 0.5)));
    let after = world.spawn_entity(Entity::cow(Vec3::new(9.5, 90.0, 0.5)));
    assert_eq!(cow, dragon + NETWORK_IDS);
    assert_eq!(after, cow + 1, "别的实体照旧一个号");
}

fn saved(dragon: &DragonState) -> Tag {
    let mut entity = dragon_at(Vec3::new(1.5, 70.0, -2.5));
    if let EntityKind::Mob(mob) = &mut entity.kind {
        mob.dragon = dragon.clone();
    }
    entity.id = 5;
    crate::archive::entity::write_entity(&entity.split()).expect("写得出来")
}

fn reread(tag: &Tag) -> DragonState {
    let row = crate::archive::read_entity(tag, 0)
        .expect("读得出来")
        .expect("是实体");
    mob_of(&row.into_entity()).dragon.clone()
}

fn with_key(tag: &Tag, key: &str, value: Option<Tag>) -> Tag {
    let Tag::Compound(entries) = tag else {
        panic!("不是复合标签");
    };
    let mut entries: Vec<(String, Tag)> = entries
        .iter()
        .filter(|(name, _)| name != key)
        .cloned()
        .collect();
    if let Some(value) = value {
        entries.push((key.to_owned(), value));
    }
    Tag::Compound(entries)
}

/// 存档写 `DragonPhase`、`DragonDeathTime`、`sitting_damage_received` 并读回；越界的阶段当
/// `HOLDING_PATTERN`，没有阶段键时保持构造时的 `HOVERING`。
#[test]
fn save_round_trip() {
    let state = DragonState {
        phase: HOLDING_PATTERN,
        death_time: 7,
        sitting_damage_received: 1.5,
    };
    let tag = saved(&state);
    let field = |key: &str| match &tag {
        Tag::Compound(entries) => entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone()),
        _ => None,
    };
    assert_eq!(
        field("id"),
        Some(Tag::String("minecraft:ender_dragon".into()))
    );
    assert_eq!(field("DragonPhase"), Some(Tag::Int(0)));
    assert_eq!(field("DragonDeathTime"), Some(Tag::Int(7)));
    assert_eq!(field("sitting_damage_received"), Some(Tag::Float(1.5)));
    assert_eq!(reread(&tag), state);

    let odd = with_key(&tag, "DragonPhase", Some(Tag::Int(42)));
    assert_eq!(
        reread(&odd).phase,
        HOLDING_PATTERN,
        "越界当 HOLDING_PATTERN"
    );
    let sitting = with_key(&tag, "DragonPhase", Some(Tag::Byte(6)));
    assert_eq!(reread(&sitting).phase, 6, "数值类型都认");
    let missing = with_key(&tag, "DragonPhase", None);
    assert_eq!(reread(&missing).phase, HOVERING, "没有就留构造时的阶段");
}

/// `/kill`：直接移除，报 `EnderDragonKilled`（满血进度 1），不留尸体、不走死亡。
#[test]
fn kill_removes_and_reports_to_the_fight() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let uid = world.spawn_entity(dragon_at(Vec3::new(0.5, 90.0, 0.5)));
    let uuid = mob_of(&world.entity(uid).expect("龙")).uuid;
    kill(&mut world, uid);
    assert!(world.entity(uid).is_none(), "移除了");
    let reports: Vec<Effect> = world
        .drain_effects()
        .into_iter()
        .filter(|effect| matches!(effect, Effect::EnderDragonKilled { .. }))
        .collect();
    assert_eq!(
        reports,
        vec![Effect::EnderDragonKilled {
            uuid,
            progress: 1.0
        }]
    );
}

/// 龙战生成的龙：阶段 `HOLDING_PATTERN`，朝向是给的，返回它的 UUID。
#[test]
fn the_fight_spawns_a_holding_dragon() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let uuid = spawn_for_fight(&mut world, Vec3::new(0.0, 128.0, 0.0), 123.0).expect("生成了");
    let dragon = world
        .level()
        .entities_table()
        .iter_public()
        .find_map(|public| match &public.kind {
            crate::entity::KindPublic::Mob(mob) if mob.uuid == uuid => Some(public.clone()),
            _ => None,
        })
        .expect("龙在表里");
    assert_eq!(dragon.position, Vec3::new(0.0, 128.0, 0.0));
    assert_eq!(dragon.yaw, 123.0);
    let crate::entity::KindPublic::Mob(mob) = &dragon.kind else {
        unreachable!();
    };
    assert_eq!(mob.dragon_phase, HOLDING_PATTERN);
}
