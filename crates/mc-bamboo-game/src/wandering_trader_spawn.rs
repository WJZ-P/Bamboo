//! 岛的一刻里的流浪商人刷新器（官方 `ServerLevel.tickCustomSpawners`）。
//!
//! 官方把 `WanderingTraderSpawner` 登记在主世界的 `customSpawners` 里，排在
//! `CatSpawner` / `VillageSiege`（见 [`crate::village_spawn`]）之后，位置在随机刻之后、
//! 方块事件和实体之前。
//! `SPAWN_WANDERING_TRADERS` 由方块层再查一次；每 1200 刻改一次的存档计时
//! 通过 [`GlobalPort`](crate::global_port::GlobalPort) 交给主控，写进
//! `data/minecraft/wandering_trader.dat`。
//!
//! The island tick for the vanilla `WanderingTraderSpawner` (part of
//! `ServerLevel.tickCustomSpawners`). Vanilla registers it after the cat and
//! village-siege spawners (see [`crate::village_spawn`]), after random ticks and
//! before block events and entities. The saved
//! timer, changed every 1200 ticks, goes through `GlobalPort` to the master
//! for `data/minecraft/wandering_trader.dat`.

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
    let enabled = region.global.rules.bool(SPAWN_WANDERING_TRADERS);
    let state = region.wandering_trader_spawner;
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
