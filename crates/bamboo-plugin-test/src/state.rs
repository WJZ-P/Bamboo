//! 从世界里读出来的东西。 / Things read out of the world.

use crate::{Player, Text, wire::plain};
use mc_bamboo_game::plugin_test::EntityRow;
use mc_bamboo_nbt::json::tag_to_json;
use mc_bamboo_plugin::abi::Handle;
use serde_json::Value;
use uuid::Uuid;

/// 一格物品，连同组件。 / A stack with its components.
#[derive(Clone, Debug, PartialEq)]
pub struct Stack {
    /// 注册名，如 `minecraft:diamond_sword`。 / Registry name, such as `minecraft:diamond_sword`.
    pub name: &'static str,
    /// 数量。 / Count.
    pub count: i32,
    /// 改过的组件，键是组件名，写法和 `/give` 的方括号里一样；没有时是 `null`。
    /// Changed components by name, as in the brackets of `/give`; `null` when there are none.
    pub components: Value,
}

impl Stack {
    /// 一个组件，`minecraft:` 可以省。 / One component; `minecraft:` may be left out.
    pub fn component(&self, name: &str) -> Option<&Value> {
        self.components.get(namespaced(name))
    }

    /// 插件给它起的名字。 / The name a plugin gave it.
    pub fn title(&self) -> Option<String> {
        let title = self
            .component("custom_name")
            .or_else(|| self.component("item_name"));
        title.map(plain)
    }

    /// 说明文字，一行一条。 / Its lore, one entry per line.
    pub fn lore(&self) -> Vec<String> {
        let lore = self.component("lore").and_then(Value::as_array);
        lore.into_iter().flatten().map(plain).collect()
    }

    pub(crate) fn is_called(&self, what: &str) -> bool {
        self.name == namespaced(what) || self.title().is_some_and(|title| title.contains(what))
    }

    pub(crate) fn read(
        harness: &mc_bamboo_game::plugin_test::PluginHarness,
        item: &mc_bamboo_protocol::item::ItemStack,
    ) -> Option<Self> {
        if item.is_empty() {
            return None;
        }
        let tag = harness.item_data(item)?;
        let stack = Self::from_save(&tag_to_json(&tag));
        tag.release();
        stack
    }

    /// 从存档形式读。 / Read from the save form.
    fn from_save(value: &Value) -> Option<Self> {
        let name = value["id"].as_str()?;
        let known = mc_bamboo_data::items::ITEMS
            .iter()
            .find(|item| item.name == name)?;
        Some(Self {
            name: known.name,
            count: value["count"].as_i64().unwrap_or(1) as i32,
            components: value["components"].clone(),
        })
    }
}

pub(crate) fn namespaced(name: &str) -> String {
    if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    }
}

/// 一个维度。 / A dimension.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Dimension {
    /// 主世界。 / The overworld.
    #[default]
    Overworld,
    /// 下界。 / The nether.
    Nether,
    /// 末地。 / The end.
    End,
}

impl Dimension {
    pub(crate) fn id(self) -> mc_bamboo_core::DimId {
        match self {
            Self::Overworld => mc_bamboo_core::DimId::Overworld,
            Self::Nether => mc_bamboo_core::DimId::Nether,
            Self::End => mc_bamboo_core::DimId::End,
        }
    }

    pub(crate) fn of(id: mc_bamboo_core::DimId) -> Self {
        match id {
            mc_bamboo_core::DimId::Overworld => Self::Overworld,
            mc_bamboo_core::DimId::Nether => Self::Nether,
            mc_bamboo_core::DimId::End => Self::End,
        }
    }

    /// 插件接口里的维度编号。 / The dimension number in plugin calls.
    pub fn handle(self) -> Handle {
        self.id().index() as Handle
    }
}

/// 点、打、骑的对象：玩家或实体，编号不用自己换算。
/// Who to click, hit or ride: a player or an entity, without converting ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// 玩家。 / A player.
    Player(Player),
    /// 实体的网络编号。 / An entity's network id.
    Entity(i32),
}

impl From<Player> for Target {
    fn from(player: Player) -> Self {
        Self::Player(player)
    }
}

impl From<&Entity> for Target {
    fn from(entity: &Entity) -> Self {
        Self::Entity(entity.id)
    }
}

/// 一个实体在读它那一刻的样子。 / An entity as it was when read.
#[derive(Clone, Debug, PartialEq)]
pub struct Entity {
    /// 网络编号，包里用的。 / Network id, as used in packets.
    pub id: i32,
    /// 插件接口里的句柄。 / The handle plugins see.
    pub handle: Handle,
    /// 持久身份。 / Persistent identity.
    pub uuid: Uuid,
    /// 类型，如 `minecraft:zombie`。 / Type, such as `minecraft:zombie`.
    pub kind: &'static str,
    /// 所在维度。 / Its dimension.
    pub dimension: Dimension,
    /// 位置。 / Position.
    pub position: [f64; 3],
    /// 血量，没有血量的实体为空。 / Health, `None` for entities without any.
    pub health: Option<f32>,
    /// 自定义名字。 / Custom name.
    pub name: Option<String>,
    /// `/tag` 加的标签。 / Tags as added by `/tag`.
    pub tags: Vec<String>,
    /// 坐骑的网络编号。 / Network id of what it rides.
    pub vehicle: Option<i32>,
    /// 坐在它上面的网络编号，玩家也算。 / Network ids of its passengers, players included.
    pub passengers: Vec<i32>,
    /// 存档形式的全部数据，和 `/data get entity` 看到的一样。
    /// All data in save form, as `/data get entity` shows it.
    pub data: Value,
}

impl Entity {
    /// 装备：`mainhand`、`offhand`、`head`、`chest`、`legs`、`feet`、`body`、`saddle`。
    /// Equipment: `mainhand`, `offhand`, `head`, `chest`, `legs`, `feet`, `body` or `saddle`.
    pub fn equipment(&self, slot: &str) -> Option<Stack> {
        Stack::from_save(&self.data["equipment"][slot])
    }

    /// 掉落物里的东西。 / What a dropped item holds.
    pub fn item(&self) -> Option<Stack> {
        Stack::from_save(&self.data["Item"])
    }

    pub(crate) fn from_row(row: EntityRow) -> Self {
        let data = tag_to_json(&row.nbt);
        row.nbt.release();
        let tags = data["Tags"].as_array();
        Self {
            id: row.network_id,
            handle: row.handle,
            uuid: row.uuid,
            kind: row.kind,
            dimension: Dimension::of(row.dim),
            position: [row.position.x, row.position.y, row.position.z],
            health: data["Health"]
                .as_f64()
                .filter(|_| row.kind != "minecraft:item")
                .map(|v| v as f32),
            name: data.get("CustomName").map(plain),
            tags: tags
                .into_iter()
                .flatten()
                .filter_map(|tag| tag.as_str().map(str::to_owned))
                .collect(),
            vehicle: row.vehicle,
            passengers: row.passengers,
            data,
        }
    }
}

/// 身上的一种药水效果。 / One active effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Effect {
    /// 名字，如 `minecraft:speed`。 / Name, such as `minecraft:speed`.
    pub name: String,
    /// 等级，从 0 算。 / Amplifier, counted from 0.
    pub amplifier: i32,
    /// 还剩多少刻，-1 是无限。 / Ticks left, -1 for infinite.
    pub ticks: i32,
}

/// 一名玩家在读他那一刻的样子。 / A player as they were when read.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerState {
    /// 所在维度。 / Dimension.
    pub dimension: Dimension,
    /// 位置。 / Position.
    pub position: [f64; 3],
    /// 水平角。 / Yaw.
    pub yaw: f32,
    /// 俯仰角。 / Pitch.
    pub pitch: f32,
    /// 游戏模式。 / Game mode.
    pub game_mode: GameMode,
    /// 血量。 / Health.
    pub health: f32,
    /// 死了还没重生。 / Dead and not respawned.
    pub dead: bool,
    /// 饥饿值。 / Food level.
    pub food: i32,
    /// 经验等级。 / Experience level.
    pub level: i32,
    /// 这一级的进度，0 到 1。 / Progress within the level, from 0 to 1.
    pub progress: f32,
    /// 选中的快捷栏格。 / Selected hotbar slot.
    pub held_slot: i32,
    /// 命令权限等级，0 不是 OP。 / Command permission level; 0 is no operator.
    pub permission_level: u8,
    /// 药水效果，按名字排。 / Effects, sorted by name.
    pub effects: Vec<Effect>,
    /// 存档形式的全部数据，和 `/data get entity` 看到的一样。
    /// All data in save form, as `/data get entity` shows it.
    pub data: Value,
}

/// 游戏模式。 / Game mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GameMode {
    /// 生存。 / Survival.
    #[default]
    Survival,
    /// 创造。 / Creative.
    Creative,
    /// 冒险。 / Adventure.
    Adventure,
    /// 旁观。 / Spectator.
    Spectator,
}

impl GameMode {
    pub(crate) fn wire(self) -> mc_bamboo_protocol::packet::play::GameMode {
        use mc_bamboo_protocol::packet::play::GameMode as Wire;
        match self {
            Self::Survival => Wire::Survival,
            Self::Creative => Wire::Creative,
            Self::Adventure => Wire::Adventure,
            Self::Spectator => Wire::Spectator,
        }
    }
}

impl PlayerState {
    pub(crate) fn from_save(data: Value, dimension: Dimension, dead: bool, level: u8) -> Self {
        let number = |key: &str| data[key].as_f64().unwrap_or_default();
        let whole = |key: &str| data[key].as_i64().unwrap_or_default() as i32;
        let axis = |i: usize| data["Pos"][i].as_f64().unwrap_or_default();
        let angle = |i: usize| data["Rotation"][i].as_f64().unwrap_or_default() as f32;
        let mut effects: Vec<_> = data["active_effects"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|effect| Effect {
                name: effect["id"].as_str().unwrap_or_default().to_owned(),
                amplifier: effect["amplifier"].as_i64().unwrap_or_default() as i32,
                ticks: effect["duration"].as_i64().unwrap_or_default() as i32,
            })
            .collect();
        effects.sort_by(|a, b| a.name.cmp(&b.name));
        Self {
            dimension,
            position: [axis(0), axis(1), axis(2)],
            yaw: angle(0),
            pitch: angle(1),
            game_mode: match whole("playerGameType") {
                1 => GameMode::Creative,
                2 => GameMode::Adventure,
                3 => GameMode::Spectator,
                _ => GameMode::Survival,
            },
            health: number("Health") as f32,
            dead,
            food: whole("foodLevel"),
            level: whole("XpLevel"),
            progress: number("XpP") as f32,
            held_slot: whole("SelectedItemSlot"),
            permission_level: level,
            effects,
            data,
        }
    }

    /// 身上有没有这种药水效果，`minecraft:` 可以省。
    /// The given active effect; `minecraft:` may be left out.
    pub fn effect(&self, name: &str) -> Option<&Effect> {
        let name = namespaced(name);
        self.effects.iter().find(|effect| effect.name == name)
    }
}

/// 服务器列表里的一项。 / A server list entry.
#[derive(Clone, Debug, PartialEq)]
pub struct Listing {
    /// 介绍。 / Description.
    pub motd: Text,
    /// 显示的在线人数。 / Shown player count.
    pub online: i32,
    /// 显示的上限。 / Shown limit.
    pub max: i32,
    /// 鼠标停在人数上看到的名字。 / Names shown when hovering over the count.
    pub sample: Vec<String>,
    /// 版本名。 / Version name.
    pub version: String,
}
