//! 命令里显示出来的实体名字和 Tab 补全：实体在发起人自己的岛上、在别的岛上（齐步和混合驱动）、
//! 整个世界只有一个岛，看到的都一样。
//!
//! Entity names shown by commands, and tab completion: the same whether the entity is on the
//! sender's island, on another one (lockstep and hybrid drive), or the world is one island.

use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::Vec3;
use mc_bamboo_data::packets::play::clientbound;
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
