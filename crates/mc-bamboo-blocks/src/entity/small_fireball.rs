//! 小火球，官方 `SmallFireball`（`Fireball` → `AbstractHurtingProjectile`）。发射器射火焰弹
//! 生成它；以后烈焰人也用它。
//!
//! 飞行照 `AbstractHurtingProjectile.tick`：`applyInertia` 沿速度方向加 `accelerationPower`
//! （默认 0.1）再乘惯性（0.95，水里 0.8），找命中、朝运动方向转 0.2、落位，`Projectile.tick`
//! 记 `hasBeenShot` / `checkLeftOwner` / `baseTick`，然后 `igniteForSeconds(1)` 让自己一直
//! 烧着。打中实体先点燃 5 秒、再打 5 点 `fireball`（没主人是 `unattributed_fireball`），没打
//! 进去就把对方的火恢复原样；打中方块先走 `onProjectileHit`，主人不是生物或允许生物破坏时在
//! 命中面外侧的空气格放火。命中后消失。
//!
//! The small fireball, vanilla `SmallFireball` (`Fireball` → `AbstractHurtingProjectile`),
//! shot by dispensers firing fire charges and later by blazes. Flight follows
//! `AbstractHurtingProjectile.tick`: `applyInertia` adds `accelerationPower` (0.1) along the
//! velocity then scales by the inertia (0.95, 0.8 in water); find the hit, turn 0.2 towards
//! the movement, move, run `Projectile.tick` (`hasBeenShot`, `checkLeftOwner`, `baseTick`),
//! then `igniteForSeconds(1)` keeps it burning. An entity hit ignites the target for five
//! seconds, then deals 5 `fireball` damage (`unattributed_fireball` without an owner),
//! restoring the target's fire when the hit does not land; a block hit runs
//! `onProjectileHit`, then places fire in the air cell outside the struck face unless a mob
//! owner is denied `mob_griefing`. It disappears after the hit.

use mc_bamboo_core::{Aabb, Vec3, mth};
use mc_bamboo_data::items;
use mc_bamboo_protocol::item::ItemStack;

use super::{
    Entity, EntityKind, EntityUid, KindPublic,
    arrow::{clip_entity, clip_including_border, player_box},
    ctx::{BlockView, Command, EntityCtx, PlayerView},
    mob::{DamageKind, DamageSource, PostAttack},
};
use crate::World;

/// `AbstractHurtingProjectile.getInertia()`。
const INERTIA: f32 = 0.95;
/// `AbstractHurtingProjectile.getLiquidInertia()`。
const LIQUID_INERTIA: f32 = 0.8;
/// `AbstractHurtingProjectile.accelerationPower` 的默认值。
///
/// The default `AbstractHurtingProjectile.accelerationPower`.
pub const DEFAULT_ACCELERATION_POWER: f64 = 0.1;

/// `SmallFireball` 的状态。
///
/// The `SmallFireball` state.
#[derive(Debug, Clone, PartialEq)]
pub struct SmallFireball {
    pub owner: Option<EntityUid>,
    pub owner_uuid: Option<[u8; 16]>,
    /// `Fireball.DATA_ITEM_STACK`：`setItem` 存数量为 1 的拷贝，空堆换成一个火焰弹。
    ///
    /// `Fireball.DATA_ITEM_STACK`: `setItem` keeps a count-1 copy, an empty stack becomes one
    /// fire charge.
    pub item: ItemStack,
    /// `xRot`。
    pub pitch: f32,
    pub acceleration_power: f64,
    pub left_owner: bool,
    pub has_been_shot: bool,
    /// 投射物独立保存的破坏谓词。 / The projectile's own saved break predicate.
    pub can_break: Option<Box<mc_bamboo_protocol::components::ComponentValue>>,
    /// 共享标志位 0（`setSharedFlagOnFire`），`baseTick` 里按剩余着火刻数设。
    ///
    /// Shared flag 0 (`setSharedFlagOnFire`), set from the remaining fire ticks in `baseTick`.
    pub on_fire: bool,
    pub needs_sync: bool,
    pub sync_velocity: bool,
    /// `Entity.invulnerable`（存档 `Invulnerable`）：`AbstractHurtingProjectile.hurtServer`
    /// 恒假，只有存档读它；大火球被长矛刺时还看它（`isInvulnerableToPiercingWeapon`）。
    ///
    /// `Entity.invulnerable` (saved as `Invulnerable`): `AbstractHurtingProjectile.hurtServer`
    /// is always false, so only saving reads it; a large fireball's spear check does too
    /// (`isInvulnerableToPiercingWeapon`).
    pub invulnerable: bool,
}

impl SmallFireball {
    /// `new SmallFireball(...)` 加 `setItem(stack)`。
    pub fn new(stack: &ItemStack) -> Self {
        Self {
            owner: None,
            owner_uuid: None,
            item: item_copy(stack),
            pitch: 0.0,
            acceleration_power: DEFAULT_ACCELERATION_POWER,
            left_owner: false,
            has_been_shot: false,
            can_break: None,
            on_fire: false,
            needs_sync: false,
            sync_velocity: false,
            invulnerable: false,
        }
    }

    pub(crate) fn public(&self) -> SmallFireballPublic {
        SmallFireballPublic {
            acceleration_power: self.acceleration_power,
            owner: self.owner,
            item: self.item.clone(),
            pitch: self.pitch,
            on_fire: self.on_fire,
            needs_sync: self.needs_sync,
            sync_velocity: self.sync_velocity,
        }
    }
}

/// `Fireball.setItem`：空堆换成默认的一个火焰弹，否则拷一份数量 1。
///
/// `Fireball.setItem`: an empty stack becomes the default fire charge, otherwise a count-1
/// copy.
pub fn item_copy(stack: &ItemStack) -> ItemStack {
    if stack.is_empty() {
        ItemStack::new(items::FIRE_CHARGE, 1)
    } else {
        crate::container::copy_with_count(stack, 1)
    }
}

/// 同步层要读的那一半。
///
/// The half the sync layer reads.
#[derive(Debug, Clone, PartialEq)]
pub struct SmallFireballPublic {
    /// 随速度一起同步的加速度。 / Acceleration sent with velocity updates.
    pub acceleration_power: f64,
    pub owner: Option<EntityUid>,
    pub item: ItemStack,
    pub pitch: f32,
    pub on_fire: bool,
    pub needs_sync: bool,
    pub sync_velocity: bool,
}

/// 一次射出的输入：`new SmallFireball(level, x, y, z, direction)`（构造时按归一化方向乘
/// `accelerationPower` 定初速），再 `Projectile.shoot(dx, dy, dz, power, uncertainty)` 覆盖。
///
/// One shot: `new SmallFireball(level, x, y, z, direction)` (the constructor sets the
/// normalized direction times `accelerationPower`), then `Projectile.shoot` overrides it.
#[derive(Debug, Clone, PartialEq)]
pub struct FireballShot {
    pub position: Vec3,
    /// 构造时的方向（`assignDirectionalMovement`）。
    ///
    /// The constructor's direction (`assignDirectionalMovement`).
    pub direction: Vec3,
    /// `shoot` 的方向、力度和散布；`None` 表示只用构造时的初速。
    ///
    /// The `shoot` direction, power and uncertainty; `None` keeps the constructor velocity.
    pub shoot: Option<(Vec3, f32, f32)>,
    pub owner: Option<EntityUid>,
    pub owner_uuid: Option<[u8; 16]>,
    pub item: ItemStack,
    /// 带主人的构造器 `AbstractHurtingProjectile(type, owner, direction, level)` 末尾的
    /// `setRot(owner.getYRot(), owner.getXRot())`；发射器那一支没有。
    ///
    /// The trailing `setRot(owner.getYRot(), owner.getXRot())` of the owner constructor
    /// `AbstractHurtingProjectile(type, owner, direction, level)`; dispensers have none.
    pub rotation: Option<(f32, f32)>,
}

/// `FireChargeItem.asProjectile` / `WindChargeItem.asProjectile` 的构造方向：世界随机源按
/// 朝向的三个分量各取一次 `triangle(step, 0.11485)`。
///
/// The constructor direction of `FireChargeItem` / `WindChargeItem.asProjectile`: one
/// `triangle(step, 0.11485)` per facing component from the level random.
pub fn charge_direction(random: &crate::LegacyRandom, facing: mc_bamboo_core::Direction) -> Vec3 {
    let (x, y, z) = facing.normal();
    let dx = random.triangle(f64::from(x), 0.114_850_000_000_000_01);
    let dy = random.triangle(f64::from(y), 0.114_850_000_000_000_01);
    let dz = random.triangle(f64::from(z), 0.114_850_000_000_000_01);
    Vec3::new(dx, dy, dz)
}

/// 两种火球（小火球、大火球）共用的那一半状态：`Projectile`、`AbstractHurtingProjectile`
/// 和 `Fireball` 的字段。
///
/// The state both fireballs share: the `Projectile`, `AbstractHurtingProjectile` and
/// `Fireball` fields.
pub(crate) fn core_mut(kind: &mut EntityKind) -> Option<&mut SmallFireball> {
    match kind {
        EntityKind::SmallFireball(fireball) => Some(fireball),
        EntityKind::LargeFireball(fireball) => Some(&mut fireball.core),
        _ => None,
    }
}

/// [`core_mut`] 的只读版。
///
/// The read-only [`core_mut`].
pub(crate) fn core(kind: &EntityKind) -> Option<&SmallFireball> {
    match kind {
        EntityKind::SmallFireball(fireball) => Some(fireball),
        EntityKind::LargeFireball(fireball) => Some(&fireball.core),
        _ => None,
    }
}

impl World<'_> {
    /// 生成一枚小火球：先分配 ID / 种子（构造里的 UUID），构造时的初速，再按 `shoot` 取散布。
    ///
    /// Spawns one small fireball: id / seed first (the constructor's UUID), the constructor
    /// velocity, then the spread of `shoot`.
    pub fn spawn_small_fireball(&mut self, shot: &FireballShot) -> i32 {
        let mut fireball = SmallFireball::new(&shot.item);
        fireball.owner = shot.owner;
        fireball.owner_uuid = shot.owner_uuid;
        self.spawn_fireball(EntityKind::SmallFireball(Box::new(fireball)), shot)
    }

    /// 两种火球共用的构造：ID / 种子 / UUID、`assignDirectionalMovement`、`setRot`，再按
    /// `shoot` 取散布。
    ///
    /// The construction both fireballs share: id / seed / UUID,
    /// `assignDirectionalMovement`, `setRot`, then the spread of `shoot`.
    pub(crate) fn spawn_fireball(&mut self, kind: EntityKind, shot: &FireballShot) -> i32 {
        let entity = Entity::new(kind, shot.position);
        let mut entity = self.prepare_entity(entity);
        entity.delta = shot.direction.normalize().scale(DEFAULT_ACCELERATION_POWER);
        // `Entity.setRot`：两个角都先 `% 360`。
        // `Entity.setRot`: both angles go through `% 360` first.
        if let Some((yaw, pitch)) = shot.rotation {
            entity.y_rot = yaw % 360.0;
            if let Some(fireball) = core_mut(&mut entity.kind) {
                fireball.pitch = pitch % 360.0;
            }
        }
        if let Some((direction, power, uncertainty)) = shot.shoot {
            let spread = 0.0172275 * f64::from(uncertainty);
            let movement = direction
                .normalize()
                .add(Vec3::new(
                    entity.random.triangle(0.0, spread),
                    entity.random.triangle(0.0, spread),
                    entity.random.triangle(0.0, spread),
                ))
                .scale(f64::from(power));
            entity.delta = movement;
            let (yaw, pitch) = super::thrown_egg::rotation(movement);
            entity.y_rot = yaw;
            if let Some(fireball) = core_mut(&mut entity.kind) {
                fireball.pitch = pitch;
            }
        }
        if let Some(fireball) = core_mut(&mut entity.kind) {
            fireball.needs_sync = true;
        }
        self.add_prepared_entity(entity)
    }
}

/// 一次命中。
///
/// One hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FireballHit {
    pub(super) location: Vec3,
    /// 打中的实体和它是不是玩家。
    ///
    /// The struck entity and whether it is a player.
    pub(super) target: Option<(EntityUid, bool)>,
    pub(super) block: Option<crate::context::BlockHit>,
}

/// `AbstractHurtingProjectile.tick`，两种火球共用；命中时小火球发
/// [`Command::SmallFireballImpact`]，大火球发 [`Command::LargeFireballImpact`]。
///
/// `AbstractHurtingProjectile.tick`, shared by both fireballs; a hit emits
/// [`Command::SmallFireballImpact`] or [`Command::LargeFireballImpact`].
pub(crate) fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    let blocks = ctx.blocks();
    let large = matches!(me.kind, EntityKind::LargeFireball(_));
    let Some(fireball) = core_mut(&mut me.kind) else {
        return;
    };
    fireball.needs_sync = false;
    fireball.sync_velocity = false;
    let first_shot = !fireball.has_been_shot;
    fireball.has_been_shot = true;
    let owner = fireball.owner.or_else(|| {
        fireball
            .owner_uuid
            .and_then(|uuid| super::arrow::resolve_owner(ctx, uuid))
    });
    fireball.owner = owner;
    let left_owner = fireball.left_owner;
    let power = fireball.acceleration_power;
    // `applyInertia`：水里的 4 个气泡粒子在服务端不发包。
    // `applyInertia`: the four bubbles in water send nothing from a server.
    let inertia = if me.in_water { LIQUID_INERTIA } else { INERTIA };
    me.delta = me
        .delta
        .add(me.delta.normalize().scale(power))
        .scale(f64::from(inertia));
    let hit = find_hit(me, ctx, owner, left_owner).filter(|h| {
        !super::hooks::rejects_hit(me, || (h.target.map(|(uid, _)| uid), h.block, h.location))
    });
    rotate_towards_movement(me);
    me.position = hit.map_or_else(|| me.position.add(me.delta), |hit| hit.location);
    let triggers = me.apply_effects_along(blocks, me.old_position);
    // `Projectile.tick`：首刻 `PROJECTILE_SHOOT`（在下面方块效果之后发）、`checkLeftOwner`，
    // 再 `Entity.tick` → `baseTick`。
    // `Projectile.tick`: the first-tick `PROJECTILE_SHOOT` (posted below, after the block
    // effects), `checkLeftOwner`, then `Entity.tick` → `baseTick`.
    check_left_owner(me, ctx, owner);
    triggers.emit(me, ctx);
    let splash = base_tick(me, ctx.blocks());
    // `shouldBurn()` → `igniteForSeconds(1)`。
    if me.remaining_fire_ticks < 20
        && !super::hooks::rejects_combust(
            me,
            me.kind.entity_type(),
            super::hooks::CombustCause::Projectile,
            20,
        )
    {
        me.remaining_fire_ticks = 20;
    }
    if first_shot {
        super::throwable_hit::shoot_event(me, ctx, owner);
    }
    // `super.tick()` 的 `baseTick`：溅水在 `PROJECTILE_SHOOT` 之后。
    // `super.tick()`'s `baseTick`: the splash follows `PROJECTILE_SHOOT`.
    if let Some(splash) = splash {
        me.play_splash(ctx, splash);
    }
    if let Some(hit) = hit
        && !me.removed
    {
        if large {
            ctx.emit(Command::LargeFireballImpact(hit), me);
        } else {
            ctx.emit(Command::SmallFireballImpact(hit), me);
        }
    }
}

/// `ProjectileUtil.rotateTowardsMovement(this, 0.2F)`。
fn rotate_towards_movement(me: &mut Entity) {
    let movement = me.delta;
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
    let Some(fireball) = core_mut(&mut me.kind) else {
        return;
    };
    let old_yaw = near(me.y_rot, target_yaw);
    let old_pitch = near(fireball.pitch, target_pitch);
    me.y_rot = mth::lerp_f32(0.2, old_yaw, target_yaw);
    fireball.pitch = mth::lerp_f32(0.2, old_pitch, target_pitch);
}

/// `ProjectileUtil.getHitResultOnMoveVector`：`canHitEntity` 排除没离开的主人和 `noPhysics`
/// 的实体（潜影弹、末影龙、无重力的盔甲架等）；末影水晶、点燃的 TNT 和下落方块照
/// `canBeHitByProjectile()` 能打中。末影龙本身打不到，打中的是排在别的实体后面的分体。
///
/// `ProjectileUtil.getHitResultOnMoveVector`: `canHitEntity` skips an owner not yet left and
/// `noPhysics` entities (shulker bullets, the ender dragon, armour stands without gravity and
/// so on); end crystals, primed TNT and falling blocks are hit through `canBeHitByProjectile()`.
/// The ender dragon itself is never hit; its parts, listed after the other entities, are.
pub(super) fn find_hit(
    me: &Entity,
    ctx: &dyn EntityCtx,
    owner: Option<EntityUid>,
    left_owner: bool,
) -> Option<FireballHit> {
    let blocks = ctx.blocks();
    let from = me.position;
    let movement = me.delta;
    let block = clip_including_border(blocks, from, from.add(movement), me.collision_context());
    let to = block.map_or(from.add(movement), |hit| hit.location);
    let area = me
        .bounding_box()
        .expanded_towards(movement.x, movement.y, movement.z)
        .inflated(1.0);
    let margin = f64::from(((me.tick_count - 2) as f32 / 20.0).clamp(0.0, 0.3));
    let mut best: Option<(f64, Vec3, EntityUid, bool)> = None;
    // `canHitEntity`：没离开主人之前不打和主人同一棵骑乘树上的目标。
    // `canHitEntity`: targets in the owner's riding tree are skipped until it leaves.
    let tree = super::arrow::OwnerTree::new(ctx, owner, left_owner);
    let mut consider = |uid: EntityUid, bb: Aabb, player: bool| {
        let Some(location) = clip_entity(bb.inflated(margin), from, to) else {
            return;
        };
        let distance = from.distance_to_sqr(location);
        if best.is_none_or(|(nearest, _, _, _)| distance < nearest) {
            best = Some((distance, location, uid, player));
        }
    };
    let mut parts = Vec::new();
    ctx.for_each_other_in(area, &mut |other| {
        if other.removed {
            return;
        }
        if super::arrow::collect_dragon_parts(other, area, &mut parts)
            || tree.excludes(ctx, other.uid, other.vehicle)
        {
            return;
        }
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
        (Some((_, location, uid, player)), _) => Some(FireballHit {
            location,
            target: Some((uid, player)),
            block: None,
        }),
        (None, Some(hit)) => Some(FireballHit {
            location: hit.location,
            target: None,
            block: Some(hit),
        }),
        (None, None) => None,
    }
}

/// `Projectile.checkLeftOwner`：见 [`super::arrow::check_left_owner`]。
///
/// `Projectile.checkLeftOwner`; see [`super::arrow::check_left_owner`].
fn check_left_owner(me: &mut Entity, ctx: &dyn EntityCtx, owner: Option<EntityUid>) {
    let Some(fireball) = core(&me.kind) else {
        return;
    };
    let left = super::arrow::check_left_owner(me, ctx, owner, fireball.left_owner);
    if let Some(fireball) = core_mut(&mut me.kind) {
        fireball.left_owner = left;
    }
}

/// `Entity.baseTick`：流体、着火（`hurtServer` 恒假，只减刻数）、掉出世界。
///
/// `Entity.baseTick`: fluids, fire (`hurtServer` is always false, so only the countdown) and
/// the void.
#[must_use]
fn base_tick(me: &mut Entity, blocks: &dyn BlockView) -> Option<super::mob::motion::Splash> {
    let (_, splash) = me.update_fluid_interaction(blocks);
    let burning = me.remaining_fire_ticks > 0;
    if burning {
        me.remaining_fire_ticks -= 1;
    }
    if me.position.y < f64::from(blocks.min_y() - 64) {
        me.removed = true;
    }
    me.first_tick = false;
    if let Some(fireball) = core_mut(&mut me.kind) {
        fireball.on_fire = burning;
    }
    splash
}

/// [`Command::SmallFireballImpact`] 的落地：`hitTargetOrDeflectSelf` → `SmallFireball.onHit`。
///
/// Lands [`Command::SmallFireballImpact`]: `hitTargetOrDeflectSelf` → `SmallFireball.onHit`.
pub(crate) fn impact(me: &mut Entity, world: &mut World<'_>, hit: FireballHit) {
    if let Some((uid, false)) = hit.target
        && super::arrow::deflect_off_target(me, world, uid)
    {
        return;
    }
    let EntityKind::SmallFireball(fireball) = &me.kind else {
        return;
    };
    let owner = fireball.owner;
    match (hit.target, hit.block) {
        (Some((target, player)), _) => {
            super::throwable_hit::redirect(me, world, target);
            hit_entity(me, world, target, player, owner);
            super::throwable_hit::land_on_entity(me, world, hit.location, owner);
        }
        (None, Some(block)) => {
            super::throwable_hit::hit_block(me, world, block, owner);
            // `SmallFireball.onHitBlock`：主人不是生物，或者允许生物破坏时放火。
            // `SmallFireball.onHitBlock`: fire unless a mob owner is denied `mob_griefing`.
            let mob_owner = owner.is_some_and(|uid| {
                world
                    .entity(uid)
                    .is_some_and(|entity| matches!(entity.kind, EntityKind::Mob(_)))
            });
            if !mob_owner || world.block_game_rules().mob_griefing {
                let pos = block.pos.relative(block.face);
                if world.is_empty_block(pos) {
                    let fire = crate::behaviour::misc::fire::state_at(world, pos);
                    let cause = crate::block_hooks::IgniteCause::Fireball;
                    if !world.vetoes_ignition(Some(me.id), pos, fire, cause) {
                        world.set_block_and_update(pos, fire);
                    }
                }
            }
            super::throwable_hit::land_on_block(me, world, block, owner);
        }
        (None, None) => {}
    }
    me.removed = true;
}

/// `SmallFireball.onHitEntity`：记下对方的着火刻数，`igniteForSeconds(5)`，打 5 点
/// `fireball`；没打进去就把着火刻数恢复原样。
///
/// `SmallFireball.onHitEntity`: remember the target's fire ticks, `igniteForSeconds(5)`, deal
/// 5 `fireball` damage, and restore the fire ticks when the hit does not land.
fn hit_entity(
    me: &mut Entity,
    world: &mut World<'_>,
    target: EntityUid,
    player: bool,
    owner: Option<EntityUid>,
) {
    let mut source = fireball_source(me, world, owner);
    // 打进去了就 `doPostAttackEffects`：被打者的荆棘反打主人（没有主人时是火球自己）。
    // A landed hit runs `doPostAttackEffects`: the victim's Thorns hits the owner (the
    // fireball itself without one).
    source.post_attack = PostAttack::OnHurt;
    if player {
        source.arrow_ignite_ticks = 100;
        let attacker = owner.and_then(|uid| world.level().entity_public(uid));
        if world.hurt_player_from_mob(target, source, 5.0, attacker.as_ref()) {
            super::post_attack::after_world_hit(
                world,
                Some(me),
                super::post_attack::Victim::Player(target),
                &source,
            );
        }
        return;
    }
    let is_attached = world
        .level()
        .entity_public(target)
        .is_some_and(|public| super::hanging::is_block_attached_public(&public.kind));
    let is_vehicle = !is_attached && super::throwable_hit::is_vehicle(world, target);
    let mut before = 0;
    let ignite = !world.rejects_combust_from(
        target,
        super::hooks::CombustCause::Fireball,
        Some(me.id),
        100,
    );
    world.with_entity_mut(target, &mut |entity| {
        before = entity.remaining_fire_ticks;
        if ignite {
            if let Some(mob) = entity.kind.mob_mut() {
                mob.ticks_frozen = 0;
            }
            entity.remaining_fire_ticks = before.max(100);
        }
    });
    let hurt = if is_attached {
        super::hanging::hurt_from_damage_source(world, target, &source, 5.0)
    } else if is_vehicle {
        super::throwable_hit::hurt_vehicle(me, world, target, &source, 5.0)
    } else {
        world.hurt_mob(target, source, 5.0)
    };
    if !hurt {
        world.with_entity_mut(target, &mut |entity| {
            entity.remaining_fire_ticks = before;
        });
        return;
    }
    // 载具不是活体，被打者一侧的命中后效果没有可跑的。
    // A vehicle is not living, so there are no victim-side post-attack effects to run.
    if !is_attached && !is_vehicle {
        super::post_attack::after_world_hit(
            world,
            Some(me),
            super::post_attack::Victim::Mob(target),
            &source,
        );
    }
}

/// `damageSources().fireball(this, owner)`：有主人是 `fireball`（造成者是主人），没有主人是
/// `unattributed_fireball`（造成者就是火球自己，不是活体）。
///
/// `damageSources().fireball(this, owner)`: `fireball` with the owner as the cause, or
/// `unattributed_fireball` with the fireball itself as a non-living cause.
pub(super) fn fireball_source(
    me: &Entity,
    world: &World<'_>,
    owner: Option<EntityUid>,
) -> DamageSource {
    let kind = me.kind.entity_type();
    let Some(owner) = owner else {
        let mut source = DamageSource::environment(DamageKind::UnattributedFireball);
        source.attacker = Some(me.id);
        source.direct = Some(me.id);
        source.position = Some(me.position);
        source.projectile_motion = Some(me.delta);
        source.attacker_type = Some(kind);
        source.set_direct_type(kind);
        source.causing_living = false;
        return source;
    };
    let owner_mob = world.level().entity_public(owner);
    let owner_player = world
        .player_views()
        .into_iter()
        .find(|player| player.uid == owner);
    DamageSource {
        attacker: Some(owner),
        direct: Some(me.id),
        attacker_is_player: owner_player.is_some(),
        creative_player: owner_player.is_some_and(|player| player.creative),
        attacker_may_build: owner_player.is_none_or(|player| matches!(player.game_mode, 0 | 1)),
        position: Some(me.position),
        projectile_motion: Some(me.delta),
        attacker_uuid: core(&me.kind).and_then(|fireball| fireball.owner_uuid),
        direct_type_plus_one: std::num::NonZeroI32::new(kind + 1),
        scale_when_non_player: owner_mob
            .as_ref()
            .is_some_and(|public| matches!(public.kind, KindPublic::Mob(_))),
        ..DamageSource::environment(DamageKind::Fireball)
    }
}

#[cfg(test)]
mod tests;
