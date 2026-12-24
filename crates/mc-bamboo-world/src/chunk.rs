//! 区块：16 格宽的方块柱，按世界高度（[`LevelHeight`]）分成若干 16³ 区块段。
//! 主世界是 16×384×16、24 段；下界和末地是 16×256×16、16 段。

use std::{collections::BTreeMap, sync::OnceLock};

use mc_bamboo_core::{
    BlockPos,
    section_hash::{cell_hash, empty_section_hash, section_hash},
    sign::SignContent,
};
use mc_bamboo_data::{
    PathType, block_of_state, blocks, facts, heightmaps, neighbor_path_type_of_state, registries,
    state_facts, state_fluid,
};
use mc_bamboo_nbt::Tag;

use crate::{
    LevelHeight, SECTION_SIZE,
    light::{SkyLightSources, sources::updated_lowest_source},
    palette::{PaletteView, PalettedContainer, pack_values},
};

use super::column::ColumnPartsError;

pub mod bulk;

/// `isAir`：空气、洞穴空气和虚空空气。
fn is_air(state: u32) -> bool {
    state_facts(state) & facts::AIR != 0
}

/// 官方 `BlockState.is(Block)`：两个状态属于同一个方块，不看朝向之类的属性。
fn is_same_block(first: u32, second: u32) -> bool {
    block_of_state(first).map(|block| block.name) == block_of_state(second).map(|block| block.name)
}

/// `FluidState.isEmpty()`：只有空流体才算没有流体。含水方块的流体不是空的。
fn fluid_is_empty(state: u32) -> bool {
    state_fluid(state).fluid == registries::fluid::EMPTY
}

/// 区块里一直留着的高度图，官方 `ChunkStatus.FINAL_HEIGHTMAPS`。每种用不同的判定找地面。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeightmapKind {
    /// 最高的非空气方块。
    WorldSurface,
    /// 最高的 `BLOCKS_MOTION_IN_HEIGHTMAP` 方块，水不算。
    OceanFloor,
    /// 最高的挡运动方块，水也算。
    MotionBlocking,
    /// 和 [`MotionBlocking`](Self::MotionBlocking) 一样，但树叶不算。
    MotionBlockingNoLeaves,
}

impl HeightmapKind {
    /// 全部种类。
    pub const ALL: [Self; 4] = [
        Self::WorldSurface,
        Self::OceanFloor,
        Self::MotionBlocking,
        Self::MotionBlockingNoLeaves,
    ];

    /// 生成数据里的类型对应的种类。只在世界生成时用、区块里不留的类型返回 `None`。
    pub fn of_type(heightmap: &heightmaps::HeightmapType) -> Option<Self> {
        Some(match heightmap.name {
            "WORLD_SURFACE" => Self::WorldSurface,
            "OCEAN_FLOOR" => Self::OceanFloor,
            "MOTION_BLOCKING" => Self::MotionBlocking,
            "MOTION_BLOCKING_NO_LEAVES" => Self::MotionBlockingNoLeaves,
            _ => return None,
        })
    }

    /// 官方的 `Types.isOpaque()`：这一格算不算这一列的地面。
    pub fn is_opaque(self, state: u32) -> bool {
        let found = state_facts(state);
        match self {
            Self::WorldSurface => found & facts::AIR == 0,
            Self::OceanFloor => found & facts::MOTION_BLOCKING != 0,
            Self::MotionBlocking => found & facts::MOTION_BLOCKING != 0 || !fluid_is_empty(state),
            Self::MotionBlockingNoLeaves => {
                found & facts::MOTION_BLOCKING_NO_LEAVES != 0 || !fluid_is_empty(state)
            }
        }
    }
}

/// 一张高度图：256 列，每列是这一列最高地面的上面一格相对世界底部的高度。
#[derive(Debug, Clone, Copy)]
struct Heightmap {
    /// 世界最多 4064 格高，16 位放得下。
    columns: [u16; 256],
}

impl Heightmap {
    /// 还没有方块的高度图，每列都在世界底部。
    const EMPTY: Self = Self { columns: [0; 256] };

    /// 从磁盘上的按字对齐的 long 数组还原，每项 [`heightmap_bits`] 位。坏数据一律报错。
    fn from_words(words: &[u64], height: LevelHeight) -> Result<Self, ColumnPartsError> {
        let bits = heightmap_bits(height);
        let mut columns = [0u16; 256];
        for (index, column) in columns.iter_mut().enumerate() {
            let per_word = 64 / bits as usize;
            let shift = (index % per_word) * bits as usize;
            let Some(&word) = words.get(index / per_word) else {
                return Err(ColumnPartsError::BadHeightmap);
            };
            let value = (word >> shift) & ((1 << bits) - 1);
            if value > height.height() as u64 {
                return Err(ColumnPartsError::BadHeightmap);
            }
            *column = value as u16;
        }
        Ok(Self { columns })
    }

    const fn index(x: usize, z: usize) -> usize {
        x + z * 16
    }

    /// 官方的 `Heightmap.update`：`(x, y, z)` 换成了 `state`。`min_y` 是世界最低的一层。
    #[allow(clippy::too_many_arguments)]
    fn update(
        &mut self,
        kind: HeightmapKind,
        sections: &[Section],
        min_y: i32,
        x: usize,
        y: i32,
        z: usize,
        state: u32,
    ) {
        let index = Self::index(x, z);
        let first_available = i32::from(self.columns[index]) + min_y;
        if y <= first_available - 2 {
            return;
        }

        if kind.is_opaque(state) {
            if y >= first_available {
                self.set_height(index, y + 1 - min_y);
            }
        } else if first_available - 1 == y {
            // 移走了这一列最高的地面，往下找下一格。方块已经写进区块段了。
            for found in (min_y..y).rev() {
                if kind.is_opaque(section_block(sections, min_y, x, found, z)) {
                    self.set_height(index, found + 1 - min_y);
                    return;
                }
            }
            self.set_height(index, 0);
        }
    }

    /// 写一列：`offset` 是地面上面一格相对世界底部的高度。
    fn set_height(&mut self, index: usize, offset: i32) {
        self.columns[index] = offset as u16;
    }
}

/// 区块段里 `(x, y, z)` 的方块。`y` 是世界高度，调用前保证在世界里。
fn section_block(sections: &[Section], min_y: i32, x: usize, y: i32, z: usize) -> u32 {
    let offset = (y - min_y) as usize;
    sections[offset / SECTION_SIZE as usize].block(x, offset % SECTION_SIZE as usize, z)
}

/// 高度图每列占的位数，官方 `Mth.ceillog2(getHeight() + 1)`。主世界和 256 高的维度都是 9。
///
/// Bits per heightmap column, vanilla `Mth.ceillog2(getHeight() + 1)`; 9 for
/// both the overworld and the 256-high dimensions.
pub(crate) const fn heightmap_bits(height: LevelHeight) -> u8 {
    let mut bits = 0;
    while (1u32 << bits) < height.height() as u32 + 1 {
        bits += 1;
    }
    bits
}

/// 区块段里哪些位置有方块实体。只有调色板里可能有带方块实体的状态时才扫那一段。
fn find_block_entities(sections: &[Section], min_y: i32) -> BTreeMap<(i32, usize, usize), i32> {
    let mut found = BTreeMap::new();
    for (index, section) in sections.iter().enumerate() {
        let candidates: Vec<u32> = match section.blocks().palette() {
            PaletteView::Single(state) => vec![state],
            PaletteView::Indirect(states) => states.to_vec(),
            PaletteView::Global => Vec::new(),
        };
        let indexed: Vec<(u32, i32)> = candidates
            .iter()
            .copied()
            .filter_map(|state| {
                block_of_state(state)
                    .and_then(|block| block.block_entity_type)
                    .map(|kind| (state, kind))
            })
            .collect();
        let needs_scan =
            matches!(section.blocks().palette(), PaletteView::Global) || !indexed.is_empty();
        if !needs_scan {
            continue;
        }
        let section_y = min_y + index as i32 * SECTION_SIZE;
        for y in 0..SECTION_SIZE as usize {
            for z in 0..16 {
                for x in 0..16 {
                    let state = section.block(x, y, z);
                    let kind = if indexed.is_empty() {
                        block_of_state(state).and_then(|block| block.block_entity_type)
                    } else {
                        indexed
                            .iter()
                            .find(|(candidate, _)| *candidate == state)
                            .map(|(_, kind)| *kind)
                    };
                    if let Some(kind) = kind {
                        found.insert((section_y + y as i32, z, x), kind);
                    }
                }
            }
        }
    }
    found
}

/// 16×16×16 的区块段。
#[derive(Debug, Clone)]
pub struct Section {
    blocks: PalettedContainer,
    biomes: PalettedContainer,
    non_air_blocks: u16,
    /// 会随机刻的方块数，官方 `tickingBlockCount` 和 `tickingFluidCount` 合在一起。
    random_tickers: u16,
    fluids: u16,
    /// 邻居类型不是 OPEN 的方块数；计数为 0 时寻路不用扫 26 个邻居。
    dangerous_path_neighbors: u16,
    /// 整段方块状态的 128 位哈希，红石缓存的段哈希键用它。只在内存里，不进存档。
    ///
    /// 第一次有人问的时候才整段算（读盘、生成组装的段先不算）；算过以后
    /// `set_block` 按格增量维护，没算过的段写方块时什么也不做。红石缓存缺省关，
    /// 读盘每段 4096 格的哈希在那时纯属白做。
    ///
    /// The 128-bit hash of every block state in the section, read by the redstone
    /// cache's section key. Memory only, never saved. Computed on first request
    /// (sections assembled from disk or worldgen start without it); once known,
    /// `set_block` keeps it up to date cell by cell, and writes to a section whose
    /// hash was never asked for do nothing. The redstone cache is off by default,
    /// so hashing 4096 cells per section on every load was pure waste.
    block_hash: OnceLock<u128>,
}

/// 逐段数出来的位图：第 i 位表示 `sections[i]` 里有会随机刻的方块。
fn random_ticking_mask(sections: &[Section]) -> u32 {
    sections
        .iter()
        .enumerate()
        .filter(|(_, section)| section.is_randomly_ticking())
        .fold(0, |mask, (index, _)| mask | 1 << index)
}

/// 这个状态作为寻路邻居时是不是危险方块。
///
/// 官方 `checkNeighbourBlocks` 只把四种类型换成非 OPEN；动态形状（形状依赖方块实体）
/// 的状态预算不出来，保守地算危险，让运行时逐格重算（和 Lithium 的兜底一致）。
fn is_dangerous_path_neighbor(state: u32) -> bool {
    neighbor_path_type_of_state(state) != Some(PathType::Open)
}

/// 这个状态的方块或者它的流体有随机刻。
fn ticks_randomly(state: u32) -> bool {
    state_facts(state) & (facts::RANDOMLY_TICKING | facts::FLUID_RANDOMLY_TICKING) != 0
}

impl Section {
    fn empty(biome: u32) -> Self {
        Self {
            blocks: PalettedContainer::blocks(blocks::AIR),
            biomes: PalettedContainer::biomes(biome),
            non_air_blocks: 0,
            random_tickers: 0,
            fluids: 0,
            dangerous_path_neighbors: 0,
            block_hash: OnceLock::from(empty_section_hash()),
        }
    }

    /// 从磁盘调色板组装区块段，按官方 `LevelChunkSection.recalcBlockCounts` 统计计数。
    /// `counts` 是方块容器的 [`index_counts`](PalettedContainer::index_counts)
    /// （读盘时越界检查顺带数好的那份）。
    ///
    /// Assemble a section from disk containers, counting like vanilla
    /// `LevelChunkSection.recalcBlockCounts`. `counts` is the block container's
    /// [`index_counts`](PalettedContainer::index_counts), taken during the load check.
    pub(crate) fn from_disk(
        blocks: PalettedContainer,
        biomes: PalettedContainer,
        counts: &[u16],
    ) -> Self {
        let mut section = Self {
            blocks,
            biomes,
            non_air_blocks: 0,
            random_tickers: 0,
            fluids: 0,
            dangerous_path_neighbors: 0,
            block_hash: OnceLock::new(),
        };
        section.recount_with_counts(counts);
        section
    }

    /// 用现成的每格计数统计三种计数（生成期光照的批量路径）。
    /// Apply per-cell counts (the worldgen-light bulk path).
    fn recount_with_counts(&mut self, counts: &[u16]) {
        match self.blocks.palette() {
            PaletteView::Single(state) => {
                self.non_air_blocks = if is_air(state) { 0 } else { 4096 };
                self.random_tickers = if ticks_randomly(state) { 4096 } else { 0 };
                self.fluids = if fluid_is_empty(state) { 0 } else { 4096 };
                self.dangerous_path_neighbors = if is_dangerous_path_neighbor(state) {
                    4096
                } else {
                    0
                };
            }
            PaletteView::Indirect(states) => {
                for (index, &count) in counts.iter().enumerate() {
                    if let Some(&state) = states.get(index) {
                        self.non_air_blocks += u16::from(!is_air(state)) * count;
                        self.random_tickers += u16::from(ticks_randomly(state)) * count;
                        self.fluids += u16::from(!fluid_is_empty(state)) * count;
                        self.dangerous_path_neighbors +=
                            u16::from(is_dangerous_path_neighbor(state)) * count;
                    }
                }
            }
            PaletteView::Global => {
                // 全局形式没有调色板，退回按格查状态属性；磁盘上的段很少走到这里。
                for index in 0..4096 {
                    let state = self.blocks.get(index);
                    self.non_air_blocks += u16::from(!is_air(state));
                    self.random_tickers += u16::from(ticks_randomly(state));
                    self.fluids += u16::from(!fluid_is_empty(state));
                    self.dangerous_path_neighbors += u16::from(is_dangerous_path_neighbor(state));
                }
            }
        }
    }

    /// 方块在容器里的下标，顺序是 y、z、x。
    const fn block_index(x: usize, y: usize, z: usize) -> usize {
        (y << 8) | (z << 4) | x
    }

    #[inline]
    fn block(&self, x: usize, y: usize, z: usize) -> u32 {
        self.blocks.get(Self::block_index(x, y, z))
    }

    /// 整段重算一遍哈希。
    fn full_hash(&self) -> u128 {
        section_hash(|x, y, z| self.block(x, y, z))
    }

    fn set_block(&mut self, x: usize, y: usize, z: usize, state: u32) {
        let index = Self::block_index(x, y, z);
        let previous = self.blocks.get(index);
        if previous != state
            && let Some(hash) = self.block_hash.get_mut()
        {
            *hash ^= cell_hash(x, y, z, previous) ^ cell_hash(x, y, z, state);
        }
        match (is_air(previous), is_air(state)) {
            (true, false) => self.non_air_blocks += 1,
            (false, true) => self.non_air_blocks -= 1,
            _ => {}
        }
        self.random_tickers -= u16::from(ticks_randomly(previous));
        self.random_tickers += u16::from(ticks_randomly(state));
        self.dangerous_path_neighbors -= u16::from(is_dangerous_path_neighbor(previous));
        self.dangerous_path_neighbors += u16::from(is_dangerous_path_neighbor(state));
        match (fluid_is_empty(previous), fluid_is_empty(state)) {
            (true, false) => self.fluids += 1,
            (false, true) => self.fluids -= 1,
            _ => {}
        }
        self.blocks.set(index, state);
    }

    /// 生成期光照专用的写：只改方块和「非空气方块数」，也就是光引擎会读的两样。
    /// 随机刻、流体、危险邻居这几个计数都不维护（每格要查好几张状态表，而地物写一块有
    /// 上万条），所以写过的段只能留在光照用的区块里。段哈希不增量算，只把记下的作废，
    /// 有人再问时整段重算，不会读到旧值。
    ///
    /// A write for generation-time light only: it maintains the blocks and the
    /// non-air count, the two things the light engine reads. The random-tick, fluid
    /// and dangerous-neighbour counts are not maintained (each costs state-table
    /// lookups per write, and a chunk receives tens of thousands of feature writes),
    /// so a section written this way must stay inside a light-only chunk. The
    /// section hash is not updated incrementally; a remembered one is dropped, so a
    /// later query rescans instead of reading a stale value.
    fn set_block_for_light(&mut self, x: usize, y: usize, z: usize, state: u32, hint: &mut u32) {
        let index = Self::block_index(x, y, z);
        let previous = self.blocks.replace_for_light(index, state, hint);
        if previous == state {
            return;
        }
        match (is_air(previous), is_air(state)) {
            (true, false) => self.non_air_blocks += 1,
            (false, true) => self.non_air_blocks -= 1,
            _ => {}
        }
        self.block_hash.take();
    }

    /// 整段方块状态的 128 位哈希，红石缓存的段哈希键读它。第一次问时整段算一遍并记下。
    ///
    /// 调试构建里顺手整段重算一遍，确认增量更新没算错。
    ///
    /// The 128-bit hash of the section's block states. The first call scans the
    /// section and remembers the result; debug builds re-check it every time.
    pub fn block_hash(&self) -> u128 {
        let hash = *self.block_hash.get_or_init(|| self.full_hash());
        debug_assert_eq!(hash, self.full_hash(), "段哈希和整段方块状态不一致");
        hash
    }

    /// `LevelChunkSection.isRandomlyTicking`：里面有会随机刻的方块或者流体。
    pub fn is_randomly_ticking(&self) -> bool {
        self.random_tickers > 0
    }

    pub fn blocks(&self) -> &PalettedContainer {
        &self.blocks
    }

    pub fn biomes(&self) -> &PalettedContainer {
        &self.biomes
    }

    /// 非空气方块的数量，客户端用它判断区块段是否为空。
    pub fn block_count(&self) -> u16 {
        self.non_air_blocks
    }

    /// 有流体的方块数量，区块段头里的 `fluidCount`。
    pub fn fluid_count(&self) -> u16 {
        self.fluids
    }

    /// `hasOnlyAir`。
    pub fn is_empty(&self) -> bool {
        self.non_air_blocks == 0
    }
    /// 邻居类型不是 OPEN 的方块数。寻路判断一格时，覆盖到的段全是 0 就不用扫 26 个邻居。
    ///
    /// Number of blocks whose neighbour path type is not OPEN. When every
    /// covered section has zero, pathfinding can skip the 26-neighbour scan.
    pub fn dangerous_path_neighbor_count(&self) -> u16 {
        debug_assert_eq!(
            self.dangerous_path_neighbors,
            self.count_dangerous_path_neighbors(),
            "危险方块计数和整段方块状态不一致"
        );
        self.dangerous_path_neighbors
    }

    /// 没有危险邻居方块时，这一整段都不会改变 `checkNeighbourBlocks` 的结果。
    ///
    /// A section with no dangerous neighbours cannot change `checkNeighbourBlocks`.
    pub fn is_safe_path_neighbor(&self) -> bool {
        self.dangerous_path_neighbor_count() == 0
    }

    /// 整段重算危险方块数，调试构建里断言增量维护没算错。
    fn count_dangerous_path_neighbors(&self) -> u16 {
        match self.blocks.palette() {
            PaletteView::Single(state) => {
                if is_dangerous_path_neighbor(state) {
                    4096
                } else {
                    0
                }
            }
            PaletteView::Indirect(states) => {
                let counts = self.blocks.index_counts();
                states
                    .iter()
                    .enumerate()
                    .map(|(index, &state)| {
                        u16::from(is_dangerous_path_neighbor(state)) * counts[index]
                    })
                    .sum()
            }
            PaletteView::Global => (0..4096)
                .map(|index| u16::from(is_dangerous_path_neighbor(self.blocks.get(index))))
                .sum(),
        }
    }

    /// `maybeHas`：调色板里有满足条件的状态。没有调色板时不知道，按有算。
    pub fn maybe_has(&self, predicate: impl Fn(u32) -> bool) -> bool {
        match self.blocks.palette() {
            PaletteView::Single(state) => predicate(state),
            PaletteView::Indirect(states) => states.iter().any(|&state| predicate(state)),
            PaletteView::Global => true,
        }
    }
}

/// 区块里的一个方块实体。现在只有位置和类型，内容都是默认值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockEntity {
    /// 区块内坐标。
    pub x: usize,
    /// 世界高度。
    pub y: i32,
    /// 区块内坐标。
    pub z: usize,
    /// `minecraft:block_entity_type` 注册表 ID。
    pub kind: i32,
}

/// 读盘时原样保留的区块顶层信息（D9）。这些不是运行时的方块状态，
/// 但下一次写盘要按键原样带回；跟着 `Chunk` 一起在 store 和盒子之间搬。
#[derive(Debug, Clone, PartialEq)]
pub struct ChunkArchiveMeta {
    pub last_update: i64,
    pub inhabited_time: i64,
    /// 当前生成阶段。官方 `ChunkAccess.getPersistedStatus()` 跟着区块走，
    /// `SerializableChunkData.copyOf().write()` 把它写进 `Status`。
    /// 读盘时来自 `Status`，生成阶段推进时由宿主更新，模板默认是 `Full`。
    ///
    /// Current generation stage. Vanilla's `ChunkAccess.getPersistedStatus()`
    /// travels with the chunk and `SerializableChunkData.write()` persists it.
    /// Decoding reads it from `Status`; generation bumps it; templates are `Full`.
    pub status: crate::ticket::ChunkStatus,
    pub preserved: Vec<(String, Tag)>,
    pub structures: Option<Tag>,
    pub post_processing: Option<Tag>,
    pub raw_heightmaps: Option<Vec<(String, Tag)>>,
}

impl Default for ChunkArchiveMeta {
    fn default() -> Self {
        Self {
            last_update: 0,
            inhabited_time: 0,
            status: crate::ticket::ChunkStatus::Full,
            preserved: Vec::new(),
            structures: None,
            post_processing: None,
            raw_heightmaps: None,
        }
    }
}

impl ChunkArchiveMeta {
    /// 模板区块没有任何读盘带来的附加信息。
    pub fn is_default(&self) -> bool {
        self.last_update == 0
            && self.inhabited_time == 0
            && self.status == crate::ticket::ChunkStatus::Full
            && self.preserved.is_empty()
            && self.structures.is_none()
            && self.post_processing.is_none()
            && self.raw_heightmaps.is_none()
    }
}

/// 读写区块时高度超出了世界：调用方没先检查，是程序错误。
#[cold]
#[inline(never)]
#[track_caller]
fn outside_world(y: i32) -> ! {
    panic!("高度 {y} 超出了世界范围")
}

/// 一个区块。
#[derive(Debug, Clone)]
pub struct Chunk {
    sections: Vec<Section>,
    /// 这个区块所在维度的世界高度，`sections` 的长度就是它的段数。和区块段指针挨着放，
    /// 读方块时一起读到。
    ///
    /// The world height of this chunk's dimension; `sections` has exactly its
    /// section count. Kept next to the section pointer so a block read loads both.
    height: LevelHeight,
    /// 哪些区块段里有会随机刻的方块：第 i 位对应 `sections[i]`。
    ///
    /// 它完全由 `sections` 决定，单独存一份是为了随机刻每刻问「这个区块要 tick 哪几段」时
    /// 只读这一个字，不必把 24 个区块段各读一遍（它们各在各的缓存行上）。
    random_ticking_sections: u32,
    /// 和 [`HeightmapKind::ALL`] 一一对应。放在堆上：几张高度图合起来 2 KB，放在区块里
    /// 时区块表扩表、岛拆合每搬一个区块都要整个拷两遍；读方块不经过它。
    ///
    /// One per [`HeightmapKind::ALL`]. On the heap: together 2 KB, which would
    /// be copied twice whenever the chunk table grows or an island split/merge
    /// moves the chunk; block reads never touch it.
    heightmaps: Box<[Heightmap; HeightmapKind::ALL.len()]>,
    /// 有方块实体的位置和类型。键是 `(y, z, x)`，所以遍历顺序和放置的先后无关。
    block_entities: BTreeMap<(i32, usize, usize), i32>,
    /// 有内容的告示牌。没有条目时内容是空白的，和官方按状态临时建出来的方块实体一样。
    signs: BTreeMap<(i32, usize, usize), SignContent>,
    /// 方块实体要发给客户端的那段 NBT，官方 `BlockEntity.getUpdateTag` 编好的网络字节。
    ///
    /// 内容由上层算（旗帜的图案、头颅的档案这些来自物品的组件），这里只跟着方块一起存和丢。
    update_tags: BTreeMap<(i32, usize, usize), Vec<u8>>,
    /// 读盘时原样保留的方块实体条目（D9），按位置挂在类型表旁边。
    /// 值是当时的类型 ID 和整条复合标签；换类型或删掉方块时一起丢。
    preserved_block_entities: BTreeMap<(i32, usize, usize), (i32, Tag)>,
    archive: ChunkArchiveMeta,
    /// 同上放在堆上（512 字节）。
    sky_light_sources: Box<SkyLightSources>,
}

impl Chunk {
    /// 创建一个全是空气的主世界区块。天空光源表要等 [`initialize_light_sources`](Self::initialize_light_sources) 才算。
    pub fn empty(biome: u32) -> Self {
        Self::empty_in(LevelHeight::OVERWORLD, biome)
    }

    /// 创建一个全是空气、高度是 `height` 的区块。
    ///
    /// An all-air chunk of the given world height.
    pub fn empty_in(height: LevelHeight, biome: u32) -> Self {
        Self {
            sections: vec![Section::empty(biome); height.section_count()],
            height,
            random_ticking_sections: 0,
            heightmaps: Box::new([Heightmap::EMPTY; HeightmapKind::ALL.len()]),
            block_entities: BTreeMap::new(),
            signs: BTreeMap::new(),
            update_tags: BTreeMap::new(),
            preserved_block_entities: BTreeMap::new(),
            archive: ChunkArchiveMeta::default(),
            sky_light_sources: Box::default(),
        }
    }

    /// 这个区块所在维度的世界高度。
    #[inline]
    pub fn height(&self) -> LevelHeight {
        self.height
    }

    /// 从磁盘上重新建好的区块段组装区块，段数要和 `height` 一致。
    ///
    /// 计数和方块实体表在段的构造里按官方 `recalcBlockCounts` 的方式算好了；
    /// 这里只在有高度图缺失时按方块重算（官方读盘对缺失的高度图也是重算）。
    /// 方块实体表由段里的调色板决定，只有可能有方块实体时才扫那一段。
    pub(crate) fn from_sections(
        height: LevelHeight,
        sections: Vec<Section>,
        heightmaps: &[Option<Vec<u64>>; HeightmapKind::ALL.len()],
    ) -> Result<Self, ColumnPartsError> {
        if sections.len() != height.section_count() {
            return Err(ColumnPartsError::WrongSectionCount {
                expected: height.section_count(),
                actual: sections.len(),
            });
        }
        let min_y = height.min_y();
        let all_given = heightmaps.iter().all(Option::is_some);
        let mut maps = [Heightmap::EMPTY; HeightmapKind::ALL.len()];
        if !all_given {
            for (index, section) in sections.iter().enumerate() {
                let section_y = min_y + index as i32 * SECTION_SIZE;
                for y in 0..SECTION_SIZE as usize {
                    for z in 0..16 {
                        for x in 0..16 {
                            let state = section.block(x, y, z);
                            for (kind, heightmap) in HeightmapKind::ALL.into_iter().zip(&mut maps) {
                                heightmap.update(
                                    kind,
                                    &sections,
                                    min_y,
                                    x,
                                    section_y + y as i32,
                                    z,
                                    state,
                                );
                            }
                        }
                    }
                }
            }
        }
        for (kind, given) in HeightmapKind::ALL.into_iter().zip(heightmaps) {
            if let Some(words) = given {
                let position = HeightmapKind::ALL
                    .iter()
                    .position(|&candidate| candidate == kind)
                    .expect("HeightmapKind::ALL 里有每一种高度图");
                maps[position] = Heightmap::from_words(words, height)?;
            }
        }
        let block_entities = find_block_entities(&sections, min_y);
        let random_ticking_sections = random_ticking_mask(&sections);
        let mut chunk = Self {
            random_ticking_sections,
            sections,
            height,
            heightmaps: Box::new(maps),
            block_entities,
            signs: BTreeMap::new(),
            update_tags: BTreeMap::new(),
            preserved_block_entities: BTreeMap::new(),
            archive: ChunkArchiveMeta::default(),
            sky_light_sources: Box::default(),
        };
        chunk.initialize_light_sources();
        Ok(chunk)
    }

    /// 只给生成期光照用的区块：从世界生成的逐层方块直接建段，只算光引擎要读的东西。
    ///
    /// `layers` 是自下而上 `height.height()` 层，每层 256 格、下标 `x * 16 + z`。段的方块、
    /// 计数、哈希和天空光源表都和 [`from_sections`](Self::from_sections) 读盘组装的一样；
    /// 全是空气的段直接用空段。高度图、方块实体表和生物群系不填（光引擎不读），
    /// 所以这个区块不能交给世界或写盘。
    ///
    /// A chunk for generation-time light only: build sections straight from the
    /// worldgen block layers and compute only what the light engine reads.
    /// `layers` holds `height.height()` layers bottom-up, 256 cells each indexed
    /// `x * 16 + z`. Section blocks, counts, hashes and sky-light sources equal
    /// the disk assembly in [`from_sections`](Self::from_sections); all-air
    /// sections use the empty section. Heightmaps, block entities and biomes are
    /// left empty (the light engine does not read them), so this chunk must
    /// never reach the world or disk.
    pub(crate) fn for_light(height: LevelHeight, layers: &[Vec<u16>]) -> Result<Self, String> {
        if layers.len() != height.height() as usize || layers.iter().any(|layer| layer.len() != 256)
        {
            return Err("generated chunk has the wrong number of layers or cells".to_owned());
        }
        const AIR_CELL: u16 = mc_bamboo_data::state_cell(blocks::AIR);
        let mut sections = Vec::with_capacity(height.section_count());
        let mut values = [blocks::AIR; 4096];
        for section_layers in layers.as_chunks::<{ SECTION_SIZE as usize }>().0 {
            if section_layers
                .iter()
                .all(|layer| layer.iter().all(|&state| state == AIR_CELL))
            {
                sections.push(Section::empty(0));
                continue;
            }
            for (y, layer) in section_layers.iter().enumerate() {
                for x in 0..16 {
                    for z in 0..16 {
                        values[Section::block_index(x, y, z)] = u32::from(layer[x * 16 + z]);
                    }
                }
            }
            let (blocks, counts) = PalettedContainer::blocks_from_values(&values);
            sections.push(Section::from_disk(
                blocks,
                PalettedContainer::biomes(0),
                &counts,
            ));
        }
        let random_ticking_sections = random_ticking_mask(&sections);
        let mut chunk = Self {
            random_ticking_sections,
            sections,
            height,
            heightmaps: Box::new([Heightmap::EMPTY; HeightmapKind::ALL.len()]),
            block_entities: BTreeMap::new(),
            signs: BTreeMap::new(),
            update_tags: BTreeMap::new(),
            preserved_block_entities: BTreeMap::new(),
            archive: ChunkArchiveMeta::default(),
            sky_light_sources: Box::default(),
        };
        chunk.initialize_light_sources();
        Ok(chunk)
    }

    /// 生成期光照专用：在 [`for_light`](Self::for_light) 建的区块上改一格，只维护光引擎
    /// 要读的东西（段方块和段的非空气方块数）。高度图、方块实体表、随机刻掩码、段哈希
    /// 和段里别的计数都不动，所以改过的区块只能交给光引擎；天空光源表
    /// 也不动，改完一批以后由调用方调 [`initialize_light_sources`](Self::initialize_light_sources)
    /// 整张重算。`y` 必须在世界里。
    ///
    /// For generation-time light only: change one cell of a chunk built by
    /// [`for_light`](Self::for_light), maintaining just what the light engine reads
    /// (section blocks and non-air counts). Heightmaps, block entities, the
    /// random-tick mask, section hashes and the other section counts are untouched,
    /// so the chunk may only go to the light engine afterwards; the sky-light
    /// sources are untouched too: after a batch the
    /// caller recomputes them with
    /// [`initialize_light_sources`](Self::initialize_light_sources). `y` must be
    /// inside the world.
    pub(crate) fn set_block_for_light(
        &mut self,
        x: usize,
        y: i32,
        z: usize,
        state: u32,
        hint: &mut u32,
    ) {
        let (section, local_y) = self.locate(y);
        self.sections[section].set_block_for_light(x, local_y, z, state, hint);
    }

    /// 写入一个告示牌，坐标由调用方校验过。
    pub(crate) fn put_sign(
        &mut self,
        x: usize,
        y: i32,
        z: usize,
        content: SignContent,
    ) -> Result<(), ColumnPartsError> {
        if x >= 16 || z >= 16 || !self.height.contains(y) {
            return Err(ColumnPartsError::BadPosition { x, y, z });
        }
        self.signs.insert((y, z, x), content);
        Ok(())
    }

    /// 写入方块实体要发给客户端的 NBT，坐标由调用方校验过。
    pub(crate) fn put_update_tag(
        &mut self,
        x: usize,
        y: i32,
        z: usize,
        tag: Vec<u8>,
    ) -> Result<(), ColumnPartsError> {
        if x >= 16 || z >= 16 || !self.height.contains(y) {
            return Err(ColumnPartsError::BadPosition { x, y, z });
        }
        self.update_tags.insert((y, z, x), tag);
        Ok(())
    }

    /// 抄出这个区块里一块长方体的方块状态。`x`、`z` 是区块内坐标，`y` 是世界高度，都含起点
    /// 不含终点；`out[0]` 是起点那一格，往 z 走一格隔 `row` 个位置，往 y 走一格隔 `layer` 个。
    /// 世界高度以外的格子写 `outside`。
    ///
    /// Copies the block states of a box in this chunk. `x` and `z` are local and `y` is a world
    /// height, all half-open. `out[0]` is the first cell, one step along z is `row` places on and
    /// one step along y is `layer` places on. Cells outside the build height become `outside`.
    pub fn copy_blocks(
        &self,
        [x, z]: [std::ops::Range<usize>; 2],
        y: std::ops::Range<i32>,
        out: &mut [std::mem::MaybeUninit<u64>],
        [row, layer]: [usize; 2],
        outside: u64,
    ) {
        assert!(x.end <= 16 && z.end <= 16 && x.start < x.end && z.start < z.end);
        // 首尾相接的行并成一段抄。 / Rows that touch end to end are copied as one run.
        let (width, rows) = if x.len() == 16 && row == 16 {
            (16 * z.len(), 1)
        } else {
            (x.len(), z.len())
        };
        for (step, y) in y.enumerate() {
            let section = self
                .height
                .section_index(y >> 4)
                .and_then(|index| self.sections.get(index));
            for line in 0..rows {
                let at = step * layer + line * row;
                let cells = &mut out[at..at + width];
                match section {
                    Some(section) => section.blocks.copy_run(
                        Section::block_index(x.start, (y & 15) as usize, z.start + line),
                        cells,
                    ),
                    None => cells.fill(std::mem::MaybeUninit::new(outside)),
                }
            }
        }
    }

    pub fn sections(&self) -> &[Section] {
        &self.sections
    }
    /// 这个 16³ 段里有没有任何状态可能在碰撞收集里产生形状。
    ///
    /// 调色板里全是 `CollisionShapeKind::Empty`，或者整段都是同一种这种状态时，
    /// 每一格都是空气形状，扫描盒覆盖到的整段可以一次跳过。全局 ID 形式没有
    /// 调色板，保守返回 `true`。世界高度之外读到的是 `void_air`，没有形状。
    ///
    /// Whether a 16³ section can produce any collision shape. A palette made
    /// entirely of `CollisionShapeKind::Empty` states lets a whole covered
    /// section be skipped. The global-ID form has no palette and conservatively
    /// returns `true`. Outside the build height every cell reads as `void_air`,
    /// which has no shape.
    pub fn section_has_any_collision(&self, section_y: i32) -> bool {
        let index = self.height.section_index(section_y);
        let Some(section) = index.and_then(|index| self.sections.get(index)) else {
            return false;
        };
        section.maybe_has(|state| {
            mc_bamboo_data::collision_shape_kind(state) != mc_bamboo_data::CollisionShapeKind::Empty
        })
    }

    /// 这个 16³ 段里没有寻路的危险邻居方块（见 [`Section::is_safe_path_neighbor`]）。
    /// 世界高度外的段按「不安全」回答。
    ///
    /// Whether a 16³ section holds no dangerous pathfinding neighbour (see
    /// [`Section::is_safe_path_neighbor`]). Sections outside the build height answer false.
    pub fn section_is_safe_path_neighbor(&self, section_y: i32) -> bool {
        self.height
            .section_index(section_y)
            .and_then(|index| self.sections.get(index))
            .is_some_and(Section::is_safe_path_neighbor)
    }

    /// `section_y` 是 `pos.y >> 4` 的整段方块状态哈希，红石缓存的段哈希键读它。
    /// 不在世界高度内时返回 `None`；只在内存里，不进存档。
    pub fn section_hash(&self, section_y: i32) -> Option<u128> {
        let index = self.height.section_index(section_y)?;
        Some(self.sections.get(index)?.block_hash())
    }

    /// 每一列最低的天空光源。
    pub fn sky_light_sources(&self) -> &SkyLightSources {
        &self.sky_light_sources
    }

    /// `initializeLightSources`：按现在的方块重算天空光源，生成完区块、开始算光照之前调用一次。
    pub fn initialize_light_sources(&mut self) {
        *self.sky_light_sources = SkyLightSources::fill_from(self);
    }

    /// `ChunkSkyLightSources.update`：`(x, y, z)` 换了方块，光照性质也变了。
    pub fn update_sky_light_sources(&mut self, x: usize, y: i32, z: usize) {
        if let Some(lowest) = updated_lowest_source(self, x, y, z) {
            self.sky_light_sources.set(x, z, lowest);
        }
    }

    /// 和 [`block`](Self::block) 相同，但世界外是空气，官方 `LevelChunk.getBlockState` 的做法。
    pub fn block_or_air(&self, x: usize, y: i32, z: usize) -> u32 {
        if self.height.contains(y) {
            self.block(x, y, z)
        } else {
            blocks::AIR
        }
    }

    /// 这一高度所在的区块段只有空气。
    pub fn is_section_empty(&self, y: i32) -> bool {
        self.section_at(y).0.is_empty()
    }

    /// 区块里的方块实体，按高度、z、x 升序。
    pub fn block_entities(&self) -> impl Iterator<Item = BlockEntity> + '_ {
        self.block_entities
            .iter()
            .map(|(&(y, z, x), &kind)| BlockEntity { x, y, z, kind })
    }

    /// 高度在 `min_y..=max_y` 里的方块实体，顺序同 [`block_entities`](Self::block_entities)。
    ///
    /// The block entities at heights `min_y..=max_y`, ordered like
    /// [`block_entities`](Self::block_entities).
    pub fn block_entities_between(
        &self,
        min_y: i32,
        max_y: i32,
    ) -> impl Iterator<Item = BlockEntity> + '_ {
        self.block_entities
            .range((min_y, 0, 0)..=(max_y, usize::MAX, usize::MAX))
            .map(|(&(y, z, x), &kind)| BlockEntity { x, y, z, kind })
    }

    /// 这一格的告示牌内容。没写过时返回 `None`。
    pub fn sign(&self, x: usize, y: i32, z: usize) -> Option<&SignContent> {
        self.signs.get(&(y, z, x))
    }

    /// 写入告示牌内容。
    pub fn set_sign(&mut self, x: usize, y: i32, z: usize, content: SignContent) {
        self.signs.insert((y, z, x), content);
    }

    /// 方块实体发给客户端的 NBT，键和 [`block_entities`](Self::block_entities) 的顺序相同。
    pub(crate) fn update_tags(&self) -> impl Iterator<Item = (usize, i32, usize, &[u8])> + '_ {
        self.update_tags
            .iter()
            .map(|(&(y, z, x), tag)| (x, y, z, tag.as_slice()))
    }

    /// 有内容的告示牌，键和 [`block_entities`](Self::block_entities) 的顺序相同。
    pub fn signs(&self) -> impl Iterator<Item = (usize, i32, usize, &SignContent)> + '_ {
        self.signs
            .iter()
            .map(|(&(y, z, x), content)| (x, y, z, content))
    }

    /// 这一格的方块实体要发给客户端的 NBT。没有时返回 `None`，和官方的空标签一样不发。
    pub fn update_tag(&self, x: usize, y: i32, z: usize) -> Option<&[u8]> {
        self.update_tags.get(&(y, z, x)).map(Vec::as_slice)
    }

    /// 这一格读盘时原样保留的方块实体条目，按位置挂在类型表旁边。
    pub fn preserved_block_entity(&self, x: usize, y: i32, z: usize) -> Option<&Tag> {
        self.preserved_block_entities
            .get(&(y, z, x))
            .map(|(_, tag)| tag)
    }

    /// 取走这一格原样保留的方块实体条目。
    ///
    /// Take this cell's preserved block entity entry.
    pub(crate) fn take_preserved_block_entity(
        &mut self,
        x: usize,
        y: i32,
        z: usize,
    ) -> Option<Tag> {
        self.preserved_block_entities
            .remove(&(y, z, x))
            .map(|(_, tag)| tag)
    }

    /// 读盘时挂上一条原样保留的方块实体条目。
    ///
    /// 坐标合法才收；类型要和当前类型表一致。坐标在别的区块、或者方块状态已经
    /// 不是这种方块实体时，官方 `SerializableChunkData.parse` 会把它放进
    /// `pendingBlockEntities` 并在写盘时原样列出，所以这里也保留，只把类型记成 -1。
    pub fn put_preserved_block_entity(
        &mut self,
        x: usize,
        y: i32,
        z: usize,
        kind: i32,
        tag: Tag,
    ) -> Result<(), ColumnPartsError> {
        if x >= 16 || z >= 16 || !self.height.contains(y) {
            return Err(ColumnPartsError::BadPosition { x, y, z });
        }
        let key = (y, z, x);
        let live = self.block_entities.get(&key) == Some(&kind);
        self.preserved_block_entities
            .insert(key, (if live { kind } else { -1 }, tag));
        Ok(())
    }

    /// 所有原样保留的方块实体条目，键和 [`block_entities`](Self::block_entities) 的顺序相同。
    pub fn preserved_block_entities(
        &self,
    ) -> impl Iterator<Item = (usize, i32, usize, i32, &Tag)> + '_ {
        self.preserved_block_entities
            .iter()
            .map(|(&(y, z, x), &(kind, ref tag))| (x, y, z, kind, tag))
    }

    /// 读盘带来的顶层附加信息。
    pub fn archive(&self) -> &ChunkArchiveMeta {
        &self.archive
    }

    pub(crate) fn preserved_fields_mut(&mut self) -> &mut Vec<(String, Tag)> {
        &mut self.archive.preserved
    }

    pub(crate) fn clear_post_processing(&mut self) {
        self.archive.post_processing = None;
    }

    /// 只改 `InhabitedTime`：[`crate::store::ChunkStore`] 把单独记的累计值写回要存盘或
    /// 搬走的那一份。
    pub fn set_inhabited_time(&mut self, ticks: i64) {
        self.archive.inhabited_time = ticks;
    }

    /// 只改存档里的生成阶段（官方 `ChunkAccess.setPersistedStatus`）。生成流水线交回
    /// 半成品时用它如实标出这一柱跑到了哪一步，不必复制整份附加信息。
    ///
    /// Set only the persisted generation stage (vanilla
    /// `ChunkAccess.setPersistedStatus`), so a half-built column handed back by
    /// the pipeline says how far it really got without cloning the metadata.
    pub fn set_persisted_status(&mut self, status: crate::ticket::ChunkStatus) {
        self.archive.status = status;
    }

    /// 读盘组装时写入顶层附加信息。
    pub fn set_archive(&mut self, archive: ChunkArchiveMeta) {
        self.archive = archive;
    }

    /// 写入方块实体要发给客户端的 NBT。`None` 表示这一格没有要发的内容。
    pub fn set_update_tag(&mut self, x: usize, y: i32, z: usize, tag: Option<Vec<u8>>) {
        match tag {
            Some(tag) => self.update_tags.insert((y, z, x), tag),
            None => self.update_tags.remove(&(y, z, x)),
        };
    }

    /// 把世界高度拆成区块段下标和段内高度。超出世界时 panic。
    ///
    /// 段下标只查一次界：低于世界的高度相减以后按无符号数是个很大的数，和高于世界的一样
    /// 落在 `sections` 外面。
    ///
    /// Split a world height into a section index and the height inside it;
    /// panics outside the world. One bounds check covers both ends: below the
    /// world the unsigned offset is huge and lands past `sections` too.
    #[inline]
    fn locate(&self, y: i32) -> (usize, usize) {
        let offset = y.wrapping_sub(self.height.min_y()) as u32;
        let index = (offset >> 4) as usize;
        if index >= self.sections.len() {
            outside_world(y);
        }
        (index, (offset & 15) as usize)
    }

    /// 这一高度所在的区块段和段内高度。超出世界时 panic。
    #[inline]
    fn section_at(&self, y: i32) -> (&Section, usize) {
        let offset = y.wrapping_sub(self.height.min_y()) as u32;
        let Some(section) = self.sections.get((offset >> 4) as usize) else {
            outside_world(y);
        };
        (section, (offset & 15) as usize)
    }

    /// 哪些区块段里有会随机刻的方块或流体（官方 `LevelChunkSection.isRandomlyTicking`）：
    /// 第 i 位对应从世界底部数起的第 i 段。
    pub fn randomly_ticking_sections(&self) -> u32 {
        // 调试构建里每次都和逐段数出来的对一遍：哪条改区块段的路径忘了维护位图，
        // 跑到随机刻的测试都会在这里停下。
        debug_assert_eq!(
            self.random_ticking_sections,
            random_ticking_mask(&self.sections),
            "随机刻的区块段位图和区块段对不上"
        );
        self.random_ticking_sections
    }

    /// 读取方块状态。`x` 和 `z` 是区块内坐标，`y` 是世界高度。
    #[inline]
    pub fn block(&self, x: usize, y: i32, z: usize) -> u32 {
        let (section, local_y) = self.section_at(y);
        section.block(x, local_y, z)
    }

    /// 读取方块状态，高度按离世界底部的层数给（调用方已经按同一个世界高度查过界）。
    /// 热路径用：层数在查区块之前就算好了，不用等区块里的高度。
    ///
    /// Read a block by its offset from the world bottom (already bounds-checked
    /// by the caller against the same world height). For hot paths that compute
    /// the offset before the chunk lookup.
    #[inline]
    pub(crate) fn block_at_offset(&self, x: usize, offset: u32, z: usize) -> u32 {
        debug_assert!(
            offset < self.height.height() as u32,
            "层数 {offset} 超出了世界范围"
        );
        self.sections[(offset >> 4) as usize].block(x, (offset & 15) as usize, z)
    }

    /// 设置方块状态。`x` 和 `z` 是区块内坐标，`y` 是世界高度。
    ///
    /// 和官方 `LevelChunk.setBlockState` 一样，只有换成别的方块时才丢掉方块实体：
    /// 旋转、含水这些状态变化不影响告示牌上的字。
    pub fn set_block(&mut self, x: usize, y: i32, z: usize, state: u32) {
        let previous = self.block(x, y, z);
        let (section, local_y) = self.locate(y);
        self.sections[section].set_block(x, local_y, z, state);
        let bit = 1 << section;
        if self.sections[section].is_randomly_ticking() {
            self.random_ticking_sections |= bit;
        } else {
            self.random_ticking_sections &= !bit;
        }
        // 官方 `LevelChunk.setBlockState`：区块段先写，再用新状态更新每一张高度图。
        let min_y = self.height.min_y();
        for (kind, heightmap) in HeightmapKind::ALL
            .into_iter()
            .zip(self.heightmaps.iter_mut())
        {
            heightmap.update(kind, &self.sections, min_y, x, y, z, state);
        }

        let key = (y, z, x);
        let old_kind = self.block_entities.get(&key).copied();
        if !is_same_block(previous, state) {
            self.signs.remove(&key);
            self.update_tags.remove(&key);
        }
        let kind = block_of_state(state).and_then(|block| block.block_entity_type);
        match kind {
            Some(kind) => {
                self.block_entities.insert(key, kind);
            }
            None => {
                self.block_entities.remove(&key);
            }
        }
        // 保留的条目属于「这个位置的这一个方块实体」：类型换了或方块没了就丢掉。
        if old_kind.is_none_or(|old| Some(old) != kind) {
            self.preserved_block_entities.remove(&key);
        }
    }

    /// 这一列最高方块上方第一格的高度。整列都是空气时返回世界最低的一层。
    pub fn surface_y(&self, x: usize, z: usize) -> i32 {
        let height = self.height;
        (height.min_y()..height.top_y())
            .rev()
            .find(|&y| self.block(x, y, z) != blocks::AIR)
            .map_or(height.min_y(), |y| y + 1)
    }

    /// 编码一种高度图：每列存地面上面一格相对世界底部的高度，下标顺序是 z、x。
    pub fn heightmap(&self, kind: HeightmapKind) -> Vec<u64> {
        let position = HeightmapKind::ALL
            .iter()
            .position(|&candidate| candidate == kind)
            .expect("HeightmapKind::ALL 里有每一种高度图");
        pack_values(
            self.heightmaps[position].columns.into_iter().map(u32::from),
            heightmap_bits(self.height),
        )
    }

    /// `getHeightmapPos(kind, pos).getY()`：这一列在高度图里的世界高度。
    pub fn heightmap_y(&self, kind: HeightmapKind, x: usize, z: usize) -> i32 {
        let position = HeightmapKind::ALL
            .iter()
            .position(|&candidate| candidate == kind)
            .expect("HeightmapKind::ALL 里有每一种高度图");
        self.height.min_y() + i32::from(self.heightmaps[position].columns[Heightmap::index(x, z)])
    }

    /// 按 `LevelChunkSection.fillBiomesFromNoise` 的顺序重建群系容器。
    ///
    /// Rebuild biome containers in `LevelChunkSection.fillBiomesFromNoise` order.
    pub(crate) fn resolve_biomes(
        &self,
        resolve: impl Fn(BlockPos, u32) -> u32,
    ) -> (Vec<PalettedContainer>, i32) {
        let mut changed = 0;
        let mut palettes = Vec::with_capacity(self.sections.len());
        for (section_index, section) in self.sections.iter().enumerate() {
            let old = section.biomes();
            let first = match old.palette() {
                PaletteView::Single(id) => id,
                PaletteView::Indirect(ids) => ids[0],
                PaletteView::Global => 0,
            };
            let mut new = old.filled_like(first);
            let base_y = self.height.min_y() + section_index as i32 * 16;
            for x in 0..4 {
                for y in 0..4 {
                    for z in 0..4 {
                        let index = y * 16 + z * 4 + x;
                        let cell = BlockPos::new(x as i32 * 4, base_y + y as i32 * 4, z as i32 * 4);
                        let previous = old.get(index);
                        let biome = resolve(cell, previous);
                        changed += i32::from(previous != biome);
                        new.set(index, biome);
                    }
                }
            }
            palettes.push(new);
        }
        (palettes, changed)
    }

    /// 安装已重建的群系容器。
    ///
    /// Install rebuilt biome containers.
    pub(crate) fn set_biome_palettes(&mut self, palettes: Vec<PalettedContainer>) {
        for (section, biome) in self.sections.iter_mut().zip(palettes) {
            section.biomes = biome;
        }
    }

    /// 这一格所在 quart 位置的群系注册表 ID，读区块段的群系调色板。
    pub fn biome_at(&self, x: usize, y: i32, z: usize) -> u32 {
        let (section, local_y) = self.section_at(y);
        let quart_x = (x / 4) & 3;
        let quart_y = local_y / 4;
        let quart_z = (z / 4) & 3;
        let index = quart_y * 16 + quart_z * 4 + quart_x;
        section.biomes().get(index)
    }

    /// `ChunkAccess.getNoiseBiome(quartX, quartY, quartZ)`：quart y 先夹进区块的高度，
    /// 再读那一段的群系调色板。quart x / z 只看低两位（区块内的格子）。
    ///
    /// `ChunkAccess.getNoiseBiome(quartX, quartY, quartZ)`: clamp the quart y into the
    /// chunk height, then read that section's biome palette. Only the low two bits of
    /// the quart x / z are used (the cell within the chunk).
    pub fn noise_biome(&self, quart_x: i32, quart_y: i32, quart_z: i32) -> u32 {
        let min = self.height.min_y() >> 2;
        let max = min + (self.height.height() >> 2) - 1;
        let quart_y = quart_y.clamp(min, max) - min;
        let section = (quart_y >> 2) as usize;
        let index =
            ((quart_y & 3) as usize) * 16 + ((quart_z & 3) as usize) * 4 + (quart_x & 3) as usize;
        self.sections[section].biomes().get(index)
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::registries::block_entity_type;

    use super::*;
    use crate::{MIN_Y, WORLD_HEIGHT};

    const HEIGHTMAP_BITS: u8 = heightmap_bits(LevelHeight::OVERWORLD);

    #[test]
    fn places_blocks_in_the_right_section() {
        let mut chunk = Chunk::empty(0);
        chunk.set_block(1, MIN_Y, 2, blocks::STONE);
        chunk.set_block(3, 0, 4, blocks::DIRT);

        assert_eq!(chunk.block(1, MIN_Y, 2), blocks::STONE);
        assert_eq!(chunk.block(3, 0, 4), blocks::DIRT);
        assert_eq!(chunk.sections()[0].block_count(), 1);
        assert_eq!(chunk.sections()[4].block_count(), 1);
    }

    #[test]
    fn replacing_a_block_keeps_the_count() {
        let mut chunk = Chunk::empty(0);
        chunk.set_block(0, 0, 0, blocks::STONE);
        chunk.set_block(0, 0, 0, blocks::DIRT);
        assert_eq!(chunk.sections()[4].block_count(), 1);

        chunk.set_block(0, 0, 0, blocks::AIR);
        assert_eq!(chunk.sections()[4].block_count(), 0);
    }

    #[test]
    fn sections_know_when_something_ticks_randomly() {
        let mut chunk = Chunk::empty(0);
        chunk.set_block(0, 0, 0, blocks::STONE);
        assert!(!chunk.sections()[4].is_randomly_ticking());

        chunk.set_block(0, 0, 0, blocks::GRASS_BLOCK);
        chunk.set_block(1, 0, 0, blocks::LAVA);
        assert!(chunk.sections()[4].is_randomly_ticking());

        chunk.set_block(0, 0, 0, blocks::DIRT);
        assert!(chunk.sections()[4].is_randomly_ticking());
        chunk.set_block(1, 0, 0, blocks::AIR);
        assert!(!chunk.sections()[4].is_randomly_ticking());
    }

    #[test]
    fn surface_is_the_first_air_above_the_top_block() {
        let mut chunk = Chunk::empty(0);
        assert_eq!(chunk.surface_y(0, 0), MIN_Y);

        chunk.set_block(0, 10, 0, blocks::STONE);
        assert_eq!(chunk.surface_y(0, 0), 11);
    }

    /// 从编码好的高度图里读出 `(x, z)` 这一列。
    fn column_height(chunk: &Chunk, kind: HeightmapKind, x: usize, z: usize) -> u32 {
        let heightmap = chunk.heightmap(kind);
        let index = x + z * 16;
        let per_word = 64 / HEIGHTMAP_BITS as usize;
        let shift = (index % per_word) * HEIGHTMAP_BITS as usize;
        ((heightmap[index / per_word] >> shift) & ((1 << HEIGHTMAP_BITS) - 1)) as u32
    }

    #[test]
    fn heightmap_is_relative_to_the_world_bottom() {
        let mut chunk = Chunk::empty(0);
        chunk.set_block(1, MIN_Y, 0, blocks::STONE);

        let heightmap = chunk.heightmap(HeightmapKind::WorldSurface);
        assert_eq!(heightmap.len(), 37);
        // 第二列的高度是 1，紧跟在第一列的 9 位之后。
        assert_eq!(heightmap[0], 1 << 9);
        assert_eq!(column_height(&chunk, HeightmapKind::WorldSurface, 1, 0), 1);
    }

    #[test]
    fn breaking_the_top_block_finds_the_next_ground() {
        let mut chunk = Chunk::empty(0);
        chunk.set_block(0, MIN_Y, 0, blocks::STONE);
        chunk.set_block(0, MIN_Y + 1, 0, blocks::DIRT);
        assert_eq!(column_height(&chunk, HeightmapKind::WorldSurface, 0, 0), 2);

        chunk.set_block(0, MIN_Y + 1, 0, blocks::AIR);
        assert_eq!(column_height(&chunk, HeightmapKind::WorldSurface, 0, 0), 1);

        chunk.set_block(0, MIN_Y, 0, blocks::AIR);
        assert_eq!(column_height(&chunk, HeightmapKind::WorldSurface, 0, 0), 0);
    }

    #[test]
    fn leaves_count_for_every_heightmap_except_the_one_without_leaves() {
        let mut chunk = Chunk::empty(0);
        chunk.set_block(0, 0, 0, blocks::STONE);
        chunk.set_block(0, 5, 0, blocks::OAK_LEAVES);

        let height = |kind| column_height(&chunk, kind, 0, 0);
        // 世界底部是 -64，地面在 (0, 0, 0)，树叶在 (0, 5, 0)，高度从世界底部算。
        assert_eq!(height(HeightmapKind::WorldSurface), 70);
        assert_eq!(height(HeightmapKind::OceanFloor), 70);
        assert_eq!(height(HeightmapKind::MotionBlocking), 70);
        assert_eq!(height(HeightmapKind::MotionBlockingNoLeaves), 65);

        chunk.set_block(0, 5, 0, blocks::AIR);
        assert_eq!(
            column_height(&chunk, HeightmapKind::MotionBlocking, 0, 0),
            65
        );
    }

    #[test]
    fn water_counts_only_where_the_predicate_accepts_fluid() {
        let mut chunk = Chunk::empty(0);
        chunk.set_block(0, 0, 0, blocks::STONE);
        chunk.set_block(0, 5, 0, blocks::WATER);

        let height = |kind| column_height(&chunk, kind, 0, 0);
        // 水不是空气，所以是最高的非空气方块；它不在挡运动标签里，海洋地面不看它。
        assert_eq!(height(HeightmapKind::WorldSurface), 70);
        assert_eq!(height(HeightmapKind::OceanFloor), 65);
        assert_eq!(height(HeightmapKind::MotionBlocking), 70);
        assert_eq!(height(HeightmapKind::MotionBlockingNoLeaves), 70);
    }

    #[test]
    fn glass_counts_because_it_is_in_the_motion_tags() {
        let mut chunk = Chunk::empty(0);
        chunk.set_block(0, 0, 0, blocks::STONE);
        chunk.set_block(0, 5, 0, blocks::GLASS);

        let height = |kind| column_height(&chunk, kind, 0, 0);
        assert_eq!(height(HeightmapKind::WorldSurface), 70);
        assert_eq!(height(HeightmapKind::OceanFloor), 70);
        assert_eq!(height(HeightmapKind::MotionBlocking), 70);
        assert_eq!(height(HeightmapKind::MotionBlockingNoLeaves), 70);
    }

    #[test]
    fn short_grass_is_surface_but_not_motion_blocking() {
        let mut chunk = Chunk::empty(0);
        chunk.set_block(0, 0, 0, blocks::STONE);
        chunk.set_block(0, 5, 0, blocks::SHORT_GRASS);

        let height = |kind| column_height(&chunk, kind, 0, 0);
        assert_eq!(height(HeightmapKind::WorldSurface), 70);
        assert_eq!(height(HeightmapKind::OceanFloor), 65);
        assert_eq!(height(HeightmapKind::MotionBlocking), 65);
        assert_eq!(height(HeightmapKind::MotionBlockingNoLeaves), 65);
    }

    #[test]
    fn waterlogged_blocks_count_as_fluid() {
        let mut chunk = Chunk::empty(0);
        // 海草默认含水，但不在挡运动的标签里。
        chunk.set_block(0, MIN_Y, 0, blocks::SEAGRASS);
        assert_ne!(chunk.sections()[0].fluid_count(), 0);
        assert_eq!(
            column_height(&chunk, HeightmapKind::MotionBlocking, 0, 0),
            1
        );
        assert_eq!(column_height(&chunk, HeightmapKind::OceanFloor, 0, 0), 0);
    }

    #[test]
    fn section_header_counts_blocks_and_fluids() {
        let mut chunk = Chunk::empty(0);
        chunk.set_block(0, 0, 0, blocks::WATER);
        chunk.set_block(1, 0, 0, blocks::STONE);

        let section = &chunk.sections()[4];
        assert_eq!(section.block_count(), 2);
        assert_eq!(section.fluid_count(), 1);

        chunk.set_block(0, 0, 0, blocks::STONE);
        assert_eq!(chunk.sections()[4].block_count(), 2);
        assert_eq!(chunk.sections()[4].fluid_count(), 0);
    }

    #[test]
    fn generated_heightmap_types_have_a_kind() {
        let live: Vec<HeightmapKind> = heightmaps::TYPES
            .iter()
            .filter(|heightmap| heightmap.keep_after_worldgen)
            .filter_map(HeightmapKind::of_type)
            .collect();
        assert_eq!(live.len(), HeightmapKind::ALL.len());
        for kind in HeightmapKind::ALL {
            assert!(live.contains(&kind), "{kind:?}");
        }
        for heightmap in heightmaps::TYPES
            .iter()
            .filter(|heightmap| heightmap.send_to_client)
        {
            assert!(
                HeightmapKind::of_type(heightmap).is_some(),
                "{}",
                heightmap.name
            );
        }
    }

    #[test]
    #[should_panic(expected = "超出了世界范围")]
    fn rejects_heights_outside_the_world() {
        Chunk::empty(0).block(0, MIN_Y - 1, 0);
    }

    #[test]
    fn records_block_entities_of_every_state_of_a_block() {
        let mut chunk = Chunk::empty(0);
        chunk.set_block(3, -60, 5, blocks::CHEST);
        // 同一个方块的其他状态也是方块实体，比如朝向不同的箱子。
        chunk.set_block(4, -60, 5, blocks::CHEST + 1);
        chunk.set_block(5, -60, 5, blocks::STONE);

        let entity = |x| BlockEntity {
            x,
            y: -60,
            z: 5,
            kind: block_entity_type::CHEST,
        };
        assert_eq!(
            chunk.block_entities().collect::<Vec<_>>(),
            [entity(3), entity(4)]
        );
    }

    #[test]
    fn replacing_a_block_entity_updates_the_list() {
        let mut chunk = Chunk::empty(0);
        chunk.set_block(0, 0, 0, blocks::CHEST);

        chunk.set_block(0, 0, 0, blocks::OAK_WALL_SIGN);
        let kinds: Vec<_> = chunk.block_entities().map(|entity| entity.kind).collect();
        assert_eq!(kinds, [block_entity_type::SIGN]);

        chunk.set_block(0, 0, 0, blocks::AIR);
        assert_eq!(chunk.block_entities().count(), 0);
    }

    /// 保留条目跟着类型表：换个状态（不改方块）还在，换类型或拆掉方块就丢。
    #[test]
    fn preserved_block_entities_follow_the_type_table() {
        use mc_bamboo_data::registries::block_entity_type as kinds;
        use mc_bamboo_nbt::Tag;

        let tag = Tag::Compound(vec![("Unknown".to_owned(), Tag::Byte(3))]);
        let mut chunk = Chunk::empty(0);
        chunk.set_block(3, -60, 5, blocks::CHEST);
        chunk
            .put_preserved_block_entity(3, -60, 5, kinds::CHEST, tag.clone())
            .expect("位置合法");
        assert_eq!(chunk.preserved_block_entity(3, -60, 5), Some(&tag));
        // 同一方块的另一种状态（旋转等）不丢。
        chunk.set_block(3, -60, 5, blocks::CHEST + 1);
        assert_eq!(chunk.preserved_block_entity(3, -60, 5), Some(&tag));
        // 换成另一种方块实体：旧内容不能挂到熔炉上。
        chunk.set_block(3, -60, 5, blocks::FURNACE);
        assert!(chunk.preserved_block_entity(3, -60, 5).is_none());
        chunk
            .put_preserved_block_entity(3, -60, 5, kinds::FURNACE, tag.clone())
            .expect("位置合法");
        assert_eq!(chunk.preserved_block_entity(3, -60, 5), Some(&tag));
        chunk.set_block(3, -60, 5, blocks::AIR);
        assert!(chunk.preserved_block_entity(3, -60, 5).is_none());
    }

    #[test]
    fn block_entity_order_does_not_depend_on_placement_order() {
        let positions = [(1, 7, 2), (2, -60, 9), (0, 7, 2), (0, 7, 1)];
        let mut forward = Chunk::empty(0);
        let mut backward = Chunk::empty(0);
        for (x, y, z) in positions {
            forward.set_block(x, y, z, blocks::CHEST);
        }
        for (x, y, z) in positions.into_iter().rev() {
            backward.set_block(x, y, z, blocks::CHEST);
        }

        let order = |chunk: &Chunk| {
            chunk
                .block_entities()
                .map(|entity| (entity.y, entity.z, entity.x))
                .collect::<Vec<_>>()
        };
        assert_eq!(order(&forward), order(&backward));
        assert_eq!(
            order(&forward),
            [(-60, 9, 2), (7, 1, 0), (7, 2, 0), (7, 2, 1)]
        );
    }

    /// 随机改几千次方块，增量计数必须一直等于逐格重算。
    #[test]
    fn dangerous_path_neighbor_count_tracks_thousands_of_random_writes() {
        let mut chunk = Chunk::empty(0);
        for section in chunk.sections() {
            assert_eq!(section.dangerous_path_neighbor_count(), 0);
            assert!(section.is_safe_path_neighbor());
        }
        let mut seed = 0x9876_5432_10fe_dcba_u64;
        for _ in 0..4000 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let x = (seed >> 16) as usize & 15;
            let z = (seed >> 24) as usize & 15;
            let y = MIN_Y + ((seed >> 32) as i32).rem_euclid(WORLD_HEIGHT);
            let state = (seed >> 48) as u32 % 96;
            chunk.set_block(x, y, z, state);
            let (index, _) = chunk.locate(y);
            let section = &chunk.sections()[index];
            let expected = section.count_dangerous_path_neighbors();
            assert_eq!(section.dangerous_path_neighbor_count(), expected);
            assert_eq!(section.is_safe_path_neighbor(), expected == 0);
        }
    }

    /// 读盘组装和生成期光照的段也带正确的危险方块计数。
    #[test]
    fn assembled_sections_count_dangerous_path_neighbors() {
        let mut source = Chunk::empty(0);
        source.set_block(3, MIN_Y + 2, 4, blocks::STONE);
        source.set_block(15, MIN_Y + 15, 15, blocks::CACTUS);
        source.set_block(8, 0, 8, blocks::WATER);
        let rebuilt = Chunk::from_sections(
            LevelHeight::OVERWORLD,
            source.sections().to_vec(),
            &[None, None, None, None],
        )
        .expect("读盘组装");
        for (index, section) in rebuilt.sections().iter().enumerate() {
            assert_eq!(
                section.dangerous_path_neighbor_count(),
                source.sections()[index].dangerous_path_neighbor_count(),
                "段 {index} 的危险方块计数在读盘组装后变了"
            );
        }
        // 一整段全是危险方块，另一整段全是安全方块，覆盖两种调色板形式。
        let mut layers =
            vec![vec![mc_bamboo_data::state_cell(blocks::AIR); 256]; WORLD_HEIGHT as usize];
        for layer in layers.iter_mut().take(16) {
            layer.fill(mc_bamboo_data::state_cell(blocks::CACTUS));
        }
        for layer in layers.iter_mut().skip(16).take(16) {
            layer.fill(mc_bamboo_data::state_cell(blocks::STONE));
        }
        let light = Chunk::for_light(LevelHeight::OVERWORLD, &layers).expect("生成期光照区块");
        assert_eq!(light.sections()[0].dangerous_path_neighbor_count(), 4096);
        assert_eq!(light.sections()[1].dangerous_path_neighbor_count(), 0);
        assert!(light.sections()[1].is_safe_path_neighbor());
    }

    /// 改坏确认：随便漏维护一次增减，调试断言和逐格重算都会抓到。
    #[test]
    fn ignoring_a_dangerous_write_would_not_match_the_full_recount() {
        let mut chunk = Chunk::empty(0);
        chunk.set_block(2, MIN_Y + 3, 5, blocks::CACTUS);
        let (index, _) = chunk.locate(MIN_Y + 3);
        let before = chunk.sections()[index].dangerous_path_neighbor_count();
        assert_eq!(before, 1);
        assert_eq!(chunk.sections()[index].count_dangerous_path_neighbors(), 1);
        // 换了空气后计数要归零，不能停在旧值。
        chunk.set_block(2, MIN_Y + 3, 5, blocks::AIR);
        assert_eq!(
            chunk.sections()[index].dangerous_path_neighbor_count(),
            before - 1
        );
    }

    /// 随机改几千次方块，每改一次都对一遍增量哈希和整段重算。
    #[test]
    fn section_hash_tracks_thousands_of_random_writes() {
        let mut chunk = Chunk::empty(0);
        for section in chunk.sections() {
            assert_eq!(section.block_hash(), empty_section_hash());
        }
        let mut seed = 0x1234_5678_9abc_def0_u64;
        for _ in 0..4000 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let x = (seed >> 16) as usize & 15;
            let z = (seed >> 24) as usize & 15;
            let y = MIN_Y + ((seed >> 32) as i32).rem_euclid(WORLD_HEIGHT);
            let state = (seed >> 48) as u32 % 64;
            chunk.set_block(x, y, z, state);
            let (section, local_y) = chunk.locate(y);
            let expected = section_hash(|cx, cy, cz| {
                let world_y = MIN_Y + section as i32 * SECTION_SIZE + cy as i32;
                chunk.block(cx, world_y, cz)
            });
            assert_eq!(chunk.sections()[section].block_hash(), expected);
            assert_eq!(chunk.section_hash(y >> 4), Some(expected));
            assert_eq!(local_y, (y - MIN_Y) as usize % 16);
        }
    }

    /// 读盘组装的段也带正确的哈希（不逐格重放 `set_block`）。
    #[test]
    fn from_disk_sections_are_hashed() {
        let mut source = Chunk::empty(0);
        source.set_block(3, MIN_Y + 2, 4, blocks::STONE);
        source.set_block(15, MIN_Y + 15, 15, blocks::DIRT);
        let rebuilt = Chunk::from_sections(
            LevelHeight::OVERWORLD,
            source.sections().to_vec(),
            &[None, None, None, None],
        )
        .expect("读盘组装");
        for (index, section) in rebuilt.sections().iter().enumerate() {
            assert_eq!(
                section.block_hash(),
                source.sections()[index].block_hash(),
                "段 {index} 的哈希在读盘组装后变了"
            );
        }
    }

    /// 读盘组装的段先不算哈希：没问过时写方块、问过后再写，读出来都等于整段重算。
    /// Disk sections hash lazily: writes before and after the first request both
    /// leave a hash equal to a full rescan.
    #[test]
    fn lazily_hashed_sections_follow_writes_before_and_after_the_first_request() {
        let mut source = Chunk::empty(0);
        source.set_block(3, MIN_Y + 2, 4, blocks::STONE);
        let disk_sections = source
            .sections()
            .iter()
            .map(|section| {
                Section::from_disk(
                    section.blocks.clone(),
                    section.biomes.clone(),
                    &section.blocks.index_counts(),
                )
            })
            .collect();
        let mut rebuilt = Chunk::from_sections(
            LevelHeight::OVERWORLD,
            disk_sections,
            &[None, None, None, None],
        )
        .expect("读盘组装");
        assert!(rebuilt.sections()[0].block_hash.get().is_none());
        let full =
            |chunk: &Chunk| section_hash(|cx, cy, cz| chunk.block(cx, MIN_Y + cy as i32, cz));
        // 没问过哈希时写方块：不维护，第一次问时整段算。
        rebuilt.set_block(5, MIN_Y + 7, 9, blocks::DIRT);
        assert!(rebuilt.sections()[0].block_hash.get().is_none());
        assert_eq!(rebuilt.section_hash(MIN_Y >> 4), Some(full(&rebuilt)));
        // 问过以后写方块：按格增量维护。
        rebuilt.set_block(5, MIN_Y + 7, 9, blocks::GLASS);
        rebuilt.set_block(0, MIN_Y, 0, blocks::STONE);
        assert_eq!(
            *rebuilt.sections()[0].block_hash.get().expect("已经算过"),
            full(&rebuilt)
        );
        // 克隆带着算好的值。
        let cloned = rebuilt.clone();
        assert_eq!(
            cloned.sections()[0].block_hash.get(),
            rebuilt.sections()[0].block_hash.get()
        );
    }

    /// 批量抄出来的每一格都和逐格读的一样：几种位数、跨段、超出世界高度、各种宽窄。
    /// Every copied cell equals a single read: several widths of palette, across sections, past
    /// the build height and for boxes of any shape.
    #[test]
    fn copied_blocks_equal_single_reads() {
        const OUT: u64 = u64::MAX;
        let mut chunk = Chunk::empty(0);
        // 每一段放的状态种数不同：1 种、几种、几十种、几百种（不用调色板）。
        // Sections hold one, a few, dozens and hundreds (no palette) of distinct states.
        for (section, kinds) in [(0, 1), (1, 3), (2, 20), (3, 40), (4, 200), (5, 700)] {
            for cell in 0..4096u32 {
                let y = MIN_Y + section * 16 + (cell >> 8) as i32;
                let state = cell.wrapping_mul(2_654_435_761) % kinds + 1;
                chunk.set_block(cell as usize & 15, y, cell as usize >> 4 & 15, state);
            }
        }
        for (x, z, y) in [
            (0..16, 0..16, MIN_Y - 3..MIN_Y + 120),
            (3..4, 7..8, MIN_Y..MIN_Y + 100),
            (5..14, 2..16, MIN_Y + 10..MIN_Y + 40),
            (0..16, 4..9, MIN_Y + 60..MIN_Y + 97),
            (
                15..16,
                0..16,
                MIN_Y + WORLD_HEIGHT - 2..MIN_Y + WORLD_HEIGHT + 2,
            ),
        ] {
            // 紧挨着放和隔开放都试。 / Both packed tightly and with gaps between rows.
            for gap in [0, 5] {
                let row = x.len() + gap;
                let layer = row * z.len() + gap;
                let mut cells = vec![std::mem::MaybeUninit::new(7u64); layer * y.len()];
                chunk.copy_blocks(
                    [x.clone(), z.clone()],
                    y.clone(),
                    &mut cells,
                    [row, layer],
                    OUT,
                );
                for (at, cell) in cells.iter().enumerate() {
                    let value = unsafe { cell.assume_init() };
                    let (up, left) = (at / layer, at % layer);
                    let (south, east) = (left / row, left % row);
                    if south >= z.len() || east >= x.len() {
                        assert_eq!(value, 7, "a gap was written");
                        continue;
                    }
                    let world_y = y.start + up as i32;
                    let expected = if (MIN_Y..MIN_Y + WORLD_HEIGHT).contains(&world_y) {
                        u64::from(chunk.block(x.start + east, world_y, z.start + south))
                    } else {
                        OUT
                    };
                    assert_eq!(value, expected, "{east} {world_y} {south}");
                }
            }
        }
    }
}
