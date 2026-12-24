//! 原生插件的计分板快照和写入。 / Native plugin scoreboard snapshots and writes.

use super::{Holder, Scoreboard};
use crate::{plugin::context::text_component, region::Region};
use mc_bamboo_command::{ObjectiveCriteria, argument::scoreboard::criteria_by_name};
use mc_bamboo_nbt::json::tag_to_json;
use mc_bamboo_plugin::abi::{self, Status};
use mc_bamboo_protocol::text::Component;
use serde_json::json;

pub(crate) enum Change {
    CreateObjective(String, ObjectiveCriteria, Component),
    RemoveObjective(String),
    ObjectiveTitle(String, Component),
    SetScore(String, Holder, i32),
    ResetScore(String, String),
    Display(u8, Option<String>),
    CreateTeam(String, Component),
    RemoveTeam(String),
    Join(String, String),
    Leave(String),
    TeamTitle(String, Component),
    Prefix(String, Component),
    Suffix(String, Component),
    Color(String, Option<u8>),
    FriendlyFire(String, bool),
    Visibility(String, i32),
    Collision(String, i32),
    SeeInvisible(String, bool),
}

fn name(value: &str) -> Result<String, Status> {
    if value.is_empty() || value.len() > 3 * 32_767 || value.encode_utf16().count() > 32_767 {
        Err(Status::INVALID)
    } else {
        Ok(value.to_owned())
    }
}

impl Change {
    /// 队伍更新需要在线成员的当前位置重建定位栏。 / Team edits need live members for waypoint reconnection.
    pub(crate) fn needs_live_members(&self) -> bool {
        matches!(
            self,
            Self::RemoveTeam(_)
                | Self::Join(..)
                | Self::Leave(_)
                | Self::TeamTitle(..)
                | Self::Prefix(..)
                | Self::Suffix(..)
                | Self::Color(..)
                | Self::FriendlyFire(..)
                | Self::Visibility(..)
                | Self::Collision(..)
                | Self::SeeInvisible(..)
        )
    }

    pub(crate) fn new(
        operation: u8,
        id: &str,
        argument: &str,
        number: i32,
        component: &str,
    ) -> Result<Self, Status> {
        let title = || {
            if component.is_empty() {
                Ok(Component::text(id))
            } else {
                text_component(component, true)
            }
        };
        Ok(match operation {
            abi::SCORE_OBJECTIVE_ADD => {
                let criteria = criteria_by_name(argument).ok_or(Status::INVALID)?;
                Self::CreateObjective(name(id)?, criteria, title()?)
            }
            abi::SCORE_OBJECTIVE_REMOVE => Self::RemoveObjective(name(id)?),
            abi::SCORE_OBJECTIVE_TITLE => Self::ObjectiveTitle(name(id)?, title()?),
            abi::SCORE_SET => Self::SetScore(
                name(id)?,
                Holder {
                    name: name(argument)?,
                    display: None,
                },
                number,
            ),
            abi::SCORE_RESET => Self::ResetScore(name(id)?, name(argument)?),
            abi::SCORE_DISPLAY if (0..19).contains(&number) => Self::Display(
                number as u8,
                (!id.is_empty()).then(|| name(id)).transpose()?,
            ),
            abi::TEAM_ADD => Self::CreateTeam(name(id)?, title()?),
            abi::TEAM_REMOVE => Self::RemoveTeam(name(id)?),
            abi::TEAM_JOIN => Self::Join(name(id)?, name(argument)?),
            abi::TEAM_LEAVE => Self::Leave(name(id)?),
            abi::TEAM_TITLE => Self::TeamTitle(name(id)?, title()?),
            abi::TEAM_PREFIX => Self::Prefix(name(id)?, text_component(component, true)?),
            abi::TEAM_SUFFIX => Self::Suffix(name(id)?, text_component(component, true)?),
            abi::TEAM_COLOR if (-1..16).contains(&number) => {
                Self::Color(name(id)?, u8::try_from(number).ok())
            }
            abi::TEAM_FRIENDLY_FIRE if (0..=1).contains(&number) => {
                Self::FriendlyFire(name(id)?, number == 1)
            }
            abi::TEAM_VISIBILITY if (0..4).contains(&number) => Self::Visibility(name(id)?, number),
            abi::TEAM_COLLISION if (0..4).contains(&number) => Self::Collision(name(id)?, number),
            abi::TEAM_SEE_INVISIBLE if (0..=1).contains(&number) => {
                Self::SeeInvisible(name(id)?, number == 1)
            }
            _ => return Err(Status::INVALID),
        })
    }

    pub(crate) fn apply(self, board: &mut Scoreboard, region: &mut Region) {
        match self {
            Self::CreateObjective(name, criterion, title) => {
                board.add_objective(
                    &name,
                    &criterion.name,
                    criterion.read_only,
                    criterion.hearts,
                    title,
                );
            }
            Self::RemoveObjective(name) => {
                board.remove_objective(&name, region);
            }
            Self::ObjectiveTitle(name, title) => {
                board.set_objective_display(&name, title, region);
            }
            Self::SetScore(name, holder, value) => {
                if board.objective_exists(&name) && !board.is_read_only(&name) {
                    board.set_score(&holder, &name, value, region);
                }
            }
            Self::ResetScore(name, holder) => board.reset_score(&holder, &name, region),
            Self::Display(slot, name) => {
                let name = name.as_deref();
                if board.display_at(slot) != name
                    && name.is_none_or(|id| board.objective_exists(id))
                {
                    board.set_display(slot, name, region);
                }
            }
            Self::CreateTeam(name, title) => {
                board.create_team(&name, title, region);
            }
            Self::RemoveTeam(name) => {
                board.delete_team(&name, region);
            }
            Self::Join(team, holder) => {
                board.join(&holder, &team, region);
            }
            Self::Leave(holder) => {
                board.leave(&holder, region);
            }
            Self::TeamTitle(name, title) => {
                if board
                    .team_display(&name)
                    .is_some_and(|current| current != &title)
                {
                    board.set_team_display(&name, title, region);
                }
            }
            Self::Prefix(name, component) => board.set_team_prefix(&name, component, region),
            Self::Suffix(name, component) => board.set_team_suffix(&name, component, region),
            Self::Color(name, color) => {
                if board
                    .team_color(&name)
                    .is_some_and(|current| current != color)
                {
                    board.set_team_color(&name, color, region);
                }
            }
            Self::FriendlyFire(name, allowed) => {
                if board
                    .team_flag(&name, true)
                    .is_some_and(|current| current != allowed)
                {
                    board.set_team_friendly_fire(&name, allowed, region);
                }
            }
            Self::Visibility(name, visibility) => {
                if board
                    .team_visibility(&name, false)
                    .is_some_and(|current| current != visibility)
                {
                    board.set_team_visibility(&name, visibility, region);
                }
            }
            Self::Collision(name, rule) => {
                if board.team_collision(&name).is_some_and(|now| now != rule) {
                    board.set_team_collision(&name, rule, region);
                }
            }
            Self::SeeInvisible(name, allowed) => {
                let now = board.team_flag(&name, false);
                if now.is_some_and(|now| now != allowed) {
                    board.set_team_see_invisibles(&name, allowed, region);
                }
            }
        }
    }
}

pub(crate) fn read(
    board: &Scoreboard,
    query: u8,
    id: &str,
    argument: &str,
    slot: u8,
) -> Result<String, Status> {
    let value = match query {
        abi::SCORE_READ_OBJECTIVE => {
            let entry = board.objective(id).ok_or(Status::NOT_FOUND)?;
            json!({"criterion": entry.criteria, "title": tag_to_json(entry.display.tag()),
                   "read_only": entry.read_only, "hearts": entry.render == 1})
        }
        abi::SCORE_READ_SCORE => json!(board.score_value(argument, id).ok_or(Status::NOT_FOUND)?),
        abi::SCORE_READ_DISPLAY if slot < 19 => json!(board.display_at(slot)),
        abi::SCORE_READ_TEAM => {
            let entry = board.team(id).ok_or(Status::NOT_FOUND)?;
            json!({"title": tag_to_json(entry.display.tag()), "members": entry.members,
                   "prefix": tag_to_json(entry.prefix.tag()), "suffix": tag_to_json(entry.suffix.tag()),
                   "friendly_fire": entry.friendly_fire, "visibility": entry.visibility,
                   "color": entry.color, "collision": entry.collision,
                   "see_invisible": entry.see_invisibles})
        }
        abi::SCORE_READ_MEMBERSHIP => json!(board.team_of(id)),
        _ => return Err(Status::INVALID),
    };
    Ok(value.to_string())
}
