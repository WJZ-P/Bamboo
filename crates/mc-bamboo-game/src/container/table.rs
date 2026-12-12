//! 只复查改过、等待重查或尚不能清掉的位置。所有可变借用先登记，
//! 岛的时钟平移只改已有的到期时间，不会让休眠的箱子生效。
//! Revisit only changed entries, scheduled rechecks and deferred removals.
//! Mutable access registers the position first. Clock shifts only move existing deadlines.

use std::{collections::BTreeSet, ops::Deref};

use mc_bamboo_core::{BlockPos, ChunkPos};

use super::{ContainerEntry, ItemStack};
use crate::pos_map::PosMap;

#[derive(Debug, Default)]
pub(crate) struct Containers {
    entries: PosMap<ContainerEntry>,
    active: BTreeSet<BlockPos>,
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

impl Containers {
    pub(crate) fn insert(
        &mut self,
        pos: BlockPos,
        entry: ContainerEntry,
    ) -> Option<ContainerEntry> {
        if entry.recheck_at.is_some() || removable(&entry) {
            self.active.insert(pos);
        } else {
            self.active.remove(&pos);
        }
        self.entries.insert(pos, entry)
    }

    pub(crate) fn remove(&mut self, pos: &BlockPos) -> Option<ContainerEntry> {
        self.active.remove(pos);
        self.entries.remove(pos)
    }

    pub(crate) fn get_mut(&mut self, pos: &BlockPos) -> Option<&mut ContainerEntry> {
        let entry = self.entries.get_mut(pos)?;
        self.active.insert(*pos);
        Some(entry)
    }

    pub(super) fn get_or_insert_with(
        &mut self,
        pos: BlockPos,
        make: impl FnOnce() -> ContainerEntry,
    ) -> &mut ContainerEntry {
        self.active.insert(pos);
        self.entries.get_or_insert_with(pos, make)
    }

    pub(crate) fn rebase(&mut self, delta: i64) {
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

    pub(super) fn has_candidates(&self) -> bool {
        !self.active.is_empty()
    }

    pub(super) fn candidates(&self) -> impl Iterator<Item = (BlockPos, &ContainerEntry)> {
        self.active
            .iter()
            .filter_map(|pos| Some((*pos, self.entries.get(pos)?)))
    }

    pub(super) fn forget_unused(&mut self, targeted: &BTreeSet<BlockPos>) {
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
            self.entries.remove(pos);
            false
        });
    }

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

    pub(crate) fn split_off_chunks(&mut self, chunks: &BTreeSet<ChunkPos>) -> Self {
        let entries = self.entries.split_off_chunks(chunks);
        let active = entries
            .keys()
            .filter(|p| self.active.remove(p))
            .copied()
            .collect();
        Self { entries, active }
    }

    pub(crate) fn absorb(&mut self, mut other: Self) {
        self.entries.absorb(other.entries);
        self.active.append(&mut other.active);
    }

    #[cfg(test)]
    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut ContainerEntry> {
        self.active.extend(self.entries.keys().copied());
        self.entries.values_mut()
    }

    #[cfg(test)]
    pub(crate) fn forget_index_for_test(&mut self, pos: BlockPos) {
        self.entries.forget_index_for_test(pos);
    }
}
