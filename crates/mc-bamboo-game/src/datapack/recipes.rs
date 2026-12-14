//! 配方注册表的有效输入和换代依赖。
//! Effective inputs and reload dependencies of the recipe registry.

use std::{
    collections::BTreeSet,
    io,
    sync::{Arc, LazyLock},
};

use mc_bamboo_data::{PACK_FILES, tag_snapshot::TagSnapshot};
use mc_bamboo_datapack::ResourceManager;
use mc_bamboo_recipes::{RecipeFile, RecipeRegistry};
use serde_json::Value;

use super::DataGeneration;

pub(crate) struct LoadedRecipes {
    pub(super) registry: Arc<RecipeRegistry>,
    files: Vec<RecipeFile>,
}

fn dependencies(v: &Value, registry: &'static str, out: &mut BTreeSet<(&'static str, String)>) {
    match v {
        Value::Object(fields) => {
            for (name, value) in fields {
                match name.as_str() {
                    "result" | "output" | "group" | "pattern" | "category" | "type" => {}
                    "potions" => dependencies(value, "minecraft:potion", out),
                    _ => dependencies(value, registry, out),
                }
            }
        }
        Value::Array(values) => values.iter().for_each(|v| dependencies(v, registry, out)),
        Value::String(value) => {
            if let Some(tag) = value.strip_prefix('#')
                && let Ok(name) = mc_bamboo_protocol::components::cursor::parse_identifier(tag)
            {
                out.insert((registry, name));
            }
        }
        _ => {}
    }
}

fn uses_core_bindings(tags: &TagSnapshot) -> bool {
    if tags.core_group("minecraft:item") && tags.core_group("minecraft:potion") {
        return true;
    }
    static CORE_DEPENDENCIES: LazyLock<BTreeSet<(&'static str, String)>> = LazyLock::new(|| {
        let mut names = BTreeSet::new();
        for &(key, text) in PACK_FILES {
            if key.starts_with("minecraft/recipe/") {
                dependencies(
                    &serde_json::from_str(text).expect("valid core recipe"),
                    "minecraft:item",
                    &mut names,
                );
            }
        }
        names
    });
    let core = TagSnapshot::default();
    CORE_DEPENDENCIES
        .iter()
        .all(|(registry, name)| tags.find(registry, name) == core.find(registry, name))
}

pub(super) fn build(
    resources: &ResourceManager,
    tags: &TagSnapshot,
    last: Option<&DataGeneration>,
) -> io::Result<Option<Arc<LoadedRecipes>>> {
    // 核心配方表的配方展示按核心的盔甲纹饰 ID 写；这个世界给纹饰重新编号时自己建一份。
    // The core recipe table writes recipe displays with core trim pattern ids; a world that
    // renumbers trim patterns builds its own.
    if resources.unchanged("recipe", ".json", false)
        && uses_core_bindings(tags)
        && !mc_bamboo_data::keyed::changed(mc_bamboo_data::keyed::TRIM_PATTERN)
    {
        return Ok(None);
    }
    let files = resources
        .list("recipe", ".json")
        .into_iter()
        .map(|r| {
            Ok(RecipeFile {
                id: r.id("recipe", ".json"),
                contents: r.read()?,
                pack: r.pack,
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    if let Some(last) = last
        && let Some(old) = &last.recipes
        && old.files == files
        && old.registry.same_bindings(&last.tag_snapshot, tags)
    {
        return Ok(Some(Arc::clone(old)));
    }
    let registry = RecipeRegistry::load(&files, tags).map_err(io::Error::other)?;
    Ok(Some(Arc::new(LoadedRecipes {
        registry: Arc::new(registry),
        files,
    })))
}

impl DataGeneration {
    pub(crate) fn recipe_source(&self) -> mc_bamboo_recipes::RecipeSource {
        self.recipe_source.clone()
    }
}
