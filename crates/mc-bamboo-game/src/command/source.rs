//! 命令来源（`CommandSourceStack`）：执行位置、朝向和它自己是哪一个实体。
//!
//! 官方 `ServerPlayer.createCommandSourceStack` 用玩家的脚底位置、朝向和玩家自己；
//! `MinecraftServer.createCommandSourceStack` 用出生方块的左下角、`ZERO` 朝向、没有实体。
//! Bamboo 只有主世界，所以维度恒为 `minecraft:overworld`。
//!
//! The command source (`CommandSourceStack`): its position, rotation and which
//! entity it is. A player source uses the player's feet, rotation and the player
//! itself; the server source uses the lower corner of the spawn block, a zero
//! rotation and no entity. Bamboo has only the overworld.

use std::cell::RefCell;

use mc_bamboo_command::{Coordinates, EntityAnchor, wrap_degrees};
use mc_bamboo_core::Vec3;

use crate::{
    command::{
        command_world::Dims,
        console,
        feedback::{CommandFail, fail},
    },
    inbound::PlayerId,
    region::Region,
};

/// 一条命令的执行者。
///
/// The executor of a command.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Source {
    pub position: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub anchor: EntityAnchor,
    pub eye_height: f64,
    /// `CommandSourceStack.getEntity()`：玩家有，服务器控制台没有。
    pub entity: Option<Entity>,
    /// 这个来源是不是从本岛上选出的实体来的：它自己就是一个实体，或者 `/execute` 的链按本岛
    /// 选出的实体分过叉（`as`、`at`、`positioned as`、`rotated as`、`facing entity`、`on`、
    /// `summon`）。多岛时只有这样的来源的全局写由每个岛各自留下，别的只留主岛那一份（见
    /// `exec::keeps_global`）。
    ///
    /// Whether this source comes from entities selected on this island: it is an entity
    /// itself, or an `/execute` chain forked over entities selected here (`as`, `at`,
    /// `positioned as`, `rotated as`, `facing entity`, `on`, `summon`). With several
    /// islands each island keeps the global writes of such sources; any other source's
    /// writes are kept by the primary island only (see `exec::keeps_global`).
    pub island_bound: bool,
    /// `CommandSourceStack.getLevel()` 和岛的维度不同时是那个维度（`/execute in` 换过）；
    /// `None` 就是这个岛的维度。
    ///
    /// `CommandSourceStack.getLevel()` when it differs from the island's
    /// dimension (changed by `/execute in`); `None` is the island's own.
    pub dim: Option<mc_bamboo_core::DimId>,
}

/// 执行者自己这个实体。玩家 ID 和非玩家实体 ID 都从 1 和 `FIRST_ENTITY_ID` 起，
/// 两个空间不重叠，所以按整数就能区分。
///
/// The executor's own entity. Player ids and non-player entity ids occupy
/// disjoint ranges, so the integer alone tells them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Entity {
    Player(PlayerId),
    World(mc_bamboo_blocks::entity::EntityUid),
}

/// 这个来源的权限等级。控制台固定 4，其余按玩家表。
///
/// The source's permission level. The console is fixed at 4; players use their table entry.
pub(crate) fn level(region: &impl Dims, id: PlayerId) -> u8 {
    if let Some(permission) = bound_permission(id) {
        permission
    } else if crate::base_command_block::tracks_output(id).is_some() {
        mc_bamboo_command::permission::GAMEMASTERS
    } else if console::is_console(id) {
        console::PERMISSION
    } else {
        region
            .holder(Entity::Player(id))
            .players
            .get(&id)
            .map(|player| player.permission_level)
            .unwrap_or(mc_bamboo_command::permission::ALL)
    }
}

thread_local! {
    /// `/execute` 每个分支临时替换的来源；动作查 `of` 时先读它。
    /// One temporary `/execute` context per source; `of` checks it first.
    static PERMISSION: std::cell::Cell<Option<(PlayerId, u8)>> = const { std::cell::Cell::new(None) };
    static OVERRIDES: RefCell<Vec<(PlayerId, Source)>> = const { RefCell::new(Vec::new()) };
}

/// 奖励来源的权限随调用帧传递。
/// The permission of a reward source follows its call frame.
pub(crate) fn bound_permission(id: PlayerId) -> Option<u8> {
    PERMISSION
        .get()
        .and_then(|(owner, level)| (owner == id).then_some(level))
}

pub(crate) fn with_permission<T>(
    id: PlayerId,
    permission: Option<u8>,
    work: impl FnOnce() -> T,
) -> T {
    let previous = PERMISSION.replace(permission.map(|level| (id, level)));
    let result = work();
    PERMISSION.set(previous);
    result
}

/// 在一次回调期间把来源换成新的位置/朝向/执行者。可嵌套。
pub(crate) fn with_override<T>(id: PlayerId, source: Source, f: impl FnOnce() -> T) -> T {
    OVERRIDES.with(|stack| stack.borrow_mut().push((id, source)));
    let result = f();
    OVERRIDES.with(|stack| {
        stack.borrow_mut().pop();
    });
    result
}

/// 按 ID 造一个来源。控制台的位置取岛上的全局出生点快照。
///
/// Build a source from its id. The console position comes from the island's
/// global spawn snapshot.
pub(crate) fn of(region: &impl Dims, id: PlayerId) -> Source {
    if let Some(overridden) = OVERRIDES.with(|stack| {
        stack
            .borrow()
            .iter()
            .rev()
            .find(|(key, _)| *key == id)
            .map(|(_, source)| *source)
    }) {
        return overridden;
    }
    original(region, id)
}

/// 从实体本身创建来源，奖励独立于触发它的命令来源。
/// Construct the source from the entity itself, independently of the triggering command.
pub(crate) fn original(region: &impl Dims, id: PlayerId) -> Source {
    if console::is_console(id) {
        let pos = region.here().global.spawn.pos;
        Source {
            position: Vec3::new(f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)),
            yaw: 0.0,
            pitch: 0.0,
            anchor: EntityAnchor::Feet,
            eye_height: 0.0,
            entity: None,
            island_bound: false,
            dim: None,
        }
    } else {
        let (position, yaw, pitch) = region
            .holder(Entity::Player(id))
            .players
            .get(&id)
            .map(|player| (player.position(), player.yaw, player.pitch))
            .unwrap_or((Vec3::default(), 0.0, 0.0));
        Source {
            position,
            yaw,
            pitch,
            anchor: EntityAnchor::Feet,
            eye_height: 0.0,
            entity: Some(Entity::Player(id)),
            island_bound: true,
            dim: None,
        }
    }
}

/// 官方 `CommandSourceStack.getEntityOrException`：没有实体时报 `ERROR_NOT_ENTITY`
/// （`permissions.requires.entity`；`permissions.requires.player` 是 `getPlayerOrException`
/// 的）。无参 `/kill`、`/tp <目的地>`、`/teammsg` 用它。
///
/// Official `CommandSourceStack.getEntityOrException`: `ERROR_NOT_ENTITY`
/// (`permissions.requires.entity`; `permissions.requires.player` belongs to
/// `getPlayerOrException`) when the source has no entity. Used by bare `/kill`,
/// `/tp <destination>` and `/teammsg`.
pub(crate) fn entity_or_exception(source: Source) -> Result<Entity, CommandFail> {
    source
        .entity
        .ok_or_else(|| fail("permissions.requires.entity"))
}

/// 世界坐标从脚底位置起算；只有局部坐标应用 `EntityAnchorArgument.Anchor`。
///
/// World coordinates start at the source position; only local coordinates apply the anchor.
pub(crate) fn position(coords: Coordinates, source: Source) -> Vec3 {
    let origin = if matches!(coords, Coordinates::Local { .. }) {
        source.anchor_position()
    } else {
        source.position
    };
    coords.position(origin, source.yaw, source.pitch)
}

impl Source {
    pub(super) fn anchor_position(self) -> Vec3 {
        let mut position = self.position;
        if self.anchor == EntityAnchor::Eyes {
            position.y += self.eye_height;
        }
        position
    }
}

/// 一串带 `~` 的相对旋转按来源的朝向解成绝对角度。
pub(crate) fn rotation(
    parsed: &mc_bamboo_command::ParsedCommand,
    name: &str,
    source: Source,
) -> Option<(f32, f32)> {
    let rotation = parsed.get(name)?.as_rotation()?;
    let (yaw, pitch) = rotation.resolve(source.yaw, source.pitch);
    Some((wrap_degrees(yaw), pitch.clamp(-90.0, 90.0)))
}

/// 官方 `Entity.getDisplayName()` 的纯文本近似：Bamboo 没有玩家队名和自定义名解析，
/// 玩家用名字，非玩家实体用注册表翻译键。
///
/// A plain-text approximation of official `Entity.getDisplayName()`: players use
/// their name and non-player entities use the registry translation key.
pub(crate) fn entity_name(region: &impl Dims, entity: Entity) -> Option<String> {
    let region = region.holder(entity);
    match entity {
        Entity::Player(id) => region.players.get(&id).map(|player| player.name.clone()),
        Entity::World(uid) => {
            let public = region.entities.public_at(uid)?;
            if let mc_bamboo_blocks::entity::KindPublic::Mob(mob) = &public.kind
                && let Some(mc_bamboo_nbt::Tag::String(text)) = &mob.custom_name
            {
                return Some(text.clone());
            }
            if let Some(mc_bamboo_nbt::Tag::String(text)) = decor_custom_name(&public.kind) {
                return Some(text.clone());
            }
            mc_bamboo_data::registries::entity_type::NAMES
                .get(public.kind.entity_type() as usize)
                .map(|name| name.strip_prefix("minecraft:").unwrap_or(name).to_owned())
        }
    }
}

/// 官方 `Entity.getDisplayName()` 拿来当翻译参数时的组件：玩家是名字，有自定义名字的生物
/// 是那个名字，其余是实体类型的翻译键（`entity.minecraft.<名字>`）。实体不在这个岛上时
/// 返回 `None`。
///
/// Official `Entity.getDisplayName()` as a translation argument: a player's name, a mob's
/// custom name, otherwise the entity type's translation key (`entity.minecraft.<name>`).
/// `None` when the entity is not on this island.
pub(crate) fn display_name(
    region: &impl Dims,
    entity: Entity,
) -> Option<mc_bamboo_protocol::text::Component> {
    use mc_bamboo_protocol::text::Component;
    let region = region.holder(entity);
    match entity {
        Entity::Player(id) => region
            .players
            .get(&id)
            .map(|player| Component::text(player.name.clone())),
        Entity::World(uid) => {
            let public = region.entities.public_at(uid)?;
            if let mc_bamboo_blocks::entity::KindPublic::Mob(mob) = &public.kind
                && let Some(tag) = &mob.custom_name
            {
                return Some(Component::trusted(tag.clone()));
            }
            if let Some(tag) = decor_custom_name(&public.kind) {
                return Some(Component::trusted(tag.clone()));
            }
            if let mc_bamboo_blocks::entity::KindPublic::Item { stack, .. } = &public.kind {
                return Some(crate::item_names::item_name(stack));
            }
            let key = mc_bamboo_data::registries::entity_type::NAMES
                .get(public.kind.entity_type() as usize)
                .map(|name| name.replace("minecraft:", "entity.minecraft."))
                .unwrap_or_else(|| "entity.minecraft.cow".to_owned());
            Some(Component::translate(key, []))
        }
    }
}

/// 官方 `Entity.getDisplayName()` 全套：队伍颜色和前后缀、悬停信息、点击和插入文本。消息、文本里的
/// 选择器和发言人用它；实体在哪个岛上都找得到，哪里都没有时是 `None`。
///
/// The whole of official `Entity.getDisplayName()`: team colour, prefix and suffix, hover data,
/// click and insertion. Used for selectors in messages and text and for speakers; finds the
/// entity on any island and is `None` when it is nowhere.
pub(crate) fn full_name(
    world: &impl Dims,
    board: &crate::scoreboard::Scoreboard,
    entity: Entity,
) -> Option<mc_bamboo_protocol::text::Component> {
    let region = world.holder(entity);
    Some(match entity {
        Entity::Player(id) => {
            let player = region.players.get(&id)?;
            crate::player_death::player_display_name(board, &player.name, *player.uuid.as_bytes())
        }
        Entity::World(uid) => {
            crate::vehicle_display_name::entity(board, region.entities.public_at(uid)?)
        }
    })
}

/// 官方 `CommandSourceStack.getDisplayName()`：来源实体的显示名（`execute as` 换过就是换上的
/// 那个），没有实体时是命令方块或者控制台自己的名字。
///
/// Official `CommandSourceStack.getDisplayName()`: the display name of the source entity (the one
/// `execute as` put there), or the command block's or console's own name without one.
pub(crate) fn speaker(world: &impl Dims, id: PlayerId) -> mc_bamboo_protocol::text::Component {
    use mc_bamboo_protocol::text::Component;
    let here = world.here();
    match of(world, id).entity {
        Some(entity) => full_name(world, &here.global.scoreboard, entity),
        None if crate::base_command_block::tracks_output(id).is_some() => {
            Some(crate::base_command_block::display_name(here, id))
        }
        None => Some(Component::text(console::name(id))),
    }
    .unwrap_or_else(|| Component::text(""))
}

/// 装饰实体和坐垫的自定义名。
///
/// The custom name of a decor entity or cushion.
fn decor_custom_name(kind: &mc_bamboo_blocks::entity::KindPublic) -> Option<&mc_bamboo_nbt::Tag> {
    match kind {
        mc_bamboo_blocks::entity::KindPublic::Decor(data) => data.base.custom_name.as_ref(),
        mc_bamboo_blocks::entity::KindPublic::Cushion(cushion) => cushion.base.custom_name.as_ref(),
        _ => None,
    }
}

/// 官方 `CommandSourceStack.getPosition`：控制台用出生点，玩家用脚底。
pub(crate) fn position_of(region: &Region, id: PlayerId) -> Vec3 {
    of(region, id).position
}

/// 取坐标参数；没有这个参数时用 `default`。解析错误按 `command.failed`。
pub(crate) fn coordinates(
    parsed: &mc_bamboo_command::ParsedCommand,
    name: &str,
    source: Source,
    default: Vec3,
) -> Result<Vec3, CommandFail> {
    let Some(value) = parsed.get(name) else {
        return Ok(default);
    };
    let coords = value.as_vec3().ok_or_else(|| fail("command.failed"))?;
    Ok(position(coords, source))
}
