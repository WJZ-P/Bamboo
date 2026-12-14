//! 方块逻辑里放世界生成地物的入口：树苗长树、蘑菇长成巨型蘑菇、菌长成巨型菌、骨粉催草方块和苔藓。
//!
//! 地物在 `mc-bamboo-worldgen` 里，它依赖这个 crate，这里不能反过来调用它。所以方块层只定义
//! [`FeaturePlacer`]，由世界生成层实现、在启动时用 [`install_feature_placer`] 装上。
//! 官方是在随机刻（或骨粉）里当场 `Feature.place(level, generator, random, pos)`，写的就是
//! 正在跑的 `ServerLevel`，随机数就是传进来的那个 `level.random`。实现必须照做：
//! 当场在调用方给的 [`World`] 上按官方的标志写方块，随机数从 [`World::random`] 取，
//! 同一刻后面的随机刻接着用。
//!
//! 没有装的时候（方块层自己的单元测试）当作注册表里没有这个地物，和官方
//! `registry.get(key)` 落空一样处理。
//!
//! Where block logic places world-generation features: saplings growing trees, mushrooms
//! growing huge mushrooms, fungi growing huge fungi, bone meal on grass and moss.
//!
//! Features live in `mc-bamboo-worldgen`, which depends on this crate, so block logic cannot
//! call it directly. This crate only defines [`FeaturePlacer`]; the world-generation crate
//! implements it and installs it at startup with [`install_feature_placer`]. Vanilla calls
//! `Feature.place(level, generator, random, pos)` on the spot, writing the live `ServerLevel`
//! with the `level.random` it was handed. Implementations must do the same: write through the
//! caller's [`World`] with vanilla's flags, draw from [`World::random`], and leave the random
//! where the next random tick of the same game tick picks it up.
//!
//! Without an installed placer (this crate's own unit tests) every feature is treated as
//! missing from the registry, like vanilla's `registry.get(key)` coming back empty.

use std::sync::OnceLock;

use mc_bamboo_core::BlockPos;

use crate::world::World;

/// 方块逻辑要用的那几个地物操作，由世界生成层实现。
///
/// The feature operations block logic needs, implemented by the world-generation crate.
pub trait FeaturePlacer: Send + Sync {
    /// `registryAccess().lookupOrThrow(Registries.FEATURE).get(key).isPresent()`。
    /// 世界生成层还没移植的地物也答 `false`，调用方按注册表里没有处理。
    ///
    /// Whether the feature registry holds this key. Features the world-generation crate has
    /// not ported also answer `false`, so callers treat them as missing.
    fn has_feature(&self, feature: &str) -> bool;

    /// `Feature.place(level, generator, level.random, origin)`，返回是否放下了。
    ///
    /// `Feature.place(level, generator, level.random, origin)`; returns whether it placed.
    fn place_feature(&self, world: &mut World<'_>, feature: &str, origin: BlockPos) -> bool;

    /// `PlacedFeature.place(level, generator, level.random, origin)`。注册表里没有时返回 `false`，
    /// 不取随机数。
    ///
    /// `PlacedFeature.place(level, generator, level.random, origin)`. A missing entry returns
    /// `false` without drawing random.
    fn place_placed_feature(&self, world: &mut World<'_>, placed: &str, origin: BlockPos) -> bool;

    /// `TreeFeature.trunkPlacer().getBaseHeight()`；不是树时返回 `None`。
    ///
    /// `TreeFeature.trunkPlacer().getBaseHeight()`; `None` when the feature is not a tree.
    fn tree_base_height(&self, feature: &str) -> Option<i32>;

    /// `AbstractHugeMushroomFeature.foliageRadius()`；不是巨型蘑菇时返回 `None`。
    ///
    /// `AbstractHugeMushroomFeature.foliageRadius()`; `None` when it is not a huge mushroom.
    fn huge_mushroom_foliage_radius(&self, feature: &str) -> Option<i32>;

    /// `Biome.getGenerationSettings().getBoneMealFeatures()`：这个群系里骨粉能长的花，
    /// 按官方列表的顺序，重复的保留。`biome` 是群系注册表 ID。
    ///
    /// `Biome.getGenerationSettings().getBoneMealFeatures()`: the flower features bone meal
    /// can grow in this biome, in vanilla's list order with duplicates kept. `biome` is the
    /// biome registry id.
    fn bone_meal_flowers(&self, biome: i32) -> &[String];
}

static PLACER: OnceLock<&'static dyn FeaturePlacer> = OnceLock::new();

/// 装上地物放置器。进程里只装一次，再装同一个或别的都忽略。
///
/// Install the feature placer. Only the first call in a process takes effect.
pub fn install_feature_placer(placer: &'static dyn FeaturePlacer) {
    let _ = PLACER.set(placer);
}

/// 装好的地物放置器；没装时是 `None`。
///
/// The installed feature placer, or `None`.
pub fn feature_placer() -> Option<&'static dyn FeaturePlacer> {
    PLACER.get().copied()
}

/// 注册表里有这个地物（装了放置器、地物也移植了）。
///
/// Whether the registry holds this feature (a placer is installed and the feature is ported).
pub(crate) fn has_feature(feature: &str) -> bool {
    feature_placer().is_some_and(|placer| placer.has_feature(feature))
}

/// `Feature.place`；调用方已经用 [`has_feature`] 确认过有这个地物。
///
/// `Feature.place`; the caller has already checked [`has_feature`].
pub(crate) fn place_feature(world: &mut World, feature: &str, origin: BlockPos) -> bool {
    let live = world.level().live_features();
    live.as_deref()
        .or_else(|| feature_placer())
        .is_some_and(|placer| placer.place_feature(world, feature, origin))
}

/// `PlacedFeature.place`；注册表里没有时什么都不做，不取随机数。
///
/// `PlacedFeature.place`; nothing happens and nothing is drawn when the entry is missing.
pub(crate) fn place_placed_feature(world: &mut World, placed: &str, origin: BlockPos) -> bool {
    let live = world.level().live_features();
    live.as_deref()
        .or_else(|| feature_placer())
        .is_some_and(|placer| placer.place_placed_feature(world, placed, origin))
}

/// 这个群系里骨粉能长的花，见 [`FeaturePlacer::bone_meal_flowers`]；没装放置器时是空的。
///
/// The flowers bone meal can grow in this biome, see [`FeaturePlacer::bone_meal_flowers`];
/// empty without an installed placer.
pub(crate) fn bone_meal_flowers(biome: i32) -> &'static [String] {
    feature_placer().map_or(&[], |placer| placer.bone_meal_flowers(biome))
}
