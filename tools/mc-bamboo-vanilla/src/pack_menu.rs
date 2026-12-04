//! 用同一份目录包和归档对照工作台重载。
//! Compare a crafting table reload with identical directory and archive packs.

use serde_json::Value;
use std::{fs, io::Write, path::Path};
use zip::{ZipWriter, write::SimpleFileOptions};

/// 属性表和成员是无序集合。保留每个元素、编码长度以及有序的切石机字节。
/// Keep every property and member, the original length, and the ordered stonecutter bytes.
fn canonical_recipe_packet(packet: &mut Value) -> Result<(), String> {
    use mc_bamboo_protocol::codec::Reader;
    let bytes = super::menu::unhex(packet.as_str().ok_or("missing recipe packet")?)?;
    let mut reader = Reader::new(&bytes);
    let read = |reader: &mut Reader<'_>| reader.varint().map_err(|e| e.to_string());
    let id = read(&mut reader)?;
    if id != mc_bamboo_data::packets::play::clientbound::UPDATE_RECIPES {
        return Err("missing update_recipes".into());
    }
    let mut properties = std::collections::BTreeMap::new();
    for _ in 0..read(&mut reader)? {
        let key = reader.string(32767).map_err(|e| e.to_string())?.to_owned();
        let mut members = (0..read(&mut reader)?)
            .map(|_| read(&mut reader))
            .collect::<Result<Vec<_>, _>>()?;
        members.sort_unstable();
        if properties.insert(key, members).is_some() {
            return Err("duplicate property set".into());
        }
    }
    *packet = serde_json::json!([id, bytes.len(), properties, reader.remaining()]);
    Ok(())
}

fn canonicalize(report: &mut Value) -> Result<(), String> {
    canonical_recipe_packet(&mut report["reloadPayloads"][0])?;
    for row in report["lifecycle"]["switches"]
        .as_array_mut()
        .ok_or("missing pack switches")?
    {
        canonical_recipe_packet(&mut row["sync"][1])?;
    }
    canonical_recipe_packet(&mut report["lifecycle"]["join"][1])
}

pub(super) fn write_pack(root: &Path, name: &str, entries: &[(&str, &[u8])]) -> Result<(), String> {
    let mut zip = ZipWriter::new(
        fs::File::create(root.join(format!("{name}.zip"))).map_err(|e| e.to_string())?,
    );
    for &(path, bytes) in entries {
        let file = root.join(name).join(path);
        fs::create_dir_all(file.parent().unwrap()).map_err(|e| e.to_string())?;
        fs::write(file, bytes).map_err(|e| e.to_string())?;
        zip.start_file(path, SimpleFileOptions::default())
            .map_err(|e| e.to_string())?;
        zip.write_all(bytes).map_err(|e| e.to_string())?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

fn compare(java: &str, root: &Path) -> Result<(), String> {
    let entries = [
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
        ("data/probe/recipe/token.json", include_bytes!("../fixtures/menu-reload/data/probe/recipe/token.json").as_slice()),
        ("data/probe/recipe/prize.json", include_bytes!("../fixtures/menu-reload/data/probe/recipe/prize.json").as_slice()),
        ("data/probe/advancement/craft.json", include_bytes!("../fixtures/menu-reload/data/probe/advancement/craft.json").as_slice()),
        ("data/probe/advancement/roster.json", include_bytes!("../fixtures/menu-reload/data/probe/advancement/roster.json").as_slice()),
        ("data/probe/function/award.mcfunction", include_bytes!("../fixtures/menu-reload/data/probe/function/award.mcfunction").as_slice()),
        ("data/probe/function/notify.mcfunction", include_bytes!("../fixtures/menu-reload/data/probe/function/notify.mcfunction").as_slice()),
        ("data/probe/tags/item/earth.json",include_bytes!("../fixtures/menu-reload/data/probe/tags/item/earth.json").as_slice()),
    ];
    write_pack(root, "probe", &entries)?;
    write_pack(root, "broken", &[entries[0], ("data/probe/advancement/broken.json", br#"{"display":{"icon":{"id":"minecraft:dirt"},"title":"Broken","description":"Broken"},"criteria":{"made":{"trigger":"minecraft:impossible"}}}"#)])?;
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
        let mut expected: Value =
            serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
        let mut actual = mc_bamboo_game::replay_pack_menu(root, id)?;
        canonicalize(&mut expected)?;
        canonicalize(&mut actual)?;
        if expected != actual {
            return Err(format!("{id}: official {expected}, actual {actual}"));
        }
        let recipients = actual["craft"]["packets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|messages| messages.as_array().unwrap().len())
            .collect::<Vec<_>>();
        println!(
            "{id}: craft {}, recipient packet counts {recipients:?}, 0 differences",
            actual["craft"]["take"]
        );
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
