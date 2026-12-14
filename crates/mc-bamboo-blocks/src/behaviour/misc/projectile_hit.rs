//! 官方 `BlockState.onProjectileHit`：弹射物打中方块时方块自己的反应。
//!
//! | 官方类 | 做什么 |
//! |---|---|
//! | `AbstractCandleBlock` | 着火的弹射物点着能点的蜡烛 / 蜡烛蛋糕 |
//! | `AmethystBlock` | 紫水晶块和紫水晶簇响一声 `block.amethyst_block.chime` |
//! | `BellBlock` | 打在钟的侧面就敲响（主人是玩家时记 `bell_ring`） |
//! | `BigDripleafBlock` | 大型垂滴叶直接倒成 `FULL` 并响一声 |
//! | `CampfireBlock` | 着火的弹射物点着没点、没泡水的营火 |
//! | `ChorusFlowerBlock` | 打碎紫颂花（掉落） |
//! | `DecoratedPotBlock` | 先换成裂开的样子，再打碎（掉陶片） |
//! | `SpeleothemBlock` | 速度大于 0.6 的三叉戟打碎滴水石锥 / 硫磺尖刺 |
//! | `TargetBlock` | 按命中点离面心的距离输出 1–15 的红石信号，箭 20 刻、别的 8 刻（主人是玩家时记 `target_hit`） |
//! | `TntBlock` | 着火的弹射物点燃 TNT |
//!
//! 营火、紫颂花、饰纹陶罐、滴水石锥和 TNT 先问 `Projectile.mayInteract`：主人是玩家时按
//! `ServerLevel.mayInteract`（出生点保护和世界边界），主人是别的实体时看 `mob_griefing`，没有主人时
//! 放行。打碎的三种再问 `Projectile.mayBreak`：类型在 `#impact_projectiles` 里、
//! `projectiles_can_break_blocks` 开着，并且 `canBreakBlockInAdventureMode` 通过。箭的 `can_break`
//! 来自弹药本身。蜡烛、紫水晶、钟、垂滴叶和
//! 标靶官方不问这两项。
//!
//! Official `BlockState.onProjectileHit`: what a block does when a projectile hits it.
//! Campfires, chorus flowers, decorated pots, dripstone and TNT first ask
//! `Projectile.mayInteract`: with a player owner it is `ServerLevel.mayInteract` (spawn
//! protection and the world border), with another owner it is `mob_griefing`, and without an
//! owner it passes. The three breaking cases also ask `Projectile.mayBreak`: the type is in
//! `#impact_projectiles`, `projectiles_can_break_blocks` is on and
//! `canBreakBlockInAdventureMode` passes. Arrows inherit `can_break` from the ammo. Candles, amethyst, bells,
//! big dripleaves and targets ask neither.

use mc_bamboo_core::{Axis, BlockPos, Direction, Vec3, mth};
use mc_bamboo_data::{
    BlockAncestor, entity_type_tag, registries::custom_stat, sounds::sound_event,
};

use crate::{
    Effect,
    entity::EntityUid,
    state::{CRACKED, LIT, POWER, WATERLOGGED},
    world::{UPDATE_ALL_IMMEDIATE, UPDATE_LIMIT, UPDATE_NONE, World},
};

/// `GameType.ADVENTURE` 的 ID。
///
/// The id of `GameType.ADVENTURE`.
const ADVENTURE: i32 = 2;

/// `TargetBlock.ACTIVATION_TICKS_ARROWS` / `ACTIVATION_TICKS_OTHER`。
///
/// `TargetBlock.ACTIVATION_TICKS_ARROWS` / `ACTIVATION_TICKS_OTHER`.
const TARGET_TICKS_ARROWS: i32 = 20;
const TARGET_TICKS_OTHER: i32 = 8;

/// 打中方块的那个弹射物，`onProjectileHit` 要看的那几样。
///
/// The projectile that hit the block: what `onProjectileHit` looks at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectileHit<'a> {
    /// 弹射物自己的实体编号，世界方块事件把它当改方块的实体。
    ///
    /// The projectile's own uid; world block events report it as the changing entity.
    pub entity: EntityUid,
    /// 投射物自己的谓词。 / The projectile's saved predicate.
    pub can_break: Option<&'a mc_bamboo_protocol::components::ComponentValue>,
    /// 箭的原物品，点燃 TNT 时单独检查。 / The original arrow stack, checked separately for TNT.
    pub pickup: Option<&'a mc_bamboo_protocol::item::ItemStack>,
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
    /// 是不是 `AbstractArrow`（箭、光灵箭、三叉戟）：标靶的信号留 20 刻，别的弹射物 8 刻。
    ///
    /// Whether this is an `AbstractArrow` (arrows, spectral arrows, tridents): a target
    /// keeps its signal for 20 ticks, 8 for other projectiles.
    pub arrow: bool,
    /// `BlockHitResult.getDirection()`：打中的那一面。
    ///
    /// `BlockHitResult.getDirection()`: the face that was hit.
    pub face: Direction,
    /// `BlockHitResult.getLocation()`：命中点。
    ///
    /// `BlockHitResult.getLocation()`: the hit point.
    pub location: Vec3,
    /// 弹射物这一刻的位置（`TARGET_BLOCK_HIT` 的实体谓词按它量距离）。
    ///
    /// The projectile's position now (the `TARGET_BLOCK_HIT` entity predicate measures from it).
    pub position: Vec3,
}

/// 弹射物 `hit` 打中 `pos`（官方 `Projectile.onHitBlock` → `BlockState.onProjectileHit`）。
///
/// Projectile `hit` hits `pos` (official `Projectile.onHitBlock` →
/// `BlockState.onProjectileHit`).
pub fn on_projectile_hit(world: &mut World, pos: BlockPos, hit: &ProjectileHit) {
    let state = world.block_state(pos);
    if state.is_a(BlockAncestor::AbstractCandleBlock) {
        // `AbstractCandleBlock.onProjectileHit`：着火且 `canBeLit` 就 `setLit(..., true)`，
        // 标志 11。蜡烛还要求没泡水。
        // `AbstractCandleBlock.onProjectileHit`: a burning projectile lights a candle that
        // `canBeLit`, flags 11; a candle must also be dry.
        let dry = !state.is_a(BlockAncestor::CandleBlock) || !state.get(WATERLOGGED);
        if hit.on_fire && dry && !state.get(LIT) && !arrow_ignition_vetoed(world, hit, pos, state) {
            world.set_block(pos, state.with(LIT, true), UPDATE_ALL_IMMEDIATE);
        }
    } else if state.is_a(BlockAncestor::AmethystBlock) {
        // `AmethystBlock.onProjectileHit`：音高 `0.5 + nextFloat() * 1.2`，取世界随机源。
        // `AmethystBlock.onProjectileHit`: pitch `0.5 + nextFloat() * 1.2` from the level random.
        let pitch = 0.5 + world.random().next_float() * 1.2;
        world.play_block_sound(
            pos,
            sound_event("minecraft:block.amethyst_block.chime"),
            1.0,
            pitch,
        );
    } else if state.is_a(BlockAncestor::BellBlock) {
        // `BellBlock.onProjectileHit` → `onHit(level, state, hit, 玩家主人, true)`。
        // `BellBlock.onProjectileHit` → `onHit(level, state, hit, player owner, true)`.
        let click_y = hit.location.y - f64::from(pos.y);
        if crate::behaviour::attached::bell::is_proper_hit(state, hit.face, click_y) {
            let player = owner_player(world, hit);
            crate::behaviour::attached::bell::ring(
                world,
                pos,
                Some(hit.face),
                crate::behaviour::attached::bell::Ringer {
                    entity: player,
                    player: player.is_some(),
                },
            );
            if let Some(player) = player {
                world.push_effect(Effect::AwardCustomStat {
                    player,
                    stat: custom_stat::BELL_RING,
                    amount: 1,
                });
            }
        }
    } else if state.is_a(BlockAncestor::BigDripleafBlock) {
        crate::behaviour::plants::tilt_big_dripleaf_full(state, world, pos);
    } else if state.is_a(BlockAncestor::CampfireBlock) {
        // `CampfireBlock.onProjectileHit`：着火、能交互、没点着、没泡水才点，`setBlock(..., 11)`。
        // `CampfireBlock.onProjectileHit`: lit only when burning, allowed, unlit and dry.
        if hit.on_fire
            && may_interact(world, hit, pos)
            && !state.get(LIT)
            && !state.get(WATERLOGGED)
            && !arrow_ignition_vetoed(world, hit, pos, state)
        {
            world.set_block(pos, state.with(LIT, true), UPDATE_ALL_IMMEDIATE);
        }
    } else if state.is_a(BlockAncestor::ChorusFlowerBlock) {
        if may_interact(world, hit, pos)
            && may_break(world, hit, pos)
            && !shatter_vetoed(world, hit, pos)
        {
            world.destroy_block(pos, true, UPDATE_LIMIT);
        }
    } else if state.is_a(BlockAncestor::DecoratedPotBlock) {
        // `DecoratedPotBlock.onProjectileHit`：先 `setBlock(cracked, 260)`，再 `destroyBlock`，
        // 掉落表按裂开的样子掉陶片。
        // `DecoratedPotBlock.onProjectileHit`: `setBlock(cracked, 260)` first, then
        // `destroyBlock`, so the loot table drops sherds for a cracked pot.
        if may_interact(world, hit, pos)
            && may_break(world, hit, pos)
            && !shatter_vetoed(world, hit, pos)
        {
            world.set_block(pos, state.with(CRACKED, true), UPDATE_NONE);
            world.destroy_block(pos, true, UPDATE_LIMIT);
        }
    } else if state.is_a(BlockAncestor::SpeleothemBlock) {
        if may_interact(world, hit, pos)
            && may_break(world, hit, pos)
            && hit.trident
            && hit.delta.length() > 0.6
            && !shatter_vetoed(world, hit, pos)
        {
            world.destroy_block(pos, true, UPDATE_LIMIT);
        }
    } else if state.is_a(BlockAncestor::TargetBlock) {
        target_hit(world, pos, hit);
    } else if state.is_a(BlockAncestor::TntBlock) && hit.on_fire && may_interact(world, hit, pos) {
        if owner_mode(world, hit) == Some(ADVENTURE)
            && !hit.pickup.is_some_and(|stack| {
                let patch = stack.patch();
                matches!(patch.get(mc_bamboo_data::registries::data_component_type::CAN_BREAK),
                    Some(mc_bamboo_protocol::components::ComponentValue::CanBreak(rules))
                        if crate::predicate::any_matches(rules, state))
            })
        {
            return;
        }
        let igniter = hit.owner.filter(|_| hit.owner_living);
        let cause = crate::block_hooks::PrimeCause::Projectile;
        let refused =
            world.block_game_rules().tnt_explodes && world.vetoes_prime(hit.owner, pos, cause);
        if !refused && world.spawn_tnt(pos, igniter) >= 0 {
            world.remove_block(pos);
        }
    }
}

/// `TargetBlock.onProjectileHit` → `updateRedstoneOutput`：这一格还没有排着自己的计划刻时，
/// 按 `getRedstoneStrength` 写 `power` 并排 20（箭）或 8 刻后清零。主人是玩家时记 `target_hit`，
/// 再触发 `CriteriaTriggers.TARGET_BLOCK_HIT`（信号强度照算出来的值，不管写没写进去）。
///
/// `TargetBlock.onProjectileHit` → `updateRedstoneOutput`: unless the block already has its
/// own tick scheduled, write `getRedstoneStrength` into `power` and schedule the reset 20
/// (arrows) or 8 ticks later. A player owner gets `target_hit`, then
/// `CriteriaTriggers.TARGET_BLOCK_HIT` fires with the computed strength, written or not.
fn target_hit(world: &mut World, pos: BlockPos, hit: &ProjectileHit) {
    let state = world.block_state(pos);
    let strength = target_strength(hit.face, hit.location);
    let delay = if hit.arrow {
        TARGET_TICKS_ARROWS
    } else {
        TARGET_TICKS_OTHER
    };
    if !world.has_scheduled_tick(pos, state.block()) {
        world.set_block_and_update(pos, state.with(POWER, strength));
        world.schedule_tick(pos, state.block(), delay);
    }
    if let Some(player) = owner_player(world, hit) {
        world.push_effect(Effect::AwardCustomStat {
            player,
            stat: custom_stat::TARGET_HIT,
            amount: 1,
        });
        world.push_effect(Effect::TargetBlockHit {
            player,
            projectile: hit.entity_type,
            position: hit.position,
            signal: strength,
        });
    }
}

/// `TargetBlock.getRedstoneStrength`：命中点在这一面上离面心越近越强，`max(1, ceil(15 *
/// clamp((0.5 - d) / 0.5, 0, 1)))`，`d` 取这一面两条轴上 `|frac - 0.5|` 的较大者。
///
/// `TargetBlock.getRedstoneStrength`: the closer the hit is to the face centre the stronger;
/// `d` is the larger `|frac - 0.5|` along the face's two axes.
pub fn target_strength(face: Direction, location: Vec3) -> i32 {
    let centre = |value: f64| (mth::frac(value) - 0.5).abs();
    let (x, y, z) = (centre(location.x), centre(location.y), centre(location.z));
    let distance = match face.axis() {
        Axis::Y => x.max(z),
        Axis::Z => x.max(y),
        Axis::X => y.max(z),
    };
    mth::ceil(15.0 * ((0.5 - distance) / 0.5).clamp(0.0, 1.0)).max(1)
}

/// 主人是玩家时它的实体号。
///
/// The owner's uid when it is a player.
fn owner_player(world: &World, hit: &ProjectileHit) -> Option<EntityUid> {
    owner_mode(world, hit).and(hit.owner)
}

/// 着火的弹射物点蜡烛或营火之前问监听方（`BlockIgniteEvent` 的 `ARROW`）。
///
/// Ask listeners before a burning projectile lights a candle or campfire.
/// 弹射物打碎紫颂花、饰纹陶罐或滴水石锥之前问世界方块事件（Paper 的
/// `EntityChangeBlockEvent`，拟写状态是流体留下的方块）；拒绝时方块留着。
///
/// Ask the world block event before a projectile shatters a chorus flower, decorated pot or
/// dripstone (Paper's `EntityChangeBlockEvent`, proposing what the fluid leaves); a veto keeps
/// the block.
fn shatter_vetoed(world: &World, hit: &ProjectileHit, pos: BlockPos) -> bool {
    world.vetoes_entity_change(hit.entity, pos, world.fluid_state(pos).legacy_block())
}

fn arrow_ignition_vetoed(
    world: &World,
    hit: &ProjectileHit,
    pos: BlockPos,
    state: crate::BlockState,
) -> bool {
    let cause = crate::block_hooks::IgniteCause::Arrow;
    world.vetoes_ignition(hit.owner, pos, state.with(LIT, true), cause)
}

/// 主人是玩家时它的游戏模式 ID。
///
/// The game mode id of the owner when it is a player.
fn owner_mode(world: &World, hit: &ProjectileHit) -> Option<i32> {
    player_mode(world, hit.owner?)
}

/// 这名玩家的游戏模式；`uid` 不是在线玩家时是 `None`。
///
/// This player's game mode; `None` when `uid` is not an online player.
fn player_mode(world: &World, uid: EntityUid) -> Option<i32> {
    world
        .player_views()
        .into_iter()
        .find(|player| player.uid == uid)
        .map(|player| player.game_mode)
}

/// 官方 `Projectile.mayInteract(level, pos)`。
///
/// Official `Projectile.mayInteract(level, pos)`.
fn may_interact(world: &World, hit: &ProjectileHit, pos: BlockPos) -> bool {
    projectile_may_interact(world, hit.owner, pos)
}

/// 官方 `Projectile.mayInteract(level, pos)`，按主人算：没有主人就过；主人是玩家时按
/// `ServerLevel.mayInteract`；别的主人看 `mobGriefing`。
///
/// Official `Projectile.mayInteract(level, pos)` from the owner: none passes, a player
/// owner uses `ServerLevel.mayInteract`, any other owner depends on `mobGriefing`.
pub(crate) fn projectile_may_interact(
    world: &World,
    owner: Option<EntityUid>,
    pos: BlockPos,
) -> bool {
    match owner {
        None => true,
        Some(owner) if player_mode(world, owner).is_some() => world.player_may_interact(owner, pos),
        Some(_) => world.block_game_rules().mob_griefing,
    }
}

/// 无主投射物读服务器默认模式，生物射出的投射物也要通过谓词。
/// Ownerless shots use the server default mode. Mob shots also require a predicate.
fn may_break(world: &World, hit: &ProjectileHit, pos: BlockPos) -> bool {
    let impact = entity_type_tag("minecraft:impact_projectiles")
        .is_some_and(|ids| ids.contains(&hit.entity_type));
    if !impact || !world.block_game_rules().projectiles_can_break_blocks {
        return false;
    }
    let unrestricted = match hit.owner {
        None => !world.level().default_adventure_mode(),
        Some(_) => owner_mode(world, hit).is_some_and(|mode| mode != ADVENTURE),
    };
    if unrestricted {
        return true;
    }
    let Some(mc_bamboo_protocol::components::ComponentValue::CanBreak(rules)) = hit.can_break
    else {
        return false;
    };
    let state = world.block_state(pos);
    rules.iter().any(|rule| {
        crate::predicate::matches_state(rule, state)
            && rule
                .nbt
                .as_ref()
                .is_none_or(|nbt| world.level().projectile_matches_nbt(pos, nbt))
    })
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
    fn shot(entity_type: i32, on_fire: bool) -> ProjectileHit<'static> {
        ProjectileHit {
            entity: 8,
            can_break: None,
            pickup: None,
            entity_type,
            on_fire,
            owner: Some(SHOOTER),
            owner_living: true,
            delta: Vec3::new(0.0, -1.0, 0.0),
            trident: entity_type == entity_type::TRIDENT,
            arrow: matches!(
                entity_type,
                entity_type::ARROW | entity_type::SPECTRAL_ARROW | entity_type::TRIDENT
            ),
            face: mc_bamboo_core::Direction::Up,
            location: Vec3::new(2.5, 65.0, 3.5),
            position: Vec3::new(2.5, 65.0, 3.5),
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

    /// 官方 `TargetBlock.getRedstoneStrength`：打在面心是 15，越往边越弱，最少 1。
    ///
    /// Official `TargetBlock.getRedstoneStrength`: 15 at the face centre, weaker towards the
    /// edge, at least 1.
    #[test]
    fn target_strength_falls_off_from_the_face_centre() {
        use super::target_strength;
        use mc_bamboo_core::Direction;
        assert_eq!(
            target_strength(Direction::Up, Vec3::new(2.5, 65.0, 3.5)),
            15
        );
        assert_eq!(
            target_strength(Direction::Up, Vec3::new(2.75, 65.0, 3.5)),
            8
        );
        assert_eq!(
            target_strength(Direction::Up, Vec3::new(2.99, 65.0, 3.01)),
            1
        );
        // 西面看的是 y 和 z。
        assert_eq!(
            target_strength(Direction::West, Vec3::new(2.0, 64.625, 3.5)),
            12
        );
    }

    /// 官方 `TargetBlock.updateRedstoneOutput`：箭留 20 刻，别的弹射物 8 刻；排着计划刻时
    /// 不改信号。玩家主人记一次 `target_hit`。
    ///
    /// Official `TargetBlock.updateRedstoneOutput`: 20 ticks for arrows, 8 for anything else;
    /// with a tick already scheduled the signal stays. A player owner gets `target_hit`.
    #[test]
    fn a_projectile_powers_a_target_for_eight_or_twenty_ticks() {
        use crate::state::POWER;
        for (entity, delay) in [(entity_type::SNOWBALL, 8), (entity_type::ARROW, 20)] {
            let mut level = TestLevel::new();
            level.set(POS, BlockState(blocks::TARGET));
            level
                .players
                .push(test_player(SHOOTER, Vec3::new(0.5, 64.0, 0.5)));
            let mut ticks = BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            on_projectile_hit(&mut world, POS, &shot(entity, false));
            assert_eq!(world.block_state(POS).get(POWER), 15);
            assert!(world.has_scheduled_tick(POS, BlockState(blocks::TARGET).block()));
            // 第二发打在边上：已经排着计划刻，信号不变。
            let edge = ProjectileHit {
                location: Vec3::new(2.99, 65.0, 3.5),
                ..shot(entity, false)
            };
            on_projectile_hit(&mut world, POS, &edge);
            assert_eq!(world.block_state(POS).get(POWER), 15);
            let effects = world.into_effects();
            let stats = effects
                .iter()
                .filter(|effect| {
                    matches!(effect, crate::Effect::AwardCustomStat { player, stat, amount: 1 }
                        if *player == SHOOTER
                            && *stat == mc_bamboo_data::registries::custom_stat::TARGET_HIT)
                })
                .count();
            assert_eq!(stats, 2);
            let due: Vec<_> = ticks
                .pending()
                .map(|tick| (tick.pos, tick.trigger_tick))
                .collect();
            assert_eq!(due, vec![(POS, i64::from(delay))], "entity {entity}");
        }
    }

    /// 官方 `AbstractCandleBlock.onProjectileHit`：着火的弹射物点着蜡烛和蜡烛蛋糕，泡水的
    /// 蜡烛不点；不着火的不点。
    ///
    /// Official `AbstractCandleBlock.onProjectileHit`: a burning projectile lights candles and
    /// candle cakes but not a waterlogged candle; a cold one lights nothing.
    #[test]
    fn a_burning_projectile_lights_candles() {
        let candle = BlockState(blocks::CANDLE).with(LIT, false);
        let (lit, _) = strike(candle, shot(entity_type::SNOWBALL, true), true);
        assert!(lit.get(LIT), "spawn protection does not matter for candles");
        let (cold, _) = strike(candle, shot(entity_type::SNOWBALL, false), false);
        assert!(!cold.get(LIT));
        let wet = candle.with(crate::state::WATERLOGGED, true);
        let (wet, _) = strike(wet, shot(entity_type::ARROW, true), false);
        assert!(!wet.get(LIT));
        let cake = BlockState(blocks::CANDLE_CAKE).with(LIT, false);
        let (cake, _) = strike(cake, shot(entity_type::EGG, true), false);
        assert!(cake.get(LIT));
    }

    /// 官方 `BigDripleafBlock.onProjectileHit`：直接倒成 `FULL` 并排 100 刻的复位。
    ///
    /// Official `BigDripleafBlock.onProjectileHit`: straight to `FULL` with the 100-tick reset.
    #[test]
    fn a_projectile_tilts_a_big_dripleaf_fully() {
        use crate::state::{TILT, Tilt};
        let (tilted, _) = strike(
            BlockState(blocks::BIG_DRIPLEAF),
            shot(entity_type::SNOWBALL, false),
            false,
        );
        assert_eq!(tilted.get(TILT), Tilt::Full);
    }
}
