//! 岛的一刻里的两个村庄自定义刷怪器：官方 `CatSpawner` 和 `VillageSiege`。
//!
//! 官方把它们登记在主世界的 `customSpawners` 里，排在 `PatrolSpawner` 之后、
//! `WanderingTraderSpawner` 之前；`tickCustomSpawners` 只在 `SPAWN_MOBS` 打开时调，
//! `spawnEnemies` 是 `SPAWN_MOBS && SPAWN_MONSTERS`。两个都不存档，每岛一份，岛拆分时
//! 两边各带一份。
//!
//! The island tick's two village custom spawners: vanilla `CatSpawner` and
//! `VillageSiege`. Vanilla registers them in the overworld's `customSpawners` after
//! `PatrolSpawner` and before `WanderingTraderSpawner`; `tickCustomSpawners` only runs
//! with `SPAWN_MOBS` on, and `spawnEnemies` is `SPAWN_MOBS && SPAWN_MONSTERS`. Neither is
//! saved; there is one per island and a split carries one to each side.

use mc_bamboo_blocks::{
    World,
    entity::mob::village_spawners::{SiegePlayer, VillageSiege},
};
use mc_bamboo_core::Vec3;
use mc_bamboo_data::dimension::DimId;
use mc_bamboo_protocol::packet::play::GameMode;

use crate::region::Region;

/// 先跑 `CatSpawner`，再跑 `VillageSiege`。
///
/// Run `CatSpawner`, then `VillageSiege`.
pub(crate) fn tick(region: &mut Region) {
    let rules = region.global.block_rules;
    if region.facts.dim != DimId::Overworld || !rules.spawn_mobs {
        return;
    }
    let spawn_enemies = rules.spawn_mobs && rules.spawn_monsters;
    // `getPlayers(LivingEntity::isAlive)`：活着的玩家，旁观者也算。
    // `getPlayers(LivingEntity::isAlive)`: living players, spectators included.
    let alive: Vec<Vec3> = region
        .players
        .values()
        .filter(|player| !player.health.is_dead_or_dying())
        .map(|player| player.position())
        .collect();
    // `level.players()`：全部玩家，旁观者在围城里跳过。
    // `level.players()`: every player; the siege skips spectators.
    let everyone: Vec<SiegePlayer> = region
        .players
        .values()
        .map(|player| SiegePlayer {
            position: player.position(),
            spectator: player.game_mode == GameMode::Spectator,
        })
        .collect();
    let mut cats = region.cat_spawner;
    let mut siege: VillageSiege = region.village_siege;
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        cats.tick(&mut world, &alive);
        siege.tick(&mut world, &everyone, spawn_enemies);
        world.into_effects()
    };
    region.cat_spawner = cats;
    region.village_siege = siege;
    crate::interaction::send_effects(region, None, &effects);
}
