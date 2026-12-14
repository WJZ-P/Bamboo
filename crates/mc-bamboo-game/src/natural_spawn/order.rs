//! 距离相同的两张表也会有不同的碰撞位置。重放玩家源的增删，保留打乱前的桶序。
//!
//! Equal distances can have different collision histories. Replay player source changes
//! to retain the bucket order used before shuffling.

use std::collections::{HashMap, VecDeque};

use mc_bamboo_core::ChunkPos;
use mc_bamboo_world::ticket::ChunkHasherBuilder;

use crate::inbound::PlayerId;

const OUTSIDE: u8 = super::SPAWN_CHUNK_RADIUS as u8 + 1;

#[derive(Default)]
pub(crate) struct SpawnOrder {
    players: Vec<(PlayerId, ChunkPos)>,
    tracker: Option<Box<Tracker>>,
}

impl SpawnOrder {
    /// 输入按岛内玩家 ID 升序。每名玩家先撤旧源再添新源，全部交齐后一起传播。
    /// In island player ID order, remove then add for each move and propagate the batch.
    pub(super) fn sync(
        &mut self,
        players: impl Iterator<Item = (PlayerId, ChunkPos)> + Clone,
    ) -> usize {
        if self.players.iter().copied().eq(players.clone()) {
            return self.tracker.as_ref().map_or(0, |t| t.levels.len);
        }
        let tracker = self.tracker.get_or_insert_with(Box::default);
        let mut next = players.clone().peekable();
        for (id, old) in self.players.drain(..) {
            while let Some((_, pos)) = next.next_if(|&(new_id, _)| new_id < id) {
                tracker.add(pos);
            }
            let new = next.next_if(|&(new_id, _)| new_id == id);
            if new == Some((id, old)) {
                continue;
            }
            tracker.remove(old);
            if let Some((_, pos)) = new {
                tracker.add(pos);
            }
        }
        for (_, pos) in next {
            tracker.add(pos);
        }
        self.players.extend(players);
        tracker.propagate();
        tracker.levels.len
    }

    pub(super) fn reorder(&mut self, chunks: &mut Vec<ChunkPos>) {
        let Some(tracker) = self.tracker.as_mut() else {
            return;
        };
        let levels = &tracker.levels;
        // 只标记已过距离和等级筛选的槽。零键独占最后一槽，也就最先返回。
        // Mark only slots passing both filters. The reserved last slot (key zero) comes first.
        let bits = &mut tracker.selected;
        bits.clear();
        bits.resize(levels.slots.len().div_ceil(64), 0u64);
        for &pos in chunks.iter() {
            let i = levels.slot(pos);
            debug_assert_eq!(levels.slots[i].pos, pos);
            bits[i / 64] |= 1 << (i % 64);
        }
        let len = chunks.len();
        chunks.clear();
        for (word, &mask) in bits.iter().enumerate().rev() {
            let mut remaining = mask;
            while remaining != 0 {
                let bit = 63 - remaining.leading_zeros() as usize;
                chunks.push(levels.slots[word * 64 + bit].pos);
                remaining ^= 1 << bit;
            }
        }
        debug_assert_eq!(chunks.len(), len);
    }
}

#[derive(Default)]
struct Tracker {
    // 两张表只按坐标单点查，从不遍历，用便宜哈希。
    // Point lookups only, never iterated: use the cheap chunk hasher.
    sources: HashMap<ChunkPos, usize, ChunkHasherBuilder>,
    levels: Levels,
    pending: HashMap<ChunkPos, (u8, usize), ChunkHasherBuilder>,
    queues: [VecDeque<(ChunkPos, usize)>; OUTSIDE as usize],
    serial: usize,
    selected: Vec<u64>,
}

fn neighbors(pos: ChunkPos) -> impl Iterator<Item = ChunkPos> {
    (-1..=1).flat_map(move |dx| {
        (-1..=1)
            .filter(move |&dz| dx != 0 || dz != 0)
            .map(move |dz| ChunkPos::new(pos.x.wrapping_add(dx), pos.z.wrapping_add(dz)))
    })
}

impl Tracker {
    fn add(&mut self, pos: ChunkPos) {
        *self.sources.entry(pos).or_default() += 1;
        self.schedule(pos, self.levels.get(pos), 0);
    }

    fn remove(&mut self, pos: ChunkPos) {
        let Some(count) = self.sources.get_mut(&pos) else {
            return;
        };
        *count -= 1;
        if *count == 0 {
            self.sources.remove(&pos);
            self.schedule(pos, self.levels.get(pos), self.recompute(pos));
        }
    }

    fn recompute(&self, pos: ChunkPos) -> u8 {
        if self.sources.contains_key(&pos) {
            return 0;
        }
        neighbors(pos).fold(OUTSIDE, |d, p| d.min(self.levels.get(p) + 1))
    }

    // 同优先级改目标保留 FIFO 位置；换队列时用序号让旧记录失效。
    // Preserve FIFO position within a priority and invalidate stale entries on a move.
    fn schedule(&mut self, pos: ChunkPos, old: u8, target: u8) {
        if old == target {
            self.pending.remove(&pos);
            return;
        }
        let priority = old.min(target);
        if let Some((prior, _)) = self.pending.get_mut(&pos)
            && old.min(*prior) == priority
        {
            *prior = target;
            return;
        }
        self.serial = self.serial.wrapping_add(1);
        self.queues[priority as usize].push_back((pos, self.serial));
        self.pending.insert(pos, (target, self.serial));
    }

    fn propagate(&mut self) {
        while let Some((pos, serial)) = self.queues.iter_mut().find_map(VecDeque::pop_front) {
            let Some(&(target, token)) = self.pending.get(&pos) else {
                continue;
            };
            if token != serial {
                continue;
            }
            self.pending.remove(&pos);
            let old = self.levels.get(pos);
            if target < old {
                self.levels.put(pos, target);
                if target + 1 >= OUTSIDE {
                    continue;
                }
            } else {
                // 距离增大时先删槽，等新等级再次出队才写回。直接覆盖会改变桶序。
                // A rising distance removes the slot until the new level is dequeued again.
                self.levels.remove(pos);
                if target < OUTSIDE {
                    self.schedule(pos, OUTSIDE, target);
                }
            }
            for neighbor in neighbors(pos) {
                let current = self.levels.get(neighbor);
                let prior = self.pending.get(&neighbor).map_or(current, |&(d, _)| d);
                if target < old {
                    if target + 1 < prior {
                        self.schedule(neighbor, current, target + 1);
                    }
                } else if prior == old + 1 {
                    self.schedule(neighbor, current, self.recompute(neighbor));
                }
            }
        }
    }
}

// Long2ByteOpenHashMap 的线性探测、删除回填和扩缩容方向都影响遍历。
// Linear probing, gap closing and resize direction all affect iteration.
#[derive(Clone, Copy)]
struct Cell {
    pos: ChunkPos,
    level: u8,
}

const ZERO: ChunkPos = ChunkPos::new(0, 0);
const EMPTY: Cell = Cell {
    pos: ZERO,
    level: OUTSIDE,
};
const INITIAL: usize = 32;

struct Levels {
    slots: Vec<Cell>,
    len: usize,
}

impl Default for Levels {
    fn default() -> Self {
        Self {
            slots: vec![EMPTY; INITIAL + 1],
            len: 0,
        }
    }
}

fn mix(pos: ChunkPos) -> usize {
    let key = (pos.z as u64) << 32 | u64::from(pos.x as u32);
    let h = key.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let h = h ^ (h >> 32);
    (h ^ (h >> 16)) as usize
}

impl Levels {
    fn capacity(&self) -> usize {
        self.slots.len() - 1
    }

    fn slot(&self, pos: ChunkPos) -> usize {
        if pos == ZERO {
            return self.capacity();
        }
        let mask = self.capacity() - 1;
        let mut i = mix(pos) & mask;
        while self.slots[i].level != OUTSIDE && self.slots[i].pos != pos {
            i = (i + 1) & mask;
        }
        i
    }

    fn get(&self, pos: ChunkPos) -> u8 {
        self.slots[self.slot(pos)].level
    }

    fn put(&mut self, pos: ChunkPos, level: u8) {
        let i = self.slot(pos);
        self.len += usize::from(self.slots[i].level == OUTSIDE);
        self.slots[i] = Cell { pos, level };
        if self.len > self.capacity() * 3 / 4 {
            self.resize(self.capacity() * 2);
        }
    }

    fn remove(&mut self, pos: ChunkPos) {
        let mut gap = self.slot(pos);
        debug_assert_ne!(self.slots[gap].level, OUTSIDE);
        self.len -= 1;
        let n = self.capacity();
        if gap != n {
            let mask = n - 1;
            let mut i = (gap + 1) & mask;
            while self.slots[i].level != OUTSIDE {
                let home = mix(self.slots[i].pos) & mask;
                if (gap.wrapping_sub(home) & mask) < (i.wrapping_sub(home) & mask) {
                    self.slots[gap] = self.slots[i];
                    gap = i;
                }
                i = (i + 1) & mask;
            }
        }
        self.slots[gap] = EMPTY;
        if n > INITIAL && self.len < n * 3 / 16 {
            self.resize(n / 2);
        }
    }

    fn resize(&mut self, n: usize) {
        let old = std::mem::replace(&mut self.slots, vec![EMPTY; n + 1]);
        for cell in old.into_iter().rev().filter(|cell| cell.level != OUTSIDE) {
            let slot = self.slot(cell.pos);
            self.slots[slot] = cell;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_core::Vec3;

    #[test]
    fn moving_and_sharing_sources_preserves_collision_history() {
        // 官方距离追踪器前六帧的候选数和顺序摘要。首尾同一片区块，桶序不同。
        // Counts and order hashes from six distance tracker frames. Same first and
        // last set, different bucket history.
        type Frame = (&'static [(i32, i32)], usize, u64);
        let frames: &[Frame] = &[
            (&[(0, 0)], 289, 0x408d_ac26_9358_caa3),
            (&[(1, 0)], 289, 0xebaa_05f3_cf71_656a),
            (&[(1, 1)], 289, 0x7fe1_d059_00d7_3b2a),
            (&[(-1, -1)], 289, 0x5eef_25f5_8048_9e89),
            (&[(-1, -1), (3, 2)], 396, 0x5471_876b_9fa1_81b2),
            (&[(0, 0), (0, 0)], 289, 0x0a0e_2fb8_8c77_8e2b),
        ];
        let mut order = SpawnOrder::default();
        for &(centers, count, hash) in frames {
            let players = centers
                .iter()
                .enumerate()
                .map(|(id, &(x, z))| (PlayerId(id as i32), ChunkPos::new(x, z)));
            assert_eq!(order.sync(players.clone()), count);
            let mut chunks = super::super::spawning_chunk_candidates(
                players.map(|(_, p)| {
                    (
                        Vec3::new(f64::from(p.x * 16 + 8), 0.0, f64::from(p.z * 16 + 8)),
                        false,
                    )
                }),
                |p| (31 * p.x + p.z).rem_euclid(5) != 1,
            );
            order.reorder(&mut chunks);
            assert_eq!(
                chunks.iter().fold(0u64, |h, p| {
                    let key = (p.z as u64) << 32 | u64::from(p.x as u32);
                    h.wrapping_mul(31).wrapping_add(key)
                }),
                hash
            );
        }
        assert_eq!(order.sync([(PlayerId(1), ZERO)].into_iter()), 289);
        assert_eq!(order.sync(std::iter::empty()), 0);
        assert_eq!(order.tracker.unwrap().levels.capacity(), INITIAL);
    }
}
