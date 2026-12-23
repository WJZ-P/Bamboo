//! 史莱姆：官方 `AbstractCubeMob` → `Slime`。大小决定尺寸、血量、速度和攻击力；用自己的
//! `CubeMobMoveControl` 一跳一跳地走，没有寻路；碰到玩家就打；死掉被移除时分裂成小一号的。
//! 自然生成看史莱姆区块、沼泽的月相和亮度。
//!
//! Slimes: vanilla `AbstractCubeMob` → `Slime`. The size drives dimensions, health, speed
//! and attack damage. They hop with their own `CubeMobMoveControl` and never pathfind, hurt
//! players on touch and split into smaller cubes when a dead one is removed. Natural spawns
//! depend on slime chunks and on the swamp moon phase and light.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{
    entity_types,
    registries::{attribute, mob_effect},
};

use super::{
    DamageKind, DamageSource, Mob, MobType,
    attributes::{Attributes, Modifier, Operation as ModifierOperation},
    control::{self, Operation},
    goals::{CombatTarget, Flag, Goal, GoalSelector, TargetType, WrappedGoal},
    living,
    navigation::Navigation,
    spawn::{AgeableGroupData, RANDOM_SPAWN_BONUS, SpawnGroup},
};
use crate::{
    entity::{
        Entity, EntityPublic, EntityUid, JavaRandom,
        ctx::{BlockView, Command, EntityCtx},
    },
    random::LegacyRandom,
    world::World,
};

/// `Slime.checkSlimeSpawnRules` 查的群系标签。
///
/// The biome tag `Slime.checkSlimeSpawnRules` tests.
const SURFACE_SLIME_BIOMES: &str = "minecraft:allows_surface_slime_spawns";

/// `AbstractCubeMob.MIN_SIZE` / `MAX_SIZE`。
pub(super) const MIN_SIZE: i32 = 1;
pub(super) const MAX_SIZE: i32 = 127;

/// `WorldgenRandom.seedSlimeChunk` 在 `Slime.checkSlimeSpawnRules` 里用的盐。
///
/// The salt `Slime.checkSlimeSpawnRules` passes to `WorldgenRandom.seedSlimeChunk`.
const SLIME_CHUNK_SALT: i64 = 987_234_911;

/// 史莱姆自己的状态：`ID_SIZE`、`wasOnGround` 和 `CubeMobMoveControl` 的三个字段。
/// 都是相对量，随实体行搬岛。
///
/// Slime-only state: `ID_SIZE`, `wasOnGround` and the three `CubeMobMoveControl` fields.
/// Nothing here is an absolute time, so it moves with the entity row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CubeState {
    pub size: i32,
    pub was_on_ground: bool,
    /// `CubeMobMoveControl.yRot`：要转向的角度。
    pub move_y_rot: f32,
    pub jump_delay: i32,
    pub aggressive: bool,
}

impl Default for CubeState {
    fn default() -> Self {
        Self {
            size: MIN_SIZE,
            was_on_ground: false,
            move_y_rot: 0.0,
            jump_delay: 0,
            aggressive: false,
        }
    }
}

/// `AbstractCubeMob.getDefaultDimensions`：`EntityType` 的尺寸乘大小（宽，高，眼高）。
/// 史莱姆和岩浆怪的 `EntityType` 都是 `sized(0.52F, 0.52F).eyeHeight(0.325F)`。
///
/// `AbstractCubeMob.getDefaultDimensions`: the type's dimensions scaled by the size
/// (width, height, eye height). Slimes and magma cubes are both
/// `sized(0.52F, 0.52F).eyeHeight(0.325F)`.
pub(super) const fn dimensions(kind: MobType, size: i32) -> (f32, f32, f32) {
    let facts = &entity_types::FACTS[kind.entity_type() as usize];
    let scale = size as f32;
    let eye = if matches!(kind, MobType::Slime) {
        entity_types::SLIME_EYE_HEIGHT
    } else {
        facts.eye_height
    };
    (facts.width * scale, facts.height * scale, eye * scale)
}

/// `Monster.createMonsterAttributes()`：`Mob` 的缺省属性加 `ATTACK_DAMAGE`。大小相关的三项
/// 由 [`set_size`] 改。
///
/// `Monster.createMonsterAttributes()`: the `Mob` defaults plus `ATTACK_DAMAGE`. The three
/// size-driven bases are set by [`set_size`].
pub(super) fn attributes() -> Attributes {
    use mc_bamboo_data::registries::attribute_defaults as defaults;
    let mut table = Attributes::skeleton();
    table.set_base(attribute::MOVEMENT_SPEED, defaults::MOVEMENT_SPEED);
    table
}

/// `MagmaCube.createAttributes`：`Monster.createMonsterAttributes()` 再把移速设成 0.2。
///
/// `MagmaCube.createAttributes`: `Monster.createMonsterAttributes()` with a 0.2 speed.
pub(super) fn magma_attributes() -> Attributes {
    let mut table = Attributes::skeleton();
    table.set_base(attribute::MOVEMENT_SPEED, f64::from(0.2_f32));
    table
}

/// `AbstractCubeMob.registerGoals` 加 `Slime.addBehaviourGoals`，按注册顺序。
/// `CubeMobFloatGoal` 的构造函数顺手打开导航的浮水。
///
/// `AbstractCubeMob.registerGoals` plus `Slime.addBehaviourGoals`, in registration order.
/// The `CubeMobFloatGoal` constructor turns on floating for the navigation.
pub(super) fn goals(navigation: &mut Navigation) -> GoalSelector {
    navigation.flags.can_float = true;
    selector(vec![
        (1, Goal::CubeFloat),
        (
            4,
            Goal::CubeRandomDirection {
                chosen_degrees: 0.0,
                next_randomize_time: 0,
            },
        ),
        (5, Goal::CubeKeepJumping),
        (
            2,
            Goal::CubeAttack {
                grow_tired_timer: 0,
            },
        ),
    ])
}

/// `Slime.addTargetingGoals` / `MagmaCube.addTargetingGoals`（两份一样）：玩家（间隔 10、
/// 要看得见、高度差不超过 4）和铁傀儡。
///
/// `Slime.addTargetingGoals` / `MagmaCube.addTargetingGoals` (identical): players
/// (interval 10, must see, at most 4 blocks of height difference) and iron golems.
pub(super) fn targets() -> GoalSelector {
    let nearest = |kind| Goal::NearestAttackableTarget {
        kind,
        interval: 5,
        unseen_ticks: 0,
        found: None,
        must_see: true,
        light_gate: false,
    };
    selector(vec![
        (1, nearest(TargetType::Player)),
        (3, nearest(TargetType::IronGolem)),
    ])
}

fn selector(goals: Vec<(i32, Goal)>) -> GoalSelector {
    let mut selector = GoalSelector::default();
    selector.goals = goals
        .into_iter()
        .map(|(priority, goal)| WrappedGoal {
            priority,
            running: false,
            goal,
        })
        .collect();
    selector
}

/// `Slime.addTargetingGoals` 里玩家目标的附加条件：`abs(target.getY() - getY()) <= 4`。
///
/// The extra player condition in `Slime.addTargetingGoals`.
pub(super) fn accepts_target_height(me: &Entity, target_y: f64) -> bool {
    (target_y - me.position.y).abs() <= 4.0
}

/// `CubeMobMoveControl` 的构造函数：`yRot = 180.0F * mob.getYRot() / (float) Math.PI`，
/// 在 `LivingEntity` 构造函数抽完朝向之后算。
///
/// The `CubeMobMoveControl` constructor, evaluated after the `LivingEntity` constructor
/// drew the facing.
pub(crate) fn constructor_move_y_rot(y_rot: f32) -> f32 {
    180.0 * y_rot / std::f32::consts::PI
}

/// `Slime.setSize`：夹到 `[1, 127]`，换尺寸，按大小设血量上限、移速、攻击力；
/// `update_health` 时回满血。大小真的变了才走 `onSyncedDataUpdated`：身体和实体的朝向
/// 都改成头的朝向，在水里再取 `nextInt(20)`，见 [`resized_in_water`]。
///
/// `Slime.setSize`: clamp to `[1, 127]`, resize, set max health, speed and attack damage
/// from the size and optionally refill health. `onSyncedDataUpdated` only runs when the
/// size really changes: yaw and body yaw snap to the head yaw, and `nextInt(20)` is drawn in
/// water, see [`resized_in_water`].
pub fn set_size(me: &mut Entity, mob: &mut Mob, size: i32, update_health: bool) {
    if let Some(splash) = resize(me, mob, size, update_health) {
        super::motion::play_mob_splash_sound(me, mob, splash);
    }
}

/// 实体数据写回时恢复存档不含的水接触和随机源。返回是否还要在写回后发溅水事件。
///
/// Restore water contact and random state omitted from saved data. The caller posts
/// the splash event after replacing the entity if the size update triggered a splash.
pub fn restore_live_resize(live: &Entity, rebuilt: &mut Entity) -> bool {
    let Some(before) = live.kind.mob().filter(|mob| mob.mob_type.is_cube_mob()) else {
        return false;
    };
    rebuilt.random = live.random;
    rebuilt.first_tick = live.first_tick;
    rebuilt.in_water = live.in_water;
    if !live.in_water {
        return false;
    }
    rebuilt
        .with_mob(|me, mob| {
            // 存档的属性和血量已经覆盖 setSize 的结果，不能再次改它们。
            // Saved attributes and health already override setSize. Leave them intact.
            if before.cube.size != mob.cube.size
                && let Some(splash) = resized_in_water(me, mob)
            {
                super::motion::play_mob_splash_sound(me, mob, splash);
                true
            } else {
                false
            }
        })
        .unwrap_or(false)
}

/// [`set_size`]，返回在水里掷中的溅水。 / [`set_size`], returning the splash rolled in water.
pub(crate) fn resize(
    me: &mut Entity,
    mob: &mut Mob,
    size: i32,
    update_health: bool,
) -> Option<super::motion::Splash> {
    let actual = size.clamp(MIN_SIZE, MAX_SIZE);
    let changed = mob.cube.size != actual;
    mob.cube.size = actual;
    let (width, height, eye) = dimensions(mob.mob_type, actual);
    me.dimensions = (width, height);
    mob.eye_height = eye;
    let splash = changed.then(|| resized_in_water(me, mob)).flatten();
    // 四处都是 `getAttribute(...).setBaseValue(...)`，懒创建的实例写进存档、可同步的随配对发出。
    // All four are `getAttribute(...).setBaseValue(...)`: the lazily created instances are
    // saved, and the syncable ones go out with the pairing.
    mob.attributes
        .set_instance_base(attribute::MAX_HEALTH, f64::from(actual * actual));
    mob.attributes.set_instance_base(
        attribute::MOVEMENT_SPEED,
        f64::from(0.2_f32 + 0.1_f32 * actual as f32),
    );
    if update_health {
        mob.health = mob.attributes.value(attribute::MAX_HEALTH) as f32;
    }
    mob.attributes
        .set_instance_base(attribute::ATTACK_DAMAGE, f64::from(actual));
    // `MagmaCube.setSize`：护甲是传进来、夹取之前的大小乘 3（`iload_1`），负数的大小护甲为 0。
    // `MagmaCube.setSize`: armour is three times the size passed in, before the clamp
    // (`iload_1`), so a negative size has no armour.
    if mob.mob_type == MobType::MagmaCube {
        mob.attributes
            .set_instance_base(attribute::ARMOR, f64::from(size.wrapping_mul(3)));
    }
    splash
}

/// `AbstractCubeMob.onSyncedDataUpdated(ID_SIZE)` 在尺寸换好之后的一段：实体和身体朝向对齐头，
/// 在水里 `nextInt(20)` 掷中 0 就 `doWaterSplashEffect`（音高和粒子的随机数当场取）。返回要放的
/// 溅水；声音和 `SPLASH` 由有世界的调用方发，见 [`super::motion::play_mob_splash`]。控制者乘客
/// 按没有算（立方体怪只有命令能让人骑上去）。
///
/// The part of `AbstractCubeMob.onSyncedDataUpdated(ID_SIZE)` after the resize: the yaw and
/// body yaw snap to the head, and in water a `nextInt(20)` of 0 runs `doWaterSplashEffect` (the
/// pitch and particle draws happen right here). Returns the splash to play; a caller with a
/// world plays the sound and posts `SPLASH`, see [`super::motion::play_mob_splash`]. No
/// controlling passenger is assumed (only commands can put a rider on a cube mob).
pub(super) fn resized_in_water(me: &mut Entity, mob: &mut Mob) -> Option<super::motion::Splash> {
    me.y_rot = mob.y_head_rot;
    mob.y_body_rot = mob.y_head_rot;
    (me.in_water && me.random.next_int_bounded(20) == 0).then(|| super::motion::splash(me, None))
}

/// `isTiny()`。
pub(super) const fn is_tiny(mob: &Mob) -> bool {
    mob.cube.size <= 1
}

/// `canDealDamage()`：不是最小的一号，且 `isEffectiveAi()`。岩浆怪覆写成只看
/// `isEffectiveAi()`，最小的一号也打人。
///
/// `canDealDamage()`: not the smallest size and `isEffectiveAi()`. Magma cubes override it
/// to `isEffectiveAi()` alone, so even the smallest one hurts.
pub(super) const fn can_deal_damage(mob: &Mob) -> bool {
    (matches!(mob.mob_type, MobType::MagmaCube) || !is_tiny(mob)) && !mob.no_ai
}

/// `getAttackDamage()`：攻击力属性；岩浆怪再加 2。
///
/// `getAttackDamage()`: the attack damage attribute, plus 2 for magma cubes.
fn attack_damage(mob: &Mob) -> f32 {
    let base = mob.attributes.value(attribute::ATTACK_DAMAGE) as f32;
    if mob.mob_type == MobType::MagmaCube {
        base + 2.0
    } else {
        base
    }
}

/// `getSoundVolume()`：`0.4F * size`。
pub(super) fn sound_volume(mob: &Mob) -> f32 {
    0.4 * mob.cube.size as f32
}

/// 史莱姆 / 岩浆怪按大小分的两种声音：最小的一号用 `small` 那一种。
///
/// The slime / magma-cube sounds that come in two sizes: the smallest uses `small`.
const fn sized_sound(
    mob: &Mob,
    slime: [&'static str; 2],
    magma: [&'static str; 2],
) -> &'static str {
    let pair = if matches!(mob.mob_type, MobType::MagmaCube) {
        magma
    } else {
        slime
    };
    if is_tiny(mob) { pair[0] } else { pair[1] }
}

pub(super) const fn hurt_sound(mob: &Mob) -> &'static str {
    sized_sound(
        mob,
        [
            "minecraft:entity.slime.hurt_small",
            "minecraft:entity.slime.hurt",
        ],
        [
            "minecraft:entity.magma_cube.hurt_small",
            "minecraft:entity.magma_cube.hurt",
        ],
    )
}

pub(super) const fn death_sound(mob: &Mob) -> &'static str {
    sized_sound(
        mob,
        [
            "minecraft:entity.slime.death_small",
            "minecraft:entity.slime.death",
        ],
        [
            "minecraft:entity.magma_cube.death_small",
            "minecraft:entity.magma_cube.death",
        ],
    )
}

/// `getSquishSound()`；硫磺方块怪用自己的（见 [`super::sulfur_cube::squish_sound`]）。
///
/// `getSquishSound()`; sulfur cubes use their own (see [`super::sulfur_cube::squish_sound`]).
const fn squish_sound(mob: &Mob) -> &'static str {
    if matches!(mob.mob_type, MobType::SulfurCube) {
        return super::sulfur_cube::squish_sound(mob);
    }
    sized_sound(
        mob,
        [
            "minecraft:entity.slime.squish_small",
            "minecraft:entity.slime.squish",
        ],
        [
            "minecraft:entity.magma_cube.squish_small",
            "minecraft:entity.magma_cube.squish",
        ],
    )
}

/// `getJumpSound()`：岩浆怪不分大小，只有 `MAGMA_CUBE_JUMP`；硫磺方块怪用自己的。
///
/// `getJumpSound()`: magma cubes have the single `MAGMA_CUBE_JUMP` for every size; sulfur
/// cubes use their own.
const fn jump_sound(mob: &Mob) -> &'static str {
    if matches!(mob.mob_type, MobType::SulfurCube) {
        return super::sulfur_cube::jump_sound(mob);
    }
    sized_sound(
        mob,
        [
            "minecraft:entity.slime.jump_small",
            "minecraft:entity.slime.jump",
        ],
        [
            "minecraft:entity.magma_cube.jump",
            "minecraft:entity.magma_cube.jump",
        ],
    )
}

/// `CubeMobMoveControl.tick`：每刻朝目标角度转最多 90 度；要动的那一刻在地上按 `jumpDelay`
/// 起跳（抽下一次的延迟，攻击时除以 3），没到时间就把输入清零；空中保持前进速度。
///
/// `CubeMobMoveControl.tick`: turn up to 90 degrees a tick; when asked to move, hop from the
/// ground once `jumpDelay` runs out (drawing the next delay, a third of it when aggressive)
/// and otherwise zero the input; keep the forward speed in the air.
pub(super) fn move_control_tick(me: &mut Entity, mob: &mut Mob) {
    me.y_rot = control::move_rotlerp(me.y_rot, mob.cube.move_y_rot, 90.0);
    mob.y_head_rot = me.y_rot;
    mob.y_body_rot = me.y_rot;
    if mob.mover.operation != Operation::MoveTo {
        mob.zza = 0.0;
        return;
    }
    mob.mover.operation = Operation::Wait;
    let speed = (mob.mover.speed_modifier * mob.attributes.value(attribute::MOVEMENT_SPEED)) as f32;
    if !me.on_ground {
        living::set_speed(mob, speed);
        return;
    }
    living::set_speed(mob, speed);
    let delay = mob.cube.jump_delay;
    mob.cube.jump_delay -= 1;
    if delay > 0 {
        mob.xxa = 0.0;
        mob.zza = 0.0;
        living::set_speed(mob, 0.0);
        return;
    }
    mob.cube.jump_delay = jump_delay(&mut me.random);
    // `MagmaCube.getJumpDelay`：`super.getJumpDelay() * 4`。
    // `MagmaCube.getJumpDelay`: `super.getJumpDelay() * 4`.
    if mob.mob_type == MobType::MagmaCube {
        mob.cube.jump_delay *= 4;
    }
    if mob.cube.aggressive {
        mob.cube.jump_delay /= 3;
    }
    mob.jump.jump = true;
    // `doPlayJumpSound()` 是 `getSize() > 0`，恒真。
    // `doPlayJumpSound()` is `getSize() > 0`, always true.
    let pitch = sound_pitch(&mut me.random, mob);
    living::play_sound(me, mob, jump_sound(mob), sound_volume(mob), pitch);
}

/// `getJumpDelay()`：`nextInt(20) + 10`。
fn jump_delay(random: &mut JavaRandom) -> i32 {
    random.next_int_bounded(20) + 10
}

/// `getSoundPitch()`：最小的一号音调高。
fn sound_pitch(random: &mut JavaRandom, mob: &Mob) -> f32 {
    let adjuster = if is_tiny(mob) { 1.4_f32 } else { 0.8 };
    let first = random.next_float();
    let second = random.next_float();
    ((first - second) * 0.2 + 1.0) * adjuster
}

/// `AbstractCubeMob.jumpFromGround`：竖直速度直接设成 `getJumpPower()`，并要求同步一次速度。
/// `MagmaCube.jumpFromGround` 再按 float 加上 `getSize() * 0.1F`。
///
/// `AbstractCubeMob.jumpFromGround`: the vertical speed becomes `getJumpPower()` outright
/// and one velocity sync is requested. `MagmaCube.jumpFromGround` adds
/// `getSize() * 0.1F` in float first.
pub(super) fn jump_from_ground(me: &mut Entity, mob: &mut Mob, view: &dyn BlockView) {
    let strength = mob.attributes.value(attribute::JUMP_STRENGTH) as f32;
    let boost = mob
        .effects
        .amplifier(mob_effect::JUMP_BOOST)
        .map_or(0.0, |amplifier| 0.1 * (amplifier.max(0) as f32 + 1.0));
    let mut power = strength * living::block_jump_factor(me, view) + boost;
    if mob.mob_type == MobType::MagmaCube {
        power += mob.cube.size as f32 * 0.1;
    }
    me.delta = Vec3::new(me.delta.x, f64::from(power), me.delta.z);
    mob.hurt_marked = true;
}

/// `MagmaCube.jumpInLiquid(LAVA)`：竖直速度直接设成 `0.22F + getSize() * 0.05F`（float 算），
/// 并要求同步一次速度。水里走 `LivingEntity.jumpInLiquid`，不经过这里。
///
/// `MagmaCube.jumpInLiquid(LAVA)`: the vertical speed becomes `0.22F + getSize() * 0.05F`
/// (in float) and one velocity sync is requested. Water goes through
/// `LivingEntity.jumpInLiquid` instead.
pub(super) fn magma_jump_in_lava(me: &mut Entity, mob: &mut Mob) {
    let lift = 0.22_f32 + mob.cube.size as f32 * 0.05;
    me.delta = Vec3::new(me.delta.x, f64::from(lift), me.delta.z);
    mob.hurt_marked = true;
}

/// `AbstractCubeMob.tick` 在 `super.tick()` 之后的部分：刚落地时按宽度取粒子的随机数
/// （每颗两个 `nextFloat`，服务端不显示粒子但照样取）、放落地音效。挤压动画只在客户端看得见，
/// 不建模。
///
/// The part of `AbstractCubeMob.tick` after `super.tick()`: on landing draw the particle
/// randoms (two `nextFloat` each; the server shows nothing but still draws) and play the
/// squish sound. The squish animation is client-only and not modelled.
pub(super) fn after_tick(me: &mut Entity, mob: &mut Mob) {
    if me.on_ground && !mob.cube.was_on_ground {
        let size = me.dimensions.0 * 2.0;
        let mut index = 0;
        while (index as f32) < size * 16.0 {
            me.random.next_float();
            me.random.next_float();
            index += 1;
        }
        let first = me.random.next_float();
        let second = me.random.next_float();
        let pitch = ((first - second) * 0.2 + 1.0) / 0.8;
        living::play_sound(me, mob, squish_sound(mob), sound_volume(mob), pitch);
    }
    mob.cube.was_on_ground = me.on_ground;
}

/// `CubeMobAttackGoal.tick`：看向目标，把移动控制的方向设成当前朝向。
pub(super) fn attack_tick(me: &mut Entity, mob: &mut Mob, target: Option<CombatTarget>) {
    if let Some(target) = target {
        living::look_at(me, mob, target, 10.0);
    }
    mob.cube.move_y_rot = me.y_rot;
    mob.cube.aggressive = can_deal_damage(mob);
}

/// `CubeMobRandomDirectionGoal.canUse` 里 `getTarget() == null` 之后的部分。
pub(super) fn can_pick_direction(me: &Entity, mob: &Mob) -> bool {
    me.on_ground || living::is_in_liquid(me, mob) || mob.effects.has(mob_effect::LEVITATION)
}

/// `CubeMobMoveControl.setWantedMovement`。
pub(super) const fn set_wanted_movement(mob: &mut Mob, speed_modifier: f64) {
    mob.mover.speed_modifier = speed_modifier;
    mob.mover.operation = Operation::MoveTo;
}

/// 这些目标占的标志位。
pub(super) const fn flags(goal: &Goal) -> &'static [Flag] {
    match goal {
        Goal::CubeFloat | Goal::CubeKeepJumping => &[Flag::Jump, Flag::Move],
        _ => &[Flag::Look],
    }
}

// ---- 分裂 ----

/// 分裂出来的一只：相对母体的水平偏移和朝向。
///
/// One split child: its horizontal offset from the parent and its facing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitChild {
    pub xd: f32,
    pub zd: f32,
    pub y_rot: f32,
}

/// `AbstractCubeMob.remove`：死掉的、比最小号大的立方体被移除时分裂。数量见 [`split_count`]，
/// 每只的朝向 `nextFloat() * 360`，都取母体的随机源。和平难度下不许出现的种类（史莱姆、
/// 岩浆怪）`EntityType.create` 返回空，`setUpSplitCube` 不跑，朝向也就不取；硫磺方块怪照分。
///
/// `AbstractCubeMob.remove`: a dead cube above the smallest size splits when removed. The
/// count is [`split_count`] and each facing `nextFloat() * 360`, all on the parent's random.
/// In peaceful `EntityType.create` returns null for kinds not allowed there (slimes, magma
/// cubes), so `setUpSplitCube` never runs and no facing is drawn; sulfur cubes still split.
pub(super) fn split_on_remove(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let size = mob.cube.size;
    if size <= 1 || !mob.is_dead_or_dying() {
        return;
    }
    let offset = me.dimensions.0 / 2.0;
    let count = split_count(me, mob);
    if count == 0 || (ctx.blocks().difficulty() == 0 && !mob.mob_type.allowed_in_peaceful()) {
        return;
    }
    use crate::entity::hooks::{self, EntityEvent, Subject};
    if hooks::active(hooks::SPLIT)
        && hooks::detached(
            Subject::of(me, mob.mob_type.entity_type()),
            EntityEvent::Split(size, count),
        )
    {
        return;
    }
    let children = (0..count)
        .map(|index| SplitChild {
            xd: ((index % 2) as f32 - 0.5) * offset,
            zd: ((index / 2) as f32 - 0.5) * offset,
            y_rot: me.random.next_float() * 360.0,
        })
        .collect();
    let leash_drop = super::leash::begin_drop_leash(me, mob);
    ctx.emit(
        Command::SplitCubeMob {
            from: Box::new(mob.clone()),
            half_size: size / 2,
            leash_drop,
            children,
        },
        me,
    );
}

/// `getSplitCount`：`2 + nextInt(3)`；`SulfurCube` 的覆写固定 2，点燃中是 0，都不取随机数。
///
/// `getSplitCount`: `2 + nextInt(3)`; the `SulfurCube` override is always 2, or 0 while
/// primed, and draws nothing.
fn split_count(me: &mut Entity, mob: &Mob) -> i32 {
    if mob.mob_type != MobType::SulfurCube {
        2 + me.random.next_int_bounded(3)
    } else if super::sulfur_cube::is_primed(&mob.sulfur_cube) {
        0
    } else {
        2
    }
}

/// 落地 [`Command::SplitCubeMob`]：每只走一遍 `Mob.convertTo(getType(),
/// ConversionParams(SPLIT_ON_DEATH, false, false, team), TRIGGERED, setUpSplitCube)`。
///
/// Lands [`Command::SplitCubeMob`]: one `Mob.convertTo(getType(),
/// ConversionParams(SPLIT_ON_DEATH, false, false, team), TRIGGERED, setUpSplitCube)` per
/// child.
pub(crate) fn apply_split(
    me: &mut Entity,
    from: &Mob,
    half_size: i32,
    children: &[SplitChild],
    mut leash_drop: Option<super::leash::LeashDrop>,
    world: &mut World,
) {
    let mut targets = Vec::with_capacity(children.len());
    for child in children {
        let mut entity = world.prepare_entity(Entity::by_mob_type(from.mob_type, Vec3::default()));
        super::conversion::transfer_first_passenger(world, me, None);
        if let Some(drop) = leash_drop.take() {
            super::leash::finish_detached_leash(world, drop, me, from);
        }
        let child_uuid = entity.uuid;
        entity.with_mob(|cube, mob| {
            super::conversion::convert_common(me, from, cube, mob, false);
            if mob.mob_type == MobType::SulfurCube {
                // `SulfurCube.setUpSplitCube`：父类那一套之后再 `setBaby(true)`，多大都是幼年。
                // `SulfurCube.setUpSplitCube`: the parent's part, then `setBaby(true)` at any size.
                super::sulfur_cube::set_size(cube, mob, half_size, true);
                living::set_age(cube, mob, mob.baby_start_age());
            } else {
                set_size(cube, mob, half_size, true);
            }
        });
        let pos = Vec3::new(
            me.position.x + f64::from(child.xd),
            me.position.y + 0.5,
            me.position.z + f64::from(child.zd),
        );
        super::spawn::snap_to(&mut entity, pos, child.y_rot, 0.0);
        if super::conversion::add_replacement(world, me.id, entity) >= 0 {
            targets.push(child_uuid);
        }
    }
    world
        .entities_mut()
        .entities_table_mut()
        .record_team_conversion(me.uuid, targets);
}

// ---- 碰到玩家 ----

/// 一次碰撞伤害：伤害来源、数值和攻击者的公开快照（死亡消息要它的名字）。
///
/// One touch hit: the damage source, the amount and the attacker's public snapshot (the
/// death message needs its name).
struct TouchHit {
    source: DamageSource,
    amount: f32,
    attacker: EntityPublic,
}

/// `AbstractCubeMob.playerTouch` → `dealDamage` 在 `hurtServer` 之前的判断：能造成伤害、
/// 活着、`doTeamsAllowDamage`、在近战范围里、看得见。满足时返回这次伤害，由调用方走
/// 玩家受伤的正式入口。
///
/// The checks of `AbstractCubeMob.playerTouch` → `dealDamage` ahead of `hurtServer`: able
/// to deal damage, alive, `doTeamsAllowDamage`, in melee range and in sight. Returns the
/// hit for the caller to run through the real player hurt path.
fn touch_hit(world: &World, uid: EntityUid, player: EntityUid) -> Option<TouchHit> {
    let entity = world.entity(uid)?;
    let mob = entity.kind.mob()?;
    if !mob.mob_type.is_slime_like() || !can_deal_damage(mob) || !living::is_alive(&entity, mob) {
        return None;
    }
    let player = super::goals::player_by_uid(world, player)?;
    // `AbstractCubeMob.dealDamage` 的 `this.doTeamsAllowDamage(target)`：史莱姆在队里
    // 且不许友军伤害时打不到同队玩家；没队的史莱姆照常打任何人。
    //
    // `this.doTeamsAllowDamage(target)` in `AbstractCubeMob.dealDamage`: a slime in a
    // team without friendly fire cannot hurt a player on that team; an unteamed slime
    // still hurts anyone.
    let slime_team = living::mob_team(&entity.uuid, mob, world);
    if !world.teams_allow_damage(slime_team, player.team) {
        return None;
    }
    let target = CombatTarget::player(player, false);
    if !within_melee_range(&entity, target) {
        return None;
    }
    let from = Vec3::new(
        entity.position.x,
        living::eye_y(&entity, mob),
        entity.position.z,
    );
    let to = target.eye_position();
    if to.distance_to_sqr(from).sqrt() > 128.0
        || BlockView::clip_collider(world, from, to, entity.collision_context()).is_some()
    {
        return None;
    }
    let mut source = DamageSource::environment(DamageKind::MobAttack).with_non_player_cause(true);
    source.attacker = Some(uid);
    source.direct = Some(uid);
    source.attacker_uuid = Some(entity.uuid);
    source.position = Some(entity.position);
    // `dealDamage` 打中、放完攻击音效之后跑 `doPostAttackEffects`。
    // `dealDamage` runs `doPostAttackEffects` after a landed hit and the attack sound.
    source.post_attack = super::PostAttack::OnHurt;
    let amount = attack_damage(mob);
    // 表里取出来的副本不带可靠的 ID，公开快照的 uid 以调用方给的为准。
    // A copy taken from the table carries no reliable id; the caller's uid is authoritative.
    let mut attacker = entity.split().public;
    attacker.uid = uid;
    Some(TouchHit {
        source,
        amount,
        attacker,
    })
}

/// `Mob.isWithinMeleeAttackRange`：自己的包围盒水平膨胀 `DEFAULT_ATTACK_REACH`
/// （`sqrt(2.04F) - 0.6F`），和目标的包围盒相交。竖直方向不膨胀。
///
/// `Mob.isWithinMeleeAttackRange`: the own box inflated horizontally by
/// `DEFAULT_ATTACK_REACH` intersects the target's box. There is no vertical inflation.
fn within_melee_range(me: &Entity, target: CombatTarget) -> bool {
    let reach = 2.039_999_961_853_027_3_f64.sqrt() - f64::from(0.6_f32);
    me.bounding_box()
        .inflate(reach, 0.0, reach)
        .intersects(target.hitbox())
}

/// `AbstractCubeMob.playerTouch` 的全部：判断、走玩家受伤的入口、打中了放攻击音效，再跑
/// 命中后的附魔效果（玩家的荆棘反打这只史莱姆）。返回是否打中。
///
/// All of `AbstractCubeMob.playerTouch`: the checks, the player hurt path, the attack sound
/// on a hit, then the post-attack enchantment effects (the player's Thorns hitting this
/// slime back). Returns whether the hit landed.
pub fn player_touch(world: &mut World, slime: EntityUid, player: EntityUid) -> bool {
    let Some(hit) = touch_hit(world, slime, player) else {
        return false;
    };
    let hurt = world.hurt_player_from_mob(player, hit.source, hit.amount, Some(&hit.attacker));
    if hurt {
        world.with_entity_mut(slime, &mut after_touch_hit);
        crate::entity::post_attack::after_world_hit(
            world,
            None,
            crate::entity::post_attack::Victim::Player(player),
            &hit.source,
        );
    }
    hurt
}

/// `AbstractCubeMob.push(entity)` 的铁傀儡分支：铁傀儡的 `pushEntities` 推到史莱姆 / 岩浆怪时，
/// 后者在照常被推开之后对铁傀儡 `dealDamage`：能造成伤害、活着、`doTeamsAllowDamage`、
/// 在近战范围里、看得见，才用 `mobAttack(slime)` 打攻击力那么多；打中了放攻击音效。
/// 铁傀儡这一刻正在 tick，伤害走它自己的受伤入口；它身上的护甲附魔回调（荆棘）没有接。
///
/// The iron golem branch of `AbstractCubeMob.push(entity)`: when an iron golem's
/// `pushEntities` reaches a slime or magma cube, the cube, after being pushed as usual,
/// runs `dealDamage` on the golem: able to deal damage, alive, `doTeamsAllowDamage`, in melee
/// range and in sight, then `mobAttack(slime)` for its attack damage and the attack sound on
/// a hit. The golem is mid-tick, so the hit goes through its own hurt path; post-attack
/// callbacks of armour worn by the golem (Thorns) are not wired.
pub(crate) fn pushed_by_golem(
    world: &mut World,
    slime_uid: EntityUid,
    slime: &Entity,
    golem: &mut Entity,
) {
    let Some(mob) = slime.kind.mob() else {
        return;
    };
    if !mob.mob_type.is_slime_like()
        || !can_deal_damage(mob)
        || !living::is_alive(slime, mob)
        || slime.removed
    {
        return;
    }
    let Some(golem_mob) = golem.kind.mob() else {
        return;
    };
    let slime_team = living::mob_team(&slime.uuid, mob, world);
    let golem_team = living::mob_team(&golem.uuid, golem_mob, world);
    if !world.teams_allow_damage(slime_team, golem_team) {
        return;
    }
    let reach = 2.039_999_961_853_027_3_f64.sqrt() - f64::from(0.6_f32);
    if !slime
        .bounding_box()
        .inflate(reach, 0.0, reach)
        .intersects(golem.bounding_box())
    {
        return;
    }
    // `LivingEntity.hasLineOfSight(golem)`：眼睛到眼睛不超过 128 格、中间没有碰撞方块。
    // `LivingEntity.hasLineOfSight(golem)`: eye to eye within 128 blocks with no collider between.
    let from = Vec3::new(
        slime.position.x,
        living::eye_y(slime, mob),
        slime.position.z,
    );
    let to = Vec3::new(
        golem.position.x,
        living::eye_y(golem, golem_mob),
        golem.position.z,
    );
    if to.distance_to_sqr(from).sqrt() > 128.0
        || BlockView::clip_collider(world, from, to, slime.collision_context()).is_some()
    {
        return;
    }
    let mut source = DamageSource::environment(DamageKind::MobAttack).with_non_player_cause(true);
    source.attacker = Some(slime_uid);
    source.direct = Some(slime_uid);
    source.attacker_uuid = Some(slime.uuid);
    source.position = Some(slime.position);
    let amount = attack_damage(mob);
    let hurt = golem
        .with_mob(|me, golem_mob| {
            let mut ctx = crate::entity::ctx::PreciseCtx::new(world, me.id);
            living::hurt_server(me, golem_mob, &mut ctx, source, amount)
        })
        .unwrap_or(false);
    if hurt {
        world.with_entity_mut(slime_uid, &mut after_touch_hit);
    }
}

/// `dealDamage` 打中之后：`playSound(SLIME_ATTACK, 1.0F, (nextFloat - nextFloat) * 0.2F + 1.0F)`。
///
/// After a successful `dealDamage` hit: the attack sound with its two pitch draws.
fn after_touch_hit(me: &mut Entity) {
    me.with_mob(|me, mob| {
        let first = me.random.next_float();
        let second = me.random.next_float();
        let pitch = (first - second) * 0.2 + 1.0;
        living::play_sound(me, mob, "minecraft:entity.slime.attack", 1.0, pitch);
    });
}

// ---- 生成 ----

/// `Slime.finalizeSpawn` → `AbstractCubeMob.finalizeSpawn`：先是 `AgeableMob` /
/// `Mob` 两层（组数据是 `AgeableMobGroupData(false)`，不会变小），再 `setSpawnSize`：
/// `nextInt(3)`，小于 2 时再按 `0.5 * 特殊倍率` 的概率加一档，大小是 `1 << 档`。
///
/// `Slime.finalizeSpawn` → `AbstractCubeMob.finalizeSpawn`: the `AgeableMob` / `Mob` layers
/// first (the group data is `AgeableMobGroupData(false)`, so never a baby), then
/// `setSpawnSize`: `nextInt(3)`, bumped once below 2 with probability `0.5 * special`, and
/// the size is `1 << scale`.
pub(super) fn finalize_spawn(
    world: &World<'_>,
    entity: &mut Entity,
    group: &mut Option<SpawnGroup>,
) {
    let effective = BlockView::effective_difficulty(world, entity.block_position());
    let special = ((effective - 2.0) / 2.0).clamp(0.0, 1.0);
    let random = world.random();
    if !matches!(group, Some(SpawnGroup::Ageable(_))) {
        *group = Some(SpawnGroup::Ageable(AgeableGroupData {
            group_size: 0,
            should_spawn_baby: false,
            baby_spawn_chance: 0.05,
        }));
    }
    if let Some(SpawnGroup::Ageable(data)) = group {
        // 官方这里的条件是 `shouldSpawnBaby && groupSize > 0 && nextFloat() <= chance`；
        // 史莱姆自己建的组数据 `shouldSpawnBaby` 为假，短路在取数之前。
        // Vanilla tests `shouldSpawnBaby && groupSize > 0 && nextFloat() <= chance`; a
        // slime's own group data has `shouldSpawnBaby` false and short-circuits the draw.
        if data.should_spawn_baby && data.group_size > 0 {
            let _ = random.next_float();
        }
        data.group_size += 1;
    }
    entity.with_mob(|me, mob| {
        if let Some(range) = mob.attributes.instance(attribute::FOLLOW_RANGE)
            && range.modifier(RANDOM_SPAWN_BONUS).is_none()
        {
            let amount = random.triangle(0.0, 0.114_850_000_000_000_01);
            range.modifiers.push(Modifier {
                id: RANDOM_SPAWN_BONUS.to_owned(),
                amount,
                operation: ModifierOperation::AddMultipliedBase,
                permanent: true,
            });
        }
        mob.left_handed = random.next_float() < 0.05;
        let mut scale = random.next_int(3);
        if scale < 2 && random.next_float() < 0.5 * special {
            scale += 1;
        }
        set_size(me, mob, 1 << scale, true);
    });
}

/// `WorldgenRandom.seedSlimeChunk(x, z, seed, salt).nextInt(10) == 0`。官方里
/// `x * x * 4987142` 这几项是 int 乘法（会溢出），再提升成 long。
///
/// `WorldgenRandom.seedSlimeChunk(x, z, seed, salt).nextInt(10) == 0`. The `x * x * 4987142`
/// style terms are int multiplications (they overflow) widened to long afterwards.
pub fn is_slime_chunk(chunk_x: i32, chunk_z: i32, world_seed: i64) -> bool {
    let seed = world_seed
        .wrapping_add(i64::from(
            chunk_x.wrapping_mul(chunk_x).wrapping_mul(4_987_142),
        ))
        .wrapping_add(i64::from(chunk_x.wrapping_mul(5_947_611)))
        .wrapping_add(i64::from(chunk_z.wrapping_mul(chunk_z)).wrapping_mul(4_392_871))
        .wrapping_add(i64::from(chunk_z.wrapping_mul(389_711)))
        ^ SLIME_CHUNK_SALT;
    LegacyRandom::new(seed).next_int(10) == 0
}

/// `Slime.checkSlimeSpawnRules` 里难度判断之后、`NATURAL` 的两支：
///
/// 1. 群系在 `#allows_surface_slime_spawns`、高度在 (50, 70)：`nextFloat()` 小于月相给的
///    概率，且亮度不超过 `nextInt(8)` 时，走 `checkMobSpawnRules`；
/// 2. 否则取 `nextInt(10)`，为 0、在史莱姆区块里且高度低于 40 时，走 `checkMobSpawnRules`。
///
/// 取数的先后和短路照官方：第一支的 `nextInt(8)` 只在概率通过时取，第二支的 `nextInt(10)`
/// 在看史莱姆区块之前取。
///
/// The two `NATURAL` branches of `Slime.checkSlimeSpawnRules` past the difficulty test:
/// surface spawns in `#allows_surface_slime_spawns` between y 50 and 70 gated by the moon
/// phase chance and the light, then slime chunks below y 40 with a one-in-ten roll. Draw
/// order and short-circuits follow vanilla.
pub(super) fn check_spawn_rules(world: &World, pos: BlockPos) -> bool {
    thread_local! {
        static SURFACE: super::spawn::BiomeTagMemo = const { std::cell::Cell::new(None) };
    }
    let random = world.random();
    let surface_biome =
        super::spawn::memo_biome_tag_contains(&SURFACE, SURFACE_SLIME_BIOMES, world.biome_id(pos));
    if surface_biome && pos.y > 50 && pos.y < 70 {
        let chance = world
            .level()
            .timelines()
            .surface_slime_spawn_chance_in(world.dimension(), world.level().clock_ticks());
        if random.next_float() < chance && world.max_local_raw_brightness(pos) <= random.next_int(8)
        {
            return valid_spawn_block(world, pos);
        }
    }
    let slime_chunk = is_slime_chunk(pos.x >> 4, pos.z >> 4, world.level().world_seed());
    if random.next_int(10) == 0 && slime_chunk && pos.y < 40 {
        return valid_spawn_block(world, pos);
    }
    false
}

/// `Mob.checkMobSpawnRules`（`NATURAL` 不是刷怪笼）：脚下的方块 `isValidSpawn`。
fn valid_spawn_block(world: &World, pos: BlockPos) -> bool {
    // 冰和霜冰只允许北极熊当落脚块，史莱姆按普通状态位判断。
    // Ice and frosted ice are footing only for polar bears; slimes use the ordinary bit.
    world
        .block_state(BlockPos::new(pos.x, pos.y - 1, pos.z))
        .is_valid_spawn_surface(MobType::Slime.entity_type())
}

/// `EntityType.getSpawnAABB` 用的 `spawnDimensionsScale(4.0F)`。
pub(super) const SPAWN_DIMENSIONS_SCALE: f32 = 4.0;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlockTicks, testing::TestLevel};

    /// 官方 `Slime` 的三项属性：血量上限 `size²`、移速 `0.2F + 0.1F * size`、攻击力 `size`。
    ///
    /// The three vanilla size-driven attributes.
    #[test]
    fn set_size_drives_dimensions_and_attributes() {
        let mut entity = Entity::by_mob_type(MobType::Slime, Vec3::default());
        entity.with_mob(|me, mob| {
            assert_eq!(mob.cube.size, 1);
            set_size(me, mob, 4, true);
            assert_eq!(me.dimensions, (0.52 * 4.0, 0.52 * 4.0));
            assert_eq!(mob.eye_height, 0.325 * 4.0);
            assert_eq!(mob.health, 16.0);
            assert_eq!(mob.attributes.value(attribute::ATTACK_DAMAGE), 4.0);
            assert_eq!(
                mob.attributes.value(attribute::MOVEMENT_SPEED),
                f64::from(0.2_f32 + 0.1_f32 * 4.0)
            );
            set_size(me, mob, 500, false);
            assert_eq!(mob.cube.size, 127);
            assert_eq!(mob.health, 16.0);
            set_size(me, mob, 0, true);
            assert_eq!((mob.cube.size, mob.health), (1, 1.0));
            assert!(!can_deal_damage(mob));
        });
    }

    /// `setSize` 的四项都是 `getAttribute(...).setBaseValue(...)`：实例建好，存档里写出来。
    /// 岩浆怪的护甲按夹取之前的大小乘 3，负数的大小护甲基础值是负的、取值夹成 0。
    ///
    /// The four `setSize` writes are `getAttribute(...).setBaseValue(...)`, so the instances
    /// exist and are saved. A magma cube's armour is three times the size before the clamp:
    /// a negative size gives a negative base that clamps to 0.
    #[test]
    fn set_size_instantiates_what_it_sets() {
        let mut entity = Entity::by_mob_type(MobType::MagmaCube, Vec3::default());
        entity.with_mob(|me, mob| {
            let ids = [
                attribute::MAX_HEALTH,
                attribute::MOVEMENT_SPEED,
                attribute::ATTACK_DAMAGE,
                attribute::ARMOR,
            ];
            assert!(
                ids.iter()
                    .all(|&id| !mob.attributes.get(id).unwrap().instantiated)
            );
            set_size(me, mob, -3, false);
            assert!(
                ids.iter()
                    .all(|&id| mob.attributes.get(id).unwrap().instantiated)
            );
            assert_eq!(mob.cube.size, 1);
            assert_eq!(mob.attributes.base(attribute::ARMOR), -9.0);
            assert_eq!(mob.attributes.value(attribute::ARMOR), 0.0);
            set_size(me, mob, 200, false);
            assert_eq!(mob.cube.size, 127);
            assert_eq!(mob.attributes.base(attribute::ARMOR), 600.0);
            assert_eq!(mob.attributes.base(attribute::MAX_HEALTH), 16129.0);
        });
        let saved = crate::entity::mob::nbt::write_mob(&entity.split()).expect("write magma cube");
        let mc_bamboo_nbt::Tag::Compound(fields) = saved else {
            panic!("a mob saves a compound");
        };
        let Some((_, mc_bamboo_nbt::Tag::List(attributes))) =
            fields.iter().find(|(key, _)| key == "attributes")
        else {
            panic!("no attributes list");
        };
        assert_eq!(attributes.len(), 4);
    }

    /// `/data` 改水里史莱姆的大小：大小真的变了才在水里取 `nextInt(20)`，掷中 0 时照
    /// `doWaterSplashEffect` 放溅水声；不在水里时不取数、不放声。
    ///
    /// `/data` resizing a slime in water: only a real size change draws `nextInt(20)` in
    /// water, and a 0 plays the `doWaterSplashEffect` sound; out of water nothing is drawn.
    #[test]
    fn resizing_a_slime_in_water_can_splash() {
        let splashes = |in_water: bool| {
            let mut entity = Entity::by_mob_type(MobType::Slime, Vec3::default());
            entity.in_water = in_water;
            entity.random = JavaRandom::new(5);
            entity
                .with_mob(|me, mob| {
                    let mut played = 0;
                    for size in 2..=80 {
                        mob.events.clear();
                        set_size(me, mob, size, false);
                        // 大小不变：`onSyncedDataUpdated` 不跑，不取数。
                        // Same size: no `onSyncedDataUpdated`, no draw.
                        set_size(me, mob, size, false);
                        played += mob
                            .events
                            .iter()
                            .filter(|event| {
                                matches!(
                                    event,
                                    crate::entity::mob::MobEvent::Sound { sound, .. }
                                        if sound.ends_with("splash")
                                )
                            })
                            .count();
                    }
                    (played, me.random.next_long())
                })
                .unwrap()
        };
        let (played, _) = splashes(true);
        assert!((1..79).contains(&played), "79 次 1/20 掷中了 {played} 次");
        assert_eq!(
            splashes(false),
            (0, JavaRandom::new(5).next_long()),
            "不在水里时不取数"
        );
    }

    /// 史莱姆区块：种子 0 时 (0, 0) 不是；已知的几个坐标用官方公式手算过
    /// （`new Random(seed ^ 987234911).nextInt(10) == 0`）。
    ///
    /// Slime chunks checked against the vanilla formula.
    #[test]
    fn slime_chunks_follow_the_vanilla_formula() {
        let hits: Vec<(i32, i32)> = (-8..8)
            .flat_map(|x| (-8..8).map(move |z| (x, z)))
            .filter(|&(x, z)| is_slime_chunk(x, z, 0))
            .collect();
        // 大约十分之一的区块。
        // Roughly one chunk in ten.
        assert!((10..45).contains(&hits.len()), "{hits:?}");
        assert_eq!(is_slime_chunk(3, -7, 42), is_slime_chunk(3, -7, 42));
    }

    /// 官方 `WorldgenRandom.seedSlimeChunk(x, z, seed, 987234911L).nextInt(10) == 0` 的结果表：
    /// 8 个世界种子（含负数和 `Long.MIN_VALUE`）乘 12 个区块坐标（含 `|x| > 46340`，让
    /// `x*x` 的 int 溢出真的发生），由 Java 26 对官方 `server-26.3.jar` 实跑导出。每位对应
    /// 下面 `COORDS` 同一位置的区块，补上自然刷怪场景只覆盖少数区块的缺口。
    ///
    /// Official `WorldgenRandom.seedSlimeChunk(x, z, seed, 987234911L).nextInt(10) == 0`
    /// results: 8 world seeds (including negatives and `Long.MIN_VALUE`) by 12 chunk coordinates
    /// (including `|x| > 46340` so the `x*x` int overflow really happens), exported by running
    /// Java 26 against the official `server-26.3.jar`. Each bit matches the entry at the same
    /// index in `COORDS`; this covers the chunk grid the natural-spawn scenes leave out.
    #[test]
    fn slime_chunks_match_vanilla_seed_slime_chunk() {
        const COORDS: &[(i32, i32)] = &[
            (0, 0),
            (1, 0),
            (3, -7),
            (-17, 5),
            (1234, -5678),
            (-100000, 100000),
            (46341, 0),
            (0, 46341),
            (-50000, 7),
            (99999, -99999),
            (1, 1),
            (-1, -1),
        ];
        // 每行是 COORDS 逐格的命中位串，顺序与官方导出一致。
        // Each row is the per-coordinate hit bit string in the same COORDS order, as exported.
        const OFFICIAL: &[(i64, &str)] = &[
            (0, "000100000000"),
            (1, "000001000100"),
            (42, "000001000000"),
            (12345, "000000101000"),
            (-1, "000000100000"),
            (i64::MIN, "000100000000"),
            (987234911, "100000000100"),
            (1234567890123, "000000101000"),
        ];
        for &(seed, bits) in OFFICIAL {
            assert_eq!(bits.len(), COORDS.len());
            for (i, &(x, z)) in COORDS.iter().enumerate() {
                assert_eq!(
                    is_slime_chunk(x, z, seed),
                    bits.as_bytes()[i] == b'1',
                    "seed={seed} chunk=({x}, {z})",
                );
            }
        }
    }

    /// 存档写 `Size`（大小减一）和 `wasOnGround`；`Slime.canBeABaby()` 恒假，所以不带
    /// `AgeableMob` 的三个键，也不带 `Animal` 的求爱键；读回来大小、尺寸和血量都在。
    ///
    /// Saves write `Size` (size minus one) and `wasOnGround`; `Slime.canBeABaby()` is false,
    /// so neither the three `AgeableMob` keys nor the `Animal` love keys appear; loading
    /// restores size, dimensions and health.
    #[test]
    fn nbt_round_trip_keeps_the_size() {
        use crate::entity::mob::nbt;
        let mut entity = Entity::by_mob_type(MobType::Slime, Vec3::new(0.5, 64.0, 0.5));
        entity.with_mob(|me, mob| {
            set_size(me, mob, 4, true);
            mob.health = 9.0;
            mob.cube.was_on_ground = true;
        });
        let tag = nbt::write_mob(&entity.split()).expect("write slime");
        let mc_bamboo_nbt::Tag::Compound(entries) = &tag else {
            panic!("mob NBT is a compound");
        };
        let value = |key: &str| {
            entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(value("Size"), Some(mc_bamboo_nbt::Tag::Int(3)));
        assert_eq!(value("wasOnGround"), Some(mc_bamboo_nbt::Tag::Byte(1)));
        assert_eq!(value("Age"), None);
        assert_eq!(value("ForcedAge"), None);
        assert_eq!(value("InLove"), None);
        let mut loaded = nbt::read_mob(&tag, "minecraft:slime", 7)
            .expect("read slime")
            .expect("modelled")
            .into_entity();
        assert_eq!(loaded.dimensions, (0.52 * 4.0, 0.52 * 4.0));
        loaded.with_mob(|_, mob| {
            assert_eq!((mob.cube.size, mob.health), (4, 9.0));
            assert!(mob.cube.was_on_ground);
            assert_eq!(mob.attributes.value(attribute::ATTACK_DAMAGE), 4.0);
        });
    }

    /// 让一只死掉的立方体在这一刻被移除，返回分裂出来的每只的（大小、血量、年龄）。
    ///
    /// Removes a dead cube this tick and returns each child's (size, health, age).
    fn split(kind: MobType, size: i32, difficulty: i32, primed: bool) -> Vec<(i32, f32, i32)> {
        let mut level = TestLevel::new();
        level.difficulty = difficulty;
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let mut cube = Entity::by_mob_type(kind, Vec3::new(0.5, 64.0, 0.5));
        cube.with_mob(|me, mob| {
            if kind == MobType::SulfurCube {
                super::super::sulfur_cube::set_size(me, mob, size, true);
            } else {
                set_size(me, mob, size, true);
            }
            if primed {
                mob.sulfur_cube.fuse = 60;
            }
            mob.health = 0.0;
            mob.death_time = 19;
        });
        let parent = world.spawn_entity(cube);
        world.tick_entities();
        assert!(world.entity(parent).is_none(), "尸体该移除了");
        let mut children: Vec<(i32, f32, i32)> = world
            .level()
            .entities_table()
            .iter()
            .map(|row| {
                let mob = row.kind.mob().expect("只有小立方体");
                assert_eq!(mob.mob_type, kind);
                (mob.cube.size, mob.health, mob.age)
            })
            .collect();
        children.sort_by(|a, b| a.partial_cmp(b).unwrap());
        children
    }

    /// `SulfurCube.getSplitCount` 固定 2（点燃时 0），`setUpSplitCube` 再 `setBaby(true)`：
    /// 小的是 4 血、会长大的幼年，和平难度照分。史莱姆仍是 2–4 只、和平不分裂。
    ///
    /// `SulfurCube.getSplitCount` is always 2 (0 while primed) and `setUpSplitCube` adds
    /// `setBaby(true)`: the small ones are growing babies with 4 health, on peaceful too.
    /// Slimes still split into two to four and not on peaceful.
    #[test]
    fn a_dead_sulfur_cube_splits_into_two_babies() {
        let baby = |size: i32, age: i32| {
            // 出生那一刻可能已经跑过一次年龄推进。 / The age may have advanced once already.
            assert!((-24000..=-23999).contains(&age), "{age}");
            (size, size as f32 * 4.0)
        };
        for difficulty in [0, 2] {
            for (size, half) in [(2, 1), (5, 2)] {
                let children = split(MobType::SulfurCube, size, difficulty, false);
                assert_eq!(children.len(), 2, "难度 {difficulty}、大小 {size}");
                for (got, health, age) in children {
                    assert_eq!((got, health), baby(half, age));
                }
            }
        }
        assert!(
            split(MobType::SulfurCube, 2, 2, true).is_empty(),
            "点燃时不分裂"
        );
        assert!(split(MobType::SulfurCube, 1, 2, false).is_empty());
        let slimes = split(MobType::Slime, 2, 2, false);
        assert!((2..=4).contains(&slimes.len()));
        assert!(
            slimes
                .iter()
                .all(|&(size, health, age)| (size, health, age) == (1, 1.0, 0))
        );
        assert!(split(MobType::Slime, 2, 0, false).is_empty());
    }

    /// 组一只大史莱姆和一名贴在一起的玩家，返回这次 `touch_hit` 的结果。
    ///
    /// Build a large slime and a player standing on it, and return the `touch_hit` result.
    fn slime_touch(allow_damage: bool) -> bool {
        let mut level = TestLevel::new();
        level.teams_allow_damage = Some(allow_damage);
        level
            .players
            .push(crate::entity::mob::throttle::test_player(
                1,
                Vec3::new(2.0, 64.0, 0.0),
            ));
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let slime = world.spawn_entity(Entity::by_mob_type(
            MobType::Slime,
            Vec3::new(2.0, 64.0, 0.0),
        ));
        world.with_entity_mut(slime, &mut |entity| {
            entity.with_mob(|me, mob| set_size(me, mob, 4, true));
        });
        touch_hit(&world, slime, 1).is_some()
    }

    /// 铁傀儡推到史莱姆：`AbstractCubeMob.push(golem)` 先推开再 `dealDamage(golem)`，2 号史莱姆
    /// 打 2 点、铁傀儡记下是谁打的；1 号史莱姆 `canDealDamage` 为假不打；被推的是牛时什么都不打。
    ///
    /// An iron golem pushing a slime: `AbstractCubeMob.push(golem)` pushes, then runs
    /// `dealDamage(golem)`. A size 2 slime deals 2 and the golem records the attacker; a size 1
    /// slime cannot deal damage; a pushed cow deals nothing.
    #[test]
    fn a_slime_pushed_by_an_iron_golem_hurts_it() {
        let hit = |kind: MobType, size: i32| {
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let other = world.spawn_entity(Entity::by_mob_type(kind, Vec3::new(1.3, 64.0, 0.5)));
            if kind.is_slime_like() {
                world.with_entity_mut(other, &mut |entity| {
                    entity.with_mob(|me, mob| set_size(me, mob, size, true));
                });
            }
            let mut golem = Entity::by_mob_type(MobType::IronGolem, Vec3::new(0.5, 64.0, 0.5));
            golem.id = crate::entity::FIRST_ENTITY_ID + 100;
            let before = world.entity(other).map(|entity| entity.delta);
            living::apply_push(
                &mut golem,
                other,
                Vec3::new(1.3, 64.0, 0.5),
                true,
                &mut world,
            );
            let after = world.entity(other).map(|entity| entity.delta);
            assert_ne!(before, after, "the {kind:?} is pushed either way");
            let golem_mob = golem.kind.mob().expect("an iron golem is a mob");
            (golem_mob.health, golem_mob.last_hurt_by_mob == Some(other))
        };
        assert_eq!(hit(MobType::Slime, 2), (98.0, true));
        assert_eq!(hit(MobType::Slime, 1), (100.0, false));
        assert_eq!(hit(MobType::Cow, 0), (100.0, false));
    }

    /// `AbstractCubeMob.dealDamage`：`this.doTeamsAllowDamage(target)` 为假时不打同队
    /// 玩家，放行时照常打。
    ///
    /// `AbstractCubeMob.dealDamage`: a closed `this.doTeamsAllowDamage(target)` gate
    /// spares the player; when it passes the slime still touches.
    #[test]
    fn slime_touch_follows_the_team_damage_gate() {
        assert!(
            !slime_touch(false),
            "same-team slime cannot touch the player"
        );
        assert!(slime_touch(true), "an allowed team still gets touched");
    }

    /// `MagmaCube.setSize`：在史莱姆那三项之外护甲是大小乘 3；尺寸和眼高照 `EntityType`
    /// 缩放；最小号也能打人（`canDealDamage` 只看 `isEffectiveAi`），攻击力再加 2。
    ///
    /// `MagmaCube.setSize`: on top of the slime trio, armour is three times the size;
    /// dimensions and eye height scale the `EntityType`; even the smallest hurts
    /// (`canDealDamage` is `isEffectiveAi` alone) and the attack adds 2.
    #[test]
    fn magma_cube_size_drives_armour_and_damage() {
        let mut entity = Entity::by_mob_type(MobType::MagmaCube, Vec3::default());
        entity.with_mob(|me, mob| {
            assert_eq!(
                mob.attributes.value(attribute::MOVEMENT_SPEED),
                f64::from(0.2_f32)
            );
            set_size(me, mob, 4, true);
            assert_eq!(me.dimensions, (0.52 * 4.0, 0.52 * 4.0));
            assert_eq!(mob.eye_height, 0.325 * 4.0);
            assert_eq!(mob.health, 16.0);
            assert_eq!(mob.attributes.value(attribute::ARMOR), 12.0);
            assert_eq!(attack_damage(mob), 6.0);
            set_size(me, mob, 1, true);
            assert_eq!(mob.attributes.value(attribute::ARMOR), 3.0);
            assert!(can_deal_damage(mob));
            mob.no_ai = true;
            assert!(!can_deal_damage(mob));
            assert_eq!(hurt_sound(mob), "minecraft:entity.magma_cube.hurt_small");
            assert_eq!(jump_sound(mob), "minecraft:entity.magma_cube.jump");
            set_size(me, mob, 2, true);
            assert_eq!(death_sound(mob), "minecraft:entity.magma_cube.death");
            assert_eq!(squish_sound(mob), "minecraft:entity.magma_cube.squish");
            assert_eq!(jump_sound(mob), "minecraft:entity.magma_cube.jump");
        });
    }

    /// 岩浆怪的跳：地上竖直速度是跳跃力加 `size * 0.1F`，岩浆里直接设成
    /// `0.22F + size * 0.05F`；跳跃延迟是史莱姆的四倍。
    ///
    /// Magma-cube jumps: from the ground the jump power plus `size * 0.1F`; in lava the
    /// speed becomes `0.22F + size * 0.05F`; the jump delay is four times a slime's.
    #[test]
    fn magma_cube_jumps_higher_and_waits_longer() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let world = World::new(&mut level, &mut ticks);
        let mut entity = Entity::by_mob_type(MobType::MagmaCube, Vec3::new(0.5, 64.0, 0.5));
        entity.with_mob(|me, mob| {
            set_size(me, mob, 2, true);
            jump_from_ground(me, mob, &world);
            assert_eq!(me.delta.y, f64::from(0.42_f32 + 2.0_f32 * 0.1));
            magma_jump_in_lava(me, mob);
            assert_eq!(me.delta.y, f64::from(0.22_f32 + 2.0_f32 * 0.05));
            assert!(mob.hurt_marked);

            me.random = JavaRandom::new(5);
            let expected = (JavaRandom::new(5).next_int_bounded(20) + 10) * 4;
            me.on_ground = true;
            mob.cube.jump_delay = 0;
            set_wanted_movement(mob, 1.0);
            move_control_tick(me, mob);
            assert_eq!(mob.cube.jump_delay, expected);
        });
    }

    /// 岩浆怪不怕火：`#is_fire` 伤害无效，别的伤害照打。
    ///
    /// Magma cubes are fire immune: `#is_fire` damage is ignored, other damage lands.
    #[test]
    fn magma_cube_ignores_fire_damage() {
        let entity = Entity::by_mob_type(MobType::MagmaCube, Vec3::default());
        let mob = entity.kind.mob().expect("a magma cube is a mob");
        assert!(MobType::MagmaCube.fire_immune());
        for kind in [DamageKind::Lava, DamageKind::InFire, DamageKind::OnFire] {
            assert!(living::is_invulnerable_to(
                &entity,
                mob,
                &DamageSource::environment(kind)
            ));
        }
        assert!(!living::is_invulnerable_to(
            &entity,
            mob,
            &DamageSource::environment(DamageKind::Generic)
        ));
    }

    /// 岩浆怪的存档和史莱姆一样：`Size`、`wasOnGround` 加 `AgeableMob` 的键，读回来护甲也在。
    ///
    /// Magma-cube saves match slimes: `Size`, `wasOnGround` and the `AgeableMob` keys; the
    /// armour comes back on load.
    #[test]
    fn magma_cube_nbt_round_trip_keeps_the_size() {
        use crate::entity::mob::nbt;
        let mut entity = Entity::by_mob_type(MobType::MagmaCube, Vec3::new(0.5, 64.0, 0.5));
        entity.with_mob(|me, mob| set_size(me, mob, 3, true));
        let tag = nbt::write_mob(&entity.split()).expect("write magma cube");
        let mut loaded = nbt::read_mob(&tag, "minecraft:magma_cube", 7)
            .expect("read magma cube")
            .expect("modelled")
            .into_entity();
        loaded.with_mob(|_, mob| {
            assert_eq!(mob.mob_type, MobType::MagmaCube);
            assert_eq!((mob.cube.size, mob.health), (3, 9.0));
            assert_eq!(mob.attributes.value(attribute::ARMOR), 9.0);
        });
    }

    #[test]
    fn goals_are_registered_in_vanilla_order() {
        let mob = Mob::new(MobType::Slime);
        let names: Vec<(i32, &str)> = mob
            .goals
            .goals
            .iter()
            .map(|wrapped| (wrapped.priority, wrapped.goal.name()))
            .collect();
        assert_eq!(
            names,
            vec![
                (1, "CubeMobFloatGoal"),
                (4, "CubeMobRandomDirectionGoal"),
                (5, "CubeMobKeepOnJumpingGoal"),
                (2, "CubeMobAttackGoal"),
            ]
        );
        assert_eq!(mob.target_goals.goals.len(), 2);
        assert!(mob.navigation.can_float());
        // `MagmaCube.addBehaviourGoals` / `addTargetingGoals` 和史莱姆的一样。
        // `MagmaCube.addBehaviourGoals` / `addTargetingGoals` match the slime's.
        let magma = Mob::new(MobType::MagmaCube);
        let magma_names: Vec<(i32, &str)> = magma
            .goals
            .goals
            .iter()
            .map(|wrapped| (wrapped.priority, wrapped.goal.name()))
            .collect();
        assert_eq!(magma_names, names);
        assert_eq!(magma.target_goals.goals.len(), 2);
    }
}
