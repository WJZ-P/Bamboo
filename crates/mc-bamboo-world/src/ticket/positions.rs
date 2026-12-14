//! 票表遍历顺序进入存档。零坐标单列，其他坐标按槽位倒序，同一坐标内保留加票顺序。
//! Ticket iteration is observable in saves. Zero comes first, then descending slots,
//! with insertion order preserved within each position.

use mc_bamboo_core::ChunkPos;

const ZERO: ChunkPos = ChunkPos::new(0, 0);

#[derive(Debug)]
pub(super) struct Positions<V> {
    slots: Vec<Option<(ChunkPos, V)>>,
    zero: Option<(ChunkPos, V)>,
    len: usize,
    initial: usize,
}

impl<V> Positions<V> {
    pub(super) fn active() -> Self {
        Self {
            slots: Vec::new(),
            zero: None,
            len: 0,
            initial: 8,
        }
    }

    pub(super) fn inactive() -> Self {
        Self {
            initial: 32,
            ..Self::active()
        }
    }

    fn start(pos: ChunkPos, mask: usize) -> usize {
        let packed = u64::from(pos.x as u32) | ((pos.z as u64) << 32);
        let product = packed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mixed = product ^ (product >> 32);
        ((mixed ^ (mixed >> 16)) as usize) & mask
    }

    fn find(&self, pos: ChunkPos) -> usize {
        let mask = self.slots.len() - 1;
        let mut index = Self::start(pos, mask);
        while let Some((key, _)) = &self.slots[index] {
            if *key == pos {
                break;
            }
            index = (index + 1) & mask;
        }
        index
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&ChunkPos, &V)> {
        self.zero
            .iter()
            .chain(self.slots.iter().rev().flatten())
            .map(|(pos, list)| (pos, list))
    }

    pub(super) fn get(&self, pos: &ChunkPos) -> Option<&V> {
        if *pos == ZERO {
            return self.zero.as_ref().map(|(_, v)| v);
        }
        if self.slots.is_empty() {
            return None;
        }
        self.slots[self.find(*pos)].as_ref().map(|(_, v)| v)
    }

    pub(super) fn get_mut(&mut self, pos: &ChunkPos) -> Option<&mut V> {
        if *pos == ZERO {
            return self.zero.as_mut().map(|(_, v)| v);
        }
        if self.slots.is_empty() {
            return None;
        }
        let i = self.find(*pos);
        self.slots[i].as_mut().map(|(_, v)| v)
    }

    pub(super) fn entry(&mut self, pos: ChunkPos, init: impl FnOnce() -> V) -> &mut V {
        if self.slots.is_empty() {
            self.slots.resize_with(self.initial, || None);
        }
        let index = if pos == ZERO {
            None
        } else {
            Some(self.find(pos))
        };
        let slot = match index {
            Some(i) => &mut self.slots[i],
            None => &mut self.zero,
        };
        if slot.is_none() {
            *slot = Some((pos, init()));
            self.len += 1;
        }
        // 触发扩容的那一个键也参与旧表的倒序重排。
        // The key that triggers growth participates in the reverse scan of the old table.
        if self.len > self.slots.len() * 3 / 4 {
            self.rehash(self.slots.len() * 2);
            return self.get_mut(&pos).expect("刚插入的票");
        }
        let slot = match index {
            Some(i) => &mut self.slots[i],
            None => &mut self.zero,
        };
        &mut slot.as_mut().expect("刚插入的票").1
    }

    fn rehash(&mut self, capacity: usize) {
        let old = std::mem::take(&mut self.slots);
        self.slots.resize_with(capacity, || None);
        for (pos, value) in old.into_iter().rev().flatten() {
            let i = self.find(pos);
            self.slots[i] = Some((pos, value));
        }
    }

    pub(super) fn remove(&mut self, pos: &ChunkPos) {
        if *pos == ZERO {
            if self.zero.take().is_none() {
                return;
            }
        } else {
            if self.slots.is_empty() {
                return;
            }
            let mut hole = self.find(*pos);
            if self.slots[hole].take().is_none() {
                return;
            }
            let mask = self.slots.len() - 1;
            let mut next = (hole + 1) & mask;
            while let Some((key, _)) = &self.slots[next] {
                // 只移动探测路径经过空槽的键，跨过表尾时仍按环形距离判断。
                // Shift a key only when its probe path crosses the hole, including wraparound.
                let start = Self::start(*key, mask);
                if (hole.wrapping_sub(start) & mask) < (next.wrapping_sub(start) & mask) {
                    self.slots[hole] = self.slots[next].take();
                    hole = next;
                }
                next = (next + 1) & mask;
            }
        }
        self.len -= 1;
        let n = self.slots.len();
        if n > self.initial.max(16) && self.len < n * 3 / 16 {
            self.rehash(n / 2);
        }
    }
}
