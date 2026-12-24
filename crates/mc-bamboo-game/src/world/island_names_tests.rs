//! 命令里显示出来的实体名字和 Tab 补全：实体在发起人自己的岛上、在别的岛上（齐步和混合驱动）、
//! 整个世界只有一个岛，看到的都一样。
//!
//! Entity names shown by commands, and tab completion: the same whether the entity is on the
//! sender's island, on another one (lockstep and hybrid drive), or the world is one island.

use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::{ChunkPos, Vec3};
use mc_bamboo_data::{packets::play::clientbound, registries::entity_type};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::packet::play::PlayRequest;

use super::{
    island_split_tests::with_stack,
    tests::{Client, Frame, Harness, frames_with_id},
};
use crate::command::test_support::describe;

/// `None` 是整个世界一个岛，`Some(n)` 是多岛、`n` 条岛线程（0 是齐步）。
/// `None` is one island for the whole world, `Some(n)` several with `n` island threads (0 is
/// lockstep).
const DRIVES: [Option<usize>; 3] = [None, Some(0), Some(2)];

struct Scene {
    h: Harness,
    keeper: Client,
    away: Client,
}

impl Scene {
    /// Keeper 是 OP，AwayKeeper 远在另一个岛上，身边有一头叫 Bessie 的牛和一只没有名字的猪。
    /// Keeper is an op; AwayKeeper is far off on another island beside a cow named Bessie and an
    /// unnamed pig.
    fn new(drive: Option<usize>) -> Self {
        let mut h = match drive {
            None => Harness::new_one_island(2),
            Some(threads) => Harness::new_islands(2, threads),
        };
        let keeper = h.join_and_settle("Keeper");
        let away = h.join_and_settle("AwayKeeper");
        h.move_to(&away, 408.5, 8.5);
        h.receive_all_chunks(&away);
        assert_eq!(
            drive.is_some(),
            h.world.islands.island_of_player(keeper.id)
                != h.world.islands.island_of_player(away.id)
        );
        let region = h.player_region(&keeper);
        region
            .players
            .get_mut(&keeper.id)
            .expect("在世界里")
            .permission_level = 4;
        let at = h.player(&away).position();
        for (index, mut mob) in [
            Entity::cow(at.add(Vec3::new(2.0, 0.0, 0.0))),
            Entity::by_mob_type(
                mc_bamboo_blocks::entity::mob::MobType::Pig,
                at.add(Vec3::new(0.0, 0.0, 2.0)),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            mob.with_mob(|_, mob| {
                mob.no_ai = true;
                mob.no_gravity = true;
            });
            mob.tags_mut()
                .extend(["herd".to_owned(), format!("kept{index}")]);
            if index == 0 {
                mob.set_custom_name(Some(Tag::String("Bessie".to_owned())));
            }
            h.player_region(&away).entities.spawn(mob);
        }
        Self { h, keeper, away }
    }

    fn ask(&mut self, request: PlayRequest) {
        self.h.request(&self.keeper, request);
        for _ in 0..4 {
            self.h.tick();
        }
    }

    /// Keeper 发一条命令，返回他收到的帧。 / Keeper runs a command; returns the frames they get.
    fn run(&mut self, line: &str) -> Vec<Frame> {
        self.keeper.take_frames();
        self.away.take_frames();
        self.ask(PlayRequest::unsigned_command(line.to_owned()));
        self.keeper.take_frames()
    }

    /// Keeper 发一条命令后收到的唯一一条系统消息。
    /// The one system message Keeper gets after running a command.
    fn message(&mut self, line: &str) -> Tag {
        let frames = self.run(line);
        let found = frames_with_id(&frames, clientbound::SYSTEM_CHAT);
        assert_eq!(found.len(), 1, "`{line}`");
        text(&found[0].body).0
    }

    /// `disguised_chat` 的正文和名字。 / The content and the name of the `disguised_chat`.
    fn said(&mut self, line: &str) -> (Tag, Tag) {
        let frames = self.run(line);
        let found = frames_with_id(&frames, clientbound::DISGUISED_CHAT);
        assert_eq!(found.len(), 1, "`{line}`");
        let (content, rest) = text(&found[0].body);
        let mut reader = mc_bamboo_protocol::codec::Reader::new(rest);
        reader.varint().expect("聊天类型");
        (content, text(reader.remaining()).0)
    }

    fn suggestions(&mut self, line: &str) -> Vec<String> {
        self.keeper.take_frames();
        self.ask(PlayRequest::CommandSuggestion {
            id: 7,
            command: line.to_owned(),
        });
        let frames = self.keeper.take_frames();
        let found = frames_with_id(&frames, clientbound::COMMAND_SUGGESTIONS);
        assert_eq!(found.len(), 1, "`{line}`");
        let mut body = mc_bamboo_protocol::codec::Reader::new(&found[0].body);
        assert_eq!(body.varint().expect("编号"), 7);
        body.varint().expect("起点");
        body.varint().expect("长度");
        let count = body.varint().expect("条数");
        (0..count)
            .map(|_| {
                let text = body.string(32767).expect("候选").to_owned();
                assert!(!body.bool().expect("提示"));
                text
            })
            .collect()
    }
}

fn text(body: &[u8]) -> (Tag, &[u8]) {
    let mut nbt = mc_bamboo_nbt::Reader::new(body, mc_bamboo_nbt::Accounter::unlimited());
    let tag = nbt.tag().expect("文本");
    (tag, &body[nbt.read()..])
}

fn on_every_drive(test: impl Fn(&mut Scene) + Send + 'static) {
    with_stack(move || {
        for drive in DRIVES {
            test(&mut Scene::new(drive));
        }
    });
}

fn field<'a>(tag: &'a Tag, name: &str) -> &'a Tag {
    let Tag::Compound(fields) = tag else {
        panic!("{tag:?}");
    };
    let found = fields.iter().find(|(key, _)| key == name);
    &found.unwrap_or_else(|| panic!("{name}: {tag:?}")).1
}

/// `SelectorContents.resolve`：每个选中的实体是它的 `getDisplayName()`（队伍样式、悬停、插入
/// 文本），一个时就是它自己，多个用分隔符连起来。`@s` 是命令的来源，不是收到的人。
///
/// `SelectorContents.resolve`: each selected entity is its `getDisplayName()` (team style, hover,
/// insertion); one stands alone, several are joined by the separator. `@s` is the command source,
/// not the receiver.
#[test]
fn text_selectors_show_entities_wherever_they_are() {
    on_every_drive(|scene| {
        scene.run("team add red");
        scene.run("team modify red color red");
        scene.run("team join red @e[type=cow]");
        let one = scene.message(r#"tellraw @s {"selector":"@e[type=cow]"}"#);
        assert_eq!(describe(&one), "Bessie");
        assert_eq!(*field(&one, "color"), Tag::String("red".into()));
        let hover = field(&one, "hover_event");
        assert_eq!(*field(hover, "id"), Tag::String("minecraft:cow".into()));
        assert_eq!(*field(hover, "name"), Tag::String("Bessie".into()));
        assert!(matches!(field(&one, "insertion"), Tag::String(_)));

        let two = r#"{"selector":"@e[tag=herd]"}"#;
        assert_eq!(
            describe(&scene.message(&format!("tellraw @s {two}"))),
            "Bessie, entity.minecraft.pig"
        );
        assert_eq!(
            describe(&scene.message(
                r#"tellraw @s {"selector":"@e[tag=herd]","separator":{"text":" + "},"extra":["!"]}"#
            )),
            "Bessie + entity.minecraft.pig!"
        );
        let frames = scene.run(&format!("title @s title {two}"));
        let title = frames_with_id(&frames, clientbound::SET_TITLE_TEXT);
        assert_eq!(
            describe(&text(&title[0].body).0),
            "Bessie, entity.minecraft.pig"
        );
        assert_eq!(
            describe(
                &scene.message(r#"execute as @e[type=cow] run tellraw Keeper {"selector":"@s"}"#)
            ),
            "Bessie"
        );
        let player = scene.message(r#"tellraw @s {"selector":"AwayKeeper"}"#);
        assert_eq!(describe(&player), "AwayKeeper");
        field(&player, "click_event");
    });
}

/// `MessageArgument.Message.toComponent`：消息里的选择器换成实体的显示名，样式也带着。
/// `ScoreContents.findTargetName`：分数的名字可以是选中的实体。
///
/// `MessageArgument.Message.toComponent`: a selector in a message becomes the entities' display
/// names, styles included. `ScoreContents.findTargetName`: a score's name may be a selected entity.
#[test]
fn messages_and_scores_name_entities_wherever_they_are() {
    on_every_drive(|scene| {
        let (content, name) = scene.said("say moo @e[tag=herd] end");
        assert_eq!(describe(&content), "moo Bessie, entity.minecraft.pig end");
        assert!(format!("{content:?}").contains("hover_event"));
        assert_eq!(describe(&name), "Keeper");
        scene.run("scoreboard objectives add hits dummy");
        scene.run("scoreboard players set @e[type=cow] hits 5");
        assert_eq!(
            describe(
                &scene
                    .message(r#"tellraw @s {"score":{"name":"@e[type=cow]","objective":"hits"}}"#)
            ),
            "5"
        );
    });
}

/// `ChatType.bind(key, source)`：发言人是 `CommandSourceStack.getDisplayName()`，`execute as`
/// 换过以后就是那个实体。
///
/// `ChatType.bind(key, source)`: the speaker is `CommandSourceStack.getDisplayName()`, which is
/// the entity once `execute as` has changed it.
#[test]
fn whoever_execute_puts_in_charge_is_the_speaker() {
    on_every_drive(|scene| {
        for (command, content) in [
            ("say moo", "moo"),
            ("me moos", "moos"),
            ("msg Keeper moo", "moo"),
        ] {
            let line = format!("execute as @e[type=cow] run {command}");
            // `/msg` 给发起人的回执和给收件人的都到 Keeper 这里。
            // `/msg` sends Keeper both the sender's copy and the receiver's.
            let frames = scene.run(&line);
            let found = frames_with_id(&frames, clientbound::DISGUISED_CHAT);
            assert!(!found.is_empty(), "`{line}`");
            for frame in found {
                let (said, rest) = text(&frame.body);
                assert_eq!(describe(&said), content);
                let mut reader = mc_bamboo_protocol::codec::Reader::new(rest);
                reader.varint().expect("聊天类型");
                let name = text(reader.remaining()).0;
                assert_eq!(describe(&name), "Bessie", "`{line}`");
                field(&name, "hover_event");
            }
        }
        let (_, name) = scene.said("execute as AwayKeeper run say hi");
        assert_eq!(describe(&name), "AwayKeeper");
        let (_, name) = scene.said("execute as @e[type=pig] run say oink");
        assert_eq!(describe(&name), "entity.minecraft.pig");
    });
}

/// `Scoreboard$1.set`：打开 `displayAutoUpdate` 时分数的显示名换成持有者的 `getDisplayName()`。
///
/// `Scoreboard$1.set`: with `displayAutoUpdate` on, the score's display becomes the holder's
/// `getDisplayName()`.
#[test]
fn auto_updated_scores_show_the_entity_name() {
    on_every_drive(|scene| {
        scene.run("scoreboard objectives add hits dummy");
        scene.run("scoreboard objectives setdisplay sidebar hits");
        scene.run("scoreboard objectives modify hits displayautoupdate true");
        for line in [
            "scoreboard players set @e[type=cow] hits 3",
            "scoreboard players add @e[type=cow] hits 3",
            "execute as @e[type=cow] store result score @s hits run data get entity @s Pos[1]",
        ] {
            scene.run("scoreboard players reset * hits");
            let frames = scene.run(line);
            let found = frames_with_id(&frames, clientbound::SET_SCORE);
            assert_eq!(found.len(), 1, "`{line}`");
            let mut body = mc_bamboo_protocol::codec::Reader::new(&found[0].body);
            let owner = body.string(32767).expect("持有者").to_owned();
            body.string(32767).expect("目标");
            body.varint().expect("分数");
            assert!(body.bool().expect("有显示名"), "`{line}`");
            let shown = text(body.remaining()).0;
            assert_eq!(describe(&shown), "Bessie", "`{line}`");
            assert_eq!(*field(&shown, "insertion"), Tag::String(owner));
        }
    });
}

/// `TagCommand` / `AttributeCommand` 的补全直接 `EntityArgument.getEntities` / `getEntity`，和
/// 执行时选的一样。没有权限的人选不了，也不让全服等。
///
/// The completions of `TagCommand` / `AttributeCommand` call `EntityArgument.getEntities` /
/// `getEntity`, selecting as execution does. Without permission nothing is selected, and the
/// server is not made to wait.
#[test]
fn completions_look_at_entities_of_every_island() {
    on_every_drive(|scene| {
        let mut tags = scene.suggestions("/tag @e[tag=herd] remove ");
        tags.sort();
        assert_eq!(tags, ["herd", "kept0", "kept1"]);
        assert_eq!(
            scene.suggestions("/tag @e[type=cow] remove kept"),
            ["kept0"]
        );
        scene.run(
            "attribute @e[type=cow,limit=1] minecraft:max_health modifier add t:extra 2 add_value",
        );
        for ask in ["remove", "value get"] {
            assert_eq!(
                scene.suggestions(&format!(
                    "/attribute @e[type=cow,limit=1] minecraft:max_health modifier {ask} "
                )),
                ["t:extra"]
            );
        }
        let mut names = scene.suggestions("/tag ");
        names.retain(|name| !name.starts_with('@'));
        names.sort();
        assert_eq!(names, ["AwayKeeper", "Keeper"]);

        let region = scene.h.player_region(&scene.keeper);
        let keeper = region.players.get_mut(&scene.keeper.id);
        keeper.expect("在世界里").permission_level = 0;
        assert!(scene.suggestions("/tag @e[tag=herd] remove ").is_empty());
    });
}

/// 官方反馈里的名字是 `getDisplayName()`：队伍颜色、前后缀和悬停都在。`/scoreboard`、`/team` 用
/// `ScoreHolder.getFeedbackDisplayName()`，悬停换成计分板里的名字；写名字、写 UUID 和用选择器一样。
///
/// Names in vanilla feedback are `getDisplayName()`, with team colour, prefix, suffix and hover.
/// `/scoreboard` and `/team` use `ScoreHolder.getFeedbackDisplayName()`, which hovers to the
/// scoreboard name; typing a name or a UUID is the same as selecting.
#[test]
fn names_in_feedback_carry_the_team_and_the_hover() {
    on_every_drive(|scene| {
        let away = scene.away.clone();
        let cow = {
            let region = scene.h.player_region(&away);
            region
                .entities
                .iter_public()
                .find(|public| public.kind.entity_type() == entity_type::COW)
                .map(|public| uuid::Uuid::from_bytes(public.uuid).to_string())
                .expect("有一头牛")
        };
        // 管理员发得再快也不算刷屏。 / Operators never count as spamming.
        let keeper = scene.keeper.clone();
        let region = scene.h.player_region(&keeper);
        region.players.get_mut(&keeper.id).expect("在").is_op = true;
        scene.run("team add red");
        scene.run("team modify red color red");
        scene.run(r#"team modify red prefix "[R] ""#);
        scene.run("team join red AwayKeeper");
        scene.run("team join red Keeper");
        scene.run("team join red @e[type=cow]");
        scene.run("scoreboard objectives add hits dummy");
        let entity = "show_entity";
        let text = "show_text";
        for (line, at, name, hover) in [
            ("tag @e[type=cow] add one", 1, "[R] Bessie", entity),
            ("tag AwayKeeper add one", 1, "[R] AwayKeeper", entity),
            ("tag AwayKeeper list", 0, "[R] AwayKeeper", entity),
            ("tag AwayKeeper remove one", 1, "[R] AwayKeeper", entity),
            ("tp @e[type=cow] AwayKeeper", 0, "[R] Bessie", entity),
            ("tp @e[type=cow] AwayKeeper", 1, "[R] AwayKeeper", entity),
            (
                "ride @e[type=cow,limit=1] mount @e[type=pig,limit=1]",
                0,
                "[R] Bessie",
                entity,
            ),
            (
                "ride @e[type=cow,limit=1] dismount",
                0,
                "[R] Bessie",
                entity,
            ),
            ("rotate @e[type=cow,limit=1] 0 0", 0, "[R] Bessie", entity),
            (
                "data get entity @e[type=cow,limit=1] Air",
                0,
                "[R] Bessie",
                entity,
            ),
            ("team join red AwayKeeper", 0, "[R] AwayKeeper", text),
            ("team join red @e[type=cow]", 0, "[R] Bessie", text),
            (
                "scoreboard players set AwayKeeper hits 1",
                1,
                "[R] AwayKeeper",
                text,
            ),
            (
                "scoreboard players set @e[type=cow] hits 1",
                1,
                "[R] Bessie",
                text,
            ),
            (
                &format!("scoreboard players set {cow} hits 1"),
                1,
                "[R] Bessie",
                text,
            ),
            ("effect give @e[type=cow] speed", 1, "[R] Bessie", entity),
            ("effect clear AwayKeeper", 0, "", entity),
            ("effect give AwayKeeper speed", 1, "[R] AwayKeeper", entity),
            ("effect clear AwayKeeper", 0, "[R] AwayKeeper", entity),
            ("title AwayKeeper clear", 0, "[R] AwayKeeper", entity),
            ("give AwayKeeper iron_sword", 2, "[R] AwayKeeper", entity),
            ("enchant AwayKeeper sharpness", 1, "[R] AwayKeeper", entity),
            ("clear AwayKeeper", 1, "[R] AwayKeeper", entity),
            ("enchant @e[type=cow] sharpness", 0, "", entity),
            ("gamemode survival AwayKeeper", 0, "[R] AwayKeeper", entity),
            ("experience add AwayKeeper 1", 1, "[R] AwayKeeper", entity),
            (
                "experience query AwayKeeper levels",
                0,
                "[R] AwayKeeper",
                entity,
            ),
            ("spawnpoint AwayKeeper", 6, "[R] AwayKeeper", entity),
            ("damage @e[type=cow,limit=1] 1", 1, "[R] Bessie", entity),
            ("damage AwayKeeper 1", 1, "[R] AwayKeeper", entity),
            ("kill @e[type=cow]", 0, "[R] Bessie", entity),
        ] {
            if name.is_empty() {
                scene.run(line);
                continue;
            }
            let message = scene.message(line);
            let Tag::List(arguments) = field(&message, "with") else {
                panic!("`{line}`：{message:?}");
            };
            is_red(&arguments[at], name, hover, line);
        }
        // `*` 是 `ScoreHolder.forNameOnly`：只有名字。 / `*` is `ScoreHolder.forNameOnly`.
        scene.run("scoreboard players reset *");
        scene.run("scoreboard players set AwayKeeper hits 1");
        let message = scene.message("scoreboard players set * hits 2");
        let Tag::List(arguments) = field(&message, "with") else {
            panic!("{message:?}");
        };
        assert_eq!(plain(&arguments[1]), "AwayKeeper");
        assert!(!format!("{:?}", arguments[1]).contains("hover_event"));
    });
}

/// 管理员看到的命令反馈、进度公告、进服离服消息里的名字也是 `getDisplayName()`；管理员那条的来源
/// 是 `execute as` 换上的那个实体。
///
/// The names in what operators see of commands, in advancement announcements and in join and
/// leave messages are `getDisplayName()` too; the operators' line names the entity that
/// `execute as` put in charge.
#[test]
fn names_told_to_others_carry_the_team_and_the_hover() {
    on_every_drive(|scene| {
        let away = scene.away.clone();
        scene
            .h
            .player_region(&away)
            .players
            .get_mut(&away.id)
            .expect("在")
            .is_op = true;
        scene.run("team add red");
        scene.run("team modify red color red");
        scene.run(r#"team modify red prefix "[R] ""#);
        for name in ["AwayKeeper", "Keeper", "Late", "@e[type=cow]"] {
            scene.run(&format!("team join red {name}"));
        }
        let heard = |scene: &mut Scene, line: &str| {
            scene.keeper.take_frames();
            scene.away.take_frames();
            scene.ask(PlayRequest::unsigned_command(line.to_owned()));
            let frames = scene.away.take_frames();
            let found = frames_with_id(&frames, clientbound::SYSTEM_CHAT);
            assert_eq!(found.len(), 1, "`{line}`");
            text(&found[0].body).0
        };
        for (line, name) in [
            ("weather clear", "[R] Keeper"),
            ("execute as @e[type=cow] run weather clear", "[R] Bessie"),
        ] {
            let message = heard(scene, line);
            let Tag::List(arguments) = field(&message, "with") else {
                panic!("{message:?}");
            };
            is_red(&arguments[0], name, "show_entity", line);
        }
        let line = "advancement grant Keeper only minecraft:story/mine_stone";
        let frames = scene.run(line);
        let told: Vec<Tag> = frames_with_id(&frames, clientbound::SYSTEM_CHAT)
            .iter()
            .map(|frame| text(&frame.body).0)
            .collect();
        assert_eq!(told.len(), 2, "公告和反馈");
        for (message, key, at) in [
            (&told[0], "chat.type.advancement.task", 0),
            (&told[1], "commands.advancement.grant.one.to.one.success", 1),
        ] {
            assert_eq!(*field(message, "translate"), Tag::String(key.to_owned()));
            let Tag::List(arguments) = field(message, "with") else {
                panic!("{message:?}");
            };
            is_red(&arguments[at], "[R] Keeper", "show_entity", key);
        }
        scene.keeper.take_frames();
        let late = scene.h.join("Late");
        for _ in 0..4 {
            scene.h.tick();
        }
        scene.h.leave(&late);
        for _ in 0..4 {
            scene.h.tick();
        }
        let frames = scene.keeper.take_frames();
        let told = frames_with_id(&frames, clientbound::SYSTEM_CHAT);
        assert_eq!(told.len(), 2, "来了又走");
        for frame in told {
            let message = text(&frame.body).0;
            let Tag::List(arguments) = field(&message, "with") else {
                panic!("{message:?}");
            };
            is_red(&arguments[0], "[R] Late", "show_entity", "进服离服");
        }
    });
}

fn plain(tag: &Tag) -> String {
    let mut text = String::new();
    crate::command::rcon_text::append(tag, &mut text);
    text
}

/// 名字 `tag` 读起来是 `name`，红色，悬停动作是 `hover`。
/// The name `tag` reads `name`, is red and has the hover action `hover`.
fn is_red(tag: &Tag, name: &str, hover: &str, what: &str) {
    assert_eq!(plain(tag), name, "`{what}`");
    assert_eq!(
        *field(tag, "color"),
        Tag::String("red".to_owned()),
        "`{what}`"
    );
    assert_eq!(
        *field(field(tag, "hover_event"), "action"),
        Tag::String(hover.to_owned()),
        "`{what}`"
    );
}

/// 重定向之后（`execute … run`、`return run`）的补全和单独写那条命令一样：Brigadier 把最后那段
/// 上下文交给 `SuggestionProvider`，来源还是敲字的人，`execute as` 这时没有执行。
///
/// Completion behind a redirect (`execute … run`, `return run`) is that of the command alone:
/// Brigadier hands the last context to the `SuggestionProvider`, whose source is still the
/// person typing, as `execute as` has not run.
#[test]
fn completions_behind_a_redirect_are_those_of_the_command() {
    on_every_drive(|scene| {
        scene.run("tag Keeper add mine");
        for before in [
            "execute run ",
            "execute as @e[type=cow] at @s run ",
            "execute if entity @s run execute in minecraft:the_nether run ",
            "return run ",
        ] {
            let mut tags = scene.suggestions(&format!("/{before}tag @e[tag=herd] remove "));
            tags.sort();
            assert_eq!(tags, ["herd", "kept0", "kept1"], "{before}");
            let own = scene.suggestions(&format!("/{before}tag @s remove m"));
            assert_eq!(own, ["mine"], "{before}");
        }
        scene.run(
            "attribute @e[type=cow,limit=1] minecraft:max_health modifier add t:extra 2 add_value",
        );
        assert_eq!(
            scene.suggestions(
                "/execute as @e run attribute @e[type=cow,limit=1] minecraft:max_health modifier remove "
            ),
            ["t:extra"]
        );
        // 引号里的 `run tag` 不是命令。 / A quoted `run tag` is no command.
        assert!(
            scene
                .suggestions(r#"/execute as @e[name="run tag @s remove "] run tag @s add "#)
                .is_empty()
        );
    });
}

/// `ScoreboardCommand.suggestTriggers`：只列 `trigger` 准则的目标，并且选中的人里至少一个还没有
/// 分数或者还锁着；选不到人时没有候选。
///
/// `ScoreboardCommand.suggestTriggers`: only objectives of the `trigger` criterion that at least
/// one of the selected holders has no score in or still has locked; nothing without a holder.
#[test]
fn enabling_offers_the_triggers_someone_still_has_locked() {
    on_every_drive(|scene| {
        for line in [
            "scoreboard objectives add open trigger",
            "scoreboard objectives add shut trigger",
            "scoreboard objectives add plain dummy",
            "scoreboard players enable @a open",
            "scoreboard players enable Keeper shut",
        ] {
            scene.run(line);
        }
        for (targets, wanted) in [
            ("Keeper", &[][..]),
            ("AwayKeeper", &["shut"]),
            ("@a", &["shut"]),
            ("@s", &[]),
            ("*", &["shut"]),
            ("nobody", &["open", "shut"]),
            ("@e[type=cow]", &["open", "shut"]),
            ("@e[type=bat]", &[]),
        ] {
            for before in ["", "execute as @e run "] {
                let line = format!("/{before}scoreboard players enable {targets} ");
                assert_eq!(scene.suggestions(&line), wanted, "`{line}`");
            }
        }
        assert_eq!(
            scene.suggestions("/scoreboard players enable nobody SH"),
            ["shut"]
        );
        let region = scene.h.player_region(&scene.keeper);
        let keeper = region.players.get_mut(&scene.keeper.id);
        keeper.expect("在世界里").permission_level = 0;
        assert!(
            scene
                .suggestions("/scoreboard players enable AwayKeeper ")
                .is_empty()
        );
    });
}

/// 官方 `ScoreHolderArgument` 用 `PlayerList.getPlayerByName` 认手写的名字，不分大小写，分数和队伍
/// 都记在那名玩家真正的名字上；写他的 UUID 也是他。在哪个岛上、是不是函数里都一样。
///
/// Official `ScoreHolderArgument` looks a typed name up with `PlayerList.getPlayerByName`, which
/// ignores case, so scores and teams go to the player's real name; so does their UUID. The island
/// they are on and running from a function make no difference.
#[test]
fn typed_names_find_the_player_whatever_the_case() {
    on_every_drive(|scene| {
        let keeper = scene.keeper.clone();
        let region = scene.h.player_region(&keeper);
        region.players.get_mut(&keeper.id).expect("在").is_op = true;
        let uuid = scene.away.uuid;
        let dir = super::datapack_tests::WorldDir::new("typed-names");
        dir.write(
            "datapacks/counter/data/t/function/go.mcfunction",
            "scoreboard players add AWAYKEEPER hits 10\n\
             team join blue AWAYKEEPER\n\
             execute if score awaykeeper hits matches 13 run scoreboard players set #seen hits 1\n\
             execute store result score awayKeeper stored run scoreboard players get AwayKEEPER hits",
        );
        let world = &mut scene.h.world;
        world.master.global.packs.data = crate::datapack::PackState::open(
            Some(dir.root().join("datapacks")),
            &Default::default(),
            2,
        )
        .expect("数据包读得进来")
        .data;
        world.publish_global();

        for line in [
            "scoreboard objectives add hits dummy",
            "scoreboard objectives add stored dummy",
            "team add red",
            "team add blue",
            "team join red AWAYKEEPER",
        ] {
            scene.run(line);
        }
        let board = |scene: &Scene| std::sync::Arc::clone(scene.h.global().scoreboard());
        assert_eq!(board(scene).team_of("AwayKeeper"), Some("red"));
        scene.run("scoreboard players set awaykeeper hits 1");
        scene.run(&format!("scoreboard players add {uuid} hits 2"));
        // 不在线的名字和 `#` 开头的照写。 / Offline names and `#` names stay as typed.
        scene.run("scoreboard players set nobody hits 5");
        scene.run("scoreboard players set #keeper hits 6");
        assert_eq!(board(scene).score_value("AwayKeeper", "hits"), Some(3));
        scene.run("function t:go");
        let after = board(scene);
        let mut holders = after.tracked_players();
        // 测试包自己每刻记一次。 / The test pack counts ticks of its own.
        holders.retain(|name| name != "#ticks");
        holders.sort();
        assert_eq!(holders, ["#keeper", "#seen", "AwayKeeper", "nobody"]);
        assert_eq!(after.score_value("AwayKeeper", "hits"), Some(13));
        assert_eq!(after.score_value("AwayKeeper", "stored"), Some(13));
        assert_eq!(after.team_of("AwayKeeper"), Some("blue"));

        // 人走了，名字又只是名字。 / Once they leave it is only a name again.
        let away = scene.away.clone();
        scene.h.leave(&away);
        scene.h.tick();
        scene.run("scoreboard players set awaykeeper hits 9");
        assert_eq!(board(scene).score_value("awaykeeper", "hits"), Some(9));
        assert_eq!(board(scene).score_value("AwayKeeper", "hits"), Some(13));
    });
}

/// 从别的维度里执行时，玩家在反馈里照样有名字。
/// Players keep their name in feedback when the command runs in another dimension.
#[test]
fn feedback_names_players_of_other_dimensions() {
    let test = |scene: &mut Scene| {
        let keeper = scene.keeper.clone();
        let region = scene.h.player_region(&keeper);
        region.players.get_mut(&keeper.id).expect("在").is_op = true;
        let (nether, chunk) = (mc_bamboo_core::DimId::Nether, ChunkPos::new(0, 0));
        scene.h.world.force_chunk_in(nether, chunk, true);
        let loaded = |scene: &Scene| scene.h.world.islands.island_of_chunk_in(nether, chunk);
        for _ in 0..64 {
            if loaded(scene).is_none() {
                scene.h.tick();
            }
        }
        assert!(loaded(scene).is_some(), "下界要有岛");
        scene.run("scoreboard objectives add hits dummy");
        scene.run("team add red");
        for (line, at) in [
            ("give AwayKeeper iron_sword", 2),
            ("enchant AwayKeeper sharpness", 1),
            ("clear AwayKeeper", 1),
            ("title AwayKeeper clear", 0),
            ("gamemode survival AwayKeeper", 0),
            ("experience add AwayKeeper 1", 1),
            ("experience query AwayKeeper levels", 0),
            ("effect give AwayKeeper speed", 1),
            ("tag AwayKeeper add one", 1),
            ("scoreboard players set AwayKeeper hits 1", 1),
            ("team join red AwayKeeper", 0),
            ("kick AwayKeeper", 0),
        ] {
            let message = scene.message(&format!("execute in minecraft:the_nether run {line}"));
            let Tag::List(arguments) = field(&message, "with") else {
                panic!("`{line}`：{message:?}");
            };
            assert_eq!(plain(&arguments[at]), "AwayKeeper", "`{line}`");
            field(&arguments[at], "hover_event");
        }
    };
    // 只有一个岛的世界没有别的维度。 / A one-island world has no other dimension.
    with_stack(move || {
        for drive in [Some(0), Some(2)] {
            test(&mut Scene::new(drive));
        }
    });
}

/// 没人看反馈时名字不去拼，消息里要说的名字照样有。
/// Names nobody reads are not built; those that are part of what is said still are.
#[test]
fn silent_commands_do_not_build_names() {
    use crate::command::{feedback, select::Target, source};
    on_every_drive(|scene| {
        let id = scene.keeper.id;
        let region = scene.h.player_region(&scene.keeper);
        let read = |region: &crate::region::Region| {
            plain(
                source::display_name(region, Target::Player(id))
                    .expect("在")
                    .tag(),
            )
        };
        assert_eq!(read(region), "Keeper");
        feedback::with_output(true, false, || {
            assert_eq!(read(region), "");
            let speaker = source::speaker(region, id);
            assert_eq!(plain(speaker.tag()), "Keeper");
        });
        // 追踪器要记失败的原因。 / A tracer records why commands fail.
        feedback::with_output(true, true, || assert_eq!(read(region), "Keeper"));
    });
}
