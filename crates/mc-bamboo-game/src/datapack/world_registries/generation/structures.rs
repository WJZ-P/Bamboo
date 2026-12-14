//! 在任何区块进入生成队列前校验结构放置参数和跨表引用。
//! Validate placements and cross-registry references before any chunk enters the queue.

use mc_bamboo_worldgen::structure::{Placement, StructureSets, rings::resolve_allowed_biomes};
use serde_json::Value;

fn integer(value: &Value, key: &str, min: i64, max: i64) -> Result<i64, String> {
    value[key]
        .as_i64()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| format!("expected {key} in [{min},{max}]"))
}

pub(super) fn sets(root: &Value) -> Result<(), String> {
    let raw = &root["structure_set"];
    let sets = StructureSets::parse(raw)?;
    for set in sets.iter() {
        let value = &raw[&set.name];
        let placement = &value["placement"];
        integer(placement, "salt", 0, i64::from(i32::MAX))?;
        let common = set.placement.common();
        if common.locate_offset.iter().any(|n| n.unsigned_abs() > 16)
            || !(0.0..=1.0).contains(&common.frequency)
            || placement.get("frequency").is_some_and(|n| !n.is_number())
        {
            return Err(format!("invalid placement in {}", set.name));
        }
        match &set.placement {
            Placement::RandomSpread(_) => {
                let spacing = integer(placement, "spacing", 0, 4096)?;
                let separation = integer(placement, "separation", 0, 4096)?;
                if spacing <= separation {
                    return Err(format!("{}: spacing must exceed separation", set.name));
                }
            }
            Placement::ConcentricRings(rings) => {
                integer(placement, "distance", 0, 1023)?;
                integer(placement, "spread", 0, 1023)?;
                integer(placement, "count", 1, 4095)?;
                resolve_allowed_biomes(&rings.preferred_biomes)?;
            }
        }
        let mut current = set;
        let mut depth = 0;
        while let Some(zone) = &current.placement.common().exclusion_zone {
            integer(
                &raw[&current.name]["placement"]["exclusion_zone"],
                "chunk_count",
                1,
                16,
            )?;
            depth += 1;
            if depth > 8 {
                return Err(format!("cyclic or deep exclusion_zone in {}", set.name));
            }
            current = sets
                .get(&zone.other_set)
                .ok_or_else(|| format!("unknown structure_set {}", zone.other_set))?;
        }
        let mut total = 0i32;
        for (index, entry) in set.structures.iter().enumerate() {
            if root["structure"].get(&entry.structure).is_none() {
                return Err(format!(
                    "{}: unknown structure {}",
                    set.name, entry.structure
                ));
            }
            integer(
                &value["structures"][index],
                "weight",
                1,
                i64::from(i32::MAX),
            )?;
            total = total
                .checked_add(entry.weight)
                .ok_or("structure selection weight overflow")?;
        }
        if total == 0 {
            return Err(format!("{}: empty structure selection", set.name));
        }
    }
    Ok(())
}

// 处理器也能带任意方块实体数据和状态属性，这些字符串不能补命名空间。
// Arbitrary block entity data and state property values are literals, never identifiers.
pub(super) fn qualify(value: &mut Value, field: &str) -> Result<(), String> {
    match value {
        Value::Array(values) => values.iter_mut().try_for_each(|v| qualify(v, field))?,
        Value::Object(fields) => {
            for (key, value) in fields {
                if !matches!(key.as_str(), "data" | "Properties" | "properties") {
                    qualify(value, key)?;
                }
            }
        }
        Value::String(key)
            if !key.contains(':')
                && matches!(
                    field,
                    "processor_type"
                        | "predicate_type"
                        | "block"
                        | "block_state"
                        | "output_state"
                        | "id"
                        | "Name"
                        | "tag"
                        | "feature"
                        | "processors"
                        | "location"
                        | "fallback"
                        | "rottable_blocks"
                        | "blocks"
                        | "element_type"
                        | "type"
                        | "loot_table"
                        | "value"
                ) =>
        {
            key.insert_str(usize::from(key.starts_with('#')), "minecraft:")
        }
        _ => {}
    }
    if matches!(field, "output_state" | "block_state" | "block") {
        mc_bamboo_worldgen::feature::state::parse_state(value)?;
    }
    Ok(())
}

pub(super) fn pools(root: &Value) -> Result<(), String> {
    use mc_bamboo_worldgen::structure::processor::ProcessorLists;

    fn check_element(root: &Value, element: &Value) -> Result<(), String> {
        for (field, table) in [
            ("processors", "processor_list"),
            ("feature", "placed_feature"),
        ] {
            if let Some(key) = element[field].as_str()
                && root[table].get(key).is_none()
            {
                return Err(format!("unknown {table} {key}"));
            }
        }
        if let Some(children) = element["elements"].as_array() {
            for child in children {
                check_element(root, child)?;
            }
        }
        Ok(())
    }

    ProcessorLists::parse(&root["processor_list"])?;
    let pools = root["template_pool"]
        .as_object()
        .ok_or("missing template_pool")?;
    for (key, pool) in pools {
        let fallback = pool["fallback"].as_str().ok_or("missing fallback")?;
        if !pools.contains_key(fallback) {
            return Err(format!("{key}: unknown fallback {fallback}"));
        }
        if let Some(entries) = pool["elements"].as_array() {
            for entry in entries {
                check_element(root, &entry["element"]).map_err(|e| format!("{key}: {e}"))?;
            }
        }
    }
    Ok(())
}
