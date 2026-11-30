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

use mc_bamboo_worldgen::{
    chunk::{Generator, Stage},
    dimension::Dimension,
    feature::{FeatureChunks, FeatureResult, Heightmaps, world::prime_heightmaps},
};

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
    let region = generator.biome_region(x, z)?;
    let terrain =
        generator.terrain_with_region_and_post_processing(x, z, Stage::Carvers, None, &region)?;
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
