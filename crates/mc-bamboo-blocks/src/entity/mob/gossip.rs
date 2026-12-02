//! 村民八卦：官方 `GossipContainer` / `GossipType` / `EntityGossips`。
//!
//! 官方外层是 `HashMap<UUID, EntityGossips>`，所有插入都走 `computeIfAbsent`：新目标插在
//! 桶头，扩容在插入之前按 `size > threshold` 判断。转移八卦时按 `unpack()` 的顺序做前缀和
//! 抽签，存档也按这个顺序写，所以这里照搬了哈希表的桶序（表长 + 插入序号），不用真哈希表。
//! 同一目标里各类八卦官方放在 `Object2IntOpenHashMap<GossipType>`，枚举的哈希是身份哈希，
//! 每次 JVM 启动顺序都不同；这里固定按枚举序号。
//!
//! Villager gossip: vanilla `GossipContainer` / `GossipType` / `EntityGossips`. The outer
//! map is a `HashMap<UUID, EntityGossips>` filled only through `computeIfAbsent` (new keys go
//! to the bucket head, resizing is checked before the insert). Transfers draw over the
//! `unpack()` order and saves follow it too, so the bucket order is reproduced here (table
//! length plus insertion sequence) without a real hash map. Within one target vanilla keys an
//! `Object2IntOpenHashMap` by enum identity hash, whose order changes every JVM start; Bamboo
//! fixes it to the ordinal order.

use mc_bamboo_data::villager::GOSSIP_TYPES;
use mc_bamboo_nbt::Tag;

use crate::entity::JavaRandom;

/// `GossipType`，按官方枚举序号排列。
///
/// `GossipType`, in vanilla ordinal order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GossipType {
    MajorNegative,
    MinorNegative,
    MinorPositive,
    MajorPositive,
    Trading,
}

impl GossipType {
    /// `GossipType.values()`。
    pub const ALL: [Self; 5] = [
        Self::MajorNegative,
        Self::MinorNegative,
        Self::MinorPositive,
        Self::MajorPositive,
        Self::Trading,
    ];

    const fn index(self) -> usize {
        self as usize
    }

    fn facts(self) -> &'static mc_bamboo_data::villager::GossipType {
        &GOSSIP_TYPES[self.index()]
    }

    /// `GossipType.id`（存档里的 `Type`）。
    pub fn name(self) -> &'static str {
        self.facts().name
    }

    /// `GossipType.weight`。
    pub fn weight(self) -> i32 {
        self.facts().weight
    }

    /// `GossipType.max`。
    pub fn max(self) -> i32 {
        self.facts().max
    }

    /// `GossipType.CODEC` 的反查。
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// 一个目标的八卦（`EntityGossips`）：各类型的值，0 表示没有这一类。存档里的值是
/// `POSITIVE_INT`，内存里低于 2 的都会被删掉，0 不会是合法值。
///
/// One target's gossip (`EntityGossips`): the value per type, 0 meaning absent. Saved
/// values are `POSITIVE_INT` and anything below 2 is dropped in memory, so 0 never occurs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    uuid: [u8; 16],
    /// 插入外层哈希表的序号：同一个桶里新的在前。
    seq: u32,
    values: [i32; 5],
}

impl Target {
    fn is_empty(&self) -> bool {
        self.values.iter().all(|&value| value == 0)
    }

    /// `EntityGossips.weightedValue(t -> true)`。
    fn weighted_value(&self) -> i32 {
        GossipType::ALL
            .into_iter()
            .map(|kind| self.values[kind.index()].wrapping_mul(kind.weight()))
            .fold(0_i32, i32::wrapping_add)
    }
}

/// `GossipContainer.GossipEntry`：`unpack()` 的一项。
///
/// `GossipContainer.GossipEntry`: one item of `unpack()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GossipEntry {
    pub target: [u8; 16],
    pub kind: GossipType,
    pub value: i32,
}

impl GossipEntry {
    /// `GossipEntry.weightedValue()`。
    pub fn weighted_value(self) -> i32 {
        self.value.wrapping_mul(self.kind.weight())
    }
}

/// `GossipContainer`。
///
/// `GossipContainer`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gossips {
    targets: Vec<Target>,
    /// Java `HashMap.table.length`：0 表示还没分配。
    table_len: u32,
    next_seq: u32,
}

/// `UUID.hashCode()` 加 `HashMap.hash` 的高位扰动。
fn java_hash(uuid: &[u8; 16]) -> u32 {
    let most = u64::from_be_bytes(uuid[..8].try_into().unwrap_or([0; 8]));
    let least = u64::from_be_bytes(uuid[8..].try_into().unwrap_or([0; 8]));
    let hilo = most ^ least;
    let h = ((hilo >> 32) as u32) ^ (hilo as u32);
    h ^ (h >> 16)
}

impl Gossips {
    /// 一条八卦都没有。
    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    /// Java `HashMap` 的遍历顺序：桶号升序，同桶里插入越晚越靠前。
    fn order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.targets.len()).collect();
        if self.table_len > 0 {
            let mask = self.table_len - 1;
            order.sort_by_key(|&index| {
                let target = &self.targets[index];
                (
                    java_hash(&target.uuid) & mask,
                    std::cmp::Reverse(target.seq),
                )
            });
        }
        order
    }

    /// `HashMap.computeIfAbsent`：先按 `size > threshold` 扩容，没有就新建。
    fn compute_if_absent(&mut self, uuid: [u8; 16]) -> usize {
        let threshold = (self.table_len as usize) * 3 / 4;
        if self.table_len == 0 {
            self.table_len = 16;
        } else if self.targets.len() > threshold {
            self.table_len = self.table_len.saturating_mul(2);
        }
        if let Some(index) = self.targets.iter().position(|target| target.uuid == uuid) {
            return index;
        }
        self.targets.push(Target {
            uuid,
            seq: self.next_seq,
            values: [0; 5],
        });
        self.next_seq = self.next_seq.wrapping_add(1);
        self.targets.len() - 1
    }

    fn find(&self, uuid: &[u8; 16]) -> Option<&Target> {
        self.targets.iter().find(|target| &target.uuid == uuid)
    }

    /// `GossipContainer.unpack()`。
    pub fn unpack(&self) -> Vec<GossipEntry> {
        let mut out = Vec::new();
        for index in self.order() {
            let target = &self.targets[index];
            for kind in GossipType::ALL {
                let value = target.values[kind.index()];
                if value != 0 {
                    out.push(GossipEntry {
                        target: target.uuid,
                        kind,
                        value,
                    });
                }
            }
        }
        out
    }

    /// `GossipContainer.getReputation(uuid, t -> true)`。
    pub fn reputation(&self, uuid: &[u8; 16]) -> i32 {
        self.find(uuid).map_or(0, Target::weighted_value)
    }

    /// 某个目标某一类的值，没有是 0。
    pub fn value(&self, uuid: &[u8; 16], kind: GossipType) -> i32 {
        self.find(uuid)
            .map_or(0, |target| target.values[kind.index()])
    }

    /// `GossipContainer.add`：`mergeValuesForAddition` 再 `makeSureValueIsntTooLowOrTooHigh`，
    /// 目标空了就删。
    pub fn add(&mut self, uuid: [u8; 16], kind: GossipType, value: i32) {
        let index = self.compute_if_absent(uuid);
        let target = &mut self.targets[index];
        let old = target.values[kind.index()];
        let merged = if old == 0 {
            value
        } else {
            let sum = old.wrapping_add(value);
            if sum > kind.max() {
                kind.max().max(old)
            } else {
                sum
            }
        };
        let clamped = if merged > kind.max() {
            kind.max()
        } else {
            merged
        };
        target.values[kind.index()] = if clamped < 2 { 0 } else { clamped };
        if target.is_empty() {
            self.targets.swap_remove(index);
        }
    }

    /// `GossipContainer.decay`：每类减 `decayPerDay`，低于 2 删掉，空目标删掉。
    pub fn decay(&mut self) {
        for target in &mut self.targets {
            for kind in GossipType::ALL {
                let value = target.values[kind.index()];
                if value == 0 {
                    continue;
                }
                let next = value.wrapping_sub(kind.facts().decay_per_day);
                target.values[kind.index()] = if next < 2 { 0 } else { next };
            }
        }
        self.targets.retain(|target| !target.is_empty());
    }

    /// `GossipContainer.transferFrom(other, random, max)`：按 `|weightedValue|` 前缀和抽
    /// `max` 次，去重后逐条减 `decayPerTransfer`，不低于 2 才 `merge(max)` 进来。返回抽中的条数。
    /// 官方去重用的身份哈希集合，落地顺序不定；这里按 `unpack` 顺序落地。
    ///
    /// `GossipContainer.transferFrom(other, random, max)`: draw `max` times over the
    /// `|weightedValue|` prefix sums, deduplicate, subtract `decayPerTransfer` and merge
    /// with `max` when at least 2. Returns how many were picked. Vanilla deduplicates through
    /// an identity hash set with an unspecified order; Bamboo lands them in `unpack` order.
    pub fn transfer_from(&mut self, other: &Gossips, random: &mut JavaRandom, max: i32) -> i32 {
        let list = other.unpack();
        if list.is_empty() {
            return 0;
        }
        let mut cumulative = Vec::with_capacity(list.len());
        let mut total = 0_i32;
        for entry in &list {
            total = total.wrapping_add(entry.weighted_value().wrapping_abs());
            cumulative.push(total.wrapping_sub(1));
        }
        let mut picked = vec![false; list.len()];
        for _ in 0..max {
            let roll = random.next_int_bounded(total);
            let index = cumulative.partition_point(|&sum| sum < roll);
            if let Some(slot) = picked.get_mut(index) {
                *slot = true;
            }
        }
        let mut count = 0;
        for (entry, chosen) in list.iter().zip(picked) {
            if !chosen {
                continue;
            }
            count += 1;
            // `--break-self-test villager_life_gossip_decay` 改坏：转移衰减少 1。
            let decay = entry.kind.facts().decay_per_transfer
                - i32::from(super::villager_ai::life_tamper() == 2);
            let value = entry.value.wrapping_sub(decay);
            if value < 2 {
                continue;
            }
            let index = self.compute_if_absent(entry.target);
            let slot = &mut self.targets[index].values[entry.kind.index()];
            *slot = if *slot == 0 {
                value
            } else {
                (*slot).max(value)
            };
        }
        count
    }

    /// `GossipContainer.putAll`：按对方的遍历顺序 `computeIfAbsent`，各类值直接覆盖。
    pub fn put_all(&mut self, other: &Gossips) {
        for index in other.order() {
            let source = &other.targets[index];
            let target = self.compute_if_absent(source.uuid);
            for kind in GossipType::ALL {
                let value = source.values[kind.index()];
                if value != 0 {
                    self.targets[target].values[kind.index()] = value;
                }
            }
        }
    }

    /// `GossipContainer.copy()`：新容器 `putAll`。
    pub fn copy(&self) -> Gossips {
        let mut fresh = Gossips::default();
        fresh.put_all(self);
        fresh
    }

    /// `GossipContainer.clear()`：表长保留。
    pub fn clear(&mut self) {
        self.targets.clear();
    }

    /// `GossipContainer.CODEC` 编码：`[{Target, Type, Value}]`，按 `unpack` 顺序。
    pub fn to_tag(&self) -> Tag {
        Tag::List(
            self.unpack()
                .into_iter()
                .map(|entry| {
                    Tag::Compound(vec![
                        ("Target".to_owned(), super::nbt::uuid_tag(&entry.target)),
                        ("Type".to_owned(), Tag::String(entry.kind.name().to_owned())),
                        ("Value".to_owned(), Tag::Int(entry.value)),
                    ])
                })
                .collect(),
        )
    }

    /// `GossipContainer.CODEC` 解码：按列表顺序 `computeIfAbsent` 再 `put`（不夹值）。
    /// 坏掉的条目（目标不是 4 个 int、类型不认识、值不是正整数）跳过。
    ///
    /// `GossipContainer.CODEC` decode: `computeIfAbsent` then `put` in list order (no
    /// clamping). Broken entries (target not four ints, unknown type, non-positive value) are
    /// skipped.
    pub fn from_tag(tag: &Tag) -> Gossips {
        let mut out = Gossips::default();
        let Tag::List(items) = tag else {
            return out;
        };
        for item in items {
            let Some(uuid) = crate::archive::tag::field(item, "Target").and_then(uuid_of) else {
                continue;
            };
            let Some(kind) =
                crate::archive::tag::string_or(item, "Type").and_then(GossipType::from_name)
            else {
                continue;
            };
            let Some(value) = crate::archive::tag::field(item, "Value")
                .and_then(|value| crate::archive::tag::java_i32(value).ok())
                .filter(|&value| value > 0)
            else {
                continue;
            };
            let index = out.compute_if_absent(uuid);
            out.targets[index].values[kind.index()] = value;
        }
        out
    }

    /// 所有目标的 UUID（按遍历顺序）。
    pub fn targets(&self) -> Vec<[u8; 16]> {
        self.order()
            .into_iter()
            .map(|index| self.targets[index].uuid)
            .collect()
    }
}

/// `UUIDUtil.CODEC`：四个 int（int 数组或 int 列表），大端拼起来。
fn uuid_of(tag: &Tag) -> Option<[u8; 16]> {
    let words: Vec<i32> = match tag {
        Tag::IntArray(words) => words.clone(),
        Tag::List(items) => items
            .iter()
            .map(|item| match item {
                Tag::Int(value) => Some(*value),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?,
        _ => return None,
    };
    if words.len() != 4 {
        return None;
    }
    let mut out = [0_u8; 16];
    for (index, word) in words.iter().enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uuid(most: u64, least: u64) -> [u8; 16] {
        let mut out = [0_u8; 16];
        out[..8].copy_from_slice(&most.to_be_bytes());
        out[8..].copy_from_slice(&least.to_be_bytes());
        out
    }

    /// `computeIfAbsent` 把新键插在桶头：同桶 1、17、33、49 的遍历顺序是倒着的，
    /// 别的桶按桶号。用 JDK 25 实测的顺序。
    #[test]
    fn iteration_follows_java_hash_map_with_head_insertion() {
        let mut gossips = Gossips::default();
        for least in [1_u64, 17, 33, 2, 49] {
            gossips.add(uuid(0, least), GossipType::Trading, 5);
        }
        let order: Vec<u64> = gossips
            .targets()
            .iter()
            .map(|uuid| u64::from_be_bytes(uuid[8..].try_into().unwrap()))
            .collect();
        assert_eq!(order, vec![49, 33, 17, 1, 2]);
    }

    /// 扩容在插入之前看 `size > threshold`：16 格的表放到第 13 个，第 14 个插入时扩成 32。
    #[test]
    fn resize_happens_before_the_fourteenth_insert() {
        let mut gossips = Gossips::default();
        for index in 0..13_u64 {
            gossips.add(uuid(0, index * 7 + 3), GossipType::Trading, 5);
        }
        assert_eq!(gossips.table_len, 16);
        gossips.add(uuid(0, 200), GossipType::Trading, 5);
        assert_eq!(gossips.table_len, 32);
    }

    /// `add` 的合并：超过上限时取 `max(上限, 旧值)`；低于 2 删掉，空目标删掉。
    #[test]
    fn add_merges_clamps_and_removes() {
        let target = uuid(1, 2);
        let mut gossips = Gossips::default();
        gossips.add(target, GossipType::MinorPositive, 20);
        gossips.add(target, GossipType::MinorPositive, 20);
        assert_eq!(gossips.value(&target, GossipType::MinorPositive), 25);
        gossips.add(target, GossipType::MajorNegative, 300);
        assert_eq!(gossips.value(&target, GossipType::MajorNegative), 100);
        assert_eq!(gossips.reputation(&target), 25 - 500);
        gossips.add(target, GossipType::MinorPositive, -24);
        assert_eq!(gossips.value(&target, GossipType::MinorPositive), 0);
        gossips.add(target, GossipType::MajorNegative, -99);
        assert!(gossips.is_empty());
    }

    /// `decay` 每类按日衰减，低于 2 删掉；`MAJOR_POSITIVE` 不衰减。
    #[test]
    fn decay_drops_values_below_two() {
        let target = uuid(5, 6);
        let mut gossips = Gossips::default();
        gossips.add(target, GossipType::MinorPositive, 2);
        gossips.add(target, GossipType::MajorPositive, 20);
        gossips.add(target, GossipType::Trading, 3);
        gossips.decay();
        assert_eq!(gossips.value(&target, GossipType::MinorPositive), 0);
        assert_eq!(gossips.value(&target, GossipType::MajorPositive), 20);
        assert_eq!(gossips.value(&target, GossipType::Trading), 0);
    }

    /// 存档往返：编码按遍历顺序；解码按列表顺序 `computeIfAbsent`，同桶的顺序会倒过来，
    /// 村民读档再 `putAll` 一次又倒回去。(3,4) 和 (0,7) 的哈希都是 7，在同一个桶。
    #[test]
    fn codec_round_trips() {
        let mut gossips = Gossips::default();
        gossips.add(uuid(3, 4), GossipType::MajorPositive, 5);
        gossips.add(uuid(0, 7), GossipType::MinorNegative, 40);
        let tag = gossips.to_tag();
        let decoded = Gossips::from_tag(&tag);
        let mut reversed = gossips.unpack();
        reversed.reverse();
        assert_eq!(decoded.unpack(), reversed);
        let mut loaded = Gossips::default();
        loaded.put_all(&decoded);
        assert_eq!(loaded.unpack(), gossips.unpack());
    }

    /// 转移：列表非空时恒抽 `max` 次；减去转移衰减后低于 2 的不进来。
    #[test]
    fn transfer_draws_max_times_and_decays() {
        let mut source = Gossips::default();
        source.add(uuid(0, 1), GossipType::MajorNegative, 50);
        source.add(uuid(0, 2), GossipType::Trading, 21);
        let mut random = JavaRandom::new(42);
        let mut probe = random;
        let mut sink = Gossips::default();
        let picked = sink.transfer_from(&source, &mut random, 10);
        for _ in 0..10 {
            let _ = probe.next_int_bounded(250 + 21);
        }
        assert_eq!(random.state(), probe.state());
        assert!(picked >= 1);
        assert_eq!(sink.value(&uuid(0, 1), GossipType::MajorNegative), 40);
        // 交易 21 - 20 = 1 < 2，不进来。
        assert_eq!(sink.value(&uuid(0, 2), GossipType::Trading), 0);
    }
}
