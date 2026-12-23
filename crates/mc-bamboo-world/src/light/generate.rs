//! 生成期光照：`ChunkStatusTasks.initializeLight` + `ChunkStatusTasks.light`。
//!
//! 官方生成区块时，`LIGHT` 这一步把中心区块和半径 1 的 8 个邻居（都跑完了
//! `FEATURES`）的方块交给 `LevelLightEngine`：先给每个有方块的段登记段状态
//! （`initializeLight`），再逐个点亮光源（`light` / `propagateLightSources`），
//! 最后把光照队列跑到底，中心区块柱里的天空光和方块光就是结果。
//!
//! 这里直接复用 [`super::LevelLight`]（也就是运行时光照引擎）下面那套已经和官方
//! 逐格对拍过的 `Engines` / `LightStorage` / `SkyLightEngine` / `BlockLightEngine`，
//! 用同一段序列在一小片真实地形上从零算一遍，取出中心柱的 26×2 段。视图之外的
//! 位置按全空气读（天空光 15、方块光 0），和生成区边界一致；光最多走 15 格，
//! 所以中心柱的结果只取决于它和半径 1 的邻居，外面补什么都不会传进来。
//!
//! Generation-time light: `ChunkStatusTasks.initializeLight` + `light`. Vanilla
//! hands the center chunk and its radius-1 neighbors (all past `FEATURES`) to the
//! `LevelLightEngine`, registers non-empty sections, propagates light sources,
//! and runs the light queue to completion. This reuses the very same engine that
//! the runtime (and the `light` oracle) validates against vanilla, driving the
//! same sequence over a small patch of real terrain and reading the center
//! column's 26×2 light sections. Positions outside the view read as air (sky 15,
//! block 0), matching the generation boundary; light travels at most 15 blocks,
//! so only the center and its radius-1 neighbors can affect its result.

use std::{
    cell::Cell,
    collections::{BTreeMap, VecDeque},
};

use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer};

use crate::{LevelHeight, chunk::Chunk, store::ChunkMap};

use super::{Chunks, DataLayer, Engines, LightStorage};

/// 生成期算出的一柱光照：天空光、方块光各 [`LevelHeight::light_section_count`] 段
/// （主世界 26 段），`None` 表示官方不存这一段（`DataLayer::Filled(0)` 和它是两回事）。
/// 没有天空光的维度天空光全是 `None`。
///
/// Generation-time light for one column: sky and block layers, each
/// `light_section_count` sections (26 in the overworld); `None` means vanilla
/// stores no data layer for that section (distinct from `DataLayer::Filled(0)`).
/// Without sky light every sky section is `None`.
#[derive(Debug, Clone)]
pub struct GeneratedLight {
    pub sky: Vec<Option<DataLayer>>,
    pub block: Vec<Option<DataLayer>>,
}

/// 从中心和其邻居的最终方块，算出中心柱生成期的光照。
///
/// `chunks` 至少要有中心加半径 1 的 8 个邻居（3×3）。每个 [`Chunk`] 必须已经
/// 算好天空光源表（`Chunk::initialize_light_sources`，`ChunkColumn::from_parts`
/// 会自动算）。纯函数：同样的输入总是同样的输出，不碰世界状态。
///
/// Compute the center column's generation-time light from the final blocks of
/// the center and its neighbors. `chunks` needs at least the 3×3 around
/// `center`; every [`Chunk`] must have its sky-light sources computed
/// (`ChunkColumn::from_parts` does this). Pure: no world state, deterministic.
pub fn generate_light(center: ChunkPos, chunks: &BTreeMap<ChunkPos, Chunk>) -> GeneratedLight {
    light_of(center, chunks.clone(), LevelHeight::OVERWORLD, true)
}

/// 和 [`generate_light`] 相同，但区块是 `height` 高的维度里的，`has_skylight` 为假时
/// 和官方一样不算天空光（天空光全是 `None`）。每个区块的高度都必须是 `height`。
///
/// Like [`generate_light`] for chunks of a dimension `height` tall; without sky
/// light (`has_skylight` false) no sky light is computed, like vanilla. Every
/// chunk must have this height.
pub fn generate_light_in(
    center: ChunkPos,
    chunks: &BTreeMap<ChunkPos, Chunk>,
    height: LevelHeight,
    has_skylight: bool,
) -> Result<GeneratedLight, String> {
    if chunks.values().any(|chunk| chunk.height() != height) {
        return Err("a chunk has a different world height".to_owned());
    }
    Ok(light_of(center, chunks.clone(), height, has_skylight))
}

/// 和 [`generate_light`] 相同，但直接读世界生成的逐层方块，不先组装完整的 [`Chunk`]。
///
/// 每一项是一个区块的位置和它自下而上 [`crate::WORLD_HEIGHT`] 层主世界方块（每层 256 格、
/// 下标 `x * 16 + z`，即 `GeneratedChunk.blocks` 的布局）。光引擎只读段方块、段计数和
/// 天空光源表，这里只建这些（[`Chunk::for_light`]），省掉调色板往返、四张高度图和
/// 方块实体扫描；同一份方块的结果和 [`generate_light`] 逐位相同。
///
/// Same as [`generate_light`], but reads worldgen block layers directly instead
/// of fully assembled [`Chunk`]s. Each entry is a chunk position and its
/// [`crate::WORLD_HEIGHT`] layers bottom-up (256 cells each, indexed
/// `x * 16 + z`, the `GeneratedChunk.blocks` layout). The light engine only
/// reads section blocks, section counts and sky-light sources, so only those are
/// built ([`Chunk::for_light`]), skipping the palette round trip, the four
/// heightmaps and the block-entity scan; for the same blocks the result is
/// bit-identical to [`generate_light`].
pub fn generate_light_from_layers(
    center: ChunkPos,
    columns: &[(ChunkPos, &[Vec<u16>])],
) -> Result<GeneratedLight, String> {
    generate_light_from_layers_in(center, columns, LevelHeight::OVERWORLD, true)
}

/// 和 [`generate_light_from_layers`] 相同，但方块是 `height` 高的维度里的（每柱
/// `height.height()` 层），`has_skylight` 为假时不算天空光。下界和末地的生成期光照走这里。
///
/// Like [`generate_light_from_layers`] for a dimension `height` tall (each
/// column has `height.height()` layers); no sky light when `has_skylight` is
/// false. Nether and end generation light goes through here.
pub fn generate_light_from_layers_in(
    center: ChunkPos,
    columns: &[(ChunkPos, &[Vec<u16>])],
    height: LevelHeight,
    has_skylight: bool,
) -> Result<GeneratedLight, String> {
    let convert_scope = mc_bamboo_core::scope_profile::scope("light.for_light");
    let mut chunks = BTreeMap::new();
    for &(pos, layers) in columns {
        chunks.insert(pos, Chunk::for_light(height, layers)?);
    }
    drop(convert_scope);
    Ok(light_of(center, chunks, height, has_skylight))
}

/// 生成期光照的一块输入：方块段、段计数和天空光源表，也就是光引擎会读的全部。
///
/// 同一块地形会出现在 9 个相邻区块的光照视图里，每个视图只在它上面叠不同的一小批
/// 地物写。把地形转成段是整块扫描（每块约 10 万格），所以转一次留着，各视图克隆它
/// （段是压缩的，几十 KB）再用 [`with_writes`](Self::with_writes) 叠上自己的写。
/// 叠完的结果和「先把写叠到逐层方块上、再整块转」读出来的每一格、每段计数、
/// 天空光源表都相同，所以光照结果也逐位相同。
///
/// One chunk of generation-light input: section blocks, section counts and the
/// sky-light sources, which is everything the light engine reads. A terrain chunk
/// appears in the light views of nine neighbouring chunks, each stacking a
/// different small batch of feature writes on it. Converting terrain to sections
/// scans the whole chunk (about 100k cells), so it is done once and kept; each
/// view clones it (sections are packed, a few dozen KB) and stacks its writes
/// with [`with_writes`](Self::with_writes). Every cell, section count and
/// sky-light source then reads the same as "fold the writes into the block
/// layers, convert the whole chunk", so the light is bit-identical too.
#[derive(Debug, Clone)]
pub struct LightChunk {
    chunk: Chunk,
}

impl LightChunk {
    /// 从世界生成的逐层方块建一块（布局同 [`generate_light_from_layers_in`]）。
    ///
    /// Build one from worldgen block layers (layout as in
    /// [`generate_light_from_layers_in`]).
    pub fn from_layers(height: LevelHeight, layers: &[Vec<u16>]) -> Result<Self, String> {
        Ok(Self {
            chunk: Chunk::for_light(height, layers)?,
        })
    }

    /// 克隆这一块，再按顺序叠上几组方块写：每条是世界坐标 `(x, y, z, 状态 ID)`，`x` / `z`
    /// 只取区块内的低 4 位，世界高度之外的 `y` 忽略；同一格后写的覆盖先写的。
    ///
    /// Clone this chunk and stack groups of block writes in order. Each write is
    /// `(x, y, z, state id)` in world coordinates; only the low 4 bits of `x` and
    /// `z` are used, a `y` outside the world is ignored and a later write to a
    /// cell replaces an earlier one.
    #[must_use]
    pub fn with_writes<'a>(
        &self,
        groups: impl IntoIterator<Item = &'a [(i32, i32, i32, u32)]>,
    ) -> Self {
        let mut light = self.clone_for_writes();
        light.stack(groups, |_| true);
        light
    }

    /// 在这一块上就地叠几组写（规则同 [`with_writes`](Self::with_writes)），交回写到过的
    /// 世界高度之内的格子。
    ///
    /// Stack groups of writes on this chunk in place (rules as in
    /// [`with_writes`](Self::with_writes)) and return the cells inside the world
    /// they wrote.
    pub fn stack_recording<'a>(
        &mut self,
        groups: impl IntoIterator<Item = &'a [(i32, i32, i32, u32)]>,
    ) -> WrittenCells {
        let mut written = WrittenCells::new(self.chunk.height());
        self.stack(groups, |cell| {
            written.insert(cell);
            true
        });
        written
    }

    /// 和 [`with_writes`](Self::with_writes) 相同，但落在 `skip` 里的写不叠。
    ///
    /// 用法：一块的写里有一组最后叠、优先级最高（`skip` 记的就是它写到的格子）。先用
    /// [`stack_recording`](Self::stack_recording) 把那一组叠上留着，各视图再叠前面
    /// 那些组、跳过它写到的格子：那些格子最后反正是它写的值，其余格子它不碰，所以每一格、
    /// 每段计数和天空光源表都和按原顺序全部叠一遍相同。
    ///
    /// Like [`with_writes`](Self::with_writes), skipping writes to cells in
    /// `skip`. Use: when one group is stacked last and wins (`skip` holds the
    /// cells it wrote), stack it once with
    /// [`stack_recording`](Self::stack_recording) and keep the result; each view
    /// then stacks the earlier groups and skips those cells. They end up with
    /// that group's value anyway and it leaves every other cell alone, so every
    /// cell, section count and the sky-light sources equal stacking all groups
    /// in the original order.
    #[must_use]
    pub fn with_writes_except<'a>(
        &self,
        groups: impl IntoIterator<Item = &'a [(i32, i32, i32, u32)]>,
        skip: &WrittenCells,
    ) -> Self {
        let mut light = self.clone_for_writes();
        light.stack(groups, |cell| !skip.contains(cell));
        light
    }

    fn clone_for_writes(&self) -> Self {
        let _scope = mc_bamboo_core::scope_profile::scope("light.clone_base");
        self.clone()
    }

    /// 按顺序叠写，`keep` 对每条世界高度之内的写（按格子下标）说叠不叠；叠过就重算
    /// 天空光源表。
    ///
    /// Stack writes in order; `keep` decides per write inside the world (by cell
    /// index) whether it applies. The sky-light sources are recomputed when any
    /// write applied.
    fn stack<'a>(
        &mut self,
        groups: impl IntoIterator<Item = &'a [(i32, i32, i32, u32)]>,
        mut keep: impl FnMut(usize) -> bool,
    ) {
        let height = self.chunk.height();
        let mut changed = false;
        let edit_scope = mc_bamboo_core::scope_profile::scope("light.edits");
        let mut hint = 0;
        for group in groups {
            for &(x, y, z, state) in group {
                if height.contains(y) {
                    let (x, z) = ((x & 15) as usize, (z & 15) as usize);
                    if keep(WrittenCells::index(height, x, y, z)) {
                        self.chunk.set_block_for_light(x, y, z, state, &mut hint);
                        changed = true;
                    }
                }
            }
        }
        drop(edit_scope);
        if changed {
            // 天空光源表只由方块决定：整张重算，和整块转换时算的一样。
            // Sky-light sources depend on the blocks alone: recompute the table,
            // exactly as a whole-chunk conversion does.
            let _scope = mc_bamboo_core::scope_profile::scope("light.sky_sources");
            self.chunk.initialize_light_sources();
        }
    }

    /// 这一块里的一个方块，测试和对拍核对用。
    ///
    /// One block of this chunk, for tests and audits.
    pub fn block(&self, x: usize, y: i32, z: usize) -> u32 {
        self.chunk.block(x, y, z)
    }
}

/// 一块里被写到过的格子，一格一位，自下而上每层 256 位（层内下标 `x * 16 + z`）。
///
/// The cells of one chunk that were written, one bit each, 256 bits per layer
/// bottom-up (index `x * 16 + z` within a layer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenCells {
    bits: Box<[u64]>,
}

impl WrittenCells {
    fn new(height: LevelHeight) -> Self {
        Self {
            bits: vec![0; height.height() as usize * 4].into_boxed_slice(),
        }
    }

    /// `y` 必须在世界高度之内。
    /// `y` must be inside the world.
    fn index(height: LevelHeight, x: usize, y: i32, z: usize) -> usize {
        (y - height.min_y()) as usize * 256 + x * 16 + z
    }

    fn insert(&mut self, cell: usize) {
        self.bits[cell / 64] |= 1 << (cell % 64);
    }

    fn contains(&self, cell: usize) -> bool {
        self.bits[cell / 64] & (1 << (cell % 64)) != 0
    }

    /// 记下的格子数。
    /// The number of cells recorded.
    pub fn len(&self) -> usize {
        self.bits
            .iter()
            .map(|word| word.count_ones() as usize)
            .sum()
    }

    pub fn is_empty(&self) -> bool {
        self.bits.iter().all(|&word| word == 0)
    }
}

/// 和 [`generate_light_from_layers_in`] 相同，但输入是已经转好的 [`LightChunk`]。
/// 每一块的高度都必须是 `height`。
///
/// Like [`generate_light_from_layers_in`] for chunks already converted to
/// [`LightChunk`]. Every chunk must have the height `height`.
pub fn generate_light_from_light_chunks(
    center: ChunkPos,
    columns: Vec<(ChunkPos, LightChunk)>,
    height: LevelHeight,
    has_skylight: bool,
) -> Result<GeneratedLight, String> {
    if columns
        .iter()
        .any(|(_, light)| light.chunk.height() != height)
    {
        return Err("a chunk has a different world height".to_owned());
    }
    let chunks = columns
        .into_iter()
        .map(|(pos, light)| (pos, light.chunk))
        .collect();
    Ok(light_of(center, chunks, height, has_skylight))
}

type LightQueue = VecDeque<(BlockPos, u64)>;

thread_local! {
    static BLOCK_QUEUE: Cell<LightQueue> = const { Cell::new(VecDeque::new()) };
    static SKY_QUEUE: Cell<LightQueue> = const { Cell::new(VecDeque::new()) };
}

/// 基准在任务全部结束后按工作区计量释放的字节。
/// The benchmark measures bytes released per workspace after all jobs finish.
#[cfg(feature = "pipeline-bench")]
#[doc(hidden)]
pub fn release_light_workspace() {
    BLOCK_QUEUE.take();
    SKY_QUEUE.take();
}

// 每层最多留 32768 项，避免偶发大批光源抬高工作线程常驻内存。
// Keep at most 32768 entries per layer so an unusually large batch does not pin memory.
fn recycle_queue(queue: LightQueue) -> LightQueue {
    debug_assert!(queue.is_empty());
    if queue.capacity() <= 32768 {
        queue
    } else {
        VecDeque::new()
    }
}

/// 几个入口共用的计算；`chunks` 按位置顺序装进 `ChunkMap`，遍历顺序因此和入口无关。
///
/// Shared core of the entry points; `chunks` enters the `ChunkMap` in position
/// order, so the iteration order does not depend on the entry point.
fn light_of(
    center: ChunkPos,
    chunks: BTreeMap<ChunkPos, Chunk>,
    height: LevelHeight,
    has_skylight: bool,
) -> GeneratedLight {
    // 视图之外读成全空气：`Chunk::empty` 的天空光源表默认就是「整列都通到天」。
    // Positions outside the view read as all-air; `Chunk::empty` already has a
    // default sky-source table meaning "open sky for the whole column".
    let air = Chunk::empty_in(height, 0);
    let mut edited: ChunkMap<Chunk> = ChunkMap::default();
    for (pos, chunk) in chunks {
        edited.insert(pos, chunk);
    }
    let view = Chunks::new(&air, &edited);

    let empty = |layer| LightStorage::for_generation(layer, height);
    let mut engines = Engines::new(
        has_skylight.then(|| empty(LightLayer::Sky)),
        empty(LightLayer::Block),
    );

    // `ChunkStatusTasks.initializeLight`：登记每个区块里非空段的状态。
    // Register every non-empty section's state, like `initializeLight`.
    let init_scope = mc_bamboo_core::scope_profile::scope("light.initialize");
    for (pos, chunk) in &edited {
        engines.initialize_chunk(chunk, *pos);
    }
    drop(init_scope);
    let run_scope = mc_bamboo_core::scope_profile::scope("light.initialize_run");
    engines.run_light_updates(&view);
    drop(run_scope);

    // `ChunkStatusTasks.light`：逐个点亮光源（先方块光后天空光），再跑到底。
    // `light`: propagate sources (block then sky), then drain the queue.
    engines.block.increase = BLOCK_QUEUE.take();
    if let Some(sky) = &mut engines.sky {
        sky.increase = SKY_QUEUE.take();
    }
    let sources_scope = mc_bamboo_core::scope_profile::scope("light.sources");
    for &pos in edited.keys() {
        engines.propagate_light_sources(&view, pos);
    }
    drop(sources_scope);
    let run_scope = mc_bamboo_core::scope_profile::scope("light.run");
    engines.block.run_generation_increases(&view, center);
    if let Some(sky) = &mut engines.sky {
        sky.run_generation_increases(&view, center);
        SKY_QUEUE.set(recycle_queue(std::mem::take(&mut sky.increase)));
    }
    BLOCK_QUEUE.set(recycle_queue(engines.block.increase));
    drop(run_scope);
    let _scope = mc_bamboo_core::scope_profile::scope("light.extract");

    let sky = match &engines.sky {
        Some(sky) => sky.storage.column_at(center).lit().into_layers(height),
        None => vec![None; height.light_section_count()],
    };
    let block = engines
        .block
        .storage
        .column_at(center)
        .lit()
        .into_layers(height);
    GeneratedLight { sky, block }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MIN_Y, flat, store::ChunkStore};

    /// 把生成期光照装进一个真正的 `ChunkColumn`，读 `light_value` 时会走官方
    /// 「`None` 段向上找」的天空光回退，和游戏交付的盒子完全一致。
    /// Install generated light into a real `ChunkColumn` so `light_value` applies
    /// the same `None`-section sky fallback as the delivered box.
    fn column_of_light(generated: &GeneratedLight) -> crate::column::ChunkColumn {
        let mut store = ChunkStore::flat();
        let base = store
            .take_column(ChunkPos::new(0, 0))
            .expect("flat light settled");
        let mut parts = crate::column::ChunkColumnParts::read_from(&base);
        parts.light = [generated.sky.clone(), generated.block.clone()];
        parts.light_on = true;
        crate::column::ChunkColumn::from_parts(parts).expect("valid column parts")
    }

    /// 全超平坦地形：生成期从零算的中心光，必须和运行时模板引擎
    /// （`ChunkStore::flat`，`light` oracle 已和官方逐格对拍过）逐格相同。
    /// On flat terrain, generation-from-scratch light must match the runtime
    /// template engine (already validated against vanilla) cell by cell.
    #[test]
    fn flat_terrain_matches_the_template_engine() {
        let mut chunks = BTreeMap::new();
        for x in -1..=1 {
            for z in -1..=1 {
                let mut chunk = flat::generate_chunk();
                chunk.initialize_light_sources();
                chunks.insert(ChunkPos::new(x, z), chunk);
            }
        }
        let generated = generate_light(ChunkPos::new(0, 0), &chunks);
        // 地面上方第一个完整段已逐格写入满天空光，必须有实际的字节数组。
        // The first full section above ground must contain materialized full skylight.
        assert!(
            matches!(generated.sky[2].as_ref(), Some(DataLayer::Data(data)) if data.bytes().iter().all(|&b| b == 0xff))
        );
        let ours = column_of_light(&generated);

        let store = ChunkStore::flat();
        for layer in [LightLayer::Sky, LightLayer::Block] {
            for world_y in MIN_Y..MIN_Y + 384 {
                for z in 0..16 {
                    for x in 0..16 {
                        let pos = BlockPos::new(x, world_y, z);
                        assert_eq!(
                            store.light_value(layer, pos),
                            ours.light_value(layer, pos),
                            "{layer:?} at ({x},{world_y},{z})"
                        );
                    }
                }
            }
        }
    }

    /// 一个很小的确定性随机数，免得测试依赖外部 crate。
    /// A tiny deterministic generator so the test needs no external crate.
    fn next(state: &mut u64) -> u64 {
        *state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        *state >> 33
    }

    /// 「转一次地形、克隆后叠写」和「先把写叠到逐层方块上再整块转」逐格、逐段计数、
    /// 天空光源表都相同，算出来的中心光照也逐段相同。写里有挡光的、发光的、空气
    /// （挖掉地形、把一整段挖空）、同一格写两次的，也有世界高度之外的。
    ///
    /// "Convert the terrain once, clone and stack writes" equals "fold the writes
    /// into the block layers, then convert" cell by cell, in every section count
    /// and in the sky-light sources, and the center light matches section by
    /// section. The writes include opaque blocks, emitters, air (digging terrain
    /// and emptying a whole section), repeated cells and positions outside the
    /// world.
    #[test]
    fn stacked_writes_match_a_whole_chunk_conversion() {
        let height = LevelHeight::OVERWORLD;
        let layers_of = |chunk: &Chunk| -> Vec<Vec<u16>> {
            (height.min_y()..height.top_y())
                .map(|y| {
                    let mut layer = vec![0; 256];
                    for x in 0..16 {
                        for z in 0..16 {
                            layer[x * 16 + z] = mc_bamboo_data::state_cell(chunk.block(x, y, z));
                        }
                    }
                    layer
                })
                .collect()
        };
        let terrain = layers_of(&flat::generate_chunk());
        let states = [
            mc_bamboo_data::blocks::AIR,
            mc_bamboo_data::blocks::STONE,
            mc_bamboo_data::blocks::GLASS,
            mc_bamboo_data::blocks::GLOWSTONE,
            mc_bamboo_data::blocks::OAK_LEAVES,
            mc_bamboo_data::blocks::WATER,
        ];
        let mut seed = 20_261_204_u64;
        let mut positions = Vec::new();
        let mut folded = Vec::new();
        let mut stacked = Vec::new();
        let mut split_view = Vec::new();
        for x in -1..=1 {
            for z in -1..=1 {
                // 三组写：前两组随机，第三组把最底下一段整段挖空，再往世界外写两条。
                // Three groups: two random ones, then one emptying the bottom
                // section and writing twice outside the world.
                let mut groups: Vec<Vec<(i32, i32, i32, u32)>> = Vec::new();
                for _ in 0..2 {
                    let mut group = Vec::new();
                    for _ in 0..400 {
                        let wx = x * 16 + (next(&mut seed) % 16) as i32;
                        let wz = z * 16 + (next(&mut seed) % 16) as i32;
                        let wy = MIN_Y + (next(&mut seed) % 40) as i32;
                        let state = states[(next(&mut seed) % states.len() as u64) as usize];
                        group.push((wx, wy, wz, state));
                    }
                    groups.push(group);
                }
                let mut dig = Vec::new();
                if (x + z) % 2 == 0 {
                    for y in MIN_Y..MIN_Y + 16 {
                        for dx in 0..16 {
                            for dz in 0..16 {
                                dig.push((x * 16 + dx, y, z * 16 + dz, states[0]));
                            }
                        }
                    }
                }
                dig.push((x * 16, height.top_y(), z * 16, states[1]));
                dig.push((x * 16, MIN_Y - 1, z * 16, states[3]));
                groups.push(dig);

                let mut layers = terrain.clone();
                for group in &groups {
                    for &(wx, wy, wz, state) in group {
                        if let Some(layer) = usize::try_from(wy - MIN_Y)
                            .ok()
                            .and_then(|index| layers.get_mut(index))
                        {
                            layer[(wx & 15) as usize * 16 + (wz & 15) as usize] =
                                mc_bamboo_data::state_cell(state);
                        }
                    }
                }
                let base = LightChunk::from_layers(height, &terrain).unwrap();
                let light = base.with_writes(groups.iter().map(Vec::as_slice));
                // 最后一组先叠上留着，再叠前两组、跳过它写到的格子。
                // Stack the last group first and keep it, then the first two
                // skipping the cells it wrote.
                let mut last_first = base.clone();
                let written = last_first.stack_recording([groups[2].as_slice()]);
                assert_eq!(written.len(), groups[2].len() - 2);
                let split =
                    last_first.with_writes_except(groups[..2].iter().map(Vec::as_slice), &written);
                let whole = Chunk::for_light(height, &layers).unwrap();
                for y in height.min_y()..height.top_y() {
                    for dx in 0..16 {
                        for dz in 0..16 {
                            assert_eq!(light.block(dx, y, dz), whole.block(dx, y, dz));
                            assert_eq!(split.block(dx, y, dz), whole.block(dx, y, dz));
                        }
                    }
                }
                for ((a, b), c) in light
                    .chunk
                    .sections()
                    .iter()
                    .zip(whole.sections())
                    .zip(split.chunk.sections())
                {
                    assert_eq!(a.is_empty(), b.is_empty());
                    assert_eq!(c.block_count(), b.block_count());
                }
                assert_eq!(light.chunk.sky_light_sources(), whole.sky_light_sources());
                assert_eq!(split.chunk.sky_light_sources(), whole.sky_light_sources());
                split_view.push(split);
                // 没叠写的那一份没被改动。
                // The base the writes were stacked on is unchanged.
                assert_eq!(base.block(0, MIN_Y, 0), u32::from(terrain[0][0]));
                positions.push(ChunkPos::new(x, z));
                folded.push(layers);
                stacked.push(light);
            }
        }
        let columns: Vec<(ChunkPos, &[Vec<u16>])> = positions
            .iter()
            .copied()
            .zip(folded.iter().map(Vec::as_slice))
            .collect();
        let expected = generate_light_from_layers(ChunkPos::new(0, 0), &columns).unwrap();
        let actual = generate_light_from_light_chunks(
            ChunkPos::new(0, 0),
            positions.iter().copied().zip(stacked).collect(),
            height,
            true,
        )
        .unwrap();
        assert_eq!(actual.sky, expected.sky);
        assert_eq!(actual.block, expected.block);
        let split = generate_light_from_light_chunks(
            ChunkPos::new(0, 0),
            positions.into_iter().zip(split_view).collect(),
            height,
            true,
        )
        .unwrap();
        assert_eq!(split.sky, expected.sky);
        assert_eq!(split.block, expected.block);
        assert!(
            expected
                .block
                .iter()
                .flatten()
                .any(|layer| *layer != DataLayer::Filled(0)),
            "the sample must contain block light"
        );
    }

    #[test]
    fn generation_block_light_matches_full_propagation_at_cutoff() {
        use mc_bamboo_data::blocks;
        let height = LevelHeight::OVERWORLD;
        let air = Chunk::empty(0);
        let center = ChunkPos::new(-2, 1);
        let mut chunks = ChunkMap::default();
        let mut seed = 73;
        for x in -3..=-1 {
            for z in 0..=2 {
                let mut chunk = air.clone();
                for y in 0..32 {
                    for dz in 0..16 {
                        for dx in 0..16 {
                            let state = match next(&mut seed) % 23 {
                                0 => blocks::GLOWSTONE,
                                1 => blocks::WATER,
                                2 => blocks::TORCH,
                                3 => blocks::MAGMA_BLOCK,
                                4..=7 => blocks::STONE,
                                _ => blocks::AIR,
                            };
                            chunk.set_block_for_light(dx, y, dz, state, &mut 0);
                        }
                    }
                }
                if (x, z) == (-3, 1) {
                    chunk.set_block_for_light(2, 52, 7, blocks::GLOWSTONE, &mut 0);
                }
                chunks.insert(ChunkPos::new(x, z), chunk);
            }
        }
        let view = Chunks::new(&air, &chunks);
        let run = |clipped| {
            let mut engines = Engines::new(
                None,
                LightStorage::for_generation(LightLayer::Block, height),
            );
            for (&pos, chunk) in &chunks {
                engines.initialize_chunk(chunk, pos);
            }
            engines.run_light_updates(&view);
            for &pos in chunks.keys() {
                engines.propagate_light_sources(&view, pos);
            }
            if clipped {
                engines.block.run_generation_increases(&view, center);
            } else {
                engines.run_light_updates(&view);
            }
            engines
                .block
                .storage
                .column_at(center)
                .lit()
                .into_layers(height)
        };
        let expected = run(false);
        assert_eq!(expected[8].as_ref().unwrap().get(0, 4, 7), 1);
        assert_eq!(expected, run(true));
    }

    #[test]
    fn generation_sky_matches_full_propagation_with_and_without_gaps() {
        use mc_bamboo_data::blocks;
        let height = LevelHeight::OVERWORLD;
        let air = Chunk::empty(0);
        let center = ChunkPos::new(0, 0);
        for (floor, gaps) in [(-16, false), (-64, true)] {
            let mut chunks = ChunkMap::default();
            for cx in -1..=1 {
                for cz in -1..=1 {
                    let mut chunk = air.clone();
                    for x in 0..16 {
                        for z in 0..16 {
                            chunk.set_block_for_light(x, floor, z, blocks::STONE, &mut 0);
                            // 屋檐外最后一列到中心柱有十四步，亮度恰好剩一。
                            // The last exposed column is fourteen steps from the center.
                            if cx != -1 || x > 2 {
                                chunk.set_block_for_light(x, 0, z, blocks::STONE, &mut 0);
                            }
                        }
                    }
                    if gaps && cx == 0 && cz == 0 {
                        // 中心柱在相邻空段的高度仍存光，覆盖跨段写入的情况。
                        // Keep storage opposite an empty neighbor section to exercise gap writes.
                        chunk.set_block_for_light(8, -32, 8, blocks::STONE, &mut 0);
                    }
                    chunk.initialize_light_sources();
                    chunks.insert(ChunkPos::new(cx, cz), chunk);
                }
            }
            let view = Chunks::new(&air, &chunks);
            let run = |clipped| {
                let mut engines = Engines::new(
                    Some(LightStorage::for_generation(LightLayer::Sky, height)),
                    LightStorage::for_generation(LightLayer::Block, height),
                );
                for (&pos, chunk) in &chunks {
                    engines.initialize_chunk(chunk, pos);
                }
                engines.run_light_updates(&view);
                for &pos in chunks.keys() {
                    engines.propagate_light_sources(&view, pos);
                }
                let sky = engines.sky.as_mut().unwrap();
                assert_eq!(sky.storage.has_generation_gaps(), gaps);
                if clipped {
                    sky.run_generation_increases(&view, center);
                } else {
                    sky.run_light_updates(&view, &mut 0, usize::MAX);
                }
                sky.storage.column_at(center).lit().into_layers(height)
            };
            let full = run(false);
            assert_eq!(full[4].as_ref().unwrap().get(0, 15, 7), 1);
            assert_eq!(full, run(true));
        }
    }

    #[test]
    fn generation_reuses_only_drained_bounded_light_queues() {
        let pos = ChunkPos::new(0, 0);
        let mut chunk = flat::generate_chunk();
        chunk.set_block(5, 2, 5, mc_bamboo_data::blocks::GLOWSTONE);
        chunk.initialize_light_sources();
        let chunks = BTreeMap::from([(pos, chunk)]);
        let expected = generate_light(pos, &chunks);
        for queue in [&BLOCK_QUEUE, &SKY_QUEUE] {
            let drained = queue.take();
            assert!(drained.is_empty());
            assert!(drained.capacity() > 0);
            queue.set(drained);
        }
        let again = generate_light(pos, &chunks);
        assert_eq!(again.sky, expected.sky);
        assert_eq!(again.block, expected.block);
        assert_eq!(recycle_queue(VecDeque::with_capacity(65536)).capacity(), 0);
    }

    /// 结果是纯函数：同一输入连跑两遍逐段相同。
    /// Pure: two runs on the same input produce identical layers.
    #[test]
    fn generation_light_is_deterministic() {
        let mut chunks = BTreeMap::new();
        for x in -1..=1 {
            for z in -1..=1 {
                chunks.insert(ChunkPos::new(x, z), flat::generate_chunk());
            }
        }
        let a = generate_light(ChunkPos::new(0, 0), &chunks);
        let b = generate_light(ChunkPos::new(0, 0), &chunks);
        assert_eq!(a.sky, b.sky);
        assert_eq!(a.block, b.block);
    }
}
