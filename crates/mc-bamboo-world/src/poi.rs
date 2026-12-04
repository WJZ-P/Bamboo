//! 兴趣点（POI）：官方 `PoiManager` / `PoiSection` / `PoiRecord` 的存储层。
//!
//! 按 16³ 段（`SectionPos`）索引，段内按类型再建一层索引。POI 是方块状态的派生
//! 索引，和区块列同批搬、单独写到 `poi/r.X.Z.mca`；改动不进区块包的版本号。
//!
//! 输入（位置、半径、票数）可能直接来自客户端：所有入口都做边界检查并返回
//! `Option` / `bool`，越界、未加载、坏存档都不会 panic。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::poi::{self, POI_TYPES, for_state};

use crate::{LevelHeight, MIN_Y, WORLD_HEIGHT, light::SectionPos, ticket::ChunkHasherBuilder};

/// 官方 `PoiManager.MAX_VILLAGE_DISTANCE`：村庄距离超过 6 段就是「不在村庄里」。
pub const MAX_VILLAGE_DISTANCE: i32 = 6;
/// `DistanceTracker` 的缺省级别（7 = 不可达）。
pub const NO_VILLAGE_LEVEL: i32 = MAX_VILLAGE_DISTANCE + 1;
/// 主世界最低 / 最高区块段（含端点，官方 `LevelHeightAccessor.getMinSectionY/getMaxSectionY`）。
/// 别的维度读 [`PoiStore::height`]。
pub const MIN_SECTION_Y: i32 = MIN_Y >> 4;
pub const MAX_SECTION_Y: i32 = (MIN_Y + WORLD_HEIGHT - 1) >> 4;

/// POI 类型的注册表 ID。存档用名字，运行时按 ID 索引。
pub type PoiType = u8;

/// `PoiManager.Occupancy`：过滤记录时的三种口径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Occupancy {
    /// `freeTickets > 0`。
    HasSpace,
    /// `freeTickets != maxTickets`（被占用过哪怕现在有空位）。
    IsOccupied,
    Any,
}

impl Occupancy {
    fn accepts(self, free: i32, max: i32) -> bool {
        match self {
            Self::HasSpace => free > 0,
            Self::IsOccupied => free != max,
            Self::Any => true,
        }
    }
}

/// 一条 POI 记录，对应官方 `PoiRecord`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoiRecord {
    pub pos: BlockPos,
    pub kind: PoiType,
    /// 剩余可用的票，初值 [`max_tickets`](Self::max_tickets)。
    pub free_tickets: i32,
}

impl PoiRecord {
    /// 新建一条记录（官方 `PoiRecord.<init>`）。
    pub fn new(pos: BlockPos, kind: PoiType) -> Self {
        Self {
            pos,
            kind,
            free_tickets: max_tickets(kind),
        }
    }

    pub fn max_tickets(&self) -> i32 {
        max_tickets(self.kind)
    }

    pub fn has_space(&self) -> bool {
        self.free_tickets > 0
    }

    pub fn is_occupied(&self) -> bool {
        self.free_tickets != self.max_tickets()
    }

    /// `acquireTicket`：有票才扣，返回是否扣成功。
    pub fn acquire_ticket(&mut self) -> bool {
        if self.free_tickets <= 0 {
            return false;
        }
        self.free_tickets -= 1;
        true
    }

    /// `releaseTicket`：没到上限才还，返回是否还成功。
    pub fn release_ticket(&mut self) -> bool {
        if self.free_tickets >= self.max_tickets() {
            return false;
        }
        self.free_tickets += 1;
        true
    }

    /// 官方 `Vec3i.hashCode`（`BlockPos` 没覆盖它）：`(y + z*31)*31 + x`，
    /// 用于 `HashSet<PoiRecord>` 的桶序。
    fn java_hash(&self) -> i32 {
        self.pos
            .y
            .wrapping_add(self.pos.z.wrapping_mul(31))
            .wrapping_mul(31)
            .wrapping_add(self.pos.x)
    }
}

/// 一种 POI 类型的票数上限；未知 ID 按 0（存档坏数据不能 panic）。
pub fn max_tickets(kind: PoiType) -> i32 {
    POI_TYPES
        .get(usize::from(kind))
        .map_or(0, |poi| poi.max_tickets)
}

/// 一种 POI 类型的有效范围；未知 ID 按 1。
pub fn valid_range(kind: PoiType) -> i32 {
    POI_TYPES
        .get(usize::from(kind))
        .map_or(1, |poi| poi.valid_range)
}

/// POI 类型是不是属于官方 `#minecraft:village` 标签。
pub fn is_village_type(kind: PoiType) -> bool {
    POI_TYPES
        .get(usize::from(kind))
        .is_some_and(|poi| poi.village)
}

/// POI 类型是不是下界传送门（`minecraft:nether_portal`）。
///
/// Whether a POI type is `minecraft:nether_portal`.
fn is_nether_portal(kind: PoiType) -> bool {
    POI_TYPES
        .get(usize::from(kind))
        .is_some_and(|poi| poi.name == "nether_portal")
}

/// 一段 POI 里是否含有下界传送门记录。只问有没有，不需要官方遍历序。
fn section_has_portal(section: &PoiSection) -> bool {
    section
        .records
        .values()
        .any(|record| is_nether_portal(record.kind))
}

/// 类型的存档名（`minecraft:xxx`）。
pub fn type_name(kind: PoiType) -> Option<&'static str> {
    POI_TYPES.get(usize::from(kind)).map(|poi| poi.name)
}

/// 从存档名查类型 ID。
pub fn type_from_name(name: &str) -> Option<PoiType> {
    poi::poi_type_id(name)
}

/// `PoiTypes.forState`：方块状态 ID → POI 类型。
pub fn poi_for_state(state: u32) -> Option<PoiType> {
    for_state(state)
}

/// `PoiTypes.hasPoi`。
pub fn has_poi(state: u32) -> bool {
    for_state(state).is_some()
}

/// 段内下标：官方 `SectionPos.sectionRelativePos`，`x<<8 | z<<4 | y`。
pub const fn section_relative(pos: BlockPos) -> u16 {
    (((pos.x & 15) << 8) | ((pos.z & 15) << 4) | (pos.y & 15)) as u16
}

/// 一个 16³ 段，对应官方 `PoiSection`。
///
/// `records` 按段内下标索引；`by_type` 按类型索引同一批记录（用段内下标引用，
/// 顺序按 Java `HashSet<PoiRecord>` 的桶序排好，见 [`java_set_order`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoiSection {
    pub valid: bool,
    records: BTreeMap<u16, PoiRecord>,
    by_type: BTreeMap<PoiType, Vec<u16>>,
    /// 段内下标的插入顺序，用来复刻 fastutil 开放寻址的槽布局。
    insertion: Vec<u16>,
}

impl PoiSection {
    /// 官方 `PoiSection(Runnable)` 造的空段，`isValid = true`。
    pub fn empty() -> Self {
        Self {
            valid: true,
            records: BTreeMap::new(),
            by_type: BTreeMap::new(),
            insertion: Vec::new(),
        }
    }

    /// 读盘造段：`Valid` 缺省 false，随后 `checkConsistencyWithBlocks` 会重建。
    pub fn from_packed(valid: bool, records: Vec<PoiRecord>) -> Self {
        let mut section = Self {
            valid,
            records: BTreeMap::new(),
            by_type: BTreeMap::new(),
            insertion: Vec::new(),
        };
        for record in records {
            section.insert(record);
        }
        section
    }

    pub fn is_valid(&self) -> bool {
        self.valid
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// 全部记录，按官方 `PoiSection.pack()` 的顺序：底层是
    /// `Short2ObjectOpenHashMap`（`n = 32` 起步、负载 0.75），`values()` 按内部
    /// 槽下标升序遍历；槽 = `HashCommon.mix(段内下标) & (n-1)`，碰撞线性探测。
    /// 存档字节、查询族的段内顺序都由这个顺序决定。
    pub fn records(&self) -> impl Iterator<Item = &PoiRecord> + '_ {
        fastutil_record_order(&self.records, &self.insertion).into_iter()
    }

    pub fn get(&self, pos: BlockPos) -> Option<&PoiRecord> {
        self.records.get(&section_relative(pos))
    }

    pub fn get_mut(&mut self, pos: BlockPos) -> Option<&mut PoiRecord> {
        self.records.get_mut(&section_relative(pos))
    }

    /// `PoiSection.add`：同位置同类型已存在时返回 `false`（官方不打日志也不扣票）。
    pub fn add(&mut self, pos: BlockPos, kind: PoiType) -> bool {
        let key = section_relative(pos);
        if let Some(old) = self.records.get(&key)
            && old.kind == kind
        {
            return false;
        }
        self.insert(PoiRecord::new(pos, kind));
        true
    }

    fn insert(&mut self, record: PoiRecord) {
        let key = section_relative(record.pos);
        if let Some(old) = self.records.remove(&key) {
            self.by_type
                .entry(old.kind)
                .and_modify(|keys| keys.retain(|&k| k != key));
            self.insertion.retain(|&k| k != key);
        }
        self.by_type.entry(record.kind).or_default().push(key);
        self.records.insert(key, record);
        self.insertion.push(key);
        self.sort_by_type(record_type(&self.records, key));
    }

    /// `PoiSection.remove`：返回是否真的删掉了一条。
    pub fn remove(&mut self, pos: BlockPos) -> bool {
        let key = section_relative(pos);
        let Some(old) = self.records.remove(&key) else {
            return false;
        };
        if let Some(keys) = self.by_type.get_mut(&old.kind) {
            keys.retain(|&k| k != key);
            if keys.is_empty() {
                self.by_type.remove(&old.kind);
            }
        }
        self.insertion.retain(|&k| k != key);
        true
    }

    fn sort_by_type(&mut self, kind: Option<PoiType>) {
        let Some(kind) = kind else { return };
        let hashes: HashMap<u16, i32> = self
            .records
            .iter()
            .map(|(&key, record)| (key, record.java_hash()))
            .collect();
        let Some(keys) = self.by_type.get_mut(&kind) else {
            return;
        };
        java_set_order(keys, |key| hashes.get(key).copied().unwrap_or(0));
    }

    /// 官方 `getRecords(typePredicate, Occupancy)` 的遍历序：
    /// `byType` 的键序（见模块文档的偏差说明），键内 `HashSet` 的桶序。
    pub fn find(
        &self,
        type_predicate: impl Fn(PoiType) -> bool,
        occupancy: Occupancy,
    ) -> Vec<&PoiRecord> {
        let mut out = Vec::new();
        for (&kind, keys) in &self.by_type {
            if !type_predicate(kind) {
                continue;
            }
            for key in keys {
                if let Some(record) = self.records.get(key)
                    && occupancy.accepts(record.free_tickets, record.max_tickets())
                {
                    out.push(record);
                }
            }
        }
        out
    }

    /// 有没有一条 `#minecraft:village` 类型且被占用过的 POI。
    /// 官方 `isVillageCenter` 只看已加载的段（`get()`），这里同义。
    pub fn is_village_center(&self) -> bool {
        self.find(is_village_type, Occupancy::IsOccupied)
            .into_iter()
            .next()
            .is_some()
    }

    /// 官方 `PoiSection.refresh`：`Valid=false` 时按当前方块重建，保留同位置记录的
    /// `freeTickets`（`old.computeIfAbsent(short, ...)`），并置脏。
    pub fn refresh(&mut self, from_blocks: Vec<(BlockPos, PoiType)>) -> bool {
        if self.valid {
            return false;
        }
        let old: BTreeMap<u16, PoiRecord> = std::mem::take(&mut self.records);
        self.by_type.clear();
        self.insertion.clear();
        for (pos, kind) in from_blocks {
            let key = section_relative(pos);
            let record = old
                .get(&key)
                .cloned()
                .unwrap_or_else(|| PoiRecord::new(pos, kind));
            self.insert(record);
        }
        self.valid = true;
        true
    }
}

fn record_type(records: &BTreeMap<u16, PoiRecord>, key: u16) -> Option<PoiType> {
    records.get(&key).map(|record| record.kind)
}

/// 复刻 `Short2ObjectOpenHashMap.values()` 的槽序。
///
/// 官方无参构造是 `n = arraySize(16, 0.75) = 32`，`mask = n-1`；插入时
/// `pos = HashCommon.mix(key) & mask`，占用则向后线性探测；`size >= maxFill`
/// （`min(ceil(n*0.75), n-1)`）时整表按 `arraySize(size+1, f)` 扩容并重插。
/// `key == 0` 单独记在 `containsNullKey` 里，遍历时排在数组之前。
fn fastutil_record_order<'a>(
    records: &'a BTreeMap<u16, PoiRecord>,
    insertion: &[u16],
) -> Vec<&'a PoiRecord> {
    let mut capacity = 32usize;
    let mut slots: Vec<Option<u16>> = vec![None; capacity];
    let mut null_key = false;
    let mut ordered: Vec<u16> = Vec::with_capacity(insertion.len());
    for &key in insertion {
        if ordered.len() + 1 > fastutil_max_fill(capacity) {
            capacity = fastutil_array_size(ordered.len() + 1);
            slots = vec![None; capacity];
            null_key = false;
            for &old in &ordered {
                fastutil_insert(&mut slots, old, &mut null_key);
            }
        }
        fastutil_insert(&mut slots, key, &mut null_key);
        ordered.push(key);
    }
    let mut out = Vec::with_capacity(records.len());
    if null_key && let Some(record) = records.get(&0) {
        out.push(record);
    }
    // `pack()` 走 `values().stream()`：按内部槽下标升序遍历（`MapIterator`
    // 的 for-each 是倒序，但 stream 的 Spliterator 是正序）。
    for slot in slots {
        if let Some(key) = slot
            && key != 0
            && let Some(record) = records.get(&key)
        {
            out.push(record);
        }
    }
    out
}

/// `HashCommon.mix(short)`：`h = key * 0x9E3779B1; pos = (h ^ (h >>> 16)) & mask`，
/// 冲突向后线性探测；`key == 0` 走 `containsNullKey`。
fn fastutil_insert(slots: &mut [Option<u16>], key: u16, null_key: &mut bool) {
    if key == 0 {
        *null_key = true;
        return;
    }
    let mixed = (i32::from(key as i16)).wrapping_mul(-1640531527_i32);
    let spread = (mixed as u32) ^ ((mixed as u32) >> 16);
    let mut slot = (spread as usize) & (slots.len() - 1);
    while slots[slot].is_some() {
        slot = (slot + 1) & (slots.len() - 1);
    }
    slots[slot] = Some(key);
}

fn fastutil_max_fill(n: usize) -> usize {
    ((n * 3).div_ceil(4)).min(n - 1)
}

/// `HashCommon.arraySize(expected, 0.75)`：不大于 2³⁰ 的最小 2 的幂 ≥ ceil(expected/0.75)，
/// 起步 2。
fn fastutil_array_size(expected: usize) -> usize {
    let target = (expected * 4).div_ceil(3).max(2);
    let mut size = 2usize;
    while size < target {
        size *= 2;
    }
    size
}

/// 复刻 Java `HashSet` / `HashMap` 的遍历序：按桶下标升序，同桶保持插入序。
/// `HashSet` 的初始容量是 16，装到 `0.75 * capacity` 时翻倍；`hash(h) = h ^ (h >>> 16)`。
/// 这里用稳定排序而不是真的开链，同桶里的插入序因此保住（官方 `HashMap` 尾插同义）。
fn java_set_order(items: &mut Vec<u16>, hash: impl Fn(&u16) -> i32) {
    let capacity = java_hash_capacity(items.len());
    let mask = capacity - 1;
    let mut decorated: Vec<(usize, usize, u16)> = items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let h = hash(item) as u32;
            let spread = h ^ (h >> 16);
            ((spread as usize) & mask, index, *item)
        })
        .collect();
    decorated.sort_by_key(|&(bucket, index, _)| (bucket, index));
    items.clear();
    items.extend(decorated.into_iter().map(|(_, _, key)| key));
}

/// Java `HashMap` 的容量：首次插入 16，之后每超过 `0.75*n` 翻倍。
fn java_hash_capacity(len: usize) -> usize {
    let mut capacity = 16usize;
    while len > capacity * 3 / 4 {
        capacity *= 2;
    }
    capacity
}

/// 官方 `SectionPos.asLong` 的打包（和 Bamboo 的 `SectionPos` 一致的三元组）。
pub const fn section_key(pos: SectionPos) -> (i32, i32, i32) {
    (pos.x, pos.y, pos.z)
}

/// 一个区块列上按 `y` 分好组的 POI 段，跟方块一起装进 `RegionColumn`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PoiColumn {
    pub sections: BTreeMap<i32, PoiSection>,
}

impl PoiColumn {
    pub fn is_empty(&self) -> bool {
        self.sections.values().all(PoiSection::is_empty) && self.sections.is_empty()
    }
}

/// 整个区域的 POI 表，和 [`ChunkStore`](crate::store::ChunkStore) 平级。
///
/// `sections` 里没有键和「键上挂着一个空段」不同：官方 `SectionStorage` 用
/// `Optional.empty()` 记录「这个段盘上没有数据」，用 `Some(PoiSection)` 记录
/// 已加载 / 新建的段。查询只遍历 `Some` 的段。
#[derive(Debug, Clone, Default)]
pub struct PoiStore {
    sections: HashMap<(i32, i32, i32), Option<PoiSection>, ChunkHasherBuilder>,
    /// `SectionStorage.dirtyChunks`：按 `ChunkPos` 去重，官方 `setDirty` 的时机。
    dirty: BTreeSet<ChunkPos>,
    /// 已经从盘上读过的区块；读坏 / 没文件时也记下，避免重复读。
    loaded_chunks: HashSet<ChunkPos, ChunkHasherBuilder>,
    /// 每段里被占用的「村庄类 POI」计数。表里只留计数 > 0 的段，即当前
    /// `DistanceTracker` 的源集合；段是不是源只看计数是否为正。
    /// 只有某段在「是源 / 不是源」之间切换，距离表才更新，而且只更新那些段影响得到的范围。
    village_sources: HashMap<(i32, i32, i32), u32, ChunkHasherBuilder>,
    /// 缓存的距离表，查询直接读它；每个写操作末尾按这次切换了源状态的段增量更新。
    distance: DistanceTracker,
    /// `poi-oracle` 的「漏维护计数」改坏自检置位：关掉计数与距离表维护，
    /// 用来确认对拍能抓到这类漏维护。生产路径恒为 false。
    village_count_disabled: bool,
    /// 世界高度，决定一列有哪些段。缺省是主世界。
    height: LevelHeight,
    /// 单测用：距离表刷新过几次（增量或整表），证明无关列的装卸不碰距离表、一批只刷一次。
    #[cfg(test)]
    distance_refreshes: usize,
    /// 下界传送门 POI 发生增删、换轴或装卸时的单调计数，供主控传送门链接缓存判失效。
    ///
    /// Monotonic counter bumped when `nether_portal` POIs are added, removed,
    /// change state, or move in/out of this store; used to invalidate the
    /// master's portal link cache.
    portal_revision: u64,
}

impl PoiStore {
    /// 主世界的 POI 表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 世界高度是 `height` 的 POI 表。
    ///
    /// A POI table for a world of the given height.
    pub fn with_height(height: LevelHeight) -> Self {
        Self {
            height,
            ..Self::default()
        }
    }

    /// 世界高度。
    pub fn height(&self) -> LevelHeight {
        self.height
    }

    /// 下界传送门 POI 的版本号。
    ///
    /// Revision of `nether_portal` POIs in this store.
    pub fn portal_revision(&self) -> u64 {
        self.portal_revision
    }

    /// 一列的全部段号（含端点）。
    fn section_range(&self) -> std::ops::RangeInclusive<i32> {
        self.height.min_section_y()..=self.height.max_section_y()
    }

    /// 这个区块的 POI 数据有没有从盘上装载过（含「盘上没有」）。
    pub fn is_chunk_loaded(&self, pos: ChunkPos) -> bool {
        self.loaded_chunks.contains(&pos)
    }

    /// 标记一个区块已经处理过盘上的数据；`None` 表示盘上没有 / 读坏了。
    /// 先把这个位置原有的段全部清掉，再按 `column` 装新的（岛合并 / 放入盒子用）。
    ///
    /// 村庄距离只核对这一列的段（官方 `onSectionLoad` 也只通知装进来的段）：
    /// 越出世界高度的旧档段照样按它的 `y` 核对，不再整表重扫。
    pub fn install_chunk(&mut self, pos: ChunkPos, column: Option<Vec<(i32, PoiSection)>>) {
        let mut delta = SourceDelta::default();
        let mut portal_changed = false;
        for y in self.section_range() {
            let key = (pos.x, y, pos.z);
            if let Some(Some(old)) = self.sections.remove(&key) {
                if section_has_portal(&old) {
                    portal_changed = true;
                }
                self.forget_source(key, &mut delta);
            }
        }
        self.loaded_chunks.insert(pos);
        match column {
            Some(sections) => {
                for (y, section) in sections {
                    if section_has_portal(&section) {
                        portal_changed = true;
                    }
                    let key = (pos.x, y, pos.z);
                    self.count_source(key, Some(&section), &mut delta);
                    self.sections.insert(key, Some(section));
                }
            }
            None => {
                for y in self.section_range() {
                    self.sections.insert((pos.x, y, pos.z), None);
                }
            }
        }
        if portal_changed {
            self.portal_revision = self.portal_revision.wrapping_add(1);
        }
        self.apply_source_delta(delta);
    }

    /// 把一个盒子里带回来的 POI 段整列装进去（不标脏：脏标记由写方块 / 票数变化管）。
    pub fn install_column(&mut self, pos: ChunkPos, column: PoiColumn) {
        self.install_chunk(pos, Some(column.sections.into_iter().collect()));
    }

    /// 卸载：把这一列上所有已加载段取出来（存盘用），并从表里丢掉。
    pub fn take_column(&mut self, pos: ChunkPos) -> PoiColumn {
        let mut delta = SourceDelta::default();
        let out = self.take_column_deferred(pos, &mut delta);
        self.apply_source_delta(delta);
        out
    }

    /// 一批区块一起卸载，按给出的顺序返回各列；这批里离开的源段合成一次距离刷新。
    ///
    /// Unload a batch of columns, returned in the given order; all village
    /// sources leaving with the batch are folded into one distance refresh.
    pub fn take_columns(
        &mut self,
        positions: impl IntoIterator<Item = ChunkPos>,
    ) -> Vec<(ChunkPos, PoiColumn)> {
        let mut delta = SourceDelta::default();
        let out = positions
            .into_iter()
            .map(|pos| (pos, self.take_column_deferred(pos, &mut delta)))
            .collect();
        self.apply_source_delta(delta);
        out
    }

    /// [`Self::take_column`] 去掉距离刷新的部分：离开的源段记进 `delta`，由调用方统一刷新。
    fn take_column_deferred(&mut self, pos: ChunkPos, delta: &mut SourceDelta) -> PoiColumn {
        let mut out = PoiColumn::default();
        let mut portal_changed = false;
        for y in self.section_range() {
            let key = (pos.x, y, pos.z);
            if let Some(Some(section)) = self.sections.remove(&key) {
                if section_has_portal(&section) {
                    portal_changed = true;
                }
                self.forget_source(key, delta);
                out.sections.insert(y, section);
            }
        }
        self.loaded_chunks.remove(&pos);
        self.dirty.remove(&pos);
        if portal_changed {
            self.portal_revision = self.portal_revision.wrapping_add(1);
        }
        out
    }

    /// 岛拆分 / 合岛：按区块整批搬段、脏标记和已装载登记。
    pub fn split_off(&mut self, chunks: &BTreeSet<ChunkPos>) -> Self {
        let mut out = Self::with_height(self.height);
        let mut delta = SourceDelta::default();
        let mut portal_moved = false;
        for &pos in chunks {
            for y in self.section_range() {
                let key = (pos.x, y, pos.z);
                if let Some(section) = self.sections.remove(&key) {
                    if let Some(section) = &section {
                        if section_has_portal(section) {
                            portal_moved = true;
                        }
                        self.forget_source(key, &mut delta);
                    }
                    out.sections.insert(key, section);
                }
            }
            if self.dirty.remove(&pos) {
                out.dirty.insert(pos);
            }
            if self.loaded_chunks.remove(&pos) {
                out.loaded_chunks.insert(pos);
            }
        }
        if portal_moved {
            self.portal_revision = self.portal_revision.wrapping_add(1);
            out.portal_revision = 1;
        }
        self.apply_source_delta(delta);
        // 新表只有搬过去的段，按这些段建源集合和距离表。
        out.resync_village_all();
        out
    }

    /// [`Self::split_off`] 的逆操作。
    pub fn absorb(&mut self, other: Self) {
        debug_assert_eq!(self.height, other.height, "不同维度的 POI 表不能合并");
        let portal_moved = other.portal_revision > 0
            || other
                .sections
                .values()
                .any(|section| section.as_ref().is_some_and(section_has_portal));
        let mut delta = SourceDelta::default();
        for (key, section) in other.sections {
            self.count_source(key, section.as_ref(), &mut delta);
            self.sections.insert(key, section);
        }
        self.dirty.extend(other.dirty);
        self.loaded_chunks.extend(other.loaded_chunks);
        self.portal_revision = self.portal_revision.wrapping_add(other.portal_revision);
        if portal_moved {
            self.portal_revision = self.portal_revision.wrapping_add(1);
        }
        self.apply_source_delta(delta);
    }

    /// 已加载段的只读快照，按 `(段坐标, 段内下标)` 排好，拆合前后逐项比。
    pub fn snapshot(&self) -> Vec<((i32, i32, i32), Vec<PoiRecord>)> {
        let mut keys: Vec<_> = self
            .sections
            .iter()
            .filter_map(|(&key, section)| section.as_ref().map(|_| key))
            .collect();
        keys.sort_unstable();
        keys.into_iter()
            .map(|key| {
                let section = self.sections[&key].as_ref().expect("刚筛过");
                (key, section.records().cloned().collect())
            })
            .collect()
    }

    /// 已加载段数（核对 / 测试用）。
    pub fn loaded_section_count(&self) -> usize {
        self.sections
            .values()
            .filter(|section| section.is_some())
            .count()
    }

    /// 脏区块集合，给存盘编排按 `(pos, seq)` 排队。
    pub fn dirty_chunks(&self) -> &BTreeSet<ChunkPos> {
        &self.dirty
    }

    /// 取走脏区块集合（存盘快照前调用）。
    pub fn take_dirty_chunks(&mut self) -> BTreeSet<ChunkPos> {
        std::mem::take(&mut self.dirty)
    }

    /// 手动标脏（读盘时 `DataVersion` 变化、刷新无效段等）。
    pub fn mark_dirty(&mut self, pos: ChunkPos) {
        self.dirty.insert(pos);
    }

    /// 官方 `SectionStorage.setDirty(long)`：这一段的区块标脏。
    fn set_dirty(&mut self, pos: SectionPos) {
        self.dirty.insert(pos.chunk());
    }

    /// 只读克隆这一列的全部已加载段，给存盘快照用（不移动、不改脏标记）。
    pub fn column_snapshot(&self, pos: ChunkPos) -> PoiColumn {
        PoiColumn {
            sections: self
                .column_sections(pos)
                .into_iter()
                .map(|(y, section)| (y, section.clone()))
                .collect(),
        }
    }

    /// 编出一个区块的 `poi/` 根标签所需的全部段（按 y 升序、只含 `Some` 段）。
    pub fn column_sections(&self, pos: ChunkPos) -> Vec<(i32, &PoiSection)> {
        self.section_range()
            .filter_map(|y| {
                self.sections
                    .get(&(pos.x, y, pos.z))
                    .and_then(|section| section.as_ref())
                    .map(|section| (y, section))
            })
            .collect()
    }

    /// `get(long)`：只查内存，不触发读盘。官方 `isVillageCenter` 走这条。
    pub fn get(&self, pos: SectionPos) -> Option<&PoiSection> {
        self.sections.get(&section_key(pos))?.as_ref()
    }

    /// 只读地改一个已加载段（票数 / 存档坏数据修正用）。不标脏：调用方负责。
    pub fn section_mut(&mut self, pos: SectionPos) -> Option<&mut PoiSection> {
        self.sections.get_mut(&section_key(pos))?.as_mut()
    }

    /// `getOrCreate(long)`：没有段就造一个空段并标脏。越界返回 `None`，不 panic。
    pub fn get_or_create(&mut self, pos: SectionPos) -> Option<&mut PoiSection> {
        if !self.section_range().contains(&pos.y) {
            return None;
        }
        let key = section_key(pos);
        if self.sections.get(&key).is_none_or(Option::is_none) {
            self.sections.insert(key, Some(PoiSection::empty()));
            self.set_dirty(pos);
        }
        self.sections.get_mut(&key).and_then(Option::as_mut)
    }

    /// `PoiManager.add`：登记一条 POI，返回是否是新登记。
    pub fn add(&mut self, pos: BlockPos, kind: PoiType) -> bool {
        let section_pos = SectionPos::of(pos);
        let Some(section) = self.get_or_create(section_pos) else {
            return false;
        };
        let added = section.add(pos, kind);
        if added {
            self.set_dirty(section_pos);
            if is_nether_portal(kind) {
                self.portal_revision = self.portal_revision.wrapping_add(1);
            }
        }
        self.sync_village_section(section_key(section_pos));
        added
    }

    /// `PoiManager.remove`：注销一条 POI。没登记过时不标脏（官方会记一条 error 日志）。
    pub fn remove(&mut self, pos: BlockPos) -> bool {
        let section_pos = SectionPos::of(pos);
        let Some(Some(section)) = self.sections.get_mut(&section_key(section_pos)) else {
            return false;
        };
        let was_portal = section
            .get(pos)
            .is_some_and(|record| is_nether_portal(record.kind));
        let removed = section.remove(pos);
        if removed {
            self.set_dirty(section_pos);
            if was_portal {
                self.portal_revision = self.portal_revision.wrapping_add(1);
            }
        }
        self.sync_village_section(section_key(section_pos));
        removed
    }

    /// `PoiTypes.forState(old) == forState(new)` 时什么都不做；否则先删再（可能）加。
    /// 官方 `ServerLevel.updatePOIOnBlockStateChange` 的同步版本（见文档里记的差异）。
    pub fn on_block_state_change(&mut self, pos: BlockPos, old: u32, new: u32) -> PoiDelta {
        let before = poi_for_state(old);
        let after = poi_for_state(new);
        if before == after {
            // 同为传送门但状态变了（如 `/setblock` 换了水平轴），也要让链接缓存失效。
            // Same portal POI type with a different state (e.g. axis flipped
            // via `/setblock`): invalidate the portal link cache as well.
            if old != new && before.is_some_and(is_nether_portal) {
                self.portal_revision = self.portal_revision.wrapping_add(1);
            }
            return PoiDelta::None;
        }
        self.remove(pos);
        if let Some(kind) = after {
            self.add(pos, kind);
            PoiDelta::Added { pos, kind }
        } else if before.is_some() {
            PoiDelta::Removed(pos)
        } else {
            PoiDelta::None
        }
    }

    /// `exists(pos, typePredicate)`。
    pub fn exists(&self, pos: BlockPos, predicate: impl Fn(PoiType) -> bool) -> bool {
        self.get(SectionPos::of(pos))
            .and_then(|section| section.get(pos))
            .is_some_and(|record| predicate(record.kind))
    }

    /// `existsAtPosition(key, pos)`。
    pub fn exists_at_position(&self, kind: PoiType, pos: BlockPos) -> bool {
        self.exists(pos, |found| found == kind)
    }

    /// `getType(pos)`。
    pub fn get_type(&self, pos: BlockPos) -> Option<PoiType> {
        self.get(SectionPos::of(pos))
            .and_then(|section| section.get(pos))
            .map(|record| record.kind)
    }

    /// 这一格的剩余票数；没有记录返回 0（官方 `getFreeTickets` 的 `orElse(0)`）。
    pub fn free_tickets(&self, pos: BlockPos) -> i32 {
        self.get(SectionPos::of(pos))
            .and_then(|section| section.get(pos))
            .map_or(0, |record| record.free_tickets)
    }

    /// `release(pos)`：官方找不到记录会抛异常，这里返回 `false`，不 panic。
    pub fn release(&mut self, pos: BlockPos) -> bool {
        let section_pos = SectionPos::of(pos);
        let Some(Some(section)) = self.sections.get_mut(&section_key(section_pos)) else {
            return false;
        };
        let Some(record) = section.get_mut(pos) else {
            return false;
        };
        let released = record.release_ticket();
        // 官方 `PoiSection.release` 无论还没还成都 `setDirty`。
        self.set_dirty(section_pos);
        self.sync_village_section(section_key(section_pos));
        released
    }

    /// `getInSquare(typePredicate, center, radius, occupancy)` 的全部记录，保持官方
    /// `ChunkPos.rangeClosed` 的区块顺序与 `getInChunk` 的段 y 升序。
    pub fn get_in_square(
        &self,
        predicate: impl Fn(PoiType) -> bool + Copy,
        center: BlockPos,
        radius: i32,
        occupancy: Occupancy,
    ) -> Vec<PoiRecord> {
        // 官方 radius/16 + 1；负数半径按 Java 的向零截断。
        let extent = radius / 16 + 1;
        let chunk = ChunkPos::new(center.x >> 4, center.z >> 4);
        let mut out = Vec::new();
        for &chunk_pos in &chunk_range_closed(chunk, extent) {
            for y in self.section_range() {
                let Some(Some(section)) = self.sections.get(&(chunk_pos.x, y, chunk_pos.z)) else {
                    continue;
                };
                for record in section.find(predicate, occupancy) {
                    let dx = record.pos.x.abs_diff(center.x);
                    let dz = record.pos.z.abs_diff(center.z);
                    if radius >= 0 && dx <= radius as u32 && dz <= radius as u32 {
                        out.push(record.clone());
                    }
                }
            }
        }
        out
    }

    /// `getInRange`：在方环结果上再按欧氏距离平方过滤（`<= radius²`）。
    pub fn get_in_range(
        &self,
        predicate: impl Fn(PoiType) -> bool + Copy,
        center: BlockPos,
        radius: i32,
        occupancy: Occupancy,
    ) -> Vec<PoiRecord> {
        let limit = i64::from(radius) * i64::from(radius);
        self.get_in_square(predicate, center, radius, occupancy)
            .into_iter()
            .filter(|record| distance_sqr(center, record.pos) <= limit)
            .collect()
    }

    /// `getCountInRange`。
    pub fn get_count_in_range(
        &self,
        predicate: impl Fn(PoiType) -> bool + Copy,
        center: BlockPos,
        radius: i32,
        occupancy: Occupancy,
    ) -> usize {
        self.get_in_range(predicate, center, radius, occupancy)
            .len()
    }

    /// `findAll(predicate, posPredicate, center, radius, occupancy)`。
    pub fn find_all(
        &self,
        type_predicate: impl Fn(PoiType) -> bool + Copy,
        pos_predicate: impl Fn(BlockPos) -> bool,
        center: BlockPos,
        radius: i32,
        occupancy: Occupancy,
    ) -> Vec<BlockPos> {
        self.get_in_range(type_predicate, center, radius, occupancy)
            .into_iter()
            .map(|record| record.pos)
            .filter(|pos| pos_predicate(*pos))
            .collect()
    }

    /// `findAllClosestFirstWithType`：稳定排序（Java `Stream.sorted` 对有序流稳定），
    /// 并列时保留遍历序。
    pub fn find_all_closest_first_with_type(
        &self,
        type_predicate: impl Fn(PoiType) -> bool + Copy,
        pos_predicate: impl Fn(BlockPos) -> bool,
        center: BlockPos,
        radius: i32,
        occupancy: Occupancy,
    ) -> Vec<(PoiType, BlockPos)> {
        let mut found: Vec<(PoiType, BlockPos)> = self
            .get_in_range(type_predicate, center, radius, occupancy)
            .into_iter()
            .filter(|record| pos_predicate(record.pos))
            .map(|record| (record.kind, record.pos))
            .collect();
        found.sort_by_key(|&(_, pos)| distance_sqr(center, pos));
        found
    }

    /// `findClosest(typePredicate, posPredicate, center, radius, occupancy)`：
    /// `Stream.min` 并列取遍历序第一个。
    pub fn find_closest(
        &self,
        type_predicate: impl Fn(PoiType) -> bool + Copy,
        pos_predicate: impl Fn(BlockPos) -> bool,
        center: BlockPos,
        radius: i32,
        occupancy: Occupancy,
    ) -> Option<BlockPos> {
        self.get_in_range(type_predicate, center, radius, occupancy)
            .into_iter()
            .filter(|record| pos_predicate(record.pos))
            .min_by_key(|record| distance_sqr(center, record.pos))
            .map(|record| record.pos)
    }

    /// `findClosestWithType`。
    pub fn find_closest_with_type(
        &self,
        type_predicate: impl Fn(PoiType) -> bool + Copy,
        center: BlockPos,
        radius: i32,
        occupancy: Occupancy,
    ) -> Option<(PoiType, BlockPos)> {
        self.get_in_range(type_predicate, center, radius, occupancy)
            .into_iter()
            .min_by_key(|record| distance_sqr(center, record.pos))
            .map(|record| (record.kind, record.pos))
    }

    /// `take(typePredicate, biPredicate, pos, range)`：`HAS_SPACE` 里取第一个，
    /// 扣票并标脏，返回它的位置。
    pub fn take(
        &mut self,
        type_predicate: impl Fn(PoiType) -> bool + Copy,
        bi_predicate: impl Fn(PoiType, BlockPos) -> bool,
        center: BlockPos,
        radius: i32,
    ) -> Option<BlockPos> {
        let candidates = self.get_in_range(type_predicate, center, radius, Occupancy::HasSpace);
        let chosen = candidates
            .into_iter()
            .find(|record| bi_predicate(record.kind, record.pos))?;
        let section_pos = SectionPos::of(chosen.pos);
        let section = self.sections.get_mut(&section_key(section_pos))?.as_mut()?;
        section.get_mut(chosen.pos)?.acquire_ticket();
        self.set_dirty(section_pos);
        self.sync_village_section(section_key(section_pos));
        Some(chosen.pos)
    }

    /// `getRandom`：`Util.toShuffledList` 用 Fisher–Yates（官方从后往前，`nextInt(i+1)`），
    /// 再按位置谓词取第一个。调用方给一个与官方同种子、同取数顺序的随机源。
    pub fn get_random(
        &self,
        type_predicate: impl Fn(PoiType) -> bool + Copy,
        pos_predicate: impl Fn(BlockPos) -> bool,
        occupancy: Occupancy,
        center: BlockPos,
        radius: i32,
        mut next_int: impl FnMut(i32) -> i32,
    ) -> Option<BlockPos> {
        let mut shuffled: Vec<BlockPos> = self
            .get_in_range(type_predicate, center, radius, occupancy)
            .into_iter()
            .map(|record| record.pos)
            .collect();
        for i in (1..shuffled.len()).rev() {
            let bound = i32::try_from(i + 1).unwrap_or(i32::MAX);
            let j = next_int(bound);
            let j = usize::try_from(j).unwrap_or(0).min(i);
            shuffled.swap(i, j);
        }
        shuffled.into_iter().find(|pos| pos_predicate(*pos))
    }

    /// 区块加载时按官方 `checkConsistencyWithBlocks` 逐段校验：`Valid=false` 的段
    /// 按当前方块重建，盘上没写过的段（`Optional.empty()`）在方块里确实有 POI 时
    /// 才建段并扫一遍。`may_have_poi(y)` 是 `LevelChunkSection.maybeHas` 的等价
    /// 快速判断（调色板里有没有 POI 状态），`block_at` 只读方块状态。
    pub fn check_loaded_column(
        &mut self,
        may_have_poi: impl Fn(i32) -> bool,
        block_at: impl Fn(BlockPos) -> Option<u32>,
        pos: ChunkPos,
    ) {
        for y in self.section_range() {
            let section_pos = SectionPos::new(pos.x, y, pos.z);
            let key = section_key(section_pos);
            let (needs_scan, invalid_loaded) = match self.sections.get(&key) {
                // 盘上 / 盒子里没写过的段：先看方块里有没有 POI，避免给每个空段建盒子。
                None | Some(None) => (true, false),
                Some(Some(section)) => (!section.is_valid(), !section.is_valid()),
            };
            if !needs_scan || (!may_have_poi(y) && !invalid_loaded) {
                continue;
            }
            let bx = pos.x * 16;
            let bz = pos.z * 16;
            let mut found = Vec::new();
            for dy in 0..16 {
                for dz in 0..16 {
                    for dx in 0..16 {
                        let at = BlockPos::new(bx + dx, y * 16 + dy, bz + dz);
                        if let Some(state) = block_at(at)
                            && let Some(kind) = poi_for_state(state)
                        {
                            found.push((at, kind));
                        }
                    }
                }
            }
            self.check_consistency_with_blocks(section_pos, found);
        }
    }

    /// 官方 `checkConsistencyWithBlocks(SectionPos, LevelChunkSection)`：
    /// 段无效时按当前方块重建；段不存在且方块里确实可能有 POI 时先建段再扫。
    /// `from_blocks` 由调用方按 `SectionPos.blocksInside()` 的顺序给出。
    pub fn check_consistency_with_blocks(
        &mut self,
        pos: SectionPos,
        from_blocks: Vec<(BlockPos, PoiType)>,
    ) -> bool {
        let key = section_key(pos);
        let rebuilt = match self.sections.get_mut(&key) {
            Some(Some(section)) => section.refresh(from_blocks),
            Some(None) | None => {
                if from_blocks.is_empty() {
                    return false;
                }
                let Some(section) = self.get_or_create(pos) else {
                    return false;
                };
                section.valid = false;
                section.refresh(from_blocks)
            }
        };
        if rebuilt {
            self.set_dirty(pos);
            self.sync_village_section(key);
            self.portal_revision = self.portal_revision.wrapping_add(1);
        }
        rebuilt
    }
}

/// 官方 `PoiManager.DistanceTracker`（`SectionTracker(7,16,256)`）的简化版：
/// 源段 = 已加载段里有 `#minecraft:village` 类型且被占用过的 POI
/// （`isVillageCenter` 用 `get()` 只看内存里的段，不触发读盘）。
/// 图的边是 3×3×3 的 26 个邻段，每条边 +1，`levelCount = 7`，`setLevel` 把级别
/// 大于 6 的段从表里删掉；从 5 级段不再扩散（见 [`Self::compute`]）。所以一段的
/// 级别有闭式：到最近源段的切比雪夫距离 `d`，`d ≤ 5` 时就是 `d`，否则缺省 7。
///
/// 官方用 `DynamicGraphMinFixedPoint` 增量维护：`setDirty` / `onSectionLoad` 只通知
/// 改动的段，`sectionsToVillage` 前 `runAllUpdates()`。这里的查询是 `&self`（并行实体
/// 驱动共用只读视图），没法查询前再推进，于是每个写操作末尾就按闭式增量更新：
/// 新源把自己的 11³ 立方体逐格取小，离开的源把自己的立方体逐格按附近剩余的源重算。
/// 最小解唯一，结果和整表重算逐段相同（见差分单测）。
#[derive(Debug, Clone, Default)]
pub struct DistanceTracker {
    levels: HashMap<(i32, i32, i32), u8, ChunkHasherBuilder>,
}

/// 一个源段能影响到的最远距离：5 级段不再扩散，6 级不会出现。
const VILLAGE_REACH: i32 = NO_VILLAGE_LEVEL - 2;

/// 两段之间的切比雪夫距离（按 `i32` 环绕相减，存档里的极端坐标也不会溢出）。
fn section_chebyshev(a: (i32, i32, i32), b: (i32, i32, i32)) -> u32 {
    a.0.wrapping_sub(b.0)
        .unsigned_abs()
        .max(a.1.wrapping_sub(b.1).unsigned_abs())
        .max(a.2.wrapping_sub(b.2).unsigned_abs())
}

/// 以 `center` 为中心、半径 [`VILLAGE_REACH`] 的立方体里每一段，连同它相对中心的偏移。
fn reach_cube(center: (i32, i32, i32)) -> impl Iterator<Item = ((i32, i32, i32), u8)> {
    (-VILLAGE_REACH..=VILLAGE_REACH).flat_map(move |dx| {
        (-VILLAGE_REACH..=VILLAGE_REACH).flat_map(move |dy| {
            (-VILLAGE_REACH..=VILLAGE_REACH).map(move |dz| {
                let key = (
                    center.0.wrapping_add(dx),
                    center.1.wrapping_add(dy),
                    center.2.wrapping_add(dz),
                );
                // 偏移每一维都不超过 5，`u8` 放得下。
                let level = dx
                    .unsigned_abs()
                    .max(dy.unsigned_abs())
                    .max(dz.unsigned_abs()) as u8;
                (key, level)
            })
        })
    })
}

/// 一段里被占用的「村庄类 POI」条数，即 `PoiSection::is_village_center`
/// 判定所用的计数形式（`#minecraft:village` 标签 + `IS_OCCUPIED`）。不分配。
fn village_occupied_count(section: &PoiSection) -> u32 {
    let mut count = 0u32;
    for (&kind, keys) in &section.by_type {
        if !is_village_type(kind) {
            continue;
        }
        for key in keys {
            if let Some(record) = section.records.get(key)
                && Occupancy::IsOccupied.accepts(record.free_tickets, record.max_tickets())
            {
                count += 1;
            }
        }
    }
    count
}

/// 一次写操作里源状态切换了的段，攒齐后由 [`PoiStore::apply_source_delta`] 一次刷新。
#[derive(Debug, Default)]
struct SourceDelta {
    /// 变成源的段。
    added: Vec<(i32, i32, i32)>,
    /// 不再是源的段（含随列离开的源段）。
    removed: Vec<(i32, i32, i32)>,
}

impl DistanceTracker {
    /// 新源：它影响得到的立方体里逐格取小。
    fn add_source(&mut self, source: (i32, i32, i32)) {
        self.lower_cube(source);
    }

    fn lower_cube(&mut self, source: (i32, i32, i32)) {
        for (key, level) in reach_cube(source) {
            self.levels
                .entry(key)
                .and_modify(|old| *old = (*old).min(level))
                .or_insert(level);
        }
    }

    /// 源 `removed` 已离开源集合：它影响得到的立方体里逐格按 `nearby` 重算。
    /// `nearby` 必须含有剩余源里距 `removed` 不超过 2×5 的全部段：立方体里的段
    /// 只可能从这些源拿到 ≤ 5 的级别，立方体外的段本来就和 `removed` 无关。
    fn remove_source(&mut self, removed: (i32, i32, i32), nearby: &[(i32, i32, i32)]) {
        for (key, _) in reach_cube(removed) {
            let best = nearby
                .iter()
                .map(|&source| section_chebyshev(key, source))
                .min()
                .unwrap_or(u32::MAX);
            if best <= VILLAGE_REACH as u32 {
                self.levels.insert(key, best as u8);
            } else {
                self.levels.remove(&key);
            }
        }
    }

    /// 整表按源集合重建（闭式，逐源取小）。
    fn rebuild(&mut self, sources: impl IntoIterator<Item = (i32, i32, i32)>) {
        self.levels.clear();
        for source in sources {
            self.lower_cube(source);
        }
    }

    /// 从给定的源段集合按 BFS 重算不动点（原来的完整算法，留作朴素参照）。
    /// 最小解唯一，所以只要源集合一致，结果就和闭式、和增量维护逐段相同。
    fn compute<I: IntoIterator<Item = (i32, i32, i32)>>(&mut self, sources: I) {
        self.levels.clear();
        let mut queue = std::collections::VecDeque::new();
        for key in sources {
            if self.levels.get(&key).is_none_or(|&old| old > 0) {
                self.levels.insert(key, 0);
                queue.push_back((key, 0u8));
            }
        }
        while let Some((key, level)) = queue.pop_front() {
            // 官方 `SectionTracker.checkNeighborsAfterUpdate` 在「级别下降」且
            // `level >= levelCount - 2`（= 5）时直接返回，所以从 5 级段不再往外扩散，
            // 6 级段实际上不会出现；`sectionsToVillage` 的最大返回值是 5。
            // 用 `poi-oracle` 的 `VillageProbe` 实测：0..5 逐级、6 起为 7。
            if level >= (NO_VILLAGE_LEVEL - 2) as u8 {
                continue;
            }
            let next = level + 1;
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        if dx == 0 && dy == 0 && dz == 0 {
                            continue;
                        }
                        let neighbour = (key.0 + dx, key.1 + dy, key.2 + dz);
                        if self.levels.get(&neighbour).is_none_or(|&old| old > next) {
                            self.levels.insert(neighbour, next);
                            queue.push_back((neighbour, next));
                        }
                    }
                }
            }
        }
    }

    /// 按当前已加载的段整表重算不动点（朴素实现，供差分 / 校验用）。
    pub fn update(&mut self, store: &PoiStore) {
        let sources: Vec<(i32, i32, i32)> = store
            .sections_loaded()
            .filter(|(_, section)| section.is_some_and(PoiSection::is_village_center))
            .map(|(key, _)| *key)
            .collect();
        self.compute(sources);
    }

    /// `sectionsToVillage(SectionPos)`：不动点算完后查级别，没条目就是 7。
    pub fn level(&self, pos: SectionPos) -> i32 {
        self.levels
            .get(&section_key(pos))
            .map_or(NO_VILLAGE_LEVEL, |&level| i32::from(level))
    }

    /// 全部算出的级别（≤6），按段坐标排好，对拍逐段比。
    pub fn levels(&self) -> Vec<((i32, i32, i32), i32)> {
        let mut levels: Vec<_> = self
            .levels
            .iter()
            .map(|(&key, &level)| (key, i32::from(level)))
            .collect();
        levels.sort_unstable();
        levels
    }
}

impl PoiStore {
    /// 这一段现在是不是 `DistanceTracker` 的源（`PoiManager.isVillageCenter`）。
    pub fn is_village_center(&self, pos: SectionPos) -> bool {
        self.get(pos).is_some_and(PoiSection::is_village_center)
    }

    /// `sectionsToVillage`：直接读缓存的距离表。每个写操作末尾已经把这次
    /// 切换了源状态的段推进完（相当于官方查询前的 `runAllUpdates`），查询不再重算；
    /// 逐段结果与朴素整表重算一致（见差分单测）。
    pub fn sections_to_village(&self, pos: SectionPos) -> i32 {
        self.distance.level(pos)
    }

    /// 只重算一段的源计数（官方 `setDirty` 只通知这一段）；源状态切换了才更新距离表。
    fn sync_village_section(&mut self, key: (i32, i32, i32)) {
        if self.village_count_disabled {
            return;
        }
        let count = self
            .sections
            .get(&key)
            .and_then(Option::as_ref)
            .map_or(0, village_occupied_count);
        let mut delta = SourceDelta::default();
        self.set_source_count(key, count, &mut delta);
        self.apply_source_delta(delta);
    }

    /// 记下 `key` 这一段现在的占用计数；源状态切换了就记进 `delta`。
    fn set_source_count(&mut self, key: (i32, i32, i32), count: u32, delta: &mut SourceDelta) {
        if self.village_count_disabled {
            return;
        }
        if count > 0 {
            if self.village_sources.insert(key, count).is_none() {
                delta.added.push(key);
            }
        } else if !self.village_sources.is_empty() && self.village_sources.remove(&key).is_some() {
            delta.removed.push(key);
        }
    }

    /// 段 `key` 即将装进 `section`（`None` = 盘上没有）：按它重新核对源状态。
    fn count_source(
        &mut self,
        key: (i32, i32, i32),
        section: Option<&PoiSection>,
        delta: &mut SourceDelta,
    ) {
        if self.village_count_disabled {
            return;
        }
        let count = section.map_or(0, village_occupied_count);
        self.set_source_count(key, count, delta);
    }

    /// 段 `key` 已经离开这张表：它要是源，就记成离开。
    fn forget_source(&mut self, key: (i32, i32, i32), delta: &mut SourceDelta) {
        self.set_source_count(key, 0, delta);
    }

    /// 把一次写操作攒下的源状态切换推进到距离表。
    ///
    /// 增量的代价约是「切换的源数 × 一个 11³ 立方体」，整表重建是「剩余源数 × 立方体」，
    /// 哪个小走哪个；一批里多列改变源的也只在这里刷新一次。
    fn apply_source_delta(&mut self, delta: SourceDelta) {
        if self.village_count_disabled {
            return;
        }
        let SourceDelta { added, removed } = delta;
        // 同一批里先离开又回来（或反过来）的段，按批末的状态算。
        let removed: Vec<_> = removed
            .into_iter()
            .filter(|key| !self.village_sources.contains_key(key))
            .collect();
        let added: Vec<_> = added
            .into_iter()
            .filter(|key| self.village_sources.contains_key(key))
            .collect();
        if removed.is_empty() && added.is_empty() {
            return;
        }
        #[cfg(test)]
        {
            self.distance_refreshes += 1;
        }
        if removed.len() + added.len() >= self.village_sources.len() {
            self.rebuild_village_distance();
            return;
        }
        let reach = 2 * VILLAGE_REACH as u32;
        for &gone in &removed {
            let nearby: Vec<_> = self
                .village_sources
                .keys()
                .copied()
                .filter(|&source| section_chebyshev(source, gone) <= reach)
                .collect();
            self.distance.remove_source(gone, &nearby);
        }
        for &source in &added {
            self.distance.add_source(source);
        }
    }

    /// 全量重算源计数并重建距离表：新拆出来的表，以及调用方绕过
    /// [`Self::section_mut`] 直接改了记录之后用。
    fn resync_village_all(&mut self) {
        if self.village_count_disabled {
            return;
        }
        #[cfg(test)]
        {
            self.distance_refreshes += 1;
        }
        let sources: Vec<((i32, i32, i32), u32)> = self
            .sections
            .iter()
            .filter_map(|(&key, section)| {
                let section = section.as_ref()?;
                let count = village_occupied_count(section);
                (count > 0).then_some((key, count))
            })
            .collect();
        self.village_sources.clear();
        for (key, count) in sources {
            self.village_sources.insert(key, count);
        }
        self.rebuild_village_distance();
    }

    /// 从当前源集合整表重建距离表。
    fn rebuild_village_distance(&mut self) {
        if self.village_count_disabled {
            return;
        }
        self.distance.rebuild(self.village_sources.keys().copied());
    }

    /// 通过 [`Self::section_mut`] 直接改动了影响村庄中心的记录后，调用方用它
    /// 重建源计数与距离表；其余改动入口会自动维护。
    pub fn resync_village_distance(&mut self) {
        self.resync_village_all();
    }

    /// `poi-oracle` 的「漏维护计数」改坏自检置位：关掉计数与距离表维护，
    /// 用来确认对拍能抓到这类漏维护。生产路径不调用。
    pub fn disable_village_count_maintenance(&mut self) {
        self.village_count_disabled = true;
    }

    /// `ServerLevel.isCloseToVillage(pos, sectionDistance)`，超过 6 直接假。
    pub fn is_close_to_village(&self, pos: BlockPos, section_distance: i32) -> bool {
        if section_distance > MAX_VILLAGE_DISTANCE {
            return false;
        }
        self.sections_to_village(SectionPos::of(pos)) <= section_distance
    }

    /// 只读地列出已加载的段（含 `None` 段），给朴素整表重算用。
    fn sections_loaded(
        &self,
    ) -> impl Iterator<Item = (&(i32, i32, i32), Option<&PoiSection>)> + '_ {
        self.sections
            .iter()
            .map(|(key, section)| (key, section.as_ref()))
    }
}

/// 一次方块变化引起的 POI 增量，供 `Region` 在写方块时同刻应用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoiDelta {
    None,
    Added { pos: BlockPos, kind: PoiType },
    Removed(BlockPos),
}

/// `BlockPos.distSqr(Vec3i)` 用 double 累加，这里用 i64 等价（坐标都在 i32 范围，
/// 平方和按 f64 精确可表示到 2⁵³；Bamboo 的坐标上限比这小）。
fn distance_sqr(from: BlockPos, to: BlockPos) -> i64 {
    let dx = i64::from(to.x) - i64::from(from.x);
    let dy = i64::from(to.y) - i64::from(from.y);
    let dz = i64::from(to.z) - i64::from(from.z);
    dx * dx + dy * dy + dz * dz
}

/// 官方 `ChunkPos.rangeClosed(center, radius)`：从 `(x-r, z-r)` 出发，x 逐个
/// 增到 `x+r` 后回到 `x-r` 并把 z 加一，直到 `(x+r, z+r)`。也就是 z 外层、
/// x 内层都升序（见 `ChunkPos$2.tryAdvance` 字节码）。
fn chunk_range_closed(center: ChunkPos, radius: i32) -> Vec<ChunkPos> {
    if radius < 0 {
        return Vec::new();
    }
    let size = i64::from(radius) * 2 + 1;
    if size > 4096 {
        // 客户端给的半径不受信任：不能分配无界的表。
        return Vec::new();
    }
    let mut out = Vec::with_capacity((size * size) as usize);
    for z in center.z - radius..=center.z + radius {
        for x in center.x - radius..=center.x + radius {
            out.push(ChunkPos::new(x, z));
        }
    }
    out
}

#[cfg(test)]
mod village_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::{blocks, poi};

    fn bed_head() -> u32 {
        // 16 色床里挑一个 HEAD 状态；官方导出的 `home` 匹配表里任一个都行。
        *poi::POI_TYPES[poi::poi_type_id("home").unwrap() as usize]
            .states
            .first()
            .unwrap()
    }

    fn bell() -> u32 {
        *poi::POI_TYPES[poi::poi_type_id("meeting").unwrap() as usize]
            .states
            .first()
            .unwrap()
    }

    /// 官方 `Short2ObjectOpenHashMap.values()` 的槽序（用 javap + JVM 探针核对过）。
    #[test]
    fn packed_record_order_matches_fastutil() {
        let kind = poi::poi_type_id("armorer").unwrap();
        let mut section = PoiSection::empty();
        // 和 /tmp/FastutilProbe.java 的键集一致。
        for (x, z) in [(1, 1), (4, 1), (10, 1), (13, 1), (1, 4), (4, 4), (7, 4)] {
            section.add(BlockPos::new(x, -60, z), kind);
        }
        let packed: Vec<(i32, i32)> = section
            .records()
            .map(|record| (record.pos.x, record.pos.z))
            .collect();
        assert_eq!(
            packed,
            vec![(10, 1), (4, 4), (4, 1), (1, 4), (7, 4), (13, 1), (1, 1)]
        );
    }

    #[test]
    fn tickets_follow_the_official_limits() {
        let mut bed = PoiRecord::new(BlockPos::new(1, -60, 2), poi::poi_type_id("home").unwrap());
        assert_eq!(bed.free_tickets, 1);
        assert!(bed.acquire_ticket());
        assert!(!bed.acquire_ticket(), "只有一张票");
        assert!(bed.is_occupied());
        assert!(bed.release_ticket());
        assert!(!bed.release_ticket(), "已经满了");

        let mut bell = PoiRecord::new(
            BlockPos::new(3, -60, 4),
            poi::poi_type_id("meeting").unwrap(),
        );
        assert_eq!(bell.free_tickets, 32);
        for _ in 0..32 {
            assert!(bell.acquire_ticket());
        }
        assert!(!bell.acquire_ticket());

        let rod = PoiRecord::new(
            BlockPos::new(5, 80, 6),
            poi::poi_type_id("lightning_rod").unwrap(),
        );
        assert_eq!(rod.free_tickets, 0);
        assert!(!rod.has_space());
        assert!(!rod.is_occupied(), "0 票的 POI 永远不算被占用");
    }

    #[test]
    fn block_changes_register_and_unregister() {
        let mut store = PoiStore::new();
        let pos = BlockPos::new(3, -60, 5);
        let bed = bed_head();
        let bell = bell();
        assert_eq!(
            store.on_block_state_change(pos, blocks::AIR, bed),
            PoiDelta::Added {
                pos,
                kind: poi::poi_type_id("home").unwrap()
            }
        );
        assert_eq!(store.get_type(pos), poi::poi_type_id("home"));
        assert_eq!(
            store.on_block_state_change(pos, bed, bell),
            PoiDelta::Added {
                pos,
                kind: poi::poi_type_id("meeting").unwrap()
            }
        );
        assert_eq!(store.get_type(pos), poi::poi_type_id("meeting"));
        assert_eq!(
            store.on_block_state_change(pos, bell, blocks::AIR),
            PoiDelta::Removed(pos)
        );
        assert_eq!(store.get_type(pos), None);
        // 同类型之间换状态：官方直接返回，既不删也不重建、票数不动。
        let another_bed = *poi::POI_TYPES[poi::poi_type_id("home").unwrap() as usize]
            .states
            .last()
            .unwrap();
        assert_eq!(
            store.on_block_state_change(pos, blocks::AIR, bed),
            PoiDelta::Added {
                pos,
                kind: poi::poi_type_id("home").unwrap()
            }
        );
        store.take(|_| true, |_, _| true, pos, 4);
        assert_eq!(store.free_tickets(pos), 0);
        assert_eq!(
            store.on_block_state_change(pos, bed, another_bed),
            PoiDelta::None,
            "同一 POI 类型换状态不动记录"
        );
        assert_eq!(store.free_tickets(pos), 0, "票数也要保住");
    }

    #[test]
    fn queries_use_the_official_traversal_order() {
        let mut store = PoiStore::new();
        let bed = bed_head();
        // 三段：同段内 + 跨段，半径覆盖 2 个区块环。
        for (x, z) in [(1, 1), (3, 1), (17, 1), (1, 17)] {
            let pos = BlockPos::new(x, -60, z);
            store.on_block_state_change(pos, blocks::AIR, bed);
        }
        let center = BlockPos::new(0, -60, 0);
        let all = store.get_in_range(|_| true, center, 48, Occupancy::Any);
        assert_eq!(all.len(), 4);
        // 官方 ChunkPos.rangeClosed 的 z 外层、x 内层升序；同段内按 Java
        // HashSet<PoiRecord> 的桶序（Vec3i.hashCode = (y + z*31)*31 + x）。
        let positions: Vec<_> = all
            .iter()
            .map(|record| (record.pos.x, record.pos.z))
            .collect();
        assert_eq!(positions, vec![(1, 1), (3, 1), (17, 1), (1, 17)]);
        // 并列距离时 `findClosest` 取遍历序第一个。
        assert_eq!(
            store.find_closest(
                |_| true,
                |_| true,
                BlockPos::new(2, -60, 1),
                48,
                Occupancy::Any
            ),
            Some(BlockPos::new(1, -60, 1))
        );
    }

    #[test]
    fn take_and_release_update_tickets_and_dirty_chunks() {
        let mut store = PoiStore::new();
        let pos = BlockPos::new(1, -60, 1);
        store.on_block_state_change(pos, blocks::AIR, bed_head());
        store.take_dirty_chunks();
        assert_eq!(store.take(|_| true, |_, _| true, pos, 8), Some(pos));
        assert_eq!(store.free_tickets(pos), 0);
        assert!(store.dirty_chunks().contains(&pos.chunk()));
        assert!(store.release(pos));
        assert_eq!(store.free_tickets(pos), 1);
        assert!(!store.release(pos), "已经满了也标脏，但返回 false");
        assert!(!store.release(BlockPos::new(99, 0, 99)), "没登记过不 panic");
    }

    /// 官方的源条件是「VILLAGE 标签 + IS_OCCUPIED」：新建的钟有 32 张票，
    /// 还没被村民认领时 `freeTickets == maxTickets`，不算村庄中心。
    #[test]
    fn village_distance_starts_only_from_an_occupied_center() {
        let mut store = PoiStore::new();
        let bell = bell();
        let pos = BlockPos::new(4, -60, 4);
        store.on_block_state_change(pos, blocks::AIR, bell);
        let center = SectionPos::of(pos);
        assert_eq!(
            store.sections_to_village(center),
            NO_VILLAGE_LEVEL,
            "没被占用过的钟不是源"
        );
        assert!(store.take(|_| true, |_, _| true, pos, 8).is_some());
        let mut tracker = DistanceTracker::default();
        tracker.update(&store);
        assert_eq!(tracker.level(center), 0);
        assert_eq!(tracker.level(center.offset(3, -2, 1)), 3, "切比雪夫距离");
        assert_eq!(tracker.level(center.offset(5, 0, 0)), 5);
        assert_eq!(
            tracker.level(center.offset(6, 0, 0)),
            NO_VILLAGE_LEVEL,
            "官方从 5 级段起不再扩散"
        );
        assert!(store.is_close_to_village(pos.offset(0, 0, 0), 1));
        assert!(!store.is_close_to_village(pos.offset(7 * 16, 0, 0), 1));
        assert!(!store.is_close_to_village(pos, 7), "超过 6 直接假");
    }

    /// 岛拆合：每个已加载段的记录（含票数）前后逐项相同、不丢；两边各自只
    /// 有自己的段，合并后没有重复。
    #[test]
    fn split_and_absorb_keep_every_loaded_section_record() {
        let home = poi::poi_type_id("home").unwrap();
        let meeting = poi::poi_type_id("meeting").unwrap();
        let mut store = PoiStore::new();
        for (chunk, y, z) in [(0, -4, 2), (0, -3, 3), (2, -4, 4), (-3, -4, 5)] {
            let at = BlockPos::new(chunk * 16 + 1, y * 16 + 1, z);
            store.add(at, if chunk == 2 { meeting } else { home });
        }
        store.take(|_| true, |_, _| true, BlockPos::new(2 * 16 + 1, -63, 4), 4);
        store.take_dirty_chunks();
        store.mark_dirty(ChunkPos::new(2, 0));
        let before = store.snapshot();
        let moving: BTreeSet<ChunkPos> = [ChunkPos::new(2, 0), ChunkPos::new(-3, 0)]
            .into_iter()
            .collect();

        let child = store.split_off(&moving);
        let parent_sections = store.snapshot();
        let child_sections = child.snapshot();
        assert!(
            parent_sections
                .iter()
                .all(|((x, _, _), _)| !moving.contains(&ChunkPos::new(*x, 0)))
        );
        assert!(
            child_sections
                .iter()
                .all(|((x, _, _), _)| moving.contains(&ChunkPos::new(*x, 0)))
        );
        assert_eq!(parent_sections.len() + child_sections.len(), before.len());
        assert!(store.dirty_chunks().is_empty(), "脏标记跟着段搬走");
        assert!(child.dirty_chunks().contains(&ChunkPos::new(2, 0)));

        store.absorb(child);
        assert_eq!(store.snapshot(), before, "合并后逐项相同");

        // 卸载：先取出（存盘快照读它），再从表里丢掉。
        let taken = store.take_column(ChunkPos::new(2, 0));
        assert_eq!(taken.sections.len(), 1);
        assert!(store.snapshot().iter().all(|((x, _, _), _)| *x != 2));
        assert!(!store.is_chunk_loaded(ChunkPos::new(2, 0)));
        assert!(!store.dirty_chunks().contains(&ChunkPos::new(2, 0)));
    }

    /// 差分：随机增删 POI、装卸段之后，缓存的 `sections_to_village` 每一步
    /// 都与整表重算的朴素实现逐段一致。覆盖源出现 / 消失、票数变化、
    /// 段装载（带被占用记录）、段卸载、同位置换类型等路径。
    #[test]
    fn village_distance_cache_matches_full_recompute() {
        // 自带 LCG，序列确定可复现，不引入外部依赖。
        let mut state: u64 = 0x2545_f491_4f6c_dd1d;
        let mut rand = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };

        let home = poi::poi_type_id("home").unwrap();
        let meeting = poi::poi_type_id("meeting").unwrap();
        let armorer = poi::poi_type_id("armorer").unwrap();
        let rod = poi::poi_type_id("lightning_rod").unwrap();
        let kinds = [home, meeting, armorer, rod];

        // 候选位置聚在几个相邻段 / 区块里，让村庄距离拉开 0..5 / 7 的梯度，
        // 也让朴素 BFS 的覆盖球不至于铺得太大（差分每步都要重算一次）。
        let mut positions = Vec::new();
        for cx in -1..=1 {
            for cz in 0..=1 {
                for &(dx, dy, dz) in &[(1i32, -60i32, 1i32), (5, -43, 9), (12, -60, 3)] {
                    positions.push(BlockPos::new(cx * 16 + dx, dy, cz * 16 + dz));
                }
            }
        }

        // 查询网格：既覆盖候选段，也覆盖远到不可达的段。
        let mut queries = Vec::new();
        for sx in -3..=3 {
            for sy in -5..=-2 {
                for sz in -2..=2 {
                    queries.push(SectionPos::new(sx, sy, sz));
                }
            }
        }

        let compare = |store: &PoiStore, step: usize| {
            let mut naive = DistanceTracker::default();
            naive.update(store);
            for &q in &queries {
                assert_eq!(
                    store.sections_to_village(q),
                    naive.level(q),
                    "step {step} at ({},{},{})",
                    q.x,
                    q.y,
                    q.z
                );
            }
        };

        let mut store = PoiStore::new();
        compare(&store, 0);

        for step in 1..=120 {
            let op = rand() % 10;
            let at = positions[(rand() as usize) % positions.len()];
            let kind = kinds[(rand() as usize) % kinds.len()];
            match op {
                0..=2 => {
                    store.add(at, kind);
                }
                3..=4 => {
                    store.remove(at);
                }
                5 => {
                    store.take(|_| true, |_, _| true, at, 24);
                }
                6 => {
                    store.release(at);
                }
                7 => {
                    // 装载一整列：段里带若干被占用的村庄类 POI（票数 < 上限）。
                    let chunk = at.chunk();
                    let y = SectionPos::of(at).y;
                    let mut section = PoiSection::empty();
                    for (i, &k) in kinds.iter().enumerate() {
                        let p = BlockPos::new(at.x, at.y + i as i32, at.z);
                        section.add(p, k);
                        if i % 2 == 0
                            && let Some(record) = section.get_mut(p)
                        {
                            record.free_tickets = 0;
                        }
                    }
                    store.install_chunk(chunk, Some(vec![(y, section)]));
                }
                8 => {
                    let _ = store.take_column(at.chunk());
                }
                _ => {
                    // 装载一个没有 POI 数据的列（全是 None 段）。
                    store.install_chunk(at.chunk(), None);
                }
            }
            compare(&store, step);
        }
    }

    #[test]
    fn refresh_keeps_tickets_and_marks_the_section_valid() {
        let mut store = PoiStore::new();
        let pos = BlockPos::new(2, -60, 3);
        store.on_block_state_change(pos, blocks::AIR, bed_head());
        store.take(|_| true, |_, _| true, pos, 8);
        let section_pos = SectionPos::of(pos);
        let mut section = store
            .sections
            .remove(&section_key(section_pos))
            .expect("刚登记过")
            .expect("段已加载");
        section.valid = false;
        store
            .sections
            .insert(section_key(section_pos), Some(section));
        let from_blocks = vec![(pos, poi::poi_type_id("home").unwrap())];
        assert!(store.check_consistency_with_blocks(section_pos, from_blocks.clone()));
        assert_eq!(store.free_tickets(pos), 0, "refresh 保留扣掉的票");
        assert!(store.get(section_pos).unwrap().is_valid());
        assert!(
            !store.check_consistency_with_blocks(section_pos, from_blocks),
            "只做一次"
        );
    }
}
