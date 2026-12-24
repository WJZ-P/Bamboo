//! 生物的属性，官方 `AttributeMap` / `AttributeInstance` 里牛用得到的部分。
//!
//! 每个属性一个基础值加修饰符表；取值按 `calculateValue` 的三步（加值、乘基础值、
//! 乘总值）再夹到属性的范围里。官方同一种运算的修饰符按哈希顺序遍历，牛每种运算
//! 最多只有一个修饰符，这里按加入顺序遍历，结果相同。
//!
//! Mob attributes: the parts of vanilla `AttributeMap` / `AttributeInstance` a cow uses.
//! Values follow `calculateValue` (add, multiply base, multiply total) and are clamped to
//! the attribute range. Vanilla iterates one operation's modifiers in hash order; a cow has
//! at most one per operation, so insertion order gives the same result.

use mc_bamboo_data::registries::attribute;

/// 缓存代数：用于就地刷新跳过未改动的子表，不参与相等比较。
///
/// Cache generation counter: lets in-place refresh skip unchanged tables
/// without affecting equality comparisons.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CacheGen(pub(crate) u64);

impl PartialEq for CacheGen {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for CacheGen {}

impl CacheGen {
    pub(crate) const INITIAL: Self = Self(1);

    pub(crate) fn bump(&mut self) {
        self.0 = self.0.wrapping_add(1);
    }
}

/// 修饰符的运算，`AttributeModifier.Operation`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    AddValue,
    AddMultipliedBase,
    AddMultipliedTotal,
}

/// 一个修饰符。`id` 是官方 `Identifier` 的文本；存档里读回的修饰符名字任意，所以是 `String`。
///
/// A modifier. `id` is the text of the vanilla `Identifier`; names read back from
/// disk are arbitrary, hence a `String`.
#[derive(Debug, Clone, PartialEq)]
pub struct Modifier {
    pub id: String,
    pub amount: f64,
    pub operation: Operation,
    /// 永久修饰符会存盘，临时的（细雪减速）不会。
    pub permanent: bool,
}

/// 一个属性实例。`instantiated` 记官方 `AttributeMap` 有没有懒创建过这个实例，
/// 存盘时只写创建过的（官方 `AttributeMap.save` 只遍历已有的实例）。
#[derive(Debug, Clone, PartialEq)]
pub struct Attribute {
    pub id: i32,
    pub base: f64,
    pub modifiers: Vec<Modifier>,
    pub instantiated: bool,
    /// 官方 `AttributeInstance.setDirty()` 的代数计数：即使改完后值与修饰符表和上次相同
    /// （例如疾跑每刻删了又加 `minecraft:sprinting`），官方仍会发 `update_attributes`。
    ///
    /// Generation counter for vanilla `AttributeInstance.setDirty()`: even when the final
    /// value and modifier list match the last sync (e.g. sprinting removes and re-adds
    /// `minecraft:sprinting` every tick), vanilla still emits `update_attributes`.
    pub sync_version: u64,
}

/// 属性的取值范围，`RangedAttribute` 的 `minValue` / `maxValue`。
///
/// 官方 `BuiltInRegistries.ATTRIBUTE` 里 40 个属性全都是 `RangedAttribute`；
/// 下表是逐一读 `getMinValue` / `getMaxValue` 的结果。未知 ID 不夹取，只可能是
/// 存档里读到的越界值，不会 panic。
///
/// The ranges of all 40 registry attributes, read from `RangedAttribute`. An
/// unknown id is left unclamped; it can only come from a bad save and never panics.
pub fn range(id: i32) -> (f64, f64) {
    match id {
        attribute::AIR_DRAG_MODIFIER
        | attribute::FRICTION_MODIFIER
        | attribute::ATTACK_DAMAGE
        | attribute::FOLLOW_RANGE
        | attribute::MAX_ABSORPTION
        | attribute::TEMPT_RANGE => (0.0, 2048.0),
        attribute::ATTACK_SPEED
        | attribute::BLOCK_BREAK_SPEED
        | attribute::BURNING_TIME
        | attribute::FLYING_SPEED
        | attribute::MINING_EFFICIENCY
        | attribute::MOVEMENT_SPEED
        | attribute::OXYGEN_BONUS => (0.0, 1024.0),
        attribute::BELOW_NAME_DISTANCE | attribute::NAME_TAG_DISTANCE => (0.0, 512.0),
        attribute::BLOCK_INTERACTION_RANGE | attribute::ENTITY_INTERACTION_RANGE => (0.0, 64.0),
        attribute::CAMERA_DISTANCE | attribute::JUMP_STRENGTH => (0.0, 32.0),
        attribute::ARMOR => (0.0, 30.0),
        attribute::ARMOR_TOUGHNESS | attribute::SUBMERGED_MINING_SPEED => (0.0, 20.0),
        attribute::STEP_HEIGHT => (0.0, 10.0),
        attribute::ATTACK_KNOCKBACK => (0.0, 5.0),
        attribute::BOUNCINESS
        | attribute::MOVEMENT_EFFICIENCY
        | attribute::WATER_MOVEMENT_EFFICIENCY
        | attribute::EXPLOSION_KNOCKBACK_RESISTANCE
        | attribute::SNEAKING_SPEED
        | attribute::SPAWN_REINFORCEMENTS
        | attribute::SWEEPING_DAMAGE_RATIO => (0.0, 1.0),
        attribute::FALL_DAMAGE_MULTIPLIER => (0.0, 100.0),
        attribute::GRAVITY => (-1.0, 1.0),
        attribute::KNOCKBACK_RESISTANCE => (-2.0, 1.0),
        attribute::LUCK | attribute::SAFE_FALL_DISTANCE => (-1024.0, 1024.0),
        attribute::MAX_HEALTH => (1.0, 1024.0),
        attribute::SCALE => (0.0625, 16.0),
        attribute::WAYPOINT_TRANSMIT_RANGE | attribute::WAYPOINT_RECEIVE_RANGE => (0.0, 6.0E7),
        _ => (f64::NEG_INFINITY, f64::INFINITY),
    }
}

impl Modifier {
    pub(crate) fn copy_from(&mut self, other: &Self) {
        self.id.clone_from(&other.id);
        self.amount = other.amount;
        self.operation = other.operation;
        self.permanent = other.permanent;
    }
}

impl Attribute {
    pub fn new(id: i32, base: f64) -> Self {
        Self {
            id,
            base,
            modifiers: Vec::new(),
            instantiated: false,
            sync_version: 0,
        }
    }

    /// `AttributeInstance.getValue`。
    pub fn value(&self) -> f64 {
        let mut base = self.base;
        for modifier in &self.modifiers {
            if modifier.operation == Operation::AddValue {
                base += modifier.amount;
            }
        }
        let mut value = base;
        for modifier in &self.modifiers {
            if modifier.operation == Operation::AddMultipliedBase {
                value += base * modifier.amount;
            }
        }
        for modifier in &self.modifiers {
            if modifier.operation == Operation::AddMultipliedTotal {
                value *= 1.0 + modifier.amount;
            }
        }
        let (min, max) = range(self.id);
        if value.is_nan() {
            min
        } else {
            mc_bamboo_core::mth::clamp(value, min, max)
        }
    }

    pub fn modifier(&self, id: &str) -> Option<&Modifier> {
        self.modifiers.iter().find(|modifier| modifier.id == id)
    }

    pub fn remove_modifier(&mut self, id: &str) -> bool {
        let before = self.modifiers.len();
        self.modifiers.retain(|modifier| modifier.id != id);
        self.modifiers.len() != before
    }

    /// 标记一次官方 `setDirty()`，让下一次属性同步发出 `update_attributes`。
    ///
    /// Record a vanilla `setDirty()` so the next attribute sync emits `update_attributes`.
    pub fn touch_sync(&mut self) {
        self.sync_version = self.sync_version.wrapping_add(1);
    }

    pub(crate) fn copy_from(&mut self, other: &Self) {
        self.id = other.id;
        self.base = other.base;
        self.instantiated = other.instantiated;
        self.sync_version = other.sync_version;
        let common = self.modifiers.len().min(other.modifiers.len());
        for index in 0..common {
            self.modifiers[index].copy_from(&other.modifiers[index]);
        }
        self.modifiers.truncate(other.modifiers.len());
        if other.modifiers.len() > common {
            self.modifiers
                .extend(other.modifiers[common..].iter().cloned());
        }
    }
}

/// 牛的属性表。只放官方 `AbstractCow.createAttributes` 给的那些。
#[derive(Debug, Clone, PartialEq)]
pub struct Attributes {
    pub entries: Vec<Attribute>,
    pub(crate) generation: CacheGen,
}

impl Attributes {
    /// `AbstractCow.createAttributes()`：`createLivingAttributes` 的全部，
    /// 加上跟随距离 16、诱惑距离 10、生命 10、速度 `(double) 0.2F`。
    pub fn cow() -> Self {
        use mc_bamboo_data::registries::attribute_defaults as defaults;
        let living = [
            (attribute::MAX_HEALTH, 10.0),
            (
                attribute::KNOCKBACK_RESISTANCE,
                defaults::KNOCKBACK_RESISTANCE,
            ),
            (attribute::MOVEMENT_SPEED, f64::from(0.2_f32)),
            (attribute::ARMOR, defaults::ARMOR),
            (attribute::ARMOR_TOUGHNESS, defaults::ARMOR_TOUGHNESS),
            (attribute::MAX_ABSORPTION, defaults::MAX_ABSORPTION),
            (attribute::STEP_HEIGHT, defaults::STEP_HEIGHT),
            (attribute::SCALE, defaults::SCALE),
            (attribute::GRAVITY, defaults::GRAVITY),
            (attribute::SAFE_FALL_DISTANCE, defaults::SAFE_FALL_DISTANCE),
            (
                attribute::FALL_DAMAGE_MULTIPLIER,
                defaults::FALL_DAMAGE_MULTIPLIER,
            ),
            (attribute::JUMP_STRENGTH, defaults::JUMP_STRENGTH),
            (
                attribute::ENTITY_INTERACTION_RANGE,
                defaults::ENTITY_INTERACTION_RANGE,
            ),
            (attribute::OXYGEN_BONUS, defaults::OXYGEN_BONUS),
            (attribute::BURNING_TIME, defaults::BURNING_TIME),
            (
                attribute::EXPLOSION_KNOCKBACK_RESISTANCE,
                defaults::EXPLOSION_KNOCKBACK_RESISTANCE,
            ),
            (
                attribute::WATER_MOVEMENT_EFFICIENCY,
                defaults::WATER_MOVEMENT_EFFICIENCY,
            ),
            (
                attribute::MOVEMENT_EFFICIENCY,
                defaults::MOVEMENT_EFFICIENCY,
            ),
            (attribute::ATTACK_KNOCKBACK, defaults::ATTACK_KNOCKBACK),
            (attribute::CAMERA_DISTANCE, defaults::CAMERA_DISTANCE),
            (
                attribute::WAYPOINT_TRANSMIT_RANGE,
                defaults::WAYPOINT_TRANSMIT_RANGE,
            ),
            (attribute::BOUNCINESS, defaults::BOUNCINESS),
            (attribute::AIR_DRAG_MODIFIER, defaults::AIR_DRAG_MODIFIER),
            (attribute::FRICTION_MODIFIER, defaults::FRICTION_MODIFIER),
            (attribute::NAME_TAG_DISTANCE, defaults::NAME_TAG_DISTANCE),
            (
                attribute::BELOW_NAME_DISTANCE,
                defaults::BELOW_NAME_DISTANCE,
            ),
            (attribute::FOLLOW_RANGE, 16.0),
            (attribute::TEMPT_RANGE, 10.0),
        ];
        Self {
            entries: living
                .into_iter()
                .map(|(id, base)| Attribute::new(id, base))
                .collect(),
            generation: CacheGen::INITIAL,
        }
    }

    /// `LivingEntity.createLivingAttributes()`：官方 26 个属性，基础值全是注册表缺省值。
    /// 玩家的 [`Attributes::player`] 从这里起步，再覆盖两个、追加十个。
    ///
    /// `LivingEntity.createLivingAttributes()`: the 26 attributes, all at their
    /// registry defaults. [`Attributes::player`] starts here, overrides two and
    /// appends ten more.
    pub(super) fn living() -> Self {
        use mc_bamboo_data::registries::attribute_defaults as d;
        let living = [
            (attribute::MAX_HEALTH, d::MAX_HEALTH),
            (attribute::KNOCKBACK_RESISTANCE, d::KNOCKBACK_RESISTANCE),
            (attribute::MOVEMENT_SPEED, d::MOVEMENT_SPEED),
            (attribute::ARMOR, d::ARMOR),
            (attribute::ARMOR_TOUGHNESS, d::ARMOR_TOUGHNESS),
            (attribute::MAX_ABSORPTION, d::MAX_ABSORPTION),
            (attribute::STEP_HEIGHT, d::STEP_HEIGHT),
            (attribute::SCALE, d::SCALE),
            (attribute::GRAVITY, d::GRAVITY),
            (attribute::SAFE_FALL_DISTANCE, d::SAFE_FALL_DISTANCE),
            (attribute::FALL_DAMAGE_MULTIPLIER, d::FALL_DAMAGE_MULTIPLIER),
            (attribute::JUMP_STRENGTH, d::JUMP_STRENGTH),
            (
                attribute::ENTITY_INTERACTION_RANGE,
                d::ENTITY_INTERACTION_RANGE,
            ),
            (attribute::OXYGEN_BONUS, d::OXYGEN_BONUS),
            (attribute::BURNING_TIME, d::BURNING_TIME),
            (
                attribute::EXPLOSION_KNOCKBACK_RESISTANCE,
                d::EXPLOSION_KNOCKBACK_RESISTANCE,
            ),
            (
                attribute::WATER_MOVEMENT_EFFICIENCY,
                d::WATER_MOVEMENT_EFFICIENCY,
            ),
            (attribute::MOVEMENT_EFFICIENCY, d::MOVEMENT_EFFICIENCY),
            (attribute::ATTACK_KNOCKBACK, d::ATTACK_KNOCKBACK),
            (attribute::CAMERA_DISTANCE, d::CAMERA_DISTANCE),
            (
                attribute::WAYPOINT_TRANSMIT_RANGE,
                d::WAYPOINT_TRANSMIT_RANGE,
            ),
            (attribute::BOUNCINESS, d::BOUNCINESS),
            (attribute::AIR_DRAG_MODIFIER, d::AIR_DRAG_MODIFIER),
            (attribute::FRICTION_MODIFIER, d::FRICTION_MODIFIER),
            (attribute::NAME_TAG_DISTANCE, d::NAME_TAG_DISTANCE),
            (attribute::BELOW_NAME_DISTANCE, d::BELOW_NAME_DISTANCE),
        ];
        Self {
            entries: living
                .into_iter()
                .map(|(id, base)| Attribute::new(id, base))
                .collect(),
            generation: CacheGen::INITIAL,
        }
    }

    /// `Player.createAttributes()`：`createLivingAttributes` 的 26 个，覆盖两个基础值
    /// （移速 `(double)0.1F`、`WAYPOINT_TRANSMIT_RANGE=6.0E7`），再追加十个玩家专有属性
    /// （攻击力 1、攻击速度、幸运、三种触及 / 挖掘距离、潜行速度、横扫伤害比、
    /// `WAYPOINT_RECEIVE_RANGE=6.0E7`）。共 36 个实例、默认全未实例化。
    ///
    /// `Player.createAttributes()`: the 26 living attributes, two overridden base
    /// values (`MOVEMENT_SPEED=(double)0.1F`, `WAYPOINT_TRANSMIT_RANGE=6.0E7`),
    /// and ten player-only attributes (attack damage 1, attack speed, luck, three
    /// reach / mining attributes, sneaking speed, sweeping damage ratio,
    /// `WAYPOINT_RECEIVE_RANGE=6.0E7`). 36 instances, none instantiated by default.
    pub fn player() -> Self {
        use mc_bamboo_data::registries::attribute_defaults as d;
        let mut table = Self::living();
        // 覆盖 living 表里已有的两个基础值，官方 builder 用重复 add 替换值。
        // Override two bases already present in the living builder; vanilla adds
        // these holders again to replace their values.
        table.set_base(attribute::MOVEMENT_SPEED, f64::from(0.1_f32));
        table.set_base(attribute::WAYPOINT_TRANSMIT_RANGE, 6.0E7);
        let added = [
            (attribute::ATTACK_DAMAGE, 1.0),
            (attribute::ATTACK_SPEED, d::ATTACK_SPEED),
            (attribute::LUCK, d::LUCK),
            (
                attribute::BLOCK_INTERACTION_RANGE,
                d::BLOCK_INTERACTION_RANGE,
            ),
            (attribute::BLOCK_BREAK_SPEED, d::BLOCK_BREAK_SPEED),
            (attribute::SUBMERGED_MINING_SPEED, d::SUBMERGED_MINING_SPEED),
            (attribute::SNEAKING_SPEED, d::SNEAKING_SPEED),
            (attribute::MINING_EFFICIENCY, d::MINING_EFFICIENCY),
            (attribute::SWEEPING_DAMAGE_RATIO, d::SWEEPING_DAMAGE_RATIO),
            (attribute::WAYPOINT_RECEIVE_RANGE, 6.0E7),
        ];
        table
            .entries
            .extend(added.into_iter().map(|(id, base)| Attribute::new(id, base)));
        table
    }

    /// `Villager.createAttributes()`：`Mob.createMobAttributes()` 加移动速度 0.5。
    ///
    /// `Villager.createAttributes()`: the mob defaults plus movement speed 0.5.
    pub fn villager() -> Self {
        let mut attributes = Self::mob();
        attributes.set_base(
            attribute::MOVEMENT_SPEED,
            mc_bamboo_data::villager::VILLAGER_MOVEMENT_SPEED,
        );
        attributes
    }

    /// `Zombie.createAttributes`：`Monster.createMonsterAttributes` 的全部
    /// （`createMobAttributes` 加 `ATTACK_DAMAGE`），再覆盖跟随距离 35、
    /// 速度 0.23、攻击力 3、护甲 2，以及增援概率属性。
    ///
    /// `Zombie.createAttributes`: `Monster.createMonsterAttributes` plus
    /// follow range 35, speed 0.23, attack damage 3, armor 2 and the
    /// reinforcement-chance attribute.
    pub fn zombie() -> Self {
        use mc_bamboo_data::registries::attribute_defaults as defaults;
        let mut table = Self::cow();
        table.set_base(attribute::MAX_HEALTH, defaults::MAX_HEALTH);
        table.set_base(attribute::MOVEMENT_SPEED, f64::from(0.23_f32));
        table.set_base(attribute::FOLLOW_RANGE, 35.0);
        table.set_base(attribute::TEMPT_RANGE, defaults::TEMPT_RANGE);
        table.set_base(attribute::ARMOR, 2.0);
        if let Some(entry) = table
            .entries
            .iter_mut()
            .find(|entry| entry.id == attribute::ATTACK_DAMAGE)
        {
            entry.base = 3.0;
        } else {
            table
                .entries
                .push(Attribute::new(attribute::ATTACK_DAMAGE, 3.0));
        }
        table.entries.push(Attribute::new(
            attribute::SPAWN_REINFORCEMENTS,
            defaults::SPAWN_REINFORCEMENTS,
        ));
        table
    }

    /// AbstractSkeleton.createAttributes：Monster 属性加 0.25 移速。
    ///
    /// AbstractSkeleton.createAttributes: Monster attributes with 0.25 movement speed.
    pub fn skeleton() -> Self {
        use mc_bamboo_data::registries::attribute_defaults as defaults;
        let mut table = Self::cow();
        table.set_base(attribute::MAX_HEALTH, defaults::MAX_HEALTH);
        table.set_base(attribute::MOVEMENT_SPEED, 0.25);
        table.set_base(attribute::TEMPT_RANGE, defaults::TEMPT_RANGE);
        if let Some(entry) = table
            .entries
            .iter_mut()
            .find(|entry| entry.id == attribute::ATTACK_DAMAGE)
        {
            entry.base = defaults::ATTACK_DAMAGE;
        } else {
            table.entries.push(Attribute::new(
                attribute::ATTACK_DAMAGE,
                defaults::ATTACK_DAMAGE,
            ));
        }
        table
    }

    /// 对拍的改坏确认用：直接改一个属性的基础值。
    #[cfg(any(test, feature = "oracle-samples"))]
    pub fn set_base_for_oracle(&mut self, id: i32, base: f64) {
        self.set_base(id, base);
    }

    /// `Mob.createMobAttributes()`：生物的缺省属性表。没有 `Animal` 加的 `TEMPT_RANGE`，
    /// 血量和移动速度是注册表缺省值。
    ///
    /// `ArmorStand.createAttributes()`：`createLivingAttributes()` 把台阶高度覆盖成 0。
    ///
    /// `ArmorStand.createAttributes()`: `createLivingAttributes()` with step height 0.
    pub fn armor_stand() -> Self {
        let mut attributes = Self::living();
        attributes.set_base(attribute::STEP_HEIGHT, 0.0);
        attributes
    }

    /// `Mob.createMobAttributes()`: the plain mob defaults, without the `TEMPT_RANGE` that
    /// `Animal` adds and with registry-default health and movement speed.
    pub(super) fn mob() -> Self {
        use mc_bamboo_data::registries::attribute_defaults as defaults;
        let mut attributes = Self::cow();
        attributes
            .entries
            .retain(|entry| entry.id != attribute::TEMPT_RANGE);
        attributes.set_base(attribute::MAX_HEALTH, defaults::MAX_HEALTH);
        attributes.set_base(attribute::MOVEMENT_SPEED, defaults::MOVEMENT_SPEED);
        attributes
    }

    /// `Monster.createMonsterAttributes()`：`Mob` 的缺省属性加攻击力（注册表缺省值 2）。
    ///
    /// `Monster.createMonsterAttributes()`: the mob defaults plus attack damage at its
    /// registry default of 2.
    pub(super) fn monster() -> Self {
        use mc_bamboo_data::registries::attribute_defaults as defaults;
        let mut attributes = Self::mob();
        if attributes.get(attribute::ATTACK_DAMAGE).is_none() {
            attributes.entries.push(Attribute::new(
                attribute::ATTACK_DAMAGE,
                defaults::ATTACK_DAMAGE,
            ));
        }
        attributes.set_base(attribute::ATTACK_DAMAGE, defaults::ATTACK_DAMAGE);
        attributes
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation.0
    }

    /// 显式推进属性表代数，供直接改 `entries` 的调用方通知 `MobPublic` 缓存失效。
    ///
    /// Advance the attribute-table generation after mutating `entries` directly
    /// so `MobPublic` caches do not skip refreshing.
    pub fn touch(&mut self) {
        self.generation.bump();
    }

    /// 用新表替换整份属性，并保证新代数严格高于旧值，避免与已缓存的 `MobPublic` 撞代数。
    ///
    /// Replace the whole attribute table while advancing the generation past
    /// the previous value so cached `MobPublic` snapshots never see a stale hit.
    pub fn replace(&mut self, mut other: Self) {
        let mut next = self.generation;
        next.bump();
        other.generation = next;
        *self = other;
    }

    /// 顶替 `old` 时代数要接着它往上走，见 [`super::Mob::follow_tables_of`]。
    /// Continue past the generation of `old` when taking its place; see
    /// [`super::Mob::follow_tables_of`].
    pub(super) fn follow(&mut self, old: &Self) {
        self.generation = old.generation;
        self.generation.bump();
    }

    /// 就地复制属性表，复用外层 `entries`、内层 `modifiers` 和修饰符 ID 缓冲。
    ///
    /// Copy attributes in place, reusing the outer `entries`, inner `modifiers`
    /// and modifier id string capacities.
    pub(crate) fn copy_from(&mut self, other: &Self) {
        let common = self.entries.len().min(other.entries.len());
        for index in 0..common {
            self.entries[index].copy_from(&other.entries[index]);
        }
        self.entries.truncate(other.entries.len());
        if other.entries.len() > common {
            self.entries.extend(other.entries[common..].iter().cloned());
        }
        self.generation = other.generation;
    }

    /// 只改基础值、不建实例，对应建表时 `AttributeSupplier.Builder.add` 的覆盖。运行时官方是
    /// `getAttribute(...).setBaseValue(...)` 的地方用 [`Self::set_instance_base`]，否则存档少写
    /// 这条、配对时少发这条。
    ///
    /// Change the base without instantiating: the override of `AttributeSupplier.Builder.add`
    /// while building a table. Where vanilla calls `getAttribute(...).setBaseValue(...)` at
    /// runtime use [`Self::set_instance_base`], or the save and the pairing miss the entry.
    pub fn set_base(&mut self, id: i32, base: f64) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id)
            && entry.base.to_bits() != base.to_bits()
        {
            entry.base = base;
            self.generation.bump();
        }
    }

    pub fn get(&self, id: i32) -> Option<&Attribute> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    /// `getAttribute(holder)`：官方在这里懒创建实例。
    pub fn instance(&mut self, id: i32) -> Option<&mut Attribute> {
        let entry = self.entries.iter_mut().find(|entry| entry.id == id)?;
        entry.instantiated = true;
        self.generation.bump();
        Some(entry)
    }

    /// `getAttribute(holder).setBaseValue(base)`：懒创建实例再设基础值。只在真的新建了实例或
    /// 基础值变了时才推进代数，每刻都设一次的调用方（劫掠兽的移速）不会无故把属性表标脏。
    ///
    /// `getAttribute(holder).setBaseValue(base)`: lazily instantiate, then set the base.
    /// The generation moves only when an instance was created or the base changed, so a
    /// caller that sets it every tick (the ravager's speed) does not dirty the table for
    /// nothing.
    pub fn set_instance_base(&mut self, id: i32, base: f64) {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return;
        };
        if !entry.instantiated || entry.base.to_bits() != base.to_bits() {
            entry.instantiated = true;
            entry.base = base;
            self.generation.bump();
        }
    }

    /// 懒创建实例并删掉指定修饰符；只在真的实例化或删掉了修饰符时才推进代数，
    /// 避免每刻例行检查（如细雪减速）无故把属性表标脏。
    ///
    /// Lazily instantiate an attribute and remove a modifier, bumping the
    /// generation only when instantiation or removal actually changed state.
    pub(crate) fn remove_modifier(&mut self, id: i32, modifier_id: &str) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
        let mut changed = false;
        if !entry.instantiated {
            entry.instantiated = true;
            changed = true;
        }
        let removed = entry.remove_modifier(modifier_id);
        if changed || removed {
            self.generation.bump();
        }
        removed
    }

    /// 更新 `MOVEMENT_SPEED` 上的疾跑修饰符，仅在有实际改动时推进代数。
    ///
    /// Update the transient sprinting modifier on `MOVEMENT_SPEED`, bumping the
    /// generation only when state actually changed.
    pub(crate) fn set_sprinting_modifier(&mut self, sprinting: bool) {
        let Some(speed) = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == attribute::MOVEMENT_SPEED)
        else {
            return;
        };
        let mut changed = false;
        if !speed.instantiated {
            speed.instantiated = true;
            changed = true;
        }
        let removed = speed.remove_modifier("minecraft:sprinting");
        if sprinting {
            speed.modifiers.push(Modifier {
                id: "minecraft:sprinting".to_owned(),
                amount: f64::from(0.3_f32),
                operation: Operation::AddMultipliedTotal,
                permanent: false,
            });
        }
        if removed || sprinting {
            speed.touch_sync();
            changed = true;
        }
        if changed {
            self.generation.bump();
        }
    }

    /// `getAttributeValue(holder)`。不创建实例。表里没有的属性官方会抛异常，这里给 0。
    pub fn value(&self, id: i32) -> f64 {
        self.get(id).map_or(0.0, Attribute::value)
    }

    /// `getAttributeBaseValue(holder)`。
    pub fn base(&self, id: i32) -> f64 {
        self.get(id).map_or(0.0, |entry| entry.base)
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::registries::{attribute as a, attribute_defaults as d};

    use super::{Attributes, range};

    /// 官方 `BuiltInRegistries.ATTRIBUTE` 逐项读出的 `RangedAttribute` 范围。
    /// 改一处范围，这一条就会红，是属性取值对拍的改坏确认之一。
    ///
    /// Ranges read from every `RangedAttribute` in the official registry.
    /// Breaking one range turns this red: one of the parity break-checks.
    const RANGES: &[(i32, f64, f64)] = &[
        (a::AIR_DRAG_MODIFIER, 0.0, 2048.0),
        (a::ARMOR, 0.0, 30.0),
        (a::ARMOR_TOUGHNESS, 0.0, 20.0),
        (a::ATTACK_DAMAGE, 0.0, 2048.0),
        (a::ATTACK_KNOCKBACK, 0.0, 5.0),
        (a::ATTACK_SPEED, 0.0, 1024.0),
        (a::BELOW_NAME_DISTANCE, 0.0, 512.0),
        (a::BLOCK_BREAK_SPEED, 0.0, 1024.0),
        (a::BLOCK_INTERACTION_RANGE, 0.0, 64.0),
        (a::BOUNCINESS, 0.0, 1.0),
        (a::BURNING_TIME, 0.0, 1024.0),
        (a::CAMERA_DISTANCE, 0.0, 32.0),
        (a::EXPLOSION_KNOCKBACK_RESISTANCE, 0.0, 1.0),
        (a::ENTITY_INTERACTION_RANGE, 0.0, 64.0),
        (a::FALL_DAMAGE_MULTIPLIER, 0.0, 100.0),
        (a::FLYING_SPEED, 0.0, 1024.0),
        (a::FOLLOW_RANGE, 0.0, 2048.0),
        (a::FRICTION_MODIFIER, 0.0, 2048.0),
        (a::GRAVITY, -1.0, 1.0),
        (a::JUMP_STRENGTH, 0.0, 32.0),
        (a::KNOCKBACK_RESISTANCE, -2.0, 1.0),
        (a::LUCK, -1024.0, 1024.0),
        (a::MAX_ABSORPTION, 0.0, 2048.0),
        (a::MAX_HEALTH, 1.0, 1024.0),
        (a::MINING_EFFICIENCY, 0.0, 1024.0),
        (a::MOVEMENT_EFFICIENCY, 0.0, 1.0),
        (a::MOVEMENT_SPEED, 0.0, 1024.0),
        (a::NAME_TAG_DISTANCE, 0.0, 512.0),
        (a::OXYGEN_BONUS, 0.0, 1024.0),
        (a::SAFE_FALL_DISTANCE, -1024.0, 1024.0),
        (a::SCALE, 0.0625, 16.0),
        (a::SNEAKING_SPEED, 0.0, 1.0),
        (a::SPAWN_REINFORCEMENTS, 0.0, 1.0),
        (a::STEP_HEIGHT, 0.0, 10.0),
        (a::SUBMERGED_MINING_SPEED, 0.0, 20.0),
        (a::SWEEPING_DAMAGE_RATIO, 0.0, 1.0),
        (a::TEMPT_RANGE, 0.0, 2048.0),
        (a::WATER_MOVEMENT_EFFICIENCY, 0.0, 1.0),
        (a::WAYPOINT_TRANSMIT_RANGE, 0.0, 6.0e7),
        (a::WAYPOINT_RECEIVE_RANGE, 0.0, 6.0e7),
    ];

    #[test]
    fn every_attribute_range_matches_the_official_registry() {
        assert_eq!(RANGES.len(), 40);
        for &(id, min, max) in RANGES {
            assert_eq!(range(id), (min, max), "attribute id {id}");
        }
        // 存档里越界的 ID 不夹取，绝不 panic。
        // An out-of-range id from a save is left unclamped and never panics.
        assert_eq!(range(-1), (f64::NEG_INFINITY, f64::INFINITY));
        assert_eq!(range(999), (f64::NEG_INFINITY, f64::INFINITY));
    }

    #[test]
    fn value_clamps_to_the_official_range() {
        // 抽样确认 `value()` 真的用上了 range()，而不只是 range() 自己返回得对。
        // Sample check that `value()` actually applies range(), not just that
        // range() returns the right pair.
        let mut high = Attributes::player();
        high.set_base_for_oracle(a::ATTACK_DAMAGE, f64::MAX);
        assert_eq!(high.value(a::ATTACK_DAMAGE), 2048.0);
        high.set_base_for_oracle(a::GRAVITY, f64::MAX);
        assert_eq!(high.value(a::GRAVITY), 1.0);
        let mut low = Attributes::player();
        low.set_base_for_oracle(a::MAX_HEALTH, -f64::MAX);
        assert_eq!(low.value(a::MAX_HEALTH), 1.0);
        low.set_base_for_oracle(a::SAFE_FALL_DISTANCE, -f64::MAX);
        assert_eq!(low.value(a::SAFE_FALL_DISTANCE), -1024.0);
    }

    #[test]
    fn player_table_matches_create_attributes() {
        let player = Attributes::player();
        assert_eq!(player.entries.len(), 36);

        // 每个属性恰好一个实例，且都是官方 supplier 里的 ID。
        // Exactly one instance per id, all from the official supplier.
        let mut ids: Vec<i32> = player.entries.iter().map(|entry| entry.id).collect();
        ids.sort_unstable();
        let deduped = {
            let mut copy = ids.clone();
            copy.dedup();
            copy
        };
        assert_eq!(ids, deduped, "no duplicate attribute ids");
        for id in 0..40 {
            let present = ids.binary_search(&id).is_ok();
            let expected = !matches!(
                id,
                a::FOLLOW_RANGE | a::TEMPT_RANGE | a::SPAWN_REINFORCEMENTS | a::FLYING_SPEED
            );
            assert_eq!(present, expected, "attribute id {id} presence");
        }

        // 玩家覆盖 / 追加的基础值。
        // The overridden / appended base values.
        assert_eq!(player.base(a::ATTACK_DAMAGE), 1.0);
        assert_eq!(player.base(a::MOVEMENT_SPEED), f64::from(0.1_f32));
        assert_eq!(player.base(a::WAYPOINT_TRANSMIT_RANGE), 6.0e7);
        assert_eq!(player.base(a::WAYPOINT_RECEIVE_RANGE), 6.0e7);
        // 继承 living 表的缺省值。
        // Inherited living defaults.
        assert_eq!(player.base(a::MAX_HEALTH), d::MAX_HEALTH);
        assert_eq!(player.base(a::BLOCK_BREAK_SPEED), d::BLOCK_BREAK_SPEED);
        assert_eq!(
            player.base(a::SUBMERGED_MINING_SPEED),
            d::SUBMERGED_MINING_SPEED
        );
        assert_eq!(
            player.base(a::ENTITY_INTERACTION_RANGE),
            d::ENTITY_INTERACTION_RANGE
        );

        // 官方 supplier 造出来的实例默认都是未实例化。
        // Official supplier instances all start non-instantiated.
        assert!(player.entries.iter().all(|entry| !entry.instantiated));
        assert!(player.entries.iter().all(|entry| entry.sync_version == 0));
    }
}
