//! 插件字段复用各对象的存档保留区。 / Reuse the preserved archive fields of each owner.
use super::*;
use crate::region::block_entity_cell;
use mc_bamboo_nbt::Tag;
type Fields = Vec<(String, Tag)>;

fn read_root(root: &[(String, Tag)], name: &str) -> Result<Fields, Status> {
    match root.iter().find(|(k, _)| k == name).map(|p| &p.1) {
        Some(Tag::Compound(values)) => Ok(values.clone()),
        None => Ok(Vec::new()),
        _ => Err(Status::INVALID),
    }
}
fn write_root(root: &mut Fields, name: &str, values: Fields) {
    root.retain(|(k, _)| k != name);
    if !values.is_empty() {
        root.push((name.to_owned(), Tag::Compound(values)));
    }
}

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
    pub(super) fn read_owner_data(&mut self, t: abi::DataTarget) -> Result<Fields, Status> {
        match t.kind {
            abi::DATA_PLAYER => {
                let (r, id) = self.owned_region(t.owner)?;
                read_root(&r.players[&id].carried_save.preserved, "BukkitValues")
            }
            abi::DATA_ENTITY => {
                let (r, id) = self.entity_owner(t.owner)?;
                Ok(r.entities
                    .persistent_data()
                    .get(&id)
                    .cloned()
                    .unwrap_or_default())
            }
            abi::DATA_CHUNK => {
                let (r, pos) = self.data_cell(t)?;
                read_root(
                    &r.chunks.chunk(pos.chunk()).archive().preserved,
                    "ChunkBukkitValues",
                )
            }
            abi::DATA_BLOCK_ENTITY => {
                let (r, pos) = self.data_cell(t)?;
                let name = block_entity_cell::type_name(r, pos).ok_or(Status::NOT_FOUND)?;
                match block_entity_cell::preserved(r.chunks.chunk(pos.chunk()), pos, name) {
                    Some(Tag::Compound(root)) => read_root(root, "PublicBukkitValues"),
                    _ => Ok(Vec::new()),
                }
            }
            _ => Err(Status::INVALID),
        }
    }
    pub(super) fn write_owner_data(
        &mut self,
        t: abi::DataTarget,
        values: Fields,
    ) -> Result<(), Status> {
        match t.kind {
            abi::DATA_PLAYER => {
                let (r, id) = self.owned_region(t.owner)?;
                write_root(
                    &mut r
                        .players
                        .get_mut(&id)
                        .ok_or(Status::NOT_OWNED)?
                        .carried_save
                        .preserved,
                    "BukkitValues",
                    values,
                );
            }
            abi::DATA_ENTITY => {
                let (r, id) = self.entity_owner(t.owner)?;
                let pos = r
                    .entities
                    .public_at(id)
                    .ok_or(Status::NOT_OWNED)?
                    .chunk_position();
                if values.is_empty() {
                    r.entities.persistent_data_mut().remove(&id);
                } else {
                    r.entities.persistent_data_mut().insert(id, values);
                }
                r.dirty.mark_entities(pos);
            }
            abi::DATA_CHUNK => {
                let (r, pos) = self.data_cell(t)?;
                let root = r
                    .chunks
                    .preserved_fields_mut(pos.chunk())
                    .ok_or(Status::NOT_OWNED)?;
                write_root(root, "ChunkBukkitValues", values);
                r.dirty.mark(pos.chunk());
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
                write_root(root, "PublicBukkitValues", values);
                if !r.chunks.set_preserved_block_entity(pos, tag) {
                    return Err(Status::NOT_FOUND);
                }
                r.dirty.mark(pos.chunk());
            }
            _ => return Err(Status::INVALID),
        }
        Ok(())
    }
}
