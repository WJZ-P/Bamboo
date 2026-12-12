//! 参数表的 preset 是内置算法的名字，两个文件可以互换，不能按 holder 递归引用。
//! A parameter list names a built-in algorithm. Swapped files do not form a holder cycle.

use mc_bamboo_datapack::Resource;
use serde_json::Value;

use super::super::read;

const OVERWORLD: &str = "minecraft:overworld";
const NETHER: &str = "minecraft:nether";

pub(super) fn collect(root: &mut Value, files: &[(String, Resource)], errors: &mut Vec<String>) {
    let presets = root["multi_noise_presets"].take();
    let mut overworld = root["features_per_step"].take();
    let mut nether = root["features_per_step_nether"].take();
    if let Some(steps) = nether.as_array_mut() {
        steps.resize_with(mc_bamboo_worldgen::feature::DECORATION_STEPS, || {
            Value::Array(Vec::new())
        });
    }
    for (key, file) in files {
        let value = match read(file) {
            Ok(value) => value,
            Err(error) => {
                errors.push(format!("{} {key}: {error}", super::PARAMETER_LIST));
                continue;
            }
        };
        let (preset, order) = match value["preset"].as_str() {
            Some("overworld" | OVERWORLD) => (OVERWORLD, &overworld),
            Some("nether" | NETHER) => (NETHER, &nether),
            _ => {
                errors.push(format!(
                    "{} {key}: unknown preset {}",
                    super::PARAMETER_LIST,
                    value["preset"]
                ));
                continue;
            }
        };
        root["multi_noise_presets"][key] = presets[preset].clone();
        // 地物编号来自群系源的 possibleBiomes，不由维度种类决定。
        // The biome source's possibleBiomes determine feature indices, independently of dimension.
        match key.as_str() {
            OVERWORLD => root["features_per_step"] = order.clone(),
            NETHER => root["features_per_step_nether"] = order.clone(),
            _ => (),
        }
    }
    // 被过滤掉的核心键由存档保护拒绝使用，不能让缺失的键妨碍检查其他定义。
    // The save guard rejects references to filtered keys. Keep validating unrelated definitions.
    for (key, field, order) in [
        (OVERWORLD, "features_per_step", &mut overworld),
        (NETHER, "features_per_step_nether", &mut nether),
    ] {
        if root[field].is_null() {
            root[field] = order.take();
            root["multi_noise_presets"][key] = presets[key].clone();
        }
    }
}
