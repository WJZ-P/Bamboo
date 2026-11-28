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
struct WorldDir(PathBuf);

impl WorldDir {
    fn new(name: &str) -> Self {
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

    fn write(&self, relative: &str, text: &str) {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().expect("有上级目录")).expect("目录建得出来");
        std::fs::write(path, text).expect("文件写得进去");
    }

    fn root(&self) -> &Path {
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
