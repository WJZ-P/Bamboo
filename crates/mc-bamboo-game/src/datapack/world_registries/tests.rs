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
        let (frame, dialogs) = frame_of("minecraft:dialog", dialog, full);
        assert_eq!(frame, core_frame("minecraft:dialog", full));
        assert_eq!(dialogs.len(), 3);
    }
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
fn unsupported_tables_keep_core_definitions() {
    let packs = Packs::new("unsupported");
    packs.pack("mixed");
    packs.write(
        "mixed/data/probe/wolf_variant/blue.json",
        r#"{"assets":{"angry":"a","tame":"b","wild":"c"},"spawn_conditions":[]}"#,
    );
    packs.write("mixed/data/probe/dimension/moon.json", "{}");
    let loaded = load(&packs.resources(&["vanilla", "file/mixed"])).unwrap();
    assert!(loaded.world.is_none());
    let change = |registry: &'static str, key: &str| Change {
        registry,
        key: key.to_owned(),
        kind: ChangeKind::Added,
        pack: "file/mixed".to_owned(),
    };
    assert_eq!(
        loaded.unsupported,
        [
            change("minecraft:wolf_variant", "probe:blue"),
            change("minecraft:dimension", "probe:moon"),
        ]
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
    use crate::gametest::registry::{decode_environment, decode_instance};
    for full in [false, true] {
        for (registry, decode) in [
            (
                "minecraft:test_environment",
                (|value: &Value| decode_environment(value).map(|(_, tag)| tag))
                    as fn(&Value) -> Result<Tag, String>,
            ),
            ("minecraft:test_instance", |value: &Value| {
                decode_instance(value).map(|(_, tag)| tag)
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
    let dialogs = world.tables.dialogs.as_ref().unwrap();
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

    let frames = world.frames.frames(true);
    let mut rest = frames;
    let mut found = None;
    while !rest.is_empty() {
        let mut reader = mc_bamboo_protocol::codec::Reader::new(rest);
        let length = reader.varint().unwrap() as usize;
        let header = rest.len() - reader.rest().len();
        let mut body =
            mc_bamboo_protocol::components::cursor::Cursor::new(&rest[header..header + length]);
        body.varint().unwrap();
        let name = body.identifier().unwrap();
        let mut entries = Vec::new();
        for _ in 0..body.varint().unwrap() {
            let key = body.identifier().unwrap();
            let content = body.bool().unwrap().then(|| body.nbt_tag().unwrap());
            entries.push((key, content));
        }
        if name == "minecraft:dialog" {
            found = Some(entries);
        }
        rest = &rest[header + length..];
    }
    let entries = found.unwrap();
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
