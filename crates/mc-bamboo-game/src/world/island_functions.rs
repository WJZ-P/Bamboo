//! 混合驱动下家岛不在时的函数（`#tick` 和到期计划事件）。
//!
//! 多岛时每个岛在自己的一刻里跑 `#tick` 和到期的计划事件；按实体分叉过的全局写由各岛
//! 留下，上下文无关的那一份只由主岛（家岛）留下（`exec::keeps_global`）。混合驱动下家岛
//! 可能这一刻还没回来、派不出去：它欠的刻以后追赶，欠得太多还会整段丢掉，那一份写就会
//! 晚到甚至丢失。所以家岛这一刻不派出时，主控在一个空的 `Region` 上替它把上下文无关的
//! 那一份当场跑掉（选择器在那里选不到实体，方块读不到），家岛追赶那几刻时不再留这一份
//! （`Island::catching_up`、`DueBatch::shared_done`）。这样上下文无关的全局写和计划事件
//! 每刻正好一次，和家岛快慢无关。
//!
//! Functions (`#tick` and due scheduled events) while home is away under the hybrid
//! drive. With several islands each island runs `#tick` and the due scheduled events
//! inside its own tick; global writes after a fork over entities are kept by each
//! island, while the context-free share is kept by the primary (home) island only
//! (`exec::keeps_global`). Under the hybrid drive home may still be away and cannot be
//! dispatched this tick: it catches the owed ticks up later, and drops them whole when
//! it owes too many, so that share would land late or not at all. So when home is not
//! dispatched this tick, the master runs the context-free share at once in its place on
//! an empty `Region` (selectors find no entities there and no block is readable), and
//! home does not keep that share again while catching up (`Island::catching_up`,
//! `DueBatch::shared_done`). Context-free global writes and scheduled events thus happen
//! exactly once per tick whether home is on time or not.

use std::sync::Arc;

use mc_bamboo_world::director::{HOME_REGION, RegionId};
use tracing::warn;

use super::World;
use crate::{
    datapack::DueBatch,
    global_port::{GlobalEffect, GlobalPort},
    island::Borrow,
    links::{FanOut, IslandTask},
};

impl World {
    /// 这一刻家岛派不出去，上下文无关的函数要由主控替它跑：混合驱动、函数在各岛上跑、
    /// 家岛不在主控手里。
    ///
    /// Whether home cannot be dispatched this tick and the master runs the context-free
    /// functions in its place: the hybrid drive, functions on the islands, home away.
    pub(super) fn home_misses_functions(&self) -> bool {
        self.hybrid()
            && self.master.global.functions_on_islands
            && !self.islands.is_parked(HOME_REGION)
    }

    /// 函数阶段：家岛派不出去时替它跑上下文无关的那一份 `#tick`。
    ///
    /// The function phase: run the context-free share of `#tick` for home when it cannot
    /// be dispatched.
    pub(super) fn run_shared_tick(&mut self) {
        if self.home_misses_functions() && !self.master.global.packs.data.functions.tick.is_empty()
        {
            self.run_shared_functions(true, None);
        }
    }

    /// 把一批到期计划事件发给每个岛：停放着的直接放进它的 `Region::due_functions`，不在
    /// 手里的进它的出站队列、落地时收下。家岛不在时主控先替它跑上下文无关的那一份，发给
    /// 家岛的那份记成已经跑过。
    ///
    /// Hand one batch of due scheduled events to every island: a parked one gets it in
    /// its `Region::due_functions`, one that is away through its outbound queue when it
    /// lands. With home away the master first runs the context-free share in its place
    /// and home's copy is marked as run.
    pub(super) fn hand_out_due(&mut self, batch: DueBatch) {
        let home_away = self.home_misses_functions();
        if home_away {
            self.run_shared_functions(false, Some(batch.clone()));
        }
        for island in self.islands.parked_mut() {
            island.region.due_functions.push(batch.clone());
        }
        let away = self.islands.away_ids();
        let (home, others): (Vec<_>, Vec<_>) = away.into_iter().partition(|id| *id == HOME_REGION);
        if !others.is_empty() {
            self.post_due(&others, batch.clone());
        }
        if !home.is_empty() {
            self.post_due(
                &home,
                DueBatch {
                    shared_done: home_away,
                    ..batch
                },
            );
        }
    }

    fn post_due(&mut self, ids: &[mc_bamboo_world::director::RegionId], batch: DueBatch) {
        let task: IslandTask = Arc::new(move |region| region.due_functions.push(batch.clone()));
        self.post_fan_out(ids, vec![FanOut::Run(task)]);
    }

    /// 合岛（`incoming` 并进 `into`，含拆出来的一块并进已有的岛）之前：只有一边还拿着的到期
    /// 批次，另一边已经跑过了（每个岛都收到同一批，没跑的才还在手里）。合起来再跑会让跑过的
    /// 那一边算两遍，所以先在还没跑的那一边当场跑掉，合并后不再留。`into` 那一边按家岛规则
    /// 留上下文无关的写；`incoming` 不是家岛（家岛总是吸收方），拆出来的那一块和原岛各拿一份，
    /// 上下文无关的写由原岛那份留，所以它都不留。返回要落到权威副本上的全局改动。
    ///
    /// Before a merge (`incoming` poured into `into`, including a split part joining an
    /// existing island): a due batch held by one side only was already run by the other
    /// (every island receives every batch, and only the ones not yet run are still held).
    /// Running it on the merged island would count the side that ran it twice, so it runs
    /// at once on the side that has not, and is not kept after the merge. The `into` side
    /// keeps context-free writes under the home rule; `incoming` is never home (home always
    /// absorbs), and a split part shares its batches with the island it came from, which
    /// keeps the context-free writes, so it keeps none. Returns the global changes to land
    /// on the authoritative copy.
    pub(super) fn run_unshared_due(
        &mut self,
        into: RegionId,
        incoming: &mut crate::region::Region,
    ) -> Vec<GlobalEffect> {
        let mut effects = Vec::new();
        let Some(target) = self.islands.get_mut(into) else {
            return effects;
        };
        if target.region.due_functions.is_empty() && incoming.due_functions.is_empty() {
            return effects;
        }
        let seqs = |region: &crate::region::Region| -> Vec<u64> {
            region.due_functions.iter().map(|batch| batch.seq).collect()
        };
        let (held_by_target, held_by_incoming) = (seqs(&target.region), seqs(incoming));
        let global = &self.master.global;
        run_held_alone(
            global,
            &mut target.region,
            into == HOME_REGION,
            &held_by_incoming,
            &mut effects,
        );
        run_held_alone(global, incoming, false, &held_by_target, &mut effects);
        effects
    }

    /// 合岛时当场跑出来的全局改动落到权威副本上（经 `into`，连同全部玩家）。
    ///
    /// Land the global changes run at a merge on the authoritative copy (through `into`,
    /// with every player).
    pub(super) fn land_merge_effects(&mut self, into: RegionId, effects: Vec<GlobalEffect>) {
        if !effects.is_empty() {
            self.on_master(into, Borrow::All, |global, region| {
                crate::global_port::apply_all(global, region, effects);
            });
        }
    }

    /// 在主控的空 `Region` 上跑上下文无关的函数（`tick` 时跑 `#tick`，再跑 `due`），全局类
    /// 命令排队；然后借一个停放着的岛（连同全部玩家）把它们落到权威副本上，一个都没停放时
    /// 等全部岛停放再落。
    ///
    /// Run the context-free functions on the master's empty `Region` (`#tick` when
    /// `tick`, then `due`) with global commands queued; then land them on the
    /// authoritative copy through a parked island (with every player), or once every
    /// island is parked when none is.
    fn run_shared_functions(&mut self, tick: bool, due: Option<DueBatch>) {
        let clock = self.master.global.time().0;
        let mut effects: Vec<GlobalEffect> = Vec::new();
        {
            let Some(region) = self.islands.function_region_mut(clock) else {
                warn!("no blank island to run functions on while the home island is away");
                return;
            };
            self.master.global.publish(region);
            region.due_functions.extend(due);
            crate::datapack::run_island_functions(
                &mut GlobalPort::Queued(&mut effects),
                region,
                true,
                tick,
            );
            region.due_functions.clear();
        }
        if effects.is_empty() {
            return;
        }
        match self.islands.parked_ids().first().copied() {
            Some(into) => self.on_master(into, Borrow::All, |global, region| {
                crate::global_port::apply_all(global, region, effects);
            }),
            None => self.run_or_hold(Box::new(move |world| {
                world.on_master(HOME_REGION, Borrow::All, |global, region| {
                    crate::global_port::apply_all(global, region, effects);
                });
            })),
        }
    }
}

/// 跑 `region` 里另一边（`others` 是它还拿着的批次号）已经没有的那些到期批次，留下两边都
/// 有的。
///
/// Run the due batches of `region` that the other side (`others` are the batch numbers
/// it still holds) no longer has, keeping the ones both hold.
fn run_held_alone(
    global: &crate::global::Global,
    region: &mut crate::region::Region,
    primary: bool,
    others: &[u64],
    effects: &mut Vec<GlobalEffect>,
) {
    let (alone, shared): (Vec<DueBatch>, Vec<DueBatch>) = std::mem::take(&mut region.due_functions)
        .into_iter()
        .partition(|batch| !others.contains(&batch.seq));
    if !alone.is_empty() {
        region.due_functions = alone;
        global.publish(region);
        crate::datapack::run_island_functions(
            &mut GlobalPort::Queued(effects),
            region,
            primary,
            false,
        );
    }
    region.due_functions = shared;
}

#[cfg(test)]
mod tests {
    use mc_bamboo_world::director::HOME_REGION;

    use super::super::island_hybrid_tests::{bounded, console, scene};

    fn score(scene: &super::super::island_split_tests::Scene, holder: &str) -> Option<i32> {
        scene.server.global().scoreboard().score_value(holder, "x")
    }

    /// 混合驱动下家岛卡住的那几刻：上下文无关的 `#tick` 写和到期的计划事件仍然每刻正好
    /// 一次、当刻落地（主控替家岛跑）；家岛回来追赶时不再算一遍，按实体分叉的写照常由
    /// 各岛留下。
    ///
    /// The ticks home is stuck under the hybrid drive: context-free `#tick` writes and
    /// due scheduled events still happen exactly once per tick and land in that tick
    /// (the master runs them for home); when home is back and catches up they do not
    /// count again, and writes after a fork over entities are still kept per island.
    #[test]
    fn context_free_functions_run_once_per_tick_while_home_is_away() {
        bounded(|| {
            let mut scene = scene(61, 4);
            for _ in 0..3 {
                scene.server.tick();
            }
            assert!(scene.server.world.hybrid() && scene.server.world.islands.several());
            let players = scene.clients.len() as i32;
            console(&scene, "scoreboard objectives add x dummy");
            scene.server.tick();
            let packs = &mut scene.server.world.master.global.packs;
            packs.data = std::sync::Arc::new(crate::datapack::DataGeneration {
                id: packs.data.id + 1,
                tags: None,
                tables: Default::default(),
                functions: crate::datapack::library::FunctionLibrary::from_sources(
                    &[
                        (
                            "a:tick",
                            "scoreboard players add #ticks x 1\n\
                             execute as @a run scoreboard players add #seen x 1",
                        ),
                        ("a:later", "scoreboard players add #later x 1"),
                    ],
                    &[("minecraft:tick", &["a:tick"])],
                ),
            });
            packs.post_reload = false;
            console(&scene, "schedule function a:later 4t");
            scene.server.tick();
            let ticks = score(&scene, "#ticks").expect("控制台那一刻跑过 `#tick`");
            let seen = score(&scene, "#seen").unwrap_or(0);
            // 家岛在接下来第 1 到第 6 刻派出去以后不回来。
            // Home does not come back once dispatched in the next ticks 1 to 6.
            scene.server.world.stall_island(HOME_REGION, 1, 6);
            for tick in 1..=10 {
                scene.server.tick();
                if (2..=6).contains(&tick) {
                    assert!(!scene.server.world.islands.is_parked(HOME_REGION));
                    // 第 1 刻是家岛自己跑的，它回来才落地；之后每刻由主控当刻落地。
                    // Tick 1 is home's own and lands when it is back; every later tick
                    // lands at once from the master.
                    assert_eq!(
                        score(&scene, "#ticks"),
                        Some(ticks + tick - 1),
                        "tick {tick}"
                    );
                }
                if tick == 6 {
                    assert_eq!(
                        score(&scene, "#later"),
                        Some(1),
                        "家岛不在时计划事件照样到期"
                    );
                }
            }
            assert!(scene.server.world.islands.all_parked());
            assert_eq!(score(&scene, "#ticks"), Some(ticks + 10));
            assert_eq!(score(&scene, "#later"), Some(1));
            assert_eq!(score(&scene, "#seen"), Some(seen + 10 * players));
            scene.server.world.release_stalls_for_test();
            scene.server.shut_down();
        });
    }

    /// 上下文无关的链里读世界的条件（`if entity`、`store result … if entity`）在家岛晚到的
    /// 那几刻也要看家岛自己的世界，和家岛准时时一样：结果不能随家岛快慢变。数据包常用
    /// `execute if entity @a run function …` 把整个 `#tick` 挡在「有人在线」后面。
    ///
    /// World-reading conditions in a context-free chain (`if entity`, `store result ... if
    /// entity`) must see home's own world in the ticks home is late, as when it is on
    /// time: the result must not depend on how fast home runs. Data packs commonly gate a
    /// whole `#tick` behind "someone is online" with `execute if entity @a run function ...`.
    #[test]
    fn context_free_conditions_see_home_in_the_ticks_it_is_late() {
        bounded(|| {
            let mut scene = scene(61, 4);
            for _ in 0..3 {
                scene.server.tick();
            }
            assert!(scene.server.world.hybrid() && scene.server.world.islands.several());
            let home_players = scene
                .server
                .world
                .islands
                .get(HOME_REGION)
                .expect("家岛停放着")
                .region
                .players
                .len() as i32;
            assert!(home_players > 0, "场景的家岛上要有玩家");
            console(&scene, "scoreboard objectives add x dummy");
            scene.server.tick();
            let packs = &mut scene.server.world.master.global.packs;
            packs.data = std::sync::Arc::new(crate::datapack::DataGeneration {
                id: packs.data.id + 1,
                tags: None,
                tables: Default::default(),
                functions: crate::datapack::library::FunctionLibrary::from_sources(
                    &[(
                        "a:tick",
                        "scoreboard players add #ticks x 1\n\
                         execute if entity @a run scoreboard players add #gated x 1\n\
                         execute store result score #online x if entity @a",
                    )],
                    &[("minecraft:tick", &["a:tick"])],
                ),
            });
            packs.post_reload = false;
            scene.server.tick();
            let ticks = score(&scene, "#ticks").expect("跑过 `#tick`");
            let gated = score(&scene, "#gated").expect("家岛上有玩家");
            assert_eq!(gated, ticks);
            scene.server.world.stall_island(HOME_REGION, 1, 6);
            for _ in 1..=10 {
                scene.server.tick();
            }
            for _ in 0..20 {
                if scene.server.world.islands.all_parked() {
                    break;
                }
                scene.server.tick();
            }
            let total = score(&scene, "#ticks").expect("跑过 `#tick`");
            assert_eq!(
                score(&scene, "#gated"),
                Some(gated + total - ticks),
                "家岛每一刻都看得见自己的玩家"
            );
            assert_eq!(score(&scene, "#online"), Some(home_players));
            scene.server.world.release_stalls_for_test();
            scene.server.shut_down();
        });
    }
}
