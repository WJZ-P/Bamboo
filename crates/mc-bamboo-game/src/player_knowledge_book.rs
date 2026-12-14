//! 知识之书：官方 `KnowledgeBookItem.use`。
//!
//! 先读 `recipes` 组件（没有就是空表），再 `consume(1, player)`：创造模式不扣，其余不论成败都扣
//! 一本。表是空的返回 `FAIL`；有一个 ID 在 `RecipeManager.byKey` 里找不到就记一条错误日志并
//! 返回 `FAIL`，整本书一个配方都不教。全部找到才 `awardRecipes`（照 `ServerRecipeBook.addRecipes`
//! 学会、触发 `recipe_unlocked`、发 `recipe_book_add`）、记 `ITEM_USED`，返回 `SUCCESS`（挥手）。
//!
//! The knowledge book, vanilla `KnowledgeBookItem.use`: read the `recipes` component (empty
//! when absent), then `consume(1, player)`, which takes one book unless the player has
//! infinite materials, whether or not the use succeeds. An empty list gives `FAIL`; any id
//! `RecipeManager.byKey` cannot find logs an error and gives `FAIL` without teaching
//! anything. Only when all resolve are they awarded (`ServerRecipeBook.addRecipes`), the
//! `ITEM_USED` stat counted, and `SUCCESS` returned.

use mc_bamboo_blocks::InteractionResult;
use mc_bamboo_core::Hand;
use mc_bamboo_data::{items, registries::data_component_type};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::components::{ComponentValue, archive::read, defaults};

use crate::{inbound::PlayerId, region::Region};

/// 手持知识之书时处理并返回结果；别的物品返回 `None`。
///
/// Handle a held knowledge book and return the result; `None` for any other item.
pub(crate) fn use_book(region: &mut Region, id: PlayerId, hand: Hand) -> Option<InteractionResult> {
    let player = region.players.get(&id)?;
    let stack = player.inventory.held(hand).clone();
    if stack.item != items::KNOWLEDGE_BOOK {
        return None;
    }
    // `ServerPlayerGameMode.useItem` 开头的冷却检查。
    if crate::ender_pearl::on_cooldown(player, &stack) {
        return Some(InteractionResult::Pass);
    }
    let patch = stack.patch();
    let keys = match defaults::resolve(stack.item, &patch, data_component_type::RECIPES) {
        Some(ComponentValue::Recipes(Tag::List(keys))) => keys.as_slice(),
        _ => &[],
    };
    crate::player_egg::consume_one(region, id, hand);
    if keys.is_empty() {
        return Some(InteractionResult::Fail);
    }
    let source = region.global.data.recipe_source();
    let mut recipes = Vec::with_capacity(keys.len());
    for key in keys {
        let recipe = read::identifier(key)
            .ok()
            .and_then(|name| source.manager().recipe(&name));
        let Some(recipe) = recipe else {
            tracing::error!("Invalid recipe: {}", key.to_snbt());
            return Some(InteractionResult::Fail);
        };
        recipes.push(recipe);
    }
    crate::recipe_book::add_recipes(region, id, recipes);
    crate::item_use_stats::award(region, id, items::KNOWLEDGE_BOOK);
    // `ItemStack.use` 成功后 `applyAfterUseComponentSideEffects` 挂上 `use_cooldown`。
    if let Some(player) = region.players.get_mut(&id)
        && let Some(packet) = crate::ender_pearl::apply_cooldown(player, &stack)
    {
        region.links.send(id, &packet);
    }
    Some(InteractionResult::Success)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::Hand;
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::packet::{
        ClientboundPacket,
        play::{GameMode, RecipeBookAdd},
    };

    use crate::{command::test_support::Scene, inbound::PlayerId};

    fn scene(mode: GameMode) -> Scene {
        let mut scene = Scene::new(&[("Reader", 2)]);
        let id = scene.id(0);
        scene.region.players.get_mut(&id).expect("在场").game_mode = mode;
        scene
    }

    fn give(scene: &mut Scene, item: &str) {
        let (messages, result) = scene.run(&format!("give @s {item}"));
        assert_eq!(result, Some(1), "{messages:?}");
    }

    /// 右键一次，返回（手里剩几本, 玩家收到的 `recipe_book_add` 包数, 物品使用统计）。
    fn use_book(scene: &mut Scene) -> (i32, usize, i32) {
        let id: PlayerId = scene.id(0);
        for (_, sink) in &scene.players {
            sink.take_frames();
        }
        crate::interaction::on_use_item(&mut scene.region, id, Hand::Main, 1, (0.0, 0.0));
        scene.region.links.flush();
        let frames = scene.players[0].1.take_frames();
        let adds = frames
            .iter()
            .filter(|(packet, _)| *packet == RecipeBookAdd::ID)
            .count();
        let player = &scene.region.players[&id];
        (
            player.inventory.held(Hand::Main).count,
            adds,
            player.item_use_stats.item_used(items::KNOWLEDGE_BOOK),
        )
    }

    fn knows(scene: &Scene, recipe: &str) -> bool {
        scene.region.players[&scene.id(0)]
            .recipe_book
            .contains(recipe)
    }

    /// 学会书里的配方（不带命名空间的也认），扣一本（最多叠 1 本），记一次使用统计，发一个添加包。
    #[test]
    fn teaches_every_listed_recipe_and_spends_one_book() {
        let mut scene = scene(GameMode::Survival);
        let book = "knowledge_book[recipes=[\"minecraft:crafting_table\",\"stick\"]]";
        give(&mut scene, book);
        assert_eq!(use_book(&mut scene), (0, 1, 1));
        assert!(knows(&scene, "minecraft:crafting_table"));
        assert!(knows(&scene, "minecraft:stick"));
        // 已经全会了：`addRecipes` 什么都不加，不发包；书照样扣、统计照样记。
        give(&mut scene, book);
        assert_eq!(use_book(&mut scene), (0, 0, 2));
    }

    /// 空表是 `FAIL`：书已经扣掉，统计不记。
    #[test]
    fn an_empty_book_fails_after_being_spent() {
        let mut scene = scene(GameMode::Survival);
        give(&mut scene, "knowledge_book");
        assert_eq!(use_book(&mut scene), (0, 0, 0));
    }

    /// 有一个找不到的配方就整本作废：前面找到的也不教，书照样扣。
    #[test]
    fn one_unknown_recipe_teaches_nothing() {
        let mut scene = scene(GameMode::Survival);
        give(
            &mut scene,
            "knowledge_book[recipes=[\"minecraft:crafting_table\",\"bamboo:nothing\"]]",
        );
        assert_eq!(use_book(&mut scene), (0, 0, 0));
        assert!(!knows(&scene, "minecraft:crafting_table"));
    }

    /// 创造模式不扣书。
    #[test]
    fn creative_keeps_the_book() {
        let mut scene = scene(GameMode::Creative);
        give(
            &mut scene,
            "knowledge_book[recipes=[\"minecraft:crafting_table\"]]",
        );
        assert_eq!(use_book(&mut scene), (1, 1, 1));
        assert!(knows(&scene, "minecraft:crafting_table"));
    }
}
