//! 只复查改过、等待重查或尚不能清掉的位置。所有可变借用先登记，
//! 岛的时钟平移只改已有的到期时间，不会让休眠的箱子生效。
//! Revisit only changed entries, scheduled rechecks and deferred removals.
//! Mutable access registers the position first. Clock shifts only move existing deadlines.

use std::{collections::BTreeSet, ops::Deref};

use mc_bamboo_core::{BlockPos, ChunkPos};

use super::{ContainerEntry, ItemStack};
use crate::pos_map::PosMap;

/// 带重查和清理候选集的容器表。 / Container table with a set of recheck and cleanup candidates.
#[derive(Debug, Default)]
pub(crate) struct Containers {
    entries: PosMap<ContainerEntry>,
    active: BTreeSet<BlockPos>,
    edits: Edits,
}

#[derive(Debug, Default)]
struct Edits {
    touched: Vec<BlockPos>,
    scan_all: bool,
}

impl Deref for Containers {
    type Target = PosMap<ContainerEntry>;

    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}

impl<'a> IntoIterator for &'a Containers {
    type Item = (&'a BlockPos, &'a ContainerEntry);
    type IntoIter = std::collections::btree_map::Iter<'a, BlockPos, ContainerEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter()
    }
}

fn removable(entry: &ContainerEntry) -> bool {
    entry.dead
        || (entry.open_count <= 0
            && entry.loot_table.is_none()
            && entry.slots.iter().all(ItemStack::is_empty))
}

fn needs_check(entry: &ContainerEntry) -> bool {
    entry.recheck_at.is_some() || removable(entry)
}

impl Edits {
    // 借出时还不知道这次改动是否留下待办。密集修改改为顺序扫一次，避免逐个插树再移除。
    // The edit's outcome is unknown at borrow time. For dense edits scan once instead
    // of inserting and then removing every touched position from the tree.
    fn touch(&mut self, pos: BlockPos, size: usize) {
        if self.scan_all || self.touched.last() == Some(&pos) {
            return;
        }
        if self.touched.len() >= (size / 16).max(8) {
            self.scan_all = true;
            self.touched.clear();
        } else {
            self.touched.push(pos);
        }
    }
}

impl Containers {
    fn refresh(&mut self) {
        if std::mem::take(&mut self.edits.scan_all) {
            for (&pos, entry) in &self.entries {
                if needs_check(entry) {
                    self.active.insert(pos);
                }
            }
        } else if !self.edits.touched.is_empty() {
            for pos in self.edits.touched.drain(..) {
                if self.entries.get(&pos).is_some_and(needs_check) {
                    self.active.insert(pos);
                }
            }
        }
    }

    /// 用新条目的状态替换原来的候选标记。 / Replace membership based on the new entry.
    pub(crate) fn insert(
        &mut self,
        pos: BlockPos,
        entry: ContainerEntry,
    ) -> Option<ContainerEntry> {
        if needs_check(&entry) {
            self.active.insert(pos);
        } else {
            self.active.remove(&pos);
        }
        self.entries.insert(pos, entry)
    }

    /// 同时从容器表和候选集摘掉该位置。 / Remove the position from both collections.
    pub(crate) fn remove(&mut self, pos: &BlockPos) -> Option<ContainerEntry> {
        self.active.remove(pos);
        self.entries.remove(pos)
    }

    /// 借出前登记，归还时条目可能已变空。 / Track the entry before it can become empty.
    pub(crate) fn get_mut(&mut self, pos: &BlockPos) -> Option<&mut ContainerEntry> {
        let size = self.entries.len();
        let entry = self.entries.get_mut(pos)?;
        self.edits.touch(*pos, size);
        Some(entry)
    }

    /// 新建和复用都要登记。 / Track both inserted and reused entries.
    pub(super) fn get_or_insert_with(
        &mut self,
        pos: BlockPos,
        make: impl FnOnce() -> ContainerEntry,
    ) -> &mut ContainerEntry {
        self.edits.touch(pos, self.entries.len());
        self.entries.get_or_insert_with(pos, make)
    }

    /// 按岛的时钟差平移待执行的重查。 / Shift pending checks to the destination clock.
    pub(crate) fn rebase(&mut self, delta: i64) {
        self.refresh();
        for pos in &self.active {
            if let Some(at) = self
                .entries
                .get_mut(pos)
                .and_then(|e| e.recheck_at.as_mut())
            {
                *at = at.rebased(delta);
            }
        }
    }

    /// 没有候选时也不必遍历菜单。 / With no candidates the menu scan can be skipped.
    pub(super) fn has_candidates(&mut self) -> bool {
        self.refresh();
        !self.active.is_empty()
    }

    /// 保持原表按位置重查的次序。 / Visit candidates in the original position order.
    pub(super) fn candidates(&mut self) -> impl Iterator<Item = (BlockPos, &ContainerEntry)> {
        self.refresh();
        self.active
            .iter()
            .filter_map(|pos| Some((*pos, self.entries.get(pos)?)))
    }

    /// 保留仍被菜单引用的空条目。 / Keep empty entries still referenced by menus.
    pub(super) fn forget_unused(&mut self, targeted: &BTreeSet<BlockPos>) {
        self.refresh();
        self.active.retain(|pos| {
            let Some(entry) = self.entries.get(pos) else {
                return false;
            };
            if !removable(entry) {
                return entry.recheck_at.is_some();
            }
            if targeted.contains(pos) {
                return true;
            }
            self.entries.forget(pos);
            false
        });
    }

    /// 装柱时移除候选，重新插入时按内容恢复。 / Drop candidates on export and rebuild on insertion.
    pub(crate) fn take_chunks(
        &mut self,
        chunks: &BTreeSet<ChunkPos>,
    ) -> Vec<(BlockPos, ContainerEntry)> {
        let items = self.entries.take_chunks(chunks);
        for (pos, _) in &items {
            self.active.remove(pos);
        }
        items
    }

    /// 随条目一起搬走待处理的位置。 / Move pending positions with their entries.
    pub(crate) fn split_off_chunks(&mut self, chunks: &BTreeSet<ChunkPos>) -> Self {
        self.refresh();
        let entries = self.entries.split_off_chunks(chunks);
        let active = entries
            .keys()
            .filter(|p| self.active.remove(p))
            .copied()
            .collect();
        Self {
            entries,
            active,
            ..Self::default()
        }
    }

    /// 合并两个不相交的岛和各自的候选。 / Merge disjoint islands and their candidate sets.
    pub(crate) fn absorb(&mut self, mut other: Self) {
        other.refresh();
        self.entries.absorb(other.entries);
        self.active.append(&mut other.active);
    }

    #[cfg(test)]
    /// 测试里允许改整张表，先登记全部位置。 / Track all entries before bulk edits in tests.
    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut ContainerEntry> {
        self.active.extend(self.entries.keys().copied());
        self.entries.values_mut()
    }

    /// 见 [`PosMap::take_touched`]。 / See [`PosMap::take_touched`].
    pub(crate) fn take_touched(&mut self, chunk: ChunkPos) -> bool {
        self.entries.take_touched(chunk)
    }

    #[cfg(test)]
    /// 模拟区块索引漏项。 / Simulate a missing chunk index entry.
    pub(crate) fn forget_index_for_test(&mut self, pos: BlockPos) {
        self.entries.forget_index_for_test(pos);
    }
}
