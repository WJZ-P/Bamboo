//! 方块空手右键（`useWithoutItem`）成功时记的 `custom` 统计。
//!
//! 官方把这类统计直接写在各方块的 `useWithoutItem` 里，紧跟 `player.openMenu`：
//! 只要服务端走到了这一步就 `awardStat`，不依赖菜单是否真的打开。Bamboo 的
//! `Outcome.used_without_item` 正好标出「主手空手、走 `useWithoutItem` 且结果消耗动作」
//! 这一次交互，所以调用方拿到方块状态后在这里查表即可。表里只放官方在
//! `useWithoutItem` 里无条件记的方块；附魔台 / 合成器打开菜单不记统计，炼药锅、
//! 讲台、营火、花盆、钟、唱片机、靶子、蛋糕吃等统计走的是 `useItemOn` 或射箭，
//! 都不在这条路径上。
//!
//! The `custom` stats vanilla awards on a successful empty-hand block use
//! (`useWithoutItem`). Each such stat is written in the block's `useWithoutItem`,
//! right after `player.openMenu`: reaching that step on the server awards it,
//! regardless of whether a menu actually opened. Bamboo's
//! `Outcome.used_without_item` marks exactly one such interaction (main hand,
//! `useWithoutItem`, consuming result), so the caller looks the block up here.
//! The table holds only blocks vanilla awards unconditionally in `useWithoutItem`;
//! opening an enchanting table or crafter awards nothing, and cauldrons,
//! lecterns, campfires, flower pots, bells, jukeboxes, targets and cake eating
//! award through `useItemOn` or a projectile, not this path.

use mc_bamboo_blocks::BlockState;
use mc_bamboo_data::{blocks, registries::custom_stat};

use crate::{inbound::PlayerId, item_use_stats, region::Region};

/// 方块状态 ID 到官方 `Stats` 常量的定长表；两个 ID 都由生成器从官方导出。
///
/// Fixed table from a block state id to an official `Stats` constant; both ids
/// come from the generator's export of the vanilla registries.
const USE_WITHOUT_ITEM_AWARDS: &[(u32, i32)] = &[
    (
        blocks::CRAFTING_TABLE,
        custom_stat::INTERACT_WITH_CRAFTING_TABLE,
    ),
    (blocks::FURNACE, custom_stat::INTERACT_WITH_FURNACE),
    (
        blocks::BLAST_FURNACE,
        custom_stat::INTERACT_WITH_BLAST_FURNACE,
    ),
    (blocks::SMOKER, custom_stat::INTERACT_WITH_SMOKER),
    (
        blocks::BREWING_STAND,
        custom_stat::INTERACT_WITH_BREWINGSTAND,
    ),
    (
        blocks::STONECUTTER,
        custom_stat::INTERACT_WITH_STONECUTTER,
    ),
    (
        blocks::SMITHING_TABLE,
        custom_stat::INTERACT_WITH_SMITHING_TABLE,
    ),
    (blocks::LOOM, custom_stat::INTERACT_WITH_LOOM),
    (blocks::GRINDSTONE, custom_stat::INTERACT_WITH_GRINDSTONE),
    (blocks::ANVIL, custom_stat::INTERACT_WITH_ANVIL),
    (blocks::CHIPPED_ANVIL, custom_stat::INTERACT_WITH_ANVIL),
    (blocks::DAMAGED_ANVIL, custom_stat::INTERACT_WITH_ANVIL),
    (
        blocks::CARTOGRAPHY_TABLE,
        custom_stat::INTERACT_WITH_CARTOGRAPHY_TABLE,
    ),
    (blocks::BEACON, custom_stat::INTERACT_WITH_BEACON),
    // 音符盒空手右键是调音，记 `TUNE_NOTEBLOCK`；左键 `attack` 才记 `PLAY_NOTEBLOCK`。
    // Empty-hand right click on a note block tunes it (`TUNE_NOTEBLOCK`); the
    // left-click `attack` awards `PLAY_NOTEBLOCK` instead.
    (blocks::NOTE_BLOCK, custom_stat::TUNE_NOTEBLOCK),
];

/// 这次空手交互该记哪一项 `custom` 统计，方块不在表里时是 `None`。
///
/// Which `custom` stat this empty-hand use awards, or `None` for a block
/// outside the table.
fn stat_for_use_without_item(state: u32) -> Option<i32> {
    let id = BlockState(state).block_id();
    USE_WITHOUT_ITEM_AWARDS
        .iter()
        .find(|(block, _)| BlockState(*block).block_id() == id)
        .map(|(_, stat)| *stat)
}

/// 官方 `useWithoutItem` 里的 `player.awardStat(Stats.X)`：只记这一项，加 1。
///
/// The `player.awardStat(Stats.X)` inside vanilla `useWithoutItem`: one award
/// of one stat.
pub(crate) fn award(region: &mut Region, id: PlayerId, state: u32) {
    if let Some(stat) = stat_for_use_without_item(state) {
        item_use_stats::award_custom(region, id, stat, 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_workstation_maps_to_its_official_stat() {
        let cases = [
            (
                blocks::CRAFTING_TABLE,
                custom_stat::INTERACT_WITH_CRAFTING_TABLE,
            ),
            (blocks::FURNACE, custom_stat::INTERACT_WITH_FURNACE),
            (
                blocks::BLAST_FURNACE,
                custom_stat::INTERACT_WITH_BLAST_FURNACE,
            ),
            (blocks::SMOKER, custom_stat::INTERACT_WITH_SMOKER),
            (
                blocks::BREWING_STAND,
                custom_stat::INTERACT_WITH_BREWINGSTAND,
            ),
            (
                blocks::STONECUTTER,
                custom_stat::INTERACT_WITH_STONECUTTER,
            ),
            (
                blocks::SMITHING_TABLE,
                custom_stat::INTERACT_WITH_SMITHING_TABLE,
            ),
            (blocks::LOOM, custom_stat::INTERACT_WITH_LOOM),
            (blocks::GRINDSTONE, custom_stat::INTERACT_WITH_GRINDSTONE),
            (blocks::ANVIL, custom_stat::INTERACT_WITH_ANVIL),
            (blocks::CHIPPED_ANVIL, custom_stat::INTERACT_WITH_ANVIL),
            (blocks::DAMAGED_ANVIL, custom_stat::INTERACT_WITH_ANVIL),
            (
                blocks::CARTOGRAPHY_TABLE,
                custom_stat::INTERACT_WITH_CARTOGRAPHY_TABLE,
            ),
            (blocks::BEACON, custom_stat::INTERACT_WITH_BEACON),
            (blocks::NOTE_BLOCK, custom_stat::TUNE_NOTEBLOCK),
        ];
        for (block, stat) in cases {
            assert_eq!(stat_for_use_without_item(block), Some(stat));
        }
    }

    #[test]
    fn blocks_that_award_on_a_different_path_are_not_in_the_table() {
        // 附魔台和合成器打开菜单不记统计；音符盒的 PLAY、蛋糕吃、容器开合都走别的路径。
        // Enchanting tables and crafters award nothing; PLAY_NOTEBLOCK, cake
        // eating and container opening use other paths.
        for block in [
            blocks::ENCHANTING_TABLE,
            blocks::CAKE,
            blocks::CHEST,
            blocks::BARREL,
            blocks::ENDER_CHEST,
            blocks::HOPPER,
            blocks::DISPENSER,
            blocks::DROPPER,
        ] {
            assert_eq!(stat_for_use_without_item(block), None);
        }
        assert_eq!(stat_for_use_without_item(blocks::STONE), None);
    }
}
