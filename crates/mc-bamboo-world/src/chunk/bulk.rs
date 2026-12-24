//! 一次写一整段方块。结果和逐格 [`Chunk::set_block`] 一样：计数、高度图、天空光源、随机刻位图都对。
//!
//! 分两步：先用 [`SectionEdit::plan`] 和现在的方块比出哪些格变了，调用方看过、挑走要走逐格
//! 那条路的，再由 [`ChunkStore::write_section`](crate::store::ChunkStore::write_section) 一次写进去。
//!
//! Writes a whole section of blocks at once with the result of per-cell [`Chunk::set_block`]:
//! counts, heightmaps, sky light sources and the random tick mask all agree.
//!
//! It takes two steps: [`SectionEdit::plan`] compares with the current blocks, the caller looks at
//! the changed cells and removes those that need the per-cell path, and
//! [`ChunkStore::write_section`](crate::store::ChunkStore::write_section) writes the rest.

use mc_bamboo_core::BlockPos;

use super::{Chunk, HeightmapKind, Section, is_air};
use crate::{
    SECTION_SIZE,
    light::properties::has_different_light_properties,
    palette::{BLOCKS_PER_SECTION, PaletteView, PalettedContainer},
};

/// 目标里的「这一格不动」。 / "Leave this cell alone" in a target.
pub const KEEP: u32 = u32::MAX;

/// 不超过这么多格时逐格改打包数据，再多就整段重建。
/// Up to this many cells are patched in place; beyond it the section is rebuilt.
const PATCH: usize = 64;

/// 一段要写成什么样。 / What a section should become.
#[derive(Clone, Copy)]
pub enum SectionTarget<'a> {
    /// 4096 格的状态，下标是 `y << 8 | z << 4 | x`，[`KEEP`] 不动。
    /// 4096 states indexed by `y << 8 | z << 4 | x`; [`KEEP`] leaves a cell alone.
    Cells(&'a [u32; BLOCKS_PER_SECTION]),
    /// 整段换成这一份。 / The whole section becomes this one.
    Whole(&'a PalettedContainer),
}

/// 一段里要变的格子和变前变后的状态，缓冲可以反复用。
/// The cells of a section about to change with both states; reusable.
pub struct SectionEdit {
    pub(crate) old: Box<[u32; BLOCKS_PER_SECTION]>,
    pub(crate) new: Box<[u32; BLOCKS_PER_SECTION]>,
    changed: Vec<u16>,
}

impl Default for SectionEdit {
    fn default() -> Self {
        Self {
            old: Box::new([0; BLOCKS_PER_SECTION]),
            new: Box::new([0; BLOCKS_PER_SECTION]),
            changed: Vec::new(),
        }
    }
}

impl SectionEdit {
    /// 和现在的方块比，返回有没有要变的。整段都是空气、要写的也全是空气时什么都不变
    /// （洞穴空气不会写进空段），和官方 `LevelChunk.setBlockState` 一样。
    ///
    /// Compare with the current blocks; returns whether anything changes. Air of any kind written
    /// into an all-air section changes nothing, as in vanilla `LevelChunk.setBlockState`.
    pub fn plan(&mut self, section: &Section, target: SectionTarget<'_>) -> bool {
        self.changed.clear();
        let blocks = section.blocks();
        match target {
            SectionTarget::Whole(whole) => {
                if blocks.surely_equals(whole)
                    || section.is_empty() && !whole.may_have(|state| !is_air(state))
                {
                    return false;
                }
                blocks.unpack(&mut self.old);
                whole.unpack(&mut self.new);
            }
            SectionTarget::Cells(cells) => {
                blocks.unpack(&mut self.old);
                for ((new, &old), &cell) in self.new.iter_mut().zip(&*self.old).zip(cells) {
                    *new = if cell == KEEP { old } else { cell };
                }
                if section.is_empty() && self.new.iter().all(|&state| is_air(state)) {
                    return false;
                }
            }
        }
        let rows = self.old.as_chunks::<16>().0.iter();
        for (row, (old, new)) in rows.zip(self.new.as_chunks::<16>().0).enumerate() {
            if old == new {
                continue;
            }
            let base = (row * 16) as u16;
            self.changed.extend(
                (0..16u16).filter_map(|x| {
                    (old[usize::from(x)] != new[usize::from(x)]).then_some(base + x)
                }),
            );
        }
        !self.changed.is_empty()
    }

    /// 要变的格子：下标、变前、变后，按下标升序。
    /// The changing cells as index, old state and new state, in index order.
    pub fn changes(&self) -> impl ExactSizeIterator<Item = (u16, u32, u32)> + '_ {
        self.changed.iter().map(|&cell| {
            let at = usize::from(cell);
            (cell, self.old[at], self.new[at])
        })
    }

    /// 把 `take` 说「归我」的格子拿走，它们由调用方自己逐格写。返回拿走了没有。
    /// Remove the cells `take` claims; the caller writes those itself. Returns whether any were.
    pub fn take(&mut self, mut take: impl FnMut(u16, u32, u32) -> bool) -> bool {
        let before = self.changed.len();
        let (old, new) = (&*self.old, &*self.new);
        self.changed.retain(|&cell| {
            let at = usize::from(cell);
            !take(cell, old[at], new[at])
        });
        self.changed.len() != before
    }

    /// 没有剩下要写的。 / Nothing left to write.
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty()
    }
}

/// 段内下标对应的世界坐标，`corner` 是段最小的那一角。
/// World position of a cell index in the section whose lowest corner is `corner`.
pub fn cell_pos(corner: BlockPos, cell: u16) -> BlockPos {
    let cell = i32::from(cell);
    corner.offset(cell & 15, cell >> 8, cell >> 4 & 15)
}

impl Section {
    /// 写进 `edit` 里的变化。`whole` 是内容恰好等于写完以后的样子的一份容器，能直接抄。
    /// Apply `edit`. `whole` is a container already equal to the final contents, copied as is.
    fn apply(&mut self, edit: &SectionEdit, whole: Option<&PalettedContainer>) {
        if whole.is_none() && edit.changed.len() <= PATCH {
            for (cell, _, new) in edit.changes() {
                let cell = usize::from(cell);
                self.set_block(cell & 15, cell >> 8, cell >> 4 & 15, new);
            }
            return;
        }
        let (blocks, counts) = match whole {
            Some(whole) => (whole.clone(), whole.index_counts()),
            None => PalettedContainer::blocks_from_values(&edit.new),
        };
        let biomes = std::mem::replace(&mut self.biomes, PalettedContainer::biomes(0));
        *self = Self::from_disk(blocks, biomes, &counts);
    }
}

impl Chunk {
    /// 写进第 `index` 段的变化，光照性质变了的格子交给 `lit`。`edit` 里不能有方块实体的格子。
    /// Apply an edit to section `index`, reporting cells whose light properties changed to `lit`.
    /// Block entity cells must not be in `edit`.
    pub(crate) fn write_section(
        &mut self,
        index: usize,
        edit: &SectionEdit,
        whole: Option<&PalettedContainer>,
        mut lit: impl FnMut(u16, u32, u32),
    ) {
        self.sections[index].apply(edit, whole);
        let bit = 1 << index;
        if self.sections[index].is_randomly_ticking() {
            self.random_ticking_sections |= bit;
        } else {
            self.random_ticking_sections &= !bit;
        }

        let bottom = self.height.min_y() + index as i32 * SECTION_SIZE;
        let mut touched = [false; 256];
        let mut relit = Vec::new();
        // 相邻的格子多半是同一种变法，光照性质只查一次。
        // Neighbouring cells mostly change alike, so the light tables are read once per run.
        let mut last = (0, 0, false);
        for (cell, old, new) in edit.changes() {
            let column = usize::from(cell & 255);
            touched[column] = true;
            if (last.0, last.1) != (old, new) {
                last = (old, new, has_different_light_properties(old, new));
            }
            if last.2 {
                relit.push(cell);
                lit(cell, old, new);
            }
            debug_assert!(!has_block_entity(old) && !has_block_entity(new));
        }
        if !self.preserved_block_entities.is_empty() {
            for (cell, ..) in edit.changes() {
                let pos = cell_pos(BlockPos::new(0, bottom, 0), cell);
                let key = (pos.y, pos.z as usize, pos.x as usize);
                self.preserved_block_entities.remove(&key);
            }
        }
        self.refresh_heightmaps(bottom, &touched);
        // 从上往下，最高的那条边先定下来，下面的格子一比高度就结束。
        // From the top down: the highest edge settles first and lower cells end at one comparison.
        for &cell in relit.iter().rev() {
            let cell = usize::from(cell);
            let y = bottom + (cell >> 8) as i32;
            self.update_sky_light_sources(cell & 15, y, cell >> 4 & 15);
        }
    }

    /// 从 `bottom` 起的那一段在 `touched` 的列里变过，更新这些列的高度图。
    /// Update the heightmaps of `touched` columns after changes in the section at `bottom`.
    fn refresh_heightmaps(&mut self, bottom: i32, touched: &[bool; 256]) {
        let (min_y, top) = (self.height.min_y(), bottom + SECTION_SIZE - 1);
        for (kind, map) in HeightmapKind::ALL
            .into_iter()
            .zip(self.heightmaps.iter_mut())
        {
            for column in (0..256).filter(|&column| touched[column]) {
                let ground = i32::from(map.columns[column]) + min_y - 1;
                // 地面在这一段上面，这一段怎么变都碰不到它。
                // The ground lies above this section, which cannot affect it.
                if ground > top {
                    continue;
                }
                let opaque = |y: i32| {
                    let state =
                        super::section_block(&self.sections, min_y, column & 15, y, column >> 4);
                    kind.is_opaque(state)
                };
                // 这一段下面没有变，原来的地面在下面时最多退回到它。
                // Nothing below changed: with the ground down there, it is the answer at worst.
                let floor = if ground < bottom { bottom } else { min_y };
                let found = (floor..=top).rev().find(|&y| opaque(y));
                let ground = found.unwrap_or(if ground < bottom { ground } else { min_y - 1 });
                map.set_height(column, ground + 1 - min_y);
            }
        }
    }
}

/// 有方块实体的状态要走逐格那条路。 / States with a block entity take the per-cell path.
pub fn has_block_entity(state: u32) -> bool {
    mc_bamboo_data::block_of_state(state).is_some_and(|block| block.block_entity_type.is_some())
}

impl PalettedContainer {
    /// 一定相同时为真；调色板次序不同这类要逐格比才知道的是假。
    /// True only when surely equal; false whenever cells would have to be compared.
    pub fn surely_equals(&self, other: &Self) -> bool {
        match (self.palette(), other.palette()) {
            (PaletteView::Single(a), PaletteView::Single(b)) => a == b,
            // 后来加过的种类接在表尾，前面的下标不变。
            // Kinds added later sit at the end of the table and move no index.
            (PaletteView::Indirect(a), PaletteView::Indirect(b)) => {
                let shared = a.len().min(b.len());
                self.bits() == other.bits()
                    && a[..shared] == b[..shared]
                    && self.data() == other.data()
            }
            (PaletteView::Global, PaletteView::Global) => self.data() == other.data(),
            _ => false,
        }
    }

    /// 有几格是这种状态。 / How many cells hold this state.
    pub fn count_of(&self, state: u32) -> usize {
        if !self.may_have(|found| found == state) {
            return 0;
        }
        if let PaletteView::Single(_) = self.palette() {
            return BLOCKS_PER_SECTION;
        }
        (0..BLOCKS_PER_SECTION)
            .filter(|&cell| self.get(cell) == state)
            .count()
    }

    /// 可能有满足条件的状态；没有时一定没有。
    /// Whether a matching state may be present; a `false` is certain.
    pub fn may_have(&self, predicate: impl Fn(u32) -> bool) -> bool {
        match self.palette() {
            PaletteView::Single(state) => predicate(state),
            PaletteView::Indirect(states) => states.iter().any(|&state| predicate(state)),
            PaletteView::Global => true,
        }
    }
}

#[cfg(test)]
mod tests;
