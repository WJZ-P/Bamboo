use super::super::tests::Harness;
use crate::recipe_book;
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use std::{path::Path, sync::Mutex};

struct Recipes;
static LEARNED: Mutex<Vec<String>> = Mutex::new(Vec::new());
impl Plugin for Recipes {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::RECIPE_DISCOVER, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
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
}
