//! `/summon`：官方 `SummonCommand`，支持已建模的生物和非生物实体。
//!
//! `/summon`, vanilla `SummonCommand`, for modeled mobs and non-mob entities.

use mc_bamboo_blocks::{
    World,
    entity::{
        hooks::SpawnReason,
        mob::spawn::{SummonError, prepare_summon},
    },
};
use mc_bamboo_command::ParsedCommand;
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::text::{Component, TranslateArg};

use crate::command::{CommandWorld, command_world::Dims};
use crate::{
    command::{
        feedback::{self, CommandFail, fail},
        source,
    },
    global_port::GlobalPort,
    inbound::PlayerId,
    interaction,
    region::Region,
};

/// 补全的名字，客户端自己按实体类型注册表算（官方 `SuggestionProviders.SUMMONABLE_ENTITIES`）。
pub(crate) const SUGGESTION: &str = "minecraft:summonable_entities";

/// 服务端这边的补全：全部实体类型（客户端用自己的那份过滤可召唤的）。
pub(crate) fn suggest_entities(
    _arguments: &[(String, mc_bamboo_command::Value)],
    lower: &str,
    out: &mut Vec<String>,
) {
    for name in mc_bamboo_data::registries::entity_type::NAMES {
        mc_bamboo_command::argument::suggest_identifier(name, lower, out);
    }
}

/// `/summon <entity>`：在执行者的位置，跑 `finalizeSpawn`。
pub(crate) fn summon_here(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    summon(region, id, parsed, false)
}

/// `/summon <entity> <pos>`：跑 `finalizeSpawn`。
pub(crate) fn summon_at(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    summon(region, id, parsed, false)
}

/// `/summon <entity> <pos> <nbt>`：不跑 `finalizeSpawn`。
pub(crate) fn summon_with_nbt(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    summon(region, id, parsed, true)
}

fn summon(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    with_nbt: bool,
) -> Result<(), CommandFail> {
    let entity = parsed
        .get("entity")
        .and_then(|value| value.as_str())
        .ok_or_else(|| fail("command.failed"))?;
    let command_source = source::of(region, id);
    let position = source::coordinates(parsed, "pos", command_source, command_source.position)?;
    let nbt = if with_nbt {
        Some(
            parsed
                .get("nbt")
                .and_then(|value| value.as_nbt())
                .ok_or_else(|| fail("command.failed"))?,
        )
    } else {
        None
    };
    let (uid, uuid) = create(region, id, entity, position, nbt)?;
    let display = region
        .entities
        .public_at(uid)
        .map(|p| crate::vehicle_display_name::entity(&region.global.scoreboard, p))
        .unwrap_or_else(|| {
            crate::vehicle_display_name::styled_with_uuid(
                &region.global.scoreboard,
                uuid::Uuid::from_bytes(uuid),
                entity,
                Component::translate("block.minecraft.air", []),
            )
        });
    feedback::success(
        region,
        id,
        Component::translate("commands.summon.success", [TranslateArg::from(display)]),
        true,
    );
    Ok(())
}

fn create(
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    entity: &str,
    position: Vec3,
    nbt: Option<&Tag>,
) -> Result<(i32, [u8; 16]), CommandFail> {
    summon_tree(world, Some(id), entity, position, nbt, SpawnReason::Command).map_err(|error| {
        match error {
            SummonError::Peaceful => fail("commands.summon.failed.peaceful"),
            SummonError::InvalidPosition => fail("commands.summon.invalidPosition"),
            SummonError::Failed(_) => fail("commands.summon.failed"),
            SummonError::DuplicateUuid => fail("commands.summon.failed.uuid"),
        }
    })
}

/// 命令和插件共用：构造整棵树、查 UUID、解析展示文字、加入世界。
/// Shared by the command and plugins: build the tree, check UUIDs, resolve display text, add it.
pub(crate) fn summon_tree(
    world: &mut CommandWorld<'_>,
    sender: Option<PlayerId>,
    entity: &str,
    position: Vec3,
    nbt: Option<&Tag>,
    reason: SpawnReason,
) -> Result<(i32, [u8; 16]), SummonError> {
    let dim = world.current();
    world.stand_to_place(dim, BlockPos::containing(position));
    let region: &mut Region = world;
    let (result, effects) = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        let result = prepare_summon(&mut world, entity, position, nbt);
        (result, world.into_effects())
    };
    interaction::send_effects(region, sender, &effects);
    let mut tree = result?;
    tree.resolve_displays(|row| {
        super::text::display::resolve(&*world, row, Tag::String(String::new()), dim, |pos| {
            super::data_source::block_entity_tag(world.ground(dim, pos), pos).ok()
        });
    });
    let region: &mut Region = world;
    let (mut level, ticks) = region.block_level();
    let mut world = World::new(&mut level, ticks);
    let uuid = tree.root_uuid();
    let uid = tree.add_with_reason(&mut world, reason);
    let effects = world.into_effects();
    interaction::send_effects(region, sender, &effects);
    Ok((uid?, uuid))
}

/// `SummonCommand.createEntity(..., true)`：生成并返回实体，不发命令成功反馈。
///
/// `SummonCommand.createEntity(..., true)`: spawn and return the entity without command feedback.
pub(crate) fn spawn_for_execute(
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    entity_type: &str,
    position: Vec3,
) -> Result<i32, CommandFail> {
    create(region, source, entity_type, position, None).map(|(uid, _)| uid)
}
