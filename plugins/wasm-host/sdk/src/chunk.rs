//! `read_chunk` 读来的一块。 / A chunk read by `read_chunk`.
use crate::{BlockPos, Status, Tag, bindings};

/// 某一刻的一块，是组件自己的一份，不随世界变。
/// A chunk as it was at one moment, the component's own copy that does not follow the world.
#[derive(Clone, Debug)]
pub struct ChunkCopy(bindings::ChunkCopy);

impl ChunkCopy {
    pub(crate) fn new(copy: bindings::ChunkCopy) -> Self {
        Self(copy)
    }
    /// 区块坐标。 / Chunk coordinates.
    pub fn position(&self) -> (i32, i32) {
        (self.0.x, self.0.z)
    }
    /// 有方块数据的 Y 范围。 / The range of Y with block data.
    pub fn heights(&self) -> std::ops::Range<i32> {
        let bottom = self.0.min_section * 16;
        bottom..bottom + self.0.sections.len() as i32 * 16
    }
    /// 一格的状态，`x`、`z` 是世界坐标或 0–15 都行；高度在外面是 `None`。
    /// The state of a cell. `x` and `z` may be world coordinates or 0-15; `None` outside the height.
    pub fn block(&self, x: i32, y: i32, z: i32) -> Option<u64> {
        let section = (y >> 4).checked_sub(self.0.min_section)?;
        let section = self.0.sections.get(usize::try_from(section).ok()?)?;
        cell(section, ((y & 15) << 8 | (z & 15) << 4 | x & 15) as usize)
    }
    /// 这一块里用到的状态，可能重复，也可能有已经一格都不剩的。先看它，没有要找的就不用逐格扫。
    /// The states the chunk mentions, possibly repeated or no longer placed anywhere. Look here
    /// first: without what you seek there is no need to scan the cells.
    pub fn states(&self) -> impl Iterator<Item = u64> + '_ {
        let palettes = self.0.sections.iter().map(|section| &section.palette);
        palettes.flatten().copied()
    }
    /// 一列第一个空着的 Y，`kind` 是 `HEIGHT_*`。 / First free Y of a column, by `HEIGHT_*`.
    pub fn height(&self, kind: u8, x: i32, z: i32) -> Option<i32> {
        let index = usize::from(kind) * 256 + ((z & 15) << 4 | x & 15) as usize;
        self.0.heightmaps.get(index).copied()
    }
    /// 方块实体：位置、种类编号和 NBT。NBT 用到时才解；一块里的超过 4 MiB 时，放不下的是 `REFUSED`。
    /// Block entities with position, type ID and NBT, which is decoded when reached. Those that
    /// would take the chunk's total over 4 MiB are `REFUSED`.
    pub fn block_entities(
        &self,
    ) -> impl ExactSizeIterator<Item = (BlockPos, i32, Result<Tag, Status>)> + '_ {
        self.0.block_entities.iter().map(|entity| {
            let nbt = entity.nbt.as_deref().ok_or(Status::REFUSED);
            (entity.pos, entity.kind, nbt.and_then(Tag::decode))
        })
    }
    /// 这一块里有几个实体。 / Number of entities in the chunk.
    pub fn entity_count(&self) -> u32 {
        self.0.entity_count
    }
}

fn cell(section: &bindings::SectionCopy, cell: usize) -> Option<u64> {
    if section.bits == 0 {
        return section.palette.first().copied();
    }
    let bits = section.bits as usize;
    let each = 64usize.checked_div(bits)?;
    let word = section.data.get(cell.checked_div(each)?)?;
    let entry = word >> (cell % each * bits) & (u64::MAX >> (64 - bits));
    section.palette.get(entry as usize).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_are_read_from_the_packed_words() {
        // 五位一格，一个数装十二格。 / Five bits per cell, twelve cells per number.
        let bits = 5;
        let entry = |cell: usize| (cell * 7 % 20) as u64;
        let mut data = vec![0u64; 4096usize.div_ceil(12)];
        for cell in 0..4096 {
            data[cell / 12] |= entry(cell) << (cell % 12 * bits);
        }
        let palette: Vec<u64> = (100..120).collect();
        let full = bindings::SectionCopy {
            palette,
            bits: bits as u32,
            data,
        };
        let single = bindings::SectionCopy {
            palette: vec![9],
            bits: 0,
            data: Vec::new(),
        };
        let chunk = ChunkCopy::new(bindings::ChunkCopy {
            x: -1,
            z: 2,
            min_section: -4,
            sections: vec![single, full],
            heightmaps: (0..1024).collect(),
            block_entities: Vec::new(),
            entity_count: 3,
        });
        assert_eq!((chunk.position(), chunk.heights()), ((-1, 2), -64..-32));
        assert_eq!(chunk.block(-1, -64, 47), Some(9));
        for (x, y, z) in [(0, 0, 0), (15, 15, 15), (3, 7, 9), (12, 0, 0)] {
            let at = (y as usize) << 8 | (z as usize) << 4 | x as usize;
            let found = chunk.block(x - 16, y - 48, z + 32);
            assert_eq!(found, Some(100 + entry(at)));
        }
        assert_eq!(
            (chunk.block(0, -65, 0), chunk.block(0, -32, 0)),
            (None, None)
        );
        assert_eq!(chunk.height(1, 2, 1), Some(256 + 18));
        assert_eq!(chunk.states().count(), 21);
    }
}
