//! 每个群系源各有一张地物顺序表。节点按步骤、地物首次出现的编号排序。
//! Each biome source has its own feature order. Nodes sort by step then first encounter.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use mc_bamboo_worldgen::feature::DECORATION_STEPS;
use serde_json::Value;

pub(super) fn rebuild(root: &mut Value) -> Result<(), String> {
    for (source, field) in [
        ("minecraft:overworld", "features_per_step"),
        ("minecraft:nether", "features_per_step_nether"),
    ] {
        let entries = root["multi_noise_presets"][source]
            .as_array()
            .ok_or_else(|| format!("missing preset {source}"))?;
        let names = entries.iter().filter_map(|entry| entry["biome"].as_str());
        let mut steps = order(&root["biome_features"], names)?;
        if field == "features_per_step" {
            steps.resize_with(DECORATION_STEPS, Vec::new);
        }
        root[field] = Value::from(steps);
    }
    let end = ["end", "highlands", "midlands", "islands", "barrens"]
        .map(|key| root["end_biomes"][key].as_str().unwrap_or_default());
    root["features_per_step_end"] = Value::from(order(&root["biome_features"], end)?);
    Ok(())
}

type Node = (usize, usize);

fn order<'a>(
    features: &'a Value,
    biomes: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<Vec<&'a str>>, String> {
    let mut ids = HashMap::new();
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    let mut graph: BTreeMap<Node, BTreeSet<Node>> = BTreeMap::new();
    let mut count = 0;
    for biome in biomes {
        if !seen.insert(biome) {
            continue;
        }
        let steps = features[biome]
            .as_array()
            .ok_or_else(|| format!("missing biome features for {biome}"))?;
        count = count.max(steps.len());
        if count > DECORATION_STEPS {
            return Err(format!("too many feature steps for {biome}"));
        }
        // 同一群系里相邻的地物跨空步骤也连边。
        // Adjacent features of one biome are linked even across empty steps.
        let mut previous = None;
        for (step, entries) in steps.iter().enumerate() {
            for entry in entries.as_array().ok_or("expected feature list")? {
                let key = entry.as_str().ok_or("expected placed feature key")?;
                let id = *ids.entry(key).or_insert_with(|| {
                    names.push(key);
                    names.len() - 1
                });
                let node = (step, id);
                graph.entry(node).or_default();
                if let Some(parent) = previous {
                    graph.entry(parent).or_default().insert(node);
                }
                previous = Some(node);
            }
        }
    }
    // 显式栈避免包内长链耗尽线程栈。先访问较小节点，按离开顺序逆序输出。
    // Use an explicit stack for long chains. Visit smaller nodes first and reverse postorder.
    let mut active = HashSet::new();
    let mut done = HashSet::new();
    let mut stack = Vec::new();
    let mut order = vec![Vec::new(); count];
    for &start in graph.keys() {
        stack.push((start, false));
        while let Some((node, leaving)) = stack.pop() {
            if leaving {
                active.remove(&node);
                done.insert(node);
                order[node.0].push(names[node.1]);
            } else if !done.contains(&node) {
                if !active.insert(node) {
                    return Err(format!("Feature order cycle found at {}", names[node.1]));
                }
                stack.push((node, true));
                stack.extend(graph[&node].iter().rev().map(|&child| (child, false)));
            }
        }
    }
    for step in &mut order {
        step.reverse();
    }
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_order_matches_all_exported_dimension_orders() {
        let mut root: Value = serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).unwrap();
        let fields = [
            "features_per_step",
            "features_per_step_nether",
            "features_per_step_end",
        ];
        let expected = fields.map(|field| root[field].take());
        rebuild(&mut root).unwrap();
        for (field, expected) in fields.into_iter().zip(expected) {
            assert_eq!(root[field], expected, "{field}");
        }
    }

    #[test]
    fn feature_order_breaks_ties_by_encounter_and_rejects_cycles() {
        let features = serde_json::json!({
            "a":[["y","x"],[],["z"]],
            "b":[["q","x"],[],["y"]],
            "c":[["x","y"]]
        });
        assert_eq!(
            order(&features, ["a", "b", "a"]).unwrap(),
            [vec!["q", "y", "x"], vec![], vec!["z", "y"]]
        );
        assert!(order(&features, ["a", "c"]).unwrap_err().contains("cycle"));
    }
}
