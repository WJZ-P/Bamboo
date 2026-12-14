//! 内置世界注册表的配置帧，运行时共享生成好的字节。
//! Configuration frames shared by worlds using the core registry definitions.

pub use crate::generated::world_registry_files::{CORE_FILES, CORE_TABLES};
use crate::{keyed::KeyedTable, variant::VariantTable};

/// 注册表所有条目绑定之后的校验规则。
/// Validation applied after all registry holders have been bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Validator {
    /// 无额外的整表约束。
    /// No additional table-wide constraint.
    None,
    /// 至少需要一个条目。
    /// At least one element must be present.
    NonEmpty,
    /// 同一时钟的时间标记名称必须唯一。
    /// Marker names must be unique within a clock.
    Timeline,
}

/// 开世界时参加加载的一张核心表。
/// A core registry participating in world loading.
pub struct CoreTable {
    /// 完整注册表键。
    /// Qualified registry key.
    pub name: &'static str,
    /// 解码和绑定之后的校验。
    /// Validation following decoding and binding.
    pub validator: Validator,
    /// 数字 ID 顺序的核心条目，维度层来自正常世界预设的 bake。
    /// Core keys in numeric order, including the baked normal dimension stems.
    pub keys: &'static [&'static str],
}

/// 确认全部已知包的 32 个注册表帧。
/// The 32 registry frames for an exact known-pack reply.
pub const CORE_CONFIRMED: &[u8] = include_bytes!("generated/registry_confirmed.bin");

/// 其余回执的 32 个注册表帧，每条定义包含完整的网络 NBT。
/// The 32 registry frames with all network NBT for other replies.
pub const CORE_FULL: &[u8] = include_bytes!("generated/registry_full.bin");

/// 本次开世界时接入游戏逻辑的启动表。其余启动表沿用核心定义。
/// Startup tables wired to gameplay for one world open. Other startup tables keep their core definitions.
pub const WIRED_TABLES: &[&str] = &[
    "minecraft:painting_variant",
    "minecraft:chat_type",
    "minecraft:cat_variant",
    "minecraft:cat_sound_variant",
    "minecraft:chicken_variant",
    "minecraft:chicken_sound_variant",
    "minecraft:cow_variant",
    "minecraft:cow_sound_variant",
    "minecraft:frog_variant",
    "minecraft:pig_variant",
    "minecraft:pig_sound_variant",
    "minecraft:wolf_variant",
    "minecraft:wolf_sound_variant",
    "minecraft:zombie_nautilus_variant",
    "minecraft:banner_pattern",
    "minecraft:damage_type",
    "minecraft:decorated_pot_pattern",
    "minecraft:dialog",
    "minecraft:enchantment",
    "minecraft:enchantment_provider",
    "minecraft:instrument",
    "minecraft:jukebox_song",
    "minecraft:trim_material",
    "minecraft:trim_pattern",
    "minecraft:villager_trade",
    "minecraft:trade_set",
    "minecraft:trial_spawner",
    "minecraft:block_transformer",
    crate::keyed::BLOCK_STATE_PROVIDER,
    "minecraft:sulfur_cube_archetype",
    "minecraft:world_clock",
    "minecraft:timeline",
    "minecraft:worldgen/biome",
    "minecraft:worldgen/noise",
    "minecraft:worldgen/density_function",
    "minecraft:worldgen/noise_settings",
    "minecraft:worldgen/material_rule",
    "minecraft:worldgen/material_condition",
    "minecraft:worldgen/carver",
    "minecraft:worldgen/structure",
    "minecraft:worldgen/multi_noise_biome_source_parameter_list",
    "minecraft:worldgen/feature",
    "minecraft:worldgen/placed_feature",
    "minecraft:worldgen/structure_set",
    "minecraft:worldgen/flat_level_generator_preset",
    "minecraft:worldgen/world_preset",
    "minecraft:dimension",
    "minecraft:dimension_type",
    "minecraft:worldgen/processor_list",
    "minecraft:worldgen/template_pool",
    "minecraft:test_environment",
    "minecraft:test_instance",
];

/// 聊天装饰里的一个参数（官方 `ChatTypeDecoration.Parameter`）。
/// One parameter of a chat decoration (official `ChatTypeDecoration.Parameter`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatParameter {
    Sender,
    Target,
    Content,
}

impl ChatParameter {
    /// 官方序列化名。
    /// The official serialized name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sender => "sender",
            Self::Target => "target",
            Self::Content => "content",
        }
    }

    /// 按官方序列化名解析。
    /// Parse the official serialized name.
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Sender, Self::Target, Self::Content]
            .into_iter()
            .find(|parameter| parameter.name() == name)
    }
}

/// 一种聊天类型在聊天栏里的装饰：翻译键和参数顺序。样式只影响客户端，随网络定义下发。
/// The chat decoration of one chat type: translation key and parameter order. The style only affects
/// clients and travels with the network definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatDecoration<
    S: AsRef<str> = &'static str,
    P: AsRef<[ChatParameter]> = &'static [ChatParameter],
> {
    pub translation_key: S,
    pub parameters: P,
}

use ChatParameter::{Content, Sender, Target};

/// 核心聊天类型的聊天栏装饰，下标是核心注册表 ID。
/// Chat decorations of the core chat types, indexed by core registry id.
pub static CORE_CHAT_DECORATIONS: [ChatDecoration; 7] = [
    ChatDecoration {
        translation_key: "chat.type.text",
        parameters: &[Sender, Content],
    },
    ChatDecoration {
        translation_key: "chat.type.emote",
        parameters: &[Sender, Content],
    },
    ChatDecoration {
        translation_key: "commands.message.display.incoming",
        parameters: &[Sender, Content],
    },
    ChatDecoration {
        translation_key: "commands.message.display.outgoing",
        parameters: &[Target, Content],
    },
    ChatDecoration {
        translation_key: "chat.type.announcement",
        parameters: &[Sender, Content],
    },
    ChatDecoration {
        translation_key: "chat.type.team.text",
        parameters: &[Target, Sender, Content],
    },
    ChatDecoration {
        translation_key: "chat.type.team.sent",
        parameters: &[Target, Sender, Content],
    },
];

/// 服务端代码按键绑定的聊天类型（官方 `ChatType` 里的七个 `ResourceKey`），顺序同核心注册表。
/// Chat types the server binds by key (the seven `ResourceKey`s of official `ChatType`), in core order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum ChatKey {
    Chat,
    EmoteCommand,
    MsgCommandIncoming,
    MsgCommandOutgoing,
    SayCommand,
    TeamMsgCommandIncoming,
    TeamMsgCommandOutgoing,
}

/// 一个世界自己拥有的聊天装饰。
/// A chat decoration owned by one world.
pub type OwnedChatDecoration = ChatDecoration<String, Vec<ChatParameter>>;

/// 加载器交来的、由一个世界拥有的启动表内容。只包含与核心不同的表。
/// Startup tables owned by one world as handed over by the loader. Only tables differing from core.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorldTables {
    /// 画：按本世界 ID 排列的键和（宽，高）。
    /// Paintings: keys and (width, height) in this world's id order.
    pub paintings: Option<Vec<(String, (i32, i32))>>,
    /// 聊天类型：按本世界 ID 排列的键和聊天栏装饰。
    /// Chat types: keys and chat decorations in this world's id order.
    pub chat_types: Option<Vec<(String, OwnedChatDecoration)>>,
    /// 与核心不同的动物变种表（[`crate::variant`]）。
    /// Animal variant tables differing from core ([`crate::variant`]).
    pub variants: Vec<VariantTable>,
    /// 与核心不同的按键表（[`crate::keyed`]）。
    /// Keyed tables differing from core ([`crate::keyed`]).
    pub keyed: Vec<KeyedTable>,
    /// 包改了时间线表时整张表的定义，按本世界 ID 排（[`crate::timeline`]）。
    /// The whole timeline table in this world's id order when packs changed it
    /// ([`crate::timeline`]).
    pub timelines: Option<Vec<crate::timeline::Timeline>>,
    /// 包改了 `test_instance` 表时它的键，按本世界 ID 排。命令的资源选择器在解析时按它核对。
    /// The keys of the `test_instance` table in this world's id order when packs changed it.
    /// Resource selectors in commands are checked against it while parsing.
    pub test_instances: Option<Vec<String>>,
}

impl WorldTables {
    /// 是否全部沿用核心表。
    /// Whether every table is the core table.
    pub fn is_core(&self) -> bool {
        self.paintings.is_none()
            && self.chat_types.is_none()
            && self.variants.is_empty()
            && self.keyed.is_empty()
            && self.timelines.is_none()
            && self.test_instances.is_none()
    }

    /// 与核心不同的一张变种表。
    /// One variant table differing from core.
    pub fn variant(&self, registry: &str) -> Option<&VariantTable> {
        self.variants
            .iter()
            .find(|table| table.registry == registry)
    }

    /// 某张表与核心不同时，按本世界 ID 顺序给出它的键。
    /// The keys of a table in this world's id order when it differs from core.
    pub fn keys(&self, registry: &str) -> Option<Vec<&str>> {
        match registry {
            "minecraft:timeline" => self.timelines.as_ref().map(|timelines| {
                timelines
                    .iter()
                    .map(|timeline| timeline.key.as_str())
                    .collect()
            }),
            "minecraft:test_instance" => self
                .test_instances
                .as_ref()
                .map(|keys| keys.iter().map(String::as_str).collect()),
            "minecraft:painting_variant" => self
                .paintings
                .as_ref()
                .map(|table| table.iter().map(|(key, _)| key.as_str()).collect()),
            "minecraft:chat_type" => self
                .chat_types
                .as_ref()
                .map(|table| table.iter().map(|(key, _)| key.as_str()).collect()),
            _ => self
                .variants
                .iter()
                .find(|table| table.registry == registry)
                .map(|table| &table.keys)
                .or_else(|| {
                    self.keyed
                        .iter()
                        .find(|table| table.registry == registry)
                        .map(|table| &table.keys)
                })
                .map(|keys| keys.iter().map(String::as_str).collect()),
        }
    }
}

/// 画表在一个世界里的冻结视图。
/// The frozen painting table of one world.
#[derive(Debug, PartialEq, Eq)]
pub struct PaintingTable {
    pub keys: Vec<String>,
    pub sizes: Vec<(i32, i32)>,
}

/// 聊天类型表在一个世界里的冻结视图。
/// The frozen chat type table of one world.
#[derive(Debug, PartialEq, Eq)]
pub struct ChatTable {
    pub keys: Vec<String>,
    pub decorations: Vec<OwnedChatDecoration>,
    /// [`ChatKey`] 对应的本世界 ID。
    /// This world's id of each [`ChatKey`].
    pub bound: [i32; 7],
}

/// 一个世界的启动表视图，归这个世界的数据所有（[`crate::world_data::WorldData`]），随它
/// 释放。没有包改动接入表的世界没有这一份，读者直接用核心静态表。
///
/// The startup tables of one world, owned by that world's data
/// ([`crate::world_data::WorldData`]) and freed with it. A world whose packs change no wired
/// table has none, and readers use the core statics directly.
#[derive(Debug, Default, PartialEq)]
pub struct WorldRegistries {
    pub paintings: Option<PaintingTable>,
    pub chat_types: Option<ChatTable>,
    /// 与核心不同的动物变种表。
    /// Animal variant tables differing from core.
    pub variants: Vec<VariantTable>,
    /// 与核心不同的按键表。
    /// Keyed tables differing from core.
    pub keyed: Vec<KeyedTable>,
    /// 包改了时间线或时间线标签时，本世界的时间线和各维度叠的时间线（[`crate::timeline`]）。
    /// This world's timelines and each dimension's timeline list when packs changed timelines or
    /// their tags ([`crate::timeline`]).
    pub timelines: Option<std::sync::Arc<crate::timeline::TimelineSet>>,
    /// 包改了 `test_instance` 表时它的键，按本世界 ID 排。
    /// The keys of the `test_instance` table in this world's id order when packs changed it.
    pub test_instances: Option<Vec<String>>,
}

impl WorldRegistries {
    /// 把加载器交来的表冻结成读者用的视图；全部沿用核心表时是 `None`。服务端按键绑定的
    /// 聊天类型缺了一个就报错。
    ///
    /// Freeze the tables the loader handed over into the view readers use; `None` when every
    /// table is the core one. A chat type the server binds by key that is missing is an error.
    pub fn new(tables: &WorldTables) -> Result<Option<Self>, String> {
        if tables.is_core() {
            return Ok(None);
        }
        let paintings = tables.paintings.as_ref().map(|table| PaintingTable {
            keys: table.iter().map(|(key, _)| key.clone()).collect(),
            sizes: table.iter().map(|(_, size)| *size).collect(),
        });
        let chat_types = match &tables.chat_types {
            Some(table) => {
                let keys: Vec<String> = table.iter().map(|(key, _)| key.clone()).collect();
                let mut bound = [0; 7];
                for (slot, name) in bound.iter_mut().zip(crate::registries::chat_type::NAMES) {
                    let id = keys.iter().position(|key| key == name).ok_or_else(|| {
                        format!("chat type {name} is bound by the server but is not registered")
                    })?;
                    *slot = id as i32;
                }
                Some(ChatTable {
                    keys,
                    decorations: table
                        .iter()
                        .map(|(_, decoration)| decoration.clone())
                        .collect(),
                    bound,
                })
            }
            None => None,
        };
        if !tables.variants.is_empty() {
            crate::variant::note_pack_tables();
        }
        if !tables.keyed.is_empty() {
            crate::keyed::note_pack_tables();
        }
        Ok(Some(Self {
            paintings,
            chat_types,
            variants: tables.variants.clone(),
            keyed: tables.keyed.clone(),
            timelines: None,
            test_instances: tables.test_instances.clone(),
        }))
    }

    /// 挂上本世界的时间线；原来没有启动表视图时新建一份只带时间线的。
    ///
    /// Attach this world's timelines, creating a view holding only them when there was none.
    pub fn with_timelines(
        registries: Option<Self>,
        timelines: std::sync::Arc<crate::timeline::TimelineSet>,
    ) -> Self {
        crate::timeline::note_pack_tables();
        let mut registries = registries.unwrap_or_default();
        registries.timelines = Some(timelines);
        registries
    }

    /// 与核心不同的一张变种表。
    /// One variant table differing from core.
    pub fn variant(&self, registry: &str) -> Option<&VariantTable> {
        self.variants
            .iter()
            .find(|table| table.registry == registry)
    }

    /// 与核心不同的一张按键表。
    /// One keyed table differing from core.
    pub fn keyed(&self, registry: &str) -> Option<&KeyedTable> {
        self.keyed.iter().find(|table| table.registry == registry)
    }

    /// 某张表在本世界与核心不同时的键，下标就是线上 ID。
    /// The keys of a table when this world's copy differs from core, indexed by wire id.
    pub fn keys(&self, registry: &str) -> Option<&[String]> {
        match registry {
            "minecraft:painting_variant" => self.paintings.as_ref().map(|table| &table.keys[..]),
            "minecraft:chat_type" => self.chat_types.as_ref().map(|table| &table.keys[..]),
            "minecraft:test_instance" => self.test_instances.as_deref(),
            _ => self
                .variant(registry)
                .map(|table| &table.keys[..])
                .or_else(|| self.keyed(registry).map(|table| &table.keys[..])),
        }
    }
}

/// 当前线程绑定的世界的启动表，见 [`crate::world_data`]。核心世界返回 `None`。
/// The startup tables of the world bound to this thread, see [`crate::world_data`]. `None` for a
/// core world.
#[inline]
pub fn active() -> Option<crate::world_data::ActiveRegistries> {
    crate::world_data::active_registries()
}

/// 某张同步表在当前世界的条目数。
/// The number of entries of a synced table in the bound world.
pub fn entry_count(registry: &str) -> Option<usize> {
    if let Some(world) = active()
        && let Some(keys) = world.keys(registry)
    {
        return Some(keys.len());
    }
    core_keys(registry).map(<[_]>::len)
}

/// 某张同步表在当前世界里第 `id` 个键。
/// The key at `id` of a synced table in the bound world.
pub fn key(registry: &str, id: usize) -> Option<std::borrow::Cow<'static, str>> {
    if let Some(world) = active()
        && let Some(keys) = world.keys(registry)
    {
        return keys.get(id).map(|key| key.clone().into());
    }
    core_keys(registry)?.get(id).map(|&key| key.into())
}

/// 某张同步表在当前世界里一个键的线上 ID。
/// The wire id of a key of a synced table in the bound world.
pub fn id_of(registry: &str, name: &str) -> Option<usize> {
    if let Some(world) = active()
        && let Some(keys) = world.keys(registry)
    {
        return keys.iter().position(|key| key == name);
    }
    core_keys(registry)?.iter().position(|&key| key == name)
}

/// 某张同步表在当前世界里有没有满足条件的键。
/// Whether a synced table has a key satisfying the predicate in the bound world.
pub fn any_key(registry: &str, mut matches: impl FnMut(&str) -> bool) -> bool {
    if let Some(world) = active()
        && let Some(keys) = world.keys(registry)
    {
        return keys.iter().any(|key| matches(key));
    }
    core_keys(registry).is_some_and(|keys| keys.iter().any(|key| matches(key)))
}

fn core_keys(registry: &str) -> Option<&'static [&'static str]> {
    crate::registries::SYNCED_REGISTRIES
        .iter()
        .find(|candidate| candidate.name == registry)
        .map(|candidate| candidate.entries)
}

/// 当前世界里某个聊天类型的线上 ID。
/// The wire id of a chat type in the bound world.
#[inline]
pub fn chat_type_id(key: ChatKey) -> i32 {
    match active()
        .as_deref()
        .and_then(|world| world.chat_types.as_ref())
    {
        Some(table) => table.bound[key as usize],
        None => key as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registries::SYNCED_REGISTRIES;

    #[test]
    fn core_files_register_in_world_order_and_stems_come_from_the_preset() {
        assert_eq!(CORE_TABLES.len(), 52);
        assert_eq!(CORE_FILES.len(), 1995);
        for table in CORE_TABLES {
            let path = table.name.strip_prefix("minecraft:").unwrap();
            let prefix = format!("minecraft/{path}/");
            let mut keys: Vec<_> = CORE_FILES
                .iter()
                .filter_map(|(key, _)| key.strip_prefix(&prefix))
                .collect();
            keys.sort_unstable();
            if path == "dimension" {
                assert!(keys.is_empty());
                assert_eq!(
                    table.keys,
                    [
                        "minecraft:overworld",
                        "minecraft:the_nether",
                        "minecraft:the_end"
                    ]
                );
            } else {
                let ids: Vec<_> = keys
                    .iter()
                    .map(|file| format!("minecraft:{}", file.strip_suffix(".json").unwrap()))
                    .collect();
                assert_eq!(ids, table.keys, "{}", table.name);
            }
        }
        for synced in SYNCED_REGISTRIES {
            let world = CORE_TABLES
                .iter()
                .find(|table| table.name == synced.name)
                .unwrap();
            assert_eq!(world.keys, synced.entries, "{}", synced.name);
        }
    }
}
