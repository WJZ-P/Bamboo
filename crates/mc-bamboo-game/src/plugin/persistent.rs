//! 插件字段复用各对象的存档保留区。 / Reuse the preserved archive fields of each owner.
use super::*;
use crate::region::block_entity_cell;
use mc_bamboo_nbt::Tag;
use mc_bamboo_plugin::fields::{Edit, Fields, Look, edit_in, look_in};
use std::collections::btree_map::Entry;

/// 各类对象的存档里放插件字段的那一项，名字和 Paper 一样，搬世界时数据还在。
/// The entry for plugin fields in each kind of save, named as in Paper so data survives a move.
const PLAYER_FIELDS: &str = "BukkitValues";
const CHUNK_FIELDS: &str = "ChunkBukkitValues";
const BLOCK_ENTITY_FIELDS: &str = "PublicBukkitValues";

impl Call<'_, '_> {
    fn data_cell(&mut self, t: abi::DataTarget) -> Result<(&mut Region, BlockPos), Status> {
        let mut pos = t.pos;
        if t.kind == abi::DATA_CHUNK {
            pos.x = pos.x.checked_mul(16).ok_or(Status::NOT_OWNED)?;
            pos.z = pos.z.checked_mul(16).ok_or(Status::NOT_OWNED)?;
        }
        let pos = checked_pos(pos)?;
        let r = self.region()?;
        if r.dim.index() as u64 != t.owner
            || !r.chunks.is_loaded(pos.chunk())
            || (t.kind == abi::DATA_BLOCK_ENTITY && !r.chunks.height().contains(pos.y))
            || r.plugins
                .as_ref()
                .and_then(|p| p.owner.as_ref())
                .is_some_and(|o| !o.owns(pos))
        {
            return Err(Status::NOT_OWNED);
        }
        Ok((r, pos))
    }
    pub(super) fn look_owner_data(
        &mut self,
        mut t: abi::DataTarget,
        look: &mut Look<'_>,
    ) -> Result<(), Status> {
        if let Some(session) = self.saved_player(&mut t)? {
            return session.files.read(t.owner, |data| {
                look_in(&data.preserved, PLAYER_FIELDS, look)
            });
        }
        match t.kind {
            abi::DATA_PLAYER => {
                let (r, id) = self.owned_region(t.owner)?;
                look_in(&r.players[&id].carried_save.preserved, PLAYER_FIELDS, look)
            }
            abi::DATA_ENTITY => {
                let (r, id) = self.entity_owner(t.owner)?;
                look(
                    r.entities
                        .persistent_data()
                        .get(&id)
                        .map_or(&[], Vec::as_slice),
                )
            }
            abi::DATA_CHUNK => {
                let (r, pos) = self.data_cell(t)?;
                let chunk = r.chunks.chunk(pos.chunk());
                look_in(&chunk.archive().preserved, CHUNK_FIELDS, look)
            }
            abi::DATA_BLOCK_ENTITY => {
                let (r, pos) = self.data_cell(t)?;
                let name = block_entity_cell::type_name(r, pos).ok_or(Status::NOT_FOUND)?;
                match block_entity_cell::preserved(r.chunks.chunk(pos.chunk()), pos, name) {
                    Some(Tag::Compound(root)) => look_in(root, BLOCK_ENTITY_FIELDS, look),
                    _ => look(&[]),
                }
            }
            _ => Err(Status::INVALID),
        }
    }
    pub(super) fn edit_owner_data(
        &mut self,
        mut t: abi::DataTarget,
        edit: &mut Edit<'_>,
    ) -> Result<(), Status> {
        if let Some(session) = self.saved_player(&mut t)? {
            return session.files.edit(t.owner, |data| {
                edit_in(&mut data.preserved, PLAYER_FIELDS, edit).map(|_| ())
            });
        }
        match t.kind {
            abi::DATA_PLAYER => {
                let (r, id) = self.owned_region(t.owner)?;
                let player = r.players.get_mut(&id).ok_or(Status::NOT_OWNED)?;
                edit_in(&mut player.carried_save.preserved, PLAYER_FIELDS, edit)?;
            }
            abi::DATA_ENTITY => {
                let (r, id) = self.entity_owner(t.owner)?;
                let pos = r
                    .entities
                    .public_at(id)
                    .ok_or(Status::NOT_OWNED)?
                    .chunk_position();
                let table = r.entities.persistent_data_mut();
                let changed = match table.entry(id) {
                    Entry::Occupied(mut entry) => {
                        let changed = edit(entry.get_mut());
                        if entry.get().is_empty() {
                            entry.remove();
                        }
                        changed?
                    }
                    Entry::Vacant(entry) => {
                        let mut fields = Fields::new();
                        let changed = edit(&mut fields)?;
                        if !fields.is_empty() {
                            entry.insert(fields);
                        }
                        changed
                    }
                };
                if changed {
                    r.dirty.mark_entities(pos);
                }
            }
            abi::DATA_CHUNK => {
                let (r, pos) = self.data_cell(t)?;
                let changed = r
                    .chunks
                    .edit_preserved_fields(pos.chunk(), |root| edit_in(root, CHUNK_FIELDS, edit))
                    .ok_or(Status::NOT_OWNED)??;
                if changed {
                    r.dirty.mark(pos.chunk());
                }
            }
            abi::DATA_BLOCK_ENTITY => {
                let (r, pos) = self.data_cell(t)?;
                let name = block_entity_cell::type_name(r, pos).ok_or(Status::NOT_FOUND)?;
                let mut tag = block_entity_cell::preserved(r.chunks.chunk(pos.chunk()), pos, name)
                    .cloned()
                    .unwrap_or_else(|| block_entity_cell::with_metadata(&[], name, pos));
                let Tag::Compound(root) = &mut tag else {
                    return Err(Status::INVALID);
                };
                if edit_in(root, BLOCK_ENTITY_FIELDS, edit)? {
                    if !r.chunks.set_preserved_block_entity(pos, tag) {
                        return Err(Status::NOT_FOUND);
                    }
                    r.dirty.mark(pos.chunk());
                }
            }
            _ => return Err(Status::INVALID),
        }
        Ok(())
    }
}
