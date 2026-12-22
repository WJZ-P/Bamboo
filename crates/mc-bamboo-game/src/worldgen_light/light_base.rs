//! 共享「地形转成光照段、叠上这一柱自己的地物写」的结果：一块地形会出现在 9 个相邻
//! 区块的光照视图里。
//!
//! 每个视图里，这一柱自己那次地物运行写进自己的那组写都在，而且最后叠、优先级最高
//! （[`light_write_order`](crate::worldgen_features::light_write_order)）。这组写在一柱
//! 的全部写里占大头，所以先叠上留着，记下它写到的格子；各视图只叠邻居溢出过来的写，
//! 跳过这些格子，结果和按原顺序全部叠一遍逐格相同。
//!
//! Share terrain converted to light sections with the column's own feature writes
//! stacked on: one terrain chunk appears in the light views of nine neighbouring
//! chunks. Every view contains the writes the column's own feature run made into
//! the column, stacked last with the highest priority
//! ([`light_write_order`](crate::worldgen_features::light_write_order)). They are
//! most of a column's writes, so they are stacked once and kept together with the
//! cells they wrote; each view stacks only the writes neighbours spilled in and
//! skips those cells, which equals stacking everything in the original order.

use std::sync::Arc;

use mc_bamboo_world::light::generate::{LightChunk, WrittenCells};

use crate::{
    world_options::WorldGenConfig,
    worldgen::{CachedTerrain, GeneratedChunk, peek_cached_terrain},
    worldgen_features::{BlockDelta, cached_terrain_with, light_write_order, terrain_beardifier},
    worldgen_side_cache::TerrainSideCache,
};

/// 一柱的光照段，已经叠上它自己的地物写。
/// A column's light sections with its own feature writes stacked.
pub(crate) struct LightBase {
    pub(super) chunk: LightChunk,
    /// 自己的地物写写到的格子。
    /// The cells its own feature writes reached.
    pub(super) own_cells: WrittenCells,
}

impl LightBase {
    /// 叠上邻居溢出过来的写（顺序同 [`light_write_order`]，自己那一组必须是空的）。
    ///
    /// Stack the writes neighbours spilled in (in [`light_write_order`]; the
    /// column's own group must be empty).
    pub(super) fn with_neighbor_writes(&self, sources: [&[BlockDelta]; 9]) -> LightChunk {
        debug_assert!(sources[mc_bamboo_worldgen::feature::CENTER].is_empty());
        self.chunk
            .with_writes_except(light_write_order(sources), &self.own_cells)
    }
}

// 一份是打包好的段（主世界地形几十 KB）加 12 KiB 的格子位图。周围 9 个光照任务都
// 取过就删（见 `get`），真实飞行里同时留着的六七百份；上限 1024 份只在前沿很宽时
// 才碰到，按先放先丢。
// One entry is packed sections (a few dozen KB for overworld terrain) plus a
// 12 KiB cell bitmap. It is dropped once the nine light tasks around it have
// taken it (see `get`), so a real flight keeps six or seven hundred at once;
// the cap of 1024, evicting oldest first, is only reached by a very wide front.
static CACHE: TerrainSideCache<LightBase> = TerrainSideCache::new(1024);

pub(crate) fn clear() {
    CACHE.clear();
}

/// 见 [`TerrainSideCache::release_stale`]。 / See [`TerrainSideCache::release_stale`].
pub(crate) fn release_stale() {
    CACHE.release_stale();
}

/// 这个配置用的光照段表：按世界绑定了生成数据的用世界自己那张，否则用进程表。
/// The light section table for this config: the world's own when generation data
/// is bound to the world, the process table otherwise.
fn world_cache(config: &WorldGenConfig) -> &TerrainSideCache<LightBase> {
    config
        .generation
        .as_ref()
        .map_or(&CACHE, |world| &world.light)
}

/// 这块地形转成的光照段，叠上 `own` 交出的这一柱自己的地物写，按地形快照共享
/// （同一版本从冷层解码出来的也共享）。`view_cell` 是 `(x, z)` 在这次光照视图里的
/// 格子（0..9）：周围 9 个光照任务都取过就删。`own` 只在表里没有时调用；同一配置、
/// 同一坐标的 `own` 必须总是同一组写（地物运行是配置和坐标的纯函数）。
///
/// The light sections of this terrain with the column's own feature writes from
/// `own` stacked, shared per terrain snapshot (copies of one version decoded
/// from the cold tier included). `view_cell` is `(x, z)`'s cell (0..9) in this
/// light view: the entry is dropped once all nine light tasks around it have
/// taken it. `own` runs only when the entry is missing; for one config and
/// position it must always yield the same writes (a feature run is a pure
/// function of config and position).
pub(super) fn get<'a>(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
    terrain: &Arc<GeneratedChunk>,
    view_cell: usize,
    own: impl FnOnce() -> &'a [BlockDelta],
) -> Result<Arc<LightBase>, String> {
    world_cache(config).get_or_compute_in_view(config, x, z, terrain, view_cell, || {
        let mut chunk = {
            let _scope = mc_bamboo_core::scope_profile::scope("light.base");
            LightChunk::from_layers(terrain.level_height(), &terrain.blocks)?
        };
        let _scope = mc_bamboo_core::scope_profile::scope("light.own_writes");
        let own_cells = chunk.stack_recording([own()]);
        Ok(LightBase { chunk, own_cells })
    })
}

/// 和 [`get`] 一样，但地形从地形缓存取（同 `cached_generate_chunk_with_structures`）。
/// 冷层里那个版本的光照段已经算好时直接用，不为它解码地形。
///
/// Like [`get`], with the terrain taken from the terrain cache (as
/// `cached_generate_chunk_with_structures` does). When the light sections of the
/// cold tier's version are already computed they are used without decoding the
/// terrain for them.
pub(super) fn get_cached<'a>(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
    view_cell: usize,
    own: impl FnOnce() -> &'a [BlockDelta],
) -> Result<Arc<LightBase>, String> {
    let beardifier = terrain_beardifier(config, x, z)?;
    let terrain = match peek_cached_terrain(config, x, z, beardifier.is_some()) {
        Some(CachedTerrain::Hot(terrain)) => terrain,
        Some(CachedTerrain::Cold(version)) => {
            if let Some(base) =
                world_cache(config).get_ready_in_view(config, x, z, version, view_cell)
            {
                return Ok(base);
            }
            cached_terrain_with(config, x, z, beardifier.as_ref())?
        }
        None => cached_terrain_with(config, x, z, beardifier.as_ref())?,
    };
    get(config, x, z, &terrain, view_cell, own)
}
