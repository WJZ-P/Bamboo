//! 结构覆盖和群系共用的刷怪表。
//! Spawn lists shared by structure overrides and biomes.

use mc_bamboo_blocks::entity::mob::MobType;
use mc_bamboo_data::{
    registries::entity_type,
    spawning::{self, MobCategory, MobSpawnerDef, SpawnOverrideBox},
};
use serde_json::Value;

use crate::structure_spawn::{OwnedRules, SpawnRule};

fn int(value: &Value) -> Result<i32, String> {
    value
        .as_i64()
        .and_then(|n| n.try_into().ok())
        .ok_or_else(|| format!("expected integer, got {value}"))
}

// 不能用两个端点表示的分布交给存档保护，不能当均匀分布采样。
// Leave other distributions to the save guard instead of sampling them uniformly.
pub(super) fn list(value: &Value) -> Result<Option<Box<[MobSpawnerDef]>>, String> {
    let mut rows = Vec::new();
    let mut sum = 0i32;
    for entry in value.as_array().ok_or("expected spawn list")? {
        let name = entry["type"].as_str().ok_or("missing spawn type")?;
        let mut id =
            entity_type::by_name(name).ok_or_else(|| format!("unknown spawn type {name}"))?;
        if MobType::by_entity_type(id).is_none_or(|kind| kind.mob_category() == MobCategory::Misc) {
            id = entity_type::PIG;
        }
        let weight = int(&entry["weight"])?;
        sum = sum
            .checked_add(weight)
            .filter(|_| weight >= 0)
            .ok_or("invalid spawn weight")?;
        let count = &entry["count"];
        let (min, max) = match count["type"].as_str() {
            None => {
                let n = int(count)?;
                (n, n)
            }
            Some("minecraft:constant") => {
                let n = int(&count["value"])?;
                (n, n)
            }
            Some("minecraft:uniform") => {
                (int(&count["min_inclusive"])?, int(&count["max_inclusive"])?)
            }
            Some(_) => return Ok(None),
        };
        if min > max
            || max
                .checked_sub(min)
                .and_then(|d| d.checked_add(1))
                .is_none()
        {
            return Err("invalid spawn count range".into());
        }
        rows.push(MobSpawnerDef {
            entity_type: id,
            weight,
            min,
            max,
        });
    }
    Ok(Some(rows.into_boxed_slice()))
}

pub(super) fn replace(
    rules: &mut Option<OwnedRules>,
    key: &str,
    core: Option<&Value>,
    value: &Value,
) -> Result<bool, String> {
    let Some(&structure) = super::core_keys("minecraft:worldgen/structure")
        .iter()
        .find(|&&s| s == key)
    else {
        return Ok(false);
    };
    let Some(mut candidate) = core.cloned() else {
        return Ok(false);
    };
    candidate["spawn_overrides"] = value["spawn_overrides"].clone();
    if candidate != *value {
        return Ok(false);
    }
    let mut replacement = Vec::new();
    for (name, row) in value["spawn_overrides"]
        .as_object()
        .ok_or("invalid spawn_overrides")?
    {
        let category = MobCategory::ALL
            .into_iter()
            .find(|c| c.facts().name == name)
            .ok_or_else(|| format!("invalid spawn category {name}"))?;
        let bounding = match row["bounding_box"].as_str() {
            Some("full") => SpawnOverrideBox::Structure,
            Some("piece") => SpawnOverrideBox::Piece,
            _ => return Err("unknown spawn bounding_box".into()),
        };
        let Some(spawns) = list(&row["spawns"])? else {
            return Ok(false);
        };
        replacement.push(SpawnRule {
            structure,
            category,
            bounding,
            spawns,
        });
    }
    let rules = rules.get_or_insert_with(|| {
        spawning::STRUCTURE_SPAWN_OVERRIDES
            .iter()
            .map(|row| SpawnRule {
                structure: row.structure,
                category: row.category,
                bounding: row.bounding,
                spawns: row.spawns.into(),
            })
            .collect()
    });
    rules.retain(|row| row.structure != structure);
    rules.extend(replacement);
    Ok(true)
}

pub(in crate::datapack::world_registries) fn gameplay(
    attributes: &Value,
) -> Result<Option<mc_bamboo_worldgen::biome_registry::BiomeGameplay>, String> {
    use mc_bamboo_worldgen::biome_registry::BiomeGameplay;
    let mut settings = BiomeGameplay {
        spawns: Default::default(),
        costs: Vec::new(),
        creature_spawn_probability: 0.1,
        snow_golem_melts: None,
        can_patrol: None,
        increased_fire_burnout: None,
    };
    let Some(attributes) = attributes.as_object() else {
        return Ok(Some(settings));
    };
    for (name, value) in attributes {
        let Some(name) = name
            .strip_prefix("minecraft:")
            .unwrap_or(name)
            .strip_prefix("gameplay/")
        else {
            continue;
        };
        let value = match value.get("modifier").and_then(Value::as_str) {
            None => value,
            Some("override") => &value["argument"],
            Some("overlay") if name == "natural_mob_spawns" => &value["argument"],
            Some(_) => return Ok(None),
        };
        match name {
            "snow_golem_melts" => settings.snow_golem_melts = value.as_bool(),
            "can_pillager_patrol_spawn" => settings.can_patrol = value.as_bool(),
            "increased_fire_burnout" => settings.increased_fire_burnout = value.as_bool(),
            "creature_world_gen_spawn_probability" => {
                let probability = value.as_f64().ok_or("expected spawn probability")? as f32;
                settings.creature_spawn_probability = probability.clamp(0.0, 0.9999999);
            }
            "natural_mob_spawns" => {
                let Some(frame) = spawn_frame(value)? else {
                    return Ok(None);
                };
                settings.spawns = frame.spawns.map(Option::unwrap_or_default);
                settings.costs = frame.costs;
            }
            _ => return Ok(None),
        }
    }
    Ok(Some(settings))
}

pub(in crate::datapack::world_registries) fn spawn_frame(
    value: &Value,
) -> Result<Option<mc_bamboo_data::timeline::SpawnFrame>, String> {
    use mc_bamboo_data::spawning::MobSpawnCostDef;
    let mut settings = mc_bamboo_data::timeline::SpawnFrame::default();
    for (category, entries) in value["spawns_by_category"]
        .as_object()
        .ok_or("missing spawns_by_category")?
    {
        let category = MobCategory::ALL
            .into_iter()
            .find(|c| c.facts().name == category)
            .ok_or_else(|| format!("unknown spawn category {category}"))?;
        let Some(rows) = list(entries)? else {
            return Ok(None);
        };
        settings.spawns[category.index()] = Some(rows);
    }
    for (entity, cost) in value["spawn_costs"]
        .as_object()
        .ok_or("missing spawn_costs")?
    {
        settings.costs.push(MobSpawnCostDef {
            entity_type: entity_type::by_name(entity)
                .ok_or_else(|| format!("unknown entity {entity}"))?,
            charge: cost["charge"].as_f64().ok_or("missing charge")?,
            energy_budget: cost["energy_budget"]
                .as_f64()
                .ok_or("missing energy_budget")?,
        });
    }

    Ok(Some(settings))
}
