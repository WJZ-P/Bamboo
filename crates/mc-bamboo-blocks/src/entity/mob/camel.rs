//! 骆驼：官方 `Camel` 和 `CamelAi`。第四种跑大脑的生物（犰狳、山羊、青蛙、蝌蚪之后）。
//! 它是 `AbstractHorse`（马科），所以属性、背包、骑乘骨架复用 `equine`，但 `registerGoals()`
//! 是空的，行为全由 `Brain` 驱动；另有坐下 / 站起的姿势状态机和冲刺。
//!
//! `LAST_POSE_CHANGE_TICK` 是同步的 long：负号表示坐着，绝对值是上次换姿势的 `gameTime`，
//! `getPoseTime() = gameTime - abs(...)`；坐下过渡 40 刻、站起过渡 52 刻，`refuseToMove()`
//! 是坐着或在过渡里。场景里的骆驼不走 `finalizeSpawn`，这个字段保持 0，两侧同一套
//! `gameTime` 算出的 `getPoseTime()` 就一致。
//!
//! Camels: vanilla `Camel` and `CamelAi`, the fourth brain-driven mob. It is an
//! `AbstractHorse` (equine), so attributes, inventory and riding reuse `equine`, but
//! `registerGoals()` is empty and the brain drives everything; plus a sit/stand pose
//! state machine and the dash.
//!
//! `LAST_POSE_CHANGE_TICK` is a synced long: the sign marks sitting, the magnitude is the
//! `gameTime` of the last pose change, `getPoseTime() = gameTime - abs(...)`; sitting-down
//! transitions last 40 ticks, standing-up 52, and `refuseToMove()` means sitting or in a
//! transition. Scene camels skip `finalizeSpawn`, so this field stays 0 and both sides
//! agree on `getPoseTime()` from the same `gameTime`.

use mc_bamboo_core::mth;
use mc_bamboo_data::registries::attribute;

use super::{
    Mob, MobPublic, MobType,
    attributes::Attributes,
    brain::{
        Activity, ActivityData, Brain, Cx,
        behavior::{Class, Gate, Kind, MoveToTargetSink, Speed},
        memory::{MemoryStatus, MemoryStatus::ValueAbsent, MemoryType},
        sensor::SensorKind,
    },
    living,
};
use crate::entity::{Entity, ctx::EntityCtx};

/// `Camel.DASH_COOLDOWN_TICKS`。
pub const DASH_COOLDOWN_TICKS: i32 = 55;
/// 坐下过渡 40 刻、站起过渡 52 刻。
const SITDOWN_DURATION_TICKS: i64 = 40;
const STANDUP_DURATION_TICKS: i64 = 52;
/// `resetLastPoseChangeTickToFullStand`：`max(0, gameTime - 52 - 1)`。
const FULL_STAND_BACKDATE: i64 = 53;
/// 成年坐姿比站姿矮 1.43。
const SITTING_HEIGHT_DIFFERENCE: f32 = 1.43;
/// 骆驼 `getMaxHeadYRot()`。
const MAX_HEAD_Y_ROT: f32 = 30.0;
/// `Camel.getAgeScale()`：幼年 0.6。
const BABY_AGE_SCALE: f32 = 0.6;

/// `Pose.STANDING / SITTING`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pose {
    #[default]
    Standing,
    Sitting,
}

/// 骆驼自己的同步字段和冲刺计时。
///
/// The camel's own synced fields and dash timer.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Camel {
    /// `LAST_POSE_CHANGE_TICK`（同步、存 `LastPoseTick`）。
    pub last_pose_change_tick: i64,
    /// `Pose`，和 long 的符号一起由换姿势的方法维护。
    pub pose: Pose,
    /// `DASH`（同步布尔）。
    pub dashing: bool,
    /// `dashCooldown`。
    pub dash_cooldown: i32,
}

/// `EntityTypes.CAMEL` / `BABY_*` / `*_SITTING_DIMENSIONS` 的（宽，高，眼高）。
///
/// (width, height, eye height) of `EntityTypes.CAMEL` and the baby / sitting dimensions.
pub(super) const fn dimensions(baby: bool, sitting: bool) -> (f32, f32, f32) {
    match (baby, sitting) {
        (false, false) => (1.7, 2.375, 2.275),
        (false, true) => (1.7, 2.375 - SITTING_HEIGHT_DIFFERENCE, 0.845),
        (true, false) => (0.95, 1.4, 1.38),
        (true, true) => (0.95, 0.425, 0.41),
    }
}

/// `Camel.getPassengerAttachmentPoint`：共 `passengers` 名乘客时第 `index` 名的挂点，相对
/// 骆驼位置，已按骆驼朝向（`Vec3.yRot(-yRot * 0.017453292f)`）转好。
///
/// `y` 来自 [`body_anchor_y`]；`z` 前座 0.5，两人以上时后座 -0.7、乘客是 `Animal` 再加 0.2，
/// 最后乘 `getScale() * getAgeScale()`。`getPassengerRidingPosition` 传进来的尺寸是当前姿势的
/// `getDimensions(getPose())`，高度按 `getScale()` 缩放。
///
/// `Camel.getPassengerAttachmentPoint`: the point of passenger `index` out of `passengers`,
/// relative to the camel and already turned by its facing (`Vec3.yRot(-yRot * 0.017453292f)`).
/// `y` comes from [`body_anchor_y`]; `z` is 0.5 in front, -0.7 behind once there are two or
/// more passengers, plus 0.2 for an `Animal`, then times `getScale() * getAgeScale()`. The
/// dimensions `getPassengerRidingPosition` hands in are those of the current pose,
/// `getDimensions(getPose())`, with the height scaled by `getScale()`.
pub fn passenger_attachment(
    mob: &MobPublic,
    yaw: f32,
    time: i64,
    index: usize,
    passengers: usize,
    animal: bool,
) -> mc_bamboo_core::Vec3 {
    let size = mob.attributes.value(attribute::SCALE) as f32;
    let scale = size * if mob.baby { BABY_AGE_SCALE } else { 1.0 };
    let height = dimensions(mob.baby, mob.camel.pose == Pose::Sitting).1 * size;
    let first = index == 0;
    let y = body_anchor_y(&mob.camel, mob.baby, first, height, scale, time) as f32;
    let mut z = 0.5_f32;
    if passengers > 1 {
        if !first {
            z = -0.7;
        }
        if animal {
            z += 0.2;
        }
    }
    let angle = -yaw * 0.017_453_292_f32;
    let sin = f64::from(mth::sin(f64::from(angle)));
    let cos = f64::from(mth::cos(f64::from(angle)));
    let z = f64::from(z * scale);
    mc_bamboo_core::Vec3::new(z * sin, f64::from(y), z * cos)
}

/// `Camel.getBodyAnchorAnimationYOffset(first, 0, dimensions, scale)`：背上的高度。站稳时是
/// 身高减 0.375（幼年减 0.09375）；坐下 / 站起的过渡里按姿势时间分两段插值（前后座的分段点和
/// 权重不同）；坐稳了再加 `0.2 * scale`。服务端的骑手位置（交互距离、碰撞箱、骑手发出的事件
/// 位置）都跟着它走。
///
/// `Camel.getBodyAnchorAnimationYOffset(first, 0, dimensions, scale)`: the height of the
/// back. Settled and standing it is the height minus 0.375 (0.09375 for a baby); through a
/// sit-down or stand-up transition it is interpolated in two stretches of the pose time (the
/// split and weight differ for the front and back seat); once seated `0.2 * scale` is added.
/// The rider's server-side position (reach, bounding box, the positions of the rider's game
/// events) follows it.
fn body_anchor_y(
    camel: &Camel,
    baby: bool,
    first: bool,
    height: f32,
    scale: f32,
    time: i64,
) -> f64 {
    let mut y = f64::from(height) - if baby { 0.093_75 } else { 0.375 };
    let standing = scale * SITTING_HEIGHT_DIFFERENCE;
    let lowered = standing - scale * 0.2;
    let seated = standing - lowered;
    let sitting = camel.last_pose_change_tick < 0;
    let length = if sitting {
        SITDOWN_DURATION_TICKS
    } else {
        STANDUP_DURATION_TICKS
    };
    let pose_time = time.wrapping_sub(camel.last_pose_change_tick.wrapping_abs());
    let transition = pose_time < length;
    if transition {
        let (split, weight) = match (sitting, first) {
            (true, true) => (28, 0.5_f32),
            (true, false) => (28, 0.1),
            (false, true) => (24, 0.6),
            (false, false) => (32, 0.35),
        };
        let progress = mth::clamp_f32(pose_time as f32 + 0.0, 0.0, length as f32);
        let early = progress < split as f32;
        let delta = if early {
            progress / split as f32
        } else {
            (progress - split as f32) / (length - split) as f32
        };
        let middle = standing - weight * lowered;
        y += f64::from(if sitting {
            mth::lerp_f32(
                delta,
                if early { standing } else { middle },
                if early { middle } else { seated },
            )
        } else {
            mth::lerp_f32(
                delta,
                if early {
                    seated - standing
                } else {
                    seated - middle
                },
                if early { seated - middle } else { 0.0 },
            )
        });
    }
    if sitting && !transition {
        y += f64::from(seated);
    }
    y
}

/// `Camel.createAttributes`：`createBaseHorseAttributes()` 再盖四个值。
/// 马科基线的 `SAFE_FALL_DISTANCE 6` / `FALL_DAMAGE_MULTIPLIER 0.5` 照 `equine::attributes`。
///
/// `Camel.createAttributes`: `createBaseHorseAttributes()` overridden with four values.
/// The equine baseline's safe-fall / fall-damage values follow `equine::attributes`.
pub(super) fn attributes() -> Attributes {
    let mut attrs = Attributes::cow();
    for (id, base) in [
        (attribute::MAX_HEALTH, 32.0),
        (attribute::MOVEMENT_SPEED, f64::from(0.09_f32)),
        (attribute::JUMP_STRENGTH, f64::from(0.42_f32)),
        (attribute::STEP_HEIGHT, 1.5),
        (attribute::SAFE_FALL_DISTANCE, 6.0),
        (attribute::FALL_DAMAGE_MULTIPLIER, 0.5),
    ] {
        attrs.set_base(id, base);
    }
    attrs
}

/// `Camel` 构造函数里的 `setCanFloat(true)` / `setCanWalkOverFences(true)`。
///
/// The `Camel` constructor's `setCanFloat(true)` / `setCanWalkOverFences(true)`.
pub(super) fn configure(mob: &mut Mob) {
    mob.navigation.flags.can_float = true;
}

// ---- 姿势状态机 ----
// ---- Pose state machine ----

/// `isCamelSitting()`：`LAST_POSE_CHANGE_TICK < 0`。
pub fn is_camel_sitting(mob: &Mob) -> bool {
    mob.camel.last_pose_change_tick < 0
}

/// `getPoseTime()`：`gameTime - abs(LAST_POSE_CHANGE_TICK)`。
pub fn pose_time(mob: &Mob, time: i64) -> i64 {
    time.wrapping_sub(mob.camel.last_pose_change_tick.wrapping_abs())
}

/// `isInPoseTransition()`：`poseTime < (坐着 ? 40 : 52)`。
pub fn is_in_pose_transition(mob: &Mob, time: i64) -> bool {
    let limit = if is_camel_sitting(mob) {
        SITDOWN_DURATION_TICKS
    } else {
        STANDUP_DURATION_TICKS
    };
    pose_time(mob, time) < limit
}

/// `refuseToMove()`：坐着或正在换姿势。`triggerIf(!refuseToMove, ...)` 用它。
///
/// `refuseToMove()`: sitting or changing pose; used by `triggerIf(!refuseToMove, ...)`.
pub fn refuse_to_move(mob: &Mob, time: i64) -> bool {
    is_camel_sitting(mob) || is_in_pose_transition(mob, time)
}

/// `wouldNotSuffocateAtTargetPose` 只检查目标姿势的方块碰撞。两种姿势宽度相同。
///
/// `wouldNotSuffocateAtTargetPose` checks blocks at the target pose. Both poses have the same width.
pub(super) fn can_camel_change_pose(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
    let mut bounds = me.bounding_box();
    let (_, height, _) = dimensions(mob.is_baby(), !is_camel_sitting(mob));
    bounds.max_y = bounds.min_y + f64::from(height);
    ctx.blocks()
        .block_collisions(bounds, me.mob_collision_context(mob))
        .is_empty()
}

/// `resetLastPoseChangeTick(long)`：同步字段赋值。
fn reset_last_pose_change_tick(mob: &mut Mob, value: i64) {
    mob.camel.last_pose_change_tick = value;
}

/// `setPose` 换姿势时 `refreshDimensions()` 会重算眼高（坐姿 0.845、站姿 2.275，
/// 幼年另算）。`LookControl.getXRotD` 读的就是这个眼高，所以每次换姿势都同步写回。
///
/// `setPose` triggers `refreshDimensions()`, which recomputes the eye height (0.845
/// sitting, 2.275 standing, separate baby values). `LookControl.getXRotD` reads that
/// eye height, so every pose change writes it back.
fn set_pose(mob: &mut Mob, pose: Pose) {
    mob.camel.pose = pose;
    mob.eye_height = dimensions(mob.is_baby(), pose == Pose::Sitting).2;
}

/// `resetLastPoseChangeTickToFullStand(currentTime)`。
fn reset_last_pose_change_tick_to_full_stand(mob: &mut Mob, time: i64) {
    reset_last_pose_change_tick(mob, (time - FULL_STAND_BACKDATE).max(0));
}

/// `getSitDownSound` / `getStandUpSound`：`CamelHusk` 各有覆写。
///
/// `getSitDownSound` / `getStandUpSound`, both overridden by `CamelHusk`.
fn pose_sound(mob: &Mob, sitting: bool) -> &'static str {
    match (mob.mob_type == super::MobType::CamelHusk, sitting) {
        (false, true) => "minecraft:entity.camel.sit",
        (false, false) => "minecraft:entity.camel.stand",
        (true, true) => "minecraft:entity.camel_husk.sit",
        (true, false) => "minecraft:entity.camel_husk.stand",
    }
}

/// `sitDown()`：没坐着才 `makeSound(SIT)`、换姿势、`gameEvent(ENTITY_ACTION)`、记 `-gameTime`。
fn sit_down(cx: &mut Cx) {
    if is_camel_sitting(cx.mob) {
        return;
    }
    living::make_sound(cx.me, cx.mob, pose_sound(cx.mob, true));
    set_pose(cx.mob, Pose::Sitting);
    living::own_game_event(cx.me, cx.ctx, crate::game_event::GameEvent::EntityAction);
    reset_last_pose_change_tick(cx.mob, -cx.time);
}

/// `standUp()`：坐着才 `makeSound(STAND)`、换姿势、`gameEvent(ENTITY_ACTION)`、记 `gameTime`。
fn stand_up(cx: &mut Cx) {
    stand_up_in(cx.me, cx.mob, cx.ctx, cx.time);
}

/// [`stand_up`] 的拆开借用版（拴绳弹性拉扯、移动控制里用）。
///
/// [`stand_up`] with split borrows, for the elastic leash pull and the move control.
pub(super) fn stand_up_in(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, time: i64) {
    if !is_camel_sitting(mob) {
        return;
    }
    living::make_sound(me, mob, pose_sound(mob, false));
    set_pose(mob, Pose::Standing);
    living::own_game_event(me, ctx, crate::game_event::GameEvent::EntityAction);
    reset_last_pose_change_tick(mob, time);
}

/// `standUpInstantly()`：不发声，直接站直并把姿势计时推到满（`CamelPanic.start`、
/// `actuallyHurt`、坐在水里时调用）。
///
/// `standUpInstantly()`: no sound, stand up at once and backdate the pose change to a full
/// stand (`CamelPanic.start`, `actuallyHurt`, sitting in water).
pub fn stand_up_instantly(mob: &mut Mob, time: i64) {
    set_pose(mob, Pose::Standing);
    reset_last_pose_change_tick_to_full_stand(mob, time);
}

/// `standUpInstantly()` 并发出 `ENTITY_ACTION`。
///
/// `standUpInstantly()` together with its `ENTITY_ACTION` game event.
pub(super) fn stand_up_instantly_in(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    time: i64,
) {
    set_pose(mob, Pose::Standing);
    living::own_game_event(me, ctx, crate::game_event::GameEvent::EntityAction);
    reset_last_pose_change_tick_to_full_stand(mob, time);
}

/// `Camel.actuallyHurt` 在 `super` 之前先 `standUpInstantly()`。
pub(super) fn after_actually_hurt(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    time: i64,
) {
    stand_up_instantly_in(me, mob, ctx, time);
}

/// `CamelMoveControl.tick`：移动控制还想走、没拴绳、坐着、过了换姿势过渡，就站起来
/// （`super.tick()` 之前）。
///
/// `CamelMoveControl.tick`: before `super.tick()`, stand up when the move control
/// still wants to move, the camel is unleashes, sitting and past the pose transition.
pub(super) fn before_move_control(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    time: i64,
) {
    if mob.mover.operation == super::control::Operation::MoveTo
        && !super::leash::is_leashed(mob)
        && is_camel_sitting(mob)
        && !is_in_pose_transition(mob, time)
        && can_camel_change_pose(me, mob, ctx)
    {
        stand_up_in(me, mob, ctx, time);
    }
}

/// `Camel.onSyncedDataUpdated` 在首刻之后才响应 DASH 变化，已有的倒计时不会重新开始。
///
/// A DASH change after the first tick starts the cooldown only if it is idle.
pub(super) fn set_dashing(me: &Entity, mob: &mut Mob, dashing: bool) {
    if mob.camel.dashing != dashing && !me.first_tick && mob.camel.dash_cooldown == 0 {
        mob.camel.dash_cooldown = DASH_COOLDOWN_TICKS;
    }
    mob.camel.dashing = dashing;
}

/// `Camel.tick` 在 `super.tick()` 之后：冲刺标志复位、冷却倒数、`refuseToMove` 夹头、
/// 坐在水里立刻站起。
///
/// `Camel.tick` after `super.tick()`: clear the dash flag, count down the cooldown, clamp
/// the head while refusing to move, and stand up instantly when sitting in water.
pub(super) fn tick_after(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if mob.camel.dashing
        && mob.camel.dash_cooldown < 50
        && (me.on_ground || living::is_in_liquid(me, mob) || me.vehicle.is_some())
    {
        set_dashing(me, mob, false);
    }
    if mob.camel.dash_cooldown > 0 {
        mob.camel.dash_cooldown -= 1;
        if mob.camel.dash_cooldown == 0 {
            // 直接由世界在方块中心播放，不走实体的静音判断。
            // The level plays this at the block center even for a silent camel.
            let pos = me.block_position();
            mob.events.push(super::MobEvent::Sound {
                sound: if mob.mob_type == MobType::CamelHusk {
                    "minecraft:entity.camel_husk.dash_ready"
                } else {
                    "minecraft:entity.camel.dash_ready"
                },
                volume: 1.0,
                pitch: 1.0,
                position: mc_bamboo_core::Vec3::new(
                    f64::from(pos.x) + 0.5,
                    f64::from(pos.y) + 0.5,
                    f64::from(pos.z) + 0.5,
                ),
                hostile: false,
                seed: None,
            });
        }
    }
    let time = ctx.blocks().game_time();
    if refuse_to_move(mob, time) {
        // `LookControl.clampHeadRotationToBody()`：`rotateIfNecessary(head, body, 30)`。
        // `LookControl.clampHeadRotationToBody()`: `rotateIfNecessary(head, body, 30)`.
        mob.y_head_rot = mth::rotate_if_necessary(mob.y_head_rot, mob.y_body_rot, MAX_HEAD_Y_ROT);
    }
    if is_camel_sitting(mob) && me.in_water {
        stand_up_instantly_in(me, mob, ctx, time);
    }
}

/// `Camel.travel`：`refuseToMove && onGround` 时把水平速度和输入清零。
///
/// `Camel.travel`: zero the horizontal velocity and input while refusing to move on ground.
pub(super) fn travel(me: &mut Entity, mob: &mut Mob, time: i64, input: &mut mc_bamboo_core::Vec3) {
    if refuse_to_move(mob, time) && me.on_ground {
        use mc_bamboo_core::Vec3;
        me.delta = Vec3::new(0.0, me.delta.y, 0.0);
        *input = Vec3::new(0.0, input.y, 0.0);
    }
}

/// `Camel.getMaxHeadYRot()`：30（其余生物见 `living::max_head_y_rot`）。
pub(super) const fn max_head_y_rot() -> f32 {
    MAX_HEAD_Y_ROT
}

// ---- 行为 ----
// ---- Behaviours ----

/// `CamelAi` 里的骆驼专属行为。
///
/// The camel-only behaviour of `CamelAi`.
#[derive(Debug, Clone, PartialEq)]
pub enum Behavior {
    /// `CamelAi.RandomSitting(20)`：`Behavior`（60 刻），到点就坐下 / 站起。
    ///
    /// `CamelAi.RandomSitting(20)`: a `Behavior` (60 ticks) that sits down / stands up.
    RandomSitting,
}

/// `RandomSitting.minimalPoseTicks = 20 * 20`。
const RANDOM_SITTING_MINIMAL_POSE_TICKS: i64 = 400;

impl Behavior {
    /// `RandomSitting` 继承自 `Behavior`（`new Behavior(Map.of())` 是 60 / 60 刻）。
    pub(super) fn class(&self) -> Class {
        Class::Timed { min: 60, max: 60 }
    }

    pub(super) fn required(&self) -> &'static [(MemoryType, MemoryStatus)] {
        &[]
    }

    pub(super) fn name(&self) -> &'static str {
        "RandomSitting"
    }

    /// `RandomSitting.checkExtraStartConditions`。
    pub(super) fn extra_start(&self, cx: &mut Cx) -> bool {
        let mob = &*cx.mob;
        !cx.me.in_water
            && pose_time(mob, cx.time) >= RANDOM_SITTING_MINIMAL_POSE_TICKS
            && !super::leash::is_leashed(mob)
            && cx.me.on_ground
            && !super::goals::has_controlling_passenger(cx.me, mob, cx.ctx)
            && can_camel_change_pose(cx.me, mob, cx.ctx)
    }

    pub(super) fn start(&self, cx: &mut Cx) {
        if is_camel_sitting(cx.mob) {
            stand_up(cx);
        } else if !cx.memories.has(MemoryType::IsPanicking) {
            sit_down(cx);
        }
    }

    /// `RandomSitting` 没有覆盖 `Behavior.canStillUse`，基类恒假：坐下 / 站起是
    /// 一次性动作，起跑的这一刻 `tickOrStop` 就把它停下，闸门随即也停。
    ///
    /// `RandomSitting` does not override `Behavior.canStillUse`, whose base returns
    /// false: sitting / standing is a one-shot action, stopped by `tickOrStop` on the
    /// very tick it starts, which also stops the gate.
    pub(super) fn can_still_use(&self, _cx: &mut Cx) -> bool {
        false
    }

    pub(super) fn tick(&self, _cx: &mut Cx) {}

    pub(super) fn stop(&self, _cx: &mut Cx) {}

    pub(super) fn trigger(&self, _cx: &mut Cx) -> bool {
        false
    }
}

// ---- 大脑 ----
// ---- Brain ----

/// `Camel.BRAIN_PROVIDER`：四个传感器，核心、闲逛两个活动；`initMemories` 是空的，
/// 不取随机数。
///
/// `Camel.BRAIN_PROVIDER`: four sensors, core and idle activities; `initMemories` is empty
/// and draws nothing.
pub(super) fn brain() -> Brain {
    use crate::entity::mob::brain::{BrainTemplate, TemplateCache, template_cache};
    static TEMPLATE: TemplateCache = template_cache();
    Brain::cached(&TEMPLATE, || {
        BrainTemplate::new(
            &[
                SensorKind::NearestLivingEntities,
                SensorKind::HurtBy,
                SensorKind::FoodTemptations,
                SensorKind::NearestAdult,
            ],
            vec![core_activity(), idle_activity()],
        )
    })
}

fn core_activity() -> ActivityData {
    ActivityData::sequential(
        Activity::Core,
        0,
        vec![
            Kind::Swim { chance: 0.8 },
            // `CamelPanic(4.0)`：`AnimalPanic` 的子类，由 `Kind::AnimalPanic` 按 `MobType`
            // 补上 `!isMobControlled` 和 `start` 里的 `standUpInstantly`。
            // `CamelPanic(4.0)`: an `AnimalPanic` subclass; `Kind::AnimalPanic` adds
            // `!isMobControlled` and `standUpInstantly` on start when `MobType::Camel`.
            Kind::AnimalPanic {
                speed: 4.0,
                environmental: false,
                armadillo: false,
                camel: true,
            },
            Kind::LookAtTargetSink { min: 45, max: 90 },
            Kind::MoveToTargetSink(MoveToTargetSink::new(false)),
            Kind::CountDownCooldown(MemoryType::TemptationCooldownTicks),
            Kind::CountDownCooldown(MemoryType::GazeCooldownTicks),
        ],
    )
}

fn idle_activity() -> ActivityData {
    ActivityData::with_priorities(
        Activity::Idle,
        vec![
            (
                0,
                Kind::LookAtPlayerSometimes {
                    max_dist: 6.0,
                    min_interval: 30,
                    max_interval: 60,
                    ticks_until_next_start: 0,
                },
            ),
            (
                1,
                Kind::MakeLove {
                    partner: MobType::Camel,
                    speed: 1.0,
                    close_enough: 2,
                    spawn_child_at: 0,
                },
            ),
            (
                2,
                Kind::Gate(Box::new(Gate::run_one(
                    Vec::new(),
                    vec![
                        (
                            Kind::FollowTemptation {
                                speed: Speed::fixed(2.5),
                                close_adult: 3.5,
                                close_baby: 2.5,
                                look_in_eyes: false,
                            },
                            1,
                        ),
                        (
                            Kind::trigger_if(
                                super::brain::behavior::BodyPredicate::CamelNotRefuseToMove,
                                Kind::BabyFollowAdult {
                                    min: 5,
                                    max: 16,
                                    speed: Speed::fixed(2.5),
                                },
                            ),
                            1,
                        ),
                    ],
                ))),
            ),
            (
                3,
                Kind::RandomLookAround {
                    min_interval: 150,
                    max_interval: 250,
                    max_yaw: 30.0,
                    min_pitch: 0.0,
                    pitch_range: 0.0,
                },
            ),
            (
                4,
                Kind::Gate(Box::new(Gate::run_one(
                    vec![(MemoryType::WalkTarget, ValueAbsent)],
                    vec![
                        (
                            Kind::trigger_if(
                                super::brain::behavior::BodyPredicate::CamelNotRefuseToMove,
                                Kind::RandomStroll {
                                    speed: 2.0,
                                    horizontal: 10,
                                    vertical: 7,
                                },
                            ),
                            1,
                        ),
                        (
                            Kind::trigger_if(
                                super::brain::behavior::BodyPredicate::CamelNotRefuseToMove,
                                Kind::WalkTargetFromLook {
                                    speed: Speed::fixed(2.0),
                                    close_enough: 3,
                                },
                            ),
                            1,
                        ),
                        (Kind::Camel(Behavior::RandomSitting), 1),
                        (Kind::DoNothing { min: 30, max: 60 }, 1),
                    ],
                ))),
            ),
        ],
    )
}

/// `Camel.customServerAiStep`：`getBrain().tick(...)` 再 `updateActivity`（只留 `IDLE`）。
///
/// `Camel.customServerAiStep`: `getBrain().tick(...)` then `updateActivity` (`IDLE` only).
pub(super) fn custom_server_ai_step(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if let Some(mut brain) = mob.brain.take() {
        let gap = ctx.throttle_plan().decision_gap;
        brain.tick_by(me, mob, ctx, gap);
        brain.set_active_activity_to_first_valid(&[Activity::Idle]);
        mob.brain = Some(brain);
    }
}

/// `finalizeSpawn` 里的 `resetLastPoseChangeTickToFullStand(gameTime)`（自然刷怪 / 刷怪蛋）。
///
/// `finalizeSpawn`'s `resetLastPoseChangeTickToFullStand(gameTime)` (natural / spawn-egg).
pub(super) fn finalize_pose(entity: &mut Entity, time: i64) {
    entity.with_mob(|_, mob| reset_last_pose_change_tick_to_full_stand(mob, time));
}

/// `readAdditionalSaveData`：读 `LastPoseTick`，负数设成坐姿。
///
/// `readAdditionalSaveData`: read `LastPoseTick`; a negative value means sitting.
pub fn read_pose(mob: &mut Mob, pose_tick: i64) {
    set_pose(
        mob,
        if pose_tick < 0 {
            Pose::Sitting
        } else {
            Pose::Standing
        },
    );
    reset_last_pose_change_tick(mob, pose_tick);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pose_time_wraps_for_the_minimum_saved_tick() {
        let mut mob = Mob::new(MobType::Camel);
        read_pose(&mut mob, i64::MIN);
        assert_eq!(pose_time(&mob, 1000), i64::MIN + 1000);
        assert!(is_in_pose_transition(&mob, 1000));
    }

    /// 场景里的骆驼 `LAST_POSE_CHANGE_TICK = 0`：`gameTime` 小于是过渡、大于是站直。
    /// A scene camel has `LAST_POSE_CHANGE_TICK = 0`: transitioning early, standing later.
    #[test]
    fn initial_pose_transition_follows_game_time() {
        let mob = Mob::new(MobType::Camel);
        assert_eq!(mob.camel.last_pose_change_tick, 0);
        assert!(!is_camel_sitting(&mob));
        assert!(is_in_pose_transition(&mob, 0));
        assert!(refuse_to_move(&mob, 0));
        assert!(!refuse_to_move(&mob, 52));
        assert_eq!(pose_time(&mob, 52), 52);
    }

    /// 坐下过渡 40 刻、站起过渡 52 刻，符合同步值。
    /// Sitting-down transitions 40 ticks, standing-up 52, per the synced value.
    #[test]
    fn sit_and_stand_transitions() {
        let mut mob = Mob::new(MobType::Camel);
        reset_last_pose_change_tick(&mut mob, -100); // 坐着，100 刻前坐下
        assert!(is_camel_sitting(&mob));
        assert!(!is_in_pose_transition(&mob, 100 + 40));
        assert!(is_in_pose_transition(&mob, 100 + 39));
        reset_last_pose_change_tick(&mut mob, 100); // 站起
        assert!(!is_camel_sitting(&mob));
        assert!(is_in_pose_transition(&mob, 100 + 51));
        assert!(!is_in_pose_transition(&mob, 100 + 52));
    }

    /// `standUpInstantly` 把姿势计时推到满站，符号为正。
    /// `standUpInstantly` backdates to a full stand, with a positive sign.
    #[test]
    fn stand_up_instantly_reaches_full_stand() {
        let mut mob = Mob::new(MobType::Camel);
        reset_last_pose_change_tick(&mut mob, -200);
        stand_up_instantly(&mut mob, 300);
        assert_eq!(mob.camel.pose, Pose::Standing);
        assert!(!refuse_to_move(&mob, 300));
        assert_eq!(pose_time(&mob, 300), FULL_STAND_BACKDATE);
    }

    /// `START_RIDING_JUMP`：上鞍的骆驼只有不坐着、不在换姿势时才冲刺（`canJump` 的
    /// `!refuseToMove()`），冲刺放 `getDashingSound`、置 DASH；鹦鹉螺按 `isUnderWater` 选音效。
    ///
    /// `START_RIDING_JUMP`: a saddled camel dashes only when not sitting and not changing
    /// pose (`!refuseToMove()` in `canJump`), playing `getDashingSound` and setting DASH;
    /// a nautilus picks its sound from `isUnderWater`.
    #[test]
    fn riding_jump_dashes_only_when_the_camel_may_move() {
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

        use crate::entity::mob::{RidingJump, start_riding_jump};

        let dash_sounds = |mob: &Mob| {
            mob.events
                .iter()
                .filter_map(|event| match event {
                    super::super::MobEvent::Sound { sound, .. } => Some(*sound),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        for (kind, sound) in [
            (MobType::Camel, "minecraft:entity.camel.dash"),
            (MobType::CamelHusk, "minecraft:entity.camel_husk.dash"),
        ] {
            let mut entity = Entity::by_mob_type(kind, mc_bamboo_core::Vec3::new(0.5, 64.0, 0.5));
            entity
                .with_mob(|me, mob| {
                    mob.events.clear();
                    // 没上鞍：拒绝。 / Unsaddled: refused.
                    assert_eq!(start_riding_jump(me, mob, 50, 1000), RidingJump::Refused);
                    mob.equipment
                        .set(EquipmentSlot::Saddle, ItemStack::new(items::SADDLE, 1));
                    // 坐着：`refuseToMove()`，拒绝。 / Sitting: `refuseToMove()`, refused.
                    reset_last_pose_change_tick(mob, -100);
                    assert_eq!(start_riding_jump(me, mob, 50, 1000), RidingJump::Refused);
                    // 刚站起、还在 52 刻过渡里：拒绝。 / Still in the 52-tick stand-up: refused.
                    reset_last_pose_change_tick(mob, 990);
                    assert_eq!(start_riding_jump(me, mob, 50, 1000), RidingJump::Refused);
                    assert!(mob.events.is_empty() && !mob.camel.dashing);
                    // 站直以后：冲刺。 / Fully standing: dash.
                    assert_eq!(start_riding_jump(me, mob, 50, 1042), RidingJump::Dashed);
                    assert!(mob.camel.dashing);
                    assert_eq!(dash_sounds(mob), [sound]);
                })
                .unwrap();
        }
        for (under_water, sound) in [
            (true, "minecraft:entity.nautilus.dash"),
            (false, "minecraft:entity.nautilus.dash_land"),
        ] {
            let mut entity =
                Entity::by_mob_type(MobType::Nautilus, mc_bamboo_core::Vec3::new(0.5, 64.0, 0.5));
            entity.in_water = true;
            entity
                .with_mob(|me, mob| {
                    mob.events.clear();
                    mob.was_eye_in_water = under_water;
                    mob.equipment
                        .set(EquipmentSlot::Saddle, ItemStack::new(items::SADDLE, 1));
                    assert_eq!(start_riding_jump(me, mob, 50, 0), RidingJump::Dashed);
                    assert!(mob.nautilus.dashing);
                    assert_eq!(dash_sounds(mob), [sound]);
                })
                .unwrap();
        }
    }

    /// 大脑是 core + idle 两个活动，传感器四个，行为表按优先级排好。
    /// The brain is two activities (core, idle) with four sensors.
    #[test]
    fn camel_brain_activities_and_sensors() {
        let brain = brain();
        assert_eq!(brain.active_names(), vec!["core", "idle"]);
        assert_eq!(brain.sensors.len(), 4);
        // 两个活动：核心 6 个行为、闲逛 5 个优先级；没有别的活动。
        // Two activities: core (6 behaviours) and idle (5 priorities), nothing else.
        let activities = brain.table_activities();
        assert!(activities.contains(&Activity::Core));
        assert!(activities.contains(&Activity::Idle));
        assert!(
            activities
                .iter()
                .all(|a| matches!(a, Activity::Core | Activity::Idle))
        );
    }

    /// 尺寸：成年、成年坐姿、幼年、幼年坐姿。
    /// Dimensions: adult, adult sitting, baby, baby sitting.
    #[test]
    fn camel_dimensions_match_vanilla() {
        assert_eq!(dimensions(false, false), (1.7, 2.375, 2.275));
        assert_eq!(dimensions(true, false), (0.95, 1.4, 1.38));
        assert_eq!(dimensions(true, true), (0.95, 0.425, 0.41));
        let (_, height, eye) = dimensions(false, true);
        assert!((height - 0.945).abs() < 1e-6);
        assert_eq!(eye, 0.845);
    }

    /// `setPose` 换姿势时把动态眼高写回：坐下 0.845 / 站起 2.275，幼年另算。
    /// `setPose` writes back the live eye height: 0.845 sitting / 2.275 standing,
    /// with separate baby values.
    #[test]
    fn pose_change_updates_eye_height() {
        let mut mob = Mob::new(MobType::Camel);
        assert_eq!(mob.eye_height, 2.275);
        set_pose(&mut mob, Pose::Sitting);
        assert_eq!(mob.eye_height, 0.845);
        set_pose(&mut mob, Pose::Standing);
        assert_eq!(mob.eye_height, 2.275);
        mob.age = -24000;
        set_pose(&mut mob, Pose::Sitting);
        assert_eq!(mob.eye_height, 0.41);
    }
    fn public(baby: bool, pose_tick: i64) -> MobPublic {
        let mut camel = Entity::by_mob_type(MobType::Camel, mc_bamboo_core::Vec3::default());
        camel.with_mob(|_, mob| {
            if baby {
                mob.age = -24000;
            }
            read_pose(mob, pose_tick);
        });
        match camel.split().public.kind {
            crate::entity::KindPublic::Mob(mob) => *mob,
            _ => unreachable!("a camel is a mob"),
        }
    }

    /// `Camel.getPassengerAttachmentPoint` 在过渡之外的几个点：站稳时背高 `2.375 - 0.375`，
    /// 坐稳时 `0.945 - 0.375 + 0.2`；两人时后座 z = -0.7，乘客是动物再加 0.2；幼年的身高另算、
    /// 减 0.09375，z 乘 `getAgeScale() = 0.6`。过渡里的插值由 `player_event_ride_camel_*` 对拍。
    ///
    /// A few points of `Camel.getPassengerAttachmentPoint` outside transitions: settled and
    /// standing the back is at `2.375 - 0.375`, seated at `0.945 - 0.375 + 0.2`; with two
    /// passengers the back seat is at z = -0.7, plus 0.2 for an animal; a baby has its own
    /// height, minus 0.09375, and z times `getAgeScale() = 0.6`. The interpolation through
    /// transitions is covered by the `player_event_ride_camel_*` oracle cases.
    #[test]
    fn passenger_attachment_follows_pose_seat_and_age() {
        let time = 1000;
        let standing = public(false, 0);
        let at = passenger_attachment(&standing, 0.0, time, 0, 1, false);
        assert_eq!((at.x, at.y, at.z), (0.0, 2.0, 0.5));
        let at = passenger_attachment(&standing, 0.0, time, 1, 2, false);
        assert_eq!((at.y, at.z), (2.0, f64::from(-0.7_f32)));
        let at = passenger_attachment(&standing, 0.0, time, 1, 2, true);
        assert_eq!(at.z, f64::from(-0.7_f32 + 0.2));
        let at = passenger_attachment(&standing, 0.0, time, 0, 1, true);
        assert_eq!(at.z, 0.5, "the animal bonus needs two passengers");

        let seated = public(false, -1);
        let at = passenger_attachment(&seated, 0.0, time, 0, 1, false);
        let back = 1.43_f32 - (1.43_f32 - 0.2);
        let expected = (f64::from(2.375_f32 - 1.43) - 0.375 + f64::from(back)) as f32;
        assert_eq!(at.y, f64::from(expected));

        let baby = public(true, 0);
        let at = passenger_attachment(&baby, 0.0, time, 0, 1, false);
        assert_eq!(at.y, f64::from((f64::from(1.4_f32) - 0.093_75) as f32));
        assert_eq!(at.z, f64::from(0.5_f32 * 0.6));

        // 朝向 90 度（面朝 -x）时前座挪到 x = -0.5。 / Facing 90 degrees (-x) moves the
        // front seat to x = -0.5.
        let at = passenger_attachment(&standing, 90.0, time, 0, 1, false);
        assert!((at.x + 0.5).abs() < 1.0e-6 && at.z.abs() < 1.0e-6, "{at:?}");
    }
}
