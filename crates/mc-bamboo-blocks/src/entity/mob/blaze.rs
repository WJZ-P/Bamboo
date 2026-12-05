//! 烈焰人：官方 `Monster` → `Blaze` 和 `Blaze.BlazeAttackGoal`。
//!
//! 悬浮靠两段：`aiStep` 在下落时把竖直速度乘 0.6；`customServerAiStep` 每 100 刻按
//! `triangle(0.5, 6.891)` 重抽允许的高度差，目标的眼睛高过自己眼睛加这个差时往上提。
//! 攻击目标贴脸时近战，远了就三连小火球：第一下蓄力 60 刻（`DATA_FLAGS_ID` 第 0 位，客户端
//! 照它显示着火），之后每 6 刻一发，打完歇 100 刻。怕水（雨里、水里每刻 1 点溺水伤害），
//! 防火，摔不疼。
//!
//! Blazes: vanilla `Monster` → `Blaze` and `Blaze.BlazeAttackGoal`. They hover through
//! two pieces: `aiStep` scales a falling blaze's vertical speed by 0.6, and
//! `customServerAiStep` redraws the allowed height offset from `triangle(0.5, 6.891)`
//! every 100 ticks and lifts the blaze while its target's eyes are higher than its own
//! plus that offset. The attack goal melees at close range and otherwise fires three
//! small fireballs: a 60-tick charge (bit 0 of `DATA_FLAGS_ID`, which the client renders
//! as burning), then one every 6 ticks, then a 100-tick rest. Blazes are hurt by water
//! and rain, fire-immune and immune to fall damage.

use mc_bamboo_core::Vec3;
use mc_bamboo_data::registries::attribute;

use super::{
    Mob,
    attributes::Attributes,
    goals::{self, Flag, Goal, GoalSelector, TargetType},
    living,
    navigation::Navigation,
    path::Malus,
};
use crate::entity::{
    Entity,
    ctx::{Command, EntityCtx},
    small_fireball::FireballShot,
};

/// `LevelEvent.SOUND_BLAZE_FIREBALL`：每次射火球前的那一声。
///
/// `LevelEvent.SOUND_BLAZE_FIREBALL`, played before each fireball.
pub const SOUND_BLAZE_FIREBALL: i32 = 1018;

/// 构造函数里的 `allowedHeightOffset`。
///
/// The constructor's `allowedHeightOffset`.
pub const INITIAL_HEIGHT_OFFSET: f32 = 0.5;

/// `Blaze.getLightLevelDependentMagicValue()` 恒 1：`Monster.updateNoActionTime` 每刻都加 2。
///
/// `Blaze.getLightLevelDependentMagicValue()` is always 1, so
/// `Monster.updateNoActionTime` adds 2 every tick.
pub const LIGHT_LEVEL_DEPENDENT_MAGIC_VALUE: f32 = 1.0;

/// 烈焰人自己的状态：悬浮的高度差、重抽倒计时和 `DATA_FLAGS_ID` 的蓄力位。
///
/// The blaze-only state: the hover height offset, its redraw countdown and the
/// charged bit of `DATA_FLAGS_ID`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlazeState {
    /// `allowedHeightOffset`。
    pub allowed_height_offset: f32,
    /// `nextHeightOffsetChangeTick`。
    pub next_height_offset_change_tick: i32,
    /// `DATA_FLAGS_ID` 第 0 位（`isCharged`，也就是 `isOnFire()`）。
    ///
    /// Bit 0 of `DATA_FLAGS_ID` (`isCharged`, which is also `isOnFire()`).
    pub charged: bool,
}

impl Default for BlazeState {
    fn default() -> Self {
        Self {
            allowed_height_offset: INITIAL_HEIGHT_OFFSET,
            next_height_offset_change_tick: 0,
            charged: false,
        }
    }
}

impl BlazeState {
    /// 同步的 `DATA_FLAGS_ID` 字节。
    ///
    /// The synced `DATA_FLAGS_ID` byte.
    pub const fn flags(self) -> u8 {
        if self.charged { 1 } else { 0 }
    }
}

/// `Blaze.createAttributes()`：`Monster` 的缺省加 6 攻击、0.23 移速、48 跟随距离。
///
/// `Blaze.createAttributes()`: the monster defaults plus 6 attack damage, 0.23 movement
/// speed and a 48-block follow range.
pub(super) fn attributes() -> Attributes {
    let mut table = Attributes::monster();
    table.set_base(attribute::ATTACK_DAMAGE, 6.0);
    table.set_base(attribute::MOVEMENT_SPEED, f64::from(0.23_f32));
    table.set_base(attribute::FOLLOW_RANGE, 48.0);
    table
}

/// `Blaze` 构造函数的四项寻路代价：水 -1、岩浆 8、邻格着火 0、着火 0。
///
/// The four pathfinding maluses of the `Blaze` constructor: water -1, lava 8, fire in a
/// neighbour 0 and fire 0.
pub(super) fn malus() -> Malus {
    let mut malus = Malus::monster();
    malus.set(mc_bamboo_data::PathType::Water, -1.0);
    malus.set(mc_bamboo_data::PathType::Lava, 8.0);
    malus.set(mc_bamboo_data::PathType::FireInNeighbor, 0.0);
    malus.set(mc_bamboo_data::PathType::Fire, 0.0);
    malus
}

/// 烈焰人自己的目标。
///
/// The blaze's own goals.
#[derive(Debug, Clone, PartialEq)]
pub enum BlazeGoal {
    /// `BlazeAttackGoal`：`attackStep`、`attackTime`、`lastSeen`。
    Attack {
        attack_step: i32,
        attack_time: i32,
        last_seen: i32,
    },
}

impl BlazeGoal {
    /// 新建的 `BlazeAttackGoal`，三个计数都是 0。
    ///
    /// A fresh `BlazeAttackGoal` with all three counters at zero.
    pub const fn attack() -> Self {
        Self::Attack {
            attack_step: 0,
            attack_time: 0,
            last_seen: 0,
        }
    }

    pub(super) const fn flags(&self) -> &'static [Flag] {
        match self {
            Self::Attack { .. } => &[Flag::Move, Flag::Look],
        }
    }

    pub(super) const fn every_tick(&self) -> bool {
        matches!(self, Self::Attack { .. })
    }

    pub(super) const fn name(&self) -> &'static str {
        match self {
            Self::Attack { .. } => "BlazeAttackGoal",
        }
    }

    /// `BlazeAttackGoal.canUse`：有目标、活着、打得了。没有覆写 `canContinueToUse`，
    /// 继续条件就是它。
    ///
    /// `BlazeAttackGoal.canUse`: a living, attackable target. `canContinueToUse` is not
    /// overridden, so this is the continue test too.
    pub(super) fn can_use(&mut self, me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
        match self {
            Self::Attack { .. } => goals::combat_target(me, mob, ctx).is_some(),
        }
    }

    pub(super) fn start(&mut self) {
        match self {
            Self::Attack { attack_step, .. } => *attack_step = 0,
        }
    }

    pub(super) fn stop(&mut self, mob: &mut Mob) {
        match self {
            Self::Attack { last_seen, .. } => {
                mob.blaze.charged = false;
                *last_seen = 0;
            }
        }
    }

    pub(super) fn tick(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        match self {
            Self::Attack {
                attack_step,
                attack_time,
                last_seen,
            } => attack_tick(me, mob, ctx, attack_step, attack_time, last_seen),
        }
    }
}

/// `BlazeAttackGoal.tick`。
fn attack_tick(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    attack_step: &mut i32,
    attack_time: &mut i32,
    last_seen: &mut i32,
) {
    *attack_time -= 1;
    // `Mob.getTarget()` 走 `asValidTarget`：打不了的目标（死了、创造、旁观）读成 null。
    // `Mob.getTarget()` goes through `asValidTarget`: an unattackable target reads as null.
    let Some(target) = goals::combat_target(me, mob, ctx) else {
        return;
    };
    let seen = living::has_line_of_sight(me, mob, ctx.blocks(), target.uid, target.eye_position());
    if seen {
        *last_seen = 0;
    } else {
        *last_seen += 1;
    }
    let distance = me.position.distance_to_sqr(target.position);
    let follow = mob.attributes.value(attribute::FOLLOW_RANGE);
    if distance < 4.0 {
        if !seen {
            return;
        }
        if *attack_time <= 0 {
            *attack_time = 20;
            living::do_hurt_target(me, mob, ctx, target.uid);
        }
        mob.mover
            .set_wanted_position(target.position.x, target.position.y, target.position.z, 1.0);
    } else if distance < follow * follow && seen {
        // `target.getY(0.5) - blaze.getY(0.5)`：两边都按各自包围盒高度的一半。
        // `target.getY(0.5) - blaze.getY(0.5)`: half of each bounding-box height.
        let dx = target.position.x - me.position.x;
        let dy = (target.position.y + target.height * 0.5)
            - (me.position.y + f64::from(me.dimensions.1) * 0.5);
        let dz = target.position.z - me.position.z;
        if *attack_time <= 0 {
            *attack_step += 1;
            if *attack_step == 1 {
                *attack_time = 60;
                mob.blaze.charged = true;
            } else if *attack_step <= 4 {
                *attack_time = 6;
            } else {
                *attack_time = 100;
                *attack_step = 0;
                mob.blaze.charged = false;
            }
            if *attack_step > 1 {
                let spread = distance.sqrt().sqrt() * 0.5;
                if !mob.silent {
                    ctx.emit(
                        Command::MobLevelEvent {
                            event: SOUND_BLAZE_FIREBALL,
                            pos: me.block_position(),
                            data: 0,
                        },
                        me,
                    );
                }
                // 官方是 `for (int i = 0; i < 1; i++)`：每一步只射一发。
                // Vanilla loops `for (int i = 0; i < 1; i++)`: one shot per step.
                let direction = Vec3::new(
                    me.random.triangle(dx, 2.297 * spread),
                    dy,
                    me.random.triangle(dz, 2.297 * spread),
                );
                shoot(me, mob, ctx, direction.normalize());
            }
        }
        mob.look.set_look_at(
            target.position.x,
            target.eye_y(),
            target.position.z,
            10.0,
            10.0,
        );
    } else if *last_seen < 5 {
        mob.mover
            .set_wanted_position(target.position.x, target.position.y, target.position.z, 1.0);
    }
}

/// `new SmallFireball(level, blaze, direction)`（位置是烈焰人脚下、朝向抄烈焰人的）再
/// `setPos(x, blaze.getY(0.5) + 0.5, z)`。
///
/// `new SmallFireball(level, blaze, direction)` (at the blaze's feet with its rotation),
/// then `setPos(x, blaze.getY(0.5) + 0.5, z)`.
fn shoot(me: &mut Entity, mob: &Mob, ctx: &mut dyn EntityCtx, direction: Vec3) {
    let position = Vec3::new(
        me.position.x,
        me.position.y + f64::from(me.dimensions.1) * 0.5 + 0.5,
        me.position.z,
    );
    ctx.emit(
        Command::ShootSmallFireball(Box::new(FireballShot {
            position,
            direction,
            shoot: None,
            owner: Some(me.id),
            owner_uuid: Some(me.uuid),
            item: mc_bamboo_protocol::item::ItemStack::empty(),
            rotation: Some((me.y_rot, mob.x_rot)),
        })),
        me,
    );
}

/// `Blaze.registerGoals`：攻击、回到限制区、避水闲逛、看玩家、四处看；目标表是受伤反击
/// （叫同类）和最近的玩家。
///
/// `Blaze.registerGoals`: attack, move towards the restriction, a water-avoiding stroll,
/// looking at players and around; the targets are hurt-by (alerting others) and the
/// nearest player.
pub(super) fn goals(_navigation: &mut Navigation) -> GoalSelector {
    GoalSelector::from_ordered_pairs(vec![
        (4, Goal::Blaze(BlazeGoal::attack())),
        (
            5,
            Goal::MoveTowardsRestriction {
                speed: 1.0,
                wanted: Vec3::default(),
            },
        ),
        (
            7,
            Goal::Stroll {
                speed: 1.0,
                interval: 120,
                probability: 0.0,
                wanted: Vec3::default(),
                force_trigger: false,
            },
        ),
        (
            8,
            Goal::LookAtPlayer {
                look_distance: 8.0,
                probability: 0.02,
                look_at: None,
                look_time: 0,
            },
        ),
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

/// `Blaze.registerGoals` 的目标表：`HurtByTargetGoal().setAlertOthers()`、
/// `NearestAttackableTargetGoal<Player>(true)`。
///
/// The target selector of `Blaze.registerGoals`.
pub(super) fn targets() -> GoalSelector {
    GoalSelector::from_ordered_pairs(vec![
        (
            1,
            Goal::HurtByTarget {
                timestamp: -1,
                unseen_ticks: 0,
            },
        ),
        (2, Goal::nearest_target(TargetType::Player)),
    ])
}

/// `Blaze.aiStep` 在 `super.aiStep()` 之前：没着地又在往下掉时竖直速度乘 0.6。
/// 粒子和 `BLAZE_BURN` 只在客户端。
///
/// `Blaze.aiStep` before `super.aiStep()`: a falling blaze off the ground keeps 0.6 of its
/// vertical speed. The particles and `BLAZE_BURN` are client-side.
pub(super) fn ai_step_before(me: &mut Entity) {
    if !me.on_ground && me.delta.y < 0.0 {
        me.delta = Vec3::new(me.delta.x, me.delta.y * 0.6, me.delta.z);
    }
}

/// `Blaze.customServerAiStep`：倒计时到了就重抽高度差；目标的眼睛比自己眼睛加高度差还高、
/// 并且打得了时往上提，并要求下一次移动包带速度。
///
/// `Blaze.customServerAiStep`: redraw the height offset when the countdown runs out;
/// while the target's eyes are above our eyes plus the offset and the target is
/// attackable, accelerate upwards and flag the velocity for the next move packet.
pub(super) fn custom_server_ai_step(me: &mut Entity, mob: &mut Mob, ctx: &dyn EntityCtx) {
    mob.blaze.next_height_offset_change_tick -= 1;
    if mob.blaze.next_height_offset_change_tick <= 0 {
        mob.blaze.next_height_offset_change_tick = 100;
        mob.blaze.allowed_height_offset = me.random.triangle(0.5, 6.891) as f32;
    }
    // `getTarget()` 已经按 `canAttack` 筛过，后面那次 `canAttack(target)` 结果一样。
    // `getTarget()` already filters by `canAttack`, so the later `canAttack(target)` agrees.
    let Some(target) = goals::combat_target(me, mob, ctx) else {
        return;
    };
    let eye = living::eye_y(me, mob);
    if target.eye_y() > eye + f64::from(mob.blaze.allowed_height_offset) {
        let lift = (0.300_000_011_920_928_96 - me.delta.y) * 0.300_000_011_920_928_96;
        me.delta = me.delta.add(Vec3::new(0.0, lift, 0.0));
        mob.needs_sync = true;
    }
}

/// `SpawnPlacements` 给烈焰人登记的放置方式：`ON_GROUND`，高度图
/// `MOTION_BLOCKING_NO_LEAVES`。
///
/// The `SpawnPlacements` registration for blazes: `ON_GROUND` on the
/// `MOTION_BLOCKING_NO_LEAVES` heightmap.
pub const SPAWN_PLACEMENT: super::natural::SpawnPlacement = super::natural::SpawnPlacement {
    on_ground: true,
    heightmap: super::natural::SpawnHeightmap::MotionBlockingNoLeaves,
};

/// `Monster.checkAnyLightMonsterSpawnRules`：非和平，并且是刷怪笼或者脚下方块
/// `isValidSpawn`（`Mob.checkMobSpawnRules`）。不看亮度。`valid_below` 只在需要时才调用。
///
/// `Monster.checkAnyLightMonsterSpawnRules`: not peaceful, and either a spawner or a
/// valid spawn block below (`Mob.checkMobSpawnRules`). Light is not checked.
/// `valid_below` is only called when needed.
pub fn check_spawn_rules(
    difficulty: i32,
    spawner: bool,
    valid_below: impl FnOnce() -> bool,
) -> bool {
    difficulty != 0 && (spawner || valid_below())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_follow_vanilla() {
        let table = attributes();
        assert_eq!(table.value(attribute::ATTACK_DAMAGE), 6.0);
        assert_eq!(
            table.value(attribute::MOVEMENT_SPEED),
            0.230_000_004_172_325_13
        );
        assert_eq!(table.value(attribute::FOLLOW_RANGE), 48.0);
        assert_eq!(table.value(attribute::MAX_HEALTH), 20.0);
    }

    #[test]
    fn constructor_maluses_follow_vanilla() {
        let malus = malus();
        assert_eq!(malus.get(mc_bamboo_data::PathType::Water), -1.0);
        assert_eq!(malus.get(mc_bamboo_data::PathType::Lava), 8.0);
        assert_eq!(malus.get(mc_bamboo_data::PathType::FireInNeighbor), 0.0);
        assert_eq!(malus.get(mc_bamboo_data::PathType::Fire), 0.0);
    }

    #[test]
    fn falling_blazes_slow_down_only_in_the_air() {
        let mut entity = Entity::by_mob_type(super::super::MobType::Blaze, Vec3::default());
        entity.delta = Vec3::new(0.25, -0.5, 0.125);
        entity.on_ground = false;
        ai_step_before(&mut entity);
        assert_eq!(entity.delta, Vec3::new(0.25, -0.5 * 0.6, 0.125));
        entity.on_ground = true;
        ai_step_before(&mut entity);
        assert_eq!(entity.delta, Vec3::new(0.25, -0.5 * 0.6, 0.125));
        entity.on_ground = false;
        entity.delta = Vec3::new(0.0, 0.25, 0.0);
        ai_step_before(&mut entity);
        assert_eq!(entity.delta.y, 0.25);
    }

    #[test]
    fn spawn_rules_ignore_light_and_need_footing() {
        assert!(check_spawn_rules(2, false, || true));
        assert!(!check_spawn_rules(2, false, || false));
        assert!(check_spawn_rules(1, true, || panic!(
            "spawners skip the footing"
        )));
        assert!(!check_spawn_rules(0, true, || panic!(
            "peaceful returns first"
        )));
        assert_eq!(
            SPAWN_PLACEMENT,
            super::super::natural::SpawnPlacement {
                on_ground: true,
                heightmap: super::super::natural::SpawnHeightmap::MotionBlockingNoLeaves,
            }
        );
    }

    /// 防火：着火刻数在 `baseTick` 里直接清掉、不掉血；岩浆和火的伤害一律无效。
    ///
    /// Fire immunity: `baseTick` clears the fire without damage, and lava or fire damage
    /// is ignored.
    #[test]
    fn blazes_ignore_fire() {
        use crate::{BlockTicks, World, testing::TestLevel};
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let mut blaze =
            Entity::by_mob_type(super::super::MobType::Blaze, Vec3::new(0.5, 64.0, 0.5));
        blaze.with_mob(|_, mob| mob.no_ai = true);
        blaze.remaining_fire_ticks = 100;
        let id = world.spawn_entity(blaze);
        assert!(!world.hurt_mob(
            id,
            super::super::DamageSource::environment(super::super::DamageKind::Lava),
            4.0
        ));
        world.tick_entities();
        let blaze = world.entity(id).unwrap();
        assert_eq!(blaze.remaining_fire_ticks, 0);
        assert_eq!(blaze.kind.mob().unwrap().health, 20.0);
    }

    /// `MAGMA_BLOCK.isValidSpawn` 只放行防火的类型。
    ///
    /// `MAGMA_BLOCK.isValidSpawn` only accepts fire-immune types.
    #[test]
    fn magma_blocks_take_fire_immune_spawns() {
        use mc_bamboo_data::registries::entity_type as types;
        let magma = crate::BlockState(mc_bamboo_data::blocks::MAGMA_BLOCK);
        assert!(magma.is_valid_spawn_surface(types::BLAZE));
        assert!(!magma.is_valid_spawn_surface(types::ZOMBIE));
        let stone = crate::BlockState(mc_bamboo_data::blocks::STONE);
        assert!(stone.is_valid_spawn_surface(types::BLAZE));
    }

    #[test]
    fn charged_is_bit_zero() {
        let mut state = BlazeState::default();
        assert_eq!(state.allowed_height_offset, 0.5);
        assert_eq!(state.flags(), 0);
        state.charged = true;
        assert_eq!(state.flags(), 1);
    }
}
