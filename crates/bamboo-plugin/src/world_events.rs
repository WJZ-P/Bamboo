//! 世界发起的方块事件：位置列表视图和爆炸列表的读写。
//! World-driven block events: position list views and explosion list edits.
use crate::{Api, Status, abi, context::result};

/// 宿主借出的 `BlockPos` 数组，只在回调期间有效。 / A borrowed `BlockPos` array.
#[derive(Clone, Copy, Debug)]
pub struct Positions<'a>(&'a [u8]);

const POS_SIZE: usize = size_of::<abi::BlockPos>();

impl<'a> Positions<'a> {
    /// 校验字节数后借用。 / Borrow after checking the byte length.
    pub(crate) fn new(bytes: &'a [u8]) -> Result<Self, Status> {
        if bytes.len().is_multiple_of(POS_SIZE) {
            Ok(Self(bytes))
        } else {
            Err(Status::INVALID)
        }
    }
    /// 格数。 / Number of cells.
    pub fn len(&self) -> usize {
        self.0.len() / POS_SIZE
    }
    /// 是否为空。 / Whether there are no cells.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// 按宿主给出的顺序逐格读出。 / Cells in host order.
    pub fn iter(&self) -> impl Iterator<Item = abi::BlockPos> + 'a {
        self.0.as_chunks::<POS_SIZE>().0.iter().map(|cell| {
            let int = |at: usize| {
                i32::from_ne_bytes([cell[at], cell[at + 1], cell[at + 2], cell[at + 3]])
            };
            abi::BlockPos {
                x: int(0),
                y: int(4),
                z: int(8),
            }
        })
    }
}

impl Api {
    /// 读取当前事件的可改数值，含本监听器尚未提交的修改。`PlayerItemDamage` 返回耐久附魔
    /// 结算后的扣减量，`PlayerItemMend` 返回修补量。没有可改数值时返回 `UNAVAILABLE`。
    ///
    /// Read the editable amount including this listener's pending edit. For `PlayerItemDamage`
    /// it is the durability loss after enchantments, for `PlayerItemMend` the repair. Events without an amount return `UNAVAILABLE`.
    pub fn event_amount(self) -> Result<i32, Status> {
        let read = self.0.event_amount.ok_or(Status::TOO_OLD)?;
        let mut out = 0;
        result(unsafe { read(&mut out) })?;
        Ok(out)
    }

    /// 改当前事件的可改数值；监听器成功返回后生效，观察监听器和失败返回不提交。
    /// 超出事件允许的范围（都不能为负）返回 `INVALID`。
    ///
    /// Replace the editable amount; it commits when a non-monitor listener returns OK.
    /// Values outside the event's range (never negative) are `INVALID`.
    pub fn set_event_amount(self, value: i32) -> Result<(), Status> {
        let set = self.0.set_event_amount.ok_or(Status::TOO_OLD)?;
        result(unsafe { set(value) })
    }

    /// 读取当前事件的物品列表（编号和数量），含本监听器尚未提交的修改。只在
    /// `BlockDropItem`（方块的掉落物）回调里可用。
    ///
    /// Read the current event's items (id and count), including this listener's pending
    /// edit. Available in `BlockDropItem` (a broken block's drops).
    pub fn event_items(self) -> Result<Vec<abi::Item>, Status> {
        let read = self.0.event_items.ok_or(Status::TOO_OLD)?;
        let mut count = 0;
        match unsafe { read(std::ptr::null_mut(), 0, &mut count) } {
            Status::OK => return Ok(Vec::new()),
            Status::TOO_OLD => {}
            status => return Err(status),
        }
        let mut items = vec![abi::Item::default(); count as usize];
        result(unsafe { read(items.as_mut_ptr(), count, &mut count) })?;
        items.truncate(count as usize);
        Ok(items)
    }

    /// 替换当前事件的物品列表：不能比原列表长，编号必须是有效物品，数量 1–99；空列表清空。
    /// 第 `i` 项和原来第 `i` 项编号相同时保留原来的组件，否则是不带组件的新物品。
    /// 修改在本监听器正常返回后生效，观察监听器的修改被丢弃。
    ///
    /// Replace the item list: no longer than the original, valid ids, counts 1–99; empty
    /// clears it. Entry `i` keeps the original components when its id matches the original
    /// entry `i`, otherwise it is a plain new stack. Commits when a non-monitor listener
    /// returns OK.
    pub fn set_event_items(self, items: &[abi::Item]) -> Result<(), Status> {
        let set = self.0.set_event_items.ok_or(Status::TOO_OLD)?;
        let count = u32::try_from(items.len()).map_err(|_| Status::INVALID)?;
        result(unsafe { set(items.as_ptr(), count) })
    }

    /// 读取当前事件的格列表，含本监听器尚未提交的修改。只在 `BlockExplode`（要破坏的格）、
    /// `BlockFertilize`（骨粉改动的格）、`SpongeAbsorb`（要吸干的格）和 `StructureGrow`
    /// （树或大型蘑菇写过的格）回调里可用。
    ///
    /// Read the current event's cell list, including this listener's pending edit. Available
    /// in `BlockExplode` (cells to destroy), `BlockFertilize` (cells bone meal changed),
    /// `SpongeAbsorb` (cells to drain) and `StructureGrow` (cells the structure wrote).
    pub fn event_blocks(self) -> Result<Vec<abi::BlockPos>, Status> {
        let read = self.0.event_blocks.ok_or(Status::TOO_OLD)?;
        let mut count = 0;
        match unsafe { read(std::ptr::null_mut(), 0, &mut count) } {
            Status::OK => return Ok(Vec::new()),
            Status::TOO_OLD => {}
            status => return Err(status),
        }
        let mut cells = vec![abi::BlockPos::default(); count as usize];
        result(unsafe { read(cells.as_mut_ptr(), count, &mut count) })?;
        cells.truncate(count as usize);
        Ok(cells)
    }

    /// 只保留给出的格，每格必须仍在当前列表里且不重复；空列表等于一格都不改。
    /// 修改在本监听器正常返回后生效，观察监听器的修改被丢弃。
    ///
    /// Keep only the given cells, each still listed and unique; an empty list changes
    /// nothing. The edit takes effect when this listener returns OK; monitors are ignored.
    pub fn set_event_blocks(self, keep: &[abi::BlockPos]) -> Result<(), Status> {
        let write = self.0.set_event_blocks.ok_or(Status::TOO_OLD)?;
        let count = u32::try_from(keep.len()).map_err(|_| Status::INVALID)?;
        result(unsafe { write(keep.as_ptr(), count) })
    }

    /// 只保留当前事件格列表里满足条件的格，没有变化时不提交。
    /// Keep the cells matching `keep`; nothing is submitted when none are dropped.
    pub fn retain_event_blocks(
        self,
        mut keep: impl FnMut(&abi::BlockPos) -> bool,
    ) -> Result<(), Status> {
        let mut cells = self.event_blocks()?;
        let before = cells.len();
        cells.retain(|cell| keep(cell));
        if cells.len() == before {
            return Ok(());
        }
        self.set_event_blocks(&cells)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_decode_native_cells_and_reject_partial_ones() {
        let cells = [
            abi::BlockPos { x: 1, y: -2, z: 3 },
            abi::BlockPos {
                x: -30_000_000,
                y: 319,
                z: 7,
            },
        ];
        let bytes =
            unsafe { std::slice::from_raw_parts(cells.as_ptr().cast::<u8>(), size_of_val(&cells)) };
        let view = Positions::new(bytes).unwrap();
        assert_eq!(view.len(), 2);
        let read: Vec<_> = view.iter().map(|p| (p.x, p.y, p.z)).collect();
        assert_eq!(read, [(1, -2, 3), (-30_000_000, 319, 7)]);
        assert!(Positions::new(&bytes[..13]).is_err());
        assert!(Positions::new(&[]).unwrap().is_empty());
    }
}
