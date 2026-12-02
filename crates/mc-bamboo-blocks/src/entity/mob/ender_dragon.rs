//! 末影龙，官方 `EnderDragon`。龙战第 1 期只做不动的占位：
//!
//! - 活着时不跑 AI、物理和计时（`tick_mob` 开头交给 [`tick_placeholder`]，只数刻和受伤计时），
//!   `checkDespawn` 是空的，所以离玩家再远、和平难度都不消失；
//! - 属性照 `EnderDragon.createAttributes`（生命 200、镜头距离 16），尺寸 16 × 8，`isPickable` 假；
//! - 同步 `DATA_PHASE`（index 16，缺省 `HOVERING` = 10），存档写 `DragonPhase`、`DragonDeathTime`、
//!   `sitting_damage_received`；
//! - 网络编号连取 9 个：客户端把八个分体排在龙后面（`recreateFromPacket` 里 `id + i + 1`）；
//! - 龙战的 `createNewDragon` 用 [`spawn_for_fight`]：阶段 `HOLDING_PATTERN`，朝向由龙战给。
//!
//! 飞行、24 个路径点、11 个阶段、分体碰撞箱、水晶回血、死亡动画都是第 2 期的事。
//!
//! The ender dragon, vanilla `EnderDragon`: a still placeholder in dragon
//! fight phase 1 — no AI, physics or timers while alive, an empty
//! `checkDespawn`, the vanilla attributes, size and saved keys, nine network
//! ids, and [`spawn_for_fight`] for `createNewDragon`. Flight, phases, part
//! hitboxes, crystal healing and the death animation belong to phase 2.

use mc_bamboo_core::Vec3;
use mc_bamboo_data::registries::attribute;
use mc_bamboo_nbt::Tag;

use super::{Mob, MobType, attributes::Attributes};
use crate::{
    Effect, World,
    archive::tag,
    entity::{Entity, EntityKind, EntityUid},
    game_event::{GameEvent, dispatch::EventContext},
};

/// `EnderDragonPhase.HOLDING_PATTERN` 的编号。
pub const HOLDING_PATTERN: i32 = 0;
/// `EnderDragonPhase.HOVERING` 的编号（构造时的阶段，也是 `DATA_PHASE` 的缺省值）。
pub const HOVERING: i32 = 10;
/// `EnderDragonPhase.getCount()`：一共 11 个阶段。
const PHASE_COUNT: i32 = 11;
/// 一条龙占的网络编号：自己加八个分体（`subEntities.length + 1`）。
pub const NETWORK_IDS: i32 = 9;

/// 末影龙自己的状态。第 1 期只有阶段编号（同步给客户端）和两个原样存回的存档字段。
///
/// The dragon's own state: the phase id (synced) and two saved fields kept as
/// read.
#[derive(Debug, Clone, PartialEq)]
pub struct DragonState {
    /// `phaseManager.getCurrentPhase().getPhase().getId()`，也是 `DATA_PHASE`。
    pub phase: i32,
    /// `dragonDeathTime`。
    pub death_time: i32,
    /// `sittingDamageReceived`。
    pub sitting_damage_received: f32,
}

impl Default for DragonState {
    fn default() -> Self {
        Self {
            phase: HOVERING,
            death_time: 0,
            sitting_damage_received: 0.0,
        }
    }
}

/// `EnderDragonPhase.getById`：越界的编号当 `HOLDING_PATTERN`。
fn phase_by_id(id: i32) -> i32 {
    if (0..PHASE_COUNT).contains(&id) {
        id
    } else {
        HOLDING_PATTERN
    }
}

/// `EnderDragon.createAttributes()`：`Mob.createMobAttributes()` 加生命 200、镜头距离 16。
pub(super) fn attributes() -> Attributes {
    let mut table = Attributes::mob();
    table.set_base(attribute::MAX_HEALTH, 200.0);
    table.set_base(attribute::CAMERA_DISTANCE, 16.0);
    table
}

/// 占位的 tick：活着的龙只跑 `Entity.baseTick` 开头的记录、受伤计时和刻数，然后返回真；
/// 别的生物、正在死的龙返回假，照常走 `tick_mob`。
///
/// The placeholder tick: a living dragon only records its old position,
/// counts its hurt timers and ticks, and returns true; anything else returns
/// false and runs the normal `tick_mob`.
pub(super) fn tick_placeholder(me: &mut Entity, mob: &mut Mob) -> bool {
    if mob.mob_type != MobType::EnderDragon || mob.is_dead_or_dying() {
        return false;
    }
    if mob.invulnerable_time > 0 {
        mob.invulnerable_time -= 1;
    }
    if mob.hurt_time > 0 {
        mob.hurt_time -= 1;
    }
    me.old_position = me.position;
    mob.y_rot_o = me.y_rot;
    mob.x_rot_o = mob.x_rot;
    me.tick_count += 1;
    true
}

/// `EnderDragon.addAdditionalSaveData` 多写的三个键。
pub(super) fn write_nbt(mob: &Mob, out: &mut Vec<(String, Tag)>) {
    tag::put(out, "DragonPhase", Tag::Int(mob.dragon.phase));
    tag::put(out, "DragonDeathTime", Tag::Int(mob.dragon.death_time));
    tag::put(
        out,
        "sitting_damage_received",
        Tag::Float(mob.dragon.sitting_damage_received),
    );
}

/// `EnderDragon.readAdditionalSaveData`：`DragonPhase` 有才 `setPhase(getById(..))`，
/// 另外两个缺省 0。
pub(super) fn read_nbt(mob: &mut Mob, raw: &Tag) {
    if let Some(phase) = tag::field(raw, "DragonPhase").and_then(|value| tag::java_i32(value).ok())
    {
        mob.dragon.phase = phase_by_id(phase);
    }
    mob.dragon.death_time = tag::int_or(raw, "DragonDeathTime", 0);
    mob.dragon.sitting_damage_received = tag::float_or(raw, "sitting_damage_received", 0.0);
}

/// `EnderDragonFight.createNewDragon` 的实体部分：`ENDER_DRAGON.create(EVENT)`、阶段
/// `HOLDING_PATTERN`、`snapTo(position, yaw, 0)`、`addFreshEntity`。返回龙的 UUID。
///
/// The entity part of `createNewDragon`; returns the dragon's UUID.
pub fn spawn_for_fight(world: &mut World<'_>, position: Vec3, yaw: f32) -> Option<[u8; 16]> {
    let mut entity = world.prepare_entity(Entity::by_mob_type(MobType::EnderDragon, position));
    super::spawn::snap_to(&mut entity, position, yaw, 0.0);
    let uuid = entity.with_mob(|me, mob| {
        mob.dragon.phase = HOLDING_PATTERN;
        mob.y_head_rot = me.y_rot;
        mob.y_body_rot = me.y_rot;
        mob.uuid
    })?;
    world.add_prepared_entity(entity);
    Some(uuid)
}

/// 这一行是不是末影龙（`/kill` 走 [`kill`]）。
///
/// Whether the entity is an ender dragon.
pub fn is_dragon(me: &Entity) -> bool {
    matches!(&me.kind, EntityKind::Mob(mob) if mob.mob_type == MobType::EnderDragon)
}

/// `EnderDragon.kill`：不走 `LivingEntity.kill` 的伤害和死亡，直接 `remove(KILLED)`、
/// `gameEvent(ENTITY_DIE)`，再把 `updateDragon` + `setDragonKilled` 交给游戏层的龙战
/// （[`Effect::EnderDragonKilled`]，那边按 UUID 认是不是这一场的龙）。
///
/// `EnderDragon.kill`: no damage or death animation; remove, post
/// `ENTITY_DIE`, then hand `updateDragon` and `setDragonKilled` to the fight.
pub fn kill(world: &mut World<'_>, uid: EntityUid) {
    let Some(entity) = world.entity(uid) else {
        return;
    };
    let EntityKind::Mob(mob) = &entity.kind else {
        return;
    };
    let (uuid, position) = (mob.uuid, entity.position);
    // `getHealth() / getMaxHealth()`。
    let progress = mob.health / mob.attributes.value(attribute::MAX_HEALTH) as f32;
    world.remove_entity(uid);
    world.game_event(
        GameEvent::EntityDie,
        position,
        EventContext {
            source_entity: Some(uid),
            ..Default::default()
        },
    );
    world.push_effect(Effect::EnderDragonKilled { uuid, progress });
}

#[cfg(test)]
mod tests;
