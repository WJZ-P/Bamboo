//! 下界 / 末地对拍共用的 Bamboo 侧生成：直接调 `mc-bamboo-worldgen` 的纯函数。
//!
//! 游戏层（`mc-bamboo-game`）现在只有主世界，区块高度、高度图、光照都按
//! `-64..320` 写死，所以 `--dimension nether|end` 的对拍不走游戏流水线，而是用
//! [`Generator::for_dimension`] 跑和游戏同一条「真实服务端路径」：3×3 群系视图、
//! CARVERS、primed 高度图、`applyBiomeDecoration`。接进运行时之后，这些对拍应改成
//! 调游戏侧的同一份代码。
//!
//! Bamboo-side generation shared by the nether / end oracles, calling the
//! `mc-bamboo-worldgen` pure functions directly. The game layer is overworld-only
//! today (chunk height, heightmaps and light hard-code `-64..320`), so the
//! `--dimension nether|end` oracles run the same real-server path through
//! [`Generator::for_dimension`]: the 3×3 biome view, CARVERS, primed heightmaps and
//! `applyBiomeDecoration`. Once dimensions are wired into the runtime these oracles
//! should switch to the game's code.

use std::collections::BTreeMap;

use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer};
use mc_bamboo_data::registries;
use mc_bamboo_game::{
    region::RegionColumn,
    worldgen::{GeneratedChunk, build_region_column},
};
use mc_bamboo_world::{
    MIN_Y, SECTION_COUNT, WORLD_HEIGHT,
    column::{ChunkColumn, ChunkColumnParts},
    light::generate::{GeneratedLight, generate_light_from_layers},
};
use mc_bamboo_worldgen::{
    beardifier::Beardifier,
    chunk::{Generator, Stage},
    dimension::Dimension,
    feature::{FeatureChunks, FeatureResult, Heightmaps, world::prime_heightmaps},
    structure::{
        place_step::{PlaceStats, StructurePlacement},
        processor::ProcessorLists,
        world::StructureWorld,
    },
};

/// 一个 quart 群系段的格子数。 Cells per biome section.
const BIOME_CELLS: usize = 64;

/// 一个区块到 CARVERS 的结果（真实服务端路径）。
///
/// One chunk through CARVERS on the real-server path.
pub struct CarversChunk {
    pub blocks: Vec<Vec<u32>>,
    pub biomes: Vec<Vec<u32>>,
    pub heights: Heightmaps,
    pub post_processing: Vec<(i32, i32, i32)>,
}

/// 生成一个区块到 CARVERS：先建 3×3 群系视图，地表读区块里存的群系格。
///
/// Generate one chunk through CARVERS: build the 3×3 biome view first so the surface
/// reads the stored biome cells.
pub fn carvers_chunk(generator: &Generator<'_>, x: i32, z: i32) -> Result<CarversChunk, String> {
    carvers_chunk_with(generator, x, z, None)
}

/// [`carvers_chunk`] 带上这个区块自己的 `Beardifier`（开结构时官方 `createNoiseChunk`
/// 按本区块的引用造）。
///
/// [`carvers_chunk`] with the chunk's own `Beardifier` (with structures on, vanilla's
/// `createNoiseChunk` builds it from the chunk's references).
pub fn carvers_chunk_with(
    generator: &Generator<'_>,
    x: i32,
    z: i32,
    beardifier: Option<&Beardifier>,
) -> Result<CarversChunk, String> {
    let region = generator.biome_region(x, z)?;
    let terrain = generator.terrain_with_region_and_post_processing(
        x,
        z,
        Stage::Carvers,
        beardifier,
        &region,
    )?;
    let (min_y, height) = generator.level_bounds();
    let heights = prime_heightmaps(&terrain.blocks, min_y, height);
    Ok(CarversChunk {
        blocks: terrain.blocks,
        biomes: region.center().sections().to_vec(),
        heights,
        post_processing: terrain.post_processing,
    })
}

/// 中心加 8 个邻居到 CARVERS，再跑 `applyBiomeDecoration`。`steps` / `allowed` 同
/// [`Generator::features`]。
///
/// The centre and eight neighbours through CARVERS, then `applyBiomeDecoration`;
/// `steps` / `allowed` as in [`Generator::features`].
pub fn features(
    generator: &Generator<'_>,
    x: i32,
    z: i32,
    steps: i32,
    allowed: Option<&[String]>,
) -> Result<FeatureResult, String> {
    let input = feature_input(generator, x, z)?;
    generator.features(&input, steps, allowed)
}

/// 开着结构的 `applyBiomeDecoration`：3×3 每格带自己的 `Beardifier` 跑到 CARVERS，
/// 中心按 `References` 反查起点、每个 step 先放结构件再放地物。`skip_type` 是对拍改坏
/// 确认用的「跳过一种结构类型」。
///
/// `applyBiomeDecoration` with structures: every cell of the 3×3 runs to CARVERS with
/// its own `Beardifier`, the centre resolves its referenced starts and each step places
/// structure pieces before features. `skip_type` drops one structure type for break
/// confirmation.
pub fn features_with_structures(
    world: &StructureWorld<'_>,
    x: i32,
    z: i32,
    steps: i32,
    allowed: Option<&[String]>,
    skip_type: Option<&str>,
) -> Result<(FeatureResult, PlaceStats), String> {
    let generator = world.generator();
    let (min_y, height) = generator.level_bounds();
    let mut blocks = Vec::with_capacity(9);
    let mut biomes = Vec::with_capacity(9);
    let mut heights = Vec::with_capacity(9);
    let mut post_processing = Vec::with_capacity(9);
    for dz in -1..=1 {
        for dx in -1..=1 {
            let beardifier = world.beardifier(x + dx, z + dz)?;
            let chunk = carvers_chunk_with(generator, x + dx, z + dz, beardifier.as_ref())?;
            blocks.push(chunk.blocks);
            biomes.push(chunk.biomes);
            heights.push(chunk.heights);
            post_processing.push(chunk.post_processing);
        }
    }
    let input = FeatureChunks {
        center_x: x,
        center_z: z,
        min_y,
        height,
        blocks: blocks.try_into().map_err(|_| "9 chunks")?,
        biomes: biomes.try_into().map_err(|_| "9 chunks")?,
        heights: heights.try_into().map_err(|_| "9 chunks")?,
        post_processing: post_processing.try_into().map_err(|_| "9 chunks")?,
    };
    let groups = world.placement_groups(x, z)?;
    let lists = processor_lists()?;
    let mut placement =
        StructurePlacement::new(groups.step_structures(), lists.clone(), generator.seed());
    if let Some(skip) = skip_type {
        placement.skip_type(skip);
    }
    let (result, stats) =
        generator.features_with_structures(&input, steps, allowed, Some(&placement))?;
    Ok((result, stats.unwrap_or_default()))
}

/// `processor_list` 注册表，全进程解析一次。
/// The `processor_list` registry, parsed once per process.
fn processor_lists() -> Result<&'static ProcessorLists, String> {
    static LISTS: std::sync::OnceLock<Result<ProcessorLists, String>> = std::sync::OnceLock::new();
    LISTS
        .get_or_init(|| {
            let worldgen = mc_bamboo_worldgen::Worldgen::shared()?;
            ProcessorLists::parse(
                worldgen
                    .raw()
                    .get("processor_list")
                    .ok_or("missing processor_list")?,
            )
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// `applyBiomeDecoration` 的输入：9 个 CARVERS 区块（`dz` 外、`dx` 内）。
///
/// The `applyBiomeDecoration` input: nine CARVERS chunks (`dz` outer, `dx` inner).
pub fn feature_input(generator: &Generator<'_>, x: i32, z: i32) -> Result<FeatureChunks, String> {
    let (min_y, height) = generator.level_bounds();
    let mut blocks = Vec::with_capacity(9);
    let mut biomes = Vec::with_capacity(9);
    let mut heights = Vec::with_capacity(9);
    let mut post_processing = Vec::with_capacity(9);
    for dz in -1..=1 {
        for dx in -1..=1 {
            let chunk = carvers_chunk(generator, x + dx, z + dz)?;
            blocks.push(chunk.blocks);
            biomes.push(chunk.biomes);
            heights.push(chunk.heights);
            post_processing.push(chunk.post_processing);
        }
    }
    Ok(FeatureChunks {
        center_x: x,
        center_z: z,
        min_y,
        height,
        blocks: blocks.try_into().map_err(|_| "9 chunks")?,
        biomes: biomes.try_into().map_err(|_| "9 chunks")?,
        heights: heights.try_into().map_err(|_| "9 chunks")?,
        post_processing: post_processing.try_into().map_err(|_| "9 chunks")?,
    })
}

/// 中心 3×3 跑完 FEATURES 的方块：25 个来源中心各在干净的 3×3 CARVERS 上跑一次
/// `applyBiomeDecoration`，记下它写进中心 3×3 每格的变化，再按游戏完工组装的固定先后
/// （目标自己最先，其余 slot 升序，同格先写的赢）落到干净地形上。和
/// `ChunkgenOracle.writeLightPipeline` 同一个口径。
///
/// The centre 3×3 after FEATURES: each of the 25 source centres runs
/// `applyBiomeDecoration` on a clean 3×3 of CARVERS chunks, its changes to the centre
/// 3×3 are recorded, then applied over the clean terrain in the game's fixed assembly
/// order (the target first, then ascending slots, first writer wins), exactly like
/// `ChunkgenOracle.writeLightPipeline`.
pub fn post_features_3x3(
    generator: &Generator<'_>,
    x: i32,
    z: i32,
) -> Result<Vec<Vec<Vec<u32>>>, String> {
    const RADIUS: i32 = 3;
    const SIZE: i32 = RADIUS * 2 + 1;
    let (min_y, height) = generator.level_bounds();
    let mut area = Vec::with_capacity((SIZE * SIZE) as usize);
    for dz in -RADIUS..=RADIUS {
        for dx in -RADIUS..=RADIUS {
            area.push(carvers_chunk(generator, x + dx, z + dz)?);
        }
    }
    let at = |dx: i32, dz: i32| ((dz + RADIUS) * SIZE + dx + RADIUS) as usize;
    // [目标][来源 slot] → (层, 格, 状态)。
    // [target][source slot] → (layer, cell, state).
    let mut writes: Vec<Vec<Vec<(usize, usize, u32)>>> = vec![vec![Vec::new(); 9]; 9];
    for sz in -2..=2 {
        for sx in -2..=2 {
            let mut blocks = Vec::with_capacity(9);
            let mut biomes = Vec::with_capacity(9);
            let mut heights = Vec::with_capacity(9);
            let mut post = Vec::with_capacity(9);
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let chunk = &area[at(sx + dx, sz + dz)];
                    blocks.push(chunk.blocks.clone());
                    biomes.push(chunk.biomes.clone());
                    heights.push(chunk.heights);
                    post.push(chunk.post_processing.clone());
                }
            }
            let input = FeatureChunks {
                center_x: x + sx,
                center_z: z + sz,
                min_y,
                height,
                blocks: blocks.try_into().map_err(|_| "9 chunks")?,
                biomes: biomes.try_into().map_err(|_| "9 chunks")?,
                heights: heights.try_into().map_err(|_| "9 chunks")?,
                post_processing: post.try_into().map_err(|_| "9 chunks")?,
            };
            let result = generator.features(&input, (1 << 11) - 1, None)?;
            if result.unsupported {
                return Err(format!(
                    "source ({},{}) reported unsupported features",
                    x + sx,
                    z + sz
                ));
            }
            for (view, after) in result.blocks.iter().enumerate() {
                let tdx = sx + view as i32 % 3 - 1;
                let tdz = sz + view as i32 / 3 - 1;
                if tdx.abs() > 1 || tdz.abs() > 1 {
                    continue;
                }
                let target = ((tdz + 1) * 3 + tdx + 1) as usize;
                let slot = ((sz - tdz + 1) * 3 + (sx - tdx + 1)) as usize;
                let clean = &area[at(tdx, tdz)].blocks;
                for (layer, (after, before)) in after.iter().zip(clean).enumerate() {
                    for (cell, (&after, &before)) in after.iter().zip(before).enumerate() {
                        if after != before {
                            writes[target][slot].push((layer, cell, after));
                        }
                    }
                }
            }
        }
    }
    let mut out = Vec::with_capacity(9);
    for (target, slots) in writes.iter().enumerate() {
        let tdx = target as i32 % 3 - 1;
        let tdz = target as i32 / 3 - 1;
        let mut blocks = area[at(tdx, tdz)].blocks.clone();
        // 反向应用，让「中心 4 最先，其余 slot 升序」的先写者留下。
        // Apply in reverse so the first writer (centre 4, then ascending slots) stays.
        for slot in [8, 7, 6, 5, 3, 2, 1, 0, 4] {
            for &(layer, cell, state) in &slots[slot] {
                blocks[layer][cell] = state;
            }
        }
        out.push(blocks);
    }
    Ok(out)
}

/// 一个来源中心在干净 3×3 上跑 FEATURES 时写进目标区块的东西。
///
/// What one source centre writes into the target chunk when it runs FEATURES on a
/// clean 3×3.
pub struct SourceWrites {
    /// 世界坐标和最终状态，每格一条。目标自己只记真正变了的格；邻居记所有
    /// `setBlock` 过的格（和 `ChunkgenOracle.writeIsolatedFeatures` 的口径一致）。
    ///
    /// World positions with their final state, one per cell. The target itself lists
    /// only changed cells; neighbours list every cell they `setBlock` (the
    /// `ChunkgenOracle.writeIsolatedFeatures` convention).
    pub writes: Vec<(i32, i32, i32, u32)>,
    /// 新记进目标区块的 `PostProcessing`，按调用顺序。
    /// New `PostProcessing` marks in the target, in call order.
    pub marks: Vec<(i32, i32, i32)>,
    /// 写进目标区块的方块实体。 Block entities written into the target.
    pub block_entities: Vec<((i32, i32, i32), mc_bamboo_nbt::Tag)>,
}

/// 目标区块的 9 个来源（下标 `(dz+1)*3 + (dx+1)`，来源相对目标的偏移）各在干净的
/// 3×3 CARVERS 上跑一遍 `applyBiomeDecoration`，收集写进目标的东西。
///
/// Run `applyBiomeDecoration` for each of the target's 9 sources (index
/// `(dz+1)*3 + (dx+1)`, the source's offset from the target) on a clean 3×3 of
/// CARVERS chunks and collect what lands in the target.
pub fn source_writes_into(
    generator: &Generator<'_>,
    x: i32,
    z: i32,
) -> Result<Vec<SourceWrites>, String> {
    let clean = carvers_chunk(generator, x, z)?.blocks;
    let (min_y, _) = generator.level_bounds();
    let mut out = Vec::with_capacity(9);
    for slot in 0..9_i32 {
        let (sdx, sdz) = (slot % 3 - 1, slot / 3 - 1);
        let input = feature_input(generator, x + sdx, z + sdz)?;
        let input_marks: usize = input.post_processing.iter().map(Vec::len).sum();
        let result = generator.features(&input, (1 << 11) - 1, None)?;
        if result.unsupported {
            return Err(format!(
                "source ({},{}) reported unsupported features",
                x + sdx,
                z + sdz
            ));
        }
        // 目标在这个来源的 3×3 里的下标。 The target's index in this source's 3×3.
        let view = ((1 - sdz) * 3 + (1 - sdx)) as usize;
        let in_target = |wx: i32, wz: i32| wx >> 4 == x && wz >> 4 == z;
        let writes = if slot == 4 {
            let mut writes = Vec::new();
            for (layer, (after, before)) in result.blocks[view].iter().zip(&clean).enumerate() {
                for (cell, (&after, &before)) in after.iter().zip(before).enumerate() {
                    if after != before {
                        writes.push((
                            x * 16 + (cell / 16) as i32,
                            min_y + layer as i32,
                            z * 16 + (cell % 16) as i32,
                            after,
                        ));
                    }
                }
            }
            writes
        } else {
            let mut last: BTreeMap<(i32, i32, i32), u32> = BTreeMap::new();
            for &(wx, wy, wz, state) in &result.deltas[view] {
                last.insert((wx, wy, wz), state);
            }
            last.into_iter()
                .map(|((wx, wy, wz), state)| (wx, wy, wz, state))
                .collect()
        };
        let marks = result.post_processing[input_marks..]
            .iter()
            .copied()
            .filter(|&(wx, _, wz)| in_target(wx, wz))
            .collect();
        let block_entities = result
            .block_entities
            .iter()
            .filter(|((wx, _, wz), _)| in_target(*wx, *wz))
            .cloned()
            .collect();
        out.push(SourceWrites {
            writes,
            marks,
            block_entities,
        });
    }
    Ok(out)
}

/// 六张高度图的逐列 `getFirstAvailable`，下标按官方 `Heightmap.getIndex(x, z) = x + z*16`。
///
/// The six heightmaps' per-column `getFirstAvailable`, indexed like vanilla
/// `Heightmap.getIndex(x, z) = x + z*16`.
pub fn heightmap_columns(heights: &Heightmaps) -> BTreeMap<&'static str, Vec<i32>> {
    let maps: [(&'static str, &[i32; 256]); 6] = [
        ("WORLD_SURFACE_WG", &heights.world_surface_wg),
        ("WORLD_SURFACE", &heights.world_surface),
        ("OCEAN_FLOOR_WG", &heights.ocean_floor_wg),
        ("OCEAN_FLOOR", &heights.ocean_floor),
        ("MOTION_BLOCKING", &heights.motion_blocking),
        (
            "MOTION_BLOCKING_NO_LEAVES",
            &heights.motion_blocking_no_leaves,
        ),
    ];
    maps.into_iter()
        .map(|(key, map)| {
            let mut columns = vec![0; 256];
            for x in 0..16 {
                for z in 0..16 {
                    // `Heightmaps` 存最高那格的 y（下标 `x*16+z`），`getFirstAvailable` 是 y+1。
                    // `Heightmaps` holds the top cell's y (index `x*16+z`);
                    // `getFirstAvailable` is y + 1.
                    columns[x + z * 16] = map[x * 16 + z] + 1;
                }
            }
            (key, columns)
        })
        .collect()
}

/// 四张 FINAL 高度图存档用的打包位流：`SimpleBitStorage`，每格
/// `ceillog2(height + 1)` 位，存 `getFirstAvailable - minY`，一个 long 里放
/// `64 / bits` 格（不跨 long）。
///
/// The saved packed words of the four FINAL heightmaps: a `SimpleBitStorage` with
/// `ceillog2(height + 1)` bits per cell holding `getFirstAvailable - minY`, `64 / bits`
/// cells per long (never straddling).
pub fn final_heightmap_words(
    heights: &Heightmaps,
    min_y: i32,
    height: i32,
) -> BTreeMap<&'static str, Vec<u64>> {
    let bits = 32 - (height as u32).leading_zeros();
    let per_long = (64 / bits) as usize;
    let columns = heightmap_columns(heights);
    [
        "WORLD_SURFACE",
        "OCEAN_FLOOR",
        "MOTION_BLOCKING",
        "MOTION_BLOCKING_NO_LEAVES",
    ]
    .into_iter()
    .map(|key| {
        let mut words = vec![0_u64; 256_usize.div_ceil(per_long)];
        for (index, &value) in columns[key].iter().enumerate() {
            let stored = (value - min_y) as u64;
            words[index / per_long] |= stored << ((index % per_long) as u32 * bits);
        }
        (key, words)
    })
    .collect()
}

/// 按维度的 `DimensionType` 核对 Java header 里的区块高度。
///
/// Check the Java header's chunk height against the dimension's `DimensionType`.
pub fn check_level_height(
    dimension: Dimension,
    level_min_y: Option<i64>,
    level_height: Option<i64>,
) -> Result<(), String> {
    let kind = dimension.dimension_type();
    let ours = (Some(i64::from(kind.min_y)), Some(i64::from(kind.height)));
    if (level_min_y, level_height) != ours {
        return Err(format!(
            "{} chunk height: official {level_min_y:?}/{level_height:?}, bamboo {}/{}",
            dimension.name(),
            kind.min_y,
            kind.height
        ));
    }
    Ok(())
}

/// 群系预设在 header 里的写法：下界多噪声预设，末地写 `minecraft:the_end`。
///
/// The header's preset name: the nether multi-noise preset, `minecraft:the_end` for
/// the end.
pub fn header_preset(dimension: Dimension) -> &'static str {
    match dimension {
        Dimension::Overworld => "minecraft:overworld",
        Dimension::Nether => "minecraft:nether",
        Dimension::End => "minecraft:the_end",
    }
}

/// 下界 / 末地的生成期光照：区块（`0..256`）底对齐垫进主世界光引擎的 `-64..320` 帧，
/// 上面补空气（地物不会在那么高的地方放光源，光走不过 15 格），算完只取下面那一截；
/// 没有天空光的维度天空光整列为 0（官方 `LevelLightEngine` 的天空光引擎是 null）。
///
/// Nether / end generation light: the chunk (`0..256`) is bottom-aligned inside the
/// overworld light engine's `-64..320` frame with air above (no feature puts a light
/// source that high and light travels at most 15 blocks), and only the lower slice is
/// read back. Without sky light the sky layer is all 0 (vanilla's sky engine is null).
pub fn dimension_light(
    dimension: mc_bamboo_worldgen::dimension::Dimension,
    x: i32,
    z: i32,
    blocks: &[Vec<Vec<u32>>],
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let kind = dimension.dimension_type();
    if kind.height > WORLD_HEIGHT {
        return Err(format!(
            "{} is taller than the light frame",
            dimension.name()
        ));
    }
    let pad = |layers: &[Vec<u32>]| -> Vec<Vec<u32>> {
        let mut padded = layers.to_vec();
        padded.resize_with(WORLD_HEIGHT as usize, || {
            vec![mc_bamboo_data::blocks::AIR; 256]
        });
        padded
    };
    let padded: Vec<Vec<Vec<u32>>> = blocks.iter().map(|layers| pad(layers)).collect();
    let columns: Vec<(ChunkPos, &[Vec<u32>])> = padded
        .iter()
        .enumerate()
        .map(|(grid, layers)| {
            let dz = grid as i32 / 3 - 1;
            let dx = grid as i32 % 3 - 1;
            (ChunkPos::new(x + dx, z + dz), layers.as_slice())
        })
        .collect();
    let light = generate_light_from_layers(ChunkPos::new(x, z), &columns)
        .map_err(|error| format!("{} ({x},{z}): engine: {error}", dimension.name()))?;
    let center = GeneratedChunk {
        blocks: padded[4].clone(),
        biomes: vec![vec![registries::biome::PLAINS as u32; BIOME_CELLS]; SECTION_COUNT],
        heightmaps: Default::default(),
        post_processing: Vec::new(),
        block_entities: Vec::new(),
        entities: Vec::new(),
    };
    let region = build_region_column(&center)
        .map_err(|error| format!("{} ({x},{z}): column: {error}", dimension.name()))?;
    let (mut sky, mut block) = light_cells(&region, &light)?;
    let cells = kind.height as usize * 256;
    sky.truncate(cells);
    block.truncate(cells);
    if !kind.has_skylight {
        sky.fill(0);
    }
    Ok((sky, block))
}

/// 把 `GeneratedLight` 装进真正的 `ChunkColumn`（走官方 `None` 段天空光回退），
/// 读出整柱逐格天空光 / 方块光（主世界帧，`y` 从 `MIN_Y` 起）。
///
/// Install `GeneratedLight` into a real `ChunkColumn` (vanilla's `None`-section sky
/// fallback) and read the whole column's per-cell sky / block light (overworld frame,
/// `y` from `MIN_Y`).
fn light_cells(
    center: &RegionColumn,
    light: &GeneratedLight,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut parts = ChunkColumnParts::read_from(center.parts().column);
    parts.light = [light.sky.clone(), light.block.clone()];
    parts.light_on = true;
    let column = ChunkColumn::from_parts(parts)
        .map_err(|error| format!("cannot install generated light: {error}"))?;
    let cells = WORLD_HEIGHT as usize * 256;
    let mut sky = Vec::with_capacity(cells);
    let mut block = Vec::with_capacity(cells);
    for y in MIN_Y..MIN_Y + WORLD_HEIGHT {
        for x in 0..16 {
            for z in 0..16 {
                let at = BlockPos::new(x, y, z);
                sky.push(column.light_value(LightLayer::Sky, at));
                block.push(column.light_value(LightLayer::Block, at));
            }
        }
    }
    Ok((sky, block))
}

/// `dimension-starts --dimension nether|end --seeds A,B --radius R [--center X,Z] [--out PATH]
/// [--per-start N]`：
/// 列出下界 / 末地 `[-R, R]²` 区块里的全部结构起点，并把每个起点碰到的区块挑几个写进
/// `--chunks-file` 能读的 `seed cx cz` 文件，给 `gen-world --structures` 定点对拍。
///
/// List every structure start in the `[-R, R]²` chunks of the nether / end and write a
/// few chunks touched by each start to a `seed cx cz` file readable by `--chunks-file`,
/// so `gen-world --structures` can target them.
pub fn starts_cli(options: &[&str]) -> Result<(), String> {
    let mut dimension = Dimension::Nether;
    let mut seeds: Vec<i64> = vec![0];
    let mut radius = 16;
    let mut out: Option<String> = None;
    let mut per_start = 3_usize;
    let mut center = (0, 0);
    let mut index = 0;
    while index < options.len() {
        let value = options.get(index + 1).copied();
        match (options[index], value) {
            ("--dimension", Some(value)) => {
                dimension =
                    Dimension::parse(value).ok_or_else(|| format!("unknown dimension {value}"))?;
            }
            ("--seeds", Some(value)) => {
                seeds = value
                    .split(',')
                    .map(|seed| seed.trim().parse::<i64>().map_err(|e| e.to_string()))
                    .collect::<Result<_, _>>()?;
            }
            ("--radius", Some(value)) => radius = value.parse().map_err(|_| "bad --radius")?,
            ("--out", Some(value)) => out = Some(value.to_owned()),
            ("--center", Some(value)) => {
                let (x, z) = value.split_once(',').ok_or("--center needs X,Z")?;
                center = (
                    x.trim().parse().map_err(|_| "bad --center")?,
                    z.trim().parse().map_err(|_| "bad --center")?,
                );
            }
            ("--per-start", Some(value)) => {
                per_start = value.parse().map_err(|_| "bad --per-start")?;
            }
            (other, _) => return Err(format!("unknown dimension-starts option {other}")),
        }
        index += 2;
    }
    let worldgen = mc_bamboo_worldgen::Worldgen::shared()?;
    let mut lines = Vec::new();
    for &seed in &seeds {
        let generator = Generator::for_dimension(worldgen, dimension, seed)?;
        let world = StructureWorld::new(worldgen, &generator, dimension)?;
        if std::env::var_os("DIMENSION_STARTS_DEBUG").is_some() {
            let names: Vec<&str> = world
                .state()
                .sets
                .sets()
                .iter()
                .map(|set| set.name.as_str())
                .collect();
            println!("seed {seed}: structure sets {names:?}");
            for cx in center.0 - radius..=center.0 + radius {
                for cz in center.1 - radius..=center.1 + radius {
                    for set in world.state().sets.sets().iter() {
                        if world
                            .state()
                            .sets
                            .is_structure_chunk(&set.name, seed, cx, cz)
                        {
                            let x = cx * 16 + 7;
                            let z = cz * 16 + 7;
                            let height = generator.first_occupied_height(x, z)?;
                            let names = generator.column_biome_names(x >> 2, z >> 2, -1, 63)?;
                            println!(
                                "  candidate {} ({cx},{cz}) height {height} biomes {:?}",
                                set.name,
                                names.first()
                            );
                        }
                    }
                }
            }
        }
        for cx in center.0 - radius..=center.0 + radius {
            for cz in center.1 - radius..=center.1 + radius {
                let starts = world.starts(cx, cz)?;
                for (name, start) in &starts.by_structure {
                    let bb = start.bounding_box();
                    let pieces = match &start.pieces {
                        mc_bamboo_worldgen::structure::pipeline::StartPieces::Layout(p) => p.len(),
                        mc_bamboo_worldgen::structure::pipeline::StartPieces::Jigsaw(p) => p.len(),
                        mc_bamboo_worldgen::structure::pipeline::StartPieces::Sparse(p) => p.len(),
                    };
                    println!(
                        "{seed} {cx} {cz} {name} pieces={pieces} bb={},{},{}..{},{},{}",
                        bb.min_x, bb.min_y, bb.min_z, bb.max_x, bb.max_y, bb.max_z
                    );
                    // 起点区块本身 + 包围盒里均匀挑几个区块。
                    // The start chunk itself plus a few evenly spread chunks in the box.
                    let mut picks = vec![(cx, cz)];
                    let (x0, x1) = (bb.min_x >> 4, bb.max_x >> 4);
                    let (z0, z1) = (bb.min_z >> 4, bb.max_z >> 4);
                    for k in 1..per_start {
                        let t = k as i32;
                        let n = per_start as i32;
                        picks.push((x0 + (x1 - x0) * t / n, z0 + (z1 - z0) * (n - t) / n));
                    }
                    for (px, pz) in picks {
                        let line = format!("{seed} {px} {pz}");
                        if !lines.contains(&line) {
                            lines.push(line);
                        }
                    }
                }
            }
        }
    }
    if let Some(path) = out {
        std::fs::write(&path, lines.join("\n") + "\n")
            .map_err(|error| format!("cannot write {path}: {error}"))?;
        println!("wrote {} chunks to {path}", lines.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 256 格高的区块每格 9 位，一个 long 放 7 格，共 37 个 long。
    /// A 256-tall chunk packs 9 bits per cell, 7 cells per long, 37 longs.
    #[test]
    fn packs_nine_bit_heightmaps() {
        let heights = Heightmaps::new(0);
        let words = final_heightmap_words(&heights, 0, 256);
        assert_eq!(words["WORLD_SURFACE"].len(), 37);
        assert!(words["WORLD_SURFACE"].iter().all(|&word| word == 0));
    }
}
