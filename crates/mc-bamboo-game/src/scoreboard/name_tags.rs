//! 插件给玩家名牌加的几层，和真队伍合成一份只有客户端知道的队伍。真队伍、存档和命令都不变。
//!
//! 客户端一人只能在一队里，所以戴着名牌的人在客户端那边在合成的队伍里，发给真队伍的进出包
//! 都绕开他。
//!
//! Name tag layers added by plugins, composed with the real teams into teams only clients know
//! about. The real teams, the save and the commands do not change.
//!
//! A client keeps each name in one team, so on clients a player wearing a tag is in the composed
//! team, and packets about members of the real team leave him out.
use super::{Scoreboard, Team};
use crate::links::encode_frames;
use mc_bamboo_nbt::json::tag_to_json;
use mc_bamboo_plugin::NameTagLayer;
use mc_bamboo_protocol::{
    packet::play::{SetPlayerTeam, TeamAction},
    text::Component,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Debug, Default, Clone)]
pub(super) struct NameTags {
    /// 计分板名字、插件。 / By score holder, then plugin.
    layers: BTreeMap<String, BTreeMap<usize, NameTagLayer>>,
    /// 客户端手里的合成队伍，键是真队伍加内容。 / Composed teams clients have, by real team and content.
    shown: BTreeMap<String, Team>,
    /// 客户端那边在合成队伍里的人。 / Who is in a composed team on clients.
    wearing: BTreeMap<String, String>,
    next: u64,
    dirty: bool,
}

impl Scoreboard {
    /// 真队伍变了，戴着名牌的人要重新合成。 / A real team changed, so tags need composing again.
    pub(super) fn touch_name_tags(&mut self) {
        if let Some(tags) = &mut self.tags {
            Arc::make_mut(tags).dirty = true;
        }
    }

    /// 客户端那边他在合成的队伍里。 / On clients he is in a composed team.
    pub(super) fn wears_tag(&self, holder: &str) -> bool {
        let tags = self.tags.as_ref();
        tags.is_some_and(|tags| tags.wearing.contains_key(holder))
    }

    pub(crate) fn set_name_tag(&mut self, plugin: usize, holder: &str, tag: Option<NameTagLayer>) {
        if tag.is_none() && self.tags.is_none() {
            return;
        }
        let tags = Arc::make_mut(self.tags.get_or_insert_default());
        let layers = tags.layers.entry(holder.to_owned()).or_default();
        tags.dirty |= match tag {
            Some(tag) => layers.insert(plugin, tag.clone()) != Some(tag),
            None => layers.remove(&plugin).is_some(),
        };
    }

    /// 他走了，或者插件停用了。 / He left, or a plugin stopped.
    pub(crate) fn drop_name_tags(&mut self, gone: impl Fn(&str, usize) -> bool) {
        let layers = self.tags.iter().flat_map(|tags| &tags.layers);
        let mut owners = layers.flat_map(|(who, layers)| layers.keys().map(move |&p| (who, p)));
        if !owners.any(|(who, plugin)| gone(who, plugin)) {
            return;
        }
        if let Some(tags) = &mut self.tags {
            let tags = Arc::make_mut(tags);
            for (who, layers) in &mut tags.layers {
                layers.retain(|&plugin, _| !gone(who, plugin));
            }
            tags.dirty = true;
        }
    }

    pub(crate) fn has_name_tags(&self) -> bool {
        self.tags.is_some()
    }

    /// 有名牌要重新合成。 / Whether tags wait to be composed again.
    pub(crate) fn name_tags_stale(&self) -> bool {
        self.tags.as_ref().is_some_and(|tags| tags.dirty)
    }

    /// 重新合成，交出让客户端跟上的包。 / Compose again and return the packets clients need.
    pub(crate) fn compose_name_tags(&mut self) -> Vec<u8> {
        let Some(mut held) = self.tags.take() else {
            return Vec::new();
        };
        let tags = Arc::make_mut(&mut held);
        tags.dirty = false;
        tags.layers.retain(|_, layers| !layers.is_empty());
        let wanted = self.composed(tags);
        let mut frames = Vec::new();
        let mut wearing = BTreeMap::new();
        for (key, mut team) in wanted {
            wearing.extend(team.members.iter().map(|who| (who.clone(), key.clone())));
            if let Some(shown) = tags.shown.get_mut(&key) {
                let new = |who: &&String| tags.wearing.get(*who) != Some(&key);
                let players: Vec<_> = team.members.iter().filter(new).cloned().collect();
                if !players.is_empty() {
                    send(
                        &mut frames,
                        &shown.name,
                        TeamAction::Join { players: &players },
                    );
                }
                shown.members = team.members;
                continue;
            }
            let real = key.split(SEPARATOR).next().unwrap_or_default();
            team.name = format!("{real}{SEPARATOR}{}", tags.next);
            tags.next += 1;
            send(
                &mut frames,
                &team.name,
                TeamAction::Add {
                    parameters: team.parameters(),
                    players: &team.members,
                },
            );
            tags.shown.insert(key, team);
        }
        for (who, key) in &tags.wearing {
            if wearing.contains_key(who) {
                continue;
            }
            let players = std::slice::from_ref(who);
            match self.team_of(who) {
                Some(real) => send(&mut frames, real, TeamAction::Join { players }),
                None => send(
                    &mut frames,
                    &tags.shown[key].name,
                    TeamAction::Leave { players },
                ),
            }
        }
        let used: BTreeSet<&String> = wearing.values().collect();
        tags.shown.retain(|key, team| {
            let kept = used.contains(key);
            if !kept {
                send(&mut frames, &team.name, TeamAction::Remove);
            }
            kept
        });
        tags.wearing = wearing;
        if !tags.layers.is_empty() {
            self.tags = Some(held);
        }
        frames
    }

    fn composed(&self, tags: &NameTags) -> BTreeMap<String, Team> {
        let mut wanted: BTreeMap<String, Team> = BTreeMap::new();
        let mut judged: BTreeMap<&str, bool> = BTreeMap::new();
        for (who, layers) in &tags.layers {
            let real = self.team_of(who).and_then(|name| self.team(name));
            let whole = |team: &Team| self.stays_whole(team, tags);
            if real.is_some_and(|team| *judged.entry(&team.name).or_insert_with(|| whole(team))) {
                continue;
            }
            let team = compose(real, layers);
            let key = key(real, &team);
            wanted.entry(key).or_insert(team).members.push(who.clone());
        }
        wanted
    }

    /// 这一队要不要整队照真队伍显示：几条规则由客户端拿自己手里的队伍判断「是不是同队」，队员
    /// 内容各不相同时一拆就全失灵。
    ///
    /// Whether the team is shown as it really is: clients decide "same team" for some rules from
    /// the teams they hold, and splitting members with different contents would break those rules.
    fn stays_whole(&self, team: &Team, tags: &NameTags) -> bool {
        let looks = team.members.iter().map(|who| match tags.layers.get(who) {
            Some(layers) => compose(Some(team), layers),
            None => bare(team),
        });
        let looks: Vec<_> = looks.map(|look| (key(Some(team), &look), look)).collect();
        let relative = |rule: i32| rule == 2 || rule == 3;
        looks.windows(2).any(|pair| pair[0].0 != pair[1].0)
            && looks.iter().any(|(_, look)| {
                look.see_invisibles || relative(look.visibility) || relative(look.collision)
            })
    }

    /// 进服的人要的合成队伍。 / The composed teams a joining player needs.
    pub(super) fn append_name_tags(&self, frames: &mut Vec<u8>) {
        for team in self.tags.iter().flat_map(|tags| tags.shown.values()) {
            frames.extend(encode_frames(&SetPlayerTeam {
                name: &team.name,
                action: TeamAction::Add {
                    parameters: team.parameters(),
                    players: &team.members,
                },
            }));
        }
    }

    /// 推挤用的队伍下标，和客户端看到的一样：合成的队伍排在真队伍后面。
    /// The team index for pushing, as clients see it: composed teams come after the real ones.
    pub(crate) fn push_team_of(&self, holder: &str) -> Option<u32> {
        if let Some(tags) = &self.tags
            && let Some(key) = tags.wearing.get(holder)
        {
            let at = tags.shown.keys().position(|shown| shown == key)?;
            return u32::try_from(self.teams.len() + at).ok();
        }
        self.team_index_of(holder)
    }

    pub(super) fn composed_collision(&self, index: usize) -> i32 {
        let tags = self.tags.as_ref();
        let team = tags.and_then(|tags| tags.shown.values().nth(index));
        team.map_or(0, |team| team.collision)
    }

    pub(super) fn tags_restrict_collisions(&self) -> bool {
        let shown = self.tags.iter().flat_map(|tags| tags.shown.values());
        shown.into_iter().any(|team| team.collision != 0)
    }
}

/// 队伍名里出现不了的字，连着真队伍的名字，客户端的列表照旧按真队伍排。
/// A character team names do not contain. It follows the real team's name, so the client's list
/// still sorts by real team.
const SEPARATOR: char = '\u{1}';

fn send(frames: &mut Vec<u8>, name: &str, action: TeamAction<'_>) {
    frames.extend(encode_frames(&SetPlayerTeam { name, action }));
}

fn bare(team: &Team) -> Team {
    Team {
        members: Vec::new(),
        ..team.clone()
    }
}

/// 前缀按加载先后接在真队伍的前面，后缀接在后面；别的几项以最后加载的为准。
/// Prefixes go before the real team's in load order and suffixes after it; for the other parts the
/// plugin loaded last decides.
fn compose(real: Option<&Team>, layers: &BTreeMap<usize, NameTagLayer>) -> Team {
    let mut team = real.map_or_else(
        || Team {
            see_invisibles: false,
            ..Team::new("")
        },
        bare,
    );
    let prefixes = layers.values().filter_map(|layer| layer.prefix.as_ref());
    let suffixes = layers.values().filter_map(|layer| layer.suffix.as_ref());
    team.prefix = joined(prefixes.chain(real.map(|team| &team.prefix)));
    team.suffix = joined(real.map(|team| &team.suffix).into_iter().chain(suffixes));
    for layer in layers.values() {
        team.color = layer.color.or(team.color);
        team.visibility = layer.visibility.map_or(team.visibility, i32::from);
        team.collision = layer.collision.map_or(team.collision, i32::from);
        team.see_invisibles = layer.see_invisible.unwrap_or(team.see_invisibles);
    }
    team
}

fn joined<'a>(parts: impl Iterator<Item = &'a Component>) -> Component {
    let empty = Component::text("");
    let mut parts: Vec<_> = parts.filter(|part| **part != empty).cloned().collect();
    match parts.len() {
        0 => empty,
        1 => parts.remove(0),
        _ => empty.with_children(parts),
    }
}

fn key(real: Option<&Team>, team: &Team) -> String {
    let real = real.map_or("", |team| &team.name);
    let text = |part: &Component| tag_to_json(part.tag()).to_string();
    let (prefix, suffix) = (text(&team.prefix), text(&team.suffix));
    let rules = (team.color, team.visibility, team.collision, team.options());
    format!("{real}{SEPARATOR}{rules:?}{prefix}{suffix}")
}
