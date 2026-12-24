//! 命令回话、来源、排命令、占短名和原版命令归权限提供者管。
//! Replies, senders, queued commands, taken-over names and a provider that governs vanilla commands.
use super::{
    super::{
        super::{World, WorldConfig, secure_chat},
        datapack_tests::WorldDir,
        tests::{Client, Harness},
    },
    *,
};
use bamboo_plugin::{
    Api, ArgumentKind, Arguments, CommandNode, CommandScope, PermissionPlayer, Plugin, Registrar,
    Status, abi,
};
use mc_bamboo_data::packets::play::clientbound::{COMMANDS, SYSTEM_CHAT};
use std::{
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

/// 每条命令带自己的标记，几个测试一起跑也不混。 / Every line carries its own tag, so tests do not mix.
static HEARD: Mutex<Vec<(String, u64, abi::SenderInfo)>> = Mutex::new(Vec::new());
static RESULTS: Mutex<Vec<(u64, i64)>> = Mutex::new(Vec::new());

/// 导出的插件一个进程只有一份，测试要排着来。 / An exported plugin has one instance per process.
fn alone() -> std::sync::MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(|error| error.into_inner())
}

fn heard(tag: &str) -> Vec<(u64, abi::SenderInfo)> {
    let heard = HEARD.lock().unwrap();
    let of_tag = heard.iter().filter(|(known, ..)| known == tag);
    of_tag.map(|&(_, sender, info)| (sender, info)).collect()
}

fn results(user: u64) -> Vec<i64> {
    let results = RESULTS.lock().unwrap();
    let of_user = results.iter().filter(|(known, _)| *known == user);
    of_user.map(|&(_, value)| value).collect()
}

struct Desk(Api);

impl Plugin for Desk {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        for name in ["who", "seed", "errand", "refresh"] {
            registrar.command(name, 0, 0)?;
        }
        registrar.command("staff", 2, 0)?;
        registrar.override_command("seed")?;
        assert_eq!(registrar.override_command("give"), Err(Status::INVALID));
        let everywhere = CommandNode {
            parent: None,
            name: "everywhere",
            kind: ArgumentKind::Literal,
            level: 0,
            execute: Some(0),
            suggest: None,
        };
        registrar.command_tree(CommandScope::World, &[everywhere])?;
        Ok(Self(registrar.api()))
    }

    fn on_command(&self, sender: abi::Handle, args: &str, _: u64) -> Result<(), Status> {
        let api = self.0;
        // `errand <等级> <self|console> <编号> <命令>`
        if let Some(rest) = args.strip_prefix("run ") {
            let mut parts = rest.splitn(4, ' ');
            let mut next = || parts.next().ok_or(Status::INVALID);
            let level = next()?.parse().map_err(|_| Status::INVALID)?;
            let who = (next()? == "self").then_some(sender);
            let user = next()?.parse().map_err(|_| Status::INVALID)?;
            return api.run_command(who, level, next()?, Some(user));
        }
        if args == "tree" {
            return api.refresh_commands(None);
        }
        let info = api.sender_info()?;
        HEARD.lock().unwrap().push((args.to_owned(), sender, info));
        api.reply(&format!("heard {args}"))
    }

    fn on_parsed_command(
        &self,
        sender: abi::Handle,
        _: Arguments<'_>,
        _: u64,
    ) -> Result<(), Status> {
        let api = self.0;
        // 整个世界都在手里：两座岛上的方块都读得到。
        // The whole world is at hand: blocks of both islands can be read.
        let read = |x| api.read_block(0, abi::BlockPos { x, y: -60, z: 8 }).is_ok();
        assert!(read(8) && read(648), "整个世界");
        let info = api.sender_info()?;
        HEARD
            .lock()
            .unwrap()
            .push(("everywhere".into(), sender, info));
        api.reply("everywhere")
    }

    fn on_task(&self, result: abi::Handle, user: u64) -> Result<(), Status> {
        RESULTS.lock().unwrap().push((user, result as i64));
        Ok(())
    }
}

/// 1.4 的权限提供者：Alice 能用 `/say` 和选择器，管理员 Olga 用不了 `/say`，别的没有意见。
/// A 1.4 provider: Alice may use `/say` and selectors, the operator Olga may not use `/say`, and it
/// abstains on everything else.
struct Provider;
static ASKED: AtomicU32 = AtomicU32::new(0);
static GRANT_TIME: AtomicU32 = AtomicU32::new(0);

impl Plugin for Provider {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        registrar.permission_provider(0)?;
        Ok(Self)
    }
    fn on_permission_query(
        &self,
        player: PermissionPlayer<'_>,
        node: &str,
        _: u64,
    ) -> Result<Option<bool>, Status> {
        ASKED.fetch_add(1, Ordering::Relaxed);
        if GRANT_TIME.load(Ordering::Relaxed) == 2 {
            return Err(Status::PANICKED);
        }
        Ok(match (player.name, node) {
            ("Alice", "minecraft.command.say" | "minecraft.command.selector") => Some(true),
            ("Alice", "minecraft.command.time") => {
                (GRANT_TIME.load(Ordering::Relaxed) == 1).then_some(true)
            }
            ("Olga", "minecraft.command.say") => Some(false),
            // 下界里谁都不能用。 / Nobody may use this in the nether.
            (_, "minecraft.command.me") if player.dimension == 1 => Some(false),
            _ => None,
        })
    }
}

mod desk {
    use super::Desk;
    bamboo_plugin::export_plugin!(Desk, static_when = test);
}
mod provider {
    use super::Provider;
    bamboo_plugin::export_plugin!(Provider, static_when = test);
}

fn table(provided: bool) -> mc_bamboo_plugin::HookTable {
    let mut loader = mc_bamboo_plugin::Loader::default();
    let here = Path::new(".");
    unsafe {
        loader
            .register("desk", here, desk::bamboo_plugin_v1())
            .unwrap();
        if provided {
            loader
                .register("provider", here, provider::bamboo_plugin_v1())
                .unwrap();
        }
    }
    loader.freeze().unwrap()
}

fn installed(threads: usize, provided: bool) -> Harness {
    installed_on(Harness::new_islands(2, threads), provided)
}

fn installed_on(mut h: Harness, provided: bool) -> Harness {
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
        h.world.master.global.packs.commands = None;
    }
    h.world.install_plugins(table(provided), true);
    h
}

fn settle(h: &mut Harness, name: &str, x: f64) -> Client {
    let client = h.join_and_settle(name);
    h.move_to(&client, x, 8.5);
    h.receive_all_chunks(&client);
    client
}

fn run(h: &mut Harness, client: &Client, line: &str) {
    client.take_frames();
    h.request(client, PlayRequest::unsigned_command(line));
    h.tick();
}

fn says(client: &Client, text: &str) -> bool {
    let frames = client.take_frames();
    let mut chat = frames.iter().filter(|frame| frame.id == SYSTEM_CHAT);
    chat.any(|frame| {
        frame
            .body
            .windows(text.len())
            .any(|part| part == text.as_bytes())
    })
}

fn console(h: &mut Harness, line: &str) {
    h.inbox_sender()
        .send(Inbound::ConsoleCommand(line.to_owned()))
        .unwrap();
    h.tick();
}

fn rcon(h: &mut Harness, line: &str) -> String {
    let (send, receive) = std::sync::mpsc::channel();
    let reply = Box::new(move |text| send.send(text).unwrap());
    h.inbox_sender()
        .send(Inbound::RconCommand(line.to_owned(), reply))
        .unwrap();
    h.tick();
    receive.try_recv().unwrap()
}

fn set_level(h: &mut Harness, client: &Client, level: u8) {
    let region = h.player_region(client);
    region.players.get_mut(&client.id).unwrap().permission_level = level;
}

#[test]
fn replies_and_senders_follow_whoever_ran_the_command() {
    let _alone = alone();
    for threads in [0, 2] {
        let tag = |name: &str| format!("{name}{threads}");
        let mut h = installed(threads, false);
        let alice = settle(&mut h, "Alice", 8.5);
        let bob = settle(&mut h, "Bob", 648.5);
        let me = crate::plugin::handle(alice.id);

        run(&mut h, &alice, &format!("who {}", tag("player")));
        assert!(says(&alice, &format!("heard {}", tag("player"))));
        assert!(!says(&bob, "heard"), "只回给敲命令的人");
        let [(sender, info)] = heard(&tag("player"))[..] else {
            panic!("正好一次");
        };
        assert_eq!((sender, info.player, info.entity), (me, me, me));
        assert_eq!((info.kind, info.level), (abi::SENDER_PLAYER, 0));
        assert_eq!((info.location.x, info.location.dimension), (8.5, 0));

        // 让 Bob 执行：身份是 Bob，敲命令的、回话的、等级都还是 Alice。
        // Executed as Bob: the identity is Bob's while typing, replies and level stay Alice's.
        set_level(&mut h, &alice, 2);
        let line = format!("execute as Bob at @s run who {}", tag("as"));
        run(&mut h, &alice, &line);
        assert!(says(&alice, "heard"));
        assert!(!says(&bob, "heard"));
        let [(sender, info)] = heard(&tag("as"))[..] else {
            panic!("正好一次");
        };
        assert_eq!((sender, info.player), (me, me));
        assert_eq!(info.entity, crate::plugin::handle(bob.id));
        assert_eq!((info.kind, info.level), (abi::SENDER_PLAYER, 2));
        assert_eq!(info.location.x, 648.5);
        // 反过来，等级低的人借不到别人的等级。
        // The other way round, a low level is not raised by whoever it executes as.
        set_level(&mut h, &alice, 0);
        set_level(&mut h, &bob, 4);
        run(&mut h, &alice, &format!("staff {}", tag("low")));
        run(
            &mut h,
            &alice,
            &format!("execute as Bob run staff {}", tag("low")),
        );
        assert!(heard(&tag("low")).is_empty());

        console(&mut h, &format!("who {}", tag("console")));
        let [(sender, info)] = heard(&tag("console"))[..] else {
            panic!("正好一次");
        };
        assert_eq!((sender, info.player, info.entity), (0, 0, 0));
        assert_eq!((info.kind, info.level), (abi::SENDER_CONSOLE, 4));

        let answer = rcon(&mut h, &format!("who {}", tag("rcon")));
        assert_eq!(answer, format!("heard {}", tag("rcon")));
        assert_eq!(heard(&tag("rcon"))[0].1.kind, abi::SENDER_RCON);

        // 命令方块：等级 2，回话进它自己的输出。
        // A command block has level 2 and keeps the reply as its own output.
        let line = format!("who {}", tag("block"));
        console(
            &mut h,
            &format!("setblock 10 -58 8 repeating_command_block{{auto:1b,Command:\"{line}\"}}"),
        );
        for _ in 0..3 {
            h.tick();
        }
        let found = heard(&tag("block"));
        let (sender, info) = *found.first().expect("命令方块跑了插件的命令");
        assert_eq!((sender, info.player, info.entity), (0, 0, 0));
        assert_eq!((info.kind, info.level), (abi::SENDER_COMMAND_BLOCK, 2));
        assert_eq!((info.location.x, info.location.y), (10.5, -57.5));
        h.world.settle_islands();
        let region = h.player_region(&alice);
        let record = &region.command_blocks[&mc_bamboo_core::BlockPos::new(10, -58, 8)];
        let output = record.archive();
        assert!(output.success_count > 0);
        let output = format!("{:?}", output.last_output);
        assert!(
            output.contains(&format!("heard {}", tag("block"))),
            "{output}"
        );
        h.world.plugins.as_ref().unwrap().hooks.disable();
    }
}

/// 插件排的命令选得到别的岛上的实体，写不写开头的 `/` 都一样，也不用把岛拼起来。
/// A command a plugin queues selects entities on other islands, with or without the leading `/`,
/// and joins no islands.
#[test]
fn a_queued_command_reaches_entities_on_every_island() {
    let _alone = alone();
    for threads in [0, 2] {
        let mut h = installed(threads, false);
        let alice = settle(&mut h, "Alice", 8.5);
        let _bob = settle(&mut h, "Bob", 648.5);
        set_level(&mut h, &alice, 4);
        let base = 7000 + threads as u64 * 10;
        for (at, (slash, who)) in [("", "self"), ("/", "self"), ("/", "console")]
            .into_iter()
            .enumerate()
        {
            for x in [10, 650] {
                console(&mut h, &format!("summon marker {x} 80 8"));
            }
            let joined = h.world.islands.unified;
            let user = base + at as u64;
            let line = format!("errand run 4 {who} {user} {slash}kill @e[type=marker]");
            run(&mut h, &alice, &line);
            for _ in 0..3 {
                h.tick();
            }
            assert_eq!(results(user), [2], "{line}");
            assert_eq!(h.world.islands.unified, joined, "{line}");
        }
        h.world.plugins.as_ref().unwrap().hooks.disable();
    }
}

/// 单岛走直接执行的那条路，成功数照记，比较器才读得到。
/// One island runs commands directly; the success count is kept there too, for comparators.
#[test]
fn a_command_block_counts_plugin_commands_that_worked() {
    let _alone = alone();
    let mut h = installed_on(Harness::new_with_island_threads(2, false, 0), false);
    let alice = settle(&mut h, "Alice", 8.5);
    for (line, worked) in [("who single", 1), ("everywhere", 1), ("errand run 9", 0)] {
        console(
            &mut h,
            &format!("setblock 10 -58 8 repeating_command_block{{auto:1b,Command:\"{line}\"}}"),
        );
        for _ in 0..3 {
            h.tick();
        }
        let region = h.player_region(&alice);
        let record = &region.command_blocks[&mc_bamboo_core::BlockPos::new(10, -58, 8)];
        assert_eq!(record.archive().success_count, worked, "{line}");
        console(&mut h, "setblock 10 -58 8 air");
    }
    h.world.plugins.as_ref().unwrap().hooks.disable();
}

#[test]
fn a_command_block_may_run_a_whole_world_command() {
    let _alone = alone();
    for threads in [0, 2] {
        let mut h = installed(threads, false);
        let _alice = settle(&mut h, "Alice", 8.5);
        let _bob = settle(&mut h, "Bob", 648.5);
        HEARD
            .lock()
            .unwrap()
            .retain(|(tag, ..)| tag != "everywhere");
        console(
            &mut h,
            "setblock 10 -58 8 repeating_command_block{auto:1b,Command:\"everywhere\"}",
        );
        for _ in 0..4 {
            h.tick();
        }
        console(&mut h, "setblock 10 -58 8 air");
        let found = heard("everywhere");
        assert!(!found.is_empty());
        for (sender, info) in found {
            assert_eq!((sender, info.kind), (0, abi::SENDER_COMMAND_BLOCK));
            assert_eq!(info.location.x, 10.5);
        }
        h.world.plugins.as_ref().unwrap().hooks.disable();
    }
}

#[test]
fn functions_may_use_plugin_commands_at_their_own_level() {
    let _alone = alone();
    for threads in [0, 2] {
        let tag = |name: &str| format!("{name}f{threads}");
        let dir = WorldDir::new(&format!("plugin-commands-{threads}"));
        let path =
            |name: &str| format!("datapacks/counter/data/counter/function/{name}.mcfunction");
        let body = format!(
            "who {}\nstaff {}\n$who $(x)\nexecute as Bob run who {}\n",
            tag("plain"),
            tag("staff"),
            tag("as")
        );
        dir.write(&path("tick"), &format!("who {}\n", tag("tick")));
        dir.write(&path("plain"), &format!("who {}\nseed {0}\n", tag("own")));
        dir.write(&path("macro"), &body);
        let (inbox, receiver) = crate::inbound::channel();
        let config = WorldConfig {
            view_distance: 2,
            world_dir: Some(dir.root().to_owned()),
            island_threads: threads,
            ..Default::default()
        };
        let keys = secure_chat::empty_keys();
        let world = World::build(config, receiver, keys, None, false, Some(table(false)));
        let mut h = Harness::from_world(world, inbox);
        assert_eq!(
            h.global().packs.data.functions.function_count(),
            5,
            "全都编得过"
        );
        h.tick();
        let ticked = heard(&tag("tick"));
        assert_eq!(ticked.len(), 1, "一刻一次");
        assert_eq!(ticked[0].0, 0);
        assert_eq!(
            (ticked[0].1.kind, ticked[0].1.level),
            (abi::SENDER_FUNCTION, 2)
        );

        let alice = h.join_and_settle("Alice");
        let bob = settle(&mut h, "Bob", 648.5);
        // 几座岛各跑一遍 `#tick`，没有实体的来源只算一次。
        // Every island runs `#tick`; a source without an entity still counts once.
        let before = heard(&tag("tick")).len();
        for _ in 0..5 {
            h.tick();
        }
        assert_eq!(heard(&tag("tick")).len(), before + 5);
        let me = crate::plugin::handle(alice.id);
        set_level(&mut h, &alice, 2);
        run(&mut h, &alice, "function counter:plain");
        assert!(!says(&alice, "heard"), "函数是静默的");
        // `/seed` 的短名归插件。 / The plugin owns the short name `/seed`.
        assert_eq!(heard(&tag("own")).len(), 2);
        let macro_line = format!("function counter:macro {{x:\"{}\"}}", tag("macro"));
        run(&mut h, &alice, &macro_line);
        for name in ["plain", "staff", "macro", "as"] {
            let [(sender, info)] = heard(&tag(name))[..] else {
                panic!("{name}：正好一次");
            };
            assert_eq!((sender, info.player), (me, me), "{name}");
            assert_eq!(info.kind, abi::SENDER_FUNCTION, "{name}");
            let identity = if name == "as" { bob.id } else { alice.id };
            assert_eq!(info.entity, crate::plugin::handle(identity), "{name}");
        }
        h.world.plugins.as_ref().unwrap().hooks.disable();
        h.shut_down();
    }
}

#[test]
fn queued_commands_run_as_asked_and_answer_with_their_result() {
    let _alone = alone();
    for threads in [0, 2] {
        let mut h = installed(threads, false);
        let alice = settle(&mut h, "Alice", 8.5);
        let bob = settle(&mut h, "Bob", 648.5);
        let base = 1000 * (threads as u64 + 1);
        let errand = |h: &mut Harness, line: &str| {
            run(h, &alice, line);
            h.tick();
            h.tick();
        };
        // 本人是 0 级，插件给了 2 级；反馈照发给他。
        // The player has level 0 and the plugin grants 2; he still gets the feedback.
        errand(
            &mut h,
            &format!("errand run 2 self {} time set 77", base + 1),
        );
        assert_eq!(results(base + 1), [77]);
        assert!(says(&alice, "commands.time.set"));
        assert_eq!(h.player(&alice).permission_level, 0);
        errand(
            &mut h,
            &format!("errand run 0 self {} time set 78", base + 2),
        );
        assert_eq!(results(base + 2), [0], "等级不够");
        errand(
            &mut h,
            &format!("errand run 4 console {} give @a stone 3", base + 3),
        );
        assert_eq!(results(base + 3), [2], "两座岛上的两个人都给到了");
        errand(
            &mut h,
            &format!(
                "errand run 4 console {} execute as @a run scoreboard players set @s nope 1",
                base + 4
            ),
        );
        assert_eq!(results(base + 4), [0]);
        errand(
            &mut h,
            &format!(
                "errand run 4 self {} execute as @a run execute at @s run give @s stone 5",
                base + 5
            ),
        );
        assert_eq!(results(base + 5), [1], "最后一个分支的结果");
        errand(
            &mut h,
            &format!("errand run 4 self {} who errand{threads}", base + 6),
        );
        assert_eq!(results(base + 6), [1]);
        let (sender, info) = heard(&format!("errand{threads}"))[0];
        assert_eq!((sender, info.level), (crate::plugin::handle(alice.id), 4));

        // 走了的人：没做成，回答照样来一次。 / Someone who left: it fails, and answers once.
        run(
            &mut h,
            &bob,
            &format!("errand run 4 self {} time set 99", base + 7),
        );
        h.leave(&bob);
        for _ in 0..3 {
            h.tick();
        }
        assert_eq!(results(base + 7).len(), 1);
        // 插件停了以后不再跑。 / Nothing runs once the plugin stopped.
        let before = h.global().time().0;
        h.request(
            &alice,
            PlayRequest::unsigned_command(format!("errand run 4 console {} time set 5", base + 8)),
        );
        h.tick();
        h.world.plugins.as_ref().unwrap().hooks.disable();
        h.tick();
        h.tick();
        assert!(results(base + 8).len() <= 1);
        assert!(h.global().time().0 >= before);
    }
}

#[test]
fn a_taken_over_name_leaves_the_vanilla_command_under_its_full_one() {
    let _alone = alone();
    let mut h = installed(0, false);
    let alice = settle(&mut h, "Alice", 8.5);
    set_level(&mut h, &alice, 2);
    run(&mut h, &alice, "seed taken");
    assert_eq!(heard("taken").len(), 1);
    run(&mut h, &alice, "desk:seed taken");
    assert_eq!(heard("taken").len(), 2);
    run(&mut h, &alice, "minecraft:seed");
    assert!(says(&alice, "commands.seed.success"));
    run(&mut h, &alice, "help seed");
    assert!(says(&alice, "/seed [<arguments>]"));
    run(&mut h, &alice, "plugins");
    assert!(says(&alice, "desk (/seed)"));
    assert!(rcon(&mut h, "plugins").contains("/minecraft:seed"));
    h.world.plugins.as_ref().unwrap().hooks.disable();
}

#[test]
fn a_provider_governs_vanilla_commands_and_its_answers_are_kept() {
    let _alone = alone();
    for threads in [0, 2] {
        GRANT_TIME.store(0, Ordering::Relaxed);
        let mut h = installed(threads, true);
        let alice = settle(&mut h, "Alice", 8.5);
        let olga = settle(&mut h, "Olga", 648.5);
        set_level(&mut h, &olga, 4);
        h.request(&olga, PlayRequest::unsigned_command("refresh tree"));
        h.tick();
        h.tick();

        alice.take_frames();
        h.request(&alice, PlayRequest::unsigned_command("say @a hello"));
        h.tick();
        let heard = alice.take_frames();
        let said = |text: &str| {
            let mut bodies = heard.iter().map(|frame| &frame.body[..]);
            bodies.any(|body| body.windows(text.len()).any(|part| part == text.as_bytes()))
        };
        assert!(said("hello") && !said("@a"), "选择器也用得了，不是当成原文");
        run(&mut h, &olga, "say hello");
        assert!(says(&olga, "command.unknown.command"));
        // 套一层也绕不过去。 / Wrapping it does not get around the answer.
        for wrapped in ["execute run say sneaky", "return run say sneaky"] {
            run(&mut h, &olga, wrapped);
            let heard = olga.take_frames();
            let said = heard.iter().any(|frame| {
                let mut parts = frame.body.windows(6);
                frame.id != SYSTEM_CHAT && parts.any(|part| part == b"sneaky")
            });
            assert!(!said, "{wrapped}");
            assert!(
                heard.iter().any(|frame| frame.id == SYSTEM_CHAT),
                "{wrapped}"
            );
        }
        // 没有意见的看等级。 / Where it abstains the level decides.
        run(&mut h, &alice, "time set 5");
        assert!(says(&alice, "command.unknown.command"));
        run(&mut h, &olga, "time set 5");
        assert!(says(&olga, "commands.time.set"));

        // 问过一遍就记着。 / Answers are kept.
        let asked = ASKED.load(Ordering::Relaxed);
        for _ in 0..5 {
            run(&mut h, &alice, "say again");
            run(&mut h, &olga, "time set 5");
        }
        assert_eq!(ASKED.load(Ordering::Relaxed), asked);
        GRANT_TIME.store(1, Ordering::Relaxed);
        run(&mut h, &alice, "time set 6");
        assert!(says(&alice, "command.unknown.command"), "还没有叫重问");
        run(&mut h, &alice, "refresh tree");
        alice.take_frames();
        h.tick();
        h.tick();
        let trees = alice.take_frames();
        assert_eq!(trees.iter().filter(|frame| frame.id == COMMANDS).count(), 1);
        run(&mut h, &alice, "time set 6");
        assert!(says(&alice, "commands.time.set"));

        // 告示牌、奖励函数这种换过等级的不问他本人的权限。
        // Sources with a level of their own, such as signs, are not judged by the player's rights.
        let region = h.player_region(&olga);
        let graph = |region: &Region, level| {
            let line = "say hi";
            crate::command::may_use_line(region, olga.id, line, level)
        };
        assert!(!graph(region, 4));
        let bound = crate::command::source::with_permission(olga.id, Some(2), || graph(region, 2));
        assert!(bound);

        // 别人的一次查询让提供者崩了：它给过的不再算数，都看等级。
        // Someone else's query crashes the provider: what it granted no longer counts, levels do.
        for _ in 0..200 {
            h.tick(); // 说得太快会被踢。 / Talking too fast gets one kicked.
        }
        run(&mut h, &alice, "time set 7");
        assert!(says(&alice, "commands.time.set"));
        GRANT_TIME.store(2, Ordering::Relaxed);
        set_level(&mut h, &olga, 3);
        run(&mut h, &olga, "say hello");
        h.tick();
        h.tick();
        run(&mut h, &alice, "time set 8");
        assert!(says(&alice, "command.unknown.command"));
        run(&mut h, &olga, "say hello");
        assert!(!says(&olga, "command.unknown.command"));
        h.world.plugins.as_ref().unwrap().hooks.disable();
    }
}

/// 关服前最后一刻排的命令不跑了，等结果的仍听得到没做成。
/// A command queued in the very last tick does not run, and its result still comes, as a failure.
#[test]
fn a_command_queued_as_the_server_stops_answers_too() {
    let _alone = alone();
    for threads in [0, 2] {
        let mut h = installed(threads, false);
        let alice = settle(&mut h, "Alice", 8.5);
        let user = 9000 + threads as u64;
        let line = format!("errand run 4 console {user} time set 5");
        h.request(&alice, PlayRequest::unsigned_command(line));
        h.shut_down();
        assert_eq!(results(user), [0], "{threads}");
    }
}
