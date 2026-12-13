//! 把提取到的数据写成 Rust 源文件。

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{Debug, Write},
    fs,
    path::Path,
};

use crate::extract::{
    BedRuleFact, BiomeClimateFact, Block, BlockField, BlockPredicate, CompostLayers,
    DamageConditionJson, DimensionFact, ExtractedIngredient, ExtractedPotionIngredient,
    ExtractedRecipe, ExtractedRecipeKind, ExtractedShape, ExtractedStack, FieldValue, GameRuleFact,
    HeightmapType, Item, LevelValueJson, LootConditionJson, PacketReport, PostAttackEffectJson,
    Property, PropertyKind, SlotRangeFact, StateProvider, TagGroup, TypedLevelJson,
    ValueEffectJson, VersionData,
};

const HEADER: &str = "// 这个文件由 mc-bamboo-vanilla 生成，不要手动修改。\n\n";
const ATTRIBUTE_REGISTRY: &str = "minecraft:attribute";
const BIOME_REGISTRY: &str = "minecraft:worldgen/biome";
const BLOCK_ENTITY_TYPE_REGISTRY: &str = "minecraft:block_entity_type";
const CHAT_TYPE_REGISTRY: &str = "minecraft:chat_type";
const COMMAND_ARGUMENT_TYPE_REGISTRY: &str = "minecraft:command_argument_type";
const CONSUME_EFFECT_TYPE_REGISTRY: &str = "minecraft:consume_effect_type";
const DATA_COMPONENT_TYPE_REGISTRY: &str = "minecraft:data_component_type";
const DIMENSION_TYPE_REGISTRY: &str = "minecraft:dimension_type";
const ENTITY_TYPE_REGISTRY: &str = "minecraft:entity_type";
const POTION_REGISTRY: &str = "minecraft:potion";
const MOB_EFFECT_REGISTRY: &str = "minecraft:mob_effect";
const BANNER_PATTERN_REGISTRY: &str = "minecraft:banner_pattern";
const BLOCK_REGISTRY: &str = "minecraft:block";
const FLUID_REGISTRY: &str = "minecraft:fluid";
const GAME_EVENT_REGISTRY: &str = "minecraft:game_event";
const ITEM_REGISTRY: &str = "minecraft:item";
const JUKEBOX_SONG_REGISTRY: &str = "minecraft:jukebox_song";
const MENU_REGISTRY: &str = "minecraft:menu";
const WORLD_CLOCK_REGISTRY: &str = "minecraft:world_clock";
const PARTICLE_TYPE_REGISTRY: &str = "minecraft:particle_type";

pub fn write_all(data: &VersionData, output_dir: &Path) -> Result<(), String> {
    // 这几个文件带校验。先生成好，校验失败时不留下写了一半的目录。
    let blocks = blocks_file(data)?;
    let poi = poi_types_file(data)?;
    let items = items_file(data)?;
    let states = states_file(data)?;
    let shapes = shapes_file(data)?;
    let light = light_file(data)?;
    let tags = tags_file(data)?;
    let transformers = block_transformers_file(data)?;
    let item_damage = item_damage_file(data)?;
    let damage_enchantments = damage_enchantments_file(data)?;
    let post_attack = post_attack_file(data)?;
    let recipes = recipes_file(data)?;
    let heightmaps = heightmaps_file(data)?;
    let slot_ranges = slot_ranges_file(&data.slot_ranges);
    let sounds = sounds_file(data)?;
    let advancements = advancement_data(data)?;
    let loot = loot_file(data)?;
    let gamerules = gamerules_file(&data.game_rules)?;

    write_file(output_dir, "mod.rs", &module_file())?;
    write_file(output_dir, "biomes.rs", &biomes_file(&data.biomes))?;
    write_file(output_dir, "mob_spawns.rs", &mob_spawns_file(data)?)?;
    write_file(output_dir, "version.rs", &version_file(data))?;
    write_file(output_dir, "packets.rs", &packets_file(&data.packets))?;
    write_file(output_dir, "blocks.rs", &blocks)?;
    write_file(output_dir, "poi.rs", &poi)?;
    write_file(
        output_dir,
        "command_argument_types.rs",
        &command_argument_types_file(data),
    )?;
    write_file(output_dir, "block_classes.rs", &block_classes_file(data))?;
    write_file(output_dir, "block_maps.rs", &block_maps_file(data))?;
    write_file(output_dir, "block_transformers.rs", &transformers)?;
    write_file(output_dir, "item_damage.rs", &item_damage)?;
    write_file(output_dir, "damage_enchantments.rs", &damage_enchantments)?;
    write_file(output_dir, "post_attack.rs", &post_attack)?;
    write_file(output_dir, "items.rs", &items)?;
    write_file(output_dir, "jukebox_songs.rs", &jukebox_songs_file(data))?;
    write_file(output_dir, "instruments.rs", &instruments_file(data))?;
    write_file(output_dir, "potions.rs", &potions_file(data))?;
    write_file(output_dir, "recipes.rs", &recipes)?;
    write_file(output_dir, "light.rs", &light)?;
    write_file(output_dir, "states.rs", &states)?;
    write_file(output_dir, "shapes.rs", &shapes)?;
    write_file(output_dir, "registries.rs", &registries_file(data))?;
    write_file(output_dir, "entity_types.rs", &entity_types_file(data))?;
    write_file(output_dir, "environment.rs", &environment_file(data)?)?;
    write_file(output_dir, "dimensions.rs", &dimensions_file(data)?)?;
    write_file(
        output_dir,
        "component_registries.rs",
        &component_registries_file(data)?,
    )?;
    write_file(
        output_dir,
        "component_enums.rs",
        &component_enums_file(data)?,
    )?;
    write_file(
        output_dir,
        "item_components.rs",
        &item_components_file(data)?,
    )?;
    write_file(
        output_dir,
        "crafting_remainders.rs",
        &crafting_remainders_file(data)?,
    )?;
    write_file(output_dir, "heightmaps.rs", &heightmaps)?;
    write_file(output_dir, "slot_ranges.rs", &slot_ranges)?;
    write_file(output_dir, "sounds.rs", &sounds)?;
    write_pack_files(data, output_dir)?;
    let path = output_dir.join("advancements.json");
    fs::write(&path, advancements)
        .map_err(|error| format!("无法写入 {}：{error}", path.display()))?;
    let path = output_dir.join("json_rpc_schema.json");
    fs::write(&path, &data.json_rpc_schema)
        .map_err(|error| format!("无法写入 {}：{error}", path.display()))?;
    write_file(output_dir, "loot.rs", &loot)?;
    write_file(output_dir, "villager.rs", &villager_file(data)?)?;
    write_file(
        output_dir,
        "structure_map_tags.rs",
        &structure_map_tags_file(data)?,
    )?;
    if !data.game_rules.is_empty() {
        write_file(output_dir, "gamerules.rs", &gamerules)?;
    }
    write_file(output_dir, "tags.rs", &tags)?;
    if !data.tag_sources.is_empty() {
        write_file(output_dir, "tag_sources.rs", &tag_sources_file(data)?)?;
    }
    write_file(
        output_dir,
        "saved_world.rs",
        &saved_world_file(&data.saved_world.world_gen_settings),
    )?;
    write_worldgen(data, output_dir)
}

/// 官方 codec 编出的 `world_gen_settings.dat` 默认值，写成 SNBT 常量。
fn saved_world_file(snbt: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "//! 官方 `WorldGenSettings.CODEC` 编出的超平坦默认值。主世界生成器是"
    );
    let _ = writeln!(
        out,
        "//! `minecraft:flat`，地层与 Bamboo 的超平坦模板一致，官方服务端打开"
    );
    let _ = writeln!(out, "//! 这个世界时新生成的区块和 Bamboo 一致。");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// `world_gen_settings.dat` 的 `data` 复合标签（SNBT）。"
    );
    let _ = writeln!(out, "pub const WORLD_GEN_SETTINGS: &str = r#\"{snbt}\"#;");
    out
}

/// 世界生成的数据写成一个 JSON 文件，再加一个只有 `include_str!` 的 Rust 文件。
///
/// 这几个注册表是递归的树（密度函数里套密度函数、样条里套样条），生成等价的 Rust 结构
/// 会是一大堆嵌套字面量，升级版本时也看不出差异；JSON 是官方 codec 的原始形态，
/// `mc-bamboo-worldgen` 用同一套 codec 的语义解析，所以这里原样存。
///
/// 官方 codec 用 Gson 的 `JsonPrimitive(double)` 保留 IEEE 754 的 double，Gson 的
/// `JsonWriter.value(double)` 写文本时调 `Double.toString`，也就是保证能往返的最短十进制表示，
/// 中间没有经过 float。这里先把 `extracted.json` 解析成 `serde_json::Value`，再写回文本；
/// 读报告和读回写出的文本这两次解析都必须按 IEEE 754 正确舍入（工作区统一开了
/// `float_roundtrip`）。默认的快路径用 `significand as f64 * 10^exp`，少数 17 位有效数字的
/// 串会差一个最低位；下面的单元测试把官方运行时的位模式钉死，防止读报告那一步悄悄出错。
fn write_worldgen(data: &VersionData, output_dir: &Path) -> Result<(), String> {
    // 世界生成用字典序固定输出，和进度定义保留的数据包键序各自独立。
    // Sort world generation data independently of the pack's advancement member order.
    let mut canonical = data.worldgen.clone();
    canonical.sort_all_objects();
    let json = serde_json::to_string_pretty(&canonical)
        .map_err(|error| format!("无法写出世界生成数据：{error}"))?;
    check_worldgen_floats(&canonical, &json)?;
    let path = output_dir.join("worldgen.json");
    fs::write(&path, format!("{json}\n"))
        .map_err(|error| format!("无法写入 {}：{error}", path.display()))?;

    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// 官方数据包里世界生成的几个注册表：`worldgen/noise`、`worldgen/density_function`、"
    );
    let _ = writeln!(
        out,
        "/// `worldgen/noise_settings`、两个多噪声群系预设和末地的五个群系。"
    );
    let _ = writeln!(out, "///");
    let _ = writeln!(
        out,
        "/// 前三个是官方 codec 编出来的 JSON，预设是量化好的定点数。解析在 `mc-bamboo-worldgen`。"
    );
    let _ = writeln!(
        out,
        "pub const WORLDGEN: &str = include_str!(\"worldgen.json\");"
    );
    write_file(output_dir, "worldgen.rs", &out)
}

/// 写文件前把排版后的文本再读一遍，确保 `to_string_pretty` + 解析这一步不丢 double 的最低位。
///
/// 整数、字符串和容器按常规等价性比较，浮点额外比 `to_bits()`。格式化或解析器一旦换了会
/// 截断十进制的实现，这里直接报错，而不是悄悄写出一份和内存里的值逐位不一致的数据。
/// 读 `extracted.json` 那一步的精度由下面的官方位模式单元测试守着。
fn check_worldgen_floats(original: &serde_json::Value, json: &str) -> Result<(), String> {
    let reread: serde_json::Value = serde_json::from_str(json)
        .map_err(|error| format!("世界生成数据写出的 JSON 读不回来：{error}"))?;
    let mut count = 0usize;
    compare_round_trip(original, &reread, "worldgen", &mut count)?;
    if count == 0 {
        return Err("世界生成数据里一个浮点都没有".to_owned());
    }
    Ok(())
}

fn compare_round_trip(
    left: &serde_json::Value,
    right: &serde_json::Value,
    path: &str,
    count: &mut usize,
) -> Result<(), String> {
    use serde_json::Value;

    match (left, right) {
        (Value::Number(number), Value::Number(other)) => {
            let (a, b) = (number.as_f64(), other.as_f64());
            if let (Some(a), Some(b)) = (a, b) {
                *count += 1;
                if a.to_bits() != b.to_bits() {
                    return Err(format!(
                        "{path} 的 double 往返丢了精度：{a:?} ({:#x}) -> {b:?} ({:#x})",
                        a.to_bits(),
                        b.to_bits()
                    ));
                }
            } else if number != other {
                return Err(format!("{path} 的整数往返变了：{number} -> {other}"));
            }
        }
        (Value::Array(left), Value::Array(right)) => {
            if left.len() != right.len() {
                return Err(format!("{path} 的数组往返长度变了"));
            }
            for (index, (a, b)) in left.iter().zip(right).enumerate() {
                compare_round_trip(a, b, &format!("{path}[{index}]"), count)?;
            }
        }
        (Value::Object(left), Value::Object(right)) => {
            if left.len() != right.len() {
                return Err(format!("{path} 的对象往返键数变了"));
            }
            for (name, a) in left {
                let b = right
                    .get(name)
                    .ok_or_else(|| format!("{path}.{name} 往返时不见了"))?;
                compare_round_trip(a, b, &format!("{path}.{name}"), count)?;
            }
        }
        _ if left == right => {}
        _ => return Err(format!("{path} 往返时值变了：{left} -> {right}")),
    }
    Ok(())
}

/// 组件里按 ID 查表的枚举：连续的常量个数，稀疏的整张 ID 表。
///
/// 官方 `ByIdMap.continuous` 要求 ID 刚好是 0 到个数减一的排列，所以连续的枚举只要个数。
/// 越界时怎么折回（`ZERO`、`CLAMP`、`WRAP`）是代码，留在 `mc-bamboo-protocol` 里。
fn component_enums_file(data: &VersionData) -> Result<String, String> {
    /// 官方加了新枚举或者改了名字时要在这里跟着改，顺序就是生成文件里的顺序。
    const COUNTS: &[&str] = &[
        "attribute_display_type",
        "attribute_operation",
        "axolotl_variant",
        "dye_color",
        "equipment_slot",
        "equipment_slot_group",
        "firework_shape",
        "fox_variant",
        "horse_variant",
        "item_use_animation",
        "llama_variant",
        "map_post_processing",
        "mooshroom_variant",
        "parrot_variant",
        "rarity",
        "salmon_size",
        "swing_animation_type",
    ];
    const SPARSE: &[&str] = &["rabbit_variant", "tropical_fish_pattern"];

    let enums = &data.component_enums;
    check_enum_names("counts", COUNTS, enums.counts.keys())?;
    check_enum_names("sparse", SPARSE, enums.sparse.keys())?;
    // `map_post_processing` 是瞬态组件，官方没有存到存档里的 `Codec`，也就没有序列化名字。
    let mut named: Vec<&str> = COUNTS
        .iter()
        .copied()
        .filter(|name| *name != "map_post_processing")
        .chain(SPARSE.iter().copied())
        .collect();
    named.sort_unstable();
    check_enum_names("names", &named, enums.names.keys())?;

    let mut out = String::new();
    let _ = writeln!(out, "/// 连续枚举的常量个数，ID 就是 0 到这个数减一。");
    let _ = writeln!(out, "pub mod counts {{");
    for name in COUNTS {
        let count = enums.counts[*name];
        if count == 0 {
            return Err(format!("枚举 {name} 一个常量都没有"));
        }
        let _ = writeln!(out, "    pub const {}: i32 = {count};", upper(name));
    }
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "/// 稀疏枚举的 ID，按官方的声明顺序。官方的默认值都是第一个声明的常量。"
    );
    let _ = writeln!(out, "pub mod sparse {{");
    for name in SPARSE {
        let ids = &enums.sparse[*name];
        if ids.is_empty() {
            return Err(format!("枚举 {name} 一个常量都没有"));
        }
        let _ = writeln!(out, "    pub const {}: &[i32] = &{ids:?};", upper(name));
    }
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "/// 枚举的序列化名字，下标就是网络上的 ID。存档编解码器按名字读写。"
    );
    let _ = writeln!(out, "pub mod names {{");
    for name in &named {
        let names = &enums.names[*name];
        let expected = match COUNTS.iter().find(|count| *count == name) {
            Some(_) => enums.counts[*name] as usize,
            None => enums.sparse[*name].len(),
        };
        if names.len() != expected || names.iter().any(String::is_empty) {
            return Err(format!(
                "枚举 {name} 有 {} 个名字，应该有 {expected} 个",
                names.len()
            ));
        }
        let _ = writeln!(out, "    pub const {}: &[&str] = &{names:?};", upper(name));
    }
    let _ = writeln!(out, "}}");
    Ok(out)
}

/// 生成文件里的名字和官方导出的名字必须一一对应，官方加了新枚举时要报错。
fn check_enum_names<'a>(
    kind: &str,
    expected: &[&str],
    found: impl Iterator<Item = &'a String>,
) -> Result<(), String> {
    let found: BTreeSet<&str> = found.map(String::as_str).collect();
    let expected: BTreeSet<&str> = expected.iter().copied().collect();
    if found != expected {
        return Err(format!(
            "{kind} 里的枚举和生成器对不上：官方 {found:?}，生成器 {expected:?}"
        ));
    }
    Ok(())
}

fn upper(name: &str) -> String {
    name.to_uppercase()
}

/// 每个物品的默认组件，按官方 `DataComponentPatch.STREAM_CODEC` 编出来的字节。
///
/// 全部字节拼成一个 `&[u8]`，`RANGES` 给出每个物品在里面的位置，下标是物品的注册表 ID。
/// 分成一千多个字节串字面量会让生成文件大一倍，编译也慢。
fn item_components_file(data: &VersionData) -> Result<String, String> {
    if data.item_components.len() != data.items.len() {
        return Err(format!(
            "导出了 {} 个物品的默认组件，物品有 {} 个",
            data.item_components.len(),
            data.items.len()
        ));
    }

    let mut blob: Vec<u8> = Vec::new();
    let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(data.item_components.len());
    for (index, hex) in data.item_components.iter().enumerate() {
        let bytes = decode_hex(hex)
            .ok_or_else(|| format!("{} 的默认组件不是十六进制", data.items[index].name))?;
        let start = blob.len();
        blob.extend_from_slice(&bytes);
        ranges.push((start, blob.len()));
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// 全部物品的默认组件拼在一起，每个物品的位置见 [`RANGES`]。"
    );
    let _ = writeln!(out, "pub const DEFAULTS: &[u8] = b\"{}\";\n", escape(&blob));
    let _ = writeln!(
        out,
        "/// 每个物品的默认组件在 [`DEFAULTS`] 里的起止位置，下标是物品的注册表 ID。"
    );
    let _ = writeln!(out, "pub const RANGES: &[(u32, u32)] = &[");
    for (start, end) in ranges {
        let _ = writeln!(out, "    ({start}, {end}),");
    }
    let _ = writeln!(out, "];");
    Ok(out)
}

/// `Item.getCraftingRemainder()`。只有声明了余料的物品在表里，按物品 ID 二分查找。
///
/// 补丁字节是官方 `DataComponentPatch.STREAM_CODEC`。空补丁不占字节。
fn crafting_remainders_file(data: &VersionData) -> Result<String, String> {
    if data.crafting_remainders.len() != data.items.len() {
        return Err(format!(
            "导出了 {} 个合成余料，物品有 {} 个",
            data.crafting_remainders.len(),
            data.items.len()
        ));
    }
    let mut blob = Vec::new();
    let mut entries = Vec::new();
    for (source, remainder) in data.crafting_remainders.iter().enumerate() {
        let Some((item, count, hex)) = remainder else {
            continue;
        };
        let bytes = if hex.is_empty() || hex == "0000" {
            Vec::new()
        } else {
            decode_hex(hex)
                .ok_or_else(|| format!("{} 的合成余料组件不是十六进制", data.items[source].name))?
        };
        let start = blob.len();
        blob.extend_from_slice(&bytes);
        entries.push((source as i32, *item, *count, start, blob.len()));
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// 合成余料的组件补丁拼在一起，位置见 [`ENTRIES`] 的最后两列。"
    );
    let _ = writeln!(out, "pub static PATCHES: &[u8] = b\"{}\";\n", escape(&blob));
    let _ = writeln!(
        out,
        "/// `(物品 ID, 余料物品, 数量, 补丁起点, 补丁终点)`，按物品 ID 排好。"
    );
    let _ = writeln!(out, "pub static ENTRIES: &[(i32, i32, i32, u32, u32)] = &[");
    for (source, item, count, start, end) in entries {
        let _ = writeln!(out, "    ({source}, {item}, {count}, {start}, {end}),");
    }
    let _ = writeln!(out, "];\n");
    let _ = writeln!(
        out,
        "/// 这个物品的 `getCraftingRemainder`。没有余料时是 `None`。"
    );
    let _ = writeln!(
        out,
        "pub fn of(item: i32) -> Option<(i32, i32, &'static [u8])> {{"
    );
    let _ = writeln!(
        out,
        "    let index = ENTRIES.binary_search_by_key(&item, |entry| entry.0).ok()?;"
    );
    let _ = writeln!(out, "    let entry = ENTRIES[index];");
    let _ = writeln!(
        out,
        "    Some((entry.1, entry.2, &PATCHES[entry.3 as usize..entry.4 as usize]))"
    );
    let _ = writeln!(out, "}}");
    Ok(out)
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len() / 2)
        .map(|index| u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok())
        .collect()
}

/// 把字节写成 Rust 的字节串字面量，能直接认出来的 ASCII 保持原样。
fn escape(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7e => out.push(byte as char),
            _ => {
                let _ = write!(out, "\\x{byte:02x}");
            }
        }
    }
    out
}

/// 物品组件解码要用到的注册表大小，外加几个要按 ID 分派的小注册表的常量。
///
/// 组件的 `StreamCodec` 把 `Holder` 和注册表条目写成数字 ID，解码时只需要知道条目个数
/// 就能判断 ID 合不合法，所以这里只导出大小，不导出上千个用不到的名字。
fn component_registries_file(data: &VersionData) -> Result<String, String> {
    /// 要导出大小的注册表，`(模块里的常量名, 注册表名)`。
    const SIZES: &[(&str, &str)] = &[
        ("ATTRIBUTE", "minecraft:attribute"),
        ("BANNER_PATTERN", "minecraft:banner_pattern"),
        ("BLOCK", BLOCK_REGISTRY),
        ("BLOCK_ENTITY_TYPE", BLOCK_ENTITY_TYPE_REGISTRY),
        ("BLOCK_TRANSFORMER", "minecraft:block_transformer"),
        ("CAT_SOUND_VARIANT", "minecraft:cat_sound_variant"),
        ("CAT_VARIANT", "minecraft:cat_variant"),
        ("CHICKEN_SOUND_VARIANT", "minecraft:chicken_sound_variant"),
        ("CHICKEN_VARIANT", "minecraft:chicken_variant"),
        ("CONSUME_EFFECT_TYPE", CONSUME_EFFECT_TYPE_REGISTRY),
        ("COW_SOUND_VARIANT", "minecraft:cow_sound_variant"),
        ("COW_VARIANT", "minecraft:cow_variant"),
        ("DAMAGE_TYPE", "minecraft:damage_type"),
        (
            "DATA_COMPONENT_PREDICATE_TYPE",
            "minecraft:data_component_predicate_type",
        ),
        ("DATA_COMPONENT_TYPE", DATA_COMPONENT_TYPE_REGISTRY),
        ("DECORATED_POT_PATTERN", "minecraft:decorated_pot_pattern"),
        ("ENCHANTMENT", "minecraft:enchantment"),
        ("ENTITY_TYPE", ENTITY_TYPE_REGISTRY),
        ("FROG_VARIANT", "minecraft:frog_variant"),
        ("INSTRUMENT", "minecraft:instrument"),
        ("ITEM", ITEM_REGISTRY),
        ("JUKEBOX_SONG", "minecraft:jukebox_song"),
        ("MAP_DECORATION_TYPE", "minecraft:map_decoration_type"),
        ("MOB_EFFECT", "minecraft:mob_effect"),
        ("PAINTING_VARIANT", "minecraft:painting_variant"),
        ("PIG_SOUND_VARIANT", "minecraft:pig_sound_variant"),
        ("PIG_VARIANT", "minecraft:pig_variant"),
        ("POTION", "minecraft:potion"),
        ("SOUND_EVENT", "minecraft:sound_event"),
        ("TRIM_MATERIAL", "minecraft:trim_material"),
        ("TRIM_PATTERN", "minecraft:trim_pattern"),
        ("VILLAGER_TYPE", "minecraft:villager_type"),
        ("WOLF_SOUND_VARIANT", "minecraft:wolf_sound_variant"),
        ("WOLF_VARIANT", "minecraft:wolf_variant"),
        (
            "ZOMBIE_NAUTILUS_VARIANT",
            "minecraft:zombie_nautilus_variant",
        ),
    ];

    let mut out = String::new();
    let _ = writeln!(out, "/// 组件解码要校验的注册表条目个数。");
    let _ = writeln!(out, "pub mod sizes {{");
    for &(name, registry) in SIZES {
        let entries = registry_entries(data, registry)
            .ok_or_else(|| format!("注册表报告里没有 {registry}"))?;
        if entries.is_empty() {
            return Err(format!("{registry} 是空的"));
        }
        let _ = writeln!(out, "    /// `{registry}`。");
        let _ = writeln!(out, "    pub const {name}: u32 = {};", entries.len());
    }
    let _ = writeln!(out, "}}\n");

    // 存档编解码器按名字读写注册表条目，这里把上面这些注册表的名字表一起导出。
    let _ = writeln!(
        out,
        "/// 注册表条目名，下标就是网络 ID。存档的 `Holder` 按名字读写。"
    );
    let _ = writeln!(out, "pub mod registry_names {{");
    for &(name, registry) in SIZES {
        if registry == DATA_COMPONENT_TYPE_REGISTRY {
            continue;
        }
        let entries = registry_entries(data, registry)
            .ok_or_else(|| format!("注册表报告里没有 {registry}"))?;
        let _ = writeln!(out, "    /// `{registry}`。");
        let _ = writeln!(out, "    pub const {name}: &[&str] = &[");
        for entry in entries {
            let _ = writeln!(out, "        {entry:?},");
        }
        let _ = writeln!(out, "    ];");
    }
    let _ = writeln!(out, "}}\n");

    let component_types = registry_entries(data, DATA_COMPONENT_TYPE_REGISTRY)
        .ok_or_else(|| format!("注册表报告里没有 {DATA_COMPONENT_TYPE_REGISTRY}"))?;
    let _ = writeln!(
        out,
        "/// `{DATA_COMPONENT_TYPE_REGISTRY}` 的条目名，下标就是 ID。存档的组件补丁按名字读写。"
    );
    let _ = writeln!(out, "pub mod names {{");
    let _ = writeln!(out, "    pub const DATA_COMPONENT_TYPE: &[&str] = &[");
    for name in component_types {
        let _ = writeln!(out, "        {name:?},");
    }
    let _ = writeln!(out, "    ];");
    let _ = writeln!(out, "}}\n");

    write_registry_ids(
        &mut out,
        data,
        "consume_effect_type",
        CONSUME_EFFECT_TYPE_REGISTRY,
    );
    Ok(out)
}

/// 村民：官方数据包里的交易表、职业 / 品种 / 八卦事实和日程关键帧。
///
/// `trade_set` / `villager_trade` 及其标签按官方文件原文导出；标签在这里展开成
/// 「按职业、按等级的静态条目表」，交易求值留给后续几期。
fn villager_file(data: &VersionData) -> Result<String, String> {
    use serde_json::Value;

    let facts = &data.villager_facts;
    if facts.professions.is_empty() || facts.types.is_empty() || facts.by_biome.is_empty() {
        return Err("缺少村民注册表事实，先重跑 generate".to_owned());
    }
    // 逐文件校验：每张表都是合法 JSON，标签是 {"values": [...]}。
    for (id, raw) in &data.trade_sets {
        let value: Value = serde_json::from_str(raw)
            .map_err(|error| format!("trade_set {id} 不是合法的 JSON：{error}"))?;
        if value.get("amount").is_none() {
            return Err(format!("trade_set {id} 没有 amount"));
        }
        if value.get("trades").and_then(Value::as_str).is_none() {
            return Err(format!("trade_set {id} 没有 trades"));
        }
    }
    for (id, raw) in &data.villager_trades {
        serde_json::from_str::<Value>(raw)
            .map_err(|error| format!("villager_trade {id} 不是合法的 JSON：{error}"))?;
    }
    let mut tags: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, raw) in &data.villager_trade_tags {
        let value: Value = serde_json::from_str(raw)
            .map_err(|error| format!("标签 {id} 不是合法的 JSON：{error}"))?;
        let values: Vec<String> = value
            .get("values")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("标签 {id} 没有 values"))?
            .iter()
            .map(|entry| {
                entry
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("标签 {id} 有一项不是字符串"))
            })
            .collect::<Result<_, String>>()?;
        tags.insert(id.clone(), values);
    }
    // 每个 trade_set 指向一个标签；把嵌套的 `#minecraft:x` 递归展开成条目表。
    // 顺序照官方标签里的顺序，同名条目不重复。
    let mut expanded: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, raw) in &data.trade_sets {
        let value: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        let tag = value["trades"]
            .as_str()
            .ok_or_else(|| format!("trade_set {id} 没有 trades"))?;
        if !tag.starts_with('#') {
            return Err(format!("trade_set {id} 的 trades 不是标签：{tag}"));
        }
        let name = tag[1..].to_owned();
        let mut entries = Vec::new();
        expand_tag(&name, &tags, &mut entries, &mut Vec::new())?;
        if entries.is_empty() {
            return Err(format!("trade_set {id} 展开成空表"));
        }
        for entry in &entries {
            if !data.villager_trades.contains_key(entry) {
                return Err(format!("trade_set {id} 引用了不存在的交易 {entry}"));
            }
        }
        expanded.insert(id.clone(), entries);
    }
    // 数量对不上说明数据包读漏了（内置包覆盖或目录名写错），在生成时就拦下。
    for (label, actual, expected) in [
        ("trade_set", data.trade_sets.len(), 68),
        ("villager_trade", data.villager_trades.len(), 391),
        ("tags/villager_trade", data.villager_trade_tags.len(), 73),
        ("villager_profession", facts.professions.len(), 15),
        ("villager_type", facts.types.len(), 7),
        ("VillagerType.byBiome", facts.by_biome.len(), 29),
    ] {
        if actual != expected {
            return Err(format!("{label} 有 {actual} 项，官方是 {expected} 项"));
        }
    }
    // 职业的每级交易表都必须存在，否则期 5 会在运行时才炸。
    for profession in &facts.professions {
        for (level, id) in &profession.trade_sets_by_level {
            if !id.is_empty() && !data.trade_sets.contains_key(id) {
                return Err(format!(
                    "{} 的 {level} 级交易表 {id} 不在 trade_set 里",
                    profession.name
                ));
            }
        }
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "//! 村民：`mc-bamboo-vanilla` 从官方服务端导出的静态表。\n"
    );
    write_string_map(
        &mut out,
        "内置 `data/minecraft/trade_set/**.json` 原文，按名字排序。",
        "TRADE_SETS",
        &data.trade_sets,
    );
    write_string_map(
        &mut out,
        "内置 `data/minecraft/villager_trade/**.json` 原文，按名字排序。",
        "VILLAGER_TRADES",
        &data.villager_trades,
    );
    write_string_map(
        &mut out,
        "内置 `data/minecraft/tags/villager_trade/**.json` 原文，按名字排序。",
        "VILLAGER_TRADE_TAGS",
        &data.villager_trade_tags,
    );
    let _ = writeln!(
        out,
        "/// 每个 `trade_set` 展开后的条目；嵌套标签已按官方顺序递归展开。"
    );
    let _ = writeln!(out, "pub static TRADE_SET_ENTRIES: &[(&str, &[&str])] = &[");
    for (name, entries) in &expanded {
        let _ = writeln!(out, "    ({name:?}, &[");
        for entry in entries {
            let _ = writeln!(out, "        {entry:?},");
        }
        let _ = writeln!(out, "    ]),");
    }
    let _ = writeln!(out, "];\n");
    let _ = writeln!(
        out,
        "/// 一个职业的工作站谓词、物品 / 方块集合和每级交易表。"
    );
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq)]");
    let _ = writeln!(out, "pub struct Profession {{");
    let _ = writeln!(out, "    pub name: &'static str,");
    let _ = writeln!(out, "    pub held_job_site: &'static [&'static str],");
    let _ = writeln!(out, "    pub acquirable_job_site: &'static [&'static str],");
    let _ = writeln!(out, "    pub requested_items: &'static [&'static str],");
    let _ = writeln!(out, "    pub secondary_poi: &'static [&'static str],");
    let _ = writeln!(out, "    pub trade_sets_by_level: [&'static str; 5],");
    let _ = writeln!(out, "}}\n");
    let _ = writeln!(
        out,
        "/// `minecraft:villager_profession`，按注册表 ID 排列。"
    );
    let _ = writeln!(
        out,
        "pub static PROFESSIONS: [Profession; {}] = [",
        facts.professions.len()
    );
    for profession in &facts.professions {
        let _ = writeln!(out, "    Profession {{");
        let _ = writeln!(out, "        name: {:?},", profession.name);
        for (field, values) in [
            ("held_job_site", &profession.held_job_site),
            ("acquirable_job_site", &profession.acquirable_job_site),
            ("requested_items", &profession.requested_items),
            ("secondary_poi", &profession.secondary_poi),
        ] {
            let _ = writeln!(out, "        {field}: &[");
            for value in values {
                let _ = writeln!(out, "            {value:?},");
            }
            let _ = writeln!(out, "        ],");
        }
        let _ = write!(out, "        trade_sets_by_level: [");
        for level in 1..=5 {
            let key = profession
                .trade_sets_by_level
                .get(&level.to_string())
                .map(String::as_str)
                .unwrap_or("");
            let _ = write!(out, "{key:?}, ");
        }
        let _ = writeln!(out, "],");
        let _ = writeln!(out, "    }},");
    }
    let _ = writeln!(out, "];\n");
    let _ = writeln!(out, "/// `minecraft:villager_type`，按注册表 ID 排列。");
    let _ = writeln!(
        out,
        "pub static VILLAGER_TYPES: &[&str] = &{:?};\n",
        facts.types
    );
    let _ = writeln!(
        out,
        "/// `VillagerType.byBiome`：群系注册表名字 → 品种注册表名字。"
    );
    let _ = writeln!(out, "pub static TYPE_BY_BIOME: &[(&str, &str)] = &[");
    for (biome, kind) in &facts.by_biome {
        let _ = writeln!(out, "    ({biome:?}, {kind:?}),");
    }
    let _ = writeln!(out, "];\n");
    let _ = writeln!(out, "/// 八卦类型：名字、权重、上限和两种衰减。");
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq)]");
    let _ = writeln!(out, "pub struct GossipType {{");
    let _ = writeln!(out, "    pub name: &'static str,");
    let _ = writeln!(out, "    pub weight: i32,");
    let _ = writeln!(out, "    pub max: i32,");
    let _ = writeln!(out, "    pub decay_per_day: i32,");
    let _ = writeln!(out, "    pub decay_per_transfer: i32,");
    let _ = writeln!(out, "}}\n");
    let _ = writeln!(out, "/// `GossipType.values()`，按枚举序号排列。");
    let _ = writeln!(
        out,
        "pub static GOSSIP_TYPES: [GossipType; {}] = [",
        facts.gossips.len()
    );
    for gossip in &facts.gossips {
        let _ = writeln!(
            out,
            "    GossipType {{ name: {:?}, weight: {}, max: {}, decay_per_day: {}, decay_per_transfer: {} }},",
            gossip.name, gossip.weight, gossip.max, gossip.decay_per_day, gossip.decay_per_transfer
        );
    }
    let _ = writeln!(out, "];\n");
    for (name, value) in [
        ("REPUTATION_PER_EVENT", facts.reputation_per_event),
        (
            "REPUTATION_PER_EVERLASTING",
            facts.reputation_per_everlasting,
        ),
        ("REPUTATION_PER_TRADE", facts.reputation_per_trade),
    ] {
        let _ = writeln!(out, "pub const {name}: i32 = {value};");
    }
    let _ = writeln!(out);
    for (name, value) in [
        ("VILLAGER_DATA_INDEX", facts.villager_data_index),
        ("VILLAGER_DATA_FINALIZED_INDEX", facts.finalized_index),
        ("UNHAPPY_COUNTER_INDEX", facts.unhappy_index),
    ] {
        let _ = writeln!(out, "pub const {name}: u8 = {value};");
    }
    for (name, value) in [
        ("VILLAGER_DATA_SERIALIZER", facts.villager_data_serializer),
        (
            "VILLAGER_DATA_FINALIZED_SERIALIZER",
            facts.finalized_serializer,
        ),
        ("UNHAPPY_COUNTER_SERIALIZER", facts.unhappy_serializer),
    ] {
        let _ = writeln!(out, "pub const {name}: i32 = {value};");
    }
    // `ZombieVillager` 的三个元数据 index 从官方类实测导出。
    // The three `ZombieVillager` metadata indices are measured from the official class.
    for (name, value) in [
        (
            "ZOMBIE_VILLAGER_CONVERTING_INDEX",
            facts.zombie_villager_converting_index,
        ),
        (
            "ZOMBIE_VILLAGER_DATA_INDEX",
            facts.zombie_villager_data_index,
        ),
        (
            "ZOMBIE_VILLAGER_DATA_FINALIZED_INDEX",
            facts.zombie_villager_finalized_index,
        ),
    ] {
        let _ = writeln!(out, "pub const {name}: u8 = {value};");
    }
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "pub const VILLAGER_MOVEMENT_SPEED: f64 = {:?};",
        facts.movement_speed
    );
    for (name, value) in [
        ("VILLAGER_WIDTH", facts.width),
        ("VILLAGER_HEIGHT", facts.height),
        ("VILLAGER_EYE_HEIGHT", facts.eye_height),
        ("BABY_VILLAGER_WIDTH", facts.baby_width),
        ("BABY_VILLAGER_HEIGHT", facts.baby_height),
        ("BABY_VILLAGER_EYE_HEIGHT", facts.baby_eye_height),
    ] {
        let _ = writeln!(out, "pub const {name}: f32 = {};", float_literal(value));
    }
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "pub const MIN_VILLAGER_LEVEL: i32 = {};",
        facts.levels.min
    );
    let _ = writeln!(
        out,
        "pub const MAX_VILLAGER_LEVEL: i32 = {};",
        facts.levels.max
    );
    let _ = writeln!(
        out,
        "pub static NEXT_LEVEL_XP_THRESHOLDS: &[i32] = &{:?};\n",
        facts.levels.thresholds
    );

    // 两条 schedule 轨迹的关键帧：从官方 timeline json 读，不在 Rust 侧手写。
    let raw = data
        .timelines
        .get("minecraft:villager_schedule")
        .ok_or("缺少 minecraft:villager_schedule 时间线")?;
    let timeline: Value =
        serde_json::from_str(raw).map_err(|e| format!("村民时间线不是合法 JSON：{e}"))?;
    let period = timeline
        .get("period_ticks")
        .and_then(Value::as_i64)
        .ok_or("村民时间线没有 period_ticks")?;
    let _ = writeln!(
        out,
        "pub const VILLAGER_SCHEDULE_PERIOD_TICKS: i64 = {period};"
    );
    let tracks = timeline
        .get("tracks")
        .and_then(Value::as_object)
        .ok_or("村民时间线没有 tracks")?;
    for (track, constant) in [
        (
            "minecraft:gameplay/villager_activity",
            "VILLAGER_ACTIVITY_KEYFRAMES",
        ),
        (
            "minecraft:gameplay/baby_villager_activity",
            "BABY_VILLAGER_ACTIVITY_KEYFRAMES",
        ),
    ] {
        let frames = tracks
            .get(track)
            .and_then(|value| value.get("keyframes"))
            .and_then(Value::as_array)
            .ok_or_else(|| format!("村民时间线没有 {track} 的关键帧"))?;
        let _ = writeln!(out, "/// `{track}` 的关键帧 `(ticks, activity)`。");
        let _ = writeln!(out, "pub static {constant}: &[(i64, &str)] = &[");
        for frame in frames {
            let ticks = frame
                .get("ticks")
                .and_then(Value::as_i64)
                .ok_or("关键帧没有 ticks")?;
            let value = frame
                .get("value")
                .and_then(Value::as_str)
                .ok_or("关键帧没有 value")?;
            let _ = writeln!(out, "    ({ticks}, {value:?}),");
        }
        let _ = writeln!(out, "];");
    }
    Ok(out)
}

/// 递归展开 `values` 里的 `#minecraft:x`；循环引用直接报错，不让生成器挂住。
fn expand_tag(
    name: &str,
    tags: &BTreeMap<String, Vec<String>>,
    out: &mut Vec<String>,
    stack: &mut Vec<String>,
) -> Result<(), String> {
    if stack.iter().any(|entry| entry == name) {
        return Err(format!("标签 {name} 循环引用"));
    }
    let values = tags.get(name).ok_or_else(|| format!("缺少标签 {name}"))?;
    stack.push(name.to_owned());
    for value in values {
        if let Some(nested) = value.strip_prefix('#') {
            expand_tag(nested, tags, out, stack)?;
        } else if !out.contains(value) {
            out.push(value.clone());
        }
    }
    stack.pop();
    Ok(())
}

/// 核心包覆盖前的文件，保留判据和原料的对象键序。
/// Preserve criterion and ingredient member order in the core resource layer.
fn write_pack_files(data: &VersionData, output_dir: &Path) -> Result<(), String> {
    let mut files = BTreeMap::new();
    for (dir, sources, table) in [
        ("recipe", &data.recipe_sources, None),
        ("advancement", &data.advancements, None),
        ("tags", &data.tag_sources, None),
        ("slot_source", &data.slot_sources, None),
        ("item_modifier", &data.item_modifiers, None),
        ("loot_table", &data.loot_tables, Some("LOOT_TABLES")),
        ("predicate", &data.loot_predicates, Some("LOOT_PREDICATES")),
        (
            "context_int_provider",
            &data.context_int_providers,
            Some("CONTEXT_INT_PROVIDERS"),
        ),
        (
            "context_float_provider",
            &data.context_float_providers,
            Some("CONTEXT_FLOAT_PROVIDERS"),
        ),
    ] {
        for (index, (id, text)) in sources.iter().enumerate() {
            let (ns, path) = id
                .split_once(':')
                .ok_or_else(|| format!("invalid resource key {id}"))?;
            let value = match table {
                Some(name) => format!("super::loot::{name}[{index}].1"),
                None => format!("{:?}", text.lines().map(str::trim).collect::<String>()),
            };
            files.insert(format!("{ns}/{dir}/{path}.json"), value);
        }
    }
    let mut out = String::from(
        "/// 核心包中八张可重载表和标签的原文。\n/// The eight reloadable registries and tag files in the core pack.\n#[rustfmt::skip]\npub static PACK_FILES: &[(&str, &str)] = &[\n",
    );
    for (key, value) in files {
        let _ = writeln!(out, "    ({key:?}, {value}),");
    }
    out.push_str("];\n");
    fs::write(output_dir.join("pack_files.rs"), out).map_err(|err| err.to_string())
}

fn write_file(output_dir: &Path, name: &str, content: &str) -> Result<(), String> {
    let path = output_dir.join(name);
    fs::write(&path, format!("{HEADER}{content}"))
        .map_err(|error| format!("无法写入 {}：{error}", path.display()))
}

fn jukebox_songs_file(data: &VersionData) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// 一张唱片：长度（秒）和比较器输出。下标是 `minecraft:jukebox_song` 的注册表 ID。"
    );
    let _ = writeln!(out, "pub struct JukeboxSong {{");
    let _ = writeln!(out, "    pub length_in_seconds: f32,");
    let _ = writeln!(out, "    pub comparator_output: i32,");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// `JukeboxSongs.bootstrap`，按注册表 ID 排列，不是按注册函数的调用顺序。"
    );
    let _ = writeln!(
        out,
        "pub static SONGS: [JukeboxSong; {}] = [",
        data.jukebox_songs.len()
    );
    for song in &data.jukebox_songs {
        let _ = writeln!(
            out,
            "    JukeboxSong {{ length_in_seconds: {}, comparator_output: {} }},",
            float_literal(song.length),
            song.output
        );
    }
    let _ = writeln!(out, "];");
    let _ = writeln!(out);
    let _ = writeln!(out, "/// 按注册表 ID 取一首歌。ID 不在表里时是 `None`。");
    let _ = writeln!(
        out,
        "pub fn get(id: i32) -> Option<&'static JukeboxSong> {{"
    );
    let _ = writeln!(
        out,
        "    usize::try_from(id).ok().and_then(|id| SONGS.get(id))"
    );
    let _ = writeln!(out, "}}");
    out
}

/// `Instruments.bootstrap` 注册的乐器（山羊角），按注册表 ID 排列。
fn instruments_file(data: &VersionData) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// 一种乐器：声音、吹奏时长（秒）、听得见的范围和每次吹奏的耐久消耗。"
    );
    let _ = writeln!(out, "/// 下标是 `minecraft:instrument` 的注册表 ID。");
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq)]");
    let _ = writeln!(out, "pub struct InstrumentDef {{");
    let _ = writeln!(out, "    pub name: &'static str,");
    let _ = writeln!(out, "    /// `sound_event` 的注册表 ID。");
    let _ = writeln!(out, "    pub sound: u16,");
    let _ = writeln!(out, "    pub use_duration: f32,");
    let _ = writeln!(out, "    pub range: f32,");
    let _ = writeln!(out, "    pub durability_damage: i32,");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// `Instruments.bootstrap`，按注册表 ID 排列，不是按注册函数的调用顺序。"
    );
    let _ = writeln!(
        out,
        "pub static INSTRUMENTS: [InstrumentDef; {}] = [",
        data.instruments.len()
    );
    for instrument in &data.instruments {
        let _ = writeln!(
            out,
            "    InstrumentDef {{ name: {:?}, sound: {}, use_duration: {}, range: {}, durability_damage: {} }},",
            instrument.name,
            instrument.sound,
            float_literal(instrument.use_duration),
            float_literal(instrument.range),
            instrument.durability_damage
        );
    }
    let _ = writeln!(out, "];");
    let _ = writeln!(out);
    let _ = writeln!(out, "/// 按注册表 ID 取一种乐器。ID 不在表里时是 `None`。");
    let _ = writeln!(
        out,
        "pub fn get(id: i32) -> Option<&'static InstrumentDef> {{"
    );
    let _ = writeln!(
        out,
        "    usize::try_from(id).ok().and_then(|id| INSTRUMENTS.get(id))"
    );
    let _ = writeln!(out, "}}");
    out
}

/// `f32` 的 `Display` 会把整数打成 `71`，生成的字面量要写成 `71.0`。
fn float_literal(value: f32) -> String {
    let text = value.to_string();
    if text.contains('.') || text.contains('e') || text.contains('E') {
        text
    } else {
        format!("{text}.0")
    }
}

/// 把 `Extractor.gameRules` 写成 `gamerules.rs`。
pub fn write_gamerules(rules: &[GameRuleFact], output_dir: &Path) -> Result<(), String> {
    write_file(output_dir, "gamerules.rs", &gamerules_file(rules)?)
}

fn gamerules_file(rules: &[GameRuleFact]) -> Result<String, String> {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// 一条游戏规则。下标是 `minecraft:game_rule` 的注册表 ID。"
    );
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq)]");
    let _ = writeln!(out, "pub struct GameRuleDef {{");
    let _ = writeln!(out, "    pub name: &'static str,");
    let _ = writeln!(out, "    pub identifier: &'static str,");
    let _ = writeln!(out, "    pub category: &'static str,");
    let _ = writeln!(out, "    pub kind: GameRuleKind,");
    let _ = writeln!(out, "    pub default_bool: bool,");
    let _ = writeln!(out, "    pub default_int: i32,");
    let _ = writeln!(out, "    pub min: i32,");
    let _ = writeln!(out, "    pub max: i32,");
    let _ = writeln!(
        out,
        "    /// `GameRule.isEnabled(FeatureFlags.DEFAULT_FLAGS)`。"
    );
    let _ = writeln!(out, "    pub enabled: bool,");
    let _ = writeln!(out, "    pub features: &'static [&'static str],");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq)]");
    let _ = writeln!(out, "pub enum GameRuleKind {{");
    let _ = writeln!(out, "    Bool,");
    let _ = writeln!(out, "    Int,");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    for (index, rule) in rules.iter().enumerate() {
        let _ = writeln!(
            out,
            "pub const {}: usize = {index};",
            const_name(&rule.name)?
        );
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "pub static RULES: &[GameRuleDef] = &[");
    for rule in rules {
        let (kind, default_bool, default_int, min, max) = match rule.kind.as_str() {
            "boolean" => (
                "GameRuleKind::Bool",
                rule.default_bool
                    .ok_or_else(|| format!("{} 没有布尔默认值", rule.name))?,
                0,
                0,
                0,
            ),
            "integer" => (
                "GameRuleKind::Int",
                false,
                rule.default_int
                    .ok_or_else(|| format!("{} 没有整数默认值", rule.name))?,
                rule.min.ok_or_else(|| format!("{} 没有下限", rule.name))?,
                rule.max.ok_or_else(|| format!("{} 没有上限", rule.name))?,
            ),
            other => return Err(format!("{} 的类型 {other} 不认识", rule.name)),
        };
        if rule.identifier != format!("minecraft:{}", rule.name) {
            return Err(format!(
                "{} 的标识符是 {}，不是 minecraft:{}",
                rule.name, rule.identifier, rule.name
            ));
        }
        let features = rule
            .features
            .iter()
            .map(|feature| format!("{feature:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            out,
            "    GameRuleDef {{ name: {:?}, identifier: {:?}, category: {:?}, kind: {kind}, default_bool: {default_bool}, default_int: {default_int}, min: {min}, max: {max}, enabled: {}, features: &[{features}] }},",
            rule.name, rule.identifier, rule.category, rule.enabled,
        );
    }
    let _ = writeln!(out, "];");
    let _ = writeln!(out);
    let _ = writeln!(out, "/// 短名或 `minecraft:` 全名。没注册的返回 `None`。");
    let _ = writeln!(out, "pub fn find(name: &str) -> Option<usize> {{");
    let _ = writeln!(
        out,
        "    let name = name.strip_prefix(\"minecraft:\").unwrap_or(name);"
    );
    let _ = writeln!(out, "    RULES.iter().position(|rule| rule.name == name)");
    let _ = writeln!(out, "}}");
    Ok(out)
}

fn const_name(name: &str) -> Result<String, String> {
    if name.is_empty()
        || !name
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
    {
        return Err(format!("游戏规则名 {name} 不能当成常量"));
    }
    Ok(name.to_ascii_uppercase())
}

/// 官方 `data/minecraft/timeline/day.json` 里 `BEES_STAY_IN_HIVE` 轨迹的关键帧。
///
/// The keyframes of the `BEES_STAY_IN_HIVE` track from the vanilla day timeline.
fn environment_file(data: &VersionData) -> Result<String, String> {
    use serde_json::Value;
    let raw = data
        .timelines
        .get("minecraft:day")
        .ok_or("the vanilla day timeline is missing")?;
    let day: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    let period = day
        .get("period_ticks")
        .and_then(Value::as_i64)
        .ok_or("the day timeline has no period_ticks")?;
    let bees = bool_window(&day, "minecraft:gameplay/bees_stay_in_hive", "or")?;
    let creaking = bool_window(&day, "minecraft:gameplay/creaking_active", "or")?;
    let eyeblossom = bool_window(&day, "minecraft:gameplay/eyeblossom_open", "override")?;
    let mut out = String::new();
    let _ = writeln!(out, "/// 主世界「蜜蜂留在巢里」时间线的关键帧。");
    let _ = writeln!(out, "///");
    let _ = writeln!(out, "/// From `data/minecraft/timeline/day.json`.");
    let _ = writeln!(out, "pub const DAY_PERIOD_TICKS: i64 = {period};");
    let _ = writeln!(
        out,
        "pub const BEES_STAY_IN_HIVE_START_TICK: i64 = {};",
        bees.0
    );
    let _ = writeln!(
        out,
        "pub const BEES_STAY_IN_HIVE_END_TICK: i64 = {};",
        bees.1
    );
    let _ = writeln!(out, "/// 主世界「嘎枝之心激活」时间线的关键帧。");
    let _ = writeln!(
        out,
        "pub const CREAKING_ACTIVE_START_TICK: i64 = {};",
        creaking.0
    );
    let _ = writeln!(
        out,
        "pub const CREAKING_ACTIVE_END_TICK: i64 = {};",
        creaking.1
    );
    let _ = writeln!(
        out,
        "/// 主世界「眼眸花张开」时间线的关键帧。这条轨迹是覆盖，不是 `or`。"
    );
    let _ = writeln!(
        out,
        "pub const EYEBLOSSOM_OPEN_START_TICK: i64 = {};",
        eyeblossom.0
    );
    let _ = writeln!(
        out,
        "pub const EYEBLOSSOM_OPEN_END_TICK: i64 = {};",
        eyeblossom.1
    );
    Ok(out)
}

/// 三个原版维度的事实表常量，类型在 `mc-bamboo-data/src/dimension.rs`。
///
/// The three vanilla dimension fact tables; the types live in
/// `mc-bamboo-data/src/dimension.rs`.
fn dimensions_file(data: &VersionData) -> Result<String, String> {
    const DIMS: [(&str, &str, &str); 3] = [
        ("OVERWORLD", "Overworld", "minecraft:overworld"),
        ("NETHER", "Nether", "minecraft:the_nether"),
        ("END", "End", "minecraft:the_end"),
    ];
    if data.dimensions.len() != DIMS.len() {
        return Err(format!(
            "expected 3 dimensions, got {}",
            data.dimensions.len()
        ));
    }
    let types = data
        .synced_registries
        .iter()
        .find(|registry| registry.name == DIMENSION_TYPE_REGISTRY)
        .ok_or("the synced registries have no minecraft:dimension_type")?;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "use crate::dimension::{{BedRule, BedRuleTest, DimId, DimensionAttributes, DimensionFacts, LightTest}};"
    );
    for ((name, variant, key), fact) in DIMS.into_iter().zip(&data.dimensions) {
        if fact.key != key {
            return Err(format!(
                "dimension {} is out of order, expected {key}",
                fact.key
            ));
        }
        let synced = types
            .entries
            .iter()
            .position(|entry| *entry == fact.type_key);
        if synced.and_then(|id| i32::try_from(id).ok()) != Some(fact.type_id) {
            return Err(format!(
                "{key}: dimension type {} has id {} but the synced registry says {synced:?}",
                fact.type_key, fact.type_id
            ));
        }
        out.push('\n');
        let _ = writeln!(out, "/// `{key}`。");
        let _ = writeln!(out, "pub static {name}: DimensionFacts = DimensionFacts {{");
        dimension_fields(&mut out, variant, fact)?;
        let _ = writeln!(out, "}};");
    }
    Ok(out)
}

fn dimension_fields(out: &mut String, variant: &str, fact: &DimensionFact) -> Result<(), String> {
    let coordinate_scale = f64::from_bits(fact.coordinate_scale);
    let ambient_light = f32::from_bits(fact.ambient_light);
    let sky_light_level = f32::from_bits(fact.attributes.sky_light_level);
    if !coordinate_scale.is_finite() || !ambient_light.is_finite() || !sky_light_level.is_finite() {
        return Err(format!("{}: a float field is not finite", fact.key));
    }
    let light = &fact.monster_spawn_light;
    let light = match (light.constant, light.min, light.max) {
        (Some(value), None, None) => format!("LightTest::Constant({value})"),
        (None, Some(min), Some(max)) => format!("LightTest::Uniform {{ min: {min}, max: {max} }}"),
        _ => {
            return Err(format!(
                "{}: bad monster spawn light test {light:?}",
                fact.key
            ));
        }
    };
    let clock = match &fact.default_clock {
        Some(clock) => format!("Some({clock:?})"),
        None => "None".to_owned(),
    };
    let attributes = &fact.attributes;
    let _ = writeln!(out, "    dim: DimId::{variant},");
    let _ = writeln!(out, "    key: {:?},", fact.key);
    let _ = writeln!(out, "    type_key: {:?},", fact.type_key);
    let _ = writeln!(out, "    type_id: {},", fact.type_id);
    let _ = writeln!(out, "    has_fixed_time: {},", fact.has_fixed_time);
    let _ = writeln!(out, "    has_skylight: {},", fact.has_skylight);
    let _ = writeln!(out, "    has_ceiling: {},", fact.has_ceiling);
    let _ = writeln!(
        out,
        "    has_ender_dragon_fight: {},",
        fact.has_ender_dragon_fight
    );
    let _ = writeln!(out, "    coordinate_scale: {coordinate_scale:?},");
    let _ = writeln!(out, "    min_y: {},", fact.min_y);
    let _ = writeln!(out, "    height: {},", fact.height);
    let _ = writeln!(out, "    logical_height: {},", fact.logical_height);
    let _ = writeln!(out, "    infiniburn: {:?},", fact.infiniburn);
    let _ = writeln!(out, "    ambient_light: {ambient_light:?},");
    let _ = writeln!(out, "    monster_spawn_light: {light},");
    let _ = writeln!(
        out,
        "    monster_spawn_block_light_limit: {},",
        fact.monster_spawn_block_light_limit
    );
    let _ = writeln!(out, "    skybox: {:?},", fact.skybox);
    let _ = writeln!(out, "    cardinal_light: {:?},", fact.cardinal_light);
    let _ = writeln!(out, "    timelines: {:?},", fact.timelines);
    let _ = writeln!(out, "    default_clock: {clock},");
    let _ = writeln!(out, "    sea_level: {},", fact.sea_level);
    let _ = writeln!(out, "    attributes: DimensionAttributes {{");
    let _ = writeln!(
        out,
        "        bed_rule: {},",
        bed_rule(&attributes.bed_rule)?
    );
    let _ = writeln!(
        out,
        "        straw_bed_rule: {},",
        bed_rule(&attributes.straw_bed_rule)?
    );
    for (name, value) in [
        ("respawn_anchor_works", attributes.respawn_anchor_works),
        ("water_evaporates", attributes.water_evaporates),
        ("fast_lava", attributes.fast_lava),
        ("piglins_zombify", attributes.piglins_zombify),
        ("can_start_raid", attributes.can_start_raid),
        ("snow_golem_melts", attributes.snow_golem_melts),
        (
            "nether_portal_spawns_piglin",
            attributes.nether_portal_spawns_piglin,
        ),
        ("increased_fire_burnout", attributes.increased_fire_burnout),
    ] {
        let _ = writeln!(out, "        {name}: {value},");
    }
    let _ = writeln!(out, "        sky_light_level: {sky_light_level:?},");
    let _ = writeln!(out, "    }},");
    Ok(())
}

fn bed_rule(rule: &BedRuleFact) -> Result<String, String> {
    let test = |name: &str| match name {
        "always" => Ok("BedRuleTest::Always"),
        "when_dark" => Ok("BedRuleTest::WhenDark"),
        "never" => Ok("BedRuleTest::Never"),
        _ => Err(format!("unknown bed rule {name}")),
    };
    let message = match &rule.error_message {
        Some(key) => format!("Some({key:?})"),
        None => "None".to_owned(),
    };
    Ok(format!(
        "BedRule {{ can_sleep: {}, can_set_spawn: {}, destroy_on_use: {}, destroy_on_leave: {}, error_message: {message} }}",
        test(&rule.can_sleep)?,
        test(&rule.can_set_spawn)?,
        rule.destroy_on_use,
        rule.destroy_on_leave,
    ))
}

/// 读一条布尔轨迹：叠加方式是 `modifier`（缺省是 `override`），恰好两帧，先真后假，
/// 返回 `(真起点, 假起点)`。
fn bool_window(day: &serde_json::Value, name: &str, modifier: &str) -> Result<(i64, i64), String> {
    use serde_json::Value;
    let track = day
        .get("tracks")
        .and_then(|tracks| tracks.get(name))
        .ok_or_else(|| format!("{name} is not in the day timeline"))?;
    let found = track
        .get("modifier")
        .and_then(Value::as_str)
        .unwrap_or("override");
    if found != modifier {
        return Err(format!("unexpected {name} modifier: {found}"));
    }
    let mut frames = Vec::new();
    for frame in track
        .get("keyframes")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{name} has no keyframes"))?
    {
        let ticks = frame
            .get("ticks")
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("a {name} keyframe has no ticks"))?;
        let value = frame
            .get("value")
            .and_then(Value::as_bool)
            .ok_or_else(|| format!("a {name} keyframe has no boolean value"))?;
        frames.push((ticks, value));
    }
    if frames.len() != 2 || !frames[0].1 || frames[1].1 {
        return Err(format!("unexpected {name} keyframes"));
    }
    Ok((frames[0].0, frames[1].0))
}

fn module_file() -> String {
    "pub mod biomes;
pub mod block_classes;
pub mod block_maps;
pub mod block_transformers;
pub mod blocks;
pub mod command_argument_types;
pub mod component_enums;
pub mod component_registries;
pub mod crafting_remainders;
pub mod damage_enchantments;
pub mod dimensions;
pub mod entity_types;
pub mod environment;
pub mod gamerules;
pub mod heightmaps;
pub mod instruments;
pub mod item_components;
pub mod item_damage;
pub mod items;
pub mod jukebox_songs;
pub mod light;
pub mod loot;
pub mod mob_spawns;
pub mod pack_files;
pub mod packets;
pub mod poi;
pub mod post_attack;
pub mod potions;
pub mod recipes;
pub mod registries;
pub mod saved_world;
pub mod shapes;
pub mod slot_ranges;
pub mod sounds;
pub mod states;
pub mod structure_map_tags;
pub mod structures;
pub mod tag_sources;
pub mod tags;
pub mod version;
pub mod villager;
pub mod world_registry_files;
pub mod worldgen;
"
    .to_owned()
}

/// 官方 `PoiTypes.bootstrap` 注册的全部 POI 类型。
///
/// `POI_TYPES` 的下标就是注册表 ID；`STATE_POI_TYPE` 按全局方块状态 ID 索引，
/// 未匹配为 `None`。`VILLAGE_TYPES` 来自官方 `point_of_interest_type/village` 标签
/// （13 个工作站 + home + meeting），`isVillageCenter` 用它。
fn poi_types_file(data: &VersionData) -> Result<String, String> {
    let types = &data.poi_types;
    if types.len() != 21 {
        return Err(format!("POI 类型应该有 21 种，实际 {}", types.len()));
    }
    // 官方 `matchingStates()` 用 HashSet，迭代顺序每次 JVM 运行都不同；按状态 ID 排序，
    // 保证生成文件逐字节可重复。
    // Official `matchingStates()` is a HashSet whose iteration order varies per JVM run;
    // sort by state id so the generated file is byte-for-byte reproducible.
    let sorted_states: Vec<Vec<u32>> = types
        .iter()
        .map(|poi| {
            let mut states = poi.states.clone();
            states.sort_unstable();
            states
        })
        .collect();
    let mut state_types = vec![None; data.block_states.total as usize];
    let mut village = vec![false; types.len()];
    for (id, poi) in types.iter().enumerate() {
        for &state in &sorted_states[id] {
            let index = usize::try_from(state).map_err(|_| format!("状态 {state} 越界"))?;
            let slot = state_types
                .get_mut(index)
                .ok_or_else(|| format!("POI {} 的状态 {state} 超出状态总数", poi.name))?;
            if slot.is_some() {
                return Err(format!("状态 {state} 同时匹配两种 POI 类型"));
            }
            *slot = Some(u8::try_from(id).map_err(|_| "POI ID 超过 u8")?);
        }
    }
    let village_tag = data
        .tags
        .iter()
        .find(|group| group.registry == "minecraft:point_of_interest_type")
        .and_then(|group| {
            group
                .tags
                .iter()
                .find(|tag| tag.name == "minecraft:village")
        })
        .ok_or("官方标签里没有 minecraft:village")?;
    for &id in &village_tag.ids {
        let index = usize::try_from(id).map_err(|_| format!("village 标签 ID {id} 为负"))?;
        *village
            .get_mut(index)
            .ok_or_else(|| format!("village 标签 ID {id} 越界"))? = true;
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// 官方 `PoiTypes.bootstrap` 注册的全部 21 种 POI 类型，下标是注册表 ID。"
    );
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq)]");
    let _ = writeln!(out, "pub struct PoiTypeDef {{");
    let _ = writeln!(out, "    pub name: &'static str,");
    let _ = writeln!(out, "    pub max_tickets: i32,");
    let _ = writeln!(out, "    pub valid_range: i32,");
    let _ = writeln!(out, "    /// 属于 `#minecraft:village` 标签。");
    let _ = writeln!(out, "    pub village: bool,");
    let _ = writeln!(out, "    /// 匹配的全部方块状态 ID。");
    let _ = writeln!(out, "    pub states: &'static [u32],");
    let _ = writeln!(out, "}}\n");
    let _ = writeln!(out, "pub const POI_TYPES: &[PoiTypeDef] = &[");
    for (id, poi) in types.iter().enumerate() {
        let name = poi.name.strip_prefix("minecraft:").unwrap_or(&poi.name);
        let _ = writeln!(
            out,
            "    PoiTypeDef {{ name: {name:?}, max_tickets: {}, valid_range: {}, village: {}, states: &{:?} }},",
            poi.max_tickets, poi.valid_range, village[id], sorted_states[id],
        );
    }
    let _ = writeln!(out, "];\n");
    let _ = writeln!(
        out,
        "/// 全局方块状态 ID → POI 类型 ID；`None` 表示这个状态没有 POI。"
    );
    let _ = writeln!(out, "pub static STATE_POI_TYPE: &[Option<u8>] = &[");
    for chunk in state_types.chunks(24) {
        let _ = write!(out, "    ");
        for slot in chunk {
            match slot {
                Some(id) => {
                    let _ = write!(out, "Some({id}), ");
                }
                None => {
                    let _ = write!(out, "None, ");
                }
            }
        }
        let _ = writeln!(out);
    }
    let _ = writeln!(out, "];\n");
    let _ = writeln!(out, "/// 按名字查 POI 类型 ID，存档的 `type` 键用它。");
    let _ = writeln!(out, "pub fn poi_type_id(name: &str) -> Option<u8> {{");
    let _ = writeln!(
        out,
        "    let name = name.strip_prefix(\"minecraft:\").unwrap_or(name);"
    );
    let _ = writeln!(
        out,
        "    POI_TYPES.iter().position(|poi| poi.name == name).map(|id| id as u8)"
    );
    let _ = writeln!(out, "}}\n");
    let _ = writeln!(out, "/// `PoiTypes.forState`：状态 ID → POI 类型 ID。");
    let _ = writeln!(out, "pub fn for_state(state: u32) -> Option<u8> {{");
    let _ = writeln!(
        out,
        "    STATE_POI_TYPE.get(usize::try_from(state).ok()?).copied().flatten()"
    );
    let _ = writeln!(out, "}}");
    Ok(out)
}

/// 群系的气候设置，`Biome.ClimateSettings` 里天气要用的三项。
fn biomes_file(biomes: &[BiomeClimateFact]) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// 一个群系的气候。下标是 `minecraft:worldgen/biome` 的注册表 ID。"
    );
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq)]");
    let _ = writeln!(out, "pub struct BiomeClimate {{");
    let _ = writeln!(out, "    pub name: &'static str,");
    let _ = writeln!(out, "    /// `Biome.hasPrecipitation()`。");
    let _ = writeln!(out, "    pub has_precipitation: bool,");
    let _ = writeln!(out, "    /// `Biome.getBaseTemperature()`。");
    let _ = writeln!(out, "    pub temperature: f32,");
    let _ = writeln!(
        out,
        "    /// `temperature_modifier` 是 `frozen`，温度还要按位置噪声修正。"
    );
    let _ = writeln!(out, "    pub frozen: bool,");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "/// `Biome` 数据包的气候设置，按注册表 ID 排列。");
    let _ = writeln!(out, "#[rustfmt::skip]");
    let _ = writeln!(out, "pub static BIOME_CLIMATES: &[BiomeClimate] = &[");
    for biome in biomes {
        let frozen = if biome.frozen { "true" } else { "false" };
        let precipitation = if biome.has_precipitation {
            "true"
        } else {
            "false"
        };
        let _ = writeln!(
            out,
            "    BiomeClimate {{ name: {:?}, has_precipitation: {precipitation}, temperature: {:?}f32, frozen: {frozen} }},",
            biome.name, biome.temperature
        );
    }
    let _ = writeln!(out, "];");
    out
}

/// `MobCategory` 的照抄顺序，和 `mc-bamboo-data` 的 `MobCategory` 一一对应。
const MOB_CATEGORY_ORDER: [&str; 8] = [
    "monster",
    "creature",
    "ambient",
    "axolotls",
    "underground_water_creature",
    "water_creature",
    "water_ambient",
    "misc",
];

/// 自然刷怪的上限表和每个群系的加权刷怪表，实体类型按注册表 ID 写死。
///
/// The natural-spawn caps and per-biome weighted spawn lists, with entity types
/// resolved to registry ids.
fn mob_spawns_file(data: &VersionData) -> Result<String, String> {
    let facts = &data.mob_spawns;
    let names: Vec<&str> = facts.categories.iter().map(|c| c.name.as_str()).collect();
    if names != MOB_CATEGORY_ORDER {
        return Err(format!(
            "MobCategory 的顺序变了: {names:?}，期望 {MOB_CATEGORY_ORDER:?}"
        ));
    }
    let biome_names = registry_entries(data, BIOME_REGISTRY).unwrap_or(&[]);
    let entity_names = registry_entries(data, ENTITY_TYPE_REGISTRY).unwrap_or(&[]);
    let entity_id = |name: &str| -> Result<i32, String> {
        entity_names
            .iter()
            .position(|entry| entry == name)
            .and_then(|id| i32::try_from(id).ok())
            .ok_or_else(|| format!("群里刷怪表引用了未知实体 {name}"))
    };

    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// 一个 `MobCategory` 的常量，下标和 `MobCategory` 的判别值一致。"
    );
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy)]");
    let _ = writeln!(out, "pub struct MobCategoryDef {{");
    let _ = writeln!(out, "    pub name: &'static str,");
    let _ = writeln!(out, "    /// `getMaxInstancesPerChunk()`。");
    let _ = writeln!(out, "    pub max_instances: i32,");
    let _ = writeln!(out, "    /// `isFriendly()`。");
    let _ = writeln!(out, "    pub friendly: bool,");
    let _ = writeln!(out, "    /// `isPersistent()`。");
    let _ = writeln!(out, "    pub persistent: bool,");
    let _ = writeln!(out, "    /// `getDespawnDistance()`。");
    let _ = writeln!(out, "    pub despawn_distance: i32,");
    let _ = writeln!(out, "    /// `getNoDespawnDistance()`。");
    let _ = writeln!(out, "    pub no_despawn_distance: i32,");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "/// `MobCategory.values()`，顺序就是官方的声明顺序。");
    let _ = writeln!(out, "#[rustfmt::skip]");
    let _ = writeln!(out, "pub static MOB_CATEGORIES: &[MobCategoryDef] = &[");
    for category in &facts.categories {
        let _ = writeln!(
            out,
            "    MobCategoryDef {{ name: {:?}, max_instances: {}, friendly: {}, persistent: {}, despawn_distance: {}, no_despawn_distance: {} }},",
            category.name,
            category.max,
            category.friendly,
            category.persistent,
            category.despawn_distance,
            category.no_despawn_distance
        );
    }
    let _ = writeln!(out, "];");
    let _ = writeln!(out);

    let _ = writeln!(
        out,
        "/// 加权刷怪表里的一项（`MobSpawnSettings.SpawnerData` 加权重）。"
    );
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy)]");
    let _ = writeln!(out, "pub struct MobSpawnerDef {{");
    let _ = writeln!(out, "    /// `minecraft:entity_type` 的注册表 ID。");
    let _ = writeln!(out, "    pub entity_type: i32,");
    let _ = writeln!(out, "    pub weight: i32,");
    let _ = writeln!(out, "    /// `SpawnerData.count()` 的下界。");
    let _ = writeln!(out, "    pub min: i32,");
    let _ = writeln!(out, "    /// `SpawnerData.count()` 的上界。");
    let _ = writeln!(out, "    pub max: i32,");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "/// 一个类别下的加权刷怪表。");
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy)]");
    let _ = writeln!(out, "pub struct MobCategorySpawns {{");
    let _ = writeln!(out, "    /// `MobCategory` 的下标。");
    let _ = writeln!(out, "    pub category: u8,");
    let _ = writeln!(out, "    pub entries: &'static [MobSpawnerDef],");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// 一个实体的刷怪代价（`MobSpawnSettings.MobSpawnCost`）。"
    );
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy)]");
    let _ = writeln!(out, "pub struct MobSpawnCostDef {{");
    let _ = writeln!(out, "    pub entity_type: i32,");
    let _ = writeln!(out, "    pub charge: f64,");
    let _ = writeln!(out, "    pub energy_budget: f64,");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "/// 一个群系的刷怪设置，按群系注册名排序。");
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy)]");
    let _ = writeln!(out, "pub struct BiomeMobSpawns {{");
    let _ = writeln!(out, "    pub name: &'static str,");
    let _ = writeln!(out, "    pub categories: &'static [MobCategorySpawns],");
    let _ = writeln!(out, "    pub costs: &'static [MobSpawnCostDef],");
    let _ = writeln!(
        out,
        "    /// `CREATURE_WORLD_GEN_SPAWN_PROBABILITY`（主世界维度层叠群系层）。"
    );
    let _ = writeln!(out, "    pub creature_spawn_probability: f32,");
    let _ = writeln!(out, "    /// `SNOW_GOLEM_MELTS` 在这个群系的最终值。");
    let _ = writeln!(out, "    pub snow_golem_melts: bool,");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// 每个群系的刷怪设置。没有条目的群系不在这里，查不到就是空表。"
    );
    let _ = writeln!(out, "#[rustfmt::skip]");
    let _ = writeln!(out, "pub static BIOME_MOB_SPAWNS: &[BiomeMobSpawns] = &[");
    for (biome, settings) in &facts.biomes {
        let _ = writeln!(out, "    BiomeMobSpawns {{");
        let _ = writeln!(out, "        name: {biome:?},");
        let _ = writeln!(out, "        categories: &[");
        for category in &settings.categories {
            let index = MOB_CATEGORY_ORDER
                .iter()
                .position(|name| *name == category.category)
                .ok_or_else(|| format!("未知 MobCategory {}", category.category))?;
            let _ = writeln!(out, "            MobCategorySpawns {{");
            let _ = writeln!(out, "                category: {index},");
            let _ = writeln!(out, "                entries: &[");
            for entry in &category.entries {
                let _ = writeln!(
                    out,
                    "                    MobSpawnerDef {{ entity_type: {}, weight: {}, min: {}, max: {} }},",
                    entity_id(&entry.entity_type)?,
                    entry.weight,
                    entry.min,
                    entry.max
                );
            }
            let _ = writeln!(out, "                ],");
            let _ = writeln!(out, "            }},");
        }
        let _ = writeln!(out, "        ],");
        let _ = writeln!(out, "        costs: &[");
        for cost in &settings.costs {
            let _ = writeln!(
                out,
                "            MobSpawnCostDef {{ entity_type: {}, charge: {:?}, energy_budget: {:?} }},",
                entity_id(&cost.entity_type)?,
                cost.charge,
                cost.energy_budget
            );
        }
        let _ = writeln!(out, "        ],");
        let _ = writeln!(
            out,
            "        creature_spawn_probability: f32::from_bits({:#010x}),",
            settings.creature_spawn_probability
        );
        let _ = writeln!(
            out,
            "        snow_golem_melts: {},",
            settings.snow_golem_melt
        );
        let _ = writeln!(out, "    }},");
    }
    let _ = writeln!(out, "];");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// `SNOW_GOLEM_MELTS`，下标是 `minecraft:worldgen/biome` 的注册表 ID。"
    );
    let _ = writeln!(out, "#[rustfmt::skip]");
    let _ = writeln!(out, "pub static SNOW_GOLEM_MELTS: &[bool] = &[");
    for name in biome_names {
        let melts = facts
            .biomes
            .get(name.as_str())
            .is_some_and(|settings| settings.snow_golem_melt);
        let _ = writeln!(out, "    {melts}, // {name}");
    }
    let _ = writeln!(out, "];");
    append_structure_spawn_overrides(&mut out, data, entity_id)?;
    Ok(out)
}

/// `data/minecraft/worldgen/structure/*.json` 的 `spawn_overrides`，按结构名和
/// `MobCategory` 顺序展开。空表也收进来：官方的空表同样挡住群系表。
///
/// The `spawn_overrides` of the structure data pack, in structure-name and
/// `MobCategory` order. Empty lists matter too: they suppress the biome table.
fn append_structure_spawn_overrides(
    out: &mut String,
    data: &VersionData,
    entity_id: impl Fn(&str) -> Result<i32, String>,
) -> Result<(), String> {
    let Some(structures) = data.worldgen.get("structure").and_then(|v| v.as_object()) else {
        return Err("官方世界生成数据里没有 structure 注册表".to_owned());
    };
    let mut rows = Vec::new();
    for (structure, definition) in structures {
        let Some(overrides) = definition
            .get("spawn_overrides")
            .and_then(|v| v.as_object())
        else {
            continue;
        };
        for (name, override_) in overrides {
            let category = MOB_CATEGORY_ORDER
                .iter()
                .position(|candidate| *candidate == name)
                .ok_or_else(|| format!("{structure} 的覆盖引用了未知 MobCategory {name}"))?;
            let bounding = override_
                .get("bounding_box")
                .and_then(|v| v.as_str())
                .ok_or_else(|| format!("{structure}/{name} 缺 bounding_box"))?;
            let bounding = match bounding {
                "full" => "Structure",
                "piece" => "Piece",
                other => return Err(format!("{structure}/{name} 的盒类型未知: {other}")),
            };
            let spawns = override_
                .get("spawns")
                .and_then(|v| v.as_array())
                .ok_or_else(|| format!("{structure}/{name} 缺 spawns 列表"))?;
            let mut entries = Vec::new();
            for spawn in spawns {
                let entity = spawn
                    .get("type")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| format!("{structure}/{name} 的 spawns 项缺 type"))?;
                let weight = spawn
                    .get("weight")
                    .and_then(|v| v.as_i64())
                    .and_then(|v| i32::try_from(v).ok())
                    .ok_or_else(|| format!("{structure}/{name} 的 spawns 项 weight 异常"))?;
                // `IntProvider` 只有常量和均匀分布两种，官方群系表也是这样导出的。
                // The only `IntProvider` kinds in the pack are constants and uniform.
                let (min, max) = match spawn.get("count") {
                    Some(serde_json::Value::Number(number)) => {
                        let count = number
                            .as_i64()
                            .and_then(|v| i32::try_from(v).ok())
                            .ok_or_else(|| format!("{structure}/{name} 的 count 越界"))?;
                        (count, count)
                    }
                    Some(serde_json::Value::Object(uniform)) => {
                        if uniform.get("type").and_then(|v| v.as_str()) != Some("minecraft:uniform")
                        {
                            return Err(format!("{structure}/{name} 的 count 类型未知"));
                        }
                        let min = uniform
                            .get("min_inclusive")
                            .and_then(|v| v.as_i64())
                            .and_then(|v| i32::try_from(v).ok())
                            .ok_or_else(|| format!("{structure}/{name} 的 min 越界"))?;
                        let max = uniform
                            .get("max_inclusive")
                            .and_then(|v| v.as_i64())
                            .and_then(|v| i32::try_from(v).ok())
                            .ok_or_else(|| format!("{structure}/{name} 的 max 越界"))?;
                        (min, max)
                    }
                    _ => return Err(format!("{structure}/{name} 的 count 格式未知")),
                };
                entries.push(format!(
                    "MobSpawnerDef {{ entity_type: {}, weight: {weight}, min: {min}, max: {max} }}",
                    entity_id(entity)?
                ));
            }
            rows.push((structure.as_str(), category, bounding, entries));
        }
    }
    rows.sort_by(|a, b| a.0.cmp(b.0).then(a.1.cmp(&b.1)));
    if rows.is_empty() {
        return Err("官方结构里一个 spawn_overrides 都没有".to_owned());
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "/// 官方 `StructureSpawnOverride.BoundingBoxType`。");
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq)]");
    let _ = writeln!(out, "pub enum StructureSpawnOverrideBox {{");
    let _ = writeln!(out, "    /// `STRUCTURE`：整个起点的包围盒。");
    let _ = writeln!(out, "    Structure,");
    let _ = writeln!(out, "    /// `PIECE`：某个结构件的包围盒。");
    let _ = writeln!(out, "    Piece,");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "/// 一项结构刷怪覆盖。");
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy)]");
    let _ = writeln!(out, "pub struct StructureSpawnOverride {{");
    let _ = writeln!(out, "    pub structure: &'static str,");
    let _ = writeln!(out, "    pub bounding: StructureSpawnOverrideBox,");
    let _ = writeln!(out, "    /// `MobCategory` 的判别值。");
    let _ = writeln!(out, "    pub category: u8,");
    let _ = writeln!(out, "    pub spawns: &'static [MobSpawnerDef],");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// `data/minecraft/worldgen/structure/*.json` 的 `spawn_overrides`，按结构名和类别排序。"
    );
    let _ = writeln!(out, "#[rustfmt::skip]");
    let _ = writeln!(
        out,
        "pub static STRUCTURE_SPAWN_OVERRIDES: &[StructureSpawnOverride] = &["
    );
    for (index, (structure, category, bounding, _)) in rows.iter().enumerate() {
        let _ = writeln!(
            out,
            "    // {structure} / {}",
            MOB_CATEGORY_ORDER[*category]
        );
        let _ = writeln!(
            out,
            "    StructureSpawnOverride {{ structure: {structure:?}, bounding: StructureSpawnOverrideBox::{bounding}, category: {category}, spawns: SPAWN_OVERRIDE_LIST_{index} }},"
        );
    }
    let _ = writeln!(out, "];");
    for (index, (_, _, _, entries)) in rows.iter().enumerate() {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "#[rustfmt::skip]\nconst SPAWN_OVERRIDE_LIST_{index}: &[MobSpawnerDef] = &["
        );
        for entry in entries {
            let _ = writeln!(out, "    {entry},");
        }
        let _ = writeln!(out, "];");
    }
    Ok(())
}

fn version_file(data: &VersionData) -> String {
    let version = &data.version;
    let mut out = String::new();
    let _ = writeln!(out, "/// 这份数据对应的游戏版本。");
    let _ = writeln!(out, "pub const GAME_VERSION: &str = {:?};", version.name);
    let _ = writeln!(out, "/// 这个版本的网络协议号。");
    let _ = writeln!(
        out,
        "pub const PROTOCOL_VERSION: i32 = {};",
        version.protocol
    );
    let _ = writeln!(out, "/// 这个版本的世界数据版本号。");
    let _ = writeln!(
        out,
        "pub const DATA_VERSION: i32 = {};",
        version.data_version
    );
    out
}

/// 官方的 `Heightmap.Types`。区块包按 `id` 排列，`id` 也是网络上的键。
fn heightmaps_file(data: &VersionData) -> Result<String, String> {
    check_heightmap_types(&data.heightmaps)?;

    let mut out = String::new();
    let _ = writeln!(out, "/// 一个高度图类型。");
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq)]");
    let _ = writeln!(out, "pub struct HeightmapType {{");
    let _ = writeln!(
        out,
        "    /// 官方的序列化名，比如 `MOTION_BLOCKING_NO_LEAVES`。"
    );
    let _ = writeln!(out, "    pub name: &'static str,");
    let _ = writeln!(out, "    /// 网络上的键，也是官方 `Types` 的声明顺序。");
    let _ = writeln!(out, "    pub id: i32,");
    let _ = writeln!(out, "    /// `sendToClient`：区块包带上这一种。");
    let _ = writeln!(out, "    pub send_to_client: bool,");
    let _ = writeln!(out, "    /// `keepAfterWorldgen`：区块里一直留着这一种。");
    let _ = writeln!(out, "    pub keep_after_worldgen: bool,");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);

    for type_ in &data.heightmaps {
        let _ = writeln!(out, "/// `{}`。", type_.name);
        let _ = writeln!(
            out,
            "pub const {}: HeightmapType = HeightmapType {{",
            constant_name(&type_.name)
        );
        let _ = writeln!(out, "    name: {:?},", type_.name);
        let _ = writeln!(out, "    id: {},", type_.id);
        let _ = writeln!(out, "    send_to_client: {},", type_.send_to_client);
        let _ = writeln!(
            out,
            "    keep_after_worldgen: {},",
            type_.keep_after_worldgen
        );
        let _ = writeln!(out, "}};");
        let _ = writeln!(out);
    }

    let constants: Vec<String> = data
        .heightmaps
        .iter()
        .map(|type_| constant_name(&type_.name))
        .collect();
    let _ = writeln!(out, "/// 全部类型，顺序和官方 `Types.values()` 相同。");
    let _ = writeln!(
        out,
        "pub static TYPES: &[HeightmapType] = &[{}];",
        constants.join(", ")
    );
    Ok(out)
}

/// `SlotRanges.SLOTS`：范围名到槽位编号，顺序和官方静态表一致。
fn slot_ranges_file(ranges: &[SlotRangeFact]) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// 槽位范围名到槽位编号，顺序与官方 `SlotRanges.SLOTS` 一致。"
    );
    let _ = writeln!(
        out,
        "/// Slot range names to slot ids, in official `SlotRanges.SLOTS` order."
    );
    let _ = writeln!(out, "pub static SLOT_RANGES: &[(&str, &[i32])] = &[");
    for range in ranges {
        let ids: Vec<String> = range.slots.iter().map(|id| id.to_string()).collect();
        let _ = writeln!(out, "    ({:?}, &[{}]),", range.name, ids.join(", "));
    }
    let _ = writeln!(out, "];");
    let _ = writeln!(out);
    let _ = writeln!(out, "/// 按名字查槽位范围，没找到返回 `None`。");
    let _ = writeln!(out, "/// Look up a slot range by name, or `None`.");
    let _ = writeln!(
        out,
        "pub fn slots_of(name: &str) -> Option<&'static [i32]> {{"
    );
    let _ = writeln!(
        out,
        "    SLOT_RANGES.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)"
    );
    let _ = writeln!(out, "}}");
    out
}

/// 生成的文件按下标取类型，所以 `id` 必须是从 0 开始连续的，名字也要唯一。
fn check_heightmap_types(types: &[HeightmapType]) -> Result<(), String> {
    if types.is_empty() {
        return Err("没有导出高度图类型".to_owned());
    }
    for (index, type_) in types.iter().enumerate() {
        if type_.id != index as i32 {
            return Err(format!(
                "高度图 {} 的 id 是 {}，应该是 {index}",
                type_.name, type_.id
            ));
        }
    }
    let mut names: Vec<&str> = types.iter().map(|type_| type_.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    if names.len() != types.len() {
        return Err("高度图类型的名字不唯一".to_owned());
    }
    Ok(())
}

/// 音效表：每个状态的 `SoundType`、`sound_event` 注册表和音符盒乐器。
fn sounds_file(data: &VersionData) -> Result<String, String> {
    let tables = &data.sound_tables;
    check_table_length(
        "STATE_SOUND_TYPE",
        &tables.state_types,
        data.block_states.total,
    )?;
    if tables.events.len() > usize::from(u16::MAX) {
        return Err(format!("音效事件有 {} 个，超出 u16", tables.events.len()));
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// `sound_event` 注册表的一项，下标就是网络上的 Holder ID。"
    );
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy)]");
    let _ = writeln!(out, "pub struct SoundEventDef {{");
    let _ = writeln!(out, "    pub name: &'static str,");
    let _ = writeln!(
        out,
        "    /// 固定传播范围，`None` 表示按音量算（16 或 16 × 音量）。"
    );
    let _ = writeln!(out, "    pub fixed_range: Option<f32>,");
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(out, "/// 全部音效事件，下标就是注册表 ID。");
    let _ = writeln!(out, "pub static SOUND_EVENTS: &[SoundEventDef] = &[");
    for event in &tables.events {
        let _ = writeln!(
            out,
            "    SoundEventDef {{ name: {:?}, fixed_range: {:?} }},",
            event.name, event.fixed_range
        );
    }
    let _ = writeln!(out, "];\n");

    let _ = writeln!(
        out,
        "/// 去重后的 `SoundType`，字段顺序和官方的构造参数一致。"
    );
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy)]");
    let _ = writeln!(out, "pub struct SoundTypeDef {{");
    let _ = writeln!(out, "    pub volume: f32,");
    let _ = writeln!(out, "    pub pitch: f32,");
    let _ = writeln!(out, "    pub break_sound: u16,");
    let _ = writeln!(out, "    pub step_sound: u16,");
    let _ = writeln!(out, "    pub place_sound: u16,");
    let _ = writeln!(out, "    pub hit_sound: u16,");
    let _ = writeln!(out, "    pub fall_sound: u16,");
    let _ = writeln!(out, "}}\n");
    let _ = writeln!(out, "/// 去重后的 `SoundType`。");
    let _ = writeln!(out, "pub static SOUND_TYPES: &[SoundTypeDef] = &[");
    for (volume, pitch, break_sound, step_sound, place_sound, hit_sound, fall_sound) in
        &tables.types
    {
        let _ = writeln!(
            out,
            "    SoundTypeDef {{ volume: {volume:?}, pitch: {pitch:?}, break_sound: {break_sound}, step_sound: {step_sound}, place_sound: {place_sound}, hit_sound: {hit_sound}, fall_sound: {fall_sound} }},"
        );
    }
    let _ = writeln!(out, "];\n");
    write_state_table(
        &mut out,
        "每个状态的 `getSoundType` 在 [`SOUND_TYPES`] 里的下标。第 0 项对应空音效，空音效不存在。",
        "STATE_SOUND_TYPE",
        "u16",
        &tables.state_types,
    );

    let _ = writeln!(
        out,
        "/// 音符盒乐器，顺序和 `NoteBlockInstrument` 的枚举序号一致。"
    );
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy)]");
    let _ = writeln!(out, "pub struct NoteBlockInstrumentDef {{");
    let _ = writeln!(out, "    pub name: &'static str,");
    let _ = writeln!(out, "    /// 乐器声音的 `sound_event` 注册表 ID。");
    let _ = writeln!(out, "    pub sound: u16,");
    let _ = writeln!(out, "    /// 基础乐器，音符改变音高。");
    let _ = writeln!(out, "    pub tunable: bool,");
    let _ = writeln!(
        out,
        "    /// 自定义头颅，声音由方块实体决定，这里只是默认值。"
    );
    let _ = writeln!(out, "    pub custom_sound: bool,");
    let _ = writeln!(out, "}}\n");
    let _ = writeln!(out, "/// 音符盒乐器。");
    let _ = writeln!(
        out,
        "pub static NOTE_BLOCK_INSTRUMENTS: &[NoteBlockInstrumentDef] = &["
    );
    for instrument in &tables.instruments {
        let _ = writeln!(
            out,
            "    NoteBlockInstrumentDef {{ name: {:?}, sound: {}, tunable: {}, custom_sound: {} }},",
            instrument.name, instrument.sound, instrument.tunable, instrument.custom_sound
        );
    }
    let _ = writeln!(out, "];\n");

    let _ = writeln!(
        out,
        "/// 按名字找音符盒乐器，名字是方块状态里 `instrument` 属性的值。"
    );
    let _ = writeln!(
        out,
        "pub fn note_block_instrument(name: &str) -> Option<&'static NoteBlockInstrumentDef> {{"
    );
    let _ = writeln!(
        out,
        "    NOTE_BLOCK_INSTRUMENTS.iter().find(|instrument| instrument.name == name)"
    );
    let _ = writeln!(out, "}}\n");

    let mut sorted: Vec<(&str, usize)> = tables
        .events
        .iter()
        .enumerate()
        .map(|(id, event)| (event.name.as_str(), id))
        .collect();
    sorted.sort_unstable_by_key(|(name, _)| *name);
    if let Some(pair) = sorted.windows(2).find(|pair| pair[0].0 == pair[1].0) {
        return Err(format!("音效事件名字重复：{}", pair[0].0));
    }
    let _ = writeln!(
        out,
        "/// `sound_event` 按名字排序，供 [`sound_event`] 二分查找。"
    );
    let _ = writeln!(out, "static SOUND_EVENT_IDS: &[(&str, u16)] = &[");
    for row in sorted.chunks(4) {
        let row: Vec<String> = row
            .iter()
            .map(|(name, id)| format!("({name:?}, {id})"))
            .collect();
        let _ = writeln!(out, "    {},", row.join(", "));
    }
    let _ = writeln!(out, "];\n");
    let _ = writeln!(
        out,
        "/// 按注册表名字找音效事件 ID。名字写错说明和官方版本不一致。"
    );
    let _ = writeln!(out, "pub fn sound_event(name: &str) -> u16 {{");
    let _ = writeln!(out, "    let index = SOUND_EVENT_IDS");
    let _ = writeln!(
        out,
        "        .binary_search_by(|(sound, _)| (*sound).cmp(name))"
    );
    let _ = writeln!(
        out,
        "        .unwrap_or_else(|_| panic!(\"未知的音效事件：{{name}}\"));"
    );
    let _ = writeln!(out, "    SOUND_EVENT_IDS[index].1");
    let _ = writeln!(out, "}}\n");

    write_jukebox_songs(&mut out, data)?;

    let _ = writeln!(
        out,
        "/// 声音来源的序号和名字，序号就是网络上 `writeEnum` 写的值。"
    );
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq)]");
    let _ = writeln!(out, "pub struct SoundSource(u8);\n");
    let _ = writeln!(out, "impl SoundSource {{");
    let _ = writeln!(out, "    pub const fn id(self) -> u8 {{");
    let _ = writeln!(out, "        self.0");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    /// 序号就是官方 `SoundSource.ordinal()`。");
    let _ = writeln!(
        out,
        "    /// The number is official `SoundSource.ordinal()`."
    );
    let _ = writeln!(out, "    pub const fn from_id(id: u8) -> Self {{");
    let _ = writeln!(out, "        Self(id)");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}\n");
    for (id, name) in tables.sources.iter().enumerate() {
        let constant = match name.as_str() {
            "block" | "record" | "player" => format!("{}S", name.to_uppercase()),
            other => other.to_uppercase(),
        };
        let _ = writeln!(out, "/// `{name}`。");
        let _ = writeln!(
            out,
            "pub const {constant}: SoundSource = SoundSource({id});"
        );
    }
    Ok(out)
}

/// 带 `jukebox_playable` 组件的物品 → `jukebox_song` 注册表 ID。
///
/// 唱片放进唱片机时 `JukeboxSongPlayer.play` 用这个 ID 发 1010 的等级事件。
fn write_jukebox_songs(out: &mut String, data: &VersionData) -> Result<(), String> {
    let songs = registry_entries(data, JUKEBOX_SONG_REGISTRY)
        .ok_or_else(|| format!("没有 {JUKEBOX_SONG_REGISTRY} 注册表"))?;
    if songs.is_empty() {
        return Err(format!("{JUKEBOX_SONG_REGISTRY} 是空的"));
    }
    let mut rows: Vec<(i32, i32)> = Vec::new();
    for (item_id, item) in data.items.iter().enumerate() {
        let Some(song) = &item.jukebox_song else {
            continue;
        };
        let song_id = songs
            .iter()
            .position(|candidate| candidate == song)
            .ok_or_else(|| format!("{} 的 jukebox_playable 指向不存在的歌典 {song}", item.name))?;
        rows.push((item_id as i32, song_id as i32));
    }

    let _ = writeln!(
        out,
        "/// 带 `jukebox_playable` 组件的物品 → `jukebox_song` 注册表 ID，按物品 ID 排序。"
    );
    let _ = writeln!(out, "static JUKEBOX_SONGS: &[(i32, i32)] = &[");
    for row in rows.chunks(4) {
        let row: Vec<String> = row
            .iter()
            .map(|(item, song)| format!("({item}, {song})"))
            .collect();
        let _ = writeln!(out, "    {},", row.join(", "));
    }
    let _ = writeln!(out, "];\n");
    let _ = writeln!(
        out,
        "/// 物品带着的歌典 ID，没有 `jukebox_playable` 组件时是 `None`。"
    );
    let _ = writeln!(out, "pub fn jukebox_song(item: i32) -> Option<i32> {{");
    let _ = writeln!(out, "    JUKEBOX_SONGS");
    let _ = writeln!(
        out,
        "        .binary_search_by_key(&item, |&(item, _)| item)"
    );
    let _ = writeln!(out, "        .ok()");
    let _ = writeln!(out, "        .map(|index| JUKEBOX_SONGS[index].1)");
    let _ = writeln!(out, "}}\n");
    Ok(())
}

/// `minecraft:level_chunk_with_light` → `LEVEL_CHUNK_WITH_LIGHT`。
fn constant_name(identifier: &str) -> String {
    let path = identifier.strip_prefix("minecraft:").unwrap_or(identifier);
    // `brigadier:bool` 这类参数类型带别的命名空间，冒号也要换成下划线。
    //
    // Argument types such as `brigadier:bool` keep another namespace, so the colon
    // becomes an underscore too.
    path.replace(['/', '.', '-', ':'], "_").to_uppercase()
}

fn packets_file(packets: &BTreeMap<String, PacketReport>) -> String {
    let mut out = String::new();
    for (state, directions) in packets {
        let _ = writeln!(out, "pub mod {state} {{");
        for (direction, packets) in directions {
            let _ = writeln!(out, "    pub mod {direction} {{");
            for (name, packet) in packets {
                let _ = writeln!(
                    out,
                    "        pub const {}: i32 = {};",
                    constant_name(name),
                    packet.protocol_id
                );
            }
            let _ = writeln!(out, "    }}");
        }
        let _ = writeln!(out, "}}\n");
    }
    out
}

fn blocks_file(data: &VersionData) -> Result<String, String> {
    let states = &data.block_states;
    check_state_ids(&data.blocks, states.total)?;
    check_properties(&data.blocks)?;
    let block_tags = tag_indexes(&data.tags, BLOCK_REGISTRY)?;

    let mut out = String::new();
    let _ = writeln!(
        out,
        "use crate::{{Block, BlockClass, BlockField, BlockOffset, FieldValue, PropertyDef, PropertyKind, PushReaction}};"
    );
    let _ = writeln!(out, "use crate::tags::block_tags;\n");
    let _ = writeln!(out, "/// 方块状态的总数，决定了全局调色板的位数。");
    let _ = writeln!(out, "pub const TOTAL_STATES: u32 = {};\n", states.total);
    let _ = writeln!(out, "/// 各方块默认状态的 ID。");
    for (name, id) in &states.defaults {
        let _ = writeln!(out, "pub const {}: u32 = {id};", constant_name(name));
    }

    let mut properties = SharedLists::new("PROPERTIES", "&[PropertyDef]");
    let mut fields = SharedLists::new("FIELDS", "&[BlockField]");
    let mut table = String::new();
    for block in &data.blocks {
        let _ = writeln!(
            table,
            "    Block {{ name: {:?}, first_state: {}, default_state: {}, item: {}, has_collision: {}, has_fluid: {}, two_blocks: {}, push_reaction: PushReaction::{}, unbreakable: {}, block_entity_type: {:?}, class: BlockClass::{}, properties: {}, fields: {}, instrument: {:?}, offset: {}, dynamic_shape: {}, destroy_time: {:?}, requires_correct_tool_for_drops: {}, pickup_sound: {:?}, speed_factor: {}, bounce_restitution: {}, explosion_resistance: {} }},",
            block.name,
            block.states[0],
            block.default_state,
            block.item,
            block.has_collision,
            block.has_fluid,
            block.two_blocks,
            push_reaction(&block.push_reaction)?,
            block.unbreakable,
            block.block_entity_type,
            block.class,
            properties.name_of(property_list(&block.properties)),
            fields.name_of(field_list(&block.fields, &block_tags)?),
            block.instrument,
            offset_literal(block),
            block.dynamic_shape,
            block.destroy_time,
            block.requires_correct_tool_for_drops,
            block.pickup_sound,
            float_literal(block.speed_factor),
            float_literal(block.bounce_restitution),
            float_literal(block.explosion_resistance),
        );
    }

    out.push('\n');
    out.push_str(&properties.definitions());
    out.push_str(&fields.definitions());
    let _ = writeln!(out, "\n/// 全部方块，下标就是注册表 ID。");
    let _ = writeln!(out, "pub const BLOCKS: &[Block] = &[");
    out.push_str(&table);
    let _ = writeln!(out, "];");
    Ok(out)
}

/// 很多方块的属性和字段完全相同，相同的列表只写一次。
struct SharedLists {
    prefix: &'static str,
    type_name: &'static str,
    /// 列表的源码 → 它的编号。
    known: BTreeMap<String, usize>,
    ordered: Vec<String>,
}

impl SharedLists {
    fn new(prefix: &'static str, type_name: &'static str) -> Self {
        Self {
            prefix,
            type_name,
            known: BTreeMap::new(),
            ordered: Vec::new(),
        }
    }

    fn name_of(&mut self, list: String) -> String {
        let next = self.ordered.len();
        let index = *self.known.entry(list.clone()).or_insert(next);
        if index == next {
            self.ordered.push(list);
        }
        format!("{}_{index}", self.prefix)
    }

    fn definitions(&self) -> String {
        let mut out = String::new();
        for (index, list) in self.ordered.iter().enumerate() {
            let _ = writeln!(
                out,
                "const {}_{index}: {} = {list};",
                self.prefix, self.type_name
            );
        }
        out
    }
}

fn property_list(properties: &[Property]) -> String {
    let items: Vec<String> = properties
        .iter()
        .map(|property| {
            let kind = match &property.kind {
                PropertyKind::Integer { min, max } => {
                    format!("PropertyKind::Integer {{ min: {min}, max: {max} }}")
                }
                PropertyKind::Boolean => "PropertyKind::Boolean".to_owned(),
                PropertyKind::Enum { ordinals } => {
                    format!("PropertyKind::Enum {{ ordinals: &{ordinals:?} }}")
                }
            };
            format!(
                "PropertyDef {{ name: {:?}, values: &{:?}, kind: {kind} }}",
                property.name, property.values
            )
        })
        .collect();
    format!("&[{}]", items.join(", "))
}

fn field_list(fields: &[BlockField], block_tags: &TagIndexes) -> Result<String, String> {
    let items = fields
        .iter()
        .map(|field| {
            Ok(format!(
                "BlockField {{ name: {:?}, value: {} }}",
                field.name,
                field_value(&field.value, block_tags)?
            ))
        })
        .collect::<Result<Vec<String>, String>>()?;
    Ok(format!("&[{}]", items.join(", ")))
}

fn field_value(value: &FieldValue, block_tags: &TagIndexes) -> Result<String, String> {
    Ok(match value {
        FieldValue::Bool(value) => format!("FieldValue::Bool({value})"),
        FieldValue::Int(value) => format!("FieldValue::Int({value})"),
        FieldValue::Float(value) => format!("FieldValue::Float({value:?})"),
        FieldValue::Double(value) => format!("FieldValue::Double({value:?})"),
        FieldValue::Block(value) => format!("FieldValue::Block({value})"),
        FieldValue::State(value) => format!("FieldValue::State({value})"),
        FieldValue::Item(value) => format!("FieldValue::Item({value})"),
        FieldValue::Direction(value) => format!("FieldValue::Direction({value})"),
        FieldValue::Name(value) => format!("FieldValue::Name({value:?})"),
        FieldValue::Tag(name) => {
            if !block_tags.contains_key(name.as_str()) {
                return Err(format!("字段引用了不存在的方块标签 {name}"));
            }
            format!("FieldValue::Tag(block_tags::{})", constant_name(name))
        }
    })
}

/// 官方 `PushReaction` 的名字，小写换成 Rust 的常量名。官方加了新的值时这里要跟着加。
fn push_reaction(name: &str) -> Result<&'static str, String> {
    match name {
        "push_pull" => Ok("PushPull"),
        "push" => Ok("Push"),
        "popped" => Ok("Popped"),
        "immoveable" => Ok("Immoveable"),
        "ignore_entity" => Ok("IgnoreEntity"),
        other => Err(format!("未知的 PushReaction {other}")),
    }
}

fn offset_literal(block: &Block) -> String {
    block.offset.map_or_else(
        || "None".to_owned(),
        |offset| {
            format!(
                "Some(BlockOffset {{ vertical: {}, max_horizontal: {:?}, max_vertical: {:?}, moves_shape: {} }})",
                offset.vertical, offset.max_horizontal, offset.max_vertical, offset.moves_shape
            )
        },
    )
}

/// `BlockState` 的取值和改值靠这条规律：状态数就是属性取值数的乘积。
/// `Extractor.java` 校验了逐个状态的取值，这里再确认数量，防止两边的表对不上。
fn check_properties(blocks: &[Block]) -> Result<(), String> {
    for block in blocks {
        let product: usize = block
            .properties
            .iter()
            .map(|property| property.values.len())
            .product();
        if product != block.states.len() {
            return Err(format!(
                "{} 有 {} 个状态，属性的笛卡尔积是 {product}",
                block.name,
                block.states.len()
            ));
        }
        for property in &block.properties {
            check_property_kind(&block.name, property)?;
        }
    }
    Ok(())
}

/// 属性的取值列表要和官方类型对得上：整数是连续的 `min..=max`，布尔是 `[true, false]`，
/// 枚举的序号和取值一一对应。区间匹配靠的就是这些类型和顺序。
fn check_property_kind(block: &str, property: &Property) -> Result<(), String> {
    match &property.kind {
        PropertyKind::Integer { min, max } => {
            let parsed = property
                .values
                .iter()
                .map(|value| {
                    value.parse::<i32>().map_err(|_| {
                        format!(
                            "{block} 的属性 {} 是 IntegerProperty，却有不是整数的取值 {value}",
                            property.name
                        )
                    })
                })
                .collect::<Result<Vec<i32>, String>>()?;
            if parsed != (*min..=*max).collect::<Vec<i32>>() {
                return Err(format!(
                    "{block} 的属性 {} 是 IntegerProperty {min}..={max}，取值列表却是 {:?}",
                    property.name, property.values
                ));
            }
        }
        PropertyKind::Boolean => {
            if property.values != ["true", "false"] {
                return Err(format!(
                    "{block} 的属性 {} 是 BooleanProperty，取值列表却是 {:?}",
                    property.name, property.values
                ));
            }
        }
        PropertyKind::Enum { ordinals } => {
            let mut distinct = ordinals.clone();
            distinct.sort_unstable();
            distinct.dedup();
            if ordinals.len() != property.values.len() || distinct.len() != ordinals.len() {
                return Err(format!(
                    "{block} 的属性 {} 的枚举序号 {ordinals:?} 和取值列表 {:?} 对不上",
                    property.name, property.values
                ));
            }
        }
    }
    Ok(())
}

fn block_classes_file(data: &VersionData) -> String {
    let classes: BTreeMap<&str, &[String]> = data
        .blocks
        .iter()
        .map(|block| (block.class.as_str(), block.ancestors.as_slice()))
        .collect();
    let ancestors: BTreeSet<&str> = classes
        .values()
        .flat_map(|names| names.iter().map(String::as_str))
        .collect();

    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// 方块的官方类名。行为按它分派，新版本多一个类时分派表编译失败。"
    );
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]");
    let _ = writeln!(out, "pub enum BlockClass {{");
    for class in classes.keys() {
        let _ = writeln!(out, "    {class},");
    }
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "/// 官方的类和方块包里的接口，也就是 `instanceof` 能写的名字，不含 `Block` 自己。"
    );
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]");
    let _ = writeln!(out, "pub enum BlockAncestor {{");
    for ancestor in &ancestors {
        let _ = writeln!(out, "    {ancestor},");
    }
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(out, "impl BlockClass {{");
    let _ = writeln!(out, "    /// 这个类、它的父类和实现的接口。");
    let _ = writeln!(
        out,
        "    pub const fn ancestors(self) -> &'static [BlockAncestor] {{"
    );
    let _ = writeln!(out, "        match self {{");
    for (class, names) in &classes {
        let list: Vec<String> = names
            .iter()
            .map(|name| format!("BlockAncestor::{name}"))
            .collect();
        let _ = writeln!(out, "            Self::{class} => &[{}],", list.join(", "));
    }
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    out
}

fn block_maps_file(data: &VersionData) -> String {
    let maps = &data.block_maps;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// `FlowerPotBlock.POTTED_BY_CONTENT`：内容 → 花盆，都是方块 ID。"
    );
    let _ = writeln!(
        out,
        "pub const FLOWER_POTS: &[(i32, i32)] = &{:?};\n",
        maps.flower_pots
    );
    let _ = writeln!(
        out,
        "/// `CandleCakeBlock.BY_CANDLE`：蜡烛 → 蜡烛蛋糕，都是方块 ID。"
    );
    let _ = writeln!(
        out,
        "pub const CANDLE_CAKES: &[(i32, i32)] = &{:?};\n",
        maps.candle_cakes
    );
    let _ = writeln!(
        out,
        "/// `WeatheringCopper.NEXT_BY_BLOCK`：氧化前 → 氧化后，都是方块 ID。"
    );
    let _ = writeln!(
        out,
        "pub const WEATHERING: &[(i32, i32)] = &{:?};\n",
        maps.weathering
    );
    let _ = writeln!(
        out,
        "/// `HoneycombItem.WAXABLES`：涂蜡前 → 涂蜡后，都是方块 ID。"
    );
    let _ = writeln!(
        out,
        "pub const WAXABLES: &[(i32, i32)] = &{:?};\n",
        maps.waxables
    );
    let _ = writeln!(
        out,
        "/// `FireBlock` 的两张表：方块 ID、`igniteOdds`、`burnOdds`。"
    );
    let _ = writeln!(
        out,
        "pub const FIRE_ODDS: &[(i32, i32, i32)] = &{:?};\n",
        maps.fire_odds
    );
    let _ = writeln!(
        out,
        "/// `ignitedByLava` 的方块 ID，升序。岩浆的随机刻只点燃旁边的这些方块。"
    );
    let _ = writeln!(
        out,
        "pub const IGNITED_BY_LAVA: &[i32] = &{:?};\n",
        maps.ignited_by_lava
    );
    let _ = writeln!(
        out,
        "/// `RecipePropertySet.CAMPFIRE_INPUT`：能放上营火的物品 ID。"
    );
    let _ = writeln!(
        out,
        "pub const CAMPFIRE_INPUTS: &[i32] = &{:?};",
        maps.campfire_inputs
    );
    out
}

fn block_transformers_file(data: &VersionData) -> Result<String, String> {
    let block_tags = tag_indexes(&data.tags, BLOCK_REGISTRY)?;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "use crate::{{BlockPredicate, BlockTransform, BlockTransformer, StateProvider, StateRule}};"
    );
    let _ = writeln!(out, "use crate::tags::block_tags;");
    for transformer in &data.block_transformers {
        let _ = writeln!(out, "\n/// `{}`。", transformer.name);
        let _ = writeln!(
            out,
            "pub static {}: BlockTransformer = BlockTransformer {{",
            constant_name(&transformer.name)
        );
        let _ = writeln!(out, "    name: {:?},", transformer.name);
        let _ = writeln!(out, "    transforms: &[");
        for transform in &transformer.transforms {
            let sound = match transform.sound {
                Some(id) => format!("Some({id})"),
                None => "None".to_owned(),
            };
            let _ = writeln!(
                out,
                "        BlockTransform {{ provider: {}, disallowed_faces: &{:?}, update_from_neighbors: {}, sound: {}, particle: {}, copper_chest: {}, consume_on_use: {}, item_damage_per_use: {} }},",
                state_provider(&transform.provider, data, &block_tags)?,
                transform.disallowed_faces,
                transform.update_from_neighbors,
                sound,
                transform.particle,
                transform.copper_chest,
                transform.consume_on_use,
                transform.item_damage_per_use
            );
        }
        let _ = writeln!(out, "    ],");
        let _ = writeln!(out, "}};");
    }
    Ok(out)
}

const ENCHANTMENT_REGISTRY: &str = "minecraft:enchantment";

/// `Enchantment.modifyDurabilityChange` 用的 `minecraft:item_damage` 效果。
fn item_damage_file(data: &VersionData) -> Result<String, String> {
    let item_tags = tag_indexes(&data.tags, ITEM_REGISTRY)?;
    let enchantments = registry_entries(data, ENCHANTMENT_REGISTRY)
        .ok_or_else(|| format!("没有注册表 {ENCHANTMENT_REGISTRY}"))?;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// 带 `minecraft:item_damage` 效果的附魔。顺序是附魔名字的字典序，查找按注册表 ID。"
    );
    let _ = writeln!(out, "pub static ITEM_DAMAGE: &[ItemDamageEnchantment] = &[");
    for enchantment in &data.item_damage_enchantments {
        let id = registry_id(enchantments, &enchantment.name)?;
        let _ = writeln!(out, "    ItemDamageEnchantment {{");
        let _ = writeln!(out, "        enchantment: {id},");
        let _ = writeln!(out, "        effects: &[");
        for effect in &enchantment.effects {
            let _ = writeln!(out, "            ItemDamageEffect {{");
            let _ = writeln!(
                out,
                "                effect: {},",
                value_effect(&effect.effect)?
            );
            let requirement = match &effect.requirements {
                None => "None".to_owned(),
                Some(condition) => {
                    format!("Some({})", tool_match(condition, data, &item_tags)?)
                }
            };
            let _ = writeln!(out, "                requirement: {requirement},");
            let _ = writeln!(out, "            }},");
        }
        let _ = writeln!(out, "        ],");
        let _ = writeln!(out, "    }},");
    }
    let _ = writeln!(out, "];");
    let mut header = "use crate::{\n    ItemDamageEffect, ItemDamageEnchantment, LevelBasedValue, ToolMatch, ValueEffect,\n};\nuse crate::tags::item_tags;\n".to_owned();
    if out.contains("items::") {
        header.push_str("use crate::items;\n");
    }
    header.push('\n');
    header.push_str(&out);
    Ok(header)
}

/// `EnchantmentHelper.getDamageProtection` / `isImmuneToDamage` 用的
/// `minecraft:damage_protection` 和 `minecraft:damage_immunity` 效果，连同附魔的 `slots`。
///
/// The `minecraft:damage_protection` and `minecraft:damage_immunity` effects read by
/// `EnchantmentHelper.getDamageProtection` / `isImmuneToDamage`, with each enchantment's
/// `slots`.
fn damage_enchantments_file(data: &VersionData) -> Result<String, String> {
    let enchantments = registry_entries(data, ENCHANTMENT_REGISTRY)
        .ok_or_else(|| format!("没有注册表 {ENCHANTMENT_REGISTRY}"))?;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// 带 `minecraft:damage_protection` 或 `minecraft:damage_immunity` 效果的附魔。顺序是附魔名字的"
    );
    let _ = writeln!(out, "/// 字典序，查找按注册表 ID。");
    let _ = writeln!(
        out,
        "pub static DAMAGE_ENCHANTMENTS: &[DamageEnchantment] = &["
    );
    for enchantment in &data.damage_enchantments {
        let id = registry_id(enchantments, &enchantment.name)?;
        let slots = enchantment
            .slots
            .iter()
            .map(String::as_str)
            .map(equipment_slot_group_id)
            .collect::<Result<Vec<_>, _>>()?;
        let _ = writeln!(out, "    DamageEnchantment {{");
        let _ = writeln!(out, "        enchantment: {id},");
        let _ = writeln!(out, "        slots: &{slots:?},");
        if enchantment.protection.is_empty() {
            let _ = writeln!(out, "        protection: &[],");
        } else {
            let _ = writeln!(out, "        protection: &[");
        }
        for effect in &enchantment.protection {
            // 受伤结算不带随机源往下传；数据里出现会取随机数的效果时生成器停下来。
            // Damage resolution passes no random source down; stop if the data ever needs one.
            if value_effect_draws(&effect.effect) {
                return Err(format!(
                    "{} 的 damage_protection 用了 remove_binomial，受伤结算不支持",
                    enchantment.name
                ));
            }
            let _ = writeln!(out, "            DamageProtectionEffect {{");
            let _ = writeln!(
                out,
                "                effect: {},",
                value_effect(&effect.effect)?
            );
            let requirement = match &effect.requirements {
                None => "None".to_owned(),
                Some(condition) => format!("Some({})", damage_condition(condition)),
            };
            let _ = writeln!(out, "                requirement: {requirement},");
            let _ = writeln!(out, "            }},");
        }
        if !enchantment.protection.is_empty() {
            let _ = writeln!(out, "        ],");
        }
        if enchantment.immunity.is_empty() {
            let _ = writeln!(out, "        immunity: &[],");
        } else {
            let _ = writeln!(out, "        immunity: &[");
            for effect in &enchantment.immunity {
                let requirement = match &effect.requirements {
                    None => "None".to_owned(),
                    Some(condition) => format!("Some({})", damage_condition(condition)),
                };
                let _ = writeln!(out, "            {requirement},");
            }
            let _ = writeln!(out, "        ],");
        }
        let _ = writeln!(out, "    }},");
    }
    let _ = writeln!(out, "];");
    let mut header =
        "use crate::{\n    DamageCondition, DamageEnchantment, DamageProtectionEffect, LevelBasedValue, ValueEffect,\n};\n\n"
            .to_owned();
    header.push_str(&out);
    Ok(header)
}

/// `EnchantmentHelper.doPostAttackEffects` 用的 `minecraft:post_attack` 效果，连同附魔的 `slots`。
///
/// 被打者一侧（`enchanted == victim`）的效果由运行时逐条解释，所以只放行 `all_of`、
/// `damage_entity`、`change_item_damage`，条件只放行 `random_chance` 配 `enchantment_level`，
/// `affected` 只放行 `attacker`；别的形状让生成器停下来。攻击者一侧的效果各有专门实现，
/// 这里只记类型名。
///
/// The `minecraft:post_attack` effects read by `EnchantmentHelper.doPostAttackEffects`, with
/// each enchantment's `slots`. Victim-side effects (`enchanted == victim`) are interpreted entry
/// by entry at runtime, so only `all_of`, `damage_entity` and `change_item_damage` get through,
/// with `random_chance` over `enchantment_level` as the only condition and `attacker` as the
/// only `affected`; any other shape stops the generator. Attacker-side effects have dedicated
/// implementations and only keep their type names.
fn post_attack_file(data: &VersionData) -> Result<String, String> {
    let enchantments = registry_entries(data, ENCHANTMENT_REGISTRY)
        .ok_or_else(|| format!("没有注册表 {ENCHANTMENT_REGISTRY}"))?;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// 带 `minecraft:post_attack` 效果的附魔。顺序是附魔名字的字典序，查找按注册表 ID。"
    );
    let _ = writeln!(out, "pub static POST_ATTACK: &[PostAttackEnchantment] = &[");
    for enchantment in &data.post_attack_enchantments {
        let id = registry_id(enchantments, &enchantment.name)?;
        let slots = enchantment
            .slots
            .iter()
            .map(String::as_str)
            .map(equipment_slot_group_id)
            .collect::<Result<Vec<_>, _>>()?;
        let _ = writeln!(out, "    PostAttackEnchantment {{");
        let _ = writeln!(out, "        enchantment: {id},");
        let _ = writeln!(out, "        slots: &{slots:?},");
        let _ = writeln!(out, "        effects: &[");
        for effect in &enchantment.effects {
            let entry = post_attack_effect(effect)
                .map_err(|error| format!("{} 的 post_attack：{error}", enchantment.name))?;
            let _ = writeln!(out, "{entry}");
        }
        let _ = writeln!(out, "        ],");
        let _ = writeln!(out, "    }},");
    }
    let _ = writeln!(out, "];");
    let mut header = "use crate::{\n    EnchantmentTarget, EntityEffect, LevelBasedValue, PostAttackCondition, PostAttackEffect,\n    PostAttackEnchantment,\n};\n\n".to_owned();
    header.push_str(&out);
    Ok(header)
}

/// 一条 `TargetedConditionalEffect<EnchantmentEntityEffect>`。
///
/// One `TargetedConditionalEffect<EnchantmentEntityEffect>`.
fn post_attack_effect(effect: &PostAttackEffectJson) -> Result<String, String> {
    let enchanted = enchantment_target(&effect.enchanted)?;
    let affected = enchantment_target(&effect.affected)?;
    let victim_side = effect.enchanted == "victim";
    if victim_side && effect.affected != "attacker" {
        return Err(format!(
            "被打者一侧的 affected 是 {}，运行时只解释 attacker",
            effect.affected
        ));
    }
    let body = entity_effect(&effect.effect, victim_side)?;
    let requirement = match &effect.requirements {
        None => "None".to_owned(),
        Some(_) if !victim_side => "Some(PostAttackCondition::Dedicated)".to_owned(),
        Some(condition) => format!("Some({})", post_attack_condition(condition)?),
    };
    Ok(format!(
        "            PostAttackEffect {{\n                enchanted: {enchanted},\n                affected: {affected},\n                effect: {body},\n                requirement: {requirement},\n            }},"
    ))
}

/// `EnchantmentTarget` 的序列化名。
///
/// An `EnchantmentTarget` serialised name.
fn enchantment_target(name: &str) -> Result<&'static str, String> {
    Ok(match name {
        "attacker" => "EnchantmentTarget::Attacker",
        "damaging_entity" => "EnchantmentTarget::DamagingEntity",
        "victim" => "EnchantmentTarget::Victim",
        other => return Err(format!("不认识的 EnchantmentTarget {other}")),
    })
}

/// `EnchantmentEntityEffect`。`interpreted` 为真时（被打者一侧）只放行运行时解释得了的类型。
///
/// An `EnchantmentEntityEffect`. With `interpreted` (the victim side) only the types the
/// runtime interprets get through.
fn entity_effect(effect: &serde_json::Value, interpreted: bool) -> Result<String, String> {
    let object = effect
        .as_object()
        .ok_or_else(|| format!("效果不是对象：{effect}"))?;
    let kind = object
        .get("type")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| format!("效果没有 type：{effect}"))?;
    let expect_keys = |keys: &[&str]| -> Result<(), String> {
        match object.keys().find(|key| !keys.contains(&key.as_str())) {
            Some(key) => Err(format!("{kind} 多了字段 {key}")),
            None => Ok(()),
        }
    };
    let field = |name: &str| -> Result<&serde_json::Value, String> {
        object
            .get(name)
            .ok_or_else(|| format!("{kind} 缺字段 {name}"))
    };
    Ok(match kind {
        "minecraft:all_of" => {
            expect_keys(&["type", "effects"])?;
            let parts = field("effects")?
                .as_array()
                .ok_or_else(|| "all_of 的 effects 不是数组".to_owned())?
                .iter()
                .map(|part| entity_effect(part, interpreted))
                .collect::<Result<Vec<_>, _>>()?;
            format!("EntityEffect::AllOf(&[{}])", parts.join(", "))
        }
        _ if !interpreted => format!("EntityEffect::Dedicated({kind:?})"),
        "minecraft:damage_entity" => {
            expect_keys(&["type", "damage_type", "min_damage", "max_damage"])?;
            let damage_type = field("damage_type")?
                .as_str()
                .ok_or_else(|| "damage_type 不是字符串".to_owned())?;
            format!(
                "EntityEffect::DamageEntity {{ damage_type: {damage_type:?}, min_damage: {}, max_damage: {} }}",
                level_value_of(field("min_damage")?)?,
                level_value_of(field("max_damage")?)?
            )
        }
        "minecraft:change_item_damage" => {
            expect_keys(&["type", "amount"])?;
            format!(
                "EntityEffect::ChangeItemDamage {{ amount: {} }}",
                level_value_of(field("amount")?)?
            )
        }
        other => return Err(format!("被打者一侧的效果 {other} 运行时不解释")),
    })
}

/// 被打者一侧的条件：只认 `random_chance`，几率是 `enchantment_level`。
///
/// A victim-side condition: only `random_chance` with an `enchantment_level` chance.
fn post_attack_condition(condition: &serde_json::Value) -> Result<String, String> {
    let kind = condition.get("type").and_then(serde_json::Value::as_str);
    if kind != Some("minecraft:random_chance")
        || condition.as_object().map(serde_json::Map::len) != Some(2)
    {
        return Err(format!("被打者一侧的条件运行时不解释：{condition}"));
    }
    let chance = condition
        .get("chance")
        .ok_or_else(|| "random_chance 缺 chance".to_owned())?;
    if chance.get("type").and_then(serde_json::Value::as_str) != Some("minecraft:enchantment_level")
        || chance.as_object().map(serde_json::Map::len) != Some(2)
    {
        return Err(format!("random_chance 的几率运行时不解释：{chance}"));
    }
    let amount = chance
        .get("amount")
        .ok_or_else(|| "enchantment_level 缺 amount".to_owned())?;
    Ok(format!(
        "PostAttackCondition::RandomChance({})",
        level_value_of(amount)?
    ))
}

/// 原样 JSON 里的 `LevelBasedValue`。
///
/// A `LevelBasedValue` from raw JSON.
fn level_value_of(value: &serde_json::Value) -> Result<String, String> {
    let parsed: LevelValueJson = serde_json::from_value(value.clone())
        .map_err(|error| format!("LevelBasedValue 解不开（{error}）：{value}"))?;
    level_value(&parsed)
}

/// `EquipmentSlotGroup` 的序列化名换成 ID（`ByIdMap` 用的那个）。
///
/// An `EquipmentSlotGroup` serialised name to its id (the one `ByIdMap` uses).
fn equipment_slot_group_id(name: &str) -> Result<i32, String> {
    const GROUPS: [&str; 11] = [
        "any", "mainhand", "offhand", "hand", "feet", "legs", "chest", "head", "armor", "body",
        "saddle",
    ];
    GROUPS
        .iter()
        .position(|group| *group == name)
        .map(|id| id as i32)
        .ok_or_else(|| format!("不认识的槽位组 {name}"))
}

/// 这个效果会不会取随机数（只有 `remove_binomial` 会）。
///
/// Whether this effect draws from the random source (only `remove_binomial` does).
fn value_effect_draws(effect: &ValueEffectJson) -> bool {
    match effect {
        ValueEffectJson::RemoveBinomial { .. } => true,
        ValueEffectJson::AllOf { effects } => effects.iter().any(value_effect_draws),
        _ => false,
    }
}

fn damage_condition(condition: &DamageConditionJson) -> String {
    match condition {
        DamageConditionJson::AllOf { terms } => format!(
            "DamageCondition::AllOf(&[{}])",
            terms
                .iter()
                .map(damage_condition)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        DamageConditionJson::AnyOf { terms } => format!(
            "DamageCondition::AnyOf(&[{}])",
            terms
                .iter()
                .map(damage_condition)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        DamageConditionJson::Inverted { term } => {
            format!("DamageCondition::Inverted(&{})", damage_condition(term))
        }
        DamageConditionJson::DamageSourceProperties { predicate } => {
            let tags = predicate
                .tags
                .iter()
                .map(|tag| {
                    format!(
                        "({:?}, {})",
                        tag.id.strip_prefix('#').unwrap_or(&tag.id),
                        tag.expected
                    )
                })
                .collect::<Vec<_>>();
            format!("DamageCondition::Tags(&[{}])", tags.join(", "))
        }
    }
}

fn registry_id(entries: &[String], name: &str) -> Result<i32, String> {
    entries
        .iter()
        .position(|entry| entry == name)
        .map(|id| i32::try_from(id).unwrap_or(i32::MAX))
        .ok_or_else(|| format!("{name} 不在注册表里"))
}

fn value_effect(effect: &ValueEffectJson) -> Result<String, String> {
    Ok(match effect {
        ValueEffectJson::Add { value } => {
            format!("ValueEffect::Add({})", level_value(value)?)
        }
        ValueEffectJson::Multiply { factor } => {
            format!("ValueEffect::Multiply({})", level_value(factor)?)
        }
        ValueEffectJson::Set { value } => {
            format!("ValueEffect::Set({})", level_value(value)?)
        }
        ValueEffectJson::RemoveBinomial { chance } => format!(
            "ValueEffect::RemoveBinomial {{ chance: {} }}",
            level_value(chance)?
        ),
        ValueEffectJson::Exponential { base, exponent } => format!(
            "ValueEffect::Exponential {{ base: {}, exponent: {} }}",
            level_value(base)?,
            level_value(exponent)?
        ),
        ValueEffectJson::AllOf { effects } => {
            let effects = effects
                .iter()
                .map(value_effect)
                .collect::<Result<Vec<_>, _>>()?;
            format!("ValueEffect::AllOf(&[{}])", effects.join(", "))
        }
    })
}

fn level_value(value: &LevelValueJson) -> Result<String, String> {
    Ok(match value {
        LevelValueJson::Constant(number) => {
            format!("LevelBasedValue::Constant({})", rust_f32(*number))
        }
        LevelValueJson::Typed(typed) => match typed {
            TypedLevelJson::Constant { value } => {
                format!("LevelBasedValue::Constant({})", rust_f32(*value))
            }
            TypedLevelJson::Linear {
                base,
                per_level_above_first,
            } => format!(
                "LevelBasedValue::Linear {{ base: {}, per_level_above_first: {} }}",
                rust_f32(*base),
                rust_f32(*per_level_above_first)
            ),
            TypedLevelJson::Fraction {
                numerator,
                denominator,
            } => format!(
                "LevelBasedValue::Fraction {{ numerator: &{}, denominator: &{} }}",
                level_value(numerator)?,
                level_value(denominator)?
            ),
            TypedLevelJson::Clamped { value, min, max } => format!(
                "LevelBasedValue::Clamped {{ value: &{}, min: {}, max: {} }}",
                level_value(value)?,
                rust_f32(*min),
                rust_f32(*max)
            ),
            TypedLevelJson::LevelsSquared { added } => {
                format!(
                    "LevelBasedValue::LevelsSquared {{ added: {} }}",
                    rust_f32(*added)
                )
            }
            TypedLevelJson::Exponent { base, power } => format!(
                "LevelBasedValue::Exponent {{ base: &{}, power: &{} }}",
                level_value(base)?,
                level_value(power)?
            ),
            TypedLevelJson::Lookup { values, fallback } => format!(
                "LevelBasedValue::Lookup {{ values: &[{}], fallback: &{} }}",
                values
                    .iter()
                    .map(|value| rust_f32(*value))
                    .collect::<Vec<_>>()
                    .join(", "),
                level_value(fallback)?
            ),
        },
    })
}

fn rust_f32(value: f32) -> String {
    if value.is_nan() {
        return "f32::NAN".to_owned();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "f32::NEG_INFINITY".to_owned()
        } else {
            "f32::INFINITY".to_owned()
        };
    }
    let text = format!("{value:?}");
    if text.contains(['.', 'e', 'E']) {
        text
    } else {
        format!("{text}.0")
    }
}

fn tool_match(
    condition: &LootConditionJson,
    data: &VersionData,
    item_tags: &TagIndexes,
) -> Result<String, String> {
    Ok(match condition {
        LootConditionJson::MatchTool { predicate: None } => "ToolMatch::Any".to_owned(),
        LootConditionJson::MatchTool {
            predicate: Some(predicate),
        } => match &predicate.items {
            None => "ToolMatch::Any".to_owned(),
            Some(items) => tool_items(items, data, item_tags)?,
        },
        LootConditionJson::Inverted { term } => {
            format!(
                "ToolMatch::Inverted(&{})",
                tool_match(term, data, item_tags)?
            )
        }
        LootConditionJson::AllOf { terms } => {
            format!(
                "ToolMatch::AllOf(&[{}])",
                tool_matches(terms, data, item_tags)?
            )
        }
        LootConditionJson::AnyOf { terms } => {
            format!(
                "ToolMatch::AnyOf(&[{}])",
                tool_matches(terms, data, item_tags)?
            )
        }
    })
}

fn tool_matches(
    terms: &[LootConditionJson],
    data: &VersionData,
    item_tags: &TagIndexes,
) -> Result<String, String> {
    terms
        .iter()
        .map(|term| tool_match(term, data, item_tags))
        .collect::<Result<Vec<_>, _>>()
        .map(|terms| terms.join(", "))
}

fn tool_items(
    items: &serde_json::Value,
    data: &VersionData,
    item_tags: &TagIndexes,
) -> Result<String, String> {
    match items {
        serde_json::Value::String(name) => Ok(one_tool_item(name, data, item_tags)?),
        serde_json::Value::Array(entries) => {
            let mut ids = Vec::new();
            for entry in entries {
                let serde_json::Value::String(name) = entry else {
                    return Err(format!("物品谓词里有不是字符串的条目：{entry}"));
                };
                if name.starts_with('#') {
                    return Err(format!("物品列表里不能再嵌标签：{name}"));
                }
                ids.push(item_constant(data, name)?);
            }
            Ok(format!("ToolMatch::Items(&[{}])", ids.join(", ")))
        }
        other => Err(format!("不认识的物品谓词：{other}")),
    }
}

fn one_tool_item(name: &str, data: &VersionData, item_tags: &TagIndexes) -> Result<String, String> {
    if let Some(tag) = name.strip_prefix('#') {
        if !item_tags.contains_key(tag) {
            return Err(format!("没有物品标签 {tag}"));
        }
        return Ok(format!("ToolMatch::Tag(item_tags::{})", constant_name(tag)));
    }
    Ok(format!(
        "ToolMatch::Items(&[{}])",
        item_constant(data, name)?
    ))
}

fn item_constant(data: &VersionData, name: &str) -> Result<String, String> {
    if !data.items.iter().any(|item| item.name == name) {
        return Err(format!("没有物品 {name}"));
    }
    Ok(format!("items::{}", constant_name(name)))
}

/// 规则多的提供器一条规则一行，斧子有一百多条。
fn state_provider(
    provider: &StateProvider,
    data: &VersionData,
    block_tags: &TagIndexes,
) -> Result<String, String> {
    Ok(match provider {
        StateProvider::Simple(state) => {
            if *state >= data.block_states.total {
                return Err(format!("状态提供器引用了不存在的状态 {state}"));
            }
            format!("StateProvider::Simple({state})")
        }
        StateProvider::CopyProperties(source) => format!(
            "StateProvider::CopyProperties(&{})",
            state_provider(source, data, block_tags)?
        ),
        StateProvider::RuleBased { rules, fallback } => {
            let rules = rules
                .iter()
                .map(|rule| {
                    Ok(format!(
                        "StateRule {{ if_true: {}, then: {} }}",
                        block_predicate(&rule.if_true, data, block_tags)?,
                        state_provider(&rule.then, data, block_tags)?
                    ))
                })
                .collect::<Result<Vec<String>, String>>()?;
            let fallback = match fallback {
                Some(fallback) => format!("Some(&{})", state_provider(fallback, data, block_tags)?),
                None => "None".to_owned(),
            };
            format!(
                "StateProvider::RuleBased {{ rules: &[\n            {},\n        ], fallback: {fallback} }}",
                rules.join(",\n            ")
            )
        }
    })
}

fn block_predicate(
    predicate: &BlockPredicate,
    data: &VersionData,
    block_tags: &TagIndexes,
) -> Result<String, String> {
    Ok(match predicate {
        BlockPredicate::MatchingBlocks { offset, blocks } => {
            let known = |id: &i32| usize::try_from(*id).is_ok_and(|id| id < data.blocks.len());
            if let Some(unknown) = blocks.iter().find(|id| !known(id)) {
                return Err(format!("方块判定引用了不存在的方块 {unknown}"));
            }
            format!("BlockPredicate::MatchingBlocks {{ offset: {offset:?}, blocks: &{blocks:?} }}")
        }
        BlockPredicate::MatchingBlockTag { offset, tag } => {
            if !block_tags.contains_key(tag.as_str()) {
                return Err(format!("方块判定引用了不存在的方块标签 {tag}"));
            }
            format!(
                "BlockPredicate::MatchingBlockTag {{ offset: {offset:?}, tag: block_tags::{} }}",
                constant_name(tag)
            )
        }
        BlockPredicate::AllOf(parts) => {
            let parts = parts
                .iter()
                .map(|part| block_predicate(part, data, block_tags))
                .collect::<Result<Vec<String>, String>>()?;
            format!("BlockPredicate::AllOf(&[{}])", parts.join(", "))
        }
    })
}

/// 写一张每个状态一项的表，一行 32 项。
fn write_state_table<T: Debug>(out: &mut String, doc: &str, name: &str, kind: &str, values: &[T]) {
    let _ = writeln!(out, "/// {doc}");
    let _ = writeln!(out, "pub static {name}: &[{kind}] = &[");
    for row in values.chunks(32) {
        let row: Vec<String> = row.iter().map(|value| format!("{value:?}")).collect();
        let _ = writeln!(out, "    {},", row.join(", "));
    }
    let _ = writeln!(out, "];\n");
}

/// 写一张值已经是 Rust 字面量的表；`Debug` 会给字符串加引号，这里不能走 [`write_state_table`]。
/// Write a table whose values already are Rust literals; `Debug` would quote them.
fn write_literal_table(out: &mut String, doc: &str, name: &str, kind: &str, values: &[String]) {
    let _ = writeln!(out, "/// {doc}");
    let _ = writeln!(out, "pub static {name}: &[{kind}] = &[");
    for row in values.chunks(32) {
        let _ = writeln!(out, "    {},", row.join(", "));
    }
    let _ = writeln!(out, "];\n");
}

/// 官方 `PathType` 的枚举名必须是 Rust 认识的，写生成文件时拦住新枚举值。
fn path_type_name(name: &str) -> Result<String, String> {
    const NAMES: &[&str] = &[
        "BLOCKED",
        "OPEN",
        "WALKABLE",
        "WALKABLE_DOOR",
        "TRAPDOOR",
        "POWDER_SNOW",
        "ON_TOP_OF_POWDER_SNOW",
        "FENCE",
        "LAVA",
        "WATER",
        "WATER_BORDER",
        "RAIL",
        "UNPASSABLE_RAIL",
        "FIRE_IN_NEIGHBOR",
        "FIRE",
        "DAMAGING_IN_NEIGHBOR",
        "DAMAGING",
        "DOOR_OPEN",
        "DOOR_WOOD_CLOSED",
        "DOOR_IRON_CLOSED",
        "BREACH",
        "LEAVES",
        "STICKY_HONEY",
        "COCOA",
        "DAMAGE_CAUTIOUS",
        "ON_TOP_OF_TRAPDOOR",
        "BIG_MOBS_CLOSE_TO_DANGER",
    ];
    if !NAMES.contains(&name) {
        return Err(format!("官方有新的 PathType: {name}"));
    }
    Ok(name
        .split('_')
        .map(|part| {
            let mut chars = part.chars();
            let first = chars.next().unwrap_or_default().to_ascii_uppercase();
            format!("{}{}", first, chars.as_str().to_ascii_lowercase())
        })
        .collect())
}

fn check_table_length<T>(name: &str, values: &[T], total: u32) -> Result<(), String> {
    if values.len() == total as usize {
        Ok(())
    } else {
        Err(format!("{name} 有 {} 项，状态总数是 {total}", values.len()))
    }
}

fn states_file(data: &VersionData) -> Result<String, String> {
    let tables = &data.state_tables;
    let total = data.block_states.total;
    check_table_length("STATE_FACTS", &tables.facts, total)?;
    check_table_length("STATE_FLUID", &tables.fluid, total)?;
    check_table_length("LIGHT_DAMPENING", &tables.light_dampening, total)?;
    check_table_length("STATE_ROTATION", &tables.rotation, total * 4)?;
    check_table_length("STATE_MIRROR", &tables.mirror, total * 3)?;
    check_table_length("STATE_PATH_TYPE", &tables.path_types, total)?;
    check_table_length("NEIGHBOR_PATH_TYPE", &tables.neighbor_path_types, total)?;

    let mut out = String::new();
    let _ = writeln!(out, "use crate::{{FluidFacts, PathType}};\n");
    write_state_table(
        &mut out,
        "每个状态的事实，位的含义见 [`crate::facts`]。",
        "STATE_FACTS",
        "u64",
        &tables.facts,
    );
    write_state_table(
        &mut out,
        "每个状态的流体在 [`FLUID_STATES`] 里的下标。",
        "STATE_FLUID",
        "u8",
        &tables.fluid,
    );
    write_state_table(
        &mut out,
        "每个状态的 `getLightDampening`。",
        "LIGHT_DAMPENING",
        "u8",
        &tables.light_dampening,
    );
    write_state_table(
        &mut out,
        "每个状态的四个 `rotate` 结果，下标 = 状态 * 4 + `Rotation.ordinal()`。",
        "STATE_ROTATION",
        "u32",
        &tables.rotation,
    );
    write_state_table(
        &mut out,
        "每个状态的三个 `mirror` 结果，下标 = 状态 * 3 + `Mirror.ordinal()`。",
        "STATE_MIRROR",
        "u32",
        &tables.mirror,
    );
    fn type_literal(value: &Option<String>) -> Result<String, String> {
        Ok(match value {
            Some(name) => format!("Some(PathType::{})", path_type_name(name)?),
            None => "None".to_owned(),
        })
    }
    let self_types: Vec<String> = tables
        .path_types
        .iter()
        .map(type_literal)
        .collect::<Result<_, _>>()?;
    write_literal_table(
        &mut out,
        "每个状态的 `WalkNodeEvaluator.getPathTypeFromState`；`None` 要运行时算。",
        "STATE_PATH_TYPE",
        "Option<PathType>",
        &self_types,
    );
    let neighbor_types: Vec<String> = tables
        .neighbor_path_types
        .iter()
        .map(type_literal)
        .collect::<Result<_, _>>()?;
    write_literal_table(
        &mut out,
        "每个状态作为唯一邻居时 `checkNeighbourBlocks` 的结果；`None` 要运行时算。",
        "NEIGHBOR_PATH_TYPE",
        "Option<PathType>",
        &neighbor_types,
    );

    let _ = writeln!(out, "/// 去重后的流体状态，第一项是空流体。");
    let _ = writeln!(out, "pub static FLUID_STATES: &[FluidFacts] = &[");
    for state in &tables.fluid_states {
        let _ = writeln!(
            out,
            "    FluidFacts {{ fluid: {}, source: {}, amount: {}, falling: {}, legacy_block: {}, explosion_resistance: {} }},",
            state.fluid,
            state.source,
            state.amount,
            state.falling,
            state.legacy_block,
            float_literal(state.explosion_resistance)
        );
    }
    let _ = writeln!(out, "];");
    Ok(out)
}

/// 方块状态 ID 落到哪个方块上，和 `mc_bamboo_data::block_of_state` 同一条规律。
fn block_of(blocks: &[Block], state: u32) -> &Block {
    let index =
        blocks.partition_point(|block| block.states.first().is_some_and(|&first| first <= state));
    &blocks[index - 1]
}

/// 重写了官方 `getCollisionShape(state, level, pos, context)` 的类。
///
/// `javap -p` 扫过全部官方方块类，下面这些类声明了这个四参数重载；它们可能按
/// 实体或位置给形状，所以状态表里那份空上下文的形状不能当快路径用。继承的类由
/// `ancestors` 一起覆盖。
///
/// Classes that declare the four-argument official `getCollisionShape` override,
/// found by scanning every official block class with `javap -p`. Their shapes
/// may depend on the entity or position, so the empty-context table is not a
/// valid fast path for them. Subclasses are covered through `ancestors`.
fn entity_dependent_shape(block: &Block) -> bool {
    const CLASSES: &[&str] = &[
        "BambooStalkBlock",
        "BellBlock",
        "BigDripleafBlock",
        "CactusBlock",
        "ComposterBlock",
        "CrossCollisionBlock",
        "FenceGateBlock",
        "GrindstoneBlock",
        "HoneyBlock",
        "LecternBlock",
        "LiquidBlock",
        "MossyCarpetBlock",
        "MudBlock",
        "PitcherCropBlock",
        "PowderSnowBlock",
        "ScaffoldingBlock",
        "SculkShriekerBlock",
        "SkullBlock",
        "SnowLayerBlock",
        "SoulSandBlock",
        "WallBlock",
        "WallHangingSignBlock",
        "ShulkerBoxBlock",
        "MovingPistonBlock",
    ];
    CLASSES.contains(&block.class.as_str())
        || block
            .ancestors
            .iter()
            .any(|name| CLASSES.contains(&name.as_str()))
}

fn shapes_file(data: &VersionData) -> Result<String, String> {
    let tables = &data.state_tables;
    let total = data.block_states.total;
    check_table_length("COLLISION_SHAPE", &tables.collision, total)?;
    check_table_length("OUTLINE_SHAPE", &tables.outline, total)?;
    check_table_length("SUPPORT_SHAPE", &tables.support, total)?;

    let mut out = String::new();
    let _ = writeln!(
        out,
        "use crate::CollisionShapeKind;\nuse mc_bamboo_core::Aabb;\n"
    );
    let _ = writeln!(
        out,
        "/// 去重后的形状，下标 0 是空形状，下标 1 是完整方块。一个形状是若干盒子的并集。"
    );
    let _ = writeln!(out, "pub static SHAPES: &[&[Aabb]] = &[");
    for shape in &tables.shapes {
        let boxes: Vec<String> = shape
            .iter()
            .map(|[x1, y1, z1, x2, y2, z2]| {
                format!("Aabb::new({x1:?}, {y1:?}, {z1:?}, {x2:?}, {y2:?}, {z2:?})")
            })
            .collect();
        let _ = writeln!(out, "    &[{}],", boxes.join(", "));
    }
    let _ = writeln!(out, "];\n");

    let _ = writeln!(
        out,
        "/// [`SHAPES`] 在形状网格的 0 / 1 线上把盒子切开了（实体逐盒碰撞才和官方网格一致）；\n\
         /// 这里是切过的那些形状的官方 `toAabbs` 原样盒子，按下标排序。活塞推实体逐盒走的是这一份。\n\
         ///\n\
         /// [`SHAPES`] cuts boxes at the shape grid's 0 / 1 lines so per-box entity collision matches\n\
         /// the vanilla grid; these are the plain vanilla `toAabbs` boxes of the cut shapes, sorted by\n\
         /// index. Piston pushes walk these boxes one by one."
    );
    let _ = writeln!(out, "pub static MERGED_SHAPES: &[(u16, &[Aabb])] = &[");
    for (index, shape) in &tables.merged_shapes {
        let boxes: Vec<String> = shape
            .iter()
            .map(|[x1, y1, z1, x2, y2, z2]| {
                format!("Aabb::new({x1:?}, {y1:?}, {z1:?}, {x2:?}, {y2:?}, {z2:?})")
            })
            .collect();
        let _ = writeln!(out, "    ({index}, &[{}]),", boxes.join(", "));
    }
    let _ = writeln!(out, "];\n");

    write_state_table(
        &mut out,
        "每个形状 6 个方向的官方结果：低 6 位 `Block.isFaceFull`，高 6 位这个面的切片不为空。",
        "SHAPE_FACES",
        "u16",
        &tables.shape_faces,
    );
    write_state_table(
        &mut out,
        "`getCollisionShape`（`CollisionContext.empty()`）在 [`SHAPES`] 里的下标。",
        "COLLISION_SHAPE",
        "u16",
        &tables.collision,
    ); // 只有形状不依赖位置、方块实体或实体状态时才能用快路径。
    // A fast path only applies when the shape does not depend on the position,
    // a block entity or the entity itself.
    let kinds: Vec<String> = (0..total)
        .map(|id| {
            let shape = &tables.shapes[usize::from(tables.collision[id as usize])];
            let block = block_of(&data.blocks, id);
            let plain = tables.collision_shapes_agree[id as usize]
                && !block.dynamic_shape
                && !block.offset.is_some_and(|offset| offset.moves_shape)
                && !entity_dependent_shape(block);
            let kind = if !plain {
                "Other"
            } else if shape.is_empty() {
                "Empty"
            } else if shape.len() == 1 && shape[0] == [0.0, 0.0, 0.0, 1.0, 1.0, 1.0] {
                "FullBlock"
            } else if shape.len() == 1 {
                // 单盒仍走通用扫描：`joinIsNotEmpty` 的 1e-7 坐标合并不能
                // 直接换成 Aabb 判交（见方块的碰撞快路径测试）。
                // Single boxes keep the generic scan: `joinIsNotEmpty`'s 1e-7
                // coordinate merge differs from a bare Aabb intersection.
                "SingleBox"
            } else {
                "Other"
            };
            format!("CollisionShapeKind::{kind}")
        })
        .collect();
    write_literal_table(
        &mut out,
        "每个状态在空上下文下的碰撞形状种类，依赖位置或实体时为 `Other`。",
        "COLLISION_SHAPE_KIND",
        "CollisionShapeKind",
        &kinds,
    );

    write_state_table(
        &mut out,
        "`getShape` 在 [`SHAPES`] 里的下标。",
        "OUTLINE_SHAPE",
        "u16",
        &tables.outline,
    );
    write_state_table(
        &mut out,
        "`getBlockSupportShape` 在 [`SHAPES`] 里的下标。",
        "SUPPORT_SHAPE",
        "u16",
        &tables.support,
    );

    let _ = writeln!(
        out,
        "/// `placementContext` 下碰撞和普通上下文不同的状态：状态 ID 和形状下标，按 ID 排序。"
    );
    let _ = writeln!(
        out,
        "pub static PLACEMENT_COLLISION: &[(u32, u16)] = &{:?};\n",
        tables.placement_collision
    );
    let _ = writeln!(
        out,
        "/// 形状跟着渲染偏移走的状态在几个位置上的 `isFaceSturdy`：状态 ID、x、y、z、18 位。"
    );
    let _ = writeln!(
        out,
        "pub static OFFSET_STURDY_SAMPLES: &[(u32, i32, i32, i32, u32)] = &{:?};",
        tables.offset_sturdy_samples
    );
    Ok(out)
}

fn light_file(data: &VersionData) -> Result<String, String> {
    let tables = &data.light_tables;
    let total = data.block_states.total;
    check_table_length("LIGHT_EMISSION", &tables.emission, total)?;
    check_table_length("LIGHT_OCCLUSION", &tables.occlusion, total)?;
    let words = (tables.face_count * tables.face_count).div_ceil(64);
    if tables.face_occludes.len() != words {
        return Err(format!(
            "FACE_OCCLUDES 有 {} 项，{} 个面形状要 {words} 项",
            tables.face_occludes.len(),
            tables.face_count
        ));
    }

    let mut out = String::new();
    write_state_table(
        &mut out,
        "每个状态的 `getLightEmission`。",
        "LIGHT_EMISSION",
        "u8",
        &tables.emission,
    );
    write_state_table(
        &mut out,
        "每个状态在 [`OCCLUSION_FACES`] 里的下标。",
        "LIGHT_OCCLUSION",
        "u16",
        &tables.occlusion,
    );
    let _ = writeln!(
        out,
        "/// 去重后的 `LightEngine.getOcclusionShape`，按 `Direction` 的 ID 排列 6 个面形状的编号。\n/// 第一项全是空形状。编号 0 是空形状，1 是完整方块。"
    );
    let _ = writeln!(out, "pub static OCCLUSION_FACES: &[[u16; 6]] = &[");
    for faces in &tables.occlusion_faces {
        let _ = writeln!(out, "    {faces:?},");
    }
    let _ = writeln!(out, "];\n");
    let _ = writeln!(out, "/// 去重后的面形状个数。");
    let _ = writeln!(
        out,
        "pub const FACE_SHAPE_COUNT: usize = {};\n",
        tables.face_count
    );
    let occludes: Vec<u64> = tables
        .face_occludes
        .iter()
        .map(|&word| word as u64)
        .collect();
    write_state_table(
        &mut out,
        "第 `a * FACE_SHAPE_COUNT + b` 位是官方的 `Shapes.faceShapeOccludes(a, b)`，低位在前。",
        "FACE_OCCLUDES",
        "u64",
        &occludes,
    );
    Ok(out)
}

/// `block_of_state` 的二分查找依赖这条规律：方块按注册表 ID 排列时，状态 ID 从 0 开始连续递增。
fn check_state_ids(blocks: &[Block], total: u32) -> Result<(), String> {
    let mut next = 0;
    for block in blocks {
        if block.states.is_empty() {
            return Err(format!("{} 没有方块状态", block.name));
        }
        for &state in &block.states {
            if state != next {
                return Err(format!(
                    "{} 的状态 ID 不连续：应该是 {next}，实际是 {state}",
                    block.name
                ));
            }
            next += 1;
        }
    }
    if next == total {
        Ok(())
    } else {
        Err(format!("方块一共有 {next} 个状态，官方的总数是 {total}"))
    }
}

fn items_file(data: &VersionData) -> Result<String, String> {
    let mut out = String::new();
    let _ = writeln!(out, "use crate::{{CompostLayers, Item, ItemKind}};\n");
    let _ = writeln!(out, "/// 各物品的注册表 ID。");
    for (id, item) in data.items.iter().enumerate() {
        let _ = writeln!(out, "pub const {}: i32 = {id};", constant_name(&item.name));
    }

    let _ = writeln!(out, "\n/// 全部物品，下标就是注册表 ID。");
    let _ = writeln!(out, "pub const ITEMS: &[Item] = &[");
    for item in &data.items {
        let _ = writeln!(
            out,
            "    Item {{ name: {:?}, kind: ItemKind::{}, block: {:?}, wall_block: {:?}, attachment: {:?}, max_stack_size: {}, max_damage: {}, enchantable: {}, can_destroy_blocks_in_creative: {}, consumable: {}, compostable: {}, jukebox_playable: {}, block_transformer: {}, blocks_attacks: {}, place_sound: {:?}, empty_sound: {:?}, empty_source: {:?}, bucket_entity: {:?} }},",
            item.name,
            item_kind(item)?,
            item.block,
            item.wall_block,
            item.attachment,
            item.max_stack_size,
            item.max_damage
                .map_or("None".to_owned(), |value| format!("Some({value})")),
            item.enchantable
                .map_or("None".to_owned(), |value| format!("Some({value})")),
            item.can_destroy_blocks_in_creative,
            item.consumable,
            compost_layers_of(item),
            item.jukebox_playable,
            block_transformer_of(item, data)?,
            item.blocks_attacks,
            item.place_sound,
            item.empty_sound,
            item.empty_source,
            item.bucket_entity
        );
    }
    let _ = writeln!(out, "];");
    Ok(out)
}

/// 物品的 `compostable` 组件。
fn compost_layers_of(item: &Item) -> String {
    match &item.compostable {
        None => "None".to_owned(),
        Some(CompostLayers::Constant(layers)) => format!("Some(CompostLayers::Constant({layers}))"),
        Some(CompostLayers::Weighted {
            when_empty,
            distribution,
        }) => format!(
            "Some(CompostLayers::Weighted {{ when_empty: {when_empty}, distribution: &{distribution:?} }})"
        ),
    }
}

/// 物品的 `block_transformer` 组件，指向 `block_transformers.rs` 里的条目。
fn block_transformer_of(item: &Item, data: &VersionData) -> Result<String, String> {
    let Some(name) = &item.block_transformer else {
        return Ok("None".to_owned());
    };
    if !data
        .block_transformers
        .iter()
        .any(|transformer| &transformer.name == name)
    {
        return Err(format!(
            "{} 的 block_transformer 是不存在的 {name}",
            item.name
        ));
    }
    Ok(format!(
        "Some(&crate::block_transformers::{})",
        constant_name(name)
    ))
}

/// 官方的物品类决定放置走哪条路，或者非方块物品的 `useOn` 走哪条路。
/// 新出现的方块物品类要先看过它怎么放，再加进这张表。
fn item_kind(item: &Item) -> Result<&'static str, String> {
    match item.class.as_str() {
        "FlintAndSteelItem" => Ok("FlintAndSteel"),
        "FireChargeItem" => Ok("FireCharge"),
        "HoneycombItem" => Ok("Honeycomb"),
        "ShearsItem" => Ok("Shears"),
        "EnderEyeItem" => Ok("EnderEye"),
        "DebugStickItem" => Ok("DebugStick"),
        "BrushItem" => Ok("Brush"),
        "BoneMealItem" => Ok("BoneMeal"),
        "BlockItem" => Ok("Block"),
        "StandingAndWallBlockItem" => Ok("StandingAndWall"),
        "BannerItem" => Ok("Banner"),
        "HangingSignItem" => Ok("HangingSign"),
        "PlayerHeadItem" => Ok("PlayerHead"),
        "DoubleHighBlockItem" => Ok("DoubleHigh"),
        "PlaceOnWaterBlockItem" => Ok("PlaceOnWater"),
        "GameMasterBlockItem" => Ok("GameMaster"),
        "ScaffoldingBlockItem" => Ok("Scaffolding"),
        "SolidBucketItem" => Ok("SolidBucket"),
        _ if item.block.is_none() => Ok("Other"),
        class => Err(format!("{} 用了未知的方块物品类 {class}", item.name)),
    }
}

/// 原料本身不是列表，去重池单独写一份。
struct SharedIngredients {
    /// 源码 → 编号。
    known: BTreeMap<String, usize>,
    ordered: Vec<String>,
}

impl SharedIngredients {
    fn new() -> Self {
        Self {
            known: BTreeMap::new(),
            ordered: Vec::new(),
        }
    }

    fn name_of(&mut self, ingredient: String) -> String {
        let next = self.ordered.len();
        let index = *self.known.entry(ingredient.clone()).or_insert(next);
        if index == next {
            self.ordered.push(ingredient);
        }
        format!("INGREDIENT_{index}")
    }

    fn definitions(&self) -> String {
        let mut out = String::new();
        for (index, ingredient) in self.ordered.iter().enumerate() {
            let _ = writeln!(out, "const INGREDIENT_{index}: Ingredient = {ingredient};");
        }
        out
    }
}

/// 物品标签名 → 成员物品 ID。配方里的标签原料靠它核对展开结果。
fn item_tag_members(data: &VersionData) -> Result<BTreeMap<&str, &[i32]>, String> {
    let group_index = tag_group_index(&data.tags, ITEM_REGISTRY)?;
    Ok(tag_indexes(&data.tags, ITEM_REGISTRY)?
        .into_iter()
        .map(|(name, index)| (name, data.tags[group_index].tags[index].ids.as_slice()))
        .collect())
}

fn check_item(item: i32, data: &VersionData) -> Result<(), String> {
    if item < 0 || item as usize >= data.items.len() {
        return Err(format!("引用了不存在的物品 ID {item}"));
    }
    Ok(())
}

/// 核对一份物品 ID 列表，保证可以直接用二分查找。
fn checked_item_list<'a>(
    items: &'a [i32],
    data: &VersionData,
    what: &str,
) -> Result<&'a [i32], String> {
    for &item in items {
        check_item(item, data)?;
    }
    if items.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(format!("{what}列表不是升序且不重复"));
    }
    Ok(items)
}

/// 核对一个原料：物品 ID 都在注册表里，标签确实存在且展开结果和官方标签一致。
fn check_ingredient(
    ingredient: &ExtractedIngredient,
    data: &VersionData,
    item_tags: &BTreeMap<&str, &[i32]>,
) -> Result<(), String> {
    for &item in &ingredient.items {
        check_item(item, data)?;
    }
    if ingredient.items.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err("原料的物品列表不是升序且不重复".to_owned());
    }
    let mut order = ingredient.order.clone();
    order.sort_unstable();
    if order != ingredient.items {
        return Err("原料的 HolderSet 顺序和展开的物品列表不是同一批物品".to_owned());
    }
    if let Some(tag) = &ingredient.tag {
        let Some(members) = item_tags.get(tag.as_str()) else {
            return Err(format!("原料引用了不存在的物品标签 {tag}"));
        };
        let mut expected = members.to_vec();
        expected.sort_unstable();
        expected.dedup();
        if expected != ingredient.items {
            return Err(format!("标签 {tag} 展开的物品和官方标签不一致"));
        }
    }
    Ok(())
}

/// 导出端给的序列化名必须和种类对得上，防止两边对同一个配方有两种说法。
fn check_serializer(recipe: &ExtractedRecipe) -> Result<(), String> {
    let expected = match &recipe.kind {
        ExtractedRecipeKind::Shaped { .. } => "minecraft:crafting_shaped",
        ExtractedRecipeKind::Shapeless { .. } => "minecraft:crafting_shapeless",
        ExtractedRecipeKind::Transmute { .. } => "minecraft:crafting_transmute",
        ExtractedRecipeKind::Dye { .. } => "minecraft:crafting_dye",
        ExtractedRecipeKind::Imbue { .. } => "minecraft:crafting_imbue",
        ExtractedRecipeKind::DecoratedPot { .. } => "minecraft:crafting_decorated_pot",
        ExtractedRecipeKind::Smelting { .. } => "minecraft:smelting",
        ExtractedRecipeKind::Blasting { .. } => "minecraft:blasting",
        ExtractedRecipeKind::Smoking { .. } => "minecraft:smoking",
        ExtractedRecipeKind::CampfireCooking { .. } => "minecraft:campfire_cooking",
        ExtractedRecipeKind::Stonecutting { .. } => "minecraft:stonecutting",
        ExtractedRecipeKind::SmithingTransform { .. } => "minecraft:smithing_transform",
        ExtractedRecipeKind::SmithingTrim { .. } => "minecraft:smithing_trim",
        ExtractedRecipeKind::Brewing { .. } => "minecraft:brewing",
        ExtractedRecipeKind::FireworkRocket { .. } => "minecraft:crafting_special_firework_rocket",
        ExtractedRecipeKind::FireworkStar { .. } => "minecraft:crafting_special_firework_star",
        ExtractedRecipeKind::FireworkStarFade { .. } => {
            "minecraft:crafting_special_firework_star_fade"
        }
        ExtractedRecipeKind::Mapextending { .. } => "minecraft:crafting_special_mapextending",
        ExtractedRecipeKind::BannerDuplicate { .. } => "minecraft:crafting_special_bannerduplicate",
        ExtractedRecipeKind::BookCloning { .. } => "minecraft:crafting_special_bookcloning",
        ExtractedRecipeKind::ShieldDecoration { .. } => {
            "minecraft:crafting_special_shielddecoration"
        }
        ExtractedRecipeKind::RepairItem => "minecraft:crafting_special_repairitem",
    };
    if recipe.serializer != expected {
        return Err(format!(
            "序列化名是 {}，按种类应该是 {expected}",
            recipe.serializer
        ));
    }
    Ok(())
}

/// 生成配方表时共用的去重池和标签表。
struct RecipeWriter<'a> {
    data: &'a VersionData,
    item_tags: BTreeMap<&'a str, &'a [i32]>,
    item_lists: SharedLists,
    ingredients: SharedIngredients,
    patterns: SharedLists,
    ingredient_slices: SharedLists,
    shapes: SharedLists,
}

impl<'a> RecipeWriter<'a> {
    fn new(data: &'a VersionData) -> Result<Self, String> {
        Ok(Self {
            data,
            item_tags: item_tag_members(data)?,
            item_lists: SharedLists::new("ITEM_LIST", "&[i32]"),
            ingredients: SharedIngredients::new(),
            patterns: SharedLists::new("PATTERN", "&[Option<Ingredient>]"),
            ingredient_slices: SharedLists::new("INGREDIENTS", "&[Ingredient]"),
            shapes: SharedLists::new("SHAPES", "&[(FireworkShape, Ingredient)]"),
        })
    }

    fn kind(&mut self, recipe: &ExtractedRecipe) -> Result<String, String> {
        check_serializer(recipe)?;
        Ok(match &recipe.kind {
            ExtractedRecipeKind::Shaped {
                width,
                height,
                pattern,
                result,
            } => self.shaped(*width, *height, pattern, result)?,
            ExtractedRecipeKind::Shapeless {
                ingredients,
                result,
            } => self.shapeless(ingredients, result)?,
            ExtractedRecipeKind::Transmute {
                input,
                material,
                min_material,
                max_material,
                result_item,
                result_count,
                result_components,
                add_material_count,
            } => {
                let input = self.ingredient(input)?;
                let material = self.ingredient(material)?;
                let result_item = match result_item {
                    None => "None".to_owned(),
                    Some(item) => {
                        check_item(*item, self.data)?;
                        format!("Some({item})")
                    }
                };
                if *result_count <= 0 {
                    return Err(format!("产物数量是 {result_count}"));
                }
                let result_components = self.components(result_components)?;
                format!(
                    "RecipeKind::Transmute {{ input: {input}, material: {material}, \
                     min_material: {min_material}, max_material: {max_material}, \
                     result_item: {result_item}, result_count: {result_count}, \
                     result_components: {result_components}, \
                     add_material_count: {add_material_count} }}"
                )
            }
            ExtractedRecipeKind::Dye {
                target,
                dye,
                result,
            } => {
                let target = self.ingredient(target)?;
                let dye = self.ingredient(dye)?;
                let result = self.stack(result)?;
                format!("RecipeKind::Dye {{ target: {target}, dye: {dye}, result: {result} }}")
            }
            ExtractedRecipeKind::Imbue {
                source,
                material,
                result,
            } => {
                let source = self.ingredient(source)?;
                let material = self.ingredient(material)?;
                let result = self.stack(result)?;
                format!(
                    "RecipeKind::Imbue {{ source: {source}, material: {material}, \
                     result: {result} }}"
                )
            }
            ExtractedRecipeKind::Smelting {
                ingredient,
                result,
                experience,
                time,
            } => self.cooking("Smelting", ingredient, result, *experience, *time)?,
            ExtractedRecipeKind::Blasting {
                ingredient,
                result,
                experience,
                time,
            } => self.cooking("Blasting", ingredient, result, *experience, *time)?,
            ExtractedRecipeKind::Smoking {
                ingredient,
                result,
                experience,
                time,
            } => self.cooking("Smoking", ingredient, result, *experience, *time)?,
            ExtractedRecipeKind::CampfireCooking {
                ingredient,
                result,
                experience,
                time,
            } => self.cooking("Campfire", ingredient, result, *experience, *time)?,
            ExtractedRecipeKind::Stonecutting { ingredient, result } => {
                self.stonecutting(ingredient, result)?
            }
            ExtractedRecipeKind::SmithingTransform {
                template,
                base,
                addition,
                result,
            } => self.smithing_transform(template, base, addition, result)?,
            ExtractedRecipeKind::SmithingTrim {
                template,
                base,
                addition,
                pattern,
            } => self.smithing_trim(template, base, addition, pattern)?,
            ExtractedRecipeKind::Brewing {
                input,
                reagent,
                result,
            } => self.brewing(input, reagent, result)?,
            ExtractedRecipeKind::FireworkRocket {
                shell,
                fuel,
                star,
                result,
            } => self.firework_rocket(shell, fuel, star, result)?,
            ExtractedRecipeKind::FireworkStar {
                shapes,
                trail,
                twinkle,
                fuel,
                dye,
                result,
            } => self.firework_star(shapes, trail, twinkle, fuel, dye, result)?,
            ExtractedRecipeKind::FireworkStarFade {
                target,
                dye,
                result,
            } => self.firework_star_fade(target, dye, result)?,
            ExtractedRecipeKind::Mapextending {
                map,
                material,
                result_item,
                result_count,
                result_components,
            } => self.map_extending(
                map,
                material,
                *result_item,
                *result_count,
                result_components,
            )?,
            ExtractedRecipeKind::BannerDuplicate { banner, result } => {
                self.banner_duplicate(banner, result)?
            }
            ExtractedRecipeKind::BookCloning {
                source,
                material,
                min_generation,
                max_generation,
                result,
            } => self.book_cloning(source, material, *min_generation, *max_generation, result)?,
            ExtractedRecipeKind::ShieldDecoration {
                banner,
                target,
                result,
            } => self.shield_decoration(banner, target, result)?,
            ExtractedRecipeKind::RepairItem => "RecipeKind::RepairItem".to_owned(),
            ExtractedRecipeKind::DecoratedPot {
                back,
                left,
                right,
                front,
                result,
            } => self.decorated_pot(back, left, right, front, result)?,
        })
    }

    fn ingredient(&mut self, ingredient: &ExtractedIngredient) -> Result<String, String> {
        check_ingredient(ingredient, self.data, &self.item_tags)?;
        let items = self.item_lists.name_of(format!("&{:?}", ingredient.items));
        let order = self.item_lists.name_of(format!("&{:?}", ingredient.order));
        let tag = match &ingredient.tag {
            None => "None".to_owned(),
            Some(tag) => format!("Some({tag:?})"),
        };
        Ok(self.ingredients.name_of(format!(
            "Ingredient {{ tag: {tag}, items: {items}, order: {order} }}"
        )))
    }

    fn optional_ingredient(
        &mut self,
        ingredient: &Option<ExtractedIngredient>,
    ) -> Result<String, String> {
        Ok(match ingredient {
            None => "None".to_owned(),
            Some(ingredient) => format!("Some({})", self.ingredient(ingredient)?),
        })
    }

    fn ingredient_list(&mut self, list: &[ExtractedIngredient]) -> Result<String, String> {
        let names = list
            .iter()
            .map(|ingredient| self.ingredient(ingredient))
            .collect::<Result<Vec<_>, String>>()?;
        Ok(self
            .ingredient_slices
            .name_of(format!("&[{}]", names.join(", "))))
    }

    /// 组件补丁的十六进制字节写成 Rust 字节切片。
    fn components(&self, hex: &str) -> Result<String, String> {
        let (pairs, rest) = hex.as_bytes().as_chunks::<2>();
        if !rest.is_empty() {
            return Err(format!("组件字节的十六进制长度是奇数：{hex}"));
        }
        let mut bytes = Vec::with_capacity(pairs.len());
        for pair in pairs {
            let pair =
                std::str::from_utf8(pair).map_err(|_| format!("组件字节不是十六进制：{hex}"))?;
            let byte =
                u8::from_str_radix(pair, 16).map_err(|_| format!("组件字节不是十六进制：{hex}"))?;
            bytes.push(byte);
        }
        Ok(format!("&{bytes:?}"))
    }

    fn stack(&self, stack: &ExtractedStack) -> Result<String, String> {
        check_item(stack.item, self.data)?;
        if stack.count <= 0 {
            return Err(format!("产物数量是 {}", stack.count));
        }
        let components = self.components(&stack.components)?;
        Ok(format!(
            "Stack {{ item: {}, count: {}, components: {components} }}",
            stack.item, stack.count
        ))
    }

    fn potion_ingredient(
        &mut self,
        ingredient: &ExtractedPotionIngredient,
    ) -> Result<String, String> {
        let item = self.ingredient(&ingredient.item)?;
        let potions = match &ingredient.potions {
            None => "crate::recipe::PotionFilter::Any".to_owned(),
            Some(potions) => {
                // 官方只当集合用，排序去重后可以直接二分。
                let mut sorted = potions.clone();
                sorted.sort_unstable();
                sorted.dedup();
                for &potion in &sorted {
                    if potion < 0 || potion as usize >= self.data.recipes.potions.len() {
                        return Err(format!("酿造原料引用了不存在的药水 ID {potion}"));
                    }
                }
                format!("crate::recipe::PotionFilter::Potions(&{sorted:?})")
            }
        };
        Ok(format!(
            "PotionIngredient {{ item: {item}, potions: {potions} }}"
        ))
    }

    fn pattern(&mut self, pattern: &[Option<ExtractedIngredient>]) -> Result<String, String> {
        let cells = pattern
            .iter()
            .map(|cell| match cell {
                None => Ok("None".to_owned()),
                Some(ingredient) => Ok(format!("Some({})", self.ingredient(ingredient)?)),
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(self.patterns.name_of(format!("&[{}]", cells.join(", "))))
    }

    fn shaped(
        &mut self,
        width: u8,
        height: u8,
        pattern: &[Option<ExtractedIngredient>],
        result: &ExtractedStack,
    ) -> Result<String, String> {
        if width == 0 || height == 0 || width > 3 || height > 3 {
            return Err(format!("有序配方是 {width}x{height} 格"));
        }
        if pattern.len() != usize::from(width) * usize::from(height) {
            return Err(format!(
                "有序配方有 {} 格，但尺寸是 {width}x{height}",
                pattern.len()
            ));
        }
        let pattern = self.pattern(pattern)?;
        let result = self.stack(result)?;
        Ok(format!(
            "RecipeKind::Shaped {{ width: {width}, height: {height}, \
             pattern: {pattern}, result: {result} }}"
        ))
    }

    fn shapeless(
        &mut self,
        ingredients: &[ExtractedIngredient],
        result: &ExtractedStack,
    ) -> Result<String, String> {
        if ingredients.is_empty() {
            return Err("无序配方没有原料".to_owned());
        }
        let ingredients = self.ingredient_list(ingredients)?;
        let result = self.stack(result)?;
        Ok(format!(
            "RecipeKind::Shapeless {{ ingredients: {ingredients}, result: {result} }}"
        ))
    }

    fn cooking(
        &mut self,
        kind: &str,
        ingredient: &ExtractedIngredient,
        result: &ExtractedStack,
        experience: f32,
        time: i32,
    ) -> Result<String, String> {
        if time <= 0 {
            return Err(format!("烹饪时间是 {time}"));
        }
        let ingredient = self.ingredient(ingredient)?;
        let result = self.stack(result)?;
        Ok(format!(
            "RecipeKind::Cooking {{ kind: CookingKind::{kind}, ingredient: {ingredient}, \
             result: {result}, experience: {experience:?}, time: {time} }}"
        ))
    }

    fn stonecutting(
        &mut self,
        ingredient: &ExtractedIngredient,
        result: &ExtractedStack,
    ) -> Result<String, String> {
        let ingredient = self.ingredient(ingredient)?;
        let result = self.stack(result)?;
        Ok(format!(
            "RecipeKind::Stonecutting {{ ingredient: {ingredient}, result: {result} }}"
        ))
    }

    fn smithing_transform(
        &mut self,
        template: &Option<ExtractedIngredient>,
        base: &ExtractedIngredient,
        addition: &Option<ExtractedIngredient>,
        result: &ExtractedStack,
    ) -> Result<String, String> {
        let template = self.optional_ingredient(template)?;
        let base = self.ingredient(base)?;
        let addition = self.optional_ingredient(addition)?;
        let result = self.stack(result)?;
        Ok(format!(
            "RecipeKind::SmithingTransform {{ template: {template}, base: {base}, \
             addition: {addition}, result: {result} }}"
        ))
    }

    fn smithing_trim(
        &mut self,
        template: &ExtractedIngredient,
        base: &ExtractedIngredient,
        addition: &ExtractedIngredient,
        pattern: &str,
    ) -> Result<String, String> {
        let template = self.ingredient(template)?;
        let base = self.ingredient(base)?;
        let addition = self.ingredient(addition)?;
        Ok(format!(
            "RecipeKind::SmithingTrim {{ template: {template}, base: {base}, \
             addition: {addition}, pattern: {pattern:?} }}"
        ))
    }

    fn brewing(
        &mut self,
        input: &ExtractedPotionIngredient,
        reagent: &ExtractedPotionIngredient,
        result: &ExtractedStack,
    ) -> Result<String, String> {
        let input = self.potion_ingredient(input)?;
        let reagent = self.potion_ingredient(reagent)?;
        let result = self.stack(result)?;
        Ok(format!(
            "RecipeKind::Brewing {{ input: {input}, reagent: {reagent}, result: {result} }}"
        ))
    }

    fn firework_rocket(
        &mut self,
        shell: &ExtractedIngredient,
        fuel: &ExtractedIngredient,
        star: &ExtractedIngredient,
        result: &ExtractedStack,
    ) -> Result<String, String> {
        let shell = self.ingredient(shell)?;
        let fuel = self.ingredient(fuel)?;
        let star = self.ingredient(star)?;
        let result = self.stack(result)?;
        Ok(format!(
            "RecipeKind::FireworkRocket {{ shell: {shell}, fuel: {fuel}, star: {star}, \
             result: {result} }}"
        ))
    }

    fn firework_star(
        &mut self,
        shapes: &[ExtractedShape],
        trail: &ExtractedIngredient,
        twinkle: &ExtractedIngredient,
        fuel: &ExtractedIngredient,
        dye: &ExtractedIngredient,
        result: &ExtractedStack,
    ) -> Result<String, String> {
        let mut sorted: Vec<&ExtractedShape> = shapes.iter().collect();
        sorted.sort_by_key(|shape| shape.shape.as_str());
        let mut entries = Vec::with_capacity(sorted.len());
        for shape in sorted {
            let kind = match shape.shape.as_str() {
                "small_ball" => "SmallBall",
                "large_ball" => "LargeBall",
                "star" => "Star",
                "creeper" => "Creeper",
                "burst" => "Burst",
                other => return Err(format!("未知的烟花形状 {other}")),
            };
            let ingredient = self.ingredient(&shape.ingredient)?;
            entries.push(format!("(FireworkShape::{kind}, {ingredient})"));
        }
        let shapes = self.shapes.name_of(format!("&[{}]", entries.join(", ")));
        let trail = self.ingredient(trail)?;
        let twinkle = self.ingredient(twinkle)?;
        let fuel = self.ingredient(fuel)?;
        let dye = self.ingredient(dye)?;
        let result = self.stack(result)?;
        Ok(format!(
            "RecipeKind::FireworkStar {{ shapes: {shapes}, trail: {trail}, \
             twinkle: {twinkle}, fuel: {fuel}, dye: {dye}, result: {result} }}"
        ))
    }

    fn firework_star_fade(
        &mut self,
        target: &ExtractedIngredient,
        dye: &ExtractedIngredient,
        result: &ExtractedStack,
    ) -> Result<String, String> {
        let target = self.ingredient(target)?;
        let dye = self.ingredient(dye)?;
        let result = self.stack(result)?;
        Ok(format!(
            "RecipeKind::FireworkStarFade {{ target: {target}, dye: {dye}, result: {result} }}"
        ))
    }

    fn map_extending(
        &mut self,
        map: &ExtractedIngredient,
        material: &ExtractedIngredient,
        result_item: Option<i32>,
        result_count: i32,
        result_components: &str,
    ) -> Result<String, String> {
        let map = self.ingredient(map)?;
        let material = self.ingredient(material)?;
        let result_item = match result_item {
            None => "None".to_owned(),
            Some(item) => {
                check_item(item, self.data)?;
                format!("Some({item})")
            }
        };
        if result_count <= 0 {
            return Err(format!("产物数量是 {result_count}"));
        }
        let result_components = self.components(result_components)?;
        Ok(format!(
            "RecipeKind::MapExtending {{ map: {map}, material: {material}, \
             result_item: {result_item}, result_count: {result_count}, \
             result_components: {result_components} }}"
        ))
    }

    fn banner_duplicate(
        &mut self,
        banner: &ExtractedIngredient,
        result: &ExtractedStack,
    ) -> Result<String, String> {
        let banner = self.ingredient(banner)?;
        let result = self.stack(result)?;
        Ok(format!(
            "RecipeKind::BannerDuplicate {{ banner: {banner}, result: {result} }}"
        ))
    }

    fn book_cloning(
        &mut self,
        source: &ExtractedIngredient,
        material: &ExtractedIngredient,
        min_generation: i32,
        max_generation: i32,
        result: &ExtractedStack,
    ) -> Result<String, String> {
        let source = self.ingredient(source)?;
        let material = self.ingredient(material)?;
        let result = self.stack(result)?;
        Ok(format!(
            "RecipeKind::BookCloning {{ source: {source}, material: {material}, \
             min_generation: {min_generation}, max_generation: {max_generation}, \
             result: {result} }}"
        ))
    }

    fn shield_decoration(
        &mut self,
        banner: &ExtractedIngredient,
        target: &ExtractedIngredient,
        result: &ExtractedStack,
    ) -> Result<String, String> {
        let banner = self.ingredient(banner)?;
        let target = self.ingredient(target)?;
        let result = self.stack(result)?;
        Ok(format!(
            "RecipeKind::ShieldDecoration {{ banner: {banner}, target: {target}, \
             result: {result} }}"
        ))
    }

    fn decorated_pot(
        &mut self,
        back: &ExtractedIngredient,
        left: &ExtractedIngredient,
        right: &ExtractedIngredient,
        front: &ExtractedIngredient,
        result: &ExtractedStack,
    ) -> Result<String, String> {
        let back = self.ingredient(back)?;
        let left = self.ingredient(left)?;
        let right = self.ingredient(right)?;
        let front = self.ingredient(front)?;
        let result = self.stack(result)?;
        Ok(format!(
            "RecipeKind::DecoratedPot {{ back: {back}, left: {left}, right: {right}, \
             front: {front}, result: {result} }}"
        ))
    }
}

fn recipes_file(data: &VersionData) -> Result<String, String> {
    let mut writer = RecipeWriter::new(data)?;
    let mut entries = Vec::with_capacity(data.recipes.entries.len());
    let mut seen = BTreeSet::new();
    for recipe in &data.recipes.entries {
        if !seen.insert(recipe.id.as_str()) {
            return Err(format!("配方 {} 出现了两次", recipe.id));
        }
        let kind = writer
            .kind(recipe)
            .map_err(|error| format!("{}：{error}", recipe.id))?;
        let category =
            book_category(&recipe.category).map_err(|error| format!("{}：{error}", recipe.id))?;
        entries.push(format!(
            "    Recipe {{ id: {:?}, group: {:?}, category: BookCategory::{category}, \
             notification: {}, kind: {kind} }},",
            recipe.id, recipe.group, recipe.show_notification
        ));
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "use crate::{{BookCategory, CookingKind, FireworkShape, Ingredient, PotionIngredient, \
         Recipe, RecipeKind, Stack}};\n"
    );
    let _ = writeln!(out, "/// 药水注册表的条目名，下标就是 ID。");
    let _ = writeln!(
        out,
        "pub static POTIONS: &[&str] = &{:?};\n",
        data.recipes.potions
    );
    let damageable = checked_item_list(&data.recipes.damageable, data, "可损坏物品")?;
    let _ = writeln!(
        out,
        "/// 默认物品栈带 `max_damage` 和 `damage` 的物品，升序。"
    );
    let _ = writeln!(out, "pub static DAMAGEABLE: &[i32] = &{:?};\n", damageable);
    let dyed = checked_item_list(&data.recipes.dyed, data, "带染料组件的物品")?;
    let _ = writeln!(out, "/// 默认物品栈带 `dye` 组件的物品，升序。");
    let _ = writeln!(out, "pub static DYED: &[i32] = &{:?};\n", dyed);
    out.push_str(&writer.item_lists.definitions());
    out.push_str(&writer.ingredients.definitions());
    out.push_str(&writer.patterns.definitions());
    out.push_str(&writer.ingredient_slices.definitions());
    out.push_str(&writer.shapes.definitions());
    let _ = writeln!(out, "/// 官方数据包的全部配方，顺序就是注册表顺序。");
    let _ = writeln!(out, "pub static RECIPES: &[Recipe] = &[");
    for entry in &entries {
        let _ = writeln!(out, "{entry}");
    }
    let _ = writeln!(out, "];");
    Ok(out)
}

/// `RecipeBookCategory` 的注册表键换成 `mc_bamboo_data::BookCategory` 的变体名。
fn book_category(key: &str) -> Result<&'static str, String> {
    Ok(match key {
        "minecraft:crafting_building_blocks" => "CraftingBuildingBlocks",
        "minecraft:crafting_redstone" => "CraftingRedstone",
        "minecraft:crafting_equipment" => "CraftingEquipment",
        "minecraft:crafting_misc" => "CraftingMisc",
        "minecraft:furnace_food" => "FurnaceFood",
        "minecraft:furnace_blocks" => "FurnaceBlocks",
        "minecraft:furnace_misc" => "FurnaceMisc",
        "minecraft:blast_furnace_blocks" => "BlastFurnaceBlocks",
        "minecraft:blast_furnace_misc" => "BlastFurnaceMisc",
        "minecraft:smoker_food" => "SmokerFood",
        "minecraft:stonecutter" => "Stonecutter",
        "minecraft:smithing" => "Smithing",
        "minecraft:campfire" => "Campfire",
        other => return Err(format!("不认识的配方书分类 {other}")),
    })
}

fn registries_file(data: &VersionData) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "use crate::{{KnownPack, SyncedRegistry}};\n");

    let _ = writeln!(out, "/// 客户端需要认识的官方内容包。");
    let _ = writeln!(out, "pub const KNOWN_PACKS: &[KnownPack] = &[");
    for pack in &data.known_packs {
        let _ = writeln!(
            out,
            "    KnownPack {{ namespace: {:?}, id: {:?}, version: {:?} }},",
            pack.namespace, pack.id, pack.version
        );
    }
    let _ = writeln!(out, "];\n");

    let _ = writeln!(out, "/// 启用的功能开关。");
    let _ = writeln!(
        out,
        "pub const ENABLED_FEATURES: &[&str] = &{:?};\n",
        data.enabled_features
    );

    let _ = writeln!(out, "/// 配置阶段要同步给客户端的注册表，顺序和官方一致。");
    let _ = writeln!(out, "pub const SYNCED_REGISTRIES: &[SyncedRegistry] = &[");
    for registry in &data.synced_registries {
        let _ = writeln!(
            out,
            "    SyncedRegistry {{ name: {:?}, entries: &{:?} }},",
            registry.name, registry.entries
        );
    }
    let _ = writeln!(out, "];\n");

    write_registry_ids(&mut out, data, "biome", BIOME_REGISTRY);
    write_registry_ids(&mut out, data, "chat_type", CHAT_TYPE_REGISTRY);
    write_registry_ids(&mut out, data, "dimension_type", DIMENSION_TYPE_REGISTRY);
    write_registry_ids(&mut out, data, "world_clock", WORLD_CLOCK_REGISTRY);
    write_registry_ids(&mut out, data, "particle_type", PARTICLE_TYPE_REGISTRY);
    write_registry_ids(&mut out, data, "attribute", ATTRIBUTE_REGISTRY);
    write_registry_ids(
        &mut out,
        data,
        "block_entity_type",
        BLOCK_ENTITY_TYPE_REGISTRY,
    );
    write_registry_ids(&mut out, data, "entity_type", ENTITY_TYPE_REGISTRY);
    write_registry_ids(
        &mut out,
        data,
        "data_component_type",
        DATA_COMPONENT_TYPE_REGISTRY,
    );
    write_registry_ids(&mut out, data, "fluid", FLUID_REGISTRY);
    write_registry_ids(&mut out, data, "game_event", GAME_EVENT_REGISTRY);
    // 战利品表要按名字查这些注册表，比如药水、状态效果和旗帜图案。
    // Loot tables look these registries up by name: potions, effects, and banner patterns.
    write_registry_ids(&mut out, data, "potion", POTION_REGISTRY);
    write_registry_ids(&mut out, data, "mob_effect", MOB_EFFECT_REGISTRY);
    write_registry_ids(&mut out, data, "banner_pattern", BANNER_PATTERN_REGISTRY);
    write_registry_ids(&mut out, data, "menu", MENU_REGISTRY);
    write_registry_ids(&mut out, data, "stat_type", "minecraft:stat_type");
    // `ClientboundAwardStatsPacket` 的自定义统计按这个内置注册表的 ID 编码，
    // 玩家近战命中要发 `minecraft:damage_dealt`。
    //
    // `ClientboundAwardStatsPacket` encodes custom stats by this built-in registry's
    // id; the player melee hit awards `minecraft:damage_dealt`.
    write_registry_ids(&mut out, data, "custom_stat", "minecraft:custom_stat");

    let _ = writeln!(out, "/// 属性的默认值，没有任何状态效果和附魔时的起点。");
    let _ = writeln!(out, "pub mod attribute_defaults {{");
    for (name, value) in &data.attribute_defaults {
        let _ = writeln!(
            out,
            "    pub const {}: f64 = {value:?};",
            constant_name(name)
        );
    }
    let _ = writeln!(out, "}}\n");
    out
}

/// `ChunkMap.addEntity` 给每个实体建的 `TrackedEntity` 用的值。下标就是实体类型的 ID。
fn entity_types_file(data: &VersionData) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "/// 一个实体类型的跟踪参数。");
    let _ = writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq)]");
    let _ = writeln!(out, "pub struct EntityTypeFacts {{");
    let _ = writeln!(out, "    /// 官方的注册表名。");
    let _ = writeln!(out, "    pub name: &'static str,");
    let _ = writeln!(out, "    /// `clientTrackingRange`，单位是区块。");
    let _ = writeln!(out, "    pub client_tracking_range: i32,");
    let _ = writeln!(
        out,
        "    /// `UpdateInterval.periodic` 的周期，-1 表示 `UpdateInterval.NEVER`。"
    );
    let _ = writeln!(out, "    pub update_interval: i32,");
    let _ = writeln!(
        out,
        "    /// `trackDeltas`：速度变了要不要给跟踪的玩家发速度包。"
    );
    let _ = writeln!(out, "    pub track_deltas: bool,");
    let _ = writeln!(out, "    /// `EntityDimensions.width`。");
    let _ = writeln!(out, "    pub width: f32,");
    let _ = writeln!(out, "    /// `EntityDimensions.height`。");
    let _ = writeln!(out, "    pub height: f32,");
    let _ = writeln!(
        out,
        "    /// `EntityDimensions.eyeHeight`（`EntityType.Builder.eyeHeight`，缺省 `height * 0.85`）。"
    );
    let _ = writeln!(out, "    pub eye_height: f32,");
    let _ = writeln!(out, "}}\n");
    let _ = writeln!(
        out,
        "/// 全部实体类型，下标就是注册表 ID，和 [`crate::registries::entity_type`] 的常量一致。"
    );
    let _ = writeln!(out, "pub static FACTS: &[EntityTypeFacts] = &[");
    for type_ in &data.entity_types {
        let _ = writeln!(
            out,
            "    EntityTypeFacts {{ name: {:?}, client_tracking_range: {}, update_interval: {}, track_deltas: {}, width: {}, height: {}, eye_height: {} }},",
            type_.name,
            type_.client_tracking_range,
            type_.update_interval,
            type_.track_deltas,
            float_literal(type_.width),
            float_literal(type_.height),
            float_literal(type_.eye_height),
        );
    }
    let _ = writeln!(out, "];\n");
    let facts = &data.projectile_facts;
    let _ = writeln!(out, "pub const ARROW_FLAGS: u8 = {};", facts.arrow_flags);
    let _ = writeln!(out, "pub const ARROW_PIERCE: u8 = {};", facts.arrow_pierce);
    let _ = writeln!(
        out,
        "pub const ARROW_IN_GROUND: u8 = {};",
        facts.arrow_in_ground
    );
    let _ = writeln!(out, "pub const ARROW_COLOR: u8 = {};", facts.arrow_color);
    let _ = writeln!(
        out,
        "/// `ThrownTrident.DATA_ID_LOYALTY`：BYTE，继承 `AbstractArrow` 之后的第一项自有元数据。\n///\n/// `ThrownTrident.DATA_ID_LOYALTY`: BYTE, the first accessor after `AbstractArrow`.\npub const TRIDENT_LOYALTY: u8 = {};",
        facts.trident_loyalty
    );
    let _ = writeln!(
        out,
        "/// `ThrownTrident.DATA_ID_FOIL`：BOOLEAN，是否有附魔光效。\n///\n/// `ThrownTrident.DATA_ID_FOIL`: BOOLEAN, whether it has the enchantment glint.\npub const TRIDENT_FOIL: u8 = {};",
        facts.trident_foil
    );
    let _ = writeln!(
        out,
        "pub const SKELETON_EYE_HEIGHT: f32 = {};",
        float_literal(facts.skeleton_eye_height)
    );
    let _ = writeln!(
        out,
        "pub const LLAMA_EYE_HEIGHT: f32 = {};",
        float_literal(facts.llama_eye_height)
    );
    let _ = writeln!(
        out,
        "pub const MULE_EYE_HEIGHT: f32 = {};",
        float_literal(facts.mule_eye_height)
    );
    let _ = writeln!(
        out,
        "pub const DONKEY_EYE_HEIGHT: f32 = {};",
        float_literal(facts.donkey_eye_height)
    );
    let _ = writeln!(
        out,
        "pub const HORSE_EYE_HEIGHT: f32 = {};",
        float_literal(facts.horse_eye_height)
    );
    for (name, value) in [
        ("SKELETON_HORSE_MAX_HEALTH", facts.skeleton_horse_max_health),
        (
            "SKELETON_HORSE_MOVEMENT_SPEED",
            facts.skeleton_horse_movement_speed,
        ),
        ("ZOMBIE_HORSE_MAX_HEALTH", facts.zombie_horse_max_health),
    ] {
        let _ = writeln!(out, "pub const {name}: f64 = {value:?};");
    }
    for (name, value) in [
        ("SKELETON_HORSE_BABY_WIDTH", facts.skeleton_horse_baby_width),
        (
            "SKELETON_HORSE_BABY_HEIGHT",
            facts.skeleton_horse_baby_height,
        ),
        (
            "SKELETON_HORSE_BABY_EYE_HEIGHT",
            facts.skeleton_horse_baby_eye_height,
        ),
        ("SKELETON_HORSE_EYE_HEIGHT", facts.skeleton_horse_eye_height),
        ("ZOMBIE_HORSE_BABY_WIDTH", facts.zombie_horse_baby_width),
        ("ZOMBIE_HORSE_BABY_HEIGHT", facts.zombie_horse_baby_height),
        (
            "ZOMBIE_HORSE_BABY_EYE_HEIGHT",
            facts.zombie_horse_baby_eye_height,
        ),
        ("ZOMBIE_HORSE_EYE_HEIGHT", facts.zombie_horse_eye_height),
    ] {
        let _ = writeln!(out, "pub const {name}: f32 = {};", float_literal(value));
    }
    for (name, id) in [
        ("HORSE_FLAGS", facts.horse_flags),
        ("HORSE_VARIANT", facts.horse_variant),
        ("HORSE_CHEST", facts.horse_chest),
        ("LLAMA_STRENGTH", facts.llama_strength),
        ("LLAMA_VARIANT", facts.llama_variant),
    ] {
        let _ = writeln!(out, "pub const {name}: u8 = {id};");
    }
    for (name, value) in [
        ("EYE_HEIGHT", facts.rabbit_eye_height),
        ("BABY_WIDTH", facts.rabbit_baby_width),
        ("BABY_HEIGHT", facts.rabbit_baby_height),
        ("BABY_EYE_HEIGHT", facts.rabbit_baby_eye_height),
    ] {
        let _ = writeln!(
            out,
            "pub const RABBIT_{name}: f32 = {};",
            float_literal(value)
        );
    }
    let _ = writeln!(
        out,
        "pub const RABBIT_VARIANT: u8 = {};",
        facts.rabbit_variant
    );
    for (name, value) in [
        ("MAX_HEALTH", facts.rabbit_max_health),
        ("MOVEMENT_SPEED", facts.rabbit_movement_speed),
        ("ATTACK_DAMAGE", facts.rabbit_attack_damage),
    ] {
        let _ = writeln!(out, "pub const RABBIT_{name}: f64 = {value:?};");
    }
    fox_facts(&mut out, facts);
    wolf_facts(&mut out, facts);
    golem_facts(&mut out, facts);
    for (name, value) in [
        ("PIG_BOOST_TIME", facts.pig_boost_time),
        ("PIG_VARIANT", facts.pig_variant),
        ("PIG_SOUND_VARIANT", facts.pig_sound_variant),
        ("SHEEP_WOOL", facts.sheep_wool),
        ("POLAR_BEAR_STANDING", facts.polar_bear_standing),
        ("PANDA_UNHAPPY", facts.panda_unhappy),
        ("PANDA_SNEEZE", facts.panda_sneeze),
        ("PANDA_EAT", facts.panda_eat),
        ("PANDA_MAIN_GENE", facts.panda_main_gene),
        ("PANDA_HIDDEN_GENE", facts.panda_hidden_gene),
        ("PANDA_FLAGS", facts.panda_flags),
        ("OCELOT_TRUSTING", facts.ocelot_trusting),
        ("IRON_GOLEM_FLAGS", facts.iron_golem_flags),
        ("SNOW_GOLEM_PUMPKIN", facts.snow_golem_pumpkin),
        ("CAT_VARIANT", facts.cat_variant),
        ("CAT_IS_LYING", facts.cat_is_lying),
        ("CAT_RELAX_STATE_ONE", facts.cat_relax_state_one),
        ("CAT_COLLAR", facts.cat_collar),
        ("CAT_SOUND_VARIANT", facts.cat_sound_variant),
        ("PARROT_VARIANT", facts.parrot_variant),
        ("GLOW_SQUID_DARK_TICKS", facts.glow_squid_dark_ticks),
        ("BAT_FLAGS", facts.bat_flags),
        ("PHANTOM_SIZE", facts.phantom_size),
        ("GUARDIAN_MOVING", facts.guardian_moving),
        ("GUARDIAN_ATTACK_TARGET", facts.guardian_attack_target),
        ("NAUTILUS_DASH", facts.nautilus_dash),
        ("ZOMBIE_NAUTILUS_VARIANT", facts.zombie_nautilus_variant),
        ("FISH_FROM_BUCKET", facts.fish_from_bucket),
        ("SALMON_VARIANT", facts.salmon_variant),
        ("TROPICAL_FISH_VARIANT", facts.tropical_fish_variant),
        ("PUFFERFISH_PUFF_STATE", facts.pufferfish_puff_state),
        ("CHICKEN_VARIANT", facts.chicken_variant),
        ("CHICKEN_SOUND_VARIANT", facts.chicken_sound_variant),
        ("ARMADILLO_STATE", facts.armadillo_state),
        ("GOAT_SCREAMING", facts.goat_screaming),
        ("GOAT_LEFT_HORN", facts.goat_left_horn),
        ("GOAT_RIGHT_HORN", facts.goat_right_horn),
        ("FROG_VARIANT", facts.frog_variant),
        ("FROG_TONGUE_TARGET", facts.frog_tongue_target),
        ("SNIFFER_STATE", facts.sniffer_state),
        ("SNIFFER_DROP_SEED_AT_TICK", facts.sniffer_drop_seed_at_tick),
        (
            "COPPER_GOLEM_WEATHER_STATE",
            facts.copper_golem_weather_state,
        ),
        ("COPPER_GOLEM_STATE", facts.copper_golem_state),
        ("TURTLE_HAS_EGG", facts.turtle_has_egg),
        ("TURTLE_LAYING_EGG", facts.turtle_laying_egg),
        ("DOLPHIN_GOT_FISH", facts.dolphin_got_fish),
        ("DOLPHIN_MOISTNESS", facts.dolphin_moistness),
        ("AXOLOTL_VARIANT", facts.axolotl_variant),
        ("AXOLOTL_PLAYING_DEAD", facts.axolotl_playing_dead),
        ("AXOLOTL_FROM_BUCKET", facts.axolotl_from_bucket),
    ] {
        let _ = writeln!(out, "pub const {name}: u8 = {value};");
    }
    // 蠹虫和末影螨的属性、寿命由官方类导出，别在运行时代码里写死。眼高在
    // `monsterFacts` 表里，和苦力怕 / 蜘蛛的在同一处生成。
    // Silverfish/endermite attributes and the life cap come from vanilla; their eye
    // heights are in `monsterFacts` alongside creepers and spiders.
    for (name, value) in [
        ("SILVERFISH_MAX_HEALTH", facts.silverfish_max_health),
        ("SILVERFISH_MOVEMENT_SPEED", facts.silverfish_movement_speed),
        ("SILVERFISH_ATTACK_DAMAGE", facts.silverfish_attack_damage),
        ("ENDERMITE_MAX_HEALTH", facts.endermite_max_health),
        ("ENDERMITE_MOVEMENT_SPEED", facts.endermite_movement_speed),
        ("ENDERMITE_ATTACK_DAMAGE", facts.endermite_attack_damage),
    ] {
        let _ = writeln!(out, "pub const {name}: f64 = {value:?};");
    }
    let _ = writeln!(
        out,
        "pub const ENDERMITE_MAX_LIFE: i32 = {};",
        facts.endermite_max_life
    );
    let _ = writeln!(
        out,
        "pub const ENDERMITE_XP_REWARD: i32 = {};",
        facts.endermite_xp_reward
    );
    let _ = writeln!(
        out,
        "pub const PARROT_SOUND_MAP_SIZE: i32 = {};",
        facts.parrot_sound_map_size
    );
    for (name, value) in [
        ("BEE_FLAGS", facts.bee_flags),
        ("BEE_ANGER_END_TIME", facts.bee_anger_end_time),
    ] {
        let _ = writeln!(out, "pub const {name}: u8 = {value};");
    }
    for (name, value) in [
        ("BEE_EYE_HEIGHT", facts.bee_eye_height),
        ("BEE_FLAP_DEGREES_PER_TICK", facts.bee_flap_degrees_per_tick),
    ] {
        let _ = writeln!(out, "pub const {name}: f32 = {};", float_literal(value));
    }
    for (name, value) in [
        ("BEE_MAX_HEALTH", facts.bee_max_health),
        ("BEE_FLYING_SPEED", facts.bee_flying_speed),
        ("BEE_MOVEMENT_SPEED", facts.bee_movement_speed),
        ("BEE_ATTACK_DAMAGE", facts.bee_attack_damage),
    ] {
        let _ = writeln!(out, "pub const {name}: f64 = {value:?};");
    }
    for (name, value) in [
        ("BEE_TICKS_PER_FLAP", facts.bee_ticks_per_flap),
        ("BEE_ANGER_MIN_SECONDS", facts.bee_anger_min_seconds),
        ("BEE_ANGER_MAX_SECONDS", facts.bee_anger_max_seconds),
        ("BEEHIVE_MAX_OCCUPANTS", facts.beehive_max_occupants),
        (
            "BEEHIVE_MIN_TICKS_NECTARLESS",
            facts.beehive_min_ticks_nectarless,
        ),
        ("BEEHIVE_MIN_TICKS_NECTAR", facts.beehive_min_ticks_nectar),
        ("BEEHIVE_REENTER_TICKS", facts.beehive_reenter_ticks),
    ] {
        let _ = writeln!(out, "pub const {name}: i32 = {value};");
    }
    let _ = writeln!(
        out,
        "pub const TROPICAL_FISH_COMMON_VARIANTS: &[i32] = &{:?};",
        facts.tropical_fish_common_variants
    );
    for (name, value) in [
        ("PIG_VARIANT_SERIALIZER", facts.pig_variant_serializer),
        (
            "PIG_SOUND_VARIANT_SERIALIZER",
            facts.pig_sound_variant_serializer,
        ),
        (
            "CHICKEN_VARIANT_SERIALIZER",
            facts.chicken_variant_serializer,
        ),
        (
            "CHICKEN_SOUND_VARIANT_SERIALIZER",
            facts.chicken_sound_variant_serializer,
        ),
        (
            "ARMADILLO_STATE_SERIALIZER",
            facts.armadillo_state_serializer,
        ),
        ("FROG_VARIANT_SERIALIZER", facts.frog_variant_serializer),
        (
            "FROG_TONGUE_TARGET_SERIALIZER",
            facts.frog_tongue_target_serializer,
        ),
        ("SNIFFER_STATE_SERIALIZER", facts.sniffer_state_serializer),
        (
            "COPPER_GOLEM_WEATHER_STATE_SERIALIZER",
            facts.copper_golem_weather_state_serializer,
        ),
        (
            "COPPER_GOLEM_STATE_SERIALIZER",
            facts.copper_golem_state_serializer,
        ),
        (
            "ZOMBIE_NAUTILUS_VARIANT_SERIALIZER",
            facts.zombie_nautilus_variant_serializer,
        ),
    ] {
        let _ = writeln!(out, "pub const {name}: i32 = {value};");
    }
    let _ = writeln!(
        out,
        "pub const CUBE_MOB_SIZE: u8 = {};",
        facts.cube_mob_size
    );
    let _ = writeln!(
        out,
        "pub const SULFUR_CUBE_MAX_FUSE: u8 = {};",
        facts.sulfur_cube_max_fuse
    );
    let _ = writeln!(
        out,
        "pub const SULFUR_CUBE_FROM_BUCKET: u8 = {};",
        facts.sulfur_cube_from_bucket
    );
    let _ = writeln!(
        out,
        "pub const SULFUR_CUBE_EYE_HEIGHT: f32 = {};",
        float_literal(facts.sulfur_cube_eye_height)
    );
    let _ = writeln!(
        out,
        "pub const SULFUR_CUBE_SPAWN_DIMENSIONS_SCALE: f32 = {};",
        float_literal(facts.sulfur_cube_spawn_dimensions_scale)
    );
    let _ = writeln!(
        out,
        "pub const SLIME_EYE_HEIGHT: f32 = {};",
        float_literal(facts.slime_eye_height)
    );
    // `Creaking` 的元数据 / 属性常量由官方类的字节码顺序与 `createAttributes()` 得出。
    for (name, value) in [
        ("CREAKING_CAN_MOVE", 16),
        ("CREAKING_IS_ACTIVE", 17),
        ("CREAKING_IS_TEARING_DOWN", 18),
        ("CREAKING_HOME_POS", 19),
    ] {
        let _ = writeln!(out, "pub const {name}: u8 = {value};");
    }
    for (name, value) in [
        ("CREAKING_MAX_HEALTH", 1.0),
        ("CREAKING_MOVEMENT_SPEED", 0.4000000059604645),
        ("CREAKING_ATTACK_DAMAGE", 3.0),
        ("CREAKING_FOLLOW_RANGE", 32.0),
        ("CREAKING_STEP_HEIGHT", 1.0625),
    ] {
        let _ = writeln!(out, "pub const {name}: f64 = {value:?};");
    }
    let _ = writeln!(out, "pub const CREAKING_EYE_HEIGHT: f32 = 2.3;");
    mooshroom_facts(&mut out, facts);
    // 敌对生物自己定义的元数据 index 和眼高，按常量名排序。
    // Hostile-mob metadata indices and eye heights, sorted by constant name.
    for (name, id) in &data.monster_facts.data_ids {
        let _ = writeln!(out, "pub const {name}: u8 = {id};");
    }
    for (name, eye) in &data.monster_facts.eye_heights {
        let _ = writeln!(out, "pub const {name}: f32 = {};", float_literal(*eye));
    }
    out
}

/// 哞菇的元数据 index 和「花 → 迷之炖菜效果」表（官方 `SuspiciousEffectHolder`）。
///
/// The mooshroom metadata index and the flower → suspicious stew effects table
/// (vanilla `SuspiciousEffectHolder`).
fn mooshroom_facts(out: &mut String, facts: &crate::extract::ProjectileFacts) {
    let _ = writeln!(
        out,
        "pub const MOOSHROOM_TYPE: u8 = {};",
        facts.mooshroom_type
    );
    let _ = writeln!(
        out,
        "/// `SuspiciousEffectHolder`：(物品 ID, [(效果 ID, 刻数)])，按物品 ID 升序。"
    );
    let _ = writeln!(out, "pub static STEW_FLOWERS: &[(i32, &[(i32, i32)])] = &[");
    for (item, effects) in &facts.stew_flowers {
        let list: Vec<String> = effects
            .iter()
            .map(|[effect, duration]| format!("({effect}, {duration})"))
            .collect();
        let _ = writeln!(out, "    ({item}, &[{}]),", list.join(", "));
    }
    let _ = writeln!(out, "];");
}

/// 狼的尺寸、元数据下标（含 `TamableAnimal` 的两项）和属性。
///
/// The wolf dimensions, metadata indices (with the two `TamableAnimal` ones)
/// and attributes.
fn wolf_facts(out: &mut String, facts: &crate::extract::ProjectileFacts) {
    for (name, value) in [
        ("WOLF_EYE_HEIGHT", facts.wolf_eye_height),
        ("WOLF_BABY_WIDTH", facts.wolf_baby_width),
        ("WOLF_BABY_HEIGHT", facts.wolf_baby_height),
        ("WOLF_BABY_EYE_HEIGHT", facts.wolf_baby_eye_height),
    ] {
        let _ = writeln!(out, "pub const {name}: f32 = {};", float_literal(value));
    }
    for (name, value) in [
        ("TAME_FLAGS", facts.tame_flags),
        ("TAME_OWNER", facts.tame_owner),
        ("WOLF_INTERESTED", facts.wolf_interested),
        ("WOLF_COLLAR", facts.wolf_collar),
        ("WOLF_ANGER_END_TIME", facts.wolf_anger_end_time),
        ("WOLF_VARIANT", facts.wolf_variant),
        ("WOLF_SOUND_VARIANT", facts.wolf_sound_variant),
    ] {
        let _ = writeln!(out, "pub const {name}: u8 = {value};");
    }
    for (name, value) in [
        ("WOLF_MAX_HEALTH", facts.wolf_max_health),
        ("WOLF_MOVEMENT_SPEED", facts.wolf_movement_speed),
        ("WOLF_ATTACK_DAMAGE", facts.wolf_attack_damage),
    ] {
        let _ = writeln!(out, "pub const {name}: f64 = {value:?};");
    }
}

/// 两种傀儡的属性、眼高和 `Crackiness.GOLEM` 的裂纹阈值。
///
/// Golem attributes, eye heights and `Crackiness.GOLEM` thresholds.
fn golem_facts(out: &mut String, facts: &crate::extract::ProjectileFacts) {
    for (name, value) in [
        ("IRON_GOLEM_EYE_HEIGHT", facts.iron_golem_eye_height),
        ("SNOW_GOLEM_EYE_HEIGHT", facts.snow_golem_eye_height),
        ("GOLEM_CRACKINESS_LOW", facts.golem_crackiness_low),
        ("GOLEM_CRACKINESS_MEDIUM", facts.golem_crackiness_medium),
        ("GOLEM_CRACKINESS_HIGH", facts.golem_crackiness_high),
    ] {
        let _ = writeln!(out, "pub const {name}: f32 = {};", float_literal(value));
    }
    for (name, value) in [
        ("IRON_GOLEM_MAX_HEALTH", facts.iron_golem_max_health),
        ("IRON_GOLEM_MOVEMENT_SPEED", facts.iron_golem_movement_speed),
        (
            "IRON_GOLEM_KNOCKBACK_RESISTANCE",
            facts.iron_golem_knockback_resistance,
        ),
        ("IRON_GOLEM_ATTACK_DAMAGE", facts.iron_golem_attack_damage),
        ("IRON_GOLEM_STEP_HEIGHT", facts.iron_golem_step_height),
        ("SNOW_GOLEM_MAX_HEALTH", facts.snow_golem_max_health),
        ("SNOW_GOLEM_MOVEMENT_SPEED", facts.snow_golem_movement_speed),
    ] {
        let _ = writeln!(out, "pub const {name}: f64 = {value:?};");
    }
}

/// 狐狸的尺寸、元数据下标和属性。
///
/// The fox dimensions, metadata indices and attributes.
fn fox_facts(out: &mut String, facts: &crate::extract::ProjectileFacts) {
    for (name, value) in [
        ("EYE_HEIGHT", facts.fox_eye_height),
        ("BABY_WIDTH", facts.fox_baby_width),
        ("BABY_HEIGHT", facts.fox_baby_height),
        ("BABY_EYE_HEIGHT", facts.fox_baby_eye_height),
    ] {
        let _ = writeln!(out, "pub const FOX_{name}: f32 = {};", float_literal(value));
    }
    for (name, value) in [
        ("TRUSTED_0", facts.fox_trusted0),
        ("TRUSTED_1", facts.fox_trusted1),
        ("TYPE", facts.fox_type),
        ("FLAGS", facts.fox_flags),
    ] {
        let _ = writeln!(out, "pub const FOX_{name}: u8 = {value};");
    }
    for (name, value) in [
        ("MAX_HEALTH", facts.fox_max_health),
        ("MOVEMENT_SPEED", facts.fox_movement_speed),
        ("ATTACK_DAMAGE", facts.fox_attack_damage),
        ("SAFE_FALL_DISTANCE", facts.fox_safe_fall_distance),
        ("FOLLOW_RANGE", facts.fox_follow_range),
    ] {
        let _ = writeln!(out, "pub const FOX_{name}: f64 = {value:?};");
    }
}

/// 药水注册表每条药水的效果，下标是 `minecraft:potion` 的注册表 ID。
///
/// The effects of each potion, indexed by the `minecraft:potion` registry id.
fn potions_file(data: &VersionData) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// 一条药水效果：(`minecraft:mob_effect` ID、刻数、等级)。"
    );
    let _ = writeln!(out, "pub static EFFECTS: &[&[(i32, i32, i32)]] = &[");
    for effects in &data.projectile_facts.potion_effects {
        let _ = write!(out, "    &[");
        for (index, [effect, duration, amplifier]) in effects.iter().enumerate() {
            if index != 0 {
                let _ = write!(out, ", ");
            }
            let _ = write!(out, "({effect}, {duration}, {amplifier})");
        }
        let _ = writeln!(out, "],");
    }
    let _ = writeln!(out, "];");
    let _ = writeln!(out);
    let _ = writeln!(out, "/// 药水 ID 对应的效果；越界时返回 `None`。");
    let _ = writeln!(
        out,
        "pub fn effects(potion: i32) -> Option<&'static [(i32, i32, i32)]> {{"
    );
    let _ = writeln!(
        out,
        "    usize::try_from(potion).ok().and_then(|id| EFFECTS.get(id)).copied()"
    );
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "/// 状态效果注册表中各条目的 RGB 色值。");
    let _ = writeln!(out, "///");
    let _ = writeln!(out, "/// RGB colours indexed by mob-effect registry ID.");
    let _ = writeln!(
        out,
        "pub static EFFECT_COLORS: &[i32] = &{:?};",
        data.projectile_facts.effect_colors
    );
    out
}

/// 一个注册表按 ID 排列的条目，先找同步注册表，再找内置注册表。
fn registry_entries<'a>(data: &'a VersionData, registry: &str) -> Option<&'a [String]> {
    data.synced_registries
        .iter()
        .find(|candidate| candidate.name == registry)
        .map(|found| found.entries.as_slice())
        .or_else(|| data.builtin_registries.get(registry).map(Vec::as_slice))
}

/// 把一个注册表的条目写成常量，数字 ID 就是条目在列表里的位置。
fn write_registry_ids(out: &mut String, data: &VersionData, module: &str, registry: &str) {
    let entries = registry_entries(data, registry).unwrap_or(&[]);
    let _ = writeln!(out, "pub mod {module} {{");
    let _ = writeln!(out, "    pub const TOTAL: u32 = {};", entries.len());
    let _ = writeln!(
        out,
        "    /// 条目名，下标就是注册表 ID。\n    pub static NAMES: &[&str] = &[{}];",
        entries
            .iter()
            .map(|name| format!("{name:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    for (id, name) in entries.iter().enumerate() {
        let _ = writeln!(out, "    pub const {}: i32 = {id};", constant_name(name));
    }
    // 存档里按注册名读写方块实体、流体和计划刻，两个方向都要查表。
    let _ = writeln!(out, "    /// 注册名对应的 ID。");
    let _ = writeln!(
        out,
        "    pub fn by_name(name: &str) -> Option<i32> {{ NAMES.iter().position(|entry| *entry == name).and_then(|id| i32::try_from(id).ok()) }}"
    );
    let _ = writeln!(out, "    /// ID 对应的注册名，ID 越界时返回 `None`。");
    let _ = writeln!(
        out,
        "    pub fn name_of(id: i32) -> Option<&'static str> {{ usize::try_from(id).ok().and_then(|id| NAMES.get(id)).copied() }}"
    );
    let _ = writeln!(out, "}}\n");
}

/// 命令参数类型在 `commands` 包里的数字 ID，由官方注册表导出。
///
/// Numeric ids of command argument types in the `commands` packet, exported from the official registry.
fn command_argument_types_file(data: &VersionData) -> String {
    let mut out = String::new();
    write_registry_ids(
        &mut out,
        data,
        "argument_type",
        COMMAND_ARGUMENT_TYPE_REGISTRY,
    );
    out
}

/// 一个注册表下的标签：名字 → 它在 `TagGroup` 里的下标。
type TagIndexes<'a> = BTreeMap<&'a str, usize>;

fn tag_group_index(groups: &[TagGroup], registry: &str) -> Result<usize, String> {
    groups
        .iter()
        .position(|group| group.registry == registry)
        .ok_or_else(|| format!("标签里没有 {registry}"))
}

fn tag_indexes<'a>(groups: &'a [TagGroup], registry: &str) -> Result<TagIndexes<'a>, String> {
    let group = &groups[tag_group_index(groups, registry)?];
    Ok(group
        .tags
        .iter()
        .enumerate()
        .map(|(index, tag)| (tag.name.as_str(), index))
        .collect())
}

/// 给一个注册表的标签写常量，查询时靠下标，不用比较名字。
fn write_tag_constants(
    out: &mut String,
    groups: &[TagGroup],
    module: &str,
    type_name: &str,
    registry: &str,
) -> Result<(), String> {
    let group_index = tag_group_index(groups, registry)?;
    let _ = writeln!(out, "pub mod {module} {{");
    let _ = writeln!(out, "    use crate::{type_name};\n");
    let _ = writeln!(out, "    /// 这些标签在 [`super::TAG_GROUPS`] 里的下标。");
    let _ = writeln!(out, "    pub const GROUP: usize = {group_index};\n");
    for (index, tag) in groups[group_index].tags.iter().enumerate() {
        let _ = writeln!(
            out,
            "    pub const {}: {type_name} = {type_name} {{ name: {:?}, index: {index} }};",
            constant_name(&tag.name),
            tag.name
        );
    }
    let _ = writeln!(out, "}}\n");
    Ok(())
}

fn tags_file(data: &VersionData) -> Result<String, String> {
    let mut out = String::new();
    let _ = writeln!(out, "use crate::{{Tag, TagGroup}};\n");
    write_tag_constants(
        &mut out,
        &data.tags,
        "block_tags",
        "BlockTag",
        BLOCK_REGISTRY,
    )?;
    write_tag_constants(&mut out, &data.tags, "item_tags", "ItemTag", ITEM_REGISTRY)?;
    write_tag_constants(
        &mut out,
        &data.tags,
        "fluid_tags",
        "FluidTag",
        FLUID_REGISTRY,
    )?;

    let _ = writeln!(out, "/// 配置阶段要发给客户端的标签。");
    let _ = writeln!(out, "pub const TAG_GROUPS: &[TagGroup] = &[");
    for group in &data.tags {
        let _ = writeln!(
            out,
            "    TagGroup {{ registry: {:?}, tags: &[",
            group.registry
        );
        for tag in &group.tags {
            let _ = writeln!(
                out,
                "        Tag {{ name: {:?}, ids: &{:?} }},",
                tag.name, tag.ids
            );
        }
        let _ = writeln!(out, "    ] }},");
    }
    let _ = writeln!(out, "];");
    Ok(out)
}

/// 注册表包括内置进度未用到的触发器。原文保留对象成员和 requirements 的顺序。
/// The registry includes unused triggers. Preserve member and requirement order in definitions.
fn advancement_data(data: &VersionData) -> Result<String, String> {
    let triggers = data
        .builtin_registries
        .get("minecraft:trigger_type")
        .filter(|entries| !entries.is_empty())
        .ok_or("缺少进度触发器注册表")?;
    if data.advancements.is_empty() {
        return Err("没有进度定义".to_owned());
    }
    let mut definitions = BTreeMap::new();
    for (id, raw) in &data.advancements {
        let definition: serde_json::Map<String, serde_json::Value> = serde_json::from_str(raw)
            .map_err(|error| format!("进度 {id} 不是合法的 JSON 对象：{error}"))?;
        definitions.insert(id, definition);
    }
    let table = serde_json::json!({ "triggers": triggers, "advancements": definitions });
    serde_json::to_string_pretty(&table)
        .map(|json| format!("{json}\n"))
        .map_err(|error| error.to_string())
}

/// 战利品表、它的条件注册表和方块到掉落表的对应，都是官方数据包里的原文。
fn loot_file(data: &VersionData) -> Result<String, String> {
    for (name, text) in &data.loot_tables {
        serde_json::from_str::<serde_json::Value>(text)
            .map_err(|error| format!("战利品表 {name} 不是合法的 JSON：{error}"))?;
    }

    let mut block_tables = Vec::new();
    for block in &data.blocks {
        let Some(table) = &block.loot_table else {
            continue;
        };
        if !data.loot_tables.contains_key(table) {
            return Err(format!("{} 的掉落表 {table} 不存在", block.name));
        }
        block_tables.push((block.name.as_str(), table.as_str()));
    }
    // 查找用二分，键必须按字典序。方块注册表的顺序不是字典序。
    // Binary search needs lexicographic keys. The block registry is not sorted that way.
    block_tables.sort_by(|left, right| left.0.cmp(right.0));

    let mut out = String::new();
    let _ = writeln!(
        out,
        "//! 官方数据包里的战利品表原文。解析和求值在 `mc-bamboo-loot`。\n"
    );
    write_string_map(
        &mut out,
        "战利品表：名字 → 官方 JSON 原文。",
        "LOOT_TABLES",
        &data.loot_tables,
    );
    write_string_map(
        &mut out,
        "`predicate` 注册表：战利品条件，战利品表用名字引用它们。",
        "LOOT_PREDICATES",
        &data.loot_predicates,
    );
    write_string_map(
        &mut out,
        "`context_int_provider` 注册表：战利品表按名字引用的整数提供器。",
        "CONTEXT_INT_PROVIDERS",
        &data.context_int_providers,
    );
    write_string_map(
        &mut out,
        "`context_float_provider` 注册表：战利品表按名字引用的浮点提供器。",
        "CONTEXT_FLOAT_PROVIDERS",
        &data.context_float_providers,
    );
    write_string_map(
        &mut out,
        "官方数据包里的附魔定义原文：名字 → JSON。",
        "ENCHANTMENTS",
        &data.enchantments,
    );
    write_string_map(
        &mut out,
        "官方数据包里的烧炼配方原文：名字 → JSON，只有 `minecraft:smelting`。",
        "SMELTING_RECIPES",
        &data.smelting_recipes,
    );

    let mut instant_effects = data.instant_mob_effects.clone();
    instant_effects.sort();
    let _ = writeln!(out, "/// `MobEffect.isInstantaneous()` 为真的效果。");
    let _ = writeln!(
        out,
        "pub static INSTANT_MOB_EFFECTS: &[&str] = &{instant_effects:?};\n"
    );
    let _ = writeln!(out, "/// 这个效果是不是瞬时的。");
    let _ = writeln!(
        out,
        "pub fn mob_effect_is_instantaneous(name: &str) -> bool {{ INSTANT_MOB_EFFECTS.binary_search(&name).is_ok() }}\n"
    );

    let _ = writeln!(out, "/// 方块 → 它的掉落表。没有掉落表的方块不在这里。");
    let _ = writeln!(out, "pub static BLOCK_LOOT_TABLES: &[(&str, &str)] = &[");
    for (block, table) in &block_tables {
        let _ = writeln!(out, "    ({block:?}, {table:?}),");
    }
    let _ = writeln!(out, "];\n");

    let _ = writeln!(out, "/// 按名字查战利品表，名字要带命名空间。");
    let _ = writeln!(
        out,
        "pub fn loot_table(name: &str) -> Option<&'static str> {{ lookup(LOOT_TABLES, name) }}\n"
    );
    let _ = writeln!(out, "/// 按名字查战利品条件。");
    let _ = writeln!(
        out,
        "pub fn loot_predicate(name: &str) -> Option<&'static str> {{ lookup(LOOT_PREDICATES, name) }}\n"
    );
    let _ = writeln!(out, "/// 按名字查整数提供器。");
    let _ = writeln!(
        out,
        "pub fn context_int_provider(name: &str) -> Option<&'static str> {{ lookup(CONTEXT_INT_PROVIDERS, name) }}\n"
    );
    let _ = writeln!(out, "/// 按名字查浮点提供器。");
    let _ = writeln!(
        out,
        "pub fn context_float_provider(name: &str) -> Option<&'static str> {{ lookup(CONTEXT_FLOAT_PROVIDERS, name) }}\n"
    );
    let _ = writeln!(out, "/// 按名字查附魔定义。");
    let _ = writeln!(
        out,
        "pub fn enchantment(name: &str) -> Option<&'static str> {{ lookup(ENCHANTMENTS, name) }}\n"
    );
    let _ = writeln!(out, "/// 按名字查烧炼配方。");
    let _ = writeln!(
        out,
        "pub fn smelting_recipe(name: &str) -> Option<&'static str> {{ lookup(SMELTING_RECIPES, name) }}\n"
    );
    let _ = writeln!(out, "/// 按方块查掉落表。");
    let _ = writeln!(
        out,
        "pub fn block_loot_table(block: &str) -> Option<&'static str> {{ lookup(BLOCK_LOOT_TABLES, block) }}"
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "fn lookup(list: &'static [(&'static str, &'static str)], name: &str) -> Option<&'static str> {{"
    );
    let _ = writeln!(
        out,
        "    list.binary_search_by(|(key, _)| key.cmp(&name)).ok().map(|index| list[index].1)"
    );
    let _ = writeln!(out, "}}");
    Ok(out)
}

/// 写一张按键排序的名字表。`BTreeMap` 的顺序就是二分查找需要的顺序。
fn write_string_map(out: &mut String, doc: &str, name: &str, map: &BTreeMap<String, String>) {
    let _ = writeln!(out, "/// {doc}");
    let _ = writeln!(out, "pub static {name}: &[(&str, &str)] = &[");
    for (key, value) in map {
        let _ = writeln!(out, "    ({key:?}, {value:?}),");
    }
    let _ = writeln!(out, "];\n");
}

/// 一个标签文件的条目，写成 `TagSource.entries` 里的一条：`#` 开头是引用别的标签，
/// 末尾的 `?` 是 `required: false`。
///
/// One tag-file entry as it appears in `TagSource.entries`: a leading `#` references
/// another tag and a trailing `?` means `required: false`.
fn tag_source_entry(value: &serde_json::Value) -> Option<String> {
    let (text, required) = match value {
        serde_json::Value::String(text) => (text.as_str(), true),
        serde_json::Value::Object(fields) => (
            fields.get("id")?.as_str()?,
            fields
                .get("required")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true),
        ),
        _ => return None,
    };
    let (hash, name) = match text.strip_prefix('#') {
        Some(name) => ("#", name),
        None => ("", text),
    };
    let name = if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    };
    Some(format!("{hash}{name}{}", if required { "" } else { "?" }))
}

/// 发给客户端的那些注册表的标签原文（`data/minecraft/tags/<注册表>/**.json`，引用没展开）。
/// 每组里标签的顺序和 `TAG_GROUPS` 相同，所以内置标签的下标不变；数据包覆盖标签时在这
/// 一层上叠，照官方 `TagLoader` 展开。
///
/// The raw tag files of the registries sent to clients
/// (`data/minecraft/tags/<registry>/**.json`, references unresolved). Tags keep the order
/// of `TAG_GROUPS` within each group, so built-in tag indexes stay put; data pack
/// overrides stack on this layer and resolve as official `TagLoader` does.
fn tag_sources_file(data: &VersionData) -> Result<String, String> {
    let mut out = String::new();
    out.push_str(
        "//! 内置标签文件的原文：注册表 → 标签 → 条目（`#` 是引用，末尾 `?` 是非必需）。\n\
         //!\n\
         //! Raw built-in tag files: registry → tag → entries (`#` is a reference, a\n\
         //! trailing `?` means not required).\n\n\
         use crate::tag_set::{TagSource, TagSourceGroup};\n\n\
         pub const TAG_SOURCES: &[TagSourceGroup] = &[\n",
    );
    for group in &data.tags {
        let directory = group
            .registry
            .strip_prefix("minecraft:")
            .unwrap_or(&group.registry);
        let _ = writeln!(
            out,
            "    TagSourceGroup {{ registry: {:?}, tags: &[",
            group.registry
        );
        for tag in &group.tags {
            let (namespace, path) = tag
                .name
                .split_once(':')
                .ok_or_else(|| format!("tag {} has no namespace", tag.name))?;
            let key = format!("{namespace}:{directory}/{path}");
            let raw = data
                .tag_sources
                .get(&key)
                .ok_or_else(|| format!("no tag file for {key}"))?;
            let value: serde_json::Value = serde_json::from_str(raw)
                .map_err(|error| format!("bad tag file {key}: {error}"))?;
            let entries = value
                .get("values")
                .and_then(|value| value.as_array())
                .ok_or_else(|| format!("tag file {key} has no values"))?
                .iter()
                .map(|entry| {
                    tag_source_entry(entry).ok_or_else(|| format!("bad entry in tag file {key}"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let _ = writeln!(
                out,
                "        TagSource {{ name: {:?}, entries: &{:?} }},",
                tag.name, entries
            );
        }
        let _ = writeln!(out, "    ] }},");
    }
    out.push_str("];\n");
    out.push('\n');
    out.push_str("/// 初次加载前已绑定的标签。\n/// Tags bound before the first pack load.\n#[rustfmt::skip]\npub const BOOTSTRAP_TAGS: &[crate::TagGroup] = &[\n");
    for group in &data.bootstrap_tags {
        let _ = writeln!(
            out,
            "    crate::TagGroup {{ registry: {:?}, tags: &[",
            group.registry
        );
        for tag in &group.tags {
            let _ = writeln!(
                out,
                "        crate::Tag {{ name: {:?}, ids: &{:?} }},",
                tag.name, tag.ids
            );
        }
        out.push_str("    ] },\n");
    }
    out.push_str("];\n");
    Ok(out)
}

/// 官方 `data/minecraft/tags/worldgen/structure/*.json`。`exploration_map` 的
/// `destination` 可能是这里的标签名，世界侧按名字把标签展开成结构名。
///
/// Official `data/minecraft/tags/worldgen/structure/*.json`. An
/// `exploration_map` destination may be one of these tags; the world side
/// expands it into structure names.
fn structure_map_tags_file(data: &VersionData) -> Result<String, String> {
    let mut out = String::new();
    out.push_str(
        "//! 结构标签：名字 → 标签里的结构名，按名字排序。\n\
         //!\n\
         //! Structure tags: name → contained structure names, sorted by name.\n\n\
         pub static STRUCTURE_TAGS: &[(&str, &[&str])] = &[\n",
    );
    for (name, raw) in &data.structure_map_tags {
        let value: serde_json::Value = serde_json::from_str(raw)
            .map_err(|error| format!("bad structure tag {name}: {error}"))?;
        let values = value
            .get("values")
            .and_then(|value| value.as_array())
            .ok_or_else(|| format!("structure tag {name} has no values"))?;
        let mut names: Vec<&str> = values.iter().filter_map(|value| value.as_str()).collect();
        names.sort_unstable();
        let _ = writeln!(out, "    ({name:?}, &[");
        for entry in names {
            let _ = writeln!(out, "        {entry:?},");
        }
        out.push_str("    ]),\n");
    }
    out.push_str("];\n");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_coverage_matches_the_generated_registry_in_both_directions() {
        let mut packets = BTreeMap::<String, PacketReport>::new();
        for line in include_str!("../../../docs/coverage.md").lines() {
            let mut columns = line.split('|').map(str::trim).skip(1);
            let (Some(state), Some(direction @ ("serverbound" | "clientbound"))) =
                (columns.next(), columns.next())
            else {
                continue;
            };
            let protocol_id = columns.next().unwrap().parse().unwrap();
            let name = columns.next().unwrap().trim_matches('`');
            for _ in 0..3 {
                assert!(!columns.next().unwrap().is_empty(), "{line}");
            }
            let entries = packets
                .entry(state.to_owned())
                .or_default()
                .entry(direction.to_owned())
                .or_default();
            let entry = crate::extract::PacketEntry { protocol_id };
            assert!(entries.insert(name.to_owned(), entry).is_none(), "{line}");
        }
        assert_eq!(
            format!("{HEADER}{}", packets_file(&packets)),
            include_str!("../../../crates/mc-bamboo-data/src/generated/packets.rs")
        );
    }

    /// 官方 26.3 运行时 `NormalNoise.Parameters.baseAmplitude` 的位模式，
    /// 由 `Double.doubleToRawLongBits` 读出。这几条是 17 位有效数字的十进制串，
    /// 解析器只要换成不做正确舍入的快路径，就会全部低 1 ulp。
    const OFFICIAL_NOISE_AMPLITUDES: &[(&str, &str, u64)] = &[
        (
            "minecraft:jagged",
            "1.0383104856073737",
            0x3ff0_9ceb_74ac_70d7,
        ),
        (
            "minecraft:nether/temperature",
            "0.9494731054427981",
            0x3fee_6215_6c09_de3a,
        ),
        (
            "minecraft:nether/vegetation",
            "0.9494731054427981",
            0x3fee_6215_6c09_de3a,
        ),
        (
            "minecraft:offset",
            "0.9381732587751005",
            0x3fee_0583_ed0d_7735,
        ),
        (
            "minecraft:pillar",
            "0.9494731054427981",
            0x3fee_6215_6c09_de3a,
        ),
        (
            "minecraft:ridge",
            "0.9147152149950137",
            0x3fed_4558_d7b1_d486,
        ),
    ];

    /// `preserve_order` 打开时 `Value` 的键是插入顺序，关闭时是字母序。写出前
    /// 必须递归排序，否则默认特性的 `generate` 会把 `worldgen.json` 整个重排。
    #[test]
    fn worldgen_keys_are_sorted_before_writing() {
        let text = include_str!("../../../crates/mc-bamboo-data/src/generated/worldgen.json");
        let value: serde_json::Value = serde_json::from_str(text).unwrap();
        fn check(value: &serde_json::Value, path: &str) {
            match value {
                serde_json::Value::Object(map) => {
                    let keys: Vec<&String> = map.keys().collect();
                    let mut sorted = keys.clone();
                    sorted.sort_unstable();
                    assert_eq!(keys, sorted, "{path} 的键没有按字母序");
                    for (key, child) in map {
                        check(child, &format!("{path}/{key}"));
                    }
                }
                serde_json::Value::Array(items) => {
                    for (index, child) in items.iter().enumerate() {
                        check(child, &format!("{path}[{index}]"));
                    }
                }
                _ => {}
            }
        }
        check(&value, "worldgen");
    }

    /// 重跑 `generate` / `extract` 后生成文件必须逐字符不变，文件头也只出现一次。
    /// 把提交的文件里的 SNBT 喂回排版函数，再连 HEADER 一起和文件本身比较。
    #[test]
    fn the_saved_world_file_round_trips_through_the_generator() {
        let committed = include_str!("../../../crates/mc-bamboo-data/src/generated/saved_world.rs");
        let prefix = "pub const WORLD_GEN_SETTINGS: &str = r#\"";
        let (_, rest) = committed.split_once(prefix).unwrap();
        let (snbt, _) = rest.split_once("\"#;").unwrap();
        assert_eq!(format!("{HEADER}{}", saved_world_file(snbt)), committed);
        assert_eq!(committed.matches(HEADER.trim()).count(), 1);
    }

    /// `mod.rs` 由生成流程重写，漏一个模块就会让引用这个文件的 crate 编译不过。
    /// 直接对照 `generated/` 里的 .rs 文件，防止下一个手工加的文件又被删掉。
    #[test]
    fn the_module_list_contains_every_generated_file() {
        let modules = module_file();
        let lines: Vec<&str> = modules.lines().collect();
        let mut sorted = lines.clone();
        sorted.sort_unstable();
        assert_eq!(lines, sorted, "模块列表要按字母序");

        let dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/mc-bamboo-data/src/generated");
        for entry in fs::read_dir(&dir).unwrap() {
            let name = entry.unwrap().file_name();
            let name = name.to_string_lossy();
            let Some(stem) = name.strip_suffix(".rs") else {
                continue;
            };
            if stem == "mod" {
                continue;
            }
            assert!(
                lines.contains(&format!("pub mod {stem};").as_str()),
                "mod.rs 漏了 {name}"
            );
        }
        assert!(lines.contains(&"pub mod saved_world;"), "{modules}");
    }

    #[test]
    fn official_decimals_round_trip_to_the_runtime_bits() {
        let mut noise = serde_json::Map::new();
        for &(name, text, _) in OFFICIAL_NOISE_AMPLITUDES {
            let mut entry = serde_json::Map::new();
            entry.insert(
                "base_amplitude".to_owned(),
                serde_json::from_str::<serde_json::Value>(text).unwrap(),
            );
            noise.insert(name.to_owned(), serde_json::Value::Object(entry));
        }
        let value = serde_json::Value::Object(noise);
        let json = serde_json::to_string_pretty(&value).unwrap();
        let reread: serde_json::Value = serde_json::from_str(&json).unwrap();

        for &(name, _, expected) in OFFICIAL_NOISE_AMPLITUDES {
            let written = reread[name]["base_amplitude"].as_f64().unwrap();
            assert_eq!(written.to_bits(), expected, "{name} 的 double 往返丢了精度");
        }
        check_worldgen_floats(&value, &json).unwrap();
    }

    #[test]
    fn the_embedded_worldgen_file_has_the_official_noise_amplitudes() {
        // 生成文件本身也过一遍同样的读回路径，防止有人手工把值改回旧文本。
        let text = include_str!("../../../crates/mc-bamboo-data/src/generated/worldgen.json");
        let worldgen: serde_json::Value = serde_json::from_str(text).unwrap();
        for &(name, _, expected) in OFFICIAL_NOISE_AMPLITUDES {
            let value = worldgen["noise"][name]["base_amplitude"].as_f64().unwrap();
            assert_eq!(value.to_bits(), expected, "{name} 的振幅和官方不一致");
        }
        check_worldgen_floats(&worldgen, &serde_json::to_string_pretty(&worldgen).unwrap())
            .unwrap();
    }

    /// 写文件前的校验要能抓住只差一个最低位的改写。
    #[test]
    fn the_round_trip_check_rejects_a_one_ulp_edit() {
        let original: serde_json::Value = serde_json::from_str(
            r#"{"noise": {"jagged": {"base_amplitude": 1.0383104856073737}}}"#,
        )
        .unwrap();
        let edited = r#"{"noise": {"jagged": {"base_amplitude": 1.0383104856073735}}}"#;
        let error = check_worldgen_floats(&original, edited).unwrap_err();
        assert!(error.contains("base_amplitude"), "{error}");
        assert!(error.contains("丢了精度"), "{error}");
    }

    fn block(name: &str, states: &[u32]) -> Block {
        Block {
            name: name.to_owned(),
            states: states.to_vec(),
            default_state: states.first().copied().unwrap_or_default(),
            item: 0,
            has_collision: false,
            has_fluid: false,
            two_blocks: false,
            push_reaction: "push_pull".to_owned(),
            unbreakable: false,
            block_entity_type: None,
            class: "Block".to_owned(),
            ancestors: Vec::new(),
            properties: Vec::new(),
            fields: Vec::new(),
            instrument: "harp".to_owned(),
            dynamic_shape: false,
            loot_table: None,
            speed_factor: 1.0,
            bounce_restitution: 0.0,
            explosion_resistance: 0.0,
            offset: None,
            destroy_time: 0.0,
            requires_correct_tool_for_drops: false,
            pickup_sound: None,
        }
    }

    fn property(values: &[&str]) -> Property {
        Property {
            name: "test".to_owned(),
            values: values.iter().map(|&value| value.to_owned()).collect(),
            // 这里只关心状态数，给一个和取值列表一样长的枚举类型。
            kind: PropertyKind::Enum {
                ordinals: vec![0, 1],
            },
        }
    }

    fn item(class: &str, block: Option<i32>) -> Item {
        Item {
            name: "minecraft:test".to_owned(),
            class: class.to_owned(),
            block,
            wall_block: None,
            attachment: None,
            max_stack_size: 64,
            max_damage: None,
            enchantable: None,
            can_destroy_blocks_in_creative: true,
            consumable: false,
            compostable: None,
            jukebox_playable: false,
            jukebox_song: None,
            block_transformer: None,
            blocks_attacks: false,
            place_sound: None,
            empty_sound: None,
            empty_source: None,
            bucket_entity: None,
        }
    }

    #[test]
    fn accepts_contiguous_state_ids() {
        let blocks = [block("a", &[0]), block("b", &[1, 2, 3]), block("c", &[4])];
        assert_eq!(check_state_ids(&blocks, 5), Ok(()));
    }

    #[test]
    fn rejects_state_ids_that_break_the_binary_search() {
        let gap = [block("a", &[0]), block("b", &[2])];
        assert!(check_state_ids(&gap, 2).unwrap_err().contains('b'));

        let out_of_order = [block("a", &[0, 2, 1])];
        assert!(check_state_ids(&out_of_order, 3).is_err());

        let not_from_zero = [block("a", &[1])];
        assert!(check_state_ids(&not_from_zero, 1).is_err());

        let no_states = [block("a", &[0]), block("b", &[]), block("c", &[1])];
        assert!(check_state_ids(&no_states, 2).is_err());
    }

    #[test]
    fn rejects_a_wrong_state_total() {
        assert!(check_state_ids(&[block("a", &[0, 1])], 3).is_err());
    }

    #[test]
    fn state_count_has_to_be_the_product_of_the_properties() {
        let mut door = block("door", &[0, 1, 2, 3]);
        door.properties = vec![property(&["a", "b"]), property(&["c", "d"])];
        assert_eq!(check_properties(&[door]), Ok(()));

        let mut broken = block("broken", &[0, 1, 2]);
        broken.properties = vec![property(&["a", "b"])];
        assert!(check_properties(&[broken]).unwrap_err().contains("broken"));
    }

    #[test]
    fn shared_lists_are_written_once() {
        let mut lists = SharedLists::new("LIST", "&[u8]");
        assert_eq!(lists.name_of("&[1]".to_owned()), "LIST_0");
        assert_eq!(lists.name_of("&[2]".to_owned()), "LIST_1");
        assert_eq!(lists.name_of("&[1]".to_owned()), "LIST_0");
        assert_eq!(
            lists.definitions(),
            "const LIST_0: &[u8] = &[1];\nconst LIST_1: &[u8] = &[2];\n"
        );
    }

    #[test]
    fn field_values_refuse_unknown_tags() {
        let known = TagIndexes::from([("minecraft:logs", 3)]);
        let tag = FieldValue::Tag("minecraft:logs".to_owned());
        assert_eq!(
            field_value(&tag, &known),
            Ok("FieldValue::Tag(block_tags::LOGS)".to_owned())
        );
        let missing = FieldValue::Tag("minecraft:no_such_tag".to_owned());
        assert!(field_value(&missing, &known).is_err());
    }

    #[test]
    fn maps_item_classes_to_kinds() {
        assert_eq!(item_kind(&item("BlockItem", Some(1))), Ok("Block"));
        assert_eq!(item_kind(&item("BannerItem", Some(1))), Ok("Banner"));
        assert_eq!(item_kind(&item("SwordItem", None)), Ok("Other"));
    }

    #[test]
    fn refuses_a_block_item_class_it_has_not_seen() {
        let error = item_kind(&item("NewBlockItem", Some(1))).unwrap_err();
        assert!(error.contains("NewBlockItem"));
    }

    #[test]
    fn non_block_items_with_their_own_use_on_get_a_kind() {
        assert_eq!(
            item_kind(&item("FlintAndSteelItem", None)),
            Ok("FlintAndSteel")
        );
        assert_eq!(item_kind(&item("Item", None)), Ok("Other"));
    }

    fn heightmap(name: &str, id: i32) -> HeightmapType {
        HeightmapType {
            name: name.to_owned(),
            id,
            send_to_client: false,
            keep_after_worldgen: true,
        }
    }

    #[test]
    fn heightmap_ids_are_the_declaration_order() {
        assert_eq!(
            check_heightmap_types(&[heightmap("A", 0), heightmap("B", 1)]),
            Ok(())
        );
        assert!(check_heightmap_types(&[]).is_err());
        assert!(check_heightmap_types(&[heightmap("A", 1)]).is_err());
        assert!(check_heightmap_types(&[heightmap("A", 0), heightmap("A", 1)]).is_err());
    }
}
