//! 六张可重载的战利品族注册表：候选被接受还是作废，接受时有哪些名字、哪些函数编译得过。
//!
//! 每个变体是基础包加一两个文件，各写成一个目录包和一个归档；官方一个进程里逐个选中，
//! Bamboo 逐个建候选，比较接受 / 作废、`test` 命名空间的注册名和函数名。
//!
//! The six reloadable loot family registries: whether a candidate is accepted or voided,
//! and for an accepted one which names it holds and which functions compile.
//!
//! Each variant is the base pack plus a file or two, written as one directory pack and one
//! archive. Official selects them one by one in a single process and Bamboo builds one
//! candidate each; acceptance, the registered names of the `test` namespace and the
//! function names are compared.

use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader},
    path::Path,
    process::Stdio,
};

use mc_bamboo_datapack::PackConfig;
use serde_json::Value;

const META: &str = r#"{"pack":{"description":"Fixture","min_format":121,"max_format":121}}"#;

/// 基础包：六张表各一个好的条目、两张标签，再加一组用名字和内联值的函数。
///
/// The base pack: one good element per registry, two tags and a set of functions using
/// names and inline values.
const BASE: &[(&str, &str)] = &[
    ("pack.mcmeta", META),
    (
        "data/test/predicate/predicate.json",
        r#"{"type":"minecraft:all_of","terms":[]}"#,
    ),
    (
        "data/test/item_modifier/item_modifier.json",
        r#"{"type":"minecraft:set_count","count":1}"#,
    ),
    (
        "data/test/context_int_provider/context_int_provider.json",
        "7",
    ),
    (
        "data/test/context_float_provider/context_float_provider.json",
        "0.75",
    ),
    (
        "data/test/slot_source/slot_source.json",
        r#"{"type":"minecraft:empty"}"#,
    ),
    (
        "data/test/loot_table/loot_table.json",
        r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:stick","condition":"test:predicate","modifier":"test:item_modifier"}]}]}"#,
    ),
    (
        "data/test/tags/item_modifier/mods.json",
        r#"{"values":["test:item_modifier"]}"#,
    ),
    (
        "data/test/tags/predicate/preds.json",
        r#"{"values":["test:predicate"]}"#,
    ),
    (
        "data/test/function/pred_named.mcfunction",
        "execute if predicate test:predicate run say hi",
    ),
    (
        "data/test/function/pred_missing.mcfunction",
        "execute if predicate test:absent run say hi",
    ),
    (
        "data/test/function/pred_inline.mcfunction",
        r#"execute if predicate {type:"minecraft:random_chance",chance:0.5} run say hi"#,
    ),
    (
        "data/test/function/pred_inline_named.mcfunction",
        r#"execute if predicate {type:"minecraft:inverted",term:"test:predicate"} run say hi"#,
    ),
    (
        "data/test/function/pred_inline_missing.mcfunction",
        r#"execute if predicate {type:"minecraft:inverted",term:"test:absent"} run say hi"#,
    ),
    (
        "data/test/function/pred_inline_no_type.mcfunction",
        "execute if predicate {chance:0.5} run say hi",
    ),
    (
        "data/test/function/pred_inline_list.mcfunction",
        r#"execute if predicate [{type:"minecraft:random_chance",chance:0.5}] run say hi"#,
    ),
    (
        "data/test/function/mod_named.mcfunction",
        "item modify entity @s weapon.mainhand test:item_modifier",
    ),
    (
        "data/test/function/mod_missing.mcfunction",
        "item modify entity @s weapon.mainhand test:absent",
    ),
    (
        "data/test/function/mod_inline.mcfunction",
        r#"item modify entity @s weapon.mainhand {type:"minecraft:set_count",count:2}"#,
    ),
    (
        "data/test/function/mod_inline_list.mcfunction",
        r#"item modify entity @s weapon.mainhand [{type:"minecraft:set_count",count:2}]"#,
    ),
    (
        "data/test/function/mod_inline_names.mcfunction",
        r#"item modify entity @s weapon.mainhand ["test:item_modifier"]"#,
    ),
    (
        "data/test/function/mod_inline_missing.mcfunction",
        r#"item modify entity @s weapon.mainhand ["test:absent"]"#,
    ),
    (
        "data/test/function/mod_inline_count.mcfunction",
        r#"item modify entity @s weapon.mainhand {type:"minecraft:set_count",count:"test:context_int_provider"}"#,
    ),
    (
        "data/test/function/mod_inline_count_missing.mcfunction",
        r#"item modify entity @s weapon.mainhand {type:"minecraft:set_count",count:"test:absent"}"#,
    ),
    (
        "data/test/function/loot_named.mcfunction",
        "loot give @s loot test:loot_table",
    ),
    (
        "data/test/function/loot_builtin.mcfunction",
        "loot give @s loot minecraft:blocks/stone",
    ),
    (
        "data/test/function/loot_missing.mcfunction",
        "loot give @s loot test:absent",
    ),
    (
        "data/test/function/loot_inline.mcfunction",
        r#"loot give @s loot {pools:[{rolls:1,entries:[{type:"minecraft:item",name:"minecraft:stick",modifier:"test:item_modifier"}]}]}"#,
    ),
    (
        "data/test/function/loot_inline_missing.mcfunction",
        r#"loot give @s loot {pools:[{rolls:1,entries:[{type:"minecraft:loot_table",value:"test:absent"}]}]}"#,
    ),
];

/// 变体：名字，加上要添进（或盖掉）基础包的文件。
///
/// The variants: a name plus the files added to (or replacing those of) the base pack.
const VARIANTS: &[(&str, &[(&str, &str)])] = &[
    ("valid", &[]),
    (
        "modifier_root_empty_list",
        &[("data/test/item_modifier/v.json", "[]")],
    ),
    (
        "modifier_root_list",
        &[(
            "data/test/item_modifier/v.json",
            r#"[{"type":"minecraft:set_count","count":1}]"#,
        )],
    ),
    (
        "modifier_root_name",
        &[("data/test/item_modifier/v.json", r#""test:item_modifier""#)],
    ),
    (
        "predicate_root_list",
        &[(
            "data/test/predicate/v.json",
            r#"[{"type":"minecraft:all_of","terms":[]}]"#,
        )],
    ),
    (
        "predicate_root_name",
        &[("data/test/predicate/v.json", r#""test:predicate""#)],
    ),
    (
        "int_root_name",
        &[(
            "data/test/context_int_provider/v.json",
            r#""test:context_int_provider""#,
        )],
    ),
    (
        "float_root_name",
        &[(
            "data/test/context_float_provider/v.json",
            r#""test:context_float_provider""#,
        )],
    ),
    (
        "int_root_fraction",
        &[("data/test/context_int_provider/v.json", "1.5")],
    ),
    (
        "slot_root_list",
        &[(
            "data/test/slot_source/v.json",
            r#"[{"type":"minecraft:empty"}]"#,
        )],
    ),
    (
        "slot_root_name",
        &[("data/test/slot_source/v.json", r#""test:slot_source""#)],
    ),
    (
        "unbound_table",
        &[(
            "data/test/loot_table/v.json",
            r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:loot_table","value":"test:absent"}]}]}"#,
        )],
    ),
    (
        "unbound_predicate",
        &[(
            "data/test/predicate/v.json",
            r#"{"type":"minecraft:inverted","term":"test:absent"}"#,
        )],
    ),
    (
        "unbound_modifier_in_table",
        &[(
            "data/test/loot_table/v.json",
            r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:stick","modifier":"test:absent"}]}]}"#,
        )],
    ),
    (
        "unbound_condition_in_table",
        &[(
            "data/test/loot_table/v.json",
            r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:stick","condition":"test:absent"}]}]}"#,
        )],
    ),
    (
        "unbound_int_in_modifier",
        &[(
            "data/test/item_modifier/v.json",
            r#"{"type":"minecraft:set_count","count":"test:absent"}"#,
        )],
    ),
    (
        "unbound_float_in_provider",
        &[(
            "data/test/context_float_provider/v.json",
            r#"{"type":"minecraft:conditional","condition":"test:predicate","on_true":"test:absent","on_false":1.0}"#,
        )],
    ),
    (
        "unbound_slot_source",
        &[(
            "data/test/slot_source/v.json",
            r#"{"type":"minecraft:limit_slots","slot_source":"test:absent","limit":1}"#,
        )],
    ),
    (
        "recursive_table",
        &[(
            "data/test/loot_table/v.json",
            r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:loot_table","value":"test:v"}]}]}"#,
        )],
    ),
    (
        "recursive_predicate",
        &[(
            "data/test/predicate/v.json",
            r#"{"type":"minecraft:inverted","term":"test:v"}"#,
        )],
    ),
    (
        "recursive_modifier",
        &[(
            "data/test/item_modifier/v.json",
            r#"{"type":"minecraft:sequence","functions":["test:v"]}"#,
        )],
    ),
    (
        "mutual_predicates",
        &[
            (
                "data/test/predicate/a.json",
                r#"{"type":"minecraft:inverted","term":"test:b"}"#,
            ),
            (
                "data/test/predicate/b.json",
                r#"{"type":"minecraft:inverted","term":"test:a"}"#,
            ),
        ],
    ),
    (
        "recursive_int",
        &[(
            "data/test/context_int_provider/v.json",
            r#"{"type":"minecraft:div","left":"test:v","right":1}"#,
        )],
    ),
    (
        "recursive_slot_source",
        &[(
            "data/test/slot_source/v.json",
            r#"{"type":"minecraft:limit_slots","slot_source":"test:v","limit":1}"#,
        )],
    ),
    (
        "recursive_through_modifier_and_table",
        &[
            (
                "data/test/loot_table/v.json",
                r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:stick","modifier":"test:v"}]}]}"#,
            ),
            (
                "data/test/item_modifier/v.json",
                r#"{"type":"minecraft:set_loot_table","type_":"x","name":"test:v"}"#,
            ),
        ],
    ),
    ("bad_json", &[("data/test/predicate/v.json", "{")]),
    (
        "unknown_function_type",
        &[(
            "data/test/item_modifier/v.json",
            r#"{"type":"minecraft:nope"}"#,
        )],
    ),
    (
        "unknown_condition_type",
        &[("data/test/predicate/v.json", r#"{"type":"minecraft:nope"}"#)],
    ),
    (
        "unknown_int_type",
        &[(
            "data/test/context_int_provider/v.json",
            r#"{"type":"minecraft:nope"}"#,
        )],
    ),
    (
        "unknown_item",
        &[(
            "data/test/loot_table/v.json",
            r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:nope"}]}]}"#,
        )],
    ),
    (
        "unknown_item_tag",
        &[(
            "data/test/predicate/v.json",
            r##"{"type":"minecraft:match_tool","predicate":{"items":"#test:absent"}}"##,
        )],
    ),
    ("missing_type", &[("data/test/predicate/v.json", "{}")]),
    (
        "extra_field",
        &[(
            "data/test/predicate/v.json",
            r#"{"type":"minecraft:all_of","terms":[],"extra":1}"#,
        )],
    ),
    (
        "mixed_function_list",
        &[(
            "data/test/item_modifier/v.json",
            r#"{"type":"minecraft:sequence","functions":["test:item_modifier",{"type":"minecraft:set_count","count":2}]}"#,
        )],
    ),
    (
        "named_function_list",
        &[(
            "data/test/item_modifier/v.json",
            r#"{"type":"minecraft:sequence","functions":["test:item_modifier"]}"#,
        )],
    ),
    (
        "tag_function_list",
        &[(
            "data/test/item_modifier/v.json",
            r##"{"type":"minecraft:sequence","functions":"#test:mods"}"##,
        )],
    ),
    (
        "missing_tag_function_list",
        &[(
            "data/test/item_modifier/v.json",
            r##"{"type":"minecraft:sequence","functions":"#test:absent"}"##,
        )],
    ),
    (
        "mixed_terms",
        &[(
            "data/test/predicate/v.json",
            r#"{"type":"minecraft:all_of","terms":["test:predicate",{"type":"minecraft:all_of","terms":[]}]}"#,
        )],
    ),
    (
        "named_terms",
        &[(
            "data/test/predicate/v.json",
            r#"{"type":"minecraft:any_of","terms":["test:predicate"]}"#,
        )],
    ),
    (
        "tag_terms",
        &[(
            "data/test/predicate/v.json",
            r##"{"type":"minecraft:any_of","terms":"#test:preds"}"##,
        )],
    ),
    (
        "missing_tag_terms",
        &[(
            "data/test/predicate/v.json",
            r##"{"type":"minecraft:any_of","terms":"#test:absent"}"##,
        )],
    ),
    (
        "parameter_set_mismatch",
        &[(
            "data/test/loot_table/v.json",
            r#"{"type":"minecraft:block","pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:stick","condition":{"type":"minecraft:killed_by_player"}}]}]}"#,
        )],
    ),
    ("empty_table", &[("data/test/loot_table/v.json", "{}")]),
    (
        "override_built_in_table",
        &[("data/minecraft/loot_table/blocks/stone.json", "{}")],
    ),
    (
        "inline_list_modifier_in_table",
        &[(
            "data/test/loot_table/v.json",
            r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:stick","modifier":[{"type":"minecraft:set_count","count":2}]}]}]}"#,
        )],
    ),
    (
        "mixed_list_modifier_in_table",
        &[(
            "data/test/loot_table/v.json",
            r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:stick","modifier":["test:item_modifier",{"type":"minecraft:set_count","count":2}]}]}]}"#,
        )],
    ),
    (
        "slot_source_missing_fields",
        &[(
            "data/test/slot_source/v.json",
            r#"{"type":"minecraft:limit_slots"}"#,
        )],
    ),
    (
        "filter_referenced_built_in_predicate",
        &[(
            "pack.mcmeta",
            r#"{"pack":{"description":"Fixture","min_format":121,"max_format":121},"filter":{"block":[{"namespace":"minecraft","path":"predicate/block/fast_cooking\\.json"}]}}"#,
        )],
    ),
    (
        "filter_unreferenced_built_in_table",
        &[(
            "pack.mcmeta",
            r#"{"pack":{"description":"Fixture","min_format":121,"max_format":121},"filter":{"block":[{"namespace":"minecraft","path":"loot_table/blocks/stone\\.json"}]}}"#,
        )],
    ),
];

pub(super) fn run(java: &str) -> Result<(), String> {
    let root = super::workspace_root()
        .join("target/vanilla")
        .join(format!("pack-elements-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).map_err(|e| e.to_string())?;
    let result = compare(java, &root);
    fs::remove_dir_all(root).map_err(|e| e.to_string())?;
    result
}

fn compare(java: &str, root: &Path) -> Result<(), String> {
    let mut selected = Vec::new();
    for (name, extra) in VARIANTS {
        let mut files: BTreeMap<&str, &str> = BASE.iter().copied().collect();
        files.extend(extra.iter().copied());
        let entries: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(path, text)| (*path, text.as_bytes()))
            .collect();
        super::pack_menu::write_pack(root, name, &entries)?;
        selected.push(format!("file/{name}"));
        selected.push(format!("file/{name}.zip"));
    }
    let mut child =
        super::official_program(java, "tools/mc-bamboo-vanilla/java/PackElementsOracle.java")?
            .arg(root)
            .args(&selected)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot run java: {e}"))?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;
    let mut differences = Vec::new();
    let (mut accepted, mut rejected, mut seen) = (0, 0, 0);
    for line in BufReader::new(stdout).lines() {
        let line = line.map_err(|e| e.to_string())?;
        let official: Value = serde_json::from_str(&line).map_err(|e| format!("{e}: {line}"))?;
        let pack = official["pack"].as_str().ok_or("line without a pack")?;
        seen += 1;
        let config = PackConfig {
            enabled: vec!["vanilla".into(), pack.to_owned()],
            disabled: selected
                .iter()
                .filter(|name| name.as_str() != pack)
                .cloned()
                .collect(),
        };
        let ours = mc_bamboo_game::loot_world_samples::candidate_names(root, &config);
        let official_rejected = official.get("rejected").and_then(Value::as_str);
        match (&ours, official_rejected) {
            (Err(_), Some(_)) => rejected += 1,
            (Ok(names), None) => {
                accepted += 1;
                let elements = serde_json::to_value(&names.elements).map_err(|e| e.to_string())?;
                let functions =
                    serde_json::to_value(&names.functions).map_err(|e| e.to_string())?;
                if elements != official["elements"] {
                    differences.push(format!(
                        "{pack}: elements {elements} / official {}",
                        official["elements"]
                    ));
                }
                if functions != official["functions"] {
                    differences.push(format!(
                        "{pack}: functions {functions} / official {}",
                        official["functions"]
                    ));
                }
            }
            (Err(error), None) => {
                differences.push(format!("{pack}: voided ({error}), official accepts it"));
            }
            (Ok(_), Some(reason)) => {
                differences.push(format!("{pack}: accepted, official voids it ({reason})"));
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() || seen != selected.len() {
        return Err(format!(
            "PackElementsOracle.java: {status}, {seen} of {} candidates reported",
            selected.len()
        ));
    }
    println!(
        "pack elements: {seen} candidates ({accepted} accepted, {rejected} voided on both sides), {} differences",
        differences.len()
    );
    for difference in &differences {
        println!("  {difference}");
    }
    if differences.is_empty() {
        Ok(())
    } else {
        Err(format!("{} candidates differ", differences.len()))
    }
}
