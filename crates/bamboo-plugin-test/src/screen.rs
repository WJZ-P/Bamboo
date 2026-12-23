//! 一名假玩家屏幕上现在有什么：菜单、对话框、Boss 栏、任务栏、名单、看得见的实体。
//! 由收到的包推出来，和真客户端一样，不去问服务端。
//!
//! What a fake player's screen shows now: menu, dialog, boss bars, sidebar, player list and
//! visible entities. Derived from received packets like a real client, never from server state.

use crate::{Text, received::Received, state::Stack, wire::Wire};
use mc_bamboo_data::packets::play::clientbound as id;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use uuid::Uuid;

/// 一条 Boss 栏。 / One boss bar.
#[derive(Clone, Debug, PartialEq)]
pub struct BossBar {
    /// 编号，同一条栏一直不变。 / Identity, stable while the bar exists.
    pub id: Uuid,
    /// 标题。 / Title.
    pub title: Text,
    /// 0 到 1。 / From 0 to 1.
    pub progress: f32,
    /// 颜色名，如 `red`。 / Colour name, such as `red`.
    pub color: &'static str,
    /// 分成几格，0 是不分。 / Number of notches, 0 for none.
    pub notches: u8,
}

/// 一行分数。 / One score.
#[derive(Clone, Debug, PartialEq)]
pub struct Score {
    /// 数值。 / Value.
    pub value: i32,
    /// 代替名字显示的文字。 / Text shown instead of the owner's name.
    pub text: Option<Text>,
}

/// 屏幕右侧的任务栏。 / The sidebar at the right edge.
#[derive(Clone, Debug, PartialEq)]
pub struct Sidebar {
    /// 标题。 / Title.
    pub title: Text,
    /// 从上到下的文字和分数，最多十五行。 / Text and score from top to bottom, up to fifteen lines.
    pub lines: Vec<(String, i32)>,
}

impl Sidebar {
    /// 只要文字。 / The text alone.
    pub fn text(&self) -> Vec<&str> {
        self.lines.iter().map(|(line, _)| line.as_str()).collect()
    }
}

/// 开着的菜单。 / An open menu.
#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    /// 种类，如 `minecraft:generic_9x3`。 / Kind, such as `minecraft:generic_9x3`.
    pub kind: &'static str,
    /// 标题。 / Title.
    pub title: Text,
    /// 每一格，菜单自己的在前，后面 36 格是玩家的背包和快捷栏。
    /// Every slot: the menu's own first, then the player's 36 inventory and hotbar slots.
    pub slots: Vec<Option<Stack>>,
    /// 光标上拿着的。 / Held on the cursor.
    pub cursor: Option<Stack>,
    pub(crate) window: i32,
    pub(crate) version: i32,
}

impl Menu {
    /// 菜单自己的格子，不含玩家的背包。 / The menu's own slots, without the player's inventory.
    pub fn own_slots(&self) -> &[Option<Stack>] {
        &self.slots[..self.slots.len().saturating_sub(36)]
    }

    /// 找菜单里第一件叫这个名字的东西：注册名（可以省 `minecraft:`）或显示名里的一段。
    /// The first menu slot holding this: a registry name (`minecraft:` optional) or part of a
    /// display name.
    pub fn find(&self, what: &str) -> Option<usize> {
        self.own_slots()
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|stack| stack.is_called(what)))
    }
}

#[derive(Default)]
struct Team {
    prefix: String,
    suffix: String,
    color: Option<i32>,
    members: HashSet<String>,
}

#[derive(Default)]
struct Objective {
    title: Option<Text>,
    scores: HashMap<String, Score>,
}

#[derive(Default)]
pub(crate) struct Screen {
    pub(crate) menu: Option<Menu>,
    pub(crate) dialog: Option<Value>,
    pub(crate) bars: Vec<BossBar>,
    pub(crate) visible: HashSet<i32>,
    pub(crate) kicked: Option<Text>,
    /// 自己的背包（窗口 0）的版本号。 / State id of the player's own inventory, window 0.
    pub(crate) inventory_version: i32,
    listed: BTreeMap<Uuid, (String, bool)>,
    objectives: HashMap<String, Objective>,
    displays: HashMap<i32, String>,
    teams: HashMap<String, Team>,
    dimension: String,
}

impl Screen {
    /// 收下一个包。 / Take in one packet.
    pub(crate) fn apply(&mut self, packet: i32, body: &[u8], typed: Option<&Received>) {
        match typed {
            Some(Received::BossBar { id, bar }) => {
                let slot = self.bars.iter().position(|old| old.id == *id);
                match (slot, bar) {
                    (Some(slot), Some(bar)) => self.bars[slot] = bar.clone(),
                    (Some(slot), None) => _ = self.bars.remove(slot),
                    (None, Some(bar)) => self.bars.push(bar.clone()),
                    (None, None) => {}
                }
            }
            Some(Received::Objective { name, title }) => {
                if title.is_none() {
                    self.objectives.remove(name);
                    self.displays.retain(|_, shown| shown != name);
                } else {
                    self.objectives.entry(name.clone()).or_default().title = title.clone();
                }
            }
            Some(Received::Score {
                objective,
                owner,
                score,
            }) => match score {
                Some(score) => {
                    let scores = &mut self.objectives.entry(objective.clone()).or_default().scores;
                    scores.insert(owner.clone(), score.clone());
                }
                None => {
                    for (name, entry) in &mut self.objectives {
                        if objective.is_empty() || name == objective {
                            entry.scores.remove(owner);
                        }
                    }
                }
            },
            Some(Received::DisplaySlot { slot, objective }) => {
                self.displays.insert(*slot, objective.clone());
            }
            Some(Received::EntityShown { entity, .. }) => _ = self.visible.insert(*entity),
            Some(Received::EntitiesHidden(ids)) => ids.iter().for_each(|id| {
                self.visible.remove(id);
            }),
            Some(Received::MenuOpened { kind, title }) => {
                self.menu = Wire(body).varint().map(|window| Menu {
                    kind,
                    title: title.clone(),
                    slots: Vec::new(),
                    cursor: None,
                    window,
                    version: 0,
                });
            }
            Some(Received::MenuClosed) => self.menu = None,
            Some(Received::Dialog(dialog)) => self.dialog = Some(dialog.clone()),
            Some(Received::DialogCleared) => self.dialog = None,
            Some(Received::Kicked(reason)) => self.kicked = Some(reason.clone()),
            Some(_) => {}
            None => _ = self.apply_raw(packet, Wire(body)),
        }
    }

    fn apply_raw(&mut self, packet: i32, mut wire: Wire<'_>) -> Option<()> {
        match packet {
            id::CONTAINER_SET_CONTENT => {
                let (window, version) = (wire.varint()?, wire.varint()?);
                let slots = wire.list(Wire::stack)?;
                let cursor = wire.stack()?;
                if window == 0 {
                    self.inventory_version = version;
                } else if let Some(menu) = self.menu.as_mut().filter(|m| m.window == window) {
                    (menu.version, menu.slots, menu.cursor) = (version, slots, cursor);
                }
            }
            id::CONTAINER_SET_SLOT => {
                let (window, version) = (wire.varint()?, wire.varint()?);
                let slot = usize::try_from(wire.get(|r| r.i16())?).ok()?;
                let stack = wire.stack()?;
                if window == 0 {
                    self.inventory_version = version;
                } else if let Some(menu) = self.menu.as_mut().filter(|m| m.window == window) {
                    menu.version = version;
                    *menu.slots.get_mut(slot)? = stack;
                }
            }
            id::SET_CURSOR_ITEM => {
                let stack = wire.stack()?;
                self.menu.as_mut()?.cursor = stack;
            }
            id::PLAYER_INFO_UPDATE => self.player_info(wire)?,
            id::PLAYER_INFO_REMOVE => {
                for id in wire.list(Wire::uuid)? {
                    self.listed.remove(&id);
                }
            }
            id::SET_PLAYER_TEAM => self.team(wire)?,
            id::LOGIN => {
                wire.get(|r| r.i32())?;
                wire.bool()?;
                wire.list(Wire::string)?;
                wire.get(|r| Ok((r.varint()?, r.varint()?, r.varint()?)))?;
                wire.get(|r| Ok((r.bool()?, r.bool()?, r.bool()?)))?;
                wire.varint()?;
                self.dimension = wire.string()?;
            }
            id::RESPAWN => {
                wire.varint()?;
                let dimension = wire.string()?;
                self.menu = None;
                self.dialog = None;
                // 换了维度，客户端把原来那边的实体全扔掉。
                // In another dimension the client forgets every entity of the old one.
                if dimension != self.dimension {
                    self.visible.clear();
                    self.dimension = dimension;
                }
            }
            _ => {}
        }
        Some(())
    }

    fn player_info(&mut self, mut wire: Wire<'_>) -> Option<()> {
        const ADD: u8 = 1;
        const CHAT: u8 = 2;
        const MODE: u8 = 4;
        const LISTED: u8 = 8;
        const LATENCY: u8 = 16;
        const DISPLAY: u8 = 32;
        const ORDER: u8 = 64;
        const HAT: u8 = 128;
        let actions = wire.byte()?;
        for _ in 0..wire.varint()? {
            let id = wire.uuid()?;
            if actions & ADD != 0 {
                let name = wire.string()?;
                wire.list(|w| {
                    w.string()?;
                    w.string()?;
                    w.optional(Wire::string).map(drop)
                })?;
                self.listed.insert(id, (name, false));
            }
            if actions & CHAT != 0 {
                wire.optional(|w| {
                    w.uuid()?;
                    w.get(|r| r.i64())?;
                    w.get(|r| r.byte_array(4096).map(drop))?;
                    w.get(|r| r.byte_array(4096).map(drop))
                })?;
            }
            if actions & MODE != 0 {
                wire.varint()?;
            }
            if actions & LISTED != 0 {
                let listed = wire.bool()?;
                if let Some(entry) = self.listed.get_mut(&id) {
                    entry.1 = listed;
                }
            }
            if actions & LATENCY != 0 {
                wire.varint()?;
            }
            if actions & DISPLAY != 0 {
                wire.optional(Wire::json)?;
            }
            if actions & ORDER != 0 {
                wire.varint()?;
            }
            if actions & HAT != 0 {
                wire.bool()?;
            }
        }
        Some(())
    }

    fn team(&mut self, mut wire: Wire<'_>) -> Option<()> {
        let name = wire.string()?;
        let action = wire.byte()?;
        if action == 1 {
            self.teams.remove(&name);
            return Some(());
        }
        let team = self.teams.entry(name.clone()).or_default();
        if action == 0 || action == 2 {
            wire.json()?;
            team.prefix = wire.text()?.plain();
            team.suffix = wire.text()?.plain();
            wire.varint()?;
            wire.varint()?;
            team.color = wire.optional(Wire::varint)?;
            wire.byte()?;
        }
        if action != 2 {
            let players = wire.list(Wire::string)?;
            if action == 4 {
                let team = self.teams.get_mut(&name)?;
                players.iter().for_each(|player| {
                    team.members.remove(player);
                });
                return Some(());
            }
            // 一个人只能在一支队里。 / Nobody is in two teams.
            for team in self.teams.values_mut() {
                team.members.retain(|member| !players.contains(member));
            }
            self.teams.get_mut(&name)?.members.extend(players);
        }
        Some(())
    }

    fn team_of(&self, member: &str) -> Option<&Team> {
        self.teams
            .values()
            .find(|team| team.members.contains(member))
    }

    /// 名单上的名字，按字母排。 / Names in the player list, sorted.
    pub(crate) fn listed(&self) -> Vec<String> {
        let mut names: Vec<_> = self
            .listed
            .values()
            .filter(|(_, listed)| *listed)
            .map(|(name, _)| name.clone())
            .collect();
        names.sort_unstable();
        names
    }

    /// `me` 看到的任务栏：先看自己队伍颜色的那个显示位，再看公用的。
    /// The sidebar `me` sees: the display slot of their team's colour first, then the shared one.
    pub(crate) fn sidebar(&self, me: &str) -> Option<Sidebar> {
        const SHARED: i32 = 1;
        const FIRST_TEAM: i32 = 3;
        const MOST_LINES: usize = 15;
        let color = self.team_of(me).and_then(|team| team.color);
        let objective = color
            .and_then(|color| self.displays.get(&(FIRST_TEAM + color)))
            .into_iter()
            .chain(self.displays.get(&SHARED))
            .find_map(|name| self.objectives.get(name))?;
        let mut rows: Vec<_> = objective
            .scores
            .iter()
            .filter(|(owner, _)| !owner.starts_with('#'))
            .collect();
        rows.sort_by(|(a, x), (b, y)| {
            let names = || a.to_lowercase().cmp(&b.to_lowercase());
            y.value.cmp(&x.value).then_with(names)
        });
        let line = |owner: &str, score: &Score| {
            let name = score
                .text
                .as_ref()
                .map_or_else(|| owner.to_owned(), Text::plain);
            match self.team_of(owner) {
                Some(team) => format!("{}{name}{}", team.prefix, team.suffix),
                None => name,
            }
        };
        Some(Sidebar {
            title: objective.title.clone()?,
            lines: rows
                .into_iter()
                .take(MOST_LINES)
                .map(|(owner, score)| (line(owner, score), score.value))
                .collect(),
        })
    }
}
