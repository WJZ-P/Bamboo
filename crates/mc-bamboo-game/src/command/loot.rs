//! `/loot`：用战利品表产出物品并分发到目标。
//!
//! 目标 `give`、`insert`、`replace`、`spawn` 和来源 `loot`、`mine`、`kill`、`fish` 都已接上。
//!
//! 战利品表求值读写全世界一份的按名随机序列（`Global.random_sequences`），所以 `/loot`
//! 是全局类命令（岛的实施计划 3.3「岛的随机源」第 2 条、4.4），在主控上执行。
//!
//! Targets `give`, `insert`, `replace` and `spawn` and sources `loot`, `mine`, `kill` and
//! `fish` are all wired.
//!
//! Loot tables read and advance the world's one set of named random
//! sequences (`Global.random_sequences`), so `/loot` is a global command
//! (island plan 3.3 item 2, 4.4) that runs on the master.

use std::sync::Arc;

use mc_bamboo_blocks::{
    BlockState, World,
    entity::{Entity, EntityKind, KindPublic},
};
use mc_bamboo_command::{NodeKind, ParsedCommand, Value};
use mc_bamboo_core::{BlockPos, Hand, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_loot::{LootParams, LootStack, LootTable, Position};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::EquipmentSlot,
    text::{Component, TranslateArg},
};

use crate::command::CommandWorld;
use crate::{
    command::{
        blocks::{block_position, loaded_block},
        command_world::Dims,
        feedback::{self, CommandFail, fail, fail_with},
        players, predicate_view, select, source,
    },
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

fn loot_command(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    request: Request,
) -> Result<(), CommandFail> {
    let command_source = source::of(region, id);
    let target_position = parsed
        .get("targetPos")
        .and_then(Value::as_block_pos)
        .map(|coords| block_position(coords, command_source));
    let drop_position = match parsed.get("targetPos").and_then(Value::as_vec3) {
        Some(coords) => source::position(coords, command_source),
        None => command_source.position,
    };
    // `mine` 先按官方顺序把坐标、工具和表都取好（哪一步报错就停在哪一步），再走
    // `BeehiveBlock.getDrops` 放蜂这一步，最后才收集方块实体、掷表。
    // `mine` resolves the position, tool and table in vanilla order first (stopping at the
    // first failure), then runs the bee release of `BeehiveBlock.getDrops`, and only then
    // collects the block entity and rolls the table.
    let mine = match request.source {
        Source::Mine => {
            let inputs = mine_inputs(region, parsed, command_source)?;
            release_bees_for_blast_source(region, id, &inputs, command_source);
            Some(inputs)
        }
        _ => None,
    };
    let (stacks, name) = evaluate(
        region,
        id,
        &global.random_sequences,
        parsed,
        &request,
        command_source,
        mine,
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
            distribute_container(region.ground_mut(pos), pos, &stacks, slots, &mut delivered)?;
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
            let region = region.ground_mut(BlockPos::containing(drop_position));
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
    let key = match (&name, only.is_some()) {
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

/// 求出掉落，连同反馈里要报的表名（只有 `mine` 报，官方 `RESPONSE_WITH_LOOT_TABLE`）。
///
/// 参数的取值顺序照官方各来源的 lambda：先表、再坐标（`getLoadedBlockPos`）、最后工具，
/// 哪一步报错就停在哪一步。
///
/// Rolls the drops, with the table name the feedback reports (only `mine` does, vanilla
/// `RESPONSE_WITH_LOOT_TABLE`). Arguments resolve in the order of each vanilla source
/// lambda: the table, then the position (`getLoadedBlockPos`), then the tool; the first
/// failure stops there.
fn evaluate(
    region: &CommandWorld<'_>,
    id: PlayerId,
    sequences: &mc_bamboo_loot::RandomSequences,
    parsed: &ParsedCommand,
    request: &Request,
    command_source: source::Source,
    mine: Option<MineInputs>,
) -> Result<(Vec<LootStack>, Option<String>), CommandFail> {
    let sight = region.sight(region.current());
    let fallback = sight.hat.random.source();
    let level = predicate_view::CommandLevel::over(sight).with_source(
        command_source
            .entity
            .map_or(sight.hat, |entity| region.holder(entity)),
    );
    // 三个来源都把来源实体放进 `THIS_ENTITY`（`withOptionalParameter`，没有实体就不放）。
    // All three sources put the source entity into `THIS_ENTITY` (optional, left out
    // without an entity).
    let this_entity = command_source
        .entity
        .and_then(|entity| predicate_view::entity_view(sight, entity, 0));
    let roll = |table: &LootTable, params: &LootParams<'_>| {
        table
            .get_random_items_with_seed(params, 0, Some(sequences), fallback)
            .map_err(|_| fail("command.failed"))
    };
    match request.source {
        Source::Loot => {
            // 官方 `dropChestLoot`：`ORIGIN` 是来源的精确位置（不是方块坐标），
            // `LootContextParamSets.CHEST`。
            // Vanilla `dropChestLoot`: `ORIGIN` is the source's exact position (not a
            // block position), `LootContextParamSets.CHEST`.
            let table = loot_table(region, parsed)?;
            let origin = command_source.position;
            let mut params =
                LootParams::new(0.0).with_origin(Position::new(origin.x, origin.y, origin.z));
            params.level = Some(&level);
            params.this_entity = this_entity;
            Ok((roll(&table, &params)?, None))
        }
        Source::Fish => {
            // 官方 `dropFishingLoot`：`ORIGIN` 是方块中心，`TOOL` 是给的工具，
            // `LootContextParamSets.FISHING`；反馈不带表名。
            // Vanilla `dropFishingLoot`: `ORIGIN` is the block centre and `TOOL` the given
            // tool, `LootContextParamSets.FISHING`; the feedback has no table name.
            let table = loot_table(region, parsed)?;
            let pos = loaded_pos(region, parsed, command_source)?;
            let tool = tool(region, parsed, command_source)?;
            let mut params = LootParams::new(0.0).with_origin(block_centre(pos));
            params.level = Some(&level);
            params.tool = Some(crate::loot_stacks::from_item(&tool));
            params.this_entity = this_entity;
            Ok((roll(&table, &params)?, None))
        }
        Source::Mine => {
            // 官方 `dropBlockLoot`：`ORIGIN` 是方块中心，再放 `BLOCK_STATE`、`BLOCK_ENTITY`、
            // `THIS_ENTITY` 和 `TOOL`，然后 `BlockState.getDrops`（方块类的覆写先加动态掉落）。
            // Vanilla `dropBlockLoot`: `ORIGIN` is the block centre, then `BLOCK_STATE`,
            // `BLOCK_ENTITY`, `THIS_ENTITY` and `TOOL`, then `BlockState.getDrops` (block
            // class overrides add their dynamic drops first).
            let MineInputs {
                pos,
                state,
                tool,
                table_name,
                table,
            } = mine.ok_or_else(|| fail("command.failed"))?;
            let mut params = LootParams::new(0.0).with_origin(block_centre(pos));
            params.block_state = Some(state);
            params.block_entity = crate::block_drops::collect_from_region(sight.under(pos), pos);
            params.this_entity = this_entity;
            params.tool = Some(crate::loot_stacks::from_item(&tool));
            params.level = Some(&level);
            mc_bamboo_loot::add_block_dynamic_drops(&mut params);
            Ok((roll(&table, &params)?, Some(table_name.to_owned())))
        }
        Source::Kill => {
            // 官方 `dropKillLoot`：目标没有掉落表报 `no_loot_table.entity`（参数是显示名）；
            // 来源是玩家时放 `LAST_DAMAGE_PLAYER`，伤害来源是 `magic`，直接和间接攻击者都是
            // 来源实体，`THIS_ENTITY` 是目标，`ORIGIN` 是来源位置；`getRandomItems(params)`
            // 不带种子。
            // Vanilla `dropKillLoot`: a target without a loot table fails with
            // `no_loot_table.entity` (its display name); a player source becomes
            // `LAST_DAMAGE_PLAYER`, the damage source is `magic`, both attackers are the
            // source entity, `THIS_ENTITY` is the target and `ORIGIN` the source position;
            // `getRandomItems(params)` takes no seed.
            let selector = parsed
                .get("target")
                .and_then(Value::as_entity)
                .ok_or_else(|| fail("command.failed"))?;
            let target = select::one_target(region, id, source::level(region, id), selector)?;
            let Some(table_name) = entity_loot_table(region, target) else {
                // 玩家总有表，走到这里的都是非玩家实体：`Entity.getDisplayName()`。
                // Players always have a table, so only world entities get here:
                // `Entity.getDisplayName()`.
                let holder = region.holder(target);
                let name = match target {
                    select::Target::World(uid) => holder.entities.public_at(uid).map(|public| {
                        crate::vehicle_display_name::summoned(&region.global.scoreboard, public)
                    }),
                    select::Target::Player(_) => None,
                }
                .unwrap_or_else(|| Component::text(""));
                return Err(fail_with(
                    "commands.drop.no_loot_table.entity",
                    [name.into()],
                ));
            };
            let table = match region.global.data.loot.table(&table_name) {
                Ok(table) => table,
                // 官方 `ReloadableServerRegistries$Holder.getLootTable`：未知表（如 `minecraft:empty`
                // 或 `minecraft:`）返回 `LootTable.EMPTY`，掉 0 件并正常成功。
                // Vanilla `ReloadableServerRegistries$Holder.getLootTable` returns `LootTable.EMPTY`
                // for unknown keys (such as `minecraft:empty` or `minecraft:`), yielding zero drops.
                Err(mc_bamboo_loot::LootError::UnknownTable(_)) => {
                    return Ok((Vec::new(), Some(table_name)));
                }
                Err(_) => return Err(fail("command.failed")),
            };
            let origin = command_source.position;
            let mut params =
                LootParams::new(0.0).with_origin(Position::new(origin.x, origin.y, origin.z));
            params.level = Some(&level);
            if matches!(command_source.entity, Some(select::Target::Player(_))) {
                params.last_damage_player = this_entity.clone();
            }
            params.damage_source = Some(mc_bamboo_loot::DamageSourceView {
                damage_type: mc_bamboo_data::damage_type_id("minecraft:magic").unwrap_or_default(),
                direct_entity: None,
                source_entity: None,
                is_direct: true,
            });
            params.direct_attacking_entity = this_entity.clone();
            params.attacking_entity = this_entity;
            params.this_entity = predicate_view::entity_view(sight, target, 0);
            Ok((roll(&table, &params)?, Some(table_name)))
        }
    }
}

/// `mine` 来源先取好的东西：坐标（`getLoadedBlockPos`）、方块、工具，以及方块的掉落表
/// （没有就报可译方块名）。
///
/// What the `mine` source resolves first: the position (`getLoadedBlockPos`), the block,
/// the tool and the block's loot table (failing with the translatable block name
/// without one).
struct MineInputs {
    pos: BlockPos,
    state: BlockState,
    tool: ItemStack,
    table_name: &'static str,
    table: Arc<LootTable>,
}

fn mine_inputs(
    region: &CommandWorld<'_>,
    parsed: &ParsedCommand,
    command_source: source::Source,
) -> Result<MineInputs, CommandFail> {
    let pos = loaded_pos(region, parsed, command_source)?;
    let tool = tool(region, parsed, command_source)?;
    let state = region
        .ground(region.current(), pos)
        .chunks
        .block(pos)
        .map(BlockState)
        .unwrap_or(BlockState(blocks::AIR));
    let Some(table_name) = mc_bamboo_data::loot::block_loot_table(state.block().name) else {
        return Err(fail_with(
            "commands.drop.no_loot_table.block",
            [block_name(state).into()],
        ));
    };
    let table = region
        .global
        .data
        .loot
        .table(table_name)
        .map_err(|_| fail("command.failed"))?;
    Ok(MineInputs {
        pos,
        state,
        tool,
        table_name,
        table,
    })
}

/// `BeehiveBlock.getDrops`：`THIS_ENTITY` 是点燃的 TNT、苦力怕、凋灵骷髅头、凋灵或 TNT 矿车，
/// 方块实体又是蜂巢时，掷表之前先 `emptyAllLivingFromHive(null, state, EMERGENCY)`。
/// `/loot … mine` 的 `THIS_ENTITY` 是命令来源实体。
///
/// `BeehiveBlock.getDrops`: when `THIS_ENTITY` is a primed TNT, creeper, wither skull,
/// wither or TNT minecart and the block entity is a hive, it first runs
/// `emptyAllLivingFromHive(null, state, EMERGENCY)`. For `/loot … mine` `THIS_ENTITY`
/// is the command source entity.
fn release_bees_for_blast_source(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    inputs: &MineInputs,
    command_source: source::Source,
) {
    use mc_bamboo_blocks::behaviour::machines::beehive_entity::{
        BeehiveEntity, ReleaseStatus, is_blast_source,
    };
    let Some(source_entity @ select::Target::World(uid)) = command_source.entity else {
        return;
    };
    let blast = region
        .holder(source_entity)
        .entities
        .public_at(uid)
        .is_some_and(|public| is_blast_source(public.kind.entity_type()));
    let state = inputs.state;
    if !blast || !(state.is(blocks::BEEHIVE) || state.is(blocks::BEE_NEST)) {
        return;
    }
    let region = region.ground_mut(inputs.pos);
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        let _ = world.with_block_entity::<BeehiveEntity, _>(inputs.pos, |hive, world| {
            hive.release_all(world, state, ReleaseStatus::Emergency, None);
        });
        world.into_effects()
    };
    crate::interaction::send_effects(region, Some(id), &effects);
}

/// 官方 `Entity.getLootTable()`：生物先看 `DeathLootTable`，否则是类型缺省的
/// `entities/<名字>`；`EntityType.Builder.noLootTable()` 的类型没有表。
///
/// Vanilla `Entity.getLootTable()`: a mob's `DeathLootTable` first, otherwise the type's
/// default `entities/<name>`; types built with `EntityType.Builder.noLootTable()` have none.
fn entity_loot_table(region: &CommandWorld<'_>, target: select::Target) -> Option<String> {
    let entity_type = match target {
        select::Target::Player(_) => mc_bamboo_data::registries::entity_type::PLAYER,
        select::Target::World(uid) => {
            let entities = &region.holder(target).entities;
            let public = entities.public_at(uid)?;
            // `DeathLootTable` 读档时已规范化并存在 `Mob.loot_table`，只有生物才取整个实体。
            // `DeathLootTable` is parsed on load into `Mob.loot_table`; only mobs fetch the full entity.
            if matches!(public.kind, KindPublic::Mob(_))
                && let Some(entity) = entities.get(uid)
                && let EntityKind::Mob(mob) = &entity.kind
                && let Some(table) = mob.loot_table.as_deref()
            {
                return Some(table.to_owned());
            }
            public.kind.entity_type()
        }
    };
    let name = mc_bamboo_data::registries::entity_type::NAMES.get(entity_type as usize)?;
    let path = name.strip_prefix("minecraft:").unwrap_or(name);
    if NO_LOOT_TABLE.binary_search(&path).is_ok() {
        return None;
    }
    Some(format!("minecraft:entities/{path}"))
}

/// `EntityTypes` 里调了 `EntityType.Builder.noLootTable()` 的类型（26.3 字节码，按字母排）。
///
/// The types `EntityTypes` builds with `EntityType.Builder.noLootTable()` (26.3 bytecode,
/// sorted).
const NO_LOOT_TABLE: &[&str] = &[
    "acacia_boat",
    "acacia_chest_boat",
    "area_effect_cloud",
    "arrow",
    "bamboo_chest_raft",
    "bamboo_raft",
    "birch_boat",
    "birch_chest_boat",
    "block_display",
    "breeze_wind_charge",
    "cherry_boat",
    "cherry_chest_boat",
    "chest_minecart",
    "command_block_minecart",
    "cushion",
    "dark_oak_boat",
    "dark_oak_chest_boat",
    "dragon_fireball",
    "egg",
    "end_crystal",
    "ender_pearl",
    "evoker_fangs",
    "experience_bottle",
    "experience_orb",
    "eye_of_ender",
    "falling_block",
    "fireball",
    "firework_rocket",
    "fishing_bobber",
    "furnace_minecart",
    "glow_item_frame",
    "hopper_minecart",
    "interaction",
    "item",
    "item_display",
    "item_frame",
    "jungle_boat",
    "jungle_chest_boat",
    "leash_knot",
    "lightning_bolt",
    "lingering_potion",
    "llama_spit",
    "mangrove_boat",
    "mangrove_chest_boat",
    "marker",
    "minecart",
    "oak_boat",
    "oak_chest_boat",
    "ominous_item_spawner",
    "painting",
    "pale_oak_boat",
    "pale_oak_chest_boat",
    "poplar_boat",
    "poplar_chest_boat",
    "shulker_bullet",
    "small_fireball",
    "snowball",
    "spawner_minecart",
    "spectral_arrow",
    "splash_potion",
    "spruce_boat",
    "spruce_chest_boat",
    "text_display",
    "tnt",
    "tnt_minecart",
    "trident",
    "wind_charge",
    "wither_skull",
];

/// `ResourceOrIdArgument.lootTable`：名字取世界当前那一代的表；内联值按
/// `LootTable.DIRECT_CODEC` 解码，里面按名字的引用同样看这一代。
///
/// `ResourceOrIdArgument.lootTable`: a name is the table of the world's current
/// generation; an inline value decodes as `LootTable.DIRECT_CODEC`, with its references
/// by name resolved in the same generation.
fn loot_table(region: &Region, parsed: &ParsedCommand) -> Result<Arc<LootTable>, CommandFail> {
    let data = &region.global.data.loot;
    match parsed.get("loot_table") {
        Some(Value::String(name)) => data.table(name).map_err(|_| fail("command.failed")),
        Some(Value::Nbt(tag)) => {
            let json = super::predicate_view::tag_to_json(tag, None);
            Ok(Arc::new(data.scope(|| LootTable::parse(&json)).map_err(
                |_| fail("argument.resource_or_id.failed_to_parse"),
            )?))
        }
        _ => Err(fail("command.failed")),
    }
}

/// `BlockPosArgument.getLoadedBlockPos(context, "pos")`。
fn loaded_pos(
    region: &CommandWorld<'_>,
    parsed: &ParsedCommand,
    command_source: source::Source,
) -> Result<BlockPos, CommandFail> {
    let coords = parsed
        .get("pos")
        .and_then(Value::as_block_pos)
        .ok_or_else(|| fail("command.failed"))?;
    let pos = block_position(coords, command_source);
    loaded_block(region.ground(region.current(), pos), pos)
}

/// `Vec3.atCenterOf(pos)`。
fn block_centre(pos: BlockPos) -> Position {
    Position::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.5,
        f64::from(pos.z) + 0.5,
    )
}

/// 官方 `Block.getName()`：`block.<命名空间>.<路径>` 的翻译组件。
///
/// Vanilla `Block.getName()`: the `block.<namespace>.<path>` translation.
fn block_name(state: BlockState) -> Component {
    let name = state.block().name;
    let (namespace, path) = name.split_once(':').unwrap_or(("minecraft", name));
    Component::translate(format!("block.{namespace}.{path}"), [])
}

/// `mine` / `fish` 后缀给的工具：没写是 `ItemStack.EMPTY`，`<tool>` 是
/// `ItemInput.createItemStack(1)`（堆叠上限和组件校验照常报错），`mainhand` / `offhand`
/// 是来源实体那只手里的物品（`getSourceHandItem`）。官方只把它放进 `TOOL`，不扣耐久。
///
/// The tool a `mine` / `fish` suffix gives: none is `ItemStack.EMPTY`, `<tool>` is
/// `ItemInput.createItemStack(1)` (stack limit and component checks fail as usual), and
/// `mainhand` / `offhand` is the item in that hand of the source entity
/// (`getSourceHandItem`). Vanilla only puts it into `TOOL` and never damages it.
fn tool(
    region: &CommandWorld<'_>,
    parsed: &ParsedCommand,
    command_source: source::Source,
) -> Result<ItemStack, CommandFail> {
    if let Some(item) = parsed.get("tool").and_then(Value::as_item) {
        return super::item::create_item_stack(item, 1).map(|(stack, _)| stack);
    }
    let hand = match &super::commands().graph.node(parsed.action).kind {
        NodeKind::Literal(name) if name == "mainhand" => Hand::Main,
        NodeKind::Literal(name) if name == "offhand" => Hand::Off,
        _ => return Ok(ItemStack::empty()),
    };
    source_hand_item(region, command_source, hand)
}

/// 官方 `getSourceHandItem`：`getEntityOrException`，不是 `LivingEntity` 报
/// `commands.drop.no_held_items`（参数是实体显示名），是就取 `getItemBySlot`。
///
/// Vanilla `getSourceHandItem`: `getEntityOrException`; a non-`LivingEntity` fails with
/// `commands.drop.no_held_items` (the entity's display name), otherwise `getItemBySlot`.
fn source_hand_item(
    region: &CommandWorld<'_>,
    command_source: source::Source,
    hand: Hand,
) -> Result<ItemStack, CommandFail> {
    let entity = source::entity_or_exception(command_source)?;
    let holder = region.holder(entity);
    match entity {
        select::Target::Player(id) => {
            if let Some(player) = holder.players.get(&id) {
                return Ok(player.inventory.held(hand).clone());
            }
        }
        select::Target::World(uid) => {
            if let Some(public) = holder.entities.public_at(uid)
                && let KindPublic::Mob(mob) = &public.kind
            {
                let slot = match hand {
                    Hand::Main => EquipmentSlot::MainHand,
                    Hand::Off => EquipmentSlot::OffHand,
                };
                return Ok(mob
                    .equipment
                    .iter()
                    .find(|(worn, _)| *worn == slot)
                    .map_or_else(ItemStack::empty, |(_, stack)| stack.clone()));
            }
        }
    }
    let name = source::display_name(region, entity).unwrap_or_else(|| Component::text(""));
    Err(fail_with("commands.drop.no_held_items", [name.into()]))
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
    // `blockDistribute`：每一堆照 `distributeToContainer` 从第 0 格往后找，能放（`canPlaceItem`）
    // 的空格整堆放下就停；同种物品的格（`canMergeItems`：没超过上限、物品和组件都相同）补到
    // 物品上限，满格也算放进去了。`getItem` 先解包战利品表。
    // `blockDistribute`: each stack runs `distributeToContainer` from slot 0: an empty slot that
    // accepts it (`canPlaceItem`) takes the whole stack and ends the search; a slot holding the
    // same item (`canMergeItems`: not over its limit, same item and components) is topped up to
    // the item limit, and even a full one counts as a placement. `getItem` unpacks the loot table.
    use super::slots::{BlockRole, block_items, container_at, set_block_slot};
    let size = container_at(region, pos, BlockRole::Target)?.slots() as i32;
    for (offset, loot) in stacks.iter().enumerate() {
        let mut stack = crate::loot_stacks::loot_stack(loot);
        let mut placed = false;
        for slot in 0..size {
            if stack.is_empty() {
                break;
            }
            let current = block_items(region, pos, &[slot], true, BlockRole::Target)?
                .remove(&slot)
                .unwrap_or_else(ItemStack::empty);
            if current.is_empty() {
                if set_block_slot(region, pos, slot, stack.clone(), true) {
                    placed = true;
                    break;
                }
                continue;
            }
            if current.count > current.max_stack_size()
                || !current.is_same_item_same_components(&stack)
            {
                continue;
            }
            let moved = stack
                .count
                .min(stack.max_stack_size() - current.count)
                .max(0);
            let mut grown = current;
            grown.count += moved;
            if set_block_slot(region, pos, slot, grown, true) {
                stack.count -= moved;
                placed = true;
            }
        }
        if placed {
            delivered.track(offset);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use uuid::Uuid;

    use crate::{
        command::{self, commands, test_support::Scene},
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
    fn the_kill_source_returns_a_failure_without_changing_the_inventory() {
        let (mut global, mut region, id) = world();
        command::on_command(
            &mut global,
            &mut region,
            id,
            "loot give Kitten kill Kitten",
            None,
        );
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

    fn scene() -> Scene {
        Scene::new(&[("Kitten", 2)])
    }

    fn held(scene: &Scene, hand: mc_bamboo_core::Hand) -> mc_bamboo_protocol::item::ItemStack {
        scene.region.players[&scene.id(0)]
            .inventory
            .held(hand)
            .clone()
    }

    /// 官方 `LootCommand` 的 `mine <pos> [<tool>|mainhand|offhand]`：工具整堆（带组件）放进
    /// `TOOL`，不写就是空栈；`mainhand` / `offhand` 取来源实体那只手，不扣耐久。
    ///
    /// Vanilla `LootCommand` `mine <pos> [<tool>|mainhand|offhand]`: the whole tool stack
    /// (components included) goes into `TOOL`, an empty stack without one; `mainhand` /
    /// `offhand` take that hand of the source entity and never damage it.
    #[test]
    fn mine_puts_the_whole_tool_into_the_loot_context() {
        let mut scene = scene();
        let y = mc_bamboo_world::flat::surface_y();
        scene.run(&format!("setblock 2 {y} 2 stone"));
        let mined = |scene: &mut Scene, suffix: &str| {
            scene.run(&format!("loot give @s mine 2 {y} 2{suffix}")).0
        };
        let single = |item: &str| {
            format!(
                "commands.drop.success.single_with_table(1, chat.square_brackets(block.minecraft.{item}), minecraft:blocks/stone)"
            )
        };
        assert_eq!(mined(&mut scene, ""), [single("cobblestone")]);
        assert_eq!(
            mined(&mut scene, " diamond_pickaxe[enchantments={silk_touch:1}]"),
            [single("stone")]
        );
        assert_eq!(
            mined(&mut scene, " diamond_pickaxe"),
            [single("cobblestone")]
        );
        scene.run("item replace entity @s weapon.mainhand with diamond_pickaxe[damage=5,enchantments={silk_touch:1}]");
        let before = held(&scene, mc_bamboo_core::Hand::Main);
        assert_eq!(mined(&mut scene, " mainhand"), [single("stone")]);
        assert_eq!(
            held(&scene, mc_bamboo_core::Hand::Main),
            before,
            "the tool is not damaged"
        );
        assert_eq!(mined(&mut scene, " offhand"), [single("cobblestone")]);
        scene.run(&format!("setblock 2 {y} 2 oak_leaves"));
        let (messages, result) = scene.run(&format!("loot give @s mine 2 {y} 2 shears"));
        assert_eq!(
            messages,
            [
                "commands.drop.success.single_with_table(1, chat.square_brackets(block.minecraft.oak_leaves), minecraft:blocks/oak_leaves)"
            ]
        );
        assert_eq!(result, Some(1));
    }

    /// `getLoadedBlockPos`、`getSourceHandItem` 和没有掉落表的方块照官方报错。
    ///
    /// `getLoadedBlockPos`, `getSourceHandItem` and blocks without a loot table fail like
    /// vanilla.
    #[test]
    fn mine_failures_follow_the_official_checks() {
        let mut scene = scene();
        let y = mc_bamboo_world::flat::surface_y();
        assert_eq!(
            scene.run(&format!("loot give @s mine 3 {} 3", y + 3)),
            (
                vec!["commands.drop.no_loot_table.block(block.minecraft.air)".to_owned()],
                None
            )
        );
        assert_eq!(
            scene.run("loot give @s mine 0 400 0 shears"),
            (vec!["argument.pos.outofworld".to_owned()], None)
        );
        // `createItemStack` 的组件校验：能叠又有耐久的物品不行。
        // The `createItemStack` component check: stackable and damageable does not work.
        let (messages, result) = scene.run(&format!(
            "loot give @s mine 2 {y} 2 stick[max_damage=3,max_stack_size=2]"
        ));
        assert_eq!(result, None);
        assert!(
            messages[0].starts_with("arguments.item.malformed("),
            "{messages:?}"
        );
        // 不是活体的来源没有手。
        // A non-living source has no hands.
        scene.run(&format!("summon minecart 4 {} 6", y + 1));
        let (_, result) = scene.run(&format!(
            "execute as @e[type=minecart] run loot give Kitten mine 2 {y} 2 mainhand"
        ));
        assert_eq!(result, None);
        assert!(
            region_items(&scene).is_empty(),
            "nothing is given: {:?}",
            region_items(&scene)
        );
    }

    fn region_items(scene: &Scene) -> Vec<i32> {
        scene.region.players[&scene.id(0)]
            .inventory
            .slots
            .iter()
            .filter(|stack| !stack.is_empty())
            .map(|stack| stack.item)
            .collect()
    }

    /// 官方 `dropFishingLoot`：`TOOL` 是给的工具，`THIS_ENTITY` 是来源，`ORIGIN` 是方块中心，
    /// 反馈不带表名。
    ///
    /// Vanilla `dropFishingLoot`: `TOOL` is the given tool, `THIS_ENTITY` the source and
    /// `ORIGIN` the block centre; the feedback carries no table name.
    #[test]
    fn fish_rolls_with_the_tool_the_source_and_the_block_centre() {
        let mut scene = scene();
        let table = "{pools:[{rolls:1,entries:[{type:\"minecraft:item\",name:\"minecraft:stick\",condition:{type:\"minecraft:all_of\",terms:[{type:\"minecraft:match_tool\",predicate:{items:\"minecraft:shears\"}},{type:\"minecraft:entity_properties\",entity:\"this\",predicate:{\"minecraft:entity_type\":\"minecraft:player\"}},{type:\"minecraft:location_check\",predicate:{position:{x:5.5,z:5.5}}}]}}]}]}";
        let y = mc_bamboo_world::flat::surface_y();
        let (messages, result) = scene.run(&format!("loot give @s fish {table} 5 {y} 5 shears"));
        assert_eq!(
            messages,
            ["commands.drop.success.single(1, chat.square_brackets(item.minecraft.stick))"]
        );
        assert_eq!(result, Some(1));
        let (messages, result) = scene.run(&format!("loot give @s fish {table} 5 {y} 5"));
        assert_eq!(messages, ["commands.drop.success.multiple(0)"]);
        assert_eq!(result, Some(0));
        scene.run("item replace entity @s weapon.offhand with shears");
        let (_, result) = scene.run(&format!("loot give @s fish {table} 5 {y} 5 offhand"));
        assert_eq!(result, Some(1));
    }

    /// 官方 `dropChestLoot`：`ORIGIN` 是来源的精确位置（不取整到方块），`THIS_ENTITY` 是来源。
    ///
    /// Vanilla `dropChestLoot`: `ORIGIN` is the source's exact position (not floored to a
    /// block) and `THIS_ENTITY` the source.
    #[test]
    fn a_table_source_sees_the_exact_source_position_and_entity() {
        let mut scene = scene();
        let (messages, result) = scene.run(
            "loot give @s loot {pools:[{rolls:1,entries:[{type:\"minecraft:item\",name:\"minecraft:stick\",condition:{type:\"minecraft:all_of\",terms:[{type:\"minecraft:entity_properties\",entity:\"this\",predicate:{\"minecraft:entity_type\":\"minecraft:player\"}},{type:\"minecraft:location_check\",predicate:{position:{x:8.5,z:8.5}}}]}}]}]}",
        );
        assert_eq!(
            messages,
            ["commands.drop.success.single(1, chat.square_brackets(item.minecraft.stick))"]
        );
        assert_eq!(result, Some(1));
    }

    #[test]
    fn loot_player_stat_reads_zero_then_the_current_count() {
        let mut scene = scene();
        let line = r#"loot give @s loot {pools:[{rolls:1,entries:[{type:"minecraft:item",name:"minecraft:stick",condition:{type:"minecraft:entity_properties",entity:"this",predicate:{"minecraft:type_specific/player":{stats:[{type:"minecraft:mined",stat:"minecraft:stone",value:0}]}}}}]}]}"#;
        assert_eq!(scene.run(line).1, Some(1));
        let stone =
            mc_bamboo_data::block_id_of_state(mc_bamboo_data::blocks::STONE).unwrap() as i32;
        let id = scene.id(0);
        scene
            .region
            .players
            .get_mut(&id)
            .unwrap()
            .item_use_stats
            .award(
                crate::stats::Stat::new(crate::stats::StatKind::Mined, stone),
                3,
            );
        assert_eq!(scene.run(line).1, Some(0));
        assert_eq!(scene.run(&line.replace("value:0", "value:3")).1, Some(1));
    }
}
