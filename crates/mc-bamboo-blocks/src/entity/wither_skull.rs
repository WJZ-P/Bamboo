//! 凋灵之首，官方 `WitherSkull`（`AbstractHurtingProjectile` 的一支）。
//!
//! 飞行照 `AbstractHurtingProjectile.tick`：`applyInertia` 每刻沿速度方向加
//! `accelerationPower=0.1` 再按惯性缩放（普通 0.95、蓝色危险 0.73，水中 0.8 并发
//! 4 个气泡粒子），初速是归一化方向乘 0.1；沿本刻速度找方块和实体命中，命中就
//! 爆炸并消失。命中实体先造成 8 点 `wither_skull` 伤害，再按难度挂凋零效果；
//! 蓝色的爆炸把非 `#wither_immune` 方块的抗性压到 0.8，能真的炸掉方块。
//!
//! The wither skull, vanilla `WitherSkull` (an `AbstractHurtingProjectile`).
//! Flight follows `AbstractHurtingProjectile.tick`: `applyInertia` adds
//! `accelerationPower=0.1` along the velocity then scales by inertia (0.95
//! normal, 0.73 dangerous, 0.8 in water with four bubble particles); the
//! initial velocity is the normalized direction times 0.1. It searches for a
//! block/entity hit along this tick's movement and explodes on contact. An
//! entity hit deals 8 `wither_skull` damage plus a difficulty-scaled wither
//! effect; a dangerous skull caps destroyable blocks' blast resistance at 0.8.

use mc_bamboo_core::{Aabb, Direction, Vec3, mth};
use mc_bamboo_data::registries::{entity_type as types, mob_effect};

use super::{
    Entity, EntityKind, EntityUid, KindPublic,
    arrow::{clip_entity, clip_including_border, player_box},
    ctx::{Command, EntityCtx, PlayerView},
    mob::{DamageKind, DamageSource, effects::EffectInstance},
};
use crate::World;

/// `AbstractHurtingProjectile.getInertia()`（普通头）。
///
/// `AbstractHurtingProjectile.getInertia()` (normal skull).
pub const INERTIA: f32 = 0.95;
/// `WitherSkull.getInertia()`（蓝色危险头）。
///
/// `WitherSkull.getInertia()` (dangerous skull).
pub const DANGEROUS_INERTIA: f32 = 0.73;
/// `AbstractHurtingProjectile.getLiquidInertia()`（水中分支，危险头不覆盖）。
///
/// `AbstractHurtingProjectile.getLiquidInertia()` (water branch, not overridden).
pub const LIQUID_INERTIA: f32 = 0.8;
/// `AbstractHurtingProjectile.accelerationPower`：初速乘数与每刻加速量。
///
/// `AbstractHurtingProjectile.accelerationPower`: initial-speed factor and
/// the per-tick acceleration.
pub const ACCELERATION_POWER: f64 = 0.1;
/// `WitherSkull.onHit` 的爆炸强度。
///
/// Blast power of `WitherSkull.onHit`.
pub const EXPLOSION_RADIUS: f32 = 1.0;
/// `WitherSkull.getBlockExplosionResistance` 对蓝色头可破坏方块的上限。
///
/// The resistance cap `WitherSkull.getBlockExplosionResistance` applies to
/// destroyable blocks for a dangerous skull.
pub const DANGEROUS_RESISTANCE_CAP: f32 = 0.8;

/// `WitherSkull` 自己的状态。
///
/// The `WitherSkull`'s own state.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WitherSkull {
    pub acceleration_power: f64,
    pub owner: Option<EntityUid>,
    pub owner_uuid: Option<[u8; 16]>,
    /// `DATA_DANGEROUS`：蓝色危险头。
    ///
    /// `DATA_DANGEROUS`: the blue dangerous skull.
    pub dangerous: bool,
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

impl WitherSkull {
    pub fn new(dangerous: bool) -> Self {
        Self {
            dangerous,
            acceleration_power: ACCELERATION_POWER,
            ..Self::default()
        }
    }

    pub(crate) fn public(&self) -> WitherSkullPublic {
        WitherSkullPublic {
            acceleration_power: self.acceleration_power,
            owner: self.owner,
            dangerous: self.dangerous,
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
pub struct WitherSkullPublic {
    /// 随速度一起同步的加速度。 / Acceleration sent with velocity updates.
    pub acceleration_power: f64,
    pub owner: Option<EntityUid>,
    pub dangerous: bool,
    pub pitch: f32,
    pub needs_sync: bool,
    pub sync_velocity: bool,
}

/// 一次射出凋灵之首的输入（`performRangedAttack`）。
///
/// Input for one wither-skull shot (`performRangedAttack`).
#[derive(Debug, Clone, PartialEq)]
pub struct WitherSkullShot {
    pub position: Vec3,
    /// 从头部指向目标的向量，构造时归一化。
    ///
    /// Vector from the head to the target, normalized on construction.
    pub direction: Vec3,
    pub dangerous: bool,
    pub owner: Option<EntityUid>,
    pub owner_uuid: Option<[u8; 16]>,
    /// `AbstractHurtingProjectile` 构造用 owner 的 `getYRot()` 作初始朝向（不是射弹方向）。
    ///
    /// `AbstractHurtingProjectile` sets the initial facing from the owner's
    /// `getYRot()`, not from the projectile direction.
    pub owner_y_rot: f32,
    /// 同上，owner 的 `getXRot()`（pitch）。
    ///
    /// Likewise the owner's `getXRot()` (pitch).
    pub owner_x_rot: f32,
}

impl Entity {
    pub fn wither_skull(shot: &WitherSkullShot) -> Self {
        let mut skull = WitherSkull::new(shot.dangerous);
        skull.owner = shot.owner;
        skull.owner_uuid = shot.owner_uuid;
        Self::new(EntityKind::WitherSkull(Box::new(skull)), shot.position)
    }

    /// `AbstractHurtingProjectile` 构造：`assignDirectionalMovement` 把归一化方向
    /// 乘 `accelerationPower=0.1` 作初速；`setRot` 用 owner 的朝向，不抽散布随机数。
    ///
    /// `AbstractHurtingProjectile` construction: `assignDirectionalMovement`
    /// scales the normalized direction by `accelerationPower=0.1`; `setRot`
    /// uses the owner's facing, no spread draws.
    pub fn shoot_wither_skull(&mut self, shot: &WitherSkullShot) {
        let movement = shot.direction.normalize().scale(ACCELERATION_POWER);
        self.delta = movement;
        let EntityKind::WitherSkull(skull) = &mut self.kind else {
            return;
        };
        skull.needs_sync = true;
        skull.sync_velocity = true;
        self.y_rot = shot.owner_y_rot;
        skull.pitch = shot.owner_x_rot;
    }
}

impl World<'_> {
    /// 生成一枚射出的凋灵之首。
    ///
    /// Spawn one fired wither skull.
    pub fn spawn_wither_skull_shot(&mut self, shot: &WitherSkullShot) -> i32 {
        let mut entity = self.prepare_entity(Entity::wither_skull(shot));
        entity.shoot_wither_skull(shot);
        self.add_prepared_entity(entity)
    }
}

/// 一次命中：`block` 是方块命中（含方向），`target` 是被打中的实体。
///
/// One hit: `block` is a block hit (with face); `target` is an entity hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WitherSkullHit {
    pub location: Vec3,
    pub face: Option<Direction>,
    pub target: Option<(EntityUid, bool)>,
    pub block: Option<crate::context::BlockHit>,
}

/// `AbstractHurtingProjectile.applyInertia()`：沿速度方向加 `accelerationPower`
/// 再按惯性缩放；水中用 `getLiquidInertia()`，否则 `getInertia()`（危险头 0.73）。
///
/// `AbstractHurtingProjectile.applyInertia()`: add `accelerationPower` along
/// the velocity then scale by inertia; water uses `getLiquidInertia()`, otherwise
/// `getInertia()` (0.73 for a dangerous skull).
pub fn apply_inertia(delta: Vec3, in_water: bool, dangerous: bool) -> Vec3 {
    apply_acceleration(delta, in_water, dangerous, ACCELERATION_POWER)
}

fn apply_acceleration(delta: Vec3, in_water: bool, dangerous: bool, power: f64) -> Vec3 {
    let inertia = if in_water {
        LIQUID_INERTIA
    } else if dangerous {
        DANGEROUS_INERTIA
    } else {
        INERTIA
    };
    delta
        .add(delta.normalize().scale(power))
        .scale(f64::from(inertia))
}

/// `AbstractHurtingProjectile.tick`：`applyInertia` → 命中搜索 → `setPos` → `onHit`。
///
/// `AbstractHurtingProjectile.tick`: `applyInertia` → hit search → `setPos` → `onHit`.
pub fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    let (dangerous, power, first_shot, owner, left_owner) = {
        let EntityKind::WitherSkull(skull) = &mut me.kind else {
            return;
        };
        skull.needs_sync = false;
        skull.sync_velocity = false;
        let first_shot = !skull.has_been_shot;
        skull.has_been_shot = true;
        // `getOwner()` 按 UUID 解析读档后的主人。
        // `getOwner()` resolves the owner by UUID after a reload.
        let owner = skull.owner.or_else(|| {
            skull
                .owner_uuid
                .and_then(|uuid| super::arrow::resolve_owner(ctx, uuid))
        });
        skull.owner = owner;
        (
            skull.dangerous,
            skull.acceleration_power,
            first_shot,
            owner,
            skull.left_owner,
        )
    };
    let in_water = me.in_water;
    // `applyInertia()` 水中分支的 4 个 BUBBLE 粒子用的是 `Level.addParticle`，服务端
    // 是空操作（`ServerLevel` 没有覆写），粒子只在客户端自己画，服务端不发包；
    // 惯性照常换成 `getLiquidInertia()`。
    // The water branch's four BUBBLE particles use `Level.addParticle`, a no-op on
    // the server (`ServerLevel` does not override it), so the client draws them and
    // nothing is sent; only the inertia switches to `getLiquidInertia()`.
    me.delta = apply_acceleration(me.delta, in_water, dangerous, power);
    let movement = me.delta;
    let hit = find_hit(me, ctx, movement, owner, left_owner).filter(|h| {
        !super::hooks::rejects_hit(me, || (h.target.map(|(uid, _)| uid), h.block, h.location))
    });
    let position = hit
        .as_ref()
        .map_or_else(|| me.position.add(movement), |hit| hit.location);
    me.position = position;
    // `ProjectileUtil.rotateTowardsMovement(this, 0.2F)`：先把上一刻角度平移到
    // 目标角度的 [-180, 180) 邻域，再用 0.2 系数 lerp（否则 180° 会往反方向转）。
    // `ProjectileUtil.rotateTowardsMovement(this, 0.2F)`: shift last tick's angle
    // into the target's [-180, 180) neighbourhood before lerping.
    if movement.length_sqr() > 0.0 {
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
        let EntityKind::WitherSkull(skull) = &me.kind else {
            return;
        };
        let old_yaw = near(me.y_rot, target_yaw);
        let old_pitch = near(skull.pitch, target_pitch);
        me.y_rot = mth::lerp_f32(0.2, old_yaw, target_yaw);
        let EntityKind::WitherSkull(skull) = &mut me.kind else {
            return;
        };
        skull.pitch = mth::lerp_f32(0.2, old_pitch, target_pitch);
    }
    // `AbstractHurtingProjectile.tick`：`setPos` 之后 `applyEffectsFromBlocks()`，紧接着
    // `super.tick()` 里的 `handlePortal()`。
    // `AbstractHurtingProjectile.tick`: `applyEffectsFromBlocks()` right after `setPos`,
    // followed by `handlePortal()` inside `super.tick()`.
    let triggers = me.apply_effects_along(ctx.blocks(), me.old_position);
    triggers.emit(me, ctx);
    // `Projectile.tick`：首刻在新位置从主人发 `PROJECTILE_SHOOT`。
    // `Projectile.tick`: the first tick posts `PROJECTILE_SHOOT` from the owner.
    if first_shot {
        super::throwable_hit::shoot_event(me, ctx, owner);
    }
    // `Projectile.tick` 的 `checkLeftOwner()`：在新位置上判断，下一刻的命中搜索才用到。
    // `Projectile.tick`'s `checkLeftOwner()`: judged at the new position, used by the next
    // tick's hit search.
    let left = super::arrow::check_left_owner(me, ctx, owner, left_owner);
    if let EntityKind::WitherSkull(skull) = &mut me.kind {
        skull.left_owner = left;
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
    }
    // 风弹的 `getMaxY() + 30` 那一支只在 `AbstractWindCharge.tick`；凋灵之首、
    // `AbstractHurtingProjectile` 和 `Projectile` 都没有，高空照样飞。
    // The `getMaxY() + 30` branch lives only in `AbstractWindCharge.tick`; neither
    // `WitherSkull`, `AbstractHurtingProjectile` nor `Projectile` has it, so a high skull
    // keeps flying.
    if let Some(hit) = hit {
        ctx.emit(Command::WitherSkullImpact(hit), me);
        me.removed = true;
    }
}

/// `ProjectileUtil.getHitResultOnMoveVector`，命中实体盒按 `computeMargin` 膨胀。
/// `AbstractHurtingProjectile.canHitEntity` 要 `canBeHitByProjectile()`（活着且 `isPickable`）
/// 而且不是 `noPhysics`：别的凋灵之首不可拾取，打不到；风弹和火球在
/// `#redirectable_projectile` 里可拾取，打得到；潜影弹、末影龙、无重力的盔甲架这些
/// `noPhysics` 的实体打不到，末影龙打中的是分体。`Projectile.canHitEntity` 的主人一半：还没离开
/// 主人时，主人骑乘树上的实体（主人自己、它的载具和同车乘客）打不到，见
/// [`super::arrow::OwnerTree`]。
///
/// `ProjectileUtil.getHitResultOnMoveVector`, with the entity box inflated by
/// `computeMargin`. `AbstractHurtingProjectile.canHitEntity` needs `canBeHitByProjectile()`
/// (alive and `isPickable`) and no `noPhysics`: other wither skulls are not pickable and are
/// never hit; wind charges and fireballs are pickable through `#redirectable_projectile` and
/// are hit; `noPhysics` entities such as shulker bullets, the ender dragon and armour stands
/// without gravity are not, and the dragon is hit through its parts. The owner half of
/// `Projectile.canHitEntity`: before leaving its owner, nothing in the owner's riding tree (the
/// owner, its vehicle and fellow riders) is hit; see [`super::arrow::OwnerTree`].
fn find_hit(
    me: &Entity,
    ctx: &dyn EntityCtx,
    movement: Vec3,
    owner: Option<EntityUid>,
    left_owner: bool,
) -> Option<WitherSkullHit> {
    let blocks = ctx.blocks();
    let from = me.position;
    let block = clip_including_border(blocks, from, from.add(movement), me.collision_context());
    let to = block.map_or(from.add(movement), |hit| hit.location);
    let area = me
        .bounding_box()
        .expanded_towards(movement.x, movement.y, movement.z)
        .inflated(1.0);
    let margin = f64::from(((me.tick_count - 2) as f32 / 20.0).clamp(0.0, 0.3));
    let mut best: Option<(f64, Vec3, EntityUid, bool)> = None;
    let mut consider = |uid: EntityUid, bb: Aabb, player: bool| {
        let Some(location) = clip_entity(bb.inflated(margin), from, to) else {
            return;
        };
        let distance = from.distance_to_sqr(location);
        if best.is_none_or(|(nearest, _, _, _)| distance < nearest) {
            best = Some((distance, location, uid, player));
        }
    };
    let tree = super::arrow::OwnerTree::new(ctx, owner, left_owner);
    let mut parts = Vec::new();
    ctx.for_each_other_in(area, &mut |other| {
        if other.removed
            || matches!(other.kind, KindPublic::WitherSkull(_))
            || super::arrow::collect_dragon_parts(other, area, &mut parts)
            || tree.excludes(ctx, other.uid, other.vehicle)
        {
            return;
        }
        // `AbstractHurtingProjectile.canHitEntity`：末影水晶、点燃的 TNT 和下落方块也算，
        // `noPhysics` 的潜影弹和生物不算。
        // `AbstractHurtingProjectile.canHitEntity`: end crystals, primed TNT and falling blocks
        // count too; the `noPhysics` shulker bullet and mobs do not.
        if matches!(&other.kind, KindPublic::Mob(mob) if mob.health > 0.0 && !mob.no_physics)
            || other.is_nonliving_hurting_projectile_target()
        {
            consider(other.uid, other.bounding_box(), false);
        }
    });
    blocks.for_each_player(&mut |player: &PlayerView| {
        let bb = player_box(player);
        if player.alive
            && !player.spectator
            && bb.intersects(area)
            && !tree.excludes(ctx, player.uid, player.combat.vehicle)
        {
            consider(player.uid, bb, true);
        }
    });
    for (uid, bb) in parts {
        consider(uid, bb, false);
    }
    match (best, block) {
        (Some((_, location, uid, player)), _) => Some(WitherSkullHit {
            location,
            face: None,
            target: Some((uid, player)),
            block: None,
        }),
        (None, Some(hit)) => Some(WitherSkullHit {
            location: hit.location,
            face: Some(hit.face),
            target: None,
            block: Some(hit),
        }),
        (None, None) => None,
    }
}

/// [`Command::WitherSkullImpact`] 的落地：`WitherSkull.onHitEntity` 的 8 点伤害与
/// 凋零效果、`WitherSkull.onHit` 的 1 格 `MOB` 爆炸（蓝色头降低方块抗性）。
///
/// Landing of [`Command::WitherSkullImpact`]: the 8-point hit and wither effect of
/// `WitherSkull.onHitEntity` and the 1-block `MOB` blast of `WitherSkull.onHit`
/// (a dangerous skull caps block blast resistance).
pub fn impact(me: &Entity, world: &mut World<'_>, hit: WitherSkullHit) {
    let EntityKind::WitherSkull(skull) = &me.kind else {
        return;
    };
    let dangerous = skull.dangerous;
    let owner = skull.owner;
    if let Some((target, player)) = hit.target {
        super::throwable_hit::redirect(me, world, target);
        // `onHitEntity`：owner 是 LivingEntity 时 8 点 `wither_skull`，无 owner 时
        // 5 点 `magic()`。
        // `onHitEntity`: 8 `wither_skull` damage when the owner is a
        // LivingEntity, 5 `magic()` damage otherwise.
        let owner_mob = owner
            .and_then(|uid| world.level().entity_public(uid))
            .filter(|public| matches!(public.kind, KindPublic::Mob(_)));
        let owner_player = owner.and_then(|uid| world.level().player_view(uid));
        let (kind, amount) = if owner.is_some() {
            (DamageKind::WitherSkull, 8.0_f32)
        } else {
            (DamageKind::Magic, 5.0_f32)
        };
        let mut damage = DamageSource::environment(kind);
        damage.direct = Some(me.id);
        damage.attacker = owner;
        damage.attacker_is_player = owner_player.is_some();
        damage.creative_player = owner_player.is_some_and(|p| p.creative);
        damage.attacker_may_build = owner_player.is_none_or(|p| matches!(p.game_mode, 0 | 1));
        damage.scale_when_non_player = owner_mob.is_some();
        damage.position = Some(me.position);
        damage.projectile_motion = Some(me.delta);
        if owner.is_some() {
            damage.post_attack = super::mob::PostAttack::OnHurt;
        }
        let is_attached = !player
            && world
                .level()
                .entity_public(target)
                .is_some_and(|public| super::hanging::is_block_attached_public(&public.kind));
        // 船和矿车和依附实体一样不是活体：打掉了（`isAlive()` 假）也给主人回血，不跑被打者
        // 一侧的命中后效果，也不挂凋零。
        // Boats and minecarts are not living, like block-attached entities: destroying one
        // (`isAlive()` false) still heals the owner, with no victim-side post-attack effects
        // and no wither effect.
        let is_vehicle = !player && !is_attached && super::throwable_hit::is_vehicle(world, target);
        let hurt = if player {
            world.hurt_player_from_mob(target, damage, amount, None)
        } else if is_attached {
            super::hanging::hurt_from_damage_source(world, target, &damage, amount)
        } else if is_vehicle {
            super::throwable_hit::hurt_vehicle(me, world, target, &damage, amount)
        } else {
            world.hurt_mob(target, damage, amount)
        };
        let non_living = is_attached || is_vehicle;
        if hurt {
            // 有主人时：目标还活着就跑 `EnchantmentHelper.doPostAttackEffects`（被打者的荆棘
            // 反打凋灵），被打死则 `owner.heal(5.0)`。
            // With an owner: while the target is alive vanilla runs
            // `EnchantmentHelper.doPostAttackEffects` (the victim's Thorns hits the wither);
            // a killed target makes `owner.heal(5.0)`.
            // 末影龙的分体不在表里，也从不移除：`isAlive()` 恒真。
            // A dragon part is not in the table and is never removed: `isAlive()` holds.
            let target_alive = if player || world.is_dragon_part(target) {
                true
            } else if non_living {
                world.entity(target).is_some_and(|e| !e.removed)
            } else {
                let mut alive = false;
                world.with_entity_mut(target, &mut |entity| {
                    alive = entity.kind.mob().is_some_and(|mob| mob.health > 0.0);
                });
                alive
            };
            if target_alive && owner.is_some() && !non_living {
                let victim = if player {
                    // 当场落地时看玩家这一刻还活着没有；延后的伤害由落地的一方补跑。
                    // A hit landed now checks whether the player is still alive; a deferred
                    // hit is run by whoever lands it.
                    world
                        .level()
                        .player_view(target)
                        .filter(|view| view.alive)
                        .map(|_| super::post_attack::Victim::Player(target))
                } else {
                    Some(super::post_attack::Victim::Mob(target))
                };
                if let Some(victim) = victim {
                    super::post_attack::after_world_hit(world, None, victim, &damage);
                }
            }
            if !target_alive && let Some(owner_id) = owner {
                world.with_entity_mut(owner_id, &mut |entity| {
                    entity.with_mob(|_, mob| {
                        let max = mob
                            .attributes
                            .value(mc_bamboo_data::registries::attribute::MAX_HEALTH)
                            as f32;
                        mob.health = (mob.health + 5.0).min(max);
                    });
                });
            }
            // `onHitEntity` 结尾：难度 NORMAL 给 200 刻、HARD 给 800 刻的 2 级凋零（仅活体）。
            // `onHitEntity` tail: NORMAL gives 200 ticks, HARD 800 ticks of wither II (living only).
            let ticks = match world.difficulty_id() {
                2 => 20 * 10,
                3 => 20 * 40,
                _ => 0,
            };
            if ticks > 0 && player {
                // 玩家也是 `LivingEntity`：同样挂上，来源是 `getEffectSource()`。
                // A player is a `LivingEntity` too: it gets the same effect, sourced from
                // `getEffectSource()`.
                world.give_player_effect_from(
                    target,
                    EffectInstance::with_amplifier(mob_effect::WITHER, ticks, 1),
                    Some(crate::entity::mob::effects::EffectSource::owned(me, owner)),
                );
            } else if ticks > 0 && !non_living {
                world.give_mob_effect(
                    target,
                    EffectInstance::with_amplifier(mob_effect::WITHER, ticks, 1),
                );
            }
        }
        super::throwable_hit::land_on_entity(me, world, hit.location, owner);
    } else if let Some(block) = hit.block {
        super::throwable_hit::hit_block(me, world, block, owner);
        super::throwable_hit::land_on_block(me, world, block, owner);
    }
    // `WitherSkull.onHit`：`level.explode(this, getX(), getY(), getZ(), 1.0F, false, MOB)`。
    // `WitherSkull.onHit`: `level.explode(this, getX(), getY(), getZ(), 1.0F, false, MOB)`.
    let source = Box::new(me.clone().split().public);
    // 插件事件（Paper 的 `ExplosionPrimeEvent`）：拒绝时不炸，凋灵之首照样消失。
    // The plugin event: refused, nothing explodes and the skull is still gone.
    if world.vetoes_explosion_prime(&source, me.position, EXPLOSION_RADIUS, false) {
        return;
    }
    world.explode_mob(
        &source,
        me.position,
        EXPLOSION_RADIUS,
        dangerous.then_some(DANGEROUS_RESISTANCE_CAP),
    );
}

/// `EntityType.WITHER_SKULL`。
pub const ENTITY_TYPE: i32 = types::WITHER_SKULL;

#[cfg(test)]
mod tests {
    use mc_bamboo_nbt::Tag;

    use super::*;

    fn sample_shot(dangerous: bool) -> WitherSkullShot {
        WitherSkullShot {
            position: Vec3::new(1.0, 65.0, 2.0),
            direction: Vec3::new(0.0, 0.0, 10.0),
            dangerous,
            owner: Some(7),
            owner_uuid: None,
            owner_y_rot: 0.0,
            owner_x_rot: 0.0,
        }
    }

    /// `AbstractHurtingProjectile.getInertia()` = 0.95；`WitherSkull` 危险头 = 0.73；
    /// 水中 `getLiquidInertia()` = 0.8；`accelerationPower` = 0.1；水里每刻 4 个气泡。
    ///
    /// `AbstractHurtingProjectile.getInertia()` = 0.95; dangerous `WitherSkull` =
    /// 0.73; `getLiquidInertia()` = 0.8 in water; `accelerationPower` = 0.1;
    /// four bubbles per water tick.
    #[test]
    fn inertia_values_match_bytecode() {
        assert_eq!(INERTIA, 0.95);
        assert_eq!(DANGEROUS_INERTIA, 0.73);
        assert_eq!(LIQUID_INERTIA, 0.8);
        assert_eq!(ACCELERATION_POWER, 0.1);
        assert_eq!(EXPLOSION_RADIUS, 1.0);
        assert_eq!(DANGEROUS_RESISTANCE_CAP, 0.8);
    }

    /// `applyInertia`：先沿速度方向加 0.1，再按三种惯性缩放；水中不看 dangerous。
    ///
    /// `applyInertia`: add 0.1 along the velocity then scale by the inertia;
    /// the water branch ignores `dangerous`.
    #[test]
    fn apply_inertia_uses_acceleration_and_inertia() {
        let unit = Vec3::new(0.0, 0.0, 1.0);
        let accel = 1.0 + ACCELERATION_POWER;
        let normal = apply_inertia(unit, false, false);
        assert!((normal.z - accel * f64::from(INERTIA)).abs() < 1e-9);
        let dangerous = apply_inertia(unit, false, true);
        assert!((dangerous.z - accel * f64::from(DANGEROUS_INERTIA)).abs() < 1e-9);
        let water_normal = apply_inertia(unit, true, false);
        let water_dangerous = apply_inertia(unit, true, true);
        assert!((water_normal.z - accel * f64::from(LIQUID_INERTIA)).abs() < 1e-9);
        assert_eq!(water_normal, water_dangerous);
        // 非单位方向：normalize 只取方向，加速量仍是 0.1 而不是长度比例。
        let diagonal = apply_inertia(Vec3::new(0.0, 0.0, 10.0), false, false);
        assert!((diagonal.z - (10.0 + ACCELERATION_POWER) * f64::from(INERTIA)).abs() < 1e-9);
    }

    /// `shoot` 把方向归一化再乘 0.1 作初速，不抽散布随机数。
    ///
    /// `shoot` normalizes the direction and scales it by 0.1 into the initial
    /// velocity, with no spread draw.
    #[test]
    fn shooting_normalizes_the_direction() {
        let shot = sample_shot(true);
        let mut entity = Entity::wither_skull(&shot);
        entity.shoot_wither_skull(&shot);
        assert!(entity.delta.x.abs() < 1e-9);
        assert!(entity.delta.y.abs() < 1e-9);
        assert!((entity.delta.z - ACCELERATION_POWER).abs() < 1e-9);
        let EntityKind::WitherSkull(skull) = &entity.kind else {
            panic!("wither skull");
        };
        assert!(skull.dangerous);
        assert_eq!(skull.owner, Some(7));
        assert!(!skull.has_been_shot);
    }

    /// `WitherSkull.addAdditionalSaveData` 写 `dangerous` 键（蓝色头为 1）。
    ///
    /// `WitherSkull.addAdditionalSaveData` writes the `dangerous` key (1 for blue).
    #[test]
    fn save_writes_the_dangerous_flag() {
        let shot = sample_shot(true);
        let mut entity = Entity::wither_skull(&shot);
        entity.shoot_wither_skull(&shot);
        entity.id = 42;
        let tag = crate::archive::entity::write_entity(&entity.split()).expect("save");
        let Tag::Compound(entries) = &tag else {
            panic!("entity NBT is a compound");
        };
        assert!(
            entries
                .iter()
                .any(|(name, value)| name == "dangerous" && *value == Tag::Byte(1))
        );
    }
}
