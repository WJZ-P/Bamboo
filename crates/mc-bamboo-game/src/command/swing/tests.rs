//! `/swing` 的单元测试。
//!
//! Unit tests for `/swing`.

use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::Vec3;
use mc_bamboo_protocol::{
    codec::Reader,
    packet::{ClientboundPacket, play::SwingAnimation},
};

use crate::command::test_support::Scene;

/// 第一名玩家收到的 `swing_animation`：（实体, 手, 动画, 时长）。
///
/// The `swing_animation` packets the first player received: (entity, hand, animation,
/// duration).
fn swings(scene: &Scene) -> Vec<[i32; 4]> {
    scene
        .packets(0, SwingAnimation::ID)
        .map(|body| {
            let mut reader = Reader::new(body);
            [(); 4].map(|()| reader.varint().expect("varint"))
        })
        .collect()
}

#[test]
fn a_bare_swing_waves_the_source_main_hand_with_the_default_animation() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    assert_eq!(
        scene.run("swing"),
        (
            vec!["commands.swing.success.single(Kitten)".to_owned()],
            Some(1)
        )
    );
    // `SwingAnimation.DEFAULT`：主手（0）、`whack`（1）、6 刻；玩家自己也收到。
    // `SwingAnimation.DEFAULT`: main hand (0), `whack` (1), 6 ticks; the player gets it too.
    assert_eq!(swings(&scene), [[1, 0, 1, 6]]);
}

#[test]
fn the_hand_animation_and_duration_follow_the_arguments() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    scene.run("swing @s offhand stab 10");
    assert_eq!(swings(&scene), [[1, 1, 2, 10]]);
    scene.run("swing @s mainhand none");
    assert_eq!(swings(&scene), [[1, 0, 0, 6]]);
    scene.run("swing @s offhand");
    assert_eq!(swings(&scene), [[1, 1, 1, 6]]);
    // 时长最少 1 刻，`swing_animation` 认不出的名字是解析错误。
    // The duration is at least one tick; an unknown animation is a parse error.
    let (messages, result) = scene.run("swing @s mainhand whack 0");
    assert_eq!(result, None);
    assert!(
        messages[0].starts_with("argument.time.tick_count_too_low"),
        "{messages:?}"
    );
    let (messages, _) = scene.run("swing @s mainhand poke");
    assert!(
        messages[0].starts_with("argument.swing_animation.invalid(poke)"),
        "{messages:?}"
    );
}

#[test]
fn only_living_targets_swing_and_are_counted() {
    let mut scene = Scene::new(&[("Kitten", 2), ("Mochi", 0)]);
    scene
        .region
        .entities
        .spawn(Entity::experience_orb(Vec3::new(7.5, -60.0, 7.5), 3));
    assert_eq!(
        scene.run("swing @e[type=experience_orb]"),
        (vec!["commands.swing.failed.notliving".to_owned()], None)
    );
    scene
        .region
        .entities
        .spawn(Entity::cow(Vec3::new(9.5, -60.0, 9.5)));
    assert_eq!(
        scene.run("swing @e[type=!player]"),
        (
            vec!["commands.swing.success.single(entity.minecraft.cow)".to_owned()],
            Some(1)
        )
    );
    assert_eq!(
        scene.run("swing @e"),
        (
            vec!["commands.swing.success.multiple(3)".to_owned()],
            Some(3)
        )
    );
}

#[test]
fn swing_needs_level_two() {
    let mut scene = Scene::new(&[("Mochi", 0)]);
    let (messages, result) = scene.run("swing");
    assert_eq!(result, None);
    assert!(
        messages[0].starts_with("command.unknown.command"),
        "{messages:?}"
    );
}
