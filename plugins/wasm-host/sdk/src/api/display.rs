//! Typed scoreboard and boss bar adapters over the component imports.
use crate::{Status, abi, bindings};

use serde::Deserialize;
use serde_json::Value;

/// 计分目标的快照。 / An objective snapshot.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Objective {
    /// 注册的准则。 / Registered criterion.
    pub criterion: String,
    /// 标题文本组件。 / Title component.
    pub title: Value,
    /// 准则只允许由服务端更新。 / The criterion is maintained by the server.
    pub read_only: bool,
    /// 按心形显示。 / Render as hearts.
    pub hearts: bool,
}

/// 队伍的快照。 / A team snapshot.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Team {
    /// 显示名组件。 / Display name component.
    pub title: Value,
    /// 计分对象名称。 / Score holder names.
    pub members: Vec<String>,
    /// 前缀组件。 / Prefix component.
    pub prefix: Value,
    /// 后缀组件。 / Suffix component.
    pub suffix: Value,
    /// 是否允许友伤。 / Whether friendly fire is allowed.
    pub friendly_fire: bool,
    /// 名牌规则，0 为始终，1 为从不，2 隐藏给其它队伍，3 隐藏给本队伍。 / Name tag visibility.
    pub visibility: u8,
    /// 颜色编号，默认颜色为空。 / Color ID, or none for the default.
    pub color: Option<u8>,
}

/// 排队应用到主控的一条变更。文本组件传 JSON。 / One queued change. Components use JSON.
pub enum ScoreboardEdit<'a> {
    /// 创建目标，依次为名称、准则、标题。 / Create an objective (name, criterion, title).
    AddObjective(&'a str, &'a str, Option<&'a str>),
    /// 移除目标。 / Remove an objective.
    RemoveObjective(&'a str),
    /// 设置目标标题。 / Set an objective title.
    ObjectiveTitle(&'a str, &'a str),
    /// 写入目标中该对象的分数。 / Set a holder's score for an objective.
    SetScore(&'a str, &'a str, i32),
    /// 清除目标中该对象的分数。 / Reset a holder's score for an objective.
    ResetScore(&'a str, &'a str),
    /// 设置或清除显示位置。 / Set or clear a display slot.
    Display(u8, Option<&'a str>),
    /// 创建队伍。 / Create a team.
    AddTeam(&'a str, Option<&'a str>),
    /// 移除队伍。 / Remove a team.
    RemoveTeam(&'a str),
    /// 将对象加入队伍。 / Join a holder to a team.
    Join(&'a str, &'a str),
    /// 将对象移出当前队伍。 / Remove a holder from their current team.
    Leave(&'a str),
    /// 设置队伍显示名。 / Set a team title.
    TeamTitle(&'a str, &'a str),
    /// 设置队伍前缀。 / Set a team prefix.
    Prefix(&'a str, &'a str),
    /// 设置队伍后缀。 / Set a team suffix.
    Suffix(&'a str, &'a str),
    /// 设置队伍颜色。 / Set a team color.
    Color(&'a str, Option<u8>),
    /// 设置友伤。 / Set friendly fire.
    FriendlyFire(&'a str, bool),
    /// 设置名牌可见性。 / Set name tag visibility.
    Visibility(&'a str, u8),
}

fn read_board<T: serde::de::DeserializeOwned>(
    query: u8,
    id: &str,
    arg: &str,
    slot: u8,
) -> Result<T, Status> {
    let json = bindings::scoreboard_read(query, id, arg, slot).map_err(Status)?;
    serde_json::from_str(&json).map_err(|_| Status::INVALID)
}

/// 读取目标。 / Read an objective.
pub fn objective(id: &str) -> Result<Objective, Status> {
    read_board(abi::SCORE_READ_OBJECTIVE, id, "", 0)
}

/// 读取分数。 / Read a score.
pub fn score(objective: &str, holder: &str) -> Result<i32, Status> {
    read_board(abi::SCORE_READ_SCORE, objective, holder, 0)
}

/// 读取显示位置的目标，0 为列表，1 为侧栏，2 为名牌下。 / Read a display slot (0 list, 1 sidebar, 2 below name).
pub fn score_display(slot: u8) -> Result<Option<String>, Status> {
    read_board(abi::SCORE_READ_DISPLAY, "", "", slot)
}

/// 读取队伍。 / Read a team.
pub fn team(id: &str) -> Result<Team, Status> {
    read_board(abi::SCORE_READ_TEAM, id, "", 0)
}

/// 查询计分对象所在队伍。 / Look up a holder's team.
pub fn team_of(holder: &str) -> Result<Option<String>, Status> {
    read_board(abi::SCORE_READ_MEMBERSHIP, holder, "", 0)
}

/// 排队写入，读取仍来自当前快照。 / Queue a change; reads use the current snapshot.
pub fn edit_scoreboard(change: ScoreboardEdit<'_>) -> Result<(), Status> {
    use ScoreboardEdit::*;

    let (op, id, arg, number, component) = match change {
        AddObjective(id, criterion, title) => (
            abi::SCORE_OBJECTIVE_ADD,
            id,
            criterion,
            0,
            title.unwrap_or(""),
        ),
        RemoveObjective(id) => (abi::SCORE_OBJECTIVE_REMOVE, id, "", 0, ""),
        ObjectiveTitle(id, title) => (abi::SCORE_OBJECTIVE_TITLE, id, "", 0, title),
        SetScore(id, holder, value) => (abi::SCORE_SET, id, holder, value, ""),
        ResetScore(id, holder) => (abi::SCORE_RESET, id, holder, 0, ""),
        Display(slot, id) => (
            abi::SCORE_DISPLAY,
            id.unwrap_or(""),
            "",
            i32::from(slot),
            "",
        ),
        AddTeam(id, title) => (abi::TEAM_ADD, id, "", 0, title.unwrap_or("")),
        RemoveTeam(id) => (abi::TEAM_REMOVE, id, "", 0, ""),
        Join(id, holder) => (abi::TEAM_JOIN, id, holder, 0, ""),
        Leave(holder) => (abi::TEAM_LEAVE, holder, "", 0, ""),
        TeamTitle(id, title) => (abi::TEAM_TITLE, id, "", 0, title),
        Prefix(id, prefix) => (abi::TEAM_PREFIX, id, "", 0, prefix),
        Suffix(id, suffix) => (abi::TEAM_SUFFIX, id, "", 0, suffix),
        Color(id, color) => (abi::TEAM_COLOR, id, "", color.map_or(-1, i32::from), ""),
        FriendlyFire(id, enabled) => (abi::TEAM_FRIENDLY_FIRE, id, "", i32::from(enabled), ""),
        Visibility(id, visibility) => (abi::TEAM_VISIBILITY, id, "", i32::from(visibility), ""),
    };
    bindings::scoreboard_write(op, id, arg, number, component).map_err(Status)
}

/// 插件自有 Boss 栏的快照。 / Snapshot of one plugin-owned boss bar.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BossBar {
    /// JSON 标题组件。 / JSON title component.
    pub title: serde_json::Value,
    /// 0 到 1 的进度。 / Progress from zero to one.
    pub progress: f32,
    /// 颜色编号。 / Color ID.
    pub color: u8,
    /// 样式编号。 / Overlay ID.
    pub style: u8,
    /// 已选玩家的 UUID 高低位，含暂时离线的玩家。 / Selected players' UUID pairs, including offline players.
    pub players: Vec<(u64, u64)>,
}

/// 自有 Boss 栏的一条改动。 / One change to an owned boss bar.
pub enum BossBarEdit<'a> {
    /// 创建，标题为 JSON 组件。 / Create with a JSON title component.
    Create(&'a str),
    /// 删除。 / Remove.
    Remove,
    /// 修改 JSON 标题。 / Set a JSON title.
    Title(&'a str),
    /// 进度，0 到 1。 / Progress, from zero to one.
    Progress(f32),
    /// 颜色，按粉、蓝、红、绿、黄、紫、白排列。 / Color in pink, blue, red, green, yellow, purple, white order.
    Color(u8),
    /// 样式，按连续、6、10、12、20 格排列。 / Overlay in continuous, 6, 10, 12, 20 notch order.
    Style(u8),
    /// 向在线玩家显示或隐藏。选择随 UUID 保留到重连。 / Show or hide for an online player, retaining their UUID for reconnects.
    Viewer(abi::Handle, bool),
}

/// Read a boss bar owned by this component.
pub fn boss_bar(id: &str) -> Result<BossBar, Status> {
    let json = bindings::boss_bar_read(id).map_err(Status)?;
    serde_json::from_str(&json).map_err(|_| Status::INVALID)
}
/// Queue a change to one of this component's boss bars.
pub fn edit_boss_bar(id: &str, edit: BossBarEdit<'_>) -> Result<(), Status> {
    let (operation, value, player, title) = match edit {
        BossBarEdit::Create(title) => (abi::BOSS_CREATE, 0, 0, title),
        BossBarEdit::Remove => (abi::BOSS_REMOVE, 0, 0, ""),
        BossBarEdit::Title(title) => (abi::BOSS_TITLE, 0, 0, title),
        BossBarEdit::Progress(value) => (abi::BOSS_PROGRESS, value.to_bits(), 0, ""),
        BossBarEdit::Color(value) => (abi::BOSS_COLOR, u32::from(value), 0, ""),
        BossBarEdit::Style(value) => (abi::BOSS_STYLE, u32::from(value), 0, ""),
        BossBarEdit::Viewer(player, true) => (abi::BOSS_ADD_VIEWER, 0, player, ""),
        BossBarEdit::Viewer(player, false) => (abi::BOSS_REMOVE_VIEWER, 0, player, ""),
    };
    bindings::boss_bar_write(operation, id, value, player, title).map_err(Status)
}
