//! 同一维度已占用的实体 UUID。 / Entity UUIDs occupied in one dimension.

use std::{
    collections::{HashMap, hash_map::Entry},
    hash::BuildHasher,
};

use foldhash::fast::RandomState;
use parking_lot::{Mutex, MutexGuard};

use super::{
    Entity, EntityPublic, EntityUid, KindPublic,
    mob::{MobType, neutral::LoadedTarget},
};

/// 生成时只需读取活物类型和可攻击性，不必借用另一座岛的实体表。
/// Spawn-time references only need the living kind and attackability, never the remote row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Claim {
    pub(super) uid: EntityUid,
    kind: Option<MobType>,
    attackable: Option<bool>,
}

impl Claim {
    pub(super) fn plain(uid: EntityUid) -> Self {
        Self {
            uid,
            kind: None,
            attackable: None,
        }
    }

    pub(super) fn entity(entity: &Entity) -> Self {
        let Some(mob) = entity.kind.mob() else {
            return Self::plain(entity.id);
        };
        Self {
            uid: entity.id,
            kind: Some(mob.mob_type),
            attackable: Some(mob.health > 0.0 && !mob.invulnerable),
        }
    }

    pub(super) fn row(row: &EntityPublic) -> Self {
        let KindPublic::Mob(mob) = &row.kind else {
            return Self::plain(row.uid);
        };
        Self {
            uid: row.uid,
            kind: Some(mob.mob_type),
            attackable: Some(mob.is_alive() && !mob.invulnerable),
        }
    }

    pub(super) fn living(self) -> Option<LoadedTarget> {
        Some(LoadedTarget {
            uid: self.uid,
            kind: self.kind,
            attackable: self.attackable? && self.kind != Some(MobType::Ghast),
        })
    }
}

type Uuid = [u8; 16];
type Entries = HashMap<Uuid, Claim, RandomState>;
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
        self.lookup(uuid).map(|entry| entry.uid)
    }

    pub(super) fn lookup(&self, uuid: &Uuid) -> Option<Claim> {
        self.shards[self.shard(uuid)].lock().get(uuid).copied()
    }

    pub(super) fn update(&self, uuid: &Uuid, claim: Claim) {
        if let Some(entry) = self.shards[self.shard(uuid)].lock().get_mut(uuid)
            && entry.uid == claim.uid
        {
            *entry = claim;
        }
    }

    pub(super) fn player(&self, uuid: &Uuid, uid: EntityUid, attackable: bool) {
        self.update(
            uuid,
            Claim {
                uid,
                kind: None,
                attackable: Some(attackable),
            },
        );
    }

    /// 精确模式依加入次序决定。同维度并行岛仅在 UUID 重复时由先登记者胜出。
    /// Precise mode follows insertion order. Concurrent islands race only for identical UUIDs.
    pub(super) fn claim(&self, uuid: Uuid, claim: Claim) -> bool {
        if let Entry::Vacant(slot) = self.shards[self.shard(&uuid)].lock().entry(uuid) {
            slot.insert(claim);
            true
        } else {
            false
        }
    }

    pub(super) fn claim_player(&self, uuid: Uuid, uid: EntityUid) -> Result<(), EntityUid> {
        match self.shards[self.shard(&uuid)].lock().entry(uuid) {
            Entry::Vacant(slot) => {
                slot.insert(Claim::plain(uid));
            }
            Entry::Occupied(mut slot) if slot.get().uid < super::FIRST_ENTITY_ID => {
                slot.insert(Claim::plain(uid));
            }
            Entry::Occupied(slot) => return Err(slot.get().uid),
        }
        Ok(())
    }

    /// 调用方已将同树 UUID 去重。已移除的成员参加预检，随后跳过登记。
    /// The caller deduplicates tree members. Removed members take part in the preflight only.
    pub(super) fn claim_tree(&self, mut members: Vec<(Uuid, Option<Claim>)>) -> bool {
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
            && entry.get().uid == uid
        {
            entry.remove();
        }
    }
}
