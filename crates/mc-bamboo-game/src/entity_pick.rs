//! 中键选取实体和 F3+I 查询：官方 `ServerGamePacketListenerImpl.handlePickItemFromEntity`、
//! `handleBlockEntityTagQuery` 和 `handleEntityTagQuery`。
//!
//! Middle-clicking an entity and the F3+I queries: vanilla
//! `ServerGamePacketListenerImpl.handlePickItemFromEntity`, `handleBlockEntityTagQuery` and
//! `handleEntityTagQuery`.

use mc_bamboo_blocks::entity::{EntityPublic, KindPublic, mob::MobType};
use mc_bamboo_command::permission;
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::registries::{attribute, entity_type};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{GameMode, TagQuery},
};

use crate::{
    command::{
        data_source::{self, Kind, Source},
        select::Target,
    },
    inbound::PlayerId,
    inventory,
    region::Region,
};

/// `isWithinEntityInteractionRange(entity, 3.0)` 的缓冲。
///
/// The buffer of `isWithinEntityInteractionRange(entity, 3.0)`.
const PICK_BUFFER: f64 = 3.0;

/// `handlePickItemFromEntity`：实体在、没被移除、在交互距离（加 3 格缓冲）内，`getPickResult`
/// 不空就 `tryPickItem`（物品栏里有就选中，创造模式没有就加一份）。
/// 带数据的选取按权限显示玩家档案。A privileged pick with data shows the target player's profile.
pub(crate) fn on_pick_item_from_entity(
    region: &mut Region,
    id: PlayerId,
    entity_id: i32,
    include_data: bool,
) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let eye = player.position();
    let eye = mc_bamboo_core::Vec3::new(eye.x, eye.y + player.eye_height(), eye.z);
    let range = player.attributes.value(attribute::ENTITY_INTERACTION_RANGE) + PICK_BUFFER;
    if let Some(target) = region.players.get(&PlayerId(entity_id)) {
        if include_data
            && player.game_mode == GameMode::Creative
            && player.permission_level >= permission::GAMEMASTERS
            && crate::player_move::movement_box(target).distance_to_sqr(eye) < range * range
        {
            let message = profile_message(target, &region.global.scoreboard);
            crate::command::feedback::success(region, id, message, false);
        }
        return;
    }
    let Some(public) = region.entities.public_at(entity_id).filter(|e| !e.removed) else {
        return;
    };
    if public.bounding_box().distance_to_sqr(eye) >= range * range {
        return;
    }
    let stack = pick_result(public);
    if stack.is_empty() {
        return;
    }
    inventory::pick(region, id, &stack);
}

fn profile_message(
    target: &crate::player::Player,
    board: &crate::scoreboard::Scoreboard,
) -> mc_bamboo_protocol::text::Component {
    let profile = Tag::Compound(crate::block_items::resolved_profile_fields(
        target.uuid,
        &target.name,
        &target.profile_properties,
    ));
    let name =
        crate::player_death::player_display_name(board, &target.name, *target.uuid.as_bytes());
    profile_report("commands.fetchprofile.entity.success", name.into(), profile)
}

/// 官方 `FetchProfileCommand.reportResolvedProfile`：档案的 SNBT 和玩家头像文本，加上复制、
/// 给头颅、召唤人偶、复制文本四个按钮。`profile` 是 `ResolvableProfile.CODEC` 编出来的标签。
///
/// Vanilla `FetchProfileCommand.reportResolvedProfile`: the profile SNBT and the player sprite
/// text, with copy, give-head, summon-mannequin and copy-text buttons. `profile` is the tag
/// `ResolvableProfile.CODEC` encodes.
pub(crate) fn profile_report(
    key: &str,
    subject: mc_bamboo_protocol::text::TranslateArg,
    profile: Tag,
) -> mc_bamboo_protocol::text::Component {
    use mc_bamboo_protocol::text::{Color, Component};
    let snbt = profile.to_snbt();
    let sprite = Tag::Compound(vec![("player".into(), profile)]);
    let sprite_text = sprite.to_snbt();
    let button = |label: Component, action: &str, value: String| {
        let field = if action == "run_command" {
            "command"
        } else {
            "value"
        };
        let click = Tag::Compound(vec![
            ("action".into(), Tag::String(action.into())),
            (field.into(), Tag::String(value)),
        ]);
        Component::translate(
            "chat.square_brackets",
            [label
                .with_entry("click_event", click)
                .color(Color::Green)
                .into()],
        )
    };
    let actions = [
        button(
            Component::translate("commands.fetchprofile.copy_component", []),
            "copy_to_clipboard",
            snbt.clone(),
        ),
        button(
            Component::translate("commands.fetchprofile.give_item", []),
            "run_command",
            format!("give @s minecraft:player_head[profile={snbt}]"),
        ),
        button(
            Component::translate("commands.fetchprofile.summon_mannequin", []),
            "run_command",
            format!("summon minecraft:mannequin ~ ~ ~ {{profile:{snbt}}}"),
        ),
        button(
            Component::translate(
                "commands.fetchprofile.copy_text",
                [Component::trusted(sprite).color(Color::White).into()],
            ),
            "copy_to_clipboard",
            sprite_text,
        ),
    ];
    let mut buttons = Vec::with_capacity(7);
    for action in actions {
        if !buttons.is_empty() {
            buttons.push(Component::text(" "));
        }
        buttons.push(action);
    }
    Component::translate(
        key.to_owned(),
        [subject, Component::text("").with_children(buttons).into()],
    )
}

/// 官方各实体的 `getPickResult`：生物是刷怪蛋（`SpawnEggItem.byId`，没有蛋的是空），盔甲架、
/// 船、矿车、拴绳结、画、末影水晶是各自的物品，物品展示框是框里的东西（空框是框本身，
/// 带上框的自定义名字），别的实体（玩家、投射物、掉落物……）是空。
///
/// Vanilla `getPickResult` per entity: a mob gives its spawn egg (`SpawnEggItem.byId`,
/// empty without one); armour stands, boats, minecarts, leash knots, paintings and end
/// crystals their own items; an item frame its content (an empty frame itself, carrying
/// the frame's custom name); anything else (players, projectiles, dropped items, …) is
/// empty.
pub(crate) fn pick_result(public: &EntityPublic) -> ItemStack {
    let item = |name: &str| {
        mc_bamboo_loot::item_id(name).map_or_else(ItemStack::empty, |id| ItemStack::new(id, 1))
    };
    let type_name = entity_type::NAMES
        .get(public.kind.entity_type() as usize)
        .copied()
        .unwrap_or("");
    match &public.kind {
        KindPublic::Mob(mob) if mob.mob_type == MobType::ArmorStand => {
            item("minecraft:armor_stand")
        }
        KindPublic::Mob(_) => item(&format!("{type_name}_spawn_egg")),
        KindPublic::ItemFrame(frame) => {
            if !frame.item.is_empty() {
                return frame.item.clone();
            }
            let mut stack = item(type_name);
            if let Some(name) = &frame.custom_name {
                set_custom_name(&mut stack, name);
            }
            stack
        }
        // 刷怪笼矿车拿到的是普通矿车（`MinecartSpawner.getPickResult`）。
        // A spawner minecart picks a plain minecart (`MinecartSpawner.getPickResult`).
        KindPublic::Minecart(_) if type_name == "minecraft:spawner_minecart" => {
            item("minecraft:minecart")
        }
        KindPublic::Boat(_) | KindPublic::Minecart(_) => item(type_name),
        KindPublic::LeashKnot { .. } => item("minecraft:lead"),
        KindPublic::Painting(_) => item("minecraft:painting"),
        KindPublic::EndCrystal(_) => item("minecraft:end_crystal"),
        _ => ItemStack::empty(),
    }
}

fn set_custom_name(stack: &mut ItemStack, name: &Tag) {
    use mc_bamboo_data::registries::data_component_type as kinds;
    use mc_bamboo_protocol::components::{ComponentValue, PatchEntry};
    let mut patch = stack.patch();
    patch.put(
        kinds::CUSTOM_NAME,
        PatchEntry::Set(ComponentValue::CustomName(
            mc_bamboo_protocol::text::Component::trusted(name.clone()),
        )),
    );
    let (added, removed) = patch.to_opaque();
    stack.added = added;
    stack.removed = removed;
}

/// `handleBlockEntityTagQuery`：游戏管理员（等级 2）以上才回包；这一格的方块实体按
/// `saveWithoutMetadata`（不带 `id` 和坐标），没有方块实体时回空。
///
/// `handleBlockEntityTagQuery`: only game masters (level 2) and up get a reply; the block
/// entity here as `saveWithoutMetadata` (no `id` or coordinates), or nothing without one.
pub(crate) fn on_block_entity_tag_query(
    region: &mut Region,
    id: PlayerId,
    transaction_id: i32,
    pos: BlockPos,
) {
    if !is_game_master(region, id) {
        return;
    }
    let tag = crate::region::block_entity_cell::read(region, pos)
        .ok()
        .map(|tag| match tag {
            Tag::Compound(mut entries) => {
                entries.retain(|(key, _)| {
                    !crate::region::block_entity_cell::METADATA.contains(&key.as_str())
                });
                Tag::Compound(entries)
            }
            other => other,
        });
    region.links.send(
        id,
        &TagQuery {
            transaction_id,
            tag: tag.as_ref(),
        },
    );
}

/// `handleEntityTagQuery`：游戏管理员以上，实体（含玩家）在这个世界里时回它的
/// `saveWithoutId`；实体不在时官方不回包。
///
/// `handleEntityTagQuery`: game masters and up; when the entity (players included) is in
/// this level the reply is its `saveWithoutId`; vanilla sends nothing when it is missing.
pub(crate) fn on_entity_tag_query(
    region: &mut Region,
    id: PlayerId,
    transaction_id: i32,
    entity_id: i32,
) {
    if !is_game_master(region, id) {
        return;
    }
    let target = if region.entities.public_at(entity_id).is_some() {
        Target::World(entity_id)
    } else if region.players.contains_key(&PlayerId(entity_id)) {
        // 玩家的网络实体 ID 就是 `PlayerId`。
        // A player's network entity id is its `PlayerId`.
        Target::Player(PlayerId(entity_id))
    } else {
        return;
    };
    let source = Source {
        kind: Kind::Entity,
        block: None,
        entity: Some(target),
        storage: None,
    };
    let Ok(mut tag) = data_source::read_view(&region.global, region, &source) else {
        return;
    };
    // 存档树的根有 id，玩家的命令谓词视图另加 SelectedItem；查询只发 saveWithoutId 的字段。
    // The archive root has an id and the player predicate adds SelectedItem; neither belongs in this reply.
    if let Tag::Compound(entries) = &mut tag {
        entries.retain(|(key, _)| {
            key != "id" && !(matches!(target, Target::Player(_)) && key == "SelectedItem")
        });
    }
    region.links.send(
        id,
        &TagQuery {
            transaction_id,
            tag: Some(&tag),
        },
    );
}

/// `permissions().hasPermission(COMMANDS_GAMEMASTER)`。
fn is_game_master(region: &Region, id: PlayerId) -> bool {
    region
        .players
        .get(&id)
        .is_some_and(|player| player.permission_level >= permission::GAMEMASTERS)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{items, packets::play::clientbound};
    use mc_bamboo_protocol::packet::play::GameMode;

    use crate::{command::test_support::Scene, inbound::PlayerId};

    fn cow(scene: &mut Scene, x: f64) -> i32 {
        let y = mc_bamboo_world::flat::surface_y() + 1;
        scene.run(&format!("summon cow {x} {y} 8.5"));
        scene
            .region
            .entities
            .iter_public()
            .find(|public| {
                public.kind.entity_type() == mc_bamboo_data::registries::entity_type::COW
                    && (public.position.x - x).abs() < 1e-6
            })
            .map(|public| public.uid)
            .expect("刚召唤的牛")
    }

    #[test]
    fn creative_pick_gives_the_spawn_egg_within_range_only() {
        let mut scene = Scene::new(&[("Kitten", 2)]);
        let near = cow(&mut scene, 10.5);
        let far = cow(&mut scene, 40.5);
        let id = scene.id(0);
        super::on_pick_item_from_entity(&mut scene.region, id, far, false);
        assert!(
            scene.region.players[&id]
                .inventory
                .slots
                .iter()
                .all(|stack| stack.item != items::COW_SPAWN_EGG),
            "太远不选"
        );
        super::on_pick_item_from_entity(&mut scene.region, id, near, false);
        let player = &scene.region.players[&id];
        assert_eq!(
            player.inventory.held(mc_bamboo_core::Hand::Main).item,
            items::COW_SPAWN_EGG
        );
        // 生存模式身上没有蛋时什么也不给。
        // Survival without an egg gets nothing.
        let mut scene = Scene::new(&[("Kitten", 2)]);
        let near = cow(&mut scene, 10.5);
        scene.region.players.get_mut(&id).unwrap().game_mode = GameMode::Survival;
        super::on_pick_item_from_entity(&mut scene.region, id, near, false);
        assert!(
            scene.region.players[&id]
                .inventory
                .slots
                .iter()
                .all(|stack| stack.is_empty())
        );
    }

    #[test]
    fn picking_a_player_requires_data_creative_permission_and_range() {
        let mut scene = Scene::new(&[("Kitten", 2), ("Guest", 0)]);
        let id = scene.id(0);
        let target = scene.id(1);
        scene
            .region
            .players
            .get_mut(&target)
            .unwrap()
            .profile_properties
            .push(mc_bamboo_core::profile::Property {
                name: "textures".into(),
                value: "skinvalue".into(),
                signature: Some("skinsignature".into()),
            });
        for (data, level, mode, x, expected) in [
            (true, 2, GameMode::Creative, 9.0, true),
            (false, 2, GameMode::Creative, 9.0, false),
            (true, 1, GameMode::Creative, 9.0, false),
            (true, 2, GameMode::Survival, 9.0, false),
            (true, 2, GameMode::Creative, 50.0, false),
        ] {
            let player = scene.region.players.get_mut(&id).unwrap();
            player.permission_level = level;
            player.game_mode = mode;
            let mut position = player.position();
            position.x = x;
            scene
                .region
                .players
                .get_mut(&target)
                .unwrap()
                .set_position(&mut scene.region.player_grid, position);
            scene.players[0].1.take_frames();
            super::on_pick_item_from_entity(&mut scene.region, id, target.0, data);
            scene.region.links.flush();
            let messages: Vec<_> = scene.players[0]
                .1
                .take_frames()
                .into_iter()
                .filter(|(packet, _)| *packet == clientbound::SYSTEM_CHAT)
                .collect();
            assert_eq!(messages.len(), usize::from(expected));
            if let Some((_, body)) = messages.first() {
                let text = String::from_utf8_lossy(body);
                assert!(
                    text.contains("skinsignature")
                        && text.contains("skinvalue")
                        && text.contains("Guest")
                );
            }
        }
    }

    #[test]
    fn tag_queries_need_game_master_permission() {
        let mut scene = Scene::new(&[("Kitten", 2), ("Guest", 0)]);
        let y = mc_bamboo_world::flat::surface_y() + 1;
        scene.run(&format!("setblock 3 {y} 3 chest"));
        let uid = cow(&mut scene, 10.5);
        for (index, expected) in [(0, 2), (1, 0)] {
            let id = scene.id(index);
            super::on_block_entity_tag_query(&mut scene.region, id, 7, BlockPos::new(3, y, 3));
            super::on_entity_tag_query(&mut scene.region, id, 8, uid);
            super::on_entity_tag_query(&mut scene.region, id, 9, PlayerId(1).0);
            // 不存在的实体官方不回包。
            // Vanilla sends nothing for a missing entity.
            super::on_entity_tag_query(&mut scene.region, id, 10, 999_999);
            scene.region.links.flush();
            let replies: Vec<Vec<u8>> = scene.players[index]
                .1
                .take_frames()
                .into_iter()
                .filter(|(packet, _)| *packet == clientbound::TAG_QUERY)
                .map(|(_, body)| body)
                .collect();
            assert_eq!(
                replies.len(),
                expected + usize::from(expected > 0),
                "{index}"
            );
            if expected > 0 {
                // 箱子没有 `id` / 坐标；牛的标签有 `UUID`。
                // The chest carries no `id` / coordinates; the cow's tag has `UUID`.
                let chest = String::from_utf8_lossy(&replies[0]).to_string();
                assert!(!chest.contains("\u{8}\u{0}\u{2}id"), "{chest:?}");
                assert!(String::from_utf8_lossy(&replies[1]).contains("UUID"));
                assert!(String::from_utf8_lossy(&replies[2]).contains("UUID"));
            }
        }
    }

    /// 旁观者按 UUID 传送到另一名玩家的位置和朝向；不是旁观者时什么也不做。
    ///
    /// A spectator teleports to another player's position and rotation by UUID; a
    /// non-spectator does nothing.
    #[test]
    fn spectators_teleport_to_the_chosen_entity() {
        let mut scene = Scene::new(&[("Kitten", 2), ("Target", 0)]);
        let (watcher, target) = (scene.id(0), scene.id(1));
        let uuid = scene.region.players[&target].uuid;
        {
            let other = scene.region.players.get_mut(&target).unwrap();
            other.yaw = 45.0;
            other.pitch = 10.0;
        }
        let before = scene.region.players[&watcher].position();
        crate::command::spectator_teleport(
            &mut crate::command::CommandWorld::single(&mut scene.region),
            watcher,
            uuid,
        );
        assert_eq!(
            scene.region.players[&watcher].position(),
            before,
            "不是旁观者"
        );
        scene.region.players.get_mut(&watcher).unwrap().game_mode = GameMode::Spectator;
        crate::command::spectator_teleport(
            &mut crate::command::CommandWorld::single(&mut scene.region),
            watcher,
            uuid,
        );
        let watcher = &scene.region.players[&watcher];
        assert_eq!(watcher.position(), scene.region.players[&target].position());
        assert_eq!((watcher.yaw, watcher.pitch), (45.0, 10.0));
    }
}
