//! `/teammsg` 和 `/tm` 的单元测试。
//!
//! Unit tests for `/teammsg` and `/tm`.

use mc_bamboo_data::registries::chat_type;

use crate::command::test_support::Scene;

fn team_scene() -> Scene {
    let mut scene = Scene::new(&[("Kitten", 2), ("Mochi", 0), ("Latte", 0)]);
    scene.run("team add red");
    scene.run("team join red Kitten");
    scene.run("team join red Mochi");
    scene
}

#[test]
fn a_source_outside_any_team_fails() {
    let mut scene = Scene::new(&[("Kitten", 0)]);
    assert_eq!(
        scene.run("teammsg hello"),
        (vec!["commands.teammsg.failed.noteam".to_owned()], None)
    );
    // 来源换成没有队伍的实体也一样失败；`as` 是分叉，官方 `handleError(forked)` 不报错。
    // An entity source without a team fails too; `as` forks, so official
    // `handleError(forked)` reports nothing.
    let mut scene = Scene::new(&[("Kitten", 2)]);
    scene
        .region
        .entities
        .spawn(mc_bamboo_blocks::entity::Entity::cow(
            mc_bamboo_core::Vec3::new(9.5, -60.0, 9.5),
        ));
    scene.run("scoreboard objectives add r dummy");
    let (messages, _) =
        scene.run("execute store success score #s r as @e[type=cow] run teammsg hello");
    assert!(messages.is_empty(), "{messages:?}");
    assert!(scene.disguised_chats(0).is_empty());
    assert_eq!(scene.global.scoreboard().score_value("#s", "r"), Some(0));
}

#[test]
fn team_members_get_incoming_and_the_sender_outgoing() {
    let mut scene = team_scene();
    let (messages, result) = scene.run("teammsg hello team");
    assert!(messages.is_empty(), "{messages:?}");
    // 收件人是来源自己加上同队的 Mochi。
    // The recipients are the source plus Mochi on the same team.
    assert_eq!(result, Some(2));
    let sent = scene.disguised_chats(0);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, "hello team");
    assert_eq!(sent[0].1, chat_type::TEAM_MSG_COMMAND_OUTGOING);
    assert_eq!(sent[0].2, "Kitten");
    assert_eq!(sent[0].3.as_deref(), Some("chat.square_brackets(red)"));
    let received = scene.disguised_chats(1);
    assert_eq!(received.len(), 1, "{received:?}");
    assert_eq!(received[0].1, chat_type::TEAM_MSG_COMMAND_INCOMING);
    assert_eq!(received[0].2, "Kitten");
    assert!(scene.disguised_chats(2).is_empty());
}

#[test]
fn tm_redirects_to_teammsg_and_level_zero_may_use_it() {
    let mut scene = team_scene();
    let (messages, result) = scene.run_as(1, "tm hi");
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(result, Some(2));
    assert_eq!(
        scene.disguised_chats(1)[0].1,
        chat_type::TEAM_MSG_COMMAND_OUTGOING
    );
    assert_eq!(
        scene.disguised_chats(0)[0].1,
        chat_type::TEAM_MSG_COMMAND_INCOMING
    );
    assert_eq!(scene.disguised_chats(0)[0].2, "Mochi");
}

#[test]
fn the_team_target_name_suggests_teammsg() {
    let mut scene = team_scene();
    scene.run("teammsg hi");
    let id = <mc_bamboo_protocol::packet::play::DisguisedChat<'_> as
        mc_bamboo_protocol::packet::ClientboundPacket>::ID;
    let body = scene.packets(1, id).next().expect("chat packet").to_vec();
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("/teammsg"), "{text}");
    assert!(text.contains("chat.type.team.hover"), "{text}");
}
