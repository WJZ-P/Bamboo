//! 将当代的有效进度及其引用一起绑定，再交给岛。
//! Bind the effective advancements and their references before publishing them to islands.

use std::{
    collections::{BTreeMap, HashMap},
    io,
    sync::Arc,
};

use mc_bamboo_advancements::AdvancementTree;
use mc_bamboo_data::{tag_set::registry_entry_ids, tag_snapshot::TagSnapshot};
use mc_bamboo_datapack::{ResourceManager, tags};
use mc_bamboo_protocol::components::cursor::parse_identifier;
use mc_bamboo_recipes::RecipeSource;
use serde_json::Value;

use crate::{advancement_triggers::PlayerConditions, advancements::Listeners};

#[derive(Debug)]
pub(crate) struct LoadedAdvancements {
    pub tree: AdvancementTree,
    pub conditions: PlayerConditions,
    pub listeners: Listeners,
    pub has_reward_functions: bool,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct AdvancementSource(pub(super) Option<Arc<LoadedAdvancements>>);

impl AdvancementSource {
    /// 建立进度树对应的判据缓存。 / Compile the criterion cache for this advancement tree.
    pub(crate) fn from_tree(tree: AdvancementTree) -> Self {
        let conditions = PlayerConditions::compile(&tree);
        let listeners = Listeners::of(&tree);
        Self(Some(Arc::new(LoadedAdvancements {
            has_reward_functions: tree
                .nodes
                .iter()
                .any(|node| node.advancement.rewards.function.is_some()),
            tree,
            conditions,
            listeners,
        })))
    }

    pub(crate) fn has_reward_functions(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|loaded| loaded.has_reward_functions)
    }

    /// 是不是同一次加载出来的，也就是进度下标通不通用。
    ///
    /// Whether both come from the same load, that is, whether advancement indices carry over.
    pub(crate) fn same_load(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }

    pub(crate) fn tree(&self) -> &AdvancementTree {
        match &self.0 {
            Some(loaded) => &loaded.tree,
            None => AdvancementTree::global(),
        }
    }

    pub(crate) fn conditions(&self) -> &PlayerConditions {
        match &self.0 {
            Some(loaded) => &loaded.conditions,
            None => PlayerConditions::core(),
        }
    }

    /// 一条判据都没完成的玩家的监听表：每人进服时照抄一份再去掉已经完成的，不逐条判据重建。
    ///
    /// The listeners of a player with nothing done. Each join copies them and drops what is
    /// done, instead of rebuilding them criterion by criterion.
    pub(crate) fn listeners(&self) -> &Listeners {
        static CORE: std::sync::OnceLock<Listeners> = std::sync::OnceLock::new();
        match &self.0 {
            Some(loaded) => &loaded.listeners,
            None => CORE.get_or_init(|| Listeners::of(AdvancementTree::global())),
        }
    }
}

struct Bindings<'a> {
    tags: &'a TagSnapshot,
    recipes: &'a RecipeSource,
    recipe_tags: HashMap<String, Vec<String>>,
    names: HashMap<&'static str, HashMap<i32, String>>,
}

impl Bindings<'_> {
    fn bind_holder(&mut self, value: &mut Value, registry: &'static str) -> Result<(), String> {
        if value.is_object() {
            return Ok(());
        }
        if let Some(tag) = value.as_str().and_then(|s| s.strip_prefix('#')) {
            let name = parse_identifier(tag).map_err(|e| e.to_string())?;
            let members = if registry == "minecraft:recipe" {
                self.recipe_tags.get(&name).cloned()
            } else if let Some(ids) = self.tags.find(registry, &name) {
                let names = self.names.entry(registry).or_insert_with(|| {
                    registry_entry_ids(registry)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(k, v)| (v, k))
                        .collect()
                });
                Some(ids.iter().filter_map(|id| names.get(id).cloned()).collect())
            } else {
                None
            };
            *value =
                serde_json::json!(members.ok_or_else(|| format!("unbound {registry} tag {name}"))?);
            return Ok(());
        }
        let resolve = |v: &mut Value| {
            let name = parse_identifier(v.as_str().ok_or("expected a holder name")?)
                .map_err(|e| e.to_string())?;
            if registry == "minecraft:recipe" && self.recipes.manager().recipe(&name).is_none() {
                return Err(format!("unbound recipe {name}"));
            }
            *v = name.into();
            Ok(())
        };
        match value {
            Value::Array(values) => values.iter_mut().try_for_each(resolve),
            _ => resolve(value),
        }
    }

    fn criterion(&mut self, conditions: &mut Value) -> Result<(), String> {
        match conditions {
            Value::Object(fields) => {
                for (key, value) in fields {
                    let registry = match key.as_str() {
                        "nbt" | "components" | "minecraft:custom_data" => continue,
                        "recipes" if !value.is_object() => Some("minecraft:recipe"),
                        "items"
                            if !value
                                .as_array()
                                .is_some_and(|a| a.iter().any(Value::is_object)) =>
                        {
                            Some("minecraft:item")
                        }
                        "blocks" => Some("minecraft:block"),
                        "biomes" => Some("minecraft:worldgen/biome"),
                        "fluids" => Some("minecraft:fluid"),
                        "potions" => Some("minecraft:potion"),

                        _ => None,
                    };
                    if let Some(registry) = registry {
                        self.bind_holder(value, registry)?;
                    }
                    self.criterion(value)?;
                }
                Ok(())
            }
            Value::Array(parts) => parts.iter_mut().try_for_each(|v| self.criterion(v)),
            _ => Ok(()),
        }
    }
}

pub(super) fn build(
    resources: &ResourceManager,
    snapshot: &TagSnapshot,
    recipes: &RecipeSource,
) -> io::Result<AdvancementSource> {
    if resources.unchanged("advancement", ".json", false)
        && resources.unchanged("tags/recipe", ".json", true)
        && recipes.is_core()
        && snapshot == &TagSnapshot::default()
    {
        return Ok(AdvancementSource::default());
    }
    let recipe_tags = tags::build(
        &tags::load(resources, "tags/recipe")?,
        |key| recipes.manager().recipe(key).map(|r| r.id.to_owned()),
        |a, b| a == b,
    );
    let mut bindings = Bindings {
        tags: snapshot,
        recipes,
        recipe_tags,
        names: HashMap::new(),
    };
    let mut definitions = BTreeMap::new();
    for resource in resources.list("advancement", ".json") {
        let key = resource.id("advancement", ".json");
        let issue = |e: String| io::Error::other(format!("{}!/{key}: {e}", resource.pack));
        let mut definition: Value =
            serde_json::from_slice(&resource.read()?).map_err(|e| issue(e.to_string()))?;
        if let Some(criteria) = definition
            .get_mut("criteria")
            .and_then(Value::as_object_mut)
        {
            for criterion in criteria.values_mut() {
                let trigger = criterion
                    .get("trigger")
                    .and_then(Value::as_str)
                    .and_then(|s| parse_identifier(s).ok());
                if matches!(
                    trigger.as_deref(),
                    Some(
                        "minecraft:recipe_crafted"
                            | "minecraft:crafter_recipe_crafted"
                            | "minecraft:recipe_unlocked"
                    )
                ) && criterion.pointer("/conditions/recipes").is_none()
                {
                    return Err(issue("missing recipes in criterion".into()));
                }
                if let Some(conditions) = criterion.get_mut("conditions") {
                    bindings.criterion(conditions).map_err(issue)?;
                }
            }
        }
        definitions.insert(key, definition);
    }
    let tree = AdvancementTree::from_definitions(&definitions).map_err(io::Error::other)?;
    Ok(AdvancementSource::from_tree(tree))
}
