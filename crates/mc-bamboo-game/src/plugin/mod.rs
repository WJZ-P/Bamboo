//! 插件只借用回调所属的岛，跨岛写经主控交付。 / Callbacks borrow their island; the master routes cross-island effects.
use crate::{
    chat,
    command::{CommandWorld, Commands, command_world::Dims},
    global_port::GlobalEffect,
    inbound::PlayerId,
    player::Player,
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
    fail,
};
use mc_bamboo_protocol::text::Component;
use std::{collections::BTreeMap, sync::Arc};

pub(crate) struct Session {
    pub controls_used: std::sync::atomic::AtomicBool,
    /// 有插件给过飞行或侧栏。 / Some plugin granted flight or a sidebar.
    pub extras_used: std::sync::atomic::AtomicBool,
    pub hooks: HookTable,
    pub commands: Option<Arc<Commands>>,
    /// 全部权限节点和缺省等级：插件登记的在前，原版的在后。
    /// Every permission node with its default level, those of plugins first.
    pub nodes: Vec<(String, u8)>,
    pub roster: Arc<Roster>,
    pub blocks: Arc<blocks::Shared>,
    pub regions: regions::Shared,
}

impl Session {
    /// 伤害来源里攻击者的 UUID。玩家近战的来源只带编号：那个字段还管着掉落归属，空着有它自己
    /// 的意思，所以不在来源里补，交给插件时才按名单查。
    ///
    /// The attacker's UUID of a damage source. A player's melee source carries only the id:
    /// that field also decides who owns the drops, where empty means something of its own, so
    /// it is looked up on the roster here, on the way to plugins, and never filled in there.
    fn attacker_uuid(&self, source: &mc_bamboo_blocks::entity::mob::DamageSource) -> abi::Uuid {
        let known = source
            .attacker_uuid
            .or(source.owner_credit.filter(|_| source.attacker_is_player))
            .map(uuid::Uuid::from_bytes);
        let (high, low) = known
            .or_else(|| {
                let id = source.attacker.filter(|_| source.attacker_is_player)?;
                self.roster.uuid(PlayerId(id))
            })
            .unwrap_or_default()
            .as_u64_pair();
        abi::Uuid { high, low }
    }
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
mod block_events;
pub(crate) mod blocks;
pub(crate) use blocks::ghosts;
mod changes;
pub(crate) use changes::observe;
pub(crate) use stacks::{
    container_change, craft_result, prepare_result, window_click, window_close,
};
pub(crate) mod combat;
pub(crate) mod entities;
mod entity_events;
pub(crate) mod hiding;
mod persistent;
pub(crate) mod players;
pub(crate) use players::{PlayerExtras, Roster};
pub(crate) mod regions;
mod server;
pub(crate) use server::{
    Desk, Draft, Errand, Nodes, Notice, ServerChange, during_command, screens_notices, submit,
    typist,
};
mod stacks;
pub(crate) use entity_events::{
    EntityBridge, attack_entity, bind_borrowed_entities, bind_entities,
};

pub(crate) struct IslandPlugins {
    pub session: Arc<Session>,
    pub lease: Option<Arc<Lease>>,
    pub bridge: Arc<EntityBridge>,
    pub owner: Option<Ownership>,
    pub due: Vec<(mc_bamboo_plugin::Scheduled, u64)>,
    /// 主控这一刻交来的放模板的活。 / Structure work the master handed over this tick.
    pub placing: Vec<blocks::place::Work>,
    pub chunk_events: Vec<world_events::ChunkNotice>,
    /// 刚随区块读进来、带着插件数据的实体，这一刻开头通知。
    /// Entities just read with their chunk that carry plugin data, announced at the tick start.
    pub loaded: Vec<i32>,
    /// 等主控收走的 `teleport`。 / `teleport` requests waiting for the master.
    pub convoys: Vec<crate::world::convoy::Convoy>,
    // Guard against a ContainerOpen listener opening a second chest recursively.
    pub opening_chest: bool,
    /// 正在问 `WindowClose` 的窗口，最里层的在末尾。 / Windows inside `WindowClose`, innermost last.
    pub closing: Vec<crate::menu::window::Closing>,
    /// 这座岛正按哪一份区域表办事。 / The region table this island goes by.
    index: Arc<regions::Index>,
    /// 有插件只听自己区域里的区块来去：岛还没碰到区域时也得先记着。
    /// Some plugin hears chunk arrivals inside its regions only, so they are noted even before the
    /// island touches one.
    pub chunk_scopes: bool,
    changes: Option<Box<changes::Changes>>,
    cleaned: Vec<usize>,
    searches: (i64, u32),
    /// 当前慢回调统计窗已经过的刻数。 / Ticks into the current slow callback window.
    window: u32,
}
impl IslandPlugins {
    pub fn new(session: Arc<Session>) -> Box<Self> {
        let chunks =
            |scope: &mc_bamboo_plugin::ScopedHooks| scope.low & world_events::CHUNK_EVENTS != 0;
        Box::new(Self {
            chunk_scopes: session.hooks.scoped_hooks().iter().any(chunks),
            changes: changes::Changes::new(&session.hooks),
            cleaned: Vec::new(),
            searches: Default::default(),
            bridge: Arc::new(EntityBridge::new(session.clone())),
            session,
            lease: None,
            owner: None,
            due: Vec::new(),
            placing: Vec::new(),
            chunk_events: Vec::new(),
            loaded: Vec::new(),
            convoys: Vec::new(),
            opening_chest: false,
            closing: Vec::new(),
            index: Arc::default(),
            window: 0,
        })
    }
    pub fn blank(&self) -> Box<Self> {
        let mut blank = Self::new(self.session.clone());
        blank.index = self.index.clone();
        blank.bridge.set_index(self.index.clone());
        blank
    }
}

pub(crate) fn handle(id: PlayerId) -> Handle {
    u32::try_from(id.0).map_or(0, |v| u64::from(v) + 1)
}
fn player_id(handle: Handle) -> Option<PlayerId> {
    i32::try_from(handle.checked_sub(1)?).ok().map(PlayerId)
}
/// 这次回调里找不到这名玩家。 / This callback does not reach that player.
#[cold]
fn absent(player: Handle) -> Status {
    if player == 0 {
        fail!(
            NOT_OWNED,
            "handle 0 is no player; commands from the console come with it"
        )
    } else {
        fail!(
            NOT_OWNED,
            "player {player} is not on this island; use run_on_player"
        )
    }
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
    Global(GlobalSnapshot),
    Blocks(block_events::BlockAccess<'a, 'w>),
    Entity(abi::EntitySubject),
    Island(&'a mut Region),
    World(&'a mut CommandWorld<'w>),
    Subject(&'a Player, Option<block_events::Amount<'a>>),
    Placing(
        &'a mut BlockWorld<'w>,
        DimId,
        // 开始放置那一刻在线的人。 / Whoever was online as the placing began.
        &'a players::Online,
        // 发起放置的人。他被方块世界借走了，样子先抄一份。
        // Whoever is placing. The block world borrows them, so their view is copied beforehand.
        Option<(PlayerId, abi::PlayerView)>,
    ),
}
pub(crate) mod chat_format;
pub(crate) mod permissions;

#[derive(Default)]
pub(crate) struct GlobalSnapshot {
    scoreboard: Arc<crate::scoreboard::Scoreboard>,
    bosses: Option<Arc<crate::scoreboard::boss::PluginBars>>,
    permissions: Option<permissions::View>,
    facts: regions::Facts,
    /// 不在岛上的上下文才带着，岛上的从岛桥拿。
    /// Only contexts away from an island carry it; islands use their bridge.
    session: Option<Arc<Session>>,
    regions: Option<Arc<regions::Index>>,
}

impl GlobalSnapshot {
    pub(crate) fn from_global(global: &crate::global::Global) -> Self {
        Self {
            scoreboard: global.scoreboard().clone(),
            bosses: global.boss_bars().plugin_snapshot(),
            permissions: global.permission_view(),
            facts: global.plugin_facts(),
            session: global.plugin_session.clone(),
            regions: global.plugin_regions.clone(),
        }
    }

    pub(crate) fn from_view(view: &crate::global::GlobalView) -> Self {
        Self {
            scoreboard: view.scoreboard.clone(),
            bosses: view.plugin_boss_bars.clone(),
            permissions: view.plugin_permissions.clone(),
            facts: regions::Facts::of(view),
            session: None,
            regions: view.plugin_regions.clone(),
        }
    }
}

pub(crate) struct Call<'a, 'w> {
    local: Option<&'a EntityBridge>,
    access: Access<'a, 'w>,
    now: i64,
    chat: Option<&'a mut chat_format::Changes>,
    damage: Option<combat::Fight<'a>>,
    stacks: Option<stacks::EventStacks<'a>>,
    server: Option<Box<server::Edits>>,
    pub effects: Vec<GlobalEffect>,
}
impl<'a> Call<'a, '_> {
    fn damage_edit(&mut self) -> Result<&mut combat::DamageEdit, Status> {
        self.damage
            .as_mut()
            .and_then(combat::Fight::damage_edit)
            .ok_or(Status::UNAVAILABLE)
    }
}
impl Call<'_, '_> {
    pub fn global(now: i64, snapshot: GlobalSnapshot) -> Self {
        Self {
            local: None,
            access: Access::Global(snapshot),
            now,
            chat: None,
            server: None,
            damage: None,
            stacks: None,
            effects: Vec::new(),
        }
    }
}
pub(crate) fn inventory_index(slot: i32) -> Result<usize, Status> {
    match slot {
        0..=35 => Ok(crate::inventory::menu_slot(slot as usize)),
        36..=39 => Ok((44 - slot) as usize),
        40 => Ok(45),
        _ => Err(Status::INVALID),
    }
}

/// 玩家也认生物装备那套编号：98 是正拿着的那一格，99 副手，100–103 靴、裤、甲、盔。
/// Players also take the mob equipment ids: 98 is the slot in hand, 99 the off hand and
/// 100-103 the boots, leggings, chestplate and helmet.
fn player_slot(player: &Player, slot: i32) -> Result<usize, Status> {
    inventory_index(match slot {
        abi::EQUIP_MAIN_HAND => i32::from(player.inventory.selected),
        abi::EQUIP_OFF_HAND => 40,
        abi::EQUIP_FEET..=abi::EQUIP_HEAD => slot - abi::EQUIP_FEET + 36,
        _ => slot,
    })
}

impl Call<'_, '_> {
    /// 玩家或实体，两种句柄共用一套编号。 / A player or an entity; both share one numbering.
    fn living_holder(
        &mut self,
        target: Handle,
    ) -> Result<(&mut Region, crate::command::select::Target), Status> {
        use crate::command::select::Target;
        if self.owned_region(target).is_ok() {
            let (r, id) = self.owned_region(target)?;
            return Ok((r, Target::Player(id)));
        }
        let (r, id) = self.entity_owner(target)?;
        combat::public_mob(r, id)?;
        Ok((r, Target::World(id)))
    }

    /// 句柄是不是此刻在线的玩家，不管在哪座岛。编造的编号和已经离开的人都不算。
    /// Whether the handle is a player online right now, on any island. Made-up handles and
    /// players who left are not.
    fn online(&self, player: Handle) -> Result<PlayerId, Status> {
        player_id(player)
            // 问不到名单时当作在线，照旧交给送信的那边。
            // Without a roster assume so and leave it to the delivery, as before.
            .filter(|&id| self.roster().is_none_or(|roster| roster.is_online(id)))
            .ok_or_else(|| fail!(NOT_OWNED, "player {player} is not online"))
    }

    fn owned_region(&mut self, player: Handle) -> Result<(&mut Region, PlayerId), Status> {
        let id = player_id(player).ok_or_else(|| absent(player))?;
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
            Access::World(world) => {
                let region = world.holder_mut(crate::command::select::Target::Player(id));
                region
                    .players
                    .contains_key(&id)
                    .then_some((region, id))
                    .ok_or(Status::NOT_OWNED)
            }
            Access::Entity(_) => Err(Status::UNAVAILABLE),
            Access::Blocks(b) if b.world.level().player_view(id.0).is_some() => {
                Err(Status::UNAVAILABLE)
            }
            Access::Subject(p, _) if p.id == id => Err(Status::UNAVAILABLE),
            Access::Placing(world, ..) if world.level().player_view(id.0).is_some() => {
                Err(Status::UNAVAILABLE)
            }
            _ => Err(Status::NOT_OWNED),
        }
    }
}

fn dimension(value: Handle) -> Result<DimId, Status> {
    usize::try_from(value)
        .ok()
        .and_then(DimId::from_index)
        .ok_or(Status::NOT_OWNED)
}

pub(crate) fn with_world(
    world: &mut CommandWorld<'_>,
    work: impl FnOnce(&mut Call<'_, '_>),
) -> Vec<GlobalEffect> {
    let local = world.plugins.as_ref().map(|plugin| plugin.bridge.clone());
    let mut ctx = Call {
        local: local.as_deref(),
        now: world.global.time.0,
        access: Access::World(world),
        chat: None,
        server: None,
        damage: None,
        stacks: None,
        effects: Vec::new(),
    };
    work(&mut ctx);
    ctx.effects
}

pub(crate) mod context;
mod display;
mod entity_api;
mod environment;
mod navigation;
mod visibility;
pub(crate) use environment::WorldChange;
pub(crate) use visibility::Hidden;
mod island_state;
mod queries;
mod ray;
pub(crate) mod suggestions;
mod world_api;
pub(crate) mod world_events;

pub(crate) fn deliver(r: &mut Region, target: Option<PlayerId>, content: &Component) {
    if let Some(id) = target {
        chat::send_system_message(r, id, content, false);
        r.links.fan_out(|| {
            let content = content.clone();
            Arc::new(move |r| chat::send_system_message(r, id, &content, false))
        });
    } else {
        let frames = crate::chat::system_frames(content);
        chat::broadcast_system_message(r, &frames, None);
    }
}

pub(crate) fn scoped<R>(
    region: &mut Region,
    f: impl FnOnce(&Session, &mut Call<'_, '_>, Option<&Lease>) -> R,
) -> Option<R> {
    scoped_with_chat(region, None, f)
}
fn scoped_with_chat<R>(
    region: &mut Region,
    chat: Option<&mut chat_format::Changes>,
    f: impl FnOnce(&Session, &mut Call<'_, '_>, Option<&Lease>) -> R,
) -> Option<R> {
    scoped_with(region, chat, None, f)
}
fn scoped_with<R>(
    region: &mut Region,
    chat: Option<&mut chat_format::Changes>,
    stacks: Option<stacks::EventStacks<'_>>,
    f: impl FnOnce(&Session, &mut Call<'_, '_>, Option<&Lease>) -> R,
) -> Option<R> {
    let local = region.plugins.as_ref()?;
    let session = local.session.clone();
    let lease = local.lease.clone();
    let bridge = local.bridge.clone();
    let mut call = Call {
        local: Some(&bridge),
        now: region.global.time.0,
        access: Access::Island(region),
        chat,
        server: None,
        damage: None,
        stacks,
        effects: Vec::new(),
    };
    let result = f(&session, &mut call, lease.as_deref());
    let effects = call.effects;
    if !effects.is_empty() {
        region.plugins.as_ref().unwrap().bridge.append(effects);
    }
    Some(result)
}
pub(crate) fn advertise_channels(region: &mut Region, player: PlayerId) {
    if let Some(local) = &region.plugins {
        local.session.hooks.advertise_channels(|bytes| {
            if let Ok(packet) =
                mc_bamboo_protocol::packet::play::CustomPayload::new("minecraft:register", bytes)
            {
                region.links.send(player, &packet);
            }
        });
    }
}

pub(crate) fn payload(region: &mut Region, player: PlayerId, channel: &str, data: &[u8]) {
    if matches!(channel, "minecraft:register" | "minecraft:unregister") {
        let (Some(local), Some(p), Ok(names)) = (
            &region.plugins,
            region.players.get_mut(&player),
            str::from_utf8(data),
        ) else {
            return;
        };
        for name in names.split('\0') {
            if !local.session.hooks.channel_owners(name).is_empty() {
                if channel == "minecraft:register" {
                    p.plugin_channels.insert(name.to_owned());
                } else {
                    p.plugin_channels.remove(name);
                }
            }
        }
    } else {
        scoped(region, |s, ctx, lease| {
            s.hooks
                .plugin_message(handle(player), channel, data, ctx, lease)
        });
    }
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
/// 玩家离开时有没有插件要知道。 / Whether any plugin wants to know about players leaving.
pub(crate) fn hears_quits(r: &Region) -> bool {
    r.hook_mask & (1 << abi::PLAYER_QUIT) != 0
        || r.extended_hooks.contains(abi::PLAYER_KICK)
        || r.extended_hooks.contains(abi::REGION_CROSS)
}
#[cold]
#[inline(never)]
pub(crate) fn quit(r: &mut Region, id: PlayerId) {
    if r.extended_hooks.contains(abi::REGION_CROSS) {
        regions::leave_regions(r, id);
    }
    if let Some(player) = r.players.get_mut(&id) {
        player.presence.go();
    }
    if r.extended_hooks.contains(abi::PLAYER_KICK)
        && let Some(body) = r.links.take_kick_reason(id)
    {
        dispatch(
            r,
            abi::PlayerKick {
                header: header::<abi::PlayerKick>(),
                player: handle(id),
                reason: abi::Bytes::borrowed(&body),
            },
        );
    }
    if r.hook_mask & (1 << abi::PLAYER_QUIT) != 0 {
        dispatch(
            r,
            abi::PlayerQuit {
                header: header::<abi::PlayerQuit>(),
                player: handle(id),
            },
        );
    }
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

/// 按格子跟着玩家走的两个事件，见 [`crossing`]。
/// The two events that follow players cell by cell; see [`crossing`].
pub(crate) const STEPS: mc_bamboo_plugin::HookMask =
    (1 << abi::MOVE_BLOCK) | (1 << abi::MOVE_CHUNK);

pub(crate) const USE_CHECKS: mc_bamboo_plugin::HookMask =
    (1 << abi::BLOCK_PLACE) | (1 << abi::BUCKET_EMPTY) | (1 << abi::BUCKET_FILL);

struct BlockUseDispatch<'a> {
    bridge: &'a EntityBridge,
    session: &'a Session,
    lease: Option<&'a Lease>,
    dim: DimId,
    now: i64,
    view: Option<(PlayerId, abi::PlayerView)>,
    effects: Vec<GlobalEffect>,
}
impl BlockUseDispatch<'_> {
    fn allows_bucket(
        &mut self,
        w: &mut BlockWorld<'_>,
        change: mc_bamboo_blocks::fluid::bucket::BucketChange,
        id: PlayerId,
        hand: mc_bamboo_core::Hand,
        item: i32,
        mask: mc_bamboo_plugin::HookMask,
    ) -> bool {
        let fill = item == mc_bamboo_data::items::BUCKET;
        let pos = position(change.pos);
        let previous = u64::from(change.previous.0);
        let proposed = u64::from(change.proposed.0);
        let player = handle(id);
        let dimension = self.dim.index() as u64;
        let hand = hand as u8;
        if fill {
            mask & (1 << abi::BUCKET_FILL) == 0
                || self.allows(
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
                || self.allows(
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
    }
    fn allows<E: Event>(&mut self, world: &mut BlockWorld<'_>, mut event: E) -> bool {
        let roster = self.session.roster.snapshot();
        let mut call = Call {
            local: Some(self.bridge),
            access: Access::Placing(world, self.dim, &roster, self.view),
            now: self.now,
            chat: None,
            server: None,
            damage: None,
            stacks: None,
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
    // Block hit and permission to try the held item if the block passes. None for air use.
    hit: Option<(&mc_bamboo_blocks::BlockHit, bool)>,
    stack: &mc_bamboo_protocol::item::ItemStack,
) -> mc_bamboo_blocks::Outcome {
    let mask = r.hook_mask;
    let dim = r.dim;
    with_block_dispatch(r, id, |world, listener| {
        let item = stack.item;
        let bucket = mc_bamboo_blocks::fluid::bucket::Bucket::of(item);
        if hit.is_none()
            && let Some(bucket) = bucket
        {
            mc_bamboo_blocks::use_bucket_with_check(
                world,
                actor,
                hand,
                bucket,
                Some(stack),
                |w, change| listener.allows_bucket(w, change, id, hand, item, mask),
            )
        } else {
            let may_place = |listener: &mut BlockUseDispatch,
                             world: &mut BlockWorld<'_>,
                             pos: BlockPos,
                             state: BlockState| {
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
                Some((hit, may_use)) => mc_bamboo_blocks::interact::use_item_on_with_checks(
                    world,
                    actor,
                    hand,
                    hit,
                    stack,
                    |_| may_use,
                    |w, write| match write {
                        mc_bamboo_blocks::interact::ItemOnWrite::Place(pos, state) => {
                            may_place(listener, w, pos, state)
                        }
                        mc_bamboo_blocks::interact::ItemOnWrite::Bucket(change) => {
                            listener.allows_bucket(w, change, id, hand, item, mask)
                        }
                    },
                ),
                None => mc_bamboo_blocks::use_item_with_placement_check(
                    world,
                    actor,
                    hand,
                    Some(stack),
                    |w, pos, state| may_place(listener, w, pos, state),
                ),
            }
        }
    })
}

fn with_block_dispatch<T>(
    r: &mut Region,
    actor: PlayerId,
    work: impl FnOnce(BlockWorld<'_>, &mut BlockUseDispatch<'_>) -> T,
) -> T {
    let local = r.plugins.as_ref().unwrap();
    let session = local.session.clone();
    let lease = local.lease.clone();
    let dim = r.dim;
    let bridge = local.bridge.clone();
    let mut listener = BlockUseDispatch {
        bridge: &bridge,
        session: &session,
        lease: lease.as_deref(),
        dim,
        now: r.global.time.0,
        view: r
            .players
            .get(&actor)
            .map(|p| (actor, players::view(p, session.roster.latency(actor)))),
        effects: Vec::new(),
    };
    let (mut level, ticks) = r.block_level();
    let world = BlockWorld::new(&mut level, ticks);
    let result = work(world, &mut listener);
    for effect in listener.effects {
        match effect {
            GlobalEffect::PluginMessage {
                target: Some(p),
                content,
            } if r.players.contains_key(&p) => chat::send_system_message(r, p, &content, false),
            GlobalEffect::PluginDeliver { target, task } if r.players.contains_key(&target) => {
                task(r);
            }
            other => r.plugins.as_ref().unwrap().bridge.append(vec![other]),
        }
    }
    result
}

thread_local! {
    /// 这条线程上抽中的插件回调花了多久，按装载序。主控线程用它估自己那份插件耗时。
    /// Sampled plugin callback time on this thread, by load order. The master thread estimates
    /// its own share of plugin time from it.
    static THREAD_CHARGES: std::cell::RefCell<Vec<u64>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn charge_thread(plugin: usize, nanos: u64) {
    THREAD_CHARGES.with_borrow_mut(|charges| {
        if charges.len() <= plugin {
            charges.resize(plugin + 1, 0);
        }
        charges[plugin] += nanos;
    });
}

/// 取走这条线程上攒下的抽样，换算成每刻耗时；每 [`mc_bamboo_plugin::TIMING_SAMPLE`] 次抽一次。
/// Take this thread's samples as time per tick; one call in
/// [`mc_bamboo_plugin::TIMING_SAMPLE`] is sampled.
pub(crate) fn take_thread_estimates(
    hooks: &mc_bamboo_plugin::HookTable,
    ticks: u32,
) -> Vec<crate::lag::Named> {
    let scale = mc_bamboo_plugin::TIMING_SAMPLE as f64 * 1e-6 / f64::from(ticks.max(1));
    let charges = THREAD_CHARGES.take();
    let mut list: Vec<crate::lag::Named> = hooks
        .plugins()
        .iter()
        .zip(charges)
        .map(|(plugin, nanos)| crate::lag::Named {
            name: plugin.id().to_owned(),
            ms: nanos as f64 * scale,
        })
        .filter(|named| named.ms >= 1.0)
        .collect();
    list.sort_by(|a, b| b.ms.total_cmp(&a.ms));
    list
}

pub(crate) fn run_due(r: &mut Region) {
    blocks::place::run(r);
    let Some(local) = &mut r.plugins else { return };
    if !local.loaded.is_empty() {
        entities::announce_loaded(r);
    }
    let Some(local) = &mut r.plugins else { return };
    if local.due.is_empty() {
        return;
    }
    let mut due = std::mem::take(&mut local.due);
    for (task, player) in due.drain(..) {
        if let mc_bamboo_plugin::Target::Entity(id) = task.target {
            let uuid = uuid::Uuid::from_u64_pair(id.high, id.low);
            if r.entities
                .uid_by_uuid(uuid.as_bytes())
                .map(|uid| handle(PlayerId(uid)))
                != Some(player)
            {
                if let Some(local) = &r.plugins {
                    local.bridge.append(vec![GlobalEffect::PluginTask {
                        at: r.global.time.0,
                        task,
                    }]);
                }
                continue;
            }
        }
        scoped(r, |s, c, l| s.hooks.task(task, player, false, c, l));
    }
    r.plugins.as_mut().unwrap().due = due;
}
/// 插件没做成时，执行的人看到的和官方命令内部出错一样。
/// A failed plugin command reads to its sender like an official command's internal error.
pub(crate) fn command_result(status: Status) -> Result<(), crate::command::feedback::CommandFail> {
    if status == Status::OK {
        Ok(())
    } else {
        Err(crate::command::feedback::fail("command.failed"))
    }
}

pub(crate) fn command(
    r: &mut Region,
    index: Option<usize>,
    source: PlayerId,
    args: &str,
) -> Result<(), crate::command::feedback::CommandFail> {
    if let Some(index) = index {
        let sender = typist(r, source);
        let status = during_command(source, || {
            scoped(r, |s, c, _| s.hooks.command(index, sender, args, c))
        });
        command_result(status.unwrap_or(Status::OK))?;
    } else if let Some(local) = &r.plugins {
        let ids = local
            .session
            .hooks
            .plugins()
            .iter()
            .enumerate()
            .map(|(index, plugin)| {
                // 占了哪些原版命令的短名，服主在这里看得到。
                // Which vanilla names a plugin took over is visible to the server owner here.
                let hooks = &local.session.hooks;
                let taken = hooks.overridden().filter(|&(_, owner)| owner == index);
                let taken: Vec<_> = taken.map(|(name, _)| format!("/{name}")).collect();
                if taken.is_empty() {
                    plugin.id().to_owned()
                } else {
                    format!("{} ({})", plugin.id(), taken.join(" "))
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        crate::command::feedback::success(r, source, Component::text(ids), false);
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Timers {
    pub queue: std::collections::BTreeMap<(i64, u64), Scheduled>,
    /// 这一刻到点、还没分给各岛的；收包时关服也要给它们交代。
    /// Due this tick and not yet given to islands; a shutdown during inbound settles these too.
    pub due: Vec<((i64, u64), Scheduled)>,
    pub entity_searches:
        std::collections::BTreeMap<u64, Vec<(mc_bamboo_world::director::RegionId, u64)>>,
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

mod inventory_events;
pub(crate) use inventory_events::*;
