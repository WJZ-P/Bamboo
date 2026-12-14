//! 一代数据里按名字引用的战利品族：战利品表、谓词、物品修饰器、上下文整数 / 浮点提供器、
//! 槽位来源，以及按这一代标签算出来的派生表（附魔定义、交易）。
//!
//! 官方 26.3 把这六张表和配方、进度一起放在 `ReloadableServerRegistries` 里，每次重载整体
//! 重建。这里一代数据一个 [`LootData`]：数据包的原文按名字放在各自的层里，内置的原文留在
//! `mc_bamboo_data::loot`，解析结果在第一次用到时放进这一份自己的缓存。没有包动这六张表、
//! 标签也没变的各代共用进程里那一份内置的（[`LootData::built_in`]），它的缓存只按内置标签
//! 解析，永远有效；别的代各有一份，随那一代一起释放。
//!
//! 解析时的名字（谓词、数字提供器、`#标签`）要看「正在给哪一代解析」，[`LootData::scope`]
//! 在当前线程上记下这一份，解析函数经 [`current`] 读它；不在任何作用域里时读内置的那一份。
//!
//! The loot family one data generation refers to by name: loot tables, predicates, item
//! modifiers, context int / float providers and slot sources, plus the tables derived from
//! that generation's tags (enchantment definitions, trades).
//!
//! Official 26.3 keeps these six registries with recipes and advancements in
//! `ReloadableServerRegistries` and rebuilds them on every reload. Here one generation has
//! one [`LootData`]: data pack files sit by name in per-registry layers, built-in files stay
//! in `mc_bamboo_data::loot`, and parse results go to this value's own cache on first use.
//! Generations whose packs leave the six registries and the tags alone share the one
//! built-in value of the process ([`LootData::built_in`]); its cache is parsed against the
//! built-in tags only and never goes stale. Every other generation owns its value and
//! frees it with the generation.
//!
//! Names met while parsing (predicates, number providers, `#tags`) depend on which
//! generation is being parsed for. [`LootData::scope`] records that value on the current
//! thread and the parsers read it through [`current`]; outside any scope they read the
//! built-in value.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError},
};

use mc_bamboo_data::tag_snapshot::TagSnapshot;
use mc_bamboo_nbt::Tag;
use serde_json::Value;

use crate::{
    LootCondition, LootError, LootFunction, LootTable, Result, names::EnchantmentDef,
    trade::VillagerTrade,
};

/// 六张按名字引用的表。
///
/// The six registries referred to by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Table,
    Predicate,
    Modifier,
    IntProvider,
    FloatProvider,
    SlotSource,
}

impl Kind {
    pub const ALL: [Self; 6] = [
        Self::Table,
        Self::Predicate,
        Self::Modifier,
        Self::IntProvider,
        Self::FloatProvider,
        Self::SlotSource,
    ];

    /// 数据包里的目录名，也是注册表名的路径部分。
    ///
    /// The directory inside a data pack, which is also the path of the registry name.
    pub fn directory(self) -> &'static str {
        match self {
            Self::Table => "loot_table",
            Self::Predicate => "predicate",
            Self::Modifier => "item_modifier",
            Self::IntProvider => "context_int_provider",
            Self::FloatProvider => "context_float_provider",
            Self::SlotSource => "slot_source",
        }
    }

    fn built_in(self) -> &'static [(&'static str, &'static str)] {
        use mc_bamboo_data::loot;
        match self {
            Self::Table => loot::LOOT_TABLES,
            Self::Predicate => loot::LOOT_PREDICATES,
            Self::IntProvider => loot::CONTEXT_INT_PROVIDERS,
            Self::FloatProvider => loot::CONTEXT_FLOAT_PROVIDERS,
            // 官方没有内置的物品修饰器和槽位来源。
            // The official data has no built-in item modifiers or slot sources.
            Self::Modifier | Self::SlotSource => &[],
        }
    }

    fn built_in_text(self, name: &str) -> Option<&'static str> {
        use mc_bamboo_data::loot;
        match self {
            Self::Table => loot::loot_table(name),
            Self::Predicate => loot::loot_predicate(name),
            Self::IntProvider => loot::context_int_provider(name),
            Self::FloatProvider => loot::context_float_provider(name),
            Self::Modifier | Self::SlotSource => None,
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// 一张表在数据包这一层的内容：名字 → 原文；`None` 是被过滤器屏蔽掉的内置条目。
///
/// What the data packs do to one registry: name → raw text, with `None` for a built-in
/// element a filter hides.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Layer {
    entries: HashMap<String, Option<Arc<str>>>,
}

impl Layer {
    /// 数据包提供（或覆盖）的一个条目。
    ///
    /// An element a data pack provides or overrides.
    pub fn insert(&mut self, name: String, text: impl Into<Arc<str>>) {
        self.entries.insert(name, Some(text.into()));
    }

    /// 被过滤器屏蔽、又没有包重新提供的内置条目。
    ///
    /// A built-in element hidden by a filter and provided by no pack.
    pub fn remove(&mut self, name: String) {
        self.entries.insert(name, None);
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 这一层里这个名字的原文：`Some(None)` 是被过滤掉的内置条目，`None` 是这一层没提它。
    ///
    /// The text of this name in the layer: `Some(None)` is a built-in element filtered out,
    /// `None` means the layer does not mention it.
    pub fn get(&self, name: &str) -> Option<Option<&str>> {
        self.entries.get(name).map(Option::as_deref)
    }
}

/// 村民交易在数据包这一层的内容。交易（`villager_trade`）和交易集（`trade_set`）是开世界时
/// 冻结的启动表，各代共用；交易标签（`tags/villager_trade`）随 `/reload` 换。
///
/// The data pack layer of villager trades. Trades (`villager_trade`) and trade sets (`trade_set`)
/// are startup registries frozen when the world opens and shared by every generation; trade tags
/// (`tags/villager_trade`) change with `/reload`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TradeLayer {
    /// 包里与核心不同的交易，以及被过滤掉的核心交易。
    /// Trades differing from core in packs, and core trades filtered out.
    pub trades: Layer,
    /// 包里与核心不同的交易集，以及被过滤掉的核心交易集。
    /// Trade sets differing from core in packs, and core trade sets filtered out.
    pub sets: Layer,
    /// 包动了交易、交易集或交易标签时，这一代全部交易标签的展开（官方 `TagLoader.build` 的
    /// 顺序）；否则 `None`，交易集读生成好的展开表。
    ///
    /// When packs changed trades, trade sets or trade tags, every trade tag of this generation
    /// expanded in official `TagLoader.build` order; otherwise `None` and trade sets read the
    /// generated expansions.
    pub tags: Option<BTreeMap<String, Vec<String>>>,
}

impl TradeLayer {
    fn is_empty(&self) -> bool {
        self.trades.is_empty() && self.sets.is_empty() && self.tags.is_none()
    }
}

/// 六张表各自的数据包层，加上村民交易那一层。全空时就是内置数据。
///
/// The data pack layer of each of the six registries plus the villager trade layer. All empty
/// means the built-in data.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Layers {
    layers: [Layer; 6],
    /// 六张表各自的标签（`tags/<表>`）：标签名 → 展开好的条目名，顺序照官方。
    ///
    /// The tags of each registry (`tags/<registry>`): tag name → the expanded element
    /// names in official order.
    tags: [BTreeMap<String, Vec<String>>; 6],
    trades: TradeLayer,
}

impl Layers {
    /// 一张表的标签。
    ///
    /// The tags of one registry.
    pub fn set_tags(&mut self, kind: Kind, tags: BTreeMap<String, Vec<String>>) {
        self.tags[kind.index()] = tags;
    }

    pub fn layer_mut(&mut self, kind: Kind) -> &mut Layer {
        &mut self.layers[kind.index()]
    }

    pub fn layer(&self, kind: Kind) -> &Layer {
        &self.layers[kind.index()]
    }

    pub fn is_empty(&self) -> bool {
        self.layers.iter().all(Layer::is_empty)
            && self.tags.iter().all(BTreeMap::is_empty)
            && self.trades.is_empty()
    }

    /// 换上村民交易这一层。
    ///
    /// Install the villager trade layer.
    pub fn set_trades(&mut self, trades: TradeLayer) {
        self.trades = trades;
    }
}

/// 解析时遇到的一处按名字的引用。
///
/// One reference by name met while parsing.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Reference {
    pub(crate) kind: Kind,
    pub(crate) name: String,
}

struct Parsed<T> {
    value: Arc<T>,
    references: Arc<[Reference]>,
}

impl<T> Clone for Parsed<T> {
    fn clone(&self) -> Self {
        Self {
            value: Arc::clone(&self.value),
            references: Arc::clone(&self.references),
        }
    }
}

/// 按名字缓存的解析结果。解析在锁外做。
///
/// Parse results cached by name. Parsing happens outside the lock.
struct Cache<T> {
    parsed: Mutex<HashMap<String, Parsed<T>>>,
}

impl<T> Default for Cache<T> {
    fn default() -> Self {
        Self {
            parsed: Mutex::new(HashMap::new()),
        }
    }
}

impl<T> Cache<T> {
    fn get(&self, name: &str) -> Option<Parsed<T>> {
        self.parsed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .cloned()
    }

    fn insert(&self, name: &str, parsed: Parsed<T>) -> Parsed<T> {
        self.parsed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(name.to_owned())
            .or_insert(parsed)
            .clone()
    }
}

/// 每层实际需要跟随的实体关系，深度上限同命令谓词。
/// Relations referenced at each depth, with the same depth limit as command predicates.
#[derive(Debug, Default, Clone, Copy)]
pub struct EntityRelations {
    /// 玩家的视线。 / Player sight ray.
    pub looking_at: bool,
    /// 当前载具。 / Current mount.
    pub vehicle: bool,
    /// 乘客名单。 / Passenger list.
    pub passenger: bool,
    /// 生物当前的目标。 / Current mob target.
    pub targeted_entity: bool,
}

/// 按包内的引用预判哪些昂贵的实体查询可能用到。只在构造数据代时遍历覆盖层。
/// Discover costly entity queries once when building the data generation from pack overrides.
#[derive(Debug, Default, Clone, Copy)]
pub struct EntityInputs {
    /// 背包和装备槽。 / Inventory and equipment slots.
    pub slots: bool,
    /// 按层预判，只沿数据包谓词用到的方向查询。
    /// Traverse only the directions referenced by predicates at each depth.
    pub relations: [EntityRelations; 4],
    /// 玩家的视线射线。 / Player sight ray.
    pub looking_at: bool,
    /// 按名字查询的队伍和分数。 / Named teams and scores.
    pub scoreboard: bool,
    /// 非玩家实体的存档标签。 / Serialized non-player entities.
    pub nbt: bool,
    /// 方块实体的完整元数据。 / Full block entity metadata.
    pub block_nbt: bool,
    /// 玩家头需要的档案。 / Profile needed for player heads.
    pub profile: bool,
    /// 实体移动、支撑方块和水中状态。 / Movement, supporting blocks and water contact.
    pub movement: bool,
}

impl EntityInputs {
    fn include(&mut self, value: &Value, depth: usize) {
        match value {
            Value::Object(fields) => {
                if let Some(kind) = fields.get("type").and_then(Value::as_str) {
                    match kind.strip_prefix("minecraft:").unwrap_or(kind) {
                        "copy_custom_data" => {
                            let source = fields.get("source");
                            if source
                                .and_then(|s| s.get("target").or(Some(s)))
                                .and_then(Value::as_str)
                                == Some("block_entity")
                            {
                                self.block_nbt = true;
                            } else {
                                self.nbt = true;
                            }
                        }
                        "copy_name" => self.nbt = true,
                        "set_name" | "set_lore" if fields.contains_key("entity") => {
                            self.nbt = true;
                            self.scoreboard = true;
                        }
                        "fill_player_head" => self.profile = true,
                        _ => {}
                    }
                }
                for (key, child) in fields {
                    let key = key.strip_prefix("minecraft:").unwrap_or(key);
                    match key {
                        "slots" => self.slots = true,
                        "looking_at" => self.looking_at = true,
                        "team" | "scores" | "score" => self.scoreboard = true,
                        "nbt" => self.nbt = true,
                        "stepping_on" | "movement_affected_by" | "movement" | "flags" => {
                            self.movement = true
                        }
                        _ => {}
                    }
                    let mut next = depth;
                    if let Some(relations) = self.relations.get_mut(depth) {
                        let relation = match key {
                            "vehicle" => Some(&mut relations.vehicle),
                            "passenger" => Some(&mut relations.passenger),
                            "targeted_entity" => Some(&mut relations.targeted_entity),
                            "looking_at" => Some(&mut relations.looking_at),
                            _ => None,
                        };
                        if let Some(needed) = relation {
                            *needed = true;
                            next += 1;
                        }
                    }
                    self.include(child, next);
                }
            }
            Value::Array(entries) => {
                for entry in entries {
                    self.include(entry, depth);
                }
            }
            _ => {}
        }
    }

    fn from_layers(layers: &Layers) -> Self {
        let mut inputs = Self::default();
        for layer in &layers.layers {
            for raw in layer.entries.values().flatten() {
                if let Ok(value) = serde_json::from_str(raw) {
                    inputs.include(&value, 0);
                }
            }
        }
        inputs
    }
}

/// 一代数据的战利品族。见模块文档。
///
/// The loot family of one data generation. See the module documentation.
pub struct LootData {
    /// 本代覆盖层引用的实体字段。 / Entity fields referenced by this generation's overrides.
    pub entity_inputs: EntityInputs,
    tags: Arc<TagSnapshot>,
    layers: Layers,
    tables: Cache<LootTable>,
    predicates: Cache<LootCondition>,
    modifiers: Cache<LootFunction>,
    slot_sources: Cache<Value>,
    trades: Cache<VillagerTrade>,
    /// 本世界的附魔表；`None` 是核心表。
    /// The world's enchantment table; `None` is the core table.
    enchantment_table: Option<Arc<mc_bamboo_data::enchantment::EnchantmentTable>>,
    enchantments: OnceLock<Vec<EnchantmentDef>>,
}

impl std::fmt::Debug for LootData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LootData")
            .field("layers", &self.layers)
            .finish_non_exhaustive()
    }
}

static BUILT_IN: LazyLock<Arc<LootData>> =
    LazyLock::new(|| Arc::new(LootData::new(Arc::default(), Layers::default())));

thread_local! {
    /// 这个线程正在给哪一份解析；空指针是内置的那一份。
    ///
    /// The value this thread is parsing for; null means the built-in one.
    static SCOPE: Cell<*const LootData> = const { Cell::new(std::ptr::null()) };
    /// 正在解析的各个注册条目记下的引用，最里面的在最后。
    ///
    /// References recorded by the registry elements being parsed, innermost last.
    static RECORDING: RefCell<Vec<Vec<Reference>>> = const { RefCell::new(Vec::new()) };
}

/// 当前线程解析时要看的那一份。
///
/// The value the current thread parses against.
pub(crate) fn current<T>(read: impl FnOnce(&LootData) -> T) -> T {
    let scope = SCOPE.get();
    if scope.is_null() {
        read(LootData::built_in())
    } else {
        // 安全性：指针只在 `LootData::scope` 借着 `&self` 运行闭包期间放在这里，闭包返回
        // （或展开）时由守卫换回原值。
        // SAFETY: the pointer is only stored while `LootData::scope` runs its closure with
        // `&self` borrowed, and the guard restores the previous value when the closure
        // returns or unwinds.
        read(unsafe { &*scope })
    }
}

/// 当前线程解析时要看的那一份里有没有这个名字（命令参数解析用）。
///
/// Whether the value the current thread parses against has an element of this name (for
/// command argument parsing).
pub fn current_contains(kind: Kind, name: &str) -> bool {
    current(|data| data.contains(kind, name))
}

/// 当前线程解析时要看的那一份里按名字取槽位来源的 JSON（命令参数解析用）。
///
/// The JSON of a slot source by name in the value the current thread parses against (for
/// command argument parsing).
pub fn current_slot_source(name: &str) -> Option<Arc<Value>> {
    current(|data| data.slot_source(name))
}

/// 当前线程解析时要看的那一份里一张表的全部名字（命令补全用）。
///
/// Every name of one registry in the value the current thread parses against (for command
/// suggestions).
pub fn current_names(kind: Kind) -> Vec<String> {
    current(|data| data.names(kind))
}

/// 命令里写的内联值（`ResourceOrIdArgument` 的 SNBT 那一半）按 `kind` 这张表的内联编解码
/// 检查一遍，名字和 `#标签` 按当前线程解析时要看的那一份。官方在解析期就解码，解不出来
/// 报 `argument.resource_or_id.failed_to_parse`。本实现还不支持的节点不算解码失败。
///
/// Check an inline value written in a command (the SNBT half of `ResourceOrIdArgument`)
/// against the inline codec of the registry `kind`, with names and `#tags` resolved in
/// the value the current thread parses against. Official decodes while parsing and
/// reports `argument.resource_or_id.failed_to_parse` on failure. A node this
/// implementation does not support yet is not a decoding failure.
pub fn check_inline(kind: Kind, tag: &Tag) -> std::result::Result<(), String> {
    let json = inline_to_json(tag, None);
    let (checked, references) = recording(|| check_inline_json(kind, &json));
    // 内联值里按名字的引用在解析期就要绑得上（`RegistryOps` 的 holder 查找），报错的
    // 文字照官方那一句。
    // References by name inside the inline value must bind while parsing (the holder
    // lookup of `RegistryOps`); the message is the official sentence.
    for reference in references {
        if !current_contains(reference.kind, &reference.name) {
            return Err(format!(
                "Failed to get element {} from registry minecraft:{}",
                reference.name,
                reference.kind.directory()
            ));
        }
    }
    match checked {
        Ok(()) | Err(LootError::Unsupported(_)) => Ok(()),
        // 按 `type` 分派的表，根上没有 `type` 时官方的报错是编解码库的这一句。别的解码
        // 失败只有翻译键和官方一样，后面的说明文字是本实现自己的。
        // For the registries dispatched by `type`, a root without one fails with this
        // sentence of the codec library. Other decoding failures share only the
        // translation key with official; the explanation after it is this
        // implementation's own.
        Err(_)
            if kind != Kind::Table
                && matches!(tag, Tag::Compound(entries)
                    if entries.iter().all(|(key, _)| key != "type")) =>
        {
            Err(format!("No key type in MapLike[{}]", tag.to_snbt()))
        }
        Err(error) => Err(error.to_string()),
    }
}

fn check_inline_json(kind: Kind, json: &Value) -> Result<()> {
    match kind {
        Kind::Table => LootTable::parse(json).map(drop),
        // `LootItemCondition.DIRECT_CODEC` 只收带 `type` 的对象。
        // `LootItemCondition.DIRECT_CODEC` only takes an object with a `type`.
        Kind::Predicate => root_condition(json).map(drop),
        // `LootItemFunctions.DIRECT_CODEC`：带 `type` 的对象，或者内联的一列。
        // `LootItemFunctions.DIRECT_CODEC`: an object with a `type`, or an inline list.
        Kind::Modifier if json.is_string() => {
            Err(LootError::Invalid(format!("Not a JSON object: {json}")))
        }
        Kind::Modifier => LootFunction::parse(json).map(drop),
        Kind::IntProvider if json.is_string() => {
            Err(LootError::Invalid(format!("Not a number provider: {json}")))
        }
        Kind::IntProvider => crate::number::parse_int_provider(json, "provider").map(drop),
        Kind::FloatProvider if json.is_string() => {
            Err(LootError::Invalid(format!("Not a number provider: {json}")))
        }
        Kind::FloatProvider => crate::number::parse_float_provider(json, "provider").map(drop),
        Kind::SlotSource => crate::slot_source::check(json),
    }
}

// `NbtOps.getNumberValue` 也接受组成布尔值的两个字节。数值提供器和上下界
// 需要在交给条件解析器前保留它们的数值。
// `NbtOps.getNumberValue` accepts the two bytes used for booleans too. Preserve
// their numeric value for number providers and bounds before decoding conditions.
fn numeric_field(key: &str) -> bool {
    matches!(
        key,
        "min"
            | "max"
            | "value"
            | "test"
            | "level"
            | "levels"
            | "saturation"
            | "count"
            | "amplifier"
            | "duration"
            | "period"
            | "chance"
            | "scale"
            | "weight"
            | "size"
            | "layers"
            | "light"
            | "blocks_set_on_fire"
            | "x"
            | "y"
            | "z"
            | "absolute"
            | "horizontal"
            | "speed"
            | "horizontal_speed"
            | "vertical_speed"
            | "fall_distance"
    )
}

/// 把 SNBT 值转成条件解析器吃的 JSON。
///
/// 官方直接用 `NbtOps` 解码，这里借 JSON 这一层，所以有三处约定：数值字段保留字节，其他字节 0 / 1 当布尔
/// （SNBT 的 `true` / `false` 就是它们）；键叫 `nbt` 或 `minecraft:nbt` 的复合标签转回
/// SNBT 字符串，保住数值类型（官方 `TagParser.LENIENT_CODEC` 两种写法等价）；`type`
/// 的值没写命名空间时补 `minecraft:`。
///
/// Convert an SNBT value into the JSON the condition parser reads. Vanilla decodes with
/// `NbtOps` directly; going through JSON needs three conventions: outside numeric fields bytes 0 and 1 become
/// booleans (that is what SNBT `true` and `false` are); a compound under the key `nbt`
/// or `minecraft:nbt` goes back to an SNBT string so number types survive (both spellings
/// are equivalent under `TagParser.LENIENT_CODEC`); and a `type` value without a
/// namespace gets `minecraft:`.
pub fn inline_to_json(tag: &Tag, key: Option<&str>) -> Value {
    match tag {
        Tag::Byte(value @ (0 | 1)) if !key.is_some_and(numeric_field) => Value::Bool(*value == 1),
        Tag::Byte(value) => Value::from(*value),
        Tag::Short(value) => Value::from(*value),
        Tag::Int(value) => Value::from(*value),
        Tag::Long(value) => Value::from(*value),
        Tag::Float(value) => Value::from(*value),
        Tag::Double(value) => Value::from(*value),
        Tag::String(text) => match key {
            Some("type") if !text.contains(':') => Value::String(format!("minecraft:{text}")),
            _ => Value::String(text.clone()),
        },
        Tag::ByteArray(values) => values.iter().map(|value| Value::from(*value)).collect(),
        Tag::IntArray(values) => values.iter().map(|value| Value::from(*value)).collect(),
        Tag::LongArray(values) => values.iter().map(|value| Value::from(*value)).collect(),
        Tag::List(values) => values
            .iter()
            .map(|value| inline_to_json(value, None))
            .collect(),
        Tag::Compound(_) if matches!(key, Some("nbt" | "minecraft:nbt")) => {
            Value::String(tag.to_snbt())
        }
        Tag::Compound(entries) => {
            // 分数的键是目标名，配方和进度的键是注册名。
            // Scores use objective names, recipes and advancements use registry names.
            let convert = |name: &str, value: &Tag| match (key, value) {
                (Some("scores"), Tag::Byte(n)) => Value::from(*n),
                (Some("recipes" | "advancements"), Tag::Byte(n)) => Value::Bool(*n != 0),
                _ => inline_to_json(value, Some(name)),
            };
            if entries.len() < 2 {
                return Value::Object(
                    entries
                        .iter()
                        .map(|(name, value)| (name.clone(), convert(name, value)))
                        .collect(),
                );
            }
            // 同档谓词保留解码顺序，内联复合标签按桶遍历。
            // Equal-rank predicates retain the compound's bucket order.
            let mut keys: Vec<_> = entries.iter().map(|(name, _)| name.clone()).collect();
            let order = mc_bamboo_protocol::components::java_hash::iteration_order(&keys);
            Value::Object(
                order
                    .into_iter()
                    .map(|i| {
                        let value = convert(&keys[i], &entries[i].1);
                        (std::mem::take(&mut keys[i]), value)
                    })
                    .collect(),
            )
        }
    }
}

/// 当前线程解析时要看的那一份里一个条目标签（`#名字`）展开成的条目名；没有这个标签是
/// `None`。
///
/// The element names an element tag (`#name`) expands to in the value the current thread
/// parses against; `None` when there is no such tag.
pub(crate) fn current_tag(kind: Kind, name: &str) -> Option<Vec<String>> {
    current(|data| data.layers.tags[kind.index()].get(name).cloned())
}

/// 运行 `f`，同时收集它解析时记下的按名字的引用。
///
/// Run `f`, collecting the references by name it records while parsing.
fn recording<T>(f: impl FnOnce() -> T) -> (T, Vec<Reference>) {
    /// 展开时也要把这一层收走，别让后面的引用记到已经不在解析的条目上。
    ///
    /// Also drops the frame on unwind, so later references are not recorded against an
    /// element that is no longer being parsed.
    struct Frame(bool);
    impl Frame {
        fn take(&mut self) -> Vec<Reference> {
            self.0 = false;
            RECORDING.with_borrow_mut(|frames| frames.pop().unwrap_or_default())
        }
    }
    impl Drop for Frame {
        fn drop(&mut self) {
            if self.0 {
                RECORDING.with_borrow_mut(|frames| {
                    frames.pop();
                });
            }
        }
    }
    RECORDING.with_borrow_mut(|frames| frames.push(Vec::new()));
    let mut frame = Frame(true);
    let result = f();
    (result, frame.take())
}

/// 记下正在解析的条目引用了哪个名字（没有在解析注册条目时什么都不做）。
///
/// Record that the element being parsed refers to a name (a no-op outside registry
/// element parsing).
pub(crate) fn record(kind: Kind, name: &str) {
    RECORDING.with_borrow_mut(|frames| {
        if let Some(frame) = frames.last_mut() {
            frame.push(Reference {
                kind,
                name: name.to_owned(),
            });
        }
    });
}

impl LootData {
    /// 内置数据、内置标签下的那一份，整个进程共用。
    ///
    /// The value for the built-in data under the built-in tags, shared by the process.
    pub fn built_in() -> &'static Arc<Self> {
        &BUILT_IN
    }

    /// 一代数据的战利品族。不做校验，见 [`Self::validate`]。
    ///
    /// The loot family of one generation. Nothing is validated here; see
    /// [`Self::validate`].
    pub fn new(tags: Arc<TagSnapshot>, layers: Layers) -> Self {
        Self {
            tags,
            entity_inputs: EntityInputs::from_layers(&layers),
            layers,
            tables: Cache::default(),
            predicates: Cache::default(),
            modifiers: Cache::default(),
            slot_sources: Cache::default(),
            trades: Cache::default(),
            enchantment_table: None,
            enchantments: OnceLock::new(),
        }
    }

    /// 换上本世界的附魔表（包改过附魔的世界）。
    ///
    /// Use the world's enchantment table (a world whose packs changed enchantments).
    pub fn with_enchantment_table(
        mut self,
        table: Option<Arc<mc_bamboo_data::enchantment::EnchantmentTable>>,
    ) -> Self {
        self.enchantment_table = table;
        self
    }

    /// 输入相同就能沿用这一份（连同已经解析好的缓存）。
    ///
    /// Whether the inputs are the same, so this value and its parse cache can be reused.
    pub fn same_inputs(
        &self,
        tags: &TagSnapshot,
        layers: &Layers,
        enchantment_table: Option<&Arc<mc_bamboo_data::enchantment::EnchantmentTable>>,
    ) -> bool {
        *self.tags == *tags
            && self.layers == *layers
            && match (&self.enchantment_table, enchantment_table) {
                (None, None) => true,
                (Some(ours), Some(theirs)) => Arc::ptr_eq(ours, theirs),
                _ => false,
            }
    }

    /// 这一代的标签。
    ///
    /// The tags of this generation.
    pub fn tags(&self) -> &TagSnapshot {
        &self.tags
    }

    /// 在当前线程上以这一份为准解析：`f` 里解析到的谓词、提供器名字和 `#标签` 都按这一代。
    ///
    /// Parse against this value on the current thread: predicate and provider names and
    /// `#tags` met inside `f` resolve in this generation.
    pub fn scope<T>(&self, f: impl FnOnce() -> T) -> T {
        struct Restore(*const LootData);
        impl Drop for Restore {
            fn drop(&mut self) {
                SCOPE.set(self.0);
            }
        }
        let _restore = Restore(SCOPE.replace(self));
        f()
    }

    /// 一个条目的原文：数据包那一层优先，否则是内置的。
    ///
    /// The raw text of an element: the data pack layer first, the built-in data otherwise.
    pub fn text(&self, kind: Kind, name: &str) -> Option<Arc<str>> {
        match self.layers.layer(kind).entries.get(name) {
            Some(entry) => entry.clone(),
            None => kind.built_in_text(name).map(Arc::from),
        }
    }

    /// 这个名字在不在这张表里。
    ///
    /// Whether the registry has an element of this name.
    pub fn contains(&self, kind: Kind, name: &str) -> bool {
        match self.layers.layer(kind).entries.get(name) {
            Some(entry) => entry.is_some(),
            None => kind.built_in_text(name).is_some(),
        }
    }

    /// 这张表里全部的名字，按字典序。
    ///
    /// Every name in the registry, in lexicographic order.
    pub fn names(&self, kind: Kind) -> Vec<String> {
        let layer = &self.layers.layer(kind).entries;
        let mut names: BTreeSet<&str> = kind
            .built_in()
            .iter()
            .map(|(name, _)| *name)
            .filter(|name| !layer.contains_key(*name))
            .collect();
        names.extend(
            layer
                .iter()
                .filter(|(_, text)| text.is_some())
                .map(|(name, _)| name.as_str()),
        );
        names.into_iter().map(str::to_owned).collect()
    }

    /// 解析一个注册条目的原文，同时收集它引用的名字。
    ///
    /// Parse the raw text of one registry element, collecting the names it refers to.
    fn parse_element<T>(
        &self,
        name: &str,
        text: &str,
        parse: impl FnOnce(&Value) -> Result<T>,
    ) -> Result<Parsed<T>> {
        let value: Value = serde_json::from_str(text)
            .map_err(|error| LootError::Invalid(format!("{name}: {error}")))?;
        let (parsed, references) = recording(|| self.scope(|| parse(&value)));
        let value = parsed.map_err(|error| match error {
            LootError::Invalid(message) => LootError::Invalid(format!("{name}: {message}")),
            error => error,
        })?;
        Ok(Parsed {
            value: Arc::new(value),
            references: references.into(),
        })
    }

    fn element<T>(
        &self,
        kind: Kind,
        cache: &Cache<T>,
        name: &str,
        parse: impl FnOnce(&Value) -> Result<T>,
    ) -> Result<Option<Parsed<T>>> {
        if let Some(parsed) = cache.get(name) {
            return Ok(Some(parsed));
        }
        let Some(text) = self.text(kind, name) else {
            return Ok(None);
        };
        let parsed = self.parse_element(name, &text, parse)?;
        Ok(Some(cache.insert(name, parsed)))
    }

    /// 按注册表名字取战利品表，解析结果按名字缓存在这一代里。
    ///
    /// A loot table by registry name; the parse result is cached by name in this
    /// generation.
    pub fn table(&self, name: &str) -> Result<Arc<LootTable>> {
        self.element(Kind::Table, &self.tables, name, LootTable::parse)?
            .map(|parsed| parsed.value)
            .ok_or_else(|| LootError::UnknownTable(name.to_owned()))
    }

    /// 按名字取谓词（命令的 `execute if predicate <名字>` 用）。没有这个名字是 `Ok(None)`。
    ///
    /// A predicate by name (for `execute if predicate <name>`). An unknown name is
    /// `Ok(None)`.
    pub fn predicate(&self, name: &str) -> Result<Option<Arc<LootCondition>>> {
        Ok(self
            .element(Kind::Predicate, &self.predicates, name, root_condition)?
            .map(|parsed| parsed.value))
    }

    /// 按名字取物品修饰器；同一个名字在这一代里返回同一个 `Arc`。没有、或解析不了都是
    /// `None`（校验过的一代里不会有解析不了的）。
    ///
    /// An item modifier by name; one name gives one `Arc` within the generation. Missing
    /// and unparsable both give `None` (a validated generation has none unparsable).
    pub fn item_modifier(&self, name: &str) -> Option<Arc<LootFunction>> {
        self.element(Kind::Modifier, &self.modifiers, name, root_function)
            .ok()
            .flatten()
            .map(|parsed| parsed.value)
    }

    /// 按名字取槽位来源的 JSON。
    ///
    /// The JSON of a slot source by name.
    pub(crate) fn slot_source_tag(&self, name: &str) -> Option<&[String]> {
        self.layers.tags[Kind::SlotSource.index()]
            .get(name)
            .map(Vec::as_slice)
    }

    pub(crate) fn slot_source(&self, name: &str) -> Option<Arc<Value>> {
        self.element(Kind::SlotSource, &self.slot_sources, name, root_slot_source)
            .ok()
            .flatten()
            .map(|parsed| parsed.value)
    }

    /// 按名字取一条解析好的交易。交易的定义是启动数据，这里只管按这一代标签解析的缓存。
    ///
    /// A parsed villager trade by name. Trade definitions are startup data; this only owns
    /// the cache of results parsed against this generation's tags.
    pub fn trade(&self, name: &str) -> Result<Arc<VillagerTrade>> {
        if let Some(parsed) = self.trades.get(name) {
            return Ok(parsed.value);
        }
        let raw: Arc<str> = match self.layers.trades.trades.entries.get(name) {
            Some(Some(text)) => Some(Arc::clone(text)),
            Some(None) => None,
            None => mc_bamboo_data::villager::trade(name).map(Arc::from),
        }
        .ok_or_else(|| LootError::Invalid(format!("unknown villager trade `{name}`")))?;
        let parsed = self
            .parse_element(name, &raw, VillagerTrade::parse)
            .map_err(|error| match error {
                LootError::Invalid(message) => {
                    LootError::Invalid(format!("villager trade `{message}`"))
                }
                error => error,
            })?;
        Ok(self.trades.insert(name, parsed).value)
    }

    /// 冻结注册表上一次绑定的交易标签。内置展开表没有覆盖层。
    /// Last trade tag bindings of the frozen registry. Built-in expansions have no overlay.
    pub fn trade_tags(&self) -> Option<&BTreeMap<String, Vec<String>>> {
        self.layers.trades.tags.as_ref()
    }

    /// 按名字解析一个交易集：原文和 `trades` 里的标签都按这一代（官方 `TradeSet` 的 `trades`
    /// 是引用交易的 `HolderSet`，标签在绑定时展开，没有的标签是空集合）。
    ///
    /// Parse a trade set by name, with its text and the tags in `trades` from this generation
    /// (official `TradeSet.trades` is a `HolderSet` of trade references whose tags expand when
    /// bound; a missing tag is an empty set).
    pub fn trade_set(&self, name: &str) -> Result<crate::trade::TradeSet> {
        let layer = &self.layers.trades;
        let Some(tags) = &layer.tags else {
            return crate::trade::TradeSet::parse_static(name);
        };
        let raw: Arc<str> = match layer.sets.entries.get(name) {
            Some(Some(text)) => Some(Arc::clone(text)),
            Some(None) => None,
            None => mc_bamboo_data::villager::trade_set(name).map(Arc::from),
        }
        .ok_or_else(|| LootError::Invalid(format!("unknown trade set `{name}`")))?;
        crate::trade::TradeSet::parse_text(name, &raw, |tag| {
            tags.get(tag).cloned().unwrap_or_default()
        })
    }

    /// 附魔定义，`supported_items` / `primary_items` / `exclusive_set` 里的标签按这一代
    /// 展开。顺序就是注册表顺序。
    ///
    /// The enchantment definitions with the tags in `supported_items` / `primary_items` /
    /// `exclusive_set` expanded in this generation. The order is the registry order.
    pub fn enchantment_defs(&self) -> &[EnchantmentDef] {
        self.enchantments.get_or_init(|| {
            let table = self
                .enchantment_table
                .as_deref()
                .unwrap_or_else(|| mc_bamboo_blocks::enchantment::core());
            self.scope(|| crate::names::parse_enchantments(table))
        })
    }

    /// 按注册表 ID 取附魔定义。
    ///
    /// An enchantment definition by registry id.
    pub fn enchantment_def(&self, id: i32) -> Option<&EnchantmentDef> {
        usize::try_from(id)
            .ok()
            .and_then(|index| self.enchantment_defs().get(index))
    }

    /// 官方 `ReloadableServerRegistries.reload` 对这六张表做的事：每个条目都要解得出来，
    /// 按名字的引用都要绑得上，引用不能绕回自己（`RecursiveElementReferenceProblem`，
    /// 唯一致命的校验问题）。任何一条不满足，整个候选作废。
    ///
    /// 内置条目本身是好的，所以只解析数据包提供的条目和它们够得着的内置条目；有内置条目
    /// 被过滤器屏蔽时，别的内置条目可能引用到它，这时全部解析一遍。
    ///
    /// What official `ReloadableServerRegistries.reload` demands of the six registries:
    /// every element decodes, every reference by name binds, and no reference chain comes
    /// back to itself (`RecursiveElementReferenceProblem`, the only fatal validation
    /// problem). One violation voids the whole candidate.
    ///
    /// Built-in elements are sound by themselves, so only pack elements and the built-in
    /// ones they reach are parsed; when a filter hides a built-in element, other built-in
    /// elements may refer to it, and then everything is parsed.
    pub fn validate(&self) -> std::result::Result<(), String> {
        if self.layers.is_empty() {
            return Ok(());
        }
        let hidden = self
            .layers
            .layers
            .iter()
            .any(|layer| layer.entries.values().any(Option::is_none));
        let mut roots: Vec<Reference> = Vec::new();
        for kind in Kind::ALL {
            if hidden {
                roots.extend(
                    self.names(kind)
                        .into_iter()
                        .map(|name| Reference { kind, name }),
                );
            } else {
                let mut names: Vec<&String> = self.layers.layer(kind).entries.keys().collect();
                names.sort_unstable();
                roots.extend(names.into_iter().map(|name| Reference {
                    kind,
                    name: name.clone(),
                }));
            }
        }
        let mut done: HashSet<Reference> = HashSet::new();
        for root in roots {
            let mut path = Vec::new();
            self.visit(&root, &mut path, &mut done)?;
        }
        Ok(())
    }

    /// 深度优先走引用图：`path` 上再遇到同一个条目就是递归引用。
    ///
    /// Depth-first over the reference graph: meeting an element already on `path` is a
    /// recursive reference.
    fn visit(
        &self,
        element: &Reference,
        path: &mut Vec<Reference>,
        done: &mut HashSet<Reference>,
    ) -> std::result::Result<(), String> {
        if done.contains(element) {
            return Ok(());
        }
        let registry = element.kind.directory();
        if path.contains(element) {
            return Err(format!(
                "{} of type minecraft:{registry} is recursively called",
                element.name
            ));
        }
        if path.len() > 512 {
            return Err(format!(
                "references under {} of type minecraft:{registry} nest too deeply",
                element.name
            ));
        }
        let references = self
            .references(element)
            .map_err(|error| {
                format!(
                    "Failed to parse {} from minecraft:{registry}: {error}",
                    element.name
                )
            })?
            .ok_or_else(|| {
                format!(
                    "Unbound values in registry minecraft:{registry}: [{}]",
                    element.name
                )
            })?;
        path.push(element.clone());
        for reference in references.iter() {
            self.visit(reference, path, done)?;
        }
        path.pop();
        done.insert(element.clone());
        Ok(())
    }

    /// 一个条目引用的名字；`Ok(None)` 是没有这个条目。本实现还不支持的节点不算解码失败。
    ///
    /// The names one element refers to; `Ok(None)` when there is no such element. A node
    /// this implementation does not support yet is not a decoding failure.
    fn references(&self, element: &Reference) -> Result<Option<Arc<[Reference]>>> {
        let name = element.name.as_str();
        let references = match element.kind {
            Kind::Table => self
                .element(Kind::Table, &self.tables, name, LootTable::parse)
                .map(|parsed| parsed.map(|parsed| parsed.references)),
            Kind::Predicate => self
                .element(Kind::Predicate, &self.predicates, name, root_condition)
                .map(|parsed| parsed.map(|parsed| parsed.references)),
            Kind::Modifier => self
                .element(Kind::Modifier, &self.modifiers, name, root_function)
                .map(|parsed| parsed.map(|parsed| parsed.references)),
            Kind::SlotSource => self
                .element(Kind::SlotSource, &self.slot_sources, name, root_slot_source)
                .map(|parsed| parsed.map(|parsed| parsed.references)),
            Kind::IntProvider | Kind::FloatProvider => {
                let Some(text) = self.text(element.kind, name) else {
                    return Ok(None);
                };
                let int = element.kind == Kind::IntProvider;
                self.parse_element(name, &text, |value| {
                    // 文件的根按 `DIRECT_CODEC` 解码，不能只写一个别的提供器的名字。
                    // The root of a file decodes as `DIRECT_CODEC`, so it cannot be just
                    // the name of another provider.
                    if value.is_string() {
                        return Err(LootError::Invalid(format!(
                            "Not a number provider: {value}"
                        )));
                    }
                    if int {
                        crate::number::parse_int_provider(value, name).map(drop)
                    } else {
                        crate::number::parse_float_provider(value, name).map(drop)
                    }
                })
                .map(|parsed| Some(parsed.references))
            }
        };
        match references {
            Err(LootError::Unsupported(_)) => Ok(Some(Arc::from(Vec::new()))),
            other => other,
        }
    }
}

/// 注册表里的谓词文件：官方 `LootItemCondition.DIRECT_CODEC`，只收带 `type` 的对象。
///
/// A predicate file of the registry: official `LootItemCondition.DIRECT_CODEC`, which
/// only takes an object with a `type`.
fn root_condition(value: &Value) -> Result<LootCondition> {
    if !value.is_object() {
        return Err(LootError::Invalid(format!("Not a JSON object: {value}")));
    }
    LootCondition::parse(value)
}

/// 注册表里的物品修饰器文件：官方 `RegistryDataLoader.RELOADABLE_REGISTRIES` 给这张表用的
/// 是 `LootItemFunctions.TYPED_CODEC`，只收带 `type` 的对象（要好几个函数就写
/// `minecraft:sequence`）。
///
/// An item modifier file of the registry: official `RegistryDataLoader.RELOADABLE_REGISTRIES`
/// decodes this registry with `LootItemFunctions.TYPED_CODEC`, which only takes an object
/// with a `type` (several functions are a `minecraft:sequence`).
fn root_function(value: &Value) -> Result<LootFunction> {
    if !value.is_object() {
        return Err(LootError::Invalid(format!("Not a JSON object: {value}")));
    }
    LootFunction::parse(value)
}

/// 注册表里的槽位来源文件：官方给这张表用的是 `SlotSources.TYPED_CODEC`，只收带 `type`
/// 的对象（内联的数组写法只在引用的位置上有）。
///
/// A slot source file of the registry: official decodes this registry with
/// `SlotSources.TYPED_CODEC`, which only takes an object with a `type` (the inline array
/// spelling exists only where a source is referenced).
fn root_slot_source(value: &Value) -> Result<Value> {
    if !value.is_object() {
        return Err(LootError::Invalid(format!("Not a JSON object: {value}")));
    }
    crate::slot_source::check(value)?;
    Ok(value.clone())
}

#[cfg(test)]
mod inline_tests {
    use super::*;

    #[test]
    fn inline_byte_bounds_and_boolean_flags_can_coexist() {
        let tag = mc_bamboo_nbt::parse_snbt(
            r#"{type:entity_properties,entity:this,predicate:{flags:{is_sneaking:0b,is_on_ground:1b},"type_specific/player":{level:{min:0b,max:1b},recipes:{level:1b}}}}"#,
        ).unwrap();
        let value = inline_to_json(&tag, None);
        let player = &value["predicate"]["type_specific/player"];
        assert_eq!(player["level"]["min"], 0);
        assert_eq!(player["level"]["max"], 1);
        assert_eq!(player["recipes"]["level"], true);
        assert_eq!(value["predicate"]["flags"]["is_sneaking"], false);
        assert_eq!(value["predicate"]["flags"]["is_on_ground"], true);
        LootCondition::parse(&value).unwrap();
        let scores = mc_bamboo_nbt::parse_snbt("{scores:{flag:0b,test:1b}}").unwrap();
        let value = inline_to_json(&scores, None);
        assert_eq!(value["scores"]["flag"], 0);
        assert_eq!(value["scores"]["test"], 1);
    }
}
