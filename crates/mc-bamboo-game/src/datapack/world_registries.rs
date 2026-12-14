//! 打开世界时加载并冻结的启动注册表（官方 `RegistryDataLoader.load` 的 WORLD 和 DIMENSION 两层）。
//!
//! 选中的包没有碰启动表的目录、也没有过滤器时什么都不做，世界沿用核心静态表和生成好的配置帧。
//! 否则逐表求出生效文件：按官方 `Identifier.compareTo`（先路径后命名空间）排序得到本次的数字 ID，
//! 记下每条定义的来源包。已经接入游戏逻辑的表（[`WIRED_TABLES`]）按各自的 `Codec` 解码、校验并
//! 生成网络 NBT；所有错误收齐后整批失败。其余表有改动时逐表告警并沿用核心定义，等对应的消费者
//! 接入后再放开。冻结以后直到关服不再变化，`/reload` 只换可重载的那 8 张表和标签。
//!
//! Startup registries loaded and frozen when a world opens (the WORLD and DIMENSION layers of
//! official `RegistryDataLoader.load`).
//!
//! Nothing happens when the selected packs neither touch a startup registry directory nor carry a
//! filter: the world keeps the core statics and the generated configuration frames. Otherwise each
//! table resolves its effective files, sorted by official `Identifier.compareTo` (path, then
//! namespace) to give this run's numeric ids, with the pack supplying each definition. Tables wired
//! to gameplay ([`WIRED_TABLES`]) are decoded and validated by their codecs and projected to network
//! NBT; every error is collected and fails the whole batch. A changed table without a consumer is
//! reported and keeps its core definitions until that consumer exists. The result stays frozen until
//! shutdown; `/reload` only replaces the eight reloadable tables and the tags.

use std::{
    io,
    sync::{Arc, OnceLock},
};

use mc_bamboo_data::{
    keyed::{KeyedData, KeyedTable},
    packets,
    registries::SYNCED_REGISTRIES,
    variant::{self, VariantDefs, VariantTable},
    world_registries::{
        self, CORE_FILES, CORE_TABLES, ChatDecoration, ChatParameter, OwnedChatDecoration,
        Validator, WIRED_TABLES, WorldTables,
    },
};
use mc_bamboo_datapack::{Resource, ResourceManager, ident};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    codec::{write_bool, write_string, write_varint},
    components::{java_hash::iteration_order, text},
    frame::append_frame,
    packet::ClientboundPacket,
};
use serde_json::Value;
use tracing::warn;

/// 一个世界冻结的启动数据：与核心不同的表，以及配置阶段要发的注册表帧。
/// The startup data frozen for one world: tables differing from core and its configuration frames.
#[derive(Debug)]
pub(crate) struct WorldData {
    pub(crate) tables: WorldTables,
    pub(crate) appearance: timeline::appearance::Tables,
    pub(crate) dimensions: generation::Dimensions,
    providers: Option<std::collections::BTreeMap<String, providers::Provider>>,
    pub(crate) frames: Arc<NetworkRegistries>,
    /// `test_instance` / `test_environment` 有改动时的两张表；没改动时用核心表。
    ///
    /// The `test_instance` / `test_environment` tables when either changed; the core tables
    /// otherwise.
    pub(crate) game_tests: Option<Arc<crate::gametest::registry::Registry>>,
}

/// 一次加载的结果。
/// What one load produced.
#[derive(Debug, Default)]
pub(crate) struct Loaded {
    /// 接入表有改动时冻结的数据；全部沿用核心表时没有。
    /// The frozen data when a wired table changed, absent when every wired table is core.
    pub(crate) world: Option<WorldData>,
    /// 没有接入的表里与核心不同的定义。这些表沿用核心定义；其中会改变世界生成的由
    /// [`generation::conflicts`] 找出来。
    ///
    /// Definitions differing from core in tables without a consumer. Those tables keep their core
    /// definitions; [`generation::conflicts`] finds the ones that would alter world generation.
    pub(crate) unsupported: Vec<Change>,
    /// 交易或交易集有包改动时冻结的这一层（只在服务端用，不发给客户端）。
    /// The layer frozen when packs changed trades or trade sets (server only, never sent to clients).
    pub(crate) trades: Option<Arc<FrozenTrades>>,
    pub(crate) generation: Option<Arc<crate::worldgen::GenerationContext>>,
}

/// 开世界时冻结的村民交易和交易集：包里与核心不同的原文，和被过滤掉的核心条目。
/// The villager trades and trade sets frozen when the world opens: pack texts differing from core
/// and the core entries filtered out.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct FrozenTrades {
    pub(crate) trades: mc_bamboo_loot::data::Layer,
    pub(crate) sets: mc_bamboo_loot::data::Layer,
}

impl FrozenTrades {
    /// 这个交易在本世界里有没有定义。
    /// Whether this trade is defined in this world.
    pub(crate) fn has_trade(&self, name: &str) -> bool {
        match self.trades.get(name) {
            Some(text) => text.is_some(),
            None => mc_bamboo_data::villager::trade(name).is_some(),
        }
    }
}

/// 官方 `TradeSet.CODEC`：`trades` 里直接写的交易必须在本世界的交易表里（标签在绑定时才展开，
/// 没有的标签是空集合）。
///
/// Official `TradeSet.CODEC`: trades named directly in `trades` must be in this world's trade table
/// (tags expand when bound, and a missing tag is an empty set).
fn trade_set(key: &str, text: &str, trades: &[String]) -> Result<(), String> {
    let mut tagged = false;
    let set = mc_bamboo_loot::trade::TradeSet::parse_text(key, text, |_| {
        tagged = true;
        Vec::new()
    })
    .map_err(|error| error.to_string())?;
    if !tagged && let Some(missing) = set.entries.iter().find(|entry| !trades.contains(entry)) {
        return Err(format!(
            "Failed to get element {missing} from registry minecraft:villager_trade"
        ));
    }
    Ok(())
}

/// 交易或交易集表的一层：包里的文件逐个按官方 codec 校验，原文留给战利品族解析。
/// One layer of the trade or trade set table: each pack file is checked with the official codec and
/// its text is kept for the loot family to parse.
fn trade_layer(
    registry: &str,
    files: &[(String, Resource)],
    errors: &mut Vec<String>,
    check: impl Fn(&str, &str) -> Result<(), String>,
) -> mc_bamboo_loot::data::Layer {
    let mut layer = mc_bamboo_loot::data::Layer::default();
    for (key, resource) in files {
        if resource.is_builtin() {
            continue;
        }
        let checked = resource
            .read()
            .map_err(|error| error.to_string())
            .and_then(|bytes| String::from_utf8(bytes).map_err(|error| error.to_string()))
            .and_then(|text| check(key, &text).map(|()| text));
        match checked {
            Ok(text) => layer.insert(key.clone(), text),
            Err(error) => errors.push(format!(
                "{registry} {key} (pack {}, data/{}/{}): {error}",
                resource.pack, resource.namespace, resource.path
            )),
        }
    }
    for key in core_keys(registry) {
        if !files.iter().any(|(name, _)| *name == key) {
            layer.remove(key);
        }
    }
    layer
}

/// 一个世界的 32 个 `registry_data` 帧，分客户端确认了全部已知包和其余回执两种。
/// 压缩结果在本世界的连接之间共享。
///
/// The 32 `registry_data` frames of one world, for a client that confirmed every known pack and for
/// any other reply. Compressed copies are shared by this world's connections.
#[derive(Debug)]
pub struct NetworkRegistries {
    confirmed: Vec<u8>,
    full: Vec<u8>,
    compressed_confirmed: OnceLock<Vec<u8>>,
    compressed_full: OnceLock<Vec<u8>>,
}

impl NetworkRegistries {
    /// 未压缩的帧。
    /// The uncompressed frames.
    pub fn frames(&self, confirmed: bool) -> &[u8] {
        if confirmed {
            &self.confirmed
        } else {
            &self.full
        }
    }

    /// 按服务器的压缩设置取帧，首次使用时压缩一次。
    /// The frames under the server's compression setting, compressed once on first use.
    pub fn compressed<E>(
        &self,
        confirmed: bool,
        compress: impl FnOnce(&[u8]) -> Result<Vec<u8>, E>,
    ) -> Result<&[u8], E> {
        let cache = if confirmed {
            &self.compressed_confirmed
        } else {
            &self.compressed_full
        };
        if let Some(bytes) = cache.get() {
            return Ok(bytes);
        }
        let bytes = compress(self.frames(confirmed))?;
        Ok(cache.get_or_init(|| bytes))
    }
}

/// 一条生效的定义。
/// One effective definition.
struct Entry {
    key: String,
    /// 胜出的文件来自核心包：客户端确认了核心包时不带内容。
    /// The winning file comes from the core pack, so a client that confirmed it gets no content.
    core: bool,
    /// 网络 `Codec` 写出的 NBT 字节。
    /// The NBT bytes written by the network codec.
    nbt: Vec<u8>,
}

struct RegistryFrame<'a> {
    name: &'a str,
    entries: &'a [Entry],
    full: bool,
}

impl ClientboundPacket for RegistryFrame<'_> {
    const ID: i32 = packets::configuration::clientbound::REGISTRY_DATA;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_string(out, self.name);
        write_varint(out, self.entries.len() as i32);
        for entry in self.entries {
            write_string(out, &entry.key);
            let content = self.full || !entry.core;
            write_bool(out, content);
            if content {
                out.extend_from_slice(&entry.nbt);
            }
        }
    }
}

/// 官方 `Registries.elementsDirPath`：`minecraft` 命名空间的注册表目录就是键的路径。
/// Official `Registries.elementsDirPath`: a `minecraft` registry's directory is the path of its key.
fn directory(registry: &str) -> &str {
    registry.strip_prefix("minecraft:").unwrap_or(registry)
}

/// 官方 `Identifier.compareTo`：先比路径，再比命名空间。
/// Official `Identifier.compareTo`: path first, then namespace.
fn identifier_order(a: &str, b: &str) -> std::cmp::Ordering {
    let split = |id: &'_ str| -> (String, String) {
        let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
        (path.to_owned(), namespace.to_owned())
    };
    split(a).cmp(&split(b))
}

/// 一张表的生效文件，按本次注册顺序排列。
/// The effective files of one table in this run's registration order.
fn effective(resources: &ResourceManager, registry: &str) -> Vec<(String, Resource)> {
    let directory = directory(registry);
    let mut files: Vec<(String, Resource)> = resources
        .list(directory, ".json")
        .into_iter()
        .map(|resource| (resource.id(directory, ".json"), resource))
        .collect();
    files.sort_by(|a, b| identifier_order(&a.0, &b.0));
    files
}

fn core_keys(registry: &str) -> impl Iterator<Item = String> {
    let prefix = format!("minecraft/{}/", directory(registry));
    CORE_FILES.iter().filter_map(move |(key, _)| {
        let name = key.strip_prefix(&prefix)?.strip_suffix(".json")?;
        Some(format!("minecraft:{name}"))
    })
}

fn is_core(registry: &str, files: &[(String, Resource)]) -> bool {
    files.iter().all(|(_, resource)| resource.is_builtin())
        && files.len() == core_keys(registry).count()
}

/// 包对一条启动表定义做的事。
/// What a pack does to one startup registry definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChangeKind {
    /// 核心表里没有的键。
    /// A key the core table lacks.
    Added,
    /// 盖掉核心定义。
    /// Replaces the core definition.
    Replaced,
    /// 过滤器把核心定义藏掉，也没有包补上。
    /// A filter hides the core definition and no pack supplies another.
    Filtered,
}

/// 没有接入的表里，一条和核心不同的定义，以及造成它的包。
/// One definition differing from core in a table without a consumer, and the pack behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    pub(crate) registry: &'static str,
    pub(crate) key: String,
    pub(crate) kind: ChangeKind,
    pub(crate) pack: String,
}

impl std::fmt::Display for Change {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let action = match self.kind {
            ChangeKind::Added => "adds",
            ChangeKind::Replaced => "replaces",
            ChangeKind::Filtered => "filters out",
        };
        write!(out, "{} {action} {} {}", self.pack, self.registry, self.key)
    }
}

/// 没有消费者的表：列出与核心不同的定义并告警，世界沿用核心表。
/// A table without a consumer: list and report the definitions differing from core; the world keeps
/// the core table.
fn unsupported_changes(
    resources: &ResourceManager,
    registry: &'static str,
    files: &[(String, Resource)],
) -> Vec<Change> {
    let changes = table_changes(resources, registry, files);
    warn_unsupported(registry, &changes);
    changes
}

fn table_changes(
    resources: &ResourceManager,
    registry: &'static str,
    files: &[(String, Resource)],
) -> Vec<Change> {
    let core: Vec<String> = core_keys(registry).collect();
    let mut changes: Vec<Change> = files
        .iter()
        .filter(|(_, resource)| !resource.is_builtin())
        .map(|(key, resource)| Change {
            registry,
            key: key.clone(),
            kind: if core.contains(key) {
                ChangeKind::Replaced
            } else {
                ChangeKind::Added
            },
            pack: resource.pack.clone(),
        })
        .collect();
    for key in &core {
        if files.iter().any(|(present, _)| present == key) {
            continue;
        }
        let path = format!(
            "{}/{}.json",
            directory(registry),
            &key["minecraft:".len()..]
        );
        changes.push(Change {
            registry,
            key: key.clone(),
            kind: ChangeKind::Filtered,
            pack: resources
                .hidden_by("minecraft", &path)
                .unwrap_or("a pack filter")
                .to_owned(),
        });
    }
    changes
}

fn warn_unsupported(registry: &str, changes: &[Change]) {
    if changes.is_empty() {
        return;
    }
    let describe = |kind: ChangeKind| {
        let items: Vec<String> = changes
            .iter()
            .filter(|change| change.kind == kind)
            .map(|change| format!("{} ({})", change.key, change.pack))
            .collect();
        let shown = items.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
        if items.len() > 8 {
            format!("{shown} (+{} more)", items.len() - 8)
        } else {
            shown
        }
    };
    warn!(
        registry,
        added = %describe(ChangeKind::Added),
        replaced = %describe(ChangeKind::Replaced),
        removed = %describe(ChangeKind::Filtered),
        "data pack definitions in this startup registry are not supported yet; the core definitions stay in effect"
    );
}

/// `Codec.INT` 读 JSON 数字：小数截断（`Number.intValue`）。
/// `Codec.INT` on a JSON number: fractions truncate (`Number.intValue`).
fn int(value: Option<&Value>, name: &str) -> Result<i32, String> {
    let value = value.ok_or_else(|| format!("No key {name}"))?;
    let Value::Number(number) = value else {
        return Err(format!("{name}: Not a number: {value}"));
    };
    Ok(match number.as_i64() {
        Some(integer) => integer as i32,
        None => number.as_f64().unwrap_or(0.0) as i64 as i32,
    })
}

fn string<'a>(value: Option<&'a Value>, name: &str) -> Result<&'a str, String> {
    let value = value.ok_or_else(|| format!("No key {name}"))?;
    value
        .as_str()
        .ok_or_else(|| format!("{name}: Not a string: {value}"))
}

/// 官方 `ExtraCodecs.intRange(1, 16)`。
/// Official `ExtraCodecs.intRange(1, 16)`.
fn painting_side(value: Option<&Value>, name: &str) -> Result<i32, String> {
    let side = int(value, name)?;
    if (1..=16).contains(&side) {
        Ok(side)
    } else {
        Err(format!("{name}: Value {side} outside of range [1:16]"))
    }
}

fn component(value: &Value, name: &str) -> Result<Tag, String> {
    text::checked_component(&mc_bamboo_nbt::json::json_to_tag(value))
        .map(|component| component.tag().clone())
        .ok_or_else(|| format!("{name}: Not a valid text component: {value}"))
}

/// 官方 `PaintingVariant.DIRECT_CODEC`：返回（宽，高）和网络 NBT。
/// Official `PaintingVariant.DIRECT_CODEC`: the (width, height) and the network NBT.
fn painting(value: &Value) -> Result<((i32, i32), Tag), String> {
    let Value::Object(fields) = value else {
        return Err(format!("Not a JSON object: {value}"));
    };
    let width = painting_side(fields.get("width"), "width")?;
    let height = painting_side(fields.get("height"), "height")?;
    let asset = string(fields.get("asset_id"), "asset_id")?;
    let asset = ident::parse(asset)
        .ok_or_else(|| format!("asset_id: Not a valid resource location: {asset}"))?;
    let mut out = vec![
        ("width".to_owned(), Tag::Int(width)),
        ("height".to_owned(), Tag::Int(height)),
        ("asset_id".to_owned(), Tag::String(asset)),
    ];
    for name in ["title", "author"] {
        if let Some(value) = fields.get(name) {
            out.push((name.to_owned(), component(value, name)?));
        }
    }
    Ok(((width, height), top_level_order(out)))
}

/// 只重排这一层的键：嵌套的文本组件和样式已经是官方顺序。
/// Reorder this level's keys only; nested text components and styles are already in official order.
fn top_level_order(fields: Vec<(String, Tag)>) -> Tag {
    let keys: Vec<String> = fields.iter().map(|(key, _)| key.clone()).collect();
    let order = iteration_order(&keys);
    let mut fields: Vec<Option<(String, Tag)>> = fields.into_iter().map(Some).collect();
    Tag::Compound(
        order
            .into_iter()
            .filter_map(|index| fields.get_mut(index).and_then(Option::take))
            .collect(),
    )
}

/// 官方 `ChatTypeDecoration.CODEC`。
/// Official `ChatTypeDecoration.CODEC`.
fn decoration(value: Option<&Value>, name: &str) -> Result<(OwnedChatDecoration, Tag), String> {
    let value = value.ok_or_else(|| format!("No key {name}"))?;
    let Value::Object(fields) = value else {
        return Err(format!("{name}: Not a JSON object: {value}"));
    };
    let key = string(fields.get("translation_key"), "translation_key")
        .map_err(|error| format!("{name}: {error}"))?;
    let Some(Value::Array(listed)) = fields.get("parameters") else {
        return Err(format!("{name}: parameters: Not a list"));
    };
    let mut parameters = Vec::with_capacity(listed.len());
    for parameter in listed {
        let parsed = parameter.as_str().and_then(ChatParameter::parse);
        parameters.push(
            parsed
                .ok_or_else(|| format!("{name}: parameters: Unknown element name: {parameter}"))?,
        );
    }
    let mut out = vec![
        ("translation_key".to_owned(), Tag::String(key.to_owned())),
        (
            "parameters".to_owned(),
            Tag::List(
                parameters
                    .iter()
                    .map(|parameter| Tag::String(parameter.name().to_owned()))
                    .collect(),
            ),
        ),
    ];
    if let Some(style) = fields.get("style") {
        let style = text::checked_style(&mc_bamboo_nbt::json::json_to_tag(style))
            .ok_or_else(|| format!("{name}: style: Not a valid style: {style}"))?;
        // `optionalFieldOf("style", Style.EMPTY)`：等于缺省值时不写。
        // `optionalFieldOf("style", Style.EMPTY)`: a value equal to the default is not written.
        if !matches!(&style, Tag::Compound(entries) if entries.is_empty()) {
            out.push(("style".to_owned(), style));
        }
    }
    Ok((
        ChatDecoration {
            translation_key: key.to_owned(),
            parameters,
        },
        top_level_order(out),
    ))
}

/// 官方 `ChatType.DIRECT_CODEC`：返回聊天栏装饰和网络 NBT。
/// Official `ChatType.DIRECT_CODEC`: the chat decoration and the network NBT.
fn chat_type(value: &Value) -> Result<(OwnedChatDecoration, Tag), String> {
    let Value::Object(fields) = value else {
        return Err(format!("Not a JSON object: {value}"));
    };
    let (chat, chat_tag) = decoration(fields.get("chat"), "chat")?;
    let (_, narration_tag) = decoration(fields.get("narration"), "narration")?;
    Ok((
        chat,
        top_level_order(vec![
            ("chat".to_owned(), chat_tag),
            ("narration".to_owned(), narration_tag),
        ]),
    ))
}

/// 读出并解析一条定义的 JSON。
/// Read and parse the JSON of one definition.
fn read(resource: &Resource) -> Result<Value, String> {
    let bytes = resource.read().map_err(|error| error.to_string())?;
    serde_json::from_slice(&bytes).map_err(|error| format!("Invalid JSON: {error}"))
}

/// 一张接入表的解码结果。
/// The decoded content of one wired table.
struct Decoded<T> {
    appearance: timeline::appearance::Layer,
    entries: Vec<Entry>,
    values: Vec<(String, T)>,
}

fn decode_table<T>(
    registry: &str,
    files: &[(String, Resource)],
    errors: &mut Vec<String>,
    decode: impl Fn(&Value) -> Result<(T, Tag), String>,
) -> Decoded<T> {
    let mut decoded = Decoded {
        appearance: Default::default(),
        entries: Vec::with_capacity(files.len()),
        values: Vec::with_capacity(files.len()),
    };
    for (key, resource) in files {
        match read(resource).and_then(|value| {
            let result = decode(&value)?;
            if !resource.is_builtin()
                && matches!(
                    registry,
                    biomes::REGISTRY | dimension_type::REGISTRY | "minecraft:timeline"
                )
            {
                decoded
                    .appearance
                    .insert(key.clone(), timeline::appearance::extract(&value));
            }
            Ok(result)
        }) {
            Ok((value, tag)) => {
                let mut nbt = Vec::new();
                tag.write_network(&mut nbt);
                decoded.entries.push(Entry {
                    key: key.clone(),
                    core: resource.is_builtin(),
                    nbt,
                });
                decoded.values.push((key.clone(), value));
            }
            Err(error) => errors.push(format!(
                "{registry} {key} (pack {}, data/{}/{}): {error}",
                resource.pack, resource.namespace, resource.path
            )),
        }
    }
    decoded
}

/// 测试环境能引用的两张表在本世界生效的键，用到时才列目录。
///
/// The effective keys of the two tables a test environment may refer to in this world, listed on
/// first use.
struct TestReferences<'a> {
    resources: &'a ResourceManager,
    keys: OnceLock<(Vec<String>, Vec<String>)>,
}

impl<'a> TestReferences<'a> {
    fn new(resources: &'a ResourceManager) -> Self {
        Self {
            resources,
            keys: OnceLock::new(),
        }
    }

    fn known(&self) -> crate::gametest::registry::Known<'_> {
        let keys = |registry| -> Vec<String> {
            effective(self.resources, registry)
                .into_iter()
                .map(|(key, _)| key)
                .collect()
        };
        let (clocks, timelines) = self
            .keys
            .get_or_init(|| (keys("minecraft:world_clock"), keys("minecraft:timeline")));
        crate::gametest::registry::Known { clocks, timelines }
    }
}

/// 把生成好的核心帧按表切开。
/// Split the generated core frames by table.
fn core_frames(bytes: &'static [u8]) -> Vec<&'static [u8]> {
    let mut frames = Vec::with_capacity(SYNCED_REGISTRIES.len());
    let mut rest = bytes;
    while !rest.is_empty() {
        let mut length = 0usize;
        let mut read = 0;
        loop {
            let byte = rest[read];
            length |= usize::from(byte & 0x7f) << (7 * read);
            read += 1;
            if byte & 0x80 == 0 {
                break;
            }
        }
        let (frame, tail) = rest.split_at(read + length);
        frames.push(frame);
        rest = tail;
    }
    frames
}

fn frames(changed: &[(&'static str, Vec<Entry>)], full: bool) -> io::Result<Vec<u8>> {
    let core = core_frames(if full {
        world_registries::CORE_FULL
    } else {
        world_registries::CORE_CONFIRMED
    });
    if core.len() != SYNCED_REGISTRIES.len() {
        return Err(io::Error::other(
            "core registry frames do not match the synced tables",
        ));
    }
    let mut out = Vec::new();
    for (registry, frame) in SYNCED_REGISTRIES.iter().zip(core) {
        match changed.iter().find(|(name, _)| *name == registry.name) {
            Some((name, entries)) => append_frame(
                &mut out,
                &RegistryFrame {
                    name,
                    entries,
                    full,
                },
            )
            .map_err(io::Error::other)?,
            None => out.extend_from_slice(frame),
        }
    }
    Ok(out)
}

/// 加载并冻结启动表。选中的包没有改动任何启动表时结果是空的。
/// 接入表里的任何错误都收齐后整批失败，报出注册表、键、包和文件。
///
/// Load and freeze the startup registries. The result is empty when the selected packs change none
/// of them. Errors in wired tables are collected and fail the whole batch, naming the registry, key,
/// pack and file.
pub(crate) fn load(resources: &ResourceManager) -> io::Result<Loaded> {
    let directories: Vec<&str> = CORE_TABLES
        .iter()
        .map(|table| directory(table.name))
        .collect();
    if !resources.touches(&directories, ".json") {
        return Ok(Loaded::default());
    }
    let pack_resources = resources;
    let resources = resources.with_builtin(CORE_FILES);
    let mut errors = Vec::new();
    let mut tables = WorldTables::default();
    let mut changed: Vec<(&'static str, Vec<Entry>)> = Vec::new();
    let mut unsupported = Vec::new();
    let mut game_tests: Option<crate::gametest::registry::Registry> = None;
    let mut trades: Option<FrozenTrades> = None;
    let mut providers = None;
    let mut state_holders = None;
    let mut generation = generation::Tables::default();
    let mut dimensions = generation::Dimensions::default();
    let test_references = TestReferences::new(&resources);
    let mut appearance = timeline::appearance::Tables::default();
    let biome_files = effective(&resources, biomes::REGISTRY);
    let biome_keys: Vec<_> = biome_files.iter().map(|(key, _)| key.as_str()).collect();
    for table in CORE_TABLES {
        let files = effective(&resources, table.name);
        if is_core(table.name, &files) {
            continue;
        }
        if !WIRED_TABLES.contains(&table.name) {
            unsupported.extend(unsupported_changes(&resources, table.name, &files));
            continue;
        }
        if table.validator == Validator::NonEmpty && files.is_empty() {
            errors.push(format!("Registry must be non-empty: {}", table.name));
        }
        match table.name {
            "minecraft:worldgen/noise"
            | "minecraft:worldgen/density_function"
            | "minecraft:worldgen/noise_settings"
            | "minecraft:worldgen/material_rule"
            | "minecraft:worldgen/material_condition"
            | "minecraft:worldgen/carver"
            | "minecraft:worldgen/structure"
            | "minecraft:worldgen/multi_noise_biome_source_parameter_list"
            | "minecraft:worldgen/feature"
            | "minecraft:worldgen/placed_feature"
            | "minecraft:worldgen/structure_set"
            | "minecraft:worldgen/processor_list"
            | "minecraft:worldgen/template_pool" => {
                generation.collect(
                    &resources,
                    table.name,
                    &files,
                    &mut errors,
                    &mut unsupported,
                );
            }
            "minecraft:painting_variant" => {
                let decoded = decode_table(table.name, &files, &mut errors, painting);
                tables.paintings = Some(decoded.values);
                changed.push((table.name, decoded.entries));
            }
            "minecraft:chat_type" => {
                let decoded = decode_table(table.name, &files, &mut errors, chat_type);
                for name in mc_bamboo_data::registries::chat_type::NAMES {
                    if !files.iter().any(|(key, _)| key == name) {
                        errors.push(format!(
                            "{} {name}: the server binds this chat type but no selected pack defines it",
                            table.name
                        ));
                    }
                }
                tables.chat_types = Some(decoded.values);
                changed.push((table.name, decoded.entries));
            }
            "minecraft:test_environment" => {
                let decoded = decode_table(table.name, &files, &mut errors, |value| {
                    crate::gametest::registry::decode_environment(value, test_references.known())
                });
                game_tests
                    .get_or_insert_with(|| (**crate::gametest::registry::Registry::core()).clone())
                    .environments = decoded
                    .values
                    .into_iter()
                    .map(|(key, value)| (key, Arc::new(value)))
                    .collect();
                changed.push((table.name, decoded.entries));
            }
            "minecraft:test_instance" => {
                let decoded = decode_table(table.name, &files, &mut errors, |value| {
                    crate::gametest::registry::decode_instance(value, test_references.known())
                });
                tables.test_instances =
                    Some(decoded.values.iter().map(|(key, _)| key.clone()).collect());
                game_tests
                    .get_or_insert_with(|| (**crate::gametest::registry::Registry::core()).clone())
                    .instances = decoded
                    .values
                    .into_iter()
                    .map(|(key, value)| (key, Arc::new(value)))
                    .collect();
                changed.push((table.name, decoded.entries));
            }
            name if variant::SPAWN_TABLES.contains(&name) => {
                let decoded = decode_table(name, &files, &mut errors, |value| {
                    variants::coat(name, value, &biome_keys)
                });
                let (keys, defs) = decoded.values.into_iter().unzip();
                tables.variants.push(VariantTable {
                    registry: table.name,
                    keys,
                    defs: VariantDefs::Spawn(defs),
                });
                changed.push((table.name, decoded.entries));
            }
            name if variant::SOUND_TABLES.contains(&name) => {
                let decoded = decode_table(name, &files, &mut errors, |value| {
                    variants::sounds(name, value)
                });
                let (keys, defs) = decoded.values.into_iter().unzip();
                tables.variants.push(VariantTable {
                    registry: table.name,
                    keys,
                    defs: VariantDefs::Sounds(defs),
                });
                changed.push((table.name, decoded.entries));
            }
            name if mc_bamboo_data::keyed::KEYED_TABLES.contains(&name) => {
                let decoded = if name == mc_bamboo_data::keyed::DIALOG {
                    let scope = mc_bamboo_protocol::packet::dialog::LoadScope {
                        names: files.iter().map(|(key, _)| key.clone()).collect(),
                        tags: dialog_tags(&resources),
                    };
                    mc_bamboo_protocol::packet::dialog::with_load_scope(scope, || {
                        decode_table(name, &files, &mut errors, keyed::dialog)
                    })
                } else {
                    decode_table(name, &files, &mut errors, |value| {
                        keyed::decode(name, value)
                    })
                };
                let mut keys = Vec::with_capacity(decoded.values.len());
                let mut songs = Vec::new();
                let mut instruments = Vec::new();
                let mut damage_types = Vec::new();
                let mut enchantments = Vec::new();
                for (key, content) in decoded.values {
                    keys.push(key);
                    match content {
                        keyed::Content::Keys => {}
                        keyed::Content::Song(song) => songs.push(song),
                        keyed::Content::Instrument(instrument) => instruments.push(instrument),
                        keyed::Content::DamageType(damage_type) => damage_types.push(damage_type),
                        keyed::Content::Enchantment(tag) => enchantments.push(tag),
                    }
                }
                // 三个内置维度类型引用的时钟必须能绑定。
                // The clocks referenced by the built-in dimension types must resolve.
                if name == mc_bamboo_data::keyed::WORLD_CLOCK {
                    for clock in mc_bamboo_data::registries::world_clock::NAMES {
                        if !keys.iter().any(|key| key == clock) {
                            errors.push(format!("{name}: missing dimension clock {clock}"));
                        }
                    }
                }
                let data = match name {
                    mc_bamboo_data::keyed::JUKEBOX_SONG => KeyedData::Songs(songs),
                    mc_bamboo_data::keyed::INSTRUMENT => KeyedData::Instruments(instruments),
                    mc_bamboo_data::keyed::DAMAGE_TYPE => KeyedData::DamageTypes(damage_types),
                    mc_bamboo_data::keyed::ENCHANTMENT => {
                        KeyedData::Enchantments(Arc::new(enchantment::table(&keys, &enchantments)))
                    }
                    _ => KeyedData::Keys,
                };
                tables.keyed.push(KeyedTable::new(table.name, keys, data));
                changed.push((table.name, decoded.entries));
            }
            biomes::REGISTRY => {
                let changes = table_changes(&resources, table.name, &files);
                let decoded = decode_table(table.name, &files, &mut errors, biomes::decode);
                if changes
                    .iter()
                    .any(|change| change.kind == ChangeKind::Filtered)
                    || decoded
                        .values
                        .iter()
                        .any(|(_, definition)| definition.is_none())
                {
                    warn_unsupported(table.name, &changes);
                    unsupported.extend(changes);
                    continue;
                }
                let keys = decoded.values.iter().map(|(key, _)| key.clone()).collect();
                tables
                    .keyed
                    .push(KeyedTable::new(table.name, keys, KeyedData::Keys));
                let snapshot = super::tag_overrides::build(pack_resources, None, Some(&tables))?;
                let mut tags = std::collections::HashMap::new();
                snapshot.group(table.name).for_each(|name, ids| {
                    tags.insert(name.to_owned(), ids.to_vec());
                });
                if let Err(error) = generation.bind_biomes(decoded.values, changes, tags) {
                    errors.push(format!("{}: {error}", table.name));
                }
                appearance.biomes = decoded.appearance;
                changed.push((table.name, decoded.entries));
            }
            dimension_type::REGISTRY => {
                let clocks = effective(&resources, "minecraft:world_clock")
                    .into_iter()
                    .map(|(key, _)| key)
                    .collect::<Vec<_>>();
                let tracks = effective(&resources, "minecraft:timeline");
                let decoded = decode_table(table.name, &files, &mut errors, |value| {
                    dimension_type::decode(value, &clocks, &tracks)
                });
                dimension_type::guard(&resources, &files, &mut unsupported);
                let keys = decoded.values.into_iter().map(|(key, ())| key).collect();
                tables
                    .keyed
                    .push(KeyedTable::new(table.name, keys, KeyedData::Keys));
                appearance.dimensions = decoded.appearance;
                changed.push((table.name, decoded.entries));
            }
            "minecraft:dimension" | "minecraft:worldgen/world_preset" => {
                dimensions.collect(
                    &resources,
                    table.name,
                    &files,
                    &biome_keys,
                    &mut errors,
                    &mut unsupported,
                );
            }
            "minecraft:worldgen/flat_level_generator_preset" => {
                let decoded = decode_table(table.name, &files, &mut errors, |value| {
                    flat::preset(value, &biome_keys).map(|text| (text, Tag::Byte(0)))
                });
                let (keys, texts) = decoded.values.into_iter().unzip();
                tables.keyed.push(KeyedTable::new(
                    table.name,
                    keys,
                    KeyedData::FlatPresets(texts),
                ));
            }
            mc_bamboo_data::keyed::TRIAL_SPAWNER => {
                // 只在服务端用：不进配置帧。
                // Server only: nothing goes into the configuration frames.
                let decoded = decode_table(table.name, &files, &mut errors, |value| {
                    keyed::trial_spawner(value).map(|()| (value.to_string(), Tag::Byte(0)))
                });
                let (keys, texts) = decoded.values.into_iter().unzip();
                tables.keyed.push(KeyedTable::new(
                    table.name,
                    keys,
                    KeyedData::TrialSpawners(texts),
                ));
            }
            "minecraft:villager_trade" => {
                let layer = trade_layer(table.name, &files, &mut errors, |key, text| {
                    let value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
                    mc_bamboo_loot::trade::VillagerTrade::parse(&value)
                        .map(drop)
                        .map_err(|error| format!("{key}: {error}"))
                });
                trades.get_or_insert_with(FrozenTrades::default).trades = layer;
            }
            "minecraft:enchantment_provider" => {
                let keys = effective(&resources, "minecraft:enchantment")
                    .into_iter()
                    .map(|(key, _)| key)
                    .collect::<Vec<_>>();
                let decoded = decode_table(table.name, &files, &mut errors, |value| {
                    providers::decode(value, &keys).map(|provider| (provider, Tag::Byte(0)))
                });
                providers = Some(decoded.values.into_iter().collect());
            }
            mc_bamboo_data::keyed::BLOCK_TRANSFORMER
            | mc_bamboo_data::keyed::BLOCK_STATE_PROVIDER => {
                let holders = state_holders.get_or_insert_with(|| {
                    let registry = mc_bamboo_data::keyed::BLOCK_STATE_PROVIDER;
                    state_providers::resolve(&effective(&resources, registry)).unwrap_or_else(
                        |error| {
                            errors.push(format!("{registry}: {error}"));
                            Default::default()
                        },
                    )
                });
                if table.name == mc_bamboo_data::keyed::BLOCK_STATE_PROVIDER {
                    let decoded = decode_table(table.name, &files, &mut errors, |v| {
                        transformer::direct(v, holders)
                    });
                    let keys = decoded.values.into_iter().map(|(key, _)| key).collect();
                    tables
                        .keyed
                        .push(KeyedTable::new(table.name, keys, KeyedData::Keys));
                    changed.push((table.name, decoded.entries));
                    generation.collect(
                        &resources,
                        table.name,
                        &files,
                        &mut errors,
                        &mut unsupported,
                    );
                    continue;
                }
                let decoded = decode_table(table.name, &files, &mut errors, |v| {
                    transformer::decode(v, holders)
                });
                let (keys, rules) = decoded.values.into_iter().unzip();
                tables.keyed.push(KeyedTable::new(
                    table.name,
                    keys,
                    KeyedData::Transformers(rules),
                ));
                changed.push((table.name, decoded.entries));
            }
            mc_bamboo_data::keyed::SULFUR_CUBE => {
                let damage_types = effective(&resources, "minecraft:damage_type");
                let decoded = decode_table(table.name, &files, &mut errors, |value| {
                    sulfur::decode(value, |key| {
                        damage_types.iter().any(|(name, _)| name == key)
                    })
                });
                let (keys, archetypes) = decoded.values.into_iter().unzip();
                tables.keyed.push(KeyedTable::new(
                    table.name,
                    keys,
                    KeyedData::SulfurCubes(archetypes),
                ));
                changed.push((table.name, decoded.entries));
            }
            "minecraft:timeline" => {
                let clocks: Vec<String> = effective(&resources, "minecraft:world_clock")
                    .into_iter()
                    .map(|(key, _)| key)
                    .collect();
                let decoded = decode_table(table.name, &files, &mut errors, |value| {
                    timeline::decode("", value, &clocks)
                        .map(|decoded| ((decoded.timeline, decoded.unwired), decoded.network))
                });
                let mut unwired = None;
                let mut timelines = Vec::with_capacity(decoded.values.len());
                for (key, (mut definition, missing)) in decoded.values {
                    definition.key = key;
                    if let Some(attribute) = missing {
                        unwired.get_or_insert(attribute);
                    }
                    timelines.push(definition);
                }
                if let Err(error) = timeline::validate_markers(&timelines) {
                    errors.push(format!("{}: {error}", table.name));
                }
                if let Some(attribute) = unwired {
                    warn!(
                        "timeline track {attribute} is not supported yet, keeping the other tracks and time markers"
                    );
                }
                tables.timelines = Some(timelines);
                appearance.tracks = decoded.appearance;
                changed.push((table.name, decoded.entries));
            }
            "minecraft:trade_set" => {
                let trades_known: Vec<String> = effective(&resources, "minecraft:villager_trade")
                    .into_iter()
                    .map(|(key, _)| key)
                    .collect();
                let layer = trade_layer(table.name, &files, &mut errors, |key, text| {
                    trade_set(key, text, &trades_known)
                });
                trades.get_or_insert_with(FrozenTrades::default).sets = layer;
            }
            _ => unreachable!("every wired table has a decoder"),
        }
    }
    if let Some(registry) = &game_tests {
        errors.extend(registry.unbound());
    }
    let generation = generation.compile(&mut errors, &mut unsupported);
    if !errors.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Failed to load registries due to {} error(s):\n  {}",
                errors.len(),
                errors.join("\n  ")
            ),
        ));
    }
    let trades = trades.map(Arc::new);
    if changed.is_empty() && tables.is_core() && providers.is_none() && dimensions.is_empty() {
        return Ok(Loaded {
            world: None,
            generation,
            unsupported,
            trades,
        });
    }
    let frames = NetworkRegistries {
        confirmed: frames(&changed, false)?,
        full: frames(&changed, true)?,
        compressed_confirmed: OnceLock::new(),
        compressed_full: OnceLock::new(),
    };
    Ok(Loaded {
        world: Some(WorldData {
            appearance,
            tables,
            dimensions,
            providers,
            frames: Arc::new(frames),
            game_tests: game_tests.map(Arc::new),
        }),
        generation,
        unsupported,
        trades,
    })
}

/// 加载对话框表时能引用的对话框标签：内置的，加上选中的包里的标签文件。
/// The dialog tags a dialog table can refer to while loading: the built-in ones plus the tag files
/// of the selected packs.
fn dialog_tags(resources: &ResourceManager) -> Vec<String> {
    let mut tags: Vec<String> = mc_bamboo_data::TagSet::built_in()
        .group("minecraft:dialog")
        .map(|group| group.tags.iter().map(|tag| tag.name.clone()).collect())
        .unwrap_or_default();
    for resource in resources.list("tags/dialog", ".json") {
        let name = resource.id("tags/dialog", ".json");
        if !tags.contains(&name) {
            tags.push(name);
        }
    }
    tags
}

mod biomes;
mod dimension_type;
mod enchantment;
mod flat;
pub(crate) mod generation;
mod keyed;
mod providers;
mod state_providers;
mod sulfur;
#[cfg(test)]
mod tests;
pub(crate) mod timeline;
mod transformer;
mod variants;
