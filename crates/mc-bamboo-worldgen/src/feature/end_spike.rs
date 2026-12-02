//! `EndSpikeFeature`（`end_spike`）：末地中心的十根黑曜石柱，含两根铁栏杆笼子、柱顶的
//! 末影水晶、基岩和火。
//!
//! 柱子参数照 `EndSpikeFeature.getSpikesForLevel`：用世界种子建一个
//! `SingleThreadedRandomSource`（和 `LegacyRandomSource` 同一个线性同余），取
//! `nextLong() & 0xFFFF` 当缓存键；`SpikeCacheLoader.load(key)` 再用这个键建随机源，
//! `Util.toShuffledList(0..10)` 洗出每根柱子的序号 `i`，半径 `2 + i/3`，高度 `76 + 3i`，
//! `i` 为 1、2 的两根有笼子。柱心在半径 42 的圆上，角度 `2(-π + π/10·k)`。
//! 官方的 `LoadingCache` 只是记忆化，结果只由键决定，这里每次重算。
//!
//! `place` 对每根柱子：柱心落在 origin 所在区块才放。`placeSpike` 在
//! `(cx±r, minY..height+10, cz±r)` 里，离柱心水平距离平方 `<= r²+1` 且低于高度的放
//! 黑曜石，其余高于 65 的清成空气；有笼子的在柱顶放一圈 5×5×4 的铁栏杆。最后造一个
//! 末影水晶（消费一次 `nextFloat()` 当朝向），在水晶脚下放基岩、水晶所在格放火。
//!
//! `EndSpikeFeature` (`end_spike`): the ten obsidian spikes around the end centre, two of
//! them caged, each topped with an end crystal, bedrock and fire. Spike parameters
//! follow `EndSpikeFeature.getSpikesForLevel`: a `SingleThreadedRandomSource` (the same
//! LCG as `LegacyRandomSource`) seeded with the world seed gives the cache key
//! `nextLong() & 0xFFFF`; `SpikeCacheLoader.load(key)` seeds another source with it and
//! `Util.toShuffledList(0..10)` assigns each spike an index `i`: radius `2 + i/3`, height
//! `76 + 3i`, caged when `i` is 1 or 2. Centres lie on a radius-42 circle at angle
//! `2(-π + π/10·k)`. The official `LoadingCache` only memoises a pure function of the
//! key, so it is recomputed here. `place` handles the spikes whose centre is in the
//! origin's chunk. `placeSpike` fills obsidian where the horizontal distance squared is
//! `<= r²+1` below the height and clears everything else above 65 to air inside
//! `(cx±r, minY..height+10, cz±r)`; caged spikes get a 5×5×4 iron-bar cage on top. Then
//! an end crystal is created (one `nextFloat()` for its yaw), with bedrock under it and
//! fire in its cell.

use mc_bamboo_blocks::LegacyRandom;
use mc_bamboo_data::block_by_name;
use serde_json::Value;

use crate::random::{Random, WorldgenRandom};

use super::{state::with_property, world::FeatureWorld};

type Pos = (i32, i32, i32);

/// `EndSpikeFeature.EndSpike`。
///
/// `EndSpikeFeature.EndSpike`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndSpike {
    pub center_x: i32,
    pub center_z: i32,
    pub radius: i32,
    pub height: i32,
    pub guarded: bool,
}

impl EndSpike {
    /// `isCenterWithinChunk(origin)`。
    fn is_center_within_chunk(&self, origin: Pos) -> bool {
        origin.0 >> 4 == self.center_x >> 4 && origin.2 >> 4 == self.center_z >> 4
    }
}

/// `EndSpikeFeature.getSpikesForLevel(level)`：只取决于世界种子。
///
/// `EndSpikeFeature.getSpikesForLevel(level)`: a function of the world seed only.
pub fn spikes_for_seed(seed: i64) -> Vec<EndSpike> {
    let key = Random::Legacy(LegacyRandom::new(seed)).next_long() & 0xFFFF;
    spikes_for_key(key)
}

/// `SpikeCacheLoader.load(key)`。
fn spikes_for_key(key: i64) -> Vec<EndSpike> {
    let random = Random::Legacy(LegacyRandom::new(key));
    // `Util.toShuffledList(IntStream.range(0, 10), random)`：从尾到头逐个和
    // `nextInt(i)` 选中的位置交换。
    // `Util.toShuffledList`: from the end down, swap with `nextInt(i)`.
    let mut order: Vec<i32> = (0..10).collect();
    for i in (2..=order.len()).rev() {
        let j = random.next_int(i as i32) as usize;
        order.swap(i - 1, j);
    }
    (0..10)
        .map(|k| {
            let angle = 2.0 * (-std::f64::consts::PI + 0.314_159_265_358_979_3 * f64::from(k));
            let index = order[k as usize];
            EndSpike {
                center_x: (42.0 * angle.cos()).floor() as i32,
                center_z: (42.0 * angle.sin()).floor() as i32,
                radius: 2 + index / 3,
                height: 76 + index * 3,
                guarded: index == 1 || index == 2,
            }
        })
        .collect()
}

/// 已解析的 `EndSpikeFeature`：`spikes` 为空时按世界种子算。
///
/// A parsed `EndSpikeFeature`; empty `spikes` means "derive them from the seed".
pub struct EndSpikeFeature {
    spikes: Vec<EndSpike>,
    /// `crystal_invulnerable`，缺省 false。 `crystal_invulnerable`, default false.
    crystal_invulnerable: bool,
    /// `crystal_beam_target`，缺省没有。 `crystal_beam_target`, absent by default.
    crystal_beam_target: Option<(i32, i32, i32)>,
}

impl EndSpikeFeature {
    pub fn parse(config: &Value) -> Option<Self> {
        let object = config.as_object()?;
        // 末影龙战斗用的水晶无敌 / 光束目标只影响实体，方块一样；配置里的柱子列表
        // 要逐项解析。
        // Crystal invulnerability / beam target only affect the entity; listed spikes
        // must be parsed one by one.
        let crystal_invulnerable = object
            .get("crystal_invulnerable")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let crystal_beam_target = match object.get("crystal_beam_target") {
            Some(Value::Array(values)) if values.len() == 3 => {
                let at = |index: usize| values[index].as_i64().map(|value| value as i32);
                Some((at(0)?, at(1)?, at(2)?))
            }
            Some(_) => return None,
            None => None,
        };
        let mut spikes = Vec::new();
        for spike in object.get("spikes")?.as_array()? {
            let spike = spike.as_object()?;
            let int = |name: &str| {
                spike
                    .get(name)
                    .and_then(Value::as_i64)
                    .map_or(Some(0), |value| Some(value as i32))
            };
            spikes.push(EndSpike {
                center_x: int("centerX")?,
                center_z: int("centerZ")?,
                radius: int("radius")?,
                height: int("height")?,
                guarded: spike
                    .get("guarded")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            });
        }
        Some(Self {
            spikes,
            crystal_invulnerable,
            crystal_beam_target,
        })
    }

    /// 官方 `place`，恒返回 true。
    ///
    /// Vanilla `place`; always returns true.
    pub fn place(
        &self,
        world: &mut FeatureWorld<'_>,
        random: &WorldgenRandom,
        origin: Pos,
    ) -> bool {
        let spikes = if self.spikes.is_empty() {
            spikes_for_seed(world.seed)
        } else {
            self.spikes.clone()
        };
        for spike in spikes {
            if spike.is_center_within_chunk(origin) {
                place_spike(world, random, &spike, self);
            }
        }
        true
    }
}

/// `EndSpikeFeature.placeSpike` 的方块部分（不含柱顶水晶和它脚下的基岩、火），按官方顺序把每一格
/// 交给 `set(x, y, z, state)`：`(cx±r, minY..height+10, cz±r)` 里离柱心水平距离平方 `<= r²+1`
/// 且低于高度的放黑曜石，其余高于 65 的清成空气（`betweenClosed`：x 最快、z 最慢）；有笼子的在
/// 柱顶放一圈 5×5×4 的铁栏杆。世界生成和重生龙在运行时重放柱子共用这一份。
///
/// The block part of `placeSpike` (without the top crystal and its bedrock
/// and fire), in vanilla order. Shared by world generation and the run-time
/// replay of the dragon respawn.
pub fn spike_blocks(spike: &EndSpike, min_y: i32, mut set: impl FnMut(i32, i32, i32, u32)) {
    let state = |name: &str| block_by_name(name).map_or(0, |block| block.default_state);
    let obsidian = state("minecraft:obsidian");
    let air = mc_bamboo_data::blocks::AIR;
    let radius = spike.radius;
    let limit = f64::from(radius * radius + 1);
    // `betweenClosed`：x 最快，其次 y，z 最慢。
    // `betweenClosed`: x fastest, then y, z slowest.
    for z in spike.center_z - radius..=spike.center_z + radius {
        for y in min_y..=spike.height + 10 {
            for x in spike.center_x - radius..=spike.center_x + radius {
                // `distToLowCornerSqr(cx, y, cz)`：y 差为 0，只剩水平距离。
                // `distToLowCornerSqr(cx, y, cz)`: the y term is zero.
                let dx = f64::from(x - spike.center_x);
                let dz = f64::from(z - spike.center_z);
                if dx * dx + dz * dz <= limit && y < spike.height {
                    set(x, y, z, obsidian);
                } else if y > 65 {
                    set(x, y, z, air);
                }
            }
        }
    }
    if spike.guarded {
        let bars = state("minecraft:iron_bars");
        for dx in -2..=2 {
            for dz in -2..=2 {
                for dy in 0..=3 {
                    let edge_x = dx == -2 || dx == 2;
                    let edge_z = dz == -2 || dz == 2;
                    let top = dy == 3;
                    if !(edge_x || edge_z || top) {
                        continue;
                    }
                    let north_south = edge_x || top;
                    let east_west = edge_z || top;
                    let flag = |value: bool| if value { "true" } else { "false" };
                    let mut cage = bars;
                    for (name, value) in [
                        ("north", north_south && dz != -2),
                        ("south", north_south && dz != 2),
                        ("west", east_west && dx != -2),
                        ("east", east_west && dx != 2),
                    ] {
                        cage = with_property(cage, name, flag(value)).unwrap_or(cage);
                    }
                    set(
                        spike.center_x + dx,
                        spike.height + dy,
                        spike.center_z + dz,
                        cage,
                    );
                }
            }
        }
    }
}

/// `EndSpikeFeature.placeSpike`。
fn place_spike(
    world: &mut FeatureWorld<'_>,
    random: &WorldgenRandom,
    spike: &EndSpike,
    config: &EndSpikeFeature,
) {
    let state = |name: &str| block_by_name(name).map_or(0, |block| block.default_state);
    let min_y = world.min_y;
    spike_blocks(spike, min_y, |x, y, z, block| {
        world.set_block_with_heightmaps(x, y, z, block);
    });
    // `EntityType.END_CRYSTAL.create` → `setBeamTarget` / `setPermanentlyInvulnerable`
    // → `snapTo(cx + 0.5, height + 1, cz + 0.5, nextFloat() * 360, 0)` →
    // `addFreshEntity`；脚下放基岩，所在格放火。
    // `EntityType.END_CRYSTAL.create` → `setBeamTarget` / `setPermanentlyInvulnerable`
    // → `snapTo(...)` → `addFreshEntity`; bedrock below, fire in its cell.
    let y_rot = random.next_float() * 360.0;
    world
        .object_entities
        .push(super::GeneratedObjectEntity::EndCrystal {
            x: f64::from(spike.center_x) + 0.5,
            y: f64::from(spike.height + 1),
            z: f64::from(spike.center_z) + 0.5,
            y_rot,
            beam_target: config.crystal_beam_target,
            invulnerable: config.crystal_invulnerable,
        });
    let crystal = (spike.center_x, spike.height + 1, spike.center_z);
    world.set_block_with_heightmaps(
        crystal.0,
        crystal.1 - 1,
        crystal.2,
        state("minecraft:bedrock"),
    );
    // `FireBlock.getState`：下面是基岩（不是灵魂火底座、结实），给火的默认状态。
    // `FireBlock.getState`: bedrock below (no soul fire base, sturdy) gives the default.
    world.set_block_with_heightmaps(crystal.0, crystal.1, crystal.2, state("minecraft:fire"));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 柱心在半径 42 的圆上，十根柱子的序号是 0..10 的一个排列。
    /// Centres lie on the radius-42 circle; the indices are a permutation of 0..10.
    #[test]
    fn spikes_are_a_permutation_on_the_circle() {
        let spikes = spikes_for_seed(12345);
        assert_eq!(spikes.len(), 10);
        let mut heights: Vec<i32> = spikes.iter().map(|spike| spike.height).collect();
        heights.sort_unstable();
        assert_eq!(heights, (0..10).map(|i| 76 + 3 * i).collect::<Vec<_>>());
        assert_eq!(spikes.iter().filter(|spike| spike.guarded).count(), 2);
        assert_eq!((spikes[0].center_x, spikes[0].center_z), (42, 0));
        assert_eq!((spikes[5].center_x, spikes[5].center_z), (-42, -1));
    }
}
