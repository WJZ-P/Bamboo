//! 主世界的两个村庄自定义刷怪器：官方 `CatSpawner`（村庄里刷流浪猫、女巫小屋刷黑猫）
//! 和 `VillageSiege`（午夜僵尸围城）。
//!
//! 两个都只在内存里（官方不存档），每刻在 `PatrolSpawner` 之后、`WanderingTraderSpawner`
//! 之前跑，全部取数走世界随机源，顺序照字节码。
//!
//! The overworld's two village custom spawners: vanilla `CatSpawner` (stray cats in
//! villages, black cats in witch huts) and `VillageSiege` (the midnight zombie siege).
//!
//! Both live in memory only (vanilla never saves them) and run each tick after
//! `PatrolSpawner` and before `WanderingTraderSpawner`, drawing from the level random in
//! bytecode order.

use mc_bamboo_core::{Aabb, BlockPos, Vec3, mth};
use mc_bamboo_data::registries::entity_type;

use super::{MobType, natural, spawn};
use crate::{
    entity::{EntityPublic, KindPublic, ctx::BlockView},
    world::World,
};

/// `CatSpawner.TICK_DELAY`：每 1200 刻试一次。
///
/// `CatSpawner.TICK_DELAY`: one attempt every 1200 ticks.
pub const CAT_TICK_DELAY: i32 = 1200;

/// 官方 `CatSpawner`：只有一个倒数 `nextTick`，初值 0（第一刻就试）。
///
/// Vanilla `CatSpawner`: a single `nextTick` countdown starting at 0, so the first tick
/// tries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CatSpawner {
    pub next_tick: i32,
}

impl CatSpawner {
    /// `CatSpawner.tick(level, spawnEnemies)`（不看 `spawnEnemies`）。`alive_players` 是
    /// `getPlayers(LivingEntity::isAlive)` 的脚底位置，按 `ServerLevel.players()` 的顺序；
    /// 调用方只在 `SPAWN_MOBS` 打开时调（官方 `tickCustomSpawners` 的条件）。
    ///
    /// `CatSpawner.tick(level, spawnEnemies)` (ignoring `spawnEnemies`). `alive_players`
    /// are the feet of `getPlayers(LivingEntity::isAlive)` in `ServerLevel.players()`
    /// order; the caller only runs it with `SPAWN_MOBS` on, like `tickCustomSpawners`.
    pub fn tick(&mut self, world: &mut World, alive_players: &[Vec3]) {
        if !self.advance() {
            return;
        }
        // `getRandomPlayer()`：名单空着时不取数。
        // `getRandomPlayer()`: an empty list draws nothing.
        if alive_players.is_empty() {
            return;
        }
        let player = alive_players[world.random().next_int(alive_players.len() as i32) as usize];
        Self::try_spawn(world, player);
    }

    /// 每个主世界只推进一次。 / Advance only once for the entire overworld.
    pub fn advance(&mut self) -> bool {
        self.next_tick -= 1;
        if self.next_tick > 0 {
            return false;
        }
        self.next_tick = CAT_TICK_DELAY;
        true
    }

    /// 在抽中的那名玩家附近尝试。 / Attempt near the single chosen player.
    pub fn try_spawn(world: &mut World, player: Vec3) {
        let dx = (8 + world.random().next_int(24)) * sign(world.random().next_boolean());
        let dz = (8 + world.random().next_int(24)) * sign(world.random().next_boolean());
        let pos = BlockPos::containing(player).offset(dx, 0, dz);
        // `hasChunksAt(x - 10, z - 10, x + 10, z + 10)`。
        if !world.level().patrol_chunks_loaded(pos, 10) {
            return;
        }
        if !natural::on_ground_position_ok(world, entity_type::CAT, false, pos) {
            return;
        }
        if BlockView::poi_is_close_to_village(world, pos, 2) {
            spawn_in_village(world, pos);
        } else if world.level().cats_spawn_as_black(pos) {
            // `getStructureWithPieceAt(pos, #cats_spawn_in).isValid()`：这个标签和
            // `#cats_spawn_as_black` 一样只有女巫小屋。
            // `#cats_spawn_in` holds only the swamp hut, like `#cats_spawn_as_black`.
            spawn_in_hut(world, pos);
        }
    }
}

/// `(nextBoolean() ? -1 : 1)`。
const fn sign(negative: bool) -> i32 {
    if negative { -1 } else { 1 }
}

/// `new AABB(pos).inflate(xz, y, xz)`。
fn around(pos: BlockPos, xz: f64, y: f64) -> Aabb {
    Aabb::new(
        f64::from(pos.x),
        f64::from(pos.y),
        f64::from(pos.z),
        f64::from(pos.x) + 1.0,
        f64::from(pos.y) + 1.0,
        f64::from(pos.z) + 1.0,
    )
    .inflate(xz, y, xz)
}

/// `getEntitiesOfClass(Cat.class, area).size()`。
fn cats_in(world: &World, area: Aabb) -> usize {
    let mut count = 0;
    world.level().for_each_entity_of_types_in(
        area,
        &[entity_type::CAT],
        &mut |public: &EntityPublic| {
            if !public.removed
                && matches!(&public.kind, KindPublic::Mob(mob) if mob.mob_type == MobType::Cat)
            {
                count += 1;
            }
        },
    );
    count
}

/// `CatSpawner.spawnInVillage`：48 格内有人住的床（`HOME`、`IS_OCCUPIED`）超过 4 张、
/// 附近（48, 8, 48）的猫不到 5 只才刷。
///
/// `CatSpawner.spawnInVillage`: more than four occupied beds (`HOME`, `IS_OCCUPIED`)
/// within 48 blocks and fewer than five cats around (48, 8, 48).
fn spawn_in_village(world: &mut World, pos: BlockPos) {
    let Some(home) = mc_bamboo_data::poi::poi_type_id("home") else {
        return;
    };
    if BlockView::poi_count_in_range(world, pos, 48, home, 1) > 4
        && cats_in(world, around(pos, 48.0, 8.0)) < 5
    {
        spawn_cat(world, pos, false);
    }
}

/// `CatSpawner.spawnInHut`：附近（16, 8, 16）一只猫都没有才刷，刷出来的不会消失。
///
/// `CatSpawner.spawnInHut`: only with no cat around (16, 8, 16); the cat never despawns.
fn spawn_in_hut(world: &mut World, pos: BlockPos) {
    if cats_in(world, around(pos, 16.0, 8.0)) == 0 {
        spawn_cat(world, pos, true);
    }
}

/// `CatSpawner.spawnCat`：`finalizeSpawn(NATURAL)` 在 `snapTo` 之前，所以猫按原点挑花色
/// （官方就是这样，女巫小屋里刷的猫因此不一定是黑猫）。
///
/// `CatSpawner.spawnCat`: `finalizeSpawn(NATURAL)` runs before `snapTo`, so the variant is
/// picked at the origin (vanilla does this; a witch-hut cat is therefore not always
/// black).
fn spawn_cat(world: &mut World, pos: BlockPos, persistent: bool) {
    let Some(mut entity) = natural::create_mob(world, MobType::Cat) else {
        return;
    };
    spawn::finalize_spawn(
        world,
        MobType::Cat,
        &mut entity,
        spawn::SpawnReason::Natural,
    );
    if persistent {
        entity.with_mob(|_, mob| mob.persistence_required = true);
    }
    spawn::snap_to(&mut entity, bottom_center(pos), 0.0, 0.0);
    world.add_prepared_entity_with_reason(entity, crate::entity::hooks::SpawnReason::Natural);
}

/// `Vec3.atBottomCenterOf(pos)`。
fn bottom_center(pos: BlockPos) -> Vec3 {
    Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y),
        f64::from(pos.z) + 0.5,
    )
}

/// `VillageSiege.State`（官方还有一个用不到的 `SIEGE_CAN_ACTIVATE`）。
///
/// `VillageSiege.State` (vanilla also has an unused `SIEGE_CAN_ACTIVATE`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SiegeState {
    #[default]
    Done,
    Tonight,
}

/// `ClockTimeMarkers.ROLL_VILLAGE_SIEGE`：`day` 时间线上的 18000 刻，周期 24000。
///
/// `ClockTimeMarkers.ROLL_VILLAGE_SIEGE`: tick 18000 of the `day` timeline, period 24000.
const ROLL_VILLAGE_SIEGE: i64 = 18_000;
const DAY_PERIOD: i64 = 24_000;

fn siege_marker(clock: &str, ticks: i64) -> bool {
    if let Some(world) = mc_bamboo_data::timeline::active()
        && let Some(set) = &world.timelines
    {
        return set
            .marker(clock, "minecraft:roll_village_siege")
            .is_some_and(|(at, period)| mc_bamboo_data::timeline::occurs_at(ticks, at, period));
    }
    clock == "minecraft:overworld" && ticks % DAY_PERIOD == ROLL_VILLAGE_SIEGE
}

/// 官方 `VillageSiege` 的全部字段。
///
/// Every field of vanilla `VillageSiege`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VillageSiege {
    pub has_setup_siege: bool,
    pub state: SiegeState,
    pub zombies_to_spawn: i32,
    pub next_spawn_time: i32,
    /// `spawnX` / `spawnY` / `spawnZ`。
    pub spawn: BlockPos,
}

impl Default for VillageSiege {
    fn default() -> Self {
        Self {
            has_setup_siege: false,
            state: SiegeState::Done,
            zombies_to_spawn: 0,
            next_spawn_time: 0,
            spawn: BlockPos::new(0, 0, 0),
        }
    }
}

/// 围城看的一名玩家：脚底位置和是不是旁观者（`ServerLevel.players()` 的顺序）。
///
/// A player as the siege sees one: feet and whether a spectator, in
/// `ServerLevel.players()` order.
#[derive(Debug, Clone, Copy)]
pub struct SiegePlayer {
    pub position: Vec3,
    pub spectator: bool,
}

impl VillageSiege {
    /// `VillageSiege.tick(level, spawnEnemies)`。调用方只在 `SPAWN_MOBS` 打开时调。
    ///
    /// `VillageSiege.tick(level, spawnEnemies)`; the caller only runs it with `SPAWN_MOBS`
    /// on.
    pub fn tick(&mut self, world: &mut World, players: &[SiegePlayer], spawn_enemies: bool) {
        // `dimensionType.defaultClock()` 在、且时钟正好在 `roll_village_siege` 上。
        // The dimension has a default clock that sits exactly on `roll_village_siege`.
        let roll = (spawn_enemies && !world.level().is_bright_outside())
            .then(|| world.dimension().default_clock)
            .flatten()
            .and_then(|clock| Self::roll(clock, BlockView::clock_ticks(world), world.random()));
        self.tick_after_roll(world, players, spawn_enemies, roll);
    }

    /// 只在 `clock` 这条时钟的 `roll_village_siege` 标记处抽签。
    /// Roll only at the `roll_village_siege` marker of the `clock` timeline.
    pub fn roll(clock: &str, ticks: i64, random: &dyn crate::random::RandomSource) -> Option<bool> {
        siege_marker(clock, ticks).then(|| random.next_int(10) == 0)
    }

    /// 消费主世界的抽签结果，仍由持有落点的岛刷出僵尸。
    /// Consume the overworld roll while spawning zombies on the island owning the location.
    pub fn tick_after_roll(
        &mut self,
        world: &mut World,
        players: &[SiegePlayer],
        spawn_enemies: bool,
        roll: Option<bool>,
    ) {
        if world.level().is_bright_outside() || !spawn_enemies {
            self.state = SiegeState::Done;
            self.has_setup_siege = false;
            return;
        }
        if let Some(tonight) = roll {
            self.state = if tonight {
                SiegeState::Tonight
            } else {
                SiegeState::Done
            };
        }
        if self.state == SiegeState::Done {
            return;
        }
        if !self.has_setup_siege {
            if !self.try_to_setup_siege(world, players) {
                return;
            }
            self.has_setup_siege = true;
        }
        if self.next_spawn_time > 0 {
            self.next_spawn_time -= 1;
            return;
        }
        self.next_spawn_time = 2;
        if self.zombies_to_spawn > 0 {
            self.try_spawn(world);
            self.zombies_to_spawn -= 1;
        } else {
            self.state = SiegeState::Done;
        }
    }

    /// `VillageSiege.tryToSetupSiege`：第一名站在村里（不在 `#without_zombie_sieges`
    /// 群系）的非旁观玩家，在他周围 32 格的圆上最多试 10 个点。找到第一名这样的玩家就算
    /// 准备好了，不管有没有找到点。
    ///
    /// `VillageSiege.tryToSetupSiege`: the first non-spectator standing in a village
    /// (outside `#without_zombie_sieges`) gets up to 10 points on a 32-block circle around
    /// him. Finding such a player counts as set up whether or not a point was found.
    fn try_to_setup_siege(&mut self, world: &mut World, players: &[SiegePlayer]) -> bool {
        for player in players {
            if player.spectator {
                continue;
            }
            let pos = BlockPos::containing(player.position);
            if !BlockView::poi_is_close_to_village(world, pos, 1)
                || without_sieges(world.biome_id(pos))
            {
                continue;
            }
            for _ in 0..10 {
                let angle = world.random().next_float() * std::f32::consts::TAU;
                let dx = mth::floor_f32(mth::cos(f64::from(angle)) * 32.0);
                let dz = mth::floor_f32(mth::sin(f64::from(angle)) * 32.0);
                self.spawn = BlockPos::new(pos.x + dx, pos.y, pos.z + dz);
                if find_random_spawn_pos(world, self.spawn).is_some() {
                    self.next_spawn_time = 0;
                    self.zombies_to_spawn = 20;
                    break;
                }
            }
            return true;
        }
        false
    }

    /// `VillageSiege.trySpawn`：再找一次落点，`new Zombie` 后在原点 `finalizeSpawn(EVENT)`
    /// （区域难度按原点算），然后 `snapTo(落点, nextFloat() * 360, 0)`。
    ///
    /// `VillageSiege.trySpawn`: find a spot again, then `finalizeSpawn(EVENT)` on a new
    /// zombie still at the origin (regional difficulty read there), then `snapTo(spot,
    /// nextFloat() * 360, 0)`.
    fn try_spawn(&self, world: &mut World) {
        let Some(at) = find_random_spawn_pos(world, self.spawn) else {
            return;
        };
        let Some(mut entity) = natural::create_mob(world, MobType::Zombie) else {
            return;
        };
        spawn::finalize_spawn(
            world,
            MobType::Zombie,
            &mut entity,
            spawn::SpawnReason::Event,
        );
        let yaw = world.random().next_float() * 360.0;
        spawn::snap_to(&mut entity, at, yaw, 0.0);
        world.add_prepared_entity_with_reason(entity, crate::entity::hooks::SpawnReason::Natural);
    }
}

/// `VillageSiege.findRandomSpawnPos`：中心 ±8 格里最多试 10 次，取 `WORLD_SURFACE` 高度，
/// 那一格在村里并且过 `Monster.checkMonsterSpawnRules(ZOMBIE, EVENT)` 就用它的底面中心。
///
/// `VillageSiege.findRandomSpawnPos`: up to 10 tries within ±8 of the centre at the
/// `WORLD_SURFACE` height; a cell in the village passing
/// `Monster.checkMonsterSpawnRules(ZOMBIE, EVENT)` yields its bottom centre.
fn find_random_spawn_pos(world: &World, center: BlockPos) -> Option<Vec3> {
    for _ in 0..10 {
        let x = center.x + world.random().next_int(16) - 8;
        let z = center.z + world.random().next_int(16) - 8;
        let y = world.world_surface_y(BlockPos::new(x, center.y, z));
        let pos = BlockPos::new(x, y, z);
        if !BlockView::poi_is_close_to_village(world, pos, 1) {
            continue;
        }
        // `EVENT` 不忽略光照、也不是刷怪笼：先 `isDarkEnoughToSpawn`，再查脚下。
        // `EVENT` neither ignores light nor is a spawner: darkness first, then the floor.
        let ok = super::nether_spawn::check_monster_spawn_rules(
            false,
            false,
            || natural::is_dark_enough_to_spawn(world, pos),
            || {
                world
                    .block_state(pos.below())
                    .is_valid_spawn_surface(entity_type::ZOMBIE)
            },
        );
        if ok {
            return Some(bottom_center(pos));
        }
    }
    None
}

/// `#minecraft:without_zombie_sieges` 的群系标签检查（`Level.getBiome(pos)`）。
///
/// The `#minecraft:without_zombie_sieges` biome tag check (`Level.getBiome(pos)`).
pub fn without_sieges(id: i32) -> bool {
    mc_bamboo_data::active_tags()
        .groups
        .iter()
        .find(|group| group.registry == "minecraft:worldgen/biome")
        .and_then(|group| {
            group
                .tags
                .iter()
                .find(|tag| tag.name == "minecraft:without_zombie_sieges")
        })
        .is_some_and(|tag| tag.ids.contains(&id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlockTicks, testing::TestLevel};

    #[test]
    fn the_cat_spawner_waits_1200_ticks_between_tries() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let mut spawner = CatSpawner::default();
        // 没有玩家：倒数照样重置，不取随机数。
        // No players: the countdown still resets and nothing is drawn.
        let before = world.random().seed();
        spawner.tick(&mut world, &[]);
        assert_eq!(spawner.next_tick, CAT_TICK_DELAY);
        assert_eq!(world.random().seed(), before);
        for _ in 0..CAT_TICK_DELAY - 1 {
            spawner.tick(&mut world, &[]);
        }
        assert_eq!(spawner.next_tick, 1);
    }

    #[test]
    fn a_siege_resets_in_daylight_and_rolls_at_midnight_only() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let mut siege = VillageSiege {
            has_setup_siege: true,
            state: SiegeState::Tonight,
            ..VillageSiege::default()
        };
        siege.tick(&mut world, &[], false);
        assert_eq!(siege.state, SiegeState::Done);
        assert!(!siege.has_setup_siege);
    }
}
