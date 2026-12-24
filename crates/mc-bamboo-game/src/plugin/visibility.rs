//! Observer-local rules are temporary and move with the viewer. UUIDs survive changes of wire ID.
use super::*;
use uuid::Uuid;
#[derive(Default)]
pub(crate) struct Hidden {
    owners: BTreeMap<usize, std::collections::BTreeSet<[u8; 16]>>,
    epoch: u64,
}
impl Hidden {
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }
    pub(crate) fn has(&self, uuid: &[u8; 16]) -> bool {
        self.owners.values().any(|ids| ids.contains(uuid))
    }
    pub(crate) fn clear(&mut self, owner: usize) -> u32 {
        let Some(ids) = self.owners.remove(&owner) else {
            return 0;
        };
        self.epoch = self.epoch.wrapping_add(1);
        ids.len() as u32
    }
    pub(super) fn count(&self, owner: usize) -> u32 {
        self.owners.get(&owner).map_or(0, |ids| ids.len() as u32)
    }
}
impl Call<'_, '_> {
    pub(super) fn hidden_player(&mut self, viewer: Handle) -> Result<&mut Player, Status> {
        let (r, id) = self.owned_region(viewer)?;
        r.players
            .get_mut(&id)
            .map(|p| p.as_mut())
            .ok_or(Status::NOT_OWNED)
    }
    pub(super) fn visibility_target(
        &mut self,
        viewer: Handle,
        t: abi::DataTarget,
    ) -> Result<[u8; 16], Status> {
        match t.kind {
            abi::DATA_PLAYER if t.owner != viewer => {
                let p = self.hidden_player(t.owner)?;
                Ok(*p.uuid.as_bytes())
            }
            abi::DATA_ENTITY => {
                let (r, uid) = self.entity_owner(t.owner)?;
                Ok(r.entities.public_at(uid).ok_or(Status::NOT_OWNED)?.uuid)
            }
            // 不在线、不在这个岛上的也行，见到时就是藏着的。
            // Works for the offline and for other islands: hidden once they meet.
            abi::DATA_UUID => {
                let uuid = t.as_uuid().ok_or(Status::INVALID)?;
                let uuid = Uuid::from_u64_pair(uuid.high, uuid.low);
                if self.hidden_player(viewer)?.uuid == uuid {
                    return Err(Status::INVALID);
                }
                Ok(uuid.into_bytes())
            }
            _ => Err(Status::INVALID),
        }
    }
    pub(super) fn hide(
        &mut self,
        owner: usize,
        viewer: Handle,
        target: abi::DataTarget,
        hidden: bool,
    ) -> Result<(), Status> {
        let uuid = self.visibility_target(viewer, target)?;
        self.mark_control();
        let p = self.hidden_player(viewer)?;
        let v = &mut p.hidden;
        let changed = if hidden {
            let ids = v.owners.entry(owner).or_default();
            if ids.len() >= 1024 && !ids.contains(&uuid) {
                return Err(Status::REFUSED);
            }
            ids.insert(uuid)
        } else if let Some(ids) = v.owners.get_mut(&owner) {
            let removed = ids.remove(&uuid);
            if ids.is_empty() {
                v.owners.remove(&owner);
            }
            removed
        } else {
            false
        };
        if changed {
            v.epoch = v.epoch.wrapping_add(1);
            p.sync.invalidate_pairing()
        }
        Ok(())
    }
    pub(super) fn is_hidden(
        &mut self,
        owner: Option<usize>,
        viewer: Handle,
        target: abi::DataTarget,
    ) -> Result<bool, Status> {
        let uuid = self.visibility_target(viewer, target)?;
        let v = &self.hidden_player(viewer)?.hidden;
        Ok(match owner {
            Some(i) => v.owners.get(&i).is_some_and(|set| set.contains(&uuid)),
            None => v.has(&uuid),
        })
    }
}
