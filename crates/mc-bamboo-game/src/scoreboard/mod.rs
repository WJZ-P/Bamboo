//! 服务器计分板和队伍。全世界共用一份，放在 [`Global`](crate::global::Global) 上。
//!
//! 存进 `data/minecraft/scoreboard.dat`（[`save`]）。目标只有被显示出来才跟踪，包的顺序按
//! `ServerScoreboard`。
//!
//! The server scoreboard and teams. One copy is shared by the whole server and lives on
//! [`Global`](crate::global::Global).
//!
//! Saved to `data/minecraft/scoreboard.dat` ([`save`]). An objective is tracked only while it
//! is displayed, and packet order follows `ServerScoreboard`.

#[cfg(test)]
mod award_tests;
pub(crate) mod boss;
mod death_message;
mod format;
mod holders;
mod name_tags;
pub(crate) mod plugin_api;
#[cfg(feature = "oracle-samples")]
pub(crate) mod replay;
mod save;
mod scores;
#[cfg(test)]
mod team_rule_tests;

#[cfg(feature = "oracle-samples")]
pub(crate) use save::sample as save_sample;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use mc_bamboo_protocol::{
    packet::play::{
        NumberFormat, ResetScore, SetDisplayObjective, SetObjective, SetPlayerTeam, SetScore,
        TeamAction, TeamParameters,
    },
    text::Component,
};

use crate::{
    command::CommandWorld,
    global_port::{GlobalEffect, GlobalPort},
    item_use_stats::{ScoreChange, ScoreKey},
    links::encode_frames,
    region::Region,
};

#[allow(unused_imports)]
pub(crate) use boss::{BossBars, BossColor, BossStyle};
pub(crate) use death_message::{broadcast_death_message, sees as hears_death};
#[allow(unused_imports)]
pub(crate) use format::{
    boss_name, format_green_names, format_list, format_list_with, format_player_names,
    objective_name, team_name,
};
pub(crate) use holders::{
    entity_holder, feedback_name, holder_display, holder_names, typed_holder,
};

/// 一条玩家死亡消息发给谁（官方 `Team.Visibility` 在 `ServerPlayer.die` 里的四个分支）。
///
/// Who receives one player death message (the four `Team.Visibility` branches of
/// official `ServerPlayer.die`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeathAudience {
    /// `PlayerList.broadcastSystemMessage`。
    Everyone,
    /// `hideForOtherTeams`，`PlayerList.broadcastSystemToTeam`：这一队里除死者以外的人。
    ///
    /// `hideForOtherTeams`, `PlayerList.broadcastSystemToTeam`: the team's members other
    /// than the victim.
    Team(String),
    /// `hideForOwnTeam`，`PlayerList.broadcastSystemToAllExceptTeam`：不在这一队的人。
    ///
    /// `hideForOwnTeam`, `PlayerList.broadcastSystemToAllExceptTeam`: everyone outside
    /// the team.
    OtherTeams(String),
    /// `never`。
    Nobody,
}

/// 一次改分数时的记分板名字。`display` 只有在线玩家才有。
///
/// The scoreboard name for one score change. `display` is set only for an online player.
pub(crate) struct Holder {
    pub name: String,
    pub display: Option<Component>,
}

/// 运算写不进去，或者除数是 0，或者结果放不进 `int`。
///
/// A score write was rejected, the divisor was 0, or the result does not fit in an `int`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScoreFailure {
    ReadOnly,
    DivideByZero,
    Overflow,
}

#[derive(Debug, Clone, PartialEq)]
struct Objective {
    name: String,
    criteria: String,
    read_only: bool,
    display: Component,
    /// 0 是整数，1 是心。
    ///
    /// 0 is integer and 1 is hearts.
    render: i32,
    auto_update: bool,
    format: Option<NumberFormat>,
}

impl Objective {
    fn formatted(&self) -> Component {
        objective_name(&self.name, &self.display)
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Score {
    value: i32,
    locked: bool,
    display: Option<Component>,
    format: Option<NumberFormat>,
}

impl Score {
    fn new() -> Self {
        Self {
            value: 0,
            locked: true,
            display: None,
            format: None,
        }
    }
}

/// [`Scoreboard::open_score`] 取到的分数。 / What [`Scoreboard::open_score`] found.
#[derive(Clone, Copy)]
struct Opened {
    value: i32,
    /// 这次才造出来的：写回原值也要发包（官方 `requiresSync`）。
    ///
    /// Created just now, so it is sent even when the write keeps its value (official
    /// `requiresSync`).
    fresh: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Team {
    name: String,
    display: Component,
    prefix: Component,
    suffix: Component,
    friendly_fire: bool,
    see_invisibles: bool,
    visibility: i32,
    death_messages: i32,
    collision: i32,
    color: Option<u8>,
    members: Vec<String>,
}

impl Team {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            display: Component::text(name),
            prefix: Component::text(""),
            suffix: Component::text(""),
            friendly_fire: true,
            see_invisibles: true,
            visibility: 0,
            death_messages: 0,
            collision: 0,
            color: None,
            members: Vec::new(),
        }
    }

    fn formatted(&self) -> Component {
        team_name(&self.name, &self.display, self.color)
    }

    fn options(&self) -> u8 {
        u8::from(self.friendly_fire) | (u8::from(self.see_invisibles) << 1)
    }

    fn parameters(&self) -> TeamParameters<'_> {
        TeamParameters {
            display: &self.display,
            prefix: &self.prefix,
            suffix: &self.suffix,
            visibility: self.visibility,
            collision: self.collision,
            color: self.color.map(i32::from),
            options: self.options(),
        }
    }
}

/// 官方 `ServerPlayer.doTick` 的六个只读准则，顺序是 health、food、air、armor、
/// xp、level，全都跟着玩家的真实状态走：生命加伤害吸收、饥饿值、氧气、
/// `getArmorValue()`（盔甲属性向下取整）、总经验和等级。官方写进去的是
/// `Mth.ceil((float) value)`。
///
/// The six read-only criteria from official `ServerPlayer.doTick`: health, food,
/// air, armor, xp, level. All follow the player's live state: health plus absorption,
/// the food level, the air supply, `getArmorValue()` (the floored armor attribute),
/// total experience and the level. Official writes `Mth.ceil((float) value)`.
/// 六个准则的名字，顺序和 `ServerPlayer.doTick` 一致。
///
/// The six criteria names in `ServerPlayer.doTick` order.
pub(crate) const CRITERIA_NAMES: [&str; 6] = ["health", "food", "air", "armor", "xp", "level"];

pub(crate) fn criteria_values(player: &crate::player::Player) -> [(&'static str, i32); 6] {
    // 官方 `Mth.ceil((float) value)`：大整数先转成 f32 会丢精度，不能直接用 int。
    // Official `Mth.ceil((float) value)`: converting a large int to f32 first
    // loses precision, so the int cannot be used directly.
    let ceil = |value: i32| (value as f32).ceil() as i32;
    [
        (
            CRITERIA_NAMES[0],
            health_and_absorption(player).ceil() as i32,
        ),
        (CRITERIA_NAMES[1], ceil(player.health.food.food_level)),
        (CRITERIA_NAMES[2], ceil(player.environment.air_supply)),
        (CRITERIA_NAMES[3], ceil(armor_value(player))),
        (CRITERIA_NAMES[4], ceil(player.experience.total)),
        (CRITERIA_NAMES[5], ceil(player.experience.level)),
    ]
}

/// 官方 `getHealth() + getAbsorptionAmount()`，两个 float 相加。
///
/// Official `getHealth() + getAbsorptionAmount()`, a float sum.
fn health_and_absorption(player: &crate::player::Player) -> f32 {
    player.health.health + player.health.absorption
}

/// 官方 `LivingEntity.getArmorValue`：`Mth.floor(getAttributeValue(ARMOR))`。
///
/// Official `LivingEntity.getArmorValue`: `Mth.floor(getAttributeValue(ARMOR))`.
fn armor_value(player: &crate::player::Player) -> i32 {
    mc_bamboo_core::mth::floor(
        player
            .attributes
            .value(mc_bamboo_data::registries::attribute::ARMOR),
    )
}

/// 官方拿来和 `lastRecorded*` 比的值。生命那一项比的是 float 本身（这里存它的位），
/// 不是取整以后的分数，所以 19.5 掉到 19.2 也会再写一次 20。
///
/// The values official compares with `lastRecorded*`. Health compares the float itself
/// (its bits are stored here), not the rounded score, so a drop from 19.5 to 19.2 writes
/// 20 once more.
fn criteria_keys(player: &crate::player::Player) -> [i32; 6] {
    let mut keys = criteria_values(player).map(|(_, value)| value);
    keys[0] = health_and_absorption(player).to_bits() as i32;
    keys
}

/// 官方 `ServerPlayer` 六个 `lastRecorded*` 字段的构造函数初值（`Float.MIN_VALUE` 和
/// `Integer.MIN_VALUE`），所以进服后的第一刻每个准则都会写一次。
///
/// The constructor defaults of the six official `ServerPlayer.lastRecorded*`
/// fields (`Float.MIN_VALUE` / `Integer.MIN_VALUE`), so every criterion is written
/// once on the first tick after join.
pub(crate) const UNRECORDED_CRITERIA: [i32; 6] = [
    // `Float.MIN_VALUE` 的位。
    // The bits of `Float.MIN_VALUE`.
    1,
    i32::MIN,
    i32::MIN,
    i32::MIN,
    i32::MIN,
    i32::MIN,
];

/// 官方 `ServerScoreboard`。存档见 [`save`]。
///
/// Official `ServerScoreboard`. See [`save`] for persistence.
#[derive(Debug, Default, Clone)]
pub(crate) struct Scoreboard {
    objectives: Arc<Vec<Objective>>,
    /// 玩家名到各目标的分数。没有分数的玩家不留在这里。
    ///
    /// Player name to scores. A player with no scores is not kept here.
    scores: scores::Scores,
    tracked: Arc<BTreeSet<String>>,
    display: Arc<[Option<String>; 19]>,
    teams: Arc<Vec<Team>>,
    membership: Arc<BTreeMap<String, String>>,
    /// 插件加的名牌，见 [`name_tags`]。 / Name tags added by plugins, see [`name_tags`].
    tags: Option<Arc<name_tags::NameTags>>,
    /// 在线的人，手写的名字按它认人。放在这里是因为用到它的命令在岛的快照上重做时只带计分板。
    ///
    /// Who is online, to resolve typed names. It lives here because the commands using it are
    /// replayed on an island's snapshot with nothing but the scoreboard.
    online: Arc<Vec<holders::Online>>,
}

impl Scoreboard {
    pub(crate) fn tracks_removals(&self) -> bool {
        !self.objectives.is_empty() || !self.membership.is_empty()
    }

    pub(crate) fn has_team_criterion(&self, prefix: &str) -> bool {
        !self.membership.is_empty()
            && self
                .objectives
                .iter()
                .any(|o| o.criteria.starts_with(prefix))
    }

    pub(crate) fn killed_by_team(&self, killer: &str) -> Option<String> {
        if !self.has_team_criterion("killedByTeam.") {
            return None;
        }
        let color = mc_bamboo_command::TeamColorId(self.team_color_of(killer)?);
        let criterion = format!("killedByTeam.{}", color.name());
        self.objectives
            .iter()
            .any(|o| o.criteria == criterion)
            .then_some(criterion)
    }

    pub(crate) fn has_holder(&self, name: &str) -> bool {
        self.scores.get(name).is_some() || self.membership.contains_key(name)
    }

    pub(crate) fn objective_exists(&self, name: &str) -> bool {
        self.objective(name).is_some()
    }

    pub(crate) fn is_read_only(&self, name: &str) -> bool {
        self.objective(name)
            .is_some_and(|objective| objective.read_only)
    }

    /// 有没有启用「显示自动更新」的目标。分数写入时用它决定要不要带显示名。
    ///
    /// Whether any objective has display auto-update enabled. Score writes use it
    /// to decide whether a display component should be attached.
    pub(crate) fn auto_updates(&self, _player: &str) -> bool {
        self.objectives
            .iter()
            .any(|objective| objective.auto_update)
    }

    pub(crate) fn is_trigger(&self, name: &str) -> bool {
        self.objective(name)
            .is_some_and(|objective| objective.criteria == "trigger")
    }

    /// 官方 `ScoreContents.getScore`：取分数，按分数自己的格式、目标的格式、
    /// 或默认 `StyledFormat.NO_STYLE` 把整数渲染成组件。
    ///
    /// `ScoreContents.getScore`: fetch a score and render it with the score's own
    /// format, the objective's format, or `StyledFormat.NO_STYLE`.
    pub(crate) fn formatted_score(&self, player: &str, objective: &str) -> Option<Component> {
        let value = self.score_value(player, objective)?;
        let format = self
            .scores
            .get(player)
            .and_then(|scores| scores.get(objective))
            .and_then(|score| score.format.as_ref())
            .or_else(|| {
                self.objective(objective)
                    .and_then(|objective| objective.format.as_ref())
            });
        Some(match format {
            None => Component::text(value.to_string()),
            Some(NumberFormat::Blank) => Component::text(""),
            Some(NumberFormat::Fixed(component)) => component.clone(),
            Some(NumberFormat::Styled(style)) => styled_score(value, style),
        })
    }

    pub(crate) fn objective_count(&self) -> usize {
        self.objectives.len()
    }

    pub(crate) fn objective_entries(&self) -> Vec<Component> {
        self.objectives.iter().map(Objective::formatted).collect()
    }

    pub(crate) fn formatted_objective(&self, name: &str) -> Option<Component> {
        self.objective(name).map(Objective::formatted)
    }

    pub(crate) fn raw_objective_display(&self, name: &str) -> Option<&Component> {
        self.objective(name).map(|objective| &objective.display)
    }

    pub(crate) fn display_at(&self, slot: u8) -> Option<&str> {
        self.display
            .get(slot as usize)
            .and_then(|slot| slot.as_deref())
    }

    /// 全部显示位置，一改就换一份。 / Every display slot; a change replaces the shared copy.
    pub(crate) fn displays(&self) -> &Arc<[Option<String>; 19]> {
        &self.display
    }

    pub(crate) fn score_value(&self, player: &str, objective: &str) -> Option<i32> {
        self.scores
            .get(player)
            .and_then(|scores| scores.get(objective))
            .map(|score| score.value)
    }

    pub(crate) fn tracked_players(&self) -> Vec<String> {
        self.scores
            .iter()
            .map(|(name, _)| name.to_owned())
            .collect()
    }

    pub(crate) fn player_score_lines(&self, player: &str) -> Vec<(Component, i32)> {
        let Some(scores) = self.scores.get(player) else {
            return Vec::new();
        };
        scores
            .iter()
            .filter_map(|(objective, score)| {
                self.formatted_objective(objective)
                    .map(|name| (name, score.value))
            })
            .collect()
    }

    /// 选择器的 `scores`。没有这个目标，或者这个玩家还没有分数，都不算匹配。
    ///
    /// A selector `scores` check. A missing objective or a missing score does not match.
    pub(crate) fn score_in(
        &self,
        player: &str,
        objective: &str,
        contains: impl Fn(i32) -> bool,
    ) -> bool {
        self.score_value(player, objective).is_some_and(contains)
            && self.objective_exists(objective)
    }

    pub(crate) fn team_exists(&self, name: &str) -> bool {
        self.team(name).is_some()
    }

    pub(crate) fn team_of(&self, player: &str) -> Option<&str> {
        self.membership.get(player).map(String::as_str)
    }

    /// `getTeam()`：计分板名字（玩家是名字，别的实体是 UUID 字符串）所在队伍在队伍表里的
    /// 下标。生物 AI 只拿它比较是不是同队。
    ///
    /// The index of the team a score holder belongs to; mob AI only compares it.
    pub(crate) fn team_index_of(&self, holder: &str) -> Option<u32> {
        let name = self.membership.get(holder)?;
        self.teams
            .iter()
            .position(|team| &team.name == name)
            .and_then(|index| u32::try_from(index).ok())
    }

    /// 实体按 UUID 的计分板名字（`Entity.getScoreboardName` = `getStringUUID()`）所在的队伍。
    pub(crate) fn entity_team_index(&self, uuid: &[u8; 16]) -> Option<u32> {
        if self.membership.is_empty() {
            return None;
        }
        self.team_index_of(&uuid::Uuid::from_bytes(*uuid).to_string())
    }

    pub(crate) fn team_count(&self) -> usize {
        self.teams.len()
    }

    pub(crate) fn team_entries(&self) -> Vec<Component> {
        self.teams.iter().map(Team::formatted).collect()
    }

    pub(crate) fn formatted_team(&self, name: &str) -> Option<Component> {
        self.team(name).map(Team::formatted)
    }

    pub(crate) fn team_display(&self, name: &str) -> Option<&Component> {
        self.team(name).map(|team| &team.display)
    }

    pub(crate) fn team_color(&self, name: &str) -> Option<Option<u8>> {
        self.team(name).map(|team| team.color)
    }

    pub(crate) fn team_flag(&self, name: &str, friendly_fire: bool) -> Option<bool> {
        self.team(name).map(|team| {
            if friendly_fire {
                team.friendly_fire
            } else {
                team.see_invisibles
            }
        })
    }

    pub(crate) fn team_visibility(&self, name: &str, death: bool) -> Option<i32> {
        self.team(name).map(|team| {
            if death {
                team.death_messages
            } else {
                team.visibility
            }
        })
    }

    pub(crate) fn team_collision(&self, name: &str) -> Option<i32> {
        self.team(name).map(|team| team.collision)
    }

    pub(crate) fn team_collision_by_index(&self, index: u32) -> i32 {
        let index = index as usize;
        match self.teams.get(index) {
            Some(team) => team.collision,
            None => self.composed_collision(index - self.teams.len()),
        }
    }

    /// 有没有队伍的碰撞规则不是「始终」。
    ///
    /// Whether any team has a collision rule other than "always".
    pub(crate) fn collisions_restricted(&self) -> bool {
        self.teams.iter().any(|team| team.collision != 0) || self.tags_restrict_collisions()
    }

    /// 官方 `Entity.doTeamsAllowDamage`，队伍用下标：攻击方没有队伍，或者两边不同队，
    /// 或者这一队允许友军伤害。
    ///
    /// Official `Entity.doTeamsAllowDamage` with teams by index: the attacker has no
    /// team, the two are in different teams, or the team allows friendly fire.
    pub(crate) fn teams_allow_damage(&self, attacker: Option<u32>, target: Option<u32>) -> bool {
        let Some(team) = attacker else {
            return true;
        };
        Some(team) != target
            || self
                .teams
                .get(team as usize)
                .is_none_or(|team| team.friendly_fire)
    }

    /// [`teams_allow_damage`](Self::teams_allow_damage)，两边用计分板名字。
    ///
    /// [`teams_allow_damage`](Self::teams_allow_damage) with both sides by scoreboard name.
    pub(crate) fn holders_allow_damage(&self, attacker: &str, target: &str) -> bool {
        self.membership.is_empty()
            || self.teams_allow_damage(self.team_index_of(attacker), self.team_index_of(target))
    }

    /// 官方 `EntitySelector.pushableBy(pusher).test(pushed)` 里和队伍有关的部分，
    /// 两边用计分板名字。队伍和规则的查法与生物推挤（`living.rs` 的 `PushTeams`）一样，
    /// 规则表是同一个 `collision_allows`。
    ///
    /// The team half of official
    /// `EntitySelector.pushableBy(pusher).test(pushed)` with both sides by scoreboard
    /// name. Teams and rules are looked up like mob pushing does (`PushTeams` in
    /// `living.rs`) and the rule table is the same `collision_allows`.
    pub(crate) fn holders_can_push(&self, pusher: &str, pushed: &str) -> bool {
        // 没有队伍限制碰撞时谁都推得动，不用按名字找队伍；挤在一起的人每刻每对都要问。
        // Without a team restricting collisions everyone can be pushed and no name is looked up;
        // a packed crowd asks for every pair on every tick.
        if !self.collisions_restricted() {
            return true;
        }
        let own = self.push_team_of(pusher);
        let their = self.push_team_of(pushed);
        let rule = |team: Option<u32>| team.map_or(0, |index| self.team_collision_by_index(index));
        mc_bamboo_blocks::entity::mob::living::collision_allows(
            rule(own),
            rule(their),
            own.is_some() && own == their,
        )
    }

    /// 官方 `ServerPlayer.die` 里谁能在聊天栏看到死亡消息：死者没有队伍，或者队伍的
    /// `deathMessageVisibility` 是 `always` 时是所有人。
    ///
    /// Who sees the death message in chat per official `ServerPlayer.die`: everyone when
    /// the victim has no team or the team's `deathMessageVisibility` is `always`.
    pub(crate) fn death_audience(&self, victim: &str) -> DeathAudience {
        let Some(team) = self.team_of(victim).and_then(|name| self.team(name)) else {
            return DeathAudience::Everyone;
        };
        match team.death_messages {
            0 => DeathAudience::Everyone,
            2 => DeathAudience::Team(team.name.clone()),
            3 => DeathAudience::OtherTeams(team.name.clone()),
            _ => DeathAudience::Nobody,
        }
    }

    pub(crate) fn team_members(&self, name: &str) -> Option<&[String]> {
        self.team(name).map(|team| team.members.as_slice())
    }

    /// 没有队伍时就是纯文本，和现在的聊天、加入消息字节一致。
    ///
    /// Without a team this is plain text, so current chat and join packets stay the same.
    pub(crate) fn format_player_name(&self, name: &str) -> Component {
        self.format_holder_name(name, Component::text(name))
    }

    pub(crate) fn format_holder_name(&self, name: &str, plain: Component) -> Component {
        let Some(team_name) = self.team_of(name) else {
            return plain;
        };
        let Some(team) = self.team(team_name) else {
            return plain;
        };
        format::format_name(team.color, &team.prefix, &team.suffix, &plain)
    }

    pub(crate) fn add_objective(
        &mut self,
        name: &str,
        criteria: &str,
        read_only: bool,
        hearts: bool,
        display: Component,
    ) -> bool {
        if self.objective_exists(name) {
            return false;
        }
        Arc::make_mut(&mut self.objectives).push(Objective {
            name: name.to_owned(),
            criteria: criteria.to_owned(),
            read_only,
            display,
            render: i32::from(hearts),
            auto_update: false,
            format: None,
        });
        true
    }

    pub(crate) fn remove_objective(
        &mut self,
        name: &str,
        region: &mut Region,
    ) -> Option<Component> {
        let formatted = self.formatted_objective(name)?;
        for slot in 0..self.display.len() {
            if self.display[slot].as_deref() == Some(name) {
                self.set_display(slot as u8, None, region);
            }
        }
        self.scores.remove_objective(name);
        Arc::make_mut(&mut self.objectives).retain(|objective| objective.name != name);
        if self.tracked.contains(name) {
            self.stop_tracking(name, region);
        }
        Some(formatted)
    }

    pub(crate) fn set_objective_display(
        &mut self,
        name: &str,
        display: Component,
        region: &mut Region,
    ) -> bool {
        let Some(objective) = Arc::make_mut(&mut self.objectives)
            .iter_mut()
            .find(|objective| objective.name == name)
        else {
            return false;
        };
        if objective.display == display {
            return false;
        }
        objective.display = display;
        let changed = objective.clone();
        if self.tracked.contains(name) {
            send_objective(region, &changed, 2);
        }
        true
    }

    pub(crate) fn set_render(&mut self, name: &str, hearts: bool, region: &mut Region) -> bool {
        let render = i32::from(hearts);
        let Some(objective) = Arc::make_mut(&mut self.objectives)
            .iter_mut()
            .find(|objective| objective.name == name)
        else {
            return false;
        };
        if objective.render == render {
            return false;
        }
        objective.render = render;
        let changed = objective.clone();
        if self.tracked.contains(name) {
            send_objective(region, &changed, 2);
        }
        true
    }

    pub(crate) fn set_auto_update(
        &mut self,
        name: &str,
        enabled: bool,
        region: &mut Region,
    ) -> bool {
        let Some(objective) = Arc::make_mut(&mut self.objectives)
            .iter_mut()
            .find(|objective| objective.name == name)
        else {
            return false;
        };
        if objective.auto_update == enabled {
            return false;
        }
        objective.auto_update = enabled;
        let changed = objective.clone();
        if self.tracked.contains(name) {
            send_objective(region, &changed, 2);
        }
        true
    }

    pub(crate) fn set_objective_format(
        &mut self,
        name: &str,
        format: Option<NumberFormat>,
        region: &mut Region,
    ) {
        let Some(objective) = Arc::make_mut(&mut self.objectives)
            .iter_mut()
            .find(|objective| objective.name == name)
        else {
            return;
        };
        objective.format = format;
        let changed = objective.clone();
        if self.tracked.contains(name) {
            send_objective(region, &changed, 2);
        }
    }

    pub(crate) fn set_display(&mut self, slot: u8, next: Option<&str>, region: &mut Region) {
        let Some(current) = Arc::make_mut(&mut self.display).get_mut(slot as usize) else {
            return;
        };
        let old = current.clone();
        *current = next.map(str::to_owned);
        if old.as_deref() != next
            && let Some(old_name) = old
        {
            if self.slot_count(&old_name) > 0 {
                send_slot(region, slot, next.unwrap_or(""));
            } else {
                self.stop_tracking(&old_name, region);
            }
        }
        if let Some(next) = next {
            if self.tracked.contains(next) {
                send_slot(region, slot, next);
            } else {
                self.start_tracking(next, region);
            }
        }
    }

    /// 字面名字没有显示名。调用方已核实目标可写，静默命令仍要同步计分板。
    ///
    /// Literal names have no display name. The caller checked writability.
    /// Silent commands still notify scoreboard viewers.
    pub(crate) fn write_named_score(
        &mut self,
        name: &str,
        objective: &str,
        delta: i32,
        add: bool,
        region: &mut Region,
    ) -> i32 {
        let row = self.scores.get_or_insert(name);
        let (score, fresh) = match row.get_mut(objective) {
            Some(score) => (score, false),
            None => (
                row.entry(objective.to_owned()).or_insert_with(Score::new),
                true,
            ),
        };
        let value = if add {
            score.value.wrapping_add(delta)
        } else {
            delta
        };
        if fresh || score.value != value {
            score.value = value;
            self.send_score_now(name, objective, region);
        }
        value
    }

    pub(crate) fn set_score(
        &mut self,
        holder: &Holder,
        objective: &str,
        value: i32,
        region: &mut Region,
    ) {
        let _ = self.write_score(holder, objective, value, false, region);
    }

    pub(crate) fn add_score(
        &mut self,
        holder: &Holder,
        objective: &str,
        amount: i32,
        region: &mut Region,
    ) -> i32 {
        let opened = self.open_score(&holder.name, objective);
        let value = opened.value.wrapping_add(amount);
        let _ = self.write_opened(holder, objective, opened, value, false, region);
        value
    }

    pub(crate) fn write_forced(
        &mut self,
        holder: &Holder,
        objective: &str,
        value: i32,
        region: &mut Region,
    ) {
        let _ = self.write_score(holder, objective, value, true, region);
    }

    pub(crate) fn unlock(&mut self, holder: &Holder, objective: &str, region: &mut Region) -> bool {
        let fresh = self.open_score(&holder.name, objective).fresh;
        let Some(score) = self.score_mut(&holder.name, objective) else {
            return false;
        };
        if !score.locked {
            return false;
        }
        score.locked = false;
        if fresh {
            self.send_score_now(&holder.name, objective, region);
        }
        true
    }

    /// 官方 `TriggerCommand.getScore` 的前提：这名玩家在这个目标上有分数，并且已经被
    /// `/scoreboard players enable` 解锁。
    ///
    /// The precondition of official `TriggerCommand.getScore`: the player has a score on
    /// the objective and `/scoreboard players enable` has unlocked it.
    pub(crate) fn is_primed(&self, player: &str, objective: &str) -> bool {
        self.scores
            .get(player)
            .and_then(|scores| scores.get(objective))
            .is_some_and(|score| !score.locked)
    }

    /// 官方 `ScoreAccess.lock`。分数已经存在，`requiresSync` 为假，所以不发包。
    ///
    /// Official `ScoreAccess.lock`. The score already exists, so `requiresSync` is
    /// false and no packet is sent.
    pub(crate) fn lock(&mut self, player: &str, objective: &str) {
        if let Some(score) = self.score_mut(player, objective) {
            score.locked = true;
        }
    }

    /// 官方 `TriggerCommand.suggestObjectives`：这名玩家已解锁的 `trigger` 目标，
    /// 按目标创建顺序。
    ///
    /// Official `TriggerCommand.suggestObjectives`: the `trigger` objectives this
    /// player has unlocked, in creation order.
    pub(crate) fn primed_triggers(&self, player: &str) -> Vec<&str> {
        self.objectives
            .iter()
            .filter(|objective| objective.criteria == "trigger")
            .filter(|objective| self.is_primed(player, &objective.name))
            .map(|objective| objective.name.as_str())
            .collect()
    }

    /// 官方 `ScoreboardCommand.suggestTriggers`：`holders` 里至少一个还没有分数或者还锁着的
    /// `trigger` 目标，按目标创建顺序。
    ///
    /// Official `ScoreboardCommand.suggestTriggers`: the `trigger` objectives that at least one
    /// of `holders` has no score in or still has locked, in creation order.
    pub(crate) fn locked_triggers(&self, holders: &[String]) -> Vec<String> {
        self.objectives
            .iter()
            .filter(|objective| objective.criteria == "trigger")
            .filter(|objective| {
                holders
                    .iter()
                    .any(|holder| !self.is_primed(holder, &objective.name))
            })
            .map(|objective| objective.name.clone())
            .collect()
    }

    pub(crate) fn set_score_display(
        &mut self,
        holder: &Holder,
        objective: &str,
        display: Option<Component>,
        region: &mut Region,
    ) {
        let fresh = self.open_score(&holder.name, objective).fresh;
        let Some(score) = self.score_mut(&holder.name, objective) else {
            return;
        };
        if !fresh && score.display == display {
            return;
        }
        score.display = display;
        self.send_score_now(&holder.name, objective, region);
    }

    pub(crate) fn set_score_format(
        &mut self,
        holder: &Holder,
        objective: &str,
        format: Option<NumberFormat>,
        region: &mut Region,
    ) {
        self.open_score(&holder.name, objective);
        if let Some(score) = self.score_mut(&holder.name, objective) {
            score.format = format;
        }
        self.send_score_now(&holder.name, objective, region);
    }

    pub(crate) fn reset_score(&mut self, player: &str, objective: &str, region: &mut Region) {
        let Some(scores) = self.scores.get_mut(player) else {
            return;
        };
        let removed = scores.remove(objective).is_some();
        if scores.is_empty() {
            self.scores.remove(player);
            if !self.tracked.is_empty() {
                send_reset(region, player, None);
            }
        } else if removed && self.tracked.contains(objective) {
            send_reset(region, player, Some(objective));
        }
    }

    pub(crate) fn reset_player(&mut self, player: &str, region: &mut Region) {
        if self.scores.remove(player) && !self.tracked.is_empty() {
            send_reset(region, player, None);
        }
    }

    pub(crate) fn operate(
        &mut self,
        target: &Holder,
        target_objective: &str,
        operation: mc_bamboo_command::ScoreOperation,
        source: &Holder,
        source_objective: &str,
        region: &mut Region,
    ) -> Result<i32, ScoreFailure> {
        if operation == mc_bamboo_command::ScoreOperation::Swap {
            self.swap(target, target_objective, source, source_objective, region)?;
            return Ok(self
                .score_value(&target.name, target_objective)
                .unwrap_or(0));
        }
        let left = self.open_score(&target.name, target_objective);
        let right = self.open_score(&source.name, source_objective);
        let value = apply_operation(operation, left.value, right.value)?;
        self.write_opened(target, target_objective, left, value, false, region)?;
        Ok(value)
    }

    /// `><` 两边各有自己的 `requiresSync`。新造出来的来源即使写回原值也要发包。
    ///
    /// Each side of `><` has its own `requiresSync`. A source score created for the swap
    /// sends a packet even when the stored value does not change.
    pub(crate) fn swap(
        &mut self,
        target: &Holder,
        target_objective: &str,
        source: &Holder,
        source_objective: &str,
        region: &mut Region,
    ) -> Result<(), ScoreFailure> {
        let left = self.open_score(&target.name, target_objective);
        let right = self.open_score(&source.name, source_objective);
        self.write_opened(target, target_objective, left, right.value, false, region)?;
        self.write_opened(source, source_objective, right, left.value, false, region)?;
        Ok(())
    }

    pub(crate) fn create_team(
        &mut self,
        name: &str,
        display: Component,
        region: &mut Region,
    ) -> bool {
        if self.team_exists(name) {
            return false;
        }
        let team = Team::new(name);
        send_team_add(region, &team);
        Arc::make_mut(&mut self.teams).push(team);
        self.set_team_display(name, display, region);
        true
    }

    /// 对拍用：只把 `member` 加进 `t{team}` 队伍，不发包（`create_team` + `join`
    /// 的纯数据部分）。名字就是计分板的 holder（玩家名或实体 UUID 字符串）。
    ///
    /// Oracle-only: add `member` to team `t{team}` without sending packets (the
    /// data half of `create_team` + `join`).
    #[cfg(any(test, feature = "oracle-samples"))]
    pub(crate) fn insert_team(&mut self, member: &str, team: i32) {
        let name = format!("t{team}");
        if !self.team_exists(&name) {
            Arc::make_mut(&mut self.teams).push(Team::new(&name));
        }
        if !self.membership.contains_key(member) {
            if let Some(team) = Arc::make_mut(&mut self.teams)
                .iter_mut()
                .find(|team| team.name == name)
            {
                team.members.push(member.to_owned());
            }
            Arc::make_mut(&mut self.membership).insert(member.to_owned(), name);
        }
    }

    pub(crate) fn delete_team(&mut self, name: &str, region: &mut Region) -> Option<Component> {
        let formatted = self.formatted_team(name)?;
        let members = self
            .team(name)
            .map(|team| team.members.clone())
            .unwrap_or_default();
        for member in &members {
            Arc::make_mut(&mut self.membership).remove(member);
        }
        Arc::make_mut(&mut self.teams).retain(|team| team.name != name);
        self.touch_name_tags();
        region.links.broadcast(&encode_frames(&SetPlayerTeam {
            name,
            action: TeamAction::Remove,
        }));
        self.remake_team_waypoints(region, &members);
        Some(formatted)
    }

    pub(crate) fn empty_team(&mut self, name: &str, region: &mut Region) -> Option<Vec<String>> {
        let members = self.team(name)?.members.clone();
        for member in &members {
            self.leave(member, region);
        }
        Some(members)
    }

    pub(crate) fn join(&mut self, player: &str, team_name: &str, region: &mut Region) -> bool {
        if !self.team_exists(team_name) {
            return false;
        }
        if self.membership.contains_key(player) {
            self.leave(player, region);
        }
        let Some(team) = Arc::make_mut(&mut self.teams)
            .iter_mut()
            .find(|team| team.name == team_name)
        else {
            return false;
        };
        if team.members.iter().any(|member| member == player) {
            return false;
        }
        team.members.push(player.to_owned());
        Arc::make_mut(&mut self.membership).insert(player.to_owned(), team_name.to_owned());
        self.touch_name_tags();
        if !self.wears_tag(player) {
            let players = [player.to_owned()];
            region.links.broadcast(&encode_frames(&SetPlayerTeam {
                name: team_name,
                action: TeamAction::Join { players: &players },
            }));
        }
        crate::waypoints::remake_team_member(region, self, player);
        true
    }

    pub(crate) fn leave(&mut self, player: &str, region: &mut Region) -> bool {
        let Some(team_name) = Arc::make_mut(&mut self.membership).remove(player) else {
            return false;
        };
        if let Some(team) = Arc::make_mut(&mut self.teams)
            .iter_mut()
            .find(|team| team.name == team_name)
        {
            team.members.retain(|member| member != player);
        }
        self.touch_name_tags();
        if !self.wears_tag(player) {
            let players = [player.to_owned()];
            region.links.broadcast(&encode_frames(&SetPlayerTeam {
                name: &team_name,
                action: TeamAction::Leave { players: &players },
            }));
        }
        crate::waypoints::remake_team_member(region, self, player);
        true
    }

    pub(crate) fn set_team_display(&mut self, name: &str, display: Component, region: &mut Region) {
        self.update_team(name, region, |team| team.display = display);
    }

    pub(crate) fn set_team_prefix(&mut self, name: &str, prefix: Component, region: &mut Region) {
        self.update_team(name, region, |team| team.prefix = prefix);
    }

    pub(crate) fn set_team_suffix(&mut self, name: &str, suffix: Component, region: &mut Region) {
        self.update_team(name, region, |team| team.suffix = suffix);
    }

    pub(crate) fn set_team_color(&mut self, name: &str, color: Option<u8>, region: &mut Region) {
        self.update_team(name, region, |team| team.color = color);
    }

    pub(crate) fn set_team_friendly_fire(
        &mut self,
        name: &str,
        allowed: bool,
        region: &mut Region,
    ) {
        self.update_team(name, region, |team| team.friendly_fire = allowed);
    }

    pub(crate) fn set_team_see_invisibles(
        &mut self,
        name: &str,
        allowed: bool,
        region: &mut Region,
    ) {
        self.update_team(name, region, |team| team.see_invisibles = allowed);
    }

    pub(crate) fn set_team_visibility(&mut self, name: &str, visibility: i32, region: &mut Region) {
        self.update_team(name, region, |team| team.visibility = visibility);
    }

    pub(crate) fn set_team_death(&mut self, name: &str, visibility: i32, region: &mut Region) {
        self.update_team(name, region, |team| team.death_messages = visibility);
    }

    pub(crate) fn set_team_collision(&mut self, name: &str, collision: i32, region: &mut Region) {
        self.update_team(name, region, |team| team.collision = collision);
    }

    /// 进服时发给这名玩家的队伍和已显示目标。空计分板一个包都不加。
    ///
    /// Teams and displayed objectives sent to a player who is joining. An empty scoreboard
    /// adds no packets.
    pub(crate) fn join_frames(&self) -> Vec<u8> {
        let mut frames = Vec::new();
        for team in self.teams.iter() {
            let bare = |who: &&String| !self.wears_tag(who);
            let without: Vec<String>;
            let players = if self.tags.is_some() {
                without = team.members.iter().filter(bare).cloned().collect();
                &without
            } else {
                &team.members
            };
            frames.extend(encode_frames(&SetPlayerTeam {
                name: &team.name,
                action: TeamAction::Add {
                    parameters: team.parameters(),
                    players,
                },
            }));
        }
        self.append_name_tags(&mut frames);
        let mut sent = BTreeSet::new();
        for objective in self.display.iter() {
            let Some(name) = objective else {
                continue;
            };
            if !sent.insert(name.clone()) {
                continue;
            }
            if let Some(objective) = self.objective(name) {
                append_start(&mut frames, self, objective);
            }
        }
        frames
    }

    /// 有没有目标在跟踪这些准则里的某一个。只读，没有就不用拿可写的计分板。
    ///
    /// Whether any objective tracks one of these criteria. Read-only, so the
    /// scoreboard need not be taken mutably when none does.
    pub(crate) fn tracks_criteria(&self, changes: &[(usize, i32)]) -> bool {
        changes.iter().any(|(index, _)| {
            let criteria = CRITERIA_NAMES[*index];
            self.objectives
                .iter()
                .any(|objective| objective.criteria == criteria)
        })
    }

    /// 把一名玩家这一刻变了的只读准则写进跟踪它们的目标（岛算出的
    /// [`tick_criteria`]，主控应用）。玩家断开时这里什么都不做：官方
    /// `Scoreboard.entityRemoved` 对 `Player` 直接 return，分数留着；
    /// `lastRecorded*` 在 `Player` 上，跟着玩家一起没了。
    ///
    /// Write one player's changed read-only criteria into the objectives that
    /// track them (computed by the island with [`tick_criteria`], applied by
    /// the master). Nothing happens here on disconnect: official
    /// `Scoreboard.entityRemoved` returns for a `Player` and keeps the scores;
    /// the `lastRecorded*` values live on `Player` and go with it.
    pub(crate) fn write_criteria(
        &mut self,
        name: &str,
        changes: &[(usize, i32)],
        region: &mut Region,
    ) {
        let holder = Holder {
            name: name.to_owned(),
            display: Some(self.format_player_name(name)),
        };
        for (index, value) in changes {
            let criteria = CRITERIA_NAMES[*index];
            let objectives: Vec<String> = self
                .objectives
                .iter()
                .filter(|objective| objective.criteria == criteria)
                .map(|objective| objective.name.clone())
                .collect();
            for objective in objectives {
                self.write_forced(&holder, &objective, *value, region);
            }
        }
    }

    /// 有没有目标用的是会被统计或击杀事件改写的准则。没有的话岛不用把变化交上来。
    ///
    /// Whether any objective uses a criterion that stat awards or kill events write.
    /// Without one the island need not hand its changes over.
    pub(crate) fn tracks_awards(&self) -> bool {
        self.objectives.iter().any(|objective| {
            !matches!(objective.criteria.as_str(), "dummy" | "trigger")
                && !CRITERIA_NAMES.contains(&objective.criteria.as_str())
        })
    }

    /// 这个名字所在队伍的颜色。没有队伍或者队伍没设颜色都是 `None`。
    ///
    /// The colour of the team this holder belongs to; `None` without a team or a colour.
    pub(crate) fn team_color_of(&self, holder: &str) -> Option<u8> {
        self.team(self.team_of(holder)?)?.color
    }

    /// 这一批变化里真的有目标在用的那些，准则名已经拼好。
    ///
    /// The changes of this batch that some objective actually uses, with the criterion
    /// names built.
    pub(crate) fn used_awards(
        &self,
        changes: &[(ScoreKey, ScoreChange)],
    ) -> Vec<(String, ScoreChange)> {
        changes
            .iter()
            .filter_map(|(key, change)| {
                let criterion = key.criterion(|holder| self.team_color_of(holder))?;
                self.objectives
                    .iter()
                    .any(|objective| objective.criteria == criterion)
                    .then_some((criterion, *change))
            })
            .collect()
    }

    /// 官方 `Scoreboard.forAllObjectives(criteria, holder, operation)`：按目标创建顺序，
    /// 对每个用这个准则的目标加分（`ScoreAccess.add`）或者清零（`ScoreAccess.reset`，
    /// 就是 `set(0)`）。
    ///
    /// Official `Scoreboard.forAllObjectives(criteria, holder, operation)`: in objective
    /// creation order, add to (`ScoreAccess.add`) or zero (`ScoreAccess.reset`, which is
    /// `set(0)`) the score of every objective that uses the criterion.
    pub(crate) fn award(
        &mut self,
        name: &str,
        awards: &[(String, ScoreChange)],
        region: &mut Region,
    ) {
        let holder = Holder {
            name: name.to_owned(),
            display: Some(self.format_player_name(name)),
        };
        self.award_holder(&holder, awards, region);
    }

    pub(crate) fn award_holder(
        &mut self,
        holder: &Holder,
        awards: &[(String, ScoreChange)],
        region: &mut Region,
    ) {
        for (criterion, change) in awards {
            let objectives: Vec<String> = self
                .objectives
                .iter()
                .filter(|objective| &objective.criteria == criterion)
                .map(|objective| objective.name.clone())
                .collect();
            for objective in objectives {
                match change {
                    ScoreChange::Add(count) => {
                        self.add_score(holder, &objective, *count, region);
                    }
                    ScoreChange::Reset => self.write_forced(holder, &objective, 0, region),
                }
            }
        }
    }

    /// 对拍用：整张计分板，和 `ExecuteOracle.java` 的 `scoreDump` 同一种写法。按目标名、
    /// 再按持有者排序，每项是 `目标/持有者=分数/锁/显示名`；实体的 UUID 名字写成
    /// `<entity>`。
    ///
    /// For the oracle: the whole scoreboard in the format of `scoreDump` in
    /// `ExecuteOracle.java`. Sorted by objective and then holder, each entry is
    /// `objective/holder=score/lock/display`; an entity's UUID name becomes `<entity>`.
    #[cfg(feature = "oracle-samples")]
    pub(crate) fn dump(&self) -> String {
        let mut entries = Vec::new();
        for (holder, scores) in self.scores.iter() {
            let entity = holder.len() == 36 && holder.as_bytes()[8] == b'-';
            let owner = if entity { "<entity>" } else { holder };
            for (objective, score) in scores {
                entries.push(format!(
                    "{objective}/{owner}={}/{}/{}",
                    score.value,
                    if score.locked { "L" } else { "U" },
                    if score.display.is_some() { "D" } else { "-" },
                ));
            }
        }
        entries.sort();
        entries.join(";")
    }

    fn update_team(&mut self, name: &str, region: &mut Region, change: impl FnOnce(&mut Team)) {
        let Some(team) = Arc::make_mut(&mut self.teams)
            .iter_mut()
            .find(|team| team.name == name)
        else {
            return;
        };
        change(team);
        send_team_change(region, team);
        self.touch_name_tags();
        if let Some(team) = self.team(name) {
            self.remake_team_waypoints(region, &team.members);
        }
    }

    fn remake_team_waypoints(&self, region: &mut Region, members: &[String]) {
        for player in members {
            crate::waypoints::remake_team_member(region, self, player);
        }
    }

    fn objective(&self, name: &str) -> Option<&Objective> {
        self.objectives
            .iter()
            .find(|objective| objective.name == name)
    }

    fn team(&self, name: &str) -> Option<&Team> {
        self.teams.iter().find(|team| team.name == name)
    }

    fn slot_count(&self, name: &str) -> usize {
        self.display
            .iter()
            .filter(|slot| slot.as_deref() == Some(name))
            .count()
    }

    /// 官方 `Scoreboard.getOrCreatePlayerScore`：没有就造一个 0 分。已经有的只读不碰。
    ///
    /// Official `Scoreboard.getOrCreatePlayerScore`: a missing score is created as 0. One that
    /// exists is only read, not touched.
    fn open_score(&mut self, player: &str, objective: &str) -> Opened {
        if let Some(value) = self.score_value(player, objective) {
            return Opened {
                value,
                fresh: false,
            };
        }
        self.scores
            .get_or_insert(player)
            .insert(objective.to_owned(), Score::new());
        Opened {
            value: 0,
            fresh: true,
        }
    }

    fn score_mut(&mut self, player: &str, objective: &str) -> Option<&mut Score> {
        self.scores
            .get_mut(player)
            .and_then(|scores| scores.get_mut(objective))
    }

    fn write_score(
        &mut self,
        holder: &Holder,
        objective: &str,
        value: i32,
        force: bool,
        region: &mut Region,
    ) -> Result<(), ScoreFailure> {
        let opened = self.open_score(&holder.name, objective);
        self.write_opened(holder, objective, opened, value, force, region)
    }

    /// 写一个刚用 [`Self::open_score`] 取过的分数。原样写回去的不碰它：页和行跟快照共用，碰一下
    /// 就各复制一份，而函数每刻给同一批实体 `set` 同一个数很常见。
    ///
    /// Write a score just read with [`Self::open_score`]. Writing back the same number leaves it
    /// alone: pages and rows are shared with snapshots and each is copied when touched, and a
    /// function setting the same number on the same entities every tick is common.
    fn write_opened(
        &mut self,
        holder: &Holder,
        objective: &str,
        opened: Opened,
        value: i32,
        force: bool,
        region: &mut Region,
    ) -> Result<(), ScoreFailure> {
        let goal = self.objective(objective);
        if !force && goal.is_some_and(|goal| goal.read_only) {
            return Err(ScoreFailure::ReadOnly);
        }
        let auto = goal.is_some_and(|goal| goal.auto_update);
        let display = holder.display.as_ref().filter(|_| auto);
        if !opened.fresh && opened.value == value && display.is_none() {
            return Ok(());
        }
        let Some(score) = self.score_mut(&holder.name, objective) else {
            return Ok(());
        };
        let mut changed = opened.fresh;
        if let Some(display) = display
            && score.display.as_ref() != Some(display)
        {
            score.display = Some(display.clone());
            changed = true;
        }
        if score.value != value {
            score.value = value;
            changed = true;
        }
        if changed {
            self.send_score_now(&holder.name, objective, region);
        }
        Ok(())
    }

    fn send_score_now(&self, player: &str, objective: &str, region: &mut Region) {
        if !self.tracked.contains(objective) {
            return;
        }
        let Some(score) = self
            .scores
            .get(player)
            .and_then(|scores| scores.get(objective))
        else {
            return;
        };
        region.links.broadcast(&encode_frames(&SetScore {
            owner: player,
            objective,
            score: score.value,
            display: score.display.as_ref(),
            number_format: score.format.as_ref(),
        }));
    }

    fn start_tracking(&mut self, name: &str, region: &mut Region) {
        if self.tracked.contains(name) {
            return;
        }
        let Some(objective) = self.objective(name).cloned() else {
            return;
        };
        let mut frames = Vec::new();
        append_start(&mut frames, self, &objective);
        Arc::make_mut(&mut self.tracked).insert(name.to_owned());
        region.links.broadcast(&frames);
    }

    fn stop_tracking(&mut self, name: &str, region: &mut Region) {
        if !Arc::make_mut(&mut self.tracked).remove(name) {
            return;
        }
        let mut frames = encode_frames(&SetObjective {
            name,
            method: 1,
            display: &Component::text(""),
            render_type: 0,
            number_format: None,
        });
        for (slot, shown) in self.display.iter().enumerate() {
            if shown.as_deref() == Some(name) {
                frames.extend(encode_frames(&SetDisplayObjective {
                    slot: slot as i32,
                    objective: name,
                }));
            }
        }
        region.links.broadcast(&frames);
    }
}

/// 生物死亡归属先于尸体移除，队伍和分数在销毁时一起清掉。
/// Credit the kill before the corpse is destroyed and its scores and membership removed.
pub(crate) fn flush_entity_scores(port: &mut GlobalPort<'_>, region: &mut Region) {
    let destroyed = region.entities.take_destroyed_holders();
    flush_scores_of(port, &mut CommandWorld::single(region), destroyed);
}

/// 同 [`flush_entity_scores`]，被销毁的持有者由调用方给（一条命令在几块地上杀了实体时按死的
/// 先后并好）。
///
/// [`flush_entity_scores`] with the destroyed holders given by the caller (merged in order of
/// death when one command killed entities on several grounds).
pub(crate) fn flush_scores_of(
    port: &mut GlobalPort<'_>,
    world: &mut CommandWorld<'_>,
    destroyed: Vec<[u8; 16]>,
) {
    for (uuid, criterion) in std::mem::take(&mut world.team_kill_victims) {
        let name = uuid::Uuid::from_bytes(uuid).to_string();
        let display = world
            .global
            .scoreboard
            .auto_updates(&name)
            .then(|| holder_display(world, &world.global.scoreboard, &name))
            .flatten();
        port.submit_in(
            world,
            GlobalEffect::TeamKillVictim {
                holder: Holder { name, display },
                criterion,
            },
        );
    }
    let groups = world.entities.take_team_conversions();
    if !groups.is_empty() {
        port.submit_in(world, GlobalEffect::ConvertTeamMembers(groups));
    }
    if !destroyed.is_empty() {
        port.submit_in(world, GlobalEffect::RemoveEntityScores(destroyed));
    }
}

/// 官方 `ServerPlayer.doTick` 的六个只读准则，岛这一侧：按玩家表的顺序比对每名玩家的
/// `lastRecorded*`，变了的记下新值，作为效果交给主控写计分板。Bamboo 没有生命、饥饿、
/// 氧气、盔甲和经验系统，值就取玩家的初值，所以进服后第一刻各写一次，之后不再变。
///
/// The island side of the six read-only criteria from official
/// `ServerPlayer.doTick`: compare each player's `lastRecorded*` in player-table
/// order, record the new values, and hand the changes to the master to write
/// the scoreboard. `xp` / `level` follow the live experience.
pub(crate) fn tick_criteria(port: &mut GlobalPort<'_>, region: &mut Region) {
    flush_entity_scores(port, region);
    let mut effects = Vec::new();
    let awards = region.global.scoreboard.tracks_awards();
    for player in region.players.values_mut() {
        // 统计和击杀的加分在官方是当场写的，早于这一刻末尾的六个只读准则。
        //
        // Official writes stat and kill scores on the spot, before the six read-only
        // criteria at the end of the tick.
        if awards {
            let scores = player.item_use_stats.take_scores();
            if !scores.is_empty() {
                effects.push(GlobalEffect::ScoreAwards {
                    name: player.name.clone(),
                    changes: scores,
                });
            }
        } else {
            player.item_use_stats.clear_scores();
        }
        let values = criteria_values(player);
        let keys = criteria_keys(player);
        let changes: Vec<(usize, i32)> = values
            .iter()
            .enumerate()
            .filter(|(index, _)| player.recorded_criteria[*index] != keys[*index])
            .map(|(index, (_, value))| (index, *value))
            .collect();
        if changes.is_empty() {
            continue;
        }
        for (index, _) in &changes {
            player.recorded_criteria[*index] = keys[*index];
        }
        effects.push(GlobalEffect::Criteria {
            name: player.name.clone(),
            changes,
        });
    }
    for effect in effects {
        port.submit(region, effect);
    }
}

/// 结算创建新目标之前的分数。没有统计目标时保留玩家缓冲区。
/// Flush past awards before creating an objective, keeping the buffer if none track them.
pub(crate) fn flush_awards(port: &mut GlobalPort<'_>, region: &mut Region) {
    flush_entity_scores(port, region);
    let awards = region.global.scoreboard.tracks_awards();
    let mut effects = Vec::new();
    for player in region.players.values_mut() {
        if !awards {
            player.item_use_stats.clear_scores();
            continue;
        }
        let scores = player.item_use_stats.take_scores();
        if !scores.is_empty() {
            effects.push((player.name.clone(), scores));
        }
    }
    for (name, changes) in effects {
        if matches!(port, GlobalPort::Queued(_)) {
            crate::global::with_shadow(region, true, |shadow, region| {
                let awards = shadow.scoreboard().used_awards(&changes);
                if !awards.is_empty() {
                    shadow.scoreboard_mut().award(&name, &awards, region);
                }
            });
        }
        port.submit(region, GlobalEffect::ScoreAwards { name, changes });
    }
}

fn append_start(frames: &mut Vec<u8>, board: &Scoreboard, objective: &Objective) {
    frames.extend(encode_frames(&SetObjective {
        name: &objective.name,
        method: 0,
        display: &objective.display,
        render_type: objective.render,
        number_format: objective.format.as_ref(),
    }));
    for (slot, shown) in board.display.iter().enumerate() {
        if shown.as_deref() == Some(objective.name.as_str()) {
            frames.extend(encode_frames(&SetDisplayObjective {
                slot: slot as i32,
                objective: &objective.name,
            }));
        }
    }
    for (player, scores) in board.scores.iter() {
        if let Some(score) = scores.get(&objective.name) {
            frames.extend(encode_frames(&SetScore {
                owner: player,
                objective: &objective.name,
                score: score.value,
                display: score.display.as_ref(),
                number_format: score.format.as_ref(),
            }));
        }
    }
}

fn send_objective(region: &mut Region, objective: &Objective, method: u8) {
    region.links.broadcast(&encode_frames(&SetObjective {
        name: &objective.name,
        method,
        display: &objective.display,
        render_type: objective.render,
        number_format: objective.format.as_ref(),
    }));
}

fn send_slot(region: &mut Region, slot: u8, objective: &str) {
    region.links.broadcast(&encode_frames(&SetDisplayObjective {
        slot: i32::from(slot),
        objective,
    }));
}

fn send_reset(region: &mut Region, owner: &str, objective: Option<&str>) {
    region
        .links
        .broadcast(&encode_frames(&ResetScore { owner, objective }));
}

fn send_team_add(region: &mut Region, team: &Team) {
    region.links.broadcast(&encode_frames(&SetPlayerTeam {
        name: &team.name,
        action: TeamAction::Add {
            parameters: team.parameters(),
            players: &team.members,
        },
    }));
}

fn send_team_change(region: &mut Region, team: &Team) {
    region.links.broadcast(&encode_frames(&SetPlayerTeam {
        name: &team.name,
        action: TeamAction::Change {
            parameters: team.parameters(),
        },
    }));
}

fn apply_operation(
    operation: mc_bamboo_command::ScoreOperation,
    left: i32,
    right: i32,
) -> Result<i32, ScoreFailure> {
    Ok(match operation {
        mc_bamboo_command::ScoreOperation::Assign => right,
        mc_bamboo_command::ScoreOperation::Add => left.wrapping_add(right),
        mc_bamboo_command::ScoreOperation::Subtract => left.wrapping_sub(right),
        mc_bamboo_command::ScoreOperation::Multiply => left.wrapping_mul(right),
        mc_bamboo_command::ScoreOperation::Divide => floor_div(left, right)?,
        mc_bamboo_command::ScoreOperation::Modulo => floor_mod(left, right)?,
        mc_bamboo_command::ScoreOperation::Min => left.min(right),
        mc_bamboo_command::ScoreOperation::Max => left.max(right),
        mc_bamboo_command::ScoreOperation::Swap => right,
    })
}

fn floor_div(left: i32, right: i32) -> Result<i32, ScoreFailure> {
    if right == 0 {
        return Err(ScoreFailure::DivideByZero);
    }
    if left == i32::MIN && right == -1 {
        return Err(ScoreFailure::Overflow);
    }
    let (left, right) = (i64::from(left), i64::from(right));
    let quotient = left / right;
    let remainder = left % right;
    let divided = if remainder != 0 && (left < 0) != (right < 0) {
        quotient - 1
    } else {
        quotient
    };
    Ok(divided as i32)
}

fn floor_mod(left: i32, right: i32) -> Result<i32, ScoreFailure> {
    let divided = floor_div(left, right)?;
    Ok(left.wrapping_sub(divided.wrapping_mul(right)))
}

/// `StyledFormat.format`：样式字段直接铺在组件上，不是嵌套的 `style` 键。
fn styled_score(value: i32, style: &mc_bamboo_nbt::Tag) -> Component {
    let mut out = Component::text(value.to_string());
    if let mc_bamboo_nbt::Tag::Compound(entries) = style {
        for (key, value) in entries {
            out = out.with_entry(key, value.clone());
        }
    }
    out
}
