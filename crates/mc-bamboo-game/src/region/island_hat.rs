//! 帽子：主控执行命令时，「跟着命令走、不跟着地走」的那些状态在同一个维度的几个岛之间换手
//! （岛的实施计划 4.5.1）。
//!
//! 命令的动作要的是「一份 `Region`」：地上的东西（方块、容器、实体、计划刻……）加上全服的
//! 东西（全部玩家和他们的链路、发起人的岛的随机源和插件、全局快照、排着的全局改动）。全服的
//! 那些就是帽子。要在哪个岛上动手，就把帽子换到那个岛上：只对调几十个字段，和岛有多大无关，
//! 不用把两边的区块和实体搬到一起。随机源跟着帽子走，所以不管在哪个岛上动手，取的都是发起人
//! 的岛的随机数，和把全部岛拼成一个时一样。
//!
//! The hat: while the master runs a command, the state that follows the command rather than
//! the ground changes hands between islands of one dimension (island plan 4.5.1). A command's
//! action wants "one `Region`": what is on the ground (blocks, containers, entities, scheduled
//! ticks, ...) plus what is server-wide (every player with their links, the random sources and
//! plugins of the sender's island, the global snapshot, queued global changes). The latter is
//! the hat. To act on an island, move the hat there: a few dozen fields trade places whatever
//! the island's size, and no chunk or entity moves. The random sources travel with it, so
//! wherever the command acts it draws from the sender's island, as when every island is joined
//! into one.

use std::mem::swap;

use super::Region;
use crate::island::{BorrowBreak, broken};

impl Region {
    /// 和同一个维度的另一个岛对调帽子。逐个字段解构：以后给 `Region` 加字段而没决定它是不是
    /// 帽子，编译就不过。
    ///
    /// 两个岛的时钟不同时（混合驱动下丢过刻的岛），玩家身上按岛时钟记的绝对时刻按时钟差平移，
    /// 和借玩家时一样（`Region::take_players`）。区块观察者索引留在原岛，见
    /// [`super::island_split::LentViews`]。
    ///
    /// Trade hats with another island of the same dimension, field by field, so a new
    /// `Region` field without a decision does not compile. When the clocks differ (an island
    /// that dropped ticks under the hybrid drive) the absolute instants players carry are
    /// rebased, as when lending players. The chunk-observer index stays with its island.
    pub(crate) fn swap_hat(&mut self, other: &mut Self) {
        assert_eq!(self.dim, other.dim, "帽子只在同一个维度里换手");
        let delta = other.tick.game_time() - self.tick.game_time();
        self.rebase_hat(delta);
        other.rebase_hat(-delta);
        let Self {
            // 帽子。 / The hat.
            players,
            player_grid,
            links,
            pending_triggers,
            pending_totem_teleports,
            team_kill_victims,
            neutral_deaths,
            crafted_maps,
            pending_global_sounds,
            riding_global_effects,
            team_waypoints,
            remote_advancements,
            dimension_requests,
            dimension_departures,
            sound_effects,
            snowflakes,
            remote_poi_releases,
            menus,
            lecterns,
            random,
            loot_sequences,
            sound_seed_generator,
            entities,
            global,
            admin_changes,
            last_action_millis,
            peer_ips,
            sleep,
            plugins,
            // 地上的，和各岛自己的缓存、配置、计时。
            // The ground, and each island's own caches, settings and timers.
            hook_mask: _,
            extended_hooks: _,
            dim: _,
            facts: _,
            chunk_observers: _,
            entity_data_moves: _,
            chunks: _,
            poi: _,
            tick_levels: _,
            spawn_order: _,
            template_body: _,
            chunk_cache: _,
            block_changes: _,
            light_changes: _,
            block_ticks: _,
            containers: _,
            block_items: _,
            block_entities: _,
            cube_signals: _,
            block_events: _,
            game_event_listeners: _,
            redstone_cache: _,
            block_change_stamp: _,
            structure_spawn_index: _,
            due_functions: _,
            spawn_per_player_cap: _,
            max_entity_collisions: _,
            mob_throttle_distance: _,
            mob_sleep_distance: _,
            mob_wakeups_scale: _,
            mob_pathfinding_phase: _,
            mob_pathfinding_budget: _,
            mob_pathfinding_fail_cooldown: _,
            villager_lobotomize: _,
            villager_lobotomize_interval: _,
            villager_lobotomize_wait_trade_lock: _,
            villager_sleep_brain_interval: _,
            patrol_spawner: _,
            raids: _,
            mob_waypoints: _,
            entity_tracking: _,
            player_pairing: _,
            wither_boss_bars: _,
            dragon_fight: _,
            redstone: _,
            tick: _,
            view_distance: _,
            max_players: _,
            online_mode: _,
            enforce_secure_profile: _,
            service_keys: _,
            clock_millis: _,
            broadcast_console_to_ops: _,
            command_blocks: _,
            profiler: _,
            partitioning: _,
            dirty: _,
            phantom_spawner: _,
            wandering_trader_spawner: _,
            cat_spawner: _,
            spawn_plan_done: _,
            village_siege: _,
        } = self;
        swap(players, &mut other.players);
        swap(player_grid, &mut other.player_grid);
        swap(links, &mut other.links);
        swap(pending_triggers, &mut other.pending_triggers);
        swap(pending_totem_teleports, &mut other.pending_totem_teleports);
        swap(team_kill_victims, &mut other.team_kill_victims);
        swap(neutral_deaths, &mut other.neutral_deaths);
        swap(crafted_maps, &mut other.crafted_maps);
        swap(pending_global_sounds, &mut other.pending_global_sounds);
        swap(riding_global_effects, &mut other.riding_global_effects);
        swap(team_waypoints, &mut other.team_waypoints);
        swap(remote_advancements, &mut other.remote_advancements);
        swap(dimension_requests, &mut other.dimension_requests);
        swap(dimension_departures, &mut other.dimension_departures);
        swap(sound_effects, &mut other.sound_effects);
        swap(snowflakes, &mut other.snowflakes);
        swap(remote_poi_releases, &mut other.remote_poi_releases);
        swap(menus, &mut other.menus);
        lecterns.swap_players(&mut other.lecterns);
        if !broken(BorrowBreak::MissRandom) {
            swap(random, &mut other.random);
            swap(loot_sequences, &mut other.loot_sequences);
            swap(sound_seed_generator, &mut other.sound_seed_generator);
            let seeds = entities.entity_seed_source();
            entities.set_entity_seed_source(other.entities.entity_seed_source());
            other.entities.set_entity_seed_source(seeds);
        }
        if !broken(BorrowBreak::MissSnapshot) {
            swap(global, &mut other.global);
        }
        swap(admin_changes, &mut other.admin_changes);
        swap(last_action_millis, &mut other.last_action_millis);
        swap(peer_ips, &mut other.peer_ips);
        // 实体表上的钩子留在地上，由 `Seats::wear` 改接到家的桥。
        // The hooks on the entity table stay; `Seats::wear` reconnects them to home's bridge.
        swap(plugins, &mut other.plugins);
        // 睡觉人数是从玩家表数出来的。 / Sleep counts are read off the player table.
        sleep.mark_stale();
        other.sleep.mark_stale();
        // 实体离表时要不要记下它的分数，看眼前这份计分板。
        // Whether a leaving entity's scores are noted depends on the scoreboard at hand.
        entities.track_score_removals(global.scoreboard.tracks_removals());
        other
            .entities
            .track_score_removals(other.global.scoreboard.tracks_removals());
    }

    /// 帽子里按岛时钟记的绝对时刻平移 `delta`（和 [`Region::rebase_clock`] 的那几类一样）。
    ///
    /// Shift the hat's absolute instants on the island clock by `delta` (the same classes as
    /// in [`Region::rebase_clock`]).
    fn rebase_hat(&mut self, delta: i64) {
        if delta == 0 {
            return;
        }
        self.lecterns.rebase(delta);
        for player in self.players.values_mut() {
            player.teleport.sent_at = player.teleport.sent_at.rebased(delta);
            player.motion.rebase_piston(delta);
        }
    }
}
