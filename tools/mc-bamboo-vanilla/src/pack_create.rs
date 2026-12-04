//! 对照建包的文件、错误和仓库发现。
//! Compare pack creation files, errors and repository discovery.

use std::{collections::BTreeMap, fs, io, path::Path};

use mc_bamboo_datapack::{PackConfig, Repository};
use serde_json::{Value, json};

const NAMES: &[&str] = &[
    "new_pack",
    "new_pack",
    "occupied",
    ".",
    "..",
    "",
    "a/b",
    "UPPER",
    "con",
    "com3.cfg",
    "ends.",
    "com0",
    "nul.txt",
    "clock$",
    "inner.space",
    "pair.zip",
];

fn contents(
    root: &Path,
    path: &Path,
    tree: &mut BTreeMap<String, Option<Vec<u8>>>,
) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let child = entry.path();
        let key = child
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if entry.file_type()?.is_dir() {
            tree.insert(key, None);
            contents(root, &child, tree)?;
        } else {
            tree.insert(key, Some(fs::read(child)?));
        }
    }
    Ok(())
}

fn actual(folder: &Path, id: &str) -> (Value, PackConfig) {
    let mut repo = Repository::new(Some(folder.to_owned()));
    repo.reload();
    repo.set_selected(&["vanilla".into(), id.into()]);
    let outcomes: Vec<_> = NAMES
        .iter()
        .map(|name| {
            repo.create_pack(name, &json!("Test\u{2028}包"))
                .map_or_else(|e| e.translation_key(), |()| "created")
        })
        .collect();
    let target = "file/new_pack";
    let before = repo.pack(target).is_some();
    repo.list_created();
    let discovery = [
        before,
        repo.pack(target).is_some(),
        repo.is_selected(target),
    ];
    repo.set_selected(&["vanilla".into(), id.into(), target.into()]);
    (json!([outcomes, discovery, repo.selected()]), repo.config())
}

fn commands() -> Vec<String> {
    let mut cases = Vec::new();
    let long = "x".repeat(300);
    for (i, prefix) in [
        "",
        "execute store success score #success result run ",
        "execute store result score #result result run ",
        "execute store success score #success result store result score #result result run ",
    ]
    .iter()
    .enumerate()
    {
        for name in [format!("fresh_{i}"), "occupied".to_owned(), long.clone()] {
            cases.push(format!(r#"{prefix}datapack create {name} "Test""#));
        }
    }
    cases.push(r#"datapack create styled {text:"Test",bold:true}"#.to_owned());
    cases.push(
        r##"datapack create dynamic {score:{name:"#result",objective:"result"}}"##.to_owned(),
    );
    for i in 0..128 {
        for path in ["action", "dispatch"] {
            cases.push(format!(r#"datapack create timed_{path}_{i} "Test""#));
        }
    }
    cases
}

fn compare(java: &str, root: &Path, id: &str) -> Result<(), String> {
    let expected_root = root.join("official");
    let expected_folder = expected_root.join("world/datapacks");
    let actual_folder = root.join("actual/world/datapacks");
    fs::create_dir_all(&expected_folder).map_err(|e| e.to_string())?;
    let metadata = br#"{"pack":{"description":"fixture","min_format":121,"max_format":121}}"#;
    super::pack_menu::write_pack(&expected_folder, "fixture", &[("pack.mcmeta", metadata)])?;
    fs::write(expected_folder.join("occupied"), b"occupied").map_err(|e| e.to_string())?;
    fs::create_dir_all(actual_folder.join("fixture")).map_err(|e| e.to_string())?;
    for path in ["fixture/pack.mcmeta", "fixture.zip", "occupied"] {
        fs::copy(expected_folder.join(path), actual_folder.join(path))
            .map_err(|e| e.to_string())?;
    }
    let commands = commands();
    let output =
        super::official_program(java, "tools/mc-bamboo-vanilla/java/PackCreateOracle.java")?
            .arg(expected_root)
            .arg(id)
            .arg(serde_json::to_string(&commands).unwrap())
            .args(NAMES)
            .output()
            .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let expected: Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let (configured, config) = actual(&actual_folder, id);
    if expected.as_array().and_then(|a| a.get(..3)) != configured.as_array().map(Vec::as_slice) {
        return Err(format!(
            "{id}: creation or discovery differed: {configured}"
        ));
    }
    let rows = mc_bamboo_game::command::replay_pack_create(&actual_folder, &config, &commands)
        .map_err(|e| e.to_string())?;
    let expected_rows = expected[3].as_array().ok_or("missing command results")?;
    if rows.len() != expected_rows.len() {
        return Err(format!("{id}: command counts differed"));
    }
    for ((command, row), expected) in commands.iter().zip(&rows).zip(expected_rows) {
        let got = json!([row.feedback, row.scores]);
        if &got != expected {
            return Err(format!("{id}: {command}: expected {expected}, got {got}"));
        }
    }
    for path in ["action", "dispatch"] {
        let prefix = format!("datapack create timed_{path}_");
        let mut times: Vec<_> = commands
            .iter()
            .zip(&rows)
            .filter(|(command, _)| command.starts_with(&prefix))
            .map(|(_, row)| row.elapsed)
            .collect();
        times.sort_unstable();
        println!(
            "{id}: {} command sequences, {} synchronous creates ({path}), median {:?}, max {:?}",
            rows.len(),
            times.len(),
            (times[63] + times[64]) / 2,
            times[127]
        );
    }
    let mut tree = BTreeMap::new();
    let mut other = BTreeMap::new();
    contents(&expected_folder, &expected_folder, &mut tree).map_err(|e| e.to_string())?;
    contents(&actual_folder, &actual_folder, &mut other).map_err(|e| e.to_string())?;
    if tree != other
        || !tree.contains_key("new_pack/data")
        || !tree.contains_key("new_pack/pack.mcmeta")
    {
        let first = tree
            .iter()
            .find(|(key, val)| other.get(*key) != Some(*val))
            .map(|(key, v)| {
                (
                    key,
                    v.as_ref().map(|s| String::from_utf8_lossy(s)),
                    other
                        .get(key)
                        .and_then(|v| v.as_ref())
                        .map(|s| String::from_utf8_lossy(s)),
                )
            });
        return Err(format!(
            "{id}: generated directory trees or file bytes differed: {first:?}"
        ));
    }
    println!(
        "{id}: {} creation outcomes, {} filesystem entries, discovery {}, 0 differences",
        NAMES.len(),
        tree.len(),
        configured[1]
    );
    Ok(())
}

pub(super) fn run(java: &str) -> Result<(), String> {
    let root = super::workspace_root()
        .join("target/vanilla")
        .join(format!("pack-create-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).map_err(|e| e.to_string())?;
    let result = ["file/fixture", "file/fixture.zip"]
        .into_iter()
        .enumerate()
        .try_for_each(|(i, id)| compare(java, &root.join(i.to_string()), id));
    fs::remove_dir_all(root).map_err(|e| e.to_string())?;
    result
}
