//! 珍珠在自己的模拟刻续票。主控只为即将到期且尚未交回的岛代续。
//! Pearls renew on simulation ticks. The master covers tickets about to expire on away islands.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mc_bamboo_blocks::entity::thrown_egg::{PearlEvent, PearlLanding};
use mc_bamboo_blocks::entity::{EntityRow, KindState};
use mc_bamboo_core::{ChunkPos, DimId, PerDim};
use mc_bamboo_nbt::Tag;
use mc_bamboo_world::{
    director::{RegionId, TicketOp},
    ticket::TicketType,
};

use super::World;
use crate::{inbound::PlayerId, island::dim_of, links::FanOut};

#[derive(Clone, Copy)]
struct RegisteredPearl {
    owner: PlayerId,
    dim: DimId,
    chunk: ChunkPos,
    due: Option<u64>,
    island: RegionId,
}

#[derive(Default)]
pub(super) struct PearlTickets {
    loads: Vec<(PlayerId, DimId, EntityRow)>,
    dead_owner_pearls: BTreeMap<i32, PlayerId>,
    end_returns: BTreeMap<i32, ([u8; 16], RegionId)>,
    hits: Vec<(PlayerId, DimId, PearlLanding)>,
    registered: BTreeMap<i32, RegisteredPearl>,
    deadlines: BTreeSet<(u64, i32)>,
}

#[cfg(test)]
impl PearlTickets {
    pub(super) fn location(&self, uid: i32) -> Option<(DimId, ChunkPos)> {
        self.registered.get(&uid).map(|p| (p.dim, p.chunk))
    }
}

fn ticket(chunk: ChunkPos) -> TicketOp {
    TicketOp::WithRadius {
        ty: TicketType::EnderPearl,
        pos: chunk,
        radius: 2,
        add: true,
    }
}

impl World {
    pub(super) fn collect_pearl_events(&mut self) {
        let mut events = Vec::new();
        for island in self.islands.parked_mut() {
            for event in island.region.entities.pearl_events.drain(..) {
                events.push((island.id, event));
            }
        }
        let mut ops = PerDim::<Vec<TicketOp>>::default();
        for (island, event) in events {
            let dim = dim_of(island);
            match event {
                PearlEvent::OwnerDied { uid, owner } => {
                    if let Some(id) = self
                        .master
                        .global
                        .player_with_uuid(uuid::Uuid::from_bytes(owner))
                    {
                        self.master.pearl_tickets.dead_owner_pearls.insert(uid, id);
                    }
                }
                PearlEvent::PortalTicket(chunk) => ops[dim].push(TicketOp::WithRadius {
                    ty: TicketType::Portal,
                    pos: chunk,
                    radius: 3,
                    add: true,
                }),
                PearlEvent::EndReturn { uid, owner } => {
                    self.master
                        .pearl_tickets
                        .end_returns
                        .insert(uid, (owner, island));
                }
                PearlEvent::Impact { owner, landing } => {
                    if let Some(id) = self
                        .master
                        .global
                        .player_with_uuid(uuid::Uuid::from_bytes(owner))
                    {
                        self.master.pearl_tickets.hits.push((id, dim, landing));
                    }
                }
                PearlEvent::Remove(uid) => {
                    if self
                        .master
                        .pearl_tickets
                        .registered
                        .get(&uid)
                        .is_some_and(|entry| entry.dim == dim)
                    {
                        self.forget_pearl(uid);
                    }
                }
                PearlEvent::Register { uid, owner, chunk }
                | PearlEvent::Ticket { uid, owner, chunk } => {
                    let Some(owner) = self
                        .master
                        .global
                        .player_with_uuid(uuid::Uuid::from_bytes(owner))
                    else {
                        continue;
                    };
                    let refresh = matches!(event, PearlEvent::Ticket { .. })
                        || self
                            .islands
                            .get(island)
                            .is_some_and(|i| !i.region.chunks.is_loaded(chunk));
                    self.record_pearl(
                        uid,
                        RegisteredPearl {
                            owner,
                            dim,
                            chunk,
                            island,
                            due: None,
                        },
                        refresh,
                    );
                    if refresh {
                        ops[dim].push(ticket(chunk));
                    }
                }
            }
        }
        self.place_pearl_tickets(ops);
        for (uid, owner) in std::mem::take(&mut self.master.pearl_tickets.dead_owner_pearls) {
            let Some(p) = self
                .master
                .pearl_tickets
                .registered
                .get(&uid)
                .filter(|p| p.owner == owner)
            else {
                continue;
            };
            let holder = self
                .master
                .host
                .get_mut(p.dim)
                .and_then(|h| h.island_of(p.chunk))
                .unwrap_or(p.island);
            if self.islands.contains(holder) && !self.islands.is_parked(holder) {
                self.master
                    .pearl_tickets
                    .dead_owner_pearls
                    .insert(uid, owner);
            } else {
                self.remove_registered_pearl(uid, true);
            }
        }
    }

    fn record_pearl(&mut self, uid: i32, mut entry: RegisteredPearl, refresh: bool) {
        let tickets = &mut self.master.pearl_tickets;
        let old = tickets.registered.get(&uid).copied();
        if let Some(due) = old.and_then(|e| e.due) {
            tickets.deadlines.remove(&(due, uid));
        }
        if refresh {
            let due = self.master.director_tick + 38;
            tickets.deadlines.insert((due, uid));
            entry.due = Some(due);
        } else if let Some(old) = old
            && old.dim == entry.dim
            && old.chunk == entry.chunk
        {
            entry.due = old.due;
            if let Some(due) = old.due {
                tickets.deadlines.insert((due, uid));
            }
        }
        tickets.registered.insert(uid, entry);
        if old.is_none_or(|old| old.owner != entry.owner) {
            if let Some(old) = old {
                self.pearl_membership(old.owner, uid, false);
            }
            self.pearl_membership(entry.owner, uid, true);
        }
    }

    fn forget_pearl(&mut self, uid: i32) {
        if let Some(entry) = self.master.pearl_tickets.registered.remove(&uid) {
            if let Some(due) = entry.due {
                self.master.pearl_tickets.deadlines.remove(&(due, uid));
            }
            self.pearl_membership(entry.owner, uid, false);
        }
    }

    fn pearl_membership(&mut self, owner: PlayerId, uid: i32, add: bool) {
        let update = move |region: &mut crate::region::Region| {
            if let Some(player) = region.players.get_mut(&owner) {
                if add {
                    player.ender_pearls.insert(uid);
                } else {
                    player.ender_pearls.remove(&uid);
                }
            }
        };
        if let Some(island) = self.islands.island_of_player(owner) {
            if let Some(parked) = self.islands.get_mut(island) {
                update(&mut parked.region);
            } else {
                self.post_fan_out(&[island], vec![FanOut::Run(Arc::new(update))]);
            }
        } else if let Some(region) = self.master.dim_transits.credits.region_mut(owner) {
            update(region);
        }
    }

    pub(super) fn renew_away_pearl_tickets(&mut self) {
        let now = self.master.director_tick;
        let mut ops = PerDim::<Vec<TicketOp>>::default();
        while let Some(&(due, uid)) = self.master.pearl_tickets.deadlines.first() {
            if due > now {
                break;
            }
            self.master.pearl_tickets.deadlines.pop_first();
            let Some(entry) = self.master.pearl_tickets.registered.get_mut(&uid) else {
                continue;
            };
            entry.due = None;
            let Some(host) = self.master.host.get_mut(entry.dim) else {
                continue;
            };
            let island = host.island_of(entry.chunk).unwrap_or(entry.island);
            let left = host
                .director()
                .tickets()
                .tickets_at(entry.chunk)
                .into_iter()
                .find(|t| t.ty == TicketType::EnderPearl)
                .map(|t| t.ticks_left);
            let next = if left.is_some_and(|left| left > 2) {
                now + (left.unwrap_or_default() - 2) as u64
            } else if self.islands.contains(island) && !self.islands.is_parked(island) {
                ops[entry.dim].push(ticket(entry.chunk));
                now + 38
            } else if left.is_some_and(|left| left >= 0) {
                now + 1
            } else {
                continue;
            };
            entry.due = Some(next);
            self.master.pearl_tickets.deadlines.insert((next, uid));
        }
        self.place_pearl_tickets(ops);
    }

    fn place_pearl_tickets(&mut self, mut ops: PerDim<Vec<TicketOp>>) {
        for dim in DimId::ALL {
            let requests = std::mem::take(&mut ops[dim]);
            if requests.is_empty() {
                continue;
            }
            #[cfg(test)]
            let dim = if crate::dimension_change::broken(
                crate::dimension_change::TransitBreak::OverworldPearlTickets,
            ) {
                DimId::Overworld
            } else {
                dim
            };
            self.apply_ticket_ops_in(dim, requests);
        }
    }
}

impl World {
    pub(super) fn check_pearl_end_returns(&mut self) {
        for (uid, (uuid, source)) in std::mem::take(&mut self.master.pearl_tickets.end_returns) {
            if let Some(owner) = self
                .master
                .global
                .player_with_uuid(uuid::Uuid::from_bytes(uuid))
                && let Some(island) = self.islands.island_of_player(owner)
            {
                let Some(parked) = self.islands.get(island) else {
                    self.master
                        .pearl_tickets
                        .end_returns
                        .insert(uid, (uuid, source));
                    continue;
                };
                if !parked.region.players[&owner].carried_save.seen_credits() {
                    continue;
                }
            }
            let island = self
                .islands
                .parked()
                .find(|i| i.region.dim == DimId::End && i.region.entities.public_at(uid).is_some())
                .map(|i| i.id);
            if let Some(island) = island {
                let region = &mut self
                    .islands
                    .get_mut(island)
                    .expect("珍珠所在岛已交回")
                    .region;
                if !crate::end_portal::carries_player_without_credits(region, uid) {
                    crate::dimension_change::send_entity(
                        region,
                        uid,
                        DimId::Overworld,
                        crate::dimension_change::TransitTarget::EndReturn,
                    );
                }
            } else if self.islands.contains(source) && !self.islands.is_parked(source) {
                self.master
                    .pearl_tickets
                    .end_returns
                    .insert(uid, (uuid, source));
            }
        }
    }

    pub(super) fn land_pearl_hits(&mut self) {
        let mut waiting = Vec::new();
        for (owner, dim, landing) in std::mem::take(&mut self.master.pearl_tickets.hits) {
            if !self.land_pearl_hit(owner, dim, landing) {
                waiting.push((owner, dim, landing));
            }
        }
        self.master.pearl_tickets.hits = waiting;
    }

    fn land_pearl_hit(&mut self, id: PlayerId, dim: DimId, hit: PearlLanding) -> bool {
        use crate::dimension_change::DimensionTransition;
        use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource};
        let Some(from) = self.islands.island_of_player(id) else {
            return true;
        };
        if !self.islands.acks_handed_back(from) {
            return false;
        }
        let region = &self.islands.get(from).expect("岛已交回").region;
        let player = &region.players[&id];
        if !region.links.is_open(id)
            || player.dead
            || player.health.health <= 0.0
            || player.sleep.is_some()
        {
            return true;
        }
        let (old, yaw, pitch) = (player.position(), player.yaw, player.pitch);
        let chunk = ChunkPos::containing(hit.position.x, hit.position.z);
        let old_chunk = ChunkPos::containing(old.x, old.z);
        if self.usable_island_for(dim, chunk).is_none()
            || (hit.endermite && self.usable_island_for(dim, old_chunk).is_none())
        {
            return false;
        }
        let cooldown = hit
            .portal_cooldown
            .then(|| mc_bamboo_blocks::portal_travel::DelayKind::Player.dimension_changing_delay());
        if dim_of(from) == dim {
            let region = &mut self.islands.get_mut(from).expect("岛已交回").region;
            if let Some(cd) = cooldown
                && let Some(player) = region.players.get_mut(&id)
            {
                player.portal.cooldown = cd;
            }
            crate::ender_pearl::teleport(region, id.0, hit.position);
        } else {
            let transition = DimensionTransition::ender_pearl(hit.position, cooldown);
            if matches!(
                self.move_player_to(from, id, dim, transition),
                super::transits::Landing::Wait
            ) {
                return false;
            }
        }
        let Some(island) = self
            .islands
            .island_of_player(id)
            .filter(|i| dim_of(*i) == dim)
        else {
            return true;
        };
        if hit.endermite
            && let Some(target) = self.usable_island_for(dim, old_chunk)
        {
            let region = &mut self
                .islands
                .ensure(target, crate::island_partition::SectionPos::of(old_chunk))
                .region;
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            mc_bamboo_blocks::entity::thrown_egg::spawn_endermite(&mut world, old, yaw, pitch);
            let effects = world.into_effects();
            crate::interaction::send_effects(region, None, &effects);
        }
        let region = &mut self.islands.get_mut(island).expect("玩家已到达").region;
        if let Some(player) = region.players.get_mut(&id) {
            player.motion.fall_distance = 0.0;
            player.carried_save.reset_impulse_context();
        }
        crate::player_hurt::hurt_player(
            region,
            id,
            DamageSource::environment(DamageKind::EnderPearl),
            5.0,
            &mut None,
        );
        let source = self
            .islands
            .island_of_chunk_in(dim, chunk)
            .unwrap_or(island);
        let seed = self
            .islands
            .get(source)
            .expect("珍珠所在岛已交回")
            .region
            .sound_seed_generator
            .source()
            .next_long();
        let sound = mc_bamboo_protocol::packet::play::Sound {
            sound: i32::from(mc_bamboo_data::sounds::sound_event(
                "minecraft:entity.player.teleport",
            )),
            inline: None,
            source: mc_bamboo_data::sounds::PLAYERS,
            x: hit.position.x,
            y: hit.position.y,
            z: hit.position.z,
            volume: 1.0,
            pitch: 1.0,
            seed,
        };
        for island in self.islands.parked_mut().filter(|i| i.region.dim == dim) {
            crate::interaction::send_sound(&mut island.region, None, &sound);
        }
        let away: Vec<_> = self
            .islands
            .away_ids()
            .into_iter()
            .filter(|&i| dim_of(i) == dim)
            .collect();
        if !away.is_empty() {
            self.post_fan_out(
                &away,
                vec![FanOut::Run(Arc::new(move |region| {
                    crate::interaction::send_sound(region, None, &sound)
                }))],
            );
        }
        true
    }
}

impl PearlTickets {
    pub(super) fn queue_loads(&mut self, id: PlayerId, tags: &[Tag]) {
        self.loads.extend(
            tags.iter()
                .filter_map(crate::ender_pearl::read_tag)
                .map(|(dim, row)| (id, dim, row)),
        );
    }
}

impl World {
    pub(super) fn restore_saved_pearls(&mut self) {
        let mut ops = PerDim::<Vec<TicketOp>>::default();
        for (session, dim, row) in std::mem::take(&mut self.master.pearl_tickets.loads) {
            if !self.ensure_host(dim) {
                continue;
            }
            let chunk = row.public.chunk_position();
            let Some(island) = self.usable_island_for(dim, chunk) else {
                self.master.pearl_tickets.loads.push((session, dim, row));
                continue;
            };
            let owner = match &row.state.kind {
                KindState::Egg(egg) => egg.owner_uuid.and_then(|uuid| {
                    self.master
                        .global
                        .player_with_uuid(uuid::Uuid::from_bytes(uuid))
                }),
                _ => continue,
            };
            let region = &mut self
                .islands
                .ensure(island, crate::island_partition::SectionPos::of(chunk))
                .region;
            if crate::ender_pearl::restore(region, row, owner).is_some() {
                ops[dim].push(ticket(chunk));
            }
        }
        self.place_pearl_tickets(ops);
    }

    pub(super) fn owned_pearls_ready(&mut self, owner: PlayerId) -> bool {
        self.master
            .pearl_tickets
            .registered
            .values()
            .filter(|p| p.owner == owner)
            .all(|p| {
                let holder = self
                    .master
                    .host
                    .get_mut(p.dim)
                    .and_then(|h| h.island_of(p.chunk))
                    .unwrap_or(p.island);
                !self.islands.contains(holder) || self.islands.is_parked(holder)
            })
    }

    pub(super) fn snapshot_owned_pearls(&mut self, owner: PlayerId) {
        let local = self.islands.island_of_player(owner);
        let mut tags = Vec::new();
        for (&uid, entry) in &self.master.pearl_tickets.registered {
            if entry.owner != owner {
                continue;
            }
            let live = self.islands.parked().find_map(|island| {
                let row = island.region.entities.get(uid)?;
                // 本岛的登记由 refresh_snapshot 一次写入。 / Local registrations are written together below.
                if Some(island.id) == local
                    && island
                        .region
                        .players
                        .get(&owner)
                        .is_some_and(|p| p.ender_pearls.contains(&uid))
                {
                    return Some(None);
                }
                Some(crate::ender_pearl::save_tag(
                    island.region.dim,
                    &row.split(),
                ))
            });
            let tag = live.unwrap_or_else(|| {
                self.islands
                    .parked()
                    .flat_map(|i| {
                        i.region
                            .dimension_departures
                            .iter()
                            .map(move |d| (i.region.dim, &d.rows))
                    })
                    .chain(
                        self.master
                            .dim_transits
                            .departures
                            .iter()
                            .map(|d| (dim_of(d.from), &d.rows)),
                    )
                    .find_map(|(dim, rows)| {
                        rows.iter()
                            .find(|r| r.public.uid == uid)
                            .and_then(|row| crate::ender_pearl::save_tag(dim, row))
                    })
            });
            tags.extend(tag);
        }
        tags.extend(
            self.master
                .pearl_tickets
                .loads
                .iter()
                .filter(|(id, _, _)| *id == owner)
                .filter_map(|(_, dim, row)| crate::ender_pearl::save_tag(*dim, row)),
        );
        let region = if let Some(island) = local {
            self.islands.get_mut(island).map(|i| &mut i.region)
        } else {
            self.master.dim_transits.credits.region_mut(owner)
        };
        if let Some(region) = region {
            crate::ender_pearl::refresh_snapshot(region, owner, tags);
        }
    }

    pub(super) fn unload_owned_pearls(&mut self, owner: PlayerId) {
        let ids: Vec<_> = self
            .master
            .pearl_tickets
            .registered
            .iter()
            .filter_map(|(&uid, p)| (p.owner == owner).then_some(uid))
            .collect();
        for uid in ids {
            self.remove_registered_pearl(uid, false);
        }
        self.master
            .pearl_tickets
            .loads
            .retain(|(id, _, _)| *id != owner);
        self.master
            .pearl_tickets
            .hits
            .retain(|(id, _, _)| *id != owner);
    }

    fn remove_registered_pearl(&mut self, uid: i32, destroyed: bool) {
        for island in self.islands.parked_mut() {
            if let Some(chunk) = island
                .region
                .entities
                .public_at(uid)
                .map(|p| p.chunk_position())
            {
                if destroyed {
                    island.region.entities.remove(uid);
                } else {
                    island.region.entities.unload(uid);
                }
                island.region.dirty.mark_entities(chunk);
            }
            for d in &mut island.region.dimension_departures {
                remove_traveling_pearl(uid, &mut d.rows, &mut d.players);
            }
            island
                .region
                .dimension_departures
                .retain(|d| !d.rows.is_empty());
        }
        for d in &mut self.master.dim_transits.departures {
            remove_traveling_pearl(uid, &mut d.rows, &mut d.players);
        }
        self.master
            .dim_transits
            .departures
            .retain(|d| !d.rows.is_empty());
        self.master.pearl_tickets.end_returns.remove(&uid);
        self.forget_pearl(uid);
    }
}

fn remove_traveling_pearl(uid: i32, rows: &mut Vec<EntityRow>, riders: &mut Vec<(PlayerId, i32)>) {
    let Some(index) = rows.iter().position(|row| row.public.uid == uid) else {
        return;
    };
    rows.remove(index);
    riders.retain(|&(_, vehicle)| vehicle != uid);
    for row in rows {
        row.public.passengers.remove_uid(uid);
        if row.public.vehicle == Some(uid) {
            row.public.vehicle = None;
        }
    }
}
