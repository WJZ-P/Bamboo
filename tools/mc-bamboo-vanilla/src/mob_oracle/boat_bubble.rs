//! 船在气泡柱上的对拍：`AbstractBoat.onAboveBubbleColumn` 的随机数和 `SPLASH`、
//! `Entity.onInsideBubbleColumn`、落回水面的 `doWaterSplashEffect`；再加水里漂和冰上滑的两道，
//! 看服务端自己跑的 `Entity.move` 发的 `SWIM` / `STEP`。官方侧场景见 `MobOracle.playBoatBubble`；
//! 两侧都不滤事件。
//!
//! Oracle replays for a boat on bubble columns: the draws and `SPLASH` of
//! `AbstractBoat.onAboveBubbleColumn`, `Entity.onInsideBubbleColumn` and the
//! `doWaterSplashEffect` on falling back, plus a boat drifting on water and one sliding on ice
//! for the `SWIM` / `STEP` of a server-run `Entity.move`. The reference scene is
//! `MobOracle.playBoatBubble`; neither side filters events.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BoatBubbleCase {
    name: String,
    /// 每刻的位置和速度位模式，再加船的随机源状态。
    /// Per-tick position and velocity bits plus the boat's random state.
    frames: Vec<[i64; 7]>,
    /// `刻:事件:有无来源`。 / `tick:event:has-source`.
    events: Vec<String>,
    next_random: i32,
}

impl Report {
    /// 船在气泡柱上逐刻漂浮。
    ///
    /// Tick a boat floating over bubble columns.
    pub(super) fn replay_boat_bubble(&mut self, case: &BoatBubbleCase) {
        use mc_bamboo_blocks::{
            BlockTicks, World,
            entity::{Entity, JavaRandom},
            state::DRAG,
        };
        use mc_bamboo_data::{blocks, registries::entity_type as ids};

        self.cases += 1;
        let name = case.name.as_str();
        let down = name == "boat_bubble_down";
        let edge = name == "boat_bubble_edge";
        // 没有气泡柱的两道：水里漂（`SWIM`）和冰上滑（`STEP`）。
        // Two cases without columns: drifting on water (`SWIM`) and sliding on ice (`STEP`).
        let drift = name == "boat_bubble_drift";
        let slide = name == "boat_bubble_slide";
        let mut level = super::arrow_deflect::projectile_level(1 << 24);
        let column = BlockState(blocks::BUBBLE_COLUMN).with(DRAG, down);
        if slide {
            for x in -4_i32..=4 {
                for z in -4_i32..=40 {
                    level
                        .blocks
                        .insert(BlockPos::new(x, 63, z), BlockState(blocks::ICE));
                }
            }
        }
        for x in (-4_i32..=4).filter(|_| !slide) {
            for z in -4_i32..=4 {
                let in_column = !drift
                    && if edge {
                        x == 0 && z == 0
                    } else {
                        x.abs() <= 1 && z.abs() <= 1
                    };
                let floor = match (in_column, down) {
                    (false, _) => blocks::STONE,
                    (true, true) => blocks::MAGMA_BLOCK,
                    (true, false) => blocks::SOUL_SAND,
                };
                level
                    .blocks
                    .insert(BlockPos::new(x, 60, z), BlockState(floor));
                for y in 61..=64 {
                    let state = if in_column {
                        column
                    } else {
                        BlockState(blocks::WATER)
                    };
                    level.blocks.insert(BlockPos::new(x, y, z), state);
                }
            }
        }
        level.game_event_listeners.observed = Some(Vec::new());
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let uid = {
            let mut world = World::new(&mut level, &mut ticks);
            let (position, delta) = if drift || slide {
                let y = if slide { 64.0 } else { 64.9 };
                (Vec3::new(0.5, y, -3.5), Vec3::new(0.0, 0.0, 0.5))
            } else {
                let x = if edge { 1.0 } else { 0.5 };
                (Vec3::new(x, 64.9, 0.5), Vec3::default())
            };
            let uid = world.spawn_entity(Entity::boat(ids::OAK_BOAT, position));
            world.with_entity_mut(uid, &mut |entity| {
                entity.random = JavaRandom::new(4242);
                entity.delta = delta;
            });
            uid
        };

        let mut events = Vec::new();
        for (index, expected) in case.frames.iter().enumerate() {
            let tick = index as i64 + 1;
            ticks.set_time(1000 + tick);
            {
                let mut world = World::new(&mut level, &mut ticks);
                world.tick_entities();
                let _ = world.drain_effects();
            }
            for (event, _, context) in level
                .game_event_listeners
                .observed
                .as_mut()
                .map(std::mem::take)
                .unwrap_or_default()
            {
                events.push(format!(
                    "{tick}:minecraft:{}:{}",
                    event.name(),
                    u8::from(context.source_entity.is_some())
                ));
            }
            let Some(boat) = level.entities.get(uid) else {
                self.mismatch(format!("{name} tick {tick}: the boat is gone"));
                return;
            };
            let ours = [
                boat.position.x.to_bits() as i64,
                boat.position.y.to_bits() as i64,
                boat.position.z.to_bits() as i64,
                boat.delta.x.to_bits() as i64,
                boat.delta.y.to_bits() as i64,
                boat.delta.z.to_bits() as i64,
                boat.random.state(),
            ];
            self.steps += 1;
            if &ours != expected {
                let show = |bits: &[i64; 7]| {
                    let mut motion = [0.0; 6];
                    for (value, bits) in motion.iter_mut().zip(bits) {
                        *value = f64::from_bits(*bits as u64);
                    }
                    (motion, bits[6])
                };
                self.mismatch(format!(
                    "{name} tick {tick}: official {:?}, bamboo {:?}",
                    show(expected),
                    show(&ours)
                ));
                return;
            }
        }
        self.steps += 1;
        if events != case.events {
            self.mismatch(format!(
                "{name} events: official {:?}, bamboo {events:?}",
                case.events
            ));
        }
        self.steps += 1;
        let next = level
            .entities
            .get(uid)
            .map(|mut boat| boat.random.next_int());
        if next != Some(case.next_random) {
            self.mismatch(format!(
                "{name} nextRandom: official {}, bamboo {next:?}",
                case.next_random
            ));
        }
    }
}
