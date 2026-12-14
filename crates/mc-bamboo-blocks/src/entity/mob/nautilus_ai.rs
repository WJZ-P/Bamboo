//! 鹦鹉螺 / 僵尸鹦鹉螺的大脑：官方 `NautilusAi` / `ZombieNautilusAi` 的传感器表、
//! 活动与行为登记表，以及 `customServerAiStep` 里的活动切换。
//!
//! 选目标照 `findNearestValidAttackTarget`：先找 `ANGRY_AT`（被打时 `setAngerTarget` 记
//! 400 刻），再按攻击冷却一半概率挑水里的 `#nautilus_hostiles`；战斗活动的 `ChargeAttack`
//! 朝目标冲刺，撞上就打一下、击退，然后进冲撞冷却。
//!
//! The brains of vanilla `NautilusAi` / `ZombieNautilusAi`: sensor tables, activity
//! and behaviour registration tables, and the activity switch in
//! `customServerAiStep`. Targets follow `findNearestValidAttackTarget`: `ANGRY_AT` first
//! (set for 400 ticks by `setAngerTarget` when hurt), then, behind the attack cooldown, a
//! coin flip for an in-water `#nautilus_hostiles`. The fight activity's `ChargeAttack`
//! dashes at the target, hits and knocks it back on contact, then enters the charge
//! cooldown.

use mc_bamboo_core::{Aabb, BlockPos, Vec3, mth};
use mc_bamboo_data::{
    registries::{attribute, mob_effect},
    tags::fluid_tags,
};

use super::{
    Mob, MobType,
    brain::{
        Activity, ActivityData, Brain, BrainTemplate, Cx, TemplateCache,
        behavior::{Class, Gate, Kind, MoveToTargetSink, Speed},
        memory::{MemoryStatus, MemoryType, MemoryValue, WalkTarget},
        sensor::{self, SensorKind},
        template_cache,
    },
    nautilus,
};
use crate::entity::{
    Entity, EntityUid, KindPublic,
    ctx::{BlockView, Command, EntityCtx, PlayerView},
};

use MemoryStatus::{Registered, ValueAbsent, ValuePresent};
use MemoryType::{
    AngryAt, AttackTarget, AttackTargetCooldown, BreedTarget, CantReachWalkTargetSince,
    ChargeCooldownTicks, TemptationCooldownTicks, TemptingPlayer, WalkTarget as WalkTargetMemory,
};

/// `NautilusAi.TIME_BETWEEN_NON_PLAYER_ATTACKS`：`UniformInt.of(2400, 3600)`。
const TIME_BETWEEN_NON_PLAYER_ATTACKS: (i32, i32) = (2400, 3600);

/// `setAngerTarget` 的 `ANGRY_AT` 有效期。 / The `ANGRY_AT` lifetime set by `setAngerTarget`.
const ANGER_DURATION: i64 = 400;

/// `ChargeAttack` 的 `timeBetweenAttacks`：冲完记的冲撞冷却。
///
/// `ChargeAttack`'s `timeBetweenAttacks`: the charge cooldown set after a dash.
const CHARGE_COOLDOWN: i32 = 80;

/// `ChargeAttack` 的 `knockbackForce`。
const CHARGE_KNOCKBACK_FORCE: f32 = 2.0;

/// `ChargeAttack` 的 `maxChargeDistance`：离起点这么远就不再冲。
///
/// `ChargeAttack`'s `maxChargeDistance`: the dash ends this far from its start.
const MAX_CHARGE_DISTANCE: f64 = 12.0;

/// `ChargeAttack` 的 `maxTargetDetectionDistance`：目标离这么远就不再冲。
///
/// `ChargeAttack`'s `maxTargetDetectionDistance`: the dash ends once the target is this far.
const MAX_TARGET_DETECTION_DISTANCE: f64 = 11.0;

/// `NautilusAi` / `ZombieNautilusAi` 共用的传感器顺序。
///
/// The shared sensor order of `NautilusAi` and `ZombieNautilusAi`.
const SENSORS: &[SensorKind] = &[
    SensorKind::NearestLivingEntities,
    SensorKind::NearestAdult,
    SensorKind::NearestPlayers,
    SensorKind::HurtBy,
    SensorKind::NautilusTemptations,
];

/// 诱惑速度：鹦鹉螺 1.3，僵尸鹦鹉螺 0.9；停步距离成年 3.5、幼年 2.5。
///
/// Temptation speed: 1.3 for nautiluses, 0.9 for zombie nautiluses; the stop
/// distance is 3.5 for adults and 2.5 for babies.
fn temptation_speed(kind: MobType) -> Speed {
    Speed::Fixed(if kind == MobType::ZombieNautilus {
        0.9
    } else {
        1.3
    })
}

/// `Brain.provider(memories, sensors, activities)`：两种各建一次模板。
///
/// `Brain.provider(memories, sensors, activities)`: one cached template per kind.
pub(in crate::entity::mob) fn brain(kind: MobType) -> Brain {
    static NAUTILUS: TemplateCache = template_cache();
    static ZOMBIE: TemplateCache = template_cache();
    let cache = if kind == MobType::ZombieNautilus {
        &ZOMBIE
    } else {
        &NAUTILUS
    };
    // `Brain.provider(List.of(ANGRY_AT, ATTACK_TARGET_COOLDOWN), sensors, ..)`：两条记忆先登记。
    // `Brain.provider(List.of(ANGRY_AT, ATTACK_TARGET_COOLDOWN), sensors, ..)` registers the
    // two memories first.
    Brain::cached(cache, || {
        BrainTemplate::new_with_memories(
            SENSORS,
            &[AngryAt, AttackTargetCooldown],
            vec![
                core_activity(kind),
                idle_activity(kind),
                fight_activity(kind),
            ],
        )
    })
}

/// `initCoreActivity`：鹦鹉螺多一个 `AnimalPanic(1.6)`，僵尸版没有。
///
/// `initCoreActivity`: the nautilus adds `AnimalPanic(1.6)`; the zombie version
/// does not.
fn core_activity(kind: MobType) -> ActivityData {
    let mut behaviors = Vec::new();
    if kind == MobType::Nautilus {
        behaviors.push(Kind::AnimalPanic {
            speed: 1.6,
            environmental: false,
            armadillo: false,
            camel: false,
        });
    }
    behaviors.extend([
        Kind::LookAtTargetSink { min: 45, max: 90 },
        Kind::MoveToTargetSink(MoveToTargetSink::new(false)),
        Kind::CountDownCooldown(TemptationCooldownTicks),
        Kind::CountDownCooldown(ChargeCooldownTicks),
        Kind::CountDownCooldown(MemoryType::AttackTargetCooldown),
    ]);
    ActivityData::sequential(Activity::Core, 0, behaviors)
}

/// `initIdleActivity`：鹦鹉螺多一项 `AnimalMakeLove(NAUTILUS, 0.4, 2)`，优先级从 1 起。
///
/// `initIdleActivity`: the nautilus adds `AnimalMakeLove(NAUTILUS, 0.4, 2)`, with
/// priorities starting at 1.
fn idle_activity(kind: MobType) -> ActivityData {
    let mut rows: Vec<(i32, Kind)> = Vec::new();
    let mut priority = 1;
    if kind == MobType::Nautilus {
        rows.push((
            priority,
            Kind::MakeLove {
                partner: MobType::Nautilus,
                speed: 0.4,
                close_enough: 2,
                spawn_child_at: 0,
            },
        ));
        priority += 1;
    }
    rows.push((
        priority,
        Kind::FollowTemptation {
            speed: temptation_speed(kind),
            close_adult: 3.5,
            close_baby: 2.5,
            look_in_eyes: false,
        },
    ));
    priority += 1;
    rows.push((priority, Kind::Nautilus(Behavior::StartAttacking)));
    priority += 1;
    rows.push((
        priority,
        Kind::Gate(Box::new(Gate::ordered_try_all(
            vec![(WalkTargetMemory, ValueAbsent)],
            vec![
                (Kind::Nautilus(Behavior::SwimStroll { speed: 1.0 }), 2),
                (
                    Kind::Nautilus(Behavior::WalkTargetFromLook {
                        speed: Speed::Fixed(1.0),
                        close_enough: 3,
                    }),
                    3,
                ),
            ],
        ))),
    ));
    ActivityData::with_priorities(Activity::Idle, rows)
}

/// `initFightActivity`：`ChargeAttack(80, ATTACK_TARGET_CONDITIONS, speed, 2, 12, 11, dash)`
/// 加四条进入条件；鹦鹉螺冲刺速度 0.6，僵尸鹦鹉螺 0.5。
///
/// `initFightActivity`: `ChargeAttack(80, ATTACK_TARGET_CONDITIONS, speed, 2, 12, 11, dash)`
/// plus four entry conditions; the dash speed is 0.6 for nautiluses, 0.5 for zombie ones.
fn fight_activity(kind: MobType) -> ActivityData {
    let zombie = kind == MobType::ZombieNautilus;
    ActivityData::with_priorities(
        Activity::Fight,
        vec![(
            0,
            Kind::Nautilus(Behavior::ChargeAttack(Box::new(Charge {
                speed: if zombie { 0.5 } else { 0.6 },
                sound: if zombie {
                    "minecraft:entity.zombie_nautilus.dash"
                } else {
                    "minecraft:entity.nautilus.dash"
                },
                velocity: Vec3::default(),
                start: Vec3::default(),
            }))),
        )],
    )
    .when(vec![
        (AttackTarget, ValuePresent),
        (TemptingPlayer, ValueAbsent),
        (BreedTarget, ValueAbsent),
        (ChargeCooldownTicks, ValueAbsent),
    ])
}

/// `Node` 的官方类名，对拍用。`ChargeAttack` 是官方类名；其余一次性行为按 `OneShot`。
///
/// The official class names for oracle dumps. `ChargeAttack` keeps its own name;
/// other one-shots are `OneShot`.
fn behavior_name(behavior: &Behavior) -> &'static str {
    match behavior {
        Behavior::ChargeAttack(_) => "ChargeAttack",
        _ => "OneShot",
    }
}

/// `Behavior` 的运行时类别：冲撞是 `Behavior(80,80)`，其余是一次性触发。
///
/// Runtime class of each behaviour: `ChargeAttack` is `Behavior(80, 80)`, the rest
/// are one-shots.
fn behavior_class(behavior: &Behavior) -> Class {
    match behavior {
        // `Behavior(map)` 缺省的 60 刻。 / The default 60 ticks of `Behavior(map)`.
        Behavior::ChargeAttack(_) => Class::Timed { min: 60, max: 60 },
        _ => Class::OneShot,
    }
}

/// 鹦鹉螺自己的一次性行为。
///
/// Nautilus-specific one-shot behaviours.
#[derive(Debug, Clone, PartialEq)]
pub enum Behavior {
    /// `ChargeAttack`：朝攻击目标冲刺、撞上就打。
    ///
    /// `ChargeAttack`: dash at the attack target and hit it on contact.
    ChargeAttack(Box<Charge>),
    /// `StartAttacking.create(TargetFinder)`：挑一个水里的敌对目标。
    ///
    /// `StartAttacking.create(TargetFinder)`: pick a hostile target in water.
    StartAttacking,
    /// `RandomStroll.swim(1)`：水里的随机游泳漫步。
    ///
    /// `RandomStroll.swim(1)`: a random swim stroll in water.
    SwimStroll { speed: f32 },
    /// `SetWalkTargetFromLookTarget.create(1, 3)`。
    WalkTargetFromLook { speed: Speed, close_enough: i32 },
}

impl Behavior {
    pub(super) fn name(&self) -> &'static str {
        behavior_name(self)
    }

    pub(super) fn class(&self) -> Class {
        behavior_class(self)
    }

    pub(super) fn required(&self) -> &'static [(MemoryType, MemoryStatus)] {
        match self {
            // `ChargeAttack` 构造器只要求这两条；另外两条是活动的进入条件。
            // The `ChargeAttack` constructor requires these two; the other two gate the
            // activity.
            Self::ChargeAttack(_) => &[
                (ChargeCooldownTicks, ValueAbsent),
                (AttackTarget, ValuePresent),
            ],
            Self::SwimStroll { .. } => &[(WalkTargetMemory, ValueAbsent)],
            // `SetWalkTargetFromLookTarget`：`absent(WALK_TARGET)`、`present(LOOK_TARGET)`。同一个
            // `TRY_ALL` 门里前面的 `RandomStroll.swim` 设了走路目标，这一条就不再改。
            // `SetWalkTargetFromLookTarget`: `absent(WALK_TARGET)`, `present(LOOK_TARGET)`. When
            // `RandomStroll.swim` earlier in the same `TRY_ALL` gate set a walk target, this
            // one leaves it alone.
            Self::WalkTargetFromLook { .. } => &[
                (WalkTargetMemory, ValueAbsent),
                (MemoryType::LookTarget, ValuePresent),
            ],
            Self::StartAttacking => &[
                (AttackTarget, ValueAbsent),
                (CantReachWalkTargetSince, Registered),
            ],
        }
    }

    pub(super) fn extra_start(&mut self, cx: &mut Cx) -> bool {
        match self {
            Self::ChargeAttack(_) => cx.memories.has(AttackTarget),
            _ => true,
        }
    }

    pub(super) fn start(&mut self, cx: &mut Cx) {
        if let Self::ChargeAttack(charge) = self {
            charge_start(charge, cx);
        }
    }

    pub(super) fn can_still_use(&mut self, cx: &mut Cx) -> bool {
        match self {
            Self::ChargeAttack(charge) => charge_can_still_use(charge, cx),
            _ => true,
        }
    }

    pub(super) fn tick(&mut self, cx: &mut Cx) {
        if let Self::ChargeAttack(charge) = self {
            charge_tick(charge, cx);
        }
    }

    pub(super) fn stop(&mut self, cx: &mut Cx) {
        if let Self::ChargeAttack(_) = self {
            charge_stop(cx);
        }
    }

    pub(super) fn trigger(&mut self, cx: &mut Cx) -> bool {
        match self {
            Self::ChargeAttack(_) => false,
            Self::StartAttacking => start_attacking(cx),
            Self::SwimStroll { speed } => swim_stroll(cx, *speed),
            Self::WalkTargetFromLook {
                speed,
                close_enough,
            } => walk_target_from_look(cx, *speed, *close_enough),
        }
    }
}

/// `RandomStroll.swim(speed)`：照官方先在水里找一个能游的点，没有就不设走路目标。
///
/// `RandomStroll.swim(speed)`: find a swimmable spot in water; leave the walk
/// target alone when there is none.
fn swim_stroll(cx: &mut Cx, speed: f32) -> bool {
    if !cx.me.in_water {
        return false;
    }
    // `RandomStroll.swim` 走 `getTargetSwimPos` 的分档搜索，不是一次 `(10, 7)`。
    // `RandomStroll.swim` goes through the tiered `getTargetSwimPos`, not one `(10, 7)` draw.
    let pos = super::frog::target_swim_pos(cx);
    cx.memories.set_or_erase(
        WalkTargetMemory,
        pos.map(|pos| MemoryValue::Walk(WalkTarget::to_point(pos, speed, 0))),
    );
    true
}

/// `SetWalkTargetFromLookTarget`：照着看向的那个位置设走路目标。
///
/// `SetWalkTargetFromLookTarget`: set the walk target to the looked-at position.
fn walk_target_from_look(cx: &mut Cx, speed: Speed, close_enough: i32) -> bool {
    let Some(target) = cx.memories.look_target() else {
        return false;
    };
    cx.memories.set(
        WalkTargetMemory,
        MemoryValue::Walk(WalkTarget {
            target,
            speed: speed.value(cx.me.in_water),
            close_enough,
        }),
    );
    true
}

/// `StartAttacking.create(NautilusAi::findNearestValidAttackTarget)`：找到目标、`canAttack`
/// 过了才记 `ATTACK_TARGET`，并清掉 `CANT_REACH_WALK_TARGET_SINCE`。
///
/// `StartAttacking.create(NautilusAi::findNearestValidAttackTarget)`: record the
/// `ATTACK_TARGET` once a target is found and passes `canAttack`, and erase
/// `CANT_REACH_WALK_TARGET_SINCE`.
fn start_attacking(cx: &mut Cx) -> bool {
    let Some(target) = nearest_valid_attack_target(cx) else {
        return false;
    };
    if super::goals::attack_candidate(cx.me, cx.mob, &*cx.ctx, target).is_none() {
        return false;
    }
    cx.memories.set(AttackTarget, MemoryValue::Entity(target));
    cx.memories.erase(CantReachWalkTargetSince);
    true
}

/// `NautilusAi.findNearestValidAttackTarget`：繁殖中、不在水里、幼年、驯服的都不找；
/// `ANGRY_AT` 的那个还在水里、打得到就是它；否则有 `ATTACK_TARGET_COOLDOWN` 就不找，没有就
/// 用世界随机源记一次 2400–3600 刻的冷却，再 `nextFloat() < 0.5` 放弃，剩下的一半从可见
/// 活体里挑最近的水里的 `#nautilus_hostiles`。
///
/// `NautilusAi.findNearestValidAttackTarget`: nothing while breeding, out of water, baby or
/// tame; the `ANGRY_AT` entity when it is in water and attackable; otherwise nothing behind
/// `ATTACK_TARGET_COOLDOWN`, else draw a 2400–3600 tick cooldown from the level random, give
/// up on `nextFloat() < 0.5`, and for the other half pick the nearest visible in-water
/// `#nautilus_hostiles`.
fn nearest_valid_attack_target(cx: &mut Cx) -> Option<EntityUid> {
    if cx.memories.has(BreedTarget) || !cx.me.in_water || cx.mob.is_baby() || cx.mob.tame.is_tame()
    {
        return None;
    }
    if let Some(uuid) = cx.memories.uuid(AngryAt)
        && let Some(uid) = super::piglin_ai::living_by_uuid(&*cx.ctx, uuid)
        && target_in_water(&*cx.ctx, uid)
        && super::piglin_ai::is_entity_attackable(cx.me, cx.mob, cx.memories, &*cx.ctx, uid, false)
    {
        return Some(uid);
    }
    if cx.memories.has(AttackTargetCooldown) {
        return None;
    }
    let view = cx.ctx.blocks();
    let (min, max) = TIME_BETWEEN_NON_PLAYER_ATTACKS;
    let cooldown = view.level_random_int(max - min + 1) + min;
    cx.memories
        .set(AttackTargetCooldown, MemoryValue::Int(cooldown));
    if view.level_random_float() < 0.5 {
        return None;
    }
    // `NearestVisibleLivingEntities.findClosest(isHostileTarget)`：先过滤再测可见。
    // `NearestVisibleLivingEntities.findClosest(isHostileTarget)`: filter, then visibility.
    let list = match cx.memories.get(MemoryType::NearestVisibleLivingEntities) {
        Some(MemoryValue::Visible(visible)) => std::sync::Arc::clone(&visible.entities),
        _ => return None,
    };
    list.iter().copied().find(|&uid| {
        sensor::living(cx, uid).is_some_and(|view| {
            view.mob_type
                .is_some_and(|kind| kind.in_entity_tag("minecraft:nautilus_hostiles"))
        }) && target_in_water(&*cx.ctx, uid)
            && sensor::visible_contains(cx, uid)
    })
}

/// 目标的 `isInWater()`：生物读公开状态，玩家按碰撞箱里的水算。
///
/// The target's `isInWater()`: mobs from their public state, players from the water in
/// their box.
fn target_in_water(ctx: &dyn EntityCtx, uid: EntityUid) -> bool {
    if let Some(player) = ctx.blocks().player_by_uid(uid) {
        return player_in_water(ctx.blocks(), &player);
    }
    ctx.other(uid)
        .is_some_and(|other| matches!(other.kind, KindPublic::Mob(mob) if mob.in_water))
}

/// 玩家的 `wasTouchingWater`：碰撞箱缩 0.001 后，里面有水面高过脚底的水格。
///
/// A player's `wasTouchingWater`: a water cell inside the box deflated by 0.001 whose
/// surface is above the feet.
fn player_in_water(view: &dyn BlockView, player: &PlayerView) -> bool {
    let half = f64::from(player.width) / 2.0;
    let feet = player.position;
    let bounds = Aabb::new(
        feet.x - half,
        feet.y,
        feet.z - half,
        feet.x + half,
        feet.y + f64::from(player.height),
        feet.z + half,
    )
    .deflated(0.001);
    for x in mth::floor(bounds.min_x)..mth::ceil(bounds.max_x) {
        for y in mth::floor(bounds.min_y)..mth::ceil(bounds.max_y) {
            for z in mth::floor(bounds.min_z)..mth::ceil(bounds.max_z) {
                let pos = BlockPos::new(x, y, z);
                let fluid = view.fluid_state(pos);
                if fluid.is_tagged(fluid_tags::WATER)
                    && f64::from(y) + f64::from(view.fluid_height(fluid, pos)) >= bounds.min_y
                {
                    return true;
                }
            }
        }
    }
    false
}

/// `NautilusAi.setAngerTarget`：受伤后，打它的活物打得到（不看视线）就清
/// `CANT_REACH_WALK_TARGET_SINCE`、记 400 刻的 `ANGRY_AT`。
///
/// `NautilusAi.setAngerTarget`: after a landed hit, when the living attacker is attackable
/// (ignoring line of sight), erase `CANT_REACH_WALK_TARGET_SINCE` and remember it in
/// `ANGRY_AT` for 400 ticks.
pub(super) fn set_anger_target(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    attacker: EntityUid,
    source: &super::DamageSource,
) {
    let Some(mut brain) = mob.brain.take() else {
        return;
    };
    if let Some(uuid) = super::piglin_ai::attacker_uuid_if_attackable(
        me,
        mob,
        &brain.memories,
        &*ctx,
        attacker,
        source,
    ) {
        brain.memories.erase(CantReachWalkTargetSince);
        brain
            .memories
            .set_with_ttl(AngryAt, MemoryValue::Uuid(uuid), ANGER_DURATION);
    }
    mob.brain = Some(brain);
}

/// `ChargeAttack` 的状态：构造参数里会变的两项，加上冲刺速度向量和起点。
///
/// `ChargeAttack`'s state: the per-kind constructor arguments plus the charge velocity and
/// start position.
#[derive(Debug, Clone, PartialEq)]
pub struct Charge {
    speed: f32,
    sound: &'static str,
    velocity: Vec3,
    start: Vec3,
}

/// `ChargeAttack.start`：记起点，速度向量是朝目标的单位向量乘 `speed`；此刻还能继续就放
/// 冲刺声。
///
/// `ChargeAttack.start`: remember the start, aim the velocity at the target scaled by
/// `speed`, and play the dash sound when the charge can go on.
fn charge_start(charge: &mut Charge, cx: &mut Cx) {
    charge.start = cx.me.position;
    let Some(target) = cx
        .memories
        .entity(AttackTarget)
        .and_then(|uid| sensor::living(cx, uid))
    else {
        return;
    };
    charge.velocity = target
        .position
        .subtract(cx.me.position)
        .normalize()
        .scale(f64::from(charge.speed));
    if charge_can_still_use(charge, cx) {
        super::living::play_sound(cx.me, cx.mob, charge.sound, 1.0, 1.0);
    }
}

/// `ChargeAttack.canStillUse`：有攻击目标、没驯服、离起点不到 12 格、目标不到 11 格、
/// 看得见、没有冲撞冷却。
///
/// `ChargeAttack.canStillUse`: an attack target, not tame, under 12 blocks from the start,
/// the target under 11 blocks away and in sight, and no charge cooldown.
fn charge_can_still_use(charge: &Charge, cx: &mut Cx) -> bool {
    let Some(target) = cx
        .memories
        .entity(AttackTarget)
        .and_then(|uid| sensor::living(cx, uid))
    else {
        return false;
    };
    if cx.mob.tame.is_tame() {
        return false;
    }
    if cx.me.position.subtract(charge.start).length_sqr()
        >= MAX_CHARGE_DISTANCE * MAX_CHARGE_DISTANCE
    {
        return false;
    }
    if target.position.subtract(cx.me.position).length_sqr()
        >= MAX_TARGET_DETECTION_DISTANCE * MAX_TARGET_DETECTION_DISTANCE
    {
        return false;
    }
    let eye = target
        .position
        .add(Vec3::new(0.0, f64::from(target.eye_height), 0.0));
    if !super::living::has_line_of_sight(cx.me, cx.mob, cx.ctx.blocks(), target.uid, eye) {
        return false;
    }
    !cx.memories.has(ChargeCooldownTicks)
}

/// `ChargeAttack.tick`：转向目标、速度设成冲刺向量，碰撞箱里第一个过得了
/// `ATTACK_TARGET_CONDITIONS` 的活体（不是自己的乘客）挨一下、被击退，然后 `stop`。
///
/// `ChargeAttack.tick`: face the target, set the velocity to the charge vector, and hit
/// and knock back the first living entity in the box that passes
/// `ATTACK_TARGET_CONDITIONS` (unless it is a passenger), then `stop`.
fn charge_tick(charge: &Charge, cx: &mut Cx) {
    let Some(uid) = cx.memories.entity(AttackTarget) else {
        return;
    };
    if let Some(target) = super::goals::attack_candidate(cx.me, cx.mob, &*cx.ctx, uid) {
        super::living::look_at(cx.me, cx.mob, target, 360.0);
    }
    cx.me.delta = charge.velocity;
    let Some(hit) = charged_entity(cx) else {
        return;
    };
    if cx.me.passengers.contains(&hit.uid) {
        return;
    }
    let amount = cx.mob.attributes.value(attribute::ATTACK_DAMAGE) as f32;
    let source = charge_source(cx);
    deal_damage(cx, &hit, source, amount);
    deal_knockback(charge, cx, &hit);
    charge_stop(cx);
}

/// `ChargeAttack.stop`：记 80 刻冲撞冷却，清掉攻击目标。
///
/// `ChargeAttack.stop`: set the 80 tick charge cooldown and forget the attack target.
fn charge_stop(cx: &mut Cx) {
    cx.memories
        .set(ChargeCooldownTicks, MemoryValue::Int(CHARGE_COOLDOWN));
    cx.memories.erase(AttackTarget);
}

/// `ATTACK_TARGET_CONDITIONS`：`forCombat()` 加选择器——关了生物破坏时不撞盔甲架，碰撞箱在
/// 世界边界内——再要求看得见。
///
/// `ATTACK_TARGET_CONDITIONS`: `forCombat()` plus the selector — no armour stands without
/// mob griefing, the box inside the world border — and line of sight.
fn charge_targetable(cx: &mut Cx, view: &sensor::LivingView) -> bool {
    if view.uid == cx.me.id || !view.alive || view.spectator {
        return false;
    }
    let blocks = cx.ctx.blocks();
    if !blocks.block_game_rules().mob_griefing && view.mob_type == Some(MobType::ArmorStand) {
        return false;
    }
    if !blocks
        .world_border()
        .is_within_bounds_aabb(view.bounding_box)
    {
        return false;
    }
    if super::goals::attack_candidate(cx.me, cx.mob, &*cx.ctx, view.uid).is_none() {
        return false;
    }
    let eye = view
        .position
        .add(Vec3::new(0.0, f64::from(view.eye_height), 0.0));
    super::living::has_line_of_sight(cx.me, cx.mob, cx.ctx.blocks(), view.uid, eye)
}

/// `level.getEntities(LivingEntity, getBoundingBox(), chargeTargeting, list, 1)` 的第一个。
///
/// The first of `level.getEntities(LivingEntity, getBoundingBox(), chargeTargeting, list, 1)`.
fn charged_entity(cx: &mut Cx) -> Option<sensor::LivingView> {
    let area = cx.me.bounding_box();
    let mut touching: Vec<EntityUid> = Vec::new();
    cx.ctx.for_each_other_in(area, &mut |other| {
        if matches!(other.kind, KindPublic::Mob(_)) {
            touching.push(other.uid);
        }
    });
    cx.ctx.blocks().for_each_player(&mut |player| {
        touching.push(player.uid);
    });
    touching.into_iter().find_map(|uid| {
        let view = sensor::living(cx, uid)?;
        (view.bounding_box.intersects(area) && charge_targetable(cx, &view)).then_some(view)
    })
}

/// `damageSources().mobAttack(nautilus)`。
fn charge_source(cx: &Cx) -> super::DamageSource {
    let mut source =
        super::DamageSource::environment(super::DamageKind::MobAttack).with_non_player_cause(true);
    source.attacker = Some(cx.me.id);
    source.direct = Some(cx.me.id);
    source.attacker_uuid = Some(cx.me.uuid);
    source.attacker_type = Some(cx.mob.mob_type.entity_type());
    source.position = Some(cx.me.position);
    if cx.mob.tame.is_tame() {
        source.owner_credit = cx.mob.tame.owner;
    }
    source
}

/// `dealDamageToTarget`：`hurtServer` 受理了就跑 `doPostAttackEffects`。精确驱动当场打；
/// 并行驱动缓冲成命令，命中后效果在落地时补跑。
///
/// `dealDamageToTarget`: run `doPostAttackEffects` when `hurtServer` accepts the hit. The
/// precise driver hurts at once; the parallel driver buffers a command and runs the
/// post-attack effects when it lands.
fn deal_damage(
    cx: &mut Cx,
    target: &sensor::LivingView,
    mut source: super::DamageSource,
    amount: f32,
) {
    use crate::entity::post_attack::Victim;
    source.post_attack = super::PostAttack::OnHurt;
    let landed_now = if target.player {
        let attacker = {
            let mut whole = cx.me.clone();
            whole.kind = crate::entity::EntityKind::Mob(Box::new(cx.mob.clone()));
            whole.split().public
        };
        cx.ctx
            .hurt_player(target.uid, source, amount, cx.me, &attacker)
            .then_some(Victim::Player(target.uid))
    } else {
        (cx.ctx.hurt_mob_now(target.uid, source, amount, None, cx.me) == Some(true))
            .then_some(Victim::Mob(target.uid))
    };
    if let Some(victim) = landed_now {
        crate::entity::post_attack::after_held_hit(cx.me, cx.mob, cx.ctx, victim, &source);
    }
}

/// `dealKnockBack`：力道是 `clamp(speed × 移速, 0.2, 2) + 0.25 × (迅捷级 − 缓慢级)` 乘
/// `knockbackForce`，再交给 `causeExtraKnockback`（按自己的朝向击退目标，自己水平速度乘 0.6）。
///
/// `dealKnockBack`: `clamp(speed × movement speed, 0.2, 2) + 0.25 × (speed level − slowness
/// level)` times `knockbackForce`, handed to `causeExtraKnockback` (knock the target along
/// the facing, scale the own horizontal speed by 0.6).
fn deal_knockback(charge: &Charge, cx: &mut Cx, target: &sensor::LivingView) {
    let level_of = |effect| {
        cx.mob
            .effects
            .amplifier(effect)
            .map_or(0, |amplifier| amplifier + 1)
    };
    let boost = 0.25_f32 * (level_of(mob_effect::SPEED) - level_of(mob_effect::SLOWNESS)) as f32;
    let movement = cx.mob.attributes.value(attribute::MOVEMENT_SPEED) as f32;
    let strength =
        (mth::clamp_f32(charge.speed * movement, 0.2, 2.0) + boost) * CHARGE_KNOCKBACK_FORCE;
    if strength <= 0.0 {
        return;
    }
    let angle = f64::from(cx.me.y_rot * 0.017_453_292_f32);
    cx.ctx.emit(
        Command::ExtraKnockback {
            target: target.uid,
            player: target.player,
            strength: f64::from(strength),
            dx: f64::from(mth::sin(angle)),
            dz: -f64::from(mth::cos(angle)),
        },
        cx.me,
    );
    cx.me.delta.x *= 0.6;
    cx.me.delta.z *= 0.6;
}

/// `customServerAiStep`：先跑大脑，再 `updateActivity`，最后 `checkRestriction`。
///
/// `customServerAiStep`: tick the brain, update the activity, then check the home
/// restriction.
pub(in crate::entity::mob) fn custom_server_ai_step(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
) {
    if let Some(mut brain) = mob.brain.take() {
        let gap = ctx.throttle_plan().decision_gap;
        brain.tick_by(me, mob, ctx, gap);
        brain.set_active_activity_to_first_valid(&[Activity::Fight, Activity::Idle]);
        mob.brain = Some(brain);
    }
    nautilus::check_restriction(me, mob);
}

/// `NautilusAi.initMemories`：从世界随机源抽一次 2400..3600 的攻击冷却。
///
/// `NautilusAi.initMemories`: draw the 2400..3600 attack cooldown from the level
/// random source.
pub fn init_memories(mob: &mut Mob, random: &dyn crate::random::RandomSource) {
    let cooldown = 2400 + random.next_int(1201);
    if let Some(brain) = mob.brain.as_mut() {
        brain
            .memories
            .set(MemoryType::AttackTargetCooldown, MemoryValue::Int(cooldown));
    }
}

/// `Nautilus.getBreedOffspring`：幼崽继承主人的驯服状态。
///
/// `Nautilus.getBreedOffspring`: a baby inherits its parent's owner and tame flag.
pub fn inherit_tame(parent: &Mob, child: &mut Mob) {
    if parent.tame.is_tame() {
        child.tame.owner = parent.tame.owner;
        crate::entity::mob::tame::set_tame(child, true, true);
    }
}

/// `ZombieNautilus.finalizeSpawn` 在 `super` 之前：按当前世界 `zombie_nautilus_variant` 表的
/// 生成条件选变种（原版只有 `#spawns_coral_variant_zombie_nautilus` 里是 `warm`），取世界
/// 随机源；没有候选时保持缺省。
///
/// The part of `ZombieNautilus.finalizeSpawn` before `super`: the variant from the spawn
/// conditions of the bound world's `zombie_nautilus_variant` table (vanilla: `warm` only in
/// `#spawns_coral_variant_zombie_nautilus`) on the level random, kept at the default without
/// candidates.
pub fn finalize_variant(
    mob: &mut Mob,
    spawn: &dyn mc_bamboo_data::variant::SpawnContext,
    random: &dyn crate::random::RandomSource,
) {
    if let Some(variant) =
        mc_bamboo_data::variant::select_to_spawn(nautilus::VARIANT_REGISTRY, spawn, |bound| {
            random.next_int(bound)
        })
    {
        mob.nautilus.variant = variant;
    }
}

/// 玩家骑乘时的朝向：`getRiddenRotation` 把俯仰减半、水平朝向直接跟着玩家。
///
/// The ridden rotation: `getRiddenRotation` halves the pitch and follows the
/// player's yaw directly.
pub fn ridden_rotation(me: &mut Entity, mob: &mut Mob, yaw: f32, pitch: f32) {
    let wrapped = mc_bamboo_core::mth::wrap_degrees(yaw - me.y_rot);
    let y_rot = me.y_rot + wrapped * 0.5;
    mob.x_rot = pitch * 0.5;
    me.y_rot = y_rot;
    mob.y_head_rot = y_rot;
    mob.y_body_rot = y_rot;
    mob.y_rot_o = y_rot;
}

/// `getRiddenInput`：前后输入变成竖直速度、左右输入是横向速度。
///
/// `getRiddenInput`: forward input becomes vertical speed, strafing the horizontal.
pub fn ridden_input(xxa: f32, zza: f32, pitch: f32) -> Vec3 {
    let radians = pitch * 0.017_453_292;
    let mut forward = mc_bamboo_core::mth::cos(f64::from(radians)) as f32;
    let mut vertical = -mc_bamboo_core::mth::sin(f64::from(radians)) as f32;
    if zza < 0.0 {
        forward *= -0.5;
        vertical *= -0.5;
    }
    Vec3::new(f64::from(xxa), f64::from(vertical), f64::from(forward))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 两种大脑的结构表：传感器、核心活动、闲逛优先级与战斗进入条件。
    ///
    /// Structure tables of both brains: sensors, core activity, idle priorities and
    /// fight entry conditions.
    #[test]
    fn brain_tables_match_the_vanilla_registration() {
        for kind in [MobType::Nautilus, MobType::ZombieNautilus] {
            let brain = brain(kind);
            let sensors = brain.sensor_table();
            assert_eq!(sensors.len(), 5);
            assert_eq!(sensors[0].0, "NearestLivingEntitySensor");
            assert_eq!(sensors[4].0, "TemptingSensor");
            let table = brain.behavior_table();
            assert!(table.iter().any(|(_, _, name)| name == "ChargeAttack"));
            assert!(
                table.iter().any(|(_, _, name)| name == "AnimalMakeLove")
                    == (kind == MobType::Nautilus)
            );
            let requirements = brain.requirement_table();
            assert!(
                requirements
                    .iter()
                    .any(|(activity, rows)| *activity == "fight" && rows.len() == 4)
            );
            assert_eq!(brain.active_names(), vec!["core", "idle"]);
        }
    }

    /// 一池水：鹦鹉螺在 (0.5, 64, 0.5)，河豚贴着它。
    ///
    /// A pool of water: the nautilus at (0.5, 64, 0.5) and a pufferfish touching it.
    fn pool() -> crate::testing::TestLevel {
        use crate::BlockState;
        let mut level = crate::testing::TestLevel::new();
        for x in -6..=6 {
            for y in 60..=68 {
                for z in -6..=6 {
                    level.set(
                        BlockPos::new(x, y, z),
                        BlockState(mc_bamboo_data::blocks::WATER),
                    );
                }
            }
        }
        level
    }

    const NAUTILUS: EntityUid = 900;

    /// 跑一次 `customServerAiStep`，返回之后的大脑记忆。
    ///
    /// Run one `customServerAiStep` and return the memories afterwards.
    fn step(me: &mut Entity, mob: &mut Mob, world: &mut crate::World) {
        let mut ctx = crate::entity::ctx::PreciseCtx::new(world, me.id);
        custom_server_ai_step(me, mob, &mut ctx);
    }

    /// 有攻击目标、没冷却：第一刻切进战斗，第二刻 `ChargeAttack` 启动、放冲刺声；碰撞箱里贴着的
    /// 河豚挨一下（3 点 `mobAttack`），之后记 80 刻冲撞冷却、清掉攻击目标。
    ///
    /// With an attack target and no cooldown, the first tick switches to fight and the
    /// second starts `ChargeAttack` with the dash sound; the pufferfish touching the box takes
    /// a 3 point `mobAttack`, then the 80 tick charge cooldown is set and the target erased.
    #[test]
    fn a_charge_hits_the_touching_target_and_cools_down() {
        use crate::{BlockTicks, World};
        let mut level = pool();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let mut fish = Entity::by_mob_type(MobType::Pufferfish, Vec3::new(0.9, 64.0, 0.5));
        fish.in_water = true;
        let fish = world.spawn_entity(fish);
        let health_before = world
            .entity(fish)
            .and_then(|entity| entity.kind.mob().map(|mob| mob.health))
            .expect("the pufferfish is a mob");
        let mut me = Entity::by_mob_type(MobType::Nautilus, Vec3::new(0.5, 64.0, 0.5));
        me.id = NAUTILUS;
        me.in_water = true;
        let mut sounds = Vec::new();
        let memories = me
            .with_mob(|me, mob| {
                let brain = mob.brain.as_mut().expect("nautilus brain");
                brain.memories.set(AttackTarget, MemoryValue::Entity(fish));
                for _ in 0..2 {
                    step(me, mob, &mut world);
                }
                for event in mob.events.drain(..) {
                    if let super::super::MobEvent::Sound { sound, .. } = event {
                        sounds.push(sound);
                    }
                }
                mob.brain.as_ref().expect("nautilus brain").memories.clone()
            })
            .expect("a nautilus is a mob");
        assert!(sounds.contains(&"minecraft:entity.nautilus.dash"));
        assert!(memories.has(ChargeCooldownTicks));
        assert!(!memories.has(AttackTarget));
        let health_after = world
            .entity(fish)
            .and_then(|entity| entity.kind.mob().map(|mob| mob.health))
            .expect("the pufferfish is a mob");
        assert_eq!(health_before - health_after, 3.0);
    }

    /// 被玩家打了：`setAngerTarget` 记 `ANGRY_AT`；玩家在水里时下一刻 `StartAttacking` 把他
    /// 记成攻击目标（不取冷却随机数）。没有愤怒对象时，第一次找目标就用世界随机源记
    /// 2400–3600 刻的 `ATTACK_TARGET_COOLDOWN`。
    ///
    /// Hit by a player: `setAngerTarget` records `ANGRY_AT`, and with the player in water the
    /// next tick's `StartAttacking` makes him the attack target (no cooldown draw). Without
    /// an anger target the first search draws a 2400–3600 tick `ATTACK_TARGET_COOLDOWN`
    /// from the level random.
    #[test]
    fn anger_from_a_hit_picks_the_player_in_water() {
        use crate::{BlockTicks, World, entity::mob::throttle::test_player};
        const PLAYER: EntityUid = 7;
        let uuid = [9; 16];
        let mut level = pool();
        let mut player = test_player(PLAYER, Vec3::new(3.5, 63.0, 0.5));
        player.uuid = Some(uuid);
        level.players.push(player);
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let mut me = Entity::by_mob_type(MobType::Nautilus, Vec3::new(0.5, 64.0, 0.5));
        me.id = NAUTILUS;
        me.in_water = true;
        let (calm, angry) = me
            .with_mob(|me, mob| {
                let mut calm = mob.clone();
                step(me, &mut calm, &mut world);
                let mut source =
                    super::super::DamageSource::environment(super::super::DamageKind::PlayerAttack);
                source.attacker = Some(PLAYER);
                source.attacker_is_player = true;
                source.attacker_uuid = Some(uuid);
                let mut ctx = crate::entity::ctx::PreciseCtx::new(&mut world, me.id);
                set_anger_target(me, mob, &mut ctx, PLAYER, &source);
                assert_eq!(
                    mob.brain.as_ref().expect("brain").memories.uuid(AngryAt),
                    Some(uuid)
                );
                step(me, mob, &mut world);
                (
                    calm.brain.expect("brain").memories,
                    mob.brain.as_ref().expect("brain").memories.clone(),
                )
            })
            .expect("a nautilus is a mob");
        let cooldown = calm
            .int(AttackTargetCooldown)
            .expect("a cooldown was drawn");
        assert!((2399..=3600).contains(&cooldown), "{cooldown}");
        assert_eq!(angry.entity(AttackTarget), Some(PLAYER));
        assert!(!angry.has(AttackTargetCooldown));
    }

    /// 只有未驯服、成年的鹦鹉螺才找河豚；变种按群系标签选。
    ///
    /// Only untamed adult nautiluses look for pufferfish; the variant follows the
    /// biome tag.
    #[test]
    fn variant_and_tame_inheritance() {
        let mut parent = Mob::new(MobType::Nautilus);
        crate::entity::mob::tame::set_tame(&mut parent, true, false);
        parent.tame.owner = Some([7; 16]);
        let mut child = Mob::new(MobType::Nautilus);
        inherit_tame(&parent, &mut child);
        assert!(child.tame.is_tame());
        assert_eq!(child.tame.owner, Some([7; 16]));
        let mut zombie = Mob::new(MobType::ZombieNautilus);
        assert_eq!(zombie.nautilus.variant, nautilus::default_variant());
        let random = crate::random::LegacyRandom::new(3);
        let expected = crate::random::LegacyRandom::new(3);
        let warm_ocean = super::super::spawn::FixedSpawnContext::biome(
            mc_bamboo_data::registries::biome::WARM_OCEAN,
        );
        finalize_variant(&mut zombie, &warm_ocean, &random);
        // 唯一的最高优先级候选也取一次 `nextInt(1)`。
        // A single best candidate still draws `nextInt(1)`.
        let _ = expected.next_int(1);
        assert_eq!(random.seed(), expected.seed());
        assert_eq!(
            nautilus::variant_key(zombie.nautilus.variant),
            "minecraft:warm"
        );
    }
}
