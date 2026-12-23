//! 珍珠在自己的模拟刻续票。主控只为即将到期且尚未交回的岛代续。
//! Pearls renew on simulation ticks. The master covers tickets about to expire on away islands.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mc_bamboo_blocks::entity::thrown_egg::{PearlEvent, PearlLanding};
use mc_bamboo_blocks::entity::{EntityRow, KindState};
use mc_bamboo_core::{ChunkPos, DimId, PerDim, Vec3};
use mc_bamboo_nbt::Tag;
use mc_bamboo_world::{
    director::{RegionId, TicketOp},
    ticket::TicketType,
};

use super::World;
use crate::{ender_pearl::SavedPearl, inbound::PlayerId, island::dim_of, links::FanOut};

#[derive(Clone, Copy)]
struct RegisteredPearl {
    owner: PlayerId,
    dim: DimId,
    chunk: ChunkPos,
    due: Option<u64>,
    island: Option<RegionId>,
}

impl RegisteredPearl {
    fn away(self, hosts: &mut crate::hosts::Hosts, islands: &crate::island::Islands) -> bool {
        self.island.is_some_and(|last| {
            let holder = hosts
                .get_mut(self.dim)
                .and_then(|h| h.island_of(self.chunk))
                .unwrap_or(last);
            islands.contains(holder) && !islands.is_parked(holder)
        })
    }
}

/// 等待区块的行保持存档顺序，仅有附加数据的珍珠另占表项。
/// Keep pending rows in save order with separate entries only for annotated pearls.
#[derive(Default)]
struct PendingPearls {
    rows: Vec<(PlayerId, DimId, EntityRow)>,
    data: BTreeMap<usize, Vec<(String, Tag)>>,
}

impl PendingPearls {
    fn push(&mut self, id: PlayerId, pearl: SavedPearl) {
        if let Some(data) = pearl.data {
            self.data.insert(self.rows.len(), data);
        }
        self.rows.push((id, pearl.dim, pearl.row));
    }

    fn into_rows(mut self) -> impl Iterator<Item = (PlayerId, SavedPearl)> {
        self.rows
            .into_iter()
            .enumerate()
            .map(move |(i, (id, dim, row))| {
                (
                    id,
                    SavedPearl {
                        dim,
                        row,
                        data: self.data.remove(&i),
                    },
                )
            })
    }

    fn remove_owner(&mut self, owner: PlayerId) {
        if self.data.is_empty() {
            self.rows.retain(|(id, _, _)| *id != owner);
            return;
        }
        for (id, pearl) in std::mem::take(self).into_rows() {
            if id != owner {
                self.push(id, pearl);
            }
        }
    }
}

/// 主控保存的在线玩家珍珠登记与待交付事件。 / Online pearl registrations and pending deliveries.
#[derive(Default)]
pub(super) struct PearlTickets {
    loads: PendingPearls,
    dead_owner_pearls: BTreeMap<i32, PlayerId>,
    end_returns: BTreeMap<i32, ([u8; 16], RegionId)>,
    hits: Vec<(PlayerId, DimId, PearlLanding)>,
    entity_hits: Vec<([u8; 16], DimId, Vec3)>,
    registered: BTreeMap<i32, RegisteredPearl>,
    deadlines: BTreeSet<(u64, i32)>,
}

#[cfg(test)]
impl PearlTickets {
    /// 测试读取主控最后一次确认的落点。 / Last reported position for tests.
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

/// 主人和落点都在本岛时，命中应先于连接刻。跨岛和跨维度的请求仍由主控落地。
/// Land local hits before the connection tick. The master still routes remote and cross-dimension hits.
pub(super) fn land_local_hits(region: &mut crate::region::Region) {
    if region.entities.pearl_events.is_empty() || region.players.is_empty() {
        return;
    }
    let mut events = std::mem::take(&mut region.entities.pearl_events);
    events.retain_mut(|event| {
        let PearlEvent::Impact { owner, landing } = *event else {
            return true;
        };
        let Some(player) = region
            .players
            .values()
            .find(|p| p.uuid.as_bytes() == &owner)
        else {
            return true;
        };
        let id = player.id;
        let old = player.position();
        let (yaw, pitch) = (player.yaw, player.pitch);
        let chunk = ChunkPos::containing(landing.position.x, landing.position.z);
        if !region.chunks.is_loaded(chunk)
            || (landing.endermite && !region.chunks.is_loaded(ChunkPos::containing(old.x, old.z)))
        {
            return true;
        }
        if !region.links.is_open(id)
            || player.dead
            || player.health.health <= 0.0
            || player.sleep.is_some()
            || crate::plugin::refuses_teleport(
                region,
                id,
                region.dim,
                landing.position,
                mc_bamboo_plugin::abi::TELEPORT_BY_ENDER_PEARL,
            )
        {
            return false;
        }
        if landing.portal_cooldown
            && let Some(player) = region.players.get_mut(&id)
        {
            player.portal.cooldown =
                mc_bamboo_blocks::portal_travel::DelayKind::Player.dimension_changing_delay();
        }
        crate::ender_pearl::teleport(region, id.0, landing.position);
        if landing.endermite {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            mc_bamboo_blocks::entity::thrown_egg::spawn_endermite(&mut world, old, yaw, pitch);
            let effects = world.into_effects();
            crate::interaction::send_effects(region, None, &effects);
        }
        hurt_after_landing(region, id);
        *event = PearlEvent::Landed {
            owner: id.0,
            position: landing.position,
        };
        true
    });
    events.append(&mut region.entities.pearl_events);
    region.entities.pearl_events = events;
}

fn hurt_after_landing(region: &mut crate::region::Region, id: PlayerId) {
    use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource};
    if let Some(player) = region.players.get_mut(&id) {
        player.motion.fall_distance = 0.0;
        player.carried_save.reset_impulse_context();
        player.motion.travel_active = true;
    }
    crate::player_hurt::hurt_player(
        region,
        id,
        DamageSource::environment(DamageKind::EnderPearl),
        5.0,
        &mut None,
    );
}

impl World {
    /// 接收已交回岛的珍珠事件。 / Drain pearl events from parked islands.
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
                PearlEvent::Landed { owner, position } => {
                    self.master.cancel_player_transit(
                        PlayerId(owner),
                        mc_bamboo_plugin::RetireReason::Replaced,
                    );
                    self.pearl_sound(dim, position, island);
                }
                PearlEvent::Impact { owner, landing } => {
                    if let Some(id) = self
                        .master
                        .global
                        .player_with_uuid(uuid::Uuid::from_bytes(owner))
                    {
                        self.master.pearl_tickets.hits.push((id, dim, landing));
                    } else {
                        self.master
                            .pearl_tickets
                            .entity_hits
                            .push((owner, dim, landing.position));
                    }
                }
                PearlEvent::Remove(uid) => {
                    if self
                        .master
                        .pearl_tickets
                        .registered
                        .get(&uid)
                        .is_some_and(|entry| entry.dim == dim || entry.island.is_none())
                    {
                        self.forget_pearl(uid);
                    }
                }
                PearlEvent::Register { uid, owner, chunk }
                | PearlEvent::Ticket { uid, owner, chunk } => {
                    let uuid = owner;
                    let Some(owner) = self
                        .master
                        .global
                        .player_with_uuid(uuid::Uuid::from_bytes(uuid))
                    else {
                        if matches!(event, PearlEvent::Register { .. }) {
                            self.forget_pearl(uid);
                        }
                        continue;
                    };
                    if matches!(event, PearlEvent::Register { .. })
                        && let Some(parked) = self.islands.get_mut(island)
                        && parked.region.entities.public_at(uid).is_some_and(|p|
                            matches!(&p.kind, mc_bamboo_blocks::entity::KindPublic::Egg(egg) if egg.owner != Some(owner.0)))
                    {
                        parked.region.entities.with_mut(uid, |entity| {
                            if let mc_bamboo_blocks::entity::EntityKind::Egg(egg) = &mut entity.kind && egg.owner_uuid == Some(uuid) {
                                egg.owner = Some(owner.0);
                            }
                        });
                    }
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
                            island: Some(island),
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
            if p.away(&mut self.master.host, &self.islands) {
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

    /// 注销已移除或在途丢失的珍珠。 / Forget a removed pearl or a lost departure.
    pub(super) fn forget_pearl(&mut self, uid: i32) {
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
                    player.ender_pearls.remove(uid);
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

    /// 迟归岛的珍珠票临近到期才代续。 / Renew expiring tickets whose islands are still away.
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
            let Some(last) = entry.island else { continue };
            let island = host.island_of(entry.chunk).unwrap_or(last);
            let Some(left) = host
                .director()
                .tickets()
                .tickets_at(entry.chunk)
                .into_iter()
                .find(|t| t.ty == TicketType::EnderPearl)
                .map(|t| t.ticks_left)
            else {
                continue;
            };
            let next = if left > 2 {
                now + (left - 2) as u64
            } else if self.islands.contains(island) && !self.islands.is_parked(island) {
                ops[entry.dim].push(ticket(entry.chunk));
                now + 38
            } else if left >= 0 {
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
    /// 在珍珠和主人岛都可读时裁定末地返回。 / Resolve End returns when the pearl and owner are accessible.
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

    /// 非玩家主人需要跨维时，赶在本刻收集离境实体之前把整棵骑乘树送出。
    /// Send a non-player owner's riding tree before collecting this tick's departures.
    pub(super) fn land_entity_pearl_hits(&mut self) {
        if self.master.pearl_tickets.entity_hits.is_empty() {
            return;
        }
        let mut hits = std::mem::take(&mut self.master.pearl_tickets.entity_hits);
        hits.retain(|&(owner, dim, pos)| !self.land_entity_pearl_hit(owner, dim, pos));
        self.master.pearl_tickets.entity_hits = hits;
    }

    fn land_entity_pearl_hit(&mut self, owner: [u8; 16], dim: DimId, pos: Vec3) -> bool {
        use crate::dimension_change::{DimensionTransition, TransitTarget};
        use mc_bamboo_blocks::entity::{
            KindPublic,
            mob::{MobType, fox},
        };

        let Some((from, uid)) = std::iter::once(dim)
            .chain(DimId::ALL.into_iter().filter(|&d| d != dim))
            .find_map(|d| {
                self.master
                    .entity_ids
                    .registered_uid(d, &owner)
                    .map(|uid| (d, uid))
            })
        else {
            return !self
                .master
                .dim_transits
                .departures
                .iter()
                .any(|trip| trip.rows.iter().any(|row| row.public.uuid == owner));
        };
        if uid < mc_bamboo_blocks::entity::FIRST_ENTITY_ID {
            return true;
        }
        let Some(source) = self
            .islands
            .parked()
            .find(|i| {
                i.region.dim == from
                    && i.region
                        .entities
                        .public_at(uid)
                        .is_some_and(|e| e.uuid == owner)
            })
            .map(|i| i.id)
        else {
            // UUID 仍登记着，主人所在的岛尚未交回，或正在移交区块。
            // The UUID is still claimed by an away island or a chunk in transit.
            return false;
        };
        if !self.islands.acks_handed_back(source) {
            return false;
        }
        let chunk = ChunkPos::containing(pos.x, pos.z);
        if self.usable_island_for(dim, chunk).is_none() {
            return false;
        }
        let region = &mut self
            .islands
            .get_mut(source)
            .expect("主人所在岛已交回")
            .region;
        let Some(entity) = region.entities.public_at(uid) else {
            return true;
        };
        let cross = from != dim;
        if entity.removed
            || match &entity.kind {
                KindPublic::Mob(mob) => {
                    mob.health <= 0.0
                        || mob.sleeping_pos.is_some()
                        || (mob.mob_type == MobType::Fox && mob.fox_flags & fox::FLAG_SLEEPING != 0)
                        || (cross
                            && (matches!(mob.mob_type, MobType::Wither | MobType::EnderDragon)
                                || mob.creaking.home_pos.is_some()))
                }
                KindPublic::FishingHook(_) => cross,
                _ => false,
            }
        {
            return true;
        }
        let on_ground = entity.on_ground;
        let (yaw, pitch) = crate::entity_tracking::entity_rotation(entity);
        if !cross
            && !crate::command::teleport_keeping_rotation(
                region,
                crate::command::select::Target::World(uid),
                pos,
                mc_bamboo_plugin::abi::TELEPORT_BY_OTHER,
            )
        {
            return true;
        }
        region.entities.with_mut(uid, |entity| {
            entity.fall_distance = 0.0;
            entity.on_ground = on_ground;
            if !cross {
                entity.teleport_preserving_motion(pos);
            }
            if let Some(mob) = entity.kind.mob_mut() {
                mob.impulse_grace_time = 0;
                mob.impulse_impact = None;
            }
        });
        if cross {
            crate::dimension_change::send_entity(
                region,
                uid,
                dim,
                TransitTarget::Exact(DimensionTransition::absolute(pos, yaw, pitch)),
            );
        }
        self.pearl_sound(dim, pos, source);
        true
    }

    /// 处理命中；主人或落点未交回时保留请求。 / Keep impacts pending while the owner or destination is away.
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
            if crate::plugin::refuses_teleport(
                region,
                id,
                dim,
                hit.position,
                mc_bamboo_plugin::abi::TELEPORT_BY_ENDER_PEARL,
            ) {
                return true;
            }
            if let Some(cd) = cooldown
                && let Some(player) = region.players.get_mut(&id)
            {
                player.portal.cooldown = cd;
            }
            crate::ender_pearl::teleport(region, id.0, hit.position);
        } else {
            let transition = DimensionTransition::ender_pearl(hit.position, cooldown);
            match self.move_player_to(from, id, dim, transition) {
                super::transits::Landing::Wait => return false,
                super::transits::Landing::Refused => return true,
                super::transits::Landing::Done => {}
            }
        }
        let Some(island) = self
            .islands
            .island_of_player(id)
            .filter(|i| dim_of(*i) == dim)
        else {
            return true;
        };
        self.master
            .cancel_player_transit(id, mc_bamboo_plugin::RetireReason::Replaced);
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
        hurt_after_landing(region, id);
        self.pearl_sound(dim, hit.position, island);
        true
    }

    fn pearl_sound(&mut self, dim: DimId, pos: Vec3, fallback: RegionId) {
        let chunk = ChunkPos::containing(pos.x, pos.z);
        let source = self
            .islands
            .island_of_chunk_in(dim, chunk)
            .unwrap_or(fallback);
        let seed = self
            .islands
            .get(source)
            .expect("珍珠或主人所在岛已交回")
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
            x: pos.x,
            y: pos.y,
            z: pos.z,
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
    }
}

impl PearlTickets {
    /// 实体已在主控的离境表中，不再为源岛代续。 / A pearl in transit no longer needs the source-island proxy.
    pub(super) fn depart(&mut self, uid: i32) {
        if let Some(p) = self.registered.get_mut(&uid) {
            p.island = None;
            if let Some(due) = p.due.take() {
                self.deadlines.remove(&(due, uid));
            }
        }
    }

    /// 解码待恢复的玩家珍珠。 / Decode player pearls awaiting restoration.
    pub(super) fn queue_loads(&mut self, id: PlayerId, tags: &[Tag]) {
        for pearl in tags.iter().filter_map(crate::ender_pearl::read_tag) {
            self.loads.push(id, pearl);
        }
    }
}

impl World {
    /// 在存档指定的维度生成珍珠并挂票。 / Spawn and ticket pearls in their saved dimensions.
    pub(super) fn restore_saved_pearls(&mut self) {
        let mut ops = PerDim::<Vec<TicketOp>>::default();
        for (session, pearl) in std::mem::take(&mut self.master.pearl_tickets.loads).into_rows() {
            let dim = pearl.dim;
            let row = &pearl.row;
            if !self.ensure_host(dim) {
                continue;
            }
            let chunk = row.public.chunk_position();
            let Some(island) = self.usable_island_for(dim, chunk) else {
                self.master.pearl_tickets.loads.push(session, pearl);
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
            if crate::ender_pearl::restore(region, pearl, owner).is_some() {
                ops[dim].push(ticket(chunk));
            }
        }
        self.place_pearl_tickets(ops);
    }

    /// 下线前等登记的珍珠所在岛交回。 / Wait for registered pearls before saving a departing player.
    pub(super) fn owned_pearls_ready(&mut self, owner: PlayerId) -> bool {
        self.master
            .pearl_tickets
            .registered
            .values()
            .filter(|p| p.owner == owner)
            .all(|p| !p.away(&mut self.master.host, &self.islands))
    }

    fn pearl_tag(&self, uid: i32) -> Option<Tag> {
        self.islands
            .parked()
            .find_map(|island| crate::ender_pearl::local_tag(&island.region, uid))
            .or_else(|| {
                self.islands
                    .parked()
                    .flat_map(|i| {
                        i.region
                            .dimension_departures
                            .iter()
                            .map(move |d| (i.region.dim, &d.rows, &d.persistent_data))
                    })
                    .chain(
                        self.master
                            .dim_transits
                            .departures
                            .iter()
                            .map(|d| (dim_of(d.from), &d.rows, &d.persistent_data)),
                    )
                    .find_map(|(dim, rows, data)| {
                        rows.iter()
                            .find(|r| r.public.uid == uid)
                            .and_then(|row| crate::ender_pearl::save_tag(dim, row, data.get(&uid)))
                    })
            })
    }

    /// 存盘和下线移除共用一份顺序。片尾玩家存完即离表，此后不能再查他的集合。
    /// Share the order between saving and unloading. The player in the credits
    /// is gone right after the save, so their set is no longer available then.
    pub(super) fn snapshot_owned_pearls(&mut self, owner: PlayerId) -> Vec<i32> {
        let registered = &self.master.pearl_tickets.registered;
        let local = self.islands.island_of_player(owner);
        let region = if let Some(island) = local {
            self.islands.get(island).map(|i| &i.region)
        } else {
            self.master
                .dim_transits
                .credits
                .region_mut(owner)
                .map(|r| &*r)
        };
        let player = region.and_then(|region| region.players.get(&owner));
        let mut ids = Vec::new();
        if let Some(p) = player {
            ids.extend(
                p.ender_pearls
                    .iter()
                    .filter(|uid| registered.get(uid).is_none_or(|r| r.owner == owner)),
            );
        }
        // 玩家在途时登记可能还未送达。保留这些珠子，避免漏存或泄漏。
        // Registrations can be in flight during transit. Keep those pearls too.
        for (&uid, entry) in registered {
            if entry.owner == owner && player.is_none_or(|p| !p.ender_pearls.contains(uid)) {
                ids.push(uid);
            }
        }
        let mut tags: Vec<_> = ids.iter().filter_map(|&uid| self.pearl_tag(uid)).collect();
        let pending = &self.master.pearl_tickets.loads;
        tags.extend(
            pending
                .rows
                .iter()
                .enumerate()
                .filter_map(|(i, (id, dim, row))| {
                    if *id != owner {
                        return None;
                    }
                    crate::ender_pearl::save_tag(*dim, row, pending.data.get(&i))
                }),
        );
        let region = if let Some(island) = local {
            self.islands.get_mut(island).map(|i| &mut i.region)
        } else {
            self.master.dim_transits.credits.region_mut(owner)
        };
        if let Some(player) = region.and_then(|region| region.players.get_mut(&owner)) {
            player.saved_ender_pearls = tags;
        }
        ids
    }

    /// 下线存盘后清理玩家的珍珠。 / Unload the player’s pearls after the logout save.
    pub(super) fn unload_owned_pearls(&mut self, owner: PlayerId, ids: Vec<i32>) {
        for uid in ids {
            self.remove_registered_pearl(uid, false);
        }
        self.master.pearl_tickets.loads.remove_owner(owner);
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
                crate::entity_tracking::remove_tracked(&mut island.region, uid);
                island.region.dirty.mark_entities(chunk);
            }
            for d in &mut island.region.dimension_departures {
                remove_traveling_pearl(uid, &mut d.rows, &mut d.players);
                d.persistent_data.remove(&uid);
            }
            island
                .region
                .dimension_departures
                .retain(|d| !d.rows.is_empty());
        }
        for d in &mut self.master.dim_transits.departures {
            remove_traveling_pearl(uid, &mut d.rows, &mut d.players);
            d.persistent_data.remove(&uid);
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

#[cfg(any(test, feature = "oracle-samples"))]
impl World {
    /// 在对拍的观察者场景执行正式的主控登记、跨岛存盘和卸载。
    /// Use the master's registration, snapshot and unloading paths in a viewer scene.
    pub(crate) fn logout_pearls_in_scene(region: &mut crate::region::Region, owner: PlayerId) {
        let (_, receiver) = crate::inbound::channel();
        let mut world = Self::new_infinite_flat_for_tests(
            super::WorldConfig {
                islands: false,
                island_threads: 0,
                ..Default::default()
            },
            receiver,
        );
        std::mem::swap(&mut world.islands.region, region);
        let home = world.islands.island_of_player(owner).unwrap();
        let ids: Vec<_> = world
            .islands
            .region
            .entities
            .iter_public()
            .map(|p| p.uid)
            .collect();
        for uid in ids {
            let row = world.islands.region.entities.public_at(uid).unwrap();
            world.record_pearl(
                uid,
                RegisteredPearl {
                    owner,
                    dim: DimId::Overworld,
                    chunk: row.chunk_position(),
                    due: None,
                    island: Some(home),
                },
                false,
            );
        }
        let order = world.snapshot_owned_pearls(owner);
        world.unload_owned_pearls(owner, order);
        assert!(world.master.pearl_tickets.registered.is_empty());
        std::mem::swap(&mut world.islands.region, region);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::tests::Harness;
    use mc_bamboo_core::Vec3;

    #[test]
    fn pearl_impact_checks_the_live_connection_before_inheriting_portal_cooldown() {
        for (open, cooldown) in [(true, true), (true, false), (false, true)] {
            let mut server = Harness::new(4);
            let client = server.join_and_settle("Pearl");
            let region = server.region();
            let player = &region.players[&client.id];
            let owner = *player.uuid.as_bytes();
            let before = player.position();
            let target = before.add(Vec3::new(0.25, 1.0, 0.25));
            if !open {
                region.links.kick(
                    client.id,
                    &mc_bamboo_protocol::text::Component::text("left"),
                );
            }
            region.entities.pearl_events.push(PearlEvent::Impact {
                owner,
                landing: PearlLanding {
                    position: target,
                    portal_cooldown: cooldown,
                    endermite: false,
                },
            });
            land_local_hits(region);
            let player = &region.players[&client.id];
            assert_eq!(player.position(), if open { target } else { before });
            assert_eq!(
                player.portal.cooldown,
                if open && cooldown { 10 } else { 0 }
            );
            assert_eq!(region.entities.pearl_events.len(), usize::from(open));
        }
    }
}
