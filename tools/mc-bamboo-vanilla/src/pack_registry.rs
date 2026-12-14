//! 同时核对八张可重载注册表的新标签及失败候选。
//! Compare new tags and failed candidates across the eight reloadable registries.

use std::{fs, path::Path};

use mc_bamboo_datapack::PackConfig;
use serde_json::{Value, json};

const REGISTRIES: [(&str, &str); 8] = [
    ("loot_table", "minecraft:blocks/stone"),
    ("predicate", "test:predicate"),
    ("item_modifier", "test:item_modifier"),
    ("context_int_provider", "test:context_int_provider"),
    ("context_float_provider", "test:context_float_provider"),
    ("slot_source", "test:slot_source"),
    ("advancement", "minecraft:story/root"),
    ("recipe", "minecraft:charcoal"),
];

pub(super) fn run(java: &str) -> Result<(), String> {
    let root = super::workspace_root()
        .join("target/vanilla")
        .join(format!("pack-tags-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).map_err(|e| e.to_string())?;
    let result = compare(java, &root);
    fs::remove_dir_all(root).map_err(|e| e.to_string())?;
    result
}

fn compare(java: &str, root: &Path) -> Result<(), String> {
    let mut files = vec![(
        "pack.mcmeta".to_owned(),
        json!({"pack":{"description":"Fixture","min_format":121,"max_format":121}}),
    )];
    for (registry, value) in [
        ("predicate", json!({"type":"minecraft:all_of","terms":[]})),
        (
            "item_modifier",
            json!({"type":"minecraft:set_count","count":1}),
        ),
        ("context_int_provider", json!(7)),
        ("context_float_provider", json!(0.75)),
        ("slot_source", json!({"type":"minecraft:empty"})),
    ] {
        files.push((format!("data/test/{registry}/{registry}.json"), value));
    }
    for (registry, member) in REGISTRIES {
        files.push((
            format!("data/test/tags/{registry}/first.json"),
            json!({"values":[member,{"id":"test:absent","required":false}]}),
        ));
        files.push((
            format!("data/test/tags/{registry}/second.json"),
            json!({"values":["#test:first",member]}),
        ));
        files.push((
            format!("data/test/tags/{registry}/empty.json"),
            json!({"values":[]}),
        ));
    }
    // an 和 c0 同哈希。互相可选引用，展开结果能看出哪条边先加入。
    // an and c0 have the same hash. Optional cycles expose edge insertion order.
    let colliding: Vec<String> = (0..12)
        .map(|n| {
            (0..4)
                .map(|i| if n & (1 << i) == 0 { "an" } else { "c0" })
                .collect()
        })
        .collect();
    for name in &colliding {
        files.push((
            format!("data/test/predicate/{name}.json"),
            json!({"type":"minecraft:all_of","terms":[]}),
        ));
        let mut values = vec![json!(format!("test:{name}"))];
        for other in &colliding {
            if name != other {
                values.push(json!({"id":format!("#test:{other}"), "required":false}));
            }
        }
        files.push((
            format!("data/test/tags/predicate/{name}.json"),
            json!({"values":values}),
        ));
    }
    for (kind, extra) in [
        ("valid", None),
        ("missing_tag", Some("#test:absent")),
        ("missing_element", Some("test:absent")),
    ] {
        let mut pack = files.clone();
        if let Some(id) = extra {
            pack.push((
                "data/test/tags/loot_table/broken.json".to_owned(),
                json!({"values":[id]}),
            ));
        }
        let entries: Vec<_> = pack
            .into_iter()
            .map(|(path, json)| (path, json.to_string()))
            .collect();
        let bytes: Vec<_> = entries
            .iter()
            .map(|(path, json)| (path.as_str(), json.as_bytes()))
            .collect();
        super::pack_menu::write_pack(root, kind, &bytes)?;
    }
    let all: Vec<_> = ["valid", "missing_tag", "missing_element"]
        .iter()
        .flat_map(|name| [format!("file/{name}"), format!("file/{name}.zip")])
        .collect();
    for selected in &all {
        let config = PackConfig {
            enabled: vec!["vanilla".into(), selected.clone()],
            disabled: all
                .iter()
                .filter(|name| *name != selected)
                .cloned()
                .collect(),
        };
        let output =
            super::official_program(java, "tools/mc-bamboo-vanilla/java/PackRegistryOracle.java")?
                .arg(root)
                .arg(selected)
                .args(REGISTRIES.map(|(name, _)| name))
                .output()
                .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        let expected: Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
        let actual = mc_bamboo_game::loot_world_samples::server_tags(root, &config);
        let got = match actual {
            Ok(tags) => json!(tags),
            Err(error) if error.to_string().contains("Unbound values in loot_table") => Value::Null,
            Err(error) => return Err(format!("{selected}: {error}")),
        };
        if expected != got || (selected.contains("missing_element") != got.is_null()) {
            return Err(format!(
                "{selected}: expected {expected}, got {got}\n{}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        println!(
            "{selected}: {} named tags, candidate {}, 0 differences",
            got.as_object().map_or(0, |tags| tags.len()),
            if got.is_null() {
                "rejected"
            } else {
                "accepted"
            }
        );
    }
    Ok(())
}
