//! 选择器选出来的记分板名字。
//!
//! 官方 `ScoreHolderArgument` 的选择器选的是所有实体：玩家的记分板名字是玩家名，
//! 别的实体是 UUID 字符串（`Entity.getScoreboardName`）。
//!
//! Score holder names picked by a selector. The selector of official
//! `ScoreHolderArgument` selects every entity: a player's scoreboard name is the player
//! name, any other entity's is its UUID string (`Entity.getScoreboardName`).

use std::{borrow::Cow, sync::Arc};

use mc_bamboo_blocks::{archive, entity::EntityPublic};
use mc_bamboo_protocol::text::Component;
use uuid::Uuid;

use crate::{
    command::{
        command_world::Dims,
        select::{Sight, Target},
    },
    inbound::PlayerId,
    region::Region,
};

/// 一个非玩家实体的记分板名字。生物有自己存盘的 UUID，其余实体按实体号导出。
///
/// The scoreboard name of a non-player entity. Mobs carry their saved UUID; other
/// entities derive one from the entity id.
pub(crate) fn entity_holder(public: &EntityPublic) -> String {
    Uuid::from_bytes(archive::entity::public_uuid(public)).to_string()
}

/// 一名在线玩家。 / A player online.
#[derive(Debug, Clone)]
pub(super) struct Online {
    id: PlayerId,
    uuid: Uuid,
    name: String,
}

impl super::Scoreboard {
    pub(crate) fn player_joined(&mut self, id: PlayerId, uuid: Uuid, name: &str) {
        let name = name.to_owned();
        Arc::make_mut(&mut self.online).push(Online { id, uuid, name });
    }

    pub(crate) fn player_left(&mut self, id: PlayerId) {
        Arc::make_mut(&mut self.online).retain(|player| player.id != id);
    }
}

/// 手写的名字是谁（官方 `ScoreHolderArgument`）：`PlayerList.getPlayerByName` 不分大小写，在线就是
/// 那名玩家；写 UUID 也找得到他。`#` 开头的、找不到的照写的来。插件从名单里隐掉的人，敲命令的看
/// 不见就找不到。
///
/// Whom a typed name means (official `ScoreHolderArgument`): `PlayerList.getPlayerByName` ignores
/// case and gives the player online, and a UUID finds them too. A name starting with `#`, or one
/// nobody has, stays as typed. Someone a plugin hid from lists is only found by those who see them.
pub(crate) fn typed_holder<'a>(
    world: &impl Dims,
    board: &super::Scoreboard,
    source: PlayerId,
    text: &'a str,
) -> Cow<'a, str> {
    if text.starts_with('#') {
        return Cow::Borrowed(text);
    }
    let uuid = (text.len() == 36)
        .then(|| Uuid::parse_str(text).ok())
        .flatten();
    let found = board.online.iter().find(|player| match uuid {
        Some(uuid) => player.uuid == uuid,
        None => player.name.eq_ignore_ascii_case(text),
    });
    match found {
        Some(player)
            if player.name != text
                && Sight::of(world, source).finds(world, player.id, &player.uuid) =>
        {
            Cow::Owned(player.name.clone())
        }
        _ => Cow::Borrowed(text),
    }
}

/// 把选中的目标换成记分板名字，顺序不变。
///
/// Turn the selected targets into scoreboard names, keeping their order.
pub(crate) fn holder_names(region: &Region, targets: &[Target]) -> Vec<String> {
    targets
        .iter()
        .filter_map(|target| match target {
            Target::Player(id) => region.players.get(id).map(|player| player.name.clone()),
            Target::World(uid) => region.entities.public_at(*uid).map(entity_holder),
        })
        .collect()
}

/// 选择器选出来的持有者的显示名（官方 `ScoreHolder.getDisplayName`），分数打开「显示自动更新」时
/// 用：实体是它的 `Entity.getDisplayName()`，看得到的岛上都没有它时返回 `None`，不把 UUID 当名字。
///
/// The display name of a holder picked by a selector (official `ScoreHolder.getDisplayName`), for
/// scores with display auto-update: an entity's `Entity.getDisplayName()`, or `None` rather than
/// the bare UUID when no island in sight has it.
pub(crate) fn holder_display(
    world: &impl Dims,
    board: &super::Scoreboard,
    holder: &str,
) -> Option<Component> {
    match Uuid::parse_str(holder) {
        Ok(uuid) => Some(crate::vehicle_display_name::entity(
            board,
            entity_of(world, uuid)?,
        )),
        Err(_) => Some(board.format_player_name(holder)),
    }
}

fn entity_of(world: &impl Dims, uuid: Uuid) -> Option<&EntityPublic> {
    world.all_grounds().find_map(|region| {
        let uid = region.entities.uid_by_uuid(uuid.as_bytes())?;
        region.entities.public_at(uid)
    })
}

/// 反馈里的名字（官方 `ScoreHolder.getFeedbackDisplayName`）：在线玩家和找得到的实体是显示名，
/// 悬停换成计分板里的名字（实体是 UUID）；别的名字原样写。选择器选到的和直接写名字、UUID 的都一样，
/// 官方 `ScoreHolderArgument` 照名字找回了玩家和实体。
///
/// The name shown in feedback (official `ScoreHolder.getFeedbackDisplayName`): the display name
/// of an online player or an entity that is found, hovering to its scoreboard name (an entity's
/// UUID); any other name as it is. Selected or typed makes no difference: official
/// `ScoreHolderArgument` looks typed names and UUIDs up as well.
///
/// 插件从名单里隐掉的人，`source` 看不见就和不在线的名字一样写，不让他猜出人在。
///
/// Someone a plugin hid from lists reads like a name that is offline to a `source` who does not
/// see them, giving nothing away.
pub(crate) fn feedback_name(
    world: &impl Dims,
    board: &super::Scoreboard,
    source: PlayerId,
    holder: &str,
) -> Component {
    if crate::command::feedback::is_unread() {
        return Component::text("");
    }
    let sight = Sight::of(world, source);
    let display = match Uuid::parse_str(holder) {
        Ok(uuid) => {
            entity_of(world, uuid).map(|public| crate::vehicle_display_name::entity(board, public))
        }
        Err(_) => world
            .shares()
            .flat_map(|region| region.players.values())
            .find(|player| player.name == holder && sight.sees(player))
            .map(|player| {
                crate::player_death::player_display_name(board, holder, *player.uuid.as_bytes())
            }),
    };
    match display {
        Some(display) => display.hover_show_text(Component::text(holder)),
        None => Component::text(holder),
    }
}
