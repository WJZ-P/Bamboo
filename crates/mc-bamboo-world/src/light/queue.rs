//! 光照的任务队列，官方 `ThreadedLevelLightEngine` 的 `lightTasks`。
//!
//! 改方块只是把任务记下来。任务攒够 1000 个，或者到了两个 tick 之间，就排成一轮；算一轮时先执行它的任务，
//! 再把光照传播到稳定，算完才换上新的光照。官方在光照线程上一轮轮地算，主线程从不等它。
//! 这里在世界线程上算，每 tick 只做有限的工作量，一轮也可以停在半路，剩下的留到下一 tick：
//! 一次改很多方块时光照晚几 tick 才出来，tick 却不会被拖住。
//!
//! 一轮读到的方块是它排好那一刻的样子，和光照线程一直跟得上时一样，所以晚算不改变结果。
//! 前面还有没算完的轮次时改方块，先给这个区块留一份改之前的样子，算到哪一轮就把那一轮排好之前的改动补进去。
//!
//! 以后要搬到单独的光照线程上，形状不用变：世界线程按顺序发出任务、方块改动和排轮次这三种消息，
//! 光照线程用自己的区块副本补上改动再算，算完把变过的段发回来，世界线程抄进给别人读的那一份。

use std::{collections::VecDeque, mem};

use mc_bamboo_core::{BlockPos, ChunkPos};

use super::{Chunks, SectionPos, TASKS_PER_BATCH, write_block};
use crate::chunk::Chunk;

/// 一个光照任务。两种任务都不读方块。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Task {
    /// `checkBlock`：这一格的光照性质变了。
    CheckBlock(BlockPos),
    /// Same check, carrying the exact lamp transition in this round.
    Lamp(BlockPos, u32, u32),
    /// `updateSectionStatus`：这个区块段变空了（`true`），或者从空的变得有方块了。
    SectionStatus(SectionPos, bool),
}

impl Task {
    /// 这个任务说的是哪个区块。
    fn chunk(self) -> ChunkPos {
        match self {
            Self::CheckBlock(pos) | Self::Lamp(pos, ..) => pos.chunk(),
            Self::SectionStatus(section, _) => ChunkPos::new(section.x, section.z),
        }
    }
}

/// 排好的一轮，官方 `runUpdate` 一次拿走的任务。
#[derive(Debug, Clone, Default)]
struct Round {
    /// 攒这一轮的时候改的方块。只在前面还有排着的轮次时才记，算这一轮之前补进副本。
    blocks: Vec<(BlockPos, u32)>,
    tasks: Vec<Task>,
}

/// 排着还没算的光照任务。
#[derive(Debug, Clone, Default)]
pub(super) struct TaskQueue {
    /// 排好了还没开始算的轮次，先排的在前。
    rounds: VecDeque<Round>,
    /// 有一轮开始算了还没算完。
    running: bool,
    /// 正在攒的下一轮。
    forming: Round,
    /// 前面还有没算完的轮次时改过的区块，内容是正在算的那一轮排好那一刻的样子。光照追上以后清空。
    past: crate::store::ChunkMap<Chunk>,
}

impl TaskQueue {
    /// `addTask`：攒够一批就排成一轮。
    pub(super) fn push(&mut self, task: Task) {
        self.forming.tasks.push(task);
        if self.forming.tasks.len() >= TASKS_PER_BATCH {
            self.close_round();
        }
    }

    /// `pos` 要换成 `state` 了，`chunk` 是它所在的区块改之前的样子。
    ///
    /// 没算完的轮次不能看到这次改动：先留一份这个区块，改动记在正在攒的那一轮上，算到那一轮时再补进去。
    pub(super) fn block_changing(&mut self, chunk: &Chunk, pos: BlockPos, state: u32) {
        if !self.running && self.rounds.is_empty() {
            return;
        }
        self.past
            .entry(pos.chunk())
            .or_insert_with(|| chunk.clone());
        self.forming.blocks.push((pos, state));
    }

    /// [`Self::block_changing`] 的成段写法，`chunk` 是改之前的样子。
    /// [`Self::block_changing`] for many cells; `chunk` is its state before them.
    pub(super) fn section_changing(
        &mut self,
        chunk: &Chunk,
        pos: ChunkPos,
        changes: impl Iterator<Item = (BlockPos, u32)>,
    ) {
        if !self.running && self.rounds.is_empty() {
            return;
        }
        self.past.entry(pos).or_insert_with(|| chunk.clone());
        self.forming.blocks.extend(changes);
    }

    /// 一起变的格子排在同一轮里，满了也等它们全进来才收。
    /// Queue cells that changed together in one round, closing it only once all are in.
    pub(super) fn push_together(&mut self, tasks: impl Iterator<Item = Task>) {
        self.forming.tasks.extend(tasks);
        if self.forming.tasks.len() >= TASKS_PER_BATCH {
            self.close_round();
        }
    }

    /// `tryScheduleUpdate`：到了两个 tick 之间，剩下的任务排成一轮。
    ///
    /// 官方没有任务时还看 `hasLightWork`。这里的任务要到算的时候才执行，一轮算完引擎里不会剩下工作，
    /// 所以只看任务。
    pub(super) fn schedule(&mut self) {
        if !self.forming.tasks.is_empty() {
            self.close_round();
        }
    }

    fn close_round(&mut self) {
        self.rounds.push_back(mem::take(&mut self.forming));
    }

    /// 排好了还没开始算的轮数。
    ///
    /// How many scheduled rounds have not started yet.
    pub(super) fn waiting_rounds(&self) -> usize {
        self.rounds.len()
    }

    /// Whether the edit history needed to reconstruct the waiting rounds has
    /// outgrown its budget. A long stream of non-light-changing writes can
    /// fill it without adding a single light task.
    pub(super) fn history_is_full(&self) -> bool {
        const MAX_EDITS: usize = 4 * 1024 * 1024 / size_of::<(BlockPos, u32)>();
        self.forming.blocks.len()
            + self
                .rounds
                .iter()
                .map(|round| round.blocks.len())
                .sum::<usize>()
            > MAX_EDITS
    }

    /// 还有没算完的任务：算到一半的、排好的和正在攒的都算。
    pub(super) fn has_work(&self) -> bool {
        self.running || !self.rounds.is_empty() || !self.forming.tasks.is_empty()
    }

    /// 开始算排好的下一轮：先把它排好之前的方块改动补进副本，返回它的任务。没有排好的轮次时返回 `None`。
    pub(super) fn start_round(&mut self) -> Option<Vec<Task>> {
        let round = self.rounds.pop_front()?;
        for (pos, state) in round.blocks {
            let chunk = self
                .past
                .get_mut(&pos.chunk())
                .expect("记下改动之前先留了这个区块");
            write_block(chunk, pos, state);
        }
        self.running = true;
        Some(round.tasks)
    }

    /// 正在算的这一轮该读的世界。
    pub(super) fn view<'a: 'b, 'b>(&'b self, chunks: &Chunks<'a>) -> Chunks<'b> {
        chunks.with_past(&self.past)
    }

    /// 有一轮开始算了还没算完。这时队列不能拆合。
    pub(super) fn is_running(&self) -> bool {
        self.running
    }

    /// 岛拆分：说到 `chunks` 里的区块的任务、方块改动和留着的区块副本搬进一份新队列。
    /// 每一轮各自按区块分，轮次的先后和每一轮里任务的先后都不变；一边没有东西的轮次
    /// 不留。只在没有算到一半的轮次时调用。
    ///
    /// 两个岛的区块不相邻，一个任务只碰它自己的区块和紧邻的区块，所以分开以后各算
    /// 各的，结果和没分时相同。
    ///
    /// Island split: tasks, block changes and kept chunk copies about chunks
    /// in `chunks` move to a new queue. Each round is split by chunk; the
    /// order of rounds and of tasks within a round is kept, and a round with
    /// nothing on one side is dropped there. Only while no round is running.
    /// The islands' chunks are not adjacent and a task touches only its own
    /// chunk and its neighbours, so each side computes the same light alone.
    pub(super) fn split_off(&mut self, chunks: &std::collections::BTreeSet<ChunkPos>) -> Self {
        debug_assert!(!self.running, "有算到一半的轮次时不能拆光照队列");
        let split = |round: &mut Round| -> Round {
            let (moved_tasks, kept_tasks) = mem::take(&mut round.tasks)
                .into_iter()
                .partition(|task| chunks.contains(&task.chunk()));
            round.tasks = kept_tasks;
            let (moved_blocks, kept_blocks) = mem::take(&mut round.blocks)
                .into_iter()
                .partition(|(pos, _)| chunks.contains(&pos.chunk()));
            round.blocks = kept_blocks;
            Round {
                blocks: moved_blocks,
                tasks: moved_tasks,
            }
        };
        let empty = |round: &Round| round.tasks.is_empty() && round.blocks.is_empty();
        let mut out = Self::default();
        for mut round in mem::take(&mut self.rounds) {
            let moved = split(&mut round);
            if !empty(&moved) {
                out.rounds.push_back(moved);
            }
            if !empty(&round) {
                self.rounds.push_back(round);
            }
        }
        out.forming = split(&mut self.forming);
        for &pos in chunks {
            if let Some(chunk) = self.past.remove(&pos) {
                out.past.insert(pos, chunk);
            }
        }
        out
    }

    /// 岛合并：[`Self::split_off`] 的逆操作。排好的轮次按先后一一对上（第 k 轮并第 k
    /// 轮，多出来的接在后面），正在攒的一轮并在一起。两边都没有算到一半的轮次。
    ///
    /// Island merge, the inverse of [`Self::split_off`]: queued rounds pair up
    /// in order (round k with round k, extra ones appended) and the forming
    /// rounds join. Neither side has a round running.
    pub(super) fn absorb(&mut self, other: Self) {
        debug_assert!(
            !self.running && !other.running,
            "有算到一半的轮次时不能并光照队列"
        );
        let Self {
            rounds,
            running: _,
            forming,
            past,
        } = other;
        for (index, mut round) in rounds.into_iter().enumerate() {
            match self.rounds.get_mut(index) {
                Some(mine) => {
                    mine.tasks.append(&mut round.tasks);
                    mine.blocks.append(&mut round.blocks);
                }
                None => self.rounds.push_back(round),
            }
        }
        let Round {
            mut blocks,
            mut tasks,
        } = forming;
        self.forming.tasks.append(&mut tasks);
        self.forming.blocks.append(&mut blocks);
        self.past.extend(past);
    }

    /// 正在算的这一轮算完了。
    pub(super) fn finish_round(&mut self) {
        self.running = false;
        if self.rounds.is_empty() {
            // 追上了：之后排的轮次在排好时就读世界本身，留着的副本和改动都用不上了。
            self.past.clear();
            self.forming.blocks.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::blocks;

    use super::*;
    use crate::flat;

    const POS: BlockPos = BlockPos::new(3, -60, 3);

    fn check(index: i32) -> Task {
        Task::CheckBlock(BlockPos::new(index, -60, 0))
    }

    #[test]
    fn edit_history_alone_can_fill_up() {
        let mut queue = TaskQueue::default();
        queue.push(check(0));
        queue.schedule();
        queue.start_round().unwrap();
        assert!(!queue.history_is_full());
        // Non-light-changing edits do not produce new light tasks.
        queue.forming.blocks.resize(262_145, (POS, blocks::STONE));
        assert!(queue.history_is_full());
        queue.finish_round();
        assert!(!queue.history_is_full());
        assert!(!queue.has_work());
    }

    #[test]
    fn tasks_form_a_round_every_thousand_and_the_rest_waits_for_the_schedule() {
        let mut queue = TaskQueue::default();
        for index in 0..2500 {
            queue.push(check(index));
        }
        assert_eq!(queue.rounds.len(), 2);
        assert_eq!(queue.forming.tasks.len(), 500);

        queue.schedule();
        let mut sizes = Vec::new();
        while let Some(tasks) = queue.start_round() {
            sizes.push(tasks.len());
            queue.finish_round();
        }
        assert_eq!(sizes, [1000, 1000, 500]);
        assert!(!queue.has_work());
    }

    #[test]
    fn changes_are_kept_only_while_a_round_is_not_finished() {
        let template = flat::generate_chunk();
        let mut queue = TaskQueue::default();
        queue.block_changing(&template, POS, blocks::STONE);
        assert!(queue.past.is_empty());
        assert!(queue.forming.blocks.is_empty());

        queue.push(check(0));
        queue.schedule();
        queue.start_round();
        // 开始算了还没算完，照样要留。
        queue.block_changing(&template, POS, blocks::STONE);
        assert!(queue.past.contains_key(&POS.chunk()));
        assert_eq!(queue.forming.blocks, [(POS, blocks::STONE)]);
        assert!(queue.has_work());
    }

    #[test]
    fn a_late_round_reads_the_blocks_from_when_it_was_formed() {
        let template = flat::generate_chunk();
        let mut queue = TaskQueue::default();
        queue.push(check(0));
        queue.schedule();
        queue.block_changing(&template, POS, blocks::STONE);
        queue.push(check(1));
        queue.schedule();

        let mut edited = crate::store::ChunkMap::default();
        edited.insert(POS.chunk(), {
            let mut chunk = template.clone();
            write_block(&mut chunk, POS, blocks::STONE);
            chunk
        });
        let mut seen = Vec::new();
        while queue.start_round().is_some() {
            seen.push(queue.view(&Chunks::new(&template, &edited)).state(POS));
            queue.finish_round();
        }
        assert_eq!(seen, [blocks::AIR, blocks::STONE]);
        // 追上以后副本没了，之后直接读世界。
        assert!(queue.past.is_empty());
        assert!(queue.forming.blocks.is_empty());
    }
}
