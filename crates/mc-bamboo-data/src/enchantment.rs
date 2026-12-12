//! 附魔定义的服务端模型（官方 `Enchantment` 和 `EnchantmentEffectComponents`）。
//!
//! 一个世界的附魔表按本世界的数字 ID 下标；原版世界用核心表，包改过附魔的世界用开世界时解析的
//! 那一份（存在 [`crate::keyed::KeyedData::Enchantments`] 里）。这里只放数据和不取随机数的
//! 算术，解析和解释在 `mc-bamboo-blocks` 的 `enchantment` 模块。
//!
//! 条件只建模附魔用得到的战利品条件和谓词；其余合法的写法在解析时记成 `Unsupported`，求值为假，
//! 开世界时有一条警告。
//!
//! The server model of enchantment definitions (official `Enchantment` and
//! `EnchantmentEffectComponents`). A world's enchantment table is indexed by its numeric ids; vanilla
//! worlds use the core table and worlds whose packs change enchantments use the one parsed when the
//! world opens (kept in [`crate::keyed::KeyedData::Enchantments`]). Only data and arithmetic without
//! random draws live here; parsing and interpretation are in the `enchantment` module of
//! `mc-bamboo-blocks`.
//!
//! Conditions model the loot conditions and predicates enchantments use; other valid shapes parse
//! as `Unsupported`, evaluate to false, and are warned about when the world opens.

use crate::variant::SoundRef;

/// 一个世界的全部附魔，下标是本世界的数字 ID。
///
/// Every enchantment of a world, indexed by this world's numeric id.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EnchantmentTable {
    pub enchantments: Vec<Enchantment>,
}

impl EnchantmentTable {
    /// 按本世界的数字 ID 取定义。
    ///
    /// The definition of a numeric id in this world.
    #[inline]
    pub fn get(&self, id: i32) -> Option<&Enchantment> {
        usize::try_from(id)
            .ok()
            .and_then(|index| self.enchantments.get(index))
    }

    /// 按键找数字 ID。
    ///
    /// The numeric id of a key.
    pub fn id(&self, key: &str) -> Option<i32> {
        self.enchantments
            .iter()
            .position(|enchantment| enchantment.key == key)
            .map(|id| id as i32)
    }

    /// 表里所有条目里没有建模的写法（类型名），去重后按出现顺序。
    ///
    /// Every shape not modelled anywhere in the table (type names), deduplicated in order.
    pub fn unsupported(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for enchantment in &self.enchantments {
            for what in &enchantment.unsupported {
                if !out
                    .iter()
                    .any(|(key, seen)| *key == enchantment.key && seen == what)
                {
                    out.push((enchantment.key.clone(), what.clone()));
                }
            }
        }
        out
    }
}

/// 官方 `Enchantment`：定义和效果组件。
///
/// Official `Enchantment`: the definition and the effect components.
#[derive(Debug, Clone, PartialEq)]
pub struct Enchantment {
    pub key: String,
    pub supported_items: HolderSet,
    pub primary_items: Option<HolderSet>,
    pub weight: i32,
    pub max_level: i32,
    pub min_cost: Cost,
    pub max_cost: Cost,
    pub anvil_cost: i32,
    pub slots: Vec<SlotGroup>,
    /// 缺省是空集合。
    /// Empty by default.
    pub exclusive_set: HolderSet,
    pub effects: Effects,
    /// 定义里没有建模的写法，解析时收集，开世界时告警。
    /// Shapes in the definition that are not modelled, collected while parsing and warned about
    /// when the world opens.
    pub unsupported: Vec<String>,
}

impl Enchantment {
    /// `Enchantment.getMinCost`。
    pub fn min_cost_at(&self, level: i32) -> i32 {
        self.min_cost.at(level)
    }

    /// `Enchantment.getMaxCost`。
    pub fn max_cost_at(&self, level: i32) -> i32 {
        self.max_cost.at(level)
    }

    /// `Enchantment.matchingSlot` 用到的槽位组。
    /// The slot groups `Enchantment.matchingSlot` reads.
    pub fn has_slot_group(&self, group: SlotGroup) -> bool {
        self.slots.contains(&group)
    }
}

/// 官方 `Enchantment.Cost`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cost {
    pub base: i32,
    pub per_level_above_first: i32,
}

impl Cost {
    /// `Cost.calculate`：`base + per_level_above_first * (level - 1)`。
    pub fn at(self, level: i32) -> i32 {
        self.base.wrapping_add(
            self.per_level_above_first
                .wrapping_mul(level.wrapping_sub(1)),
        )
    }
}

/// 官方 `EquipmentSlotGroup`，按官方枚举顺序。
/// Official `EquipmentSlotGroup`, in official enum order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SlotGroup {
    Any,
    MainHand,
    OffHand,
    Hand,
    Feet,
    Legs,
    Chest,
    Head,
    Armor,
    Body,
    Saddle,
}

impl SlotGroup {
    pub const ALL: [Self; 11] = [
        Self::Any,
        Self::MainHand,
        Self::OffHand,
        Self::Hand,
        Self::Feet,
        Self::Legs,
        Self::Chest,
        Self::Head,
        Self::Armor,
        Self::Body,
        Self::Saddle,
    ];

    /// 序列化名。
    /// The serialized name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::MainHand => "mainhand",
            Self::OffHand => "offhand",
            Self::Hand => "hand",
            Self::Feet => "feet",
            Self::Legs => "legs",
            Self::Chest => "chest",
            Self::Head => "head",
            Self::Armor => "armor",
            Self::Body => "body",
            Self::Saddle => "saddle",
        }
    }

    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|group| group.name() == name)
    }
}

/// 官方 `HolderSet`：一个标签，或者一组本世界的数字 ID。标签按当前这一代的标签展开。
///
/// Official `HolderSet`: a tag, or a list of numeric ids of this world. Tags expand with the
/// current generation's tags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HolderSet {
    Tag(String),
    Ids(Vec<i32>),
}

impl HolderSet {
    /// `HolderSet.contains`：标签查 `registry` 这一组的当前标签。
    /// `HolderSet.contains`: a tag reads the current tags of the `registry` group.
    pub fn contains(&self, registry: &str, id: i32) -> bool {
        match self {
            Self::Tag(tag) => crate::in_tag(registry, tag, id),
            Self::Ids(ids) => ids.contains(&id),
        }
    }

    /// 官方 `HolderSet.getRandomElement`（`Util.getRandomSafe`）：空集合不取数，否则用
    /// `next_int(size)` 取一个。标签按 `registry` 这一组的当前标签。
    ///
    /// Official `HolderSet.getRandomElement` (`Util.getRandomSafe`): an empty set draws nothing,
    /// otherwise one element at `next_int(size)`. A tag reads the current tags of `registry`.
    pub fn random_element(&self, registry: &str, next_int: impl FnOnce(i32) -> i32) -> Option<i32> {
        let pick = |ids: &[i32], next_int: &mut dyn FnMut(i32) -> i32| {
            let size = i32::try_from(ids.len()).ok().filter(|size| *size > 0)?;
            usize::try_from(next_int(size))
                .ok()
                .and_then(|index| ids.get(index))
                .copied()
        };
        let mut next_int = Some(next_int);
        let mut draw = |bound: i32| next_int.take().map_or(0, |next_int| next_int(bound));
        match self {
            Self::Ids(ids) => pick(ids, &mut draw),
            Self::Tag(tag) => {
                let tags = crate::active_tags();
                pick(tags.ids(registry, tag), &mut draw)
            }
        }
    }

    /// 空的 `HolderSet`（直接列出的零个元素）。
    /// The empty `HolderSet` (zero listed elements).
    pub fn empty() -> Self {
        Self::Ids(Vec::new())
    }
}

/// 官方 `EnchantmentEffectComponents` 里的 31 种效果组件。
///
/// The 31 effect components of official `EnchantmentEffectComponents`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Effects {
    pub damage_protection: Vec<Conditional<ValueEffect>>,
    pub damage_immunity: Vec<Conditional<()>>,
    pub damage: Vec<Conditional<ValueEffect>>,
    pub smash_damage_per_fallen_block: Vec<Conditional<ValueEffect>>,
    pub knockback: Vec<Conditional<ValueEffect>>,
    pub armor_effectiveness: Vec<Conditional<ValueEffect>>,
    pub post_attack: Vec<Targeted<EntityEffect>>,
    pub post_piercing_attack: Vec<Conditional<EntityEffect>>,
    pub hit_block: Vec<Conditional<EntityEffect>>,
    pub item_damage: Vec<Conditional<ValueEffect>>,
    pub equipment_drops: Vec<Targeted<ValueEffect>>,
    pub location_changed: Vec<Conditional<EntityEffect>>,
    pub tick: Vec<Conditional<EntityEffect>>,
    pub ammo_use: Vec<Conditional<ValueEffect>>,
    pub projectile_piercing: Vec<Conditional<ValueEffect>>,
    pub projectile_spawned: Vec<Conditional<EntityEffect>>,
    pub projectile_spread: Vec<Conditional<ValueEffect>>,
    pub projectile_count: Vec<Conditional<ValueEffect>>,
    pub trident_return_acceleration: Vec<Conditional<ValueEffect>>,
    pub fishing_time_reduction: Vec<Conditional<ValueEffect>>,
    pub fishing_luck_bonus: Vec<Conditional<ValueEffect>>,
    pub block_experience: Vec<Conditional<ValueEffect>>,
    pub mob_experience: Vec<Conditional<ValueEffect>>,
    pub repair_with_xp: Vec<Conditional<ValueEffect>>,
    pub attributes: Vec<AttributeEffect>,
    pub crossbow_charge_time: Option<ValueEffect>,
    pub crossbow_charging_sounds: Vec<ChargingSounds>,
    pub trident_sound: Vec<SoundRef>,
    pub prevent_equipment_drop: bool,
    pub prevent_armor_change: bool,
    pub trident_spin_attack_strength: Option<ValueEffect>,
}

/// 官方 `ConditionalEffect`。
#[derive(Debug, Clone, PartialEq)]
pub struct Conditional<T> {
    pub effect: T,
    pub requirements: Option<Condition>,
}

/// 官方 `TargetedConditionalEffect`。`equipment_drops` 没有 `affected`，官方固定成 `victim`。
///
/// Official `TargetedConditionalEffect`. `equipment_drops` has no `affected`; vanilla fixes it to
/// `victim`.
#[derive(Debug, Clone, PartialEq)]
pub struct Targeted<T> {
    pub enchanted: Target,
    pub affected: Target,
    pub effect: T,
    pub requirements: Option<Condition>,
}

/// 官方 `EnchantmentTarget`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Attacker,
    DamagingEntity,
    Victim,
}

/// 官方 `CrossbowItem.ChargingSounds`。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChargingSounds {
    pub start: Option<SoundRef>,
    pub mid: Option<SoundRef>,
    pub end: Option<SoundRef>,
}

/// 官方 `LevelBasedValue`。
#[derive(Debug, Clone, PartialEq)]
pub enum LevelValue {
    Constant(f32),
    Clamped {
        value: Box<LevelValue>,
        min: f32,
        max: f32,
    },
    Exponent {
        base: Box<LevelValue>,
        power: Box<LevelValue>,
    },
    Fraction {
        numerator: Box<LevelValue>,
        denominator: Box<LevelValue>,
    },
    LevelsSquared {
        added: f32,
    },
    Linear {
        base: f32,
        per_level_above_first: f32,
    },
    Lookup {
        values: Vec<f32>,
        fallback: Box<LevelValue>,
    },
}

impl LevelValue {
    /// `LevelBasedValue.calculate`。
    pub fn calculate(&self, level: i32) -> f32 {
        match self {
            Self::Constant(value) => *value,
            Self::Clamped { value, min, max } => mth_clamp(value.calculate(level), *min, *max),
            Self::Exponent { base, power } => {
                f64::from(base.calculate(level)).powf(f64::from(power.calculate(level))) as f32
            }
            Self::Fraction {
                numerator,
                denominator,
            } => {
                let denominator = denominator.calculate(level);
                if denominator == 0.0 {
                    0.0
                } else {
                    numerator.calculate(level) / denominator
                }
            }
            Self::LevelsSquared { added } => level.wrapping_mul(level) as f32 + *added,
            Self::Linear {
                base,
                per_level_above_first,
            } => *base + *per_level_above_first * level.wrapping_sub(1) as f32,
            Self::Lookup { values, fallback } => {
                if level >= 1 && (level as usize) <= values.len() {
                    values[level as usize - 1]
                } else {
                    fallback.calculate(level)
                }
            }
        }
    }
}

/// `Mth.clamp(float, float, float)`：`value < min` 取 `min`，否则 `Math.min(value, max)`。
///
/// `Mth.clamp(float, float, float)`: `min` when `value < min`, else `Math.min(value, max)`.
pub fn mth_clamp(value: f32, min: f32, max: f32) -> f32 {
    if value < min {
        min
    } else if value.is_nan() || max.is_nan() {
        f32::NAN
    } else {
        value.min(max)
    }
}

/// 官方 `EnchantmentValueEffect`。缺省是不改值的空 `all_of`。
/// Official `EnchantmentValueEffect`. The default is an empty `all_of` that leaves the value alone.
#[derive(Debug, Clone, PartialEq)]
pub enum ValueEffect {
    Add(LevelValue),
    Multiply(LevelValue),
    Set(LevelValue),
    RemoveBinomial(LevelValue),
    Exponential {
        base: LevelValue,
        exponent: LevelValue,
    },
    AllOf(Vec<ValueEffect>),
}

impl Default for ValueEffect {
    fn default() -> Self {
        Self::AllOf(Vec::new())
    }
}

impl ValueEffect {
    /// 有没有要取随机数的部分（`remove_binomial`）。
    /// Whether any part draws random numbers (`remove_binomial`).
    pub fn uses_random(&self) -> bool {
        match self {
            Self::RemoveBinomial(_) => true,
            Self::AllOf(effects) => effects.iter().any(Self::uses_random),
            _ => false,
        }
    }
}

/// 官方 `EnchantmentAttributeEffect`。
#[derive(Debug, Clone, PartialEq)]
pub struct AttributeEffect {
    /// 修饰符 ID 的前缀；官方给每个槽位加 `/<槽位名>` 后缀。
    /// The modifier id prefix; official appends `/<slot name>` per slot.
    pub id: String,
    /// 属性注册表 ID。
    /// Attribute registry id.
    pub attribute: i32,
    pub amount: LevelValue,
    pub operation: AttributeOperation,
}

/// 官方 `AttributeModifier.Operation`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributeOperation {
    AddValue,
    AddMultipliedBase,
    AddMultipliedTotal,
}

/// 官方 `EnchantmentEntityEffect` 和 `EnchantmentLocationBasedEffect`（多一个 `Attribute`）。
///
/// Official `EnchantmentEntityEffect` and `EnchantmentLocationBasedEffect` (which adds `Attribute`).
/// The default is an empty `all_of` that does nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum EntityEffect {
    AllOf(Vec<EntityEffect>),
    ApplyMobEffect {
        /// `mob_effect` 注册表 ID。
        effects: HolderSet,
        min_duration: LevelValue,
        max_duration: LevelValue,
        min_amplifier: LevelValue,
        max_amplifier: LevelValue,
    },
    ApplyExhaustion(LevelValue),
    ApplyImpulse {
        direction: [f64; 3],
        coordinate_scale: [f64; 3],
        magnitude: LevelValue,
    },
    Attribute(AttributeEffect),
    ChangeItemDamage(LevelValue),
    DamageEntity {
        min_damage: LevelValue,
        max_damage: LevelValue,
        /// 伤害类型的键。
        damage_type: String,
    },
    Explode(Box<Explode>),
    Ignite(LevelValue),
    PlaySound {
        sounds: Vec<SoundRef>,
        volume: FloatProvider,
        pitch: FloatProvider,
    },
    ReplaceBlock {
        offset: [i32; 3],
        predicate: Option<BlockCheck>,
        block_state: StateSource,
        trigger_game_event: Option<String>,
    },
    ReplaceDisk {
        radius: LevelValue,
        height: LevelValue,
        offset: [i32; 3],
        predicate: Option<BlockCheck>,
        block_state: StateSource,
        trigger_game_event: Option<String>,
    },
    RunFunction(String),
    SetBlockProperties {
        properties: Vec<(String, String)>,
        offset: [i32; 3],
        trigger_game_event: Option<String>,
    },
    SpawnParticles {
        particle: Particle,
        horizontal_position: PositionSource,
        vertical_position: PositionSource,
        horizontal_velocity: VelocitySource,
        vertical_velocity: VelocitySource,
        speed: FloatProvider,
    },
    SummonEntity {
        /// `entity_type` 注册表 ID。
        entities: HolderSet,
        join_team: bool,
    },
}

impl Default for EntityEffect {
    fn default() -> Self {
        Self::AllOf(Vec::new())
    }
}

/// 官方 `ExplodeEffect`。
#[derive(Debug, Clone, PartialEq)]
pub struct Explode {
    pub attribute_to_user: bool,
    pub damage_type: Option<String>,
    pub knockback_multiplier: Option<LevelValue>,
    /// `block` 注册表 ID。
    pub immune_blocks: Option<std::sync::Arc<HolderSet>>,
    pub offset: [f64; 3],
    pub radius: LevelValue,
    pub create_fire: bool,
    pub block_interaction: BlockInteraction,
    pub small_particle: Particle,
    pub large_particle: Particle,
    /// `block_particles`：炸掉的方块飞出的加权粒子表，缺省为空。
    /// `block_particles`: the weighted particles blown out of broken blocks, empty by default.
    pub block_particles: Vec<ExplosionParticle>,
    pub sound: SoundRef,
}

/// 官方 `Weighted<ExplosionParticleInfo>`：粒子、`scaling`（缺省 1）、`speed`（缺省 1）和权重。
///
/// The official `Weighted<ExplosionParticleInfo>`: the particle, `scaling` (default 1), `speed`
/// (default 1) and the weight.
#[derive(Debug, Clone, PartialEq)]
pub struct ExplosionParticle {
    pub particle: Particle,
    pub scaling: f32,
    pub speed: f32,
    pub weight: i32,
}

/// 官方 `Level.ExplosionInteraction`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockInteraction {
    None,
    Block,
    Mob,
    Tnt,
    Trigger,
}

/// 一个粒子：类型 ID 和按官方 `StreamCodec` 写好的选项字节（简单粒子没有选项）。
///
/// A particle: its type id and the option bytes written as the official `StreamCodec` does (simple
/// particles have none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Particle {
    pub kind: i32,
    pub options: Vec<u8>,
}

/// 官方 `SpawnParticlesEffect.PositionSource`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PositionSource {
    pub in_bounding_box: bool,
    pub offset: f32,
    pub scale: f32,
}

/// 官方 `SpawnParticlesEffect.VelocitySource`。
#[derive(Debug, Clone, PartialEq)]
pub struct VelocitySource {
    pub movement_scale: f32,
    pub base: FloatProvider,
}

/// 官方 `FloatProvider`。
#[derive(Debug, Clone, PartialEq)]
pub enum FloatProvider {
    Constant(f32),
    Uniform {
        min_inclusive: f32,
        max_exclusive: f32,
    },
    ClampedNormal {
        mean: f32,
        deviation: f32,
        min: f32,
        max: f32,
    },
    Trapezoid {
        min: f32,
        max: f32,
        plateau: f32,
    },
}

/// 官方 `BlockStateProvider`：附魔效果里只建模固定状态。
/// Official `BlockStateProvider`: only a fixed state is modelled for enchantment effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateSource {
    Simple(u32),
}

/// 世界生成的 `BlockPredicate`（`replace_block`、`replace_disk` 用）。
/// The worldgen `BlockPredicate` (used by `replace_block` and `replace_disk`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockCheck {
    MatchingBlockTag { offset: [i32; 3], tag: String },
    MatchingBlocks { offset: [i32; 3], blocks: HolderSet },
    MatchingFluids { offset: [i32; 3], fluids: HolderSet },
    Unobstructed { offset: [i32; 3] },
    Solid { offset: [i32; 3] },
    Replaceable { offset: [i32; 3] },
    InsideWorldBounds { offset: [i32; 3] },
    AllOf(Vec<BlockCheck>),
    AnyOf(Vec<BlockCheck>),
    Not(Box<BlockCheck>),
    True,
    Unsupported(String),
}

// ---- 条件 / conditions ----

/// 附魔效果的 `requirements`：附魔用得到的战利品条件。
///
/// The `requirements` of enchantment effects: the loot conditions enchantments use.
#[derive(Debug, Clone, PartialEq)]
pub enum Condition {
    AllOf(Vec<Condition>),
    AnyOf(Vec<Condition>),
    Inverted(Box<Condition>),
    RandomChance(Chance),
    RandomChanceWithEnchantedBonus {
        unenchanted_chance: f32,
        enchanted_chance: LevelValue,
        enchantment: i32,
    },
    EntityProperties {
        entity: EntityTarget,
        predicate: Option<Box<EntityPredicate>>,
    },
    DamageSourceProperties(Option<Box<DamageSourcePredicate>>),
    MatchTool(Option<Box<ItemPredicate>>),
    LocationCheck {
        predicate: Option<Box<LocationPredicate>>,
        offset: [i32; 3],
    },
    WeatherCheck {
        raining: Option<bool>,
        thundering: Option<bool>,
    },
    EnchantmentActiveCheck(bool),
    KilledByPlayer,
    SurvivesExplosion,
    TableBonus {
        enchantment: i32,
        chances: Vec<f32>,
    },
    /// 没有建模的条件类型，求值为假。
    /// A condition type that is not modelled; evaluates to false.
    Unsupported(String),
}

/// `random_chance` 的 `chance`。
/// The `chance` of `random_chance`.
#[derive(Debug, Clone, PartialEq)]
pub enum Chance {
    Constant(f32),
    /// `enchantment_level`：按附魔等级算。
    /// `enchantment_level`: computed from the enchantment level.
    EnchantmentLevel(LevelValue),
    Unsupported(String),
}

/// 官方 `LootContext.EntityTarget`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityTarget {
    This,
    Attacker,
    DirectAttacker,
    AttackingPlayer,
    TargetEntity,
    InteractingEntity,
}

/// 官方 `MinMaxBounds.Doubles`。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Bounds {
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl Bounds {
    /// `MinMaxBounds.Doubles.matches`。
    pub fn matches(self, value: f64) -> bool {
        self.min.is_none_or(|min| min <= value) && self.max.is_none_or(|max| value <= max)
    }

    /// `MinMaxBounds.Doubles.matchesSqr`：两端平方后比。
    /// `MinMaxBounds.Doubles.matchesSqr`: compare against the squared ends.
    pub fn matches_sqr(self, value: f64) -> bool {
        self.min.is_none_or(|min| min * min <= value)
            && self.max.is_none_or(|max| value <= max * max)
    }

    pub fn is_any(self) -> bool {
        self.min.is_none() && self.max.is_none()
    }
}

/// 官方 `MinMaxBounds.Ints`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IntBounds {
    pub min: Option<i32>,
    pub max: Option<i32>,
}

impl IntBounds {
    pub fn matches(self, value: i32) -> bool {
        self.min.is_none_or(|min| min <= value) && self.max.is_none_or(|max| value <= max)
    }
}

/// 官方 26.3 `EntityPredicate`：以子谓词类型为键的表。
///
/// Official 26.3 `EntityPredicate`: a map keyed by sub-predicate type.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EntityPredicate {
    /// `entity_type` 注册表 ID。
    pub entity_type: Option<HolderSet>,
    pub flags: Option<EntityFlags>,
    pub location: Option<LocationPredicate>,
    pub stepping_on: Option<LocationPredicate>,
    pub movement_affected_by: Option<LocationPredicate>,
    pub movement: Option<Movement>,
    pub vehicle: Option<Box<EntityPredicate>>,
    pub passenger: Option<Box<EntityPredicate>>,
    pub targeted_entity: Option<Box<EntityPredicate>>,
    pub periodic_tick: Option<i32>,
    pub player: Option<PlayerPredicate>,
    /// 没有建模的子谓词类型；有任何一个时整个谓词求值为假。
    /// Sub-predicate types that are not modelled; any one makes the whole predicate false.
    pub unsupported: Vec<String>,
}

/// 官方 `EntityFlagsPredicate`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EntityFlags {
    pub is_on_ground: Option<bool>,
    pub is_on_fire: Option<bool>,
    pub is_sneaking: Option<bool>,
    pub is_sprinting: Option<bool>,
    pub is_swimming: Option<bool>,
    pub is_flying: Option<bool>,
    pub is_baby: Option<bool>,
    pub is_in_water: Option<bool>,
    pub is_fall_flying: Option<bool>,
}

/// 官方 `MovementPredicate`。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Movement {
    pub x: Bounds,
    pub y: Bounds,
    pub z: Bounds,
    pub speed: Bounds,
    pub horizontal_speed: Bounds,
    pub vertical_speed: Bounds,
    pub fall_distance: Bounds,
}

/// 官方 `PlayerPredicate` 里建模的部分：游戏模式和饱食度。
/// The modelled part of official `PlayerPredicate`: game mode and food.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlayerPredicate {
    /// 游戏模式的序列化名；`None` 是不限。
    /// Serialized game mode names; `None` means any.
    pub gamemode: Option<Vec<String>>,
    pub food_level: Option<IntBounds>,
    pub saturation: Option<Bounds>,
    pub unsupported: Vec<String>,
}

/// 官方 `LocationPredicate`。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LocationPredicate {
    pub x: Bounds,
    pub y: Bounds,
    pub z: Bounds,
    /// 群系的键或标签。
    /// Biome keys or a tag.
    pub biomes: Option<KeySet>,
    /// 结构的键或标签。
    /// Structure keys or a tag.
    pub structures: Option<KeySet>,
    pub dimension: Option<String>,
    pub smokey: Option<bool>,
    pub light: Option<IntBounds>,
    pub block: Option<BlockMatch>,
    pub fluid: Option<FluidMatch>,
    pub can_see_sky: Option<bool>,
    pub unsupported: Vec<String>,
}

/// 按键写的 `HolderSet`（世界生成表，服务端按名字比）。
/// A `HolderSet` by key (worldgen tables, compared by name on the server).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySet {
    Tag(String),
    Keys(Vec<String>),
}

/// 官方 `BlockPredicate`（进度谓词里的那个）。
/// Official `BlockPredicate` (the advancement predicate one).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BlockMatch {
    /// `block` 注册表 ID。
    pub blocks: Option<HolderSet>,
    pub state: Vec<(String, StateValue)>,
    pub unsupported: Vec<String>,
}

/// 官方 `FluidPredicate`。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FluidMatch {
    /// `fluid` 注册表 ID。
    pub fluids: Option<HolderSet>,
    pub state: Vec<(String, StateValue)>,
}

/// 官方 `StatePropertiesPredicate` 里的一项：精确值或者区间。
/// One entry of official `StatePropertiesPredicate`: an exact value or a range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateValue {
    Exact(String),
    Range {
        min: Option<String>,
        max: Option<String>,
    },
}

/// 官方 `DamageSourcePredicate`。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DamageSourcePredicate {
    /// （伤害类型标签，期望值）。
    /// (damage type tag, expected).
    pub tags: Vec<(String, bool)>,
    pub direct_entity: Option<EntityPredicate>,
    pub source_entity: Option<EntityPredicate>,
    pub is_direct: Option<bool>,
}

/// 官方 `ItemPredicate` 里建模的部分。
/// The modelled part of official `ItemPredicate`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemPredicate {
    /// `item` 注册表 ID。
    pub items: Option<HolderSet>,
    pub count: IntBounds,
    pub unsupported: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `LevelBasedValue` 各种写法的算术照官方 `calculate`。
    /// The arithmetic of every `LevelBasedValue` shape follows official `calculate`.
    #[test]
    fn level_values_calculate_like_vanilla() {
        let linear = LevelValue::Linear {
            base: 2.0,
            per_level_above_first: 0.5,
        };
        assert_eq!(linear.calculate(1), 2.0);
        assert_eq!(linear.calculate(3), 3.0);
        let lookup = LevelValue::Lookup {
            values: vec![1.2, 1.75, 2.2],
            fallback: Box::new(LevelValue::Linear {
                base: 1.5,
                per_level_above_first: 0.35,
            }),
        };
        assert_eq!(lookup.calculate(2), 1.75);
        assert_eq!(lookup.calculate(5), 1.5 + 0.35 * 4.0);
        assert_eq!(lookup.calculate(0), 1.5 - 0.35);
        let fraction = LevelValue::Fraction {
            numerator: Box::new(LevelValue::Constant(1.0)),
            denominator: Box::new(LevelValue::Constant(0.0)),
        };
        assert_eq!(fraction.calculate(1), 0.0);
        let clamped = LevelValue::Clamped {
            value: Box::new(LevelValue::LevelsSquared { added: 0.0 }),
            min: 0.0,
            max: 10.0,
        };
        assert_eq!(clamped.calculate(5), 10.0);
        assert_eq!(clamped.calculate(2), 4.0);
        let exponent = LevelValue::Exponent {
            base: Box::new(LevelValue::Constant(2.0)),
            power: Box::new(LevelValue::Linear {
                base: 1.0,
                per_level_above_first: 1.0,
            }),
        };
        assert_eq!(exponent.calculate(3), 8.0);
        assert_eq!(
            Cost {
                base: 5,
                per_level_above_first: 8
            }
            .at(3),
            21
        );
    }

    #[test]
    fn bounds_compare_inclusively() {
        let bounds = Bounds {
            min: Some(1.5),
            max: None,
        };
        assert!(bounds.matches(1.5));
        assert!(!bounds.matches(1.4));
        assert!(bounds.matches_sqr(2.25));
        assert!(!bounds.matches_sqr(2.0));
        assert!(Bounds::default().is_any());
    }
}
