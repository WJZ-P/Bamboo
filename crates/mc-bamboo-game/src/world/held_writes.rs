//! 混合驱动下岛上函数的全局写按确定的先后落地。
//!
//! 多岛时岛上的函数（和 `/execute` 链）写计分板 / 命令存储这类全局状态时，写先排在岛上，
//! 交回时由主控在权威副本上重做（`global_port::apply_all`）。混合驱动下各岛回来的先后随快慢
//! 变：晚到的岛这一刻的写会落在别的岛下一刻的写后面，不可交换的写（`set`、`operation =`、
//! `operation *=` 和 `+=` 交错、存储的 `set` / `append`）最后的值就随线程快慢变。
//!
//! 所以混合驱动下这些写（[`FunctionWrite`]）交回时不当场落地，按 [`HeldKey`]（主控的刻号、
//! 岛的编号、岛内提交顺序）排进它的岛的槽位；只有全部岛都交回过的刻（[`IslandSlot::done`]
//! 的最小值）里的写才按这个先后落地，落地时要用产生它的岛的世界（选择器要找它的实体），
//! 所以排在最前的那条的岛不在主控手里时就停下，等它回来。岛自己还排着的写在它下一刻开头
//! 重做到它自己的快照上（[`Island::replay`]），它读自己前几刻的写和以前一样当刻可见。
//! 齐步驱动（各岛每刻按编号依次交回）不排。
//!
//! Function global writes from islands land in a fixed order under the hybrid drive.
//!
//! With several islands, functions (and `/execute` chains) on an island queue their
//! writes to global state such as the scoreboard and command storage, and the master
//! replays them on the authoritative copy at hand-back (`global_port::apply_all`). Under
//! the hybrid drive the order islands come back in depends on speed: a late island's
//! writes for a tick land after another island's writes for the next tick, so
//! non-commutative writes (`set`, `operation =`, interleaved `operation *=` and `+=`,
//! storage `set` / `append`) end with values that depend on thread timing.
//!
//! So under the hybrid drive these writes ([`FunctionWrite`]) do not land at hand-back:
//! they are held in their island's slot by [`HeldKey`] (the master's tick number, the
//! island id, the submission order within the island), and only writes of ticks every
//! island has handed back (the smallest [`IslandSlot::done`]) land, in that order. A write
//! lands on the world of the island that produced it (selectors look for its entities),
//! so landing stops while the island of the earliest write is away and resumes when it is
//! back. An island's own held writes are replayed on its own snapshot at the start of its
//! next tick ([`Island::replay`]), so it reads its earlier writes as soon as before. The
//! lockstep drive (islands hand back one by one in id order every tick) holds nothing.
//!
//! [`IslandSlot::done`]: crate::island::IslandSlot::done
//! [`Island::replay`]: crate::island::Island::replay

use mc_bamboo_world::director::{HOME_REGION, RegionId};

use super::World;
use crate::{
    global_port::{FunctionWrite, GlobalEffect, HeldKey, HeldWrite},
    island::Borrow,
};

impl World {
    /// 混合驱动下岛 `id` 交回：它这一刻的函数写排进它的槽位（[`HeldKey`] 的刻号是这次派出跑
    /// 的那一刻），记下它交回到了哪一刻；别的改动原样还回去，照旧当场应用。别的驱动下什么
    /// 都不排。
    ///
    /// Island `id` hands back under the hybrid drive: its function writes of this tick are
    /// held in its slot (the [`HeldKey`] tick is the one this dispatch ran) and the slot
    /// records how far it has handed back; every other change is returned to be applied at
    /// once as before. Other drives hold nothing.
    pub(super) fn hold_function_writes(
        &mut self,
        id: RegionId,
        effects: Vec<GlobalEffect>,
    ) -> Vec<GlobalEffect> {
        if !self.hybrid() {
            return effects;
        }
        let Some(tick) = self.islands.get(id).map(|island| island.tick_key) else {
            return effects;
        };
        let mut now = Vec::new();
        let mut held = Vec::new();
        for effect in effects {
            match FunctionWrite::take(effect) {
                Ok(write) => {
                    self.master.hybrid.held_seq += 1;
                    held.push(HeldWrite {
                        key: HeldKey {
                            tick,
                            island: id,
                            seq: self.master.hybrid.held_seq,
                        },
                        write,
                    });
                }
                Err(other) => now.push(other),
            }
        }
        if let Some(slot) = self.islands.slot_mut(id) {
            slot.held.extend(held);
            slot.done = slot.done.max(tick);
        }
        now
    }

    /// 按 [`HeldKey`] 的先后落地排着的函数写：只落全部岛都交回过的刻里的，排在最前的那条的
    /// 岛不在主控手里时停下。`force`（关服）时不看刻号，停放着的岛排着的全部落地。
    ///
    /// Land held function writes in [`HeldKey`] order: only those of ticks every island
    /// has handed back, stopping while the island of the earliest one is away. With
    /// `force` (shutdown) the tick does not matter and everything held by parked islands
    /// lands.
    pub(super) fn flush_held_writes(&mut self, force: bool) {
        let watermark = if force {
            u64::MAX
        } else {
            match self.islands.min_done() {
                Some(watermark) => watermark,
                None => return,
            }
        };
        while let Some((owner, key)) = self.islands.held_front() {
            if key.tick > watermark || !self.islands.is_parked(owner) {
                return;
            }
            let next = self
                .islands
                .held_front_except(Some(owner))
                .map(|(_, key)| key);
            let Some(slot) = self.islands.slot_mut(owner) else {
                return;
            };
            let count = slot
                .held
                .iter()
                .take_while(|write| {
                    write.key.tick <= watermark && next.is_none_or(|next| write.key < next)
                })
                .count();
            let effects: Vec<GlobalEffect> = slot
                .held
                .drain(..count)
                .map(|write| write.write.into_effect())
                .collect();
            self.on_master(owner, Borrow::All, |global, region| {
                crate::global_port::apply_all(global, region, effects);
            });
        }
    }

    /// 岛 `from` 要并进 `into`（或者要拆掉）：它排着的写交给 `into` 的槽位，先后不变（先后
    /// 按产生时的岛编号排，和现在归哪个岛无关）。
    ///
    /// Island `from` is about to merge into `into` (or to be dropped): its held writes move
    /// to `into`'s slot in the same order (the order goes by the island id at production,
    /// not by the island holding the write now).
    pub(super) fn move_held_writes(&mut self, from: RegionId, into: RegionId) {
        let moved = self.take_held_writes(from);
        self.give_held_writes(into, moved);
    }

    /// 拿走岛 `id` 排着的写（合岛时它的槽位要拿掉）。
    ///
    /// Take island `id`'s held writes (its slot goes away in a merge).
    pub(super) fn take_held_writes(&mut self, id: RegionId) -> Vec<HeldWrite> {
        self.islands
            .slot_mut(id)
            .map(|slot| std::mem::take(&mut slot.held))
            .unwrap_or_default()
    }

    /// 把排着的写交给岛 `id`，按先后并进它自己的。
    ///
    /// Hand held writes to island `id`, merged into its own in order.
    pub(super) fn give_held_writes(&mut self, id: RegionId, moved: Vec<HeldWrite>) {
        if moved.is_empty() {
            return;
        }
        if let Some(slot) = self.islands.slot_mut(id) {
            slot.held.extend(moved);
            slot.held.sort_by_key(|write| write.key);
        }
    }

    /// 拆掉空岛之前，它们排着的写交给家岛（空岛上没有实体，这些写不用它的世界）。
    ///
    /// Before empty islands are dropped, their held writes go to home (an empty island has
    /// no entities, so these writes do not need its world).
    pub(super) fn adopt_held_writes_of_empty_islands(&mut self) {
        let empty: Vec<RegionId> = self
            .islands
            .parked_ids()
            .into_iter()
            .filter(|&id| {
                id != HOME_REGION
                    && self
                        .islands
                        .get(id)
                        .is_some_and(crate::island::Island::is_empty)
            })
            .collect();
        for id in empty {
            self.move_held_writes(id, HOME_REGION);
        }
    }
}
