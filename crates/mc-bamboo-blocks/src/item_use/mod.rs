//! 非方块物品自己的 `Item.useOn`：方块没有接住右键时，手上的物品对点中的方块做什么。
//!
//! | 官方类 | 做什么 |
//! |---|---|
//! | `Item` 带 `block_transformer` 组件 | 斧子去皮、刮铜、去蜡，锄头耕地，锹压土径，见 [`transformer`] |
//! | `FlintAndSteelItem`、`FireChargeItem` | 点燃营火、蜡烛和蜡烛蛋糕，或者在点中的面前生火，见 [`ignite`] |
//! | `HoneycombItem` | 给铜涂蜡 |
//! | `ShearsItem` | 让还在长的藤蔓头、海带头停止生长 |
//! | `EnderEyeItem` | 装进末地传送门框架，一圈装满时生成传送门 |
//! | `DebugStickItem` | 管理员右键改属性，见 [`debug_stick`] |
//! | `BrushItem` | 开始刷，使用刻见 [`crate::brush`] |
//! | `BoneMealItem` | 催熟方块，或者在水里长海草，见 [`bone_meal`] |
//! | `PotionItem`（喷溅、滞留药水继承它） | 水瓶把泥土类方块浇成泥，见 [`potion`] |
//!
//! 别的物品类的 `useOn` 要生成实体、看物品组件，或者只改手上的物品（刷怪蛋、矿车、指南针这些），
//! 这里返回 `Pass`。`mc-bamboo-vanilla` 的 oracle 排除表列着它们和原因。
//!
//! 创造模式的数量由游戏层在动作结束后改回去。手上有玩家时，`hurtAndBreak` 和 `shrink` 在官方的位置执行。
//! 音效、掉落物和游戏事件仍不做，骨粉的粒子发给玩家。
//!
//! Creative mode restores the count in the game layer after the action. When a player is installed, `hurtAndBreak` and `shrink` run where vanilla runs them.
//! Sounds, drops and game events are still omitted. Bone meal particles are sent to the player.

mod armor_stand;
pub(crate) mod boat;
mod bone_meal;
pub(crate) mod bottle;
mod cushion;
pub(crate) use bone_meal::{grow_crop, grow_water_plant};
mod debug_stick;
mod end_crystal;
mod ender_eye;
pub(crate) mod firework;
mod hanging;
mod honeycomb;
pub(crate) use honeycomb::waxed;
mod ignite;
mod lead;
pub(crate) use ignite::can_light;
mod minecart;
mod potion;
mod shears;
pub(crate) mod spawn_egg;
mod transformer;

pub use debug_stick::{StickSelect, select as debug_stick_select};

use mc_bamboo_data::{Item, ItemKind, items};

use crate::{context::UseContext, interact::InteractionResult, world::World};

/// `Item.useOn` 按物品类分派。方块物品不走这里，见 `placement::use_on`。
pub(crate) fn use_on(world: &mut World, item: &Item, ctx: &UseContext) -> InteractionResult {
    match item.kind {
        ItemKind::FlintAndSteel => ignite::flint_and_steel(world, ctx),
        ItemKind::FireCharge => ignite::fire_charge(world, ctx),
        ItemKind::Honeycomb => honeycomb::use_on(world, ctx),
        ItemKind::Shears => {
            shears::use_on(world, ctx).unwrap_or_else(|| default_use_on(world, item, ctx))
        }
        ItemKind::EnderEye => ender_eye::use_on(world, ctx),
        ItemKind::DebugStick => debug_stick::use_on(world, ctx),
        // `BrushItem.useOn` 只开始使用物品，结果总是 `CONSUME`。
        ItemKind::Brush => InteractionResult::Consume,
        ItemKind::BoneMeal => bone_meal::use_on(world, ctx),
        // `PotionItem.useOn`（喷溅、滞留药水继承它）：水瓶把泥土类方块浇成泥。
        // `PotionItem.useOn`, inherited by splash and lingering potions: water makes mud.
        _ if potion::is_potion(ctx.item) => potion::use_on(world, ctx),
        _ if ctx.item == items::FIREWORK_ROCKET => firework::use_on(world, ctx),
        _ if ctx.item == items::LEAD => lead::use_on(world, ctx),
        // `EndCrystalItem.useOn`：黑曜石或基岩上面放一颗水晶。
        // `EndCrystalItem.useOn`: a crystal on top of obsidian or bedrock.
        _ if ctx.item == items::END_CRYSTAL => end_crystal::use_on(world, ctx),
        // `ArmorStandItem.useOn`：位置取整、朝向取整到 45°，应用物品上的实体数据。
        // `ArmorStandItem.useOn`: snapped position, 45° facing and the item's entity data.
        _ if ctx.item == items::ARMOR_STAND => armor_stand::use_on(world, ctx),
        // `MinecartItem.useOn`：只能放在铁轨上，斜坡抬高半格。
        // `MinecartItem.useOn`: rails only, half a block higher on a slope.
        _ if crate::entity::minecart::MinecartKind::from_item(ctx.item).is_some() => {
            minecart::use_on(world, ctx)
        }
        // `CushionItem.useOn`：方块顶面放一个坐垫。
        // `CushionItem.useOn`: a cushion on top of the clicked block.
        _ if crate::entity::cushion::color_of_item(ctx.item).is_some() => {
            cushion::use_on(world, ctx)
        }
        _ if matches!(
            ctx.item,
            items::PAINTING | items::ITEM_FRAME | items::GLOW_ITEM_FRAME
        ) =>
        {
            hanging::use_on(world, ctx)
        }
        // `SpawnEggItem.useOn`：被点格的碰撞形状为空时生成在那一格，否则沿点击面
        // 挪一格。生成什么看物品堆的 `entity_data`，落点和 `shouldOffsetYMore` 见
        // `spawn_egg::use_egg`。
        // `SpawnEggItem.useOn`: spawn in the clicked cell when its collision shape is
        // empty, otherwise one cell along the clicked face. The stack's `entity_data`
        // picks the entity; see `spawn_egg::use_egg` for the position.
        _ if crate::dispense::is_spawn_egg(ctx.item) => spawn_egg::use_on(world, ctx),
        _ => default_use_on(world, item, ctx),
    }
}

/// `Item.useOn` 的默认实现：只看 `block_transformer` 组件。
fn default_use_on(world: &mut World, item: &Item, ctx: &UseContext) -> InteractionResult {
    item.block_transformer
        .map_or(InteractionResult::Pass, |rules| {
            transformer::transform_block(world, rules, ctx)
        })
}
