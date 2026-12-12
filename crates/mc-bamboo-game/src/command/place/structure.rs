//! 命令结构起点和拼图布局的实时放置。
//!
//! Live placement for commanded structure starts and jigsaw layouts.

use mc_bamboo_command::{ArgumentType, ParsedCommand, Value};
use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_worldgen::{
    biome_manager::BiomeManager,
    feature::{
        flat::{FlatDecoration, SEA_LEVEL},
        world::FeatureWorld,
    },
    random::WorldgenRandom,
    structure::{
        jigsaw::JigsawConfig,
        pipeline::StartPieces,
        place_step::{self, FeaturePlacementContext, StartInput},
    },
};

use crate::{inbound::PlayerId, region::Region, worldgen, worldgen_features, worldgen_structures};

use super::{
    Builder, CommandFail, GlobalPort, argument, check_loaded, fail, position, report, snapshot,
};
use crate::command::CommandWorld;
use crate::command::feedback::fail_with;

const STRUCTURE_REGISTRY: &str = "minecraft:worldgen/structure";
const POOL_REGISTRY: &str = "minecraft:worldgen/template_pool";

/// 注册结构和拼图各自的参数。
///
/// Register the structure and jigsaw argument chains.
pub(super) fn register(builder: &mut Builder, place: usize) {
    let structure = builder.literal(place, "structure", 0);
    let structure = builder.argument(
        structure,
        "structure",
        ArgumentType::ResourceKey {
            registry: STRUCTURE_REGISTRY,
        },
        0,
    );
    builder.run_island(structure, place_structure);
    let pos = builder.argument(structure, "pos", ArgumentType::BlockPos, 0);
    builder.run_island(pos, place_structure);

    let jigsaw = builder.literal(place, "jigsaw", 0);
    let pool = builder.argument(
        jigsaw,
        "pool",
        ArgumentType::ResourceKey {
            registry: POOL_REGISTRY,
        },
        0,
    );
    let target = builder.argument(pool, "target", ArgumentType::ResourceLocation, 0);
    let depth = builder.argument(
        target,
        "max_depth",
        ArgumentType::Integer { min: 1, max: 20 },
        0,
    );
    builder.run_island(depth, place_jigsaw);
    let pos = builder.argument(depth, "position", ArgumentType::BlockPos, 0);
    builder.run_island(pos, place_jigsaw);
}

fn place_structure(
    _: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = argument(parsed, "structure")?;
    let failure = || fail("commands.place.structure.failed");
    let type_id = region
        .global
        .world_gen
        .worldgen()
        .ok()
        .and_then(|data| data.raw().get("structure"))
        .and_then(|structures| structures.get(name))
        .and_then(|structure| structure.get("type"))
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| fail_with("commands.place.structure.invalid", [name.into()]))?;
    let pos = position(region, id, parsed, "pos")?;
    if crate::command::blocks::outside_horizontal_bounds(pos) {
        return Err(fail("argument.pos.unloaded"));
    }
    let start = worldgen_structures::command_start(&region.global.world_gen, name, pos.chunk())
        .ok()
        .flatten()
        .filter(|start| start.is_valid())
        .ok_or_else(failure)?;
    let bounds = start.bounding_box();
    let from = ChunkPos::new(bounds.min_x >> 4, bounds.min_z >> 4);
    let to = ChunkPos::new(bounds.max_x >> 4, bounds.max_z >> 4);
    check_loaded(region, from, to)?;
    let input = StartInput {
        structure: name.to_owned(),
        type_id: type_id.to_owned(),
        source_x: start.chunk_x,
        source_z: start.chunk_z,
        pieces: match start.pieces {
            StartPieces::Layout(pieces) => place_step::StartPieces::Layout(pieces),
            StartPieces::Jigsaw(pieces) => place_step::StartPieces::Jigsaw(pieces),
            StartPieces::Sparse(_) => return Err(failure()),
        },
    };
    let mut layout = match &input.pieces {
        place_step::StartPieces::Layout(pieces) => pieces.clone(),
        _ => Vec::new(),
    };
    let config = region.global.world_gen.clone();
    let lists = worldgen_features::processor_lists(&config).map_err(|_| failure())?;
    for z in from.z..=to.z {
        for x in from.x..=to.x {
            run_placement(region, id, ChunkPos::new(x, z), |world, ctx, random| {
                place_step::place_command_start(
                    world,
                    ctx.feature_chunks,
                    &input,
                    &mut layout,
                    random,
                    lists,
                    ctx,
                )
            })
            .map_err(|_| failure())?;
        }
    }
    report(
        region,
        id,
        "commands.place.structure.success",
        Some(name),
        pos,
    );
    Ok(())
}

fn place_jigsaw(
    _: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let pool = argument(parsed, "pool")?;
    let failure = || fail("commands.place.jigsaw.failed");
    if !region
        .global
        .world_gen
        .worldgen()
        .is_ok_and(|data| data.template_pools().get(pool).is_some())
    {
        return Err(fail_with("commands.place.jigsaw.invalid", [pool.into()]));
    }
    let target = argument(parsed, "target")?;
    let depth = parsed
        .get("max_depth")
        .and_then(Value::as_integer)
        .ok_or_else(failure)?;
    let pos = position(region, id, parsed, "position")?;
    check_loaded(region, pos.chunk(), pos.chunk())?;
    let layout = plan_jigsaw(region, pool, target, depth, pos)?;
    place_jigsaw_pieces(region, id, layout, pos, false)?;
    report(region, id, "commands.place.jigsaw.success", None, pos);
    Ok(())
}

pub(crate) fn plan_jigsaw(
    region: &Region,
    pool: &str,
    target: &str,
    depth: i32,
    pos: BlockPos,
) -> Result<mc_bamboo_worldgen::structure::jigsaw::StructurePieces, CommandFail> {
    let failure = || fail("commands.place.jigsaw.failed");
    if crate::command::blocks::outside_horizontal_bounds(pos) || !(-4096..4096).contains(&pos.y) {
        return Err(failure());
    }
    let mut layout = JigsawConfig::for_pool(pool, pos.y);
    layout.max_depth = depth;
    layout.start_jigsaw_name = Some(target.to_owned());
    layout.max_distance = (128, 128);
    layout.use_expansion_hack = false;
    worldgen_structures::command_jigsaw(&region.global.world_gen, &layout, pos)
        .ok()
        .flatten()
        .ok_or_else(failure)
}

pub(crate) fn place_jigsaw_pieces(
    region: &mut Region,
    id: PlayerId,
    structure: mc_bamboo_worldgen::structure::jigsaw::StructurePieces,
    pos: BlockPos,
    keep: bool,
) -> Result<(), CommandFail> {
    let failure = || fail("commands.place.jigsaw.failed");
    let config = region.global.world_gen.clone();
    let lists = worldgen_features::processor_lists(&config).map_err(|_| failure())?;
    for piece in structure.pieces {
        let bounds = piece.bounding_box;
        let center = ChunkPos::new(
            (bounds.min_x + (bounds.max_x - bounds.min_x) / 2) >> 4,
            (bounds.min_z + (bounds.max_z - bounds.min_z) / 2) >> 4,
        );
        let BlockPos { x, y, z } = pos;
        run_placement(region, id, center, |world, ctx, random| {
            place_step::place_command_jigsaw(world, &piece, (x, y, z), random, lists, ctx, keep)
        })
        .map_err(|_| failure())?;
    }
    Ok(())
}

fn run_placement(
    region: &mut Region,
    id: PlayerId,
    center: ChunkPos,
    place: impl FnOnce(
        &mut FeatureWorld<'_>,
        &FeaturePlacementContext<'_>,
        &WorldgenRandom,
    ) -> Result<(), String>,
) -> Result<(), String> {
    // 命令所在维度的生成器。 The generator of the command's dimension.
    let config = &region.global.world_gen.for_dimension(region.dim);
    let random = snapshot::random(region);
    let input = snapshot::read(region, center);
    let (result, outcome) = worldgen::with_generator(config, |generator| {
        let flat = config.is_flat().then_some(FlatDecoration {
            layers: &config.flat.layers,
            biome: config.flat.biome,
            features: config.flat.features,
            lakes: config.flat.lakes,
        });
        let sea_level = flat
            .as_ref()
            .map_or(generator.settings().sea_level, |_| SEA_LEVEL);
        let world = FeatureWorld::new(&input, sea_level, config.seed)?;
        let manager = BiomeManager::new(generator.biome_source(), config.seed);
        let ctx = FeaturePlacementContext {
            registry: generator.feature_registry(),
            samplers: generator.samplers(),
            biomes: &manager,
            generation: super::feature::generation_context(config, generator, sea_level),
            flat: flat.as_ref(),
            region_random: random.source(),
            feature_chunks: &input,
        };
        Ok(snapshot::with_live_chunks(region, world, |mut world| {
            let outcome = place(&mut world, &ctx, &random);
            (world.finish(outcome.is_err()), outcome)
        }))
    })?;
    snapshot::restore_random(region, &random);
    snapshot::apply(region, id, &input, result);
    outcome
}
