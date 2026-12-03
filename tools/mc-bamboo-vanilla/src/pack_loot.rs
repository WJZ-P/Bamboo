//! 在同一组目录包、归档包上比较实际掉落。
//! Compare loot evaluation with the same directory and archive packs.

use std::{fs, path::Path};

use mc_bamboo_datapack::PackConfig;

pub(super) fn run(java: &str) -> Result<(), String> {
    let root = super::workspace_root()
        .join("target/vanilla")
        .join(format!("pack-loot-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).map_err(|error| error.to_string())?;
    let result = compare(java, &root);
    fs::remove_dir_all(root).map_err(|error| error.to_string())?;
    result
}

fn compare(java: &str, root: &Path) -> Result<(), String> {
    let fixture = super::workspace_root().join("tools/mc-bamboo-vanilla/fixtures/pack-loot");
    let meta = br#"{"pack":{"description":"Smelting","min_format":121,"max_format":121}}"#;
    let recipe = fs::read(fixture.join("smelting.json")).map_err(|error| error.to_string())?;
    let entries: &[(&str, &[u8])] = &[
        ("pack.mcmeta", meta),
        ("data/test/recipe/first.json", &recipe),
        (
            "data/test/tags/item/input.json",
            br#"{"values":["minecraft:stick"]}"#,
        ),
    ];
    super::pack_menu::write_pack(root, "fixture", entries)?;
    for (selected, disabled) in [
        ("file/fixture", "file/fixture.zip"),
        ("file/fixture.zip", "file/fixture"),
    ] {
        let config = PackConfig {
            enabled: vec!["vanilla".into(), selected.into()],
            disabled: vec![disabled.into()],
        };
        println!("{selected}");
        let command = super::official_program(java, super::LOOT_ORACLE_SOURCE)?;
        mc_bamboo_game::loot_world_samples::with_packs(root, &config, |world| {
            super::loot_oracle::pack_functions(
                command,
                root,
                selected,
                &fixture.join("functions.json"),
                world,
            )
        })
        .map_err(|error| error.to_string())??;
    }
    Ok(())
}
