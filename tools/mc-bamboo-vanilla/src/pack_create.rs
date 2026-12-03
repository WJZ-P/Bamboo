//! 对照建包的文件、错误和仓库发现。
//! Compare pack creation files, errors and repository discovery.

use std::{collections::BTreeMap, fs, io, path::Path};

use mc_bamboo_datapack::Repository;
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

fn actual(folder: &Path, id: &str) -> Value {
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
    repo.reload();
    let discovery = [
        before,
        repo.pack(target).is_some(),
        repo.is_selected(target),
    ];
    repo.set_selected(&["vanilla".into(), id.into(), target.into()]);
    json!([outcomes, discovery, repo.selected()])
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
    let output =
        super::official_program(java, "tools/mc-bamboo-vanilla/java/PackCreateOracle.java")?
            .arg(expected_root)
            .arg(id)
            .args(NAMES)
            .output()
            .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let expected: Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let got = actual(&actual_folder, id);
    if expected != got {
        return Err(format!("{id}: expected {expected}, got {got}"));
    }
    let mut tree = BTreeMap::new();
    let mut other = BTreeMap::new();
    contents(&expected_folder, &expected_folder, &mut tree).map_err(|e| e.to_string())?;
    contents(&actual_folder, &actual_folder, &mut other).map_err(|e| e.to_string())?;
    if tree != other
        || !tree.contains_key("new_pack/data")
        || !tree.contains_key("new_pack/pack.mcmeta")
    {
        return Err(format!(
            "{id}: generated directory trees or file bytes differed"
        ));
    }
    println!(
        "{id}: {} creation outcomes, {} filesystem entries, discovery {}, 0 differences",
        NAMES.len(),
        tree.len(),
        got[1]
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
