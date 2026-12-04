//! 内置世界注册表的配置帧，运行时共享生成好的字节。
//! Configuration frames shared by worlds using the core registry definitions.

pub use crate::generated::world_registry_files::{CORE_FILES, CORE_TABLES};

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
pub const WIRED_TABLES: &[&str] = &["minecraft:painting_variant", "minecraft:chat_type"];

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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorldTables {
    /// 画：按本世界 ID 排列的键和（宽，高）。
    /// Paintings: keys and (width, height) in this world's id order.
    pub paintings: Option<Vec<(String, (i32, i32))>>,
    /// 聊天类型：按本世界 ID 排列的键和聊天栏装饰。
    /// Chat types: keys and chat decorations in this world's id order.
    pub chat_types: Option<Vec<(String, OwnedChatDecoration)>>,
}

impl WorldTables {
    /// 是否全部沿用核心表。
    /// Whether every table is the core table.
    pub fn is_core(&self) -> bool {
        self.paintings.is_none() && self.chat_types.is_none()
    }

    /// 某张表与核心不同时，按本世界 ID 顺序给出它的键。
    /// The keys of a table in this world's id order when it differs from core.
    pub fn keys(&self, registry: &str) -> Option<Vec<&str>> {
        match registry {
            "minecraft:painting_variant" => self
                .paintings
                .as_ref()
                .map(|table| table.iter().map(|(key, _)| key.as_str()).collect()),
            "minecraft:chat_type" => self
                .chat_types
                .as_ref()
                .map(|table| table.iter().map(|(key, _)| key.as_str()).collect()),
            _ => None,
        }
    }
}

/// 画表在一个世界里的冻结视图。
/// The frozen painting table of one world.
#[derive(Debug)]
pub struct PaintingTable {
    pub keys: &'static [&'static str],
    pub sizes: &'static [(i32, i32)],
}

/// 聊天类型表在一个世界里的冻结视图。
/// The frozen chat type table of one world.
#[derive(Debug)]
pub struct ChatTable {
    pub keys: &'static [&'static str],
    pub decorations: &'static [ChatDecoration],
    /// [`ChatKey`] 对应的本世界 ID。
    /// This world's id of each [`ChatKey`].
    pub bound: [i32; 7],
}

/// 已绑定到进程的启动表视图；没有包改动接入表时不存在，读者直接用核心静态表。
/// The startup tables bound to the process. Absent when no pack changes a wired table, in which case
/// readers use the core statics directly.
#[derive(Debug)]
pub struct WorldRegistries {
    pub paintings: Option<PaintingTable>,
    pub chat_types: Option<ChatTable>,
    source: WorldTables,
}

static ACTIVE: std::sync::atomic::AtomicPtr<WorldRegistries> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
static HOLDERS: std::sync::Mutex<usize> = std::sync::Mutex::new(0);

/// 当前世界绑定的启动表。一次原子读；核心世界返回 `None`。
/// The startup tables bound by the open world. One atomic load; `None` for a core world.
#[inline]
pub fn active() -> Option<&'static WorldRegistries> {
    let pointer = ACTIVE.load(std::sync::atomic::Ordering::Acquire);
    // SAFETY: 指针只来自 `Box::leak`，绑定撤销后内存仍然有效。
    // SAFETY: the pointer only comes from `Box::leak` and stays valid after the binding is released.
    unsafe { pointer.as_ref() }
}

/// 某张同步表在当前世界的键，下标就是线上 ID。
/// The keys of a synced table in the open world, indexed by wire id.
pub fn keys(registry: &str) -> Option<&'static [&'static str]> {
    if let Some(keys) = active().and_then(|world| world.keys(registry)) {
        return Some(keys);
    }
    crate::registries::SYNCED_REGISTRIES
        .iter()
        .find(|candidate| candidate.name == registry)
        .map(|candidate| candidate.entries)
}

impl WorldRegistries {
    /// 某张表在本世界与核心不同时的键。
    /// The keys of a table when this world's copy differs from core.
    pub fn keys(&self, registry: &str) -> Option<&'static [&'static str]> {
        match registry {
            "minecraft:painting_variant" => self.paintings.as_ref().map(|table| table.keys),
            "minecraft:chat_type" => self.chat_types.as_ref().map(|table| table.keys),
            _ => None,
        }
    }
}

/// 当前世界里某个聊天类型的线上 ID。
/// The wire id of a chat type in the open world.
#[inline]
pub fn chat_type_id(key: ChatKey) -> i32 {
    match active().and_then(|world| world.chat_types.as_ref()) {
        Some(table) => table.bound[key as usize],
        None => key as i32,
    }
}

/// 当前世界里某个聊天类型 ID 的聊天栏装饰。
/// The chat decoration of a chat type id in the open world.
pub fn chat_decoration(id: i32) -> Option<&'static ChatDecoration> {
    let index = usize::try_from(id).ok()?;
    match active().and_then(|world| world.chat_types.as_ref()) {
        Some(table) => table.decorations.get(index),
        None => CORE_CHAT_DECORATIONS.get(index),
    }
}

/// 一个打开的世界对进程绑定的持有。全部持有者释放后恢复核心表。
/// One open world's hold on the process binding. Core tables return once every holder is released.
#[derive(Debug)]
pub struct Binding(());

impl Drop for Binding {
    fn drop(&mut self) {
        let mut holders = HOLDERS.lock().unwrap_or_else(|error| error.into_inner());
        *holders -= 1;
        if *holders == 0 {
            ACTIVE.store(std::ptr::null_mut(), std::sync::atomic::Ordering::Release);
        }
    }
}

fn leak_keys<'a>(keys: impl Iterator<Item = &'a String>) -> &'static [&'static str] {
    let keys: Vec<&'static str> = keys.map(|key| &*key.clone().leak()).collect();
    keys.leak()
}

/// 把一个世界的启动表绑定到进程，供没有世界上下文的编解码读者使用（和标签的
/// `install_tags` 是同一类过渡安装点）。核心世界不需要绑定。绑定的内容随进程保留，
/// 每次打开改动了接入表的世界增加一份。同一进程里已有内容不同的绑定时拒绝，避免两个世界串表。
///
/// Bind one world's startup tables to the process for codec readers without a world context (the
/// same kind of transitional install point as `install_tags`). Core worlds bind nothing. Bound
/// content stays allocated for the process; each open of a world with changed wired tables adds one
/// copy. A second binding with different content is refused so two worlds cannot cross tables.
pub fn bind(tables: &WorldTables) -> Result<Option<Binding>, String> {
    if tables.is_core() {
        return Ok(None);
    }
    let mut holders = HOLDERS.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(current) = active().filter(|_| *holders > 0) {
        if current.source != *tables {
            return Err(
                "another open world in this process uses different startup registries".to_owned(),
            );
        }
        *holders += 1;
        return Ok(Some(Binding(())));
    }
    let paintings = tables.paintings.as_ref().map(|table| PaintingTable {
        keys: leak_keys(table.iter().map(|(key, _)| key)),
        sizes: table
            .iter()
            .map(|(_, size)| *size)
            .collect::<Vec<_>>()
            .leak(),
    });
    let chat_types = match &tables.chat_types {
        Some(table) => {
            let keys = leak_keys(table.iter().map(|(key, _)| key));
            let mut bound = [0; 7];
            for (slot, name) in bound.iter_mut().zip(crate::registries::chat_type::NAMES) {
                let id = keys.iter().position(|key| key == name).ok_or_else(|| {
                    format!("chat type {name} is bound by the server but is not registered")
                })?;
                *slot = id as i32;
            }
            let decorations: Vec<ChatDecoration> = table
                .iter()
                .map(|(_, decoration)| ChatDecoration {
                    translation_key: &*decoration.translation_key.clone().leak(),
                    parameters: &*decoration.parameters.clone().leak(),
                })
                .collect();
            Some(ChatTable {
                keys,
                decorations: decorations.leak(),
                bound,
            })
        }
        None => None,
    };
    let world = Box::leak(Box::new(WorldRegistries {
        paintings,
        chat_types,
        source: tables.clone(),
    }));
    ACTIVE.store(world, std::sync::atomic::Ordering::Release);
    *holders = 1;
    Ok(Some(Binding(())))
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
