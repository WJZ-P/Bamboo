use super::*;
use mc_bamboo_blocks::{
    block_hooks::{self, BlockChange},
    entity::hooks::{self, BlockHooks, EntityEvent, EntityHooks, Subject},
};
use std::sync::{
    Mutex,
    atomic::{AtomicI64, AtomicU32, AtomicU64, Ordering},
};

/// 还没 [`EntityBridge::set_identity`] 的岛（蓝本岛、测试里直接建的家岛）：日志按所在维度的家岛记。
/// An island without an identity yet; logs name its dimension's home island.
const NO_IDENTITY: u32 = u32::MAX;

/// 日志里的岛名：维度路径加维度里的编号，编号 0 写成 `home`，例如 `overworld/home`、`the_nether/3`。
///
/// An island's name in logs: dimension path and local id, 0 as `home`, such as
/// `overworld/home` or `the_nether/3`.
pub(crate) struct IslandLabel(pub(crate) u32);

impl IslandLabel {
    /// 记下的岛编号；没有时用 `dim` 的家岛。 / The stored id, or `dim`'s home island.
    fn of(stored: u32, dim: DimId) -> Self {
        Self(match stored {
            NO_IDENTITY => crate::island::home_of(dim),
            id => id,
        })
    }
}

impl std::fmt::Display for IslandLabel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let dim = crate::island::dim_of(self.0).path();
        match self.0 & ((1 << crate::island::DIM_SHIFT) - 1) {
            0 => write!(f, "{dim}/home"),
            local => write!(f, "{dim}/{local}"),
        }
    }
}

pub(crate) struct EntityBridge {
    session: Arc<Session>,
    now: AtomicI64,
    global: Mutex<GlobalSnapshot>,
    // 首次查询租约也处在事件分发路径上。 / The first lease lookup is on the dispatch path too.
    lease: parking_lot::Mutex<Option<Arc<Lease>>>,
    effects: Mutex<Vec<GlobalEffect>>,
    pub(super) state: Mutex<super::island_state::IslandState>,
    /// 本窗里各插件抽中回调的自身耗时之和，按装载序。 / Sampled time per plugin this window.
    charges: Box<[AtomicU64]>,
    /// 这座岛的区域表，给 `listen_in` 筛事件。 / This island's region table, filtering `listen_in`.
    index: parking_lot::RwLock<Arc<super::regions::Index>>,
    island: AtomicU32,
}
impl EntityBridge {
    pub(super) fn new(session: Arc<Session>) -> Self {
        Self {
            charges: session
                .hooks
                .plugins()
                .iter()
                .map(|_| AtomicU64::new(0))
                .collect(),
            index: Default::default(),
            island: AtomicU32::new(NO_IDENTITY),
            session,
            now: AtomicI64::new(0),
            global: Mutex::default(),
            lease: Default::default(),
            effects: Mutex::default(),
            state: Mutex::default(),
        }
    }
    pub(super) fn session(&self) -> &Arc<Session> {
        &self.session
    }
    pub(super) fn index(&self) -> Arc<super::regions::Index> {
        self.index.read().clone()
    }
    pub(super) fn set_index(&self, index: Arc<super::regions::Index>) {
        *self.index.write() = index;
    }
    pub(super) fn charge(&self, plugin: usize, nanos: u64) {
        if let Some(sum) = self.charges.get(plugin) {
            sum.fetch_add(nanos, Ordering::Relaxed);
        }
    }
    /// 结一窗：各插件的和记进剖析器，交给慢回调判定，然后清零。
    /// Close a window: record each plugin's sum, judge it, then clear it.
    fn close_window(&self, profiler: &mut crate::profiler::Profiler, dim: DimId) {
        let island = IslandLabel::of(self.island.load(Ordering::Relaxed), dim);
        let hooks = &self.session.hooks;
        for (index, (sum, plugin)) in self.charges.iter().zip(hooks.plugins()).enumerate() {
            let sampled = sum.swap(0, Ordering::Relaxed);
            profiler.record_plugin_window(index, plugin.id(), sampled);
            hooks.note_window(index, &island, sampled);
        }
    }
    pub(super) fn lease(&self) -> Option<Arc<Lease>> {
        self.lease.lock().clone()
    }
    pub(super) fn now(&self) -> i64 {
        self.now.load(Ordering::Relaxed)
    }

    pub(crate) fn set_tick(&self, view: &crate::global::GlobalView) {
        self.now.store(view.time.0, Ordering::Relaxed);
        *self.global.lock().unwrap() = GlobalSnapshot::from_view(view);
    }

    pub(super) fn with_global<T>(&self, read: impl FnOnce(&GlobalSnapshot) -> T) -> T {
        read(&self.global.lock().unwrap())
    }
    pub(crate) fn set_lease(&self, lease: Arc<Lease>) {
        *self.lease.lock() = Some(lease);
    }
    pub(crate) fn append(&self, effects: Vec<GlobalEffect>) {
        if !effects.is_empty() {
            self.effects.lock().unwrap().extend(effects);
        }
    }
    pub(crate) fn take(&self) -> Vec<GlobalEffect> {
        std::mem::take(&mut *self.effects.lock().unwrap())
    }
    pub(crate) fn set_identity(&self, seed: i64, id: u32) {
        self.island.store(id, Ordering::Relaxed);
        self.state.lock().unwrap().set_identity(seed, id);
    }
    pub(super) fn random(&self, plugin: usize) -> Result<u64, Status> {
        let id = self
            .session
            .hooks
            .plugins()
            .get(plugin)
            .ok_or(Status::INVALID)?
            .id();
        Ok(self.state.lock().unwrap().random(plugin, id))
    }
    pub(crate) fn sweep_attack(&self, dim: DimId, player: PlayerId, target: Subject) -> bool {
        let target = subject(dim, target);
        self.dispatch(
            self,
            target,
            abi::PlayerAttackEntity {
                header: header::<abi::PlayerAttackEntity>(),
                player: handle(player),
                subject: target,
            },
        )
    }
    pub(super) fn dispatch<E: Event>(
        &self,
        owner: &EntityBridge,
        subject: abi::EntitySubject,
        event: E,
    ) -> bool {
        self.dispatch_with_damage(owner, subject, event, None)
    }
    fn hurt(
        &self,
        owner: &EntityBridge,
        subject: abi::EntitySubject,
        source: &mc_bamboo_blocks::entity::mob::DamageSource,
        mut amount: f32,
        reply: Option<&std::cell::Cell<f32>>,
        weapon: hooks::Weapon<'_>,
    ) -> bool {
        let mut edit = combat::DamageEdit::new(&self.session, source, amount, reply.is_some());
        let info = edit.info;
        let veto = self.dispatch_with_damage(
            owner,
            subject,
            abi::EntityHurt {
                header: header::<abi::EntityHurt>(),
                player: if source.attacker_is_player {
                    info.attacker
                } else {
                    0
                },
                subject,
                attacker: info.attacker,
                attacker_uuid: info.attacker_uuid,
                amount,
                damage_type: info.damage_type,
            },
            Some(combat::Fight::damage(&mut edit, weapon)),
        );
        if veto || edit.apply(&mut amount) {
            return true;
        }
        if let Some(reply) = reply {
            reply.set(amount)
        }
        false
    }
    fn dispatch_with_damage<E: Event>(
        &self,
        owner: &EntityBridge,
        subject: abi::EntitySubject,
        mut e: E,
        damage: Option<combat::Fight<'_>>,
    ) -> bool {
        let to = |_: usize, _: &mut E| true;
        self.dispatch_fight(owner, subject, &mut e, damage, to)
    }
    /// `to` 在交给每个监听器之前改它那一份，让后来的看到已经采纳的。
    /// `to` edits each listener's copy first, so later ones see what was accepted.
    fn dispatch_fight<E: Event>(
        &self,
        owner: &EntityBridge,
        subject: abi::EntitySubject,
        e: &mut E,
        damage: Option<combat::Fight<'_>>,
        to: impl Fn(usize, &mut E) -> bool,
    ) -> bool {
        let lease = owner.lease();
        let mut ctx = Call {
            local: Some(owner),
            access: Access::Entity(subject),
            now: owner.now.load(Ordering::Relaxed),
            chat: None,
            server: None,
            damage,
            stacks: None,
            effects: Vec::new(),
        };
        unsafe {
            self.session
                .hooks
                .dispatch_to(to, e, &mut ctx, lease.as_deref());
        }
        self.append(ctx.effects);
        e.header().flags & abi::CANCELLED != 0
    }
}
type Lent = Vec<(
    std::collections::BTreeSet<mc_bamboo_core::ChunkPos>,
    Arc<EntityBridge>,
)>;
struct Bound {
    others: Lent,
    dim: DimId,
    bridge: Arc<EntityBridge>,
    /// 不在 `others` 的区块上的事件算哪个岛的：平时就是 `bridge`，见 [`bind_visited`]。
    /// Whose an event outside the chunks of `others` is: normally `bridge`; see [`bind_visited`].
    owner: Arc<EntityBridge>,
}
pub(crate) fn bind_entities(r: &mut Region) {
    bind(r, None, Vec::new());
}
pub(crate) fn bind_borrowed_entities(r: &mut Region, others: Lent) {
    bind(r, None, others);
}
/// 主控的帽子（连同家的 `IslandPlugins`）换到了这块地上：回调要做的事仍交给家的桥，事件算
/// `owner`（这块地自己的桥）的，和把这块地拼进家里时一样。
///
/// The master's hat, home's `IslandPlugins` included, moved onto this ground: what callbacks ask
/// for still goes to home's bridge and events belong to `owner`, the ground's own bridge, as
/// when the ground is joined into home.
pub(crate) fn bind_visited(r: &mut Region, owner: Arc<EntityBridge>) {
    bind(r, Some(owner), Vec::new());
}
fn bind(r: &mut Region, owner: Option<Arc<EntityBridge>>, others: Lent) {
    super::block_log::bind(r);
    let Some(local) = &r.plugins else { return };
    // 按岛自己的监听位：只在区域里听的，别的岛不受影响。
    // By the island's own bits, so listeners bounded by regions leave other islands alone.
    let listens = |kind: u16| {
        if kind < 128 {
            r.hook_mask & (1 << kind) != 0
        } else {
            r.extended_hooks.contains(kind)
        }
    };
    let mut mask = 0;
    for (kind, bit) in [
        (abi::ENTITY_RIDE, hooks::RIDE),
        (abi::TARGET_CHANGE, hooks::TARGET),
        (abi::PROJECTILE_HIT, hooks::HIT),
        (abi::ENTITY_TAME, hooks::TAME),
        (abi::ENTITY_BREED, hooks::BREED),
        (abi::ENTITY_SPAWN, hooks::SPAWN),
        (abi::ENTITY_REMOVE, hooks::REMOVE),
        (abi::ENTITY_HURT, hooks::HURT | hooks::WEAPON),
        (abi::ENTITY_DEATH, hooks::DEATH | hooks::WEAPON),
        (abi::EXPLOSION_PRIME, hooks::PRIME),
        (abi::ENTITY_PICKUP_ITEM, hooks::PICKUP),
        (abi::ENTITY_TELEPORT, hooks::TELEPORT),
        (abi::ENTITY_UNLEASH, hooks::UNLEASH),
        (abi::ENTITY_POTION_EFFECT, hooks::POTION),
        (abi::ENTITY_KNOCKBACK, hooks::KNOCKBACK),
        (abi::ENTITY_DROP_ITEM, hooks::DROP_ITEM),
        (abi::ENTITY_TOGGLE_GLIDE, hooks::GLIDE),
        (abi::ENTITY_TOGGLE_SWIM, hooks::SWIM),
        (abi::PIGLIN_BARTER, hooks::BARTER),
        (abi::VILLAGER_CAREER_CHANGE, hooks::CAREER),
        (abi::VILLAGER_ACQUIRE_TRADE, hooks::ACQUIRE),
        (abi::VILLAGER_REPLENISH_TRADE, hooks::REPLENISH),
        (abi::HORSE_JUMP, hooks::JUMP),
        (abi::PLAYER_READY_ARROW, hooks::READY_ARROW),
        (abi::PLAYER_VELOCITY, hooks::VELOCITY),
        (abi::ENTITY_ENTER_LOVE_MODE, hooks::LOVE),
        (abi::ENTITY_SPELL_CAST, hooks::SPELL),
        (abi::SHEEP_DYE_WOOL, hooks::DYE),
        (abi::SHEEP_REGROW_WOOL, hooks::REGROW),
        (abi::SLIME_SPLIT, hooks::SPLIT),
        (abi::CREEPER_POWER, hooks::CHARGE),
        (abi::PIG_ZAP, hooks::ZAP),
        (abi::STRIDER_TEMPERATURE_CHANGE, hooks::TEMPERATURE),
        (abi::BAT_TOGGLE_SLEEP, hooks::REST),
        (abi::POTION_SPLASH, hooks::SPLASH),
        (abi::LINGERING_POTION_SPLASH, hooks::LINGERING),
        (abi::AREA_EFFECT_CLOUD_APPLY, hooks::CLOUD),
        (abi::EXP_BOTTLE, hooks::BOTTLE),
        (abi::FIREWORK_EXPLODE, hooks::FIREWORK),
        (abi::ENTITY_COMBUST, hooks::COMBUST),
        (abi::ITEM_DESPAWN, hooks::ITEM_DESPAWN),
        (abi::ITEM_MERGE, hooks::ITEM_MERGE),
        (abi::ENTITY_RESURRECT, hooks::RESURRECT),
        (abi::PLAYER_FISH, hooks::FISH),
        (abi::ENTITY_DAMAGED, hooks::DAMAGED | hooks::WEAPON),
        (abi::ENTITY_DROPS, hooks::DROPS),
        (abi::PLAYER_HURT, hooks::WEAPON),
    ] {
        if listens(kind) {
            mask |= bit;
        }
    }
    let mut blocks = 0;
    for (kind, bit) in [
        (abi::BLOCK_EXPLODE, block_hooks::EXPLODE),
        (abi::PISTON_MOVE, block_hooks::PISTON),
        (abi::FLUID_FLOW, block_hooks::FLOW),
        (abi::BLOCK_BURN, block_hooks::BURN),
        (abi::FIRE_SPREAD, block_hooks::IGNITE),
        (abi::BLOCK_GROW, block_hooks::GROW),
        (abi::BLOCK_SPREAD, block_hooks::SPREAD),
        (abi::LEAVES_DECAY, block_hooks::DECAY),
        (abi::BLOCK_FORM, block_hooks::FORM),
        (abi::BLOCK_FADE, block_hooks::FADE),
        (abi::ENTITY_CHANGE_BLOCK, block_hooks::ENTITY_CHANGE),
        (abi::BLOCK_FERTILIZE, block_hooks::FERTILIZE),
        (abi::MOISTURE_CHANGE, block_hooks::MOISTURE),
        (abi::SPONGE_ABSORB, block_hooks::SPONGE),
        (abi::CAULDRON_LEVEL_CHANGE, block_hooks::CAULDRON),
        (abi::BLOCK_TELEPORT, block_hooks::TELEPORT),
        (abi::BLOCK_IGNITE, block_hooks::IGNITE_SOURCE),
        (abi::TNT_PRIME, block_hooks::PRIME),
        (abi::STRUCTURE_GROW, block_hooks::STRUCTURE),
        (abi::FLUID_LEVEL_CHANGE, block_hooks::LEVEL),
        (abi::BLOCK_DISPENSE, block_hooks::DISPENSE),
        (abi::FURNACE_BURN, block_hooks::FUEL),
        (abi::BLOCK_COOK, block_hooks::COOK),
        (abi::BREW, block_hooks::BREW),
        (abi::INVENTORY_MOVE_ITEM, block_hooks::MOVE),
        (abi::INVENTORY_SEARCH, block_hooks::SEARCH),
        (abi::PLAYER_OPEN_SIGN, block_hooks::OPEN_SIGN),
        (abi::PLAYER_LEASH_ENTITY, block_hooks::LEASH),
        (abi::PLAYER_UNLEASH_ENTITY, block_hooks::UNLEASH),
        (abi::ENTITY_INTERACT, block_hooks::TRIGGER),
        (abi::PLAYER_ITEM_FRAME_CHANGE, block_hooks::FRAME),
        (abi::PLAYER_NAME_ENTITY, block_hooks::NAME),
        (abi::ENTITY_PLACE, block_hooks::PLACE_ENTITY),
        (abi::PLAYER_FLOWER_POT_MANIPULATE, block_hooks::FLOWER_POT),
        (abi::NOTE_PLAY, block_hooks::NOTE),
        (abi::BELL_RING, block_hooks::BELL),
        (abi::BLOCK_RECEIVE_GAME_EVENT, block_hooks::RECEIVE),
        (abi::BLOCK_EXP, block_hooks::EXP),
        (abi::PORTAL_CREATE, block_hooks::PORTAL),
        (abi::BLOCK_DROP_ITEM, block_hooks::DROP),
        (abi::COOK_START, block_hooks::COOK_START),
        (abi::FURNACE_EXTRACT, block_hooks::EXTRACT),
        (abi::BREWING_FUEL, block_hooks::BREW_FUEL),
        (abi::INVENTORY_PICKUP_ITEM, block_hooks::PICKUP),
        (abi::BLOCK_DISPENSE_ARMOR, block_hooks::EQUIP),
        (abi::BLOCK_SHEAR_ENTITY, block_hooks::SHEAR),
        (abi::CRAFTER_CRAFT, block_hooks::CRAFT),
        (abi::COMPOST_ITEM, block_hooks::COMPOST),
        (abi::SPAWNER_SPAWN, block_hooks::SPAWNER),
        (abi::BEACON_EFFECT, block_hooks::BEACON),
        (abi::BLOCK_DISPENSE_LOOT, block_hooks::LOOT),
        (abi::VAULT_CHANGE_STATE, block_hooks::VAULT),
        (abi::ENTITY_RECEIVE_GAME_EVENT, block_hooks::ENTITY_RECEIVE),
        (abi::BLOCK_DAMAGE, block_hooks::DAMAGE),
        (abi::BLOCK_DAMAGE_ABORT, block_hooks::DAMAGE_ABORT),
        (abi::BLOCK_CAN_BUILD, block_hooks::CAN_BUILD),
        (abi::PLAYER_HARVEST_BLOCK, block_hooks::HARVEST),
        (abi::PLAYER_SHEAR_ENTITY, block_hooks::PLAYER_SHEAR),
        (abi::PLAYER_FISH, block_hooks::FISH),
        (abi::PLAYER_BED_ENTER, block_hooks::BED_ENTER),
        (abi::PLAYER_BED_LEAVE, block_hooks::BED_LEAVE),
        (abi::EXPLOSION_PRIME, block_hooks::EXPLOSION_PRIME),
        (abi::ENTITY_PORTAL, block_hooks::ENTITY_PORTAL),
        (abi::PLAYER_ITEM_DAMAGE, block_hooks::ITEM_DAMAGE),
        (abi::PLAYER_ITEM_BREAK, block_hooks::ITEM_BREAK),
    ] {
        if listens(kind) {
            blocks |= bit;
        }
    }
    local.bridge.set_tick(&r.global);
    r.entities.hooks = if mask == 0 && blocks == 0 {
        EntityHooks::default()
    } else {
        EntityHooks::new(
            mask,
            Arc::new(Bound {
                others,
                dim: r.dim,
                owner: owner.unwrap_or_else(|| local.bridge.clone()),
                bridge: local.bridge.clone(),
            }),
        )
        .with_blocks(blocks)
    };
}
pub(super) fn subject(dim: DimId, event: Subject) -> abi::EntitySubject {
    let (high, low) = uuid::Uuid::from_bytes(event.uuid).as_u64_pair();
    let pos = event.position;
    abi::EntitySubject {
        entity: handle(PlayerId(event.uid)),
        uuid: abi::Uuid { high, low },
        entity_type: event.kind,
        location: abi::Location {
            dimension: dim.index() as u64,
            x: pos.x,
            y: pos.y,
            z: pos.z,
        },
    }
}
pub(super) fn mob_effect(
    e: &mc_bamboo_blocks::entity::mob::effects::EffectInstance,
) -> abi::MobEffect {
    abi::MobEffect {
        id: e.effect,
        duration: e.duration,
        amplifier: e.amplifier as u8,
        ambient: e.ambient.into(),
        particles: e.visible.into(),
        icon: e.show_icon.into(),
    }
}
pub(super) fn attacker_uuid(id: Option<[u8; 16]>) -> abi::Uuid {
    let (high, low) = uuid::Uuid::from_bytes(id.unwrap_or_default()).as_u64_pair();
    abi::Uuid { high, low }
}
impl BlockHooks for Bound {
    fn block_change(&self, world: &BlockWorld<'_>, change: BlockChange<'_>) -> bool {
        let chunk = change.anchor().chunk();
        let owner = self
            .others
            .iter()
            .find(|(chunks, _)| chunks.contains(&chunk))
            .map_or(&self.owner, |(_, bridge)| bridge);
        self.bridge.block_change(owner, world, self.dim, change)
    }
    fn entity_event(&self, e: Subject, event: EntityEvent<'_>) -> bool {
        self.attack_event(e, event, &|| None)
    }
    fn attack_event(&self, e: Subject, event: EntityEvent<'_>, weapon: hooks::Weapon<'_>) -> bool {
        let subject = subject(self.dim, e);
        let hooks = &self.bridge;
        let owner = self
            .others
            .iter()
            .find(|(chunks, _)| chunks.contains(&BlockPos::containing(e.position).chunk()))
            .map_or(&self.owner, |(_, bridge)| bridge);
        match event {
            EntityEvent::Tame(player, uuid) => hooks.dispatch(
                owner,
                subject,
                abi::EntityTame {
                    header: header::<abi::EntityTame>(),
                    subject,
                    player: player.map_or(0, |uid| handle(PlayerId(uid))),
                    owner_uuid: attacker_uuid(Some(uuid)),
                },
            ),
            EntityEvent::Breed(parents) => hooks.dispatch(
                owner,
                subject,
                abi::EntityBreed {
                    header: header::<abi::EntityBreed>(),
                    subject,
                    player: 0,
                    parent: parents.map_or(0, |(uid, _)| handle(PlayerId(uid))),
                    partner: parents.map_or(0, |(_, uid)| handle(PlayerId(uid))),
                },
            ),
            EntityEvent::ProjectileHit(target, pos, face) => hooks.dispatch_with_damage(
                owner,
                subject,
                abi::ProjectileHit {
                    header: header::<abi::ProjectileHit>(),
                    subject,
                    player: 0,
                    target: target.map_or(0, |id| handle(PlayerId(id))),
                    pos: position(pos),
                    face: face.map_or(-1, |f| f as i32),
                },
                Some(combat::Fight::weapon(weapon)),
            ),
            EntityEvent::Ride(rider, vehicle, mounting, reason) => hooks.dispatch(
                owner,
                subject,
                abi::EntityRide {
                    header: header::<abi::EntityRide>(),
                    player: if rider < mc_bamboo_blocks::entity::FIRST_ENTITY_ID {
                        handle(PlayerId(rider))
                    } else {
                        0
                    },
                    rider: handle(PlayerId(rider)),
                    vehicle: handle(PlayerId(vehicle)),
                    mounting: u8::from(mounting),
                    can_cancel: u8::from(reason == hooks::RideReason::Voluntary),
                    reason: match reason {
                        hooks::RideReason::Voluntary => abi::RIDE_VOLUNTARY,
                        hooks::RideReason::VehicleRemoved => abi::RIDE_VEHICLE_REMOVED,
                        hooks::RideReason::PassengerRemoved => abi::RIDE_PASSENGER_REMOVED,
                        hooks::RideReason::Dimension => abi::RIDE_DIMENSION,
                        hooks::RideReason::Other => abi::RIDE_OTHER,
                    },
                },
            ),
            EntityEvent::Target(previous, proposed) => hooks.dispatch(
                owner,
                subject,
                abi::TargetChange {
                    header: header::<abi::TargetChange>(),
                    player: 0,
                    subject,
                    previous: previous.map_or(0, |uid| handle(PlayerId(uid))),
                    proposed: proposed.map_or(0, |uid| handle(PlayerId(uid))),
                },
            ),
            EntityEvent::Spawn(reason) => hooks.dispatch(
                owner,
                subject,
                abi::EntitySpawn {
                    header: header::<abi::EntitySpawn>(),
                    player: 0,
                    subject,
                    reason: match reason {
                        hooks::SpawnReason::HatchedEgg | hooks::SpawnReason::Other => {
                            abi::SPAWN_OTHER
                        }
                        hooks::SpawnReason::Natural => abi::SPAWN_NATURAL,
                        hooks::SpawnReason::Spawner => abi::SPAWN_SPAWNER,
                        hooks::SpawnReason::Offspring(_, _) | hooks::SpawnReason::Breeding => {
                            abi::SPAWN_BREEDING
                        }
                        hooks::SpawnReason::SpawnEgg => abi::SPAWN_SPAWN_EGG,
                        hooks::SpawnReason::Conversion => abi::SPAWN_CONVERSION,
                        hooks::SpawnReason::Summon => abi::SPAWN_SUMMON,
                        hooks::SpawnReason::Command => abi::SPAWN_COMMAND,
                        hooks::SpawnReason::Drop => abi::SPAWN_DROP,
                        hooks::SpawnReason::Projectile => abi::SPAWN_PROJECTILE,
                    },
                },
            ),
            EntityEvent::Remove(reason) => hooks.dispatch(
                owner,
                subject,
                abi::EntityRemove {
                    header: header::<abi::EntityRemove>(),
                    player: 0,
                    subject,
                    reason: match reason {
                        hooks::RemoveReason::Other => abi::REMOVE_OTHER,
                        hooks::RemoveReason::Death => abi::REMOVE_DEATH,
                        hooks::RemoveReason::Despawn => abi::REMOVE_DESPAWN,
                        hooks::RemoveReason::Bucket => abi::REMOVE_BUCKET,
                        hooks::RemoveReason::Merge => abi::REMOVE_MERGE,
                        hooks::RemoveReason::Conversion => abi::REMOVE_CONVERSION,
                        hooks::RemoveReason::Command => abi::REMOVE_COMMAND,
                    },
                },
            ),
            EntityEvent::Hurt(s, amount) => hooks.hurt(owner, subject, s, amount, None, weapon),
            EntityEvent::LivingHurt(s, amount) => {
                hooks.hurt(owner, subject, s, amount.get(), Some(amount), weapon)
            }
            EntityEvent::ExplosionPrime(power, fire) => hooks.dispatch(
                owner,
                subject,
                abi::ExplosionPrime {
                    header: header::<abi::ExplosionPrime>(),
                    source: subject.entity,
                    source_type: subject.entity_type,
                    location: subject.location,
                    power,
                    fire: u8::from(fire),
                },
            ),
            EntityEvent::Pickup(item, stack) => hooks.dispatch(
                owner,
                subject,
                abi::EntityPickupItem {
                    header: header::<abi::EntityPickupItem>(),
                    subject,
                    item: handle(PlayerId(item)),
                    item_id: stack.item,
                    count: stack.count,
                },
            ),
            EntityEvent::Potion(change) => {
                use hooks::PotionChange;
                let (action, previous, proposed) = match change {
                    PotionChange::Apply(old, new) => (
                        if old.is_some() {
                            abi::POTION_UPDATE
                        } else {
                            abi::POTION_ADD
                        },
                        old,
                        Some(new),
                    ),
                    PotionChange::Remove(old) => (abi::POTION_REMOVE, Some(old), None),
                    PotionChange::Clear(old) => (abi::POTION_CLEAR, Some(old), None),
                    PotionChange::Expire(old) => (abi::POTION_EXPIRE, Some(old), None),
                    PotionChange::Restore(old, new) => (abi::POTION_RESTORE, Some(old), Some(new)),
                };
                let absent = abi::MobEffect {
                    id: -1,
                    duration: 0,
                    amplifier: 0,
                    ambient: 0,
                    particles: 0,
                    icon: 0,
                };
                hooks.dispatch(
                    owner,
                    subject,
                    abi::EntityPotionEffect {
                        header: header::<abi::EntityPotionEffect>(),
                        subject,
                        action,
                        previous: previous.map_or(absent, mob_effect),
                        proposed: proposed.map_or(absent, mob_effect),
                    },
                )
            }
            EntityEvent::ReadyArrow(hand, weapon, ammo, count) => hooks.dispatch(
                owner,
                subject,
                abi::PlayerReadyArrow {
                    header: header::<abi::PlayerReadyArrow>(),
                    player: subject.entity,
                    hand: hand as u8,
                    weapon,
                    ammo,
                    count,
                },
            ),
            EntityEvent::Velocity(v) => hooks.dispatch_fight(
                owner,
                subject,
                &mut abi::PlayerVelocity {
                    header: header::<abi::PlayerVelocity>(),
                    player: subject.entity,
                    ..Default::default()
                },
                Some(combat::Fight::edit(combat::FightEdit::Vector(v, None))),
                |_, e| {
                    let v = v.get();
                    (e.x, e.y, e.z) = (v.x, v.y, v.z);
                    true
                },
            ),
            EntityEvent::FlowerPot(pos, previous, current, planting) => hooks.dispatch(
                owner,
                subject,
                abi::PlayerFlowerPotManipulate {
                    header: header::<abi::PlayerFlowerPotManipulate>(),
                    player: subject.entity,
                    dimension: subject.location.dimension,
                    pos: position(pos),
                    previous: u64::from(previous),
                    current: u64::from(current),
                    planting: planting.into(),
                },
            ),
            EntityEvent::Knockback(strength, v) => hooks.dispatch_fight(
                owner,
                subject,
                &mut abi::EntityKnockback {
                    header: header::<abi::EntityKnockback>(),
                    subject,
                    strength,
                    ..Default::default()
                },
                Some(combat::Fight::edit(combat::FightEdit::Vector(v, None))),
                |_, e| {
                    let v = v.get();
                    (e.x, e.y, e.z) = (v.x, v.y, v.z);
                    true
                },
            ),
            EntityEvent::Damaged(s, hit) => hooks.dispatch_with_damage(
                owner,
                subject,
                entities::damaged(
                    &hooks.session,
                    entities::data_target(subject.entity, false),
                    s,
                    hit,
                ),
                Some(combat::Fight::weapon(weapon)),
            ),
            EntityEvent::DropItem(stack) => hooks.dispatch(
                owner,
                subject,
                abi::EntityDropItem {
                    header: header::<abi::EntityDropItem>(),
                    subject,
                    item_id: stack.item,
                    count: stack.count,
                },
            ),
            EntityEvent::Glide(enabled) => hooks.dispatch(
                owner,
                subject,
                abi::EntityToggleGlide {
                    header: header::<abi::EntityToggleGlide>(),
                    subject,
                    enabled: u8::from(enabled),
                },
            ),
            EntityEvent::Swim(enabled) => hooks.dispatch(
                owner,
                subject,
                abi::EntityToggleSwim {
                    header: header::<abi::EntityToggleSwim>(),
                    subject,
                    enabled: u8::from(enabled),
                },
            ),
            EntityEvent::Splash(shooter, potion) => hooks.dispatch(
                owner,
                subject,
                abi::PotionSplash {
                    header: header::<abi::PotionSplash>(),
                    subject,
                    owner: shooter.map_or(0, |id| handle(PlayerId(id))),
                    potion,
                },
            ),
            EntityEvent::Lingering(shooter, potion) => hooks.dispatch(
                owner,
                subject,
                abi::LingeringPotionSplash {
                    header: header::<abi::LingeringPotionSplash>(),
                    subject,
                    owner: shooter.map_or(0, |id| handle(PlayerId(id))),
                    potion,
                },
            ),
            EntityEvent::Cloud(target, radius) => hooks.dispatch(
                owner,
                subject,
                abi::AreaEffectCloudApply {
                    header: header::<abi::AreaEffectCloudApply>(),
                    subject,
                    target: handle(PlayerId(target)),
                    radius,
                },
            ),
            EntityEvent::Bottle(experience) => hooks.dispatch(
                owner,
                subject,
                abi::ExpBottle {
                    header: header::<abi::ExpBottle>(),
                    subject,
                    experience,
                },
            ),
            EntityEvent::Firework(shooter) => hooks.dispatch(
                owner,
                subject,
                abi::FireworkExplode {
                    header: header::<abi::FireworkExplode>(),
                    subject,
                    owner: shooter.map_or(0, |id| handle(PlayerId(id))),
                },
            ),
            EntityEvent::Dye(actor, previous, proposed) => hooks.dispatch(
                owner,
                subject,
                abi::SheepDyeWool {
                    header: header::<abi::SheepDyeWool>(),
                    subject,
                    player: actor.map_or(0, |id| handle(PlayerId(id))),
                    previous,
                    proposed,
                },
            ),
            EntityEvent::Regrow => hooks.dispatch(
                owner,
                subject,
                abi::SheepRegrowWool {
                    header: header::<abi::SheepRegrowWool>(),
                    subject,
                },
            ),
            EntityEvent::Split(size, count) => hooks.dispatch(
                owner,
                subject,
                abi::SlimeSplit {
                    header: header::<abi::SlimeSplit>(),
                    subject,
                    size,
                    count,
                },
            ),
            EntityEvent::Charge(bolt) => hooks.dispatch(
                owner,
                subject,
                abi::CreeperPower {
                    header: header::<abi::CreeperPower>(),
                    subject,
                    bolt: handle(PlayerId(bolt)),
                },
            ),
            EntityEvent::Zap(bolt) => hooks.dispatch(
                owner,
                subject,
                abi::PigZap {
                    header: header::<abi::PigZap>(),
                    subject,
                    bolt: handle(PlayerId(bolt)),
                },
            ),
            EntityEvent::Temperature(cold) => hooks.dispatch(
                owner,
                subject,
                abi::StriderTemperatureChange {
                    header: header::<abi::StriderTemperatureChange>(),
                    subject,
                    cold: u8::from(cold),
                },
            ),
            EntityEvent::Rest(resting) => hooks.dispatch(
                owner,
                subject,
                abi::BatToggleSleep {
                    header: header::<abi::BatToggleSleep>(),
                    subject,
                    resting: u8::from(resting),
                },
            ),
            EntityEvent::Barter(stacks) => hooks.dispatch(
                owner,
                subject,
                abi::PiglinBarter {
                    header: header::<abi::PiglinBarter>(),
                    subject,
                    stacks,
                },
            ),
            EntityEvent::Career(previous, proposed) => hooks.dispatch(
                owner,
                subject,
                abi::VillagerCareerChange {
                    header: header::<abi::VillagerCareerChange>(),
                    subject,
                    previous,
                    proposed,
                },
            ),
            EntityEvent::Acquire(offer) => hooks.dispatch(
                owner,
                subject,
                abi::VillagerAcquireTrade {
                    header: header::<abi::VillagerAcquireTrade>(),
                    subject,
                    cost: offer.base_cost_a.item,
                    result: offer.result.item,
                    count: offer.result.count,
                    uses: offer.uses,
                    max_uses: offer.max_uses,
                },
            ),
            EntityEvent::Replenish(offer) => hooks.dispatch(
                owner,
                subject,
                abi::VillagerReplenishTrade {
                    header: header::<abi::VillagerReplenishTrade>(),
                    subject,
                    cost: offer.base_cost_a.item,
                    result: offer.result.item,
                    count: offer.result.count,
                    uses: offer.uses,
                    max_uses: offer.max_uses,
                },
            ),
            EntityEvent::Jump(rider, scale) => hooks.dispatch(
                owner,
                subject,
                abi::HorseJump {
                    header: header::<abi::HorseJump>(),
                    subject,
                    rider: handle(PlayerId(rider)),
                    scale,
                },
            ),
            EntityEvent::Love(player) => hooks.dispatch(
                owner,
                subject,
                abi::EntityEnterLoveMode {
                    header: header::<abi::EntityEnterLoveMode>(),
                    subject,
                    player: handle(PlayerId(player)),
                    ticks: 600,
                },
            ),
            EntityEvent::Spell(spell) => hooks.dispatch(
                owner,
                subject,
                abi::EntitySpellCast {
                    header: header::<abi::EntitySpellCast>(),
                    subject,
                    spell,
                },
            ),
            EntityEvent::Unleash(holder, reason) => hooks.dispatch(
                owner,
                subject,
                abi::EntityUnleash {
                    header: header::<abi::EntityUnleash>(),
                    subject,
                    holder: holder.map_or(0, |uid| handle(PlayerId(uid))),
                    reason: match reason {
                        hooks::UnleashReason::Invalid => abi::UNLEASH_INVALID,
                        hooks::UnleashReason::Distance => abi::UNLEASH_DISTANCE,
                        hooks::UnleashReason::Timeout => abi::UNLEASH_TIMEOUT,
                    },
                },
            ),
            EntityEvent::Teleport(to) => hooks.dispatch(
                owner,
                subject,
                abi::EntityTeleport {
                    header: header::<abi::EntityTeleport>(),
                    subject,
                    to: abi::Location {
                        x: to.x,
                        y: to.y,
                        z: to.z,
                        ..subject.location
                    },
                },
            ),
            EntityEvent::Combust(cause, combuster, ticks) => hooks.dispatch(
                owner,
                subject,
                abi::EntityCombust {
                    header: header::<abi::EntityCombust>(),
                    subject,
                    combuster: combuster.map_or(0, |uid| handle(PlayerId(uid))),
                    ticks,
                    cause: match cause {
                        hooks::CombustCause::Sun => abi::COMBUST_SUN,
                        hooks::CombustCause::Fire => abi::COMBUST_FIRE,
                        hooks::CombustCause::Lava => abi::COMBUST_LAVA,
                        hooks::CombustCause::Arrow => abi::COMBUST_ARROW,
                        hooks::CombustCause::Enchantment => abi::COMBUST_ENCHANTMENT,
                        hooks::CombustCause::Fireball => abi::COMBUST_FIREBALL,
                        hooks::CombustCause::Zombie => abi::COMBUST_ZOMBIE,
                        hooks::CombustCause::Lightning => abi::COMBUST_LIGHTNING,
                        hooks::CombustCause::Projectile => abi::COMBUST_PROJECTILE,
                        hooks::CombustCause::WitherSkeleton => abi::COMBUST_WITHER_SKELETON,
                        hooks::CombustCause::Dragon => abi::COMBUST_DRAGON,
                    },
                },
            ),
            EntityEvent::Fish(player, hand, state) => hooks.dispatch(
                owner,
                subject,
                abi::PlayerFish {
                    header: header::<abi::PlayerFish>(),
                    player: handle(PlayerId(player)),
                    hook: subject.entity,
                    caught: 0,
                    dimension: subject.location.dimension,
                    state: state as u8,
                    hand: hand as u8,
                },
            ),
            EntityEvent::ItemDespawn(stack) => hooks.dispatch(
                owner,
                subject,
                abi::ItemDespawn {
                    header: header::<abi::ItemDespawn>(),
                    subject,
                    item_id: stack.item,
                    count: stack.count,
                },
            ),
            EntityEvent::ItemMerge(target, stack, target_count) => hooks.dispatch(
                owner,
                subject,
                abi::ItemMerge {
                    header: header::<abi::ItemMerge>(),
                    subject,
                    target: handle(PlayerId(target)),
                    item_id: stack.item,
                    count: stack.count,
                    target_count,
                },
            ),
            EntityEvent::Resurrect(protection) => {
                let mut header = header::<abi::EntityResurrect>();
                let (hand, item_id) = match protection {
                    Some((hand, item)) => (hand as u8, item),
                    None => {
                        header.flags |= abi::CANCELLED;
                        (abi::RESURRECT_NO_HAND, 0)
                    }
                };
                hooks.dispatch(
                    owner,
                    subject,
                    abi::EntityResurrect {
                        header,
                        subject,
                        player: if e.kind == mc_bamboo_data::registries::entity_type::PLAYER {
                            subject.entity
                        } else {
                            0
                        },
                        hand,
                        item_id,
                    },
                )
            }
            EntityEvent::Death(s) => {
                let attacker = s.attacker.map_or(0, |uid| handle(PlayerId(uid)));
                hooks.dispatch_with_damage(
                    owner,
                    subject,
                    abi::EntityDeath {
                        header: header::<abi::EntityDeath>(),
                        player: if s.attacker_is_player { attacker } else { 0 },
                        subject,
                        attacker,
                        attacker_uuid: hooks.session.attacker_uuid(s),
                        damage_type: s.kind.registry_id().unwrap_or(0),
                    },
                    Some(combat::Fight::weapon(weapon)),
                )
            }
        }
    }
}
/// 玩家要打一个目标：实体、末影龙的分体（算龙本身）或别的玩家。返回真时这一下不打。
/// A player is about to hit an entity, a dragon part (reported as the dragon) or another
/// player. True cancels the hit.
#[cold]
#[inline(never)]
pub(crate) fn attack_entity(r: &mut Region, id: PlayerId, target: i32) -> bool {
    let entity = r.entities.public_at(target).or_else(|| {
        let (owner, _) = mc_bamboo_blocks::entity::mob::ender_dragon::part_owner(target, |id| {
            r.entities.public_at(id).map(|row| row.is_ender_dragon())
        })?;
        r.entities.public_at(owner)
    });
    let Some(target) = entity.map(Subject::published).or_else(|| {
        let player = r.players.get(&PlayerId(target))?;
        Some(player.entity_subject())
    }) else {
        return false;
    };
    let e = abi::PlayerAttackEntity {
        header: header::<abi::PlayerAttackEntity>(),
        player: handle(id),
        subject: subject(r.dim, target),
    };
    dispatch(r, e)
}

impl super::IslandPlugins {
    /// 岛每开一刻数一次，满 [`mc_bamboo_plugin::SLOW_WINDOW`] 刻结一窗。
    /// Count one island tick; close a window every [`mc_bamboo_plugin::SLOW_WINDOW`] ticks.
    pub(crate) fn count_tick(&mut self, profiler: &mut crate::profiler::Profiler, dim: DimId) {
        self.window += 1;
        if self.window >= mc_bamboo_plugin::SLOW_WINDOW {
            self.window = 0;
            self.bridge.close_window(profiler, dim);
        }
    }
}

#[cfg(test)]
mod label_tests {
    use super::*;

    #[test]
    fn bridge_first_lease_read_and_replacement_do_not_allocate() {
        let hooks = mc_bamboo_plugin::noop();
        let bridge = EntityBridge::new(Arc::new(Session {
            controls_used: Default::default(),
            extras_used: Default::default(),
            reads: Default::default(),
            files: Default::default(),
            roster: super::super::Roster::new(),
            regions: super::super::regions::Shared::new(&hooks, None),
            hooks,
            commands: None,
            nodes: Vec::new(),
            blocks: Arc::new(super::super::blocks::Shared::new(
                Default::default(),
                super::super::Roster::new(),
            )),
        }));
        let first = Arc::new(Lease::default());
        let second = Arc::new(Lease::default());
        let (_, count) = crate::alloc_count::allocations(|| {
            assert!(bridge.lease().is_none());
            bridge.set_lease(first.clone());
            let old = bridge.lease().unwrap();
            bridge.set_lease(second.clone());
            assert!(Arc::ptr_eq(&old, &first));
            assert!(Arc::ptr_eq(&bridge.lease().unwrap(), &second));
        });
        assert_eq!(count, 0);
    }

    #[test]
    fn islands_are_named_by_dimension_and_local_id() {
        let name = |stored, dim| IslandLabel::of(stored, dim).to_string();
        assert_eq!(name(0, DimId::Overworld), "overworld/home");
        assert_eq!(name(NO_IDENTITY, DimId::Nether), "the_nether/home");
        let third = crate::island::home_of(DimId::End) | 3;
        assert_eq!(name(third, DimId::Overworld), "the_end/3");
    }
}
