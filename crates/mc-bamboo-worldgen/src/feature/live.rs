//! 在正在跑的世界上当场放地物：树苗、杜鹃长树，蘑菇长成巨型蘑菇，菌长成巨型菌，骨粉催草方块、苔藓块和菌岩。
//!
//! 官方在随机刻和骨粉里直接拿 `ServerLevel` 当 `WorldGenLevel` 传给 `Feature.place`，
//! 随机源就是 `level.random`。这里照做：[`FeatureWorld::live`] 把读写转给方块层的
//! [`World`]，写方块带官方调用点的标志，`onPlace`、邻居更新、`updateShapeAtEdge` 的计划刻
//! 都当场跑；地物取数用一个 `WorldgenRandom`，它包着的源和 `level.random` 同一个状态：
//! 进来时抄世界的种子，每次把控制交给世界（写方块、形状更新）前后两边对一次，放完写回，
//! 同一刻后面的随机刻接着用。
//!
//! 方块层不能反过来依赖这个 crate，所以 [`LivePlacer`] 实现方块层定义的
//! [`FeaturePlacer`]，由游戏层和对拍工具启动时 [`install`]。没有树长的时候什么都不跑：
//! 地物表第一次用到时才从嵌着的数据里解析。
//!
//! 和官方不一样的地方：写到没加载的区块时官方会同步加载，Bamboo 的世界读到 `void_air`、
//! 写不进去；后处理标记和地物写的方块实体 nbt（蜂巢以外）不记。能到这里的地物都碰不到后两条。
//!
//! Place features on the running world: saplings and azaleas growing trees, mushrooms
//! growing huge mushrooms, fungi growing huge fungi, bone meal on grass, moss and nylium.
//!
//! Vanilla hands its `ServerLevel` to `Feature.place` as the `WorldGenLevel` from random
//! ticks and bone meal, with `level.random` as the random source. This does the same:
//! [`FeatureWorld::live`] forwards reads and writes to the block crate's [`World`], writes
//! carry the flags of the vanilla call site, and `onPlace`, neighbour updates and the ticks
//! `updateShapeAtEdge` schedules all run on the spot. Features draw from a
//! `WorldgenRandom` whose source shares `level.random`'s state: it copies the world's seed
//! on entry, the two are synced around every hand-off to the world (block writes, shape
//! updates), and the result is written back so later random ticks of the same game tick
//! continue from it.
//!
//! The block crate cannot depend on this one, so [`LivePlacer`] implements the block
//! crate's [`FeaturePlacer`] and the game and the oracle tool [`install`] it at startup.
//! Nothing runs while no tree grows: the feature tables are parsed from the embedded data
//! the first time they are needed.
//!
//! Differences from vanilla: vanilla loads an unloaded chunk synchronously when a feature
//! writes into it, while Bamboo's world reads `void_air` there and the write fails; post
//! processing marks and feature block-entity nbt (other than beehives) are not recorded.
//! No feature reachable from here touches the last two.

use std::sync::{Arc, OnceLock};

use mc_bamboo_blocks::{
    BlockState, LegacyRandom, World,
    behaviour::machines::beehive_entity::{BeehiveEntity, Occupant},
    features::{FeaturePlacer, install_feature_placer},
};
use mc_bamboo_core::{BlockPos, Direction};
use serde_json::Value;

use crate::random::{Random, WorldgenRandom};

use super::{
    composition::place_placed,
    dispatch::parse_live_leaf,
    huge_mushroom::HugeMushroomFeature,
    placement::{PlaceOutcome, PlacementEnv},
    provider::WorldGenerationContext,
    registry::Registry,
    run::resolve_feature,
    vegetation_patch::VegetationPatch,
    world::{FeatureWorld, HeightmapKind, is_heightmap_opaque},
};

type Pos = (i32, i32, i32);

/// 地物标签 `#minecraft:can_spawn_from_bone_meal`（`data/minecraft/tags/worldgen/feature/`）。
/// 导出的数据里没有地物标签，照官方文件抄在这里。
///
/// The feature tag `#minecraft:can_spawn_from_bone_meal`
/// (`data/minecraft/tags/worldgen/feature/`). The exported data has no feature tags, so
/// the vanilla file is copied here.
const CAN_SPAWN_FROM_BONE_MEAL: [&str; 8] = [
    "minecraft:flower_default",
    "minecraft:flower_flower_forest",
    "minecraft:flower_swamp",
    "minecraft:flower_plain",
    "minecraft:flower_meadow",
    "minecraft:flower_cherry",
    "minecraft:wildflower",
    "minecraft:flower_pale_garden",
];

/// [`FeatureWorld`] 实时模式下的世界：读写方块、高度、存活判定、形状更新、计划刻、蜂巢。
///
/// The world behind [`FeatureWorld`] in live mode: blocks, heights, survival, shape
/// updates, scheduled ticks and beehives.
pub(crate) trait LiveLevel {
    /// `level.getBlockState(pos)`。
    fn block(&self, x: i32, y: i32, z: i32) -> u32;
    /// `level.setBlock(pos, state, flags)`。
    fn set_block(&mut self, x: i32, y: i32, z: i32, state: u32, flags: u32) -> bool;
    /// `level.getHeight(type, x, z)`。
    fn height(&self, kind: HeightmapKind, x: i32, z: i32) -> i32;
    /// `state.canSurvive(level, pos)`。
    fn can_survive(&self, state: u32, x: i32, y: i32, z: i32) -> bool;
    /// `StructureTemplate.updateShapeAtEdge` 里一个面的两次 `updateShape`。
    ///
    /// The two `updateShape` calls of one face in `StructureTemplate.updateShapeAtEdge`.
    fn update_face(&mut self, cell: Pos, direction: Direction);
    /// `level.scheduleTick(pos, state.getBlock(), delay)`。
    fn schedule_tick(&mut self, x: i32, y: i32, z: i32, state: u32, delay: i32);
    /// `level.destroyBlock(pos, true)`：掉落、破坏粒子，换成流体方块（标志 3、上限 512）。
    ///
    /// `level.destroyBlock(pos, true)`: drops, break particles, then the fluid block (flags
    /// 3, limit 512).
    fn destroy_block(&mut self, x: i32, y: i32, z: i32) -> bool;
    /// `level.getBlockEntity(pos, BEEHIVE).isPresent()`。
    fn has_beehive(&self, x: i32, y: i32, z: i32) -> bool;
    /// 每个 `ticks` 一次 `storeBee(Occupant.create(ticks))`。
    ///
    /// One `storeBee(Occupant.create(ticks))` per entry.
    fn store_bees(&mut self, x: i32, y: i32, z: i32, ticks: &[i32]);
}

/// 方块层 [`World`] 的实时适配。`random` 是地物用的那个 `WorldgenRandom` 包着的源。
///
/// The live adapter over the block crate's [`World`]. `random` is the source inside the
/// features' `WorldgenRandom`.
struct LiveWorld<'x, 'w> {
    world: &'x mut World<'w>,
    random: &'x LegacyRandom,
}

impl LiveWorld<'_, '_> {
    /// 把控制交给世界：地物取过的数写给 `level.random`，世界跑完（`onPlace`、邻居更新、
    /// `updateShape` 都可能取数）再抄回来。
    ///
    /// Hand control to the world: the features' draws go to `level.random` first, and
    /// whatever the world draws (`onPlace`, neighbour updates, `updateShape`) comes back.
    fn handing_over<R>(&mut self, f: impl FnOnce(&mut World<'_>) -> R) -> R {
        self.world.random().set_seed_raw(self.random.seed());
        let result = f(self.world);
        self.random.set_seed_raw(self.world.random().seed());
        result
    }
}

fn block_pos(x: i32, y: i32, z: i32) -> BlockPos {
    BlockPos::new(x, y, z)
}

impl LiveLevel for LiveWorld<'_, '_> {
    fn block(&self, x: i32, y: i32, z: i32) -> u32 {
        self.world.block_state(block_pos(x, y, z)).0
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: u32, flags: u32) -> bool {
        self.handing_over(|world| world.set_block(block_pos(x, y, z), BlockState(state), flags))
    }

    /// `Level.getHeight`：区块里那张高度图加一，空柱是 `minY`。这里从顶往下扫这一列，
    /// 没加载的区块读到 `void_air`，结果也是 `minY`。
    ///
    /// `Level.getHeight`: the chunk's heightmap plus one, `minY` for an empty column. This
    /// scans the column from the top; an unloaded chunk reads `void_air` and also gives
    /// `minY`.
    fn height(&self, kind: HeightmapKind, x: i32, z: i32) -> i32 {
        let min_y = self.world.min_y();
        (min_y..=self.world.max_y())
            .rev()
            .find(|&y| is_heightmap_opaque(self.block(x, y, z), kind))
            .map_or(min_y, |y| y + 1)
    }

    fn can_survive(&self, state: u32, x: i32, y: i32, z: i32) -> bool {
        BlockState(state).can_survive(self.world, block_pos(x, y, z))
    }

    fn update_face(&mut self, cell: Pos, direction: Direction) {
        self.handing_over(|world| {
            let pos = block_pos(cell.0, cell.1, cell.2);
            let neighbor_pos = pos.relative(direction);
            let state = world.block_state(pos);
            let neighbor = world.block_state(neighbor_pos);
            let updated = state.update_shape(world, pos, direction, neighbor_pos, neighbor);
            // `updateMode & ~1`：`updateShapeAtEdge(level, 3, ...)` 写回时是 2。
            // `updateMode & ~1`: `updateShapeAtEdge(level, 3, ...)` writes back with 2.
            if updated != state {
                world.set_block(pos, updated, SHAPE_UPDATE_FLAGS);
            }
            let updated_neighbor =
                neighbor.update_shape(world, neighbor_pos, direction.opposite(), pos, updated);
            if updated_neighbor != neighbor {
                world.set_block(neighbor_pos, updated_neighbor, SHAPE_UPDATE_FLAGS);
            }
        });
    }

    fn schedule_tick(&mut self, x: i32, y: i32, z: i32, state: u32, delay: i32) {
        self.world
            .schedule_tick(block_pos(x, y, z), BlockState(state).block(), delay);
    }

    fn destroy_block(&mut self, x: i32, y: i32, z: i32) -> bool {
        // 掉落物的位置和速度从 `level.random` 取，交出去再抄回来。
        // The drops' offsets and velocities come from `level.random`, so hand it over.
        self.handing_over(|world| world.destroy_block(block_pos(x, y, z), true, DESTROY_LIMIT))
    }

    fn has_beehive(&self, x: i32, y: i32, z: i32) -> bool {
        self.world
            .block_entity::<BeehiveEntity>(block_pos(x, y, z))
            .is_some()
    }

    fn store_bees(&mut self, x: i32, y: i32, z: i32, ticks: &[i32]) {
        self.world
            .with_block_entity::<BeehiveEntity, _>(block_pos(x, y, z), |hive, _| {
                for &ticks in ticks {
                    hive.store(Occupant::generated(ticks));
                }
            });
    }
}

/// `Level.destroyBlock(pos, drop)` 转给四参数版本时的更新上限。
///
/// The update limit `Level.destroyBlock(pos, drop)` passes to the four-argument version.
const DESTROY_LIMIT: u32 = 512;

/// `updateShapeAtEdge(level, 3, ...)` 写回形状时的标志：`3 & ~1`。
///
/// The flags `updateShapeAtEdge(level, 3, ...)` writes shapes back with: `3 & ~1`.
const SHAPE_UPDATE_FLAGS: u32 = 2;

/// 地物表：只解析 `feature` / `placed_feature` / `biome_features` / `features_per_step` /
/// `block_state_provider` 这几张，不碰噪声和群系源，第一次用到时解析。
///
/// The feature tables only (`feature` / `placed_feature` / `biome_features` /
/// `features_per_step` / `block_state_provider`), no noises or biome sources, parsed on
/// first use.
fn registry() -> Option<&'static Registry> {
    static REGISTRY: OnceLock<Option<Registry>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| {
            let root: Value = serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).ok()?;
            Registry::parse(root.as_object()?).ok()
        })
        .as_ref()
}

/// 这个地物已经移植、在实时世界里能放。和 `composition::place_feature` 的分派一致。
///
/// Whether this feature is ported and can be placed on a live level, matching the
/// dispatch in `composition::place_feature`.
fn is_ported(registry: &Registry, name: &str) -> bool {
    let name = Value::String(name.to_owned());
    let Some((kind, config)) = resolve_feature(registry, &name) else {
        return false;
    };
    match kind.as_str() {
        "minecraft:vegetation_patch" | "minecraft:waterlogged_vegetation_patch" => {
            VegetationPatch::parse_with(&kind, config, &|id| registry.state_provider(id)).is_some()
        }
        "minecraft:overlay"
        | "minecraft:random_selector"
        | "minecraft:weighted_random_selector"
        | "minecraft:simple_random_selector"
        | "minecraft:random_boolean_selector"
        | "minecraft:sequence"
        | "minecraft:no_op" => true,
        _ => {
            parse_live_leaf(&kind, config, &|provider| registry.state_provider(provider)).is_some()
        }
    }
}

/// 在 `world` 上当场跑一次地物放置，随机数接着 `level.random`。
///
/// Run one feature placement on `world` on the spot, continuing `level.random`.
fn place_live(
    registry: &Registry,
    world: &mut World<'_>,
    origin: BlockPos,
    place: impl FnOnce(
        &Registry,
        &mut FeatureWorld<'_>,
        &mut PlacementEnv<'_>,
        &WorldgenRandom,
    ) -> PlaceOutcome,
) -> bool {
    let random = WorldgenRandom::new(Random::Legacy(LegacyRandom::from_raw_seed(
        world.random().seed(),
    )));
    let Random::Legacy(source) = random.source() else {
        return false;
    };
    let min_y = world.min_y();
    let height = world.max_y() - min_y + 1;
    let sea_level = world.sea_level();
    let seed = world.level().world_seed();
    // 能到这里的地物都不读逐点群系（`BiomeFilter` 只在顶层地物生效）；给起点的群系兜底。
    // No feature reachable here reads per-point biomes (`BiomeFilter` only applies to
    // top-level features); the origin's biome is the fallback.
    let origin_biome = u32::try_from(world.biome_id(origin)).unwrap_or(0);
    let placed = {
        let live = LiveWorld {
            world: &mut *world,
            random: source,
        };
        let mut level = FeatureWorld::live(Box::new(live), min_y, height, sea_level, seed);
        let mut biome_at = |_: i32, _: i32, _: i32| origin_biome;
        let mut env = PlacementEnv {
            flat: None,
            generation: WorldGenerationContext {
                min_y,
                height,
                sea_level,
            },
            biome_at: &mut biome_at,
            registry,
            top_feature: None,
            // 实时世界的 `level.getRandom()` 就是地物的随机源。
            // A live level's `level.getRandom()` is the features' own random source.
            region_random: random.source(),
        };
        place(registry, &mut level, &mut env, &random).placed
    };
    world.random().set_seed_raw(source.seed());
    placed
}

/// `Biome.getGenerationSettings().getBoneMealFeatures()`：每一步、每个 placed feature 按
/// `PlacedFeature.getFeatures()` 展开（自己的地物，再递归子地物），留下标签里的注册表引用。
///
/// `Biome.getGenerationSettings().getBoneMealFeatures()`: every step and placed feature
/// expanded by `PlacedFeature.getFeatures()` (its own feature, then sub-features
/// recursively), keeping the registry references in the tag.
fn bone_meal_features(registry: &Registry, biome: u32) -> Vec<String> {
    let mut found = Vec::new();
    for step in 0..super::DECORATION_STEPS {
        for placed in registry.biome_features(biome, step) {
            expand_placed(registry, &Value::String(placed.clone()), &mut found, 0);
        }
    }
    found
}

/// 递归的深度上限，防坏数据成环。
///
/// A depth cap against cycles in bad data.
const MAX_DEPTH: u32 = 32;

/// `PlacedFeature.getFeatures()`：`Stream.concat(Stream.of(feature), feature.getSubFeatures())`。
fn expand_placed(registry: &Registry, placed: &Value, found: &mut Vec<String>, depth: u32) {
    if depth > MAX_DEPTH {
        return;
    }
    let feature = match placed {
        Value::String(name) => registry
            .placed_id(name)
            .and_then(|id| registry.placed(id))
            .map(|def| &def.feature),
        Value::Object(object) => object.get("feature"),
        _ => None,
    };
    let Some(feature) = feature else {
        return;
    };
    // 只有注册表引用（`Holder.Reference`）能带标签，内联的 `Holder.Direct` 永远不在标签里。
    // Only registry references (`Holder.Reference`) carry tags; an inline
    // `Holder.Direct` is never in a tag.
    if let Value::String(name) = feature
        && CAN_SPAWN_FROM_BONE_MEAL.contains(&name.as_str())
    {
        found.push(name.clone());
    }
    let Some((kind, config)) = resolve_feature(registry, feature) else {
        return;
    };
    let mut children: Vec<&Value> = Vec::new();
    fn holder_set(value: Option<&Value>) -> Vec<&Value> {
        match value {
            Some(Value::Array(items)) => items.iter().collect(),
            Some(single) => vec![single],
            None => Vec::new(),
        }
    }
    match kind.as_str() {
        "minecraft:overlay" | "minecraft:simple_random_selector" | "minecraft:sequence" => {
            children.extend(holder_set(config.get("features")));
        }
        "minecraft:random_selector" => {
            for entry in holder_set(config.get("features")) {
                children.extend(entry.get("feature"));
            }
            children.extend(config.get("default"));
        }
        "minecraft:weighted_random_selector" => {
            for entry in holder_set(config.get("features")) {
                children.extend(entry.get("data"));
            }
        }
        "minecraft:random_boolean_selector" => {
            children.extend(config.get("feature_true"));
            children.extend(config.get("feature_false"));
        }
        _ => {}
    }
    for child in children {
        expand_placed(registry, child, found, depth + 1);
    }
}

/// 实时放地物的实现，装进方块层。
///
/// The live feature placer installed into the block crate.
pub struct LivePlacer {
    tables: Option<Arc<Registry>>,
    flowers: OnceLock<Vec<Vec<String>>>,
}

impl LivePlacer {
    /// 实时放置与区块装饰共享同一份地物定义。
    /// Use the chunk decoration tables for live placement as well.
    pub fn for_world(world: &crate::Worldgen) -> Self {
        Self {
            tables: Some(world.features.clone()),
            flowers: OnceLock::new(),
        }
    }

    fn registry(&self) -> Option<&Registry> {
        self.tables.as_deref().or_else(|| registry())
    }
}

static PLACER: LivePlacer = LivePlacer {
    tables: None,
    flowers: OnceLock::new(),
};

/// 把 [`LivePlacer`] 装进方块层。进程里装一次，之后再调什么都不做。
///
/// Install [`LivePlacer`] into the block crate. Only the first call in a process matters.
pub fn install() {
    install_feature_placer(&PLACER);
}

/// 提前解析地物表，免得第一棵树在 tick 线程上等它。
///
/// Parse the feature tables ahead of time so the first tree does not wait on a tick
/// thread.
pub fn warm_up() {
    let _ = registry();
}

impl FeaturePlacer for LivePlacer {
    fn has_feature(&self, feature: &str) -> bool {
        self.registry()
            .is_some_and(|registry| is_ported(registry, feature))
    }

    fn place_feature(&self, world: &mut World<'_>, feature: &str, origin: BlockPos) -> bool {
        let Some(registry) = self.registry() else {
            return false;
        };
        let name = Value::String(feature.to_owned());
        place_live(registry, world, origin, |registry, level, env, random| {
            place_placed(
                registry,
                &name,
                &[],
                level,
                env,
                random,
                (origin.x, origin.y, origin.z),
            )
        })
    }

    fn place_placed_feature(&self, world: &mut World<'_>, placed: &str, origin: BlockPos) -> bool {
        let Some(registry) = self.registry() else {
            return false;
        };
        let Some(def) = registry
            .placed_id(placed)
            .and_then(|id| registry.placed(id))
        else {
            return false;
        };
        place_live(registry, world, origin, |registry, level, env, random| {
            place_placed(
                registry,
                &def.feature,
                &def.placement,
                level,
                env,
                random,
                (origin.x, origin.y, origin.z),
            )
        })
    }

    fn tree_base_height(&self, feature: &str) -> Option<i32> {
        let registry = self.registry()?;
        let def = registry.feature(registry.feature_id(feature)?)?;
        if def.kind != "minecraft:tree" {
            return None;
        }
        let height = def
            .config
            .get("trunk_placer")?
            .get("base_height")?
            .as_i64()?;
        i32::try_from(height).ok()
    }

    fn huge_mushroom_foliage_radius(&self, feature: &str) -> Option<i32> {
        let registry = self.registry()?;
        let def = registry.feature(registry.feature_id(feature)?)?;
        HugeMushroomFeature::parse_with(&def.kind, &def.config, &|id| registry.state_provider(id))
            .map(|mushroom| mushroom.foliage_radius())
    }

    fn bone_meal_flowers(&self, biome: i32) -> &[String] {
        let Some(registry) = self.registry() else {
            return &[];
        };
        let table = self.flowers.get_or_init(|| {
            let count = registry
                .biomes
                .as_ref()
                .map_or(mc_bamboo_data::registries::biome::TOTAL, |table| {
                    table.count()
                });
            (0..count)
                .map(|id| bone_meal_features(registry, id))
                .collect()
        });
        usize::try_from(biome)
            .ok()
            .and_then(|index| table.get(index))
            .map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plains_bone_meal_grows_the_plains_flowers() {
        let registry = registry().expect("feature tables parse");
        let plains = registry.biome_id("minecraft:plains").expect("plains");
        assert_eq!(
            bone_meal_features(registry, plains),
            vec!["minecraft:flower_plain".to_owned()]
        );
    }

    #[test]
    fn ported_features_cover_trees_mushrooms_and_bone_meal() {
        let registry = registry().expect("feature tables parse");
        for name in [
            "minecraft:oak",
            "minecraft:fancy_oak_bees_005",
            "minecraft:mega_spruce",
            "minecraft:mega_jungle_tree",
            "minecraft:tall_mangrove",
            "minecraft:azalea_tree",
            "minecraft:cherry_bees_005",
            "minecraft:dark_oak",
            "minecraft:pale_oak_bonemeal",
            "minecraft:red_poplar",
            "minecraft:huge_red_mushroom",
            "minecraft:moss_patch_bonemeal",
            "minecraft:pale_moss_patch_bonemeal",
            "minecraft:nylium_bonemeal",
            "minecraft:crimson_fungus_planted",
            "minecraft:warped_fungus_planted",
            "minecraft:flower_default",
        ] {
            assert!(is_ported(registry, name), "{name}");
        }
        assert!(!is_ported(registry, "minecraft:no_such_feature"));
    }

    #[test]
    fn tree_heights_and_mushroom_radii_come_from_the_config() {
        assert_eq!(PLACER.tree_base_height("minecraft:oak"), Some(4));
        assert_eq!(PLACER.tree_base_height("minecraft:huge_red_mushroom"), None);
        assert_eq!(
            PLACER.huge_mushroom_foliage_radius("minecraft:huge_brown_mushroom"),
            Some(3)
        );
        assert_eq!(
            PLACER.huge_mushroom_foliage_radius("minecraft:huge_red_mushroom"),
            Some(2)
        );
    }
}
