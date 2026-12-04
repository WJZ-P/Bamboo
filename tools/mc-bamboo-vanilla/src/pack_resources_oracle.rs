//! 比较同一包栈中的文件键、来源、顺序和 JSON。
//! Compare keys, origins, ordering and JSON in the same pack stack.

use std::{path::Path, process::Command};

use mc_bamboo_datapack::{Repository, Resource, ResourceManager};

pub(crate) fn run(mut command: Command, folder: &str, selection: &[&str]) -> Result<(), String> {
    if selection.is_empty() {
        return Err("expected at least one selected pack id".to_owned());
    }
    let folder = Path::new(folder)
        .canonicalize()
        .map_err(|err| err.to_string())?;
    let mut repository = Repository::new(Some(folder.clone()));
    let sources = repository.reload();
    sources
        .validate(|id| selection.contains(&id))
        .map_err(|err| err.to_string())?;
    let ids: Vec<_> = selection.iter().map(|&id| id.to_owned()).collect();
    repository.set_selected(&ids);
    if repository.selected() != ids {
        return Err(format!("selection: {:?}", repository.selected()));
    }
    let resources = ResourceManager::new(
        repository.selected_packs(),
        &sources,
        mc_bamboo_data::PACK_FILES,
    )
    .map_err(|err| err.to_string())?;
    let result = command
        .arg(folder)
        .args(selection)
        .output()
        .map_err(|err| err.to_string())?;
    if !result.status.success() {
        return Err(String::from_utf8_lossy(&result.stderr).into_owned());
    }
    let stdout = std::str::from_utf8(&result.stdout).map_err(|err| err.to_string())?;
    let mut official = stdout.lines();
    let mut count = 0;
    let winners = [
        "recipe",
        "advancement",
        "loot_table",
        "predicate",
        "item_modifier",
        "context_int_provider",
        "context_float_provider",
        "slot_source",
    ]
    .into_iter()
    .flat_map(|dir| resources.list(dir, ".json"));
    let tags = resources.list_stacks("tags", ".json").into_iter().flatten();
    for resource in winners.chain(tags) {
        let line = official
            .next()
            .ok_or_else(|| format!("missing official row at {}", resource.path))?;
        let expected: [String; 3] = serde_json::from_str(line).map_err(|err| err.to_string())?;
        let actual = row(resource)?;
        if expected != actual {
            return Err(format!(
                "row {count}: expected {expected:?}, got {actual:?}"
            ));
        }
        count += 1;
    }
    if let Some(extra) = official.next() {
        return Err(format!("unexpected official row {extra}"));
    }
    println!("{count} ordered resource rows, 0 differences");
    Ok(())
}

fn row(resource: Resource) -> Result<[String; 3], String> {
    let bytes = resource.read().map_err(|err| err.to_string())?;
    let json = std::str::from_utf8(&bytes)
        .map_err(|err| err.to_string())?
        .lines()
        .map(str::trim)
        .collect();
    Ok([
        format!("{}:{}", resource.namespace, resource.path),
        resource.pack,
        json,
    ])
}
