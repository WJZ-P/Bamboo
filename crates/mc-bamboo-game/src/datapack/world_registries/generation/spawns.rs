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
