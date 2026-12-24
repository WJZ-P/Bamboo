//! 函数、`/return`、`/schedule`、`/datapack`、`/reload` 在游戏里的行为。
//!
//! How functions, `/return`, `/schedule`, `/datapack` and `/reload` behave in the game.

use std::sync::{Arc, Mutex};

use mc_bamboo_core::Vec3;
use mc_bamboo_datapack::PackConfig;
use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
use mc_bamboo_world::flat;
use uuid::Uuid;

use super::{DataGeneration, PackState, library::FunctionLibrary};
use crate::{
    command::on_command,
    global::Global,
    inbound::{PlayerId, PlayerSink},
    outgoing::Outgoing,
    player::Player,
    region::Region,
};

#[derive(Default, Clone)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl PlayerSink for Sink {
    fn send(&mut self, frames: Outgoing) -> bool {
        self.0
            .lock()
            .expect("测试输出锁不该中毒")
            .extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {}
}

impl Sink {
    /// 到现在为止发给玩家的字节里某段文本出现了几次；翻译键原样写在系统消息的 NBT 里。
    ///
    /// How often a text occurs in the bytes sent to the player so far; translation keys
    /// appear verbatim in the NBT of system messages.
    fn count(&self, needle: &str) -> usize {
        let bytes = self.0.lock().expect("测试输出锁不该中毒").clone();
        String::from_utf8_lossy(&bytes).matches(needle).count()
    }
}

struct Harness {
    global: Global,
    region: Region,
    id: PlayerId,
    sink: Sink,
}

/// 一名等级 2 的玩家、一个计分项 `x`，和给定的函数库。
///
/// One level-2 player, an objective `x`, and the given function library.
fn harness(sources: &[(&str, &str)], tags: &[(&str, &[&str])]) -> Harness {
    let mut region = Region::new(2, 20, false);
    region.global.send_command_feedback = true;
    let id = PlayerId(1);
    let mut player = Player::new(
        id,
        Uuid::from_u128(1),
        "Kitten".to_owned(),
        GameMode::Creative,
        ClientInformation::default(),
        Vec3::new(8.5, f64::from(flat::surface_y() + 1), 8.5),
    );
    player.permission_level = 2;
    player.is_op = true;
    region.insert_player(player);
    let sink = Sink::default();
    region.links.add(id, Box::new(sink.clone()));
    let mut global = Global::default();
    global.packs.data = Arc::new(DataGeneration {
        id: 2,
        functions: FunctionLibrary::from_sources(sources, tags),
        ..Default::default()
    });
    let mut harness = Harness {
        global,
        region,
        id,
        sink,
    };
    harness.run("scoreboard objectives add x dummy");
    harness
}

impl Harness {
    fn run(&mut self, line: &str) {
        on_command(&mut self.global, &mut self.region, self.id, line, None);
    }

    /// 先把攒着的包交给连接层，再数。
    ///
    /// Hand the buffered packets to the connection layer, then count.
    fn count(&mut self, needle: &str) -> usize {
        self.region.links.flush();
        self.sink.count(needle)
    }

    fn score(&self, holder: &str) -> Option<i32> {
        self.global.scoreboard().score_value(holder, "x")
    }
}

#[test]
fn a_function_runs_its_commands_and_nested_calls_depth_first() {
    let mut world = harness(
        &[
            (
                "a:outer",
                "scoreboard players set #v x 1\nfunction a:inner\nscoreboard players add #v x 1",
            ),
            ("a:inner", "scoreboard players operation #v x *= #ten x"),
        ],
        &[],
    );
    world.run("scoreboard players set #ten x 10");
    world.run("function a:outer");
    // 先乘后加是 11；内层排到外层剩下的命令后面的话会是 20。
    // Multiply then add gives 11; running the inner call after the rest would give 20.
    assert_eq!(world.score("#v"), Some(11));
}

#[test]
fn commands_inside_functions_are_silent_but_the_call_itself_reports() {
    let mut world = harness(
        &[
            ("a:quiet", "scoreboard players set #v x 3"),
            ("a:five", "return 5"),
        ],
        &[],
    );
    let before = world.count("commands.scoreboard.players.set.success");
    world.run("function a:quiet");
    assert_eq!(world.score("#v"), Some(3));
    assert_eq!(
        world.count("commands.scoreboard.players.set.success"),
        before,
        "函数里的命令不发成功反馈"
    );
    assert_eq!(world.count("commands.function.scheduled.single"), 1);
    // 没有 `/return` 的函数不报结果；有的报一次。
    // A function without `/return` reports no result; one with it reports once.
    assert_eq!(world.count("commands.function.result"), 0);
    world.run("function a:five");
    assert_eq!(world.count("commands.function.result"), 1);
}

#[test]
fn unknown_functions_and_empty_tags_report_the_official_errors() {
    let mut world = harness(&[("a:f", "return 1")], &[]);
    world.run("function a:missing");
    assert_eq!(world.count("arguments.function.unknown"), 1);
    world.run("function #a:missing");
    assert_eq!(world.count("commands.function.scheduled.no_functions"), 1);
}

#[test]
fn return_drops_the_rest_of_the_function_and_store_takes_the_value() {
    let mut world = harness(
        &[
            (
                "a:early",
                "scoreboard players set #before x 1\nreturn 5\nscoreboard players set #after x 1",
            ),
            ("a:void", "scoreboard players set #void x 1"),
            ("a:fail", "return fail"),
            (
                "a:run",
                "return run scoreboard players set #ran x 7\nscoreboard players set #after x 1",
            ),
        ],
        &[],
    );
    world.run("execute store result score #r x run function a:early");
    assert_eq!(world.score("#before"), Some(1));
    assert_eq!(world.score("#after"), None);
    assert_eq!(world.score("#r"), Some(5));
    // 没有返回值的函数不写 `store`。
    // A function without a return value leaves `store` alone.
    world.run("execute store result score #r x run function a:void");
    assert_eq!(world.score("#void"), Some(1));
    assert_eq!(world.score("#r"), Some(5));
    world.run("execute store success score #r x run function a:fail");
    assert_eq!(world.score("#r"), Some(0));
    world.run("function a:run");
    assert_eq!(world.score("#ran"), Some(7));
    assert_eq!(world.score("#after"), None);
}

#[test]
fn if_function_tests_the_return_value() {
    let mut world = harness(
        &[
            ("a:one", "return 1"),
            ("a:zero", "return 0"),
            ("a:void", "scoreboard players add #calls x 1"),
        ],
        &[("a:both", &["a:void", "a:one"])],
    );
    let cases = [
        ("if function a:one", true),
        ("unless function a:one", false),
        ("if function a:zero", false),
        ("unless function a:zero", true),
        // 没有 `/return` 算失败：返回值按 0。
        // No `/return` counts as failure: the value is 0.
        ("if function a:void", false),
        ("unless function a:void", true),
        // 标签里的函数依次跑，第一个返回的定结果。
        // The functions of a tag run in order and the first to return decides.
        ("if function #a:both", true),
        // 不存在的函数和空标签：这条链到此为止，`unless` 也不继续。
        // A missing function or an empty tag ends the chain, for `unless` too.
        ("if function a:missing", false),
        ("unless function a:missing", false),
        ("unless function #a:missing", false),
    ];
    for (condition, expected) in cases {
        world.run("scoreboard players set #hit x 0");
        world.run(&format!(
            "execute {condition} run scoreboard players set #hit x 1"
        ));
        assert_eq!(
            world.score("#hit"),
            Some(i32::from(expected)),
            "{condition}"
        );
    }
    assert_eq!(world.score("#calls"), Some(3));
}

#[test]
fn deep_recursion_does_not_use_the_thread_stack_and_the_quota_stops_runaways() {
    let mut world = harness(
        &[
            (
                "a:count",
                "scoreboard players add #n x 1\nexecute if score #n x matches ..9999 run function a:count",
            ),
            (
                "a:forever",
                "scoreboard players add #m x 1\nfunction a:forever",
            ),
        ],
        &[],
    );
    world.run("function a:count");
    assert_eq!(world.score("#n"), Some(10_000));
    // 缺省配额 65536：第一次调用 1，之后每一轮 2（一条命令加一次调用）。
    // The default quota is 65536: 1 for the first call, then 2 per round (one command
    // and one call).
    world.run("function a:forever");
    assert_eq!(world.score("#m"), Some(32_768));
    // 配额是每条顶层命令一份：下一条命令照常执行。
    // The quota is per top-level command: the next command runs normally.
    world.run("function a:count");
    assert_eq!(world.score("#n"), Some(10_001));
}

#[test]
fn the_quota_follows_the_game_rule() {
    let mut world = harness(
        &[(
            "a:forever",
            "scoreboard players add #m x 1\nfunction a:forever",
        )],
        &[],
    );
    world.run("gamerule max_command_sequence_length 11");
    // 第一次调用用掉 1，剩 10；每轮 2，第 6 轮开头配额已经是 0。
    // The first call uses 1 and leaves 10; each round uses 2, so the quota is 0 at the
    // start of round 6.
    world.run("function a:forever");
    assert_eq!(world.score("#m"), Some(5));
}

#[test]
fn macros_take_inline_arguments_and_storage() {
    let mut world = harness(
        &[(
            "a:set",
            "$scoreboard players set $(who) x $(value)\nscoreboard players add #plain x 1",
        )],
        &[],
    );
    world.run("function a:set {who:\"#a\",value:7}");
    assert_eq!(world.score("#a"), Some(7));
    world.run("data merge storage a:args {deep:{who:\"#b\",value:9b}}");
    world.run("function a:set with storage a:args deep");
    assert_eq!(world.score("#b"), Some(9));
    assert_eq!(world.score("#plain"), Some(2));
    // 缺参数、路径取到的不是复合标签：官方的错误，函数不执行。
    // A missing argument or a path that is not a compound: the official errors, and the
    // function does not run.
    world.run("function a:set {who:\"#c\"}");
    assert_eq!(world.count("commands.function.instantiationFailure"), 1);
    world.run("function a:set");
    assert_eq!(world.count("commands.function.instantiationFailure"), 2);
    world.run("function a:set with storage a:args deep.who");
    assert_eq!(
        world.count("commands.function.error.argument_not_compound"),
        1
    );
    assert_eq!(world.score("#plain"), Some(2));
}

#[test]
fn load_runs_once_after_a_swap_and_tick_runs_every_tick() {
    let mut world = harness(
        &[
            ("a:load", "scoreboard players add #load x 1"),
            ("a:tick", "scoreboard players add #tick x 1"),
        ],
        &[
            ("minecraft:load", &["a:load"]),
            ("minecraft:tick", &["a:tick"]),
        ],
    );
    assert!(super::has_work(&world.global));
    for _ in 0..3 {
        super::tick(&mut world.global, &mut world.region);
    }
    assert_eq!(world.score("#load"), Some(1));
    assert_eq!(world.score("#tick"), Some(3));
    // `#load` 先于同一刻的 `#tick`。
    // `#load` runs before the same tick's `#tick`.
    let mut ordered = harness(
        &[
            ("a:load", "scoreboard players set #v x 5"),
            ("a:tick", "scoreboard players operation #v x *= #two x"),
        ],
        &[
            ("minecraft:load", &["a:load"]),
            ("minecraft:tick", &["a:tick"]),
        ],
    );
    ordered.run("scoreboard players set #two x 2");
    super::tick(&mut ordered.global, &mut ordered.region);
    assert_eq!(ordered.score("#v"), Some(10));
}

#[test]
fn schedule_fires_at_the_game_time_and_replace_drops_earlier_events() {
    let mut world = harness(
        &[
            ("a:hit", "scoreboard players add #hit x 1"),
            ("a:macro", "$say $(x)"),
        ],
        &[("a:tag", &["a:hit"])],
    );
    let advance = |world: &mut Harness, ticks: usize| {
        for _ in 0..ticks {
            world.global.increment_game_time();
            crate::command::function::tick_schedule(&mut world.global, &mut world.region);
        }
    };
    world.run("schedule function a:hit 2t");
    advance(&mut world, 1);
    assert_eq!(world.score("#hit"), None);
    advance(&mut world, 1);
    assert_eq!(world.score("#hit"), Some(1));
    // `append` 留下早先的那次，缺省（`replace`）换掉它。
    // `append` keeps the earlier event; the default (`replace`) drops it.
    world.run("schedule function a:hit 1t");
    world.run("schedule function a:hit 2t append");
    advance(&mut world, 2);
    assert_eq!(world.score("#hit"), Some(3));
    world.run("schedule function a:hit 1t");
    world.run("schedule function a:hit 3t");
    advance(&mut world, 2);
    assert_eq!(world.score("#hit"), Some(3));
    advance(&mut world, 1);
    assert_eq!(world.score("#hit"), Some(4));
    world.run("schedule function #a:tag 1t");
    world.run("schedule function a:hit 5t");
    world.run("schedule clear a:hit");
    assert_eq!(world.count("commands.schedule.cleared.success"), 1);
    advance(&mut world, 6);
    assert_eq!(world.score("#hit"), Some(5));
    world.run("schedule function a:hit 0t");
    assert_eq!(world.count("commands.schedule.same_tick"), 1);
    world.run("schedule function a:macro 1t");
    assert_eq!(world.count("commands.schedule.macro"), 1);
    world.run("schedule clear a:hit");
    assert_eq!(world.count("commands.schedule.cleared.failure"), 1);
}

/// 每个测试一个独立的世界 `datapacks` 目录。
///
/// A private world `datapacks` directory per test.
struct Packs(std::path::PathBuf);

impl Packs {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "bamboo-game-datapack-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("临时目录建得出来");
        Self(path)
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().expect("有上级目录")).expect("目录建得出来");
        std::fs::write(path, text).expect("文件写得进去");
    }

    fn pack(&self, name: &str) {
        self.write(
            &format!("{name}/pack.mcmeta"),
            r#"{"pack": {"description": "x", "min_format": 121, "max_format": 121}}"#,
        );
    }
}

impl Drop for Packs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn packs_load_from_disk_and_reload_swaps_at_the_next_tick() {
    let packs = Packs::new("reload");
    packs.pack("one");
    packs.write(
        "one/data/a/function/set.mcfunction",
        "scoreboard players set #v x 1\n",
    );
    packs.write(
        "one/data/minecraft/tags/function/tick.json",
        r#"{"values": ["a:tick"]}"#,
    );
    packs.write(
        "one/data/a/function/tick.mcfunction",
        "scoreboard players add #tick x 1\n",
    );
    packs.write("one/data/a/function/broken.mcfunction", "nosuchcommand\n");
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    // 函数库在岛上的快照里：换了权威的那一份以后发布一次（世界循环每刻都发布）。
    // The library lives in the island snapshot: publish once after replacing the
    // authoritative copy (the world loop publishes every tick).
    world.global.publish(&mut world.region);
    assert_eq!(world.global.packs.data.functions.function_count(), 2);
    world.run("function a:set");
    assert_eq!(world.score("#v"), Some(1));
    world.run("function a:broken");
    assert_eq!(world.count("arguments.function.unknown"), 1);
    super::tick(&mut world.global, &mut world.region);
    assert_eq!(world.score("#tick"), Some(1));

    // 改文件、加一个新包，再 `/reload`：成功反馈立刻发；换代在加载完之后的刻首。
    // Edit a file, add a pack and `/reload`: the success feedback is immediate and the
    // swap happens at the start of a tick after the load.
    packs.write(
        "one/data/a/function/set.mcfunction",
        "scoreboard players set #v x 2\n",
    );
    packs.pack("two");
    packs.write(
        "two/data/b/function/new.mcfunction",
        "scoreboard players set #new x 1\n",
    );
    world.run("reload");
    assert_eq!(world.count("commands.reload.success"), 1);
    world.run("function a:set");
    assert_eq!(world.score("#v"), Some(1), "换代之前还是旧的一代");
    world.global.packs.wait_for_reload();
    world.global.publish(&mut world.region);
    super::tick(&mut world.global, &mut world.region);
    world.run("function a:set");
    assert_eq!(world.score("#v"), Some(2));
    world.run("function b:new");
    assert_eq!(world.score("#new"), Some(1));
    assert_eq!(
        world.global.packs.config(),
        PackConfig {
            enabled: vec![
                "vanilla".to_owned(),
                "file/one".to_owned(),
                "file/two".to_owned()
            ],
            disabled: Vec::new(),
        }
    );
}

#[test]
fn a_failed_reload_keeps_the_whole_generation_and_reports_to_the_caller() {
    let packs = Packs::new("rollback");
    packs.pack("one");
    packs.write(
        "one/data/a/function/set.mcfunction",
        "scoreboard players set #v x 1",
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    let committed = Arc::clone(&world.global.packs.data);
    let selection = world.global.packs.config();
    packs.write(
        "one/data/a/function/set.mcfunction",
        "scoreboard players set #v x 2",
    );
    packs.write("broken.zip", "incomplete");
    world.run("reload");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while world.global.packs.pending.is_some() {
        assert!(std::time::Instant::now() < deadline, "reload timed out");
        super::tick(&mut world.global, &mut world.region);
        std::thread::yield_now();
    }
    assert!(Arc::ptr_eq(&committed, &world.global.packs.data));
    assert_eq!(world.global.packs.config(), selection);
    assert_eq!(world.count("commands.reload.failure"), 1);
    world.run("function a:set");
    assert_eq!(world.score("#v"), Some(1));
}

#[test]
fn datapack_create_distinguishes_invalid_segments_and_reserved_names() {
    let mut world = harness(&[], &[]);
    world
        .region
        .players
        .get_mut(&world.id)
        .unwrap()
        .permission_level = 4;
    world.run(r#"datapack create "a/b" "Test""#);
    world.run(r#"datapack create con.txt "Test""#);
    assert_eq!(world.count("commands.datapack.create.invalid_name"), 1);
    assert_eq!(world.count("commands.datapack.create.invalid_full_name"), 1);
}

#[test]
fn datapack_create_is_available_after_listing_and_reload_can_enable_it() {
    let packs = Packs::new("create-discovery");
    let mut world = harness(&[], &[]);
    world
        .region
        .players
        .get_mut(&world.id)
        .unwrap()
        .permission_level = 4;
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    world.run(r#"datapack create explicit "First""#);
    world.run(r#"datapack enable "file/explicit""#);
    assert_eq!(world.count("commands.datapack.unknown"), 1);
    world.run("datapack list available");
    world.run(r#"datapack enable "file/explicit""#);
    world.global.packs.wait_for_reload();
    assert!(world.global.packs.repository.is_selected("file/explicit"));

    world.run(r#"datapack create auto "Second""#);
    world.run("datapack list");
    assert!(
        !world
            .global
            .packs
            .config()
            .disabled
            .iter()
            .any(|id| id == "file/auto")
    );
    world.run("reload");
    world.global.packs.wait_for_reload();
    assert!(world.global.packs.repository.is_selected("file/auto"));
}

#[test]
fn datapack_listing_rediscovers_files_without_installing_resources() {
    let packs = Packs::new("list-refresh");
    packs.pack("old");
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    let config = world.global.packs.config();
    let generation = Arc::clone(&world.global.packs.data);
    packs.pack("added");
    world.run("execute store result score #available x run datapack list available");
    assert_eq!(world.score("#available"), Some(1));
    assert!(world.global.packs.repository.pack("file/added").is_some());
    std::fs::remove_file(packs.0.join("old/pack.mcmeta")).unwrap();
    world.run("execute store result score #enabled x run datapack list enabled");
    assert_eq!(world.score("#enabled"), Some(1));
    assert!(!world.global.packs.repository.is_selected("file/old"));
    packs.pack("another");
    world.run("execute store result score #both x run datapack list");
    assert_eq!(world.score("#both"), Some(3));
    assert_eq!(world.global.packs.config(), config);
    assert!(Arc::ptr_eq(&world.global.packs.data, &generation));
    world.run(r#"datapack enable "file/added""#);
    world.global.packs.wait_for_reload();
    assert!(world.global.packs.repository.is_selected("file/added"));
}

/// 后台还在加载时函数阶段没有事做（多岛时有事做就要把全部岛拼起来）；加载线程做完了才有，
/// 收掉以后又没有了。
///
/// While the load runs in the background the function phase has nothing to do (with several
/// islands, having work joins them all); it does once the loading thread is done, and no more
/// after the result is taken.
#[test]
fn a_background_load_is_no_work_until_it_is_done() {
    let mut world = harness(&[], &[]);
    super::tick(&mut world.global, &mut world.region);
    assert!(!super::has_work(&world.global));
    let (release, held) = std::sync::mpsc::channel::<()>();
    let (sender, receiver) = std::sync::mpsc::channel();
    let source = super::game_loop_sender(&world.region);
    world.global.packs.pending = Some(super::Pending {
        receiver,
        source,
        worker: Some(std::thread::spawn(move || {
            let _ = held.recv();
            let _ = sender.send(Err(std::io::Error::other("broken pack")));
        })),
    });
    assert!(!super::has_work(&world.global), "还在加载");
    release.send(()).unwrap();
    while !super::has_work(&world.global) {
        std::thread::yield_now();
    }
    super::tick(&mut world.global, &mut world.region);
    assert!(!super::has_work(&world.global), "结果收掉了");
}

#[test]
fn datapack_enable_and_disable_change_the_selection_and_priority() {
    let packs = Packs::new("enable");
    for (name, value) in [("low", 1), ("high", 2)] {
        packs.pack(name);
        packs.write(
            &format!("{name}/data/a/function/set.mcfunction"),
            &format!("scoreboard players set #v x {value}\n"),
        );
    }
    let mut world = harness(&[], &[]);
    let config = PackConfig {
        enabled: vec![
            "vanilla".to_owned(),
            "file/low".to_owned(),
            "file/high".to_owned(),
        ],
        disabled: Vec::new(),
    };
    world.global.packs = PackState::open(Some(packs.0.clone()), &config, 2).unwrap();
    // 函数库在岛上的快照里：换了权威的那一份以后发布一次（世界循环每刻都发布）。
    // The library lives in the island snapshot: publish once after replacing the
    // authoritative copy (the world loop publishes every tick).
    world.global.publish(&mut world.region);
    let settle = |world: &mut Harness| {
        world.global.packs.wait_for_reload();
        world.global.publish(&mut world.region);
        super::tick(&mut world.global, &mut world.region);
    };
    world.run("function a:set");
    assert_eq!(world.score("#v"), Some(2), "后面的包优先");
    world.run("datapack list");
    assert_eq!(world.count("commands.datapack.list.enabled.success"), 1);
    assert_eq!(world.count("commands.datapack.list.available.none"), 1);

    world.run("datapack disable \"file/high\"");
    assert_eq!(world.count("commands.datapack.modify.disable"), 1);
    settle(&mut world);
    world.run("function a:set");
    assert_eq!(world.score("#v"), Some(1));
    assert_eq!(world.global.packs.config().disabled, ["file/high"]);
    world.run("datapack disable \"file/high\"");
    assert_eq!(world.count("commands.datapack.disable.failed"), 1);
    world.run("datapack enable \"file/nope\"");
    assert_eq!(world.count("commands.datapack.unknown"), 1);

    // `first`：排到最前面，优先级最低。
    // `first`: at the very front, the lowest priority.
    world.run("datapack enable \"file/high\" first");
    settle(&mut world);
    world.run("function a:set");
    assert_eq!(world.score("#v"), Some(1));
    assert_eq!(
        world.global.packs.config().enabled,
        ["file/high", "vanilla", "file/low"]
    );
    world.run("datapack disable \"file/high\"");
    settle(&mut world);
    world.run("datapack enable \"file/high\" before \"file/low\"");
    settle(&mut world);
    assert_eq!(
        world.global.packs.config().enabled,
        ["vanilla", "file/high", "file/low"]
    );
    world.run("datapack enable \"file/high\"");
    assert_eq!(world.count("commands.datapack.enable.failed"), 1);
}

#[test]
fn consecutive_datapack_commands_build_on_the_pending_selection() {
    let packs = Packs::new("consecutive");
    for name in ["a", "b", "c"] {
        packs.pack(name);
        packs.write(
            &format!("{name}/data/a/function/set.mcfunction"),
            "scoreboard players set #v x 1\n",
        );
    }
    let mut world = harness(&[], &[]);
    // b、c 放进禁用表，开服时才不会被 `configurePackRepository` 自动启用（本测试要连着
    // 手动启用它们）。
    // b and c go in the disabled list so `configurePackRepository` does not enable them
    // automatically at startup (this test enables them by hand, one command after another).
    let config = PackConfig {
        enabled: vec!["vanilla".to_owned(), "file/a".to_owned()],
        disabled: vec!["file/b".to_owned(), "file/c".to_owned()],
    };
    world.global.packs = PackState::open(Some(packs.0.clone()), &config, 2).unwrap();
    // 函数库在岛上的快照里：换了权威的那一份以后发布一次（世界循环每刻都发布）。
    // The library lives in the island snapshot: publish once after replacing the
    // authoritative copy (the world loop publishes every tick).
    world.global.publish(&mut world.region);

    // 三条命令连着发，中间不等后台重载换进来：每一条都要在上一条要求的选中表上改，
    // 否则第二条会覆盖掉第一条（官方是同步的，天然如此）。`selection()` 是同步的，
    // 正好量出这条链每一环的累积结果。
    // Three commands in a row without waiting for the background reload: each must build
    // on the previous one's requested selection, or the second would discard the first
    // (the official code is synchronous, so it does by nature). `selection()` is
    // synchronous and measures the running result at every step of the chain.
    world.run("datapack disable \"file/a\"");
    assert_eq!(world.global.packs.selection(), ["vanilla"]);
    world.run("datapack enable \"file/b\" first");
    assert_eq!(world.global.packs.selection(), ["file/b", "vanilla"]);
    world.run("datapack enable \"file/c\" last");
    assert_eq!(
        world.global.packs.selection(),
        ["file/b", "vanilla", "file/c"]
    );
    // 让后台加载和排队的重载都换进来，别把临时目录留给还在读盘的线程。
    // Let the background load and the queued reload swap in, so the temp directory is
    // not pulled out from under a thread that is still reading it.
    // 按墙钟等，最多 30 秒：机器满载时后台读盘可能要好几秒，按次数等会偶发超时。
    // Wait by wall clock, up to 30 s: under full load the background read can take
    // seconds, and a fixed number of rounds timed out now and then.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        super::tick(&mut world.global, &mut world.region);
        if world.global.packs.pending.is_none() && world.global.packs.queued.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(
        world.global.packs.config().enabled,
        ["file/b", "vanilla", "file/c"],
    );
    assert_eq!(world.global.packs.config().disabled, ["file/a"]);
}

#[test]
fn suggestion_snapshot_reads_the_current_generation() {
    let mut global = Global::default();
    global.packs.data = Arc::new(DataGeneration {
        id: 3,
        functions: FunctionLibrary::from_sources(
            &[("minecraft:foo", "say hi")],
            &[("minecraft:load", &["minecraft:foo"])],
        ),
        ..Default::default()
    });
    global.packs.schedule.schedule(
        "minecraft:foo",
        5,
        super::schedule::Callback::Function("minecraft:foo".to_owned()),
    );
    let snapshot = super::suggestion_snapshot(&global);
    assert_eq!(snapshot.function_names, ["minecraft:foo"]);
    assert_eq!(snapshot.tag_names, ["minecraft:load"]);
    assert_eq!(snapshot.schedule_ids, ["minecraft:foo"]);
    assert_eq!(
        snapshot.selected_packs,
        global
            .packs
            .repository
            .selected()
            .iter()
            .map(|id| super::escape_if_required(id))
            .collect::<Vec<_>>()
    );
    assert!(
        snapshot
            .unselected_packs
            .iter()
            .all(|id| !snapshot.selected_packs.contains(id))
    );
}

#[test]
fn later_commands_of_a_chain_see_earlier_global_writes_without_a_full_publish() {
    let mut world = harness(
        &[(
            "a:chain",
            "scoreboard players set #a x 4\n\
             execute if score #a x matches 4 run data merge storage a:s {seen:1b}\n\
             execute if data storage a:s seen run scoreboard players set #b x 1\n\
             gamerule max_command_forks 7\n\
             execute if score #b x matches 1 run scoreboard players set #c x 1",
        )],
        &[],
    );
    world.run("function a:chain");
    assert_eq!(world.score("#b"), Some(1));
    assert_eq!(world.score("#c"), Some(1));
    // 链尾整份发布过一次：岛上的快照和权威副本是同一份计分板和存储，规则也跟上了。
    // The chain end published in full once: the island snapshot shares the authoritative
    // scoreboard and storage, and the rules followed.
    let view = &world.region.global;
    assert!(Arc::ptr_eq(&view.scoreboard, world.global.scoreboard()));
    assert!(view.command_storage.shares(&world.global.command_storage));
    assert_eq!(
        view.rules.int(mc_bamboo_data::gamerules::MAX_COMMAND_FORKS),
        7
    );
}

/// 用户决定 2026-11-28 第 3 条：一刻的全部 `#tick` 函数只整份发布一次全局快照，不是每个
/// 函数（每条链）一次；这期间后面的函数照样读得到前面的函数写的计分板和命令存储。别的
/// 全局类命令（这里是 `gamerule`）仍然当场整份发布一次。
///
/// User decision 2026-11-28, item 3: all `#tick` functions of a tick publish the full
/// global snapshot once, not once per function (per chain); meanwhile a later function
/// still reads the scoreboard and command storage an earlier one wrote. Other global
/// commands (`gamerule` here) still publish in full at once.
#[test]
fn a_tick_of_functions_publishes_the_full_snapshot_once() {
    let mut world = harness(
        &[
            ("a:one", "scoreboard players set #a x 1"),
            (
                "a:two",
                "execute if score #a x matches 1 run data merge storage a:s {seen:1b}",
            ),
            (
                "a:three",
                "execute if data storage a:s seen run scoreboard players set #c x 1",
            ),
            ("a:rule", "gamerule max_command_forks 9"),
        ],
        &[("minecraft:tick", &["a:one", "a:two", "a:three"])],
    );
    world.global.packs.post_reload = false;
    let before = crate::global::full_publishes();
    super::tick(&mut world.global, &mut world.region);
    assert_eq!(crate::global::full_publishes() - before, 1);
    assert_eq!(world.score("#c"), Some(1));
    assert!(Arc::ptr_eq(
        &world.region.global.scoreboard,
        world.global.scoreboard()
    ));

    // 没有函数写过全局状态的一刻不发布。
    // A tick whose functions write no global state publishes nothing.
    world.global.packs.data = Arc::new(DataGeneration {
        id: 3,
        functions: FunctionLibrary::from_sources(
            &[("a:idle", "execute if score #a x matches 7 run return 1")],
            &[("minecraft:tick", &["a:idle"])],
        ),
        ..Default::default()
    });
    world.global.publish(&mut world.region);
    let before = crate::global::full_publishes();
    super::tick(&mut world.global, &mut world.region);
    assert_eq!(crate::global::full_publishes() - before, 0);

    // 不在共享名单里的全局类命令当场整份发布，再加这一批末尾的一次。
    // A global command outside the shared list publishes in full at once, plus the one
    // at the end of the batch.
    world.global.packs.data = Arc::new(DataGeneration {
        id: 4,
        functions: FunctionLibrary::from_sources(
            &[
                ("a:one", "scoreboard players set #a x 2"),
                ("a:rule", "gamerule max_command_forks 9"),
            ],
            &[("minecraft:tick", &["a:one", "a:rule"])],
        ),
        ..Default::default()
    });
    world.global.publish(&mut world.region);
    let before = crate::global::full_publishes();
    super::tick(&mut world.global, &mut world.region);
    assert!(crate::global::full_publishes() - before >= 2);
    assert_eq!(
        world
            .region
            .global
            .rules
            .int(mc_bamboo_data::gamerules::MAX_COMMAND_FORKS),
        9
    );
}

/// 用户决定 2026-11-28 第 2 条：数据包可以改任何标签，`/reload`（这里是开服和停用）时重算
/// 并预编译成位集。包里的文件叠在内置标签的原文上、照官方 `TagLoader` 展开：往一个标签里
/// 加东西，引用它的标签跟着变；`replace` 清掉下面的包；新标签接在内置标签后面，内置标签
/// 的下标不动。停用这个包以后回到内置的那一份，并且记下要给玩家重发 `update_tags`。
///
/// 标签归每一代所有，读者经线程绑定拿到：这条测试像世界线程那样绑上它开的那个世界，别的
/// 测试看不到。
///
/// User decision 2026-11-28, item 2: data packs may change any tag, recomputed and
/// precompiled into bitsets at `/reload` (here: startup and a disable). Pack files stack
/// on the raw built-in tags and resolve as official `TagLoader` does: adding to a tag also
/// changes the tags referencing it; `replace` clears the packs below; new tags follow the
/// built-in ones, whose indexes stay put. Disabling the pack returns to the built-in set
/// and notes that `update_tags` must be resent to the players.
///
/// The tags belong to the generation and reach readers through the thread binding: the test
/// binds the world it opened, the way the world thread does, and no other test sees them.
#[test]
fn data_packs_override_tags_and_a_reload_recompiles_them() {
    use mc_bamboo_blocks::BlockState;
    use mc_bamboo_data::{
        active_tags, block_tag, item_tag,
        tag_set::registry_entry_ids,
        tags::{self, block_tags},
    };

    let blocks = registry_entry_ids("minecraft:block").expect("方块有名字表");
    let items = registry_entry_ids("minecraft:item").expect("物品有名字表");
    let bedrock = blocks["minecraft:bedrock"];
    let glass = blocks["minecraft:glass"];
    let built_in_horn = block_tag("minecraft:snaps_goat_horn")
        .expect("内置标签")
        .to_vec();
    assert!(!built_in_horn.contains(&bedrock));

    let packs = Packs::new("tags");
    packs.pack("low");
    packs.pack("high");
    // `#snaps_goat_horn` 引用 `#overworld_natural_logs`。
    // `#snaps_goat_horn` references `#overworld_natural_logs`.
    packs.write(
        "low/data/minecraft/tags/block/overworld_natural_logs.json",
        r#"{"values": ["minecraft:bedrock"]}"#,
    );
    packs.write(
        "low/data/test/tags/block/shiny.json",
        r##"{"values": ["#minecraft:overworld_natural_logs", "minecraft:glass",
            {"id": "test:missing", "required": false}]}"##,
    );
    packs.write(
        "low/data/test/tags/item/gems.json",
        r#"{"values": ["minecraft:diamond"]}"#,
    );
    packs.write(
        "high/data/test/tags/item/gems.json",
        r#"{"replace": true, "values": ["minecraft:emerald"]}"#,
    );
    let mut world = harness(&[], &[]);
    let config = PackConfig {
        enabled: vec![
            "vanilla".to_owned(),
            "file/low".to_owned(),
            "file/high".to_owned(),
        ],
        disabled: Vec::new(),
    };
    world.global.packs = PackState::open(Some(packs.0.clone()), &config, 2).unwrap();
    world.global.publish(&mut world.region);
    // 像世界线程那样绑上这个世界的这一代；后面换代时就地换成新的一代。
    // Bind this world's generation the way the world thread does; the swap below replaces
    // it in place.
    let _bound = world.global.packs.data.bind();
    let bedrock_state = BlockState(mc_bamboo_data::blocks::BLOCKS[bedrock as usize].default_state);
    {
        let set = active_tags();
        assert!(set.id > 0);
        // 内置标签的下标没动，新标签接在后面。
        // Built-in tag indexes did not move and the new tag follows them.
        let group = &set.groups[block_tags::GROUP];
        let built_in = &tags::TAG_GROUPS[block_tags::GROUP];
        assert_eq!(
            group.tags[block_tags::SNAPS_GOAT_HORN.index].name,
            "minecraft:snaps_goat_horn"
        );
        assert_eq!(group.tags.len(), built_in.tags.len() + 1);
        assert_eq!(group.tags[built_in.tags.len()].name, "test:shiny");
        // 加进 `#overworld_natural_logs` 的方块排在原来的后面，引用它的标签也有了。
        // The block added to `#overworld_natural_logs` follows the original entries and
        // the tag referencing it has it too.
        let logs = block_tag("minecraft:overworld_natural_logs").expect("还在");
        assert_eq!(logs.last(), Some(&bedrock));
        let horn = block_tag("minecraft:snaps_goat_horn").expect("还在");
        assert!(horn.contains(&bedrock));
        assert_eq!(horn.len(), built_in_horn.len() + 1);
        // 热路径上的位集查询。
        // The bitset lookup on the hot path.
        assert!(bedrock_state.is_tagged(block_tags::SNAPS_GOAT_HORN));
        assert!(mc_bamboo_data::in_tag(
            "minecraft:block",
            "test:shiny",
            glass
        ));
        let shiny = block_tag("test:shiny").expect("新标签");
        assert_eq!(shiny.len(), logs.len() + 1);
        assert_eq!(shiny.last(), Some(&glass));
        assert_eq!(
            item_tag("test:gems").as_deref(),
            Some(&[items["minecraft:emerald"]][..])
        );
        // 读句柄不留过换代。
        // No read handle outlives the swap.
    }

    // 停用两个包：重载换进来以后回到内置的标签，并要求重发 `update_tags`。
    // Disable both packs: once the reload swaps in, the built-in tags are back and
    // `update_tags` must be resent.
    world.run("datapack disable \"file/low\"");
    world.run("datapack disable \"file/high\"");
    for _ in 0..20_000 {
        super::tick(&mut world.global, &mut world.region);
        if world.global.packs.pending.is_none() && world.global.packs.queued.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(world.global.packs.tags_changed);
    assert_eq!(active_tags().id, 0);
    assert_eq!(block_tag("test:shiny"), None);
    assert_eq!(
        block_tag("minecraft:snaps_goat_horn").map(|ids| ids.to_vec()),
        Some(built_in_horn)
    );
    assert!(!bedrock_state.is_tagged(block_tags::SNAPS_GOAT_HORN));
}

/// 数据包里的战利品表、谓词、物品修饰器归加载它们的那一代：新名字的表查得到；同名的
/// 文件盖掉内置的表；表里按名字引用的谓词和物品修饰器（26.3 的写法：`condition` /
/// `modifier` 的位置上直接写名字）都解析到数据包里的那一份；命令里的名字参数在解析期按这一代查。别的
/// 世界（这里用内置的那一份代表）看不到这些；停用以后回到内置的。
///
/// Loot tables, predicates and item modifiers from data packs belong to the generation
/// that loaded them. A table under a new name is found; a file of the same name replaces
/// the built-in table; a predicate and an item modifier referenced by name (the 26.3
/// spelling: the bare name in place of a `condition` / `modifier`) both resolve to the data
/// pack's; a name argument of a command is looked up in this generation while parsing.
/// Another world (the built-in data stands for it here) sees none of it, and disabling the
/// pack returns to the built-in data.
#[test]
fn data_packs_provide_loot_tables_predicates_and_item_modifiers() {
    use mc_bamboo_loot::{LootData, data::Kind};

    const SLAB: &str = "minecraft:blocks/petrified_oak_slab";
    let built_in = format!("{:?}", LootData::built_in().table(SLAB).expect("内置的表"));

    let packs = Packs::new("tables");
    packs.pack("t");
    packs.write(
        "t/data/test/loot_table/gift.json",
        r#"{"type": "minecraft:gift", "pools": [{"rolls": 1, "entries": [{
            "type": "minecraft:item", "name": "minecraft:stick",
            "condition": "test:always",
            "modifier": "test:three"
        }]}]}"#,
    );
    packs.write(
        "t/data/test/predicate/never.json",
        r#"{"type": "minecraft:random_chance", "chance": 0.0}"#,
    );
    packs.write(
        "t/data/test/predicate/always.json",
        r#"{"type": "minecraft:inverted", "term": "test:never"}"#,
    );
    packs.write(
        "t/data/test/item_modifier/three.json",
        r#"{"type": "minecraft:set_count", "count": 3}"#,
    );
    packs.write(
        "t/data/test/item_modifier/five.json",
        r#"{"type": "minecraft:sequence", "functions": [
            "test:three", {"type": "minecraft:set_count", "count": 5}]}"#,
    );
    packs.write(
        "t/data/minecraft/loot_table/blocks/petrified_oak_slab.json",
        r#"{"type": "minecraft:block", "pools": []}"#,
    );
    packs.write(
        "t/data/test/function/gate.mcfunction",
        "execute if predicate test:always run scoreboard players set #yes x 1\n\
         execute if predicate test:never run scoreboard players set #no x 1\n\
         execute unless predicate test:never run scoreboard players set #unless x 1\n",
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);

    let loot = Arc::clone(&world.region.global.data.loot);
    assert!(!Arc::ptr_eq(&loot, LootData::built_in()));
    // 新表解析得出来，说明它引用的谓词和修饰器也是从这一代里找到的；内置的那一份没有它。
    // The new table parses, so the predicate and the modifier it references were found in
    // this generation too; the built-in data does not have it.
    loot.table("test:gift").expect("数据包里的表");
    assert!(LootData::built_in().table("test:gift").is_err());
    assert!(loot.contains(Kind::Predicate, "test:never"));
    assert!(!LootData::built_in().contains(Kind::Predicate, "test:never"));
    assert!(
        loot.predicate("test:missing")
            .expect("没有不算错")
            .is_none()
    );
    assert_ne!(
        format!("{:?}", loot.table(SLAB).expect("被盖掉的表")),
        built_in
    );
    assert_eq!(
        format!("{:?}", LootData::built_in().table(SLAB).expect("内置的表")),
        built_in
    );
    assert!(loot.item_modifier("test:three").is_some());
    assert!(loot.item_modifier("test:five").is_some());
    assert!(loot.item_modifier("test:missing").is_none());

    world.run("item replace entity @s hotbar.1 with stone");
    world.run("item modify entity @s hotbar.1 test:five");
    let slot = crate::inventory::menu_slot(1);
    assert_eq!(
        world.region.players[&world.id].inventory.slots[slot].count,
        5
    );
    world.run("item replace entity @s hotbar.1 from entity @s hotbar.1 test:three");
    assert_eq!(
        world.region.players[&world.id].inventory.slots[slot].count,
        3
    );
    // 没有的名字在解析期报 `no_such_element`，命令不执行。
    // A missing name fails to parse with `no_such_element`; the command does not run.
    world.run("item modify entity @s hotbar.1 test:missing");
    assert_eq!(world.count("argument.resource_or_id.no_such_element"), 1);
    assert_eq!(
        world.region.players[&world.id].inventory.slots[slot].count,
        3
    );

    // 命令和编译好的函数里的名字谓词是同一个答案。
    // A named predicate gives the same answer in a command and in a compiled function.
    world.run("execute if predicate test:always run scoreboard players set #direct x 1");
    world.run("execute if predicate test:never run scoreboard players set #never x 1");
    world.run("function test:gate");
    assert_eq!(world.score("#direct"), Some(1));
    assert_eq!(world.score("#never"), None);
    assert_eq!(world.score("#yes"), Some(1));
    assert_eq!(world.score("#no"), None);
    assert_eq!(world.score("#unless"), Some(1));

    // `/loot` 的表参数：名字取这一代的表，内联的表里按名字的引用也看这一代。
    // The table argument of `/loot`: a name is this generation's table, and references by
    // name inside an inline table resolve in this generation too.
    world.run("clear @s");
    world.run("loot give @s loot test:gift");
    let sticks = |world: &Harness| -> i32 {
        world.region.players[&world.id]
            .inventory
            .slots
            .iter()
            .filter(|stack| stack.item == mc_bamboo_data::items::STICK)
            .map(|stack| stack.count)
            .sum()
    };
    assert_eq!(sticks(&world), 3);
    world.run(
        "loot give @s loot {pools:[{rolls:1,entries:[{type:\"minecraft:item\",\
         name:\"minecraft:stick\",modifier:\"test:five\"}]}]}",
    );
    assert_eq!(sticks(&world), 8);

    world.run("datapack disable \"file/t\"");
    for _ in 0..20_000 {
        super::tick(&mut world.global, &mut world.region);
        if world.global.packs.pending.is_none() && world.global.packs.queued.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    world.global.publish(&mut world.region);
    // 没有包改这六张表时，这一代直接用内置的那一份，不另建。
    // With no pack touching the six registries the generation uses the built-in value
    // itself instead of building another.
    assert!(Arc::ptr_eq(
        &world.region.global.data.loot,
        LootData::built_in()
    ));
    world.run("item modify entity @s hotbar.1 test:three");
    assert_eq!(world.count("argument.resource_or_id.no_such_element"), 2);
    // 旧的一代没有别人拿着：世界换代以后只剩这里的一个引用。
    // Nothing else holds the old generation: once the world moved on, the reference here
    // is the only one left.
    released(|| Arc::strong_count(&loot) == 1);
    assert_eq!(Arc::strong_count(&loot), 1);
}

/// 换下来的一代在另一条线程上释放（`bamboo-datapack-drop`），加载线程也要到交出结果以后
/// 才放手，所以「已经没人拿着」要等一小会儿才成立。等到成立或者超时为止，断言留给调用方。
///
/// A replaced generation is dropped on another thread (`bamboo-datapack-drop`) and the
/// loader thread lets go only after handing its result over, so "nobody holds it any more"
/// becomes true a moment later. Wait until it holds or the time is up; the assertion stays
/// with the caller.
fn released(done: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !done() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// 来回停用、启用同一个包（改标签、六张表、配方和函数）：每换一代，上一代在世界交出来
/// 以后就没人拿着，随即释放，它自己的数字标签集也跟着释放（没有线程再绑着它）；标签
/// 没变的重载沿用上一代的那一份标签集。
///
/// Disabling and enabling one pack (tags, the six loot registries, a recipe and a
/// function) over and over: after every swap nothing holds the previous generation once
/// the world has let go of it, so it is freed together with its own numeric tag set (no
/// thread binds it any more); a reload that leaves the tags alone keeps the tag set of the
/// previous generation.
#[test]
fn repeated_swaps_free_old_generations_and_reuse_tag_sets() {
    use mc_bamboo_loot::LootData;

    let packs = Packs::new("swaps");
    packs.pack("p");
    packs.write(
        "p/data/test/tags/block/shiny.json",
        r#"{"values": ["minecraft:glass", "minecraft:bedrock"]}"#,
    );
    packs.write(
        "p/data/test/tags/item/gifts.json",
        r#"{"values": ["minecraft:stick"]}"#,
    );
    packs.write(
        "p/data/test/predicate/always.json",
        r#"{"type": "minecraft:random_chance", "chance": 1.0}"#,
    );
    packs.write(
        "p/data/test/item_modifier/three.json",
        r#"{"type": "minecraft:set_count", "count": 3}"#,
    );
    packs.write(
        "p/data/test/loot_table/gift.json",
        r#"{"pools": [{"rolls": 1, "entries": [{"type": "minecraft:item",
            "name": "minecraft:stick", "condition": "test:always",
            "modifier": "test:three"}]}]}"#,
    );
    packs.write(
        "p/data/minecraft/context_int_provider/cooking/time_coal.json",
        "321",
    );
    packs.write(
        "p/data/test/function/gift.mcfunction",
        "execute if predicate test:always run loot give @s loot test:gift\n",
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    // 像世界线程那样绑上这个世界；换代时 `PackState::install` 就地换成新的一代。
    // Bind this world the way the world thread does; `PackState::install` replaces the
    // binding in place on every swap.
    let _bound = world.global.packs.data.bind();

    let swap = |world: &mut Harness, line: &str| {
        world.run(line);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while world.global.packs.pending.is_some() || world.global.packs.queued.is_some() {
            assert!(std::time::Instant::now() < deadline, "the swap timed out");
            super::tick(&mut world.global, &mut world.region);
            std::thread::yield_now();
        }
        world.global.publish(&mut world.region);
    };
    assert!(world.global.packs.data.tags_overridden());

    for round in 0..12 {
        for line in ["datapack disable \"file/p\"", "datapack enable \"file/p\""] {
            let old = Arc::downgrade(&world.global.packs.data);
            let old_loot = Arc::downgrade(&world.global.packs.data.loot);
            let with_pack = !Arc::ptr_eq(&world.global.packs.data.loot, LootData::built_in());
            let old_tags = Arc::downgrade(&world.global.packs.data.bound.tags);
            let own_tags = world.global.packs.data.tags_overridden();
            assert_eq!(own_tags, with_pack, "round {round}: `{line}`");
            swap(&mut world, line);
            released(|| {
                old.upgrade().is_none()
                    && (!with_pack || old_loot.upgrade().is_none())
                    && (!own_tags || old_tags.upgrade().is_none())
            });
            assert!(
                old.upgrade().is_none(),
                "round {round}: the generation before `{line}` is still held"
            );
            // 内置的那一份是进程里的静态值，本来就不释放。
            // The built-in value is a process static and is never freed.
            assert_eq!(
                old_loot.upgrade().is_none(),
                with_pack,
                "round {round}: the loot family before `{line}`"
            );
            // 上一代自己编译的标签集：世界换走、主控线程换了绑定以后没人拿着，释放了。
            // 内置的那一份同样是进程里的静态值。
            // The tag set the previous generation compiled for itself: once the world
            // swapped it out and the master thread rebound, nobody holds it and it is freed.
            // The built-in set is a process static as well.
            assert_eq!(
                old_tags.upgrade().is_none(),
                own_tags,
                "round {round}: the tag set before `{line}`"
            );
            assert_eq!(
                mc_bamboo_data::active_tags().id,
                world.global.packs.data.bound.tags.id,
                "round {round}: this thread reads the new generation after `{line}`"
            );
        }
        // 带包的这一代还是活的：函数、谓词、表和修饰器都在。
        // The generation with the pack works: function, predicate, table and modifier.
        world.run("clear @s");
        world.run("function test:gift");
        let sticks: i32 = world.region.players[&world.id]
            .inventory
            .slots
            .iter()
            .filter(|stack| stack.item == mc_bamboo_data::items::STICK)
            .map(|stack| stack.count)
            .sum();
        assert_eq!(sticks, 3, "round {round}");
    }
    // 标签没变的重载：新的一代沿用同一份标签集，不再编译一份。
    // A reload that leaves the tags alone: the new generation keeps the same tag set
    // instead of compiling another.
    let before = Arc::clone(&world.global.packs.data);
    swap(&mut world, "reload");
    assert!(!Arc::ptr_eq(&before, &world.global.packs.data));
    assert!(Arc::ptr_eq(
        &before.bound.tags,
        &world.global.packs.data.bound.tags
    ));
}

/// 六张表里任何一个条目解不出来、引用绑不上或者绕回自己，整个候选作废，世界留在原来
/// 那一代（官方 `ReloadableServerRegistries.reload`）。
///
/// One element of the six registries that fails to decode, a reference that does not bind
/// or one that loops back voids the whole candidate and the world keeps its generation
/// (official `ReloadableServerRegistries.reload`).
#[test]
fn a_bad_loot_element_voids_the_whole_candidate() {
    let cases: [(&str, &str, &str); 5] = [
        (
            "item_modifier/broken.json",
            r#"{"type": 7}"#,
            "decode failure",
        ),
        (
            "item_modifier/list.json",
            r#"[{"type": "minecraft:set_count", "count": 3}]"#,
            "the registry root is one typed function",
        ),
        (
            "predicate/dangling.json",
            r#"{"type": "minecraft:inverted", "term": "test:missing"}"#,
            "unbound reference",
        ),
        (
            "predicate/loop.json",
            r#"{"type": "minecraft:inverted", "term": "test:loop"}"#,
            "recursive reference",
        ),
        (
            "loot_table/dangling.json",
            r#"{"pools": [{"rolls": 1, "entries": [
                {"type": "minecraft:loot_table", "value": "test:missing"}]}]}"#,
            "unbound table",
        ),
    ];
    for (file, text, why) in cases {
        let packs = Packs::new("bad-loot");
        packs.pack("good");
        packs.write(
            "good/data/test/item_modifier/three.json",
            r#"{"type": "minecraft:set_count", "count": 3}"#,
        );
        let mut world = harness(&[], &[]);
        world.global.packs =
            PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
        world.global.publish(&mut world.region);
        let committed = Arc::clone(&world.global.packs.data);
        packs.write(&format!("good/data/test/{file}"), text);
        packs.write(
            "good/data/test/item_modifier/later.json",
            r#"{"type": "minecraft:set_count", "count": 4}"#,
        );
        world.run("reload");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while world.global.packs.pending.is_some() {
            assert!(std::time::Instant::now() < deadline, "reload timed out");
            super::tick(&mut world.global, &mut world.region);
            std::thread::yield_now();
        }
        assert!(
            Arc::ptr_eq(&committed, &world.global.packs.data),
            "{why}: the candidate was committed"
        );
        assert_eq!(world.count("commands.reload.failure"), 1, "{why}");
        assert!(committed.loot.item_modifier("test:three").is_some());
        assert!(committed.loot.item_modifier("test:later").is_none());
    }
}

/// 函数按新一代的标签编译：包里新加的方块标签在第一次加载时就能写进函数的 `if block`
/// （官方先装好标签再编译函数）。以前加载线程按上一代编译，新标签在解析期报
/// `arguments.block.tag.unknown`，整个函数加载不上。
///
/// Functions compile against the next generation's tags: a block tag the pack adds can
/// appear in a function's `if block` on the very first load (the official server loads
/// tags before it compiles functions). The loader used to compile against the previous
/// generation, so the new tag failed to parse with `arguments.block.tag.unknown` and the
/// whole function failed to load.
#[test]
fn functions_compile_against_the_tags_of_their_own_generation() {
    let packs = Packs::new("function-tags");
    packs.pack("t");
    packs.write(
        "t/data/test/tags/block/solid.json",
        r#"{"values": ["minecraft:glass"]}"#,
    );
    let y = flat::surface_y() + 3;
    packs.write(
        "t/data/test/function/probe.mcfunction",
        &format!(
            "execute if block 8 {y} 8 #test:solid run scoreboard players add #hit x 1
"
        ),
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    // 函数跑的时候读这个世界的标签：像世界线程那样绑上。
    // Running the function reads this world's tags: bind them the way the world thread does.
    let _bound = world.global.packs.data.bind();
    world.run(&format!("setblock 8 {y} 8 minecraft:glass"));
    world.run("function test:probe");
    assert_eq!(world.score("#hit"), Some(1));
}

/// 阶段 6 的分配计数测试：稳态下一刻的 `#tick` 不向分配器要内存。这里守的范围是执行器
/// 本身和它自己的三条命令——函数阶段的入口、任务队列和帧、`function`（单个函数和标签、
/// 嵌套调用）、`return <值>`、`return fail`、`return run function`，以及 `return` 丢掉的
/// 后续命令。跑三刻热身（队列和线程局部的缓冲长到够用），之后一百刻一次都不分配。
///
/// `/execute`（来源表是 `Vec`）和写计分板的命令（写时复制整张表）还会分配，见下一条
/// 测试记下的数字和 README 的已知限制。
///
/// The allocation-count test of stage 6: in the steady state a tick of `#tick` asks the
/// allocator for nothing. The scope pinned here is the executor itself and its own three
/// commands: the entry of the function phase, the task queue and frames, `function` (a
/// single function and a tag, nested calls), `return <value>`, `return fail`,
/// `return run function`, and the commands a `return` drops. Three warm-up ticks let the
/// queue and thread-local buffers grow; the next hundred ticks allocate nothing at all.
///
/// `/execute` (its source list is a `Vec`) and commands writing the scoreboard (the whole
/// board is copied on write) still allocate; see the numbers pinned by the next test and
/// the README's known limitations.
#[test]
fn a_steady_tick_of_functions_does_not_allocate() {
    let mut world = harness(
        &[
            (
                "a:tick",
                "function a:middle\nfunction #a:group\nreturn run function a:leaf\nfunction a:never",
            ),
            ("a:middle", "function a:leaf\nfunction a:fails\nreturn 7"),
            ("a:leaf", "return 3"),
            ("a:fails", "return fail"),
            ("a:never", "scoreboard players add #never x 1"),
            ("a:other", "function a:middle"),
        ],
        &[
            ("a:group", &["a:leaf", "a:fails"]),
            ("minecraft:tick", &["a:tick", "a:other"]),
        ],
    );
    world.global.packs.post_reload = false;
    for _ in 0..3 {
        super::tick(&mut world.global, &mut world.region);
    }
    let ((), allocations) = crate::alloc_count::allocations(|| {
        for _ in 0..100 {
            super::tick(&mut world.global, &mut world.region);
        }
    });
    assert_eq!(allocations, 0, "一百刻的 `#tick` 分配了 {allocations} 次");
    // `return run` 之后的命令确实被丢掉了，函数也确实在跑（不是空转）。
    // The command after `return run` really was dropped, and the functions really ran
    // (this is not an idle loop).
    assert_eq!(world.score("#never"), None);
    world.run("function a:middle");
    assert_eq!(world.count("commands.function.result"), 1);
}

/// 守住单来源条件和加分命令每刻的分配上限。
///
/// Bound allocations per tick for single-source conditions and score updates.
#[test]
fn the_commands_that_still_allocate_are_pinned() {
    let per_tick = |body: &str| {
        let mut world = harness(&[("a:tick", body)], &[("minecraft:tick", &["a:tick"])]);
        world.global.packs.post_reload = false;
        world.run("scoreboard players set #a x 1");
        for _ in 0..3 {
            super::tick(&mut world.global, &mut world.region);
        }
        let ((), allocations) = crate::alloc_count::allocations(|| {
            for _ in 0..100 {
                super::tick(&mut world.global, &mut world.region);
            }
        });
        assert_eq!(
            world.score("#a"),
            Some(if body.starts_with("scoreboard") {
                104
            } else {
                1
            })
        );
        assert!(Arc::ptr_eq(
            &world.region.global.scoreboard,
            world.global.scoreboard()
        ));
        allocations as f64 / 100.0
    };
    let execute = per_tick("execute if score #a x matches 1 run return 1");
    let scoreboard = per_tick("scoreboard players add #a x 1");
    eprintln!("allocations per tick: execute {execute}, scoreboard {scoreboard}");
    assert!(execute <= EXECUTE_ALLOCATIONS, "execute: {execute}");
    assert!(
        scoreboard <= SCOREBOARD_ALLOCATIONS,
        "scoreboard: {scoreboard}"
    );
}

/// 见 [`the_commands_that_still_allocate_are_pinned`]。
///
/// See [`the_commands_that_still_allocate_are_pinned`].
const EXECUTE_ALLOCATIONS: f64 = 0.0;
const SCOREBOARD_ALLOCATIONS: f64 = 0.0;

/// 官方 `ContextChain.tryFlatten`：最深一层没有 `executes` 的命令解析不了
/// （`command.unknown.command`）。`execute if function <名字>` 没有 `run` 就是这样：敲出来是解析
/// 错误，写在函数里整个函数加载不上。
///
/// Official `ContextChain.tryFlatten`: a command whose deepest layer has no `executes`
/// does not parse (`command.unknown.command`). `execute if function <name>` without
/// `run` is such a command: typed, it is a parse error; inside a function, the whole
/// function fails to load.
#[test]
fn execute_chains_without_an_executable_end_fail_to_parse() {
    let mut world = harness(&[("a:one", "return 1")], &[]);
    // 函数的每一行按这张命令图编译（`library::compile`）：解析失败，函数就加载不上。
    // Function lines compile through this command graph (`library::compile`): a parse
    // failure keeps the function from loading.
    let graph = &crate::command::commands().graph;
    assert!(graph.parse("execute if function a:one", 2).is_err());
    assert!(graph.parse("execute as @a run", 2).is_err());
    assert!(graph.parse("return run execute as @a", 2).is_err());
    assert!(graph.parse("execute as @a run say hi", 2).is_ok());
    assert!(graph.parse("execute if entity @a", 2).is_ok());
    assert!(graph.parse("return run execute if entity @a", 2).is_ok());
    world.run("execute if function a:one");
    assert_eq!(world.count("arguments.function.unknown"), 0);
    assert_eq!(world.count("command.unknown.command"), 1);
    assert_eq!(world.count("command.context.here"), 1);
    world.run("execute as @a");
    assert_eq!(world.count("command.unknown.command"), 2);
    assert_eq!(world.count("command.context.here"), 2);
}

/// 官方 `BuildContexts.execute`：`return run` 后面是以条件结尾的 `execute` 时，条件节点自己的
/// `executes` 是链尾，只对第一个来源执行，它的结果（通过时 1 或个数，失败时 0）就是函数的
/// 返回值。
///
/// Official `BuildContexts.execute`: when `return run` is followed by an `execute` ending
/// in a condition, the condition node's own `executes` is the tail, run for the first
/// source only, and its result (1 or the count when it passes, 0 when it fails) is the
/// function's return value.
#[test]
fn return_run_execute_ending_in_a_condition_returns_its_result() {
    let mut world = harness(
        &[
            (
                "a:cond",
                "return run execute if score #c x matches 1\nscoreboard players set #after x 1",
            ),
            ("a:count", "return run execute if data storage a:s l[]"),
        ],
        &[],
    );
    world.run("scoreboard players set #c x 1");
    world.run("execute store result score #r x run function a:cond");
    assert_eq!(world.score("#r"), Some(1));
    world.run("scoreboard players set #c x 0");
    world.run("execute store result score #r x run function a:cond");
    assert_eq!(world.score("#r"), Some(0), "失败的条件返回 0");
    world.run("execute store success score #s x run function a:cond");
    assert_eq!(world.score("#s"), Some(0));
    assert_eq!(world.score("#after"), None, "返回以后函数剩下的命令不执行");
    world.run("data merge storage a:s {l:[1,2,3]}");
    world.run("execute store result score #r x run function a:count");
    assert_eq!(world.score("#r"), Some(3));
}

/// 官方 `ExecuteCommand.storeValue`：`store` 的回调收下链尾的结果；链尾是条件时就是条件
/// 节点的结果（通过时 1 或个数，失败时 0，失败也写）。`run execute if …` 也一样，因为
/// `run` 只是重定向回根，整条还是一条链。
///
/// Official `ExecuteCommand.storeValue`: the `store` callback receives the tail's result;
/// with a condition at the tail that is the condition node's result (1 or the count on
/// success, 0 on failure, written on failure too). `run execute if ...` is the same since
/// `run` only redirects to the root and the whole line stays one chain.
#[test]
fn execute_store_takes_the_result_of_a_tail_condition() {
    let mut world = harness(&[], &[]);
    world.run("data merge storage a:s {l:[1,2,3]}");
    world.run("execute store result score #entities x if entity @a");
    assert_eq!(world.score("#entities"), Some(1));
    world.run("execute store result score #data x if data storage a:s l[]");
    assert_eq!(world.score("#data"), Some(3));
    world.run("scoreboard players set #fail x 99");
    world.run("execute store success score #fail x if score #data x matches 5");
    assert_eq!(world.score("#fail"), Some(0), "失败的条件也写 0");
    world.run("scoreboard players set #unless x 99");
    world.run("execute store result score #unless x unless data storage a:s l[]");
    assert_eq!(world.score("#unless"), Some(0));
    world.run("execute store result score #nested x run execute if data storage a:s l[]");
    assert_eq!(world.score("#nested"), Some(3));
}

/// 官方 `ExecuteCommand.checkScore`：任一边的持有者在计分项上没有分数时条件不成立（不是按
/// 0 算）。
///
/// Official `ExecuteCommand.checkScore`: when either holder has no score on its objective
/// the condition fails (it does not count as 0).
#[test]
fn score_conditions_on_a_missing_score_fail() {
    let mut world = harness(&[], &[]);
    world.run("scoreboard players set #zero x 0");
    let cases = [
        ("if score #missing x matches ..0", false),
        ("unless score #missing x matches 0", true),
        ("if score #missing x = #zero x", false),
        ("if score #zero x <= #missing x", false),
        ("unless score #zero x = #missing x", true),
        ("if score #zero x matches 0", true),
        ("if score #zero x = #zero x", true),
    ];
    for (condition, expected) in cases {
        world.run("scoreboard players set #hit x 0");
        world.run(&format!(
            "execute {condition} run scoreboard players set #hit x 1"
        ));
        assert_eq!(
            world.score("#hit"),
            Some(i32::from(expected)),
            "{condition}"
        );
    }
}

/// 官方 `DataCommands`：`/data` 的目标种类是 `get|merge|remove|modify` 后面那一个
/// （`storage` / `entity` / `block`），`from` 后面的是来源。数据包最常见的
/// `data modify storage … set from entity @s …` 写的是存储，不是实体。
///
/// Official `DataCommands`: the target kind of `/data` is the one right after
/// `get|merge|remove|modify` (`storage` / `entity` / `block`); the one after `from` is the
/// source. The most common data pack idiom `data modify storage ... set from entity @s
/// ...` writes the storage, not the entity.
#[test]
fn data_modify_storage_from_an_entity_writes_the_storage() {
    let mut world = harness(&[], &[]);
    // Bamboo 读不了玩家的 NBT（`commands.data.entity.invalid`），来源用一头猪。
    // Bamboo cannot read player NBT (`commands.data.entity.invalid`), so a pig is the source.
    world.run("summon minecraft:pig ~ ~ ~");
    world.run("data modify storage a:s pos set from entity @e[type=minecraft:pig,limit=1] Pos");
    let stored = match world.global.command_storage.get("a:s") {
        mc_bamboo_nbt::Tag::Compound(entries) => entries
            .iter()
            .find(|(key, _)| key == "pos")
            .map(|(_, value)| value.clone()),
        _ => None,
    };
    assert!(
        matches!(stored, Some(mc_bamboo_nbt::Tag::List(ref items)) if items.len() == 3),
        "{stored:?}"
    );
    assert!(crate::command::data::targets_storage(
        &crate::command::commands()
            .graph
            .parse(
                "data modify storage a:s pos set from entity @e[limit=1] Pos",
                2
            )
            .expect("解析得了")
    ));
}

#[test]
fn item_tags_rebind_only_when_there_are_named_results() {
    use mc_bamboo_data::tag_snapshot::TagSnapshot;
    use mc_bamboo_datapack::{Repository, ResourceManager};

    let packs = Packs::new("named-item-tags");
    let bind = |with_pack, previous: Option<&TagSnapshot>| {
        let mut repo = Repository::new(Some(packs.0.clone()));
        let sources = repo.reload();
        let mut selection = vec!["vanilla".to_owned()];
        if with_pack {
            selection.push("file/probe".to_owned());
        }
        repo.set_selected(&selection);
        let resources =
            ResourceManager::new(repo.selected_packs(), &sources, mc_bamboo_data::PACK_FILES)
                .unwrap();
        super::tag_overrides::build(&resources, previous, None).unwrap()
    };
    let filter = |path| {
        let meta = serde_json::json!({"pack":{"description":"probe","min_format":121,"max_format":121},
            "filter":{"block":[{"path":path}]}});
        packs.write("probe/pack.mcmeta", &meta.to_string());
    };
    let registry = "minecraft:item";
    let planks = "minecraft:planks";
    let food = "minecraft:armadillo_food";
    let vanilla = bind(false, None);
    assert_eq!(vanilla.group(registry).len(), 236);
    assert_eq!(vanilla.find(registry, planks).unwrap().len(), 13);
    filter("^tags/item/");
    let cold = bind(true, None);
    assert_eq!(cold.group(registry).len(), 16);
    assert!(cold.find(registry, planks).is_none());
    let unchanged = bind(true, Some(&vanilla));
    assert_eq!(vanilla, unchanged);
    filter("^tags/item/armadillo_food[.]json$");
    let deleted = bind(true, Some(&unchanged));
    assert_eq!(deleted.group(registry).len(), 235);
    assert_eq!(deleted.find(registry, food), None);
    assert_eq!(deleted.find(registry, planks).unwrap().len(), 13);
    filter("^tags/item/");
    packs.write(
        "probe/data/example/tags/item/empty.json",
        r#"{"values":[]}"#,
    );
    let one = bind(true, Some(&deleted));
    assert_eq!(one.group(registry).len(), 1);
    assert_eq!(one.find(registry, "example:empty"), Some(&[][..]));
    assert_eq!(one.find(registry, planks), None);
    std::fs::remove_file(packs.0.join("probe/data/example/tags/item/empty.json")).unwrap();
    assert_eq!(bind(true, Some(&one)), one);
    assert_eq!(bind(false, Some(&one)), vanilla);
}

#[test]
fn filtered_frozen_tags_keep_renumbered_paintings_and_trades_until_a_named_result() {
    let packs = Packs::new("frozen-empty");
    packs.pack("one");
    packs.write(
        "one/data/probe/painting_variant/aaa.json",
        r#"{"width":1,"height":1,"asset_id":"probe:aaa"}"#,
    );
    packs.write(
        "one/data/minecraft/tags/painting_variant/placeable.json",
        r#"{"replace":true,"values":["probe:aaa","minecraft:alban"]}"#,
    );
    packs.write(
        "one/data/minecraft/tags/villager_trade/armorer/level_1.json",
        r#"{"replace":true,"values":["minecraft:armorer/1/emerald_iron_boots"]}"#,
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    let check = |data: &DataGeneration, paintings: &[i32], trades: &[&str]| {
        assert_eq!(
            data.tag_snapshot
                .find("minecraft:painting_variant", "minecraft:placeable"),
            Some(paintings)
        );
        assert_eq!(
            data.loot
                .trade_set("minecraft:armorer/level_1")
                .unwrap()
                .entries,
            trades
        );
    };
    let old = Arc::clone(&world.global.packs.data);
    check(&old, &[0, 1], &["minecraft:armorer/1/emerald_iron_boots"]);
    packs.write("two/pack.mcmeta",
        r#"{"pack":{"description":"filter","min_format":121,"max_format":121},"filter":{"block":[{"path":"^tags/(painting_variant|villager_trade)/"}]}}"#);
    world.run("reload");
    world.global.packs.wait_for_reload();
    let kept = Arc::clone(&world.global.packs.data);
    assert_eq!(kept.id, old.id + 1);
    check(&kept, &[0, 1], &["minecraft:armorer/1/emerald_iron_boots"]);
    for tag in [
        "painting_variant/placeable",
        "villager_trade/armorer/level_1",
    ] {
        packs.write(
            &format!("two/data/minecraft/tags/{tag}.json"),
            r#"{"replace":true,"values":[]}"#,
        );
    }
    world.run("reload");
    world.global.packs.wait_for_reload();
    assert_eq!(world.global.packs.data.id, kept.id + 1);
    check(&world.global.packs.data, &[], &[]);
}

#[test]
fn structure_tags_reload_for_maps_variants_and_suggestions_without_network_ids() {
    use mc_bamboo_data::{expand_structure_map_destination as expand, tag_snapshot, variant};
    let packs = Packs::new("structure-tags");
    packs.pack("one");
    let path = "one/data/probe/tags/worldgen/structure/target.json";
    packs.write(path, r##"{"values":["#minecraft:eye_of_ender_located","minecraft:stronghold",{"id":"probe:missing","required":false}]}"##);
    packs.write(
        "one/data/minecraft/tags/worldgen/structure/cats_spawn_as_black.json",
        r##"{"replace":true,"values":["#probe:target"]}"##,
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    let old = Arc::clone(&world.global.packs.data);
    let check = |data: &DataGeneration, wanted: &str| {
        let _bound = data.bind();
        assert_eq!(expand("#probe:target").unwrap(), [wanted]);
        assert!(variant::any_structure_in_tag(
            "minecraft:cats_spawn_as_black",
            &mut |key| key == wanted
        ));
        assert!(
            !data
                .tag_snapshot
                .network_groups()
                .any(|(key, _)| key == "minecraft:worldgen/structure")
        );
        let mut seen = false;
        data.tag_snapshot.with_parser(|| {
            tag_snapshot::for_each_structure_tag(|key| seen |= key == "probe:target")
        });
        assert!(seen);
    };
    check(&old, "minecraft:stronghold");
    packs.write(path, r#"{"values":["minecraft:fortress"]}"#);
    world.run("reload");
    world.global.packs.wait_for_reload();
    check(&world.global.packs.data, "minecraft:fortress");
    check(&old, "minecraft:stronghold");
}

#[test]
fn pack_drop_view_resolves_player_team_inventory_and_sight() {
    use mc_bamboo_loot::{LootContext, LootParams};
    let packs = Packs::new("drop-player");
    packs.pack("one");
    packs.write(
        "one/data/probe/predicate/check.json",
        r#"{
        "type":"minecraft:entity_properties","entity":"this","predicate":{
            "minecraft:team":"blue",
            "minecraft:slots":{"hotbar.0":{"items":"minecraft:diamond"}},
            "minecraft:type_specific/player":{"looking_at":{"entity_type":"minecraft:cow"}}
        }}"#,
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    world.run("team add blue");
    world.run("team join blue Kitten");
    world.run("item replace entity @s hotbar.0 with diamond");
    let y = f64::from(flat::surface_y() + 1);
    world
        .region
        .entities
        .spawn(mc_bamboo_blocks::entity::Entity::cow(Vec3::new(
            8.5, y, 14.5,
        )));
    world.region.players.get_mut(&world.id).unwrap().pitch = 5.0;
    let check = |region: &Region| {
        let check = region
            .global
            .data
            .loot
            .predicate("probe:check")
            .unwrap()
            .unwrap();
        let view =
            crate::block_drops::ChunkLevel::new(&region.chunks, &region.global, region.facts);
        let mut params = LootParams::new(0.0);
        params.level = Some(&view);
        params.this_entity = Some(crate::interaction::level::player_loot_view(
            region,
            &region.players[&world.id],
        ));
        check
            .test(&LootContext::new(&params, region.random.source()))
            .unwrap()
    };
    assert!(check(&world.region));
    world.region.players.get_mut(&world.id).unwrap().head_yaw = 180.0;
    assert!(!check(&world.region));
    world.region.players.get_mut(&world.id).unwrap().head_yaw = 0.0;
    world
        .region
        .players
        .get_mut(&world.id)
        .unwrap()
        .inventory
        .slots[36] = mc_bamboo_protocol::item::ItemStack::empty();
    assert!(!check(&world.region));
}

#[test]
fn detached_drop_entities_use_live_uuid_water_support_and_nbt() {
    use mc_bamboo_blocks::entity::{Entity, fishing_hook::FishingHookCast};
    use mc_bamboo_loot::{EntityView, LootContext, LootParams};
    let packs = Packs::new("drop-entity");
    packs.pack("one");
    packs.write("one/data/probe/predicate/check.json", r#"{
        "type":"minecraft:entity_properties","entity":"this",
        "predicate":{"minecraft:flags":{"is_in_water":true},"minecraft:nbt":"{OnGround:1b,UUID:[I;0,0,0,79]}"}
    }"#);
    packs.write(
        "one/data/probe/predicate/scores.json",
        r#"{"type":"minecraft:entity_scores","entity":"this","scores":{"x":7}}"#,
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    let pos = Vec3::new(8.5, 64.0, 8.5);
    let hook = Entity::fishing_hook(&FishingHookCast {
        owner: 1,
        owner_uuid: [0; 16],
        owner_position: pos,
        owner_eye_y: pos.y,
        owner_yaw: 0.0,
        owner_pitch: 0.0,
        luck: 0,
        lure_speed: 0,
    });
    assert_eq!(
        mc_bamboo_blocks::archive::entity::write_entity(&hook.clone().split()).unwrap(),
        mc_bamboo_nbt::Tag::Compound(Vec::new())
    );
    let region = &world.region;
    let predicate = region
        .global
        .data
        .loot
        .predicate("probe:check")
        .unwrap()
        .unwrap();
    for mut entity in [Entity::cow(pos), hook] {
        entity.set_uuid(*Uuid::from_u128(79).as_bytes());
        entity.in_water = true;
        entity.on_ground = true;
        let mut actor = EntityView::new(entity.clone().split().public.kind.entity_type());
        crate::interaction::level::describe_nonplayer(
            &mut actor,
            &entity,
            &region.chunks,
            &region.global,
        );
        assert_eq!(
            actor.scoreboard_name.as_deref(),
            Some("00000000-0000-0000-0000-00000000004f")
        );
        assert_eq!(actor.on_pos, Some((8, 63, 8)));
        assert_eq!(actor.movement_affected_by_pos, Some((8, 63, 8)));
        let Some(mc_bamboo_nbt::Tag::Compound(entries)) = &actor.nbt else {
            panic!("missing predicate tag")
        };
        assert!(!entries.iter().any(|(key, _)| key == "id"));
        let mut params = LootParams::new(0.0);
        params.this_entity = Some(actor);
        assert!(
            predicate
                .test(&LootContext::new(&params, region.random.source()))
                .unwrap()
        );
    }
}

#[test]
fn named_item_bindings_and_recipe_candidates_commit_together() {
    let packs = Packs::new("transaction-item-tags");
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    let registry = "minecraft:item";
    let food = "minecraft:armadillo_food";
    let planks = "minecraft:planks";
    let filter = |path| {
        let meta = serde_json::json!({"pack":{"description":"probe","min_format":121,"max_format":121},"filter":{"block":[{"path":path}]}});
        packs.write("probe/pack.mcmeta", &meta.to_string());
    };
    let reload = |world: &mut Harness| {
        let sender = super::exec::Bound::current(&world.region, world.id);
        world
            .global
            .packs
            .request_reload(super::Selection::Discover, sender);
        world.global.packs.wait_for_reload();
    };
    assert_eq!(
        world.global.packs.data.tag_snapshot.group(registry).len(),
        236
    );
    filter("^tags/item/");
    reload(&mut world);
    let data = &world.global.packs.data;
    assert_eq!(data.id, 2);
    assert_eq!(data.tag_snapshot.group(registry).len(), 236);
    assert_eq!(data.tag_snapshot.find(registry, planks).unwrap().len(), 13);
    filter("^tags/item/armadillo_food[.]json$");
    reload(&mut world);
    let last = Arc::clone(&world.global.packs.data);
    assert_eq!(last.id, 3);
    assert_eq!(last.tag_snapshot.group(registry).len(), 235);
    assert!(last.tag_snapshot.find(registry, food).is_none());
    assert!(last.recipes.is_none());
    filter("^tags/item/");
    packs.write(
        "probe/data/example/tags/item/empty.json",
        r#"{"values":[]}"#,
    );
    reload(&mut world);
    assert!(Arc::ptr_eq(&world.global.packs.data, &last));
    assert_eq!(
        world
            .global
            .packs
            .data
            .tag_snapshot
            .find(registry, planks)
            .unwrap()
            .len(),
        13
    );
}

#[test]
fn a_recipe_override_changes_the_match_and_result_in_the_candidate_manager() {
    use mc_bamboo_data::{RecipeType, items};
    use mc_bamboo_protocol::item::ItemStack;
    use mc_bamboo_recipes::{CraftingInput, RecipeManager, assemble};
    let packs = Packs::new("replace-stick");
    packs.pack("probe");
    packs.write("probe/data/minecraft/recipe/stick.json",r##"{"type":"minecraft:crafting_shaped","key":{"#":"#minecraft:planks"},"pattern":["#","#"],"result":{"id":"minecraft:diamond","count":1}}"##);
    let packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    let manager = packs.data.recipes.as_ref().unwrap().registry.manager();
    let slots = [
        ItemStack::new(items::OAK_PLANKS, 3),
        ItemStack::new(items::OAK_PLANKS, 3),
    ];
    let input = CraftingInput::of(1, 2, &slots);
    let run = |manager: &RecipeManager<'_>| {
        let recipe = manager
            .get_recipe_for(RecipeType::Crafting, &input, None)
            .unwrap();
        assert_eq!(recipe.id, "minecraft:stick");
        assemble(recipe, &slots).unwrap()
    };
    assert_eq!(
        run(RecipeManager::global()),
        ItemStack::new(items::STICK, 4)
    );
    assert_eq!(run(manager), ItemStack::new(items::DIAMOND, 1));
    assert_eq!(manager.all().len(), 2042);
}

#[test]
fn reload_migrates_surviving_criteria_and_recipe_rewards_with_their_generation() {
    let packs = Packs::new("advancement-generation");
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    let path = "probe/data/probe/advancement/craft.json";
    packs.pack("probe");
    packs.write("probe/data/probe/recipe/gift.json",r#"{"type":"minecraft:crafting_shapeless","ingredients":["diamond_block"],"result":{"id":"minecraft:stick"}}"#);
    packs.write(
        "probe/data/probe/tags/recipe/inputs.json",
        r#"{"values":["minecraft:stick"]}"#,
    );
    let mut definition = serde_json::json!({"criteria":{"craft":{"trigger":"recipe_crafted","conditions":{"recipes":"#probe:inputs"}}},"rewards":{"recipes":["probe:gift"],"experience":5}});
    packs.write(path, &definition.to_string());
    fn reload(world: &mut Harness) {
        let sender = super::exec::Bound::current(&world.region, world.id);
        world
            .global
            .packs
            .request_reload(super::Selection::Discover, sender);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while world.global.packs.pending.is_some() {
            super::tick(&mut world.global, &mut world.region);
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
    }
    reload(&mut world);
    let id = world.id;
    let index = world
        .global
        .packs
        .data
        .advancements
        .tree()
        .index("probe:craft")
        .unwrap();
    crate::advancement_triggers::fire(
        &mut world.region,
        id,
        "minecraft:recipe_crafted",
        &serde_json::json!({"recipe_id":"minecraft:stick","ingredients":[]}),
    );
    let player = &world.region.players[&id];
    assert_eq!(player.experience.total, 5);
    assert!(player.recipe_book.contains("probe:gift"));
    let time = player.advancements.progress[&index].criteria["craft"];
    assert!(time.is_some());

    definition["criteria"]["extra"] = serde_json::json!({"trigger":"impossible"});
    packs.write(path, &definition.to_string());
    reload(&mut world);
    let index = world
        .global
        .packs
        .data
        .advancements
        .tree()
        .index("probe:craft")
        .unwrap();
    let player = &world.region.players[&id];
    assert_eq!(player.advancements.progress[&index].criteria["craft"], time);
    assert!(!player.advancements.progress[&index].is_done());
    assert_eq!(player.experience.total, 5);
    let previous = Arc::clone(&world.global.packs.data);
    definition["criteria"]["extra"] = serde_json::json!({"trigger":"probe:unknown"});
    packs.write(path, &definition.to_string());
    reload(&mut world);
    assert!(Arc::ptr_eq(&previous, &world.global.packs.data));
    world.run("advancement grant @s only probe:craft extra");
    assert!(world.region.players[&id].advancements.progress[&index].is_done());
    assert_eq!(world.region.players[&id].experience.total, 10);
    std::fs::remove_dir_all(packs.0.join("probe")).unwrap();
    reload(&mut world);
    assert!(
        world
            .global
            .packs
            .data
            .advancements
            .tree()
            .node("probe:craft")
            .is_none()
    );
    let file = crate::advancements::file_later(&world.region.players[&id])();
    assert!(!file.contains("probe:craft"));
}

#[test]
fn player_reward_uses_three_player_roster_and_outer_function_order() {
    let packs = Packs::new("advancement-reward-roster");
    packs.pack("probe");
    packs.write(
        "probe/data/probe/advancement/award.json",
        r#"{"criteria":{"once":{"trigger":"impossible"}},"rewards":{"function":"probe:reward"}}"#,
    );
    packs.write(
        "probe/data/probe/function/reward.mcfunction",
        "function probe:nested",
    );
    packs.write(
        "probe/data/probe/function/nested.mcfunction",
        "execute store result score #seen x if entity @a\nscoreboard players add @s x 1",
    );
    packs.write("probe/data/probe/function/outer.mcfunction", "advancement grant Second only probe:award\nscoreboard players operation #after x = Second x");

    let mut world = harness(&[], &[]);
    for (index, name) in [(2, "Second"), (3, "Third")] {
        let id = PlayerId(index);
        let player = Player::new(
            id,
            Uuid::from_u128(index as u128),
            name.into(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::default(),
        );
        world.region.insert_player(player);
    }
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    crate::advancements::reload(&mut world.region);
    world.run("function probe:outer");
    assert_eq!(world.score("#seen"), Some(3));
    assert_eq!(world.score("Second"), Some(1));
    assert_eq!(world.score("#after"), Some(1));
    world.run("advancement grant Second only probe:award");
    assert_eq!(world.score("Second"), Some(1));
    assert_eq!(world.region.players[&PlayerId(2)].permission_level, 0);
}

#[test]
fn a_top_level_recipe_command_finishes_its_triggered_reward_before_returning() {
    let packs = Packs::new("recipe-command-reward");
    packs.pack("probe");
    packs.write("probe/data/probe/advancement/award.json",
        r#"{"criteria":{"known":{"trigger":"recipe_unlocked","conditions":{"recipes":"minecraft:stick"}}},"rewards":{"function":"probe:award"}}"#);
    packs.write(
        "probe/data/probe/function/award.mcfunction",
        "scoreboard players add #count x 1",
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    crate::advancements::reload(&mut world.region);
    world.run("recipe give @s minecraft:stick");
    assert_eq!(world.score("#count"), Some(1));
    assert!(world.region.remote_advancements.is_empty());
}

/// 重载时在看片尾字幕的玩家不在任何岛上，带着旧进度树的下标回来：触发和推进之前先搬到当前
/// 这一棵，两棵树都有的进度留着。
///
/// A player watching the credits during a reload comes back with indices of the old tree: they
/// move to the current one before anything fires, keeping progress both trees have.
#[test]
fn a_player_that_missed_a_reload_moves_to_the_current_advancements() {
    let packs = Packs::new("advancement-missed-reload");
    packs.pack("probe");
    packs.write(
        "probe/data/probe/advancement/craft.json",
        r#"{"criteria":{"made":{"trigger":"recipe_crafted","conditions":{"recipes":"minecraft:stick"}}}}"#,
    );
    let mut world = harness(&[], &[]);
    let id = world.id;
    let built_in = world.global.packs.data.clone();
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    crate::advancements::reload(&mut world.region);
    world.run("advancement grant @s only minecraft:story/root");
    let craft = |region: &mut crate::region::Region| {
        crate::advancement_triggers::fire(
            region,
            id,
            "minecraft:recipe_crafted",
            &serde_json::json!({"recipe_id": "minecraft:stick", "ingredients": []}),
        );
        crate::inventory_triggers::broadcast(region, id);
        region.players.get_mut(&id).unwrap().entity_ticks = 20;
        crate::advancements::tick(region);
        crate::advancements::file_later(&region.players[&id])()
    };
    assert!(craft(&mut world.region).contains("probe:craft"));

    world.global.packs.data = built_in;
    world.global.publish(&mut world.region);
    let saved = craft(&mut world.region);
    assert!(saved.contains("minecraft:story/root"), "{saved}");
    assert!(!saved.contains("probe:craft"), "{saved}");
}

/// 官方 `ServerFunctionManager.getGameLoopSender`：`#tick` / `#load` 和计划事件的来源是服务器
/// 来源 `withPermission(GAMEMASTER)`，不是控制台的 4 级，也不随 `function-permission-level`。
///
/// Vanilla `ServerFunctionManager.getGameLoopSender`: the source of `#tick` / `#load` and
/// scheduled events is the server source `withPermission(GAMEMASTER)`, not the console's
/// level 4, and does not follow `function-permission-level`.
#[test]
fn the_game_loop_sender_is_a_silent_gamemaster() {
    let region = Region::new(2, 20, false);
    let sender = crate::datapack::game_loop_sender(&region);
    assert_eq!(
        sender.permission,
        Some(mc_bamboo_command::permission::GAMEMASTERS)
    );
    assert!(sender.silent);
    assert_eq!(
        sender.enter(|| crate::command::source::level(&region, sender.id)),
        mc_bamboo_command::permission::GAMEMASTERS
    );
}

#[test]
fn workstation_fuel_matches_live_nbt_before_consumption() {
    use mc_bamboo_blocks::{
        BlockEntity, World,
        behaviour::machines::{BrewingStandEntity, FurnaceEntity},
    };
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{CookingKind, blocks, items};
    use mc_bamboo_protocol::item::ItemStack;
    let packs = Packs::new("workstation-nbt");
    packs.pack("one");
    for (name, condition) in [
        (
            "cooking/time_coal",
            r#"{"type":"minecraft:match_block","blocks":"minecraft:furnace","nbt":"{id:'minecraft:furnace',x:12,y:65,z:-3,lit_time_remaining:0,Items:[{Slot:1b,id:'minecraft:coal'},{Slot:0b,id:'minecraft:raw_iron'}]}"}"#,
        ),
        (
            "brewing/uses_default",
            r#"{"type":"minecraft:location_check","predicate":{"block":{"nbt":"{id:'minecraft:brewing_stand',y:66,Fuel:0,BrewTime:0,Items:[{Slot:4b,id:'minecraft:blaze_powder'}]}"}}}"#,
        ),
    ] {
        packs.write(&format!("one/data/minecraft/context_int_provider/{name}.json"),
            &format!(r#"{{"type":"minecraft:conditional","condition":{condition},"on_true":37,"on_false":11}}"#));
    }
    let mut harness = harness(&[], &[]);
    harness.global.packs =
        PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    let _bound = harness.global.packs.data.bind();
    harness.global.publish(&mut harness.region);
    let recipes = harness.region.global.data.recipe_source();
    let pos = BlockPos::new(12, 65, -3);
    harness.region.chunks.set_block(pos, blocks::FURNACE);
    harness
        .region
        .chunks
        .set_block(pos.above(), blocks::BREWING_STAND);
    let (mut level, ticks) = harness.region.block_level();
    let mut recording = mc_bamboo_blocks::recording::Recording::new(&mut level);
    let mut world = World::new(&mut recording, ticks);
    for (input, expected) in [(items::RAW_IRON, 37), (items::RAW_GOLD, 11)] {
        let mut furnace = FurnaceEntity::new(pos, CookingKind::Smelting);
        furnace.bind_recipes(&recipes);
        furnace.set_item(0, ItemStack::new(input, 1));
        furnace.set_item(1, ItemStack::new(items::COAL, 1));
        furnace.tick(&mut world);
        assert_eq!(furnace.data(1), expected);
        assert!(furnace.item(1).is_empty());
    }
    let mut stand = BrewingStandEntity::new(pos.above());
    stand.bind_recipes(&recipes);
    stand.set_item(4, ItemStack::new(items::BLAZE_POWDER, 1));
    stand.tick(&mut world);
    assert_eq!(stand.data(3), 37);
}

#[test]
fn workstation_fuel_uses_the_machine_position_and_consumes_each_random_number_once() {
    use mc_bamboo_blocks::{
        BlockEntity, LegacyRandom, World,
        behaviour::machines::{BrewingStandEntity, FurnaceEntity},
    };
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{CookingKind, blocks, items};
    use mc_bamboo_protocol::item::ItemStack;
    let packs = Packs::new("workstation");
    packs.pack("one");
    for (kind, name, text) in [
        (
            "int",
            "cooking/time_coal",
            r#"{"type":"minecraft:conditional","condition":{"type":"minecraft:location_check","predicate":{"position":{"x":12.5,"y":65.5,"z":-2.5},"dimension":"minecraft:overworld"}},"on_true":{"type":"minecraft:uniform","min":202,"max":305},"on_false":11}"#,
        ),
        (
            "float",
            "cooking/speed_default",
            r#"{"type":"minecraft:uniform","min":1.0,"max":2.0}"#,
        ),
        (
            "int",
            "brewing/uses_default",
            r#"{"type":"minecraft:conditional","condition":{"type":"minecraft:weather_check","raining":false},"on_true":9,"on_false":13}"#,
        ),
        ("float", "brewing/speed_default", "2.5"),
    ] {
        packs.write(
            &format!("one/data/minecraft/context_{kind}_provider/{name}.json"),
            text,
        );
    }
    let mut harness = harness(&[], &[]);
    harness.global.packs =
        PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    let _bound = harness.global.packs.data.bind();
    harness.global.publish(&mut harness.region);
    let recipes = harness.region.global.data.recipe_source();
    let pos = BlockPos::new(12, 65, -3);
    let stand_pos = pos.above();
    harness.region.chunks.set_block(pos, blocks::FURNACE);
    harness
        .region
        .chunks
        .set_block(stand_pos, blocks::BREWING_STAND);
    let (mut level, ticks) = harness.region.block_level();
    let mut recording = mc_bamboo_blocks::recording::Recording::new(&mut level);
    let mut world = World::new(&mut recording, ticks);
    let mut furnace = FurnaceEntity::new(pos, CookingKind::Smelting);
    furnace.bind_recipes(&recipes);
    furnace.set_item(0, ItemStack::new(items::RAW_IRON, 1));
    furnace.set_item(1, ItemStack::new(items::COAL, 1));
    let expected = LegacyRandom::new(347);
    world.random().set_seed(347);
    furnace.tick(&mut world);
    assert_eq!(furnace.data(1), 202 + expected.next_int(104));
    assert_eq!(furnace.speed_multiplier(), 1.0 + expected.next_float());
    assert_eq!(world.random().next_int(10000), expected.next_int(10000));
    let mut stand = BrewingStandEntity::new(stand_pos);
    stand.bind_recipes(&recipes);
    stand.set_item(4, ItemStack::new(items::BLAZE_POWDER, 1));
    stand.tick(&mut world);
    assert_eq!(stand.data(3), 9);
    assert_eq!(stand.observed_facts().speed_multiplier, 2.5_f32.to_bits());
}

#[test]
fn compost_layers_follow_the_stack_and_the_interacting_entity() {
    use mc_bamboo_blocks::{
        BlockHit, BlockState,
        interact::use_item_on_with_stack,
        level::{CompostAttempt, CompostInput, CompostSource, Level},
        state::LEVEL_COMPOSTER,
    };
    use mc_bamboo_core::{BlockPos, Direction, Hand};
    use mc_bamboo_data::{blocks, items, registries::data_component_type::COMPOSTABLE};
    use mc_bamboo_protocol::{
        components::{ComponentValue, value::ResolvableInt},
        item::ItemStack,
    };

    let packs = Packs::new("compost");
    packs.pack("one");
    packs.write("one/data/minecraft/context_int_provider/compostable/low.json", r#"{
        "type":"number_dispatcher","cases":[
            {"condition":{"type":"minecraft:entity_properties","entity":"interacting_entity","predicate":{"minecraft:entity_type":"minecraft:player"}},"value":3},
            {"condition":{"type":"minecraft:entity_properties","entity":"interacting_entity","predicate":{"minecraft:entity_type":"minecraft:villager"}},"value":4},
            {"condition":{"type":"minecraft:match_block","blocks":"minecraft:composter","state":{"level":"3"}},"value":5}
        ],"default":0}"#);
    let mut harness = harness(&[], &[]);
    harness.global.packs =
        PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    let _bound = harness.global.packs.data.bind();
    harness.global.publish(&mut harness.region);
    let mut actor = crate::interaction::actor_of(&harness.region.players[&harness.id], harness.id);
    actor.main_hand = items::WHEAT_SEEDS;
    let pos = BlockPos::new(12, 65, -3);
    let hit = BlockHit {
        pos,
        face: Direction::Up,
        location: Vec3::new(12.5, 66.0, -2.5),
        inside: false,
    };
    harness.region.chunks.set_block(pos, blocks::COMPOSTER);
    let (mut level, ticks) = harness.region.block_level();
    let mut stack = ItemStack::new(items::WHEAT_SEEDS, 1);
    use_item_on_with_stack(&mut level, ticks, &actor, Hand::Main, &hit, &stack);
    assert_eq!(level.block_state(pos).get(LEVEL_COMPOSTER), 3);
    let input = CompostInput::Custom(ResolvableInt::Reference("minecraft:compostable/low".into()));
    let attempt = CompostAttempt {
        pos,
        state: BlockState(blocks::COMPOSTER).with(LEVEL_COMPOSTER, 3),
        input: &input,
        source: None,
    };
    assert_eq!(level.compost_layers(attempt), Some(5));
    assert_eq!(
        mc_bamboo_blocks::recording::Recording::new(&mut level).compost_layers(attempt),
        Some(5)
    );
    assert_eq!(
        level.compost_layers(CompostAttempt {
            source: Some(CompostSource::Villager(actor.position)),
            ..attempt
        }),
        Some(4)
    );
    stack.removed.push(COMPOSTABLE);
    use_item_on_with_stack(&mut level, ticks, &actor, Hand::Main, &hit, &stack);
    assert_eq!(level.block_state(pos).get(LEVEL_COMPOSTER), 3);
    actor.main_hand = items::STONE;
    let mut stack = ItemStack::new(items::STONE, 1);
    let mut value = Vec::new();
    ComponentValue::Compostable(ResolvableInt::Constant(i32::MAX)).write(&mut value);
    stack.added.push((COMPOSTABLE, value));
    use_item_on_with_stack(&mut level, ticks, &actor, Hand::Main, &hit, &stack);
    assert_eq!(level.block_state(pos).get(LEVEL_COMPOSTER), 0);
}

#[test]
fn filtering_a_core_item_tag_rebinds_unchanged_recipe_files() {
    use mc_bamboo_data::{RecipeType, items};
    use mc_bamboo_protocol::item::ItemStack;
    use mc_bamboo_recipes::{CraftingInput, RecipeManager};
    let packs = Packs::new("filter-planks");
    packs.write(
        "one/pack.mcmeta",
        r#"{
        "pack":{"description":"planks","min_format":121,"max_format":121},
        "filter":{"block":[{"namespace":"minecraft","path":"^tags/item/planks[.]json$"}]}
    }"#,
    );
    packs.write(
        "one/data/minecraft/tags/item/planks.json",
        r#"{"values":["minecraft:diamond"]}"#,
    );
    let state = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    let makes_sticks = |manager: &RecipeManager<'_>, item| {
        let slots = [ItemStack::new(item, 1), ItemStack::new(item, 1)];
        manager
            .get_recipe_for(RecipeType::Crafting, &CraftingInput::of(1, 2, &slots), None)
            .is_some_and(|recipe| recipe.id == "minecraft:stick")
    };
    let recipes = state.data.recipe_source();
    assert!(makes_sticks(RecipeManager::global(), items::OAK_PLANKS));
    assert!(!makes_sticks(RecipeManager::global(), items::DIAMOND));
    assert!(makes_sticks(recipes.manager(), items::DIAMOND));
    assert!(!makes_sticks(recipes.manager(), items::OAK_PLANKS));
}

/// `/debug function`：照 `DebugCommand.Tracer` 的格式把函数里每条命令、调用、返回值、发给来源的
/// 消息和错误写进 `debug/debug-trace-*.txt`，发起人收到 `success.single`。
///
/// `/debug function` writes each command, call, return value, message to the source and
/// error of the functions into `debug/debug-trace-*.txt` in the `DebugCommand.Tracer` format,
/// and the sender gets `success.single`.
#[test]
fn debug_function_traces_commands_calls_returns_messages_and_errors() {
    let mut world = harness(
        &[
            (
                "a:f",
                "scoreboard players set #v x 3\nfunction a:g\nscoreboard players get #nobody x",
            ),
            ("a:g", "scoreboard players add #v x 1"),
        ],
        &[],
    );
    let server = std::env::temp_dir().join(format!("bamboo-debug-trace-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&server);
    world.global.profilers.server_dir = Some(server.clone());
    world
        .region
        .players
        .get_mut(&world.id)
        .expect("玩家在")
        .permission_level = 4;
    world.run("debug function a:f");
    assert_eq!(world.score("#v"), Some(4));
    assert_eq!(world.count("commands.debug.function.success.single"), 1);
    // 函数里的反馈都进了追踪，没有发给玩家。
    // The feedback inside the function went into the trace, not to the player.
    assert_eq!(world.count("commands.scoreboard.players.set.success"), 0);
    assert_eq!(world.count("commands.function.scheduled.single"), 0);
    let debug = server.join("debug");
    let read = || {
        let entry = std::fs::read_dir(&debug).ok()?.next()?.ok()?;
        let text = std::fs::read_to_string(entry.path()).ok()?;
        text.ends_with('\n').then_some((entry.file_name(), text))
    };
    let mut found = None;
    for _ in 0..200 {
        found = read();
        if found.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (name, text) = found.expect("追踪文件写出来了");
    let name = name.to_string_lossy().into_owned();
    assert!(
        name.starts_with("debug-trace-") && name.ends_with(".txt"),
        "{name}"
    );
    let line = if cfg!(windows) { "\r\n" } else { "\n" };
    let expected = [
        "a:f",
        "    [F] a:f size=3",
        "        [C] scoreboard players set #v x 3",
        "            [M] Set [x] for #v to 3",
        "        [R = 3] scoreboard players set #v x 3",
        "        [C] function a:g",
        "            [M] Running function a:g",
        "        [F] a:g size=1",
        "            [C] scoreboard players add #v x 1 -> 4",
        "        [C] scoreboard players get #nobody x",
        "            [E] Can't get value of x for #nobody; none is set                [M] Can't get value of x for #nobody; none is set",
        "",
    ]
    .join(line);
    assert_eq!(text, expected);
    let _ = std::fs::remove_dir_all(&server);
}

/// 不存档的世界没有服务器目录：照官方建文件失败的分支报 `traceFailed`，不跑函数，结果照发。
///
/// An unsaved world has no server directory: like vanilla's failed file branch it reports
/// `traceFailed`, runs no function, and still sends the result.
#[test]
fn debug_function_without_a_server_directory_reports_the_failed_trace() {
    let mut world = harness(&[("a:f", "scoreboard players set #v x 3")], &[]);
    world
        .region
        .players
        .get_mut(&world.id)
        .expect("玩家在")
        .permission_level = 4;
    world.run("debug function a:f");
    assert_eq!(world.score("#v"), None);
    assert_eq!(world.count("commands.debug.function.traceFailed"), 1);
    assert_eq!(world.count("commands.debug.function.success.multiple"), 1);
    world.run("return run debug function a:f");
    assert_eq!(world.count("commands.debug.function.noReturnRun"), 1);
}

/// 只有原版包时，按标签文件现场展开的每个交易集和生成器导出的展开表逐条相同（官方
/// `TagLoader.build` 的顺序决定村民抽到哪条交易）。
///
/// With only the vanilla pack, every trade set expanded from the tag files on the spot equals the
/// generator's expansion entry by entry (the order of official `TagLoader.build` decides which
/// trade a villager draws).
#[test]
fn trade_tags_expanded_at_load_match_the_generated_trade_sets() {
    let packs = Packs::new("trade-parity");
    let mut repository = mc_bamboo_datapack::Repository::new(Some(packs.0.clone()));
    let sources = repository.reload();
    repository.set_selected(&["vanilla".to_owned()]);
    let resources = mc_bamboo_datapack::ResourceManager::new(
        repository.selected_packs(),
        &sources,
        mc_bamboo_data::PACK_FILES,
    )
    .unwrap();
    let frozen = super::world_registries::FrozenTrades::default();
    let layer = super::table_overrides::trade_layer(&resources, Some(&frozen))
        .unwrap()
        .unwrap();
    let mut layers = mc_bamboo_loot::data::Layers::default();
    layers.set_trades(layer);
    let data = mc_bamboo_loot::LootData::new(Arc::default(), layers);
    for (name, expected) in mc_bamboo_data::villager::TRADE_SET_ENTRIES {
        let set = data.trade_set(name).unwrap();
        assert_eq!(set.entries, *expected, "{name}");
    }
}

/// 包加的交易、改过的交易标签和新的交易集决定村民的交易。交易和交易集开世界时冻结，`/reload`
/// 不重读；交易标签随 `/reload` 换。
///
/// Trades added by a pack, edited trade tags and a new trade set decide villager offers. Trades and
/// trade sets are frozen when the world opens and `/reload` does not reread them; trade tags change
/// with `/reload`.
#[test]
fn pack_trades_are_frozen_while_trade_tags_reload() {
    use mc_bamboo_loot::trade::{TradeParams, TradeSet, add_offers_from_trade_set_in};

    let packs = Packs::new("villager-trades");
    packs.pack("probe");
    let trade = |uses: i32| {
        format!(
            r#"{{"gives":{{"id":"minecraft:diamond"}},"max_uses":{uses},"wants":{{"id":"minecraft:emerald","count":2}}}}"#
        )
    };
    packs.write("probe/data/probe/villager_trade/diamond.json", &trade(3));
    packs.write(
        "probe/data/minecraft/tags/villager_trade/armorer/level_1.json",
        r#"{"replace":true,"values":["probe:diamond"]}"#,
    );
    packs.write(
        "probe/data/probe/trade_set/custom.json",
        r#"{"amount":1,"trades":["probe:diamond","minecraft:armorer/1/emerald_iron_boots"]}"#,
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    let offers = |data: &DataGeneration, set: &str| {
        let loot = &data.loot;
        let set = loot.scope(|| TradeSet::parse(set)).unwrap();
        let params = TradeParams {
            world_seed: 0,
            origin: mc_bamboo_loot::Position {
                x: 0.0,
                y: 64.0,
                z: 0.0,
            },
            villager_type: "minecraft:plains",
        };
        let random = mc_bamboo_blocks::random::LegacyRandom::new(0);
        let mut offers = Vec::new();
        add_offers_from_trade_set_in(loot, &set, &params, None, &random, &mut offers).unwrap();
        (set.entries.clone(), offers)
    };
    let data = Arc::clone(&world.global.packs.data);
    let (entries, offers_now) = offers(&data, "minecraft:armorer/level_1");
    assert_eq!(entries, ["probe:diamond"]);
    assert_eq!(offers_now.len(), 1);
    assert_eq!(offers_now[0].result.item, mc_bamboo_data::items::DIAMOND);
    assert_eq!(offers_now[0].cost_a.item, mc_bamboo_data::items::EMERALD);
    assert_eq!(offers_now[0].cost_a.count, 2);
    assert_eq!(offers_now[0].max_uses, 3);
    let (entries, _) = offers(&data, "probe:custom");
    assert_eq!(
        entries,
        ["probe:diamond", "minecraft:armorer/1/emerald_iron_boots"]
    );
    // 没动的交易集照旧。
    // Trade sets left alone are unchanged.
    let (entries, _) = offers(&data, "minecraft:armorer/level_2");
    assert_eq!(
        entries,
        mc_bamboo_data::villager::trade_set_entries("minecraft:armorer/level_2").unwrap()
    );

    packs.write("probe/data/probe/villager_trade/diamond.json", &trade(9));
    packs.write(
        "probe/data/minecraft/tags/villager_trade/armorer/level_1.json",
        r#"{"replace":true,"values":["minecraft:armorer/1/emerald_iron_boots","probe:diamond"]}"#,
    );
    let sender = super::exec::Bound::current(&world.region, world.id);
    world
        .global
        .packs
        .request_reload(super::Selection::Discover, sender);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while world.global.packs.pending.is_some() {
        super::tick(&mut world.global, &mut world.region);
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    let reloaded = Arc::clone(&world.global.packs.data);
    assert!(!Arc::ptr_eq(&data, &reloaded));
    assert!(Arc::ptr_eq(
        data.trades.as_ref().unwrap(),
        reloaded.trades.as_ref().unwrap()
    ));
    // 标签换了：两条都在，原版的这一级抽两条，都抽到。交易本身还是开世界时那一份（3 次）。
    // The tag changed: both are in and this vanilla level draws two, so both come out. The trade
    // itself is still the one from when the world opened (3 uses).
    let (entries, offers_after) = offers(&reloaded, "minecraft:armorer/level_1");
    assert_eq!(
        entries,
        ["minecraft:armorer/1/emerald_iron_boots", "probe:diamond"]
    );
    assert_eq!(offers_after.len(), 2);
    assert!(
        offers_after
            .iter()
            .any(|offer| offer.result.item == mc_bamboo_data::items::DIAMOND && offer.max_uses == 3)
    );
}

/// 包里的交易集直接点名一个不存在的交易时，世界打不开。
///
/// A pack trade set naming a trade that does not exist keeps the world from opening.
#[test]
fn a_trade_set_naming_a_missing_trade_fails_the_world() {
    let packs = Packs::new("villager-trades-missing");
    packs.pack("probe");
    packs.write(
        "probe/data/probe/trade_set/broken.json",
        r#"{"amount":1,"trades":["probe:absent"]}"#,
    );
    let error = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2)
        .err()
        .expect("the world must not open")
        .to_string();
    assert!(
        error.contains("Failed to get element probe:absent from registry minecraft:villager_trade"),
        "{error}"
    );
}

/// 包改时间线和时间线标签，开世界后服务端读的环境属性跟着走：`#in_nether` 加上 `day` 后下界的
/// 天光按 `day` 的乘子变、怪物会燃烧；改过的村民日程整天都是工作。不碰时间线的世界走快路径。
///
/// A pack changes timelines and the timeline tags, and the environment attributes the server reads
/// follow once the world opens: with `day` added to `#in_nether` the Nether's sky light follows the
/// `day` multiplier and monsters burn; the edited villager schedule works all day. Worlds leaving
/// timelines alone take the fast path.
#[test]
fn pack_timelines_drive_the_environment_attributes() {
    use mc_bamboo_blocks::entity::mob::brain::Activity;
    use mc_bamboo_data::dimension::{DimId, DimensionFacts};

    let packs = Packs::new("timelines");
    packs.pack("dusk");
    packs.write(
        "dusk/data/minecraft/tags/timeline/in_nether.json",
        r#"{"values": ["minecraft:day"]}"#,
    );
    packs.write(
        "dusk/data/minecraft/timeline/villager_schedule.json",
        r#"{"clock": "minecraft:overworld", "period_ticks": 24000, "tracks": {
            "minecraft:gameplay/villager_activity": {"keyframes": [{"ticks": 0, "value": "minecraft:work"}]}
        }}"#,
    );
    let mut world = harness(&[], &[]);
    world
        .global
        .clock_named_mut("minecraft:overworld")
        .expect("the overworld clock")
        .set_total_ticks(18_000);
    assert!(!world.global.packs.data.bound.registries_have_timelines());
    assert_eq!(world.global.sky_darken_of(DimId::Nether), 11);
    assert_eq!(world.global.villager_activity(), Activity::Rest);

    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    assert!(world.global.packs.data.bound.registries_have_timelines());
    let factor = mc_bamboo_blocks::sky::day_sky_light_factor(18_000);
    assert!(factor < 1.0);
    assert_eq!(
        world.global.sky_darken_of(DimId::Nether),
        (15.0 - 4.0 * factor) as i32
    );
    assert_eq!(world.global.villager_activity(), Activity::Work);
    // 包里的文件整条替换时间线，幼年村民的轨道没了，属性停在缺省的 `idle`。
    // The pack file replaces the whole timeline, so the baby track is gone and the attribute stays
    // at its `idle` default.
    assert_eq!(world.global.baby_villager_activity(), Activity::Idle);
    let _bound = world.global.packs.data.bind();
    let nether = DimensionFacts::of(DimId::Nether);
    let end = DimensionFacts::of(DimId::End);
    assert!(mc_bamboo_blocks::sky::monsters_burn_in(nether, 1_000));
    assert!(!mc_bamboo_blocks::sky::monsters_burn_in(nether, 18_000));
    assert!(!mc_bamboo_blocks::sky::monsters_burn_in(end, 1_000));
    // 月相时间线没加进 `#in_nether`，下界停在缺省满月。
    // The moon timeline is not in `#in_nether`, so the Nether stays at the full-moon default.
    assert_eq!(
        mc_bamboo_blocks::sky::moon_brightness_in(nether, 4 * 24_000),
        1.0
    );
    assert_eq!(
        mc_bamboo_blocks::sky::villager_activity_in(end, 18_000),
        Activity::Work
    );
}

/// `/time` 的时间标记和时间线跟着包走：改过的 `day` 换了周期、只留包里写的标记，`/time set` 按
/// `ClockTimeMarker.resolveTimeToMoveTo` 走到下一次出现，`/time query` 按新周期折回。
///
/// `/time` markers and timelines follow the packs: the edited `day` changes its period and keeps
/// only the pack's markers, `/time set` moves forward to the next occurrence after
/// `ClockTimeMarker.resolveTimeToMoveTo`, and `/time query` wraps with the new period.
#[test]
fn time_markers_and_timelines_follow_pack_timelines() {
    let packs = Packs::new("time-markers");
    packs.pack("dawn");
    packs.write(
        "dawn/data/minecraft/timeline/day.json",
        r#"{"clock": "minecraft:overworld", "period_ticks": 12000,
            "time_markers": {"probe:dawn": {"ticks": 500, "show_in_commands": true}}}"#,
    );
    packs.write(
        "dawn/data/probe/timeline/once.json",
        r#"{"clock":"minecraft:overworld","time_markers":{"probe:start":{"ticks":7}}}"#,
    );
    let mut world = harness(&[], &[]);
    world.run("time set probe:dawn");
    assert_eq!(world.count("commands.time.no_time_marker_found"), 1);

    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    let _binding = world.global.packs.data.bind();
    world.run("time set 1000");
    world.run("time set probe:dawn");
    assert_eq!(world.count("commands.time.set.time_marker"), 1);
    // 1000 % 12000 = 1000，到 500 要走 12000 - 500 刻。 / 11500 ticks to the next 500.
    assert_eq!(world.global.clock().total_ticks, 12_500);
    world.run("time set probe:dawn");
    assert_eq!(world.count("commands.time.set.already_at_time_marker"), 1);
    // 包里的 `day` 没写 `noon`，核心标记跟着整条时间线被替换掉。
    // The pack's `day` has no `noon`; the core markers went with the replaced timeline.
    world.run("time set minecraft:noon");
    assert_eq!(world.count("commands.time.no_time_marker_found"), 2);
    world.run("execute store result score #day x run time query minecraft:day");
    assert_eq!(world.score("#day"), Some(500));
    world.run("execute store result score #laps x run time query minecraft:day repetition");
    assert_eq!(world.score("#laps"), Some(1));
    // 月相时间线没改，周期还是 192000。 / The moon timeline is unchanged: period 192000.
    world.run("execute store result score #moon x run time query minecraft:moon");
    assert_eq!(world.score("#moon"), Some(12_500));
    world.run("time set probe:start");
    assert_eq!(world.global.clock().total_ticks, 7);
    world.run("execute store result score #once x run time query probe:once");
    assert_eq!(world.score("#once"), Some(7));
}

#[test]
fn inserted_timeline_rebinds_dimension_tags_and_moves_the_sleep_marker() {
    use mc_bamboo_core::DimId;
    let packs = Packs::new("early-timeline");
    packs.pack("early");
    packs.write(
        "early/data/probe/timeline/aaa.json",
        r#"{"clock":"minecraft:overworld","period_ticks":200,
            "time_markers":{"minecraft:wake_up_from_sleep":30},
            "tracks":{"minecraft:gameplay/sky_light_level":{"keyframes":[{"ticks":0,"value":9.0}]}}}"#,
    );
    packs.write(
        "early/data/minecraft/timeline/day.json",
        r#"{"clock":"minecraft:overworld"}"#,
    );
    packs.write(
        "early/data/minecraft/tags/timeline/in_nether.json",
        r#"{"values":["probe:aaa"]}"#,
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    let tags = &world.global.packs.data.tag_snapshot;
    assert_eq!(
        tags.find("minecraft:timeline", "minecraft:in_nether"),
        Some(&[4, 0][..])
    );
    assert_eq!(world.global.sky_darken_of(DimId::Nether), 6);
    world.run("time set 31");
    assert!(crate::sleep::skip_night(&mut world.global, true, false));
    assert_eq!(world.global.clock().total_ticks, 230);
    crate::sleep::skip_night(&mut world.global, true, false);
    assert_eq!(world.global.clock().total_ticks, 230);
}

#[test]
fn island_clock_snapshot_matches_lockstep_across_master_ticks() {
    use mc_bamboo_data::{
        dimension::{DimId, DimensionFacts},
        timeline::{Attribute, Value},
    };
    let packs = Packs::new("clock-pages");
    packs.pack("time");
    packs.write("time/data/probe/world_clock/alpha.json", "{}");
    for (name, clock) in [("a", "probe:alpha"), ("b", "minecraft:the_end")] {
        packs.write(
            &format!("time/data/probe/timeline/{name}.json"),
            &format!(
                r#"{{
                "clock":"{clock}","period_ticks":20,
                "tracks":{{"minecraft:gameplay/sky_light_level":{{"keyframes":[
                    {{"ticks":0,"value":4}},{{"ticks":10,"value":14}}]}}}}
            }}"#
            ),
        );
    }
    packs.write(
        "time/data/minecraft/tags/timeline/in_nether.json",
        r#"{"values":["probe:a"]}"#,
    );
    packs.write(
        "time/data/minecraft/tags/timeline/in_end.json",
        r#"{"values":["probe:b"]}"#,
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.init_clocks();
    let _bound = world.global.bind_data();
    world.global.publish(&mut world.region);
    world.run("time of probe:alpha set 2");
    world.run("time of minecraft:the_end set 5");
    let sample = || {
        [DimId::Nether, DimId::End].map(|dim| {
            let value = mc_bamboo_blocks::timeline::value(
                Attribute::SkyLightLevel,
                DimensionFacts::of(dim),
                Value::Float(0.0),
                0,
            );
            let Some(Value::Float(level)) = value else {
                panic!("{value:?}")
            };
            level.to_bits()
        })
    };
    world.global.tick_clocks();
    let island = world.global.view();
    let exact = sample();
    assert_eq!(exact, [7.0f32.to_bits(), 10.0f32.to_bits()]);
    let gate = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let _bound = island.bind_data();
            let start = sample();
            let child = mc_bamboo_data::world_data::carry();
            gate.wait();
            gate.wait();
            assert_eq!(start, exact);
            assert_eq!(sample(), exact);
            std::thread::spawn(move || {
                let _bound = child.bind();
                assert_eq!(sample(), exact);
            })
            .join()
            .unwrap();
        });
        gate.wait();
        for _ in 0..3 {
            world.global.tick_clocks();
        }
        gate.wait();
    });
    assert_eq!(sample(), [10.0f32.to_bits(), 13.0f32.to_bits()]);
    {
        let _bound = island.bind_data();
        assert_eq!(sample(), exact);
    }
    assert_eq!(sample(), [10.0f32.to_bits(), 13.0f32.to_bits()]);
}

#[test]
fn pack_world_clocks_tick_sync_and_resume_by_key_after_renumbering() {
    use crate::{global::Clock, save_session::SaveSession};
    use mc_bamboo_data::{
        dimension::{DimId, DimensionFacts},
        gamerules::ADVANCE_TIME,
    };
    use mc_bamboo_protocol::packet::play::{ClockState, SetTime};

    let packs = Packs::new("world-clocks");
    packs.pack("clocks");
    packs.write("clocks/data/probe/world_clock/alpha.json", "{}");
    packs.write(
        "clocks/data/probe/timeline/short.json",
        r#"{
        "clock":"probe:alpha","period_ticks":20,
        "time_markers":{"probe:start":{"ticks":3,"show_in_commands":true}},
        "tracks":{"minecraft:gameplay/sky_light_level":{"keyframes":[
            {"ticks":0,"value":4},{"ticks":10,"value":14}]}}
    }"#,
    );
    packs.write(
        "clocks/data/minecraft/tags/timeline/in_nether.json",
        r#"{"values":["probe:short"]}"#,
    );
    let open = || {
        let mut world = harness(&[], &[]);
        world.global.packs =
            PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
        world.global.init_clocks();
        world.global.publish(&mut world.region);
        world
    };
    let mut world = open();
    let _binding = world.global.packs.data.bind();
    let current = |world: &Harness| *world.global.clock_named("probe:alpha").unwrap();
    assert_eq!(current(&world), Clock::default());
    assert_eq!(
        DimensionFacts::of(DimId::Overworld).default_clock_id(),
        Some(1)
    );
    assert_eq!(DimensionFacts::of(DimId::End).default_clock_id(), Some(2));
    world.run("time of probe:alpha set probe:start");
    assert_eq!(current(&world).total_ticks, 3);
    assert_eq!(world.global.sky_darken_of(DimId::Nether), 8);
    world.run("time of probe:alpha rate 0.5");
    world.global.tick_clocks();
    assert_eq!(current(&world).partial_tick, 0.5);
    world.run("time of probe:alpha add 20");
    world.run("time of probe:alpha pause");
    world.global.tick_clocks();
    assert_eq!(
        current(&world),
        Clock {
            total_ticks: 23,
            partial_tick: 0.5,
            rate: 0.5,
            paused: true
        }
    );
    assert_eq!(world.global.clock().total_ticks, 2);
    world.run("execute store result score #ticks x run time of probe:alpha query time");
    world.run("execute store result score #short x run time of probe:alpha query probe:short");
    world.run(
        "execute store result score #laps x run time of probe:alpha query probe:short repetition",
    );
    assert_eq!(world.score("#ticks"), Some(23));
    assert_eq!(world.score("#short"), Some(3));
    assert_eq!(world.score("#laps"), Some(1));
    world.run("time query probe:short");
    assert_eq!(world.count("commands.time.wrong_timeline_for_clock"), 1);
    let paused = ClockState {
        clock: 0,
        ticks: 23,
        partial: 0.5,
        rate: 0.0,
    };
    let has_sync = |world: &Harness, clocks: &[ClockState]| {
        let frame = crate::links::encode_frames(&SetTime {
            game_time: 0,
            clocks,
        });
        world
            .sink
            .0
            .lock()
            .unwrap()
            .windows(frame.len())
            .any(|bytes| bytes == frame)
    };
    assert!(has_sync(&world, &[paused]));
    world.global.publish(&mut world.region);
    world.region.send_time(world.id, world.global.time());
    world.region.links.flush();
    let overworld = ClockState {
        clock: 1,
        ticks: 2,
        partial: 0.0,
        rate: 1.0,
    };
    assert!(has_sync(
        &world,
        &[
            paused,
            overworld,
            ClockState {
                clock: 2,
                ..overworld
            }
        ]
    ));
    let dir = Packs::new("clock-save");
    let (mut save, _) = SaveSession::open(&dir.0).unwrap();
    save.save_all(&world.global, 1234).unwrap();
    save.close();

    packs.write("clocks/data/probe/world_clock/aaa.json", "{}");
    let mut restored = open();
    let _restored_binding = restored.global.packs.data.bind();
    let (save, _) = SaveSession::open(&dir.0).unwrap();
    save.startup()
        .apply(&mut restored.global, &mut restored.region, 0);
    assert_eq!(restored.global.clock_id("probe:alpha"), Some(1));
    assert_eq!(
        restored.global.clock_named("probe:aaa"),
        Some(&Clock::default())
    );
    assert_eq!(current(&restored), current(&world));
    assert_eq!(restored.global.sky_darken_of(DimId::Nether), 8);
    restored.run("time of probe:alpha resume");
    restored.global.rules_mut().assign(ADVANCE_TIME, "false");
    restored.global.tick_clocks();
    assert_eq!(current(&restored).total_ticks, 23);
    restored.global.rules_mut().assign(ADVANCE_TIME, "true");
    restored.global.tick_clocks();
    assert_eq!(current(&restored).total_ticks, 24);
    assert_eq!(current(&restored).partial_tick, 0.0);
    assert_eq!(restored.global.sky_darken_of(DimId::Nether), 7);
}

#[test]
fn pack_enchantment_providers_freeze_rules_and_reload_choices() {
    use mc_bamboo_blocks::{
        LegacyRandom, Level,
        enchantment::level_of,
        entity::{
            Entity,
            mob::{MobType, raider},
        },
    };
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

    let packs = Packs::new("enchantment-providers");
    packs.pack("gear");
    let mob = "gear/data/minecraft/enchantment_provider/mob_spawn_equipment.json";
    let tag = "gear/data/probe/tags/enchantment/choices.json";
    let wave = "gear/data/minecraft/enchantment_provider/raid/vindicator_post_wave_5.json";
    packs.write(mob, r##"{"type":"by_cost_with_difficulty","enchantments":"#probe:choices","min_cost":10,"max_cost_span":0}"##);
    packs.write(tag, r#"{"values":["minecraft:efficiency"]}"#);
    packs.write(wave,r#"{"type":"single","enchantment":"fortune","level":{"type":"minecraft:uniform","min_inclusive":7,"max_inclusive":7}}"#);
    packs.write(
        "gear/data/probe/enchantment_provider/only.json",
        r#"{"type":"by_cost","cost":10,"enchantments":["efficiency"]}"#,
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    let check = |region: &mut Region, wanted: &str, absent: &str| {
        let (level, _) = region.block_level();
        let random = LegacyRandom::new(91);
        let mut pick = ItemStack::new(items::DIAMOND_PICKAXE, 1);
        level.enchant_mob_spawn_equipment_from(&mut pick, 0.5, &random);
        assert!(level_of(&pick, wanted) > 0);
        assert_eq!(level_of(&pick, absent), 0);
        let providers = level.enchantment_providers().unwrap();
        let mut entity = Entity::by_mob_type(MobType::Vindicator, Vec3::default());
        entity.with_mob(|me, mob| {
            raider::apply_raid_buffs_in(me, mob, 1.0, 6, Some((providers, 0.5)));
            let axe = mob.equipment.get(EquipmentSlot::MainHand);
            assert_eq!(level_of(axe, "minecraft:fortune"), 3);
            assert_eq!(level_of(axe, "minecraft:sharpness"), 0);
            raider::apply_raid_buffs_in(me, mob, 1.0, 5, Some((providers, 0.5)));
            assert_eq!(
                level_of(
                    mob.equipment.get(EquipmentSlot::MainHand),
                    "minecraft:sharpness"
                ),
                1
            );
        });
        let mut tool = ItemStack::new(items::DIAMOND_PICKAXE, 1);
        providers.apply("probe:only", &mut tool, 0.5, &random);
        assert!(level_of(&tool, "minecraft:efficiency") > 0);
        providers.apply("minecraft:enderman_loot_drop", &mut tool, 0.5, &random);
        assert_eq!(level_of(&tool, "minecraft:silk_touch"), 1);
        assert!(level_of(&tool, "minecraft:efficiency") > 0);
    };
    check(
        &mut world.region,
        "minecraft:efficiency",
        "minecraft:unbreaking",
    );
    packs.write(
        wave,
        r#"{"type":"single","enchantment":"fortune","level":1}"#,
    );
    packs.write(tag, r#"{"values":["minecraft:unbreaking"]}"#);
    let previous = Arc::clone(&world.global.packs.data);
    let sender = super::exec::Bound::current(&world.region, world.id);
    world
        .global
        .packs
        .request_reload(super::Selection::Discover, sender);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while world.global.packs.pending.is_some() {
        super::tick(&mut world.global, &mut world.region);
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(!Arc::ptr_eq(&previous, &world.global.packs.data));
    assert!(Arc::ptr_eq(
        previous.world.as_ref().unwrap(),
        world.global.packs.data.world.as_ref().unwrap()
    ));
    world.global.publish(&mut world.region);
    check(
        &mut world.region,
        "minecraft:unbreaking",
        "minecraft:efficiency",
    );
    packs.write(mob, r#"{"type":"by_cost_with_difficulty","enchantments":"efficiency","min_cost":0,"max_cost_span":0}"#);
    assert!(PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).is_err());
}

#[test]
fn bed_and_water_tracks_follow_the_world_clock_and_keep_pack_messages() {
    use mc_bamboo_blocks::{BedProblem, World};
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks;

    let packs = Packs::new("bed-track");
    packs.pack("day");
    packs.write("day/data/minecraft/timeline/day.json",r#"{
        "clock":"overworld","period_ticks":20,"tracks":{
            "gameplay/bed_rule":{"keyframes":[
                {"ticks":0,"value":{"can_sleep":"always","can_set_spawn":"never"}},
                {"ticks":10,"value":{"can_sleep":"never","can_set_spawn":"always","error_message":{"text":"The bed is resting"}}}
            ]},
            "gameplay/straw_bed_rule":{"keyframes":[
                {"ticks":0,"value":{"can_sleep":"never","can_set_spawn":"always","destroy_on_leave":true}}
            ]},
            "gameplay/water_evaporates":{"keyframes":[{"ticks":0,"value":true}]},
            "gameplay/increased_fire_burnout":{"keyframes":[{"ticks":0,"value":true}]}
        }
    }"#);
    let mut harness = harness(&[], &[]);
    harness.global.packs =
        PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    let _bound = harness.global.packs.data.bound.bind();
    let pos = BlockPos::new(8, flat::surface_y() + 1, 8);
    let straw = pos.south();
    harness.region.chunks.set_block(pos, blocks::RED_BED);
    harness.region.chunks.set_block(straw, blocks::STRAW_BED);
    for (ticks, denied) in [(0, false), (9, false), (10, true), (19, true), (20, false)] {
        harness.region.global.clock.total_ticks = ticks;
        let (mut level, ticks) = harness.region.block_level();
        let world = World::new(&mut level, ticks);
        assert_eq!(world.bed_denies_sleep(pos), denied);
        assert!(world.bed_denies_sleep(straw));
        assert!(world.water_evaporates(pos));
        assert!(world.increased_fire_burnout(pos));
    }
    harness.region.global.clock.total_ticks = 10;
    crate::sleep::on_sleep_in_bed(
        &mut harness.region,
        harness.id,
        pos,
        true,
        Some(BedProblem::NotPossibleNow),
    );
    assert_eq!(harness.count("The bed is resting"), 1);
    assert_eq!(harness.count("block.minecraft.bed.no_sleep"), 0);
    let player = harness.region.players.get(&harness.id).unwrap();
    assert!(player.respawn.is_some());
    assert!(player.sleep.is_none());
}

#[test]
fn pack_explosion_uses_its_own_block_set_source_and_interaction() {
    use mc_bamboo_blocks::{
        World,
        enchantment::{
            attack::{Attacker, attacker_explosion},
            with_table,
        },
        entity::mob::{DamageKind, DamageSource},
    };
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{
        blocks, items,
        registries::{data_component_type, entity_type},
        world_registries::CORE_FILES,
    };
    use mc_bamboo_protocol::{
        components::{ComponentPatch, ComponentValue, PatchEntry},
        item::ItemStack,
    };

    let packs = Packs::new("enchanted-blast");
    packs.pack("blast");
    let (_, text) = CORE_FILES
        .iter()
        .find(|(path, _)| *path == "minecraft/enchantment/wind_burst.json")
        .unwrap();
    let mut definition: serde_json::Value = serde_json::from_str(text).unwrap();
    let effect = &mut definition["effects"]["minecraft:post_attack"][0];
    effect.as_object_mut().unwrap().remove("requirements");
    let effect = &mut effect["effect"];
    effect["immune_blocks"] = serde_json::json!(["stone"]);
    effect["attribute_to_user"] = true.into();
    effect["create_fire"] = true.into();
    effect["damage_type"] = "minecraft:magic".into();
    effect["block_interaction"] = "block".into();
    packs.write(
        "blast/data/minecraft/enchantment/wind_burst.json",
        &definition.to_string(),
    );
    let mut harness = harness(&[], &[]);
    harness.global.packs =
        PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    harness.global.publish(&mut harness.region);
    let _bound = harness.global.packs.data.bound.bind();
    let mut stack = ItemStack::new(items::MACE, 1);
    let id = with_table(|table| table.id("minecraft:wind_burst").unwrap());
    let mut patch = ComponentPatch::default();
    patch.put(
        data_component_type::ENCHANTMENTS,
        PatchEntry::Set(ComponentValue::Enchantments(vec![(id, 1)])),
    );
    (stack.added, stack.removed) = patch.to_opaque();
    let y = flat::surface_y() + 1;
    let pos = BlockPos::new(8, y, 8);
    let center = Vec3::new(8.5, f64::from(y) + 0.5, 8.5);
    let player = DamageSource::player(harness.id.0, center, true);
    let mut explosion = attacker_explosion(
        &stack,
        None,
        DamageKind::PlayerAttack,
        &Attacker {
            entity_type: entity_type::PLAYER,
            position: [center.x, center.y, center.z],
            on_ground: true,
            flying: false,
            fall_distance: 0.0,
        },
        &mut || panic!("unconditional"),
    )
    .unwrap();
    assert_eq!(explosion.damage, Some(DamageKind::Magic));
    assert!(explosion.attribute_to_user && explosion.create_fire);

    // 命中免疫集合时连中心格也不算。其余方块忽略通常的抗性。
    // An immune center stops every ray. Other blocks ignore ordinary resistance.
    for (block, protected) in [(blocks::STONE, true), (blocks::OBSIDIAN, false)] {
        harness.region.chunks.set_block(pos, block);
        let (mut level, ticks) = harness.region.block_level();
        let mut world = World::new(&mut level, ticks);
        let (count, players, small) = world.explode_enchantment(center, &explosion, &player);
        assert!(!small);
        assert!(players.is_empty());
        assert_eq!(count == 0, protected);
        assert_eq!(world.block_state(pos).is(block), protected);
    }
    explosion.block_interaction = mc_bamboo_data::enchantment::BlockInteraction::None;
    harness.region.chunks.set_block(pos, blocks::DIRT);
    let (mut level, ticks) = harness.region.block_level();
    let mut world = World::new(&mut level, ticks);
    let (count, _, small) = world.explode_enchantment(center, &explosion, &player);
    assert!(small);
    assert_eq!(count, 0);
    assert!(world.block_state(pos).is(blocks::DIRT));
}

#[test]
fn bed_rules_separate_the_spawn_criterion_from_successful_sleep() {
    use mc_bamboo_blocks::BedProblem;
    use mc_bamboo_core::BlockPos;
    let pos = BlockPos::new(8, flat::surface_y() + 1, 8);
    for (can_spawn, problem, messages, criteria) in [
        (false, None, 1, 0),
        (true, None, 1, 1),
        (true, Some(BedProblem::NotSafe), 0, 0),
        (true, Some(BedProblem::Obstructed), 0, 0),
    ] {
        let mut world = harness(&[], &[]);
        world.run("gamerule players_sleeping_percentage 101");
        world
            .region
            .chunks
            .set_block(pos, mc_bamboo_data::blocks::RED_BED);
        crate::sleep::on_sleep_in_bed(&mut world.region, world.id, pos, can_spawn, problem);
        assert_eq!(world.count("sleep.not_possible"), messages);
        assert_eq!(
            world
                .region
                .pending_triggers
                .iter()
                .filter(|event| event.trigger == "minecraft:slept_in_bed")
                .count(),
            criteria
        );
        let player = world.region.players.get(&world.id).unwrap();
        assert_eq!(player.sleep.is_some(), problem.is_none());
        assert_eq!(
            player.respawn.is_some(),
            can_spawn && problem != Some(BedProblem::Obstructed)
        );
    }
}

#[test]
fn environment_predicates_use_the_active_timeline_in_commands() {
    let packs = Packs::new("environment_predicates");
    packs.pack("sky");
    packs.write(
        "sky/data/minecraft/timeline/day.json",
        r#"{"clock":"minecraft:overworld","period_ticks":24000,"tracks":{
            "minecraft:gameplay/monsters_burn":{"keyframes":[{"ticks":0,"value":false}]},
            "minecraft:gameplay/cat_waking_up_gift_chance":{"keyframes":[{"ticks":0,"value":0.7}]}
        }}"#,
    );
    for (id, attr, value) in [
        ("burn", "monsters_burn", "false"),
        ("gift", "cat_waking_up_gift_chance", "0.7"),
    ] {
        packs.write(&format!("sky/data/test/predicate/{id}.json"),
            &format!(r#"{{"type":"minecraft:environment_attribute_check","attribute":"minecraft:gameplay/{attr}","value":{value}}}"#));
    }
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world
        .global
        .clock_named_mut("minecraft:overworld")
        .unwrap()
        .set_total_ticks(6000);
    world.global.publish(&mut world.region);
    let _bound = world.global.bind_data();
    world.run("execute if predicate test:burn run scoreboard players set #burn x 1");
    world.run("execute if predicate test:gift run scoreboard players set #gift x 1");
    assert_eq!(world.score("#burn"), Some(1));
    assert_eq!(world.score("#gift"), Some(1));
}

#[test]
fn packed_mining_table_copies_block_entity_metadata() {
    let packs = Packs::new("copy_cell");
    packs.pack("cell");
    packs.write(
        "cell/data/minecraft/loot_table/blocks/chest.json",
        r#"{"type":"minecraft:block","pools":[{"rolls":1,"entries":[{
            "type":"minecraft:item","name":"minecraft:stick",
            "modifier":{"type":"minecraft:copy_custom_data","source":"block_entity","ops":[
                {"source":"id","target":"box","op":"replace"},
                {"source":"x","target":"origin","op":"replace"}
            ]}
        }]}]}"#,
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    let _bound = world.global.bind_data();
    assert!(world.region.global.data.loot.entity_inputs.block_nbt);
    let y = mc_bamboo_world::flat::surface_y();
    world.run("clear @s");
    world.run(&format!("setblock 2 {y} 2 chest"));
    world.run(&format!("loot give @s mine 2 {y} 2"));
    let stack = world.region.players[&world.id]
        .inventory
        .slots
        .iter()
        .find(|stack| stack.item == mc_bamboo_data::items::STICK)
        .expect("mined chest");
    let result = mc_bamboo_loot::LootStack::from_item_stack(stack).unwrap();
    assert_eq!(
        result.component("minecraft:custom_data"),
        Some(&serde_json::json!({"box":"minecraft:chest","origin":2}))
    );
}

#[test]
fn packed_head_table_uses_the_resolved_player_profile() {
    use mc_bamboo_data::registries::data_component_type as kinds;
    use mc_bamboo_protocol::components::ComponentValue;
    let packs = Packs::new("copy_profile");
    packs.pack("heads");
    packs.write(
        "heads/data/test/loot_table/heads.json",
        r#"{"type":"minecraft:chest","pools":[{"rolls":1,"entries":[{
            "type":"minecraft:item","name":"minecraft:player_head",
            "modifier":{"type":"minecraft:fill_player_head","entity":"this"}
        }]}]}"#,
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    let _bound = world.global.bind_data();
    world.run("clear @s");
    world.run("loot give @s loot test:heads");
    let player = &world.region.players[&world.id];
    let head = player
        .inventory
        .slots
        .iter()
        .find(|s| s.item == mc_bamboo_data::items::PLAYER_HEAD)
        .unwrap();
    let patch = head.patch();
    let Some(ComponentValue::Profile(profile)) = patch.get(kinds::PROFILE) else {
        panic!("missing player profile")
    };
    let full = profile.profile.as_ref().unwrap();
    assert_eq!(full.id, player.uuid);
    assert_eq!(full.name, player.name);
    assert_eq!(full.properties, player.profile_properties);
}

#[test]
fn loot_names_and_lore_resolve_scores_and_self_in_player_context() {
    use mc_bamboo_loot::LevelView;
    let packs = Packs::new("loot_text");
    packs.pack("text");
    packs.write(
        "text/data/test/loot_table/lines.json",
        r#"{"type":"minecraft:chest","pools":[{"rolls":1,"entries":[{
            "type":"minecraft:item","name":"minecraft:stick","modifier":[
                {"type":"minecraft:set_name","entity":"this","name":{"selector":"@s"}},
                {"type":"minecraft:set_lore","entity":"this","mode":"append","lore":[
                    {"score":{"name":"*","objective":"x"}}
                ]}
            ]
        }]}]}"#,
    );
    let mut world = harness(&[], &[]);
    world.global.packs = PackState::open(Some(packs.0.clone()), &PackConfig::default(), 2).unwrap();
    world.run("scoreboard players set @s x 42");
    world.run("team add red");
    world.run("team modify red color red");
    world.run(r#"team modify red prefix "[R] ""#);
    world.run("team join red @s");
    world.global.publish(&mut world.region);
    let _bound = world.global.bind_data();
    world.run("clear @s");
    world.run("loot give @s loot test:lines");
    let player = &world.region.players[&world.id];
    let stack = player
        .inventory
        .slots
        .iter()
        .find(|s| s.item == mc_bamboo_data::items::STICK)
        .unwrap();
    let loot = mc_bamboo_loot::LootStack::from_item_stack(stack).unwrap();
    let name = loot.component("minecraft:custom_name").unwrap().to_string();
    // `SelectorContents.resolve` 用的是 `getDisplayName()`：队伍样式和悬停都在。
    // `SelectorContents.resolve` takes `getDisplayName()`, team style and hover included.
    for part in [
        player.name.as_str(),
        "[R] ",
        r#""color":"red""#,
        "show_entity",
    ] {
        assert!(name.contains(part), "{part}: {name}");
    }
    // 自己的子项接在后面，不顶掉队伍的前缀。 / Own siblings follow and keep the team prefix.
    let level = crate::block_drops::ChunkLevel::new(
        &world.region.chunks,
        &world.region.global,
        world.region.facts,
    );
    let entity = crate::command::predicate_view::player_entity_view(player);
    let line = serde_json::json!({"selector":"@s","extra":["!"]});
    let shown = level.resolve_text(Some(&entity), &[line]).unwrap();
    let mut read = String::new();
    crate::command::rcon_text::append(&mc_bamboo_loot::json_to_tag(&shown[0]), &mut read);
    assert_eq!(read, format!("[R] {}!", player.name));
    assert_eq!(
        loot.component("minecraft:lore"),
        Some(&serde_json::json!(["42"]))
    );
    let level = crate::block_drops::ChunkLevel::new(
        &world.region.chunks,
        &world.region.global,
        world.region.facts,
    );
    let entity = crate::command::predicate_view::player_entity_view(player);
    let score = serde_json::json!({"score":{"name":"*","objective":"x"}});
    assert_eq!(
        level.resolve_text(Some(&entity), std::slice::from_ref(&score)),
        Some(vec![serde_json::json!("42")])
    );
    assert_eq!(
        level.resolve_text(None, std::slice::from_ref(&score)),
        Some(vec![score])
    );
}

#[test]
fn locate_poi_reads_saved_columns_without_loading_or_shadowing_live_changes() {
    use mc_bamboo_core::{BlockPos, DimId};
    use mc_bamboo_storage::{
        anvil::{RegionCompression, RegionFile, RegionPos},
        world_dir::WorldDir,
    };
    use mc_bamboo_world::poi::PoiStore;

    let root = Packs::new("locate-poi");
    let mut world = harness(&[], &[]);
    world.global.packs =
        PackState::open(Some(root.0.join("datapacks")), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    let origin = BlockPos::containing(world.region.players[&world.id].position());
    let kind = mc_bamboo_data::poi::poi_type_id("minecraft:home").unwrap();
    let save = |pos: BlockPos| {
        let mut poi = PoiStore::new();
        let chunk = pos.chunk();
        poi.install_chunk(chunk, None);
        assert!(poi.add(pos, kind));
        let bytes = crate::chunk_codec::encode_poi(Some(&poi.take_column(chunk))).unwrap();
        let directory = WorldDir::new(&root.0).poi_dir(DimId::Overworld);
        RegionFile::open(
            directory.join(RegionPos::of(chunk).file_name()),
            &directory,
            RegionCompression::Zlib,
        )
        .unwrap()
        .write(chunk, Some(&bytes), 0)
        .unwrap();
    };
    let edge = origin.offset(256, 0, 0);
    let west = origin.offset(-64, 0, 0);
    save(edge);
    save(west);
    save(origin.offset(0, 1, -256));
    let east = origin.offset(64, 0, 0);
    world.region.poi.install_chunk(east.chunk(), None);
    world.region.poi.add(east, kind);
    world.run("locate poi minecraft:home");
    assert_eq!(world.count(&format!("/tp @s {} ~ {}", west.x, west.z)), 1);
    assert!(!world.region.poi.is_chunk_loaded(west.chunk()));
    world.region.poi.install_chunk(west.chunk(), None);
    world.run("locate poi minecraft:home");
    assert_eq!(world.count(&format!("/tp @s {} ~ {}", east.x, east.z)), 1);
    world.region.poi.remove(east);
    world.run("execute store result score #distance x run locate poi #minecraft:village");
    assert_eq!(world.score("#distance"), Some(256));
    world.region.poi.install_chunk(edge.chunk(), None);
    world.run("locate poi minecraft:home");
    assert_eq!(world.count("commands.locate.poi.not_found"), 1);
}

#[test]
fn place_template_resolves_world_pack_and_filtered_builtin_sources_on_reload() {
    use crate::structure_template::{Index, Templates, fill_from_world};
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks;

    let root = Packs::new("place-template");
    root.pack("datapacks/one");
    let id = "minecraft:village/plains/houses/plains_small_house_1";
    let pos = BlockPos::new(8, 64, 8);
    let mut world = harness(&[], &[]);
    let save = |world: &mut Harness, folder: &str, block| {
        world.region.chunks.set_block(pos, block);
        let sample = fill_from_world(&world.region, pos, [1, 1, 1], false).unwrap();
        let templates = Templates::new(Some(root.0.join(folder)), Index::default());
        assert!(templates.save(id, sample, "Builder".into(), Some(world.id)));
        world.region.chunks.set_block(pos, blocks::AIR);
    };
    let reload = |world: &mut Harness| {
        world.run("reload");
        world.global.packs.wait_for_reload();
        world.global.publish(&mut world.region);
        super::tick(&mut world.global, &mut world.region);
    };
    save(&mut world, "datapacks/one/data", blocks::GOLD_BLOCK);
    world.global.packs =
        PackState::open(Some(root.0.join("datapacks")), &PackConfig::default(), 2).unwrap();
    world.global.publish(&mut world.region);
    let place = format!("place template {id} 8 64 8");
    world.run(&place);
    assert_eq!(world.region.chunks.block(pos), Some(blocks::GOLD_BLOCK));

    save(&mut world, "generated", blocks::DIAMOND_BLOCK);
    reload(&mut world);
    world.run(&place);
    assert_eq!(world.region.chunks.block(pos), Some(blocks::DIAMOND_BLOCK));

    std::fs::remove_dir_all(root.0.join("generated")).unwrap();
    std::fs::remove_dir_all(root.0.join("datapacks/one/data")).unwrap();
    root.write(
        "datapacks/one/pack.mcmeta",
        r#"{"pack":{"description":"x","min_format":121,"max_format":121},
            "filter":{"block":[{"namespace":"minecraft","path":"structure/village/plains/houses/plains_small_house_1[.]nbt"}]}}"#,
    );
    reload(&mut world);
    world.run(&place);
    assert_eq!(world.count("commands.place.template.invalid"), 1);
    assert_eq!(world.region.chunks.block(pos), Some(blocks::DIAMOND_BLOCK));
    root.pack("datapacks/one");
    reload(&mut world);
    world.run(&place);
    assert_eq!(world.count("commands.place.template.success"), 3);
}

#[test]
fn snapshot_publication_reuses_only_matching_settings() {
    let mut world = harness(&[], &[]);
    for dim in [
        mc_bamboo_core::DimId::Nether,
        mc_bamboo_core::DimId::Overworld,
    ] {
        world.region.dim = dim;
        for seed in [1, 2] {
            world.global.world_gen.seed = seed;
            world.global.world_gen.flat.layers.push((1, 2));
            world.global.world_gen.flat.structure_overrides = Some(vec![format!("test:{seed}")]);
            let expected = world.global.world_gen.for_dimension(dim);
            world.global.publish(&mut world.region);
            assert_eq!(world.region.global.world_gen, expected);
            let ((), count) =
                crate::alloc_count::allocations(|| world.global.publish(&mut world.region));
            assert_eq!(count, 0);
            assert_eq!(world.region.global.world_gen, expected);
        }
    }
}

/// 「为什么卡」要点名最慢的函数，不是先跑的那个。
/// "Why is it lagging" names the slowest function, not the first one run.
#[test]
fn timed_functions_come_back_slowest_first() {
    let long = "scoreboard players add #v x 1\n".repeat(3000);
    let mut world = harness(
        &[
            ("a:first", "scoreboard players set #v x 0"),
            ("a:heavy", &long),
        ],
        &[],
    );
    let library = &world.global.packs.data.functions;
    let functions = ["a:first", "a:heavy"].map(|id| library.function(id).unwrap().clone());
    let mut port = crate::global_port::GlobalPort::Direct(&mut world.global);
    super::take_functions_spent();
    super::time_functions();
    super::run_all(&mut port, &mut world.region, &functions);
    let times = super::take_function_times();
    let names: Vec<&str> = times.iter().map(|named| named.name.as_str()).collect();
    assert_eq!(names, ["a:heavy", "a:first"]);
    assert!(super::take_functions_spent().as_secs_f64() * 1e3 >= times[0].ms);
    assert_eq!(world.score("#v"), Some(3000));
    super::run_all(
        &mut crate::global_port::GlobalPort::Direct(&mut world.global),
        &mut world.region,
        &functions,
    );
    assert!(super::take_function_times().is_empty(), "没要就不记");
}
