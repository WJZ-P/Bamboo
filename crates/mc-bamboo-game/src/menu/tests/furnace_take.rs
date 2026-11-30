//! 取出熔炉产物：官方 `FurnaceResultSlot.checkTakeAchievements` →
//! `AbstractFurnaceBlockEntity.awardUsedRecipesAndPopExperience`。
//!
//! Taking a furnace result: vanilla `FurnaceResultSlot.checkTakeAchievements` →
//! `AbstractFurnaceBlockEntity.awardUsedRecipesAndPopExperience`.

use mc_bamboo_blocks::{behaviour::machines::FurnaceEntity, entity::EntityKind};
use mc_bamboo_nbt::Tag;

use super::*;

const RECIPE: &str = "minecraft:iron_ingot_from_smelting_raw_iron";

/// 一座刚烧好三块铁锭的熔炉：结果格三块，`RecipesUsed` 记了三次。
///
/// A furnace that just smelted three iron ingots: three in the result slot and three uses
/// in `RecipesUsed`.
fn furnace(fixture: &mut Fixture, state: u32, id: &str) -> BlockPos {
    let pos = Fixture::chest_pos();
    fixture.place(pos, state);
    let tag = Tag::Compound(vec![
        (
            "Items".to_owned(),
            Tag::List(vec![Tag::Compound(vec![
                ("Slot".to_owned(), Tag::Byte(2)),
                (
                    "id".to_owned(),
                    Tag::String("minecraft:iron_ingot".to_owned()),
                ),
                ("count".to_owned(), Tag::Int(3)),
            ])]),
        ),
        (
            "RecipesUsed".to_owned(),
            Tag::Compound(vec![(RECIPE.to_owned(), Tag::Int(3))]),
        ),
    ]);
    let entity = mc_bamboo_blocks::archive::block_entity::create_block_entity(
        id,
        pos,
        BlockState(state),
        &tag,
    )
    .expect("the furnace reads")
    .expect("a furnace has a block entity");
    fixture.region.block_entities.insert(entity);
    if let Some(player) = fixture.region.players.get_mut(&fixture.id) {
        player.game_mode = GameMode::Survival;
    }
    pos
}

/// 经验球的总值。
///
/// The total value of the experience orbs.
fn orb_total(fixture: &Fixture) -> i32 {
    fixture
        .region
        .entities
        .ids()
        .into_iter()
        .filter_map(|uid| fixture.region.entities.get(uid))
        .filter_map(|entity| match &entity.kind {
            EntityKind::ExperienceOrb(orb) => Some(orb.value * orb.count),
            _ => None,
        })
        .sum()
}

/// 取出结果格：三次 × 0.7 = 2.1 点经验，配方记进配方书，`RecipesUsed` 清空。高炉同样。
///
/// Taking the result: 3 × 0.7 = 2.1 experience as orbs, the recipe joins the recipe book
/// and `RecipesUsed` is cleared. The blast furnace behaves the same.
#[test]
fn taking_the_result_pops_orbs_and_unlocks_the_recipe() {
    for (state, id, recipe) in [
        (blocks::FURNACE, "minecraft:furnace", RECIPE),
        (
            blocks::BLAST_FURNACE,
            "minecraft:blast_furnace",
            "minecraft:iron_ingot_from_blasting_raw_iron",
        ),
    ] {
        let mut fixture = Fixture::new();
        let pos = furnace(&mut fixture, state, id);
        if recipe != RECIPE {
            let entity = fixture
                .region
                .block_entities
                .get_mut::<FurnaceEntity>(pos)
                .expect("the blast furnace is there");
            entity.set_archive_values(1.0, vec![(recipe_id(recipe), 3)]);
        }
        fixture.open(pos);
        assert!(!fixture.player().recipe_book.contains(recipe), "{id}");
        fixture.click(2, 0, ContainerInput::Pickup);
        assert_eq!(fixture.menu().carried().count, 3, "{id}");
        let total = orb_total(&fixture);
        assert!(
            total == 2 || total == 3,
            "{id}: 2.1 rounds by chance, got {total}"
        );
        assert!(fixture.player().recipe_book.contains(recipe), "{id}");
        let used = fixture
            .region
            .block_entities
            .get::<FurnaceEntity>(pos)
            .expect("the furnace is still there")
            .recipe_facts()
            .1;
        assert!(used.is_empty(), "{id}: {used:?}");
    }
}

fn recipe_id(name: &str) -> &'static str {
    mc_bamboo_data::recipes::RECIPES
        .iter()
        .find(|recipe| recipe.id == name)
        .map(|recipe| recipe.id)
        .expect("a known recipe")
}
