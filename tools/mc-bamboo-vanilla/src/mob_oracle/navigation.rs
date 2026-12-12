//! 固定目标后逐刻比较导航状态、移动控制和实体运动。
//! Compare navigation, movement control and motion after one fixed destination.

use mc_bamboo_blocks::entity::mob::{MobType, navigation::follow_for_oracle};

use super::*;

#[derive(Deserialize)]
pub(crate) struct Case {
    pub(crate) name: String,
    mob: String,
    fills: Vec<[i32; 7]>,
    start: [i32; 3],
    goal: [i32; 3],
    grounded: bool,
    speed: f64,
    pinned: f32,
    ticks: usize,
    changes: Vec<[i32; 6]>,
    accepted: bool,
    frames: Vec<Frame>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Frame {
    position: [i64; 3],
    velocity: [i64; 3],
    speed: i32,
    wanted: [i64; 4],
    modifier: i64,
    tick: i32,
    index: i32,
    nodes: Vec<i32>,
    reached: bool,
    done: bool,
    stuck: bool,
    waypoint: i32,
    last_stuck: i32,
    last_pos: [i64; 3],
    cached: [i32; 3],
    timer: i64,
    checked: i64,
    limit: i64,
    delayed: bool,
    recomputed: i64,
    nearby: [bool; 3],
}

fn bits(d: f64) -> i64 {
    d.to_bits() as i64
}

fn vector(v: Vec3) -> [i64; 3] {
    [bits(v.x), bits(v.y), bits(v.z)]
}

fn center([x, y, z]: [i32; 3]) -> Vec3 {
    Vec3::new(f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5)
}

fn capture(entity: &Entity) -> Frame {
    let mob = entity.kind.mob().expect("navigation owner");
    let nav = &mob.navigation;
    let path = nav.path.as_ref();
    let mover = &mob.mover;
    let cached = nav.timeout_cached_node;
    Frame {
        position: vector(entity.position),
        velocity: vector(entity.delta),
        speed: mob.speed.to_bits() as i32,
        wanted: [
            bits(mover.wanted_x),
            bits(mover.wanted_y),
            bits(mover.wanted_z),
            bits(mover.speed_modifier),
        ],
        modifier: bits(nav.speed_modifier),
        tick: nav.tick,
        index: path.map_or(-1, |p| p.next_node_index as i32),
        nodes: path
            .into_iter()
            .flat_map(|p| p.nodes.iter().flat_map(|n| [n.x, n.y, n.z]))
            .collect(),
        reached: path.is_some_and(|p| p.reached),
        done: nav.is_done(),
        stuck: nav.is_stuck,
        waypoint: nav.max_distance_to_waypoint.to_bits() as i32,
        last_stuck: nav.last_stuck_check,
        last_pos: vector(nav.last_stuck_check_pos),
        cached: [cached.x, cached.y, cached.z],
        timer: nav.timeout_timer,
        checked: nav.last_timeout_check,
        limit: bits(nav.timeout_limit),
        delayed: nav.has_delayed_recomputation,
        recomputed: nav.time_last_recompute,
        nearby: [
            BlockPos::new(15, 60, 2),
            BlockPos::new(19, 63, 2),
            BlockPos::new(0, 60, 2),
        ]
        .map(|pos| nav.should_recompute_path(entity.position, pos)),
    }
}

impl Case {
    /// 返回帧数、是否故意改坏以及不一致的帧数。
    /// Return frame count, deliberate corruption and number of mismatching frames.
    pub(crate) fn compare(
        &self,
        break_test: bool,
        show: usize,
    ) -> Result<(usize, bool, usize), String> {
        if self.frames.len() != self.ticks + 1 || self.ticks == 0 {
            return Err(format!("{} missing frames", self.name));
        }
        let mut level = water_mob::water_level(1, &[]);
        for &[x, y, z, end_x, end_y, end_z, state] in &self.fills {
            for i in x..=end_x {
                for j in y..=end_y {
                    for k in z..=end_z {
                        level
                            .blocks
                            .insert(BlockPos::new(i, j, k), BlockState(state as u32));
                    }
                }
            }
        }
        let kind = MobType::by_name(&self.mob).ok_or("unknown navigation owner")?;
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let uid = level
            .entities
            .spawn(Entity::by_mob_type(kind, center(self.start)));
        let mut world = World::new(&mut level, &mut ticks);
        let mut entity = world.take_entity_for_oracle(uid).ok_or("missing owner")?;
        entity.random = JavaRandom::new(31);
        entity.on_ground = self.grounded;
        entity.y_rot = 0.0;
        let mob = entity.kind.mob_mut().ok_or("not a mob")?;
        mob.y_head_rot = 0.0;
        mob.y_body_rot = 0.0;
        mob.goals.goals.clear();
        mob.target_goals.goals.clear();
        mob.speed = self.pinned;
        let accepted =
            follow_for_oracle(&world, &mut entity, Some((center(self.goal), self.speed)))
                .ok_or("missing navigator")?;
        world.put_entity_for_oracle(entity);
        if accepted != self.accepted {
            return Err(format!(
                "{} moveTo: official {}, Bamboo {accepted}",
                self.name, self.accepted
            ));
        }
        let mut mismatches = 0;
        let mut broken = false;
        for (i, expected) in self.frames.iter().enumerate() {
            if i > 0 {
                ticks.set_time(1000 + i as i64);
                let mut world = World::new(&mut level, &mut ticks);
                for &[tick, x, y, z, state, flags] in &self.changes {
                    if tick as usize == i
                        && !world.set_block(
                            BlockPos::new(x, y, z),
                            BlockState(state as u32),
                            flags as u32,
                        )
                    {
                        return Err(format!("{} failed block update at tick {i}", self.name));
                    }
                }
                if self.pinned > 0.0 {
                    let mut entity = world
                        .take_entity_for_oracle(uid)
                        .ok_or("missing pinned owner")?;
                    follow_for_oracle(&world, &mut entity, None).ok_or("missing navigator")?;
                    world.put_entity_for_oracle(entity);
                } else {
                    world.tick_entities();
                }
            }
            let mut actual = capture(&level.entities.get(uid).ok_or("lost navigator")?);
            if break_test && !broken && actual == *expected {
                if self.changes.is_empty() && i == 1 {
                    actual.index += 1;
                    broken = true;
                } else if self
                    .changes
                    .first()
                    .is_some_and(|change| change[0] as usize == i)
                {
                    actual.recomputed += 1;
                    broken = true;
                }
            }
            if actual != *expected {
                if mismatches < show {
                    println!(
                        "{} tick {i}: official {expected:?}, Bamboo {actual:?}",
                        self.name
                    );
                }
                mismatches += 1;
            }
        }
        Ok((self.frames.len(), broken, mismatches))
    }
}
