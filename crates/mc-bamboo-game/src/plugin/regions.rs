//! 维度、规则、区块票、区域和合岛（1.4）。
//!
//! - [`index`]：区域按格子查的表，主控改，各岛读同一份。
//! - [`cross`]：玩家进出区域。
//! - [`scope`]：岛的监听位，`listen_in` 只算在碰得到区域的岛上。
//! - [`shared`]：各插件手里的区域和票的名单，连同存档。
//! - [`board`]：任何线程都能问的那些。
//!
//! 主控那一半在 `world/plugin/regions.rs`。
//!
//! Dimensions, rules, chunk tickets, regions and island merging (1.4): the region table looked up
//! by cell, players crossing regions, island subscription bits that follow the regions, what each
//! plugin holds and saves, and what any thread may ask. The master's half is in
//! `world/plugin/regions.rs`.
use super::{Access, Call, EntityBridge, IslandPlugins, Session, Status, chunks, dimension};
use crate::{
    gamerules::{Assignment, GameRuleSet},
    global_port::GlobalEffect,
    player::Player,
    world_state::RespawnData,
};
use mc_bamboo_core::{BlockPos, DimId};
use mc_bamboo_data::gamerules;
use mc_bamboo_plugin::{
    Receipt, RegionsContext, TicketChange,
    abi::{self, Handle},
    fail,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

mod board;
mod cross;
mod index;
mod scope;
mod shared;
pub(crate) use board::{Board, Notice};
pub(crate) use cross::{Presence, leave_regions, refuses_region, settle_regions};
pub(crate) use index::{Index, Watch};
pub(crate) use scope::{chunk_arrived, initial_hooks, join_hooks, refresh_regions, rescope};
pub(crate) use shared::Shared;

/// 等一片区块到齐。 / Waiting for a square of chunks.
pub(crate) struct Wait {
    pub(crate) ticket: Handle,
    /// 票留给插件。 / The plugin keeps the ticket.
    pub(crate) keep: bool,
    pub(crate) dim: DimId,
    pub(crate) x: i32,
    pub(crate) z: i32,
    pub(crate) radius: i32,
    pub(crate) timeout: u32,
    pub(crate) receipt: Receipt,
}

/// 等几个人的岛都停下来。 / Waiting for several players' islands to be at rest.
pub(crate) struct Together {
    pub(crate) players: Vec<abi::Uuid>,
    pub(crate) delay: u32,
    pub(crate) receipt: Receipt,
}

/// 交给主控的事。 / Work for the master.
pub(crate) enum Request {
    Watch(Arc<Watch>),
    Unwatch(Handle),
    Wait(Wait),
    Together(Together),
    Read(chunks::Read),
    Discard(chunks::Regenerate),
}

/// 各岛和主控都有的几样，从自己手里的快照读。 / Facts every context has in its own snapshot.
#[derive(Clone, Default)]
pub(crate) struct Facts {
    pub(crate) rules: Arc<GameRuleSet>,
    pub(crate) spawn: RespawnData,
    pub(crate) deadline: Option<Instant>,
}

impl Facts {
    pub(super) fn of(view: &crate::global::GlobalView) -> Self {
        Self {
            rules: view.rules.clone(),
            spawn: view.spawn,
            deadline: view.tick_deadline,
        }
    }
}

impl<'a> Call<'a, '_> {
    /// 玩家的数据正被借着，只看得到他自己。 / The player's data is in use; only they are visible.
    pub(super) fn watching(local: &'a IslandPlugins, player: &'a Player, now: i64) -> Self {
        Self {
            local: Some(&local.bridge),
            access: Access::Subject(player, None),
            now,
            chat: None,
            damage: None,
            server: None,
            stacks: None,
            effects: Vec::new(),
        }
    }
}

impl Call<'_, '_> {
    fn facts(&self) -> Result<Facts, Status> {
        Ok(match &self.access {
            Access::Global(snapshot) => snapshot.facts.clone(),
            Access::Island(region) => Facts::of(&region.global),
            Access::World(world) => Facts::of(&world.global),
            _ => self
                .local
                .ok_or_else(|| fail!(UNAVAILABLE, "this callback cannot reach the server"))?
                .with_global(|snapshot| snapshot.facts.clone()),
        })
    }

    /// 主控的上下文经快照拿到它。 / The master's context reaches it through its snapshot.
    pub(super) fn session(&self) -> Result<&Arc<Session>, Status> {
        let session = match (self.local, &self.access) {
            (Some(local), _) => Some(local.session()),
            (None, Access::Global(snapshot)) => snapshot.session.as_ref(),
            _ => None,
        };
        session.ok_or_else(|| fail!(UNAVAILABLE, "this callback cannot reach the server"))
    }

    fn hold_ticket(
        &mut self,
        plugin: usize,
        spec: abi::ChunkTicket,
        hidden: bool,
    ) -> Result<Handle, Status> {
        known(spec.dimension)?;
        let session = self.session()?;
        let handle = session.hooks.next_ticket(plugin);
        let handle =
            handle.ok_or_else(|| fail!(REFUSED, "this plugin has used up its ticket numbers"))?;
        let ticket = abi::ChunkTicket {
            ticket: handle,
            ..spec
        };
        session.regions.hold(plugin, ticket, hidden, true)?;
        self.effects
            .push(GlobalEffect::PluginTicket(TicketChange::Place(ticket)));
        Ok(handle)
    }

    /// 1.4 之前的申请和释放也记进名单。 / Tickets taken before 1.4 enter the lists too.
    pub(super) fn note_ticket(&self, change: &TicketChange) {
        let Ok(session) = self.session() else { return };
        let shared = &session.regions;
        match *change {
            TicketChange::Acquire { ticket, dim, x, z } => {
                let held = abi::ChunkTicket {
                    ticket,
                    dimension: dim,
                    x,
                    z,
                    ..Default::default()
                };
                let _ = shared.hold(change.owner(), held, false, false);
            }
            TicketChange::Release(ticket) => shared.release(ticket),
            TicketChange::Place(_) => {}
        }
    }
}

/// 这个维度，没有就是 `NOT_FOUND`。 / The dimension, or `NOT_FOUND`.
pub(super) fn known(dim: Handle) -> Result<DimId, Status> {
    dimension(dim).map_err(|_| fail!(NOT_FOUND, "there is no dimension {dim}"))
}

/// 规则的编号，`minecraft:` 可以省。 / A rule's index; `minecraft:` may be left out.
fn rule(name: &str) -> Result<usize, Status> {
    gamerules::find(name).ok_or_else(|| fail!(NOT_FOUND, "there is no game rule {name:?}"))
}

impl RegionsContext for Call<'_, '_> {
    fn game_rule(&mut self, dim: Handle, name: &str) -> Result<String, Status> {
        known(dim)?;
        let rules = self.facts()?.rules;
        Ok(rules.serialize(rule(name)?))
    }

    fn set_game_rule(&mut self, dim: Handle, name: &str, value: &str) -> Result<(), Status> {
        known(dim)?;
        let index = rule(name)?;
        match GameRuleSet::clone(&self.facts()?.rules).assign(index, value) {
            Assignment::Invalid => {
                return Err(fail!(INVALID, "{name} cannot be {value:?}"));
            }
            // 这条规则属于没开的试验内容。 / The rule belongs to an experiment that is off.
            Assignment::Disabled(_) => {
                return Err(fail!(
                    REFUSED,
                    "{name} belongs to an experiment that is off"
                ));
            }
            Assignment::Updated(_) | Assignment::Unchanged(_) => {}
        }
        self.effects.push(GlobalEffect::PluginRule {
            index,
            value: value.to_owned(),
        });
        Ok(())
    }

    fn world_spawn(&mut self) -> Result<abi::SpawnPoint, Status> {
        let spawn = self.facts()?.spawn;
        Ok(abi::SpawnPoint {
            at: abi::Location {
                dimension: spawn.dim.index() as u64,
                x: spawn.pos.x.into(),
                y: spawn.pos.y.into(),
                z: spawn.pos.z.into(),
            },
            yaw: spawn.yaw,
            pitch: spawn.pitch,
        })
    }

    fn set_world_spawn(&mut self, spawn: abi::SpawnPoint) -> Result<(), Status> {
        let dim = known(spawn.at.dimension)?;
        // 和 `/setworldspawn` 一样的边界。 / The same bounds as `/setworldspawn`.
        let inside = |value: f64, edge: f64| (-edge..edge).contains(&value);
        if !inside(spawn.at.x, 3e7) || !inside(spawn.at.z, 3e7) || !inside(spawn.at.y, 2e7) {
            return Err(fail!(INVALID, "the spawn point is outside the world"));
        }
        let at = mc_bamboo_core::Vec3::new(spawn.at.x, spawn.at.y, spawn.at.z);
        let pos = BlockPos::containing(at);
        let spawn = RespawnData::of(dim, pos, spawn.yaw, spawn.pitch);
        self.effects.push(GlobalEffect::PluginSpawn(spawn));
        Ok(())
    }

    fn when_loaded(
        &mut self,
        dim: Handle,
        x: i32,
        z: i32,
        radius: i32,
        timeout: u32,
        keep: bool,
        receipt: Receipt,
    ) -> Result<Handle, Status> {
        let spec = abi::ChunkTicket {
            dimension: dim,
            x,
            z,
            radius,
            level: abi::TICKET_LOAD,
            ..Default::default()
        };
        let ticket = self.hold_ticket(receipt.plugin(), spec, !keep)?;
        let wait = Wait {
            ticket,
            keep,
            dim: dimension(dim)?,
            x,
            z,
            radius,
            timeout,
            receipt,
        };
        self.effects
            .push(GlobalEffect::PluginRegion(Request::Wait(wait)));
        Ok(ticket)
    }

    fn acquire_chunk_ticket_at(
        &mut self,
        plugin: usize,
        dim: Handle,
        x: i32,
        z: i32,
        radius: i32,
        level: u8,
        persist: bool,
    ) -> Result<Handle, Status> {
        let spec = abi::ChunkTicket {
            dimension: dim,
            x,
            z,
            radius,
            level,
            persist: persist.into(),
            ..Default::default()
        };
        self.hold_ticket(plugin, spec, false)
    }

    fn chunk_tickets(&mut self, plugin: usize) -> Result<Vec<abi::ChunkTicket>, Status> {
        self.session()?.regions.tickets(plugin)
    }

    fn watch_region(
        &mut self,
        plugin: usize,
        area: abi::Area,
        flags: u32,
        user: u64,
    ) -> Result<Handle, Status> {
        let dim = known(area.dimension)?;
        let handle = self.session()?.regions.watch(plugin)?;
        let watch = Arc::new(Watch {
            handle,
            plugin,
            user,
            flags,
            dim,
            low: BlockPos::new(area.min.x, area.min.y, area.min.z),
            high: BlockPos::new(area.max.x - 1, area.max.y - 1, area.max.z - 1),
        });
        self.effects
            .push(GlobalEffect::PluginRegion(Request::Watch(watch)));
        Ok(handle)
    }

    fn unwatch_region(&mut self, plugin: usize, region: Handle) -> Result<(), Status> {
        self.session()?.regions.unwatch(plugin, region)?;
        self.effects
            .push(GlobalEffect::PluginRegion(Request::Unwatch(region)));
        Ok(())
    }

    fn in_region(
        &mut self,
        plugin: usize,
        dim: Handle,
        low: abi::BlockPos,
        high: abi::BlockPos,
    ) -> Result<bool, Status> {
        let dim = dimension(dim)?;
        let index = match (self.local, &self.access) {
            (Some(local), _) => local.index(),
            // 区块来去用的是全局那种上下文。 / Chunk arrivals use the global kind of context.
            (None, Access::Global(snapshot)) => snapshot.regions.clone().unwrap_or_default(),
            _ => return Err(Status::UNAVAILABLE),
        };
        let pos = |at: abi::BlockPos| BlockPos::new(at.x, at.y, at.z);
        Ok(index.touches(plugin, dim, pos(low), pos(high)))
    }

    fn island_time_left(&mut self) -> Result<u32, Status> {
        let deadline = self.facts()?.deadline;
        let deadline = deadline.ok_or_else(|| fail!(UNAVAILABLE, "no tick has begun yet"))?;
        let left = deadline.saturating_duration_since(Instant::now());
        // 主控落后时截止时间在过去，补刻时也不会多给。
        // The deadline lies in the past while the master is behind, and catching up gives no more.
        Ok(left.min(Duration::from_secs(1)).as_micros() as u32)
    }

    fn run_together(
        &mut self,
        players: &[abi::Uuid],
        delay: u32,
        receipt: Receipt,
    ) -> Result<(), Status> {
        let mut players = players.to_vec();
        players.sort_unstable_by_key(|uuid| (uuid.high, uuid.low));
        players.dedup();
        let work = Together {
            players,
            delay,
            receipt,
        };
        self.effects
            .push(GlobalEffect::PluginRegion(Request::Together(work)));
        Ok(())
    }
}

/// 两座岛合成一座：两边都写过的槽问插件怎么并，只有被并的那边写过的归接收岛，没登记的槽留
/// 接收岛的。
///
/// Two islands become one: slots both have written go to the plugin, those only the absorbed one
/// has written pass on, and unregistered slots keep the receiving island's value.
pub(crate) fn merge_values(kept: &EntityBridge, dropped: &EntityBridge) {
    let session = kept.session();
    for &merge in session.hooks.merges() {
        let key = (merge.plugin, merge.slot);
        let value = |bridge: &EntityBridge| bridge.state.lock().unwrap().slots.get(&key).cloned();
        let Some(theirs) = value(dropped) else {
            continue;
        };
        let merged = match value(kept) {
            Some(ours) => session.hooks.merge_slot(merge, &ours, &theirs),
            None => Some(theirs),
        };
        if let Some(merged) = merged {
            kept.state.lock().unwrap().slots.insert(key, merged);
        }
    }
}
