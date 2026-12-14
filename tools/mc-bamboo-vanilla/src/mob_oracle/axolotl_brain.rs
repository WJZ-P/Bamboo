//! 固定外界输入，逐刻重放美西螈的完整大脑。
//! Replay the complete axolotl brain tick by tick with fixed external inputs.

use mc_bamboo_blocks::entity::mob::{
    MobType, axolotl,
    brain::memory::{MemoryType, MemoryValue},
};
use mc_bamboo_data::registries::mob_effect;

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Case {
    name: String,
    first_id: i32,
    blocks: Vec<[i32; 4]>,
    frames: Vec<Frame>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Frame {
    brain: String,
    sensors: [i64; 5],
    playing: bool,
    regen: i32,
    seed: i64,
    level_seed: i64,
    path: Option<Vec<i32>>,
}

fn snapshot(level: &MobLevel, uid: i32) -> Frame {
    let entity = level.entities.get(uid).expect("axolotl");
    let mob = entity.kind.mob().unwrap();
    let brain = mob.brain.as_ref().unwrap();
    Frame {
        brain: brain::dump(level, &entity),
        sensors: std::array::from_fn(|i| brain.sensors[i].time_to_tick),
        playing: mob.axolotl.playing_dead,
        regen: mob
            .effects
            .get(mob_effect::REGENERATION)
            .map_or(0, |e| e.duration),
        seed: entity.random.state(),
        level_seed: level.random.source().seed(),
        path: shown_path(level, &entity, mob),
    }
}

impl Report {
    pub(super) fn replay_axolotl_brain(&mut self, case: &Case) {
        self.cases += 1;
        let mut level = water_mob::water_level(case.first_id, &case.blocks);
        let mut ticks = BlockTicks::default();
        let scene = case.name.strip_prefix("axolotl_brain_").unwrap();
        let uid = level.entities.spawn(Entity::by_mob_type(
            MobType::Axolotl,
            Vec3::new(0.5, 62.0, 0.5),
        ));
        level.entities.with_mut(uid, |entity| {
            entity.random = JavaRandom::new(0x5EED_5EED);
            entity.in_water = true;
            entity.y_rot = 0.0;
            let mob = entity.kind.mob_mut().unwrap();
            brain::setup(entity.random.state(), mob, &[1; 5], 0, None);
            if scene == "baby" {
                mob.age = -24000;
                let (width, height, eye) = MobType::Axolotl.dimensions(true);
                entity.dimensions = (width, height);
                mob.eye_height = eye;
            }
            if matches!(scene, "cooldown" | "hostile") {
                mob.brain.as_mut().unwrap().memories.set_with_ttl(
                    MemoryType::HuntingCooldown,
                    MemoryValue::Bool(true),
                    40,
                );
            }
        });
        let other = match scene {
            "idle" => None,
            "baby" => Some(MobType::Axolotl),
            "hostile" => Some(MobType::Guardian),
            "cooldown" | "fight" | "recover" | "edge" | "far" => Some(MobType::Squid),
            _ => unreachable!(),
        }
        .map(|kind| {
            let x = match scene {
                "recover" => 9.5,
                "edge" => 5.125,
                "far" => 8.625,
                _ => 5.5,
            };
            let mut other = Entity::by_mob_type(kind, Vec3::new(x, 62.0, 0.5));
            other.in_water = scene != "recover"
                && !(scene == "edge" && self.break_test.as_deref() == Some("axolotl_water"));
            level.entities.spawn(other)
        });
        if case.frames.len() != 241 {
            self.mismatch(format!(
                "{}: expected 241 frames, got {}",
                case.name,
                case.frames.len()
            ));
        }
        let before = self.mismatches.len();
        if matches!(scene, "edge" | "far")
            && case
                .frames
                .iter()
                .any(|f| f.brain.contains("nearest_attackable="))
                != (scene == "edge")
        {
            self.mismatch(format!("{}: unexpected prey memory", case.name));
        }
        for (tick, expected) in case.frames.iter().enumerate() {
            ticks.set_time(1000 + tick as i64);
            if scene == "recover" && tick == 5 {
                level.entities.with_mut(uid, |entity| {
                    let memory = &mut entity
                        .kind
                        .mob_mut()
                        .unwrap()
                        .brain
                        .as_mut()
                        .unwrap()
                        .memories;
                    memory.set(
                        MemoryType::HurtByEntity,
                        MemoryValue::Entity(other.unwrap()),
                    );
                    memory.set(MemoryType::PlayDeadTicks, MemoryValue::Int(200));
                });
            }
            if scene == "fight" && tick == 55 {
                level.entities.with_mut(other.unwrap(), |entity| {
                    entity.kind.mob_mut().unwrap().health = 0.0
                });
            }
            if tick != 0 {
                axolotl::brain_step_for_oracle(&mut World::new(&mut level, &mut ticks), uid);
            }
            let mut actual = snapshot(&level, uid);
            let label = if tick == 1 && self.break_test.as_deref() == Some("axolotl_brain_tick") {
                actual.sensors[3] += 1;
                "axolotl_brain_tick: "
            } else {
                ""
            };
            if actual != *expected {
                self.mismatch(format!(
                    "{label}{} tick {tick}: official {expected:?}, Bamboo {actual:?}",
                    case.name
                ));
            }
            self.steps += 1;
        }
        self.label_break(
            before,
            &[("axolotl_water", "axolotl_brain_edge")],
            &case.name,
        );
    }
}
