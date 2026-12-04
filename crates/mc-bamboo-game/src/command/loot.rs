//! `/loot`：用战利品表产出物品并分发到目标。
//!
//! 目标 `give`、`insert`、`replace`、`spawn` 已接上；来源 `kill` 和 `fish` 要
//! 别的实体系统，命令树照官方注册，执行时返回合理的失败。
//!
//! 战利品表求值读写全世界一份的按名随机序列（`Global.random_sequences`），所以 `/loot`
//! 是全局类命令（岛的实施计划 3.3「岛的随机源」第 2 条、4.4），在主控上执行。
//!
//! Loot tables read and advance the world's one set of named random
//! sequences (`Global.random_sequences`), so `/loot` is a global command
//! (island plan 3.3 item 2, 4.4) that runs on the master.

use std::sync::Arc;

use mc_bamboo_blocks::{
    BlockState, World,
    entity::{Entity, EntityKind},
};
use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_loot::{LootParams, LootStack, LootTable, Position};
use mc_bamboo_protocol::{
    item::ItemStack,
    text::{Component, TranslateArg},
};

use crate::command::CommandWorld;
use crate::{
    command::{
        blocks::block_position,
        feedback::{self, CommandFail, fail, fail_with},
        players, select, source,
    },
    container::kind_of,
    global::Global,
    inbound::PlayerId,
    region::Region,
};

/// 来源的种类，决定求值时用哪张表。
#[derive(Clone, Copy)]
enum Source {
    Loot,
    Mine,
    Kill,
    Fish,
}

/// 目标的种类。
#[derive(Clone, Copy)]
enum Target {
    Give,
    Insert,
    ReplaceBlock,
    ReplaceEntity,
    Spawn,
}

struct Request {
    source: Source,
    target: Target,
}

/// 命令树里每个可执行节点都绑定同一组变体；这里导出目标 × 来源的入口。
macro_rules! variants {
    ($($name:ident : $source:ident, $target:ident;)*) => {
        $(pub(crate) fn $name(
            global: &mut Global,
            region: &mut CommandWorld<'_>,
            id: PlayerId,
            parsed: &ParsedCommand,
        ) -> Result<(), CommandFail> {
            loot_command(global, region, id, parsed, Request {
                source: Source::$source,
                target: Target::$target,
            })
        })*
    };
}

variants! {
    give_loot: Loot, Give;
    give_mine: Mine, Give;
    give_kill: Kill, Give;
    give_fish: Fish, Give;
    insert_loot: Loot, Insert;
    insert_mine: Mine, Insert;
    insert_kill: Kill, Insert;
    insert_fish: Fish, Insert;
    spawn_loot: Loot, Spawn;
    spawn_mine: Mine, Spawn;
    spawn_kill: Kill, Spawn;
    spawn_fish: Fish, Spawn;
    replace_block_loot: Loot, ReplaceBlock;
    replace_block_mine: Mine, ReplaceBlock;
    replace_block_kill: Kill, ReplaceBlock;
    replace_block_fish: Fish, ReplaceBlock;
    replace_entity_loot: Loot, ReplaceEntity;
    replace_entity_mine: Mine, ReplaceEntity;
    replace_entity_kill: Kill, ReplaceEntity;
    replace_entity_fish: Fish, ReplaceEntity;
}

/// `kill` / `fish` 的反馈里要带上目标名；没有目标名时用空字符串。
fn parsed_target_name(parsed: &ParsedCommand) -> String {
    parsed
        .get("target")
        .and_then(Value::as_entity)
        .and_then(|selector| selector.player_name.clone())
        .unwrap_or_default()
}

/// 官方 `LootCommand` 的四类来源里，Bamboo 现在只求 `loot` 和 `mine`。
/// `kill` / `fish` 要实体掉落表和钓鱼参数，暂不支持。
fn need_entity(request: &Request, parsed: &ParsedCommand) -> Result<(), CommandFail> {
    match request.source {
        Source::Kill | Source::Fish => {
            let target = parsed_target_name(parsed);
            Err(fail_with(
                "commands.drop.no_loot_table.entity",
                [target.into()],
            ))
        }
        _ => Ok(()),
    }
}

fn loot_command(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    request: Request,
) -> Result<(), CommandFail> {
    need_entity(&request, parsed)?;
    let command_source = source::of(region, id);
    let source_position = parsed
        .get("pos")
        .and_then(Value::as_block_pos)
        .map(|coords| block_position(coords, command_source))
        .unwrap_or(BlockPos::containing(command_source.position));
    let target_position = parsed
        .get("targetPos")
        .and_then(Value::as_block_pos)
        .map(|coords| block_position(coords, command_source));
    let drop_position = match parsed.get("targetPos").and_then(Value::as_vec3) {
        Some(coords) => source::position(coords, command_source),
        None => command_source.position,
    };
    let name = match request.source {
        Source::Mine => region.chunks.block(source_position).and_then(|state| {
            mc_bamboo_data::loot::block_loot_table(BlockState(state).block().name)
        }),
        _ => None,
    };
    let stacks = evaluate(
        region,
        &global.random_sequences,
        parsed,
        &request,
        source_position,
    )?;
    // 官方 `CommandResponseTracker<ItemStack>`：每送达一堆 `track` 一次（给玩家时每名玩家各算，
    // 替换槽位时每写一格算一次），返回值就是这个总数。
    // Official `CommandResponseTracker<ItemStack>`: one `track` per delivered stack (each
    // player counts separately for `give`, each written slot for `replace`); the return
    // value is that total.
    let mut delivered = Delivered::default();
    match request.target {
        Target::Give => {
            let selector = parsed
                .get("players")
                .and_then(Value::as_entity)
                .ok_or_else(|| fail("command.failed"))?;
            let targets = select::players(region, id, players::level_of(region, id), selector)?;
            for target in targets {
                // 物品进玩家自己那一份里的物品栏。
                // Items go into the inventory in the player's own share.
                let region = region.region_of(select::Target::Player(target));
                if let Some(player) = region.players.get_mut(&target) {
                    for (index, stack) in stacks.iter().enumerate() {
                        if player
                            .inventory
                            .add(crate::loot_stacks::loot_stack(stack), true)
                        {
                            delivered.track(index);
                        }
                    }
                }
            }
        }
        Target::Insert | Target::ReplaceBlock => {
            let Some(pos) = target_position else {
                return Err(fail("command.failed"));
            };
            let slots = match request.target {
                Target::ReplaceBlock => {
                    let slot = slot_index(parsed)?;
                    // 没写数量时是物品堆数（官方 `lambda$addTargets$3`）。
                    // The count defaults to the number of stacks (vanilla `lambda$addTargets$3`).
                    let count = parsed
                        .get("count")
                        .and_then(Value::as_integer)
                        .unwrap_or(stacks.len() as i32);
                    Some((slot, count.max(0) as usize))
                }
                _ => None,
            };
            distribute_container(region, pos, &stacks, slots, &mut delivered)?;
        }
        Target::ReplaceEntity => {
            let selector = parsed
                .get("entities")
                .and_then(Value::as_entity)
                .ok_or_else(|| fail("command.failed"))?;
            let targets = select::targets(region, id, players::level_of(region, id), selector)?;
            let slot = slot_index(parsed)?;
            // 官方 `LootCommand.entityReplace` / `setSlots`：没写数量时是物品堆数；第 i 格放第 i
            // 堆（不够就放空），`getSlot` 有这一格且 `set` 成功才算送达。
            // Vanilla `LootCommand.entityReplace` / `setSlots`: the count defaults to the
            // number of stacks; slot i gets stack i (empty when out), and a delivery counts
            // when `getSlot` has the slot and `set` succeeds.
            let count = parsed
                .get("count")
                .and_then(Value::as_integer)
                .unwrap_or(stacks.len() as i32);
            for target in targets {
                for offset in 0..count.max(0) {
                    let stack = stacks
                        .get(offset as usize)
                        .map_or_else(ItemStack::empty, crate::loot_stacks::loot_stack);
                    let index = slot.wrapping_add(offset);
                    let region = region.region_of(target);
                    if crate::command::slots::entity_items(region, target).contains_key(&index)
                        && crate::command::slots::set_entity_slot(region, target, index, stack)
                    {
                        delivered.track(offset as usize);
                    }
                }
            }
        }
        Target::Spawn => {
            spawn_items(region, drop_position, &stacks);
            for index in 0..stacks.len() {
                delivered.track(index);
            }
        }
    }
    // 官方 `CommandResponseTracker.dispatch`：恰好送达一堆时用 single（这一堆的数量 + 物品名），
    // 其余用 multiple（送达的堆数）；有表名时两个变体再带上表名。
    // Official `CommandResponseTracker.dispatch`: exactly one delivered stack uses single
    // (that stack's count and name), anything else multiple (the delivered count); with a
    // table name both variants also carry it.
    let only = delivered.only.filter(|_| delivered.count == 1);
    let key = match (name, only.is_some()) {
        (Some(_), true) => "commands.drop.success.single_with_table",
        (Some(_), false) => "commands.drop.success.multiple_with_table",
        (None, true) => "commands.drop.success.single",
        (None, false) => "commands.drop.success.multiple",
    };
    let mut args = Vec::new();
    if let Some(index) = only {
        let stack = stacks
            .get(index)
            .map_or_else(ItemStack::empty, crate::loot_stacks::loot_stack);
        args.push(stack.count.into());
        args.push(super::item::stack_display_name(&stack).into());
    } else {
        args.push(TranslateArg::from(delivered.count));
    }
    if let Some(name) = name {
        args.push(Component::text(name).into());
    }
    feedback::success(region, id, Component::translate(key, args), false);
    feedback::set_result(delivered.count);
    Ok(())
}

/// 送达的物品堆（官方 `LootCommand` 里的 `CommandResponseTracker<ItemStack>`）：`count` 是
/// `track` 的次数，`only` 是只送达过一次时那一堆的下标。
///
/// The delivered stacks (official `CommandResponseTracker<ItemStack>` in `LootCommand`):
/// `count` is the number of `track` calls and `only` the index of the stack when exactly
/// one was delivered.
#[derive(Default)]
struct Delivered {
    count: i32,
    only: Option<usize>,
}

impl Delivered {
    fn track(&mut self, index: usize) {
        self.count = self.count.wrapping_add(1);
        self.only = (self.count == 1).then_some(index);
    }
}

/// 官方 `LootCommand.dropInWorld`：每件物品一个 `ItemEntity`，位置就是
/// `targetPos`，`setDefaultPickUpDelay` 之后 `addFreshEntity`。速度的两次
/// `nextDouble` 由物品实体自己的随机源在生成时取（`Entity::ground_item`）。
fn spawn_items(region: &mut Region, position: Vec3, stacks: &[LootStack]) {
    let (mut level, ticks) = region.block_level();
    let mut world = World::new(&mut level, ticks);
    for loot in stacks {
        let mut entity = Entity::ground_item(position, crate::loot_stacks::loot_stack(loot));
        if let EntityKind::Item(item) = &mut entity.kind {
            item.set_default_pickup_delay();
        }
        world.spawn_entity(entity);
    }
}

/// 官方 `SlotRanges.lambda$static$0` 的名字 → 槽位数字表。
/// `weapon`/`weapon.mainhand` = 98，`weapon.offhand` = 99，
/// `armor.head/chest/legs/feet` = 103..100，body = 105，saddle = 106，
/// `horse.chest`/`player.cursor` = 499。范围名（以 `*` 结尾或没有下标的
/// `container` 等）代表多个槽位，这里取第一个。
fn slot_index(parsed: &ParsedCommand) -> Result<i32, CommandFail> {
    let name = parsed
        .get("slot")
        .and_then(Value::as_str)
        .ok_or_else(|| fail("argument.slot.invalid"))?;
    let named = match name {
        "contents" => Some(0),
        "weapon" | "weapon.mainhand" | "weapon.*" => Some(98),
        "weapon.offhand" => Some(99),
        "armor.feet" => Some(100),
        "armor.legs" => Some(101),
        "armor.chest" => Some(102),
        "armor.head" => Some(103),
        "armor.*" => Some(103),
        "armor.body" => Some(105),
        "saddle" => Some(106),
        "horse.chest" | "player.cursor" => Some(499),
        _ => None,
    };
    if let Some(index) = named {
        return Ok(index);
    }
    // `addSlotRange(name, first, count)` 生成 `<name>N` 和 `<name>`（整段）。
    // 数字槽位直接映射到官方的 `SlotRange` 下标。
    // 范围名的顺序要和 `SlotRanges` 的静态初始化一致；长前缀先匹配。
    let ranges: &[(&str, i32)] = &[
        ("player.crafting.", 500),
        ("mob.inventory.", 300),
        ("enderchest.", 200),
        ("container.", 0),
        ("inventory.", 9),
        ("hotbar.", 0),
        ("horse.", 500),
    ];
    for (prefix, offset) in ranges {
        let Some(index) = name.strip_prefix(prefix) else {
            continue;
        };
        let index = if index.is_empty() || index == "*" {
            0
        } else {
            index
                .parse::<i32>()
                .map_err(|_| fail("argument.slot.invalid"))?
        };
        return Ok(offset + index);
    }
    Err(fail("argument.slot.invalid"))
}

fn evaluate(
    region: &Region,
    sequences: &mc_bamboo_loot::RandomSequences,
    parsed: &ParsedCommand,
    request: &Request,
    pos: BlockPos,
) -> Result<Vec<LootStack>, CommandFail> {
    let fallback = region.random.source();
    let level = crate::block_drops::ChunkLevel::new(&region.chunks, &region.global, region.facts);
    match request.source {
        Source::Loot => {
            // `ResourceOrIdArgument.lootTable`：名字取世界当前那一代的表；内联值按
            // `LootTable.DIRECT_CODEC` 解码，里面按名字的引用同样看这一代。
            // `ResourceOrIdArgument.lootTable`: a name is the table of the world's current
            // generation; an inline value decodes as `LootTable.DIRECT_CODEC`, with its
            // references by name resolved in the same generation.
            let data = &region.global.data.loot;
            let table = match parsed.get("loot_table") {
                Some(Value::String(name)) => {
                    data.table(name).map_err(|_| fail("command.failed"))?
                }
                Some(Value::Nbt(tag)) => {
                    let json = super::predicate_view::tag_to_json(tag, None);
                    Arc::new(
                        data.scope(|| LootTable::parse(&json))
                            .map_err(|_| fail("argument.resource_or_id.failed_to_parse"))?,
                    )
                }
                _ => return Err(fail("command.failed")),
            };
            let mut params = LootParams::new(0.0).with_origin(Position::new(
                f64::from(pos.x),
                f64::from(pos.y),
                f64::from(pos.z),
            ));
            params.level = Some(&level);
            table
                .get_random_items_with_seed(&params, 0, Some(sequences), fallback)
                .map_err(|_| fail("command.failed"))
        }
        Source::Mine => {
            // 官方 `LootCommand.dropBlockLoot` 先取方块实体，再按方块掉落表求值。
            // Vanilla `LootCommand.dropBlockLoot` takes the block entity before evaluating.
            let state = region
                .chunks
                .block(pos)
                .map(BlockState)
                .unwrap_or(BlockState(blocks::AIR));
            let Some(table_name) = mc_bamboo_data::loot::block_loot_table(state.block().name)
            else {
                return Err(fail_with(
                    "commands.drop.no_loot_table.block",
                    [state.block().name.into()],
                ));
            };
            let table = region
                .global
                .data
                .loot
                .table(table_name)
                .map_err(|_| fail("command.failed"))?;
            let mut params = LootParams::new(0.0).with_origin(Position::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            ));
            params.block_state = Some(state);
            params.block_entity = crate::block_drops::collect_from_region(region, pos);
            params.level = Some(&level);
            table
                .get_random_items_with_seed(&params, 0, Some(sequences), fallback)
                .map_err(|_| fail("command.failed"))
        }
        Source::Kill | Source::Fish => unreachable!("need_entity 已经挡住"),
    }
}

fn distribute_container(
    region: &mut Region,
    pos: BlockPos,
    stacks: &[LootStack],
    slots: Option<(i32, usize)>,
    delivered: &mut Delivered,
) -> Result<(), CommandFail> {
    if let Some((start, count)) = slots {
        use super::slots::{BlockRole, container_at, set_block_slot};
        let kind = container_at(region, pos, BlockRole::Target)?;
        let size = kind.slots() as i32;
        if !(0..size).contains(&start) {
            return Err(fail_with(
                "commands.item.target.no_such_slot",
                [start.into()],
            ));
        }
        for offset in 0..count.min((size - start) as usize) {
            let stack = stacks
                .get(offset)
                .map_or_else(ItemStack::empty, crate::loot_stacks::loot_stack);
            if set_block_slot(region, pos, start + offset as i32, stack, true) {
                delivered.track(offset);
            }
        }
        return Ok(());
    }
    let state = region
        .chunks
        .block(pos)
        .map(BlockState)
        .and_then(kind_of)
        .ok_or_else(|| fail("command.failed"))?;
    crate::container::forget_loot_table(region, pos);
    let entry = crate::container::entry_in(&mut region.containers, pos, state);
    for (offset, (slot, stack)) in entry.slots.iter_mut().zip(stacks).enumerate() {
        *slot = crate::loot_stacks::loot_stack(stack);
        delivered.track(offset);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use uuid::Uuid;

    use crate::{
        command::{self, commands},
        global::Global,
        inbound::PlayerId,
        player::Player,
        region::Region,
    };

    fn world() -> (Global, Region, PlayerId) {
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            Uuid::from_u128(1),
            "Kitten".to_owned(),
            GameMode::Creative,
            ClientInformation::default(),
            mc_bamboo_core::Vec3::new(8.5, -59.0, 8.5),
        );
        player.permission_level = 2;
        player.is_op = true;
        region.insert_player(player);
        (Global::default(), region, id)
    }

    #[test]
    fn give_from_a_loot_table_adds_items() {
        let (mut global, mut region, id) = world();
        let before: i32 = region.players[&id]
            .inventory
            .slots
            .iter()
            .map(|stack| stack.count)
            .sum();
        command::on_command(
            &mut global,
            &mut region,
            id,
            "loot give Kitten loot minecraft:blocks/diamond_ore",
            None,
        );
        let after: i32 = region.players[&id]
            .inventory
            .slots
            .iter()
            .map(|stack| stack.count)
            .sum();
        assert!(
            after > before,
            "loot give 应该产出物品: {before} -> {after}"
        );
    }

    #[test]
    fn mine_uses_the_blocks_drop_table() {
        let (mut global, mut region, id) = world();
        let y = mc_bamboo_world::flat::surface_y();
        command::on_command(
            &mut global,
            &mut region,
            id,
            &format!("loot give Kitten mine 2 {} 2", y - 1),
            None,
        );
        let after: i32 = region.players[&id]
            .inventory
            .slots
            .iter()
            .map(|stack| stack.count)
            .sum();
        assert!(after > 0);
    }

    #[test]
    fn spawn_creates_ground_items_at_the_requested_position() {
        let (mut global, mut region, id) = world();
        let before = region.entities.iter().count();
        command::on_command(
            &mut global,
            &mut region,
            id,
            "loot spawn 4 -59 6 loot minecraft:blocks/diamond_ore",
            None,
        );
        let items: Vec<_> = region
            .entities
            .iter()
            .filter(|entity| matches!(entity.kind, mc_bamboo_blocks::entity::EntityKind::Item(_)))
            .collect::<Vec<_>>();
        assert_eq!(items.len(), before + 1, "spawn 应该生成一件物品实体");
        let item = &items[0];
        // `Vec3Argument.vec3()` 把整数坐标居中到方块中心。
        assert_eq!(item.position, mc_bamboo_core::Vec3::new(4.5, -59.0, 6.5));
        match &item.kind {
            mc_bamboo_blocks::entity::EntityKind::Item(ground) => {
                assert_eq!(ground.pickup_delay, 10);
                assert!(!ground.stack.is_empty());
            }
            _ => panic!("不是物品实体"),
        }
        assert!(
            region.players[&id]
                .inventory
                .slots
                .iter()
                .all(|stack| stack.is_empty())
        );
    }

    #[test]
    fn unsupported_sources_return_a_failure_without_changing_the_inventory() {
        let (mut global, mut region, id) = world();
        for text in [
            "loot give Kitten kill Kitten",
            "loot give Kitten fish minecraft:gameplay/fishing 8 -59 8",
        ] {
            command::on_command(&mut global, &mut region, id, text, None);
        }
        assert!(
            region.players[&id]
                .inventory
                .slots
                .iter()
                .all(|stack| stack.is_empty())
        );
        assert_eq!(region.entities.iter().count(), 0);
    }

    #[test]
    fn replace_entity_writes_through_the_slot_provider() {
        let (mut global, mut region, id) = world();
        command::on_command(
            &mut global,
            &mut region,
            id,
            "loot replace entity Kitten weapon.mainhand loot minecraft:blocks/stone",
            None,
        );
        assert_eq!(
            region.players[&id]
                .inventory
                .held(mc_bamboo_core::Hand::Main)
                .item,
            mc_bamboo_data::items::COBBLESTONE
        );
    }

    #[test]
    fn slot_names_follow_the_official_slot_ranges() {
        let (graph, _) = crate::command::test_commands();
        for text in [
            "loot replace entity Kitten weapon.mainhand loot minecraft:blocks/stone",
            "loot replace entity Kitten armor.head loot minecraft:blocks/stone",
            "loot replace entity Kitten container.5 loot minecraft:blocks/stone",
            "loot replace entity Kitten hotbar.3 loot minecraft:blocks/stone",
            "loot replace entity Kitten inventory.2 loot minecraft:blocks/stone",
            "loot replace block 8 -59 8 enderchest.1 loot minecraft:blocks/stone",
            "loot replace block 8 -59 8 horse.5 loot minecraft:blocks/stone",
            "loot replace block 8 -59 8 player.crafting.2 loot minecraft:blocks/stone",
            "loot replace block 8 -59 8 contents loot minecraft:blocks/stone",
        ] {
            assert!(graph.parse(text, 2).is_ok(), "{text}");
        }
        // 直接用槽位解析函数核对几个官方数字。
        let cases = [
            ("weapon.mainhand", 98),
            ("weapon.offhand", 99),
            ("armor.head", 103),
            ("armor.feet", 100),
            ("container.5", 5),
            ("inventory.2", 11),
            ("enderchest.1", 201),
            ("player.crafting.2", 502),
            ("saddle", 106),
        ];
        for (name, expected) in cases {
            let mut parsed = graph
                .parse(
                    &format!("loot replace entity Kitten {name} loot minecraft:blocks/stone"),
                    2,
                )
                .unwrap();
            let _ = parsed.arguments.iter_mut();
            assert!(
                matches!(super::slot_index(&parsed), Ok(index) if index == expected),
                "slot {name}"
            );
        }
    }

    #[test]
    fn tree_and_permission_follow_the_report() {
        assert!(
            commands()
                .graph
                .parse("loot give Kitten loot minecraft:blocks/stone", 2)
                .is_ok()
        );
        assert!(
            commands()
                .graph
                .parse("loot give Kitten loot minecraft:blocks/stone", 0)
                .is_err()
        );
        assert!(
            commands()
                .graph
                .parse("loot insert 8 -59 8 mine 8 -59 8 mainhand", 2)
                .is_ok()
        );
        assert!(
            commands()
                .graph
                .parse(
                    "loot replace block 8 -59 8 container.0 2 loot minecraft:blocks/stone",
                    2
                )
                .is_ok()
        );
        assert!(
            commands()
                .graph
                .parse("loot spawn 8 -59 8 kill Kitten", 2)
                .is_ok()
        );
    }
}
