//! 岛的一刻里的自定义刷怪器（官方 `ServerChunkCache.tickChunks` 末尾的
//! `level.tickCustomSpawners(spawnEnemies)`）。
//!
//! 目前只有一个 `PatrolSpawner`。官方在自然刷怪和随机刻之后才跑自定义刷怪器，这里放在
//! 随机刻之后、和随机刻同属一个剖析阶段。
//!
//! The island's custom spawners (vanilla `level.tickCustomSpawners(spawnEnemies)` at the
//! end of `ServerChunkCache.tickChunks`). Only the `PatrolSpawner` exists so far.
//! Vanilla runs custom spawners after natural spawning and the random ticks; this runs
//! after the random ticks, in the same profile phase.

use mc_bamboo_blocks::World;
use mc_bamboo_blocks::entity::mob::patrol::{self, PatrolFacts};
use mc_bamboo_data::gamerules::SPAWN_PATROLS;
use mc_bamboo_protocol::packet::play::GameMode;

use crate::region::Region;

/// 跑一遍自定义刷怪器。
///
/// Run the custom spawners once.
pub(crate) fn tick(region: &mut Region) {
    // 官方只给主世界登记自定义刷怪器。
    // Vanilla registers custom spawners for the overworld only.
    if !crate::village_spawn::has_custom_spawners(region) {
        return;
    }
    if let Some(plan) = region.global.spawn_plan {
        // 多岛时计时在主控上，这里只管选中的玩家在不在这个岛上。
        // With several islands the timer is on the master; all that is left is whether the
        // picked player is on this one.
        let Some((position, spectator)) = plan
            .patrol
            .and_then(|id| region.players.get(&id))
            .map(|player| (player.position(), player.game_mode == GameMode::Spectator))
        else {
            return;
        };
        let effects = {
            let (mut level, ticks) = region.block_level();
            let mut world = World::new(&mut level, ticks);
            patrol::try_spawn(&mut world, position, spectator);
            world.into_effects()
        };
        crate::interaction::send_effects(region, None, &effects);
        return;
    }
    let facts = PatrolFacts {
        // 官方只有在 `SPAWN_MOBS` 为真时才调 `tickCustomSpawners`，`spawnEnemies` 再是
        // `SPAWN_MONSTERS`。
        // Vanilla calls `tickCustomSpawners` only with `SPAWN_MOBS` on; `spawnEnemies`
        // is `SPAWN_MONSTERS` on top of that.
        spawn_enemies: region.global.block_rules.spawn_mobs
            && region.global.block_rules.spawn_monsters,
        spawn_patrols: region.global.rules.bool(SPAWN_PATROLS),
    };
    let mut spawner = region.patrol_spawner;
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        patrol::tick(&mut world, &mut spawner, facts);
        world.into_effects()
    };
    region.patrol_spawner = spawner;
    crate::interaction::send_effects(region, None, &effects);
}
