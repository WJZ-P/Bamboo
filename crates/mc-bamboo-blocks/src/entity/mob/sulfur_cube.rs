//! 硫磺方块怪：官方 `AbstractCubeMob` → `SulfurCube`。
//!
//! 尺寸、跳跃移动和分裂沿用 [`super::slime`] 的 `AbstractCubeMob` 建模；这里放
//! 原型表、吞下的方块、导火索和「装了方块就不再跳/不再转」的控制差异。
//!
//! Sulfur cubes: vanilla `AbstractCubeMob` → `SulfurCube`. Dimensions, hopping and
//! splitting reuse the slime-side `AbstractCubeMob` model; this module holds the
//! archetype table, the swallowed block, the fuse and the controls that stop
//! jumping/turning once a block is equipped.

use mc_bamboo_core::{Vec3, mth};
use mc_bamboo_data::{
    enchantment::{AttributeOperation, FloatProvider},
    keyed::with_sulfur_cubes,
    sulfur,
    variant::SoundRef,
};
use mc_bamboo_data::{
    entity_types,
    registries::attribute,
    tags::{fluid_tags, item_tags},
};
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::{
    Attributes, Mob, MobType,
    attributes::Attribute,
    equine::Voice,
    goals::{Goal, GoalSelector, WrappedGoal},
    navigation::Navigation,
    slime,
};
use crate::entity::Entity;

/// `SulfurCube.MIN_SIZE` / `MAX_SIZE` / `SPLIT_COUNT` / `PICKUP_TIMER_DURATION`。
pub const MIN_SIZE: i32 = 1;
pub const MAX_SIZE: i32 = 2;
pub const SPLIT_COUNT: i32 = 2;
pub const PICKUP_TIMER_DURATION: i32 = 100;

/// 核心表的十二种原型。包改表时用本世界注册号查定义。
/// The twelve core archetypes. Modified tables use world registry ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Archetype {
    Bouncy,
    Explosive,
    FastFlat,
    FastSliding,
    HighResistance,
    Hot,
    Light,
    Regular,
    SlowBouncy,
    SlowFlat,
    SlowSliding,
    Sticky,
}

impl Archetype {
    /// 注册表名字（不带命名空间）。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Bouncy => "bouncy",
            Self::Explosive => "explosive",
            Self::FastFlat => "fast_flat",
            Self::FastSliding => "fast_sliding",
            Self::HighResistance => "high_resistance",
            Self::Hot => "hot",
            Self::Light => "light",
            Self::Regular => "regular",
            Self::SlowBouncy => "slow_bouncy",
            Self::SlowFlat => "slow_flat",
            Self::SlowSliding => "slow_sliding",
            Self::Sticky => "sticky",
        }
    }

    /// `register` 传进去的 `items` 标签（`ItemTags.SULFUR_CUBE_ARCHETYPE_*`）。
    ///
    /// The `items` tag passed to `register`.
    pub const fn item_tag(self) -> mc_bamboo_data::ItemTag {
        use mc_bamboo_data::tags::item_tags as tags;
        match self {
            Self::Bouncy => tags::SULFUR_CUBE_ARCHETYPE_BOUNCY,
            Self::Explosive => tags::SULFUR_CUBE_ARCHETYPE_EXPLOSIVE,
            Self::FastFlat => tags::SULFUR_CUBE_ARCHETYPE_FAST_FLAT,
            Self::FastSliding => tags::SULFUR_CUBE_ARCHETYPE_FAST_SLIDING,
            Self::HighResistance => tags::SULFUR_CUBE_ARCHETYPE_HIGH_RESISTANCE,
            Self::Hot => tags::SULFUR_CUBE_ARCHETYPE_HOT,
            Self::Light => tags::SULFUR_CUBE_ARCHETYPE_LIGHT,
            Self::Regular => tags::SULFUR_CUBE_ARCHETYPE_REGULAR,
            Self::SlowBouncy => tags::SULFUR_CUBE_ARCHETYPE_SLOW_BOUNCY,
            Self::SlowFlat => tags::SULFUR_CUBE_ARCHETYPE_SLOW_FLAT,
            Self::SlowSliding => tags::SULFUR_CUBE_ARCHETYPE_SLOW_SLIDING,
            Self::Sticky => tags::SULFUR_CUBE_ARCHETYPE_STICKY,
        }
    }
}

pub const ARCHETYPES: [Archetype; 12] = [
    Archetype::Bouncy,
    Archetype::Explosive,
    Archetype::FastFlat,
    Archetype::FastSliding,
    Archetype::HighResistance,
    Archetype::Hot,
    Archetype::Light,
    Archetype::Regular,
    Archetype::SlowBouncy,
    Archetype::SlowFlat,
    Archetype::SlowSliding,
    Archetype::Sticky,
];

/// `archetype(kr, bounciness, friction, airDrag)` 的四个数。`kr` 以「减去的
/// 击退抗性」形式存：官方 `add(KNOCKBACK_RESISTANCE, -kr)`。
///
/// The four numbers of `archetype(kr, bounciness, friction, airDrag)`. `kr` is
/// stored as the subtracted knockback resistance: vanilla adds `-kr`.
#[derive(Debug, Clone, PartialEq)]
pub struct ArchetypeFacts {
    pub knockback_resistance: f64,
    pub bounciness: f64,
    pub friction: f64,
    pub air_drag: f64,
    pub buoyant: bool,
    /// `ExplosionData(power, causesFire, fuse)`；只有 explosive 原型有。
    pub explosion: Option<ExplosionData>,
    /// `ContactDamage`；只有 hot 原型有。
    pub contact_damage: Option<ContactDamage>,
    pub knockback_modifiers: KnockbackModifiers,
    pub sound_settings: SoundSettings,
}

/// `SulfurCubeArchetype.ExplosionData`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExplosionData {
    pub power: f32,
    pub causes_fire: bool,
    pub fuse: i32,
}

/// `SulfurCubeArchetype.ContactDamage`。HOT 是 1 点 `sulfur_cube_hot`，
/// `attributeToSource = false`。
#[derive(Debug, Clone, PartialEq)]
pub struct ContactDamage {
    pub damage_type: super::DamageKind,
    pub amount: FloatProvider,
    pub attribute_to_source: bool,
}

/// `SulfurCubeArchetype.KnockbackModifiers`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KnockbackModifiers {
    pub horizontal_power: f32,
    pub vertical_power: f32,
}

pub use mc_bamboo_data::sulfur::SoundSettings;

pub const DEFAULT_KNOCKBACK_MODIFIERS: KnockbackModifiers = KnockbackModifiers {
    horizontal_power: 0.33,
    vertical_power: 0.06,
};

pub const DEFAULT_SOUND_SETTINGS: SoundSettings = SoundSettings {
    hit_sound: SoundRef::Registered("minecraft:entity.sulfur_cube.regular.hit"),
    push_sound: SoundRef::Registered("minecraft:entity.sulfur_cube.regular.push"),
    push_sound_impulse_threshold: 0.2,
    push_sound_cooldown: 0.5,
};

/// `SulfurCubeArchetypes.bootstrap` 里每个 `register` 调用的全部数值。
/// `soundSettings` 的两个事件名按 `entity.sulfur_cube.<key>.hit/push` 拼，
/// 12 个原型无一例外。
///
/// Every `register` call of `SulfurCubeArchetypes.bootstrap`. The two sound names
/// follow `entity.sulfur_cube.<key>.hit/push` for all twelve archetypes.
pub const fn facts(kind: Archetype) -> ArchetypeFacts {
    use Archetype::*;
    let (kr, bouncy, friction, air_drag, buoyant) = match kind {
        Regular => (1.0, 0.5, 0.3, 0.1, true),
        Bouncy => (2.0, 0.9, 0.3, 0.01, true),
        SlowBouncy => (-0.4, 0.6, 0.3, 0.05, false),
        SlowFlat => (-0.5, 0.4, 0.4, 0.1, false),
        FastFlat => (1.0, 0.5, 0.2, 0.01, false),
        Light => (1.0, 1.0, 0.3, 1.8, true),
        FastSliding => (-0.5, 0.1, 0.05, 0.01, false),
        SlowSliding => (-0.8, 0.1, 0.05, 0.01, false),
        Sticky => (2.0, 0.0, 2.0, 0.01, false),
        HighResistance => (-0.7, 0.2, 1.0, 0.01, false),
        Explosive => (1.0, 0.5, 0.3, 0.3, true),
        Hot => (1.0, 0.5, 0.3, 0.1, true),
    };
    let (horizontal, vertical, impulse, cooldown) = match kind {
        Regular => (0.4125, 0.09, 0.2, 0.5),
        Bouncy => (0.4125, 0.105, 0.3, 0.7),
        SlowBouncy => (0.4125, 0.24, 0.05, 0.5),
        SlowFlat => (0.4125, 0.105, 0.03, 0.9),
        FastFlat => (0.9125, 0.09, 0.03, 0.9),
        Light => (0.4125, 0.18, 0.2, 0.7),
        FastSliding => (0.6625, 0.09, 0.05, 1.0),
        SlowSliding => (0.4125, 0.09, 0.02, 1.0),
        Sticky => (0.4125, 0.09, 0.05, 0.5),
        HighResistance => (0.4125, 0.09, 0.03, 0.7),
        Explosive => (0.4125, 0.09, 0.1, 0.7),
        Hot => (0.4125, 0.09, 0.2, 0.7),
    };
    let (hit, push) = sound_names(kind);
    ArchetypeFacts {
        knockback_resistance: kr,
        bounciness: bouncy,
        friction,
        air_drag,
        buoyant,
        explosion: match kind {
            Explosive => Some(ExplosionData {
                power: 3.0,
                causes_fire: false,
                fuse: 120,
            }),
            _ => None,
        },
        contact_damage: match kind {
            Hot => Some(ContactDamage {
                damage_type: super::DamageKind::SulfurCubeHot,
                amount: FloatProvider::Constant(1.0),
                attribute_to_source: false,
            }),
            _ => None,
        },
        knockback_modifiers: KnockbackModifiers {
            horizontal_power: horizontal,
            vertical_power: vertical,
        },
        sound_settings: SoundSettings {
            hit_sound: SoundRef::Registered(hit),
            push_sound: SoundRef::Registered(push),
            push_sound_impulse_threshold: impulse,
            push_sound_cooldown: cooldown,
        },
    }
}

const fn sound_names(kind: Archetype) -> (&'static str, &'static str) {
    use Archetype::*;
    match kind {
        Regular => (
            "minecraft:entity.sulfur_cube.regular.hit",
            "minecraft:entity.sulfur_cube.regular.push",
        ),
        Bouncy => (
            "minecraft:entity.sulfur_cube.bouncy.hit",
            "minecraft:entity.sulfur_cube.bouncy.push",
        ),
        SlowBouncy => (
            "minecraft:entity.sulfur_cube.slow_bouncy.hit",
            "minecraft:entity.sulfur_cube.slow_bouncy.push",
        ),
        SlowFlat => (
            "minecraft:entity.sulfur_cube.slow_flat.hit",
            "minecraft:entity.sulfur_cube.slow_flat.push",
        ),
        FastFlat => (
            "minecraft:entity.sulfur_cube.fast_flat.hit",
            "minecraft:entity.sulfur_cube.fast_flat.push",
        ),
        Light => (
            "minecraft:entity.sulfur_cube.light.hit",
            "minecraft:entity.sulfur_cube.light.push",
        ),
        FastSliding => (
            "minecraft:entity.sulfur_cube.fast_sliding.hit",
            "minecraft:entity.sulfur_cube.fast_sliding.push",
        ),
        SlowSliding => (
            "minecraft:entity.sulfur_cube.slow_sliding.hit",
            "minecraft:entity.sulfur_cube.slow_sliding.push",
        ),
        Sticky => (
            "minecraft:entity.sulfur_cube.sticky.hit",
            "minecraft:entity.sulfur_cube.sticky.push",
        ),
        HighResistance => (
            "minecraft:entity.sulfur_cube.high_resistance.hit",
            "minecraft:entity.sulfur_cube.high_resistance.push",
        ),
        Explosive => (
            "minecraft:entity.sulfur_cube.explosive.hit",
            "minecraft:entity.sulfur_cube.explosive.push",
        ),
        Hot => (
            "minecraft:entity.sulfur_cube.hot.hit",
            "minecraft:entity.sulfur_cube.hot.push",
        ),
    }
}

/// 按注册表顺序列出与物品匹配的全部原型编号。
/// All matching archetype ids in registry order.
pub fn matching_archetypes(stack: &ItemStack) -> Vec<usize> {
    if stack.is_empty() {
        return Vec::new();
    }
    if let Some(matches) = with_sulfur_cubes(|table| {
        table
            .iter()
            .enumerate()
            .filter_map(|(id, entry)| {
                entry
                    .items
                    .contains("minecraft:item", stack.item)
                    .then_some(id)
            })
            .collect()
    }) {
        return matches;
    }
    ARCHETYPES
        .iter()
        .enumerate()
        .filter_map(|(id, kind)| {
            mc_bamboo_data::item_tag(kind.item_tag().name)
                .is_some_and(|ids| ids.contains(&stack.item))
                .then_some(id)
        })
        .collect()
}

/// 吞下的方块、原型派生值和计时器。
/// The swallowed block, derived archetype values and timers.
#[derive(Debug, Clone, PartialEq)]
pub struct SulfurCubeState {
    /// BODY 槽里的物品（一股脑存进装备表，这里留一份方便读）。
    pub body: ItemStack,
    /// `pickupTimer`：剪掉方块后 100 刻不再捡。
    pub pickup_timer: i32,
    /// `pushSoundCooldown`。
    pub push_sound_cooldown: i32,
    /// `fuse`，-1 表示没点燃。
    pub fuse: i32,
    /// `MAX_FUSE` 同步元数据。
    pub max_fuse: i32,
    /// `FROM_BUCKET` 同步元数据。
    pub from_bucket: bool,
    /// `floatsInLiquids`：匹配原型里任何一个 `buoyant` 就为真。
    pub floats_in_liquids: bool,
    pub explosion: Option<ExplosionData>,
    pub contact_damages: Vec<ContactDamage>,
    pub knockback_modifiers: KnockbackModifiers,
    /// 当前生效的原型（供存档/对拍读）。
    pub archetypes: Vec<usize>,
}

impl SulfurCubeState {
    /// 声音取最后一个匹配原型。按需借用定义，避免每个生物都携带两份内联音效。
    /// Borrow the last matching archetype's sounds on demand, keeping inline sounds out of every mob.
    pub fn with_sound_settings<R>(&self, read: impl Fn(&SoundSettings) -> R) -> R {
        let Some(&id) = self.archetypes.last() else {
            return read(&DEFAULT_SOUND_SETTINGS);
        };
        if let Some(result) = with_sulfur_cubes(|table| {
            read(
                table
                    .get(id)
                    .map_or(&DEFAULT_SOUND_SETTINGS, |entry| &entry.sounds),
            )
        }) {
            return result;
        }
        match ARCHETYPES.get(id) {
            Some(&kind) => read(&facts(kind).sound_settings),
            None => read(&DEFAULT_SOUND_SETTINGS),
        }
    }
}

impl Default for SulfurCubeState {
    fn default() -> Self {
        Self {
            body: ItemStack::empty(),
            pickup_timer: 0,
            push_sound_cooldown: 0,
            fuse: -1,
            max_fuse: -1,
            from_bucket: false,
            floats_in_liquids: false,
            explosion: None,
            contact_damages: Vec::new(),
            knockback_modifiers: DEFAULT_KNOCKBACK_MODIFIERS,
            archetypes: Vec::new(),
        }
    }
}

/// `SulfurCube.createSulfurCubeAttributes()`：`Mob.createMobAttributes()` 加
/// `TEMPT_RANGE = 8.0`。
///
/// `SulfurCube.createSulfurCubeAttributes()`: `Mob.createMobAttributes()` plus
/// `TEMPT_RANGE = 8.0`.
pub fn attributes() -> Attributes {
    use mc_bamboo_data::registries::attribute_defaults as defaults;
    let mut table = Attributes::skeleton();
    table.set_base(attribute::MOVEMENT_SPEED, defaults::MOVEMENT_SPEED);
    table.set_base(attribute::TEMPT_RANGE, 8.0);
    table
}

/// `AbstractCubeMob.getDefaultDimensions`：官方 `EntityTypes.SULFUR_CUBE`
/// 的 `sized(0.49, 0.49).eyeHeight(0.175)` 乘大小。
///
/// `AbstractCubeMob.getDefaultDimensions`: the `sized(0.49, 0.49).eyeHeight(0.175)`
/// entity type scaled by the size.
pub const fn dimensions(size: i32) -> (f32, f32, f32) {
    let facts = &entity_types::FACTS[MobType::SulfurCube.entity_type() as usize];
    let scale = size as f32;
    (facts.width * scale, facts.height * scale, 0.175 * scale)
}

/// `SulfurCube.setCubeMobHealth`：`MAX_HEALTH = 4 * size`。
pub fn set_cube_mob_health(mob: &mut Mob, size: i32) {
    mob.attributes
        .set_base(attribute::MAX_HEALTH, f64::from(size * 4));
}

/// `AbstractCubeMob.setSize` 在硫磺方块怪上的覆写：血量是 `4 * size`，
/// 移速和攻击力沿用父类公式。`SulfurCube.setSpawnSize` 用幼年 1、成年 2。
///
/// The sulfur-cube override of `AbstractCubeMob.setSize`: health is `4 * size`
/// while speed and attack damage keep the parent formulas.
pub fn set_size(me: &mut Entity, mob: &mut Mob, size: i32, update_health: bool) {
    // 生成、分裂、读档时实体还没进过水，不取数；`/data` 改一只在水里的实体的大小时，掷中的
    // 溅水照 `doWaterSplashEffect` 放声音（粒子是 `addParticle`，服务端不发）。这条路没有
    // 实体上下文，`SPLASH` 游戏事件不发，和没有上下文的长大一样。
    // Spawning, splitting and loading happen before the entity has touched water, so nothing
    // is drawn; when `/data` resizes a mob in water, a rolled splash plays its sound as
    // `doWaterSplashEffect` does (the particles are `addParticle`, never sent by a server).
    // With no entity context here the `SPLASH` game event is not posted, as for growing up
    // without one.
    if let Some(splash) = resize(me, mob, size, update_health) {
        super::motion::play_mob_splash_sound(me, mob, splash);
    }
    if update_health && size == 1 && mob.age >= 0 {
        mob.age = -24000;
    }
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
    let (width, height, eye) = dimensions(actual);
    me.dimensions = (width, height);
    mob.eye_height = eye;
    let splash = changed
        .then(|| super::slime::resized_in_water(me, mob))
        .flatten();
    // 官方 `AbstractCubeMob.setSize` 走 `getAttribute(...)`，会懒创建这两个实例，
    // 存档时因此多写两条 `attributes`。
    mob.attributes.instance(attribute::MAX_HEALTH);
    mob.attributes.instance(attribute::MOVEMENT_SPEED);
    set_cube_mob_health(mob, actual);
    mob.attributes.set_base(
        attribute::MOVEMENT_SPEED,
        f64::from(0.2_f32 + 0.1_f32 * actual as f32),
    );
    if update_health {
        mob.health = mob.attributes.value(attribute::MAX_HEALTH) as f32;
    }
    mob.attributes
        .set_base(attribute::ATTACK_DAMAGE, f64::from(actual));
    splash
}

/// `SulfurCube.ageBoundaryReached` 长成成年的一支：`setSize(2, true)`。大小从 1 变成 2 时
/// `onSyncedDataUpdated(ID_SIZE)` 先 `refreshDimensions`——`AbstractCubeMob` 的覆写把
/// `fudgePositionAfterSizeChange` 挪过的位置原样设回去，所以位置不动——再对齐朝向、在水里掷溅水。
/// `ctx` 为空（休眠档）时溅水只放声音，不发 `SPLASH`。
///
/// The growing-up branch of `SulfurCube.ageBoundaryReached`: `setSize(2, true)`. Going from
/// size 1 to 2, `onSyncedDataUpdated(ID_SIZE)` first runs `refreshDimensions` (the
/// `AbstractCubeMob` override puts back whatever `fudgePositionAfterSizeChange` moved, so the
/// position stays), then snaps the yaw and rolls the water splash. Without `ctx` (a sleeping
/// mob) a splash plays its sound but posts no `SPLASH`.
pub(crate) fn grow_up(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: Option<&mut dyn crate::entity::ctx::EntityCtx>,
) {
    let Some(splash) = resize(me, mob, 2, true) else {
        return;
    };
    match ctx {
        Some(ctx) => super::motion::play_mob_splash(me, mob, ctx, splash),
        None => super::motion::play_mob_splash_sound(me, mob, splash),
    }
}

/// 属性表里要挂原型修饰的 5 个属性。官方 `Mob.createMobAttributes` 没实例化
/// 其中的 `BOUNCINESS` / `FRICTION_MODIFIER` / `AIR_DRAG_MODIFIER` 等，
/// `getAttribute` 会懒创建；这里按需要补进去。
fn ensure_archetype_attributes(table: &mut Attributes) {
    for id in [
        attribute::KNOCKBACK_RESISTANCE,
        attribute::EXPLOSION_KNOCKBACK_RESISTANCE,
        attribute::BOUNCINESS,
        attribute::FRICTION_MODIFIER,
        attribute::AIR_DRAG_MODIFIER,
    ] {
        if table.get(id).is_none() {
            let base = match id {
                attribute::AIR_DRAG_MODIFIER | attribute::FRICTION_MODIFIER => 1.0,
                _ => 0.0,
            };
            table.entries.push(Attribute::new(id, base));
        }
    }
}

/// `AttributeEntry.add` / `multiply` 生成的临时修饰符 ID。官方的 ID 是
/// 原型注册键（`minecraft:<key>`），所有 5 个修饰共用它；这里按属性分开存，
/// 移除时按同一组 ID 精确匹配。
fn modifier_id(kind: Archetype, attr: i32) -> String {
    format!("minecraft:{}/{attr}", kind.key())
}

/// `collectEquipmentChanges` 的属性部分：先移除旧原型的修饰，再逐个加上新的。
/// `multiply` 在官方里是 `ADD_MULTIPLIED_TOTAL`（`AttributeModifier.Operation` 的
/// `add / addMultipliedBase / multiply` 分别对应前三种）。
fn apply_modifiers(mob: &mut Mob, old: &[usize], new: &[usize]) {
    ensure_archetype_attributes(&mut mob.attributes);
    for kind in old.iter().filter_map(|&id| ARCHETYPES.get(id)) {
        let facts = facts(*kind);
        let mods = [
            (attribute::KNOCKBACK_RESISTANCE, -facts.knockback_resistance),
            (
                attribute::EXPLOSION_KNOCKBACK_RESISTANCE,
                -facts.knockback_resistance,
            ),
            (attribute::BOUNCINESS, facts.bounciness),
            (attribute::FRICTION_MODIFIER, facts.friction),
            (attribute::AIR_DRAG_MODIFIER, facts.air_drag),
        ];
        for (attr, _) in mods {
            if let Some(instance) = mob.attributes.instance(attr) {
                instance.remove_modifier(&modifier_id(*kind, attr));
            }
        }
    }
    for kind in new.iter().filter_map(|&id| ARCHETYPES.get(id)) {
        let facts = facts(*kind);
        let mods = [
            (
                attribute::KNOCKBACK_RESISTANCE,
                -facts.knockback_resistance,
                super::attributes::Operation::AddValue,
            ),
            (
                attribute::EXPLOSION_KNOCKBACK_RESISTANCE,
                -facts.knockback_resistance,
                super::attributes::Operation::AddValue,
            ),
            (
                attribute::BOUNCINESS,
                facts.bounciness,
                super::attributes::Operation::AddValue,
            ),
            (
                attribute::FRICTION_MODIFIER,
                facts.friction - 1.0,
                super::attributes::Operation::AddMultipliedTotal,
            ),
            (
                attribute::AIR_DRAG_MODIFIER,
                facts.air_drag - 1.0,
                super::attributes::Operation::AddMultipliedTotal,
            ),
        ];
        for (attr, amount, operation) in mods {
            if let Some(instance) = mob.attributes.instance(attr) {
                let id = modifier_id(*kind, attr);
                instance.remove_modifier(&id);
                instance.modifiers.push(super::attributes::Modifier {
                    id,
                    amount,
                    operation,
                    permanent: false,
                });
                instance.touch_sync();
            }
        }
    }
}

/// `AbstractCubeMob.registerGoals` 加 `SulfurCube.addBehaviourGoals`。
/// `SulfurCube` 覆写了 `canDealDamage()` 为假、`addTargetingGoals()` 为空，
/// 所以没有 `CubeAttack`、也没有目标选择器；`Tempt` 和 `SearchForItems`
/// 是新目标，其余三个沿用 `AbstractCubeMob`。
///
/// `AbstractCubeMob.registerGoals` plus `SulfurCube.addBehaviourGoals`. Sulfur cubes
/// override `canDealDamage()` to false and leave `addTargetingGoals()` empty, so
/// there is no `CubeAttack` and no target selector; Tempt and SearchForItems are new.
pub fn goals(navigation: &mut Navigation) -> GoalSelector {
    navigation.flags.can_float = true;
    let mut selector = GoalSelector::default();
    selector.goals = vec![
        WrappedGoal {
            priority: 1,
            running: false,
            goal: Goal::CubeFloat,
        },
        WrappedGoal {
            priority: 2,
            running: false,
            goal: Goal::SulfurCubeTempt {
                player: None,
                calm_down: 0,
            },
        },
        WrappedGoal {
            priority: 3,
            running: false,
            goal: Goal::SulfurCubeSearchForItems { target: None },
        },
        WrappedGoal {
            priority: 4,
            running: false,
            goal: Goal::CubeRandomDirection {
                chosen_degrees: 0.0,
                next_randomize_time: 0,
            },
        },
        WrappedGoal {
            priority: 5,
            running: false,
            goal: Goal::CubeKeepJumping,
        },
    ];
    selector
}

/// `SulfurCubeTemptGoal.stopNavigation`：`CubeMobMoveControl.setWantedMovement(0)`。
pub fn stop_tempt(mob: &mut Mob) {
    slime::set_wanted_movement(mob, 0.0);
}

/// `SulfurCubeLookControl.tick`：装了方块时 `yRot -= wrapDegrees90(yRot)`，
/// `yHeadRot = yRot`；没装时走通用 `LookControl`。
///
/// `SulfurCubeLookControl.tick`: with a body item, snap the yaw to the nearest
/// right angle and copy it to the head; otherwise use the common look control.
pub fn look_control_tick(me: &mut Entity, mob: &mut Mob) {
    if has_body_item(mob) {
        let wrapped = wrap_degrees_90(me.y_rot);
        me.y_rot -= wrapped;
        mob.y_head_rot = me.y_rot;
    } else {
        super::living::look_control_tick_public(me, mob);
    }
}

/// `Mth.wrapDegrees90`：`value % 90` 折回 `[-45, 45)`。
///
/// `Mth.wrapDegrees90`: `value % 90` folded into `[-45, 45)`.
fn wrap_degrees_90(value: f32) -> f32 {
    let mut wrapped = value % 90.0;
    if wrapped >= 45.0 {
        wrapped -= 90.0;
    }
    if wrapped < -45.0 {
        wrapped += 90.0;
    }
    wrapped
}

/// `SulfurCubeMobMoveControl.tick`：装了方块时什么都不做。
pub fn move_control_tick(me: &mut Entity, mob: &mut Mob) {
    if !has_body_item(mob) {
        slime::move_control_tick(me, mob);
    }
}

/// `SulfurCube.hasBodyItem()`：BODY 槽非空。
/// `SulfurCube.travelInFluid` 在 `super.travelInFluid` 之后：吞了会浮的方块时按
/// `0.2 * sin(tickCount * 0.4)` 上下摆，液面高度减 `getFluidJumpThreshold` 再加摆幅为正时
/// 往上加 `min(1, 差) * 0.04` 的速度（水里看水面，否则看岩浆面）。
///
/// After `super.travelInFluid`, `SulfurCube.travelInFluid` bobs a cube holding a floating
/// block by `0.2 * sin(tickCount * 0.4)`: when the fluid height minus
/// `getFluidJumpThreshold` plus the bob is positive it adds `min(1, that) * 0.04` upwards
/// (water when in water, lava otherwise).
pub(crate) fn float_in_fluid(me: &mut Entity, mob: &Mob) {
    if !has_body_item(mob) || !mob.sulfur_cube.floats_in_liquids {
        return;
    }
    let bob = 0.2_f32 * mth::sin(f64::from(me.tick_count as f32 * 0.4_f32));
    let tag = if me.in_water {
        fluid_tags::WATER
    } else {
        fluid_tags::LAVA
    };
    let rise = super::living::fluid_height(mob, tag) - super::living::fluid_jump_threshold(mob)
        + f64::from(bob);
    if rise > 0.0 {
        me.delta = me
            .delta
            .add(Vec3::new(0.0, rise.min(1.0) * f64::from(0.04_f32), 0.0));
    }
}

pub fn has_body_item(mob: &Mob) -> bool {
    !mob.equipment.get(EquipmentSlot::Body).is_empty()
}

/// `has_body_item` 的 const 版本，只给声音分派用。
const fn has_body_item_const(mob: &Mob) -> bool {
    !mob.sulfur_cube.body.is_empty()
}

/// `SulfurCube.isSwallowableItem()`：`#minecraft:sulfur_cube_swallowable`。
pub fn is_swallowable(stack: &ItemStack) -> bool {
    !stack.is_empty()
        && mc_bamboo_data::item_tag(item_tags::SULFUR_CUBE_SWALLOWABLE.name)
            .is_some_and(|ids| ids.contains(&stack.item))
}

fn apply_pack_archetypes(mob: &mut Mob, table: &[sulfur::Archetype], old: &[usize], new: &[usize]) {
    use super::attributes::{Modifier, Operation};
    ensure_archetype_attributes(&mut mob.attributes);
    for entry in old.iter().filter_map(|&id| table.get(id)) {
        for m in &entry.modifiers {
            mob.attributes.remove_modifier(m.attribute, &m.id);
        }
    }
    let state = &mut mob.sulfur_cube;
    for entry in new.iter().filter_map(|&id| table.get(id)) {
        state.floats_in_liquids |= entry.buoyant;
        if let Some(data) = entry.explosion {
            state.explosion = Some(ExplosionData {
                power: data.power as f32,
                causes_fire: data.causes_fire,
                fuse: data.fuse,
            });
        }
        if let Some(contact) = &entry.contact {
            state.contact_damages.push(ContactDamage {
                damage_type: super::DamageKind::from_key(&contact.damage_type)
                    .unwrap_or(super::DamageKind::Generic),
                amount: contact.amount.clone(),
                attribute_to_source: contact.attribute_to_source,
            });
        }
        state.knockback_modifiers = KnockbackModifiers {
            horizontal_power: entry.horizontal_power,
            vertical_power: entry.vertical_power,
        };
        for m in &entry.modifiers {
            let Some(instance) = mob.attributes.instance(m.attribute) else {
                continue;
            };
            let operation = match m.operation {
                AttributeOperation::AddValue => Operation::AddValue,
                AttributeOperation::AddMultipliedBase => Operation::AddMultipliedBase,
                AttributeOperation::AddMultipliedTotal => Operation::AddMultipliedTotal,
            };
            instance.remove_modifier(&m.id);
            instance.modifiers.push(Modifier {
                id: m.id.clone(),
                amount: m.amount,
                operation,
                permanent: false,
            });
            instance.touch_sync();
        }
    }
}

/// `collectEquipmentChanges`：BODY 物品变化时重算原型派生值。
/// 官方先移除旧的属性修饰、清空效果，再套上所有新匹配原型的修饰（后匹配者
/// 覆盖单值字段）。这里只更新派生值：属性修饰涉及注册表 ID，由 [`apply_modifiers`]
/// 单独处理。
///
/// `collectEquipmentChanges`: recompute the derived archetype values when the body
/// item changes. Vanilla removes the old modifiers, clears the effects, then adds
/// every newly matching archetype's modifiers (later matches overwrite singles).
pub fn collect_equipment_changes(mob: &mut Mob, new_body: ItemStack) {
    let old_archetypes = std::mem::take(&mut mob.sulfur_cube.archetypes);
    let state = &mut mob.sulfur_cube;
    state.body = new_body.clone();
    mob.equipment.set(EquipmentSlot::Body, new_body.clone());
    let matching = matching_archetypes(&new_body);
    // `collectEquipmentChanges`：装了方块就 `removeAllGoals(goal -> true)` 并
    // `Mob.setSpeed(0)`（speed 和前进输入 zza 一起清零）；卸下时 `registerGoals()` 重建目标表。
    // `collectEquipmentChanges`: with a block, `removeAllGoals(goal -> true)` and
    // `Mob.setSpeed(0)` (clearing both speed and the forward input zza); without one,
    // `registerGoals()` rebuilds the goals.
    if !new_body.is_empty() {
        mob.goals.clear_running();
        mob.speed = 0.0;
        mob.zza = 0.0;
    } else {
        let mut navigation = mob.navigation.clone();
        mob.goals = goals(&mut navigation);
    }
    state.floats_in_liquids = false;
    state.explosion = None;
    state.contact_damages.clear();
    state.knockback_modifiers = DEFAULT_KNOCKBACK_MODIFIERS;
    if with_sulfur_cubes(|table| apply_pack_archetypes(mob, table, &old_archetypes, &matching))
        .is_some()
    {
        mob.sulfur_cube.archetypes = matching;
        return;
    }
    let state = &mut mob.sulfur_cube;
    for kind in matching.iter().filter_map(|&id| ARCHETYPES.get(id)) {
        let facts = facts(*kind);
        if facts.buoyant {
            state.floats_in_liquids = true;
        }
        if let Some(explosion) = facts.explosion {
            state.explosion = Some(explosion);
        }
        if let Some(damage) = facts.contact_damage {
            state.contact_damages.push(damage);
        }
        state.knockback_modifiers = facts.knockback_modifiers;
    }
    apply_modifiers(mob, &old_archetypes, &matching);
    mob.sulfur_cube.archetypes = matching;
}

/// [`equip_item`] 吞下一个物品之后要调用方落地的部分。
///
/// What the caller lands after [`equip_item`] swallows an item.
#[derive(Debug, Clone, PartialEq)]
pub struct Swallowed {
    /// 换下来的旧方块：调用方在 [`passenger_offset`] 处 `spawnAtLocation`。
    ///
    /// The previous block, spawned by the caller at [`passenger_offset`].
    pub spat: Option<ItemStack>,
    /// `setItemSlot` 里 `onEquipItem` 的 `EQUIP` / `UNEQUIP`，来源是这只立方体。
    ///
    /// The `EQUIP` / `UNEQUIP` from `onEquipItem` inside `setItemSlot`, sourced by the cube.
    pub event: Option<crate::game_event::GameEvent>,
}

/// `equipItem`：成年、且还没吞过同种物品时把 1 个放进 BODY。官方先把别的旧方块
/// `spawnAtLocation` 吐到 `PASSENGER` 附着点均值处，再 `setItemSlotAndDropWhenKilled`
/// （`onEquipItem` 的装备声 / 事件，BODY 改成必掉），最后放吞下的声音。
///
/// `equipItem`: put one item in BODY when adult and not already carrying that item.
/// Vanilla first spits a different old block out at the average `PASSENGER` attachment,
/// then `setItemSlotAndDropWhenKilled` (the `onEquipItem` sound / event, BODY becomes a
/// guaranteed drop), and finally plays the absorb sound.
pub fn equip_item(me: &mut Entity, mob: &mut Mob, stack: &ItemStack) -> Option<Swallowed> {
    if mob.age < 0 {
        return None;
    }
    let old = mob.equipment.get(EquipmentSlot::Body).clone();
    if !old.is_empty() && old.item == stack.item {
        return None;
    }
    let mut one = stack.clone();
    one.count = 1;
    let event = super::living::on_equip_item_effects(me, mob, EquipmentSlot::Body, &old, &one);
    collect_equipment_changes(mob, one);
    mob.equipment.set_drop_chance(
        EquipmentSlot::Body,
        super::equipment::GUARANTEED_DROP_CHANCE,
    );
    super::living::play_sound(me, mob, ABSORB_SOUND, 1.0, 1.0);
    Some(Swallowed {
        spat: (!old.is_empty()).then_some(old),
        event,
    })
}

/// `SulfurCube.shear`：`setItemSlot(BODY, EMPTY)`（`onEquipItem` 的 `UNEQUIP`），旧方块
/// 由调用方在 [`passenger_offset`] 处吐出，放吐出声，100 刻内不再拾取。返回旧方块和
/// 要发的事件。
///
/// `SulfurCube.shear`: `setItemSlot(BODY, EMPTY)` (the `UNEQUIP` of `onEquipItem`); the
/// caller spits the old block out at [`passenger_offset`]; plays the eject sound and
/// blocks pickups for 100 ticks. Returns the old block and the event to post.
pub fn shear(me: &mut Entity, mob: &mut Mob) -> (ItemStack, Option<crate::game_event::GameEvent>) {
    let old = mob.equipment.get(EquipmentSlot::Body).clone();
    let event = super::living::on_equip_item_effects(
        me,
        mob,
        EquipmentSlot::Body,
        &old,
        &ItemStack::empty(),
    );
    collect_equipment_changes(mob, ItemStack::empty());
    super::living::play_sound(me, mob, EJECT_SOUND, 1.0, 1.0);
    mob.sulfur_cube.pickup_timer = PICKUP_TIMER_DURATION;
    (old, event)
}

/// `getAttachments().getAverage(PASSENGER)`：类型没登记乘客点，退回 `(0, 高, 0)`，
/// 再随 `getDefaultDimensions` 按大小缩放（`Vec3.multiply` 用 float 转 double）。
///
/// `getAttachments().getAverage(PASSENGER)`: the type registers no passenger point, so it
/// falls back to `(0, height, 0)`, scaled by the size with `getDefaultDimensions`.
pub fn passenger_offset(mob: &Mob) -> Vec3 {
    let height = entity_types::FACTS[MobType::SulfurCube.entity_type() as usize].height;
    Vec3::new(
        0.0,
        f64::from(height) * f64::from(mob.cube.size as f32),
        0.0,
    )
}

/// 四种叫声按官方类分派：`isTiny()` 用幼年音，落地声在装了方块时换成 bounce。
/// 硫磺方块怪没有环境音，这里 `Voice::Ambient` 只作兜底。
///
/// The four sounds by vanilla class: tiny cubes use the small variants and the
/// landing sound becomes `bounce` with a body item. There is no ambient sound.
pub(super) fn voice(mob: &Mob, voice: Voice) -> &'static str {
    let tiny = slime::is_tiny(mob);
    match voice {
        Voice::Hurt => {
            if tiny {
                "minecraft:entity.small_sulfur_cube.hurt"
            } else {
                "minecraft:entity.sulfur_cube.hurt"
            }
        }
        Voice::Death => {
            if tiny {
                "minecraft:entity.small_sulfur_cube.death"
            } else {
                "minecraft:entity.sulfur_cube.death"
            }
        }
        _ => "minecraft:entity.sulfur_cube.squish",
    }
}

/// `getSquishSound` / `getJumpSound` / `getAbsorbSound` / `getEjectSound`。
pub const fn squish_sound(mob: &Mob) -> &'static str {
    if slime::is_tiny(mob) {
        "minecraft:entity.small_sulfur_cube.squish"
    } else if has_body_item_const(mob) {
        "minecraft:entity.sulfur_cube.bounce"
    } else {
        "minecraft:entity.sulfur_cube.squish"
    }
}

pub const fn jump_sound(mob: &Mob) -> &'static str {
    if slime::is_tiny(mob) {
        "minecraft:entity.small_sulfur_cube.jump"
    } else {
        "minecraft:entity.sulfur_cube.jump"
    }
}

pub const ABSORB_SOUND: &str = "minecraft:entity.sulfur_cube.absorb";
pub const EJECT_SOUND: &str = "minecraft:entity.sulfur_cube.eject";

/// `SulfurCube.isPrimed()`。
pub const fn is_primed(state: &SulfurCubeState) -> bool {
    state.fuse >= 0
}

/// `sulfur_cube_hot` 是 HOT 原型接触伤害用的伤害类型。
pub const SULFUR_CUBE_HOT: &str = "minecraft:sulfur_cube_hot";

/// `SulfurCubeContent` 组件的名字（`minecraft:sulfur_cube_content`）。
pub const CONTENT_COMPONENT: &str = "minecraft:sulfur_cube_content";

/// 推挤距离阈值，`SulfurCube.PUSH_DISTANCE_THRESHOLD`。
pub const PUSH_DISTANCE_THRESHOLD: f64 = 1.2999999523162842;

/// `SulfurCube.finalizeSpawn`：`AgeableMob` 那一层用 `AgeableMobGroupData(true)`
/// （组里第二只起按 0.05 概率成为幼崽），`Mob.finalizeSpawn` 给跟随距离加成
/// 和左撇子，最后 `setSpawnSize` 按幼年设 1、成年设 2 并回满血。
/// 与史莱姆不同，这里**不**抽 `nextInt(3)` 的大小档。
///
/// `SulfurCube.finalizeSpawn`: the `AgeableMob` layer uses
/// `AgeableMobGroupData(true)` (second and later group members are babies with 0.05
/// chance), `Mob.finalizeSpawn` adds the follow-range bonus and left-handedness,
/// then `setSpawnSize` picks 1 for babies / 2 for adults and refills health.
/// Unlike slimes there is **no** `nextInt(3)` size roll.
pub fn finalize_spawn(
    world: &mut crate::world::World<'_>,
    entity: &mut Entity,
    group: &mut Option<super::spawn::SpawnGroup>,
) {
    use super::spawn::{AgeableGroupData, SpawnGroup};
    let random = world.random();
    if !matches!(group, Some(SpawnGroup::Ageable(_))) {
        *group = Some(SpawnGroup::Ageable(AgeableGroupData::new(0.05)));
    }
    let baby = match group {
        Some(SpawnGroup::Ageable(data)) => data.roll_baby(random),
        _ => false,
    };
    entity.with_mob(|me, mob| {
        if baby {
            super::living::set_age(me, mob, super::spawn::BABY_START_AGE);
        }
        super::spawn::finalize_mob(random, mob);
        set_size(me, mob, if baby { 1 } else { 2 }, true);
    });
}

/// `AbstractCubeMob.tick` 在硫磺方块怪上的落地段：按 `sulfur_cube_goo`
/// 粒子的个数取两笔 `nextFloat`，再取两次定音高；声音按大小和 BODY 分派。
///
/// The sulfur cube's landing branch of `AbstractCubeMob.tick`.
pub fn after_tick(me: &mut Entity, mob: &mut Mob) {
    if me.on_ground && !mob.cube.was_on_ground {
        let count = me.dimensions.0 * 16.0;
        let mut index = 0;
        while (index as f32) < count {
            me.random.next_float();
            me.random.next_float();
            index += 1;
        }
        let first = me.random.next_float();
        let second = me.random.next_float();
        let pitch = ((first - second) * 0.2 + 1.0) * if slime::is_tiny(mob) { 1.4 } else { 0.8 };
        super::living::play_sound(me, mob, squish_sound(mob), slime::sound_volume(mob), pitch);
    }
    mob.cube.was_on_ground = me.on_ground;
}

/// `SulfurCubeContent`：把 BODY 槽里的物品包成一个模板组件，桶装时
/// `copyFrom` 到桶物品上。
///
/// `SulfurCubeContent`: wrap the BODY item into an `ItemStackTemplate` component.
pub fn content_of(mob: &Mob) -> Option<mc_bamboo_protocol::components::stack::ItemStackTemplate> {
    let body = mob.equipment.get(EquipmentSlot::Body);
    (!body.is_empty()).then(
        || mc_bamboo_protocol::components::stack::ItemStackTemplate {
            item: body.item,
            count: body.count,
            components: body.patch(),
        },
    )
}

/// `applyImplicitComponent(SULFUR_CUBE_CONTENT)`：把组件里的物品放回 BODY 槽。
pub fn set_content(
    mob: &mut Mob,
    template: &mc_bamboo_protocol::components::stack::ItemStackTemplate,
) {
    let mut stack = mc_bamboo_protocol::item::ItemStack::new(template.item, template.count.max(1));
    for (kind, entry) in template.components.entries() {
        if let mc_bamboo_protocol::components::PatchEntry::Set(value) = entry {
            let mut bytes = Vec::new();
            value.write(&mut bytes);
            stack.added.push((*kind, bytes));
        } else {
            stack.removed.push(*kind);
        }
    }
    collect_equipment_changes(mob, stack);
    mob.equipment.set_drop_chance(
        EquipmentSlot::Body,
        super::equipment::GUARANTEED_DROP_CHANCE,
    );
}

/// `SulfurCube.mobInteract`：幼年用 slime_ball 长大；点火 / 火焰弹点燃可爆炸原型；
/// 剪刀吐出吞下的方块并设 100 刻冷却；可吞物品进 BODY 并消费一个。
///
/// `SulfurCube.mobInteract`: a baby grows on slime balls; flint / fire charges prime
/// explosive archetypes; shears eject the swallowed block and set the 100-tick
/// pickup cooldown; swallowable items enter BODY and one is consumed.
pub fn interact(
    me: &mut Entity,
    mob: &mut Mob,
    req: &super::interact::MobInteractRequest,
) -> Option<super::interact::MobInteraction> {
    use crate::InteractionResult;
    use mc_bamboo_data::{items, tags::item_tags};

    let held = &req.held;
    if mob.is_baby() {
        // `SulfurCube.mobInteract`：食物且 `canAgeUp()`（没锁年龄）才催熟；别的交给
        // `AbstractCubeMob.mobInteract`，也就是 `AgeableMob` 的金蒲公英锁年龄。
        // `SulfurCube.mobInteract`: food ages it up only while `canAgeUp()` (age not locked);
        // anything else goes to `AbstractCubeMob.mobInteract`, i.e. `AgeableMob`'s golden
        // dandelion age lock.
        if crate::state::item_is_tagged(held.item, item_tags::SULFUR_CUBE_FOOD) && mob.can_age_up()
        {
            // `getSpeedUpSecondsWhenFeeding(-age)`：int 除法先算，再乘 0.1F 截成 int。
            let seconds = ((mob.age.wrapping_neg() / 20) as f32 * 0.1_f32) as i32;
            super::interact::age_up(me, mob, seconds, true);
            crate::entity::mob::living::play_sound(
                me,
                mob,
                "minecraft:entity.small_sulfur_cube.eat",
                1.0,
                1.0,
            );
            return Some(super::interact::MobInteraction {
                result: InteractionResult::Success,
                shrink_held: !req.creative,
                ..super::interact::MobInteraction::pass()
            });
        }
        return Some(
            super::interact::ageable_interact(me, mob, req)
                .unwrap_or_else(super::interact::MobInteraction::pass),
        );
    }
    if is_primed(&mob.sulfur_cube) {
        return Some(super::interact::MobInteraction::pass());
    }
    if can_explode(mob) && (held.item == items::FLINT_AND_STEEL || held.item == items::FIRE_CHARGE)
    {
        let mut game_events = Vec::new();
        if prime(me, mob, false) {
            game_events.push((crate::game_event::GameEvent::PrimeFuse, false));
        }
        return Some(super::interact::MobInteraction {
            result: InteractionResult::SuccessServer,
            shrink_held: held.item == items::FIRE_CHARGE && !req.creative,
            damage_held: held.item == items::FLINT_AND_STEEL,
            game_events,
            ..super::interact::MobInteraction::pass()
        });
    }
    if held.item == items::SHEARS && has_body_item(mob) {
        // `shear()` 的 `UNEQUIP`（来源是自己）在玩家的 `SHEAR` 之前。
        // `shear()`'s `UNEQUIP` (sourced by the cube) comes before the player's `SHEAR`.
        let (old, event) = shear(me, mob);
        let mut game_events: Vec<_> = event.map(|event| (event, false)).into_iter().collect();
        game_events.push((crate::game_event::GameEvent::Shear, true));
        return Some(super::interact::MobInteraction {
            result: InteractionResult::Success,
            shear: true,
            damage_held: true,
            drop_stack: Some(old),
            drop_offset: passenger_offset(mob),
            sheared_equipment: true,
            game_events,
            ..super::interact::MobInteraction::pass()
        });
    }
    if is_swallowable(held) {
        // 吞不下（幼年、同种）时官方直接 `PASS`，不再往父类走。
        // When it cannot swallow (baby, same item) vanilla returns `PASS` without the parent.
        let Some(swallowed) = equip_item(me, mob, held) else {
            return Some(super::interact::MobInteraction::pass());
        };
        let mut game_events: Vec<_> = swallowed
            .event
            .map(|event| (event, false))
            .into_iter()
            .collect();
        game_events.push((crate::game_event::GameEvent::EntityInteract, false));
        return Some(super::interact::MobInteraction {
            result: InteractionResult::SuccessServer,
            shrink_held: !req.creative,
            drop_stack: swallowed.spat,
            drop_offset: passenger_offset(mob),
            game_events,
            ..super::interact::MobInteraction::pass()
        });
    }
    super::bucketable::pickup(me, mob, held.item)
}

/// `SulfurCube.tick`：先 `tickFuse()`，再 `primeWhenOnPoweredPosition()`，
/// 最后才是父类 tick（父类那一段已经在 `living::tick_mob` 里）。
/// `tickFuse` 把 fuse 从 120 减到 0，归零那一刻 `dropLeash`、`dead = true`；
/// `tntExplodes` 开着才爆炸（`mobGriefing ? TNT : NONE`，走
/// [`Command::ExplodeSulfurCube`] 落地），不论炸没炸都
/// `triggerOnDeathMobEffects(KILLED)`，然后 `discard()`。
///
/// `SulfurCube.tick`: `tickFuse()` then `primeWhenOnPoweredPosition()` ahead of
/// the parent tick (which `living::tick_mob` runs). At fuse zero it drops its leash and
/// sets `dead`; only with `tntExplodes` does it explode (`mobGriefing ? TNT : NONE`
/// through [`Command::ExplodeSulfurCube`]); either way it runs
/// `triggerOnDeathMobEffects(KILLED)` and discards itself.
pub fn tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn crate::entity::ctx::EntityCtx) {
    use crate::entity::{EntityKind, EntityPublic, ctx::Command};
    let state = &mut mob.sulfur_cube;
    if state.pickup_timer > 0 {
        state.pickup_timer -= 1;
    }
    if state.push_sound_cooldown > 0 {
        state.push_sound_cooldown -= 1;
    }
    if state.fuse > 0 {
        state.fuse -= 1;
    }
    let Some(data) = state.explosion else {
        return;
    };
    if state.fuse == 0 {
        state.fuse = -1;
        // 插件事件（Paper 的 `ExplosionPrimeEvent`，官方别的会炸的生物拒绝时都留下）：拒绝时
        // 不炸、不死、不松拴绳，引信已经熄了，等下次再点燃。
        // The plugin event: refused, it neither explodes nor dies nor drops its leash; the
        // fuse is already out until it is primed again.
        if ctx.blocks().block_game_rules().tnt_explodes
            && crate::entity::hooks::rejects_explosion(
                me,
                mob.mob_type.entity_type(),
                data.power,
                data.causes_fire,
            )
        {
            return;
        }
        super::leash::drop_leash(me, mob, ctx);
        mob.dead = true;
        if ctx.blocks().block_game_rules().tnt_explodes {
            let center = Vec3::new(me.position.x, me.y_at(0.0625), me.position.z);
            let mut whole = me.clone();
            whole.kind = EntityKind::Mob(Box::new(mob.clone()));
            let source: Box<EntityPublic> = Box::new(whole.split().public);
            ctx.emit(
                Command::ExplodeSulfurCube {
                    center,
                    radius: data.power,
                    fire: data.causes_fire,
                    source,
                },
                me,
            );
        }
        super::trial_effects::on_mob_removed(me, mob, ctx);
        me.discard();
        return;
    }
    // `primeWhenOnPoweredPosition`：能爆炸、活着、没点燃，脚下有红石信号就点燃；
    // `primeTime` 在 `tntExplodes` 关着时什么也不做。
    // `primeWhenOnPoweredPosition`: prime on a powered position; `primeTime` does nothing
    // while `tntExplodes` is off.
    if can_explode(mob)
        && ctx
            .blocks()
            .best_own_or_neighbour_signal(me.block_position())
            != 0
        && ctx.blocks().block_game_rules().tnt_explodes
        && prime(me, mob, false)
    {
        ctx.emit(
            Command::GameEvent {
                event: crate::game_event::GameEvent::PrimeFuse,
                position: me.position,
                context: crate::game_event::dispatch::EventContext {
                    source_entity: Some(me.id),
                    ..Default::default()
                },
            },
            me,
        );
    }
}

/// `SulfurCube.mobInteract` 走到点燃那一支的条件：成年、未点燃、能爆炸，手里是打火石或
/// 火焰弹。游戏层在 `tntExplodes` 关着时用它提示 `block.minecraft.tnt.disabled` 并返回
/// `PASS`（交互本身读不到游戏规则）。
///
/// Whether `SulfurCube.mobInteract` reaches its priming branch: adult, not primed, able to
/// explode, holding flint and steel or a fire charge. The game layer uses it to show
/// `block.minecraft.tnt.disabled` and return `PASS` while `tntExplodes` is off.
pub fn primes_on_use(mob: &Mob, item: i32) -> bool {
    use mc_bamboo_data::items;
    mob.mob_type == super::MobType::SulfurCube
        && !mob.is_baby()
        && can_explode(mob)
        && (item == items::FLINT_AND_STEEL || item == items::FIRE_CHARGE)
}

/// `SulfurCube.canExplode()`：有爆炸数据、活着、还没点燃。
pub fn can_explode(mob: &Mob) -> bool {
    mob.sulfur_cube.explosion.is_some() && mob.health > 0.0 && !is_primed(&mob.sulfur_cube)
}

/// `SulfurCube.primeTime(shortFuse)`：gamerule `tntExplodes` 开着时把 fuse
/// 设成原型的 fuse（短引信按 `PrimedTnt.getRandomShortFuse` 抽），同步
/// `MAX_FUSE`、永久无敌并播 TNT_PRIMED。
///
/// `SulfurCube.primeTime(shortFuse)`: with `tntExplodes` on, set the fuse from
/// the archetype (short fuse uses `PrimedTnt.getRandomShortFuse`), sync MAX_FUSE,
/// make the cube permanently invulnerable and play TNT_PRIMED.
pub fn prime(me: &mut Entity, mob: &mut Mob, short_fuse: bool) -> bool {
    let Some(data) = mob.sulfur_cube.explosion else {
        return false;
    };
    if mob.health <= 0.0 || is_primed(&mob.sulfur_cube) {
        return false;
    }
    let fuse = data.fuse;
    let fuse = if short_fuse {
        // `PrimedTnt.getRandomShortFuse(fuse, random)`:
        // nextInt(max(1, fuse / 4)) + fuse / 8。
        let bound = (fuse / 4).max(1);
        me.random.next_int_bounded(bound) + fuse / 8
    } else {
        fuse
    };
    let state = &mut mob.sulfur_cube;
    state.fuse = fuse;
    state.max_fuse = fuse;
    mob.invulnerable = true;
    crate::entity::mob::living::play_sound(me, mob, "minecraft:entity.tnt.primed", 1.0, 1.0);
    true
}

/// `SulfurCube.knockback` 里读的攻击者（`DamageSource.getEntity()`）：`getEyePosition()`、
/// `getLookAngle()` 和 `position()`。
///
/// The attacker (`DamageSource.getEntity()`) that `SulfurCube.knockback` reads: its
/// `getEyePosition()`, `getLookAngle()` and `position()`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hitter {
    pub eye: Vec3,
    pub look: Vec3,
    pub position: Vec3,
}

impl Hitter {
    /// 按 uid 找攻击者：玩家读玩家视图，实体读公共行（生物带俯仰和自己的眼高，别的实体
    /// 俯仰按 0、眼高按类型）。找不到时 `None`（官方这时 `getEntity()` 为空，走默认击退）。
    ///
    /// Look the attacker up by uid: players from the player view, entities from their public
    /// row (mobs with their pitch and eye height, others with pitch 0 and the type's eye
    /// height). `None` when absent, which takes the default knockback like a null entity.
    pub fn of(
        ctx: &dyn crate::entity::ctx::EntityCtx,
        uid: crate::entity::EntityUid,
    ) -> Option<Self> {
        if let Some(player) = ctx.player(uid) {
            return Some(Self::of_player(&player));
        }
        let mut found = None;
        ctx.with_other(uid, &mut |public| {
            let (pitch, eye_height) = match &public.kind {
                crate::entity::KindPublic::Mob(mob) => (mob.x_rot, mob.eye_height),
                kind => {
                    let facts = usize::try_from(kind.entity_type())
                        .ok()
                        .and_then(|index| entity_types::FACTS.get(index));
                    (0.0, facts.map_or(0.0, |facts| facts.eye_height))
                }
            };
            found = Some(Self {
                eye: public
                    .position
                    .add(Vec3::new(0.0, f64::from(eye_height), 0.0)),
                look: Vec3::view_vector(public.yaw, pitch),
                position: public.position,
            });
        });
        found
    }

    /// 近战落地期间攻击者不在实体表里，直接读借出的那一行。
    /// A melee attacker is out of the store while its hit lands. Read the held row.
    pub(crate) fn held(me: &Entity, mob: &Mob) -> Self {
        Self {
            eye: me
                .position
                .add(Vec3::new(0.0, f64::from(mob.eye_height), 0.0)),
            look: Vec3::view_vector(me.y_rot, mob.x_rot),
            position: me.position,
        }
    }

    /// 玩家攻击者：眼睛在脚下加眼高，视线是 `calculateViewVector(pitch, yaw)`。
    ///
    /// A player attacker: eyes at the feet plus the eye height, looking along
    /// `calculateViewVector(pitch, yaw)`.
    pub fn of_player(player: &crate::entity::ctx::PlayerView) -> Self {
        Self {
            eye: player
                .position
                .add(Vec3::new(0.0, f64::from(player.eye_height), 0.0)),
            look: player.look_direction,
            position: player.position,
        }
    }
}

/// `Vec2.rotate(angle)`：先算 `Mth.cos` / `Mth.sin`，在 `float` 上转。
///
/// `Vec2.rotate(angle)`: `Mth.cos` / `Mth.sin` first, rotated in `float`.
fn rotate(x: f32, y: f32, angle: f64) -> (f32, f32) {
    let (cos, sin) = (mth::cos(angle), mth::sin(angle));
    (x * cos - y * sin, y * cos + x * sin)
}

/// `Mth.clampedMap(value, fromMin, fromMax, toMin, toMax)`。
fn clamped_map(value: f64, from_min: f64, from_max: f64, to_min: f64, to_max: f64) -> f64 {
    let t = (value - from_min) / (from_max - from_min);
    if t < 0.0 {
        to_min
    } else if t > 1.0 {
        to_max
    } else {
        mth::lerp(t, to_min, to_max)
    }
}

/// `SulfurCube.knockback(strength, x, z, source, amount, extra)` 吞了方块、攻击者不为空时的
/// 覆写：按攻击者视线和挨打位置把水平方向转 `1.6 ×` 夹角，再把水平 / 竖直力度按打在上半还是
/// 下半挪 0.5、按两者高度差转 `0.8 ×` 仰角（不超过原型的力度），乘 `sqrt(amount)`（附加击退
/// 再乘 `strength × 0.25`）和 `1 − 击退抗性`，水平乘 0.4、两个都夹到 ±128，最后
/// `setDeltaMovement(dx − 推.x, dy + 竖直 × 1.2, dz − 推.z)` 并放原型的受击声。
/// 没吞方块时返回假，调用方照默认击退。
///
/// The `SulfurCube.knockback(strength, x, z, source, amount, extra)` override for a cube
/// holding a block with a non-null attacker: rotate the horizontal direction by `1.6 ×` the
/// angle between the attacker's look and the hit, shift the horizontal / vertical power by up
/// to 0.5 for a top or bottom hit, rotate by `0.8 ×` the elevation between the two (capped at
/// the archetype's power), scale by `sqrt(amount)` (times `strength × 0.25` for extra
/// knockback) and `1 − knockback resistance`, horizontal times 0.4, both clamped to ±128, then
/// `setDeltaMovement(dx − push.x, dy + vertical × 1.2, dz − push.z)` and the archetype's hit
/// sound. Returns false without a body item, leaving the default knockback to the caller.
#[allow(clippy::too_many_arguments)]
pub fn hit_knockback(
    me: &mut Entity,
    mob: &mut Mob,
    hitter: &Hitter,
    strength: f64,
    x: f64,
    z: f64,
    amount: f32,
    extra: bool,
) -> bool {
    if mob.mob_type != MobType::SulfurCube || !has_body_item(mob) {
        return false;
    }
    let modifiers = mob.sulfur_cube.knockback_modifiers;
    let (h0, v0) = (modifiers.horizontal_power, modifiers.vertical_power);
    let look = hitter.look.normalize();
    let bounds = me.bounding_box();
    let center = bounds.center();
    // `applyHorizontalHitAngleScale(1.6, Vec2(x, z), eye, look, center)`。
    let to_center = center.subtract(hitter.eye).normalize();
    let angle = f64::atan2(
        look.x * to_center.z - look.z * to_center.x,
        look.x * to_center.x + look.z * to_center.z,
    ) as f32;
    let (dir_x, dir_z) = rotate(x as f32, z as f32, f64::from(angle * 1.6));
    // `applyVerticalHitAnglePowerTransfer(0.5, h, v, eye, look, center, bbHeight)`。
    let half = 0.5 * me.dimensions.1;
    let top = center
        .add(Vec3::new(0.0, f64::from(half), 0.0))
        .subtract(hitter.eye)
        .normalize();
    let bottom = center
        .add(Vec3::new(0.0, f64::from(-half), 0.0))
        .subtract(hitter.eye)
        .normalize();
    let t = clamped_map(look.y, top.y, bottom.y, -1.0, 1.0) as f32;
    let mut shift = (t * 0.5).abs();
    if t < 0.0 {
        shift = -shift;
    }
    let (h, v) = (h0 * (1.0 - shift), v0 * (1.0 + shift));
    // `applyVerticalPositionAnglePowerRotation(0.8, h, v, h0, v0, hitter.position(), position())`。
    let offset = me.position.subtract(hitter.position);
    // `horizontalDistance()` 是 `Math.sqrt(x * x + z * z)`，不是 `hypot`。
    let horizontal = (offset.x * offset.x + offset.z * offset.z).sqrt();
    let elevation = f64::atan2(-offset.y, horizontal) as f32;
    let (mut h, mut v) = rotate(h, v, f64::from(-elevation * 0.8));
    let sx = if h0 > 0.0 { h.abs() / h0 } else { 0.0 };
    let sy = if v0 > 0.0 { v.abs() / v0 } else { 0.0 };
    let over = sx.max(sy);
    if over > 1.0 {
        h *= 1.0 / over;
        v *= 1.0 / over;
    }
    let power = mth::sqrt_f32(amount) * if extra { strength as f32 * 0.25 } else { 1.0 };
    h *= power;
    v *= power;
    let resistance = mob.attributes.value(attribute::KNOCKBACK_RESISTANCE);
    h *= (1.0 - resistance) as f32;
    v *= (1.0 - resistance) as f32;
    mob.knockback_sync = true;
    let delta = me.delta;
    let h = (h * 0.4).clamp(-128.0, 128.0);
    let v = v.clamp(-128.0, 128.0);
    let push = Vec3::new(f64::from(dir_x), 0.0, f64::from(dir_z))
        .normalize()
        .scale(f64::from(h));
    me.delta = Vec3::new(
        delta.x - push.x,
        delta.y + f64::from(v) * 1.2,
        delta.z - push.z,
    );
    let sound = mob
        .sulfur_cube
        .with_sound_settings(|settings| settings.hit_sound.clone());
    archetype_sound(me, mob, sound);
    true
}

/// `SulfurCube.hurtServer` 吞了方块时对 `#sulfur_cube_with_block_immune_to` 的免疫：
/// 不掉血、不进受伤流程，只照 `dealDefaultKnockback(source, amount, true)` 挨一下击退
/// （`#no_knockback` 的伤害连击退也没有），`hurtServer` 返回真。
///
/// `SulfurCube.hurtServer`'s immunity to `#sulfur_cube_with_block_immune_to` while holding a
/// block: no health loss and none of the hurt flow, just the
/// `dealDefaultKnockback(source, amount, true)` push (none for `#no_knockback`), and
/// `hurtServer` returns true.
pub fn immune_with_block(mob: &Mob, source: &super::DamageSource) -> bool {
    mob.mob_type == MobType::SulfurCube
        && has_body_item(mob)
        && source
            .kind
            .in_tag("minecraft:sulfur_cube_with_block_immune_to")
}

/// `SulfurCube.hurtServer` 的点燃分支：装了方块且能爆炸、未点燃时，
/// 火焰 / 着火箭 -> 普通引信，爆炸伤害 -> 短引信。
pub fn prime_on_hurt(
    me: &mut Entity,
    mob: &mut Mob,
    source: &super::DamageSource,
    tnt_explodes: bool,
) -> bool {
    // `primeTime` 在 `tntExplodes` 关着时直接返回假。
    // `primeTime` returns false while `tntExplodes` is off.
    if !has_body_item(mob) || !can_explode(mob) || !tnt_explodes {
        return false;
    }
    if source.kind.is_fire()
        || source.kind == super::DamageKind::Arrow && source.arrow_ignite_ticks > 0
    {
        return prime(me, mob, false);
    }
    if source.kind.is_explosion() {
        return prime(me, mob, true);
    }
    false
}

/// 已有攻击者视角时的 `SulfurCube.knockback`：`extra` 带附加击退的 `strength`。
/// `SulfurCube.knockback` with a resolved attacker. `extra` carries the extra knockback strength.
pub(crate) fn knockback(
    me: &mut Entity,
    mob: &mut Mob,
    hitter: Hitter,
    direction: (f64, f64),
    damage: f32,
    extra: Option<f64>,
) {
    hit_knockback(
        me,
        mob,
        &hitter,
        extra.unwrap_or(0.0),
        direction.0,
        direction.1,
        damage,
        extra.is_some(),
    );
}

fn archetype_sound(me: &Entity, mob: &mut Mob, sound: SoundRef) {
    if mob.silent {
        return;
    }
    match sound {
        SoundRef::Registered(name) => super::living::play_sound(me, mob, name, 1.0, 1.0),
        SoundRef::Inline { id, range } => mob.events.push(super::MobEvent::InlineSound {
            location: id,
            fixed_range: range,
            volume: 1.0,
            pitch: 1.0,
            hostile: false,
            position: me.position,
        }),
    }
}

fn player_push(
    me: &mut Entity,
    mob: &mut Mob,
    position: Vec3,
    height: f32,
    speed: Vec3,
    riding: bool,
) -> bool {
    if mob.mob_type != MobType::SulfurCube || !has_body_item(mob) {
        return false;
    }
    let horizontal = me.position.subtract(position).multiply(1.0, 0.0, 1.0);
    if horizontal.length() >= f64::from(1.3_f32)
        || position.y > me.position.y + f64::from(me.dimensions.1)
        || position.y + f64::from(height) <= me.position.y
    {
        return false;
    }
    let response = (1.0 - mob.attributes.value(attribute::KNOCKBACK_RESISTANCE)).max(0.0);
    let direction = horizontal.normalize().scale(response);
    let up = if me.on_ground {
        response * f64::from(0.3_f32)
    } else {
        0.0
    };
    let scale = if riding { 0.16_f32 } else { 0.3_f32 };
    let impulse = Vec3::new(direction.x, up, direction.z)
        .scale((speed.length() * 2.0 * f64::from(scale)).clamp(0.0, 0.5));
    if !impulse.length_sqr().is_finite() {
        return false;
    }
    mob.knockback_sync = true;
    if mob.sulfur_cube.push_sound_cooldown <= 0
        && let Some((sound, cooldown)) = mob.sulfur_cube.with_sound_settings(|settings| {
            let threshold = settings.push_sound_impulse_threshold;
            (impulse.length_sqr() > f64::from(threshold * threshold)).then(|| {
                (
                    settings.push_sound.clone(),
                    (settings.push_sound_cooldown * 20.0) as i32,
                )
            })
        })
    {
        mob.sulfur_cube.push_sound_cooldown = cooldown;
        archetype_sound(me, mob, sound);
    }
    me.delta = me.delta.add(impulse);
    true
}

/// 玩家推动立方体，距离按根载具计算，速度按玩家或直接载具计算。
/// Push from the root vehicle's position at the player's or direct vehicle's known speed.
pub fn contact_player_touch(
    world: &mut crate::world::World<'_>,
    uid: crate::entity::EntityUid,
    player: crate::entity::EntityUid,
) -> bool {
    use crate::entity::mob::DamageSource;
    let Some(view) = world.level().player_view(player) else {
        return false;
    };
    let mut position = view.position;
    let mut height = view.height;
    let mut speed = view.combat.known_movement;
    let mut vehicle = view.combat.vehicle;
    for depth in 0..64 {
        let Some(id) = vehicle.take() else { break };
        world.level().with_entity_public(id, &mut |other| {
            position = other.position;
            height = other.kind.dimensions().1;
            if depth == 0 {
                speed = super::living::rider_input_for(other, |id| world.level().player_view(id))
                    .unwrap_or(other.known_speed);
            }
            vehicle = other.vehicle;
        });
    }
    let mut damages = false;
    world.with_entity_mut(uid, &mut |entity| {
        entity.with_mob(|me, mob| {
            damages = player_push(
                me,
                mob,
                position,
                height,
                speed,
                view.combat.vehicle.is_some(),
            ) && !mob.sulfur_cube.contact_damages.is_empty();
        });
    });
    if !damages {
        return false;
    }
    let Some(entity) = world.entity(uid) else {
        return false;
    };
    let Some(mob) = entity.kind.mob() else {
        return false;
    };
    let attacker = entity.clone().split().public;
    let mut hurt = false;
    for entry in &mob.sulfur_cube.contact_damages {
        let mut source = DamageSource::environment(entry.damage_type);
        source.attacker = Some(uid);
        source.direct = Some(uid);
        source.attacker_uuid = Some(entity.uuid);
        source.position = Some(entity.position);
        let mut amount = 0.0;
        if let FloatProvider::Constant(value) = entry.amount {
            amount = value;
        } else {
            world.with_entity_mut(uid, &mut |cube| {
                let random = &mut cube.random;
                amount = match entry.amount {
                    FloatProvider::Constant(value) => value,
                    FloatProvider::Uniform {
                        min_inclusive,
                        max_exclusive,
                    } => random.next_float() * (max_exclusive - min_inclusive) + min_inclusive,
                    FloatProvider::ClampedNormal {
                        mean,
                        deviation,
                        min,
                        max,
                    } => mc_bamboo_core::mth::clamp_f32(
                        mean + random.next_gaussian() as f32 * deviation,
                        min,
                        max,
                    ),
                    FloatProvider::Trapezoid { min, max, plateau } => {
                        let half = (max - min - plateau) * 0.5;
                        min + random.next_float() * (max - min - half) + random.next_float() * half
                    }
                };
            });
        }
        hurt |= world.hurt_player_from_mob(player, source, amount, Some(&attacker));
    }
    hurt
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::items;

    #[test]
    fn a_detached_melee_attacker_still_supplies_the_hit_angle() {
        use crate::entity::mob::{DamageKind, DamageSource};
        let mut level = crate::testing::TestLevel::new();
        let mut ticks = crate::BlockTicks::new();
        let mut world = crate::World::new(&mut level, &mut ticks);
        let mut target = Entity::by_mob_type(MobType::SulfurCube, Vec3::default());
        target
            .with_mob(|me, mob| equip_item(me, mob, &ItemStack::new(items::DIRT, 1)))
            .unwrap()
            .unwrap();
        let id = world.spawn_entity(target);
        let mut actor = Entity::by_mob_type(MobType::Zombie, Vec3::new(0.0, 0.0, -3.0));
        actor.id = 9001;
        let mut source = DamageSource::environment(DamageKind::MobAttack);
        source.position = Some(actor.position);
        source.attacker = Some(actor.id);
        actor
            .with_mob(|me, mob| {
                assert!(world.hurt_mob_with_actor(id, source, 9.0, Some((me, mob))));
            })
            .unwrap();
        let target = world.entity(id).unwrap();
        assert_eq!(target.delta.z, f64::from(0.4125_f32 * 3.0 * 2.0 * 0.4));
        assert!(target.kind.mob().unwrap().knockback_sync);
    }

    #[test]
    fn aimed_knockback_preserves_motion_and_scales_extra_hits() {
        let mut me = Entity::by_mob_type(MobType::SulfurCube, Vec3::default());
        let mut mob = Mob::new(MobType::SulfurCube);
        equip_item(&mut me, &mut mob, &ItemStack::new(items::DIRT, 1)).unwrap();
        mob.events.clear();
        let view = Hitter {
            position: Vec3::new(0.0, 0.0, -2.0),
            eye: Vec3::new(0.0, me.bounding_box().center().y, -2.0),
            look: Vec3::new(0.0, 0.0, 1.0),
        };
        me.delta = Vec3::new(1.0, 0.5, -0.25);
        knockback(&mut me, &mut mob, view, (0.0, -2.0), 4.0, None);
        let up = f64::from(0.09_f32 * 2.0 * 2.0) * 1.2;
        let forward = f64::from(0.4125_f32 * 2.0 * 2.0 * 0.4);
        assert_eq!(me.delta, Vec3::new(1.0, 0.5 + up, -0.25 + forward));
        assert!(mob.knockback_sync);
        assert!(matches!(
            mob.events.as_slice(),
            [super::super::MobEvent::Sound {
                sound: "minecraft:entity.sulfur_cube.regular.hit",
                ..
            }]
        ));
        let previous = me.delta;
        mob.silent = true;
        knockback(&mut me, &mut mob, view, (0.0, -2.0), 4.0, Some(0.5));
        assert_eq!(
            me.delta,
            previous.add(Vec3::new(0.0, up / 8.0, forward / 8.0))
        );
        assert_eq!(mob.events.len(), 1);
    }

    #[test]
    fn player_push_applies_the_distance_gate_speed_cap_and_sound_cooldown() {
        let mut me = Entity::by_mob_type(MobType::SulfurCube, Vec3::default());
        let mut mob = Mob::new(MobType::SulfurCube);
        let at = Vec3::new(-1.0, 0.0, 0.0);
        let speed = Vec3::new(0.0, 0.0, 2.0);
        assert!(!player_push(&mut me, &mut mob, at, 1.8, speed, false));
        equip_item(&mut me, &mut mob, &ItemStack::new(items::DIRT, 1)).unwrap();
        mob.events.clear();
        me.on_ground = true;
        for excluded in [
            Vec3::new(f64::from(1.3_f32), 0.0, 0.0),
            Vec3::new(0.0, -1.0, 0.0),
        ] {
            assert!(!player_push(&mut me, &mut mob, excluded, 1.0, speed, false));
        }
        assert!(player_push(&mut me, &mut mob, at, 1.8, speed, false));
        assert_eq!(me.delta, Vec3::new(1.0, f64::from(0.3_f32), 0.0));
        assert_eq!(mob.sulfur_cube.push_sound_cooldown, 10);
        assert!(mob.knockback_sync);
        me.on_ground = false;
        let moving = Vec3::new(0.0, 0.0, 1.0);
        assert!(player_push(&mut me, &mut mob, at, 1.8, moving, true));
        assert_eq!(me.delta.x, 1.0 + 4.0 * f64::from(0.16_f32));
        assert_eq!(me.delta.y, f64::from(0.3_f32));
        assert!(matches!(
            mob.events.as_slice(),
            [super::super::MobEvent::Sound {
                sound: "minecraft:entity.sulfur_cube.regular.push",
                ..
            }]
        ));
    }

    #[test]
    fn archetype_table_matches_the_bootstrap_constants() {
        assert_eq!(ARCHETYPES.len(), 12);
        assert_eq!(facts(Archetype::Regular).knockback_resistance, 1.0);
        assert_eq!(facts(Archetype::Regular).bounciness, 0.5);
        assert_eq!(facts(Archetype::Regular).friction, 0.3);
        assert_eq!(facts(Archetype::Regular).air_drag, 0.1);
        assert!(facts(Archetype::Regular).buoyant);
        assert_eq!(facts(Archetype::Light).air_drag, 1.8);
        assert!(!facts(Archetype::SlowBouncy).buoyant);
        assert_eq!(facts(Archetype::Explosive).explosion.unwrap().fuse, 120);
        assert_eq!(
            facts(Archetype::Hot).contact_damage.unwrap().amount,
            FloatProvider::Constant(1.0)
        );
        assert!(facts(Archetype::Bouncy).explosion.is_none());
        assert_eq!(DEFAULT_KNOCKBACK_MODIFIERS.horizontal_power, 0.33);
        assert_eq!(DEFAULT_SOUND_SETTINGS.push_sound_impulse_threshold, 0.2);
    }

    #[test]
    fn item_tags_pick_the_expected_archetypes() {
        assert_eq!(
            matching_archetypes(&ItemStack::new(items::DIRT, 1)),
            vec![Archetype::Regular as usize]
        );
        assert_eq!(
            matching_archetypes(&ItemStack::new(items::TNT, 1)),
            vec![Archetype::Explosive as usize]
        );
        assert_eq!(
            matching_archetypes(&ItemStack::new(items::MAGMA_BLOCK, 1)),
            vec![Archetype::Hot as usize]
        );
        assert!(matching_archetypes(&ItemStack::empty()).is_empty());
        assert!(is_swallowable(&ItemStack::new(items::DIRT, 1)));
        assert!(!is_swallowable(&ItemStack::new(items::DIAMOND, 1)));
    }

    /// 一只点燃、下一刻引信归零的 TNT 立方体（不动脑子），带盘旋效果；跑两刻后返回
    /// （石头还在不在、立方体还在不在、这期间的爆炸包样式）。
    fn fuse_out(tnt_explodes: bool) -> (bool, bool, Vec<crate::ExplosionStyle>) {
        fuse_out_heard(tnt_explodes, false).0
    }

    /// 同上，`refuse` 时装一个拒绝爆炸开始事件的监听方，并在精确驱动的绑定下跑；
    /// 另外交回立方体的 `fuse` 和收到的事件。
    ///
    /// As above; with `refuse` a listener refusing the explosion prime event is installed and
    /// the ticks run under the precise drive's binding. Also returns the cube's fuse and the
    /// events seen.
    #[allow(clippy::type_complexity)]
    fn fuse_out_heard(
        tnt_explodes: bool,
        refuse: bool,
    ) -> (
        (bool, bool, Vec<crate::ExplosionStyle>),
        Option<i32>,
        Vec<&'static str>,
    ) {
        use crate::{BlockTicks, World, entity::mob::effects::EffectInstance, state::BlockState};
        use mc_bamboo_core::BlockPos;
        use mc_bamboo_data::{blocks, registries::mob_effect};
        let mut level = crate::testing::TestLevel::new();
        level.rules.tnt_explodes = tnt_explodes;
        let sink = refuse.then(|| {
            crate::entity::hooks::testing::listen(&mut level, crate::entity::hooks::PRIME, true)
        });
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        for x in -4..=4 {
            for z in -4..=4 {
                world.set_block(
                    BlockPos::new(x, 63, z),
                    BlockState(blocks::OBSIDIAN),
                    crate::world::UPDATE_ALL,
                );
            }
        }
        let stone = BlockPos::new(1, 64, 0);
        world.set_block(stone, BlockState(blocks::STONE), crate::world::UPDATE_ALL);
        let mut cube = Entity::by_mob_type(MobType::SulfurCube, Vec3::new(0.5, 64.0, 0.5));
        cube.with_mob(|me, mob| {
            mob.no_ai = true;
            assert!(equip_item(me, mob, &ItemStack::new(items::TNT, 1)).is_some());
            mob.sulfur_cube.fuse = 1;
            mob.effects
                .add(EffectInstance::new(mob_effect::WIND_CHARGED, 200));
        });
        let cube = world.spawn_entity(cube);
        world.drain_effects();
        let mut styles = Vec::new();
        let hooks = world.level().entity_hooks().clone();
        for _ in 0..2 {
            hooks.scope(|| world.tick_entities());
            for effect in world.drain_effects() {
                if let crate::Effect::Explode { style, .. } = effect {
                    styles.push(style);
                }
            }
        }
        let fuse = world
            .entity(cube)
            .and_then(|e| e.kind.mob().map(|mob| mob.sulfur_cube.fuse));
        (
            (
                world.block_state(stone).is(blocks::STONE),
                world.entity(cube).is_some(),
                styles,
            ),
            fuse,
            sink.map_or_else(Vec::new, |sink| crate::entity::hooks::testing::seen(&sink)),
        )
    }

    /// 爆炸开始事件被拒绝：立方体不炸、不死（不放盘旋的风爆），引信熄成 -1；`tntExplodes`
    /// 关着时本来就不炸，不问。
    ///
    /// A refused explosion prime: the cube neither explodes nor dies (no wind burst) and its
    /// fuse goes out to -1; with `tntExplodes` off it never explodes and is not asked.
    #[test]
    fn a_refused_fuse_explosion_keeps_the_cube() {
        let ((stone, cube, styles), fuse, seen) = fuse_out_heard(true, true);
        assert!(stone && cube);
        assert!(styles.is_empty());
        assert_eq!(fuse, Some(-1));
        assert_eq!(seen, vec!["explosion_prime"]);
        let ((_, cube, _), _, seen) = fuse_out_heard(false, true);
        assert!(!cube);
        assert!(seen.is_empty());
    }

    /// 一只吞了石头的硫磺方块怪和一个与它中心同高、正对着它、从 -x 一侧打来的攻击者。
    fn cube_and_hitter(look_at_top: bool) -> (Entity, Hitter) {
        let mut cube = Entity::by_mob_type(MobType::SulfurCube, Vec3::new(0.5, 64.0, 0.5));
        cube.with_mob(|me, mob| {
            assert!(equip_item(me, mob, &ItemStack::new(items::STONE, 1)).is_some());
        });
        let center = cube.bounding_box().center();
        let eye = center.subtract(Vec3::new(3.0, 0.0, 0.0));
        let half = f64::from(0.5 * cube.dimensions.1);
        let look = if look_at_top {
            center
                .add(Vec3::new(0.0, half, 0.0))
                .subtract(eye)
                .normalize()
        } else {
            Vec3::new(1.0, 0.0, 0.0)
        };
        // 脚和方块怪同高：竖直仰角为 0。
        let position = Vec3::new(eye.x, cube.position.y, eye.z);
        (
            cube,
            Hitter {
                eye,
                look,
                position,
            },
        )
    }

    /// `SulfurCube.knockback` 正对中心打：方向不转、力度照原型，`sqrt(amount)`、水平再乘 0.4、
    /// 竖直乘 1.2，往远离攻击者的方向推，放原型受击声。空着的方块怪不走覆写。
    ///
    /// `SulfurCube.knockback` aimed at the centre: no turn, the archetype's powers, times
    /// `sqrt(amount)`, horizontal times 0.4 and vertical times 1.2, pushed away from the
    /// attacker with the archetype's hit sound. An empty cube keeps the default knockback.
    #[test]
    fn a_cube_holding_a_block_takes_the_archetype_knockback() {
        let (mut cube, hitter) = cube_and_hitter(false);
        cube.with_mob(|me, mob| {
            let modifiers = mob.sulfur_cube.knockback_modifiers;
            let resistance = mob.attributes.value(attribute::KNOCKBACK_RESISTANCE) as f32;
            mob.events.clear();
            me.delta = Vec3::default();
            assert!(hit_knockback(me, mob, &hitter, 0.4, -3.0, 0.0, 4.0, false));
            let h = modifiers.horizontal_power * 2.0 * (1.0 - resistance) * 0.4;
            let v = modifiers.vertical_power * 2.0 * (1.0 - resistance);
            assert_eq!(me.delta, Vec3::new(f64::from(h), f64::from(v) * 1.2, 0.0));
            assert!(mob.knockback_sync);
            let hit = mob
                .sulfur_cube
                .with_sound_settings(|settings| settings.hit_sound.clone());
            assert!(mob.events.iter().any(|event| matches!(
                (event, &hit),
                (crate::entity::mob::MobEvent::Sound { sound, .. }, SoundRef::Registered(expected))
                    if sound == expected
            )));
            // 附加击退（`extra`）再乘 `strength × 0.25`。
            me.delta = Vec3::default();
            assert!(hit_knockback(me, mob, &hitter, 2.0, -3.0, 0.0, 4.0, true));
            assert_eq!(
                me.delta,
                Vec3::new(f64::from(h * 0.5), f64::from(v * 0.5) * 1.2, 0.0)
            );
            mob.equipment.set(EquipmentSlot::Body, ItemStack::empty());
            assert!(!hit_knockback(me, mob, &hitter, 0.4, -3.0, 0.0, 4.0, false));
        });
    }

    /// 打在顶上：`applyVerticalHitAnglePowerTransfer` 把竖直力度挪一半给水平（1.5 / 0.5），
    /// 超过原型力度后按比例缩回，水平回到原型值、竖直剩三分之一。
    ///
    /// A hit on the top: `applyVerticalHitAnglePowerTransfer` moves half the vertical power to
    /// the horizontal (1.5 / 0.5), then the cap scales back so the horizontal returns to the
    /// archetype's value and the vertical keeps a third.
    #[test]
    fn a_hit_on_the_top_trades_lift_for_push_within_the_cap() {
        let (mut cube, hitter) = cube_and_hitter(true);
        cube.with_mob(|me, mob| {
            let modifiers = mob.sulfur_cube.knockback_modifiers;
            let resistance = mob.attributes.value(attribute::KNOCKBACK_RESISTANCE);
            me.delta = Vec3::default();
            assert!(hit_knockback(me, mob, &hitter, 0.4, -3.0, 0.0, 1.0, false));
            let h = f64::from(modifiers.horizontal_power) * (1.0 - resistance) * 0.4;
            let v = f64::from(modifiers.vertical_power) / 3.0 * (1.0 - resistance) * 1.2;
            assert!((me.delta.x - h).abs() < 1e-6, "{} vs {h}", me.delta.x);
            assert!((me.delta.y - v).abs() < 1e-6, "{} vs {v}", me.delta.y);
            assert_eq!(me.delta.z, 0.0);
        });
    }

    fn pushing_player(uid: i32, position: Vec3, known: Vec3) -> crate::entity::ctx::PlayerView {
        crate::entity::ctx::PlayerView {
            main_arm_right: true,
            fall_flying: false,
            shoulder_left: None,
            shoulder_right: None,
            uid,
            uuid: Some([1; 16]),
            position,
            delta: Vec3::default(),
            width: 0.6,
            height: 1.8,
            eye_height: 1.62,
            health: 20.0,
            look_direction: Vec3::default(),
            gaze_disguise: false,
            piglin_safe_armor: false,
            alive: true,
            spectator: false,
            game_mode: 0,
            mining_fatigue: None,
            creative: false,
            flying: false,
            explosion_knockback_resistance: 0.0,
            sneaking: false,
            sprinting: false,
            swimming: false,
            invisible: false,
            armor_cover: 0.0,
            main_hand: 0,
            off_hand: 0,
            team: None,
            combat: crate::entity::ctx::PlayerCombat {
                known_movement: known,
                ..Default::default()
            },
            effects: Default::default(),
            yaw: 0.0,
            pitch: 0.0,
        }
    }

    /// 从世界里取玩家的位置、身高和已知速度，推一下方块怪（没骑东西）。
    ///
    /// Push the cube with the player's position, height and known speed from the world, not
    /// riding.
    fn push_from(
        world: &mut crate::World<'_>,
        uid: crate::entity::EntityUid,
        player: crate::entity::EntityUid,
    ) -> bool {
        let view = world.level().player_view(player).unwrap();
        let mut pushed = false;
        world.with_entity_mut(uid, &mut |entity| {
            entity.with_mob(|me, mob| {
                pushed = player_push(
                    me,
                    mob,
                    view.position,
                    view.height,
                    view.combat.known_movement,
                    false,
                );
            });
        });
        pushed
    }

    /// `SulfurCube.playerPush`：走着的玩家从 -x 一侧挤过来（已知速度 0.5），吞了方块的方块怪
    /// 被推开 `(1, 0.3, 0) × (1 − 击退抗性) × clamp(0.5 × 2 × 0.3)`（在地上才有竖直），冲量
    /// 超过推声阈值放推声、冷却置 `20 × 秒数`；冷却期间再推不放声。离得太远或空着都不推。
    ///
    /// `SulfurCube.playerPush`: a walking player squeezing in from -x (known speed 0.5) pushes
    /// a cube holding a block by `(1, 0.3, 0) × (1 − resistance) × clamp(0.5 × 2 × 0.3)` (the
    /// lift only on the ground); an impulse over the push threshold plays the push sound and
    /// sets the cooldown to `20 ×` the seconds, and a push during the cooldown is silent. Too
    /// far away or an empty cube means no push.
    #[test]
    fn a_walking_player_squeezes_a_cube_holding_a_block_away() {
        use crate::{BlockTicks, World};
        let mut level = crate::testing::TestLevel::new();
        level.players.push(pushing_player(
            7,
            Vec3::new(-0.5, 64.0, 0.5),
            Vec3::new(0.5, 0.0, 0.0),
        ));
        level.players.push(pushing_player(
            8,
            Vec3::new(-3.0, 64.0, 0.5),
            Vec3::new(0.5, 0.0, 0.0),
        ));
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let mut cube = Entity::by_mob_type(MobType::SulfurCube, Vec3::new(0.5, 64.0, 0.5));
        cube.with_mob(|me, mob| {
            assert!(equip_item(me, mob, &ItemStack::new(items::STONE, 1)).is_some());
            me.on_ground = true;
        });
        let uid = world.spawn_entity(cube);
        let read = |world: &World| {
            world
                .entity(uid)
                .and_then(|mut entity| {
                    entity.with_mob(|me, mob| {
                        (
                            me.delta,
                            mob.sulfur_cube.push_sound_cooldown,
                            mob.events
                                .iter()
                                .filter(|event| {
                                    let push = mob.sulfur_cube.with_sound_settings(|settings| {
                                        settings.push_sound.clone()
                                    });
                                    matches!(
                                        (event, &push),
                                        (
                                            crate::entity::mob::MobEvent::Sound { sound, .. },
                                            SoundRef::Registered(expected),
                                        ) if sound == expected
                                    )
                                })
                                .count(),
                            mob.attributes.value(attribute::KNOCKBACK_RESISTANCE),
                            mob.sulfur_cube.with_sound_settings(|settings| {
                                (
                                    settings.push_sound_impulse_threshold,
                                    settings.push_sound_cooldown,
                                )
                            }),
                        )
                    })
                })
                .unwrap()
        };
        assert!(!push_from(&mut world, uid, 8), "1.3 格外不推");
        assert!(push_from(&mut world, uid, 7));
        let (delta, cooldown, sounds, resistance, settings) = read(&world);
        let factor = (1.0 - resistance).max(0.0);
        let speed = (0.5 * 2.0 * f64::from(0.3_f32)).clamp(0.0, 0.5);
        let expected = Vec3::new(factor, factor * f64::from(0.3_f32), 0.0).scale(speed);
        assert_eq!(delta, expected);
        let (threshold, cooldown_seconds) = settings;
        let loud = expected.length_sqr() > f64::from(threshold * threshold);
        assert_eq!(sounds, usize::from(loud));
        if loud {
            assert_eq!(cooldown, (cooldown_seconds * 20.0) as i32);
            assert!(push_from(&mut world, uid, 7));
            let (_, _, sounds, _, _) = read(&world);
            assert_eq!(sounds, 1, "冷却期间不再放推声");
        }
        world.with_entity_mut(uid, &mut |entity| {
            entity.with_mob(|_, mob| {
                mob.equipment.set(EquipmentSlot::Body, ItemStack::empty());
            });
        });
        assert!(!push_from(&mut world, uid, 7), "空着的方块怪不被挤");
    }

    /// `SulfurCube.hurtServer`：吞了方块时对 `#sulfur_cube_with_block_immune_to`（摔落）
    /// 不掉血但返回真；空着时照常掉血。
    ///
    /// `SulfurCube.hurtServer`: holding a block, `#sulfur_cube_with_block_immune_to` (a fall)
    /// costs no health yet returns true; an empty cube takes the damage.
    #[test]
    fn a_block_makes_the_cube_immune_to_its_damage_tag() {
        use crate::entity::mob::{DamageKind, DamageSource};
        use crate::{BlockTicks, World};
        let mut level = crate::testing::TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        for holding in [true, false] {
            let mut cube = Entity::by_mob_type(MobType::SulfurCube, Vec3::new(0.5, 64.0, 0.5));
            cube.with_mob(|me, mob| {
                if holding {
                    assert!(equip_item(me, mob, &ItemStack::new(items::STONE, 1)).is_some());
                }
            });
            let uid = world.spawn_entity(cube);
            let before = world
                .entity(uid)
                .and_then(|mut e| e.with_mob(|_, mob| mob.health))
                .unwrap();
            assert!(world.hurt_mob(uid, DamageSource::environment(DamageKind::Fall), 2.0));
            let after = world
                .entity(uid)
                .and_then(|mut e| e.with_mob(|_, mob| mob.health))
                .unwrap();
            if holding {
                assert_eq!(after, before, "吞了方块时摔落不掉血");
            } else {
                assert!(after < before, "空着时照常掉血");
            }
        }
    }

    /// 吞了方块的硫磺方块怪：`maxUpStep` 为 0；`getFluidJumpThreshold` 是 `getBbHeight() * 0.2`；
    /// `travelInFluid` 按 `0.2 * sin(tickCount * 0.4)` 往上加 `min(1, 差) * 0.04`。
    /// 不会浮的方块（`floatsInLiquids` 假）不加速度。旋风人的跳液阈值是眼高。
    ///
    /// A sulfur cube holding a block: `maxUpStep` is 0, `getFluidJumpThreshold` is
    /// `getBbHeight() * 0.2`, and `travelInFluid` adds `min(1, rise) * 0.04` upwards with a
    /// `0.2 * sin(tickCount * 0.4)` bob; a non-floating block adds nothing. A breeze's fluid
    /// jump threshold is its eye height.
    #[test]
    fn a_cube_holding_a_block_steps_nowhere_and_bobs_in_water() {
        use super::super::{FluidTracker, living};
        let mut cube = Entity::by_mob_type(MobType::SulfurCube, Vec3::new(0.5, 64.0, 0.5));
        cube.with_mob(|me, mob| {
            let step = living::max_up_step(mob);
            assert!(step > 0.0, "空着时按属性");
            mob.equipment
                .set(EquipmentSlot::Body, ItemStack::new(items::STONE, 1));
            assert_eq!(living::max_up_step(mob), 0.0);
            let height = f64::from(mob.dimensions().1);
            assert_eq!(living::fluid_jump_threshold(mob), height * 0.2);
            me.in_water = true;
            me.tick_count = 0;
            mob.fluid_trackers.push(FluidTracker {
                fluid: mc_bamboo_data::registries::fluid::WATER,
                height: 0.5,
                eyes_inside: false,
            });
            mob.sulfur_cube.floats_in_liquids = false;
            me.delta = Vec3::default();
            float_in_fluid(me, mob);
            assert_eq!(me.delta, Vec3::default(), "不会浮的方块不加速度");
            mob.sulfur_cube.floats_in_liquids = true;
            float_in_fluid(me, mob);
            let rise = (0.5 - height * 0.2).min(1.0) * f64::from(0.04_f32);
            assert_eq!(me.delta, Vec3::new(0.0, rise, 0.0));
        });
        let breeze = Mob::new(MobType::Breeze);
        assert_eq!(
            super::super::living::fluid_jump_threshold(&breeze),
            f64::from(breeze.eye_height)
        );
    }

    /// `tickFuse`：`tntExplodes` 开着才炸（石头没了），关着只消失；两种情况都跑
    /// `triggerOnDeathMobEffects(KILLED)`，盘旋的风爆照发。
    #[test]
    fn the_fuse_explosion_needs_tnt_explodes_but_death_effects_always_run() {
        use crate::ExplosionStyle::{BreezeWindCharge, Default};
        let (stone, cube, styles) = fuse_out(true);
        assert!(!stone && !cube);
        assert_eq!(styles, vec![Default, BreezeWindCharge]);
        let (stone, cube, styles) = fuse_out(false);
        assert!(stone && !cube);
        assert_eq!(styles, vec![BreezeWindCharge]);
    }

    #[test]
    fn any_body_item_prevents_sulfur_cube_from_freezing() {
        use mc_bamboo_protocol::packet::play::EquipmentSlot::{Body, MainHand};

        let mut mob = Mob::new(MobType::SulfurCube);
        assert!(super::super::living::can_freeze(&mob));

        mob.equipment.set(MainHand, ItemStack::new(items::DIRT, 1));
        assert!(super::super::living::can_freeze(&mob));

        mob.equipment.set(Body, ItemStack::new(items::DIRT, 1));
        assert!(!super::super::living::can_freeze(&mob));

        mob.equipment.set(Body, ItemStack::empty());
        assert!(super::super::living::can_freeze(&mob));
    }

    #[test]
    fn equipping_a_block_recomputes_derived_values() {
        let mut me = Entity::by_mob_type(MobType::SulfurCube, Vec3::default());
        let mut mob = Mob::new(MobType::SulfurCube);
        assert!(!has_body_item(&mob));
        assert!(equip_item(&mut me, &mut mob, &ItemStack::new(items::TNT, 1)).is_some());
        assert!(has_body_item(&mob));
        assert_eq!(
            mob.sulfur_cube.archetypes,
            vec![Archetype::Explosive as usize]
        );
        assert_eq!(mob.sulfur_cube.explosion.unwrap().power, 3.0);
        // 同种物品拒绝，换成别的物品会重生原型。
        assert!(equip_item(&mut me, &mut mob, &ItemStack::new(items::TNT, 1)).is_none());
        assert!(equip_item(&mut me, &mut mob, &ItemStack::new(items::MAGMA_BLOCK, 1)).is_some());
        assert_eq!(mob.sulfur_cube.archetypes, vec![Archetype::Hot as usize]);
        assert_eq!(mob.sulfur_cube.contact_damages.len(), 1);
        assert!(mob.sulfur_cube.explosion.is_none());
    }

    /// `equipItem` 换方块：旧方块吐出来，`setItemSlotAndDropWhenKilled` 发 `UNEQUIP`（首刻
    /// 不发）、把 BODY 改成必掉；`shear` 也发 `UNEQUIP` 并交回旧方块。吐出位置是
    /// `PASSENGER` 附着点均值 `(0, 0.49F × 大小, 0)`。
    ///
    /// `equipItem` swapping blocks spits the old one out; `setItemSlotAndDropWhenKilled`
    /// emits `UNEQUIP` (not on the first tick) and makes BODY a guaranteed drop; `shear`
    /// emits `UNEQUIP` too and hands back the old block. Both spit at the average
    /// `PASSENGER` attachment `(0, 0.49F * size, 0)`.
    #[test]
    fn swallowing_and_shearing_spit_the_old_block_and_post_unequip() {
        use crate::game_event::GameEvent;
        let mut me = Entity::by_mob_type(MobType::SulfurCube, Vec3::default());
        let mut mob = Mob::new(MobType::SulfurCube);
        mob.cube.size = 2;
        let first =
            equip_item(&mut me, &mut mob, &ItemStack::new(items::DIRT, 1)).expect("swallows dirt");
        assert_eq!(
            first,
            Swallowed {
                spat: None,
                event: None
            }
        );
        me.first_tick = false;
        let second = equip_item(&mut me, &mut mob, &ItemStack::new(items::COAL_BLOCK, 3))
            .expect("swallows a coal block");
        assert_eq!(second.spat.map(|stack| stack.item), Some(items::DIRT));
        assert_eq!(second.event, Some(GameEvent::Unequip));
        assert_eq!(mob.equipment.get(EquipmentSlot::Body).count, 1);
        assert!(mob.equipment.is_preserved(EquipmentSlot::Body));
        let (old, event) = shear(&mut me, &mut mob);
        assert_eq!(old.item, items::COAL_BLOCK);
        assert_eq!(event, Some(GameEvent::Unequip));
        assert!(!has_body_item(&mob));
        assert_eq!(mob.sulfur_cube.pickup_timer, PICKUP_TIMER_DURATION);
        assert_eq!(
            passenger_offset(&mob),
            Vec3::new(0.0, f64::from(0.49_f32) * 2.0, 0.0)
        );
    }
}

#[cfg(test)]
mod immunity_tests {
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::item::ItemStack;

    use super::*;
    use crate::{
        BlockTicks, World,
        entity::mob::{DamageKind, DamageSource},
    };

    /// 打一只（吞着泥土或空着的）硫磺方块怪，返回（受理没有、血量、水平速度）。
    fn hit(swallowed: bool, source: DamageSource) -> (bool, f32, (f64, f64)) {
        let mut level = crate::testing::TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let mut cube = Entity::by_mob_type(MobType::SulfurCube, Vec3::new(0.5, 64.0, 0.5));
        cube.with_mob(|me, mob| {
            mob.no_ai = true;
            if swallowed {
                assert!(equip_item(me, mob, &ItemStack::new(items::DIRT, 1)).is_some());
            }
        });
        let cube = world.spawn_entity(cube);
        let health = world
            .entity(cube)
            .and_then(|entity| entity.kind.mob().map(|mob| mob.health))
            .expect("立方体在");
        let accepted = world.hurt_mob(cube, source, 4.0);
        let entity = world.entity(cube).expect("立方体在");
        let after = entity.kind.mob().map(|mob| mob.health).expect("是生物");
        assert!(after <= health);
        (accepted, health - after, (entity.delta.x, entity.delta.z))
    }

    /// `SulfurCube.hurtServer`：吞着方块时 `#sulfur_cube_with_block_immune_to` 里的玩家攻击
    /// 不掉血、照样击退（朝远离攻击者的方向）、返回真；标签外的魔法照常掉血；空肚子的立方体
    /// 被玩家打照常掉血。
    ///
    /// `SulfurCube.hurtServer`: holding a block, a player attack (in
    /// `#sulfur_cube_with_block_immune_to`) deals nothing, still knocks it back away from the
    /// attacker and returns true; magic outside the tag hurts as usual, and so does a player
    /// attack on an empty cube.
    #[test]
    fn a_cube_holding_a_block_shrugs_off_tagged_damage() {
        let attack = || DamageSource::player(9_999, Vec3::new(-1.5, 64.0, 0.5), false);
        let (accepted, lost, (dx, dz)) = hit(true, attack());
        assert!(accepted);
        assert_eq!(lost, 0.0);
        assert!(dx > 0.0 && dz == 0.0, "{dx} {dz}");

        let (_, lost, _) = hit(true, DamageSource::environment(DamageKind::Magic));
        assert!(lost > 0.0);

        let (accepted, lost, _) = hit(false, attack());
        assert!(accepted && lost > 0.0);
    }
}
