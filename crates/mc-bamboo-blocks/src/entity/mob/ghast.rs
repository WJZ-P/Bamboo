//! 恶魂：官方 `Mob implements Enemy` → `Ghast` 和它的四个内部类
//! （`GhastMoveControl`、`RandomFloatAroundGoal`、`GhastLookGoal`、`GhastShootFireballGoal`）。
//!
//! 恶魂飘着走：随机挑 16 格内的点，`GhastMoveControl` 每隔 2–6 刻朝它加一次速度，路上
//! 撞墙就停；`travelFlying` 没有重力，空中每刻乘 0.91。看见 64 格内、高度差不超过 4 格的
//! 玩家就蓄力，第 10 刻尖叫（1015），第 20 刻在面前 4 格处射一枚大火球（1016），然后歇
//! 40 刻。被玩家打回来的大火球直接打 1000 点，存档多一个 `ExplosionPower`。
//!
//! Ghasts: vanilla `Mob implements Enemy` → `Ghast` and its four inner classes. A ghast
//! floats towards random points within 16 blocks, `GhastMoveControl` adding a push every 2–6
//! ticks and giving up when a block is in the way; `travelFlying` has no gravity and keeps 0.91
//! of the speed in the air. Seeing a player within 64 blocks and 4 blocks of height, it
//! charges, screams at tick 10 (1015), fires a large fireball from 4 blocks in front at tick 20
//! (1016) and rests for 40 ticks. A fireball a player knocked back deals 1000 damage. The save
//! adds `ExplosionPower`.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::registries::{attribute, entity_type};

use super::{
    Mob,
    attributes::{Attribute, Attributes},
    control::Operation,
    goals::{self, Flag, Goal, GoalSelector, TargetType},
    living,
    navigation::Navigation,
};
use crate::entity::{
    Entity,
    ctx::{BlockView, Command, EntityCtx},
    small_fireball::FireballShot,
};

/// `LevelEvent.SOUND_GHAST_WARNING`：蓄力到第 10 刻的尖叫。
///
/// `LevelEvent.SOUND_GHAST_WARNING`, the scream at charge tick 10.
pub const SOUND_GHAST_WARNING: i32 = 1015;
/// `LevelEvent.SOUND_GHAST_FIREBALL`：射出大火球。
///
/// `LevelEvent.SOUND_GHAST_FIREBALL`, the large fireball launch.
pub const SOUND_GHAST_FIREBALL: i32 = 1016;
/// `Ghast.DEFAULT_EXPLOSION_POWER`。
pub const DEFAULT_EXPLOSION_POWER: i32 = 1;
/// `Ghast.getSoundVolume()`。
pub const SOUND_VOLUME: f32 = 5.0;
/// `Ghast.getMaxSpawnClusterSize()`。
pub const MAX_SPAWN_CLUSTER_SIZE: i32 = 1;
/// `Ghast.travel` 传给 `travelFlying` 的空中速度。
///
/// The air speed `Ghast.travel` passes to `travelFlying`.
pub const TRAVEL_SPEED: f32 = 0.02;
/// 被反弹的火球打恶魂的伤害（`Ghast.hurtServer`）。
///
/// The damage a reflected fireball deals to a ghast (`Ghast.hurtServer`).
pub const REFLECTED_FIREBALL_DAMAGE: f32 = 1000.0;

/// 恶魂自己的状态：`DATA_IS_CHARGING`、`explosionPower` 和移动控制的 `floatDuration`。
///
/// The ghast-only state: `DATA_IS_CHARGING`, `explosionPower` and the move control's
/// `floatDuration`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GhastState {
    /// `DATA_IS_CHARGING`。
    pub charging: bool,
    /// `explosionPower`，存档里的 `ExplosionPower`。
    ///
    /// `explosionPower`, saved as `ExplosionPower`.
    pub explosion_power: i32,
    /// `GhastMoveControl.floatDuration`。
    pub float_duration: i32,
}

impl Default for GhastState {
    fn default() -> Self {
        Self {
            charging: false,
            explosion_power: DEFAULT_EXPLOSION_POWER,
            float_duration: 0,
        }
    }
}

/// `Ghast.createAttributes()`：`Mob` 的缺省加 10 血、100 跟随距离、8 镜头距离和 0.06 飞行速度。
///
/// `Ghast.createAttributes()`: the mob defaults plus 10 health, a 100-block follow range,
/// camera distance 8 and flying speed 0.06.
pub(super) fn attributes() -> Attributes {
    let mut table = Attributes::mob();
    table.set_base(attribute::MAX_HEALTH, 10.0);
    table.set_base(attribute::FOLLOW_RANGE, 100.0);
    table.set_base(attribute::CAMERA_DISTANCE, 8.0);
    table
        .entries
        .push(Attribute::new(attribute::FLYING_SPEED, 0.06));
    table
}

/// 恶魂自己的目标。
///
/// The ghast's own goals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GhastGoal {
    /// `RandomFloatAroundGoal(ghast)`：`distanceToBlocks` 是 0。
    RandomFloatAround,
    /// `GhastLookGoal`：每刻 `faceMovementDirection`。
    Look,
    /// `GhastShootFireballGoal`：`chargeTime`。
    ShootFireball { charge_time: i32 },
}

impl GhastGoal {
    pub(super) const fn flags(&self) -> &'static [Flag] {
        match self {
            Self::RandomFloatAround => &[Flag::Move],
            Self::Look => &[Flag::Look],
            // 构造函数没有 `setFlags`：和别的目标都能同时跑。
            // The constructor never calls `setFlags`, so it runs alongside anything.
            Self::ShootFireball { .. } => &[],
        }
    }

    pub(super) const fn every_tick(&self) -> bool {
        matches!(self, Self::Look | Self::ShootFireball { .. })
    }

    pub(super) const fn name(&self) -> &'static str {
        match self {
            Self::RandomFloatAround => "RandomFloatAroundGoal",
            Self::Look => "GhastLookGoal",
            Self::ShootFireball { .. } => "GhastShootFireballGoal",
        }
    }

    pub(super) fn can_use(&self, me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
        match self {
            Self::RandomFloatAround => {
                if !mob.mover.has_wanted() {
                    return true;
                }
                let dx = mob.mover.wanted_x - me.position.x;
                let dy = mob.mover.wanted_y - me.position.y;
                let dz = mob.mover.wanted_z - me.position.z;
                let distance = dx * dx + dy * dy + dz * dz;
                !(1.0..=3600.0).contains(&distance)
            }
            Self::Look => true,
            Self::ShootFireball { .. } => goals::combat_target(me, mob, ctx).is_some(),
        }
    }

    /// `canContinueToUse`：随机漂浮覆写成假，另外两个用缺省的 `canUse()`。
    ///
    /// `canContinueToUse`: false for the random float, `canUse()` for the other two.
    pub(super) fn can_continue(&self, me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
        match self {
            Self::RandomFloatAround => false,
            _ => self.can_use(me, mob, ctx),
        }
    }

    pub(super) fn start(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &dyn EntityCtx) {
        match self {
            Self::RandomFloatAround => {
                let at = super::happy_ghast::suitable_fly_to_position(me, mob, ctx.blocks(), 0);
                mob.mover.set_wanted_position(at.x, at.y, at.z, 1.0);
            }
            Self::Look => {}
            Self::ShootFireball { charge_time } => *charge_time = 0,
        }
    }

    pub(super) fn stop(&mut self, mob: &mut Mob) {
        if let Self::ShootFireball { .. } = self {
            mob.ghast.charging = false;
        }
    }

    pub(super) fn tick(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        match self {
            Self::RandomFloatAround => {}
            Self::Look => face_movement_direction(me, mob, ctx),
            Self::ShootFireball { charge_time } => shoot_tick(me, mob, ctx, charge_time),
        }
    }
}

/// `Ghast.faceMovementDirection`：没目标时朝水平速度，有目标且不到 64 格时朝目标；
/// 身体朝向跟着改。
///
/// `Ghast.faceMovementDirection`: face the horizontal velocity without a target, or the
/// target within 64 blocks; the body rotation follows.
fn face_movement_direction(me: &mut Entity, mob: &mut Mob, ctx: &dyn EntityCtx) {
    let deg = |dx: f64, dz: f64| (-(mc_bamboo_core::mth::atan2(dx, dz) as f32)) * 57.295_776;
    match goals::combat_target(me, mob, ctx) {
        None => {
            me.y_rot = deg(me.delta.x, me.delta.z);
            mob.y_body_rot = me.y_rot;
        }
        Some(target) => {
            if target.position.distance_to_sqr(me.position) < 4096.0 {
                me.y_rot = deg(
                    target.position.x - me.position.x,
                    target.position.z - me.position.z,
                );
                mob.y_body_rot = me.y_rot;
            }
        }
    }
}

/// `GhastShootFireballGoal.tick`。
fn shoot_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, charge_time: &mut i32) {
    let Some(target) = goals::combat_target(me, mob, ctx) else {
        return;
    };
    let in_range = target.position.distance_to_sqr(me.position) < 4096.0;
    if in_range
        && living::has_line_of_sight(me, mob, ctx.blocks(), target.uid, target.eye_position())
    {
        *charge_time += 1;
        if *charge_time == 10 && !mob.silent {
            emit_level_event(me, ctx, SOUND_GHAST_WARNING);
        }
        if *charge_time == 20 {
            // `getViewVector(1.0F)`：`LivingEntity.getViewYRot(1)` 读的是头的朝向。
            // `getViewVector(1.0F)`: `LivingEntity.getViewYRot(1)` reads the head rotation.
            let view = Vec3::view_vector(mob.y_head_rot, mob.x_rot);
            let half_height = f64::from(me.dimensions.1) * 0.5;
            let dx = target.position.x - (me.position.x + view.x * 4.0);
            let dy =
                (target.position.y + target.height * 0.5) - (0.5 + me.position.y + half_height);
            let dz = target.position.z - (me.position.z + view.z * 4.0);
            if !mob.silent {
                emit_level_event(me, ctx, SOUND_GHAST_FIREBALL);
            }
            // `new LargeFireball(level, ghast, direction.normalize(), power)` 再
            // `setPos(x + view.x * 4, getY(0.5) + 0.5, z + view.z * 4)`。
            // `new LargeFireball(level, ghast, direction.normalize(), power)`, then
            // `setPos(x + view.x * 4, getY(0.5) + 0.5, z + view.z * 4)`.
            ctx.emit(
                Command::ShootLargeFireball {
                    shot: Box::new(FireballShot {
                        position: Vec3::new(
                            me.position.x + view.x * 4.0,
                            me.position.y + half_height + 0.5,
                            me.position.z + view.z * 4.0,
                        ),
                        direction: Vec3::new(dx, dy, dz).normalize(),
                        shoot: None,
                        owner: Some(me.id),
                        owner_uuid: Some(me.uuid),
                        item: mc_bamboo_protocol::item::ItemStack::empty(),
                        rotation: Some((me.y_rot, mob.x_rot)),
                    }),
                    explosion_power: mob.ghast.explosion_power,
                },
                me,
            );
            *charge_time = -40;
        }
    } else if *charge_time > 0 {
        *charge_time -= 1;
    }
    mob.ghast.charging = *charge_time > 10;
}

fn emit_level_event(me: &mut Entity, ctx: &mut dyn EntityCtx, event: i32) {
    ctx.emit(
        Command::MobLevelEvent {
            event,
            pos: me.block_position(),
            data: 0,
        },
        me,
    );
}

/// `Ghast.registerGoals`：5 随机漂浮、7 看向、7 射火球；目标表只有找玩家
/// （间隔 10、要看得见、高度差不超过 4）。
///
/// `Ghast.registerGoals`: random float (5), look (7), shoot (7); the only target goal is
/// the player search (interval 10, must see, at most 4 blocks of height difference).
pub(super) fn goals(_navigation: &mut Navigation) -> GoalSelector {
    GoalSelector::from_ordered_pairs(vec![
        (5, Goal::Ghast(GhastGoal::RandomFloatAround)),
        (7, Goal::Ghast(GhastGoal::Look)),
        (7, Goal::Ghast(GhastGoal::ShootFireball { charge_time: 0 })),
    ])
}

/// `Ghast.registerGoals` 的目标表：`NearestAttackableTargetGoal(Player, 10, true, false,
/// |dy| <= 4)`，高度差的选择器在 `goals::nearest_attackable` 里。
///
/// The ghast's target selector; the height selector lives in `goals::nearest_attackable`.
pub(super) fn targets() -> GoalSelector {
    GoalSelector::from_ordered_pairs(vec![(1, Goal::nearest_target(TargetType::Player))])
}

/// 恶魂找玩家的选择器：`Math.abs(target.getY() - ghast.getY()) <= 4.0`。
///
/// The ghast's player selector: `Math.abs(target.getY() - ghast.getY()) <= 4.0`.
pub(super) fn accepts_target_height(me: &Entity, target_y: f64) -> bool {
    (target_y - me.position.y).abs() <= 4.0
}

/// `Ghast.travel`：`travelFlying(input, 0.02F)`。水里、岩浆里的速度也是 0.02，阻力分别是
/// 0.8 和 0.5，空中 0.91；没有重力。
///
/// `Ghast.travel`: `travelFlying(input, 0.02F)`. Water and lava also use 0.02 with drags of
/// 0.8 and 0.5; the air keeps 0.91. No gravity.
pub(super) fn travel(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, input: Vec3) {
    let drag = if me.in_water {
        f64::from(0.8_f32)
    } else if living::is_in_lava(me, mob) {
        0.5
    } else {
        f64::from(0.91_f32)
    };
    living::move_relative(me, TRAVEL_SPEED, input);
    let movement = me.delta;
    super::motion::move_living(me, mob, ctx, movement);
    me.delta = me.delta.scale(drag);
}

/// `GhastMoveControl.tick`（`careful = false`，`shouldBeStopped` 恒假）：`MOVE_TO` 时
/// `floatDuration-- <= 0` 才重算，加 `nextInt(5) + 2` 刻；能到就沿方向加
/// `FLYING_SPEED * 5 / 3`，到不了就 `WAIT`。
///
/// `GhastMoveControl.tick` (`careful = false`, never stopped): while `MOVE_TO`, recompute
/// only when `floatDuration-- <= 0`, adding `nextInt(5) + 2` ticks; push along the direction
/// by `FLYING_SPEED * 5 / 3` when reachable, otherwise `WAIT`.
pub(super) fn move_control_tick(me: &mut Entity, mob: &mut Mob, view: &dyn BlockView) {
    if mob.mover.operation != Operation::MoveTo {
        return;
    }
    let before = mob.ghast.float_duration;
    mob.ghast.float_duration -= 1;
    if before > 0 {
        return;
    }
    mob.ghast.float_duration += me.random.next_int_bounded(5) + 2;
    let wanted = Vec3::new(
        mob.mover.wanted_x - me.position.x,
        mob.mover.wanted_y - me.position.y,
        mob.mover.wanted_z - me.position.z,
    );
    if can_reach(me, view, wanted) {
        let speed = mob.attributes.value(attribute::FLYING_SPEED) * 5.0 / 3.0;
        me.delta = me.delta.add(wanted.normalize().scale(speed));
    } else {
        mob.mover.operation = Operation::Wait;
    }
}

/// `GhastMoveControl.canReach`（`careful = false`）：包围盒从现在的位置扫到目标，
/// `forEachBlockIntersectedBetween` 走过的格子里，和起点盒相交的跳过，别的格子不能是挡路的
/// 碰撞形状（`collidedWithShapeMovingFrom`）。
///
/// `GhastMoveControl.canReach` (`careful = false`): sweep the box from here to the target;
/// cells the starting box already touches are skipped, every other visited cell must not
/// block the sweep (`collidedWithShapeMovingFrom`).
fn can_reach(me: &Entity, view: &dyn BlockView, wanted: Vec3) -> bool {
    let bounds = me.bounding_box();
    let target = bounds.moved(wanted.x, wanted.y, wanted.z);
    let from = me.position;
    let to = from.add(wanted);
    crate::entity::physics::for_each_block_intersected_between(from, to, target, &mut |pos, _| {
        if intersects_cell(bounds, pos) {
            return true;
        }
        let state = view.block_state(pos);
        if state.is_air() {
            return true;
        }
        let boxes =
            crate::shape::collision_boxes(state, pos, crate::shape::CollisionContext::Empty);
        let world_boxes = crate::entity::physics::world_boxes(&boxes, pos);
        !me.make_bounding_box_at(from)
            .collided_along_vector(to.subtract(from), &world_boxes)
    })
}

/// `AABB.intersects(BlockPos)`：严格比较的单位格。
///
/// `AABB.intersects(BlockPos)`: the unit cell, compared strictly.
fn intersects_cell(bounds: mc_bamboo_core::Aabb, pos: BlockPos) -> bool {
    let (x, y, z) = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
    bounds.min_x < x + 1.0
        && bounds.max_x > x
        && bounds.min_y < y + 1.0
        && bounds.max_y > y
        && bounds.min_z < z + 1.0
        && bounds.max_z > z
}

/// `Ghast.isReflectedFireball`：直接实体是大火球、造成者是玩家。
///
/// `Ghast.isReflectedFireball`: a large fireball as the direct entity and a player as the
/// cause.
pub fn is_reflected_fireball(source: &super::DamageSource) -> bool {
    source.direct_type == Some(entity_type::FIREBALL) && source.attacker_is_player
}

/// `Ghast.addAdditionalSaveData`：`ExplosionPower`（字节）。
///
/// `Ghast.addAdditionalSaveData`: `ExplosionPower` (a byte).
pub(super) fn save(mob: &Mob, out: &mut Vec<(String, mc_bamboo_nbt::Tag)>) {
    out.push((
        "ExplosionPower".to_owned(),
        mc_bamboo_nbt::Tag::Byte(mob.ghast.explosion_power as i8),
    ));
}

/// `Ghast.readAdditionalSaveData`：`getByteOr("ExplosionPower", 1)`。
///
/// `Ghast.readAdditionalSaveData`: `getByteOr("ExplosionPower", 1)`.
pub(super) fn load(mob: &mut Mob, tag: &mc_bamboo_nbt::Tag) {
    mob.ghast.explosion_power = match crate::archive::tag::field(tag, "ExplosionPower") {
        Some(mc_bamboo_nbt::Tag::Byte(value)) => i32::from(*value),
        _ => DEFAULT_EXPLOSION_POWER,
    };
}

/// `SpawnPlacements` 给恶魂登记的放置方式：`ON_GROUND`，高度图 `MOTION_BLOCKING_NO_LEAVES`。
///
/// The `SpawnPlacements` registration for ghasts: `ON_GROUND` on the
/// `MOTION_BLOCKING_NO_LEAVES` heightmap.
pub const SPAWN_PLACEMENT: super::natural::SpawnPlacement = super::natural::SpawnPlacement {
    on_ground: true,
    heightmap: super::natural::SpawnHeightmap::MotionBlockingNoLeaves,
};

/// `Ghast.checkGhastSpawnRules`：非和平，`random.nextInt(20) == 0`，再 `Mob.checkMobSpawnRules`
/// （刷怪笼或者脚下方块 `isValidSpawn`）。和平难度不取随机数，抽不中也不看脚下。
///
/// `Ghast.checkGhastSpawnRules`: not peaceful, `random.nextInt(20) == 0`, then
/// `Mob.checkMobSpawnRules` (a spawner or a valid block below). Peaceful draws nothing and a
/// failed roll never looks at the footing.
pub fn check_spawn_rules(
    difficulty: i32,
    next_int: impl FnOnce(i32) -> i32,
    spawner: bool,
    valid_below: impl FnOnce() -> bool,
) -> bool {
    difficulty != 0 && next_int(20) == 0 && (spawner || valid_below())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_follow_vanilla() {
        let table = attributes();
        assert_eq!(table.value(attribute::MAX_HEALTH), 10.0);
        assert_eq!(table.value(attribute::FOLLOW_RANGE), 100.0);
        assert_eq!(table.value(attribute::CAMERA_DISTANCE), 8.0);
        assert_eq!(table.value(attribute::FLYING_SPEED), 0.06);
    }

    #[test]
    fn spawn_rules_roll_one_in_twenty() {
        assert!(check_spawn_rules(2, |_| 0, false, || true));
        assert!(!check_spawn_rules(
            2,
            |_| 1,
            false,
            || panic!("a failed roll stops")
        ));
        assert!(!check_spawn_rules(2, |_| 0, false, || false));
        assert!(check_spawn_rules(
            1,
            |bound| bound - 20,
            true,
            || panic!("spawner")
        ));
        assert!(!check_spawn_rules(
            0,
            |_| panic!("peaceful draws nothing"),
            false,
            || true
        ));
        assert_eq!(
            SPAWN_PLACEMENT,
            super::super::natural::SpawnPlacement {
                on_ground: true,
                heightmap: super::super::natural::SpawnHeightmap::MotionBlockingNoLeaves,
            }
        );
    }

    #[test]
    fn the_target_selector_limits_the_height() {
        let ghast = Entity::by_mob_type(super::super::MobType::Ghast, Vec3::new(0.0, 70.0, 0.0));
        assert!(accepts_target_height(&ghast, 74.0));
        assert!(accepts_target_height(&ghast, 66.0));
        assert!(!accepts_target_height(&ghast, 74.5));
    }

    #[test]
    fn explosion_power_round_trips_as_a_byte() {
        let mut ghast = Entity::by_mob_type(super::super::MobType::Ghast, Vec3::default());
        let mob = ghast.kind.mob_mut().unwrap();
        assert_eq!(mob.ghast.explosion_power, 1);
        mob.ghast.explosion_power = 3;
        let mut out = Vec::new();
        save(mob, &mut out);
        assert_eq!(
            out,
            [("ExplosionPower".to_owned(), mc_bamboo_nbt::Tag::Byte(3))]
        );
        let tag = mc_bamboo_nbt::Tag::Compound(Vec::new());
        load(mob, &tag);
        assert_eq!(mob.ghast.explosion_power, 1);
    }

    #[test]
    fn only_a_player_fireball_counts_as_reflected() {
        let mut source =
            super::super::DamageSource::environment(super::super::DamageKind::Fireball);
        source.direct_type = Some(entity_type::FIREBALL);
        assert!(!is_reflected_fireball(&source));
        source.attacker_is_player = true;
        assert!(is_reflected_fireball(&source));
        source.direct_type = Some(entity_type::SMALL_FIREBALL);
        assert!(!is_reflected_fireball(&source));
    }
}
