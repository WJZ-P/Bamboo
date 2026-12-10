use super::*;
use crate::plugin::{Call, IslandPlugins, Session};
use mc_bamboo_plugin::{Scheduled, Target};
type Due = Vec<((i64, u64), Scheduled)>;

impl World {
    pub(super) fn install_plugins(
        &mut self,
        hooks: mc_bamboo_plugin::HookTable,
        public_commands: bool,
    ) {
        if self.master.startup_error.is_some() {
            return;
        }
        self.master.entity_ids.track_entity_handoffs();
        let _bound = self.bind_data();
        let session = Arc::new(Session {
            names: (hooks.hook_mask() & crate::plugin::USE_CHECKS != 0)
                .then(|| self.master.global.share_plugin_names()),
            commands: public_commands.then(|| crate::command::plugin_commands(&hooks)),
            hooks,
        });
        let install = |r: &mut Region| {
            r.hook_mask = session.hooks.hook_mask();
            r.plugins = Some(IslandPlugins::new(session.clone()));
            crate::plugin::bind_entities(r);
        };
        for island in self.islands.parked_mut() {
            install(&mut island.region);
            island
                .region
                .plugins
                .as_ref()
                .unwrap()
                .bridge
                .set_identity(island.region.global.seed, island.id);
        }
        if let Some(r) = self.islands.blueprint_region_mut() {
            install(r);
        }
        self.with_global_plugin(|ctx| session.hooks.enable_with(ctx));
        self.plugins = Some(session);
    }

    pub(super) fn begin_plugin_borrow(&mut self, id: mc_bamboo_world::director::RegionId) {
        if self.islands.several()
            && let Some(island) = self.islands.get_mut(id)
        {
            let owner = crate::plugin::Ownership::of(&island.region);
            if let Some(local) = &mut island.region.plugins {
                local.owner = Some(owner);
            }
        }
    }
    pub(super) fn finish_plugin_borrow(&mut self, id: mc_bamboo_world::director::RegionId) {
        if let Some(island) = self.islands.get_mut(id)
            && let Some(local) = &mut island.region.plugins
        {
            local.owner = None;
            let effects = local.bridge.take();
            self.apply_plugin_effects(effects);
        }
    }

    pub(super) fn with_global_plugin(&mut self, work: impl FnOnce(&mut Call<'_, '_>)) {
        let mut ctx = Call::global(self.master.global.time().0);
        work(&mut ctx);
        self.apply_plugin_effects(ctx.effects);
    }

    pub(super) fn apply_plugin_effects(&mut self, effects: Vec<GlobalEffect>) {
        for effect in effects {
            match effect {
                GlobalEffect::PluginTask { at, task } => {
                    self.master.global.plugin_timers.insert(at, task)
                }
                GlobalEffect::GameMode { player, mode } => {
                    if let Some(frames) = self.master.global.set_game_mode(player, mode) {
                        self.broadcast_all(&frames);
                    }
                }
                GlobalEffect::PluginMessage { target, content } => {
                    self.route_plugin_delivery(Arc::new(move |r| {
                        crate::plugin::deliver(r, target, &content)
                    }));
                }
                GlobalEffect::PluginKick { target, reason } => {
                    self.route_plugin_delivery(Arc::new(move |r| r.links.kick(target, &reason)));
                }
                _ => unreachable!("plugin context produced an unrelated effect"),
            }
        }
    }

    fn route_plugin_delivery(&mut self, send: crate::links::IslandTask) {
        for island in self.islands.parked_mut() {
            send(&mut island.region);
        }
        let deliveries = vec![crate::links::FanOut::Run(send)];
        self.master.dim_transits.credits.apply_fan_out(&deliveries);
        self.post_fan_out(&self.islands.away_ids(), deliveries);
    }

    pub(super) fn start_plugin_tasks(&mut self) -> Due {
        let now = self.master.global.time().0.saturating_add(i64::from(
            self.master.global.tick_rate.snapshot.runs_normally,
        ));
        let timers = &mut self.master.global.plugin_timers.queue;
        if timers
            .first_key_value()
            .is_none_or(|(&(at, _), _)| at > now)
        {
            return Vec::new();
        }
        let mut due = Vec::new();
        while timers
            .first_key_value()
            .is_some_and(|(&(at, _), _)| at <= now)
        {
            due.push(timers.pop_first().unwrap());
        }
        // 先冻结本刻的批次；回调和随后收包时提交的任务只能进下一批。
        // Freeze this tick's batch before callbacks and inbound can submit more tasks.
        let session = self.plugins.as_ref().unwrap().clone();
        due.retain(|(_, task)| {
            if matches!(task.target, Target::Global | Target::Retired) {
                let mut ctx = Call::global(now);
                session.hooks.task(
                    *task,
                    0,
                    matches!(task.target, Target::Retired),
                    &mut ctx,
                    None,
                );
                self.apply_plugin_effects(ctx.effects);
                false
            } else {
                true
            }
        });
        due
    }

    fn pending_entity_task(&mut self, serial: u64, uuid: &[u8; 16]) -> bool {
        let in_transit = self
            .master
            .dim_transits
            .departures
            .iter()
            .any(|d| d.rows.iter().any(|row| &row.public.uuid == uuid))
            || self.islands.parked().any(|i| {
                i.region
                    .dimension_departures
                    .iter()
                    .any(|d| d.rows.iter().any(|row| &row.public.uuid == uuid))
            });
        let searches = &mut self.master.global.plugin_timers.entity_searches;
        if in_transit || self.master.entity_ids.entity_in_handoff(uuid) {
            searches.remove(&serial);
            return true;
        }
        // 只等这次查找尚未交回的派出号；别岛在后续刻再派出不会推迟 retired。
        // Wait for the dispatches outstanding at lookup, independent of later unrelated work.
        let pending = searches.entry(serial).or_insert_with(|| {
            self.islands
                .away_ids()
                .into_iter()
                .filter_map(|id| Some((id, self.islands.away_ticket(id)?)))
                .collect()
        });
        pending.retain(|&(id, ticket)| self.islands.away_ticket(id) == Some(ticket));
        if pending.is_empty() {
            searches.remove(&serial);
            return false;
        }
        true
    }

    pub(super) fn route_plugin_tasks(&mut self, due: Due) {
        let session = self.plugins.as_ref().unwrap().clone();
        for (key, task) in due {
            let (owner, player) = match task.target {
                Target::Global | Target::Retired => unreachable!("global tasks ran before inbound"),
                Target::At(dim, x, z) => {
                    let dim = usize::try_from(dim).ok().and_then(DimId::from_index);
                    let pos = ChunkPos::new(x, z);
                    let parked = dim.and_then(|dim| self.islands.island_of_chunk_in(dim, pos));
                    let away = || {
                        dim.and_then(|d| self.master.host.get_mut(d))
                            .and_then(|h| h.island_of(pos))
                            .filter(|&id| self.islands.contains(id) && !self.islands.is_parked(id))
                    };
                    (parked.or_else(away), 0)
                }
                Target::Entity(uuid) => {
                    let bytes = *uuid::Uuid::from_u64_pair(uuid.high, uuid.low).as_bytes();
                    let found = self.islands.parked().find_map(|island| {
                        let store = &island.region.entities;
                        let uid = store.uid_by_uuid(&bytes)?;
                        Some((island.id, crate::plugin::handle(PlayerId(uid))))
                    });
                    if let Some((id, handle)) = found {
                        self.master
                            .global
                            .plugin_timers
                            .entity_searches
                            .remove(&key.1);
                        (Some(id), handle)
                    } else if self.pending_entity_task(key.1, &bytes) {
                        self.master.global.plugin_timers.queue.insert(key, task);
                        continue;
                    } else {
                        (None, 0)
                    }
                }
                Target::Player(uuid) | Target::Arrival(uuid, _) => {
                    let player = self
                        .master
                        .global
                        .player_with_uuid(uuid::Uuid::from_u64_pair(uuid.high, uuid.low))
                        .filter(|p| !matches!(task.target, Target::Arrival(_, original) if original != crate::plugin::handle(*p)));
                    (
                        player.and_then(|p| self.islands.island_of_player(p)),
                        player.map_or(0, crate::plugin::handle),
                    )
                }
            };
            match owner {
                Some(id) if self.islands.is_parked(id) => self
                    .islands
                    .get_mut(id)
                    .unwrap()
                    .region
                    .plugins
                    .as_mut()
                    .expect("parked plugin task owner")
                    .due
                    .push((task, player)),
                Some(_) => {
                    self.master.global.plugin_timers.queue.insert(key, task);
                }
                None => self.with_global_plugin(|ctx| session.hooks.task(task, 0, true, ctx, None)),
            }
        }
    }
}

#[cfg(test)]
#[path = "plugin/entity_tests.rs"]
mod entity_tests;

#[cfg(test)]
#[path = "plugin/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "plugin/interaction_tests.rs"]
mod interaction_tests;

#[cfg(test)]
#[path = "plugin/player_state_tests.rs"]
mod player_state_tests;

#[cfg(test)]
#[path = "plugin/player_api_tests.rs"]
mod player_api_tests;

#[cfg(test)]
#[path = "plugin/teleport_tests.rs"]
mod teleport_tests;

#[cfg(test)]
#[path = "plugin/inventory_tests.rs"]
mod inventory_tests;

#[cfg(test)]
#[path = "plugin/bucket_tests.rs"]
mod bucket_tests;

#[cfg(test)]
#[path = "plugin/persistent_tests.rs"]
mod persistent_tests;
