//! `/spectate` 的单元测试。
//!
//! Unit tests for `/spectate`.

use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::Vec3;
use mc_bamboo_protocol::packet::{
    ClientboundPacket,
    play::{PlayerPosition, SetCamera},
};

use crate::command::test_support::Scene;

fn camera_packets(scene: &Scene, index: usize) -> Vec<Vec<u8>> {
    scene
        .packets(index, SetCamera::ID)
        .map(<[u8]>::to_vec)
        .collect()
}

fn camera_body(entity_id: i32) -> Vec<u8> {
    let mut body = Vec::new();
    SetCamera { entity_id }.write_body(&mut body);
    body
}

#[test]
fn a_spectator_possesses_an_entity_and_comes_back() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    scene.run("gamemode spectator");
    let cow = scene
        .region
        .entities
        .spawn(Entity::cow(Vec3::new(20.5, -60.0, 4.5)));
    assert_eq!(
        scene.run("spectate @e[type=cow,limit=1]"),
        (
            vec!["commands.spectate.success.started(entity.minecraft.cow)".to_owned()],
            Some(1)
        )
    );
    // 先传到镜头那里（一次 `player_position`），再发 `set_camera`。
    // First a teleport to the camera (one `player_position`), then `set_camera`.
    assert_eq!(camera_packets(&scene, 0), [camera_body(cow)]);
    assert_eq!(scene.packets(0, PlayerPosition::ID).count(), 1);
    let id = scene.id(0);
    assert_eq!(scene.region.players[&id].camera, Some(cow));
    assert_eq!(
        scene.region.players[&id].position(),
        Vec3::new(20.5, -60.0, 4.5)
    );
    assert_eq!(
        scene.run("spectate"),
        (
            vec!["commands.spectate.success.stopped".to_owned()],
            Some(1)
        )
    );
    assert_eq!(camera_packets(&scene, 0), [camera_body(id.0)]);
    assert_eq!(scene.region.players[&id].camera, None);
}

#[test]
fn only_spectators_may_possess_and_never_themselves() {
    let mut scene = Scene::new(&[("Kitten", 2), ("Mochi", 0)]);
    assert_eq!(
        scene.run("spectate Mochi"),
        (
            vec!["commands.spectate.not_spectator(Kitten)".to_owned()],
            None
        )
    );
    scene.run("gamemode spectator");
    assert_eq!(
        scene.run("spectate Kitten"),
        (vec!["commands.spectate.self".to_owned()], None)
    );
    // 指定别的玩家：那名玩家要在旁观模式。
    // Naming another player: that player must be spectating.
    assert_eq!(
        scene.run("spectate Kitten Mochi"),
        (
            vec!["commands.spectate.not_spectator(Mochi)".to_owned()],
            None
        )
    );
    scene.run("gamemode spectator Mochi");
    assert_eq!(scene.run("spectate Kitten Mochi").1, Some(1));
    let mochi = scene.id(1);
    assert_eq!(scene.region.players[&mochi].camera, Some(scene.id(0).0));
    // 离开旁观模式时镜头回到自己。
    // Leaving spectator mode returns the camera.
    scene.run("gamemode creative Mochi");
    assert_eq!(scene.region.players[&mochi].camera, None);
}

#[test]
fn a_teleport_returns_the_camera() {
    let mut scene = Scene::new(&[("Kitten", 2), ("Mochi", 0)]);
    scene.run("gamemode spectator");
    scene.run("spectate Mochi");
    let id = scene.id(0);
    assert!(scene.region.players[&id].camera.is_some());
    scene.run("tp @s 0 -60 0");
    assert_eq!(scene.region.players[&id].camera, None);
}

#[test]
fn spectate_needs_level_two() {
    let mut scene = Scene::new(&[("Mochi", 0)]);
    let (messages, result) = scene.run("spectate");
    assert_eq!(result, None);
    assert!(
        messages[0].starts_with("command.unknown.command"),
        "{messages:?}"
    );
}
