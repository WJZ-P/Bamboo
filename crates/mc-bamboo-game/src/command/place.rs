//! `/place` 在实时世界中运行世界生成的放置逻辑。
//!
//! `/place` runs world-generation placement against the live level.

mod feature;
mod snapshot;
mod structure;
mod template;
pub(crate) use structure::{place_jigsaw_pieces, plan_jigsaw};
pub(crate) use template::{Placement, place_loaded};

use mc_bamboo_blocks::block_hooks::Cause;
use mc_bamboo_blocks::{
    BlockState, World,
    world::{UPDATE_CLIENTS, UPDATE_SKIP_ALL_SIDEEFFECTS},
};
use mc_bamboo_command::{ParsedCommand, Value, permission};
use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_protocol::text::{Component, TranslateArg};

use crate::{inbound::PlayerId, interaction, region::Region};

use super::{
    GlobalPort,
    blocks::{block_position, loaded_block},
    catalog::Builder,
    feedback::{self, CommandFail, fail},
    source,
};

/// 注册 `/place` 的放置分支。
///
/// Register the placement branches of `/place`.
pub(super) fn register(builder: &mut Builder, root: usize) {
    let place = builder.literal(root, "place", permission::GAMEMASTERS);
    feature::register(builder, place);
    structure::register(builder, place);
    template::register(builder, place);
}

fn position(
    region: &Region,
    id: PlayerId,
    parsed: &ParsedCommand,
    argument: &str,
) -> Result<BlockPos, CommandFail> {
    let source = source::of(region, id);
    match parsed.get(argument).and_then(Value::as_block_pos) {
        Some(coords) => loaded_block(region, block_position(coords, source)),
        None => Ok(BlockPos::containing(source.position)),
    }
}

fn argument<'a>(parsed: &'a ParsedCommand, name: &str) -> Result<&'a str, CommandFail> {
    parsed
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))
}

fn check_loaded(region: &Region, from: ChunkPos, to: ChunkPos) -> Result<(), CommandFail> {
    for z in from.z.min(to.z)..=from.z.max(to.z) {
        for x in from.x.min(to.x)..=from.x.max(to.x) {
            if !region.chunks.is_loaded(ChunkPos::new(x, z)) {
                return Err(fail("argument.pos.unloaded"));
            }
        }
    }
    Ok(())
}

fn report(region: &mut Region, id: PlayerId, key: &str, name: Option<&str>, pos: BlockPos) {
    let args =
        name.map(TranslateArg::from)
            .into_iter()
            .chain([pos.x.into(), pos.y.into(), pos.z.into()]);
    feedback::success(region, id, Component::translate_typed(key, args), true);
    feedback::set_result(1);
}

fn write_block(
    region: &mut Region,
    source: PlayerId,
    pos: BlockPos,
    state: u32,
    flags: u32,
) -> bool {
    let (placed, effects) = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        let placed = world.causing(Cause::Command, |world| {
            world.set_block(pos, BlockState(state), flags)
        });
        (placed, world.into_effects())
    };
    interaction::send_effects(region, Some(source), &effects);
    placed
}
