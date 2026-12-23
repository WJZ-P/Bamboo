//! `data/minecraft/world_gen_settings.dat` 的 `data` 复合标签读写。
//!
//! 形状照官方 `WorldGenSettings.CODEC`：`seed` / `generate_structures` /
//! `bonus_chest` 三个 `WorldOptions` 字段，加 `dimensions` 里三个维度的 `LevelStem`
//! （`type` + `generator`，`WorldGenSettings.of` 取整张 `LEVEL_STEM` 注册表）。主世界的
//! `generator` 要么是 `minecraft:flat`（`FlatLevelGeneratorSettings` 的 `settings`），要么是
//! `minecraft:noise`（`biome_source` + `settings` 注册名）；下界、末地在官方的每个世界预设里都是
//! 同一份噪声生成器（下界多噪声预设 / `TheEndBiomeSource`）。
//! 新世界把它写进 `data/`，读档时从存档里取种子和世界类型而不是重新用
//! `server.properties`（官方也是这样固定随机种子的）。
//!
//! Read/write the `data` compound of `data/minecraft/world_gen_settings.dat`.
//! Shape follows vanilla `WorldGenSettings.CODEC`: the three `WorldOptions`
//! fields (`seed` / `generate_structures` / `bonus_chest`) plus the three
//! dimensions' `LevelStem`s in `dimensions` (`type` + `generator`;
//! `WorldGenSettings.of` takes the whole `LEVEL_STEM` registry). The overworld
//! generator is either `minecraft:flat` (a `FlatLevelGeneratorSettings`
//! `settings`) or `minecraft:noise` (`biome_source` + a `settings` id); every
//! vanilla world preset gives the nether and end the same noise generators (the
//! nether multi-noise preset / `TheEndBiomeSource`). A new world writes it to
//! `data/`; on reload the seed and level type come from it rather than from
//! `server.properties` (this is how vanilla fixes a random seed too).

use mc_bamboo_data::{block_by_name, block_of_state, registries};
use mc_bamboo_nbt::Tag;

use crate::world_options::{FlatSettings, LevelType, WorldGenConfig};

/// 从复合标签里按名字取一个字段。
/// Get a field by name from a compound tag.
fn field<'a>(tag: &'a Tag, key: &str) -> Option<&'a Tag> {
    match tag {
        Tag::Compound(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn string<'a>(tag: &'a Tag, key: &str) -> Option<&'a str> {
    match field(tag, key)? {
        Tag::String(value) => Some(value),
        _ => None,
    }
}

fn long(tag: &Tag, key: &str) -> Option<i64> {
    match field(tag, key)? {
        Tag::Long(value) => Some(*value),
        _ => None,
    }
}

fn boolean(tag: &Tag, key: &str, default: bool) -> bool {
    match field(tag, key) {
        Some(Tag::Byte(value)) => *value != 0,
        _ => default,
    }
}

/// 把一局的世界生成参数编成官方 `WorldGenSettings` 的 `data` 复合标签。
///
/// Encode a session's world-gen config into the official `WorldGenSettings` `data` compound.
pub fn encode(config: &WorldGenConfig) -> Tag {
    let generator = if config.level_type.is_flat() {
        flat_generator(config)
    } else {
        noise_generator(
            config
                .level_type
                .settings_id()
                .unwrap_or("minecraft:overworld"),
        )
    };
    let overworld = Tag::Compound(vec![
        ("type".to_owned(), string_tag("minecraft:overworld")),
        ("generator".to_owned(), generator),
    ]);
    let mut dimensions = vec![("minecraft:overworld".to_owned(), overworld)];
    dimensions.extend(other_stems());
    Tag::Compound(vec![
        ("bonus_chest".to_owned(), Tag::Byte(0)),
        ("seed".to_owned(), Tag::Long(config.seed)),
        (
            "generate_structures".to_owned(),
            Tag::Byte(i8::from(config.generate_structures)),
        ),
        ("dimensions".to_owned(), Tag::Compound(dimensions)),
    ])
}

/// 下界、末地的 `LevelStem`（`WorldPresets$Bootstrap`：每个世界预设都一样）。
///
/// The nether and end `LevelStem`s (`WorldPresets$Bootstrap`: the same in every
/// world preset).
fn other_stems() -> [(String, Tag); 2] {
    let stem = |dimension_type: &str, biome_source: Tag, settings: &str| {
        Tag::Compound(vec![
            ("type".to_owned(), string_tag(dimension_type)),
            (
                "generator".to_owned(),
                Tag::Compound(vec![
                    ("type".to_owned(), string_tag("minecraft:noise")),
                    ("biome_source".to_owned(), biome_source),
                    ("settings".to_owned(), string_tag(settings)),
                ]),
            ),
        ])
    };
    [
        (
            "minecraft:the_nether".to_owned(),
            stem(
                "minecraft:the_nether",
                Tag::Compound(vec![
                    ("type".to_owned(), string_tag("minecraft:multi_noise")),
                    ("preset".to_owned(), string_tag("minecraft:nether")),
                ]),
                "minecraft:nether",
            ),
        ),
        (
            "minecraft:the_end".to_owned(),
            stem(
                "minecraft:the_end",
                Tag::Compound(vec![("type".to_owned(), string_tag("minecraft:the_end"))]),
                "minecraft:end",
            ),
        ),
    ]
}

/// 读档读到的 `data` 原样写回。只有主世界一项的（Bamboo 以前写的，那时只有主世界）补上下界、
/// 末地的 `LevelStem`（现在三个维度一直存在）；别的形状（官方存档、带自定义维度的）一项不动。
///
/// Write a loaded `data` back verbatim. One holding only the overworld (what
/// Bamboo wrote while it had only the overworld) gains the nether and end
/// `LevelStem`s (all three dimensions now always exist); any other shape
/// (vanilla saves, custom dimensions) is left as it is.
pub fn with_all_stems(data: Tag) -> Tag {
    let Tag::Compound(mut fields) = data else {
        return data;
    };
    if let Some((_, Tag::Compound(dimensions))) =
        fields.iter_mut().find(|(key, _)| key == "dimensions")
        && let [(only, _)] = dimensions.as_slice()
        && only == "minecraft:overworld"
    {
        dimensions.extend(other_stems());
    }
    Tag::Compound(fields)
}

/// 检查这次实际使用的维度层时保留其他维度的全部引用。
/// Preserve all other dimensions' references when checking the effective overworld stem.
pub(crate) fn with_overworld(mut saved: Tag, config: &WorldGenConfig) -> Tag {
    let generated = encode(config);
    if let Some(next) =
        field(&generated, "dimensions").and_then(|d| field(d, "minecraft:overworld"))
        && let Tag::Compound(fields) = &mut saved
        && let Some((_, Tag::Compound(dims))) = fields.iter_mut().find(|(k, _)| k == "dimensions")
        && let Some((_, stem)) = dims.iter_mut().find(|(k, _)| k == "minecraft:overworld")
    {
        *stem = next.clone();
    }
    saved
}

fn string_tag(value: &str) -> Tag {
    Tag::String(value.to_owned())
}

/// `NoiseBasedChunkGenerator.CODEC`：`biome_source` 用 `minecraft:overworld` 预设，
/// `settings` 是 `NoiseGeneratorSettings` 的注册名。
/// `NoiseBasedChunkGenerator.CODEC`: `biome_source` uses the `minecraft:overworld`
/// preset, `settings` is a `NoiseGeneratorSettings` id.
fn noise_generator(settings_id: &str) -> Tag {
    Tag::Compound(vec![
        ("type".to_owned(), string_tag("minecraft:noise")),
        (
            "biome_source".to_owned(),
            Tag::Compound(vec![
                ("type".to_owned(), string_tag("minecraft:multi_noise")),
                ("preset".to_owned(), string_tag("minecraft:overworld")),
            ]),
        ),
        ("settings".to_owned(), string_tag(settings_id)),
    ])
}

/// 写出超平坦生成器的设置，保留缺省与显式空的结构集。
///
/// Encode the flat generator settings, preserving absent and explicitly empty structure sets.
fn flat_generator(config: &WorldGenConfig) -> Tag {
    let flat = &config.flat;
    let layers = flat
        .layers
        .iter()
        .map(|&(state, height)| {
            let name = block_of_state(state)
                .map(|b| b.name)
                .unwrap_or("minecraft:air");
            Tag::Compound(vec![
                ("block".to_owned(), string_tag(name)),
                ("height".to_owned(), Tag::Int(height)),
            ])
        })
        .collect();
    let biome = config.biome_name(flat.biome).unwrap_or("minecraft:plains");
    let mut settings = vec![
        ("features".to_owned(), Tag::Byte(i8::from(flat.features))),
        ("lakes".to_owned(), Tag::Byte(i8::from(flat.lakes))),
        ("biome".to_owned(), string_tag(biome)),
        ("layers".to_owned(), Tag::List(layers)),
    ];
    if let Some(overrides) = &flat.structure_overrides {
        settings.push((
            "structure_overrides".to_owned(),
            structure_overrides_tag(overrides),
        ));
    }
    Tag::Compound(vec![
        ("type".to_owned(), string_tag("minecraft:flat")),
        ("settings".to_owned(), Tag::Compound(settings)),
    ])
}

/// 单个 `#tag` 写成字符串标签，其余写成字符串列表（官方 `HolderSet` 的 NBT 形状）。
/// A single `#tag` becomes a string tag; anything else becomes a string list
/// (the official `HolderSet` NBT shape).
fn structure_overrides_tag(overrides: &[String]) -> Tag {
    if let [tag] = overrides
        && tag.starts_with('#')
    {
        return string_tag(tag);
    }
    Tag::List(overrides.iter().map(|name| string_tag(name)).collect())
}

/// 生成设置里按键引用的一条启动表定义。
/// One startup registry definition the generation settings reference by key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reference {
    pub(crate) registry: &'static str,
    pub(crate) key: String,
    pub(crate) dimension: String,
}

/// 生成设置里各维度按键引用的定义，以及认不出的生成器和群系源类型。
/// What each dimension in the generation settings references by key, plus generator and biome
/// source types that are not recognised.
#[derive(Debug, Default)]
pub(crate) struct StemReferences {
    pub(crate) references: Vec<Reference>,
    /// 形如 `<注册表> <类型> (dimension <维度>)`。
    /// Shaped like `<registry> <type> (dimension <dimension>)`.
    pub(crate) unknown: Vec<String>,
    /// 生成器会用到全部结构集的维度（官方 `ChunkGeneratorStructureState.createForNormal`，以及
    /// 没写 `structure_overrides` 的 `FlatLevelSource.createState`）。
    ///
    /// Dimensions whose generator uses every structure set (official
    /// `ChunkGeneratorStructureState.createForNormal`, and `FlatLevelSource.createState` without
    /// `structure_overrides`).
    pub(crate) every_structure_set: Vec<String>,
    /// 用噪声生成器的维度。
    /// Dimensions generated by a noise generator.
    pub(crate) noise_generators: Vec<String>,
    /// 写成内联定义而不是键的噪声设置、平坦设置和群系，原样留给调用方。
    /// Noise settings, flat settings and biomes written inline rather than as keys, left to the
    /// caller as they are.
    pub(crate) inline: Vec<(String, Tag)>,
}

/// 官方 `TheEndBiomeSource.create` 取的五个群系。
/// The five biomes official `TheEndBiomeSource.create` looks up.
const END_BIOMES: [&str; 5] = [
    "minecraft:the_end",
    "minecraft:end_highlands",
    "minecraft:end_midlands",
    "minecraft:small_end_islands",
    "minecraft:end_barrens",
];

/// 走一遍生成设置的 `dimensions`，收集每个维度按键引用的启动表定义。标签引用（`#` 开头）和
/// 内联定义不收。
///
/// Walk `dimensions` in the generation settings and collect the startup registry definitions each
/// dimension references by key. Tag references (leading `#`) and inline definitions are skipped.
pub(crate) fn references(data: &Tag) -> StemReferences {
    let mut found = StemReferences::default();
    let Some(Tag::Compound(dimensions)) = field(data, "dimensions") else {
        return found;
    };
    for (dimension, stem) in dimensions {
        let mut add = |registry: &'static str, key: Option<&Tag>| {
            let Some(Tag::String(key)) = key else {
                return;
            };
            if key.starts_with('#') {
                return;
            }
            let key = if key.contains(':') {
                key.clone()
            } else {
                format!("minecraft:{key}")
            };
            found.references.push(Reference {
                registry,
                key,
                dimension: dimension.clone(),
            });
        };
        let mut add_set = |registry: &'static str, set: Option<&Tag>| match set {
            Some(Tag::List(keys)) => keys.iter().for_each(|key| add(registry, Some(key))),
            other => add(registry, other),
        };
        add_set("minecraft:dimension_type", field(stem, "type"));
        let Some(generator) = field(stem, "generator") else {
            continue;
        };
        let source = field(generator, "biome_source");
        let biome_entries = match source.and_then(|source| field(source, "biomes")) {
            Some(Tag::List(entries)) => entries.as_slice(),
            _ => &[],
        };
        let inline = [
            field(generator, "settings"),
            source.and_then(|source| field(source, "biome")),
        ]
        .into_iter()
        .chain(biome_entries.iter().map(|entry| field(entry, "biome")))
        .flatten()
        .filter(|tag| matches!(tag, Tag::Compound(_)))
        .map(|tag| (dimension.clone(), tag.clone()));
        found.inline.extend(inline);
        match string(generator, "type") {
            Some("minecraft:noise") => {
                found.every_structure_set.push(dimension.clone());
                found.noise_generators.push(dimension.clone());
                add_set(
                    "minecraft:worldgen/noise_settings",
                    field(generator, "settings"),
                );
                let Some(source) = source else {
                    continue;
                };
                match string(source, "type") {
                    Some("minecraft:multi_noise") => {
                        add_set(
                            "minecraft:worldgen/multi_noise_biome_source_parameter_list",
                            field(source, "preset"),
                        );
                        if let Some(Tag::List(biomes)) = field(source, "biomes") {
                            for entry in biomes {
                                add_set("minecraft:worldgen/biome", field(entry, "biome"));
                            }
                        }
                    }
                    Some("minecraft:fixed") => {
                        add_set("minecraft:worldgen/biome", field(source, "biome"));
                    }
                    Some("minecraft:checkerboard") => {
                        add_set("minecraft:worldgen/biome", field(source, "biomes"));
                    }
                    Some("minecraft:the_end") => {
                        for biome in END_BIOMES {
                            add("minecraft:worldgen/biome", Some(&string_tag(biome)));
                        }
                    }
                    None => {}
                    Some(other) => found.unknown.push(format!(
                        "minecraft:worldgen/biome_source {other} (dimension {dimension})"
                    )),
                }
            }
            Some("minecraft:flat") => {
                if let Some(settings) = field(generator, "settings") {
                    add_set("minecraft:worldgen/biome", field(settings, "biome"));
                    match field(settings, "structure_overrides") {
                        // 标签圈出的结构集不在这里展开，按全部结构集算。
                        // A tag of structure sets is not expanded here and counts as all of them.
                        Some(Tag::String(tag)) if tag.starts_with('#') => {
                            found.every_structure_set.push(dimension.clone());
                        }
                        Some(overrides) => {
                            add_set("minecraft:worldgen/structure_set", Some(overrides));
                        }
                        None => found.every_structure_set.push(dimension.clone()),
                    }
                }
            }
            Some("minecraft:debug") | None => {}
            Some(other) => found.unknown.push(format!(
                "minecraft:worldgen/chunk_generator {other} (dimension {dimension})"
            )),
        }
    }
    found
}

/// 存档的生成设置里，本次冻结的启动表解不开的引用（官方在 `LevelStorageSource.
/// getLevelDataAndDimensions` 里按本次的世界表解码 `WorldGenSettings`）。每一项写明注册表、
/// 键和所在维度。标签引用和内联定义不在这里核对。
///
/// References in the saved generation settings that the startup registries frozen for this run
/// cannot resolve (official `LevelStorageSource.getLevelDataAndDimensions` decodes
/// `WorldGenSettings` against this run's world registries). Each item names the registry, the key
/// and the dimension. Tag references and inline definitions are not checked here.
pub(crate) fn unresolved_references(
    data: &Tag,
    world: Option<&crate::worldgen::GenerationContext>,
) -> Vec<String> {
    use mc_bamboo_data::world_registries::CORE_TABLES;
    let found = references(data);
    let mut missing: Vec<String> = found
        .references
        .iter()
        .filter(|reference| {
            if reference.registry == mc_bamboo_data::keyed::BIOME
                && let Some(table) = world.and_then(|w| w.tables.biome_registry())
            {
                return table.id(&reference.key).is_none();
            }
            if reference.registry == "minecraft:worldgen/structure_set"
                && let Some(world) = world
            {
                return world.tables.raw()["structure_set"]
                    .get(&reference.key)
                    .is_none();
            }
            !CORE_TABLES
                .iter()
                .find(|table| table.name == reference.registry)
                .is_some_and(|table| table.keys.contains(&reference.key.as_str()))
        })
        .map(|reference| {
            format!(
                "{} {} (dimension {})",
                reference.registry, reference.key, reference.dimension
            )
        })
        .collect();
    missing.extend(found.unknown);
    missing
}

/// 从存档里的 `data` 复合标签恢复世界生成参数。文件缺失或坏字段时返回 `None`，
/// 调用方回退到 `server.properties` 的配置。
///
/// Restore world-gen config from a saved `data` compound. `None` on a missing or
/// malformed file; the caller falls back to `server.properties`.
pub fn decode(data: &Tag) -> Option<WorldGenConfig> {
    decode_in(data, None)
}

/// 只要种子：别的内容用了数据包里的生成器也读得出来。
/// Only the seed, which can be read even when the rest needs a data pack's generators.
pub(crate) fn saved_seed(data: &Tag) -> Option<i64> {
    long(data, "seed")
}

pub(crate) fn decode_in(
    data: &Tag,
    world: Option<&crate::worldgen::GenerationContext>,
) -> Option<WorldGenConfig> {
    let seed = long(data, "seed")?;
    let generate_structures = boolean(data, "generate_structures", true);
    let dimensions = field(data, "dimensions")?;
    let overworld = field(dimensions, "minecraft:overworld")?;
    let generator = field(overworld, "generator")?;
    let kind = string(generator, "type")?;
    let (level_type, mut flat) = match kind {
        "minecraft:flat" => (LevelType::Flat, decode_flat(generator)),
        "minecraft:noise" => {
            let settings = string(generator, "settings").unwrap_or("minecraft:overworld");
            let level = match settings {
                "minecraft:large_biomes" => LevelType::LargeBiomes,
                "minecraft:amplified" => LevelType::Amplified,
                _ => LevelType::Normal,
            };
            (level, FlatSettings::default())
        }
        _ => return None,
    };
    if level_type.is_flat()
        && let Some(table) = world.and_then(|w| w.tables.biome_registry())
    {
        let key = field(generator, "settings")
            .and_then(|s| string(s, "biome"))
            .unwrap_or("minecraft:plains");
        flat.biome = table.id(&mc_bamboo_datapack::ident::parse(key)?)?;
    }
    Some(WorldGenConfig {
        seed,
        level_type,
        generate_structures,
        flat,
        dimension: mc_bamboo_core::DimId::Overworld,
        generation: None,
    })
}

/// 解析 flat 的 `settings` 全部字段；缺字段或坏方块名回退默认预设。
/// Parse all flat `settings` fields; fall back to the default preset on a bad
/// block name.
fn decode_flat(generator: &Tag) -> FlatSettings {
    let Some(settings) = field(generator, "settings") else {
        return FlatSettings::default();
    };
    let mut flat = FlatSettings::default();
    if let Some(biome) = string(settings, "biome")
        && let Some(id) = registries::biome::NAMES
            .iter()
            .position(|&name| name == biome)
    {
        flat.biome = id as u32;
    }
    flat.features = boolean(settings, "features", false);
    flat.lakes = boolean(settings, "lakes", false);
    flat.structure_overrides = match field(settings, "structure_overrides") {
        Some(Tag::String(tag)) => Some(vec![tag.clone()]),
        Some(Tag::List(items)) => items
            .iter()
            .map(|item| match item {
                Tag::String(name) => Some(name.clone()),
                _ => None,
            })
            .collect(),
        _ => None,
    };
    if let Some(Tag::List(entries)) = field(settings, "layers") {
        let mut layers = Vec::with_capacity(entries.len());
        for entry in entries {
            let (Some(name), Some(height)) = (
                string(entry, "block"),
                match field(entry, "height") {
                    // `FlatLayerInfo.CODEC` 是 `intRange(0, Y_SIZE)`，0 层合法。
                    // `FlatLayerInfo.CODEC` is `intRange(0, Y_SIZE)`; 0 is legal.
                    Some(Tag::Int(value)) if *value >= 0 => Some(*value),
                    _ => None,
                },
            ) else {
                return FlatSettings::default();
            };
            let Some(block) = block_by_name(name) else {
                return FlatSettings::default();
            };
            layers.push((block.default_state, height));
        }
        flat.layers = layers;
    }
    flat
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `dimensions` 里的键，按写出的先后。 The `dimensions` keys in written order.
    fn stem_keys(data: &Tag) -> Vec<String> {
        match field(data, "dimensions") {
            Some(Tag::Compound(entries)) => entries.iter().map(|(key, _)| key.clone()).collect(),
            _ => Vec::new(),
        }
    }

    /// 写出三个维度的 `LevelStem`：下界是 `minecraft:nether` 噪声设置 + 下界多噪声预设，末地是
    /// `minecraft:end` + `TheEndBiomeSource`，维度类型键照各自的维度；超平坦世界也一样。
    /// 改坏确认：少写一个就会被测出来（这条断言本身）。
    ///
    /// All three `LevelStem`s are written: the nether with the `minecraft:nether`
    /// settings and the nether multi-noise preset, the end with `minecraft:end`
    /// and `TheEndBiomeSource`; superflat worlds too.
    #[test]
    fn every_world_writes_the_three_level_stems() {
        for level_type in [LevelType::Normal, LevelType::Flat, LevelType::Amplified] {
            let data = encode(&WorldGenConfig {
                level_type,
                ..WorldGenConfig::default()
            });
            assert_eq!(
                stem_keys(&data),
                [
                    "minecraft:overworld",
                    "minecraft:the_nether",
                    "minecraft:the_end"
                ]
            );
            let dimensions = field(&data, "dimensions").unwrap();
            let nether = field(dimensions, "minecraft:the_nether").unwrap();
            assert_eq!(string(nether, "type"), Some("minecraft:the_nether"));
            let generator = field(nether, "generator").unwrap();
            assert_eq!(string(generator, "type"), Some("minecraft:noise"));
            assert_eq!(string(generator, "settings"), Some("minecraft:nether"));
            let source = field(generator, "biome_source").unwrap();
            assert_eq!(string(source, "type"), Some("minecraft:multi_noise"));
            assert_eq!(string(source, "preset"), Some("minecraft:nether"));
            let end = field(dimensions, "minecraft:the_end").unwrap();
            assert_eq!(string(end, "type"), Some("minecraft:the_end"));
            let generator = field(end, "generator").unwrap();
            assert_eq!(string(generator, "settings"), Some("minecraft:end"));
            let source = field(generator, "biome_source").unwrap();
            assert_eq!(string(source, "type"), Some("minecraft:the_end"));
            // 读回只看主世界那一项，下界和末地的不影响。
            // Reading back only looks at the overworld stem.
            assert_eq!(decode(&data).unwrap().level_type, level_type);
        }
    }

    /// 老存档只有主世界那一项：读得回来，写回时补上下界和末地，已有的一项不动；已经齐了的、
    /// 别的形状的（比如只缺末地）原样不变。
    ///
    /// An older save with only the overworld stem reads back; writing it back
    /// adds the nether and end and leaves the existing entry alone; a complete
    /// one, or any other shape (say, only the end missing), is unchanged.
    #[test]
    fn overworld_only_saves_gain_the_missing_stems() {
        let full = encode(&WorldGenConfig {
            seed: 9,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        });
        let mut old = full.clone();
        if let Tag::Compound(fields) = &mut old
            && let Some((_, Tag::Compound(dimensions))) =
                fields.iter_mut().find(|(key, _)| key == "dimensions")
        {
            dimensions.retain(|(key, _)| key == "minecraft:overworld");
        }
        assert_eq!(stem_keys(&old), ["minecraft:overworld"]);
        assert_eq!(decode(&old).unwrap().seed, 9);
        assert_eq!(with_all_stems(old), full);
        assert_eq!(with_all_stems(full.clone()), full);
        let mut no_end = full.clone();
        if let Tag::Compound(fields) = &mut no_end
            && let Some((_, Tag::Compound(dimensions))) =
                fields.iter_mut().find(|(key, _)| key == "dimensions")
        {
            dimensions.retain(|(key, _)| key != "minecraft:the_end");
        }
        assert_eq!(with_all_stems(no_end.clone()), no_end);
    }

    #[test]
    fn noise_round_trips_seed_structures_and_level_type() {
        for level in [
            LevelType::Normal,
            LevelType::LargeBiomes,
            LevelType::Amplified,
        ] {
            let config = WorldGenConfig {
                seed: -9_223_372_036_854_775_808,
                level_type: level,
                generate_structures: false,
                ..WorldGenConfig::default()
            };
            let decoded = decode(&encode(&config)).expect("decodes");
            assert_eq!(decoded.seed, config.seed);
            assert_eq!(decoded.level_type, level);
            assert!(!decoded.generate_structures);
        }
    }

    #[test]
    fn flat_round_trips_layers_and_biome() {
        let config = WorldGenConfig {
            seed: 42,
            level_type: LevelType::Flat,
            generate_structures: true,
            dimension: mc_bamboo_core::DimId::Overworld,
            generation: None,
            flat: FlatSettings {
                layers: vec![(mc_bamboo_data::blocks::STONE, 3)],
                biome: registries::biome::DESERT as u32,
                ..FlatSettings::default()
            },
        };
        let decoded = decode(&encode(&config)).expect("decodes");
        assert_eq!(decoded.seed, 42);
        assert_eq!(decoded.level_type, LevelType::Flat);
        assert_eq!(
            decoded.flat.layers,
            vec![(mc_bamboo_data::blocks::STONE, 3)]
        );
        assert_eq!(decoded.flat.biome, registries::biome::DESERT as u32);
    }

    #[test]
    fn flat_round_trips_all_five_settings_fields() {
        // features / lakes / structure_overrides 也要写进存档再读回。
        // features / lakes / structure_overrides must survive the save round-trip.
        let config = WorldGenConfig {
            seed: 7,
            level_type: LevelType::Flat,
            flat: FlatSettings {
                layers: vec![(mc_bamboo_data::blocks::STONE, 2)],
                biome: registries::biome::DESERT as u32,
                features: true,
                lakes: true,
                structure_overrides: Some(vec!["#minecraft:villages".to_owned()]),
            },
            ..WorldGenConfig::default()
        };
        let decoded = decode(&encode(&config)).expect("decodes");
        assert_eq!(decoded.flat, config.flat);

        // 直接列表形态。/ Direct list form.
        let list_config = WorldGenConfig {
            flat: FlatSettings {
                structure_overrides: Some(vec![
                    "minecraft:villages".to_owned(),
                    "minecraft:desert_pyramids".to_owned(),
                ]),
                ..config.flat.clone()
            },
            ..config.clone()
        };
        assert_eq!(
            decode(&encode(&list_config)).unwrap().flat,
            list_config.flat
        );
    }

    #[test]
    fn flat_settings_round_trip_keeps_empty_layers_and_override_presence() {
        for structure_overrides in [None, Some(Vec::new())] {
            let config = WorldGenConfig {
                flat: FlatSettings {
                    layers: Vec::new(),
                    structure_overrides,
                    ..FlatSettings::default()
                },
                ..WorldGenConfig::default()
            };
            assert_eq!(decode(&encode(&config)).unwrap(), config);
        }
    }

    #[test]
    fn default_flat_settings_match_the_exported_snbt() {
        // 编出来的 data 和 mc-bamboo-data 里导出的超平坦常量在 seed/type/layers 上一致。
        // The encoded data agrees with the exported flat SNBT on seed/type/layers.
        let config = WorldGenConfig::default();
        let tag = encode(&config);
        assert_eq!(long(&tag, "seed"), Some(0));
        let generator = field(
            field(field(&tag, "dimensions").unwrap(), "minecraft:overworld").unwrap(),
            "generator",
        )
        .unwrap();
        assert_eq!(string(generator, "type"), Some("minecraft:flat"));
        assert_eq!(decode_flat(generator), FlatSettings::default());
    }
}
