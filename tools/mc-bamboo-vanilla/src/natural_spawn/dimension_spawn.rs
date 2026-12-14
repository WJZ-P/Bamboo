//! 对拍自然刷怪和门的随机刻，逐刻比较实体和随机源。
//!
//! Compare the entities and level RNG after each natural-spawn attempt and portal random tick.

use std::collections::BTreeMap;

use mc_bamboo_core::{ChunkPos, DimId};
use mc_bamboo_data::{
    dimension::DimensionFacts,
    items,
    registries::{biome, entity_type},
    spawning::MobCategory,
};
use mc_bamboo_game::{
    Difficulty, DimensionSpawnScene, NaturalSpawnSample, PortalSpawnScene, SpawnedMob,
    replay_dimension_spawns, replay_portal_spawn,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DimensionCase {
    name: String,
    dimension: String,
    biome: String,
    chunk: [i32; 2],
    floor: u32,
    floors: Vec<i32>,
    roof: Option<i32>,
    structure: Option<String>,
    pieces: Vec<[i32; 6]>,
    underwater: bool,
    charged: bool,
    category: String,
    seed: i64,
    steps: Vec<Sample>,
}

#[derive(Deserialize)]
struct PortalCase {
    name: String,
    dimension: String,
    seed: i64,
    difficulty: i32,
    mobs: bool,
    monsters: bool,
    nearby: bool,
    floor: u32,
    chicken: bool,
    sample: Sample,
}

#[derive(Debug, Deserialize)]
struct Sample {
    random: i64,
    count: i32,
    spawned: Vec<SpawnedMob>,
}

impl Sample {
    fn matches(&self, actual: &NaturalSpawnSample) -> bool {
        self.random == actual.random && self.count == actual.count && self.spawned == actual.spawned
    }
}

#[derive(Default)]
pub(super) struct Coverage {
    dimensions: BTreeMap<String, Vec<SpawnedMob>>,
    ticks: usize,
    portals: BTreeMap<String, Vec<SpawnedMob>>,
}

impl Coverage {
    pub(super) fn replay_dimension(
        &mut self,
        value: Value,
        broken: bool,
    ) -> Result<Option<String>, String> {
        let case: DimensionCase =
            serde_json::from_value(value).map_err(|error| error.to_string())?;
        let biome = biome::NAMES
            .iter()
            .position(|&name| name == case.biome)
            .ok_or_else(|| format!("unknown biome {}", case.biome))? as u32;
        let category = MobCategory::ALL
            .into_iter()
            .find(|category| category.facts().name == case.category)
            .ok_or_else(|| format!("unknown category {}", case.category))?;
        let [cx, cz] = case.chunk;
        // 水域场景跑 1024 刻，别的 256 刻。
        // Water scenes run 1024 ticks, the others 256.
        let expected = if case.floor == mc_bamboo_data::blocks::WATER {
            1024
        } else {
            256
        };
        let steps = replay_dimension_spawns(&DimensionSpawnScene {
            dim: dimension(&case.dimension)?,
            biome,
            chunk: ChunkPos::new(cx, cz),
            floor: case.floor,
            floors: case.floors,
            roof: case.roof,
            structure: case
                .structure
                .filter(|_| !(broken && case.name == "outpost_gap")),
            pieces: case.pieces,
            underwater: case.underwater,
            charged: case.charged,
            category,
            seed: case.seed,
            steps: case.steps.len(),
        })?;
        if steps.len() != expected || steps.len() != case.steps.len() {
            return Err(format!(
                "{}: expected {expected} ticks, got {}/{}",
                case.name,
                case.steps.len(),
                steps.len()
            ));
        }
        self.ticks += steps.len();
        self.dimensions.insert(
            case.name.clone(),
            case.steps
                .iter()
                .flat_map(|step| step.spawned.iter().copied())
                .collect(),
        );
        Ok(case
            .steps
            .iter()
            .zip(&steps)
            .enumerate()
            .find_map(|(index, (expected, actual))| {
                (!expected.matches(actual)).then(|| {
                    format!(
                        "{} seed {} tick {index}: official {expected:?}, game {actual:?}",
                        case.name, case.seed
                    )
                })
            }))
    }

    pub(super) fn replay_portal(&mut self, value: Value) -> Result<Option<String>, String> {
        let case: PortalCase = serde_json::from_value(value).map_err(|error| error.to_string())?;
        let difficulty = match case.difficulty {
            0 => Difficulty::Peaceful,
            1 => Difficulty::Easy,
            2 => Difficulty::Normal,
            3 => Difficulty::Hard,
            id => return Err(format!("unknown difficulty {id}")),
        };
        let actual = replay_portal_spawn(&PortalSpawnScene {
            dim: dimension(&case.dimension)?,
            seed: case.seed,
            difficulty,
            spawn_mobs: case.mobs,
            spawn_monsters: case.monsters,
            nearby: case.nearby,
            floor: case.floor,
            chicken: case.chicken,
        });
        self.portals
            .insert(case.name.clone(), case.sample.spawned.clone());
        Ok((!case.sample.matches(&actual)).then(|| {
            format!(
                "{} seed {}: official {:?}, game {actual:?}",
                case.name, case.seed, case.sample
            )
        }))
    }

    pub(super) fn verify(&self) -> Result<(), String> {
        for name in [
            "nether_wastes",
            "crimson_forest",
            "warped_forest",
            "soul_sand_valley",
            "basalt_deltas",
            "strider_lava",
            "fortress_piece",
            "fortress_brick_gap",
            "fortress_plain_gap",
            "fortress_outside",
            "bastion",
            "outpost_piece",
            "outpost_gap",
            "monument_piece",
            "monument_gap",
            "hut_piece",
            "end_main",
            "end_outer",
            "river",
            "frozen_river",
            "ocean",
        ] {
            if self.dimensions.get(name).is_none_or(Vec::is_empty) {
                return Err(format!("dimension spawn fixture {name} had no spawns"));
            }
        }
        for name in ["warped_forest", "soul_sand_valley"] {
            if self
                .dimensions
                .get(&format!("{name}_charged"))
                .is_none_or(|rows| rows == &self.dimensions[name])
            {
                return Err(format!(
                    "dimension spawn fixture {name} did not exercise spawn costs"
                ));
            }
        }
        for name in [
            "fortress_piece",
            "fortress_brick_gap",
            "fortress_plain_gap",
            "fortress_outside",
        ] {
            for kind in [entity_type::BLAZE, entity_type::WITHER_SKELETON] {
                let spawned = self.dimensions[name].iter().any(|row| row.0 == kind);
                if spawned != matches!(name, "fortress_piece" | "fortress_brick_gap") {
                    return Err(format!(
                        "dimension spawn fixture {name} did not exercise the fortress bounds for {kind}"
                    ));
                }
            }
        }
        for (name, kind) in [
            ("outpost_piece", entity_type::PILLAGER),
            ("outpost_gap", entity_type::PILLAGER),
            ("hut_piece", entity_type::WITCH),
            ("monument_piece", entity_type::GUARDIAN),
            ("monument_gap", entity_type::GUARDIAN),
        ] {
            let rows = &self.dimensions[name];
            if rows.iter().any(|row| row.0 != kind) {
                return Err(format!("{name} spawned an unexpected type: {rows:?}"));
            }
            println!("natural-spawn: {name} {} entities", rows.len());
        }
        let pillagers = &self.dimensions["outpost_piece"];
        let captains = pillagers
            .iter()
            .filter(|row| matches!(row.3, Some((true, true, _))))
            .count();
        let patrol_ok = pillagers.iter().all(
            |row| matches!(row.3, Some((leader, captain, items::CROSSBOW)) if leader == captain),
        );
        if captains == 0 || captains == pillagers.len() || !patrol_ok {
            return Err(format!(
                "outpost did not exercise both leader outcomes: {pillagers:?}"
            ));
        }
        println!(
            "natural-spawn: {captains} captains in {} outpost pillagers",
            pillagers.len()
        );
        if self
            .dimensions
            .get("hut_gap")
            .is_none_or(|rows| !rows.is_empty())
            || self.dimensions["outpost_gap"] != *pillagers
            || self.dimensions["monument_gap"] != self.dimensions["monument_piece"]
        {
            return Err("structure fixtures did not distinguish full and piece bounds".to_owned());
        }
        if self.dimensions["bastion"] != self.dimensions["crimson_forest"] {
            return Err("bastion did not fall back to the biome table".to_owned());
        }
        if self.portals.get("portal_hit").is_none_or(|rows| {
            !rows.contains(&(entity_type::ZOMBIFIED_PIGLIN, [1.5, 64.0, 1.5], 300, None))
        }) {
            return Err(
                "portal fixture did not spawn a zombified piglin on the portal floor".to_owned(),
            );
        }
        if self.portals.get("portal_chicken").is_none_or(|rows| {
            !rows.contains(&(entity_type::CHICKEN, [1.5, 64.0, 4.5], 300, None))
                || !rows
                    .iter()
                    .any(|row| row.0 == entity_type::ZOMBIFIED_PIGLIN && row.2 == 300)
        }) {
            return Err(
                "portal fixture did not put both parts of the jockey on cooldown".to_owned(),
            );
        }
        if self.portals.iter().any(|(name, rows)| {
            !matches!(name.as_str(), "portal_hit" | "portal_chicken") && !rows.is_empty()
        }) {
            return Err("a negative portal fixture spawned an entity".to_owned());
        }
        let entities: usize = self.dimensions.values().map(Vec::len).sum();
        println!(
            "natural-spawn: {} dimension scenes, {} ticks, {} spawned entities, {} portal ticks",
            self.dimensions.len(),
            self.ticks,
            entities,
            self.portals.len()
        );
        Ok(())
    }
}

fn dimension(key: &str) -> Result<DimId, String> {
    DimensionFacts::by_key(key)
        .map(|facts| facts.dim)
        .ok_or_else(|| format!("unknown dimension {key}"))
}
