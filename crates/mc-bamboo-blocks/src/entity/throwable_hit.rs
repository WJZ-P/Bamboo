//! `Projectile.onHit` 里各种弹射物共用的两段：方块分支的 `onHitBlock`（→
//! `BlockState.onProjectileHit`）和收尾的 `PROJECTILE_LAND` 游戏事件。箭、光灵箭和三叉戟自己在
//! `arrow.rs` 里走同一个 [`on_projectile_hit`]；这里给鸡蛋、雪球、末影珍珠、药水、附魔之瓶和
//! 风弹用。
//!
//! The two pieces of `Projectile.onHit` shared by every projectile: the block branch's
//! `onHitBlock` (→ `BlockState.onProjectileHit`) and the closing `PROJECTILE_LAND` game event.
//! Arrows, spectral arrows and tridents call the same [`on_projectile_hit`] from `arrow.rs`;
//! this module serves eggs, snowballs, ender pearls, potions, experience bottles and wind
//! charges.

use mc_bamboo_core::Vec3;

use super::{Entity, EntityKind, EntityUid};
use crate::{
    behaviour::misc::projectile_hit::{ProjectileHit, on_projectile_hit},
    context::BlockHit,
    game_event::{GameEvent, dispatch::EventContext},
    world::World,
};

/// 只有箭族构造时把弹药的隐式组件应用给投射物。没有覆盖时无需解码物品。
/// Only arrows apply implicit ammo components at construction. Skip decoding unmodified stacks.
pub(super) fn break_predicate(
    stack: &mc_bamboo_protocol::item::ItemStack,
) -> Option<Box<mc_bamboo_protocol::components::ComponentValue>> {
    use mc_bamboo_data::registries::data_component_type::CAN_BREAK;
    use mc_bamboo_protocol::components::PatchEntry;
    if !stack.added.iter().any(|(kind, _)| *kind == CAN_BREAK) {
        return None;
    }
    match stack.patch().remove(CAN_BREAK)? {
        PatchEntry::Set(value) => Some(Box::new(value)),
        PatchEntry::Removed => None,
    }
}

/// `Projectile.tick` 第一刻的 `gameEvent(PROJECTILE_SHOOT, getOwner())`：来源是主人（可能
/// 没有），在投射物此刻的位置；主人是玩家时带上潜行和旁观。
///
/// `gameEvent(PROJECTILE_SHOOT, getOwner())` on the first `Projectile.tick`: the owner (if
/// any) is the source, at the projectile's current position; a player owner carries its
/// sneaking and spectator flags.
pub(crate) fn shoot_event(
    me: &mut Entity,
    ctx: &mut dyn super::ctx::EntityCtx,
    owner: Option<EntityUid>,
) {
    let context = match owner.and_then(|uid| ctx.player(uid)) {
        Some(player) => EventContext {
            sneaking: player.sneaking,
            spectator: player.spectator,
            source_player: Some(player.uid),
            source_entity: Some(player.uid),
            ..EventContext::default()
        },
        None => EventContext {
            source_entity: owner,
            ..EventContext::default()
        },
    };
    ctx.emit(
        super::ctx::Command::GameEvent {
            event: GameEvent::ProjectileShoot,
            position: me.position,
            context,
        },
        me,
    );
}

/// 先对可转向的目标执行 onRedirectProjectile，然后由调用方处理命中。
/// Redirect a tagged target before the incoming projectile handles its entity hit.
pub(super) fn redirect(me: &Entity, world: &mut World<'_>, target: EntityUid) {
    let mut tagged = false;
    world.level().with_entity_public(target, &mut |entity| {
        tagged = !entity.removed && entity.is_redirectable_projectile();
    });
    if !tagged {
        return;
    }
    let (owner, uuid) = match &me.kind {
        EntityKind::Arrow(p) => (p.owner, p.owner_uuid),
        EntityKind::Egg(p) => (p.owner, p.owner_uuid),
        EntityKind::SmallFireball(p) => (p.owner, p.owner_uuid),
        EntityKind::WindCharge(p) => (p.owner, p.owner_uuid),
        EntityKind::DragonFireball(p) => (p.owner, p.owner_uuid),
        EntityKind::WitherSkull(p) => (p.owner, p.owner_uuid),
        EntityKind::ShulkerBullet(p) => (p.owner, p.owner_uuid),
        EntityKind::SplashPotion(p) => (p.owner, p.owner_uuid),
        EntityKind::LlamaSpit(p) => (p.owner, p.owner_uuid),
        EntityKind::FishingHook(p) => (p.owner, p.owner_uuid),
        EntityKind::FireworkRocket(p) => (p.owner, p.owner_uuid),
        EntityKind::LargeFireball(p) => (p.core.owner, p.core.owner_uuid),
        _ => return,
    };
    let velocity = if let EntityKind::ShulkerBullet(bullet) = &me.kind {
        Some(bullet.known_speed.normalize())
    } else {
        owner.and_then(|uid| {
            if let Some(player) = world.level().player_view(uid) {
                return Some(player.look_direction);
            }
            world.level().entity_public(uid).map(|entity| {
                let pitch = match &entity.kind {
                    super::KindPublic::Mob(mob) => mob.x_rot,
                    _ => 0.0,
                };
                Vec3::view_vector(entity.yaw, pitch)
            })
        })
    };
    world.with_entity_mut(target, &mut |entity| {
        let (target_owner, target_uuid, power, sync, sync_velocity) = match &mut entity.kind {
            EntityKind::LargeFireball(fireball) => {
                let core = &mut fireball.core;
                (
                    &mut core.owner,
                    &mut core.owner_uuid,
                    &mut core.acceleration_power,
                    &mut core.needs_sync,
                    &mut core.sync_velocity,
                )
            }
            EntityKind::WindCharge(charge) if charge.no_deflect_ticks <= 0 => (
                &mut charge.owner,
                &mut charge.owner_uuid,
                &mut charge.acceleration_power,
                &mut charge.needs_sync,
                &mut charge.sync_velocity,
            ),
            _ => return,
        };
        if let Some(velocity) = velocity {
            entity.delta = velocity;
            *sync = true;
            *sync_velocity = true;
        }
        *target_owner = owner;
        *target_uuid = uuid;
        *power = super::small_fireball::DEFAULT_ACCELERATION_POWER;
    });
}

/// 目标是不是船或矿车：投射物的 `onHitEntity` 对它们的 `hurtServer` 落到
/// `VehicleEntity.hurtServer`。
///
/// Whether the target is a boat or a minecart: a projectile's `onHitEntity` then lands its
/// `hurtServer` in `VehicleEntity.hurtServer`.
pub(super) fn is_vehicle(world: &World<'_>, target: EntityUid) -> bool {
    let mut vehicle = false;
    world.level().with_entity_public(target, &mut |entity| {
        vehicle = matches!(
            entity.kind,
            super::KindPublic::Boat(_) | super::KindPublic::Minecart(_)
        );
    });
    vehicle
}

/// 投射物 `me` 打中船或矿车：`VehicleEntity.hurtServer`，直接伤害者是 `me`（不是箭），TNT
/// 矿车按它的 `isOnFire()` 决定点不点着。
///
/// Projectile `me` hits a boat or a minecart: `VehicleEntity.hurtServer` with `me` as the
/// direct entity (not an arrow); a TNT minecart ignites by its `isOnFire()`.
pub(super) fn hurt_vehicle(
    me: &Entity,
    world: &mut World<'_>,
    target: EntityUid,
    source: &super::mob::DamageSource,
    amount: f32,
) -> bool {
    world.hurt_vehicle(
        target,
        source,
        amount,
        Some(crate::world::VehicleHitProjectile {
            on_fire: me.remaining_fire_ticks > 0,
            arrow_speed_sqr: None,
        }),
    )
}

/// 主人是不是活体：玩家或者生物（`TntBlock.prime` 的点燃者只收 `LivingEntity`）。
///
/// Whether the owner is living: a player or a mob (`TntBlock.prime` only takes a
/// `LivingEntity` igniter).
pub(crate) fn owner_is_living(world: &World<'_>, owner: Option<EntityUid>) -> bool {
    owner.is_some_and(|uid| {
        world.player_views().iter().any(|player| player.uid == uid)
            || world
                .entity(uid)
                .is_some_and(|entity| matches!(entity.kind, EntityKind::Mob(_)))
    })
}

/// `Projectile.onHitBlock`：让被打中的方块按 `BlockState.onProjectileHit` 反应。`me` 是这一刻
/// 命中时的弹射物（速度、着火都按这时的值）。
///
/// `Projectile.onHitBlock`: let the struck block react through `BlockState.onProjectileHit`.
/// `me` is the projectile as it is at the hit (velocity and fire as of now).
pub(crate) fn hit_block(
    me: &Entity,
    world: &mut World<'_>,
    hit: BlockHit,
    owner: Option<EntityUid>,
) {
    hit_block_as_of(me, world, hit, owner, me.delta, me.position);
}

/// [`hit_block`]，速度和位置用命中那一刻记下的值（命令推迟落地时弹射物可能已经挪过）。
///
/// [`hit_block`] with the velocity and position recorded at the hit (the projectile may have
/// moved by the time a deferred command lands).
pub(crate) fn hit_block_as_of(
    me: &Entity,
    world: &mut World<'_>,
    hit: BlockHit,
    owner: Option<EntityUid>,
    delta: Vec3,
    position: Vec3,
) {
    let projectile = ProjectileHit {
        entity: me.id,
        entity_type: me.kind.entity_type(),
        pickup: None,
        can_break: match &me.kind {
            EntityKind::Egg(shot) => shot.can_break.as_deref(),
            EntityKind::SmallFireball(shot) => shot.can_break.as_deref(),
            EntityKind::LargeFireball(shot) => shot.core.can_break.as_deref(),
            EntityKind::FireworkRocket(shot) => shot.can_break.as_deref(),
            EntityKind::WindCharge(shot) => shot.can_break.as_deref(),
            EntityKind::WitherSkull(shot) => shot.can_break.as_deref(),
            EntityKind::DragonFireball(shot) => shot.can_break.as_deref(),
            _ => None,
        },
        on_fire: me.remaining_fire_ticks > 0 && !matches!(me.kind, EntityKind::ShulkerBullet(_)),
        owner,
        owner_living: owner_is_living(world, owner),
        delta,
        trident: false,
        arrow: false,
        face: hit.face,
        location: hit.location,
        position,
    };
    on_projectile_hit(world, hit.pos, &projectile);
}

/// `Projectile.onHit` 方块分支末尾的 `gameEvent(PROJECTILE_LAND, pos, Context.of(this,
/// getBlockState(pos)))`：位置是命中格的中心，状态是方块反应之后的那一格。
///
/// The block branch's closing `gameEvent(PROJECTILE_LAND, pos, Context.of(this,
/// getBlockState(pos)))`: at the struck cell's centre, with the state after the block reacted.
pub(crate) fn land_on_block(
    me: &Entity,
    world: &mut World<'_>,
    hit: BlockHit,
    owner: Option<EntityUid>,
) {
    let state = world.block_state(hit.pos);
    world.game_event(
        GameEvent::ProjectileLand,
        crate::world::block_center_public(hit.pos),
        EventContext {
            affected_state: Some(state),
            source_entity: Some(me.id),
            projectile_owner: owner,
            ..EventContext::default()
        },
    );
}

/// `Projectile.onHit` 实体分支末尾的 `gameEvent(PROJECTILE_LAND, hit.getLocation(),
/// Context.of(this, null))`。
///
/// The entity branch's closing `gameEvent(PROJECTILE_LAND, hit.getLocation(),
/// Context.of(this, null))`.
pub(crate) fn land_on_entity(
    me: &Entity,
    world: &mut World<'_>,
    location: Vec3,
    owner: Option<EntityUid>,
) {
    world.game_event(
        GameEvent::ProjectileLand,
        location,
        EventContext {
            source_entity: Some(me.id),
            projectile_owner: owner,
            ..EventContext::default()
        },
    );
}
