//! 插件只借用回调所属的岛，跨岛写经主控交付。 / Callbacks borrow their island; the master routes cross-island effects.
use crate::{
    chat, command::Commands, global_port::GlobalEffect, inbound::PlayerId, player::Player,
    region::Region,
};
use mc_bamboo_blocks::{
    BlockState,
    world::{UPDATE_ALL, World as BlockWorld},
};
use mc_bamboo_core::{BlockPos, DimId};
use mc_bamboo_plugin::{
    Context, Event, HookTable, Lease, Scheduled,
    abi::{self, Handle, Status},
};
use mc_bamboo_protocol::{packet::play::SystemChat, text::Component};
use std::{
    collections::BTreeMap,
    sync::{Arc, RwLock},
};

pub(crate) type Names = Arc<RwLock<Arc<BTreeMap<PlayerId, String>>>>;

pub(crate) struct Session {
    pub hooks: HookTable,
    pub commands: Option<Commands>,
    pub names: Option<Names>,
}

// 主控为命令临时拼岛时，上下文仍只拥有发起人的岛。
// A command may temporarily join islands, but its callback owns only the sender's island.
pub(crate) struct Ownership {
    chunks: Option<std::collections::HashSet<mc_bamboo_core::ChunkPos>>,
    players: std::collections::BTreeSet<PlayerId>,
}
impl Ownership {
    pub fn of(r: &Region) -> Self {
        Self {
            chunks: r
                .chunks
                .is_loaded_mode()
                .then(|| r.chunks.loaded_unordered().collect()),
            players: r.players.keys().copied().collect(),
        }
    }
    fn owns(&self, pos: BlockPos) -> bool {
        self.chunks
            .as_ref()
            .is_none_or(|set| set.contains(&pos.chunk()))
    }
}
pub(crate) struct IslandPlugins {
    pub session: Arc<Session>,
    pub lease: Option<Arc<Lease>>,
    pub effects: Vec<GlobalEffect>,
    pub owner: Option<Ownership>,
}
impl IslandPlugins {
    pub fn new(session: Arc<Session>) -> Box<Self> {
        Box::new(Self {
            session,
            lease: None,
            owner: None,
            effects: Vec::new(),
        })
    }
    pub fn blank(&self) -> Box<Self> {
        Self::new(self.session.clone())
    }
}

pub(crate) fn handle(id: PlayerId) -> Handle {
    u32::try_from(id.0).map_or(0, |v| u64::from(v) + 1)
}
fn player_id(handle: Handle) -> Option<PlayerId> {
    i32::try_from(handle.checked_sub(1)?).ok().map(PlayerId)
}
fn player_info(p: &Player, dim: DimId) -> abi::PlayerInfo {
    let (high, low) = p.uuid.as_u64_pair();
    let pos = p.position();
    abi::PlayerInfo {
        uuid: abi::Uuid { high, low },
        dimension: dim.index() as u64,
        x: pos.x,
        y: pos.y,
        z: pos.z,
        game_mode: p.game_mode as u8,
    }
}
fn position(pos: BlockPos) -> abi::BlockPos {
    abi::BlockPos {
        x: pos.x,
        y: pos.y,
        z: pos.z,
    }
}
fn checked_pos(pos: abi::BlockPos) -> Result<BlockPos, Status> {
    if pos.x.unsigned_abs() > 30_000_000 || pos.z.unsigned_abs() > 30_000_000 {
        return Err(Status::NOT_OWNED);
    }
    Ok(BlockPos::new(pos.x, pos.y, pos.z))
}

enum Access<'a, 'w> {
    Global,
    Island(&'a mut Region),
    Subject(&'a Player),
    Placing(
        &'a mut BlockWorld<'w>,
        DimId,
        &'a BTreeMap<PlayerId, String>,
    ),
}
pub(crate) struct Call<'a, 'w> {
    access: Access<'a, 'w>,
    now: i64,
    pub effects: Vec<GlobalEffect>,
}
impl Call<'_, '_> {
    pub fn global(now: i64) -> Self {
        Self {
            access: Access::Global,
            now,
            effects: Vec::new(),
        }
    }
}
fn inventory_index(slot: i32) -> Result<usize, Status> {
    match slot {
        0..=35 => Ok(crate::inventory::menu_slot(slot as usize)),
        36..=39 => Ok((44 - slot) as usize),
        40 => Ok(45),
        _ => Err(Status::INVALID),
    }
}

impl Call<'_, '_> {
    fn owned_region(&mut self, player: Handle) -> Result<(&mut Region, PlayerId), Status> {
        let id = player_id(player).ok_or(Status::NOT_OWNED)?;
        match &mut self.access {
            Access::Island(r)
                if r.players.contains_key(&id)
                    && r.plugins
                        .as_ref()
                        .and_then(|local| local.owner.as_ref())
                        .is_none_or(|owner| owner.players.contains(&id)) =>
            {
                Ok((r, id))
            }
            Access::Subject(p) if p.id == id => Err(Status::UNAVAILABLE),
            Access::Placing(world, ..) if world.level().player_view(id.0).is_some() => {
                Err(Status::UNAVAILABLE)
            }
            _ => Err(Status::NOT_OWNED),
        }
    }
}

impl Context for Call<'_, '_> {
    fn inventory_slot(&mut self, player: Handle, slot: i32) -> Result<abi::Item, Status> {
        let (region, id) = self.owned_region(player)?;
        let item = region.players[&id]
            .inventory
            .slots
            .get(inventory_index(slot)?)
            .ok_or(Status::INVALID)?;
        if item.is_empty() {
            return Ok(abi::Item::default());
        }
        Ok(abi::Item {
            id: item.item,
            count: item.count,
        })
    }

    fn set_inventory_slot(
        &mut self,
        player: Handle,
        slot: i32,
        value: abi::Item,
    ) -> Result<(), Status> {
        use mc_bamboo_protocol::item::ItemStack;
        let (region, id) = self.owned_region(player)?;
        let slot = inventory_index(slot)?;
        let p = region.players.get_mut(&id).ok_or(Status::NOT_OWNED)?;
        let current = p.inventory.slots.get_mut(slot).ok_or(Status::INVALID)?;
        if value.count < 0
            || !(0..mc_bamboo_data::items::ITEMS.len() as i32).contains(&value.id)
            || (value.id == mc_bamboo_data::items::AIR) != (value.count == 0)
        {
            return Err(Status::INVALID);
        }
        if current.item == value.id {
            if value.count > current.max_stack_size() {
                return Err(Status::INVALID);
            }
            if current.count == value.count {
                return Ok(());
            }
            current.count = value.count;
        } else {
            let new = ItemStack::new(value.id, value.count);
            if value.count > new.max_stack_size() {
                return Err(Status::INVALID);
            }
            *current = new;
        }
        crate::inventory::send_slot(p, &mut region.links, slot);
        Ok(())
    }

    fn player(&self, id: Handle) -> Result<(abi::PlayerInfo, &str), Status> {
        match &self.access {
            Access::Subject(p) => {
                (handle(p.id) == id).then(|| (player_info(p, p.dim), p.name.as_str()))
            }
            Access::Global => None,
            Access::Island(r) => player_id(id)
                .filter(|id| {
                    r.plugins
                        .as_ref()
                        .and_then(|p| p.owner.as_ref())
                        .is_none_or(|o| o.players.contains(id))
                })
                .and_then(|id| r.players.get(&id))
                .map(|p| (player_info(p, p.dim), p.name.as_str())),
            Access::Placing(world, dim, names) => player_id(id).and_then(|id| {
                let p = world.level().player_view(id.0)?;
                let (high, low) = uuid::Uuid::from_bytes(p.uuid?).as_u64_pair();
                let info = abi::PlayerInfo {
                    uuid: abi::Uuid { high, low },
                    dimension: dim.index() as u64,
                    x: p.position.x,
                    y: p.position.y,
                    z: p.position.z,
                    game_mode: p.game_mode as u8,
                };
                Some((info, names.get(&id)?.as_str()))
            }),
        }
        .ok_or(Status::NOT_OWNED)
    }
    fn message(&mut self, id: Handle, text: &str, json: bool) -> Status {
        let content = if json {
            let Ok(value) = serde_json::from_str(text) else {
                return Status::INVALID;
            };
            let Some(c) = mc_bamboo_protocol::components::text::checked_component(
                &mc_bamboo_nbt::json::json_to_tag(&value),
            ) else {
                return Status::INVALID;
            };
            c
        } else {
            Component::text(text)
        };
        let target = if id == 0 {
            None
        } else if let Some(p) = player_id(id) {
            Some(p)
        } else {
            return Status::INVALID;
        };
        if let (Access::Island(r), Some(p)) = (&mut self.access, target)
            && r.players.contains_key(&p)
        {
            chat::send_system_message(r, p, &content, false);
        } else {
            self.effects
                .push(GlobalEffect::PluginMessage { target, content });
        }
        Status::OK
    }
    fn read_block(&self, dim: Handle, pos: abi::BlockPos) -> Result<Handle, Status> {
        let pos = checked_pos(pos)?;
        match &self.access {
            Access::Island(r)
                if r.dim.index() as u64 == dim
                    && r.plugins
                        .as_ref()
                        .and_then(|p| p.owner.as_ref())
                        .is_none_or(|o| o.owns(pos))
                    && r.chunks.is_loaded(pos.chunk()) =>
            {
                r.chunks.block(pos).map(u64::from)
            }
            Access::Placing(w, d, _)
                if d.index() as u64 == dim
                    && w.level().chunk_is_loaded(pos.chunk())
                    && w.is_inside_build_height(pos.y) =>
            {
                Some(u64::from(w.block_state(pos).0))
            }
            Access::Subject(..) => return Err(Status::UNAVAILABLE),
            _ => None,
        }
        .ok_or(Status::NOT_OWNED)
    }
    fn write_block(&mut self, dim: Handle, pos: abi::BlockPos, state: Handle) -> Status {
        let Ok(pos) = checked_pos(pos) else {
            return Status::NOT_OWNED;
        };
        let Ok(id) = u32::try_from(state) else {
            return Status::INVALID;
        };
        if mc_bamboo_data::block_id_of_state(id).is_none() {
            return Status::INVALID;
        }
        match &mut self.access {
            Access::Island(r)
                if r.dim.index() as u64 == dim
                    && r.plugins
                        .as_ref()
                        .and_then(|p| p.owner.as_ref())
                        .is_none_or(|o| o.owns(pos))
                    && r.chunks.is_loaded(pos.chunk())
                    && r.chunks.height().contains(pos.y) =>
            {
                let (mut level, ticks) = r.block_level();
                let mut w = BlockWorld::new(&mut level, ticks);
                w.set_block(pos, BlockState(id), UPDATE_ALL);
                let effects = w.into_effects();
                crate::interaction::send_effects(r, None, &effects);
            }
            Access::Placing(w, d, _)
                if d.index() as u64 == dim
                    && w.level().chunk_is_loaded(pos.chunk())
                    && w.is_inside_build_height(pos.y) =>
            {
                w.set_block(pos, BlockState(id), UPDATE_ALL);
            }
            Access::Subject(..) => return Status::UNAVAILABLE,
            _ => return Status::NOT_OWNED,
        }
        Status::OK
    }
    fn find_block(&self, name: &str) -> Result<Handle, Status> {
        mc_bamboo_data::block_by_name(name)
            .map(|b| u64::from(b.default_state))
            .ok_or(Status::NOT_FOUND)
    }
    fn block_name(&self, state: Handle) -> Result<&str, Status> {
        let id = u32::try_from(state)
            .ok()
            .and_then(mc_bamboo_data::block_id_of_state)
            .ok_or(Status::NOT_FOUND)?;
        Ok(mc_bamboo_data::blocks::BLOCKS[id].name)
    }
    fn tick(&self) -> i64 {
        self.now
    }
    fn schedule(&mut self, task: Scheduled) -> Status {
        self.effects.push(GlobalEffect::PluginTask {
            at: self.now.saturating_add(i64::from(task.delay)),
            task,
        });
        Status::OK
    }
}

pub(crate) fn deliver(r: &mut Region, target: Option<PlayerId>, content: &Component) {
    if let Some(id) = target {
        chat::send_system_message(r, id, content, false);
        r.links.fan_out(|| {
            let content = content.clone();
            Arc::new(move |r| chat::send_system_message(r, id, &content, false))
        });
    } else {
        let frames = crate::links::encode_frames(&SystemChat {
            content,
            overlay: false,
        });
        chat::broadcast_system_message(r, &frames, None);
    }
}

fn scoped<R>(
    region: &mut Region,
    f: impl FnOnce(&Session, &mut Call<'_, '_>, Option<&Lease>) -> R,
) -> Option<R> {
    let local = region.plugins.as_ref()?;
    let session = local.session.clone();
    let lease = local.lease.clone();
    let mut call = Call {
        now: region.global.time.0,
        access: Access::Island(region),
        effects: Vec::new(),
    };
    let result = f(&session, &mut call, lease.as_deref());
    let effects = call.effects;
    if !effects.is_empty() {
        region.plugins.as_mut().unwrap().effects.extend(effects);
    }
    Some(result)
}
fn header<E: Event>() -> abi::EventHeader {
    abi::EventHeader {
        size: size_of::<E>() as u32,
        kind: E::KIND,
        flags: 0,
    }
}
fn dispatch<E: Event>(r: &mut Region, mut e: E) -> bool {
    scoped(r, |s, c, l| unsafe { s.hooks.dispatch(&mut e, c, l) });
    e.header().flags & abi::CANCELLED != 0
}
#[cold]
#[inline(never)]
pub(crate) fn join(r: &mut Region, id: PlayerId) {
    dispatch(
        r,
        abi::PlayerJoin {
            header: header::<abi::PlayerJoin>(),
            player: handle(id),
        },
    );
}
#[cold]
#[inline(never)]
pub(crate) fn quit(r: &mut Region, id: PlayerId) {
    dispatch(
        r,
        abi::PlayerQuit {
            header: header::<abi::PlayerQuit>(),
            player: handle(id),
        },
    );
}
#[cold]
#[inline(never)]
pub(crate) fn chat_event(r: &mut Region, id: PlayerId, s: &str) -> bool {
    dispatch(
        r,
        abi::PlayerChat {
            header: header::<abi::PlayerChat>(),
            player: handle(id),
            text: abi::Str::borrowed(s),
        },
    )
}
#[cold]
#[inline(never)]
pub(crate) fn preprocess(r: &mut Region, id: PlayerId, s: &str) -> bool {
    dispatch(
        r,
        abi::PlayerCommand {
            header: header::<abi::PlayerCommand>(),
            player: handle(id),
            text: abi::Str::borrowed(s),
        },
    )
}
#[cold]
#[inline(never)]
pub(crate) fn breaking(r: &mut Region, id: PlayerId, p: BlockPos, state: BlockState) -> bool {
    dispatch(
        r,
        abi::BlockBreak {
            header: header::<abi::BlockBreak>(),
            player: handle(id),
            dimension: r.dim.index() as u64,
            pos: position(p),
            previous: u64::from(state.0),
        },
    )
}

pub(crate) const USE_ON_CHECKS: u64 = (1 << abi::BLOCK_PLACE) | (1 << abi::BUCKET_EMPTY);
pub(crate) const USE_CHECKS: u64 = USE_ON_CHECKS | (1 << abi::BUCKET_FILL);

struct BlockUseDispatch<'a> {
    session: &'a Session,
    lease: Option<&'a Lease>,
    dim: DimId,
    now: i64,
    effects: Vec<GlobalEffect>,
}
impl BlockUseDispatch<'_> {
    fn allows<E: Event>(&mut self, world: &mut BlockWorld<'_>, mut event: E) -> bool {
        let names = self.session.names.as_ref().unwrap().read().unwrap().clone();
        let mut call = Call {
            access: Access::Placing(world, self.dim, &names),
            now: self.now,
            effects: Vec::new(),
        };
        unsafe {
            self.session
                .hooks
                .dispatch(&mut event, &mut call, self.lease)
        };
        self.effects.extend(call.effects);
        event.header().flags & abi::CANCELLED == 0
    }
}

#[cold]
#[inline(never)]
pub(crate) fn placing(
    r: &mut Region,
    id: PlayerId,
    actor: &mc_bamboo_blocks::Actor,
    hand: mc_bamboo_core::Hand,
    hit: Option<&mc_bamboo_blocks::BlockHit>,
    stack: &mc_bamboo_protocol::item::ItemStack,
) -> mc_bamboo_blocks::Outcome {
    let local = r.plugins.as_ref().unwrap();
    let session = local.session.clone();
    let lease = local.lease.clone();
    let dim = r.dim;
    let mask = r.hook_mask;
    let mut listener = BlockUseDispatch {
        session: &session,
        lease: lease.as_deref(),
        dim,
        now: r.global.time.0,
        effects: Vec::new(),
    };
    let (mut level, ticks) = r.block_level();
    let world = BlockWorld::new(&mut level, ticks);
    let item = stack.item;
    let bucket = mc_bamboo_blocks::fluid::bucket::Bucket::of(item);
    let outcome = if hit.is_none()
        && let Some(bucket) = bucket
    {
        mc_bamboo_blocks::use_bucket_with_check(
            world,
            actor,
            hand,
            bucket,
            Some(stack),
            |w, change| {
                let pos = position(change.pos);
                let previous = u64::from(change.previous.0);
                let proposed = u64::from(change.proposed.0);
                let player = handle(id);
                let dimension = dim.index() as u64;
                let hand = hand as u8;
                if item == mc_bamboo_data::items::BUCKET {
                    mask & (1 << abi::BUCKET_FILL) == 0
                        || listener.allows(
                            w,
                            abi::BucketFill {
                                header: header::<abi::BucketFill>(),
                                player,
                                dimension,
                                pos,
                                previous,
                                proposed,
                                item,
                                hand,
                            },
                        )
                } else {
                    mask & (1 << abi::BUCKET_EMPTY) == 0
                        || listener.allows(
                            w,
                            abi::BucketEmpty {
                                header: header::<abi::BucketEmpty>(),
                                player,
                                dimension,
                                pos,
                                previous,
                                proposed,
                                item,
                                hand,
                            },
                        )
                }
            },
        )
    } else {
        let may_place = |world: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState| {
            let previous = u64::from(world.block_state(pos).0);
            let pos = position(pos);
            let dimension = dim.index() as u64;
            let player = handle(id);
            if item == mc_bamboo_data::items::POWDER_SNOW_BUCKET
                && mask & (1 << abi::BUCKET_EMPTY) != 0
                && !listener.allows(
                    world,
                    abi::BucketEmpty {
                        header: header::<abi::BucketEmpty>(),
                        player,
                        dimension,
                        pos,
                        previous,
                        proposed: u64::from(state.0),
                        item,
                        hand: hand as u8,
                    },
                )
            {
                return false;
            }
            mask & (1 << abi::BLOCK_PLACE) == 0
                || listener.allows(
                    world,
                    abi::BlockPlace {
                        header: header::<abi::BlockPlace>(),
                        player,
                        dimension,
                        pos,
                        previous,
                        placed: u64::from(state.0),
                    },
                )
        };
        match hit {
            Some(hit) => mc_bamboo_blocks::use_item_on_with_placement_check(
                world,
                actor,
                hand,
                hit,
                Some(stack),
                |s| actor.may_build || crate::interaction::adventure::can_place_on(stack, s),
                may_place,
            ),
            None => mc_bamboo_blocks::use_item_with_placement_check(
                world,
                actor,
                hand,
                Some(stack),
                may_place,
            ),
        }
    };
    for effect in listener.effects {
        match effect {
            GlobalEffect::PluginMessage {
                target: Some(p),
                content,
            } if r.players.contains_key(&p) => chat::send_system_message(r, p, &content, false),
            other => r.plugins.as_mut().unwrap().effects.push(other),
        }
    }
    outcome
}

pub(crate) fn run_due(r: &mut Region) {
    let mut due = std::mem::take(&mut r.plugin_due);
    for (task, player) in due.drain(..) {
        scoped(r, |s, c, l| s.hooks.task(task, player, false, c, l));
    }
    r.plugin_due = due;
}
pub(crate) fn command(r: &mut Region, index: Option<usize>, source: PlayerId, args: &str) {
    if let Some(index) = index {
        scoped(r, |s, c, _| s.hooks.command(index, handle(source), args, c));
    } else if let Some(local) = &r.plugins {
        let ids = local
            .session
            .hooks
            .plugins()
            .iter()
            .map(|p| p.id())
            .collect::<Vec<_>>()
            .join(", ");
        crate::command::feedback::success(r, source, Component::text(ids), false);
    }
}

#[derive(Default)]
pub(crate) struct Timers {
    pub queue: std::collections::BTreeMap<(i64, u64), Scheduled>,
    serial: u64,
}
impl Timers {
    pub fn insert(&mut self, at: i64, task: Scheduled) {
        self.serial += 1;
        self.queue.insert((at, self.serial), task);
    }
}

#[cfg(test)]
mod dispatch_bench;

mod player_events;
pub(crate) use player_events::*;
