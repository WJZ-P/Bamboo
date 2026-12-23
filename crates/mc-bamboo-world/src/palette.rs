//! 调色板容器：区块段存储方块和生物群系的方式。
//!
//! 一个区块段有 4096 个方块，但种类通常很少。所以先建一张“值表”，
//! 每个位置只存表内下标，下标再紧密打包进 64 位整数里。种类太多时才退回到直接存全局 ID。

use mc_bamboo_data::{blocks, registries::biome};

/// 一个区块段的方块数量。
pub const BLOCKS_PER_SECTION: usize = 4096;
/// 一个区块段的生物群系数量，每 4×4×4 个方块共用一个。
pub const BIOMES_PER_SECTION: usize = 64;

/// 磁盘上的调色板和打包数据不能转成内存里的容器。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PackedError {
    #[error("palette must not be empty")]
    EmptyPalette,
    #[error("palette has too many entries for the container")]
    TooManyEntries,
    #[error("packed data has {actual} words, expected {expected}")]
    WrongDataLength { actual: usize, expected: usize },
    #[error("packed index {index} is outside a palette of {size} entries")]
    IndexOutOfRange { index: u32, size: usize },
}

/// 不同内容使用不同的位数规则，这些数字和官方的 `Strategy` 一致。
#[derive(Debug)]
struct Rules {
    entries: usize,
    min_indirect_bits: u8,
    max_indirect_bits: u8,
    global_bits: u8,
}

const fn bits_for_count(count: u32) -> u8 {
    if count <= 1 {
        0
    } else {
        (u32::BITS - (count - 1).leading_zeros()) as u8
    }
}

/// 磁盘上的位数：官方 `Strategy.getConfigurationForPaletteSize(n).bitsInStorage()`。
///
/// 和网络形式不同，超过局部调色板上限时官方用 `Configuration.Global`，但它的
/// `bitsInStorage` 仍是 `ceil(log2(n))`，不是内存里全局 ID 的位数。
pub fn disk_bits(palette_len: usize, biomes: bool) -> u8 {
    let count = palette_len.max(1) as u32;
    // 官方 `ceillog2(n)` 对 2 的幂也返回幂次本身。
    let requested = (u32::BITS - (count - 1).leading_zeros()) as u8;
    if biomes {
        // 生物群系：1..3 位各自的简单配置，更多走 `Global`，位数不变。
        requested
    } else if requested <= 4 {
        // 方块的 1..4 位全部落到 `FOUR_BITS_LINEAR`。
        if requested == 0 { 0 } else { 4 }
    } else {
        // 5..8 位各用各的；超过 8 走 `Global`，`bitsInStorage` 仍是请求的位数。
        requested
    }
}

/// 磁盘上的 long 数组长度。位数为 0（单值调色板）时是 0。
pub fn disk_data_len(entries: usize, bits: u8) -> usize {
    if bits == 0 {
        0
    } else {
        entries.div_ceil(64 / bits as usize)
    }
}

/// 把下标按磁盘位数写进 long 数组。调用方保证长度和范围合法。
pub fn write_disk_index(data: &mut [u64], bits: u8, index: usize, value: u32) {
    write_packed(data, bits, index, value);
}

/// 磁盘上的 long 数组里最多能存多少个下标，供解码器检查越界。
pub fn packed_capacity(data_len: usize, bits: u8) -> usize {
    if bits == 0 {
        1
    } else {
        data_len.saturating_mul(64 / bits as usize)
    }
}

static BLOCK_RULES: Rules = Rules {
    entries: BLOCKS_PER_SECTION,
    min_indirect_bits: 4,
    max_indirect_bits: 8,
    global_bits: bits_for_count(blocks::TOTAL_STATES),
};

static BIOME_RULES: Rules = Rules {
    entries: BIOMES_PER_SECTION,
    min_indirect_bits: 1,
    max_indirect_bits: 3,
    global_bits: bits_for_count(biome::TOTAL),
};

// 只按位宽共享规则，容器本身不持有世界或注册表。
// Share rules by width alone. Containers retain neither worlds nor registries.
static BIOME_WIDTHS: [Rules; 33] = {
    let mut widths = [const { Rules { ..BIOME_RULES } }; 33];
    let mut index = 0;
    while index < widths.len() {
        widths[index].global_bits = index as u8;
        index += 1;
    }
    widths
};

impl Rules {
    /// 存放 `palette_len` 种值需要的位数。
    fn bits_for_palette(&self, palette_len: usize) -> u8 {
        match bits_for_count(palette_len as u32) {
            0 => 0,
            bits if bits <= self.max_indirect_bits => bits.max(self.min_indirect_bits),
            _ => self.global_bits,
        }
    }

    fn is_global(&self, bits: u8) -> bool {
        bits > self.max_indirect_bits
    }
}

/// 一个 64 位整数能放下多少个 `bits` 位的值。值不会跨越整数边界。
const fn values_per_word(bits: u8) -> usize {
    64 / bits as usize
}

const fn packed_len(entries: usize, bits: u8) -> usize {
    if bits == 0 {
        0
    } else {
        entries.div_ceil(values_per_word(bits))
    }
}

/// 把 `values` 里的每个值按 `bits` 位打包。
///
/// 按整字攒满再推进，不逐格做除法；结果和逐格 `write_packed` 相同（没用到的高位是 0）。
///
/// Pack every value at `bits` bits. Fills one word at a time instead of dividing
/// per cell; identical to per-cell `write_packed` (unused high bits stay zero).
pub fn pack_values(values: impl ExactSizeIterator<Item = u32>, bits: u8) -> Vec<u64> {
    if bits == 0 {
        return Vec::new();
    }
    let mut packer = Packer::new(values.len(), bits);
    for value in values {
        packer.push(value);
    }
    packer.finish()
}

/// 逐个攒值、满一个字就落下的打包器。
/// Packs values one at a time, emitting a word whenever it fills up.
struct Packer {
    data: Vec<u64>,
    word: u64,
    filled: u32,
    per_word: u32,
    bits: u32,
}

impl Packer {
    fn new(entries: usize, bits: u8) -> Self {
        Self {
            data: Vec::with_capacity(packed_len(entries, bits)),
            word: 0,
            filled: 0,
            per_word: values_per_word(bits) as u32,
            bits: u32::from(bits),
        }
    }

    #[inline]
    fn push(&mut self, value: u32) {
        self.word |= u64::from(value) << (self.filled * self.bits);
        self.filled += 1;
        if self.filled == self.per_word {
            self.data.push(self.word);
            self.word = 0;
            self.filled = 0;
        }
    }

    fn finish(mut self) -> Vec<u64> {
        if self.filled != 0 {
            self.data.push(self.word);
        }
        self.data
    }
}

/// 从第 `start` 个值起顺序取出 `out.len()` 个打包值。按整字推进：每个字只做一次
/// 除法，字内逐个移位，不像 [`PalettedContainer::get`] 每格两次除法。
/// 调用方保证 `bits > 0`、数据长到放得下这一段；数据不够长时剩下的留原样。
///
/// Read `out.len()` packed values starting at value `start`. One division per
/// word and a shift per value inside it, unlike [`PalettedContainer::get`] which
/// divides twice per cell. Requires `bits > 0` and data long enough; a short
/// array leaves the rest of `out` untouched.
pub(crate) fn read_packed_range(data: &[u64], bits: u8, start: usize, out: &mut [u32]) {
    debug_assert!(bits > 0, "位数为 0 的容器只有一个值，不该走打包读");
    let per_word = values_per_word(bits);
    let mask = (1u64 << bits) - 1;
    let mut value = start;
    let mut written = 0;
    while written < out.len() {
        let slot = value % per_word;
        let Some(&word) = data.get(value / per_word) else {
            break;
        };
        let take = (per_word - slot).min(out.len() - written);
        let mut word = word >> (slot * bits as usize);
        for slot in &mut out[written..written + take] {
            *slot = (word & mask) as u32;
            word >>= bits;
        }
        written += take;
        value += take;
    }
}

/// 按顺序取出打包数据里的前 `entries` 个值。按整字推进，不逐格做除法。
/// 调用方保证 `bits > 0`；数据不够长时只走到数据末尾。
///
/// Visit the first `entries` packed values in order, a word at a time (no
/// per-cell division). Requires `bits > 0`; stops early if the data runs out.
#[inline]
pub(crate) fn for_each_packed(data: &[u64], bits: u8, entries: usize, mut each: impl FnMut(u32)) {
    let per_word = values_per_word(bits);
    let mask = (1u64 << bits) - 1;
    let mut left = entries;
    for &word in data {
        if left == 0 {
            break;
        }
        let take = per_word.min(left);
        let mut word = word;
        for _ in 0..take {
            each((word & mask) as u32);
            word >>= bits;
        }
        left -= take;
    }
}

/// 数打包数据里前 `entries` 个下标各出现几次，交回长 `1 << BITS` 的表；数据不够长时
/// 只数到数据末尾。四张分表轮流加一：大片同一种方块时相邻两格的下标相同，落在
/// 不同的表上就不用等上一次加完，最后再把四张表加起来。每张表每格最多 4096，
/// 加起来也放得下 `u16`。
///
/// Count how often each stored index appears among the first `entries`
/// values, as a table of `1 << BITS` slots (stopping early if the data runs
/// out). Four interleaved tables keep a run of one index from serialising on a
/// single counter; they are summed at the end. No slot exceeds 4096.
fn histogram<const BITS: u32>(data: &[u64], entries: usize) -> Vec<u16> {
    const { assert!(BITS >= 1 && BITS <= 8) };
    let per_word = 64 / BITS as usize;
    let mask = (1u64 << BITS) - 1;
    let mut lanes = [[0u16; 256]; 4];
    let full = (entries / per_word).min(data.len());
    for &word in &data[..full] {
        for slot in 0..per_word {
            let index = ((word >> (slot as u32 * BITS)) & mask) as u8;
            lanes[slot & 3][usize::from(index)] += 1;
        }
    }
    if let Some(&word) = data.get(full) {
        for slot in 0..(entries - full * per_word).min(per_word) {
            let index = ((word >> (slot as u32 * BITS)) & mask) as u8;
            lanes[slot & 3][usize::from(index)] += 1;
        }
    }
    (0..1usize << BITS)
        .map(|index| lanes[0][index] + lanes[1][index] + lanes[2][index] + lanes[3][index])
        .collect()
}

/// [`histogram`] 按运行时位数分派；`bits` 超过 8（全局 ID）时为 `None`。
///
/// [`histogram`] dispatched on a runtime width; `None` above 8 bits (global ids).
fn histogram_for(bits: u8, data: &[u64], entries: usize) -> Option<Vec<u16>> {
    Some(match bits {
        1 => histogram::<1>(data, entries),
        2 => histogram::<2>(data, entries),
        3 => histogram::<3>(data, entries),
        4 => histogram::<4>(data, entries),
        5 => histogram::<5>(data, entries),
        6 => histogram::<6>(data, entries),
        7 => histogram::<7>(data, entries),
        8 => histogram::<8>(data, entries),
        _ => return None,
    })
}

/// 磁盘下标数组里第一个落在调色板之外的下标（按格子顺序），全部合法时为 `None`。
/// 调用方保证 `bits > 0`、`data` 至少有 [`disk_data_len`] 个字。
///
/// The first stored index (in cell order) that falls outside a palette of
/// `size` entries, or `None` when every index is valid.
pub fn first_index_out_of_range(
    data: &[u64],
    bits: u8,
    entries: usize,
    size: usize,
) -> Option<u32> {
    let per_word = values_per_word(bits);
    let mask = (1u64 << bits) - 1;
    let mut left = entries;
    for &word in data {
        if left == 0 {
            break;
        }
        let take = per_word.min(left);
        let mut rest = word;
        for _ in 0..take {
            let stored = (rest & mask) as u32;
            if stored as usize >= size {
                return Some(stored);
            }
            rest >>= bits;
        }
        left -= take;
    }
    None
}

#[inline]
fn read_packed(data: &[u64], bits: u8, index: usize) -> u32 {
    let per_word = values_per_word(bits);
    let shift = (index % per_word) * bits as usize;
    let mask = (1u64 << bits) - 1;
    ((data[index / per_word] >> shift) & mask) as u32
}

#[inline]
fn write_packed(data: &mut [u64], bits: u8, index: usize, value: u32) -> u32 {
    let per_word = values_per_word(bits);
    let shift = (index % per_word) * bits as usize;
    let mask = (1u64 << bits) - 1;
    let word = &mut data[index / per_word];
    let previous = *word;
    *word = (previous & !(mask << shift)) | (u64::from(value) << shift);
    ((previous >> shift) & mask) as u32
}

/// 容器当前使用的调色板。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteView<'a> {
    /// 只有一种值。
    Single(u32),
    /// 值表，打包数据里存的是表内下标。
    Indirect(&'a [u32]),
    /// 打包数据里直接存全局 ID。
    Global,
}

/// 调色板容器。
#[derive(Debug, Clone)]
pub struct PalettedContainer {
    rules: &'static Rules,
    bits: u8,
    /// 位数为 0 时只有一个元素，切换到全局 ID 后为空。
    palette: Vec<u32>,
    data: Vec<u64>,
}

impl PalettedContainer {
    /// 创建一个填满 `value` 的方块容器。
    pub fn blocks(value: u32) -> Self {
        Self::filled(&BLOCK_RULES, value)
    }

    /// 创建一个填满 `value` 的生物群系容器。
    pub fn biomes(value: u32) -> Self {
        Self::filled(&BIOME_RULES, value)
    }

    pub(crate) fn filled_like(&self, value: u32) -> Self {
        Self::filled(self.rules, value)
    }

    fn filled(rules: &'static Rules, value: u32) -> Self {
        Self {
            rules,
            bits: 0,
            palette: vec![value],
            data: Vec::new(),
        }
    }

    /// 从磁盘上的「调色板 + 下标数组」构造容器，输入一律当成不可信数据检查。
    ///
    /// `entries` 是方块 4096 / 生物群系 64，`bits` 由 [`disk_bits`] 按调色板长度算出。
    /// 磁盘位数不超过内存局部上限时，long 数组原样用；超过时容器切换成全局 ID 形式，
    /// 内存表示重新打包，读出来的值和磁盘一致。
    fn from_disk(
        rules: &'static Rules,
        palette: Vec<u32>,
        data: Vec<u64>,
    ) -> Result<Self, PackedError> {
        Self::from_disk_counting(rules, palette, data, false).map(|(container, _)| container)
    }

    /// 读盘建容器。`count` 为真且下标数组就是内存里的局部调色板形式（方块 4..=8 位）时，
    /// 越界检查和 [`index_counts`](Self::index_counts) 共用一遍直方图，交回计数；
    /// 其余情况交回 `None`。报错和逐格检查完全一样（按格子顺序第一个越界的下标）。
    ///
    /// Build a container from its disk form. With `count` set and the stored
    /// indices already in the in-memory local-palette form (4..=8 block bits),
    /// one histogram serves both the range check and
    /// [`index_counts`](Self::index_counts), which is returned; otherwise `None`.
    /// Errors match the per-cell check (the first bad index in cell order).
    fn from_disk_counting(
        rules: &'static Rules,
        palette: Vec<u32>,
        data: Vec<u64>,
        count: bool,
    ) -> Result<(Self, Option<Vec<u16>>), PackedError> {
        if palette.is_empty() {
            return Err(PackedError::EmptyPalette);
        }
        if palette.len() > rules.entries {
            return Err(PackedError::TooManyEntries);
        }
        let disk_bits = disk_bits(palette.len(), rules.entries == BIOMES_PER_SECTION);
        let expected = packed_len(rules.entries, disk_bits);
        if data.len() != expected {
            return Err(PackedError::WrongDataLength {
                actual: data.len(),
                expected,
            });
        }
        if disk_bits == 0 {
            return Ok((
                Self {
                    rules,
                    bits: 0,
                    palette,
                    data,
                },
                None,
            ));
        }
        // 高位多余的值会让下标数组读出来落到调色板之外，先查一遍再决定怎么存。
        // 官方磁盘形式里存的永远是调色板下标，即使配置是 `Configuration.Global`
        // （它的 `bitsInStorage` 是请求的位数，打包内容仍是 HashMapPalette 的下标）。
        let entries = rules.entries;
        let size = palette.len();
        let memory_bits = rules.bits_for_palette(size);
        // 局部调色板直接用盘上的下标：一遍直方图同时查越界、数每个下标出现几次。
        // A local palette keeps the disk indices: one histogram both checks the
        // range and counts every index.
        if count
            && memory_bits == disk_bits
            && let Some(mut counts) = histogram_for(disk_bits, &data, entries)
        {
            if counts
                .get(size..)
                .is_some_and(|rest| rest.iter().any(|&n| n != 0))
            {
                // 有越界的下标：再按格子顺序找出第一个，报错和逐格检查一样。
                // Some index is out of range: find the first in cell order so
                // the error matches the per-cell check.
                let index =
                    first_index_out_of_range(&data, disk_bits, entries, size).unwrap_or(u32::MAX);
                return Err(PackedError::IndexOutOfRange { index, size });
            }
            counts.truncate(size);
            return Ok((
                Self {
                    rules,
                    bits: disk_bits,
                    palette,
                    data,
                },
                Some(counts),
            ));
        }
        if let Some(index) = first_index_out_of_range(&data, disk_bits, entries, size) {
            return Err(PackedError::IndexOutOfRange { index, size });
        }

        // 即使两侧位宽恰好相同，磁盘中存的仍是局部下标。
        // Even at equal widths, disk values are still local indices.
        if memory_bits == disk_bits && !rules.is_global(memory_bits) {
            return Ok((
                Self {
                    rules,
                    bits: disk_bits,
                    palette,
                    data,
                },
                None,
            ));
        }
        // 只可能发生在磁盘位数超过内存里的局部上限时：内存改用全局 ID。
        debug_assert!(rules.is_global(memory_bits));
        let mut packer = Packer::new(entries, memory_bits);
        for_each_packed(&data, disk_bits, entries, |stored| {
            packer.push(palette[stored as usize]);
        });
        Ok((
            Self {
                rules,
                bits: memory_bits,
                palette: Vec::new(),
                data: packer.finish(),
            },
            None,
        ))
    }

    /// 方块容器的磁盘形式，同时交回 [`index_counts`](Self::index_counts)：局部调色板时
    /// 越界检查顺带数好，不用再扫一遍。
    ///
    /// The block container's disk form plus its
    /// [`index_counts`](Self::index_counts); with a local palette the range check
    /// counts as it goes, saving a second scan.
    pub(crate) fn from_blocks_disk_counted(
        palette: Vec<u32>,
        data: Vec<u64>,
    ) -> Result<(Self, Vec<u16>), PackedError> {
        let (container, counts) = Self::from_disk_counting(&BLOCK_RULES, palette, data, true)?;
        let counts = counts.unwrap_or_else(|| container.index_counts());
        Ok((container, counts))
    }

    /// 生物群系容器的磁盘形式。
    pub(crate) fn from_biomes_disk(
        palette: Vec<u32>,
        data: Vec<u64>,
        count: u32,
    ) -> Result<Self, PackedError> {
        let bits = bits_for_count(count).max(4);
        Self::from_disk(&BIOME_WIDTHS[bits as usize], palette, data)
    }

    /// 从按容器下标（y、z、x）排好的 4096 个方块状态直接建容器。
    ///
    /// 调色板按第一次出现的顺序排，和 [`packed_for_disk`](Self::packed_for_disk) 后再
    /// [`from_blocks_disk_counted`](Self::from_blocks_disk_counted) 读回来的容器读出的值、调色板内容完全相同，
    /// 但省掉逐格 `set` 的扩容重打包和磁盘形式的往返。
    ///
    /// 生成期光照只需统计每个下标出现的次数，段构造时按状态一次算齐各项计数。
    /// 每行 16 格，同值时只查一次表。全局形式没有局部下标，交给段逐格计数。
    ///
    /// Build a light section in first-appearance order. Count occurrences of
    /// each palette index, looking up a uniform row only once. The section
    /// classifies each state once, or scans the cells for global IDs.
    pub(crate) fn blocks_from_values(values: &[u32; BLOCKS_PER_SECTION]) -> (Self, Vec<u16>) {
        let rules = &BLOCK_RULES;
        let mut palette = Vec::new();
        let mut counts = Vec::new();
        let mut last = None;
        let mut record = |value, count| {
            let position = match last {
                Some((state, position)) if value == state => position,
                _ => {
                    let index = pack_value(&mut palette, value) as u16;
                    if index as usize == counts.len() {
                        counts.push(0);
                    }
                    last = Some((value, index));
                    index
                }
            };
            counts[position as usize] += count;
            position
        };
        let mut stored = [0u16; BLOCKS_PER_SECTION];
        for (slots, row) in stored
            .as_chunks_mut::<16>()
            .0
            .iter_mut()
            .zip(values.as_chunks::<16>().0)
        {
            if *row == [row[0]; 16] {
                slots.fill(record(row[0], 16));
            } else {
                for (slot, &value) in slots.iter_mut().zip(row) {
                    *slot = record(value, 1);
                }
            }
        }
        let bits = rules.bits_for_palette(palette.len());
        if bits == 0 {
            return (Self::filled(rules, palette[0]), counts);
        }
        let data = if rules.is_global(bits) {
            palette = Vec::new();
            counts = Vec::new();
            pack_values(values.iter().copied(), bits)
        } else if bits == 4 {
            stored
                .as_chunks::<16>()
                .0
                .iter()
                .map(|row| {
                    row.iter()
                        .rev()
                        .fold(0u64, |word, &index| (word << 4) | u64::from(index))
                })
                .collect()
        } else {
            pack_values(stored.into_iter().map(u32::from), bits)
        };
        (
            Self {
                rules,
                bits,
                palette,
                data,
            },
            counts,
        )
    }

    /// 磁盘形式的调色板：丢掉没用到的项，按第一次出现的顺序重排，并给出重新打包的 long 数组。
    /// 对应官方 `PalettedContainer.pack`。
    ///
    /// 先按整字扫一遍打包数据，记下每个存储值第一次出现时在新调色板里的位置；新旧下标
    /// 一一对应且位数不变时（读进来没改过的段几乎都是这样），打包数据原样拷贝，只把官方
    /// 重新打包时为 0 的空位清零；否则再扫一遍按新下标重新打包。
    ///
    /// Corresponds to vanilla `PalettedContainer.pack`. One word-wise scan maps each
    /// stored value to its first-appearance position; when that mapping is the
    /// identity and the bit width is unchanged (nearly every section read from disk
    /// and left alone) the words are copied with their unused bits cleared, as a
    /// fresh vanilla repack would leave them; otherwise a second scan repacks.
    pub fn packed_for_disk(&self) -> (Vec<u32>, Vec<u64>) {
        let entries = self.rules.entries;
        let states = match self.palette() {
            PaletteView::Single(value) => return (vec![value], Vec::new()),
            PaletteView::Indirect(states) => Some(states),
            PaletteView::Global => None,
        };
        // 存储值（局部下标或全局 ID）→ 新调色板下标；`u32::MAX` 表示还没出现。
        // Stored value (palette index or global id) -> new palette index.
        let mut remap = vec![u32::MAX; 1usize << self.bits];
        let mut palette = Vec::new();
        let mut identity = states.is_some();
        // 只找首次出现的下标。相邻相同的字不会贡献新下标，末字即使只有
        // 前几格有效也一样。局部表全部出现过就能结束，重排时仍读完整数据。
        // Only first occurrences matter. A repeated word contributes no new
        // indices, even for a partial last word. Stop once all local indices
        // are known. Repacking below still visits every cell.
        let per_word = values_per_word(self.bits);
        let mask = (1u64 << self.bits) - 1;
        let mut previous = None;
        let mut left = entries;
        for &word in &self.data {
            let take = per_word.min(left);
            left -= take;
            if previous == Some(word) {
                continue;
            }
            previous = Some(word);
            let mut word = word;
            for _ in 0..take {
                let stored = (word & mask) as u32;
                word >>= self.bits;
                let slot = &mut remap[stored as usize];
                if *slot == u32::MAX {
                    identity &= stored as usize == palette.len();
                    *slot = palette.len() as u32;
                    palette.push(states.map_or(stored, |states| states[stored as usize]));
                }
            }
            if states.is_some_and(|states| states.len() == palette.len()) {
                break;
            }
        }
        let bits = disk_bits(palette.len(), entries == BIOMES_PER_SECTION);
        if bits == 0 {
            return (palette, Vec::new());
        }
        if identity && bits == self.bits {
            return (palette, self.cleared_words());
        }
        let mut packer = Packer::new(entries, bits);
        for_each_packed(&self.data, self.bits, entries, |stored| {
            packer.push(remap[stored as usize]);
        });
        (palette, packer.finish())
    }

    /// 打包数据的拷贝，每个字里放不下一个值的高位和末字多出来的格子清零。
    /// A copy of the packed words with the padding bits and the slots past the
    /// last entry cleared.
    fn cleared_words(&self) -> Vec<u64> {
        let per_word = values_per_word(self.bits);
        let used = per_word * self.bits as usize;
        let full = if used == 64 {
            u64::MAX
        } else {
            (1u64 << used) - 1
        };
        let mut data: Vec<u64> = self.data.iter().map(|&word| word & full).collect();
        let tail = self.rules.entries % per_word;
        if tail != 0
            && let Some(last) = data.last_mut()
        {
            *last &= (1u64 << (tail * self.bits as usize)) - 1;
        }
        data
    }
}

/// 把 `value` 记进按首次出现顺序排好的调色板，返回它的下标。
/// Push `value` into a first-appearance-ordered palette and return its index.
fn pack_value(palette: &mut Vec<u32>, value: u32) -> u32 {
    palette
        .iter()
        .position(|&entry| entry == value)
        .unwrap_or_else(|| {
            palette.push(value);
            palette.len() - 1
        }) as u32
}

/// 只给世界生成用的批量路径：按容器下标排好的 4096 个方块状态和 64 个 quart 群系，
/// 直接产出磁盘形式的调色板和打包 long 数组。
///
/// 磁盘形式只取决于「值按容器下标的顺序」和「调色板按首次出现顺序」；这里一次扫描
/// 同时完成两件事，不建内存容器，也不逐格 `set` 触发扩容重打包。结果和逐格
/// `set` 后调 [`PalettedContainer::packed_for_disk`] 逐字节相同。
///
/// Worldgen-only bulk path: 4096 block states and 64 quart biome ids in container
/// index order straight to the disk palette plus packed long words. The disk form
/// depends only on the value order and the first-appearance palette, so one scan
/// produces it without building an in-memory container or repacking on every
/// `set`. Byte-identical to `set` + `packed_for_disk`.
pub fn packed_worldgen_section(
    blocks: &[u32; BLOCKS_PER_SECTION],
    biomes: &[u32; BIOMES_PER_SECTION],
) -> (Vec<u32>, Vec<u64>, Vec<u32>, Vec<u64>) {
    fn pack<const N: usize>(values: &[u32; N]) -> (Vec<u32>, Vec<u64>) {
        // 生成时只有 4096 或 64 格。下标至多 4095，与全局状态 ID 的位宽无关。
        // A generated section has 4096 or 64 cells. Its indices fit in 12 bits even for global IDs.
        const { assert!(N == BLOCKS_PER_SECTION || N == BIOMES_PER_SECTION) };
        let first = values[0];
        if values
            .as_chunks::<16>()
            .0
            .iter()
            .all(|row| *row == [first; 16])
        {
            return (vec![first], Vec::new());
        }
        let mut palette = Vec::new();
        let mut stored = [0u16; N];
        let mut last = None;
        for (slot, &value) in stored.iter_mut().zip(values) {
            *slot = match last {
                Some((previous, position)) if previous == value => position,
                _ => {
                    let position = pack_value(&mut palette, value) as u16;
                    last = Some((value, position));
                    position
                }
            };
        }
        let bits = disk_bits(palette.len(), N == BIOMES_PER_SECTION);
        let data = pack_values(stored.iter().copied().map(u32::from), bits);
        (palette, data)
    }
    let (block_palette, block_data) = pack(blocks);
    let (biome_palette, biome_data) = pack(biomes);
    (block_palette, block_data, biome_palette, biome_data)
}

impl PalettedContainer {
    /// 每个调色板下标在整段里出现的次数，供 `recalcBlockCounts` 用。
    pub(crate) fn index_counts(&self) -> Vec<u16> {
        let size = match self.palette() {
            PaletteView::Single(_) => 1,
            PaletteView::Indirect(states) => states.len(),
            PaletteView::Global => 0,
        };
        if self.bits == 0 || size == 0 {
            return vec![0u16; size];
        }
        if let Some(mut counts) = histogram_for(self.bits, &self.data, self.rules.entries) {
            counts.resize(size, 0);
            return counts;
        }
        let mut counts = vec![0u16; size];
        for_each_packed(&self.data, self.bits, self.rules.entries, |stored| {
            if let Some(count) = counts.get_mut(stored as usize) {
                *count += 1;
            }
        });
        counts
    }

    /// 从下标 `start` 起顺着抄出 `out.len()` 个值。只有一种值时整段填上；别的按整字推进，
    /// 每个字只定位一次。`start` 和长度由调用方保证在容器里。
    ///
    /// Copies `out.len()` values from index `start` on. A single value fills the run; otherwise
    /// it walks whole words, locating each word once. The caller keeps the run in bounds.
    pub fn copy_run(&self, start: usize, out: &mut [std::mem::MaybeUninit<u64>]) {
        assert!(start + out.len() <= self.rules.entries);
        let table = match self.palette() {
            PaletteView::Single(value) => {
                out.fill(std::mem::MaybeUninit::new(u64::from(value)));
                return;
            }
            PaletteView::Indirect(table) => table,
            PaletteView::Global => &[],
        };
        let bits = self.bits;
        let per_word = values_per_word(bits);
        let mask = (1u64 << bits) - 1;
        let mut skip = start % per_word;
        let mut words = self.data[start / per_word..].iter();
        let mut rest = out;
        while !rest.is_empty() {
            let take = (per_word - skip).min(rest.len());
            let (now, later) = rest.split_at_mut(take);
            let mut word = words.next().copied().unwrap_or_default() >> (skip * bits as usize);
            if table.is_empty() {
                for cell in now {
                    cell.write(word & mask);
                    word >>= bits;
                }
            } else {
                for cell in now {
                    cell.write(u64::from(table[(word & mask) as usize]));
                    word >>= bits;
                }
            }
            rest = later;
            skip = 0;
        }
    }

    /// 按下标顺序展开成 4096 个状态，方块容器用。 / Expand a block container into its 4096 states.
    pub fn unpack(&self, out: &mut [u32; BLOCKS_PER_SECTION]) {
        debug_assert_eq!(self.rules.entries, BLOCKS_PER_SECTION);
        if self.bits == 0 {
            out.fill(self.palette[0]);
            return;
        }
        read_packed_range(&self.data, self.bits, 0, out);
        if !self.palette.is_empty() {
            for cell in out {
                *cell = self.palette[*cell as usize];
            }
        }
    }

    /// 从 4096 个状态建一个方块容器。 / Build a block container from 4096 states.
    pub fn from_cells(cells: &[u32; BLOCKS_PER_SECTION]) -> Self {
        Self::blocks_from_values(cells).0
    }

    /// 占的内存，按字节。 / Memory it holds, in bytes.
    pub fn memory(&self) -> usize {
        size_of::<Self>() + self.palette.capacity() * 4 + self.data.capacity() * 8
    }

    pub fn bits(&self) -> u8 {
        self.bits
    }

    pub fn data(&self) -> &[u64] {
        &self.data
    }

    pub fn palette(&self) -> PaletteView<'_> {
        if self.bits == 0 {
            PaletteView::Single(self.palette[0])
        } else if self.rules.is_global(self.bits) {
            PaletteView::Global
        } else {
            PaletteView::Indirect(&self.palette)
        }
    }

    #[inline]
    pub fn get(&self, index: usize) -> u32 {
        if self.bits == 0 {
            return self.palette[0];
        }
        let stored = read_packed(&self.data, self.bits, index);
        // 全局形式的调色板是空的（切过去时清空），存的就是全局 ID；局部调色板里的下标都在表内
        // （读盘时查过、扩表时才写新下标）。按「表里有没有」分开，不用再去规则里比位数。
        // A global container has an empty palette and stores global IDs; local
        // indices are always inside the palette. Telling them apart by the
        // lookup avoids reading the rules to compare bit widths.
        debug_assert_eq!(self.palette.is_empty(), self.rules.is_global(self.bits));
        match self.palette.get(stored as usize) {
            Some(&value) => value,
            None => stored,
        }
    }

    pub fn set(&mut self, index: usize, value: u32) {
        if self.bits == 0 && self.palette[0] == value {
            return;
        }
        let stored = self.stored_form(value);
        write_packed(&mut self.data, self.bits, index, stored);
    }

    /// 地物常连续写同一种方块。提示下标可能来自另一段，每次都在当前表里核对。
    /// 扩位后再取旧下标，让读写共用一次定位，并按新表解释旧值。
    /// Feature writes often repeat a state. Verify the hint in this section,
    /// then read and replace one packed field using the post-growth palette.
    #[inline]
    pub(crate) fn replace_for_light(&mut self, index: usize, value: u32, hint: &mut u32) -> u32 {
        if self.bits == 0 && self.palette[0] == value {
            return value;
        }
        if self.palette.get(*hint as usize) != Some(&value) {
            *hint = self.stored_form(value);
        }
        let old = write_packed(&mut self.data, self.bits, index, *hint);
        self.palette.get(old as usize).copied().unwrap_or(old)
    }

    /// 返回 `value` 在打包数据里的表示，必要时扩展调色板。
    fn stored_form(&mut self, value: u32) -> u32 {
        if self.rules.is_global(self.bits) {
            return value;
        }
        if self.bits != 0
            && let Some(position) = self.palette.iter().position(|&entry| entry == value)
        {
            return position as u32;
        }

        let required_bits = self.rules.bits_for_palette(self.palette.len() + 1);
        if required_bits != self.bits {
            self.repack(required_bits);
        }
        if self.rules.is_global(self.bits) {
            return value;
        }
        self.palette.push(value);
        (self.palette.len() - 1) as u32
    }

    /// 换成新的位数，并重写所有位置。
    fn repack(&mut self, new_bits: u8) {
        let entries = self.rules.entries;
        let becoming_global = self.rules.is_global(new_bits);
        let data = if self.bits == 0 {
            // 单值段扩位后旧值全在第 0 项。
            // The previous state occupies slot zero when a uniform section grows.
            vec![0; packed_len(entries, new_bits)]
        } else if becoming_global {
            let mut data = vec![0; packed_len(entries, new_bits)];
            for index in 0..entries {
                write_packed(&mut data, new_bits, index, self.get(index));
            }
            data
        } else {
            // 局部调色板至多 256 项。遇到重复值时仍写首次出现的下标。
            // Local palettes have at most 256 slots. Duplicate entries still map to the first.
            let mut first = [0u8; 256];
            for (index, &value) in self.palette.iter().enumerate() {
                first[index] = self.palette[..index]
                    .iter()
                    .position(|&v| v == value)
                    .unwrap_or(index) as u8;
            }
            let mut packer = Packer::new(entries, new_bits);
            for_each_packed(&self.data, self.bits, entries, |stored| {
                packer.push(u32::from(first[stored as usize]));
            });
            packer.finish()
        };

        self.bits = new_bits;
        self.data = data;
        if becoming_global {
            self.palette.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_replacements_check_hints_across_sections_and_growth() {
        let mut sections = [PalettedContainer::blocks(5), PalettedContainer::blocks(7)];
        let mut expected = sections.clone();
        let mut hint = 0;
        for step in 0..600 {
            for slot in 0..2 {
                let index = step % 59;
                let state = ((step + 13 * slot) % 300) as u32;
                let old = sections[slot].replace_for_light(index, state, &mut hint);
                assert_eq!(old, expected[slot].get(index));
                expected[slot].set(index, state);
                assert_eq!(sections[slot].get(index), state);
                assert_eq!(
                    sections[slot].replace_for_light(index, state, &mut hint),
                    state
                );
            }
        }
    }

    #[test]
    fn light_rows_match_cell_writes_and_index_counts() {
        for width in [1, 2, 16, 17, 256, 257] {
            let values = std::array::from_fn(|i| {
                if i % 32 < 16 {
                    (i / 32) % width
                } else {
                    i % width
                }
            })
            .map(|i| i as u32);
            let mut expected = PalettedContainer::blocks(values[0]);
            for (index, &state) in values.iter().enumerate() {
                expected.set(index, state);
            }
            let (actual, counts) = PalettedContainer::blocks_from_values(&values);
            assert_eq!(actual.bits, expected.bits);
            assert_eq!(actual.palette, expected.palette);
            assert_eq!(actual.data, expected.data);
            if actual.bits == 0 {
                assert_eq!(counts, [4096]);
            } else {
                assert_eq!(counts, expected.index_counts());
            }
        }
    }

    #[test]
    fn counts_bits_like_the_game() {
        assert_eq!(bits_for_count(1), 0);
        assert_eq!(bits_for_count(2), 1);
        assert_eq!(bits_for_count(16), 4);
        assert_eq!(bits_for_count(17), 5);
        assert_eq!(BLOCK_RULES.global_bits, 16);
    }

    #[test]
    fn starts_as_a_single_value() {
        let container = PalettedContainer::blocks(7);
        assert_eq!(container.bits(), 0);
        assert_eq!(container.palette(), PaletteView::Single(7));
        assert!(container.data().is_empty());
        assert_eq!(container.get(4095), 7);
    }

    #[test]
    fn setting_the_same_value_stays_single() {
        let mut container = PalettedContainer::blocks(7);
        container.set(10, 7);
        assert_eq!(container.bits(), 0);
    }

    #[test]
    fn block_palette_jumps_straight_to_four_bits() {
        let mut container = PalettedContainer::blocks(0);
        container.set(1, 9);

        assert_eq!(container.bits(), 4);
        assert_eq!(container.palette(), PaletteView::Indirect(&[0, 9]));
        assert_eq!(container.data().len(), 256);
        assert_eq!(container.get(0), 0);
        assert_eq!(container.get(1), 9);
    }

    #[test]
    fn biome_palette_starts_at_one_bit() {
        let mut container = PalettedContainer::biomes(0);
        container.set(1, 5);

        assert_eq!(container.bits(), 1);
        assert_eq!(container.data().len(), 1);
    }

    #[test]
    fn biome_global_palette_uses_the_world_registry_size() {
        for (count, bits, words) in [(16, 4, 4), (128, 7, 8), (129, 8, 8), (257, 9, 10)] {
            let original =
                PalettedContainer::from_biomes_disk(vec![count - 1], vec![], count).unwrap();
            let mut container = original.filled_like(count - 1);
            for i in 1..8 {
                container.set(i, count - 1 - i as u32);
            }
            assert_eq!(container.bits(), 3);
            container.set(8, count - 9);
            assert_eq!(container.palette(), PaletteView::Global);
            assert_eq!((container.bits(), container.data().len()), (bits, words));
            let (palette, data) = container.packed_for_disk();
            assert_eq!((palette.len(), data.len()), (9, 4));
            let reopened = PalettedContainer::from_biomes_disk(palette, data, count).unwrap();
            assert_eq!(reopened.palette(), PaletteView::Global);
            assert_eq!(reopened.bits(), bits);
            for i in 0..64 {
                assert_eq!(
                    reopened.get(i),
                    count - 1 - if i < 9 { i as u32 } else { 0 }
                );
            }
        }
    }

    #[test]
    fn grows_and_keeps_every_value() {
        let mut container = PalettedContainer::blocks(0);
        for value in 1..=40u32 {
            container.set(value as usize * 3, value);
        }

        assert_eq!(container.bits(), 6);
        for value in 1..=40u32 {
            assert_eq!(container.get(value as usize * 3), value);
        }
        assert_eq!(container.get(1), 0);
    }

    #[test]
    fn repacking_matches_cell_writes_with_duplicate_palette_entries() {
        for rules in [&BLOCK_RULES, &BIOME_RULES] {
            for bits in rules.min_indirect_bits..=rules.max_indirect_bits {
                let palette: Vec<u32> = (0..1 << bits).map(|i| 1 + i / 2).collect();
                let words =
                    pack_values((0..rules.entries).map(|i| (i % palette.len()) as u32), bits);
                let mut container = PalettedContainer::from_disk(rules, palette, words).unwrap();
                let new_bits = rules.bits_for_palette(container.palette.len() + 1);
                let mut expected = vec![0; packed_len(rules.entries, new_bits)];
                for i in 0..rules.entries {
                    let value = container.get(i);
                    let stored = if rules.is_global(new_bits) {
                        value
                    } else {
                        container.palette.iter().position(|&v| v == value).unwrap() as u32
                    };
                    write_packed(&mut expected, new_bits, i, stored);
                }
                container.repack(new_bits);
                assert_eq!(container.data, expected);
            }
        }
    }

    #[test]
    fn switches_to_global_ids_past_the_palette_limit() {
        let mut container = PalettedContainer::blocks(0);
        for value in 1..=300u32 {
            container.set(value as usize, value + 1000);
        }

        assert_eq!(container.bits(), BLOCK_RULES.global_bits);
        assert_eq!(container.palette(), PaletteView::Global);
        assert_eq!(container.get(0), 0);
        for value in 1..=300u32 {
            assert_eq!(container.get(value as usize), value + 1000);
        }
    }

    /// 批量磁盘打包和逐格 `set` + `packed_for_disk` 逐字节相同。
    /// Bulk disk packing is byte-identical to per-cell `set` + `packed_for_disk`.
    #[test]
    fn bulk_worldgen_packing_matches_per_cell_set() {
        let mut blocks = [0u32; BLOCKS_PER_SECTION];
        let mut biomes = [0u32; BIOMES_PER_SECTION];
        // 几种状态交错，包含调色板位数增长的边界和连续重复值。
        for (index, slot) in blocks.iter_mut().enumerate() {
            *slot = match index % 37 {
                0..=9 => 7,
                10..=19 => 3,
                20 => 500 + (index % 17) as u32,
                _ => 1,
            };
        }
        for (index, slot) in biomes.iter_mut().enumerate() {
            *slot = (index % 5) as u32;
        }
        let mut block_container = PalettedContainer::blocks(blocks::AIR);
        for (index, &state) in blocks.iter().enumerate() {
            block_container.set(index, state);
        }
        let mut biome_container = PalettedContainer::biomes(biome::PLAINS as u32);
        for (index, &id) in biomes.iter().enumerate() {
            biome_container.set(index, id);
        }
        assert_eq!(
            packed_worldgen_section(&blocks, &biomes),
            (
                block_container.packed_for_disk().0,
                block_container.packed_for_disk().1,
                biome_container.packed_for_disk().0,
                biome_container.packed_for_disk().1,
            )
        );
    }

    #[test]
    fn bulk_worldgen_handles_uniform_sections_and_wide_indices() {
        let mut blocks = [u32::MAX; BLOCKS_PER_SECTION];
        let biomes = [17; BIOMES_PER_SECTION];
        assert_eq!(
            packed_worldgen_section(&blocks, &biomes),
            (vec![u32::MAX], vec![], vec![17], vec![])
        );
        for (i, value) in blocks.iter_mut().enumerate().rev().take(300) {
            *value = i as u32;
        }
        let (palette, words, _, _) = packed_worldgen_section(&blocks, &biomes);
        assert_eq!(palette.len(), 301);
        for (i, &state) in blocks.iter().enumerate() {
            assert_eq!(palette[read_packed(&words, 9, i) as usize], state);
        }
    }

    /// 逐格 `get` 加首次出现顺序的老写法，给按整字扫描的快速路径对照。
    /// The per-cell reference the word-wise fast paths are checked against.
    fn reference_packed_for_disk(container: &PalettedContainer) -> (Vec<u32>, Vec<u64>) {
        let entries = container.rules.entries;
        let mut palette = Vec::new();
        let stored: Vec<u32> = (0..entries)
            .map(|index| pack_value(&mut palette, container.get(index)))
            .collect();
        let bits = disk_bits(palette.len(), entries == BIOMES_PER_SECTION);
        let mut data = vec![0; disk_data_len(entries, bits)];
        if bits != 0 {
            for (index, &value) in stored.iter().enumerate() {
                write_packed(&mut data, bits, index, value);
            }
        }
        (palette, data)
    }

    fn reference_index_counts(container: &PalettedContainer) -> Vec<u16> {
        let size = match container.palette() {
            PaletteView::Single(_) => 1,
            PaletteView::Indirect(states) => states.len(),
            PaletteView::Global => 0,
        };
        let mut counts = vec![0u16; size];
        if container.bits == 0 || size == 0 {
            return counts;
        }
        for index in 0..container.rules.entries {
            counts[read_packed(&container.data, container.bits, index) as usize] += 1;
        }
        counts
    }

    #[test]
    fn repeated_disk_words_keep_the_first_and_last_distinct_indices() {
        let mut blocks = PalettedContainer::blocks(blocks::AIR);
        blocks.set(BLOCKS_PER_SECTION - 1, blocks::STONE);
        for i in 128..256 {
            blocks.set(i, blocks::GRASS_BLOCK);
        }
        for first in [blocks::AIR, blocks::STONE, blocks::GRASS_BLOCK] {
            blocks.set(0, first);
            assert_eq!(blocks.packed_for_disk(), reference_packed_for_disk(&blocks));
        }
        for i in 128..256 {
            blocks.set(i, blocks::AIR);
        }
        blocks.set(0, blocks::AIR);
        assert_eq!(blocks.packed_for_disk(), reference_packed_for_disk(&blocks));
    }

    /// 按整字的磁盘打包、计数和读档检查，和逐格老写法逐字节一致：覆盖新下标恒等
    /// （原样拷贝）、不恒等、调色板有没用到的项、全局 ID、生物群系，以及磁盘上空位
    /// 有垃圾位的段。
    ///
    /// Word-wise disk packing, counting and load checks match the per-cell
    /// reference byte for byte: identity remaps (copied words), reordered and
    /// partly unused palettes, global ids, biomes, and disk words whose padding
    /// bits hold garbage.
    #[test]
    fn word_wise_disk_packing_matches_the_per_cell_reference() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut containers = Vec::new();
        for kinds in [2u64, 5, 16, 17, 40, 100, 256, 257, 600] {
            let mut blocks = PalettedContainer::blocks(blocks::AIR);
            for _ in 0..3000 {
                let index = (next() % BLOCKS_PER_SECTION as u64) as usize;
                blocks.set(index, 1 + (next() % kinds) as u32);
            }
            containers.push(blocks.clone());
            // 再改回一部分：调色板里留下没用到的项，首次出现顺序也被打乱。
            for index in 0..2000 {
                blocks.set(index, blocks::AIR);
            }
            containers.push(blocks);
        }
        for kinds in [2u64, 3, 5, 8, 9, 30] {
            let mut biomes = PalettedContainer::biomes(0);
            for _ in 0..50 {
                let index = (next() % BIOMES_PER_SECTION as u64) as usize;
                biomes.set(index, (next() % kinds) as u32);
            }
            containers.push(biomes);
        }
        // 从磁盘读进来的段：每个字的空位和末字多余的格子里都有垃圾位；步长 1 时
        // 下标本来就是首次出现顺序（走原样拷贝），步长 7 时不是。
        for (size, stride) in [2usize, 17, 33, 65, 129, 200]
            .into_iter()
            .flat_map(|size| [(size, 1usize), (size, 7)])
        {
            let palette: Vec<u32> = (0..size as u32).map(|value| value * 3 + 1).collect();
            let bits = disk_bits(size, false);
            let mut data = vec![0u64; disk_data_len(BLOCKS_PER_SECTION, bits)];
            for index in 0..BLOCKS_PER_SECTION {
                write_packed(&mut data, bits, index, (index * stride % size) as u32);
            }
            let per_word = values_per_word(bits);
            let used = per_word * bits as usize;
            for word in &mut data {
                if used < 64 {
                    *word |= u64::MAX << used;
                }
            }
            let tail = BLOCKS_PER_SECTION % per_word;
            if tail != 0 {
                *data.last_mut().unwrap() |= u64::MAX << (tail * bits as usize);
            }
            let (container, counts) =
                PalettedContainer::from_blocks_disk_counted(palette, data).expect("合法的段");
            // 读盘时顺带数的计数和逐格数的一样。
            assert_eq!(counts, reference_index_counts(&container));
            containers.push(container);
        }
        for container in &containers {
            assert_eq!(
                container.packed_for_disk(),
                reference_packed_for_disk(container)
            );
            assert_eq!(container.index_counts(), reference_index_counts(container));
            // 读回来：容器内容和下标检查都不变。
            let (palette, data) = container.packed_for_disk();
            let back = PalettedContainer::from_disk(container.rules, palette, data).expect("读回");
            for index in 0..container.rules.entries {
                assert_eq!(back.get(index), container.get(index));
            }
        }
    }

    /// 读档检查报出按格子顺序的第一个越界下标。
    /// The load check reports the first out-of-range index in cell order.
    #[test]
    fn disk_index_check_reports_the_first_bad_index() {
        let palette = vec![1u32, 2, 3];
        let mut data = vec![0u64; disk_data_len(BLOCKS_PER_SECTION, 4)];
        write_packed(&mut data, 4, 100, 9);
        write_packed(&mut data, 4, 200, 5);
        assert_eq!(
            PalettedContainer::from_blocks_disk_counted(palette.clone(), data.clone()).unwrap_err(),
            PackedError::IndexOutOfRange { index: 9, size: 3 }
        );
        assert_eq!(
            first_index_out_of_range(&data, 4, BLOCKS_PER_SECTION, 3),
            Some(9)
        );
        assert_eq!(first_index_out_of_range(&data, 4, 100, 3), None);

        // 第 4096 格之后的空位不是格子，里面的值越界也不报（5 位时末字只用 4 格）。
        // Slots past the 4096th cell are not cells; out-of-range bits there are fine.
        let palette: Vec<u32> = (0..20).collect();
        let mut data = vec![0u64; disk_data_len(BLOCKS_PER_SECTION, 5)];
        *data.last_mut().unwrap() |= 31 << (4 * 5);
        assert!(PalettedContainer::from_blocks_disk_counted(palette, data).is_ok());

        // 全局 ID 形式（盘上 9 位）不走直方图，同样报第一个越界下标。
        // The global-id form (9 bits on disk) skips the histogram and reports alike.
        let palette: Vec<u32> = (0..300).collect();
        let mut data = vec![0u64; disk_data_len(BLOCKS_PER_SECTION, 9)];
        write_packed(&mut data, 9, 7, 400);
        write_packed(&mut data, 9, 8, 301);
        assert_eq!(
            PalettedContainer::from_blocks_disk_counted(palette, data).unwrap_err(),
            PackedError::IndexOutOfRange {
                index: 400,
                size: 300
            }
        );
    }

    #[test]
    fn packs_values_from_the_low_bits_without_crossing_words() {
        assert_eq!(pack_values([1u32, 2, 3].into_iter(), 4), [0x321]);

        // 9 位时一个整数只放 7 个值，第 8 个值从下一个整数开始。
        let packed = pack_values(std::iter::repeat_n(1, 8), 9);
        assert_eq!(packed.len(), 2);
        assert_eq!(packed[1], 1);
    }
}
