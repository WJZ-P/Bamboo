//! 官方 26.3 的进度树、显示排版和玩家进度的纯数据结构。
//!
//! 这里没有玩家、世界、岛和文件 IO：全服共享的只读树由 [`AdvancementTree::global`]
//! 提供，单个玩家的完成状态在 [`AdvancementProgress`]，存档 JSON 的编解码在
//! [`progress_file`]。运行时监听、触发器、奖励和网络包由 `mc-bamboo-game` 接进来。
//!
//! The pure data model for vanilla 26.3 advancements: the shared read-only tree,
//! display layout and per-player progress. No world state or IO lives here.

pub mod layout;
pub mod progress_file;

#[cfg(test)]
mod layout_regression;

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, OnceLock},
};

use mc_bamboo_protocol::{components::stack::ItemStackTemplate, item::ItemStack, text::Component};
use serde_json::Value;

/// 显示边框，官方 `AdvancementType` 的注册表顺序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Frame {
    #[default]
    Task,
    Challenge,
    Goal,
}

impl Frame {
    /// 数据包里 `frame` 字段的值；缺省是 `task`。
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "task" => Some(Self::Task),
            "challenge" => Some(Self::Challenge),
            "goal" => Some(Self::Goal),
            _ => None,
        }
    }

    /// 官方 `AdvancementType.getSerializedName`。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Challenge => "challenge",
            Self::Goal => "goal",
        }
    }

    /// 公告用的翻译键，官方 `createAnnouncement` 拼出来的串。
    pub const fn announcement_key(self) -> &'static str {
        match self {
            Self::Task => "chat.type.advancement.task",
            Self::Challenge => "chat.type.advancement.challenge",
            Self::Goal => "chat.type.advancement.goal",
        }
    }
}

/// 一个显示节点，官方 `DisplayInfo`。
#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    /// 完整图标，含数量和组件补丁。
    /// The full icon including its count and component patch.
    pub icon: ItemStackTemplate,
    pub title: Component,
    pub description: Component,
    /// 根进度的背景贴图，官方只在根上给。
    pub background: Option<String>,
    pub frame: Frame,
    pub show_toast: bool,
    pub announce_to_chat: bool,
    pub hidden: bool,
}

impl Display {
    /// 官方 `DisplayInfo.serializeToNetwork` 的 flags 位。
    pub const fn flags(&self) -> i32 {
        (self.background.is_some() as i32)
            | ((self.show_toast as i32) << 1)
            | ((self.hidden as i32) << 2)
    }

    /// 写线上格式，顺序照官方：标题、描述、图标、边框、flags、背景。
    pub fn write(&self, out: &mut Vec<u8>) {
        use mc_bamboo_protocol::codec::{write_i32, write_string, write_varint};
        self.title.write(out);
        self.description.write(out);
        // `ItemStackTemplate.STREAM_CODEC`：物品 ID、数量、组件补丁。
        ItemStackTemplate::write(out, &self.icon);
        // `AdvancementType.STREAM_CODEC` 是 VarInt 的枚举序号。
        write_varint(
            out,
            match self.frame {
                Frame::Task => 0,
                Frame::Challenge => 1,
                Frame::Goal => 2,
            },
        );
        write_i32(out, self.flags());
        if let Some(background) = &self.background {
            write_string(out, background);
        }
    }

    /// 图标按官方 `ItemStackTemplate` 的写法（供对拍和奖励图标用）。
    pub fn icon_stack(&self) -> ItemStack {
        let mut stack = ItemStack::new(self.icon.item, self.icon.count);
        (stack.added, stack.removed) = self.icon.components.to_opaque();
        stack
    }
}

/// 一个进度的奖励定义，官方 `AdvancementRewards`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rewards {
    pub experience: i32,
    /// 战利品表的完整标识符。
    pub loot: Vec<String>,
    /// 解锁的配方标识符。
    pub recipes: Vec<String>,
    /// 要执行的函数（数据包函数的完整名字），最后执行。
    pub function: Option<String>,
}

/// 一个判据，官方 `Criterion`。条件原文留给 `mc-bamboo-game` 的触发器层判定。
#[derive(Debug, Clone, PartialEq)]
pub struct Criterion {
    /// `minecraft:trigger_type` 注册表里的完整名字。
    pub trigger: String,
    /// 数据包里的 `conditions` 原文。
    pub conditions: Value,
}

/// 一个进度定义。
#[derive(Debug, Clone, PartialEq)]
pub struct Advancement {
    pub parent: Option<String>,
    pub display: Option<Display>,
    pub rewards: Rewards,
    /// 判据按数据包键序保存。
    pub criteria: Vec<(String, Criterion)>,
    /// 与 / 或：外层必须全部满足，内层任意一个满足即可。每名玩家的进度共用这一份。
    ///
    /// And of ors: every outer group needs any one of its names. Shared with every
    /// player's progress.
    pub requirements: Arc<[Vec<String>]>,
    pub sends_telemetry_event: bool,
}

impl Advancement {
    /// 官方 `Advancement.isRoot`：没有父进度而且带显示。
    pub const fn is_root(&self) -> bool {
        self.parent.is_none() && self.display.is_some()
    }

    /// 全部判据名（requirements 的集合），顺序按数据包。
    pub fn criterion_names(&self) -> Vec<&str> {
        self.criteria
            .iter()
            .map(|(name, _)| name.as_str())
            .collect()
    }

    /// 写 `Advancement.STREAM_CODEC`：可选父、可选显示、requirements、遥测布尔。
    /// 判据和奖励不进网络包，客户端只需要这些。
    pub fn write_network(&self, out: &mut Vec<u8>) {
        use mc_bamboo_protocol::codec::{write_bool, write_string, write_varint};
        write_bool(out, self.parent.is_some());
        if let Some(parent) = &self.parent {
            write_string(out, parent);
        }
        write_bool(out, self.display.is_some());
        if let Some(display) = &self.display {
            display.write(out);
        }
        write_varint(out, self.requirements.len() as i32);
        for group in self.requirements.iter() {
            write_varint(out, group.len() as i32);
            for name in group {
                write_string(out, name);
            }
        }
        write_bool(out, self.sends_telemetry_event);
    }

    /// [`Self::write_network`] 的便捷入口。
    pub fn write_network_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write_network(&mut out);
        out
    }
}

/// 树上的一个节点，官方 `AdvancementNode`。
#[derive(Debug, Clone)]
pub struct Node {
    /// 注册表中的完整进度键。
    /// The full advancement registry key.
    pub id: Arc<str>,
    /// 有完整父链的定义进入显示树；其余定义仍在注册表并可获奖。
    /// Only definitions with a complete parent chain enter the display tree.
    pub mounted: bool,
    pub advancement: Advancement,
    pub parent: Option<usize>,
    /// 子节点的下标，顺序由 [`TreeOrder`] 决定。
    pub children: Vec<usize>,
    /// `TreeNodePosition.run` 算出来的坐标。
    pub x: f32,
    pub y: f32,
}

/// 兄弟节点的顺序。官方用身份哈希，每次启动都可能不同；Bamboo 正式运行按 id 排序。
/// 对拍时可以把当次官方的顺序喂进来验证排版算法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeOrder {
    /// 按完整标识符字典序，正式运行用这个。
    ById,
    /// 由调用方给出每个节点的子节点顺序（下标是节点下标）。
    External,
}

/// 全服共享的只读进度树，对应官方 `ServerAdvancementManager` + `AdvancementTree`。
#[derive(Debug, Clone)]
pub struct AdvancementTree {
    pub triggers: Vec<&'static str>,
    pub nodes: Vec<Node>,
    by_id: BTreeMap<Arc<str>, usize>,
    /// 有显示的根，按 [`TreeOrder`] 排好。
    pub roots: Vec<usize>,
    /// 所有带显示的节点，按 id 排序，发包时按这个顺序取。
    pub displayed: Vec<usize>,
}

/// 数据解析失败的原因。导出数据是官方的，坏数据只报错不 panic。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeError(pub String);

impl std::fmt::Display for TreeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for TreeError {}

fn bad(message: impl Into<String>) -> TreeError {
    TreeError(message.into())
}

fn field<'a>(object: &'a serde_json::Map<String, Value>, name: &str) -> Option<&'a Value> {
    object.get(name).filter(|value| !value.is_null())
}

fn str_field<'a>(
    object: &'a serde_json::Map<String, Value>,
    name: &str,
    what: &str,
) -> Result<&'a str, TreeError> {
    field(object, name)
        .and_then(Value::as_str)
        .ok_or_else(|| bad(format!("{what} 的 {name} 不是字符串")))
}

fn object_field<'a>(
    object: &'a serde_json::Map<String, Value>,
    name: &str,
    what: &str,
) -> Result<Option<&'a serde_json::Map<String, Value>>, TreeError> {
    field(object, name)
        .map(|value| {
            value
                .as_object()
                .ok_or_else(|| bad(format!("{what} 的 {name} 不是对象")))
        })
        .transpose()
}

fn string_list(value: &Value, what: &str) -> Result<Vec<String>, TreeError> {
    let values = match value {
        Value::String(text) => return Ok(vec![text.clone()]),
        Value::Array(values) => values.as_slice(),
        _ => return Err(bad(format!("{what} 不是字符串或字符串数组"))),
    };
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| bad(format!("{what} 里有非字符串")))
        })
        .collect()
}

/// 数据包里的组件值转成官方存档 `Codec` 认的 NBT 标签。
fn component_json_tag(value: &Value, name: &str) -> Result<mc_bamboo_nbt::Tag, TreeError> {
    use mc_bamboo_nbt::Tag;
    match value {
        Value::String(text) => Ok(Tag::String(text.clone())),
        Value::Bool(flag) => Ok(Tag::Byte(i8::from(*flag))),
        Value::Number(number) => number
            .as_i64()
            .map(|value| Tag::Int(value as i32))
            .or_else(|| number.as_f64().map(Tag::Double))
            .ok_or_else(|| bad(format!("组件 {name} 的数字不合法"))),
        Value::Array(values) => Ok(Tag::List(
            values
                .iter()
                .map(|value| component_json_tag(value, name))
                .collect::<Result<Vec<_>, _>>()?,
        )),
        Value::Object(entries) => Ok(Tag::Compound(
            entries
                .iter()
                .map(|(key, value)| Ok((key.clone(), component_json_tag(value, name)?)))
                .collect::<Result<Vec<_>, TreeError>>()?,
        )),
        Value::Null => Ok(Tag::Compound(Vec::new())),
    }
}

impl AdvancementTree {
    /// 从生成器导出的原文建树。`child_order` 给 `External` 顺序时用，长度要和定义数一致。
    pub fn parse(
        json: &str,
        order: TreeOrder,
        child_order: Option<&[Vec<String>]>,
    ) -> Result<Self, TreeError> {
        let table: Value = serde_json::from_str(json).map_err(|error| bad(error.to_string()))?;
        let table = table.as_object().ok_or_else(|| bad("进度导出不是对象"))?;
        let mut triggers = Vec::new();
        for value in field(table, "triggers")
            .and_then(Value::as_array)
            .ok_or_else(|| bad("缺少触发器注册表"))?
        {
            let name = value
                .as_str()
                .ok_or_else(|| bad("触发器注册表里有非字符串"))?;
            triggers.push(
                find_static_name(mc_bamboo_data::ADVANCEMENTS_JSON, name)
                    .ok_or_else(|| bad(format!("触发器 {name} 不在内嵌数据里")))?,
            );
        }
        let definitions = field(table, "advancements")
            .and_then(Value::as_object)
            .ok_or_else(|| bad("缺少进度定义"))?;
        Self::build(
            definitions.iter().map(|(id, v)| (id.as_str(), v)),
            triggers,
            order,
            child_order,
        )
    }

    /// 从一代实际选中的定义建树。
    /// Build a tree from the selected definitions in one generation.
    pub fn from_definitions(definitions: &BTreeMap<String, Value>) -> Result<Self, TreeError> {
        Self::build(
            definitions.iter().map(|(id, v)| (id.as_str(), v)),
            Self::global().triggers.clone(),
            TreeOrder::ById,
            None,
        )
    }

    fn build<'a>(
        definitions: impl Iterator<Item = (&'a str, &'a Value)>,
        triggers: Vec<&'static str>,
        order: TreeOrder,
        child_order: Option<&[Vec<String>]>,
    ) -> Result<Self, TreeError> {
        let mut nodes = Vec::new();
        let mut by_id = BTreeMap::new();
        for (id, value) in definitions {
            let value = value
                .as_object()
                .ok_or_else(|| bad(format!("进度 {id} 不是对象")))?;
            let advancement = parse_advancement(id, value)?;
            let names: BTreeSet<_> = advancement.criteria.iter().map(|(name, _)| name).collect();
            let required: BTreeSet<_> = advancement.requirements.iter().flatten().collect();
            if names.is_empty() || names != required {
                return Err(bad(format!("进度 {id} 的判据与 requirements 不符")));
            }
            for (_, criterion) in &advancement.criteria {
                if !triggers.contains(&criterion.trigger.as_str()) {
                    return Err(bad(format!("进度 {id} 有未知触发器 {}", criterion.trigger)));
                }
            }
            if let Some(display) = &advancement.display
                && display.background.is_some() != advancement.parent.is_none()
            {
                return Err(bad(format!("进度 {id} 的背景不符合父节点要求")));
            }
            let key: Arc<str> = id.into();
            by_id.insert(key.clone(), nodes.len());
            nodes.push(Node {
                id: key,
                advancement,
                mounted: false,
                parent: None,
                children: Vec::new(),
                x: 0.0,
                y: 0.0,
            });
        }
        let mut waiting = vec![Vec::new(); nodes.len()];
        let mut ready = VecDeque::new();
        for (index, node) in nodes.iter().enumerate() {
            if let Some(name) = node.advancement.parent.as_deref() {
                if let Some(&parent) = by_id.get(name) {
                    waiting[parent].push(index);
                }
            } else {
                ready.push_back(index);
            }
        }
        while let Some(index) = ready.pop_front() {
            nodes[index].mounted = true;
            let children = std::mem::take(&mut waiting[index]);
            for &child in &children {
                nodes[child].parent = Some(index);
                ready.push_back(child);
            }
            nodes[index].children = children;
        }
        let mut tree = Self {
            triggers,
            nodes,
            by_id,
            roots: Vec::new(),
            displayed: Vec::new(),
        };
        tree.apply_order(order, child_order)?;
        Ok(tree)
    }

    /// 全进程共用的一份树，正式运行的兄弟顺序按 id 字典序。
    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<AdvancementTree> = OnceLock::new();
        GLOBAL.get_or_init(|| {
            Self::parse(mc_bamboo_data::ADVANCEMENTS_JSON, TreeOrder::ById, None)
                .expect("内嵌的进度定义必须是合法的")
        })
    }

    /// 按 id 找节点。
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.by_id.get(id).map(|&index| &self.nodes[index])
    }

    /// 按 id 找节点下标。
    pub fn index(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    /// 某个节点的根（官方 `AdvancementNode.root`）。
    pub fn root_of(&self, mut index: usize) -> usize {
        while let Some(parent) = self.nodes[index].parent {
            index = parent;
        }
        index
    }

    /// 重新排兄弟顺序并算坐标。对拍把官方当次的兄弟顺序传进来验证算法。
    pub fn apply_order(
        &mut self,
        order: TreeOrder,
        child_order: Option<&[Vec<String>]>,
    ) -> Result<(), TreeError> {
        match (order, child_order) {
            (TreeOrder::ById, _) => {
                let mut rank = vec![0; self.nodes.len()];
                for (order, &index) in self.by_id.values().enumerate() {
                    rank[index] = order;
                }
                for node in &mut self.nodes {
                    node.children.sort_unstable_by_key(|&index| rank[index]);
                }
            }
            (TreeOrder::External, Some(child_order)) => {
                if child_order.len() != self.nodes.len() {
                    return Err(bad("外部兄弟顺序的长度和节点数不一致"));
                }
                for (index, names) in child_order.iter().enumerate() {
                    let mut children = Vec::with_capacity(names.len());
                    for name in names {
                        let child = self
                            .by_id
                            .get(name.as_str())
                            .copied()
                            .ok_or_else(|| bad(format!("外部顺序里有未知进度 {name}")))?;
                        children.push(child);
                    }
                    self.nodes[index].children = children;
                }
            }
            (TreeOrder::External, None) => return Err(bad("外部顺序需要提供 child_order")),
        }
        self.roots = (0..self.nodes.len())
            .filter(|&index| self.nodes[index].advancement.is_root())
            .collect();
        self.roots
            .sort_unstable_by(|&a, &b| self.nodes[a].id.cmp(&self.nodes[b].id));
        self.displayed = (0..self.nodes.len())
            .filter(|&index| {
                self.nodes[index].mounted && self.nodes[index].advancement.display.is_some()
            })
            .collect();
        self.displayed
            .sort_unstable_by(|&a, &b| self.nodes[a].id.cmp(&self.nodes[b].id));
        // 只排有显示的根，和 `AdvancementTree.repositionNodes` 一致。
        for &root in &self.roots {
            let positions = layout::position(self, root);
            for (index, (x, y)) in positions {
                self.nodes[index].x = x;
                self.nodes[index].y = y;
            }
        }
        Ok(())
    }
}

fn find_static_name(static_json: &'static str, name: &str) -> Option<&'static str> {
    if let Some(position) = static_json.find(name) {
        return Some(&static_json[position..position + name.len()]);
    }
    None
}

fn parse_advancement(
    id: &str,
    object: &serde_json::Map<String, Value>,
) -> Result<Advancement, TreeError> {
    let identifier = |name: &str| {
        mc_bamboo_protocol::components::cursor::parse_identifier(name)
            .map_err(|e| bad(format!("进度 {id}: {e}")))
    };
    let parent = field(object, "parent")
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| bad(format!("进度 {id} 的 parent 不是字符串")))
        })
        .transpose()?
        .map(|name| identifier(&name))
        .transpose()?;
    let display = match object_field(object, "display", id)? {
        Some(display) => Some(parse_display(id, display)?),
        None => None,
    };
    let rewards = match object_field(object, "rewards", id)? {
        Some(rewards) => parse_rewards(id, rewards)?,
        None => Rewards::default(),
    };
    let mut criteria = Vec::new();
    if let Some(value) = field(object, "criteria") {
        let map = value
            .as_object()
            .ok_or_else(|| bad(format!("进度 {id} 的 criteria 不是对象")))?;
        for (name, value) in map {
            let criterion = value
                .as_object()
                .ok_or_else(|| bad(format!("进度 {id} 的判据 {name} 不是对象")))?;
            let trigger = identifier(str_field(
                criterion,
                "trigger",
                &format!("进度 {id} 的判据 {name}"),
            )?)?;
            let conditions = field(criterion, "conditions")
                .cloned()
                .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
            if !conditions.is_object() {
                return Err(bad(format!(
                    "进度 {id} 的判据 {name} 的 conditions 不是对象"
                )));
            }
            criteria.push((
                name.clone(),
                Criterion {
                    trigger,
                    conditions,
                },
            ));
        }
    }
    let requirements: Vec<Vec<String>> = match field(object, "requirements") {
        Some(value) => {
            let groups = value
                .as_array()
                .ok_or_else(|| bad(format!("进度 {id} 的 requirements 不是数组")))?;
            groups
                .iter()
                .map(|group| string_list(group, &format!("进度 {id} 的 requirements")))
                .collect::<Result<Vec<_>, _>>()?
        }
        // 官方缺省是 allOf(criteria.keySet())。
        None => criteria
            .iter()
            .map(|(name, _)| vec![name.clone()])
            .collect(),
    };
    let sends_telemetry_event = field(object, "sends_telemetry_event")
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| bad(format!("进度 {id} 的 sends_telemetry_event 不是布尔值")))
        })
        .transpose()?
        .unwrap_or(false);
    Ok(Advancement {
        parent,
        display,
        rewards,
        criteria,
        requirements: requirements.into(),
        sends_telemetry_event,
    })
}

fn parse_display(id: &str, object: &serde_json::Map<String, Value>) -> Result<Display, TreeError> {
    let icon = field(object, "icon").ok_or_else(|| bad(format!("进度 {id} 的显示缺 icon")))?;
    let icon = mc_bamboo_protocol::components::archive::stack::decode_template_tag(
        &mc_bamboo_nbt::json::json_to_tag(icon),
    )
    .map_err(|e| bad(format!("进度 {id} 的图标: {e}")))?;
    let title = component_json_tag(
        field(object, "title").ok_or_else(|| bad(format!("进度 {id} 的显示缺 title")))?,
        "title",
    )?;
    let description = component_json_tag(
        field(object, "description")
            .ok_or_else(|| bad(format!("进度 {id} 的显示缺 description")))?,
        "description",
    )?;
    let background = field(object, "background")
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| bad(format!("进度 {id} 的 background 不是字符串")))
        })
        .transpose()?;
    let frame = match field(object, "frame") {
        Some(value) => {
            let name = value
                .as_str()
                .ok_or_else(|| bad(format!("进度 {id} 的 frame 不是字符串")))?;
            Frame::from_name(name).ok_or_else(|| bad(format!("进度 {id} 有未知边框 {name}")))?
        }
        None => Frame::Task,
    };
    let bool_field = |name: &str, default: bool| -> Result<bool, TreeError> {
        field(object, name)
            .map(|value| {
                value
                    .as_bool()
                    .ok_or_else(|| bad(format!("进度 {id} 的 {name} 不是布尔值")))
            })
            .transpose()
            .map(|value| value.unwrap_or(default))
    };
    Ok(Display {
        icon,
        title: Component::trusted(title),
        description: Component::trusted(description),
        background,
        frame,
        show_toast: bool_field("show_toast", true)?,
        announce_to_chat: bool_field("announce_to_chat", true)?,
        hidden: bool_field("hidden", false)?,
    })
}

fn parse_rewards(id: &str, object: &serde_json::Map<String, Value>) -> Result<Rewards, TreeError> {
    let string_or_list = |name: &str| -> Result<Vec<String>, TreeError> {
        field(object, name)
            .map(|value| string_list(value, &format!("进度 {id} 的奖励 {name}")))
            .transpose()
            .map(Option::unwrap_or_default)
    };
    let experience = field(object, "experience")
        .map(|value| {
            value
                .as_i64()
                .and_then(|value| i32::try_from(value).ok())
                .ok_or_else(|| bad(format!("进度 {id} 的 experience 不是整数")))
        })
        .transpose()?
        .unwrap_or(0);
    let function = field(object, "function")
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| bad(format!("进度 {id} 的 function 不是字符串")))
        })
        .transpose()?;
    Ok(Rewards {
        experience,
        loot: string_or_list("loot")?,
        recipes: string_or_list("recipes")?,
        function,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_definitions_include_unmounted_children_and_keep_full_icons() {
        let mut definitions = BTreeMap::new();
        for (id, parent) in [
            ("pack:root", None),
            ("pack:child", Some("pack:root")),
            ("pack:orphan", Some("pack:missing")),
            ("pack:cycle", Some("pack:cycle")),
        ] {
            let mut definition = serde_json::json!({"criteria":{"ok":{"trigger":"impossible"}}});
            if let Some(parent) = parent {
                definition["parent"] = parent.into();
            }
            definitions.insert(id.to_owned(), definition);
        }
        definitions.get_mut("pack:root").unwrap()["display"] = serde_json::json!({
            "icon":{"id":"diamond","count":2,"components":{"!minecraft:lore":{}}},
            "title":"Root","description":"Desc","background":"pack:background"
        });
        let tree = AdvancementTree::from_definitions(&definitions).unwrap();
        assert_eq!(tree.nodes.len(), 4);
        let root = tree.node("pack:root").unwrap();
        assert_eq!(root.children, [tree.index("pack:child").unwrap()]);
        let icon = root.advancement.display.as_ref().unwrap().icon_stack();
        assert_eq!(icon.count, 2);
        assert_eq!(
            icon.removed,
            [mc_bamboo_data::registries::data_component_type::LORE]
        );
        for key in ["pack:orphan", "pack:cycle"] {
            assert!(!tree.node(key).unwrap().mounted);
        }
        assert_eq!(tree.displayed, [tree.index("pack:root").unwrap()]);
        definitions.get_mut("pack:root").unwrap()["requirements"] =
            serde_json::json!([["missing"]]);
        assert!(AdvancementTree::from_definitions(&definitions).is_err());
    }

    #[test]
    fn deep_display_chain_keeps_all_positions() {
        let mut definitions = BTreeMap::new();
        for depth in 0..4096 {
            let mut definition = serde_json::json!({
                "criteria": { "ok": { "trigger": "impossible" } },
                "display": { "title": "Step", "description": "Step", "icon": { "id": "stone" } }
            });
            if depth == 0 {
                definition["display"]["background"] = "pack:background".into();
            } else {
                definition["parent"] = format!("pack:step_{}", depth - 1).into();
            }
            definitions.insert(format!("pack:step_{depth}"), definition);
        }
        let tree = AdvancementTree::from_definitions(&definitions).unwrap();
        let leaf = tree.node("pack:step_4095").unwrap();
        assert_eq!(tree.displayed.len(), 4096);
        assert_eq!((leaf.x, leaf.y), (4095.0, 0.0));
    }

    #[test]
    fn built_in_tree_matches_the_exported_counts() {
        let tree = AdvancementTree::parse(mc_bamboo_data::ADVANCEMENTS_JSON, TreeOrder::ById, None)
            .unwrap();
        assert_eq!(tree.triggers.len(), 58);
        // 6 个根、126 个显示、1866 个节点、4045 个判据。
        assert_eq!(tree.nodes.len(), 1866);
        assert_eq!(tree.roots.len(), 5);
        assert_eq!(tree.displayed.len(), 126);
        let criteria: usize = tree
            .nodes
            .iter()
            .map(|node| node.advancement.criteria.len())
            .sum();
        assert_eq!(criteria, 4045);
        assert_eq!(
            tree.nodes
                .iter()
                .filter(|node| node.advancement.parent.is_none())
                .count(),
            6
        );
        let mut triggers = std::collections::BTreeSet::new();
        for node in &tree.nodes {
            let names: std::collections::BTreeSet<&str> = node
                .advancement
                .requirements
                .iter()
                .flat_map(|group| group.iter().map(String::as_str))
                .collect();
            assert_eq!(names.len(), node.advancement.criteria.len(), "{}", node.id);
            triggers.extend(
                node.advancement
                    .criteria
                    .iter()
                    .map(|(_, criterion)| criterion.trigger.as_str()),
            );
        }
        assert_eq!(triggers.len(), 54);
        // 每个根都排到了坐标；story/root 的 x 是 0。
        let root = tree.index("minecraft:story/root").unwrap();
        assert_eq!(tree.nodes[root].x, 0.0);
        assert!(tree.nodes[root].y.is_finite());
    }

    #[test]
    fn parent_links_and_requirement_strategy_are_preserved() {
        let tree = AdvancementTree::global();
        let child = tree.node("minecraft:story/mine_stone").unwrap();
        assert_eq!(
            child.advancement.parent.as_deref(),
            Some("minecraft:story/root")
        );
        let parent = tree
            .index(child.advancement.parent.as_deref().unwrap())
            .unwrap();
        assert!(
            tree.nodes[parent]
                .children
                .contains(&tree.index("minecraft:story/mine_stone").unwrap())
        );
        let either = tree.node("minecraft:adventure/root").unwrap();
        assert_eq!(either.advancement.requirements.len(), 1);
        assert_eq!(either.advancement.requirements[0].len(), 2);
        assert_eq!(
            tree.root_of(tree.index("minecraft:story/mine_stone").unwrap()),
            tree.index("minecraft:story/root").unwrap()
        );
    }

    #[test]
    fn layout_depends_on_the_sibling_order() {
        let json = mc_bamboo_data::ADVANCEMENTS_JSON;
        let a = AdvancementTree::parse(json, TreeOrder::ById, None).unwrap();
        let mut b = a.clone();
        // 故意打乱第一棵有显示的根下的兄弟顺序（改坏确认）。
        if let Some(&root) = a.roots.first() {
            let reversed: Vec<Vec<String>> = (0..a.nodes.len())
                .map(|index| {
                    let mut names: Vec<String> = a.nodes[index]
                        .children
                        .iter()
                        .map(|&child| a.nodes[child].id.to_string())
                        .collect();
                    if index == root {
                        names.reverse();
                    }
                    names
                })
                .collect();
            b.apply_order(TreeOrder::External, Some(&reversed)).unwrap();
            let changed = a.displayed.iter().zip(&b.displayed).any(|(&x, &y)| {
                x != y || a.nodes[x].x != b.nodes[y].x || a.nodes[x].y != b.nodes[y].y
            });
            assert!(changed, "打乱兄弟顺序后至少有一个坐标不同");
        }
    }

    #[test]
    fn display_defaults_and_flags_match_vanilla() {
        let tree = AdvancementTree::global();
        let root = tree.node("minecraft:story/root").unwrap();
        let display = root.advancement.display.as_ref().unwrap();
        assert!(!display.show_toast);
        assert!(!display.announce_to_chat);
        assert!(display.background.is_some());
        assert_eq!(display.frame, Frame::Task);
        assert_eq!(display.flags(), 1);
        let hidden = tree.node("minecraft:adventure/arbalistic").unwrap();
        assert_eq!(
            hidden.advancement.display.as_ref().unwrap().frame,
            Frame::Challenge
        );
    }
}
