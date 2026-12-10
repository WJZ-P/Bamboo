//! 珍珠在自己的模拟刻续票。主控只为即将到期且尚未交回的岛代续。
//! Pearls renew on simulation ticks. The master covers tickets about to expire on away islands.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mc_bamboo_blocks::entity::thrown_egg::PearlEvent;
use mc_bamboo_core::{ChunkPos, DimId, PerDim};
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
    registered: BTreeMap<i32, RegisteredPearl>,
    deadlines: BTreeSet<(u64, i32)>,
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
