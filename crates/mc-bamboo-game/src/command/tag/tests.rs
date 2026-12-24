//! `/tag` 的单元测试：反馈、返回值、权限、选择器 `tag=`、存档顺序。
//!
//! `/tag` unit tests: feedback, return values, permissions, the `tag=` selector and the
//! saved order.

use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::Vec3;

use crate::command::test_support::Scene;

fn tags(scene: &Scene, index: usize) -> Vec<String> {
    scene.region.players[&scene.id(index)].tags.clone()
}

#[test]
fn add_and_remove_report_single_targets_and_fail_without_change() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    assert_eq!(
        scene.run("tag @s add foo"),
        (
            vec!["commands.tag.add.success.single(foo, Kitten)".to_owned()],
            Some(1)
        )
    );
    assert_eq!(tags(&scene, 0), ["foo"]);
    // 已经有了：`addTag` 返回假，非零计数为 0，抛 `add.failed`。
    // Already present: `addTag` is false, no non-zero element, `add.failed` is thrown.
    assert_eq!(
        scene.run("tag @s add foo"),
        (vec!["commands.tag.add.failed".to_owned()], None)
    );
    assert_eq!(
        scene.run("tag @s remove foo"),
        (
            vec!["commands.tag.remove.success.single(foo, Kitten)".to_owned()],
            Some(1)
        )
    );
    assert!(tags(&scene, 0).is_empty());
    assert_eq!(
        scene.run("tag @s remove foo"),
        (vec!["commands.tag.remove.failed".to_owned()], None)
    );
}

#[test]
fn several_targets_count_only_the_changed_ones() {
    let mut scene = Scene::new(&[("Kitten", 2), ("Mochi", 0), ("Latte", 0)]);
    scene.run("tag Mochi add red");
    // Mochi 已经有了，只有两个变化；返回值是变化的个数。
    // Mochi already has it, so two changed; the return value counts the changes.
    assert_eq!(
        scene.run("tag @a add red"),
        (
            vec!["commands.tag.add.success.multiple(red, 2)".to_owned()],
            Some(2)
        )
    );
    // 只剩一个变化时按单个目标报，显示那一个。
    // With exactly one change the single message names that target.
    scene.run("tag Kitten remove red");
    assert_eq!(
        scene.run("tag @a add red"),
        (
            vec!["commands.tag.add.success.single(red, Kitten)".to_owned()],
            Some(1)
        )
    );
    assert_eq!(
        scene.run("tag @a remove red"),
        (
            vec!["commands.tag.remove.success.multiple(red, 3)".to_owned()],
            Some(3)
        )
    );
}

#[test]
fn list_joins_sorted_tags_and_returns_the_union_size() {
    let mut scene = Scene::new(&[("Kitten", 2), ("Mochi", 0)]);
    // 没有任何标签：非零计数为 0，走 multiple.empty（single.empty 在 26.3 里走不到）。
    // No tags at all: no non-zero element, so `multiple.empty` (26.3 never reaches
    // `single.empty`).
    assert_eq!(
        scene.run("tag @s list"),
        (
            vec!["commands.tag.list.multiple.empty(0)".to_owned()],
            Some(0)
        )
    );
    scene.run("tag @s add zeta");
    scene.run("tag @s add alpha");
    assert_eq!(
        scene.run("tag @s list"),
        (
            vec!["commands.tag.list.single.success(Kitten, 2, alpha, zeta)".to_owned()],
            Some(2)
        )
    );
    // Mochi 没有标签，不算非零元素，所以仍是 Kitten 的 single。
    // Mochi has no tags and is not a non-zero element, so it stays Kitten's single.
    assert_eq!(
        scene.run("tag @a list"),
        (
            vec!["commands.tag.list.single.success(Kitten, 2, alpha, zeta)".to_owned()],
            Some(2)
        )
    );
    scene.run("tag Mochi add alpha");
    scene.run("tag Mochi add beta");
    assert_eq!(
        scene.run("tag @a list"),
        (
            vec!["commands.tag.list.multiple.success(2, 3, alpha, beta, zeta)".to_owned()],
            Some(3)
        )
    );
}

#[test]
fn players_below_level_two_cannot_use_tag() {
    let mut scene = Scene::new(&[("Mochi", 0)]);
    let (messages, result) = scene.run("tag Mochi add foo");
    assert_eq!(result, None);
    assert!(
        messages
            .first()
            .is_some_and(|line| line.starts_with("command.unknown.command")),
        "{messages:?}"
    );
    assert!(tags(&scene, 0).is_empty());
}

#[test]
fn tagged_entities_are_selected_and_saved() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    let cow = scene
        .region
        .entities
        .spawn(Entity::cow(Vec3::new(9.5, -60.0, 9.5)));
    let orb = scene
        .region
        .entities
        .spawn(Entity::experience_orb(Vec3::new(7.5, -60.0, 7.5), 3));
    assert_eq!(
        scene.run("tag @e[type=!player] add marked"),
        (
            vec!["commands.tag.add.success.multiple(marked, 2)".to_owned()],
            Some(2)
        )
    );
    // 选择器 `tag=` 现在对玩家、生物和别的实体都生效。
    // The `tag=` selector now works for players, mobs and other entities.
    scene.run("tag @s add me");
    assert_eq!(
        scene.run("tag @e[tag=marked] list"),
        (
            vec!["commands.tag.list.multiple.success(2, 1, marked)".to_owned()],
            Some(1)
        )
    );
    assert_eq!(
        scene.run("tag @e[tag=me] list"),
        (
            vec!["commands.tag.list.single.success(Kitten, 1, me)".to_owned()],
            Some(1)
        )
    );
    for uid in [cow, orb] {
        let row = scene
            .region
            .entities
            .row_of(uid)
            .and_then(|row| scene.region.entities.row_at(row))
            .expect("entity row");
        let saved = mc_bamboo_blocks::archive::write_entity(row).expect("entity saves");
        assert_eq!(
            mc_bamboo_blocks::archive::field(&saved, "Tags"),
            Some(&mc_bamboo_nbt::Tag::List(vec![mc_bamboo_nbt::Tag::String(
                "marked".to_owned()
            )])),
            "entity {uid}"
        );
        let read = mc_bamboo_blocks::archive::read_entity(&saved, uid)
            .expect("entity reads")
            .expect("known entity");
        assert_eq!(read.tags(), ["marked"]);
    }
}

#[test]
fn an_empty_tag_option_matches_entities_without_tags() {
    // 官方 `EntitySelectorOptions` 的 `tag`：`tag=` 在标签集合为空时成立，`tag=!` 反过来。
    // Official `EntitySelectorOptions` `tag`: `tag=` holds when the tag set is empty,
    // `tag=!` the reverse.
    let mut scene = Scene::new(&[("Kitten", 2)]);
    let matches = |scene: &mut Scene, selector: &str| {
        let (messages, _) = scene.run(&format!("tag {selector} list"));
        messages != ["argument.entity.notfound.entity"]
    };
    assert!(matches(&mut scene, "@s[tag=]"));
    assert!(!matches(&mut scene, "@s[tag=!]"));
    scene.run("tag @s add vip");
    assert!(!matches(&mut scene, "@s[tag=]"));
    assert!(matches(&mut scene, "@s[tag=!]"));
}

#[test]
fn tags_keep_the_official_hash_set_order_through_a_save() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    // `"b".hashCode() = 98`、`"a".hashCode() = 97`，16 个桶时 `a` 在 1 号、`b` 在 2 号。
    // `"b".hashCode() = 98`, `"a".hashCode() = 97`: with 16 buckets `a` is in bucket 1
    // and `b` in bucket 2.
    scene.run("tag @s add b");
    scene.run("tag @s add a");
    assert_eq!(tags(&scene, 0), ["a", "b"]);
    let player = &scene.region.players[&scene.id(0)];
    let data = crate::player_save::runtime_player_data(player);
    assert_eq!(data.tags, ["a", "b"]);
    let mut restored = crate::player::Player::new(
        player.id,
        player.uuid,
        player.name.clone(),
        mc_bamboo_protocol::packet::play::GameMode::Creative,
        mc_bamboo_protocol::packet::play::ClientInformation::default(),
        Vec3::default(),
    );
    crate::player_save::restore_inventory(&mut restored, &data);
    assert_eq!(restored.tags, ["a", "b"]);
    let encoded = data.encode();
    let decoded =
        mc_bamboo_storage::player_data::PlayerData::decode(&encoded).expect("player data decodes");
    assert_eq!(decoded.tags, ["a", "b"]);
}

#[test]
fn deleting_tags_keeps_the_expanded_buckets_until_reload() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    let cow = scene
        .region
        .entities
        .spawn(Entity::cow(Vec3::new(9.5, -60.0, 9.5)));
    for c in 'a'..='m' {
        scene.run(&format!("tag @e add {c}"));
    }
    for c in 'b'..='m' {
        scene.run(&format!("tag @e remove {c}"));
    }
    scene.run("data merge entity @e[type=cow,limit=1] {Silent:1b}");
    scene.run("tag @e add p");
    // a、p 在 32 桶时为 1、16，重新读档建 16 桶时为 1、0。
    // a and p use buckets 1 and 16 at size 32, but 1 and 0 in a fresh table.
    assert_eq!(tags(&scene, 0), ["a", "p"]);
    let store = &scene.region.entities;
    let row = store.row_at(store.row_of(cow).unwrap()).unwrap();
    assert_eq!(row.tags(), ["a", "p"]);
    let saved = mc_bamboo_blocks::archive::write_entity(row).unwrap();
    let restored = mc_bamboo_blocks::archive::read_entity(&saved, cow)
        .unwrap()
        .unwrap();
    assert_eq!(restored.tags(), ["p", "a"]);
}

#[test]
fn colliding_tags_move_the_root_and_keep_their_order_after_removal() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    let cow = scene
        .region
        .entities
        .spawn(Entity::cow(Vec3::new(9.5, -60.0, 9.5)));
    let keys: Vec<String> = (0..16)
        .map(|i| {
            (0..4)
                .rev()
                .map(|bit| if i & (1 << bit) == 0 { "Aa" } else { "BB" })
                .collect()
        })
        .collect();
    for key in &keys {
        scene.run(&format!("tag @e add {key}"));
    }
    assert_eq!(tags(&scene, 0)[0], keys[3]);
    scene.run(&format!("tag @e remove {}", keys[3]));
    let store = &scene.region.entities;
    let row = store.row_at(store.row_of(cow).unwrap()).unwrap();
    assert_eq!(row.tags(), tags(&scene, 0));
    assert_eq!(row.tags()[0], keys[4]);
    assert_eq!(row.tags().len(), 15);
    let saved = mc_bamboo_blocks::archive::write_entity(row).unwrap();
    let restored = mc_bamboo_blocks::archive::read_entity(&saved, cow)
        .unwrap()
        .unwrap();
    let data = crate::player_save::runtime_player_data(&scene.region.players[&scene.id(0)]);
    let player = mc_bamboo_storage::player_data::PlayerData::decode(&data.encode()).unwrap();
    assert_eq!(restored.tags(), player.tags);
}

#[test]
fn an_entity_holds_at_most_1024_tags() {
    let mut capacity = Default::default();
    let mut tags: Vec<String> = Vec::new();
    for index in 0..1024 {
        let name = format!("t{index}");
        assert!(super::would_add(&tags, &name));
        super::insert(&mut tags, &mut capacity, &name);
    }
    assert!(!super::would_add(&tags, "one_more"));
    let mut scene = Scene::new(&[("Kitten", 2)]);
    scene
        .region
        .players
        .get_mut(&scene.id(0))
        .expect("player")
        .tags = tags;
    assert_eq!(
        scene.run("tag @s add one_more"),
        (vec!["commands.tag.add.failed".to_owned()], None)
    );
}

#[test]
fn remove_suggests_the_targets_tags() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    scene.run("tag @s add apple");
    scene.run("tag @s add banana");
    let id = scene.id(0);
    let snapshot = crate::datapack::suggestion_snapshot(&scene.global);
    crate::command::on_suggestion(
        &mut crate::command::CommandWorld::single(&mut scene.region),
        id,
        7,
        "/tag @s remove b",
        snapshot,
    );
    scene.region.links.flush();
    let frames = scene.players[0].1.take_frames();
    let suggestions = frames
        .iter()
        .find(|(packet, _)| {
            *packet
                == <mc_bamboo_protocol::packet::play::CommandSuggestions<'_> as
                    mc_bamboo_protocol::packet::ClientboundPacket>::ID
        })
        .expect("suggestion packet");
    let body = String::from_utf8_lossy(&suggestions.1);
    assert!(body.contains("banana"), "{body}");
    assert!(!body.contains("apple"), "{body}");
}
