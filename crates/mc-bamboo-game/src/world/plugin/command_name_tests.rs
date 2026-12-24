//! 命令叫什么都行：`//set`、`warp-set`、中文，也可能和别人重名。命令树、补全、执行、权限和控制
//! 台都要认得。
//!
//! Commands may be called anything: `//set`, `warp-set`, Chinese, or a name somebody else has.
//! The command tree, suggestions, execution, permissions and the console all follow.

use super::super::tests::{Client, Harness};
use super::*;
use bamboo_plugin::{
    Api, ArgumentKind, Arguments, CommandNode, CommandScope, Event, EventData, Plugin, Registrar,
    Status, SuggestionRequest, Suggestions, abi,
};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::packets::play::clientbound::{COMMAND_SUGGESTIONS, COMMANDS};
use mc_bamboo_protocol::codec::Reader;
use std::sync::{Mutex, PoisonError};

static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
static TURN: Mutex<()> = Mutex::new(());
/// 两座岛上各一格。 / One cell on each of the two islands.
const NEAR: BlockPos = BlockPos::new(8, -50, 8);
const FAR: BlockPos = BlockPos::new(640, -50, 8);
/// 参数名里也能有空格。 / An argument name may hold a space.
const BLOCK: &str = "方块 名";

fn log(line: String) -> Result<(), Status> {
    LOG.lock().unwrap().push(line);
    Ok(())
}

fn node(
    parent: Option<u32>,
    name: &str,
    kind: ArgumentKind,
    level: u8,
    run: bool,
) -> CommandNode<'_> {
    CommandNode {
        parent,
        name,
        kind,
        level,
        execute: run.then_some(0),
        suggest: matches!(kind, ArgumentKind::Word).then_some(0),
    }
}

struct Editor(Api);

impl Plugin for Editor {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        use ArgumentKind::{Literal, Word};
        reg.event(abi::PLAYER_COMMAND, abi::NORMAL, false, 0)?;
        reg.permission_node("editor.//set", 2)?;
        reg.command_tree_with_permissions(
            CommandScope::World,
            &[
                node(None, "/set", Literal, 0, false),
                node(Some(0), BLOCK, Word, 0, true),
            ],
            &[Some("editor.//set"), None],
        )?;
        reg.command_tree(
            CommandScope::Sender,
            &[
                node(None, "领地", Literal, 0, false),
                node(Some(0), "创建:圆形", Literal, 0, true),
            ],
        )?;
        reg.command("warp-set", 0, 1)?;
        // 不合规的写在日志里，别的命令照样能用。 / Refused names leave the others working.
        for name in ["", "two words", "a\tb", "§a", "全角　空格"] {
            assert_eq!(reg.command(name, 0, 9), Err(Status::INVALID), "{name:?}");
            let tree = [node(None, name, Literal, 0, true)];
            let refused = reg.command_tree(CommandScope::Sender, &tree);
            assert_eq!(refused, Err(Status::INVALID), "{name:?}");
        }
        assert_eq!(reg.command(&"长".repeat(65), 0, 9), Err(Status::INVALID));
        reg.command(&"长".repeat(64), 0, 2)?;
        for taken in ["warp-set", "/set"] {
            assert_eq!(reg.command(taken, 0, 9), Err(Status::INVALID), "{taken}");
        }
        let unnamed = [
            node(None, "unnamed", Literal, 0, false),
            node(Some(0), "", Word, 0, true),
        ];
        let refused = reg.command_tree(CommandScope::Sender, &unnamed);
        assert_eq!(refused, Err(Status::INVALID));
        assert_eq!(reg.permission_node("two words", 0), Err(Status::INVALID));
        Ok(Self(reg.api()))
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        match event.data {
            EventData::Command(text) if text.starts_with('/') => log(format!("typed {text}")),
            _ => Ok(()),
        }
    }
    fn on_parsed_command(&self, _: u64, args: Arguments<'_>, _: u64) -> Result<(), Status> {
        let Ok(block) = args.text(BLOCK) else {
            return log("领地 创建:圆形".into());
        };
        // 要了整个世界，两座岛都写得到。 / It asked for the whole world: both islands are writable.
        let stone = self.0.find_block("minecraft:stone")?;
        for BlockPos { x, y, z } in [NEAR, FAR] {
            self.0.write_block(0, abi::BlockPos { x, y, z }, stone)?;
        }
        log(format!("set {block}"))
    }
    fn on_suggestion(
        &self,
        _: SuggestionRequest<'_>,
        out: &mut Suggestions<'_>,
        _: u64,
    ) -> Result<(), Status> {
        out.add("stone")
    }
    fn on_command(&self, _: u64, args: &str, user: u64) -> Result<(), Status> {
        log(format!("editor {user} {args}"))
    }
}

/// 后装载的插件，名字全都撞上了。 / A plugin loaded later whose names are all taken.
struct Rival;

impl Plugin for Rival {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("/set", 0, 1)?;
        reg.command("list", 0, 2)?;
        reg.command("editor:warp-set", 0, 3)?;
        Ok(Self)
    }
    fn on_command(&self, _: u64, args: &str, user: u64) -> Result<(), Status> {
        log(format!("rival {user} {args}"))
    }
}

mod editor {
    use super::Editor;
    bamboo_plugin::export_plugin!(Editor, static_when = test);
}
mod rival {
    use super::Rival;
    bamboo_plugin::export_plugin!(Rival, static_when = test);
}

/// 客户端最近收到的命令树里有没有这个名字。 / Whether the latest command tree holds this name.
fn offers(client: &Client, names: &[&str]) -> Vec<bool> {
    let frames = client.take_frames();
    let tree = frames.iter().rfind(|frame| frame.id == COMMANDS).unwrap();
    let holds = |name: &&str| {
        let mut text = vec![name.len() as u8];
        text.extend(name.as_bytes());
        tree.body.windows(text.len()).any(|bytes| bytes == text)
    };
    names.iter().map(holds).collect()
}

/// 跑一段代码，收下它写的日志。 / Runs some code and collects its log lines.
pub(super) fn logged<T>(run: impl FnOnce() -> T) -> (T, String) {
    #[derive(Clone, Default)]
    struct Lines(std::sync::Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    // 只登记一个订阅者时，别的测试线程先碰到这行日志就会把它永远关掉。
    // With a single subscriber, another test's thread reaching a line first switches it off.
    static SECOND: std::sync::LazyLock<tracing::Dispatch> = std::sync::LazyLock::new(|| {
        tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new())
    });
    std::sync::LazyLock::force(&SECOND);
    let lines = Lines::default();
    let writer = lines.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let result = tracing::subscriber::with_default(subscriber, run);
    let text = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
    (result, text)
}

/// 两座岛各站一名玩家，Bob 是管理员。 / A player on each of two islands; Bob is an operator.
fn setup(threads: usize, rival_first: bool) -> (Harness, Client, Client) {
    let mut h = Harness::new_islands(2, threads);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut plugins = [
        ("editor", editor::bamboo_plugin_v1()),
        ("rival", rival::bamboo_plugin_v1()),
    ];
    if rival_first {
        plugins.reverse();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    for (id, entry) in plugins {
        let here = std::path::Path::new(".");
        unsafe { loader.register(id, here, entry).unwrap() };
    }
    h.world.install_plugins(loader.freeze().unwrap(), true);
    let alice = h.join("Alice");
    h.tick();
    // 命令树只给看得见的：没有权限的人看不到 `//set`，别的名字原样发下去。
    // The tree only shows what a player may use; other names are sent as they are.
    let names = [
        "/set",
        "editor:/set",
        "warp-set",
        "领地",
        "创建:圆形",
        "rival:list",
    ];
    let shown = [rival_first, false, true, true, true, true];
    assert_eq!(offers(&alice, &names), shown);
    h.confirm_teleport(&alice);
    h.load_player(&alice);
    h.receive_all_chunks(&alice);
    let bob = h.join_and_settle("Bob");
    h.move_to(&bob, 640.5, 8.5);
    h.receive_all_chunks(&bob);
    assert_ne!(
        h.world.islands.island_of_player(alice.id),
        h.world.islands.island_of_player(bob.id)
    );
    let level = |h: &mut Harness, level| {
        let player = h.player_region(&alice).players.get_mut(&alice.id);
        player.unwrap().permission_level = level;
    };
    level(&mut h, 4);
    h.request(&alice, PlayRequest::unsigned_command("op Bob"));
    h.tick();
    level(&mut h, 0);
    assert_eq!(offers(&bob, &["/set", "editor:/set", BLOCK]), [true; 3]);
    LOG.lock().unwrap().clear();
    (h, alice, bob)
}

/// 玩家在聊天框里打一行（客户端去掉第一个 `/` 再发），返回插件记下的。
/// A line typed into chat (the client removes the first `/`); returns what plugins logged.
fn typed(h: &mut Harness, client: &Client, line: &str) -> Vec<String> {
    let command = line.strip_prefix('/').unwrap();
    h.request(client, PlayRequest::unsigned_command(command));
    h.tick();
    std::mem::take(&mut *LOG.lock().unwrap())
}

/// 这一行补全出 `stone` 时，它替换第几个字符起的几个字。
/// Where `stone` goes when it completes this line: the first character replaced and how many.
fn completed(h: &mut Harness, client: &Client, line: &str) -> Option<(i32, i32)> {
    client.take_frames();
    let request = PlayRequest::CommandSuggestion {
        id: 5,
        command: line.to_owned(),
    };
    h.request(client, request);
    for _ in 0..500 {
        h.tick();
        let frames = client.take_frames();
        if let Some(frame) = frames.iter().find(|f| f.id == COMMAND_SUGGESTIONS) {
            let mut reader = Reader::new(&frame.body);
            let mut number = || reader.varint().unwrap();
            let (id, start, length, count) = (number(), number(), number(), number());
            assert_eq!(id, 5);
            if count == 0 {
                return None;
            }
            assert_eq!((count, reader.string(64)), (1, Ok("stone")));
            return Some((start, length));
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("no reply to {line}");
}

#[test]
fn any_name_works_from_the_tree_to_the_callback() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    for threads in [0, 2] {
        let (mut h, alice, bob) = setup(threads, false);
        // 两格各写上了什么，看完清空。 / What is in the two cells; cleared after reading.
        let cells = |h: &mut Harness| {
            [(&alice, NEAR), (&bob, FAR)].map(|(client, pos)| {
                let chunks = &mut h.player_region(client).chunks;
                let state = chunks.block(pos);
                chunks.set_block(pos, 0);
                state
            })
        };
        let stone = mc_bamboo_data::block_by_name("minecraft:stone").map(|b| b.default_state);
        for (line, event) in [
            ("//set stone", "typed /set stone"),
            ("/editor:/set stone", ""),
            ("/execute as Alice run /set stone", ""),
            ("/return run /set stone", ""),
        ] {
            let log = typed(&mut h, &bob, line);
            let expected = [event, "set stone"].map(str::to_owned);
            assert_eq!(log, expected[usize::from(event.is_empty())..], "{line}");
            assert_eq!(cells(&mut h), [stone; 2], "{line} {threads}");
        }
        // 控制台和命令方块一样只去掉一个 `/`。 / The console removes one `/`, like chat.
        for (line, logged) in [
            ("//set stone", "set stone"),
            ("editor:/set stone", "set stone"),
            ("warp-set 家", "editor 1 家"),
        ] {
            let inbox = h.inbox_sender();
            inbox
                .send(Inbound::ConsoleCommand(line.to_owned()))
                .unwrap();
            h.tick();
            assert_eq!(
                std::mem::take(&mut *LOG.lock().unwrap()),
                [logged],
                "{line}"
            );
        }
        assert_eq!(cells(&mut h), [stone; 2]);
        assert_eq!(typed(&mut h, &alice, "/领地 创建:圆形"), ["领地 创建:圆形"]);
        let long = format!("/{} 1", "长".repeat(64));
        assert_eq!(typed(&mut h, &alice, &long), ["editor 2 1"]);
        // 没有权限的人执行不了，也补全不出。 / Without the permission it neither runs nor completes.
        assert_eq!(typed(&mut h, &alice, "//set stone"), ["typed /set stone"]);
        for (client, line, expected) in [
            (&bob, "//set st", Some((6, 2))),
            (&bob, "/editor:/set ", Some((13, 0))),
            (&alice, "//set st", None),
        ] {
            assert_eq!(completed(&mut h, client, line), expected, "{line}");
        }
        h.world.plugins.as_ref().unwrap().hooks.disable();
    }
}

#[test]
fn a_taken_name_still_answers_to_its_plugin() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    for rival_first in [false, true] {
        let ((mut h, _alice, bob), log) = logged(|| setup(0, rival_first));
        // 每个撞上的短名都说清楚谁占着、该怎么叫。 / Each clash names the owner and what to type.
        let (first, second) = if rival_first {
            ("rival", "editor")
        } else {
            ("editor", "rival")
        };
        for (plugin, name, owner) in [
            (second, "/set", first),
            ("rival", "list", "minecraft"),
            ("rival", "editor:warp-set", "editor"),
        ] {
            let line = format!(
                "use /{plugin}:{name} instead plugin=\"{plugin}\" command=\"{name}\" owner=\"{owner}\""
            );
            assert!(log.contains(&line), "{line} is not in\n{log}");
        }
        assert_eq!(log.matches("already has this name").count(), 3, "{log}");
        // 短名归先装载的，官方的命令谁也拿不走。
        // A short name goes to the plugin loaded first; vanilla commands stay vanilla.
        let first = if rival_first {
            vec!["typed /set x".to_owned(), "rival 1 x".to_owned()]
        } else {
            vec!["typed /set x".to_owned(), "set x".to_owned()]
        };
        assert_eq!(typed(&mut h, &bob, "//set x"), first);
        assert_eq!(typed(&mut h, &bob, "/list"), [""; 0]);
        for (line, logged) in [
            ("/editor:/set x", "set x"),
            ("/rival:/set x", "rival 1 x"),
            ("/rival:list", "rival 2 "),
            ("/editor:warp-set", "editor 1 "),
            ("/rival:editor:warp-set", "rival 3 "),
        ] {
            assert_eq!(typed(&mut h, &bob, line), [logged], "{line}");
        }
        h.world.plugins.as_ref().unwrap().hooks.disable();
    }
}

/// `run` 前面的条件可能是数据包里的谓词。借岛那一步也得认得它，不然一座岛都借不到，命令只改得了
/// 敲命令的人那座岛。官方的命令和插件的一样。
///
/// A condition before `run` may name a predicate from a data pack. The step that borrows islands
/// has to know it too, or none is lent and the command only reaches the island of whoever typed
/// it. Vanilla commands and plugin commands alike.
#[test]
fn a_predicate_from_a_data_pack_does_not_hide_the_command_after_run() {
    use crate::datapack::PackState;
    use mc_bamboo_datapack::PackConfig;
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let packs = std::env::temp_dir().join(format!("bamboo-run-packs-{}", std::process::id()));
    for (path, text) in [
        (
            "t/pack.mcmeta",
            r#"{"pack":{"description":"t","min_format":121,"max_format":121}}"#,
        ),
        (
            "t/data/t/predicate/dry.json",
            r#"{"type":"minecraft:weather_check","raining":false}"#,
        ),
    ] {
        let path = packs.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let stone = mc_bamboo_data::block_by_name("minecraft:stone").map(|b| b.default_state);
    for threads in [0, 2] {
        let (mut h, alice, bob) = setup(threads, false);
        h.world.master.global.packs =
            PackState::open(Some(packs.clone()), &PackConfig::default(), 2).unwrap();
        h.world.publish_global();
        let BlockPos { x, y, z } = NEAR;
        for (command, logged) in [
            ("/set stone".to_owned(), &["set stone"][..]),
            (format!("setblock {x} {y} {z} stone"), &[]),
        ] {
            let line = format!("/execute if predicate t:dry run {command}");
            assert_eq!(typed(&mut h, &bob, &line), logged, "{line} {threads}");
            // Bob 在另一座岛上。 / Bob is on the other island.
            let chunks = &mut h.player_region(&alice).chunks;
            assert_eq!(chunks.block(NEAR), stone, "{line} {threads}");
            chunks.set_block(NEAR, 0);
        }
        h.world.plugins.as_ref().unwrap().hooks.disable();
    }
    std::fs::remove_dir_all(packs).unwrap();
}
