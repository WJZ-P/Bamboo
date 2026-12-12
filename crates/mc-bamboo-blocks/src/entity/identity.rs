//! 同一维度已占用的实体 UUID。 / Entity UUIDs occupied in one dimension.

use std::{
    collections::{HashMap, hash_map::Entry},
    hash::BuildHasher,
};

use foldhash::fast::RandomState;
use parking_lot::{Mutex, MutexGuard};

use super::EntityUid;

type Uuid = [u8; 16];
type Entries = HashMap<Uuid, EntityUid, RandomState>;
const SHARDS: usize = 256;

#[derive(Debug, Default)]
#[repr(align(128))]
struct Shard(Mutex<Entries>);

impl Shard {
    fn lock(&self) -> MutexGuard<'_, Entries> {
        self.0.lock()
    }
}

#[derive(Debug)]
pub(super) struct UuidIndex {
    hash: RandomState,
    shards: [Shard; SHARDS],
}

impl Clone for UuidIndex {
    fn clone(&self) -> Self {
        Self {
            hash: self.hash.clone(),
            shards: std::array::from_fn(|index| {
                Shard(Mutex::new(self.shards[index].lock().clone()))
            }),
        }
    }
}

impl Default for UuidIndex {
    fn default() -> Self {
        Self {
            hash: RandomState::default(),
            shards: std::array::from_fn(|_| Shard::default()),
        }
    }
}

impl UuidIndex {
    /// 停在刻边界时统计维度登记。 / Count dimension claims at a tick boundary.
    #[cfg(feature = "oracle-samples")]
    pub(super) fn len(&self) -> usize {
        self.shards.iter().map(|s| s.lock().len()).sum()
    }

    fn shard(&self, uuid: &Uuid) -> usize {
        self.hash.hash_one(uuid) as usize % SHARDS
    }

    pub(super) fn get(&self, uuid: &Uuid) -> Option<EntityUid> {
        self.shards[self.shard(uuid)].lock().get(uuid).copied()
    }

    /// 精确模式依加入次序决定。同维度并行岛仅在 UUID 重复时由先登记者胜出。
    /// Precise mode follows insertion order. Concurrent islands race only for identical UUIDs.
    pub(super) fn claim(&self, uuid: Uuid, uid: EntityUid) -> bool {
        if let Entry::Vacant(slot) = self.shards[self.shard(&uuid)].lock().entry(uuid) {
            slot.insert(uid);
            true
        } else {
            false
        }
    }

    pub(super) fn claim_player(&self, uuid: Uuid, uid: EntityUid) -> Result<(), EntityUid> {
        match self.shards[self.shard(&uuid)].lock().entry(uuid) {
            Entry::Vacant(slot) => {
                slot.insert(uid);
            }
            Entry::Occupied(mut slot) if *slot.get() < super::FIRST_ENTITY_ID => {
                slot.insert(uid);
            }
            Entry::Occupied(slot) => return Err(*slot.get()),
        }
        Ok(())
    }

    /// 调用方已将同树 UUID 去重。已移除的成员参加预检，随后跳过登记。
    /// The caller deduplicates tree members. Removed members take part in the preflight only.
    pub(super) fn claim_tree(&self, mut members: Vec<(Uuid, Option<EntityUid>)>) -> bool {
        members.sort_unstable_by_key(|(uuid, _)| self.shard(uuid));
        let mut groups = Vec::new();
        for chunk in members.chunk_by(|(a, _), (b, _)| self.shard(a) == self.shard(b)) {
            let entries = self.shards[self.shard(&chunk[0].0)].lock();
            if chunk.iter().any(|(uuid, _)| entries.contains_key(uuid)) {
                return false;
            }
            groups.push((entries, chunk));
        }
        for (mut entries, members) in groups {
            for &(uuid, uid) in members {
                if let Some(uid) = uid {
                    entries.insert(uuid, uid);
                }
            }
        }
        true
    }

    pub(super) fn release(&self, uuid: Uuid, uid: EntityUid) {
        if let Entry::Occupied(entry) = self.shards[self.shard(&uuid)].lock().entry(uuid)
            && *entry.get() == uid
        {
            entry.remove();
        }
    }
}
