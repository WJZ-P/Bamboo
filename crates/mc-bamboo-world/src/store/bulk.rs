//! 一次写一整段，见 [`crate::chunk::bulk`]。 / Whole-section writes, see [`crate::chunk::bulk`].

use mc_bamboo_core::{BlockPos, ChunkPos};

use super::ChunkStore;
use crate::{
    chunk::bulk::{SectionEdit, cell_pos},
    light::SectionPos,
    palette::PalettedContainer,
};

impl ChunkStore {
    /// 写进 `edit` 里的变化，光照也排好，和逐格 [`Self::set_block`] 的结果相同。
    ///
    /// `edit` 必须是刚对着这一段算出来的，里面不能有方块实体的格子。`whole` 是写完以后整段的样子，
    /// 给了就直接抄。区块要已经加载（无限模式要已经改过），段要在世界里。
    ///
    /// Apply `edit` and queue its light, with the result of per-cell [`Self::set_block`]. The edit
    /// must have just been planned against this section and hold no block entity cells. `whole`,
    /// when given, is the final section and is copied. The chunk must be loaded.
    pub fn write_section(
        &mut self,
        pos: ChunkPos,
        section_y: i32,
        edit: &SectionEdit,
        whole: Option<&PalettedContainer>,
    ) {
        if edit.is_empty() {
            return;
        }
        let Self {
            template,
            edited,
            light,
            ..
        } = self;
        let chunk = edited.chunks.entry(pos).or_insert_with(|| template.clone());
        let Some(index) = chunk.height().section_index(section_y) else {
            return;
        };
        let corner = BlockPos::new(pos.x << 4, section_y << 4, pos.z << 4);
        let cells = edit.changes();
        light.section_changing(
            chunk,
            pos,
            cells.map(|(cell, _, new)| (cell_pos(corner, cell), new)),
        );
        let was_empty = chunk.sections()[index].is_empty();
        let mut lit = Vec::new();
        chunk.write_section(index, edit, whole, |cell, old, new| {
            lit.push((cell_pos(corner, cell), old, new));
        });
        let is_empty = chunk.sections()[index].is_empty();
        edited.bump_revision(pos);
        if was_empty != is_empty {
            light.update_section_status(SectionPos::of(corner), is_empty);
        }
        light.check_blocks(lit.into_iter());
    }
}
