//! 共享「地形转成光照段」的结果：一块地形会出现在 9 个相邻区块的光照视图里。
//!
//! Share terrain converted to light sections: one terrain chunk appears in the
//! light views of nine neighbouring chunks.

use std::sync::Arc;

use mc_bamboo_world::light::generate::LightChunk;

use crate::{
    world_options::WorldGenConfig, worldgen::GeneratedChunk, worldgen_side_cache::TerrainSideCache,
};

// 一份是打包好的段（主世界地形几十 KB），256 份十几 MiB。
// One entry is packed sections (a few dozen KB for overworld terrain), so 256 are
// a dozen MiB or so.
static CACHE: TerrainSideCache<LightChunk> = TerrainSideCache::new(256);

pub(crate) fn clear() {
    CACHE.clear();
}

/// 这块地形（还没叠任何地物写）转成的光照段，按地形快照共享。
///
/// The light sections of this terrain, before any feature write, shared per
/// terrain snapshot.
pub(super) fn get(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
    terrain: &Arc<GeneratedChunk>,
) -> Result<Arc<LightChunk>, String> {
    let cache = config
        .generation
        .as_ref()
        .map_or(&CACHE, |world| &world.light);
    cache.get_or_compute(config, x, z, terrain, || {
        let _scope = mc_bamboo_core::scope_profile::scope("light.base");
        LightChunk::from_layers(terrain.level_height(), &terrain.blocks)
    })
}
