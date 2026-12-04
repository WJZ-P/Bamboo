//! 每一列天空光从哪里开始，官方的 `ChunkSkyLightSources`。
//!
//! 一列里从天上往下走，第一次被挡住的那条边以上都是“光源”，天空光是满的 15。
//! 这张表记的是那条边的高度，也就是最低的光源格。一整列都通到世界底下时是负无穷。

use mc_bamboo_data::blocks;

use super::properties::{EdgeFaces, edge_faces, faces_occlude, is_edge_occluded};
use crate::{
    SECTION_SIZE,
    chunk::{Chunk, Section},
    palette::{PaletteView, read_packed_range},
};

/// 表里的「整列通到世界底下」。官方存的是 `minY`（世界底部再低一格），读出来时换成负无穷；
/// 这里存一个比任何世界都低的数，各个高度的世界共用，不用知道世界高度。它和官方的 `minY`
/// 在这张表的每一次比较里结果都相同：被比的高度都在世界里，比 `minY` 和比它都是「更高」，
/// 也都不会相等。
///
/// "The column is open below the world". Vanilla stores `minY` (one below the
/// world) and reads it back as negative infinity; this stores a value below any
/// world, so every world height shares it without knowing the height. It
/// compares exactly like `minY` in every comparison this table makes: the
/// heights compared are inside the world, above both and equal to neither.
const BELOW_WORLD: i16 = i16::MIN;
/// `ChunkSkyLightSources.NEGATIVE_INFINITY`。
pub const NEGATIVE_INFINITY: i32 = i32::MIN;

/// 一个区块 256 列的最低光源高度。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkyLightSources {
    lowest: [i16; 256],
}

impl Default for SkyLightSources {
    /// 新区块还没算过，官方的位存储全是 0，也就是最低值。
    fn default() -> Self {
        Self {
            lowest: [BELOW_WORLD; 256],
        }
    }
}

impl SkyLightSources {
    const fn index(x: usize, z: usize) -> usize {
        x + z * 16
    }

    fn stored(&self, x: usize, z: usize) -> i32 {
        i32::from(self.lowest[Self::index(x, z)])
    }

    pub(crate) fn set(&mut self, x: usize, z: usize, y: i32) {
        self.lowest[Self::index(x, z)] = y as i16;
    }

    /// `fillFrom`：从区块的方块算出整张表。
    ///
    /// 官方逐列从最高的非空段往下走，每格查三张状态表。这里按段从上往下扫，256 列一起走
    /// （结果和逐列相同，见 `sweeping_sections_matches_the_per_column_reference`）：
    /// 全是空气的段整段跳过（官方也跳），段里每个调色板项的光照性质只算一遍，
    /// 整段每一项都挡光时所有还没结束的列当场在段顶结束、一格都不用读，
    /// 其余的按层顺序读打包下标，每个字只做一次除法。
    ///
    /// Vanilla walks each column down from the highest filled section, reading three
    /// state tables per cell. This sweeps section by section with all 256 columns at
    /// once (same result as the per-column walk, see
    /// `sweeping_sections_matches_the_per_column_reference`): all-air sections are
    /// skipped whole (as vanilla does), a section's palette is judged once, a section
    /// whose every entry dampens light ends every unfinished column at its top
    /// without reading a cell, and the rest reads packed indices layer by layer with
    /// one division per word.
    pub fn fill_from(chunk: &Chunk) -> Self {
        let mut sources = Self::default();
        let Some(top_section) = highest_filled_section(chunk) else {
            return sources;
        };
        let height = chunk.height();
        let section_bottom = |index: usize| height.min_y() + index as i32 * SECTION_SIZE;
        let air = edge_faces(blocks::AIR);
        let mut sweep = Sweep::new(section_bottom(top_section + 1), air.down);
        let mut palette = PaletteFaces::default();
        for index in (0..=top_section).rev() {
            let bottom = section_bottom(index);
            let section = &chunk.sections()[index];
            if section.is_empty() {
                // 官方对全是空气的段也只把 `top` 挪到段底下，不逐格看。
                // Vanilla likewise only moves `top` to the section's bottom.
                sweep.pass_through(bottom, air.down);
            } else {
                sweep.sweep_section(section, bottom, &mut palette);
            }
            if sweep.finished() {
                break;
            }
        }
        sources.lowest = sweep.lowest;
        sources
    }

    /// `getLowestSourceY`，区块内坐标。整列都是光源时返回 [`NEGATIVE_INFINITY`]。
    pub fn lowest_source_y(&self, x: usize, z: usize) -> i32 {
        extend_sources_below_world(self.stored(x, z))
    }

    /// `getHighestLowestSourceY`：256 列里最高的那个最低光源。
    pub fn highest_lowest_source_y(&self) -> i32 {
        let highest = self.lowest.iter().copied().max().unwrap_or(BELOW_WORLD);
        extend_sources_below_world(i32::from(highest))
    }
}

/// 一段的调色板里每个下标的光照性质，一段算一遍。整个区块共用一份，每段按自己的
/// 调色板覆写前几项（局部调色板最多 256 项，再多就换成全局 ID 形式）。
///
/// The light properties of one section palette's entries, computed once per
/// section. One instance serves the whole chunk, each section overwriting the
/// first entries (a local palette holds at most 256; beyond that the container
/// switches to global ids).
struct PaletteFaces {
    faces: [EdgeFaces; 256],
    /// 每一项都挡光：这一段的第一格就挡住每一列，一格都不用读。
    /// Every entry dampens light: the section's first cell settles every column.
    all_dampen: bool,
}

impl Default for PaletteFaces {
    fn default() -> Self {
        Self {
            faces: [EdgeFaces {
                dampens: false,
                up: 0,
                down: 0,
            }; 256],
            all_dampen: false,
        }
    }
}

impl PaletteFaces {
    fn fill(&mut self, palette: &[u32]) {
        let mut all_dampen = true;
        for (slot, &state) in self.faces.iter_mut().zip(palette) {
            *slot = edge_faces(state);
            all_dampen &= slot.dampens;
        }
        self.all_dampen = all_dampen;
    }
}

/// 256 列一起从上往下扫的状态：每列记着「上面那一格」的高度和它的下表面，遇到第一条
/// 挡光的边就定下来，以后的段和层都跳过它。全部定下来了就不用再往下扫。
///
/// The state of sweeping all 256 columns downwards: each column remembers the
/// height of the cell above and that cell's bottom face, and is settled at its
/// first occluded edge, then skipped. The sweep stops once every column is settled.
struct Sweep {
    /// 定下来的列的天空光源高度；没定下来的仍是「通到世界底下」。
    lowest: [i16; 256],
    /// 「上面那一格」的高度。
    top_y: [i16; 256],
    /// 「上面那一格」的下表面遮挡形状编号，判边只用得上这一样。
    top_down: [u16; 256],
    settled: [bool; 256],
    left: usize,
}

impl Sweep {
    fn new(start_y: i32, top_down: u16) -> Self {
        Self {
            lowest: [BELOW_WORLD; 256],
            top_y: [start_y as i16; 256],
            top_down: [top_down; 256],
            settled: [false; 256],
            left: 256,
        }
    }

    fn finished(&self) -> bool {
        self.left == 0
    }

    fn settle_at(&mut self, column: usize, y: i16) {
        self.lowest[column] = y;
        self.settled[column] = true;
        self.left -= 1;
    }

    /// 这一列到此为止：天空光源就是「上面那一格」。
    fn settle(&mut self, column: usize) {
        self.settle_at(column, self.top_y[column]);
    }

    /// 还没定下来的列全部在「上面那一格」定下来。
    fn settle_all(&mut self) {
        for column in 0..256 {
            if !self.settled[column] {
                self.settle(column);
            }
        }
    }

    /// 整段一条边都不挡光：每一列的「上面那一格」挪到段底。
    fn pass_through(&mut self, bottom: i32, down: u16) {
        let bottom = bottom as i16;
        for column in 0..256 {
            if !self.settled[column] {
                self.top_y[column] = bottom;
                self.top_down[column] = down;
            }
        }
    }

    fn sweep_section(&mut self, section: &Section, bottom: i32, palette: &mut PaletteFaces) {
        let blocks = section.blocks();
        match blocks.palette() {
            PaletteView::Single(state) => self.sweep_uniform(edge_faces(state), bottom),
            PaletteView::Indirect(states) => {
                palette.fill(states);
                if palette.all_dampen {
                    self.settle_all();
                } else {
                    self.sweep_layers(blocks.data(), blocks.bits(), bottom, |index| {
                        palette.faces[index as usize]
                    });
                }
            }
            // 全局 ID 形式（一段里超过 256 种状态）：没有调色板可以预先算，逐格查表。
            // The global-id form (over 256 states in one section): nothing to
            // precompute, so the state tables are read per cell.
            PaletteView::Global => {
                self.sweep_layers(blocks.data(), blocks.bits(), bottom, edge_faces);
            }
        }
    }

    /// 整段同一个状态：段顶那条边和段里的边各判一次就够，段里的边是同一对状态，
    /// 一条挡光就条条挡光。
    ///
    /// A section of one state: the edge at its top and the edges inside it need one
    /// judgement each, since every edge inside has the same pair of states.
    fn sweep_uniform(&mut self, faces: EdgeFaces, bottom: i32) {
        let inside = faces.dampens || faces_occlude(faces.down, faces.up);
        let top = (bottom + SECTION_SIZE - 1) as i16;
        for column in 0..256 {
            if self.settled[column] {
                continue;
            }
            if faces.dampens || faces_occlude(self.top_down[column], faces.up) {
                self.settle(column);
            } else if inside {
                // 段顶那条边没挡住，段里第一条边挡住了。
                // The edge at the top let the light through, the first one inside did not.
                self.settle_at(column, top);
            } else {
                self.top_y[column] = bottom as i16;
                self.top_down[column] = faces.down;
            }
        }
    }

    /// 按层从上往下读打包下标，一层 256 列一起判。
    ///
    /// Read the packed indices layer by layer from the top, judging all 256
    /// columns of a layer together.
    fn sweep_layers(
        &mut self,
        data: &[u64],
        bits: u8,
        bottom: i32,
        faces: impl Fn(u32) -> EdgeFaces,
    ) {
        let mut layer = [0u32; 256];
        for offset in (0..SECTION_SIZE).rev() {
            // 一层正好是连着的 256 个值：段里的下标是 `(y << 8) | (z << 4) | x`，
            // 层内的偏移和这张表的列号都是 `x + z * 16`。
            // A layer is 256 consecutive values: a section indexes cells
            // `(y << 8) | (z << 4) | x`, and both the offset inside a layer and this
            // table's column number are `x + z * 16`.
            read_packed_range(data, bits, offset as usize * 256, &mut layer);
            let y = (bottom + offset) as i16;
            for (column, &value) in layer.iter().enumerate() {
                if self.settled[column] {
                    continue;
                }
                let cell = faces(value);
                if cell.dampens || faces_occlude(self.top_down[column], cell.up) {
                    self.settle(column);
                } else {
                    self.top_y[column] = y;
                    self.top_down[column] = cell.down;
                }
            }
            if self.finished() {
                return;
            }
        }
    }
}

/// `update`：`(x, y, z)` 这一格换了方块之后这一列的新值，没变时返回 `None`。
///
/// 只看这一格的上下两条边。上面的边被挡住了，光源就停在那里；原来停在这里的边不再挡光，就往下找新的边。
pub(crate) fn updated_lowest_source(chunk: &Chunk, x: usize, y: i32, z: usize) -> Option<i32> {
    let current = chunk.sky_light_sources().stored(x, z);
    if y + 1 < current {
        return None;
    }
    let top = chunk.block_or_air(x, y + 1, z);
    let middle = chunk.block_or_air(x, y, z);
    if let Some(updated) = updated_edge(chunk, current, (y + 1, top), (y, middle), x, z) {
        return Some(updated);
    }
    let bottom = chunk.block_or_air(x, y - 1, z);
    updated_edge(chunk, current, (y, middle), (y - 1, bottom), x, z)
}

/// `updateEdge`：检查一条边，边上面那一格的高度就是这条边的高度。
fn updated_edge(
    chunk: &Chunk,
    current: i32,
    (top_y, top): (i32, u32),
    (bottom_y, bottom): (i32, u32),
    x: usize,
    z: usize,
) -> Option<i32> {
    if is_edge_occluded(top, bottom) {
        (top_y > current).then_some(top_y)
    } else if top_y == current {
        Some(find_lowest_source_below(chunk, bottom_y, bottom, x, z))
    } else {
        None
    }
}

/// `findLowestSourceBelow`：从 `start_y` 往下找第一条挡光的边。
fn find_lowest_source_below(chunk: &Chunk, start_y: i32, start: u32, x: usize, z: usize) -> i32 {
    // 官方一直走到 `minY`（世界底部再低一格，读出来是空气）。
    let floor = chunk.height().min_y() - 1;
    let mut top_y = start_y;
    let mut top = start;
    let mut bottom_y = start_y - 1;
    while bottom_y >= floor {
        let bottom = chunk.block_or_air(x, bottom_y, z);
        if is_edge_occluded(top, bottom) {
            return top_y;
        }
        top = bottom;
        top_y = bottom_y;
        bottom_y -= 1;
    }
    i32::from(BELOW_WORLD)
}

/// `extendSourcesBelowWorld`。
fn extend_sources_below_world(value: i32) -> i32 {
    if value == i32::from(BELOW_WORLD) {
        NEGATIVE_INFINITY
    } else {
        value
    }
}

/// `getHighestFilledSectionIndex`。
fn highest_filled_section(chunk: &Chunk) -> Option<usize> {
    chunk
        .sections()
        .iter()
        .rposition(|section| !section.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat;

    /// 逐列从最高的非空段往下走的参考实现，就是官方 `getLowestSourceY` 的直译，
    /// 也是扫段之前这里用的那一份。只给 `fill_from` 做对照用。
    ///
    /// The per-column reference walk, a direct translation of vanilla
    /// `getLowestSourceY` and what this module used before the section sweep.
    /// Only used to check `fill_from`.
    fn reference_lowest_source_y(chunk: &Chunk, top_section: usize, x: usize, z: usize) -> i32 {
        let section_bottom = |index: usize| chunk.height().min_y() + index as i32 * SECTION_SIZE;
        let mut top_y = section_bottom(top_section + 1);
        let mut bottom_y = top_y - 1;
        let mut top = blocks::AIR;
        for index in (0..=top_section).rev() {
            if chunk.sections()[index].is_empty() {
                top = blocks::AIR;
                top_y = section_bottom(index);
                bottom_y = top_y - 1;
                continue;
            }
            for _ in 0..SECTION_SIZE {
                let bottom = chunk.block(x, bottom_y, z);
                if is_edge_occluded(top, bottom) {
                    return top_y;
                }
                top = bottom;
                top_y = bottom_y;
                bottom_y -= 1;
            }
        }
        i32::from(BELOW_WORLD)
    }

    /// 参考实现算出来的整张表（扫段之前 `fill_from` 做的事）。
    ///
    /// The whole table from the reference walk (what `fill_from` used to do).
    fn reference_fill_from(chunk: &Chunk) -> SkyLightSources {
        let mut sources = SkyLightSources::default();
        let Some(top) = highest_filled_section(chunk) else {
            return sources;
        };
        for z in 0..16 {
            for x in 0..16 {
                sources.set(x, z, reference_lowest_source_y(chunk, top, x, z));
            }
        }
        sources
    }

    fn update(chunk: &mut Chunk, x: usize, y: i32, z: usize, state: u32) {
        chunk.set_block(x, y, z, state);
        chunk.update_sky_light_sources(x, y, z);
    }

    #[test]
    fn flat_world_sources_start_above_the_grass() {
        let sources = SkyLightSources::fill_from(&flat::generate_chunk());
        assert_eq!(sources.lowest_source_y(0, 0), -60);
        assert_eq!(sources.lowest_source_y(15, 15), -60);
        assert_eq!(sources.highest_lowest_source_y(), -60);
    }

    #[test]
    fn an_empty_chunk_is_open_to_the_bottom() {
        let sources = SkyLightSources::fill_from(&Chunk::empty(0));
        assert_eq!(sources.lowest_source_y(3, 3), NEGATIVE_INFINITY);
    }

    #[test]
    fn placing_and_removing_a_roof_moves_the_source() {
        let mut chunk = flat::generate_chunk();
        chunk.initialize_light_sources();

        update(&mut chunk, 2, 10, 3, blocks::STONE);
        assert_eq!(chunk.sky_light_sources().lowest_source_y(2, 3), 11);

        // 玻璃不挡天空光，换成玻璃以后光源回到草方块上面。
        update(&mut chunk, 2, 10, 3, blocks::GLASS);
        assert_eq!(chunk.sky_light_sources().lowest_source_y(2, 3), -60);
    }

    /// 按段扫出来的整张表和逐列走出来的逐格相同。覆盖的段形态：全空、整段一个状态、
    /// 每项都挡光、空气加透光方块（玻璃、栅栏、半砖、告示牌的发光苔）、调色板里混着
    /// 挡光和不挡光的，还有只有上半砖 / 下半砖这种只按形状挡光的边。
    ///
    /// The swept table equals the per-column walk cell by cell. The section shapes
    /// covered: all air, one state throughout, every entry dampening, over 256 states
    /// in one section (global ids), air plus light-passing blocks (glass, bars, slabs,
    /// glow lichen), palettes mixing dampening with non-dampening states, and edges
    /// occluded only by shape (top and bottom slabs).
    #[test]
    fn sweeping_sections_matches_the_per_column_reference() {
        const BOTTOM_SLAB: u32 = blocks::OAK_SLAB;
        const TOP_SLAB: u32 = blocks::OAK_SLAB - 2;
        let palette = [
            blocks::AIR,
            blocks::STONE,
            blocks::GLASS,
            BOTTOM_SLAB,
            TOP_SLAB,
            blocks::OAK_LEAVES,
            blocks::WATER,
            blocks::IRON_BARS,
            blocks::GLOW_LICHEN,
            blocks::TORCH,
            blocks::BARRIER,
            blocks::SNOW,
        ];
        // 每个种子一个区块：稀疏的、密的、分层的、整段一个状态的。
        let mut checked = 0;
        for seed in 0..24u64 {
            let mut chunk = Chunk::empty(0);
            let mut random = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
            let mut next = move || {
                random ^= random >> 12;
                random ^= random << 25;
                random ^= random >> 27;
                random = random.wrapping_mul(0x2545_f491_4f6c_dd1d);
                random
            };
            let density = seed % 6;
            for y in -64..160 {
                // 有的段整段填同一个状态，有的段只放零散几格。
                let layer_state = palette[(next() % palette.len() as u64) as usize];
                let solid_section = (y >> 4) % 4 == 0 && density < 3;
                for z in 0..16 {
                    for x in 0..16 {
                        let state = if solid_section {
                            layer_state
                        } else if next() % 16 < density + 1 {
                            palette[(next() % palette.len() as u64) as usize]
                        } else {
                            blocks::AIR
                        };
                        if state != blocks::AIR {
                            chunk.set_block(x, y, z, state);
                        }
                    }
                }
            }
            let expected = reference_fill_from(&chunk);
            let swept = SkyLightSources::fill_from(&chunk);
            for z in 0..16 {
                for x in 0..16 {
                    assert_eq!(
                        swept.lowest_source_y(x, z),
                        expected.lowest_source_y(x, z),
                        "seed {seed} 的 ({x}, {z}) 列"
                    );
                    checked += 1;
                }
            }
            assert_eq!(
                swept.highest_lowest_source_y(),
                expected.highest_lowest_source_y(),
                "seed {seed} 的最高最低光源"
            );
        }
        // 另外两种只能特意构造的段：调色板里没有空气、每一项都挡光的一段（走整段
        // 当场结束那条快路径），和一段里超过 256 种状态、容器换成全局 ID 形式的一段。
        //
        // Two section shapes that only appear if built on purpose: a palette without
        // air whose every entry dampens light (the settle-the-whole-section path), and
        // a section of over 256 states, where the container switches to global ids.
        let mut built = Chunk::empty(0);
        let dampening = [blocks::STONE, blocks::OAK_LEAVES, blocks::WATER];
        for y in 0..SECTION_SIZE {
            for z in 0..16 {
                for x in 0..16 {
                    let pick = (x + z + y as usize) % dampening.len();
                    built.set_block(x, y, z, dampening[pick]);
                }
            }
        }
        let mut state = 1u32;
        for y in 32..32 + SECTION_SIZE {
            for z in 0..16 {
                for x in 0..16 {
                    if state <= 300 {
                        built.set_block(x, y, z, state);
                        state += 1;
                    }
                }
            }
        }
        // 超平坦、全空和特意构造的区块也走一遍同一个对照。
        for chunk in [flat::generate_chunk(), Chunk::empty(0), built] {
            assert_eq!(
                SkyLightSources::fill_from(&chunk),
                reference_fill_from(&chunk)
            );
            checked += 256;
        }
        assert_eq!(checked, 24 * 256 + 3 * 256);
    }

    #[test]
    fn digging_through_the_bottom_opens_the_column() {
        let mut chunk = flat::generate_chunk();
        chunk.initialize_light_sources();
        for y in -64..=-61 {
            update(&mut chunk, 7, y, 7, blocks::AIR);
        }
        assert_eq!(
            chunk.sky_light_sources().lowest_source_y(7, 7),
            NEGATIVE_INFINITY
        );
    }
}
