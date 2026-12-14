//! 参数表的 preset 是内置算法的名字，两个文件可以互换，不能按 holder 递归引用。
//! A parameter list names a built-in algorithm. Swapped files do not form a holder cycle.

use mc_bamboo_datapack::Resource;
use serde_json::Value;

use super::super::read;

const OVERWORLD: &str = "minecraft:overworld";
const NETHER: &str = "minecraft:nether";

pub(super) fn collect(root: &mut Value, files: &[(String, Resource)], errors: &mut Vec<String>) {
    let presets = root["multi_noise_presets"].take();
    for (key, file) in files {
        let value = match read(file) {
            Ok(value) => value,
            Err(error) => {
                errors.push(format!("{} {key}: {error}", super::PARAMETER_LIST));
                continue;
            }
        };
        let preset = match value["preset"].as_str() {
            Some("overworld" | OVERWORLD) => OVERWORLD,
            Some("nether" | NETHER) => NETHER,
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
    }
    // 被过滤掉的核心键由存档保护拒绝使用，不能让缺失的键妨碍检查其他定义。
    // The save guard rejects references to filtered keys. Keep validating unrelated definitions.
    for key in [OVERWORLD, NETHER] {
        if root["multi_noise_presets"][key].is_null() {
            root["multi_noise_presets"][key] = presets[key].clone();
        }
    }
}
