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
            "data/minecraft/tags/timeline/in_overworld.json",
            br#"{"values":["test:appearance"]}"#,
        ),
        (
            "data/test/timeline/appearance.json",
            br##"{"clock":"minecraft:overworld","period_ticks":100,"tracks":{
                "minecraft:visual/water_fog_end_distance":{"modifier":"add","keyframes":[{"ticks":25,"value":-20},{"ticks":75,"value":-60}]},
                "minecraft:audio/music_volume":{"modifier":"multiply","keyframes":[{"ticks":0,"value":0.25}]},
                "minecraft:visual/ambient_light_color":{"keyframes":[{"ticks":0,"value":"#336699"}]}
            }}"##,
        ),
        (
            "data/test/tags/item/input.json",
            br#"{"values":["minecraft:stick"]}"#,
        ),
        // 按名字引用的谓词、修饰器和数值提供器：场景里用名字引用它们，结果要和官方一样。
        // Predicates, modifiers and number providers referred to by name: the scenarios
        // use them by name and must give the official results.
        (
            "data/test/predicate/never.json",
            br#"{"type":"minecraft:random_chance","chance":0.0}"#,
        ),
        (
            "data/test/predicate/sight.json",
            br#"{"type":"minecraft:entity_properties","entity":"this","predicate":{"minecraft:type_specific/player":{"looking_at":{"targeted_entity":{"entity_type":"minecraft:pig"},"vehicle":{"passenger":{"targeted_entity":{"entity_type":"minecraft:pig"}}}}}}}"#,
        ),
        (
            "data/test/predicate/always.json",
            br#"{"type":"minecraft:inverted","term":"test:never"}"#,
        ),
        (
            "data/test/item_modifier/book.json",
            br#"{"type":"minecraft:copy_custom_data","source":"block_entity","ops":[{"source":"Book.id","target":"title","op":"replace"},{"source":"Page","target":"page","op":"replace"},{"source":"id","target":"kind","op":"replace"}]}"#,
        ),
        (
            "data/test/item_modifier/three.json",
            br#"{"type":"minecraft:set_count","count":3}"#,
        ),
        (
            "data/test/item_modifier/plus_count.json",
            br#"{"type":"minecraft:set_count","count":"test:count","add":true}"#,
        ),
        (
            "data/test/item_modifier/gated.json",
            br#"{"type":"minecraft:sequence","functions":[{"type":"minecraft:set_count","count":9,"condition":"test:always"},{"type":"minecraft:set_count","count":2,"condition":"test:never"}]}"#,
        ),
        ("data/test/context_int_provider/count.json", b"6"),
        (
            "data/test/slot_source/tail.json",
            br#"{"type":"minecraft:slot_range","slots":"container.2"}"#,
        ),
        (
            "data/test/context_int_provider/by_block.json",
            br#"{"type":"minecraft:conditional","condition":"minecraft:block/fast_cooking","on_true":7,"on_false":"test:count"}"#,
        ),
        // 改内置的烹饪 / 酿造常量：煤的燃烧时间、普通炉子的除数、快速炉判定和酿造次数。
        // Changed built-in cooking / brewing constants: the burn time of coal, the divisor
        // of normal furnaces, the fast furnace test and the brewing uses.
        (
            "data/minecraft/context_int_provider/cooking/time_coal.json",
            br#"{"type":"minecraft:div","left":900,"right":{"type":"minecraft:conditional","condition":"minecraft:block/fast_cooking","on_false":"minecraft:cooking/normal_burn_time_reduction_factor","on_true":"minecraft:cooking/fast_burn_time_reduction_factor"}}"#,
        ),
        (
            "data/minecraft/context_int_provider/cooking/fast_burn_time_reduction_factor.json",
            b"3",
        ),
        (
            "data/minecraft/predicate/block/fast_cooking.json",
            br#"{"type":"minecraft:match_block","blocks":["minecraft:smoker"]}"#,
        ),
        (
            "data/minecraft/context_int_provider/brewing/uses_default.json",
            b"33",
        ),
        (
            "data/minecraft/context_float_provider/brewing/speed_default.json",
            b"1.5",
        ),
        (
            "data/minecraft/context_float_provider/cooking/fast_speed_multiplier.json",
            b"4.0",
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
        // 第二遍下着雷雨，只比较受天气层影响的属性。
        // The second pass runs in a thunderstorm and compares the attributes its layers touch.
        for (cases, weather) in [("functions.json", None), ("weather.json", Some((1.0, 0.5)))] {
            println!(
                "{selected}{}",
                if weather.is_some() { " (storm)" } else { "" }
            );
            let mut command = super::official_program(java, super::LOOT_ORACLE_SOURCE)?;
            if weather.is_some() {
                command.arg("--weather");
            }
            mc_bamboo_game::loot_world_samples::with_packs(
                root,
                &config,
                weather,
                |world, recipes, views| {
                    super::loot_oracle::pack_functions(
                        command,
                        root,
                        selected,
                        &fixture.join(cases),
                        world,
                        recipes,
                        views,
                    )
                },
            )
            .map_err(|error| error.to_string())??;
        }
    }
    Ok(())
}
