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
        patrol::{PatrolFacts, PatrolSpawner},
        phantom_spawner::PhantomSpawner,
        village_spawners::{CatSpawner, SiegePlayer, VillageSiege},
        wandering_trader_spawner::{
            MIN_SPAWN_CHANCE, TICK_DELAY, WanderingTraderData, WanderingTraderSpawner,
        },
    },
};
use mc_bamboo_data::dimension::DimId;
use mc_bamboo_protocol::packet::play::GameMode;

use crate::{PlayerId, island::Islands, region::Region};

/// 多岛时主世界的一次调度。 / One overworld decision for all islands.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Plan {
    /// 主控的第几次调度。岛追赶欠下的刻时会再收到同一份，按它只做一次。
    ///
    /// Which decision of the master this is. An island catching up on owed ticks receives the
    /// same one again and carries it out once, by this number.
    serial: u64,
    pub(crate) phantom: bool,
    /// 在谁附近刷一队巡逻队。 / Whom to spawn a patrol near.
    pub(crate) patrol: Option<PlayerId>,
    /// 在谁附近刷流浪商人。 / Whom to spawn a wandering trader near.
    pub(crate) trader: Option<PlayerId>,
    cat: Option<PlayerId>,
    siege: Option<PlayerId>,
    roll: Option<bool>,
}

pub(crate) struct Schedule {
    random: mc_bamboo_blocks::random::LegacyRandom,
    cats: CatSpawner,
    phantoms: PhantomSpawner,
    patrols: PatrolSpawner,
    /// 存档的两个字段每次从主控的 `WanderingTraderData` 借来。
    ///
    /// Its two saved fields are borrowed from the master's `WanderingTraderData` each time.
    traders: WanderingTraderSpawner,
    /// 选中的玩家，等他的岛停放了再放进计划；主控只派停放着的岛。
    ///
    /// The picked players, held until their islands are parked, since only parked islands
    /// are handed the plan.
    patrol_near: Option<PlayerId>,
    trader_near: Option<PlayerId>,
    looking_for_village: bool,
    pub(crate) plan: Plan,
}

impl Schedule {
    pub(crate) fn new(seed: i64) -> Self {
        Self {
            random: mc_bamboo_blocks::random::LegacyRandom::new(seed),
            cats: CatSpawner::default(),
            phantoms: PhantomSpawner::default(),
            patrols: PatrolSpawner::default(),
            traders: WanderingTraderSpawner::with_random_seed(
                WanderingTraderData::default(),
                TICK_DELAY,
                !seed,
            ),
            patrol_near: None,
            trader_near: None,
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
        switches: Switches,
        trader: &mut WanderingTraderData,
    ) {
        self.plan = Plan {
            serial: self.plan.serial + 1,
            ..Plan::default()
        };
        if !rules.spawn_mobs {
            return;
        }
        self.plan.phantom = self
            .phantoms
            .advance(&self.random, crate::phantom_spawn::spawner_rules(rules));
        self.pick_travellers(islands, rules, bright, switches, trader);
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

/// 主控上的两个游戏规则：`SPAWN_PATROLS` 和 `SPAWN_WANDERING_TRADERS`。
///
/// Two game rules on the master: `SPAWN_PATROLS` and `SPAWN_WANDERING_TRADERS`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Switches {
    pub(crate) patrols: bool,
    pub(crate) traders: bool,
}

impl Schedule {
    /// `PatrolSpawner` 和 `WanderingTraderSpawner` 选玩家为止的部分：每个维度一份计时，到点
    /// 从主世界的全部玩家里抽一名。
    ///
    /// `PatrolSpawner` and `WanderingTraderSpawner` up to picking a player: one timer for the
    /// dimension, and one player drawn from everybody in the overworld.
    fn pick_travellers(
        &mut self,
        islands: &Islands,
        rules: mc_bamboo_blocks::BlockGameRules,
        bright: bool,
        switches: Switches,
        trader: &mut WanderingTraderData,
    ) {
        let facts = PatrolFacts {
            spawn_enemies: rules.spawn_monsters,
            spawn_patrols: switches.patrols,
        };
        if self.patrols.advance(&self.random, facts, || bright) {
            self.patrol_near = self.draw(&islands.players_in(DimId::Overworld, |_| true));
        }
        self.traders.data = *trader;
        if self.traders.advance(switches.traders) {
            let players =
                islands.players_in(DimId::Overworld, |player| !player.health.is_dead_or_dying());
            if players.is_empty() {
                // `spawn` 没有玩家时返回真，概率重置。
                // `spawn` returns true with nobody around, which resets the chance.
                self.traders.data.spawn_chance = MIN_SPAWN_CHANCE;
            } else {
                let picked = self.draw(&players);
                self.trader_near = picked.filter(|_| self.traders.one_in_ten());
            }
        }
        *trader = self.traders.data;
        self.plan.patrol = arrived(islands, &mut self.patrol_near);
        self.plan.trader = arrived(islands, &mut self.trader_near);
    }

    fn draw(&self, players: &[PlayerId]) -> Option<PlayerId> {
        (!players.is_empty()).then(|| players[self.random.next_int(players.len() as i32) as usize])
    }
}

/// 选中的玩家所在的岛停放着就交出来；岛不在就留着下次再看，人走了就作罢。
///
/// Hand over the picked player once the island they are on is parked; keep them while it is
/// away and drop them if they have left.
fn arrived(islands: &Islands, near: &mut Option<PlayerId>) -> Option<PlayerId> {
    let id = (*near)?;
    let owner = islands
        .island_of_player(id)
        .filter(|&owner| crate::island::dim_of(owner) == DimId::Overworld);
    if owner.is_some_and(|owner| !islands.is_parked(owner)) {
        return None;
    }
    *near = None;
    owner.map(|_| id)
}

/// 岛开始跑自定义刷怪器：主控的这一份计划做过了就换成空的。
///
/// The island is about to run the custom spawners: a plan it has already carried out is
/// replaced with an empty one.
pub(crate) fn begin(region: &mut Region) {
    if let Some(plan) = &mut region.global.spawn_plan {
        if plan.serial <= region.spawn_plan_done {
            *plan = Plan::default();
        } else {
            region.spawn_plan_done = plan.serial;
        }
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

    /// 不跑巡逻队和流浪商人的一刻。 / A tick without patrols and wandering traders.
    fn advance(
        schedule: &mut super::Schedule,
        islands: &super::Islands,
        rules: mc_bamboo_blocks::BlockGameRules,
        clock: i64,
        bright: bool,
    ) {
        let off = super::Switches {
            patrols: false,
            traders: false,
        };
        schedule.advance(islands, rules, clock, bright, off, &mut Default::default());
    }

    fn viewer(id: u32, x: f64) -> crate::player::Player {
        crate::player::Player::new(
            super::PlayerId(id as i32),
            uuid::Uuid::from_u128(u128::from(id)),
            format!("Viewer{id}"),
            super::GameMode::Survival,
            Default::default(),
            mc_bamboo_core::Vec3::new(x, 64.0, 0.0),
        )
    }

    /// `count` 个岛、每岛一名玩家，跑 `ticks` 刻；返回每次选中的刻、是巡逻队还是商人，以及
    /// 最后的存档计时。岛上自己的计时一刻都不能动。
    ///
    /// `count` islands with a player each for `ticks` ticks: the tick of every pick, whether
    /// it was a patrol or a trader, and the saved timer at the end. The islands' own timers
    /// must not move at all.
    fn picks(
        count: u32,
        ticks: i64,
    ) -> (
        Vec<(i64, bool)>,
        mc_bamboo_blocks::entity::mob::wandering_trader_spawner::WanderingTraderData,
    ) {
        let mut islands = super::Islands::new(island(0));
        for id in 1..count {
            islands.insert(island(id));
        }
        for island in islands.parked_mut() {
            let id = island.id;
            island
                .region
                .insert_player(viewer(id + 1, f64::from(id) * 512.0));
        }
        let mut global = crate::global::Global::default();
        global.spawners = Some(super::Schedule::new(39));
        let on = super::Switches {
            patrols: true,
            traders: true,
        };
        let mut rules = mc_bamboo_blocks::BlockGameRules::vanilla();
        rules.spawn_phantoms = false;
        let mut picks = Vec::new();
        for tick in 0..ticks {
            let schedule = global.spawners.as_mut().unwrap();
            let trader = &mut global.wandering_trader_data;
            schedule.advance(&islands, rules, tick, true, on, trader);
            let plan = schedule.plan;
            for (picked, patrol) in [(plan.patrol, true), (plan.trader, false)] {
                if let Some(id) = picked {
                    assert!((1..=count as i32).contains(&id.0));
                    picks.push((tick, patrol));
                }
            }
            if tick % 3000 == 0 || plan.patrol.is_some() || plan.trader.is_some() {
                for island in islands.parked_mut() {
                    let region = &mut island.region;
                    global.publish(region);
                    let trader = region.wandering_trader_spawner.tick_delay;
                    let mut effects = Vec::new();
                    crate::patrol_spawn::tick(region);
                    crate::wandering_trader_spawn::tick(
                        region,
                        &mut GlobalPort::Queued(&mut effects),
                    );
                    assert_eq!(region.patrol_spawner.next_tick, 0);
                    assert_eq!(region.wandering_trader_spawner.tick_delay, trader);
                }
            }
        }
        (picks, global.wandering_trader_data)
    }

    #[test]
    fn patrols_and_traders_come_as_often_with_many_islands_as_with_one() {
        let ticks = 2_400_000;
        let (one, saved) = picks(1, ticks);
        let patrols = one.iter().filter(|pick| pick.1).count();
        let traders = one.len() - patrols;
        // 每 12000–13199 刻抽一次五分之一；商人每 24000 刻抽一次，涨到 75% 后再乘十分之一。
        // One in five every 12000–13199 ticks; a trader every 24000 ticks at up to 75%, one
        // in ten of those.
        assert!((20..=60).contains(&patrols), "{patrols}");
        assert!((1..=20).contains(&traders), "{traders}");
        let (many, saved_with_many) = picks(12, ticks);
        let patrols_with_many = many.iter().filter(|pick| pick.1).count();
        assert!(
            (20..=60).contains(&patrols_with_many),
            "{patrols_with_many}"
        );
        assert!((many.len() - patrols_with_many) <= 20);
        assert_eq!(saved.spawn_delay, saved_with_many.spawn_delay);
    }

    #[test]
    fn a_picked_player_waits_for_their_island_and_a_plan_runs_once() {
        use super::{Islands, Plan, PlayerId, Schedule, Switches};
        let mut islands = Islands::new(island(0));
        let mut far = island(1);
        far.region.insert_player(viewer(7, 0.0));
        islands.insert(far);
        let rules = mc_bamboo_blocks::BlockGameRules::vanilla();
        let on = Switches {
            patrols: true,
            traders: true,
        };
        let mut trader = Default::default();
        let mut schedule = Schedule::new(5);
        let away = islands.slot_mut(1).unwrap().take(1);
        schedule.patrol_near = Some(PlayerId(7));
        schedule.trader_near = Some(PlayerId(7));
        schedule.advance(&islands, rules, 0, true, on, &mut trader);
        assert_eq!((schedule.plan.patrol, schedule.plan.trader), (None, None));
        islands.slot_mut(1).unwrap().put(away);
        schedule.advance(&islands, rules, 1, true, on, &mut trader);
        let picked = Some(PlayerId(7));
        assert_eq!(
            (schedule.plan.patrol, schedule.plan.trader),
            (picked, picked)
        );
        // 岛追赶欠下的刻时会再收到同一份计划，第二次不做。
        // An island catching up receives the same plan again and does nothing the second time.
        let region = &mut islands.get_mut(1).unwrap().region;
        for expected in [picked, None] {
            region.global.spawn_plan = Some(schedule.plan);
            super::begin(region);
            assert_eq!(region.global.spawn_plan.unwrap().patrol, expected);
        }
        assert_eq!(region.global.spawn_plan, Some(Plan::default()));
        // 人走了就作罢。 / Dropped once they have left.
        region.remove_player(PlayerId(7));
        schedule.patrol_near = picked;
        schedule.advance(&islands, rules, 2, true, on, &mut trader);
        assert_eq!((schedule.plan.patrol, schedule.patrol_near), (None, None));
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
        advance(&mut schedule, &islands, rules, 18000, false);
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
        advance(&mut schedule, &islands, rules, 18001, false);
        assert_eq!(schedule.plan.siege, Some(PlayerId(1)));
        for island in islands.parked_mut() {
            let r = &mut island.region;
            r.global.spawn_plan = Some(schedule.plan);
            r.global.sky_darken = 11;
            super::tick(r);
            assert_eq!(r.village_siege.has_setup_siege, island.id == 1);
        }
        advance(&mut schedule, &islands, rules, 18002, false);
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
            advance(schedule, &islands, rules, tick, true);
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
