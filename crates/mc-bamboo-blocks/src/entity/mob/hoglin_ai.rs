//! 疣猪兽和僵尸疣猪兽的大脑：官方 `HoglinAi`、`Zoglin` 的活动表、`HoglinSpecificSensor`，
//! 以及两者用到的声明式行为（`BecomePassiveIfMemoryPresent`、`SetWalkTargetAwayFrom`、
//! `StartAttacking`、`SetWalkTargetFromAttackTargetIfTargetOutOfReach`、`MeleeAttack`、
//! `StopAttackingIfTargetInvalid`、`EraseMemoryIf`）。疣猪兽打中 / 挨打之后改同伴大脑的那几步
//! （`broadcastAttackTarget` / `broadcastRetreat`）走 [`Command::HoglinAlly`]。
//!
//! The hoglin and zoglin brains: vanilla `HoglinAi`'s and `Zoglin`'s activity tables, the
//! `HoglinSpecificSensor`, and the declarative behaviours both use. The steps that change
//! other hoglins' brains after a hit (`broadcastAttackTarget` / `broadcastRetreat`) go
//! through [`Command::HoglinAlly`].

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::tags::block_tags;

use super::{
    Mob, MobType,
    brain::{
        Activity, ActivityData, Brain, BrainTemplate, Cx, TemplateCache,
        behavior::{BodyPredicate, Class, Gate, Kind, MoveToTargetSink, Speed},
        current_position,
        memory::{MemoryStatus, MemoryType, MemoryValue, PositionTracker, WalkTarget},
        sensor::{self, LivingView, SensorKind},
        template_cache,
    },
    goals, hoglin, living,
};
use crate::{
    entity::{
        Entity, EntityUid,
        ctx::{Command, EntityCtx},
    },
    world::World,
};

use MemoryStatus::{Registered, ValueAbsent, ValuePresent};
use MemoryType::{
    AttackCoolingDown, AttackTarget, AvoidTarget, BreedTarget, CantReachWalkTargetSince,
    LookTarget, NearestRepellent, NearestVisibleAdultHoglins, NearestVisibleAdultPiglin,
    NearestVisibleAttackablePlayer, NearestVisibleLivingEntities, Pacified,
    VisibleAdultHoglinCount, VisibleAdultPiglinCount, WalkTarget as WalkTargetMemory,
};

/// `Hoglin.BRAIN_PROVIDER` 的传感器顺序。
const HOGLIN_SENSORS: &[SensorKind] = &[
    SensorKind::NearestLivingEntities,
    SensorKind::NearestPlayers,
    SensorKind::NearestAdult,
    SensorKind::HoglinSpecific,
];

/// `Zoglin.BRAIN_PROVIDER` 的传感器顺序。
const ZOGLIN_SENSORS: &[SensorKind] = &[
    SensorKind::NearestLivingEntities,
    SensorKind::NearestPlayers,
];

/// `HoglinAi.REPELLENT_PACIFY_TIME`。
const REPELLENT_PACIFY_TIME: i64 = 200;

/// `HoglinAi.RETREAT_DURATION`：`TimeUtil.rangeOfSeconds(5, 20)`，即 100..=400 刻。
const RETREAT_DURATION: (i32, i32) = (100, 400);

/// `setAttackTarget` 的记忆时长。
const ATTACK_TARGET_EXPIRY: i64 = 200;

/// `StopAttackingIfTargetInvalid.TIMEOUT_TO_GET_WITHIN_ATTACK_RANGE`。
const TIMEOUT_TO_GET_WITHIN_ATTACK_RANGE: i64 = 200;

/// `Hoglin.BRAIN_PROVIDER`：缓存一份模板。
///
/// `Hoglin.BRAIN_PROVIDER`, with one cached template.
pub(in crate::entity::mob) fn hoglin_brain() -> Brain {
    static TEMPLATE: TemplateCache = template_cache();
    Brain::cached(&TEMPLATE, || {
        BrainTemplate::new(
            HOGLIN_SENSORS,
            vec![
                core_activity(),
                hoglin_idle_activity(),
                hoglin_fight_activity(),
                hoglin_retreat_activity(),
            ],
        )
    })
}

/// `Zoglin.BRAIN_PROVIDER`：缓存一份模板。
///
/// `Zoglin.BRAIN_PROVIDER`, with one cached template.
pub(in crate::entity::mob) fn zoglin_brain() -> Brain {
    static TEMPLATE: TemplateCache = template_cache();
    Brain::cached(&TEMPLATE, || {
        BrainTemplate::new(
            ZOGLIN_SENSORS,
            vec![
                core_activity(),
                zoglin_idle_activity(),
                zoglin_fight_activity(),
            ],
        )
    })
}

/// `initCoreActivity`（两者相同）：`LookAtTargetSink(45, 90)` + `MoveToTargetSink`。
fn core_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Core,
        0,
        vec![
            Kind::LookAtTargetSink { min: 45, max: 90 },
            Kind::MoveToTargetSink(MoveToTargetSink::new(false)),
        ],
    )
}

/// `createIdleMovementBehaviors`：`RunOne` 里随机漫步、看哪走哪各 2、发呆 1。
/// 官方每个活动各建一份。
///
/// `createIdleMovementBehaviors`: a `RunOne` of stroll and walk-to-look (2 each) and do
/// nothing (1). Vanilla builds one per activity.
fn idle_movement() -> Kind {
    Kind::Gate(Box::new(Gate::run_one(
        Vec::new(),
        vec![
            (
                Kind::RandomStroll {
                    speed: 0.4,
                    horizontal: 10,
                    vertical: 7,
                },
                2,
            ),
            (
                Kind::WalkTargetFromLook {
                    speed: Speed::Fixed(0.4),
                    close_enough: 3,
                },
                2,
            ),
            (Kind::DoNothing { min: 30, max: 60 }, 1),
        ],
    )))
}

/// `SetEntityLookTargetSometimes.create(8.0F, UniformInt.of(30, 60))`。
fn look_sometimes() -> Kind {
    Kind::LookAtEntitySometimes {
        max_dist: 8.0,
        min_interval: 30,
        max_interval: 60,
        ticks_until_next_start: 0,
    }
}

/// `new AnimalMakeLove(EntityTypes.HOGLIN, 0.6F, 2)`。
fn make_love() -> Kind {
    Kind::MakeLove {
        partner: MobType::Hoglin,
        speed: 0.6,
        close_enough: 2,
        spawn_child_at: 0,
    }
}

/// `HoglinAi.initIdleActivity`：优先级从 10 起。
fn hoglin_idle_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Idle,
        10,
        vec![
            Kind::Hoglin(Behavior::BecomePassive),
            make_love(),
            Kind::Hoglin(Behavior::AwayFrom(AwayFrom::REPELLENT)),
            Kind::Hoglin(Behavior::StartAttacking { zoglin: false }),
            Kind::trigger_if(
                BodyPredicate::IsAdult,
                Kind::Hoglin(Behavior::AwayFrom(AwayFrom::PIGLIN)),
            ),
            look_sometimes(),
            Kind::BabyFollowAdult {
                min: 5,
                max: 16,
                speed: Speed::Fixed(0.6),
            },
            idle_movement(),
        ],
    )
}

/// `HoglinAi.initFightActivity`：进入要 `ATTACK_TARGET`，退出清掉它。
fn hoglin_fight_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Fight,
        10,
        vec![
            Kind::Hoglin(Behavior::BecomePassive),
            make_love(),
            Kind::Hoglin(Behavior::WalkToAttackTarget),
            Kind::trigger_if(
                BodyPredicate::IsAdult,
                Kind::Hoglin(Behavior::Melee { cooldown: 40 }),
            ),
            Kind::trigger_if(
                BodyPredicate::IsBaby,
                Kind::Hoglin(Behavior::Melee { cooldown: 15 }),
            ),
            Kind::Hoglin(Behavior::StopAttacking),
            Kind::Hoglin(Behavior::EraseAttackTargetIfBreeding),
        ],
    )
    .when(vec![(AttackTarget, ValuePresent)])
    .erasing(vec![AttackTarget])
}

/// `HoglinAi.initRetreatActivity`：`Activity.AVOID`，进入要 `AVOID_TARGET`，退出清掉它。
fn hoglin_retreat_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Avoid,
        10,
        vec![
            Kind::Hoglin(Behavior::AwayFrom(AwayFrom::AVOID_TARGET)),
            idle_movement(),
            look_sometimes(),
            Kind::Hoglin(Behavior::EraseAvoidTargetIfCalm),
        ],
    )
    .when(vec![(AvoidTarget, ValuePresent)])
    .erasing(vec![AvoidTarget])
}

/// `Zoglin.initIdleActivity`。
fn zoglin_idle_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Idle,
        10,
        vec![
            Kind::Hoglin(Behavior::StartAttacking { zoglin: true }),
            look_sometimes(),
            idle_movement(),
        ],
    )
}

/// `Zoglin.initFightActivity`。
fn zoglin_fight_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Fight,
        10,
        vec![
            Kind::Hoglin(Behavior::WalkToAttackTarget),
            Kind::trigger_if(
                BodyPredicate::IsAdult,
                Kind::Hoglin(Behavior::Melee { cooldown: 40 }),
            ),
            Kind::trigger_if(
                BodyPredicate::IsBaby,
                Kind::Hoglin(Behavior::Melee { cooldown: 15 }),
            ),
            Kind::Hoglin(Behavior::StopAttacking),
        ],
    )
    .when(vec![(AttackTarget, ValuePresent)])
    .erasing(vec![AttackTarget])
}

/// `SetWalkTargetAwayFrom.pos / entity(memory, speed, desiredDistance, hasTarget)` 的参数。
///
/// The parameters of `SetWalkTargetAwayFrom.pos / entity`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AwayFrom {
    memory: MemoryType,
    speed: f32,
    distance: i32,
    /// `hasTarget`：为真时已有走路目标也照样试。
    check_existing: bool,
}

impl AwayFrom {
    /// `SetWalkTargetAwayFrom.pos(NEAREST_REPELLENT, 1.0F, 8, true)`。
    const REPELLENT: Self = Self {
        memory: NearestRepellent,
        speed: 1.0,
        distance: 8,
        check_existing: true,
    };
    /// `SetWalkTargetAwayFrom.entity(NEAREST_VISIBLE_ADULT_PIGLIN, 0.4F, 8, false)`。
    const PIGLIN: Self = Self {
        memory: NearestVisibleAdultPiglin,
        speed: 0.4,
        distance: 8,
        check_existing: false,
    };
    /// `SetWalkTargetAwayFrom.entity(AVOID_TARGET, 1.3F, 15, false)`。
    const AVOID_TARGET: Self = Self {
        memory: AvoidTarget,
        speed: 1.3,
        distance: 15,
        check_existing: false,
    };
}

/// 疣猪兽 / 僵尸疣猪兽用到的一次性行为（全是声明式 `OneShot`）。
///
/// The one-shot behaviours the hoglin and zoglin use (all declarative `OneShot`s).
#[derive(Debug, Clone, PartialEq)]
pub enum Behavior {
    /// `BecomePassiveIfMemoryPresent.create(NEAREST_REPELLENT, 200)`。
    BecomePassive,
    /// `SetWalkTargetAwayFrom`。
    AwayFrom(AwayFrom),
    /// `StartAttacking.create(findNearestValidAttackTarget)`：疣猪兽读
    /// `NEAREST_VISIBLE_ATTACKABLE_PLAYER`，僵尸疣猪兽找最近的非僵尸疣猪兽 / 非苦力怕。
    StartAttacking { zoglin: bool },
    /// `SetWalkTargetFromAttackTargetIfTargetOutOfReach.create(1.0F)`。
    WalkToAttackTarget,
    /// `MeleeAttack.create(cooldown)`。
    Melee { cooldown: i64 },
    /// `StopAttackingIfTargetInvalid.create()`。
    StopAttacking,
    /// `EraseMemoryIf.create(HoglinAi::isBreeding, ATTACK_TARGET)`。
    EraseAttackTargetIfBreeding,
    /// `EraseMemoryIf.create(HoglinAi::wantsToStopFleeing, AVOID_TARGET)`。
    EraseAvoidTargetIfCalm,
}

const BECOME_PASSIVE: &[(MemoryType, MemoryStatus)] = &[
    (AttackTarget, Registered),
    (Pacified, ValueAbsent),
    (NearestRepellent, ValuePresent),
];
const AWAY_FROM_REPELLENT: &[(MemoryType, MemoryStatus)] = &[
    (WalkTargetMemory, Registered),
    (NearestRepellent, ValuePresent),
];
const AWAY_FROM_PIGLIN: &[(MemoryType, MemoryStatus)] = &[
    (WalkTargetMemory, Registered),
    (NearestVisibleAdultPiglin, ValuePresent),
];
const AWAY_FROM_AVOID_TARGET: &[(MemoryType, MemoryStatus)] =
    &[(WalkTargetMemory, Registered), (AvoidTarget, ValuePresent)];
const START_ATTACKING: &[(MemoryType, MemoryStatus)] = &[
    (AttackTarget, ValueAbsent),
    (CantReachWalkTargetSince, Registered),
];
const WALK_TO_ATTACK_TARGET: &[(MemoryType, MemoryStatus)] = &[
    (WalkTargetMemory, Registered),
    (LookTarget, Registered),
    (AttackTarget, ValuePresent),
    (NearestVisibleLivingEntities, Registered),
];
const MELEE: &[(MemoryType, MemoryStatus)] = &[
    (LookTarget, Registered),
    (AttackTarget, ValuePresent),
    (AttackCoolingDown, ValueAbsent),
    (NearestVisibleLivingEntities, ValuePresent),
];
const STOP_ATTACKING: &[(MemoryType, MemoryStatus)] = &[
    (AttackTarget, ValuePresent),
    (CantReachWalkTargetSince, Registered),
];
const ERASE_ATTACK_TARGET: &[(MemoryType, MemoryStatus)] = &[(AttackTarget, ValuePresent)];
const ERASE_AVOID_TARGET: &[(MemoryType, MemoryStatus)] = &[(AvoidTarget, ValuePresent)];

impl Behavior {
    pub(super) fn name(&self) -> &'static str {
        // 都是 `BehaviorBuilder.create` 造的匿名 `OneShot`，对拍按父类记。
        // All are anonymous `OneShot`s from `BehaviorBuilder.create`, dumped as the parent.
        "OneShot"
    }

    pub(super) fn class(&self) -> Class {
        Class::OneShot
    }

    pub(super) fn required(&self) -> &'static [(MemoryType, MemoryStatus)] {
        match self {
            Self::BecomePassive => BECOME_PASSIVE,
            Self::AwayFrom(away) => match away.memory {
                NearestRepellent => AWAY_FROM_REPELLENT,
                NearestVisibleAdultPiglin => AWAY_FROM_PIGLIN,
                _ => AWAY_FROM_AVOID_TARGET,
            },
            Self::StartAttacking { .. } => START_ATTACKING,
            Self::WalkToAttackTarget => WALK_TO_ATTACK_TARGET,
            Self::Melee { .. } => MELEE,
            Self::StopAttacking => STOP_ATTACKING,
            Self::EraseAttackTargetIfBreeding => ERASE_ATTACK_TARGET,
            Self::EraseAvoidTargetIfCalm => ERASE_AVOID_TARGET,
        }
    }

    pub(super) fn trigger(&mut self, cx: &mut Cx) -> bool {
        match self {
            Self::BecomePassive => {
                cx.memories
                    .set_with_ttl(Pacified, MemoryValue::Bool(true), REPELLENT_PACIFY_TIME);
                cx.memories.erase(AttackTarget);
                true
            }
            Self::AwayFrom(away) => walk_away_from(cx, *away),
            Self::StartAttacking { zoglin } => start_attacking(cx, *zoglin),
            Self::WalkToAttackTarget => walk_to_attack_target(cx),
            Self::Melee { cooldown } => melee_attack(cx, *cooldown),
            Self::StopAttacking => stop_attacking(cx),
            Self::EraseAttackTargetIfBreeding => {
                if cx.memories.has(BreedTarget) {
                    cx.memories.erase(AttackTarget);
                    true
                } else {
                    false
                }
            }
            Self::EraseAvoidTargetIfCalm => {
                if wants_to_stop_fleeing(cx.mob, &*cx.memories) {
                    cx.memories.erase(AvoidTarget);
                    true
                } else {
                    false
                }
            }
        }
    }
}

/// `SetWalkTargetAwayFrom` 的 `trigger`：已有走路目标且 `hasTarget` 为假就不动；离威胁不到
/// `desiredDistance` 才跑；已有同速的目标朝着离开威胁的方向就保留；否则最多试 10 次
/// `LandRandomPos.getPosAway(mob, 16, 7, threat)`。
///
/// `SetWalkTargetAwayFrom`'s trigger: keep still if a walk target exists and `hasTarget`
/// is false; act only within `desiredDistance` of the threat; keep a same-speed walk target
/// that already leads away; otherwise try `LandRandomPos.getPosAway(mob, 16, 7, threat)` up
/// to 10 times.
fn walk_away_from(cx: &mut Cx, away: AwayFrom) -> bool {
    let walk = cx.memories.walk_target();
    if walk.is_some() && !away.check_existing {
        return false;
    }
    let threat = if away.memory == NearestRepellent {
        // `Vec3.atBottomCenterOf(BlockPos)`。
        let Some(pos) = cx.memories.block_pos(NearestRepellent) else {
            return false;
        };
        Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        )
    } else {
        let Some(uid) = cx.memories.entity(away.memory) else {
            return false;
        };
        let Some(view) = sensor::living(cx, uid) else {
            return false;
        };
        view.position
    };
    let position = cx.me.position;
    let limit = f64::from(away.distance);
    if position.distance_to_sqr(threat) >= limit * limit {
        return false;
    }
    if let Some(existing) = walk
        && existing.speed == away.speed
        && let Some(target) = current_position(cx, existing.target)
    {
        let to_walk = target.subtract(position);
        let to_threat = threat.subtract(position);
        if to_walk.x * to_threat.x + to_walk.y * to_threat.y + to_walk.z * to_threat.z < 0.0 {
            return false;
        }
    }
    for _ in 0..10 {
        if let Some(point) =
            goals::land_random_pos_away(cx.me, cx.mob, cx.ctx.blocks(), 16, 7, threat)
        {
            cx.memories.set(
                WalkTargetMemory,
                MemoryValue::Walk(WalkTarget::to_point(point, away.speed, 0)),
            );
            break;
        }
    }
    true
}

/// `LivingEntity.canAttack(target)`。
fn can_attack(cx: &Cx, view: &LivingView) -> bool {
    can_attack_view(&*cx.ctx, view)
}

/// `StartAttacking`：按 `TargetFinder` 找目标，`canAttack` 通过就设 `ATTACK_TARGET`、
/// 清掉 `CANT_REACH_WALK_TARGET_SINCE`。
///
/// `StartAttacking`: find a target, and if `canAttack` passes set `ATTACK_TARGET` and erase
/// `CANT_REACH_WALK_TARGET_SINCE`.
fn start_attacking(cx: &mut Cx, zoglin: bool) -> bool {
    let target = if zoglin {
        // `Zoglin.findNearestValidAttackTarget`：可见活体里最近的、不是僵尸疣猪兽 / 苦力怕、
        // 且 `Sensor.isEntityAttackable` 的那个。
        // `Zoglin.findNearestValidAttackTarget`: the nearest visible entity that is no
        // zoglin or creeper and passes `Sensor.isEntityAttackable`.
        let peaceful = cx.ctx.blocks().difficulty() == 0;
        sensor::find_closest_visible(cx, &mut |view| {
            !matches!(view.mob_type, Some(MobType::Zoglin | MobType::Creeper))
                && !(view.player && peaceful)
                && view.alive
                && !view.spectator
                && !view.creative
                && !view.invulnerable
        })
    } else {
        // `HoglinAi.findNearestValidAttackTarget`：安抚中或在繁殖时不找。
        // `HoglinAi.findNearestValidAttackTarget`: nothing while pacified or breeding.
        if cx.memories.has(Pacified) || cx.memories.has(BreedTarget) {
            return false;
        }
        cx.memories.entity(NearestVisibleAttackablePlayer)
    };
    let Some(target) = target else {
        return false;
    };
    let Some(view) = sensor::living(cx, target) else {
        return false;
    };
    if !can_attack(cx, &view) {
        return false;
    }
    cx.memories.set(AttackTarget, MemoryValue::Entity(target));
    cx.memories.erase(CantReachWalkTargetSince);
    true
}

/// `BehaviorUtils.isWithinAttackRange(mob, target, 1)`：空手（或拿着用不了的远程武器）时
/// 就是 `Mob.isWithinMeleeAttackRange`。
///
/// `BehaviorUtils.isWithinAttackRange(mob, target, 1)`: without a usable projectile weapon
/// it is `Mob.isWithinMeleeAttackRange`.
fn within_attack_range(cx: &Cx, target: EntityUid) -> bool {
    goals::target_view(&*cx.ctx, target)
        .is_some_and(|(view, _)| goals::within_melee_range(cx.me, cx.mob, view, &*cx.ctx))
}

/// `SetWalkTargetFromAttackTargetIfTargetOutOfReach`：目标看得见且够得着就清走路目标，
/// 否则朝它看、朝它走（速度 1.0）。
///
/// `SetWalkTargetFromAttackTargetIfTargetOutOfReach`: when the target is visible and in
/// reach, clear the walk target; otherwise look at it and walk to it (speed 1.0).
fn walk_to_attack_target(cx: &mut Cx) -> bool {
    let Some(target) = cx.memories.entity(AttackTarget) else {
        return true;
    };
    let reachable = cx.memories.has(NearestVisibleLivingEntities)
        && sensor::visible_contains(cx, target)
        && within_attack_range(cx, target);
    if reachable {
        cx.memories.erase(WalkTargetMemory);
    } else {
        cx.memories.set(
            LookTarget,
            MemoryValue::Look(PositionTracker::Entity {
                uid: target,
                track_eye: true,
                target_eye: false,
            }),
        );
        cx.memories.set(
            WalkTargetMemory,
            MemoryValue::Walk(WalkTarget::to_entity(target, 1.0, 0)),
        );
    }
    true
}

/// `MeleeAttack`：够得着、看得见时看着它、`doHurtTarget`，记 `ATTACK_COOLING_DOWN`。
///
/// `MeleeAttack`: in reach and visible, look at it, `doHurtTarget`, and set
/// `ATTACK_COOLING_DOWN`.
fn melee_attack(cx: &mut Cx, cooldown: i64) -> bool {
    let Some(target) = cx.memories.entity(AttackTarget) else {
        return false;
    };
    if !within_attack_range(cx, target) || !sensor::visible_contains(cx, target) {
        return false;
    }
    cx.memories.set(
        LookTarget,
        MemoryValue::Look(PositionTracker::Entity {
            uid: target,
            track_eye: true,
            target_eye: false,
        }),
    );
    crate::entity::mob::swing::attack(cx.me.tick_count, cx.mob);
    do_hurt_target(cx, target);
    cx.memories
        .set_with_ttl(AttackCoolingDown, MemoryValue::Bool(true), cooldown);
    true
}

/// `StopAttackingIfTargetInvalid.create()`：不能打了、追了 200 刻还够不着、死了就清掉。
///
/// `StopAttackingIfTargetInvalid.create()`: erase the target once it can no longer be
/// attacked, has been unreachable for 200 ticks, or is dead.
fn stop_attacking(cx: &mut Cx) -> bool {
    let Some(target) = cx.memories.entity(AttackTarget) else {
        return true;
    };
    let tired = cx
        .memories
        .long(CantReachWalkTargetSince)
        .is_some_and(|since| cx.time - since > TIMEOUT_TO_GET_WITHIN_ATTACK_RANGE);
    let keep = sensor::living(cx, target).is_some_and(|view| can_attack(cx, &view) && view.alive)
        && !tired;
    if !keep {
        cx.memories.erase(AttackTarget);
    }
    true
}

/// `Hoglin.doHurtTarget` / `Zoglin.doHurtTarget`：动画、事件 4、攻击音效，疣猪兽再
/// `HoglinAi.onHitTarget`，然后 `HoglinBase.hurtAndThrowTarget`（伤害量在这里抽，打中和
/// 顶飞交给 [`Command::HoglinHit`]）。
///
/// `Hoglin.doHurtTarget` / `Zoglin.doHurtTarget`: the animation, event 4 and the attack
/// sound; hoglins then run `HoglinAi.onHitTarget`; finally
/// `HoglinBase.hurtAndThrowTarget` (the damage is rolled here, the hit and throw go
/// through [`Command::HoglinHit`]).
fn do_hurt_target(cx: &mut Cx, target: EntityUid) {
    use mc_bamboo_data::registries::attribute;
    let Some(view) = sensor::living(cx, target) else {
        return;
    };
    cx.mob.hoglin.attack_animation = hoglin::ATTACK_ANIMATION_DURATION;
    cx.mob
        .events
        .push(super::MobEvent::EntityEvent { event: 4 });
    let sound = if cx.mob.mob_type == MobType::Zoglin {
        "minecraft:entity.zoglin.attack"
    } else {
        "minecraft:entity.hoglin.attack"
    };
    living::make_sound(cx.me, cx.mob, sound);
    if cx.mob.mob_type == MobType::Hoglin {
        on_hit_target(cx, &view);
    }
    // `HoglinBase.hurtAndThrowTarget`：成年且 `(int) f > 0` 时伤害是
    // `f / 2 + level.random.nextInt((int) f)`，否则就是 `f`。
    // `HoglinBase.hurtAndThrowTarget`: for adults with `(int) f > 0` the damage is
    // `f / 2 + level.random.nextInt((int) f)`, otherwise `f`.
    let attack = cx.mob.attributes.value(attribute::ATTACK_DAMAGE) as f32;
    let baby = cx.mob.is_baby();
    let amount = if !baby && attack as i32 > 0 {
        attack / 2.0 + cx.level_next_int(attack as i32) as f32
    } else {
        attack
    };
    let mut source =
        super::DamageSource::environment(super::DamageKind::MobAttack).with_non_player_cause(true);
    source.attacker = Some(cx.me.id);
    source.direct = Some(cx.me.id);
    source.attacker_uuid = Some(cx.me.uuid);
    source.attacker_type = Some(cx.mob.mob_type.entity_type());
    source.position = Some(cx.me.position);
    // `hurtServer` 打中之后、`throwTarget` 之前跑 `doPostAttackEffects`（被打者的荆棘）。
    // `doPostAttackEffects` runs after a landed `hurtServer` and before `throwTarget`.
    source.post_attack = super::PostAttack::OnHurt;
    let knockback = cx.mob.attributes.value(attribute::ATTACK_KNOCKBACK);
    let hit = hoglin::HoglinHit {
        target,
        player: view.player,
        source,
        amount,
        throw: !baby,
        knockback,
        attacker: cx.me.position,
    };
    // 精确驱动当场打、跑命中后效果、再顶；并行驱动整件事交给落地阶段。
    // The precise driver hits, runs the post-attack effects and throws now; the parallel
    // driver hands the whole thing to the commit.
    let me: &Entity = cx.me;
    let mut landed = None;
    if !cx
        .ctx
        .with_world(&mut |world| landed = Some(land_hit(me, world, &hit)))
    {
        cx.ctx.emit(Command::HoglinHit(hit), cx.me);
        return;
    }
    let Some(landed) = landed else {
        return;
    };
    if hit.source.post_attack.runs(landed.hurt) {
        crate::entity::post_attack::after_held_hit(
            cx.me,
            cx.mob,
            cx.ctx,
            hit_victim(&hit),
            &hit.source,
        );
    }
    if landed.throw {
        cx.ctx.with_world(&mut |world| throw_target(world, &hit));
    }
}

/// `HoglinAi.piglinsOutnumberHoglins`：幼年恒假；看得见的成年猪灵比成年疣猪兽（算上自己）多。
///
/// `HoglinAi.piglinsOutnumberHoglins`: false for babies; more visible adult piglins than
/// adult hoglins (counting itself).
fn piglins_outnumber_hoglins(mob: &Mob, memories: &super::brain::memory::Memories) -> bool {
    if mob.is_baby() {
        return false;
    }
    let piglins = memories.int(VisibleAdultPiglinCount).unwrap_or(0);
    let hoglins = memories.int(VisibleAdultHoglinCount).unwrap_or(0) + 1;
    piglins > hoglins
}

/// `HoglinAi.wantsToStopFleeing`：成年且猪灵不占多数。
///
/// `HoglinAi.wantsToStopFleeing`: an adult that piglins no longer outnumber.
fn wants_to_stop_fleeing(mob: &Mob, memories: &super::brain::memory::Memories) -> bool {
    !mob.is_baby() && !piglins_outnumber_hoglins(mob, memories)
}

/// `RETREAT_DURATION.sample(level.random)`：`nextInt(max - min + 1) + min`。
fn retreat_duration(next_int: impl FnOnce(i32) -> i32) -> i64 {
    let (min, max) = RETREAT_DURATION;
    i64::from(next_int(max - min + 1) + min)
}

/// `HoglinAi.onHitTarget`：幼年不管；打的是猪灵而且猪灵多就退避并叫同伴一起退，
/// 否则叫同伴一起打。
///
/// `HoglinAi.onHitTarget`: babies do nothing; hitting a piglin while piglins outnumber
/// makes it retreat and broadcast the retreat, otherwise it broadcasts the attack target.
fn on_hit_target(cx: &mut Cx, target: &LivingView) {
    if cx.mob.is_baby() {
        return;
    }
    let others = visible_adult_hoglins(cx);
    if hoglin::is_piglin(target.mob_type) && piglins_outnumber_hoglins(cx.mob, &*cx.memories) {
        // `setAvoidTarget(hoglin, target)`。
        cx.memories.erase(AttackTarget);
        cx.memories.erase(WalkTargetMemory);
        let expiry = retreat_duration(|bound| cx.level_next_int(bound));
        cx.memories
            .set_with_ttl(AvoidTarget, MemoryValue::Entity(target.uid), expiry);
        broadcast(cx, others, target, true);
    } else {
        broadcast(cx, others, target, false);
    }
}

/// `getVisibleAdultHoglins`：`NEAREST_VISIBLE_ADULT_HOGLINS`，没有就是空表。
fn visible_adult_hoglins(cx: &Cx) -> Vec<EntityUid> {
    cx.memories
        .entities(NearestVisibleAdultHoglins)
        .map(<[EntityUid]>::to_vec)
        .unwrap_or_default()
}

fn broadcast(cx: &mut Cx, others: Vec<EntityUid>, target: &LivingView, retreat: bool) {
    if others.is_empty() {
        return;
    }
    cx.ctx.emit(
        Command::HoglinAlly {
            others,
            target: target.uid,
            target_position: target.position,
            retreat,
        },
        cx.me,
    );
}

/// `HoglinSpecificSensor.doTick`：最近的驱避物（以自己为中心 8×4×8 的曼哈顿顺序），
/// 再从看得见的成年猪灵 / 疣猪兽里数数。
///
/// `HoglinSpecificSensor.doTick`: the nearest repellent (Manhattan order in an 8×4×8 box
/// around the mob), then the visible adult piglins and hoglins.
pub(in crate::entity::mob) fn sense_specific(cx: &mut Cx) {
    let repellent = find_nearest_repellent(cx.ctx.blocks(), cx.me.block_position());
    cx.memories
        .set_or_erase(NearestRepellent, repellent.map(MemoryValue::BlockPos));
    cx.mob.hoglin.nearest_repellent = repellent;
    let found = sensor::find_all_visible(cx, &mut |view| {
        !view.baby && (hoglin::is_piglin(view.mob_type) || view.mob_type == Some(MobType::Hoglin))
    });
    let mut piglin = None;
    let mut piglins = 0;
    let mut hoglins = Vec::new();
    for view in found {
        if hoglin::is_piglin(view.mob_type) {
            piglins += 1;
            piglin.get_or_insert(view.uid);
        }
        if view.mob_type == Some(MobType::Hoglin) {
            hoglins.push(view.uid);
        }
    }
    cx.memories
        .set_or_erase(NearestVisibleAdultPiglin, piglin.map(MemoryValue::Entity));
    let count = hoglins.len() as i32;
    cx.memories.set(
        NearestVisibleAdultHoglins,
        MemoryValue::Entities(hoglins.into()),
    );
    cx.memories
        .set(VisibleAdultPiglinCount, MemoryValue::Int(piglins));
    cx.memories
        .set(VisibleAdultHoglinCount, MemoryValue::Int(count));
}

pub(super) fn find_nearest_repellent(
    view: &dyn crate::entity::ctx::BlockView,
    origin: BlockPos,
) -> Option<BlockPos> {
    within_box_by_manhattan(origin, (8, 4, 8), &mut |pos| {
        view.block_state(pos)
            .is_tagged(block_tags::HOGLIN_REPELLENTS)
    })
}

/// `BlockPos.withinBoxByManhattanDistance(origin, rx, ry, rz)`：按曼哈顿距离从近到远，
/// 同一层里 x、y 升序，z 先正后负。`visit` 返回真就停，返回那一格。
///
/// `BlockPos.withinBoxByManhattanDistance(origin, rx, ry, rz)`: nearest first by Manhattan
/// distance; within a shell x and y ascend and z comes positive first, then mirrored.
/// Stops at, and returns, the first cell `visit` accepts.
pub(super) fn within_box_by_manhattan(
    origin: BlockPos,
    (reach_x, reach_y, reach_z): (i32, i32, i32),
    visit: &mut dyn FnMut(BlockPos) -> bool,
) -> Option<BlockPos> {
    for depth in 0..=reach_x + reach_y + reach_z {
        let max_x = reach_x.min(depth);
        for x in -max_x..=max_x {
            let max_y = reach_y.min(depth - x.abs());
            for y in -max_y..=max_y {
                let z = depth - x.abs() - y.abs();
                if z > reach_z {
                    continue;
                }
                let pos = origin.offset(x, y, z);
                if visit(pos) {
                    return Some(pos);
                }
                if z != 0 {
                    let mirrored = origin.offset(x, y, -z);
                    if visit(mirrored) {
                        return Some(mirrored);
                    }
                }
            }
        }
    }
    None
}

/// `Hoglin.customServerAiStep` 的大脑部分：`brain.tick`，再 `HoglinAi.updateActivity`
/// （活动变了就按新活动叫一声，`setAggressive`）。僵尸化另见 [`tick_conversion`]。
///
/// The brain part of `Hoglin.customServerAiStep`: `brain.tick`, then
/// `HoglinAi.updateActivity` (a sound when the activity changes, and `setAggressive`).
/// Zombification is in [`tick_conversion`].
pub(in crate::entity::mob) fn hoglin_custom_server_ai_step(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
) {
    let Some(mut brain) = mob.brain.take() else {
        return;
    };
    let gap = ctx.throttle_plan().decision_gap;
    brain.tick_by(me, mob, ctx, gap);
    let before = brain.active_non_core_activity();
    brain.set_active_activity_to_first_valid(&[Activity::Fight, Activity::Avoid, Activity::Idle]);
    let after = brain.active_non_core_activity();
    if before != after
        && let Some(activity) = after
    {
        let sound = hoglin::sound_for_activity(
            activity,
            hoglin::is_converting(mob, ctx.blocks()),
            brain.memories.has(NearestRepellent),
        );
        living::make_sound(me, mob, sound);
    }
    mob.aggressive = brain.memories.has(AttackTarget);
    mob.brain = Some(brain);
}

/// `Zoglin.customServerAiStep`：`brain.tick`，再 `updateActivity`（刚进 FIGHT 时生气地叫一声，
/// `setAggressive`）。
///
/// `Zoglin.customServerAiStep`: `brain.tick`, then `updateActivity` (an angry sound on
/// entering FIGHT, and `setAggressive`).
pub(in crate::entity::mob) fn zoglin_custom_server_ai_step(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
) {
    let Some(mut brain) = mob.brain.take() else {
        return;
    };
    let gap = ctx.throttle_plan().decision_gap;
    brain.tick_by(me, mob, ctx, gap);
    let before = brain.active_non_core_activity();
    brain.set_active_activity_to_first_valid(&[Activity::Fight, Activity::Idle]);
    let after = brain.active_non_core_activity();
    if after == Some(Activity::Fight) && before != Some(Activity::Fight) {
        living::make_sound(me, mob, "minecraft:entity.zoglin.angry");
    }
    mob.aggressive = brain.memories.has(AttackTarget);
    mob.brain = Some(brain);
}

/// `Hoglin.customServerAiStep` 的僵尸化部分：在会僵尸化的维度里 `timeInOverworld` 加一，
/// 超过 300 就播转化音效并 `convertTo(ZOGLIN)`；不在就清零。每刻都跑，不随决策降频。
///
/// The zombification part of `Hoglin.customServerAiStep`: in a zombifying dimension
/// `timeInOverworld` counts up and past 300 the hoglin plays the conversion sound and
/// `convertTo(ZOGLIN)`s; elsewhere it resets. Runs every tick, regardless of decision
/// throttling.
pub(in crate::entity::mob) fn tick_conversion(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
) {
    if me.removed {
        return;
    }
    if !hoglin::is_converting(mob, ctx.blocks()) {
        mob.hoglin.time_in_overworld = 0;
        return;
    }
    mob.hoglin.time_in_overworld += 1;
    if mob.hoglin.time_in_overworld <= hoglin::CONVERSION_TIME {
        return;
    }
    living::make_sound(me, mob, "minecraft:entity.hoglin.converted_to_zombified");
    // `ConversionParams.single(this, true, false)`；`EntityType.create` 在和平难度下
    // 对不许和平的僵尸疣猪兽返回空，什么都不发生。
    // `ConversionParams.single(this, true, false)`; on peaceful `EntityType.create`
    // returns null for the not-in-peaceful zoglin and nothing happens.
    if ctx.blocks().difficulty() == 0 {
        return;
    }
    super::conversion::convert_and_discard(
        me,
        mob,
        ctx,
        MobType::Zoglin,
        super::conversion::NO_LEVEL_EVENT,
        false,
    );
}

/// `Hoglin.hurtServer` / `Zoglin.hurtServer` 在 `super.hurtServer` 打中、来源是活体之后。
/// 疣猪兽：`HoglinAi.wasHurtBy`；僵尸疣猪兽：能打又不比现有目标远很多就换成它。
///
/// After `super.hurtServer` lands with a living source in `Hoglin.hurtServer` /
/// `Zoglin.hurtServer`. Hoglins run `HoglinAi.wasHurtBy`; zoglins switch to the attacker
/// when it can be attacked and is not much further than the current target.
pub(in crate::entity::mob) fn after_hurt(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: &super::DamageSource,
) {
    let Some(attacker) = attacker_of(&*ctx, source, me, mob) else {
        return;
    };
    let Some(mut brain) = mob.brain.take() else {
        return;
    };
    if mob.mob_type == MobType::Zoglin {
        if attacker.attackable && !much_further(&*ctx, me.position, &brain, attacker.position, 4.0)
        {
            set_attack_target(&mut brain);
            brain.memories.set_with_ttl(
                AttackTarget,
                MemoryValue::Entity(attacker.uid),
                ATTACK_TARGET_EXPIRY,
            );
        }
        mob.brain = Some(brain);
        return;
    }
    // `HoglinAi.wasHurtBy`。
    brain.memories.erase(Pacified);
    brain.memories.erase(BreedTarget);
    if mob.is_baby() {
        // `retreatFromNearestTarget(hoglin, attacker)`。
        let nearest = nearest_of(
            &*ctx,
            me.position,
            &brain,
            AvoidTarget,
            attacker.uid,
            attacker.position,
        );
        let nearest = nearest_of(
            &*ctx,
            me.position,
            &brain,
            AttackTarget,
            nearest.0,
            nearest.1,
        );
        brain.memories.erase(AttackTarget);
        brain.memories.erase(WalkTargetMemory);
        let expiry = retreat_duration(|bound| ctx.blocks().level_random_int(bound));
        brain
            .memories
            .set_with_ttl(AvoidTarget, MemoryValue::Entity(nearest.0), expiry);
        mob.brain = Some(brain);
        return;
    }
    // `maybeRetaliate`。
    let retaliate = !(brain.is_active(Activity::Avoid) && hoglin::is_piglin(attacker.mob_type))
        && attacker.mob_type != Some(MobType::Hoglin)
        && !much_further(&*ctx, me.position, &brain, attacker.position, 4.0)
        && attacker.attackable;
    if !retaliate {
        mob.brain = Some(brain);
        return;
    }
    set_attack_target(&mut brain);
    brain.memories.set_with_ttl(
        AttackTarget,
        MemoryValue::Entity(attacker.uid),
        ATTACK_TARGET_EXPIRY,
    );
    let others = brain
        .memories
        .entities(NearestVisibleAdultHoglins)
        .map(<[EntityUid]>::to_vec)
        .unwrap_or_default();
    mob.brain = Some(brain);
    if !others.is_empty() {
        ctx.emit(
            Command::HoglinAlly {
                others,
                target: attacker.uid,
                target_position: attacker.position,
                retreat: false,
            },
            me,
        );
    }
}

/// 反击候选。僵尸疣猪兽只检查能否攻击，成年疣猪兽另查距离和视线。
/// Retaliation candidate. Adult hoglins also check range and sight, unlike zoglins.
struct Attacker {
    uid: EntityUid,
    position: Vec3,
    mob_type: Option<MobType>,
    attackable: bool,
}

fn attacker_of(
    ctx: &dyn EntityCtx,
    source: &super::DamageSource,
    me: &Entity,
    mob: &mut Mob,
) -> Option<Attacker> {
    let uid = source.living_attacker()?;
    let check_sight = mob.mob_type == MobType::Hoglin && !mob.is_baby();
    if let Some(view) = sensor::living_in(ctx, uid, Some(mob.mob_type.entity_type())) {
        let current = mob
            .brain
            .as_ref()
            .and_then(|brain| brain.memories.entity(AttackTarget))
            == Some(uid);
        return Some(Attacker {
            uid,
            position: view.position,
            mob_type: view.mob_type,
            attackable: can_attack_view(ctx, &view)
                && (!check_sight
                    || sensor::is_entity_targetable_in(me, mob, ctx.blocks(), &view, current)),
        });
    }
    // 正在推进的近战攻击者暂时不在表中，用伤害源的位置和该物种的默认眼高。
    // A ticking melee attacker is absent from the table. Use its source position and species eye height.
    let position = source.position.unwrap_or(me.position);
    let mob_type = source.attacker_type.and_then(MobType::by_entity_type);
    let mut attackable = uid != me.id
        && !(source.attacker_is_player
            && (ctx.blocks().difficulty() == 0 || source.creative_player));
    if attackable && check_sight {
        let range = mob
            .attributes
            .value(mc_bamboo_data::registries::attribute::FOLLOW_RANGE);
        let eye = mob_type.map_or(1.62, |kind| kind.dimensions(false).2);
        attackable = (range <= 0.0
            || me.position.distance_to_sqr(position) <= range.max(2.0).powi(2))
            && living::has_line_of_sight(
                me,
                mob,
                ctx.blocks(),
                uid,
                position.add(Vec3::new(0.0, f64::from(eye), 0.0)),
            );
    }
    Some(Attacker {
        uid,
        position,
        mob_type,
        attackable,
    })
}

/// `setAttackTarget` 的前两步：清掉 `CANT_REACH_WALK_TARGET_SINCE`（疣猪兽还清 `BREED_TARGET`）。
fn set_attack_target(brain: &mut Brain) {
    brain.memories.erase(CantReachWalkTargetSince);
    brain.memories.erase(BreedTarget);
}

/// 不在大脑里时读一个活体（受伤路径用）。
fn living_view(ctx: &dyn EntityCtx, uid: EntityUid) -> Option<LivingView> {
    sensor::living_in(ctx, uid, None)
}

/// `LivingEntity.canAttack(target)`：和平难度不打玩家，目标要 `canBeSeenAsEnemy`
/// （活着、不是旁观 / 创造、不无敌）。
///
/// Exclude dead, spectator, creative and invulnerable targets, and players on peaceful.
fn can_attack_view(ctx: &dyn EntityCtx, view: &LivingView) -> bool {
    if view.player && ctx.blocks().difficulty() == 0 {
        return false;
    }
    view.alive && !view.spectator && !view.creative && !view.invulnerable
}

/// `BehaviorUtils.isOtherTargetMuchFurtherAwayThanCurrentAttackTarget(mob, other, buffer)`。
fn much_further(ctx: &dyn EntityCtx, me: Vec3, brain: &Brain, other: Vec3, buffer: f64) -> bool {
    let Some(current) = brain.memories.entity(AttackTarget) else {
        return false;
    };
    let Some(current) = living_view(ctx, current) else {
        return false;
    };
    me.distance_to_sqr(other) > me.distance_to_sqr(current.position) + buffer * buffer
}

/// `BehaviorUtils.getNearestTarget(me, memory, other)`：记忆里有目标就和 `other` 比谁离自己近。
fn nearest_of(
    ctx: &dyn EntityCtx,
    me: Vec3,
    brain: &Brain,
    memory: MemoryType,
    other: EntityUid,
    other_position: Vec3,
) -> (EntityUid, Vec3) {
    let Some(current) = brain.memories.entity(memory) else {
        return (other, other_position);
    };
    let current_position = if current == other {
        Some(other_position)
    } else {
        living_view(ctx, current).map(|view| view.position)
    };
    match current_position {
        Some(at) if me.distance_to_sqr(at) < me.distance_to_sqr(other_position) => (current, at),
        _ => (other, other_position),
    }
}

/// [`land_hit`] 的结果：`hurtServer` 打中没有，要不要接着 `throwTarget`。
///
/// What [`land_hit`] reports: whether `hurtServer` landed and whether `throwTarget` follows.
#[derive(Clone, Copy)]
pub(crate) struct Landed {
    hurt: bool,
    throw: bool,
}

/// 落地 [`Command::HoglinHit`]（并行驱动的落地阶段，攻击者整个拿在手里）：
/// `hurtServer(mobAttack)`，打中了跑命中后的附魔效果，再在打中（或被盾挡住时的
/// `blockedByItem`）且攻击者成年时 `throwTarget`。
///
/// Lands [`Command::HoglinHit`] (the parallel driver's commit, with the attacker held whole):
/// `hurtServer(mobAttack)`, the post-attack enchantment effects on a landed hit, then
/// `throwTarget` when an adult attacker hit (or, for a shield block, through `blockedByItem`).
pub(crate) fn apply_hit(me: &mut Entity, world: &mut World, hit: hoglin::HoglinHit) {
    let landed = land_hit(me, world, &hit);
    if hit.source.post_attack.runs(landed.hurt) {
        let _ = me.with_mob(|me, mob| {
            let mut ctx = crate::entity::ctx::PreciseCtx::new(world, me.id);
            crate::entity::post_attack::after_held_hit(
                me,
                mob,
                &mut ctx,
                hit_victim(&hit),
                &hit.source,
            );
        });
    }
    if landed.throw {
        throw_target(world, &hit);
    }
}

/// 命中后效果的被打者。
///
/// The victim the post-attack effects see.
fn hit_victim(hit: &hoglin::HoglinHit) -> crate::entity::post_attack::Victim {
    if hit.player {
        crate::entity::post_attack::Victim::Player(hit.target)
    } else {
        crate::entity::post_attack::Victim::Mob(hit.target)
    }
}

/// `HoglinBase.hurtAndThrowTarget` 的 `hurtServer(mobAttack)`。
///
/// The `hurtServer(mobAttack)` of `HoglinBase.hurtAndThrowTarget`.
pub(crate) fn land_hit(me: &Entity, world: &mut World, hit: &hoglin::HoglinHit) -> Landed {
    if hit.player {
        let public = me.clone().split().public;
        let (hurt, blocked) =
            world.hurt_player_blocked(hit.target, hit.source, hit.amount, Some(&public));
        // `Player.applyItemBlocking` 挡下时调攻击者的 `blockedByItem`：成年才顶。
        // A shield block calls the attacker's `blockedByItem`, which throws for adults.
        if hit.throw && blocked.is_some() {
            throw_target(world, hit);
        }
        return Landed {
            hurt,
            throw: hurt && hit.throw,
        };
    }
    let hurt = world.hurt_mob(hit.target, hit.source, hit.amount);
    Landed {
        hurt,
        throw: hurt && hit.throw,
    }
}

/// `HoglinBase.throwTarget`：按目标的击退抗性推一下。
///
/// `HoglinBase.throwTarget`: push the target by its knockback resistance.
pub(crate) fn throw_target(world: &mut World, hit: &hoglin::HoglinHit) {
    let hoglin::HoglinHit {
        target,
        player,
        knockback,
        attacker,
        ..
    } = *hit;
    if player {
        let resistance = world.player_knockback_resistance(target);
        let position = world
            .player_views()
            .into_iter()
            .find(|view| view.uid == target);
        if let Some(view) = position
            && let Some(push) = throw_push(world, knockback, resistance, attacker, view.position)
        {
            world.push_player(target, push);
        }
        return;
    }
    let mut state = None;
    world.with_entity_mut(target, &mut |entity| {
        let position = entity.position;
        entity.with_mob(|_, mob| {
            state = Some((
                position,
                mob.attributes
                    .value(mc_bamboo_data::registries::attribute::KNOCKBACK_RESISTANCE),
            ));
        });
    });
    let Some((position, resistance)) = state else {
        return;
    };
    if let Some(push) = throw_push(world, knockback, resistance, attacker, position) {
        world.with_entity_mut(target, &mut |entity| {
            entity.delta = entity.delta.add(push);
            entity.with_mob(|_, mob| mob.hurt_marked = true);
        });
    }
}

/// `HoglinBase.throwTarget`：力道为正时按世界随机源抽三次。
fn throw_push(
    world: &World,
    knockback: f64,
    resistance: f64,
    attacker: Vec3,
    target: Vec3,
) -> Option<Vec3> {
    let strength = hoglin::throw_strength(knockback, resistance)?;
    let random = world.random();
    let turn = random.next_int(21);
    let horizontal = random.next_float();
    let vertical = random.next_float();
    Some(hoglin::throw_vector(
        strength,
        attacker,
        target,
        (turn, horizontal, vertical),
    ))
}

/// 落地 [`Command::HoglinAlly`]：按名单顺序改每只同伴的大脑。`retreat` 为假时是
/// `setAttackTargetIfCloserThanCurrent`（安抚中的不理），为真时是 `retreatFromNearestTarget`
/// （各抽一次退避时长）。
///
/// Lands [`Command::HoglinAlly`]: change each ally's brain in list order. Without
/// `retreat` it is `setAttackTargetIfCloserThanCurrent` (pacified ones ignore it); with
/// `retreat` it is `retreatFromNearestTarget` (one retreat duration draw each).
pub(crate) fn apply_ally(
    world: &mut World,
    others: &[EntityUid],
    target: EntityUid,
    target_position: Vec3,
    retreat: bool,
) {
    for &other in others {
        // 先读同伴的位置和两个目标，再到表里查目标位置，最后写回。
        // Read the ally's position and its two targets, look the targets up, then write.
        let mut read = None;
        world.with_entity_mut(other, &mut |entity| {
            let position = entity.position;
            entity.with_mob(|_, mob| {
                if let Some(brain) = mob.brain.as_deref() {
                    read = Some((
                        position,
                        brain.memories.has(Pacified),
                        brain.memories.entity(AttackTarget),
                        brain.memories.entity(AvoidTarget),
                    ));
                }
            });
        });
        let Some((position, pacified, attack, avoid)) = read else {
            continue;
        };
        let locate = |world: &World, uid: EntityUid| {
            if uid == target {
                return Some(target_position);
            }
            world
                .level()
                .entity_public(uid)
                .map(|public| public.position)
                .or_else(|| {
                    world
                        .player_views()
                        .into_iter()
                        .find(|view| view.uid == uid)
                        .map(|view| view.position)
                })
        };
        let pick = |current: Option<EntityUid>, other: (EntityUid, Vec3)| match current
            .and_then(|uid| locate(world, uid).map(|at| (uid, at)))
        {
            Some((uid, at)) if position.distance_to_sqr(at) < position.distance_to_sqr(other.1) => {
                (uid, at)
            }
            _ => other,
        };
        if retreat {
            let nearest = pick(avoid, (target, target_position));
            let nearest = pick(attack, nearest);
            let expiry = retreat_duration(|bound| world.random().next_int(bound));
            world.with_entity_mut(other, &mut |entity| {
                entity.with_mob(|_, mob| {
                    if let Some(brain) = mob.brain.as_mut() {
                        brain.memories.erase(AttackTarget);
                        brain.memories.erase(WalkTargetMemory);
                        brain.memories.set_with_ttl(
                            AvoidTarget,
                            MemoryValue::Entity(nearest.0),
                            expiry,
                        );
                    }
                });
            });
        } else {
            if pacified {
                continue;
            }
            let nearest = pick(attack, (target, target_position));
            world.with_entity_mut(other, &mut |entity| {
                entity.with_mob(|_, mob| {
                    if let Some(brain) = mob.brain.as_mut() {
                        set_attack_target(brain);
                        brain.memories.set_with_ttl(
                            AttackTarget,
                            MemoryValue::Entity(nearest.0),
                            ATTACK_TARGET_EXPIRY,
                        );
                    }
                });
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_attacker_still_needs_sight_and_follow_range() {
        for (x, wall, expected) in [
            (16.5, false, true),
            (16.51, false, false),
            (6.5, true, false),
        ] {
            let mut level = crate::testing::TestLevel::new();
            if wall {
                for y in 64..67 {
                    level.set(
                        BlockPos::new(3, y, 0),
                        crate::BlockState(mc_bamboo_data::blocks::STONE),
                    );
                }
            }
            let mut ticks = crate::BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let mut ctx = crate::entity::ctx::PreciseCtx::new(&mut world, 1);
            let mut entity = Entity::by_mob_type(MobType::Hoglin, Vec3::new(0.5, 64.0, 0.5));
            entity.id = 1;
            let mut source =
                super::super::DamageSource::environment(super::super::DamageKind::MobAttack);
            source.attacker = Some(2);
            source.attacker_type = Some(MobType::Zoglin.entity_type());
            source.position = Some(Vec3::new(x, 64.0, 0.5));
            entity.with_mob(|me, mob| {
                after_hurt(me, mob, &mut ctx, &source);
                assert_eq!(
                    mob.brain.as_ref().unwrap().memories.entity(AttackTarget),
                    expected.then_some(2)
                );
            });
        }
    }

    #[test]
    fn brain_tables_follow_the_vanilla_registration() {
        let brain = hoglin_brain();
        let sensors = brain.sensor_table();
        let names: Vec<&str> = sensors.iter().map(|(name, _, _)| *name).collect();
        assert_eq!(
            names,
            vec![
                "NearestLivingEntitySensor",
                "PlayerSensor",
                "AdultSensor",
                "HoglinSpecificSensor"
            ]
        );
        let table = brain.behavior_table();
        let priorities = |activity: &str| -> Vec<i32> {
            table
                .iter()
                .filter(|(_, name, _)| *name == activity)
                .map(|(priority, _, _)| *priority)
                .collect()
        };
        assert_eq!(priorities("core"), vec![0, 1]);
        assert_eq!(priorities("idle"), (10..18).collect::<Vec<_>>());
        assert_eq!(priorities("fight"), (10..17).collect::<Vec<_>>());
        assert_eq!(priorities("avoid"), vec![10, 11, 12, 13]);
        assert_eq!(brain.active_names(), vec!["core", "idle"]);
        let zoglin = zoglin_brain();
        assert_eq!(zoglin.sensor_table().len(), 2);
        let table = zoglin.behavior_table();
        assert_eq!(table.iter().filter(|(_, a, _)| *a == "idle").count(), 3);
        assert_eq!(table.iter().filter(|(_, a, _)| *a == "fight").count(), 4);
    }

    #[test]
    fn manhattan_box_visits_the_nearest_shell_first() {
        let origin = BlockPos::new(0, 0, 0);
        let mut seen = Vec::new();
        within_box_by_manhattan(origin, (8, 4, 8), &mut |pos| {
            seen.push(pos);
            false
        });
        assert_eq!(seen[0], origin);
        assert_eq!(seen.len(), 17 * 9 * 17);
        let depth = |pos: &BlockPos| pos.x.abs() + pos.y.abs() + pos.z.abs();
        assert!(
            seen.windows(2)
                .all(|pair| depth(&pair[0]) <= depth(&pair[1]))
        );
        assert!(seen.iter().all(|pos| pos.y.abs() <= 4));
        assert_eq!(
            &seen[1..7],
            &[
                BlockPos::new(-1, 0, 0),
                BlockPos::new(0, -1, 0),
                BlockPos::new(0, 0, 1),
                BlockPos::new(0, 0, -1),
                BlockPos::new(0, 1, 0),
                BlockPos::new(1, 0, 0),
            ]
        );
    }

    #[test]
    fn retreat_duration_spans_five_to_twenty_seconds() {
        assert_eq!(retreat_duration(|_| 0), 100);
        assert_eq!(retreat_duration(|bound| bound - 1), 400);
    }
}
