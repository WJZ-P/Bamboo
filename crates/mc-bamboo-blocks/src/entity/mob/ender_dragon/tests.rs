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

/// `NoAI` 的龙不飞：扇翅计时钉在 0.5，位置不变；分体还在原点（`aiStep` 在定位分体之前就返回）。
#[test]
fn a_no_ai_dragon_stays_put() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let at = Vec3::new(0.5, 90.0, 0.5);
    let mut dragon = dragon_at(at);
    dragon.with_mob(|_, mob| mob.no_ai = true);
    let uid = world.spawn_entity(dragon);
    for _ in 0..10 {
        world.tick_entities();
    }
    let dragon = world.entity(uid).expect("龙还在");
    assert_eq!(dragon.position, at, "不掉下去也不飞");
    assert_eq!(dragon.tick_count, 10);
    let state = &mob_of(&dragon).dragon;
    assert_eq!(state.phase, HOVERING);
    assert_eq!(state.flap_time, 0.5);
    assert_eq!(state.parts[BODY].position, Vec3::default());
}

/// 没有龙战的龙在盘旋阶段沿内圈路径飞：动起来，分体跟着身体走（身体在龙前后半格）。
#[test]
fn a_holding_dragon_flies_and_carries_its_parts() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let at = Vec3::new(0.5, 100.0, 0.5);
    let mut dragon = dragon_at(at);
    dragon.with_mob(|_, mob| phases::set_phase_quiet(&mut mob.dragon, HOLDING_PATTERN));
    let uid = world.spawn_entity(dragon);
    for _ in 0..40 {
        world.tick_entities();
    }
    let dragon = world.entity(uid).expect("龙还在");
    assert_ne!(dragon.position, at, "飞起来了");
    let state = &mob_of(&dragon).dragon;
    assert_eq!(state.phase, HOLDING_PATTERN);
    assert!(state.nodes.is_some(), "建好了路径点");
    let body = state.parts[BODY].position;
    let offset = body.subtract(dragon.position);
    assert!((offset.x * offset.x + offset.z * offset.z - 0.25).abs() < 1e-6);
    assert_eq!(offset.y, 0.0);
}

/// 分体分派：身体（`hurtServer`）挨玩家 10 点只扣 `10/4 + 1`，头挨 10 点全扣；不是玩家也不是
/// 爆炸的伤害不扣血但返回真；爆炸照扣。
#[test]
fn part_damage_is_quartered_off_the_head() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let uid = world.spawn_entity(dragon_at(Vec3::new(0.5, 90.0, 0.5)));
    let health = |world: &World<'_>| mob_of(&world.entity(uid).expect("龙还在")).health;
    let player = DamageSource::player(1, Vec3::new(0.5, 90.0, 4.5), false);
    assert!(world.hurt_mob(uid, player, 10.0));
    assert_eq!(health(&world), 200.0 - 3.5);
    assert!(world.hurt_mob(uid, DamageSource::environment(DamageKind::Cactus), 50.0));
    assert_eq!(health(&world), 196.5, "不是玩家来源不扣血");
    // 受伤冷却：同一下以内要更大的伤害才再扣差值。
    let head = uid + 1 + HEAD as i32;
    assert!(world.hurt_mob(head, player, 13.5));
    assert_eq!(
        health(&world),
        196.5 - (13.5 - 3.5),
        "头全额，只扣超出上一下的部分"
    );
    assert!(
        !world.hurt_mob(uid + NETWORK_IDS, player, 1.0),
        "第 9 个号不是分体"
    );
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
        ..DragonState::default()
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
    let uuid = world.entity(uid).expect("龙").uuid;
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
            progress: 1.0,
            name: None,
        }]
    );
}

/// 龙战生成的龙：阶段 `HOLDING_PATTERN`，朝向是给的，返回它的 UUID。
#[test]
fn the_fight_spawns_a_holding_dragon() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let fight = FightView {
        dragon_uuid: None,
        alive_crystals: 10,
        previously_killed: false,
    };
    let uuid = spawn_for_fight(
        &mut world,
        Vec3::new(0.0, 128.0, 0.0),
        123.0,
        mc_bamboo_core::BlockPos::new(0, 0, 0),
        fight,
    )
    .expect("生成了");
    let dragon = world
        .level()
        .entities_table()
        .iter_public()
        .find_map(|public| match &public.kind {
            crate::entity::KindPublic::Mob(_) if public.uuid == uuid => Some(public.clone()),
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

#[test]
fn dragon_combust_only_applies_to_player_wind_charges_and_arrows() {
    use crate::entity::{
        ctx::PreciseCtx,
        hooks::{COMBUST, CombustCause, testing},
        wind_charge::{WindChargeShot, WindChargeVariant},
    };
    use mc_bamboo_data::registries::entity_type as types;
    let mut level = end_level();
    let sink = testing::listen(&mut level, COMBUST, true);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    let at = Vec3::new(0.5, 70.0, 0.5);
    let mut dragon = world.prepare_entity(dragon_at(at));
    let mut source = DamageSource::environment(DamageKind::WindCharge);
    for kind in [
        types::TRIDENT,
        types::WIND_CHARGE,
        types::BREEZE_WIND_CHARGE,
    ] {
        let mut projectile = world.prepare_entity(if kind == types::TRIDENT {
            Entity::trident(at)
        } else {
            Entity::wind_charge(&WindChargeShot {
                position: at,
                direction: Vec3::new(0.0, 1.0, 0.0),
                power: 1.0,
                uncertainty: 0.0,
                variant: if kind == types::WIND_CHARGE {
                    WindChargeVariant::Player
                } else {
                    WindChargeVariant::Breeze
                },
                owner: None,
                owner_uuid: None,
            })
        });
        source.direct = Some(projectile.id);
        source.direct_type = Some(kind);
        let mut ctx = PreciseCtx::new(&mut world, dragon.id);
        dragon.with_mob(|me, mob| {
            phases::set_phase_quiet(&mut mob.dragon, phases::SITTING_SCANNING);
            let damage = phases::on_hurt(me, mob, &mut ctx, &source, 3.0);
            assert_eq!(
                damage,
                if kind == types::BREEZE_WIND_CHARGE {
                    3.0
                } else {
                    0.0
                }
            );
        });
        world.finish_dragon_ignition(&mut projectile);
        let mut log = sink.ignitions.lock().unwrap();
        if kind == types::BREEZE_WIND_CHARGE {
            assert!(log.is_empty());
        } else {
            assert_eq!(
                *log,
                [(projectile.id, CombustCause::Dragon, Some(dragon.id), 20)]
            );
        }
        assert!(projectile.remaining_fire_ticks <= 0);
        log.clear();
    }
}

#[test]
fn dragon_combust_can_be_refused_for_a_detached_arrow() {
    use crate::entity::hooks::{COMBUST, CombustCause, testing};
    let mut level = end_level();
    let sink = testing::listen(&mut level, COMBUST, true);
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let mut dragon = dragon_at(Vec3::new(0.5, 70.0, 0.5));
    dragon.with_mob(|_, mob| phases::set_phase_quiet(&mut mob.dragon, phases::SITTING_SCANNING));
    let uid = world.spawn_entity(dragon);
    world.tick_entities();
    let mut arrow = Entity::arrow(Vec3::new(8.5, 71.5, 0.5));
    arrow.delta = Vec3::new(-3.0, 0.0, 0.0);
    let arrow = world.spawn_entity(arrow);
    for _ in 0..4 {
        world.tick_entities();
        if !sink.ignitions.lock().unwrap().is_empty() {
            break;
        }
    }
    assert_eq!(
        *sink.ignitions.lock().unwrap(),
        [(arrow, CombustCause::Dragon, Some(uid), 20)]
    );
    let arrow = world.entity(arrow).unwrap();
    assert!(arrow.delta.x > 0.0);
    assert!(arrow.remaining_fire_ticks <= 0);
    assert_eq!(mob_of(&world.entity(uid).unwrap()).health, 200.0);
}

/// 坐着的龙被箭打中：`AbstractDragonSittingPhase.onHurt` 把箭点着一秒、伤害归零，箭弹开时
/// 带着火（箭正在 tick、不在实体表里，点火由箭自己在 `hurt` 之后落地）。
#[test]
fn a_sitting_dragon_sets_the_arrow_on_fire() {
    let mut level = end_level();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let mut dragon = dragon_at(Vec3::new(0.5, 70.0, 0.5));
    dragon.with_mob(|_, mob| phases::set_phase_quiet(&mut mob.dragon, phases::SITTING_SCANNING));
    let uid = world.spawn_entity(dragon);
    world.tick_entities();
    let mut arrow = Entity::arrow(Vec3::new(8.5, 71.5, 0.5));
    arrow.delta = Vec3::new(-3.0, 0.0, 0.0);
    let arrow = world.spawn_entity(arrow);
    let mut burning = false;
    for _ in 0..4 {
        world.tick_entities();
        let Some(entity) = world.entity(arrow) else {
            break;
        };
        if entity.delta.x > 0.0 {
            burning = entity.remaining_fire_ticks > 0;
            break;
        }
    }
    assert!(burning, "箭弹开时着火");
    let dragon = world.entity(uid).expect("龙还在");
    assert_eq!(mob_of(&dragon).health, 200.0, "坐着时箭不伤龙");
}

/// 死亡经验：龙战里第一条龙 12000，打死过以后（重生出的龙）500：150 刻以后每 5 刻 8%，
/// 第 200 刻再 20%。
#[test]
fn a_respawned_dragon_drops_five_hundred_experience() {
    for (previously_killed, expected) in [(false, 12_000), (true, 500)] {
        let mut level = end_level();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let uuid = spawn_for_fight(
            &mut world,
            Vec3::new(0.5, 150.0, 0.5),
            0.0,
            mc_bamboo_core::BlockPos::new(0, 0, 0),
            FightView {
                dragon_uuid: None,
                alive_crystals: 0,
                previously_killed,
            },
        )
        .expect("生成了");
        let uid = world
            .entity_ids()
            .into_iter()
            .find(|&id| {
                world
                    .entity(id)
                    .is_some_and(|entity| entity.kind.mob().is_some() && entity.uuid == uuid)
            })
            .expect("龙在表里");
        world.with_entity_mut(uid, &mut |entity| {
            entity.with_mob(|_, mob| {
                mob.health = 0.0;
                phases::set_phase_quiet(&mut mob.dragon, phases::DYING);
            });
        });
        for _ in 0..205 {
            world.tick_entities();
        }
        let total: i32 = world
            .entity_ids()
            .into_iter()
            .filter_map(|id| match world.entity(id).map(|entity| entity.kind) {
                Some(EntityKind::ExperienceOrb(orb)) => Some(orb.value * orb.count),
                _ => None,
            })
            .sum();
        assert_eq!(total, expected, "打死过：{previously_killed}");
    }
}
