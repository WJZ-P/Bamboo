//! 风弹，官方 `AbstractWindCharge` / `WindCharge` / `BreezeWindCharge`。
//!
//! 飞行照 `AbstractHurtingProjectile.tick`：惯性 1、加速度 0、无重力，沿本刻速度
//! 找方块和实体命中；命中时走统一的爆炸路径（`explosion.rs` 的
//! `ExplosionInteraction.TRIGGER`），不破坏方块但会开门 / 按钮 / 拉杆，并按曝光度
//! 击退范围内的生物和玩家。玩家 / 旋风人 / 不祥物品生成器都用同一份实体结构。

use mc_bamboo_core::{Aabb, Direction, Vec3};
use mc_bamboo_data::registries::entity_type as types;

use super::{
    Entity, EntityKind, EntityUid, KindPublic,
    arrow::{
        OwnerTree, check_left_owner, clip_entity, clip_including_border, player_box, resolve_owner,
        rotation,
    },
    ctx::{Command, EntityCtx, PlayerView},
};
use crate::{ExplosionStyle, World};

thread_local! {
    static NO_MARGIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 由 `mob-oracle` 按 `--break-self-test breeze_margin` 设置，其他驱动不调用。
/// 为真时 `find_hit` 不给实体盒加 `computeMargin` 膨胀（复刻修复前的旧行为）。
///
/// Set by `mob-oracle` from `--break-self-test breeze_margin`; no other driver calls
/// this. When true, `find_hit` does not inflate the entity box by `computeMargin` (the
/// pre-fix behaviour).
pub fn set_oracle_no_margin(value: bool) {
    NO_MARGIN.with(|cell| cell.set(value));
}

/// `WindCharge.RADIUS` / `BreezeWindCharge.RADIUS`。
pub const PLAYER_RADIUS: f32 = 1.2;
pub const BREEZE_RADIUS: f32 = 3.0;
/// `SimpleExplosionDamageCalculator(true, false, 1.22f, ...)` 的击退倍率。
pub const PLAYER_KNOCKBACK: f32 = 1.22;
/// `WindCharge.noDeflectTicks`。
pub const NO_DEFLECT_TICKS: i32 = 5;

/// 两种风弹。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindChargeVariant {
    #[default]
    Player,
    Breeze,
}

impl WindChargeVariant {
    pub const fn entity_type(self) -> i32 {
        match self {
            Self::Player => types::WIND_CHARGE,
            Self::Breeze => types::BREEZE_WIND_CHARGE,
        }
    }

    pub const fn radius(self) -> f32 {
        match self {
            Self::Player => PLAYER_RADIUS,
            Self::Breeze => BREEZE_RADIUS,
        }
    }

    /// `EXPLOSION_DAMAGE_CALCULATOR` 的 `getKnockbackMultiplier`。
    pub const fn knockback(self) -> f32 {
        match self {
            Self::Player => PLAYER_KNOCKBACK,
            Self::Breeze => 1.0,
        }
    }

    /// `WindCharge.explode` / `BreezeWindCharge.explode` 传给 `Level.explode` 的粒子和音效：
    /// 都是 `GUST_EMITTER_SMALL` / `GUST_EMITTER_LARGE`，音效分 `WIND_CHARGE_BURST` 和
    /// `BREEZE_WIND_CHARGE_BURST`。
    ///
    /// The particles and sound `WindCharge.explode` / `BreezeWindCharge.explode` pass to
    /// `Level.explode`.
    pub const fn style(self) -> ExplosionStyle {
        match self {
            Self::Player => ExplosionStyle::WindCharge,
            Self::Breeze => ExplosionStyle::BreezeWindCharge,
        }
    }
}

/// `AbstractWindCharge` / `WindCharge` 自己的状态。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WindCharge {
    /// `AbstractHurtingProjectile.accelerationPower`。
    pub acceleration_power: f64,
    pub variant: WindChargeVariant,
    pub owner: Option<EntityUid>,
    pub owner_uuid: Option<[u8; 16]>,
    /// `xRot`。
    pub pitch: f32,
    /// `Projectile.leftOwner` / `hasBeenShot`。
    pub left_owner: bool,
    pub has_been_shot: bool,
    /// 投射物独立保存的破坏谓词。 / The projectile's own saved break predicate.
    pub can_break: Option<Box<mc_bamboo_protocol::components::ComponentValue>>,
    /// `WindCharge.noDeflectTicks`。
    pub no_deflect_ticks: i32,
    pub needs_sync: bool,
    pub sync_velocity: bool,
    /// `Entity.invulnerable`（存档 `Invulnerable`）：`AbstractHurtingProjectile.hurtServer` 恒假，
    /// 只有长矛看它（`isInvulnerableToPiercingWeapon`）。
    ///
    /// `Entity.invulnerable` (saved as `Invulnerable`): `AbstractHurtingProjectile.hurtServer` is
    /// always false, so only spears read it (`isInvulnerableToPiercingWeapon`).
    pub invulnerable: bool,
}

impl WindCharge {
    pub fn new(variant: WindChargeVariant) -> Self {
        Self {
            variant,
            acceleration_power: 0.0,
            no_deflect_ticks: if variant == WindChargeVariant::Player {
                NO_DEFLECT_TICKS
            } else {
                0
            },
            ..Self::default()
        }
    }

    pub(crate) fn public(&self, fire: i32) -> WindChargePublic {
        WindChargePublic {
            acceleration_power: self.acceleration_power,
            variant: self.variant,
            owner: self.owner,
            pitch: self.pitch,
            on_fire: fire > 0,
            needs_sync: self.needs_sync,
            sync_velocity: self.sync_velocity,
        }
    }
}

/// 同步层要读的那一半。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindChargePublic {
    /// 随速度一起同步的加速度。 / Acceleration sent with velocity updates.
    pub acceleration_power: f64,
    pub variant: WindChargeVariant,
    pub owner: Option<EntityUid>,
    pub pitch: f32,
    pub on_fire: bool,
    pub needs_sync: bool,
    pub sync_velocity: bool,
}

/// 一次射出风弹的输入（`Projectile.shoot` / `spawnProjectileUsingShoot`）。
#[derive(Debug, Clone, PartialEq)]
pub struct WindChargeShot {
    pub position: Vec3,
    pub direction: Vec3,
    pub power: f32,
    pub uncertainty: f32,
    pub variant: WindChargeVariant,
    pub owner: Option<EntityUid>,
    pub owner_uuid: Option<[u8; 16]>,
}

impl Entity {
    pub fn wind_charge(shot: &WindChargeShot) -> Self {
        let mut charge = WindCharge::new(shot.variant);
        charge.owner = shot.owner;
        charge.owner_uuid = shot.owner_uuid;
        Self::new(EntityKind::WindCharge(Box::new(charge)), shot.position)
    }

    /// `Projectile.shoot`：归一化 → 按 XYZ 抽散布 → 乘力度 → 设朝向。
    pub fn shoot_wind_charge(&mut self, shot: &WindChargeShot) {
        let spread = 0.0172275 * f64::from(shot.uncertainty);
        let movement = shot
            .direction
            .normalize()
            .add(Vec3::new(
                self.random.triangle(0.0, spread),
                self.random.triangle(0.0, spread),
                self.random.triangle(0.0, spread),
            ))
            .scale(f64::from(shot.power));
        let EntityKind::WindCharge(charge) = &mut self.kind else {
            return;
        };
        self.delta = movement;
        charge.needs_sync = true;
        charge.sync_velocity = true;
        let (yaw, pitch) = rotation(movement);
        self.y_rot = yaw;
        charge.pitch = pitch;
    }
}

impl World<'_> {
    /// 生成一枚射出的风弹：先分配 ID / 种子（构造函数里的 UUID），再按 `shoot` 取散布。
    pub fn spawn_wind_charge_shot(&mut self, shot: &WindChargeShot) -> i32 {
        let mut entity = self.prepare_entity(Entity::wind_charge(shot));
        entity.shoot_wind_charge(shot);
        self.add_prepared_entity(entity)
    }
}

/// `WindCharge.tick` 在父类刻结束后推进防偏转计时。
///
/// `WindCharge.tick` advances its deflection cooldown after the parent tick returns.
pub fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    tick_abstract_wind_charge(me, ctx);
    if let EntityKind::WindCharge(charge) = &mut me.kind
        && charge.variant == WindChargeVariant::Player
        && charge.no_deflect_ticks > 0
    {
        charge.no_deflect_ticks -= 1;
    }
}

/// `AbstractHurtingProjectile.tick`：`applyInertia` → 命中搜索 → `setPos` → `onHit`。
fn tick_abstract_wind_charge(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    // `AbstractWindCharge.tick`：服务端先看 `getBlockY() > getMaxY() + 30`，是就在原地
    // `explode(position())` 再 `discard`，这一刻不再走 `AbstractHurtingProjectile.tick`。
    // `AbstractWindCharge.tick`: on the server, `getBlockY() > getMaxY() + 30` first explodes
    // in place with `explode(position())` and discards, skipping
    // `AbstractHurtingProjectile.tick` for the tick.
    if me.block_position().y > ctx.blocks().max_y() + 30 {
        ctx.emit(Command::WindChargeBurst, me);
        me.removed = true;
        return;
    }
    let EntityKind::WindCharge(charge) = &mut me.kind else {
        return;
    };
    charge.needs_sync = false;
    charge.sync_velocity = false;
    let first_shot = !charge.has_been_shot;
    charge.has_been_shot = true;
    let owner = charge
        .owner
        .or_else(|| charge.owner_uuid.and_then(|uuid| resolve_owner(ctx, uuid)));
    charge.owner = owner;
    let left_owner = charge.left_owner;
    if charge.acceleration_power != 0.0 {
        me.delta = me
            .delta
            .add(me.delta.normalize().scale(charge.acceleration_power));
    }
    let movement = me.delta;
    let hit = find_hit(me, ctx, movement, owner, left_owner).filter(|h| {
        !super::hooks::rejects_hit(me, || (h.target.map(|(uid, _)| uid), h.block, h.location))
    });
    let position = hit
        .as_ref()
        .map_or_else(|| me.position.add(movement), |hit| hit.location);
    me.position = position;
    // `ProjectileUtil.rotateTowardsMovement(this, 0.2F)`：先按速度算绝对朝向，
    // 再用 `Entity.xRotO / yRotO`（上一刻的朝向）做 0.2 插值。
    if movement.length_sqr() > 0.0 {
        let horizontal = (movement.x * movement.x + movement.z * movement.z).sqrt();
        let deg = |radians: f64| (radians * 57.295_776_367_187_5) as f32;
        let target_yaw = deg(mc_bamboo_core::mth::atan2(movement.z, movement.x)) + 90.0;
        let target_pitch = deg(mc_bamboo_core::mth::atan2(horizontal, movement.y)) - 90.0;
        let EntityKind::WindCharge(charge) = &me.kind else {
            return;
        };
        let old_yaw = me.y_rot;
        let old_pitch = charge.pitch;
        me.y_rot = mc_bamboo_core::mth::lerp_f32(0.2, old_yaw, target_yaw);
        let EntityKind::WindCharge(charge) = &mut me.kind else {
            return;
        };
        charge.pitch = mc_bamboo_core::mth::lerp_f32(0.2, old_pitch, target_pitch);
    }
    // `AbstractHurtingProjectile.tick`：`setPos` 之后 `applyEffectsFromBlocks()`，紧接着
    // `super.tick()` 里的 `handlePortal()`。
    // `AbstractHurtingProjectile.tick`: `applyEffectsFromBlocks()` right after `setPos`,
    // followed by `handlePortal()` inside `super.tick()`.
    let triggers = me.apply_effects_along(ctx.blocks(), me.old_position);
    triggers.emit(me, ctx);
    // `Projectile.tick`：首刻在新位置从主人发 `PROJECTILE_SHOOT`，在 `handlePortal` 和命中之前。
    // `Projectile.tick`: the first tick posts `PROJECTILE_SHOOT` from the owner at the new
    // position, before `handlePortal` and the hit.
    if first_shot {
        super::throwable_hit::shoot_event(me, ctx, owner);
    }
    let left_owner = check_left_owner(me, ctx, owner, left_owner);
    if let EntityKind::WindCharge(charge) = &mut me.kind {
        charge.left_owner = left_owner;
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
    if let Some(hit) = hit {
        ctx.emit(Command::WindChargeImpact(hit), me);
        me.removed = true;
    }
}

/// 一次命中。`block` 是方块命中（含方向）；`target` 是被打中的实体。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindChargeHit {
    pub location: Vec3,
    pub face: Option<Direction>,
    pub target: Option<(EntityUid, bool)>,
    /// 方块命中时的 `BlockHitResult`，`onHitBlock` 要用它让方块反应。
    ///
    /// The `BlockHitResult` of a block hit, which `onHitBlock` hands to the block.
    pub block: Option<crate::context::BlockHit>,
}

/// `ProjectileUtil.getHitResultOnMoveVector`，`canHitEntity` 排除别的风弹和末影水晶。
///
/// 命中的实体包围盒按 `computeMargin` 膨胀：`max(0, min(0.3, (tickCount - 2) / 20))`，
/// 全 float 运算。飞了几刻以后 margin 到 0.3，命中点（也就是爆炸中心）才和官方一致。
///
/// The hit entity box is inflated by `computeMargin` (`max(0, min(0.3, (tickCount - 2) /
/// 20))`, all float). The margin reaches 0.3 after a few ticks, which keeps the hit point
/// (and therefore the explosion centre) identical to vanilla.
fn find_hit(
    me: &Entity,
    ctx: &dyn EntityCtx,
    movement: Vec3,
    owner: Option<EntityUid>,
    left_owner: bool,
) -> Option<WindChargeHit> {
    let blocks = ctx.blocks();
    let from = me.position;
    let block = clip_including_border(blocks, from, from.add(movement), me.collision_context());
    let to = block.map_or(from.add(movement), |hit| hit.location);
    let area = me
        .bounding_box()
        .expanded_towards(movement.x, movement.y, movement.z)
        .inflated(1.0);
    let margin = if NO_MARGIN.with(|cell| cell.get()) {
        0.0
    } else {
        f64::from(((me.tick_count - 2) as f32 / 20.0).clamp(0.0, 0.3))
    };
    let mut best: Option<(f64, Vec3, EntityUid, bool)> = None;
    let mut tree = None;
    let mut consider = |uid: EntityUid, bb: Aabb, player: bool, vehicle| {
        let Some(location) = clip_entity(bb.inflated(margin), from, to) else {
            return;
        };
        let distance = from.distance_to_sqr(location);
        if best.is_none_or(|(nearest, _, _, _)| distance < nearest)
            && !tree
                .get_or_insert_with(|| OwnerTree::new(ctx, owner, left_owner))
                .excludes(ctx, uid, vehicle)
        {
            best = Some((distance, location, uid, player));
        }
    };
    let mut parts = Vec::new();
    ctx.for_each_other_in(area, &mut |other| {
        if other.removed
            || matches!(other.kind, KindPublic::WindCharge(_))
            || super::arrow::collect_dragon_parts(other, area, &mut parts)
        {
            return;
        }
        // `AbstractWindCharge.canHitEntity` 先排除风弹和末影水晶，其余照
        // `AbstractHurtingProjectile.canHitEntity`：活着的生物、依附实体、船、矿车、点燃的
        // TNT 和下落方块等，`noPhysics` 的潜影弹和生物（末影龙打中的是分体）不算。
        // `AbstractWindCharge.canHitEntity` rules out wind charges and end crystals first;
        // the rest follow `AbstractHurtingProjectile.canHitEntity`: living mobs,
        // block-attached entities, boats, minecarts, primed TNT, falling blocks and so on,
        // but not the `noPhysics` shulker bullet or mobs (the dragon is hit through its parts).
        if matches!(&other.kind, KindPublic::Mob(mob) if mob.health > 0.0 && !mob.no_physics)
            || (other.is_nonliving_hurting_projectile_target()
                && !matches!(other.kind, KindPublic::EndCrystal(_)))
        {
            consider(other.uid, other.bounding_box(), false, other.vehicle);
        }
    });
    blocks.for_each_player(&mut |player: &PlayerView| {
        let bb = player_box(player);
        if player.alive && !player.spectator && bb.intersects(area) {
            consider(player.uid, bb, true, player.combat.vehicle);
        }
    });
    for (uid, bb) in parts {
        consider(uid, bb, false, None);
    }
    match (best, block) {
        (Some((_, location, uid, player)), _) => Some(WindChargeHit {
            location,
            face: None,
            target: Some((uid, player)),
            block: None,
        }),
        (None, Some(hit)) => Some(WindChargeHit {
            location: hit.location,
            face: Some(hit.face),
            target: None,
            block: Some(hit),
        }),
        (None, None) => None,
    }
}

/// [`Command::WindChargeImpact`] 的落地：1 点 `wind_charge` 伤害 + TRIGGER 爆炸。
pub fn impact(me: &mut Entity, world: &mut World<'_>, hit: WindChargeHit) {
    let EntityKind::WindCharge(charge) = &me.kind else {
        return;
    };
    let owner = charge.owner;
    if let Some((target, player)) = hit.target {
        super::throwable_hit::redirect(me, world, target);
        let owner_mob = owner
            .and_then(|uid| world.level().entity_public(uid))
            .filter(|public| matches!(public.kind, KindPublic::Mob(_)));
        let owner_player = owner.and_then(|uid| world.level().player_view(uid));
        let living_owner = owner_player
            .map(|p| p.uid)
            .or_else(|| owner_mob.as_ref().map(|m| m.uid));
        // `onHitEntity` 在伤害之前让活体主人 `setLastHurtMob(target)`：目标不是活体（依附实体、
        // 载具等）就记空，不管之后伤没伤到。
        // `onHitEntity` has a living owner `setLastHurtMob(target)` before the damage: a
        // non-living target (attached entity, vehicle, ...) records null, hurt or not.
        if living_owner.is_some() {
            let victim = (player
                || world
                    .level()
                    .entity_public(target)
                    .is_some_and(|public| matches!(public.kind, KindPublic::Mob(_))))
            .then_some(target);
            if let Some(owner) = owner_player {
                world
                    .level_mut()
                    .set_player_last_hurt_mob(owner.uid, victim);
            } else if let Some(owner) = &owner_mob {
                world.with_entity_mut(owner.uid, &mut |entity| {
                    entity.last_hurt_mob = victim.map(|uid| (uid, entity.tick_count));
                });
            }
        }
        let mut damage = super::mob::DamageSource::environment(super::mob::DamageKind::WindCharge);
        damage.direct = Some(me.id);
        damage.attacker = living_owner;
        damage.attacker_is_player = owner_player.is_some();
        damage.creative_player = owner_player.is_some_and(|p| p.creative);
        damage.attacker_may_build = owner_player.is_none_or(|p| matches!(p.game_mode, 0 | 1));
        damage.scale_when_non_player = owner_mob.is_some();
        damage.position = Some(me.position);
        damage.projectile_motion = Some(me.delta);
        damage.post_attack = super::mob::PostAttack::OnHurt;
        let is_attached = !player
            && world
                .level()
                .entity_public(target)
                .is_some_and(|public| super::hanging::is_block_attached_public(&public.kind));
        if is_attached {
            // `AbstractWindCharge.onHitEntity`：非活体只走 `hurtServer`，不跑 `doPostAttackEffects`。
            // `AbstractWindCharge.onHitEntity`: non-living targets run `hurtServer` only,
            // skipping `doPostAttackEffects`.
            super::hanging::hurt_from_damage_source(world, target, &damage, 1.0);
        } else if !player && super::throwable_hit::is_vehicle(world, target) {
            // 载具同样不是活体，只走 `VehicleEntity.hurtServer`。
            // A vehicle is not living either and only runs `VehicleEntity.hurtServer`.
            super::throwable_hit::hurt_vehicle(me, world, target, &damage, 1.0);
        } else {
            let (hurt, victim) = if player {
                (
                    world.hurt_player_from_mob(target, damage, 1.0, None),
                    super::post_attack::Victim::Player(target),
                )
            } else {
                let hurt = world.hurt_mob(target, damage, 1.0);
                world.finish_dragon_ignition(me);
                (hurt, super::post_attack::Victim::Mob(target))
            };
            // 打中活体之后、爆炸之前 `doPostAttackEffects`：被打者的荆棘反打扔出它的人。末影龙的
            // 分体不是活体，不跑。
            // `doPostAttackEffects` after hurting a living target and before the explosion: the
            // victim's Thorns hits whoever threw it. A dragon part is not living and skips it.
            if hurt && (player || !world.is_dragon_part(target)) {
                super::post_attack::after_world_hit(world, None, victim, &damage);
            }
        }
    }
    // `AbstractWindCharge.onHitBlock` 先 `super.onHitBlock`：方块按
    // `BlockState.onProjectileHit` 反应，再爆炸。
    // `AbstractWindCharge.onHitBlock` calls `super.onHitBlock` first: the block reacts
    // through `BlockState.onProjectileHit`, then the charge explodes.
    if let Some(block) = hit.block {
        super::throwable_hit::hit_block(me, world, block, owner);
    }
    // `onHitEntity` 用 `position()` 当爆炸中心，`onHitBlock` 按命中面的法线偏移 0.25。
    let center = match (hit.target, hit.face) {
        (None, Some(face)) => {
            let (dx, dy, dz) = face.normal();
            hit.location.add(Vec3::new(
                f64::from(dx) * 0.25,
                f64::from(dy) * 0.25,
                f64::from(dz) * 0.25,
            ))
        }
        _ => me.position,
    };
    explode(me, world, center);
    // `Projectile.onHit` 在 `onHitEntity` / `onHitBlock` 之后发 `PROJECTILE_LAND`。
    // `Projectile.onHit` posts `PROJECTILE_LAND` after `onHitEntity` / `onHitBlock`.
    match hit.block {
        Some(block) => super::throwable_hit::land_on_block(me, world, block, owner),
        None => super::throwable_hit::land_on_entity(me, world, hit.location, owner),
    }
}

/// `WindCharge.explode` / `BreezeWindCharge.explode`：在 `center` 按变体的半径、击退和粒子爆炸。
///
/// `WindCharge.explode` / `BreezeWindCharge.explode`: explode at `center` with the variant's
/// radius, knockback and particles.
pub(crate) fn explode(me: &Entity, world: &mut World<'_>, center: Vec3) {
    let EntityKind::WindCharge(charge) = &me.kind else {
        return;
    };
    let variant = charge.variant;
    // `ServerExplosion.canTriggerBlocks`：玩家风弹恒真，旋风人风弹看 `mob_griefing`。
    let can_trigger_blocks = match variant {
        WindChargeVariant::Player => true,
        WindChargeVariant::Breeze => world.block_game_rules().mob_griefing,
    };
    // 音效只在爆炸包里（`Level.explode` 的 `explosionSound`），没有另外的 `playSound`；
    // 弹射物没有 `Silent`，`play_sound` 恒真。
    // The sound travels only in the explode packet; projectiles are never silent here.
    // `Explosion.getIndirectSourceEntity`：投射物的主人是活体时取主人（风弹的主人只会是
    // 玩家或旋风人）；伤害来源 `explosion(this, owner)` 记下它，被推到的大火球和风弹改认它。
    // `Explosion.getIndirectSourceEntity`: a projectile's living owner (a wind charge is owned
    // by a player or a breeze, if anyone); the damage source `explosion(this, owner)` records
    // it, and pushed large fireballs and wind charges take it as their owner.
    let owner = match &me.kind {
        EntityKind::WindCharge(charge) => charge.owner,
        _ => None,
    };
    world.explode_wind_charge_from(
        center,
        variant.radius(),
        variant.knockback(),
        super::explosion::WindSource {
            uid: me.id,
            entity_type: variant.entity_type(),
            indirect: owner,
            in_water: me.in_water,
        },
        can_trigger_blocks,
        variant.style(),
        true,
    );
}

#[cfg(test)]
mod tests {
    use super::super::{EntityPublic, ctx::BlockView};
    use super::*;
    use crate::{BlockState, BlockTicks, testing::TestLevel};
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks;

    struct ImpactObserver<'w, 'a> {
        world: &'w World<'a>,
        cooldown: Option<i32>,
    }

    impl EntityCtx for ImpactObserver<'_, '_> {
        fn uid(&self) -> EntityUid {
            1
        }

        fn blocks(&self) -> &dyn BlockView {
            self.world
        }

        fn other(&self, _uid: EntityUid) -> Option<EntityPublic> {
            None
        }

        fn registered_uid(&self, _uuid: &[u8; 16]) -> Option<EntityUid> {
            None
        }

        fn entity_uids(&self) -> Vec<EntityUid> {
            Vec::new()
        }

        fn for_each_other_in(&self, _area: Aabb, _visit: &mut dyn FnMut(&EntityPublic)) {}

        fn for_each_other_uid_in(&self, _area: Aabb, _visit: &mut dyn FnMut(EntityUid)) {}

        fn emit(&mut self, command: Command, me: &mut Entity) {
            if matches!(command, Command::WindChargeImpact(_))
                && let EntityKind::WindCharge(charge) = &me.kind
            {
                self.cooldown = Some(charge.no_deflect_ticks);
            }
        }
    }

    #[test]
    fn wind_charge_keeps_its_last_deflection_tick_during_impact() {
        let mut level = TestLevel::new();
        level.set(BlockPos::new(2, 64, 0), BlockState(blocks::STONE));
        let mut ticks = BlockTicks::new();
        let world = World::new(&mut level, &mut ticks);
        let mut observer = ImpactObserver {
            world: &world,
            cooldown: None,
        };
        let mut charge = WindCharge::new(WindChargeVariant::Player);
        charge.no_deflect_ticks = 1;
        let mut entity = Entity::new(
            EntityKind::WindCharge(Box::new(charge)),
            Vec3::new(0.5, 64.0, 0.5),
        );
        entity.delta = Vec3::new(2.0, 0.0, 0.0);
        tick(&mut entity, &mut observer);

        assert_eq!(observer.cooldown, Some(1));
        assert!(entity.removed);
        let EntityKind::WindCharge(charge) = entity.kind else {
            panic!("wind charge");
        };
        assert_eq!(charge.no_deflect_ticks, 0);
    }

    #[test]
    fn wind_charge_decrements_deflection_cooldown_after_burst_at_height_limit() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let position = Vec3::new(0.5, f64::from(world.max_y() + 31), 0.5);
        let mut charge = WindCharge::new(WindChargeVariant::Player);
        charge.no_deflect_ticks = 1;
        let id = world.spawn_entity(Entity::new(
            EntityKind::WindCharge(Box::new(charge)),
            position,
        ));

        let ticked = world.tick_one_entity_kept(id).unwrap();
        assert!(ticked.removed);
        let EntityKind::WindCharge(charge) = ticked.kind else {
            panic!("wind charge");
        };
        assert_eq!(charge.no_deflect_ticks, 0);
    }
}
