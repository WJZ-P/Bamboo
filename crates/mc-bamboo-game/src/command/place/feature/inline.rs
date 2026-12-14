//! 放置前检查内联地物的采样范围和递归边界。
//!
//! Check sampling ranges and recursion bounds before placing inline features.

use mc_bamboo_worldgen::feature::{
    block_predicate::BlockPredicate, rule_test::RuleTest, state::parse_state,
};
use serde_json::Value;

/// SNBT 布尔值是字节。只转换相应字段，保留坐标、权重等数字。
///
/// SNBT booleans are bytes. Convert only boolean fields, retaining numeric coordinates and weights.
pub(super) fn prepare(value: &mut Value) -> bool {
    normalize(value, 0) && valid(value)
}

fn normalize(value: &mut Value, depth: usize) -> bool {
    if depth > 24 {
        return false;
    }
    match value {
        Value::Object(object) => {
            if let Some(Value::String(kind)) = object.get_mut("type")
                && !kind.contains(':')
            {
                kind.insert_str(0, "minecraft:");
            }
            let boolean = match object.get("type").and_then(Value::as_str) {
                Some("minecraft:end_gateway") => Some("exact"),
                Some("minecraft:simple_block") => Some("schedule_tick"),
                Some("minecraft:spring_feature") => Some("requires_block_below"),
                // 多重体积匹配的工作量是各层体积的乘积，只允许已注册的配置。
                // Nested volume matches multiply their work. Accept only registered configurations.
                Some("minecraft:volume_match") => return false,
                _ => None,
            };
            if let Some(key) = boolean
                && let Some(value) = object.get_mut(key)
                && let Some(byte) = value.as_i64()
            {
                *value = Value::Bool(byte != 0);
            }
            if let Some(offset) = object.get("offset")
                && !offset.as_array().is_some_and(|v| {
                    v.len() == 3
                        && v.iter()
                            .all(|n| n.as_i64().is_some_and(|n| (-16..=16).contains(&n)))
                })
            {
                return false;
            }
            object.values_mut().all(|v| normalize(v, depth + 1))
        }
        Value::Array(items) => items.iter_mut().all(|v| normalize(v, depth + 1)),
        _ => true,
    }
}

fn valid(feature: &Value) -> bool {
    let integer = |key: &str, max| {
        feature[key]
            .as_i64()
            .is_some_and(|n| (0..=max).contains(&n))
    };
    let probability = |key: &str| {
        feature[key]
            .as_f64()
            .is_some_and(|p| (0.0..=1.0).contains(&p))
    };
    match feature["type"].as_str() {
        Some("minecraft:simple_block") => {
            let provider = &feature["to_place"];
            (provider.is_string() || valid_provider(provider))
                && feature.get("schedule_tick").is_none_or(Value::is_boolean)
        }
        Some("minecraft:bamboo") => probability("probability"),
        Some("minecraft:ore" | "minecraft:scattered_ore") => {
            integer("size", 64)
                && probability("discard_chance_on_air_exposure")
                && feature["targets"].as_array().is_some_and(|targets| {
                    targets.iter().all(|entry| {
                        RuleTest::parse(&entry["target"]).is_ok()
                            && parse_state(&entry["state"]).is_ok()
                    })
                })
        }
        Some("minecraft:block_pile") => valid_provider(&feature["state_provider"]),
        Some("minecraft:block_blob") => {
            parse_state(&feature["state"]).is_ok() && predicate(&feature["can_place_on"])
        }
        Some("minecraft:huge_red_mushroom" | "minecraft:huge_brown_mushroom") => {
            (feature.get("foliage_radius").is_none() || integer("foliage_radius", 16))
                && valid_provider(&feature["cap_provider"])
                && valid_provider(&feature["stem_provider"])
                && predicate(&feature["can_place_on"])
        }
        Some("minecraft:disk") => {
            int_provider(&feature["radius"], 8)
                && integer("half_height", 4)
                && predicate(&feature["target"])
                && valid_provider(&feature["state_provider"])
        }
        Some("minecraft:delta_feature") => {
            int_provider(&feature["size"], 16)
                && int_provider(&feature["rim_size"], 16)
                && parse_state(&feature["contents"]).is_ok()
                && parse_state(&feature["rim"]).is_ok()
        }
        Some("minecraft:netherrack_replace_blobs") => {
            int_provider(&feature["radius"], 12)
                && parse_state(&feature["target"]).is_ok()
                && parse_state(&feature["state"]).is_ok()
        }
        Some("minecraft:lake") => {
            valid_provider(&feature["fluid"])
                && valid_provider(&feature["barrier"])
                && [
                    "can_place_feature",
                    "can_replace_with_air_or_fluid",
                    "can_replace_with_barrier",
                ]
                .iter()
                .all(|key| predicate(&feature[key]))
        }
        Some("minecraft:spring_feature") => {
            matches!(
                feature["state"]["id"].as_str(),
                Some("minecraft:water" | "minecraft:lava")
            ) && feature
                .get("requires_block_below")
                .is_none_or(Value::is_boolean)
                && ["rock_count", "hole_count"].iter().all(|key| {
                    feature
                        .get(key)
                        .is_none_or(|v| v.as_i64().is_some_and(|n| i32::try_from(n).is_ok()))
                })
                && feature.get("valid_blocks").is_some()
        }
        Some("minecraft:iceberg") => parse_state(&feature["state"]).is_ok(),
        Some("minecraft:spike") => {
            parse_state(&feature["state"]).is_ok()
                && predicate(&feature["can_place_on"])
                && predicate(&feature["can_replace"])
        }
        Some("minecraft:underwater_magma") => {
            integer("floor_search_range", 512)
                && integer("placement_radius_around_floor", 64)
                && probability("placement_probability_per_valid_position")
        }
        Some("minecraft:end_gateway") => {
            feature["exact"].is_boolean()
                && feature.get("exit").is_none_or(|exit| {
                    exit.as_array().is_some_and(|coords| {
                        coords.len() == 3
                            && coords
                                .iter()
                                .all(|v| v.as_i64().is_some_and(|n| i32::try_from(n).is_ok()))
                    })
                })
        }
        Some(
            "minecraft:no_op"
            | "minecraft:freeze_top_layer"
            | "minecraft:monster_room"
            | "minecraft:vines"
            | "minecraft:blue_ice"
            | "minecraft:chorus_plant"
            | "minecraft:end_island"
            | "minecraft:end_platform"
            | "minecraft:void_start_platform",
        ) => true,
        Some("minecraft:random_boolean_selector") => {
            child(&feature["feature_true"]) && child(&feature["feature_false"])
        }
        Some("minecraft:random_selector") => {
            child(&feature["default"])
                && feature["features"].as_array().is_some_and(|items| {
                    items.iter().all(|entry| {
                        entry["chance"]
                            .as_f64()
                            .is_some_and(|p| (0.0..=1.0).contains(&p))
                            && child(&entry["feature"])
                    })
                })
        }
        Some("minecraft:weighted_random_selector") => weighted(&feature["features"], child),
        Some("minecraft:sequence" | "minecraft:overlay" | "minecraft:simple_random_selector") => {
            let children = &feature["features"];
            if let Some(items) = children.as_array() {
                !items.is_empty() && items.iter().all(child)
            } else {
                child(children)
            }
        }
        _ => false,
    }
}

fn child(value: &Value) -> bool {
    // 内联子地物只放一次，避免任意层数的 count 等放置修饰符相乘。
    // Inline children run once, avoiding products of arbitrary nested count modifiers.
    value.is_string()
        || (value["placement"].as_array().is_some_and(Vec::is_empty)
            && (value["feature"].is_string() || valid(&value["feature"])))
}

fn predicate(value: &Value) -> bool {
    BlockPredicate::parse(value).is_supported()
}

fn int_provider(value: &Value, max: i64) -> bool {
    let number = |v: &Value| v.as_i64().filter(|n| (0..=max).contains(n));
    match value["type"].as_str() {
        Some("minecraft:uniform") => number(&value["min_inclusive"])
            .zip(number(&value["max_inclusive"]))
            .is_some_and(|(lo, hi)| lo <= hi),
        Some("minecraft:constant") => number(&value["value"]).is_some(),
        _ => number(value).is_some(),
    }
}

fn weighted(entries: &Value, check: fn(&Value) -> bool) -> bool {
    entries.as_array().is_some_and(|entries| {
        entries
            .iter()
            .try_fold(0_i32, |total, entry| {
                let weight = i32::try_from(entry["weight"].as_u64()?).ok()?;
                check(&entry["data"]).then_some(())?;
                total.checked_add(weight)
            })
            .is_some_and(|total| total > 0)
    })
}

fn valid_provider(provider: &Value) -> bool {
    match provider["type"].as_str() {
        Some("minecraft:simple") => parse_state(&provider["state"]).is_ok(),
        Some("minecraft:rotated") => valid_provider(&provider["state"]),
        Some("minecraft:weighted") => {
            weighted(&provider["entries"], |value| parse_state(value).is_ok())
        }
        Some("minecraft:rule_based") => {
            provider.get("fallback").is_none_or(valid_provider)
                && provider["rules"].as_array().is_some_and(|rules| {
                    rules
                        .iter()
                        .all(|rule| predicate(&rule["if_true"]) && valid_provider(&rule["then"]))
                })
        }
        Some("minecraft:random_block") => provider["blocks"].as_array().is_some_and(|blocks| {
            !blocks.is_empty()
                && blocks
                    .iter()
                    .all(|block| block.is_string() && parse_state(block).is_ok())
        }),
        None if provider.get("id").is_some() => parse_state(provider).is_ok(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn inline_providers_check_weight_totals_before_placement() {
        for (weights, expected) in [
            (vec![1, 2], true),
            (vec![-1, 2], false),
            (vec![0], false),
            (vec![i32::MAX, 1], false),
        ] {
            let entries = weights
                .iter()
                .map(|&weight| json!({"weight":weight,"data":"minecraft:dirt"}))
                .collect::<Vec<_>>();
            let mut feature = json!({"type":"minecraft:simple_block","to_place":{"type":"minecraft:weighted","entries":entries}});
            assert_eq!(prepare(&mut feature), expected);
        }
    }

    #[test]
    fn inline_feature_ranges_and_nested_sampling_are_bounded() {
        for (size, valid) in [
            (0, true),
            (64, true),
            (65, false),
            (-1, false),
            (1_i64 << 32, false),
        ] {
            assert_eq!(
                prepare(
                    &mut json!({"type":"ore", "size":size, "targets":[], "discard_chance_on_air_exposure":1.0})
                ),
                valid
            );
        }
        for (floor, radius, p, valid) in [
            (512, 64, 1.0, true),
            (513, 64, 0.0, false),
            (512, 65, 0.0, false),
            (0, 0, -0.5, false),
        ] {
            assert_eq!(
                prepare(
                    &mut json!({"type":"underwater_magma","floor_search_range":floor,
                "placement_radius_around_floor":radius,"placement_probability_per_valid_position":p})
                ),
                valid
            );
        }
        let mut gateway = json!({"type":"end_gateway","exit":[0,1,-1],"exact":1});
        assert!(prepare(&mut gateway));
        assert_eq!(
            gateway,
            json!({"type":"minecraft:end_gateway","exit":[0,1,-1],"exact":true})
        );
        let mut sequence = json!({"type":"no_op"});
        for _ in 0..12 {
            sequence = json!({"type":"sequence","features":[{"feature":sequence,"placement":[]}]});
        }
        assert!(!prepare(&mut sequence));
        let mut selector = json!({"type":"weighted_random_selector","features":[
            {"weight":i32::MAX,"data":"minecraft:pile_hay"},
            {"weight":1,"data":"minecraft:pile_ice"}]});
        assert!(!prepare(&mut selector));
        selector["features"][0]["weight"] = json!(1);
        assert!(prepare(&mut selector));
        assert!(!prepare(
            &mut json!({"type":"block_blob","state":"minecraft:stone",
            "can_place_on":{"type":"solid","offset":[i32::MAX,0,0]}})
        ));
        for (replace, valid) in [
            (json!({"type":"true"}), true),
            (json!({"type":"volume_match"}), false),
        ] {
            assert_eq!(
                prepare(&mut json!({"type":"spike","state":"minecraft:packed_ice",
                    "can_place_on":{"type":"solid"},"can_replace":replace})),
                valid
            );
        }
    }
}
