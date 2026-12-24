//! 一层光照按区块段存放，官方的 `LayerLightSectionStorage`、`SkyLightSectionStorage` 和 `BlockLightSectionStorage`。
//!
//! 一个区块段自己有方块，或者 26 个邻居里有一个有方块，才存光照；两种都不是的段读出来是默认值。
//! 官方分“正在算”和“给别人看”两份数据，算完一轮才把变过的段换过去。这里也一样：引擎改的是自己那一份，
//! 记下变过的段，一轮算完由 [`publish`](LightStorage::publish) 抄进给别人读的那一份。
//! 一轮可以分几个 tick 算完，算到一半时别人读到的还是上一轮的结果。
//!
//! 超平坦世界无穷大，所以每个区块柱默认是模板柱的样子，第一次写的时候才复制一份自己的。

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    mem,
    sync::atomic::{AtomicU32, Ordering},
};

use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer};

use super::{DataLayer, MIN_LIGHT_SECTION, SectionPos};
use crate::{LevelHeight, MAX_LIGHT_SECTION_COUNT, ticket::ChunkHasherBuilder};

/// 光照柱数组的长度：按最高的主世界开（26 段）。
const LIGHT_SECTION_COUNT: usize = MAX_LIGHT_SECTION_COUNT;

/// `SectionState` 里“这一段自己有方块”的位。
const HAS_DATA: u8 = 32;
/// `SectionState` 的低 5 位：有方块的邻居段个数。
const NEIGHBOR_COUNT: u8 = 31;
/// 一个段最多有这么多个邻居。
const MAX_NEIGHBORS: i32 = 26;
const FULL_LIGHT: u8 = 15;

/// 一个位置和它 8 个邻居柱各自的 26 个段状态（按主世界的段号框），只由方块决定。
///
/// 搬一个区块柱时四份光照存储（天空光、方块光，各有「正在算」和「给别人读」两份）
/// 要写进同样的段状态，所以只算一次，再分别交给 [`LightStorage::rebind_area`]。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SectionStatesAround {
    columns: [(ChunkPos, [u8; LIGHT_SECTION_COUNT]); 9],
}

impl SectionStatesAround {
    /// 按 `chunks` 此刻的方块算。HAS_DATA 位是这一段自己有没有方块，低 5 位是
    /// 26 个邻居段里有方块的个数（官方 `updateSectionStatus` 累加出来的结果）。
    ///
    /// 每个区块柱先压成一个掩码（第 n 位 = 第 n 个光照段有方块），邻居计数就是
    /// 在 3×3 个掩码上数上下各一段的窗口里有几位。区块只查 25 次。
    pub(crate) fn compute(pos: ChunkPos, chunks: &super::Chunks<'_>, height: LevelHeight) -> Self {
        // 方块段在光照柱数组里从这一位开始：主世界是 1（下面还有一段光照段），
        // 0..256 的维度是 5（见 [`LightColumn`] 的段号框）。
        let first_block_slot = frame_slot(height.min_section_y()).expect("世界在段号框里");
        // 坐标用饱和加法，贴着坐标上限时几个偏移会落到同一个位置；掩码按实际坐标缓存。
        let mut masks: Vec<(ChunkPos, u32)> = Vec::with_capacity(25);
        let mut mask_of = |column: ChunkPos| -> u32 {
            if let Some(&(_, mask)) = masks.iter().find(|(known, _)| *known == column) {
                return mask;
            }
            let mut mask = 0u32;
            // 光照段比方块段多上下各一段，那两段没有方块段。
            for (index, section) in chunks.chunk(column).sections().iter().enumerate() {
                if !section.is_empty() {
                    mask |= 1 << (index + first_block_slot);
                }
            }
            masks.push((column, mask));
            mask
        };
        let offset = |column: ChunkPos, dx: i32, dz: i32| {
            ChunkPos::new(column.x.saturating_add(dx), column.z.saturating_add(dz))
        };
        let mut columns = [(pos, [0u8; LIGHT_SECTION_COUNT]); 9];
        let mut next = 0;
        for dx in -1..=1 {
            for dz in -1..=1 {
                let column = offset(pos, dx, dz);
                let own = mask_of(column);
                let mut states = [0u8; LIGHT_SECTION_COUNT];
                for ndx in -1..=1 {
                    for ndz in -1..=1 {
                        let mask = mask_of(offset(column, ndx, ndz));
                        for (slot, state) in states.iter_mut().enumerate() {
                            let low = slot.saturating_sub(1);
                            let high = (slot + 1).min(LIGHT_SECTION_COUNT - 1);
                            let window = (u32::MAX >> (31 - high)) & (u32::MAX << low);
                            let mut count = (mask & window).count_ones() as u8;
                            if (ndx, ndz) == (0, 0) {
                                // 自己不算自己的邻居。
                                count -= ((mask >> slot) & 1) as u8;
                            }
                            *state += count;
                        }
                    }
                }
                for (slot, state) in states.iter_mut().enumerate() {
                    if (own >> slot) & 1 == 1 {
                        *state |= HAS_DATA;
                    }
                }
                columns[next] = (column, states);
                next += 1;
            }
        }
        Self { columns }
    }
}

/// 一个区块柱的光照段存储。
///
/// 数组按主世界的光照段排：第 n 项是段号 `MIN_LIGHT_SECTION + n`（−5 到 20），各个维度共用
/// 这个段号框。0..256 的维度（下界、末地）的光照段是 −1 到 16，落在第 4 到 21 项，框里别的项
/// 永远是空的。这样换算段号只减一个常数，光照传播里每读写一格都要换算一次，不用按维度现算。
///
/// One column's light sections. The arrays follow the overworld's light
/// sections: entry n is section `MIN_LIGHT_SECTION + n` (−5 to 20), a frame
/// every dimension shares. The 0..256 dimensions (nether, end) have light
/// sections −1 to 16, entries 4 to 21; the rest of the frame stays empty. Slot
/// arithmetic is one constant subtraction, done on every light read and write
/// during propagation, never recomputed per dimension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LightColumn {
    layers: [Option<DataLayer>; LIGHT_SECTION_COUNT],
    /// `sectionStates`：0 表示这一段不存光照。
    states: [u8; LIGHT_SECTION_COUNT],
    /// `columnsWithSources`：这一列打开了光照。
    light_on: bool,
    /// 哪几段已经记进 [`LightStorage::changed`]，第 n 位是第 n 段。搬走时要清掉。
    changed: u32,
}

impl LightColumn {
    /// 什么都没存，光照也没打开。
    pub(crate) const fn empty() -> Self {
        Self {
            layers: [const { None }; LIGHT_SECTION_COUNT],
            states: [0; LIGHT_SECTION_COUNT],
            light_on: false,
            changed: 0,
        }
    }

    /// 没有天空光的维度里一柱的「天空光」：什么都不存，只跟着方块光记「光照已打开」，
    /// 盒子里两层的开关就还是一致的。
    ///
    /// The "sky light" of a column in a dimension without sky light: stores
    /// nothing and only mirrors block light's enabled flag, so both layers of a
    /// box still agree on it.
    pub(crate) const fn unlit_sky(light_on: bool) -> Self {
        let mut column = Self::empty();
        column.light_on = light_on;
        column
    }

    /// 同一份内容，光照打开。模板柱用它：世界里每个区块都已经算过光照了。
    pub(crate) fn lit(mut self) -> Self {
        self.light_on = true;
        self
    }

    /// 按段号框里的光照数据和方块段重建一柱（两个数组都按 [`LightColumn`] 的段号框排）。
    ///
    /// 跨到相邻区块柱的邻居计数这里看不到：`sectionStates` 只按「哪些段存了
    /// 光照」记，存了光照的段标 `HAS_DATA`。放进 `ChunkStore` 时由
    /// `insert_column` 调用 [`rebind_area`](Self::rebind_area) 按目标世界重新登记。
    pub(crate) fn from_layers(
        mut layers: [Option<DataLayer>; LIGHT_SECTION_COUNT],
        has_blocks: &[bool; LIGHT_SECTION_COUNT],
        light_on: bool,
    ) -> Self {
        // 进了世界的光照多半不再变：换成共用的放法，引擎和给别人读的两份指着同一份数组。
        // Light rarely changes once in the world: share the arrays between the
        // engine's copy and the published one.
        layers.iter_mut().flatten().for_each(DataLayer::settle);
        let states = std::array::from_fn(|slot| {
            let mut state = 0;
            if has_blocks[slot] {
                state |= HAS_DATA;
            }
            if layers[slot].is_some() && !has_blocks[slot] {
                // 这一段只因为邻居而存着光照：记一个邻居，保证状态非 0，
                // 否则光照引擎会以为这一段不该存在。
                state |= 1;
            }
            state
        });
        Self {
            layers,
            states,
            light_on,
            changed: 0,
        }
    }

    /// 这一柱的光照是不是已经打开。
    pub(crate) const fn light_on(&self) -> bool {
        self.light_on
    }

    /// 发布出去的光照数据一样：`states` 只在引擎里有，别人读的那一份不记。
    pub(crate) fn has_same_data(&self, other: &Self) -> bool {
        self.layers == other.layers
    }

    /// 这一柱最低的存着光照的段；一段都没有时是 `i32::MAX`。
    pub(crate) fn lowest_stored_section(&self) -> i32 {
        self.layers
            .iter()
            .position(Option::is_some)
            .map_or(i32::MAX, |slot| slot as i32 + MIN_LIGHT_SECTION)
    }

    /// `getDataLayer`：这一段存的光照，没存时是 `None`。
    pub(crate) fn layer(&self, section_y: i32) -> Option<&DataLayer> {
        self.layers[slot(section_y)?].as_ref()
    }

    /// 取出这个世界高度的全部光照段（主世界 26 段），从最低的光照段起，给生成期光照组装
    /// 区块柱用。
    ///
    /// Return every light section of this world height (26 in the overworld),
    /// lowest first, for assembling a generated chunk column.
    pub(crate) fn into_layers(self, height: LevelHeight) -> Vec<Option<DataLayer>> {
        let first = frame_slot(height.min_light_section()).expect("世界在段号框里");
        self.layers
            .into_iter()
            .skip(first)
            .take(height.light_section_count())
            .map(|mut layer| {
                layer.iter_mut().for_each(DataLayer::settle);
                layer
            })
            .collect()
    }

    /// `getTopSectionY`：这一列最高的存光照的段再往上一段。一段都没有时是 `lowest_section`。
    pub(crate) fn top_section_y(&self, lowest_section: i32) -> i32 {
        self.layers
            .iter()
            .rposition(Option::is_some)
            .map_or(lowest_section, |slot| slot as i32 + MIN_LIGHT_SECTION + 1)
    }

    /// `getLightValue`：读这一柱里的一格。
    /// 天空光在没存光照的段里读上面最近一段的最底一层。
    pub(crate) fn light_value(
        &self,
        layer: LightLayer,
        section_y: i32,
        x: usize,
        y: usize,
        z: usize,
    ) -> u8 {
        match layer {
            LightLayer::Block => self.layer(section_y).map_or(0, |data| data.get(x, y, z)),
            LightLayer::Sky => self.sky_light_value(section_y, x, y, z),
        }
    }

    fn sky_light_value(&self, section_y: i32, x: usize, y: usize, z: usize) -> u8 {
        // 本段有光照就读原高度。缺段只找上方最近一层的底面，不必先扫描柱的两端。
        // Read the local height if present. A gap inherits the next stored layer's
        // bottom face, so there is no need to scan both ends of the column first.
        let offset = section_y.saturating_sub(MIN_LIGHT_SECTION);
        let mut local_y = if offset < 0 { 0 } else { y };
        for layer in self.layers.iter().skip(offset.max(0) as usize) {
            if let Some(data) = layer {
                return data.get(x, local_y, z);
            }
            local_y = 0;
        }
        FULL_LIGHT
    }
}

/// 没有这一项的下标。
const NONE: u32 = u32::MAX;

/// 四个水平邻居相对自己的区块偏移：西（x−1）、东（x+1）、北（z−1）、南（z+1）。
/// 第 `side` 项的对面是 `side ^ 1`。
const SIDES: [(i32, i32); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];

/// `to` 是 `from` 的哪一个水平邻居，不相邻时没有。
#[inline]
fn side_of(from: ChunkPos, to: ChunkPos) -> Option<usize> {
    match (to.x.wrapping_sub(from.x), to.z.wrapping_sub(from.z)) {
        (-1, 0) => Some(0),
        (1, 0) => Some(1),
        (0, -1) => Some(2),
        (0, 1) => Some(3),
        _ => None,
    }
}

/// 一个登记过的位置：自己的一份光照柱（没有时读模板）、版本号、在不在已加载集合里，
/// 还有四个水平邻居的下标。三样都空了就整项收回。
///
/// One registered position: its own light column (the template without
/// one), its revision, whether it is loaded, and the indices of its four
/// horizontal neighbours. The entry is released once all three are empty.
#[derive(Debug, Clone)]
struct Entry {
    pos: ChunkPos,
    column: Option<Box<LightColumn>>,
    /// 最后一次被写时拿到的版本号，见 [`LightStorage::revision`]。0 = 从没写过。
    revision: u64,
    /// 在已加载集合里。无限模式下恒为假，不看它。
    loaded: bool,
    /// 按 [`SIDES`] 排的四个邻居位置的下标，那个位置没登记时是 [`NONE`]。
    neighbors: [u32; 4],
}

impl Entry {
    /// 收回以后留在原处的空项：坐标不会被查到，也不连着任何邻居。
    const VACANT: Self = Self {
        pos: ChunkPos::new(i32::MIN, i32::MIN),
        column: None,
        revision: 0,
        loaded: false,
        neighbors: [NONE; 4],
    };

    fn is_empty(&self) -> bool {
        self.column.is_none() && self.revision == 0 && !self.loaded
    }
}

/// 上一次查到的项的下标。光照传播一格格往外走，下一次查的多半是同一柱或者它的邻居柱，
/// 先看这一项和它的四个邻居，不用每次都查哈希表。
///
/// 只读的查询也要更新它，所以是原子量（只用 `Relaxed`，和普通读写一样快）。给别人读的
/// 那一份会被好几条线程同时读，那边的查询不碰它（见 [`LightStorage::find_quietly`]），
/// 免得几条线程来回抢同一条缓存行。它只是提示：查到以后总要核对坐标。
///
/// The index of the entry found last. Propagation walks outward cell by
/// cell, so the next lookup is usually the same column or a neighbour of it;
/// checking that entry and its four links skips the hash table. Read-only
/// queries update it too, hence an atomic (`Relaxed` only, as cheap as a
/// plain access). The published copy is read by several threads at once;
/// its queries leave the hint alone (see [`LightStorage::find_quietly`]) so
/// threads do not fight over one cache line. It is only a hint: a hit is
/// always checked against the position.
#[derive(Debug)]
struct Hint(AtomicU32);

impl Hint {
    const fn new() -> Self {
        Self(AtomicU32::new(NONE))
    }

    #[inline]
    fn get(&self) -> u32 {
        self.0.load(Ordering::Relaxed)
    }

    #[inline]
    fn set(&self, index: u32) {
        self.0.store(index, Ordering::Relaxed);
    }
}

impl Clone for Hint {
    fn clone(&self) -> Self {
        Self(AtomicU32::new(self.get()))
    }
}

/// 一层光照的全部区块段。
///
/// 登记过的位置排在一个数组里（[`Entry`]），坐标到下标只有一张表；每一项记着四个水平邻居的
/// 下标，所以传播走到隔壁柱时按偏移直接取，不查表。没登记的位置：无限模式下读模板，
/// 已加载模式下没有柱（读成全空）。别的岛的柱不在这份存储里，和没加载一样。
///
/// All light sections of one layer. Registered positions live in one array
/// ([`Entry`]) with a single position-to-index table; each entry records its
/// four horizontal neighbours' indices, so propagation stepping into the next
/// column follows the link instead of the table. An unregistered position
/// reads the template in infinite mode and nothing (all empty) in loaded mode.
/// Another island's columns are not in this storage, exactly like unloaded ones.
#[derive(Debug, Clone)]
pub(crate) struct LightStorage {
    layer: LightLayer,
    /// 没有自己一份的区块柱都是这个样子。
    template: LightColumn,
    /// 登记过的位置。柱放在堆上（一柱约 450 字节，岛拆合每搬一柱只搬一个指针）。
    /// 收回的项留成空项，下标记进 `free` 以后再用，别的项的下标永远不变。
    ///
    /// Registered positions. Columns are boxed (about 450 bytes each, so a
    /// move copies one pointer). A released entry stays as a vacant slot whose
    /// index goes to `free` for reuse, so other entries never change index.
    entries: Vec<Entry>,
    /// `entries` 里空着可以再用的下标。
    free: Vec<u32>,
    /// 坐标到 `entries` 下标。和区块表一样用便宜的哈希。
    index: HashMap<ChunkPos, u32, ChunkHasherBuilder>,
    /// 上一次查到的下标，见 [`Hint`]。
    hint: Hint,
    /// `true` = 无限超平坦（每个位置都算加载，没登记的读模板）。`false` = 已加载模式，
    /// 只有 [`Entry::loaded`] 的位置有柱：别的位置段状态全 0、没有数据层、也不接受任何写入。
    infinite: bool,
    /// 生成期直接读取最终光照，不发布增量，也没有区块版本的读者。
    /// Generation reads the final layers directly, with no delta or revision consumers.
    track_changes: bool,
    /// `currentLowestY`：存过光照的最低区块段，只降不升。
    lowest_section: i32,
    /// `toRemove`：这一轮结束时要丢掉的段。
    to_remove: BTreeSet<SectionPos>,
    /// `sectionsAffectedByLightUpdates`：这一轮写过的段和它们的邻居。
    // Many individual cells hit the same few sections. Deduplicate with
    // the coordinate hasher and restore sorted order once at publication.
    affected: HashSet<SectionPos, ChunkHasherBuilder>,
    /// 最近一次只登记了一个段（写的格子六个邻居都在同一段里）时登记的那一段，已经在
    /// `affected` 里。同一段里接着写就不用再插一次。`affected` 被取走或拆开时清掉。
    ///
    /// The section last recorded by a write whose six neighbours share its
    /// section; it is already in `affected`. Cleared whenever `affected` is taken
    /// or split.
    last_affected: Option<SectionPos>,
    /// `changedSections`：上次 [`publish`](Self::publish) 以后数据变过的段，写过、新建、丢掉的都算。
    changed: Vec<SectionPos>,
    has_inconsistencies: bool,
    /// 发出去的最后一个版本号。
    last_revision: u64,
    /// 世界高度（官方 `LayerLightSectionStorage` 拿 `LevelHeightAccessor`）。段号换算不用它：
    /// 柱里的数组按共用的段号框排；矮的维度不会往框里自己的范围外写，写入的地方都断言了。
    height: LevelHeight,
}

/// 光照段在区块柱数组里的下标（[`LightColumn`] 的段号框）。超出框时没有。
#[inline]
fn slot(y: i32) -> Option<usize> {
    usize::try_from(y - MIN_LIGHT_SECTION)
        .ok()
        .filter(|&slot| slot < LIGHT_SECTION_COUNT)
}

/// 同 [`slot`]，给不在热路径上的换算用。
pub(crate) fn frame_slot(y: i32) -> Option<usize> {
    slot(y)
}

/// 方块在区块段里的坐标。
fn local(pos: BlockPos) -> (usize, usize, usize) {
    (
        (pos.x & 15) as usize,
        (pos.y & 15) as usize,
        (pos.z & 15) as usize,
    )
}

/// 没加载的位置读到的柱。
fn empty_column() -> &'static LightColumn {
    static EMPTY: std::sync::OnceLock<LightColumn> = std::sync::OnceLock::new();
    EMPTY.get_or_init(LightColumn::empty)
}

impl LightStorage {
    /// `template` 是所有没写过的区块柱的样子，`lowest_section` 是它们存过的最低段，
    /// `height` 是世界高度，它的光照段必须都在段号框里（三个原版维度都在）。
    pub(crate) fn new(
        layer: LightLayer,
        template: LightColumn,
        lowest_section: i32,
        height: LevelHeight,
    ) -> Self {
        assert!(
            frame_slot(height.min_light_section()).is_some()
                && frame_slot(height.min_light_section() + height.light_section_count() as i32 - 1)
                    .is_some(),
            "世界高度超出了光照柱的段号框"
        );
        Self {
            layer,
            template,
            entries: Vec::new(),
            free: Vec::new(),
            index: HashMap::default(),
            hint: Hint::new(),
            infinite: true,
            track_changes: true,
            lowest_section,
            to_remove: BTreeSet::new(),
            affected: HashSet::default(),
            last_affected: None,
            changed: Vec::new(),
            has_inconsistencies: false,
            last_revision: 0,
            height,
        }
    }

    /// 仅供一次性生成光照使用。
    pub(super) fn for_generation(layer: LightLayer, height: LevelHeight) -> Self {
        let mut storage = Self::new(layer, LightColumn::empty(), i32::MAX, height);
        storage.track_changes = false;
        storage
    }

    /// 生成时每个有光照的柱都从全局最低段连续存储，才不会跨过空段传播。
    /// Contiguous storage down to the common bottom excludes propagation across gaps.
    pub(super) fn has_generation_gaps(&self) -> bool {
        debug_assert!(!self.track_changes);
        self.entries
            .iter()
            .filter_map(|entry| entry.column.as_deref())
            .any(|column| {
                (self.lowest_section..column.top_section_y(self.lowest_section))
                    .any(|y| column.layer(y).is_none())
            })
    }

    /// 世界高度。
    pub(crate) fn height(&self) -> LevelHeight {
        self.height
    }

    /// 这一段在这个世界的光照段范围里，写入前断言用。
    fn in_world(&self, section_y: i32) -> bool {
        let min = self.height.min_light_section();
        (min..min + self.height.light_section_count() as i32).contains(&section_y)
    }

    /// 这个位置登记在哪一项，先看上一次查到的那一项和它的四个邻居，都不是才查表。
    /// 引擎自己那一份用：传播时一格格查，几乎总落在上一次的柱或者它隔壁。
    ///
    /// The entry of this position: the last entry found and its four links
    /// first, the table only when neither matches. For the engine's own copy,
    /// whose lookups during propagation almost always land in the previous
    /// column or next to it.
    #[inline(always)]
    fn find(&self, pos: ChunkPos) -> Option<usize> {
        let hint = self.hint.get();
        if let Some(entry) = self.entries.get(hint as usize) {
            if entry.pos == pos {
                return Some(hint as usize);
            }
            // 提示总指着活着的项，它的邻居链接是全的：隔壁没链接就是没登记。
            // The hint always names a live entry with complete links: no link
            // next door means nothing is registered there.
            if let Some(side) = side_of(entry.pos, pos) {
                let next = entry.neighbors[side];
                if next == NONE {
                    return None;
                }
                self.hint.set(next);
                return Some(next as usize);
            }
        }
        let found = self.index.get(&pos).copied()?;
        self.hint.set(found);
        Some(found as usize)
    }

    /// 同 [`find`](Self::find)，但只查表、不碰提示。给别人读的那一份会被好几条线程
    /// 同时读，从那边来的查询走这里。
    ///
    /// Like [`find`](Self::find) through the table only, leaving the hint
    /// alone; queries on the published copy, read by several threads at once,
    /// come here.
    #[inline]
    fn find_quietly(&self, pos: ChunkPos) -> Option<usize> {
        self.index.get(&pos).map(|&index| index as usize)
    }

    /// 这个位置的项，没登记过就新登记一项并和四个邻居互相连上。
    fn entry_or_insert(&mut self, pos: ChunkPos) -> usize {
        if let Some(index) = self.find(pos) {
            return index;
        }
        let index = match self.free.pop() {
            Some(index) => index as usize,
            None => {
                self.entries.push(Entry::VACANT);
                self.entries.len() - 1
            }
        };
        let id = u32::try_from(index).expect("光照柱的项数放得进 u32");
        assert!(id != NONE, "光照柱的项数放得进 u32");
        let mut neighbors = [NONE; 4];
        for (side, (dx, dz)) in SIDES.into_iter().enumerate() {
            let next = ChunkPos::new(pos.x.wrapping_add(dx), pos.z.wrapping_add(dz));
            if let Some(&other) = self.index.get(&next) {
                neighbors[side] = other;
                self.entries[other as usize].neighbors[side ^ 1] = id;
            }
        }
        self.entries[index] = Entry {
            pos,
            column: None,
            revision: 0,
            loaded: false,
            neighbors,
        };
        self.index.insert(pos, id);
        self.hint.set(id);
        index
    }

    /// 收回一项：从表里去掉，四个邻居断开指向它的链接，下标留着以后再用。
    fn release(&mut self, index: usize) {
        let entry = mem::replace(&mut self.entries[index], Entry::VACANT);
        self.index.remove(&entry.pos);
        for (side, next) in entry.neighbors.into_iter().enumerate() {
            if next != NONE {
                self.entries[next as usize].neighbors[side ^ 1] = NONE;
            }
        }
        if self.hint.get() as usize == index {
            self.hint.set(NONE);
        }
        self.free.push(index as u32);
    }

    /// 切到已加载模式：只有 `loaded` 里的坐标有柱。
    /// 无限模式传 `None`。已加载模式之外的位置读成 `EMPTY_COLUMN`。
    pub(crate) fn set_loaded(&mut self, loaded: Option<HashSet<ChunkPos, ChunkHasherBuilder>>) {
        for entry in &mut self.entries {
            entry.loaded = false;
        }
        self.infinite = loaded.is_none();
        for pos in loaded.into_iter().flatten() {
            let index = self.entry_or_insert(pos);
            self.entries[index].loaded = true;
        }
        let empty: Vec<usize> = self
            .index
            .values()
            .map(|&index| index as usize)
            .filter(|&index| self.entries[index].is_empty())
            .collect();
        for index in empty {
            self.release(index);
        }
    }

    /// 增量登记一个已加载位置，避免每次加载都克隆整张集合。
    pub(crate) fn add_loaded(&mut self, pos: ChunkPos) {
        if !self.infinite {
            let index = self.entry_or_insert(pos);
            self.entries[index].loaded = true;
        }
    }

    /// 增量注销一个已加载位置，并把它的光照柱真的删掉。
    pub(crate) fn remove_loaded(&mut self, pos: ChunkPos) {
        if let Some(index) = self.find(pos) {
            self.release(index);
        }
    }

    /// 这个位置在这层光照里有没有柱。无限模式恒为真（没写过的柱读模板）。
    /// 已加载模式下集合外恒为假，集合内按有没有存过自己的一份算。
    pub(crate) fn has_column(&self, pos: ChunkPos) -> bool {
        self.infinite
            || self
                .find_quietly(pos)
                .is_some_and(|index| self.entries[index].loaded)
    }

    pub(crate) fn layer_kind(&self) -> LightLayer {
        self.layer
    }

    fn is_loaded(&self, pos: ChunkPos) -> bool {
        self.infinite
            || self
                .find(pos)
                .is_some_and(|index| self.entries[index].loaded)
    }

    /// 按查到的项给出这个位置读到的柱：没加载的是空柱，加载了而没有自己一份的是模板。
    #[inline(always)]
    fn column_of(&self, found: Option<usize>) -> &LightColumn {
        match found {
            Some(index) => {
                let entry = &self.entries[index];
                if self.infinite || entry.loaded {
                    entry.column.as_deref().unwrap_or(&self.template)
                } else {
                    empty_column()
                }
            }
            None if self.infinite => &self.template,
            None => empty_column(),
        }
    }

    #[inline(always)]
    fn column(&self, pos: ChunkPos) -> &LightColumn {
        self.column_of(self.find(pos))
    }

    /// 同 [`column`](Self::column)，不碰提示（见 [`find_quietly`](Self::find_quietly)）。
    fn column_quietly(&self, pos: ChunkPos) -> &LightColumn {
        self.column_of(self.find_quietly(pos))
    }

    /// 这个位置自己的一份柱，没有的话先从模板复制。
    fn own_column(&mut self, index: usize) -> &mut LightColumn {
        let template = &self.template;
        self.entries[index]
            .column
            .get_or_insert_with(|| Box::new(template.clone()))
    }

    /// 要写这个区块柱了，没有自己一份的话先从模板复制。所有写都经过这里，每次换一个新的版本号。
    /// 已加载模式下没加载的位置不能通过这里建柱（调用方先问 `is_loaded`）。
    fn column_mut(&mut self, pos: ChunkPos) -> &mut LightColumn {
        debug_assert!(self.is_loaded(pos), "没加载的位置不该写入光照柱");
        let index = self.assign_revision(pos);
        self.own_column(index)
    }

    /// 这个区块柱写过，内容可能和模板不同。
    pub(crate) fn is_materialized(&self, pos: ChunkPos) -> bool {
        self.find_quietly(pos)
            .is_some_and(|index| self.entries[index].column.is_some())
    }

    /// 这个区块柱的版本号。每写一次都换成没用过的新值，没写过的柱是 0，
    /// 所以两次读到的值相同就说明中间没写过。
    ///
    /// 不看受影响的段：一轮结束时丢掉的段不算受影响，区块包里却少了它们。
    /// 别人读的那一份只在 [`publish`](Self::publish) 时被写，所以它的版本号跟着发布走。
    pub(crate) fn revision(&self, pos: ChunkPos) -> u64 {
        self.find_quietly(pos)
            .map_or(0, |index| self.entries[index].revision)
    }

    /// 复制一个区块柱的光照，算模板的时候用。复制出来的不带“变过”的记号。
    pub(crate) fn column_at(&self, pos: ChunkPos) -> LightColumn {
        LightColumn {
            changed: 0,
            ..self.column_quietly(pos).clone()
        }
    }

    /// `getBottomSectionY`。
    pub(crate) fn lowest_section(&self) -> i32 {
        self.lowest_section
    }

    /// 这一柱的 26 个段状态，给测试核对登记/注销用。
    pub(crate) fn states_at(&self, pos: ChunkPos) -> [u8; LIGHT_SECTION_COUNT] {
        self.column_quietly(pos).states
    }

    /// 每个有柱的位置，状态非 0 的段都存着数据层（测试用）。
    #[cfg(test)]
    pub(crate) fn debug_states_have_layers(&self) -> bool {
        self.entries
            .iter()
            .filter_map(|entry| entry.column.as_deref())
            .all(|column| {
                (0..LIGHT_SECTION_COUNT)
                    .all(|slot| column.states[slot] == 0 || column.layers[slot].is_some())
            })
    }

    /// `getDataLayer`：这一段存的光照，没存时是 `None`。
    pub(crate) fn layer(&self, section: SectionPos) -> Option<&DataLayer> {
        self.column(section.chunk()).layer(section.y)
    }

    /// 同 [`layer`](Self::layer)，给别人读的那一份用，不碰提示。
    pub(crate) fn layer_quietly(&self, section: SectionPos) -> Option<&DataLayer> {
        self.column_quietly(section.chunk()).layer(section.y)
    }

    /// `storingLightForSection`。
    pub(crate) fn storing_light_for_section(&self, section: SectionPos) -> bool {
        self.layer(section).is_some()
    }

    /// `getStoredLevel`。调用方先确认这一段存着光照，官方在这里不检查。
    pub(crate) fn stored_level(&self, pos: BlockPos) -> u8 {
        self.stored_level_if_storing(pos)
            .expect("只读存着光照的区块段")
    }

    /// `storingLightForSection` 接着 `getStoredLevel`：这一格所在的段存着光照时是它的值，
    /// 不存时是 `None`。传播时每一格都要先问再读，合在一起只查一次区块柱。
    ///
    /// `storingLightForSection` followed by `getStoredLevel`, with one column lookup.
    #[inline]
    pub(crate) fn stored_level_if_storing(&self, pos: BlockPos) -> Option<u8> {
        let (x, y, z) = local(pos);
        self.layer(SectionPos::of(pos))
            .map(|layer| layer.get(x, y, z))
    }

    /// `setStoredLevel`：写一格，记下受影响的段。调用方先确认这一段存着光照（官方也是），
    /// 所以这里不再像 [`layer_to_write`](Self::layer_to_write) 那样先查一遍。
    ///
    /// Callers check that the section stores light first, as vanilla does, so
    /// this skips the repeated check in [`layer_to_write`](Self::layer_to_write).
    pub(crate) fn set_stored_level(&mut self, pos: BlockPos, level: u8) {
        let (x, y, z) = local(pos);
        let section = SectionPos::of(pos);
        debug_assert!(
            self.storing_light_for_section(section),
            "只写存着光照的区块段"
        );
        self.slot_to_write(section)
            .and_then(Option::as_mut)
            .expect("只写存着光照的区块段")
            .set(x, y, z, level);
        if self.track_changes {
            self.mark_affected_around(pos);
        }
    }

    /// `getDataLayerToWrite`：直接改整段，不记受影响的段。
    pub(crate) fn layer_to_write(&mut self, section: SectionPos) -> Option<&mut DataLayer> {
        if !self.storing_light_for_section(section) {
            return None;
        }
        self.slot_to_write(section)?.as_mut()
    }

    /// 要改这一段的数据了：没有自己一份的区块柱先从模板复制，这一段记进 [`changed`](Self::changed)。
    /// 和 [`column_mut`](Self::column_mut) 一样换一个新的版本号；这里要同时改 `changed`，所以没法直接调它。
    fn slot_to_write(&mut self, section: SectionPos) -> Option<&mut Option<DataLayer>> {
        let slot = slot(section.y)?;
        debug_assert!(
            self.in_world(section.y),
            "段 {} 在世界的光照段外",
            section.y
        );
        let index = self.assign_revision(section.chunk());
        let template = &self.template;
        let column = self.entries[index]
            .column
            .get_or_insert_with(|| Box::new(template.clone()));
        if self.track_changes && column.changed & (1 << slot) == 0 {
            column.changed |= 1 << slot;
            self.changed.push(section);
        }
        Some(&mut column.layers[slot])
    }

    pub(super) fn batch_sections(
        &self,
    ) -> (&[SectionPos], &HashSet<SectionPos, ChunkHasherBuilder>) {
        (&self.changed, &self.affected)
    }

    pub(super) fn apply_batch(
        &mut self,
        changed: &[(SectionPos, DataLayer)],
        affected: &[SectionPos],
    ) {
        // Keep the original first-write order. publish() applies these to
        // the visible copy in that order, including its revision counters.
        for (section, layer) in changed {
            let target = self
                .slot_to_write(*section)
                .and_then(Option::as_mut)
                .expect("a replayed lamp update cannot create a light section");
            target.clone_from(layer);
        }
        self.affected.extend(affected.iter().copied());
    }

    /// `swapSectionMap` 的前半：把上次以后变过的段抄进 `visible`，别人从那里读光照。
    pub(crate) fn publish(&mut self, visible: &mut LightStorage) {
        for section in mem::take(&mut self.changed) {
            let slot = slot(section.y).expect("记下的段都在光照的高度范围里");
            let column = self
                .find(section.chunk())
                .and_then(|index| self.entries[index].column.as_deref_mut())
                .expect("记下的段所在的区块柱已经有了自己的一份");
            column.changed &= !(1 << slot);
            visible.column_mut(section.chunk()).layers[slot] = column.layers[slot].clone();
        }
        visible.lowest_section = self.lowest_section;
    }

    /// `lightOnInSection`。
    pub(crate) fn light_on(&self, pos: ChunkPos) -> bool {
        self.column(pos).light_on
    }

    /// `setLightEnabled`。
    pub(crate) fn set_light_enabled(&mut self, pos: ChunkPos, enable: bool) {
        if self.light_on(pos) != enable {
            self.column_mut(pos).light_on = enable;
        }
    }

    fn state(&self, section: SectionPos) -> u8 {
        slot(section.y).map_or(0, |slot| self.column(section.chunk()).states[slot])
    }

    /// 区块束搬进或搬出一个世界之后，按**目标世界此刻的方块**重算 `pos` 和 8 个邻居柱
    /// 的 `sectionStates`，照官方 `ThreadedLevelLightEngine.initializeLight`（登记）和
    /// `updateChunkStatus`（注销）的定义：HAS_DATA 位是这一段自己有没有方块，
    /// 低 5 位是 26 个邻居段里有方块的个数。
    ///
    /// 盒子自带的 `sectionStates` 是来源世界的，单独插进一圈不同的邻居中间就不对了，
    /// 所以这里不用它，而是从 `chunks` 重新算整片 3×3 邻域。平坦世界里每个位置都有
    /// 同样的方块，算出来的值和模板相同，一整片相邻区块一起搬时一次都不写。
    ///
    /// 不经过 `putSectionState`：盒子里装的是已经算好的光照数据，它的
    /// `initializeSection` 会用默认值覆盖掉。这里对光照数据只做一件事——
    /// **状态非 0 而还没有数据层的段，补建一层**（内容照 `createDataLayer`）。
    /// 引擎只往存着数据层的段里传光（[`storing_light_for_section`](Self::storing_light_for_section)），
    /// 不补的话，因为新邻居才需要存光的段永远是黑的。
    ///
    /// 反过来，状态变成 0 的段**不丢数据层**。官方是在很远的地方才真正卸载区块
    /// （加载等级 45 以外），那里的邻居早就不发给客户端了；这里在紧挨着可见范围的
    /// 地方就把区块收走，邻居段里从它那边照过来的光要原样留着，等它回来时两边才对得上。
    /// 多留的数据层不影响读数；以后那一段的状态再从 0 变成非 0 时，
    /// `putSectionState` 照常重新初始化它。
    ///
    /// 返回这次补建了数据层的段。补建会换掉那一柱的版本号（区块包里多了一段）。
    pub(crate) fn rebind_area(&mut self, area: &SectionStatesAround) -> Vec<SectionPos> {
        let mut created = Vec::new();
        for &(column, states) in &area.columns {
            // 已加载模式只重算有柱的邻居；没加载的柱在算邻居计数时按
            // 「没有方块」计入，但不能给它建柱。
            if self.has_column(column) {
                self.rebind_column(column, states, &mut created);
            }
        }
        created
    }

    /// 把一柱的段状态换成 `states`，并给状态非 0 却没有数据层的段补建一层。
    fn rebind_column(
        &mut self,
        pos: ChunkPos,
        states: [u8; LIGHT_SECTION_COUNT],
        created: &mut Vec<SectionPos>,
    ) {
        let current = self.column(pos);
        let missing =
            |column: &LightColumn, slot: usize| states[slot] != 0 && column.layers[slot].is_none();
        if !(0..LIGHT_SECTION_COUNT).any(|slot| missing(current, slot)) {
            if current.states != states {
                // 只有计数变了：存着的光照数据一段没动，区块包不变，不换版本号。
                let index = self.entry_or_insert(pos);
                self.own_column(index).states = states;
            }
            return;
        }
        // 自下而上，和官方 `initializeLight` 逐段登记的顺序一致：天空光新建的一层
        // 照抄它上面最近一层的最底一片，上面没有就是全亮（或者这一列还没开光照时全暗）。
        self.column_mut(pos).states = states;
        for slot in 0..LIGHT_SECTION_COUNT {
            if !missing(self.column(pos), slot) {
                continue;
            }
            let section = SectionPos::new(pos.x, slot as i32 + MIN_LIGHT_SECTION, pos.z);
            let layer = self.create_data_layer(section);
            self.column_mut(pos).layers[slot] = Some(layer);
            self.lowest_section = self.lowest_section.min(section.y);
            created.push(section);
        }
    }

    /// `updateSectionStatus`：这一段变空了或者有了方块，它和 26 个邻居存不存光照可能跟着变。
    pub(crate) fn update_section_status(&mut self, section: SectionPos, empty: bool) {
        let state = self.state(section);
        let updated = if empty {
            state & !HAS_DATA
        } else {
            state | HAS_DATA
        };
        if state == updated {
            return;
        }
        self.put_section_state(section, updated);
        let increment = if empty { -1 } else { 1 };
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if (dx, dy, dz) != (0, 0, 0) {
                        self.add_neighbor_count(section.offset(dx, dy, dz), increment);
                    }
                }
            }
        }
    }

    fn add_neighbor_count(&mut self, section: SectionPos, increment: i32) {
        // 方块变化引起的邻居计数落到没加载的位置时直接丢掉：不能因此给
        // 没加载的位置造出一柱。它加载进来时 `rebind_area` 会按当时的方块重算。
        if !self.is_loaded(section.chunk()) {
            return;
        }
        let state = self.state(section);
        let count = i32::from(state & NEIGHBOR_COUNT) + increment;
        assert!(
            (0..=MAX_NEIGHBORS).contains(&count),
            "邻居数 {count} 超出了 0 到 26"
        );
        self.put_section_state(section, state & !NEIGHBOR_COUNT | count as u8);
    }

    /// `putSectionState`：从 0 变成非 0 时开始存光照，变回 0 时这一轮结束后丢掉。
    fn put_section_state(&mut self, section: SectionPos, state: u8) {
        let slot = slot(section.y).expect("只有世界上下各多一段的范围里才有光照");
        debug_assert!(
            self.in_world(section.y),
            "段 {} 在世界的光照段外",
            section.y
        );
        let previous = self.state(section);
        if previous == state {
            return;
        }
        self.column_mut(section.chunk()).states[slot] = state;
        if previous == 0 {
            self.initialize_section(section);
        } else if state == 0 {
            self.to_remove.insert(section);
            self.has_inconsistencies = true;
        }
    }

    /// `initializeSection`。这一轮刚要丢掉的段不用重新建，原来的数据还在。
    fn initialize_section(&mut self, section: SectionPos) {
        if self.to_remove.remove(&section) {
            return;
        }
        let layer = self.create_data_layer(section);
        *self
            .slot_to_write(section)
            .expect("只有世界上下各多一段的范围里才有光照") = Some(layer);
        self.lowest_section = self.lowest_section.min(section.y);
        if self.track_changes {
            self.mark_section_and_neighbors_as_affected(section);
        }
        self.has_inconsistencies = true;
    }

    /// `createDataLayer`。方块光从 0 开始。天空光下面有段时照抄上面那段的最底一层，
    /// 不然看这一列开没开光照：开了是 15，没开是 0。
    fn create_data_layer(&self, section: SectionPos) -> DataLayer {
        if self.layer == LightLayer::Block {
            return DataLayer::EMPTY;
        }
        let top = self.top_section_y(section.chunk());
        if top != self.lowest_section && section.y < top {
            // 官方在这里一直往上找到有数据的段为止，靠的是「`y < topSection` 就一定有一段
            // 在上面」。这里不成立：状态回到 0 的段留着数据层（见 [`Self::rebind_area`]），
            // 这一段自己留下的那一层可以正好是这一列最高的一层，上面什么都没有，照官方
            // 的写法就永远找不完。只在这一列存着数据的范围里找；上面没有时，这一段就是
            // 这一列最高的段，走下面「最高一段」的分支。
            // Vanilla searches upward here until it meets a stored section, relying
            // on `y < topSection` meaning one exists above. That does not hold here:
            // a section whose state returned to 0 keeps its data layer (see
            // [`Self::rebind_area`]), so this section's own leftover layer can be
            // the highest one of the column with nothing above it, and the vanilla
            // loop would never end. Search only the stored range of the column; with
            // nothing above, this section is the column's top and takes the
            // top-section branch below.
            let column = self.column(section.chunk());
            if let Some(layer) = (section.y + 1..top).find_map(|y| column.layer(y)) {
                return layer.repeat_first_layer();
            }
        }
        if self.light_on(section.chunk()) {
            DataLayer::Filled(FULL_LIGHT)
        } else {
            DataLayer::EMPTY
        }
    }

    pub(crate) fn has_inconsistencies(&self) -> bool {
        self.has_inconsistencies
    }

    /// `markNewInconsistencies`：一轮结束时丢掉不再存光照的段。
    pub(crate) fn mark_new_inconsistencies(&mut self) {
        if !mem::take(&mut self.has_inconsistencies) {
            return;
        }
        for section in mem::take(&mut self.to_remove) {
            if let Some(slot) = self.slot_to_write(section) {
                *slot = None;
            }
        }
    }

    /// 这一轮写过的段，取走以后清空。
    pub(crate) fn take_affected(&mut self) -> BTreeSet<SectionPos> {
        self.last_affected = None;
        self.affected.drain().collect()
    }

    /// `SectionPos.aroundAndAtBlockPos`：这一格和它 6 个邻居所在的段。
    fn mark_affected_around(&mut self, pos: BlockPos) {
        // 六个邻居都在同一段里时只有这一段；和上次登记的一样就已经在集合里了。
        let inside = |value: i32| (1..=14).contains(&(value & 15));
        if inside(pos.x) && inside(pos.y) && inside(pos.z) {
            let section = SectionPos::of(pos);
            if self.last_affected != Some(section) {
                self.affected.insert(section);
                self.last_affected = Some(section);
            }
            return;
        }
        let range = |value: i32| ((value - 1) >> 4)..=((value + 1) >> 4);
        for x in range(pos.x) {
            for y in range(pos.y) {
                for z in range(pos.z) {
                    self.affected.insert(SectionPos::new(x, y, z));
                }
            }
        }
    }

    /// `markSectionAndNeighborsAsAffected`。
    fn mark_section_and_neighbors_as_affected(&mut self, section: SectionPos) {
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    self.affected.insert(section.offset(dx, dy, dz));
                }
            }
        }
    }

    /// `getTopSectionY`：这一列最高的存光照的段再往上一段。一段都没有时是 [`lowest_section`](Self::lowest_section)。
    pub(crate) fn top_section_y(&self, pos: ChunkPos) -> i32 {
        self.column(pos).top_section_y(self.lowest_section)
    }

    /// 把整个区块柱搬走，这个位置回到模板柱，并换上这个存储里从没用过的版本号。
    /// 只在光照全部算完时调用：这时一轮一清的登记簿都是空的，柱里也没有没发布的段。
    pub(crate) fn take_column(&mut self, pos: ChunkPos) -> LightColumn {
        debug_assert!(self.is_settled(pos), "只在光照全部算完时搬走区块柱");
        let own = self
            .find(pos)
            .and_then(|index| self.entries[index].column.take());
        let mut column = own.map_or_else(|| self.template.clone(), |column| *column);
        column.changed = 0;
        self.assign_revision(pos);
        column
    }

    /// 放进一个区块柱，换上这个存储里从没用过的版本号。引擎和给别人读的那份各放一份。
    pub(crate) fn insert_column(&mut self, pos: ChunkPos, column: &LightColumn) {
        debug_assert!(column.changed == 0, "放进来的柱没有没发布的段");
        let index = self.entry_or_insert(pos);
        self.entries[index].column = Some(Box::new(column.clone()));
        self.lowest_section = self.lowest_section.min(column.lowest_stored_section());
        self.assign_revision(pos);
    }

    /// 岛拆分：把 `chunks` 里的柱、版本号和已加载登记整批搬进一份新存储（岛的实施计划
    /// 3.3）。不重算邻居段状态：调用方保证搬走的这一片和留下的已加载柱不相邻，两边的
    /// 段状态本来就按「对面没加载」算好了。版本号原样带走、计数器两边都从现在的值接着发，
    /// 所以同一个位置的版本号永不重复（合并时取较大的计数器）。`lowest_section` 两边都
    /// 沿用：它只降不升，合并时取较小值，等于从没拆过。
    ///
    /// Island split: move the columns, revisions and loaded marks of `chunks`
    /// into a new storage in one batch, without recomputing neighbour section
    /// states (the caller guarantees the two parts are not adjacent). Revisions
    /// move verbatim and both counters continue from the current value, so a
    /// position never sees the same revision twice. `lowest_section` is kept on
    /// both sides; it only decreases and a merge takes the minimum.
    pub(crate) fn split_off(&mut self, chunks: &BTreeSet<ChunkPos>) -> Self {
        // 先按要搬的个数留好位置，免得一边搬一边扩表重排。
        let capacity = chunks.len().min(self.index.len());
        let mut out = Self {
            layer: self.layer,
            template: self.template.clone(),
            entries: Vec::with_capacity(capacity),
            free: Vec::new(),
            index: HashMap::with_capacity_and_hasher(capacity, Default::default()),
            hint: Hint::new(),
            infinite: self.infinite,
            track_changes: self.track_changes,
            lowest_section: self.lowest_section,
            to_remove: BTreeSet::new(),
            affected: HashSet::default(),
            last_affected: None,
            changed: Vec::new(),
            has_inconsistencies: self.has_inconsistencies,
            last_revision: self.last_revision,
            height: self.height,
        };
        for &pos in chunks {
            let Some(index) = self.find_quietly(pos) else {
                continue;
            };
            let entry = &mut self.entries[index];
            let (column, revision, loaded) = (entry.column.take(), entry.revision, entry.loaded);
            self.release(index);
            if column.is_none() && revision == 0 && !loaded {
                continue;
            }
            let moved = out.entry_or_insert(pos);
            let target = &mut out.entries[moved];
            target.column = column;
            target.revision = revision;
            target.loaded = loaded;
        }
        // 一轮一清的登记簿在光照算完时都是空的；保险起见也按区块分开。
        let inside = |section: &SectionPos| chunks.contains(&section.chunk());
        let (moved, kept) = mem::take(&mut self.to_remove).into_iter().partition(inside);
        (out.to_remove, self.to_remove) = (moved, kept);
        let (moved, kept) = mem::take(&mut self.affected).into_iter().partition(inside);
        (out.affected, self.affected) = (moved, kept);
        self.last_affected = None;
        let (moved, kept) = mem::take(&mut self.changed).into_iter().partition(inside);
        (out.changed, self.changed) = (moved, kept);
        out
    }

    /// 岛合并：把另一份存储整批并进来，[`Self::split_off`] 的逆操作。调用方保证两边的
    /// 已加载柱不相邻。
    ///
    /// Island merge: the inverse of [`Self::split_off`]. The caller guarantees
    /// the two sides' loaded columns are not adjacent.
    pub(crate) fn absorb(&mut self, other: Self) {
        debug_assert_eq!(self.layer, other.layer);
        debug_assert_eq!(self.height, other.height, "不同维度的光照不能合并");
        let Self {
            mut entries,
            index,
            infinite: other_infinite,
            ..
        } = other;
        for (pos, from) in index {
            let entry = mem::replace(&mut entries[from as usize], Entry::VACANT);
            if entry.is_empty() {
                continue;
            }
            let into = self.entry_or_insert(pos);
            let target = &mut self.entries[into];
            if entry.column.is_some() {
                target.column = entry.column;
            }
            // 那边只剩卸载后的旧版本号、这边已经加载着的，留这边的。
            // Keep ours when the chunk is loaded here and the other side only has the revision
            // left by an unload.
            if entry.revision != 0 && (entry.loaded || !target.loaded) {
                target.revision = entry.revision;
            }
            // 已加载登记只在两边都是已加载模式时并过来。
            // Loaded marks merge only when both sides are in loaded mode.
            if !self.infinite && !other_infinite && entry.loaded {
                target.loaded = true;
            }
        }
        self.lowest_section = self.lowest_section.min(other.lowest_section);
        self.last_revision = self.last_revision.max(other.last_revision);
        self.to_remove.extend(other.to_remove);
        self.affected.extend(other.affected);
        self.changed.extend(other.changed);
        self.has_inconsistencies |= other.has_inconsistencies;
    }

    /// 这个位置和它那一轮有关的登记簿都清干净了。
    fn is_settled(&self, pos: ChunkPos) -> bool {
        !self.to_remove.iter().any(|section| section.chunk() == pos)
            && !self.affected.iter().any(|section| section.chunk() == pos)
            && !self.changed.iter().any(|section| section.chunk() == pos)
            && self.column(pos).changed == 0
            && !self.has_inconsistencies
    }

    /// 给这个区块柱记下一个从没用过的版本号，返回它的项。生成期只登记项，不记版本号。
    ///
    /// Give this column a revision never used before and return its entry. Generation
    /// only registers the entry and records no revision.
    fn assign_revision(&mut self, pos: ChunkPos) -> usize {
        let index = self.entry_or_insert(pos);
        if self.track_changes {
            self.last_revision += 1;
            self.entries[index].revision = self.last_revision;
        }
        index
    }

    /// `hasLightDataAtOrBelow`。
    pub(crate) fn has_light_data_at_or_below(&self, y: i32) -> bool {
        y >= self.lowest_section
    }

    /// `isAboveData`：这一段在这一列所有存光照的段上面。
    pub(crate) fn is_above_data(&self, section: SectionPos) -> bool {
        let top = self.top_section_y(section.chunk());
        top == self.lowest_section || section.y >= top
    }

    /// `getLightValue`：别人读到的光照。
    pub(crate) fn light_value(&self, pos: BlockPos) -> u8 {
        let section = SectionPos::of(pos);
        let (x, y, z) = local(pos);
        self.column_quietly(section.chunk())
            .light_value(self.layer, section.y, x, y, z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGIN: SectionPos = SectionPos::new(0, -4, 0);

    fn sky() -> LightStorage {
        LightStorage::new(
            LightLayer::Sky,
            LightColumn::empty(),
            i32::MAX,
            LevelHeight::OVERWORLD,
        )
    }

    #[test]
    fn a_section_with_blocks_stores_light_for_itself_and_its_neighbors() {
        let mut storage = sky();
        storage.update_section_status(ORIGIN, false);

        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    assert!(storage.storing_light_for_section(ORIGIN.offset(dx, dy, dz)));
                }
            }
        }
        assert!(!storage.storing_light_for_section(ORIGIN.offset(0, 2, 0)));
        assert_eq!(storage.lowest_section(), -5);
        assert_eq!(storage.top_section_y(ChunkPos::new(0, 0)), -2);
    }

    /// 回归（岛被判死的真正原因）：邻居计数回到 0 的段留着数据层。它要是这一列最高的
    /// 一层，以后状态再从 0 变成非 0 时重新初始化它，往上找「上面最近的一层」必须能停下；
    /// 以前照官方写成一直往上找，上面什么都没有就永远不返回，岛的那一刻卡死在光照里。
    /// 放在另一条线程上跑，修之前这条测试是超时失败而不是把测试进程挂住。
    ///
    /// Regression (the real cause of the island death): a section whose
    /// neighbour count returns to 0 keeps its data layer. When that layer is the
    /// highest of its column and the state later leaves 0 again, re-initialising
    /// it must stop searching upward for "the nearest layer above"; written like
    /// vanilla it searched forever with nothing above, and the island's tick hung
    /// in the light engine. Run on another thread so that before the fix this
    /// test times out instead of hanging the test process.
    #[test]
    fn reinitialising_the_top_leftover_layer_of_a_column_terminates() {
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut storage = sky();
            storage.update_section_status(ORIGIN, false);
            let column = ORIGIN.chunk();
            let top = SectionPos::new(0, -3, 0);
            assert_eq!(storage.top_section_y(column), -2);
            // 邻居都没了（区块柱被收走、换了岛）：状态清零，数据层留着。
            // The neighbours are gone (columns reclaimed, another island): the
            // states drop to zero and the layers stay.
            storage.rebind_column(column, [0; LIGHT_SECTION_COUNT], &mut Vec::new());
            assert!(storage.storing_light_for_section(top));
            assert_eq!(storage.state(top), 0);
            // 旁边一列同一高度的段里放下第一个方块：这一段的邻居计数从 0 变成 1。
            // The first block appears in the section beside it at the same height:
            // this section's neighbour count goes from 0 to 1.
            storage.update_section_status(SectionPos::new(1, -3, 0), false);
            let _ = done.send((
                storage.state(top),
                storage.storing_light_for_section(top),
                storage.top_section_y(column),
            ));
        });
        let outcome = finished.recv_timeout(std::time::Duration::from_secs(30));
        // 上面没有别的层，它就是这一列最高的段：照「最高一段」新建（这一列没开光照，全暗）。
        // With nothing above it is the column's top section and is created as one
        // (all dark, as light is not enabled for this column).
        assert_eq!(
            outcome,
            Ok((1, true, -1)),
            "re-initialising the section never returned"
        );
    }

    /// 留着的最高一层重新初始化以后，内容和官方的走法一样。官方在状态回到 0 时一轮结束就
    /// 丢掉那一层（`markNewInconsistencies`），以后再建时它在这一列所有数据之上，
    /// `SkyLightSectionStorage.createDataLayer` 走「最高一段」分支：开了光照全 15。这里一份
    /// 存储照官方的走法（丢掉再建），另一份走留着数据层的路（`rebind_column` 清零状态），
    /// 两边那一列的每一层必须相同。
    ///
    /// Once re-initialised, the leftover top layer holds what vanilla would have.
    /// Vanilla drops the layer when the round ends after its state returns to 0
    /// (`markNewInconsistencies`), so creating it again finds it above all data
    /// of its column and `SkyLightSectionStorage.createDataLayer` takes the
    /// top-section branch: all 15 with light enabled. One storage follows vanilla
    /// (drop, then create), the other keeps the layers (`rebind_column` zeroing
    /// the states); every layer of the column must be the same in both.
    #[test]
    fn a_reinitialised_leftover_top_layer_matches_a_dropped_and_recreated_one() {
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let column = ORIGIN.chunk();
            let east = SectionPos::new(1, -3, 0);
            let west = SectionPos::new(-1, -3, 0);
            let lit = || {
                let mut storage = sky();
                storage.set_light_enabled(column, true);
                storage.update_section_status(east, false);
                storage
            };
            // 官方的走法：东边的方块没了，一轮结束丢掉数据层；西边再出现方块时重建。
            // Vanilla: the block to the east goes, the layers are dropped when the
            // round ends, and a block to the west creates them again.
            let mut dropped = lit();
            dropped.update_section_status(east, true);
            dropped.mark_new_inconsistencies();
            assert!(!dropped.storing_light_for_section(SectionPos::new(0, -2, 0)));
            dropped.update_section_status(west, false);
            // 留着数据层的走法：东边那一列被收走，这一列的状态清零、数据层留着。
            // Keeping the layers: the column to the east is reclaimed, the states
            // of this column drop to zero and its layers stay.
            let mut kept = lit();
            kept.rebind_column(column, [0; LIGHT_SECTION_COUNT], &mut Vec::new());
            assert!(kept.storing_light_for_section(SectionPos::new(0, -2, 0)));
            kept.update_section_status(west, false);
            let layers = |storage: &LightStorage| {
                (MIN_LIGHT_SECTION..MIN_LIGHT_SECTION + LIGHT_SECTION_COUNT as i32)
                    .map(|y| storage.layer(SectionPos::new(0, y, 0)).cloned())
                    .collect::<Vec<_>>()
            };
            let top = kept.layer(SectionPos::new(0, -2, 0)).cloned();
            let _ = done.send((layers(&dropped) == layers(&kept), top));
        });
        assert_eq!(
            finished.recv_timeout(std::time::Duration::from_secs(30)),
            Ok((true, Some(DataLayer::Filled(FULL_LIGHT)))),
        );
    }

    #[test]
    fn emptied_sections_go_away_when_the_round_ends() {
        let mut storage = sky();
        storage.update_section_status(ORIGIN, false);
        storage.update_section_status(ORIGIN, true);
        assert!(storage.storing_light_for_section(ORIGIN));

        storage.mark_new_inconsistencies();
        assert!(!storage.storing_light_for_section(ORIGIN));
        // 最低段只降不升。
        assert_eq!(storage.lowest_section(), -5);
    }

    #[test]
    fn a_section_refilled_in_the_same_round_keeps_its_data() {
        let mut storage = sky();
        storage.update_section_status(ORIGIN, false);
        storage.set_stored_level(BlockPos::new(1, -60, 1), 7);
        storage.update_section_status(ORIGIN, true);
        storage.update_section_status(ORIGIN, false);
        storage.mark_new_inconsistencies();

        assert_eq!(storage.stored_level(BlockPos::new(1, -60, 1)), 7);
    }

    #[test]
    fn sky_samples_the_local_height_or_the_nearest_bottom_face() {
        let mut column = LightColumn::empty();
        assert_eq!(column.sky_light_value(0, 3, 9, 7), FULL_LIGHT);
        for (section, bottom, inside) in [(MIN_LIGHT_SECTION, 2, 3), (2, 5, 6), (7, 8, 9)] {
            let mut layer = DataLayer::EMPTY;
            layer.set(3, 0, 7, bottom);
            layer.set(3, 9, 7, inside);
            column.layers[slot(section).unwrap()] = Some(layer);
        }
        for (section, expected) in [
            (i32::MIN, 2),
            (MIN_LIGHT_SECTION, 3),
            (MIN_LIGHT_SECTION + 1, 5),
            (2, 6),
            (3, 8),
            (7, 9),
            (8, FULL_LIGHT),
            (i32::MAX, FULL_LIGHT),
        ] {
            assert_eq!(
                column.sky_light_value(section, 3, 9, 7),
                expected,
                "{section}"
            );
        }
    }

    #[test]
    fn sky_reads_the_section_above_when_nothing_is_stored() {
        let mut storage = sky();
        storage.update_section_status(SectionPos::new(0, 0, 0), false);
        storage.set_stored_level(BlockPos::new(2, -1, 3), 9);
        storage.set_stored_level(BlockPos::new(2, -16, 3), 4);

        assert_eq!(storage.light_value(BlockPos::new(2, -16, 3)), 4);
        // -2 段没存光照，读 -1 段最底下那层。
        assert_eq!(storage.light_value(BlockPos::new(2, -40, 3)), 4);
        assert_eq!(storage.light_value(BlockPos::new(2, 100, 3)), 15);
        assert_eq!(storage.light_value(BlockPos::new(40, 0, 3)), 15);
    }

    #[test]
    fn new_sky_sections_below_copy_the_bottom_of_the_section_above() {
        let mut storage = sky();
        storage.set_light_enabled(ChunkPos::new(0, 0), true);
        storage.update_section_status(SectionPos::new(0, 3, 0), false);
        storage.set_stored_level(BlockPos::new(5, 32, 5), 6);

        // 新的有方块的段在下面，它的上面那段还在存光照。
        storage.update_section_status(SectionPos::new(0, 0, 0), false);
        let layer = storage.layer(SectionPos::new(0, 0, 0)).expect("刚存了光照");
        assert_eq!(layer.get(5, 9, 5), 6);
        assert_eq!(layer.get(4, 9, 5), 15);
    }

    #[test]
    fn generation_writes_light_without_publishing_changes() {
        let mut storage = LightStorage::for_generation(LightLayer::Sky, LevelHeight::OVERWORLD);
        storage.update_section_status(ORIGIN, false);
        let edge = BlockPos::new(15, -60, 0);
        storage.set_stored_level(edge, 7);
        assert_eq!(storage.stored_level(edge), 7);
        assert!(storage.take_affected().is_empty());
        assert!(storage.changed.is_empty());
        assert!(storage.entries.iter().all(|entry| entry.revision == 0));
        storage.update_section_status(ORIGIN, true);
        storage.mark_new_inconsistencies();
        assert!(!storage.storing_light_for_section(ORIGIN));
    }

    #[test]
    fn every_write_gives_the_column_a_new_revision() {
        let mut storage = sky();
        let column = ChunkPos::new(0, 0);
        assert_eq!(storage.revision(column), 0);

        storage.update_section_status(ORIGIN, false);
        let created = storage.revision(column);
        assert_ne!(created, 0);

        storage.set_stored_level(BlockPos::new(1, -60, 1), 7);
        let written = storage.revision(column);
        assert_ne!(written, created);

        // 丢掉段也是写，哪怕没有一格光照变了。
        storage.update_section_status(ORIGIN, true);
        let emptied = storage.revision(column);
        storage.mark_new_inconsistencies();
        assert_ne!(storage.revision(column), emptied);
        assert!(!storage.storing_light_for_section(ORIGIN));
    }

    #[test]
    fn writes_mark_the_sections_next_to_the_block() {
        let mut storage = sky();
        storage.update_section_status(ORIGIN, false);
        storage.take_affected();

        storage.set_stored_level(BlockPos::new(15, -60, 7), 3);
        let affected: Vec<_> = storage.take_affected().into_iter().collect();
        assert_eq!(affected, [ORIGIN, SectionPos::new(1, -4, 0)]);
    }

    #[test]
    fn repeated_writes_in_one_section_mark_the_same_sections() {
        // 记住上次登记的段只省掉重复插入：一串段内、段边的写和照官方
        // `aroundAndAtBlockPos`（上下左右前后各一格的方盒）逐格登记的结果相同，
        // 取走以后再写同一段也要重新登记。
        let mut storage = sky();
        storage.update_section_status(ORIGIN, false);
        storage.take_affected();
        let reference = |cells: &[BlockPos]| {
            let mut sections = BTreeSet::new();
            for pos in cells {
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        for dz in -1..=1 {
                            sections.insert(SectionPos::of(pos.offset(dx, dy, dz)));
                        }
                    }
                }
            }
            sections
        };
        let cells = [
            BlockPos::new(5, -60, 5),
            BlockPos::new(6, -60, 5),
            BlockPos::new(0, -60, 5),
            BlockPos::new(7, -64, 7),
            BlockPos::new(7, -49, 15),
            BlockPos::new(8, -55, 8),
        ];
        for round in 0..2 {
            for &pos in &cells {
                storage.set_stored_level(pos, 4 + round);
            }
            assert_eq!(storage.take_affected(), reference(&cells), "round {round}");
        }
        storage.set_stored_level(BlockPos::new(5, -60, 5), 1);
        assert_eq!(storage.take_affected(), BTreeSet::from([ORIGIN]));
    }

    /// 每一项的四个邻居链接都和坐标表一致，提示指着活着的项（或者空）。
    fn links_match_table(storage: &LightStorage) {
        for (&pos, &index) in &storage.index {
            let entry = &storage.entries[index as usize];
            assert_eq!(entry.pos, pos, "表里的下标指着别的位置");
            for (side, (dx, dz)) in SIDES.into_iter().enumerate() {
                let next = ChunkPos::new(pos.x + dx, pos.z + dz);
                let expected = storage.index.get(&next).copied().unwrap_or(NONE);
                assert_eq!(
                    entry.neighbors[side], expected,
                    "{pos:?} 的第 {side} 个邻居"
                );
            }
        }
        for &free in &storage.free {
            let entry = &storage.entries[free as usize];
            assert!(
                entry.is_empty() && entry.neighbors == [NONE; 4],
                "收回的项还连着"
            );
        }
        let hint = storage.hint.get();
        assert!(
            hint == NONE || storage.index.get(&storage.entries[hint as usize].pos) == Some(&hint),
            "提示指着收回的项"
        );
    }

    /// 按提示和邻居链接查到的柱，和只查表查到的是同一份；`has_column` 和登记的一致。
    /// 走的顺序里有隔壁、隔一格和跳回去，三种查法都走到。
    fn reads_match_table(storage: &LightStorage, loaded: &HashSet<ChunkPos>) {
        let mut walk: Vec<ChunkPos> = Vec::new();
        for x in -5..=5 {
            for z in -5..=5 {
                walk.push(ChunkPos::new(x, z));
            }
        }
        let backwards: Vec<ChunkPos> = walk.iter().rev().copied().collect();
        let skipping: Vec<ChunkPos> = walk.iter().step_by(3).copied().collect();
        for pos in walk.into_iter().chain(backwards).chain(skipping) {
            assert!(
                std::ptr::eq(storage.column(pos), storage.column_quietly(pos)),
                "{pos:?} 按链接和按表读到的柱不同"
            );
            assert_eq!(storage.is_loaded(pos), loaded.contains(&pos), "{pos:?}");
            assert_eq!(storage.has_column(pos), loaded.contains(&pos), "{pos:?}");
            if !loaded.contains(&pos) {
                assert!(
                    std::ptr::eq(storage.column(pos), empty_column()),
                    "{pos:?} 没加载却读到了柱"
                );
            }
        }
    }

    /// 区块柱按数组下标存、邻居按链接走：登记、注销、写、搬走放回、拆岛合岛以后，
    /// 链接和坐标表处处一致，按链接读和按表读一样，没加载的位置读成空柱。引擎那份和
    /// 给别人读的那份一起改，每次写完都像一轮光照算完那样收尾、发布。
    #[test]
    fn neighbour_links_follow_every_change_of_the_registered_columns() {
        let mut storage = sky();
        let mut visible = sky();
        storage.set_loaded(Some(HashSet::default()));
        visible.set_loaded(Some(HashSet::default()));
        let mut loaded = HashSet::new();
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |bound: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % bound) as i32
        };
        for step in 0..3000 {
            let pos = ChunkPos::new(next(9) - 4, next(9) - 4);
            match next(8) {
                0..=2 => {
                    storage.add_loaded(pos);
                    visible.add_loaded(pos);
                    loaded.insert(pos);
                }
                3 => {
                    storage.remove_loaded(pos);
                    visible.remove_loaded(pos);
                    loaded.remove(&pos);
                }
                4 | 5 if loaded.contains(&pos) => {
                    // 一段有了方块又空掉（邻居计数加一再减一），再开关这一列的光照：
                    // 段和柱的两种写法都走到，每次写完像一轮算完那样收尾、发布。
                    // A section gains blocks and empties again (neighbour counts up
                    // and back down), then the column's light is toggled: both the
                    // section and the column write paths, each settled and published.
                    let section = SectionPos::new(pos.x, next(4) - 2, pos.z);
                    for empty in [false, true] {
                        storage.update_section_status(section, empty);
                        storage.mark_new_inconsistencies();
                        storage.take_affected();
                        storage.publish(&mut visible);
                    }
                    storage.set_light_enabled(pos, next(2) == 0);
                }
                6 => {
                    // 拆出几柱再并回来：两边的链接各自完整，并回来以后和原来一样读。
                    let chunks: BTreeSet<ChunkPos> = (0..4)
                        .map(|_| ChunkPos::new(next(9) - 4, next(9) - 4))
                        .collect();
                    let part = storage.split_off(&chunks);
                    let shown = visible.split_off(&chunks);
                    let moved: HashSet<ChunkPos> = loaded
                        .iter()
                        .filter(|pos| chunks.contains(pos))
                        .copied()
                        .collect();
                    let kept: HashSet<ChunkPos> = loaded.difference(&moved).copied().collect();
                    for (side, expected) in [(&part, &moved), (&shown, &moved), (&storage, &kept)] {
                        links_match_table(side);
                        reads_match_table(side, expected);
                    }
                    storage.absorb(part);
                    visible.absorb(shown);
                }
                7 if loaded.contains(&pos) => {
                    let column = storage.take_column(pos);
                    links_match_table(&storage);
                    storage.insert_column(pos, &column);
                }
                _ => {}
            }
            for side in [&storage, &visible] {
                links_match_table(side);
                reads_match_table(side, &loaded);
            }
            if step % 500 == 499 {
                // 换一整张已加载集合：没加载又没写过的项收回，剩下的照样连着。
                loaded.retain(|pos| (pos.x + pos.z) % 2 == 0);
                storage.set_loaded(Some(loaded.iter().copied().collect()));
                visible.set_loaded(Some(loaded.iter().copied().collect()));
                for side in [&storage, &visible] {
                    links_match_table(side);
                    reads_match_table(side, &loaded);
                }
            }
        }
    }

    /// 无限模式下没登记的位置读模板；登记过、写过的读自己那一份，邻居照样按链接走。
    #[test]
    fn infinite_mode_reads_the_template_between_written_columns() {
        let mut storage = sky();
        for x in [-1, 0, 2] {
            storage.update_section_status(SectionPos::new(x, -4, 0), false);
        }
        links_match_table(&storage);
        for x in -3..=3 {
            let pos = ChunkPos::new(x, 0);
            assert!(std::ptr::eq(
                storage.column(pos),
                storage.column_quietly(pos)
            ));
            let written = [-2, -1, 0, 1, 2, 3].contains(&x);
            assert_eq!(storage.is_materialized(pos), written, "{x}");
            if !written {
                assert!(std::ptr::eq(storage.column(pos), &storage.template));
            }
        }
    }
}
