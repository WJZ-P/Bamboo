use super::*;
use mc_bamboo_blocks::entity::{Entity, EntityPublic, hooks::Subject};
use mc_bamboo_core::Vec3;

pub(super) fn valid_position(
    r: &Region,
    location: abi::Location,
    whole: bool,
) -> Result<Vec3, Status> {
    let p = Vec3::new(location.x, location.y, location.z);
    if !(-30_000_000.0..30_000_000.0).contains(&p.x)
        || !(-30_000_000.0..30_000_000.0).contains(&p.z)
        || !(-20_000_000.0..20_000_000.0).contains(&p.y)
    {
        return Err(Status::INVALID);
    }
    let pos = BlockPos::containing(p);
    if location.dimension != r.dim.index() as u64
        || !whole && !owns(r, pos)
        || !r.chunks.is_loaded(pos.chunk())
    {
        return Err(Status::NOT_OWNED);
    }
    Ok(p)
}
fn owns(r: &Region, pos: BlockPos) -> bool {
    r.plugins
        .as_ref()
        .and_then(|local| local.owner.as_ref())
        .is_none_or(|owner| owner.owns(pos))
}
fn owned(r: &Region, id: i32) -> Result<&EntityPublic, Status> {
    r.entities
        .public_at(id)
        .filter(|p| !p.removed && owns(r, BlockPos::containing(p.position)))
        .ok_or(Status::NOT_OWNED)
}
impl Call<'_, '_> {
    pub(super) fn region(&mut self) -> Result<&mut Region, Status> {
        match &mut self.access {
            Access::Island(r) => Ok(r),
            Access::World(world) => Ok(world.here_mut()),
            Access::Global(_) => Err(Status::NOT_OWNED),
            _ => Err(Status::UNAVAILABLE),
        }
    }
    pub(super) fn entity_owner(&mut self, entity: Handle) -> Result<(&mut Region, i32), Status> {
        let id = player_id(entity).ok_or(Status::NOT_OWNED)?.0;
        match &mut self.access {
            Access::World(world) => {
                let region = world.holder_mut(crate::command::select::Target::World(id));
                region
                    .entities
                    .public_at(id)
                    .filter(|p| !p.removed)
                    .ok_or(Status::NOT_OWNED)?;
                Ok((region, id))
            }
            Access::Island(region) => {
                owned(region, id)?;
                Ok((region, id))
            }
            Access::Global(_) => Err(Status::NOT_OWNED),
            _ => Err(Status::UNAVAILABLE),
        }
    }
    pub(super) fn entity_snapshot(&mut self, entity: Handle) -> Result<Entity, Status> {
        let (r, id) = self.entity_owner(entity)?;
        r.entities.get(id).ok_or(Status::NOT_OWNED)
    }
    pub(super) fn mutate_entity<T>(
        &mut self,
        entity: Handle,
        change: impl FnOnce(&mut Entity) -> Result<T, Status>,
    ) -> Result<T, Status> {
        let (r, uid) = self.entity_owner(entity)?;
        let chunk = owned(r, uid)?.chunk_position();
        let value = r
            .entities
            .with_mut(uid, change)
            .ok_or(Status::NOT_OWNED)??;
        r.dirty.mark_entities(chunk);
        Ok(value)
    }
    pub(super) fn subject_by_handle(
        &mut self,
        entity: Handle,
    ) -> Result<abi::EntitySubject, Status> {
        if let Access::Entity(s) = self.access {
            return (s.entity == entity).then_some(s).ok_or(Status::UNAVAILABLE);
        }
        let (r, id) = self.entity_owner(entity)?;
        Ok(entity_events::subject(
            r.dim,
            Subject::published(r.entities.public_at(id).ok_or(Status::NOT_OWNED)?),
        ))
    }
}
pub(super) fn block_world<T>(r: &mut Region, work: impl FnOnce(&mut BlockWorld<'_>) -> T) -> T {
    let (mut level, ticks) = r.block_level();
    let mut world = BlockWorld::new(&mut level, ticks);
    let value = work(&mut world);
    let effects = world.into_effects();
    crate::interaction::send_effects(r, None, &effects);
    value
}
