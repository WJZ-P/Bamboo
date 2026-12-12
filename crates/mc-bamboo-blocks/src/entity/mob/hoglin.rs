//! 疣猪兽（`Hoglin`）和僵尸疣猪兽（`Zoglin`）：两者共用的 `HoglinBase`（顶飞攻击、
//! 攻击动画），疣猪兽自己的僵尸化、存档字段、刷怪规则和按活动换的叫声。大脑在
//! `hoglin_ai`。
//!
//! The hoglin (`Hoglin`) and zoglin (`Zoglin`): the shared `HoglinBase` (the throwing
//! attack and attack animation), plus the hoglin's own zombification, saved fields,
//! spawn rule and activity-dependent voice. The brains live in `hoglin_ai`.

use mc_bamboo_core::{BlockPos, Vec3, mth};
use mc_bamboo_data::{
    blocks,
    registries::{attribute, entity_type},
};

use super::{
    DamageSource, Mob, MobType,
    attributes::Attributes,
    brain::{Activity, memory::MemoryType},
};
use crate::{
    entity::{EntityUid, ctx::BlockView},
    state::BlockState,
};

/// `Hoglin.CONVERSION_TIME`：在会僵尸化的维度里待满这么多刻（严格大于）就变僵尸疣猪兽。
///
/// `Hoglin.CONVERSION_TIME`: after more than this many ticks in a zombifying dimension
/// the hoglin turns into a zoglin.
pub const CONVERSION_TIME: i32 = 300;

/// `HoglinBase.ATTACK_ANIMATION_DURATION`。
///
/// `HoglinBase.ATTACK_ANIMATION_DURATION`.
pub const ATTACK_ANIMATION_DURATION: i32 = 10;

/// `Hoglin.DATA_IMMUNE_TO_ZOMBIFICATION` 的元数据下标：`Animal` 的 `DATA_BABY_ID`(16)、
/// `AGE_LOCKED`(17) 之后的第一项。
///
/// The metadata index of `Hoglin.DATA_IMMUNE_TO_ZOMBIFICATION`: the first item after the
/// `Animal`'s `DATA_BABY_ID` (16) and `AGE_LOCKED` (17).
pub const IMMUNE_TO_ZOMBIFICATION_INDEX: u8 = 18;

/// 疣猪兽 / 僵尸疣猪兽的运行时状态；别的生物是缺省值。
///
/// Hoglin / zoglin runtime state; the default for every other mob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Hoglin {
    /// `attackAnimationRemainingTicks`：每次 `doHurtTarget` 置 10，`aiStep` 里递减。
    ///
    /// `attackAnimationRemainingTicks`: set to 10 by `doHurtTarget`, counted down in
    /// `aiStep`.
    pub attack_animation: i32,
    /// `Hoglin.timeInOverworld`（存档键 `TimeInOverworld`）。
    pub time_in_overworld: i32,
    /// `Hoglin.cannotBeHunted`（存档键 `CannotBeHunted`）。
    pub cannot_be_hunted: bool,
    /// `DATA_IMMUNE_TO_ZOMBIFICATION`（存档键 `IsImmuneToZombification`）。
    pub immune_to_zombification: bool,
    /// `NEAREST_REPELLENT` 记忆的镜像。`getWalkTargetValue` 在大脑 tick 中途被随机落点
    /// 调用，那时大脑从生物身上取走了，所以传感器写记忆时顺手记一份在这里。
    ///
    /// A mirror of the `NEAREST_REPELLENT` memory. `getWalkTargetValue` runs from random
    /// position picks in the middle of the brain tick, while the brain is detached, so
    /// the sensor records a copy here whenever it writes the memory.
    pub nearest_repellent: Option<BlockPos>,
}

/// `Hoglin.createAttributes()` / `Zoglin.createAttributes()`：怪物属性上覆盖五项，
/// 两者相同。
///
/// `Hoglin.createAttributes()` / `Zoglin.createAttributes()`: the monster attributes
/// with five overrides; both are identical.
pub(super) fn attributes() -> Attributes {
    let mut table = Attributes::monster();
    table.set_base(attribute::MAX_HEALTH, 40.0);
    table.set_base(attribute::MOVEMENT_SPEED, f64::from(0.3_f32));
    table.set_base(attribute::KNOCKBACK_RESISTANCE, f64::from(0.6_f32));
    table.set_base(attribute::ATTACK_KNOCKBACK, 1.0);
    table.set_base(attribute::ATTACK_DAMAGE, 6.0);
    table
}

/// （宽，高，眼高）：成年是 `EntityTypes.HOGLIN` / `ZOGLIN` 的 `sized(1.3964844F, 1.4F)`、
/// 眼高缺省 `height * 0.85F`；幼年是 `BABY_DIMENSIONS`
/// `scalable(0.75F, 0.85F).withEyeHeight(0.625F)`。
///
/// (width, height, eye height): adults use `sized(1.3964844F, 1.4F)` with the default
/// eye height; babies use `BABY_DIMENSIONS`.
pub(super) const fn dimensions(baby: bool) -> (f32, f32, f32) {
    if baby {
        (0.75, 0.85, 0.625)
    } else {
        (1.396_484_4, 1.4, 1.4 * 0.85)
    }
}

/// `Hoglin.canBeHunted()`：成年且没被标成不可猎杀。不是疣猪兽恒假。
///
/// `Hoglin.canBeHunted()`: an adult not marked as unhuntable. False for non-hoglins.
pub fn can_be_hunted(mob: &Mob) -> bool {
    mob.mob_type == MobType::Hoglin && !mob.is_baby() && !mob.hoglin.cannot_be_hunted
}

/// `Hoglin.isConverting()`：不免疫、有 AI、所在维度的 `piglins_zombify` 为真。
///
/// `Hoglin.isConverting()`: not immune, has AI, and the dimension's `piglins_zombify`
/// is true.
pub fn is_converting(mob: &Mob, view: &dyn BlockView) -> bool {
    mob.mob_type == MobType::Hoglin
        && !mob.hoglin.immune_to_zombification
        && !mob.no_ai
        && view.dimension().attributes.piglins_zombify
}

/// 把一只疣猪兽 / 僵尸疣猪兽设成幼年或成年（`/summon`、对拍夹具）：疣猪兽走
/// `AgeableMob.setBaby` 的 `setAge`，僵尸疣猪兽走 `Zoglin.setBaby`。
///
/// Makes a hoglin / zoglin a baby or an adult (`/summon`, the oracle fixture): hoglins go
/// through `AgeableMob.setBaby`'s `setAge`, zoglins through `Zoglin.setBaby`.
pub fn set_baby(entity: &mut crate::entity::Entity, baby: bool) {
    entity.with_mob(|me, mob| match mob.mob_type {
        MobType::Hoglin => {
            super::living::set_age(
                me,
                mob,
                if baby {
                    super::spawn::BABY_START_AGE
                } else {
                    0
                },
            );
        }
        MobType::Zoglin => mob.set_zombie_baby(baby),
        _ => {}
    });
}

/// `HoglinAi.isPacified`：大脑里有 `PACIFIED`。
///
/// `HoglinAi.isPacified`: the brain holds `PACIFIED`.
pub(super) fn is_pacified(mob: &Mob) -> bool {
    mob.mob_type == MobType::Hoglin
        && mob
            .brain
            .as_deref()
            .is_some_and(|brain| brain.memories.has(MemoryType::Pacified))
}

/// `Zoglin.setBaby`：换元数据、眼高；变幼年时攻击力基础值改成 0.5，变回成年不还原。
///
/// `Zoglin.setBaby`: the metadata and eye height; turning baby sets the attack damage
/// base to 0.5, turning adult does not restore it.
pub(super) fn zoglin_set_baby(mob: &mut Mob, baby: bool) {
    mob.zombie_baby = baby;
    mob.eye_height = dimensions(baby).2;
    if baby && let Some(damage) = mob.attributes.instance(attribute::ATTACK_DAMAGE) {
        damage.base = 0.5;
    }
}

/// `Hoglin.ageBoundaryReached`：幼年经验 3、攻击力 0.5，成年经验 5、攻击力 6。
///
/// `Hoglin.ageBoundaryReached`: babies get 3 experience and 0.5 attack damage, adults
/// 5 and 6.
pub(super) fn age_boundary_reached(mob: &mut Mob) {
    let damage = if mob.is_baby() { 0.5 } else { 6.0 };
    if let Some(instance) = mob.attributes.instance(attribute::ATTACK_DAMAGE) {
        instance.base = damage;
    }
}

/// 疣猪兽的 `xpReward`：成年 5，幼年 3（`ageBoundaryReached` 改的）。
///
/// The hoglin's `xpReward`: 5 for adults, 3 for babies (set by `ageBoundaryReached`).
pub(super) fn hoglin_experience(mob: &Mob) -> i32 {
    if mob.is_baby() { 3 } else { 5 }
}

/// `Hoglin.finalizeSpawn` / `Zoglin.finalizeSpawn`：先用世界随机源 `nextFloat() < 0.2`
/// 决定是不是幼年，再走父类（疣猪兽是 `AgeableMob` 那层加 `Mob` 那层，僵尸疣猪兽只有
/// `Mob` 那层）。
///
/// `Hoglin.finalizeSpawn` / `Zoglin.finalizeSpawn`: `nextFloat() < 0.2` on the level random
/// makes a baby, then the superclass (the `AgeableMob` and `Mob` layers for the hoglin,
/// only the `Mob` layer for the zoglin).
pub(super) fn finalize_spawn(
    entity: &mut crate::entity::Entity,
    random: &dyn crate::random::RandomSource,
    group: &mut Option<super::spawn::SpawnGroup>,
) {
    let baby = random.next_float() < 0.2;
    let zoglin = entity
        .kind
        .mob()
        .is_some_and(|mob| mob.mob_type == MobType::Zoglin);
    if zoglin {
        entity.with_mob(|_, mob| {
            if baby {
                mob.set_zombie_baby(true);
            }
            super::spawn::finalize_mob(random, mob);
        });
        return;
    }
    if baby {
        entity.with_mob(|me, mob| super::living::set_age(me, mob, super::spawn::BABY_START_AGE));
    }
    super::spawn::finalize_ageable(entity, random, group, 0.05);
}

/// `Hoglin.checkHoglinSpawnRules`：脚下那格不是下界疣块就能刷。纯函数，参数是脚下方块。
///
/// `Hoglin.checkHoglinSpawnRules`: spawns unless the block below is a nether wart block.
/// A pure function of the block below.
pub fn check_spawn_rules(below: BlockState) -> bool {
    !below.is(blocks::NETHER_WART_BLOCK)
}

/// `Hoglin.getWalkTargetValue`：离最近的驱避物 8 格内 -1，脚下是绯红菌岩 10，否则 0。
///
/// `Hoglin.getWalkTargetValue`: -1 within 8 blocks of the nearest repellent, 10 on
/// crimson nylium, 0 otherwise.
pub(super) fn walk_target_value(mob: &Mob, view: &dyn BlockView, pos: BlockPos) -> f32 {
    if is_pos_near_repellent(mob.hoglin.nearest_repellent, pos) {
        return -1.0;
    }
    if view.block_state(pos.below()).is(blocks::CRIMSON_NYLIUM) {
        10.0
    } else {
        0.0
    }
}

/// `HoglinAi.isPosNearNearestRepellent`：`BlockPos.closerThan(pos, 8.0)`。
///
/// `HoglinAi.isPosNearNearestRepellent`: `BlockPos.closerThan(pos, 8.0)`.
pub(super) fn is_pos_near_repellent(repellent: Option<BlockPos>, pos: BlockPos) -> bool {
    repellent.is_some_and(|at| {
        let dx = f64::from(at.x - pos.x);
        let dy = f64::from(at.y - pos.y);
        let dz = f64::from(at.z - pos.z);
        dx * dx + dy * dy + dz * dz < 64.0
    })
}

/// 叫声：疣猪兽是 `HoglinAi.getSoundForCurrentActivity`（AVOID 或正在僵尸化 → 退缩，
/// FIGHT → 生气，记得驱避物 → 退缩，否则平常），僵尸疣猪兽有攻击目标时生气。
/// 返回 `None` 表示不出声（没有非核心活动）。
///
/// The ambient sound: the hoglin follows `HoglinAi.getSoundForCurrentActivity` (AVOID or
/// converting → retreat, FIGHT → angry, a remembered repellent → retreat, else ambient);
/// the zoglin is angry while it has an attack target. `None` means silence (no non-core
/// activity).
pub(super) fn ambient_sound(mob: &Mob, converting: bool) -> Option<&'static str> {
    let brain = mob.brain.as_deref()?;
    if mob.mob_type == MobType::Zoglin {
        return Some(if brain.memories.has(MemoryType::AttackTarget) {
            "minecraft:entity.zoglin.angry"
        } else {
            "minecraft:entity.zoglin.ambient"
        });
    }
    let activity = brain.active_non_core_activity()?;
    Some(sound_for_activity(
        activity,
        converting,
        brain.memories.has(MemoryType::NearestRepellent),
    ))
}

/// `Mob.playAmbientSound`（放进世界时那一声）：`zombify` 是所在维度的 `piglins_zombify`。
/// 没有叫声时不取音高。
///
/// `Mob.playAmbientSound` (the call when added to the world): `zombify` is the dimension's
/// `piglins_zombify`. No pitch is drawn when there is no sound.
pub(super) fn play_ambient_sound(me: &mut crate::entity::Entity, mob: &mut Mob, zombify: bool) {
    let converting = mob.mob_type == MobType::Hoglin
        && !mob.hoglin.immune_to_zombification
        && !mob.no_ai
        && zombify;
    if let Some(sound) = ambient_sound(mob, converting) {
        super::living::make_sound(me, mob, sound);
    }
}

/// `HoglinAi.getSoundForActivity`。
///
/// `HoglinAi.getSoundForActivity`.
pub(super) fn sound_for_activity(
    activity: Activity,
    converting: bool,
    near_repellent: bool,
) -> &'static str {
    if activity == Activity::Avoid || converting {
        "minecraft:entity.hoglin.retreat"
    } else if activity == Activity::Fight {
        "minecraft:entity.hoglin.angry"
    } else if near_repellent {
        "minecraft:entity.hoglin.retreat"
    } else {
        "minecraft:entity.hoglin.ambient"
    }
}

/// `Hoglin.aiStep` / `Zoglin.aiStep` 开头：攻击动画倒数。
///
/// The start of `Hoglin.aiStep` / `Zoglin.aiStep`: count the attack animation down.
pub(super) fn ai_step(mob: &mut Mob) {
    if mob.hoglin.attack_animation > 0 {
        mob.hoglin.attack_animation -= 1;
    }
}

/// [`crate::entity::ctx::Command::HoglinHit`] 的字段：`HoglinBase.hurtAndThrowTarget` 在
/// 抽完伤害之后要落地的部分。
///
/// The fields of [`crate::entity::ctx::Command::HoglinHit`]: what
/// `HoglinBase.hurtAndThrowTarget` lands after the damage roll.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoglinHit {
    pub target: EntityUid,
    pub player: bool,
    pub source: DamageSource,
    pub amount: f32,
    /// 攻击者成年：打中后顶飞。
    pub throw: bool,
    /// 攻击者的 `ATTACK_KNOCKBACK`。
    pub knockback: f64,
    /// 攻击者的位置（定顶飞方向）。
    pub attacker: Vec3,
}

/// `HoglinBase.throwTarget` 的力道：`攻击击退 - 目标击退抗性`。不大于 0 时不顶，
/// 也不取随机数。
///
/// The strength of `HoglinBase.throwTarget`: attack knockback minus the target's
/// knockback resistance. When it is not positive there is no throw and no draw.
pub fn throw_strength(knockback: f64, resistance: f64) -> Option<f64> {
    let strength = knockback - resistance;
    (strength > 0.0).then_some(strength)
}

/// `HoglinBase.throwTarget` 的推力。`turn` 是 `nextInt(21)`，`horizontal` / `vertical`
/// 是随后两次 `nextFloat`（世界随机源，按这个顺序取）。官方把 `nextInt(21) - 10`
/// 直接当弧度传给 `Vec3.yRot`。
///
/// The push of `HoglinBase.throwTarget`. `turn` is `nextInt(21)`, `horizontal` and
/// `vertical` are the two following `nextFloat`s (level random, in this order). Vanilla
/// passes `nextInt(21) - 10` straight to `Vec3.yRot` as radians.
pub fn throw_vector(
    strength: f64,
    attacker: Vec3,
    target: Vec3,
    (turn, horizontal, vertical): (i32, f32, f32),
) -> Vec3 {
    let angle = (turn - 10) as f32;
    let flat = Vec3::new(target.x - attacker.x, 0.0, target.z - attacker.z)
        .normalize()
        .scale(strength * f64::from(horizontal * 0.5 + 0.2));
    let cos = f64::from(mth::cos(f64::from(angle)));
    let sin = f64::from(mth::sin(f64::from(angle)));
    Vec3::new(
        flat.x * cos + flat.z * sin,
        strength * f64::from(vertical) * 0.5,
        flat.z * cos - flat.x * sin,
    )
}

/// 疣猪兽眼里的猪灵：只认 `EntityTypes.PIGLIN`，不含猪灵蛮兵（和含蛮兵的
/// [`super::piglin::is_piglin`] 不同）。
///
/// A piglin as hoglins see it: `EntityTypes.PIGLIN` only, not the brute (unlike
/// [`super::piglin::is_piglin`], which covers the brute too).
pub(super) fn is_piglin(kind: Option<MobType>) -> bool {
    kind.is_some_and(|kind| kind.entity_type() == entity_type::PIGLIN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::JavaRandom;

    #[test]
    fn spawn_rule_rejects_only_nether_wart_blocks() {
        assert!(!check_spawn_rules(BlockState(blocks::NETHER_WART_BLOCK)));
        assert!(check_spawn_rules(BlockState(blocks::CRIMSON_NYLIUM)));
        assert!(check_spawn_rules(BlockState(blocks::NETHERRACK)));
        assert!(check_spawn_rules(BlockState(blocks::WARPED_WART_BLOCK)));
        assert!(check_spawn_rules(BlockState::AIR));
    }

    #[test]
    fn repellent_distance_is_strictly_under_eight() {
        let origin = BlockPos::new(0, 64, 0);
        assert!(is_pos_near_repellent(Some(origin), BlockPos::new(7, 64, 0)));
        assert!(!is_pos_near_repellent(
            Some(origin),
            BlockPos::new(8, 64, 0)
        ));
        assert!(is_pos_near_repellent(Some(origin), BlockPos::new(4, 68, 4)));
        assert!(!is_pos_near_repellent(None, origin));
    }

    #[test]
    fn activity_sounds_follow_hoglin_ai() {
        let s = |a, c, r| sound_for_activity(a, c, r);
        assert_eq!(
            s(Activity::Avoid, false, false),
            "minecraft:entity.hoglin.retreat"
        );
        assert_eq!(
            s(Activity::Idle, true, false),
            "minecraft:entity.hoglin.retreat"
        );
        assert_eq!(
            s(Activity::Fight, false, true),
            "minecraft:entity.hoglin.angry"
        );
        assert_eq!(
            s(Activity::Idle, false, true),
            "minecraft:entity.hoglin.retreat"
        );
        assert_eq!(
            s(Activity::Idle, false, false),
            "minecraft:entity.hoglin.ambient"
        );
    }

    #[test]
    fn attributes_and_dimensions_match_the_vanilla_tables() {
        let table = attributes();
        assert_eq!(table.base(attribute::MAX_HEALTH), 40.0);
        assert_eq!(
            table.base(attribute::MOVEMENT_SPEED),
            0.300_000_011_920_928_96
        );
        assert_eq!(
            table.base(attribute::KNOCKBACK_RESISTANCE),
            0.600_000_023_841_857_9
        );
        assert_eq!(table.base(attribute::ATTACK_KNOCKBACK), 1.0);
        assert_eq!(table.base(attribute::ATTACK_DAMAGE), 6.0);
        assert_eq!(table.base(attribute::FOLLOW_RANGE), 16.0);
        assert_eq!(dimensions(false), (1.396_484_4, 1.4, 1.4 * 0.85));
        assert_eq!(dimensions(true), (0.75, 0.85, 0.625));
    }

    #[test]
    fn throw_needs_more_knockback_than_resistance() {
        assert_eq!(throw_strength(1.0, 1.0), None);
        assert_eq!(throw_strength(1.0, 0.6), Some(1.0 - 0.6));
        let mut random = JavaRandom::new(1);
        let draws = (
            random.next_int_bounded(21),
            random.next_float(),
            random.next_float(),
        );
        let push = throw_vector(1.0, Vec3::default(), Vec3::new(1.0, 0.0, 0.0), draws);
        assert!(push.y >= 0.0);
        let flat = (push.x * push.x + push.z * push.z).sqrt();
        // `Mth.sin` / `Mth.cos` 查表，转完长度只近似不变。
        // `Mth.sin` / `Mth.cos` are table lookups, so the length is only nearly kept.
        assert!((flat - f64::from(draws.1 * 0.5 + 0.2)).abs() < 1e-5);
    }
}
