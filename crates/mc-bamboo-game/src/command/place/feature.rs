//! 放置单个注册地物或内联地物。
//!
//! Place a registered or inline feature.

use mc_bamboo_command::{ArgumentType, ParsedCommand, Value};
use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_worldgen::{
    biome_manager::{fiddled_corner, obfuscate_seed},
    feature::{
        composition::place_placed,
        placement::PlacementEnv,
        provider::WorldGenerationContext,
        world::{FeatureWorld, noise_biome_in},
    },
    sampler::Context,
};

use crate::{inbound::PlayerId, worldgen};

use super::{Builder, CommandFail, GlobalPort, check_loaded, fail, position, report, snapshot};
use crate::command::CommandWorld;

/// 注册地物和可选放置坐标。
///
/// Register the feature argument and optional position.
pub(super) fn register(builder: &mut Builder, place: usize) {
    let feature = builder.literal(place, "feature", 0);
    let feature = builder.argument(feature, "feature", ArgumentType::Feature, 0);
    builder.run_island(feature, place_feature);
    let pos = builder.argument(feature, "pos", ArgumentType::BlockPos, 0);
    builder.run_island(pos, place_feature);
}

fn place_feature(
    _: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let feature = parsed
        .get("feature")
        .ok_or_else(|| fail("command.failed"))?;
    let name = feature.as_str();
    let definition = match feature {
        Value::String(id) => serde_json::Value::String(id.clone()),
        Value::Nbt(raw) => {
            let json = mc_bamboo_loot::tag_to_json(raw);
            if !valid_inline_feature(&json) {
                return Err(fail("commands.place.feature.failed"));
            }
            json
        }
        _ => return Err(fail("command.failed")),
    };
    let pos = position(region, id, parsed, "pos")?;
    let center = pos.chunk();
    check_loaded(
        region,
        ChunkPos::new(center.x - 1, center.z - 1),
        ChunkPos::new(center.x + 1, center.z + 1),
    )?;
    if !(-30_000_000..30_000_000).contains(&pos.x)
        || !(-30_000_000..30_000_000).contains(&pos.z)
        || !(-4096..4096).contains(&pos.y)
    {
        return Err(fail("commands.place.feature.failed"));
    }
    // 命令所在维度的生成器（下界、末地照各自的 `LevelStem`）。
    // The generator of the command's dimension (nether / end per their `LevelStem`).
    let config = &region.global.world_gen.for_dimension(region.dim);
    let random = snapshot::random(region);
    let input = snapshot::read(region, center);
    let (result, outcome) = worldgen::with_generator(config, |generator| {
        let registry = generator.feature_registry();
        let sea_level = if config.is_flat() {
            mc_bamboo_worldgen::feature::flat::SEA_LEVEL
        } else {
            generator.settings().sea_level
        };
        let world = FeatureWorld::new(&input, sea_level, config.seed)?;
        let zoom = obfuscate_seed(config.seed);
        let mut context = Context::uncached();
        let manager = generator.biome_manager();
        let mut biome_at = |x, y, z| {
            let (qx, qy, qz) = fiddled_corner(zoom, x, y, z);
            noise_biome_in(&input.biomes, center.x, center.z, input.min_y, qx, qy, qz)
                .unwrap_or_else(|| {
                    if config.is_flat() {
                        config.flat.biome
                    } else {
                        manager.noise_biome(generator.samplers(), &mut context, qx, qy, qz)
                    }
                })
        };
        let mut env = PlacementEnv {
            flat: None,
            generation: generation_context(config, generator, sea_level),
            biome_at: &mut biome_at,
            registry,
            top_feature: None,
            region_random: random.source(),
        };
        let BlockPos { x, y, z } = pos;
        Ok(snapshot::with_live_chunks(region, world, |mut world| {
            let outcome = place_placed(
                registry,
                &definition,
                &[],
                &mut world,
                &mut env,
                &random,
                (x, y, z),
            );
            (world.finish(!outcome.supported), outcome)
        }))
    })
    .map_err(|_| fail("commands.place.feature.failed"))?;
    snapshot::restore_random(region, &random);
    snapshot::apply(region, id, &input, result);
    if !outcome.placed || !outcome.supported {
        return Err(fail("commands.place.feature.failed"));
    }
    let key = if name.is_some() {
        "commands.place.feature.success"
    } else {
        "commands.place.feature.success.inline"
    };
    report(region, id, key, name, pos);
    Ok(())
}

fn valid_inline_feature(feature: &serde_json::Value) -> bool {
    use mc_bamboo_worldgen::feature::state::parse_state;
    if feature["type"] != "minecraft:simple_block" {
        return false;
    }
    let provider = &feature["to_place"];
    // 字符串引用在放置时由本维度生成器查表。内联权重总和必须能传给 nextInt。
    // String holders resolve through the dimension generator. Inline weights must fit nextInt.
    if provider.is_string() {
        return true;
    }
    match provider["type"].as_str() {
        Some("minecraft:simple") => parse_state(&provider["state"]).is_ok(),
        Some("minecraft:weighted") => provider["entries"].as_array().is_some_and(|entries| {
            entries
                .iter()
                .try_fold(0_i32, |total, entry| {
                    parse_state(&entry["data"]).ok()?;
                    let weight = i32::try_from(entry["weight"].as_u64()?).ok()?;
                    total.checked_add(weight)
                })
                .is_some_and(|total| total > 0)
        }),
        Some("minecraft:random_block") => provider["blocks"].as_array().is_some_and(|blocks| {
            !blocks.is_empty()
                && blocks
                    .iter()
                    .all(|block| block.is_string() && parse_state(block).is_ok())
        }),
        None if provider.get("id").is_some() => parse_state(provider).is_ok(),
        _ => false,
    }
}

/// `new WorldGenerationContext(generator, level)`：噪声世界取噪声设置的高度范围（下界、末地的
/// 噪声只到 128 格，比区块矮），超平坦取主世界的区块高度。主世界的噪声设置就是 −64..320。
///
/// `new WorldGenerationContext(generator, level)`: the noise settings' height
/// range for noise worlds (the nether / end noise is shorter than their
/// chunks), the overworld chunk height for superflat. The overworld noise
/// settings are −64..320 anyway.
pub(super) fn generation_context(
    config: &crate::world_options::WorldGenConfig,
    generator: &mc_bamboo_worldgen::chunk::Generator,
    sea_level: i32,
) -> WorldGenerationContext {
    if config.is_flat() {
        let height = mc_bamboo_world::LevelHeight::OVERWORLD;
        WorldGenerationContext {
            min_y: height.min_y(),
            height: height.height(),
            sea_level,
        }
    } else {
        WorldGenerationContext {
            min_y: generator.settings().min_y,
            height: generator.settings().height,
            sea_level,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn inline_providers_check_weight_totals_before_placement() {
        for (weights, expected) in [
            (vec![1, 2], true),
            (vec![-1, 2], false),
            (vec![0], false),
            (vec![i32::MAX, 1], false),
        ] {
            let entries = weights
                .iter()
                .map(|&weight| json!({"weight":weight,"data":"minecraft:dirt"}))
                .collect::<Vec<_>>();
            let feature = json!({"type":"minecraft:simple_block","to_place":{"type":"minecraft:weighted","entries":entries}});
            assert_eq!(valid_inline_feature(&feature), expected);
        }
    }
}
