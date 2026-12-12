use super::super::tests::Harness;
use crate::{menu, recipe_book};
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::item::ItemStack;
use mc_bamboo_recipes::{RecipeDisplays, RecipeManager};
use std::{path::Path, sync::Mutex};

struct Recipes;
static CLICKS: Mutex<Vec<(i32, i32, u8)>> = Mutex::new(Vec::new());
static LEARNED: Mutex<Vec<String>> = Mutex::new(Vec::new());
impl Plugin for Recipes {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::RECIPE_DISCOVER, abi::NORMAL, false, 0)?;
        reg.event(abi::RECIPE_BOOK_CLICK, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if let EventData::RecipeBookClick(e) = event.data {
            assert_eq!(unsafe { e.recipe.as_str() }, Some("minecraft:oak_planks"));
            CLICKS
                .lock()
                .unwrap()
                .push((e.container, e.display, e.use_max_items));
            assert_eq!(event.set_cancelled(e.use_max_items != 0), Status::OK);
            return Ok(());
        }
        let EventData::RecipeDiscover(e) = event.data else {
            unreachable!()
        };
        let key = unsafe { e.recipe.as_str() }.unwrap();
        LEARNED.lock().unwrap().push(key.to_string());
        assert_eq!(event.set_cancelled(key == "minecraft:stick"), Status::OK);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Recipes, static_when = test);

#[test]
fn recipe_discovery_skips_known_and_special_recipes() {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let client = h.join_and_settle("Maple");
    let id = client.id;
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("recipes", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);

    let r = h.region();
    let planks = recipe_book::recipe("minecraft:oak_planks").unwrap();
    let stick = recipe_book::recipe("minecraft:stick").unwrap();
    let special = mc_bamboo_recipes::RecipeManager::global()
        .all()
        .iter()
        .find(|r| recipe_book::is_special(r))
        .unwrap();
    assert_eq!(
        recipe_book::add_recipes(r, id, [stick, planks, planks, special]),
        1
    );
    assert_eq!(*LEARNED.lock().unwrap(), [stick.id, planks.id]);
    assert!(r.players[&id].recipe_book.contains(planks.id));
    assert!(!r.players[&id].recipe_book.contains(stick.id));
    assert!(!r.players[&id].recipe_book.contains(special.id));

    let display = |key| {
        RecipeDisplays::global()
            .ids_of(RecipeManager::global().index(key).unwrap())
            .start as i32
    };
    let entry = display(planks.id);
    r.players.get_mut(&id).unwrap().inventory.slots[36] = ItemStack::new(items::OAK_LOG, 3);
    menu::on_place_recipe(r, id, 0, display(stick.id), false);
    menu::on_place_recipe(r, id, 0, i32::MAX, false);
    menu::on_place_recipe(r, id, 1, entry, false);
    menu::on_place_recipe(r, id, 0, entry, true);
    assert_eq!(r.players[&id].inventory.slots[36].count, 3);
    assert!(r.players[&id].inventory.slots[0].is_empty());
    let pos = mc_bamboo_core::BlockPos::containing(r.players[&id].position()).offset(1, 0, 0);
    r.chunks.set_block(pos, blocks::CRAFTING_TABLE);
    assert!(menu::station::try_open(r, id, pos));
    let mid = r.menus[&id].container_id;
    menu::on_place_recipe(r, id, mid, entry, true);
    assert_eq!(r.players[&id].inventory.slots[36].count, 3);
    menu::on_place_recipe(r, id, mid, entry, false);
    assert_eq!(r.players[&id].inventory.slots[36].count, 2);
    assert_eq!(
        r.menus[&id].station.as_ref().unwrap().slot_item(0),
        ItemStack::new(items::OAK_PLANKS, 4)
    );
    assert_eq!(
        *CLICKS.lock().unwrap(),
        [(0, entry, 1), (mid, entry, 1), (mid, entry, 0)]
    );
}
