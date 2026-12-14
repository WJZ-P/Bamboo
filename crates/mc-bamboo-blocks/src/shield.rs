//! 盾牌一族的纯计算，玩家和生物共用：`BlocksAttacks` 组件（举盾延迟、挡伤、
//! 盾牌耐久、破盾冷却）、`Weapon.disable_blocking_for_seconds` 和不死图腾的
//! `DeathProtection`。只算数，不改世界；落地在调用方。
//!
//! Shared shield math for players and mobs: the `BlocksAttacks` component (raise
//! delay, damage reduction, shield wear, disable cooldown), the weapon's
//! `disable_blocking_for_seconds` and the totem's `DeathProtection`. Pure math;
//! callers apply the results.

use mc_bamboo_core::{Vec3, jmath};
use mc_bamboo_data::registries::data_component_type as kinds;
use mc_bamboo_protocol::{
    components::{
        ComponentPatch, ComponentValue,
        cursor::{Holder, HolderSet},
        defaults,
        value::{ConsumeEffect, DamageReduction, ItemDamageFunction, SoundEvent},
    },
    item::ItemStack,
};

use crate::entity::mob::DamageKind;

/// 官方 `BlocksAttacks` 组件。
///
/// The vanilla `BlocksAttacks` component.
#[derive(Debug, Clone, PartialEq)]
pub struct BlocksAttacks {
    pub block_delay_seconds: f32,
    pub disable_cooldown_scale: f32,
    pub damage_reductions: Vec<DamageReduction>,
    pub item_damage: ItemDamageFunction,
    pub bypassed_by: Option<HolderSet>,
    pub block_sound: Option<Holder<SoundEvent>>,
    pub disabled_sound: Option<Holder<SoundEvent>>,
}

impl BlocksAttacks {
    /// 物品堆上解析后的 `blocks_attacks`；没有这个组件时是 `None`。
    ///
    /// The resolved `blocks_attacks` of a stack, or `None` without one.
    pub fn of(stack: &ItemStack) -> Option<Self> {
        if stack.is_empty() {
            return None;
        }
        let patch = ComponentPatch::from_opaque(stack).ok()?;
        match defaults::resolve(stack.item, &patch, kinds::BLOCKS_ATTACKS)? {
            ComponentValue::BlocksAttacks {
                block_delay_seconds,
                disable_cooldown_scale,
                damage_reductions,
                item_damage,
                bypassed_by,
                block_sound,
                disabled_sound,
            } => Some(Self {
                block_delay_seconds: *block_delay_seconds,
                disable_cooldown_scale: *disable_cooldown_scale,
                damage_reductions: damage_reductions.clone(),
                item_damage: *item_damage,
                bypassed_by: bypassed_by.clone(),
                block_sound: block_sound.clone(),
                disabled_sound: disabled_sound.clone(),
            }),
            _ => None,
        }
    }

    /// `blockDelayTicks()`：`Math.round(blockDelaySeconds * 20)`，盾牌是 5 刻。
    ///
    /// `blockDelayTicks()`: `Math.round(blockDelaySeconds * 20)`, five ticks for a shield.
    pub fn block_delay_ticks(&self) -> i32 {
        java_round(self.block_delay_seconds * 20.0)
    }

    /// `bypassedBy` 包含这种伤害时盾牌不挡（盾牌是 `#bypasses_shield`）。
    ///
    /// Whether `bypassedBy` holds this damage type (`#bypasses_shield` for a shield).
    pub fn bypassed_by(&self, kind: DamageKind) -> bool {
        self.bypassed_by
            .as_ref()
            .is_some_and(|set| holder_set_contains(set, kind))
    }

    /// `resolveBlockedDamage`：每条 `DamageReduction` 的挡伤量相加，再夹到 `[0, amount]`。
    /// `angle` 是来源方向和视线的夹角（弧度）。
    ///
    /// `resolveBlockedDamage`: sum every reduction, clamped to `[0, amount]`. `angle` is
    /// the angle between the source direction and the view vector, in radians.
    pub fn resolve_blocked_damage(&self, kind: DamageKind, amount: f32, angle: f64) -> f32 {
        let mut blocked = 0.0_f32;
        for reduction in &self.damage_reductions {
            blocked += resolve_reduction(reduction, kind, amount, angle);
        }
        mc_bamboo_core::mth::clamp_f32(blocked, 0.0, amount)
    }

    /// `ItemDamageFunction.apply`：挡下的量不到门槛不扣，否则 `floor(base + factor * blocked)`。
    ///
    /// `ItemDamageFunction.apply`: nothing below the threshold, otherwise
    /// `floor(base + factor * blocked)`.
    pub fn item_damage(&self, blocked: f32) -> i32 {
        let function = &self.item_damage;
        if blocked < function.threshold {
            return 0;
        }
        mc_bamboo_core::mth::floor_f32(function.base + function.factor * blocked)
    }

    /// `disableBlockingForTicks`：`seconds * disableCooldownScale` 大于 0 时
    /// `Math.round(... * 20)`，否则 0。
    ///
    /// `disableBlockingForTicks`: `Math.round(scaled * 20)` when
    /// `seconds * disableCooldownScale` is positive, else 0.
    pub fn disable_ticks(&self, seconds: f32) -> i32 {
        let scaled = seconds * self.disable_cooldown_scale;
        if scaled > 0.0 {
            java_round(scaled * 20.0)
        } else {
            0
        }
    }
}

/// `DamageReduction.resolve`。角度门槛是 `0.017453292F * horizontalBlockingAngle`
/// 在 `float` 上乘完再转 `double`。
///
/// `DamageReduction.resolve`. The angle limit is the float product
/// `0.017453292F * horizontalBlockingAngle` widened to `double`.
fn resolve_reduction(
    reduction: &DamageReduction,
    kind: DamageKind,
    amount: f32,
    angle: f64,
) -> f32 {
    if angle > f64::from(0.017_453_292_f32 * reduction.horizontal_blocking_angle) {
        return 0.0;
    }
    if let Some(types) = &reduction.damage_types
        && !holder_set_contains(types, kind)
    {
        return 0.0;
    }
    mc_bamboo_core::mth::clamp_f32(reduction.base + reduction.factor * amount, 0.0, amount)
}

/// `HolderSet<DamageType>.contains`：标签按名字查，直接列出的按注册表 ID 比。
///
/// `HolderSet<DamageType>.contains`: tags by name, listed entries by registry id.
fn holder_set_contains(set: &HolderSet, kind: DamageKind) -> bool {
    match set {
        HolderSet::Tag(name) => kind.in_tag(name),
        HolderSet::Ids(ids) => {
            mc_bamboo_data::damage_type_id(kind.name()).is_some_and(|id| ids.contains(&id))
        }
    }
}

/// `LivingEntity.applyItemBlocking` 的角度：来源位置减自己位置、只留水平分量再归一，
/// 和 `calculateViewVector(0, yHeadRot)` 点乘后 `Math.acos`。没有来源位置时是
/// `(double) (float) Math.PI`。
///
/// The `LivingEntity.applyItemBlocking` angle: the horizontal, normalised offset from
/// this entity to the source, dotted with `calculateViewVector(0, yHeadRot)`, through
/// `Math.acos`. Without a source position it is `(double) (float) Math.PI`.
pub fn blocking_angle(source: Option<Vec3>, position: Vec3, head_yaw: f32) -> f64 {
    let Some(source) = source else {
        return f64::from(std::f32::consts::PI);
    };
    let view = Vec3::view_vector(head_yaw, 0.0);
    let offset = source.subtract(position);
    let horizontal = Vec3::new(offset.x, 0.0, offset.z).normalize();
    jmath::acos(horizontal.x * view.x + horizontal.y * view.y + horizontal.z * view.z)
}

/// `LivingEntity.getSecondsToDisableBlocking`：武器物品（主手）带 `weapon` 组件、
/// 而且它就是 `getActiveItem()` 时取 `disableBlockingForSeconds`，否则 0。调用方负责
/// 判「主手就是正在用的物品」。
///
/// `LivingEntity.getSecondsToDisableBlocking`: the main-hand `weapon` component's
/// `disableBlockingForSeconds` when it is the active item, else 0. The caller checks
/// that the main hand is the active item.
pub fn weapon_disable_seconds(stack: &ItemStack) -> f32 {
    if stack.is_empty() {
        return 0.0;
    }
    let Ok(patch) = ComponentPatch::from_opaque(stack) else {
        return 0.0;
    };
    match defaults::resolve(stack.item, &patch, kinds::WEAPON) {
        Some(ComponentValue::Weapon {
            disable_blocking_for_seconds,
            ..
        }) => *disable_blocking_for_seconds,
        _ => 0.0,
    }
}

/// `DeathProtection.deathEffects`：物品带 `death_protection` 组件时给出它的效果列表。
///
/// `DeathProtection.deathEffects`: the effect list when the stack carries
/// `death_protection`.
pub fn death_protection(stack: &ItemStack) -> Option<Vec<ConsumeEffect>> {
    if stack.is_empty() {
        return None;
    }
    let patch = ComponentPatch::from_opaque(stack).ok()?;
    match defaults::resolve(stack.item, &patch, kinds::DEATH_PROTECTION)? {
        ComponentValue::DeathProtection(effects) => Some(effects.clone()),
        _ => None,
    }
}

/// 插件放行无物品的复生时，用默认图腾的效果。 / Default totem effects for a granted itemless resurrection.
#[cold]
pub fn default_death_protection() -> Option<Vec<ConsumeEffect>> {
    death_protection(&ItemStack::new(mc_bamboo_data::items::TOTEM_OF_UNDYING, 1))
}

/// `Holder<SoundEvent>` 拆成音效包的两项：注册表 ID，或者内联的名字。
///
/// Split a `Holder<SoundEvent>` into the sound packet's registry id or inline name.
pub fn sound_of(holder: &Holder<SoundEvent>) -> (i32, Option<String>) {
    match holder {
        Holder::Id(id) => (*id, None),
        Holder::Inline(sound) => (0, Some(sound.location.clone())),
    }
}

/// Java `Math.round(float)`：`floor(x + 0.5)`，在 `double` 上算不丢精度；NaN 是 0，
/// 越界饱和。
///
/// Java `Math.round(float)`: `floor(x + 0.5)` computed exactly in `double`; NaN is 0
/// and out-of-range values saturate.
pub fn java_round(value: f32) -> i32 {
    (f64::from(value) + 0.5).floor() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shield() -> BlocksAttacks {
        BlocksAttacks::of(&ItemStack::new(mc_bamboo_data::items::SHIELD, 1))
            .expect("a shield blocks attacks")
    }

    #[test]
    fn shield_defaults_follow_items() {
        let shield = shield();
        assert_eq!(shield.block_delay_ticks(), 5);
        assert_eq!(shield.disable_ticks(5.0), 100);
        assert_eq!(shield.disable_ticks(0.0), 0);
        // `ItemDamageFunction(3, 1, 1)`：挡下 2.9 不扣，挡下 3 扣 4。
        assert_eq!(shield.item_damage(2.9), 0);
        assert_eq!(shield.item_damage(3.0), 4);
        assert!(shield.bypassed_by(DamageKind::Lava));
        assert!(!shield.bypassed_by(DamageKind::MobAttack));
        assert!(!shield.bypassed_by(DamageKind::Arrow));
    }

    #[test]
    fn a_shield_blocks_the_front_half_completely() {
        let shield = shield();
        assert_eq!(
            shield.resolve_blocked_damage(DamageKind::MobAttack, 3.0, 0.0),
            3.0
        );
        assert_eq!(
            shield.resolve_blocked_damage(DamageKind::MobAttack, 3.0, 1.6),
            0.0
        );
        // 正好 90 度：`1.5707963705062866 > (double) (0.017453292F * 90F)` 为假。
        let limit = f64::from(0.017_453_292_f32 * 90.0);
        assert_eq!(
            shield.resolve_blocked_damage(DamageKind::MobAttack, 3.0, limit),
            3.0
        );
    }

    #[test]
    fn the_blocking_angle_reads_the_head_yaw() {
        // 朝南（yaw 0，视线 +Z）、来源在正南：夹角 0；在正北：π。
        let at = Vec3::new(0.5, 64.0, 0.5);
        let ahead = blocking_angle(Some(Vec3::new(0.5, 64.0, 3.5)), at, 0.0);
        assert!(ahead.abs() < 1.0e-6);
        let behind = blocking_angle(Some(Vec3::new(0.5, 64.0, -2.5)), at, 0.0);
        assert!((behind - std::f64::consts::PI).abs() < 1.0e-6);
        assert_eq!(
            blocking_angle(None, at, 0.0),
            f64::from(std::f32::consts::PI)
        );
    }

    #[test]
    fn axes_disable_shields_and_totems_protect() {
        assert_eq!(
            weapon_disable_seconds(&ItemStack::new(mc_bamboo_data::items::IRON_AXE, 1)),
            5.0
        );
        assert_eq!(
            weapon_disable_seconds(&ItemStack::new(mc_bamboo_data::items::IRON_SWORD, 1)),
            0.0
        );
        let effects = death_protection(&ItemStack::new(mc_bamboo_data::items::TOTEM_OF_UNDYING, 1))
            .expect("a totem protects");
        assert_eq!(effects.len(), 2);
        assert!(death_protection(&ItemStack::new(mc_bamboo_data::items::SHIELD, 1)).is_none());
    }
}
