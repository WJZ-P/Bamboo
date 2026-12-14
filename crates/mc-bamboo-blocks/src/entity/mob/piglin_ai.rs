//! 猪灵和猪灵蛮兵的大脑：官方 `PiglinAi` / `PiglinBruteAi` 的活动表、两个专属传感器、
//! `piglin` 包里的六个行为类，以及它们用到的通用行为（`StartAttacking`、
//! `StopAttackingIfTargetInvalid`、`MeleeAttack`、`CrossbowAttack`、`BackUpIfTooClose`、
//! `CopyMemoryWithExpiry`、`EraseMemoryIf`、`StartCelebratingIfTargetDead`、
//! `StopBeingAngryIfTargetDead`、`GoToTargetLocation`、`GoToWantedItem`、
//! `SetWalkTargetAwayFrom`、`SetLookAndInteract`、`SetEntityLookTarget`）。还有看金子、
//! 以物易物、被打之后的报复和群体愤怒（`angerNearbyPiglins` 也在这里）。
//!
//! 长矛三件套（`SpearApproach` / `SpearAttack` / `SpearRetreat`）按 `SPEAR_STATUS` 接力：
//! 远处靠近、举矛冲锋、退开再来。幼年猪灵骑幼年疣猪兽（`Mount`、`DismountOrSkipMounting`、
//! 骑着时的看人闸门）照官方接上了。
//!
//! The piglin and piglin brute brains: vanilla `PiglinAi` / `PiglinBruteAi` activity
//! tables, the two dedicated sensors, the six behaviour classes of the `piglin` package
//! and the shared behaviours they use. Admiring gold, bartering, retaliation and group
//! anger (including `angerNearbyPiglins`) live here as well.
//!
//! The spear trio (`SpearApproach` / `SpearAttack` / `SpearRetreat`) hands over through
//! `SPEAR_STATUS`: close in from afar, charge with the spear raised, back off and repeat.
//! Baby piglins riding baby hoglins (`Mount`, `DismountOrSkipMounting`, the look gate while
//! riding) follow vanilla.

use mc_bamboo_core::{BlockPos, Vec3, mth};
use mc_bamboo_data::{
    items,
    registries::{attribute, entity_type},
    tags::{block_tags, item_tags},
};
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::{
    Mob, MobType,
    brain::{
        Activity, ActivityData, Brain, BrainTemplate, Cx, TemplateCache,
        behavior::{BodyPredicate, Class, Gate, Kind, MoveToTargetSink},
        memory::{Memories, MemoryStatus, MemoryType, MemoryValue, PositionTracker, WalkTarget},
        sensor::{self, LivingView, SensorKind},
        template_cache,
    },
    crossbow, goals, living, piglin,
};
use crate::entity::{
    Entity, EntityUid, JavaRandom, KindPublic,
    ctx::{BlockView, Command, EntityCtx, PlayerView},
};

use MemoryStatus::{Registered, ValueAbsent, ValuePresent};
use MemoryType::*;

/// `PiglinAi.TIME_BETWEEN_HUNTS = TimeUtil.rangeOfSeconds(30, 120)`。
const TIME_BETWEEN_HUNTS: (i32, i32) = (600, 2400);
/// `PiglinAi.RIDE_START_INTERVAL = rangeOfSeconds(10, 40)`。
const RIDE_START_INTERVAL: (i32, i32) = (200, 800);
/// `PiglinAi.RIDE_DURATION = rangeOfSeconds(10, 30)`。
const RIDE_DURATION: (i32, i32) = (200, 600);
/// `PiglinAi.RETREAT_DURATION = rangeOfSeconds(5, 20)`。
const RETREAT_DURATION: (i32, i32) = (100, 400);
/// `AVOID_ZOMBIFIED_DURATION` / `BABY_AVOID_NEMESIS_DURATION = rangeOfSeconds(5, 7)`。
const AVOID_DURATION: (i32, i32) = (100, 140);
/// `PiglinAi.ANGER_DURATION`。
const ANGER_DURATION: i64 = 600;
/// `PiglinAi.ADMIRE_DURATION`。
const ADMIRE_DURATION: i64 = 119;
/// `PiglinAi.CELEBRATION_TIME`。
const CELEBRATION_TIME: i64 = 300;
/// `PiglinAi.EAT_COOLDOWN`。
const EAT_COOLDOWN: i64 = 200;
/// `PiglinAi.MAX_DISTANCE_TO_WALK_TO_ITEM`。
const MAX_DISTANCE_TO_WALK_TO_ITEM: f64 = 9.0;
/// `StopAdmiringIfTiredOfTryingToReachItem(200, 200)`。
const MAX_TIME_TO_WALK_TO_ITEM: i32 = 200;
const DISABLE_WALK_TO_ITEM: i64 = 200;
/// `wasHurtBy` 里玩家打的之后 `ADMIRING_DISABLED` 的时长。
const ADMIRING_DISABLED_AFTER_HIT: i64 = 400;
/// `BABY_FLEE_DURATION_AFTER_GETTING_HIT`。
const BABY_FLEE_DURATION: i64 = 100;
/// `angerNearbyPiglins` 的范围：玩家包围盒外扩 16。
const PLAYER_ANGER_RANGE: f64 = 16.0;

/// `UniformInt.sample`：`nextInt(max - min + 1) + min`。
///
/// `UniformInt.sample`: `nextInt(max - min + 1) + min`.
fn sample_level(view: &dyn BlockView, (min, max): (i32, i32)) -> i64 {
    i64::from(view.level_random_int(max - min + 1) + min)
}

// ---- 大脑结构 / brain structure ----

/// `Piglin.BRAIN_PROVIDER` 的传感器。
const PIGLIN_SENSORS: &[SensorKind] = &[
    SensorKind::NearestLivingEntities,
    SensorKind::NearestPlayers,
    SensorKind::NearestItems,
    SensorKind::HurtBy,
    SensorKind::PiglinSpecific,
];

/// `PiglinBrute.BRAIN_PROVIDER` 的传感器。
const BRUTE_SENSORS: &[SensorKind] = &[
    SensorKind::NearestLivingEntities,
    SensorKind::NearestPlayers,
    SensorKind::NearestItems,
    SensorKind::HurtBy,
    SensorKind::PiglinBruteSpecific,
];

/// `Piglin.BRAIN_PROVIDER` 里传感器之外额外登记的记忆。
const PIGLIN_MEMORIES: &[MemoryType] = &[
    UniversalAnger,
    AteRecently,
    SpearFleeingTime,
    SpearFleeingPosition,
    SpearChargePosition,
    SpearEngageTime,
];

/// `Brain.provider(...)` 的猪灵模板。
pub(in crate::entity::mob) fn brain() -> Brain {
    static TEMPLATE: TemplateCache = template_cache();
    Brain::cached(&TEMPLATE, || {
        BrainTemplate::new_with_memories(
            PIGLIN_SENSORS,
            PIGLIN_MEMORIES,
            vec![
                core_activity(),
                idle_activity(),
                admire_item_activity(),
                fight_activity(),
                celebrate_activity(),
                retreat_activity(),
                ride_activity(),
            ],
        )
    })
}

/// `Brain.provider(...)` 的猪灵蛮兵模板。
pub(in crate::entity::mob) fn brute_brain() -> Brain {
    static TEMPLATE: TemplateCache = template_cache();
    Brain::cached(&TEMPLATE, || {
        BrainTemplate::new_with_memories(
            BRUTE_SENSORS,
            &[NearestVisibleAdultPiglins],
            vec![
                brute_core_activity(),
                brute_idle_activity(),
                brute_fight_activity(),
            ],
        )
    })
}

fn piglin(behavior: Behavior) -> Kind {
    Kind::Piglin(behavior)
}

fn look_at(filter: LookFilter, max_dist: f32) -> Kind {
    piglin(Behavior::LookAt { filter, max_dist })
}

/// `PiglinAi.initCoreActivity`。
fn core_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Core,
        0,
        vec![
            Kind::LookAtTargetSink { min: 45, max: 90 },
            Kind::MoveToTargetSink(MoveToTargetSink::new(false)),
            super::villager_ai::interact_with_door(),
            piglin(Behavior::CopyMemory(CopyMemory::BabyAvoidNemesis)),
            piglin(Behavior::CopyMemory(CopyMemory::AvoidZombified)),
            piglin(Behavior::StopHoldingItemIfNoLongerAdmiring),
            piglin(Behavior::StartAdmiringItemIfSeen),
            piglin(Behavior::StartCelebratingIfTargetDead),
            piglin(Behavior::StopBeingAngryIfTargetDead),
        ],
    )
}

/// `PiglinAi.initIdleActivity`。
fn idle_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Idle,
        10,
        vec![
            look_at(LookFilter::LovedItemPlayer, 14.0),
            piglin(Behavior::StartAttacking { brute: false }),
            Kind::trigger_if(
                BodyPredicate::PiglinCanHunt,
                piglin(Behavior::StartHuntingHoglin),
            ),
            piglin(Behavior::WalkAwayFromRepellent),
            piglin(Behavior::CopyMemory(CopyMemory::BabyRideBabyHoglin {
                ticks_until_next_start: 0,
            })),
            idle_look_behaviors(),
            idle_movement_behaviors(),
            piglin(Behavior::SetLookAndInteract),
        ],
    )
}

/// `PiglinAi.initAdmireItemActivity`：`ADMIRING_ITEM` 进入和退出。
fn admire_item_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::AdmireItem,
        10,
        vec![
            piglin(Behavior::GoToWantedItem),
            piglin(Behavior::StopAdmiringIfItemTooFarAway),
            piglin(Behavior::StopAdmiringIfTiredOfTryingToReachItem),
        ],
    )
    .when(vec![(AdmiringItem, ValuePresent)])
    .erasing(vec![AdmiringItem])
}

/// `PiglinAi.initFightActivity`：`ATTACK_TARGET` 进入和退出。
fn fight_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Fight,
        10,
        vec![
            piglin(Behavior::StopAttackingIfTargetInvalid { brute: false }),
            Kind::trigger_if(
                BodyPredicate::PiglinHasCrossbow,
                piglin(Behavior::BackUpIfTooClose),
            ),
            piglin(Behavior::SetWalkTargetFromAttackTarget),
            piglin(Behavior::Spear(SpearStage::Approach)),
            piglin(Behavior::Spear(SpearStage::Attack)),
            piglin(Behavior::Spear(SpearStage::Retreat)),
            piglin(Behavior::MeleeAttack),
            piglin(Behavior::CrossbowAttack(CrossbowState::default())),
            piglin(Behavior::RememberIfHoglinWasKilled),
            piglin(Behavior::EraseAttackTargetIfNearZombified),
        ],
    )
    .when(vec![(AttackTarget, ValuePresent)])
    .erasing(vec![AttackTarget])
}

/// `PiglinAi.initCelebrateActivity`：`CELEBRATE_LOCATION` 进入和退出。
fn celebrate_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Celebrate,
        10,
        vec![
            piglin(Behavior::WalkAwayFromRepellent),
            look_at(LookFilter::LovedItemPlayer, 14.0),
            piglin(Behavior::StartAttacking { brute: false }),
            piglin(Behavior::GoToCelebrateLocation { dancing: false }),
            piglin(Behavior::GoToCelebrateLocation { dancing: true }),
            Kind::Gate(Box::new(Gate::run_one(
                Vec::new(),
                vec![
                    (look_at(LookFilter::Piglin, 8.0), 1),
                    (
                        Kind::RandomStroll {
                            speed: 0.6,
                            horizontal: 2,
                            vertical: 1,
                        },
                        1,
                    ),
                    (Kind::DoNothing { min: 10, max: 20 }, 1),
                ],
            ))),
        ],
    )
    .when(vec![(CelebrateLocation, ValuePresent)])
    .erasing(vec![CelebrateLocation])
}

/// `PiglinAi.initRetreatActivity`：`AVOID_TARGET` 进入和退出。
fn retreat_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Avoid,
        10,
        vec![
            piglin(Behavior::WalkAwayFromAvoidTarget),
            idle_look_behaviors(),
            idle_movement_behaviors(),
            piglin(Behavior::EraseAvoidTargetIfStopFleeing),
        ],
    )
    .when(vec![(AvoidTarget, ValuePresent)])
    .erasing(vec![AvoidTarget])
}

/// `PiglinAi.initRideHoglinActivity`：`RIDE_TARGET` 进入和退出。
fn ride_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Ride,
        10,
        vec![
            piglin(Behavior::Mount),
            look_at(LookFilter::LovedItemPlayer, 8.0),
            piglin(Behavior::RideLookGate(Box::new(RideGateState {
                random: JavaRandom::new(0),
                order: [0, 1, 2, 3],
            }))),
            piglin(Behavior::DismountOrSkipMounting),
        ],
    )
    .when(vec![(RideTarget, ValuePresent)])
    .erasing(vec![RideTarget])
}

/// `createIdleLookBehaviors`：`RunOne[看玩家、看猪灵、看谁都行（各 8 格）、发呆 30–60]`。
fn idle_look_behaviors() -> Kind {
    Kind::Gate(Box::new(Gate::run_one(
        Vec::new(),
        vec![
            (look_at(LookFilter::Player, 8.0), 1),
            (look_at(LookFilter::Piglin, 8.0), 1),
            (look_at(LookFilter::Any, 8.0), 1),
            (Kind::DoNothing { min: 30, max: 60 }, 1),
        ],
    )))
}

/// `createIdleMovementBehaviors`。
fn idle_movement_behaviors() -> Kind {
    Kind::Gate(Box::new(Gate::run_one(
        Vec::new(),
        vec![
            (
                Kind::RandomStroll {
                    speed: 0.6,
                    horizontal: 10,
                    vertical: 7,
                },
                2,
            ),
            (interact_with(MobType::Piglin), 2),
            (
                Kind::trigger_if(
                    BodyPredicate::PiglinSeesNoLovedItemPlayer,
                    Kind::WalkTargetFromLook {
                        speed: super::brain::behavior::Speed::fixed(0.6),
                        close_enough: 3,
                    },
                ),
                2,
            ),
            (Kind::DoNothing { min: 30, max: 60 }, 1),
        ],
    )))
}

/// `InteractWith.of(type, 8, INTERACTION_TARGET, 0.6, 2)`。
fn interact_with(kind: MobType) -> Kind {
    Kind::Villager(super::villager_ai::Behavior::InteractWith {
        kind,
        max_dist: 8,
        speed: 0.6,
        close_enough: 2,
    })
}

/// `PiglinBruteAi.initCoreActivity`。
fn brute_core_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Core,
        0,
        vec![
            Kind::LookAtTargetSink { min: 45, max: 90 },
            Kind::MoveToTargetSink(MoveToTargetSink::new(false)),
            super::villager_ai::interact_with_door(),
            piglin(Behavior::StopBeingAngryIfTargetDead),
        ],
    )
}

/// `PiglinBruteAi.initIdleActivity`。
fn brute_idle_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Idle,
        10,
        vec![
            piglin(Behavior::StartAttacking { brute: true }),
            Kind::Gate(Box::new(Gate::run_one(
                Vec::new(),
                vec![
                    (look_at(LookFilter::Player, 8.0), 1),
                    (look_at(LookFilter::Piglin, 8.0), 1),
                    (look_at(LookFilter::PiglinBrute, 8.0), 1),
                    (look_at(LookFilter::Any, 8.0), 1),
                    (Kind::DoNothing { min: 30, max: 60 }, 1),
                ],
            ))),
            Kind::Gate(Box::new(Gate::run_one(
                Vec::new(),
                vec![
                    (
                        Kind::RandomStroll {
                            speed: 0.6,
                            horizontal: 10,
                            vertical: 7,
                        },
                        2,
                    ),
                    (interact_with(MobType::Piglin), 2),
                    (interact_with(MobType::PiglinBrute), 2),
                    (piglin(Behavior::StrollToHome { next_ok_start: 0 }), 2),
                    (piglin(Behavior::StrollAroundHome { next_ok_start: 0 }), 2),
                    (Kind::DoNothing { min: 30, max: 60 }, 1),
                ],
            ))),
            piglin(Behavior::SetLookAndInteract),
        ],
    )
}

/// `PiglinBruteAi.initFightActivity`。
fn brute_fight_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Fight,
        10,
        vec![
            piglin(Behavior::StopAttackingIfTargetInvalid { brute: true }),
            piglin(Behavior::SetWalkTargetFromAttackTarget),
            piglin(Behavior::MeleeAttack),
        ],
    )
    .when(vec![(AttackTarget, ValuePresent)])
    .erasing(vec![AttackTarget])
}

// ---- 行为 / behaviours ----

/// `SetEntityLookTarget.create(...)` 的过滤条件。
///
/// The filters of `SetEntityLookTarget.create(...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookFilter {
    /// `PiglinAi::isPlayerHoldingLovedItem`。
    LovedItemPlayer,
    Player,
    Piglin,
    PiglinBrute,
    /// `create(maxDist)`：谁都行。
    Any,
}

/// 三处 `CopyMemoryWithExpiry`。
///
/// The three `CopyMemoryWithExpiry` uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyMemory {
    /// `babyAvoidNemesis`：幼年把 `NEAREST_VISIBLE_NEMESIS` 抄到 `AVOID_TARGET`。
    BabyAvoidNemesis,
    /// `avoidZombified`：6 格内有僵尸化的就把它抄到 `AVOID_TARGET`。
    AvoidZombified,
    /// `babySometimesRideBabyHoglin`：幼年每隔 10–40 秒把幼年疣猪兽抄到 `RIDE_TARGET`。
    BabyRideBabyHoglin { ticks_until_next_start: i32 },
}

impl CopyMemory {
    const fn memories(self) -> (MemoryType, MemoryType, (i32, i32)) {
        match self {
            Self::BabyAvoidNemesis => (NearestVisibleNemesis, AvoidTarget, AVOID_DURATION),
            Self::AvoidZombified => (NearestVisibleZombified, AvoidTarget, AVOID_DURATION),
            Self::BabyRideBabyHoglin { .. } => {
                (NearestVisibleBabyHoglin, RideTarget, RIDE_DURATION)
            }
        }
    }
}

/// 长矛三件套。
///
/// The spear trio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpearStage {
    Approach,
    Attack,
    Retreat,
}

/// `SpearAttack.SpearStatus` 的序号：`APPROACH` / `CHARGING` / `RETREAT`。
///
/// The ordinals of `SpearAttack.SpearStatus`: `APPROACH` / `CHARGING` / `RETREAT`.
const SPEAR_APPROACH: i32 = 0;
const SPEAR_CHARGING: i32 = 1;
const SPEAR_RETREAT: i32 = 2;

/// `SpearApproach` 的 `approachDistance`（10 格，平方 100）。
///
/// `SpearApproach`'s `approachDistance` (10 blocks, squared 100).
const SPEAR_APPROACH_DISTANCE_SQ: f64 = 100.0;

/// `SpearAttack` 的 `targetInRangeRadius`（2 格，平方 4）。
///
/// `SpearAttack`'s `targetInRangeRadius` (2 blocks, squared 4).
const SPEAR_IN_RANGE_SQ: f64 = 4.0;

/// `SpearRetreat.MAX_FLEEING_TIME`。
const SPEAR_MAX_FLEEING_TIME: i32 = 100;

/// 三件套的移速倍率都是 1（`speedModifierWhenCharging` / `WhenRepositioning`）。
///
/// Every speed modifier of the trio is 1.
const SPEAR_SPEED: f64 = 1.0;

/// 三个类共用的 `ableToAttack`：有 `ATTACK_TARGET`，主手有 `KINETIC_WEAPON`。
/// 返回目标当前的位置。
///
/// The shared `ableToAttack`: an `ATTACK_TARGET` and a main-hand `KINETIC_WEAPON`.
/// Returns the target's position.
fn spear_target(cx: &Cx) -> Option<(EntityUid, Vec3)> {
    let uid = cx.memories.entity(AttackTarget)?;
    super::spear::use_duration(cx.mob)?;
    let view = sensor::living(cx, uid)?;
    Some((uid, view.position))
}

/// 生物 `isUsingItem()`。 / A mob's `isUsingItem()`.
fn spear_using(cx: &Cx) -> bool {
    cx.mob.using_item_flags & 1 != 0
}

/// `getMemory(SPEAR_STATUS).orElse(APPROACH)`。
fn spear_status(cx: &Cx) -> i32 {
    cx.memories.int(SpearStatus).unwrap_or(SPEAR_APPROACH)
}

/// `LOOK_TARGET = new EntityTracker(target, true)`。
fn spear_look_at(cx: &mut Cx, uid: EntityUid) {
    cx.memories.set(
        LookTarget,
        MemoryValue::Look(PositionTracker::Entity {
            uid,
            track_eye: true,
            target_eye: false,
        }),
    );
}

fn spear_extra_start(stage: SpearStage, cx: &mut Cx) -> bool {
    let Some((_, target)) = spear_target(cx) else {
        return false;
    };
    if spear_using(cx) {
        return false;
    }
    match stage {
        SpearStage::Approach => true,
        SpearStage::Attack => spear_status(cx) == SPEAR_CHARGING,
        SpearStage::Retreat => {
            if spear_status(cx) != SPEAR_RETREAT {
                return false;
            }
            // `LandRandomPos.getPosAway(mob, max(0, 9+extra-d), max(1, 11+extra-d), 7, target)`。
            let gap = cx.me.position.distance_to_sqr(target).sqrt();
            let extra = if cx.me.vehicle.is_some() { 2.0 } else { 0.0 };
            let Some(away) = goals::land_random_pos_away_range(
                cx.me,
                cx.mob,
                cx.ctx.blocks(),
                ((9.0 + extra - gap).max(0.0), (11.0 + extra - gap).max(1.0)),
                7,
                target,
            ) else {
                return false;
            };
            cx.memories
                .set(SpearFleeingPosition, MemoryValue::Vec3(away));
            true
        }
    }
}

fn spear_start(stage: SpearStage, cx: &mut Cx) {
    cx.mob.aggressive = true;
    match stage {
        SpearStage::Approach => cx
            .memories
            .set(SpearStatus, MemoryValue::Int(SPEAR_APPROACH)),
        SpearStage::Attack => {
            let duration = super::spear::use_duration(cx.mob).unwrap_or(0);
            cx.memories.set(SpearEngageTime, MemoryValue::Int(duration));
            cx.memories.erase(SpearChargePosition);
            super::spear::start_using(cx.me, cx.mob, cx.ctx);
        }
        SpearStage::Retreat => cx.memories.set(SpearFleeingTime, MemoryValue::Int(0)),
    }
}

fn spear_can_still_use(stage: SpearStage, cx: &mut Cx) -> bool {
    match stage {
        SpearStage::Approach => spear_target(cx).is_some_and(|(_, target)| {
            cx.me.position.distance_to_sqr(target) > SPEAR_APPROACH_DISTANCE_SQ
        }),
        SpearStage::Attack => {
            cx.memories.int(SpearEngageTime).unwrap_or(0) > 0 && spear_target(cx).is_some()
        }
        SpearStage::Retreat => {
            cx.memories
                .int(SpearFleeingTime)
                .unwrap_or(SPEAR_MAX_FLEEING_TIME)
                < SPEAR_MAX_FLEEING_TIME
                && cx.memories.has(SpearFleeingPosition)
                && !cx.mob.navigation.is_done()
                && spear_target(cx).is_some()
        }
    }
}

fn spear_tick(stage: SpearStage, cx: &mut Cx) {
    let Some((uid, target)) = spear_target(cx) else {
        return;
    };
    let speed = super::spear::charge_speed_modifier(cx.me, &*cx.ctx) * SPEAR_SPEED;
    spear_look_at(cx, uid);
    let nav = living::nav_mob(cx.me, cx.mob, cx.ctx.blocks());
    match stage {
        SpearStage::Approach => {
            cx.mob
                .navigation
                .move_to_entity(cx.ctx.blocks(), &nav, target, speed, 1);
        }
        SpearStage::Attack => {
            let distance_sq = cx.me.position.distance_to_sqr(target);
            let extra = if cx.me.vehicle.is_some() { 2.0 } else { 0.0 };
            let engage = cx.memories.int(SpearEngageTime).unwrap_or(0);
            cx.memories
                .set(SpearEngageTime, MemoryValue::Int(engage.wrapping_sub(1)));
            if let Some(MemoryValue::Vec3(charge)) = cx.memories.get(SpearChargePosition).cloned() {
                cx.mob
                    .navigation
                    .move_to(cx.ctx.blocks(), &nav, charge, speed);
                if cx.mob.navigation.is_done() {
                    cx.memories.erase(SpearChargePosition);
                }
            } else {
                cx.mob
                    .navigation
                    .move_to_entity(cx.ctx.blocks(), &nav, target, speed, 1);
                if distance_sq < SPEAR_IN_RANGE_SQ || cx.mob.navigation.is_done() {
                    let gap = distance_sq.sqrt();
                    let away = goals::land_random_pos_away_range(
                        cx.me,
                        cx.mob,
                        cx.ctx.blocks(),
                        (6.0 + extra - gap, 7.0 + extra - gap),
                        7,
                        target,
                    );
                    cx.memories
                        .set_or_erase(SpearChargePosition, away.map(MemoryValue::Vec3));
                }
            }
        }
        SpearStage::Retreat => {
            let fleeing = cx.memories.int(SpearFleeingTime).unwrap_or(0);
            cx.memories
                .set(SpearFleeingTime, MemoryValue::Int(fleeing.wrapping_add(1)));
            if let Some(MemoryValue::Vec3(away)) = cx.memories.get(SpearFleeingPosition).cloned() {
                cx.mob
                    .navigation
                    .move_to(cx.ctx.blocks(), &nav, away, speed);
            }
        }
    }
}

fn spear_stop(stage: SpearStage, cx: &mut Cx) {
    cx.mob.navigation.stop();
    match stage {
        SpearStage::Approach => cx
            .memories
            .set(SpearStatus, MemoryValue::Int(SPEAR_CHARGING)),
        SpearStage::Attack => {
            super::spear::stop_using(cx.me, cx.mob, cx.ctx);
            cx.memories.erase(SpearChargePosition);
            cx.memories.erase(SpearEngageTime);
            cx.memories
                .set(SpearStatus, MemoryValue::Int(SPEAR_RETREAT));
        }
        SpearStage::Retreat => {
            cx.mob.aggressive = false;
            super::spear::stop_using(cx.me, cx.mob, cx.ctx);
            cx.memories.erase(SpearFleeingTime);
            cx.memories.erase(SpearFleeingPosition);
            cx.memories.erase(SpearStatus);
        }
    }
}

/// `CrossbowAttack.CrossbowState` 和攻击延迟。
///
/// `CrossbowAttack.CrossbowState` plus the attack delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CrossbowState {
    stage: CrossbowStage,
    attack_delay: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum CrossbowStage {
    #[default]
    Uncharged,
    Charging,
    Charged,
    ReadyToAttack,
}

/// 骑乘活动里 `TriggerGate.triggerOneShuffled([看玩家、看猪灵、看谁都行（各 8 格）、
/// triggerIf(真)])` 的状态。
///
/// The state of the ride activity's `TriggerGate.triggerOneShuffled([look at a player,
/// a piglin, anyone (8 blocks each), triggerIf(true)])`.
#[derive(Debug, Clone, PartialEq)]
pub struct RideGateState {
    /// `ShufflingList` 自己的随机源，`seed_shuffles` 按官方注册顺序播种。
    ///
    /// The `ShufflingList`'s own random, seeded by `seed_shuffles` in vanilla order.
    pub random: JavaRandom,
    /// `ShufflingList` 当前的表项顺序；官方 `shuffle()` 就地排序，顺序跨刻保留。
    ///
    /// The `ShufflingList`'s current entry order; vanilla sorts in place, so the order
    /// persists across ticks.
    pub order: [u8; 4],
}

/// 猪灵一系自己的行为。声明式（`BehaviorBuilder`）的在对拍里记 `OneShot`。
///
/// The piglin family's own behaviours. Declarative (`BehaviorBuilder`) ones dump as
/// `OneShot` in the oracle.
#[derive(Debug, Clone, PartialEq)]
pub enum Behavior {
    CopyMemory(CopyMemory),
    StopHoldingItemIfNoLongerAdmiring,
    StartAdmiringItemIfSeen,
    StartCelebratingIfTargetDead,
    StopBeingAngryIfTargetDead,
    LookAt {
        filter: LookFilter,
        max_dist: f32,
    },
    StartAttacking {
        brute: bool,
    },
    StartHuntingHoglin,
    /// `SetWalkTargetAwayFrom.pos(NEAREST_REPELLENT, 1.0, 8, false)`。
    WalkAwayFromRepellent,
    /// `SetWalkTargetAwayFrom.entity(AVOID_TARGET, 1.0, 12, true)`。
    WalkAwayFromAvoidTarget,
    /// `SetLookAndInteract.create(PLAYER, 4)`。
    SetLookAndInteract,
    /// `GoToWantedItem.create(isNotHoldingLovedItemInOffHand, 1.0, true, 9)`。
    GoToWantedItem,
    StopAdmiringIfItemTooFarAway,
    StopAdmiringIfTiredOfTryingToReachItem,
    StopAttackingIfTargetInvalid {
        brute: bool,
    },
    /// `BackUpIfTooClose.create(5, 0.75)`。
    BackUpIfTooClose,
    /// `SetWalkTargetFromAttackTargetIfTargetOutOfReach.create(1.0)`。
    SetWalkTargetFromAttackTarget,
    /// `SpearApproach(1, 10)` / `SpearAttack(1, 1, 2)` / `SpearRetreat(1)`。
    Spear(SpearStage),
    /// `MeleeAttack.create(20)`。
    MeleeAttack,
    CrossbowAttack(CrossbowState),
    RememberIfHoglinWasKilled,
    /// `EraseMemoryIf(isNearZombified, ATTACK_TARGET)`。
    EraseAttackTargetIfNearZombified,
    /// `EraseMemoryIf(wantsToStopFleeing, AVOID_TARGET)`。
    EraseAvoidTargetIfStopFleeing,
    /// `triggerIf(!isDancing, GoToTargetLocation(CELEBRATE_LOCATION, 2, 1.0))` 和
    /// `triggerIf(isDancing, GoToTargetLocation(CELEBRATE_LOCATION, 4, 0.6))`。
    GoToCelebrateLocation {
        dancing: bool,
    },
    /// `Mount.create(0.8)`。
    Mount,
    /// `sequence(triggerIf(isPassenger), TriggerGate.triggerOneShuffled(...))`。
    RideLookGate(Box<RideGateState>),
    /// `DismountOrSkipMounting.create(8, wantsToStopRiding)`。
    DismountOrSkipMounting,
    /// 蛮兵：`StrollToPoi.create(HOME, 0.6, 2, 100)`。
    StrollToHome {
        next_ok_start: i64,
    },
    /// 蛮兵：`StrollAroundPoi.create(HOME, 0.6, 5)`。
    StrollAroundHome {
        next_ok_start: i64,
    },
}

const REQ_COPY_NEMESIS: &[(MemoryType, MemoryStatus)] = &[
    (NearestVisibleNemesis, ValuePresent),
    (AvoidTarget, ValueAbsent),
];
const REQ_COPY_ZOMBIFIED: &[(MemoryType, MemoryStatus)] = &[
    (NearestVisibleZombified, ValuePresent),
    (AvoidTarget, ValueAbsent),
];
const REQ_COPY_BABY_HOGLIN: &[(MemoryType, MemoryStatus)] = &[
    (NearestVisibleBabyHoglin, ValuePresent),
    (RideTarget, ValueAbsent),
];
const REQ_STOP_HOLDING: &[(MemoryType, MemoryStatus)] = &[(AdmiringItem, ValueAbsent)];
const REQ_START_ADMIRING: &[(MemoryType, MemoryStatus)] = &[
    (NearestVisibleWantedItem, ValuePresent),
    (AdmiringItem, ValueAbsent),
    (AdmiringDisabled, ValueAbsent),
    (DisableWalkToAdmireItem, ValueAbsent),
];
const REQ_CELEBRATE: &[(MemoryType, MemoryStatus)] = &[
    (AttackTarget, ValuePresent),
    (AngryAt, Registered),
    (CelebrateLocation, ValueAbsent),
    (Dancing, Registered),
];
const REQ_STOP_ANGRY: &[(MemoryType, MemoryStatus)] = &[(AngryAt, ValuePresent)];
const REQ_LOOK: &[(MemoryType, MemoryStatus)] = &[
    (LookTarget, ValueAbsent),
    (NearestVisibleLivingEntities, ValuePresent),
];
const REQ_START_ATTACKING: &[(MemoryType, MemoryStatus)] = &[
    (AttackTarget, ValueAbsent),
    (CantReachWalkTargetSince, Registered),
];
const REQ_HUNT: &[(MemoryType, MemoryStatus)] = &[
    (NearestVisibleHuntableHoglin, ValuePresent),
    (AngryAt, ValueAbsent),
    (HuntedRecently, ValueAbsent),
    (NearestVisibleAdultPiglins, Registered),
];
const REQ_AWAY_REPELLENT: &[(MemoryType, MemoryStatus)] =
    &[(WalkTarget, Registered), (NearestRepellent, ValuePresent)];
const REQ_AWAY_AVOID: &[(MemoryType, MemoryStatus)] =
    &[(WalkTarget, Registered), (AvoidTarget, ValuePresent)];
const REQ_LOOK_INTERACT: &[(MemoryType, MemoryStatus)] = &[
    (LookTarget, Registered),
    (InteractionTarget, ValueAbsent),
    (NearestVisibleLivingEntities, ValuePresent),
];
const REQ_WANTED_ITEM: &[(MemoryType, MemoryStatus)] = &[
    (LookTarget, Registered),
    (WalkTarget, Registered),
    (NearestVisibleWantedItem, ValuePresent),
    (ItemPickupCooldownTicks, Registered),
];
const REQ_TOO_FAR: &[(MemoryType, MemoryStatus)] = &[
    (AdmiringItem, ValuePresent),
    (NearestVisibleWantedItem, Registered),
];
const REQ_TIRED: &[(MemoryType, MemoryStatus)] = &[
    (AdmiringItem, ValuePresent),
    (NearestVisibleWantedItem, ValuePresent),
    (TimeTryingToReachAdmireItem, Registered),
    (DisableWalkToAdmireItem, Registered),
];
const REQ_STOP_ATTACKING: &[(MemoryType, MemoryStatus)] = &[
    (AttackTarget, ValuePresent),
    (CantReachWalkTargetSince, Registered),
];
const REQ_BACK_UP: &[(MemoryType, MemoryStatus)] = &[
    (WalkTarget, ValueAbsent),
    (LookTarget, Registered),
    (AttackTarget, ValuePresent),
    (NearestVisibleLivingEntities, ValuePresent),
];
const REQ_WALK_TO_ATTACK: &[(MemoryType, MemoryStatus)] = &[
    (WalkTarget, Registered),
    (LookTarget, Registered),
    (AttackTarget, ValuePresent),
    (NearestVisibleLivingEntities, Registered),
];
const REQ_SPEAR_APPROACH: &[(MemoryType, MemoryStatus)] = &[(SpearStatus, ValueAbsent)];
const REQ_SPEAR_ACTIVE: &[(MemoryType, MemoryStatus)] = &[(SpearStatus, ValuePresent)];
const REQ_MELEE: &[(MemoryType, MemoryStatus)] = &[
    (LookTarget, Registered),
    (AttackTarget, ValuePresent),
    (AttackCoolingDown, ValueAbsent),
    (NearestVisibleLivingEntities, ValuePresent),
];
const REQ_CROSSBOW: &[(MemoryType, MemoryStatus)] =
    &[(LookTarget, Registered), (AttackTarget, ValuePresent)];
const REQ_REMEMBER_HOGLIN: &[(MemoryType, MemoryStatus)] =
    &[(AttackTarget, ValuePresent), (HuntedRecently, Registered)];
const REQ_ERASE_ATTACK: &[(MemoryType, MemoryStatus)] = &[(AttackTarget, ValuePresent)];
const REQ_ERASE_AVOID: &[(MemoryType, MemoryStatus)] = &[(AvoidTarget, ValuePresent)];
const REQ_GO_CELEBRATE: &[(MemoryType, MemoryStatus)] = &[
    (CelebrateLocation, ValuePresent),
    (AttackTarget, ValueAbsent),
    (WalkTarget, ValueAbsent),
    (LookTarget, Registered),
];
const REQ_MOUNT: &[(MemoryType, MemoryStatus)] = &[
    (LookTarget, Registered),
    (WalkTarget, ValueAbsent),
    (RideTarget, ValuePresent),
];
const REQ_DISMOUNT: &[(MemoryType, MemoryStatus)] = &[(RideTarget, Registered)];
const REQ_STROLL_TO_HOME: &[(MemoryType, MemoryStatus)] =
    &[(WalkTarget, Registered), (Home, ValuePresent)];
const REQ_STROLL_AROUND_HOME: &[(MemoryType, MemoryStatus)] =
    &[(WalkTarget, Registered), (Home, ValuePresent)];

impl Behavior {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Spear(SpearStage::Approach) => "SpearApproach",
            Self::Spear(SpearStage::Attack) => "SpearAttack",
            Self::Spear(SpearStage::Retreat) => "SpearRetreat",
            Self::CrossbowAttack(_) => "CrossbowAttack",
            _ => "OneShot",
        }
    }

    pub(super) fn class(&self) -> Class {
        match self {
            Self::CrossbowAttack(_) => Class::Timed {
                min: 1200,
                max: 1200,
            },
            // `SpearRetreat` 是 `Behavior(map, 100)`，另两个是缺省的 60。
            // `SpearRetreat` is `Behavior(map, 100)`; the other two use the default 60.
            Self::Spear(SpearStage::Retreat) => Class::Timed { min: 100, max: 100 },
            Self::Spear(_) => Class::Timed { min: 60, max: 60 },
            _ => Class::OneShot,
        }
    }

    pub(super) fn required(&self) -> &'static [(MemoryType, MemoryStatus)] {
        match self {
            Self::CopyMemory(CopyMemory::BabyAvoidNemesis) => REQ_COPY_NEMESIS,
            Self::CopyMemory(CopyMemory::AvoidZombified) => REQ_COPY_ZOMBIFIED,
            Self::CopyMemory(CopyMemory::BabyRideBabyHoglin { .. }) => REQ_COPY_BABY_HOGLIN,
            Self::StopHoldingItemIfNoLongerAdmiring => REQ_STOP_HOLDING,
            Self::StartAdmiringItemIfSeen => REQ_START_ADMIRING,
            Self::StartCelebratingIfTargetDead => REQ_CELEBRATE,
            Self::StopBeingAngryIfTargetDead => REQ_STOP_ANGRY,
            Self::LookAt { .. } => REQ_LOOK,
            Self::StartAttacking { .. } => REQ_START_ATTACKING,
            Self::StartHuntingHoglin => REQ_HUNT,
            Self::WalkAwayFromRepellent => REQ_AWAY_REPELLENT,
            Self::WalkAwayFromAvoidTarget => REQ_AWAY_AVOID,
            Self::SetLookAndInteract => REQ_LOOK_INTERACT,
            Self::GoToWantedItem => REQ_WANTED_ITEM,
            Self::StopAdmiringIfItemTooFarAway => REQ_TOO_FAR,
            Self::StopAdmiringIfTiredOfTryingToReachItem => REQ_TIRED,
            Self::StopAttackingIfTargetInvalid { .. } => REQ_STOP_ATTACKING,
            Self::BackUpIfTooClose => REQ_BACK_UP,
            Self::SetWalkTargetFromAttackTarget => REQ_WALK_TO_ATTACK,
            Self::Spear(SpearStage::Approach) => REQ_SPEAR_APPROACH,
            Self::Spear(_) => REQ_SPEAR_ACTIVE,
            Self::MeleeAttack => REQ_MELEE,
            Self::CrossbowAttack(_) => REQ_CROSSBOW,
            Self::RememberIfHoglinWasKilled => REQ_REMEMBER_HOGLIN,
            Self::EraseAttackTargetIfNearZombified => REQ_ERASE_ATTACK,
            Self::EraseAvoidTargetIfStopFleeing => REQ_ERASE_AVOID,
            Self::GoToCelebrateLocation { .. } => REQ_GO_CELEBRATE,
            Self::Mount => REQ_MOUNT,
            Self::RideLookGate(_) => &[],
            Self::DismountOrSkipMounting => REQ_DISMOUNT,
            Self::StrollToHome { .. } => REQ_STROLL_TO_HOME,
            Self::StrollAroundHome { .. } => REQ_STROLL_AROUND_HOME,
        }
    }

    pub(super) fn extra_start(&mut self, cx: &mut Cx) -> bool {
        match self {
            // `CrossbowAttack.checkExtraStartConditions`：拿着弩、看得见、在射程里。
            Self::CrossbowAttack(_) => crossbow_can_use(cx),
            Self::Spear(stage) => spear_extra_start(*stage, cx),
            _ => true,
        }
    }

    pub(super) fn start(&mut self, cx: &mut Cx) {
        if let Self::Spear(stage) = self {
            spear_start(*stage, cx);
        }
    }

    pub(super) fn can_still_use(&mut self, cx: &mut Cx) -> bool {
        match self {
            // `CrossbowAttack.canStillUse`：还有攻击目标且开始条件仍成立。
            Self::CrossbowAttack(_) => cx.memories.has(AttackTarget) && crossbow_can_use(cx),
            Self::Spear(stage) => spear_can_still_use(*stage, cx),
            _ => false,
        }
    }

    pub(super) fn tick(&mut self, cx: &mut Cx) {
        match self {
            Self::CrossbowAttack(state) => crossbow_tick(state, cx),
            Self::Spear(stage) => spear_tick(*stage, cx),
            _ => {}
        }
    }

    pub(super) fn stop(&mut self, cx: &mut Cx) {
        if let Self::Spear(stage) = self {
            spear_stop(*stage, cx);
        }
        if let Self::CrossbowAttack(_) = self {
            // `CrossbowAttack.stop`：在用就停；拿着弩就清充能标志。官方最后那句
            // `getUseItem().set(CHARGED_PROJECTILES, EMPTY)` 在 `stopUsingItem` 之后，
            // 那时 `getUseItem()` 已是空物品，什么也不改。
            // `CrossbowAttack.stop`: stop using, clear the charging flag when holding a
            // crossbow. Vanilla's final `getUseItem().set(CHARGED_PROJECTILES, EMPTY)`
            // runs after `stopUsingItem`, on the empty use item, and changes nothing.
            if crossbow::is_using(cx.mob) {
                crossbow::stop_using(cx.me, cx.mob, cx.ctx);
            }
            if crossbow::is_holding(cx.mob) {
                cx.mob.crossbow.charging = false;
            }
        }
    }

    pub(super) fn trigger(&mut self, cx: &mut Cx) -> bool {
        match self {
            Self::CopyMemory(copy) => trigger_copy_memory(copy, cx),
            Self::StopHoldingItemIfNoLongerAdmiring => trigger_stop_holding(cx),
            Self::StartAdmiringItemIfSeen => trigger_start_admiring(cx),
            Self::StartCelebratingIfTargetDead => trigger_start_celebrating(cx),
            Self::StopBeingAngryIfTargetDead => trigger_stop_being_angry(cx),
            Self::LookAt { filter, max_dist } => trigger_look_at(*filter, *max_dist, cx),
            Self::StartAttacking { brute } => trigger_start_attacking(*brute, cx),
            Self::StartHuntingHoglin => trigger_start_hunting(cx),
            Self::WalkAwayFromRepellent => {
                let Some(pos) = cx.memories.block_pos(NearestRepellent) else {
                    return false;
                };
                let at = Vec3::new(
                    f64::from(pos.x) + 0.5,
                    f64::from(pos.y),
                    f64::from(pos.z) + 0.5,
                );
                walk_away_from(cx, at, 1.0, 8, false)
            }
            Self::WalkAwayFromAvoidTarget => {
                let Some(uid) = cx.memories.entity(AvoidTarget) else {
                    return false;
                };
                let Some(view) = sensor::living(cx, uid) else {
                    return false;
                };
                walk_away_from(cx, view.position, 1.0, 12, true)
            }
            Self::SetLookAndInteract => trigger_look_and_interact(cx),
            Self::GoToWantedItem => trigger_go_to_wanted_item(cx),
            Self::StopAdmiringIfItemTooFarAway => trigger_too_far(cx),
            Self::StopAdmiringIfTiredOfTryingToReachItem => trigger_tired(cx),
            Self::StopAttackingIfTargetInvalid { brute } => trigger_stop_attacking(*brute, cx),
            Self::BackUpIfTooClose => trigger_back_up(cx),
            Self::SetWalkTargetFromAttackTarget => trigger_walk_to_attack_target(cx),
            Self::MeleeAttack => trigger_melee(cx),
            Self::RememberIfHoglinWasKilled => trigger_remember_hoglin(cx),
            Self::EraseAttackTargetIfNearZombified => {
                if is_near_zombified(cx.me, cx.memories, &*cx.ctx) {
                    cx.memories.erase(AttackTarget);
                    true
                } else {
                    false
                }
            }
            Self::EraseAvoidTargetIfStopFleeing => {
                if wants_to_stop_fleeing(cx) {
                    cx.memories.erase(AvoidTarget);
                    true
                } else {
                    false
                }
            }
            Self::GoToCelebrateLocation { dancing } => {
                if cx.mob.piglin.dancing != *dancing {
                    return false;
                }
                let (close_enough, speed) = if *dancing { (4, 0.6) } else { (2, 1.0) };
                go_to_target_location(cx, CelebrateLocation, close_enough, speed)
            }
            Self::Mount => trigger_mount(cx),
            Self::RideLookGate(state) => trigger_ride_look_gate(state, cx),
            Self::DismountOrSkipMounting => trigger_dismount_or_skip_mounting(cx),
            Self::StrollToHome { next_ok_start } => {
                super::villager_ai::trigger_stroll_to_poi(Home, 0.6, 2, 100, next_ok_start, cx)
            }
            Self::StrollAroundHome { next_ok_start } => {
                super::villager_ai::trigger_stroll_around_poi(Home, 0.6, 5, next_ok_start, cx)
            }
            Self::Spear(_) | Self::CrossbowAttack(_) => false,
        }
    }
}

/// `BehaviorBuilder.triggerIf` 用到的猪灵谓词。
///
/// The piglin predicates used with `BehaviorBuilder.triggerIf`.
pub(super) fn predicate(predicate: BodyPredicate, cx: &Cx) -> bool {
    match predicate {
        // `Piglin.canHunt` = `!cannotHunt`。
        BodyPredicate::PiglinCanHunt => !cx.mob.piglin.cannot_hunt,
        // `PiglinAi.hasCrossbow` = `isHolding(CROSSBOW)`。
        BodyPredicate::PiglinHasCrossbow => crossbow::is_holding(cx.mob),
        // `doesntSeeAnyPlayerHoldingLovedItem`。
        BodyPredicate::PiglinSeesNoLovedItemPlayer => {
            !cx.memories.has(NearestPlayerHoldingWantedItem)
        }
        _ => true,
    }
}

// ---- 行为实现 / behaviour bodies ----

fn trigger_copy_memory(copy: &mut CopyMemory, cx: &mut Cx) -> bool {
    let passes = match copy {
        CopyMemory::BabyAvoidNemesis => cx.mob.is_baby(),
        CopyMemory::AvoidZombified => is_near_zombified(cx.me, cx.memories, &*cx.ctx),
        // `lambda$babySometimesRideBabyHoglin$0`：幼年，且 `Ticker.tickDownAndCheck(level.random)`：
        // 倒计时是 0 就重抽（`sample - 1`）并返回假，否则减一、减到 0 才返回真。
        // A baby, and `Ticker.tickDownAndCheck(level.random)`: a zero countdown redraws
        // (`sample - 1`) and fails, otherwise it counts down and passes on reaching 0.
        CopyMemory::BabyRideBabyHoglin {
            ticks_until_next_start,
        } => {
            cx.mob.is_baby() && {
                if *ticks_until_next_start == 0 {
                    *ticks_until_next_start =
                        sample_level(cx.ctx.blocks(), RIDE_START_INTERVAL) as i32 - 1;
                    false
                } else {
                    *ticks_until_next_start -= 1;
                    *ticks_until_next_start == 0
                }
            }
        }
    };
    if !passes {
        return false;
    }
    let (from, to, range) = copy.memories();
    let Some(value) = cx.memories.get(from).cloned() else {
        return false;
    };
    let ttl = sample_level(cx.ctx.blocks(), range);
    cx.memories.set_with_ttl(to, value, ttl);
    true
}

/// `StopHoldingItemIfNoLongerAdmiring`：副手空着或拿着盾牌一类（`BLOCKS_ATTACKS`）就不动，
/// 否则 `stopHoldingOffHandItem(barter = true)`。
fn trigger_stop_holding(cx: &mut Cx) -> bool {
    let offhand = cx.mob.equipment.get(EquipmentSlot::OffHand);
    if offhand.is_empty() || crate::shield::BlocksAttacks::of(offhand).is_some() {
        return false;
    }
    stop_holding_off_hand_item(cx.me, cx.mob, cx.memories, cx.ctx, true);
    true
}

/// `StartAdmiringItemIfSeen(119)`：想要的掉落物是 `#piglin_loved` 才开始看。
fn trigger_start_admiring(cx: &mut Cx) -> bool {
    let Some((uid, _)) = cx.memories.wanted_item() else {
        return false;
    };
    let mut loved = false;
    cx.ctx.with_other(uid, &mut |public| {
        if let KindPublic::Item { stack, .. } = &public.kind {
            loved = is_loved_item(stack);
        }
    });
    // 物品实体已经不在表里（被捡走）：官方读到的是捡走前那一份，这里没有，按「不是」处理。
    // The item left the table (picked up): vanilla still reads the old stack; it is
    // treated as not loved here.
    if !loved {
        return false;
    }
    cx.memories
        .set_with_ttl(AdmiringItem, MemoryValue::Bool(true), ADMIRE_DURATION);
    true
}

/// `StartCelebratingIfTargetDead(300, wantsToDance)`。
fn trigger_start_celebrating(cx: &mut Cx) -> bool {
    let Some(target) = cx.memories.entity(AttackTarget) else {
        return false;
    };
    let Some(info) = target_info(&*cx.ctx, target) else {
        return false;
    };
    if !info.dead_or_dying {
        return false;
    }
    if wants_to_dance(&*cx.ctx, &info) {
        cx.memories
            .set_with_ttl(Dancing, MemoryValue::Bool(true), CELEBRATION_TIME);
    }
    cx.memories.set_with_ttl(
        CelebrateLocation,
        MemoryValue::BlockPos(BlockPos::containing(info.position)),
        CELEBRATION_TIME,
    );
    if !info.player || cx.ctx.blocks().block_game_rules().forgive_dead_players {
        cx.memories.erase(AttackTarget);
        cx.memories.erase(AngryAt);
    }
    true
}

/// `PiglinAi.wantsToDance`：死的是疣猪兽，且以当前刻为种子的随机数 `< 0.1`。
fn wants_to_dance(ctx: &dyn EntityCtx, killed: &TargetInfo) -> bool {
    if killed.entity_type != entity_type::HOGLIN {
        return false;
    }
    let mut random = JavaRandom::new(ctx.blocks().game_time());
    random.next_float() < 0.1
}

/// `StopBeingAngryIfTargetDead`：愤怒对象死了（玩家要 `forgiveDeadPlayers`）就清掉。
fn trigger_stop_being_angry(cx: &mut Cx) -> bool {
    let Some(uuid) = cx.memories.uuid(AngryAt) else {
        return false;
    };
    let Some(uid) = living_by_uuid(&*cx.ctx, uuid) else {
        return true;
    };
    let Some(info) = target_info(&*cx.ctx, uid) else {
        return true;
    };
    if info.dead_or_dying
        && (!info.player || cx.ctx.blocks().block_game_rules().forgive_dead_players)
    {
        cx.memories.erase(AngryAt);
    }
    true
}

/// `SetEntityLookTarget.create(...)`：最近的、看得见的、不是自己乘客的那一个。
fn trigger_look_at(filter: LookFilter, max_dist: f32, cx: &mut Cx) -> bool {
    let max_sqr = f64::from(max_dist * max_dist);
    let self_pos = cx.me.position;
    let passengers = cx.me.passengers.clone();
    let players = player_flags(&*cx.ctx);
    let target = sensor::find_closest_visible(cx, &mut |view| {
        let passes = match filter {
            LookFilter::LovedItemPlayer => {
                view.player
                    && players
                        .iter()
                        .any(|(uid, flags)| *uid == view.uid && flags.loved)
            }
            LookFilter::Player => view.player,
            LookFilter::Piglin => view.mob_type == Some(MobType::Piglin),
            LookFilter::PiglinBrute => view.mob_type == Some(MobType::PiglinBrute),
            LookFilter::Any => true,
        };
        passes
            && view.position.distance_to_sqr(self_pos) <= max_sqr
            && !passengers.contains(&view.uid)
    });
    let Some(uid) = target else {
        return false;
    };
    cx.memories
        .set(LookTarget, MemoryValue::Look(entity_tracker(uid, true)));
    true
}

/// `StartAttacking.create(condition, finder)`：猪灵要成年，蛮兵没有条件。
fn trigger_start_attacking(brute: bool, cx: &mut Cx) -> bool {
    if !brute && cx.mob.is_baby() {
        return false;
    }
    let found = if brute {
        brute_nearest_valid_attack_target(cx.me, cx.mob, cx.memories, &*cx.ctx)
    } else {
        nearest_valid_attack_target(cx.me, cx.mob, cx.memories, &*cx.ctx)
    };
    let Some(target) = found else {
        return false;
    };
    if !mob_can_attack(&*cx.ctx, target) {
        return false;
    }
    cx.memories.set(AttackTarget, MemoryValue::Entity(target));
    cx.memories.erase(CantReachWalkTargetSince);
    true
}

/// `StartHuntingHoglin`。
fn trigger_start_hunting(cx: &mut Cx) -> bool {
    if cx.mob.is_baby() {
        return false;
    }
    let others: Vec<EntityUid> = cx
        .memories
        .entities(NearestVisibleAdultPiglins)
        .map(<[EntityUid]>::to_vec)
        .unwrap_or_default();
    let someone_hunted = others.iter().any(|&other| {
        let mut hunted = false;
        cx.ctx.with_other(other, &mut |public| {
            if let KindPublic::Mob(mob) = &public.kind {
                hunted = mob.piglin.hunted_recently;
            }
        });
        hunted
    });
    if someone_hunted {
        return false;
    }
    let Some(hoglin) = cx.memories.entity(NearestVisibleHuntableHoglin) else {
        return false;
    };
    set_anger_target(cx.me, cx.mob, cx.memories, cx.ctx, hoglin);
    dont_kill_any_more_hoglins(cx.memories, &*cx.ctx);
    broadcast_anger_target(cx.me, cx.mob, cx.memories, cx.ctx, hoglin);
    if !others.is_empty() {
        cx.ctx.emit(
            Command::PiglinAlert {
                others,
                alert: PiglinAlert::DontHuntForAWhile,
            },
            cx.me,
        );
    }
    true
}

/// `SetWalkTargetAwayFrom`：已有走路目标且不许覆盖就算了；目标不在范围内也算了；
/// 已经在跑一样快、背离它的方向也算了；否则 10 次 `LandRandomPos.getPosAway(16, 7)`。
fn walk_away_from(
    cx: &mut Cx,
    away: Vec3,
    speed: f32,
    desired: i32,
    overwrite_walk_target: bool,
) -> bool {
    let walk = cx.memories.walk_target();
    if walk.is_some() && !overwrite_walk_target {
        return false;
    }
    let pos = cx.me.position;
    let limit = f64::from(desired);
    if pos.distance_to_sqr(away) >= limit * limit {
        return false;
    }
    if let Some(existing) = walk
        && existing.speed == speed
        && let Some(existing_pos) = super::brain::current_position(cx, existing.target)
    {
        let to_walk = existing_pos.subtract(pos);
        let to_threat = away.subtract(pos);
        if to_walk.x * to_threat.x + to_walk.y * to_threat.y + to_walk.z * to_threat.z < 0.0 {
            return false;
        }
    }
    for _ in 0..10 {
        if let Some(target) =
            goals::land_random_pos_away(cx.me, cx.mob, cx.ctx.blocks(), 16, 7, away)
        {
            cx.memories.set(
                WalkTarget,
                MemoryValue::Walk(WalkTarget::to_point(target, speed, 0)),
            );
            break;
        }
    }
    true
}

/// `SetLookAndInteract.create(PLAYER, 4)`：4 格内最近的、看得见的玩家。
fn trigger_look_and_interact(cx: &mut Cx) -> bool {
    let self_pos = cx.me.position;
    let target = sensor::find_closest_visible(cx, &mut |view| {
        view.position.distance_to_sqr(self_pos) <= 16.0 && view.player
    });
    let Some(uid) = target else {
        return false;
    };
    cx.memories.set(InteractionTarget, MemoryValue::Entity(uid));
    cx.memories
        .set(LookTarget, MemoryValue::Look(entity_tracker(uid, true)));
    true
}

/// `GoToWantedItem.create(isNotHoldingLovedItemInOffHand, 1.0, true, 9)`。
fn trigger_go_to_wanted_item(cx: &mut Cx) -> bool {
    if cx.memories.has(ItemPickupCooldownTicks) || !not_holding_loved_item_in_off_hand(cx.mob) {
        return false;
    }
    let Some((uid, remembered)) = cx.memories.wanted_item() else {
        return false;
    };
    let mut at = remembered;
    cx.ctx.with_other(uid, &mut |public| {
        if !public.removed {
            at = public.position;
        }
    });
    if at.distance_to_sqr(cx.me.position)
        >= MAX_DISTANCE_TO_WALK_TO_ITEM * MAX_DISTANCE_TO_WALK_TO_ITEM
    {
        return false;
    }
    if !cx
        .ctx
        .blocks()
        .world_border()
        .is_within_bounds_pos(BlockPos::containing(at))
        || !cx.mob.can_pick_up_loot
    {
        return false;
    }
    cx.memories.set(
        LookTarget,
        MemoryValue::Look(PositionTracker::Item {
            uid,
            pos: at,
            track_eye: true,
            target_eye: false,
        }),
    );
    cx.memories.set(
        WalkTarget,
        MemoryValue::Walk(WalkTarget {
            target: PositionTracker::Item {
                uid,
                pos: at,
                track_eye: false,
                target_eye: false,
            },
            speed: 1.0,
            close_enough: 0,
        }),
    );
    true
}

/// `StopAdmiringIfItemTooFarAway(9)`。
fn trigger_too_far(cx: &mut Cx) -> bool {
    if !cx.mob.equipment.get(EquipmentSlot::OffHand).is_empty() {
        return false;
    }
    if let Some((uid, remembered)) = cx.memories.wanted_item() {
        let mut at = remembered;
        cx.ctx.with_other(uid, &mut |public| {
            if !public.removed {
                at = public.position;
            }
        });
        if at.distance_to_sqr(cx.me.position)
            < MAX_DISTANCE_TO_WALK_TO_ITEM * MAX_DISTANCE_TO_WALK_TO_ITEM
        {
            return false;
        }
    }
    cx.memories.erase(AdmiringItem);
    true
}

/// `StopAdmiringIfTiredOfTryingToReachItem(200, 200)`。
fn trigger_tired(cx: &mut Cx) -> bool {
    if !cx.mob.equipment.get(EquipmentSlot::OffHand).is_empty() {
        return false;
    }
    match cx.memories.int(TimeTryingToReachAdmireItem) {
        None => cx
            .memories
            .set(TimeTryingToReachAdmireItem, MemoryValue::Int(0)),
        Some(time) if time > MAX_TIME_TO_WALK_TO_ITEM => {
            cx.memories.erase(AdmiringItem);
            cx.memories.erase(TimeTryingToReachAdmireItem);
            cx.memories.set_with_ttl(
                DisableWalkToAdmireItem,
                MemoryValue::Bool(true),
                DISABLE_WALK_TO_ITEM,
            );
        }
        Some(time) => cx
            .memories
            .set(TimeTryingToReachAdmireItem, MemoryValue::Int(time + 1)),
    }
    true
}

/// `StopAttackingIfTargetInvalid`：打不了、追不上超过 200 刻、死了、换了世界，或者不再是
/// 「最近的有效目标」，就擦掉攻击目标。
fn trigger_stop_attacking(brute: bool, cx: &mut Cx) -> bool {
    let Some(target) = cx.memories.entity(AttackTarget) else {
        return false;
    };
    let tired = cx
        .memories
        .long(CantReachWalkTargetSince)
        .is_some_and(|since| cx.time - since > 200);
    let alive = sensor::living(cx, target).is_some_and(|view| view.alive);
    let invalid = !mob_can_attack(&*cx.ctx, target) || tired || !alive || {
        let nearest = if brute {
            brute_nearest_valid_attack_target(cx.me, cx.mob, cx.memories, &*cx.ctx)
        } else {
            nearest_valid_attack_target(cx.me, cx.mob, cx.memories, &*cx.ctx)
        };
        nearest != Some(target)
    };
    if invalid {
        cx.memories.erase(AttackTarget);
    }
    true
}

/// `BackUpIfTooClose.create(5, 0.75)`：拿弩的猪灵，攻击目标 5 格内且看得见就往后挪。
fn trigger_back_up(cx: &mut Cx) -> bool {
    let Some(target) = cx.memories.entity(AttackTarget) else {
        return false;
    };
    let Some(view) = sensor::living(cx, target) else {
        return false;
    };
    if cx.me.position.distance_to_sqr(view.position) >= 25.0 {
        return false;
    }
    if !sensor::visible_contains(cx, target) {
        return false;
    }
    cx.memories
        .set(LookTarget, MemoryValue::Look(entity_tracker(target, true)));
    cx.mob.mover.strafe(-0.75, 0.0);
    cx.me.y_rot = mth::rotate_if_necessary(cx.me.y_rot, cx.mob.y_head_rot, 0.0);
    true
}

/// `SetWalkTargetFromAttackTargetIfTargetOutOfReach.create(1.0)`。
fn trigger_walk_to_attack_target(cx: &mut Cx) -> bool {
    let Some(target) = cx.memories.entity(AttackTarget) else {
        return false;
    };
    let in_range = sensor::visible_contains(cx, target) && is_within_attack_range(cx, target, 1);
    if in_range {
        cx.memories.erase(WalkTarget);
    } else {
        cx.memories
            .set(LookTarget, MemoryValue::Look(entity_tracker(target, true)));
        cx.memories.set(
            WalkTarget,
            MemoryValue::Walk(WalkTarget {
                target: entity_tracker(target, false),
                speed: 1.0,
                close_enough: 0,
            }),
        );
    }
    true
}

/// `MeleeAttack.create(20)`：手里不是能用的远程武器、在近战范围里、看得见。
fn trigger_melee(cx: &mut Cx) -> bool {
    let Some(target) = cx.memories.entity(AttackTarget) else {
        return false;
    };
    if holding_usable_non_melee_weapon(cx.mob) {
        return false;
    }
    let Some(combat) = goals::attack_candidate(cx.me, cx.mob, &*cx.ctx, target)
        .or_else(|| goals::target_view(&*cx.ctx, target).map(|(view, _)| view))
    else {
        return false;
    };
    if !goals::within_melee_range(cx.me, cx.mob, combat, &*cx.ctx) {
        return false;
    }
    if !sensor::visible_contains(cx, target) {
        return false;
    }
    cx.memories
        .set(LookTarget, MemoryValue::Look(entity_tracker(target, true)));
    crate::entity::mob::swing::attack(cx.me.tick_count, cx.mob);
    living::do_hurt_target(cx.me, cx.mob, cx.ctx, target);
    cx.memories
        .set_with_ttl(AttackCoolingDown, MemoryValue::Bool(true), 20);
    true
}

/// `RememberIfHoglinWasKilled`。
fn trigger_remember_hoglin(cx: &mut Cx) -> bool {
    let Some(target) = cx.memories.entity(AttackTarget) else {
        return false;
    };
    if let Some(info) = target_info(&*cx.ctx, target)
        && info.entity_type == entity_type::HOGLIN
        && info.dead_or_dying
    {
        dont_kill_any_more_hoglins(cx.memories, &*cx.ctx);
    }
    true
}

/// `GoToTargetLocation.create(memory, closeEnough, speed)`：离那一格不够近就走到它旁边
/// 随机一格（两次世界随机 `nextInt(3) - 1`）。
fn go_to_target_location(cx: &mut Cx, memory: MemoryType, close_enough: i32, speed: f32) -> bool {
    let Some(pos) = cx.memories.block_pos(memory) else {
        return false;
    };
    let here = cx.me.block_position();
    let (dx, dy, dz) = (here.x - pos.x, here.y - pos.y, here.z - pos.z);
    let dist_sqr = f64::from(dx) * f64::from(dx)
        + f64::from(dy) * f64::from(dy)
        + f64::from(dz) * f64::from(dz);
    let close = f64::from(close_enough);
    if dist_sqr >= close * close {
        let ox = cx.level_next_int(3) - 1;
        let oz = cx.level_next_int(3) - 1;
        let nearby = pos.offset(ox, 0, oz);
        cx.memories.set(
            LookTarget,
            MemoryValue::Look(PositionTracker::at_block(nearby)),
        );
        cx.memories.set(
            WalkTarget,
            MemoryValue::Walk(WalkTarget {
                target: PositionTracker::at_block(nearby),
                speed,
                close_enough,
            }),
        );
    }
    true
}

// ---- 骑乘 / riding ----

/// 载具（或骑乘目标）这一刻的样子：位置、`isAlive()`，是生物时再带上种类、幼年、
/// `wasHurtRecently`（大脑里有 `HURT_BY`）和它自己有没有载具。
///
/// A vehicle (or ride target) this tick: position, `isAlive()`, and for mobs the type,
/// baby flag, `wasHurtRecently` (a `HURT_BY` memory) and whether it rides something.
struct RideFacts {
    position: Vec3,
    alive: bool,
    mob: Option<(MobType, bool, bool, bool)>,
}

fn ride_facts(ctx: &dyn EntityCtx, uid: EntityUid) -> Option<RideFacts> {
    let mut facts = None;
    ctx.with_other(uid, &mut |public| {
        let mob = match &public.kind {
            KindPublic::Mob(mob) => Some((
                mob.mob_type,
                mob.baby,
                mob.piglin.hurt_recently,
                public.vehicle.is_some(),
            )),
            _ => None,
        };
        // `LivingEntity.isAlive` 还要血量大于 0；别的实体只看有没有被移除。
        // `LivingEntity.isAlive` also needs health above 0; other entities only check removal.
        let alive = !public.removed
            && match &public.kind {
                KindPublic::Mob(mob) => mob.health > 0.0,
                _ => true,
            };
        facts = Some(RideFacts {
            position: public.position,
            alive,
            mob,
        });
    });
    facts
}

/// `Piglin.getTopPassenger(vehicle, n)`：`n == 1` 或没有乘客就是它自己，否则顺着第一位
/// 乘客往上找，`n - 1`。
///
/// `Piglin.getTopPassenger(vehicle, n)`: the vehicle itself when `n == 1` or it has no
/// passengers, otherwise recurse into the first passenger with `n - 1`.
fn top_passenger(ctx: &dyn EntityCtx, vehicle: EntityUid, depth: i32) -> EntityUid {
    if depth == 1 {
        return vehicle;
    }
    let mut first = None;
    ctx.with_other(vehicle, &mut |public| {
        first = public.passengers.first().copied();
    });
    first.map_or(vehicle, |first| top_passenger(ctx, first, depth - 1))
}

/// `Mount.create(0.8)`：已经是乘客就不管；离骑乘目标不到 1 格就骑上去（幼年猪灵骑疣猪兽时
/// 照 `Piglin.startRiding` 换成最多往上数 3 层的那一位乘客），否则看着它、走过去。
///
/// `Mount.create(0.8)`: nothing while already a passenger; within 1 block of the ride
/// target, mount it (a baby piglin onto a hoglin picks the passenger up to 3 levels up,
/// as in `Piglin.startRiding`), otherwise look at it and walk over.
fn trigger_mount(cx: &mut Cx) -> bool {
    if cx.me.vehicle.is_some() {
        return false;
    }
    let Some(ride) = cx.memories.entity(RideTarget) else {
        return false;
    };
    let Some(facts) = ride_facts(&*cx.ctx, ride) else {
        return false;
    };
    if facts.position.distance_to_sqr(cx.me.position) < 1.0 {
        let hoglin = facts
            .mob
            .is_some_and(|(kind, ..)| kind.entity_type() == entity_type::HOGLIN);
        let vehicle = if cx.mob.is_baby() && hoglin {
            top_passenger(&*cx.ctx, ride, 3)
        } else {
            ride
        };
        cx.ctx.emit(Command::MobStartRiding { vehicle }, cx.me);
    } else {
        cx.memories
            .set(LookTarget, MemoryValue::Look(entity_tracker(ride, true)));
        cx.memories.set(
            WalkTarget,
            MemoryValue::Walk(WalkTarget::to_entity(ride, 0.8, 1)),
        );
    }
    true
}

/// `sequence(triggerIf(isPassenger), TriggerGate.triggerOneShuffled(...))`：骑着的时候
/// 把四项洗一遍，按顺序试，第一个成功的就停（最后一项恒成功）。不是乘客时整体失败。
///
/// `sequence(triggerIf(isPassenger), TriggerGate.triggerOneShuffled(...))`: while riding,
/// shuffle the four entries and try them in order, stopping at the first success (the
/// last always succeeds). Fails as a whole when not a passenger.
fn trigger_ride_look_gate(state: &mut RideGateState, cx: &mut Cx) -> bool {
    if cx.me.vehicle.is_none() {
        return false;
    }
    // `ShufflingList.shuffle`：按当前顺序每项一次 `nextFloat`，权重 1 的键就是 `-r`，
    // 稳定升序排序。
    // `ShufflingList.shuffle`: one `nextFloat` per entry in the current order; with
    // weight 1 the key is `-r`; stable ascending sort.
    let mut keys = [0.0_f64; 4];
    for &index in &state.order {
        keys[usize::from(index)] = -f64::from(state.random.next_float());
    }
    state
        .order
        .sort_by(|&a, &b| keys[usize::from(a)].total_cmp(&keys[usize::from(b)]));
    for index in state.order {
        let fired = match index {
            0 => gate_look_at(LookFilter::Player, cx),
            1 => gate_look_at(LookFilter::Piglin, cx),
            2 => gate_look_at(LookFilter::Any, cx),
            _ => true,
        };
        if fired {
            break;
        }
    }
    true
}

/// 闸门里的 `SetEntityLookTarget.create(..., 8)`：先查它自己的记忆条件。
///
/// A gated `SetEntityLookTarget.create(..., 8)`: its own memory conditions come first.
fn gate_look_at(filter: LookFilter, cx: &mut Cx) -> bool {
    if cx.memories.has(LookTarget) || !cx.memories.has(NearestVisibleLivingEntities) {
        return false;
    }
    trigger_look_at(filter, 8.0, cx)
}

/// `DismountOrSkipMounting.create(8, wantsToStopRiding)`：载具（没有就看骑乘目标）死了、
/// 离开 8 格或者 `wantsToStopRiding`，就下来并忘掉骑乘目标。
///
/// `DismountOrSkipMounting.create(8, wantsToStopRiding)`: when the vehicle (else the ride
/// target) is dead, 8 or more blocks away or `wantsToStopRiding` holds, get off and forget
/// the ride target.
fn trigger_dismount_or_skip_mounting(cx: &mut Cx) -> bool {
    let Some(target) = cx.me.vehicle.or_else(|| cx.memories.entity(RideTarget)) else {
        return false;
    };
    let facts = ride_facts(&*cx.ctx, target);
    let valid = facts
        .as_ref()
        .is_some_and(|facts| facts.alive && facts.position.distance_to_sqr(cx.me.position) < 64.0);
    if valid
        && !facts
            .as_ref()
            .is_some_and(|facts| wants_to_stop_riding(cx, facts))
    {
        return false;
    }
    if cx.me.vehicle.is_some() {
        cx.ctx.emit(Command::MobStopRiding, cx.me);
    }
    cx.memories.erase(RideTarget);
    true
}

/// `PiglinAi.wantsToStopRiding`：载具是生物，且它不是幼年、死了、自己或它最近挨过打，
/// 或者它是没骑在别的东西上的猪灵。
///
/// `PiglinAi.wantsToStopRiding`: the vehicle is a mob and it is not a baby, is dead,
/// either of the two was hurt recently, or it is a piglin riding nothing.
fn wants_to_stop_riding(cx: &Cx, vehicle: &RideFacts) -> bool {
    let Some((kind, baby, hurt, riding)) = vehicle.mob else {
        return false;
    };
    let me_hurt = cx.memories.has(HurtBy);
    !baby || !vehicle.alive || me_hurt || hurt || (kind == MobType::Piglin && !riding)
}

/// `PiglinAi.isBabyRidingBaby`：自己是幼年，骑的是幼年猪灵或幼年疣猪兽。
///
/// `PiglinAi.isBabyRidingBaby`: a baby riding a baby piglin or a baby hoglin.
fn is_baby_riding_baby(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
    if !mob.is_baby() {
        return false;
    }
    let Some(vehicle) = me.vehicle else {
        return false;
    };
    ride_facts(ctx, vehicle)
        .and_then(|facts| facts.mob)
        .is_some_and(|(kind, baby, ..)| {
            baby && (kind == MobType::Piglin || kind.entity_type() == entity_type::HOGLIN)
        })
}

// ---- 弩 / crossbow ----

/// `CrossbowAttack.checkExtraStartConditions`：拿着弩、目标看得见、在弩的射程里。
fn crossbow_can_use(cx: &mut Cx) -> bool {
    let Some(target) = cx.memories.entity(AttackTarget) else {
        return false;
    };
    crossbow::is_holding(cx.mob)
        && sensor::visible_contains(cx, target)
        && is_within_attack_range(cx, target, 0)
}

/// `CrossbowAttack.tick`：看着目标，然后跑装填状态机。
fn crossbow_tick(state: &mut CrossbowState, cx: &mut Cx) {
    let Some(target) = cx.memories.entity(AttackTarget) else {
        return;
    };
    cx.memories
        .set(LookTarget, MemoryValue::Look(entity_tracker(target, true)));
    match state.stage {
        CrossbowStage::Uncharged => {
            let hand = crossbow::weapon_hand(cx.mob);
            crossbow::start_using(cx.me, cx.mob, cx.ctx, hand);
            state.stage = CrossbowStage::Charging;
            cx.mob.crossbow.charging = true;
        }
        CrossbowStage::Charging => {
            if !crossbow::is_using(cx.mob) {
                state.stage = CrossbowStage::Uncharged;
            }
            let weapon = crossbow::use_item(cx.mob);
            if crossbow::ticks_using(cx.mob) >= crossbow::charge_duration(&weapon) {
                crossbow::release_using(cx.me, cx.mob, cx.ctx);
                state.stage = CrossbowStage::Charged;
                state.attack_delay = 20 + cx.me.random.next_int_bounded(20);
                cx.mob.crossbow.charging = false;
            }
        }
        CrossbowStage::Charged => {
            state.attack_delay -= 1;
            if state.attack_delay == 0 {
                state.stage = CrossbowStage::ReadyToAttack;
            }
        }
        CrossbowStage::ReadyToAttack => {
            // `Piglin.performRangedAttack` → `performCrossbowAttack(target, 1.6)`。
            if let Some((combat, _)) = goals::target_view(&*cx.ctx, target) {
                crossbow::perform_crossbow_attack(cx.me, cx.mob, cx.ctx, combat, 1.6);
            }
            state.stage = CrossbowStage::Uncharged;
        }
    }
}

/// `BehaviorUtils.isWithinAttackRange(mob, target, margin)`：主手是能用的远程武器时看
/// `默认射程 - margin`（弩 8），否则看近战范围。
fn is_within_attack_range(cx: &mut Cx, target: EntityUid, margin: i32) -> bool {
    let main = cx.mob.equipment.get(EquipmentSlot::MainHand);
    if main.item == items::CROSSBOW {
        let Some(view) = sensor::living(cx, target) else {
            return false;
        };
        let range = f64::from(8 - margin);
        return cx.me.position.distance_to_sqr(view.position) < range * range;
    }
    goals::attack_candidate(cx.me, cx.mob, &*cx.ctx, target)
        .or_else(|| goals::target_view(&*cx.ctx, target).map(|(view, _)| view))
        .is_some_and(|combat| goals::within_melee_range(cx.me, cx.mob, combat, &*cx.ctx))
}

/// `MeleeAttack.isHoldingUsableNonMeleeWeapon`：`isHolding(canUseNonMeleeWeapon)`，猪灵是
/// 弩或带 `KINETIC_WEAPON` 的东西（长矛）。
fn holding_usable_non_melee_weapon(mob: &Mob) -> bool {
    if mob.mob_type != MobType::Piglin {
        return false;
    }
    [EquipmentSlot::MainHand, EquipmentSlot::OffHand]
        .into_iter()
        .any(|slot| can_use_non_melee_weapon(mob.equipment.get(slot)))
}

/// `Piglin.canUseNonMeleeWeapon`：弩，或者有 `KINETIC_WEAPON` 组件。
fn can_use_non_melee_weapon(stack: &ItemStack) -> bool {
    use mc_bamboo_protocol::components::defaults;
    !stack.is_empty()
        && (stack.item == items::CROSSBOW
            || defaults::resolve(
                stack.item,
                &stack.patch(),
                mc_bamboo_data::registries::data_component_type::KINETIC_WEAPON,
            )
            .is_some())
}

// ---- 传感器 / sensors ----

/// 一名玩家在猪灵眼里的两个标志。
#[derive(Debug, Clone, Copy, Default)]
struct PlayerFlags {
    /// `isWearingSafeArmor`。
    safe_armor: bool,
    /// `isPlayerHoldingLovedItem`。
    loved: bool,
    spectator: bool,
    creative: bool,
}

fn player_flags(ctx: &dyn EntityCtx) -> Vec<(EntityUid, PlayerFlags)> {
    let mut out = Vec::new();
    ctx.blocks().for_each_player(&mut |player| {
        out.push((player.uid, flags_of(player)));
    });
    out
}

fn flags_of(player: &PlayerView) -> PlayerFlags {
    PlayerFlags {
        safe_armor: player.piglin_safe_armor,
        loved: is_loved_item_id(player.main_hand) || is_loved_item_id(player.off_hand),
        spectator: player.spectator,
        creative: player.creative,
    }
}

/// `PiglinSpecificSensor.doTick`。
pub(super) fn sense_piglin_specific(cx: &mut Cx) {
    let repellent = find_nearest_repellent(cx.ctx.blocks(), cx.me.block_position());
    cx.memories
        .set_or_erase(NearestRepellent, repellent.map(MemoryValue::BlockPos));
    let players = player_flags(&*cx.ctx);
    let peaceful = cx.ctx.blocks().difficulty() == 0;
    let mut nemesis = None;
    let mut huntable_hoglin = None;
    let mut baby_hoglin = None;
    let mut zombified = None;
    let mut targetable_not_gold = None;
    let mut holding_wanted = None;
    let mut adult_hoglins = 0;
    let mut adult_piglins: Vec<EntityUid> = Vec::new();
    for view in visible_entities(cx) {
        let kind = view.mob_type.map(MobType::entity_type);
        if kind == Some(entity_type::HOGLIN) {
            if view.baby {
                if baby_hoglin.is_none() {
                    baby_hoglin = Some(view.uid);
                }
            } else {
                adult_hoglins += 1;
                if huntable_hoglin.is_none() && hoglin_can_be_hunted(&*cx.ctx, view.uid) {
                    huntable_hoglin = Some(view.uid);
                }
            }
        } else if view.mob_type == Some(MobType::PiglinBrute) {
            adult_piglins.push(view.uid);
        } else if view.mob_type == Some(MobType::Piglin) {
            // 幼年猪灵只记进一个没用上的局部变量。
            // Baby piglins only land in an unused local in vanilla.
            if !view.baby {
                adult_piglins.push(view.uid);
            }
        } else if view.player {
            let flags = players
                .iter()
                .find(|(uid, _)| *uid == view.uid)
                .map(|(_, flags)| *flags)
                .unwrap_or_default();
            // `LivingEntity.canAttack`：和平难度不打玩家，`canBeSeenAsEnemy` 排除创造和旁观。
            let can_attack = !peaceful && !flags.creative && !flags.spectator;
            if targetable_not_gold.is_none() && !flags.safe_armor && can_attack {
                targetable_not_gold = Some(view.uid);
            }
            if holding_wanted.is_none() && !flags.spectator && flags.loved {
                holding_wanted = Some(view.uid);
            }
        } else if nemesis.is_none()
            && matches!(
                view.mob_type,
                Some(MobType::WitherSkeleton | MobType::Wither)
            )
        {
            nemesis = Some(view.uid);
        } else if zombified.is_none() && is_zombified_type(view.mob_type) {
            zombified = Some(view.uid);
        }
    }
    let nearby = find_nearby_adult_piglins(cx);
    cx.memories
        .set_or_erase(NearestVisibleNemesis, nemesis.map(MemoryValue::Entity));
    cx.memories.set_or_erase(
        NearestVisibleHuntableHoglin,
        huntable_hoglin.map(MemoryValue::Entity),
    );
    cx.memories.set_or_erase(
        NearestVisibleBabyHoglin,
        baby_hoglin.map(MemoryValue::Entity),
    );
    cx.memories
        .set_or_erase(NearestVisibleZombified, zombified.map(MemoryValue::Entity));
    cx.memories.set_or_erase(
        NearestTargetablePlayerNotWearingGold,
        targetable_not_gold.map(MemoryValue::Entity),
    );
    cx.memories.set_or_erase(
        NearestPlayerHoldingWantedItem,
        holding_wanted.map(MemoryValue::Entity),
    );
    cx.memories
        .set(NearbyAdultPiglins, MemoryValue::Entities(nearby.into()));
    let count = adult_piglins.len() as i32;
    cx.memories.set(
        NearestVisibleAdultPiglins,
        MemoryValue::Entities(adult_piglins.into()),
    );
    cx.memories
        .set(VisibleAdultPiglinCount, MemoryValue::Int(count));
    cx.memories
        .set(VisibleAdultHoglinCount, MemoryValue::Int(adult_hoglins));
}

/// `PiglinBruteSpecificSensor.doTick`：最近的凋灵骷髅 / 凋灵当宿敌，附近成年猪灵。
pub(super) fn sense_brute_specific(cx: &mut Cx) {
    let nemesis = sensor::find_closest_visible(cx, &mut |view| {
        matches!(
            view.mob_type,
            Some(MobType::WitherSkeleton | MobType::Wither)
        )
    });
    let nearby = find_nearby_adult_piglins(cx);
    cx.memories
        .set_or_erase(NearestVisibleNemesis, nemesis.map(MemoryValue::Entity));
    cx.memories
        .set(NearbyAdultPiglins, MemoryValue::Entities(nearby.into()));
}

/// `NearestVisibleLivingEntities.findAll(e -> true)`：按距离顺序、逐个测视线。
fn visible_entities(cx: &mut Cx) -> Vec<LivingView> {
    let mut out = Vec::new();
    let _ = sensor::find_closest_visible(cx, &mut |view| {
        out.push(*view);
        false
    });
    // 上面那一遍只拿到了候选（过滤器恒假，视线没测）；逐个再测一次视线。
    // The pass above only collected candidates (the filter is always false, so no
    // sight test ran); test sight one by one now.
    out.into_iter()
        .filter(|view| sensor::visible_contains(cx, view.uid))
        .collect()
}

/// `PiglinAi.findNearbyAdultPiglins`：`NEAREST_LIVING_ENTITIES` 里成年的 `AbstractPiglin`。
fn find_nearby_adult_piglins(cx: &mut Cx) -> Vec<EntityUid> {
    let all: Vec<EntityUid> = cx
        .memories
        .entities(NearestLivingEntities)
        .map(<[EntityUid]>::to_vec)
        .unwrap_or_default();
    all.into_iter()
        .filter(|&uid| {
            sensor::living(cx, uid).is_some_and(|view| {
                matches!(view.mob_type, Some(MobType::Piglin | MobType::PiglinBrute)) && !view.baby
            })
        })
        .collect()
}

/// `PiglinSpecificSensor.findNearestRepellent`：曼哈顿距离 8（竖直 4）内的第一个
/// `#piglin_repellents`，灵魂营火要点着。
pub(super) fn find_nearest_repellent(view: &dyn BlockView, origin: BlockPos) -> Option<BlockPos> {
    super::hoglin_ai::within_box_by_manhattan(origin, (8, 4, 8), &mut |pos| {
        let state = view.block_state(pos);
        if !state.is_tagged(block_tags::PIGLIN_REPELLENTS) {
            return false;
        }
        if state.is(mc_bamboo_data::blocks::SOUL_CAMPFIRE) {
            return state.get(crate::state::LIT);
        }
        true
    })
}

/// `Hoglin.canBeHunted`：读疣猪兽公开状态里的 [`MobPublic::hoglin_can_be_hunted`]。
///
/// `Hoglin.canBeHunted`, read from the hoglin's public
/// [`MobPublic::hoglin_can_be_hunted`].
///
/// [`MobPublic::hoglin_can_be_hunted`]: super::MobPublic::hoglin_can_be_hunted
fn hoglin_can_be_hunted(ctx: &dyn EntityCtx, uid: EntityUid) -> bool {
    let mut can = false;
    ctx.with_other(uid, &mut |public| {
        if let KindPublic::Mob(mob) = &public.kind {
            can = mob.hoglin_can_be_hunted;
        }
    });
    can
}

/// `PiglinAi.isZombified`：僵尸猪灵或僵尸疣猪兽。
fn is_zombified_type(kind: Option<MobType>) -> bool {
    kind.is_some_and(|kind| {
        kind == MobType::ZombifiedPiglin || kind.entity_type() == entity_type::ZOGLIN
    })
}

// ---- 目标与愤怒 / targets and anger ----

thread_local! {
    /// 受伤路径里正在 tick、不在实体表里的攻击者，按伤害来源补出来的样子（官方这时直接拿
    /// 着攻击者对象）。只在 [`was_hurt_by`] 执行期间有值；同步落地的群体提醒也读它。
    ///
    /// The attacker on the hurt path when it is ticking and out of the entity table, rebuilt
    /// from the damage source (vanilla holds the attacker object itself). Set only while
    /// [`was_hurt_by`] runs; group alerts landing synchronously read it too.
    static TICKING_ATTACKER: std::cell::Cell<Option<TargetInfo>> =
        const { std::cell::Cell::new(None) };
}

/// 受伤路径上的 `Sensor.isEntityAttackableIgnoringLineOfSight(level, me, attacker)`：
/// 打得到就返回攻击者的 UUID。攻击者正在自己的 tick 里、不在实体表里时按伤害来源补出它。
///
/// `Sensor.isEntityAttackableIgnoringLineOfSight(level, me, attacker)` on the hurt path:
/// the attacker's UUID when it is attackable. An attacker ticking out of the entity table is
/// rebuilt from the damage source.
pub(super) fn attacker_uuid_if_attackable(
    me: &Entity,
    mob: &mut Mob,
    memories: &Memories,
    ctx: &dyn EntityCtx,
    attacker: EntityUid,
    source: &super::DamageSource,
) -> Option<[u8; 16]> {
    let _guard = if target_info(ctx, attacker).is_none() {
        let info = attacker_from_source(source, attacker, me)?;
        TICKING_ATTACKER.with(|cell| cell.set(Some(info)));
        Some(TickingAttackerGuard)
    } else {
        None
    };
    if !is_entity_attackable(me, mob, memories, ctx, attacker, false) {
        return None;
    }
    target_info(ctx, attacker)?.uuid
}

fn ticking_attacker(uid: EntityUid) -> Option<TargetInfo> {
    TICKING_ATTACKER
        .with(std::cell::Cell::get)
        .filter(|info| info.uid == uid)
}

/// 离开作用域时清掉 [`TICKING_ATTACKER`]。
///
/// Clears [`TICKING_ATTACKER`] when it goes out of scope.
struct TickingAttackerGuard;

impl Drop for TickingAttackerGuard {
    fn drop(&mut self) {
        TICKING_ATTACKER.with(|cell| cell.set(None));
    }
}

/// 从伤害来源补出攻击者：类型、UUID、出手时的位置。
///
/// The attacker rebuilt from the damage source: type, UUID and position when it struck.
fn attacker_from_source(
    source: &super::DamageSource,
    attacker: EntityUid,
    me: &Entity,
) -> Option<TargetInfo> {
    let entity_type = match source.attacker_type {
        Some(kind) => kind,
        None if source.attacker_is_player => entity_type::PLAYER,
        None => return None,
    };
    let position = source.position.unwrap_or(me.position);
    let eye = MobType::by_entity_type(entity_type).map_or(0.0, |kind| kind.dimensions(false).2);
    Some(TargetInfo {
        uid: attacker,
        uuid: source.attacker_uuid,
        entity_type,
        player: source.attacker_is_player,
        position,
        dead_or_dying: false,
        removed: false,
        spectator: false,
        creative: source.creative_player,
        invulnerable: false,
        eye_y: position.y + f64::from(eye),
    })
}

/// 一个实体当目标时需要的那几项。
///
/// What a target needs to expose.
#[derive(Debug, Clone, Copy)]
struct TargetInfo {
    uid: EntityUid,
    uuid: Option<[u8; 16]>,
    entity_type: i32,
    player: bool,
    position: Vec3,
    /// `isDeadOrDying()`：血量不大于 0。
    dead_or_dying: bool,
    removed: bool,
    spectator: bool,
    creative: bool,
    invulnerable: bool,
    eye_y: f64,
}

fn target_info(ctx: &dyn EntityCtx, uid: EntityUid) -> Option<TargetInfo> {
    let mut found = None;
    ctx.with_other(uid, &mut |public| {
        if let KindPublic::Mob(mob) = &public.kind {
            let (_, _, eye) = mob.mob_type.dimensions(mob.baby);
            found = Some(TargetInfo {
                uid,
                uuid: Some(public.uuid),
                entity_type: mob.mob_type.entity_type(),
                player: false,
                position: public.position,
                dead_or_dying: !mob.is_alive(),
                removed: public.removed,
                spectator: false,
                creative: false,
                invulnerable: mob.invulnerable,
                eye_y: public.position.y + f64::from(eye),
            });
        }
    });
    if found.is_some() {
        return found;
    }
    let Some(player) = ctx.blocks().player_by_uid(uid) else {
        return ticking_attacker(uid);
    };
    Some(TargetInfo {
        uid,
        uuid: player.uuid,
        entity_type: entity_type::PLAYER,
        player: true,
        position: player.position,
        dead_or_dying: !player.alive,
        removed: false,
        spectator: player.spectator,
        creative: player.creative,
        invulnerable: false,
        eye_y: player.eye_y(),
    })
}

/// 按维度 UUID 解析岛内可见活物。 / Resolve a locally visible living entity by its dimension UUID.
pub(super) fn living_by_uuid(ctx: &dyn EntityCtx, uuid: [u8; 16]) -> Option<EntityUid> {
    let uid = crate::entity::arrow::resolve_owner(ctx, uuid)?;
    (ctx.player(uid).is_some() || matches!(ctx.other(uid)?.kind, KindPublic::Mob(_))).then_some(uid)
}

/// `Mob.canAttack(target)`：和平难度不打玩家；`canBeSeenAsEnemy`：不无敌、活着、不是旁观
/// 或创造玩家。
fn mob_can_attack(ctx: &dyn EntityCtx, target: EntityUid) -> bool {
    let Some(info) = target_info(ctx, target) else {
        return false;
    };
    if info.player && ctx.blocks().difficulty() == 0 {
        return false;
    }
    !info.invulnerable && !info.dead_or_dying && !info.removed && !info.spectator && !info.creative
}

/// `Sensor.isEntityAttackable(IgnoringLineOfSight)`：`TargetingConditions.forCombat()`，
/// 距离是自己的跟随距离；当前攻击目标不测隐身。
pub(super) fn is_entity_attackable(
    me: &Entity,
    mob: &mut Mob,
    memories: &Memories,
    ctx: &dyn EntityCtx,
    target: EntityUid,
    line_of_sight: bool,
) -> bool {
    let Some(info) = target_info(ctx, target) else {
        return false;
    };
    if target == me.id || info.dead_or_dying || info.removed || info.spectator {
        return false;
    }
    if !mob_can_attack(ctx, target) {
        return false;
    }
    let range = mob.attributes.value(attribute::FOLLOW_RANGE);
    if range > 0.0 {
        let visibility = if memories.entity(AttackTarget) == Some(target) {
            1.0
        } else {
            let observer = mob.mob_type.entity_type();
            sensor::living_in(ctx, target, Some(observer))
                .map_or(1.0, |view| view.visibility_percent(ctx.blocks(), observer))
        };
        let limit = mth::java_max(range * visibility, 2.0);
        if me.position.distance_to_sqr(info.position) > limit * limit {
            return false;
        }
    }
    if line_of_sight {
        let eye = Vec3::new(info.position.x, info.eye_y, info.position.z);
        if !living::has_line_of_sight(me, mob, ctx.blocks(), target, eye) {
            return false;
        }
    }
    true
}

/// `PiglinAi.isNearZombified`：看得见的僵尸化生物在 6 格内。
fn is_near_zombified(me: &Entity, memories: &Memories, ctx: &dyn EntityCtx) -> bool {
    let Some(uid) = memories.entity(NearestVisibleZombified) else {
        return false;
    };
    target_info(ctx, uid).is_some_and(|info| me.position.distance_to_sqr(info.position) < 36.0)
}

/// `PiglinAi.findNearestValidAttackTarget`。
fn nearest_valid_attack_target(
    me: &Entity,
    mob: &mut Mob,
    memories: &Memories,
    ctx: &dyn EntityCtx,
) -> Option<EntityUid> {
    if is_near_zombified(me, memories, ctx) {
        return None;
    }
    if let Some(uuid) = memories.uuid(AngryAt)
        && let Some(uid) = living_by_uuid(ctx, uuid)
        && is_entity_attackable(me, mob, memories, ctx, uid, false)
    {
        return Some(uid);
    }
    if memories.has(UniversalAnger)
        && let Some(player) = memories.entity(NearestVisibleAttackablePlayer)
    {
        return Some(player);
    }
    if let Some(nemesis) = memories.entity(NearestVisibleNemesis) {
        return Some(nemesis);
    }
    if let Some(player) = memories.entity(NearestTargetablePlayerNotWearingGold)
        && is_entity_attackable(me, mob, memories, ctx, player, true)
    {
        return Some(player);
    }
    None
}

/// `PiglinBruteAi.findNearestValidAttackTarget`。
fn brute_nearest_valid_attack_target(
    me: &Entity,
    mob: &mut Mob,
    memories: &Memories,
    ctx: &dyn EntityCtx,
) -> Option<EntityUid> {
    if let Some(uuid) = memories.uuid(AngryAt)
        && let Some(uid) = living_by_uuid(ctx, uuid)
        && is_entity_attackable(me, mob, memories, ctx, uid, false)
    {
        return Some(uid);
    }
    if let Some(player) = memories.entity(NearestVisibleAttackablePlayer) {
        return Some(player);
    }
    memories.entity(NearestVisibleNemesis)
}

/// `PiglinAi.setAngerTarget`：打得了（不看视线）才记仇，600 刻；打的是疣猪兽且会打猎就
/// 停一阵不打猎；`universalAnger` 下打的是玩家就记普遍愤怒。蛮兵走同一条（它不会打猎）。
fn set_anger_target(
    me: &Entity,
    mob: &mut Mob,
    memories: &mut Memories,
    ctx: &mut dyn EntityCtx,
    target: EntityUid,
) {
    if !is_entity_attackable(me, mob, memories, &*ctx, target, false) {
        return;
    }
    let Some(info) = target_info(&*ctx, target) else {
        return;
    };
    let Some(uuid) = info.uuid else {
        return;
    };
    memories.erase(CantReachWalkTargetSince);
    memories.set_with_ttl(AngryAt, MemoryValue::Uuid(uuid), ANGER_DURATION);
    if info.entity_type == entity_type::HOGLIN && can_hunt(mob) {
        dont_kill_any_more_hoglins(memories, &*ctx);
    }
    if info.player && ctx.blocks().block_game_rules().universal_anger {
        memories.set_with_ttl(UniversalAnger, MemoryValue::Bool(true), ANGER_DURATION);
    }
}

/// `AbstractPiglin.canHunt`：猪灵是 `!cannotHunt`，蛮兵恒假。
fn can_hunt(mob: &Mob) -> bool {
    mob.mob_type == MobType::Piglin && !mob.piglin.cannot_hunt
}

/// `PiglinAi.dontKillAnyMoreHoglinsForAWhile`。
fn dont_kill_any_more_hoglins(memories: &mut Memories, ctx: &dyn EntityCtx) {
    let ttl = sample_level(ctx.blocks(), TIME_BETWEEN_HUNTS);
    memories.set_with_ttl(HuntedRecently, MemoryValue::Bool(true), ttl);
}

/// `PiglinAi.broadcastAngerTarget`：附近的成年猪灵逐个 `setAngerTargetIfCloserThanCurrent`。
fn broadcast_anger_target(
    me: &mut Entity,
    _mob: &Mob,
    memories: &Memories,
    ctx: &mut dyn EntityCtx,
    target: EntityUid,
) {
    let others: Vec<EntityUid> = memories
        .entities(NearbyAdultPiglins)
        .map(<[EntityUid]>::to_vec)
        .unwrap_or_default();
    if others.is_empty() {
        return;
    }
    ctx.emit(
        Command::PiglinAlert {
            others,
            alert: PiglinAlert::AngerIfCloser(target),
        },
        me,
    );
}

/// `PiglinAi.broadcastUniversalAnger`：附近的成年猪灵各自把看得见的最近可攻击玩家记仇。
fn broadcast_universal_anger(me: &mut Entity, memories: &Memories, ctx: &mut dyn EntityCtx) {
    let others: Vec<EntityUid> = memories
        .entities(NearbyAdultPiglins)
        .map(<[EntityUid]>::to_vec)
        .unwrap_or_default();
    if others.is_empty() {
        return;
    }
    ctx.emit(
        Command::PiglinAlert {
            others,
            alert: PiglinAlert::UniversalAnger,
        },
        me,
    );
}

/// `PiglinAi.setAngerTargetToNearestTargetablePlayerIfFound`。
fn set_anger_target_to_nearest_player(
    me: &Entity,
    mob: &mut Mob,
    memories: &mut Memories,
    ctx: &mut dyn EntityCtx,
    fallback: EntityUid,
) {
    let target = memories
        .entity(NearestVisibleAttackablePlayer)
        .unwrap_or(fallback);
    set_anger_target(me, mob, memories, ctx, target);
}

/// 发给别的猪灵的群体提醒。在落地那一刻对着它们自己的状态算。
///
/// A group alert sent to other piglins, evaluated against their own state when it lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PiglinAlert {
    /// `setAngerTargetIfCloserThanCurrent(target)`（疣猪兽目标且不打猎的跳过）。
    AngerIfCloser(EntityUid),
    /// `broadcastUniversalAnger` 那一份。
    UniversalAnger,
    /// `retreatFromNearestTarget(target)`。
    Retreat(EntityUid),
    /// `StartHuntingHoglin` 里给每个看得见的成年猪灵 `dontKillAnyMoreHoglinsForAWhile`。
    DontHuntForAWhile,
}

// ---- 看金子、以物易物 / admiring and bartering ----

/// `PiglinAi.isLovedItem`：`#piglin_loved`。
pub fn is_loved_item(stack: &ItemStack) -> bool {
    !stack.is_empty() && is_loved_item_id(stack.item)
}

fn is_loved_item_id(item: i32) -> bool {
    item != 0 && crate::state::item_is_tagged(item, item_tags::PIGLIN_LOVED)
}

fn is_barter_currency(stack: &ItemStack) -> bool {
    !stack.is_empty() && stack.item == items::GOLD_INGOT
}

fn is_food(stack: &ItemStack) -> bool {
    !stack.is_empty() && crate::state::item_is_tagged(stack.item, item_tags::PIGLIN_FOOD)
}

fn not_holding_loved_item_in_off_hand(mob: &Mob) -> bool {
    let offhand = mob.equipment.get(EquipmentSlot::OffHand);
    offhand.is_empty() || !is_loved_item(offhand)
}

/// `PiglinAi.initMemories`：`HUNTED_RECENTLY` 记 600–2400 刻（`finalizeSpawn` 的随机源）。
pub(super) fn init_memories(mob: &mut Mob, random: &dyn crate::random::RandomSource) {
    let ttl = i64::from(random.next_int(TIME_BETWEEN_HUNTS.1 - TIME_BETWEEN_HUNTS.0 + 1))
        + i64::from(TIME_BETWEEN_HUNTS.0);
    if let Some(brain) = mob.brain.as_mut() {
        brain
            .memories
            .set_with_ttl(HuntedRecently, MemoryValue::Bool(true), ttl);
    }
}

/// `Piglin.wantsToPickUp`：`mobGriefing`、能捡东西，再走 `PiglinAi.wantsToPickup`；
/// 蛮兵只捡金斧（再走 `Mob.wantsToPickUp`，恒真）。
///
/// 大脑在 tick 时被取出来了，所以记忆由调用方给（传感器给自己的，别处给 `None` 就读
/// 生物身上的）。
///
/// The brain is taken out while ticking, so the caller passes the memories (the sensor
/// passes its own; `None` reads the ones on the mob).
pub(super) fn wants_to_pick_up(
    mob: &Mob,
    memories: Option<&Memories>,
    stack: &ItemStack,
    mob_griefing: bool,
) -> bool {
    if mob.mob_type == MobType::PiglinBrute {
        return stack.item == items::GOLDEN_AXE;
    }
    if !mob_griefing || !mob.can_pick_up_loot {
        return false;
    }
    let memories = memories.or_else(|| mob.brain.as_ref().map(|brain| &brain.memories));
    let has = |kind| memories.is_some_and(|memories| memories.has(kind));
    if mob.is_baby()
        && crate::state::item_is_tagged(stack.item, item_tags::IGNORED_BY_PIGLIN_BABIES)
    {
        return false;
    }
    if crate::state::item_is_tagged(stack.item, item_tags::PIGLIN_REPELLENTS) {
        return false;
    }
    if has(AdmiringDisabled) && has(AttackTarget) {
        return false;
    }
    if is_barter_currency(stack) {
        return not_holding_loved_item_in_off_hand(mob);
    }
    let can_add = mob.piglin.inventory.can_add_item(stack);
    if stack.item == items::GOLD_NUGGET {
        return can_add;
    }
    if is_food(stack) {
        return !has(AteRecently) && can_add;
    }
    if is_loved_item(stack) {
        return not_holding_loved_item_in_off_hand(mob) && can_add;
    }
    super::equipment::can_replace_current_item_for(mob, stack)
}

/// `Piglin.pickUpItem` → `PiglinAi.pickUpItem`：停下脚步；金粒整堆拿走，别的拿一个；
/// 喜欢的拿到副手开始看，没吃过的吃的吃掉，否则能装备就装备、装不上放背包。
/// 返回拿走了几个（落地时从掉落物里扣）。
///
/// `Piglin.pickUpItem` → `PiglinAi.pickUpItem`: stop walking; gold nuggets are taken whole,
/// anything else one at a time; loved items go to the off hand to be admired, uneaten food
/// is eaten, otherwise the item is equipped if possible or stored. Returns how many were
/// taken (deducted from the item when the command lands).
pub(super) fn pick_up_item(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    stack: &ItemStack,
) -> i32 {
    if mob.mob_type == MobType::PiglinBrute {
        // `Mob.pickUpItem`：能装备就装备，拿走装上的那么多。
        return equip_item_if_possible(me, mob, ctx, stack.clone()).count;
    }
    let Some(mut brain) = mob.brain.take() else {
        return 0;
    };
    // `stopWalking`。
    brain.memories.erase(WalkTarget);
    mob.navigation.stop();
    let (taken, count) = if stack.item == items::GOLD_NUGGET {
        (stack.clone(), stack.count)
    } else {
        let mut one = stack.clone();
        one.count = 1;
        (one, 1)
    };
    if is_loved_item(&taken) {
        brain.memories.erase(TimeTryingToReachAdmireItem);
        hold_in_offhand(me, mob, ctx, taken);
        admire_gold_item(&mut brain.memories);
    } else if is_food(&taken) && !brain.memories.has(AteRecently) {
        brain
            .memories
            .set_with_ttl(AteRecently, MemoryValue::Bool(true), EAT_COOLDOWN);
    } else {
        let equipped = equip_item_if_possible(me, mob, ctx, taken.clone());
        if equipped.is_empty() {
            put_in_inventory(me, mob, &brain.memories, ctx, taken);
        }
    }
    mob.brain = Some(brain);
    count
}

/// `PiglinAi.holdInOffhand`：副手已有东西先扔在脚下，再 `Piglin.holdInOffHand`
/// （必掉；不是金锭才 `setPersistenceRequired`）。
fn hold_in_offhand(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, stack: ItemStack) {
    let old_offhand = mob.equipment.get(EquipmentSlot::OffHand).clone();
    if !old_offhand.is_empty() {
        piglin::spawn_at_location(me, ctx, old_offhand.clone());
    }
    let barter = is_barter_currency(&stack);
    // 扔出去的旧副手还在槽里，`onEquipItem` 拿它和新的比。
    // The dropped old off-hand stack is still in the slot for `onEquipItem` to compare.
    living::on_equip_item(me, mob, ctx, EquipmentSlot::OffHand, &old_offhand, &stack);
    set_item_slot_and_drop_when_killed(mob, EquipmentSlot::OffHand, stack);
    if !barter {
        mob.persistence_required = true;
    }
}

/// `Mob.equipItemIfPossible`：换下来的旧件按掉落几率先 `spawnAtLocation`，再走
/// `setItemSlotAndDropWhenKilled` 里的 `onEquipItem`（装备声的 `nextLong`、游戏事件）。
/// 返回装上的那堆，装不上是空堆。
///
/// `Mob.equipItemIfPossible`: the replaced item is spawned by its drop chance first, then
/// the `onEquipItem` inside `setItemSlotAndDropWhenKilled` (the equip sound's `nextLong`
/// and the game event). Returns the equipped stack, empty when nothing fits.
fn equip_item_if_possible(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    stack: ItemStack,
) -> ItemStack {
    let previous = mob.equipment.clone();
    let Some((slot, limited, dropped)) = mob.equip_item_if_possible_in(&mut me.random, stack)
    else {
        return ItemStack::empty();
    };
    if let Some(dropped) = dropped {
        piglin::spawn_at_location(me, ctx, dropped);
    }
    living::on_equip_item(me, mob, ctx, slot, previous.get(slot), &limited);
    limited
}

/// `Mob.setItemSlotAndDropWhenKilled`：放进槽里，掉落率设成必掉。
fn set_item_slot_and_drop_when_killed(mob: &mut Mob, slot: EquipmentSlot, stack: ItemStack) {
    mob.equipment.set(slot, stack);
    mob.equipment
        .set_drop_chance(slot, super::equipment::GUARANTEED_DROP_CHANCE);
}

/// `PiglinAi.admireGoldItem`：`ADMIRING_ITEM` 记 119 刻。
fn admire_gold_item(memories: &mut Memories) {
    memories.set_with_ttl(AdmiringItem, MemoryValue::Bool(true), ADMIRE_DURATION);
}

/// `PiglinAi.putInInventory`：放进背包，放不下的朝附近随机一格扔出去。
fn put_in_inventory(
    me: &mut Entity,
    mob: &mut Mob,
    memories: &Memories,
    ctx: &mut dyn EntityCtx,
    stack: ItemStack,
) {
    let rest = mob.piglin.inventory.add_item(stack);
    let _ = memories;
    throw_items_toward_random_pos(me, mob, ctx, vec![rest]);
}

/// `PiglinAi.stopHoldingOffHandItem(barter)`。
pub(super) fn stop_holding_off_hand_item(
    me: &mut Entity,
    mob: &mut Mob,
    memories: &Memories,
    ctx: &mut dyn EntityCtx,
    barter: bool,
) {
    let offhand = mob.equipment.get(EquipmentSlot::OffHand).clone();
    mob.equipment
        .set(EquipmentSlot::OffHand, ItemStack::empty());
    // `setItemInHand(OFF_HAND, EMPTY)` 的 `onEquipItem`。 / `onEquipItem` of clearing the off hand.
    living::on_equip_item(
        me,
        mob,
        ctx,
        EquipmentSlot::OffHand,
        &offhand,
        &ItemStack::empty(),
    );
    if !mob.is_baby() {
        let currency = is_barter_currency(&offhand);
        if barter && currency {
            throw_barter_items(me, mob, memories, ctx);
        } else if !currency {
            let equipped = equip_item_if_possible(me, mob, ctx, offhand.clone());
            if equipped.is_empty() {
                put_in_inventory(me, mob, memories, ctx, offhand);
            }
        }
    } else {
        let equipped = equip_item_if_possible(me, mob, ctx, offhand.clone());
        if equipped.is_empty() {
            let main = mob.equipment.get(EquipmentSlot::MainHand).clone();
            if is_loved_item(&main) {
                put_in_inventory(me, mob, memories, ctx, main.clone());
            } else {
                throw_items(me, mob, memories, ctx, vec![main.clone()]);
            }
            // `Piglin.holdInMainHand`：必掉，`setPersistenceRequired`。扔掉的主手还在槽里，
            // `onEquipItem` 拿它和副手那件比。
            // `Piglin.holdInMainHand`: guaranteed drop and `setPersistenceRequired`. The
            // thrown main-hand stack stays in the slot for `onEquipItem` to compare.
            living::on_equip_item(me, mob, ctx, EquipmentSlot::MainHand, &main, &offhand);
            set_item_slot_and_drop_when_killed(mob, EquipmentSlot::MainHand, offhand);
            mob.persistence_required = true;
        }
    }
}

/// `PiglinAi.cancelAdmiring`：还在看、副手有东西，就扔在脚下、清空副手。
pub(super) fn cancel_admiring(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let admiring = mob
        .brain
        .as_ref()
        .is_some_and(|brain| brain.memories.has(AdmiringItem));
    let offhand = mob.equipment.get(EquipmentSlot::OffHand).clone();
    if admiring && !offhand.is_empty() {
        piglin::spawn_at_location(me, ctx, offhand.clone());
        mob.equipment
            .set(EquipmentSlot::OffHand, ItemStack::empty());
        living::on_equip_item(
            me,
            mob,
            ctx,
            EquipmentSlot::OffHand,
            &offhand,
            &ItemStack::empty(),
        );
    }
}

/// `PiglinAi.throwItems`：看得见最近的玩家就朝他扔，否则朝附近随机一格。
fn throw_items(
    me: &mut Entity,
    mob: &mut Mob,
    memories: &Memories,
    ctx: &mut dyn EntityCtx,
    stacks: Vec<ItemStack>,
) {
    if let Some(player) = memories.entity(NearestVisiblePlayer)
        && let Some(view) = ctx.blocks().player_by_uid(player)
    {
        throw_items_toward(me, mob, ctx, stacks, view.position);
    } else {
        throw_items_toward_random_pos(me, mob, ctx, stacks);
    }
}

/// `PiglinAi.throwItemsTowardRandomPos`：`LandRandomPos.getPos(4, 2)`，找不到就朝自己。
fn throw_items_toward_random_pos(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    stacks: Vec<ItemStack>,
) {
    let target = goals::land_random_pos(me, mob, ctx.blocks(), 4, 2).unwrap_or(me.position);
    throw_items_toward(me, mob, ctx, stacks, target);
}

/// `PiglinAi.throwItemsTowardPos`：非空才挥手，逐件 `BehaviorUtils.throwItem(pos + (0, 1, 0))`。
fn throw_items_toward(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    stacks: Vec<ItemStack>,
    target: Vec3,
) {
    if !stacks.is_empty() {
        super::swing::toss(me.tick_count, mob);
    }
    let aim = target.add(Vec3::new(0.0, 1.0, 0.0));
    for stack in stacks {
        if stack.is_empty() {
            continue;
        }
        ctx.emit(throw_command(me, mob, stack, aim), me);
    }
}

/// `BehaviorUtils.throwItem(entity, stack, pos)`：从眼睛下方 0.3 格扔出，速度是朝目标的
/// 单位向量乘 `(0.3, 0.3, 0.3)`（float 0.3 转 double）。
fn throw_command(me: &Entity, mob: &Mob, stack: ItemStack, aim: Vec3) -> Command {
    let eye_y = me.position.y + f64::from(mob.eye_height);
    let origin = Vec3::new(me.position.x, eye_y - f64::from(0.3_f32), me.position.z);
    let speed = f64::from(0.3_f32);
    let delta = aim
        .subtract(me.position)
        .normalize()
        .multiply(speed, speed, speed);
    Command::ThrowItem {
        thrower: me.uuid,
        stack,
        position: origin,
        delta,
    }
}

/// `getBarterResponseItems` + `throwItems`：落地那一刻按 `gameplay/piglin_bartering`
/// 抽战利品，再朝看得见的最近玩家（或附近随机一格）扔出去。
fn throw_barter_items(
    me: &mut Entity,
    mob: &mut Mob,
    memories: &Memories,
    ctx: &mut dyn EntityCtx,
) {
    let player = memories
        .entity(NearestVisiblePlayer)
        .and_then(|uid| ctx.blocks().player_by_uid(uid));
    let target = match player {
        Some(view) => view.position,
        None => goals::land_random_pos(me, mob, ctx.blocks(), 4, 2).unwrap_or(me.position),
    };
    let request = super::EntityLootRequest::new(BARTER_LOOT_TABLE, me, mob, None);
    if !ctx.with_world(&mut |world| {
        apply_barter(world, me, mob, request.clone(), target);
    }) {
        ctx.emit(Command::PiglinBarter { request, target }, me);
    }
}

/// `BuiltInLootTables.PIGLIN_BARTERING`。
pub const BARTER_LOOT_TABLE: &str = "minecraft:gameplay/piglin_bartering";

/// 落地 [`Command::PiglinBarter`]：抽表、逐件扔出。
pub(crate) fn apply_barter(
    world: &mut crate::World<'_>,
    me: &Entity,
    mob: &mut Mob,
    request: super::EntityLootRequest,
    target: Vec3,
) {
    let position = request.origin;
    let thrower = me.uuid;
    let eye_y = position.y + f64::from(mob.eye_height);
    let stacks = world.entity_loot_drops(request);
    use crate::entity::hooks::{self, EntityEvent, Subject};
    let hooks = world.level().entity_hooks();
    if hooks.mask & hooks::BARTER != 0
        && hooks.notify(
            Subject::of(me, super::MobType::Piglin.entity_type()),
            EntityEvent::Barter(stacks.len() as i32),
        )
    {
        return;
    }
    // `throwItems`：`piglin.swing(OFF_HAND)`，列表非空才挥。
    // `throwItems`: `piglin.swing(OFF_HAND)` when the list is not empty.
    if !stacks.is_empty() {
        super::swing::toss(me.tick_count, mob);
    }
    let aim = target.add(Vec3::new(0.0, 1.0, 0.0));
    let origin = Vec3::new(position.x, eye_y - f64::from(0.3_f32), position.z);
    let speed = f64::from(0.3_f32);
    for stack in stacks {
        if stack.is_empty() {
            continue;
        }
        let delta = aim
            .subtract(position)
            .normalize()
            .multiply(speed, speed, speed);
        world.spawn_entity(super::villager::thrown_item(origin, stack, delta, thrower));
    }
}

/// `Piglin.mobInteract` → `PiglinAi.mobInteract`：拿着金锭、能看（成年、没在看、没被打过）
/// 就 `consumeAndReturn(1, player)` 收下一个、拿到副手开始看、停下脚步；副手原有的东西
/// 扔在脚下。
///
/// `Piglin.mobInteract` → `PiglinAi.mobInteract`: an adult that is not admiring or
/// disabled takes one gold ingot with `consumeAndReturn(1, player)`, holds it in the off
/// hand to admire and stops walking; whatever was in the off hand is dropped.
pub(super) fn interact(
    me: &Entity,
    mob: &mut Mob,
    req: &super::interact::MobInteractRequest,
) -> Option<super::interact::MobInteraction> {
    if !can_admire(mob, &req.held) {
        return None;
    }
    let mut brain = mob.brain.take()?;
    let old = mob.equipment.get(EquipmentSlot::OffHand).clone();
    let mut one = req.held.clone();
    one.count = 1;
    // `holdInOffHand` 的 `onEquipItem`：金锭不能穿戴，`UNEQUIP`。
    // `onEquipItem` of `holdInOffHand`: a gold ingot is not equippable, so `UNEQUIP`.
    let game_events = living::equip_event_kind(me, &old, &one)
        .map(|event| vec![(event, false)])
        .unwrap_or_default();
    set_item_slot_and_drop_when_killed(mob, EquipmentSlot::OffHand, one);
    admire_gold_item(&mut brain.memories);
    brain.memories.erase(WalkTarget);
    mob.navigation.stop();
    mob.brain = Some(brain);
    Some(super::interact::MobInteraction {
        result: crate::InteractionResult::Success,
        shrink_held: true,
        drop_stack: (!old.is_empty()).then_some(old),
        drop_offset: Vec3::new(0.0, 0.0, 0.0),
        game_events,
        ..super::interact::MobInteraction::pass()
    })
}

/// `Piglin.mobInteract` 在客户端那一支的结果（服务端不用）：这里只给交互层判断要不要
/// 扣玩家的物品。
///
/// Whether a held item would be accepted; the interaction layer uses it to decide on
/// consuming the player's item.
pub fn can_admire(mob: &Mob, held: &ItemStack) -> bool {
    let memories = mob.brain.as_ref().map(|brain| &brain.memories);
    let has = |kind| memories.is_some_and(|memories| memories.has(kind));
    mob.mob_type == MobType::Piglin
        && !has(AdmiringDisabled)
        && !has(AdmiringItem)
        && !mob.is_baby()
        && is_barter_currency(held)
}

// ---- 被打 / getting hurt ----

/// `PiglinAi.wasHurtBy` / `PiglinBruteAi.wasHurtBy`：攻击者是 `LivingEntity` 时。
pub(super) fn was_hurt_by(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    attacker: EntityUid,
    source: &super::DamageSource,
) {
    // 打它的生物正在自己的 tick 里出手、不在实体表里时，从伤害来源补出它。
    // A mob striking during its own tick is out of the entity table; rebuild it from the
    // damage source.
    let (info, _guard) = match target_info(&*ctx, attacker) {
        Some(info) => (info, None),
        None => {
            let Some(info) = attacker_from_source(source, attacker, me) else {
                return;
            };
            TICKING_ATTACKER.with(|cell| cell.set(Some(info)));
            (info, Some(TickingAttackerGuard))
        }
    };
    let Some(mut brain) = mob.brain.take() else {
        return;
    };
    if mob.mob_type == MobType::PiglinBrute {
        if !matches!(
            info.entity_type,
            entity_type::PIGLIN | entity_type::PIGLIN_BRUTE
        ) {
            maybe_retaliate(me, mob, &mut brain, ctx, attacker, &info);
        }
        mob.brain = Some(brain);
        return;
    }
    if info.entity_type == entity_type::PIGLIN {
        mob.brain = Some(brain);
        return;
    }
    if !mob.equipment.get(EquipmentSlot::OffHand).is_empty() {
        stop_holding_off_hand_item(me, mob, &brain.memories, ctx, false);
    }
    brain.memories.erase(CelebrateLocation);
    brain.memories.erase(Dancing);
    brain.memories.erase(AdmiringItem);
    if info.player {
        brain.memories.set_with_ttl(
            AdmiringDisabled,
            MemoryValue::Bool(true),
            ADMIRING_DISABLED_AFTER_HIT,
        );
    }
    // `getAvoidTarget(piglin).ifPresent(...)`：躲的对象和攻击者不是一类就不躲了。
    if let Some(avoid) = brain.memories.entity(AvoidTarget)
        && target_info(&*ctx, avoid).is_some_and(|other| other.entity_type != info.entity_type)
    {
        brain.memories.erase(AvoidTarget);
    }
    if mob.is_baby() {
        brain.memories.set_with_ttl(
            AvoidTarget,
            MemoryValue::Entity(attacker),
            BABY_FLEE_DURATION,
        );
        if is_entity_attackable(me, mob, &brain.memories, &*ctx, attacker, false) {
            broadcast_anger_target(me, mob, &brain.memories, ctx, attacker);
        }
        mob.brain = Some(brain);
        return;
    }
    if info.entity_type == entity_type::HOGLIN && hoglins_outnumber_piglins(&brain.memories) {
        set_avoid_target_and_dont_hunt(&mut brain.memories, &*ctx, attacker);
        let others: Vec<EntityUid> = brain
            .memories
            .entities(NearestVisibleAdultPiglins)
            .map(<[EntityUid]>::to_vec)
            .unwrap_or_default();
        if !others.is_empty() {
            ctx.emit(
                Command::PiglinAlert {
                    others,
                    alert: PiglinAlert::Retreat(attacker),
                },
                me,
            );
        }
        mob.brain = Some(brain);
        return;
    }
    maybe_retaliate(me, mob, &mut brain, ctx, attacker, &info);
    mob.brain = Some(brain);
}

/// `PiglinAi.maybeRetaliate`：在躲就算了；打不了（不看视线）就算了；比当前攻击目标远
/// 4 格以上也算了；玩家且 `universalAnger` 迁怒所有玩家，否则记仇并叫上同伴。
fn maybe_retaliate(
    me: &mut Entity,
    mob: &mut Mob,
    brain: &mut Brain,
    ctx: &mut dyn EntityCtx,
    attacker: EntityUid,
    info: &TargetInfo,
) {
    if brain.is_active(Activity::Avoid) {
        return;
    }
    if !is_entity_attackable(me, mob, &brain.memories, &*ctx, attacker, false) {
        return;
    }
    if let Some(current) = brain.memories.entity(AttackTarget)
        && let Some(current) = target_info(&*ctx, current)
    {
        let to_current = me.position.distance_to_sqr(current.position);
        let to_attacker = me.position.distance_to_sqr(info.position);
        if to_attacker > to_current + 16.0 {
            return;
        }
    }
    if info.player && ctx.blocks().block_game_rules().universal_anger {
        set_anger_target_to_nearest_player(me, mob, &mut brain.memories, ctx, attacker);
        broadcast_universal_anger(me, &brain.memories, ctx);
    } else {
        set_anger_target(me, mob, &mut brain.memories, ctx, attacker);
        broadcast_anger_target(me, mob, &brain.memories, ctx, attacker);
    }
}

/// `hoglinsOutnumberPiglins`：看得见的成年疣猪兽比成年猪灵（加自己）多。
fn hoglins_outnumber_piglins(memories: &Memories) -> bool {
    let piglins = memories.int(VisibleAdultPiglinCount).unwrap_or(0) + 1;
    let hoglins = memories.int(VisibleAdultHoglinCount).unwrap_or(0);
    hoglins > piglins
}

/// `setAvoidTargetAndDontHuntForAWhile`。
fn set_avoid_target_and_dont_hunt(memories: &mut Memories, ctx: &dyn EntityCtx, target: EntityUid) {
    memories.erase(AngryAt);
    memories.erase(AttackTarget);
    memories.erase(WalkTarget);
    let ttl = sample_level(ctx.blocks(), RETREAT_DURATION);
    memories.set_with_ttl(AvoidTarget, MemoryValue::Entity(target), ttl);
    dont_kill_any_more_hoglins(memories, ctx);
}

/// `wantsToStopFleeing`：没在躲；躲的是疣猪兽而自己这边不少于它们；躲的是僵尸化生物
/// 而它已经不是看得见的那一只。
fn wants_to_stop_fleeing(cx: &mut Cx) -> bool {
    let Some(avoid) = cx.memories.entity(AvoidTarget) else {
        return true;
    };
    let Some(info) = target_info(&*cx.ctx, avoid) else {
        return false;
    };
    if info.entity_type == entity_type::HOGLIN {
        return !hoglins_outnumber_piglins(cx.memories);
    }
    if info.entity_type == entity_type::ZOMBIFIED_PIGLIN || info.entity_type == entity_type::ZOGLIN
    {
        return cx.memories.entity(NearestVisibleZombified) != Some(avoid);
    }
    false
}

/// 落地 [`Command::PiglinAlert`]：对每一只还在、还活着的猪灵按它自己的状态算。
pub(crate) fn apply_alert(world: &mut crate::World<'_>, others: &[EntityUid], alert: PiglinAlert) {
    for &other in others {
        let is_piglin = world.entity(other).is_some_and(|entity| {
            !entity.removed
                && entity
                    .kind
                    .mob()
                    .is_some_and(|mob| piglin::is_piglin(mob.mob_type) && mob.brain.is_some())
        });
        if is_piglin {
            apply_alert_to(world, other, alert);
        }
    }
}

fn apply_alert_to(world: &mut crate::World<'_>, other: EntityUid, alert: PiglinAlert) {
    // 先在世界里读出目标的样子，再改这只猪灵自己。
    // Read the target from the world first, then change this piglin.
    let view = AlertView::new(world, other, alert);
    world.with_listed_entity_mut(other, &mut |entity| {
        let position = entity.position;
        let id = entity.id;
        entity.with_mob(|_, mob| {
            let Some(brain) = mob.brain.as_mut() else {
                return;
            };
            view.apply(
                id,
                position,
                mob.mob_type,
                &mob.piglin,
                &mob.attributes,
                &mut brain.memories,
            );
        });
    });
}

/// 群体提醒落地时用到的目标快照。
struct AlertView {
    alert: PiglinAlert,
    target: Option<AlertTarget>,
    /// `UniversalAnger`：这只猪灵看得见的最近可攻击玩家。
    current_anger: Option<AlertTarget>,
    current_attack: Option<AlertTarget>,
    current_avoid: Option<AlertTarget>,
    peaceful: bool,
    universal_anger: bool,
    hunt_ttl: Option<i64>,
    retreat_ttl: Option<i64>,
}

#[derive(Clone, Copy)]
struct AlertTarget {
    uid: EntityUid,
    uuid: Option<[u8; 16]>,
    entity_type: i32,
    player: bool,
    position: Vec3,
    alive: bool,
    spectator: bool,
    creative: bool,
    invulnerable: bool,
    visibility: f64,
}

impl AlertTarget {
    fn read(world: &crate::World<'_>, uid: EntityUid, observer: Option<i32>) -> Option<Self> {
        if let Some(player) = goals::player_by_uid(world, uid) {
            return Some(Self {
                uid,
                uuid: player.uuid,
                entity_type: entity_type::PLAYER,
                player: true,
                position: player.position,
                alive: player.alive,
                spectator: player.spectator,
                creative: player.creative,
                invulnerable: false,
                visibility: observer.map_or_else(
                    || player.base_visibility_percent(),
                    |observer| player.visibility_percent(world, observer),
                ),
            });
        }
        let Some(entity) = world.entity(uid) else {
            return ticking_attacker(uid).map(Self::from_info);
        };
        let mob = entity.kind.mob()?;
        Some(Self {
            uid,
            uuid: Some(entity.uuid),
            entity_type: mob.mob_type.entity_type(),
            player: false,
            position: entity.position,
            alive: !entity.removed && mob.health > 0.0,
            spectator: false,
            creative: false,
            invulnerable: mob.invulnerable,
            visibility: super::equipment::visibility_with_equipment(
                1.0,
                observer,
                super::equipment::SLOTS
                    .into_iter()
                    .map(|slot| (slot, mob.equipment.get(slot))),
            ),
        })
    }

    /// 正在 tick 的攻击者（[`TICKING_ATTACKER`]）的那一份。
    ///
    /// The ticking attacker's view ([`TICKING_ATTACKER`]).
    fn from_info(info: TargetInfo) -> Self {
        Self {
            uid: info.uid,
            uuid: info.uuid,
            entity_type: info.entity_type,
            player: info.player,
            position: info.position,
            alive: !info.dead_or_dying && !info.removed,
            spectator: info.spectator,
            creative: info.creative,
            invulnerable: info.invulnerable,
            visibility: 1.0,
        }
    }

    fn by_uuid(world: &crate::World<'_>, uuid: [u8; 16], observer: Option<i32>) -> Option<Self> {
        for player in world.player_views() {
            if player.uuid == Some(uuid) {
                return Self::read(world, player.uid, observer);
            }
        }
        if let Some(uid) = world.level().entities_table().uid_by_uuid(&uuid) {
            return Self::read(world, uid, observer);
        }
        // 正在 tick 的攻击者已经从表里取出，登记表找得到编号、表里读不到行。
        // The ticking attacker is out of the table: the registry knows its ID but the
        // row cannot be read.
        TICKING_ATTACKER
            .with(std::cell::Cell::get)
            .filter(|info| info.uuid == Some(uuid))
            .map(Self::from_info)
    }
}

impl AlertView {
    fn new(world: &crate::World<'_>, other: EntityUid, alert: PiglinAlert) -> Self {
        let entity = world.entity(other);
        let mob = entity.as_ref().and_then(|entity| entity.kind.mob());
        let observer = mob.map(|mob| mob.mob_type.entity_type());
        let memories = mob
            .and_then(|mob| mob.brain.as_ref())
            .map(|brain| brain.memories.clone());
        let read_entity = |kind: MemoryType| {
            memories
                .as_ref()
                .and_then(|memories| memories.entity(kind))
                .and_then(|uid| AlertTarget::read(world, uid, observer))
        };
        let target = match alert {
            PiglinAlert::AngerIfCloser(uid) | PiglinAlert::Retreat(uid) => {
                AlertTarget::read(world, uid, observer)
            }
            PiglinAlert::UniversalAnger => read_entity(NearestVisibleAttackablePlayer),
            PiglinAlert::DontHuntForAWhile => None,
        };
        let current_anger = memories
            .as_ref()
            .and_then(|memories| memories.uuid(AngryAt))
            .and_then(|uuid| AlertTarget::by_uuid(world, uuid, observer));
        let rules = world.block_game_rules();
        // 随机数按官方先后取：不打猎的时长、撤退的时长。
        // Random draws in vanilla order: the no-hunt and retreat durations.
        let mut view = Self {
            alert,
            target,
            current_anger,
            current_attack: read_entity(AttackTarget),
            current_avoid: read_entity(AvoidTarget),
            peaceful: BlockView::difficulty(world) == 0,
            universal_anger: rules.universal_anger,
            hunt_ttl: None,
            retreat_ttl: None,
        };
        view.draw(world, other);
        view
    }

    /// 在改记忆之前，把这只猪灵这一步要用的世界随机数按官方顺序取好。
    fn draw(&mut self, world: &crate::World<'_>, other: EntityUid) {
        let Some(entity) = world.entity(other) else {
            return;
        };
        let Some(mob) = entity.kind.mob() else {
            return;
        };
        let random = world.random();
        let sample = |(min, max): (i32, i32)| i64::from(random.next_int(max - min + 1) + min);
        match self.alert {
            PiglinAlert::DontHuntForAWhile => self.hunt_ttl = Some(sample(TIME_BETWEEN_HUNTS)),
            PiglinAlert::Retreat(_) => {
                if mob.mob_type == MobType::Piglin {
                    self.retreat_ttl = Some(sample(RETREAT_DURATION));
                    self.hunt_ttl = Some(sample(TIME_BETWEEN_HUNTS));
                }
            }
            PiglinAlert::AngerIfCloser(_) | PiglinAlert::UniversalAnger => {
                if self.anger_would_land(&entity, mob)
                    && self
                        .target
                        .is_some_and(|target| target.entity_type == entity_type::HOGLIN)
                    && can_hunt(mob)
                {
                    self.hunt_ttl = Some(sample(TIME_BETWEEN_HUNTS));
                }
            }
        }
    }

    /// `setAngerTarget` 会不会真的记仇（`setAngerTargetIfCloserThanCurrent` 先挑近的那个）。
    fn anger_would_land(&self, entity: &Entity, mob: &Mob) -> bool {
        let Some(chosen) = self.chosen_anger_target(entity) else {
            return false;
        };
        attackable_from(
            entity,
            mob,
            chosen,
            self.current_attack.map(|t| t.uid),
            self.peaceful,
        )
    }

    fn chosen_anger_target(&self, entity: &Entity) -> Option<AlertTarget> {
        let target = self.target?;
        match self.alert {
            PiglinAlert::AngerIfCloser(_) => {
                // `BehaviorUtils.getNearestTarget(piglin, currentAnger, target)`。
                let Some(current) = self.current_anger else {
                    return Some(target);
                };
                let nearest = if entity.position.distance_to_sqr(current.position)
                    < entity.position.distance_to_sqr(target.position)
                {
                    current
                } else {
                    target
                };
                if nearest.uid == current.uid {
                    None
                } else {
                    Some(nearest)
                }
            }
            PiglinAlert::UniversalAnger => Some(target),
            _ => None,
        }
    }

    fn apply(
        &self,
        id: EntityUid,
        position: Vec3,
        kind: MobType,
        state: &piglin::PiglinState,
        attributes: &super::attributes::Attributes,
        memories: &mut Memories,
    ) {
        let can_hunt = kind == MobType::Piglin && !state.cannot_hunt;
        match self.alert {
            PiglinAlert::DontHuntForAWhile => {
                if let Some(ttl) = self.hunt_ttl {
                    memories.set_with_ttl(HuntedRecently, MemoryValue::Bool(true), ttl);
                }
            }
            PiglinAlert::Retreat(_) => {
                // `lambda$broadcastRetreat$0`：只有 `Piglin` 才 `retreatFromNearestTarget`。
                if kind != MobType::Piglin {
                    return;
                }
                let Some(target) = self.target else {
                    return;
                };
                let mut nearest = target;
                for other in [self.current_avoid, self.current_attack]
                    .into_iter()
                    .flatten()
                {
                    if position.distance_to_sqr(other.position)
                        < position.distance_to_sqr(nearest.position)
                    {
                        nearest = other;
                    }
                }
                memories.erase(AngryAt);
                memories.erase(AttackTarget);
                memories.erase(WalkTarget);
                if let Some(ttl) = self.retreat_ttl {
                    memories.set_with_ttl(AvoidTarget, MemoryValue::Entity(nearest.uid), ttl);
                }
                if let Some(ttl) = self.hunt_ttl {
                    memories.set_with_ttl(HuntedRecently, MemoryValue::Bool(true), ttl);
                }
            }
            PiglinAlert::AngerIfCloser(_) | PiglinAlert::UniversalAnger => {
                let Some(target) = self.target else {
                    return;
                };
                // `lambda$broadcastAngerTarget$0`：疣猪兽目标而这只不打猎（或疣猪兽不能被打）就跳过。
                if matches!(self.alert, PiglinAlert::AngerIfCloser(_))
                    && target.entity_type == entity_type::HOGLIN
                    && !can_hunt
                {
                    return;
                }
                let chosen = match self.alert {
                    PiglinAlert::AngerIfCloser(_) => {
                        let Some(current) = self.current_anger else {
                            self.land_anger(id, position, attributes, memories, target);
                            return;
                        };
                        let nearest = if position.distance_to_sqr(current.position)
                            < position.distance_to_sqr(target.position)
                        {
                            current
                        } else {
                            target
                        };
                        if nearest.uid == current.uid {
                            return;
                        }
                        nearest
                    }
                    _ => target,
                };
                self.land_anger(id, position, attributes, memories, chosen);
            }
        }
    }

    /// `setAngerTarget` 落在别的猪灵身上。
    fn land_anger(
        &self,
        id: EntityUid,
        position: Vec3,
        attributes: &super::attributes::Attributes,
        memories: &mut Memories,
        target: AlertTarget,
    ) {
        if target.uid == id
            || !target.alive
            || target.spectator
            || target.invulnerable
            || target.creative
            || (target.player && self.peaceful)
        {
            return;
        }
        let range = attributes.value(attribute::FOLLOW_RANGE);
        if range > 0.0 {
            let visibility = if memories.entity(AttackTarget) == Some(target.uid) {
                1.0
            } else {
                target.visibility
            };
            let limit = mth::java_max(range * visibility, 2.0);
            if position.distance_to_sqr(target.position) > limit * limit {
                return;
            }
        }
        let Some(uuid) = target.uuid else {
            return;
        };
        memories.erase(CantReachWalkTargetSince);
        memories.set_with_ttl(AngryAt, MemoryValue::Uuid(uuid), ANGER_DURATION);
        if target.entity_type == entity_type::HOGLIN
            && let Some(ttl) = self.hunt_ttl
        {
            memories.set_with_ttl(HuntedRecently, MemoryValue::Bool(true), ttl);
        }
        if target.player && self.universal_anger {
            memories.set_with_ttl(UniversalAnger, MemoryValue::Bool(true), ANGER_DURATION);
        }
    }
}

/// 群体提醒的 `isEntityAttackableIgnoringLineOfSight`（取随机数前判断要不要取）。
fn attackable_from(
    entity: &Entity,
    mob: &Mob,
    target: AlertTarget,
    current_attack: Option<EntityUid>,
    peaceful: bool,
) -> bool {
    if target.uid == entity.id
        || !target.alive
        || target.spectator
        || target.invulnerable
        || target.creative
        || (target.player && peaceful)
    {
        return false;
    }
    let range = mob.attributes.value(attribute::FOLLOW_RANGE);
    if range > 0.0 {
        let visibility = if current_attack == Some(target.uid) {
            1.0
        } else {
            target.visibility
        };
        let limit = mth::java_max(range * visibility, 2.0);
        if entity.position.distance_to_sqr(target.position) > limit * limit {
            return false;
        }
    }
    true
}

// ---- 激怒附近的猪灵 / angering nearby piglins ----

/// `PiglinAi.angerNearbyPiglins(level, player, requireLineOfSight)`：玩家开箱子、挖金块
/// 之类的时候，包围盒外扩 16 里正在闲逛（`IDLE`）的猪灵，要求视线时还得看得见玩家，
/// 记仇（`universalAnger` 下迁怒看得见的最近可攻击玩家）。
///
/// `PiglinAi.angerNearbyPiglins(level, player, requireLineOfSight)`: when a player opens
/// a chest or mines gold, idle piglins within the player's box inflated by 16 (that can
/// see the player when line of sight is required) get angry at them (under
/// `universalAnger`, at their nearest visible attackable player instead).
pub fn anger_nearby_piglins(
    world: &mut crate::World<'_>,
    player: EntityUid,
    require_line_of_sight: bool,
) {
    let Some(view) = goals::player_by_uid(world, player) else {
        return;
    };
    let half = f64::from(view.width) / 2.0;
    let area = crate::shape::Aabb::new(
        view.position.x - half,
        view.position.y,
        view.position.z - half,
        view.position.x + half,
        view.position.y + f64::from(view.height),
        view.position.z + half,
    )
    .inflate(PLAYER_ANGER_RANGE, PLAYER_ANGER_RANGE, PLAYER_ANGER_RANGE);
    // 官方 `player.level().getEntitiesOfClass(Piglin.class, player.getBoundingBox().inflate(16.0))`：
    // 按所在段顺序只借读范围内猪灵的行，不扫全表；只在视线缓存未命中时才克隆去算视线。
    //
    // Official `getEntitiesOfClass(Piglin.class, box.inflate(16.0))`: borrow matching
    // piglin rows in home-section order without scanning the table, only cloning when
    // the lazy line-of-sight cache has a miss.
    let piglin_types = [entity_type::PIGLIN];
    let mut candidates: Vec<(EntityUid, bool)> = Vec::new();
    world.level().entities_table().for_each_row_by_home_section(
        area,
        Some(&piglin_types),
        &mut |row| {
            if row.public.removed {
                return;
            }
            let crate::entity::KindState::Mob(mob) = &row.state.kind else {
                return;
            };
            let Some(brain) = mob.brain.as_ref() else {
                return;
            };
            if !brain.is_active(Activity::Idle) {
                return;
            }
            if !require_line_of_sight {
                candidates.push((row.public.uid, false));
                return;
            }
            // `BehaviorUtils.canSee(piglin, player)`：先查已缓存的视线结果，只有还没测过时才
            // 退出借用去算并写回缓存。
            let Some(MemoryValue::Visible(visible)) =
                brain.memories.get(NearestVisibleLivingEntities)
            else {
                return;
            };
            let Some(index) = visible.entities.iter().position(|&other| other == view.uid) else {
                return;
            };
            match visible.visible.get(index).copied().flatten() {
                Some(true) => candidates.push((row.public.uid, false)),
                Some(false) => {}
                None => candidates.push((row.public.uid, true)),
            }
        },
    );
    let mut chosen = Vec::with_capacity(candidates.len());
    for (id, needs_los) in candidates {
        if needs_los {
            let Some(entity) = world.entity(id) else {
                continue;
            };
            if !brain_can_see(world, id, &entity, &view) {
                continue;
            }
        }
        chosen.push(id);
    }
    let alert = if world.block_game_rules().universal_anger {
        PiglinAlert::UniversalAnger
    } else {
        PiglinAlert::AngerIfCloser(player)
    };
    for id in chosen {
        // `setAngerTarget(player)` 不比远近；这里借 `AngerIfCloser` 的落地，但不带当前愤怒对象。
        apply_direct_anger(world, id, player, alert);
    }
}

/// `angerNearbyPiglins` 对一只猪灵的落地：`setAngerTarget` / 迁怒最近玩家，不比远近。
fn apply_direct_anger(
    world: &mut crate::World<'_>,
    id: EntityUid,
    player: EntityUid,
    alert: PiglinAlert,
) {
    let mut view = AlertView::new(world, id, alert);
    view.current_anger = None;
    if let PiglinAlert::UniversalAnger = alert
        && view.target.is_none()
    {
        // `setAngerTargetToNearestTargetablePlayerIfFound` 找不到就打这名玩家。
        view.target = AlertTarget::read(world, player, Some(entity_type::PIGLIN));
    }
    world.with_listed_entity_mut(id, &mut |entity| {
        let position = entity.position;
        let uid = entity.id;
        entity.with_mob(|_, mob| {
            let Some(brain) = mob.brain.as_mut() else {
                return;
            };
            if let Some(target) = view.target {
                view.land_anger(uid, position, &mob.attributes, &mut brain.memories, target);
            }
        });
    });
}

/// `BehaviorUtils.canSee` → `NearestVisibleLivingEntities.contains`：在看得见的活物表里，
/// 且视线测试为真。视线缓存里还没测过这名玩家时，当场按 `Sensor.isEntityTargetable` 测，
/// 结果记回缓存（`Sensing` 的看见表也记一笔），和官方懒求值的那份缓存一样。
///
/// `BehaviorUtils.canSee` → `NearestVisibleLivingEntities.contains`: listed among the
/// visible living entities and the line-of-sight test holds. When the cache has not
/// tested this player yet, test it now with `Sensor.isEntityTargetable` and store the
/// result (plus the `Sensing` seen entry), like vanilla's lazily filled cache.
fn brain_can_see(
    world: &mut crate::World<'_>,
    id: EntityUid,
    entity: &Entity,
    player: &PlayerView,
) -> bool {
    let Some(mob) = entity.kind.mob() else {
        return false;
    };
    let Some(brain) = &mob.brain else {
        return false;
    };
    let Some(MemoryValue::Visible(visible)) = brain.memories.get(NearestVisibleLivingEntities)
    else {
        return false;
    };
    let Some(index) = visible
        .entities
        .iter()
        .position(|&other| other == player.uid)
    else {
        return false;
    };
    if let Some(Some(cached)) = visible.visible.get(index) {
        return *cached;
    }
    let mut probe = mob.clone();
    let view = super::brain::sensor::player_view(player);
    let current_target = brain.memories.entity(AttackTarget) == Some(player.uid);
    let seen = sensor::is_entity_targetable_in(entity, &mut probe, &*world, &view, current_target);
    let sensed = probe
        .seen
        .iter()
        .find(|(uid, _)| *uid == player.uid)
        .copied();
    world.with_listed_entity_mut(id, &mut |entity| {
        entity.with_mob(|_, mob| {
            if let Some(entry) = sensed
                && !mob.seen.iter().any(|(uid, _)| *uid == entry.0)
            {
                mob.seen.push(entry);
            }
            if let Some(brain) = mob.brain.as_mut()
                && let Some(MemoryValue::Visible(visible)) =
                    brain.memories.get_mut(NearestVisibleLivingEntities)
                && let Some(slot) = visible.visible.get_mut(index)
            {
                *slot = Some(seen);
            }
        });
    });
    seen
}

// ---- 活动和音效 / activity and sounds ----

/// `Piglin.customServerAiStep`：先跑大脑，再 `PiglinAi.updateActivity`。
pub(super) fn custom_server_ai_step(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    gap: i64,
) {
    let Some(mut brain) = mob.brain.take() else {
        return;
    };
    brain.tick_by(me, mob, ctx, gap);
    if mob.mob_type == MobType::PiglinBrute {
        update_brute_activity(me, mob, &mut brain, ctx);
    } else {
        update_activity(me, mob, &mut brain, ctx);
    }
    mob.brain = Some(brain);
}

/// `PiglinAi.updateActivity`。
fn update_activity(me: &mut Entity, mob: &mut Mob, brain: &mut Brain, ctx: &mut dyn EntityCtx) {
    let before = brain.active_non_core_activity();
    brain.set_active_activity_to_first_valid(&[
        Activity::AdmireItem,
        Activity::Fight,
        Activity::Avoid,
        Activity::Celebrate,
        Activity::Ride,
        Activity::Idle,
    ]);
    let after = brain.active_non_core_activity();
    if before != after
        && let Some(activity) = after
    {
        let near_avoid = brain
            .memories
            .entity(AvoidTarget)
            .and_then(|uid| target_info(&*ctx, uid))
            .is_some_and(|info| me.position.distance_to_sqr(info.position) < 144.0);
        let sound = sound_for_activity(mob, &brain.memories, activity, near_avoid);
        living::make_sound(me, mob, sound);
    }
    mob.aggressive = brain.memories.has(AttackTarget);
    if !brain.memories.has(RideTarget) && is_baby_riding_baby(me, mob, &*ctx) {
        ctx.emit(Command::MobStopRiding, me);
    }
    if !brain.memories.has(CelebrateLocation) {
        brain.memories.erase(Dancing);
    }
    mob.piglin.dancing = brain.memories.has(Dancing);
}

/// `PiglinBruteAi.updateActivity` + `maybePlayActivitySound`。
fn update_brute_activity(me: &mut Entity, mob: &mut Mob, brain: &mut Brain, ctx: &dyn EntityCtx) {
    let before = brain.active_non_core_activity();
    brain.set_active_activity_to_first_valid(&[Activity::Fight, Activity::Idle]);
    let after = brain.active_non_core_activity();
    if before != after && after == Some(Activity::Fight) {
        living::make_sound(me, mob, "minecraft:entity.piglin_brute.angry");
    }
    mob.aggressive = brain.memories.has(AttackTarget);
    // `maybePlayActivitySound`：世界随机 `nextFloat() < 0.0125`，在打架就生气地叫一声。
    if f64::from(ctx.blocks().level_random_float()) < 0.0125
        && brain.active_non_core_activity() == Some(Activity::Fight)
    {
        living::make_sound(me, mob, "minecraft:entity.piglin_brute.angry");
    }
}

/// `PiglinAi.getSoundForActivity`。
fn sound_for_activity(
    mob: &Mob,
    memories: &Memories,
    activity: Activity,
    near_avoid_target: bool,
) -> &'static str {
    if activity == Activity::Fight {
        "minecraft:entity.piglin.angry"
    } else if mob.piglin.converting || (activity == Activity::Avoid && near_avoid_target) {
        // 在僵尸化，或者在躲且离躲的对象 12 格内。
        // Converting, or avoiding with the avoid target within 12 blocks.
        "minecraft:entity.piglin.retreat"
    } else if activity == Activity::AdmireItem {
        "minecraft:entity.piglin.admiring_item"
    } else if activity == Activity::Celebrate {
        "minecraft:entity.piglin.celebrate"
    } else if memories.has(NearestPlayerHoldingWantedItem) {
        "minecraft:entity.piglin.jealous"
    } else if memories.has(NearestRepellent) {
        "minecraft:entity.piglin.retreat"
    } else {
        "minecraft:entity.piglin.ambient"
    }
}

/// `PiglinAi.getSoundForCurrentActivity`：环境音只在 `IDLE` 时播，用不着躲避距离。
pub(super) fn sound_for_current_activity(mob: &Mob) -> Option<&'static str> {
    let brain = mob.brain.as_ref()?;
    let activity = brain.active_non_core_activity()?;
    Some(sound_for_activity(mob, &brain.memories, activity, false))
}

/// `PiglinAi.isIdle`：`AbstractPiglin.playAmbientSound` 只在闲逛时出声。
pub(super) fn is_idle(mob: &Mob) -> bool {
    mob.brain
        .as_ref()
        .is_some_and(|brain| brain.is_active(Activity::Idle))
}

fn entity_tracker(uid: EntityUid, track_eye: bool) -> PositionTracker {
    PositionTracker::Entity {
        uid,
        track_eye,
        target_eye: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 活动登记顺序、进入条件和各活动的优先级照字节码。
    #[test]
    fn brain_tables_match_the_vanilla_registration() {
        let brain = brain();
        let sensors: Vec<_> = brain.sensor_table().iter().map(|row| row.0).collect();
        assert_eq!(
            sensors,
            vec![
                "NearestLivingEntitySensor",
                "PlayerSensor",
                "NearestItemSensor",
                "HurtBySensor",
                "PiglinSpecificSensor"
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
        assert_eq!(priorities("core"), (0..9).collect::<Vec<_>>());
        assert_eq!(priorities("idle"), (10..18).collect::<Vec<_>>());
        assert_eq!(priorities("admire_item"), vec![10, 11, 12]);
        assert_eq!(priorities("fight"), (10..20).collect::<Vec<_>>());
        assert_eq!(priorities("celebrate"), (10..16).collect::<Vec<_>>());
        assert_eq!(priorities("avoid"), vec![10, 11, 12, 13]);
        assert_eq!(priorities("ride"), vec![10, 11, 12, 13]);
        assert_eq!(brain.active_names(), vec!["core", "idle"]);
        let requirements = brain.requirement_table();
        for (activity, memory) in [
            ("admire_item", "admiring_item"),
            ("fight", "attack_target"),
            ("celebrate", "celebrate_location"),
            ("avoid", "avoid_target"),
            ("ride", "ride_target"),
        ] {
            assert!(
                requirements.iter().any(|(name, rows)| *name == activity
                    && rows
                        .iter()
                        .any(|(m, s)| *m == memory && *s == "value_present")),
                "{activity}"
            );
        }
    }

    /// 拿金矛的猪灵：目标在 10 格外时 `SpearApproach` 记 `APPROACH`；进了 10 格它停下、
    /// 记 `CHARGING`，下一刻 `SpearAttack` 举矛（使用标志、`SPEAR_ENGAGE_TIME` 等于矛的
    /// `computeDamageUseDuration`），之后每刻减一。没矛时三件套都不启动。
    ///
    /// A piglin with a golden spear: beyond 10 blocks `SpearApproach` records `APPROACH`;
    /// within 10 it stops and records `CHARGING`, and `SpearAttack` raises the spear the next
    /// tick (using flag, `SPEAR_ENGAGE_TIME` = the spear's `computeDamageUseDuration`),
    /// counting down each tick. Without a spear none of the trio starts.
    #[test]
    fn a_spear_piglin_approaches_then_charges() {
        use crate::{
            BlockTicks, World,
            entity::{ctx::PreciseCtx, mob::throttle::test_player},
            testing::TestLevel,
        };
        const PLAYER: EntityUid = 9;
        let run = |spear: bool, player_x: f64, ticks: usize| {
            let mut level = TestLevel::new();
            level
                .players
                .push(test_player(PLAYER, Vec3::new(player_x, 64.0, 0.5)));
            let mut world_ticks = BlockTicks::default();
            let mut world = World::new(&mut level, &mut world_ticks);
            let mut me = Entity::by_mob_type(MobType::Piglin, Vec3::new(0.5, 64.0, 0.5));
            me.id = crate::entity::FIRST_ENTITY_ID;
            me.on_ground = true;
            let mut out = Vec::new();
            me.with_mob(|me, mob| {
                let held = if spear {
                    ItemStack::new(items::GOLDEN_SPEAR, 1)
                } else {
                    ItemStack::new(items::GOLDEN_SWORD, 1)
                };
                mob.equipment.set(EquipmentSlot::MainHand, held);
                let mut ctx = PreciseCtx::new(&mut world, me.id);
                for _ in 0..ticks {
                    if let Some(brain) = mob.brain.as_mut() {
                        brain
                            .memories
                            .set(AttackTarget, MemoryValue::Entity(PLAYER));
                    }
                    custom_server_ai_step(me, mob, &mut ctx, 1);
                    let memories = &mob.brain.as_ref().expect("piglin brain").memories;
                    out.push((
                        memories.int(SpearStatus),
                        memories.int(SpearEngageTime),
                        mob.using_item_flags & 1 != 0,
                    ));
                }
            })
            .expect("a piglin is a mob");
            out
        };
        let far = run(true, 15.5, 2);
        assert_eq!(far.last(), Some(&(Some(SPEAR_APPROACH), None, false)));
        let near = run(true, 5.5, 4);
        let duration = super::super::spear::use_duration(&{
            let mut mob = Mob::new(MobType::Piglin);
            mob.equipment.set(
                EquipmentSlot::MainHand,
                ItemStack::new(items::GOLDEN_SPEAR, 1),
            );
            mob
        })
        .expect("a golden spear is a kinetic weapon");
        let charging = near
            .iter()
            .position(|row| row.2)
            .expect("the piglin raises the spear");
        assert_eq!(near[charging].0, Some(SPEAR_CHARGING));
        assert_eq!(near[charging].1, Some(duration - 1));
        assert_eq!(near[charging + 1].1, Some(duration - 2));
        assert!(
            run(false, 5.5, 4)
                .iter()
                .all(|row| *row == (None, None, false))
        );
    }

    /// 蛮兵：三个活动、专属传感器。
    #[test]
    fn brute_brain_tables_match_the_vanilla_registration() {
        let brain = brute_brain();
        assert_eq!(
            brain.sensor_table().last().map(|row| row.0),
            Some("PiglinBruteSpecificSensor")
        );
        let table = brain.behavior_table();
        let count = |activity: &str| {
            table
                .iter()
                .filter(|(_, name, _)| *name == activity)
                .count()
        };
        assert_eq!(count("core"), 4);
        assert_eq!(count("idle"), 4);
        assert_eq!(count("fight"), 3);
    }

    /// 曼哈顿盒子：先近后远，竖直方向只到 4。
    #[test]
    fn manhattan_box_respects_the_vertical_reach() {
        let mut seen = Vec::new();
        super::super::hoglin_ai::within_box_by_manhattan(
            BlockPos::new(0, 0, 0),
            (8, 4, 8),
            &mut |pos| {
                seen.push(pos);
                false
            },
        );
        assert_eq!(seen[0], BlockPos::new(0, 0, 0));
        assert!(
            seen.iter()
                .all(|pos| pos.y.abs() <= 4 && pos.x.abs() <= 8 && pos.z.abs() <= 8)
        );
        let depth = |pos: &BlockPos| pos.x.abs() + pos.y.abs() + pos.z.abs();
        assert!(
            seen.windows(2)
                .all(|pair| depth(&pair[0]) <= depth(&pair[1]))
        );
        // 17×9×17 的盒子里每一格都恰好出现一次。
        assert_eq!(seen.len(), 17 * 9 * 17);
    }
}
