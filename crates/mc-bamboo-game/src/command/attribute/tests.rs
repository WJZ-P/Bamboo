//! `/attribute` 的单元测试。
//!
//! Unit tests for `/attribute`.

use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::Vec3;
use mc_bamboo_data::registries::attribute;

use crate::command::test_support::Scene;

fn base(scene: &Scene, id: i32) -> f64 {
    scene.region.players[&scene.id(0)].attributes.base(id)
}

#[test]
fn get_reads_the_value_and_returns_it_scaled() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    let speed = f64::from(0.1_f32);
    assert_eq!(
        scene.run("attribute @s minecraft:movement_speed get"),
        (
            vec![format!(
                "commands.attribute.value.get.success(attribute.name.movement_speed, Kitten, {speed})"
            )],
            Some(0)
        )
    );
    assert_eq!(
        scene.run("attribute @s movement_speed get 1000").1,
        Some(100)
    );
    assert_eq!(
        scene.run("attribute @s max_health base get"),
        (
            vec![
                "commands.attribute.base_value.get.success(attribute.name.max_health, Kitten, 20.0)"
                    .to_owned()
            ],
            Some(20)
        )
    );
}

#[test]
fn base_set_and_reset_change_the_base_value() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    assert_eq!(
        scene.run("attribute @s max_health base set 30"),
        (
            vec![
                "commands.attribute.base_value.set.success(attribute.name.max_health, Kitten, 30.0)"
                    .to_owned()
            ],
            Some(1)
        )
    );
    assert_eq!(base(&scene, attribute::MAX_HEALTH), 30.0);
    assert_eq!(scene.run("attribute @s max_health get").1, Some(30));
    assert_eq!(
        scene.run("attribute @s max_health base reset"),
        (
            vec![
                "commands.attribute.base_value.reset.success(attribute.name.max_health, Kitten, 20.0)"
                    .to_owned()
            ],
            Some(1)
        )
    );
    assert_eq!(base(&scene, attribute::MAX_HEALTH), 20.0);
    // 最大生命降到 5，血量跟着夹下来（`onAttributeUpdated(MAX_HEALTH)`）。
    // Max health down to 5 clamps the health too (`onAttributeUpdated(MAX_HEALTH)`).
    scene.run("attribute @s max_health base set 5");
    assert_eq!(scene.region.players[&scene.id(0)].health.health, 5.0);
}

#[test]
fn modifiers_are_added_read_and_removed_once() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    assert_eq!(
        scene.run("attribute @s max_health modifier add bamboo:extra 10 add_value"),
        (
            vec!["commands.attribute.modifier.add.success(bamboo:extra, attribute.name.max_health, Kitten)"
                .to_owned()],
            Some(1)
        )
    );
    assert_eq!(scene.run("attribute @s max_health get").1, Some(30));
    assert_eq!(
        scene.run("attribute @s max_health modifier add bamboo:extra 3 add_value"),
        (
            vec!["commands.attribute.failed.modifier_already_present(bamboo:extra, attribute.name.max_health, Kitten)"
                .to_owned()],
            None
        )
    );
    assert_eq!(
        scene.run("attribute @s max_health modifier value get bamboo:extra 2"),
        (
            vec!["commands.attribute.modifier.value.get.success(bamboo:extra, attribute.name.max_health, Kitten, 10.0)"
                .to_owned()],
            Some(20)
        )
    );
    // 修饰符是永久的：重建临时修饰符以后还在，存档里也有。
    // The modifier is permanent: it survives a rebuild of transient modifiers and saves.
    let id = scene.id(0);
    crate::player_effects::refresh_limits(&mut scene.region, id);
    assert_eq!(scene.run("attribute @s max_health get").1, Some(30));
    // 不带命名空间的 ID 补成 `minecraft:`。
    // An id without a namespace becomes `minecraft:`.
    scene.run("attribute @s max_health modifier add half 0.5 add_multiplied_total");
    assert_eq!(scene.run("attribute @s max_health get").1, Some(45));
    assert_eq!(
        scene.run("attribute @s max_health modifier remove bamboo:extra"),
        (
            vec!["commands.attribute.modifier.remove.success(bamboo:extra, attribute.name.max_health, Kitten)"
                .to_owned()],
            Some(1)
        )
    );
    assert_eq!(
        scene.run("attribute @s max_health modifier remove bamboo:extra"),
        (
            vec!["commands.attribute.failed.no_modifier(attribute.name.max_health, Kitten, bamboo:extra)"
                .to_owned()],
            None
        )
    );
    assert_eq!(scene.run("attribute @s max_health get").1, Some(30));
    assert_eq!(
        scene
            .run("attribute @s max_health modifier remove minecraft:half")
            .1,
        Some(1)
    );
}

#[test]
fn non_living_targets_and_missing_attributes_fail() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    scene
        .region
        .entities
        .spawn(Entity::experience_orb(Vec3::new(7.5, -60.0, 7.5), 3));
    let cow = scene
        .region
        .entities
        .spawn(Entity::cow(Vec3::new(9.5, -60.0, 9.5)));
    assert_eq!(
        scene.run("attribute @e[type=experience_orb,limit=1] max_health get"),
        (
            vec!["commands.attribute.failed.entity(entity.minecraft.experience_orb)".to_owned()],
            None
        )
    );
    assert_eq!(
        scene.run("attribute @e[type=cow,limit=1] attack_damage get"),
        (
            vec!["commands.attribute.failed.no_attribute(entity.minecraft.cow, attribute.name.attack_damage)"
                .to_owned()],
            None
        )
    );
    // 生物的属性同样能改，重置回这种生物的缺省值。
    // A mob's attributes change the same way, and reset goes back to its type's default.
    scene.run("attribute @e[type=cow,limit=1] max_health base set 4");
    let mob_base = |scene: &Scene| {
        scene.region.entities.get(cow).and_then(|entity| {
            entity
                .kind
                .mob()
                .map(|mob| mob.attributes.base(attribute::MAX_HEALTH))
        })
    };
    assert_eq!(mob_base(&scene), Some(4.0));
    assert_eq!(
        scene.run("attribute @e[type=cow,limit=1] max_health base reset"),
        (
            vec!["commands.attribute.base_value.reset.success(attribute.name.max_health, entity.minecraft.cow, 10.0)"
                .to_owned()],
            Some(1)
        )
    );
    assert_eq!(mob_base(&scene), Some(10.0));
    let (messages, _) = scene.run("attribute @s minecraft:nope get");
    assert!(
        messages[0].starts_with("argument.resource.not_found"),
        "{messages:?}"
    );
}

#[test]
fn modifier_ids_are_suggested_from_the_target() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    scene.run("attribute @s max_health modifier add bamboo:extra 10 add_value");
    let id = scene.id(0);
    let snapshot = crate::datapack::suggestion_snapshot(&scene.global);
    crate::command::on_suggestion(
        &mut crate::command::CommandWorld::single(&mut scene.region),
        id,
        3,
        "/attribute @s minecraft:max_health modifier remove ",
        snapshot,
    );
    scene.region.links.flush();
    let frames = scene.players[0].1.take_frames();
    let text: String = frames
        .iter()
        .map(|(_, body)| String::from_utf8_lossy(body).into_owned())
        .collect();
    assert!(text.contains("bamboo:extra"), "{text}");
}

#[test]
fn attribute_needs_level_two() {
    let mut scene = Scene::new(&[("Mochi", 0)]);
    let (messages, result) = scene.run("attribute @s max_health get");
    assert_eq!(result, None);
    assert!(
        messages[0].starts_with("command.unknown.command"),
        "{messages:?}"
    );
}
