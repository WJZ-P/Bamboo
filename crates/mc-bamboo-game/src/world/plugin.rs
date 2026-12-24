use super::*;
use crate::plugin::{Call, GlobalSnapshot, IslandPlugins, Session};
use mc_bamboo_plugin::{Scheduled, Target, abi};
use mc_bamboo_world::ticket::{FULL_CHUNK_LEVEL, TicketType};
use std::collections::{BTreeMap, btree_map};
#[path = "plugin/chunks.rs"]
mod chunks;
#[path = "plugin/player_files.rs"]
mod player_files;
#[path = "plugin/regions.rs"]
mod regions;
#[path = "plugin/server.rs"]
mod server;
pub(crate) const SAVED_PLUGIN_TICKETS: &str = regions::SAVED_TICKETS;
#[path = "plugin/placing.rs"]
pub(super) mod placing;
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
        // 开世界时函数已经按这棵树编译过。 / Functions were compiled with this tree at world open.
        let packs = &mut self.master.global.packs;
        if !public_commands {
            packs.commands = None;
        } else if packs.commands.is_none() {
            packs.commands = Some(Arc::new(crate::command::plugin_commands(&hooks)));
        }
        let commands = packs.commands.clone();
        let roster = crate::plugin::Roster::new();
        let blocks = Arc::new(crate::plugin::blocks::Shared::new(
            self.master.global.maps().index.clone(),
            roster.clone(),
        ));
        hooks.serve_blocks(blocks.clone());
        let directory = self.master.save.as_ref().map(|save| save.dir().root());
        let directory = directory.and_then(|root| std::path::absolute(root).ok());
        let shared = crate::plugin::regions::Shared::new(&hooks, directory);
        let saved = self.master.save.as_ref().and_then(|save| {
            mc_bamboo_storage::world_dir::read_saved_data(save.dir(), regions::SAVED_TICKETS)
        });
        let restored = saved.map(|tag| shared.restore(&hooks, &tag));
        let restored = restored.unwrap_or_default().into_iter();
        let restored = restored.map(mc_bamboo_plugin::TicketChange::Place);
        self.master.global.plugin_ticket_changes.extend(restored);
        hooks.serve_regions(shared.board.clone());
        let first = crate::plugin::regions::initial_hooks(&hooks);
        let session = Arc::new(Session {
            regions: shared,
            controls_used: Default::default(),
            extras_used: Default::default(),
            blocks,
            commands,
            nodes: crate::plugin::permissions::nodes(&hooks),
            roster,
            files: Default::default(),
            reads: crate::plugin::chunks::Reads::new(hooks.plugins().len()),
            hooks,
        });
        session
            .hooks
            .serve_server(Arc::new(crate::plugin::Nodes(session.nodes.clone())));
        session
            .roster
            .learn(&self.master.global.admin.user_cache.saved_entries());
        // 开服时还没有人；测试会在有人之后才装插件。
        // Nobody is online at startup; tests install plugins later than that.
        for (id, uuid, name) in self.master.global.roster_players() {
            let profile = crate::plugin::players::Profile::named(name);
            session.roster.join(id, uuid, profile, 0);
        }
        session.hooks.serve_players(session.roster.clone());
        let install = |r: &mut Region| {
            (r.hook_mask, r.extended_hooks) = first;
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
        self.master.global.plugin_session = Some(session.clone());
        if session.hooks.has_permissions() {
            self.master.global.install_permission_view();
        }
        // 世界已经锁住：先把各插件的目录建好，`on_enable` 起就能写。
        // The world is locked: create the plugins' directories so they can write from `on_enable`.
        if self.master.save.is_some() {
            for plugin in session.hooks.plugins() {
                let _ = mc_bamboo_plugin::RegionsAnywhere::world_directory(
                    &*session.regions.board,
                    plugin.id(),
                );
            }
        }
        self.publish_plugin_board(&session);
        self.with_global_plugin(|ctx| session.hooks.enable_with(ctx));
        crate::plugin::status::log_summary(&session.hooks);
        self.plugin_suggestions = (public_commands
            && session
                .hooks
                .command_trees()
                .iter()
                .any(|tree| tree.nodes.iter().any(|node| node.suggest.is_some())))
        .then(Default::default);
        self.plugins = Some(session);
    }

    pub(super) fn poll_plugin_suggestions(&mut self) {
        let ready = self
            .plugin_suggestions
            .as_mut()
            .unwrap()
            .poll(self.plugins.as_ref().unwrap());
        for reply in ready {
            self.route_plugin_delivery(Arc::new(move |region| {
                if region
                    .players
                    .get(&reply.player)
                    .is_some_and(|p| p.uuid.as_u64_pair() == (reply.uuid.high, reply.uuid.low))
                    && region.links.is_open(reply.player)
                {
                    crate::command::send_suggestions(
                        region,
                        reply.player,
                        reply.transaction,
                        &reply.list,
                    );
                }
            }));
        }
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
        let mut ctx = Call::global(
            self.master.global.time().0,
            GlobalSnapshot::from_global(&self.master.global),
        );
        work(&mut ctx);
        self.apply_plugin_effects(ctx.effects);
    }

    pub(super) fn drain_plugin_world_events(&mut self) {
        let effects = std::mem::take(&mut self.master.global.plugin_world_effects);
        self.apply_plugin_effects(effects);
    }

    pub(super) fn apply_plugin_effects(&mut self, effects: Vec<GlobalEffect>) {
        for effect in effects {
            match effect {
                GlobalEffect::PluginTicket(change) => {
                    self.master.global.plugin_ticket_changes.push(change)
                }
                GlobalEffect::PluginRegion(request) => {
                    self.master.global.plugin_requests.push(request)
                }
                GlobalEffect::PluginWorld(..)
                | GlobalEffect::PluginRule { .. }
                | GlobalEffect::PluginSpawn(_)
                | GlobalEffect::PluginScoreboard(_)
                | GlobalEffect::PluginBoss { .. }
                | GlobalEffect::PluginTabHeader { .. }
                | GlobalEffect::PluginTabName { .. } => {
                    self.run_or_hold(Box::new(move |world| {
                        if let Some(home) = world.islands.template() {
                            world.land_effects(home, vec![effect]);
                        }
                    }));
                }
                GlobalEffect::PluginServer(change) => self.apply_plugin_server(*change),
                GlobalEffect::PluginTask { at, task } => {
                    self.master.global.plugin_timers.insert(at, task)
                }
                GlobalEffect::GameMode { player, mode } => {
                    if let Some(frames) = self.master.global.set_game_mode(player, mode) {
                        self.broadcast_list(frames);
                    }
                }
                GlobalEffect::PluginMessage { target, content } => {
                    self.route_plugin_delivery(match target {
                        Some(id) => Arc::new(move |r| {
                            crate::chat::send_system_message(r, id, &content, false);
                        }),
                        None => {
                            crate::chat::log_told(&content);
                            let frames = crate::chat::system_frames(&content);
                            Arc::new(move |r| {
                                let Region { players, links, .. } = r;
                                let nobody = Default::default();
                                crate::chat::send_system_frames(players, links, &frames, &nobody);
                            })
                        }
                    });
                }
                GlobalEffect::PluginDeliver { task, .. } => self.route_plugin_delivery(task),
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

    /// 刚停用的插件告诉在线的管理员。没有新的时只读一个原子数。
    /// Tell administrators about plugins that just stopped; one atomic read when there are none.
    fn tell_stopped_plugins(&mut self) {
        let Some(session) = &self.plugins else { return };
        let stopped = session.hooks.newly_stopped();
        if stopped.is_empty() {
            return;
        }
        for (plugin, trouble) in &stopped {
            let words = crate::plugin::status::notice(plugin, trouble);
            tracing::error!(target: crate::plugin::status::LOG, "{}", words.zh);
            tracing::error!(target: crate::plugin::status::LOG, "{}", words.en);
        }
        self.route_plugin_delivery(Arc::new(move |region| {
            crate::plugin::status::announce(region, &stopped)
        }));
    }

    pub(super) fn start_plugin_tasks(&mut self) -> Due {
        self.serve_plugin_desk();
        self.tell_stopped_plugins();
        let now = self.master.global.time().0.saturating_add(i64::from(
            self.master.global.tick_rate.snapshot.runs_normally,
        ));
        if let Some(session) = &self.plugins {
            let tick = self.master.global.time().0;
            let timers = &mut self.master.global.plugin_timers;
            session.hooks.drain_async_tasks(|task| {
                timers.insert(tick.saturating_add(i64::from(task.delay)), task)
            });
        }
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
            if matches!(task.target, Target::Exclusive) {
                let task = *task;
                self.run_or_hold(Box::new(move |world| world.run_exclusive_plugin_task(task)));
                false
            } else if matches!(task.target, Target::Global | Target::Retired(_)) {
                let mut ctx = Call::global(now, GlobalSnapshot::from_global(&self.master.global));
                session.hooks.task(
                    *task,
                    0,
                    matches!(task.target, Target::Retired(_)),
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

    fn run_exclusive_plugin_task(&mut self, task: Scheduled) {
        let Some(session) = self.plugins.clone() else {
            return;
        };
        let home = self.islands.template().unwrap_or(HOME_REGION);
        let effects = self.on_master_world(home, Borrow::World(BorrowClass::Other), |_, world| {
            crate::plugin::with_world(world, |ctx| session.hooks.task(task, 0, false, ctx, None))
        });
        self.apply_plugin_effects(effects);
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
                Target::Global | Target::Retired(_) | Target::Exclusive => {
                    unreachable!("global tasks ran before inbound")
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
#[path = "plugin/damage_bench.rs"]
mod damage_bench;
#[cfg(test)]
#[path = "plugin/entity_tests.rs"]
mod entity_tests;
#[cfg(test)]
#[path = "plugin/ordered_damage.rs"]
mod ordered_damage;

#[cfg(test)]
#[path = "plugin/block_event_tests.rs"]
mod block_event_tests;

#[cfg(test)]
#[path = "plugin/slow_callback_tests.rs"]
mod slow_callback_tests;

#[cfg(test)]
#[path = "plugin/claims_tests.rs"]
mod claims_tests;

#[cfg(test)]
#[path = "plugin/structure_tests.rs"]
mod structure_tests;

#[cfg(test)]
#[path = "plugin/machine_tests.rs"]
mod machine_tests;

#[cfg(test)]
#[path = "plugin/chime_tests.rs"]
mod chime_tests;

#[cfg(test)]
#[path = "plugin/drop_tests.rs"]
mod drop_tests;

#[cfg(test)]
#[path = "plugin/dig_tests.rs"]
mod dig_tests;

#[cfg(test)]
#[path = "plugin/fish_tests.rs"]
mod fish_tests;

#[cfg(test)]
#[path = "plugin/bed_tests.rs"]
mod bed_tests;

#[cfg(test)]
#[path = "plugin/portal_tests.rs"]
mod portal_tests;

#[cfg(test)]
#[path = "plugin/toggle_tests.rs"]
mod toggle_tests;

#[cfg(test)]
#[path = "plugin/combust_tests.rs"]
mod combust_tests;

#[cfg(test)]
#[path = "plugin/resurrect_tests.rs"]
mod resurrect_tests;

#[cfg(test)]
#[path = "plugin/ground_item_tests.rs"]
mod ground_item_tests;

#[cfg(test)]
#[path = "plugin/wear_tests.rs"]
mod wear_tests;

#[cfg(test)]
#[path = "plugin/mend_tests.rs"]
mod mend_tests;

#[cfg(test)]
#[path = "plugin/creative_tests.rs"]
mod creative_tests;

#[cfg(test)]
#[path = "plugin/animation_tests.rs"]
mod animation_tests;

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
#[path = "plugin/book_tests.rs"]
mod book_tests;
#[cfg(test)]
#[path = "plugin/combat14_tests.rs"]
mod combat14_tests;
#[cfg(test)]
#[path = "plugin/connection_tests.rs"]
mod connection_tests;
#[cfg(test)]
#[path = "plugin/cooldown_tests.rs"]
mod cooldown_tests;
#[cfg(test)]
#[path = "plugin/effect_tests.rs"]
mod effect_tests;
#[cfg(test)]
#[path = "plugin/entity_motion_tests.rs"]
mod entity_motion_tests;
#[cfg(test)]
#[path = "plugin/gear_tests.rs"]
mod gear_tests;
#[cfg(test)]
#[path = "plugin/grant_tests.rs"]
mod grant_tests;
#[cfg(test)]
#[path = "plugin/leash_tests.rs"]
mod leash_tests;
#[cfg(test)]
#[path = "plugin/motion_tests.rs"]
mod motion_tests;
#[cfg(test)]
#[path = "plugin/mount_jump_tests.rs"]
mod mount_jump_tests;
#[cfg(test)]
#[path = "plugin/path_tests.rs"]
mod path_tests;
#[cfg(test)]
#[path = "plugin/player_action_tests.rs"]
mod player_action_tests;
#[cfg(test)]
#[path = "plugin/precision_bench.rs"]
mod precision_bench;
#[cfg(test)]
#[path = "plugin/preview_tests.rs"]
mod preview_tests;
#[cfg(test)]
#[path = "plugin/recipe_tests.rs"]
mod recipe_tests;
#[cfg(test)]
#[path = "plugin/selection_tests.rs"]
mod selection_tests;
#[cfg(test)]
#[path = "plugin/sign_tests.rs"]
mod sign_tests;
#[cfg(test)]
#[path = "plugin/trade_tests.rs"]
mod trade_tests;

#[cfg(test)]
#[path = "plugin/bucket_tests.rs"]
mod bucket_tests;

#[cfg(test)]
#[path = "plugin/persistent_tests.rs"]
mod persistent_tests;
#[cfg(test)]
#[path = "plugin/world_api_tests.rs"]
mod world_api_tests;

#[derive(Default)]
pub(super) struct Tickets {
    owned: BTreeMap<u64, abi::ChunkTicket>,
    columns: BTreeMap<Hold, usize>,
    ground: regions::Ground,
    chunks: chunks::Chunks,
    files: player_files::Openings,
}

/// 票表里的一格：维度、区块、种类、等级。同样的只挂一张，数着有几个人要。
/// One entry of the ticket table: dimension, chunk, type and level. Equal ones are placed once and
/// counted.
type Hold = (DimId, ChunkPos, TicketType, i32);

/// 一张插件的票要挂哪些。
///
/// 只加载的挂一张，等级从中间往外升，边上正好是整块。要跑的每块各挂一张：从中间往外升的话，
/// 「方块照走」那档中间几块的实体也会动起来。
///
/// What a plugin ticket places. Loading takes one ticket whose level rises outward and is just
/// full at the edge. Ticking takes one per chunk: with rising levels, the chunks in the middle of
/// a block-ticking square would tick entities as well.
fn holds(ticket: &abi::ChunkTicket) -> impl Iterator<Item = Hold> + use<> {
    let &abi::ChunkTicket {
        x,
        z,
        radius,
        level,
        ..
    } = ticket;
    let (ty, spread, level) = match level {
        abi::TICKET_LOAD => (TicketType::Plugin, 0, FULL_CHUNK_LEVEL - radius),
        abi::TICKET_BLOCKS => (TicketType::PluginActive, radius, FULL_CHUNK_LEVEL - 1),
        _ => (TicketType::PluginActive, radius, FULL_CHUNK_LEVEL - 2),
    };
    let dim = DimId::from_index(ticket.dimension as usize);
    dim.into_iter().flat_map(move |dim| {
        (-spread..=spread).flat_map(move |dx| {
            (-spread..=spread).map(move |dz| (dim, ChunkPos::new(x + dx, z + dz), ty, level))
        })
    })
}

impl World {
    /// 停用时移除插件拥有的所有 Boss 栏。 / Remove all boss bars owned by disabled plugins.
    pub(super) fn purge_plugin_boss_bars(&mut self, shutdown: bool) {
        if !shutdown {
            self.purge_plugin_server();
        }
        let Some(session) = &self.plugins else { return };
        let frames = self.master.global.boss_bars_mut().purge(|owner| {
            shutdown
                || session
                    .hooks
                    .plugins()
                    .get(owner)
                    .is_none_or(|plugin| plugin.disabled())
        });
        for (viewers, frame) in frames {
            self.route_plugin_delivery(Arc::new(move |region| {
                for &viewer in &viewers {
                    region.links.send_frames(viewer, &frame);
                }
            }));
        }
    }

    pub(super) fn consume_plugin_tickets(&mut self, shutdown: bool) {
        use mc_bamboo_plugin::TicketChange;
        let changes = std::mem::take(&mut self.master.global.plugin_ticket_changes);
        if changes.is_empty() && self.plugin_tickets.owned.is_empty() {
            return;
        }
        let Some(session) = &self.plugins else {
            return;
        };
        let mut operations: [Vec<TicketOp>; DimId::COUNT] = Default::default();
        let mut changes: Vec<_> = changes;
        changes.extend(self.plugin_tickets.owned.keys().filter_map(|&ticket| {
            let change = TicketChange::Release(ticket);
            (shutdown || session.hooks.plugins()[change.owner()].disabled()).then_some(change)
        }));
        let mut affected = std::collections::BTreeMap::new();
        for change in changes {
            match change {
                TicketChange::Acquire { .. } | TicketChange::Place(_)
                    if !shutdown && !session.hooks.plugins()[change.owner()].disabled() =>
                {
                    let ticket = match change {
                        TicketChange::Acquire { ticket, dim, x, z } => abi::ChunkTicket {
                            ticket,
                            dimension: dim,
                            x,
                            z,
                            ..Default::default()
                        },
                        TicketChange::Place(ticket) => ticket,
                        TicketChange::Release(_) => unreachable!(),
                    };
                    if let btree_map::Entry::Vacant(owned) =
                        self.plugin_tickets.owned.entry(ticket.ticket)
                    {
                        owned.insert(ticket);
                        for key in holds(&ticket) {
                            let count = self.plugin_tickets.columns.entry(key).or_default();
                            affected.entry(key).or_insert(*count != 0);
                            *count += 1;
                        }
                    }
                }
                TicketChange::Acquire { .. } | TicketChange::Place(_) => {}
                TicketChange::Release(ticket) => {
                    let Some(ticket) = self.plugin_tickets.owned.remove(&ticket) else {
                        continue;
                    };
                    for key in holds(&ticket) {
                        let count = self.plugin_tickets.columns.get_mut(&key).unwrap();
                        affected.entry(key).or_insert(true);
                        *count -= 1;
                        if *count == 0 {
                            self.plugin_tickets.columns.remove(&key);
                        }
                    }
                }
            }
        }
        for (key @ (dim, pos, ty, level), old) in affected {
            match (old, self.plugin_tickets.columns.contains_key(&key)) {
                (false, true) => operations[dim.index()].push(TicketOp::Add { ty, pos, level }),
                (true, false) => operations[dim.index()].push(TicketOp::Remove { ty, pos, level }),
                _ => {}
            }
        }
        for (dim, ops) in DimId::ALL.into_iter().zip(operations) {
            self.apply_ticket_ops_in(dim, ops);
        }
    }
}

#[cfg(test)]
#[path = "plugin/chunk_tests.rs"]
mod chunk_tests;
#[cfg(test)]
#[path = "plugin/network_tests.rs"]
mod network_tests;
#[cfg(test)]
#[path = "plugin/phase3_tests.rs"]
mod phase3_tests;
#[cfg(test)]
#[path = "plugin/player_file_tests.rs"]
mod player_file_tests;

#[cfg(test)]
#[path = "plugin/entity_action_tests.rs"]
mod entity_action_tests;

#[cfg(test)]
#[path = "plugin/chat_tests.rs"]
mod chat_tests;

#[cfg(test)]
#[path = "plugin/scoreboard_tests.rs"]
mod scoreboard_tests;

#[cfg(test)]
#[path = "plugin/tab_tests.rs"]
mod tab_tests;

#[cfg(test)]
#[path = "plugin/boss_tests.rs"]
mod boss_tests;

#[cfg(test)]
#[path = "plugin/hiding_tests.rs"]
mod hiding_tests;

#[cfg(test)]
#[path = "plugin/command_tests.rs"]
mod command_tests;

#[cfg(test)]
#[path = "plugin/status_tests.rs"]
mod status_tests;

#[cfg(test)]
#[path = "plugin/permission_tests.rs"]
mod permission_tests;

#[cfg(test)]
#[path = "plugin/dev_restart_tests.rs"]
mod dev_restart_tests;

#[cfg(test)]
#[path = "plugin/console_tests.rs"]
mod console_tests;

#[cfg(test)]
#[path = "plugin/combined_tests.rs"]
mod combined_tests;

#[cfg(test)]
fn install_fixture(
    h: &mut super::tests::Harness,
    entry: extern "C" fn() -> *const mc_bamboo_plugin::abi::PluginDescriptor,
) {
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    // 各测试导出的静态描述符存活至进程结束。
    // Each test exports a static descriptor that lives for the process.
    unsafe {
        loader
            .register("fixture", std::path::Path::new("."), entry())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
}

#[cfg(test)]
#[path = "plugin/change_tests.rs"]
mod change_tests;

#[cfg(test)]
#[path = "plugin/visibility_tests.rs"]
mod visibility_tests;

#[cfg(test)]
#[path = "plugin/players_tests.rs"]
mod players_tests;

#[cfg(test)]
#[path = "plugin/attack_tests.rs"]
mod attack_tests;

#[cfg(test)]
#[path = "plugin/mount_move_tests.rs"]
mod mount_move_tests;

#[cfg(test)]
#[path = "plugin/hanging_tests.rs"]
mod hanging_tests;

#[cfg(test)]
#[path = "plugin/command_name_tests.rs"]
mod command_name_tests;

#[cfg(test)]
#[path = "plugin/display_tests.rs"]
mod display_tests;

#[cfg(test)]
#[path = "plugin/lookup_tests.rs"]
mod lookup_tests;

#[cfg(test)]
#[path = "plugin/stage.rs"]
mod stage;

#[cfg(test)]
#[path = "plugin/window_tests.rs"]
mod window_tests;

#[cfg(test)]
#[path = "plugin/stacks_tests.rs"]
mod stacks_tests;

#[cfg(test)]
#[path = "plugin/item_fuzz_tests.rs"]
mod item_fuzz_tests;

#[cfg(test)]
#[path = "plugin/block_api_tests.rs"]
mod block_api_tests;

#[cfg(test)]
#[path = "plugin/placing_tests.rs"]
mod placing_tests;

#[cfg(test)]
#[path = "plugin/bulk_tests.rs"]
mod bulk_tests;

#[cfg(test)]
#[path = "plugin/block_log_tests.rs"]
mod block_log_tests;

#[cfg(test)]
#[path = "plugin/region_tests.rs"]
mod region_tests;
