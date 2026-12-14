//! 目标游戏版本的全部数据：协议号、数据包 ID、方块、物品、注册表和标签。
//!
//! `generated` 目录由 `mc-bamboo-vanilla` 从官方服务端生成。
//! 版本相关的数字都集中在这里，其他 crate 只引用名字，升级版本时不用改逻辑代码。
//! 这里只有数据和按下标取数据的函数，方块的逻辑在 `mc-bamboo-blocks`。

#[rustfmt::skip]
mod generated;

use mc_bamboo_core::Aabb;
use std::collections::HashMap;
use std::sync::LazyLock;

/// 配方表的数据结构和官方数据包导出的全部配方。
pub mod recipe;

/// 三个原版维度的事实表（`DimensionType`、维度层环境属性、海平面）。
///
/// The fact tables of the three vanilla dimensions.
pub mod dimension;

/// 画的变体尺寸、名字查询和 `#placeable` 标签顺序。
///
/// Painting variant dimensions, lookups and `#placeable` tag order.
pub mod painting;
pub mod world_registries;

/// 村民的静态数据和按名字 / ID 的查询。
///
/// Villager static data and name / id lookups.
pub mod villager;

/// 官方触发器注册表（按数字 ID）及进度定义（按名字）。
pub const ADVANCEMENTS_JSON: &str = include_str!("generated/advancements.json");

/// 专用服务端反馈使用的英语翻译。
///
/// English translations used by the dedicated server.
pub const SERVER_LANGUAGE: &str = include_str!("generated/en_us.json");

/// 自然刷怪的类别上限和每个群系的刷怪设置。
///
/// Natural-spawn category caps and per-biome spawn settings.
pub mod spawning;

pub use recipe::{
    BookCategory, CookingKind, FireworkShape, Ingredient, PotionIngredient, Recipe, RecipeKind,
    RecipeType, Stack, has_dye_component, is_damageable,
};

pub mod tag_set;
pub mod tag_snapshot;
pub mod world_data;
pub use tag_set::{DerivedSlot, TagSet, built_in_tags};
pub use world_data::{TagIds, WorldData, active_tags, tagged};

pub use generated::{
    biomes::{BIOME_CLIMATES, BiomeClimate},
    block_classes::{BlockAncestor, BlockClass},
    block_maps, block_transformers, blocks, command_argument_types, component_enums,
    component_registries, crafting_remainders, damage_enchantments, entity_types, environment,
    gamerules, heightmaps, instruments, item_components, item_damage, items, jukebox_songs, light,
    loot, mob_spawns,
    pack_files::PACK_FILES,
    packets, poi, post_attack, potions, recipes, registries, saved_world, shapes, slot_ranges,
    sounds, states, structure_map_tags, structures, tags, version, worldgen,
};

pub use generated::sounds::{
    NOTE_BLOCK_INSTRUMENTS, NoteBlockInstrumentDef, SOUND_EVENTS, SOUND_TYPES, STATE_SOUND_TYPE,
    SoundEventDef, SoundSource, SoundTypeDef, jukebox_song, note_block_instrument, sound_event,
};

const BLOCK_TAG_REGISTRY: &str = "minecraft:block";
const ITEM_TAG_REGISTRY: &str = "minecraft:item";
const ENTITY_TYPE_TAG_REGISTRY: &str = "minecraft:entity_type";

/// 群系属不属于 `#minecraft:water_on_map_outlines`（`renderBiomePreviewMap` 用）。
///
/// Whether a biome is in `#minecraft:water_on_map_outlines`, used by
/// `renderBiomePreviewMap`.
pub fn biome_is_water_on_map_outlines(id: i32) -> bool {
    in_tag(
        "minecraft:worldgen/biome",
        "minecraft:water_on_map_outlines",
        id,
    )
}

/// 把结构名或标签展开为按标签成员顺序去重的名字列表。
///
/// Expand a structure name or tag into structure names, deduplicated in tag order.
pub fn expand_structure_map_destination(destination: &str) -> Option<Vec<String>> {
    fn expand(
        name: &str,
        visited: &mut std::collections::HashSet<String>,
        out: &mut Vec<String>,
    ) -> Option<()> {
        if !visited.insert(name.to_owned()) {
            return Some(());
        }
        if let Some(tag) = name.strip_prefix('#') {
            let (_, members) = generated::structure_map_tags::STRUCTURE_TAGS
                .iter()
                .find(|(name, _)| *name == tag)?;
            for member in *members {
                expand(member, visited, out)?;
            }
        } else {
            out.push(name.to_owned());
        }
        Some(())
    }
    let mut out = Vec::new();
    expand(destination, &mut std::collections::HashSet::new(), &mut out)?;
    Some(out)
}

/// `states::STATE_FACTS` 里每一位的含义。全部用 `EmptyBlockGetter` 在 `BlockPos.ZERO` 读取。
///
/// `Extractor.java` 里有同样的定义，两边要一起改。
pub mod facts {
    /// `isFaceSturdy(FULL)` 的起始位，加上 `Direction` 的 ID 就是这个面的位。
    pub const STURDY_FULL: u32 = 0;
    /// `isFaceSturdy(CENTER)` 的起始位。
    pub const STURDY_CENTER: u32 = 6;
    /// `isFaceSturdy(RIGID)` 的起始位。
    pub const STURDY_RIGID: u32 = 12;
    /// 全部 `isFaceSturdy` 的位。
    pub const STURDY_MASK: u64 = (1 << 18) - 1;
    /// `isAir`。
    pub const AIR: u64 = 1 << 18;
    /// `canOcclude`。
    pub const CAN_OCCLUDE: u64 = 1 << 19;
    /// `isSolid`，官方标了 `@Deprecated` 的那个粗略判定，告示牌、蛋糕之类的存活要用它。
    pub const SOLID: u64 = 1 << 20;
    /// `liquid`，方块属性里的标记，不是“含有流体”。
    pub const LIQUID: u64 = 1 << 21;
    /// `canBeReplaced()`，不带放置上下文的那个重载。
    pub const REPLACEABLE: u64 = 1 << 22;
    /// `isRedstoneConductor`。
    pub const REDSTONE_CONDUCTOR: u64 = 1 << 23;
    /// `isCollisionShapeFullBlock`。
    pub const COLLISION_FULL_BLOCK: u64 = 1 << 24;
    /// `isSolidRender`。
    pub const SOLID_RENDER: u64 = 1 << 25;
    /// `isSignalSource`。
    pub const SIGNAL_SOURCE: u64 = 1 << 26;
    /// `hasAnalogOutputSignal`。
    pub const ANALOG_OUTPUT: u64 = 1 << 27;
    /// `propagatesSkylightDown`。
    pub const PROPAGATES_SKYLIGHT: u64 = 1 << 28;
    /// `isRandomlyTicking`：随机刻会调用这个状态的 `randomTick`。
    pub const RANDOMLY_TICKING: u64 = 1 << 29;
    /// `getFluidState().isRandomlyTicking`：随机刻会调用这一格的流体的 `randomTick`。
    pub const FLUID_RANDOMLY_TICKING: u64 = 1 << 30;
    /// 下面是一个不用形状挡光的完整方块时，`LightEngine.getLightDampeningInto(下面, 这个状态, UP, _)` 是 16：
    /// 这个状态用自己的形状挡光，而且挡光形状的底面是满的，比如下半台阶。
    pub const BLOCKS_LIGHT_FROM_BELOW: u64 = 1 << 31;
    /// `useShapeForLightOcclusion`，没有和 `canOcclude` 合并的原值。
    pub const USE_SHAPE_FOR_LIGHT_OCCLUSION: u64 = 1 << 32;
    /// `is(BlockTags.BLOCKS_MOTION_IN_HEIGHTMAP)`，`MOTION_BLOCKING` 和 `OCEAN_FLOOR` 用。
    pub const MOTION_BLOCKING: u64 = 1 << 33;
    /// `is(BlockTags.BLOCKS_MOTION_IN_HEIGHTMAP_NO_LEAVES)`，`MOTION_BLOCKING_NO_LEAVES` 用。
    pub const MOTION_BLOCKING_NO_LEAVES: u64 = 1 << 34;
    /// `isPathfindable(PathComputationType.LAND)`，寻路起点向下找落脚点时用。
    pub const PATHFINDABLE_LAND: u64 = 1 << 35;
    /// `isSuffocating(EmptyBlockGetter, pos)`，`Entity.isInWall` 用。
    pub const SUFFOCATING: u64 = 1 << 36;
    /// `isValidSpawn(EmptyBlockGetter, pos, COW)`：这个状态能不能当生物的落脚块。
    /// 官方默认是「顶面 `isFaceSturdy(FULL)` 且发光小于 14」，少数方块整个换掉（床、玻璃、
    /// 树叶、冰、雕刻南瓜等）；用牛来问，因为只有豹猫/鹦鹉和北极熊的方块按实体类型分别回答。
    ///
    /// `isValidSpawn(EmptyBlockGetter, pos, COW)`: whether mobs may stand on this state.
    /// The default is `isFaceSturdy(FULL)` on top and emission below 14, but a few blocks
    /// replace it outright. Asked with a cow: only the ocelot/parrot and polar-bear blocks
    /// answer per entity type.
    pub const VALID_SPAWN: u64 = 1 << 37;
    /// `isPathfindable(PathComputationType.WATER)`，水中寻路和随机游动选点用。
    ///
    /// `isPathfindable(PathComputationType.WATER)`, for swim pathfinding and random swim targets.
    pub const PATHFINDABLE_WATER: u64 = 1 << 38;
    /// `BlockStateBase.getMapColor` 的 6 位颜色 ID 起始位（bit 39..=44，范围 0..=61）。
    ///
    /// Starting bit of the 6-bit `MapColor.id` (`BlockStateBase.getMapColor`, bits 39..=44, 0..=61).
    pub const MAP_COLOR_SHIFT: u32 = 39;
    /// `MapColor.id` 的 6 位掩码。
    ///
    /// 6-bit mask for `MapColor.id` after shifting by [`MAP_COLOR_SHIFT`].
    pub const MAP_COLOR_MASK: u64 = 0x3F;
}

/// 官方 `WalkNodeEvaluator` 给寻路格子分的类别，顺序和官方 `PathType` 一致。
///
/// Official `WalkNodeEvaluator` node category, in the same order as vanilla `PathType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PathType {
    Blocked,
    Open,
    Walkable,
    WalkableDoor,
    Trapdoor,
    PowderSnow,
    OnTopOfPowderSnow,
    Fence,
    Lava,
    Water,
    WaterBorder,
    Rail,
    UnpassableRail,
    FireInNeighbor,
    Fire,
    DamagingInNeighbor,
    Damaging,
    DoorOpen,
    DoorWoodClosed,
    DoorIronClosed,
    Breach,
    Leaves,
    StickyHoney,
    Cocoa,
    DamageCautious,
    OnTopOfTrapdoor,
    BigMobsCloseToDanger,
}

impl PathType {
    /// 官方枚举的声明名，`path-type` 对拍和诊断信息用它。
    ///
    /// The official enum constant name, used by the `path-type` oracle and diagnostics.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Blocked => "BLOCKED",
            Self::Open => "OPEN",
            Self::Walkable => "WALKABLE",
            Self::WalkableDoor => "WALKABLE_DOOR",
            Self::Trapdoor => "TRAPDOOR",
            Self::PowderSnow => "POWDER_SNOW",
            Self::OnTopOfPowderSnow => "ON_TOP_OF_POWDER_SNOW",
            Self::Fence => "FENCE",
            Self::Lava => "LAVA",
            Self::Water => "WATER",
            Self::WaterBorder => "WATER_BORDER",
            Self::Rail => "RAIL",
            Self::UnpassableRail => "UNPASSABLE_RAIL",
            Self::FireInNeighbor => "FIRE_IN_NEIGHBOR",
            Self::Fire => "FIRE",
            Self::DamagingInNeighbor => "DAMAGING_IN_NEIGHBOR",
            Self::Damaging => "DAMAGING",
            Self::DoorOpen => "DOOR_OPEN",
            Self::DoorWoodClosed => "DOOR_WOOD_CLOSED",
            Self::DoorIronClosed => "DOOR_IRON_CLOSED",
            Self::Breach => "BREACH",
            Self::Leaves => "LEAVES",
            Self::StickyHoney => "STICKY_HONEY",
            Self::Cocoa => "COCOA",
            Self::DamageCautious => "DAMAGE_CAUTIOUS",
            Self::OnTopOfTrapdoor => "ON_TOP_OF_TRAPDOOR",
            Self::BigMobsCloseToDanger => "BIG_MOBS_CLOSE_TO_DANGER",
        }
    }

    /// 名字对应的枚举值，没有时返回 `None`。客户端发来的名字不能触发 panic。
    ///
    /// Resolve a name, returning `None` for unknown input. Client-provided names never panic.
    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|value| value.name() == name)
    }

    /// 官方枚举的全部取值，按声明顺序。
    ///
    /// Every official value in declaration order.
    pub const ALL: [Self; 27] = [
        Self::Blocked,
        Self::Open,
        Self::Walkable,
        Self::WalkableDoor,
        Self::Trapdoor,
        Self::PowderSnow,
        Self::OnTopOfPowderSnow,
        Self::Fence,
        Self::Lava,
        Self::Water,
        Self::WaterBorder,
        Self::Rail,
        Self::UnpassableRail,
        Self::FireInNeighbor,
        Self::Fire,
        Self::DamagingInNeighbor,
        Self::Damaging,
        Self::DoorOpen,
        Self::DoorWoodClosed,
        Self::DoorIronClosed,
        Self::Breach,
        Self::Leaves,
        Self::StickyHoney,
        Self::Cocoa,
        Self::DamageCautious,
        Self::OnTopOfTrapdoor,
        Self::BigMobsCloseToDanger,
    ];
}

/// 每个方块状态在空碰撞上下文里预算的碰撞形状种类。
///
/// The precomputed collision-shape category of a block state under the empty
/// collision context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CollisionShapeKind {
    /// 没有碰撞形状。
    Empty,
    /// 正好一整格。
    FullBlock,
    /// 只有一个盒子，但不占满整格。判交仍走通用扫描，保留官方的 1e-7 截断。
    ///
    /// A single non-full box. Intersection still uses the generic scan to keep
    /// the official 1e-7 truncation.
    SingleBox,
    /// 多个盒子、动态形状或依赖实体状态，走通用路径。
    Other,
}

/// 客户端和服务端都认识的内容包。双方都有时，注册表内容就不需要通过网络传输。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownPack {
    pub namespace: &'static str,
    pub id: &'static str,
    pub version: &'static str,
}

/// 需要同步给客户端的注册表。条目的位置就是它的数字 ID。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncedRegistry {
    pub name: &'static str,
    pub entries: &'static [&'static str],
}

/// 一个注册表下的所有标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TagGroup {
    pub registry: &'static str,
    pub tags: &'static [Tag],
}

/// 一个标签和它包含的条目 ID。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tag {
    pub name: &'static str,
    pub ids: &'static [i32],
}

/// 官方方块标签的包装。常量在 [`tags::block_tags`]，`index` 是它在 [`tags::TAG_GROUPS`] 这一组里的下标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockTag {
    pub name: &'static str,
    pub index: usize,
}

/// 官方物品标签的包装，常量在 [`tags::item_tags`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ItemTag {
    pub name: &'static str,
    pub index: usize,
}

/// 官方流体标签的包装，常量在 [`tags::fluid_tags`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FluidTag {
    pub name: &'static str,
    pub index: usize,
}

/// `id` 是否在 `registry` 注册表的 `tag` 标签里。`registry` 是注册表全名
/// （如 `minecraft:damage_type`），`tag` 是标签全名（如 `minecraft:no_knockback`）。
/// 未知的注册表 / 标签 / 条目都返回 `false`。
///
/// Whether entry `id` is in `tag` of registry `registry`. `registry` is the full
/// registry name (e.g. `minecraft:damage_type`) and `tag` the full tag name
/// (e.g. `minecraft:no_knockback`). Unknown registries, tags and entries are `false`.
pub fn in_tag(registry: &str, tag: &str, id: i32) -> bool {
    active_tags().in_tag(registry, tag, id)
}

/// 方块的一个属性，顺序和官方 `StateDefinition` 相同。
///
/// 方块的状态 ID 是这些属性取值的笛卡尔积，最后一个属性变化最快，生成器校验过这条规律。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PropertyDef {
    pub name: &'static str,
    pub values: &'static [&'static str],
    pub kind: PropertyKind,
}

/// 方块属性的官方类型，以及 `StatePropertiesPredicate` 做区间比较时用的顺序。
///
/// 官方的 `Property` 只有三个子类，属性值的 `compareTo` 各按各的顺序比：
/// 整数按数值，布尔 `false < true`，枚举按枚举常量的声明序号。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropertyKind {
    /// `IntegerProperty`：取值是 `min..=max` 的连续整数，按数值比较。
    Integer { min: i32, max: i32 },
    /// `BooleanProperty`：取值列表是 `[true, false]`，比较时 `false < true`。
    Boolean,
    /// `EnumProperty`：取值列表可能是常量的乱序子集，比较时用常量的声明序号。
    ///
    /// 下标和 [`PropertyDef::values`] 一一对应。
    Enum { ordinals: &'static [u16] },
}

impl PropertyDef {
    /// 把文本读成这个属性的取值下标，照官方 `Property.getValue(String)`：整数属性
    /// （`IntegerProperty`）先 `Integer.parseInt`（`"07"`、`"+7"` 都是 7），再看在不在
    /// `min..=max`；布尔和枚举属性按名字精确匹配。读不出来返回 `None`。
    ///
    /// Read text as an index into [`Self::values`] like vanilla `Property.getValue(String)`:
    /// an `IntegerProperty` goes through `Integer.parseInt` (`"07"` and `"+7"` are 7) and a
    /// range check; booleans and enums match the name exactly.
    pub fn value_index(&self, text: &str) -> Option<usize> {
        let position = |name: &str| self.values.iter().position(|value| *value == name);
        match self.kind {
            PropertyKind::Integer { .. } => position(&text.parse::<i32>().ok()?.to_string()),
            PropertyKind::Boolean | PropertyKind::Enum { .. } => position(text),
        }
    }
}

/// 一个构造参数或者只读方法的结果，名字和官方的字段名相同，方法名后面带括号。
///
/// 记录类型的字段展开成多项：`type.canOpenByHand`、`type.setType.name`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockField {
    pub name: &'static str,
    pub value: FieldValue,
}

/// [`BlockField`] 的值。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FieldValue {
    Bool(bool),
    Int(i32),
    Float(f32),
    Double(f64),
    /// 方块的注册表 ID。官方的 `ResourceKey<Block>` 也转成这个。
    Block(i32),
    /// 方块状态 ID。
    State(u32),
    /// 物品的注册表 ID。
    Item(i32),
    /// `Direction` 的 ID。
    Direction(i32),
    Tag(BlockTag),
    /// 枚举常量的小写名字，或者 `BlockSetType`、`WoodType` 的名字。
    Name(&'static str),
}

// 表里的浮点数都来自官方的常量，没有 NaN。
impl Eq for FieldValue {}

/// 方块的渲染偏移（`OffsetType` 和它的两个上限）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockOffset {
    /// `XYZ`，否则是 `XZ`。
    pub vertical: bool,
    pub max_horizontal: f32,
    pub max_vertical: f32,
    /// 形状跟着偏移走。形状表里存的是偏移之前的形状，要按坐标加上偏移才是真实形状。
    pub moves_shape: bool,
}

impl Eq for BlockOffset {}

/// 一个流体状态，`FluidState` 的事实。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FluidFacts {
    /// 流体注册表 ID，见 [`registries::fluid`]。
    pub fluid: i32,
    pub source: bool,
    /// `getAmount`。
    pub amount: u8,
    /// 流体的 `falling` 属性。
    pub falling: bool,
    /// `createLegacyBlock` 的状态 ID。
    pub legacy_block: u32,
    /// `FluidState.getExplosionResistance`：爆炸射线穿过这个流体时消耗的强度。
    pub explosion_resistance: f32,
}

// 表里的浮点数都来自官方的常量，没有 NaN。
impl Eq for FluidFacts {}

/// 活塞推动时的反应，官方 `PushReaction`，顺序和官方一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PushReaction {
    /// 跟着活塞走，也能被拉回来。
    PushPull,
    /// 能推，不能拉。
    Push,
    /// 推的时候直接掉下来。
    Popped,
    /// 推不动。
    Immoveable,
    /// 只对实体有意义，方块不会碰到。
    IgnoreEntity,
}

/// 一个方块。除了状态 ID，其余字段都描述默认状态。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Block {
    pub name: &'static str,
    /// 第一个状态的 ID。这个方块的状态一直连续到下一个方块的 `first_state` 之前。
    pub first_state: u32,
    pub default_state: u32,
    /// 对应物品的注册表 ID，没有物品时是 [`items::AIR`]。挂墙变体对应主方块的物品。
    pub item: i32,
    /// 放置时的碰撞形状不为空，有碰撞的方块不能放在实体身上。
    pub has_collision: bool,
    /// 含水或者本身是流体。
    pub has_fluid: bool,
    /// 官方放下时占两格：有上下两半（`DoubleBlockHalf`）或者床头床尾（`BedPart`）属性。
    ///
    /// `pitcher_crop` 不算，它有 `half` 属性，但放下时只占一格，长大后才有上半。
    pub two_blocks: bool,
    /// 活塞推动时的反应，`state.getPistonPushReaction()`。
    pub push_reaction: PushReaction,
    /// 破坏速度是 -1：活塞不会推动，也不会打碎它。
    pub unbreakable: bool,
    /// 方块实体类型的 ID，见 [`registries::block_entity_type`]。
    pub block_entity_type: Option<i32>,
    /// `block.getClass().getSimpleName()`。
    pub class: BlockClass,
    /// 按官方 `StateDefinition` 的顺序。
    pub properties: &'static [PropertyDef],
    /// 官方类的构造参数，按名字排序。
    pub fields: &'static [BlockField],
    /// `NoteBlockInstrument` 的序列化名，`state.instrument()`。
    pub instrument: &'static str,
    /// 有渲染偏移时才有。
    pub offset: Option<BlockOffset>,
    /// `hasDynamicShape`：官方不缓存这种方块的形状，读取时要带上世界和位置。
    pub dynamic_shape: bool,
    /// 用桶取起这个方块时播的声音，`sound_event` 注册表 ID。只有实现 `BucketPickup` 的方块有。
    pub pickup_sound: Option<i32>,
    /// `defaultDestroyTime`，也就是硬度。`-1` 表示挖不动。
    pub destroy_time: f32,
    /// `requiresCorrectToolForDrops`：不带正确的工具时挖得慢，而且没有掉落物。
    pub requires_correct_tool_for_drops: bool,
    /// `Block.getSpeedFactor`：实体在上面移动时水平速度乘这个系数。
    ///
    /// `Block.getSpeedFactor`: horizontal speed is multiplied by this while the entity is on the block.
    pub speed_factor: f32,
    /// `Block.getBounceRestitution`：实体撞在上面时竖直方向保留多少速度。
    ///
    /// `Block.getBounceRestitution`: how much vertical speed remains after a bounce.
    pub bounce_restitution: f32,
    /// `Block.getExplosionResistance`：爆炸射线穿过这个方块时消耗的强度。
    ///
    /// `Block.getExplosionResistance`: how much blast power a ray loses in this block.
    pub explosion_resistance: f32,
}

// 表里的浮点数都来自官方的常量，没有 NaN。
impl Eq for Block {}

impl Block {
    /// 官方类的字段或者方法结果。名字写错时返回 `None`，见 [`BlockField`]。
    pub fn field(&self, name: &str) -> Option<FieldValue> {
        self.fields
            .iter()
            .find(|field| field.name == name)
            .map(|field| field.value)
    }
}

/// 官方 `Item` 的类：方块物品走哪条放置路径，非方块物品的 `useOn` 走哪条路。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// `BlockItem`：放置对应的方块。
    Block,
    /// `StandingAndWallBlockItem`：官方按视线在主方块和挂墙变体之间选。
    StandingAndWall,
    /// `BannerItem`：和 [`StandingAndWall`](Self::StandingAndWall) 相同。
    Banner,
    /// `HangingSignItem`：和 [`StandingAndWall`](Self::StandingAndWall) 相同。
    HangingSign,
    /// `PlayerHeadItem`：和 [`StandingAndWall`](Self::StandingAndWall) 相同。
    PlayerHead,
    /// `DoubleHighBlockItem`：官方放置前先清空上方一格。
    DoubleHigh,
    /// `PlaceOnWaterBlockItem`：只能放在水面上，点方块时不放置。
    PlaceOnWater,
    /// `GameMasterBlockItem`：要 gamemaster 权限才能放置。
    GameMaster,
    /// `ScaffoldingBlockItem`：有自己的目标位置算法。
    Scaffolding,
    /// `SolidBucketItem`：`powder_snow_bucket`。
    SolidBucket,
    /// `FlintAndSteelItem`：点燃营火、蜡烛，或者在点中的面前生火。
    FlintAndSteel,
    /// `FireChargeItem`：和打火石相同，写方块的标记不同。
    FireCharge,
    /// `HoneycombItem`：给铜涂蜡。
    Honeycomb,
    /// `ShearsItem`：让 `GrowingPlantHeadBlock` 停止生长。
    Shears,
    /// `EnderEyeItem`：装进末地传送门框架。
    EnderEye,
    /// `DebugStickItem`：要 gamemaster 权限。
    DebugStick,
    /// `BrushItem`：开始刷，结果在后面的使用刻里。
    Brush,
    /// `BoneMealItem`：催熟能长的方块，或者在水里长海草。
    BoneMeal,
    /// 别的非方块物品，`useOn` 只看 [`Item::block_transformer`]。
    Other,
}

/// 一个物品。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    pub name: &'static str,
    pub kind: ItemKind,
    /// 放置的方块的注册表 ID，只有方块物品才有。
    pub block: Option<i32>,
    /// `StandingAndWallBlockItem.wallBlock`：挂墙变体的方块注册表 ID。
    pub wall_block: Option<i32>,
    /// `StandingAndWallBlockItem.attachmentDirection` 的 ID：主方块朝这个方向贴着支撑。
    pub attachment: Option<i32>,
    pub max_stack_size: i32,
    /// `max_damage` 组件，没有这个组件时物品不能受损。
    ///
    /// The `max_damage` component. The item cannot take damage when this is absent.
    pub max_damage: Option<i32>,
    /// `enchantable` 组件的 `value`，附魔台算等级时用；没有这个组件就不能附魔。
    ///
    /// The `value` of the `enchantable` component. Enchanting cost uses it; items without
    /// the component cannot be enchanted.
    pub enchantable: Option<i32>,
    /// 手持这个物品时，创造模式玩家能不能破坏方块。
    pub can_destroy_blocks_in_creative: bool,
    /// 有 `consumable` 组件：放置失败时官方会开始吃。
    pub consumable: bool,
    /// `compostable` 组件：能放进堆肥桶，放一个加几层。
    pub compostable: Option<CompostLayers>,
    /// 有 `jukebox_playable` 组件。
    pub jukebox_playable: bool,
    /// `block_transformer` 组件：斧子、锄头、锹右键时改方块的规则。
    pub block_transformer: Option<&'static BlockTransformer>,
    /// 有 `blocks_attacks` 组件，也就是盾牌。拿在副手时主手的 `block_transformer` 不起作用。
    pub blocks_attacks: bool,
    /// `SolidBucketItem.placeSound`：放下时播放的声音，只有细雪桶有。
    /// `SolidBucketItem.placeSound`. Only the powder-snow bucket has one.
    pub place_sound: Option<i32>,
    /// `BucketItem.playEmptySound` 或 `MobBucketItem.emptySound`。只有这两种桶有。
    /// `BucketItem.playEmptySound`, or `MobBucketItem.emptySound`. Only those buckets have one.
    pub empty_sound: Option<i32>,
    /// 倒空时 `SoundSource` 的序号。生物桶是 `NEUTRAL`，其余是 `BLOCKS`。
    /// `SoundSource` ordinal when emptying. `NEUTRAL` for a mob bucket, `BLOCKS` otherwise.
    pub empty_source: Option<i32>,
    /// `MobBucketItem.type` 的注册表名。倒出后 `playAmbientSound` 的音效挂在 `entity.<这段路径>.` 下。
    /// Registry name of `MobBucketItem.type`. `playAmbientSound` after pouring uses events under
    /// `entity.<this path>.`.
    pub bucket_entity: Option<&'static str>,
}

/// `compostable` 组件的 `layers`，数据包 `context_int_provider/compostable` 里的整数提供器。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompostLayers {
    /// 固定加这么多层，不取随机数。
    Constant(i32),
    /// 堆肥桶空着时加 `when_empty` 层；否则 `nextInt(总权重)` 按权重抽一项，元素是（层数，权重）。
    Weighted {
        when_empty: i32,
        distribution: &'static [(i32, i32)],
    },
}

/// 数据驱动的 `BlockTransformer`，条目在 [`block_transformers`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockTransformer {
    pub name: &'static str,
    /// 按顺序试，第一项给出新状态时就用它。
    pub transforms: &'static [BlockTransform],
}

/// `BlockTransformer.BlockTransformData` 里改方块的部分。掉落物不在这里。
///
/// The block-changing part of `BlockTransformer.BlockTransformData`. Loot is not included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockTransform {
    pub provider: StateProvider,
    /// `disallowedFaces`：点中这些面时跳过这一项，是 `Direction` 的 ID。
    pub disallowed_faces: &'static [i32],
    /// `updateFromNeighbors`：写入前先按六个邻居更新一遍状态。
    pub update_from_neighbors: bool,
    /// `consumeOnUse`：可堆叠物品用完时减 1。codec 缺省是 true。
    ///
    /// `consumeOnUse`: a stackable item loses one when this is true. The codec default is true.
    pub consume_on_use: bool,
    /// `itemDamagePerUse`：不可堆叠时交给 `hurtAndBreak` 的点数。codec 缺省是 0，这里是加载后的值。
    ///
    /// `itemDamagePerUse`: the `hurtAndBreak` amount for an unstackable item. The codec default is 0; this is the loaded value.
    pub item_damage_per_use: i32,

    /// `sound`：写入后放的音效事件，没配时官方用的是 `SoundEvents.EMPTY`。
    pub sound: Option<u16>,
    /// `particle`：`TransformParticle` 发的等级事件，`NONE` 是 0。
    pub particle: i32,
    /// `transform_type == COPPER_CHEST`：改完方块还要给大箱子的另一半发一次粒子。
    pub copper_chest: bool,
}

/// 一条附魔上的 `minecraft:item_damage` 效果，数据在 [`item_damage`]。
///
/// One enchantment's `minecraft:item_damage` effects. The table is [`item_damage`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ItemDamageEnchantment {
    /// 附魔注册表 ID。
    ///
    /// Enchantment registry id.
    pub enchantment: i32,
    pub effects: &'static [ItemDamageEffect],
}

/// 一个带 `minecraft:damage_protection` 或 `minecraft:damage_immunity` 效果的附魔，数据在
/// [`damage_enchantments`]。
///
/// An enchantment with `minecraft:damage_protection` or `minecraft:damage_immunity` effects.
/// The table is [`damage_enchantments`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DamageEnchantment {
    /// 附魔注册表 ID。
    ///
    /// Enchantment registry id.
    pub enchantment: i32,
    /// `slots` 里各槽位组的 `EquipmentSlotGroup` ID：`any` 0、`mainhand` 1、`offhand` 2、
    /// `hand` 3、`feet` 4、`legs` 5、`chest` 6、`head` 7、`armor` 8、`body` 9、`saddle` 10。
    ///
    /// The `EquipmentSlotGroup` ids of `slots`: `any` 0, `mainhand` 1, `offhand` 2, `hand` 3,
    /// `feet` 4, `legs` 5, `chest` 6, `head` 7, `armor` 8, `body` 9, `saddle` 10.
    pub slots: &'static [i32],
    /// `minecraft:damage_protection`，按官方 `getEffects` 的顺序。
    ///
    /// `minecraft:damage_protection`, in official `getEffects` order.
    pub protection: &'static [DamageProtectionEffect],
    /// `minecraft:damage_immunity` 每一条的条件；`None` 表示没有 `requirements`，总是免疫。
    ///
    /// The condition of each `minecraft:damage_immunity` entry; `None` means no
    /// `requirements`, so the immunity always applies.
    pub immunity: &'static [Option<DamageCondition>],
}

/// 一个带 `minecraft:post_attack` 效果的附魔，数据在 [`post_attack`]。
///
/// An enchantment with `minecraft:post_attack` effects. The table is [`post_attack`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PostAttackEnchantment {
    /// 附魔注册表 ID。
    ///
    /// Enchantment registry id.
    pub enchantment: i32,
    /// `slots` 的 `EquipmentSlotGroup` ID，编号同 [`DamageEnchantment::slots`]。
    ///
    /// The `EquipmentSlotGroup` ids of `slots`, numbered as in [`DamageEnchantment::slots`].
    pub slots: &'static [i32],
    /// `minecraft:post_attack`，按官方 `getEffects` 的顺序。
    ///
    /// `minecraft:post_attack`, in official `getEffects` order.
    pub effects: &'static [PostAttackEffect],
}

/// `TargetedConditionalEffect<EnchantmentEntityEffect>`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PostAttackEffect {
    /// 附魔要在谁身上（`enchanted`）：只有和 `doPostAttack` 传进来的那一方相同时才跑。
    ///
    /// Who carries the enchantment (`enchanted`): runs only when it equals the side
    /// `doPostAttack` was called for.
    pub enchanted: EnchantmentTarget,
    /// 效果落到谁身上（`affected`）。
    ///
    /// Who the effect lands on (`affected`).
    pub affected: EnchantmentTarget,
    pub effect: EntityEffect,
    /// `None` 表示没有 `requirements`，效果总是生效。
    ///
    /// `None` means the effect has no `requirements` and always runs.
    pub requirement: Option<PostAttackCondition>,
}

/// `EnchantmentTarget`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnchantmentTarget {
    Attacker,
    DamagingEntity,
    Victim,
}

/// `EnchantmentEntityEffect`。被打者一侧的效果生成器只放行能逐条解释的几种；攻击者一侧的
/// 效果由各自的专门实现处理，这里只留类型名，让测试能发现新加的效果。
///
/// `EnchantmentEntityEffect`. On the victim side the generator only lets through the shapes that
/// are interpreted entry by entry; attacker-side effects have dedicated implementations and keep
/// only their type names here, so tests notice new ones.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EntityEffect {
    /// `AllOf.EntityEffects`：按顺序逐个套用。
    ///
    /// `AllOf.EntityEffects`: apply each effect in order.
    AllOf(&'static [EntityEffect]),
    /// `DamageEntity`：`Mth.randomBetween(entity.getRandom(), min, max)` 的伤害，伤害来源是
    /// 附魔物品的持有者。
    ///
    /// `DamageEntity`: `Mth.randomBetween(entity.getRandom(), min, max)` damage whose source
    /// is the enchanted item's owner.
    DamageEntity {
        damage_type: &'static str,
        min_damage: LevelBasedValue,
        max_damage: LevelBasedValue,
    },
    /// `ChangeItemDamage`：附魔物品 `hurtAndBreak((int) amount)`。
    ///
    /// `ChangeItemDamage`: `hurtAndBreak((int) amount)` on the enchanted item.
    ChangeItemDamage { amount: LevelBasedValue },
    /// 攻击者一侧、由专门实现处理的效果：只留官方类型名。
    ///
    /// An attacker-side effect handled by a dedicated implementation: only the type name.
    Dedicated(&'static str),
}

/// `post_attack` 的条件。被打者一侧只放行 `random_chance` 配 `enchantment_level`；攻击者一侧的
/// 条件由专门实现处理。
///
/// The conditions of `post_attack`. On the victim side only `random_chance` with
/// `enchantment_level` gets through; attacker-side conditions belong to dedicated implementations.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PostAttackCondition {
    /// `LootItemRandomChanceCondition`：`random.nextFloat() < chance`，`chance` 是
    /// `EnchantmentLevelProvider` 按附魔等级算的值。
    ///
    /// `LootItemRandomChanceCondition`: `random.nextFloat() < chance`, with `chance` an
    /// `EnchantmentLevelProvider` value for the enchantment level.
    RandomChance(LevelBasedValue),
    /// 攻击者一侧、由专门实现处理的条件。
    ///
    /// An attacker-side condition handled by a dedicated implementation.
    Dedicated,
}

/// `ConditionalEffect<EnchantmentValueEffect>`，条件是伤害来源谓词。
///
/// `ConditionalEffect<EnchantmentValueEffect>` whose condition is a damage-source predicate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DamageProtectionEffect {
    pub effect: ValueEffect,
    /// `None` 表示没有 `requirements`，效果总是生效。
    ///
    /// `None` means the effect has no `requirements` and always runs.
    pub requirement: Option<DamageCondition>,
}

/// 伤害效果的战利品条件：`all_of` / `any_of` / `inverted` 和 `damage_source_properties`。
///
/// The loot conditions of damage effects: `all_of`, `any_of`, `inverted` and
/// `damage_source_properties`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DamageCondition {
    AllOf(&'static [DamageCondition]),
    AnyOf(&'static [DamageCondition]),
    Inverted(&'static DamageCondition),
    /// `DamageSourcePredicate.tags`：每一项（伤害类型标签名，期望值）都要成立。
    ///
    /// `DamageSourcePredicate.tags`: every (damage type tag, expected) pair must hold.
    Tags(&'static [(&'static str, bool)]),
}

/// `ConditionalEffect<EnchantmentValueEffect>`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ItemDamageEffect {
    pub effect: ValueEffect,
    /// `None` 表示没有 `requirements`，效果总是生效。
    ///
    /// `None` means the effect has no `requirements` and always runs.
    pub requirement: Option<ToolMatch>,
}

/// `EnchantmentValueEffect`。只有 `RemoveBinomial` 会取随机数。
///
/// `EnchantmentValueEffect`. Only `RemoveBinomial` draws from the random source.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ValueEffect {
    /// `AddValue`：加上算出来的值。
    ///
    /// `AddValue`: add the calculated value.
    Add(LevelBasedValue),
    /// `MultiplyValue`。
    Multiply(LevelBasedValue),
    /// `SetValue`。
    Set(LevelBasedValue),
    /// `RemoveBinomial`：按概率从点数里丢掉若干。
    ///
    /// `RemoveBinomial`: drop some of the points with the calculated chance.
    RemoveBinomial { chance: LevelBasedValue },
    /// `ScaleExponentially`：`input * base^exponent`。
    ///
    /// `ScaleExponentially`: `input * base^exponent`.
    Exponential {
        base: LevelBasedValue,
        exponent: LevelBasedValue,
    },
    /// `AllOf.ValueEffects`：按顺序套用。
    ///
    /// `AllOf.ValueEffects`: apply each effect in order.
    AllOf(&'static [ValueEffect]),
}

/// `LevelBasedValue.calculate`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LevelBasedValue {
    Constant(f32),
    Linear {
        base: f32,
        per_level_above_first: f32,
    },
    Fraction {
        numerator: &'static LevelBasedValue,
        denominator: &'static LevelBasedValue,
    },
    Clamped {
        value: &'static LevelBasedValue,
        min: f32,
        max: f32,
    },
    LevelsSquared {
        added: f32,
    },
    Exponent {
        base: &'static LevelBasedValue,
        power: &'static LevelBasedValue,
    },
    Lookup {
        values: &'static [f32],
        fallback: &'static LevelBasedValue,
    },
}

/// `MatchTool` 以及包住它的 `inverted` / `all_of` / `any_of`。条件本身不取随机数。
///
/// `MatchTool`, plus `inverted` / `all_of` / `any_of` around it. Conditions do not draw random numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolMatch {
    /// 没有物品谓词，或者谓词没有 `items`：手里的物品都算匹配。
    ///
    /// No item predicate, or a predicate without `items`: any held item matches.
    Any,
    Tag(ItemTag),
    Items(&'static [i32]),
    Inverted(&'static ToolMatch),
    AllOf(&'static [ToolMatch]),
    AnyOf(&'static [ToolMatch]),
}

/// 官方的 `BlockStateProvider`，只有官方数据用到的几种，生成器遇到别的会报错。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateProvider {
    /// `SimpleStateProvider`：固定的状态 ID。
    Simple(u32),
    /// `CopyPropertiesProvider`：`source` 给的状态，复制上这一格现有状态的属性。
    CopyProperties(&'static StateProvider),
    /// `RuleBasedStateProvider`：第一条成立并且给出状态的规则，都不成立时问 `fallback`。
    RuleBased {
        rules: &'static [StateRule],
        fallback: Option<&'static StateProvider>,
    },
}

/// `RuleBasedStateProvider.Rule`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateRule {
    pub if_true: BlockPredicate,
    pub then: StateProvider,
}

/// 官方的 `BlockPredicate`，只有官方数据用到的几种。`offset` 是相对被判定位置的偏移。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockPredicate {
    /// `matching_blocks`：那一格是这些方块之一，都是方块注册表 ID。
    MatchingBlocks {
        offset: [i32; 3],
        blocks: &'static [i32],
    },
    /// `matching_block_tag`。
    MatchingBlockTag { offset: [i32; 3], tag: BlockTag },
    /// `all_of`。
    AllOf(&'static [BlockPredicate]),
}

/// 查找一个状态所属的方块，状态 ID 不存在时返回 `None`。
pub fn block_of_state(state: u32) -> Option<&'static Block> {
    blocks::BLOCKS.get(block_id_of_state(state)?)
}

/// `Attribute.isClientSyncable()`：官方在 `Attributes` 静态块里给这些属性调了
/// `setSyncable(true)`。`getSyncableAttributes` 只收这些，配对时发 `update_attributes`。
///
/// `Attribute.isClientSyncable()`: vanilla calls `setSyncable(true)` for these
/// in `Attributes`' static block. `getSyncableAttributes` sends only these.
const CLIENT_SYNCABLE_ATTRIBUTES: &[&str] = &[
    "minecraft:air_drag_modifier",
    "minecraft:armor",
    "minecraft:armor_toughness",
    "minecraft:attack_speed",
    "minecraft:below_name_distance",
    "minecraft:block_break_speed",
    "minecraft:block_interaction_range",
    "minecraft:bounciness",
    "minecraft:burning_time",
    "minecraft:camera_distance",
    "minecraft:entity_interaction_range",
    "minecraft:explosion_knockback_resistance",
    "minecraft:fall_damage_multiplier",
    "minecraft:flying_speed",
    "minecraft:friction_modifier",
    "minecraft:gravity",
    "minecraft:jump_strength",
    "minecraft:luck",
    "minecraft:max_absorption",
    "minecraft:max_health",
    "minecraft:mining_efficiency",
    "minecraft:movement_efficiency",
    "minecraft:movement_speed",
    "minecraft:name_tag_distance",
    "minecraft:oxygen_bonus",
    "minecraft:safe_fall_distance",
    "minecraft:scale",
    "minecraft:sneaking_speed",
    "minecraft:step_height",
    "minecraft:submerged_mining_speed",
    "minecraft:sweeping_damage_ratio",
    "minecraft:water_movement_efficiency",
];

/// `minecraft:damage_type` 注册表名 → ID 索引，首次用到时从 [`registries::SYNCED_REGISTRIES`] 构建。
///
/// The `minecraft:damage_type` name → registry id map, built once from [`registries::SYNCED_REGISTRIES`].
static DAMAGE_TYPE_IDS: LazyLock<HashMap<&'static str, i32>> = LazyLock::new(|| {
    registries::SYNCED_REGISTRIES
        .iter()
        .find(|registry| registry.name == "minecraft:damage_type")
        .map(|registry| {
            registry
                .entries
                .iter()
                .enumerate()
                .filter_map(|(id, &name)| i32::try_from(id).ok().map(|id| (name, id)))
                .collect()
        })
        .unwrap_or_default()
});

/// `minecraft:damage_type` 注册表 ID；顺序和配置阶段同步给客户端的表一致。
///
/// The `minecraft:damage_type` registry id, in the order sent to the client.
pub fn damage_type_id(name: &str) -> Option<i32> {
    DAMAGE_TYPE_IDS.get(name).copied()
}

/// 这个属性 ID 要不要同步给客户端（`Attribute.isClientSyncable`）。
///
/// Whether this attribute id is synced to the client.
pub fn is_client_syncable_attribute(id: i32) -> bool {
    (0..registries::attribute::TOTAL as i32).contains(&id)
        && *CLIENT_SYNCABLE_ATTRIBUTE_MASK >> id & 1 != 0
}

const _: () = assert!(registries::attribute::TOTAL <= u64::BITS);

/// [`CLIENT_SYNCABLE_ATTRIBUTES`] 按注册表 ID 展开成位图，追踪同步每刻逐属性查询。
///
/// [`CLIENT_SYNCABLE_ATTRIBUTES`] as a bitmap by registry id; entity tracking
/// asks once per attribute every tick.
static CLIENT_SYNCABLE_ATTRIBUTE_MASK: LazyLock<u64> = LazyLock::new(|| {
    registries::attribute::NAMES
        .iter()
        .enumerate()
        .filter(|(_, name)| CLIENT_SYNCABLE_ATTRIBUTES.binary_search(name).is_ok())
        .fold(0, |mask, (id, _)| mask | 1 << id)
});

/// 每个状态所属方块的注册表 ID，编译期从 [`blocks::BLOCKS`] 的连续区间展开，
/// 让热路径上的 [`block_id_of_state`] 变成一次下标访问。
///
/// The block registry id of each state, expanded at compile time from the
/// contiguous ranges in [`blocks::BLOCKS`] so [`block_id_of_state`] is an O(1) index.
static STATE_TO_BLOCK: [u16; blocks::TOTAL_STATES as usize] = {
    let mut table = [0u16; blocks::TOTAL_STATES as usize];
    let mut block_id = 0usize;
    while block_id < blocks::BLOCKS.len() {
        let start = blocks::BLOCKS[block_id].first_state as usize;
        let end = if block_id + 1 < blocks::BLOCKS.len() {
            blocks::BLOCKS[block_id + 1].first_state as usize
        } else {
            blocks::TOTAL_STATES as usize
        };
        let mut state = start;
        while state < end {
            table[state] = block_id as u16;
            state += 1;
        }
        block_id += 1;
    }
    table
};

/// 一个状态所属方块的注册表 ID，状态 ID 不存在时返回 `None`。
#[inline]
pub const fn block_id_of_state(state: u32) -> Option<usize> {
    if state >= blocks::TOTAL_STATES {
        return None;
    }
    Some(STATE_TO_BLOCK[state as usize] as usize)
}

/// 一个方块有多少个状态。
pub fn state_count(block_id: usize) -> u32 {
    let next = blocks::BLOCKS
        .get(block_id + 1)
        .map_or(blocks::TOTAL_STATES, |block| block.first_state);
    next - blocks::BLOCKS[block_id].first_state
}

/// 状态的事实，位的含义见 [`facts`]。状态 ID 不存在时 panic。
pub fn state_facts(state: u32) -> u64 {
    states::STATE_FACTS[state as usize]
}

/// 状态的 `BlockStateBase.getMapColor` 颜色 ID（0..=61，0 是 `MapColor.NONE`）。
/// 状态 ID 不存在时 panic。
///
/// The `MapColor.id` (`BlockStateBase.getMapColor`, 0..=61, 0 = `MapColor.NONE`).
/// Panics on an unknown state.
#[inline]
pub fn state_map_color(state: u32) -> u8 {
    ((states::STATE_FACTS[state as usize] >> facts::MAP_COLOR_SHIFT) & facts::MAP_COLOR_MASK) as u8
}

/// 状态的流体。状态 ID 不存在时 panic。
pub fn state_fluid(state: u32) -> &'static FluidFacts {
    &states::FLUID_STATES[usize::from(states::STATE_FLUID[state as usize])]
}

/// 状态的 `getLightDampening`。状态 ID 不存在时 panic。
pub fn light_dampening(state: u32) -> u8 {
    states::LIGHT_DAMPENING[state as usize]
}

/// `BlockState.rotate(rotation)`：按 `Rotation.ordinal()`（0=NONE、1=CLOCKWISE_90、
/// 2=CLOCKWISE_180、3=COUNTERCLOCKWISE_90）查表。状态 ID 不存在时 panic。
///
/// `BlockState.rotate(rotation)` looked up by `Rotation.ordinal()` (0=NONE,
/// 1=CLOCKWISE_90, 2=CLOCKWISE_180, 3=COUNTERCLOCKWISE_90). Panics on an unknown state.
pub fn state_rotation(state: u32, rotation: u32) -> u32 {
    states::STATE_ROTATION[state as usize * 4 + rotation as usize]
}

/// `BlockState.mirror(mirror)`：按 `Mirror.ordinal()`（0=NONE、1=LEFT_RIGHT、
/// 2=FRONT_BACK）查表。状态 ID 不存在时 panic。
///
/// `BlockState.mirror(mirror)` looked up by `Mirror.ordinal()` (0=NONE, 1=LEFT_RIGHT,
/// 2=FRONT_BACK). Panics on an unknown state.
pub fn state_mirror(state: u32, mirror: u32) -> u32 {
    states::STATE_MIRROR[state as usize * 3 + mirror as usize]
}

/// 状态的 `WalkNodeEvaluator.getPathTypeFromState`。`None` 表示形状依赖世界或方块实体，
/// 必须在运行时按真实上下文重算。状态 ID 不存在时返回 `None`，不 panic。
///
/// `WalkNodeEvaluator.getPathTypeFromState` for a state. `None` means the shape
/// depends on the world or a block entity and has to be computed at runtime.
/// Unknown state IDs also return `None` instead of panicking.
pub fn path_type_of_state(state: u32) -> Option<PathType> {
    states::STATE_PATH_TYPE
        .get(state as usize)
        .copied()
        .flatten()
}

/// 状态作为 `checkNeighbourBlocks` 唯一邻居时把节点改成什么。`None` 同样表示需要运行时算。
///
/// What `checkNeighbourBlocks` turns a node into when this state is its only
/// neighbour. `None` likewise means runtime computation is required.
pub fn neighbor_path_type_of_state(state: u32) -> Option<PathType> {
    states::NEIGHBOR_PATH_TYPE
        .get(state as usize)
        .copied()
        .flatten()
}

/// 状态的 `getLightEmission`。状态 ID 不存在时 panic。
pub fn light_emission(state: u32) -> u8 {
    light::LIGHT_EMISSION[state as usize]
}

/// 光照引擎看到的 6 个面的遮挡形状编号，官方的 `LightEngine.getOcclusionShape`，按 `Direction` 的 ID 排列。
///
/// 编号 0 是空形状，1 是完整方块，两个编号之间能不能挡住光看 [`face_shape_occludes`]。状态 ID 不存在时 panic。
pub fn light_occlusion_faces(state: u32) -> &'static [u16; 6] {
    &light::OCCLUSION_FACES[usize::from(light::LIGHT_OCCLUSION[state as usize])]
}

/// 官方的 `Shapes.faceShapeOccludes`：两个面形状合起来盖满整个面。参数是 [`light_occlusion_faces`] 的编号。
pub fn face_shape_occludes(shape: u16, occluder: u16) -> bool {
    let bit = usize::from(shape) * light::FACE_SHAPE_COUNT + usize::from(occluder);
    light::FACE_OCCLUDES[bit / 64] >> (bit % 64) & 1 == 1
}

/// `CollisionContext.empty()` 下的碰撞形状。[`BlockOffset::moves_shape`] 的方块要自己加上偏移。
pub fn collision_shape(state: u32) -> &'static [Aabb] {
    shape_at(shapes::COLLISION_SHAPE[state as usize])
}

/// 碰撞形状的官方 `toAabbs` 原样盒子：活塞推实体（`PistonMovingBlockEntity.moveCollidedEntities`）
/// 逐盒算推开的距离，用的是这一份。[`collision_shape`] 在形状网格的 0 / 1 线上切开过盒子
/// （只有长活塞头），实体逐盒碰撞才和官方的网格一致；两份的并集相同。
///
/// The plain vanilla `toAabbs` boxes of the collision shape, which piston pushes
/// (`PistonMovingBlockEntity.moveCollidedEntities`) walk box by box. [`collision_shape`]
/// cuts boxes at the shape grid's 0 / 1 lines (only long piston heads) so per-box
/// entity collision matches the vanilla grid; both have the same union.
pub fn collision_aabbs(state: u32) -> &'static [Aabb] {
    let index = shapes::COLLISION_SHAPE[state as usize];
    match shapes::MERGED_SHAPES.binary_search_by_key(&index, |&(index, _)| index) {
        Ok(found) => shapes::MERGED_SHAPES[found].1,
        Err(_) => shape_at(index),
    }
}

/// `CollisionContext.placementContext` 下的碰撞形状。
pub fn placement_collision_shape(state: u32) -> &'static [Aabb] {
    match shapes::PLACEMENT_COLLISION.binary_search_by_key(&state, |&(id, _)| id) {
        Ok(index) => shape_at(shapes::PLACEMENT_COLLISION[index].1),
        Err(_) => collision_shape(state),
    }
}

/// `getShape` 的形状，也就是选中框。
pub fn outline_shape(state: u32) -> &'static [Aabb] {
    shape_at(shapes::OUTLINE_SHAPE[state as usize])
}

/// `getVisualShape` 的形状：视线 clip（`ClipContext.Block.VISUAL`）用它。官方缺省
/// 是 [`collision_shape`]（`getVisualShape` 默认转发 `getCollisionShape`），只有栅栏 /
/// 雪层覆写成 [`outline_shape`]、透明的（玻璃 / 铁栏杆 / 细雪）没有视觉形状、泥巴 /
/// 灵魂沙是完整方块。
///
/// `getVisualShape`, the shape used by the visual block clip. Vanilla defaults to
/// [`collision_shape`] (`getVisualShape` forwards to `getCollisionShape`); fences
/// and snow layers override it to [`outline_shape`], transparent blocks (glass,
/// iron bars, powder snow) have no visual shape, and mud / soul sand are a full
/// cube.
pub fn visual_shape(state: u32) -> &'static [Aabb] {
    let class = block_of_state(state).map_or(BlockClass::TransparentBlock, |block| block.class);
    match class {
        BlockClass::TransparentBlock
        | BlockClass::StainedGlassBlock
        | BlockClass::TintedGlassBlock
        | BlockClass::WaterloggedTransparentBlock
        | BlockClass::IronBarsBlock
        | BlockClass::StainedGlassPaneBlock
        | BlockClass::PowderSnowBlock => shapes::SHAPES[0],
        BlockClass::MudBlock | BlockClass::SoulSandBlock => shapes::SHAPES[1],
        BlockClass::FenceBlock | BlockClass::SnowLayerBlock => outline_shape(state),
        _ => collision_shape(state),
    }
}

/// `getBlockSupportShape` 的形状。
pub fn support_shape(state: u32) -> &'static [Aabb] {
    shape_at(shapes::SUPPORT_SHAPE[state as usize])
}

fn shape_at(index: u16) -> &'static [Aabb] {
    shapes::SHAPES[usize::from(index)]
}

/// 状态的碰撞形状种类。查表和 `collision_shape` 用的是同一份生成数据，
/// 形状跟随渲染偏移、方块实体或实体状态变化时返回 [`CollisionShapeKind::Other`]。
///
/// The collision-shape category of a state. Derived from the same generated
/// data as `collision_shape`; states whose shape depends on a render offset,
/// a block entity or an entity return [`CollisionShapeKind::Other`].
pub fn collision_shape_kind(state: u32) -> CollisionShapeKind {
    shapes::COLLISION_SHAPE_KIND
        .get(state as usize)
        .copied()
        .unwrap_or(CollisionShapeKind::Other)
}

/// 方块注册名 → [`blocks::BLOCKS`] 下标，首次用到时构建。读档时每个调色板项都要按名字找
/// 方块，逐个比较一千多个名字太慢。重名时保留第一个，和逐个找的结果一致。
///
/// Block registry name -> index into [`blocks::BLOCKS`], built on first use. Every
/// chunk palette entry is looked up by name on load; the first of any duplicate
/// wins, as the linear search did.
static BLOCK_INDEX: LazyLock<HashMap<&'static str, usize>> = LazyLock::new(|| {
    let mut index = HashMap::with_capacity(blocks::BLOCKS.len());
    for (position, block) in blocks::BLOCKS.iter().enumerate() {
        index.entry(block.name).or_insert(position);
    }
    index
});

/// 物品注册名 → [`items::ITEMS`] 下标，同 [`BLOCK_INDEX`]。
///
/// Item registry name -> index into [`items::ITEMS`], like [`BLOCK_INDEX`].
static ITEM_INDEX: LazyLock<HashMap<&'static str, usize>> = LazyLock::new(|| {
    let mut index = HashMap::with_capacity(items::ITEMS.len());
    for (position, item) in items::ITEMS.iter().enumerate() {
        index.entry(item.name).or_insert(position);
    }
    index
});

/// 按注册名找方块。名字要带命名空间，比如 `minecraft:stone`。
///
/// Looks up a block by registry name. The name includes the namespace, such as `minecraft:stone`.
pub fn block_by_name(name: &str) -> Option<&'static Block> {
    BLOCK_INDEX
        .get(name)
        .and_then(|&position| blocks::BLOCKS.get(position))
}

/// 按注册名找物品。名字要带命名空间，比如 `minecraft:stick`。
///
/// Looks up an item by registry name. The name includes the namespace, such as `minecraft:stick`.
pub fn item_by_name(name: &str) -> Option<&'static Item> {
    ITEM_INDEX
        .get(name)
        .and_then(|&position| items::ITEMS.get(position))
}

/// 一个方块标签包含的方块注册表 ID，标签不存在时返回 `None`。
///
/// `name` 要带命名空间，比如 `minecraft:replaceable`。
///
/// 切片借着当前线程绑定的那个世界，不要留过这一段代码。
///
/// The block registry ids of a block tag in the bound world, or `None` if absent. The slice
/// borrows from the world bound to this thread; do not keep it beyond the code at hand.
pub fn block_tag(name: &str) -> Option<TagIds> {
    TagIds::find(BLOCK_TAG_REGISTRY, name)
}

/// 内置的一个方块标签包含的方块注册表 ID，不看当前线程绑定的世界。世界生成解析配置时
/// 用它展开 `#标签`：解析结果整个进程共用，不能随哪个世界先用到而变。
///
/// The block registry ids of a built-in block tag, whatever world this thread is bound to.
/// World generation expands `#tags` with it while parsing its configuration: the parsed
/// result is shared by the whole process and must not depend on which world used it first.
pub fn built_in_block_tag(name: &str) -> Option<&'static [i32]> {
    built_in_tags()
        .find(BLOCK_TAG_REGISTRY, name)
        .map(|tag| &tag.ids[..])
}

/// 一个物品标签包含的物品注册表 ID，标签不存在时返回 `None`。
///
/// `name` 要带命名空间，比如 `minecraft:swords`。
pub fn item_tag(name: &str) -> Option<TagIds> {
    TagIds::find(ITEM_TAG_REGISTRY, name)
}

/// 一个实体类型标签包含的实体类型注册表 ID，标签不存在时返回 `None`。
///
/// `name` 要带命名空间，比如 `minecraft:followable_friendly_mobs`。
///
/// The entity-type registry IDs of an entity type tag, or `None` if absent.
pub fn entity_type_tag(name: &str) -> Option<TagIds> {
    TagIds::find(ENTITY_TYPE_TAG_REGISTRY, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 按名字查方块的索引和逐个比名字的线性查找对每个方块给出同一项（同名取靠前的），
    /// 不认识的名字都是 `None`。
    ///
    /// The by-name index agrees with a linear scan for every block (the earlier
    /// entry on a repeated name) and unknown names are `None`.
    #[test]
    fn block_by_name_matches_a_linear_scan() {
        for block in blocks::BLOCKS {
            let scanned = blocks::BLOCKS
                .iter()
                .position(|other| other.name == block.name)
                .expect("the block is in its own table");
            let found = block_by_name(block.name).expect("every block name resolves");
            assert_eq!(found.name, block.name);
            assert_eq!(
                found.default_state,
                blocks::BLOCKS[scanned].default_state,
                "{}",
                block.name
            );
        }
        for name in [
            "",
            "stone",
            "minecraft:",
            "minecraft:no_such_block",
            "Minecraft:stone",
        ] {
            assert!(block_by_name(name).is_none(), "{name}");
        }
    }

    /// 按名字的哈希索引和逐个比较的结果完全一样，不认识的名字仍是 `None`。
    /// The name index agrees with a linear search; unknown names stay `None`.
    #[test]
    fn name_lookups_match_a_linear_search() {
        // `BLOCKS` / `ITEMS` 是常量，各处取到的可能是不同副本，所以比内容不比地址。
        // The tables are consts and may be separate copies, so compare contents.
        for block in blocks::BLOCKS {
            let expected = blocks::BLOCKS
                .iter()
                .find(|other| other.name == block.name)
                .expect("方块");
            let found = block_by_name(block.name).expect("方块");
            assert_eq!(
                (found.name, found.first_state, found.default_state),
                (expected.name, expected.first_state, expected.default_state)
            );
        }
        for item in items::ITEMS {
            let expected = items::ITEMS
                .iter()
                .position(|other| other.name == item.name)
                .expect("物品");
            let found = item_by_name(item.name).expect("物品");
            let position = items::ITEMS
                .iter()
                .position(|other| other.name == found.name)
                .expect("物品");
            assert_eq!(position, expected);
        }
        for unknown in [
            "",
            "stone",
            "minecraft:",
            "minecraft:no_such_block",
            "minecraft:Stone",
        ] {
            assert!(block_by_name(unknown).is_none());
            assert!(item_by_name(unknown).is_none());
        }
        assert_eq!(
            block_by_name("minecraft:stone").map(|block| block.default_state),
            Some(blocks::STONE)
        );
    }

    /// `IntegerProperty.getValue` 用 `Integer.parseInt`：前导零和正负号都认，空白、小数、
    /// 超出范围不认；布尔和枚举只认原名。
    #[test]
    fn property_values_parse_like_vanilla() {
        let wheat = block_of_state(blocks::WHEAT).expect("wheat");
        let age = &wheat.properties[0];
        assert_eq!(age.name, "age");
        assert!(matches!(age.kind, PropertyKind::Integer { min: 0, max: 7 }));
        for (text, index) in [
            ("7", Some(7)),
            ("07", Some(7)),
            ("+7", Some(7)),
            ("-0", Some(0)),
        ] {
            assert_eq!(age.value_index(text), index, "{text}");
        }
        for text in ["8", "-1", " 7", "7.0", "", "+", "seven", "99999999999"] {
            assert_eq!(age.value_index(text), None, "{text}");
        }
        let stairs = block_of_state(blocks::OAK_STAIRS).expect("stairs");
        let facing = &stairs.properties[0];
        let waterlogged = stairs.properties.last().expect("waterlogged");
        assert_eq!(facing.value_index("east"), Some(3));
        assert_eq!(facing.value_index("East"), None);
        assert_eq!(waterlogged.value_index("false"), Some(1));
        assert_eq!(waterlogged.value_index("0"), None);
    }

    /// 同步属性表按名字排序，且每个名字都是真实存在的属性。改坏确认：把表里的
    /// `attack_damage`（官方不同步）加进来，或者漏掉一项，这里都会失败。
    ///
    /// The syncable list is sorted and every name exists. A wrong or missing
    /// entry is caught here.
    #[test]
    fn syncable_attributes_match_the_official_set() {
        assert!(CLIENT_SYNCABLE_ATTRIBUTES.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(CLIENT_SYNCABLE_ATTRIBUTES.len(), 32);
        for name in CLIENT_SYNCABLE_ATTRIBUTES {
            assert!(
                registries::attribute::by_name(name).is_some(),
                "{name} 不是属性"
            );
        }
        // 位图和逐名字查表的答案一致，越界编号一律不同步。
        // The bitmap answers like the per-name lookup; ids out of range never sync.
        let total = registries::attribute::TOTAL as i32;
        let mut syncable = 0;
        for id in -70..total + 70 {
            let by_name = registries::attribute::name_of(id)
                .is_some_and(|name| CLIENT_SYNCABLE_ATTRIBUTES.binary_search(&name).is_ok());
            assert_eq!(is_client_syncable_attribute(id), by_name, "attribute {id}");
            syncable += usize::from(by_name);
        }
        assert_eq!(syncable, CLIENT_SYNCABLE_ATTRIBUTES.len());
        assert!(!is_client_syncable_attribute(i32::MIN));
        assert!(!is_client_syncable_attribute(i32::MAX));
        // 官方不同步攻击伤害、击退和跟随距离。
        // Vanilla does not sync attack damage, knockback or follow range.
        assert!(!is_client_syncable_attribute(
            registries::attribute::ATTACK_DAMAGE
        ));
        assert!(!is_client_syncable_attribute(
            registries::attribute::FOLLOW_RANGE
        ));
        assert!(is_client_syncable_attribute(
            registries::attribute::MAX_HEALTH
        ));
    }

    /// `getVisualShape` 的特例必须和 javap 扫 `net/minecraft/world/level/block/`
    /// 得到的那份覆写清单一一对应。官方以后新增一个覆写 `getVisualShape` 的方块类，
    /// 而数据里多出一个 `BlockClass` 变体时，这里会因为多出一个「视觉形状不等于
    /// 碰撞形状」的类而失败。
    ///
    /// The `getVisualShape` special cases must match the javap scan of the block
    /// package: `FenceBlock` / `IronBarsBlock` / `MudBlock` / `PowderSnowBlock` /
    /// `SnowLayerBlock` / `SoulSandBlock` / `TransparentBlock` and their
    /// subclasses. Iron bars and transparent blocks return the empty shape, mud
    /// and soul sand the full cube, and fences / snow layers the outline. If
    /// vanilla later adds another override, its `BlockClass` shows up here and
    /// the test fails.
    #[test]
    fn visual_shape_specials_match_the_javap_list() {
        let mut non_default = std::collections::HashSet::new();
        for state in 0..blocks::TOTAL_STATES {
            let class = block_of_state(state).unwrap().class;
            if visual_shape(state) != collision_shape(state) {
                non_default.insert(class);
            }
        }
        // `PowderSnowBlock` 也声明了 `getVisualShape`（返回空），但它在空上下文里的
        // 碰撞形状本来就是空（`CollisionContext.empty()` 走到 `Shapes.empty()`），
        // 覆写是冗余的，所以不在这份「视觉 ≠ 碰撞」的清单里。
        //
        // `PowderSnowBlock` also declares `getVisualShape` (empty), but its
        // collision shape is already empty under `CollisionContext.empty()`, so
        // the override is redundant and absent from this visual-differs list.
        let expected: std::collections::HashSet<BlockClass> = [
            BlockClass::TransparentBlock,
            BlockClass::StainedGlassBlock,
            BlockClass::TintedGlassBlock,
            BlockClass::WaterloggedTransparentBlock,
            BlockClass::IronBarsBlock,
            BlockClass::StainedGlassPaneBlock,
            BlockClass::MudBlock,
            BlockClass::SoulSandBlock,
            BlockClass::FenceBlock,
            BlockClass::SnowLayerBlock,
        ]
        .into_iter()
        .collect();
        assert_eq!(non_default, expected);
    }

    fn short(name: &str) -> &str {
        name.strip_prefix("minecraft:").unwrap_or(name)
    }

    fn block(id: i32) -> &'static Block {
        &blocks::BLOCKS[usize::try_from(id).expect("注册表 ID 不是负数")]
    }

    fn item(id: i32) -> &'static Item {
        &items::ITEMS[usize::try_from(id).expect("注册表 ID 不是负数")]
    }

    /// 全部方块物品和它们放置的方块，规格里的数量都按这个口径统计。
    fn block_items() -> impl Iterator<Item = (&'static Item, &'static Block)> {
        items::ITEMS
            .iter()
            .filter_map(|item| Some((item, block(item.block?))))
    }

    #[test]
    fn describes_the_target_version() {
        assert_eq!(version::GAME_VERSION, "26.3");
        assert_eq!(version::PROTOCOL_VERSION, 777);
        assert_eq!(version::DATA_VERSION, 5023);
    }

    #[test]
    fn packet_ids_match_the_official_report() {
        assert_eq!(packets::login::clientbound::LOGIN_FINISHED, 2);
        assert_eq!(packets::configuration::clientbound::REGISTRY_DATA, 7);
        assert_eq!(packets::play::clientbound::LEVEL_CHUNK_WITH_LIGHT, 46);
    }

    #[test]
    fn air_is_block_state_zero() {
        assert_eq!(blocks::AIR, 0);
        const { assert!(blocks::GRASS_BLOCK < blocks::TOTAL_STATES) };
    }

    #[test]
    fn every_entry_list_is_filled() {
        assert!(!registries::SYNCED_REGISTRIES.is_empty());
        assert!(
            registries::SYNCED_REGISTRIES
                .iter()
                .all(|registry| !registry.name.is_empty())
        );
        const { assert!(registries::biome::TOTAL > 0) };
        assert_eq!(
            registries::KNOWN_PACKS,
            [KnownPack {
                namespace: "minecraft",
                id: "core",
                version: "26.3",
            }]
        );
    }

    #[test]
    fn entity_types_are_indexed_by_registry_id() {
        assert_eq!(
            entity_types::FACTS.len(),
            registries::entity_type::TOTAL as usize
        );
        let falling_block = &entity_types::FACTS[registries::entity_type::FALLING_BLOCK as usize];
        assert_eq!(falling_block.name, "minecraft:falling_block");
        assert_eq!(falling_block.update_interval, 20);
        let tnt = &entity_types::FACTS[registries::entity_type::TNT as usize];
        assert_eq!(tnt.name, "minecraft:tnt");
        assert_eq!(tnt.update_interval, 10);
    }

    #[test]
    fn static_and_dynamic_registries_have_tags() {
        let has_group = |name| tags::TAG_GROUPS.iter().any(|group| group.registry == name);
        assert!(has_group("minecraft:block"));
        assert!(has_group("minecraft:item"));
        assert!(has_group("minecraft:worldgen/biome"));
    }

    #[test]
    fn items_are_indexed_by_registry_id() {
        assert_eq!(items::ITEMS.len(), 1658);
        assert_eq!(items::ITEMS[0].name, "minecraft:air");
        assert_eq!(items::ITEMS[1].name, "minecraft:stone");
        assert_eq!(items::AIR, 0);
        assert_eq!(items::STONE, 1);
        assert_eq!(item(items::OMINOUS_BOTTLE).name, "minecraft:ominous_bottle");
    }

    #[test]
    fn item_kinds_follow_the_official_classes() {
        let count = |kind| items::ITEMS.iter().filter(|item| item.kind == kind).count();
        assert_eq!(count(ItemKind::Block), 1038);
        assert_eq!(count(ItemKind::StandingAndWall), 33);
        assert_eq!(count(ItemKind::Banner), 16);
        assert_eq!(count(ItemKind::HangingSign), 13);
        assert_eq!(count(ItemKind::PlayerHead), 1);
        assert_eq!(count(ItemKind::DoubleHigh), 29);
        assert_eq!(count(ItemKind::PlaceOnWater), 2);
        assert_eq!(count(ItemKind::GameMaster), 7);
        assert_eq!(count(ItemKind::Scaffolding), 1);
        assert_eq!(count(ItemKind::SolidBucket), 1);
        assert_eq!(count(ItemKind::Brush), 1);
        assert_eq!(count(ItemKind::BoneMeal), 1);
        assert_eq!(count(ItemKind::Other), 509);

        assert_eq!(item(items::LILY_PAD).kind, ItemKind::PlaceOnWater);
        assert_eq!(item(items::COMMAND_BLOCK).kind, ItemKind::GameMaster);
        assert_eq!(item(items::POWDER_SNOW_BUCKET).kind, ItemKind::SolidBucket);
        assert_eq!(item(items::FLINT_AND_STEEL).kind, ItemKind::FlintAndSteel);
        assert_eq!(item(items::FIRE_CHARGE).kind, ItemKind::FireCharge);
        assert_eq!(item(items::HONEYCOMB).kind, ItemKind::Honeycomb);
        assert_eq!(item(items::SHEARS).kind, ItemKind::Shears);
        assert_eq!(item(items::ENDER_EYE).kind, ItemKind::EnderEye);
        assert_eq!(item(items::DEBUG_STICK).kind, ItemKind::DebugStick);
        assert_eq!(item(items::BRUSH).kind, ItemKind::Brush);
        assert_eq!(item(items::BONE_MEAL).kind, ItemKind::BoneMeal);
    }

    #[test]
    fn only_block_items_have_a_block() {
        const NOT_BLOCK_ITEMS: [ItemKind; 9] = [
            ItemKind::FlintAndSteel,
            ItemKind::FireCharge,
            ItemKind::Honeycomb,
            ItemKind::Shears,
            ItemKind::EnderEye,
            ItemKind::DebugStick,
            ItemKind::Brush,
            ItemKind::BoneMeal,
            ItemKind::Other,
        ];
        assert_eq!(block_items().count(), 1141);
        for item in items::ITEMS {
            assert_eq!(
                item.block.is_none(),
                NOT_BLOCK_ITEMS.contains(&item.kind),
                "{}",
                item.name
            );
        }
    }

    #[test]
    fn tools_point_at_their_block_transformer() {
        let transformer = |id| item(id).block_transformer.map(|found| found.name);
        assert_eq!(transformer(items::WOODEN_AXE), Some("minecraft:axe"));
        assert_eq!(transformer(items::NETHERITE_HOE), Some("minecraft:hoe"));
        assert_eq!(transformer(items::STONE_SHOVEL), Some("minecraft:shovel"));
        assert_eq!(transformer(items::SHEARS), None);
        let with_transformer = items::ITEMS
            .iter()
            .filter(|item| item.block_transformer.is_some())
            .count();
        assert_eq!(with_transformer, 21);
    }

    #[test]
    fn only_the_shield_blocks_attacks() {
        let blocking: Vec<_> = items::ITEMS
            .iter()
            .filter(|item| item.blocks_attacks)
            .map(|item| item.name)
            .collect();
        assert_eq!(blocking, ["minecraft:shield"]);
    }

    #[test]
    fn the_shovel_makes_paths_only_under_air() {
        let [path] = block_transformers::SHOVEL.transforms else {
            panic!("the shovel has one transform");
        };
        assert_eq!(path.disallowed_faces, [0]);
        assert!(path.update_from_neighbors);
        assert!(path.consume_on_use);
        assert_eq!(path.item_damage_per_use, 1);
        let StateProvider::RuleBased { rules, fallback } = path.provider else {
            panic!("the shovel uses rules");
        };
        assert_eq!(fallback, None);
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].then, StateProvider::Simple(blocks::DIRT_PATH));
        assert_eq!(
            rules[0].if_true,
            BlockPredicate::AllOf(&[
                BlockPredicate::MatchingBlockTag {
                    offset: [0, 0, 0],
                    tag: tags::block_tags::TURNS_INTO_DIRT_PATH,
                },
                BlockPredicate::MatchingBlockTag {
                    offset: [0, 1, 0],
                    tag: tags::block_tags::AIR,
                },
            ])
        );
    }

    #[test]
    fn fourteen_items_place_a_block_with_another_name() {
        let mut found: Vec<_> = block_items()
            .filter(|(item, block)| item.name != block.name)
            .map(|(item, block)| (short(item.name), short(block.name)))
            .collect();
        found.sort_unstable();

        let mut expected = [
            ("redstone", "redstone_wire"),
            ("string", "tripwire"),
            ("wheat_seeds", "wheat"),
            ("powder_snow_bucket", "powder_snow"),
            ("cocoa_beans", "cocoa"),
            ("pumpkin_seeds", "pumpkin_stem"),
            ("melon_seeds", "melon_stem"),
            ("carrot", "carrots"),
            ("potato", "potatoes"),
            ("torchflower_seeds", "torchflower_crop"),
            ("pitcher_pod", "pitcher_crop"),
            ("beetroot_seeds", "beetroots"),
            ("sweet_berries", "sweet_berry_bush"),
            ("glow_berries", "cave_vines"),
        ];
        expected.sort_unstable();
        assert_eq!(found, expected);
    }

    #[test]
    fn ten_items_cannot_destroy_blocks_in_creative() {
        let mut found: Vec<_> = items::ITEMS
            .iter()
            .filter(|item| !item.can_destroy_blocks_in_creative)
            .map(|item| short(item.name))
            .collect();
        found.sort_unstable();

        let mut expected = [
            "wooden_sword",
            "stone_sword",
            "copper_sword",
            "golden_sword",
            "iron_sword",
            "diamond_sword",
            "netherite_sword",
            "mace",
            "trident",
            "debug_stick",
        ];
        expected.sort_unstable();
        assert_eq!(found, expected);
    }

    #[test]
    fn max_stack_size_comes_from_the_components() {
        assert_eq!(item(items::STONE).max_stack_size, 64);
        assert_eq!(item(items::ENDER_PEARL).max_stack_size, 16);
        assert_eq!(item(items::DIAMOND_SWORD).max_stack_size, 1);
    }

    #[test]
    fn compostable_comes_from_the_components() {
        let compostable = items::ITEMS
            .iter()
            .filter(|item| item.compostable.is_some());
        assert_eq!(compostable.count(), 122);
        assert!(item(items::OAK_LEAVES).compostable.is_some());
        assert!(item(items::STONE).compostable.is_none());
        assert!(item(items::AIR).compostable.is_none());
        assert_eq!(
            item(items::WHEAT_SEEDS).compostable,
            Some(CompostLayers::Weighted {
                when_empty: 1,
                distribution: &[(1, 30), (0, 70)],
            })
        );
        assert_eq!(
            item(items::CAKE).compostable,
            Some(CompostLayers::Constant(1))
        );
    }

    #[test]
    fn component_type_ids_match_the_official_bytes() {
        // `blocks-inventory.md` 2.5 的实测字节里，`max_stack_size` 是 1，`rarity` 是 12。
        assert_eq!(registries::data_component_type::MAX_STACK_SIZE, 1);
        assert_eq!(registries::data_component_type::RARITY, 12);
        assert_eq!(registries::data_component_type::ENCHANTMENTS, 13);
    }

    #[test]
    fn blocks_are_indexed_by_registry_id() {
        assert_eq!(blocks::BLOCKS.len(), 1286);
        assert_eq!(blocks::BLOCKS[0].name, "minecraft:air");
        assert_eq!(blocks::BLOCKS[1].name, "minecraft:stone");
        assert_eq!(blocks::BLOCKS[1].default_state, blocks::STONE);
        assert_eq!(item(items::STONE).block, Some(1));
    }

    #[test]
    fn a_block_without_an_item_points_at_air() {
        let without_item = blocks::BLOCKS
            .iter()
            .filter(|block| block.item == items::AIR && block.name != "minecraft:air")
            .count();
        assert_eq!(without_item, 77);
        assert_eq!(
            block_of_state(blocks::WATER).map(|block| block.item),
            Some(items::AIR)
        );
    }

    #[test]
    fn wall_variants_use_the_item_of_the_main_block() {
        assert_eq!(
            block_of_state(blocks::WALL_TORCH).map(|block| block.item),
            Some(items::TORCH)
        );
    }

    #[test]
    fn collision_uses_the_placement_context() {
        let without_collision = blocks::BLOCKS
            .iter()
            .filter(|block| !block.has_collision)
            .count();
        assert_eq!(without_collision, 253);

        let has_collision = |state| block_of_state(state).map(|block| block.has_collision);
        assert_eq!(has_collision(blocks::STONE), Some(true));
        assert_eq!(has_collision(blocks::AIR), Some(false));
        // 普通上下文里脚手架有碰撞，放置时没有，所以可以放在玩家身上。
        assert_eq!(has_collision(blocks::SCAFFOLDING), Some(false));
    }

    #[test]
    fn two_blocks_covers_doors_beds_and_tall_plants() {
        let found: Vec<_> = block_items()
            .filter(|(_, block)| block.two_blocks)
            .map(|(item, _)| short(item.name))
            .collect();
        let doors = found.iter().filter(|name| name.ends_with("_door")).count();
        let beds = found.iter().filter(|name| name.ends_with("_bed")).count();
        assert_eq!(doors, 22);
        assert_eq!(beds, 17);

        // 规格第 10 章的 47 种。pitcher_pod 不在里面：pitcher_crop 有 half 属性，
        // 但默认状态 age=0 只占一格，官方放下时也不放上半。
        assert_eq!(found.len(), 47);
        let others: Vec<_> = found
            .into_iter()
            .filter(|name| !name.ends_with("_door") && !name.ends_with("_bed"))
            .collect();
        assert_eq!(
            others,
            [
                "pitcher_plant",
                "small_dripleaf",
                "sunflower",
                "lilac",
                "rose_bush",
                "peony",
                "tall_grass",
                "large_fern",
            ]
        );
    }

    #[test]
    fn has_fluid_covers_the_blocks_that_are_waterlogged_by_default() {
        let found: Vec<_> = block_items()
            .filter(|(_, block)| block.has_fluid)
            .map(|(item, _)| short(item.name))
            .collect();
        assert_eq!(found.len(), 24);
        assert!(found.contains(&"seagrass"));
        assert!(found.contains(&"conduit"));
        assert!(found.contains(&"dead_tube_coral_fan"));
        assert!(!found.contains(&"stone"));
    }

    #[test]
    fn block_entity_types_use_the_registry_ids() {
        let with_block_entity = blocks::BLOCKS
            .iter()
            .filter(|block| block.block_entity_type.is_some())
            .count();
        assert_eq!(with_block_entity, 191);

        let block_entity_type =
            |state| block_of_state(state).and_then(|block| block.block_entity_type);
        assert_eq!(
            block_entity_type(blocks::CHEST),
            Some(registries::block_entity_type::CHEST)
        );
        assert_eq!(
            block_entity_type(blocks::OAK_WALL_SIGN),
            Some(registries::block_entity_type::SIGN)
        );
        assert_eq!(block_entity_type(blocks::STONE), None);
        // 26.3 的床已经不是方块实体了。
        assert_eq!(block_entity_type(blocks::RED_BED), None);
    }

    #[test]
    fn push_reactions_and_unbreakable_blocks_come_from_the_block_properties() {
        let block = |state| block_of_state(state).expect("状态属于某个方块");
        assert_eq!(
            block(blocks::PISTON).push_reaction,
            PushReaction::Immoveable
        );
        assert_eq!(
            block(blocks::STICKY_PISTON).push_reaction,
            PushReaction::Immoveable
        );
        assert_eq!(
            block(blocks::SLIME_BLOCK).push_reaction,
            PushReaction::PushPull
        );
        assert_eq!(
            block(blocks::OAK_LEAVES).push_reaction,
            PushReaction::Popped
        );
        assert_eq!(block(blocks::WATER).push_reaction, PushReaction::Popped);
        assert_eq!(block(blocks::STONE).push_reaction, PushReaction::PushPull);

        assert!(block(blocks::BEDROCK).unbreakable);
        assert!(block(blocks::MOVING_PISTON).unbreakable);
        assert!(!block(blocks::PISTON).unbreakable);
        assert!(!block(blocks::OBSIDIAN).unbreakable);
    }

    #[test]
    fn path_types_match_the_well_known_blocks() {
        assert_eq!(path_type_of_state(blocks::AIR), Some(PathType::Open));
        assert_eq!(path_type_of_state(blocks::STONE), Some(PathType::Blocked));
        assert_eq!(path_type_of_state(blocks::WATER), Some(PathType::Water));
        assert_eq!(path_type_of_state(blocks::LAVA), Some(PathType::Lava));
        assert_eq!(path_type_of_state(blocks::CACTUS), Some(PathType::Damaging));
        assert_eq!(
            neighbor_path_type_of_state(blocks::CACTUS),
            Some(PathType::DamagingInNeighbor)
        );
        assert_eq!(
            neighbor_path_type_of_state(blocks::WATER),
            Some(PathType::WaterBorder)
        );
        // 潜影盒的形状跟着方块实体走，表里不能预算。
        assert_eq!(path_type_of_state(blocks::SHULKER_BOX), None);
        assert_eq!(neighbor_path_type_of_state(blocks::SHULKER_BOX), None);
        // 未知状态只返回 None，不 panic。
        assert_eq!(path_type_of_state(blocks::TOTAL_STATES), None);
        assert_eq!(neighbor_path_type_of_state(u32::MAX), None);
        for (index, value) in PathType::ALL.iter().enumerate() {
            assert_eq!(*value as u8 as usize, index);
            assert_eq!(PathType::by_name(value.name()), Some(*value));
        }
        assert_eq!(PathType::by_name("NOT_A_PATH_TYPE"), None);
    }

    #[test]
    fn state_ids_are_contiguous_and_increase_with_the_block_id() {
        assert_eq!(blocks::BLOCKS[0].first_state, 0);
        for pair in blocks::BLOCKS.windows(2) {
            assert!(pair[0].first_state < pair[1].first_state);
            assert!((pair[0].first_state..pair[1].first_state).contains(&pair[0].default_state));
        }
    }

    #[test]
    fn finds_the_block_at_both_ends_of_its_states() {
        for pair in blocks::BLOCKS.windows(2) {
            assert_eq!(block_of_state(pair[0].first_state), Some(&pair[0]));
            assert_eq!(block_of_state(pair[0].default_state), Some(&pair[0]));
            assert_eq!(block_of_state(pair[1].first_state - 1), Some(&pair[0]));
        }
    }

    #[test]
    fn state_outside_the_table_has_no_block() {
        assert_eq!(
            block_of_state(blocks::TOTAL_STATES - 1),
            blocks::BLOCKS.last()
        );
        assert_eq!(block_of_state(blocks::TOTAL_STATES), None);
        assert_eq!(block_of_state(u32::MAX), None);
    }

    #[test]
    fn every_block_has_a_class_and_its_properties() {
        assert_eq!(block(1).class, BlockClass::Block);
        let slab = block_of_state(blocks::OAK_SLAB).expect("橡木台阶是官方方块");
        assert_eq!(slab.class, BlockClass::SlabBlock);
        let names: Vec<_> = slab
            .properties
            .iter()
            .map(|property| property.name)
            .collect();
        assert_eq!(names, ["type", "waterlogged"]);
        assert_eq!(slab.properties[0].values, ["top", "bottom", "double"]);
        assert_eq!(slab.properties[1].values, ["true", "false"]);
    }

    #[test]
    fn state_count_is_the_product_of_the_properties() {
        for (id, block) in blocks::BLOCKS.iter().enumerate() {
            let product: usize = block
                .properties
                .iter()
                .map(|property| property.values.len())
                .product();
            assert_eq!(state_count(id) as usize, product, "{}", block.name);
        }
    }

    #[test]
    fn ancestors_cover_interfaces_and_parent_classes() {
        let ancestors = BlockClass::PoweredRailBlock.ancestors();
        assert!(ancestors.contains(&BlockAncestor::BaseRailBlock));
        assert!(ancestors.contains(&BlockAncestor::SimpleWaterloggedBlock));
        assert!(
            BlockClass::CommandBlock
                .ancestors()
                .contains(&BlockAncestor::GameMasterBlock)
        );
        assert!(BlockClass::Block.ancestors().is_empty());
    }

    #[test]
    fn facts_describe_the_well_known_blocks() {
        let stone = state_facts(blocks::STONE);
        assert_eq!(stone & facts::STURDY_MASK, facts::STURDY_MASK);
        assert_eq!(stone & facts::AIR, 0);
        assert_ne!(stone & facts::SOLID, 0);
        assert_ne!(stone & facts::SOLID_RENDER, 0);
        assert_ne!(stone & facts::REDSTONE_CONDUCTOR, 0);
        assert_ne!(stone & facts::COLLISION_FULL_BLOCK, 0);
        assert_ne!(stone & facts::CAN_OCCLUDE, 0);

        let air = state_facts(blocks::AIR);
        assert_ne!(air & facts::AIR, 0);
        assert_ne!(air & facts::REPLACEABLE, 0);
        assert_eq!(air & facts::STURDY_MASK, 0);

        assert_ne!(state_facts(blocks::WATER) & facts::LIQUID, 0);
        assert_ne!(state_facts(blocks::LEVER) & facts::SIGNAL_SOURCE, 0);
        assert_ne!(state_facts(blocks::COMPARATOR) & facts::SIGNAL_SOURCE, 0);
        assert_ne!(state_facts(blocks::COMPOSTER) & facts::ANALOG_OUTPUT, 0);

        // `MapColor.id` 按状态从官方导出（含自定义状态色函数，如橡木原木按轴向切换木色/树皮色）。
        assert_eq!(state_map_color(blocks::AIR), 0); // NONE
        assert_eq!(state_map_color(blocks::GRASS_BLOCK), 1); // GRASS
        assert_eq!(state_map_color(blocks::SAND), 2); // SAND
        assert_eq!(state_map_color(blocks::STONE), 11); // STONE
        assert_eq!(state_map_color(blocks::WATER), 12); // WATER
        assert_eq!(state_map_color(blocks::OAK_LOG), 13); // axis=y -> WOOD
        assert_eq!(state_map_color(blocks::OAK_LOG - 1), 34); // axis=x -> PODZOL
        assert_eq!(state_map_color(blocks::DEEPSLATE), 59); // DEEPSLATE
    }

    #[test]
    fn fluid_table_follows_the_official_states() {
        assert_eq!(state_fluid(blocks::STONE).fluid, registries::fluid::EMPTY);
        let water = state_fluid(blocks::WATER);
        assert_eq!(water.fluid, registries::fluid::WATER);
        assert!(water.source);
        assert_eq!(water.amount, 8);
        assert_eq!(water.legacy_block, blocks::WATER);
        // 含水方块被破坏后留下的就是这个状态。
        assert_eq!(state_fluid(blocks::SEAGRASS).legacy_block, blocks::WATER);
    }

    #[test]
    fn light_dampening_comes_from_the_official_state() {
        assert_eq!(light_dampening(blocks::STONE), 15);
        assert_eq!(light_dampening(blocks::AIR), 0);
        assert_eq!(light_dampening(blocks::WATER), 1);
    }

    /// 切开过的形状只有长活塞头的碰撞形状（和讲台的选中框）：原样盒子更少、并集相同，
    /// 其余状态的原样盒子就是碰撞形状本身。
    ///
    /// Only long piston heads (and lectern outlines) were cut: the plain boxes are
    /// fewer with the same union, and every other state's plain boxes are its
    /// collision shape.
    #[test]
    fn merged_shapes_keep_the_union_of_the_cut_boxes() {
        let volume = |boxes: &[Aabb]| -> f64 {
            boxes
                .iter()
                .map(|b| (b.max_x - b.min_x) * (b.max_y - b.min_y) * (b.max_z - b.min_z))
                .sum()
        };
        let bounds = |boxes: &[Aabb]| -> [f64; 6] {
            boxes.iter().fold(
                [f64::MAX, f64::MAX, f64::MAX, f64::MIN, f64::MIN, f64::MIN],
                |[a, b, c, d, e, f], x| {
                    [
                        a.min(x.min_x),
                        b.min(x.min_y),
                        c.min(x.min_z),
                        d.max(x.max_x),
                        e.max(x.max_y),
                        f.max(x.max_z),
                    ]
                },
            )
        };
        assert!(
            shapes::MERGED_SHAPES
                .windows(2)
                .all(|pair| pair[0].0 < pair[1].0)
        );
        for &(index, merged) in shapes::MERGED_SHAPES {
            let cut = shapes::SHAPES[usize::from(index)];
            assert!(merged.len() < cut.len(), "第 {index} 个形状");
            assert!(
                (volume(merged) - volume(cut)).abs() < 1e-9,
                "第 {index} 个形状"
            );
            assert_eq!(bounds(merged), bounds(cut), "第 {index} 个形状");
        }
        let long_head = (0..blocks::TOTAL_STATES)
            .filter(|&id| {
                block_of_state(id).is_some_and(|block| block.class == BlockClass::PistonHeadBlock)
            })
            .any(|id| collision_aabbs(id).len() < collision_shape(id).len());
        assert!(long_head, "长活塞头有原样盒子");
        assert_eq!(
            collision_aabbs(blocks::STONE),
            collision_shape(blocks::STONE)
        );
    }

    #[test]
    fn shape_tables_map_every_state() {
        assert_eq!(shapes::SHAPES[0], &[]);
        assert_eq!(
            shapes::SHAPES[1],
            &[Aabb::new(0.0, 0.0, 0.0, 1.0, 1.0, 1.0)]
        );
        assert!(collision_shape(blocks::AIR).is_empty());
        assert_eq!(collision_shape(blocks::STONE), shapes::SHAPES[1]);
        assert_eq!(
            outline_shape(blocks::OAK_SLAB),
            &[Aabb::new(0.0, 0.0, 0.0, 1.0, 0.5, 1.0)]
        );
        // 普通上下文里站得住的脚手架，放置时不挡路。
        assert!(!collision_shape(blocks::SCAFFOLDING).is_empty());
        assert!(placement_collision_shape(blocks::SCAFFOLDING).is_empty());
        assert_eq!(
            placement_collision_shape(blocks::STONE),
            collision_shape(blocks::STONE)
        );
    }

    #[test]
    fn offset_shapes_are_stored_before_the_offset() {
        let bamboo = block_of_state(blocks::BAMBOO).expect("竹子是官方方块");
        let offset = bamboo.offset.expect("竹子有渲染偏移");
        assert!(offset.moves_shape);
        assert_eq!(offset.max_horizontal, 0.25);
        assert_eq!(
            collision_shape(blocks::BAMBOO),
            &[Aabb::new(0.40625, 0.0, 0.40625, 0.59375, 1.0, 0.59375)]
        );
        // 高草的偏移只影响渲染。
        let grass = block_of_state(blocks::TALL_GRASS).expect("高草是官方方块");
        assert!(!grass.offset.expect("高草有渲染偏移").moves_shape);
    }

    #[test]
    fn constructor_parameters_are_readable_by_name() {
        let door = block_of_state(blocks::IRON_DOOR).expect("铁门是官方方块");
        assert_eq!(
            door.field("type.canOpenByHand"),
            Some(FieldValue::Bool(false))
        );
        assert_eq!(door.field("no_such_field"), None);

        let coral = block_of_state(blocks::TUBE_CORAL_BLOCK).expect("珊瑚块是官方方块");
        let dead = block_of_state(blocks::DEAD_TUBE_CORAL_BLOCK).expect("死珊瑚块是官方方块");
        let Some(FieldValue::Block(id)) = coral.field("deadBlock") else {
            panic!("珊瑚块要有 deadBlock");
        };
        assert_eq!(block(id), dead);

        let kelp = block_of_state(blocks::KELP).expect("海带是官方方块");
        let plant = block_of_state(blocks::KELP_PLANT).expect("海带茎是官方方块");
        let Some(FieldValue::Block(body)) = kelp.field("getBodyBlock()") else {
            panic!("海带头要有 getBodyBlock");
        };
        assert_eq!(block(body), plant);

        let stem = block_of_state(blocks::PUMPKIN_STEM).expect("南瓜茎是官方方块");
        assert_eq!(
            stem.field("fruitSupportBlocks"),
            Some(FieldValue::Tag(
                tags::block_tags::SUPPORTS_PUMPKIN_STEM_FRUIT
            ))
        );
    }

    #[test]
    fn block_maps_hold_the_official_pairs() {
        let id_of = |state| block_id_of_state(state).expect("官方状态") as i32;
        assert!(block_maps::FLOWER_POTS.contains(&(id_of(blocks::AIR), id_of(blocks::FLOWER_POT))));
        assert!(
            block_maps::FLOWER_POTS.contains(&(id_of(blocks::POPPY), id_of(blocks::POTTED_POPPY)))
        );
        assert!(
            block_maps::CANDLE_CAKES.contains(&(id_of(blocks::CANDLE), id_of(blocks::CANDLE_CAKE)))
        );
        assert!(
            block_maps::WEATHERING
                .contains(&(id_of(blocks::COPPER_BLOCK), id_of(blocks::EXPOSED_COPPER)))
        );
        assert!(block_maps::WAXABLES.contains(&(
            id_of(blocks::COPPER_BLOCK),
            id_of(blocks::WAXED_COPPER_BLOCK)
        )));
        assert!(
            block_maps::FIRE_ODDS
                .iter()
                .any(|&(id, ignite, _)| id == id_of(blocks::OAK_PLANKS) && ignite > 0)
        );
    }

    #[test]
    fn wall_items_know_their_wall_block() {
        let torch = item(items::TORCH);
        assert_eq!(torch.kind, ItemKind::StandingAndWall);
        let wall = torch.wall_block.expect("火把有挂墙变体");
        assert_eq!(block(wall).default_state, blocks::WALL_TORCH);
        assert_eq!(torch.attachment, Some(0));
        assert_eq!(item(items::OAK_HANGING_SIGN).attachment, Some(1));
        assert_eq!(item(items::STONE).wall_block, None);
    }

    #[test]
    fn item_components_are_summarised() {
        assert!(item(items::SWEET_BERRIES).consumable);
        assert!(item(items::SWEET_BERRIES).compostable.is_some());
        assert!(!item(items::STONE).consumable);
        assert!(item(items::MUSIC_DISC_CAT).jukebox_playable);
    }

    #[test]
    fn tag_constants_point_at_their_group() {
        let group = &tags::TAG_GROUPS[tags::block_tags::GROUP];
        assert_eq!(group.registry, "minecraft:block");
        let tag = tags::block_tags::REPLACEABLE;
        assert_eq!(group.tags[tag.index].name, tag.name);
        assert_eq!(
            block_tag(tag.name).as_deref(),
            Some(group.tags[tag.index].ids)
        );

        let items = &tags::TAG_GROUPS[tags::item_tags::GROUP];
        assert_eq!(
            items.tags[tags::item_tags::CANDLES.index].name,
            "minecraft:candles"
        );

        let fluids = &tags::TAG_GROUPS[tags::fluid_tags::GROUP];
        assert_eq!(
            fluids.tags[tags::fluid_tags::WATER.index].name,
            "minecraft:water"
        );
    }

    #[test]
    fn item_tags_resolve_by_name() {
        let swords = item_tag("minecraft:swords").expect("swords 是物品标签");
        assert!(!swords.is_empty());
        assert_eq!(
            &swords[..],
            tags::TAG_GROUPS[tags::item_tags::GROUP]
                .tags
                .iter()
                .find(|tag| tag.name == "minecraft:swords")
                .expect("swords 在物品标签组里")
                .ids
        );
        assert!(item_tag("minecraft:no_such_tag").is_none());
    }

    #[test]
    fn builtin_registry_ids_match_the_official_report() {
        assert_eq!(registries::entity_type::PLAYER, 159);
        assert_eq!(registries::attribute::BLOCK_INTERACTION_RANGE, 8);
        assert_eq!(registries::attribute::ENTITY_INTERACTION_RANGE, 13);
        assert_eq!(registries::block_entity_type::CHEST, 1);
        assert_eq!(registries::block_entity_type::TOTAL, 49);
    }

    #[test]
    fn registry_names_resolve_both_ways_for_saved_data() {
        use registries::{block_entity_type as entities, fluid};

        assert_eq!(entities::by_name("minecraft:chest"), Some(entities::CHEST));
        assert_eq!(entities::by_name("minecraft:sign"), Some(entities::SIGN));
        assert_eq!(entities::by_name("minecraft:not_a_thing"), None);
        assert_eq!(entities::name_of(entities::SIGN), Some("minecraft:sign"));
        assert_eq!(entities::name_of(-1), None);
        assert_eq!(entities::name_of(1000), None);

        assert_eq!(fluid::by_name("minecraft:water"), Some(fluid::WATER));
        assert_eq!(
            fluid::by_name("minecraft:flowing_lava"),
            Some(fluid::FLOWING_LAVA)
        );
        assert_eq!(fluid::by_name("minecraft:not_a_thing"), None);
        assert_eq!(fluid::name_of(fluid::EMPTY), Some("minecraft:empty"));
        assert_eq!(fluid::name_of(-1), None);
        assert_eq!(fluid::name_of(1000), None);

        for (id, name) in entities::NAMES.iter().enumerate() {
            assert_eq!(entities::name_of(id as i32), Some(*name));
            assert_eq!(entities::by_name(name), Some(id as i32));
        }
        for (id, name) in fluid::NAMES.iter().enumerate() {
            assert_eq!(fluid::name_of(id as i32), Some(*name));
            assert_eq!(fluid::by_name(name), Some(id as i32));
        }
    }

    #[test]
    fn chat_types_follow_the_synced_registry() {
        let synced = registries::SYNCED_REGISTRIES
            .iter()
            .find(|registry| registry.name == "minecraft:chat_type")
            .expect("chat_type 是同步注册表");

        assert_eq!(registries::chat_type::CHAT, 0);
        assert_eq!(synced.entries[0], "minecraft:chat");
        assert_eq!(registries::chat_type::TOTAL as usize, synced.entries.len());
    }

    #[test]
    fn replaceable_tag_holds_the_thirty_blocks_of_the_spec() {
        let ids = block_tag("minecraft:replaceable").expect("这个标签是官方的");
        let mut found: Vec<_> = ids.iter().map(|&id| short(block(id).name)).collect();
        found.sort_unstable();

        let mut expected = [
            "air",
            "cave_air",
            "void_air",
            "water",
            "lava",
            "bubble_column",
            "fire",
            "soul_fire",
            "light",
            "structure_void",
            "short_grass",
            "tall_grass",
            "fern",
            "large_fern",
            "dead_bush",
            "bush",
            "red_shrub",
            "short_dry_grass",
            "tall_dry_grass",
            "seagrass",
            "tall_seagrass",
            "snow",
            "vine",
            "glow_lichen",
            "resin_clump",
            "warped_roots",
            "crimson_roots",
            "nether_sprouts",
            "leaf_litter",
            "hanging_roots",
        ];
        expected.sort_unstable();
        assert_eq!(found, expected);
    }

    /// 21 种 POI 类型、票数、有效范围和 village 标签都由官方导出；`for_state`
    /// 和 `poi_type_id` 互为逆 lookup，每个匹配状态都落在状态总数以内。
    #[test]
    fn poi_types_match_the_official_registry() {
        assert_eq!(poi::POI_TYPES.len(), 21);
        assert_eq!(poi::STATE_POI_TYPE.len() as u32, blocks::TOTAL_STATES);
        let mut covered = 0;
        for (id, poi) in poi::POI_TYPES.iter().enumerate() {
            assert_eq!(
                poi::poi_type_id(poi.name),
                Some(id as u8),
                "{} 的名字查不回来",
                poi.name
            );
            for &state in poi.states {
                assert!(state < blocks::TOTAL_STATES);
                assert_eq!(poi::for_state(state), Some(id as u8));
                covered += 1;
            }
        }
        assert_eq!(covered, 496, "官方 26.3 的 POI 状态总数");
        let meeting = poi::poi_type_id("meeting").unwrap() as usize;
        assert_eq!(poi::POI_TYPES[meeting].max_tickets, 32);
        assert_eq!(poi::POI_TYPES[meeting].valid_range, 6);
        let home = poi::poi_type_id("home").unwrap() as usize;
        assert_eq!(
            poi::POI_TYPES[home].states.len(),
            128,
            "16 色床的 HEAD 半边"
        );
        assert!(poi::POI_TYPES.iter().filter(|p| p.village).count() == 15);
        assert_eq!(poi::for_state(blocks::STONE), None);
    }

    #[test]
    fn block_tag_only_looks_at_block_tags() {
        assert_eq!(block_tag("minecraft:no_such_tag"), None);
        // 这是物品标签，方块标签里没有同名的。
        assert_eq!(block_tag("minecraft:swords"), None);
    }

    /// `in_tag` 的位集索引和 `tags::TAG_GROUPS` 逐项一致，未知注册表 / 标签 / 负 ID 均返回假。
    ///
    /// The `in_tag` bitset index matches `tags::TAG_GROUPS` on every entry, and unknown
    /// registries, tags or negative ids return false.
    #[test]
    fn in_tag_matches_generated_tag_groups() {
        let fall = damage_type_id("minecraft:fall").expect("fall exists");
        let arrow = damage_type_id("minecraft:arrow").expect("arrow exists");
        assert!(in_tag("minecraft:damage_type", "minecraft:is_fall", fall));
        assert!(!in_tag("minecraft:damage_type", "minecraft:is_fall", arrow));
        assert!(!in_tag(
            "minecraft:damage_type",
            "minecraft:no_such_tag",
            fall
        ));
        assert!(!in_tag(
            "minecraft:no_such_registry",
            "minecraft:is_fall",
            fall
        ));
        assert!(!in_tag("minecraft:damage_type", "minecraft:is_fall", -1));
        assert!(!in_tag(
            "minecraft:damage_type",
            "minecraft:is_fall",
            i32::MAX
        ));
        assert_eq!(damage_type_id("minecraft:no_such_damage"), None);
    }
}
