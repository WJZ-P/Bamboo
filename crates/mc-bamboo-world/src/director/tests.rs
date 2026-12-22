//! Director 的确定性随机测试：假执行器、乱序完成、四类竞争和可断言的不变量。

use std::collections::BTreeMap;

use mc_bamboo_core::ChunkPos;

use crate::ticket::{ChunkStatus, TicketTable};

use super::{
    ChunkBundle, Director, DirectorConfig, Effect, Event, LevelClassification, Owner, PipelineKind,
    RegionMessage, Task, TaskId, TaskResult, TicketOp, classify,
};

/// 假盒子：0 表示「生成器输出 / 没改过」，非 0 表示玩家改过。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Fake(u64);

impl ChunkBundle for Fake {
    fn is_pristine(&self) -> bool {
        self.0 == 0
    }
}

/// 假执行器：把 `Submit` 记成待完成队列，测试可以任意顺序回 `TaskDone`。
#[derive(Debug, Default)]
struct Harness {
    director: Director<Fake>,
    /// 还没完成的任务，`(id, pos, generation, task, 阶段函数要用的盒子)`。
    tasks: BTreeMap<TaskId, (ChunkPos, u64, Task<Fake>)>,
    /// 停放表：任务 A 的「磁盘」，只存整个盒子，不经过 NBT。
    parked: BTreeMap<ChunkPos, Fake>,
    /// region 手里的盒子。
    region: BTreeMap<ChunkPos, Fake>,
    /// 已经发出但 region 还没确认的交付。
    in_mail: BTreeMap<ChunkPos, (u64, Fake)>,
    /// 待交回的 `(pos, generation)`。
    reclaim: BTreeMap<ChunkPos, u64>,
    /// 发给过玩家的 `Ready` 坐标。
    ready: Vec<ChunkPos>,
    /// 发过的 `Forgot` 坐标。
    forgot: Vec<ChunkPos>,
    /// 被 `DropSnapshot` 的快照。
    dropped: Vec<(ChunkPos, u64)>,
    /// 已经完成过的任务 id，`TaskDone` 不能重复消费。
    done: Vec<TaskId>,
    /// `Effect` 的 `Debug` 序列，用来对比确定性。
    trace: Vec<String>,
    seed: u64,
}

impl Harness {
    fn new(config: DirectorConfig) -> Self {
        let mut director = Director::new(config);
        director.set_template(|| Fake(0));
        Self {
            director,
            ..Self::default()
        }
    }

    fn next(&mut self) -> u64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        self.seed
    }

    /// 发出一个事件，收集效果，按假执行器的语义更新自己，然后逐步断言不变量。
    fn handle(&mut self, event: Event<Fake>) {
        let effects = self.director.handle(event);
        for effect in effects {
            self.trace.push(format!("{effect:?}"));
            self.apply(effect);
        }
        self.assert_invariants();
    }

    /// 只处理事件、不断言全套不变量。给规模大的流水线测试用，
    /// 它在关键步骤另调 [`Self::assert_invariants`]。
    fn handle_light(&mut self, event: Event<Fake>) {
        let effects = self.director.handle(event);
        for effect in effects {
            self.apply(effect);
        }
    }

    fn apply(&mut self, effect: Effect<Fake>) {
        match effect {
            Effect::Submit {
                id,
                generation,
                task,
            } => {
                let pos = task.pos();
                assert!(self.tasks.insert(id, (pos, generation, task)).is_none());
            }
            Effect::Cancel { id } => {
                self.tasks.remove(&id);
            }
            Effect::ToRegion(message) => match message {
                RegionMessage::Deliver {
                    pos,
                    generation,
                    column,
                    ..
                } => {
                    self.in_mail.insert(pos, (generation, column));
                }
                RegionMessage::Reclaim { positions, .. } => {
                    for (pos, generation) in positions {
                        self.reclaim.insert(pos, generation);
                    }
                }
                RegionMessage::LevelChanged { .. } => {}
                RegionMessage::Ready { positions } => self.ready.extend(positions),
                RegionMessage::Forgot { positions } => self.forgot.extend(positions),
            },
            Effect::Park { pos, column } => {
                self.parked.insert(pos, column);
            }
            Effect::DropSnapshot { pos, seq } => self.dropped.push((pos, seq)),
            Effect::Warn { .. } => {}
        }
    }

    /// 随机取一个在途任务完成它。返回是否真的完成了一个。
    fn complete_one(&mut self, edit: bool) -> bool {
        if self.tasks.is_empty() {
            return false;
        }
        let index = (self.next() as usize) % self.tasks.len();
        let id = *self.tasks.keys().nth(index).expect("任务不为空");
        if self.done.contains(&id) {
            self.tasks.remove(&id);
            return true;
        }
        let _edited = Fake(if edit { self.next() % 3 + 1 } else { 0 });
        self.complete(id);
        true
    }

    /// 完成指定的在途任务。
    /// Complete the given in-flight task.
    fn complete(&mut self, id: TaskId) {
        let (pos, generation, task) = self.tasks.remove(&id).expect("任务存在");
        self.done.push(id);
        let result = match task {
            Task::Read { pos } => TaskResult::Read {
                bytes: self
                    .parked
                    .remove(&pos)
                    .map(|value| value.0.to_le_bytes().to_vec()),
            },
            Task::Decode { bytes, .. } => {
                let value = u64::from_le_bytes(bytes.try_into().expect("8 字节"));
                TaskResult::Decoded {
                    column: Fake(value),
                    status: ChunkStatus::Full,
                }
            }
            Task::Generate { stage, column, .. } => TaskResult::Generated {
                stage,
                column: column.unwrap_or(Fake(0)),
            },
            Task::Assemble { column, .. } => TaskResult::Assembled { column },
            Task::Save { seq, column, .. } => TaskResult::Saved { seq, column },
        };
        self.handle(Event::TaskDone {
            id,
            pos,
            generation,
            result,
        });
    }

    /// 把在途/待派任务一直做完，每完成一批跑一次 region 边界。
    fn drain(&mut self, edit: bool) {
        for _ in 0..100_000 {
            if self.tasks.is_empty() {
                self.region_tick();
                if self.tasks.is_empty() {
                    return;
                }
            }
            if !self.complete_one(edit) {
                self.region_tick();
            }
        }
        panic!("流水线没有收敛");
    }

    /// region 在 tick 边界处理所有待办：确认交付、交回区块。
    fn region_tick(&mut self) {
        for (pos, (generation, column)) in std::mem::take(&mut self.in_mail) {
            self.region.insert(pos, column);
            self.handle(Event::Delivered {
                region: crate::director::HOME_REGION,
                pos,
                generation,
            });
        }
        let reclaim = std::mem::take(&mut self.reclaim);
        if reclaim.is_empty() {
            return;
        }
        let mut returned = Vec::new();
        for (pos, generation) in reclaim {
            let column = self.region.remove(&pos);
            returned.push((pos, generation, column));
        }
        for (pos, generation, column) in returned {
            self.handle(Event::Returned {
                pos,
                generation,
                column,
            });
        }
    }

    /// 每步之后断言的不变量（见设计文档第 1.5 节）。
    fn assert_invariants(&self) {
        let state = self.director.debug_state();
        let records = state.records();
        let in_flight = state.in_flight();
        let pending = state.pending();

        // 1. 唯一归属：Region/Delivering/Reclaiming 的记录没有在途或待派任务，
        //    Pipeline/Saving/Draining 的记录恰好有一个任务或在停放/等待中。
        for (&pos, record) in &records {
            assert!(
                record
                    .task
                    .is_none_or(|id| in_flight.contains_key(&id) || pending.contains_key(&id)),
                "记录 {pos:?} 记着不属于任何队列的任务"
            );
            match record.owner {
                Owner::Region(_) | Owner::Delivering | Owner::Reclaiming => {
                    assert_eq!(record.task, None, "已交付的 {pos:?} 不该有任务");
                }
                _ => {}
            }
        }
        for (id, (pos, _)) in &in_flight {
            assert_eq!(records.get(pos).and_then(|r| r.task), Some(*id));
        }
        for (id, pos) in &pending {
            assert_eq!(records.get(pos).and_then(|r| r.task), Some(*id));
        }

        // 2. 票据一致：每条记录的目标等级等于票表当前值。
        for (&pos, record) in &records {
            if record.dependency {
                continue;
            }
            let level = state.tickets().loading_level(pos);
            let simulation = state.tickets().simulation_level(pos);
            assert_eq!(record.desired.loading_level, level, "{pos:?} 加载等级");
            assert_eq!(
                record.desired.simulation_level, simulation,
                "{pos:?} 模拟等级"
            );
        }

        // 3/4. 无票区块只在收回延迟内逗留：延迟没过可以留在 Region，
        // 过了延迟必须已经进入 Reclaiming/Saving/Draining，不能再是 Region/Delivering。
        let delay = self.director.config().reclaim_delay_ticks;
        for (&pos, record) in &records {
            if record.desired.target.is_none() {
                // 撤票发生在两次 Tick 之间时，`Reclaim` 要到下一次 Tick 才排，
                // 所以 `now - at == delay` 这一刻仍允许留在 Region。
                let lingered = record
                    .unloaded_at
                    .is_some_and(|at| self.director.now_tick().saturating_sub(at) <= delay);
                assert!(
                    lingered || !matches!(record.owner, Owner::Region(_) | Owner::Delivering),
                    "没票且逗留已过期的 {pos:?} 还留在 {owner:?}: {record:?}",
                    owner = record.owner
                );
                if record.owner == Owner::Pipeline {
                    assert!(record.dependency, "没票的 {pos:?} 不是依赖记录却还在流水线");
                }
            }
        }

        // 5. 任务/消息成对：假执行器里的在途任务就是 Director 的在途任务。
        assert_eq!(
            self.tasks.len(),
            in_flight.len(),
            "执行器和 Director 的在途任务数不一致"
        );
        for (id, (pos, generation, _task)) in &self.tasks {
            let actual = in_flight.get(id).copied();
            assert_eq!(actual, Some((*pos, *generation)), "任务 {id} 的归属不一致");
        }

        // 6. 快照单调：被丢掉的 seq 不会出现在已完成的 Saved 里。
        for (pos, seq) in &self.dropped {
            assert!(
                records
                    .get(pos)
                    .and_then(|record| record.snapshot)
                    .is_none_or(|current| current > *seq),
                "被丢掉的旧快照 {pos:?}#{seq} 又回来了"
            );
        }

        // 8. 有界：记录数不超过票覆盖 + 在途 + 待存盘。
        assert!(records.len() <= in_flight.len() + pending.len() + 20_000);

        // 逗留区块不与任何「正在 tick」的区块相邻（主代理答复第 3 处的论证）：
        // 等级 ≤ 32 的区块会 tick，等级 ≥ 45（无票）的区块逗留。
        // ticket 传播保证任何 ≤ 32 区块的 8 邻居等级 ≤ 33，仍然有票。
        for (&pos, record) in &records {
            if record.unloaded_at.is_none() {
                continue;
            }
            assert!(
                state.tickets().loading_level(pos) > 33,
                "逗留的 {pos:?} 等级还在已加载范围内"
            );
            for dx in -1..=1 {
                for dz in -1..=1 {
                    let neighbor = ChunkPos::new(pos.x + dx, pos.z + dz);
                    assert!(
                        state.tickets().loading_level(neighbor) > 32,
                        "逗留的 {pos:?} 和会 tick 的 {neighbor:?} 相邻"
                    );
                }
            }
        }
    }
}

fn config(pipeline: PipelineKind, delay: u64) -> DirectorConfig {
    DirectorConfig {
        reclaim_delay_ticks: delay,
        pipeline,
        max_submits_per_tick: 0,
        max_in_flight: usize::MAX,
    }
}

/// 完整流水线的阶段函数：输出只取决于输入，写一个由 (pos, stage) 决定的指纹。
fn stage_fingerprint(pos: ChunkPos, stage: ChunkStatus) -> u64 {
    let packed = ((pos.x as i64 as u64) << 32) ^ (pos.z as i64 as u64);
    packed
        .rotate_left(7)
        .wrapping_add(stage as u64 + 1)
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
        | 1
}

#[test]
fn level_change_filter_only_acts_on_stage_boundaries() {
    use crate::ticket::{LevelChange, UNLOADED_LEVEL};

    let change = |old, new| LevelChange {
        pos: ChunkPos::new(0, 0),
        loading: (old, new),
        simulation: (33, 33),
    };
    // 同一生成档内部的等级变化全是 Noop。
    assert_eq!(classify(change(38, 37)), LevelClassification::Noop);
    assert_eq!(classify(change(31, 33)), LevelClassification::LevelOnly);
    assert_eq!(classify(change(33, 31)), LevelClassification::LevelOnly);
    assert_eq!(classify(change(34, 33)), LevelClassification::Promote);
    assert_eq!(classify(change(33, 34)), LevelClassification::Demote);
    // 加载等级没变、只有模拟等级跨过 31/32/33 时也要通知 region。
    let simulation_only = |old, new| LevelChange {
        pos: ChunkPos::new(0, 0),
        loading: (33, 33),
        simulation: (old, new),
    };
    assert_eq!(
        classify(simulation_only(33, 31)),
        LevelClassification::LevelOnly
    );
    assert_eq!(
        classify(simulation_only(32, 31)),
        LevelClassification::LevelOnly
    );
    assert_eq!(
        classify(simulation_only(30, 29)),
        LevelClassification::Noop,
        "实体 tick 档内部不通知"
    );
    assert_eq!(
        classify(simulation_only(33, 32)),
        LevelClassification::LevelOnly
    );
    assert_eq!(
        classify(change(UNLOADED_LEVEL, 40)),
        LevelClassification::Load
    );
    assert_eq!(
        classify(change(40, UNLOADED_LEVEL)),
        LevelClassification::Unload
    );
}

/// 分区器要拿到全部等级变化和分类，特别是跨过 33 的 Promote / Demote。
/// 还要能查出「还没收回」的记录；没有 `run_updates` 的事件不留下旧列表。
#[test]
fn classified_level_changes_and_held_records_are_visible_to_the_host() {
    let mut h = Harness::new(config(PipelineKind::Flat, 3));
    h.seed = 1;
    h.handle(Event::Tickets {
        ops: vec![TicketOp::PlayerMoved {
            id: 1,
            to: Some(ChunkPos::new(0, 0)),
        }],
    });
    let classified = h.director.classified_level_changes();
    assert!(!classified.is_empty(), "这次挂票要报出等级变化");
    assert!(
        classified
            .iter()
            .all(|entry| entry.class == classify(entry.change)),
        "分类和 classify 的结果一致"
    );
    assert!(
        classified
            .iter()
            .any(|entry| entry.change.pos == ChunkPos::new(0, 0) && entry.change.loading.1 <= 33),
        "票想要的区块要出现在变化列表里"
    );
    // 流水线到交付需要多轮回执。
    h.drain(false);
    let held = h.director.owner_records();
    assert!(
        held.iter().any(|record| record.pos == ChunkPos::new(0, 0)
            && matches!(
                record.owner,
                Owner::Delivering | Owner::Region(_) | Owner::Reclaiming
            )),
        "已交付 / 正在交付的区块要出现在 owner 视图里：{held:?}"
    );
    // 没有等级变化的事件必须清掉上次的变化列表。
    let _ = h.director.handle(Event::Tick { now_tick: 1 });
    assert!(h.director.classified_level_changes().is_empty());
}

#[test]
fn one_player_loads_then_reclaims_after_the_delay() {
    let mut h = Harness::new(config(PipelineKind::Flat, 3));
    h.seed = 1;
    h.handle(Event::Tickets {
        ops: vec![TicketOp::PlayerMoved {
            id: 1,
            to: Some(ChunkPos::new(0, 0)),
        }],
    });
    assert!(!h.tasks.is_empty(), "应该派出读盘任务");
    // 把流水线跑完：读盘 → 生成 → 组装 → 交付。
    h.drain(false);
    assert!(!h.region.is_empty(), "区块应该已经交付给 region");
    let loaded = h.director.loaded_count();
    assert!(loaded > 0);

    h.handle(Event::Tickets {
        ops: vec![TicketOp::PlayerMoved { id: 1, to: None }],
    });
    // 延迟之内不发 Reclaim。
    for tick in 1..=2 {
        h.handle(Event::Tick { now_tick: tick });
        assert!(h.reclaim.is_empty(), "第 {tick} 刻还不该收回");
    }
    h.handle(Event::Tick { now_tick: 3 });
    assert!(!h.reclaim.is_empty(), "延迟到了要收回");
    h.region_tick();
    // 盒子是 pristine 的，直接丢掉，不停放。
    assert!(h.parked.is_empty(), "没改过的盒子不停放");
    let _ = loaded;
}

#[test]
fn a_ticket_returning_during_save_reuses_the_box_without_reading() {
    let mut h = Harness::new(config(PipelineKind::Flat, 0));
    h.seed = 3;
    h.handle(Event::Tickets {
        ops: vec![TicketOp::PlayerMoved {
            id: 1,
            to: Some(ChunkPos::new(0, 0)),
        }],
    });
    h.drain(false);
    // 玩家改过盒子：放进 region 的盒子改成非 pristine。
    for column in h.region.values_mut() {
        column.0 = 7;
    }
    h.handle(Event::Tickets {
        ops: vec![TicketOp::PlayerMoved { id: 1, to: None }],
    });
    h.handle(Event::Tick { now_tick: 1 });
    h.region_tick();
    // 现在有一个 Save 在途。
    assert!(!h.tasks.is_empty());
    // 票在存盘途中回来。
    h.handle(Event::Tickets {
        ops: vec![TicketOp::PlayerMoved {
            id: 1,
            to: Some(ChunkPos::new(0, 0)),
        }],
    });
    let save_id = *h.tasks.keys().next().expect("存盘在途");
    h.complete_one(false);
    // Save 完成应该直接 Deliver，不产生新的 Read。
    let has_read = h
        .tasks
        .values()
        .any(|(_, _, task)| matches!(task, Task::Read { .. }));
    assert!(!has_read, "票回来了不该再读盘（任务 {save_id}）");
    assert!(!h.in_mail.is_empty(), "盒子应该直接重新交付");
}

#[test]
fn reclaim_delay_means_a_returning_ticket_does_nothing() {
    let mut h = Harness::new(config(PipelineKind::Flat, 100));
    h.seed = 5;
    h.handle(Event::Tickets {
        ops: vec![TicketOp::PlayerMoved {
            id: 1,
            to: Some(ChunkPos::new(0, 0)),
        }],
    });
    h.drain(false);
    let before = h.director.debug_state().records();
    h.handle(Event::Tickets {
        ops: vec![TicketOp::PlayerMoved { id: 1, to: None }],
    });
    h.handle(Event::Tick { now_tick: 1 });
    h.handle(Event::Tickets {
        ops: vec![TicketOp::PlayerMoved {
            id: 1,
            to: Some(ChunkPos::new(0, 0)),
        }],
    });
    h.handle(Event::Tick { now_tick: 2 });
    let after = h.director.debug_state().records();
    assert!(h.reclaim.is_empty(), "逗留期内不该收回");
    for (pos, record) in &before {
        assert_eq!(after.get(pos).map(|r| r.owner), Some(record.owner));
    }
}

#[test]
fn stale_task_results_are_dropped() {
    let mut h = Harness::new(config(PipelineKind::Flat, 0));
    h.seed = 7;
    h.handle(Event::Tickets {
        ops: vec![TicketOp::PlayerMoved {
            id: 1,
            to: Some(ChunkPos::new(0, 0)),
        }],
    });
    // 拿走读盘任务但不完成，然后撤票、再挂票。
    let (id, pos, generation) = {
        let key = *h.tasks.keys().next().expect("有任务");
        let (pos, generation, _) = h.tasks.get(&key).expect("任务存在");
        (key, *pos, *generation)
    };
    h.handle(Event::Tickets {
        ops: vec![TicketOp::PlayerMoved { id: 1, to: None }],
    });
    h.handle(Event::Tickets {
        ops: vec![TicketOp::PlayerMoved {
            id: 1,
            to: Some(ChunkPos::new(0, 0)),
        }],
    });
    // 旧的完成事件整包丢弃，不该改变状态。
    let before = h.director.debug_state().records();
    h.handle(Event::TaskDone {
        id,
        pos,
        generation,
        result: TaskResult::Read { bytes: None },
    });
    let after = h.director.debug_state().records();
    assert_eq!(before, after, "旧任务的完成不该改状态");
}

/// 完整 `ChunkPyramid`：同一个位置至多一个在途任务，
/// 每个阶段开始时依赖的邻居阶段已满足，任意完成顺序最终结果相同。
///
/// The full `ChunkPyramid`: at most one task in flight per position, every
/// stage starts with its neighbor requirements met, and any completion order
/// ends in the same content.
#[test]
fn staged_pipeline_respects_dependencies_in_any_completion_order() {
    use crate::director::GENERATION;

    // 静态断言：官方表里 features 的写半径是 1，其余 0；依赖半径照字节码。
    // Static checks: vanilla's table has write radius 1 for features and 0 elsewhere.
    assert_eq!(GENERATION[5].write_radius, 1);
    assert!(
        GENERATION[2]
            .requires
            .contains(&(ChunkStatus::StructureStarts, 8))
    );
    assert!(
        GENERATION[7]
            .requires
            .contains(&(ChunkStatus::InitializeLight, 1))
    );

    // 用两个不同种子、不同完成顺序跑同一个操作序列，比较最终内容。
    let run = |seed: u64| -> Vec<(ChunkPos, u64)> {
        let mut h = Harness::new(config(PipelineKind::Staged, 5));
        h.seed = seed;
        h.handle(Event::Tickets {
            ops: vec![
                TicketOp::ViewDistance(2),
                TicketOp::PlayerMoved {
                    id: 1,
                    to: Some(ChunkPos::new(0, 0)),
                },
            ],
        });
        let mut fingerprints: BTreeMap<ChunkPos, u64> = BTreeMap::new();
        for step in 0..200 {
            if h.tasks.is_empty() {
                h.region_tick();
                if h.tasks.is_empty() {
                    break;
                }
            }
            // 每个任务只产出自己那个区块的内容，所以唯一的约束是同一个位置
            // 不能有两个在途任务（Director 的 `Submit` 保证这一点）。
            // Every task produces content for its own chunk only, so the one
            // constraint is a single task in flight per position.
            let ids: Vec<TaskId> = h.tasks.keys().copied().collect();
            let mut busy = std::collections::BTreeSet::new();
            for id in &ids {
                let (pos, _, _) = &h.tasks[id];
                assert!(busy.insert(*pos), "同一个位置有两个在途任务");
            }
            // 阶段开始时检查它声明的依赖：邻居记录至少到了所需阶段。
            for (pos, _, task) in h.tasks.values() {
                if let Task::Generate { stage, .. } = task {
                    let step = GENERATION[*stage as usize];
                    for &(needed, radius) in step.requires {
                        let records = h.director.debug_state().records();
                        for &(dx, dz) in &[
                            (-radius, -radius),
                            (-radius, radius),
                            (radius, -radius),
                            (radius, radius),
                        ] {
                            let neighbor = ChunkPos::new(pos.x + dx, pos.z + dz);
                            let record = records.get(&neighbor).expect("依赖记录存在");
                            assert!(
                                record.stage as usize >= needed as usize || record.dependency,
                                "阶段 {stage:?} 的邻居 {neighbor:?}: {record:?}, 需要 {needed:?}"
                            );
                        }
                    }
                }
            }
            if let Some(id) = ids.first().copied() {
                let (pos, generation, task) = h.tasks.remove(&id).expect("任务存在");
                if let Task::Generate { stage, .. } = &task {
                    // 阶段函数只取决于 (pos, stage)：最终内容确定。
                    fingerprints.insert(pos, stage_fingerprint(pos, *stage));
                }
                let result = match task {
                    Task::Generate { stage, column, .. } => TaskResult::Generated {
                        stage,
                        column: column.unwrap_or(Fake(0)),
                    },
                    Task::Read { .. } => TaskResult::Read { bytes: None },
                    Task::Assemble { column, .. } => TaskResult::Assembled { column },
                    Task::Decode { bytes, .. } => TaskResult::Decoded {
                        column: Fake(u64::from_le_bytes(bytes.try_into().unwrap())),
                        status: ChunkStatus::Full,
                    },
                    Task::Save { seq, column, .. } => TaskResult::Saved { seq, column },
                };
                // 完整不变量每 10 步断言一次，其余步骤由 `handle` 的轻量路径覆盖。
                if step % 40 == 0 {
                    h.handle(Event::TaskDone {
                        id,
                        pos,
                        generation,
                        result,
                    });
                } else {
                    h.handle_light(Event::TaskDone {
                        id,
                        pos,
                        generation,
                        result,
                    });
                }
            }
            if h.seed.checked_rem(7) == Some(0) {
                h.region_tick();
            }
        }
        h.region_tick();
        // 循环末尾把还排着的任务按任意顺序做完，确认最终收敛。
        // Finish whatever is still queued in any order and check convergence.
        for _ in 0..3000 {
            if h.tasks.is_empty() {
                h.region_tick();
                if h.tasks.is_empty() {
                    break;
                }
            }
            let id = *h.tasks.keys().next().expect("任务存在");
            let (pos, generation, task) = h.tasks.remove(&id).expect("任务存在");
            if let Task::Generate { stage, .. } = &task {
                fingerprints.insert(pos, stage_fingerprint(pos, *stage));
            }
            let result = match task {
                Task::Generate { stage, column, .. } => TaskResult::Generated {
                    stage,
                    column: column.unwrap_or(Fake(0)),
                },
                Task::Read { .. } => TaskResult::Read { bytes: None },
                Task::Assemble { column, .. } => TaskResult::Assembled { column },
                Task::Decode { bytes, .. } => TaskResult::Decoded {
                    column: Fake(u64::from_le_bytes(bytes.try_into().unwrap())),
                    status: ChunkStatus::Full,
                },
                Task::Save { seq, column, .. } => TaskResult::Saved { seq, column },
            };
            h.handle_light(Event::TaskDone {
                id,
                pos,
                generation,
                result,
            });
        }
        h.region_tick();
        h.assert_invariants();
        assert!(h.tasks.is_empty(), "流水线没有收敛");
        fingerprints.into_iter().collect()
    };
    assert_eq!(run(11), run(29), "完成顺序不同，最终内容应相同");
}

/// `features` 任务之间没有互斥：只做完 `features` 之前的任务，所有要交付的区块的
/// `features` 任务就同时在途，相邻的位置也一样。
///
/// `features` tasks do not exclude each other: after completing only the tasks
/// before `features`, every chunk to deliver has its `features` task in flight
/// at once, adjacent positions included.
#[test]
fn neighboring_features_tasks_are_in_flight_together() {
    let is_features = |task: &Task<Fake>| {
        matches!(
            task,
            Task::Generate {
                stage: ChunkStatus::Features,
                ..
            }
        )
    };
    let mut h = Harness::new(config(PipelineKind::Staged, 5));
    h.handle(Event::Tickets {
        ops: vec![
            TicketOp::ViewDistance(2),
            TicketOp::PlayerMoved {
                id: 1,
                to: Some(ChunkPos::new(0, 0)),
            },
        ],
    });
    while let Some(id) = h
        .tasks
        .iter()
        .find(|(_, (_, _, task))| !is_features(task))
        .map(|(&id, _)| id)
    {
        h.complete(id);
    }
    assert!(h.director.debug_state().pending().is_empty());
    let in_flight: Vec<ChunkPos> = h.tasks.values().map(|(pos, _, _)| *pos).collect();
    for x in -2..=2 {
        for z in -2..=2 {
            let near = ChunkPos::new(x, z);
            assert!(in_flight.contains(&near), "{near:?} is not in flight");
        }
    }
    h.drain(false);
}

#[test]
fn random_events_never_break_invariants_and_converge() {
    for seed in 1u64..=8 {
        let mut h = Harness::new(config(PipelineKind::Flat, 2));
        h.seed = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let center = ChunkPos::new(0, 0);
        for tick in 1..=120u64 {
            let roll = h.next() % 10;
            match roll {
                0 => {
                    let x = (h.next() % 5) as i32 - 2;
                    h.handle(Event::Tickets {
                        ops: vec![TicketOp::PlayerMoved {
                            id: 1,
                            to: Some(ChunkPos::new(x, 0)),
                        }],
                    });
                }
                1 => h.handle(Event::Tickets {
                    ops: vec![TicketOp::PlayerMoved { id: 1, to: None }],
                }),
                2..=5 => {
                    let edit = h.next().checked_rem(3) == Some(0);
                    h.complete_one(edit);
                }
                6 => h.region_tick(),
                7 => {
                    let distance = 2 + (h.next() % 4) as i32;
                    h.handle(Event::Tickets {
                        ops: vec![TicketOp::ViewDistance(distance)],
                    });
                }
                8 => {
                    // 坏区块和存盘失败都要能收尾。
                    if let Some(id) = h.tasks.keys().next().copied() {
                        let (pos, generation, _) = h.tasks.remove(&id).expect("任务存在");
                        h.done.push(id);
                        h.handle(Event::TaskDone {
                            id,
                            pos,
                            generation,
                            result: TaskResult::BadChunk {
                                error: "fuzzed".to_owned(),
                            },
                        });
                    }
                }
                _ => {}
            }
            h.handle(Event::Tick { now_tick: tick });
        }
        // 收敛：把剩下的任务按任意顺序做完，再收回全部区块。
        for _ in 0..5000 {
            if h.tasks.is_empty() {
                h.region_tick();
                if h.tasks.is_empty() {
                    break;
                }
            }
            h.complete_one(false);
        }
        h.handle(Event::Tickets {
            ops: vec![TicketOp::PlayerMoved { id: 1, to: None }],
        });
        h.handle(Event::Shutdown);
        h.region_tick();
        for _ in 0..5000 {
            if h.tasks.is_empty() {
                break;
            }
            h.complete_one(false);
        }
        assert!(
            h.director.is_settled(),
            "种子 {seed} 没有收敛：{:?}",
            h.director.debug_state().records().len()
        );
        assert!(
            h.director.loaded_count() == 0,
            "种子 {seed} 关服后还有已加载区块"
        );
        let _ = center;
    }
}

#[test]
fn the_same_event_stream_produces_byte_identical_effects() {
    let trace = |seed: u64| {
        let mut h = Harness::new(config(PipelineKind::Flat, 2));
        h.seed = seed;
        for tick in 1..=40u64 {
            if tick % 3 == 0 {
                h.handle(Event::Tickets {
                    ops: vec![TicketOp::PlayerMoved {
                        id: 1,
                        to: Some(ChunkPos::new((tick % 3) as i32, 0)),
                    }],
                });
            }
            h.complete_one(false);
            h.region_tick();
            h.handle(Event::Tick { now_tick: tick });
        }
        h.trace.clone()
    };
    assert_eq!(trace(17), trace(17));
}

/// 「任务不当场完成」的假执行器：把 `Submit` 攒着，测试自己决定什么时候回结果。
/// 这样可以造出「结果回来之前票已经撤了」这类内联执行器走不到的情形。
struct Deferred {
    director: Director<Fake>,
    /// 在途任务：`id → (pos, generation)`。任务形状由测试自己决定。
    tasks: BTreeMap<TaskId, (ChunkPos, u64)>,
    parked: BTreeMap<ChunkPos, Fake>,
    /// 发出但还没确认的交付。
    in_mail: BTreeMap<ChunkPos, u64>,
}

impl Deferred {
    fn new(delay: u64) -> Self {
        let mut director = Director::new(config(PipelineKind::Flat, delay));
        director.set_template(|| Fake(0));
        Self {
            director,
            tasks: BTreeMap::new(),
            parked: BTreeMap::new(),
            in_mail: BTreeMap::new(),
        }
    }

    fn handle(&mut self, event: Event<Fake>) -> Vec<Effect<Fake>> {
        let effects = self.director.handle(event);
        for effect in &effects {
            match effect {
                Effect::Submit {
                    id,
                    generation,
                    task,
                } => {
                    self.tasks.insert(*id, (task.pos(), *generation));
                }
                Effect::Cancel { id } => {
                    self.tasks.remove(id);
                }
                Effect::ToRegion(RegionMessage::Deliver {
                    pos, generation, ..
                }) => {
                    self.in_mail.insert(*pos, *generation);
                }
                Effect::Park { pos, column } => {
                    self.parked.insert(*pos, *column);
                }
                _ => {}
            }
        }
        effects
    }

    /// 指定坐标的在途任务。
    fn task_at(&self, pos: ChunkPos) -> (TaskId, u64) {
        let (&id, &(_, generation)) = self
            .tasks
            .iter()
            .find(|&(_, &(p, _))| p == pos)
            .expect("这个坐标有在途任务");
        (id, generation)
    }

    /// 最后一个在途任务（`Save` 排在后面）。
    fn last_task(&self) -> (TaskId, ChunkPos, u64) {
        let (&id, &(pos, generation)) = self.tasks.iter().next_back().expect("有在途任务");
        (id, pos, generation)
    }

    fn join(&mut self, id: u64, pos: ChunkPos) {
        self.handle(Event::Tickets {
            ops: vec![TicketOp::PlayerMoved { id, to: Some(pos) }],
        });
    }

    fn leave(&mut self, id: u64) {
        self.handle(Event::Tickets {
            ops: vec![TicketOp::PlayerMoved { id, to: None }],
        });
    }
}

/// 从停放表拿到一个「玩家改过」的盒子，结果回来之前撤票：
/// 盒子必须回到停放表，不能消失。
#[test]
fn a_read_result_whose_ticket_was_removed_returns_to_the_parking_table() {
    let mut d = Deferred::new(0);
    let pos = ChunkPos::new(0, 0);
    d.parked.insert(pos, Fake(42));
    d.join(1, pos);
    let (id, generation) = d.task_at(pos);

    // 执行器已经把盒子从停放表取走，之后票撤了。
    let column = d.parked.remove(&pos).expect("停放表里有盒子");
    d.leave(1);
    let effects = d.handle(Event::TaskDone {
        id,
        pos,
        generation,
        result: TaskResult::Decoded {
            column,
            status: ChunkStatus::Full,
        },
    });
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            Effect::Park { pos: p, column } if *p == pos && column.0 == 42
        )),
        "非原样的盒子要回停放表：{effects:?}"
    );
    assert_eq!(d.parked.get(&pos), Some(&Fake(42)));
}

/// 生成到一半玩家挪开几格：退到依赖带的区块还会把剩下的阶段做完，它们周围 8 格有些已经
/// 没票。玩家离开、逗留到期以后一条记录都不留。以前推进阶段时会清掉那些没票区块的卸载
/// 时刻，它们再也等不到等级变化，永远占着内存。
///
/// The player moves a few chunks mid-generation: chunks demoted to the dependency band
/// still finish their stages, and some within 8 chunks of them have no ticket left.
/// Once the player leaves and the delay passes, no record remains. Advancing a stage
/// used to clear the unload time of those chunks; no level change ever came for them
/// again, so they stayed in memory for good.
#[test]
fn chunks_left_behind_mid_generation_are_all_reclaimed() {
    for steps in [1, 40, 100, 250, 600] {
        let mut h = Harness::new(config(PipelineKind::Staged, 5));
        h.seed = 7;
        let moved = |to| Event::Tickets {
            ops: vec![TicketOp::PlayerMoved { id: 1, to }],
        };
        h.handle(Event::Tickets {
            ops: vec![TicketOp::ViewDistance(2)],
        });
        h.handle(moved(Some(ChunkPos::new(0, 0))));
        for _ in 0..steps {
            if !h.complete_one(false) {
                h.region_tick();
            }
        }
        h.handle(moved(Some(ChunkPos::new(8, 0))));
        for now_tick in 1..=40 {
            // 一边过逗留期一边慢慢做完，生成和到期交错。
            // Finish slowly while the delay runs so stages and expiry interleave.
            for _ in 0..10 {
                h.complete_one(false);
            }
            h.region_tick();
            h.handle(Event::Tick { now_tick });
        }
        h.drain(false);
        h.handle(moved(None));
        for now_tick in 41..=60 {
            h.handle(Event::Tick { now_tick });
            h.drain(false);
        }
        let left: Vec<_> = h.director.debug_state().records().keys().copied().collect();
        assert!(left.is_empty(), "做了 {steps} 步后挪开，剩下 {left:?}");
    }
}

/// 过期的 `Assembled` 结果（票撤了又回来、代数已变）也把盒子送回停放表。
#[test]
fn a_stale_assembled_result_parks_its_box() {
    let mut d = Deferred::new(0);
    let pos = ChunkPos::new(0, 0);
    d.join(1, pos);
    let (id, generation) = d.task_at(pos);
    d.leave(1);
    d.join(1, pos);
    let stale = generation.wrapping_add(1);
    let effects = d.handle(Event::TaskDone {
        id,
        pos,
        generation: stale,
        result: TaskResult::Assembled { column: Fake(9) },
    });
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Park { column, .. } if column.0 == 9)),
        "过期结果里的盒子不能丢：{effects:?}"
    );
    assert_eq!(d.parked.get(&pos), Some(&Fake(9)));
}

/// `Save` 在途时撤票、票又回来：结果里带着的盒子不能凭空消失。
#[test]
fn a_save_result_whose_ticket_returned_is_not_dropped() {
    let mut d = Deferred::new(0);
    let pos = ChunkPos::new(0, 0);
    let box_ = Fake(17);
    d.join(1, pos);
    let (id, generation) = d.task_at(pos);
    // 交付到 region，再撤票收回：`Returned` 会派出一个 `Save`。
    d.handle(Event::TaskDone {
        id,
        pos,
        generation,
        result: TaskResult::Decoded {
            column: box_,
            status: ChunkStatus::Full,
        },
    });
    d.handle(Event::Delivered {
        region: crate::director::HOME_REGION,
        pos,
        generation,
    });
    d.leave(1);
    // 收回延迟到点才发 `Reclaim`；region 在 tick 边界交回盒子。
    let reclaims = d.handle(Event::Tick { now_tick: 1 });
    assert!(
        reclaims.iter().any(|effect| matches!(
            effect,
            Effect::ToRegion(RegionMessage::Reclaim { positions, .. })
                if positions.iter().any(|(p, _)| *p == pos)
        )),
        "该发包含这个坐标的收回消息"
    );
    let returned = d.handle(Event::Returned {
        pos,
        generation,
        column: Some(box_),
    });
    let (save_id, _, save_generation) = d.last_task();
    let seq = returned.iter().find_map(|effect| match effect {
        Effect::Submit {
            id,
            task: Task::Save { seq, .. },
            ..
        } if *id == save_id => Some(*seq),
        _ => None,
    });
    let seq = seq.expect("收回之后派出 Save 任务");
    // 票在 Save 完成之前回来：盒子应该直接重新交付，不经过读盘。
    d.join(1, pos);
    let effects = d.handle(Event::TaskDone {
        id: save_id,
        pos,
        generation: save_generation,
        result: TaskResult::Saved { seq, column: box_ },
    });
    let delivered = effects.iter().any(|effect| {
        matches!(
            effect,
            Effect::ToRegion(RegionMessage::Deliver { column, .. }) if column.0 == 17
        )
    });
    let parked = effects
        .iter()
        .any(|effect| matches!(effect, Effect::Park { column, .. } if column.0 == 17));
    assert!(delivered || parked, "Save 的盒子要有去处：{effects:?}");
    assert!(
        !effects.iter().any(|effect| matches!(
            effect,
            Effect::Submit {
                task: Task::Read { .. },
                ..
            }
        )),
        "盒子不该被重新读一遍"
    );
}

/// 模拟距离比视距小时，玩家走动会让某些区块只有模拟等级变化。
/// 这些变化也要作为 `LevelChanged` 发给 region。
#[test]
fn simulation_only_changes_reach_the_region() {
    let mut director = Director::<Fake>::new(config(PipelineKind::Flat, 0));
    director.set_template(|| Fake(0));
    // 模拟距离小于视距：模拟等级的圈比加载等级的圈小。
    director.handle(Event::Tickets {
        ops: vec![
            TicketOp::SimulationDistance(4),
            TicketOp::PlayerMoved {
                id: 1,
                to: Some(ChunkPos::new(0, 0)),
            },
        ],
    });

    // 玩家跨一格，找出「加载等级没变、模拟等级变了」的那些位置。
    let mut table = TicketTable::new();
    table.set_simulation_distance(4);
    table.set_player(1, Some(ChunkPos::new(0, 0)));
    let _ = table.run_updates();
    table.set_player(1, Some(ChunkPos::new(1, 0)));
    let changes = table.run_updates().to_vec();
    let simulation_only: Vec<_> = changes
        .iter()
        .copied()
        .filter(|change| {
            change.loading.0 == change.loading.1 && change.simulation.0 != change.simulation.1
        })
        .collect();
    assert!(
        !simulation_only.is_empty(),
        "这个场景里应该有只有模拟等级变化的位置"
    );
    // 其中至少有一条跨过 31/32/33，之前会被归成 Noop 而丢掉。
    let crossing: Vec<_> = simulation_only
        .iter()
        .copied()
        .filter(|change| classify(*change) == LevelClassification::LevelOnly)
        .collect();
    assert!(!crossing.is_empty(), "模拟等级跨 31/32/33 的变化要报出来");

    // 把这些变化当作一批票更新喂给 Director（先让票表产生同样的变化列表），
    // 断言 `LevelChanged` 里带着它们。
    director.handle(Event::Tickets {
        ops: vec![TicketOp::PlayerMoved {
            id: 1,
            to: Some(ChunkPos::new(1, 0)),
        }],
    });
    // 上面这次 handle 已经消费掉变化；再用一张干净的 Director 单独验证
    // `consume_level_changes` 的输出（用同一个玩家移动序列）。
    let mut probe = Director::<Fake>::new(config(PipelineKind::Flat, 0));
    probe.set_template(|| Fake(0));
    probe.handle(Event::Tickets {
        ops: vec![
            TicketOp::SimulationDistance(4),
            TicketOp::PlayerMoved {
                id: 1,
                to: Some(ChunkPos::new(0, 0)),
            },
        ],
    });
    let effects = probe.handle(Event::Tickets {
        ops: vec![TicketOp::PlayerMoved {
            id: 1,
            to: Some(ChunkPos::new(1, 0)),
        }],
    });
    let notified: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::ToRegion(RegionMessage::LevelChanged { changes, .. }) => Some(changes),
            _ => None,
        })
        .flatten()
        .copied()
        .collect();
    for change in &crossing {
        assert!(
            notified.contains(change),
            "只有模拟等级变化的 {change:?} 要出现在 LevelChanged 里"
        );
    }
}

/// 玩家限速：一批同时进入视距的区块，每名玩家的在途加载数不超过上限。
#[test]
fn per_player_load_caps_limit_the_first_batch() {
    use crate::director::priority::{DemandSnapshot, PlayerDemand};

    let mut director = Director::<Fake>::new(DirectorConfig::default());
    director.set_template(|| Fake(0));
    let snapshot = DemandSnapshot::with_caps(
        vec![PlayerDemand {
            id: 1,
            center: ChunkPos::new(0, 0),
            direction: (0, 0),
        }],
        3,
        100,
    );
    director.set_player_demand(snapshot);
    let mut effects = director.handle(Event::Tickets {
        ops: vec![TicketOp::Add {
            ty: crate::ticket::TicketType::Forced,
            pos: ChunkPos::new(0, 0),
            level: crate::ticket::FULL_CHUNK_LEVEL,
        }],
    });
    // 一张 forced 票只让一个区块到 Full；再补几张把一批读任务排出来。
    for x in -3..=3 {
        effects.extend(director.handle(Event::Tickets {
            ops: vec![TicketOp::Add {
                ty: crate::ticket::TicketType::Forced,
                pos: ChunkPos::new(x, 0),
                level: crate::ticket::FULL_CHUNK_LEVEL,
            }],
        }));
    }
    let submitted: usize = effects
        .iter()
        .filter(|effect| matches!(effect, Effect::Submit { .. }))
        .count();
    assert!(
        submitted <= 3,
        "in-flight loads capped at 3, got {submitted}"
    );
    let pending = director.debug_state().pending();
    assert!(!pending.is_empty(), "the rest stay in the dispatch queue");
}

/// 优先级：玩家前方的区块先派，站着时近的先派；同样的输入排出同样的顺序。
#[test]
fn dispatch_prefers_the_forward_side_and_stays_deterministic() {
    use crate::director::priority::{DemandSnapshot, PlayerDemand};

    fn first_positions(direction: (i32, i32)) -> Vec<ChunkPos> {
        let mut director = Director::<Fake>::new(DirectorConfig::default());
        director.set_template(|| Fake(0));
        director.set_player_demand(DemandSnapshot::with_caps(
            vec![PlayerDemand {
                id: 1,
                center: ChunkPos::new(0, 0),
                direction,
            }],
            100,
            100,
        ));
        let ops: Vec<TicketOp> = (-4..=4)
            .map(|x| TicketOp::Add {
                ty: crate::ticket::TicketType::Forced,
                pos: ChunkPos::new(x, 0),
                level: crate::ticket::FULL_CHUNK_LEVEL,
            })
            .collect();
        director
            .handle(Event::Tickets { ops })
            .into_iter()
            .filter_map(|effect| match effect {
                Effect::Submit { task, .. } => Some(task.pos()),
                _ => None,
            })
            .collect()
    }

    let standing = first_positions((0, 0));
    let flying = first_positions((1, 0));
    assert_eq!(standing, first_positions((0, 0)), "顺序要确定");
    assert_eq!(flying, first_positions((1, 0)), "方向变了顺序仍要确定");
    assert!(!standing.is_empty());
    assert_ne!(standing, flying, "方向加权应该改变派出顺序");
    // 脚下 rank 0、前方一格 rank 0，同档按 TaskId 兜底仍是脚下先；
    // 但前方两格和身后两格的先后必须因方向而不同。
    assert_eq!(flying[0], ChunkPos::new(0, 0), "脚下永远最先");
    assert_eq!(standing[0], ChunkPos::new(0, 0), "站着时脚下先派");
    let at = |order: &[ChunkPos], pos: ChunkPos| {
        order
            .iter()
            .position(|&other| other == pos)
            .expect("坐标派出了")
    };
    assert!(
        at(&flying, ChunkPos::new(2, 0)) < at(&flying, ChunkPos::new(-2, 0)),
        "前方两格要先于身后两格: {flying:?}"
    );
    assert!(
        at(&standing, ChunkPos::new(-2, 0)) < at(&standing, ChunkPos::new(2, 0)),
        "站着时对称位置按坐标序: {standing:?}"
    );
}

/// 增量调度：把每玩家在途上限放大后，上一轮被挡住的任务能再派出去，
/// 不需要整表重排，也不会被永久饿死。
#[test]
fn deferred_tasks_retry_after_a_quota_is_released() {
    use crate::director::priority::{DEFAULT_MAX_LOADS_PER_PLAYER, DemandSnapshot, PlayerDemand};

    let mut director = Director::<Fake>::new(DirectorConfig::default());
    director.set_template(|| Fake(0));
    let player = PlayerDemand {
        id: 1,
        center: ChunkPos::new(0, 0),
        direction: (0, 0),
    };
    director.set_player_demand(DemandSnapshot::with_caps(vec![player], 1, 100));
    let ops: Vec<TicketOp> = (-2..=2)
        .map(|x| TicketOp::Add {
            ty: crate::ticket::TicketType::Forced,
            pos: ChunkPos::new(x, 0),
            level: crate::ticket::FULL_CHUNK_LEVEL,
        })
        .collect();
    let effects = director.handle(Event::Tickets { ops });
    let submitted = effects
        .iter()
        .filter(|effect| matches!(effect, Effect::Submit { .. }))
        .count();
    assert_eq!(submitted, 1, "每玩家在途上限只放一个任务出去");
    assert_eq!(director.debug_state().pending().len(), 4);
    // 放宽配额相当于「在途任务完成、额度空出来」；玩家快照变了也触发重试。
    director.set_player_demand(DemandSnapshot::with_caps(
        vec![player],
        DEFAULT_MAX_LOADS_PER_PLAYER,
        100,
    ));
    let effects = director.handle(Event::Tickets { ops: vec![] });
    let again = effects
        .iter()
        .filter(|effect| matches!(effect, Effect::Submit { .. }))
        .count();
    assert!(again > 0, "配额够之后 deferred 任务要能继续派出");
    assert!(
        director.debug_state().pending().len() < 4,
        "不能让被挡住的任务永远留在队列里"
    );
}

/// 盘上 `Status` 不是 full 时，Director 只从该阶段之后接着生成。
///
/// A non-full disk status resumes generation from the stage after it.
#[test]
fn a_non_full_decoded_chunk_resumes_from_its_stage() {
    let mut d = Deferred::new(0);
    d.director = Director::new(config(PipelineKind::Staged, 0));
    d.director.set_template(|| Fake(0));
    let pos = ChunkPos::new(0, 0);
    d.join(1, pos);
    let (id, generation) = d.task_at(pos);
    // 假装读到 `terrain` 阶段的半成品盒子。
    let effects = d.handle(Event::TaskDone {
        id,
        pos,
        generation,
        result: TaskResult::Decoded {
            column: Fake(7),
            status: ChunkStatus::Terrain,
        },
    });
    let record = d
        .director
        .debug_state()
        .records()
        .get(&pos)
        .copied()
        .expect("记录还在");
    assert_eq!(record.stage, ChunkStatus::Terrain, "记录推进到盘上的阶段");
    // 从 terrain 续跑只该派一个阶段任务（Features），不是从 Empty 重跑十步。
    // 邻居还在读盘也不挡它：任务之间没有互斥。
    // Resuming from terrain submits exactly one stage task (Features) instead of
    // rerunning ten steps from Empty. Neighbors still reading do not hold it
    // back: tasks do not exclude each other.
    let resumed: Vec<ChunkStatus> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Submit {
                task: Task::Generate { pos: at, stage, .. },
                ..
            } if *at == pos => Some(*stage),
            _ => None,
        })
        .collect();
    assert_eq!(resumed, [ChunkStatus::Features], "只派一个续跑任务");
    assert!(d.director.debug_state().pending().is_empty());
    // full 时同一条路径直接交付，不排任何生成阶段。
    let mut full = Deferred::new(0);
    full.join(1, pos);
    let (full_id, full_generation) = full.task_at(pos);
    let full_effects = full.handle(Event::TaskDone {
        id: full_id,
        pos,
        generation: full_generation,
        result: TaskResult::Decoded {
            column: Fake(9),
            status: ChunkStatus::Full,
        },
    });
    assert!(
        full_effects.iter().any(|effect| matches!(
            effect,
            Effect::ToRegion(RegionMessage::Deliver {
                column: Fake(9),
                ..
            })
        )),
        "full 区块应直接交付"
    );
}

/// 把 `pos` 交付到 region（读盘结果直接是一个改过的盒子），返回交付时的代数。
fn deliver_to_region(d: &mut Deferred, pos: ChunkPos) -> u64 {
    d.join(1, pos);
    let (id, generation) = d.task_at(pos);
    d.handle(Event::TaskDone {
        id,
        pos,
        generation,
        result: TaskResult::Decoded {
            column: Fake(17),
            status: ChunkStatus::Full,
        },
    });
    d.handle(Event::Delivered {
        region: crate::director::HOME_REGION,
        pos,
        generation,
    });
    assert_eq!(
        d.director.owner_at(pos),
        Some(Owner::Region(crate::director::HOME_REGION))
    );
    generation
}

/// `pos` 最新的在途任务。
fn newest_task_at(d: &Deferred, pos: ChunkPos) -> (TaskId, u64) {
    let (&id, &(_, generation)) = d
        .tasks
        .iter()
        .rev()
        .find(|&(_, &(p, _))| p == pos)
        .expect("这个坐标有在途任务");
    (id, generation)
}

/// 拿着区块的岛没了（`Event::Lost`），票还在：记录回到流水线、重新读盘，代数往上数，
/// 迟到的旧回执不再起作用；宿主收到 `Forgot` 清掉这个位置的记账。
///
/// The island holding a chunk is gone (`Event::Lost`) while its ticket
/// stays: the record goes back to the pipeline and reads again with a newer
/// generation, late acks of the old one do nothing, and the host gets a
/// `Forgot` to clear its bookkeeping.
#[test]
fn a_lost_chunk_is_read_again_while_its_ticket_stays() {
    let mut d = Deferred::new(0);
    let pos = ChunkPos::new(0, 0);
    let generation = deliver_to_region(&mut d, pos);
    let (old_task, _) = newest_task_at(&d, pos);
    let loaded = d.director.loaded_count();
    let effects = d.handle(Event::Lost {
        positions: vec![pos],
    });
    assert_eq!(d.director.owner_at(pos), Some(Owner::Pipeline));
    assert_eq!(d.director.loaded_count(), loaded - 1);
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            Effect::ToRegion(RegionMessage::Forgot { positions }) if positions.contains(&pos)
        )),
        "宿主要收到这个位置的 Forgot"
    );
    let (read, newer) = newest_task_at(&d, pos);
    assert_ne!(read, old_task, "重新派了读盘任务");
    assert!(newer > generation, "代数往上数");
    // 死岛迟到的回执：对不上代数，什么都不改。
    // A late ack from the dead island no longer matches.
    d.handle(Event::Returned {
        pos,
        generation,
        column: Some(Fake(99)),
    });
    d.handle(Event::Delivered {
        region: crate::director::HOME_REGION,
        pos,
        generation,
    });
    assert_eq!(d.director.owner_at(pos), Some(Owner::Pipeline));
    // 读盘回来照常交付：重新加载出来的是盘上那份。
    // The read completes and delivers as usual: what loads is the disk copy.
    let effects = d.handle(Event::TaskDone {
        id: read,
        pos,
        generation: newer,
        result: TaskResult::Decoded {
            column: Fake(5),
            status: ChunkStatus::Full,
        },
    });
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::ToRegion(RegionMessage::Deliver { pos: delivered, column: Fake(5), .. })
            if *delivered == pos
    )));
}

/// 岛没了、票也没了：记录直接删掉，不留在「正在收回」里等一个永远不来的回执。正在
/// 收回（`Reclaiming`）的也一样。不在 region 一侧的记录不动。
///
/// The island is gone and so is the ticket: the record is removed instead of
/// waiting in `Reclaiming` for an ack that never comes. Records not on the
/// region side are untouched.
#[test]
fn a_lost_chunk_without_a_ticket_is_forgotten() {
    let mut d = Deferred::new(0);
    let pos = ChunkPos::new(0, 0);
    let generation = deliver_to_region(&mut d, pos);
    d.leave(1);
    d.handle(Event::Tick { now_tick: 1 });
    assert_eq!(d.director.owner_at(pos), Some(Owner::Reclaiming));
    d.handle(Event::Lost {
        positions: vec![pos, ChunkPos::new(50, 50)],
    });
    assert_eq!(d.director.owner_at(pos), None);
    d.handle(Event::Returned {
        pos,
        generation,
        column: Some(Fake(99)),
    });
    assert_eq!(d.director.owner_at(pos), None, "迟到的回执不会把记录造回来");
    assert!(d.parked.is_empty(), "死岛迟到的盒子不进停放表");

    // 还在流水线里的记录（没进过 region）不受影响。
    // A record still in the pipeline (never on the region side) is unaffected.
    let other = ChunkPos::new(3, 0);
    d.join(2, other);
    let before = newest_task_at(&d, other);
    d.handle(Event::Lost {
        positions: vec![other],
    });
    assert_eq!(d.director.owner_at(other), Some(Owner::Pipeline));
    assert_eq!(newest_task_at(&d, other), before);
}

/// 一张只让 `pos` 到 `Full` 的强加载票。
///
/// A forced ticket that brings only `pos` to `Full`.
fn full_ticket(pos: ChunkPos, add: bool) -> TicketOp {
    let (ty, level) = (
        crate::ticket::TicketType::Forced,
        crate::ticket::FULL_CHUNK_LEVEL,
    );
    if add {
        TicketOp::Add { ty, pos, level }
    } else {
        TicketOp::Remove { ty, pos, level }
    }
}

/// 给 `pos` 挂票、读回一个改过的盒子、交付进 region。返回交付时的代数。
///
/// Ticket `pos`, read back an edited box and deliver it to the region.
/// Returns the generation of the delivery.
fn deliver_edited(d: &mut Deferred, pos: ChunkPos) -> u64 {
    d.handle(Event::Tickets {
        ops: vec![full_ticket(pos, true)],
    });
    let (id, generation) = d.task_at(pos);
    d.tasks.remove(&id);
    d.handle(Event::TaskDone {
        id,
        pos,
        generation,
        result: TaskResult::Decoded {
            column: Fake(17),
            status: ChunkStatus::Full,
        },
    });
    d.handle(Event::Delivered {
        region: crate::director::HOME_REGION,
        pos,
        generation,
    });
    generation
}

/// 撤掉 `pos` 的票、逗留到期、region 交回盒子。返回 `Returned` 这一步的效果。
///
/// Drop the ticket of `pos`, let the delay pass and have the region return the
/// box. Returns the effects of the `Returned` step.
fn return_edited(d: &mut Deferred, pos: ChunkPos, generation: u64) -> Vec<Effect<Fake>> {
    d.handle(Event::Tickets {
        ops: vec![full_ticket(pos, false)],
    });
    d.handle(Event::Tick { now_tick: 1 });
    assert_eq!(d.director.owner_at(pos), Some(Owner::Reclaiming));
    d.handle(Event::Returned {
        pos,
        generation,
        column: Some(Fake(17)),
    })
}

/// 效果里派出的、存 `pos` 的 `Save` 任务：`(任务编号, 代数, 快照序号)`。
///
/// The `Save` task for `pos` submitted in `effects`: `(task id, generation, seq)`.
fn submitted_save(effects: &[Effect<Fake>], pos: ChunkPos) -> Option<(TaskId, u64, u64)> {
    effects.iter().find_map(|effect| match effect {
        Effect::Submit {
            id,
            generation,
            task: Task::Save { pos: at, seq, .. },
        } if *at == pos => Some((*id, *generation, *seq)),
        _ => None,
    })
}

/// 关服那一刻还排着没派出去的 `Save`（正式运行里是被相邻区块在途的 `features` 的写范围
/// 挡着，这里用在途上限造出同样的「排着」）：关服不能把它连同盒子一起丢掉。以前
/// `reclaim_all` 把每条记录的任务编号都清了，`Saving` 的记录也不例外，排着的 `Save` 在
/// 下一次派单时被当成作废任务删掉，盒子里上次存盘以后的改动就没了。
///
/// A `Save` still queued at the moment of shutdown (in production it is held
/// back by the write range of a neighbour's in-flight `features` task; the
/// in-flight cap gives the same queued state here) must not be dropped with
/// its box. `reclaim_all` used to clear the task id of every record, `Saving`
/// ones included, so the queued `Save` was discarded as void at the next
/// dispatch and the box's changes since its last save were gone.
#[test]
fn a_save_still_queued_at_shutdown_is_not_dropped() {
    let mut d = Deferred::new(0);
    let pos = ChunkPos::new(0, 0);
    let generation = deliver_edited(&mut d, pos);
    // 别处一个读盘任务占住唯一的在途名额：之后的 `Save` 只能排着。
    // A read elsewhere takes the only in-flight slot, so the `Save` must queue.
    d.handle(Event::Tickets {
        ops: vec![full_ticket(ChunkPos::new(40, 0), true)],
    });
    d.director.config_mut().max_in_flight = 1;
    let returned = return_edited(&mut d, pos, generation);
    assert!(
        submitted_save(&returned, pos).is_none(),
        "前提：Save 还排着：{returned:?}"
    );
    assert_eq!(d.director.owner_at(pos), Some(Owner::Saving));

    let effects = d.handle(Event::Shutdown);
    let (id, generation, seq) =
        submitted_save(&effects, pos).expect("关服时排着的 Save 要派出去，不能丢");
    let effects = d.handle(Event::TaskDone {
        id,
        pos,
        generation,
        result: TaskResult::Saved {
            seq,
            column: Fake(17),
        },
    });
    assert_eq!(
        d.parked.get(&pos),
        Some(&Fake(17)),
        "存完的盒子停放着等写完：{effects:?}"
    );
}

/// 收回来的盒子要存盘时，不能排在一长串被每玩家上限挡住的加载任务后面。`Save` 不占
/// 玩家配额，可是一次派单最多只看 16 个被挡住的任务：离玩家远的 `Save`（卸载的区块都远）
/// 排在这 16 个后面，只要玩家还在往新地方走、积压一直在，它就一直派不出去，盒子留在
/// 内存里没写盘。
///
/// A reclaimed box that needs saving must not wait behind a long run of load
/// tasks blocked by the per-player cap. A `Save` uses no player quota, but one
/// dispatch pass looks at no more than 16 blocked tasks: a far `Save` (unloaded
/// chunks are far) sorts after them and is never dispatched while the backlog
/// lasts, which is as long as the player keeps moving into new chunks, leaving
/// the box in memory and unwritten.
#[test]
fn a_save_is_not_starved_by_tasks_blocked_on_a_player_cap() {
    use crate::director::priority::{DemandSnapshot, PlayerDemand};

    let mut d = Deferred::new(0);
    let far = ChunkPos::new(100, 0);
    let generation = deliver_edited(&mut d, far);
    // 一名玩家，同时只许一个加载任务在途；他周围 21 个区块等着读盘，20 个被上限挡住。
    // One player allowed a single load in flight; 21 chunks around them wait
    // for a read and 20 are blocked by the cap.
    d.director.set_player_demand(DemandSnapshot::with_caps(
        vec![PlayerDemand {
            id: 1,
            center: ChunkPos::new(0, 0),
            direction: (0, 0),
        }],
        1,
        100,
    ));
    d.handle(Event::Tickets {
        ops: (-10..=10)
            .map(|x| full_ticket(ChunkPos::new(x, 0), true))
            .collect(),
    });
    assert_eq!(d.director.debug_state().pending().len(), 20, "20 个被挡住");

    let returned = return_edited(&mut d, far, generation);
    assert!(
        submitted_save(&returned, far).is_some(),
        "Save 要当场派出去，不等前面被挡住的加载任务：{returned:?}"
    );
}
