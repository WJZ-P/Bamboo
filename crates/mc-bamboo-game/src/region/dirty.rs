//! 「上次保存之后改过没有」的标记，对应官方 `ChunkAccess.unsaved`。
//!
//! 官方 `ChunkMap.saveChunkIfNeeded` 只看 `isUnsaved()`；`markUnsaved` 在
//! `LevelChunk.setBlockState`、`setLightCorrect`、方块实体 `setChanged` 等写路径
//! 置位，`ChunkMap.save` 用 `tryMarkSaved()` 清掉。Bamboo 照这个分工：
//!
//! - 下层（方块、光照）由 `ChunkStore` 版本号对比，不用脏集合。
//! - 上层（容器、物品组件、命令方块、讲台、方块实体、计划刻、红石记忆、实体）
//!   在可变访问入口调 `Dirty::mark` 把区块放进集合。宁多勿少，多存一次没有错。
//! - 每刻只碰这个集合，开销和集合大小有关，和已加载区块数无关。
//! - 实体单独一个集合：官方实体不在区块里（`entities/` 是独立的文件，实体动了
//!   不会让 `LevelChunk` 变脏），只在自动保存、卸载和 `/save-all` 时由
//!   `PersistentEntitySectionManager.autoSave` / `saveAll` / `processChunkUnload`
//!   写出。这里同样只在自动保存那一刻开一轮、按匀速把这一轮的区块只编实体那一份；
//!   区块整柱存盘（卸载、方块变了）照旧三份一起写。
//! - 随机刻带来的自然生长（海带、藤蔓、作物、草、树叶）也单独一个集合：玩家附近的水下
//!   每 10 秒就有上千个区块长一格，跟着匀速保存就要一直整柱重写。它们等自动保存那一刻
//!   再并进待存集合；卸载、`/save-all`、备份和关服照样写。崩溃最多丢几分钟的生长。
//!
//! `verify_clean` 是 `cfg(test)` 的校验器：判定「没改过」时用快照编码和上次保存的字节
//! 复核，证明改动标记没有漏。还没有测试用 `note_bytes` 喂上次的字节，所以它现在不起作用。
//!
//! Vanilla-style per-chunk dirty marks. Only the dirty set is scanned each tick;
//! never the whole loaded-chunk table. Growth from random ticks is kept apart and waits
//! for the autosave tick, an unload or a full save. `verify_clean` is a test-only verifier that
//! re-encodes clean chunks and compares them with the last saved bytes; no test feeds
//! it through `note_bytes` yet, so it checks nothing today.

use std::collections::BTreeSet;

use mc_bamboo_core::ChunkPos;

/// 一轮实体存盘里每刻至少编几个区块的实体（和整柱匀速保存同一个数）。
/// At least this many chunks' entities per tick in an entity-save round
/// (the same number as the paced whole-chunk saves).
const ENTITY_SAVES_PER_TICK: usize = 20;
/// 一轮实体存盘最多拖几刻：区块多时每刻多编一些，保证一分钟内编完。
/// The longest an entity-save round may take: with many chunks each tick
/// encodes more, so a round finishes within a minute.
const ENTITY_ROUND_TICKS: usize = 1200;

/// 这一次存盘对实体那一份怎么做。
///
/// What this save pass does about entity files.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum EntitySaves {
    /// 不碰（`save-off`、只判脏不存的时候）。
    /// Leave them alone (save-off, or a pass that only judges).
    #[default]
    None,
    /// 匀速：编这一轮里的一小批；`start_round` 为真时先把攒下的实体改动开成新的一轮
    /// （官方 6000 刻自动保存的那一刻）。
    /// Paced: encode a small batch of the current round; `start_round` first
    /// turns the accumulated entity changes into a new round (the vanilla
    /// 6000-tick autosave).
    Paced { start_round: bool },
    /// 全部：攒下的和这一轮剩下的一次编完（`/save-all`）。
    /// Everything: all accumulated changes and the rest of the round (`/save-all`).
    All,
}

/// 按区块记「改过、还没写成功」的集合。
#[derive(Debug, Default)]
pub(crate) struct Dirty {
    pending: BTreeSet<ChunkPos>,
    /// 最近一次记进 [`Self::pending`] 的区块，还在集合里。漏斗搬一件要记十几次，
    /// 几乎都是同一个区块。
    ///
    /// The chunk most recently marked in [`Self::pending`], still in the set. One hopper
    /// transfer marks a dozen times, nearly always the same chunk.
    last_mark: Option<ChunkPos>,
    /// 实体改过（进出、tick 过、生成、移除）的区块，等下一轮实体存盘。
    /// Chunks whose entities changed (moved in or out, ticked, spawned,
    /// removed), waiting for the next entity-save round.
    entities: BTreeSet<ChunkPos>,
    /// 最近一次记进 [`Self::entities`] 的区块，还在集合里。实体按 uid 逐个取出放回，
    /// 相邻的多半在同一个区块，同一个区块连着记时不用再查一次有序集合。
    ///
    /// The chunk most recently marked in [`Self::entities`], still in the set.
    /// Entities are taken and put back one by one in uid order and neighbours
    /// mostly share a chunk, so marking the same chunk again skips the set.
    last_entity_mark: Option<ChunkPos>,
    /// 正在进行的这一轮实体存盘还没编到的区块。
    /// Chunks of the running entity-save round not encoded yet.
    entity_round: BTreeSet<ChunkPos>,
    /// 这一轮每刻编几个：开轮时按轮的大小定，整轮不变。
    /// Chunks per tick for this round, fixed when the round opens.
    entity_round_pace: usize,
    /// 只有自然生长、还没存的区块，等自动保存那一刻（[`Self::take_entity_saves`]）。
    /// Chunks with nothing but unsaved growth, waiting for the autosave tick.
    growth: BTreeSet<ChunkPos>,
    /// 正在跑随机刻：[`Self::mark`] 记进 [`Self::growth`]。
    /// Random ticks are running: [`Self::mark`] records into [`Self::growth`].
    growing: bool,
    /// 上次算光照之后长过的区块，和别的来源改过的区块，用来判断光照为什么变
    /// （[`Self::only_growth_near`]）。拆合时不跟着走，认不出来的光照变化按平常的改动存。
    ///
    /// Chunks that grew and chunks changed by anything else since the last light pass, to tell
    /// why light changed ([`Self::only_growth_near`]). Not carried across splits: light changes of
    /// unknown cause are saved like any other change.
    grown: BTreeSet<ChunkPos>,
    edited: BTreeSet<ChunkPos>,
    /// 测试模式下，上次写出的区块 NBT；复核「没改过」的判断有没有漏标脏。
    #[cfg(test)]
    last_bytes: std::collections::BTreeMap<ChunkPos, mc_bamboo_nbt::Tag>,
}

impl Dirty {
    /// 岛拆分：`chunks` 的待存标记搬进一份新的。
    ///
    /// Island split: move the pending marks of `chunks`.
    pub(crate) fn split_off(&mut self, chunks: &BTreeSet<ChunkPos>) -> Self {
        // 要搬的区块比待存标记少时逐个取，否则扫一遍；结果相同。
        // Take one by one when fewer chunks move than are marked, else scan.
        let moved = if chunks.len() < self.pending.len() {
            chunks
                .iter()
                .filter(|pos| self.pending.remove(pos))
                .copied()
                .collect()
        } else {
            let pending = std::mem::take(&mut self.pending);
            let (moved, kept) = pending.into_iter().partition(|pos| chunks.contains(pos));
            self.pending = kept;
            moved
        };
        #[cfg(test)]
        let last_bytes = {
            let all = std::mem::take(&mut self.last_bytes);
            let (moved, kept) = all.into_iter().partition(|(pos, _)| chunks.contains(pos));
            self.last_bytes = kept;
            moved
        };
        self.last_mark = None;
        let split = |set: &mut BTreeSet<ChunkPos>| {
            let (moved, kept) = std::mem::take(set)
                .into_iter()
                .partition(|pos| chunks.contains(pos));
            *set = kept;
            moved
        };
        let entities = split(&mut self.entities);
        self.last_entity_mark = None;
        let entity_round = split(&mut self.entity_round);
        let growth = split(&mut self.growth);
        Self {
            pending: moved,
            last_mark: None,
            entities,
            last_entity_mark: None,
            entity_round,
            entity_round_pace: self.entity_round_pace,
            growth,
            growing: false,
            grown: BTreeSet::new(),
            edited: BTreeSet::new(),
            #[cfg(test)]
            last_bytes,
        }
    }

    /// 岛合并：两份标记并起来。
    ///
    /// Island merge: union of both.
    pub(crate) fn absorb(&mut self, other: Self) {
        self.pending.extend(other.pending);
        self.entities.extend(other.entities);
        self.entity_round.extend(other.entity_round);
        self.growth.extend(other.growth);
        self.entity_round_pace = self.entity_round_pace.max(other.entity_round_pace);
        #[cfg(test)]
        self.last_bytes.extend(other.last_bytes);
    }

    /// 待存的区块，测试核对拆合用。
    #[cfg(test)]
    pub(crate) fn pending(&self) -> &BTreeSet<ChunkPos> {
        &self.pending
    }

    pub(crate) fn mark(&mut self, pos: ChunkPos) {
        if self.growing {
            self.growth.insert(pos);
            self.grown.insert(pos);
        } else if self.last_mark != Some(pos) {
            self.pending.insert(pos);
            self.last_mark = Some(pos);
        }
    }

    /// 这一刻有上层内容改动的区块。
    pub(crate) fn pending_contains(&self, pos: ChunkPos) -> bool {
        self.pending.contains(&pos)
    }

    pub(crate) fn take(&mut self) -> BTreeSet<ChunkPos> {
        self.last_mark = None;
        let taken = std::mem::take(&mut self.pending);
        if !self.grown.is_empty() {
            self.edited.extend(&taken);
        }
        taken
    }

    /// 随机刻开始和结束：中间的标记都算自然生长。
    /// Random ticks begin and end: marks in between are growth.
    pub(crate) fn set_growing(&mut self, growing: bool) {
        self.growing = growing;
    }

    /// 光照变了的这个区块，附近是不是只有自然生长（藤蔓结了发光的浆果）。光照在下一刻开头
    /// 才算，所以看的是上次算光照之后的改动，算完叫 [`Self::light_done`]。
    ///
    /// Whether only growth (glowing berries on a vine) lies around this chunk whose light
    /// changed. Light runs at the start of the next tick, hence the look at everything since
    /// the last pass; [`Self::light_done`] ends it.
    pub(crate) fn only_growth_near(&self, pos: ChunkPos) -> bool {
        let near = |set: &BTreeSet<ChunkPos>| {
            !set.is_empty()
                && (-1..=1).any(|dx| {
                    (-1..=1).any(|dz| set.contains(&ChunkPos::new(pos.x + dx, pos.z + dz)))
                })
        };
        near(&self.grown) && !near(&self.edited) && !near(&self.pending)
    }

    /// 光照变了，等自动保存那一刻再存。 / Light changed; saved at the autosave tick.
    pub(crate) fn mark_growth(&mut self, pos: ChunkPos) {
        self.growth.insert(pos);
    }

    pub(crate) fn light_done(&mut self) {
        self.grown.clear();
        self.edited.clear();
    }

    /// 攒下的自然生长都并进待存集合：全量存盘和自动保存那一刻。
    /// Turn all accumulated growth into pending changes, for a full save and the autosave tick.
    pub(crate) fn release_growth(&mut self) {
        self.pending.append(&mut self.growth);
    }

    /// 测试用：只有自然生长、还没存的区块。
    #[cfg(test)]
    pub(crate) fn growth(&self) -> &BTreeSet<ChunkPos> {
        &self.growth
    }

    /// 记「这个区块的实体变了」：实体那一份等下一轮实体存盘，不让区块整柱变脏。
    /// Note that a chunk's entities changed: its entity file waits for the
    /// next entity-save round and the chunk itself does not become dirty.
    pub(crate) fn mark_entities(&mut self, pos: ChunkPos) {
        if self.last_entity_mark != Some(pos) {
            self.entities.insert(pos);
            self.last_entity_mark = Some(pos);
        }
    }

    /// 测试用：实体改过、等下一轮的区块。
    #[cfg(test)]
    pub(crate) fn entity_marks(&self) -> &BTreeSet<ChunkPos> {
        &self.entities
    }

    /// 测试用：这一轮还没编到的区块。
    #[cfg(test)]
    pub(crate) fn entity_round(&self) -> &BTreeSet<ChunkPos> {
        &self.entity_round
    }

    /// 区块卸载：它的实体标记、自然生长和这一轮里的位置都不要了（卸载整柱写盘）。返回它
    /// 是不是还欠一次实体存盘。
    /// The chunk unloads: drop its entity mark, growth and round entry (the unload
    /// writes the whole chunk). Returns whether it still owed an entity save.
    pub(crate) fn forget_unloaded(&mut self, pos: ChunkPos) -> bool {
        self.growth.remove(&pos);
        let marked = self.entities.remove(&pos);
        self.last_entity_mark = None;
        self.entity_round.remove(&pos) || marked
    }

    /// 这个区块刚整柱编过（实体那一份也在里面）：长出来的已经存下，这一轮不用再单编它的
    /// 实体。攒着的实体改动标记留着：整柱快照和下一次实体改动之间的先后由标记兜底。
    ///
    /// The chunk was just encoded whole, entities included: its growth is saved and this round
    /// need not encode its entities again. The accumulated mark stays: it
    /// covers changes after the whole-chunk snapshot.
    pub(crate) fn encoded_whole(&mut self, pos: ChunkPos) {
        self.growth.remove(&pos);
        self.entity_round.remove(&pos);
    }

    /// 按 `saves` 取出这一次要单编实体的区块（升序）。可能含已经卸载的区块，调用方跳过。
    ///
    /// The chunks whose entity files this pass encodes on their own, in
    /// ascending order. May include unloaded chunks; the caller skips them.
    pub(crate) fn take_entity_saves(&mut self, saves: EntitySaves) -> Vec<ChunkPos> {
        let budget = match saves {
            EntitySaves::None => return Vec::new(),
            EntitySaves::Paced { start_round } => {
                if start_round {
                    self.release_growth();
                    self.entity_round.append(&mut self.entities);
                    self.last_entity_mark = None;
                    self.entity_round_pace = ENTITY_SAVES_PER_TICK
                        .max(self.entity_round.len().div_ceil(ENTITY_ROUND_TICKS));
                }
                self.entity_round_pace.max(ENTITY_SAVES_PER_TICK)
            }
            EntitySaves::All => {
                self.entity_round.append(&mut self.entities);
                self.last_entity_mark = None;
                usize::MAX
            }
        };
        if budget >= self.entity_round.len() {
            return std::mem::take(&mut self.entity_round).into_iter().collect();
        }
        let mut out = Vec::with_capacity(budget);
        while out.len() < budget {
            let Some(pos) = self.entity_round.pop_first() else {
                break;
            };
            out.push(pos);
        }
        out
    }

    /// 测试用：记下这次写出的 NBT，供 `verify_clean` 比较。
    #[cfg(test)]
    #[allow(dead_code, reason = "端到端 / 差分测试用快照字节复核改动标记")]
    pub(crate) fn note_bytes(&mut self, pos: ChunkPos, chunk: mc_bamboo_nbt::Tag) {
        self.last_bytes.insert(pos, chunk);
    }

    /// 测试模式：判定「没改过」的区块必须真的和上次写出的字节相同。
    /// 计划刻的 `t` 是相对延迟，每刻都变，比较时抹掉它。
    #[cfg(test)]
    pub(crate) fn verify_clean(&self, region: &crate::region::Region, pos: ChunkPos) {
        use mc_bamboo_nbt::Tag;

        if self.pending.contains(&pos) || self.growth.contains(&pos) {
            return;
        }
        let Some(before) = self.last_bytes.get(&pos) else {
            return;
        };
        let region_column = region.chunks.column_clone(pos);
        let Some(column) = region_column else {
            return;
        };
        let after = mc_bamboo_storage::chunk_nbt::encode(
            &column,
            &mc_bamboo_storage::chunk_nbt::ChunkEncodeExtra {
                chunk_pos: pos,
                ..Default::default()
            },
        )
        .expect("测试里的快照必须能编码");
        let normalize = |tag: &Tag| {
            let Tag::Compound(entries) = tag else {
                return tag.clone();
            };
            Tag::Compound(
                entries
                    .iter()
                    .map(|(key, value)| {
                        if (key == "block_ticks" || key == "fluid_ticks")
                            && let Tag::List(list) = value
                        {
                            let list = list
                                .iter()
                                .map(|item| {
                                    let Tag::Compound(fields) = item else {
                                        return item.clone();
                                    };
                                    Tag::Compound(
                                        fields
                                            .iter()
                                            .map(|(field, value)| {
                                                if field == "t" {
                                                    (field.clone(), Tag::Int(0))
                                                } else {
                                                    (field.clone(), value.clone())
                                                }
                                            })
                                            .collect(),
                                    )
                                })
                                .collect();
                            (key.clone(), Tag::List(list))
                        } else {
                            (key.clone(), value.clone())
                        }
                    })
                    .collect(),
            )
        };
        assert_eq!(
            normalize(&after),
            normalize(before),
            "区块 ({}, {}) 被判成没改过，但只读快照变了（漏标脏）",
            pos.x,
            pos.z
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(x: i32) -> ChunkPos {
        ChunkPos::new(x, 0)
    }

    /// 实体改动和区块改动分开记：实体标记不进整柱存盘的集合；只有自动保存那一刻开轮，
    /// 轮里按升序匀速取，`All` 一次取完。
    ///
    /// Entity and chunk changes are kept apart: entity marks never reach the
    /// whole-chunk set; a round opens only on the autosave tick, is taken in
    /// ascending order at a pace, and `All` takes everything at once.
    #[test]
    fn entity_marks_wait_for_a_round_and_are_paced() {
        let mut dirty = Dirty::default();
        for x in (0..50).rev() {
            dirty.mark_entities(chunk(x));
        }
        assert!(dirty.take().is_empty(), "实体标记不让区块整柱变脏");
        assert!(
            dirty
                .take_entity_saves(EntitySaves::Paced { start_round: false })
                .is_empty(),
            "没开轮时匀速保存不碰实体"
        );
        assert!(dirty.take_entity_saves(EntitySaves::None).is_empty());
        let first = dirty.take_entity_saves(EntitySaves::Paced { start_round: true });
        assert_eq!(
            first,
            (0..20).map(chunk).collect::<Vec<_>>(),
            "每刻 20 个、升序"
        );
        assert!(
            dirty.entity_marks().is_empty(),
            "开轮把攒下的标记都搬进这一轮"
        );
        // 轮里还剩 30 个；这时新的改动记进下一轮，不插进这一轮。
        dirty.mark_entities(chunk(100));
        dirty.encoded_whole(chunk(25));
        let second = dirty.take_entity_saves(EntitySaves::Paced { start_round: false });
        assert_eq!(
            second,
            (20..41).filter(|&x| x != 25).map(chunk).collect::<Vec<_>>()
        );
        let third = dirty.take_entity_saves(EntitySaves::Paced { start_round: false });
        assert_eq!(third, (41..50).map(chunk).collect::<Vec<_>>());
        assert!(
            dirty
                .take_entity_saves(EntitySaves::Paced { start_round: false })
                .is_empty()
        );
        assert_eq!(dirty.entity_marks().len(), 1);
        // `/save-all`：攒下的和这一轮剩下的一次取完。
        dirty.mark_entities(chunk(7));
        assert_eq!(
            dirty.take_entity_saves(EntitySaves::All),
            vec![chunk(7), chunk(100)]
        );
        assert!(dirty.entity_marks().is_empty() && dirty.entity_round().is_empty());
    }

    /// 区块很多时每刻多取一些，一轮在 `ENTITY_ROUND_TICKS` 刻内编完。
    /// With many chunks each tick takes more, so a round ends within `ENTITY_ROUND_TICKS`.
    #[test]
    fn a_large_entity_round_finishes_within_its_window() {
        let mut dirty = Dirty::default();
        let total = ENTITY_ROUND_TICKS * 50 + 7;
        for x in 0..total as i32 {
            dirty.mark_entities(chunk(x));
        }
        let mut ticks = 0;
        let mut taken = 0;
        let mut start_round = true;
        loop {
            let batch = dirty.take_entity_saves(EntitySaves::Paced { start_round });
            start_round = false;
            if batch.is_empty() {
                break;
            }
            taken += batch.len();
            ticks += 1;
        }
        assert_eq!(taken, total);
        assert!(ticks <= ENTITY_ROUND_TICKS, "{ticks} 刻");
    }

    /// 随机刻期间的标记单独攒着：每刻的存盘看不到，自动保存那一刻和全量存盘才并进待存；
    /// 整柱编过、卸载了就不欠了；岛拆合跟着区块走。
    ///
    /// Marks made during random ticks are kept apart from the paced saves until the autosave
    /// tick or a full save, settled by a whole encode or an unload, and carried across splits.
    #[test]
    fn growth_waits_for_a_round_and_follows_its_chunk() {
        let mut dirty = Dirty::default();
        let grow = |dirty: &mut Dirty, chunks: &[i32]| {
            dirty.set_growing(true);
            chunks.iter().for_each(|&x| dirty.mark(chunk(x)));
            dirty.set_growing(false);
        };
        grow(&mut dirty, &[1, 2, 3, 4]);
        dirty.mark(chunk(4));
        assert_eq!(dirty.take(), [chunk(4)].into(), "别的来源照旧");
        dirty.take_entity_saves(EntitySaves::Paced { start_round: false });
        assert!(dirty.take().is_empty());
        dirty.encoded_whole(chunk(4));
        dirty.forget_unloaded(chunk(3));

        let other = dirty.split_off(&[chunk(2)].into());
        assert_eq!(*other.growth(), [chunk(2)].into());
        assert_eq!(*dirty.growth(), [chunk(1)].into());
        dirty.absorb(other);

        dirty.take_entity_saves(EntitySaves::Paced { start_round: true });
        assert_eq!(dirty.take(), [chunk(1), chunk(2)].into(), "自动保存那一刻");
        assert!(dirty.growth().is_empty());
        grow(&mut dirty, &[5]);
        dirty.release_growth();
        assert_eq!(dirty.take(), [chunk(5)].into(), "全量存盘");
    }

    /// 岛拆合时实体标记和进行中的轮都跟着区块走。
    /// Island split / merge carries entity marks and the running round with the chunks.
    #[test]
    fn entity_marks_and_rounds_follow_split_and_merge() {
        let mut dirty = Dirty::default();
        for x in 0..4 {
            dirty.mark_entities(chunk(x));
        }
        let _ = dirty.take_entity_saves(EntitySaves::Paced { start_round: true });
        assert!(dirty.entity_round().is_empty());
        for x in 0..4 {
            dirty.mark_entities(chunk(x));
        }
        dirty.entity_round.extend([chunk(10), chunk(11)]);
        let moved: BTreeSet<ChunkPos> = [chunk(1), chunk(11)].into_iter().collect();
        let other = dirty.split_off(&moved);
        assert_eq!(other.entities, [chunk(1)].into_iter().collect());
        assert_eq!(other.entity_round, [chunk(11)].into_iter().collect());
        assert!(!dirty.entities.contains(&chunk(1)));
        assert!(!dirty.entity_round.contains(&chunk(11)));
        dirty.absorb(other);
        assert_eq!(dirty.entities.len(), 4);
        assert_eq!(dirty.entity_round.len(), 2);
    }

    /// 区块离开实体标记集合（卸载、并进本轮、拆岛）以后，同一个区块再记一次照样记上。
    ///
    /// Once a chunk leaves the entity marks (unload, joining the round, an
    /// island split), marking the same chunk again marks it.
    #[test]
    fn marking_a_chunk_again_after_it_left_the_marks_marks_it() {
        let mut dirty = Dirty::default();
        dirty.mark_entities(chunk(3));
        assert!(dirty.forget_unloaded(chunk(3)));
        dirty.mark_entities(chunk(3));
        assert!(dirty.entity_marks().contains(&chunk(3)), "卸载");
        assert_eq!(dirty.take_entity_saves(EntitySaves::All), [chunk(3)]);
        dirty.mark_entities(chunk(3));
        assert!(dirty.entity_marks().contains(&chunk(3)), "全部存盘");
        let _ = dirty.take_entity_saves(EntitySaves::Paced { start_round: true });
        dirty.mark_entities(chunk(3));
        assert!(dirty.entity_marks().contains(&chunk(3)), "新一轮");
        let moved = dirty.split_off(&[chunk(3)].into_iter().collect());
        assert!(moved.entity_marks().contains(&chunk(3)));
        dirty.mark_entities(chunk(3));
        assert!(dirty.entity_marks().contains(&chunk(3)), "拆岛");
    }
}
