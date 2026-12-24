//! 数据包和函数接在真实的世界循环上：开服加载、函数阶段、计划事件、存档里的启用列表。
//!
//! Data packs and functions on the real world loop: the startup load, the function
//! phase, scheduled events and the enabled list in the save.

use std::path::{Path, PathBuf};

use mc_bamboo_data::blocks;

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

/// 多岛时 `#tick` 里没有按实体分叉、直接选实体的写（`scoreboard players … @e[…]`、
/// `team join … @e[…]`、`execute store … score @e[…]`）由每个岛各写自己的实体：合起来每个
/// 实体正好一次，家岛上一个都没有也一样。写给谁按跑到那一行时选中的算，同一个函数后面的行
/// 去掉标签不影响。没有选实体的写（`#ticks`）和只该选中一名玩家的（`@p`）仍只有一份。首领不在
/// 家岛上时，`execute store … run data get entity @e[tag=boss,limit=1]` 存下的是它那个岛读到的。
/// 只有主控才知道结果的（`time query`），别的岛不拿占位的 1 盖掉自己读得到的值。命令方块只在一个
/// 岛上，它的 `@e` 里仍有全服的玩家。
///
/// With several islands, writes in `#tick` that select entities directly, without a fork over
/// entities (`scoreboard players … @e[…]`, `team join … @e[…]`, `execute store … score
/// @e[…]`), are made by each island for its own entities: together every entity gets exactly
/// one, home having none of them or not. Who gets the write is settled when that line runs; a
/// later line of the same function taking the tag away changes nothing. A write that selects
/// no entity (`#ticks`) and one meant for a single player (`@p`) still happen once. With the
/// boss away from home, `execute store … run data get entity @e[tag=boss,limit=1]` keeps what
/// the boss's island read. Where only the master knows the result (`time query`), the other
/// islands do not cover the value they can read with a placeholder of 1. A command block is on
/// one island only, and its `@e` still includes every player of the server.
#[test]
fn entities_selected_without_a_fork_are_written_on_every_island() {
    use super::island_split_tests::{Y, at, set_up, with_stack};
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
            for line in [
                "scoreboard objectives add x dummy",
                "scoreboard objectives add once dummy",
                "scoreboard objectives add stored dummy",
                "scoreboard objectives add near dummy",
                "scoreboard objectives add copied dummy",
                "scoreboard objectives add lit dummy",
                "scoreboard objectives add block dummy",
                "scoreboard players set #five x 5",
                "team add herd",
            ] {
                console(&mut scene.server, line);
            }
            // 牛只在第 1、2 组的岛上，家岛一头都没有。
            // Cows on the islands of groups 1 and 2 only; home has none.
            for (group, x, tag) in [(1, 3, "calf"), (2, 4, "boss"), (1, 5, "calf")] {
                let pos = at(scene.centers[group], x, Y + 1, 3);
                let line = format!(
                    "summon minecraft:cow {} {} {} {{Tags:[\"herd\",\"fresh\",\"{tag}\"],NoAI:1b}}",
                    pos.x, pos.y, pos.z
                );
                console(&mut scene.server, &line);
            }
            let pos = at(scene.centers[1], 7, Y + 1, 3);
            console(
                &mut scene.server,
                &format!(
                    "setblock {} {} {} minecraft:repeating_command_block{{auto:1b,Command:\"scoreboard players add @e block 1\"}}",
                    pos.x, pos.y, pos.z
                ),
            );
            let cows = cow_names(&scene.server);
            assert_eq!(cows.len(), 3, "threads {threads}");
            install(
                &mut scene.server,
                &[(
                    "a:tick",
                    "scoreboard players add #ticks x 1\n\
                     scoreboard players add @e[type=cow,tag=herd] x 1\n\
                     scoreboard players set @e[tag=fresh] once 7\n\
                     team join herd @e[tag=fresh]\n\
                     tag @e[tag=fresh] remove fresh\n\
                     execute store result score @e[type=cow] stored run scoreboard players get #five x\n\
                     scoreboard players set #sum x 0\n\
                     scoreboard players operation #sum x += @e[type=cow,tag=herd] x\n\
                     scoreboard players add @p near 1\n\
                     scoreboard players operation @a copied = @e[type=cow,tag=herd,limit=1] x\n\
                     execute store result score #health x run data get entity @e[tag=boss,limit=1] Health\n\
                     execute store result score #day x run time query gametime\n\
                     execute as @a if score #day x matches 2.. run scoreboard players add @s lit 1",
                )],
                &[("minecraft:tick", &["a:tick"])],
            );
            for _ in 0..4 {
                scene.server.tick();
            }
            assert!(scene.server.world.islands.several());
            assert_eq!(score(&scene.server, "#ticks"), Some(4), "threads {threads}");
            let global = scene.server.global();
            let board = global.scoreboard();
            for cow in &cows {
                let of = |objective: &str| board.score_value(cow, objective);
                assert_eq!(of("x"), Some(4), "threads {threads}");
                assert_eq!(of("once"), Some(7), "threads {threads}");
                assert_eq!(of("stored"), Some(5), "threads {threads}");
                assert_eq!(board.team_of(cow), Some("herd"), "threads {threads}");
            }
            assert_eq!(
                board.score_value("#sum", "x"),
                Some(12),
                "threads {threads}"
            );
            assert_eq!(
                board.score_value("#health", "x"),
                Some(10),
                "threads {threads}"
            );
            let players: Vec<String> = scene
                .server
                .world
                .islands
                .iter()
                .flat_map(|island| island.region.players.values())
                .map(|player| player.name.clone())
                .collect();
            assert_eq!(players.len(), scene.clients.len());
            let near: i32 = players
                .iter()
                .filter_map(|name| board.score_value(name, "near"))
                .sum();
            assert_eq!(near, 4, "threads {threads}：`@p` 每刻一名");
            for name in &players {
                assert!(
                    board.score_value(name, "copied").is_some(),
                    "threads {threads}, {name}"
                );
                assert!(
                    board
                        .score_value(name, "block")
                        .is_some_and(|times| times >= 3),
                    "threads {threads}, {name}"
                );
                // 第一刻还没有人存过时间，后面三刻每刻一次。
                // Nobody has stored the time in the first tick; once in each of the next three.
                assert_eq!(
                    board.score_value(name, "lit"),
                    Some(3),
                    "threads {threads}, {name}"
                );
            }
            scene.server.shut_down();
        }
    });
}

/// 家岛上一名玩家都没有时，`#tick` 里的 `scoreboard players add @a`、`execute store … score @a`
/// 和家岛的命令方块里的同一条命令照样写给别的岛上的每名玩家。
///
/// With no player on home, `scoreboard players add @a` and `execute store … score @a` in
/// `#tick`, and the same line in a command block on home, still write every player of the other
/// islands.
#[test]
fn players_elsewhere_are_written_when_home_has_none() {
    use super::island_split_tests::{Y, at, set_up, with_stack};
    use mc_bamboo_world::director::HOME_REGION;
    with_stack(|| {
        for threads in [0, 2] {
            let mut scene = set_up(3, Harness::new_islands(2, threads));
            for _ in 0..3 {
                scene.server.tick();
            }
            let to = scene.centers[1];
            for (group, client) in &scene.clients {
                if *group == 0 {
                    let (x, z) = (f64::from(to.x * 16), f64::from(to.z * 16));
                    scene.server.move_to(client, x + 5.5, z + 5.5);
                }
            }
            console(&mut scene.server, "forceload add 0 0");
            console(&mut scene.server, "scoreboard objectives add x dummy");
            console(&mut scene.server, "scoreboard objectives add block dummy");
            console(&mut scene.server, "scoreboard objectives add stored dummy");
            for _ in 0..3 {
                scene.server.tick();
            }
            scene.server.world.settle_islands();
            assert!(
                scene.server.world.islands.several(),
                "threads {threads}：场景要有好几个岛"
            );
            let home = scene.server.world.islands.get(HOME_REGION).expect("停放着");
            assert!(home.region.players.is_empty(), "threads {threads}");
            install(
                &mut scene.server,
                &[(
                    "a:tick",
                    "scoreboard players add #ticks x 1\n\
                     scoreboard players add @a x 1\n\
                     execute store result score @a stored run scoreboard players get #ticks x",
                )],
                &[("minecraft:tick", &["a:tick"])],
            );
            let pos = at(scene.centers[0], 3, Y + 1, 3);
            console(
                &mut scene.server,
                &format!(
                    "setblock {} {} {} minecraft:repeating_command_block{{auto:1b,Command:\"scoreboard players add @a block 1\"}}",
                    pos.x, pos.y, pos.z
                ),
            );
            for _ in 0..4 {
                scene.server.tick();
            }
            assert!(scene.server.world.islands.several());
            let ticks = score(&scene.server, "#ticks");
            assert_eq!(ticks, Some(5), "threads {threads}");
            // 命令方块记下的是主控的结果。 / The command block records the master's result.
            console(
                &mut scene.server,
                &format!(
                    "execute store result score #success x run data get block {} {} {} SuccessCount",
                    pos.x, pos.y, pos.z
                ),
            );
            assert_eq!(
                score(&scene.server, "#success"),
                Some(1),
                "threads {threads}"
            );
            let ticks = ticks.map(|ticks| ticks + 1);
            let global = scene.server.global();
            let board = global.scoreboard();
            let players: Vec<String> = scene
                .server
                .world
                .islands
                .iter()
                .flat_map(|island| island.region.players.values())
                .map(|player| player.name.clone())
                .collect();
            assert_eq!(players.len(), scene.clients.len());
            for name in &players {
                assert_eq!(
                    board.score_value(name, "x"),
                    ticks,
                    "threads {threads}, {name}"
                );
                let stored = board.score_value(name, "stored");
                assert_eq!(stored, ticks, "threads {threads}, {name}");
                assert!(
                    board
                        .score_value(name, "block")
                        .is_some_and(|times| times >= 3),
                    "threads {threads}, {name}"
                );
            }
            scene.server.shut_down();
        }
    });
}

/// 各岛上每头牛的计分板名字。 / The scoreboard name of every cow on every island.
fn cow_names(server: &Harness) -> Vec<String> {
    let mut out = Vec::new();
    for island in server.world.islands.iter() {
        let entities = &island.region.entities;
        for public in entities.iter_public() {
            if public.kind.entity_type() == mc_bamboo_data::registries::entity_type::COW
                && let Some(row) = entities
                    .row_of(public.uid)
                    .and_then(|row| entities.row_at(row))
            {
                let uuid = mc_bamboo_blocks::archive::entity::entity_uuid_of(row);
                out.push(uuid::Uuid::from_bytes(uuid).to_string());
            }
        }
    }
    out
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

/// 给世界目录加一个改标签的包：方块标签 `test:shiny`、木镐挖不出掉落的方块
/// （`#minecraft:incorrect_for_wooden_tool` 里加一个）、附魔台能出的附魔（整个换掉），
/// 再加一条每刻跑的函数：探测位置的方块在 `#test:shiny` 里就给 `#shiny` 加一。
///
/// Add a pack that changes tags to a world directory: the block tag `test:shiny`, a block a
/// wooden pickaxe gets no drops from (one more entry of
/// `#minecraft:incorrect_for_wooden_tool`) and what the enchanting table offers (replaced
/// whole), plus a function run every tick: `#shiny` grows by one when the probed block is
/// in `#test:shiny`.
fn tag_pack(dir: &WorldDir, shiny: &str, no_wooden_drops: &str, table: &str) {
    dir.write(
        "datapacks/probe/pack.mcmeta",
        r#"{"pack": {"description": "probe", "min_format": 121, "max_format": 121}}"#,
    );
    dir.write(
        "datapacks/probe/data/test/tags/block/shiny.json",
        &format!(r#"{{"values": ["{shiny}"]}}"#),
    );
    dir.write(
        "datapacks/probe/data/minecraft/tags/block/incorrect_for_wooden_tool.json",
        &format!(r#"{{"values": ["{no_wooden_drops}"]}}"#),
    );
    // 沙子把 `#fire` 里的方块当成可以落进去的（`FallingBlock.isFree`）。
    // Sand treats a block in `#fire` as one it can fall into (`FallingBlock.isFree`).
    dir.write(
        "datapacks/probe/data/minecraft/tags/block/fire.json",
        &format!(r#"{{"values": ["{shiny}"]}}"#),
    );
    dir.write(
        "datapacks/probe/data/minecraft/tags/enchantment/in_enchanting_table.json",
        &format!(r#"{{"replace": true, "values": ["{table}"]}}"#),
    );
    dir.write(
        "datapacks/probe/data/minecraft/tags/function/tick.json",
        r#"{"values": ["probe:tick"]}"#,
    );
    dir.write(
        "datapacks/probe/data/probe/function/tick.mcfunction",
        "execute if block 8 200 8 #test:shiny run scoreboard players add #shiny x 1\n",
    );
}

/// 当前线程绑着的那个世界里，拿木镐挖石头有没有掉落（官方 `Tool.isCorrectForDrops`，
/// 玩家挖方块时掉不掉东西就看它）。
///
/// Whether mining stone with a wooden pickaxe drops anything in the world bound to the
/// current thread (official `Tool.isCorrectForDrops`, the gate of a player's block drops).
fn wooden_pickaxe_drops_stone() -> bool {
    let stone = mc_bamboo_data::tag_set::registry_entry_ids("minecraft:block")
        .expect("方块有名字表")["minecraft:stone"];
    let state = mc_bamboo_data::blocks::BLOCKS[stone as usize].default_state;
    mc_bamboo_blocks::mining::is_correct_for_drops(state, mc_bamboo_data::items::WOODEN_PICKAXE)
}

/// 当前线程绑着的那个世界里，附魔台给钻石镐选出的全部附魔（几个种子并起来）。
///
/// Every enchantment the enchanting table selects for a diamond pickaxe in the world bound
/// to the current thread (several seeds together).
fn table_offers() -> std::collections::BTreeSet<i32> {
    let pickaxe =
        mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::DIAMOND_PICKAXE, 1);
    (0..16)
        .flat_map(|seed| crate::menu::enchanting_selection_for_tests(seed, &pickaxe, 30))
        .collect()
}

fn enchantment(name: &str) -> i32 {
    mc_bamboo_data::tag_set::registry_entry_ids("minecraft:enchantment").expect("附魔有名字表")
        [name]
}

/// 存盘时区块在计算线程上编码：箱子里那幅画的变种要照这个世界的表写成键。包加的
/// `probe:aaa` 排在表的最前面，没绑这个世界的线程会把编号 0 写成核心表的第一幅画
/// （调试构建里直接 panic，这一次存盘失败）。
///
/// A save encodes chunks on the compute threads, where the variant of a painting in a chest
/// must be written as the key from this world's table. The pack's `probe:aaa` sorts first,
/// so a thread not bound to this world would write id 0 as the first core painting (and
/// panics in a debug build, failing that save).
#[test]
fn a_saved_painting_item_keeps_the_key_of_its_world() {
    use std::time::{Duration, Instant};

    use mc_bamboo_core::{ChunkPos, DimId};
    use mc_bamboo_storage::anvil::{RegionCompression, RegionPos, open_region};

    let dir = WorldDir::new("saved-painting-key");
    dir.write(
        "datapacks/paint/pack.mcmeta",
        r#"{"pack": {"description": "paint", "min_format": 121, "max_format": 121}}"#,
    );
    dir.write(
        "datapacks/paint/data/probe/painting_variant/aaa.json",
        r#"{"width": 3, "height": 1, "asset_id": "probe:added"}"#,
    );
    let chunk = ChunkPos::new(0, 0);
    let mut server = Harness::new_loaded_with_save_threads_and_drive(
        2,
        dir.root(),
        2,
        crate::island::IslandDrive::Lockstep,
    );
    server.ensure_loaded(&[chunk]);
    console(&mut server, "setblock 3 -55 3 minecraft:chest");
    console(
        &mut server,
        r#"data merge block 3 -55 3 {Items:[{Slot:0b,id:"minecraft:painting",count:1,components:{"minecraft:painting/variant":"probe:aaa"}}]}"#,
    );
    // 撤掉强加载票，区块卸载时交给计算线程编码、存盘。不用 `/save-all`，也不等关服：那两条路
    // 是世界线程自己编码的，这里要的是计算线程编出来的那份。
    // Drop the forced ticket: an unloading chunk is encoded by a compute thread and saved.
    // Neither `/save-all` nor the shutdown will do, as there the world thread encodes
    // itself, and this wants the bytes a compute thread produced.
    server.apply_ticket_for_test(mc_bamboo_world::director::TicketOp::Forced {
        pos: chunk,
        forced: false,
    });
    let holds = |bytes: &[u8], key: &[u8]| bytes.windows(key.len()).any(|window| window == key);
    let region_dir =
        mc_bamboo_storage::world_dir::WorldDir::new(dir.root()).region_dir(DimId::Overworld);
    let region = RegionPos::of(chunk);
    let deadline = Instant::now() + Duration::from_secs(30);
    let saved = loop {
        // 文件正在写的时候可能读到半截，读不出来就下一轮再读。
        // A read can catch the file mid-write; whatever fails is retried next round.
        let saved = region_dir
            .join(region.file_name())
            .exists()
            .then(|| open_region(&region_dir, region, RegionCompression::Zlib).ok())
            .flatten()
            .and_then(|mut file| file.read(chunk, 64 << 20).ok().flatten())
            .filter(|bytes| holds(bytes, b"minecraft:painting/variant"));
        if let Some(saved) = saved {
            break saved;
        }
        assert!(Instant::now() < deadline, "计算线程没把装着画的箱子存下来");
        server.tick();
        std::thread::sleep(Duration::from_millis(1));
    };
    assert!(holds(&saved, b"probe:aaa"), "变种写成了这个世界的键");

    // 再加载回来：区块在计算线程上解码，键要照这个世界的表解析回编号，再存还是这个键。
    // Load it back: the chunk is decoded on a compute thread, where the key must resolve
    // through this world's table, and saving it again writes the same key.
    while server.world.islands.island_of_chunk(chunk).is_some() {
        assert!(Instant::now() < deadline, "区块没卸载掉");
        server.tick();
    }
    server.ensure_loaded(&[chunk]);
    let reloaded = server
        .world
        .chunk_nbt_unpaced(chunk)
        .expect("区块加载回来了")
        .expect("编得出来");
    assert!(
        format!("{reloaded:?}").contains("probe:aaa"),
        "读回来还是这幅画"
    );
    server.shut_down();
}

/// 让一个玩家进服（模拟距离内的区块才跑方块刻），在玻璃上放一块沙子并排上它的计划刻，
/// 跑一刻，返回沙子那一格现在的方块。
///
/// Join a player (only chunks within simulation distance run block ticks), put sand on
/// glass with its scheduled tick, run one tick and return the block now at the sand's cell.
fn sand_on_glass_after_a_tick(server: &mut Harness) -> u32 {
    use mc_bamboo_core::BlockPos;

    let client = server.join_and_settle("Kitten");
    for _ in 0..20 {
        server.tick();
    }
    client.take_frames();
    let sand = BlockPos::new(3, -55, 3);
    server.set_block(sand.below(), blocks::GLASS);
    server.set_block(sand, blocks::SAND);
    server.world.islands.region.block_ticks.schedule(
        sand,
        mc_bamboo_data::block_id_of_state(blocks::SAND).expect("沙子是方块"),
        1,
        mc_bamboo_blocks::ticks::TickPriority::Normal,
    );
    server.tick();
    server
        .world_region()
        .chunks
        .block(sand)
        .expect("区块已加载")
}

/// 同一个进程里两个世界各装各的包：标签查询、附魔台、掉落各读各的，谁也看不到对方的；
/// 没开世界的线程读到的还是内置的。岛的 tick 线程、计算线程和 Director 线程都开着跑
/// 一遍，哪条线程漏了绑定，调试构建当场 panic。
///
/// Two worlds in one process, each with its own packs: tag queries, the enchanting table
/// and drops read their own world and never the other one, and a thread that opened no
/// world still reads the built-in tags. Run once with island tick threads and once with
/// compute threads and the Director thread: a thread that forgot to bind panics on the spot
/// in a debug build.
#[test]
fn two_worlds_in_one_process_read_their_own_tags() {
    use crate::island::IslandDrive;

    let glass = mc_bamboo_data::tag_set::registry_entry_ids("minecraft:block").expect("方块")["minecraft:glass"];
    let built_in_offers = table_offers();
    assert!(built_in_offers.len() > 1, "{built_in_offers:?}");
    for threaded in [false, true] {
        let name = |world: &str| format!("two-worlds-{world}-{threaded}");
        let (dir_a, dir_b) = (WorldDir::new(&name("a")), WorldDir::new(&name("b")));
        tag_pack(
            &dir_a,
            "minecraft:glass",
            "minecraft:stone",
            "minecraft:unbreaking",
        );
        tag_pack(
            &dir_b,
            "minecraft:bedrock",
            "minecraft:bedrock",
            "minecraft:efficiency",
        );
        let open = |dir: &WorldDir| {
            if threaded {
                Harness::new_loaded_with_save_threads_drive_and_director(
                    2,
                    dir.root(),
                    2,
                    IslandDrive::Detached,
                )
            } else {
                Harness::new_islands_with_save(2, dir.root(), 2)
            }
        };
        let (mut a, mut b) = (open(&dir_a), open(&dir_b));
        let origin = mc_bamboo_core::ChunkPos::new(0, 0);
        for server in [&mut a, &mut b] {
            assert!(server.global().packs.data.tags_overridden());
            server.ensure_loaded(&[origin]);
            console(server, "setblock 8 200 8 minecraft:glass");
        }
        // 两个世界交替着跑几刻。
        // Tick the two worlds in turn.
        for _ in 0..6 {
            a.tick();
            b.tick();
        }
        // 函数在各自世界的 tick 线程上查标签。
        // The functions query tags on the tick threads of their own world.
        assert!(
            score(&a, "#shiny").is_some_and(|hits| hits > 0),
            "{threaded}"
        );
        assert_eq!(score(&b, "#shiny"), None, "{threaded}");
        if threaded {
            // 方块刻在岛线程上跑：玻璃上面的沙子，只在把玻璃放进 `#fire` 的那个世界里掉下去。
            // Block ticks run on the island thread: sand resting on glass falls only in the
            // world whose pack puts glass into `#fire`.
            assert_eq!(sand_on_glass_after_a_tick(&mut a), blocks::AIR);
            assert_eq!(sand_on_glass_after_a_tick(&mut b), blocks::SAND);
        }
        // 在这条线程上轮流绑两个世界：数字标签查询、掉落和附魔台各读各的。
        // Bind the two worlds in turn on this thread: numeric tag queries, drops and the
        // enchanting table follow the bound world.
        for (server, shiny, offer) in [
            (&a, true, "minecraft:unbreaking"),
            (&b, false, "minecraft:efficiency"),
        ] {
            let _bound = server.world.bind_data();
            assert_eq!(wooden_pickaxe_drops_stone(), !shiny, "{threaded}");
            assert_eq!(
                mc_bamboo_data::in_tag("minecraft:block", "test:shiny", glass),
                shiny,
                "{threaded}"
            );
            assert_eq!(
                table_offers(),
                [enchantment(offer)].into_iter().collect(),
                "{threaded}"
            );
        }
        // 没绑世界的时候这条线程读内置的：没有包里的标签，附魔台照内置标签选。
        // With no world bound this thread reads the built-in tags: no pack tag, and the
        // enchanting table selects by the built-in tag.
        assert!(!mc_bamboo_data::in_tag(
            "minecraft:block",
            "test:shiny",
            glass
        ));
        assert_eq!(table_offers(), built_in_offers);
        assert!(wooden_pickaxe_drops_stone());
        a.shut_down();
        b.shut_down();
    }
}

#[test]
fn bundled_function_is_listed_until_the_disabled_plugin_disappears_on_reload() {
    use super::{World, WorldConfig, secure_chat};
    use mc_bamboo_plugin::{Loader, abi};
    unsafe extern "C" fn load(_: *const abi::HostTable, _: *const abi::LoadInfo) -> abi::Status {
        abi::Status::OK
    }
    extern "C" fn fail_enable() -> abi::Status {
        abi::Status::REFUSED
    }
    extern "C" fn disable() -> abi::Status {
        abi::Status::OK
    }
    let dir = WorldDir::new("bundled-function");
    let descriptor = abi::PluginDescriptor {
        size: size_of::<abi::PluginDescriptor>() as u32,
        abi_major: abi::ABI_MAJOR,
        abi_minor: abi::ABI_MINOR,
        on_load: Some(load),
        on_enable: Some(fail_enable),
        on_disable: Some(disable),
    };
    let mut loader = Loader::default();
    let example = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/mc-bamboo-plugin-example/examples/network");
    unsafe { loader.register("network", &example, &descriptor).unwrap() };
    let (inbox, receiver) = crate::inbound::channel();
    let world = World::build(
        WorldConfig {
            view_distance: 2,
            world_dir: Some(dir.root().to_owned()),
            ..Default::default()
        },
        receiver,
        secure_chat::empty_keys(),
        None,
        false,
        loader.freeze(),
    );
    let mut h = Harness::from_world(world, inbox);
    let packs = &h.global().packs;
    assert_eq!(
        packs.repository.selected(),
        &["vanilla", "file/counter", "plugin/network"]
    );
    assert!(packs.data.functions.function("network:hello").is_some());
    let (send, receive) = std::sync::mpsc::channel();
    h.inbox_sender()
        .send(Inbound::RconCommand(
            "datapack list enabled".into(),
            Box::new(move |text| {
                send.send(text).unwrap();
            }),
        ))
        .unwrap();
    h.tick();
    assert!(receive.try_recv().unwrap().contains("plugin/network"));
    console(&mut h, "reload");
    tick_until_reloaded(&mut h);
    assert_eq!(
        h.global().packs.repository.selected(),
        &["vanilla", "file/counter"]
    );
    assert!(
        h.global()
            .packs
            .data
            .functions
            .function("network:hello")
            .is_none()
    );
    h.shut_down();
}

#[test]
fn generation_packs_freeze_across_reload_and_isolate_same_seed_worlds() {
    use crate::{
        WorldConfig,
        world_options::{LevelType, WorldGenConfig},
        worldgen,
    };
    use mc_bamboo_worldgen::settings::{RouterOutput, SeededRouter};
    use std::sync::Arc;

    let low = WorldDir::new("low-sea");
    let high = WorldDir::new("high-sea");
    let write = |dir: &WorldDir, level: i32| {
        let raw: serde_json::Value =
            serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).unwrap();
        let mut settings = raw["noise_settings"]["minecraft:overworld"].clone();
        settings["sea_level"] = level.into();
        settings["spawn_target"] = serde_json::json!([]);
        settings["disable_mob_generation"] = true.into();
        settings.as_object_mut().unwrap().remove("aquifers");
        settings["noise_router"]["final_density"] = "probe:empty".into();
        dir.write(
            "datapacks/counter/data/minecraft/worldgen/noise_settings/overworld.json",
            &settings.to_string(),
        );
        dir.write(
            "datapacks/counter/data/probe/worldgen/density_function/empty.json",
            r#"{"type":"minecraft:constant","value":-1}"#,
        );
        dir.write(
            "datapacks/counter/data/minecraft/worldgen/noise/temperature.json",
            r#"{"base_octave":-10,"octave_count":1,"amplitude_modifiers":[0]}"#,
        );
    };
    let open = |dir: &WorldDir| {
        Harness::from_config(
            WorldConfig {
                world_dir: Some(dir.root().to_owned()),
                view_distance: 2,
                warm_up_worldgen: false,
                world_gen: WorldGenConfig {
                    seed: 1234,
                    level_type: LevelType::Normal,
                    generate_structures: false,
                    ..Default::default()
                },
                ..Default::default()
            },
            true,
        )
    };
    let sample = |server: &Harness, level: i32| {
        let config = &server.global().world_gen;
        assert_eq!(config.seed, 1234);
        assert_eq!(config.sea_level(), level);
        worldgen::with_generator(config, |generator| {
            assert!(generator.disable_mob_generation());
            let mut router = SeededRouter::new(generator.settings(), config.seed);
            assert_eq!(router.sample(RouterOutput::Temperature, 33, 80, -20), 0.0);
            assert_eq!(router.sample(RouterOutput::FinalDensity, 33, 80, -20), -1.0);
            let layers = generator.noise(0, 0)?;
            let y = (level - generator.level_min_y()) as usize;
            assert_eq!(layers[y - 1][0], mc_bamboo_data::state_cell(blocks::WATER));
            assert_eq!(layers[y][0], mc_bamboo_data::state_cell(blocks::AIR));
            Ok(())
        })
        .unwrap();
        worldgen::cached_generate_chunk(config, 0, 0).unwrap()
    };
    write(&low, 63);
    write(&high, 91);
    let mut a = open(&low);
    let mut b = open(&high);
    let before = sample(&a, 63);
    let after = sample(&b, 91);
    assert_ne!(before.blocks, after.blocks);
    let old = Arc::downgrade(a.global().world_gen.generation.as_ref().unwrap());
    write(&low, 91);
    console(&mut a, "reload");
    tick_until_reloaded(&mut a);
    assert!(Arc::ptr_eq(&before, &sample(&a, 63)));
    assert!(Arc::ptr_eq(&after, &sample(&b, 91)));
    a.shut_down();
    drop(a);
    assert!(old.upgrade().is_none());
    let mut reopened = open(&low);
    assert_eq!(sample(&reopened, 91).blocks, after.blocks);
    assert!(!Arc::ptr_eq(&sample(&reopened, 91), &after));
    reopened.shut_down();
    b.shut_down();
}

/// 管理界面发的命令拿得到自己的输出：别的命令的不混进来，`save-all` 等到真的落盘。
///
/// A command from an admin UI gets its own output back, without that of others, and `save-all`
/// waits until the world is on disk.
#[test]
fn a_console_request_is_answered_with_its_own_output() {
    let dir = WorldDir::new("console-request");
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    let (send, answers) = std::sync::mpsc::channel();
    let ask = |server: &Harness, line: &str| {
        let send = send.clone();
        let reply = move |answer| send.send(answer).unwrap();
        let request = Inbound::ConsoleRequest(line.to_owned(), Box::new(reply));
        server.inbox_sender().send(request).unwrap();
    };
    let wait = |server: &mut Harness| {
        for _ in 0..2000 {
            server.tick();
            if let Ok(answer) = answers.try_recv() {
                return answer;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("没有回话");
    };
    let inbox = server.inbox_sender();
    let typed = |line: &str| {
        let line = Inbound::ConsoleCommand(line.to_owned());
        inbox.send(line).unwrap();
    };
    typed("difficulty hard");
    ask(&server, "/time set 1000");
    typed("difficulty easy");
    let answer = wait(&mut server);
    assert!(!answer.failed);
    assert_eq!(answer.output.len(), 1, "{answer:?}");
    assert!(answer.output[0].contains("1000"), "{answer:?}");

    ask(&server, "time sett 5");
    let answer = wait(&mut server);
    assert!(answer.failed);
    assert!(
        answer.output.last().unwrap().ends_with("<--[HERE]"),
        "{answer:?}"
    );
    // 说话不是回给控制台的反馈。 / Speech is no feedback to the console.
    ask(&server, "say hello");
    assert_eq!(wait(&mut server), crate::ConsoleAnswer::default());

    // 终端里敲的那次不占别人的结果。 / One typed in the terminal takes nobody else's answer.
    typed("save-all");
    ask(&server, "save-all");
    ask(&server, "save-all flush");
    ask(&server, "time query gametime");
    let quick = wait(&mut server);
    assert!(quick.output[0].starts_with("The game time is"), "{quick:?}");
    for _ in 0..2 {
        let saved = wait(&mut server);
        assert!(!saved.failed);
        assert_eq!(saved.output.len(), 2, "{saved:?}");
        assert_eq!(saved.output[1], "Saved the game");
    }

    // 要等区块的，等到真的有了结果才回话，成没成都不能猜。
    // One that waits for chunks is answered once it is known how it went.
    let _kitten = server.join_and_settle("Kitten");
    ask(&server, "spreadplayers 4000 4000 0 8 false Kitten");
    let answer = wait(&mut server);
    assert!(!answer.failed && answer.output.len() == 1, "{answer:?}");
    assert!(answer.output[0].starts_with("Spread 1"), "{answer:?}");
    ask(
        &server,
        "spreadplayers 8000 8000 0 8 under -64 false Kitten",
    );
    let answer = wait(&mut server);
    assert!(answer.failed, "{answer:?}");
    assert!(answer.output[0].starts_with("Could not"), "{answer:?}");
    server.shut_down();
}

/// 多岛时 `#tick` 里先记分、再把记过分的掉落物清掉（捡金币的小游戏）：主控落地时东西已经不在
/// 岛上了，分数照样要加上。经选择器和经 `execute as` 都一样。
///
/// With several islands, `#tick` scores dropped items and then clears them (a coin game): the
/// items are gone by the time the master lands the writes and must still count, whether the
/// command selects them itself or runs `as` them.
#[test]
fn items_scored_then_killed_in_one_function_still_count() {
    use super::island_split_tests::{Y, at, set_up, with_stack};
    with_stack(|| {
        for threads in [0, 2] {
            let mut scene = set_up(3, Harness::new_islands(2, threads));
            for _ in 0..3 {
                scene.server.tick();
            }
            scene.server.world.settle_islands();
            assert!(scene.server.world.islands.several());
            assert_eq!(scene.server.world.hybrid(), threads != 0);
            console(&mut scene.server, "scoreboard objectives add x dummy");
            for (group, x) in [(0, 3), (1, 3), (1, 5), (2, 4)] {
                let pos = at(scene.centers[group], x, Y + 1, 3);
                let line = format!(
                    "summon minecraft:item {} {} {} {{Item:{{id:\"minecraft:gold_nugget\",count:{x}}},PickupDelay:32767s,Tags:[\"coin\"]}}",
                    pos.x, pos.y, pos.z
                );
                console(&mut scene.server, &line);
            }
            install(
                &mut scene.server,
                &[(
                    "a:tick",
                    "scoreboard players set @e[tag=coin] x 5\n\
                     scoreboard players operation #picked x += @e[tag=coin] x\n\
                     execute as @e[tag=coin] run scoreboard players operation #forked x += @s x\n\
                     execute as @e[tag=coin] store result score @s x run data get entity @s Item.count\n\
                     execute as @e[tag=coin] run scoreboard players operation #counted x += @s x\n\
                     execute as @e[tag=coin] run scoreboard players add #each x 1\n\
                     kill @e[tag=coin]",
                )],
                &[("minecraft:tick", &["a:tick"])],
            );
            for _ in 0..3 {
                scene.server.tick();
            }
            let read = |name| score(&scene.server, name);
            assert_eq!(
                ["#each", "#picked", "#forked", "#counted"].map(read),
                [Some(4), Some(20), Some(20), Some(15)],
                "threads {threads}"
            );
            // 清掉的东西不留分数。 / Nothing cleared keeps a score.
            assert_eq!(
                scene.server.global().scoreboard().tracked_players().len(),
                4,
                "threads {threads}"
            );
            scene.server.shut_down();
        }
    });
}
