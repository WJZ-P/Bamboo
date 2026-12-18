//! 两层光照一起算一轮，官方的 `LevelLightEngine`；和给别人读的那一份光照，官方的 `visibleSectionData`。
//!
//! 一轮先执行它的任务，再先方块光后天空光地传播到稳定。传播可以停在任意一步，下次接着做：
//! 中间没有别人改引擎的数据，方块也读这一轮排好那一刻的样子，所以和一口气做完的结果相同。
//! 一轮做完才把变过的段抄进给别人读的那一份，算到一半时读到的还是上一轮的结果。
//!
//! 没有天空光的维度（下界）和官方一样不建天空光引擎：`sky` 是 `None`，天空光的任务、
//! 段状态、传播一概跳过，也不存任何天空光数据。
//!
//! Dimensions without sky light (the nether) build no sky engine, like vanilla:
//! `sky` is `None` and every sky task, section state and propagation is skipped.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use mc_bamboo_core::{ChunkPos, LightLayer};

use super::{
    Chunks, LightChanges, SectionPos,
    engine::LightEngine,
    queue::Task,
    storage::{LightColumn, LightStorage, SectionStatesAround},
};
use crate::{LevelHeight, chunk::Chunk, ticket::ChunkHasherBuilder};

/// 天空光和方块光两个引擎。没有天空光的维度只有方块光。
#[derive(Debug, Clone)]
pub(super) struct Engines {
    pub(super) sky: Option<LightEngine>,
    pub(super) block: LightEngine,
    /// 上次取走以后光照变了的区块和段。
    changes: Changes,
    /// 正在算的一轮算到了哪一层。`None` 表示没有算到一半的轮次。
    round: Option<LightLayer>,
    pub(super) cycle: super::cycle::Cycle,
}

impl Engines {
    /// `sky` 为 `None` 时这个维度没有天空光。
    pub(super) fn new(sky: Option<LightStorage>, block: LightStorage) -> Self {
        let height = block.height();
        debug_assert!(sky.as_ref().is_none_or(|sky| sky.height() == height));
        Self {
            sky: sky.map(LightEngine::new),
            block: LightEngine::new(block),
            changes: Changes(BTreeMap::new(), height),
            round: None,
            cycle: Default::default(),
        }
    }

    /// 世界高度。
    pub(super) fn height(&self) -> LevelHeight {
        self.block.storage.height()
    }

    /// `initializeLight` 的前半：登记区块里有方块的段。
    pub(super) fn initialize_chunk(&mut self, chunk: &Chunk, pos: ChunkPos) {
        self.cycle.invalidate();
        let bottom = chunk.height().min_section_y();
        for (index, section) in chunk.sections().iter().enumerate() {
            if !section.is_empty() {
                let section_pos = SectionPos::new(pos.x, bottom + index as i32, pos.z);
                self.block.storage.update_section_status(section_pos, false);
                if let Some(sky) = &mut self.sky {
                    sky.storage.update_section_status(section_pos, false);
                }
            }
        }
    }

    /// `propagateLightSources`：先方块光后天空光。
    pub(super) fn propagate_light_sources(&mut self, chunks: &Chunks<'_>, pos: ChunkPos) {
        self.cycle.invalidate();
        self.block.propagate_light_sources(chunks, pos);
        if let Some(sky) = &mut self.sky {
            sky.propagate_light_sources(chunks, pos);
        }
    }

    /// `runLightUpdates`，一口气算完。算模板时用。
    pub(super) fn run_light_updates(&mut self, chunks: &Chunks<'_>) {
        let mut work = 0;
        self.block.run_light_updates(chunks, &mut work, usize::MAX);
        if let Some(sky) = &mut self.sky {
            sky.run_light_updates(chunks, &mut work, usize::MAX);
        }
    }

    /// 两个引擎里都没有剩下的工作。
    pub(super) fn has_light_work(&self) -> bool {
        self.block.has_light_work() || self.sky.as_ref().is_some_and(LightEngine::has_light_work)
    }

    /// 有一轮算到一半。
    pub(super) fn in_round(&self) -> bool {
        self.round.is_some()
    }

    /// `runUpdate` 的前半：按顺序执行这一轮的任务。返回任务数。
    pub(super) fn start_round(&mut self, tasks: Vec<Task>) -> usize {
        let count = tasks.len();
        let replay = self.cycle.begin(&tasks, self.block.has_light_work());
        for task in tasks {
            match task {
                Task::CheckBlock(pos) | Task::Lamp(pos, ..) => {
                    if !replay {
                        self.block.check_block(pos);
                    }
                    if let Some(sky) = &mut self.sky {
                        sky.check_block(pos);
                    }
                }
                Task::SectionStatus(section, empty) => {
                    self.block.storage.update_section_status(section, empty);
                    if let Some(sky) = &mut self.sky {
                        sky.storage.update_section_status(section, empty);
                    }
                }
            }
        }
        self.round = Some(LightLayer::Block);
        count
    }

    /// `runUpdate` 的后半：接着传播，先方块光再天空光，`work` 到了 `budget` 就停。这一轮算完时返回 `true`。
    pub(super) fn continue_round(
        &mut self,
        chunks: &Chunks<'_>,
        work: &mut usize,
        budget: usize,
    ) -> bool {
        if self.round == Some(LightLayer::Block) {
            if !self.cycle.propagate(&mut self.block, chunks, work, budget) {
                return false;
            }
            self.round = Some(LightLayer::Sky);
        }
        if let Some(sky) = &mut self.sky
            && !sky.run_light_updates(chunks, work, budget)
        {
            return false;
        }
        self.round = None;
        // 排轮次时只看任务，靠的就是这一条。
        debug_assert!(!self.has_light_work(), "一轮算完，引擎里不该剩下工作");
        true
    }

    /// `swapSectionMap`：一轮算完，记下光照变了的段，再把变过的数据抄进 `visible`。
    pub(super) fn publish(&mut self, visible: &mut Visible) {
        self.cycle.finish(&visible.block, &self.block.storage);
        self.collect_changes(LightLayer::Block);
        self.collect_changes(LightLayer::Sky);
        self.block.storage.publish(&mut visible.block);
        if let (Some(sky), Some(visible)) = (&mut self.sky, &mut visible.sky) {
            sky.storage.publish(visible);
        }
    }

    /// 上次取走以后光照变了的区块和段。
    pub(super) fn take_changes(&mut self) -> BTreeMap<ChunkPos, LightChanges> {
        self.changes.take()
    }

    /// 取出一个区块柱在引擎里的天空光和方块光。
    /// 只在光照全部算完时调用，这时引擎和 [`Visible`] 里的两份内容相同。
    /// 没有天空光时天空光那一柱是空的，只跟着方块光记「光照已打开」。
    pub(super) fn take_column(&mut self, pos: ChunkPos) -> [LightColumn; 2] {
        self.cycle.invalidate();
        debug_assert!(!self.in_round(), "一轮算到一半不能搬区块柱");
        debug_assert!(!self.has_light_work(), "引擎里不该剩下工作");
        let block = self.block.storage.take_column(pos);
        let sky = match &mut self.sky {
            Some(sky) => sky.storage.take_column(pos),
            None => LightColumn::unlit_sky(block.light_on()),
        };
        self.changes.clear(pos);
        [sky, block]
    }

    /// 把一个区块柱的天空光和方块光放进引擎。没有天空光时只放方块光。
    pub(super) fn insert_column(
        &mut self,
        pos: ChunkPos,
        [sky, block]: [LightColumn; 2],
        visible: &mut Visible,
    ) {
        self.cycle.invalidate();
        if let (Some(engine), Some(visible)) = (&mut self.sky, &mut visible.sky) {
            engine.storage.insert_column(pos, &sky);
            visible.insert_column(pos, &sky);
        }
        self.block.storage.insert_column(pos, &block);
        visible.block.insert_column(pos, &block);
        // 放进来的内容是已经算好的，不产生发给客户端的变化。
        self.changes.clear(pos);
    }

    /// 搬区块柱之后重算引擎这份的 `sectionStates`。邻居柱里补建了数据层的段记成
    /// 要发给客户端的变化：正在看那些区块的玩家手里少这一段。被搬的那一柱自己不记，
    /// 它整个随区块包发出去。返回天空光和方块光各自补建了数据层的段。
    /// 增量登记/注销（两层和两份都要同步）。
    pub(super) fn add_loaded(&mut self, pos: ChunkPos) {
        self.cycle.invalidate();
        if let Some(sky) = &mut self.sky {
            sky.storage.add_loaded(pos);
        }
        self.block.storage.add_loaded(pos);
    }

    pub(super) fn remove_loaded(&mut self, pos: ChunkPos) {
        self.cycle.invalidate();
        if let Some(sky) = &mut self.sky {
            sky.storage.remove_loaded(pos);
        }
        self.block.storage.remove_loaded(pos);
    }

    /// 切换已加载集合。两层和两份都要同步，见 `LightStorage::set_loaded`。
    pub(super) fn set_loaded(&mut self, loaded: Option<HashSet<ChunkPos, ChunkHasherBuilder>>) {
        self.cycle.invalidate();
        if let Some(sky) = &mut self.sky {
            sky.storage.set_loaded(loaded.clone());
        }
        self.block.storage.set_loaded(loaded);
    }

    pub(super) fn rebind_area(
        &mut self,
        pos: ChunkPos,
        area: &SectionStatesAround,
    ) -> [Vec<SectionPos>; 2] {
        self.cycle.invalidate();
        let sky = self
            .sky
            .as_mut()
            .map_or_else(Vec::new, |sky| sky.storage.rebind_area(area));
        let block = self.block.storage.rebind_area(area);
        for (layer, sections) in [(LightLayer::Sky, &sky), (LightLayer::Block, &block)] {
            self.changes.mark(
                layer,
                sections
                    .iter()
                    .copied()
                    .filter(|section| section.chunk() != pos)
                    .collect(),
            );
        }
        [sky, block]
    }

    /// 岛拆分：两层存储按区块拆，待发的变化按区块拆，引擎里的工作队列在光照算完时
    /// 都是空的，新的一份从空队列开始。
    ///
    /// Island split: both storages and the pending changes split by chunk; the
    /// work queues are empty once light has settled.
    pub(super) fn split_off(&mut self, chunks: &BTreeSet<ChunkPos>) -> Self {
        self.cycle.invalidate();
        debug_assert!(!self.in_round(), "一轮算到一半不能拆");
        debug_assert!(!self.has_light_work());
        let changes = self.changes.split_off(chunks);
        Self {
            sky: self
                .sky
                .as_mut()
                .map(|sky| LightEngine::new(sky.storage.split_off(chunks))),
            block: LightEngine::new(self.block.storage.split_off(chunks)),
            changes,
            round: None,
            cycle: Default::default(),
        }
    }

    /// 岛合并：[`Self::split_off`] 的逆操作。
    pub(super) fn absorb(&mut self, other: Self) {
        self.cycle.invalidate();
        debug_assert!(!self.in_round() && !other.in_round());
        debug_assert_eq!(
            self.sky.is_some(),
            other.sky.is_some(),
            "不同维度的光照不能合并"
        );
        if let (Some(sky), Some(other)) = (&mut self.sky, other.sky) {
            sky.storage.absorb(other.storage);
        }
        self.block.storage.absorb(other.block.storage);
        self.changes.0.extend(other.changes.0);
    }

    /// `onLightUpdate`。
    fn collect_changes(&mut self, layer: LightLayer) {
        let engine = match layer {
            LightLayer::Sky => match &mut self.sky {
                Some(sky) => sky,
                None => return,
            },
            LightLayer::Block => &mut self.block,
        };
        self.changes.mark(layer, engine.storage.take_affected());
    }
}

/// 还没发给客户端的光照变化，按区块记下变过的段；带着世界高度换算段号。
#[derive(Debug, Clone)]
struct Changes(BTreeMap<ChunkPos, LightChanges>, LevelHeight);

impl Changes {
    fn mark(&mut self, layer: LightLayer, sections: BTreeSet<SectionPos>) {
        let height = self.1;
        for section in sections {
            self.0
                .entry(section.chunk())
                .or_default()
                .mark(height, layer, section.y);
        }
    }

    /// 搬走或者整个换掉一个区块时，它还没发出去的变化不用再发了。
    fn clear(&mut self, pos: ChunkPos) {
        self.0.remove(&pos);
    }

    fn take(&mut self) -> BTreeMap<ChunkPos, LightChanges> {
        std::mem::take(&mut self.0)
    }

    /// 按区块拆出还没发出去的变化。
    fn split_off(&mut self, chunks: &BTreeSet<ChunkPos>) -> Self {
        let mut out = BTreeMap::new();
        for pos in chunks {
            if let Some(changes) = self.0.remove(pos) {
                out.insert(*pos, changes);
            }
        }
        Self(out, self.1)
    }
}

/// 给别人读的光照：方块规则、区块包和 `light_update` 都读这一份。没有天空光时只有方块光。
#[derive(Debug, Clone)]
pub(super) struct Visible {
    sky: Option<LightStorage>,
    block: LightStorage,
}

impl Visible {
    pub(super) fn new(sky: Option<LightStorage>, block: LightStorage) -> Self {
        Self { sky, block }
    }

    pub(super) fn set_loaded(&mut self, loaded: Option<HashSet<ChunkPos, ChunkHasherBuilder>>) {
        if let Some(sky) = &mut self.sky {
            sky.set_loaded(loaded.clone());
        }
        self.block.set_loaded(loaded);
    }

    pub(super) fn add_loaded(&mut self, pos: ChunkPos) {
        if let Some(sky) = &mut self.sky {
            sky.add_loaded(pos);
        }
        self.block.add_loaded(pos);
    }

    pub(super) fn remove_loaded(&mut self, pos: ChunkPos) {
        if let Some(sky) = &mut self.sky {
            sky.remove_loaded(pos);
        }
        self.block.remove_loaded(pos);
    }

    /// 区块束搬进/搬出之后重算别人读的那份里的 `sectionStates`，补建的数据层和引擎那份相同。
    /// 返回天空光和方块光各自补建了数据层的段。
    pub(super) fn rebind_area(&mut self, area: &SectionStatesAround) -> [Vec<SectionPos>; 2] {
        let sky = self
            .sky
            .as_mut()
            .map_or_else(Vec::new, |sky| sky.rebind_area(area));
        [sky, self.block.rebind_area(area)]
    }

    /// 取出一个区块柱在给别人读的那份里的天空光和方块光。
    pub(super) fn take_column(&mut self, pos: ChunkPos) -> [LightColumn; 2] {
        let block = self.block.take_column(pos);
        let sky = match &mut self.sky {
            Some(sky) => sky.take_column(pos),
            None => LightColumn::unlit_sky(block.light_on()),
        };
        [sky, block]
    }

    /// 岛拆分 / 合并：两层各自按区块拆、并。
    pub(super) fn split_off(&mut self, chunks: &BTreeSet<ChunkPos>) -> Self {
        Self {
            sky: self.sky.as_mut().map(|sky| sky.split_off(chunks)),
            block: self.block.split_off(chunks),
        }
    }

    pub(super) fn absorb(&mut self, other: Self) {
        if let (Some(sky), Some(other)) = (&mut self.sky, other.sky) {
            sky.absorb(other);
        }
        self.block.absorb(other.block);
    }

    /// 一层光照给别人读的那一份；没有天空光时天空光是 `None`。
    pub(super) fn storage(&self, layer: LightLayer) -> Option<&LightStorage> {
        match layer {
            LightLayer::Sky => self.sky.as_ref(),
            LightLayer::Block => Some(&self.block),
        }
    }

    /// 方块光给别人读的那一份。
    pub(super) fn block(&self) -> &LightStorage {
        &self.block
    }
}
