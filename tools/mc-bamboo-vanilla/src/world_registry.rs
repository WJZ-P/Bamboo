//! 导出启动注册表的文件与本次注册顺序。
//! Export the source files and registration order of startup registries.

use std::{collections::BTreeMap, fmt::Write, fs, path::Path};

use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Table {
    name: String,
    validator: String,
    keys: Vec<String>,
    files: BTreeMap<String, String>,
}

pub(super) fn write(report: &Path, output: &Path) -> Result<(), String> {
    let input = fs::File::open(report).map_err(|error| error.to_string())?;
    let tables: Vec<Table> = serde_json::from_reader(input).map_err(|error| error.to_string())?;
    let mut files = BTreeMap::new();
    let mut out = String::from(
        "use crate::world_registries::{CoreTable, Validator};\n\n/// 核心世界注册表，维度层排在最后。\n/// Core world registries followed by the dimension layer.\n#[rustfmt::skip]\npub static CORE_TABLES: &[CoreTable] = &[\n",
    );
    for table in tables {
        let _ = writeln!(
            out,
            "    CoreTable {{ name: {:?}, validator: Validator::{}, keys: &{:?} }},",
            table.name, table.validator, table.keys
        );
        for (id, text) in table.files {
            let (namespace, path) = id
                .split_once(':')
                .ok_or_else(|| format!("invalid file key {id}"))?;
            let key = format!("{namespace}/{path}");
            if files.insert(key, text).is_some() {
                return Err(format!("duplicate registry file {id}"));
            }
        }
    }
    out.push_str("];\n\n/// 核心包的启动注册表定义。\n/// Core pack files for the startup registries.\n#[rustfmt::skip]\npub static CORE_FILES: &[(&str, &str)] = &[\n");
    for (key, text) in files {
        let _ = writeln!(out, "    ({key:?}, {text:?}),");
    }
    out.push_str("];\n");
    fs::write(output.join("world_registry_files.rs"), out).map_err(|error| error.to_string())
}
