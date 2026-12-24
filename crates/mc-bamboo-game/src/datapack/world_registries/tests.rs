use mc_bamboo_data::world_registries::CORE_CHAT_DECORATIONS;
use mc_bamboo_datapack::Repository;

use super::*;

/// 每个测试自己的世界 `datapacks` 目录。
/// A private world `datapacks` directory per test.
struct Packs(std::path::PathBuf);

impl Packs {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "bamboo-world-registries-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn pack(&self, name: &str) {
        self.write(
            &format!("{name}/pack.mcmeta"),
            r#"{"pack": {"description": "x", "min_format": 121, "max_format": 121}}"#,
        );
    }

    fn resources(&self, selected: &[&str]) -> ResourceManager {
        let mut repository = Repository::new(Some(self.0.clone()));
        let sources = repository.reload();
        let selection: Vec<String> = selected.iter().map(|id| (*id).to_owned()).collect();
        repository.set_selected(&selection);
        ResourceManager::new(
            repository.selected_packs(),
            &sources,
            mc_bamboo_data::PACK_FILES,
        )
        .unwrap()
    }
}

impl Drop for Packs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn core_values(registry: &str) -> Vec<(String, Value)> {
    let prefix = format!("minecraft/{}/", directory(registry));
    CORE_FILES
        .iter()
        .filter_map(|(key, text)| {
            let name = key.strip_prefix(&prefix)?.strip_suffix(".json")?;
            Some((
                format!("minecraft:{name}"),
                serde_json::from_str(text).unwrap(),
            ))
        })
        .collect()
}

fn core_frame(registry: &str, full: bool) -> &'static [u8] {
    let frames = core_frames(if full {
        world_registries::CORE_FULL
    } else {
        world_registries::CORE_CONFIRMED
    });
    let index = SYNCED_REGISTRIES
        .iter()
        .position(|candidate| candidate.name == registry)
        .unwrap();
    frames[index]
}

/// 两张接入表的核心定义经本端 `Codec` 写出的帧，和官方编码器导出的核心帧逐字节相同：
/// 字段类型、缺省值省略、文本组件和样式的规整、复合标签的键序都在这里核对。
///
/// Frames written by the local codecs for the core definitions of both wired tables equal the core
/// frames exported from the official encoder byte for byte: field types, omitted defaults, text
/// component and style normalization, and compound key order are all checked here.
#[test]
fn core_definitions_encode_to_the_official_frames() {
    fn frame_of<T>(
        registry: &'static str,
        decode: impl Fn(&Value) -> Result<(T, Tag), String>,
        full: bool,
    ) -> (Vec<u8>, Vec<T>) {
        let mut values = Vec::new();
        let entries: Vec<Entry> = core_values(registry)
            .into_iter()
            .map(|(key, value)| {
                let (decoded, tag) = decode(&value).unwrap();
                values.push(decoded);
                let mut nbt = Vec::new();
                tag.write_network(&mut nbt);
                Entry {
                    key,
                    core: true,
                    nbt,
                }
            })
            .collect();
        let mut out = Vec::new();
        append_frame(
            &mut out,
            &RegistryFrame {
                name: registry,
                entries: &entries,
                full,
            },
        )
        .unwrap();
        (out, values)
    }
    let mut checked_damage = 0;
    for full in [false, true] {
        let (frame, sizes) = frame_of("minecraft:painting_variant", painting, full);
        assert_eq!(frame, core_frame("minecraft:painting_variant", full));
        assert_eq!(sizes, mc_bamboo_data::painting::SIZES);
        let (frame, decorations) = frame_of("minecraft:chat_type", chat_type, full);
        assert_eq!(frame, core_frame("minecraft:chat_type", full));
        assert_eq!(decorations.len(), CORE_CHAT_DECORATIONS.len());
        for (decoded, core) in decorations.iter().zip(&CORE_CHAT_DECORATIONS) {
            assert_eq!(decoded.translation_key, core.translation_key);
            assert_eq!(decoded.parameters, core.parameters);
        }
        // 十二张变种表：网络 NBT 和官方核心帧逐字节相同，服务端用的生成条件和音效与
        // `mc_bamboo_data::variant` 里手写的核心定义相同。
        // The twelve variant tables: network NBT equal to the official core frames byte for byte,
        // and the spawn conditions and sounds the server uses equal to the core definitions
        // written out in `mc_bamboo_data::variant`.
        for &registry in variant::SPAWN_TABLES {
            let (frame, selectors) = frame_of(
                registry,
                |value| variants::coat(registry, value, mc_bamboo_data::registries::biome::NAMES),
                full,
            );
            assert_eq!(frame, core_frame(registry, full), "{registry}");
            let core = variant::core_table(registry).unwrap();
            assert_eq!(core.defs, VariantDefs::Spawn(selectors), "{registry}");
        }
        for &registry in variant::SOUND_TABLES {
            let (frame, sounds) =
                frame_of(registry, |value| variants::sounds(registry, value), full);
            assert_eq!(frame, core_frame(registry, full), "{registry}");
            let core = variant::core_table(registry).unwrap();
            assert_eq!(core.defs, VariantDefs::Sounds(sounds), "{registry}");
        }
        // 按键表：网络 NBT 和官方核心帧逐字节相同；唱片和乐器的内容和生成的核心表相同。
        // The keyed tables: network NBT equal to the official core frames byte for byte;
        // song and instrument content equal to the generated core tables.
        for &registry in mc_bamboo_data::keyed::KEYED_TABLES {
            let (frame, contents) = if registry == mc_bamboo_data::keyed::DIALOG {
                let pair = frame_of(registry, keyed::dialog, full);
                assert_eq!(pair.1.len(), 3);
                pair
            } else {
                frame_of(registry, |value| keyed::decode(registry, value), full)
            };
            assert_eq!(frame, core_frame(registry, full), "{registry}");
            for (id, content) in contents.into_iter().enumerate() {
                match content {
                    keyed::Content::Keys => {}
                    keyed::Content::Song(song) => {
                        assert_eq!(Some(song), mc_bamboo_data::keyed::song(id as i32));
                    }
                    keyed::Content::Instrument(instrument) => {
                        assert_eq!(
                            Some(instrument),
                            mc_bamboo_data::keyed::instrument(id as i32)
                        );
                    }
                    keyed::Content::DamageType(decoded) => {
                        // 和 `DamageKind` 里写死的核心定义相同（服务端没有建模的伤害类型除外）。
                        // Equal to the core definition written in `DamageKind` (except for damage
                        // types the server does not model).
                        let key = mc_bamboo_data::keyed::core_keys(registry)[id];
                        let short = key.strip_prefix("minecraft:").unwrap_or(key);
                        if let Some(kind) =
                            mc_bamboo_blocks::entity::mob::DamageKind::by_name(short)
                        {
                            assert_eq!(decoded, kind.core_definition(), "{key}");
                            checked_damage += 1;
                        }
                    }
                    keyed::Content::Enchantment(tag) => {
                        // 从包的路子解析出的模型和核心表相同。
                        // The model parsed along the pack path equals the core table.
                        let key = mc_bamboo_data::keyed::core_keys(registry)[id];
                        let keys: Vec<String> = mc_bamboo_data::keyed::core_keys(registry)
                            .iter()
                            .map(|key| (*key).to_owned())
                            .collect();
                        let mut tags = vec![Tag::Compound(Vec::new()); keys.len()];
                        tags[id] = tag;
                        let table = super::enchantment::table(&keys, &tags);
                        assert_eq!(
                            table.enchantments[id],
                            mc_bamboo_blocks::enchantment::core().enchantments[id],
                            "{key}"
                        );
                    }
                }
            }
        }
    }
    // 时钟和时间线：网络 NBT 和官方核心帧逐字节相同（时间线只留可同步的轨道）。
    // Clocks and timelines: network NBT equal to the official core frames byte for byte (timelines
    // keep only syncable tracks).
    for full in [false, true] {
        let (frame, _) = frame_of(
            "minecraft:block_transformer",
            |v| transformer::decode(v, &Default::default()),
            full,
        );
        assert_eq!(frame, core_frame("minecraft:block_transformer", full));
        let name = mc_bamboo_data::keyed::BLOCK_STATE_PROVIDER;
        let (frame, values) = frame_of(name, transformer::provider, full);
        assert_eq!(values.len(), 8);
        assert_eq!(frame, core_frame(name, full));
        let (frame, _) = frame_of(
            "minecraft:sulfur_cube_archetype",
            |value| {
                super::sulfur::decode(value, |key| {
                    mc_bamboo_data::keyed::core_keys("minecraft:damage_type").contains(&key)
                })
            },
            full,
        );
        assert_eq!(frame, core_frame("minecraft:sulfur_cube_archetype", full));
        let (frame, _) = frame_of("minecraft:world_clock", super::timeline::world_clock, full);
        assert_eq!(frame, core_frame("minecraft:world_clock", full));
        let clocks = [
            "minecraft:overworld".to_owned(),
            "minecraft:the_end".to_owned(),
        ];
        let (frame, _) = frame_of(
            "minecraft:dimension_type",
            |v| dimension_type::decode(v, &clocks, &[]),
            full,
        );
        assert_eq!(frame, core_frame("minecraft:dimension_type", full));
        let (frame, _) = frame_of(biomes::REGISTRY, biomes::decode, full);
        assert_eq!(frame, core_frame(biomes::REGISTRY, full));
        let (frame, timelines) = frame_of(
            "minecraft:timeline",
            |value| {
                super::timeline::decode("", value, &clocks)
                    .map(|decoded| (decoded.unwired, decoded.network))
            },
            full,
        );
        assert_eq!(frame, core_frame("minecraft:timeline", full));
        assert!(timelines.iter().all(Option::is_none));
    }
    // 两轮各核对全部 51 种伤害。
    // Each of the two rounds checks all 51 damage kinds.
    assert_eq!(checked_damage, 2 * 51);
}

/// 以环境属性为键的映射（生物群系和维度类型的 `attributes`、时间线的 `tracks`）在官方网络编码里先经
/// `Map.copyOf`，同桶键的先后每个进程不同。导出器把它们按键排序后放进新的 `HashMap`，核心帧里就是这个顺序；
/// 本端以后编码这三张表时照这个顺序写，就和核心帧逐字节相同。
///
/// Maps keyed by environment attributes (biome and dimension type `attributes`, timeline `tracks`) pass
/// through `Map.copyOf` in the official network codecs, so keys sharing a bucket change order between
/// processes. The exporter puts them into a fresh `HashMap` in key order and the core frames carry that
/// order; a local encoder for these tables writing the same order matches the core frames byte for byte.
#[test]
fn core_attribute_maps_follow_sorted_put_order() {
    let mut maps = 0;
    let mut shared_buckets = 0;
    for (registry, field) in [
        ("minecraft:worldgen/biome", "attributes"),
        ("minecraft:dimension_type", "attributes"),
        ("minecraft:timeline", "tracks"),
    ] {
        let frame = core_frame(registry, true);
        let mut reader = mc_bamboo_protocol::codec::Reader::new(frame);
        let length = reader.varint().unwrap() as usize;
        let header = frame.len() - reader.rest().len();
        assert_eq!(header + length, frame.len());
        let mut body = mc_bamboo_protocol::components::cursor::Cursor::new(&frame[header..]);
        assert_eq!(
            body.varint(),
            Ok(packets::configuration::clientbound::REGISTRY_DATA)
        );
        assert_eq!(body.identifier().unwrap(), registry);
        for _ in 0..body.varint().unwrap() {
            let key = body.identifier().unwrap();
            assert!(body.bool().unwrap(), "{registry} {key} carries content");
            let Tag::Compound(fields) = body.nbt_tag().unwrap() else {
                panic!("{registry} {key} is a compound");
            };
            let Some((_, Tag::Compound(map))) = fields.iter().find(|(name, _)| name == field)
            else {
                continue;
            };
            let written: Vec<String> = map.iter().map(|(name, _)| name.clone()).collect();
            let mut sorted = written.clone();
            sorted.sort();
            let expected: Vec<String> = iteration_order(&sorted)
                .into_iter()
                .map(|index| sorted[index].clone())
                .collect();
            assert_eq!(written, expected, "{registry} {key} {field}");
            let reversed: Vec<String> = sorted.iter().rev().cloned().collect();
            let other: Vec<String> = iteration_order(&reversed)
                .into_iter()
                .map(|index| reversed[index].clone())
                .collect();
            maps += 1;
            shared_buckets += usize::from(other != expected);
        }
        body.finish().unwrap();
    }
    // 有同桶键的映射才区分得出放入顺序；核心帧里要有这样的映射，这个用例才有意义。
    // Only maps with keys sharing a bucket tell put orders apart; the core frames must contain some.
    assert_eq!((maps, shared_buckets), (73, 14));
}

#[test]
fn packs_that_leave_startup_registries_alone_keep_the_core_tables() {
    let packs = Packs::new("untouched");
    packs.pack("recipes");
    packs.write(
        "recipes/data/probe/recipe/example.json",
        r#"{"type":"minecraft:crafting_shapeless","ingredients":["minecraft:dirt"],"result":{"id":"minecraft:diamond"}}"#,
    );
    packs.write(
        "recipes/data/probe/tags/painting_variant/placeable.json",
        r#"{"values":[]}"#,
    );
    let plain = load(&packs.resources(&["vanilla"])).unwrap();
    assert!(plain.world.is_none() && plain.unsupported.is_empty());
    let recipes = load(&packs.resources(&["vanilla", "file/recipes"])).unwrap();
    assert!(recipes.world.is_none() && recipes.unsupported.is_empty());
}

/// 新键按路径再按命名空间排进核心键之间，覆盖同名键只换来源；两种回执的帧只在内容有无上不同。
/// New keys sort among the core keys by path and then namespace, and an override only changes the
/// source; the frames of the two replies differ only in which entries carry content.
#[test]
fn added_and_replaced_paintings_renumber_the_table_and_mark_their_source() {
    let packs = Packs::new("paintings");
    packs.pack("paint");
    packs.write(
        "paint/data/probe/painting_variant/aaa.json",
        r#"{"width":3,"height":1,"asset_id":"probe:added"}"#,
    );
    packs.write(
        "paint/data/minecraft/painting_variant/kebab.json",
        r#"{"width":2,"height":1,"asset_id":"minecraft:kebab"}"#,
    );
    // `kebab-x` 排在 `kebab` 之后：比较的是去掉扩展名的路径。
    // `kebab-x` sorts after `kebab`: the comparison uses the path without its extension.
    packs.write(
        "paint/data/probe/painting_variant/kebab-x.json",
        r#"{"width":1,"height":2,"asset_id":"x","title":{"text":"T"},"author":"A"}"#,
    );
    packs.write(
        "paint/data/a/painting_variant/kebab.json",
        r#"{"width":4,"height":4,"asset_id":"a:k"}"#,
    );
    let world = load(&packs.resources(&["vanilla", "file/paint"]))
        .unwrap()
        .world
        .unwrap();
    assert!(world.tables.chat_types.is_none());
    let paintings = world.tables.paintings.as_ref().unwrap();
    assert_eq!(paintings.len(), 54);
    assert_eq!(paintings[0], ("probe:aaa".to_owned(), (3, 1)));
    let at = |key: &str| paintings.iter().position(|(name, _)| name == key).unwrap();
    assert_eq!(at("minecraft:alban"), 1);
    assert_eq!(at("a:kebab"), 25);
    assert_eq!(at("minecraft:kebab"), 26);
    assert_eq!(paintings[26].1, (2, 1));
    assert_eq!(at("probe:kebab-x"), 27);

    let read = |full: bool| {
        let frames = world.frames.frames(!full);
        let mut rest = frames;
        let mut tables = Vec::new();
        while !rest.is_empty() {
            let mut reader = mc_bamboo_protocol::codec::Reader::new(rest);
            let length = reader.varint().unwrap() as usize;
            let header = rest.len() - reader.rest().len();
            let mut body =
                mc_bamboo_protocol::components::cursor::Cursor::new(&rest[header..header + length]);
            assert_eq!(
                body.varint(),
                Ok(packets::configuration::clientbound::REGISTRY_DATA)
            );
            let name = body.identifier().unwrap();
            let mut entries = Vec::new();
            for _ in 0..body.varint().unwrap() {
                let key = body.identifier().unwrap();
                let content = body.bool().unwrap().then(|| body.nbt_tag().unwrap());
                entries.push((key, content));
            }
            body.finish().unwrap();
            tables.push((name, entries));
            rest = &rest[header + length..];
        }
        tables
    };
    let confirmed = read(false);
    let full = read(true);
    assert_eq!(confirmed.len(), 32);
    let total: usize = confirmed.iter().map(|(_, entries)| entries.len()).sum();
    assert_eq!(total, 435);
    type Read = (String, Vec<(String, Option<Tag>)>);
    let with_content = |tables: &[Read]| {
        tables
            .iter()
            .flat_map(|(_, entries)| entries)
            .filter(|(_, content)| content.is_some())
            .count()
    };
    assert_eq!(with_content(&confirmed), 4);
    assert_eq!(with_content(&full), 435);
    let (_, entries) = confirmed
        .iter()
        .find(|(name, _)| name == "minecraft:painting_variant")
        .unwrap();
    let keys: Vec<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
    let expected: Vec<&str> = paintings.iter().map(|(key, _)| key.as_str()).collect();
    assert_eq!(keys, expected);
    assert!(entries[1].1.is_none());
    // 纯文本标题塌成字符串标签，和官方 `ComponentSerialization` 一样。
    // A plain title collapses to a string tag, as official `ComponentSerialization` writes it.
    let Some(Tag::Compound(fields)) = &entries[27].1 else {
        panic!("probe:kebab-x carries content");
    };
    let field = |name: &str| fields.iter().find(|(key, _)| key == name).map(|(_, v)| v);
    assert_eq!(field("title"), Some(&Tag::String("T".to_owned())));
    assert_eq!(field("author"), Some(&Tag::String("A".to_owned())));
    assert_eq!(
        field("asset_id"),
        Some(&Tag::String("minecraft:x".to_owned()))
    );
    assert_eq!(field("width"), Some(&Tag::Int(1)));

    // 标签文件没有变，成员 ID 也要跟着本世界的编号走。
    // The tag file is unchanged, yet member ids follow this world's numbering.
    let tags = super::super::tag_overrides::build(
        &packs.resources(&["vanilla", "file/paint"]),
        None,
        Some(&world.tables),
    )
    .unwrap();
    let placeable = tags
        .find("minecraft:painting_variant", "minecraft:placeable")
        .unwrap();
    let core = mc_bamboo_data::tag_snapshot::TagSnapshot::default();
    let core_placeable = core
        .find("minecraft:painting_variant", "minecraft:placeable")
        .unwrap();
    assert_eq!(placeable.len(), core_placeable.len());
    let core_keys = mc_bamboo_data::registries::SYNCED_REGISTRIES
        .iter()
        .find(|registry| registry.name == "minecraft:painting_variant")
        .unwrap()
        .entries;
    for (&id, &core_id) in placeable.iter().zip(core_placeable) {
        assert_eq!(paintings[id as usize].0, core_keys[core_id as usize]);
    }
}

#[test]
fn every_bad_definition_is_reported_and_the_batch_fails() {
    let packs = Packs::new("errors");
    packs.pack("bad");
    packs.write(
        "bad/data/probe/painting_variant/wide.json",
        r#"{"width":17,"height":1,"asset_id":"probe:wide"}"#,
    );
    packs.write("bad/data/probe/painting_variant/broken.json", "{");
    packs.write(
        "bad/data/probe/chat_type/shout.json",
        r#"{"chat":{"translation_key":"k","parameters":["sender","everyone"]},"narration":{"translation_key":"k","parameters":[]}}"#,
    );
    packs.write(
        "bad/data/probe/chat_type/fine.json",
        r#"{"chat":{"translation_key":"k","parameters":[],"style":{}},"narration":{"translation_key":"k","parameters":["content"]}}"#,
    );
    let error = load(&packs.resources(&["vanilla", "file/bad"]))
        .unwrap_err()
        .to_string();
    assert!(error.contains("due to 3 error(s)"), "{error}");
    assert!(
        error.contains(
            "minecraft:painting_variant probe:wide (pack file/bad, data/probe/painting_variant/wide.json): width: Value 17 outside of range [1:16]"
        ),
        "{error}"
    );
    assert!(error.contains("probe:broken"), "{error}");
    assert!(error.contains("Invalid JSON"), "{error}");
    assert!(
        error.contains("minecraft:chat_type probe:shout") && error.contains("\"everyone\""),
        "{error}"
    );
    assert!(!error.contains("probe:fine"), "{error}");
}

#[test]
fn filters_can_empty_a_table_that_must_not_be_empty_or_hide_a_bound_chat_type() {
    let packs = Packs::new("filters");
    let filter = |name: &str, path: &str| {
        packs.write(
            &format!("{name}/pack.mcmeta"),
            &serde_json::json!({
                "pack": {"description": "x", "min_format": 121, "max_format": 121},
                "filter": {"block": [{"namespace": "minecraft", "path": path}]}
            })
            .to_string(),
        );
    };
    filter("nopaint", "^painting_variant/");
    filter("nosay", "^chat_type/say_command\\.json$");
    let error = load(&packs.resources(&["vanilla", "file/nopaint"]))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("Registry must be non-empty: minecraft:painting_variant"),
        "{error}"
    );
    let error = load(&packs.resources(&["vanilla", "file/nosay"]))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("minecraft:chat_type minecraft:say_command"),
        "{error}"
    );
}

/// 没有消费者的表有改动时沿用核心定义；同一个包里接入表的改动照常生效。
/// A changed table without a consumer keeps its core definitions, while a change to a wired table in
/// the same pack still applies.
#[test]
fn supported_tests_and_unsupported_dimensions_are_reported_separately() {
    let packs = Packs::new("unsupported");
    packs.pack("mixed");
    packs.write(
        "mixed/data/probe/test_environment/blue.json",
        r#"{"type":"minecraft:all_of","definitions":[]}"#,
    );
    packs.write("mixed/data/probe/dimension/moon.json", "{}");
    let loaded = load(&packs.resources(&["vanilla", "file/mixed"])).unwrap();
    assert!(
        loaded
            .world
            .unwrap()
            .game_tests
            .unwrap()
            .environments
            .iter()
            .any(|(name, _)| name == "probe:blue")
    );
    let change = |registry: &'static str, key: &str| Change {
        registry,
        key: key.to_owned(),
        kind: ChangeKind::Added,
        pack: "file/mixed".to_owned(),
    };
    assert_eq!(
        loaded.unsupported,
        [change("minecraft:dimension", "probe:moon"),]
    );
    packs.write(
        "mixed/data/probe/chat_type/zzz.json",
        r##"{"chat":{"translation_key":"probe.chat","parameters":["content","sender"],"style":{"bold":true,"color":"#00ff00"}},"narration":{"translation_key":"chat.type.text.narrate","parameters":["sender","content"]}}"##,
    );
    let world = load(&packs.resources(&["vanilla", "file/mixed"]))
        .unwrap()
        .world
        .unwrap();
    assert!(world.tables.paintings.is_none());
    let chat = world.tables.chat_types.as_ref().unwrap();
    assert_eq!(chat.len(), 8);
    assert_eq!(chat[7].0, "probe:zzz");
    assert_eq!(chat[7].1.translation_key, "probe.chat");
    assert_eq!(
        chat[7].1.parameters,
        [ChatParameter::Content, ChatParameter::Sender]
    );
}

/// `test_instance` / `test_environment` 的核心定义经本端解码器写出的帧，和官方导出的核心帧逐字节
/// 相同；包加的测试和环境进入本世界的两张表，引用不存在的环境整批失败。
///
/// The core `test_instance` / `test_environment` definitions written by the local decoders equal the
/// official core frames byte for byte; tests and environments added by packs enter this world's
/// tables, and a reference to a missing environment fails the batch.
#[test]
fn game_test_tables_encode_like_vanilla_and_bind_their_environments() {
    use crate::gametest::registry::{
        Environment, EnvironmentRef, Known, decode_environment, decode_instance,
    };
    for full in [false, true] {
        for (registry, decode) in [
            (
                "minecraft:test_environment",
                (|value: &Value| decode_environment(value, Known::core()).map(|(_, tag)| tag))
                    as fn(&Value) -> Result<Tag, String>,
            ),
            ("minecraft:test_instance", |value: &Value| {
                decode_instance(value, Known::core()).map(|(_, tag)| tag)
            }),
        ] {
            let entries: Vec<Entry> = core_values(registry)
                .into_iter()
                .map(|(key, value)| {
                    let mut nbt = Vec::new();
                    decode(&value).unwrap().write_network(&mut nbt);
                    Entry {
                        key,
                        core: true,
                        nbt,
                    }
                })
                .collect();
            let mut out = Vec::new();
            append_frame(
                &mut out,
                &RegistryFrame {
                    name: registry,
                    entries: &entries,
                    full,
                },
            )
            .unwrap();
            assert_eq!(out, core_frame(registry, full), "{registry} full={full}");
        }
    }

    let packs = Packs::new("game_tests");
    packs.pack("tests");
    packs.write(
        "tests/data/probe/test_environment/rainy.json",
        r#"{"type":"minecraft:weather","weather":"rain"}"#,
    );
    packs.write(
        "tests/data/probe/test_instance/lever.json",
        r#"{"type":"minecraft:block_based","environment":"probe:rainy","structure":"probe:lever","max_ticks":20}"#,
    );
    let world = load(&packs.resources(&["vanilla", "file/tests"]))
        .unwrap()
        .world
        .unwrap();
    let tests = world.game_tests.as_ref().unwrap();
    assert_eq!(
        tests
            .instances
            .iter()
            .map(|(key, _)| key.as_str())
            .collect::<Vec<_>>(),
        ["minecraft:always_pass", "probe:lever"]
    );
    assert_eq!(tests.environments.len(), 2);

    packs.write(
        "tests/data/probe/test_instance/lever.json",
        r#"{"type":"minecraft:block_based","environment":"probe:missing","structure":"probe:lever","max_ticks":20}"#,
    );
    let error = load(&packs.resources(&["vanilla", "file/tests"])).unwrap_err();
    assert!(error.to_string().contains("Unbound values"), "{error}");

    // 时钟和时间线的引用按本世界生效的表核对：包里加的认，没定义的整批失败。
    // Clock and timeline references are checked against this world's effective tables: the ones a
    // pack adds are accepted and an undefined one fails the batch.
    packs.write(
        "tests/data/probe/test_instance/lever.json",
        r#"{"type":"minecraft:block_based","environment":"probe:rainy","structure":"probe:lever","max_ticks":20}"#,
    );
    packs.write("tests/data/probe/world_clock/noon.json", "{}");
    packs.write(
        "tests/data/probe/timeline/tide.json",
        r#"{"clock":"probe:noon","period_ticks":100,"tracks":{"gameplay/monsters_burn":{"keyframes":[{"ticks":0,"value":true}]}}}"#,
    );
    packs.write(
        "tests/data/probe/test_environment/noon.json",
        r#"{"type":"minecraft:all_of","definitions":[{"type":"minecraft:clock_time","clock":"probe:noon","time":6000},{"type":"minecraft:timeline_attributes","timelines":["probe:tide","minecraft:day"]}]}"#,
    );
    let world = load(&packs.resources(&["vanilla", "file/tests"]))
        .unwrap()
        .world
        .unwrap();
    let tests = world.game_tests.as_ref().unwrap();
    let noon = tests
        .environment(&EnvironmentRef::Named("probe:noon".into()))
        .unwrap();
    assert_eq!(
        *noon,
        Environment::AllOf(vec![
            EnvironmentRef::Inline(Arc::new(Environment::ClockTime {
                clock: "probe:noon".into(),
                time: 6000
            })),
            EnvironmentRef::Inline(Arc::new(Environment::Timelines(vec![
                "probe:tide".into(),
                "minecraft:day".into()
            ]))),
        ])
    );
    for (file, body, registry) in [
        (
            "tests/data/probe/test_environment/noon.json",
            r#"{"type":"minecraft:clock_time","clock":"probe:dusk","time":1}"#,
            "minecraft:world_clock]: [probe:dusk]",
        ),
        (
            "tests/data/probe/test_environment/noon.json",
            r#"{"type":"minecraft:timeline_attributes","timelines":["probe:ebb"]}"#,
            "minecraft:timeline]: [probe:ebb]",
        ),
    ] {
        packs.write(file, body);
        let error = load(&packs.resources(&["vanilla", "file/tests"])).unwrap_err();
        assert!(error.to_string().contains(registry), "{error}");
    }
}

/// 包里的对话框进同步表（官方 `Dialog.DIRECT_CODEC`）：同一张表里可以互相引用，编号先比路径再比
/// 命名空间；配置帧在确认核心包时只给新条目带内容；世界绑上以后 `/dialog`、告示牌和组件里的
/// `show_dialog` 按键查到本世界的编号。引用不存在的对话框时整批失败。
///
/// A pack's dialogs join the synchronized table (vanilla `Dialog.DIRECT_CODEC`): entries of the
/// table may refer to each other, ids order by path then namespace, the confirmed frames carry
/// content only for the new entries, and once the world is bound `/dialog`, signs and
/// `show_dialog` in components find this world's id by key. A reference to a missing dialog fails
/// the batch.
#[test]
fn pack_dialogs_join_the_synchronized_table_and_resolve_by_key() {
    let packs = Packs::new("dialogs");
    packs.pack("talk");
    packs.write(
        "talk/data/probe/dialog/hello.json",
        r#"{"type":"minecraft:notice","title":"Hello","action":{"label":"Menu","action":{"type":"show_dialog","dialog":"probe:menu"}}}"#,
    );
    packs.write(
        "talk/data/probe/dialog/menu.json",
        r#"{"type":"minecraft:dialog_list","title":"Menu","dialogs":["probe:hello","minecraft:server_links"],"button_width":200}"#,
    );
    // 标签引用：包里定义了的才认。
    // A tag reference counts only when a pack defines the tag.
    packs.write(
        "talk/data/probe/tags/dialog/extras.json",
        r#"{"values":["probe:hello"]}"#,
    );
    packs.write(
        "talk/data/probe/dialog/more.json",
        r##"{"type":"minecraft:dialog_list","title":"More","dialogs":"#probe:extras"}"##,
    );
    let world = load(&packs.resources(&["vanilla", "file/talk"]))
        .unwrap()
        .world
        .unwrap();
    let dialogs = &world
        .tables
        .keyed
        .iter()
        .find(|table| table.registry == "minecraft:dialog")
        .unwrap()
        .keys;
    assert_eq!(
        dialogs,
        &[
            "minecraft:custom_options",
            "probe:hello",
            "probe:menu",
            "probe:more",
            "minecraft:quick_actions",
            "minecraft:server_links",
        ]
    );

    let (_, entries) = read_frames(world.frames.frames(true))
        .into_iter()
        .find(|(name, _)| name == "minecraft:dialog")
        .unwrap();
    let keys: Vec<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
    assert_eq!(keys, *dialogs);
    let carried: Vec<bool> = entries
        .iter()
        .map(|(_, content)| content.is_some())
        .collect();
    assert_eq!(carried, [false, true, true, true, false, false]);
    let Some(Tag::Compound(menu)) = &entries[2].1 else {
        panic!("probe:menu carries content");
    };
    let field = |name: &str| menu.iter().find(|(key, _)| key == name).map(|(_, v)| v);
    assert_eq!(field("button_width"), Some(&Tag::Int(200)));
    assert_eq!(
        field("dialogs"),
        Some(&Tag::List(vec![
            Tag::String("probe:hello".to_owned()),
            Tag::String("minecraft:server_links".to_owned()),
        ]))
    );

    // 没绑这个世界时只认核心的三个。
    // Without this world bound only the three core dialogs are known.
    assert_eq!(
        mc_bamboo_protocol::packet::dialog::registered_id("probe:hello"),
        None
    );
    let data = mc_bamboo_data::world_data::WorldData {
        tags: std::sync::Arc::clone(mc_bamboo_data::tag_set::TagSet::built_in()),
        registries: mc_bamboo_data::world_registries::WorldRegistries::new(&world.tables)
            .unwrap()
            .map(std::sync::Arc::new),
    };
    {
        let _bound = data.bind();
        let registered = mc_bamboo_protocol::packet::dialog::registered_id;
        assert_eq!(registered("probe:hello"), Some(1));
        assert_eq!(registered("minecraft:server_links"), Some(5));
        assert!(
            mc_bamboo_protocol::packet::dialog::inline_definition(&Tag::Compound(vec![
                (
                    "type".to_owned(),
                    Tag::String("minecraft:dialog_list".to_owned())
                ),
                ("title".to_owned(), Tag::String("x".to_owned())),
                ("dialogs".to_owned(), Tag::String("probe:menu".to_owned())),
            ]))
            .is_ok()
        );
    }

    packs.write(
        "talk/data/probe/dialog/broken.json",
        r#"{"type":"minecraft:dialog_list","title":"Broken","dialogs":"probe:missing"}"#,
    );
    packs.write(
        "talk/data/probe/dialog/untagged.json",
        r##"{"type":"minecraft:dialog_list","title":"Untagged","dialogs":"#probe:nothing"}"##,
    );
    let error = load(&packs.resources(&["vanilla", "file/talk"]))
        .unwrap_err()
        .to_string();
    assert!(error.contains("due to 2 error(s)"), "{error}");
    assert!(error.contains("minecraft:dialog probe:broken"), "{error}");
    assert!(error.contains("minecraft:dialog probe:untagged"), "{error}");
}

/// `EnvironmentAttributes` 的同步标志同时控制维度、群系和时间线，客户端自行采样昼夜和天气。
/// Sync flags apply to dimensions, biomes and timelines. The client samples the clock and weather.
#[test]
fn timeline_and_environment_frames_include_only_syncable_attributes() {
    use std::collections::{BTreeMap, BTreeSet};
    let syncable = |key: &str| {
        key.starts_with("minecraft:visual/")
            || key.starts_with("minecraft:audio/")
            || matches!(
                key,
                "minecraft:gameplay/sky_light_level"
                    | "minecraft:gameplay/water_evaporates"
                    | "minecraft:gameplay/fast_lava"
                    | "minecraft:gameplay/piglins_zombify"
                    | "minecraft:gameplay/creaking_active"
            )
    };
    for (registry, field) in [
        ("minecraft:worldgen/biome", "attributes"),
        ("minecraft:dimension_type", "attributes"),
        ("minecraft:timeline", "tracks"),
    ] {
        let definitions: BTreeMap<_, _> = core_values(registry).into_iter().collect();
        assert!(!definitions.is_empty());
        for full in [true, false] {
            let mut body =
                mc_bamboo_protocol::components::cursor::Cursor::new(core_frame(registry, full));
            body.varint().unwrap();
            assert_eq!(
                body.varint(),
                Ok(packets::configuration::clientbound::REGISTRY_DATA)
            );
            assert_eq!(body.identifier().unwrap(), registry);
            assert_eq!(body.varint().unwrap() as usize, definitions.len());
            for _ in 0..definitions.len() {
                let key = body.identifier().unwrap();
                assert_eq!(body.bool().unwrap(), full, "{registry} {key}");
                if !full {
                    continue;
                }
                let Tag::Compound(fields) = body.nbt_tag().unwrap() else {
                    panic!("{key}")
                };
                let expected: BTreeSet<_> = definitions[&key][field]
                    .as_object()
                    .into_iter()
                    .flat_map(|values| values.keys())
                    .filter(|name| syncable(name))
                    .collect();
                let actual: BTreeSet<_> = fields
                    .iter()
                    .filter(|(name, _)| name == field)
                    .flat_map(|(_, value)| {
                        let Tag::Compound(map) = value else {
                            panic!("{key} {field}")
                        };
                        map.iter().map(|(name, _)| name)
                    })
                    .collect();
                assert_eq!(actual, expected, "{registry} {key}");
            }
        }
    }
}

/// 读出一份配置帧里的全部表：表名和每条的键、内容。
/// Read every table of a configuration frame batch: the names and each entry's key and content.
/// 一张表在帧里的样子：表名和每条的键、内容。
/// One table as a frame carries it: the name and each entry's key and content.
type FrameTable = (String, Vec<(String, Option<Tag>)>);

fn read_frames(mut rest: &[u8]) -> Vec<FrameTable> {
    let mut tables = Vec::new();
    while !rest.is_empty() {
        let mut reader = mc_bamboo_protocol::codec::Reader::new(rest);
        let length = reader.varint().unwrap() as usize;
        let header = rest.len() - reader.rest().len();
        let mut body =
            mc_bamboo_protocol::components::cursor::Cursor::new(&rest[header..header + length]);
        assert_eq!(
            body.varint(),
            Ok(packets::configuration::clientbound::REGISTRY_DATA)
        );
        let name = body.identifier().unwrap();
        let mut entries = Vec::new();
        for _ in 0..body.varint().unwrap() {
            let key = body.identifier().unwrap();
            let content = body.bool().unwrap().then(|| body.nbt_tag().unwrap());
            entries.push((key, content));
        }
        body.finish().unwrap();
        tables.push((name, entries));
        rest = &rest[header + length..];
    }
    tables
}

/// 只给群系的生成上下文。
/// A spawn context with only a biome.
struct InBiome(i32);

impl variant::SpawnContext for InBiome {
    fn biome(&self) -> i32 {
        self.0
    }
    fn moon_brightness(&self) -> f32 {
        0.0
    }
    fn structure_piece_at(&self, _: &variant::HolderSet) -> bool {
        false
    }
}

/// 包加的狼品种按键排进表里、带着自己的生成条件；新叫声的内联音效照官方写进帧，服务端
/// 退回经典叫声的同一槽。覆盖原版条目只换定义。
///
/// A wolf variant added by a pack sorts into the table by key with its own spawn conditions; the
/// inline sound of a new sound variant is written to the frame as official does, and the server
/// falls back to the same slot of the classic sound. Overriding a vanilla entry only replaces its
/// definition.
#[test]
fn variant_packs_add_entries_with_their_own_conditions_and_sounds() {
    let packs = Packs::new("variants");
    packs.pack("wolves");
    packs.write(
        "wolves/data/probe/wolf_variant/husky.json",
        r#"{"assets":{"wild":"probe:entity/husky","tame":"probe:entity/husky_tame","angry":"probe:entity/husky_angry"},"baby_assets":{"wild":"probe:entity/pup","tame":"probe:entity/pup_tame","angry":"probe:entity/pup_angry"},"spawn_conditions":[{"priority":2,"condition":{"type":"minecraft:biome","biomes":["minecraft:plains"]}}]}"#,
    );
    // 原版的林地狼改成满月才出现，没有别的条件。
    // The vanilla woods wolf now needs a full moon and nothing else.
    packs.write(
        "wolves/data/minecraft/wolf_variant/woods.json",
        r#"{"assets":{"wild":"minecraft:entity/wolf/wolf_woods","tame":"minecraft:entity/wolf/wolf_woods_tame","angry":"minecraft:entity/wolf/wolf_woods_angry"},"baby_assets":{"wild":"minecraft:entity/wolf/wolf_woods_baby","tame":"minecraft:entity/wolf/wolf_woods_tame_baby","angry":"minecraft:entity/wolf/wolf_woods_angry_baby"},"spawn_conditions":[{"priority":0,"condition":{"type":"minecraft:moon_brightness","range":1.0}}]}"#,
    );
    let slots = |prefix: &str| {
        let names = [
            "ambient_sound",
            "death_sound",
            "growl_sound",
            "hurt_sound",
            "pant_sound",
            "whine_sound",
            "step_sound",
        ];
        names
            .iter()
            .map(|slot| {
                format!(
                    r#""{slot}":"minecraft:entity.{prefix}.{}""#,
                    &slot[..slot.len() - 6]
                )
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    packs.write(
        "wolves/data/probe/wolf_sound_variant/howl.json",
        &format!(
            r#"{{"adult_sounds":{{{}}},"baby_sounds":{{{}}}}}"#,
            slots("wolf_big")
                .replace("wolf_big.step", "wolf.step")
                .replacen(
                    r#""ambient_sound":"minecraft:entity.wolf_big.ambient""#,
                    r#""ambient_sound":{"sound_id":"probe:howl","range":32}"#,
                    1
                ),
            slots("baby_wolf")
        ),
    );
    let world = load(&packs.resources(&["vanilla", "file/wolves"]))
        .unwrap()
        .world
        .unwrap();
    let wolves = world.tables.variant("minecraft:wolf_variant").unwrap();
    let keys: Vec<&str> = wolves.keys.iter().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "minecraft:ashen",
            "minecraft:black",
            "minecraft:chestnut",
            "probe:husky",
            "minecraft:pale",
            "minecraft:rusty",
            "minecraft:snowy",
            "minecraft:spotted",
            "minecraft:striped",
            "minecraft:woods",
        ]
    );
    let pick = |biome: i32| {
        let mut bound = 0;
        let id = wolves.select(&InBiome(biome), |n| {
            bound = n;
            0
        });
        (id.and_then(|id| wolves.key(id)), bound)
    };
    use mc_bamboo_data::registries::biome;
    assert_eq!(pick(biome::PLAINS), (Some("probe:husky"), 1));
    // 林地没有了群系条件：森林里只剩苍白狼。
    // The woods wolf lost its biome condition: only the pale wolf remains in a forest.
    assert_eq!(pick(biome::FOREST), (Some("minecraft:pale"), 1));
    assert_eq!(pick(biome::SAVANNA), (Some("minecraft:spotted"), 1));

    let sounds = world
        .tables
        .variant("minecraft:wolf_sound_variant")
        .unwrap();
    let howl = sounds.id_of("probe:howl").unwrap();
    assert_eq!(sounds.keys.len(), 8);
    assert_eq!(
        sounds.sound(howl, 0),
        Some(&variant::SoundRef::Inline {
            id: "probe:howl".to_owned(),
            range: Some(32.0)
        })
    );
    assert_eq!(
        sounds.sound(howl, 2),
        Some(&variant::SoundRef::Registered(
            "minecraft:entity.wolf_big.growl"
        ))
    );

    let full = read_frames(world.frames.frames(false));
    let confirmed = read_frames(world.frames.frames(true));
    let table = |tables: &[FrameTable], name: &str| {
        tables
            .iter()
            .find(|(table, _)| table == name)
            .unwrap()
            .1
            .clone()
    };
    let wolf_frame = table(&confirmed, "minecraft:wolf_variant");
    let frame_keys: Vec<&str> = wolf_frame.iter().map(|(key, _)| key.as_str()).collect();
    assert_eq!(frame_keys, keys);
    // 已知包回执里只有改过的条目带内容。
    // With the known-pack reply only the changed entries carry content.
    let carried: Vec<&str> = wolf_frame
        .iter()
        .filter(|(_, content)| content.is_some())
        .map(|(key, _)| key.as_str())
        .collect();
    assert_eq!(carried, ["probe:husky", "minecraft:woods"]);
    let Some(Tag::Compound(fields)) = &wolf_frame[3].1 else {
        panic!("probe:husky carries content");
    };
    let names: Vec<&str> = fields.iter().map(|(name, _)| name.as_str()).collect();
    // 网络编解码器只写贴图，不写生成条件。
    // The network codec writes the textures only, not the spawn conditions.
    assert_eq!(names, ["assets", "baby_assets"]);
    let sound_frame = table(&full, "minecraft:wolf_sound_variant");
    let (_, Some(Tag::Compound(howl_fields))) = &sound_frame[howl as usize] else {
        panic!("probe:howl carries content");
    };
    let Some((_, Tag::Compound(adult))) =
        howl_fields.iter().find(|(name, _)| name == "adult_sounds")
    else {
        panic!("adult_sounds");
    };
    let ambient = adult
        .iter()
        .find(|(name, _)| name == "ambient_sound")
        .unwrap();
    assert_eq!(
        ambient.1,
        Tag::Compound(vec![
            ("sound_id".to_owned(), Tag::String("probe:howl".to_owned())),
            ("range".to_owned(), Tag::Float(32.0)),
        ])
    );
}

/// 变种定义里的坏引用和坏字段逐条报告。
/// Bad references and fields in variant definitions are reported one by one.
#[test]
fn bad_variant_definitions_are_reported() {
    let packs = Packs::new("bad-variants");
    packs.pack("bad");
    packs.write(
        "bad/data/probe/frog_variant/nowhere.json",
        r#"{"asset_id":"probe:frog","spawn_conditions":[{"priority":1,"condition":{"type":"minecraft:biome","biomes":"probe:nowhere"}}]}"#,
    );
    packs.write(
        "bad/data/probe/pig_variant/square.json",
        r#"{"model":"square","asset_id":"probe:pig","baby_asset_id":"probe:piglet","spawn_conditions":[]}"#,
    );
    packs.write(
        "bad/data/probe/cow_sound_variant/silent.json",
        r#"{"ambient_sound":"probe:missing","hurt_sound":"minecraft:entity.cow.hurt","death_sound":"minecraft:entity.cow.death","step_sound":"minecraft:entity.cow.step"}"#,
    );
    let error = load(&packs.resources(&["vanilla", "file/bad"]))
        .unwrap_err()
        .to_string();
    assert!(error.contains("due to 3 error(s)"), "{error}");
    assert!(
        error.contains("minecraft:frog_variant probe:nowhere")
            && error.contains("ResourceKey[minecraft:worldgen/biome / probe:nowhere]"),
        "{error}"
    );
    assert!(
        error.contains("minecraft:pig_variant probe:square") && error.contains("square"),
        "{error}"
    );
    assert!(
        error.contains("minecraft:cow_sound_variant probe:silent")
            && error.contains("ResourceKey[minecraft:sound_event / probe:missing]"),
        "{error}"
    );
}

/// 绑定了包改过变种表的世界之后，牛的缺省花色、生成时的花色、存档名、叫声和组件里的注册表
/// 计数都按这个世界的表走；放开绑定后回到核心表。
///
/// Once a world whose packs changed the variant tables is bound, a cow's default coat, the coat
/// chosen at spawn, the save name, the voice and the registry size seen by components follow that
/// world's tables; after the binding is released the core tables are back.
#[test]
fn a_bound_world_drives_farm_animal_variants_by_its_tables() {
    use mc_bamboo_blocks::entity::mob::{Mob, MobType, farm_variant};
    use mc_bamboo_protocol::components::cursor::Registry;

    let packs = Packs::new("bound-variants");
    packs.pack("moo");
    packs.write(
        "moo/data/probe/cow_variant/moo.json",
        r##"{"asset_id":"probe:entity/moo","baby_asset_id":"probe:entity/moo_baby","model":"warm","spawn_conditions":[{"priority":5,"condition":{"type":"minecraft:biome","biomes":"#minecraft:is_forest"}}]}"##,
    );
    packs.write(
        "moo/data/probe/cow_sound_variant/low.json",
        r#"{"ambient_sound":"minecraft:entity.cow_moody.ambient","hurt_sound":"minecraft:entity.cow.hurt","death_sound":{"sound_id":"probe:moo_death"},"step_sound":"minecraft:entity.cow.step"}"#,
    );
    let world = load(&packs.resources(&["vanilla", "file/moo"]))
        .unwrap()
        .world
        .unwrap();
    let registries = mc_bamboo_data::world_registries::WorldRegistries::new(&world.tables)
        .unwrap()
        .unwrap();
    let data = mc_bamboo_data::WorldData {
        tags: std::sync::Arc::clone(mc_bamboo_data::TagSet::built_in()),
        registries: Some(std::sync::Arc::new(registries)),
    };
    {
        let _bound = data.bind();
        // 键按路径排：cold、moo、temperate、warm。
        // Keys sort by path: cold, moo, temperate, warm.
        assert_eq!(farm_variant::coat_id(MobType::Cow, "probe:moo"), Some(1));
        assert_eq!(farm_variant::default_coat(MobType::Cow), 2);
        assert_eq!(Registry::COW_VARIANT.entry_count(), 4);
        assert_eq!(Registry::COW_SOUND_VARIANT.entry_count(), 3);
        // 猪表没改，仍是核心表。
        // The pig table is unchanged and stays core.
        assert_eq!(farm_variant::default_coat(MobType::Pig), 1);
        let mut cow = Mob::new(MobType::Cow);
        assert_eq!(cow.variant, 2);
        assert_eq!(
            farm_variant::coat_name(MobType::Cow, cow.variant),
            "minecraft:temperate"
        );
        let forest = mc_bamboo_data::registries::biome::FOREST;
        let mut bound = 0;
        let picked = variant::select_to_spawn("minecraft:cow_variant", &InBiome(forest), |n| {
            bound = n;
            0
        });
        assert_eq!((picked, bound), (Some(1), 1));
        cow.variant = 1;
        assert_eq!(
            farm_variant::coat_name(MobType::Cow, cow.variant),
            "probe:moo"
        );
        cow.sound_variant = farm_variant::sound_id(MobType::Cow, "probe:low").unwrap();
        use farm_variant::Slot;
        assert_eq!(
            farm_variant::sound(&cow, Slot::Ambient),
            "minecraft:entity.cow_moody.ambient"
        );
        // 内联音效退回经典叫声的同一槽。
        // An inline sound falls back to the same slot of the classic voice.
        assert_eq!(
            farm_variant::sound(&cow, Slot::Death),
            "minecraft:entity.cow.death"
        );
    }
    assert_eq!(farm_variant::default_coat(MobType::Cow), 1);
    assert_eq!(Registry::COW_VARIANT.entry_count(), 3);
}

/// 包加的旗帜图案、陶罐图案、盔甲纹饰、唱片、乐器和对话框按键排进各自的表，帧里带着照官方
/// 写的内容；对话框能引用同一批里的新对话框和包里的对话框标签。绑上这个世界后，写死的核心 ID、
/// 默认组件里的核心 ID 和按名字查的 ID 都换成本世界的。
///
/// Banner and pot patterns, trims, songs, instruments and dialogs added by a pack sort into their
/// tables by key, and the frames carry their content as official writes it; a dialog may refer to
/// new dialogs of the same batch and to dialog tags of the pack. With the world bound, core ids
/// written in the server, core ids in default components and ids looked up by name all become this
/// world's.
#[test]
fn keyed_packs_renumber_their_tables_and_the_server_follows() {
    use mc_bamboo_data::keyed::{self, Instrument, Song};
    use mc_bamboo_protocol::components::{ComponentValue, cursor::Holder, defaults};

    let packs = Packs::new("keyed");
    packs.pack("bits");
    let files = [
        (
            "banner_pattern/aaa.json",
            r#"{"asset_id":"probe:aaa","translation_key":"probe.banner.aaa"}"#,
        ),
        (
            "decorated_pot_pattern/aaa.json",
            r#"{"asset_id":"probe:aaa_pottery_pattern"}"#,
        ),
        (
            "trim_pattern/aaa.json",
            r#"{"asset_id":"probe:aaa","description":{"translate":"probe.trim"},"decal":true}"#,
        ),
        (
            "trim_material/aaa.json",
            r##"{"palette_id":"probe:trim/aaa","description":{"translate":"probe.material","color":"#123456"}}"##,
        ),
        (
            "jukebox_song/aaa.json",
            r#"{"sound_event":{"sound_id":"probe:song","range":32},"description":"probe","length_in_seconds":12.5,"comparator_output":7}"#,
        ),
        (
            "instrument/aaa.json",
            r#"{"sound_event":"minecraft:item.goat_horn.sound.3","use_duration":2,"range":64,"durability_damage":3,"description":"probe horn"}"#,
        ),
        (
            "dialog/aaa.json",
            r#"{"type":"minecraft:dialog_list","title":"probe","dialogs":["probe:bbb"]}"#,
        ),
        (
            "dialog/bbb.json",
            r##"{"type":"minecraft:dialog_list","title":"probe","dialogs":"#probe:mine"}"##,
        ),
        ("tags/dialog/mine.json", r#"{"values":["probe:aaa"]}"#),
        (
            "enchantment/aaa.json",
            r##"{"description":"Probe","supported_items":"#minecraft:enchantable/weapon","weight":1,"max_level":3,"min_cost":{"base":1,"per_level_above_first":10},"max_cost":{"base":21,"per_level_above_first":10},"anvil_cost":2,"slots":["mainhand"],"effects":{"minecraft:damage":[{"effect":{"type":"minecraft:add","value":{"type":"minecraft:linear","base":1,"per_level_above_first":1}}}]}}"##,
        ),
        ("world_clock/aaa.json", "{}"),
        (
            "damage_type/aaa.json",
            r#"{"message_id":"probe","scaling":"never","exhaustion":0.5,"effects":"freezing"}"#,
        ),
    ];
    for (path, text) in files {
        packs.write(&format!("bits/data/probe/{path}"), text);
    }
    let world = load(&packs.resources(&["vanilla", "file/bits"]))
        .unwrap()
        .world
        .unwrap();
    // 每张表的新条目都排在原版条目前面（路径 `aaa` 比原版的键小），只有唱片的数字键更小。
    // Each new entry sorts before the vanilla ones (path `aaa` is smaller), except that the
    // numeric song keys are smaller still.
    let expect = |registry: &str| {
        let mut keys: Vec<String> = keyed::core_keys(registry)
            .iter()
            .map(|key| (*key).to_owned())
            .collect();
        keys.push("probe:aaa".to_owned());
        if registry == keyed::DIALOG {
            keys.push("probe:bbb".to_owned());
        }
        keys.sort_by(|a, b| identifier_order(a, b));
        keys
    };
    for registry in keyed::KEYED_TABLES {
        let table = world
            .tables
            .keyed
            .iter()
            .find(|table| table.registry == *registry)
            .unwrap_or_else(|| panic!("{registry} is changed"));
        assert_eq!(table.keys, expect(registry), "{registry}");
    }
    let frames = read_frames(world.frames.frames(true));
    let content = |registry: &str, key: &str| -> Tag {
        let (_, entries) = frames.iter().find(|(name, _)| name == registry).unwrap();
        let (_, content) = entries.iter().find(|(entry, _)| entry == key).unwrap();
        content.clone().unwrap()
    };
    let Tag::Compound(trim) = content(keyed::TRIM_PATTERN, "probe:aaa") else {
        panic!("a compound");
    };
    assert!(trim.contains(&("decal".to_owned(), Tag::Byte(1))));
    let Tag::Compound(horn) = content(keyed::INSTRUMENT, "probe:aaa") else {
        panic!("a compound");
    };
    assert!(horn.contains(&("durability_damage".to_owned(), Tag::Int(3))));
    assert!(horn.contains(&("use_duration".to_owned(), Tag::Float(2.0))));
    // 核心条目在确认了原版包的回执里不带内容。
    // Core entries carry no content for a reply that confirmed the vanilla pack.
    let (_, banners) = frames
        .iter()
        .find(|(name, _)| name == keyed::BANNER_PATTERN)
        .unwrap();
    assert!(
        banners
            .iter()
            .all(|(key, content)| content.is_some() == key.starts_with("probe:"))
    );

    let registries = mc_bamboo_data::world_registries::WorldRegistries::new(&world.tables)
        .unwrap()
        .unwrap();
    let data = mc_bamboo_data::WorldData {
        tags: std::sync::Arc::clone(mc_bamboo_data::TagSet::built_in()),
        registries: Some(std::sync::Arc::new(registries)),
    };
    let disc_13 = mc_bamboo_data::items::MUSIC_DISC_13;
    let core_13 = keyed::id(keyed::JUKEBOX_SONG, "minecraft:13").unwrap();
    let core_comparator = keyed::song(core_13).unwrap().comparator_output;
    {
        let _bound = data.bind();
        let world_13 = keyed::id(keyed::JUKEBOX_SONG, "minecraft:13").unwrap();
        let resolved = defaults::default_in_world(disc_13, kinds_jukebox());
        assert_eq!(
            resolved.as_deref(),
            Some(&ComponentValue::JukeboxPlayable(Holder::Id(world_13)))
        );
        assert_eq!(
            keyed::song(world_13).unwrap().comparator_output,
            core_comparator
        );
        let probe_song = keyed::id(keyed::JUKEBOX_SONG, "probe:aaa").unwrap();
        assert_eq!(
            keyed::song(probe_song),
            Some(Song {
                length_in_seconds: 12.5,
                comparator_output: 7
            })
        );
        let probe_horn = keyed::id(keyed::INSTRUMENT, "probe:aaa").unwrap();
        assert_eq!(probe_horn, 0);
        assert_eq!(
            keyed::instrument(probe_horn),
            Some(Instrument {
                sound: variant::SoundRef::Registered("minecraft:item.goat_horn.sound.3"),
                use_duration: 2.0,
                range: 64.0,
                durability_damage: 3
            })
        );
        // 山羊角的默认乐器（`ponder_goat_horn`）在本世界后移了一位。
        // The goat horn's default instrument (`ponder_goat_horn`) moved up by one in this world.
        let ponder = keyed::id(keyed::INSTRUMENT, "minecraft:ponder_goat_horn").unwrap();
        assert_eq!(
            defaults::default_in_world(
                mc_bamboo_data::items::GOAT_HORN,
                mc_bamboo_data::registries::data_component_type::INSTRUMENT
            )
            .as_deref(),
            Some(&ComponentValue::Instrument(Holder::Id(ponder)))
        );
        // 不祥旗帜按键找本世界的图案 ID。
        // The ominous banner finds this world's pattern ids by key.
        let banner = mc_bamboo_blocks::entity::mob::raider::ominous_banner();
        let patch = banner.patch();
        let Some(ComponentValue::BannerPatterns(layers)) = defaults::resolve(
            banner.item,
            &patch,
            mc_bamboo_data::registries::data_component_type::BANNER_PATTERNS,
        ) else {
            panic!("the ominous banner has patterns");
        };
        assert_eq!(
            layers[0].pattern,
            Holder::Id(keyed::id(keyed::BANNER_PATTERN, "minecraft:rhombus").unwrap())
        );
        assert_eq!(
            mc_bamboo_protocol::components::cursor::Registry::BANNER_PATTERN.entry_count() as usize,
            keyed::core_keys(keyed::BANNER_PATTERN).len() + 1
        );
        assert_eq!(
            mc_bamboo_protocol::packet::dialog::registered_id("probe:bbb"),
            Some(1)
        );
        assert!(
            mc_bamboo_protocol::packet::dialog::inline_definition(
                &mc_bamboo_nbt::parse_snbt(
                    "{type:\"minecraft:dialog_list\",title:\"t\",dialogs:[\"probe:aaa\"]}"
                )
                .unwrap()
            )
            .is_ok()
        );
    }
    assert_eq!(
        mc_bamboo_protocol::packet::dialog::registered_id("probe:bbb"),
        None
    );
    assert_eq!(
        keyed::id(keyed::JUKEBOX_SONG, "minecraft:13"),
        Some(core_13)
    );
}

fn kinds_jukebox() -> i32 {
    mc_bamboo_data::registries::data_component_type::JUKEBOX_PLAYABLE
}

/// 包覆盖的原版伤害类型按包的定义走：玩家受伤的声音、死亡消息的键和分支、饥饿消耗、难度缩放；
/// 新加的类型排进表里，伤害事件和标签里的 ID 换成本世界的编号。
///
/// A vanilla damage type overridden by a pack follows the pack: the hurt sound of a player, the key
/// and branch of the death message, the exhaustion and the difficulty scaling; a new type sorts into
/// the table and ids in damage events and tags become this world's.
#[test]
fn a_damage_type_pack_changes_sounds_messages_exhaustion_and_scaling() {
    use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource, DeathMessageType};
    use mc_bamboo_data::keyed::DamageEffects;

    let packs = Packs::new("damage");
    packs.pack("hurt");
    packs.write(
        "hurt/data/minecraft/damage_type/drown.json",
        r#"{"message_id":"probeDrown","scaling":"always","exhaustion":0.25,"effects":"burning","death_message_type":"intentional_game_design"}"#,
    );
    packs.write(
        "hurt/data/probe/damage_type/aaa.json",
        r#"{"message_id":"probe","scaling":"never","exhaustion":0.375,"effects":"poking"}"#,
    );
    let world = load(&packs.resources(&["vanilla", "file/hurt"]))
        .unwrap()
        .world
        .unwrap();
    let registries = mc_bamboo_data::world_registries::WorldRegistries::new(&world.tables)
        .unwrap()
        .unwrap();
    let data = mc_bamboo_data::WorldData {
        tags: std::sync::Arc::clone(mc_bamboo_data::TagSet::built_in()),
        registries: Some(std::sync::Arc::new(registries)),
    };
    let core_drown = mc_bamboo_data::damage_type_id("minecraft:drown").unwrap();
    let drown = DamageSource::environment(DamageKind::Drown);
    assert!(!drown.scales_with_difficulty());
    {
        let _bound = data.bind();
        assert_eq!(DamageKind::Drown.effects(), DamageEffects::Burning);
        assert_eq!(
            DamageKind::Drown.effects().sound(),
            "minecraft:entity.player.hurt_on_fire"
        );
        assert_eq!(DamageKind::Drown.world_message_id(), "probeDrown");
        assert_eq!(
            DamageKind::Drown.world_death_message_type(),
            DeathMessageType::IntentionalGameDesign
        );
        assert_eq!(DamageKind::Drown.world_exhaustion(), 0.25);
        assert!(drown.scales_with_difficulty());
        // 没覆盖的原版类型仍是原版定义；新类型排在最前，原版的 ID 后移一位。
        // Vanilla types not overridden keep their definitions; the new type sorts first and
        // vanilla ids move up by one.
        assert_eq!(DamageKind::Freeze.effects(), DamageEffects::Freezing);
        assert_eq!(
            mc_bamboo_data::damage_type_id("minecraft:drown"),
            Some(core_drown + 1)
        );
        assert_eq!(mc_bamboo_data::damage_type_id("probe:aaa"), Some(0));
        let kind = DamageKind::from_key("probe:aaa").unwrap();
        assert_ne!(kind, DamageKind::Generic);
        assert_eq!(kind.name(), "probe:aaa");
        assert_eq!(kind.registry_id(), Some(0));
        assert_eq!(DamageKind::from_id(0), Some(kind));
        assert_eq!(kind.world_message_id(), "probe");
        assert_eq!(kind.world_exhaustion(), 0.375);
        assert_eq!(kind.effects(), DamageEffects::Poking);
        assert_eq!(
            DamageKind::from_key("minecraft:drown"),
            Some(DamageKind::Drown)
        );
        assert_eq!(DamageKind::from_id(core_drown + 1), Some(DamageKind::Drown));
        assert_eq!(DamageKind::from_id(-1), None);
        assert_eq!(DamageKind::from_id(i32::MAX), None);
        let source = DamageSource::environment(kind).with_non_player_cause(true);
        assert!(!source.scales_with_difficulty());
        assert_eq!(
            mc_bamboo_blocks::entity::mob::living::killing_blow(&source).damage_type,
            kind
        );
    }
    assert_eq!(DamageKind::Drown.effects(), DamageEffects::Drowning);
    assert_eq!(DamageKind::Drown.world_message_id(), "drown");
    assert_eq!(
        mc_bamboo_data::damage_type_id("minecraft:drown"),
        Some(core_drown)
    );
}

/// 和官方对拍用的那个包（`tools/mc-bamboo-vanilla/fixtures/registry-probe`，复现见
/// `docs/datapack-registry-sync.md`）能加载：十七张表各加一条 `probe:aaa`（对话框另加两条，共
/// 19 条），按官方的键序排进表里；覆盖白狼和溺水，对话框之间、对话框和包里标签之间的引用都绑得上。
///
/// The pack compared against the official encoder (`tools/mc-bamboo-vanilla/fixtures/registry-probe`,
/// reproduced as `docs/datapack-registry-sync.md` describes) loads: seventeen tables each gain a
/// `probe:aaa` (dialogs two more, 19 entries in all) sorted in the official key order, the pale
/// wolf and drowning are overridden, and dialogs bind to each other and to the pack's tags.
#[test]
fn the_registry_probe_fixture_loads_every_wired_table() {
    fn copy(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }
    let packs = Packs::new("probe-fixture");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/mc-bamboo-vanilla/fixtures/registry-probe");
    copy(&fixture, &packs.0.join("probe"));
    let world = load(&packs.resources(&["vanilla", "file/probe"]))
        .unwrap()
        .world
        .unwrap();
    let added = [
        "minecraft:cat_variant",
        "minecraft:cat_sound_variant",
        "minecraft:wolf_sound_variant",
        "minecraft:pig_variant",
        "minecraft:cow_variant",
        "minecraft:cow_sound_variant",
        "minecraft:chicken_variant",
        "minecraft:frog_variant",
        "minecraft:zombie_nautilus_variant",
        "minecraft:banner_pattern",
        "minecraft:decorated_pot_pattern",
        "minecraft:trim_pattern",
        "minecraft:trim_material",
        "minecraft:jukebox_song",
        "minecraft:instrument",
        "minecraft:dialog",
        "minecraft:damage_type",
        "minecraft:enchantment",
    ];
    for registry in added {
        let keys = world.tables.keys(registry).unwrap();
        let mut expected: Vec<&str> = mc_bamboo_data::keyed::core_keys(registry).to_vec();
        expected.push("probe:aaa");
        if registry == "minecraft:dialog" {
            expected.extend(["probe:bbb", "probe:ccc"]);
        }
        expected.sort_by(|a, b| identifier_order(a, b));
        assert_eq!(keys, expected, "{registry}");
    }
    // 只覆盖的条目：键还在。
    // Overridden entries: their keys are still there.
    for (registry, key) in [
        ("minecraft:wolf_variant", "minecraft:pale"),
        ("minecraft:damage_type", "minecraft:drown"),
        ("minecraft:enchantment", "minecraft:sharpness"),
    ] {
        assert!(
            world.tables.keys(registry).unwrap().contains(&key),
            "{registry}"
        );
    }
    // 包的附魔表：覆盖的锋利照包，新加的附魔带着它的效果。
    // The pack's enchantment table: sharpness follows the pack and the new enchantment carries its
    // effects.
    let table = world
        .tables
        .keyed
        .iter()
        .find(|table| table.registry == "minecraft:enchantment")
        .unwrap();
    let mc_bamboo_data::keyed::KeyedData::Enchantments(enchantments) = &table.data else {
        panic!("the enchantment table carries definitions");
    };
    let sharpness = enchantments
        .get(enchantments.id("minecraft:sharpness").unwrap())
        .unwrap();
    assert_eq!((sharpness.max_level, sharpness.anvil_cost), (7, 3));
    let frostbite = enchantments
        .get(enchantments.id("probe:aaa").unwrap())
        .unwrap();
    assert_eq!(frostbite.max_level, 3);
    assert_eq!(frostbite.effects.post_attack.len(), 1);
    assert_eq!(frostbite.effects.damage.len(), 1);
    assert!(
        enchantments.unsupported().is_empty(),
        "{:?}",
        enchantments.unsupported()
    );
}

/// 包覆盖原版试炼刷怪笼配置、再加一份新的：这张表只在服务端用，配置帧和核心相同；绑定这个
/// 世界后，原版试炼室刷怪笼里的引用按包的定义解析，新的键也能用。不合官方 codec 的定义让
/// 世界打不开。
///
/// A pack overrides a vanilla trial spawner config and adds one: the table is server only, so the
/// configuration frames equal core; with the world bound the references in vanilla trial chamber
/// spawners resolve to the pack's definitions and the new key works too. A definition the official
/// codec rejects keeps the world from opening.
#[test]
fn trial_spawner_packs_drive_spawner_references_in_the_bound_world() {
    use mc_bamboo_blocks::behaviour::trial_spawner::FullConfig;

    let packs = Packs::new("trial-spawner");
    packs.pack("trial");
    packs.write(
        "trial/data/minecraft/trial_spawner/trial_chamber/breeze/normal.json",
        r#"{"total_mobs":9.0,"spawn_range":7,"spawn_potentials":[{"data":{"entity":{"id":"minecraft:zombie"}},"weight":2}]}"#,
    );
    packs.write(
        "trial/data/probe/trial_spawner/custom.json",
        r#"{"simultaneous_mobs":5,"ticks_between_spawn":3}"#,
    );
    let world = load(&packs.resources(&["vanilla", "file/trial"]))
        .unwrap()
        .world
        .unwrap();
    // 配置帧逐张和核心帧相同。
    // Every configuration frame equals the core one.
    let core: Vec<u8> = SYNCED_REGISTRIES
        .iter()
        .flat_map(|registry| core_frame(registry.name, true).iter().copied())
        .collect();
    assert_eq!(world.frames.frames(false), core.as_slice());
    let registries = mc_bamboo_data::world_registries::WorldRegistries::new(&world.tables)
        .unwrap()
        .unwrap();
    let data = mc_bamboo_data::WorldData {
        tags: std::sync::Arc::clone(mc_bamboo_data::TagSet::built_in()),
        registries: Some(std::sync::Arc::new(registries)),
    };
    let reference = |normal: &str| {
        Tag::Compound(vec![(
            "normal_config".to_owned(),
            Tag::String(normal.to_owned()),
        )])
    };
    {
        let _bound = data.bind();
        let breeze = FullConfig::read(&reference("minecraft:trial_chamber/breeze/normal"));
        assert_eq!(breeze.normal.total_mobs, 9.0);
        assert_eq!(breeze.normal.spawn_range, 7);
        assert_eq!(breeze.normal.spawn_potentials.len(), 1);
        assert_eq!(breeze.normal.spawn_potentials[0].weight, 2);
        let custom = FullConfig::read(&reference("probe:custom"));
        assert_eq!(custom.normal.simultaneous_mobs, 5.0);
        assert_eq!(custom.normal.ticks_between_spawn, 3);
        // 没被覆盖的原版配置照旧。
        // Vanilla configs left alone are unchanged.
        let stray = FullConfig::read(&reference("minecraft:trial_chamber/ranged/stray/normal"));
        assert_eq!(stray.normal.spawn_potentials.len(), 1);
        assert!(!breeze.pending_references && !custom.pending_references);
    }
    // 读的线程绑着内置数据（世界生成、放置地物）：先按内置表读并留着引用，方块实体第一次在
    // 世界线程上跑时按本世界的表定下来；本世界也没有的键只让那一份配置回到默认值。
    // A reading thread bound to the built-in data (world generation, feature placement) reads
    // from the built-in table and keeps the references; the block entity's first run on a world
    // thread settles them against this world's table, and a key this world lacks defaults only
    // its own config.
    let late = |key: &str| {
        let _built_in = mc_bamboo_data::world_data::bind_built_in();
        let mut tag = reference(key);
        if let Tag::Compound(fields) = &mut tag {
            fields.push((
                "ominous_config".to_owned(),
                Tag::String("probe:absent".to_owned()),
            ));
            fields.push(("required_player_range".to_owned(), Tag::Int(9)));
        }
        FullConfig::read(&tag)
    };
    let mut breeze = late("minecraft:trial_chamber/breeze/normal");
    let mut custom = late("probe:custom");
    assert!(breeze.pending_references && custom.pending_references);
    assert_eq!(breeze.normal.total_mobs, 2.0);
    assert_eq!(custom.normal, Default::default());
    assert_eq!(
        custom.write()[0],
        (
            "normal_config".to_owned(),
            Tag::String("probe:custom".to_owned())
        )
    );
    {
        let _bound = data.bind();
        breeze.resolve_references();
        custom.resolve_references();
    }
    assert!(!breeze.pending_references && !custom.pending_references);
    assert_eq!(breeze.normal.total_mobs, 9.0);
    assert_eq!(custom.normal.simultaneous_mobs, 5.0);
    assert_eq!(custom.ominous, Default::default());
    assert_eq!(
        custom.write(),
        vec![
            (
                "normal_config".to_owned(),
                Tag::String("probe:custom".to_owned())
            ),
            ("required_player_range".to_owned(), Tag::Int(9)),
        ]
    );

    packs.write(
        "trial/data/probe/trial_spawner/broken.json",
        r#"{"spawn_range":0}"#,
    );
    let Err(error) = load(&packs.resources(&["vanilla", "file/trial"])) else {
        panic!("the world must not open");
    };
    let error = error.to_string();
    assert!(
        error.contains("minecraft:trial_spawner probe:broken")
            && error.contains("spawn_range: Value 0 outside of range [1:128]"),
        "{error}"
    );
}

/// 从帧里切出每一条的（键，NBT 字节）。
/// Cut (key, NBT bytes) for every entry out of a frame.
fn frame_entries(frame: &[u8]) -> Vec<(String, Vec<u8>)> {
    fn varint(bytes: &[u8], at: &mut usize) -> usize {
        let mut value = 0usize;
        let mut shift = 0;
        loop {
            let byte = bytes[*at];
            *at += 1;
            value |= usize::from(byte & 0x7f) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                return value;
            }
        }
    }
    fn string(bytes: &[u8], at: &mut usize) -> String {
        let len = varint(bytes, at);
        let text = String::from_utf8(bytes[*at..*at + len].to_vec()).unwrap();
        *at += len;
        text
    }
    let mut at = 0;
    let _length = varint(frame, &mut at);
    let _id = varint(frame, &mut at);
    let _name = string(frame, &mut at);
    let count = varint(frame, &mut at);
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let key = string(frame, &mut at);
        let present = frame[at] != 0;
        at += 1;
        let start = at;
        if present {
            let mut reader = mc_bamboo_nbt::Reader::new(
                &frame[at..],
                mc_bamboo_nbt::Accounter::with_depth(u64::MAX, 512),
            );
            let tag = reader.any_tag().unwrap().unwrap();
            let mut bytes = Vec::new();
            tag.write_network(&mut bytes);
            at += bytes.len();
        }
        out.push((key, frame[start..at].to_vec()));
    }
    out
}

/// 原版 42 个附魔经本端 `Enchantment.DIRECT_CODEC` 写出的 NBT，和官方核心帧里的逐字节相同。
///
/// The NBT the local `Enchantment.DIRECT_CODEC` writes for the 42 vanilla enchantments equals the
/// official core frame entry by entry, byte for byte.
#[test]
fn core_enchantments_encode_to_the_official_frame() {
    let official = frame_entries(core_frame("minecraft:enchantment", true));
    let values = core_values("minecraft:enchantment");
    assert_eq!(values.len(), official.len());
    let mut wrong = Vec::new();
    for ((key, value), (official_key, official_nbt)) in values.iter().zip(&official) {
        assert_eq!(key, official_key);
        let tag =
            super::enchantment::decode(value).unwrap_or_else(|error| panic!("{key}: {error}"));
        let mut nbt = Vec::new();
        tag.write_network(&mut nbt);
        if &nbt != official_nbt {
            wrong.push(key.clone());
        }
    }
    assert!(wrong.is_empty(), "{} differ: {wrong:?}", wrong.len());
}

/// 包改时间线：整张表按 `Timeline.DIRECT_CODEC` 解码，服务端读的轨道冻结下来；网络 NBT 只留可同步
/// 的轨道、时间标记按 `show_in_commands` 写成复合或整数。不认识的时钟、超出周期的关键帧和时间标记、
/// 乱序关键帧、修饰库里没有的修饰都整批报错。
///
/// A pack changes timelines: the whole table decodes with `Timeline.DIRECT_CODEC` and the tracks
/// the server reads are frozen; the network NBT keeps only syncable tracks and writes time markers as
/// a compound or a plain int by `show_in_commands`. Unknown clocks, keyframes and markers outside the
/// period, unordered keyframes and modifiers outside the type's library fail the batch.
#[test]
fn pack_timelines_decode_freeze_and_validate() {
    use mc_bamboo_data::timeline::{Attribute, Modifier, Value};

    let packs = Packs::new("timelines");
    packs.pack("days");
    packs.write(
        "days/data/minecraft/timeline/day.json",
        r##"{"clock":"minecraft:overworld","period_ticks":12000,
            "time_markers":{"minecraft:day":{"ticks":500,"show_in_commands":true},"minecraft:wake_up_from_sleep":0},
            "tracks":{
              "minecraft:gameplay/sky_light_level":{"modifier":"multiply","keyframes":[{"ticks":0,"value":1.0},{"ticks":6000,"value":0.25}]},
              "minecraft:gameplay/monsters_burn":{"modifier":"or","keyframes":[{"ticks":0,"value":true},{"ticks":6000,"value":false}]},
              "minecraft:visual/sky_color":{"keyframes":[{"ticks":0,"value":"#78a7ff"}]}
            }}"##,
    );
    let world = load(&packs.resources(&["vanilla", "file/days"]))
        .unwrap()
        .world
        .unwrap();
    let timelines = world.tables.timelines.as_ref().expect("timelines frozen");
    let keys: Vec<&str> = timelines.iter().map(|t| t.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "minecraft:day",
            "minecraft:early_game",
            "minecraft:moon",
            "minecraft:villager_schedule"
        ]
    );
    let day = &timelines[0];
    assert_eq!(day.period, Some(12_000));
    let sky = day.track(Attribute::SkyLightLevel).unwrap();
    assert_eq!(sky.modifier, Modifier::Multiply);
    assert_eq!(
        sky.keyframes,
        [(0, Value::Float(1.0)), (6000, Value::Float(0.25))]
    );
    assert!(day.track(Attribute::MonstersBurn).is_some());
    assert!(day.track(Attribute::SunAngle).is_none());
    assert_eq!(day.markers.len(), 2);
    // 核心时间线原样沿用。 / Core timelines are kept as they are.
    let moon = &timelines[2];
    assert_eq!(moon.period, Some(192_000));
    assert_eq!(moon.track(Attribute::MoonPhase).unwrap().keyframes.len(), 8);

    // 网络帧：天空颜色可同步、留下；怪物燃烧不可同步、去掉。
    // Network frame: the syncable sky colour stays; monsters_burn is not syncable and goes.
    let frame = world.frames.frames(false).to_vec();
    let text = String::from_utf8_lossy(&frame);
    assert!(text.contains("minecraft:visual/sky_color"));
    assert!(text.contains("minecraft:gameplay/sky_light_level"));
    assert!(!text.contains("minecraft:gameplay/monsters_burn"));

    for (body, error) in [
        (
            r#"{"clock":"minecraft:moon_clock"}"#,
            "Unknown registry key in ResourceKey[minecraft:root / minecraft:world_clock]: minecraft:moon_clock",
        ),
        (
            r#"{"clock":"minecraft:overworld","period_ticks":100,"tracks":{"minecraft:gameplay/monsters_burn":{"keyframes":[{"ticks":101,"value":true}]}}}"#,
            "Keyframe at tick 101 must be in range [0; 100]",
        ),
        (
            r#"{"clock":"minecraft:overworld","period_ticks":100,"time_markers":{"probe:late":100}}"#,
            "Time Marker probe:late must be in range [0; 100)",
        ),
        (
            r#"{"clock":"minecraft:overworld","tracks":{"minecraft:gameplay/monsters_burn":{"keyframes":[{"ticks":5,"value":true},{"ticks":1,"value":false}]}}}"#,
            "Keyframes must be ordered by ticks field",
        ),
        (
            r#"{"clock":"minecraft:overworld","tracks":{"minecraft:gameplay/monsters_burn":{"modifier":"add","keyframes":[{"ticks":0,"value":true}]}}}"#,
            "Modifier add is not valid for minecraft:gameplay/monsters_burn",
        ),
        (
            r#"{"clock":"minecraft:overworld","tracks":{"minecraft:gameplay/sky_light_level":{"keyframes":[{"ticks":0,"value":16.0}]}}}"#,
            "16.0 is not in range [0.0; 15.0]",
        ),
    ] {
        let packs = Packs::new("bad-timeline");
        packs.pack("bad");
        packs.write("bad/data/probe/timeline/bad.json", body);
        let Err(message) = load(&packs.resources(&["vanilla", "file/bad"])) else {
            panic!("{body}: the batch fails");
        };
        let message = message.to_string();
        assert!(message.contains(error), "{body}: {message}");
    }
}

#[test]
fn sulfur_cube_packs_stack_in_registry_order_and_reapply_on_load() {
    use mc_bamboo_blocks::entity::{
        Entity,
        mob::{DamageKind, MobType, nbt, sulfur_cube},
    };
    use mc_bamboo_data::{items, registries::attribute, variant::SoundRef};
    use mc_bamboo_protocol::item::ItemStack;

    let packs = Packs::new("sulfur");
    packs.pack("magma");
    let first = r#"{
        "items":["minecraft:tnt"],
        "attribute_modifiers":[{"id":"probe:jump","attribute":"minecraft:bounciness","operation":"add_value","amount":0.25}],
        "buoyant":true,
        "contact_damage":{"damage_type":"minecraft:cactus","amount":3.5,"attribute_to_source":true},
        "explosion":{"fuse":7,"power":2,"causes_fire":true},
        "knockback_modifiers":{"horizontal_power":1,"vertical_power":2},
        "sound_settings":{"hit_sound":"minecraft:entity.cow.hurt","push_sound":"minecraft:entity.cow.step","push_sound_impulse_threshold":0.1,"push_sound_cooldown":0.5}
    }"#;
    let last = r##"{
        "items":"#minecraft:sulfur_cube_archetype/explosive",
        "attribute_modifiers":[],
        "contact_damage":{"damage_type":"minecraft:in_fire","amount":1.5,"attribute_to_source":false},
        "knockback_modifiers":{"horizontal_power":3,"vertical_power":4},
        "sound_settings":{"hit_sound":{"sound_id":"probe:pop","range":6},"push_sound":"minecraft:entity.cow.step","push_sound_impulse_threshold":0.2,"push_sound_cooldown":1}
    }"##;
    packs.write("magma/data/probe/sulfur_cube_archetype/aaa.json", first);
    packs.write(
        "magma/data/minecraft/sulfur_cube_archetype/explosive.json",
        last,
    );
    let world = load(&packs.resources(&["vanilla", "file/magma"]))
        .unwrap()
        .world
        .unwrap();
    let frames = read_frames(world.frames.frames(true));
    let (_, entries) = frames
        .iter()
        .find(|(key, _)| key == "minecraft:sulfur_cube_archetype")
        .unwrap();
    assert_eq!(entries.len(), 13);
    assert_eq!(entries[0].0, "probe:aaa");
    assert!(entries[0].1.is_some() && entries[1].1.is_none() && entries[2].1.is_some());
    let data = mc_bamboo_data::WorldData {
        registries: world_registries::WorldRegistries::new(&world.tables)
            .unwrap()
            .map(Arc::new),
        ..Default::default()
    };
    let _bound = data.bind();
    let mut me = Entity::by_mob_type(MobType::SulfurCube, Default::default());
    me.with_mob(|me, mob| {
        assert!(sulfur_cube::equip_item(me, mob, &ItemStack::new(items::TNT, 1)).is_some());
        assert_eq!(mob.sulfur_cube.archetypes, [0, 2]);
        assert!(mob.sulfur_cube.floats_in_liquids);
        assert_eq!(mob.sulfur_cube.knockback_modifiers.vertical_power, 4.0);
        assert_eq!(
            mob.sulfur_cube
                .with_sound_settings(|settings| settings.hit_sound.clone()),
            SoundRef::Inline {
                id: "probe:pop".into(),
                range: Some(6.0)
            }
        );
        let hits = &mob.sulfur_cube.contact_damages;
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].damage_type, DamageKind::Cactus);
        assert_eq!(hits[1].damage_type, DamageKind::InFire);
        assert_eq!(mob.attributes.value(attribute::BOUNCINESS), 0.25);
    })
    .unwrap();
    {
        use crate::{inbound::PlayerId, player::Player, region::Region};
        use mc_bamboo_blocks::entity::mob::{DamageSource, MobEvent};
        use mc_bamboo_core::Vec3;
        use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(324);
        let at = Vec3::new(0.0, 0.0, -2.0);
        region.insert_player(Player::new(
            id,
            uuid::Uuid::nil(),
            "Aim".into(),
            GameMode::Survival,
            ClientInformation::default(),
            at,
        ));
        let before = me.kind.mob().unwrap().health;
        let target = region.entities.spawn(me.clone());
        let (mut level, ticks) = region.entity_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        assert!(world.hurt_mob(target, DamageSource::player(id.0, at, false), 4.0));
        let actual = world.entity(target).unwrap();
        let mob = actual.kind.mob().unwrap();
        assert_eq!(mob.health, before);
        assert!(mob.knockback_sync);
        assert_eq!(actual.delta.z, f64::from(3.0_f32 * 2.0 * 0.4));
        assert_eq!(
            actual.delta.y,
            f64::from(4.0_f32 * 0.5 * (1.0 / 1.5) * 2.0) * 1.2
        );
        assert!(mob.events.iter().any(|event|matches!(event,MobEvent::InlineSound{location,fixed_range:Some(6.0),hostile:false,volume:1.0,pitch:1.0,..} if location=="probe:pop")));
        assert!(world.knockback_mob_from(target, 0.5, (0.0, -1.0), Some(id.0), 4.0, true));
        let after = world.entity(target).unwrap();
        assert_eq!(after.delta.z, actual.delta.z + actual.delta.z / 8.0);
    }
    let saved = nbt::write_mob(&me.split()).unwrap();
    let mut loaded = Entity::by_mob_type(MobType::SulfurCube, Default::default());
    nbt::load_into(&mut loaded, &saved).unwrap();
    loaded
        .with_mob(|me, mob| {
            assert_eq!(mob.attributes.value(attribute::BOUNCINESS), 0.25);
            assert!(sulfur_cube::prime(me, mob, false));
            assert_eq!(mob.sulfur_cube.max_fuse, 7);
            sulfur_cube::collect_equipment_changes(mob, ItemStack::empty());
            assert_eq!(mob.attributes.value(attribute::BOUNCINESS), 0.0);
            assert!(mob.sulfur_cube.contact_damages.is_empty());
            mob.sulfur_cube.with_sound_settings(|settings| {
                assert_eq!(*settings, sulfur_cube::DEFAULT_SOUND_SETTINGS);
            });
        })
        .unwrap();
    packs.write(
        "magma/data/probe/sulfur_cube_archetype/aaa.json",
        &first.replace("\"fuse\":7", "\"fuse\":0"),
    );
    assert!(load(&packs.resources(&["vanilla", "file/magma"])).is_err());
}

#[test]
fn block_transformer_packs_drive_item_defaults_overrides_and_drops() {
    use crate::{inbound::PlayerId, interaction, player::Player, region::Region};
    use mc_bamboo_blocks::{BlockHit, BlockState, InteractionResult, level::Effect, state::AXIS};
    use mc_bamboo_core::{Axis, BlockPos, Direction, Hand, Vec3};
    use mc_bamboo_data::{blocks, items, registries::data_component_type::BLOCK_TRANSFORMER};
    use mc_bamboo_protocol::{
        components::{ComponentValue, cursor::Registry, defaults},
        item::ItemStack,
        packet::play::GameMode,
    };

    let packs = Packs::new("transforms");
    packs.pack("tools");
    packs.write(
        "tools/data/probe/worldgen/block_state_provider/log.json",
        r#"{"id":"birch_log"}"#,
    );
    packs.write(
        "tools/data/probe/worldgen/block_state_provider/gold.json",
        r#"{"type":"weighted","entries":[{"weight":1,"data":"gold_block"}]}"#,
    );
    packs.write(
        "tools/data/probe/block_transformer/aaa.json",
        r#"[{
        "block_state_provider":"probe:gold","disallowed_faces":["down"],
        "sound":{"sound_id":"probe:click","range":6},"particle":"wax_off",
        "loot":"minecraft:till/rooted_dirt","drop_strategy":"clicked_face"
    }]"#,
    );
    packs.write(
        "tools/data/minecraft/block_transformer/axe.json",
        r#"[{
        "block_state_provider":{"type":"rule_based","rules":[
            {"if_true":{"type":"matching_blocks","blocks":"stone"},"then":{"id":"sand"}},
            {"if_true":{"type":"matching_blocks","blocks":["oak_log"]},
             "then":{"type":"copy_properties","source":"probe:log"}}
        ]},"update_from_neighbors":false,"particle":"wax_on","item_damage_per_use":2
    },{"block_state_provider":{"id":"iron_block"}}]"#,
    );
    let world = load(&packs.resources(&["vanilla", "file/tools"]))
        .unwrap()
        .world
        .unwrap();
    let frames = read_frames(world.frames.frames(true));
    let (_, entries) = frames
        .iter()
        .find(|(key, _)| key == "minecraft:block_transformer")
        .unwrap();
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0].0, "probe:aaa");
    assert!(entries[0].1.is_some() && entries[1].1.is_some() && entries[2].1.is_none());
    assert_eq!(
        mc_bamboo_nbt::json::tag_to_json(entries[0].1.as_ref().unwrap())[0]["block_state_provider"],
        "probe:gold"
    );
    let data = mc_bamboo_data::WorldData {
        registries: world_registries::WorldRegistries::new(&world.tables)
            .unwrap()
            .map(Arc::new),
        ..Default::default()
    };
    let _bound = data.bind();
    assert_eq!(Registry::BLOCK_TRANSFORMER.entry_count(), 4);
    assert_eq!(
        defaults::default_in_world(items::IRON_AXE, BLOCK_TRANSFORMER).as_deref(),
        Some(&ComponentValue::BlockTransformer(1))
    );

    let mut region = Region::new(2, 20, false);
    let id = PlayerId(1);
    let player = Player::new(
        id,
        uuid::Uuid::from_u64_pair(1, 9),
        "Farmer".into(),
        GameMode::Survival,
        Default::default(),
        Vec3::new(0.5, 64.0, 3.5),
    );
    let mut actor = interaction::actor_of(&player, id);
    region.insert_player(player);
    let pos = BlockPos::new(0, 64, 0);
    let log = BlockState(blocks::OAK_LOG).with(AXIS, Axis::X);
    let mut click = |stack: &ItemStack, face: Direction, old: u32| {
        actor.main_hand = stack.item;
        region.chunks.set_block(pos, old);
        let hit = BlockHit {
            pos,
            face,
            location: Vec3::new(0.5, 65.0, 0.5),
            inside: false,
        };
        let result = {
            let (mut level, ticks) = region.block_level();
            mc_bamboo_blocks::use_item_on_with_stack(
                &mut level,
                ticks,
                &actor,
                Hand::Main,
                &hit,
                stack,
            )
        };
        (region.chunks.block(pos).unwrap(), result)
    };
    let mut axe = ItemStack::new(items::IRON_AXE, 1);
    let (state, result) = click(&axe, Direction::Up, log.0);
    assert_eq!(
        BlockState(state),
        BlockState(blocks::BIRCH_LOG).with(AXIS, Axis::X)
    );
    assert!(result.effects.iter().any(|e| matches!(
        e,
        Effect::LevelEvent {
            event: 3003,
            except_initiator: true,
            ..
        }
    )));
    assert_eq!(
        click(&axe, Direction::Up, blocks::DIRT).0,
        blocks::IRON_BLOCK
    );
    axe.removed.push(BLOCK_TRANSFORMER);
    assert_eq!(
        click(&axe, Direction::Up, log.0).1.result,
        InteractionResult::Pass
    );
    let mut stick = ItemStack::new(items::STICK, 2);
    stick.added.push((BLOCK_TRANSFORMER, vec![0]));
    assert_eq!(click(&stick, Direction::Down, log.0).0, log.0);
    let (state, result) = click(&stick, Direction::Up, log.0);
    assert_eq!(state, blocks::GOLD_BLOCK);
    assert!(result.effects.iter().any(
        |e| matches!(e, Effect::InlineSound{id, except_initiator:true,..} if id=="probe:click")
    ));
    assert!(
        result
            .effects
            .iter()
            .any(|e| matches!(e, Effect::LevelEvent { event: 3004, .. }))
    );
    assert!(region.entities.ids().into_iter().any(|uid| {
        region.entities.public_at(uid).is_some_and(|e| matches!(&e.kind, mc_bamboo_blocks::entity::KindPublic::Item{stack,..} if stack.item == items::HANGING_ROOTS))
    }));
    packs.write(
        "tools/data/probe/block_transformer/aaa.json",
        r#"[{"block_state_provider":{"id":"stone"},"item_damage_per_use":-1}]"#,
    );
    assert!(
        load(&packs.resources(&["vanilla", "file/tools"]))
            .err()
            .unwrap()
            .to_string()
            .contains("item_damage_per_use")
    );
}

#[test]
fn weighted_states_use_the_compact_block_state_codec() {
    let registry = "minecraft:worldgen/block_state_provider";
    let key = "minecraft:cave_vines_body";
    let (_, value) = core_values(registry)
        .into_iter()
        .find(|(k, _)| k == key)
        .unwrap();
    let (_, expected) = frame_entries(core_frame(registry, true))
        .into_iter()
        .find(|(k, _)| k == key)
        .unwrap();
    let check = |value: Value| {
        let (_, tag) = transformer::provider(&value).unwrap();
        let mut bytes = Vec::new();
        tag.write_network(&mut bytes);
        assert_eq!(bytes, expected);
    };
    check(value.clone());
    let mut explicit = value;
    explicit["entries"][0]["data"] =
        serde_json::json!({"id":"cave_vines_plant","properties":{"berries":"false"}});
    check(explicit);
}

#[test]
fn noise_parameters_and_density_cycles_fail_at_world_open() {
    let packs = Packs::new("generation-references");
    packs.pack("bad");
    let file = "bad/data/probe/worldgen/noise/custom.json";
    for (name, value) in [
        ("base_octave", 33),
        ("base_octave", -33),
        ("octave_count", 0),
        ("octave_count", 33),
        ("base_amplitude", 0),
    ] {
        let mut noise = serde_json::json!({"base_octave":-1});
        noise[name] = value.into();
        packs.write(file, &noise.to_string());
        let error = load(&packs.resources(&["vanilla", "file/bad"]))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("probe:custom") && error.contains(name),
            "{error}"
        );
    }
    packs.write(file, r#"{"base_octave":-32,"octave_count":32}"#);
    packs.write(
        "bad/data/probe/worldgen/density_function/first.json",
        r#"{"type":"minecraft:abs","input":"probe:second"}"#,
    );
    packs.write(
        "bad/data/probe/worldgen/density_function/second.json",
        r#"{"type":"minecraft:abs","input":"probe:first"}"#,
    );
    let error = load(&packs.resources(&["vanilla", "file/bad"]))
        .unwrap_err()
        .to_string();
    assert!(error.contains("references itself"), "{error}");
}

#[test]
fn named_state_providers_drive_live_features_and_reject_dangling_holders() {
    use crate::region::Region;
    use mc_bamboo_blocks::{Level, World};
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks;

    let packs = Packs::new("named-states");
    packs.pack("named");
    let provider = "named/data/minecraft/worldgen/block_state_provider/flower_plain.json";
    packs.write(
        provider,
        r#"{"type":"rule_based","rules":[],"fallback":"probe:flower"}"#,
    );
    let flower = "named/data/probe/worldgen/block_state_provider/flower.json";
    let load_pack = || load(&packs.resources(&["vanilla", "file/named"]));
    assert!(
        load_pack()
            .unwrap_err()
            .to_string()
            .contains("probe:flower")
    );
    packs.write(flower, r#"{"type":"rotated","state":"flower_plain"}"#);
    assert!(load_pack().unwrap_err().to_string().contains("cyclic"));
    packs.write(flower, r#"{"id":"poppy"}"#);
    packs.write(
        "named/data/minecraft/worldgen/block_state_provider/soil_beneath_tree.json",
        r#"{"id":"stone"}"#,
    );
    let loaded = load_pack().unwrap();
    assert!(loaded.unsupported.is_empty());
    let registry = loaded.generation.as_ref().unwrap().tables.features();
    let oak = registry
        .feature(registry.feature_id("minecraft:oak").unwrap())
        .unwrap();
    assert_eq!(oak.config["below_trunk_provider"]["id"], "minecraft:stone");
    let frames = read_frames(loaded.world.unwrap().frames.frames(true));
    let entries = &frames
        .iter()
        .find(|(key, _)| key == mc_bamboo_data::keyed::BLOCK_STATE_PROVIDER)
        .unwrap()
        .1;
    assert_eq!(entries.len(), 9);
    let entry = |key| entries.iter().find(|(id, _)| id == key).unwrap().1.as_ref();
    let tag = entry("minecraft:flower_plain").unwrap();
    assert_eq!(
        mc_bamboo_nbt::json::tag_to_json(tag)["fallback"],
        "probe:flower"
    );
    assert_eq!(
        mc_bamboo_nbt::json::tag_to_json(entry("probe:flower").unwrap())["id"],
        "minecraft:poppy"
    );
    assert!(entry("minecraft:flower_meadow").is_none());

    let mut region = Region::new(2, 20, false);
    region.global.world_gen.generation = loaded.generation;
    let pos = BlockPos::new(0, 64, 0);
    region
        .chunks
        .set_block(BlockPos::new(0, 63, 0), blocks::DIRT);
    region.chunks.set_block(pos, blocks::AIR);
    {
        let (mut level, ticks) = region.block_level();
        let live = level.live_features().unwrap();
        let mut world = World::new(&mut level, ticks);
        assert!(live.place_feature(&mut world, "minecraft:flower_plain", pos));
    }
    assert_eq!(region.chunks.block(pos), Some(blocks::POPPY));
    packs.write(
        "named/data/minecraft/worldgen/block_state_provider/podzol_beneath_tree.json",
        r#"{"id":"stone"}"#,
    );
    let guarded = load_pack().unwrap();
    assert_eq!(guarded.unsupported.len(), 1);
    assert_eq!(guarded.unsupported[0].key, "minecraft:podzol_beneath_tree");
}

#[test]
fn named_material_conditions_select_the_exact_vertical_boundary() {
    use mc_bamboo_blocks::{BlockState, state::AXIS};
    use mc_bamboo_core::Axis;
    use mc_bamboo_data::blocks;
    use mc_bamboo_worldgen::chunk::Stage;

    let packs = Packs::new("material-conditions");
    packs.pack("surface");
    let load_pack = || load(&packs.resources(&["vanilla", "file/surface"]));
    packs.write(
        "surface/data/minecraft/worldgen/material_rule/overworld.json",
        r#"{"type":"sequence","sequence":[
        {"type":"condition","if_true":"probe:boundary","then_run":"probe:upper"},
        {"type":"block","result_state":"gold_block"}]}"#,
    );
    packs.write(
        "surface/data/probe/worldgen/material_rule/upper.json",
        r#"{"type":"block","result_state":{"id":"oak_log","properties":{"axis":"x"}}}"#,
    );
    let condition = "surface/data/probe/worldgen/material_condition/boundary.json";
    packs.write(condition, r#"{"type":"not","invert":"probe:boundary"}"#);
    assert!(load_pack().unwrap_err().to_string().contains("recursive"));
    packs.write(condition, r#"{"type":"not","invert":"probe:unknown"}"#);
    assert!(
        load_pack()
            .unwrap_err()
            .to_string()
            .contains("probe:unknown")
    );
    packs.write(condition, r#"{"type":"y_above","anchor":{"absolute":-63},"surface_depth_multiplier":0,"add_stone_depth":false}"#);
    let loaded = load_pack().unwrap();
    assert!(loaded.unsupported.is_empty());
    let context = loaded.generation.unwrap();
    let generator = context
        .tables
        .shared_generator("minecraft:overworld", 1234)
        .unwrap();
    let layers = generator.terrain(0, 0, Stage::Surface).unwrap();
    assert_eq!(generator.level_min_y(), -64);
    assert_eq!(
        layers[0],
        [mc_bamboo_data::state_cell(blocks::GOLD_BLOCK); 256]
    );
    let log = BlockState(blocks::OAK_LOG).with(AXIS, Axis::X).0;
    assert_eq!(layers[1], [mc_bamboo_data::state_cell(log); 256]);
}

#[test]
fn pack_carvers_disable_tunnels_and_validate_ranges() {
    use mc_bamboo_worldgen::{Worldgen, chunk::Stage};

    let packs = Packs::new("world-carvers");
    packs.pack("caves");
    let load_pack = || load(&packs.resources(&["vanilla", "file/caves"]));
    let write = |key: &str, value: &Value| {
        packs.write(
            &format!("caves/data/minecraft/worldgen/carver/{key}.json"),
            &value.to_string(),
        );
    };
    let raw: Value = serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).unwrap();
    for (key, config) in raw["carver"].as_object().unwrap() {
        let mut changed = config.clone();
        changed["probability"] = 0.0.into();
        write(key.strip_prefix("minecraft:").unwrap(), &changed);
    }
    let loaded = load_pack().unwrap();
    assert!(loaded.unsupported.is_empty());
    let context = loaded.generation.unwrap();
    let sample = |world: &Worldgen, stage| {
        world
            .shared_generator("minecraft:overworld", 1234)
            .unwrap()
            .terrain(0, 0, stage)
            .unwrap()
    };
    let surface = sample(Worldgen::shared().unwrap(), Stage::Surface);
    assert!(surface != sample(Worldgen::shared().unwrap(), Stage::Carvers));
    assert!(surface == sample(&context.tables, Stage::Carvers));

    let mut bad = raw["carver"]["minecraft:canyon"].clone();
    bad["shape"]["width_smoothness"] = 0.into();
    write("canyon", &bad);
    let context = load_pack().unwrap().generation.unwrap();
    let err = context
        .tables
        .shared_generator("minecraft:overworld", 1234)
        .unwrap_err();
    assert!(err.contains("width_smoothness"), "{err}");
    let mut bad = raw["carver"]["minecraft:cave"].clone();
    bad["probability"] = (-0.01).into();
    write("canyon", &raw["carver"]["minecraft:canyon"]);
    write("cave", &bad);
    let context = load_pack().unwrap().generation.unwrap();
    let err = context
        .tables
        .shared_generator("minecraft:overworld", 1234)
        .unwrap_err();
    assert!(err.contains("probability"), "{err}");
}

#[test]
fn ambient_tracks_keep_their_network_types_and_other_timeline_entries() {
    let packs = Packs::new("ambient-tracks");
    packs.pack("evening");
    let definition = serde_json::json!({
        "clock":"overworld",
        "time_markers":{"probe:dinner":7},
        "tracks":{
            "visual/default_dripstone_particle":{"keyframes":[{"ticks":0,"value":{"type":"flame"}}]},
            "visual/ambient_particles":{"modifier":"append","keyframes":[{"ticks":0,"value":[
                {"particle":{"type":"ash"},"probability":0.25}
            ]}]},
            "audio/ambient_sounds":{"keyframes":[{"ticks":0,"value":{
                "mood":{"sound":"ambient.cave","tick_delay":80,"block_search_extent":6,"offset":1.5},
                "additions":{"sound":{"sound_id":"probe:chime","range":12},"tick_chance":0.125}
            }}]},
            "audio/background_music":{"keyframes":[{"ticks":0,"value":{
                "default":{"sound":"music.game","min_delay":10,"max_delay":20,"replace_current_music":false}
            }}]},
            "gameplay/monsters_burn":{"keyframes":[{"ticks":0,"value":true}]},
            "gameplay/natural_mob_spawns":{"keyframes":[{"ticks":0,"value":{"spawns_by_category":{},"spawn_costs":{}}}]}
        }
    });
    let path = "evening/data/probe/timeline/dinner.json";
    packs.write(path, &definition.to_string());
    let load_pack = || load(&packs.resources(&["vanilla", "file/evening"]));
    let loaded = load_pack().unwrap();
    let world = loaded.world.unwrap();
    let table = world.tables.timelines.as_ref().unwrap();
    let entry = table.iter().find(|t| t.key == "probe:dinner").unwrap();
    assert_eq!(entry.markers[0].ticks, 7);
    assert!(
        entry
            .track(mc_bamboo_data::timeline::Attribute::MonstersBurn)
            .is_some()
    );
    fn field<'a>(tag: &'a Tag, key: &str) -> &'a Tag {
        let Tag::Compound(map) = tag else {
            panic!("expected compound for {key}")
        };
        &map.iter().find(|(k, _)| k == key).unwrap().1
    }
    for confirmed in [true, false] {
        let frames = read_frames(world.frames.frames(confirmed));
        let entries = &frames
            .iter()
            .find(|(key, _)| key == "minecraft:timeline")
            .unwrap()
            .1;
        let tag = entries
            .iter()
            .find(|(key, _)| key == "probe:dinner")
            .unwrap()
            .1
            .as_ref()
            .unwrap();
        let tracks = field(tag, "tracks");
        assert!(matches!(tracks,Tag::Compound(map) if map.len()==4));
        let value = |key| {
            let Tag::List(frames) = field(field(tracks, key), "keyframes") else {
                panic!("missing frames")
            };
            field(&frames[0], "value")
        };
        assert_eq!(
            field(value("minecraft:visual/default_dripstone_particle"), "type"),
            &Tag::String("minecraft:flame".into())
        );
        let Tag::List(particles) = value("minecraft:visual/ambient_particles") else {
            panic!("missing particles")
        };
        assert_eq!(field(&particles[0], "probability"), &Tag::Float(0.25));
        let sounds = value("minecraft:audio/ambient_sounds");
        assert_eq!(field(field(sounds, "mood"), "offset"), &Tag::Double(1.5));
        assert_eq!(
            field(field(sounds, "additions"), "tick_chance"),
            &Tag::Double(0.125)
        );
        let music = field(value("minecraft:audio/background_music"), "default");
        assert_eq!(field(music, "min_delay"), &Tag::Int(10));
        assert!(matches!(music,Tag::Compound(map) if map.len()==3));
    }
    let mut bad = definition;
    bad["tracks"]["visual/ambient_particles"]["keyframes"][0]["value"][0]["probability"] =
        1.01.into();
    packs.write(path, &bad.to_string());
    assert!(load_pack().unwrap_err().to_string().contains("probability"));
}

fn plains_villages_at_origin(packs: &Packs) {
    packs.pack("village");
    packs.write("village/data/minecraft/worldgen/structure_set/villages.json",r#"{
        "placement":{"type":"random_spread","spacing":32,"separation":31,"salt":10387312,"spread_type":"linear"},
        "structures":[{"structure":"village_plains","weight":1}]
    }"#);
}

#[test]
fn pack_structure_sets_choose_the_start_chunk_and_guard_invalid_spreads() {
    use crate::{world_options::WorldGenConfig, worldgen_structures::structure_starts};
    let packs = Packs::new("village-grid");
    plains_villages_at_origin(&packs);
    let load_pack = || load(&packs.resources(&["vanilla", "file/village"]));
    let loaded = load_pack().unwrap();
    assert!(loaded.unsupported.is_empty());
    let config = WorldGenConfig {
        generation: loaded.generation,
        ..Default::default()
    };
    // 随机偏移的上界是 32 - 31，每格只能取 0，负数坐标按向下取整分格。
    // nextInt(32 - 31) can only return zero. Negative chunks use floor division.
    for (x, z, expected) in [(0, 0, true), (1, 0, false), (-1, 0, false), (-32, 0, true)] {
        let starts = structure_starts(&config, x, z).unwrap();
        assert_eq!(
            starts
                .get("minecraft:village_plains")
                .is_some_and(|s| s.is_valid()),
            expected,
            "{x},{z}"
        );
    }
    let key = "village/data/probe/worldgen/structure_set/extra.json";
    for (spacing, target, error) in [
        (5, "village_plains", "spacing"),
        (6, "probe:absent", "probe:absent"),
    ] {
        packs.write(
            key,
            &serde_json::json!({
                "placement":{"type":"random_spread","spacing":spacing,"separation":5,"salt":123},
                "structures":[{"structure":target,"weight":1}]
            })
            .to_string(),
        );
        assert!(load_pack().unwrap_err().to_string().contains(error));
    }
}

#[test]
fn pack_template_pools_apply_named_processors_when_placing_a_village() {
    use crate::{world_options::WorldGenConfig, worldgen_features::game_pipeline};
    use mc_bamboo_data::blocks;

    let packs = Packs::new("village-processors");
    plains_villages_at_origin(&packs);
    let pool = "village/data/minecraft/worldgen/template_pool/village/plains/town_centers.json";
    let fountain = r#"{"fallback":"empty","elements":[{"weight":1,"element":{
        "element_type":"legacy_single_pool_element","projection":"rigid",
        "location":"village/plains/town_centers/plains_fountain_01",
        "processors":"probe:paint"}}]}"#;
    packs.write(pool, fountain);
    let load_pack = || load(&packs.resources(&["vanilla", "file/village"]));
    assert!(load_pack().unwrap_err().to_string().contains("probe:paint"));
    let paint_fountain = |paint| {
        packs.write("village/data/probe/worldgen/processor_list/paint.json",
            &serde_json::json!({"processors":[{"processor_type":"rule","rules":[
                {"input_predicate":{"predicate_type":"block_match","block":"cobblestone"},
                 "location_predicate":{"predicate_type":"always_true"},"output_state":paint},
                {"input_predicate":{"predicate_type":"block_match","block":"cobblestone"},
                 "location_predicate":{"predicate_type":"always_true"},"output_state":"diamond_block"}
            ]}]}).to_string());
    };
    paint_fountain("probe:missing_block");
    assert!(
        load_pack()
            .unwrap_err()
            .to_string()
            .contains("probe:missing_block")
    );
    let generate = |paint| {
        paint_fountain(paint);
        let loaded = load_pack().unwrap();
        assert!(loaded.unsupported.is_empty());
        let config = WorldGenConfig {
            generation: loaded.generation,
            ..Default::default()
        };
        let starts = crate::worldgen_structures::structure_starts(&config, 0, 0).unwrap();
        let start = starts.get("minecraft:village_plains").unwrap();
        let mc_bamboo_worldgen::structure::pipeline::StartPieces::Jigsaw(pieces) = &start.pieces
        else {
            panic!("expected village jigsaw");
        };
        assert_eq!(
            pieces[0].element.location(),
            Some("minecraft:village/plains/town_centers/plains_fountain_01")
        );
        let bb = pieces[0].bounding_box;
        let result = game_pipeline(
            &config,
            (bb.min_x + bb.max_x) >> 5,
            (bb.min_z + bb.max_z) >> 5,
        )
        .unwrap();
        assert_eq!(result.unsupported_pieces, 0);
        assert!(
            !result.placed_blocks.is_empty(),
            "{bb:?} {:?}",
            result.references
        );
        [
            blocks::GOLD_BLOCK,
            blocks::IRON_BLOCK,
            blocks::DIAMOND_BLOCK,
        ]
        .map(|id| {
            result
                .blocks
                .iter()
                .flatten()
                .flatten()
                .filter(|&&b| u32::from(b) == id)
                .count()
        })
    };
    // 两条规则匹配同一输入，首条命中即返回。重新打开只改变首条的输出。
    // Both rules match. The first match wins and only its output changes on reopening.
    let [gold, iron, diamond] = generate("gold_block");
    assert!(gold > 0);
    assert_eq!((iron, diamond), (0, 0));
    assert_eq!(generate("iron_block"), [0, gold, 0]);
    for weight in [0, 151] {
        packs.write(
            pool,
            &fountain.replace("\"weight\":1", &format!("\"weight\":{weight}")),
        );
        assert!(load_pack().unwrap_err().to_string().contains("weight"));
    }
}

#[test]
fn structure_spawn_lists_are_owned_by_the_open_world() {
    use crate::{
        structure_spawn::override_from_chunk_tags_for_oracle, world_options::WorldGenConfig,
        worldgen_structures::structure_starts,
    };
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{registries::entity_type, spawning::MobCategory};
    let packs = Packs::new("spawn-rows");
    plains_villages_at_origin(&packs);
    let (_, mut village) = core_values("minecraft:worldgen/structure")
        .into_iter()
        .find(|(k, _)| k == "minecraft:village_plains")
        .unwrap();
    let mut load_with = |entity: &str, weight: i32| {
        village["spawn_overrides"] = serde_json::json!({
            "monster":{"bounding_box":"piece","spawns":[{"type":entity,"weight":weight,"count":{"type":"uniform","min_inclusive":2,"max_inclusive":5}}]},
            "ambient":{"bounding_box":"full","spawns":[]}
        });
        packs.write(
            "village/data/minecraft/worldgen/structure/village_plains.json",
            &village.to_string(),
        );
        load(&packs.resources(&["vanilla", "file/village"]))
    };
    let config = |loaded: Loaded| {
        assert!(loaded.unsupported.is_empty(), "{:?}", loaded.unsupported);
        WorldGenConfig {
            generation: loaded.generation,
            ..Default::default()
        }
    };
    let a = config(load_with("witch", 9).unwrap());
    let b = config(load_with("arrow", 0).unwrap());
    let starts = structure_starts(&a, 0, 0).unwrap();
    let start = starts.get("minecraft:village_plains").unwrap();
    let bb = start.as_sparse().pieces[0].bounding_box;
    let pos = BlockPos::new(bb.min_x, bb.min_y, bb.min_z);
    let starts = std::slice::from_ref(start);
    for (world, id, weight) in [
        (&a, entity_type::WITCH, 9),
        (&b, entity_type::PIG, 0),
        (&a, entity_type::WITCH, 9),
    ] {
        let lookup =
            |category| override_from_chunk_tags_for_oracle(world, starts, pos, category).unwrap();
        let row = lookup(MobCategory::Monster).unwrap();
        assert_eq!(row.len(), 1);
        let row = row[0];
        assert_eq!(
            (row.entity_type, row.weight, row.min, row.max),
            (id, weight, 2, 5)
        );
        assert!(lookup(MobCategory::Ambient).unwrap().is_empty());
        assert!(lookup(MobCategory::Creature).is_none());
    }
    assert!(
        load_with("pig", -1)
            .unwrap_err()
            .to_string()
            .contains("weight")
    );
    assert_eq!(load_with("pig", 1).unwrap().unsupported.len(), 0);
}

#[test]
fn swapped_multi_noise_lists_drive_climate_and_feature_order_per_world() {
    use crate::{
        biome_lookup::uncached_noise_biome, world_options::WorldGenConfig,
        worldgen::generate_biomes,
    };
    use mc_bamboo_core::DimId;
    use mc_bamboo_data::registries::biome;
    use mc_bamboo_worldgen::dimension::Dimension;
    let packs = Packs::new("climate");
    packs.pack("climate");
    let write = |key: &str, preset: &str| {
        packs.write(
            &format!(
                "climate/data/minecraft/worldgen/multi_noise_biome_source_parameter_list/{key}.json"
            ),
            &serde_json::json!({"preset":preset}).to_string(),
        );
    };
    let read = || load(&packs.resources(&["vanilla", "file/climate"]));
    write("overworld", "nether");
    write("nether", "minecraft:overworld");
    write("other", "minecraft:nether");
    let loaded = read().unwrap();
    assert!(loaded.unsupported.is_empty());
    let core = WorldGenConfig {
        seed: 7931,
        level_type: crate::world_options::LevelType::Normal,
        ..Default::default()
    };
    let pack = WorldGenConfig {
        generation: loaded.generation,
        ..core.clone()
    };
    let is_nether = |id: u32| {
        matches!(
            id as i32,
            biome::NETHER_WASTES
                | biome::CRIMSON_FOREST
                | biome::WARPED_FOREST
                | biome::SOUL_SAND_VALLEY
                | biome::BASALT_DELTAS
        )
    };
    let weak = Arc::downgrade(pack.generation.as_ref().unwrap());
    let tables = pack.worldgen().unwrap();
    assert_eq!(
        tables
            .preset("minecraft:other")
            .unwrap()
            .parameters()
            .entries()
            .count(),
        5
    );
    for (cfg, nether) in [(&core, false), (&pack, true), (&core, false), (&pack, true)] {
        for dim in [DimId::Overworld, DimId::Nether] {
            let config = cfg.for_dimension(dim);
            let nether = nether ^ (dim == DimId::Nether);
            let source = if nether {
                Dimension::Nether
            } else {
                Dimension::Overworld
            };
            let order = config
                .worldgen()
                .unwrap()
                .features()
                .steps_for(config.worldgen_dimension());
            assert_eq!(order, core.worldgen().unwrap().features().steps_for(source));
            for x in [-5, 0, 19] {
                assert_eq!(
                    is_nether(uncached_noise_biome(&config, x, 18, 0)),
                    nether,
                    "{dim:?} {x}"
                );
            }
            let generated = generate_biomes(&config, 0, 0).unwrap();
            assert!(
                generated
                    .biomes
                    .iter()
                    .flatten()
                    .all(|&id| is_nether(id) == nether)
            );
        }
    }
    let flat = WorldGenConfig::default();
    assert_eq!(uncached_noise_biome(&flat, 0, 18, 0), flat.flat.biome);
    assert!(is_nether(uncached_noise_biome(
        &flat.for_dimension(DimId::Nether),
        0,
        18,
        0
    )));
    drop(pack);
    assert!(weak.upgrade().is_none());
    write("nether", "other");
    assert!(read().unwrap_err().to_string().contains("unknown preset"));
}

#[test]
fn flat_generator_presets_validate_all_layers_and_stay_server_side() {
    let packs = Packs::new("flat-display");
    packs.pack("flat");
    let load_pack = || load(&packs.resources(&["vanilla", "file/flat"]));
    let write = |display: &str, top: i32| {
        packs.write("flat/data/probe/worldgen/flat_level_generator_preset/aaa.json",
        &serde_json::json!({"display":display,"settings":{"layers":[{"block":"stone","height":4064},{"block":"air","height":top}]}}).to_string())
    };
    write("stone", 0);
    let loaded = load_pack().unwrap();
    assert!(loaded.unsupported.is_empty());
    assert!(loaded.generation.is_none());
    let world = loaded.world.unwrap();
    assert_eq!(world.frames.frames(true), world_registries::CORE_CONFIRMED);
    assert_eq!(world.frames.frames(false), world_registries::CORE_FULL);
    let table = &world.tables.keyed[0];
    assert_eq!(table.keys.len(), 10);
    assert_eq!(table.keys[0], "probe:aaa");
    let KeyedData::FlatPresets(values) = &table.data else {
        panic!("expected flat presets")
    };
    assert_eq!(values.len(), 10);
    let value: Value = serde_json::from_str(&values[0]).unwrap();
    assert_eq!(value["settings"]["layers"][0]["height"], 4064);
    for (display, height, error) in [
        ("probe:nothing", 0, "display"),
        ("stone", -1, "height"),
        ("stone", 1, "height"),
    ] {
        write(display, height);
        let message = load_pack().unwrap_err().to_string();
        assert!(
            message.contains("probe:aaa") && message.contains(error),
            "{message}"
        );
    }
}

#[test]
fn flat_world_preset_uses_explicit_layers_only_for_the_flat_key() {
    use crate::world_options::{PresetSelection, WorldGenConfig};
    let packs = Packs::new("flat-select");
    packs.pack("presets");
    let (_, mut flat) = core_values("minecraft:worldgen/world_preset")
        .into_iter()
        .find(|(k, _)| k == "minecraft:flat")
        .unwrap();
    flat["dimensions"]["minecraft:overworld"]["generator"]["settings"]["layers"] =
        serde_json::json!([{"block":"stone","height":3}]);
    for file in [
        "minecraft/worldgen/world_preset/flat",
        "demo/worldgen/world_preset/sand",
    ] {
        packs.write(&format!("presets/data/{file}.json"), &flat.to_string());
    }
    let read = || load(&packs.resources(&["vanilla", "file/presets"]));
    let world = read().unwrap().world.unwrap();
    for (name, json, expected) in [
        ("flat", "{}", 3),
        ("flat", r#"{"layers":[]}"#, 0),
        ("demo:sand", r#"{"layers":[]}"#, 3),
    ] {
        let (mut config, _) = WorldGenConfig::from_properties("1", name, json, false);
        let request = PresetSelection::from_properties(name, json);
        world.dimensions.preset(&mut config, Some(&request));
        assert!(config.is_flat());
        assert_eq!(
            config
                .flat
                .layers
                .iter()
                .map(|(_, height)| height)
                .sum::<i32>(),
            expected
        );
    }
    packs.write(
        "presets/data/demo/worldgen/world_preset/sand.json",
        r#"{"dimensions":{}}"#,
    );
    assert!(
        read()
            .unwrap_err()
            .to_string()
            .contains("Missing overworld dimension")
    );
}

#[test]
fn dimension_types_renumber_common_spawn_info_and_sync_visuals() {
    use mc_bamboo_protocol::packet::play::GameMode;
    let packs = Packs::new("dimension-types");
    packs.pack("sky");
    let registry = "minecraft:dimension_type";
    let (_, mut overworld) = core_values(registry)
        .into_iter()
        .find(|(k, _)| k == "minecraft:overworld")
        .unwrap();
    packs.write(
        "sky/data/probe/dimension_type/aaa.json",
        &overworld.to_string(),
    );
    let replace = |value: &Value| {
        packs.write(
            "sky/data/minecraft/dimension_type/overworld.json",
            &value.to_string(),
        );
        load(&packs.resources(&["vanilla", "file/sky"]))
    };
    overworld["attributes"]["minecraft:visual/sky_color"] = Value::String("#ff0099".into());
    overworld["ambient_light"] = serde_json::json!(0.625);
    let loaded = replace(&overworld).unwrap();
    assert!(loaded.unsupported.is_empty(), "{:?}", loaded.unsupported);
    let world = loaded.world.unwrap();
    let data = mc_bamboo_data::WorldData {
        tags: Arc::clone(mc_bamboo_data::TagSet::built_in()),
        registries: mc_bamboo_data::world_registries::WorldRegistries::new(&world.tables)
            .unwrap()
            .map(Arc::new),
    };
    let region = crate::region::Region::new(8, 20, false);
    let info =
        || crate::dimension_change::common_spawn_info(&region, GameMode::Survival, None, None, 0);
    let before = info().dimension_type;
    {
        let _bound = data.bind();
        assert_eq!(info().dimension_type, before + 1);
    }
    assert_eq!(info().dimension_type, before);
    for confirmed in [false, true] {
        let frames = world.frames.frames(confirmed);
        assert!(frames.windows(7).any(|window| window == b"#ff0099"));
    }
    overworld["coordinate_scale"] = serde_json::json!(3.0);
    assert_eq!(replace(&overworld).unwrap().unsupported.len(), 1);
    for (key, value) in [
        ("min_y", -63),
        ("height", 383),
        ("logical_height", 385),
        ("monster_spawn_block_light_limit", 16),
    ] {
        let mut bad = overworld.clone();
        bad[key] = serde_json::json!(value);
        assert!(
            replace(&bad)
                .unwrap_err()
                .to_string()
                .contains("minecraft:overworld")
        );
    }
}

#[test]
fn placed_features_bind_new_features_and_named_providers_before_decoration() {
    use crate::{
        world_options::{LevelType, WorldGenConfig},
        worldgen_features::game_features_with_mask,
    };
    use mc_bamboo_data::blocks;
    use mc_bamboo_worldgen::feature::CENTER;

    let packs = Packs::new("feature-chain");
    packs.pack("rocks");
    let placed = "rocks/data/minecraft/worldgen/placed_feature/ore_dirt.json";
    let feature = "rocks/data/probe/worldgen/feature/marker.json";
    let provider = "rocks/data/probe/worldgen/block_state_provider/blue.json";
    let read = || load(&packs.resources(&["vanilla", "file/rocks"]));
    let write = |count: i32| {
        let placement = serde_json::json!({
            "feature":"probe:marker",
            "placement":[{"type":"count","count":count},{"type":"offset","x":3,"y":7,"z":5}]
        });
        packs.write(placed, &placement.to_string())
    };
    write(1);
    assert!(read().unwrap_err().to_string().contains("probe:marker"));
    packs.write(
        feature,
        r#"{"type":"simple_block","to_place":"probe:blue"}"#,
    );
    assert!(read().unwrap_err().to_string().contains("probe:blue"));
    packs.write(provider, r#"{"id":"diamond_block"}"#);
    for count in [1, 0] {
        write(count);
        let loaded = read().unwrap();
        assert!(loaded.unsupported.is_empty(), "{:?}", loaded.unsupported);
        let config = WorldGenConfig {
            seed: 1234,
            level_type: LevelType::Normal,
            generate_structures: false,
            generation: loaded.generation,
            ..Default::default()
        };
        let result = game_features_with_mask(
            &config,
            0,
            0,
            Some(&["minecraft:ore_dirt".to_owned()]),
            1 << 6,
        )
        .unwrap();
        // 最低段原点 (0,-64,0) 加一次偏移，count=0 时没有候选。
        // One offset from the lowest section's origin (0,-64,0). No candidates for zero count.
        let center = &result.blocks[CENTER];
        assert!(!result.unsupported);
        assert_eq!(
            center[7][3 * 16 + 5] == mc_bamboo_data::state_cell(blocks::DIAMOND_BLOCK),
            count == 1
        );
        assert_eq!(
            center
                .iter()
                .flatten()
                .filter(|&&id| u32::from(id) == blocks::DIAMOND_BLOCK)
                .count(),
            count as usize
        );
    }
    write(4097);
    assert!(read().unwrap_err().to_string().contains("minecraft:count"));
    write(1);
    packs.write(
        feature,
        r#"{"type":"ore","targets":[],"size":65,"discard_chance_on_air_exposure":0.0}"#,
    );
    assert!(read().unwrap_err().to_string().contains("ore size"));
    packs.write(
        placed,
        r#"{"feature":{"type":"no_op"},"placement":[{"type":"offset","x":-17,"y":0,"z":0}]}"#,
    );
    packs.write(feature, r#"{"type":"no_op"}"#);
    assert!(read().unwrap_err().to_string().contains("minecraft:offset"));
    let invalid_height = serde_json::json!({
        "feature":"probe:marker",
        "placement":[{"type":"height_range","height":{"type":"constant","value":{"absolute":2032}}}]
    });
    packs.write(placed, &invalid_height.to_string());
    assert!(read().unwrap_err().to_string().contains("height_range"));
    write(1);
    packs.write(feature, r#"{"type":"sequence","features":["ore_dirt"]}"#);
    let loaded = read().unwrap();
    for key in ["probe:marker", "minecraft:ore_dirt"] {
        assert!(loaded.unsupported.iter().any(|change| change.key == key));
    }
}

#[test]
fn biome_effects_reach_configuration_without_generation_fields() {
    let packs = Packs::new("biome-effects");
    packs.pack("lagoon");
    let (key, mut plains) = core_values(biomes::REGISTRY)
        .into_iter()
        .find(|(key, _)| key == "minecraft:plains")
        .unwrap();
    let file = "lagoon/data/minecraft/worldgen/biome/plains.json";
    plains["effects"]["water_color"] = "#123ABC".into();
    plains["effects"]["grass_color_modifier"] = "swamp".into();
    plains["attributes"]["minecraft:visual/sky_color"] = "#123456".into();
    let read = || load(&packs.resources(&["vanilla", "file/lagoon"]));
    packs.write(file, &plains.to_string());
    let loaded = read().unwrap();
    assert!(loaded.unsupported.is_empty());
    let world = loaded.world.unwrap();
    for confirmed in [true, false] {
        let (_, entries) = read_frames(world.frames.frames(confirmed))
            .into_iter()
            .find(|(name, _)| name == biomes::REGISTRY)
            .unwrap();
        let (name, tag) = &entries[mc_bamboo_data::registries::biome::PLAINS as usize];
        assert_eq!(name, &key);
        let tag = tag.as_ref().unwrap();
        use mc_bamboo_storage::chunk_nbt::field;
        assert!(field(tag, "features").is_none() && field(tag, "carvers").is_none());
        let effects = field(tag, "effects").unwrap();
        assert_eq!(
            field(effects, "water_color"),
            Some(&Tag::String("#123abc".into()))
        );
        assert_eq!(
            field(effects, "grass_color_modifier"),
            Some(&Tag::String("swamp".into()))
        );
        let attrs = field(tag, "attributes").unwrap();
        assert_eq!(
            field(attrs, "minecraft:visual/sky_color"),
            Some(&Tag::String("#123456".into()))
        );
        assert!(field(attrs, "minecraft:gameplay/natural_mob_spawns").is_none());
    }
    plains["temperature_modifier"] = "icy".into();
    packs.write(file, &plains.to_string());
    assert!(
        read()
            .unwrap_err()
            .to_string()
            .contains("temperature_modifier")
    );
}

#[test]
fn core_biome_server_settings_match_every_exported_table() {
    use mc_bamboo_data::{
        registries::biome,
        spawning::{self, MobCategory},
    };
    use mc_bamboo_worldgen::biome_temperature::BiomeClimate;
    let root: Value = serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).unwrap();
    let all = core_values(biomes::REGISTRY);
    assert_eq!(all.len(), biome::NAMES.len());
    for (name, value) in all {
        let id = biome::by_name(&name).unwrap();
        let (settings, _) = biomes::decode(&value).unwrap();
        let definition = settings.unwrap();
        assert_eq!(definition.climate, BiomeClimate::of(id), "{name}");
        assert_eq!(definition.features, root["biome_features"][&name], "{name}");
        assert_eq!(definition.carvers, root["biome_carvers"][&name], "{name}");
        let settings = definition.gameplay;
        let core = spawning::for_biome_id(id);
        assert_eq!(
            settings.creature_spawn_probability.to_bits(),
            core.creature_spawn_probability.to_bits(),
            "{name}"
        );
        assert_eq!(
            settings.snow_golem_melts.unwrap_or(false),
            spawning::SNOW_GOLEM_MELTS[id as usize],
            "{name}"
        );
        assert_eq!(
            settings.can_patrol.unwrap_or(true),
            id != biome::MUSHROOM_FIELDS,
            "{name}"
        );
        assert_eq!(
            settings.increased_fire_burnout.unwrap_or(false),
            mc_bamboo_blocks::level::core_fire_burnout(id),
            "{name}"
        );
        assert_eq!(settings.costs.len(), core.costs.len(), "{name}");
        for cost in &settings.costs {
            let expected = core.spawn_cost(cost.entity_type).unwrap();
            assert_eq!(
                (cost.charge, cost.energy_budget),
                (expected.charge, expected.energy_budget),
                "{name}"
            );
        }
        for category in MobCategory::ALL {
            let actual = &settings.spawns[category.index()];
            let expected = core.mobs_to_spawn(category);
            assert_eq!(actual.len(), expected.len(), "{name} {category:?}");
            for (a, b) in actual.iter().zip(expected) {
                assert_eq!(
                    (a.entity_type, a.weight, a.min, a.max),
                    (b.entity_type, b.weight, b.min, b.max),
                    "{name} {category:?}"
                );
            }
        }
    }
}

#[test]
fn inserted_biome_ids_match_configuration_terrain_tags_and_spawn_tables() {
    use crate::{
        world_options::{LevelType, WorldGenConfig},
        worldgen::generate_biomes,
    };
    use mc_bamboo_blocks::{Level, Precipitation};
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{
        registries::{biome, entity_type},
        spawning::MobCategory,
    };
    let packs = Packs::new("insert-biome");
    packs.pack("frost");
    let (_, mut frost) = core_values(biomes::REGISTRY)
        .into_iter()
        .find(|(k, _)| k == "minecraft:plains")
        .unwrap();
    frost["temperature"] = serde_json::json!(-1.0);
    frost["attributes"]["minecraft:gameplay/increased_fire_burnout"] = true.into();
    frost["attributes"]["minecraft:gameplay/snow_golem_melts"] = true.into();
    frost["attributes"]["minecraft:gameplay/natural_mob_spawns"] = serde_json::json!({
        "spawns_by_category":{"creature":[{"type":"minecraft:fox","count":2,"weight":11}]},
        "spawn_costs":{"minecraft:fox":{"energy_budget":0.125,"charge":2.0}}
    });
    packs.write(
        "frost/data/probe/worldgen/biome/aaa.json",
        &frost.to_string(),
    );
    packs.write(
        "frost/data/probe/tags/worldgen/biome/pair.json",
        r#"{"values":["minecraft:plains","probe:aaa"]}"#,
    );
    let loaded = load(&packs.resources(&["vanilla", "file/frost"])).unwrap();
    assert!(loaded.unsupported.is_empty(), "{:?}", loaded.unsupported);
    let world = loaded.world.unwrap();
    let core = WorldGenConfig {
        seed: 1234,
        level_type: LevelType::Normal,
        ..Default::default()
    };
    let config = WorldGenConfig {
        generation: loaded.generation,
        ..core.clone()
    };
    let table = config.biomes().unwrap();
    assert_eq!(table.name(0), Some("probe:aaa"));
    assert_eq!(table.tag("probe:pair").unwrap(), [biome::PLAINS + 1, 0]);
    assert!(
        table
            .tag("minecraft:is_overworld")
            .unwrap()
            .contains(&(biome::PLAINS + 1))
    );
    for confirmed in [true, false] {
        let (_, entries) = read_frames(world.frames.frames(confirmed))
            .into_iter()
            .find(|(name, _)| name == biomes::REGISTRY)
            .unwrap();
        assert_eq!(entries.len(), table.count() as usize);
        for (id, (key, _)) in entries.iter().enumerate() {
            assert_eq!(table.id(key), Some(id as u32));
        }
        assert!(entries[0].1.is_some());
    }
    let original = generate_biomes(&core, 0, 0).unwrap();
    let changed = generate_biomes(&config, 0, 0).unwrap();
    for (old, new) in original
        .biomes
        .iter()
        .flatten()
        .zip(changed.biomes.iter().flatten())
    {
        assert_eq!(old + 1, *new);
    }
    let mut region = crate::region::Region::new(2, 20, false);
    region.global.world_gen = WorldGenConfig {
        generation: config.generation,
        ..Default::default()
    };
    region.global.world_gen.flat.biome = 0;
    region.chunks = crate::biome_lookup::generated_biome_store(
        &region.global.world_gen,
        &[mc_bamboo_core::ChunkPos::new(0, 0)],
    )
    .unwrap();
    let pos = BlockPos::new(8, 64, 8);
    let (mut level, ticks) = region.block_level();
    assert_eq!(level.biome_id(pos), 0);
    assert_eq!(
        level.precipitation_facts(pos).precipitation,
        Precipitation::Snow
    );
    assert!(level.snow_golem_melts(pos));
    let list = level.natural_spawn_table(pos, MobCategory::Creature);
    assert_eq!(list.len(), 1);
    assert_eq!(
        (
            list[0].entity_type,
            list[0].weight,
            list[0].min,
            list[0].max
        ),
        (entity_type::FOX, 11, 2, 2)
    );
    let cost = level.natural_spawn_cost(pos, entity_type::FOX).unwrap();
    assert_eq!((cost.charge, cost.energy_budget), (2.0, 0.125));
    let world = mc_bamboo_blocks::World::new(&mut level, ticks);
    assert!(world.increased_fire_burnout(pos));
}

#[test]
fn a_coat_can_select_a_biome_introduced_in_the_same_pack() {
    let packs = Packs::new("frog-biome");
    packs.pack("pond");
    packs.write("pond/data/probe/frog_variant/water.json",r#"{"asset_id":"probe:frog","spawn_conditions":[{"priority":7,"condition":{"type":"minecraft:biome","biomes":"probe:aaa"}}]}"#);
    let (_, plains) = core_values(biomes::REGISTRY)
        .into_iter()
        .find(|(k, _)| k == "minecraft:plains")
        .unwrap();
    packs.write(
        "pond/data/probe/worldgen/biome/aaa.json",
        &plains.to_string(),
    );
    let loaded = load(&packs.resources(&["vanilla", "file/pond"])).unwrap();
    let world = loaded.world.unwrap();
    let data = mc_bamboo_data::WorldData {
        tags: Arc::clone(mc_bamboo_data::TagSet::built_in()),
        registries: mc_bamboo_data::world_registries::WorldRegistries::new(&world.tables)
            .unwrap()
            .map(Arc::new),
    };
    let _bound = data.bind();
    let frogs = world.tables.variant("minecraft:frog_variant").unwrap();
    let pick = |id| {
        frogs
            .select(&InBiome(id), |_| 0)
            .and_then(|id| frogs.key(id))
    };
    assert_eq!(pick(0), Some("probe:water"));
    assert_ne!(pick(1), Some("probe:water"));
}

#[test]
fn natural_spawn_tracks_replace_categories_and_costs_at_the_frame_tick() {
    use mc_bamboo_blocks::Level;
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{registries::entity_type, spawning::MobCategory};

    let packs = Packs::new("spawn-tracks");
    packs.pack("days");
    packs.write(
        "days/data/minecraft/timeline/day.json",
        r#"{"clock":"minecraft:overworld","period_ticks":20,
            "tracks":{"gameplay/natural_mob_spawns":{"keyframes":[
                {"ticks":0,"value":{"spawns_by_category":{"creature":[
                    {"type":"minecraft:fox","weight":3,"count":2}
                ]},"spawn_costs":{"minecraft:fox":{"charge":2.5,"energy_budget":5.0}}}},
                {"ticks":10,"value":{"spawns_by_category":{},"spawn_costs":{}}}
            ]}}}"#,
    );
    let moon = "days/data/minecraft/timeline/moon.json";
    let overlay = r#"{"clock":"minecraft:overworld","period_ticks":20,
        "tracks":{"gameplay/natural_mob_spawns":{"modifier":"overlay","keyframes":[
            {"ticks":0,"value":{"spawns_by_category":{},"spawn_costs":{}}},
            {"ticks":5,"value":{"spawns_by_category":{"creature":[]},"spawn_costs":{
                "minecraft:fox":{"charge":1.0,"energy_budget":9.0}
            }}}
        ]}}}"#;
    packs.write(moon, overlay);
    let data = crate::datapack::PackState::open(Some(packs.0.clone()), &Default::default(), 2)
        .unwrap()
        .data;
    let _bound = data.bind();
    let mut region = crate::region::Region::new(2, 20, false);
    region.global.data = data.clone();
    let pos = BlockPos::new(8, 64, 8);
    for (tick, fox, charge) in [
        (0, true, 2.5),
        (4, true, 2.5),
        (5, false, 1.0),
        (9, false, 1.0),
        (10, false, 1.0),
        (20, true, 2.5),
    ] {
        region.global.clock.total_ticks = tick;
        let (level, _) = region.block_level();
        assert!(
            level
                .natural_spawn_table(pos, MobCategory::Monster)
                .is_empty()
        );
        let rows = level.natural_spawn_table(pos, MobCategory::Creature);
        assert_eq!(rows.len(), usize::from(fox), "tick {tick}");
        if fox {
            assert_eq!(rows[0].entity_type, entity_type::FOX);
            assert_eq!((rows[0].weight, rows[0].min, rows[0].max), (3, 2, 2));
        }
        assert_eq!(
            level
                .natural_spawn_cost(pos, entity_type::FOX)
                .unwrap()
                .charge,
            charge,
            "tick {tick}"
        );
    }
    packs.write(moon, &overlay.replace("overlay", "append"));
    assert!(load(&packs.resources(&["vanilla", "file/days"])).is_err());
}
