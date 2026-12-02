//! 多岛时函数（`#tick` 和到期计划事件）在岛之间的几处收尾：混合驱动下家岛丢掉的刻、
//! 发计划事件、合岛前只有一边拿着的批次。
//!
//! 多岛时每个岛在自己的一刻里跑 `#tick` 和到期的计划事件；按实体分叉过的全局写由各岛
//! 留下，上下文无关的那一份只由主岛（家岛）留下（`exec::keeps_global`）。混合驱动下家岛
//! 可能这一刻还没回来：它欠下的刻以后追赶，追赶的每一刻照样是主岛，在它自己的世界上跑
//! `#tick`，所以上下文无关链里的条件（`if entity`、`if block`）和家岛准时时看到的一样，
//! 写只是晚到（用户决定 2026-11-28 第 1 条允许）。只有欠得太多、整段丢掉的那几刻，家岛
//! 自己不会再跑：主控在下一个函数阶段替它在一个空的 `Region` 上补上上下文无关的那一份
//! （那里选不到实体、读不到方块），让计数类的写仍然每刻一次。
//!
//! Where functions (`#tick` and due scheduled events) meet across islands: the ticks a
//! home island drops under the hybrid drive, handing out scheduled events, and batches
//! held by one side before a merge.
//!
//! With several islands each island runs `#tick` and the due scheduled events inside
//! its own tick; global writes after a fork over entities are kept by each island, while
//! the context-free share is kept by the primary (home) island only
//! (`exec::keeps_global`). Under the hybrid drive home may still be away at a tick: it
//! catches the owed ticks up later and stays the primary island in each of them, running
//! `#tick` on its own world, so conditions in context-free chains (`if entity`, `if
//! block`) see what they see when home is on time and the writes merely land later
//! (allowed by user decision 2026-11-28, item 1). Only ticks home owes too many of and
//! drops whole are never run by home itself: the next function phase has the master make
//! up their context-free share on an empty `Region` (no entity is found and no block is
//! readable there), so counting writes still happen once per tick.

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
    /// 函数阶段：家岛上一次落座时整段丢掉的刻，由主控替它补上上下文无关的那一份 `#tick`
    /// （函数在各岛上跑时；只有一个岛时主控本来就在跑完整的 `#tick`）。
    ///
    /// The function phase: make up the context-free `#tick` share of the ticks home
    /// dropped when it was last seated (while functions run on the islands; with a
    /// single island the master runs the whole `#tick` anyway).
    pub(super) fn run_dropped_home_ticks(&mut self) {
        let dropped = std::mem::take(&mut self.master.hybrid.home_dropped);
        if !self.master.global.functions_on_islands
            || self.master.global.packs.data.functions.tick.is_empty()
        {
            return;
        }
        for _ in 0..dropped {
            self.run_shared_functions();
        }
    }

    /// 把一批到期计划事件发给每个岛：停放着的直接放进它的 `Region::due_functions`，不在
    /// 手里的进它的出站队列、落地时收下（家岛也一样：落地以后在它的下一刻里以主岛跑）。
    ///
    /// Hand one batch of due scheduled events to every island: a parked one gets it in
    /// its `Region::due_functions`, one that is away through its outbound queue when it
    /// lands (home too: it runs the batch as the primary island in its next tick).
    pub(super) fn hand_out_due(&mut self, batch: DueBatch) {
        for island in self.islands.parked_mut() {
            island.region.due_functions.push(batch.clone());
        }
        let away = self.islands.away_ids();
        if !away.is_empty() {
            let task: IslandTask = Arc::new(move |region| region.due_functions.push(batch.clone()));
            self.post_fan_out(&away, vec![FanOut::Run(task)]);
        }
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
                crate::global_port::apply_all(
                    global,
                    &mut crate::command::CommandWorld::single(region),
                    effects,
                );
            });
        }
    }

    /// 在主控的空 `Region` 上跑一次上下文无关的 `#tick`，全局类命令排队；然后借一个停放
    /// 着的岛（连同全部玩家）把它们落到权威副本上，一个都没停放时等全部岛停放再落。
    ///
    /// Run the context-free `#tick` once on the master's empty `Region` with global
    /// commands queued; then land them on the authoritative copy through a parked island
    /// (with every player), or once every island is parked when none is.
    fn run_shared_functions(&mut self) {
        let clock = self.master.global.time().0;
        let mut effects: Vec<GlobalEffect> = Vec::new();
        {
            let Some(region) = self.islands.function_region_mut(clock) else {
                warn!("no blank island to make up the ticks the home island dropped");
                return;
            };
            self.master.global.publish(region);
            crate::datapack::run_island_functions(
                &mut GlobalPort::Queued(&mut effects),
                region,
                true,
                true,
            );
        }
        if effects.is_empty() {
            return;
        }
        match self.islands.parked_ids().first().copied() {
            Some(into) => self.on_master(into, Borrow::All, |global, region| {
                crate::global_port::apply_all(
                    global,
                    &mut crate::command::CommandWorld::single(region),
                    effects,
                );
            }),
            None => self.run_or_hold(Box::new(move |world| {
                world.on_master(HOME_REGION, Borrow::All, |global, region| {
                    crate::global_port::apply_all(
                        global,
                        &mut crate::command::CommandWorld::single(region),
                        effects,
                    );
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

    /// 混合驱动下家岛卡住的那几刻：家岛回来追赶时每一刻照样是主岛，上下文无关的 `#tick`
    /// 写和到期的计划事件仍然每刻正好一次（只是晚到），按实体分叉的写照常由各岛留下。
    ///
    /// The ticks home is stuck under the hybrid drive: home stays the primary island in
    /// every tick it catches up, so context-free `#tick` writes and due scheduled events
    /// still happen exactly once per tick (only later), and writes after a fork over
    /// entities are still kept per island.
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
                    // 家岛不在：它的上下文无关的写等它回来追赶时才落地。
                    // Home is away: its context-free writes land when it catches up.
                    assert_eq!(score(&scene, "#ticks"), Some(ticks), "tick {tick}");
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

    /// 家岛欠得太多（超过 `MAX_DEBT`）、整段丢掉的刻：它自己不会再跑那几刻的 `#tick`，
    /// 由主控在下一个函数阶段替它补上上下文无关的那一份，计数类的写仍然每刻一次。
    ///
    /// Ticks home owed too many of (past `MAX_DEBT`) and dropped whole: home never runs
    /// their `#tick` itself, so the next function phase has the master make up the
    /// context-free share and counting writes still happen once per tick.
    #[test]
    fn the_master_makes_up_the_ticks_home_drops() {
        bounded(|| {
            let mut scene = scene(61, 4);
            for _ in 0..3 {
                scene.server.tick();
            }
            console(&scene, "scoreboard objectives add x dummy");
            scene.server.tick();
            let packs = &mut scene.server.world.master.global.packs;
            packs.data = std::sync::Arc::new(crate::datapack::DataGeneration {
                id: packs.data.id + 1,
                tags: None,
                tables: Default::default(),
                functions: crate::datapack::library::FunctionLibrary::from_sources(
                    &[("a:tick", "scoreboard players add #ticks x 1")],
                    &[("minecraft:tick", &["a:tick"])],
                ),
            });
            packs.post_reload = false;
            scene.server.tick();
            let before = scene.server.global().time().0;
            let ticks = score(&scene, "#ticks").expect("跑过 `#tick`");
            let stalled = u64::from(super::super::island_hybrid::MAX_DEBT) + 5;
            scene.server.world.stall_island(HOME_REGION, 1, stalled);
            for _ in 0..stalled + 5 {
                scene.server.tick();
            }
            for _ in 0..20 {
                if scene.server.world.islands.all_parked() {
                    break;
                }
                scene.server.tick();
            }
            // 再走一刻：补上的写在落座以后的那个函数阶段做。
            // One more tick: the made-up writes happen in the function phase after seating.
            scene.server.tick();
            let elapsed = scene.server.global().time().0 - before;
            assert_eq!(
                score(&scene, "#ticks"),
                Some(ticks + i32::try_from(elapsed).expect("刻数不大")),
                "丢掉的刻也各算一次"
            );
            scene.server.world.release_stalls_for_test();
            scene.server.shut_down();
        });
    }

    /// 跑一个混合驱动的场景：每个岛每刻按自己的玩家做一串不可交换的全局写（`#acc` 先乘 3 再
    /// 加玩家的编号），`stalled` 给出的岛在第 2 刻卡住、晚一刻回来追赶。返回全部追平以后的
    /// `#acc`。
    ///
    /// Run a hybrid scene where every island does a chain of non-commutative global writes
    /// per player each tick (`#acc` times 3, plus the player's number); the island in
    /// `stalled` gets stuck at tick 2 and catches up a tick later. Returns `#acc` once
    /// everything has caught up.
    fn accumulate_with_stall(stalled: Option<usize>, director: bool) -> (i32, usize) {
        let root = std::env::temp_dir().join(format!(
            "bamboo-held-writes-{}-{stalled:?}-{director}",
            std::process::id()
        ));
        let mut scene = if director {
            director_scene(61, &root)
        } else {
            scene(61, 4)
        };
        for _ in 0..3 {
            scene.server.tick();
        }
        let ids = scene.server.world.islands.ids();
        assert!(ids.len() >= 3, "场景要有三个岛");
        console(&scene, "scoreboard objectives add x dummy");
        console(&scene, "scoreboard objectives add id dummy");
        console(&scene, "scoreboard players set #three x 3");
        let mut names: Vec<String> = Vec::new();
        for id in &ids {
            let region = &scene.server.world.islands.get(*id).expect("停放着").region;
            names.extend(region.players.values().map(|player| player.name.clone()));
        }
        names.sort();
        for (number, name) in names.iter().enumerate() {
            console(
                &scene,
                &format!("scoreboard players set {name} id {}", number + 1),
            );
        }
        scene.server.tick();
        let packs = &mut scene.server.world.master.global.packs;
        packs.data = std::sync::Arc::new(crate::datapack::DataGeneration {
            id: packs.data.id + 1,
            tags: None,
            tables: Default::default(),
            functions: crate::datapack::library::FunctionLibrary::from_sources(
                &[(
                    "a:tick",
                    "execute as @a run scoreboard players operation #acc x *= #three x\n\
                     execute as @a run scoreboard players operation #acc x += @s id",
                )],
                &[("minecraft:tick", &["a:tick"])],
            ),
        });
        packs.post_reload = false;
        let start = scene.server.world.master.hybrid.tick;
        if let Some(index) = stalled {
            scene.server.world.stall_island(ids[index], 2, 2);
        }
        for _ in 0..6 {
            scene.server.tick();
        }
        for _ in 0..40 {
            let world = &scene.server.world;
            if world.islands.all_parked() && ids.iter().all(|id| world.islands.debt(*id) == 0) {
                break;
            }
            scene.server.tick();
        }
        // 再走两刻：所有岛都按同样多的刻数跑完，排着的写都落地。
        // Two more ticks: every island has run as many ticks and the held writes land.
        scene.server.tick();
        scene.server.tick();
        let ticks = scene.server.world.master.hybrid.tick - start;
        let acc = score(&scene, "#acc").expect("写过 `#acc`");
        scene.server.world.release_stalls_for_test();
        scene.server.shut_down();
        let _ = std::fs::remove_dir_all(&root);
        (acc, ticks as usize)
    }

    /// 多岛排队的全局写按确定的先后落地（刻、岛编号、岛内提交顺序），和哪个岛先跑完无关：
    /// 不可交换的写（`operation *=`、`+=` 交错）在哪个岛晚到时结果都一样。
    ///
    /// Queued cross-island global writes land in a fixed order (tick, island id,
    /// submission order within the island) whatever island finishes first: non-commutative
    /// writes (interleaved `operation *=` and `+=`) end the same whichever island is late.
    #[test]
    fn non_commutative_island_writes_do_not_depend_on_which_island_is_late() {
        bounded(|| {
            let on_time = accumulate_with_stall(None, false);
            let second_late = accumulate_with_stall(Some(1), false);
            let third_late = accumulate_with_stall(Some(2), false);
            assert_eq!(second_late, on_time, "第二个岛晚到");
            assert_eq!(third_late, on_time, "第三个岛晚到");
        });
    }

    /// 同上，Director 跑在自己的线程上（服务端配置的缺省 `director_mode = thread`）。
    ///
    /// The same with the Director on its own thread (the server configuration's default
    /// `director_mode = thread`).
    #[test]
    fn non_commutative_island_writes_do_not_depend_on_which_island_is_late_with_the_director_thread()
     {
        bounded(|| {
            let on_time = accumulate_with_stall(None, true);
            let second_late = accumulate_with_stall(Some(1), true);
            let third_late = accumulate_with_stall(Some(2), true);
            assert_eq!(second_late, on_time, "第二个岛晚到");
            assert_eq!(third_late, on_time, "第三个岛晚到");
        });
    }

    /// 多岛 + 混合驱动 + 计算池 + Director 线程的场景，在途的生成和邮筒先排空。
    ///
    /// A multi-island + hybrid drive + compute pool + Director thread scene, with
    /// in-flight generation and the postbox drained first.
    pub(in crate::world) fn director_scene(
        seed: u64,
        root: &std::path::Path,
    ) -> super::super::island_split_tests::Scene {
        let _ = std::fs::remove_dir_all(root);
        let mut scene = super::super::island_split_tests::set_up(
            seed,
            crate::world::tests::Harness::new_islands_hybrid_with_save(2, root, 4, 4, true),
        );
        let settled = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            scene.server.tick();
            let host = &scene.server.world.master.host;
            if host.compute_in_flight() == 0 && host.posted_len() == 0 {
                break;
            }
            assert!(std::time::Instant::now() < settled, "60 秒内没有安定下来");
        }
        scene
    }
}
