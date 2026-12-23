//! 光照，官方的 `LevelLightEngine`、`ThreadedLevelLightEngine` 和它们下面的整套光照引擎。
//!
//! 天空光和方块光各有一个引擎和一份按区块段存的数据，比世界多上下各一段。段的范围由
//! 世界高度（[`LevelHeight`]）决定；没有天空光的维度（下界）只有方块光。
//! 改方块时记下要检查的格子和变空、变满的区块段，攒成一轮一轮地算：官方在另一个线程上算，
//! 每批最多 1000 个任务；这里在世界线程上算，分批的规则相同，每 tick 只做有限的工作量，见 [`queue`] 和 [`level`]。
//!
//! 每个区块都已经生成并且算过光照，没改过的区块柱的光照和模板一样，见 `LevelLight::for_template`。

mod block;
mod cycle;
mod data_layer;
mod engine;
pub mod generate;
mod level;
pub(crate) mod properties;
mod queue;
mod sky;
pub(crate) mod sources;
mod storage;

use std::{
    cell::Cell,
    collections::{BTreeMap, HashSet},
    sync::OnceLock,
};

use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer};

pub use data_layer::{DataLayer, LAYER_BYTES, LayerData};
use engine::LightEngine;
use level::{Engines, Visible};
pub use properties::has_different_light_properties;
use queue::{Task, TaskQueue};
pub use sources::{NEGATIVE_INFINITY, SkyLightSources};
pub(crate) use storage::{LightColumn, frame_slot};
use storage::{LightStorage, SectionStatesAround};

use crate::{
    LevelHeight, MIN_Y, SECTION_COUNT, chunk::Chunk, store::ChunkMap, ticket::ChunkHasherBuilder,
};

/// 主世界的光照段数：比区块段多两段，世界底部下面和顶部上面各一段。
/// 别的维度读 [`LevelHeight::light_section_count`]。
pub const LIGHT_SECTION_COUNT: usize = SECTION_COUNT + 2;
/// 主世界最低的光照段，`getMinLightSection`。别的维度读 [`LevelHeight::min_light_section`]。
pub const MIN_LIGHT_SECTION: i32 = (MIN_Y >> 4) - 1;
/// `ThreadedLevelLightEngine` 一批最多跑这么多个任务，攒够了就排成一轮。
const TASKS_PER_BATCH: usize = 1000;
/// 算模板时，模板区块四周各铺这么多个区块。光最多走 15 格，中间那个区块就和无穷大的世界里一样了。
const TEMPLATE_RADIUS: i32 = 2;

/// 区块段坐标，官方的 `SectionPos`。`y` 也是以段为单位。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SectionPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl SectionPos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    /// 包含这个方块的段。
    pub const fn of(pos: BlockPos) -> Self {
        Self::new(pos.x >> 4, pos.y >> 4, pos.z >> 4)
    }

    /// 这一段所在的区块。
    pub const fn chunk(self) -> ChunkPos {
        ChunkPos::new(self.x, self.z)
    }

    pub const fn offset(self, dx: i32, dy: i32, dz: i32) -> Self {
        Self::new(self.x + dx, self.y + dy, self.z + dz)
    }

    pub const fn above(self) -> Self {
        self.offset(0, 1, 0)
    }
}

/// 光照引擎读区块的地方，官方的 `LightChunkGetter`。超平坦世界里每个区块都在。
///
/// 记住上一次 [`chunk`](Self::chunk) 查到的区块：传播时连着读的格子大多在同一个区块里，
/// 坐标相同就不再查已加载集合和区块表。视图只借着区块表，借用期间谁也改不了它，
/// 所以记住的区块一直是对的；换一份视图（[`with_past`](Self::with_past)）就从头记。
///
/// Remembers the chunk of the previous [`chunk`](Self::chunk) lookup:
/// propagation reads mostly stay in one chunk, so a repeated position skips
/// the loaded set and the chunk table. The view only borrows the store, which
/// nobody can change meanwhile; a new view starts with nothing remembered.
#[derive(Debug, Clone)]
pub(crate) struct Chunks<'a> {
    template: &'a Chunk,
    edited: &'a ChunkMap<Chunk>,
    /// `None` 是无限超平坦：每个位置都存在。已加载模式下 `Some` 只含已加载的坐标。
    loaded: Option<&'a HashSet<ChunkPos, ChunkHasherBuilder>>,
    /// 光照落后时，正在算的这一轮排好之后又改过的区块在那一刻的样子，先读它们。
    past: Option<&'a ChunkMap<Chunk>>,
    /// 上一次查到的区块和它的坐标。
    last: Cell<Option<(ChunkPos, &'a Chunk)>>,
}

impl<'a> Chunks<'a> {
    pub(crate) fn new(template: &'a Chunk, edited: &'a ChunkMap<Chunk>) -> Self {
        Self {
            template,
            edited,
            loaded: None,
            past: None,
            last: Cell::new(None),
        }
    }

    /// 已加载模式：只有 `loaded` 里的坐标有方块，别的位置读成空。
    pub(crate) fn with_loaded(mut self, loaded: &'a HashSet<ChunkPos, ChunkHasherBuilder>) -> Self {
        self.loaded = Some(loaded);
        self.last.set(None);
        self
    }

    /// 这个位置的区块有没有加载。无限模式恒为真。
    pub(crate) fn is_loaded(&self, pos: ChunkPos) -> bool {
        self.loaded.is_none_or(|set| set.contains(&pos))
    }

    /// 同一个世界，但 `past` 里有的区块读 `past` 里的。
    fn with_past<'b>(&self, past: &'b ChunkMap<Chunk>) -> Chunks<'b>
    where
        'a: 'b,
    {
        Chunks {
            template: self.template,
            edited: self.edited,
            loaded: self.loaded,
            past: (!past.is_empty()).then_some(past),
            last: Cell::new(None),
        }
    }

    #[inline]
    pub(crate) fn chunk(&self, pos: ChunkPos) -> &'a Chunk {
        if let Some((last, chunk)) = self.last.get()
            && last == pos
        {
            return chunk;
        }
        let chunk = self.look_up(pos);
        self.last.set(Some((pos, chunk)));
        chunk
    }

    fn look_up(&self, pos: ChunkPos) -> &'a Chunk {
        if !self.is_loaded(pos) {
            // 没加载的位置没有方块。给光照引擎一个全空气区块，
            // 它的段都是空的，段状态和邻居计数按「没有方块」算。光照引擎对它只问
            // 「这一格是什么方块」「哪些段有方块」「这一列从哪里开始是光源」，全空气的
            // 区块不管多高答案都一样（空气、没有、整列都是），所以各个维度共用这一个。
            // The light engine only asks an unloaded all-air chunk for blocks, for
            // which sections have blocks and where sky sources start; the answers
            // (air, none, the whole column) do not depend on its height, so every
            // dimension shares this one.
            static EMPTY: OnceLock<Chunk> = OnceLock::new();
            return EMPTY.get_or_init(|| Chunk::empty(self.template.biome_at(0, 0, 0)));
        }
        if let Some(chunk) = self.past.and_then(|past| past.get(&pos)) {
            return chunk;
        }
        self.edited.get(&pos).unwrap_or(self.template)
    }

    /// `getState`。世界外是空气。
    pub(crate) fn state(&self, pos: BlockPos) -> u32 {
        // 和 `ChunkStore::block` 一样先按世界高度算好层数，查区块和查界互不依赖。
        // 视图里的区块（含没加载时的全空气区块）都不比模板矮。
        let height = self.template.height();
        let offset = pos.y.wrapping_sub(height.min_y()) as u32;
        if offset >= height.height() as u32 {
            return mc_bamboo_data::blocks::AIR;
        }
        self.chunk(pos.chunk()).block_at_offset(
            (pos.x & 15) as usize,
            offset,
            (pos.z & 15) as usize,
        )
    }

    /// `SkyLightEngine.getLowestSourceY`，世界坐标。
    pub(crate) fn lowest_source_y(&self, x: i32, z: i32) -> i32 {
        self.chunk(ChunkPos::new(x >> 4, z >> 4))
            .sky_light_sources()
            .lowest_source_y((x & 15) as usize, (z & 15) as usize)
    }
}

/// 一个区块光照变了的段，`ChunkHolder` 的两个 `BitSet`。第 n 位是从这个世界最低的光照段
/// （[`LevelHeight::min_light_section`]，主世界是 [`MIN_LIGHT_SECTION`]）数起的第 n 段。
///
/// 和官方一样，顶上那段再往上一段也记，它是第 [`LevelHeight::light_section_count`] 位，发包时不看。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LightChanges {
    pub sky: u32,
    pub block: u32,
}

impl LightChanges {
    /// 这一层的位。
    pub fn of(self, layer: LightLayer) -> u32 {
        match layer {
            LightLayer::Sky => self.sky,
            LightLayer::Block => self.block,
        }
    }

    /// `ChunkHolder.sectionLightChanged`：只记从最低光照段到最高光照段再往上一段的范围。
    fn mark(&mut self, height: LevelHeight, layer: LightLayer, section_y: i32) {
        let index = section_y - height.min_light_section();
        if !(0..=height.light_section_count() as i32).contains(&index) {
            return;
        }
        let bits = match layer {
            LightLayer::Sky => &mut self.sky,
            LightLayer::Block => &mut self.block,
        };
        *bits |= 1 << index;
    }
}

/// 整个世界的光照，官方的 `ThreadedLevelLightEngine`：两个引擎、排给它们还没算的任务，和给别人读的那一份光照。
///
/// 别人读到的光照总是上一轮算完的样子：一轮可以分几个 tick 算，算完才换上，和官方读 `visibleSectionData` 一样。
#[derive(Debug, Clone)]
pub struct LevelLight {
    engines: Engines,
    visible: Visible,
    queue: TaskQueue,
}

impl LevelLight {
    /// 每个区块都和 `template` 一样、都算好了光照的世界，世界高度跟 `template`。
    /// `has_skylight` 为假时（官方 `DimensionType.hasSkyLight`）不建天空光。
    ///
    /// 模板的光照照官方生成区块的流程算：先给一片区块登记有方块的段（`initializeLight`），
    /// 再逐个打开光照、点亮光源（`lightChunk`），取中间那个区块柱的结果。
    pub(crate) fn for_template(template: &Chunk, has_skylight: bool) -> Self {
        let height = template.height();
        let edited = ChunkMap::default();
        let chunks = Chunks::new(template, &edited);
        let empty = |layer| LightStorage::new(layer, LightColumn::empty(), i32::MAX, height);
        let mut engines = Engines::new(
            has_skylight.then(|| empty(LightLayer::Sky)),
            empty(LightLayer::Block),
        );

        let grid = template_grid();
        for &pos in &grid {
            engines.initialize_chunk(template, pos);
        }
        engines.run_light_updates(&chunks);
        for &pos in &grid {
            engines.propagate_light_sources(&chunks, pos);
        }
        engines.run_light_updates(&chunks);

        let origin = ChunkPos::new(0, 0);
        let lit = |engine: &LightEngine, layer| {
            let column = engine.storage.column_at(origin).lit();
            LightStorage::new(layer, column, engine.storage.lowest_section(), height)
        };
        let sky = engines.sky.as_ref().map(|sky| lit(sky, LightLayer::Sky));
        let block = lit(&engines.block, LightLayer::Block);
        Self {
            engines: Engines::new(sky.clone(), block.clone()),
            visible: Visible::new(sky, block),
            queue: TaskQueue::default(),
        }
    }

    /// 世界高度，决定光照段的范围。
    pub fn height(&self) -> LevelHeight {
        self.engines.height()
    }

    /// 这个维度有没有天空光（官方 `DimensionType.hasSkyLight`）。没有时天空光一律读成 0，
    /// 也不存、不发任何天空光数据。
    pub fn has_skylight(&self) -> bool {
        self.engines.sky.is_some()
    }

    /// `checkBlock`：这一格的光照性质变了。
    pub(crate) fn check_block(&mut self, pos: BlockPos, old: u32, new: u32) {
        self.queue.push(check_task(pos, old, new));
    }

    /// `updateSectionStatus`：一个区块段变空了，或者从空的变得有方块了。
    pub(crate) fn update_section_status(&mut self, section: SectionPos, empty: bool) {
        self.queue.push(Task::SectionStatus(section, empty));
    }

    /// `pos` 要换成 `state` 了，`chunk` 是它所在的区块改之前的样子。还有排着的轮次时要留一份。
    pub(crate) fn block_changing(&mut self, chunk: &Chunk, pos: BlockPos, state: u32) {
        self.queue.block_changing(chunk, pos, state);
    }

    /// 一段方块要一次换掉了，`chunk` 是改之前的样子。同 [`Self::block_changing`]。
    ///
    /// A section is about to be rewritten; `chunk` is its chunk before that. See
    /// [`Self::block_changing`].
    pub(crate) fn section_changing(
        &mut self,
        chunk: &Chunk,
        pos: ChunkPos,
        changes: impl Iterator<Item = (BlockPos, u32)>,
    ) {
        self.queue.section_changing(chunk, pos, changes);
    }

    /// 一段一次换掉以后要检查的格子，全在同一轮里：这一轮读到的方块和它们一致。
    ///
    /// The cells to check after a section was rewritten, all in one round so that round sees
    /// exactly these blocks.
    pub(crate) fn check_blocks(&mut self, cells: impl Iterator<Item = (BlockPos, u32, u32)>) {
        self.queue
            .push_together(cells.map(|(pos, old, new)| check_task(pos, old, new)));
    }

    /// 官方光照线程在两个 tick 之间做的事：攒着的任务排成一轮，再一轮轮地算。
    ///
    /// 工作量是任务数加上传播的步数，到了 `budget` 就停，哪怕一轮算到一半，下次接着算。
    /// 按工作量而不是按时间停，同样的改动在哪台机器上都在同一个 tick 算完。返回这次的工作量。
    pub(crate) fn run_updates(&mut self, chunks: &Chunks<'_>, budget: usize) -> usize {
        self.queue.schedule();
        // 至少做一点，不然给 0 的时候永远停在原地。
        let budget = budget.max(1);
        let mut work = 0;
        while work < budget {
            if !self.engines.in_round() {
                let Some(tasks) = self.queue.start_round() else {
                    break;
                };
                work += self.engines.start_round(tasks);
            }
            let view = self.queue.view(chunks);
            if self.engines.continue_round(&view, &mut work, budget) {
                self.engines.publish(&mut self.visible);
                self.queue.finish_round();
            }
        }
        work
    }

    pub(crate) fn waiting_rounds(&self) -> usize {
        self.queue.waiting_rounds()
    }

    /// 等着的轮次要用的方块改动记录是不是攒得太多了，见 `TaskQueue::history_is_full`。
    ///
    /// See `TaskQueue::history_is_full`.
    pub(crate) fn history_is_full(&self) -> bool {
        self.queue.history_is_full()
    }

    /// 还有没算完的光照。
    pub(crate) fn has_pending_updates(&self) -> bool {
        self.queue.has_work()
    }

    /// 可以搬区块柱了：没有排着队的任务，也没有算到一半的轮次和引擎里剩下的工作。
    /// 这时引擎和给别人读的那两份光照内容相同，盒子只装一份就够。
    pub fn ready_to_move_columns(&self) -> bool {
        !self.queue.has_work() && !self.engines.in_round() && !self.engines.has_light_work()
    }

    /// 可以整批拆合了（岛的拆合）：没有算到一半的轮次，引擎里也没有剩下的工作。排着
    /// 还没开始算的任务不碍事，它们跟着区块走（[`TaskQueue::split_off`]）。
    ///
    /// Ready for a batch split or merge (islands): no round is running and the
    /// engines hold no leftover work. Tasks queued but not started are fine;
    /// they travel with their chunks ([`TaskQueue::split_off`]).
    pub fn ready_to_split(&self) -> bool {
        !self.queue.is_running() && !self.engines.in_round() && !self.engines.has_light_work()
    }

    /// 把 `pos` 这一列的天空光和方块光整个拿走，这个位置回到模板柱。
    pub(crate) fn take_column(&mut self, pos: ChunkPos) -> [LightColumn; 2] {
        debug_assert!(self.ready_to_move_columns(), "只在光照全部算完时搬区块柱");
        let engines = self.engines.take_column(pos);
        let visible = self.visible.take_column(pos);
        debug_assert!(
            engines[0].has_same_data(&visible[0]) && engines[1].has_same_data(&visible[1]),
            "算完以后引擎和别人读到的光照数据相同"
        );
        engines
    }

    /// 只读快照：克隆这一柱「已发布」的光照数据，各表分毫不动（补 11）。
    /// 卸载存盘也是从这一份取，所以有待算光照时两者仍然逐字节一致。
    /// Read-only clone of this column's *published* light (item 11). Unload
    /// saves read the same copy, so bytes match even with pending light.
    pub(crate) fn column_clone(&self, pos: ChunkPos) -> [LightColumn; 2] {
        let block = self.visible.block().column_at(pos);
        let sky = match self.visible.storage(LightLayer::Sky) {
            Some(sky) => sky.column_at(pos),
            None => LightColumn::unlit_sky(block.light_on()),
        };
        [sky, block]
    }

    /// 把一个区块柱的天空光和方块光同时放进引擎和给别人读的那份。
    pub(crate) fn insert_column(&mut self, pos: ChunkPos, [sky, block]: [LightColumn; 2]) {
        self.engines
            .insert_column(pos, [sky, block], &mut self.visible);
    }

    /// 岛拆分：把 `chunks` 的光照整批搬进一份新的光照（两层、引擎和给别人读的两份、
    /// 待发的变化、排着还没开始算的任务）。只在没有算到一半的轮次时调用
    /// （[`Self::ready_to_split`]）；不重算邻居段状态，调用方保证两部分不相邻。
    ///
    /// Island split: move the light of `chunks` (both layers, the engine and the
    /// published copy, pending changes, tasks queued but not started) into a
    /// new light in one batch. Only while no round is running
    /// ([`Self::ready_to_split`]); neighbour section states are not
    /// recomputed, the caller guarantees the two parts are not adjacent.
    pub(crate) fn split_off(&mut self, chunks: &std::collections::BTreeSet<ChunkPos>) -> Self {
        debug_assert!(self.ready_to_split(), "有算到一半的光照轮次时不能拆");
        Self {
            engines: self.engines.split_off(chunks),
            visible: self.visible.split_off(chunks),
            queue: self.queue.split_off(chunks),
        }
    }

    /// 岛合并：[`Self::split_off`] 的逆操作。两边都没有算到一半的轮次。
    ///
    /// Island merge: the inverse of [`Self::split_off`]; no round is running
    /// on either side.
    pub(crate) fn absorb(&mut self, other: Self) {
        debug_assert!(self.ready_to_split() && other.ready_to_split());
        self.engines.absorb(other.engines);
        self.visible.absorb(other.visible);
        self.queue.absorb(other.queue);
    }

    /// 区块束搬进或搬出这个位置之后调用：按 `chunks` 此刻的方块重算这一柱和
    /// 8 个邻居柱的 `sectionStates`，照官方 `initializeLight` / `updateChunkStatus`
    /// 登记和注销段状态。盒子里带的来源世界计数不跨世界沿用。
    ///
    /// 状态非 0 却没有光照数据层的段会补建一层（见 `LightStorage::rebind_area`），
    /// 邻居柱里补建的段记进 [`take_changes`](Self::take_changes)。
    ///
    /// 只在光照全部算完时调用；两层和「正在算 / 给别人读」两份都要更新，补建的内容相同。
    pub(crate) fn rebind_area(&mut self, pos: ChunkPos, chunks: &Chunks<'_>) {
        debug_assert!(self.ready_to_move_columns(), "搬区块束之前要先把光照跑完");
        let _scope = mc_bamboo_core::scope_profile::scope("store.rebind");
        // 段状态只由方块决定，四份存储写进去的是同一份，只算一次。
        let area = SectionStatesAround::compute(pos, chunks, self.height());
        let engines = self.engines.rebind_area(pos, &area);
        let visible = self.visible.rebind_area(&area);
        debug_assert!(
            engines == visible,
            "算完以后引擎和别人读到的光照存着同样的段，补建的也该相同"
        );
    }

    /// 切换已加载集合。`None` 是无限超平坦；`Some` 时集合外没有光照柱，
    /// 读那里的光照由 `ChunkStore` 按「天空光 15 / 方块光 0」返回。
    pub(crate) fn set_loaded(&mut self, loaded: Option<HashSet<ChunkPos, ChunkHasherBuilder>>) {
        self.engines.set_loaded(loaded.clone());
        self.visible.set_loaded(loaded);
    }

    /// 增量登记/注销，见 `ChunkStore::load` / `unload`。
    pub(crate) fn add_loaded(&mut self, pos: ChunkPos) {
        self.engines.add_loaded(pos);
        self.visible.add_loaded(pos);
    }

    pub(crate) fn remove_loaded(&mut self, pos: ChunkPos) {
        self.engines.remove_loaded(pos);
        self.visible.remove_loaded(pos);
    }

    /// 这个位置在两层光照里有没有柱（测试用）。
    #[cfg(test)]
    pub(crate) fn has_column(&self, pos: ChunkPos) -> bool {
        self.visible
            .storage(LightLayer::Sky)
            .is_none_or(|sky| sky.has_column(pos))
            && self.visible.block().has_column(pos)
    }

    /// 每个柱里状态非 0 的段是否都有数据层（测试用）。
    #[cfg(test)]
    pub(crate) fn states_have_layers(&self) -> bool {
        self.visible
            .storage(LightLayer::Sky)
            .is_none_or(LightStorage::debug_states_have_layers)
            && self.visible.block().debug_states_have_layers()
    }

    /// 上次取走以后光照变了的区块和段。
    pub fn take_changes(&mut self) -> BTreeMap<ChunkPos, LightChanges> {
        self.engines.take_changes()
    }

    /// `getLightValue`：一格的天空光或者方块光。没有天空光的维度天空光是 0
    /// （官方 `DummyLightLayerEventListener.getLightValue`）。
    pub fn light_value(&self, layer: LightLayer, pos: BlockPos) -> u8 {
        self.visible
            .storage(layer)
            .map_or(0, |storage| storage.light_value(pos))
    }

    /// `getDataLayerData`：一个光照段存的数据，没存时是 `None`。没有天空光的维度天空光一律是 `None`。
    pub fn section(&self, layer: LightLayer, section: SectionPos) -> Option<&DataLayer> {
        self.visible.storage(layer)?.layer_quietly(section)
    }

    /// 这个区块柱的光照写过，可能和模板不同。
    pub fn is_materialized(&self, pos: ChunkPos) -> bool {
        let visible = &self.visible;
        visible
            .storage(LightLayer::Sky)
            .is_some_and(|sky| sky.is_materialized(pos))
            || visible.block().is_materialized(pos)
    }

    /// 这一柱的段状态（按主世界的段号框排，26 项；0..256 的维度用第 4 到 21 项），给测试核对
    /// 段状态的登记和注销，以及只读快照的「段状态不变」断言（补 11）用。读天空光那一层，
    /// 没有天空光时读方块光。
    /// The section states (indexed by the overworld's section frame, 26 entries;
    /// the 0..256 dimensions use entries 4 to 21), used
    /// by tests and by the read-only snapshot's "section states unchanged"
    /// assertion (item 11). Sky light's, or block light's without sky light.
    pub fn section_states(&self, pos: ChunkPos) -> [u8; crate::MAX_LIGHT_SECTION_COUNT] {
        match &self.engines.sky {
            Some(sky) => sky.storage.states_at(pos),
            None => self.engines.block.storage.states_at(pos),
        }
    }

    /// 这个区块柱两层光照给别人读的那一份的版本号，天空光在前。每发布一次都换成没用过的新值，没写过的柱是 0。
    /// 没有天空光时天空光那一项恒为 0。
    pub fn revision(&self, pos: ChunkPos) -> [u64; 2] {
        let visible = &self.visible;
        [
            visible
                .storage(LightLayer::Sky)
                .map_or(0, |sky| sky.revision(pos)),
            visible.block().revision(pos),
        ]
    }
}

/// 一格光照性质变了要排的任务；红石灯自己亮灭另记，见 [`Task::Lamp`]。
/// The task for a cell whose light properties changed; a lamp switching is kept apart.
fn check_task(pos: BlockPos, old: u32, new: u32) -> Task {
    let lamp = mc_bamboo_data::block_id_of_state(mc_bamboo_data::blocks::REDSTONE_LAMP);
    if mc_bamboo_data::block_id_of_state(old) == lamp
        && mc_bamboo_data::block_id_of_state(new) == lamp
    {
        Task::Lamp(pos, old, new)
    } else {
        Task::CheckBlock(pos)
    }
}

/// `LevelChunk.setBlockState` 里和光照有关的部分：写一格，光照性质变了时更新这一列的天空光源。
/// 返回光照性质变没变。
pub(crate) fn write_block(chunk: &mut Chunk, pos: BlockPos, state: u32) -> bool {
    let (x, z) = ((pos.x & 15) as usize, (pos.z & 15) as usize);
    let previous = chunk.block(x, pos.y, z);
    chunk.set_block(x, pos.y, z, state);
    let changed = has_different_light_properties(previous, state);
    if changed {
        chunk.update_sky_light_sources(x, pos.y, z);
    }
    changed
}

/// 模板区块四周的一片区块，x 在外层。
fn template_grid() -> Vec<ChunkPos> {
    let range = -TEMPLATE_RADIUS..=TEMPLATE_RADIUS;
    range
        .clone()
        .flat_map(|x| range.clone().map(move |z| ChunkPos::new(x, z)))
        .collect()
}

#[cfg(test)]
mod tests;
