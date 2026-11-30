//! `/rotate` 的单元测试。
//!
//! Unit tests for `/rotate`.

use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::Vec3;
use mc_bamboo_protocol::packet::{
    ClientboundPacket,
    play::{LookAnchor, PlayerLookAt, PlayerRotation},
};

use crate::command::test_support::Scene;

fn rotation_packets(scene: &Scene) -> Vec<PlayerRotation> {
    scene
        .packets(0, PlayerRotation::ID)
        .map(|body| {
            let float =
                |at: usize| f32::from_be_bytes(body[at..at + 4].try_into().expect("4 bytes"));
            PlayerRotation {
                yaw: float(0),
                relative_yaw: body[4] != 0,
                pitch: float(5),
                relative_pitch: body[9] != 0,
            }
        })
        .collect()
}

fn face(scene: &mut Scene, yaw: f32, pitch: f32) {
    let id = scene.id(0);
    let player = scene.region.players.get_mut(&id).expect("player");
    player.yaw = yaw;
    player.pitch = pitch;
}

fn rotation(scene: &Scene) -> (f32, f32, f32) {
    let player = &scene.region.players[&scene.id(0)];
    (player.yaw, player.pitch, player.head_yaw)
}

#[test]
fn absolute_rotation_turns_the_player_and_sends_player_rotation() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    assert_eq!(
        scene.run("rotate @s 90 45"),
        (vec!["commands.rotate.success(Kitten)".to_owned()], Some(1))
    );
    assert_eq!(rotation(&scene), (90.0, 45.0, 90.0));
    assert_eq!(
        rotation_packets(&scene),
        [PlayerRotation {
            yaw: 90.0,
            relative_yaw: false,
            pitch: 45.0,
            relative_pitch: false,
        }]
    );
}

#[test]
fn relative_rotation_sends_the_difference_and_clamps_the_pitch() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    face(&mut scene, 10.0, 5.0);
    scene.run("rotate @s ~20 ~-100");
    // 解开的角是 30 / -95，减去自己的 10 / 5 得 20 / -100；俯仰加回去后夹到 -90。
    // Resolved 30 / -95, minus the own 10 / 5 gives 20 / -100; pitch is clamped to -90.
    assert_eq!(rotation(&scene), (30.0, -90.0, 30.0));
    assert_eq!(
        rotation_packets(&scene),
        [PlayerRotation {
            yaw: 20.0,
            relative_yaw: true,
            pitch: -100.0,
            relative_pitch: true,
        }]
    );
}

#[test]
fn relative_angles_resolve_against_the_source_not_the_target() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    face(&mut scene, 10.0, 0.0);
    // 来源的朝向被 `rotated` 换成 100，`~10` 解成 110，目标自己是 10，发 +100。
    // `rotated` makes the source face 100, `~10` resolves to 110 and the target is at 10,
    // so +100 is sent.
    scene.run("execute rotated 100 0 run rotate @s ~10 ~");
    assert_eq!(rotation(&scene).0, 110.0);
    assert_eq!(rotation_packets(&scene)[0].yaw, 100.0);
}

#[test]
fn facing_a_location_uses_look_at_and_sends_player_look_at() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    let feet = scene.region.players[&scene.id(0)].position();
    let (messages, result) = scene.run(&format!("rotate @s facing {} {} {}", 18.5, feet.y, 8.5));
    assert_eq!(messages, ["commands.rotate.success(Kitten)"]);
    assert_eq!(result, Some(1));
    // 看向 +x：`atan2(0, 10)` 是 0，偏航 0 − 90 = −90，俯仰 0。
    // Looking along +x: `atan2(0, 10)` is 0, so yaw is 0 − 90 = −90 and pitch is 0.
    assert_eq!(rotation(&scene), (-90.0, 0.0, -90.0));
    let looks: Vec<&[u8]> = scene.packets(0, PlayerLookAt::ID).collect();
    assert_eq!(looks.len(), 1);
    let expected = PlayerLookAt {
        from: LookAnchor::Feet,
        x: 18.5,
        y: feet.y,
        z: 8.5,
        entity: None,
    };
    let mut body = Vec::new();
    expected.write_body(&mut body);
    assert_eq!(looks[0], body.as_slice());
}

#[test]
fn facing_an_entity_turns_a_mob_and_names_the_entity_for_a_player() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    let feet = scene.region.players[&scene.id(0)].position();
    let cow = scene
        .region
        .entities
        .spawn(Entity::cow(Vec3::new(8.5, feet.y, 18.5)));
    scene.run("rotate @s facing entity @e[type=cow,limit=1] eyes");
    let (yaw, pitch, _) = rotation(&scene);
    // 官方 `Mth.atan2` 是查表近似，正对 +z 时差 2⁻¹⁷ 度。
    // Official `Mth.atan2` is a table approximation; facing +z it is 2⁻¹⁷ degrees off.
    assert_eq!(yaw, -7.629_394_5e-6);
    // 从脚底看牛的眼睛，向上看，俯仰为负。
    // From the feet up to the cow's eyes the pitch is negative.
    assert!(pitch < 0.0, "{pitch}");
    let looks: Vec<&[u8]> = scene.packets(0, PlayerLookAt::ID).collect();
    assert_eq!(looks.len(), 1);
    // 看实体时包尾是 `true`、牛的实体 ID 和 `eyes`。
    // At an entity the packet ends with `true`, the cow's id and `eyes`.
    let mut tail = vec![1];
    mc_bamboo_protocol::codec::write_varint(&mut tail, cow);
    tail.push(LookAnchor::Eyes as u8);
    assert!(looks[0].ends_with(&tail), "{:?}", looks[0]);
    // 牛自己转：生物还把头和身体转过去。
    // The cow turns itself: a mob turns its head and body too.
    scene.run("rotate @e[type=cow,limit=1] 45 10");
    let row = scene
        .region
        .entities
        .row_of(cow)
        .and_then(|row| scene.region.entities.row_at(row))
        .expect("cow row");
    assert_eq!(row.public.yaw, 45.0);
    let entity = scene.region.entities.get(cow).expect("cow");
    let mob = entity.kind.mob().expect("mob");
    assert_eq!((mob.x_rot, mob.y_head_rot), (10.0, 45.0));
    scene.run("rotate @e[type=cow,limit=1] facing 8.5 -60 0");
    let entity = scene.region.entities.get(cow).expect("cow");
    let mob = entity.kind.mob().expect("mob");
    assert_eq!(mob.y_body_rot, mob.y_head_rot);
}

#[test]
fn rotate_needs_level_two_and_one_existing_target() {
    let mut scene = Scene::new(&[("Mochi", 0)]);
    let (messages, result) = scene.run("rotate @s 0 0");
    assert_eq!(result, None);
    assert!(
        messages[0].starts_with("command.unknown.command"),
        "{messages:?}"
    );
    let mut scene = Scene::new(&[("Kitten", 2)]);
    assert_eq!(
        scene.run("rotate @e[type=pig,limit=1] 0 0"),
        (vec!["argument.entity.notfound.entity".to_owned()], None)
    );
}
