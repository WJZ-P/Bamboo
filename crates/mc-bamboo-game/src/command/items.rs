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
        let creative = region.players.get(target).is_some_and(|player| {
            player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Creative
        });
        let Some(player) = region.players.get_mut(target) else {
            continue;
        };
        let mut remaining = count;
        while remaining > 0 {
            let size = remaining.min(stack_limit);
            remaining -= size;
            // 创造模式装不下就按官方清掉。`Inventory.add` 不生成物品实体，也不碰 `level.random`。
            //
            // Creative leftovers are discarded as vanilla does. `Inventory.add` spawns no
            // item entity and does not touch `level.random`.
            let mut stack = template.clone();
            stack.count = size;
            let _ = player.inventory.add(stack, creative);
        }
        names.push(player.name.clone());
    }
    for target in &targets {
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
    let matches = |stack: &ItemStack| matches_item(predicate.as_ref(), stack);
    for target in &targets {
        let Some(removed) = clear_player(region, *target, &matches, counting, max_count) else {
            continue;
        };
        if !counting {
            // 官方 `containerMenu.broadcastChanges()`，再 `inventoryMenu.slotsChanged(inventory)`
            // 按清过的 2×2 合成格重算结果格。
            // Vanilla `containerMenu.broadcastChanges()`, then
            // `inventoryMenu.slotsChanged(inventory)` recomputes the result from the cleared
            // 2×2 grid.
            send_slots(region, *target);
            crate::menu::station::refresh_inventory_craft(region, *target);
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

/// 官方 `Inventory.clearOrCountMatchingItems(predicate, countingOnly, max, craftSlots)`：背包、
/// 2×2 合成格，最后是当前菜单的光标（`containerMenu.getCarried()`：开着别的菜单时是那个菜单的，
/// 否则是物品栏菜单的，游戏模式不论）。没在数数、光标清空了就 `setCarried(EMPTY)`。没有这名
/// 玩家时返回 `None`。
///
/// Official `Inventory.clearOrCountMatchingItems(predicate, countingOnly, max, craftSlots)`:
/// the inventory, the 2×2 craft grid, then the current menu's cursor
/// (`containerMenu.getCarried()`: the open menu's when another menu is open, otherwise the
/// inventory menu's, whatever the game mode). When not counting and the cursor ends up
/// empty it is `setCarried(EMPTY)`. `None` when the player is missing.
fn clear_player(
    region: &mut Region,
    target: PlayerId,
    matches: &dyn Fn(&ItemStack) -> bool,
    counting: bool,
    max_count: i32,
) -> Option<i32> {
    let Region {
        players,
        links,
        menus,
        ..
    } = region;
    let player = players.get_mut(&target)?;
    let mut removed =
        inventory::clear_or_count(&mut player.inventory, matches, counting, max_count);
    let mut carried = match menus.get(&target) {
        Some(menu) => menu.carried(),
        None => player.inventory_cursor.carried(),
    }
    .clone();
    let taken = inventory::clear_slot(&mut carried, matches, max_count - removed, counting);
    removed += taken;
    if !counting && taken != 0 {
        // 官方原地 `shrink`，随后的 `broadcastChanges` 把新光标发出去：开着的菜单由它自己的
        // 同步发，物品栏菜单的当场发。
        // Vanilla shrinks in place and the following `broadcastChanges` sends the new cursor:
        // an open menu sends it from its own sync, the inventory menu's goes out at once.
        match menus.get_mut(&target) {
            Some(menu) => menu.set_carried(carried),
            None => crate::menu::station::set_inventory_carried(player, links, carried),
        }
    }
    Some(removed)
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
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{blocks, items};
    use mc_bamboo_protocol::item::ItemStack;

    use crate::{
        command::test_support::Scene,
        container::{self, ContainerKind},
    };

    /// 开着箱子时 `/clear` 清的是箱子菜单的光标（官方 `containerMenu.getCarried()`），箱子里的
    /// 东西不动（官方只清背包、2×2 合成格和光标）。
    ///
    /// With a chest open `/clear` takes the chest menu's cursor (vanilla
    /// `containerMenu.getCarried()`) and leaves the chest's contents alone (vanilla clears only
    /// the inventory, the 2×2 craft grid and the cursor).
    #[test]
    fn clear_takes_the_open_menu_cursor_and_leaves_the_container() {
        let mut scene = Scene::new(&[("Kitten", 2)]);
        let id = scene.id(0);
        let pos = BlockPos::new(9, mc_bamboo_world::flat::surface_y(), 9);
        scene.region.chunks.set_block(pos, blocks::CHEST);
        container::entry_at(&mut scene.region, pos, ContainerKind::Chest).slots[0] =
            ItemStack::new(items::STONE, 7);
        assert!(crate::menu::open_block(&mut scene.region, id, pos));
        scene
            .region
            .menus
            .get_mut(&id)
            .expect("箱子开着")
            .set_carried(ItemStack::new(items::STONE, 5));
        let (_, result) = scene.run("clear @s stone 0");
        assert_eq!(result, Some(5), "数数时算上箱子菜单的光标");
        let (_, result) = scene.run("clear @s stone");
        assert_eq!(result, Some(5));
        assert!(scene.region.menus[&id].carried().is_empty());
        assert_eq!(
            container::entry_at(&mut scene.region, pos, ContainerKind::Chest).slots[0].count,
            7
        );
    }
}
