//! 大火球，官方 `LargeFireball`（`Fireball` → `AbstractHurtingProjectile`）。恶魂射它，
//! `/summon minecraft:fireball` 也能造。
//!
//! 飞行和小火球同一套 `AbstractHurtingProjectile.tick`（见 [`super::small_fireball`]）。
//! 打中实体先打 6 点 `fireball`（没主人是 `unattributed_fireball`），不点火；打中方块先走
//! `onProjectileHit`。不管打中什么，最后在自己的位置 `explode(this, power, mobGriefing, MOB)`
//! （`mob_griefing` 关着时不破坏方块也不放火）再消失。大火球在 `#redirectable_projectile`
//! 里：玩家左键会把它按自己的视线打回去（`AIM_DEFLECT`），主人换成这名玩家，加速度回到 0.1；
//! 被打回去的火球打中恶魂，恶魂吃 1000 点。存档比小火球多一个 `ExplosionPower`（字节）。
//!
//! The large fireball, vanilla `LargeFireball` (`Fireball` → `AbstractHurtingProjectile`),
//! fired by ghasts and creatable with `/summon minecraft:fireball`. Flight is the same
//! `AbstractHurtingProjectile.tick` as the small fireball. An entity hit deals 6 `fireball`
//! damage (`unattributed_fireball` without an owner) and ignites nothing; a block hit runs
//! `onProjectileHit`. Either way it then `explode`s at its position with its power, fire and
//! block damage gated on `mob_griefing`, and disappears. It is a `#redirectable_projectile`: a
//! player's punch sends it along the player's look (`AIM_DEFLECT`), makes the player the owner
//! and resets the acceleration to 0.1; a ghast hit by such a fireball takes 1000 damage. The save
//! adds `ExplosionPower` (a byte) to the small fireball's keys.

use mc_bamboo_core::Vec3;
use mc_bamboo_protocol::item::ItemStack;

use super::{
    Entity, EntityKind, EntityUid,
    mob::{DamageKind, DamageSource, PostAttack},
    small_fireball::{
        DEFAULT_ACCELERATION_POWER, FireballHit, FireballShot, SmallFireball, fireball_source,
    },
};
use crate::World;

/// `LargeFireball.DEFAULT_EXPLOSION_POWER`。
pub const DEFAULT_EXPLOSION_POWER: i32 = 1;
/// `LargeFireball.onHitEntity` 的伤害。
///
/// The damage of `LargeFireball.onHitEntity`.
pub const HIT_DAMAGE: f32 = 6.0;

/// `LargeFireball` 的状态：和小火球同一份 `Fireball` 字段，加上爆炸威力。
///
/// The `LargeFireball` state: the same `Fireball` fields as the small fireball plus the
/// explosion power.
#[derive(Debug, Clone, PartialEq)]
pub struct LargeFireball {
    /// `Projectile` / `AbstractHurtingProjectile` / `Fireball` 的字段。
    ///
    /// The `Projectile` / `AbstractHurtingProjectile` / `Fireball` fields.
    pub core: SmallFireball,
    /// `explosionPower`。
    pub explosion_power: i32,
}

impl LargeFireball {
    /// `new LargeFireball(type, level)`：一个火焰弹、威力 1。
    ///
    /// `new LargeFireball(type, level)`: a fire charge and power 1.
    pub fn new() -> Self {
        Self {
            core: SmallFireball::new(&ItemStack::empty()),
            explosion_power: DEFAULT_EXPLOSION_POWER,
        }
    }
}

impl Default for LargeFireball {
    fn default() -> Self {
        Self::new()
    }
}

impl World<'_> {
    /// `new LargeFireball(level, owner, direction, power)`：和小火球同样先分配 ID / 种子 /
    /// UUID，再定初速和朝向。
    ///
    /// `new LargeFireball(level, owner, direction, power)`: id / seed / UUID first like the
    /// small fireball, then the velocity and rotation.
    pub fn spawn_large_fireball(&mut self, shot: &FireballShot, explosion_power: i32) -> i32 {
        let mut fireball = LargeFireball::new();
        fireball.core.owner = shot.owner;
        fireball.core.owner_uuid = shot.owner_uuid;
        fireball.explosion_power = explosion_power;
        self.spawn_fireball(EntityKind::LargeFireball(Box::new(fireball)), shot)
    }

    /// `Player.deflectProjectile`：`#redirectable_projectile`（大火球、风弹）被玩家打回去。
    /// `AIM_DEFLECT` 把速度换成玩家的视线（乘 1），`setOwner(player)`，
    /// `onDeflection(true)` 把加速度设回 0.1。玩家的风弹 `noDeflectTicks` 没走完时
    /// `WindCharge.deflect` 拒绝；不是这两种时也返回假。
    ///
    /// `Player.deflectProjectile`: a player punches a `#redirectable_projectile` (large
    /// fireball or wind charge) back. `AIM_DEFLECT` replaces the velocity with the player's look
    /// (times 1), `setOwner(player)`, and `onDeflection(true)` resets the acceleration to 0.1.
    /// `WindCharge.deflect` refuses while a player wind charge's `noDeflectTicks` runs; other
    /// kinds return false as well.
    pub fn deflect_redirectable_projectile(
        &mut self,
        uid: EntityUid,
        player: EntityUid,
        player_uuid: [u8; 16],
        look: Vec3,
    ) -> bool {
        let mut deflected = false;
        self.with_entity_mut(uid, &mut |entity| {
            if entity.removed {
                return;
            }
            let (owner, owner_uuid, power, needs_sync, sync_velocity) = match &mut entity.kind {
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
            *needs_sync = true;
            *sync_velocity = true;
            *owner = Some(player);
            *owner_uuid = Some(player_uuid);
            *power = DEFAULT_ACCELERATION_POWER;
            entity.delta = look;
            deflected = true;
        });
        deflected
    }
}

/// [`super::ctx::Command::LargeFireballImpact`] 的落地：`hitTargetOrDeflectSelf` →
/// `LargeFireball.onHit`：先 `Projectile.onHit`（实体 → `onHitEntity`，方块 →
/// `onProjectileHit`，再 `PROJECTILE_LAND`），然后爆炸、消失。
///
/// Lands [`super::ctx::Command::LargeFireballImpact`]: `hitTargetOrDeflectSelf` →
/// `LargeFireball.onHit`: `Projectile.onHit` first (an entity → `onHitEntity`, a block →
/// `onProjectileHit`, then `PROJECTILE_LAND`), then the blast and the discard.
pub(crate) fn impact(me: &mut Entity, world: &mut World<'_>, hit: FireballHit) {
    if let Some((uid, false)) = hit.target
        && super::arrow::deflect_off_target(me, world, uid)
    {
        return;
    }
    let EntityKind::LargeFireball(fireball) = &me.kind else {
        return;
    };
    let owner = fireball.core.owner;
    let power = fireball.explosion_power;
    match (hit.target, hit.block) {
        (Some((target, player)), _) => {
            super::throwable_hit::redirect(me, world, target);
            hit_entity(me, world, target, player, owner);
            super::throwable_hit::land_on_entity(me, world, hit.location, owner);
        }
        (None, Some(block)) => {
            super::throwable_hit::hit_block(me, world, block, owner);
            super::throwable_hit::land_on_block(me, world, block, owner);
        }
        (None, None) => {}
    }
    // `level.explode(this, x, y, z, power, mobGriefing, ExplosionInteraction.MOB)`。
    let griefing = world.block_game_rules().mob_griefing;
    let damage = explosion_source(me, world, owner);
    let source = me.clone().split().public;
    // 插件事件（Paper 的 `ExplosionPrimeEvent`）：拒绝时不炸，火球照样消失。
    // The plugin event: refused, nothing explodes and the fireball is still gone.
    if !world.vetoes_explosion_prime(&source, me.position, power as f32, griefing) {
        world.explode_fireball(&source, me.position, power as f32, griefing, damage);
    }
    me.removed = true;
}

/// `LargeFireball.onHitEntity`：6 点 `fireball`，不点火；然后不管打没打中都
/// `doPostAttackEffects`（官方把 `hurtServer` 的返回值丢掉了），被打者的荆棘反打主人（没有
/// 主人时是火球自己）。
///
/// `LargeFireball.onHitEntity`: 6 `fireball` damage, no fire; then `doPostAttackEffects`
/// whether or not it landed (vanilla discards the `hurtServer` result), so the victim's Thorns
/// hits the owner (the fireball itself without one).
fn hit_entity(
    me: &mut Entity,
    world: &mut World<'_>,
    target: EntityUid,
    player: bool,
    owner: Option<EntityUid>,
) {
    let mut source = fireball_source(me, world, owner);
    source.post_attack = PostAttack::Always;
    if !player
        && world
            .level()
            .entity_public(target)
            .is_some_and(|public| super::hanging::is_block_attached_public(&public.kind))
    {
        super::hanging::hurt_from_damage_source(world, target, &source, HIT_DAMAGE);
        return;
    }
    // 载具不是活体：`doPostAttackEffects` 里被打者一侧没有效果。
    // A vehicle is not living: `doPostAttackEffects` has no victim-side effects for it.
    if !player && super::throwable_hit::is_vehicle(world, target) {
        super::throwable_hit::hurt_vehicle(me, world, target, &source, HIT_DAMAGE);
        return;
    }
    let victim = if player {
        let attacker = owner.and_then(|uid| world.level().entity_public(uid));
        world.hurt_player_from_mob(target, source, HIT_DAMAGE, attacker.as_ref());
        super::post_attack::Victim::Player(target)
    } else {
        world.hurt_mob(target, source, HIT_DAMAGE);
        super::post_attack::Victim::Mob(target)
    };
    super::post_attack::after_world_hit(world, Some(me), victim, &source);
}

/// `Explosion.getDefaultDamageSource(level, fireball)`：主人是活体时
/// `player_explosion`（造成者是主人、直接实体是火球），否则 `explosion`（只有直接实体）。
///
/// `Explosion.getDefaultDamageSource(level, fireball)`: `player_explosion` with the living
/// owner as the cause and the fireball as the direct entity, or `explosion` with only the
/// direct entity.
fn explosion_source(me: &Entity, world: &World<'_>, owner: Option<EntityUid>) -> DamageSource {
    let owner = owner.filter(|&uid| {
        world.player_views().iter().any(|player| player.uid == uid)
            || world
                .level()
                .entity_public(uid)
                .is_some_and(|public| matches!(public.kind, super::KindPublic::Mob(_)))
    });
    let kind = me.kind.entity_type();
    let Some(owner) = owner else {
        let mut source = DamageSource::environment(DamageKind::Explosion);
        source.direct = Some(me.id);
        source.position = Some(me.position);
        source.set_direct_type(kind);
        return source;
    };
    let owner_player = world
        .player_views()
        .into_iter()
        .find(|player| player.uid == owner);
    let owner_mob = world.level().entity_public(owner);
    DamageSource {
        attacker: Some(owner),
        direct: Some(me.id),
        attacker_is_player: owner_player.is_some(),
        creative_player: owner_player.is_some_and(|player| player.creative),
        position: Some(me.position),
        attacker_uuid: super::small_fireball::core(&me.kind).and_then(|core| core.owner_uuid),
        scale_when_non_player: owner_mob
            .as_ref()
            .is_some_and(|public| matches!(public.kind, super::KindPublic::Mob(_))),
        direct_type_plus_one: std::num::NonZeroI32::new(kind + 1),
        ..DamageSource::environment(DamageKind::PlayerExplosion)
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{blocks, registries::entity_type};

    use super::*;
    use crate::{BlockState, BlockTicks, testing::TestLevel};

    fn shot(position: Vec3, direction: Vec3) -> FireballShot {
        FireballShot {
            position,
            direction,
            shoot: None,
            owner: None,
            owner_uuid: None,
            item: ItemStack::empty(),
            rotation: None,
        }
    }

    #[test]
    fn combust_can_stop_large_and_small_fireballs_from_reigniting_each_tick() {
        use crate::entity::hooks::{COMBUST, CombustCause, testing};
        let mut level = TestLevel::new();
        let sink = testing::listen(&mut level, COMBUST, true);
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let shot = shot(Vec3::new(0.5, 100.0, 0.5), Vec3::new(0.0, 0.0, 2.0));
        let large = world.spawn_large_fireball(&shot, 3);
        let small = world.spawn_small_fireball(&FireballShot {
            position: Vec3::new(10.5, 100.0, 0.5),
            ..shot
        });
        let hooks = world.level().entity_hooks().clone();
        for _ in 0..2 {
            hooks.scope(|| world.tick_entities());
            let mut log = sink.ignitions.lock().unwrap();
            assert_eq!(
                *log,
                [
                    (large, CombustCause::Projectile, None, 20),
                    (small, CombustCause::Projectile, None, 20)
                ]
            );
            log.clear();
            for uid in [large, small] {
                assert!(world.entity(uid).unwrap().remaining_fire_ticks <= 0);
            }
        }
    }

    /// 飞行照 `AbstractHurtingProjectile.tick`：构造时 0.1，每刻先加 0.1 再乘 0.95。
    ///
    /// Flight follows `AbstractHurtingProjectile.tick`: 0.1 at construction, then +0.1 and
    /// ×0.95 per tick.
    #[test]
    fn a_large_fireball_flies_like_a_small_one() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let id = world.spawn_large_fireball(
            &shot(Vec3::new(0.5, 100.0, 0.5), Vec3::new(0.0, 0.0, 2.0)),
            3,
        );
        let fireball = world.entity(id).unwrap();
        assert_eq!(fireball.kind.entity_type(), entity_type::FIREBALL);
        assert_eq!(fireball.delta, Vec3::new(0.0, 0.0, 0.1));
        world.tick_entities();
        let fireball = world.entity(id).unwrap();
        let speed = 0.2 * f64::from(0.95_f32);
        assert_eq!(fireball.delta, Vec3::new(0.0, 0.0, speed));
        let EntityKind::LargeFireball(state) = &fireball.kind else {
            panic!("a large fireball");
        };
        assert_eq!(state.explosion_power, 3);
        assert_eq!(fireball.remaining_fire_ticks, 20);
    }

    /// 打中方块就爆炸：开着 `mob_griefing` 时炸掉方块，火球消失。
    ///
    /// A block hit explodes: with `mob_griefing` on it breaks blocks, and the fireball goes.
    #[test]
    fn a_large_fireball_explodes_on_a_wall() {
        let mut level = TestLevel::new();
        for y in 60..70 {
            level.set(BlockPos::new(3, y, 0), BlockState(blocks::DIRT));
        }
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let id = world.spawn_large_fireball(
            &shot(Vec3::new(1.5, 64.5, 0.5), Vec3::new(1.0, 0.0, 0.0)),
            1,
        );
        for _ in 0..20 {
            world.tick_entities();
        }
        assert!(world.entity(id).is_none());
        assert!(world.block_state(BlockPos::new(3, 64, 0)).is_air());
    }

    /// 玩家打回去：速度换成视线，主人换成玩家，加速度回到 0.1。
    ///
    /// A player's punch: the look replaces the velocity, the player becomes the owner and
    /// the acceleration returns to 0.1.
    #[test]
    fn a_punch_redirects_the_fireball() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let id = world.spawn_large_fireball(
            &shot(Vec3::new(0.5, 100.0, 0.5), Vec3::new(1.0, 0.0, 0.0)),
            1,
        );
        world.with_entity_mut(id, &mut |entity| {
            if let EntityKind::LargeFireball(fireball) = &mut entity.kind {
                fireball.core.acceleration_power = 0.05;
            }
        });
        let look = Vec3::new(0.0, 0.0, -1.0);
        assert!(world.deflect_redirectable_projectile(id, 7, [9; 16], look));
        let fireball = world.entity(id).unwrap();
        assert_eq!(fireball.delta, look);
        let EntityKind::LargeFireball(state) = &fireball.kind else {
            panic!("a large fireball");
        };
        assert_eq!(state.core.owner, Some(7));
        assert_eq!(state.core.owner_uuid, Some([9; 16]));
        assert_eq!(state.core.acceleration_power, 0.1);
        assert!(!world.deflect_redirectable_projectile(12345, 7, [9; 16], look));
    }

    /// 风弹也在 `#redirectable_projectile` 里：旋风人的风弹当场打得回去；玩家的风弹
    /// `noDeflectTicks` 没走完时 `WindCharge.deflect` 拒绝，速度和主人都不动。
    ///
    /// Wind charges are `#redirectable_projectile` too: a breeze's is sent back at once, while
    /// a player's refuses through `WindCharge.deflect` until `noDeflectTicks` runs out, keeping
    /// its velocity and owner.
    #[test]
    fn a_punch_redirects_a_wind_charge_after_its_grace_ticks() {
        use super::super::wind_charge::{WindChargeShot, WindChargeVariant};
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let spawn = |world: &mut World<'_>, variant| {
            world.spawn_entity(Entity::wind_charge(&WindChargeShot {
                position: Vec3::new(0.5, 100.0, 0.5),
                direction: Vec3::new(1.0, 0.0, 0.0),
                power: 1.0,
                uncertainty: 0.0,
                variant,
                owner: None,
                owner_uuid: None,
            }))
        };
        let look = Vec3::new(0.0, 0.0, -1.0);
        let player_charge = spawn(&mut world, WindChargeVariant::Player);
        let before = world.entity(player_charge).unwrap().delta;
        assert!(!world.deflect_redirectable_projectile(player_charge, 7, [9; 16], look));
        assert_eq!(world.entity(player_charge).unwrap().delta, before);
        let breeze_charge = spawn(&mut world, WindChargeVariant::Breeze);
        assert!(world.deflect_redirectable_projectile(breeze_charge, 7, [9; 16], look));
        let charge = world.entity(breeze_charge).unwrap();
        assert_eq!(charge.delta, look);
        let EntityKind::WindCharge(state) = &charge.kind else {
            panic!("a wind charge");
        };
        assert_eq!(state.owner, Some(7));
        assert_eq!(state.owner_uuid, Some([9; 16]));
        assert_eq!(state.acceleration_power, 0.1);
        assert!(state.needs_sync);
    }
}
