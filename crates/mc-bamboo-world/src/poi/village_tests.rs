//! 村庄距离的局部维护：每一步都和「整表重数源段、BFS 重算距离」逐段比。
//!
//! 随机序列覆盖装 / 卸 / 增减占用 / 拆合岛 / 交接往返 / 越界旧档 / 按方块重建；
//! 另有逐项的边界用例：无占用源、源被删除、源从零到非零、增减票、交接后往返、
//! 岛拆合、越界旧档、一批只刷新一次。
//!
//! Local village-distance upkeep, compared section by section with a full
//! recount plus BFS after every step.

use std::collections::BTreeSet;

use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::poi;

use super::*;

/// 差分参照：按当前已加载段整表重数源段（走官方 `find` 口径），BFS 重算距离表，
/// 和缓存的源集合、距离表逐项比，再逐段比 `sections_to_village`。
fn assert_matches_full_recompute(store: &PoiStore, context: &str) {
    let mut expected: Vec<((i32, i32, i32), u32)> = store
        .sections
        .iter()
        .filter_map(|(&key, section)| {
            let count = section
                .as_ref()?
                .find(is_village_type, Occupancy::IsOccupied)
                .len() as u32;
            (count > 0).then_some((key, count))
        })
        .collect();
    expected.sort_unstable();
    let mut sources: Vec<((i32, i32, i32), u32)> = store
        .village_sources
        .iter()
        .map(|(&key, &count)| (key, count))
        .collect();
    sources.sort_unstable();
    assert_eq!(sources, expected, "{context}: 源段集合");

    let mut naive = DistanceTracker::default();
    naive.update(store);
    let naive_levels = naive.levels();
    assert_eq!(store.distance.levels(), naive_levels, "{context}: 距离表");
    // 逐段：两边的表项，再加每个源段外一圈（6、7 级应当都是 7）。
    let mut probes: BTreeSet<(i32, i32, i32)> = naive_levels.iter().map(|&(key, _)| key).collect();
    for &(key, _) in &expected {
        for d in [-7, -6, 6, 7] {
            probes.insert((key.0 + d, key.1, key.2));
            probes.insert((key.0, key.1 + d, key.2));
            probes.insert((key.0, key.1, key.2 + d));
        }
    }
    for (x, y, z) in probes {
        let at = SectionPos::new(x, y, z);
        assert_eq!(
            store.sections_to_village(at),
            naive.level(at),
            "{context}: sections_to_village({x},{y},{z})"
        );
    }
}

/// 自带的 xorshift，序列确定可复现。
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

fn kind(name: &str) -> PoiType {
    poi::poi_type_id(name).unwrap()
}

/// 这批区块柱上的 POI 段里有没有传送门（决定修订号该不该变）。
fn any_portal<'a>(sections: impl IntoIterator<Item = &'a PoiSection>) -> bool {
    sections.into_iter().any(section_has_portal)
}

/// 随机序列的取值范围。区块 x 取到相距 10、11 段的组合：删源时恰好卡在
/// 「附近的源」那条 2×5 的边界上。
struct Space {
    chunks: Vec<ChunkPos>,
    /// 世界高度以内的段。
    ys: [i32; 4],
    /// 随列装进来的段，含越出主世界高度（-4..=19）的旧档段。
    column_ys: [i32; 6],
    kinds: [PoiType; 5],
}

impl Space {
    fn new() -> Self {
        let mut chunks = Vec::new();
        for x in [-1, 0, 1, 4, 9, 10, 11] {
            for z in [0, 1, 6] {
                chunks.push(ChunkPos::new(x, z));
            }
        }
        Self {
            chunks,
            ys: [-4, -3, 0, 6],
            column_ys: [-5, -4, -3, 0, 6, 20],
            kinds: [
                kind("home"),
                kind("meeting"),
                kind("armorer"),
                kind("lightning_rod"),
                kind("nether_portal"),
            ],
        }
    }

    fn block_in(&self, rng: &mut Rng, chunk: ChunkPos, section_y: i32) -> BlockPos {
        let (dx, dy, dz) = rng.pick(&[(1, 1, 1), (5, 9, 3), (12, 15, 14)]);
        BlockPos::new(chunk.x * 16 + dx, section_y * 16 + dy, chunk.z * 16 + dz)
    }

    fn block(&self, rng: &mut Rng) -> BlockPos {
        let chunk = rng.pick(&self.chunks);
        let y = rng.pick(&self.ys);
        self.block_in(rng, chunk, y)
    }

    /// 一段随机的 POI：0–3 条记录，一部分被占用；四分之一按存档里 `Valid=false` 造。
    fn section(&self, rng: &mut Rng, chunk: ChunkPos, y: i32) -> PoiSection {
        let mut records = Vec::new();
        for _ in 0..rng.below(4) {
            let mut record = PoiRecord::new(self.block_in(rng, chunk, y), rng.pick(&self.kinds));
            let max = record.max_tickets();
            if max > 0 && rng.below(2) == 0 {
                record.free_tickets = rng.below(max as usize) as i32;
            }
            records.push(record);
        }
        PoiSection::from_packed(rng.below(4) != 0, records)
    }

    /// 一整列随机段（`y` 互不相同）。
    fn column(&self, rng: &mut Rng, chunk: ChunkPos) -> Vec<(i32, PoiSection)> {
        let mut ys: Vec<i32> = self
            .column_ys
            .iter()
            .copied()
            .filter(|_| rng.below(3) == 0)
            .collect();
        ys.dedup();
        ys.into_iter()
            .map(|y| (y, self.section(rng, chunk, y)))
            .collect()
    }

    fn chunk_set(&self, rng: &mut Rng, one_in: usize) -> BTreeSet<ChunkPos> {
        self.chunks
            .iter()
            .copied()
            .filter(|_| rng.below(one_in) == 0)
            .collect()
    }
}

/// 一步「不搬列」的写操作：增删 POI、扣还票、按方块重建、全量重同步。
fn mutate(store: &mut PoiStore, space: &Space, rng: &mut Rng) {
    match rng.below(8) {
        0..=2 => {
            let at = space.block(rng);
            store.add(at, rng.pick(&space.kinds));
        }
        3 => {
            store.remove(space.block(rng));
        }
        4 | 5 => {
            let radius = rng.pick(&[0, 8, 32]);
            store.take(|_| true, |_, _| true, space.block(rng), radius);
        }
        6 => {
            store.release(space.block(rng));
        }
        _ => {
            // 官方 `checkConsistencyWithBlocks`：无效段按方块重建（保留同位置的票），
            // 没有段时按方块建新段。
            let chunk = rng.pick(&space.chunks);
            let y = rng.pick(&space.ys);
            let mut found = Vec::new();
            for _ in 0..rng.below(3) {
                found.push((space.block_in(rng, chunk, y), rng.pick(&space.kinds)));
            }
            found.sort_by_key(|&(at, _)| (at.y, at.z, at.x));
            found.dedup_by_key(|&mut (at, _)| at);
            store.check_consistency_with_blocks(SectionPos::new(chunk.x, y, chunk.z), found);
        }
    }
}

/// 装一列并核对：脏标记不动，修订号只在旧段或新段带传送门时加一。
fn install(store: &mut PoiStore, pos: ChunkPos, column: Option<Vec<(i32, PoiSection)>>) {
    let dirty = store.dirty_chunks().clone();
    let revision = store.portal_revision();
    let had_portal = any_portal(store.column_sections(pos).into_iter().map(|(_, s)| s));
    let brings_portal = column
        .as_ref()
        .is_some_and(|sections| any_portal(sections.iter().map(|(_, s)| s)));
    store.install_chunk(pos, column);
    assert_eq!(store.dirty_chunks(), &dirty, "装列不改脏标记");
    assert!(store.is_chunk_loaded(pos));
    assert_eq!(
        store.portal_revision() - revision,
        u64::from(had_portal || brings_portal),
        "装列的传送门修订号"
    );
}

/// 卸一批列并核对：只去掉这些列的脏标记和装载登记，修订号按带传送门的列数加。
fn take(store: &mut PoiStore, chunks: &BTreeSet<ChunkPos>) -> Vec<(ChunkPos, PoiColumn)> {
    let mut dirty = store.dirty_chunks().clone();
    let revision = store.portal_revision();
    let taken = if chunks.len() == 1 {
        let pos = *chunks.first().unwrap();
        vec![(pos, store.take_column(pos))]
    } else {
        store.take_columns(chunks.iter().copied())
    };
    let order: Vec<ChunkPos> = taken.iter().map(|&(pos, _)| pos).collect();
    assert_eq!(
        order,
        chunks.iter().copied().collect::<Vec<_>>(),
        "按给出的顺序取"
    );
    dirty.retain(|pos| !chunks.contains(pos));
    assert_eq!(store.dirty_chunks(), &dirty, "卸列只去掉这些列的脏标记");
    let portals = taken
        .iter()
        .filter(|(_, column)| any_portal(column.sections.values()))
        .count() as u64;
    assert_eq!(
        store.portal_revision() - revision,
        portals,
        "卸列的传送门修订号"
    );
    for &pos in chunks {
        assert!(!store.is_chunk_loaded(pos));
        assert!(store.column_sections(pos).is_empty());
    }
    taken
}

#[test]
fn local_village_upkeep_matches_full_recompute_on_random_sequences() {
    let space = Space::new();
    for seed in 1..=4u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut store = PoiStore::new();
        // 收回后还没装回的列，之后原样装回（交接往返）。
        let mut parked: Vec<(ChunkPos, PoiColumn)> = Vec::new();
        for step in 0..300 {
            let context = format!("seed {seed} step {step}");
            match rng.below(14) {
                0..=5 => mutate(&mut store, &space, &mut rng),
                6 => {
                    let pos = rng.pick(&space.chunks);
                    let column = space.column(&mut rng, pos);
                    install(&mut store, pos, Some(column));
                }
                7 => install(&mut store, rng.pick(&space.chunks), None),
                8 => {
                    let pos = rng.pick(&space.chunks);
                    parked.extend(take(&mut store, &BTreeSet::from([pos])));
                }
                9 => {
                    let chunks = space.chunk_set(&mut rng, 4);
                    parked.extend(take(&mut store, &chunks));
                }
                10 | 11 if !parked.is_empty() => {
                    let (pos, column) = parked.swap_remove(rng.below(parked.len()));
                    install(&mut store, pos, Some(column.sections.into_iter().collect()));
                }
                12 => {
                    // 岛拆合：拆出去的一半各自改几步，再合回来。
                    let chunks = space.chunk_set(&mut rng, 3);
                    let dirty = store.dirty_chunks().clone();
                    let mut child = store.split_off(&chunks);
                    let (moved, kept): (BTreeSet<_>, BTreeSet<_>) =
                        dirty.iter().partition(|pos| chunks.contains(pos));
                    assert_eq!(child.dirty_chunks(), &moved, "{context}: 脏标记跟着段走");
                    assert_eq!(store.dirty_chunks(), &kept, "{context}: 留下的脏标记");
                    assert_matches_full_recompute(&store, &format!("{context} 拆后本岛"));
                    assert_matches_full_recompute(&child, &format!("{context} 拆出的岛"));
                    for round in 0..rng.below(5) {
                        mutate(&mut child, &space, &mut rng);
                        mutate(&mut store, &space, &mut rng);
                        assert_matches_full_recompute(&child, &format!("{context} 子岛 {round}"));
                    }
                    let parent_dirty = store.dirty_chunks().clone();
                    let child_dirty = child.dirty_chunks().clone();
                    store.absorb(child);
                    let merged: BTreeSet<_> = parent_dirty.union(&child_dirty).copied().collect();
                    assert_eq!(store.dirty_chunks(), &merged, "{context}: 合岛不丢脏标记");
                }
                _ => store.resync_village_distance(),
            }
            assert_matches_full_recompute(&store, &context);
        }
    }
}

/// 无占用源：装卸带 POI 的列、扣还票都不碰距离表，查询全是 7。
#[test]
fn columns_without_occupied_village_records_never_touch_the_distance_table() {
    let mut store = PoiStore::new();
    let bell = BlockPos::new(4, -60, 4);
    store.add(bell, kind("meeting"));
    store.add(BlockPos::new(20, -60, 4), kind("lightning_rod"));
    for x in 0..8 {
        let pos = ChunkPos::new(x, 3);
        let mut section = PoiSection::empty();
        section.add(BlockPos::new(x * 16 + 2, -60, 50), kind("home"));
        store.install_column(
            pos,
            PoiColumn {
                sections: BTreeMap::from([(-4, section)]),
            },
        );
    }
    for round in 0..4 {
        for x in 0..8 {
            let pos = ChunkPos::new(x, 3);
            let column = store.take_column(pos);
            store.install_column(pos, column);
        }
        store.install_chunk(ChunkPos::new(round, 9), None);
    }
    assert_eq!(store.distance_refreshes, 0, "没有源，距离表一次也没动");
    assert!(store.distance.levels.is_empty());
    assert_eq!(
        store.sections_to_village(SectionPos::of(bell)),
        NO_VILLAGE_LEVEL
    );
    assert_matches_full_recompute(&store, "无占用源");
}

/// 有源时装卸和源段不相干的列：一次也不刷新距离表，结果不变。
#[test]
fn unrelated_column_moves_leave_an_existing_village_alone() {
    let mut store = PoiStore::new();
    let bed = BlockPos::new(1, 64, 1);
    store.add(bed, kind("home"));
    assert_eq!(store.take(|_| true, |_, _| true, bed, 1), Some(bed));
    for i in 0..64 {
        store.install_column(ChunkPos::new(i % 8, 20 + i / 8), PoiColumn::default());
    }
    let before = store.distance.levels();
    let refreshes = store.distance_refreshes;
    for i in 0..64 {
        let pos = ChunkPos::new(i % 8, 20 + i / 8);
        let column = store.take_column(pos);
        store.install_column(pos, column);
    }
    store.take_columns((0..8).map(|x| ChunkPos::new(x, 20)));
    assert_eq!(store.distance_refreshes, refreshes, "无关列不刷新");
    assert_eq!(store.distance.levels(), before);
    assert_eq!(store.sections_to_village(SectionPos::new(0, 4, 0)), 0);
    assert_eq!(store.sections_to_village(SectionPos::new(5, 4, 5)), 5);
    assert_matches_full_recompute(&store, "无关列");
}

/// 源从零到非零、增减票：钟第一次被认领才成为源；再扣、还一张不刷新；
/// 还掉最后一张才不再是源。
#[test]
fn a_section_turns_into_a_source_on_its_first_claim_and_back_on_its_last_release() {
    let mut store = PoiStore::new();
    let bell = BlockPos::new(4, -60, 4);
    store.add(bell, kind("meeting"));
    let center = SectionPos::of(bell);
    assert_eq!(store.sections_to_village(center), NO_VILLAGE_LEVEL);
    assert_eq!(store.distance_refreshes, 0);

    assert_eq!(store.take(|_| true, |_, _| true, bell, 8), Some(bell));
    assert_eq!(store.distance_refreshes, 1, "零到非零：刷新一次");
    assert_eq!(store.sections_to_village(center), 0);
    assert_eq!(store.sections_to_village(center.offset(5, 0, -5)), 5);
    assert_eq!(
        store.sections_to_village(center.offset(6, 0, 0)),
        NO_VILLAGE_LEVEL
    );

    assert_eq!(store.take(|_| true, |_, _| true, bell, 8), Some(bell));
    assert!(store.release(bell));
    assert_eq!(store.distance_refreshes, 1, "票数在正数间变化不刷新");
    assert_matches_full_recompute(&store, "还剩一张被占");

    assert!(store.release(bell));
    assert_eq!(store.distance_refreshes, 2, "非零到零：刷新一次");
    assert_eq!(store.sections_to_village(center), NO_VILLAGE_LEVEL);
    assert!(store.distance.levels.is_empty());
    assert_matches_full_recompute(&store, "票全还了");
}

/// 源被删除：拆方块、整列卸走都要把它的影响范围按剩下的源重算。两个源相距
/// 10 段时立方体相交（中间第 5 段两边都是 5 级），11 段时不相交；删掉一个，
/// 另一个照样管着自己那半边。远处另放一个源，让删除走增量而不是整表重建。
#[test]
fn removing_a_source_recomputes_its_reach_from_the_remaining_ones() {
    let claim = |store: &mut PoiStore, bed: BlockPos| {
        store.add(bed, kind("home"));
        assert_eq!(store.take(|_| true, |_, _| true, bed, 1), Some(bed));
    };
    for gap in [10, 11] {
        let mut store = PoiStore::new();
        let near = BlockPos::new(1, -60, 1);
        let far = BlockPos::new(gap * 16 + 1, -60, 1);
        let distant = BlockPos::new(40 * 16 + 1, -60, 1);
        for bed in [near, far, distant] {
            claim(&mut store, bed);
        }
        let edge = SectionPos::new(5, -4, 0);
        assert_eq!(store.sections_to_village(edge), 5);

        assert!(store.remove(near));
        assert_matches_full_recompute(&store, &format!("gap {gap} 拆掉近的"));
        let expected = if gap == 10 { 5 } else { NO_VILLAGE_LEVEL };
        assert_eq!(store.sections_to_village(edge), expected, "gap {gap}");

        // 第三个源离 `near` 3 段，再删 `near` 时由它接手周围的级别。
        let next = BlockPos::new(3 * 16 + 1, -60, 1);
        claim(&mut store, near);
        claim(&mut store, next);
        assert_matches_full_recompute(&store, &format!("gap {gap} 四个源"));
        assert!(store.remove(near));
        assert_matches_full_recompute(&store, &format!("gap {gap} 再拆一次"));
        assert_eq!(store.sections_to_village(SectionPos::of(near)), 3);

        let taken = store.take_column(next.chunk());
        assert_eq!(taken.sections.len(), 1);
        assert_matches_full_recompute(&store, &format!("gap {gap} 卸掉一列"));
        assert_eq!(
            store.sections_to_village(SectionPos::of(near)),
            NO_VILLAGE_LEVEL
        );
        assert_eq!(store.sections_to_village(SectionPos::of(far)), 0);

        assert_eq!(
            store.on_block_state_change(far, bed_head_state(), mc_bamboo_data::blocks::AIR),
            PoiDelta::Removed(far)
        );
        assert_eq!(
            store.sections_to_village(SectionPos::of(far)),
            NO_VILLAGE_LEVEL
        );
        assert_eq!(store.sections_to_village(SectionPos::of(distant)), 0);
        assert_matches_full_recompute(&store, &format!("gap {gap} 拆掉远的"));
        store.take_column(distant.chunk());
        assert!(
            store.distance.levels.is_empty(),
            "gap {gap}: 最后一个源也没了"
        );
        assert_matches_full_recompute(&store, &format!("gap {gap} 全拆"));
    }
}

fn bed_head_state() -> u32 {
    *poi::POI_TYPES[kind("home") as usize]
        .states
        .first()
        .unwrap()
}

/// 交接后往返：卸下带源的列再原样装回，距离表、记录和票数都回到原样；
/// 卸列去掉这一列的脏标记，装回不再标脏；带传送门的列两次都让修订号加一。
#[test]
fn a_column_round_trip_restores_the_village_and_keeps_the_original_bookkeeping() {
    let mut store = PoiStore::new();
    let bed = BlockPos::new(17, -60, 1);
    store.add(bed, kind("home"));
    store.take(|_| true, |_, _| true, bed, 1);
    store.add(BlockPos::new(18, -59, 2), kind("nether_portal"));
    let other = BlockPos::new(5 * 16 + 1, -60, 1);
    store.add(other, kind("home"));
    store.take(|_| true, |_, _| true, other, 1);
    let levels = store.distance.levels();
    let snapshot = store.snapshot();
    assert!(store.dirty_chunks().contains(&bed.chunk()));

    let revision = store.portal_revision();
    let column = store.take_column(bed.chunk());
    assert_eq!(store.portal_revision(), revision + 1);
    assert!(
        !store.dirty_chunks().contains(&bed.chunk()),
        "脏标记随列离开"
    );
    assert!(!store.is_chunk_loaded(bed.chunk()));
    assert_matches_full_recompute(&store, "卸下");
    assert_eq!(store.sections_to_village(SectionPos::of(bed)), 4);

    store.install_column(bed.chunk(), column);
    assert_eq!(store.portal_revision(), revision + 2);
    assert!(!store.dirty_chunks().contains(&bed.chunk()), "装回不标脏");
    assert_eq!(store.distance.levels(), levels, "往返后距离表原样");
    assert_eq!(store.snapshot(), snapshot, "往返后记录和票数原样");
    assert_eq!(store.free_tickets(bed), 0);
    assert_matches_full_recompute(&store, "装回");
}

/// 岛拆合：两座村庄分到两张表，各自的距离只看自己的源；合回来和拆之前逐段相同。
#[test]
fn split_and_absorb_carry_each_village_with_its_sections() {
    let mut store = PoiStore::new();
    let west = [BlockPos::new(1, -60, 1), BlockPos::new(17, -44, 1)];
    let east = [
        BlockPos::new(8 * 16 + 1, -60, 1),
        BlockPos::new(9 * 16 + 1, -60, 17),
    ];
    for bed in west.iter().chain(&east) {
        store.add(*bed, kind("home"));
        store.take(|_| true, |_, _| true, *bed, 1);
    }
    let levels = store.distance.levels();
    let moving: BTreeSet<ChunkPos> = east.iter().map(|bed| bed.chunk()).collect();

    let child = store.split_off(&moving);
    assert_matches_full_recompute(&store, "西边");
    assert_matches_full_recompute(&child, "东边");
    // 两座村相距 7–9 段，拆开前中间的段取两边的较小值；拆开后只看自己那边。
    let middle = SectionPos::new(5, -4, 0);
    assert_eq!(store.sections_to_village(middle), 4);
    assert_eq!(child.sections_to_village(middle), 3);
    assert_eq!(
        child.sections_to_village(SectionPos::of(west[0])),
        NO_VILLAGE_LEVEL
    );

    store.absorb(child);
    assert_eq!(store.distance.levels(), levels, "合回来逐段相同");
    assert_matches_full_recompute(&store, "合岛");
}

/// 越界旧档：存档里带着世界高度以外的段，整表重算会把它当源；局部核对也要按它的
/// `y` 算进来。卸列只取世界高度以内的段（原语义），越界段留在表里，仍是源；
/// 同一 `y` 装进不被占用的段才不再是源。
#[test]
fn old_save_sections_outside_the_world_height_count_like_a_full_recount() {
    let mut store = PoiStore::new();
    let pos = ChunkPos::new(2, 3);
    let above = MAX_SECTION_Y + 1;
    let bed = BlockPos::new(2 * 16 + 1, above * 16 + 1, 3 * 16 + 1);
    let mut record = PoiRecord::new(bed, kind("home"));
    record.free_tickets = 0;
    let occupied = PoiSection::from_packed(true, vec![record]);
    store.install_chunk(pos, Some(vec![(above, occupied)]));
    let section = SectionPos::new(pos.x, above, pos.z);
    assert_eq!(store.sections_to_village(section), 0);
    assert_eq!(store.sections_to_village(section.offset(0, -3, 0)), 3);
    assert_matches_full_recompute(&store, "越界段装入");

    let column = store.take_column(pos);
    assert!(column.sections.is_empty(), "卸列只取世界高度以内的段");
    assert_eq!(store.sections_to_village(section), 0, "越界段仍在表里");
    assert_matches_full_recompute(&store, "越界段卸列后");

    let free = PoiSection::from_packed(true, vec![PoiRecord::new(bed, kind("home"))]);
    store.install_chunk(pos, Some(vec![(above, free)]));
    assert_eq!(store.sections_to_village(section), NO_VILLAGE_LEVEL);
    assert_matches_full_recompute(&store, "越界段换成空床");
}

/// 一批卸下多根带源的列只刷新一次；结果和逐列卸下相同。
#[test]
fn a_batch_of_source_columns_refreshes_the_distance_once() {
    let build = || {
        let mut store = PoiStore::new();
        for i in 0..12 {
            let bed = BlockPos::new((i % 4) * 16 + 1, -60 + (i / 4) * 16, 1);
            store.add(bed, kind("home"));
            store.take(|_| true, |_, _| true, bed, 1);
        }
        store
    };
    let chunks: Vec<ChunkPos> = (0..3).map(|x| ChunkPos::new(x, 0)).collect();

    let mut batched = build();
    let before = batched.distance_refreshes;
    let taken = batched.take_columns(chunks.iter().copied());
    assert_eq!(batched.distance_refreshes, before + 1, "一批只刷新一次");
    assert_eq!(taken.len(), 3);
    assert_matches_full_recompute(&batched, "整批卸下");

    let mut one_by_one = build();
    let before = one_by_one.distance_refreshes;
    for &pos in &chunks {
        one_by_one.take_column(pos);
    }
    assert_eq!(one_by_one.distance_refreshes, before + 3);
    assert_eq!(batched.distance.levels(), one_by_one.distance.levels());
    assert_eq!(batched.snapshot(), one_by_one.snapshot());
}
