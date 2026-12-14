//! `data/minecraft/scoreboard.dat`：官方 `ScoreboardSaveData.Packed.CODEC`。
//!
//! 写的时候照 DFU `optionalFieldOf(名字, 缺省值)`：等于缺省值的字段不写。读的时候坏条目
//! 跳过（官方 `resultOrPartial` 留下列表里解得开的那些），分数指向不存在的目标时丢掉
//! （`Scoreboard.loadPlayerScore` 记一条错误后忽略）。
//!
//! `data/minecraft/scoreboard.dat`: vanilla `ScoreboardSaveData.Packed.CODEC`.
//!
//! Writing follows DFU `optionalFieldOf(name, default)`: fields equal to their default are
//! left out. Reading skips broken entries (vanilla `resultOrPartial` keeps the list elements
//! that decode), and drops scores whose objective does not exist (`Scoreboard.loadPlayerScore`
//! logs an error and ignores them).

use mc_bamboo_command::TeamColorId;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{packet::play::NumberFormat, text::Component};
use tracing::warn;

use super::{Objective, Score, Scoreboard, Team};

/// 官方 `DisplaySlot` 的序列化名，下标就是槽位 id。
///
/// Vanilla `DisplaySlot` serialized names, indexed by slot id.
const DISPLAY_SLOTS: [&str; 19] = [
    "list",
    "sidebar",
    "below_name",
    "sidebar.team.black",
    "sidebar.team.dark_blue",
    "sidebar.team.dark_green",
    "sidebar.team.dark_aqua",
    "sidebar.team.dark_red",
    "sidebar.team.dark_purple",
    "sidebar.team.gold",
    "sidebar.team.gray",
    "sidebar.team.dark_gray",
    "sidebar.team.blue",
    "sidebar.team.green",
    "sidebar.team.aqua",
    "sidebar.team.red",
    "sidebar.team.light_purple",
    "sidebar.team.yellow",
    "sidebar.team.white",
];

/// 官方 `Team.Visibility`，下标是 Bamboo 存的 id。
///
/// Vanilla `Team.Visibility`, indexed by the id Bamboo stores.
const VISIBILITY: [&str; 4] = ["always", "never", "hideForOtherTeams", "hideForOwnTeam"];

/// 官方 `Team.CollisionRule`，下标是 Bamboo 存的 id。
///
/// Vanilla `Team.CollisionRule`, indexed by the id Bamboo stores.
const COLLISION: [&str; 4] = ["always", "never", "pushOtherTeams", "pushOwnTeam"];

impl Scoreboard {
    /// 编成 `scoreboard.dat` 的 `data` 复合标签（官方 `ServerScoreboard.store`）。
    ///
    /// Encode as the `data` compound of `scoreboard.dat` (vanilla `ServerScoreboard.store`).
    pub(crate) fn to_saved_tag(&self) -> Tag {
        let mut root = Vec::new();
        let objectives: Vec<Tag> = self.objectives.iter().map(objective_tag).collect();
        if !objectives.is_empty() {
            root.push(("Objectives".to_owned(), Tag::List(objectives)));
        }
        let mut scores = Vec::new();
        for (owner, entries) in self.scores.iter() {
            for (objective, score) in entries {
                scores.push(score_tag(owner, objective, score));
            }
        }
        if !scores.is_empty() {
            root.push(("PlayerScores".to_owned(), Tag::List(scores)));
        }
        let slots: Vec<(String, Tag)> = self
            .display
            .iter()
            .zip(DISPLAY_SLOTS)
            .filter_map(|(objective, slot)| {
                objective
                    .as_ref()
                    .map(|name| (slot.to_owned(), Tag::String(name.clone())))
            })
            .collect();
        if !slots.is_empty() {
            root.push(("DisplaySlots".to_owned(), Tag::Compound(slots)));
        }
        let teams: Vec<Tag> = self.teams.iter().map(team_tag).collect();
        if !teams.is_empty() {
            root.push(("Teams".to_owned(), Tag::List(teams)));
        }
        Tag::Compound(root)
    }

    /// 从 `scoreboard.dat` 的 `data` 复合标签读回（官方 `ServerScoreboard.load`：目标、分数、
    /// 显示位置、队伍依次装进去）。还没有玩家在线，不发包；显示中的目标直接记成在跟踪。
    ///
    /// Read back from the `data` compound of `scoreboard.dat` (vanilla
    /// `ServerScoreboard.load`: objectives, scores, display slots, then teams). No player is
    /// online yet, so nothing is sent; displayed objectives are simply marked tracked.
    pub(crate) fn from_saved_tag(tag: &Tag) -> Self {
        let mut board = Self::default();
        for entry in list(tag, "Objectives") {
            match read_objective(entry) {
                Some(objective) if !board.objective_exists(&objective.name) => {
                    std::sync::Arc::make_mut(&mut board.objectives).push(objective);
                }
                Some(objective) => warn!(name = %objective.name, "duplicate saved objective"),
                None => warn!("skipping an unreadable saved objective"),
            }
        }
        for entry in list(tag, "PlayerScores") {
            let (Some(owner), Some(objective)) =
                (string(entry, "Name"), string(entry, "Objective"))
            else {
                warn!("skipping an unreadable saved score");
                continue;
            };
            if !board.objective_exists(objective) {
                warn!(
                    objective,
                    owner, "Unknown objective {objective} for name {owner}, ignoring"
                );
                continue;
            }
            board
                .scores
                .get_or_insert(owner)
                .insert(objective.to_owned(), read_score(entry));
        }
        if let Some(Tag::Compound(slots)) = get(tag, "DisplaySlots") {
            for (slot, objective) in slots {
                let (Some(index), Tag::String(objective)) = (
                    DISPLAY_SLOTS.iter().position(|name| name == slot),
                    objective,
                ) else {
                    continue;
                };
                // 官方 `setDisplayObjective(slot, getObjective(name))`：名字不存在时清空这一格。
                // Vanilla `setDisplayObjective(slot, getObjective(name))`: an unknown name
                // clears the slot.
                let shown = board.objective_exists(objective).then(|| objective.clone());
                std::sync::Arc::make_mut(&mut board.display)[index] = shown;
            }
        }
        board.tracked = std::sync::Arc::new(board.display.iter().flatten().cloned().collect());
        for entry in list(tag, "Teams") {
            let Some((team, players)) = read_team(entry) else {
                warn!("skipping an unreadable saved team");
                continue;
            };
            let name = team.name.clone();
            // `addPlayerTeam` 对已有的名字抛异常，官方整份读档失败；Bamboo 留第一支。
            // `addPlayerTeam` throws on a known name and vanilla fails the load; Bamboo keeps
            // the first one.
            if board.team_exists(&name) {
                warn!(name, "duplicate saved team");
                continue;
            }
            std::sync::Arc::make_mut(&mut board.teams).push(team);
            for player in players {
                board.join_loaded(&player, &name);
            }
        }
        board
    }

    /// 读档时的 `addPlayerToTeam`：先离开原来的队伍。
    ///
    /// `addPlayerToTeam` while loading: leave the previous team first.
    fn join_loaded(&mut self, player: &str, team: &str) {
        let teams = std::sync::Arc::make_mut(&mut self.teams);
        if let Some(previous) = std::sync::Arc::make_mut(&mut self.membership)
            .insert(player.to_owned(), team.to_owned())
            && let Some(old) = teams.iter_mut().find(|t| t.name == previous)
        {
            old.members.retain(|member| member != player);
        }
        if let Some(team) = teams.iter_mut().find(|t| t.name == team)
            && !team.members.iter().any(|member| member == player)
        {
            team.members.push(player.to_owned());
        }
    }
}

fn objective_tag(objective: &Objective) -> Tag {
    let mut entries = vec![("Name".to_owned(), Tag::String(objective.name.clone()))];
    if objective.criteria != "dummy" {
        entries.push((
            "CriteriaName".to_owned(),
            Tag::String(objective.criteria.clone()),
        ));
    }
    entries.push(("DisplayName".to_owned(), objective.display.tag().clone()));
    if objective.render == 1 {
        entries.push(("RenderType".to_owned(), Tag::String("hearts".to_owned())));
    }
    if objective.auto_update {
        entries.push(("display_auto_update".to_owned(), Tag::Byte(1)));
    }
    if let Some(format) = &objective.format {
        entries.push(("format".to_owned(), number_format_tag(format)));
    }
    Tag::Compound(entries)
}

fn read_objective(tag: &Tag) -> Option<Objective> {
    let name = string(tag, "Name")?.to_owned();
    let criteria = match get(tag, "CriteriaName") {
        None => "dummy",
        Some(Tag::String(criteria)) => criteria,
        Some(_) => return None,
    };
    let criteria = mc_bamboo_command::argument::scoreboard::criteria_by_name(criteria)?;
    let display = component(get(tag, "DisplayName")?)?;
    let render = match get(tag, "RenderType") {
        None => 0,
        Some(Tag::String(kind)) if kind == "integer" => 0,
        Some(Tag::String(kind)) if kind == "hearts" => 1,
        Some(_) => return None,
    };
    Some(Objective {
        name,
        criteria: criteria.name,
        read_only: criteria.read_only,
        display,
        render,
        auto_update: get(tag, "display_auto_update").is_some_and(boolean),
        format: get(tag, "format").and_then(read_number_format),
    })
}

fn score_tag(owner: &str, objective: &str, score: &Score) -> Tag {
    let mut entries = vec![
        ("Name".to_owned(), Tag::String(owner.to_owned())),
        ("Objective".to_owned(), Tag::String(objective.to_owned())),
    ];
    if score.value != 0 {
        entries.push(("Score".to_owned(), Tag::Int(score.value)));
    }
    if score.locked {
        entries.push(("Locked".to_owned(), Tag::Byte(1)));
    }
    if let Some(display) = &score.display {
        entries.push(("display".to_owned(), display.tag().clone()));
    }
    if let Some(format) = &score.format {
        entries.push(("format".to_owned(), number_format_tag(format)));
    }
    Tag::Compound(entries)
}

fn read_score(tag: &Tag) -> Score {
    Score {
        value: get(tag, "Score").and_then(int).unwrap_or(0),
        locked: get(tag, "Locked").is_some_and(boolean),
        display: get(tag, "display").and_then(component),
        format: get(tag, "format").and_then(read_number_format),
    }
}

fn team_tag(team: &Team) -> Tag {
    let mut entries = vec![
        ("Name".to_owned(), Tag::String(team.name.clone())),
        ("DisplayName".to_owned(), team.display.tag().clone()),
    ];
    if let Some(color) = team.color {
        entries.push((
            "TeamColor".to_owned(),
            Tag::String(TeamColorId(color).name().to_owned()),
        ));
    }
    if !team.friendly_fire {
        entries.push(("AllowFriendlyFire".to_owned(), Tag::Byte(0)));
    }
    if !team.see_invisibles {
        entries.push(("SeeFriendlyInvisibles".to_owned(), Tag::Byte(0)));
    }
    for (key, value) in [
        ("MemberNamePrefix", &team.prefix),
        ("MemberNameSuffix", &team.suffix),
    ] {
        if !is_empty_component(value) {
            entries.push((key.to_owned(), value.tag().clone()));
        }
    }
    for (key, value, names) in [
        ("NameTagVisibility", team.visibility, &VISIBILITY),
        ("DeathMessageVisibility", team.death_messages, &VISIBILITY),
        ("CollisionRule", team.collision, &COLLISION),
    ] {
        if value != 0
            && let Some(name) = usize::try_from(value).ok().and_then(|i| names.get(i))
        {
            entries.push((key.to_owned(), Tag::String((*name).to_owned())));
        }
    }
    if !team.members.is_empty() {
        entries.push((
            "Players".to_owned(),
            Tag::List(team.members.iter().cloned().map(Tag::String).collect()),
        ));
    }
    Tag::Compound(entries)
}

fn read_team(tag: &Tag) -> Option<(Team, Vec<String>)> {
    let mut team = Team::new(string(tag, "Name")?);
    if let Some(display) = get(tag, "DisplayName") {
        team.display = component(display)?;
    }
    if let Some(color) = get(tag, "TeamColor") {
        let Tag::String(color) = color else {
            return None;
        };
        team.color = Some(TeamColorId::parse(color)?.0);
    }
    if let Some(value) = get(tag, "AllowFriendlyFire") {
        team.friendly_fire = boolean(value);
    }
    if let Some(value) = get(tag, "SeeFriendlyInvisibles") {
        team.see_invisibles = boolean(value);
    }
    if let Some(prefix) = get(tag, "MemberNamePrefix") {
        team.prefix = component(prefix)?;
    }
    if let Some(suffix) = get(tag, "MemberNameSuffix") {
        team.suffix = component(suffix)?;
    }
    team.visibility = enum_id(tag, "NameTagVisibility", &VISIBILITY)?;
    team.death_messages = enum_id(tag, "DeathMessageVisibility", &VISIBILITY)?;
    team.collision = enum_id(tag, "CollisionRule", &COLLISION)?;
    let mut players = Vec::new();
    match get(tag, "Players") {
        None => {}
        Some(Tag::List(entries)) => {
            for entry in entries {
                let Tag::String(player) = entry else {
                    return None;
                };
                players.push(player.clone());
            }
        }
        Some(_) => return None,
    }
    Some((team, players))
}

/// 缺省是 `always`（id 0）；写了认不出的名字整条作废。
///
/// Defaults to `always` (id 0); an unknown name voids the entry.
fn enum_id(tag: &Tag, key: &str, names: &[&str; 4]) -> Option<i32> {
    match get(tag, key) {
        None => Some(0),
        Some(Tag::String(name)) => names
            .iter()
            .position(|known| known == name)
            .and_then(|id| i32::try_from(id).ok()),
        Some(_) => None,
    }
}

/// 官方 `NumberFormatTypes.CODEC`：按 `type` 分派，`styled` 的样式字段平铺在同一层，
/// `fixed` 的组件在 `value`。
///
/// Vanilla `NumberFormatTypes.CODEC`: dispatched on `type`; `styled` flattens the style
/// fields into the same compound and `fixed` keeps its component in `value`.
fn number_format_tag(format: &NumberFormat) -> Tag {
    let kind = |name: &str| ("type".to_owned(), Tag::String(format!("minecraft:{name}")));
    match format {
        NumberFormat::Blank => Tag::Compound(vec![kind("blank")]),
        NumberFormat::Styled(style) => {
            let mut entries = vec![kind("styled")];
            if let Tag::Compound(fields) = style {
                entries.extend(fields.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
            Tag::Compound(entries)
        }
        NumberFormat::Fixed(value) => Tag::Compound(vec![
            kind("fixed"),
            ("value".to_owned(), value.tag().clone()),
        ]),
    }
}

fn read_number_format(tag: &Tag) -> Option<NumberFormat> {
    let Tag::Compound(entries) = tag else {
        return None;
    };
    let kind = string(tag, "type")?;
    match kind.strip_prefix("minecraft:").unwrap_or(kind) {
        "blank" => Some(NumberFormat::Blank),
        "styled" => Some(NumberFormat::Styled(Tag::Compound(
            entries
                .iter()
                .filter(|(key, _)| key != "type")
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        ))),
        "fixed" => component(get(tag, "value")?).map(NumberFormat::Fixed),
        _ => None,
    }
}

/// 官方 `ComponentSerialization.CODEC` 的三种写法：字符串、复合标签、列表（第一个是本体，
/// 其余接在后面当子组件）。
///
/// The three forms of vanilla `ComponentSerialization.CODEC`: a string, a compound, or a list
/// (the first element is the base and the rest are appended as siblings).
pub(super) fn component(tag: &Tag) -> Option<Component> {
    match tag {
        Tag::String(_) | Tag::Compound(_) => Some(Component::trusted(tag.clone())),
        Tag::List(entries) => {
            let (first, rest) = entries.split_first()?;
            let mut base = match first {
                Tag::String(_) | Tag::Compound(_) => Component::trusted(first.clone()),
                _ => return None,
            };
            for entry in rest {
                base = base.extra(component(entry)?);
            }
            Some(base)
        }
        _ => None,
    }
}

/// `CommonComponents.EMPTY`：空字符串、没有样式。
///
/// `CommonComponents.EMPTY`: an empty string with no style.
fn is_empty_component(component: &Component) -> bool {
    match component.tag() {
        Tag::String(text) => text.is_empty(),
        Tag::Compound(entries) => matches!(
            entries.as_slice(),
            [(key, Tag::String(text))] if key == "text" && text.is_empty()
        ),
        _ => false,
    }
}

pub(super) fn get<'a>(tag: &'a Tag, key: &str) -> Option<&'a Tag> {
    match tag {
        Tag::Compound(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

pub(super) fn string<'a>(tag: &'a Tag, key: &str) -> Option<&'a str> {
    match get(tag, key)? {
        Tag::String(value) => Some(value),
        _ => None,
    }
}

pub(super) fn list<'a>(tag: &'a Tag, key: &str) -> &'a [Tag] {
    match get(tag, key) {
        Some(Tag::List(entries)) => entries,
        _ => &[],
    }
}

/// `Codec.INT` 读任何数值标签再取 `intValue()`。
///
/// `Codec.INT` reads any numeric tag and takes `intValue()`.
pub(super) fn int(tag: &Tag) -> Option<i32> {
    Some(match tag {
        Tag::Byte(v) => i32::from(*v),
        Tag::Short(v) => i32::from(*v),
        Tag::Int(v) => *v,
        Tag::Long(v) => *v as i32,
        Tag::Float(v) => *v as i32,
        Tag::Double(v) => *v as i32,
        _ => return None,
    })
}

/// `Codec.BOOL` 从 NBT 读：`byteValue() != 0`。
///
/// `Codec.BOOL` from NBT: `byteValue() != 0`.
pub(super) fn boolean(tag: &Tag) -> bool {
    int(tag).is_some_and(|value| value as i8 != 0)
}

/// 一份各种字段都不是缺省值的计分板：单元测试和 `mc-bamboo-vanilla saved-data` 对拍共用。
///
/// A board with non-default values in every kind of field, shared by the unit tests and
/// the `mc-bamboo-vanilla saved-data` comparison.
#[cfg(any(test, feature = "oracle-samples"))]
pub(crate) fn sample() -> Scoreboard {
    let mut board = Scoreboard::default();
    board.add_objective("kills", "dummy", false, false, Component::text("Kills"));
    board.add_objective(
        "hp",
        "health",
        true,
        true,
        Component::text("HP").color(mc_bamboo_protocol::text::Color::Red),
    );
    if let Some(objective) = std::sync::Arc::make_mut(&mut board.objectives)
        .iter_mut()
        .find(|o| o.name == "kills")
    {
        objective.format = Some(NumberFormat::Fixed(Component::text("x")));
    }
    board.scores.get_or_insert("Kitten").insert(
        "kills".to_owned(),
        Score {
            value: 7,
            locked: true,
            display: None,
            format: None,
        },
    );
    board.scores.get_or_insert("Mochi").insert(
        "kills".to_owned(),
        Score {
            value: 0,
            locked: false,
            display: Some(Component::text("M")),
            format: Some(NumberFormat::Blank),
        },
    );
    std::sync::Arc::make_mut(&mut board.display)[1] = Some("kills".to_owned());
    std::sync::Arc::make_mut(&mut board.tracked).insert("kills".to_owned());
    let mut red = Team::new("red");
    red.color = Some(12);
    red.friendly_fire = false;
    red.collision = 3;
    red.prefix = Component::text("[R] ");
    std::sync::Arc::make_mut(&mut board.teams).push(red);
    board.join_loaded("Kitten", "red");
    std::sync::Arc::make_mut(&mut board.teams).push(Team::new("plain"));
    board
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 写出来的字段名和缺省值省略照官方 codec；读回来和原来一样，显示中的目标在跟踪，
    /// 队伍成员表也接回。
    ///
    /// Field names and default omission follow the vanilla codec; reading back restores the
    /// board, displayed objectives are tracked and team membership is rebuilt.
    #[test]
    fn scoreboard_round_trips_through_the_saved_data_codec() {
        let board = sample();
        let tag = board.to_saved_tag();
        let objectives = list(&tag, "Objectives");
        assert_eq!(
            objectives[0],
            Tag::Compound(vec![
                ("Name".to_owned(), Tag::String("kills".to_owned())),
                ("DisplayName".to_owned(), Tag::String("Kills".to_owned())),
                (
                    "format".to_owned(),
                    Tag::Compound(vec![
                        ("type".to_owned(), Tag::String("minecraft:fixed".to_owned())),
                        ("value".to_owned(), Tag::String("x".to_owned())),
                    ])
                ),
            ])
        );
        assert_eq!(string(&objectives[1], "CriteriaName"), Some("health"));
        assert_eq!(string(&objectives[1], "RenderType"), Some("hearts"));
        let scores = list(&tag, "PlayerScores");
        assert_eq!(
            scores[0],
            Tag::Compound(vec![
                ("Name".to_owned(), Tag::String("Kitten".to_owned())),
                ("Objective".to_owned(), Tag::String("kills".to_owned())),
                ("Score".to_owned(), Tag::Int(7)),
                ("Locked".to_owned(), Tag::Byte(1)),
            ])
        );
        assert!(get(&scores[1], "Score").is_none() && get(&scores[1], "Locked").is_none());
        assert_eq!(
            get(&tag, "DisplaySlots"),
            Some(&Tag::Compound(vec![(
                "sidebar".to_owned(),
                Tag::String("kills".to_owned())
            )]))
        );
        let teams = list(&tag, "Teams");
        assert_eq!(string(&teams[0], "TeamColor"), Some("red"));
        assert_eq!(get(&teams[0], "AllowFriendlyFire"), Some(&Tag::Byte(0)));
        assert_eq!(string(&teams[0], "CollisionRule"), Some("pushOwnTeam"));
        assert!(get(&teams[0], "NameTagVisibility").is_none());
        assert_eq!(
            teams[1],
            Tag::Compound(vec![
                ("Name".to_owned(), Tag::String("plain".to_owned())),
                ("DisplayName".to_owned(), Tag::String("plain".to_owned())),
            ])
        );

        let restored = Scoreboard::from_saved_tag(&tag);
        assert_eq!(restored.objectives, board.objectives);
        assert_eq!(
            restored.scores.iter().collect::<Vec<_>>(),
            board.scores.iter().collect::<Vec<_>>()
        );
        assert_eq!(restored.display, board.display);
        assert_eq!(restored.tracked, board.tracked);
        assert_eq!(restored.teams, board.teams);
        assert_eq!(restored.membership, board.membership);
        assert_eq!(restored.to_saved_tag(), tag);
    }

    /// 读档容错：分数指向不存在的目标、认不出的准则、坏队伍都跳过，其余照收；显示位置
    /// 指向不存在的目标时那一格是空的。
    ///
    /// Lenient loading: scores of unknown objectives, unknown criteria and broken teams are
    /// skipped and the rest kept; a display slot naming an unknown objective stays empty.
    #[test]
    fn unreadable_entries_are_skipped() {
        let tag = Tag::Compound(vec![
            (
                "Objectives".to_owned(),
                Tag::List(vec![
                    Tag::Compound(vec![
                        ("Name".to_owned(), Tag::String("ok".to_owned())),
                        ("DisplayName".to_owned(), Tag::String("ok".to_owned())),
                    ]),
                    Tag::Compound(vec![
                        ("Name".to_owned(), Tag::String("bad".to_owned())),
                        ("CriteriaName".to_owned(), Tag::String("nope".to_owned())),
                        ("DisplayName".to_owned(), Tag::String("bad".to_owned())),
                    ]),
                ]),
            ),
            (
                "PlayerScores".to_owned(),
                Tag::List(vec![
                    Tag::Compound(vec![
                        ("Name".to_owned(), Tag::String("A".to_owned())),
                        ("Objective".to_owned(), Tag::String("ok".to_owned())),
                        ("Score".to_owned(), Tag::Short(3)),
                    ]),
                    Tag::Compound(vec![
                        ("Name".to_owned(), Tag::String("A".to_owned())),
                        ("Objective".to_owned(), Tag::String("bad".to_owned())),
                    ]),
                ]),
            ),
            (
                "DisplaySlots".to_owned(),
                Tag::Compound(vec![
                    ("list".to_owned(), Tag::String("ok".to_owned())),
                    ("sidebar".to_owned(), Tag::String("bad".to_owned())),
                ]),
            ),
            (
                "Teams".to_owned(),
                Tag::List(vec![Tag::Compound(vec![
                    ("Name".to_owned(), Tag::String("t".to_owned())),
                    (
                        "CollisionRule".to_owned(),
                        Tag::String("sometimes".to_owned()),
                    ),
                ])]),
            ),
        ]);
        let board = Scoreboard::from_saved_tag(&tag);
        assert!(board.objective_exists("ok") && !board.objective_exists("bad"));
        assert_eq!(board.score_value("A", "ok"), Some(3));
        assert_eq!(board.score_value("A", "bad"), None);
        assert_eq!(board.display_at(0), Some("ok"));
        assert_eq!(board.display_at(1), None);
        assert!(!board.team_exists("t"));
    }
}
