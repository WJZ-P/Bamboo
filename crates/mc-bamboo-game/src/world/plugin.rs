use super::*;
use crate::plugin::{Call, IslandPlugins, Session};
use mc_bamboo_plugin::Target;

impl World {
    pub(super) fn install_plugins(
        &mut self,
        hooks: mc_bamboo_plugin::HookTable,
        public_commands: bool,
    ) {
        if self.master.startup_error.is_some() {
            return;
        }
        let _bound = self.bind_data();
        let session = Arc::new(Session {
            commands: public_commands.then(|| crate::command::plugin_commands(&hooks)),
            hooks,
        });
        let install = |r: &mut Region| {
            r.hook_mask = session.hooks.hook_mask();
            r.plugins = Some(IslandPlugins::new(session.clone()));
        };
        for island in self.islands.parked_mut() {
            install(&mut island.region);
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
            let effects = std::mem::take(&mut local.effects);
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
                GlobalEffect::PluginMessage { target, content } => {
                    let send: crate::links::IslandTask =
                        Arc::new(move |r| crate::plugin::deliver(r, target, &content));
                    for island in self.islands.parked_mut() {
                        send(&mut island.region);
                    }
                    let deliveries = vec![crate::links::FanOut::Run(send)];
                    self.master.dim_transits.credits.apply_fan_out(&deliveries);
                    self.post_fan_out(&self.islands.away_ids(), deliveries);
                }
                _ => unreachable!("plugin context produced an unrelated effect"),
            }
        }
    }

    pub(super) fn route_plugin_tasks(&mut self) {
        let now = self.master.global.time().0;
        let timers = &mut self.master.global.plugin_timers.queue;
        if timers
            .first_key_value()
            .is_none_or(|(&(at, _), _)| at > now)
        {
            return;
        }
        let Some(session) = self.plugins.clone() else {
            return;
        };
        let mut due = Vec::new();
        while timers
            .first_key_value()
            .is_some_and(|(&(at, _), _)| at <= now)
        {
            due.push(timers.pop_first().unwrap());
        }
        for (key, task) in due {
            let (owner, player) = match task.target {
                Target::Global => {
                    self.with_global_plugin(|ctx| session.hooks.task(task, 0, false, ctx, None));
                    continue;
                }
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
                Target::Player(uuid) => {
                    let player = self
                        .master
                        .global
                        .player_with_uuid(uuid::Uuid::from_u64_pair(uuid.high, uuid.low));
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
                    .plugin_due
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
#[path = "plugin/tests.rs"]
mod tests;
