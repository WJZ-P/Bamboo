//! Replay a closed period of block light. Only exact, ordered batches of
//! lamp transitions qualify. All other optical edits, changes to section
//! occupancy and changes to column ownership invalidate the period.
//!
//! Each period is first computed normally. We remember the original layer
//! of every section that was written and the initial state of every lamp.
//! The period can only repeat if *all* those values are back at their
//! starting point. Other sections were never written. Matching one batch
//! therefore gives the same next state by induction, including intermediate
//! dark phases. Sky light always runs independently through its normal path.

use std::{collections::HashMap, sync::Arc};

use mc_bamboo_core::BlockPos;

use super::{
    Chunks, DataLayer, LAYER_BYTES, SectionPos, engine::LightEngine, queue::Task,
    storage::LightStorage,
};

// Ignore small and one-off batches. Only a repeated large batch can start
// a recording. Bound the number of steps and the retained layer payload.
const FIRST_BATCH: usize = 256;
const MAX_BATCHES: usize = 48;
const MAX_BYTES: usize = 48 * 1024 * 1024;

#[derive(Debug, Clone, Default)]
pub(super) struct Cycle {
    phase: Phase,
    replay: Option<(Arc<Batch>, usize)>,
    #[cfg(test)]
    pub(super) hits: usize,
}

#[derive(Debug, Clone, Default)]
enum Phase {
    #[default]
    Cold,
    Waiting {
        first: Box<[Task]>,
        age: usize,
    },
    Recording(Box<Recording>),
    Ready {
        batches: Vec<Arc<Batch>>,
        next: usize,
    },
}

#[derive(Debug, Default, Clone)]
struct Recording {
    original: HashMap<SectionPos, DataLayer>,
    lamps: HashMap<BlockPos, (u32, u32)>,
    batches: Vec<Arc<Batch>>,
    bytes: usize,
    input: Vec<Task>,
    steps: usize,
}

#[derive(Debug)]
struct Batch {
    input: Box<[Task]>,
    steps: usize,
    changed: Box<[(SectionPos, DataLayer)]>,
    affected: Box<[SectionPos]>,
}

impl Cycle {
    pub(super) fn invalidate(&mut self) {
        self.phase = Phase::Cold;
    }

    /// Returns true if the checks for the block engine are already covered.
    pub(super) fn begin(&mut self, tasks: &[Task], pending: bool) -> bool {
        debug_assert!(self.replay.is_none());
        if pending
            || tasks.is_empty()
            || tasks.len() > super::TASKS_PER_BATCH
            || !tasks.iter().all(|t| matches!(t, Task::Lamp(..)))
        {
            self.invalidate();
            return false;
        }
        match &mut self.phase {
            Phase::Cold => {
                if tasks.len() >= FIRST_BATCH {
                    self.phase = Phase::Waiting {
                        first: tasks.into(),
                        age: 0,
                    };
                }
                return false;
            }
            Phase::Waiting { first, age } => {
                *age += 1;
                if first.as_ref() != tasks {
                    if *age >= MAX_BATCHES {
                        self.invalidate();
                    }
                    return false;
                }
                self.phase = Phase::Recording(Box::default());
            }
            Phase::Recording(_) => {}
            Phase::Ready { batches, next } => {
                let batch = &batches[*next];
                if batch.input.as_ref() != tasks {
                    self.invalidate();
                    return false;
                }
                self.replay = Some((Arc::clone(batch), batch.steps));
                *next = (*next + 1) % batches.len();
                #[cfg(test)]
                {
                    self.hits += 1;
                }
                return true;
            }
        }
        if let Phase::Recording(rec) = &mut self.phase {
            rec.input.extend_from_slice(tasks);
            for &task in tasks {
                let Task::Lamp(pos, old, new) = task else {
                    unreachable!()
                };
                let lamp = rec.lamps.entry(pos).or_insert((old, old));
                if lamp.1 != old {
                    self.invalidate();
                    return false;
                }
                lamp.1 = new;
            }
        }
        false
    }

    pub(super) fn propagate(
        &mut self,
        engine: &mut LightEngine,
        chunks: &Chunks<'_>,
        work: &mut usize,
        budget: usize,
    ) -> bool {
        if let Some((batch, remaining)) = &mut self.replay {
            // Preserve the original work accounting, even when start_round
            // has spent more than the remainder of this tick's budget.
            let done = (*remaining).min(budget.saturating_sub(*work));
            *work += done;
            *remaining -= done;
            if *remaining != 0 {
                return false;
            }
            engine.storage.apply_batch(&batch.changed, &batch.affected);
            self.replay = None;
            return true;
        }
        let start = *work;
        let finished = engine.run_light_updates(chunks, work, budget);
        if let Phase::Recording(rec) = &mut self.phase {
            rec.steps += *work - start;
        }
        finished
    }

    pub(super) fn finish(&mut self, before: &LightStorage, after: &LightStorage) {
        let Phase::Recording(rec) = &mut self.phase else {
            return;
        };
        let Some(closed) = rec.save(before, after) else {
            self.invalidate();
            return;
        };
        if closed {
            self.phase = Phase::Ready {
                batches: std::mem::take(&mut rec.batches),
                next: 0,
            };
        } else if rec.batches.len() >= MAX_BATCHES {
            self.invalidate();
        }
    }
}

impl Recording {
    fn save(&mut self, before: &LightStorage, after: &LightStorage) -> Option<bool> {
        let (sections, affected) = after.batch_sections();
        self.bytes += self.input.len() * size_of::<Task>()
            + sections.len() * (LAYER_BYTES + size_of::<(SectionPos, DataLayer)>())
            + affected.len() * size_of::<SectionPos>();
        if self.bytes > MAX_BYTES {
            return None;
        }
        let mut changed = Vec::with_capacity(sections.len());
        for &pos in sections {
            if let std::collections::hash_map::Entry::Vacant(entry) = self.original.entry(pos) {
                self.bytes += LAYER_BYTES + size_of::<(SectionPos, DataLayer)>();
                if self.bytes > MAX_BYTES {
                    return None;
                }
                entry.insert(before.layer_quietly(pos)?.clone());
            }
            changed.push((pos, after.layer_quietly(pos)?.clone()));
        }
        self.batches.push(Arc::new(Batch {
            input: std::mem::take(&mut self.input).into_boxed_slice(),
            steps: std::mem::take(&mut self.steps),
            changed: changed.into_boxed_slice(),
            affected: affected.iter().copied().collect(),
        }));
        Some(
            self.lamps.values().all(|(first, last)| first == last)
                && self
                    .original
                    .iter()
                    .all(|(&pos, initial)| after.layer_quietly(pos) == Some(initial)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        flat,
        light::{LevelLight, write_block},
        store::ChunkMap,
    };
    use mc_bamboo_core::{ChunkPos, LightLayer};
    use mc_bamboo_data::{block_id_of_state, blocks, light_emission};

    #[test]
    fn an_unrelated_edit_or_preexisting_work_disarms_a_period() {
        let pos = BlockPos::new(9, 64, 7);
        let task = Task::Lamp(pos, 1, 2);
        let batch = Arc::new(Batch {
            input: vec![task].into_boxed_slice(),
            steps: 123,
            changed: Box::default(),
            affected: Box::default(),
        });
        for (next, pending) in [
            (Task::CheckBlock(pos), false),
            (Task::SectionStatus(SectionPos::of(pos), true), false),
            (Task::Lamp(pos, 2, 1), false),
            (task, true),
        ] {
            let mut cycle = Cycle {
                phase: Phase::Ready {
                    batches: vec![Arc::clone(&batch)],
                    next: 0,
                },
                ..Cycle::default()
            };
            assert!(!cycle.begin(&[next], pending));
            assert!(!cycle.begin(&[task], false));
            assert!(matches!(cycle.phase, Phase::Cold));
            assert_eq!(cycle.hits, 0);
        }
    }

    #[test]
    fn lamp_cycle_preserves_every_budget_boundary_and_invalidates_on_reordering() {
        let template = flat::generate_chunk();
        let mut accelerated = LevelLight::for_template(&template, true);
        let mut plain = accelerated.clone();
        let mut edited = ChunkMap::default();
        let origin = ChunkPos::new(0, 0);
        let off = blocks::REDSTONE_LAMP;
        let on = [off - 1, off + 1]
            .into_iter()
            .find(|&id| block_id_of_state(id) == block_id_of_state(off) && light_emission(id) == 15)
            .unwrap();
        let mut positions: Vec<_> = (0..256)
            .map(|i| BlockPos::new(i % 16, -61, i / 16))
            .collect();
        let mut column = template.clone();
        for &pos in &positions {
            write_block(&mut column, pos, off);
        }
        edited.insert(origin, column);
        let mut slices = 0;
        for tick in 0..14 {
            if tick == 10 {
                assert!(accelerated.engines.cycle.hits >= 4, "must actually replay");
                positions.swap(0, 1);
            }
            let hits = accelerated.engines.cycle.hits;
            let (old, new) = if tick % 2 == 0 { (off, on) } else { (on, off) };
            for &pos in &positions {
                write_block(edited.get_mut(&origin).unwrap(), pos, new);
                for light in [&mut accelerated, &mut plain] {
                    light.check_block(pos, old, new);
                }
            }
            plain.engines.cycle.invalidate();
            let chunks = Chunks::new(&template, &edited);
            while plain.has_pending_updates() {
                let budget = [1, 97, 2219, 4001][slices % 4];
                slices += 1;
                let expected = plain.run_updates(&chunks, budget);
                assert_eq!(accelerated.run_updates(&chunks, budget), expected);
                assert_eq!(
                    accelerated.has_pending_updates(),
                    plain.has_pending_updates()
                );
                assert_eq!(accelerated.take_changes(), plain.take_changes());
                for x in -1..=1 {
                    for z in -1..=1 {
                        assert_eq!(
                            accelerated.revision(ChunkPos::new(x, z)),
                            plain.revision(ChunkPos::new(x, z))
                        );
                        for y in -5..=-3 {
                            let section = SectionPos::new(x, y, z);
                            for kind in [LightLayer::Block, LightLayer::Sky] {
                                assert_eq!(
                                    accelerated.section(kind, section),
                                    plain.section(kind, section)
                                );
                            }
                        }
                    }
                }
            }
            if tick == 10 {
                assert_eq!(accelerated.engines.cycle.hits, hits);
            }
        }
    }
}
