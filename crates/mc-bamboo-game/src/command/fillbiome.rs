//! `/fillbiome` 改写区块存储的 quart 群系，并通知追踪玩家。
//!
//! `/fillbiome` edits a chunk's stored quart biomes and notifies tracking players.

use mc_bamboo_command::{ArgumentType, ParsedCommand, Value, permission};
use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_protocol::{
    frame::MAX_FRAME_LEN,
    packet::play::{ChunkBiomeData, ChunksBiomes},
    text::Component,
};

use crate::{chunk_encoding, inbound::PlayerId, region::Region};

use super::{
    GlobalPort,
    blocks::{block_position, loaded_block, required_block_pos},
    catalog::Builder,
    feedback::{self, CommandFail, fail},
    source,
};
use crate::command::CommandWorld;

const BIOME_REGISTRY: &str = "minecraft:worldgen/biome";

/// 注册 `/fillbiome` 和可选的替换过滤。
///
/// Register `/fillbiome` and its optional replacement filter.
pub(super) fn register(builder: &mut Builder, root: usize) {
    let fill = builder.literal(root, "fillbiome", permission::GAMEMASTERS);
    let from = builder.argument(fill, "from", ArgumentType::BlockPos, 0);
    let to = builder.argument(from, "to", ArgumentType::BlockPos, 0);
    let biome = builder.argument(
        to,
        "biome",
        ArgumentType::Resource {
            registry: BIOME_REGISTRY,
        },
        0,
    );
    builder.run_island(biome, fill_biomes);
    let replace = builder.literal(biome, "replace", 0);
    let filter = builder.argument(
        replace,
        "filter",
        ArgumentType::ResourceOrTag {
            registry: BIOME_REGISTRY,
        },
        0,
    );
    builder.run_island(filter, fill_biomes);
}

fn fill_biomes(
    _: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let source = source::of(region, id);
    let corner = |name| Ok(block_position(required_block_pos(parsed, name)?, source));
    let (from, to) = (corner("from")?, corner("to")?);
    region.stand_on(region.current(), from, to);
    let quart = |pos| {
        let pos = loaded_block(region, pos)?;
        Ok(BlockPos::new(pos.x & !3, pos.y & !3, pos.z & !3))
    };
    let (from, to) = (quart(from)?, quart(to)?);
    let min = BlockPos::new(from.x.min(to.x), from.y.min(to.y), from.z.min(to.z));
    let max = BlockPos::new(from.x.max(to.x), from.y.max(to.y), from.z.max(to.z));
    let volume = (i64::from(max.x - min.x) + 1)
        * (i64::from(max.y - min.y) + 1)
        * (i64::from(max.z - min.z) + 1);
    let limit = region.global.block_rules.max_block_modifications;
    if volume > i64::from(limit) {
        return Err(CommandFail {
            message: Component::translate_typed(
                "commands.fillbiome.toobig",
                [limit.into(), volume.into()],
            ),
            cursor: None,
        });
    }
    let biome = parsed
        .get("biome")
        .and_then(Value::as_str)
        .and_then(mc_bamboo_loot::biome_id)
        .ok_or_else(|| fail("command.failed"))? as u32;
    let filter = parsed.get("filter").and_then(Value::as_str);
    let data = region.global.data.clone();
    let tag = filter
        .and_then(|name| name.strip_prefix('#'))
        .and_then(|tag| data.tag_snapshot.find(BIOME_REGISTRY, tag));
    let filter_id = filter.and_then(mc_bamboo_loot::biome_id);

    let mut chunks = Vec::new();
    for z in (min.z >> 4)..=(max.z >> 4) {
        for x in (min.x >> 4)..=(max.x >> 4) {
            let chunk = ChunkPos::new(x, z);
            if !region.chunks.is_loaded(chunk) {
                return Err(fail("argument.pos.unloaded"));
            }
            chunks.push(chunk);
        }
    }
    let mut count = 0;
    chunks.retain(|&chunk| {
        let changed = region.chunks.resolve_biomes(chunk, |pos, old| {
            if (min.x..=max.x).contains(&pos.x)
                && (min.y..=max.y).contains(&pos.y)
                && (min.z..=max.z).contains(&pos.z)
                && (filter.is_none()
                    || filter_id == Some(old as i32)
                    || tag.is_some_and(|ids| ids.contains(&(old as i32))))
            {
                biome
            } else {
                old
            }
        });
        count += changed;
        changed > 0
    });

    if count == 0 {
        return Err(fail("commands.fillbiome.no_changes"));
    }
    resend_biomes(region, &chunks);
    feedback::set_result(count);
    feedback::success(
        region,
        id,
        Component::translate(
            "commands.fillbiome.success.count",
            [
                count.into(),
                min.x.into(),
                min.y.into(),
                min.z.into(),
                max.x.into(),
                max.y.into(),
                max.z.into(),
            ],
        ),
        true,
    );
    Ok(())
}

pub(crate) fn resend_biomes(region: &mut Region, chunks: &[ChunkPos]) {
    let data: Vec<_> = chunks
        .iter()
        .copied()
        .map(|pos| (pos, chunk_encoding::encode_biomes(region.chunks.chunk(pos))))
        .collect();
    for player in region.players.values() {
        let mut batch = Vec::new();
        let mut bytes = 8;
        for (pos, data) in &data {
            if !player.chunks.is_chunk_tracked(*pos) {
                continue;
            }
            let size = data.len() + 13;
            if bytes + size > MAX_FRAME_LEN {
                region
                    .links
                    .send(player.id, &ChunksBiomes { chunks: &batch });
                batch.clear();
                bytes = 8;
            }
            batch.push(ChunkBiomeData { pos: *pos, data });
            bytes += size;
        }
        if !batch.is_empty() {
            region
                .links
                .send(player.id, &ChunksBiomes { chunks: &batch });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{commands, console};
    use mc_bamboo_data::registries::biome::{DESERT, PLAINS};

    #[test]
    fn fill_across_negative_chunk_edge_updates_only_matching_cells() {
        let mut region = Region::new(2, 20, false);
        region.chunks = mc_bamboo_world::store::ChunkStore::flat();
        let mut global = crate::global::Global::default();
        let mut port = GlobalPort::Direct(&mut global);
        let command = commands()
            .graph
            .parse(
                "fillbiome 1 -57 1 -1 -59 -1 desert replace plains",
                permission::GAMEMASTERS,
            )
            .unwrap();
        fill_biomes(
            &mut port,
            &mut crate::command::CommandWorld::single(&mut region),
            console::SOURCE,
            &command,
        )
        .map_err(|error| error.message)
        .unwrap();

        assert_eq!(feedback::take_result(), Some(4));
        for x in [-4, 0] {
            for z in [-4, 0] {
                assert_eq!(
                    region.chunks.biome_at(BlockPos::new(x, -60, z)),
                    Some(DESERT as u32)
                );
                assert!(!region.chunks.is_pristine(BlockPos::new(x, -60, z).chunk()));
            }
        }
        assert_eq!(
            region.chunks.biome_at(BlockPos::new(4, -60, 0)),
            Some(PLAINS as u32)
        );
        assert_eq!(
            region.chunks.biome_at(BlockPos::new(0, -56, 0)),
            Some(PLAINS as u32)
        );
        let revision = region.chunks.revision(ChunkPos::new(0, 0));
        let error = fill_biomes(
            &mut port,
            &mut crate::command::CommandWorld::single(&mut region),
            console::SOURCE,
            &command,
        )
        .err()
        .unwrap();
        assert_eq!(
            error.message,
            Component::translate("commands.fillbiome.no_changes", [])
        );
        assert_eq!(region.chunks.revision(ChunkPos::new(0, 0)), revision);
    }
}
