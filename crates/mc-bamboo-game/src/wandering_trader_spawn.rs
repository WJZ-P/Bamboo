//! 岛的一刻里的流浪商人刷新器（官方 `ServerLevel.tickCustomSpawners`）。
//!
//! 官方把 `WanderingTraderSpawner` 登记在主世界的 `customSpawners` 里，排在
//! `CatSpawner` / `VillageSiege`（见 [`crate::village_spawn`]）之后，位置在随机刻之后、
//! 方块事件和实体之前。
//! 单岛时计时在岛上，每 1200 刻改一次的存档计时通过
//! [`GlobalPort`](crate::global_port::GlobalPort) 交给主控，写进
//! `data/minecraft/wandering_trader.dat`；多岛时计时在主控的
//! [`Schedule`](crate::village_spawn::Schedule) 上，岛只负责落点和生成。
//!
//! The island tick for the vanilla `WanderingTraderSpawner` (part of
//! `ServerLevel.tickCustomSpawners`). Vanilla registers it after the cat and
//! village-siege spawners (see [`crate::village_spawn`]), after random ticks and
//! before block events and entities. With one island the timer lives on it and the
//! saved part, changed every 1200 ticks, goes through `GlobalPort` to the master
//! for `data/minecraft/wandering_trader.dat`; with several it lives on the master's
//! [`Schedule`](crate::village_spawn::Schedule) and an island only finds the spot
//! and spawns.

use mc_bamboo_blocks::{
    World,
    entity::mob::wandering_trader_spawner::{
        TICK_DELAY, WanderingTraderData, WanderingTraderSpawner,
    },
};
use mc_bamboo_core::Vec3;
use mc_bamboo_data::gamerules::SPAWN_WANDERING_TRADERS;

use crate::{
    global_port::{GlobalEffect, GlobalPort},
    region::Region,
};

fn living_players(region: &Region) -> Vec<Vec3> {
    let mut players: Vec<_> = region
        .players
        .values()
        .filter(|p| !p.health.is_dead_or_dying())
        .map(|p| (p.join_order, p.position()))
        .collect();
    players.sort_unstable_by_key(|&(order, _)| order);
    players.into_iter().map(|(_, pos)| pos).collect()
}

/// 跑一遍流浪商人刷新器，把改过的存档计时和生成副作用发布出去。
///
/// Run the wandering-trader spawner once and publish the saved timer and effects.
pub(crate) fn tick(region: &mut Region, port: &mut GlobalPort<'_>) {
    // 官方只给主世界登记自定义刷怪器。
    // Vanilla registers custom spawners for the overworld only.
    if !crate::village_spawn::has_custom_spawners(region) {
        return;
    }
    let state = region.wandering_trader_spawner;
    if let Some(plan) = region.global.spawn_plan {
        // 多岛时倒数和概率都在主控上，这里只在选中的玩家身边找落点。
        // With several islands the countdown and the chance are on the master; this only
        // looks for a spot near the picked player.
        let Some(position) = plan
            .trader
            .and_then(|id| region.players.get(&id))
            .filter(|player| !player.health.is_dead_or_dying())
            .map(|player| player.position())
        else {
            return;
        };
        let mut spawner = WanderingTraderSpawner {
            random: mc_bamboo_blocks::random::LegacyRandom::from_raw_seed(state.random_seed),
            ..Default::default()
        };
        let (spawned, effects) = {
            let (mut level, ticks) = region.block_level();
            let mut world = World::new(&mut level, ticks);
            let spawned = spawner.spawn_near(&mut world, position);
            (spawned, world.into_effects())
        };
        region.wandering_trader_spawner.random_seed = spawner.random.seed();
        if spawned {
            port.submit(region, GlobalEffect::WanderingTraderSpawned);
        }
        crate::interaction::send_effects(region, None, &effects);
        return;
    }
    // 官方只有在 `SPAWN_MOBS` 为真时才调 `tickCustomSpawners`。
    // Vanilla calls `tickCustomSpawners` only with `SPAWN_MOBS` on.
    let enabled =
        region.global.block_rules.spawn_mobs && region.global.rules.bool(SPAWN_WANDERING_TRADERS);
    // 只有尝试生成的那一刻才需要按进服顺序准备存活玩家。
    // Only a spawn attempt needs living players in level insertion order.
    let players = if enabled
        && state.tick_delay <= 1
        && region.global.wandering_trader_data.spawn_delay <= TICK_DELAY
    {
        living_players(region)
    } else {
        Vec::new()
    };
    let mut spawner = WanderingTraderSpawner::with_random_seed(
        region.global.wandering_trader_data,
        state.tick_delay,
        state.random_seed,
    );
    // `Region` 存的是 LCG 的内部种子（`LegacyRandom::seed()`），不是 `setSeed`
    // 的输入种子；恢复内部状态后取数序列才接着上一刻。
    spawner.random = mc_bamboo_blocks::random::LegacyRandom::from_raw_seed(state.random_seed);
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        spawner.tick(&mut world, &players, enabled);
        world.into_effects()
    };
    region.wandering_trader_spawner.tick_delay = spawner.tick_delay;
    region.wandering_trader_spawner.random_seed = spawner.random.seed();
    let data: WanderingTraderData = spawner.data;
    if data != region.global.wandering_trader_data {
        region.global.wandering_trader_data = data;
        port.submit(region, GlobalEffect::WanderingTraderData(data));
    }
    crate::interaction::send_effects(region, None, &effects);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{inbound::PlayerId, player::Player};
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use uuid::Uuid;

    #[test]
    fn no_trader_countdown_while_mob_spawning_is_off() {
        let mut region = Region::new(10, 20, false);
        for (spawn_mobs, moved) in [(false, 0), (true, 1)] {
            region.global.block_rules.spawn_mobs = spawn_mobs;
            let before = region.wandering_trader_spawner.tick_delay;
            let mut effects = Vec::new();
            tick(&mut region, &mut GlobalPort::Queued(&mut effects));
            assert_eq!(before - region.wandering_trader_spawner.tick_delay, moved);
        }
    }

    #[test]
    fn trader_samples_players_in_join_order_including_spectators() {
        let mut region = Region::new(10, 20, false);
        for id in [9, 2] {
            region.insert_player(Player::new(
                PlayerId(id),
                Uuid::from_u64_pair(0, id as u64),
                format!("P{id}"),
                if id == 9 {
                    GameMode::Spectator
                } else {
                    GameMode::Survival
                },
                ClientInformation::default(),
                Vec3::new(f64::from(id), 64.0, 0.0),
            ));
        }
        assert_eq!(
            living_players(&region),
            [Vec3::new(9.0, 64.0, 0.0), Vec3::new(2.0, 64.0, 0.0)]
        );
    }
}
