//! 数据包和函数接在真实的世界循环上：开服加载、函数阶段、计划事件、存档里的启用列表。
//!
//! Data packs and functions on the real world loop: the startup load, the function
//! phase, scheduled events and the enabled list in the save.

use std::path::{Path, PathBuf};

use crate::{inbound::Inbound, world::tests::Harness};

/// 一个临时世界目录，带一个数据包：`#load` 建计分项，`#tick` 每刻加一。
///
/// A temporary world directory with one data pack: `#load` creates the objective and
/// `#tick` adds one every tick.
pub(super) struct WorldDir(PathBuf);

impl WorldDir {
    pub(super) fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "bamboo-world-datapack-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let dir = Self(root);
        dir.write(
            "datapacks/counter/pack.mcmeta",
            r#"{"pack": {"description": "counter", "min_format": 121, "max_format": 121}}"#,
        );
        dir.write(
            "datapacks/counter/data/minecraft/tags/function/load.json",
            r#"{"values": ["counter:load"]}"#,
        );
        dir.write(
            "datapacks/counter/data/minecraft/tags/function/tick.json",
            r#"{"values": ["counter:tick"]}"#,
        );
        dir.write(
            "datapacks/counter/data/counter/function/load.mcfunction",
            "scoreboard objectives add x dummy\n",
        );
        dir.write(
            "datapacks/counter/data/counter/function/tick.mcfunction",
            "scoreboard players add #ticks x 1\n",
        );
        dir.write(
            "datapacks/counter/data/counter/function/later.mcfunction",
            "scoreboard players add #later x 1\n",
        );
        dir
    }

    pub(super) fn write(&self, relative: &str, text: &str) {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().expect("有上级目录")).expect("目录建得出来");
        std::fs::write(path, text).expect("文件写得进去");
    }

    pub(super) fn root(&self) -> &Path {
        &self.0
    }
}

impl Drop for WorldDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn score(server: &Harness, holder: &str) -> Option<i32> {
    server.global().scoreboard().score_value(holder, "x")
}

fn console(server: &mut Harness, line: &str) {
    server
        .inbox_sender()
        .send(Inbound::ConsoleCommand(line.to_owned()))
        .expect("世界还在收消息");
    server.tick();
}

/// 等后台重载换进来：每刻收一次结果，直到代数变了。
///
/// Wait for a background reload to swap in: every tick polls once until the generation
/// changes.
fn tick_until_reloaded(server: &mut Harness) {
    let before = server.global().packs.data.id;
    for _ in 0..2000 {
        server.tick();
        if server.global().packs.data.id != before {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("重载没有在 2000 刻里换进来");
}

fn load_runs_first_then_tick_every_tick(mut server: Harness) {
    assert_eq!(score(&server, "#ticks"), None);
    for expected in 1..=3 {
        server.tick();
        assert_eq!(score(&server, "#ticks"), Some(expected));
    }
    server.shut_down();
}

#[test]
fn a_world_runs_load_once_and_tick_every_tick() {
    let dir = WorldDir::new("tick");
    load_runs_first_then_tick_every_tick(Harness::new_loaded_with_save(2, dir.root()));
}

#[test]
fn several_island_drives_run_the_function_phase_too() {
    for threads in [0, 2] {
        let dir = WorldDir::new(&format!("islands-{threads}"));
        load_runs_first_then_tick_every_tick(Harness::new_islands_with_save(
            2,
            dir.root(),
            threads,
        ));
    }
}

#[test]
fn scheduled_functions_fire_when_the_game_time_arrives() {
    let dir = WorldDir::new("schedule");
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    // 这一刻里游戏时间从 T 走到 T+1；3 刻以后是 T+3，再走两刻到。
    // Game time goes from T to T+1 within this tick; three ticks later is T+3, two more
    // ticks from here.
    console(&mut server, "schedule function counter:later 3t");
    assert_eq!(score(&server, "#later"), None);
    server.tick();
    assert_eq!(score(&server, "#later"), None);
    server.tick();
    assert_eq!(score(&server, "#later"), Some(1));
    server.tick();
    assert_eq!(score(&server, "#later"), Some(1));
    server.shut_down();
}

#[test]
fn the_enabled_list_and_scheduled_events_survive_a_restart() {
    let dir = WorldDir::new("restart");
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    server.tick();
    assert_eq!(score(&server, "#ticks"), Some(1));
    console(&mut server, "schedule function counter:later 100000t");
    console(&mut server, "datapack disable \"file/counter\"");
    tick_until_reloaded(&mut server);
    let stopped = score(&server, "#ticks");
    server.tick();
    assert_eq!(score(&server, "#ticks"), stopped, "停用以后 `#tick` 不再跑");
    server.shut_down();
    drop(server);

    let level = mc_bamboo_storage::world_dir::load_level_data(
        &mc_bamboo_storage::world_dir::WorldDir::new(dir.root()),
    );
    let packs = level
        .data
        .data_packs
        .expect("不是缺省值，所以写了 `DataPacks`");
    assert_eq!(packs.enabled, ["vanilla"]);
    assert_eq!(packs.disabled, ["file/counter"]);

    // 重开：停用的包还是停用的，计划事件还在队列里。
    // Reopen: the disabled pack stays disabled and the scheduled event is still queued.
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    assert_eq!(server.global().packs.config().disabled, ["file/counter"]);
    assert!(!server.global().packs.schedule.is_empty());
    assert_eq!(server.global().packs.data.functions.function_count(), 0);
    console(&mut server, "datapack enable \"file/counter\"");
    tick_until_reloaded(&mut server);
    assert_eq!(server.global().packs.data.functions.function_count(), 3);
    server.shut_down();
}

/// 换上一份手写的函数库（不经过磁盘），`#load` 不跑。
///
/// Install a hand-written function library (no disk involved) without running `#load`.
fn install(server: &mut Harness, sources: &[(&str, &str)], tags: &[(&str, &[&str])]) {
    let packs = &mut server.world.master.global.packs;
    packs.data = std::sync::Arc::new(crate::datapack::DataGeneration {
        id: packs.data.id + 1,
        functions: crate::datapack::library::FunctionLibrary::from_sources(sources, tags),
        ..Default::default()
    });
    packs.post_reload = false;
}

/// 用户决定 2026-11-28 第 1 条：多岛时每个岛在自己的一刻里跑 `#tick`，全局类命令排队、
/// 交回时落地。服务器来源（没有执行实体）的全局类命令只算主岛那一份；`execute as` 换成
/// 实体以后每个岛各管自己的实体，合起来每个实体正好一次。计分板 / 命令存储的写先落在岛
/// 自己的快照上，所以同一个岛同一刻里后面的命令读得到（计数循环照常结束）。计划事件由
/// 主控发给各岛，同样的规则。
///
/// User decision 2026-11-28, item 1: with several islands every island runs `#tick`
/// inside its own tick and global commands are queued to land at hand-back. A global
/// command of the server source (no executing entity) counts once, from the primary
/// island; after `execute as` each island handles its own entities, so every entity is
/// covered exactly once. Scoreboard / storage writes land on the island's own snapshot
/// first, so a later command of the same island and tick reads them (a counting loop ends
/// as usual). Scheduled events are handed to the islands by the master under the same
/// rules.
#[test]
fn several_islands_run_tick_themselves_and_global_writes_land_once() {
    use super::island_split_tests::{set_up, with_stack};
    with_stack(|| {
        for threads in [0, 2] {
            let mut scene = set_up(3, Harness::new_islands(2, threads));
            for _ in 0..3 {
                scene.server.tick();
            }
            scene.server.world.settle_islands();
            assert!(
                scene.server.world.islands.several(),
                "threads {threads}：场景要有好几个岛"
            );
            let players = scene.clients.len() as i32;
            console(&mut scene.server, "scoreboard objectives add x dummy");
            install(
                &mut scene.server,
                &[
                    (
                        "a:tick",
                        "scoreboard players add #ticks x 1\n\
                         execute as @a run scoreboard players add #seen x 1\n\
                         execute unless score #ticks x matches 1.. run scoreboard players add #stale x 1\n\
                         execute store success score #stored x run scoreboard players get #ticks x\n\
                         execute if score #stored x matches 1 run scoreboard players add #saw_store x 1\n\
                         scoreboard players set #n x 0\n\
                         function a:loop",
                    ),
                    (
                        "a:loop",
                        "scoreboard players add #n x 1\n\
                         execute if score #n x matches ..9 run function a:loop",
                    ),
                    (
                        "a:later",
                        "scoreboard players add #later x 1\n\
                         execute as @a run scoreboard players add #later_seen x 1",
                    ),
                ],
                &[("minecraft:tick", &["a:tick"])],
            );
            console(&mut scene.server, "schedule function a:later 2t");
            for _ in 0..4 {
                scene.server.tick();
            }
            assert!(scene.server.world.islands.several());
            // `console` 自己走了一刻，加上后面四刻。
            // `console` ticked once itself, plus the four ticks after it.
            assert_eq!(score(&scene.server, "#ticks"), Some(5), "threads {threads}");
            assert_eq!(
                score(&scene.server, "#seen"),
                Some(5 * players),
                "threads {threads}"
            );
            // 同一刻里前面的写读得到：`unless` 从不成立，`store` 写的值马上能读，循环数到
            // 10 就停（读不到的话会一直跑到命令配额）。
            // Earlier writes of the tick are read: the `unless` never passes, the stored
            // value is readable at once, and the loop stops at 10 (without that it would
            // run into the command quota).
            assert_eq!(score(&scene.server, "#stale"), None, "threads {threads}");
            assert_eq!(
                score(&scene.server, "#stored"),
                Some(1),
                "threads {threads}"
            );
            assert_eq!(
                score(&scene.server, "#saw_store"),
                Some(5),
                "threads {threads}"
            );
            assert_eq!(score(&scene.server, "#n"), Some(10), "threads {threads}");
            assert_eq!(score(&scene.server, "#later"), Some(1), "threads {threads}");
            assert_eq!(
                score(&scene.server, "#later_seen"),
                Some(players),
                "threads {threads}"
            );
            scene.server.shut_down();
        }
    });
}

/// 多岛时链按实体分叉以后的全局写（`at`、`positioned as`、`rotated as`、`facing entity`、
/// `on`，以及经函数调用传下去的这种来源）由每个岛各自留下：合起来的次数和只有一个岛时
/// 一样，每名玩家每刻一次。没有按实体分叉的（`if entity` 只是条件）仍只算主岛一份。
///
/// With several islands, global writes after a chain forked over entities (`at`,
/// `positioned as`, `rotated as`, `facing entity`, `on`, and such a source handed down
/// through a function call) are kept by each island: the total matches a single island,
/// once per player per tick. A chain with no fork over entities (`if entity` is only a
/// condition) still counts once, from the primary island.
#[test]
fn global_writes_after_an_entity_fork_count_on_every_island() {
    use super::island_split_tests::{set_up, with_stack};
    with_stack(|| {
        for threads in [0, 2] {
            let mut scene = set_up(3, Harness::new_islands(2, threads));
            for _ in 0..3 {
                scene.server.tick();
            }
            scene.server.world.settle_islands();
            assert!(
                scene.server.world.islands.several(),
                "threads {threads}：场景要有好几个岛"
            );
            let players = scene.clients.len() as i32;
            console(&mut scene.server, "scoreboard objectives add x dummy");
            // Bamboo 的 `append` 还不会自己建出缺的列表，先建一个空的。
            // Bamboo's `append` does not create a missing list yet; make an empty one.
            console(
                &mut scene.server,
                "data modify storage a:s seen set value []",
            );
            install(
                &mut scene.server,
                &[
                    (
                        "a:tick",
                        "execute at @a run scoreboard players add #at x 1\n\
                         execute positioned as @a if loaded ~ ~ ~ run scoreboard players add #pos x 1\n\
                         execute rotated as @a run scoreboard players add #rot x 1\n\
                         execute facing entity @a feet run scoreboard players add #face x 1\n\
                         execute at @a run function a:inner\n\
                         execute at @a run data modify storage a:s seen append value 1\n\
                         execute at @a store result score #stored x run scoreboard players get #at x\n\
                         execute if entity @a run scoreboard players add #any x 1",
                    ),
                    ("a:inner", "scoreboard players add #inner x 1"),
                ],
                &[("minecraft:tick", &["a:tick"])],
            );
            for _ in 0..4 {
                scene.server.tick();
            }
            assert!(scene.server.world.islands.several());
            let ticks = 4;
            for holder in ["#at", "#pos", "#rot", "#face", "#inner"] {
                assert_eq!(
                    score(&scene.server, holder),
                    Some(ticks * players),
                    "threads {threads}, {holder}"
                );
            }
            let seen = match scene.server.global().command_storage.get("a:s") {
                mc_bamboo_nbt::Tag::Compound(entries) => entries
                    .iter()
                    .find(|(key, _)| key == "seen")
                    .map(|(_, list)| match list {
                        mc_bamboo_nbt::Tag::List(items) => items.len() as i32,
                        _ => -1,
                    }),
                _ => None,
            };
            assert_eq!(seen, Some(ticks * players), "threads {threads}");
            assert!(
                score(&scene.server, "#stored").is_some(),
                "threads {threads}"
            );
            // `if entity` 不分叉：只有主岛那一份，主岛上有玩家时每刻一次。
            // `if entity` does not fork: only the primary island's copy, once per tick
            // while it has players.
            assert_eq!(
                score(&scene.server, "#any"),
                Some(ticks),
                "threads {threads}"
            );
            scene.server.shut_down();
        }
    });
}

/// 两个岛合并时，一边还没跑、另一边已经跑过的计划事件批次（混合驱动下落后的岛在开头落地时
/// 才收到批次，同一刻收包阶段挂票就可能把它并进家岛）：合并以后只该补上没跑过的那一边——
/// 它的实体各一次、上下文无关的写不再留（它不是主岛），而不是让合起来的岛整个再跑一遍。
///
/// When two islands merge while one has not yet run a batch of scheduled events the
/// other already ran (under the hybrid drive a lagging island receives the batch only
/// when it lands at the start of a tick, and tickets in that tick's inbound phase may
/// merge it into home): after the merge only the side that had not run it may catch up —
/// once for each of its entities, without keeping the context-free writes (it is not the
/// primary island) — rather than the merged island running it all over again.
#[test]
fn a_merge_runs_a_pending_batch_only_for_the_side_that_had_not_run_it() {
    merge_runs_a_pending_batch_once(false);
}

/// 同上，混合驱动 + 计算池 + Director 线程（服务端配置的缺省 `director_mode = thread`）。
///
/// The same under the hybrid drive with a compute pool and the Director thread (the
/// server configuration's default `director_mode = thread`).
#[test]
fn a_merge_runs_a_pending_batch_once_with_the_director_thread() {
    merge_runs_a_pending_batch_once(true);
}

fn merge_runs_a_pending_batch_once(director: bool) {
    use super::island_split_tests::{set_up, with_stack};
    use mc_bamboo_world::director::HOME_REGION;
    with_stack(move || {
        let root = std::env::temp_dir().join(format!(
            "bamboo-merge-batch-{}-{director}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let mut scene = if director {
            set_up(
                3,
                Harness::new_islands_hybrid_with_save(2, &root, 4, 4, true),
            )
        } else {
            set_up(3, Harness::new_islands(2, 0))
        };
        for _ in 0..3 {
            scene.server.tick();
        }
        scene.server.world.settle_islands();
        assert!(scene.server.world.islands.several(), "场景要有好几个岛");
        console(&mut scene.server, "scoreboard objectives add x dummy");
        install(
            &mut scene.server,
            &[(
                "a:later",
                "scoreboard players add #later x 1\n\
                 execute as @a run scoreboard players add #later_seen x 1",
            )],
            &[],
        );
        let functions: std::sync::Arc<[_]> = std::sync::Arc::from([std::sync::Arc::clone(
            scene
                .server
                .global()
                .packs
                .data
                .functions
                .function("a:later")
                .expect("刚装上"),
        )]);
        // 家岛（和别的岛）已经跑过这一批；只有这个岛还没跑。
        // Home (and the other islands) already ran this batch; only this island has not.
        let world = &mut scene.server.world;
        let lagging = *world
            .islands
            .ids()
            .iter()
            .find(|&&id| {
                id != HOME_REGION
                    && !world
                        .islands
                        .get(id)
                        .expect("在表里")
                        .region
                        .players
                        .is_empty()
            })
            .expect("有一个不是家岛、有玩家的岛");
        let region = &mut world.islands.get_mut(lagging).expect("在表里").region;
        let lagging_players = region.players.len() as i32;
        region.due_functions.push(crate::datapack::DueBatch {
            seq: u64::MAX,
            functions,
        });
        let partition = world.master.host.partition_mut().expect("多岛开着");
        let ids = partition.island_ids();
        for &id in &ids[1..] {
            assert!(partition.force_merge(ids[0], id), "并进岛 {}", ids[0]);
        }
        world.master.host.take_partition_ops();
        world.settle_islands();
        assert_eq!(world.islands.len(), 1, "全部并成了一个岛");
        scene.server.tick();
        scene.server.tick();
        assert_eq!(
            score(&scene.server, "#later"),
            None,
            "上下文无关的写只算主岛那一份"
        );
        assert_eq!(score(&scene.server, "#later_seen"), Some(lagging_players));
        scene.server.shut_down();
        let _ = std::fs::remove_dir_all(&root);
    });
}

#[test]
fn freeze_and_step_latch_before_functions_and_advance_exactly_five_ticks() {
    let dir = WorldDir::new("freeze-step");
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    console(&mut server, "tick freeze");
    let before = server.global().time().0;
    assert_eq!(score(&server, "#ticks"), Some(1));
    console(&mut server, "tick step 5");
    for n in 1..=7 {
        server.tick();
        assert_eq!(score(&server, "#ticks"), Some(1 + n.min(5)));
        assert_eq!(server.global().time().0, before + i64::from(n.min(5)));
    }
    console(&mut server, "tick unfreeze");
    assert_eq!(score(&server, "#ticks"), Some(6));
    server.tick();
    assert_eq!(score(&server, "#ticks"), Some(7));
    server.shut_down();
}

#[test]
fn empty_pause_keeps_console_live_and_resumes_on_join() {
    let dir = WorldDir::new("empty-pause");
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    server
        .world
        .master
        .global
        .properties
        .pause_when_empty_seconds = 1;
    for _ in 0..24 {
        server.tick();
    }
    assert_eq!(score(&server, "#ticks"), Some(19));
    assert_eq!(server.global().server_ticks(), 19);
    let director = server.world.master.director_tick;
    console(&mut server, "scoreboard players set #console x 12");
    console(&mut server, "save-all flush");
    server.tick();
    assert!(server.world.master.pending_save_success.is_empty());
    assert_eq!(score(&server, "#console"), Some(12));
    assert_eq!(server.world.master.director_tick, director);
    let _client = server.join("Returning");
    server.tick();
    assert_eq!(score(&server, "#ticks"), Some(20));
    assert_eq!(server.world.master.director_tick, director + 1);
    server.shut_down();
}
