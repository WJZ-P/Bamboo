//! 用同一份目录包和归档对照工作台重载。
//! Compare a crafting table reload with identical directory and archive packs.

use serde_json::Value;
use std::{fs, io::Write, path::Path};
use zip::{ZipWriter, write::SimpleFileOptions};

fn compare(java: &str, root: &Path) -> Result<(), String> {
    let mut zip =
        ZipWriter::new(fs::File::create(root.join("probe.zip")).map_err(|e| e.to_string())?);
    for (path, bytes) in [
        (
            "pack.mcmeta",
            include_bytes!("../fixtures/menu-reload/pack.mcmeta").as_slice(),
        ),
        (
            "data/minecraft/recipe/stick.json",
            include_bytes!("../fixtures/menu-reload/data/minecraft/recipe/stick.json").as_slice(),
        ),
        ("data/minecraft/recipe/stone_bricks_from_stone_stonecutting.json",include_bytes!("../fixtures/menu-reload/data/minecraft/recipe/stone_bricks_from_stone_stonecutting.json").as_slice()),
        ("data/minecraft/recipe/netherite_axe_smithing.json",include_bytes!("../fixtures/menu-reload/data/minecraft/recipe/netherite_axe_smithing.json").as_slice()),
        ("data/probe/advancement/roster.json", include_bytes!("../fixtures/menu-reload/data/probe/advancement/roster.json").as_slice()),
        ("data/probe/function/award.mcfunction", include_bytes!("../fixtures/menu-reload/data/probe/function/award.mcfunction").as_slice()),
        ("data/probe/function/notify.mcfunction", include_bytes!("../fixtures/menu-reload/data/probe/function/notify.mcfunction").as_slice()),
    ] {
        let file = root.join("probe").join(path);
        fs::create_dir_all(file.parent().unwrap()).map_err(|e| e.to_string())?;
        fs::write(file, bytes).map_err(|e| e.to_string())?;
        zip.start_file(path, SimpleFileOptions::default())
            .map_err(|e| e.to_string())?;
        zip.write_all(bytes).map_err(|e| e.to_string())?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    for id in ["file/probe", "file/probe.zip"] {
        let output = super::official_program(java, super::MENU_SOURCE)?
            .arg("--pack-reload")
            .arg(root)
            .arg(id)
            .output()
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        let expected: Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
        let actual = mc_bamboo_game::replay_pack_menu(root, id)?;
        if expected != actual {
            return Err(format!("{id}: official {expected}, actual {actual}"));
        }
        println!("{id} {actual}, 0 differences");
    }
    Ok(())
}

pub(super) fn run(java: &str) -> Result<(), String> {
    let root = super::workspace_root()
        .join("target/vanilla")
        .join(format!("pack-menu-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).map_err(|e| e.to_string())?;
    let result = compare(java, &root);
    fs::remove_dir_all(root).map_err(|e| e.to_string())?;
    result
}
