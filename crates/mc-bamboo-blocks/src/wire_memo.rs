//! 一串邻居更新里，红石线的输入只算一次的那部分。
//!
//! 一根线变一次功率要通知 42 格，来回传的时候同一格会被问上十几次，每次都要重看周围
//! 几十格。其实这一串里变的几乎只有线自己的功率：旁边的方块给多少信号、要看哪几根线，
//! 都没有变。这里按格记下这两样，之后只读那几根线的功率；算出来的功率也记着，直到其中
//! 哪根线变了。
//!
//! 只在一串更新里有效（[`WireMemo::forget`]），期间有别的方块变了就整张作废
//! （[`WireMemo::note_write`]），所以每次得到的结果和重新算一遍相同。
//!
//! The part of a redstone wire's input that is computed once per run of neighbour updates.
//! One power change notifies 42 cells and the same wire is asked a dozen times as the signal
//! ripples, each time looking at dozens of blocks. Within such a run almost nothing but wire
//! power changes: what the other blocks give and which wires matter stay put. Both are kept
//! per cell here, so later questions only read those wires, and the resulting strength is kept
//! until one of them changes. The memo lives for one run and is dropped whenever any other
//! block changes, so every answer equals a fresh evaluation.

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::blocks;

use crate::state::{BlockState, POWER, SupportType};

/// 一根线会看哪些格子的线，第 `index` 个：旁边四格，再是旁边四格的上面、下面。
///
/// The `index`-th cell whose wire may feed the one at `pos`: the four beside it, then those
/// above and below the four.
pub(crate) fn wire_candidate(pos: BlockPos, index: usize) -> BlockPos {
    let beside = pos.relative(Direction::HORIZONTAL[index % 4]);
    match index / 4 {
        0 => beside,
        1 => beside.above(),
        _ => beside.below(),
    }
}

/// [`wire_candidate`] 有几格。这种关系是对称的：甲看得到乙的线，乙也看得到甲的。
///
/// How many cells [`wire_candidate`] has. The relation is symmetric.
pub(crate) const WIRE_CANDIDATES: usize = 12;

/// 一根线的输入，见模块说明。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WireInputs {
    /// 线以外的方块给的信号，`getBlockSignal`。
    pub(crate) block_signal: u8,
    /// `getIncomingWireSignal` 要看的线，第几位就是第几个 [`wire_candidate`]。
    pub(crate) wires: u16,
}

#[cfg(test)]
thread_local! {
    /// 测试里关掉整张表，和照常重算的路径比对。
    ///
    /// Turns the memo off, so tests can compare against plain re-evaluation.
    pub(crate) static OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[derive(Clone, Copy)]
struct Entry {
    pos: BlockPos,
    epoch: u32,
    /// 不能记的格子是 `None`：线待不住，或者旁边的信号存在方块实体里。
    ///
    /// `None` for a cell that cannot be kept: the wire does not survive there, or a
    /// neighbour's signal lives in its block entity.
    inputs: Option<WireInputs>,
    /// 用 `inputs` 算出来的功率，它看的线里有一根变了就清掉。
    ///
    /// The strength computed from `inputs`, cleared when a wire it reads changes.
    strength: Option<u8>,
}

/// 水平各取 4 位：线的信号最多传 15 格，一串更新里来回传的那一小段不会互相挤掉。
///
/// Four bits of x and z each: a signal reaches 15 cells, so the stretch that ripples within
/// one run does not evict itself.
const ENTRIES: usize = 256;

/// 直接按位置取下标的小表，用到时才分配。
#[derive(Default)]
pub(crate) struct WireMemo {
    entries: Vec<Entry>,
    epoch: u32,
}

impl WireMemo {
    /// 从现在起以前记的都不算。
    pub(crate) fn forget(&mut self) {
        if !self.entries.is_empty() {
            self.epoch += 1;
        }
    }

    /// 写了一格方块。只是线的功率或连线变了，或者这个变化线看不出来时，记的还能用。
    ///
    /// A block was written. The memo survives a change of wire power or connections and any
    /// change a wire cannot tell.
    pub(crate) fn note_write(&mut self, pos: BlockPos, old: BlockState, new: BlockState) {
        if self.entries.is_empty() {
            return;
        }
        if !looks_the_same(old, new) {
            self.epoch += 1;
        } else if old.is(blocks::REDSTONE_WIRE) && old.get(POWER) != new.get(POWER) {
            for index in 0..WIRE_CANDIDATES {
                let reader = wire_candidate(pos, index);
                let entry = &mut self.entries[slot(reader)];
                if entry.pos == reader {
                    entry.strength = None;
                }
            }
        }
    }

    /// 这一格记过的输入。外层 `None` 是没记过。
    pub(crate) fn get(&self, pos: BlockPos) -> Option<Option<WireInputs>> {
        self.entry(pos).map(|entry| entry.inputs)
    }

    /// 这一格算过、现在还作数的功率。
    ///
    /// The strength worked out for this cell, if it still holds.
    pub(crate) fn strength(&self, pos: BlockPos) -> Option<i32> {
        self.entry(pos)?.strength.map(i32::from)
    }

    /// 记下从 [`Self::get`] 或 [`Self::put`] 的那份输入算出的功率。
    ///
    /// Keep the strength computed from the inputs of [`Self::get`] or [`Self::put`].
    pub(crate) fn keep_strength(&mut self, pos: BlockPos, strength: i32) {
        let epoch = self.epoch;
        if let Some(entry) = self.entries.get_mut(slot(pos))
            && entry.epoch == epoch
            && entry.pos == pos
        {
            entry.strength = u8::try_from(strength).ok();
        }
    }

    fn entry(&self, pos: BlockPos) -> Option<&Entry> {
        let entry = self.entries.get(slot(pos))?;
        (entry.epoch == self.epoch && entry.pos == pos).then_some(entry)
    }

    pub(crate) fn put(&mut self, pos: BlockPos, inputs: Option<WireInputs>) {
        if self.entries.is_empty() {
            // 空表项的纪元是 0，永远不等于现在的纪元。
            // Blank entries carry epoch 0, which is never the current one.
            self.epoch = 1;
            self.entries = vec![
                Entry {
                    pos: BlockPos::new(0, 0, 0),
                    epoch: 0,
                    inputs: None,
                    strength: None,
                };
                ENTRIES
            ];
        }
        self.entries[slot(pos)] = Entry {
            pos,
            epoch: self.epoch,
            inputs,
            strength: None,
        };
    }
}

fn slot(pos: BlockPos) -> usize {
    let cell = (pos.x & 15) | (pos.z & 15) << 4;
    // 上下层的线常常叠在同一列上，按高度错开。
    // Wires of different layers often share a column; spread them by height.
    (cell ^ pos.y.wrapping_mul(0x35) & 0xff) as usize
}

/// 对周围的线来说这一格没有变：还是同一种方块、不发信号，导不导电、顶面撑不撑得住线都一样。
/// 线自己的功率和连线不在记的范围里。
///
/// Whether nearby wires cannot tell the difference: the same block, no signal source, with
/// the same conductivity and the same support on top. A wire's own power and connections are
/// not part of the memo.
fn looks_the_same(old: BlockState, new: BlockState) -> bool {
    if !old.is_same_block(new) {
        return false;
    }
    let sturdy = |state: BlockState| state.is_face_sturdy(Direction::Up, SupportType::Full);
    old.is(blocks::REDSTONE_WIRE)
        || !old.is_signal_source()
            && !old.block().dynamic_shape
            && old.block().offset.is_none()
            && old.is_redstone_conductor() == new.is_redstone_conductor()
            && sturdy(old) == sturdy(new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::LIT;

    const INPUTS: WireInputs = WireInputs {
        block_signal: 7,
        wires: 3,
    };

    #[test]
    fn only_changes_a_wire_can_see_drop_the_memo() {
        let wire = BlockState(blocks::REDSTONE_WIRE);
        let lamp = BlockState(blocks::REDSTONE_LAMP);
        let torch = BlockState(blocks::REDSTONE_TORCH);
        let stone = BlockState(blocks::STONE);
        let pos = BlockPos::new(-3, 70, 21);
        let after = |old: BlockState, new: BlockState| {
            let mut memo = WireMemo::default();
            memo.put(pos, Some(INPUTS));
            assert_eq!(memo.get(pos), Some(Some(INPUTS)));
            memo.note_write(pos.east(), old, new);
            memo.get(pos)
        };
        assert_eq!(after(wire, wire.with(POWER, 9)), Some(Some(INPUTS)));
        let lit = lamp.with(LIT, !lamp.get(LIT));
        assert_eq!(after(lamp, lit), Some(Some(INPUTS)));
        assert_eq!(after(torch, torch.with(LIT, !torch.get(LIT))), None);
        assert_eq!(after(stone, BlockState::AIR), None);
        assert_eq!(after(BlockState::AIR, wire), None);
    }

    #[test]
    fn a_strength_lasts_until_a_wire_it_reads_changes() {
        let wire = BlockState(blocks::REDSTONE_WIRE);
        let pos = BlockPos::new(5, 64, 5);
        for dx in -2..=2 {
            for dy in -2..=2 {
                for dz in -2..=2 {
                    let changed = pos.offset(dx, dy, dz);
                    let read = (0..WIRE_CANDIDATES).any(|at| wire_candidate(pos, at) == changed);
                    let mut memo = WireMemo::default();
                    memo.put(pos, Some(INPUTS));
                    assert_eq!(memo.strength(pos), None);
                    memo.keep_strength(pos, 11);
                    memo.note_write(changed, wire, wire);
                    assert_eq!(memo.strength(pos), Some(11));
                    memo.note_write(changed, wire, wire.with(POWER, 9));
                    assert_eq!(memo.strength(pos), (!read).then_some(11), "{changed:?}");
                    assert_eq!(memo.get(pos), Some(Some(INPUTS)));
                }
            }
        }
    }

    #[test]
    fn a_new_run_starts_empty_and_cells_do_not_answer_for_each_other() {
        let mut memo = WireMemo::default();
        let pos = BlockPos::new(5, 64, 5);
        assert_eq!(memo.get(pos), None);
        memo.put(pos, None);
        assert_eq!(memo.get(pos), Some(None));
        // 同一个下标的另一格。
        let far = BlockPos::new(21, 64, 5);
        assert_eq!(slot(pos), slot(far));
        assert_eq!(memo.get(far), None);
        memo.forget();
        assert_eq!(memo.get(pos), None);
    }
}
