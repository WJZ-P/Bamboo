//! 运行官方数据生成器和 `Extractor.java`，读回它们的输出。

use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde::Deserialize;

const BLOCK_REGISTRY: &str = "minecraft:block";
const ENTITY_TYPE_REGISTRY: &str = "minecraft:entity_type";
const ITEM_REGISTRY: &str = "minecraft:item";
/// 官方数据生成器的输出目录，相对于工作目录。
const GENERATED_DIR: &str = "generated";

/// 官方报告里一个连接状态的数据包：方向 → 包名 → ID。
pub type PacketReport = BTreeMap<String, BTreeMap<String, PacketEntry>>;

#[derive(Debug, Deserialize)]
pub struct PacketEntry {
    pub protocol_id: i32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Extracted {
    pub version: Version,
    pub known_packs: Vec<KnownPack>,
    pub enabled_features: Vec<String>,
    pub synced_registries: Vec<SyncedRegistry>,
    pub bootstrap_tags: Vec<TagGroup>,
    pub tags: Vec<TagGroup>,
    pub block_states: BlockStates,
    /// 按注册表 ID 排列的 21 种 POI 类型。旧的提取结果没有这一项。
    #[serde(default)]
    pub poi_types: Vec<PoiTypeFact>,
    pub blocks: Vec<Block>,
    pub items: Vec<ExtractedItem>,
    pub entity_types: Vec<EntityTypeFacts>,
    pub projectile_facts: ProjectileFacts,
    pub monster_facts: MonsterFacts,
    pub state_tables: StateTables,
    pub light_tables: LightTables,
    pub block_maps: BlockMaps,
    pub block_transformers: Vec<BlockTransformer>,
    /// 带 `minecraft:item_damage` 效果的附魔，按名字排序。
    pub item_damage_enchantments: Vec<ItemDamageEnchantment>,
    /// 带 `minecraft:damage_protection` / `damage_immunity` 效果的附魔，按名字排序。
    pub damage_enchantments: Vec<DamageEnchantment>,
    /// 带 `minecraft:post_attack` 效果的附魔，按名字排序。
    pub post_attack_enchantments: Vec<PostAttackEnchantment>,
    pub recipes: RecipesFile,
    pub heightmaps: Vec<HeightmapType>,
    /// `SlotRanges.SLOTS`：每个槽位范围名对应的槽位编号，顺序官方一致。
    /// 旧的提取结果没有这一项。
    #[serde(default)]
    pub slot_ranges: Vec<SlotRangeFact>,
    pub sound_tables: SoundTables,
    /// 数据包里的 `timeline` 原文：带命名空间的名字 → JSON。
    ///
    /// Raw `timeline` JSON from the data pack, keyed by namespaced id.
    #[serde(default)]
    pub timelines: BTreeMap<String, String>,
    /// 内置 `trade_set` 原文：带命名空间的名字 → JSON。
    #[serde(default)]
    pub trade_sets: BTreeMap<String, String>,
    /// 内置 `villager_trade` 原文：带命名空间的名字 → JSON。
    #[serde(default)]
    pub villager_trades: BTreeMap<String, String>,
    /// 内置 `tags/villager_trade` 原文：带命名空间的名字 → JSON。
    #[serde(default)]
    pub villager_trade_tags: BTreeMap<String, String>,
    /// 内置 `tags/worldgen/structure` 原文：`exploration_map` 的 destination 要展开它。
    /// 旧提取结果没有这一项。
    ///
    /// Raw `tags/worldgen/structure` JSON; `exploration_map` destinations expand
    /// through these tags. Old reports lack this field.
    #[serde(default)]
    pub structure_map_tags: BTreeMap<String, String>,
    /// 内置 `tags/**` 的全部原文：`命名空间:注册表目录/标签名` → JSON。旧提取结果没有这一项。
    ///
    /// Every raw built-in `tags/**` file, keyed `namespace:registry dir/tag name`. Old
    /// reports lack this field.
    #[serde(default)]
    pub tag_sources: BTreeMap<String, String>,
    /// 村民的注册表事实，见 `Extractor.java::villagerFacts`。旧提取结果没有这一项。
    #[serde(default)]
    pub villager_facts: VillagerFacts,
    /// 进度定义原文，按完整标识符排列。
    /// Raw advancement definitions keyed by namespaced identifier.
    pub advancements: BTreeMap<String, String>,
    /// 内置配方文件原文。
    /// Raw core recipe files.
    pub recipe_sources: BTreeMap<String, String>,
    /// 数据包里的战利品表原文：带命名空间的名字 → JSON。
    ///
    /// Loot table JSON from the data pack, keyed by namespaced id.
    pub loot_tables: BTreeMap<String, String>,
    /// `predicate` 注册表条目的原文。
    ///
    /// Raw JSON of `predicate` registry entries.
    pub loot_predicates: BTreeMap<String, String>,
    /// 核心包的物品修饰器定义。
    /// Item modifiers in the core pack.
    pub item_modifiers: BTreeMap<String, String>,
    /// 核心包的槽位来源定义。
    /// Slot sources in the core pack.
    pub slot_sources: BTreeMap<String, String>,
    /// `context_int_provider` 注册表条目的原文。
    ///
    /// Raw JSON of `context_int_provider` registry entries.
    pub context_int_providers: BTreeMap<String, String>,
    /// `context_float_provider` 注册表条目的原文。
    ///
    /// Raw JSON of `context_float_provider` registry entries.
    pub context_float_providers: BTreeMap<String, String>,
    /// 数据包里的附魔定义原文：带命名空间的名字 → JSON。
    ///
    /// Enchantment definition JSON, keyed by namespaced id.
    pub enchantments: BTreeMap<String, String>,
    /// 数据包里的烧炼配方原文，只有 `minecraft:smelting`。
    ///
    /// Smelting recipe JSON. Only `minecraft:smelting` is kept.
    pub smelting_recipes: BTreeMap<String, String>,
    /// `MobEffect.isInstantaneous()` 为真的效果。
    ///
    /// Effects for which `MobEffect.isInstantaneous()` is true.
    pub instant_mob_effects: Vec<String>,
    /// 属性名字 → 默认值，没有状态效果和附魔时的起点。
    pub attribute_defaults: BTreeMap<String, f64>,
    pub component_enums: ComponentEnums,
    /// 每个物品的默认组件，按 `DataComponentPatch.STREAM_CODEC` 编成十六进制。
    pub item_components: Vec<String>,
    /// `minecraft:jukebox_song`，按注册表 ID 排列。旧的提取结果没有这一项。
    #[serde(default)]
    pub jukebox_songs: Vec<ExtractedJukeboxSong>,
    /// `minecraft:instrument`，按注册表 ID 排列。旧的提取结果没有这一项。
    #[serde(default)]
    pub instruments: Vec<ExtractedInstrument>,
    /// 世界生成的数据：噪声参数、密度函数、维度设置和多噪声群系预设，原样是 JSON。
    pub worldgen: serde_json::Value,
    /// `Item.getCraftingRemainder()`，和物品注册表对齐。没有余料的是 `null`。
    pub crafting_remainders: Vec<Option<(i32, i32, String)>>,
    /// `BuiltInRegistries.GAME_RULE`，按注册表 ID。旧的提取结果没有这一项。
    #[serde(default)]
    pub game_rules: Vec<GameRuleFact>,
    /// 群系的气候设置，按注册表 ID。由单独的提取器写进 `biomes.json`。
    #[serde(default)]
    pub biomes: Vec<BiomeClimateFact>,
    /// 自然刷怪的数据：`MobCategory` 上限表和每个群系的 `MobSpawnSettings`。
    ///
    /// Natural-spawn data: the `MobCategory` caps and every biome's `MobSpawnSettings`.
    #[serde(default)]
    pub mob_spawns: MobSpawnFacts,
    /// 三个原版维度的事实表，主世界 → 下界 → 末地。旧提取结果没有这一项。
    ///
    /// The three vanilla dimensions, overworld, nether, end. Old reports lack this.
    #[serde(default)]
    pub dimensions: Vec<DimensionFact>,
}

/// 一个维度的事实：`DimensionType` 的字段、维度层的游戏性环境属性和生成器的海平面。
/// 浮点数是原始位。`dimension-types` 对拍的官方一侧输出同样的形状。
///
/// One dimension: `DimensionType` fields, the dimension layer of the gameplay
/// environment attributes and the generator's sea level. Floats are raw bits. The
/// official side of the `dimension-types` oracle prints the same shape.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DimensionFact {
    pub key: String,
    #[serde(rename = "type")]
    pub type_key: String,
    pub type_id: i32,
    pub has_fixed_time: bool,
    pub has_skylight: bool,
    pub has_ceiling: bool,
    pub has_ender_dragon_fight: bool,
    pub coordinate_scale: u64,
    pub min_y: i32,
    pub height: i32,
    pub logical_height: i32,
    pub infiniburn: String,
    pub ambient_light: u32,
    pub monster_spawn_light: LightTestFact,
    pub monster_spawn_block_light_limit: i32,
    pub skybox: String,
    pub cardinal_light: String,
    pub timelines: String,
    #[serde(default)]
    pub default_clock: Option<String>,
    pub sea_level: i32,
    pub attributes: DimensionAttributesFact,
}

/// `ConstantInt` 是 `{constant}`，`UniformInt` 是 `{min, max}`。
#[derive(Debug, Clone, Deserialize)]
pub struct LightTestFact {
    #[serde(default)]
    pub constant: Option<i32>,
    #[serde(default)]
    pub min: Option<i32>,
    #[serde(default)]
    pub max: Option<i32>,
}

/// 维度层的游戏性环境属性。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DimensionAttributesFact {
    pub bed_rule: BedRuleFact,
    pub straw_bed_rule: BedRuleFact,
    pub respawn_anchor_works: bool,
    pub water_evaporates: bool,
    pub fast_lava: bool,
    pub piglins_zombify: bool,
    pub can_start_raid: bool,
    pub snow_golem_melts: bool,
    pub nether_portal_spawns_piglin: bool,
    pub increased_fire_burnout: bool,
    pub sky_light_level: u32,
}

/// 官方 `BedRule`。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BedRuleFact {
    pub can_sleep: String,
    pub can_set_spawn: String,
    pub destroy_on_use: bool,
    pub destroy_on_leave: bool,
    #[serde(default)]
    pub error_message: Option<String>,
}

/// `MobCategory` 的上限表和每个群系的刷怪设置。
///
/// The `MobCategory` caps and per-biome spawn settings.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct MobSpawnFacts {
    /// 按官方 `MobCategory.values()` 的顺序。
    pub categories: Vec<MobCategoryFact>,
    /// 群系注册名 → 刷怪设置，按名字排序。
    pub biomes: BTreeMap<String, BiomeMobSpawnFact>,
}

/// 一个 `MobCategory` 的常量。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobCategoryFact {
    pub name: String,
    pub max: i32,
    pub friendly: bool,
    pub persistent: bool,
    pub despawn_distance: i32,
    pub no_despawn_distance: i32,
}

/// 一个群系的 `MobSpawnSettings`。
#[derive(Debug, Clone, Deserialize)]
pub struct BiomeMobSpawnFact {
    /// 只包含有刷怪条目的类别，按 `MobCategory.values()` 的顺序。
    pub categories: Vec<CategorySpawnsFact>,
    /// `getMobSpawnCost` 的表，按实体类型名排序。
    pub costs: Vec<MobSpawnCostFact>,
    /// `CREATURE_WORLD_GEN_SPAWN_PROBABILITY` 的 float 原始位（主世界维度层叠群系层）。
    ///
    /// Raw float bits of `CREATURE_WORLD_GEN_SPAWN_PROBABILITY` (overworld dimension
    /// layer, then the biome layer).
    #[serde(rename = "creatureSpawnProbability")]
    pub creature_spawn_probability: u32,
    /// `EnvironmentAttributes.SNOW_GOLEM_MELTS` 在这个群系的最终值。
    ///
    /// The resolved `SNOW_GOLEM_MELTS` value for this biome.
    #[serde(default, rename = "snowGolemMelt")]
    pub snow_golem_melt: bool,
}

/// 一个类别下的一张加权刷怪表。
#[derive(Debug, Clone, Deserialize)]
pub struct CategorySpawnsFact {
    pub category: String,
    pub entries: Vec<MobSpawnEntryFact>,
}

/// 加权表里的一项。
#[derive(Debug, Clone, Deserialize)]
pub struct MobSpawnEntryFact {
    #[serde(rename = "type")]
    pub entity_type: String,
    pub weight: i32,
    pub min: i32,
    pub max: i32,
}

/// 一个实体的刷怪代价。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobSpawnCostFact {
    #[serde(rename = "type")]
    pub entity_type: String,
    pub charge: f64,
    pub energy_budget: f64,
}

/// 一个群系的气候设置。字段和 `BiomeClimateExtractor.java` 的 JSON 对应。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BiomeClimateFact {
    pub id: usize,
    pub name: String,
    pub has_precipitation: bool,
    pub temperature: f32,
    pub frozen: bool,
}

/// 官方 `WorldGenSettings.CODEC` 编出的超平坦默认值（SNBT）。
#[derive(Debug, Clone, Deserialize)]
pub struct SavedWorldFact {
    #[serde(rename = "flat")]
    pub world_gen_settings: String,
}

/// 一条游戏规则。字段和 `Extractor.gameRules` 的 JSON 对应。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameRuleFact {
    pub name: String,
    pub identifier: String,
    pub category: String,
    /// `boolean` 或 `integer`，官方 `GameRuleType.getSerializedName`。
    pub kind: String,
    pub default_bool: Option<bool>,
    pub default_int: Option<i32>,
    pub min: Option<i32>,
    pub max: Option<i32>,
    /// `GameRule.isEnabled(FeatureFlags.DEFAULT_FLAGS)`。
    pub enabled: bool,
    #[serde(default)]
    pub features: Vec<String>,
}

/// `JukeboxSong`：长度（秒）和比较器输出。
#[derive(Debug, Deserialize)]
pub struct ExtractedJukeboxSong {
    pub length: f32,
    pub output: i32,
}

/// 一种乐器（山羊角）：`Instrument` 的声音、吹奏时长（秒）、范围和耐久消耗。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedInstrument {
    pub name: String,
    /// `sound_event` 的注册表 ID。
    pub sound: i32,
    pub use_duration: f32,
    pub range: f32,
    pub durability_damage: i32,
}

/// 按 ID 查表的枚举：连续的只有常量个数，稀疏的是整张 ID 表。
#[derive(Debug, Deserialize)]
pub struct ComponentEnums {
    /// 枚举名 → 常量个数。
    pub counts: BTreeMap<String, u32>,
    /// 枚举名 → 按声明顺序的 ID。
    pub sparse: BTreeMap<String, Vec<i32>>,
    /// 枚举名 → 序列化名字，下标和网络上的 ID 一致。没有存档 `Codec` 的瞬态枚举不在里面。
    pub names: BTreeMap<String, Vec<String>>,
}

/// 官方数据包的全部配方，`entries` 的顺序就是注册表的顺序。
#[derive(Debug, Deserialize)]
pub struct RecipesFile {
    /// 药水注册表的条目名，下标就是 ID。
    pub potions: Vec<String>,
    /// 默认物品栈带 `max_damage` 和 `damage` 的物品注册表 ID。修复物品配方要求这两样都在。
    /// 由 Rust 从物品组件报告里补上，官方 `Extractor` 不导出。
    #[serde(default)]
    pub damageable: Vec<i32>,
    /// 默认物品栈带 `dye` 组件的物品注册表 ID。染色类配方要求染料物品有这个组件。
    #[serde(default)]
    pub dyed: Vec<i32>,
    pub entries: Vec<ExtractedRecipe>,
}

#[derive(Debug, Deserialize)]
pub struct ExtractedRecipe {
    pub id: String,
    /// `RecipeSerializer` 的注册表键，比如 `minecraft:crafting_shaped`。
    #[serde(rename = "type")]
    pub serializer: String,
    /// 官方 `Recipe.group()`，配方书把同组的配方叠在一起。空串是不分组。
    pub group: String,
    /// 官方 `Recipe.recipeBookCategory()` 的注册表键，比如 `minecraft:crafting_misc`。
    pub category: String,
    /// 官方 `Recipe.showNotification()`：学会时右上角弹不弹提示。
    #[serde(rename = "showNotification")]
    pub show_notification: bool,
    #[serde(flatten)]
    pub kind: ExtractedRecipeKind,
}

/// `Extractor.java` 按官方的类分出来的配方。字段和那边的 JSON 一一对应。
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExtractedRecipeKind {
    Shaped {
        width: u8,
        height: u8,
        pattern: Vec<Option<ExtractedIngredient>>,
        result: ExtractedStack,
    },
    Shapeless {
        ingredients: Vec<ExtractedIngredient>,
        result: ExtractedStack,
    },
    Transmute {
        input: ExtractedIngredient,
        material: ExtractedIngredient,
        #[serde(rename = "minMaterial")]
        min_material: i32,
        #[serde(rename = "maxMaterial")]
        max_material: i32,
        #[serde(rename = "resultItem")]
        result_item: Option<i32>,
        #[serde(rename = "resultCount")]
        result_count: i32,
        #[serde(rename = "resultComponents")]
        result_components: String,
        #[serde(rename = "addMaterialCount")]
        add_material_count: bool,
    },
    Dye {
        target: ExtractedIngredient,
        dye: ExtractedIngredient,
        result: ExtractedStack,
    },
    Imbue {
        source: ExtractedIngredient,
        material: ExtractedIngredient,
        result: ExtractedStack,
    },
    /// 四种烹饪配方共用。`kind` 由 `Extractor.java` 写成 `smelting`、`blasting` 等。
    Smelting {
        ingredient: ExtractedIngredient,
        result: ExtractedStack,
        experience: f32,
        time: i32,
    },
    Blasting {
        ingredient: ExtractedIngredient,
        result: ExtractedStack,
        experience: f32,
        time: i32,
    },
    Smoking {
        ingredient: ExtractedIngredient,
        result: ExtractedStack,
        experience: f32,
        time: i32,
    },
    CampfireCooking {
        ingredient: ExtractedIngredient,
        result: ExtractedStack,
        experience: f32,
        time: i32,
    },
    Stonecutting {
        ingredient: ExtractedIngredient,
        result: ExtractedStack,
    },
    SmithingTransform {
        template: Option<ExtractedIngredient>,
        base: ExtractedIngredient,
        addition: Option<ExtractedIngredient>,
        result: ExtractedStack,
    },
    SmithingTrim {
        template: ExtractedIngredient,
        base: ExtractedIngredient,
        addition: ExtractedIngredient,
        /// `TrimPattern` 的注册表键。
        pattern: String,
    },
    Brewing {
        input: ExtractedPotionIngredient,
        reagent: ExtractedPotionIngredient,
        result: ExtractedStack,
    },
    FireworkRocket {
        shell: ExtractedIngredient,
        fuel: ExtractedIngredient,
        star: ExtractedIngredient,
        result: ExtractedStack,
    },
    FireworkStar {
        shapes: Vec<ExtractedShape>,
        trail: ExtractedIngredient,
        twinkle: ExtractedIngredient,
        fuel: ExtractedIngredient,
        dye: ExtractedIngredient,
        result: ExtractedStack,
    },
    FireworkStarFade {
        target: ExtractedIngredient,
        dye: ExtractedIngredient,
        result: ExtractedStack,
    },
    Mapextending {
        map: ExtractedIngredient,
        material: ExtractedIngredient,
        #[serde(rename = "resultItem")]
        result_item: Option<i32>,
        #[serde(rename = "resultCount")]
        result_count: i32,
        #[serde(rename = "resultComponents")]
        result_components: String,
    },
    BannerDuplicate {
        banner: ExtractedIngredient,
        result: ExtractedStack,
    },
    BookCloning {
        source: ExtractedIngredient,
        material: ExtractedIngredient,
        #[serde(rename = "minGeneration")]
        min_generation: i32,
        #[serde(rename = "maxGeneration")]
        max_generation: i32,
        result: ExtractedStack,
    },
    ShieldDecoration {
        banner: ExtractedIngredient,
        target: ExtractedIngredient,
        result: ExtractedStack,
    },
    RepairItem,
    DecoratedPot {
        back: ExtractedIngredient,
        left: ExtractedIngredient,
        right: ExtractedIngredient,
        front: ExtractedIngredient,
        result: ExtractedStack,
    },
}

/// 展开成物品 ID 的原料。`items` 升序、不重复。
#[derive(Debug, Deserialize)]
pub struct ExtractedIngredient {
    /// 原料本来是一个标签时才有。
    pub tag: Option<String>,
    pub items: Vec<i32>,
    /// 官方 `HolderSet` 自己的顺序：直接列出的按数据包里写的先后，标签按展开的先后。
    pub order: Vec<i32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedStack {
    pub item: i32,
    pub count: i32,
    /// 官方 `DataComponentPatch.STREAM_CODEC` 的字节，十六进制。
    pub components: String,
}

#[derive(Debug, Deserialize)]
pub struct ExtractedPotionIngredient {
    pub item: ExtractedIngredient,
    /// 药水注册表 ID。官方数据包只用了直接列出药水的写法。
    pub potions: Option<Vec<i32>>,
}

#[derive(Debug, Deserialize)]
pub struct ExtractedShape {
    /// `FireworkExplosion.Shape` 的序列化名，比如 `burst`。
    pub shape: String,
    pub ingredient: ExtractedIngredient,
}

/// 村民的注册表事实，由官方代码在 `Bootstrap` 之后直接求值导出。
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VillagerFacts {
    pub professions: Vec<VillagerProfessionFact>,
    pub by_biome: BTreeMap<String, String>,
    pub types: Vec<String>,
    pub poi_types: Vec<String>,
    pub gossips: Vec<GossipFact>,
    pub reputation_per_event: i32,
    pub reputation_per_everlasting: i32,
    pub reputation_per_trade: i32,
    pub villager_data_index: u8,
    pub villager_data_serializer: i32,
    pub finalized_index: u8,
    pub finalized_serializer: i32,
    pub unhappy_index: u8,
    pub unhappy_serializer: i32,
    pub zombie_villager_converting_index: u8,
    pub zombie_villager_data_index: u8,
    pub zombie_villager_finalized_index: u8,
    pub movement_speed: f64,
    pub width: f32,
    pub height: f32,
    pub eye_height: f32,
    pub baby_width: f32,
    pub baby_height: f32,
    pub baby_eye_height: f32,
    pub levels: VillagerLevelFacts,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VillagerProfessionFact {
    pub name: String,
    pub held_job_site: Vec<String>,
    pub acquirable_job_site: Vec<String>,
    pub requested_items: Vec<String>,
    pub secondary_poi: Vec<String>,
    pub trade_sets_by_level: BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GossipFact {
    pub name: String,
    pub weight: i32,
    pub max: i32,
    pub decay_per_day: i32,
    pub decay_per_transfer: i32,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VillagerLevelFacts {
    pub min: i32,
    pub max: i32,
    pub thresholds: Vec<i32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub name: String,
    pub protocol: i32,
    pub data_version: i32,
}

#[derive(Debug, Deserialize)]
pub struct KnownPack {
    pub namespace: String,
    pub id: String,
    pub version: String,
}

#[derive(Debug, Deserialize)]
pub struct SyncedRegistry {
    pub name: String,
    pub entries: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct TagGroup {
    pub registry: String,
    pub tags: Vec<Tag>,
}

#[derive(Debug, Deserialize)]
pub struct Tag {
    pub name: String,
    pub ids: Vec<i32>,
}

#[derive(Debug, Deserialize)]
pub struct BlockStates {
    pub total: u32,
    pub defaults: BTreeMap<String, u32>,
}

/// `PoiTypes.bootstrap` 注册的一种 POI 类型。
#[derive(Debug, Deserialize)]
pub struct PoiTypeFact {
    pub name: String,
    #[serde(rename = "maxTickets")]
    pub max_tickets: i32,
    #[serde(rename = "validRange")]
    pub valid_range: i32,
    /// 全部匹配方块状态的全局 ID；官方 `matchingStates()` 的迭代顺序不稳定，生成文件时按 ID 排序。
    ///
    /// Global IDs of all matching block states; `matchingStates()` order is unstable, so the
    /// generator sorts them by id.
    pub states: Vec<u32>,
}

/// 一个方块。列表里的位置就是它的注册表 ID。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Block {
    pub name: String,
    /// 全部状态的 ID，顺序和官方一致。
    pub states: Vec<u32>,
    pub default_state: u32,
    pub item: i32,
    pub has_collision: bool,
    pub has_fluid: bool,
    pub two_blocks: bool,
    /// 活塞推动时的反应，官方 `PushReaction` 名字的小写形式。
    pub push_reaction: String,
    /// 破坏速度是 -1：活塞推不动，也打不碎。
    pub unbreakable: bool,
    pub block_entity_type: Option<i32>,
    /// 官方的类名，比如 `SlabBlock`。
    pub class: String,
    /// 这个类、它的父类和方块包里的接口。
    pub ancestors: Vec<String>,
    pub properties: Vec<Property>,
    pub fields: Vec<BlockField>,
    pub instrument: String,
    pub dynamic_shape: bool,
    /// `BlockBehaviour.getLootTable`，没有掉落表时是 `None`。
    pub loot_table: Option<String>,
    /// `Block.getSpeedFactor`。
    pub speed_factor: f32,
    /// `Block.getBounceRestitution`。
    pub bounce_restitution: f32,
    /// `Block.getExplosionResistance`。
    pub explosion_resistance: f32,
    pub offset: Option<BlockOffset>,
    /// 用桶取起这个方块时播的声音，`sound_event` 注册表 ID。
    #[serde(default)]
    pub pickup_sound: Option<i32>,
    /// `defaultDestroyTime`，也就是硬度。
    pub destroy_time: f32,
    pub requires_correct_tool_for_drops: bool,
}

/// 一个方块属性，顺序和取值都是官方 `StateDefinition` 里的。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
pub struct Property {
    pub name: String,
    pub values: Vec<String>,
    #[serde(flatten)]
    pub kind: PropertyKind,
}

/// 属性的官方类，以及属性值 `compareTo` 用的顺序。字段含义见
/// [`mc_bamboo_data::PropertyKind`]。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PropertyKind {
    /// `IntegerProperty`，取值是 `min..=max` 的连续整数。
    Integer { min: i32, max: i32 },
    /// `BooleanProperty`，取值列表是 `[true, false]`，比较时 `false < true`。
    Boolean,
    /// `EnumProperty`，和 `values` 一一对应的枚举常量声明序号。
    Enum { ordinals: Vec<u16> },
}

/// 类的一个构造参数或者只读方法的结果。方法名后面带括号。
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BlockField {
    pub name: String,
    pub value: FieldValue,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FieldValue {
    Bool(bool),
    Int(i32),
    Float(f32),
    Double(f64),
    Block(i32),
    State(u32),
    Item(i32),
    Direction(i32),
    Tag(String),
    Name(String),
}

/// 方块的渲染偏移，形状跟着它走的方块碰撞也和位置有关。
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockOffset {
    pub vertical: bool,
    pub max_horizontal: f32,
    pub max_vertical: f32,
    pub moves_shape: bool,
}

/// 每个状态一项的表和去重后的形状表。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateTables {
    pub facts: Vec<u64>,
    pub fluid: Vec<u8>,
    pub light_dampening: Vec<u8>,
    pub collision: Vec<u16>,
    pub outline: Vec<u16>,
    pub support: Vec<u16>,
    /// `placementContext` 下和普通碰撞不同的状态：状态 ID 和形状下标。
    pub placement_collision: Vec<(u32, u16)>,
    /// 形状跟着偏移走的状态在几个位置上的 `isFaceSturdy`：状态 ID、坐标和位。
    pub offset_sturdy_samples: Vec<(u32, i32, i32, i32, u32)>,
    pub fluid_states: Vec<FluidState>,
    /// 每个形状的盒子，一个盒子是 `min_x, min_y, min_z, max_x, max_y, max_z`。
    pub shapes: Vec<Vec<[f64; 6]>>,
    pub shape_faces: Vec<u16>,
    /// 在网格线 0 / 1 上切开过的形状：下标和官方 `toAabbs` 原样的盒子。
    ///
    /// Shapes cut at the 0 / 1 grid lines: index and the plain vanilla `toAabbs` boxes.
    pub merged_shapes: Vec<(u16, Vec<[f64; 6]>)>,
    /// 每个状态的四个 `rotate` 结果（`Rotation.ordinal()` 顺序），长度 = 状态数 × 4。
    ///
    /// Four `rotate` results per state, in `Rotation.ordinal()` order; length is states × 4.
    pub rotation: Vec<u32>,
    /// 每个状态的三个 `mirror` 结果（`Mirror.ordinal()` 顺序），长度 = 状态数 × 3。
    ///
    /// Three `mirror` results per state, in `Mirror.ordinal()` order; length is states × 3.
    pub mirror: Vec<u32>,
    /// 每个状态的 `WalkNodeEvaluator.getPathTypeFromState`，动态形状的状态是 `None`。
    ///
    /// Per-state `WalkNodeEvaluator.getPathTypeFromState`; `None` for dynamic shapes.
    pub path_types: Vec<Option<String>>,
    /// 每个状态作为 `checkNeighbourBlocks` 唯一邻居时的结果，动态形状的状态是 `None`。
    ///
    /// Result when each state is the only neighbour in `checkNeighbourBlocks`;
    /// `None` for dynamic shapes.
    pub neighbor_path_types: Vec<Option<String>>,
    /// 空碰撞上下文和放置上下文的形状是否相同，不同则不能预算碰撞形状快路径。
    ///
    /// Whether empty and placement collision contexts agree; disagreement
    /// disables the precomputed collision-shape fast path.
    pub collision_shapes_agree: Vec<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluidState {
    pub fluid: i32,
    pub source: bool,
    pub amount: u8,
    pub falling: bool,
    pub legacy_block: u32,
    /// `FluidState.getExplosionResistance`。
    pub explosion_resistance: f32,
}

/// 光照引擎要的表，`Extractor.java` 的 `LightTables`。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LightTables {
    /// 每个状态的 `getLightEmission`。
    pub emission: Vec<u8>,
    /// 每个状态在 `occlusion_faces` 里的下标。
    pub occlusion: Vec<u16>,
    /// 去重后的 6 个面的遮挡形状，按 `Direction` 的 ID 排列，第一项全是空形状。
    pub occlusion_faces: Vec<[u16; 6]>,
    /// 去重后的面形状个数。
    pub face_count: usize,
    /// 两两之间的 `faceShapeOccludes`，Java 的 `long` 是有符号的。
    pub face_occludes: Vec<i64>,
}

/// 音效表，`Extractor.java` 的 `SoundTables`。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SoundTables {
    /// 每个状态的 `getSoundType` 在 [`Self::types`] 里的下标。
    pub state_types: Vec<u16>,
    /// 去重后的 `SoundType`：音量、音高、破坏、踩踏、放置、击中、落地声音的注册表 ID。
    pub types: Vec<(f32, f32, i32, i32, i32, i32, i32)>,
    /// `sound_event` 注册表，下标就是网络上的 Holder ID。
    pub events: Vec<SoundEventRow>,
    /// `NoteBlockInstrument.values()`，按枚举序号排列。
    pub instruments: Vec<InstrumentRow>,
    /// `SoundSource` 的名字，按枚举序号排列。
    pub sources: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SoundEventRow {
    pub name: String,
    #[serde(default)]
    pub fixed_range: Option<f32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstrumentRow {
    pub name: String,
    pub sound: i32,
    pub tunable: bool,
    pub custom_sound: bool,
}

/// `Heightmap.Types` 的一种。区块包按 `id` 排列，`id` 也是网络上的键。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeightmapType {
    /// 官方的序列化名，比如 `MOTION_BLOCKING_NO_LEAVES`。
    pub name: String,
    pub id: i32,
    /// `sendToClient`：区块包带上这一种。
    pub send_to_client: bool,
    /// `keepAfterWorldgen`：区块里一直留着这一种。
    pub keep_after_worldgen: bool,
}

/// `SlotRanges.SLOTS` 的一项：范围名和它覆盖的全部槽位编号。
#[derive(Debug, Deserialize)]
pub struct SlotRangeFact {
    pub name: String,
    pub slots: Vec<i32>,
}

/// 官方写在静态表里的方块对应关系，都是方块注册表 ID。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockMaps {
    pub flower_pots: Vec<(i32, i32)>,
    pub candle_cakes: Vec<(i32, i32)>,
    pub weathering: Vec<(i32, i32)>,
    pub waxables: Vec<(i32, i32)>,
    /// 方块、`igniteOdds`、`burnOdds`。
    pub fire_odds: Vec<(i32, i32, i32)>,
    /// `ignitedByLava` 的方块 ID，升序。
    pub ignited_by_lava: Vec<i32>,
    /// 物品注册表 ID。
    pub campfire_inputs: Vec<i32>,
    /// 数据包 `context_int_provider/compostable` 下的提供器原文，键是名字。
    pub compost_layers: BTreeMap<String, serde_json::Value>,
}

/// 世界层注册表里的一个 `BlockTransformer`，只有改方块的部分。
#[derive(Debug, Deserialize)]
pub struct BlockTransformer {
    pub name: String,
    pub transforms: Vec<BlockTransform>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockTransform {
    pub provider: StateProvider,
    /// `Direction` 的 ID。
    pub disallowed_faces: Vec<i32>,
    pub update_from_neighbors: bool,
    /// `consumeOnUse`。可堆叠物品用完时是否减 1。
    pub consume_on_use: bool,
    /// `itemDamagePerUse`。不可堆叠时 `hurtAndBreak` 的点数。codec 缺省是 0，生成器导出加载后的值。
    pub item_damage_per_use: i32,

    /// `sound`：音效事件的注册表 ID，没配时官方给 `SoundEvents.EMPTY`，那边不导出。
    #[serde(default)]
    pub sound: Option<i32>,
    /// `particle`：`TransformParticle` 的等级事件 ID，`NONE` 是 0。
    #[serde(default)]
    pub particle: i32,
    /// `transform_type == COPPER_CHEST`：改完方块还要给大箱子的另一半发一次粒子。
    #[serde(default)]
    pub copper_chest: bool,
}

/// 一个附魔上的 `minecraft:item_damage` 效果。
#[derive(Debug, Deserialize)]
pub struct ItemDamageEnchantment {
    pub name: String,
    pub effects: Vec<ConditionalValueEffect>,
}

/// `ConditionalEffect`：效果，以及可选的战利品条件。
#[derive(Debug, Deserialize)]
pub struct ConditionalValueEffect {
    pub effect: ValueEffectJson,
    #[serde(default)]
    pub requirements: Option<LootConditionJson>,
}

/// `EnchantmentValueEffect` 的 codec。不认识的 `type` 让反序列化失败，生成器因此停下来。
#[derive(Debug, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum ValueEffectJson {
    #[serde(rename = "minecraft:add")]
    Add { value: LevelValueJson },
    #[serde(rename = "minecraft:all_of")]
    AllOf { effects: Vec<ValueEffectJson> },
    #[serde(rename = "minecraft:multiply")]
    Multiply { factor: LevelValueJson },
    #[serde(rename = "minecraft:remove_binomial")]
    RemoveBinomial { chance: LevelValueJson },
    #[serde(rename = "minecraft:exponential")]
    Exponential {
        base: LevelValueJson,
        exponent: LevelValueJson,
    },
    #[serde(rename = "minecraft:set")]
    Set { value: LevelValueJson },
}

/// `LevelBasedValue`。裸数字是 `Constant`，其余按 `type` 分派。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum LevelValueJson {
    Constant(f32),
    Typed(TypedLevelJson),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum TypedLevelJson {
    #[serde(rename = "minecraft:clamped")]
    Clamped {
        value: Box<LevelValueJson>,
        min: f32,
        max: f32,
    },
    #[serde(rename = "minecraft:constant")]
    Constant { value: f32 },
    #[serde(rename = "minecraft:exponent")]
    Exponent {
        base: Box<LevelValueJson>,
        power: Box<LevelValueJson>,
    },
    #[serde(rename = "minecraft:fraction")]
    Fraction {
        numerator: Box<LevelValueJson>,
        denominator: Box<LevelValueJson>,
    },
    #[serde(rename = "minecraft:levels_squared")]
    LevelsSquared { added: f32 },
    #[serde(rename = "minecraft:linear")]
    Linear {
        base: f32,
        per_level_above_first: f32,
    },
    #[serde(rename = "minecraft:lookup")]
    Lookup {
        values: Vec<f32>,
        fallback: Box<LevelValueJson>,
    },
}

/// 一个附魔上的 `minecraft:damage_protection` / `minecraft:damage_immunity` 效果和 `slots`。
///
/// One enchantment's `minecraft:damage_protection` / `minecraft:damage_immunity` effects and
/// its `slots`.
#[derive(Debug, Deserialize)]
pub struct DamageEnchantment {
    pub name: String,
    /// `EquipmentSlotGroup.getSerializedName()`。
    pub slots: Vec<String>,
    pub protection: Vec<DamageValueEffect>,
    pub immunity: Vec<DamageImmunityEffect>,
}

/// 一个附魔上的 `minecraft:post_attack` 效果和 `slots`。效果先按原样留着，生成器再按
/// `enchanted` 分开：被打者一侧的要能解释，攻击者一侧的只记类型名。
///
/// One enchantment's `minecraft:post_attack` effects and `slots`. The effects stay raw here;
/// the generator splits them by `enchanted`: victim-side ones must be interpretable, attacker-side
/// ones only keep their type names.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostAttackEnchantment {
    pub name: String,
    /// `EquipmentSlotGroup.getSerializedName()`。
    pub slots: Vec<String>,
    pub effects: Vec<PostAttackEffectJson>,
}

/// `TargetedConditionalEffect<EnchantmentEntityEffect>`。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostAttackEffectJson {
    /// `EnchantmentTarget` 的序列化名：`attacker` / `damaging_entity` / `victim`。
    pub enchanted: String,
    pub affected: String,
    pub effect: serde_json::Value,
    #[serde(default)]
    pub requirements: Option<serde_json::Value>,
}

/// `ConditionalEffect<EnchantmentValueEffect>`，条件是伤害来源谓词。
#[derive(Debug, Deserialize)]
pub struct DamageValueEffect {
    pub effect: ValueEffectJson,
    #[serde(default)]
    pub requirements: Option<DamageConditionJson>,
}

/// `ConditionalEffect<DamageImmunity>`：效果本身是空的单例，只校验它是空对象。
///
/// `ConditionalEffect<DamageImmunity>`: the effect is an empty singleton; it is only checked to
/// be an empty object.
#[derive(Debug, Deserialize)]
pub struct DamageImmunityEffect {
    #[serde(rename = "effect")]
    _effect: EmptyJson,
    #[serde(default)]
    pub requirements: Option<DamageConditionJson>,
}

/// 空对象；多出任何字段都让反序列化失败。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyJson {}

/// 伤害效果用到的战利品条件。别的条件类型会让反序列化失败，生成器因此停下来。
///
/// The loot conditions damage effects use. Any other type fails deserialisation, which stops
/// the generator.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum DamageConditionJson {
    #[serde(rename = "minecraft:all_of")]
    AllOf { terms: Vec<DamageConditionJson> },
    #[serde(rename = "minecraft:any_of")]
    AnyOf { terms: Vec<DamageConditionJson> },
    #[serde(rename = "minecraft:inverted")]
    Inverted { term: Box<DamageConditionJson> },
    #[serde(rename = "minecraft:damage_source_properties")]
    DamageSourceProperties {
        predicate: DamageSourcePredicateJson,
    },
}

/// `DamageSourcePredicate`。只认 `tags`：实体子谓词出现时拒绝，避免把没实现的比较当成通过。
///
/// `DamageSourcePredicate`. Only `tags` is understood; entity sub-predicates are rejected so
/// an unimplemented check never passes silently.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DamageSourcePredicateJson {
    #[serde(default)]
    pub tags: Vec<DamageTagPredicateJson>,
}

/// `TagPredicate<DamageType>`。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DamageTagPredicateJson {
    pub id: String,
    pub expected: bool,
}

/// `item_damage` 用到的战利品条件。别的条件类型会让反序列化失败。
#[derive(Debug, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum LootConditionJson {
    #[serde(rename = "minecraft:all_of")]
    AllOf { terms: Vec<LootConditionJson> },
    #[serde(rename = "minecraft:any_of")]
    AnyOf { terms: Vec<LootConditionJson> },
    #[serde(rename = "minecraft:inverted")]
    Inverted { term: Box<LootConditionJson> },
    #[serde(rename = "minecraft:match_tool")]
    MatchTool {
        #[serde(default)]
        predicate: Option<ItemPredicateJson>,
    },
}

/// `MatchTool` 的物品谓词。出现 `count` 或 `components` 时拒绝，避免把没实现的比较当成通过。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemPredicateJson {
    #[serde(default)]
    pub items: Option<serde_json::Value>,
}

/// `Extractor.java` 只导出这几种状态提供器，别的在那边就报错。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StateProvider {
    /// 状态 ID。
    Simple(u32),
    CopyProperties(Box<StateProvider>),
    RuleBased {
        rules: Vec<StateRule>,
        fallback: Option<Box<StateProvider>>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateRule {
    pub if_true: BlockPredicate,
    pub then: StateProvider,
}

/// `Extractor.java` 只导出这几种方块判定，别的在那边就报错。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BlockPredicate {
    /// 方块注册表 ID。
    MatchingBlocks {
        offset: [i32; 3],
        blocks: Vec<i32>,
    },
    MatchingBlockTag {
        offset: [i32; 3],
        tag: String,
    },
    AllOf(Vec<BlockPredicate>),
}

/// `Extractor.java` 导出的物品。物品组件在官方报告里，见 [`Item`]。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedItem {
    pub name: String,
    /// 官方的类名，比如 `BlockItem`。
    pub class: String,
    pub block: Option<i32>,
    pub wall_block: Option<i32>,
    pub attachment: Option<i32>,
    /// `SolidBucketItem.placeSound`，只有细雪桶有。
    /// `SolidBucketItem.placeSound`. Only the powder-snow bucket has one.
    #[serde(default)]
    pub place_sound: Option<i32>,
    /// `BucketItem.playEmptySound` 或 `MobBucketItem.emptySound`。
    /// `BucketItem.playEmptySound`, or `MobBucketItem.emptySound`.
    #[serde(default)]
    pub empty_sound: Option<i32>,
    /// 倒空时 `SoundSource` 的序号。生物桶是 `NEUTRAL`，其余桶是 `BLOCKS`。
    /// `SoundSource` ordinal when emptying. `NEUTRAL` for a mob bucket, `BLOCKS` otherwise.
    #[serde(default)]
    pub empty_source: Option<i32>,
    /// `MobBucketItem.type` 的注册表名，比如 `minecraft:salmon`。
    /// Registry name of `MobBucketItem.type`, for example `minecraft:salmon`.
    #[serde(default)]
    pub bucket_entity: Option<String>,
    pub overrides_can_destroy_block: bool,
}

/// 一个实体类型。列表里的位置就是它的注册表 ID。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntityTypeFacts {
    pub name: String,
    pub client_tracking_range: i32,
    /// -1 表示官方写的是 `Integer.MAX_VALUE`，也就是 `UpdateInterval.NEVER`。
    pub update_interval: i32,
    pub track_deltas: bool,
    /// `EntityDimensions.width`。
    pub width: f32,
    /// `EntityDimensions.height`。
    pub height: f32,
    /// `EntityDimensions.eyeHeight`：`EntityType.Builder.eyeHeight` 写了就是它，否则是
    /// `height * 0.85`。
    ///
    /// `EntityDimensions.eyeHeight`: the `EntityType.Builder.eyeHeight` value, or
    /// `height * 0.85` when the builder sets none.
    pub eye_height: f32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectileFacts {
    pub arrow_flags: u8,
    pub arrow_pierce: u8,
    pub arrow_in_ground: u8,
    pub arrow_color: u8,
    /// `ThrownTrident.ID_LOYALTY` 的元数据索引。
    ///
    /// The metadata index of `ThrownTrident.ID_LOYALTY`.
    pub trident_loyalty: u8,
    /// `ThrownTrident.ID_FOIL` 的元数据索引。
    ///
    /// The metadata index of `ThrownTrident.ID_FOIL`.
    pub trident_foil: u8,
    pub skeleton_eye_height: f32,
    pub rabbit_eye_height: f32,
    pub rabbit_baby_width: f32,
    pub rabbit_baby_height: f32,
    pub rabbit_baby_eye_height: f32,
    pub rabbit_variant: u8,
    pub rabbit_max_health: f64,
    pub rabbit_movement_speed: f64,
    pub rabbit_attack_damage: f64,
    pub fox_eye_height: f32,
    pub fox_baby_width: f32,
    pub fox_baby_height: f32,
    pub fox_baby_eye_height: f32,
    pub fox_trusted0: u8,
    pub fox_trusted1: u8,
    pub fox_type: u8,
    pub fox_flags: u8,
    pub fox_max_health: f64,
    pub fox_movement_speed: f64,
    pub fox_attack_damage: f64,
    pub fox_safe_fall_distance: f64,
    pub fox_follow_range: f64,
    pub wolf_eye_height: f32,
    pub wolf_baby_width: f32,
    pub wolf_baby_height: f32,
    pub wolf_baby_eye_height: f32,
    pub tame_flags: u8,
    pub tame_owner: u8,
    pub wolf_interested: u8,
    pub wolf_collar: u8,
    pub wolf_anger_end_time: u8,
    pub wolf_variant: u8,
    pub wolf_sound_variant: u8,
    pub wolf_max_health: f64,
    pub wolf_movement_speed: f64,
    pub wolf_attack_damage: f64,
    pub llama_eye_height: f32,
    pub mule_eye_height: f32,
    pub donkey_eye_height: f32,
    pub horse_eye_height: f32,
    /// `SkeletonHorse.createAttributes` 和幼年尺寸。
    pub skeleton_horse_max_health: f64,
    pub skeleton_horse_movement_speed: f64,
    pub skeleton_horse_baby_width: f32,
    pub skeleton_horse_baby_height: f32,
    pub skeleton_horse_baby_eye_height: f32,
    pub skeleton_horse_eye_height: f32,
    /// `ZombieHorse.createAttributes` 和幼年尺寸。
    pub zombie_horse_max_health: f64,
    pub zombie_horse_baby_width: f32,
    pub zombie_horse_baby_height: f32,
    pub zombie_horse_baby_eye_height: f32,
    pub zombie_horse_eye_height: f32,
    pub horse_flags: u8,
    pub horse_variant: u8,
    pub horse_chest: u8,
    pub llama_strength: u8,
    pub llama_variant: u8,
    pub pig_boost_time: u8,
    pub pig_variant: u8,
    pub pig_sound_variant: u8,
    pub pig_variant_serializer: i32,
    pub pig_sound_variant_serializer: i32,
    pub sheep_wool: u8,
    pub glow_squid_dark_ticks: u8,
    pub bat_flags: u8,
    pub phantom_size: u8,
    /// 守卫者 `DATA_ID_MOVING` / `DATA_ID_ATTACK_TARGET` 的元数据 index。
    ///
    /// The guardian's `DATA_ID_MOVING` / `DATA_ID_ATTACK_TARGET` metadata indices.
    pub guardian_moving: u8,
    pub guardian_attack_target: u8,
    /// `AbstractNautilus.DASH` 和 `ZombieNautilus.DATA_VARIANT_ID` 的元数据 index。
    ///
    /// The metadata indices of `AbstractNautilus.DASH` and
    /// `ZombieNautilus.DATA_VARIANT_ID`.
    pub nautilus_dash: u8,
    pub zombie_nautilus_variant: u8,
    pub zombie_nautilus_variant_serializer: i32,
    /// 蠹虫 / 末影螨的属性、眼高与寿命上限。
    ///
    /// Silverfish / endermite attributes, eye heights and the life cap.
    pub silverfish_max_health: f64,
    pub silverfish_movement_speed: f64,
    pub silverfish_attack_damage: f64,
    pub endermite_max_health: f64,
    pub endermite_movement_speed: f64,
    pub endermite_attack_damage: f64,
    pub endermite_max_life: i32,
    pub endermite_xp_reward: i32,
    pub fish_from_bucket: u8,
    pub salmon_variant: u8,
    pub tropical_fish_variant: u8,
    pub tropical_fish_common_variants: Vec<i32>,
    pub pufferfish_puff_state: u8,
    pub chicken_variant: u8,
    pub chicken_sound_variant: u8,
    pub chicken_variant_serializer: i32,
    pub chicken_sound_variant_serializer: i32,
    pub cube_mob_size: u8,
    /// 硫磺方块怪的 `MAX_FUSE` / `FROM_BUCKET` 元数据下标、眼高和生成盒倍率。
    pub sulfur_cube_max_fuse: u8,
    pub sulfur_cube_from_bucket: u8,
    pub sulfur_cube_eye_height: f32,
    pub sulfur_cube_spawn_dimensions_scale: f32,
    pub slime_eye_height: f32,
    /// `Armadillo.ARMADILLO_STATE` 的下标和序列化器、山羊的三个布尔元数据。
    ///
    /// The `Armadillo.ARMADILLO_STATE` index and serializer, and the goat's three booleans.
    pub armadillo_state: u8,
    pub armadillo_state_serializer: i32,
    pub goat_screaming: u8,
    pub goat_left_horn: u8,
    pub goat_right_horn: u8,
    /// `Frog.DATA_VARIANT_ID` 和 `DATA_TONGUE_TARGET_ID` 的下标和序列化器。
    ///
    /// The indices and serializers of `Frog.DATA_VARIANT_ID` and `DATA_TONGUE_TARGET_ID`.
    pub frog_variant: u8,
    pub frog_variant_serializer: i32,
    pub frog_tongue_target: u8,
    pub frog_tongue_target_serializer: i32,
    /// `MushroomCow.DATA_TYPE` 的元数据 index。
    ///
    /// The metadata index of `MushroomCow.DATA_TYPE`.
    pub mooshroom_type: u8,
    /// `Sniffer.DATA_STATE` / `DATA_DROP_SEED_AT_TICK` 的下标和序列化器。
    ///
    /// The indices and serializer of `Sniffer.DATA_STATE` and `DATA_DROP_SEED_AT_TICK`.
    pub sniffer_state: u8,
    pub sniffer_state_serializer: i32,
    pub sniffer_drop_seed_at_tick: u8,
    /// `CopperGolem.DATA_WEATHER_STATE` / `COPPER_GOLEM_STATE` 的下标和序列化器。
    ///
    /// The indices and serializers of the copper golem's two synched data fields.
    pub copper_golem_weather_state: u8,
    pub copper_golem_state: u8,
    pub copper_golem_weather_state_serializer: i32,
    pub copper_golem_state_serializer: i32,
    /// `PolarBear.DATA_STANDING_ID` 的元数据 index。
    ///
    /// The metadata index of `PolarBear.DATA_STANDING_ID`.
    pub polar_bear_standing: u8,
    /// 熊猫的六个元数据 index：计数器、基因和标志位。
    ///
    /// The six panda metadata indices: the counters, the genes and the flags byte.
    pub panda_unhappy: u8,
    pub panda_sneeze: u8,
    pub panda_eat: u8,
    pub panda_main_gene: u8,
    pub panda_hidden_gene: u8,
    pub panda_flags: u8,
    /// `Ocelot.DATA_TRUSTING` 的元数据 index。
    ///
    /// The metadata index of `Ocelot.DATA_TRUSTING`.
    pub ocelot_trusting: u8,
    /// 两种傀儡的元数据 index、属性、眼高和裂纹阈值。
    ///
    /// Golem metadata indices, attributes, eye heights and crackiness thresholds.
    pub iron_golem_flags: u8,
    pub snow_golem_pumpkin: u8,
    pub iron_golem_eye_height: f32,
    pub snow_golem_eye_height: f32,
    pub iron_golem_max_health: f64,
    pub iron_golem_movement_speed: f64,
    pub iron_golem_knockback_resistance: f64,
    pub iron_golem_attack_damage: f64,
    pub iron_golem_step_height: f64,
    pub snow_golem_max_health: f64,
    pub snow_golem_movement_speed: f64,
    pub golem_crackiness_low: f32,
    pub golem_crackiness_medium: f32,
    pub golem_crackiness_high: f32,
    /// `Cat` 五个元数据访问器 index。
    ///
    /// The five metadata accessor indices of `Cat`.
    pub cat_variant: u8,
    pub cat_is_lying: u8,
    pub cat_relax_state_one: u8,
    pub cat_collar: u8,
    pub cat_sound_variant: u8,
    /// `Parrot.DATA_VARIANT_ID` 的元数据 index（INT 序列化器）。
    ///
    /// The metadata index of `Parrot.DATA_VARIANT_ID` (INT serializer).
    pub parrot_variant: u8,
    /// 蜜蜂的两个元数据 index 和属性。
    ///
    /// The bee's two metadata indices and its attributes.
    #[serde(default)]
    pub bee_flags: u8,
    #[serde(default)]
    pub bee_anger_end_time: u8,
    #[serde(default)]
    pub bee_max_health: f64,
    #[serde(default)]
    pub bee_flying_speed: f64,
    #[serde(default)]
    pub bee_movement_speed: f64,
    #[serde(default)]
    pub bee_attack_damage: f64,
    #[serde(default)]
    pub bee_eye_height: f32,
    #[serde(default)]
    pub bee_ticks_per_flap: i32,
    #[serde(default)]
    pub bee_flap_degrees_per_tick: f32,
    #[serde(default)]
    pub bee_anger_min_seconds: i32,
    #[serde(default)]
    pub bee_anger_max_seconds: i32,
    /// 蜂巢方块实体的常数。
    ///
    /// Beehive block entity constants.
    #[serde(default)]
    pub beehive_max_occupants: i32,
    #[serde(default)]
    pub beehive_min_ticks_nectarless: i32,
    #[serde(default)]
    pub beehive_min_ticks_nectar: i32,
    #[serde(default)]
    pub beehive_reenter_ticks: i32,
    /// `Parrot.MOB_SOUND_MAP` 的条目数，`getAmbient` 模仿叫声时 `nextInt` 的上界。
    ///
    /// The size of `Parrot.MOB_SOUND_MAP`, the `nextInt` bound when imitating a sound.
    pub parrot_sound_map_size: i32,
    /// 带 `SuspiciousEffectHolder` 的物品：(物品 ID, [(效果 ID, 刻数)])。
    ///
    /// Items with a `SuspiciousEffectHolder`: (item id, [(effect id, ticks)]).
    pub stew_flowers: Vec<(i32, Vec<[i32; 2]>)>,
    pub turtle_has_egg: u8,
    pub turtle_laying_egg: u8,
    #[serde(default)]
    pub dolphin_got_fish: u8,
    #[serde(default)]
    pub dolphin_moistness: u8,
    #[serde(default)]
    pub axolotl_variant: u8,
    #[serde(default)]
    pub axolotl_playing_dead: u8,
    #[serde(default)]
    pub axolotl_from_bucket: u8,
    /// 药水注册表每条药水的效果：(效果 ID、刻数、等级)，下标是药水 ID。
    ///
    /// Effects of each potion: (effect id, ticks, amplifier), indexed by potion id.
    pub potion_effects: Vec<Vec<[i32; 3]>>,
    pub effect_colors: Vec<i32>,
}

/// 敌对生物的元数据 index 和眼高；键就是生成的常量名。
///
/// Hostile-mob metadata indices and eye heights, keyed by constant name.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonsterFacts {
    pub data_ids: BTreeMap<String, u8>,
    pub eye_heights: BTreeMap<String, f32>,
}

/// 一个物品。列表里的位置就是它的注册表 ID。
pub struct Item {
    pub name: String,
    pub class: String,
    pub block: Option<i32>,
    pub wall_block: Option<i32>,
    pub attachment: Option<i32>,
    pub max_stack_size: i32,
    /// `max_damage` 组件，没有这个组件时物品不能受损。
    pub max_damage: Option<i32>,
    /// `enchantable` 组件的 `value`，附魔台的等级计算要用。
    pub enchantable: Option<i32>,
    pub can_destroy_blocks_in_creative: bool,
    pub consumable: bool,
    /// `compostable` 组件的 `layers`。
    pub compostable: Option<CompostLayers>,
    pub jukebox_playable: bool,
    /// `jukebox_playable` 组件指向的 `jukebox_song` 注册表条目。
    pub jukebox_song: Option<String>,
    /// `block_transformer` 组件指向的注册表条目。
    pub block_transformer: Option<String>,
    pub blocks_attacks: bool,
    /// `SolidBucketItem.placeSound`，放下时播放的声音。
    /// `SolidBucketItem.placeSound`, played when the bucket places its block.
    pub place_sound: Option<i32>,
    /// 倒空时的音效。只有 `BucketItem`（含生物桶）有。
    /// Sound played when the bucket empties. Only `BucketItem`, including mob buckets.
    pub empty_sound: Option<i32>,
    /// 倒空时 `SoundSource` 的序号。
    /// `SoundSource` ordinal when the bucket empties.
    pub empty_source: Option<i32>,
    /// `MobBucketItem.type` 的注册表名。别的物品是 `None`。
    /// Registry name of `MobBucketItem.type`. `None` for every other item.
    pub bucket_entity: Option<String>,
}

/// `reports/minecraft/components/item` 里一个物品的报告，只取用到的组件。
#[derive(Debug, Deserialize)]
struct ItemReport {
    components: ItemComponents,
}

#[derive(Debug, Deserialize)]
struct ItemComponents {
    #[serde(rename = "minecraft:max_stack_size")]
    max_stack_size: i32,
    #[serde(rename = "minecraft:max_damage")]
    max_damage: Option<i32>,
    #[serde(rename = "minecraft:enchantable")]
    enchantable: Option<EnchantableComponent>,
    #[serde(rename = "minecraft:tool")]
    tool: Option<ToolComponent>,
    #[serde(rename = "minecraft:consumable")]
    consumable: Option<serde_json::Value>,
    #[serde(rename = "minecraft:compostable")]
    compostable: Option<CompostableComponent>,
    /// 报告里写歌典的名字。直接内联的写法读不了，生成会失败。
    #[serde(rename = "minecraft:jukebox_playable")]
    jukebox_playable: Option<String>,
    /// 报告里写注册表条目的名字。直接内联的写法读不了，生成会失败。
    #[serde(rename = "minecraft:block_transformer")]
    block_transformer: Option<String>,
    #[serde(rename = "minecraft:blocks_attacks")]
    blocks_attacks: Option<serde_json::Value>,
    /// 染色类配方要求染料物品带 `dye` 组件。
    #[serde(rename = "minecraft:dye")]
    dye: Option<serde_json::Value>,
}

/// 只取 `can_destroy_blocks_in_creative`：规则本身由协议 crate 从官方导出的组件字节里解。
/// 字段等于默认值时不写，所以缺省是 `true`。
#[derive(Debug, Deserialize)]
struct ToolComponent {
    can_destroy_blocks_in_creative: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct EnchantableComponent {
    value: i32,
}

#[derive(Debug, Deserialize)]
struct CompostableComponent {
    layers: serde_json::Value,
}

/// 往堆肥桶里放一个物品加几层。只认原版数据包用到的两种写法，别的写法生成失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompostLayers {
    /// 固定的层数，不取随机数。
    Constant(i32),
    /// 堆肥桶空着时加 `when_empty` 层，否则按权重抽一项：（层数，权重）。
    Weighted {
        when_empty: i32,
        distribution: Vec<(i32, i32)>,
    },
}

/// 整数提供器里堆肥用到的写法：内联常数、引用数据包条目、带 `type` 的对象。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum IntProvider {
    Constant(i32),
    Reference(String),
    Typed(TypedIntProvider),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum TypedIntProvider {
    #[serde(rename = "minecraft:constant")]
    Constant { value: i32 },
    #[serde(rename = "minecraft:number_dispatcher")]
    Dispatcher {
        cases: Vec<DispatcherCase>,
        default: Box<IntProvider>,
    },
    #[serde(rename = "minecraft:weighted_list")]
    WeightedList { distribution: Vec<WeightedEntry> },
}

#[derive(Debug, Deserialize)]
struct DispatcherCase {
    condition: serde_json::Value,
    value: IntProvider,
}

#[derive(Debug, Deserialize)]
struct WeightedEntry {
    data: IntProvider,
    weight: i32,
}

/// `compostable` 组件的 `layers` 解析成 [`CompostLayers`]。
fn compost_layers(
    layers: &serde_json::Value,
    providers: &BTreeMap<String, serde_json::Value>,
) -> Result<CompostLayers, String> {
    match resolve_int_provider(parse_int_provider(layers)?, providers)? {
        IntProvider::Typed(TypedIntProvider::Dispatcher { cases, default }) => {
            let [case] = <[DispatcherCase; 1]>::try_from(cases)
                .map_err(|_| format!("unsupported compostable layers: {layers}"))?;
            if !is_empty_composter(&case.condition) {
                return Err(format!("unsupported compostable condition: {layers}"));
            }
            let IntProvider::Typed(TypedIntProvider::WeightedList { distribution }) =
                resolve_int_provider(*default, providers)?
            else {
                return Err(format!("unsupported compostable default: {layers}"));
            };
            let distribution = distribution
                .into_iter()
                .map(|entry| Ok((constant_int(entry.data, providers)?, entry.weight)))
                .collect::<Result<_, String>>()?;
            Ok(CompostLayers::Weighted {
                when_empty: constant_int(case.value, providers)?,
                distribution,
            })
        }
        provider => Ok(CompostLayers::Constant(constant_int(provider, providers)?)),
    }
}

fn parse_int_provider(value: &serde_json::Value) -> Result<IntProvider, String> {
    IntProvider::deserialize(value).map_err(|error| format!("bad int provider {value}: {error}"))
}

/// 引用换成数据包里的条目，别的原样返回。
fn resolve_int_provider(
    provider: IntProvider,
    providers: &BTreeMap<String, serde_json::Value>,
) -> Result<IntProvider, String> {
    let IntProvider::Reference(name) = provider else {
        return Ok(provider);
    };
    let value = providers
        .get(&name)
        .ok_or_else(|| format!("unknown int provider {name}"))?;
    resolve_int_provider(parse_int_provider(value)?, providers)
}

fn constant_int(
    provider: IntProvider,
    providers: &BTreeMap<String, serde_json::Value>,
) -> Result<i32, String> {
    match resolve_int_provider(provider, providers)? {
        IntProvider::Constant(value) | IntProvider::Typed(TypedIntProvider::Constant { value }) => {
            Ok(value)
        }
        other => Err(format!("expected a constant int provider, got {other:?}")),
    }
}

/// 条件是“方块是 `level` 为 0 的堆肥桶”。
fn is_empty_composter(condition: &serde_json::Value) -> bool {
    *condition
        == serde_json::json!({
            "type": "minecraft:match_block",
            "blocks": "minecraft:composter",
            "state": { "level": "0" },
        })
}

/// `registries.json` 里的一个注册表：条目名 → ID。
#[derive(Debug, Deserialize)]
struct RegistryReport {
    entries: BTreeMap<String, RegistryEntry>,
}

#[derive(Debug, Deserialize)]
struct RegistryEntry {
    protocol_id: usize,
}

/// 生成代码需要的全部输入。
pub struct VersionData {
    pub version: Version,
    pub known_packs: Vec<KnownPack>,
    pub enabled_features: Vec<String>,
    pub synced_registries: Vec<SyncedRegistry>,
    pub bootstrap_tags: Vec<TagGroup>,
    pub tags: Vec<TagGroup>,
    pub block_states: BlockStates,
    pub poi_types: Vec<PoiTypeFact>,
    pub blocks: Vec<Block>,
    pub items: Vec<Item>,
    pub entity_types: Vec<EntityTypeFacts>,
    pub projectile_facts: ProjectileFacts,
    pub monster_facts: MonsterFacts,
    pub state_tables: StateTables,
    pub light_tables: LightTables,
    pub block_maps: BlockMaps,
    /// 按名字排序。
    pub block_transformers: Vec<BlockTransformer>,
    /// 带 `minecraft:item_damage` 效果的附魔，按名字排序。
    pub item_damage_enchantments: Vec<ItemDamageEnchantment>,
    /// 带 `minecraft:damage_protection` / `damage_immunity` 效果的附魔，按名字排序。
    pub damage_enchantments: Vec<DamageEnchantment>,
    /// 带 `minecraft:post_attack` 效果的附魔，按名字排序。
    pub post_attack_enchantments: Vec<PostAttackEnchantment>,
    pub recipes: RecipesFile,
    /// 按官方 `Heightmap.Types.values()` 的顺序。
    pub heightmaps: Vec<HeightmapType>,
    /// `SlotRanges.SLOTS`，顺序官方一致。
    pub slot_ranges: Vec<SlotRangeFact>,
    pub sound_tables: SoundTables,
    /// 数据包里的 `timeline` 原文：带命名空间的名字 → JSON。
    ///
    /// Raw `timeline` JSON from the data pack, keyed by namespaced id.
    pub timelines: BTreeMap<String, String>,
    /// 内置 `trade_set` / `villager_trade` 及其标签的原文。
    pub trade_sets: BTreeMap<String, String>,
    pub villager_trades: BTreeMap<String, String>,
    pub villager_trade_tags: BTreeMap<String, String>,
    /// 内置 `tags/worldgen/structure` 原文。
    ///
    /// Raw `tags/worldgen/structure` JSON.
    pub structure_map_tags: BTreeMap<String, String>,
    /// 内置 `tags/**` 的全部原文。
    ///
    /// Every raw built-in `tags/**` file.
    pub tag_sources: BTreeMap<String, String>,
    pub villager_facts: VillagerFacts,
    /// 属性名字 → 默认值。
    pub attribute_defaults: BTreeMap<String, f64>,
    /// 内置注册表名 → 按 ID 排列的条目。
    pub builtin_registries: BTreeMap<String, Vec<String>>,
    /// 连接状态 → 方向 → 包名 → ID。
    pub packets: BTreeMap<String, PacketReport>,
    /// 管理服务器的 OpenRPC 文档（报告 `json-rpc-api-schema.json` 原文）。
    ///
    /// The management server's OpenRPC document (the `json-rpc-api-schema.json` report).
    pub json_rpc_schema: String,
    /// 进度定义原文，按完整标识符排列。
    /// Raw advancement definitions keyed by namespaced identifier.
    pub advancements: BTreeMap<String, String>,
    /// 内置配方文件原文。
    /// Raw core recipe files.
    pub recipe_sources: BTreeMap<String, String>,
    /// 战利品表原文：带命名空间的名字 → JSON。
    ///
    /// Loot table JSON, keyed by namespaced id.
    pub loot_tables: BTreeMap<String, String>,
    pub loot_predicates: BTreeMap<String, String>,
    /// 核心包的物品修饰器定义。
    /// Item modifiers in the core pack.
    pub item_modifiers: BTreeMap<String, String>,
    /// 核心包的槽位来源定义。
    /// Slot sources in the core pack.
    pub slot_sources: BTreeMap<String, String>,
    pub context_int_providers: BTreeMap<String, String>,
    pub context_float_providers: BTreeMap<String, String>,
    /// 附魔定义原文：带命名空间的名字 → JSON。
    ///
    /// Enchantment definition JSON, keyed by namespaced id.
    pub enchantments: BTreeMap<String, String>,
    /// 烧炼配方原文，只有 `minecraft:smelting`。
    ///
    /// Smelting recipe JSON. Only `minecraft:smelting` is kept.
    pub smelting_recipes: BTreeMap<String, String>,
    /// `MobEffect.isInstantaneous()` 为真的效果。
    ///
    /// Effects for which `MobEffect.isInstantaneous()` is true.
    pub instant_mob_effects: Vec<String>,
    /// 组件里按 ID 查表的枚举。
    pub component_enums: ComponentEnums,
    /// 每个物品的默认组件，按 `DataComponentPatch.STREAM_CODEC` 编成十六进制。
    pub item_components: Vec<String>,
    /// `minecraft:jukebox_song`，按注册表 ID 排列。
    pub jukebox_songs: Vec<ExtractedJukeboxSong>,
    /// `minecraft:instrument`，按注册表 ID 排列。
    pub instruments: Vec<ExtractedInstrument>,
    /// 世界生成的数据，原样写进 `mc-bamboo-data` 的 `worldgen.json`。
    pub worldgen: serde_json::Value,
    /// `Item.getCraftingRemainder()`，和物品注册表对齐。
    pub crafting_remainders: Vec<Option<(i32, i32, String)>>,
    /// `BuiltInRegistries.GAME_RULE`，按注册表 ID。
    pub game_rules: Vec<GameRuleFact>,
    /// 群系的气候设置，按 `minecraft:worldgen/biome` 注册表 ID。
    pub biomes: Vec<BiomeClimateFact>,
    /// 自然刷怪的上限表和每个群系的刷怪设置。
    ///
    /// Natural-spawn caps and per-biome spawn settings.
    pub mob_spawns: MobSpawnFacts,
    /// 三个原版维度的事实表。
    ///
    /// The three vanilla dimensions.
    pub dimensions: Vec<DimensionFact>,
    /// 官方 codec 编出的超平坦 `world_gen_settings.dat` 内容。
    pub saved_world: SavedWorldFact,
}

pub fn run(
    java: &str,
    server_jar: &Path,
    work_dir: &Path,
    workspace_root: &Path,
) -> Result<VersionData, String> {
    run_reports(java, server_jar, work_dir)?;
    read_version_data(java, work_dir, workspace_root)
}

/// 不重新跑官方数据生成器，直接用上一次留下的报告重新运行 `Extractor.java`。
///
/// 报告只由服务端 jar 决定，换 jar 时必须先跑一遍 `generate`。
pub fn extract_existing(
    java: &str,
    work_dir: &Path,
    workspace_root: &Path,
) -> Result<VersionData, String> {
    let reports = work_dir.join(GENERATED_DIR).join("reports");
    if !reports.is_dir() {
        return Err(format!("{} 不存在，先运行一次 generate", reports.display()));
    }
    read_version_data(java, work_dir, workspace_root)
}

fn read_version_data(
    java: &str,
    work_dir: &Path,
    workspace_root: &Path,
) -> Result<VersionData, String> {
    let extracted_path = work_dir.join("extracted.json");
    run_extractor(java, work_dir, workspace_root, &extracted_path)?;

    let mut extracted: Extracted = read_json(&extracted_path)?;
    let biomes_path = work_dir.join("biomes.json");
    run_biome_climate_extractor(java, work_dir, workspace_root, &biomes_path)?;
    extracted.biomes = read_json(&biomes_path)?;
    let reports = work_dir.join(GENERATED_DIR).join("reports");
    let packets = read_packet_report(&reports.join("packets.json"))?;
    let schema_path = reports.join("json-rpc-api-schema.json");
    let json_rpc_schema = fs::read_to_string(&schema_path)
        .map_err(|error| format!("无法读取 {}：{error}", schema_path.display()))?;
    let builtin_registries = read_registry_report(&reports.join("registries.json"))?;
    let biome_names = extracted
        .synced_registries
        .iter()
        .find(|registry| registry.name == "minecraft:worldgen/biome")
        .ok_or("同步注册表里没有 minecraft:worldgen/biome")?;
    check_biome_climates(&extracted.biomes, &biome_names.entries)?;
    check_registry_order(
        &builtin_registries,
        BLOCK_REGISTRY,
        extracted.blocks.iter().map(|block| &block.name),
    )?;
    check_registry_order(
        &builtin_registries,
        ITEM_REGISTRY,
        extracted.items.iter().map(|item| &item.name),
    )?;
    check_registry_order(
        &builtin_registries,
        ENTITY_TYPE_REGISTRY,
        extracted.entity_types.iter().map(|type_| &type_.name),
    )?;
    let saved_world = run_saved_world_extractor(java, work_dir, workspace_root)?;
    let (items, damageable, dyed) = read_items(
        extracted.items,
        &reports.join("minecraft/components/item"),
        &extracted.block_maps.compost_layers,
    )?;
    Ok(VersionData {
        version: extracted.version,
        known_packs: extracted.known_packs,
        enabled_features: extracted.enabled_features,
        synced_registries: extracted.synced_registries,
        bootstrap_tags: extracted.bootstrap_tags,
        tags: extracted.tags,
        block_states: extracted.block_states,
        poi_types: extracted.poi_types,
        blocks: extracted.blocks,
        items,
        entity_types: extracted.entity_types,
        projectile_facts: extracted.projectile_facts,
        monster_facts: extracted.monster_facts,
        state_tables: extracted.state_tables,
        light_tables: extracted.light_tables,
        block_maps: extracted.block_maps,
        block_transformers: extracted.block_transformers,
        item_damage_enchantments: extracted.item_damage_enchantments,
        damage_enchantments: extracted.damage_enchantments,
        post_attack_enchantments: extracted.post_attack_enchantments,
        recipes: RecipesFile {
            damageable,
            dyed,
            ..extracted.recipes
        },
        heightmaps: extracted.heightmaps,
        slot_ranges: extracted.slot_ranges,
        sound_tables: extracted.sound_tables,
        attribute_defaults: extracted.attribute_defaults,
        builtin_registries,
        packets,
        json_rpc_schema,
        timelines: extracted.timelines,
        trade_sets: extracted.trade_sets,
        villager_trades: extracted.villager_trades,
        villager_trade_tags: extracted.villager_trade_tags,
        structure_map_tags: extracted.structure_map_tags,
        tag_sources: extracted.tag_sources,
        villager_facts: extracted.villager_facts,
        advancements: extracted.advancements,
        recipe_sources: extracted.recipe_sources,
        loot_tables: extracted.loot_tables,
        loot_predicates: extracted.loot_predicates,
        item_modifiers: extracted.item_modifiers,
        slot_sources: extracted.slot_sources,
        context_int_providers: extracted.context_int_providers,
        context_float_providers: extracted.context_float_providers,
        enchantments: extracted.enchantments,
        smelting_recipes: extracted.smelting_recipes,
        instant_mob_effects: extracted.instant_mob_effects,
        component_enums: extracted.component_enums,
        item_components: extracted.item_components,
        crafting_remainders: extracted.crafting_remainders,
        jukebox_songs: extracted.jukebox_songs,
        instruments: extracted.instruments,
        worldgen: extracted.worldgen,
        game_rules: extracted.game_rules,
        biomes: extracted.biomes,
        mob_spawns: extracted.mob_spawns,
        dimensions: extracted.dimensions,
        saved_world,
    })
}

/// 群系气候表必须和注册表 ID、名字逐项对齐，否则降水类型会查错群系。
fn check_biome_climates(climates: &[BiomeClimateFact], names: &[String]) -> Result<(), String> {
    if climates.len() != names.len() {
        return Err(format!(
            "群系气候表有 {} 项，注册表有 {} 项",
            climates.len(),
            names.len()
        ));
    }
    for (index, (climate, name)) in climates.iter().zip(names).enumerate() {
        if climate.id != index || climate.name != *name {
            return Err(format!(
                "群系气候表第 {index} 项是 {} (id {})，注册表是 {name}",
                climate.name, climate.id
            ));
        }
    }
    Ok(())
}

/// 超平坦模板的层（方块名，厚度），从下往上。必须和 `mc_bamboo_world::flat::archive_layers()` 相同。
const FLAT_LAYERS: [(&str, i32); 3] = [
    ("minecraft:bedrock", 1),
    ("minecraft:dirt", 2),
    ("minecraft:grass_block", 1),
];

#[cfg(all(test, feature = "oracle"))]
#[test]
fn the_extractor_layers_match_the_flat_template() {
    assert_eq!(
        FLAT_LAYERS.to_vec(),
        mc_bamboo_world::flat::archive_layers(),
        "改了超平坦模板就要同步改这里"
    );
}

fn run_saved_world_extractor(
    java: &str,
    work_dir: &Path,
    workspace_root: &Path,
) -> Result<SavedWorldFact, String> {
    let source = workspace_root.join("tools/mc-bamboo-vanilla/java/SavedWorldExtractor.java");
    // 层必须和 mc-bamboo-world 的超平坦模板一致，Bamboo 和官方新生成的区块才相同。
    // generate 要能在 --no-default-features 下跑（那时生成的数据可能是坏的），
    // 所以这里不依赖 mc-bamboo-world，一致性由下面的测试守着。
    let layers = FLAT_LAYERS;
    let mut command = Command::new(java);
    command
        .current_dir(work_dir)
        .arg("-cp")
        .arg(classpath(work_dir)?)
        .arg(source);
    for (name, height) in layers {
        command.arg(name).arg(height.to_string());
    }
    let output = command
        .output()
        .map_err(|error| format!("无法运行 {java}：{error}"))?;
    if !output.status.success() {
        return Err(format!(
            "SavedWorldExtractor.java 退出失败：{}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text
        .lines()
        .find(|line| line.contains("\"flat\""))
        .ok_or_else(|| format!("SavedWorldExtractor.java 没输出报告：{text}"))?;
    serde_json::from_str::<SavedWorldFact>(line)
        .map_err(|error| format!("SavedWorldExtractor 报告解析失败：{error}: {line}"))
}

fn run_biome_climate_extractor(
    java: &str,
    work_dir: &Path,
    workspace_root: &Path,
    output: &Path,
) -> Result<(), String> {
    let source = workspace_root.join("tools/mc-bamboo-vanilla/java/BiomeClimateExtractor.java");
    let status = Command::new(java)
        .current_dir(work_dir)
        .arg("-cp")
        .arg(classpath(work_dir)?)
        .arg(source)
        .arg(output)
        .status()
        .map_err(|error| format!("无法运行 {java}：{error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("BiomeClimateExtractor.java 退出失败：{status}"))
    }
}

/// 运行官方的数据生成器。它同时会把依赖库解压到工作目录里。
fn run_reports(java: &str, server_jar: &Path, work_dir: &Path) -> Result<(), String> {
    // 传入解压出来的内层 jar 时，这条命令进的是服务端入口，什么也不生成，退出码却是 0。
    // 先删掉旧输出，否则后面的步骤会拿旧报告生成数据，还报告成功。
    let output = work_dir.join(GENERATED_DIR);
    if output.exists() {
        fs::remove_dir_all(&output)
            .map_err(|error| format!("无法清理 {}：{error}", output.display()))?;
    }

    let status = Command::new(java)
        .current_dir(work_dir)
        .arg("-DbundlerMainClass=net.minecraft.data.Main")
        .arg("-jar")
        .arg(server_jar)
        .args(["--reports", "--output", GENERATED_DIR])
        .status()
        .map_err(|error| format!("无法运行 {java}：{error}"))?;
    if !status.success() {
        return Err(format!("官方数据生成器退出失败：{status}"));
    }
    if output.is_dir() {
        Ok(())
    } else {
        Err(format!(
            "{} 没有生成报告，这里要用官方下载的 server.jar，不是解压出来的内层 jar",
            server_jar.display()
        ))
    }
}

fn run_extractor(
    java: &str,
    work_dir: &Path,
    workspace_root: &Path,
    output: &Path,
) -> Result<(), String> {
    let source = workspace_root.join("tools/mc-bamboo-vanilla/java/Extractor.java");
    let status = Command::new(java)
        .current_dir(work_dir)
        .arg("-cp")
        .arg(classpath(work_dir)?)
        .arg(source)
        .arg(output)
        .status()
        .map_err(|error| format!("无法运行 {java}：{error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("Extractor.java 退出失败：{status}"))
    }
}

/// 官方数据生成器解压出来的全部 jar，运行 Java 工具时用作 classpath。
pub fn classpath(work_dir: &Path) -> Result<OsString, String> {
    let mut jars = Vec::new();
    collect_jars(&work_dir.join("libraries"), &mut jars)?;
    collect_jars(&work_dir.join("versions"), &mut jars)?;
    env::join_paths(jars).map_err(|error| error.to_string())
}

fn collect_jars(directory: &Path, jars: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(directory)
        .map_err(|error| format!("无法读取 {}：{error}", directory.display()))?;
    for entry in entries {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path.is_dir() {
            collect_jars(&path, jars)?;
        } else if path.extension().is_some_and(|extension| extension == "jar") {
            jars.push(path);
        }
    }
    Ok(())
}

fn read_packet_report(path: &Path) -> Result<BTreeMap<String, PacketReport>, String> {
    read_json(path)
}

fn read_registry_report(path: &Path) -> Result<BTreeMap<String, Vec<String>>, String> {
    let report: BTreeMap<String, RegistryReport> = read_json(path)?;
    report
        .into_iter()
        .map(|(name, registry)| {
            let entries = entries_by_id(&name, registry)?;
            Ok((name, entries))
        })
        .collect()
}

/// 按 ID 排列条目。生成的代码把条目的位置当作 ID，所以 ID 必须从 0 开始连续。
fn entries_by_id(name: &str, registry: RegistryReport) -> Result<Vec<String>, String> {
    let mut entries: Vec<_> = registry.entries.into_iter().collect();
    entries.sort_by_key(|(_, entry)| entry.protocol_id);
    if entries
        .iter()
        .enumerate()
        .any(|(id, (_, entry))| entry.protocol_id != id)
    {
        return Err(format!("{name} 的 ID 不是从 0 开始连续的"));
    }
    Ok(entries.into_iter().map(|(entry, _)| entry).collect())
}

/// `Extractor.java` 是按遍历顺序导出的，这里确认这个顺序就是注册表 ID。
fn check_registry_order<'a>(
    registries: &BTreeMap<String, Vec<String>>,
    registry: &str,
    names: impl Iterator<Item = &'a String>,
) -> Result<(), String> {
    let entries = registries
        .get(registry)
        .ok_or_else(|| format!("注册表报告里没有 {registry}"))?;
    if names.eq(entries) {
        Ok(())
    } else {
        Err(format!("{registry} 的导出顺序和注册表报告不一致"))
    }
}

/// `read_items` 的三份结果：物品表、带默认 `max_damage` 的 ID、带默认 `dye` 的 ID。
type ItemTables = (Vec<Item>, Vec<i32>, Vec<i32>);

/// 给物品补上组件报告里的数据。
///
/// 顺便收两份配方要用的物品 ID：带默认 `max_damage` 的，和带默认 `dye` 的。
/// 列表下标就是注册表 ID，天然升序。
fn read_items(
    extracted: Vec<ExtractedItem>,
    reports: &Path,
    compost_providers: &BTreeMap<String, serde_json::Value>,
) -> Result<ItemTables, String> {
    let mut items = Vec::with_capacity(extracted.len());
    let mut damageable = Vec::new();
    let mut dyed = Vec::new();
    for (id, item) in extracted.into_iter().enumerate() {
        let file = item.name.strip_prefix("minecraft:").unwrap_or(&item.name);
        let report: ItemReport = read_json(&reports.join(format!("{file}.json")))?;
        let components = report.components;
        if components.max_damage.is_some() {
            damageable.push(id as i32);
        }
        if components.dye.is_some() {
            dyed.push(id as i32);
        }
        let tool_allows = components
            .tool
            .as_ref()
            .is_none_or(|tool| tool.can_destroy_blocks_in_creative != Some(false));
        items.push(Item {
            max_stack_size: components.max_stack_size,
            max_damage: components.max_damage,
            enchantable: components.enchantable.map(|component| component.value),
            can_destroy_blocks_in_creative: tool_allows && !item.overrides_can_destroy_block,
            consumable: components.consumable.is_some(),
            compostable: components
                .compostable
                .map(|component| compost_layers(&component.layers, compost_providers))
                .transpose()?,
            jukebox_playable: components.jukebox_playable.is_some(),
            jukebox_song: components.jukebox_playable.clone(),
            block_transformer: components.block_transformer,
            place_sound: item.place_sound,
            empty_sound: item.empty_sound,
            empty_source: item.empty_source,
            bucket_entity: item.bucket_entity,
            blocks_attacks: components.blocks_attacks.is_some(),
            name: item.name,
            class: item.class,
            block: item.block,
            wall_block: item.wall_block,
            attachment: item.attachment,
        });
    }
    Ok((items, damageable, dyed))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("无法读取 {}：{error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("{} 格式不对：{error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry(entries: &[(&str, usize)]) -> RegistryReport {
        let entries = entries
            .iter()
            .map(|&(name, protocol_id)| (name.to_owned(), RegistryEntry { protocol_id }))
            .collect();
        RegistryReport { entries }
    }

    #[test]
    fn sorts_registry_entries_by_id() {
        let entries = entries_by_id("test", registry(&[("a", 1), ("b", 0)]));
        assert_eq!(entries, Ok(vec!["b".to_owned(), "a".to_owned()]));
    }

    #[test]
    fn rejects_registry_ids_that_are_not_positions() {
        assert!(entries_by_id("test", registry(&[("a", 0), ("b", 2)])).is_err());
        assert!(entries_by_id("test", registry(&[("a", 1)])).is_err());
    }

    #[test]
    fn export_order_has_to_match_the_report() {
        let first = "a".to_owned();
        let second = "b".to_owned();
        let report = BTreeMap::from([("test".to_owned(), vec![first.clone(), second.clone()])]);

        let check = |registry, names: &[&String]| {
            check_registry_order(&report, registry, names.iter().copied())
        };
        assert_eq!(check("test", &[&first, &second]), Ok(()));
        assert!(check("test", &[&second, &first]).is_err());
        assert!(check("test", &[&first]).is_err());
        assert!(check("missing", &[&first, &second]).is_err());
    }
}
