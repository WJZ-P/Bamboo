//! 进度完成时的奖励，官方 `AdvancementRewards.grant`。
//!
//! 经验、战利品表和配方解锁按官方顺序处理。
//! Experience, loot and recipe unlocks follow the reward order.

use crate::{inbound::PlayerId, region::Region};

/// 发一个进度的全部奖励。只在进度从「未完成」变「完成」的那一刻调用。
pub(crate) fn grant(region: &mut Region, player: PlayerId, index: usize) {
    grant_items(region, player, index);
    crate::advancements::announce(region, player, index);
}

fn grant_items(region: &mut Region, player: PlayerId, index: usize) {
    let tree = region.global.data.advancements.tree();
    let rewards = tree.nodes[index].advancement.rewards.clone();
    // 官方 `AdvancementRewards.grant` 的顺序：经验 → 战利品表 → 配方 → 函数。
    if rewards.experience != 0
        && let Some(target) = region.players.get_mut(&player)
    {
        // 官方 `AdvancementRewards.grant`：直接 `giveExperiencePoints`，不发包广播反馈。
        target.give_experience_points(rewards.experience);
    }
    // 官方 `AdvancementRewards.grant` 的战利品表奖励：用现有的
    // `LootTable::from_name` + `get_random_items_with_seed` 求值，产物走
    // `inventory::give_or_drop`。内置 26.3 定义里没有 loot 奖励，这条路径
    // 由命令 / 自定义数据包触发。
    for name in &rewards.loot {
        let Ok(table) = mc_bamboo_loot::LootTable::from_name(name) else {
            continue;
        };
        let Some(origin) = region.players.get(&player).map(|p| p.position()) else {
            return;
        };
        let mut params = mc_bamboo_loot::LootParams::new(0.0)
            .with_origin(mc_bamboo_loot::Position::new(origin.x, origin.y, origin.z));
        params.this_entity =
            crate::command::predicate_view::advancement_player_view(region, player, true);
        let level = crate::command::predicate_view::CommandLevel { region };
        params.level = Some(&level);
        let stacks = table.get_random_items_with_seed(
            &params,
            0,
            Some(&region.loot_sequences),
            region.random.source(),
        );
        if let Ok(stacks) = stacks {
            for stack in &stacks {
                crate::inventory::give_or_drop(
                    region,
                    player,
                    crate::loot_stacks::loot_stack(stack),
                );
            }
        }
    }
    // `AdvancementRewards.grant` → `ServerPlayer.awardRecipesByKey`：进配方书。
    // `AdvancementRewards.grant` → `ServerPlayer.awardRecipesByKey`: into the recipe book.
    if !rewards.recipes.is_empty() {
        crate::recipe_book::award_by_key(region, player, &rewards.recipes);
    }
}

/// 命令奖励沿用外层执行队列；独立调用把队列跑完再返回。
/// Reuse the outer command queue for a reward, draining a standalone call before it returns.
///
/// 跨岛操作需要全部目标；全岛可借的边界前，同刻的其他操作可能读到旧值。
/// Cross-island effects need all targets. Other work in the tick can observe old values
/// until every island can be borrowed.
pub(crate) fn grant_in(
    port: &mut crate::global_port::GlobalPort<'_>,
    world: &mut crate::command::CommandWorld<'_>,
    player: PlayerId,
    index: usize,
) {
    use crate::{
        command::source,
        datapack::{
            self,
            exec::{self, Bound, Callback},
        },
    };

    grant_items(world, player, index);
    let data = &world.global.data;
    if let Some(name) = &data.advancements.tree().nodes[index]
        .advancement
        .rewards
        .function
        && let Some(function) = data.functions.function(name)
        && let Ok(body) = function.instantiate(None)
    {
        let mut source = source::original(world, player);
        source.dim = Some(world.current());
        let sender = Bound {
            id: player,
            source,
            silent: true,
            permission: Some(datapack::DEFAULT_FUNCTION_PERMISSION),
        };
        exec::in_context(port, world, |_, _| {
            exec::queue_call(body, sender, Callback::EMPTY, false)
        });
    }
    crate::advancements::announce(world, player, index);
}
