//! 选择器选出来的记分板名字。
//!
//! 官方 `ScoreHolderArgument` 的选择器选的是所有实体：玩家的记分板名字是玩家名，
//! 别的实体是 UUID 字符串（`Entity.getScoreboardName`）。
//!
//! Score holder names picked by a selector. The selector of official
//! `ScoreHolderArgument` selects every entity: a player's scoreboard name is the player
//! name, any other entity's is its UUID string (`Entity.getScoreboardName`).

use mc_bamboo_blocks::{
    archive,
    entity::{EntityPublic, KindPublic},
};
use mc_bamboo_protocol::text::Component;
use uuid::Uuid;

use crate::{
    command::{command_world::Dims, select::Target},
    region::Region,
};

/// 一个非玩家实体的记分板名字。生物有自己存盘的 UUID，其余实体按实体号导出。
///
/// The scoreboard name of a non-player entity. Mobs carry their saved UUID; other
/// entities derive one from the entity id.
pub(crate) fn entity_holder(public: &EntityPublic) -> String {
    Uuid::from_bytes(archive::entity::public_uuid(public)).to_string()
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

/// 一个 UUID 形式的记分板名字对应的实体的显示名：自定义名，没有就是实体类型的翻译键。
/// 看得到的岛上都没有这只实体时返回 `None`，调用方按纯名字显示。
///
/// The display name of the entity behind a UUID-shaped scoreboard name: its custom name,
/// or the entity type's translation key. `None` when no island in sight has such an entity;
/// the caller then shows the bare name.
pub(crate) fn entity_display(world: &impl Dims, holder: &str) -> Option<Component> {
    let public = entity_of(world, Uuid::parse_str(holder).ok()?)?;
    if let KindPublic::Mob(mob) = &public.kind
        && let Some(tag) = &mob.custom_name
    {
        return Some(Component::trusted(tag.clone()));
    }
    let name = mc_bamboo_data::registries::entity_type::NAMES
        .get(usize::try_from(public.kind.entity_type()).ok()?)?;
    Some(Component::translate(
        name.replace("minecraft:", "entity.minecraft."),
        [],
    ))
}
