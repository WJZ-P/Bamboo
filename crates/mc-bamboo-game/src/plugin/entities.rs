//! 1.4 的实体数据、伤害、射线、传送、骑乘，以及战斗和死亡事件。
//!
//! 1.4 entity data, damage, rays, teleports and riding, and the combat and death events.
use super::{combat::FightEdit, entity_api::block_world, *};
use crate::{
    command::{damage, data_source, ride, select::Target, summon},
    player::PlayerMap,
    player_hurt::HurtParts,
    world::convoy::Convoy,
};
use mc_bamboo_blocks::entity::{
    Entities, FIRST_ENTITY_ID,
    hooks::{Damaged, SpawnReason, Subject},
    mob::{DamageKind, DamageSource, PostAttack, leash, spawn::SummonError},
};
use mc_bamboo_core::{Aabb, ChunkPos, Vec3};
use mc_bamboo_nbt::Tag;
use mc_bamboo_plugin::{EntitiesContext, Receipt, Target as PluginTarget, fail};
use mc_bamboo_protocol::item::ItemStack;
use std::cell::RefCell;

/// 205 里经验最多改成多少，再多就要生成上千个经验球。
/// The most experience 205 may be set to; more would spawn thousands of orbs.
pub(super) const DROP_EXPERIENCE: i32 = 1_000_000;
/// 同一插件的 `damage` 最多套几层。 / Nesting of `damage` allowed to one plugin.
const DAMAGE_DEPTH: usize = 4;

pub(super) fn data_target(owner: Handle, player: bool) -> abi::DataTarget {
    abi::DataTarget {
        owner,
        kind: if player {
            abi::DATA_PLAYER
        } else {
            abi::DATA_ENTITY
        },
        ..Default::default()
    }
}
/// 按编号分玩家和实体。 / Tells players from entities by number.
fn rider_target(uid: i32) -> abi::DataTarget {
    data_target(handle(PlayerId(uid)), uid < FIRST_ENTITY_ID)
}
fn cause(source: &DamageSource) -> Handle {
    source.attacker.map_or(0, |id| handle(PlayerId(id)))
}

pub(super) fn damaged(
    session: &Session,
    target: abi::DataTarget,
    source: &DamageSource,
    hit: Damaged,
) -> abi::EntityDamaged {
    abi::EntityDamaged {
        header: header::<abi::EntityDamaged>(),
        target,
        attacker: cause(source),
        attacker_uuid: session.attacker_uuid(source),
        damage_type: source.kind.registry_id().unwrap_or(0),
        dealt: hit.dealt,
        absorbed: hit.absorbed,
        killed: hit.killed.into(),
    }
}

/// 打在玩家身上的那件物品，和方块层的 `World::attacking_item` 一样只看直接实体。
/// The item behind a hit on a player; like `World::attacking_item` it follows the direct entity.
pub(super) fn attacking_item(
    players: &PlayerMap,
    entities: &Entities,
    source: &DamageSource,
) -> Option<ItemStack> {
    let uid = source.direct?;
    mc_bamboo_blocks::entity::hooks::lent_weapon(uid).or_else(|| {
        if uid < FIRST_ENTITY_ID {
            let held = players
                .get(&PlayerId(uid))?
                .inventory
                .held(mc_bamboo_core::Hand::Main);
            return (!held.is_empty()).then(|| held.clone());
        }
        mc_bamboo_blocks::entity::row_weapon(entities.row_at(entities.row_of(uid)?)?)
    })
}

#[cold]
#[inline(never)]
pub(crate) fn damaged_player(
    parts: &HurtParts<'_>,
    id: PlayerId,
    source: &DamageSource,
    hit: Damaged,
) {
    let Some((p, local)) = parts.players.get(&id).zip(parts.plugins.as_deref()) else {
        return;
    };
    let weapon = || attacking_item(parts.players, parts.entities, source);
    dispatch_player(
        local,
        *parts.now,
        p,
        damaged(&local.session, data_target(handle(id), true), source, hit),
        None,
        Some(combat::Fight::weapon(&weapon)),
    );
}

/// 返回真是插件不让他死。 / True when a plugin refuses the death.
#[cold]
#[inline(never)]
pub(crate) fn refuses_dying(parts: &HurtParts<'_>, id: PlayerId, source: &DamageSource) -> bool {
    let Some((p, local)) = parts.players.get(&id).zip(parts.plugins.as_deref()) else {
        return false;
    };
    dispatch_player(
        local,
        *parts.now,
        p,
        abi::PlayerDying {
            header: header::<abi::PlayerDying>(),
            player: handle(id),
            damage_type: source.kind.registry_id().unwrap_or(0),
            attacker: cause(source),
            attacker_uuid: local.session.attacker_uuid(source),
            direct: source.direct.map_or(0, |id| handle(PlayerId(id))),
            attacker_is_player: source.attacker_is_player.into(),
            ..Default::default()
        },
        None,
        None,
    )
}

#[cold]
#[inline(never)]
pub(crate) fn death(
    local: &Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    source: &DamageSource,
) -> DeathOutcome {
    let mut flags = 0;
    if let Some(local) = local {
        dispatch_player(
            local,
            now,
            p,
            abi::PlayerDeath {
                header: header::<abi::PlayerDeath>(),
                player: handle(p.id),
                damage_type: source.kind.registry_id().unwrap_or(0),
                attacker: cause(source),
                attacker_uuid: local.session.attacker_uuid(source),
            },
            None,
            Some(combat::Fight::edit(FightEdit::Death(&mut flags, None))),
        );
    }
    DeathOutcome(flags)
}

/// 插件给一次死亡定的结果。留下的东西要等重生才还给他，中间可能下线，所以跟着玩家存档走。
/// What a plugin decided about one death. Kept things return at respawn, and the player may leave
/// before that, so the decision travels with the player's save.
#[derive(Clone, Copy, Default)]
pub(crate) struct DeathOutcome(u32);
const OUTCOME_FIELD: &str = "BambooDeathOutcome";
impl DeathOutcome {
    pub(crate) const fn keeps_items(self) -> bool {
        self.0 & abi::DEATH_KEEP_ITEMS != 0
    }
    pub(crate) const fn keeps_experience(self) -> bool {
        self.0 & abi::DEATH_KEEP_EXPERIENCE != 0
    }
    pub(crate) const fn vanishes(self) -> bool {
        self.0 & abi::DEATH_VANISH_ITEMS != 0
    }
    /// 死亡流程走完以后记下。 / Record it once the death sequence is over.
    pub(crate) fn settle(self, player: &mut Player) {
        let saved = &mut player.carried_save.preserved;
        saved.retain(|(key, _)| key != OUTCOME_FIELD);
        if self.keeps_items() || self.keeps_experience() {
            saved.push((OUTCOME_FIELD.to_owned(), Tag::Int(self.0 as i32)));
        }
        if self.0 & abi::DEATH_RESPAWN_NOW != 0 {
            player.inbox.respawn(player.id);
        }
    }
    /// 重生时取走。 / Taken at respawn.
    pub(crate) fn take(players: &mut PlayerMap, id: PlayerId) -> Self {
        let Some(player) = players.get_mut(&id) else {
            return Self::default();
        };
        let saved = &mut player.carried_save.preserved;
        let Some(at) = saved.iter().position(|(key, _)| key == OUTCOME_FIELD) else {
            return Self::default();
        };
        match saved.remove(at).1 {
            Tag::Int(flags) => Self(flags as u32),
            _ => Self::default(),
        }
    }
}

/// 区块刚读进来，记下带着插件数据的实体，这一刻开头再通知。没人听就不记。
/// A chunk was just read: note entities carrying plugin data for the tick start. Nothing is noted
/// when nobody listens.
#[cold]
pub(crate) fn note_loaded(r: &mut Region, pos: ChunkPos) {
    if !r.extended_hooks.contains(abi::ENTITY_LOADED) {
        return;
    }
    let Some(local) = &mut r.plugins else { return };
    let data = r.entities.persistent_data();
    local.loaded.extend(
        r.entities
            .chunk_members(pos)
            .filter(|uid| data.contains_key(uid)),
    );
}

#[cold]
#[inline(never)]
pub(super) fn announce_loaded(r: &mut Region) {
    let Some(local) = &mut r.plugins else { return };
    let session = local.session.clone();
    for uid in std::mem::take(&mut local.loaded) {
        let Some(row) = r.entities.public_at(uid).filter(|row| !row.removed) else {
            continue;
        };
        let subject = entity_events::subject(r.dim, Subject::published(row));
        let fields = r.entities.persistent_data().get(&uid);
        let mine: Vec<bool> = session
            .hooks
            .plugins()
            .iter()
            .map(|plugin| {
                fields.is_some_and(|fields| {
                    fields.iter().any(|(key, _)| {
                        key.strip_prefix(plugin.id())
                            .is_some_and(|rest| rest.starts_with(':'))
                    })
                })
            })
            .collect();
        let mut event = abi::EntityLoaded {
            header: header::<abi::EntityLoaded>(),
            subject,
        };
        scoped(r, |s, ctx, lease| unsafe {
            s.hooks
                .dispatch_to(|plugin, _| mine[plugin], &mut event, ctx, lease)
        });
    }
}

thread_local! {
    static DAMAGING: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}
/// 这条线程上正在跑的 `damage`，按插件数层数。
/// The `damage` calls running on this thread, counted per plugin.
struct Damaging;
impl Damaging {
    fn enter(plugin: usize) -> Result<Self, Status> {
        DAMAGING.with_borrow_mut(|running| {
            if running.iter().filter(|&&p| p == plugin).count() >= DAMAGE_DEPTH {
                return Err(fail!(
                    REFUSED,
                    "damage is already nested {DAMAGE_DEPTH} deep in this plugin"
                ));
            }
            running.push(plugin);
            Ok(Self)
        })
    }
}
impl Drop for Damaging {
    fn drop(&mut self) {
        DAMAGING.with_borrow_mut(|running| running.pop());
    }
}

impl Call<'_, '_> {
    /// 玩家（活着的）或任何实体，连同拿着它的那一份。
    /// A living player or any entity, with the share holding it.
    fn body(&mut self, t: abi::DataTarget) -> Result<(&mut Region, Target), Status> {
        match t.kind {
            abi::DATA_PLAYER => {
                let (r, id) = self.owned_region(t.owner)?;
                combat::live_player(r, id)?;
                Ok((r, Target::Player(id)))
            }
            abi::DATA_ENTITY => {
                let (r, id) = self.entity_owner(t.owner)?;
                Ok((r, Target::World(id)))
            }
            kind => Err(fail!(INVALID, "target kind {kind} is no player or entity")),
        }
    }
    /// 句柄是玩家还是实体都行。 / Either kind of handle.
    fn either(&mut self, handle: Handle) -> Result<(&mut Region, Target), Status> {
        let id = player_id(handle)
            .ok_or_else(|| fail!(INVALID, "handle {handle} is no player or entity"))?
            .0;
        if id < FIRST_ENTITY_ID {
            let (r, id) = self.owned_region(handle)?;
            return Ok((r, Target::Player(id)));
        }
        let (r, id) = self.entity_owner(handle)?;
        Ok((r, Target::World(id)))
    }
}

fn feet(r: &Region, target: Target) -> Option<Vec3> {
    Some(match target {
        Target::Player(id) => r.players.get(&id)?.position(),
        Target::World(uid) => r.entities.public_at(uid)?.position,
    })
}
/// 血量和伤害冷却；不是生物的都是 0。 / Health and damage cooldown; zero for non-living entities.
fn vitals(r: &Region, target: Target) -> (f32, i32) {
    match target {
        Target::Player(id) => r
            .players
            .get(&id)
            .map_or((0., 0), |p| (p.health.health, p.health.damage_cooldown)),
        Target::World(uid) => {
            combat::mob_row(r, uid).map_or((0., 0), |(_, mob)| (mob.health, mob.damage_cooldown))
        }
    }
}
fn set_cooldown(r: &mut Region, target: Target, ticks: i32) {
    match target {
        Target::Player(id) => {
            if let Some(p) = r.players.get_mut(&id) {
                p.health.damage_cooldown = ticks;
            }
        }
        Target::World(uid) => {
            r.entities.with_mut(uid, |e| {
                if let Some(mob) = e.kind.mob_mut() {
                    mob.damage_cooldown = ticks;
                }
            });
        }
    }
}
fn vehicle(r: &Region, target: Target) -> Option<i32> {
    match target {
        Target::Player(id) => r.players.get(&id)?.riding.vehicle,
        Target::World(uid) => r.entities.public_at(uid)?.vehicle,
    }
}
/// NaN 和无穷大进了实体，位置和血量就再也救不回来，整份不收。
/// NaN or infinity inside an entity ruins its position or health for good; refuse the lot.
fn is_finite(tag: &Tag) -> bool {
    match tag {
        Tag::Float(v) => v.is_finite(),
        Tag::Double(v) => v.is_finite(),
        Tag::List(list) => list.iter().all(is_finite),
        Tag::Compound(fields) => fields.iter().all(|(_, tag)| is_finite(tag)),
        _ => true,
    }
}

fn not_finite() -> Status {
    fail!(INVALID, "a number in the entity data is NaN or infinite")
}
/// 这几个函数不收玩家。 / Turns away players, which these functions do not take.
fn no_player(entity: Handle) -> Result<(), Status> {
    match player_id(entity) {
        Some(id) if id.0 >= FIRST_ENTITY_ID => Ok(()),
        _ => Err(fail!(INVALID, "handle {entity} is a player or no handle")),
    }
}

/// 盒子碰到的区块都要归这座岛。 / Every chunk the box touches has to belong to this island.
fn owns_box(r: &Region, bounds: Aabb, whole: bool) -> bool {
    let low = ChunkPos::containing(bounds.min_x, bounds.min_z);
    let high = ChunkPos::containing(bounds.max_x, bounds.max_z);
    (low.x..=high.x)
        .all(|x| (low.z..=high.z).all(|z| world_api::owns_chunk(r, ChunkPos::new(x, z), whole)))
}

impl EntitiesContext for Call<'_, '_> {
    fn spawn_entity_data(
        &mut self,
        kind: i32,
        at: abi::Location,
        yaw: f32,
        pitch: f32,
        mut nbt: Tag,
    ) -> Result<Handle, Status> {
        let whole = matches!(self.access, Access::World(_));
        let r = self.dimension_region(at.dimension)?;
        let pos = entity_api::valid_position(r, at, whole)?;
        let name = mc_bamboo_data::registries::entity_type::name_of(kind)
            .ok_or_else(|| fail!(INVALID, "there is no entity type {kind}"))?;
        let Tag::Compound(fields) = &mut nbt else {
            return Err(fail!(INVALID, "the entity data is not a compound"));
        };
        if !fields.iter().all(|(_, tag)| is_finite(tag)) {
            return Err(not_finite());
        }
        // 参数给的朝向说了算。 / The rotation arguments win.
        fields.retain(|(key, _)| key != "Rotation");
        fields.push((
            "Rotation".to_owned(),
            Tag::List(vec![
                Tag::Float(mc_bamboo_command::wrap_degrees(yaw)),
                Tag::Float(pitch.clamp(-90.0, 90.0)),
            ]),
        ));
        let mut world = CommandWorld::single(r);
        let (uid, _) =
            summon::summon_tree(&mut world, None, name, pos, Some(&nbt), SpawnReason::Summon)
                .map_err(|error| match error {
                    SummonError::InvalidPosition => {
                        fail!(
                            INVALID,
                            "a position in the entity data is outside the world"
                        )
                    }
                    error => fail!(REFUSED, "{name} was not spawned: {error:?}"),
                })?;
        world
            .entities
            .public_at(uid)
            .is_some()
            .then(|| handle(PlayerId(uid)))
            .ok_or_else(|| fail!(REFUSED, "{name} was removed as it spawned"))
    }

    fn entity_data(&mut self, entity: Handle) -> Result<Tag, Status> {
        no_player(entity)?;
        let (r, uid) = self.entity_owner(entity)?;
        let row = r
            .entities
            .row_of(uid)
            .and_then(|row| r.entities.row_at(row))
            .ok_or(Status::NOT_OWNED)?;
        data_source::entity_tree(r, row)
            .map_err(|_| fail!(REFUSED, "this entity cannot be written as data"))
    }

    fn merge_entity_data(&mut self, entity: Handle, nbt: &Tag) -> Result<(), Status> {
        no_player(entity)?;
        if !is_finite(nbt) {
            return Err(not_finite());
        }
        let (r, uid) = self.entity_owner(entity)?;
        let chunk = r
            .entities
            .public_at(uid)
            .ok_or(Status::NOT_OWNED)?
            .chunk_position();
        if !data_source::merge_entity(r, uid, nbt)
            .map_err(|_| fail!(REFUSED, "the entity did not accept the data"))?
        {
            return Err(fail!(
                INVALID,
                "the UUID, position and passengers cannot be changed this way"
            ));
        }
        r.dirty.mark_entities(chunk);
        Ok(())
    }

    fn set_entity_rotation(
        &mut self,
        entity: Handle,
        yaw: Option<f32>,
        pitch: Option<f32>,
        head_yaw: Option<f32>,
    ) -> Result<(), Status> {
        no_player(entity)?;
        let [yaw, head_yaw] = [yaw, head_yaw].map(|v| v.map(|v| v % 360.0));
        let pitch = pitch.map(|v| (v % 360.0).clamp(-90.0, 90.0));
        self.mutate_entity(entity, |e| {
            if let Some(yaw) = yaw {
                e.y_rot = yaw;
            }
            if let Some(mob) = e.kind.mob_mut() {
                if let Some(yaw) = yaw {
                    mob.y_rot_o = yaw;
                    mob.y_body_rot = yaw;
                    mob.y_body_rot_o = yaw;
                }
                if let Some(pitch) = pitch {
                    mob.x_rot = pitch;
                    mob.x_rot_o = pitch;
                }
                if let Some(head) = head_yaw {
                    mob.y_head_rot = head;
                    mob.y_head_rot_o = head;
                }
            }
            Ok(())
        })
    }

    fn damage(
        &mut self,
        plugin: usize,
        target: abi::DataTarget,
        amount: f32,
        spec: abi::DamageSpec,
    ) -> Result<f32, Status> {
        let _running = Damaging::enter(plugin)?;
        let kind = DamageKind::from_id(spec.damage_type)
            .ok_or_else(|| fail!(INVALID, "there is no damage type {}", spec.damage_type))?;
        let mut source = DamageSource::environment(kind);
        if spec.attacker != 0 {
            let (r, attacker) = self.either(spec.attacker)?;
            damage::set_causing_entity(&mut source, r, attacker);
            if let Target::World(uid) = attacker {
                let row = r.entities.public_at(uid).ok_or(Status::NOT_OWNED)?;
                source.attacker_uuid = Some(row.uuid);
                source.attacker_type = Some(row.kind.entity_type());
                source.causing_living = combat::public_mob(r, uid).is_ok();
            }
        }
        // 没写直接命中者就是造成者自己。 / Without a direct entity the cause is the direct one.
        let direct = if spec.direct != 0 {
            spec.direct
        } else {
            spec.attacker
        };
        if direct != 0 {
            let (r, from) = self.either(direct)?;
            source.position = feet(r, from);
            let (uid, kind) = match from {
                Target::Player(id) => (id.0, mc_bamboo_data::registries::entity_type::PLAYER),
                Target::World(uid) => (
                    uid,
                    r.entities
                        .public_at(uid)
                        .ok_or(Status::NOT_OWNED)?
                        .kind
                        .entity_type(),
                ),
            };
            source.direct = Some(uid);
            source.direct_type_plus_one = std::num::NonZeroI32::new(kind + 1);
        }
        if spec.flags & abi::DAMAGE_FROM != 0 {
            source = source.with_position(Vec3::new(spec.x, spec.y, spec.z));
        }
        if spec.flags & abi::DAMAGE_NO_KNOCKBACK != 0 {
            source.post_attack = PostAttack::Still;
        }
        let (r, target) = self.body(target)?;
        let (before, cooldown) = vitals(r, target);
        let ignore = spec.flags & abi::DAMAGE_IGNORE_COOLDOWN != 0 && cooldown != 0;
        if ignore {
            set_cooldown(r, target, 0);
        }
        let hurt = damage::strike(r, target, source, amount, None);
        let dealt = (before - vitals(r, target).0).max(0.0);
        // 盔甲架着火掉了血也返回假。 / A burning armor stand loses health yet reports a miss.
        if hurt || dealt > 0.0 {
            return Ok(dealt);
        }
        if ignore {
            set_cooldown(r, target, cooldown);
        }
        Err(fail!(
            REFUSED,
            "the hit did nothing: immune, on cooldown or refused"
        ))
    }

    fn push(&mut self, target: abi::DataTarget, by: abi::Velocity) -> Result<(), Status> {
        let by = Vec3::new(by.x, by.y, by.z);
        if [by.x, by.y, by.z].iter().any(|v| v.abs() > 10.0) {
            return Err(fail!(INVALID, "a push is at most 10 along each axis"));
        }
        let (r, id) = self.body(target)?;
        match id {
            Target::Player(id) => {
                crate::player_hurt::push_player(&mut r.hurt_parts(), id, by)
                    .ok_or_else(|| fail!(REFUSED, "a PlayerVelocity listener refused"))?;
                r.players
                    .get_mut(&id)
                    .ok_or(Status::NOT_OWNED)?
                    .sync
                    .sync_velocity = true;
                Ok(())
            }
            Target::World(_) => self.mutate_entity(target.owner, |e| {
                e.set_velocity(e.delta.add(by));
                Ok(())
            }),
        }
    }

    fn raycast_block(
        &mut self,
        from: abi::Location,
        to: abi::Location,
        flags: u32,
    ) -> Result<abi::BlockHit, Status> {
        let dimension = from.dimension;
        let (from, to) = (ray::point(from)?, ray::point(to)?);
        if from == to {
            return Err(fail!(INVALID, "the ray has no length"));
        }
        if from.distance_to_sqr(to) > 64. * 64. {
            return Err(fail!(REFUSED, "the ray is longer than 64 blocks"));
        }
        let whole = matches!(self.access, Access::World(_));
        let r = self.dimension_region(dimension)?;
        let mut last = None;
        // 前面挡住了也把整条线查完，返回什么不看打中了哪里。
        // The whole line is checked even past a hit, so the status never depends on the blocks.
        let foreign = mc_bamboo_blocks::world::traverse_blocks(from, to, |p| {
            let chunk = p.chunk();
            if last.replace(chunk) == Some(chunk) || world_api::owns_chunk(r, chunk, whole) {
                return None;
            }
            Some(())
        });
        if foreign.is_some() {
            return Err(Status::NOT_OWNED);
        }
        Ok(block_world(r, |world| {
            let outline = flags & abi::RAY_OUTLINE != 0;
            let fluids = flags & abi::RAY_FLUIDS != 0;
            match world.clip_ray(from, to, outline, fluids) {
                None => abi::BlockHit {
                    face: -1,
                    ..Default::default()
                },
                Some(hit) => abi::BlockHit {
                    pos: position(hit.pos),
                    face: hit.face as i32,
                    x: hit.location.x,
                    y: hit.location.y,
                    z: hit.location.z,
                    state: u64::from(world.block_state(hit.pos).0),
                    distance: from.distance_to_sqr(hit.location).sqrt(),
                },
            }
        }))
    }

    fn is_free(&mut self, body: abi::DataTarget, at: abi::Location) -> Result<bool, Status> {
        let to = ray::point(at)?;
        let whole = matches!(self.access, Access::World(_));
        let (r, target) = self.body(body)?;
        let bounds = match target {
            Target::Player(id) => r.players[&id].bounding_box(),
            Target::World(uid) => r
                .entities
                .public_at(uid)
                .ok_or(Status::NOT_OWNED)?
                .bounding_box(),
        };
        let from = feet(r, target).ok_or(Status::NOT_OWNED)?;
        let bounds = bounds.moved(to.x - from.x, to.y - from.y, to.z - from.z);
        let r = self.dimension_region(at.dimension)?;
        if !owns_box(r, bounds, whole) {
            return Err(Status::NOT_OWNED);
        }
        Ok(block_world(r, |world| world.is_free_of_blocks(bounds)))
    }

    fn teleport(
        &mut self,
        mut who: abi::DataTarget,
        to: abi::Location,
        yaw: f32,
        pitch: f32,
        flags: u32,
        receipt: Receipt,
    ) -> Result<(), Status> {
        let dim = usize::try_from(to.dimension)
            .ok()
            .and_then(DimId::from_index)
            .ok_or_else(|| fail!(INVALID, "there is no dimension {}", to.dimension))?;
        let pos = Vec3::new(to.x, to.y, to.z);
        // 范围同 `/tp`。 / The bounds of `/tp`.
        let inside = |v: f64, limit: f64| (-limit..limit).contains(&v);
        if !inside(pos.x, 3e7) || !inside(pos.z, 3e7) || !inside(pos.y, 2e7) {
            return Err(fail!(INVALID, "position {pos:?} is outside the world"));
        }
        if let Some(session) = self.saved_player(&mut who)? {
            // 没有世界可看，保证不了落点安全，也不知道牵着谁。
            // Without a world at hand a safe landing cannot be promised, nor what is on a leash.
            if flags & !abi::TELEPORT_VEHICLE != 0 {
                return Err(fail!(
                    INVALID,
                    "a saved player only takes TELEPORT_VEHICLE, and always takes the vehicle"
                ));
            }
            let angles = [
                mc_bamboo_command::wrap_degrees(yaw),
                pitch.clamp(-90.0, 90.0),
            ];
            session.files.edit(who.owner, |data| {
                player_files::move_to(data, dim, [to.x, to.y, to.z], angles);
                Ok(())
            })?;
            return self.settle(receipt);
        }
        let (r, target) = self.body(who)?;
        let done = match target {
            Target::Player(id) => {
                let (high, low) = r.players[&id].uuid.as_u64_pair();
                PluginTarget::Arrival(abi::Uuid { high, low }, who.owner)
            }
            Target::World(uid) => {
                let row = r.entities.public_at(uid).ok_or(Status::NOT_OWNED)?;
                PluginTarget::Entity(entity_events::attacker_uuid(Some(row.uuid)))
            }
        };
        let convoy = Convoy {
            who: target,
            to: dim,
            pos,
            rotation: (
                mc_bamboo_command::wrap_degrees(yaw),
                pitch.clamp(-90.0, 90.0),
            ),
            flags,
            receipt: receipt.schedule(done, 1),
            since: 0,
        };
        r.plugins
            .as_mut()
            .ok_or(Status::UNAVAILABLE)?
            .convoys
            .push(convoy);
        Ok(())
    }

    fn mount(&mut self, rider: abi::DataTarget, seat: Option<Handle>) -> Result<(), Status> {
        let seat = match seat {
            Some(seat) => {
                let (r, uid) = self.entity_owner(seat)?;
                Some((r.dim, uid))
            }
            None => None,
        };
        let (r, rider) = self.body(rider)?;
        let old = vehicle(r, rider);
        let done = match seat {
            None => ride::force_dismount(
                r,
                rider,
                old.ok_or_else(|| fail!(REFUSED, "it rides nothing"))?,
            ),
            Some((dim, _)) if dim != r.dim => {
                return Err(fail!(NOT_OWNED, "the vehicle is in another dimension"));
            }
            Some((_, uid)) => {
                old.is_none()
                    && !ride::would_loop(r, rider, uid)
                    && ride::force_mount(r, rider, uid)
            }
        };
        done.then_some(()).ok_or_else(|| {
            fail!(
                REFUSED,
                "already riding, a loop, no free seat, or a listener refused"
            )
        })
    }

    fn vehicle_of(&mut self, rider: abi::DataTarget) -> Result<Handle, Status> {
        let (r, rider) = self.body(rider)?;
        vehicle(r, rider)
            .map(|uid| handle(PlayerId(uid)))
            .ok_or(Status::NOT_FOUND)
    }

    fn passengers_of(&mut self, vehicle: Handle) -> Result<Vec<abi::DataTarget>, Status> {
        let (r, uid) = self.entity_owner(vehicle)?;
        let row = r.entities.public_at(uid).ok_or(Status::NOT_OWNED)?;
        Ok(row.passengers.iter().copied().map(rider_target).collect())
    }

    fn leashed_by(&mut self, holder: abi::DataTarget) -> Result<Vec<Handle>, Status> {
        let (r, target) = self.body(holder)?;
        let (Target::Player(PlayerId(uid)) | Target::World(uid)) = target;
        Ok(r.entities
            .iter_public()
            .filter(|row| !row.removed && leash::public_leash_holder(row) == Some(uid))
            .map(|row| handle(PlayerId(row.uid)))
            .collect())
    }

    fn event_weapon(&mut self) -> Result<ItemStack, Status> {
        let weapon = self
            .damage
            .as_ref()
            .and_then(|fight| fight.weapon)
            .ok_or_else(|| fail!(UNAVAILABLE, "this event has no weapon"))?;
        weapon().ok_or(Status::NOT_FOUND)
    }

    fn set_event_vector(&mut self, by: abi::Velocity) -> Result<(), Status> {
        match self.damage.as_mut().map(|fight| &mut fight.edit) {
            Some(FightEdit::Vector(_, pending)) => {
                *pending = Some(Vec3::new(by.x, by.y, by.z));
                Ok(())
            }
            _ => Err(fail!(UNAVAILABLE, "this event has no velocity to replace")),
        }
    }

    fn set_death_outcome(&mut self, flags: u32) -> Result<(), Status> {
        match self.damage.as_mut().map(|fight| &mut fight.edit) {
            Some(FightEdit::Death(_, pending)) => {
                *pending = Some(flags);
                Ok(())
            }
            _ => Err(fail!(UNAVAILABLE, "this event is not a death")),
        }
    }

    fn finish_entity_edits(&mut self, _kind: u16, accept: bool) {
        match self.damage.as_mut().map(|fight| &mut fight.edit) {
            Some(FightEdit::Vector(value, pending)) => {
                if let Some(next) = pending.take().filter(|_| accept) {
                    value.set(next);
                }
            }
            Some(FightEdit::Death(value, pending)) => {
                if let Some(next) = pending.take().filter(|_| accept) {
                    **value = next;
                }
            }
            _ => {}
        }
    }
}
