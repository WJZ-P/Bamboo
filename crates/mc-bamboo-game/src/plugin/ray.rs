//! Bounded reads of the current island's collision shapes and spatial indices.
use super::*;
use crate::command::looking_at;
use mc_bamboo_blocks::{
    CollisionContext,
    entity::{arrow::clip_entity, hooks::Subject},
    world::traverse_blocks,
};
use mc_bamboo_core::{Aabb, Vec3};
use mc_bamboo_protocol::packet::play::GameMode;

pub(super) fn point(p: abi::Location) -> Result<Vec3, Status> {
    if !(-30_000_000.0..30_000_001.0).contains(&p.x)
        || !(-30_000_000.0..30_000_001.0).contains(&p.z)
        || !(-2048.0..2048.0).contains(&p.y)
    {
        return Err(fail!(INVALID, "a ray point is outside the world"));
    }
    Ok(Vec3::new(p.x, p.y, p.z))
}

impl Call<'_, '_> {
    pub(super) fn trace_entity(
        &mut self,
        start: abi::Location,
        end: abi::Location,
        exclude: Handle,
    ) -> Result<abi::EntityHit, Status> {
        let from = point(start)?;
        let to = point(end)?;
        if from == to
            || start.dimension != end.dimension
            || (exclude != 0 && player_id(exclude).is_none())
        {
            return Err(Status::INVALID);
        }
        if from.distance_to_sqr(to) > 64. * 64. {
            return Err(Status::REFUSED);
        }
        let whole = matches!(self.access, Access::World(_));
        let region: &Region = self.dimension_region(start.dimension)?;
        let scene = looking_at::Scene::from(region);
        let mut sections = Vec::new();
        let mut wall = None;
        // Validate the complete traversal even when an earlier cell blocks visibility.
        let denied = traverse_blocks(from, to, |p| {
            let section = (p.x >> 4, p.y >> 4, p.z >> 4);
            if sections.last() != Some(&section) {
                if !world_api::owns_chunk(region, p.chunk(), whole) {
                    return Some(Status::NOT_OWNED);
                }
                sections.push(section);
            }
            if wall.is_none() {
                wall = looking_at::clip_at(&scene, from, to, p, CollisionContext::Empty)
                    .map(|hit| from.distance_to_sqr(hit.location));
            }
            None
        });
        if let Some(error) = denied {
            return Err(error);
        }
        let mut best = abi::EntityHit::default();
        let mut nearest = wall.unwrap_or(f64::INFINITY);
        let mut consider = |bounds: Aabb, subject: Subject, allowed: bool| -> Result<(), Status> {
            let id = handle(PlayerId(subject.uid));
            if id == 0 || id == exclude {
                return Ok(());
            }
            // Same open-segment entry rule as the game's looking-at predicate.
            if let Some(hit) = clip_entity(bounds, from, to) {
                if !allowed
                    || !world_api::owns_chunk(
                        region,
                        BlockPos::containing(subject.position).chunk(),
                        whole,
                    )
                {
                    return Err(Status::NOT_OWNED);
                }
                let distance = from.distance_to_sqr(hit);
                // The block wins ties. Entity order does not depend on grid insertion order.
                if distance < nearest || (distance == nearest && id < best.subject.entity) {
                    nearest = distance;
                    best = abi::EntityHit {
                        subject: entity_events::subject(region.dim, subject),
                        point: abi::Location {
                            dimension: start.dimension,
                            x: hit.x,
                            y: hit.y,
                            z: hit.z,
                        },
                        distance: distance.sqrt(),
                    };
                }
            }
            Ok(())
        };

        // Charge raw slots before filtering. An oversized row can occupy multiple sections.
        let mut remaining = 4096usize;
        for section in sections {
            if let Some(slots) = region.entities.grid_section(section) {
                remaining = remaining.checked_sub(slots.len()).ok_or(Status::REFUSED)?;
                for &slot in slots {
                    if let Some(row) = region.entities.row_at(slot)
                        && !row.public.removed
                    {
                        consider(
                            row.public.bounding_box(),
                            Subject::published(&row.public),
                            true,
                        )?;
                    }
                }
            }
        }
        let radius = (to.x - from.x).abs().max((to.z - from.z).abs()) * 0.5 + 1.;
        let owner = region.plugins.as_ref().and_then(|p| p.owner.as_ref());
        for id in region
            .player_grid
            .near((to.x + from.x) * 0.5, (to.z + from.z) * 0.5, radius)
        {
            remaining = remaining.checked_sub(1).ok_or(Status::REFUSED)?;
            let Some(p) = region.players.get(&id) else {
                continue;
            };
            if p.dead
                || p.health.is_dead_or_dying()
                || !region.links.is_open(id)
                || p.game_mode == GameMode::Spectator
            {
                continue;
            }
            consider(
                p.bounding_box(),
                Subject {
                    uid: id.0,
                    uuid: *p.uuid.as_bytes(),
                    kind: mc_bamboo_data::registries::entity_type::PLAYER,
                    position: p.position(),
                },
                whole || owner.is_none_or(|o| o.players.contains(&id)),
            )?;
        }
        Ok(best)
    }
}
