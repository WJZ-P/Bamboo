//! 地形缓存冷层用的调色板压缩：一条 CARVERS 地形 218 112 B → 约 20 KiB。
//!
//! 和官方 `PalettedContainer` 同一个思路，但不受存档 / 协议格式约束（这份数据
//! 只活在内存里）：方块按 16 层一段切成 24 段，每段一张调色板 + 每格
//! `ceil(log2(调色板长度))` 位的紧排索引，只有一种方块的段 0 位。群系、高度图、
//! `PostProcessing`、方块实体很小，原样留着。解码结果和原始地形逐格相同（有测试）。
//!
//! 实测（`examples/terrain_compact_bench.rs`，`performance-optimizations.md`
//! 第 23 节）：压缩 20 倍，编码约 130 µs，解码约 57 µs。
//!
//! Palette compression for the terrain cache's cold tier: one CARVERS entry
//! shrinks from 218 112 B to about 20 KiB. Same idea as vanilla's
//! `PalettedContainer` without the save / wire format constraints (this data only
//! lives in memory): 24 sections of 16 layers, each a palette plus tightly packed
//! `ceil(log2(palette len))`-bit indices, 0 bits for a uniform section. Biomes,
//! heightmaps, `PostProcessing` and block entities are small and kept as they are. Decoding
//! returns exactly the original terrain (tested). Measured: 20x smaller, about
//! 130 µs to encode and 57 µs to decode.

use std::collections::HashMap;

use crate::worldgen::{GeneratedChunk, generated_chunk_heap_bytes};

const LAYERS_PER_SECTION: usize = 16;
const CELLS_PER_LAYER: usize = 256;
const CELLS_PER_SECTION: usize = LAYERS_PER_SECTION * CELLS_PER_LAYER;

/// 一段 16 层：调色板 + 紧排索引。
/// One 16-layer section: a palette and packed indices.
struct CompactSection {
    palette: Vec<u16>,
    bits: u32,
    data: Vec<u64>,
}

/// 一条压缩后的地形；方块以外的部分放在 `rest` 里原样保留（它的 `blocks` 是空的）。
///
/// One compacted terrain entry; everything but the blocks is kept as is in
/// `rest` (whose `blocks` is empty).
pub struct CompactTerrain {
    sections: Vec<CompactSection>,
    /// 原始地形一共多少层（最后一段可以不满 16 层）。
    /// Total layer count of the original (the last section may be short).
    layers: usize,
    rest: GeneratedChunk,
}

/// 能区分 `palette_len` 种方块的最少位数。
/// Fewest bits that tell `palette_len` states apart.
fn bits_for(palette_len: usize) -> u32 {
    if palette_len <= 1 {
        0
    } else {
        usize::BITS - (palette_len - 1).leading_zeros()
    }
}

/// 调色板不超过这么多项时逐项比对；地形的一段通常只有几种方块，超过了才建哈希表。
/// Palettes up to this size are searched linearly; a terrain section usually has a
/// handful of states, and only larger palettes get a hash table.
const LINEAR_PALETTE: usize = 16;

/// 一行里是不是每一格都是 `state`。按位或起来再比，编译器能成批比较。
/// Whether every cell of a row is `state`. Folding the differences lets the
/// compiler compare in batches.
fn row_is(row: &[u16], state: u16) -> bool {
    row.iter()
        .fold(0, |difference, &cell| difference | (cell ^ state))
        == 0
}

/// 给一段的每一格找调色板下标，顺手建出调色板（按第一次出现的先后）。
/// Find every cell's palette index, building the palette in first-seen order.
fn palette_indices(layers: &[Vec<u16>]) -> (Vec<u16>, Vec<u32>) {
    let mut palette: Vec<u16> = Vec::new();
    let mut lookup: Option<HashMap<u16, u32>> = None;
    let mut indices = Vec::with_capacity(CELLS_PER_SECTION);
    // 上一格的（状态, 下标）；用 `Option` 而不是哨兵值，任何 `u16` 状态都合法。
    // The previous cell's (state, index); an `Option` rather than a sentinel so
    // every `u16` state is valid.
    let mut last: Option<(u16, u32)> = None;
    for layer in layers {
        // 整层都是上一格那种方块：一次写满这一层。
        // A layer made of the previous cell's state is written in one go.
        if let Some((previous, index)) = last
            && row_is(layer, previous)
        {
            indices.resize(indices.len() + layer.len(), index);
            continue;
        }
        for &state in layer {
            // 相邻格大多相同：先比上一格，省一次查找。
            // Neighboring cells mostly repeat: compare with the previous one first.
            let index = match last {
                Some((previous, index)) if previous == state => index,
                _ => {
                    let known = match &lookup {
                        Some(lookup) => lookup.get(&state).copied(),
                        None => palette
                            .iter()
                            .position(|&entry| entry == state)
                            .map(|index| index as u32),
                    };
                    let index = known.unwrap_or_else(|| {
                        let index = palette.len() as u32;
                        palette.push(state);
                        if let Some(lookup) = &mut lookup {
                            lookup.insert(state, index);
                        } else if palette.len() > LINEAR_PALETTE {
                            lookup = Some(
                                palette
                                    .iter()
                                    .enumerate()
                                    .map(|(index, &entry)| (entry, index as u32))
                                    .collect(),
                            );
                        }
                        index
                    });
                    last = Some((state, index));
                    index
                }
            };
            indices.push(index);
        }
    }
    (palette, indices)
}

fn encode_section(layers: &[Vec<u16>]) -> CompactSection {
    // 整段只有一种方块（地表以上的空气段、深处的实心段）：不建索引。
    // A section of one state (air above the surface, solid rock below) needs no
    // indices.
    if let Some(&first) = layers.first().and_then(|layer| layer.first())
        && layers.iter().all(|layer| row_is(layer, first))
    {
        return CompactSection {
            palette: vec![first],
            bits: 0,
            data: Vec::new(),
        };
    }
    let (palette, indices) = palette_indices(layers);
    let bits = bits_for(palette.len());
    let width = bits as usize;
    let mut data = Vec::with_capacity((indices.len() * width).div_ceil(64));
    if bits > 0 {
        // 从低位往高位排，攒满 64 位写出一个字；跨字的那一项把高位留给下一个字。
        // Fill from the low bits and emit each full word; an index straddling two
        // words leaves its high bits to the next one.
        let mut word = 0_u64;
        let mut filled = 0_usize;
        for &index in &indices {
            let index = u64::from(index);
            word |= index << filled;
            filled += width;
            if filled >= 64 {
                data.push(word);
                filled -= 64;
                word = if filled == 0 {
                    0
                } else {
                    index >> (width - filled)
                };
            }
        }
        if filled > 0 {
            data.push(word);
        }
    }
    CompactSection {
        palette,
        bits,
        data,
    }
}

/// 解出一段里的第 `layer` 层（256 格）。
/// Decode layer `layer` (256 cells) of a section.
fn decode_layer(section: &CompactSection, layer: usize) -> Vec<u16> {
    let width = section.bits as usize;
    if width == 0 {
        return vec![section.palette[0]; CELLS_PER_LAYER];
    }
    let mask = (1_u64 << width) - 1;
    let mut cells = Vec::with_capacity(CELLS_PER_LAYER);
    let start = layer * CELLS_PER_LAYER * width;
    // `word` 的低 `available` 位是还没用掉的，其余是 0。
    // The low `available` bits of `word` are unread; the rest are zero.
    let mut next = start / 64;
    let mut word = section.data[next] >> (start % 64);
    let mut available = 64 - start % 64;
    for _ in 0..CELLS_PER_LAYER {
        let index = if available >= width {
            let index = word;
            word >>= width;
            available -= width;
            index
        } else {
            next += 1;
            let following = section.data[next];
            let index = word | (following << available);
            word = following >> (width - available);
            available += 64 - width;
            index
        };
        cells.push(section.palette[(index & mask) as usize]);
    }
    cells
}

impl CompactTerrain {
    /// 压缩一条地形。
    /// Compact one terrain entry.
    pub fn encode(chunk: &GeneratedChunk) -> Self {
        Self {
            sections: chunk
                .blocks
                .chunks(LAYERS_PER_SECTION)
                .map(encode_section)
                .collect(),
            layers: chunk.blocks.len(),
            rest: GeneratedChunk {
                dimension: chunk.dimension,
                blocks: Vec::new(),
                biomes: chunk.biomes.clone(),
                heightmaps: chunk.heightmaps.clone(),
                post_processing: chunk.post_processing.clone(),
                block_entities: chunk.block_entities.clone(),
                entities: chunk.entities.clone(),
                entity_tags: chunk.entity_tags.clone(),
                ticks: chunk.ticks.clone(),
            },
        }
    }

    /// 还原出和压缩前逐格相同的地形。
    /// Rebuild terrain identical to what was encoded.
    pub fn decode(&self) -> GeneratedChunk {
        let mut blocks = Vec::with_capacity(self.layers);
        for section in &self.sections {
            let layers = LAYERS_PER_SECTION.min(self.layers - blocks.len());
            blocks.extend((0..layers).map(|layer| decode_layer(section, layer)));
        }
        GeneratedChunk {
            dimension: self.rest.dimension,
            blocks,
            biomes: self.rest.biomes.clone(),
            heightmaps: self.rest.heightmaps.clone(),
            post_processing: self.rest.post_processing.clone(),
            block_entities: self.rest.block_entities.clone(),
            entities: self.rest.entities.clone(),
            entity_tags: self.rest.entity_tags.clone(),
            ticks: self.rest.ticks.clone(),
        }
    }

    /// 这条压缩地形占的堆字节数（各 `Vec` 的容量相加）。
    /// Heap bytes held by this entry (sum of each `Vec`'s capacity).
    pub fn heap_bytes(&self) -> usize {
        let sections: usize = self
            .sections
            .iter()
            .map(|section| {
                section.palette.capacity() * size_of::<u16>()
                    + section.data.capacity() * size_of::<u64>()
            })
            .sum();
        sections
            + self.sections.capacity() * size_of::<CompactSection>()
            + generated_chunk_heap_bytes(&self.rest)
            + self.rest.post_processing.capacity() * size_of::<(i32, i32, i32)>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_options::{LevelType, WorldGenConfig};

    #[test]
    fn bits_cover_the_palette() {
        assert_eq!(bits_for(0), 0);
        assert_eq!(bits_for(1), 0);
        assert_eq!(bits_for(2), 1);
        assert_eq!(bits_for(3), 2);
        assert_eq!(bits_for(16), 4);
        assert_eq!(bits_for(17), 5);
        assert_eq!(bits_for(4096), 12);
    }

    /// 每格都不同的一段要 12 位，索引会跨 64 位字的边界。
    /// A section of all-different cells needs 12 bits, so indices straddle words.
    #[test]
    fn a_section_of_distinct_states_round_trips() {
        let layers: Vec<Vec<u16>> = (0..LAYERS_PER_SECTION as u16)
            .map(|y| {
                (0..CELLS_PER_LAYER as u16)
                    .map(|c| y * 1000 + c * 7 + 3)
                    .collect()
            })
            .collect();
        let section = encode_section(&layers);
        assert_eq!(section.bits, 12);
        for (y, layer) in layers.iter().enumerate() {
            assert_eq!(&decode_layer(&section, y), layer);
        }
    }

    /// 第一格就是 `u16::MAX` 的段也要拿到自己的调色板下标。
    /// A section whose first cell is `u16::MAX` still gets its own palette entry.
    #[test]
    fn a_max_state_first_cell_round_trips() {
        let mut layers = vec![vec![7_u16; CELLS_PER_LAYER]; LAYERS_PER_SECTION];
        layers[0][0] = u16::MAX;
        let section = encode_section(&layers);
        assert_eq!(section.palette, vec![u16::MAX, 7]);
        for (y, layer) in layers.iter().enumerate() {
            assert_eq!(&decode_layer(&section, y), layer);
        }
    }

    /// 新旧两种排法逐字相同：各种位宽、整层相同的层、调色板长到要建哈希表的段。
    /// The streamed packing equals the per-cell layout for every width, with
    /// uniform layers and with palettes large enough to need the hash table.
    #[test]
    fn packed_words_match_the_per_cell_layout() {
        for states in [1_u16, 2, 3, 5, 16, 17, 33, 300, 4096] {
            let mut layers = vec![vec![0_u16; CELLS_PER_LAYER]; LAYERS_PER_SECTION];
            let mut seed = 0x2545_f491_4f6c_dd1d_u64 ^ u64::from(states);
            for (y, layer) in layers.iter_mut().enumerate() {
                for (cell, state) in layer.iter_mut().enumerate() {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    // 第 3、4 层整层同一种，其余按伪随机取。
                    // Layers 3 and 4 are uniform, the others pseudo-random.
                    *state = if y == 3 || y == 4 {
                        7 % states
                    } else if states == 4096 {
                        (y * CELLS_PER_LAYER + cell) as u16
                    } else {
                        (seed % u64::from(states)) as u16
                    } * 13
                        + 5;
                }
            }
            let section = encode_section(&layers);
            let mut palette: Vec<u16> = Vec::new();
            let mut expected =
                vec![0_u64; (CELLS_PER_SECTION * section.bits as usize).div_ceil(64)];
            let width = section.bits as usize;
            for (cell, &state) in layers.iter().flatten().enumerate() {
                let index = palette
                    .iter()
                    .position(|&entry| entry == state)
                    .unwrap_or_else(|| {
                        palette.push(state);
                        palette.len() - 1
                    }) as u64;
                if width > 0 {
                    let offset = cell * width;
                    expected[offset / 64] |= index << (offset % 64);
                    if offset % 64 + width > 64 {
                        expected[offset / 64 + 1] |= index >> (64 - offset % 64);
                    }
                }
            }
            assert_eq!(section.palette, palette, "{states} states");
            assert_eq!(section.bits, bits_for(palette.len()), "{states} states");
            assert_eq!(section.data, expected, "{states} states");
            for (y, layer) in layers.iter().enumerate() {
                assert_eq!(
                    &decode_layer(&section, y),
                    layer,
                    "{states} states, layer {y}"
                );
            }
        }
    }

    #[test]
    fn real_terrain_round_trips_and_shrinks() {
        let config = WorldGenConfig {
            seed: 0x5eed_c0de,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        for (x, z) in [(0, 0), (-9, 14)] {
            let chunk = crate::worldgen::generate_chunk(&config, x, z).expect("terrain");
            let compact = CompactTerrain::encode(&chunk);
            let back = compact.decode();
            assert_eq!(back.blocks, chunk.blocks);
            assert_eq!(back.biomes, chunk.biomes);
            assert_eq!(back.heightmaps, chunk.heightmaps);
            assert_eq!(back.post_processing, chunk.post_processing);
            assert!(compact.heap_bytes() * 4 < generated_chunk_heap_bytes(&chunk));
        }
    }
}
