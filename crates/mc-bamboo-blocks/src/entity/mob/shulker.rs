//! 潜影贝，官方 `Shulker`（`AbstractGolem` + `Enemy`）和它的六个内部类。
//!
//! 潜影贝贴在一个方块面上（`AttachFace`），位置永远钉在方块中心；壳的开合量
//! （`Peek`，0–100）决定碰撞箱沿贴面反方向伸出多少，打开时把挡在前面的实体推开。
//! 关着时护甲 +20、箭打不动；贴不住时找新面，找不到就在 ±8 格里瞬移。
//! 有目标时打开壳射潜影弹，被潜影弹打中（壳开着且瞬移成功）时按附近同类数抽签复制。
//! 速度恒为 0，`setDeltaMovement` 不生效，别的生物推不动它。
//!
//! The vanilla `Shulker` (an `AbstractGolem` + `Enemy`) and its six inner classes.
//! It is attached to a block face, pinned to the block centre; the lid (`Peek`,
//! 0-100) decides how far the box extends away from the face, pushing entities in
//! the way as it opens. Shut, it gains 20 armour and ignores arrows. When it can no
//! longer stay it looks for a new face or teleports within ±8 blocks. With a target
//! it opens and fires bullets; a bullet hit (lid open and a successful teleport)
//! rolls a duplication against the number of nearby shulkers. Its velocity is always
//! zero, `setDeltaMovement` is ignored and other mobs cannot push it.

use mc_bamboo_core::{Aabb, BlockPos, Direction, Vec3, mth};
use mc_bamboo_data::{
    registries::{attribute, entity_type as types},
    tags::block_tags,
};
use mc_bamboo_nbt::Tag;

use super::{
    DamageKind, DamageSource, Mob, MobType,
    attributes::{Attributes, Modifier, Operation},
    goals::{Flag, Goal, GoalSelector, TargetType, reduced_tick_delay},
    living,
};
use crate::{
    archive::tag,
    entity::{
        Entity, EntityUid, KindPublic,
        ctx::{BlockView, Command, EntityCtx},
    },
    game_event::{GameEvent, dispatch::EventContext},
    shape,
};

/// `Shulker.NO_COLOR`：`DATA_COLOR_ID` 的缺省值，表示没染色（紫色）。
///
/// `Shulker.NO_COLOR`: the `DATA_COLOR_ID` default meaning undyed (purple).
pub const NO_COLOR: i8 = 16;

/// `Shulker.COVERED_ARMOR_MODIFIER_ID`。
pub const COVERED_ARMOR_MODIFIER: &str = "minecraft:covered";

/// `Shulker.COVERED_ARMOR_MODIFIER` 的护甲加值（`ADD_VALUE`）。
///
/// The armour bonus of `Shulker.COVERED_ARMOR_MODIFIER` (`ADD_VALUE`).
pub const COVERED_ARMOR: f64 = 20.0;

/// `Shulker.MAX_TELEPORT_DISTANCE`。
pub const MAX_TELEPORT_DISTANCE: i32 = 8;

/// `Shulker.TELEPORT_STEPS`：一次瞬移最多试几个随机点。
///
/// `Shulker.TELEPORT_STEPS`: random spots tried per teleport.
pub const TELEPORT_STEPS: i32 = 5;

/// `Shulker.PEEK_PER_TICK`。
pub const PEEK_PER_TICK: f32 = 0.05;

/// `Shulker.createAttributes()` 的最大生命。
///
/// Max health from `Shulker.createAttributes()`.
pub const MAX_HEALTH: f64 = 30.0;

/// `Shulker.getMaxHeadXRot()` / `getMaxHeadYRot()`。
pub const MAX_HEAD_ROT: f32 = 180.0;

/// 潜影贝自己的状态（同步数据和客户端也算的开合插值）。
///
/// The shulker's own state: synced values and the peek interpolation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shulker {
    /// `DATA_ATTACH_FACE_ID`：贴着的面，缺省 `DOWN`。
    ///
    /// `DATA_ATTACH_FACE_ID`: the attached face, `DOWN` by default.
    pub attach_face: Direction,
    /// `DATA_PEEK_ID`：开合的原始值（字节），0 是关着。
    ///
    /// `DATA_PEEK_ID`: the raw lid value (a byte), 0 when shut.
    pub peek: i8,
    /// `DATA_COLOR_ID`：16（或大于 15）表示没染色。
    ///
    /// `DATA_COLOR_ID`: 16 (or anything above 15) means undyed.
    pub color: i8,
    /// `currentPeekAmount`。
    pub current_peek: f32,
    /// `currentPeekAmountO`。
    pub current_peek_o: f32,
    /// 上一次 `refreshDimensions` 用的高度倍数：贴在下面且张开时是 `1 + currentPeek`，
    /// 否则 1。官方的 `dimensions` 只在 `refreshDimensions` 时换。
    ///
    /// The height factor of the last `refreshDimensions`: `1 + currentPeek` while
    /// attached down and open, 1 otherwise. Vanilla only swaps `dimensions` there.
    pub height_scale: f32,
}

impl Default for Shulker {
    fn default() -> Self {
        Self {
            attach_face: Direction::Down,
            peek: 0,
            color: NO_COLOR,
            current_peek: 0.0,
            current_peek_o: 0.0,
            height_scale: 1.0,
        }
    }
}

impl Shulker {
    /// `isClosed()`：原始开合值是 0。
    ///
    /// `isClosed()`: the raw peek is 0.
    pub const fn is_closed(&self) -> bool {
        self.peek == 0
    }

    /// `getColor()`：16 或大于 15 是没染色。
    ///
    /// `getColor()`: 16 or anything above 15 is undyed.
    pub const fn dye_color(&self) -> Option<i8> {
        if self.color == NO_COLOR || self.color > 15 {
            None
        } else {
            Some(self.color)
        }
    }

    /// 碰撞箱的覆盖：张开的方向（贴面的反方向）和 `getPhysicalPeek(currentPeekAmount)`。
    ///
    /// The bounding-box override: the opening direction (opposite the attached face)
    /// and `getPhysicalPeek(currentPeekAmount)`.
    pub fn box_override(&self) -> (Direction, f32) {
        (
            self.attach_face.opposite(),
            physical_peek(self.current_peek),
        )
    }

    /// 同步层要读的那一半。
    ///
    /// The half the sync layer reads.
    pub const fn public(&self) -> ShulkerPublic {
        ShulkerPublic {
            attach_face: self.attach_face,
            peek: self.peek,
            color: self.color,
            current_peek: self.current_peek,
            height_scale: self.height_scale,
        }
    }
}

/// 别的实体和同步层读得到的潜影贝状态。
///
/// The shulker state other entities and the sync layer can read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShulkerPublic {
    pub attach_face: Direction,
    pub peek: i8,
    pub color: i8,
    pub current_peek: f32,
    pub height_scale: f32,
}

impl Default for ShulkerPublic {
    fn default() -> Self {
        Shulker::default().public()
    }
}

impl ShulkerPublic {
    /// 和 [`Shulker::box_override`] 相同。
    ///
    /// Same as [`Shulker::box_override`].
    pub fn box_override(&self) -> (Direction, f32) {
        (
            self.attach_face.opposite(),
            physical_peek(self.current_peek),
        )
    }
}

/// `Shulker.createAttributes()`：`Mob.createMobAttributes()` 加最大生命 30。
///
/// `Shulker.createAttributes()`: `Mob.createMobAttributes()` plus 30 max health.
pub(super) fn attributes() -> Attributes {
    let mut attributes = Attributes::mob();
    attributes.set_base(attribute::MAX_HEALTH, MAX_HEALTH);
    attributes
}

/// `Shulker.registerGoals` 的行为目标。
///
/// The behaviour goals of `Shulker.registerGoals`.
pub(super) fn goals() -> GoalSelector {
    GoalSelector::from_ordered_pairs(vec![
        (
            1,
            Goal::LookAtPlayer {
                look_distance: 8.0,
                probability: 0.02,
                look_at: None,
                look_time: 0,
            },
        ),
        (4, Goal::Shulker(ShulkerGoal::Attack { attack_time: 0 })),
        (7, Goal::Shulker(ShulkerGoal::Peek { peek_time: 0 })),
        (
            8,
            Goal::RandomLookAround {
                rel_x: 0.0,
                rel_z: 0.0,
                look_time: 0,
            },
        ),
    ])
}

/// `Shulker.registerGoals` 的目标选择：受伤反击（叫同类）、找玩家、有队伍时打敌对生物。
///
/// The target goals of `Shulker.registerGoals`: retaliation (alerting other
/// shulkers), the player search and, with a team, the hostile-mob defence.
pub(super) fn target_goals() -> GoalSelector {
    GoalSelector::from_ordered_pairs(vec![
        (
            1,
            Goal::HurtByTarget {
                timestamp: 0,
                unseen_ticks: 0,
            },
        ),
        (2, Goal::nearest_target(TargetType::Player)),
        (3, Goal::nearest_target(TargetType::ShulkerDefense)),
    ])
}

/// `Shulker` 的两个自有行为目标。
///
/// The shulker's two own behaviour goals.
#[derive(Debug, Clone, PartialEq)]
pub enum ShulkerGoal {
    /// `ShulkerAttackGoal`：打开壳，隔 20–110 刻射一发潜影弹。
    ///
    /// `ShulkerAttackGoal`: open up and fire a bullet every 20-110 ticks.
    Attack { attack_time: i32 },
    /// `ShulkerPeekGoal`：没有目标时偶尔打开一会儿。
    ///
    /// `ShulkerPeekGoal`: peek open for a while now and then without a target.
    Peek { peek_time: i32 },
}

impl ShulkerGoal {
    pub(super) const fn flags(&self) -> &'static [Flag] {
        match self {
            Self::Attack { .. } => &[Flag::Move, Flag::Look],
            Self::Peek { .. } => &[],
        }
    }

    pub(super) const fn name(&self) -> &'static str {
        match self {
            Self::Attack { .. } => "ShulkerAttackGoal",
            Self::Peek { .. } => "ShulkerPeekGoal",
        }
    }

    /// `requiresUpdateEveryTick`：只有攻击目标每刻跑。
    ///
    /// `requiresUpdateEveryTick`: only the attack goal runs every tick.
    pub(super) const fn every_tick(&self) -> bool {
        matches!(self, Self::Attack { .. })
    }

    pub(super) fn can_use(&mut self, me: &mut Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
        match self {
            // `ShulkerAttackGoal.canUse`：目标活着且不是和平难度。
            // `ShulkerAttackGoal.canUse`: a living target outside peaceful.
            Self::Attack { .. } => {
                living_target(mob, ctx).is_some() && ctx.blocks().difficulty() != 0
            }
            // `ShulkerPeekGoal.canUse`：没有目标时抽 `nextInt(reducedTickDelay(40))`，
            // 中了还要贴得住。
            // `ShulkerPeekGoal.canUse`: without a target draw
            // `nextInt(reducedTickDelay(40))`, then the face must still hold.
            Self::Peek { .. } => {
                mob.target.is_none()
                    && me.random.next_int_bounded(reduced_tick_delay(40)) == 0
                    && can_stay_at(me, mob, ctx, me.block_position(), mob.shulker.attach_face)
            }
        }
    }

    pub(super) fn can_continue(&mut self, me: &mut Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
        match self {
            // `Goal.canContinueToUse` 缺省就是 `canUse()`。
            // `Goal.canContinueToUse` defaults to `canUse()`.
            Self::Attack { .. } => self.can_use(me, mob, ctx),
            Self::Peek { peek_time } => mob.target.is_none() && *peek_time > 0,
        }
    }

    pub(super) fn start(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        match self {
            Self::Attack { attack_time } => {
                *attack_time = 20;
                set_raw_peek(me, mob, ctx, 100);
            }
            Self::Peek { peek_time } => {
                // `adjustedTickDelay(20 * (1 + nextInt(3)))`：不是每刻目标，折半。
                // `adjustedTickDelay(20 * (1 + nextInt(3)))`: not every tick, so halved.
                *peek_time = reduced_tick_delay(20 * (1 + me.random.next_int_bounded(3)));
                set_raw_peek(me, mob, ctx, 30);
            }
        }
    }

    pub(super) fn stop(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        match self {
            Self::Attack { .. } => set_raw_peek(me, mob, ctx, 0),
            Self::Peek { .. } => {
                if mob.target.is_none() {
                    set_raw_peek(me, mob, ctx, 0);
                }
            }
        }
    }

    pub(super) fn tick(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        match self {
            Self::Attack { attack_time } => attack_tick(attack_time, me, mob, ctx),
            Self::Peek { peek_time } => *peek_time -= 1,
        }
    }
}

/// 当前目标（`getTarget()`）活着时给出它的 uid、位置、高度和是不是玩家。
///
/// The current target (`getTarget()`) when alive: uid, position, height and
/// whether it is a player.
fn living_target(mob: &Mob, ctx: &dyn EntityCtx) -> Option<TargetFacts> {
    let uid = mob.target?;
    target_facts(ctx, uid).filter(|facts| facts.alive)
}

/// 潜影弹选路要的目标事实。
///
/// The target facts bullet steering needs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetFacts {
    pub uid: EntityUid,
    pub position: Vec3,
    pub height: f32,
    pub eye_height: f32,
    pub alive: bool,
    pub player: bool,
    pub spectator: bool,
}

/// 按 uid 找一个实体或玩家的位置和尺寸。
///
/// Look an entity or a player up by uid for its position and size.
pub(crate) fn target_facts(ctx: &dyn EntityCtx, uid: EntityUid) -> Option<TargetFacts> {
    if let Some(player) = ctx.player(uid) {
        return Some(TargetFacts {
            uid,
            position: player.position,
            height: player.height,
            eye_height: player.eye_height,
            alive: player.alive,
            player: true,
            spectator: player.spectator,
        });
    }
    let mut found = None;
    ctx.with_other(uid, &mut |other| {
        let (_, height) = other.kind.dimensions();
        let (alive, eye_height) = match &other.kind {
            KindPublic::Mob(mob) if mob.mob_type == MobType::Shulker => (
                !other.removed && mob.is_alive(),
                dimensions(mob.shulker.height_scale).2,
            ),
            KindPublic::Mob(mob) => (
                !other.removed && mob.is_alive(),
                mob.mob_type.dimensions(mob.baby).2,
            ),
            _ => (!other.removed, height * 0.85),
        };
        found = Some(TargetFacts {
            uid,
            position: other.position,
            height,
            eye_height,
            alive,
            player: false,
            spectator: false,
        });
    });
    found
}

/// `ShulkerDefenseAttackGoal.findTarget`：搜索区按贴面的轴收窄成 4 格，在里面找最近、
/// 看得见、不同队的 `Enemy` 生物（从眼睛高度量）。
///
/// `ShulkerDefenseAttackGoal.findTarget`: the search area narrows to 4 blocks along
/// the attached face's axis; pick the nearest visible `Enemy` mob outside the team,
/// measured from the eyes.
pub(super) fn nearest_defense_target(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
) -> Option<EntityUid> {
    let range = mob.attributes.value(attribute::FOLLOW_RANGE);
    let bounds = me.bounding_box();
    let area = match mob.shulker.attach_face.axis() {
        mc_bamboo_core::Axis::X => bounds.inflate(4.0, range, range),
        mc_bamboo_core::Axis::Z => bounds.inflate(range, range, 4.0),
        mc_bamboo_core::Axis::Y => bounds.inflate(range, 4.0, range),
    };
    let view = ctx.blocks();
    let team = living::mob_team(&me.uuid, mob, view);
    let mut candidates = Vec::new();
    ctx.for_each_other_in(area, &mut |other| {
        let KindPublic::Mob(public) = &other.kind else {
            return;
        };
        if other.uid == me.id
            || other.removed
            || !public.is_alive()
            || !public.mob_type.is_enemy()
            || team.is_some() && living::public_team(other, view) == team
        {
            return;
        }
        let eye = if public.mob_type == MobType::Shulker {
            dimensions(public.shulker.height_scale).2
        } else {
            public.mob_type.dimensions(public.baby).2
        };
        candidates.push((other.uid, other.position, eye));
    });
    let eye = Vec3::new(me.position.x, living::eye_y(me, mob), me.position.z);
    let limit = mth::java_max(range, 2.0);
    let mut best = -1.0_f64;
    let mut found = None;
    for (uid, position, target_eye) in candidates {
        if me.position.distance_to_sqr(position) > limit * limit {
            continue;
        }
        let target_eye = Vec3::new(position.x, position.y + f64::from(target_eye), position.z);
        if !living::has_line_of_sight(me, mob, view, uid, target_eye) {
            continue;
        }
        let distance = position.distance_to_sqr(eye);
        if best == -1.0 || distance < best {
            best = distance;
            found = Some(uid);
        }
    }
    found
}

/// `ShulkerAttackGoal.tick`。
fn attack_tick(attack_time: &mut i32, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if ctx.blocks().difficulty() == 0 {
        return;
    }
    *attack_time -= 1;
    let Some(target) = mob.target.and_then(|uid| target_facts(ctx, uid)) else {
        return;
    };
    // `lookAt(target, 180, 180)` 看的是目标的眼睛。
    // `lookAt(target, 180, 180)` aims at the target's eyes.
    mob.look.set_look_at(
        target.position.x,
        target.position.y + f64::from(target.eye_height),
        target.position.z,
        180.0,
        180.0,
    );
    let distance = me.position.distance_to_sqr(target.position);
    if distance < 400.0 {
        if *attack_time <= 0 {
            *attack_time = 20 + me.random.next_int_bounded(10) * 20 / 2;
            ctx.emit(
                Command::ShootShulkerBullet(super::super::shulker_bullet::BulletShot {
                    owner: me.id,
                    owner_uuid: me.uuid,
                    owner_box: me.bounding_box(),
                    target: target.uid,
                    axis: mob.shulker.attach_face.axis(),
                }),
                me,
            );
            let pitch = (me.random.next_float() - me.random.next_float()) * 0.2 + 1.0;
            living::play_sound(me, mob, "minecraft:entity.shulker.shoot", 2.0, pitch);
        }
    } else {
        super::enderman::set_target(me, mob, None);
    }
}

// ---- 形状 ----

/// `Shulker.getPhysicalPeek`：`0.5 - sin((0.5 + p) * PI) * 0.5`，全程 float。
///
/// `Shulker.getPhysicalPeek`: `0.5 - sin((0.5 + p) * PI) * 0.5`, all in float.
pub fn physical_peek(peek: f32) -> f32 {
    0.5 - mth::sin(f64::from((0.5 + peek) * std::f32::consts::PI)) * 0.5
}

/// `Shulker.getProgressDeltaAabb`：沿 `direction` 伸出 `max(from, to)`、收回
/// `1 + min(from, to)` 的那一段。
///
/// `Shulker.getProgressDeltaAabb`: the slab reaching `max(from, to)` along
/// `direction` and trimmed back by `1 + min(from, to)`.
pub fn progress_delta_aabb(
    scale: f32,
    direction: Direction,
    from: f32,
    to: f32,
    position: Vec3,
) -> Aabb {
    let half = f64::from(-scale) * 0.5;
    let base = Aabb::new(
        half,
        0.0,
        half,
        f64::from(scale) * 0.5,
        f64::from(scale),
        f64::from(scale) * 0.5,
    );
    let max = f64::from(mth::java_max_f32(from, to));
    let min = f64::from(mth::java_min_f32(from, to));
    let (sx, sy, sz) = direction.normal();
    let scale = f64::from(scale);
    base.expanded_towards(
        f64::from(sx) * max * scale,
        f64::from(sy) * max * scale,
        f64::from(sz) * max * scale,
    )
    .contracted(
        f64::from(-sx) * (1.0 + min) * scale,
        f64::from(-sy) * (1.0 + min) * scale,
        f64::from(-sz) * (1.0 + min) * scale,
    )
    .moved(position.x, position.y, position.z)
}

/// `Shulker.getProgressAabb`：`getProgressDeltaAabb(scale, direction, -1, peek, position)`。
pub fn progress_aabb(scale: f32, direction: Direction, peek: f32, position: Vec3) -> Aabb {
    progress_delta_aabb(scale, direction, -1.0, peek, position)
}

/// `Shulker.getDefaultDimensions`：贴在下面且张开时高度（和眼高）乘 `1 + currentPeek`。
/// 返回（宽，高，眼高）。
///
/// `Shulker.getDefaultDimensions`: attached down and open, the height (and eye
/// height) scale by `1 + currentPeek`. Returns (width, height, eye height).
pub fn dimensions(height_scale: f32) -> (f32, f32, f32) {
    (1.0, height_scale, 0.5 * height_scale)
}

/// `Shulker.setPos`：不是乘客时钉到方块中心 `(floor(x)+.5, floor(y+.5), floor(z)+.5)`。
///
/// `Shulker.setPos`: unless a passenger, pin to the block centre
/// `(floor(x)+.5, floor(y+.5), floor(z)+.5)`.
pub fn snap(position: Vec3) -> Vec3 {
    Vec3::new(
        f64::from(mth::floor(position.x)) + 0.5,
        f64::from(mth::floor(position.y + 0.5)),
        f64::from(mth::floor(position.z)) + 0.5,
    )
}

/// 把潜影贝的开合状态写回实体上的碰撞箱覆盖。
///
/// Copy the shulker's lid state into the entity's bounding-box override.
pub(crate) fn sync_box(me: &mut Entity, mob: &Mob) {
    let (direction, peek) = mob.shulker.box_override();
    me.box_override = Some(crate::entity::BoxOverride::Shulker(direction, peek));
}

// ---- 一刻 ----

/// `Shulker.tick` 在 `super.tick()` 之后的部分：贴不住就换面或瞬移，再推进开合。
///
/// The part of `Shulker.tick` after `super.tick()`: find a new face or teleport
/// when the current one no longer holds, then advance the lid.
pub(super) fn tick_after(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if me.vehicle.is_none()
        && !can_stay_at(me, mob, ctx, me.block_position(), mob.shulker.attach_face)
    {
        find_new_attachment(me, mob, ctx);
    }
    if update_peek_amount(&mut mob.shulker) {
        on_peek_amount_change(me, mob, ctx);
    }
}

/// `Shulker.findNewAttachment`。
fn find_new_attachment(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    match find_attachable_surface(me, mob, ctx, me.block_position()) {
        Some(face) => set_attach_face(me, mob, face),
        None => {
            teleport_somewhere(me, mob, ctx);
        }
    }
}

fn set_attach_face(me: &mut Entity, mob: &mut Mob, face: Direction) {
    mob.shulker.attach_face = face;
    sync_box(me, mob);
}

/// `Shulker.startRiding`：上船 / 矿车前先 `setAttachFace(DOWN)`，船上的潜影贝贴着下面。
/// 别的实体什么都不做。
///
/// `Shulker.startRiding`: `setAttachFace(DOWN)` before boarding, so a shulker in a boat or
/// minecart sits on its bottom face. Other entities are left alone.
pub fn on_start_riding(entity: &mut Entity) {
    entity.with_mob(|me, mob| {
        if mob.mob_type == MobType::Shulker {
            set_attach_face(me, mob, Direction::Down);
        }
    });
}

/// `Shulker.updatePeekAmount`：朝原始值的 1% 每刻走 0.05，变了返回真。
///
/// `Shulker.updatePeekAmount`: step 0.05 per tick towards 1% of the raw value;
/// true when it moved.
pub fn update_peek_amount(shulker: &mut Shulker) -> bool {
    shulker.current_peek_o = shulker.current_peek;
    let target = f32::from(shulker.peek) * 0.01;
    if shulker.current_peek == target {
        return false;
    }
    shulker.current_peek = if shulker.current_peek > target {
        mth::clamp_f32(shulker.current_peek - PEEK_PER_TICK, target, 1.0)
    } else {
        mth::clamp_f32(shulker.current_peek + PEEK_PER_TICK, 0.0, target)
    };
    true
}

/// `Shulker.onPeekAmountChange`：刷新尺寸，壳往外伸时把那一段里的实体推开。
///
/// `Shulker.onPeekAmountChange`: refresh the dimensions and, as the lid opens
/// outwards, push the entities in the swept slab.
fn on_peek_amount_change(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    sync_box(me, mob);
    refresh_dimensions(me, mob);
    let peek = physical_peek(mob.shulker.current_peek);
    let peek_o = physical_peek(mob.shulker.current_peek_o);
    let direction = mob.shulker.attach_face.opposite();
    let distance = peek - peek_o;
    if distance <= 0.0 {
        return;
    }
    let area = progress_delta_aabb(1.0, direction, peek_o, peek, me.position);
    let (sx, sy, sz) = direction.normal();
    let movement = Vec3::new(
        f64::from(distance * sx as f32),
        f64::from(distance * sy as f32),
        f64::from(distance * sz as f32),
    );
    ctx.emit(Command::ShulkerPush { area, movement }, me);
}

/// 开壳要推的候选：官方推所有不是潜影贝、没开 `noPhysics` 的实体（投射物、依附实体、末影水晶
/// 都算）。这里先去掉潜影贝和恒开 `noPhysics` 的种类（潜影弹、药水云、不祥之物生成器、展示类
/// 实体）；会变的 `noPhysics` 在 [`push`] 挪之前再看。
///
/// Lid push candidates: vanilla moves every entity that is not a shulker and has no
/// `noPhysics` (projectiles, block-attached entities and end crystals included). Shulkers and the
/// kinds that always have `noPhysics` (shulker bullets, area effect clouds, ominous item
/// spawners, decor) are dropped here; a changing `noPhysics` is checked in [`push`] right before
/// the move.
fn pushed_by_lid(other: &crate::entity::EntityPublic) -> bool {
    match &other.kind {
        KindPublic::Mob(mob) => mob.mob_type != MobType::Shulker,
        KindPublic::ShulkerBullet(_)
        | KindPublic::AreaEffectCloud(_)
        | KindPublic::OminousItemSpawner(_)
        | KindPublic::Decor(_) => false,
        _ => true,
    }
}

/// `Entity.refreshDimensions`：按开合量换尺寸和眼高。官方变大时还会
/// `fudgePositionAfterSizeChange`，但随后的 `setPos` 又把位置钉回方块中心，
/// 这里省掉。
///
/// `Entity.refreshDimensions`: swap size and eye height for the lid. Vanilla also
/// runs `fudgePositionAfterSizeChange` when growing, but the following `setPos`
/// pins the position back to the block centre, so it is skipped.
fn refresh_dimensions(me: &mut Entity, mob: &mut Mob) {
    let scale = if mob.shulker.attach_face == Direction::Down && mob.shulker.current_peek > 0.0 {
        1.0 + mob.shulker.current_peek
    } else {
        1.0
    };
    mob.shulker.height_scale = scale;
    let (width, height, eye) = dimensions(scale);
    me.dimensions = (width, height);
    mob.eye_height = eye;
}

// ---- 贴面 ----

/// `Shulker.findAttachableSurface`：按 `Direction.values()` 的顺序第一个贴得住的面。
///
/// `Shulker.findAttachableSurface`: the first face, in `Direction.values()` order,
/// it can stay on.
fn find_attachable_surface(
    me: &Entity,
    mob: &Mob,
    ctx: &dyn EntityCtx,
    pos: BlockPos,
) -> Option<Direction> {
    Direction::ALL
        .into_iter()
        .find(|&face| can_stay_at(me, mob, ctx, pos, face))
}

/// `Shulker.canStayAt`：这一格没被占、贴着的那块方块这一面是整面、整格张开的形状
/// 和别的东西不撞。
///
/// `Shulker.canStayAt`: the cell is free, the supporting block's face is full and
/// the fully open shape collides with nothing.
fn can_stay_at(
    me: &Entity,
    mob: &Mob,
    ctx: &dyn EntityCtx,
    pos: BlockPos,
    face: Direction,
) -> bool {
    let view = ctx.blocks();
    if is_position_blocked(me, view, pos) {
        return false;
    }
    let opposite = face.opposite();
    if !entity_can_stand_on_face(
        view,
        me.mob_collision_context(mob),
        pos.relative(face),
        opposite,
    ) {
        return false;
    }
    let centre = Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y),
        f64::from(pos.z) + 0.5,
    );
    let shape = progress_aabb(1.0, opposite, 1.0, centre).deflated(1.0e-6);
    no_collision(me, mob, ctx, shape)
}

/// `Shulker.isPositionBlocked`：不是空气，并且不是自己脚下那格的 `moving_piston`。
///
/// `Shulker.isPositionBlocked`: not air, and not the `moving_piston` in its own cell.
fn is_position_blocked(me: &Entity, view: &dyn BlockView, pos: BlockPos) -> bool {
    let state = view.block_state(pos);
    if state.is_air() {
        return false;
    }
    !(state.is(mc_bamboo_data::blocks::MOVING_PISTON) && pos == me.block_position())
}

/// `Level.loadedAndEntityCanStandOnFace`：在建筑高度内、区块已加载，碰撞形状（按这个
/// 实体的碰撞上下文）在 `face` 上是整面。
///
/// `Level.loadedAndEntityCanStandOnFace`: within build height, loaded, and the
/// collision shape (in this entity's context) is full on `face`.
pub(crate) fn entity_can_stand_on_face(
    view: &dyn BlockView,
    context: shape::CollisionContext,
    pos: BlockPos,
    face: Direction,
) -> bool {
    if pos.y < view.min_y() || pos.y > view.max_y() || !view.is_loaded(pos) {
        return false;
    }
    let state = view.block_state(pos);
    let piston = state
        .is(mc_bamboo_data::blocks::MOVING_PISTON)
        .then(|| view.moving_piston_shape(pos))
        .flatten();
    let boxes = shape::block_collision_boxes(
        state,
        pos,
        context,
        piston.as_deref(),
        view.shulker_box_shape(pos),
    );
    shape::is_face_full(&boxes, face)
}

/// `CollisionGetter.noCollision(this, box)`：没有方块碰撞、没有别的硬碰撞实体（潜影贝、船），
/// 也不碰世界边界（`noBorderCollision`：潜影贝自己离边界够近时，边界形状不能和盒子重叠）。
///
/// `CollisionGetter.noCollision(this, box)`: no block collision, no other hard collider
/// (shulkers, boats) and no world-border collision (`noBorderCollision`: when the shulker
/// itself is close to the border, the border shape must not overlap the box).
fn no_collision(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx, shape: Aabb) -> bool {
    if !ctx
        .blocks()
        .block_collisions(shape, me.mob_collision_context(mob))
        .is_empty()
    {
        return false;
    }
    let mut blocked = false;
    let area = shape.inflated(1.0e-7);
    hard_colliders_in(ctx, Some(me), area, &mut |bounds| {
        blocked |= bounds.intersects(area);
    });
    !blocked
        && ctx
            .blocks()
            .world_border()
            .no_border_collision(me.position.x, me.position.z, shape)
}

/// `CollisionGetter.noCollision(source, box)` 的实体部分：范围里别的硬碰撞实体
/// （`canBeCollidedWith`：船、活着的潜影贝、静止计时里的快乐恶魂等）的碰撞箱。
/// 有来源时谓词是来源默认的 `canCollideWith`，除了 `canBeCollidedWith(source)` 还要求对方不在
/// 来源这棵骑乘树上（`isPassengerOfSameVehicle` 比 `getRootVehicle()`），所以坐着的船不挡
/// 自己；来源为空（`Level.noCollision(AABB)`）时是 `canBeCollidedWith(null)`，谁都不排除。
/// 世界里没有硬碰撞体时直接返回，不做范围查询；来源的根载具只在真碰到候选时才走一遍。
///
/// The entity part of `CollisionGetter.noCollision(source, box)`: the boxes of other hard
/// colliders in the area (`canBeCollidedWith`: boats, living shulkers, happy ghasts on their
/// still timeout and so on). With a source the predicate is its default `canCollideWith`, which
/// on top of `canBeCollidedWith(source)` requires the other side to be outside the source's
/// riding tree (`isPassengerOfSameVehicle` compares `getRootVehicle()`), so the boat a mob sits
/// in never blocks it; with a null source (`Level.noCollision(AABB)`) it is
/// `canBeCollidedWith(null)` and nothing is excluded. Returns at once without a range query when
/// the world has no hard collider; the source's root vehicle is only walked once a candidate
/// turns up.
pub(crate) fn hard_colliders_in(
    ctx: &dyn EntityCtx,
    source: Option<&Entity>,
    area: Aabb,
    visit: &mut dyn FnMut(Aabb),
) {
    if !ctx.any_hard_colliders() {
        return;
    }
    let happy_ghast = source.is_some_and(is_happy_ghast);
    let mut root = None;
    ctx.for_each_other_of_types_in(area, &HARD_COLLIDER_TYPES, &mut |other| {
        if !crate::entity::store::can_be_collided_with(other, happy_ghast) {
            return;
        }
        if let Some(me) = source {
            let mine = *root.get_or_insert_with(|| living::root_vehicle(me.id, me.vehicle, ctx));
            if other.uid == me.id || living::root_vehicle(other.uid, other.vehicle, ctx) == mine {
                return;
            }
        }
        visit(other.bounding_box());
    });
}

/// 移动的一方是不是快乐恶魂：别的快乐恶魂背着东西时只挡它。
///
/// Whether the mover is a happy ghast: another happy ghast carrying something blocks only those.
fn is_happy_ghast(me: &Entity) -> bool {
    me.kind
        .mob()
        .is_some_and(|mob| mob.mob_type == MobType::HappyGhast)
}

/// 实体表里 `canBeCollidedWith` 可能为真的硬碰撞体类型：潜影贝、快乐恶魂和全部船
/// （含运输船、竹筏）。范围查询先按类型筛，再用 [`can_be_collided_with`] 看这一刻挡不挡。
/// 矿车的 `canBeCollidedWith` 是默认的 false，不在这里。
///
/// The hard-collider entity types (`canBeCollidedWith` may be true): shulkers, happy ghasts and
/// every boat (chest boats and rafts included). Range queries filter on these types first, then
/// [`can_be_collided_with`] decides whether the entity blocks right now. Minecarts keep the
/// default `canBeCollidedWith` of false and are not listed.
///
/// [`can_be_collided_with`]: crate::entity::store::can_be_collided_with
const HARD_COLLIDER_TYPES: [i32; 24] = [
    types::SHULKER,
    types::HAPPY_GHAST,
    types::ACACIA_BOAT,
    types::ACACIA_CHEST_BOAT,
    types::BAMBOO_RAFT,
    types::BAMBOO_CHEST_RAFT,
    types::BIRCH_BOAT,
    types::BIRCH_CHEST_BOAT,
    types::CHERRY_BOAT,
    types::CHERRY_CHEST_BOAT,
    types::DARK_OAK_BOAT,
    types::DARK_OAK_CHEST_BOAT,
    types::JUNGLE_BOAT,
    types::JUNGLE_CHEST_BOAT,
    types::MANGROVE_BOAT,
    types::MANGROVE_CHEST_BOAT,
    types::OAK_BOAT,
    types::OAK_CHEST_BOAT,
    types::PALE_OAK_BOAT,
    types::PALE_OAK_CHEST_BOAT,
    types::POPLAR_BOAT,
    types::POPLAR_CHEST_BOAT,
    types::SPRUCE_BOAT,
    types::SPRUCE_CHEST_BOAT,
];

/// `Entity.collide` 里 `getEntityCollisions(this, box.expandTowards(movement))` 的硬碰撞体
/// 部分：这次位移扫过的范围里船、活着的潜影贝和挡人的快乐恶魂的碰撞箱。谓词是默认的
/// `Entity.canCollideWith`：对方 `canBeCollidedWith(this)` 且不和自己在同一棵骑乘树上
/// （`isPassengerOfSameVehicle` 比 `getRootVehicle()`），所以坐在船里的生物、船上的潜影贝
/// 都不挡自己的船。只在表里有硬碰撞体时才查，查的时候按类型筛，不多扫一遍实体表。
/// 船自己的 `canCollideWith`（`canVehicleCollide` 还算可推动的实体）见
/// [`boat_movement_colliders`]，矿车另有收集。`happy_ghast` 是移动的一方是不是快乐恶魂。
///
/// The hard-collider part of `getEntityCollisions(this, box.expandTowards(movement))` in
/// `Entity.collide`: the boxes of boats, living shulkers and blocking happy ghasts in the swept
/// area. The predicate is the default `Entity.canCollideWith`: the other side
/// `canBeCollidedWith(this)` and is not in the mover's riding tree (`isPassengerOfSameVehicle`
/// compares `getRootVehicle()`), so a mob sitting in a boat or a shulker riding one never blocks
/// its own boat. The query only runs while the table holds a hard collider and filters by type,
/// adding no extra table scan. A boat's own `canCollideWith` (`canVehicleCollide`, which also
/// counts pushable entities) is [`boat_movement_colliders`]; minecarts gather their colliders
/// elsewhere. `happy_ghast` tells whether the mover is a happy ghast.
pub(crate) fn movement_colliders(
    ctx: &dyn EntityCtx,
    me: EntityUid,
    vehicle: Option<EntityUid>,
    happy_ghast: bool,
    bounds: Aabb,
    movement: Vec3,
) -> Vec<Aabb> {
    let mut colliders = Vec::new();
    if !ctx.any_hard_colliders() {
        return colliders;
    }
    let area = bounds.expanded_towards(movement.x, movement.y, movement.z);
    if (area.max_x - area.min_x + area.max_y - area.min_y + area.max_z - area.min_z) / 3.0 < 1.0e-7
    {
        return colliders;
    }
    let area = area.inflated(1.0e-7);
    let mut root = None;
    ctx.for_each_other_of_types_in(area, &HARD_COLLIDER_TYPES, &mut |other| {
        if other.uid == me || !crate::entity::store::can_be_collided_with(other, happy_ghast) {
            return;
        }
        // 自己的根载具只在真碰到候选时才走一遍。
        // Our own root vehicle is only walked once a candidate turns up.
        let mine = *root.get_or_insert_with(|| living::root_vehicle(me, vehicle, ctx));
        if living::root_vehicle(other.uid, other.vehicle, ctx) != mine {
            colliders.push(other.bounding_box());
        }
    });
    colliders
}

/// 服务端自己移动的船（没有玩家控制）的 `Entity.collide` 实体部分：`AbstractBoat.canCollideWith`
/// 是 `canVehicleCollide(this, other)`，对方 `canBeCollidedWith(this)` 或 `isPushable()`，
/// 而且不在船这棵骑乘树上。船本身就是硬碰撞体，所以这里本来就要做一次范围查询；不按类型筛，
/// 一次查询里把可推动的生物、船、矿车和硬碰撞体一起收了，不多扫实体表。玩家另走一遍玩家名单
/// （`LivingEntity.isPushable`：活着、不是旁观者）。`movement` 是乘过 `stuckSpeedMultiplier`
/// 之前的位移，和 `Entity.move` 一样在这里先乘。
///
/// The entity part of `Entity.collide` for a boat the server moves itself (no player in
/// control): `AbstractBoat.canCollideWith` is `canVehicleCollide(this, other)`, the other side
/// `canBeCollidedWith(this)` or `isPushable()`, and outside the boat's riding tree. A boat is a
/// hard collider itself, so this range query runs anyway; it skips the type filter and gathers
/// pushable mobs, boats, minecarts and hard colliders in that one query, adding no extra table
/// scan. Players come from the player list (`LivingEntity.isPushable`: alive, not a spectator).
/// `movement` is taken before `stuckSpeedMultiplier`, which is applied here as `Entity.move`
/// does.
pub(crate) fn boat_movement_colliders(
    me: &Entity,
    ctx: &dyn EntityCtx,
    movement: Vec3,
) -> Vec<Aabb> {
    let mut colliders = Vec::new();
    let multiplier = me.stuck_speed_multiplier;
    let swept = if multiplier.length_sqr() > 1.0e-7 {
        movement.multiply(multiplier.x, multiplier.y, multiplier.z)
    } else {
        movement
    };
    let area = me
        .bounding_box()
        .expanded_towards(swept.x, swept.y, swept.z);
    if (area.max_x - area.min_x + area.max_y - area.min_y + area.max_z - area.min_z) / 3.0 < 1.0e-7
    {
        return colliders;
    }
    let area = area.inflated(1.0e-7);
    let view = ctx.blocks();
    let mut root = None;
    ctx.for_each_other_in(area, &mut |other| {
        if other.uid == me.id
            || other.removed
            || !(crate::entity::minecart::is_pushable(other, view)
                || crate::entity::store::can_be_collided_with(other, false))
        {
            return;
        }
        let mine = *root.get_or_insert_with(|| living::root_vehicle(me.id, me.vehicle, ctx));
        if living::root_vehicle(other.uid, other.vehicle, ctx) != mine {
            colliders.push(other.bounding_box());
        }
    });
    view.for_each_player(&mut |player| {
        if !player.alive || player.spectator {
            return;
        }
        let bounds = crate::entity::minecart::player_bounds(player);
        if !bounds.intersects(area) || view.player_on_climbable(player) {
            return;
        }
        let mine = *root.get_or_insert_with(|| living::root_vehicle(me.id, me.vehicle, ctx));
        if living::root_vehicle(player.uid, player.combat.vehicle, ctx) != mine {
            colliders.push(bounds);
        }
    });
    colliders
}

// ---- 瞬移 ----

/// `Shulker.teleportSomewhere`：在 ±8 格里随机试 5 个点。
///
/// `Shulker.teleportSomewhere`: try 5 random spots within ±8 blocks.
pub(crate) fn teleport_somewhere(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) -> bool {
    if mob.no_ai || !living::is_alive(me, mob) {
        return false;
    }
    let old = me.block_position();
    for _ in 0..TELEPORT_STEPS {
        let range = MAX_TELEPORT_DISTANCE * 2 + 1;
        let dx = me.random.next_int_bounded(range) - MAX_TELEPORT_DISTANCE;
        let dy = me.random.next_int_bounded(range) - MAX_TELEPORT_DISTANCE;
        let dz = me.random.next_int_bounded(range) - MAX_TELEPORT_DISTANCE;
        let pos = BlockPos::new(old.x + dx, old.y + dy, old.z + dz);
        let face = {
            let view = ctx.blocks();
            if pos.y <= view.min_y()
                || !view.block_state(pos).is_air()
                || !view.world_border().is_within_bounds_pos(pos)
            {
                continue;
            }
            let cell = Aabb::new(
                f64::from(pos.x),
                f64::from(pos.y),
                f64::from(pos.z),
                f64::from(pos.x) + 1.0,
                f64::from(pos.y) + 1.0,
                f64::from(pos.z) + 1.0,
            )
            .deflated(1.0e-6);
            if !no_collision(me, mob, ctx, cell) {
                continue;
            }
            let Some(face) = find_attachable_surface(me, mob, ctx, pos) else {
                continue;
            };
            if view
                .block_state(pos.relative(face))
                .is_tagged(block_tags::SHULKER_DOES_NOT_TELEPORT_TO)
            {
                continue;
            }
            face
        };
        // 插件事件（Paper 的 `EntityTeleportEvent`）：拒绝时这次传送失败。
        // The plugin event: a refusal fails this teleport.
        if crate::entity::hooks::rejects_teleport(
            me,
            mob.mob_type.entity_type(),
            Vec3::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y),
                f64::from(pos.z) + 0.5,
            ),
        ) {
            return false;
        }
        // `unRide()` → `stopRiding()`：自己这一侧当场断开（之后的 `setPos` 照不骑时钉回
        // 方块中心），载具那一侧的名单和 `ENTITY_DISMOUNT` 交给 [`Command::LeaveVehicle`]。
        // `unRide()` → `stopRiding()`: this side lets go at once (the `setPos` below then snaps
        // to the block centre as for a non-rider); [`Command::LeaveVehicle`] drops it from the
        // vehicle's list and posts `ENTITY_DISMOUNT`.
        if let Some(v) = me.vehicle {
            if crate::entity::hooks::active(crate::entity::hooks::RIDE) {
                crate::entity::hooks::ride_detached(
                    me,
                    mob.mob_type.entity_type(),
                    me.id,
                    v,
                    false,
                    crate::entity::hooks::RideReason::Other,
                );
            }
            ctx.emit(Command::LeaveVehicle { vehicle: v }, me);
        }
        crate::entity::riding::dismount(me, None);
        set_attach_face(me, mob, face);
        living::play_sound(me, mob, "minecraft:entity.shulker.teleport", 1.0, 1.0);
        set_pos(
            me,
            mob,
            Vec3::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y),
                f64::from(pos.z) + 0.5,
            ),
        );
        ctx.emit(
            Command::GameEvent {
                event: GameEvent::Teleport,
                position: Vec3::new(
                    f64::from(old.x) + 0.5,
                    f64::from(old.y) + 0.5,
                    f64::from(old.z) + 0.5,
                ),
                context: EventContext {
                    source_entity: Some(me.id),
                    ..Default::default()
                },
            },
            me,
        );
        let now = me.block_position();
        ctx.emit(
            Command::MobLevelEvent {
                event: 2016,
                pos: old,
                data: pack_difference(old, now),
            },
            me,
        );
        mob.shulker.peek = 0;
        super::enderman::set_target(me, mob, None);
        return true;
    }
    false
}

/// `BlockUtil.packDifferenceInPosition(from, to, 8, 8, 8)`。
pub fn pack_difference(from: BlockPos, to: BlockPos) -> i32 {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let dz = to.z - from.z;
    (((dx + 8) & 255) << 16) | (((dy + 8) & 255) << 8) | ((dz + 8) & 255)
}

/// `Shulker.setPos` 用在瞬移上：钉到方块中心；`tickCount` 不是 0 且换了格时，
/// 开合清零并 `needsSync`。
///
/// `Shulker.setPos` as used by the teleport: pin to the block centre; with a
/// non-zero `tickCount` and a new cell, reset the lid and set `needsSync`.
pub(crate) fn set_pos(me: &mut Entity, mob: &mut Mob, position: Vec3) {
    let before = me.block_position();
    me.position = snap(position);
    if me.tick_count == 0 {
        return;
    }
    if me.block_position() != before {
        mob.shulker.peek = 0;
        mob.needs_sync = true;
    }
}

// ---- 开合 ----

/// `Shulker.setRawPeekAmount`：先摘掉「盖着」护甲修饰，关上时再加回去并放关壳声，
/// 打开时放开壳声；然后写原始值。
///
/// `Shulker.setRawPeekAmount`: drop the covered-armour modifier, put it back with
/// the close sound when shutting, or play the open sound; then store the raw value.
pub(super) fn set_raw_peek(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, peek: i32) {
    if let Some(armor) = mob.attributes.instance(attribute::ARMOR) {
        let removed = armor.remove_modifier(COVERED_ARMOR_MODIFIER);
        if peek == 0 {
            armor.modifiers.push(Modifier {
                id: COVERED_ARMOR_MODIFIER.to_owned(),
                amount: COVERED_ARMOR,
                operation: Operation::AddValue,
                permanent: true,
            });
            armor.touch_sync();
        } else if removed {
            armor.touch_sync();
        }
    }
    let (sound, event) = if peek == 0 {
        ("minecraft:entity.shulker.close", GameEvent::ContainerClose)
    } else {
        ("minecraft:entity.shulker.open", GameEvent::ContainerOpen)
    };
    living::play_sound(me, mob, sound, 1.0, 1.0);
    ctx.emit(
        Command::GameEvent {
            event,
            position: me.position,
            context: EventContext {
                source_entity: Some(me.id),
                ..Default::default()
            },
        },
        me,
    );
    mob.shulker.peek = peek as i8;
}

// ---- 受伤 ----

/// `Shulker.hurtServer`：关着时箭打不动；受伤后半血以下 1/4 概率瞬移，否则被潜影弹
/// 打中时走 `hitByShulkerBullet`。
///
/// `Shulker.hurtServer`: arrows bounce off while shut; after a hit, below half
/// health a 1-in-4 roll teleports, otherwise a bullet hit runs `hitByShulkerBullet`.
pub(super) fn hurt_server(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: DamageSource,
    amount: f32,
) -> bool {
    let direct = source.direct.is_some();
    if mob.shulker.is_closed()
        && direct
        && matches!(source.kind, DamageKind::Arrow | DamageKind::Trident)
    {
        return false;
    }
    let bullet = direct && source.kind == DamageKind::MobProjectile && source.kind.is_projectile();
    if !living::living_hurt_server(me, mob, ctx, source, amount) {
        return false;
    }
    let max_health = mob.attributes.value(attribute::MAX_HEALTH) as f32;
    if f64::from(mob.health) < f64::from(max_health) * 0.5 && me.random.next_int_bounded(4) == 0 {
        teleport_somewhere(me, mob, ctx);
    } else if bullet {
        hit_by_shulker_bullet(me, mob, ctx);
    }
    true
}

/// `Shulker.hitByShulkerBullet`：壳开着且瞬移成功时，按原位置 8 格内活着的潜影贝数
/// `n` 抽 `level.random.nextFloat() < (n - 1) / 5`，没中就在原位置复制一只同色的。
///
/// `Shulker.hitByShulkerBullet`: with the lid open and a successful teleport, count
/// the living shulkers `n` within 8 blocks of the old box and roll
/// `level.random.nextFloat() < (n - 1) / 5`; on a miss duplicate a same-coloured
/// shulker at the old position.
fn hit_by_shulker_bullet(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let position = me.position;
    let bounds = me.bounding_box();
    if mob.shulker.is_closed() || !teleport_somewhere(me, mob, ctx) {
        return;
    }
    let area = bounds.inflated(8.0);
    let mut count = 0;
    ctx.for_each_other_of_types_in(area, &[types::SHULKER], &mut |other| {
        if !other.removed && matches!(&other.kind, KindPublic::Mob(shulker) if shulker.is_alive()) {
            count += 1;
        }
    });
    // 自己正在受伤、不在实体表里，但官方的查询也会数到自己。
    // The shulker is detached while hurt, but the vanilla query counts itself too.
    if living::is_alive(me, mob) && me.bounding_box().intersects(area) {
        count += 1;
    }
    let chance = (count - 1) as f32 / 5.0;
    if ctx.blocks().level_random_float() < chance {
        return;
    }
    ctx.emit(
        Command::DuplicateShulker {
            position,
            color: mob.shulker.color,
        },
        me,
    );
}

/// [`Command::DuplicateShulker`] 的落地：`EntityTypes.SHULKER.create(BREEDING)`、
/// `setVariant`、`snapTo(旧位置)`、`addFreshEntity`。不跑 `finalizeSpawn`，朝向留着
/// 构造时抽的那个。
///
/// Landing of [`Command::DuplicateShulker`]: `EntityTypes.SHULKER.create(BREEDING)`,
/// `setVariant`, `snapTo(old position)`, `addFreshEntity`. No `finalizeSpawn`, so
/// the constructor's facing stays.
pub(crate) fn duplicate(world: &mut crate::World<'_>, position: Vec3, color: i8) -> EntityUid {
    let mut entity = world.prepare_entity(Entity::by_mob_type(MobType::Shulker, position));
    entity.position = snap(position);
    entity.old_position = entity.position;
    entity.with_mob(|me, mob| {
        mob.shulker.color = color;
        mob.y_rot_o = me.y_rot;
        mob.x_rot_o = mob.x_rot;
    });
    world.add_prepared_entity(entity)
}

/// [`Command::ShulkerPush`] 的落地：`entity.move(MoverType.SHULKER, movement)`，
/// 按目标顺序逐个挪，见 [`crate::World::move_by_shulker_lid`]。
///
/// Landing of [`Command::ShulkerPush`]: `entity.move(MoverType.SHULKER, movement)` for each
/// target in order; see [`crate::World::move_by_shulker_lid`].
pub(crate) fn push(me: &Entity, world: &mut crate::World<'_>, area: Aabb, movement: Vec3) {
    use crate::entity::ctx::PreciseCtx;

    // 同一次查询收齐玩家和实体，排除与潜影贝同乘的整棵树。
    // Query players and entities together and skip the shulker's entire riding tree.
    let targets = world.block_push_targets(area, false);
    if targets.len() == 0 {
        return;
    }
    let ctx = PreciseCtx::new(world, me.id);
    let root = living::root_vehicle(me.id, me.vehicle, &ctx);
    for (uid, player) in targets {
        let ctx = PreciseCtx::new(world, me.id);
        let vehicle = if player {
            ctx.player(uid).and_then(|p| p.combat.vehicle)
        } else {
            let Some(other) = ctx.other(uid) else {
                continue;
            };
            if !pushed_by_lid(&other) {
                continue;
            }
            other.vehicle
        };
        if living::root_vehicle(uid, vehicle, &ctx) != root {
            world.move_by_shulker_lid(uid, player, movement);
        }
    }
}

// ---- 视线 ----

/// `ShulkerLookControl` 用的两个向量：`attachFace.opposite().getRotation()` 作用在
/// `SOUTH` 单位向量上的「前」，和面法线叉乘它得到的「左」。按 JOML 1.10.9 在 26.3
/// 上实算的结果（含负零），下标是张开方向的 `Direction` 编号。
///
/// The two vectors `ShulkerLookControl` uses: "forward", the `SOUTH` unit vector
/// rotated by `attachFace.opposite().getRotation()`, and "left", the face normal
/// crossed with it. Computed with JOML 1.10.9 on 26.3 (negative zeros included),
/// indexed by the opening direction's `Direction` id.
const LOOK_AXES: [([f32; 3], [f32; 3]); 6] = [
    ([0.0, 0.0, -1.0], [1.0, 0.0, 0.0]),
    ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
    ([0.0, -1.0, 0.0], [-1.0, -0.0, -0.0]),
    ([0.0, -1.0, 0.0], [1.0, 0.0, -0.0]),
    ([0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
    ([0.0, -1.0, 0.0], [0.0, 0.0, -1.0]),
];

/// JOML `Vector3f.dot`：`fma(x, vx, fma(y, vy, z * vz))`，没开 `useMathFma` 时是
/// 逐步舍入的 `a * b + c`。
///
/// JOML `Vector3f.dot`: `fma(x, vx, fma(y, vy, z * vz))`, which is the rounded
/// `a * b + c` without `useMathFma`.
fn joml_dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + (a[1] * b[1] + a[2] * b[2])
}

/// `ShulkerLookControl.getYRotD`：在贴面的平面里求朝向目标的偏航角。
///
/// `ShulkerLookControl.getYRotD`: the yaw towards the wanted point within the
/// attached face's plane.
pub(crate) fn look_y_rot(
    attach_face: Direction,
    wanted: Vec3,
    me: Vec3,
    eye_y: f64,
) -> Option<f32> {
    let (forward, left) = LOOK_AXES[attach_face.opposite().id() as usize];
    let delta = [
        (wanted.x - me.x) as f32,
        (wanted.y - eye_y) as f32,
        (wanted.z - me.z) as f32,
    ];
    let side = joml_dot(left, delta);
    let ahead = joml_dot(forward, delta);
    if side.abs() > 1.0e-5 || ahead.abs() > 1.0e-5 {
        Some((mth::atan2(f64::from(-side), f64::from(ahead)) * 57.295_776_367_187_5) as f32)
    } else {
        None
    }
}

/// `LookControl.tick` 换成 `ShulkerLookControl`：俯仰角恒为 0，不往身体朝向夹头。
///
/// `LookControl.tick` with `ShulkerLookControl`: the pitch target is always 0 and
/// the head is never clamped to the body.
pub(super) fn look_control_tick(me: &mut Entity, mob: &mut Mob) {
    mob.x_rot = super::control::clamp_x_rot(0.0, mob.x_rot);
    if mob.look.look_at_cooldown > 0 {
        mob.look.look_at_cooldown -= 1;
        let wanted = Vec3::new(mob.look.wanted_x, mob.look.wanted_y, mob.look.wanted_z);
        let eye = living::eye_y(me, mob);
        if let Some(target) = look_y_rot(mob.shulker.attach_face, wanted, me.position, eye) {
            mob.y_head_rot =
                super::control::rotate_towards(mob.y_head_rot, target, mob.look.y_max_rot_speed);
        }
        let rotated = super::control::rotate_towards(mob.x_rot, 0.0, mob.look.x_max_rot_angle);
        mob.x_rot = super::control::clamp_x_rot(rotated, mob.x_rot);
    } else {
        mob.y_head_rot = super::control::rotate_towards(mob.y_head_rot, mob.y_body_rot, 10.0);
    }
}

// ---- 生成 ----

/// `Shulker.finalizeSpawn`：朝向清零、头跟着、记下旧位置和朝向，再走 `Mob.finalizeSpawn`。
///
/// `Shulker.finalizeSpawn`: zero the facing, align the head, record the old
/// position and rotation, then `Mob.finalizeSpawn`.
pub(super) fn finalize_spawn(entity: &mut Entity) {
    entity.y_rot = 0.0;
    entity.old_position = entity.position;
    entity.with_mob(|me, mob| {
        mob.y_head_rot = me.y_rot;
        mob.y_rot_o = me.y_rot;
        mob.x_rot_o = mob.x_rot;
    });
}

// ---- 存档 ----

/// `Shulker.addAdditionalSaveData`：`AttachFace`（`Direction.LEGACY_ID_CODEC`，字节）、
/// `Peek`、`Color`。
///
/// `Shulker.addAdditionalSaveData`: `AttachFace` (`Direction.LEGACY_ID_CODEC`, a
/// byte), `Peek` and `Color`.
pub(super) fn write_nbt(mob: &Mob, out: &mut Vec<(String, Tag)>) {
    out.push((
        "AttachFace".to_owned(),
        Tag::Byte(mob.shulker.attach_face.id() as i8),
    ));
    out.push(("Peek".to_owned(), Tag::Byte(mob.shulker.peek)));
    out.push(("Color".to_owned(), Tag::Byte(mob.shulker.color)));
}

/// `Shulker.readAdditionalSaveData`：缺省 `DOWN`、0、16。`Peek` 直接写同步值，不走
/// `setRawPeekAmount`（护甲修饰只看存档里的属性）。
///
/// `Shulker.readAdditionalSaveData`: defaults `DOWN`, 0 and 16. `Peek` goes straight
/// into the synced value, not through `setRawPeekAmount` (the armour modifier comes
/// from the saved attributes alone).
pub(super) fn read_nbt(mob: &mut Mob, input: &Tag) {
    mob.shulker.attach_face = legacy_direction(input, "AttachFace").unwrap_or(Direction::Down);
    mob.shulker.peek = tag::byte_or(input, "Peek", 0);
    mob.shulker.color = tag::byte_or(input, "Color", NO_COLOR);
}

/// `Direction.LEGACY_ID_CODEC`：一个字节，按 `from3DDataValue`（`abs(id % 6)`）解码；
/// 不是数字时读不出。
///
/// `Direction.LEGACY_ID_CODEC`: a byte decoded with `from3DDataValue` (`abs(id % 6)`);
/// absent when the value is not numeric.
pub(crate) fn legacy_direction(input: &Tag, key: &str) -> Option<Direction> {
    let value = tag::field(input, key)?;
    let id = i32::from(tag::java_i32(value).ok()? as i8);
    Some(Direction::from_id((id % 6).abs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 关着、张开一半、全开时的物理开合量和官方公式一致。
    ///
    /// The physical peek matches the vanilla formula shut, half open and open.
    #[test]
    fn physical_peek_follows_the_sine_curve() {
        assert_eq!(physical_peek(0.0), 0.0);
        assert!((physical_peek(1.0) - 1.0).abs() < 1.0e-6);
        assert!((physical_peek(0.5) - 0.5).abs() < 1.0e-6);
    }

    /// 贴在下面时盒子向上长出物理开合量；贴在东面时向西长出。
    ///
    /// Attached down the box grows upwards by the physical peek; attached east it
    /// grows westwards.
    #[test]
    fn progress_box_grows_away_from_the_face() {
        let centre = Vec3::new(0.5, 64.0, 0.5);
        let up = progress_aabb(1.0, Direction::Up, 0.25, centre);
        assert_eq!(up, Aabb::new(0.0, 64.0, 0.0, 1.0, 65.25, 1.0));
        let west = progress_aabb(1.0, Direction::West, 0.25, centre);
        assert_eq!(west, Aabb::new(-0.25, 64.0, 0.0, 1.0, 65.0, 1.0));
        // 推人的那一段只有这一刻多伸出来的部分。
        // The push slab is only what grew this tick.
        let slab = progress_delta_aabb(1.0, Direction::Up, 0.25, 0.5, centre);
        assert_eq!(slab, Aabb::new(0.0, 65.25, 0.0, 1.0, 65.5, 1.0));
    }

    /// 开合每刻走 0.05，到目标值停下。
    ///
    /// The lid moves 0.05 a tick and stops at the target.
    #[test]
    fn peek_amount_steps_towards_the_raw_value() {
        let mut shulker = Shulker {
            peek: 30,
            ..Shulker::default()
        };
        let mut steps = 0;
        while update_peek_amount(&mut shulker) {
            steps += 1;
        }
        assert_eq!(steps, 6);
        assert!((shulker.current_peek - 0.3).abs() < 1.0e-6);
        shulker.peek = 0;
        assert!(update_peek_amount(&mut shulker));
        assert!(shulker.current_peek < 0.3);
    }

    /// `Shulker.onPeekAmountChange` 对不是潜影贝、没开 `noPhysics` 的实体都 `move(SHULKER, ...)`：
    /// 船和矿车也被开壳推开，载具的移动事件跟着 `Entity.move` 走。改坏确认：去掉船和矿车时两个
    /// 断言都失败。
    ///
    /// `Shulker.onPeekAmountChange` calls `move(SHULKER, ...)` on every entity that is not a
    /// shulker and has no `noPhysics`: boats and minecarts get pushed too, their movement events
    /// following `Entity.move`.
    #[test]
    fn the_lid_pushes_boats_and_minecarts() {
        use crate::{
            BlockTicks, World,
            entity::{EntityKind, minecart::MinecartKind},
            testing::TestLevel,
        };

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let (boat, cart) = {
            let mut world = World::new(&mut level, &mut ticks);
            let boat = world.spawn_entity(Entity::boat(
                mc_bamboo_data::registries::entity_type::OAK_BOAT,
                Vec3::new(0.5, 65.0, 0.5),
            ));
            let cart = world.spawn_entity(Entity::minecart(
                MinecartKind::Rideable,
                Vec3::new(4.5, 65.0, 0.5),
            ));
            (boat, cart)
        };
        for id in [boat, cart] {
            let public = crate::level::EntityTables::entities_table(&level).public_at(id);
            assert!(public.is_some_and(pushed_by_lid));
        }
        let mut world = World::new(&mut level, &mut ticks);
        push(
            &Entity::by_mob_type(MobType::Shulker, Vec3::new(0.5, 64.0, 0.5)),
            &mut world,
            Aabb::new(0.0, 65.0, 0.0, 7.0, 65.25, 1.0),
            Vec3::new(0.0, 0.25, 0.0),
        );
        for id in [boat, cart] {
            let moved = world.entity(id).expect("vehicle stays");
            assert!(matches!(
                moved.kind,
                EntityKind::Boat(_) | EntityKind::Minecart(_)
            ));
            assert_eq!(moved.position.y, 65.25);
        }
    }

    /// 开壳也推投射物：箭和烟花被挪开，`noPhysics` 的箭和潜影弹不动（后者根本不进候选）。
    /// 改坏确认：候选还是只收生物、掉落物和载具时这条失败。
    ///
    /// The lid pushes projectiles too: an arrow and a firework move, while a `noPhysics` arrow
    /// stays and a shulker bullet is never a candidate.
    #[test]
    fn the_lid_pushes_projectiles_unless_they_have_no_physics() {
        use crate::{
            BlockTicks, World,
            entity::{EntityKind, firework_rocket::FireworkShot},
            testing::TestLevel,
        };
        use mc_bamboo_protocol::item::ItemStack;

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let (arrow, firework, ghost, bullet) = {
            let mut world = World::new(&mut level, &mut ticks);
            let arrow = world.spawn_entity(Entity::arrow(Vec3::new(0.5, 65.0, 0.5)));
            let firework = world.spawn_entity(Entity::firework_rocket(&FireworkShot {
                position: Vec3::new(2.5, 65.0, 0.5),
                owner: None,
                owner_uuid: None,
                item: ItemStack::new(mc_bamboo_data::items::FIREWORK_ROCKET, 1),
                shot_at_angle: true,
                attached_to_target: None,
                shoot: None,
            }));
            let mut no_physics = Entity::arrow(Vec3::new(4.5, 65.0, 0.5));
            if let EntityKind::Arrow(data) = &mut no_physics.kind {
                data.no_physics = true;
            }
            let ghost = world.spawn_entity(no_physics);
            let bullet = world.spawn_entity(Entity::new(
                EntityKind::ShulkerBullet(Box::default()),
                Vec3::new(6.5, 65.0, 0.5),
            ));
            (arrow, firework, ghost, bullet)
        };
        let table = crate::level::EntityTables::entities_table(&level);
        for (id, candidate) in [
            (arrow, true),
            (firework, true),
            (ghost, true),
            (bullet, false),
        ] {
            assert_eq!(table.public_at(id).is_some_and(pushed_by_lid), candidate);
        }
        let mut world = World::new(&mut level, &mut ticks);
        push(
            &Entity::by_mob_type(MobType::Shulker, Vec3::new(0.5, 64.0, 0.5)),
            &mut world,
            Aabb::new(0.0, 65.0, 0.0, 7.0, 65.25, 1.0),
            Vec3::new(0.0, 0.25, 0.0),
        );
        for (id, y) in [
            (arrow, 65.25),
            (firework, 65.25),
            (ghost, 65.0),
            (bullet, 65.0),
        ] {
            assert_eq!(world.entity(id).expect("still there").position.y, y);
        }
    }

    /// 移动碰撞体收船和活潜影贝，但跳过和自己同一棵骑乘树上的：船上的潜影贝不挡这条船，
    /// 船也不挡坐在里面的潜影贝；旁边掉下来的东西两个都碰。
    ///
    /// Movement colliders take boats and living shulkers but skip the mover's riding tree: a
    /// shulker in a boat never blocks that boat or the other way round, while something falling
    /// beside them meets both.
    #[test]
    fn movement_colliders_skip_the_riding_tree() {
        use crate::{BlockTicks, World, entity::ctx::PreciseCtx, testing::TestLevel};

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let boat = world.spawn_entity(Entity::boat(
            mc_bamboo_data::registries::entity_type::OAK_BOAT,
            Vec3::new(0.5, 65.0, 0.5),
        ));
        let shulker = world.spawn_entity(Entity::by_mob_type(
            MobType::Shulker,
            Vec3::new(0.5, 65.0, 0.5),
        ));
        assert!(world.start_riding(shulker, boat));
        let boat_box = world.entity(boat).expect("boat").bounding_box();
        let shulker_box = world.entity(shulker).expect("shulker").bounding_box();
        let ctx = PreciseCtx::new(&mut world, boat);
        let up = Vec3::new(0.0, 0.5, 0.0);
        assert!(movement_colliders(&ctx, boat, None, false, boat_box, up).is_empty());
        assert!(movement_colliders(&ctx, shulker, Some(boat), false, shulker_box, up).is_empty());
        let falling = Aabb::new(0.4, 68.0, 0.4, 0.6, 68.2, 0.6);
        let met = movement_colliders(
            &ctx,
            1 << 20,
            None,
            false,
            falling,
            Vec3::new(0.0, -4.0, 0.0),
        );
        assert_eq!(met, vec![boat_box, shulker_box]);
    }

    /// `noCollision(source, box)` 不算来源自己这棵骑乘树：船上的潜影贝看不到自己的船，船也
    /// 看不到船上的潜影贝；来源为空时两个都算。
    ///
    /// `noCollision(source, box)` leaves out the source's riding tree: a shulker in a boat does
    /// not see its boat, nor the boat the shulker; a null source sees both.
    #[test]
    fn hard_colliders_in_skips_the_source_riding_tree() {
        use crate::{BlockTicks, World, entity::ctx::PreciseCtx, testing::TestLevel};

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let boat = world.spawn_entity(Entity::boat(
            mc_bamboo_data::registries::entity_type::OAK_BOAT,
            Vec3::new(0.5, 65.0, 0.5),
        ));
        let shulker = world.spawn_entity(Entity::by_mob_type(
            MobType::Shulker,
            Vec3::new(0.5, 65.0, 0.5),
        ));
        assert!(world.start_riding(shulker, boat));
        let boat_entity = world.entity(boat).expect("boat");
        let shulker_entity = world.entity(shulker).expect("shulker");
        let ctx = PreciseCtx::new(&mut world, 1 << 20);
        let area = Aabb::new(-1.0, 64.0, -1.0, 2.0, 67.0, 2.0);
        let seen = |source: Option<&Entity>| {
            let mut boxes = Vec::new();
            hard_colliders_in(&ctx, source, area, &mut |bounds| boxes.push(bounds));
            boxes
        };
        assert!(seen(Some(&shulker_entity)).is_empty());
        assert!(seen(Some(&boat_entity)).is_empty());
        assert_eq!(
            seen(None),
            vec![boat_entity.bounding_box(), shulker_entity.bounding_box()]
        );
    }

    /// `noCollision(shulker, box)` 的 `noBorderCollision`：边界 10 格宽（x、z 在 ±5 之间），
    /// 潜影贝站在 x = 3.5 离边界够近，边界外那格的盒子算碰撞，边界里的不算；潜影贝离得远时
    /// （边界放大到 200 格）不看边界。
    ///
    /// `noBorderCollision` in `noCollision(shulker, box)`: with a 10 block border (x and z
    /// within ±5) and the shulker at x = 3.5, close to it, a box past the border collides while
    /// one inside does not; far from the border (a 200 block border) it is ignored.
    #[test]
    fn teleport_spots_respect_the_world_border() {
        use crate::{BlockTicks, World, entity::ctx::PreciseCtx, testing::TestLevel};

        let check = |size: f64, cell_x: f64| {
            let mut level = TestLevel::new();
            let _ = level.border.set_size(size);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let mut shulker = Entity::by_mob_type(MobType::Shulker, Vec3::new(3.5, 65.0, 0.5));
            shulker
                .with_mob(|me, mob| {
                    let ctx = PreciseCtx::new(&mut world, me.id);
                    let cell =
                        Aabb::new(cell_x, 65.0, 0.0, cell_x + 1.0, 66.0, 1.0).deflated(1.0e-6);
                    no_collision(me, mob, &ctx, cell)
                })
                .expect("a shulker is a mob")
        };
        assert!(check(10.0, 3.0), "inside the border");
        assert!(!check(10.0, 5.0), "past the border");
        assert!(check(200.0, 5.0), "far from a large border");
    }

    /// `HappyGhast.canBeCollidedWith`：成年快乐恶魂在静止计时里挡谁都挡；背着东西时只挡别的
    /// 快乐恶魂；幼年的不挡。
    ///
    /// `HappyGhast.canBeCollidedWith`: an adult happy ghast on its still timeout blocks everyone;
    /// one carrying something blocks only other happy ghasts; a baby blocks nobody.
    #[test]
    fn happy_ghasts_block_on_their_still_timeout_or_when_carrying() {
        use crate::{BlockTicks, World, entity::ctx::PreciseCtx, testing::TestLevel};

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let ghast = world.spawn_entity(Entity::by_mob_type(
            MobType::HappyGhast,
            Vec3::new(0.5, 65.0, 0.5),
        ));
        let ghast_box = world.entity(ghast).expect("ghast").bounding_box();
        let falling = Aabb::new(0.4, 70.0, 0.4, 0.6, 70.2, 0.6);
        let down = Vec3::new(0.0, -6.0, 0.0);
        let met = |world: &mut World<'_>, happy_ghast: bool| {
            let ctx = PreciseCtx::new(world, 1 << 20);
            movement_colliders(&ctx, 1 << 20, None, happy_ghast, falling, down)
        };
        assert!(met(&mut world, false).is_empty());
        assert!(met(&mut world, true).is_empty());

        let cow = world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(0.5, 69.0, 0.5)));
        assert!(world.start_riding(cow, ghast));
        assert!(met(&mut world, false).is_empty());
        assert_eq!(met(&mut world, true), vec![ghast_box]);

        world.with_entity_mut(ghast, &mut |e| {
            if let Some(mob) = e.kind.mob_mut() {
                mob.happy_ghast.set_still_timeout(10);
            }
        });
        assert_eq!(met(&mut world, false), vec![ghast_box]);

        let baby = world.spawn_entity(Entity::by_mob_type(
            MobType::HappyGhast,
            Vec3::new(20.5, 65.0, 0.5),
        ));
        world.with_entity_mut(baby, &mut |e| {
            if let Some(mob) = e.kind.mob_mut() {
                mob.age = -24000;
                mob.happy_ghast.set_still_timeout(10);
            }
        });
        let ctx = PreciseCtx::new(&mut world, 1 << 20);
        let beside = Aabb::new(20.4, 75.0, 0.4, 20.6, 75.2, 0.6);
        assert!(
            movement_colliders(
                &ctx,
                1 << 20,
                None,
                false,
                beside,
                Vec3::new(0.0, -12.0, 0.0)
            )
            .is_empty()
        );
    }

    /// 服务端自己移动的船用 `canVehicleCollide`：旁边的牛和玩家都挡它，坐在船里的牛、掉落物
    /// 不挡。
    ///
    /// A boat the server moves uses `canVehicleCollide`: a cow beside it blocks it, while the cow
    /// sitting in it and an item do not.
    #[test]
    fn server_boats_collide_with_pushable_entities_outside_their_tree() {
        use crate::{BlockTicks, World, entity::ctx::PreciseCtx, testing::TestLevel};
        use mc_bamboo_protocol::item::ItemStack;

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let boat = world.spawn_entity(Entity::boat(
            mc_bamboo_data::registries::entity_type::OAK_BOAT,
            Vec3::new(0.5, 65.0, 0.5),
        ));
        let rider =
            world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(0.5, 65.0, 0.5)));
        assert!(world.start_riding(rider, boat));
        let beside =
            world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(1.9, 65.0, 0.5)));
        world.spawn_entity(Entity::ground_item_with_delta(
            Vec3::new(1.5, 65.0, 0.5),
            ItemStack::new(mc_bamboo_data::items::STONE, 1),
            Vec3::default(),
        ));
        let beside_box = world.entity(beside).expect("cow").bounding_box();
        let boat_entity = world.entity(boat).expect("boat");
        let ctx = PreciseCtx::new(&mut world, boat);
        let met = boat_movement_colliders(&boat_entity, &ctx, Vec3::new(1.0, 0.0, 0.0));
        assert_eq!(met, vec![beside_box]);
    }

    /// `Shulker.startRiding` 先 `setAttachFace(DOWN)`：贴在墙上的潜影贝上船后贴面换成下面。
    /// 骑着船瞬移时 `unRide()` 两边一起断开：船的乘客名单里没有它了，载具位置发
    /// `ENTITY_DISMOUNT`，位置照不骑时钉在方块中心，不会被船拉回去。
    ///
    /// `Shulker.startRiding` calls `setAttachFace(DOWN)` first: a wall-attached shulker boarding
    /// a boat ends up on its bottom face. A teleport while riding runs `unRide()` on both sides:
    /// the boat's list loses it, `ENTITY_DISMOUNT` is posted at the vehicle and the position is
    /// snapped to a block centre as for a non-rider, not pulled back by the boat.
    #[test]
    fn a_shulker_boards_on_its_bottom_face_and_teleports_off_the_boat() {
        use crate::{BlockState, BlockTicks, World, level::LevelEntities, testing::TestLevel};

        let mut level = TestLevel::new();
        for x in -12..=12 {
            for z in -12..=12 {
                level.set(
                    BlockPos::new(x, 63, z),
                    BlockState(mc_bamboo_data::blocks::STONE),
                );
            }
        }
        level.enable_game_event_log();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let boat = world.spawn_entity(Entity::boat(
            mc_bamboo_data::registries::entity_type::OAK_BOAT,
            Vec3::new(0.5, 64.0, 0.5),
        ));
        let mut shulker_entity = Entity::by_mob_type(MobType::Shulker, Vec3::new(0.5, 64.0, 0.5));
        shulker_entity.with_mob(|me, mob| set_attach_face(me, mob, Direction::North));
        let shulker = world.spawn_entity(shulker_entity);
        assert!(world.start_riding(shulker, boat));
        let face = world
            .entity(shulker)
            .and_then(|entity| entity.kind.mob().map(|mob| mob.shulker.attach_face));
        assert_eq!(face, Some(Direction::Down));
        drop(world);
        let _ = level.take_game_event_log();
        let mut me = level.take_entity(shulker).expect("shulker");
        let mut world = World::new(&mut level, &mut ticks);
        let moved = {
            let mut ctx = crate::entity::ctx::PreciseCtx::new(&mut world, shulker);
            me.with_mob(|me, mob| teleport_somewhere(me, mob, &mut ctx))
        };
        assert_eq!(moved, Some(true));
        assert_eq!(me.vehicle, None);
        assert_eq!(snap(me.position), me.position);
        let passengers = world.entity(boat).expect("boat").passengers.to_vec();
        assert!(!passengers.contains(&shulker), "{passengers:?}");
        drop(world);
        let events: Vec<_> = level
            .take_game_event_log()
            .into_iter()
            .map(|(event, _, _)| event)
            .filter(|event| matches!(event, GameEvent::EntityDismount | GameEvent::Teleport))
            .collect();
        assert_eq!(events, [GameEvent::EntityDismount, GameEvent::Teleport]);
    }

    /// `setPos` 把任意坐标钉到方块中心，竖直方向四舍五入。
    ///
    /// `setPos` pins any coordinate to the block centre, rounding vertically.
    #[test]
    fn positions_snap_to_the_block_centre() {
        assert_eq!(snap(Vec3::new(3.2, 64.4, -1.7)), Vec3::new(3.5, 64.0, -1.5));
        assert_eq!(snap(Vec3::new(3.2, 64.6, -1.7)), Vec3::new(3.5, 65.0, -1.5));
    }

    /// `packDifferenceInPosition` 的三个字节。
    ///
    /// The three bytes of `packDifferenceInPosition`.
    #[test]
    fn teleport_difference_packs_three_bytes() {
        let from = BlockPos::new(0, 64, 0);
        assert_eq!(pack_difference(from, from), 0x08_08_08);
        assert_eq!(pack_difference(from, BlockPos::new(-8, 72, 3)), 0x00_10_0b);
    }

    /// 贴在下面时看正东方是 -90 度，贴在西墙上看头顶正上方是 0 度。
    ///
    /// Attached down, looking due east gives -90 degrees; attached to a west wall,
    /// looking straight up gives 0.
    #[test]
    fn look_yaw_lives_in_the_face_plane() {
        let me = Vec3::new(0.5, 64.0, 0.5);
        let east = look_y_rot(Direction::Down, Vec3::new(5.5, 64.5, 0.5), me, 64.5)
            .expect("east has a yaw");
        assert!((east + 90.0).abs() < 1.0e-3);
        assert!(look_y_rot(Direction::Down, Vec3::new(0.5, 70.0, 0.5), me, 64.5).is_none());
        let up =
            look_y_rot(Direction::West, Vec3::new(0.5, 70.0, 0.5), me, 64.5).expect("up has a yaw");
        assert!(up.abs() > 170.0);
    }
}
