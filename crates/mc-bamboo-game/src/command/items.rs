//! `/give` 和 `/clear`。物品栏沿用现有的 `inventory` 接口。
//!
//! `/give` and `/clear`. Inventory changes go through the existing `inventory` helpers.

use mc_bamboo_command::{ItemPredicateInput, ParsedCommand};
use mc_bamboo_core::DimId;
use mc_bamboo_data::sounds;
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{GameMode, Sound},
    text::{Component, TranslateArg},
};

use crate::command::CommandWorld;
use crate::{
    command::{
        feedback::{self, CommandFail, fail, fail_with},
        select,
    },
    drops,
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
        // 玩家在拿着他的那一份里（可能是别的维度那一份）。掉落物和声音落在玩家真正所在的
        // 维度：合池时别的维度的玩家借在当前那一份里。
        // The player lives in the share holding them (possibly another dimension's). Drops
        // and sounds belong to the player's real dimension: a pooled command lends other
        // dimensions' players into the current share.
        let Some(name) = region
            .region_of(select::Target::Player(*target))
            .players
            .get(target)
            .map(|player| player.name.clone())
        else {
            continue;
        };
        let dim = region
            .dim_of(select::Target::Player(*target))
            .unwrap_or_else(|| region.current());
        let mut remaining = count;
        while remaining > 0 {
            let size = remaining.min(stack_limit);
            remaining -= size;
            let mut stack = template.clone();
            stack.count = size;
            give_stack(region, *target, dim, stack, &template);
        }
        names.push(name);
    }
    for target in &targets {
        send_slots(region.region_of(select::Target::Player(*target)), *target);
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

/// `ServerLevel.playSound` 对音量 0.2 的变程音效用的广播半径。
///
/// The broadcast radius `ServerLevel.playSound` uses for a variable-range sound at volume 0.2.
const PICKUP_SOUND_RANGE: f64 = 16.0;

/// 官方 `GiveCommand.giveItem` 每一堆的处理。`Inventory.add` 没放进去或只放进一部分时，剩下的那份
/// 按 `createItemStackToDrop(stack, false, false)` 丢在玩家眼前，再 `setNoPickUpDelay`、
/// `setTarget(玩家)`：只有这名玩家能马上捡起。整份都放进去时丢一个数量 1 的假物品
/// （`makeFakeItem`：永远捡不起来，年龄 5999，下一刻到寿），再从玩家随机源取音高，在玩家脚下
/// 放捡起声。创造模式放不下时 `Inventory.add` 把这份清掉并返回成功，所以走假物品这一支。
///
/// 掉落物生成在玩家真正所在维度的那一份里；那个维度没借进来（主控合池执行只碰玩家的命令时，
/// 别的维度的玩家借在发起人那一份里）就记在玩家身上，回到自己的岛后补生成。
///
/// One stack of official `GiveCommand.giveItem`. When `Inventory.add` takes none or only part
/// of it, the rest is dropped in front of the player by `createItemStackToDrop(stack, false,
/// false)`, then `setNoPickUpDelay` and `setTarget(player)`: only this player can pick it up at
/// once. When the whole stack fits, a fake item of count 1 is dropped (`makeFakeItem`: never
/// picked up, age 5999, gone next tick) and the pickup sound plays at the player's feet with a
/// pitch from the player's random source. In creative `Inventory.add` clears what does not fit
/// and reports success, so that takes the fake-item branch.
///
/// The drop goes into the share of the player's real dimension; when that dimension is not
/// lent in (the master runs player-only commands pooled, with players of other dimensions
/// lent into the sender's share) it is kept on the player and spawns back on their own island.
fn give_stack(
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    dim: DimId,
    stack: ItemStack,
    template: &ItemStack,
) {
    let target = select::Target::Player(id);
    let Some(player) = world.region_around(target).players.get_mut(&id) else {
        return;
    };
    let creative = player.game_mode == GameMode::Creative;
    let (left, added) = player.inventory.receive_with_add_result(stack, creative);
    let fake = added && left.is_empty();
    let drop = drops::GivenDrop {
        toss: drops::toss(player),
        stack: if fake { template.clone() } else { left },
        fake,
    };
    let owner = *player.uuid.as_bytes();
    // 只认借来的那一份：命令换维度时临时建的空兜底不是玩家的岛，生成在那里就丢了。
    // Only a lent share counts: a blank stand-in made when the command switched dimensions
    // is not the player's island, and a drop spawned there would be lost.
    let lent = world.has(dim);
    match world.region_mut(dim) {
        Some(region) if lent => drop.spawn(region, owner),
        _ => {
            if let Some(player) = world.region_of(target).players.get_mut(&id) {
                player.pending_given_drops.push(drop);
            }
        }
    }
    if !fake {
        return;
    }
    let Some(player) = world.region_of(target).players.get_mut(&id) else {
        return;
    };
    let position = player.position();
    let roll = player.random.next_float() - player.random.next_float();
    let pitch = (roll * 0.7 + 1.0) * 2.0;
    let seed = match world.region_mut(dim) {
        Some(region) if lent => region.sound_seed_generator.source().next_long(),
        _ => world.sound_seed_generator.source().next_long(),
    };
    let sound = Sound {
        sound: i32::from(sounds::sound_event("minecraft:entity.item.pickup")),
        inline: None,
        source: sounds::PLAYERS,
        x: position.x,
        y: position.y,
        z: position.z,
        volume: 0.2,
        pitch,
        seed,
    };
    send_pickup_sound(world, id, dim, &sound);
}

/// `ServerLevel.playSound(null, …)` 的广播：同一维度 16 格以内的玩家都听得到，包括被给的人。
/// 在拿着被给的人的那一份里找听众；合池时当前那一份里借着别的维度的玩家，按他们真正所在的
/// 维度筛掉。
///
/// The broadcast of `ServerLevel.playSound(null, …)`: every player of the same dimension within
/// 16 blocks hears it, the receiver included. Listeners come from the share holding the
/// receiver; while pooled the current share holds players of other dimensions, and they are
/// filtered out by their real dimension.
fn send_pickup_sound(world: &mut CommandWorld<'_>, id: PlayerId, dim: DimId, sound: &Sound) {
    let origin = mc_bamboo_core::Vec3::new(sound.x, sound.y, sound.z);
    let holder = select::Target::Player(id);
    let nearby: Vec<PlayerId> = {
        let region = world.region_of(holder);
        region
            .player_grid
            .near(sound.x, sound.z, PICKUP_SOUND_RANGE)
            .filter(|listener| {
                region.players.get(listener).is_some_and(|player| {
                    player.position().distance_to_sqr(origin)
                        < PICKUP_SOUND_RANGE * PICKUP_SOUND_RANGE
                })
            })
            .collect()
    };
    let listeners: Vec<PlayerId> = nearby
        .into_iter()
        .filter(|&listener| world.dim_of(select::Target::Player(listener)) == Some(dim))
        .collect();
    let region = world.region_of(holder);
    for listener in listeners {
        region.links.send(listener, sound);
    }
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
    crate::command::source::level(region, id)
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
    // 官方 `GiveCommand` / `ClearInventoryCommands` 改完当场 `broadcastChanges`：函数里给了又
    // 清掉的也算有过。
    // Vanilla `GiveCommand` / `ClearInventoryCommands` call `broadcastChanges` at once: what a
    // function gives and then clears still counts as having been held.
    crate::inventory_triggers::broadcast(region, id);
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{blocks, items};
    use mc_bamboo_protocol::item::ItemStack;
    use mc_bamboo_protocol::packet::ClientboundPacket;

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
