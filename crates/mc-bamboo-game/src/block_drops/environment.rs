//! 掉落和命令共用同一份维度、天气和时间线快照。
//! Drops and commands share the dimension, weather and timeline snapshot.

use mc_bamboo_blocks::{sky, timeline};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{
    dimension::{BedRule, DimensionFacts},
    timeline::{Attribute, MOON_PHASES, Value},
};
use serde_json::Value as Json;

use super::ChunkLevel;

impl ChunkLevel<'_> {
    pub(super) fn attribute(&self, name: &str, origin: Option<(i32, i32, i32)>) -> Option<Json> {
        let global = self.global?;
        let facts = DimensionFacts::by_key(self.dimension)?;
        let attrs = &facts.attributes;
        let ticks = global.clock.total_ticks;
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        let weather = || {
            let w = &global.weather;
            if facts.can_have_weather() {
                sky::weather_levels(
                    w.o_rain_level,
                    w.rain_level,
                    w.o_thunder_level,
                    w.thunder_level,
                )
            } else {
                (0.0, 0.0)
            }
        };
        // EnvironmentAttributeReader.getValue 对非位置属性不要求 ORIGIN。
        // Non-positional attributes need no ORIGIN.
        match name {
            "gameplay/sky_light_level" => {
                let base = attrs.sky_light_level;
                let level = match timeline::value(
                    Attribute::SkyLightLevel,
                    facts,
                    Value::Float(base),
                    ticks,
                ) {
                    Some(Value::Float(value)) => value,
                    _ if sky::has_day_timeline(facts) => base * sky::day_sky_light_factor(ticks),
                    _ => base,
                };
                let (rain, thunder) = weather();
                return Some(Json::from(
                    sky::sky_light_level_with_weather(level, rain, thunder)
                        .clamp(0.0, sky::MAX_SKY_LIGHT),
                ));
            }
            "gameplay/fast_lava" => return Some(Json::Bool(attrs.fast_lava)),
            name if name != "visual/moon_phase"
                && (name.starts_with("visual/") || name.starts_with("audio/")) =>
            {
                use crate::datapack::world_registries::timeline::appearance;
                let biome = origin.map(|(x, y, z)| {
                    crate::biome_lookup::LevelBiomes::new(self.chunks, &global.world_gen)
                        .noise_biome_at(BlockPos::new(x, y, z)) as i32
                });
                return appearance::attribute(
                    global.data.world.as_ref().map(|world| &world.appearance),
                    facts,
                    biome,
                    name,
                    ticks,
                    weather(),
                );
            }
            _ => {}
        }
        let Some((x, y, z)) = origin else {
            return positional_default(name);
        };
        let pos = BlockPos::new(x, y, z);
        let biomes = || crate::biome_lookup::LevelBiomes::new(self.chunks, &global.world_gen);
        let boolean = |attr, base| match timeline::value(attr, facts, Value::Bool(base), ticks) {
            Some(Value::Bool(value)) => Json::Bool(value),
            _ => Json::Bool(base),
        };
        Some(match name {
            "gameplay/bed_rule" | "gameplay/straw_bed_rule" => {
                let straw = name == "gameplay/straw_bed_rule";
                timeline::bed_frame(
                    facts,
                    straw,
                    || ticks,
                    |frame| {
                        let message = frame
                            .message
                            .as_deref()
                            .and_then(crate::sleep::bed_message)
                            .map(|message| mc_bamboo_loot::inline_to_json(message.tag(), None));
                        bed_value(frame.rule, message)
                    },
                )
                .unwrap_or_else(|| {
                    bed_value(
                        if straw {
                            attrs.straw_bed_rule
                        } else {
                            attrs.bed_rule
                        },
                        None,
                    )
                })
            }
            "gameplay/can_start_raid" => Json::Bool(attrs.can_start_raid),
            "gameplay/water_evaporates" => {
                boolean(Attribute::WaterEvaporates, attrs.water_evaporates)
            }
            "gameplay/respawn_anchor_works" => {
                boolean(Attribute::RespawnAnchorWorks, attrs.respawn_anchor_works)
            }
            "gameplay/nether_portal_spawns_piglin" => Json::Bool(attrs.nether_portal_spawns_piglin),
            "gameplay/piglins_zombify" => Json::Bool(attrs.piglins_zombify),
            "gameplay/snow_golem_melts" => {
                Json::Bool(biomes().snow_golem_melts(pos, attrs.snow_golem_melts))
            }
            "gameplay/increased_fire_burnout" => {
                let id = biomes().noise_biome_at(pos);
                let base = attrs.increased_fire_burnout;
                let value = match global.world_gen.biomes() {
                    Some(table) => table
                        .gameplay(id)
                        .and_then(|s| s.increased_fire_burnout)
                        .unwrap_or(base),
                    None => base || mc_bamboo_blocks::level::core_fire_burnout(id as i32),
                };
                boolean(Attribute::IncreasedFireBurnout, value)
            }
            "gameplay/monsters_burn" => Json::Bool(sky::monsters_burn_in(facts, ticks)),
            "gameplay/creaking_active" => Json::Bool(sky::creaking_active_in(facts, ticks)),
            "gameplay/bees_stay_in_hive" => {
                let (rain, thunder) = weather();
                Json::Bool(sky::bees_stay_in_hive_in(facts, ticks) || rain > 0.0 || thunder > 0.0)
            }
            "gameplay/eyeblossom_open" => sky::eyeblossom_open_in(facts, ticks)
                .map_or_else(|| Json::from("default"), Json::Bool),
            "gameplay/cat_waking_up_gift_chance" => {
                Json::from(sky::cat_waking_up_gift_chance_in(facts, ticks))
            }
            "gameplay/surface_slime_spawn_chance" => {
                Json::from(sky::surface_slime_spawn_chance_in(facts, ticks))
            }
            "gameplay/turtle_egg_hatch_chance" => Json::from(
                sky::pack_turtle_egg_hatch_chance(facts, ticks).unwrap_or_else(|| {
                    if sky::has_day_timeline(facts)
                        && (21_062..21_905).contains(&ticks.rem_euclid(24_000))
                    {
                        1.0
                    } else {
                        0.002
                    }
                }),
            ),
            "gameplay/can_pillager_patrol_spawn" => {
                let id = biomes().noise_biome_at(pos);
                let base = match global.world_gen.biomes() {
                    Some(table) => table
                        .gameplay(id)
                        .and_then(|s| s.can_patrol)
                        .unwrap_or(true),
                    None => id as i32 != mc_bamboo_data::registries::biome::MUSHROOM_FIELDS,
                };
                Json::Bool(sky::pack_can_patrol_spawn(facts, ticks, base).unwrap_or(
                    base && (!sky::has_day_timeline(facts)
                        || ticks >= mc_bamboo_blocks::entity::mob::patrol::EARLY_GAME_END),
                ))
            }
            "gameplay/creature_world_gen_spawn_probability" => {
                let id = biomes().noise_biome_at(pos);
                Json::from(match global.world_gen.biomes() {
                    Some(table) => table
                        .gameplay(id)
                        .map_or(0.1, |s| s.creature_spawn_probability),
                    None => {
                        mc_bamboo_data::spawning::for_biome_id(id as i32).creature_spawn_probability
                    }
                })
            }
            "gameplay/villager_activity" | "gameplay/baby_villager_activity" => {
                let activity = if name == "gameplay/villager_activity" {
                    sky::villager_activity_in(facts, ticks)
                } else {
                    sky::baby_villager_activity_in(facts, ticks)
                };
                Json::from(format!("minecraft:{}", activity.name()))
            }
            "visual/moon_phase" => {
                let phase =
                    match timeline::value(Attribute::MoonPhase, facts, Value::Index(0), ticks) {
                        Some(Value::Index(phase)) => usize::from(phase),
                        _ if sky::has_day_timeline(facts) => {
                            (ticks.rem_euclid(192_000) / 24_000) as usize
                        }
                        _ => 0,
                    };
                Json::from(*MOON_PHASES.get(phase)?)
            }
            _ => return None,
        })
    }
}

fn bed_value(rule: BedRule, message: Option<Json>) -> Json {
    let mut value = serde_json::json!({
        "can_sleep":rule.can_sleep.name(),
        "can_set_spawn":rule.can_set_spawn.name(),
        "destroy_on_use":rule.destroy_on_use,
        "destroy_on_leave":rule.destroy_on_leave,
    });
    if let Some(message) = message.or_else(|| {
        rule.error_message
            .map(|key| serde_json::json!({"translate":key}))
    }) {
        value["error_message"] = message;
    }
    value
}

fn positional_default(name: &str) -> Option<Json> {
    Some(match name {
        "gameplay/bed_rule" | "gameplay/straw_bed_rule" => {
            let straw = name == "gameplay/straw_bed_rule";
            serde_json::json!({
                "can_sleep":"when_dark",
                "can_set_spawn":if straw {"never"} else {"always"},
                "destroy_on_use":false,
                "destroy_on_leave":straw,
                "error_message":{"translate":"block.minecraft.bed.no_sleep"}
            })
        }
        "gameplay/can_start_raid"
        | "gameplay/piglins_zombify"
        | "gameplay/can_pillager_patrol_spawn" => Json::Bool(true),
        "gameplay/water_evaporates"
        | "gameplay/respawn_anchor_works"
        | "gameplay/nether_portal_spawns_piglin"
        | "gameplay/snow_golem_melts"
        | "gameplay/increased_fire_burnout"
        | "gameplay/monsters_burn"
        | "gameplay/creaking_active"
        | "gameplay/bees_stay_in_hive" => Json::Bool(false),
        "gameplay/eyeblossom_open" => Json::from("default"),
        "gameplay/cat_waking_up_gift_chance" | "gameplay/surface_slime_spawn_chance" => {
            Json::from(0.0)
        }
        "gameplay/turtle_egg_hatch_chance" => Json::from(0.002_f32),
        "gameplay/creature_world_gen_spawn_probability" => Json::from(0.1_f32),
        "gameplay/villager_activity" | "gameplay/baby_villager_activity" => {
            Json::from("minecraft:idle")
        }
        "visual/moon_phase" => Json::from("full_moon"),
        _ => return None,
    })
}
