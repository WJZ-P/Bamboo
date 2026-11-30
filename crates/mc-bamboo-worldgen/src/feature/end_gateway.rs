//! `EndGatewayFeature`（`end_gateway`）：末地高地上的返回折跃门（`end_gateway_return`）。
//!
//! 官方 `place`：在 `origin ± (1, 2, 1)` 里按 `betweenClosed` 顺序逐格：中心放折跃门方块
//! 并给方块实体写出口（`exit` 有值时 `setExitPosition(exit, exact)`）；同一层的其余
//! 格子清成空气；上下两端正中放基岩；四个角柱（x、z 都不同）和上下两端的其余格清成
//! 空气；剩下的（十字形的侧面）放基岩。写都是 `Feature.setBlock`。
//!
//! `EndGatewayFeature` (`end_gateway`): the return gateways on the end highlands
//! (`end_gateway_return`). Vanilla walks `origin ± (1, 2, 1)` in `betweenClosed` order:
//! the centre gets the gateway block and, when `exit` is set,
//! `setExitPosition(exit, exact)` on its block entity; the rest of the centre layer
//! becomes air; the centres of the top and bottom layers become bedrock; the four
//! corner columns (x and z both off-centre) and the rest of the end layers become air;
//! what remains (the cross arms) becomes bedrock. Writes use `Feature.setBlock`.

use mc_bamboo_data::block_by_name;
use mc_bamboo_nbt::Tag;
use serde_json::Value;

use super::world::FeatureWorld;

type Pos = (i32, i32, i32);

/// 已解析的 `EndGatewayFeature`。
///
/// A parsed `EndGatewayFeature`.
pub struct EndGatewayFeature {
    exit: Option<Pos>,
    exact: bool,
}

impl EndGatewayFeature {
    pub fn parse(config: &Value) -> Option<Self> {
        let object = config.as_object()?;
        let exit = match object.get("exit") {
            Some(value) => {
                let coords = value.as_array()?;
                if coords.len() != 3 {
                    return None;
                }
                let at = |index: usize| coords[index].as_i64().map(|value| value as i32);
                Some((at(0)?, at(1)?, at(2)?))
            }
            None => None,
        };
        Some(Self {
            exit,
            exact: object.get("exact")?.as_bool()?,
        })
    }

    /// 官方 `place`，恒返回 true。
    ///
    /// Vanilla `place`; always returns true.
    pub fn place(&self, world: &mut FeatureWorld<'_>, origin: Pos) -> bool {
        let state = |name: &str| block_by_name(name).map_or(0, |block| block.default_state);
        let gateway = state("minecraft:end_gateway");
        let bedrock = state("minecraft:bedrock");
        let air = mc_bamboo_data::blocks::AIR;
        // `betweenClosed`：x 最快，其次 y，z 最慢。
        // `betweenClosed`: x fastest, then y, z slowest.
        for dz in -1..=1 {
            for dy in -2..=2 {
                for dx in -1..=1 {
                    let (x, y, z) = (origin.0 + dx, origin.1 + dy, origin.2 + dz);
                    let same_x = dx == 0;
                    let same_y = dy == 0;
                    let same_z = dz == 0;
                    let edge_y = dy.abs() == 2;
                    if same_x && same_y && same_z {
                        world.set_block_with_heightmaps(x, y, z, gateway);
                        if let Some(exit) = self.exit {
                            world.set_block_entity(x, y, z, &self.block_entity(exit));
                        }
                    } else if same_y {
                        world.set_block_with_heightmaps(x, y, z, air);
                    } else if edge_y && same_x && same_z {
                        world.set_block_with_heightmaps(x, y, z, bedrock);
                    } else if (!same_x && !same_z) || edge_y {
                        world.set_block_with_heightmaps(x, y, z, air);
                    } else {
                        world.set_block_with_heightmaps(x, y, z, bedrock);
                    }
                }
            }
        }
        true
    }

    /// `TheEndGatewayBlockEntity.saveAdditional`：`Age`（新建时 0）、`exit_portal`
    /// （`BlockPos.CODEC` 的三元整数数组）、`exact` 为真时的 `ExactTeleport`。
    ///
    /// `TheEndGatewayBlockEntity.saveAdditional`: `Age` (0 when new), `exit_portal`
    /// (`BlockPos.CODEC`'s int array) and `ExactTeleport` when exact.
    fn block_entity(&self, exit: Pos) -> Tag {
        let mut entries = vec![
            ("Age".to_owned(), Tag::Long(0)),
            (
                "exit_portal".to_owned(),
                Tag::IntArray(vec![exit.0, exit.1, exit.2]),
            ),
        ];
        if self.exact {
            entries.push(("ExactTeleport".to_owned(), Tag::Byte(1)));
        }
        Tag::Compound(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Worldgen,
        chunk::Generator,
        dimension::Dimension,
        random::{Algorithm, WorldgenRandom},
    };

    #[test]
    fn parses_the_return_gateway_config() {
        let worldgen = Worldgen::load().expect("worldgen data");
        let registry = worldgen.features();
        let id = registry
            .feature_id("minecraft:end_gateway_return")
            .expect("end_gateway_return");
        let feature =
            EndGatewayFeature::parse(&registry.feature(id).expect("def").config).expect("parses");
        assert_eq!(feature.exit, Some((100, 50, 0)));
        assert!(feature.exact);
    }

    /// 诊断：找返回折跃门真正会放下的区块（`rarity_filter` 700 先过、中心区块含末地高地），
    /// 输出给 `chunkgen --chunks-file` 定点对拍。
    ///
    /// Diagnostic: find chunks where a return gateway really places (the 700 rarity
    /// filter passes and the centre chunk contains end highlands), for
    /// `chunkgen --chunks-file`.
    #[test]
    #[ignore = "diagnostic scan; run with --ignored --nocapture"]
    fn find_return_gateway_chunks() {
        let worldgen = Worldgen::load().expect("worldgen data");
        let registry = worldgen.features();
        let placed = registry
            .placed_id("minecraft:end_gateway_return")
            .expect("placed");
        let highlands = mc_bamboo_data::registries::biome::NAMES
            .iter()
            .position(|name| *name == "minecraft:end_highlands")
            .expect("highlands") as u32;
        for seed in [0_i64, -1, 1, 42] {
            let generator = Generator::for_dimension(&worldgen, Dimension::End, seed).unwrap();
            let mut found = 0;
            'scan: for cx in 66..400 {
                for cz in -200..200 {
                    let step = 4;
                    let index = registry
                        .step_index_for(Dimension::End, step, placed)
                        .expect("index");
                    let random = WorldgenRandom::new(Algorithm::Xoroshiro.new_instance(0));
                    let decoration = random.set_decoration_seed(seed, cx * 16, cz * 16);
                    random.set_feature_seed(decoration, index as i32, step as i32);
                    if random.next_float() >= 1.0 / 700.0 {
                        continue;
                    }
                    let biomes = generator.biomes(cx, cz).unwrap();
                    if biomes.iter().flatten().any(|&id| id == highlands) {
                        println!("{seed} {cx} {cz}");
                        found += 1;
                        if found >= 3 {
                            break 'scan;
                        }
                    }
                }
            }
        }
    }
}
