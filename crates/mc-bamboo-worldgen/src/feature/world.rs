//! `FeatureChunks` 的读写视图：一个纯内存的 3×3 `WorldGenLevel`。
//!
//! 读写范围照 `WorldGenRegion`（`writeRadius = 1`）：3×3 之外的写直接丢弃，
//! 读超出会抛错（对拍时那意味着地物访问了我们没准备的区块）。
//!
//! 另有一种实时模式（[`FeatureWorld::live`]）：读写都转给正在跑的世界，官方在随机刻和
//! 骨粉里直接拿 `ServerLevel` 当 `WorldGenLevel` 用的就是这种，见 [`super::live`]。
//!
//! There is also a live mode ([`FeatureWorld::live`]): reads and writes go to the running
//! world, the way vanilla hands its `ServerLevel` to a feature as the `WorldGenLevel` from
//! random ticks and bone meal, see [`super::live`].

use std::collections::BTreeMap;

use mc_bamboo_data::{facts, state_facts};

use super::{
    CENTER, ChunkBlocks, ChunkLayers, FeatureChunks, FeatureResult, Heightmaps,
    heightmap::is_opaque, live::LiveLevel,
};

/// `(世界坐标, 方块实体 nbt)` 列表，结构放置和 `FeatureResult` 共用。
///
/// `(world position, block-entity nbt)` list shared by structure placement and
/// `FeatureResult`.
pub type BlockEntityList = Vec<((i32, i32, i32), mc_bamboo_nbt::Tag)>;

/// `Block.UPDATE_KNOWN_SHAPE`：生成期带这一位的写不记 `getPostProcessPos`。
///
/// `Block.UPDATE_KNOWN_SHAPE`: generation writes with this bit skip `getPostProcessPos`.
const UPDATE_KNOWN_SHAPE: u32 = 16;
/// `Feature.setBlock` / `setBlockAndUpdate` 的标志 3（`UPDATE_ALL`）。
///
/// The flags 3 (`UPDATE_ALL`) of `Feature.setBlock` / `setBlockAndUpdate`.
const LIVE_DEFAULT_FLAGS: u32 = 3;
/// 树的所有写（树干、树根、树叶、装饰、`updateLeaves`）都是 19。
///
/// Every tree write (trunk, roots, foliage, decorations, `updateLeaves`) uses 19.
const TREE_FLAGS: u32 = 19;

type HeightFallback<'a> = &'a dyn Fn(HeightmapKind, i32, i32) -> i32;
type BlockFallback<'a> = &'a dyn Fn(i32, i32, i32) -> Option<u32>;

/// 3×3 世界生成空间的读写接口。
///
/// Read and write view of a 3×3 world generation area.
pub struct FeatureWorld<'a> {
    pub(super) candidates: super::placement::CandidateBuffers,
    pub center_x: i32,
    pub center_z: i32,
    pub min_y: i32,
    pub height: i32,
    /// `WorldGenRegion.getSeaLevel()`，来自 `NoiseGeneratorSettings.seaLevel()`。
    ///
    /// `WorldGenRegion.getSeaLevel()`, from `NoiseGeneratorSettings.seaLevel()`.
    pub sea_level: i32,
    /// `level.getSeed()`：世界种子，晶洞这类固定参数噪声要用。
    ///
    /// `level.getSeed()`: the world seed, needed by fixed-parameter noises such as the geode.
    pub seed: i64,
    /// 9 个区块的可写方块；中心在 [`CENTER`]。
    pub blocks: [ChunkLayers<'a>; 9],
    /// 只读的 quart 群系格。
    pub biomes: &'a [Vec<Vec<u32>>; 9],
    /// primed 高度图（terrain 阶段算好的）；`set_block_with_heightmaps` 会按
    /// `Heightmap.update` 增量更新四种 FINAL 类型。拥有一份可变拷贝，不借用输入，
    /// 后续 feature 才能读到更新后的值。
    ///
    /// Primed heightmaps, owned so `set_block_with_heightmaps` can update the four
    /// FINAL types incrementally via `Heightmap.update`; later features read the
    /// updated values.
    pub heights: [Heightmaps; 9],
    height_fallback: Option<HeightFallback<'a>>,
    block_fallback: Option<BlockFallback<'a>>,
    extra_blocks: BTreeMap<(i32, i32, i32), u32>,
    /// 8 个邻居的写增量，中心不记（中心直接交回 `blocks[4]`）。
    pub deltas: [Vec<(i32, i32, i32, u32)>; 9],
    /// 累计的 `setBlock` 次数，结构放置统计用它算每种结构写过的方块数。
    /// Total `setBlock` calls; structure placement stats use the delta.
    pub write_count: usize,
    /// 写进去的方块实体 nbt，`(世界坐标, nbt)`，按写入顺序。`ChunkAccess` 在
    /// `setBlockState` 里会把旧方块实体丢掉，所以这里也是「最后写入者胜」。
    ///
    /// Block-entity nbt written into the world, `(world position, nbt)` in write order.
    /// `ChunkAccess.setBlockState` drops the old block entity, so the last writer wins
    /// here too.
    pub block_entities: BlockEntityList,
    /// 官方 `PostProcessing`：每段一个 packed short 列表，按 `markPosForPostProcessing`
    /// 的调用顺序追加。用世界坐标列表保存，写盘时再按 chunk/section 打包。
    ///
    /// Official `PostProcessing`: one packed-short list per section, appended in
    /// `markPosForPostProcessing` call order. Kept as world positions here and
    /// packed per chunk/section when encoding the save.
    pub post_processing: Vec<(i32, i32, i32)>,
    /// 生成期排下的计划刻，按先后，见 [`super::ticks`]。
    ///
    /// Ticks scheduled during generation, in call order, see [`super::ticks`].
    pub(super) ticks: Vec<super::ticks::GeneratedTick>,
    /// 结构件生成期放进世界的实体，按调用顺序。
    ///
    /// Entities added by structure pieces during generation, in call order.
    pub entities: Vec<super::GeneratedEntity>,
    /// 模板中待交给实时世界初始化的实体。
    /// Template entities awaiting initialization in the live level.
    pub template_entities: Vec<crate::structure::jigsaw::place::PlacedEntity>,
    /// 生成期放进世界的非生物实体，按调用顺序。
    /// Non-mob entities added during generation, in call order.
    pub object_entities: Vec<super::GeneratedObjectEntity>,
    /// 实时模式的世界；有它时上面的区块表都是空的，读写全走它。
    ///
    /// The live level in live mode; the chunk tables above are empty and every read and
    /// write goes through it.
    live: Option<Box<dyn LiveLevel + 'a>>,
    /// 维度有没有天空光（`DimensionType.hasSkyLight`）。只影响 FEATURES 阶段的亮度查询：
    /// 见 [`Self::features_raw_brightness`]。
    ///
    /// Whether the dimension has sky light (`DimensionType.hasSkyLight`); only the
    /// FEATURES-stage brightness query depends on it, see
    /// [`Self::features_raw_brightness`].
    has_skylight: bool,
    /// `WorldGenerationContext.of(level)`：生成器的高度范围（下界、末地只到 128 格），
    /// 不是区块高度。`HeightRangePredicate` 一类按它解析 `VerticalAnchor`。
    ///
    /// `WorldGenerationContext.of(level)`: the generator's height range (128 blocks in
    /// the nether and end), not the chunk height. `HeightRangePredicate` and friends
    /// resolve `VerticalAnchor`s against it.
    generation: super::provider::WorldGenerationContext,
}

/// 实时模式不用的 3×3 群系格。
///
/// The 3×3 biome cells live mode does not use.
static NO_BIOMES: [Vec<Vec<u32>>; 9] = [const { Vec::new() }; 9];

impl<'a> FeatureWorld<'a> {
    pub fn new(input: &'a FeatureChunks, sea_level: i32, seed: i64) -> Result<Self, String> {
        Self::with_blocks(input, input.blocks.each_ref(), sea_level, seed)
    }

    pub(super) fn with_blocks(
        input: &'a FeatureChunks,
        blocks: [&'a ChunkBlocks; 9],
        sea_level: i32,
        seed: i64,
    ) -> Result<Self, String> {
        if blocks.len() != 9 || input.biomes.len() != 9 || input.heights.len() != 9 {
            return Err("FeatureChunks must contain 9 chunks".to_owned());
        }
        let empty = || -> [Vec<(i32, i32, i32, u32)>; 9] { std::array::from_fn(|_| Vec::new()) };
        Ok(Self {
            center_x: input.center_x,
            center_z: input.center_z,
            min_y: input.min_y,
            height: input.height,
            sea_level,
            seed,
            blocks: blocks.map(ChunkLayers::new),
            biomes: &input.biomes,
            heights: input.heights,
            height_fallback: None,
            block_fallback: None,
            extra_blocks: BTreeMap::new(),
            deltas: empty(),
            write_count: 0,
            block_entities: Vec::new(),
            post_processing: input
                .post_processing
                .iter()
                .flat_map(|chunk| chunk.iter().copied())
                .collect(),
            ticks: Vec::new(),
            entities: Vec::new(),
            template_entities: Vec::new(),
            object_entities: Vec::new(),
            candidates: Default::default(),
            live: None,
            has_skylight: true,
            generation: super::provider::WorldGenerationContext {
                min_y: input.min_y,
                height: input.height,
                sea_level,
            },
        })
    }

    /// 设置 `WorldGenerationContext`；缺省等于区块高度和海平面（主世界两者相同）。
    ///
    /// Set the `WorldGenerationContext`; defaults to the chunk height and sea level
    /// (identical in the overworld).
    pub fn set_generation(&mut self, generation: super::provider::WorldGenerationContext) {
        self.generation = generation;
    }

    /// `WorldGenerationContext.of(level)`。
    pub fn generation(&self) -> super::provider::WorldGenerationContext {
        self.generation
    }

    /// 设置维度有没有天空光；缺省有（主世界、末地）。
    ///
    /// Set whether the dimension has sky light; defaults to yes (overworld, end).
    pub fn set_has_skylight(&mut self, has_skylight: bool) {
        self.has_skylight = has_skylight;
    }

    /// FEATURES 阶段的 `getRawBrightness(pos, 0)`：区块还没跑光照，方块光恒为 0；
    /// 有天空光的维度天空光引擎在这一列没有数据时返回 15，没有天空光的维度（下界）
    /// `LevelLightEngine` 的天空光引擎是 null，返回 0。
    ///
    /// `getRawBrightness(pos, 0)` during FEATURES: no light has run yet, so block light is
    /// 0; with sky light the sky engine returns 15 for a column without data, and in a
    /// dimension without sky light (the nether) the sky engine is null, giving 0.
    pub fn features_raw_brightness(&self) -> i32 {
        if self.has_skylight { 15 } else { 0 }
    }

    /// 实时模式：读写都转给 `level`，`min_y` / `height` / `sea_level` / `seed` 是那个世界的。
    /// 区块表、高度图和群系格都是空的，后处理标记和方块实体 nbt 不记。
    ///
    /// Live mode: reads and writes go to `level`, and `min_y` / `height` / `sea_level` /
    /// `seed` are that world's. The chunk tables, heightmaps and biome cells stay empty;
    /// post-processing marks and block-entity nbt are not recorded.
    pub(crate) fn live(
        level: Box<dyn LiveLevel + 'a>,
        min_y: i32,
        height: i32,
        sea_level: i32,
        seed: i64,
    ) -> Self {
        Self {
            center_x: 0,
            center_z: 0,
            min_y,
            height,
            sea_level,
            seed,
            blocks: std::array::from_fn(|_| ChunkLayers::new(const { &Vec::new() })),
            biomes: &NO_BIOMES,
            heights: [Heightmaps::new(min_y); 9],
            height_fallback: None,
            block_fallback: None,
            extra_blocks: BTreeMap::new(),
            deltas: std::array::from_fn(|_| Vec::new()),
            write_count: 0,
            block_entities: Vec::new(),
            post_processing: Vec::new(),
            ticks: Vec::new(),
            entities: Vec::new(),
            template_entities: Vec::new(),
            object_entities: Vec::new(),
            candidates: Default::default(),
            live: Some(level),
            has_skylight: true,
            generation: super::provider::WorldGenerationContext {
                min_y,
                height,
                sea_level,
            },
        }
    }

    /// 是不是实时模式。
    ///
    /// Whether this is live mode.
    pub fn is_live(&self) -> bool {
        self.live.is_some()
    }

    /// 实时模式下的世界。
    ///
    /// The live level in live mode.
    pub(crate) fn live_level(&mut self) -> Option<&mut (dyn LiveLevel + 'a)> {
        self.live.as_deref_mut()
    }

    /// 运行时放置可访问视图外已加载的区块。
    ///
    /// Let command placement access loaded chunks outside the view.
    pub fn with_live_chunks(
        mut self,
        height: HeightFallback<'a>,
        block: BlockFallback<'a>,
    ) -> Self {
        self.height_fallback = Some(height);
        self.block_fallback = Some(block);
        self
    }

    /// 交出结果。写增量里每一格只留最后一次写：一次地物运行可能把同一格写好几次
    /// （树叶先放成 `distance=7`，`updateLeaves` 再改成真实距离；藤蔓放下后又被
    /// `updateShapeAtEdge` 移除），邻居区块要的是最终状态。调用方之后把多个中心的增量
    /// 合到一起、按来源中心的固定先后落盘，那一步分不出同一中心内的先后，
    /// 所以必须在这里先收敛。
    ///
    /// Hand back the result. Each cell keeps only its last write: one feature run can
    /// write a cell several times (a leaf is placed with `distance=7` and `updateLeaves`
    /// then rewrites the real distance; a vine is placed and `updateShapeAtEdge` removes
    /// it), and the neighbour chunk needs the final state. The caller later merges
    /// several centres' deltas and applies them in a fixed center order, which cannot
    /// tell earlier from later within one center, so the collapse has to happen here.
    pub fn finish(self, unsupported: bool) -> FeatureResult {
        let (mut result, blocks) = self.finish_layers(unsupported);
        result.blocks = blocks.each_ref().map(ChunkLayers::to_blocks);
        result
    }

    /// [`Self::finish`]，但方块视图原样交出、不复制，结果里的 `blocks` 留空。
    /// [`Self::finish`] handing the block views over uncopied and leaving `blocks` empty.
    pub(super) fn finish_layers(
        mut self,
        unsupported: bool,
    ) -> (FeatureResult, [ChunkLayers<'a>; 9]) {
        let ticks = self.take_ticks();
        let result = FeatureResult {
            blocks: Default::default(),
            deltas: self.deltas.map(last_writes),
            block_entities: self.block_entities,
            post_processing: self.post_processing,
            ticks,
            entities: self.entities,
            template_entities: self.template_entities,
            object_entities: self.object_entities,
            extra_blocks: self
                .extra_blocks
                .into_iter()
                .map(|((x, z, y), state)| (x, y, z, state))
                .collect(),
            unsupported,
        };
        (result, self.blocks)
    }

    /// `LevelWriter.setBlockEntity` / `ChunkAccess.setBlockEntityNbt`：记下该位置的方块实体
    /// nbt。同一位置再次写入会覆盖前一次（`setBlockState` 先丢旧方块实体）。
    ///
    /// `LevelWriter.setBlockEntity` / `ChunkAccess.setBlockEntityNbt`: record the block
    /// entity nbt for that position. A later write to the same position replaces the
    /// earlier one (`setBlockState` drops the old block entity first).
    pub fn set_block_entity(&mut self, x: i32, y: i32, z: i32, nbt: &mc_bamboo_nbt::Tag) {
        // 实时模式下这条路径只有模板和地牢这类到不了的地物走；能到的蜂巢走
        // [`Self::add_generated_bees`]。
        // In live mode only unreachable features (templates, dungeons) take this path;
        // the reachable beehive goes through [`Self::add_generated_bees`].
        if self.is_live() {
            return;
        }
        self.block_entities.retain(|(pos, _)| *pos != (x, y, z));
        self.block_entities.push(((x, y, z), nbt.clone()));
    }

    /// `ChunkAccess.markPosForPostProcessing`：只在世界高度内记位置，按调用顺序追加
    /// （官方的 `ShortList.add` 允许重复，这里也保留重复）。
    ///
    /// `ChunkAccess.markPosForPostProcessing`: record positions inside the build
    /// height in call order; the official `ShortList.add` keeps duplicates.
    pub fn mark_pos_for_post_processing(&mut self, x: i32, y: i32, z: i32) {
        // 实时世界的 `LevelChunk` 也会记下，但要等区块重新加载才处理；骨粉和树苗能到的
        // 地物都不走这里。
        // A live `LevelChunk` records it too but only acts on it when the chunk reloads;
        // no feature reachable from saplings or bone meal comes here.
        if self.is_live() {
            return;
        }
        if !(self.min_y..self.min_y + self.height).contains(&y) {
            return;
        }
        if self.can_write(x, y, z) {
            self.post_processing.push((x, y, z));
        }
    }

    /// `Feature.markAboveForPostProcessing`：从 `pos` 往上两格，遇到第一格空气就停，
    /// 否则把这一格记进 `PostProcessing`。
    ///
    /// `Feature.markAboveForPostProcessing`: walk two blocks up from `pos`, stop
    /// at the first air block, otherwise mark that cell.
    pub fn mark_above_for_post_processing(&mut self, pos: (i32, i32, i32)) {
        for dy in 1..=2 {
            let at = (pos.0, pos.1 + dy, pos.2);
            if self.is_air(at.0, at.1, at.2) {
                return;
            }
            self.mark_pos_for_post_processing(at.0, at.1, at.2);
        }
    }

    /// `level.getFluidState(pos)`：流体类型与是否源，由状态表给出。
    ///
    /// `level.getFluidState(pos)`: the fluid type and whether it is a source, both from the
    /// state table.
    pub fn fluid_state(&self, x: i32, y: i32, z: i32) -> (bool, bool) {
        let fluid = mc_bamboo_data::state_fluid(self.get_block(x, y, z));
        // `FluidState.is(Fluids.WATER)`：`water` 与 `flowing_water` 都算。
        // `is(WATER)` accepts both `water` and `flowing_water`.
        let is_water = fluid.fluid == mc_bamboo_data::registries::fluid::WATER
            || fluid.fluid == mc_bamboo_data::registries::fluid::FLOWING_WATER;
        (is_water, fluid.source)
    }

    /// 区块坐标转 9 宫格下标；超出 3×3 返回 `None`。
    pub fn index_of(&self, chunk_x: i32, chunk_z: i32) -> Option<usize> {
        let dx = chunk_x - self.center_x;
        let dz = chunk_z - self.center_z;
        if !(-1..=1).contains(&dx) || !(-1..=1).contains(&dz) {
            return None;
        }
        Some(((dz + 1) * 3 + dx + 1) as usize)
    }

    fn block_index(&self, x: i32, y: i32, z: i32) -> Option<(usize, usize)> {
        if y < self.min_y || y >= self.min_y + self.height {
            return None;
        }
        let index = self.index_of(x >> 4, z >> 4)?;
        let local_y = (y - self.min_y) as usize;
        let local = ((x & 15) as usize) * 16 + (z & 15) as usize;
        Some((index, local_y * 256 + local))
    }

    /// `WorldGenRegion.getBlockState`：范围外返回空气（不 panic）。
    pub fn get_block(&self, x: i32, y: i32, z: i32) -> u32 {
        if let Some(live) = &self.live {
            return live.block(x, y, z);
        }
        self.block_index(x, y, z)
            .map(|(chunk, index)| self.blocks[chunk].get(index / 256, index % 256))
            .or_else(|| self.extra_blocks.get(&(x, z, y)).copied())
            .or_else(|| self.block_fallback.and_then(|block| block(x, y, z)))
            .unwrap_or(mc_bamboo_data::blocks::AIR)
    }

    /// `WorldGenRegion.ensureCanWrite`：写半径 1，即 3×3。实时世界只看高度。
    ///
    /// `WorldGenRegion.ensureCanWrite`: write radius 1, i.e. 3×3. A live level only checks
    /// the height.
    pub fn can_write(&self, x: i32, y: i32, z: i32) -> bool {
        if y < self.min_y || y >= self.min_y + self.height {
            return false;
        }
        if self.is_live() {
            return true;
        }
        self.index_of(x >> 4, z >> 4).is_some()
            || self
                .block_fallback
                .is_some_and(|block| block(x, y, z).is_some())
    }

    /// `WorldGenRegion.setBlock`：`ensureCanWrite` + `ChunkAccess.setBlockState`。
    ///
    /// `OreFeature` 走 `BulkSectionAccess` 直接写 `LevelChunkSection`，
    /// 不触发 `ChunkAccess` 的高度图更新，所以这里也不更新 `heights`。
    pub fn set_block(&mut self, x: i32, y: i32, z: i32, state: u32) -> bool {
        if let Some(live) = &mut self.live {
            // `BulkSectionAccess` 不跑连锁；能到实时模式的地物都不走它，这里按 `setBlock(.., 3)`。
            // `BulkSectionAccess` runs no chain; no feature reachable in live mode uses it,
            // so this is `setBlock(.., 3)`.
            return live.set_block(x, y, z, state, LIVE_DEFAULT_FLAGS);
        }
        let Some((chunk, index)) = self.block_index(x, y, z) else {
            return self.set_extra_block(x, y, z, state);
        };
        self.drop_block_entity_if_replaced(x, y, z, chunk, index, state);
        self.blocks[chunk].set(index / 256, index % 256, state);
        self.write_count += 1;
        if chunk != CENTER {
            self.deltas[chunk].push((x, y, z, state));
        }
        true
    }

    fn set_extra_block(&mut self, x: i32, y: i32, z: i32, state: u32) -> bool {
        if !self.can_write(x, y, z) {
            return false;
        }
        let previous = self.get_block(x, y, z);
        if previous != state {
            self.block_entities.retain(|(pos, _)| *pos != (x, y, z));
            self.extra_blocks.insert((x, z, y), state);
        }
        self.write_count += 1;
        true
    }

    /// `WorldGenRegion.setBlock` 第 170-186 行：新状态没有方块实体、旧状态有时
    /// `ChunkAccess.removeBlockEntity(pos)`，把已经实例化的方块实体（例如上一个模板件
    /// 放的可疑的沙砾和它的战利品表）一起丢掉。新状态也带方块实体时官方只写一份
    /// `DUMMY` 占位，`ChunkAccess.setBlockEntityNbt` 在已有实例时什么都不做，所以
    /// 旧记录保留，等调用方再 `set_block_entity` 覆盖。`OreFeature` 的
    /// `BulkSectionAccess` 不走这里，但它只替换石头类方块，不会碰到带方块实体的格子。
    ///
    /// `WorldGenRegion.setBlock` lines 170-186: when the new state has no block entity
    /// and the old one does, `ChunkAccess.removeBlockEntity(pos)` discards the
    /// instantiated block entity (e.g. a previous template piece's suspicious gravel and
    /// its loot table). When the new state also has one, vanilla only writes a `DUMMY`
    /// placeholder, which `ChunkAccess.setBlockEntityNbt` ignores while an instance
    /// exists, so the old record stays until the caller overwrites it. `OreFeature`'s
    /// `BulkSectionAccess` bypasses this, but it only replaces stone-like blocks.
    fn drop_block_entity_if_replaced(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        chunk: usize,
        index: usize,
        state: u32,
    ) {
        if self.block_entities.is_empty() {
            return;
        }
        let has_block_entity = |state: u32| {
            mc_bamboo_data::block_of_state(state).is_some_and(|b| b.block_entity_type.is_some())
        };
        let old = self.blocks[chunk].get(index / 256, index % 256);
        if !has_block_entity(state) && has_block_entity(old) {
            self.block_entities.retain(|(pos, _)| *pos != (x, y, z));
        }
    }

    /// `Feature.safeSetBlock` / `level.setBlock`：先写 `ChunkAccess.setBlockState`，
    /// 再按 `Heightmap.update` 增量更新四种 FINAL 高度图。只有走 `setBlockState` 的
    /// 地物（simple_block / tree / 组合类里真正放方块的那些）用这条；`OreFeature` 走
    /// `BulkSectionAccess`，仍用 [`Self::set_block`]。
    ///
    /// `Feature.safeSetBlock` path: write via `ChunkAccess.setBlockState` then
    /// incrementally update the four FINAL heightmaps. Only features that go through
    /// `setBlockState` use this; `OreFeature` (BulkSectionAccess) uses `set_block`.
    pub fn set_block_with_heightmaps(&mut self, x: i32, y: i32, z: i32, state: u32) -> bool {
        self.set_block_flags(x, y, z, state, LIVE_DEFAULT_FLAGS)
    }

    /// `level.setBlock(pos, state, flags)`，标志照官方调用点写。生成期只看 bit 16
    /// （`UPDATE_KNOWN_SHAPE`）决定记不记后处理，其余和 [`Self::set_block_with_heightmaps`]
    /// 一样；实时世界把标志原样交给它，邻居更新、`onPlace` 都当场跑。
    ///
    /// `level.setBlock(pos, state, flags)` with the flags of the vanilla call site. During
    /// generation only bit 16 (`UPDATE_KNOWN_SHAPE`) matters, deciding the post-processing
    /// mark, otherwise this is [`Self::set_block_with_heightmaps`]; a live level gets the
    /// flags as they are and runs neighbour updates and `onPlace` on the spot.
    pub fn set_block_flags(&mut self, x: i32, y: i32, z: i32, state: u32, flags: u32) -> bool {
        if let Some(live) = &mut self.live {
            return live.set_block(x, y, z, state, flags);
        }
        self.set_block_inner(x, y, z, state, flags & UPDATE_KNOWN_SHAPE == 0)
    }

    /// `level.destroyBlock(pos, true)`：不是空气时（掉落物、破坏粒子，再换成这一格的流体方块，
    /// 标志 3、更新上限 512）。只有种下型巨型菌这类骨粉地物用它，实时世界当场跑；生成期到不了，
    /// 这里只把方块换成流体方块，不掉东西。返回是否换掉了。
    ///
    /// `level.destroyBlock(pos, true)`: unless the cell is air, drop the block's loot, show the
    /// break particles, then put the cell's fluid block there (flags 3, update limit 512).
    /// Only bone-meal features such as planted huge fungi use it, run on the spot by a live
    /// level; generation never gets here, so this only swaps in the fluid block without
    /// drops. Returns whether the cell changed.
    pub fn destroy_block(&mut self, x: i32, y: i32, z: i32) -> bool {
        if let Some(live) = &mut self.live {
            return live.destroy_block(x, y, z);
        }
        let state = self.get_block(x, y, z);
        if state_facts(state) & facts::AIR != 0 {
            return false;
        }
        let fluid = mc_bamboo_blocks::BlockState(state).fluid().legacy_block().0;
        self.set_block_flags(x, y, z, fluid, LIVE_DEFAULT_FLAGS)
    }

    /// `level.scheduleTick(pos, block, delay)`。生成期的计划刻不存延迟，见 [`super::ticks`]；
    /// 实时世界真的排上。
    ///
    /// `level.scheduleTick(pos, block, delay)`. Generation ticks store no delay, see
    /// [`super::ticks`]; a live level really schedules it.
    pub fn schedule_tick(&mut self, x: i32, y: i32, z: i32, state: u32, delay: i32) {
        if let Some(live) = &mut self.live {
            live.schedule_tick(x, y, z, state, delay);
            return;
        }
        self.record_tick(super::ticks::GeneratedTick::block((x, y, z), state));
    }

    /// `BlockState.canSurvive(level, pos)` 的实时版本；生成期返回 `None`，由调用方用
    /// 移植的判定。
    ///
    /// The live `BlockState.canSurvive(level, pos)`; `None` during generation, where the
    /// caller uses the ported checks.
    pub fn live_can_survive(&self, state: u32, x: i32, y: i32, z: i32) -> Option<bool> {
        self.live
            .as_ref()
            .map(|live| live.can_survive(state, x, y, z))
    }

    /// 蜂巢地物：`level.getBlockEntity(pos, BEEHIVE).ifPresent(...)` 里装 2–3 只蜂。
    /// `ticks` 给出要装几只、每只的 `ticksInHive`，由调用方在确认蜂巢在之后才取数。
    /// 生成期蜂巢的方块实体一定在，写成 nbt；实时世界装进真的方块实体。
    ///
    /// The beehive decorator: store 2-3 bees inside
    /// `level.getBlockEntity(pos, BEEHIVE).ifPresent(...)`. During generation the block
    /// entity is always there and the bees become nbt; a live level stores them in the
    /// real block entity.
    pub fn has_beehive(&self, x: i32, y: i32, z: i32) -> bool {
        self.live
            .as_ref()
            .is_none_or(|live| live.has_beehive(x, y, z))
    }

    /// 把生成的蜂装进 `(x, y, z)` 的蜂巢，见 [`Self::has_beehive`]。
    ///
    /// Store generated bees in the hive at `(x, y, z)`, see [`Self::has_beehive`].
    pub fn add_generated_bees(&mut self, x: i32, y: i32, z: i32, ticks: &[i32]) {
        if let Some(live) = &mut self.live {
            live.store_bees(x, y, z, ticks);
            return;
        }
        use mc_bamboo_blocks::behaviour::machines::beehive_entity::Occupant;
        let occupants = ticks
            .iter()
            .map(|&ticks| Occupant::generated(ticks).into_tag())
            .collect();
        let nbt = mc_bamboo_nbt::Tag::Compound(vec![(
            "bees".to_owned(),
            mc_bamboo_nbt::Tag::List(occupants),
        )]);
        self.set_block_entity(x, y, z, &nbt);
    }

    /// `StructureTemplate.placeInWorld` 的写用 `flags = 820`：含 bit 16，
    /// `WorldGenRegion.setBlock` 不跑 `getPostProcessPos`，也不记 `SHAPE_CHECK_BLOCKS`。
    /// `StructurePiece.placeBlock`（`flags = 2`）不走这里，用
    /// [`Self::set_block_with_heightmaps`] 并由调用方补 `SHAPE_CHECK_BLOCKS`。
    ///
    /// `StructureTemplate.placeInWorld` writes use `flags = 820`: bit 16 is set,
    /// so `WorldGenRegion.setBlock` skips `getPostProcessPos` and nothing records
    /// `SHAPE_CHECK_BLOCKS`. `StructurePiece.placeBlock` (`flags = 2`) uses
    /// [`Self::set_block_with_heightmaps`] instead, with the caller adding the
    /// `SHAPE_CHECK_BLOCKS` mark.
    pub fn set_structure_block(&mut self, x: i32, y: i32, z: i32, state: u32) -> bool {
        self.set_block_flags(x, y, z, state, 820)
    }

    /// `TreeFeature` 的树干 / 树叶 / 装饰器写用 `flags = 19`（含 bit 16）：
    /// 官方 `WorldGenRegion.setBlock` 在这种 flags 下不调 `getPostProcessPos`。
    ///
    /// `TreeFeature`'s trunk / foliage / decorator writes use `flags = 19`
    /// (bit 16 set); `WorldGenRegion.setBlock` skips `getPostProcessPos` then.
    pub fn set_tree_block(&mut self, x: i32, y: i32, z: i32, state: u32) -> bool {
        self.set_block_flags(x, y, z, state, TREE_FLAGS)
    }

    fn set_block_inner(&mut self, x: i32, y: i32, z: i32, state: u32, post_process: bool) -> bool {
        if !self.set_block(x, y, z, state) {
            return false;
        }
        // `WorldGenRegion.setBlock`：`flags & 16 == 0` 时把新状态的
        // `getPostProcessPos` 记进 PostProcessing。26.3 里只有四个方块设了它：
        // 棕/红蘑菇记自己，灵魂沙 / 岩浆块记上面一格（`Blocks.postProcessSelf`
        // / `postProcessAbove`）。`FeatureWorld` 的这条写路径对应官方
        // `ChunkAccess.setBlockState`，`set_block`（BulkSectionAccess）不走这里。
        //
        // `WorldGenRegion.setBlock`: with `flags & 16 == 0`, mark the new state's
        // `getPostProcessPos`. In 26.3 only four blocks define it: brown/red
        // mushrooms mark themselves, soul sand / magma mark the cell above
        // (`Blocks.postProcessSelf` / `postProcessAbove`). This write path is
        // vanilla's `ChunkAccess.setBlockState`; `set_block` (BulkSectionAccess)
        // does not go through it.
        let name = mc_bamboo_data::block_of_state(state).map(|block| block.name);
        let post = match name {
            Some("minecraft:brown_mushroom" | "minecraft:red_mushroom") => Some((x, y, z)),
            Some("minecraft:soul_sand" | "minecraft:magma_block") => Some((x, y + 1, z)),
            _ => None,
        };
        if post_process && let Some((px, py, pz)) = post {
            self.mark_pos_for_post_processing(px, py, pz);
        }
        // 两个不相交的字段借用：`blocks` 只读（向下重扫要用），`heights` 可变。
        // Disjoint field borrows: `blocks` shared (for the downward rescan), `heights` mutable.
        if let Some(chunk) = self.index_of(x >> 4, z >> 4) {
            let blocks = &self.blocks[chunk];
            let heights = &mut self.heights[chunk];
            super::heightmap::update(heights, blocks, self.min_y, x, y, z, state);
        }
        true
    }

    /// `WorldGenRegion.getHeight(type, x, z)` = `ChunkAccess.getHeight + 1`。
    pub fn get_height(&self, kind: HeightmapKind, x: i32, z: i32) -> i32 {
        if let Some(live) = &self.live {
            return live.height(kind, x, z);
        }
        let Some(index) = self.index_of(x >> 4, z >> 4) else {
            let height = self
                .height_fallback
                .map_or(self.min_y, |height| height(kind, x, z));
            let Some((&(_, _, y), _)) = self
                .extra_blocks
                .range((x, z, i32::MIN)..=(x, z, i32::MAX))
                .next_back()
            else {
                return height;
            };
            return (self.min_y..=y.max(height - 1))
                .rev()
                .find(|&y| is_opaque(self.get_block(x, y, z), kind))
                .map_or(self.min_y, |y| y + 1);
        };
        let column = (x & 15) as usize * 16 + (z & 15) as usize;
        let heights = &self.heights[index];
        let value = match kind {
            HeightmapKind::WorldSurfaceWg => heights.world_surface_wg[column],
            HeightmapKind::WorldSurface => heights.world_surface[column],
            HeightmapKind::OceanFloorWg => heights.ocean_floor_wg[column],
            HeightmapKind::OceanFloor => heights.ocean_floor[column],
            HeightmapKind::MotionBlocking => heights.motion_blocking[column],
            HeightmapKind::MotionBlockingNoLeaves => heights.motion_blocking_no_leaves[column],
        };
        value + 1
    }

    /// `LevelReader.getNoiseBiome(quartX, quartY, quartZ)`：读已存的 quart 格。
    /// 3×3 之外返回 `None`，由调用方回退到 `getUncachedNoiseBiome()` 单点重算。
    /// quartY 越界按官方 `ChunkAccess.getNoiseBiome` 夹到区块范围内。
    ///
    /// `LevelReader.getNoiseBiome`: read the stored quart cell. Outside the 3x3
    /// this returns `None` so the caller falls back to single-point sampling;
    /// out-of-range quartY is clamped like vanilla `ChunkAccess.getNoiseBiome`.
    pub fn get_noise_biome(&self, quart_x: i32, quart_y: i32, quart_z: i32) -> Option<u32> {
        noise_biome_in(
            self.biomes,
            self.center_x,
            self.center_z,
            self.min_y,
            quart_x,
            quart_y,
            quart_z,
        )
    }

    /// `BiomeManager.getBiome(x,y,z)` 的逐点平滑：由调用方通过回调给出群系 ID。
    ///
    /// `BiomeFilter` 需要这个，见 `feature::run`。
    pub fn is_air(&self, x: i32, y: i32, z: i32) -> bool {
        state_facts(self.get_block(x, y, z)) & facts::AIR != 0
    }

    /// `LevelHeightAccessor.isInsideBuildHeight(y)`。
    ///
    /// `LevelHeightAccessor.isInsideBuildHeight(y)`.
    pub fn is_inside_build_height(&self, y: i32) -> bool {
        y >= self.min_y && y < self.min_y + self.height
    }

    /// `LevelHeightAccessor.isOutsideBuildHeight(y)`。
    ///
    /// `LevelHeightAccessor.isOutsideBuildHeight(y)`.
    pub fn is_outside_build_height(&self, y: i32) -> bool {
        !self.is_inside_build_height(y)
    }
}

/// `LevelReader.getNoiseBiome` 的纯函数版，只读 3×3 群系格。
/// `BiomeFilter` 的回调在放置阶段要同时可变借用 `FeatureWorld`，所以这里单独
/// 收一份只读借用，避免闭包把整个世界借住。
///
/// Pure read-only version of `LevelReader.getNoiseBiome`. The `BiomeFilter`
/// callback runs while `FeatureWorld` is mutably borrowed by placement, so it
/// takes only the biome array.
pub fn noise_biome_in(
    biomes: &[Vec<Vec<u32>>; 9],
    center_x: i32,
    center_z: i32,
    min_y: i32,
    quart_x: i32,
    quart_y: i32,
    quart_z: i32,
) -> Option<u32> {
    let dx = (quart_x >> 2) - center_x;
    let dz = (quart_z >> 2) - center_z;
    if !(-1..=1).contains(&dx) || !(-1..=1).contains(&dz) {
        return None;
    }
    let index = ((dz + 1) * 3 + dx + 1) as usize;
    let cells = biomes.get(index)?;
    let min_quart_y = min_y >> 2;
    let last_quart_y = min_quart_y + cells.len() as i32 * 4 - 1;
    let clamped = quart_y.clamp(min_quart_y, last_quart_y.max(min_quart_y));
    let section = ((clamped - min_quart_y) >> 2) as usize;
    let local = ((quart_x & 3) * 16 + (clamped & 3) * 4 + (quart_z & 3)) as usize;
    cells.get(section)?.get(local).copied()
}

/// `Heightmap.Types` 的六种，顺序和 `heightmaps::TYPES` 一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeightmapKind {
    WorldSurfaceWg,
    WorldSurface,
    OceanFloorWg,
    OceanFloor,
    MotionBlocking,
    MotionBlockingNoLeaves,
}

impl HeightmapKind {
    pub fn parse(name: &str) -> Result<Self, String> {
        Ok(match name {
            "WORLD_SURFACE_WG" => Self::WorldSurfaceWg,
            "WORLD_SURFACE" => Self::WorldSurface,
            "OCEAN_FLOOR_WG" => Self::OceanFloorWg,
            "OCEAN_FLOOR" => Self::OceanFloor,
            "MOTION_BLOCKING" => Self::MotionBlocking,
            "MOTION_BLOCKING_NO_LEAVES" => Self::MotionBlockingNoLeaves,
            _ => return Err(format!("unknown heightmap {name}")),
        })
    }
}

/// 从 terrain 阶段的方块自顶向下扫描出 primed 高度图，判定用官方 `Heightmap.Types.isOpaque()`
/// （`heightmap::is_opaque`）。`WORLD_SURFACE_WG`/`WORLD_SURFACE` 共用 `NOT_AIR`，
/// `OCEAN_FLOOR_WG`/`OCEAN_FLOOR` 共用 `MATERIAL_MOTION_BLOCKING`；
/// `MOTION_BLOCKING` 与 `MOTION_BLOCKING_NO_LEAVES` 还要把含流体（水）的方块算进来。
///
/// Prime heightmaps using the official `Heightmap.Types.isOpaque()` predicates.
/// WORLD_SURFACE(_WG) shares NOT_AIR, OCEAN_FLOOR(_WG) shares MATERIAL_MOTION_BLOCKING,
/// and the two MOTION_BLOCKING variants also count blocks with a non-empty fluid.
pub fn prime_heightmaps(blocks: &ChunkBlocks, min_y: i32, height: i32) -> Heightmaps {
    let _ = height;
    let mut result = Heightmaps::new(min_y);
    for column in 0..256 {
        // 四种谓词都由状态的静态事实决定；按状态 ID 缓存成 4 位掩码，逐列从顶往下
        // 扫时就不必每层重复查 `state_facts` / `state_fluid`。每种找到最高的一格后
        // 就不再需要看它，四种都找到即可停。
        // All four predicates are static facts of a state; cache them as a 4-bit
        // mask. Once each kind has found its topmost cell the column is done.
        const SURFACE: u8 = 1 << 0;
        const OCEAN: u8 = 1 << 1;
        const MOTION: u8 = 1 << 2;
        const MOTION_NO_LEAVES: u8 = 1 << 3;
        let mut pending = SURFACE | OCEAN | MOTION | MOTION_NO_LEAVES;
        let mut world_surface = min_y - 1;
        let mut ocean_floor = min_y - 1;
        let mut motion = min_y - 1;
        let mut motion_no_leaves = min_y - 1;
        for y in (min_y..min_y + blocks.len() as i32).rev() {
            if pending == 0 {
                break;
            }
            let state = u32::from(blocks[(y - min_y) as usize][column]);
            let found = opaque_mask(state) & pending;
            if found & SURFACE != 0 {
                world_surface = y;
                pending &= !SURFACE;
            }
            if found & OCEAN != 0 {
                ocean_floor = y;
                pending &= !OCEAN;
            }
            if found & MOTION != 0 {
                motion = y;
                pending &= !MOTION;
            }
            if found & MOTION_NO_LEAVES != 0 {
                motion_no_leaves = y;
                pending &= !MOTION_NO_LEAVES;
            }
        }
        result.world_surface_wg[column] = world_surface;
        result.world_surface[column] = world_surface;
        result.ocean_floor_wg[column] = ocean_floor;
        result.ocean_floor[column] = ocean_floor;
        result.motion_blocking[column] = motion;
        result.motion_blocking_no_leaves[column] = motion_no_leaves;
    }
    // 端到端对拍的改坏确认：`perf` 特性下可以故意把某一列的一张高度图写错，
    // 确认 Java 对拍确实覆盖到这张图。默认构建里 `heightmap_break()` 恒为 `None`，
    // 不影响生成结果。字段下标顺序和 `HEIGHTMAP_BREAK_FIELDS` 一致。
    // Break confirmation for the end-to-end oracle: under `perf`, deliberately
    // corrupt one heightmap column to prove the oracle covers that map.
    if let Some((field, column)) = crate::perf::heightmap_break() {
        if column < 0 {
            for column in 0..256 {
                if let Some(slot) = heightmap_slot(&mut result, field, column) {
                    *slot += 1;
                }
            }
        } else if let Some(slot) = heightmap_slot(&mut result, field, column) {
            *slot += 1;
        }
    }
    result
}

/// 改坏确认用的字段选择；顺序即 [`WorldGenConfig`] 之外传给
/// `perf::set_heightmap_break` 的字段下标。
///
/// Field selector for break confirmation; the index order is the one accepted by
/// `perf::set_heightmap_break`.
pub const HEIGHTMAP_BREAK_FIELDS: [&str; 6] = [
    "WORLD_SURFACE_WG",
    "WORLD_SURFACE",
    "OCEAN_FLOOR_WG",
    "OCEAN_FLOOR",
    "MOTION_BLOCKING",
    "MOTION_BLOCKING_NO_LEAVES",
];

fn heightmap_slot(heights: &mut Heightmaps, field: usize, column: i32) -> Option<&mut i32> {
    if !(0..256).contains(&column) {
        return None;
    }
    let column = column as usize;
    Some(match field {
        0 => &mut heights.world_surface_wg[column],
        1 => &mut heights.world_surface[column],
        2 => &mut heights.ocean_floor_wg[column],
        3 => &mut heights.ocean_floor[column],
        4 => &mut heights.motion_blocking[column],
        5 => &mut heights.motion_blocking_no_leaves[column],
        _ => return None,
    })
}

/// 一个方块状态对四种高度图各自算不算「地面」，按状态 ID 缓存。
///
/// 0 表示「还没算过」；`1<<4` 是哨兵，让「四位全 0」的空气也能命中缓存。
/// 掩码是状态的静态事实，并发写同一个槽只会写入完全相同的值。
///
/// Which of the four heightmaps count a block state as ground, cached by state id.
/// Zero means "not computed"; `1<<4` is a sentinel so an all-zero mask is cached too.
fn opaque_mask(state: u32) -> u8 {
    use mc_bamboo_data::{facts, state_facts, state_fluid};
    use std::sync::atomic::{AtomicU8, Ordering};
    const SIZE: usize = mc_bamboo_data::blocks::TOTAL_STATES as usize;
    static CACHE: [AtomicU8; SIZE] = [const { AtomicU8::new(0) }; SIZE];
    let slot = &CACHE[state as usize];
    let cached = slot.load(Ordering::Relaxed);
    if cached != 0 {
        return cached & 0xf;
    }
    let bits = state_facts(state);
    let has_fluid = state_fluid(state).fluid != mc_bamboo_data::registries::fluid::EMPTY;
    let mut mask = 0;
    if bits & facts::AIR == 0 {
        mask |= 1 << 0;
        // WORLD_SURFACE_WG 和 WORLD_SURFACE 是同一个谓词，合成一位。
    }
    if bits & facts::MOTION_BLOCKING != 0 {
        mask |= 1 << 1;
    }
    if bits & facts::MOTION_BLOCKING != 0 || has_fluid {
        mask |= 1 << 2;
    }
    if bits & facts::MOTION_BLOCKING_NO_LEAVES != 0 || has_fluid {
        mask |= 1 << 3;
    }
    slot.store(mask | 1 << 4, Ordering::Relaxed);
    mask
}

/// `Heightmap.Types.isOpaque()`，转发到 [`super::heightmap::is_opaque`]。
pub fn is_heightmap_opaque(state: u32, kind: HeightmapKind) -> bool {
    is_opaque(state, kind)
}

/// 每一格只留最后一次写，保持这些「最后一次写」原来的先后顺序。
///
/// Keep only the last write of each cell, in the original order of those last writes.
fn last_writes(deltas: Vec<(i32, i32, i32, u32)>) -> Vec<(i32, i32, i32, u32)> {
    let mut seen = std::collections::HashSet::with_capacity(deltas.len());
    let mut out: Vec<_> = deltas
        .into_iter()
        .rev()
        .filter(|&(x, y, z, _)| seen.insert((x, y, z)))
        .collect();
    out.reverse();
    out
}

#[cfg(test)]
mod prime_heightmap_tests {
    use super::*;
    use mc_bamboo_data::blocks;

    /// 掩码缓存对每个状态、每种高度图都与原谓词逐位相同。
    /// The cached mask matches the per-cell predicate for every state and kind.
    #[test]
    fn cached_masks_match_is_opaque() {
        for state in 0..blocks::TOTAL_STATES {
            let mask = opaque_mask(state);
            assert_eq!(
                mask & 1 << 0 != 0,
                is_opaque(state, HeightmapKind::WorldSurface)
            );
            assert_eq!(
                mask & 1 << 1 != 0,
                is_opaque(state, HeightmapKind::OceanFloor)
            );
            assert_eq!(
                mask & 1 << 2 != 0,
                is_opaque(state, HeightmapKind::MotionBlocking)
            );
            assert_eq!(
                mask & 1 << 3 != 0,
                is_opaque(state, HeightmapKind::MotionBlockingNoLeaves)
            );
            assert_eq!(mask & !0xf, 0, "state {state}");
        }
    }

    /// 提前退出后的 `prime_heightmaps` 与逐格调用 `is_opaque` 的实现等价。
    /// Early-exit `prime_heightmaps` equals the straightforward per-cell version.
    #[test]
    fn early_exit_matches_the_full_scan() {
        // 三层：全空气 / 混有石头、水、树叶 / 全石头；每列用不同状态交错。
        let mut blocks: ChunkBlocks = vec![vec![mc_bamboo_data::state_cell(blocks::AIR); 256]; 40];
        for column in 0..256 {
            let state = [
                blocks::AIR,
                blocks::STONE,
                blocks::WATER,
                blocks::OAK_LEAVES,
            ][column % 4];
            blocks[7][column] = mc_bamboo_data::state_cell(state);
            blocks[19][column] = mc_bamboo_data::state_cell(blocks::STONE);
            blocks[31][column] = mc_bamboo_data::state_cell(if column % 3 == 0 {
                blocks::WATER
            } else {
                blocks::AIR
            });
        }
        let expected = {
            let mut result = Heightmaps::new(-64);
            for column in 0..256 {
                for y in (-64..-64 + blocks.len() as i32).rev() {
                    let state = u32::from(blocks[(y + 64) as usize][column]);
                    if is_opaque(state, HeightmapKind::WorldSurfaceWg) {
                        result.world_surface[column] = result.world_surface[column].max(y);
                    }
                    if is_opaque(state, HeightmapKind::OceanFloorWg) {
                        result.ocean_floor[column] = result.ocean_floor[column].max(y);
                    }
                    if is_opaque(state, HeightmapKind::MotionBlocking) {
                        result.motion_blocking[column] = result.motion_blocking[column].max(y);
                    }
                    if is_opaque(state, HeightmapKind::MotionBlockingNoLeaves) {
                        result.motion_blocking_no_leaves[column] =
                            result.motion_blocking_no_leaves[column].max(y);
                    }
                }
            }
            result
        };
        let got = prime_heightmaps(&blocks, -64, 40);
        assert_eq!(got.world_surface, expected.world_surface);
        assert_eq!(got.ocean_floor, expected.ocean_floor);
        assert_eq!(got.motion_blocking, expected.motion_blocking);
        assert_eq!(
            got.motion_blocking_no_leaves,
            expected.motion_blocking_no_leaves
        );
        assert_eq!(got.world_surface_wg, got.world_surface);
        assert_eq!(got.ocean_floor_wg, got.ocean_floor);
    }
}

#[cfg(test)]
mod last_write_tests {
    use super::last_writes;

    #[test]
    fn a_cell_written_twice_keeps_the_later_state() {
        // 第一格先写 294 再写 270：留下 270，哪怕 294 的编号更大。
        // The first cell is written 294 then 270: 270 stays although 294 is larger.
        let deltas = vec![(1, 70, 1, 294), (2, 70, 1, 139), (1, 70, 1, 270)];
        assert_eq!(last_writes(deltas), vec![(2, 70, 1, 139), (1, 70, 1, 270)]);
    }

    /// 输出顺序是各「最后一次写」在输入里的先后，不是按坐标或状态排序。
    /// The output keeps the original order of the last writes, not a key/state sort.
    #[test]
    fn last_writes_keep_the_original_last_write_order() {
        let deltas = vec![
            (7, 64, 3, 10), // A 首次
            (1, 70, 1, 20), // B 首次（被后面覆写）
            (9, 80, 9, 30), // C 唯一
            (1, 70, 1, 21), // B 最后一次
            (7, 64, 3, 11), // A 最后一次
            (5, 65, 5, 40), // D 唯一
            (9, 80, 9, 31), // C 最后一次
        ];
        assert_eq!(
            last_writes(deltas),
            vec![
                (1, 70, 1, 21),
                (7, 64, 3, 11),
                (5, 65, 5, 40),
                (9, 80, 9, 31),
            ]
        );
        assert_eq!(last_writes(Vec::new()), Vec::<(i32, i32, i32, u32)>::new());
        assert_eq!(
            last_writes(vec![(0, 0, 0, 1), (0, 0, 0, 2), (0, 0, 0, 3)]),
            vec![(0, 0, 0, 3)]
        );
    }
}

#[cfg(test)]
mod block_writer_tests {
    use crate::feature::world::FeatureWorld;
    use crate::structure::jigsaw::place::BlockWriter;

    /// 一个 y=64 是水的 3×3 输入。`FeatureWorld` 借用它，所以由调用方持有。
    ///
    /// A 3x3 input whose y=64 is water. `FeatureWorld` borrows it, so the caller owns it.
    fn water_chunks() -> crate::feature::FeatureChunks {
        use crate::feature::{CENTER, ChunkBlocks, FeatureChunks, Heightmaps};
        let min_y = -64;
        let height = 384;
        let blocks: ChunkBlocks =
            vec![
                vec![mc_bamboo_data::state_cell(mc_bamboo_data::blocks::AIR); 256];
                height as usize
            ];
        let biomes = std::array::from_fn(|_| vec![vec![0u32; 64]; 4]);
        let mut blocks_all: [ChunkBlocks; 9] = std::array::from_fn(|_| blocks.clone());
        blocks_all[CENTER] = blocks;
        // `minecraft:water[level=0]` 是水方块：流体是 `water`、`source = true`。
        // `minecraft:water[level=0]` is a water block: fluid `water`, `source = true`.
        let water = mc_bamboo_data::block_by_name("minecraft:water")
            .expect("water block")
            .default_state;
        blocks_all[CENTER][(64 - min_y) as usize][0] = mc_bamboo_data::state_cell(water);
        FeatureChunks {
            center_x: 0,
            center_z: 0,
            min_y,
            height,
            blocks: blocks_all,
            biomes,
            heights: [Heightmaps::new(min_y); 9],
            post_processing: std::array::from_fn(|_| Vec::new()),
        }
    }

    #[test]
    fn state_provider_copies_properties_from_the_sampled_block() {
        use crate::feature::{state::with_property, state_provider::StateProvider};
        use crate::random::{Algorithm, WorldgenRandom};
        use mc_bamboo_data::blocks::{BIRCH_LOG, OAK_LOG};
        use serde_json::json;

        let chunks = water_chunks();
        let mut world = FeatureWorld::new(&chunks, 63, 0).unwrap();
        let random = WorldgenRandom::new(Algorithm::Xoroshiro.new_instance(42));
        let pos = (0, 65, 0);
        let log = with_property(OAK_LOG, "axis", "x").unwrap();
        world.set_block(0, 65, 0, log);
        let target = json!({"id":"minecraft:birch_log"});
        let config = json!({"type":"minecraft:copy_properties","source":"test:log"});
        let provider =
            StateProvider::parse_with(&config, &|id| (id == "test:log").then_some(&target))
                .unwrap();
        assert!(StateProvider::parse(&config).is_none());
        assert_eq!(
            provider.get_state_at(&world, &random, pos),
            with_property(BIRCH_LOG, "axis", "x")
        );
        assert_eq!(
            provider.get_state_at(&world, &random, (0, 64, 0)),
            Some(BIRCH_LOG)
        );
        let empty =
            StateProvider::parse(&json!({"type":"minecraft:rule_based","rules":[]})).unwrap();
        assert_eq!(empty.get_optional_state(&world, &random, pos), None);
        assert_eq!(empty.get_state_at(&world, &random, pos), Some(log));
    }

    #[test]
    fn decoration_copies_only_the_layers_it_writes() {
        use crate::feature::CENTER;
        let input = water_chunks();
        let mut world = FeatureWorld::new(&input, 63, 0).unwrap();
        assert_eq!(world.fluid_state(0, 64, 0), (true, true));
        world.set_block(0, 64, 0, mc_bamboo_data::blocks::STONE);
        assert_eq!(
            world.get_block(0, 64, 0),
            mc_bamboo_data::blocks::STONE,
            "a write is visible to later reads"
        );
        let (_, layers) = world.finish_layers(false);
        let mut expected = input.blocks[CENTER].clone();
        expected[128][0] = mc_bamboo_data::state_cell(mc_bamboo_data::blocks::STONE);
        assert_eq!(layers[CENTER].to_blocks(), expected);
        for (chunk, layers) in layers.iter().enumerate() {
            let written: Vec<usize> = layers.written().map(|(y, _)| y).collect();
            assert_eq!(written, if chunk == CENTER { vec![128] } else { vec![] });
        }
    }

    /// `fluid_at` 从状态表读出「是水 / 是否源」，`block_state` 读真实状态。
    ///
    /// `fluid_at` reads the fluid kind and source flag from the state table; `block_state`
    /// reads the real state.
    #[test]
    fn fluid_at_and_block_state_read_the_world() {
        let chunks = water_chunks();
        let world = FeatureWorld::new(&chunks, 63, 0).unwrap();
        // y=64 有源水；y=65 是空气。
        // y=64 holds source water; y=65 is air.
        assert_eq!(world.fluid_state(0, 64, 0), (true, true));
        assert_eq!(world.fluid_state(0, 65, 0), (false, false));
        assert_eq!(
            world.block_state(0, 64, 0),
            mc_bamboo_data::block_by_name("minecraft:water")
                .unwrap()
                .default_state
        );
        // 3×3 之外读空气：与 `WorldGenRegion.getBlockState` 一致。
        // Outside the 3x3 it reads air, matching `WorldGenRegion.getBlockState`.
        assert_eq!(
            world.block_state(1000, 64, 1000),
            mc_bamboo_data::blocks::AIR
        );
    }

    /// 写进流体源的水可含方块会被灌上 `waterlogged`，这只有在 `fluid_at` 真的返回流体
    /// 模型时才发生——默认实现返回 `None` 时整段 watering 跳过。
    ///
    /// A waterloggable block written into a fluid source gets `waterlogged = true`, which
    /// only happens when `fluid_at` actually returns a fluid model; the default `None`
    /// skips the whole watering pass.
    #[test]
    fn watering_works_through_the_real_world() {
        use crate::structure::jigsaw::place::{PlaceBlock, place_processed};
        use crate::structure::processor::BlockStateSpec;

        let chunks = water_chunks();
        let mut world = FeatureWorld::new(&chunks, 63, 0).unwrap();
        let bb = crate::structure::BoundingBox {
            min_x: -16,
            min_y: 0,
            min_z: -16,
            max_x: 16,
            max_y: 128,
            max_z: 16,
        };
        let blocks = vec![PlaceBlock {
            pos: (0, 64, 0),
            state: BlockStateSpec::parse_str("minecraft:oak_slab[type=bottom,waterlogged=false]")
                .unwrap(),
            nbt: None,
        }];
        let random = crate::random::Random::Legacy(mc_bamboo_blocks::LegacyRandom::new(0));
        place_processed(&blocks, bb, 0, 0, &random, None, &mut world).unwrap();
        let state = world.get_block(0, 64, 0);
        assert_eq!(
            crate::structure::state_transform::property_of(state, "waterlogged"),
            Some("true"),
            "the slab in the water source is waterlogged"
        );
    }

    /// 带方块实体的格子被不带方块实体的方块覆盖时，记录随之丢掉
    /// （`WorldGenRegion.setBlock` → `removeBlockEntity`）。
    ///
    /// Overwriting a block-entity block with a plain block drops the record
    /// (`WorldGenRegion.setBlock` → `removeBlockEntity`).
    #[test]
    fn overwriting_a_block_entity_block_drops_its_record() {
        use mc_bamboo_nbt::Tag;

        let chunks = water_chunks();
        let mut world = FeatureWorld::new(&chunks, 63, 0).unwrap();
        let gravel = mc_bamboo_data::block_by_name("minecraft:suspicious_gravel")
            .unwrap()
            .default_state;
        let chest = mc_bamboo_data::blocks::CHEST;
        let plain = mc_bamboo_data::block_by_name("minecraft:gravel")
            .unwrap()
            .default_state;
        let loot = Tag::Compound(vec![("LootTable".to_owned(), Tag::String("x".to_owned()))]);
        for (index, set) in [true, false].into_iter().enumerate() {
            let x = index as i32;
            world.set_block_with_heightmaps(x, 64, 0, gravel);
            world.set_block_entity(x, 64, 0, &loot);
            // 换成另一种带方块实体的方块：官方 `setBlockEntityNbt` 不动已有实例。
            // Another block-entity block: vanilla's `setBlockEntityNbt` keeps the instance.
            world.set_block_with_heightmaps(x, 64, 0, chest);
            assert_eq!(world.block_entities.len(), 1);
            if set {
                world.set_block(x, 64, 0, plain);
            } else {
                world.set_block_with_heightmaps(x, 64, 0, plain);
            }
            assert!(
                world
                    .block_entities
                    .iter()
                    .all(|(pos, _)| *pos != (x, 64, 0)),
                "a plain block removes the block entity"
            );
        }
        assert!(world.block_entities.is_empty());
    }

    /// `set_block_entity` 记下 nbt，后写覆盖前写。
    ///
    /// `set_block_entity` records the nbt; a later write replaces an earlier one.
    #[test]
    fn set_block_entity_keeps_the_last_write() {
        use mc_bamboo_nbt::Tag;

        let chunks = water_chunks();
        let mut world = FeatureWorld::new(&chunks, 63, 0).unwrap();
        let first = Tag::Compound(vec![("a".to_owned(), Tag::Int(1))]);
        let second = Tag::Compound(vec![("a".to_owned(), Tag::Int(2))]);
        world.set_block_entity(1, 65, 1, &first);
        assert_eq!(world.block_entities, vec![((1, 65, 1), first.clone())]);
        world.set_block_entity(1, 65, 1, &second);
        assert_eq!(
            world.block_entities,
            vec![((1, 65, 1), second)],
            "the later write wins"
        );
        world.set_block_entity(2, 65, 1, &first);
        assert_eq!(
            world.block_entities.len(),
            2,
            "another position is separate"
        );
    }

    /// `finish` 把方块实体表带进 `FeatureResult`，上层才拿得到。
    ///
    /// `finish` carries the block-entity table into `FeatureResult` so callers see it.
    #[test]
    fn finish_carries_the_block_entities() {
        use mc_bamboo_nbt::Tag;

        let chunks = water_chunks();
        let mut world = FeatureWorld::new(&chunks, 63, 0).unwrap();
        let nbt = Tag::Compound(vec![("LootTable".to_owned(), Tag::String("x".to_owned()))]);
        world.set_block_entity(1, 65, 1, &nbt);
        let result = world.finish(false);
        assert_eq!(result.block_entities, vec![((1, 65, 1), nbt)]);
    }

    /// 端到端：真实模板（村庄房屋带箱子）走 `place_piece` 写进 `FeatureWorld`，
    /// 带 nbt 的位置要出现在 `block_entities` 里，并随 `finish` 交出去。
    ///
    /// End to end: a real template (a village house with chests) goes through
    /// `place_piece` into a `FeatureWorld`; positions carrying nbt must show up in
    /// `block_entities` and be handed out by `finish`.
    #[test]
    fn place_piece_fills_the_block_entity_table() {
        use crate::structure::jigsaw::place::{place_piece, state_id_of};
        use crate::structure::processor::BlockStateSpec;
        use crate::structure::processor_apply::PlaceSettings;
        use crate::structure::template::StructureTemplate;

        // 挑一个带方块实体 nbt 的模板。
        // Pick a template whose palette blocks carry block-entity nbt.
        let mut chosen: Option<(String, std::sync::Arc<StructureTemplate>)> = None;
        for &(name, _, _) in mc_bamboo_data::structures::ENTRIES {
            let Ok(template) = StructureTemplate::load(name) else {
                continue;
            };
            if template.palettes.len() != 1 || template.blocks.is_empty() {
                continue;
            }
            if template.blocks.iter().any(|block| block.nbt.is_some()) {
                chosen = Some((name.to_owned(), template));
                break;
            }
        }
        let Some((name, template)) = chosen else {
            return; // 数据里没有带 nbt 的模板：跳过。
        };

        let chunks = water_chunks();
        let mut world = FeatureWorld::new(&chunks, 63, 0).unwrap();
        struct Level;
        impl crate::structure::processor_apply::ProcessorLevel for Level {
            fn block_state(&self, _pos: (i32, i32, i32)) -> BlockStateSpec {
                BlockStateSpec::parse_str("minecraft:air").unwrap()
            }
            fn in_block_set(
                &self,
                _state: &BlockStateSpec,
                _set: &crate::structure::processor::BlockSetRef,
            ) -> bool {
                false
            }
        }
        let level = Level;
        let bounds = crate::structure::BoundingBox {
            min_x: -64,
            min_y: -64,
            min_z: -64,
            max_x: 64,
            max_y: 128,
            max_z: 64,
        };
        let placed = place_piece(
            &template,
            (0, 64, 0),
            &[],
            &level,
            PlaceSettings {
                piece_position: (0, 64, 0),
                reference_pos: (0, 64, 0),
                chunk_bb: Some(bounds),
                level_seed: 0,
                explicit_random: None,
            },
            0,
            0,
            &crate::random::Random::Legacy(mc_bamboo_blocks::LegacyRandom::new(0)),
            None,
            &mut world,
        )
        .unwrap_or_else(|error| panic!("{name}: place_piece failed: {error}"));
        assert!(
            !placed.placed.is_empty(),
            "{name}: expected some block writes"
        );
        // 所有落在 `chunk_bb` 内的带 nbt 方块都应该登记到方块实体表。
        // Every nbt-carrying block inside `chunk_bb` must be registered.
        let expected = placed
            .placed
            .iter()
            .filter(|(_, nbt)| nbt.is_some())
            .count();
        assert!(
            expected > 0,
            "{name}: template has block-entity nbt but none got written"
        );
        assert_eq!(
            world.block_entities.len(),
            expected,
            "{name}: every nbt write must land in the block-entity table"
        );
        let result = world.finish(false);
        assert_eq!(result.block_entities.len(), expected);
        let _ = state_id_of(&BlockStateSpec::parse_str("minecraft:air").unwrap());
    }
}
