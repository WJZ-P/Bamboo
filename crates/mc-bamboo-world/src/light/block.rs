//! 方块光，官方的 `BlockLightEngine`：火把、萤石这些方块自己发光，往六个方向一格格变暗。

use mc_bamboo_core::{BlockPos, ChunkPos, Direction};
use mc_bamboo_data::blocks;

use super::{
    Chunks,
    engine::{LightEngine, PULL_LIGHT_IN_ENTRY, entry},
    properties::{emission, is_empty_shape, opacity, shape_occludes},
};
use crate::{
    SECTION_SIZE,
    palette::{BLOCKS_PER_SECTION, PaletteView, PalettedContainer, for_each_packed},
};

impl LightEngine {
    /// `getEmission`：光照没打开的区块柱里方块不发光。
    fn block_emission(&self, node: BlockPos, state: u32) -> u8 {
        let emission = emission(state);
        if emission > 0 && self.storage.light_on(node.chunk()) {
            emission
        } else {
            0
        }
    }

    /// `BlockLightEngine.checkNode`。
    pub(super) fn check_block_node(&mut self, chunks: &Chunks<'_>, node: BlockPos) {
        let Some(old) = self.storage.stored_level_if_storing(node) else {
            return;
        };
        let state = chunks.state(node);
        let emission = self.block_emission(node, state);
        if emission < old {
            self.storage.set_stored_level(node, 0);
            self.enqueue_decrease(node, entry::decrease_all_directions(old));
        } else {
            self.enqueue_decrease(node, PULL_LIGHT_IN_ENTRY);
        }
        if emission > 0 {
            let data = entry::increase_light_from_emission(emission, is_empty_shape(state));
            self.enqueue_increase(node, data);
        }
    }

    /// `BlockLightEngine.propagateIncrease`。
    pub(super) fn propagate_block_increase(
        &mut self,
        chunks: &Chunks<'_>,
        from: BlockPos,
        data: u64,
        level: u8,
    ) {
        let mut from_state = None;
        for direction in Direction::ALL {
            if !entry::should_propagate_in_direction(data, direction) {
                continue;
            }
            let to = from.relative(direction);
            let Some((new_level, to_state)) = self.brighter_level(chunks, to, level) else {
                continue;
            };
            let from_state =
                *from_state.get_or_insert_with(|| propagating_state(chunks, from, data));
            if !shape_occludes(from_state, to_state, direction) {
                self.storage.set_stored_level(to, new_level);
                if new_level > 1 {
                    let data = entry::increase_skip_one_direction(
                        new_level,
                        is_empty_shape(to_state),
                        direction.opposite(),
                    );
                    self.enqueue_increase(to, data);
                }
            }
        }
    }

    /// 从 `level` 照进 `to` 以后的等级和 `to` 的方块，比 `to` 现在亮的时候才有。`to` 不存光照时也没有。
    ///
    /// 官方先用 `level - 1` 粗筛一遍，过了才读方块。
    pub(super) fn brighter_level(
        &self,
        chunks: &Chunks<'_>,
        to: BlockPos,
        level: u8,
    ) -> Option<(u8, u32)> {
        let current = self.storage.stored_level_if_storing(to)?;
        if level.saturating_sub(1) <= current {
            return None;
        }
        let state = chunks.state(to);
        let new_level = level.saturating_sub(opacity(state));
        (new_level > current).then_some((new_level, state))
    }

    /// `BlockLightEngine.propagateDecrease`。
    pub(super) fn propagate_block_decrease(
        &mut self,
        chunks: &Chunks<'_>,
        from: BlockPos,
        data: u64,
    ) {
        let old_level = entry::from_level(data);
        for direction in Direction::ALL {
            if !entry::should_propagate_in_direction(data, direction) {
                continue;
            }
            let to = from.relative(direction);
            let Some(level) = self.storage.stored_level_if_storing(to) else {
                continue;
            };
            if level == 0 {
                continue;
            }
            if level < old_level {
                let state = chunks.state(to);
                let emission = self.block_emission(to, state);
                self.storage.set_stored_level(to, 0);
                if emission < level {
                    let data = entry::decrease_skip_one_direction(level, direction.opposite());
                    self.enqueue_decrease(to, data);
                }
                if emission > 0 {
                    let data = entry::increase_light_from_emission(emission, is_empty_shape(state));
                    self.enqueue_increase(to, data);
                }
            } else {
                let data = entry::increase_only_one_direction(level, false, direction.opposite());
                self.enqueue_increase(to, data);
            }
        }
    }

    /// `BlockLightEngine.propagateLightSources`：打开光照，从区块里每个发光的方块往外照。
    /// 区块段从下往上，段里 y、z、x 都是升序，和官方扫描的顺序一样。
    pub(super) fn propagate_block_light_sources(&mut self, chunks: &Chunks<'_>, pos: ChunkPos) {
        self.storage.set_light_enabled(pos, true);
        let chunk = chunks.chunk(pos);
        for (index, section) in chunk.sections().iter().enumerate() {
            if !section.maybe_has(|state| emission(state) != 0) {
                continue;
            }
            let bottom = chunk.height().min_y() + index as i32 * SECTION_SIZE;
            visit_emitters(section.blocks(), |index, data| {
                let x = index as i32 & 15;
                let z = (index as i32 >> 4) & 15;
                let y = bottom + (index as i32 >> 8);
                self.enqueue_increase(BlockPos::new(pos.x * 16 + x, y, pos.z * 16 + z), data);
            });
        }
    }
}

// 打包下标就是官方的 y、z、x 扫描顺序。局部调色板最多 256 项，零表示不发光。
// Packed indices follow the y, z, x scan order. A local palette has at most 256 entries.
// Zero denotes a non-emitter.
fn visit_emitters(blocks: &PalettedContainer, mut visit: impl FnMut(usize, u64)) {
    let source = |state| match emission(state) {
        0 => 0,
        level => entry::increase_light_from_emission(level, is_empty_shape(state)),
    };
    let mut index = 0;
    let mut emit = |data| {
        if data != 0 {
            visit(index, data);
        }
        index += 1;
    };
    match blocks.palette() {
        PaletteView::Single(state) => {
            let data = source(state);
            if data != 0 {
                for i in 0..BLOCKS_PER_SECTION {
                    visit(i, data);
                }
            }
        }
        PaletteView::Indirect(states) => {
            let mut entries = [0; 256];
            for (slot, &state) in entries.iter_mut().zip(states) {
                *slot = source(state);
            }
            for_each_packed(blocks.data(), blocks.bits(), BLOCKS_PER_SECTION, |id| {
                emit(entries[id as usize]);
            });
        }
        PaletteView::Global => {
            for_each_packed(blocks.data(), blocks.bits(), BLOCKS_PER_SECTION, |id| {
                emit(source(id));
            });
        }
    }
}

/// 传播起点的方块。入队时标了“空形状”的话按空气算，省一次读取，结果相同。
pub(super) fn propagating_state(chunks: &Chunks<'_>, from: BlockPos, data: u64) -> u32 {
    if entry::is_from_empty_shape(data) {
        blocks::AIR
    } else {
        chunks.state(from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_emitters_follow_the_full_cell_scan() {
        for count in [0, 1, 16, 32, 64, 128, 256] {
            let mut section = PalettedContainer::blocks(blocks::GLOWSTONE);
            for i in 0..count {
                section.set(i, i as u32);
            }
            if count > 0 {
                for i in (count..BLOCKS_PER_SECTION).step_by(7) {
                    section.set(i, blocks::AIR);
                }
                section.set(BLOCKS_PER_SECTION - 1, blocks::TORCH);
            }
            let mut actual = Vec::new();
            visit_emitters(&section, |i, data| actual.push((i, data)));
            let expected = (0..BLOCKS_PER_SECTION)
                .filter_map(|i| {
                    let state = section.get(i);
                    let power = emission(state);
                    (power != 0).then(|| {
                        (
                            i,
                            entry::increase_light_from_emission(power, is_empty_shape(state)),
                        )
                    })
                })
                .collect::<Vec<_>>();
            assert_eq!(actual.len(), expected.len());
            for (a, b) in actual.into_iter().zip(expected) {
                assert_eq!(a, b);
            }
        }
    }
}
