//! 方块状态提供器的命名引用和噪声。先解析依赖，网络里仍写原来的键。
//! Resolve named block state providers before their users, preserving holder keys on the wire.

use std::sync::Arc;

use mc_bamboo_data::transformer::{Noise, Provider};
use mc_bamboo_datapack::Resource;
use mc_bamboo_nbt::Tag;
use mc_bamboo_worldgen::{
    density::parse_noise_parameters, feature::noise_state::NoiseStateProvider, noise::Normalization,
};
use serde_json::Value;

use super::{
    int, read, top_level_order,
    transformer::{self, Holders, compact_state},
    variants::identifier,
};

type R<T> = Result<T, String>;

// DIRECT_CODEC 只允许对象。只有下列子字段是 holder，不能把裸方块 ID 当作提供器引用。
// DIRECT_CODEC accepts objects only. Follow holder fields, never block identifiers.
fn dependencies(value: &Value, out: &mut Vec<String>) -> R<()> {
    if value.is_string() {
        out.push(identifier(Some(value), "block_state_provider")?);
        return Ok(());
    }
    let Some(kind) = value.get("type") else {
        return Ok(());
    };
    match identifier(Some(kind), "type")?.as_str() {
        "minecraft:rotated" => dependencies(&value["state"], out)?,
        "minecraft:copy_properties" | "minecraft:randomized_int" => {
            dependencies(&value["source"], out)?
        }
        "minecraft:rule_based" => {
            dependencies(&value["fallback"], out)?;
            if let Some(rules) = value["rules"].as_array() {
                for rule in rules {
                    dependencies(&rule["then"], out)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn resolve(files: &[(String, Resource)]) -> R<Holders> {
    let mut pending = Vec::new();
    for (key, file) in files {
        let value = read(file).map_err(|e| format!("{key} (pack {}): {e}", file.pack))?;
        let mut refs = Vec::new();
        dependencies(&value, &mut refs)?;
        pending.push((key, file, value, refs));
    }
    let mut holders = Holders::new();
    // 生成表也会沿引用展开。限制展开量，避免循环、过深或倍增的图进入区块线程。
    // Bound expansion before the generator can encounter a cycle, deep chain or exponential graph.
    let mut sizes = std::collections::HashMap::new();
    while !pending.is_empty() {
        let before = pending.len();
        let mut next = Vec::new();
        for (key, file, value, refs) in pending {
            if refs.iter().any(|id| !holders.contains_key(id)) {
                next.push((key, file, value, refs));
                continue;
            }
            let (mut size, mut depth) = (1usize, 1usize);
            for id in refs {
                let (child_size, child_depth) = sizes[&id];
                size += child_size;
                depth = depth.max(child_depth + 1);
                if size > 4096 || depth > 32 {
                    return Err(format!("{key} provider graph too large"));
                }
            }
            let (provider, _) = transformer::direct(&value, &holders)
                .map_err(|e| format!("{key} (pack {}): {e}", file.pack))?;
            sizes.insert(key.clone(), (size, depth));
            holders.insert(key.clone(), Arc::new(provider));
        }
        if next.len() == before {
            let (key, file, _, refs) = &next[0];
            let missing: Vec<_> = refs
                .iter()
                .filter(|id| !holders.contains_key(*id))
                .collect();
            return Err(format!(
                "{key} (pack {}): missing or cyclic block_state_provider {missing:?}",
                file.pack
            ));
        }
        pending = next;
    }
    Ok(holders)
}

fn parameters(value: &Value) -> R<Tag> {
    let p = parse_noise_parameters(value)?;
    let mut fields = vec![("base_octave".into(), Tag::Int(p.base_octave))];
    if p.base_amplitude != 1.0 {
        fields.push(("base_amplitude".into(), Tag::Double(p.base_amplitude)));
    }
    if p.octave_count != 1 {
        fields.push(("octave_count".into(), Tag::Int(p.octave_count)));
    }
    if !p.amplitude_modifiers.is_empty() {
        fields.push((
            "amplitude_modifiers".into(),
            Tag::List(p.amplitude_modifiers.into_iter().map(Tag::Double).collect()),
        ));
    }
    match p.normalize {
        Normalization::Enabled => {}
        Normalization::Disabled => fields.push(("normalize".into(), Tag::Byte(0))),
        Normalization::Legacy => fields.push(("normalize".into(), Tag::String("legacy".into()))),
    }
    Ok(top_level_order(fields))
}

pub(super) fn noise(value: &Value, kind: String) -> R<(Provider, Tag)> {
    let mut normalized = value.clone();
    normalized["type"] = kind.clone().into();
    let number = |key: &str, min: f32, max: f32| {
        value[key]
            .as_f64()
            .map(|v| v as f32)
            .filter(|n| (min..=max).contains(n))
            .map(Tag::Float)
            .ok_or_else(|| format!("Invalid {key}"))
    };
    let seed = value["seed"].as_i64().ok_or("Missing noise seed")?;
    let mut out = vec![
        ("seed".into(), Tag::Long(seed)),
        ("noise".into(), parameters(&value["noise"])?),
        (
            "scale".into(),
            number("scale", f32::from_bits(1), f32::MAX)?,
        ),
    ];
    if kind == "minecraft:dual_noise" {
        let variety = &value["variety"];
        let (min, max) = if let Some(range) = variety.as_array() {
            if range.len() != 2 {
                return Err("Expected two variety bounds".into());
            }
            (int(range.first(), "min")?, int(range.get(1), "max")?)
        } else if variety.is_number() {
            let n = int(Some(variety), "variety")?;
            (n, n)
        } else {
            (
                int(variety.get("min_inclusive"), "min_inclusive")?,
                int(variety.get("max_inclusive"), "max_inclusive")?,
            )
        };
        if !(1..=64).contains(&min) || !(min..=64).contains(&max) {
            return Err("Invalid variety".into());
        }
        normalized["variety"] = serde_json::json!([min, max]);
        out.insert(
            0,
            (
                "slow_scale".into(),
                number("slow_scale", f32::from_bits(1), f32::MAX)?,
            ),
        );
        out.extend([
            (
                "variety".into(),
                if min == max {
                    Tag::Int(min)
                } else {
                    Tag::List(vec![Tag::Int(min), Tag::Int(max)])
                },
            ),
            ("slow_noise".into(), parameters(&value["slow_noise"])?),
        ]);
    }
    let states: &[&str] = if kind == "minecraft:noise_threshold" {
        let (_, tag) = compact_state(&value["default_state"])?;
        normalized["default_state"] = mc_bamboo_nbt::json::tag_to_json(&tag);
        out.extend([
            ("default_state".into(), tag),
            ("threshold".into(), number("threshold", -1.0, 1.0)?),
            ("high_chance".into(), number("high_chance", 0.0, 1.0)?),
        ]);
        &["low_states", "high_states"]
    } else {
        &["states"]
    };
    for &key in states {
        let tags = value[key]
            .as_array()
            .ok_or_else(|| format!("Expected list {key}"))?
            .iter()
            .map(|v| compact_state(v).map(|(_, tag)| tag))
            .collect::<R<Vec<_>>>()?;
        if tags.is_empty() {
            return Err(format!("Empty {key}"));
        }
        let tag = Tag::List(tags);
        normalized[key] = mc_bamboo_nbt::json::tag_to_json(&tag);
        out.push((key.into(), tag));
    }
    out.push(("type".into(), Tag::String(kind)));
    let noise = NoiseStateProvider::parse(&normalized).ok_or("Invalid noise provider")?;
    Ok((
        Provider::Noise(Noise(Arc::new(noise))),
        top_level_order(out),
    ))
}
