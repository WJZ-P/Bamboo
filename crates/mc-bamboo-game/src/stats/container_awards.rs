//! 容器方块空手右键（`useWithoutItem`）时记的 `custom` 统计。
//!
//! 官方 `ChestBlock` / `TrappedChestBlock` / `BarrelBlock` / `EnderChestBlock` /
//! `ShulkerBoxBlock` / `HopperBlock` / `DispenserBlock` 的 `useWithoutItem` 里，
//! 紧跟 `player.openMenu(...)` 无条件 `player.awardStat(Stats.X)`：只要服务端走到了
//! 这一步就记，不依赖菜单最终是否打开（锁在 `createMenu` → `canOpen` 里查，锁住时
//! `openMenu` 返回空但 `awardStat` 已经执行）。真正决定记不记的守卫是各自的
//! 「上方被挡 / 潜影盒盖子打不开 / 方块实体存在」，Bamboo 的 `menu_shape` 正好用
//! `chest_shape` / `can_open_shulker` / `blocked` 精确复刻了它，返回 `None` 即官方
//! 不会走到 `openMenu`。所以接线放在 `menu_shape` 成功之后、锁检查之前；旁观者走
//! `getMenuProvider` 分支、不记统计，单独排除。
//!
//! The `custom` stats vanilla awards on an empty-hand container use
//! (`useWithoutItem`). Each such block writes `player.awardStat(Stats.X)` right
//! after `player.openMenu(...)`: reaching that step on the server awards it,
//! regardless of whether the menu actually opens (the lock is checked in
//! `createMenu` → `canOpen`, so `awardStat` already ran when `openMenu` returns
//! empty). The real guards are "blocked above / shulker lid cannot open / block
//! entity present"; Bamboo's `menu_shape` reproduces them exactly with
//! `chest_shape` / `can_open_shulker` / `blocked`, returning `None` when vanilla
//! would not reach `openMenu`. So the hook sits after `menu_shape` succeeds and
//! before the lock check; spectators use the `getMenuProvider` branch and award
//! nothing, so they are excluded.

use mc_bamboo_blocks::BlockState;
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{BlockAncestor, registries::custom_stat};

use crate::{container::ContainerKind, inbound::PlayerId, item_use_stats, region::Region};

/// 容器种类到官方 `Stats` 常量的编译期定长分派，不用字符串键哈希。
/// 陷阱箱覆盖 `ChestBlock.getOpenChestStat` 记 `TRIGGER_TRAPPED_CHEST`；铜箱继承
/// `ChestBlock` 未覆盖，记 `OPEN_CHEST`。投掷器是发射器子类，`ContainerKind` 已经
/// 把它们分开。雕纹书架、唱片机、饰纹陶罐、合成器、架子官方没有菜单也不记统计
/// （`menu_shape` 对它们返回 `None`，走不到这里）。
///
/// A compile-time dispatch from container kind to an official `Stats` constant,
/// with no string-keyed hashing. Trapped chests override
/// `ChestBlock.getOpenChestStat` for `TRIGGER_TRAPPED_CHEST`; copper chests
/// inherit `ChestBlock` and award `OPEN_CHEST`. Droppers are a subclass of
/// dispensers and `ContainerKind` already separates them. Chiseled bookshelves,
/// jukeboxes, decorated pots, crafters and shelves have no vanilla menu or stat
/// (`menu_shape` returns `None` for them, so this is unreachable).
fn stat_for(kind: ContainerKind, state: BlockState) -> Option<i32> {
    let stat = match kind {
        ContainerKind::Chest => {
            if state.is_a(BlockAncestor::TrappedChestBlock) {
                custom_stat::TRIGGER_TRAPPED_CHEST
            } else {
                custom_stat::OPEN_CHEST
            }
        }
        ContainerKind::Barrel => custom_stat::OPEN_BARREL,
        ContainerKind::EnderChest => custom_stat::OPEN_ENDERCHEST,
        ContainerKind::ShulkerBox => custom_stat::OPEN_SHULKER_BOX,
        ContainerKind::Hopper => custom_stat::INSPECT_HOPPER,
        ContainerKind::Dispenser => custom_stat::INSPECT_DISPENSER,
        ContainerKind::Dropper => custom_stat::INSPECT_DROPPER,
        ContainerKind::ChiseledBookshelf
        | ContainerKind::Jukebox
        | ContainerKind::DecoratedPot
        | ContainerKind::Crafter
        | ContainerKind::Shelf => return None,
    };
    Some(stat)
}

/// 官方 `useWithoutItem` 里的 `player.awardStat(Stats.X)`：只记这一项，加 1。
/// 调用方已经确认 `menu_shape` 成功（官方守卫通过）且玩家不是旁观者。
///
/// The `player.awardStat(Stats.X)` inside vanilla `useWithoutItem`: one award
/// of one stat. The caller has confirmed `menu_shape` succeeded (vanilla's guard
/// passed) and that the player is not a spectator.
pub(crate) fn award(region: &mut Region, id: PlayerId, pos: BlockPos, kind: ContainerKind) {
    let Some(state) = region.chunks.block(pos) else {
        return;
    };
    if let Some(stat) = stat_for(kind, BlockState(state)) {
        item_use_stats::award_custom(region, id, stat, 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::blocks;

    #[test]
    fn every_container_maps_to_its_official_stat() {
        let cases = [
            (blocks::CHEST, ContainerKind::Chest, custom_stat::OPEN_CHEST),
            (
                blocks::TRAPPED_CHEST,
                ContainerKind::Chest,
                custom_stat::TRIGGER_TRAPPED_CHEST,
            ),
            (
                blocks::COPPER_CHEST,
                ContainerKind::Chest,
                custom_stat::OPEN_CHEST,
            ),
            (
                blocks::BARREL,
                ContainerKind::Barrel,
                custom_stat::OPEN_BARREL,
            ),
            (
                blocks::ENDER_CHEST,
                ContainerKind::EnderChest,
                custom_stat::OPEN_ENDERCHEST,
            ),
            (
                blocks::SHULKER_BOX,
                ContainerKind::ShulkerBox,
                custom_stat::OPEN_SHULKER_BOX,
            ),
            (
                blocks::HOPPER,
                ContainerKind::Hopper,
                custom_stat::INSPECT_HOPPER,
            ),
            (
                blocks::DISPENSER,
                ContainerKind::Dispenser,
                custom_stat::INSPECT_DISPENSER,
            ),
            (
                blocks::DROPPER,
                ContainerKind::Dropper,
                custom_stat::INSPECT_DROPPER,
            ),
        ];
        for (block, kind, stat) in cases {
            assert_eq!(
                stat_for(kind, BlockState(block)),
                Some(stat),
                "block {block}"
            );
        }
    }

    #[test]
    fn containers_without_a_menu_award_nothing() {
        for kind in [
            ContainerKind::ChiseledBookshelf,
            ContainerKind::Jukebox,
            ContainerKind::DecoratedPot,
            ContainerKind::Crafter,
            ContainerKind::Shelf,
        ] {
            assert_eq!(stat_for(kind, BlockState(blocks::CHEST)), None);
        }
    }
}
