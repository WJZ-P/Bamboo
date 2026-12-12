use super::*;
use crate::{
    datapack::world_registries::ChangeKind,
    world_gen_settings::{encode, with_all_stems},
    world_options::{LevelType, WorldGenConfig},
};

fn conflicts(changes: &[Change], settings: &Tag, preset: Option<&str>) -> Vec<String> {
    super::conflicts(changes, settings, preset, None)
}

fn change(registry: &'static str, key: &str, kind: ChangeKind) -> Change {
    Change {
        registry,
        key: key.to_owned(),
        kind,
        pack: "file/probe".to_owned(),
    }
}

fn normal() -> Tag {
    with_all_stems(encode(&WorldGenConfig {
        level_type: LevelType::Normal,
        ..Default::default()
    }))
}

fn one(registry: &'static str, key: &str, kind: ChangeKind, settings: &Tag) -> Vec<String> {
    conflicts(&[change(registry, key, kind)], settings, None)
}

/// 三个维度沿引用走到的定义：stem 直接引用的、几层引用之后的、官方代码按名字取的。
/// Definitions the three dimensions reach: referenced by the stem, several references deep, and
/// looked up by name in official code.
#[test]
fn definitions_in_use_are_reported_with_pack_registry_key_and_dimension() {
    let settings = normal();
    assert_eq!(
        one(
            "minecraft:worldgen/noise_settings",
            "minecraft:overworld",
            ChangeKind::Replaced,
            &settings
        ),
        [
            "file/probe replaces minecraft:worldgen/noise_settings minecraft:overworld (used by dimension minecraft:overworld)"
        ]
    );
    assert_eq!(
        one(
            "minecraft:dimension_type",
            "minecraft:the_nether",
            ChangeKind::Filtered,
            &settings
        ),
        [
            "file/probe filters out minecraft:dimension_type minecraft:the_nether (used by dimension minecraft:the_nether)"
        ]
    );
    // 包里的 `dimension/the_end.json` 盖过存档里的 stem。
    // A pack's `dimension/the_end.json` wins over the saved stem.
    assert_eq!(
        one(
            "minecraft:dimension",
            "minecraft:the_end",
            ChangeKind::Added,
            &settings
        ),
        [
            "file/probe adds minecraft:dimension minecraft:the_end (used by dimension minecraft:the_end)"
        ]
    );
    for (registry, key) in [
        // 噪声设置 → 密度函数 → 密度函数。
        (
            "minecraft:worldgen/density_function",
            "minecraft:overworld/continents",
        ),
        // 噪声设置 → 地表规则 → 地表规则。
        (
            "minecraft:worldgen/material_rule",
            "minecraft:bedrock_floor",
        ),
        // 群系 → 放置地物 → 地物。
        ("minecraft:worldgen/placed_feature", "minecraft:acacia"),
        ("minecraft:worldgen/feature", "minecraft:acacia"),
        ("minecraft:worldgen/carver", "minecraft:cave"),
        // 群系源预设 → 群系；末地群系源写在官方代码里。
        ("minecraft:worldgen/biome", "minecraft:plains"),
        ("minecraft:worldgen/biome", "minecraft:end_barrens"),
        // 官方代码按名字取的噪声，核心定义里没有任何引用。
        ("minecraft:worldgen/noise", "minecraft:surface_secondary"),
        // 结构集 → 结构 → 模板池 → 处理器列表。
        ("minecraft:worldgen/structure_set", "minecraft:strongholds"),
        ("minecraft:worldgen/structure", "minecraft:stronghold"),
        ("minecraft:worldgen/template_pool", "minecraft:empty"),
        (
            "minecraft:worldgen/processor_list",
            "minecraft:mossify_10_percent",
        ),
    ] {
        let hits = one(registry, key, ChangeKind::Replaced, &settings);
        assert_eq!(hits.len(), 1, "{registry} {key}: {hits:?}");
        assert!(
            hits[0].starts_with(&format!(
                "file/probe replaces {registry} {key} (used by dimension "
            )),
            "{hits:?}"
        );
    }
    // 包新增的结构集也会被生成器遍历到。
    // A structure set a pack adds is walked by the generator as well.
    assert_eq!(
        one(
            "minecraft:worldgen/structure_set",
            "probe:forts",
            ChangeKind::Added,
            &settings
        )
        .len(),
        1
    );
}

/// 没有维度用到的定义、以及世界生成之外的表，不算冲突。
/// Definitions no dimension uses, and tables outside world generation, are not conflicts.
#[test]
fn definitions_not_in_use_are_left_to_the_warning() {
    let settings = normal();
    let unused = [
        change(
            "minecraft:worldgen/noise_settings",
            "minecraft:caves",
            ChangeKind::Replaced,
        ),
        change(
            "minecraft:worldgen/noise_settings",
            "minecraft:amplified",
            ChangeKind::Replaced,
        ),
        change(
            "minecraft:worldgen/density_function",
            "minecraft:overworld_amplified/depth",
            ChangeKind::Replaced,
        ),
        change(
            "minecraft:worldgen/material_rule",
            "minecraft:overworld_caves",
            ChangeKind::Filtered,
        ),
        change(
            "minecraft:dimension_type",
            "minecraft:overworld_caves",
            ChangeKind::Replaced,
        ),
        change("minecraft:dimension", "probe:moon", ChangeKind::Added),
        change(
            "minecraft:worldgen/noise_settings",
            "probe:spare",
            ChangeKind::Added,
        ),
        change(
            "minecraft:worldgen/world_preset",
            "minecraft:normal",
            ChangeKind::Replaced,
        ),
        change(
            "minecraft:worldgen/flat_level_generator_preset",
            "minecraft:classic_flat",
            ChangeKind::Replaced,
        ),
        change("minecraft:wolf_variant", "probe:blue", ChangeKind::Added),
        change(
            "minecraft:enchantment",
            "minecraft:sharpness",
            ChangeKind::Replaced,
        ),
    ];
    assert_eq!(conflicts(&unused, &settings, None), [] as [String; 0]);
}

/// 用到什么跟着本世界的设置走：放大化世界用自己的噪声设置，新世界还要看所选的预设。
/// What is in use follows this world's settings: an amplified world uses its own noise settings,
/// and a new world also depends on the chosen preset.
#[test]
fn the_settings_of_this_world_decide_what_is_in_use() {
    let amplified = with_all_stems(encode(&WorldGenConfig {
        level_type: LevelType::Amplified,
        ..Default::default()
    }));
    let settings = |key: &str| {
        change(
            "minecraft:worldgen/noise_settings",
            key,
            ChangeKind::Replaced,
        )
    };
    assert_eq!(
        conflicts(&[settings("minecraft:overworld")], &amplified, None),
        [] as [String; 0]
    );
    assert_eq!(
        conflicts(&[settings("minecraft:amplified")], &amplified, None).len(),
        1
    );
    assert_eq!(
        conflicts(&[settings("minecraft:amplified")], &normal(), None),
        [] as [String; 0]
    );

    let preset = change(
        "minecraft:worldgen/world_preset",
        "minecraft:normal",
        ChangeKind::Replaced,
    );
    assert_eq!(
        conflicts(
            std::slice::from_ref(&preset),
            &normal(),
            Some("minecraft:normal")
        ),
        [
            "file/probe replaces minecraft:worldgen/world_preset minecraft:normal (used by the new world)"
        ]
    );
    assert_eq!(
        conflicts(&[preset], &normal(), Some("minecraft:flat")),
        [] as [String; 0]
    );
}

/// 存档里内联写的噪声设置：里面出现的键也算用到。
/// Noise settings written inline in the save: the keys inside count as in use too.
#[test]
fn inline_settings_in_the_save_are_followed() {
    let Tag::Compound(mut fields) = normal() else {
        unreachable!()
    };
    let replace = |tag: &mut Tag| {
        let Tag::Compound(dimensions) = tag else {
            unreachable!()
        };
        let Tag::Compound(overworld) = &mut dimensions
            .iter_mut()
            .find(|(key, _)| key == "minecraft:overworld")
            .unwrap()
            .1
        else {
            unreachable!()
        };
        let Tag::Compound(generator) = &mut overworld
            .iter_mut()
            .find(|(key, _)| key == "generator")
            .unwrap()
            .1
        else {
            unreachable!()
        };
        generator
            .iter_mut()
            .find(|(key, _)| key == "settings")
            .unwrap()
            .1 = Tag::Compound(vec![(
            "final_density".to_owned(),
            Tag::String("minecraft:overworld_amplified/depth".to_owned()),
        )]);
    };
    replace(
        &mut fields
            .iter_mut()
            .find(|(key, _)| key == "dimensions")
            .unwrap()
            .1,
    );
    let settings = Tag::Compound(fields);
    let function = change(
        "minecraft:worldgen/density_function",
        "minecraft:overworld_amplified/depth",
        ChangeKind::Replaced,
    );
    assert_eq!(
        conflicts(std::slice::from_ref(&function), &settings, None),
        [
            "file/probe replaces minecraft:worldgen/density_function minecraft:overworld_amplified/depth (used by dimension minecraft:overworld)"
        ]
    );
    assert_eq!(conflicts(&[function], &normal(), None), [] as [String; 0]);
}
