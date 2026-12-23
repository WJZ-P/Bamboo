//! 全局计分板接口。 / Global scoreboard interface.
use crate::{
    Api, Status, abi,
    context::{bytes, result},
};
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
    /// 设置碰撞规则，`NAME_TAG_*`。1.4 还在接，现在是 `INVALID`。
    /// Set the collision rule, `NAME_TAG_*`. Not wired up yet in 1.4: answers `INVALID`.
    Collision(&'a str, u8),
    /// 设置能否看见隐身的队友。1.4 还在接，现在是 `INVALID`。
    /// Set whether invisible teammates are visible. Not wired up yet in 1.4: answers `INVALID`.
    SeeInvisible(&'a str, bool),
}

impl Api {
    fn scoreboard_read<T: serde::de::DeserializeOwned>(
        self,
        query: u8,
        id: &str,
        argument: &str,
        slot: u8,
    ) -> Result<T, Status> {
        let f = self.0.scoreboard_read.ok_or(Status::TOO_OLD)?;
        let data = bytes(|out| unsafe {
            f(
                query,
                abi::Str::borrowed(id),
                abi::Str::borrowed(argument),
                slot,
                out,
            )
        })?;
        serde_json::from_slice(&data).map_err(|_| Status::INVALID)
    }

    /// 读取目标。 / Read an objective.
    pub fn objective(self, id: &str) -> Result<Objective, Status> {
        self.scoreboard_read(abi::SCORE_READ_OBJECTIVE, id, "", 0)
    }

    /// 读取分数。 / Read a score.
    pub fn score(self, objective: &str, holder: &str) -> Result<i32, Status> {
        self.scoreboard_read(abi::SCORE_READ_SCORE, objective, holder, 0)
    }

    /// 读取显示位置的目标，0 为列表，1 为侧栏，2 为名牌下。 / Read a display slot (0 list, 1 sidebar, 2 below name).
    pub fn score_display(self, slot: u8) -> Result<Option<String>, Status> {
        self.scoreboard_read(abi::SCORE_READ_DISPLAY, "", "", slot)
    }

    /// 读取队伍。 / Read a team.
    pub fn team(self, id: &str) -> Result<Team, Status> {
        self.scoreboard_read(abi::SCORE_READ_TEAM, id, "", 0)
    }

    /// 查询计分对象所在队伍。 / Look up a holder's team.
    pub fn team_of(self, holder: &str) -> Result<Option<String>, Status> {
        self.scoreboard_read(abi::SCORE_READ_MEMBERSHIP, holder, "", 0)
    }

    /// 排队写入，读取仍来自当前快照。 / Queue a change; reads use the current snapshot.
    pub fn edit_scoreboard(self, change: ScoreboardEdit<'_>) -> Result<(), Status> {
        use ScoreboardEdit::*;
        let f = self.0.scoreboard_write.ok_or(Status::TOO_OLD)?;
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
            Collision(id, rule) => (abi::TEAM_COLLISION, id, "", i32::from(rule), ""),
            SeeInvisible(id, sees) => (abi::TEAM_SEE_INVISIBLE, id, "", i32::from(sees), ""),
        };
        result(unsafe {
            f(
                op,
                abi::Str::borrowed(id),
                abi::Str::borrowed(arg),
                number,
                abi::Str::borrowed(component),
            )
        })
    }
}
