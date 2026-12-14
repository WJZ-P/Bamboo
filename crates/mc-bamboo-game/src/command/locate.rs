//! 定位结构、生成器群系和兴趣点。
//!
//! Locates structures, generator biomes and points of interest.

use std::time::Instant;

use mc_bamboo_command::{ArgumentType, ParsedCommand, Value, permission};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::poi::POI_TYPES;
use mc_bamboo_protocol::text::{Color, Component};

use super::{
    GlobalPort, IslandFn,
    catalog::Builder,
    feedback::{self, CommandFail, fail, fail_with},
    source,
};
use crate::command::CommandWorld;
use crate::{inbound::PlayerId, region::Region, worldgen, worldgen_structures};

const BIOME_REGISTRY: &str = "minecraft:worldgen/biome";
const POI_REGISTRY: &str = "minecraft:point_of_interest_type";
const STRUCTURE_REGISTRY: &str = "minecraft:worldgen/structure";

/// 注册 `/locate` 的三个查找分支。
///
/// Register the three `/locate` searches.
pub(super) fn register(builder: &mut Builder, root: usize) {
    let locate = builder.literal(root, "locate", permission::GAMEMASTERS);
    for (name, registry, action) in [
        ("structure", STRUCTURE_REGISTRY, structure as IslandFn),
        ("biome", BIOME_REGISTRY, biome),
        ("poi", POI_REGISTRY, poi),
    ] {
        let branch = builder.literal(locate, name, 0);
        let kind = if name == "structure" {
            ArgumentType::ResourceOrTagKey { registry }
        } else {
            ArgumentType::ResourceOrTag { registry }
        };
        let arg = builder.argument(branch, name, kind, 0);
        builder.run_island(arg, action);
    }
}

fn argument<'a>(parsed: &'a ParsedCommand, name: &str) -> Result<&'a str, CommandFail> {
    parsed
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))
}

fn structure(
    _: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let wanted = argument(parsed, "structure")?;
    let invalid = || fail_with("commands.locate.structure.invalid", [wanted.into()]);
    let structures = region
        .global
        .world_gen
        .worldgen()
        .ok()
        .and_then(|data| data.raw().get("structure"))
        .ok_or_else(invalid)?;
    let destination = mc_bamboo_data::expand_structure_map_destination(wanted)
        .filter(|names| names.iter().all(|name| structures.get(name).is_some()))
        .ok_or_else(invalid)?;
    let origin = BlockPos::containing(source::of(region, source).position);
    let started = Instant::now();
    let (pos, found) = worldgen_structures::locate_structure(
        &region.global.world_gen,
        &destination,
        origin,
        100,
        |chunk| {
            region
                .chunks
                .is_loaded(chunk)
                .then(|| region.chunks.chunk(chunk).archive().structures.as_ref())
        },
    )
    .ok_or_else(|| fail_with("commands.locate.structure.not_found", [wanted.into()]))?;
    show_result(
        region,
        source,
        "commands.locate.structure.success",
        (wanted, &found),
        origin,
        pos,
        false,
        started,
    );
    Ok(())
}

fn biome(
    _: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let wanted = argument(parsed, "biome")?;
    let data = region.global.data.clone();
    let tag = wanted
        .strip_prefix('#')
        .and_then(|tag| data.tag_snapshot.find(BIOME_REGISTRY, tag));
    let id = mc_bamboo_loot::biome_id(wanted);
    let matches = |biome| id == Some(biome) || tag.is_some_and(|ids| ids.contains(&biome));
    let origin = BlockPos::containing(source::of(region, source).position);
    let config = &region.global.world_gen;
    let started = Instant::now();
    let result = if config.level_type.is_flat() {
        matches(config.flat.biome as i32).then(|| {
            let height = region.chunks.height();
            let min_y = height.min_y() + 1;
            let max_y = height.top_y();
            let pos = BlockPos::new(origin.x, origin.y.clamp(min_y, max_y), origin.z);
            (pos, config.flat.biome)
        })
    } else {
        worldgen::with_generator(config, |generator| {
            Ok(generator
                .find_closest_biome_3d((origin.x, origin.y, origin.z), |id| matches(id as i32))
                .map(|((x, y, z), id)| (BlockPos::new(x, y, z), id)))
        })
        .map_err(|_| fail("command.failed"))?
    };
    let (pos, found) = result
        .and_then(|(pos, id)| {
            mc_bamboo_data::keyed::key(BIOME_REGISTRY, id as i32).map(|name| (pos, name))
        })
        .ok_or_else(|| fail_with("commands.locate.biome.not_found", [wanted.into()]))?;
    show_result(
        region,
        source,
        "commands.locate.biome.success",
        (wanted, found.as_ref()),
        origin,
        pos,
        true,
        started,
    );
    Ok(())
}

fn poi(
    _: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let wanted = argument(parsed, "poi")?;
    let data = region.global.data.clone();
    let tag = wanted
        .strip_prefix('#')
        .and_then(|tag| data.tag_snapshot.find(POI_REGISTRY, tag));
    let kind = mc_bamboo_data::poi::poi_type_id(wanted);
    let matches = |id| kind == Some(id) || tag.is_some_and(|ids| ids.contains(&i32::from(id)));
    let origin = BlockPos::containing(source::of(region, source).position);
    let started = Instant::now();
    let (kind, pos) = closest_poi(region, origin, matches)
        .ok_or_else(|| fail_with("commands.locate.poi.not_found", [wanted.into()]))?;
    let found = format!("minecraft:{}", POI_TYPES[usize::from(kind)].name);
    show_result(
        region,
        source,
        "commands.locate.poi.success",
        (wanted, &found),
        origin,
        pos,
        false,
        started,
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn show_result(
    region: &mut Region,
    source: PlayerId,
    key: &str,
    (wanted, found): (&str, &str),
    origin: BlockPos,
    pos: BlockPos,
    show_y: bool,
    started: Instant,
) {
    let elapsed = started.elapsed();
    let name = if wanted.starts_with('#') {
        format!("{wanted} ({found})")
    } else {
        wanted.to_owned()
    };
    let distance = distance(origin, pos, show_y);
    let y = if show_y {
        pos.y.to_string()
    } else {
        "~".into()
    };
    let coords = Component::translate_typed(
        "chat.coordinates",
        [pos.x.into(), y.as_str().into(), pos.z.into()],
    );
    let coords = Component::translate_typed("chat.square_brackets", [coords.into()])
        .color(Color::Green)
        .suggest_command(&format!("/tp @s {} {y} {}", pos.x, pos.z))
        .hover_show_text(Component::translate_typed("chat.coordinates.tooltip", []));
    feedback::success(
        region,
        source,
        Component::translate_typed(key, [name.as_str().into(), coords.into(), distance.into()]),
        false,
    );
    tracing::info!("Locating element {name} took {} ms", elapsed.as_millis());
    feedback::set_result(distance);
}

fn distance(origin: BlockPos, pos: BlockPos, show_y: bool) -> i32 {
    let dx = pos.x.wrapping_sub(origin.x);
    let dz = pos.z.wrapping_sub(origin.z);
    let squared = if show_y {
        let dx = f64::from(dx);
        let dy = f64::from(pos.y.wrapping_sub(origin.y));
        let dz = f64::from(dz);
        (dx * dx + dy * dy + dz * dz) as f32
    } else {
        dx.wrapping_mul(dx).wrapping_add(dz.wrapping_mul(dz)) as f32
    };
    squared.sqrt() as i32
}

/// PoiManager.getInChunk 按需读 POI 列，既不生成地形，也不把查询读到的列装进岛。
/// Read POI columns on demand without generating terrain or attaching queried columns to the island.
fn closest_poi(
    region: &Region,
    origin: BlockPos,
    matches: impl Fn(u8) -> bool + Copy,
) -> Option<(u8, BlockPos)> {
    use mc_bamboo_core::ChunkPos;
    use mc_bamboo_storage::{
        anvil::{RegionPos, RegionReader},
        world_dir::WorldDir,
    };
    use mc_bamboo_world::poi::Occupancy;
    use std::collections::HashMap;

    const RADIUS: i32 = 256;
    const EXTENT: i32 = RADIUS / 16 + 1;
    let mut best = region
        .poi
        .find_closest_with_type(matches, origin, RADIUS, Occupancy::Any);
    let Some(root) = region.global.data.world_root.as_deref() else {
        return best;
    };
    let directory = WorldDir::new(root).poi_dir(region.dim);
    if !directory.is_dir() {
        return best;
    }
    // Stream.min 并列时取先遇到的记录。区块按 Z 后 X 排，列内由低到高。
    // Stream.min keeps the first tie. Chunks are ordered by Z then X, sections from bottom to top.
    let rank = |pos: BlockPos| {
        let dx = i64::from(pos.x) - i64::from(origin.x);
        let dy = i64::from(pos.y) - i64::from(origin.y);
        let dz = i64::from(pos.z) - i64::from(origin.z);
        (dx * dx + dy * dy + dz * dz, pos.chunk().z, pos.chunk().x)
    };
    let mut limit = best.map_or((i64::from(RADIUS).pow(2), i32::MAX, i32::MAX), |(_, p)| {
        rank(p)
    });
    let center = origin.chunk();
    let mut files = HashMap::new();
    for z in center.z - EXTENT..=center.z + EXTENT {
        for x in center.x - EXTENT..=center.x + EXTENT {
            let chunk = ChunkPos::new(x, z);
            if region.poi.is_chunk_loaded(chunk) {
                continue;
            }
            let nearest = |p: i32, c: i32| {
                i64::from(p) - i64::from(p).clamp(i64::from(c) * 16, i64::from(c) * 16 + 15)
            };
            if nearest(origin.x, x).pow(2) + nearest(origin.z, z).pow(2) > limit.0 {
                continue;
            }
            let file = RegionPos::of(chunk);
            let reader = files
                .entry(file)
                .or_insert_with(|| RegionReader::open(&directory, file).ok());
            let Some(bytes) = reader
                .as_mut()
                .and_then(|r| r.read(chunk, 1 << 24).ok().flatten())
            else {
                continue;
            };
            let Some(column) = crate::chunk_codec::decode_poi_bytes(&bytes, region.poi.height())
            else {
                continue;
            };
            for section in column.sections.values() {
                for record in section.find(matches, Occupancy::Any) {
                    if record.pos.chunk() != chunk
                        || record.pos.y.abs_diff(origin.y) > RADIUS as u32
                    {
                        continue;
                    }
                    let key = rank(record.pos);
                    if key < limit {
                        best = Some((record.kind, record.pos));
                        limit = key;
                    }
                }
            }
        }
    }
    best
}
