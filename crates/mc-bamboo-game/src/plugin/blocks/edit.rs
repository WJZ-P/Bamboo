//! 写方块。安静写按段走快路，结果和逐格 `World::set_block(pos, state, QUIET)` 相同；带通知、形状、
//! 回调的照官方逐格写。
//!
//! Block writes. Quiet ones take a whole-section path whose result equals per-cell
//! `World::set_block(pos, state, QUIET)`; those with updates or callbacks go cell by cell.
use std::sync::LazyLock;

use mc_bamboo_blocks::world::{
    UPDATE_CLIENTS, UPDATE_KNOWN_SHAPE, UPDATE_NEIGHBORS, UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS,
    UPDATE_SKIP_ON_PLACE, UPDATE_SUPPRESS_DROPS,
};
use mc_bamboo_core::ChunkPos;
use mc_bamboo_world::{
    chunk::bulk::{KEEP, SectionEdit, SectionTarget, cell_pos},
    palette::{BLOCKS_PER_SECTION, PalettedContainer},
};

use super::super::{
    block_log::PLUGIN, entity_api::block_world, queries::columns, world_api::owns_chunk, *,
};

/// 段里要写的不超过这么多格时逐格写更便宜。
/// Up to this many cells in a section are cheaper to write one by one.
const FEW: usize = 24;

/// `EDIT_*` 换成官方的更新标志，`EDIT_ALL` 正好是 `UPDATE_ALL`。
/// `EDIT_*` as vanilla update flags; `EDIT_ALL` is exactly `UPDATE_ALL`.
pub(super) fn update_flags(edit: u32) -> u32 {
    let mut flags = UPDATE_CLIENTS;
    if edit & abi::EDIT_NEIGHBORS != 0 {
        flags |= UPDATE_NEIGHBORS;
    }
    if edit & abi::EDIT_SHAPES == 0 {
        flags |= UPDATE_KNOWN_SHAPE;
    }
    if edit & abi::EDIT_CALLBACKS == 0 {
        flags |=
            UPDATE_SUPPRESS_DROPS | UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS | UPDATE_SKIP_ON_PLACE;
    }
    flags
}

/// 要走逐格那条路的状态：有方块实体的，和是兴趣点的（床、工作站、传送门、磁石）。
/// States that need the per-cell path: block entities and points of interest.
static APART: LazyLock<Box<[u64]>> = LazyLock::new(|| {
    let total = mc_bamboo_data::blocks::TOTAL_STATES;
    let mut bits = vec![0u64; total.div_ceil(64) as usize].into_boxed_slice();
    for state in 0..total {
        let entity = mc_bamboo_data::block_of_state(state)
            .is_some_and(|block| block.block_entity_type.is_some());
        if entity || mc_bamboo_world::poi::has_poi(state) {
            bits[state as usize / 64] |= 1 << (state % 64);
        }
    }
    bits
});

pub(super) fn apart(state: u32) -> bool {
    APART
        .get(state as usize / 64)
        .is_some_and(|word| word >> (state % 64) & 1 != 0)
}

/// 一格写进世界，和 `write_block` 走同一条路。 / One cell, on the path of `write_block`.
pub(super) fn set(world: &mut BlockWorld<'_>, pos: BlockPos, state: u32, flags: u32) -> bool {
    world.set_block(pos, BlockState(state), flags)
}

/// 按段写的缓冲，一次调用里各段共用。 / Buffers for section writes, shared by one call.
pub(super) struct Sections {
    pub(super) cells: Box<[u32; BLOCKS_PER_SECTION]>,
    edit: SectionEdit,
}

impl Default for Sections {
    fn default() -> Self {
        Self {
            cells: Box::new([KEEP; BLOCKS_PER_SECTION]),
            edit: SectionEdit::default(),
        }
    }
}

impl Sections {
    /// 安静写 `cells` 里不是 [`KEEP`] 的格，返回变了几格。
    /// Write the cells that are not [`KEEP`] quietly; returns how many changed.
    pub(super) fn write_cells(&mut self, r: &mut Region, chunk: ChunkPos, y: i32) -> u32 {
        let index = r.chunks.height().section_index(y);
        let Some(index) = index else { return 0 };
        let section = &r.chunks.chunk(chunk).sections()[index];
        if !self.edit.plan(section, SectionTarget::Cells(&self.cells)) {
            return 0;
        }
        self.commit(r, chunk, y, None)
    }

    /// 把整段安静换成 `whole`，返回变了几格。一样的段什么都不做。
    /// Replace the whole section with `whole` quietly; an equal section is left untouched.
    pub(super) fn write_whole(
        &mut self,
        r: &mut Region,
        chunk: ChunkPos,
        y: i32,
        whole: &PalettedContainer,
    ) -> u32 {
        let index = r.chunks.height().section_index(y);
        let Some(index) = index else { return 0 };
        let section = &r.chunks.chunk(chunk).sections()[index];
        if !self.edit.plan(section, SectionTarget::Whole(whole)) {
            return 0;
        }
        self.commit(r, chunk, y, Some(whole))
    }

    fn commit(
        &mut self,
        r: &mut Region,
        chunk: ChunkPos,
        y: i32,
        whole: Option<&PalettedContainer>,
    ) -> u32 {
        let corner = BlockPos::new(chunk.x << 4, y << 4, chunk.z << 4);
        let changed = self.edit.changes().len() as u32;
        let mut lone = Vec::new();
        self.edit.take(|cell, old, new| {
            let alone = apart(old) || apart(new);
            if alone {
                lone.push((cell_pos(corner, cell), new));
            }
            alone
        });
        let whole = whole.filter(|_| lone.is_empty());
        if !lone.is_empty() {
            let flags = update_flags(abi::EDIT_QUIET);
            block_world(r, |world| {
                for (pos, state) in lone {
                    set(world, pos, state, flags);
                }
            });
        }
        if self.edit.is_empty() {
            return changed;
        }
        // 下面是 `Level::write_block` 对普通方块做的那几件事，整段一次。
        // What `Level::write_block` does for a plain block, once for the section.
        r.dirty.mark(chunk);
        r.chunks.write_section(chunk, y, &self.edit, whole);
        crate::interaction::level::bump_block_change_stamp(&r.block_change_stamp);
        let cells = || self.edit.changes().map(|(cell, ..)| cell_pos(corner, cell));
        r.block_changes.changed.extend(cells());
        if let Some(log) = &mut r.block_changes.log {
            let outer = log.blame(PLUGIN);
            for (cell, old, new) in self.edit.changes() {
                log.note(cell_pos(corner, cell), old, new, 0);
            }
            log.blame(outer);
        }
        if r.block_entities.has_any_watchers() {
            for pos in cells() {
                r.block_entities.notify_cell(pos);
            }
        } else {
            r.block_entities.notify_cell(corner);
        }
        if r.entities.has_navigators() {
            block_world(r, |world| {
                for (cell, old, new) in self.edit.changes() {
                    let pos = cell_pos(corner, cell);
                    world.notify_navigation(pos, BlockState(old), BlockState(new));
                }
            });
        }
        changed
    }
}

/// 一片和一段的交集：段内的半开范围，按 x、y、z。
/// Where a box meets a section, as half-open ranges inside the section by x, y and z.
pub(super) fn overlap(
    lo: BlockPos,
    hi: BlockPos,
    chunk: ChunkPos,
    y: i32,
) -> [std::ops::Range<usize>; 3] {
    let span = |lo: i32, hi: i32, section: i32| {
        let corner = section << 4;
        (lo - corner).clamp(0, 16) as usize..(hi - corner).clamp(0, 16) as usize
    };
    [
        span(lo.x, hi.x, chunk.x),
        span(lo.y, hi.y, y),
        span(lo.z, hi.z, chunk.z),
    ]
}

fn corners(area: abi::Area) -> (BlockPos, BlockPos) {
    let at = |p: abi::BlockPos| BlockPos::new(p.x, p.y, p.z);
    (at(area.min), at(area.max))
}

impl Call<'_, '_> {
    /// 整片都在手里时借出那座岛，否则 `NOT_OWNED`。
    /// The island when it owns the whole box, else `NOT_OWNED`.
    pub(super) fn owned_area(&mut self, area: abi::Area) -> Result<&mut Region, Status> {
        let whole = matches!(self.access, Access::World(_));
        let region = self.dimension_region(area.dimension)?;
        if !columns(area).all(|pos| owns_chunk(region, pos, whole)) {
            return Err(fail!(
                NOT_OWNED,
                "part of the box is not loaded on this island"
            ));
        }
        Ok(region)
    }

    pub(super) fn fill(
        &mut self,
        area: abi::Area,
        state: Handle,
        only: &[Handle],
        edit: u32,
    ) -> Result<u32, Status> {
        let r = self.owned_area(area)?;
        let state = state as u32;
        let mut only: Vec<u32> = only.iter().map(|&state| state as u32).collect();
        only.sort_unstable();
        let wanted = |old: u32| only.is_empty() || only.binary_search(&old).is_ok();
        let (lo, hi) = corners(area);
        if edit != abi::EDIT_QUIET {
            return Ok(each_cell(r, lo, hi, edit, |old, _| {
                wanted(old).then_some(state)
            }));
        }
        let uniform = PalettedContainer::blocks(state);
        let mut sections = Sections::default();
        let mut changed = 0;
        for chunk in columns(area) {
            for y in sections_of(r, lo, hi) {
                let [xs, ys, zs] = overlap(lo, hi, chunk, y);
                if only.is_empty() {
                    if xs.len() * ys.len() * zs.len() == BLOCKS_PER_SECTION {
                        changed += sections.write_whole(r, chunk, y, &uniform);
                        continue;
                    }
                } else {
                    let index = r.chunks.height().section_index(y).unwrap_or(0);
                    let section = &r.chunks.chunk(chunk).sections()[index];
                    if !section.blocks().may_have(wanted) {
                        continue;
                    }
                    section.blocks().unpack(&mut sections.cells);
                }
                let filtered = !only.is_empty();
                if !filtered {
                    sections.cells.fill(KEEP);
                }
                // 相邻的格子多半同一种，过滤只在换了种类时查。
                // Neighbours mostly match, so the filter is only asked when the state differs.
                let mut last = (KEEP, false);
                for cell in 0..BLOCKS_PER_SECTION {
                    let inside = xs.contains(&(cell & 15))
                        && ys.contains(&(cell >> 8))
                        && zs.contains(&(cell >> 4 & 15));
                    let at = &mut sections.cells[cell];
                    if filtered && inside && *at != last.0 {
                        last = (*at, wanted(*at));
                    }
                    *at = if inside && (!filtered || last.1) {
                        state
                    } else {
                        KEEP
                    };
                }
                changed += sections.write_cells(r, chunk, y);
            }
        }
        Ok(changed)
    }

    pub(super) fn paste(
        &mut self,
        area: abi::Area,
        states: &[Handle],
        edit: u32,
    ) -> Result<u32, Status> {
        let r = self.owned_area(area)?;
        let (lo, hi) = corners(area);
        let row = (hi.x - lo.x) as usize;
        let layer = row * (hi.z - lo.z) as usize;
        let index = |pos: BlockPos| {
            (pos.y - lo.y) as usize * layer
                + (pos.z - lo.z) as usize * row
                + (pos.x - lo.x) as usize
        };
        // `BLOCK_UNCHANGED` 截成 32 位正好是 `KEEP`。 / `BLOCK_UNCHANGED` truncates to `KEEP`.
        if edit != abi::EDIT_QUIET {
            return Ok(each_cell(r, lo, hi, edit, |_, pos| {
                Some(states[index(pos)] as u32).filter(|&state| state != KEEP)
            }));
        }
        let mut sections = Sections::default();
        let mut changed = 0;
        for chunk in columns(area) {
            for y in sections_of(r, lo, hi) {
                let [xs, ys, zs] = overlap(lo, hi, chunk, y);
                if xs.len() * ys.len() * zs.len() < BLOCKS_PER_SECTION {
                    sections.cells.fill(KEEP);
                }
                let corner = BlockPos::new(chunk.x << 4, y << 4, chunk.z << 4);
                for y in ys {
                    for z in zs.clone() {
                        let from = index(corner.offset(xs.start as i32, y as i32, z as i32));
                        let to = y << 8 | z << 4;
                        let cells = &mut sections.cells[to + xs.start..to + xs.end];
                        for (cell, &state) in cells.iter_mut().zip(&states[from..]) {
                            *cell = state as u32;
                        }
                    }
                }
                changed += sections.write_cells(r, chunk, y);
            }
        }
        Ok(changed)
    }

    pub(super) fn scatter(
        &mut self,
        dim: Handle,
        cells: &[abi::BlockWrite],
        edit: u32,
    ) -> Result<u32, Status> {
        let whole = matches!(self.access, Access::World(_));
        let r = self.dimension_region(dim)?;
        let height = r.chunks.height();
        let mut owned = (ChunkPos::new(i32::MAX, i32::MAX), false);
        let mut kept: Vec<(BlockPos, u32)> = cells
            .iter()
            .filter(|cell| cell.state != abi::BLOCK_UNCHANGED)
            .filter_map(|cell| {
                let pos = checked_pos(cell.pos).ok()?;
                if pos.chunk() != owned.0 {
                    owned = (pos.chunk(), owns_chunk(r, pos.chunk(), whole));
                }
                (owned.1 && height.contains(pos.y)).then_some((pos, cell.state as u32))
            })
            .collect();
        let written = kept.len() as u32;
        let flags = update_flags(edit);
        if edit != abi::EDIT_QUIET {
            block_world(r, |world| {
                for (pos, state) in kept {
                    set(world, pos, state, flags);
                }
            });
            return Ok(written);
        }
        // 稳定排序：同一格写了两次时后一次算数。 / Stable, so the later write to a cell wins.
        kept.sort_by_key(|(pos, _)| (pos.chunk(), pos.y >> 4));
        let mut sections = Sections::default();
        for run in kept.chunk_by(|(a, _), (b, _)| a.chunk() == b.chunk() && a.y >> 4 == b.y >> 4) {
            if run.len() <= FEW {
                block_world(r, |world| {
                    for &(pos, state) in run {
                        set(world, pos, state, flags);
                    }
                });
                continue;
            }
            sections.cells.fill(KEEP);
            for &(pos, state) in run {
                sections.cells[((pos.y & 15) << 8 | (pos.z & 15) << 4 | (pos.x & 15)) as usize] =
                    state;
            }
            sections.write_cells(r, run[0].0.chunk(), run[0].0.y >> 4);
        }
        Ok(written)
    }

    /// 按 4×4×4 对齐，刻末合起来重发一次。 / On the 4-block grid, resent once at the end of the tick.
    pub(super) fn change_biome(&mut self, area: abi::Area, biome: u32) -> Result<u32, Status> {
        if biome as usize >= mc_bamboo_data::keyed::count(mc_bamboo_data::keyed::BIOME) {
            return Err(fail!(INVALID, "there is no biome {biome}"));
        }
        let r = self.owned_area(area)?;
        let (lo, hi) = (area.min, area.max);
        let low = [lo.x & !3, lo.y & !3, lo.z & !3];
        let high = [(hi.x - 1) | 3, (hi.y - 1) | 3, (hi.z - 1) | 3];
        let mut count = 0;
        for chunk in columns(area) {
            let changed = r.chunks.resolve_biomes(chunk, |pos, old| {
                let inside = [pos.x, pos.y, pos.z]
                    .iter()
                    .zip(low.iter().zip(&high))
                    .all(|(at, (low, high))| (low..=high).contains(&at));
                if inside { biome } else { old }
            });
            if changed > 0 {
                r.dirty.mark(chunk);
                r.block_changes.biomes.insert(chunk);
                count += changed as u32;
            }
        }
        Ok(count)
    }

    pub(super) fn block_entities(&mut self, area: abi::Area) -> Result<Vec<abi::BlockPos>, Status> {
        let r = self.owned_area(area)?;
        let (lo, hi) = (area.min, area.max);
        let mut found = Vec::new();
        for chunk in columns(area) {
            let column = r.chunks.chunk(chunk);
            found.extend(
                column
                    .block_entities_between(lo.y, hi.y - 1)
                    .map(|entity| abi::BlockPos {
                        x: (chunk.x << 4) + entity.x as i32,
                        y: entity.y,
                        z: (chunk.z << 4) + entity.z as i32,
                    })
                    .filter(|p| (lo.x..hi.x).contains(&p.x) && (lo.z..hi.z).contains(&p.z)),
            );
        }
        found.sort_unstable_by_key(|p| (p.y, p.z, p.x));
        Ok(found)
    }
}

/// 一片碰到的、在世界高度里的段。 / Sections a box touches inside the world height.
pub(super) fn sections_of(r: &Region, lo: BlockPos, hi: BlockPos) -> std::ops::RangeInclusive<i32> {
    let height = r.chunks.height();
    let bottom = lo.y.max(height.min_y());
    let top = (hi.y - 1).min(height.max_y());
    if bottom > top {
        #[allow(clippy::reversed_empty_ranges)]
        return 1..=0;
    }
    bottom >> 4..=top >> 4
}

/// 按 y、z、x 逐格写 `pick(现在的, 位置)` 给的状态，返回变了几格。
/// Write the state `pick(current, position)` gives, by y, z, x; returns how many cells changed.
fn each_cell(
    r: &mut Region,
    lo: BlockPos,
    hi: BlockPos,
    edit: u32,
    pick: impl Fn(u32, BlockPos) -> Option<u32>,
) -> u32 {
    let flags = update_flags(edit);
    let height = r.chunks.height();
    let ys = lo.y.max(height.min_y())..hi.y.min(height.max_y() + 1);
    block_world(r, |world| {
        let mut changed = 0;
        for y in ys {
            for z in lo.z..hi.z {
                for x in lo.x..hi.x {
                    let pos = BlockPos::new(x, y, z);
                    if let Some(state) = pick(world.block_state(pos).0, pos) {
                        changed += u32::from(set(world, pos, state, flags));
                    }
                }
            }
        }
        changed
    })
}
