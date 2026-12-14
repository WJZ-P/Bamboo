//! 龙息弹，官方 `DragonFireball`（`AbstractHurtingProjectile` 的一支）。
//!
//! 飞行和凋灵之首一样：`applyInertia` 每刻沿速度方向加 0.1 再乘 0.95（水里 0.8），沿本刻
//! 速度找方块和实体命中（实体盒按 `computeMargin` 膨胀，末影龙按八个分体算）。
//! 射手移除后按无主投射物接着飞。命中射手本身时继续飞；否则在原地（或者 4 格内第一个
//! 离得够近的活物脚下）放一朵龙息云（半径 3、600 刻、每刻涨到 7、瞬间伤害 II、药效
//! 时长四分之一），发 2006 号世界事件，然后消失。
//!
//! The dragon fireball, vanilla `DragonFireball`: flies like a wither skull,
//! hits dragon parts, and on impact leaves a dragon-breath cloud (radius 3,
//! 600 ticks, growing to 7, instant damage II at a quarter duration), sends
//! level event 2006 and vanishes. Flight continues if its owner is removed or it hits its owner.

use mc_bamboo_core::{Aabb, Vec3, mth};
use mc_bamboo_data::registries::{entity_type as types, mob_effect};
use mc_bamboo_nbt::Tag;

use super::{
    Entity, EntityKind, EntityUid, KindPublic,
    area_effect_cloud::{self, AreaEffectCloud},
    arrow::{
        OwnerTree, check_left_owner, clip_entity, clip_including_border, player_box, resolve_owner,
    },
    ctx::{Command, EntityCtx, PlayerView},
    mob::{MobType, effects::EffectInstance},
};
use crate::World;

/// `AbstractHurtingProjectile.getInertia()`。
pub const INERTIA: f32 = 0.95;
/// `AbstractHurtingProjectile.getLiquidInertia()`。
pub const LIQUID_INERTIA: f32 = 0.8;
/// `AbstractHurtingProjectile.accelerationPower` 的缺省值。
pub const ACCELERATION_POWER: f64 = 0.1;
/// `EntityType.DRAGON_FIREBALL`。
pub const ENTITY_TYPE: i32 = types::DRAGON_FIREBALL;

/// `DragonFireball` 自己的状态。
///
/// The `DragonFireball`'s own state.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DragonFireball {
    pub acceleration_power: f64,
    pub owner: Option<EntityUid>,
    pub owner_uuid: Option<[u8; 16]>,
    /// `xRot`。
    pub pitch: f32,
    pub left_owner: bool,
    pub has_been_shot: bool,
    /// 投射物独立保存的破坏谓词。 / The projectile's own saved break predicate.
    pub can_break: Option<Box<mc_bamboo_protocol::components::ComponentValue>>,
    pub needs_sync: bool,
    pub sync_velocity: bool,
    /// `Entity.invulnerable`（存档 `Invulnerable`）：`AbstractHurtingProjectile.hurtServer`
    /// 恒假，只有存档读它。
    ///
    /// `Entity.invulnerable` (saved as `Invulnerable`): `AbstractHurtingProjectile.hurtServer`
    /// is always false, so only saving reads it.
    pub invulnerable: bool,
}

impl DragonFireball {
    pub(crate) fn public(&self) -> DragonFireballPublic {
        DragonFireballPublic {
            acceleration_power: self.acceleration_power,
            owner: self.owner,
            pitch: self.pitch,
            needs_sync: self.needs_sync,
            sync_velocity: self.sync_velocity,
        }
    }
}

/// 同步层要读的那一半。
///
/// The half the sync layer reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragonFireballPublic {
    /// 随速度一起同步的加速度。 / Acceleration sent with velocity updates.
    pub acceleration_power: f64,
    pub owner: Option<EntityUid>,
    pub pitch: f32,
    pub needs_sync: bool,
    pub sync_velocity: bool,
}

/// 一次射出：`new DragonFireball(level, dragon, direction)` 再 `snapTo(x, y, z, 0, 0)`。
///
/// One shot: the constructor then `snapTo(x, y, z, 0, 0)`.
#[derive(Debug, Clone, PartialEq)]
pub struct DragonFireballShot {
    pub position: Vec3,
    /// 已经归一化的方向（构造时再归一化一次）。
    pub direction: Vec3,
    pub owner: Option<EntityUid>,
    pub owner_uuid: Option<[u8; 16]>,
}

/// 一次命中：`target` 是被打中的实体（玩家或者别的实体，末影龙的分体按分体编号），
/// 没打中实体时 `block` 是打中的方块。
///
/// One hit: the location and either the struck entity or the struck block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragonFireballHit {
    pub location: Vec3,
    pub target: Option<EntityUid>,
    pub block: Option<crate::context::BlockHit>,
}

impl Entity {
    /// `AbstractHurtingProjectile(type, owner, direction, level)` 之后 `snapTo(x, y, z, 0, 0)`：
    /// 初速是归一化方向乘 0.1，朝向清零。
    pub fn dragon_fireball(shot: &DragonFireballShot) -> Self {
        let fireball = DragonFireball {
            acceleration_power: ACCELERATION_POWER,
            owner: shot.owner,
            owner_uuid: shot.owner_uuid,
            needs_sync: true,
            sync_velocity: true,
            ..DragonFireball::default()
        };
        let mut entity = Self::new(
            EntityKind::DragonFireball(Box::new(fireball)),
            shot.position,
        );
        entity.delta = shot.direction.normalize().scale(ACCELERATION_POWER);
        entity.y_rot = 0.0;
        entity
    }
}

impl World<'_> {
    /// 生成一枚射出的龙息弹。
    ///
    /// Spawn one fired dragon fireball.
    pub fn spawn_dragon_fireball_shot(&mut self, shot: &DragonFireballShot) -> i32 {
        let entity = self.prepare_entity(Entity::dragon_fireball(shot));
        self.add_prepared_entity(entity)
    }
}

/// `AbstractHurtingProjectile.tick`：射手没了就消失；`applyInertia` → 命中搜索 →
/// `setPos` → 命中。
///
/// `AbstractHurtingProjectile.tick`.
pub fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    let (owner, acceleration_power, first_shot, left_owner) = {
        let EntityKind::DragonFireball(fireball) = &mut me.kind else {
            return;
        };
        fireball.needs_sync = false;
        fireball.sync_velocity = false;
        let first_shot = !fireball.has_been_shot;
        fireball.has_been_shot = true;
        // `EntityReference.getEntity`：移除的主人退回 UUID，重新查找，找不到就返回空。
        // `EntityReference.getEntity`: resolve a removed owner by UUID, returning null if missing.
        let owner = fireball
            .owner
            .filter(|&uid| {
                let mut present = false;
                ctx.with_other(uid, &mut |entity| present = !entity.removed);
                present || ctx.player(uid).is_some()
            })
            .or_else(|| {
                fireball
                    .owner_uuid
                    .and_then(|uuid| resolve_owner(ctx, uuid))
            });
        fireball.owner = owner;
        (
            owner,
            fireball.acceleration_power,
            first_shot,
            fireball.left_owner,
        )
    };
    let inertia = if me.in_water { LIQUID_INERTIA } else { INERTIA };
    me.delta = me
        .delta
        .add(me.delta.normalize().scale(acceleration_power))
        .scale(f64::from(inertia));
    let movement = me.delta;
    let hit = find_hit(me, ctx, movement, owner, left_owner)
        .filter(|h| !super::hooks::rejects_hit(me, || (h.target, h.block, h.location)));
    let position = hit
        .as_ref()
        .map_or_else(|| me.position.add(movement), |hit| hit.location);
    me.position = position;
    rotate_towards_movement(me, movement);
    // `setPos` 之后 `applyEffectsFromBlocks()`，紧接着 `super.tick()` 里的 `handlePortal()`
    // （和凋灵之首一样）。
    // `applyEffectsFromBlocks()` right after `setPos`, then `handlePortal()` inside
    // `super.tick()`, as for the wither skull.
    let triggers = me.apply_effects_along(ctx.blocks(), me.old_position);
    triggers.emit(me, ctx);
    // `Projectile.tick`：首刻在新位置从主人发 `PROJECTILE_SHOOT`。
    // `Projectile.tick`: the first tick posts `PROJECTILE_SHOOT` from the owner.
    if first_shot {
        super::throwable_hit::shoot_event(me, ctx, owner);
    }
    let left_owner = check_left_owner(me, ctx, owner, left_owner);
    if let EntityKind::DragonFireball(fireball) = &mut me.kind {
        fireball.left_owner = left_owner;
    }
    let transiting = me
        .portal_process
        .is_some_and(|process| process.inside_this_tick)
        && me.handle_portal(ctx, crate::portal_travel::DelayKind::Projectile);
    let lava = me.update_projectile_fluid(ctx);
    me.tick_base_fire(lava);
    if transiting {
        return;
    }
    if me.position.y < f64::from(ctx.blocks().min_y() - 64) {
        me.removed = true;
        return;
    }
    if let Some(hit) = hit {
        ctx.emit(Command::DragonFireballImpact(hit), me);
    }
}

/// `ProjectileUtil.rotateTowardsMovement(this, 0.2F)`。
fn rotate_towards_movement(me: &mut Entity, movement: Vec3) {
    if movement.length_sqr() <= 0.0 {
        return;
    }
    let horizontal = (movement.x * movement.x + movement.z * movement.z).sqrt();
    let deg = |radians: f64| (radians * 57.295_776_367_187_5) as f32;
    let target_yaw = deg(mth::atan2(movement.z, movement.x)) + 90.0;
    let target_pitch = deg(mth::atan2(horizontal, movement.y)) - 90.0;
    let near = |old: f32, target: f32| {
        let mut value = old;
        while target - value < -180.0 {
            value -= 360.0;
        }
        while target - value >= 180.0 {
            value += 360.0;
        }
        value
    };
    let EntityKind::DragonFireball(fireball) = &me.kind else {
        return;
    };
    let old_yaw = near(me.y_rot, target_yaw);
    let old_pitch = near(fireball.pitch, target_pitch);
    me.y_rot = mth::lerp_f32(0.2, old_yaw, target_yaw);
    if let EntityKind::DragonFireball(fireball) = &mut me.kind {
        fireball.pitch = mth::lerp_f32(0.2, old_pitch, target_pitch);
    }
}

/// `ProjectileUtil.getHitResultOnMoveVector`：方块先裁，再在终点之前找最近的实体（盒子按
/// `computeMargin` 膨胀）。活着的生物和玩家；末影龙本身 `isPickable` 假，换成它的八个
/// 分体（编号 = 龙的编号 + 1 + 下标）。
///
/// `ProjectileUtil.getHitResultOnMoveVector`; a dragon is replaced by its parts.
fn find_hit(
    me: &Entity,
    ctx: &dyn EntityCtx,
    movement: Vec3,
    owner: Option<EntityUid>,
    left_owner: bool,
) -> Option<DragonFireballHit> {
    let blocks = ctx.blocks();
    let from = me.position;
    let block = clip_including_border(blocks, from, from.add(movement), me.collision_context());
    let to = block.map_or(from.add(movement), |hit| hit.location);
    let area = me
        .bounding_box()
        .expanded_towards(movement.x, movement.y, movement.z)
        .inflated(1.0);
    let margin = f64::from(((me.tick_count - 2) as f32 / 20.0).clamp(0.0, 0.3));
    let mut best: Option<(f64, Vec3, EntityUid)> = None;
    let mut tree = None;
    let mut consider = |uid: EntityUid, bb: Aabb, vehicle| {
        let Some(location) = clip_entity(bb.inflated(margin), from, to) else {
            return;
        };
        let distance = from.distance_to_sqr(location);
        if best.is_none_or(|(nearest, _, _)| distance < nearest)
            && !tree
                .get_or_insert_with(|| OwnerTree::new(ctx, owner, left_owner))
                .excludes(ctx, uid, vehicle)
        {
            best = Some((distance, location, uid));
        }
    };
    let mut parts = Vec::new();
    ctx.for_each_other_in(area, &mut |other| {
        if other.removed {
            return;
        }
        // 船、矿车、末影水晶、点燃的 TNT 和下落方块 `isPickable`：龙息火球不覆写
        // `onHitEntity`，在那里炸开；`noPhysics` 的潜影弹被 `AbstractHurtingProjectile.canHitEntity`
        // 排除。
        // Boats, minecarts, end crystals, primed TNT and falling blocks are pickable: the
        // dragon fireball keeps `onHitEntity` and bursts there; the `noPhysics` shulker bullet
        // is ruled out by `AbstractHurtingProjectile.canHitEntity`.
        if other.is_nonliving_hurting_projectile_target() {
            consider(other.uid, other.bounding_box(), other.vehicle);
            return;
        }
        let KindPublic::Mob(mob) = &other.kind else {
            return;
        };
        if mob.mob_type == MobType::EnderDragon {
            if let Some(boxes) = &mob.dragon_parts {
                parts.extend(
                    boxes
                        .iter()
                        .enumerate()
                        .map(|(index, bb)| (other.uid + 1 + index as i32, *bb)),
                );
            }
        } else if mob.health > 0.0 && !mob.no_physics {
            // `AbstractHurtingProjectile.canHitEntity` 不打 `noPhysics` 的生物。
            // `AbstractHurtingProjectile.canHitEntity` skips `noPhysics` mobs.
            consider(other.uid, other.bounding_box(), other.vehicle);
        }
    });
    blocks.for_each_player(&mut |player: &PlayerView| {
        let bb = player_box(player);
        if player.alive && !player.spectator && bb.intersects(area) {
            consider(player.uid, bb, player.combat.vehicle);
        }
    });
    for (uid, bb) in parts {
        if bb.intersects(area) {
            consider(uid, bb, None);
        }
    }
    match (best, block) {
        (Some((_, location, uid)), _) => Some(DragonFireballHit {
            location,
            target: Some(uid),
            block: None,
        }),
        (None, Some(hit)) => Some(DragonFireballHit {
            location: hit.location,
            target: None,
            block: Some(hit),
        }),
        (None, None) => None,
    }
}

/// `DragonFireball.onHit` 的落地。打中射手本身（UUID 相同）时什么也不做、接着飞；
/// 否则放龙息云、发 2006、消失。
///
/// Landing of `DragonFireball.onHit`.
pub fn impact(me: &mut Entity, world: &mut World<'_>, hit: DragonFireballHit) {
    let EntityKind::DragonFireball(fireball) = &me.kind else {
        return;
    };
    let (owner, owner_uuid) = (fireball.owner, fireball.owner_uuid);
    // `Projectile.onHit`：实体分支 `onHitEntity` 是空的，方块分支 `onHitBlock`；两边都发
    // `PROJECTILE_LAND`。
    match (hit.target, hit.block) {
        (Some(uid), _) => {
            super::throwable_hit::redirect(me, world, uid);
            super::throwable_hit::land_on_entity(me, world, hit.location, owner);
        }
        (None, Some(block)) => {
            super::throwable_hit::hit_block(me, world, block, owner);
            super::throwable_hit::land_on_block(me, world, block, owner);
        }
        (None, None) => {}
    }
    // `ownedBy(entity)`：被打中的实体的 UUID 就是射手的 UUID。分体有自己的 UUID，
    // 所以打中自己的龙的分体照样炸开。
    if hit.target.is_some() && hit.target == owner {
        return;
    }
    let living_owner = owner.filter(|&uid| {
        world.level().player_view(uid).is_some()
            || world
                .level()
                .entity_public(uid)
                .is_some_and(|entity| !entity.removed && matches!(entity.kind, KindPublic::Mob(_)))
    });
    let mut cloud = AreaEffectCloud {
        owner: living_owner,
        owner_uuid: living_owner.and(owner_uuid),
        custom_particle: Some(dragon_breath_particle()),
        duration: 600,
        potion_duration_scale: 0.25,
        ..AreaEffectCloud::default()
    };
    cloud.set_radius(3.0);
    cloud.radius_per_tick = (7.0 - cloud.radius) / cloud.duration as f32;
    cloud.add_effect(&EffectInstance::with_amplifier(
        mob_effect::INSTANT_DAMAGE,
        1,
        1,
    ));
    // `getEntitiesOfClass(LivingEntity, bb.inflate(4, 2, 4))` 里第一个离弹心 4 格以内的活物，
    // 云挪到它脚下。
    let area = me.bounding_box().inflate(4.0, 2.0, 4.0);
    let mut at = me.position;
    for position in world.living_positions_in(area) {
        if position.distance_to_sqr(me.position) < 16.0 {
            at = position;
            break;
        }
    }
    let silent = false;
    world.level_event(2006, me.block_position(), if silent { -1 } else { 1 });
    world.spawn_entity(area_effect_cloud::entity(at, cloud));
    me.removed = true;
}

/// `PowerParticleOption.create(DRAGON_BREATH, 1.0F)` 的存档形式。
pub fn dragon_breath_particle() -> Tag {
    Tag::Compound(vec![
        (
            "type".to_owned(),
            Tag::String("minecraft:dragon_breath".to_owned()),
        ),
        ("power".to_owned(), Tag::Float(1.0)),
    ])
}
