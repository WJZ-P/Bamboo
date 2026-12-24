//! 插件圈的区域，按格子查。主控改，各岛读同一份不会变的副本。
//!
//! 每片区域按水平方向的长边挑一层网格，格子边长不小于它，所以最多落进四格；查一个点时，用到的
//! 每一层各查一次散列表。每层的表分成许多小份，改一片区域只复制它落进的那几份，圈了几千片也能
//! 一片一片地加。
//!
//! Regions watched by plugins, looked up by position. The master edits them and islands share an
//! immutable copy.
//!
//! A region goes to the grid whose cells are at least as wide as its longer horizontal side, so it
//! falls into four cells at most; looking up a point takes one hash lookup per grid in use. The
//! table of each grid is split into small shares, and an edit copies only the shares it touches,
//! so regions can be added one by one even when there are thousands.
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, PerDim};
use mc_bamboo_plugin::abi::{self, Handle};
use std::{
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
    sync::Arc,
};

/// 一片区域。角是闭区间。 / One region with inclusive corners.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Watch {
    pub(crate) handle: Handle,
    pub(crate) plugin: usize,
    pub(crate) user: u64,
    pub(crate) flags: u32,
    pub(crate) dim: DimId,
    pub(crate) low: BlockPos,
    pub(crate) high: BlockPos,
}

impl Watch {
    /// 要不要报告进出。 / Whether crossings are reported.
    pub(crate) fn crossing(&self) -> bool {
        self.flags & (abi::WATCH_CROSSING | abi::WATCH_ASK) != 0
    }

    pub(crate) fn asks(&self) -> bool {
        self.flags & abi::WATCH_ASK != 0
    }

    pub(crate) fn contains(&self, dim: DimId, pos: BlockPos) -> bool {
        self.dim == dim && Bounds::of(self).touches(pos, pos)
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    low: BlockPos,
    high: BlockPos,
}

impl Bounds {
    fn of(watch: &Watch) -> Self {
        Self {
            low: watch.low,
            high: watch.high,
        }
    }

    fn touches(&self, low: BlockPos, high: BlockPos) -> bool {
        self.low.x <= high.x
            && low.x <= self.high.x
            && self.low.z <= high.z
            && low.z <= self.high.z
            && self.low.y <= high.y
            && low.y <= self.high.y
    }
}

/// 格子坐标散得开就行，不防构造的输入：坐标是插件给的。
/// Spreads cell coordinates; not hardened, as only plugins supply them.
#[derive(Default)]
struct Mix(u64);
impl Hasher for Mix {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(byte.into());
        }
    }
    fn write_u64(&mut self, value: u64) {
        let mixed = (self.0 ^ value).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = mixed ^ (mixed >> 29);
    }
}

type Share = HashMap<u64, Vec<(Bounds, Arc<Watch>)>, BuildHasherDefault<Mix>>;
const SHARES: usize = 64;

/// 边长 `1 << shift` 的一层。 / One grid with cells `1 << shift` wide.
#[derive(Clone)]
struct Grid {
    shift: u32,
    shares: [Option<Arc<Share>>; SHARES],
}

fn key(x: i32, z: i32) -> u64 {
    u64::from(x as u32) << 32 | u64::from(z as u32)
}

fn share(key: u64) -> usize {
    let mut mix = Mix::default();
    mix.write_u64(key);
    // 表自己用低位和最高七位，这里取中间的。 / The table uses the low and top bits; take the middle.
    (mix.0 >> 40) as usize % SHARES
}

impl Grid {
    fn cell(&self, x: i32, z: i32) -> &[(Bounds, Arc<Watch>)] {
        let key = key(x, z);
        let share = self.shares[share(key)].as_deref();
        share.and_then(|s| s.get(&key)).map_or(&[], Vec::as_slice)
    }

    fn is_empty(&self) -> bool {
        self.shares.iter().all(Option::is_none)
    }

    fn cells(&self, watch: &Watch) -> impl Iterator<Item = u64> + use<> {
        let shift = self.shift;
        let (low, high) = (watch.low, watch.high);
        (low.x >> shift..=high.x >> shift)
            .flat_map(move |x| (low.z >> shift..=high.z >> shift).map(move |z| key(x, z)))
    }
}

/// 不会变的一份。 / One immutable copy.
#[derive(Clone, Default)]
pub(crate) struct Index {
    /// 每改一次加一。 / Counts edits.
    pub(crate) version: u64,
    /// 报告进出的有几片，零就不用管玩家站在哪。
    /// How many report crossings; none means nobody's position matters.
    crossing: usize,
    grids: PerDim<Vec<Grid>>,
}

/// 至少一个区块宽，这样一个区块只落在一格里。
/// At least a chunk wide, so that a chunk lies within one cell.
const FINEST: u32 = 4;

impl Index {
    pub(crate) fn reports_crossings(&self) -> bool {
        self.crossing != 0
    }

    fn shift(watch: &Watch) -> u32 {
        let side = |low: i32, high: i32| high.abs_diff(low) + 1;
        let side = side(watch.low.x, watch.high.x).max(side(watch.low.z, watch.high.z));
        side.next_power_of_two().trailing_zeros().max(FINEST)
    }

    pub(crate) fn insert(&mut self, watch: Arc<Watch>) {
        self.version += 1;
        self.crossing += usize::from(watch.crossing());
        let shift = Self::shift(&watch);
        let grids = &mut self.grids[watch.dim];
        let at = match grids.binary_search_by_key(&shift, |grid| grid.shift) {
            Ok(at) => at,
            Err(at) => {
                let shares = [const { None }; SHARES];
                grids.insert(at, Grid { shift, shares });
                at
            }
        };
        let grid = &mut grids[at];
        for key in grid.cells(&watch) {
            let share = grid.shares[share(key)].get_or_insert_default();
            let cell = Arc::make_mut(share).entry(key).or_default();
            // 按句柄排，也就是按插件和登记的先后。 / By handle, that is by plugin and age.
            let at = cell.partition_point(|(_, other)| other.handle < watch.handle);
            cell.insert(at, (Bounds::of(&watch), watch.clone()));
        }
    }

    pub(crate) fn remove(&mut self, watch: &Watch) {
        self.version += 1;
        self.crossing -= usize::from(watch.crossing());
        let shift = Self::shift(watch);
        let grids = &mut self.grids[watch.dim];
        let Ok(at) = grids.binary_search_by_key(&shift, |grid| grid.shift) else {
            return;
        };
        let grid = &mut grids[at];
        for key in grid.cells(watch) {
            let slot = &mut grid.shares[share(key)];
            let Some(share) = slot.as_mut().map(Arc::make_mut) else {
                continue;
            };
            if let Some(cell) = share.get_mut(&key) {
                cell.retain(|(_, other)| other.handle != watch.handle);
                if cell.is_empty() {
                    share.remove(&key);
                }
            }
            if share.is_empty() {
                *slot = None;
            }
        }
        if grid.is_empty() {
            grids.remove(at);
        }
    }

    /// 这一格在哪些区域里，按句柄排。 / Regions containing this cell, by handle.
    pub(super) fn at(&self, dim: DimId, pos: BlockPos, out: &mut Vec<Arc<Watch>>) {
        out.clear();
        for grid in &self.grids[dim] {
            let cell = grid.cell(pos.x >> grid.shift, pos.z >> grid.shift);
            let inside = |bounds: &Bounds| bounds.touches(pos, pos);
            out.extend(
                cell.iter()
                    .filter(|(bounds, watch)| inside(bounds) && watch.crossing())
                    .map(|(_, watch)| watch.clone()),
            );
        }
        if out.len() > 1 {
            out.sort_unstable_by_key(|watch| watch.handle);
        }
    }

    /// `low` 到 `high` 碰不碰得到 `plugin` 的区域。 / Whether `low` to `high` touches a region of `plugin`.
    pub(super) fn touches(&self, plugin: usize, dim: DimId, low: BlockPos, high: BlockPos) -> bool {
        self.grids[dim].iter().any(|grid| {
            let (x, z) = (
                low.x >> grid.shift..=high.x >> grid.shift,
                low.z >> grid.shift..=high.z >> grid.shift,
            );
            x.into_iter().any(|x| {
                z.clone().any(|z| {
                    grid.cell(x, z)
                        .iter()
                        .any(|(bounds, watch)| watch.plugin == plugin && bounds.touches(low, high))
                })
            })
        })
    }

    /// 碰到这个区块的每片区域的插件，可能重复。 / The plugin of every region over a chunk, repeats included.
    pub(super) fn over(&self, dim: DimId, chunk: ChunkPos, mut each: impl FnMut(usize)) {
        let low = BlockPos::new(chunk.x << 4, i32::MIN, chunk.z << 4);
        let high = BlockPos::new(low.x + 15, i32::MAX, low.z + 15);
        for grid in &self.grids[dim] {
            for (bounds, watch) in grid.cell(low.x >> grid.shift, low.z >> grid.shift) {
                if bounds.touches(low, high) {
                    each(watch.plugin);
                }
            }
        }
    }

    pub(super) fn any_in(&self, dim: DimId) -> bool {
        !self.grids[dim].is_empty()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(crate) fn watch(handle: Handle, low: [i32; 3], high: [i32; 3]) -> Arc<Watch> {
        let pos = |[x, y, z]: [i32; 3]| BlockPos::new(x, y, z);
        Arc::new(Watch {
            handle,
            plugin: (handle >> 32) as usize,
            user: 0,
            flags: abi::WATCH_CROSSING,
            dim: DimId::Overworld,
            low: pos(low),
            high: pos(high),
        })
    }

    struct Random(u64);
    impl Random {
        fn below(&mut self, limit: i32) -> i32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % limit as u64) as i32
        }
    }

    #[test]
    fn lookups_agree_with_checking_every_region() {
        let mut random = Random(0x1234_5678_9abc_def1);
        let mut index = Index::default();
        let mut all: Vec<Arc<Watch>> = Vec::new();
        for step in 0..600u64 {
            if step % 5 == 4 {
                let gone = all.swap_remove(random.below(all.len() as i32) as usize);
                index.remove(&gone);
            } else {
                let size = [1, 5, 40, 900][random.below(4) as usize];
                let low = [
                    random.below(2000) - 1000,
                    random.below(300) - 64,
                    random.below(2000) - 1000,
                ];
                let high = low.map(|v| v + random.below(size));
                let handle = u64::from(random.below(3) as u32) << 32 | step;
                all.push(watch(handle, low, high));
                index.insert(all.last().unwrap().clone());
            }
            let mut found = Vec::new();
            for _ in 0..20 {
                let pos = BlockPos::new(
                    random.below(2200) - 1100,
                    random.below(320) - 64,
                    random.below(2200) - 1100,
                );
                index.at(DimId::Overworld, pos, &mut found);
                let mut expected: Vec<_> = all
                    .iter()
                    .filter(|watch| watch.contains(DimId::Overworld, pos))
                    .cloned()
                    .collect();
                expected.sort_by_key(|watch| watch.handle);
                assert_eq!(found, expected);
                let high = BlockPos::new(pos.x + 30, pos.y + 3, pos.z + 70);
                let bounds = Bounds { low: pos, high };
                for plugin in 0..3 {
                    let expected = all.iter().any(|watch| {
                        watch.plugin == plugin && bounds.touches(watch.low, watch.high)
                    });
                    let found = index.touches(plugin, DimId::Overworld, pos, high);
                    assert_eq!(found, expected);
                }
                let chunk = pos.chunk();
                let mut over = Vec::new();
                index.over(DimId::Overworld, chunk, |plugin| over.push(plugin));
                let mut expected: Vec<_> = all
                    .iter()
                    .filter(|watch| {
                        (watch.low.x >> 4..=watch.high.x >> 4).contains(&chunk.x)
                            && (watch.low.z >> 4..=watch.high.z >> 4).contains(&chunk.z)
                    })
                    .map(|watch| watch.plugin)
                    .collect();
                over.sort_unstable();
                expected.sort_unstable();
                assert_eq!(over, expected);
            }
        }
        for gone in all.drain(..) {
            index.remove(&gone);
        }
        assert!(!index.reports_crossings() && !index.any_in(DimId::Overworld));
    }

    #[test]
    fn huge_and_tiny_regions_stay_in_few_cells() {
        let edge = 30_000_000;
        let mut index = Index::default();
        index.insert(watch(1, [-edge, -2048, -edge], [edge, 2047, edge]));
        index.insert(watch(2, [edge, 0, edge], [edge, 0, edge]));
        index.insert(watch(3, [-1, 0, -1], [0, 0, 0]));
        for grid in &index.grids[DimId::Overworld] {
            for share in grid.shares.iter().flatten() {
                assert!(share.len() <= 4);
            }
        }
        let mut found = Vec::new();
        let mut at = |x, y, z| {
            index.at(DimId::Overworld, BlockPos::new(x, y, z), &mut found);
            found.iter().map(|w| w.handle).collect::<Vec<_>>()
        };
        assert_eq!(at(edge, 0, edge), [1, 2]);
        assert_eq!(at(-1, 0, 0), [1, 3]);
        assert_eq!(at(1, 0, 0), [1]);
        assert!(at(0, 2048, 0).is_empty());
    }

    #[test]
    fn older_copies_never_change() {
        let mut index = Index::default();
        index.insert(watch(1, [0; 3], [3; 3]));
        let before = Arc::new(index.clone());
        index.insert(watch(2, [0; 3], [3; 3]));
        index.remove(&watch(1, [0; 3], [3; 3]));
        let (mut old, mut new) = (Vec::new(), Vec::new());
        before.at(DimId::Overworld, BlockPos::new(1, 1, 1), &mut old);
        index.at(DimId::Overworld, BlockPos::new(1, 1, 1), &mut new);
        assert_eq!((old[0].handle, old.len()), (1, 1));
        assert_eq!((new[0].handle, new.len()), (2, 1));
        assert!(index.version > before.version);
    }
}
