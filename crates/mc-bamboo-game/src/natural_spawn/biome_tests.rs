//! 自然刷怪走真群系表的端到端检查：真噪声主世界的海洋里刷出鱿鱼和鱼。
//!
//! 群系一律按平原算的时候（`RegionLevel` 没覆盖 `biome_id`），平原的水生两类表是空的，
//! 海里一条鱼也刷不出来；这条测试因此能直接看出游戏层问的是不是真群系。
//!
//! End-to-end check that natural spawning uses the real biome tables: squid and fish
//! spawn in the ocean of a real noise overworld. When every biome read as plains (no
//! `biome_id` override on `RegionLevel`), plains' two water tables are empty and nothing
//! would spawn in the sea, so this test sees directly whether real biomes are asked.

use std::collections::BTreeMap;

use mc_bamboo_blocks::Level;
use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::{
    registries::{biome, entity_type},
    spawning::MobCategory,
};

use super::stage_bench::{add_player, noise_region};
use crate::world_options::{LevelType, WorldGenConfig};

/// 种子 20261130 在区块 (-60, 20) 周围是一整片海洋（基准里扫出来的）。
/// Seed 20261130 is open ocean around chunk (-60, 20) (found by the benchmark scan).
const SEED: i64 = 20_261_130;
const OCEAN: ChunkPos = ChunkPos::new(-60, 20);

fn ocean_config() -> WorldGenConfig {
    WorldGenConfig {
        seed: SEED,
        level_type: LevelType::Normal,
        ..WorldGenConfig::default()
    }
}

#[test]
fn ocean_chunks_spawn_squid_and_fish_from_the_ocean_tables() {
    let config = ocean_config();
    let mut region = noise_region(&config, OCEAN, 2);
    add_player(&mut region, OCEAN);
    let probe = BlockPos::new(OCEAN.x * 16 + 8, 60, OCEAN.z * 16 + 8);
    {
        let (level, _) = region.block_level();
        let id = level.biome_id(probe);
        assert!(
            [biome::OCEAN, biome::DEEP_OCEAN].contains(&id),
            "the probe sits in the ocean, got {}",
            biome::NAMES[id as usize]
        );
        let squid = level
            .natural_spawn_table(probe, MobCategory::WaterCreature)
            .iter()
            .any(|entry| entry.entity_type == entity_type::SQUID);
        assert!(squid, "the ocean water-creature table has squid");
    }

    // 发光鱿鱼不算：平原的地下水生表里也有它。
    // Glow squid do not count: plains' underground water table has them too.
    let water = [
        entity_type::SQUID,
        entity_type::COD,
        entity_type::SALMON,
        entity_type::DOLPHIN,
        entity_type::PUFFERFISH,
        entity_type::TROPICAL_FISH,
    ];
    let mut spawned = BTreeMap::<i32, usize>::new();
    for _ in 0..400 {
        region.tick = region.tick.plus(1);
        super::tick(&mut region);
        for entity in region.entities.iter_public() {
            *spawned.entry(entity.kind.entity_type()).or_default() += 1;
        }
        let uids: Vec<_> = region.entities.iter_public().map(|e| e.uid).collect();
        for uid in uids {
            region.entities.remove(uid);
        }
        if spawned.keys().any(|kind| water.contains(kind)) {
            break;
        }
    }
    assert!(
        spawned.keys().any(|kind| water.contains(kind)),
        "no water mob spawned in the ocean; spawned {spawned:?}"
    );
}
