//! 生成期刷怪接进 Director：`ChunkStatus.SPAWN` 的 `ChunkGenerator.spawnOriginalMobs`。
//!
//! 在完工组装阶段拿到最终方块和光照后，读这一柱的方块、
//! 高度图和生成期光照，按 `NoiseBasedChunkGenerator.spawnOriginalMobs` 建两个随机源，
//! 调 [`spawn_mobs_for_chunk_generation`]，生成的生物放进盒子的实体表，随区块交付和存盘。
//! 一个区块大约只取一两个随机数，开销很小。
//!
//! World-generation spawning in the Director: `ChunkGenerator.spawnOriginalMobs` of
//! `ChunkStatus.SPAWN`. Compute threads do not have the final blocks and light at the
//! `spawn` stage. Final assembly reads the column's blocks, heightmap and
//! generation light, builds the two randoms of `spawnOriginalMobs`, calls
//! [`spawn_mobs_for_chunk_generation`] and puts the mobs in the box's entity table, so
//! they are delivered and saved with the chunk. A chunk draws one or two numbers on
//! average, so the cost is small.

use mc_bamboo_blocks::{
    Aabb, BlockEntities, BlockEvents, BlockState, BlockTicks, EntityStore, EntityTables, Level,
    LevelRandom, LevelTables, RedstoneMemory, World,
    archive::reload_generated_rows,
    entity::{
        JavaRandom,
        mob::natural_gen::{GenSpawn, spawn_mobs_for_chunk_generation},
    },
};
use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer, sign::SignContent};
use mc_bamboo_world::LevelHeight;
use mc_bamboo_worldgen::gen_spawn::creature_spawns;
use mc_bamboo_worldgen::{
    chunk,
    random::{Random, WorldgenRandom},
};
use tracing::warn;

use crate::{region::RegionColumn, world_options::WorldGenConfig, worldgen::with_generator};

/// `spawnOriginalMobs`：超平坦（`FlatLevelSource`）什么都不做；噪声世界的三种预设都没有
/// `disable_mob_generation`。`spawn_mobs` 是游戏规则 `SPAWN_MOBS`。
///
/// `spawnOriginalMobs`: superflat (`FlatLevelSource`) does nothing; none of the three
/// noise presets sets `disable_mob_generation`. `spawn_mobs` is the `SPAWN_MOBS` rule.
#[cfg(test)]
pub(crate) fn spawn_original_mobs(
    config: &WorldGenConfig,
    pos: ChunkPos,
    column: &mut RegionColumn,
    spawn_mobs: bool,
) {
    spawn_original_mobs_with_rules(config, pos, column, spawn_mobs, true, Default::default());
}

/// 同 [`spawn_original_mobs`]，另带 `SPAWN_MONSTERS` 规则（下界炽足兽的
/// `finalizeSpawn` 读 `isSpawningMonsters` 决定能不能带僵尸猪灵骑手）。
///
/// Like [`spawn_original_mobs`] with the `SPAWN_MONSTERS` rule as well (the
/// nether strider's `finalizeSpawn` reads `isSpawningMonsters` for its
/// zombified piglin rider).
pub(crate) fn spawn_original_mobs_with_rules(
    config: &WorldGenConfig,
    pos: ChunkPos,
    column: &mut RegionColumn,
    spawn_mobs: bool,
    spawn_monsters: bool,
    generation_time: crate::worldgen_finalize::GenerationTime,
) {
    if !spawn_mobs || config.noise_settings_id().is_none() {
        return;
    }
    // 下界、末地照 `worldgen` 里对拍过的那份放置（末地的噪声设置 `disable_mob_generation`，
    // 什么都不放；下界只有炽足兽），再在区域随机源上跑 `finalizeSpawn`（`worldgen_finalize`）。
    // The nether and end use the oracle-checked placement in `worldgen` (the
    // end's noise settings disable mob generation; the nether only has
    // striders), then run `finalizeSpawn` on the region random
    // (`worldgen_finalize`).
    if config.dimension != mc_bamboo_core::DimId::Overworld {
        spawn_in_dimension(config, pos, column, spawn_monsters, generation_time);
        return;
    }
    // `WorldGenRegion.getSeaLevel()` 是生成器的海平面，和运行时自然刷怪读的是同一个值。
    // `WorldGenRegion.getSeaLevel()` is the generator's sea level, the same value
    // run-time natural spawning reads.
    let sea_level = config.sea_level();
    // 生成器在 `with_generator` 里读内置的标签；刷出来的动物只进这个世界的区块，花色和叫声
    // 照官方 `WorldGenRegion` 读这个世界的启动表和标签，所以把世界的绑定带进去。
    // The generator reads the built-in tags inside `with_generator`; the animals spawned here
    // only go into this world's chunk, so their coats and voices read this world's startup
    // tables and tags as official `WorldGenRegion` does, and the world's binding is carried in.
    let world = mc_bamboo_data::world_data::carry();
    let rows = with_generator(config, |generator| {
        if generator.disable_mob_generation() {
            return Ok(Vec::new());
        }
        Ok(spawn_in_column(
            generator,
            config.seed,
            pos,
            column,
            sea_level,
            &world,
            generation_time,
        ))
    });
    match rows {
        // `ProtoChunk.addEntity` 存成 NBT、升到 FULL 时再读回：进世界前先过一趟存读。
        // `ProtoChunk.addEntity` saves to NBT and promotion to FULL loads it back.
        Ok(rows) => column.add_generated_entities(reload_generated_rows(rows)),
        Err(error) => warn!(%error, x = pos.x, z = pos.z, "world-generation spawning skipped"),
    }
}

/// 下界、末地的 `spawnOriginalMobs`：读这一柱的最终方块，交给 `worldgen::gen_spawn` 算落点和朝向，
/// 再照官方 `create` → `snapTo` → `finalizeSpawn(CHUNK_GENERATION)` → `addFreshEntityWithPassengers`
/// 变成实体行（[`crate::worldgen_finalize::generation_spawn_rows`]）。
///
/// The nether's / end's `spawnOriginalMobs`: read the column's final blocks,
/// let `worldgen::gen_spawn` place the mobs, then turn them into rows through
/// `create` → `snapTo` → `finalizeSpawn(CHUNK_GENERATION)` →
/// `addFreshEntityWithPassengers`.
fn spawn_in_dimension(
    config: &WorldGenConfig,
    pos: ChunkPos,
    column: &mut RegionColumn,
    spawn_monsters: bool,
    generation_time: crate::worldgen_finalize::GenerationTime,
) {
    let first_uid = column
        .entities()
        .rows()
        .iter()
        .map(|row| row.public.uid)
        .max()
        .map_or(1, |uid| uid.saturating_add(1));
    let rows = with_generator(config, |generator| {
        let chunk = column.chunk_column().chunk();
        let height = chunk.height();
        let blocks: Vec<Vec<u16>> = (height.min_y()..height.top_y())
            .map(|y| {
                let mut layer = vec![0_u16; 256];
                for x in 0..16 {
                    for z in 0..16 {
                        layer[x * 16 + z] = mc_bamboo_data::state_cell(chunk.block(x, y, z));
                    }
                }
                layer
            })
            .collect();
        let spawned = mc_bamboo_worldgen::gen_spawn::spawn_original_mobs(
            generator,
            config.worldgen_dimension(),
            &mc_bamboo_worldgen::gen_spawn::SpawnChunk {
                chunk_x: pos.x,
                chunk_z: pos.z,
                min_y: height.min_y(),
                blocks: &blocks,
            },
        )?;
        Ok(crate::worldgen_finalize::generation_spawn_rows(
            config,
            generator,
            pos,
            &spawned,
            spawn_monsters,
            first_uid,
            generation_time,
        ))
    });
    match rows {
        // `ProtoChunk.addEntity` 存成 NBT、升到 FULL 时再读回：进世界前先过一趟存读。
        // `ProtoChunk.addEntity` saves to NBT and promotion to FULL loads it back.
        Ok(rows) => column.add_generated_entities(reload_generated_rows(rows)),
        Err(error) => warn!(%error, x = pos.x, z = pos.z, "world-generation spawning skipped"),
    }
}

/// 在一柱上跑完 `spawnMobsForChunkGeneration`，返回实体行。
///
/// Run `spawnMobsForChunkGeneration` on one column and return the entity rows.
fn spawn_in_column(
    generator: &chunk::Generator,
    seed: i64,
    pos: ChunkPos,
    column: &RegionColumn,
    sea_level: i32,
    world_data: &mc_bamboo_data::world_data::Carried,
    time: crate::worldgen_finalize::GenerationTime,
) -> Vec<mc_bamboo_blocks::entity::EntityRow> {
    let min_x = pos.x * 16;
    let min_z = pos.z * 16;
    let max_y = LevelHeight::OVERWORLD.max_y();
    // `sourcePos = center.getWorldPosition().atY(maxY)`；刷怪表是全分辨率群系
    // （`Vec3.atCenterOf` 再取整，回到同一格），概率走 quart 群系。
    // `sourcePos` is the chunk origin at the top; the table reads the full-resolution
    // biome, the probability the quart biome.
    let (mobs, probability) = creature_spawns(generator, min_x, max_y, min_z);
    let decoration = WorldgenRandom::new(Random::Legacy(mc_bamboo_blocks::LegacyRandom::new(0)))
        .set_decoration_seed(seed, min_x, min_z);
    let random = mc_bamboo_blocks::LegacyRandom::new(decoration);
    let region_random = generator.region_random_at(pos.x, pos.z);
    let mut level = GenSpawnLevel::new(generator, seed, pos, column, time);
    let mut ticks = BlockTicks::new();
    ticks.set_time(time.game_time);
    let mut world = World::new(&mut level, &mut ticks);
    let _world_data = world_data.bind();
    spawn_mobs_for_chunk_generation(
        &mut world,
        &GenSpawn {
            chunk: pos,
            mobs,
            probability,
            random: &random,
            region_random: &region_random,
            sea_level,
        },
    )
    .into_iter()
    .map(|entity| entity.split())
    .collect()
}

/// 生成期区域的只读世界：中心柱的方块、光照和群系；没有实体、玩家和方块实体。只给主世界
/// 用（下界、末地走 `worldgen::gen_spawn`），所以世界高度是主世界的。
/// 中心之外的格子当空气（`spawn` 只要求邻居到 `biomes`，官方那边读到的也多半是空的）。
///
/// Overworld only (the nether and end use `worldgen::gen_spawn`), hence the
/// overworld height. The read-only world of a generation region: the center column's blocks, light and
/// biomes; no entities, players or block entities. Cells outside the center read as
/// air (`spawn` only needs neighbors at `biomes`, which are mostly empty in vanilla too).
struct GenSpawnLevel<'a> {
    time: crate::worldgen_finalize::GenerationTime,
    generator: &'a chunk::Generator,
    pos: ChunkPos,
    column: &'a RegionColumn,
    block_entities: BlockEntities,
    block_events: BlockEvents,
    redstone: RedstoneMemory,
    entities: EntityStore,
    random: LevelRandom,
}

impl<'a> GenSpawnLevel<'a> {
    /// 实体种子源按世界种子和区块坐标派生，每个区块生成的 UUID 各不相同、可重放。
    /// 官方实体的随机源不带种子，这里的值不影响任何对拍项。
    ///
    /// The entity seed source derives from the world seed and chunk, so UUIDs differ per
    /// chunk and replay identically. Vanilla's entity random is unseeded, so no compared
    /// value depends on this.
    fn new(
        generator: &'a chunk::Generator,
        seed: i64,
        pos: ChunkPos,
        column: &'a RegionColumn,
        time: crate::worldgen_finalize::GenerationTime,
    ) -> Self {
        let mut entities = EntityStore::new();
        let chunk_seed = seed
            ^ i64::from(pos.x).wrapping_mul(0x2F0F_1F25_37C5_4E1B)
            ^ i64::from(pos.z).wrapping_mul(0x5851_F42D_4C95_7F2D);
        entities.set_entity_seed_source(JavaRandom::new(chunk_seed));
        Self {
            time,
            generator,
            pos,
            column,
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            redstone: RedstoneMemory::default(),
            entities,
            random: LevelRandom::new(seed),
        }
    }

    fn in_center(&self, pos: BlockPos) -> bool {
        pos.x >> 4 == self.pos.x
            && pos.z >> 4 == self.pos.z
            && LevelHeight::OVERWORLD.contains(pos.y)
    }
}

impl LevelTables for GenSpawnLevel<'_> {
    fn block_entities_table(&self) -> &BlockEntities {
        &self.block_entities
    }

    fn block_entities_table_mut(&mut self) -> &mut BlockEntities {
        &mut self.block_entities
    }

    fn block_events_table(&self) -> &BlockEvents {
        &self.block_events
    }

    fn block_events_table_mut(&mut self) -> &mut BlockEvents {
        &mut self.block_events
    }

    fn redstone_table(&self) -> &RedstoneMemory {
        &self.redstone
    }

    fn redstone_table_mut(&mut self) -> &mut RedstoneMemory {
        &mut self.redstone
    }
}

impl EntityTables for GenSpawnLevel<'_> {
    fn entities_table(&self) -> &EntityStore {
        &self.entities
    }

    fn entities_table_mut(&mut self) -> &mut EntityStore {
        &mut self.entities
    }
}

impl Level for GenSpawnLevel<'_> {
    fn block_state(&self, pos: BlockPos) -> BlockState {
        if !LevelHeight::OVERWORLD.contains(pos.y) {
            return BlockState(mc_bamboo_data::blocks::VOID_AIR);
        }
        if !self.in_center(pos) {
            return BlockState(mc_bamboo_data::blocks::AIR);
        }
        let chunk = self.column.chunk_column().chunk();
        BlockState(chunk.block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize))
    }

    fn write_block(&mut self, _pos: BlockPos, _state: BlockState, _flags: u32) -> bool {
        false
    }

    fn is_unobstructed(&self, _boxes: &[Aabb]) -> bool {
        true
    }

    fn min_y(&self) -> i32 {
        LevelHeight::OVERWORLD.min_y()
    }

    fn max_y(&self) -> i32 {
        LevelHeight::OVERWORLD.max_y()
    }

    fn difficulty_id(&self) -> i32 {
        self.time.difficulty
    }

    fn clock_ticks(&self) -> i64 {
        self.time.clock
    }

    fn random(&self) -> &LevelRandom {
        &self.random
    }

    fn is_randomly_ticking_section(&self, _chunk: ChunkPos, _section_y: i32) -> bool {
        false
    }

    fn any_player_close_enough_to(&self, _pos: BlockPos, _max_distance: i32) -> bool {
        false
    }

    /// 中心柱读生成期光照；外面按没有光照数据算（天空 15，方块 0）。
    ///
    /// The center reads generation light; outside counts as no light data.
    fn brightness(&self, layer: LightLayer, pos: BlockPos) -> i32 {
        if self.in_center(pos) {
            return i32::from(self.column.chunk_column().light_value(layer, pos));
        }
        match layer {
            LightLayer::Sky => 15,
            LightLayer::Block => 0,
        }
    }

    /// `WorldGenRegion.getBiome`：八角插值后夹进区块高度的 quart 群系。
    ///
    /// `WorldGenRegion.getBiome`: the zoomed quart biome clamped into the chunk height.
    fn biome_id(&self, pos: BlockPos) -> i32 {
        self.generator.region_biome(pos.x, pos.y, pos.z) as i32
    }

    /// `getNoiseBiomeAtPosition`：这一格所在 quart，同样夹进区块高度。
    ///
    /// `getNoiseBiomeAtPosition`: the quart containing the cell, clamped the same way.
    fn noise_biome_id(&self, pos: BlockPos) -> i32 {
        self.generator
            .region_noise_biome(pos.x >> 2, pos.y >> 2, pos.z >> 2) as i32
    }

    fn sign(&self, _pos: BlockPos) -> Option<SignContent> {
        None
    }

    fn set_sign(&mut self, _pos: BlockPos, _content: SignContent) -> bool {
        false
    }

    fn note_block_sound(&self, _pos: BlockPos) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::registries::entity_type;

    use super::*;
    use crate::world_options::LevelType;

    /// 模板柱（草方块地面、已算好光照）放在真实主世界群系上：一批区块里能刷出牛，
    /// 每头牛都落在自己的区块、站在草上；同一区块重跑结果相同。
    ///
    /// Template columns (grass, baked light) over real overworld biomes: some cows
    /// spawn, each inside its own chunk on the grass, and reruns are identical.
    #[test]
    fn cows_spawn_inside_their_chunk_and_replay_identically() {
        let config = WorldGenConfig {
            seed: 1234,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        let mut cows = 0;
        let world = mc_bamboo_data::world_data::carry();
        for x in 0..24 {
            for z in 0..24 {
                // 隔开取样，避开大片海洋。
                // Spread the samples to step over large oceans.
                let pos = ChunkPos::new(x * 9, z * 9);
                let column = RegionColumn::from_template();
                let rows = with_generator(&config, |generator| {
                    Ok(spawn_in_column(
                        generator,
                        config.seed,
                        pos,
                        &column,
                        63,
                        &world,
                        Default::default(),
                    ))
                })
                .unwrap();
                let again = with_generator(&config, |generator| {
                    Ok(spawn_in_column(
                        generator,
                        config.seed,
                        pos,
                        &column,
                        63,
                        &world,
                        Default::default(),
                    ))
                })
                .unwrap();
                assert_eq!(rows.len(), again.len());
                for (row, replay) in rows.iter().zip(&again) {
                    assert_eq!(row.public.position, replay.public.position);
                    // 生成期刷怪现在会放所有建模了的动物，不只是牛。
                    // Generation spawning now places every modelled animal, not only cows.
                    let modelled = [
                        entity_type::COW,
                        entity_type::PIG,
                        entity_type::SHEEP,
                        entity_type::CHICKEN,
                        entity_type::RABBIT,
                        entity_type::FOX,
                        entity_type::WOLF,
                        entity_type::HORSE,
                        entity_type::DONKEY,
                        entity_type::MULE,
                        entity_type::LLAMA,
                        entity_type::ARMADILLO,
                        entity_type::GOAT,
                        entity_type::FROG,
                        entity_type::CAMEL,
                        entity_type::MOOSHROOM,
                        entity_type::PANDA,
                        entity_type::PARROT,
                        entity_type::POLAR_BEAR,
                        entity_type::TURTLE,
                    ];
                    assert!(modelled.contains(&row.public.kind.entity_type()));
                    assert_eq!(
                        row.public.kind.entity_type(),
                        replay.public.kind.entity_type()
                    );
                    let at = row.public.position;
                    assert_eq!(BlockPos::containing(at).chunk(), pos, "生物要落在本区块");
                    if row.public.kind.entity_type() == entity_type::COW {
                        cows += 1;
                    }
                }
            }
        }
        assert!(cows > 0, "576 个分散的区块里应该刷出牛");
    }

    /// 生成期刷出的生物放进盒子前已经过了一趟存读，所以盒子原样存、读、再存不会变：
    /// 马科的血量不超过随机出的上限，野狼带着 `max_health` 实例。这批区块里有马和驴，
    /// 不保证有狼。
    ///
    /// Generation spawns have been through one save and load before they reach the
    /// box, so saving, loading and saving the box again changes nothing: an equine's
    /// health is within its drawn maximum and a wild wolf carries its `max_health`
    /// instance. These chunks hold horses and donkeys but may hold no wolf.
    #[test]
    fn generated_mobs_resave_unchanged() {
        use mc_bamboo_blocks::{
            archive::write_entity_tree,
            entity::{EntityRow, KindState},
        };
        use mc_bamboo_data::registries::attribute::MAX_HEALTH;

        let config = WorldGenConfig {
            seed: 1234,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        let save = |rows: &[EntityRow]| -> Vec<mc_bamboo_nbt::Tag> {
            let lookup = |uid| rows.iter().find(|row| row.public.uid == uid).cloned();
            rows.iter()
                .filter(|row| row.public.vehicle.is_none())
                .map(|row| write_entity_tree(row, &lookup).unwrap())
                .collect()
        };
        let mut equines = 0;
        for x in 0..24 {
            for z in 0..24 {
                let pos = ChunkPos::new(x * 9, z * 9);
                let mut column = RegionColumn::from_template();
                spawn_original_mobs(&config, pos, &mut column, true);
                let rows = column.entities().rows().to_vec();
                for row in &rows {
                    let KindState::Mob(mob) = &row.state.kind else {
                        panic!("generation spawns are mobs");
                    };
                    let health = mob.attributes.get(MAX_HEALTH).unwrap();
                    assert!(f64::from(mob.health) <= mob.attributes.value(MAX_HEALTH));
                    if mob.mob_type.is_equine() {
                        equines += 1;
                        assert!(health.instantiated);
                    }
                    if row.public.kind.entity_type() == entity_type::WOLF {
                        assert!(health.instantiated);
                        assert_eq!(health.base, 8.0);
                    }
                }
                assert_eq!(save(&rows), save(&reload_generated_rows(rows.clone())));
            }
        }
        assert!(equines > 0, "576 个分散的区块里应该刷出马科");
    }

    /// `ChunkAccess.getNoiseBiome` 把 quart y 夹进区块高度：顶上之外的查询等于最顶一层。
    ///
    /// `ChunkAccess.getNoiseBiome` clamps the quart y into the chunk: queries above the
    /// top equal the topmost layer.
    #[test]
    fn region_biomes_clamp_the_quart_height() {
        let config = WorldGenConfig {
            seed: 99,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        with_generator(&config, |generator| {
            for (x, z) in [(0, 0), (37, -12), (-80, 64)] {
                let top = generator.region_noise_biome(x, 79, z);
                assert_eq!(generator.region_noise_biome(x, 80, z), top);
                assert_eq!(generator.region_noise_biome(x, 400, z), top);
                let bottom = generator.region_noise_biome(x, -16, z);
                assert_eq!(generator.region_noise_biome(x, -40, z), bottom);
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn generated_parrots_on_leaves_and_camels_on_sand_reach_the_column() {
        use crate::worldgen_finalize::GenerationTime;
        use mc_bamboo_blocks::entity::KindPublic;
        use mc_bamboo_data::blocks;

        let config = WorldGenConfig {
            seed: 1234,
            level_type: LevelType::Normal,
            ..Default::default()
        };
        let animals = |pos, floor, game_time| {
            let mut column = RegionColumn::from_template();
            let chunk = column.column_mut().chunk_mut();
            for x in 0..16 {
                for z in 0..16 {
                    chunk.set_block(x, 90, z, floor);
                }
            }
            spawn_original_mobs_with_rules(
                &config,
                pos,
                &mut column,
                true,
                true,
                GenerationTime {
                    game_time,
                    clock: 96_000,
                    ..Default::default()
                },
            );
            column
        };
        let jungle = animals(ChunkPos::new(1239, 3778), blocks::OAK_LEAVES, 12345);
        // 鹦鹉落在树叶上，随后两组熊猫忽略树叶，落在下方模板草地上。
        // Parrots land on leaves. The next two panda groups ignore leaves and land on grass.
        let rows = jungle.entities().rows();
        assert_eq!(
            rows.iter()
                .map(|row| (row.public.kind.entity_type(), row.public.position.y))
                .collect::<Vec<_>>(),
            [
                (entity_type::PARROT, 91.0),
                (entity_type::PARROT, 91.0),
                (entity_type::PANDA, -60.0),
                (entity_type::PANDA, -60.0),
                (entity_type::PANDA, -60.0)
            ]
        );
        for (row, expected) in rows.iter().zip([2, 3]) {
            let KindPublic::Mob(mob) = &row.public.kind else {
                panic!("expected a parrot");
            };
            assert_eq!(mob.parrot.variant, expected);
        }
        for (time, expected) in [(52, 0), (54, 1), (12345, 12292)] {
            let desert = animals(ChunkPos::new(3222, 1048), blocks::SAND, time);
            let rows = desert.entities().rows();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].public.kind.entity_type(), entity_type::CAMEL);
            assert_eq!(rows[0].public.position.y, 91.0);
            let KindPublic::Mob(mob) = &rows[0].public.kind else {
                panic!("expected a camel");
            };
            assert_eq!(mob.camel.last_pose_change_tick, expected);
        }
    }
}
