//! `/give` 和 `/clear`。物品栏沿用现有的 `inventory` 接口。
//!
//! `/give` and `/clear`. Inventory changes go through the existing `inventory` helpers.

use mc_bamboo_command::{ItemPredicateInput, ParsedCommand};
use mc_bamboo_protocol::{
    item::ItemStack,
    text::{Component, TranslateArg},
};

use crate::command::CommandWorld;
use crate::{
    command::{
        feedback::{self, CommandFail, fail, fail_with},
        select,
    },
    global_port::GlobalPort,
    inbound::PlayerId,
    inventory,
    region::Region,
};

pub(crate) fn give(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    let selector = required_entity(parsed, "targets")?;
    let targets = select::players(region, id, level_of(region, id), selector)?;
    let item = parsed
        .get("item")
        .and_then(|value| value.as_item())
        .ok_or_else(|| fail("command.failed"))?;
    let count = parsed
        .get("count")
        .and_then(|value| value.as_integer())
        .unwrap_or(1);
    let (template, stack_limit) = super::item::create_item_stack(item, 1)?;
    let max_count = stack_limit * 100;
    let display = super::item::stack_display_name(&template);
    if count > max_count {
        return Err(fail_with(
            "commands.give.failed.toomanyitems",
            [TranslateArg::from(max_count), display.into()],
        ));
    }
    let mut names = Vec::new();
    for target in &targets {
        let region = region.region_of(select::Target::Player(*target));
        let Some(player) = region.players.get(target) else {
            continue;
        };
        let creative = player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Creative;
        names.push(player.name.clone());
        let mut remaining = count;
        while remaining > 0 {
            let size = remaining.min(stack_limit);
            remaining -= size;
            let mut stack = template.clone();
            stack.count = size;
            let Some(player) = region.players.get_mut(target) else {
                break;
            };
            // 官方 `Inventory.add`：创造模式装不下的清成空堆、算放进去了。
            // Vanilla `Inventory.add`: in creative a leftover is emptied and counts as added.
            let (left, added) = player.inventory.receive_with_add_result(stack, creative);
            if !added || !left.is_empty() {
                crate::drops::spawn_give_drop(region, *target, left, false);
                continue;
            }
            give_success_effects(region, *target, &template);
        }
        send_slots(region, *target);
    }
    let message = if names.len() == 1 {
        Component::translate(
            "commands.give.success.single",
            [
                TranslateArg::from(count),
                display.into(),
                Component::text(names[0].clone()).into(),
            ],
        )
    } else {
        Component::translate(
            "commands.give.success.multiple",
            [
                TranslateArg::from(count),
                display.into(),
                TranslateArg::from(names.len() as i32),
            ],
        )
    };
    feedback::success(region, id, message, true);
    // 官方 `giveItem` 对每名玩家 `track` 一次，返回玩家数。
    // Official `giveItem` tracks each player once and returns the player count.
    feedback::set_count(targets.len());
    Ok(())
}

/// `/give` 全放进去时：扔一个只给客户端看的假物品，再在玩家位置放 `entity.item.pickup`
/// （音量 0.2，音高用玩家自己的随机源 `((a - b) * 0.7 + 1) * 2`）。
///
/// When `/give` fit everything: throw a dummy item just for the client, then play
/// `entity.item.pickup` at the player (volume 0.2, pitch from the player's own random as
/// `((a - b) * 0.7 + 1) * 2`).
fn give_success_effects(region: &mut Region, id: PlayerId, template: &ItemStack) {
    crate::drops::spawn_give_drop(region, id, template.clone(), true);
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let position = player.position();
    let pitch = ((player.random.next_float() - player.random.next_float()) * 0.7 + 1.0) * 2.0;
    crate::player_weapon::play_sound(
        region,
        Some(position),
        "minecraft:entity.item.pickup",
        0.2,
        pitch,
    );
}

pub(crate) fn clear(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    let level = level_of(region, id);
    let targets = if let Some(selector) = parsed.get("targets").and_then(|value| value.as_entity())
    {
        select::players(region, id, level, selector)?
    } else {
        vec![id]
    };
    let predicate = parsed
        .get("item")
        .and_then(|value| value.as_item_predicate())
        .cloned();
    let max_count = parsed
        .get("maxCount")
        .and_then(|value| value.as_integer())
        .unwrap_or(-1);
    let counting = max_count == 0;
    let mut total = 0i32;
    let mut only: Option<PlayerId> = None;
    let mut count = 0i32;
    let mut only_nonzero: Option<PlayerId> = None;
    let mut nonzero = 0i32;
    for target in &targets {
        let removed = {
            let Some(player) = region.players.get_mut(target) else {
                continue;
            };
            inventory::clear_or_count(
                &mut player.inventory,
                &|stack| matches_item(predicate.as_ref(), stack),
                counting,
                max_count,
            )
        };
        let removed = removed
            + clear_carried(
                region,
                *target,
                &|stack| matches_item(predicate.as_ref(), stack),
                counting,
                max_count - removed,
            );
        if !counting {
            send_slots(region, *target);
        }
        total += removed;
        count += 1;
        only = if count == 1 { Some(*target) } else { None };
        if removed != 0 {
            nonzero += 1;
            only_nonzero = if nonzero == 1 { Some(*target) } else { None };
        }
    }
    if total == 0 {
        return Err(clear_failure(region, only, count));
    }
    let message = clear_success(region, counting, only_nonzero, nonzero, total);
    feedback::success(region, id, message, true);
    // 官方 `clearInventory` 返回清掉（`maxCount` 为 0 时是数到）的物品总数。
    // Official `clearInventory` returns the total items cleared (counted when `maxCount` is 0).
    feedback::set_result(total);
    Ok(())
}

/// 官方 `Inventory.clearOrCountMatchingItems` 的最后一步：光标上的物品
/// （`containerMenu.getCarried()`，开着哪个菜单就是哪个菜单的）。清掉了就照
/// `setCarried` 放回去，之后的 `broadcastChanges` 把新光标发给客户端。
///
/// The last step of vanilla `Inventory.clearOrCountMatchingItems`: the cursor item
/// (`containerMenu.getCarried()`, of whichever menu is open). When something was cleared it
/// goes back through `setCarried`, and the following `broadcastChanges` sends the new cursor.
fn clear_carried(
    region: &mut Region,
    id: PlayerId,
    predicate: &dyn Fn(&ItemStack) -> bool,
    counting: bool,
    amount_to_remove: i32,
) -> i32 {
    let Region {
        players,
        links,
        menus,
        ..
    } = region;
    let Some(player) = players.get_mut(&id) else {
        return 0;
    };
    let mut carried = menus.get(&id).map_or_else(
        || player.inventory_cursor.carried().clone(),
        |menu| menu.carried().clone(),
    );
    let removed = inventory::clear_slot(&mut carried, predicate, amount_to_remove, counting);
    if !counting && removed != 0 {
        match menus.get_mut(&id) {
            Some(menu) => menu.set_carried(carried),
            None => crate::menu::station::set_inventory_carried(player, links, carried),
        }
    }
    removed
}

fn matches_item(predicate: Option<&ItemPredicateInput>, stack: &ItemStack) -> bool {
    let Some(predicate) = predicate else {
        return true;
    };
    predicate.test(stack)
}

fn clear_failure(region: &Region, only: Option<PlayerId>, count: i32) -> CommandFail {
    if let Some(id) = only {
        let name = player_name(region, id);
        fail_with("clear.failed.single", [Component::text(name).into()])
    } else {
        fail_with("clear.failed.multiple", [TranslateArg::from(count)])
    }
}

fn clear_success(
    region: &Region,
    counting: bool,
    only: Option<PlayerId>,
    players: i32,
    total: i32,
) -> Component {
    let key = match (counting, only.is_some()) {
        (true, true) => "commands.clear.test.single",
        (true, false) => "commands.clear.test.multiple",
        (false, true) => "commands.clear.success.single",
        (false, false) => "commands.clear.success.multiple",
    };
    if let Some(id) = only {
        Component::translate(
            key,
            [
                TranslateArg::from(total),
                Component::text(player_name(region, id)).into(),
            ],
        )
    } else {
        Component::translate(key, [TranslateArg::from(total), players.into()])
    }
}

fn required_entity<'a>(
    parsed: &'a ParsedCommand,
    name: &str,
) -> Result<&'a mc_bamboo_command::EntitySelector, CommandFail> {
    parsed
        .get(name)
        .and_then(|value| value.as_entity())
        .ok_or_else(|| fail("command.failed"))
}

fn level_of(region: &impl crate::command::command_world::Dims, id: PlayerId) -> u8 {
    if let Some(level) = crate::command::source::bound_permission(id) {
        return level;
    }
    region
        .holder(crate::command::select::Target::Player(id))
        .players
        .get(&id)
        .map(|player| player.permission_level)
        .unwrap_or(0)
}

fn player_name(region: &Region, id: PlayerId) -> String {
    region
        .players
        .get(&id)
        .map(|player| player.name.clone())
        .unwrap_or_default()
}

fn send_slots(region: &mut Region, id: PlayerId) {
    let Region { players, links, .. } = region;
    if let Some(player) = players.get_mut(&id) {
        inventory::send_all_slots(player, links);
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::item::ItemStack;

    use mc_bamboo_protocol::packet::ClientboundPacket;

    use crate::command::test_support::Scene;

    fn carried(scene: &Scene) -> ItemStack {
        let id = scene.id(0);
        scene.region.menus.get(&id).map_or_else(
            || scene.region.players[&id].inventory_cursor.carried().clone(),
            |menu| menu.carried().clone(),
        )
    }

    fn ground_items(scene: &Scene) -> Vec<mc_bamboo_blocks::entity::GroundItem> {
        scene
            .region
            .entities
            .iter()
            .filter_map(|entity| match &entity.kind {
                mc_bamboo_blocks::entity::EntityKind::Item(ground) => Some(ground.clone()),
                _ => None,
            })
            .collect()
    }

    /// 官方 `GiveCommand.giveItem`：每一堆放得进去就扔一个假物品（捡不起来、`age` 5999）并在
    /// 玩家处放 `entity.item.pickup`；生存模式放不下的那部分掉在脚下，立刻能捡、只给这名
    /// 玩家捡。创造模式放不下的照 `Inventory.add` 清掉，也按「放进去了」处理。
    ///
    /// Vanilla `GiveCommand.giveItem`: each stack that fits throws a dummy item (unpickable,
    /// `age` 5999) and plays `entity.item.pickup` at the player; in survival the part that
    /// does not fit drops at once, pickable immediately and only by this player. In creative
    /// `Inventory.add` empties the leftover, which counts as added.
    #[test]
    fn give_drops_what_does_not_fit_and_shows_a_dummy_for_the_rest() {
        let mut scene = Scene::new(&[("Kitten", 2)]);
        scene.run("gamemode survival");
        let (messages, result) = scene.run("give @s diamond 3");
        assert_eq!(result, Some(1), "{messages:?}");
        let sounds = scene
            .packets(0, mc_bamboo_protocol::packet::play::Sound::ID)
            .count();
        assert_eq!(sounds, 1);
        let fake = ground_items(&scene);
        assert_eq!(fake.len(), 1);
        assert_eq!(
            (fake[0].stack.item, fake[0].stack.count),
            (items::DIAMOND, 1)
        );
        assert_eq!((fake[0].pickup_delay, fake[0].age), (32767, 5999));

        scene.run("give @s stone 2304");
        let (messages, result) = scene.run("give @s dirt 70");
        assert_eq!(result, Some(1), "{messages:?}");
        assert_eq!(
            scene
                .packets(0, mc_bamboo_protocol::packet::play::Sound::ID)
                .count(),
            0
        );
        let uuid = *scene.region.players[&scene.id(0)].uuid.as_bytes();
        let dropped: Vec<_> = ground_items(&scene)
            .into_iter()
            .filter(|item| item.stack.item == items::DIRT)
            .collect();
        assert_eq!(
            dropped
                .iter()
                .map(|item| item.stack.count)
                .collect::<Vec<_>>(),
            [64, 6]
        );
        assert!(
            dropped
                .iter()
                .all(|item| item.pickup_delay == 0 && item.target == Some(uuid))
        );

        scene.run("gamemode creative");
        let before = ground_items(&scene).len();
        scene.run("give @s dirt 5");
        let after = ground_items(&scene);
        assert_eq!(after.len(), before + 1);
        assert!(
            after
                .iter()
                .any(|item| item.stack.item == items::DIRT && item.age == 5999)
        );
    }

    /// 官方 `Inventory.clearOrCountMatchingItems` 最后数光标上的物品：`maxCount` 为 0 时只数，
    /// 有上限时先扣物品栏、剩下的额度才轮到光标。
    ///
    /// Vanilla `Inventory.clearOrCountMatchingItems` counts the cursor item last: with
    /// `maxCount` 0 it only counts, and with a limit the inventory goes first and the cursor
    /// gets what is left.
    #[test]
    fn clear_reaches_the_cursor_item() {
        let mut scene = Scene::new(&[("Kitten", 2)]);
        scene.run("give @s diamond 2");
        scene.run("item replace entity @s player.cursor with diamond 5");
        assert_eq!(carried(&scene), ItemStack::new(items::DIAMOND, 5));

        let (messages, result) = scene.run("clear @s diamond 0");
        assert_eq!(result, Some(7), "{messages:?}");
        assert_eq!(carried(&scene), ItemStack::new(items::DIAMOND, 5));

        let (messages, result) = scene.run("clear @s diamond 4");
        assert_eq!(result, Some(4), "{messages:?}");
        assert_eq!(carried(&scene), ItemStack::new(items::DIAMOND, 3));

        let (messages, result) = scene.run("clear @s stone");
        assert_eq!(result, None, "{messages:?}");
        let (messages, result) = scene.run("clear @s");
        assert_eq!(result, Some(3), "{messages:?}");
        assert!(carried(&scene).is_empty());
    }
}
