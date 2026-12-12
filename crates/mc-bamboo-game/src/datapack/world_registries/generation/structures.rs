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
