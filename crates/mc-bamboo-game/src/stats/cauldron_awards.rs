//! 炼药锅交互（`useItemOn`）成功时记的 `custom` 统计和伴随的 `ITEM_USED`。
//!
//! 官方 `CauldronInteractions` 把统计直接写在每个交互 lambda 的服务端分支里：
//! 倒桶（`emptyBucket`）记 `FILL_CAULDRON`，舀桶（`fillBucket`）、倒/舀水瓶和玻璃瓶
//! 记 `USE_CAULDRON`，洗染料、旗帜、染色潜影盒分别记 `CLEAN_ARMOR` / `CLEAN_BANNER` /
//! `CLEAN_SHULKER_BOX`；倒桶、舀桶和瓶子的分支还额外记一次
//! `ITEM_USED.get(usedItem)`，洗东西的三个分支不记。Bamboo 的炼药锅行为在
//! `mc-bamboo-blocks` 里已经按官方成功条件建模（方块变化、`createFilledResult`、
//! 洗组件都逐项对拍过），这里只在游戏层按「这次是哪个交互」查表补统计，不改行为结果。
//!
//! The `custom` stats and the accompanying `ITEM_USED` that vanilla awards on a
//! successful cauldron `useItemOn`. `CauldronInteractions` writes them in each
//! interaction's server-side branch: pouring a filled bucket (`emptyBucket`)
//! awards `FILL_CAULDRON`; scooping a bucket (`fillBucket`) and pouring or
//! taking water/glass bottles award `USE_CAULDRON`; washing dye, banners and dyed
//! shulker boxes award `CLEAN_ARMOR` / `CLEAN_BANNER` / `CLEAN_SHULKER_BOX`.
//! The bucket and bottle branches also award `ITEM_USED.get(usedItem)`; the three
//! washing branches do not. Bamboo's cauldron behaviour is already modelled in
//! `mc-bamboo-blocks` against vanilla's success conditions (block changes,
//! `createFilledResult`, component washing), so this only looks up which stat the
//! interaction awards at the game layer, without changing any behaviour result.

use mc_bamboo_blocks::{BlockState, InteractionResult, Outcome};
use mc_bamboo_data::{BlockAncestor, items, registries::custom_stat, tags::item_tags};

use crate::{inbound::PlayerId, item_use_stats, region::Region};

/// 一次官方炼药锅交互记的统计：`custom` 项，以及是否同时记手持物品的 `ITEM_USED`。
///
/// What one vanilla cauldron interaction awards: the `custom` entry and whether
/// the held item's `ITEM_USED` is awarded alongside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CauldronAward {
    stat: i32,
    item_used: bool,
}

/// 官方 `CauldronInteractions` 的分派表，顺序照 `Dispatcher.get`（先查标签）。
/// 返回 `None` 的物品在这个交互里不记统计。
///
/// The dispatch table of vanilla `CauldronInteractions`, in `Dispatcher.get`
/// order (tags first). Items returning `None` award nothing here.
fn classify(item: i32) -> Option<CauldronAward> {
    const fn award(stat: i32, item_used: bool) -> Option<CauldronAward> {
        Some(CauldronAward { stat, item_used })
    }
    // WATER 表唯一的标签 `dyedItemIteration`，官方 `Dispatcher.get` 先查它。
    // The WATER map's only tag, `dyedItemIteration`, is checked first by `Dispatcher.get`.
    if mc_bamboo_blocks::state::item_is_tagged(item, item_tags::CAULDRON_CAN_REMOVE_DYE) {
        return award(custom_stat::CLEAN_ARMOR, false);
    }
    // `addDefaultInteractions` 的三种满桶倒进锅走 `emptyBucket`，记 FILL_CAULDRON。
    // `addDefaultInteractions`' filled buckets pour via `emptyBucket`: FILL_CAULDRON.
    if matches!(
        item,
        items::WATER_BUCKET | items::LAVA_BUCKET | items::POWDER_SNOW_BUCKET
    ) {
        return award(custom_stat::FILL_CAULDRON, true);
    }
    // 舀桶、倒/舀水瓶、玻璃瓶舀水：USE_CAULDRON。
    // Scooping a bucket, pouring/taking a water bottle, taking with a glass bottle: USE_CAULDRON.
    if matches!(item, items::BUCKET | items::POTION | items::GLASS_BOTTLE) {
        return award(custom_stat::USE_CAULDRON, true);
    }
    // 旗帜 `bannerInteraction`：CLEAN_BANNER，官方不记 ITEM_USED。
    // `bannerInteraction`: CLEAN_BANNER; vanilla awards no ITEM_USED here.
    if mc_bamboo_blocks::state::item_is_tagged(item, item_tags::BANNERS) {
        return award(custom_stat::CLEAN_BANNER, false);
    }
    // `Items.DYED_SHULKER_BOX`（不含普通潜影盒）`shulkerBoxInteraction`：CLEAN_SHULKER_BOX。
    // `Items.DYED_SHULKER_BOX` (not the plain box) `shulkerBoxInteraction`: CLEAN_SHULKER_BOX.
    if item != items::SHULKER_BOX
        && mc_bamboo_blocks::state::block_of_item(item).is_a(BlockAncestor::ShulkerBoxBlock)
    {
        return award(custom_stat::CLEAN_SHULKER_BOX, false);
    }
    None
}

/// 官方 `CauldronInteractions` 在每次成功交互的服务端分支里记统计。
///
/// 守卫照官方的成功条件，全部由 `mc-bamboo-blocks` 已经算好的 `Outcome` 提供：
/// 方块仍是炼药锅的一种、结果是 `SUCCESS`（`CONSUME` 是水下倒桶，官方不记）、
/// 这次交互记过 `item_exchange`（潜行时官方走物品的 `useOn` / 放置，不进这张表）。
///
/// Vanilla `CauldronInteractions` awards stats in each successful interaction's
/// server-side branch. The guards mirror vanilla's success conditions and all
/// come from the `Outcome` that `mc-bamboo-blocks` already computed: the block is
/// still one of the cauldrons, the result is `SUCCESS` (`CONSUME` is pouring a
/// bucket under water, which vanilla does not award), and the interaction
/// recorded an `item_exchange` (while sneaking vanilla routes to the item's
/// `useOn` / placement instead of this table).
pub(crate) fn award(
    region: &mut Region,
    id: PlayerId,
    outcome: &Outcome,
    held_item: i32,
    clicked_state: Option<u32>,
) {
    let Some(state) = clicked_state else {
        return;
    };
    // 交互前后都是 `AbstractCauldronBlock` 的后代（含倒空后变回的空锅）。
    // Before and after it is a descendant of `AbstractCauldronBlock`, including
    // the empty cauldron a scoop leaves behind.
    if !BlockState(state).is_a(BlockAncestor::AbstractCauldronBlock) {
        return;
    }
    if !matches!(
        outcome.result,
        InteractionResult::Success | InteractionResult::SuccessServer
    ) {
        return;
    }
    if outcome.item_exchange.is_none() {
        return;
    }
    let Some(found) = classify(held_item) else {
        return;
    };
    item_use_stats::award_custom(region, id, found.stat, 1);
    if found.item_used {
        item_use_stats::award(region, id, held_item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::blocks;

    #[test]
    fn every_official_branch_maps_to_its_stat_and_item_used_flag() {
        let cases = [
            (items::WATER_BUCKET, custom_stat::FILL_CAULDRON, true),
            (items::LAVA_BUCKET, custom_stat::FILL_CAULDRON, true),
            (items::POWDER_SNOW_BUCKET, custom_stat::FILL_CAULDRON, true),
            (items::BUCKET, custom_stat::USE_CAULDRON, true),
            (items::POTION, custom_stat::USE_CAULDRON, true),
            (items::GLASS_BOTTLE, custom_stat::USE_CAULDRON, true),
            (items::LEATHER_HELMET, custom_stat::CLEAN_ARMOR, false),
            (items::WHITE_BANNER, custom_stat::CLEAN_BANNER, false),
            (
                items::WHITE_SHULKER_BOX,
                custom_stat::CLEAN_SHULKER_BOX,
                false,
            ),
        ];
        for (item, stat, item_used) in cases {
            assert_eq!(
                classify(item),
                Some(CauldronAward { stat, item_used }),
                "item {item}"
            );
        }
    }

    #[test]
    fn washing_never_awards_item_used_but_buckets_and_bottles_do() {
        assert!(!classify(items::LEATHER_CHESTPLATE).unwrap().item_used);
        assert!(!classify(items::BLACK_BANNER).unwrap().item_used);
        assert!(!classify(items::ORANGE_SHULKER_BOX).unwrap().item_used);
        assert!(classify(items::BUCKET).unwrap().item_used);
        assert!(classify(items::GLASS_BOTTLE).unwrap().item_used);
    }

    #[test]
    fn the_dye_tag_wins_over_the_banner_branch() {
        // 官方 `Dispatcher.get` 先查标签；带 `cauldron_can_remove_dye` 的旗帜记 CLEAN_ARMOR。
        // `Dispatcher.get` checks tags first; a tagged banner awards CLEAN_ARMOR.
        assert_eq!(
            classify(items::LEATHER_BOOTS),
            Some(CauldronAward {
                stat: custom_stat::CLEAN_ARMOR,
                item_used: false,
            })
        );
    }

    #[test]
    fn items_outside_the_cauldron_table_award_nothing() {
        for item in [items::STONE, items::SHULKER_BOX, items::SPLASH_POTION] {
            assert_eq!(classify(item), None, "item {item}");
        }
    }

    #[test]
    fn a_plain_shulker_box_is_not_a_dyed_one() {
        assert_eq!(classify(items::SHULKER_BOX), None);
    }

    #[test]
    fn all_four_cauldron_blocks_are_recognised() {
        for state in [
            blocks::CAULDRON,
            blocks::WATER_CAULDRON,
            blocks::LAVA_CAULDRON,
            blocks::POWDER_SNOW_CAULDRON,
        ] {
            assert!(BlockState(state).is_a(BlockAncestor::AbstractCauldronBlock));
        }
        assert!(!BlockState(blocks::STONE).is_a(BlockAncestor::AbstractCauldronBlock));
    }
}
