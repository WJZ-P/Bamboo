//! 下界 / 末地的生成期刷怪（`ChunkStatus.SPAWN` → `NoiseBasedChunkGenerator.spawnOriginalMobs`
//! → `NaturalSpawner.spawnMobsForChunkGeneration`）的放置部分。
//!
//! 照 26.3 字节码确认过：
//! * 末地的 `noise_settings` 是 `disable_mob_generation = true`，`spawnOriginalMobs` 直接返回，
//!   没有生成期刷怪；
//! * 下界是 `false`，五个下界群系的 `CREATURE` 表都只有炽足兽（`STRIDER`，`IN_LAVA` +
//!   `MOTION_BLOCKING_NO_LEAVES`，规则 `checkStriderSpawnRules`），`creature_spawn_probability`
//!   是缺省的 0.1，所以会在岩浆海上生成炽足兽。下界有天花板，`getTopNonCollidingPos` 从高度图
//!   往下先穿过基岩顶、再落到第一格非空气。
//!
//! 这里只算「放在哪、朝哪」：装饰随机源（`setDecorationSeed` 之后的 `WorldgenRandom`）的每一次
//! 取数都照官方，返回每只的位置和朝向。`finalizeSpawn` 用的是 `WorldGenRegion.random`
//! （[`crate::chunk::Generator::region_random_at`]），决定骑手 / 幼年 / 属性，属于实例化实体的
//! 一步，等下界接进运行时再和实体系统一起做。
//!
//! The placement half of nether / end world-generation spawning (`ChunkStatus.SPAWN` →
//! `NoiseBasedChunkGenerator.spawnOriginalMobs` →
//! `NaturalSpawner.spawnMobsForChunkGeneration`). Confirmed against the 26.3 bytecode:
//! the end's noise settings set `disable_mob_generation = true`, so it never spawns;
//! the nether does, and every nether biome's `CREATURE` table holds only the strider
//! (`IN_LAVA` + `MOTION_BLOCKING_NO_LEAVES`, `checkStriderSpawnRules`) with the default
//! 0.1 probability, so striders appear on lava seas. Only "where and facing which way"
//! is computed: every draw from the decoration-seeded `WorldgenRandom` follows vanilla.
//! `finalizeSpawn` reads `WorldGenRegion.random` (jockeys, babies, attributes); that
//! belongs to instantiating the entity and waits for the runtime.

use mc_bamboo_data::{
    entity_types::FACTS,
    facts,
    registries::entity_type,
    spawning::{self, MobCategory, MobSpawnerDef},
};

use crate::{
    chunk::Generator,
    dimension::Dimension,
    random::{Random, WorldgenRandom},
};

/// 生成期刷怪放下的一只生物：类型、`snapTo` 的位置和朝向。
///
/// One mob placed by world-generation spawning: type and the `snapTo` position / yaw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GenerationSpawn {
    pub entity_type: i32,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub y_rot: f32,
}

/// 一个区块跑完 FEATURES（以及后续阶段）之后的最终方块：`blocks[y - min_y][x * 16 + z]`。
///
/// The chunk's final blocks: `blocks[y - min_y][x * 16 + z]`.
pub struct SpawnChunk<'a> {
    pub chunk_x: i32,
    pub chunk_z: i32,
    pub min_y: i32,
    pub blocks: &'a [Vec<u16>],
}

impl SpawnChunk<'_> {
    fn height(&self) -> i32 {
        self.blocks.len() as i32
    }

    /// 区块里的方块；区块外和高度外都当空气（生成期区域在 `spawn` 阶段只保证中心定稿，
    /// 这里用到的位置都落在中心）。
    fn block(&self, x: i32, y: i32, z: i32) -> u32 {
        if x >> 4 != self.chunk_x || z >> 4 != self.chunk_z {
            return mc_bamboo_data::blocks::AIR;
        }
        let Some(layer) = usize::try_from(y - self.min_y)
            .ok()
            .and_then(|index| self.blocks.get(index))
        else {
            return mc_bamboo_data::blocks::AIR;
        };
        u32::from(layer[((x & 15) * 16 + (z & 15)) as usize])
    }

    /// `Heightmap.getFirstAvailable` 的 `MOTION_BLOCKING_NO_LEAVES`：挡移动（不算树叶）或
    /// 有流体的最高一格加一。
    fn motion_blocking_no_leaves(&self, x: i32, z: i32) -> i32 {
        for y in (self.min_y..self.min_y + self.height()).rev() {
            let state = self.block(x, y, z);
            if mc_bamboo_data::state_facts(state) & facts::MOTION_BLOCKING_NO_LEAVES != 0
                || mc_bamboo_data::state_fluid(state).fluid
                    != mc_bamboo_data::registries::fluid::EMPTY
            {
                return y + 1;
            }
        }
        self.min_y
    }
}

fn is_air(state: u32) -> bool {
    mc_bamboo_data::state_facts(state) & facts::AIR != 0
}

/// `getFluidState().is(FluidTags.LAVA)`：岩浆源或流动岩浆。
fn is_lava(state: u32) -> bool {
    use mc_bamboo_data::registries::fluid;
    matches!(
        mc_bamboo_data::state_fluid(state).fluid,
        fluid::LAVA | fluid::FLOWING_LAVA
    )
}

/// `ChunkGenerator.spawnOriginalMobs` 加 `NaturalSpawner.spawnMobsForChunkGeneration` 的放置
/// 部分（`SPAWN_MOBS` 由调用方查）。`generator` 必须是同一维度、同一种子的。
///
/// `ChunkGenerator.spawnOriginalMobs` plus the placement part of
/// 刷怪列表和生成概率分别取自整格和四分之一分辨率群系。
/// Spawn lists use full-resolution biomes and probabilities use quart biomes.
pub fn creature_spawns(
    generator: &Generator,
    min_x: i32,
    max_y: i32,
    min_z: i32,
) -> (&[MobSpawnerDef], f32) {
    let full = generator.region_biome(min_x, max_y, min_z);
    let quart = generator.region_noise_biome(min_x >> 2, max_y >> 2, min_z >> 2);
    if let Some(registry) = generator.biome_registry() {
        return (
            registry.gameplay(full).map_or(&[], |settings| {
                &settings.spawns[MobCategory::Creature.index()]
            }),
            registry
                .gameplay(quart)
                .map_or(0.1, |settings| settings.creature_spawn_probability),
        );
    }
    (
        spawning::for_biome_id(full as i32).mobs_to_spawn(MobCategory::Creature),
        spawning::for_biome_id(quart as i32).creature_spawn_probability,
    )
}

/// `NaturalSpawner.spawnMobsForChunkGeneration` (the caller checks `SPAWN_MOBS`).
pub fn spawn_original_mobs(
    generator: &Generator,
    dimension: Dimension,
    chunk: &SpawnChunk<'_>,
) -> Result<Vec<GenerationSpawn>, String> {
    spawn_original_mobs_with(
        generator,
        dimension,
        chunk,
        &decoration_random(generator, chunk),
    )
}

/// `spawnOriginalMobs` 的随机源：`WorldgenRandom(LegacyRandomSource)` 加
/// `setDecorationSeed(levelSeed, minBlockX, minBlockZ)`。
///
/// The `spawnOriginalMobs` random: `WorldgenRandom(LegacyRandomSource)` plus
/// `setDecorationSeed(levelSeed, minBlockX, minBlockZ)`.
pub fn decoration_random(generator: &Generator, chunk: &SpawnChunk<'_>) -> WorldgenRandom {
    let random = WorldgenRandom::new(Random::Legacy(mc_bamboo_blocks::LegacyRandom::new(0)));
    random.set_decoration_seed(generator.seed(), chunk.chunk_x * 16, chunk.chunk_z * 16);
    random
}

/// 同 [`spawn_original_mobs`]，随机源由调用方给（对拍要在结束后再取一次数）。
///
/// Like [`spawn_original_mobs`] with a caller-supplied random (the oracle draws once
/// more afterwards).
pub fn spawn_original_mobs_with(
    generator: &Generator,
    dimension: Dimension,
    chunk: &SpawnChunk<'_>,
    random: &WorldgenRandom,
) -> Result<Vec<GenerationSpawn>, String> {
    if generator.disable_mob_generation() {
        return Ok(Vec::new());
    }
    let min_x = chunk.chunk_x * 16;
    let min_z = chunk.chunk_z * 16;
    let (level_min_y, level_height) = generator.level_bounds();
    let max_y = level_min_y + level_height - 1;
    // `center.getWorldPosition().atY(region.getMaxY())`：刷怪表读全分辨率群系，概率读 quart
    // 群系（和主世界游戏层同一口径）。
    // The spawn table reads the full-resolution biome, the probability the quart biome.
    let (mobs, probability) = creature_spawns(generator, min_x, max_y, min_z);
    spawn_mobs_for_chunk_generation(
        chunk,
        mobs,
        probability,
        random,
        dimension.dimension_type().has_ceiling,
    )
}

/// `NaturalSpawner.spawnMobsForChunkGeneration` 的放置部分。没移植规则的种类返回错误：
/// 后面的取数对不齐，不能静默当成没生成。
///
/// The placement part of `NaturalSpawner.spawnMobsForChunkGeneration`. A kind whose
/// rules are not ported is an error: later draws could not stay aligned.
pub fn spawn_mobs_for_chunk_generation(
    chunk: &SpawnChunk<'_>,
    mobs: &[MobSpawnerDef],
    probability: f32,
    random: &WorldgenRandom,
    has_ceiling: bool,
) -> Result<Vec<GenerationSpawn>, String> {
    let mut spawned = Vec::new();
    if mobs.is_empty() {
        return Ok(spawned);
    }
    let xo = chunk.chunk_x * 16;
    let zo = chunk.chunk_z * 16;
    let total: i32 = mobs.iter().map(|entry| entry.weight).sum();
    while random.next_float() < probability {
        // `WeightedList.getRandom`：总权重为 0 时不取数、返回空。
        // `WeightedList.getRandom`: no draw and empty when the total weight is 0.
        if total <= 0 {
            continue;
        }
        let mut pick = random.next_int(total);
        let Some(entry) = mobs.iter().find(|entry| {
            pick -= entry.weight;
            pick < 0
        }) else {
            continue;
        };
        if entry.entity_type != entity_type::STRIDER {
            return Err(format!(
                "world-generation spawning of entity type {} is not ported",
                entry.entity_type
            ));
        }
        let span = entry.max - entry.min + 1;
        let count = if span <= 1 {
            entry.min
        } else {
            entry.min + random.next_int(span)
        };
        let start_x = xo + random.next_int(16);
        let start_z = zo + random.next_int(16);
        let (mut x, mut z) = (start_x, start_z);
        for _ in 0..count {
            let mut success = false;
            let mut attempts = 0;
            while !success && attempts < 4 {
                attempts += 1;
                let y = top_non_colliding_y(chunk, x, z, has_ceiling);
                // `IN_LAVA.isSpawnPositionOk`：世界边界内、这一格的流体是岩浆。
                // `IN_LAVA.isSpawnPositionOk`: inside the border and the fluid is lava.
                if is_lava(chunk.block(x, y, z)) {
                    let facts = &FACTS[entry.entity_type as usize];
                    let width = f64::from(facts.width);
                    let fx = clamp(
                        f64::from(x),
                        f64::from(xo) + width,
                        f64::from(xo) + 16.0 - width,
                    );
                    let fz = clamp(
                        f64::from(z),
                        f64::from(zo) + width,
                        f64::from(zo) + 16.0 - width,
                    );
                    let half = f64::from(facts.width / 2.0);
                    let body = [
                        fx - half,
                        f64::from(y),
                        fz - half,
                        fx + half,
                        f64::from(y) + f64::from(facts.height),
                        fz + half,
                    ];
                    let feet = (fx.floor() as i32, y, fz.floor() as i32);
                    // 碰撞或规则不过时官方直接进下一次、不漂移（字节码跳到计数处）。
                    // A collision or failed rule retries without drifting (vanilla jumps
                    // straight to the attempt counter).
                    if !no_block_collision(chunk, body) || !strider_spawn_rules(chunk, feet) {
                        continue;
                    }
                    {
                        // `create` → `snapTo(x, y, z, nextFloat() * 360, 0)`；炽足兽的
                        // `checkSpawnRules`（走路代价 >= 0）和 `checkSpawnObstruction`
                        // （生成期区域没有实体）恒过。
                        // `checkSpawnRules` (walk target >= 0) and `checkSpawnObstruction`
                        // (no entities in a generation region) always pass for striders.
                        let y_rot = random.next_float() * 360.0;
                        spawned.push(GenerationSpawn {
                            entity_type: entry.entity_type,
                            x: fx,
                            y: f64::from(y),
                            z: fz,
                            y_rot,
                        });
                        success = true;
                    }
                }
                x += random.next_int(5) - random.next_int(5);
                z += random.next_int(5) - random.next_int(5);
                while x < xo || x >= xo + 16 || z < zo || z >= zo + 16 {
                    x = start_x + random.next_int(5) - random.next_int(5);
                    z = start_z + random.next_int(5) - random.next_int(5);
                }
            }
        }
    }
    Ok(spawned)
}

/// `NaturalSpawner.getTopNonCollidingPos`：从高度图起；有天花板的维度先往下穿过实心顶到第一格
/// 空气，再往下落到第一格非空气（最低到 `minY`）。`IN_LAVA.adjustSpawnPosition` 不动位置。
///
/// `NaturalSpawner.getTopNonCollidingPos`: start at the heightmap; with a ceiling, step down
/// through the solid roof to the first air, then down to the first non-air (no lower than
/// `minY`). `IN_LAVA.adjustSpawnPosition` keeps the position.
fn top_non_colliding_y(chunk: &SpawnChunk<'_>, x: i32, z: i32, has_ceiling: bool) -> i32 {
    let mut y = chunk.motion_blocking_no_leaves(x, z);
    if has_ceiling {
        loop {
            y -= 1;
            if is_air(chunk.block(x, y, z)) {
                break;
            }
        }
        loop {
            y -= 1;
            if !is_air(chunk.block(x, y, z)) || y <= chunk.min_y {
                break;
            }
        }
    }
    y
}

/// `Strider.checkStriderSpawnRules`：往上越过岩浆，第一格非岩浆要是空气。
///
/// `Strider.checkStriderSpawnRules`: step up through lava; the first non-lava cell must be air.
fn strider_spawn_rules(chunk: &SpawnChunk<'_>, (x, y, z): (i32, i32, i32)) -> bool {
    let mut y = y;
    loop {
        y += 1;
        if !is_lava(chunk.block(x, y, z)) {
            break;
        }
    }
    is_air(chunk.block(x, y, z))
}

/// `CollisionGetter.noCollision(aabb)` 的方块部分：盒子碰到的每一格的碰撞形状（空上下文）
/// 都不和它重叠。生成期区域里没有实体。
///
/// The block half of `CollisionGetter.noCollision(aabb)`: no collision shape (empty
/// context) of any cell the box touches overlaps it. A generation region has no entities.
fn no_block_collision(chunk: &SpawnChunk<'_>, body: [f64; 6]) -> bool {
    const EPSILON: f64 = 1.0e-7;
    for x in body[0].floor() as i32..=body[3].floor() as i32 {
        for y in body[1].floor() as i32..=body[4].floor() as i32 {
            for z in body[2].floor() as i32..=body[5].floor() as i32 {
                let state = chunk.block(x, y, z);
                for shape in mc_bamboo_data::collision_shape(state) {
                    let (bx, by, bz) = (f64::from(x), f64::from(y), f64::from(z));
                    if shape.max_x + bx - body[0] > EPSILON
                        && body[3] - (shape.min_x + bx) > EPSILON
                        && shape.max_y + by - body[1] > EPSILON
                        && body[4] - (shape.min_y + by) > EPSILON
                        && shape.max_z + bz - body[2] > EPSILON
                        && body[5] - (shape.min_z + bz) > EPSILON
                    {
                        return false;
                    }
                }
            }
        }
    }
    true
}

/// `Mth.clamp(double, double, double)`。
fn clamp(value: f64, min: f64, max: f64) -> f64 {
    if value < min { min } else { value.min(max) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 末地关掉了生成期刷怪：一格方块都不用看就返回空。
    /// The end disables world-generation spawning outright.
    #[test]
    fn the_end_never_spawns() {
        let worldgen = crate::Worldgen::load().expect("worldgen data");
        let generator = Generator::for_dimension(&worldgen, Dimension::End, 1).unwrap();
        let blocks = vec![vec![mc_bamboo_data::state_cell(mc_bamboo_data::blocks::AIR); 256]; 256];
        let chunk = SpawnChunk {
            chunk_x: 100,
            chunk_z: 0,
            min_y: 0,
            blocks: &blocks,
        };
        assert!(
            spawn_original_mobs(&generator, Dimension::End, &chunk)
                .unwrap()
                .is_empty()
        );
    }

    /// 下界岩浆海上：炽足兽落在岩浆面、朝向取装饰随机源。
    /// On a nether lava sea striders land on the lava surface.
    #[test]
    fn striders_land_on_a_lava_sea() {
        let mut blocks =
            vec![vec![mc_bamboo_data::state_cell(mc_bamboo_data::blocks::AIR); 256]; 256];
        for (y, layer) in blocks.iter_mut().enumerate() {
            let state = match y {
                0..=20 | 120..=127 => mc_bamboo_data::blocks::BEDROCK,
                21..=31 => mc_bamboo_data::blocks::LAVA,
                _ => mc_bamboo_data::blocks::AIR,
            };
            layer.fill(mc_bamboo_data::state_cell(state));
        }
        let mobs = [MobSpawnerDef {
            entity_type: entity_type::STRIDER,
            weight: 60,
            min: 1,
            max: 2,
        }];
        let chunk = SpawnChunk {
            chunk_x: 3,
            chunk_z: -2,
            min_y: 0,
            blocks: &blocks,
        };
        let random = WorldgenRandom::new(Random::Legacy(mc_bamboo_blocks::LegacyRandom::new(0)));
        random.set_decoration_seed(7, 48, -32);
        let spawned =
            spawn_mobs_for_chunk_generation(&chunk, &mobs, 1.0 - 1.0e-6, &random, true).unwrap();
        assert!(!spawned.is_empty());
        assert!(spawned.iter().all(|mob| mob.y == 31.0));
    }
}
