//! 岛的一刻里的两个村庄自定义刷怪器：官方 `CatSpawner` 和 `VillageSiege`。
//!
//! 官方把它们登记在主世界的 `customSpawners` 里，排在 `PatrolSpawner` 之后、
//! `WanderingTraderSpawner` 之前；`tickCustomSpawners` 只在 `SPAWN_MOBS` 打开时调，
//! `spawnEnemies` 是 `SPAWN_MOBS && SPAWN_MONSTERS`。两个都不存档。
//!
//! The island tick's two village custom spawners: vanilla `CatSpawner` and
//! `VillageSiege`. Vanilla registers them in the overworld's `customSpawners` after
//! `PatrolSpawner` and before `WanderingTraderSpawner`; `tickCustomSpawners` only runs
//! with `SPAWN_MOBS` on, and `spawnEnemies` is `SPAWN_MOBS && SPAWN_MONSTERS`. Neither is
//! saved.

use mc_bamboo_blocks::{
    World,
    entity::mob::{
        phantom_spawner::PhantomSpawner,
        village_spawners::{CatSpawner, SiegePlayer, VillageSiege},
    },
};
use mc_bamboo_data::dimension::DimId;
use mc_bamboo_protocol::packet::play::GameMode;

use crate::{PlayerId, island::Islands, region::Region};

/// 多岛时主世界的一次调度。 / One overworld decision for all islands.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) phantom: bool,
    cat: Option<PlayerId>,
    siege: Option<PlayerId>,
    roll: Option<bool>,
}

pub(crate) struct Schedule {
    random: mc_bamboo_blocks::random::LegacyRandom,
    cats: CatSpawner,
    phantoms: PhantomSpawner,
    looking_for_village: bool,
    pub(crate) plan: Plan,
}

impl Schedule {
    pub(crate) fn new(seed: i64) -> Self {
        Self {
            random: mc_bamboo_blocks::random::LegacyRandom::new(seed),
            cats: CatSpawner::default(),
            phantoms: PhantomSpawner::default(),
            looking_for_village: false,
            plan: Plan::default(),
        }
    }

    pub(crate) fn advance(
        &mut self,
        islands: &Islands,
        rules: mc_bamboo_blocks::BlockGameRules,
        clock: i64,
        bright: bool,
    ) {
        self.plan = Plan::default();
        if !rules.spawn_mobs {
            return;
        }
        self.plan.phantom = self
            .phantoms
            .advance(&self.random, crate::phantom_spawn::spawner_rules(rules));
        if self.cats.advance() {
            // 按玩家编号排，拆合岛不会改变同一抽签对应的玩家。
            // Sort by player id so a split or merge cannot change the outcome of a draw.
            let mut alive: Vec<_> = islands
                .parked()
                .filter(|island| has_custom_spawners(&island.region))
                .flat_map(|island| island.region.players.values())
                .filter(|p| !p.health.is_dead_or_dying())
                .map(|p| p.id)
                .collect();
            if !alive.is_empty() {
                alive.sort_unstable();
                self.plan.cat = Some(alive[self.random.next_int(alive.len() as i32) as usize]);
            }
        }
        if bright || !rules.spawn_monsters {
            self.looking_for_village = false;
            return;
        }
        self.plan.roll = VillageSiege::roll("minecraft:overworld", clock, &self.random);
        if let Some(tonight) = self.plan.roll {
            self.looking_for_village = tonight;
        }
        if !self.looking_for_village || !islands.all_parked_in(DimId::Overworld) {
            return;
        }
        // 岛全部交回后才重试，避免上一份请求尚未执行就选中第二座村庄。
        // Wait for the last attempt to return before choosing another village.
        let mut first = None;
        for island in islands.parked() {
            let region = &island.region;
            if !has_custom_spawners(region) {
                continue;
            }
            if region.village_siege.has_setup_siege {
                self.looking_for_village = false;
                return;
            }
            for (&id, player) in &region.players {
                if first.is_some_and(|best| id >= best) {
                    break;
                }
                let pos = mc_bamboo_core::BlockPos::containing(player.position());
                if player.game_mode != GameMode::Spectator
                    && region.poi.is_close_to_village(pos, 1)
                    && !mc_bamboo_blocks::entity::mob::village_spawners::without_sieges(
                        crate::biome_lookup::LevelBiomes::new(
                            &region.chunks,
                            &region.global.world_gen,
                        )
                        .biome(pos) as i32,
                    )
                {
                    first = Some(id);
                    break;
                }
            }
        }
        self.plan.siege = first;
    }
}

/// 这个岛的维度有没有自定义刷怪器：官方 `MinecraftServer.createLevels` 只给主世界登记
/// 幻翼、巡逻队、刷猫、围城、流浪商人五个，下界和末地是空表。
///
/// Whether this island's dimension has custom spawners: vanilla
/// `MinecraftServer.createLevels` registers phantoms, patrols, cats, the siege and the
/// wandering trader for the overworld only; the Nether and the End get an empty list.
pub(crate) fn has_custom_spawners(region: &Region) -> bool {
    region.facts.dim == DimId::Overworld
}

/// 先跑 `CatSpawner`，再跑 `VillageSiege`。
///
/// Run `CatSpawner`, then `VillageSiege`.
pub(crate) fn tick(region: &mut Region) {
    let rules = region.global.block_rules;
    if !has_custom_spawners(region) || !rules.spawn_mobs {
        return;
    }
    let spawn_enemies = rules.spawn_mobs && rules.spawn_monsters;
    let cat = match region.global.spawn_plan {
        Some(plan) => plan
            .cat
            .and_then(|id| region.players.get(&id))
            .filter(|p| !p.health.is_dead_or_dying())
            .map(|p| p.position()),
        None if region.cat_spawner.advance() => {
            let alive = || {
                region
                    .players
                    .values()
                    .filter(|p| !p.health.is_dead_or_dying())
            };
            let count = alive().count();
            if count == 0 {
                None
            } else {
                alive()
                    .nth(region.random.source().next_int(count as i32) as usize)
                    .map(|p| p.position())
            }
        }
        None => None,
    };
    let plan = region.global.spawn_plan;
    let selected = plan
        .and_then(|plan| plan.siege)
        .and_then(|id| region.players.get(&id));
    let players = if plan.is_some() {
        selected
            .into_iter()
            .map(|p| SiegePlayer {
                position: p.position(),
                spectator: p.game_mode == GameMode::Spectator,
            })
            .collect::<Vec<_>>()
    } else {
        region
            .players
            .values()
            .map(|p| SiegePlayer {
                position: p.position(),
                spectator: p.game_mode == GameMode::Spectator,
            })
            .collect()
    };
    let mut siege: VillageSiege = region.village_siege;
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        if let Some(player) = cat {
            CatSpawner::try_spawn(&mut world, player);
        }
        if let Some(plan) = plan {
            let roll = if siege.has_setup_siege {
                plan.roll
            } else {
                Some(!players.is_empty())
            };
            siege.tick_after_roll(&mut world, &players, spawn_enemies, roll);
        } else {
            siege.tick(&mut world, &players, spawn_enemies);
        }
        world.into_effects()
    };
    region.village_siege = siege;
    crate::interaction::send_effects(region, None, &effects);
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::dimension::{DimId, DimensionFacts};

    use crate::{global_port::GlobalPort, region::Region};

    /// 五个自定义刷怪器各跑一刻；返回它们跑完后的计时状态。
    fn run_all(region: &mut Region) -> (i32, i32, i32, i32) {
        crate::phantom_spawn::tick(region);
        crate::patrol_spawn::tick(region);
        super::tick(region);
        let mut effects = Vec::new();
        let mut port = GlobalPort::Queued(&mut effects);
        crate::wandering_trader_spawn::tick(region, &mut port);
        (
            region.phantom_spawner.next_tick,
            region.patrol_spawner.next_tick,
            region.cat_spawner.next_tick,
            region.wandering_trader_spawner.tick_delay,
        )
    }

    fn island(id: u32) -> Box<crate::island::Island> {
        Box::new(crate::island::Island::new(
            id,
            Region::new(2, 20, false),
            Default::default(),
        ))
    }

    #[test]
    fn village_siege_rolls_once_and_finds_one_village_across_islands() {
        use super::{Islands, PlayerId, Schedule};
        use crate::player::Player;
        use mc_bamboo_core::{BlockPos, Vec3};
        use mc_bamboo_protocol::packet::play::GameMode;
        let mut islands = Islands::new(island(0));
        islands.insert(island(1));
        let mut schedule = Schedule::new(0);
        schedule.cats.next_tick = 200;
        schedule.phantoms.next_tick = 200;
        let rules = mc_bamboo_blocks::BlockGameRules::vanilla();
        schedule.advance(&islands, rules, 18000, false);
        assert_eq!(schedule.plan.roll, Some(true));
        assert_eq!(schedule.plan.siege, None);
        let random = mc_bamboo_blocks::random::LegacyRandom::new(0);
        assert_eq!(random.next_int(10), 0);
        assert_eq!(random.seed(), schedule.random.seed());
        for (id, owner) in [(1, 1), (2, 0)] {
            let r = &mut islands.get_mut(owner).unwrap().region;
            let pos = BlockPos::new(512 * owner as i32, 64, 0);
            r.poi
                .add(pos, mc_bamboo_data::poi::poi_type_id("meeting").unwrap());
            assert_eq!(r.poi.take(|_| true, |_, _| true, pos, 8), Some(pos));
            r.insert_player(Player::new(
                PlayerId(id),
                uuid::Uuid::from_u128(id as u128),
                format!("Villager{id}"),
                GameMode::Survival,
                Default::default(),
                Vec3::new(f64::from(pos.x) + 0.5, 64.0, 0.5),
            ));
        }
        schedule.advance(&islands, rules, 18001, false);
        assert_eq!(schedule.plan.siege, Some(PlayerId(1)));
        for island in islands.parked_mut() {
            let r = &mut island.region;
            r.global.spawn_plan = Some(schedule.plan);
            r.global.sky_darken = 11;
            super::tick(r);
            assert_eq!(r.village_siege.has_setup_siege, island.id == 1);
        }
        schedule.advance(&islands, rules, 18002, false);
        assert_eq!(schedule.plan.siege, None);
        assert!(!schedule.looking_for_village);
    }

    #[test]
    fn village_siege_moves_with_its_spawn_chunk_and_merges_back() {
        use mc_bamboo_blocks::entity::mob::village_spawners::{SiegeState, VillageSiege};
        use mc_bamboo_core::BlockPos;
        let mut home = Region::new(2, 20, false);
        home.chunks = mc_bamboo_world::store::ChunkStore::loaded();
        let siege = VillageSiege {
            has_setup_siege: true,
            state: SiegeState::Tonight,
            zombies_to_spawn: 13,
            next_spawn_time: 2,
            spawn: BlockPos::new(512, 64, 0),
        };
        home.village_siege = siege;
        let chunk = siege.spawn.chunk();
        home.chunks.load(
            chunk,
            Box::new(mc_bamboo_world::column::ChunkColumn::from_template()),
        );
        let random = home.derive_island_random(0, crate::island_partition::SectionPos::new(1, 0));
        let moved = home
            .split_off_island(&[chunk].into(), &Default::default(), random)
            .unwrap();
        assert_eq!(home.village_siege, VillageSiege::default());
        assert_eq!(moved.village_siege, siege);
        home.absorb_island(moved, 0);
        assert_eq!(home.village_siege, siege);
    }

    #[test]
    fn custom_spawn_clocks_survive_moving_players_between_islands() {
        use super::{Islands, PlayerId, Schedule};
        use crate::{global::Global, player::Player};
        use mc_bamboo_protocol::packet::play::GameMode;
        let mut islands = Islands::new(island(0));
        islands.insert(island(1));
        for (id, owner) in [(1, 1), (2, 0)] {
            islands
                .get_mut(owner)
                .unwrap()
                .region
                .insert_player(Player::new(
                    PlayerId(id),
                    uuid::Uuid::from_u128(id as u128),
                    format!("Viewer{id}"),
                    GameMode::Survival,
                    Default::default(),
                    Default::default(),
                ));
        }
        let mut global = Global::default();
        global.spawners = Some(Schedule::new(39));
        let random = mc_bamboo_blocks::random::LegacyRandom::new(39);
        let mut phantom = 0;
        let mut cat = 0;
        for tick in 0..6001 {
            if tick == 1111 || tick == 3535 {
                let (from, to) = if tick == 1111 { (1, 0) } else { (0, 1) };
                let player = islands
                    .get_mut(from)
                    .unwrap()
                    .region
                    .remove_player(PlayerId(1))
                    .unwrap();
                islands.get_mut(to).unwrap().region.insert_player(player);
            }
            let mut rules = mc_bamboo_blocks::BlockGameRules::vanilla();
            rules.spawn_mobs = !(2000..2020).contains(&tick);
            rules.spawn_phantoms = !(100..400).contains(&tick);
            let mut due = false;
            let mut chosen = None;
            if rules.spawn_mobs {
                if rules.spawn_phantoms {
                    phantom -= 1;
                    if phantom <= 0 {
                        phantom += (60 + random.next_int(60)) * 20;
                        due = true;
                    }
                }
                cat -= 1;
                if cat <= 0 {
                    cat = 1200;
                    chosen = Some(PlayerId(1 + random.next_int(2)));
                }
            }
            let schedule = global.spawners.as_mut().unwrap();
            schedule.advance(&islands, rules, tick, true);
            assert_eq!(
                (schedule.cats.next_tick, schedule.phantoms.next_tick),
                (cat, phantom)
            );
            if chosen.is_some() || due || tick % 100 == 0 {
                let mut selected = Vec::new();
                for island in islands.parked_mut() {
                    let r = &mut island.region;
                    global.publish(r);
                    let plan = r.global.spawn_plan.unwrap();
                    assert_eq!(plan.phantom, due);
                    if let Some(id) = plan.cat
                        && r.players.contains_key(&id)
                    {
                        selected.push(id);
                    }
                    crate::phantom_spawn::tick(r);
                    super::tick(r);
                    assert_eq!(
                        (r.cat_spawner.next_tick, r.phantom_spawner.next_tick),
                        (0, 0)
                    );
                }
                assert_eq!(selected.as_slice(), chosen.as_slice());
            }
        }
    }

    #[test]
    fn only_the_overworld_runs_custom_spawners() {
        let mut overworld = Region::new(10, 20, false);
        let before = (
            overworld.phantom_spawner.next_tick,
            overworld.patrol_spawner.next_tick,
            overworld.cat_spawner.next_tick,
            overworld.wandering_trader_spawner.tick_delay,
        );
        assert_ne!(run_all(&mut overworld), before);
        for dim in [DimId::Nether, DimId::End] {
            let mut region = Region::new(10, 20, false);
            region.facts = DimensionFacts::of(dim);
            assert_eq!(run_all(&mut region), before, "{dim:?}");
        }
    }
}
