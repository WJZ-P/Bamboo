//! 官方 `BlockState.onProjectileHit`：弹射物打中方块时方块自己的反应。
//!
//! | 官方类 | 做什么 |
//! |---|---|
//! | `CampfireBlock` | 着火的弹射物点着没点、没泡水的营火 |
//! | `ChorusFlowerBlock` | 打碎紫颂花（掉落） |
//! | `DecoratedPotBlock` | 先换成裂开的样子，再打碎（掉陶片） |
//! | `SpeleothemBlock` | 速度大于 0.6 的三叉戟打碎滴水石锥 / 硫磺尖刺 |
//! | `TntBlock` | 着火的弹射物点燃 TNT |
//!
//! 每一处都先问 `Projectile.mayInteract`：主人是玩家时按 `ServerLevel.mayInteract`（出生点
//! 保护和世界边界），主人是别的实体时看 `mob_griefing`，没有主人时放行。打碎的三种再问
//! `Projectile.mayBreak`：类型在 `#impact_projectiles` 里、`projectiles_can_break_blocks` 开着，
//! 并且 `canBreakBlockInAdventureMode` 通过。弹射物自己的 `canBreak` 谓词（拿着带 `can_break`
//! 的武器射出）没有建模，按空谓词算。
//!
//! Official `BlockState.onProjectileHit`: what a block does when a projectile hits it.
//! Each case first asks `Projectile.mayInteract`: with a player owner it is
//! `ServerLevel.mayInteract` (spawn protection and the world border), with another owner
//! it is `mob_griefing`, and without an owner it passes. The three breaking cases also ask
//! `Projectile.mayBreak`: the type is in `#impact_projectiles`,
//! `projectiles_can_break_blocks` is on and `canBreakBlockInAdventureMode` passes. The
//! projectile's own `canBreak` predicate (shot from a weapon with `can_break`) is not
//! modelled and counts as empty.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{BlockAncestor, entity_type_tag};

use crate::{
    entity::EntityUid,
    state::{CRACKED, LIT, WATERLOGGED},
    world::{UPDATE_ALL_IMMEDIATE, UPDATE_LIMIT, UPDATE_NONE, World},
};

/// `GameType.ADVENTURE` 的 ID。
///
/// The id of `GameType.ADVENTURE`.
const ADVENTURE: i32 = 2;

/// 打中方块的那个弹射物，`onProjectileHit` 要看的那几样。
///
/// The projectile that hit the block: what `onProjectileHit` looks at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectileHit {
    /// 弹射物的实体类型 ID（`#impact_projectiles` 按它查）。
    ///
    /// The projectile's entity type id (checked against `#impact_projectiles`).
    pub entity_type: i32,
    /// `Entity.isOnFire()`。
    pub on_fire: bool,
    /// `Projectile.getOwner()`。
    pub owner: Option<EntityUid>,
    /// 主人是不是活体（`TntBlock.prime` 的点燃者只收 `LivingEntity`）。
    ///
    /// Whether the owner is a living entity (`TntBlock.prime` only takes a
    /// `LivingEntity` igniter).
    pub owner_living: bool,
    /// `getDeltaMovement()`：打中那一刻、还没被清零的速度。
    ///
    /// `getDeltaMovement()`: the velocity at the hit, before it is cleared.
    pub delta: Vec3,
    /// 是不是 `ThrownTrident`。
    ///
    /// Whether this is a `ThrownTrident`.
    pub trident: bool,
}

/// 弹射物 `hit` 打中 `pos`（官方 `Projectile.onHitBlock` → `BlockState.onProjectileHit`）。
///
/// Projectile `hit` hits `pos` (official `Projectile.onHitBlock` →
/// `BlockState.onProjectileHit`).
pub fn on_projectile_hit(world: &mut World, pos: BlockPos, hit: &ProjectileHit) {
    let state = world.block_state(pos);
    if state.is_a(BlockAncestor::CampfireBlock) {
        // `CampfireBlock.onProjectileHit`：着火、能交互、没点着、没泡水才点，`setBlock(..., 11)`。
        // `CampfireBlock.onProjectileHit`: lit only when burning, allowed, unlit and dry.
        if hit.on_fire
            && may_interact(world, hit, pos)
            && !state.get(LIT)
            && !state.get(WATERLOGGED)
        {
            world.set_block(pos, state.with(LIT, true), UPDATE_ALL_IMMEDIATE);
        }
    } else if state.is_a(BlockAncestor::ChorusFlowerBlock) {
        if may_interact(world, hit, pos) && may_break(world, hit, pos) {
            world.destroy_block(pos, true, UPDATE_LIMIT);
        }
    } else if state.is_a(BlockAncestor::DecoratedPotBlock) {
        // `DecoratedPotBlock.onProjectileHit`：先 `setBlock(cracked, 260)`，再 `destroyBlock`，
        // 掉落表按裂开的样子掉陶片。
        // `DecoratedPotBlock.onProjectileHit`: `setBlock(cracked, 260)` first, then
        // `destroyBlock`, so the loot table drops sherds for a cracked pot.
        if may_interact(world, hit, pos) && may_break(world, hit, pos) {
            world.set_block(pos, state.with(CRACKED, true), UPDATE_NONE);
            world.destroy_block(pos, true, UPDATE_LIMIT);
        }
    } else if state.is_a(BlockAncestor::SpeleothemBlock) {
        if may_interact(world, hit, pos)
            && may_break(world, hit, pos)
            && hit.trident
            && hit.delta.length() > 0.6
        {
            world.destroy_block(pos, true, UPDATE_LIMIT);
        }
    } else if state.is_a(BlockAncestor::TntBlock) && hit.on_fire && may_interact(world, hit, pos) {
        // `TntBlock.prime(level, pos, 活体主人, 箭的原物品)` 成功才 `removeBlock`。冒险模式的
        // 主人要看物品的 `can_break`，箭上没有，按点不着算。
        // `TntBlock.prime(level, pos, living owner, arrow origin stack)` must succeed before
        // `removeBlock`. An adventure-mode owner needs the stack's `can_break`, which arrows
        // lack, so it does not light.
        if owner_mode(world, hit) == Some(ADVENTURE) {
            return;
        }
        let igniter = hit.owner.filter(|_| hit.owner_living);
        if world.spawn_tnt(pos, igniter) >= 0 {
            world.remove_block(pos);
        }
    }
}

/// 主人是玩家时它的游戏模式 ID。
///
/// The game mode id of the owner when it is a player.
fn owner_mode(world: &World, hit: &ProjectileHit) -> Option<i32> {
    let owner = hit.owner?;
    world
        .player_views()
        .into_iter()
        .find(|player| player.uid == owner)
        .map(|player| player.game_mode)
}

/// 官方 `Projectile.mayInteract(level, pos)`。
///
/// Official `Projectile.mayInteract(level, pos)`.
fn may_interact(world: &World, hit: &ProjectileHit, pos: BlockPos) -> bool {
    match hit.owner {
        None => true,
        Some(owner) if owner_mode(world, hit).is_some() => world.player_may_interact(owner, pos),
        Some(_) => world.block_game_rules().mob_griefing,
    }
}

/// 官方 `Projectile.mayBreak(level, pos)`。`canBreakBlockInAdventureMode`：没有主人时只要默认
/// 游戏模式不是冒险就过（Bamboo 按不是冒险算）；主人是非冒险模式的玩家就过；其余（冒险模式的
/// 玩家、别的实体）要看弹射物的 `canBreak` 谓词，没有建模，按不过算。
///
/// Official `Projectile.mayBreak(level, pos)`. `canBreakBlockInAdventureMode`: without an
/// owner it passes unless the default game mode is adventure (Bamboo assumes it is not);
/// a non-adventure player owner passes; anything else (an adventure player, another
/// entity) needs the projectile's `canBreak` predicate, which is not modelled and fails.
fn may_break(world: &World, hit: &ProjectileHit, _pos: BlockPos) -> bool {
    let impact = entity_type_tag("minecraft:impact_projectiles")
        .is_some_and(|ids| ids.contains(&hit.entity_type));
    if !impact || !world.block_game_rules().projectiles_can_break_blocks {
        return false;
    }
    match hit.owner {
        None => true,
        Some(_) => owner_mode(world, hit).is_some_and(|mode| mode != ADVENTURE),
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::{BlockPos, Vec3};
    use mc_bamboo_data::{blocks, registries::entity_type};

    use super::{ProjectileHit, on_projectile_hit};
    use crate::{
        BlockState, BlockTicks,
        entity::mob::throttle::test_player,
        state::{CRACKED, LIT},
        testing::TestLevel,
        world::World,
    };

    const POS: BlockPos = BlockPos::new(2, 64, 3);
    const SHOOTER: i32 = 7;

    /// 玩家 `SHOOTER` 射出的弹射物。
    ///
    /// A projectile shot by the player `SHOOTER`.
    fn shot(entity_type: i32, on_fire: bool) -> ProjectileHit {
        ProjectileHit {
            entity_type,
            on_fire,
            owner: Some(SHOOTER),
            owner_living: true,
            delta: Vec3::new(0.0, -1.0, 0.0),
            trident: entity_type == entity_type::TRIDENT,
        }
    }

    /// 在 `POS` 放 `state`，让 `hit` 打中它，返回之后的方块和实体数。`protected` 时 `POS`
    /// 受出生点保护。
    ///
    /// Put `state` at `POS`, let `hit` strike it and return the block and entity count
    /// afterwards. With `protected`, `POS` is under spawn protection.
    fn strike(state: BlockState, hit: ProjectileHit, protected: bool) -> (BlockState, usize) {
        let mut level = TestLevel::new();
        level.set(POS, state);
        level
            .players
            .push(test_player(SHOOTER, Vec3::new(0.5, 64.0, 0.5)));
        if protected {
            level.spawn_protected.insert(POS);
        }
        let mut ticks = BlockTicks::default();
        {
            let mut world = World::new(&mut level, &mut ticks);
            on_projectile_hit(&mut world, POS, &hit);
            let _ = world.into_effects();
        }
        let entities = level.entities().ids().len();
        (level.get(POS), entities)
    }

    /// 官方 `CampfireBlock.onProjectileHit`：着火的箭点着营火；受出生点保护时不点。
    ///
    /// Official `CampfireBlock.onProjectileHit`: a burning arrow lights a campfire, but
    /// not under spawn protection.
    #[test]
    fn a_burning_arrow_lights_a_campfire_unless_spawn_protected() {
        let unlit = BlockState(blocks::CAMPFIRE).with(LIT, false);
        let (lit, _) = strike(unlit, shot(entity_type::ARROW, true), false);
        assert!(lit.get(LIT));
        let (kept, _) = strike(unlit, shot(entity_type::ARROW, true), true);
        assert!(!kept.get(LIT));
        let (cold, _) = strike(unlit, shot(entity_type::ARROW, false), false);
        assert!(!cold.get(LIT), "an arrow that is not burning does nothing");
    }

    /// 官方 `ChorusFlowerBlock.onProjectileHit`：箭打碎紫颂花；受出生点保护时不碎。
    ///
    /// Official `ChorusFlowerBlock.onProjectileHit`: an arrow breaks a chorus flower, but
    /// not under spawn protection.
    #[test]
    fn an_arrow_breaks_a_chorus_flower_unless_spawn_protected() {
        let flower = BlockState(blocks::CHORUS_FLOWER);
        let (broken, _) = strike(flower, shot(entity_type::ARROW, false), false);
        assert!(broken.is_air());
        let (kept, _) = strike(flower, shot(entity_type::ARROW, false), true);
        assert!(kept.is(blocks::CHORUS_FLOWER));
    }

    /// 官方 `DecoratedPotBlock.onProjectileHit`：箭打碎饰纹陶罐；受出生点保护时不碎、
    /// 也不裂。
    ///
    /// Official `DecoratedPotBlock.onProjectileHit`: an arrow breaks a decorated pot; under
    /// spawn protection it neither breaks nor cracks.
    #[test]
    fn an_arrow_breaks_a_decorated_pot_unless_spawn_protected() {
        let pot = BlockState(blocks::DECORATED_POT);
        let (broken, _) = strike(pot, shot(entity_type::ARROW, false), false);
        assert!(broken.is_air());
        let (kept, _) = strike(pot, shot(entity_type::ARROW, false), true);
        assert!(kept.is(blocks::DECORATED_POT));
        assert!(!kept.get(CRACKED));
    }

    /// 官方 `SpeleothemBlock.onProjectileHit`：快的三叉戟打碎滴水石锥，箭不行；受出生点
    /// 保护时三叉戟也不行。
    ///
    /// Official `SpeleothemBlock.onProjectileHit`: a fast trident breaks pointed dripstone
    /// and an arrow does not; under spawn protection the trident does not either.
    #[test]
    fn a_trident_breaks_pointed_dripstone_unless_spawn_protected() {
        let dripstone = BlockState(blocks::POINTED_DRIPSTONE);
        let (broken, _) = strike(dripstone, shot(entity_type::TRIDENT, false), false);
        assert!(broken.is_air());
        let (arrow, _) = strike(dripstone, shot(entity_type::ARROW, false), false);
        assert!(arrow.is(blocks::POINTED_DRIPSTONE));
        let (kept, _) = strike(dripstone, shot(entity_type::TRIDENT, false), true);
        assert!(kept.is(blocks::POINTED_DRIPSTONE));
    }

    /// 官方 `TntBlock.onProjectileHit`：着火的箭点燃 TNT（方块移走、生成点燃的 TNT）；受出生点
    /// 保护时不点。
    ///
    /// Official `TntBlock.onProjectileHit`: a burning arrow primes TNT (the block goes and
    /// primed TNT spawns), but not under spawn protection.
    #[test]
    fn a_burning_arrow_primes_tnt_unless_spawn_protected() {
        let tnt = BlockState(blocks::TNT);
        let (primed, entities) = strike(tnt, shot(entity_type::ARROW, true), false);
        assert!(primed.is_air());
        assert_eq!(entities, 1);
        let (kept, entities) = strike(tnt, shot(entity_type::ARROW, true), true);
        assert!(kept.is(blocks::TNT));
        assert_eq!(entities, 0);
    }

    /// 官方 `Projectile.mayInteract`：主人不是玩家时看 `mob_griefing`。
    ///
    /// Official `Projectile.mayInteract`: an owner that is not a player depends on
    /// `mob_griefing`.
    #[test]
    fn a_mob_shot_arrow_follows_mob_griefing() {
        let unlit = BlockState(blocks::CAMPFIRE).with(LIT, false);
        let mut level = TestLevel::new();
        level.set(POS, unlit);
        level.rules.mob_griefing = false;
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let hit = ProjectileHit {
            owner: Some(99),
            ..shot(entity_type::ARROW, true)
        };
        on_projectile_hit(&mut world, POS, &hit);
        let _ = world.into_effects();
        assert!(!level.get(POS).get(LIT));
    }
}
