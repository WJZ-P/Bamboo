//! 直接重放寻路请求，逐个比较节点和搜索是否被截断。
//! Replay path requests directly and compare every node and the search cutoff.

use std::{
    collections::{HashMap, HashSet},
    process::Command,
};

use mc_bamboo_blocks::{
    BlockState,
    entity::{
        Entity,
        mob::{
            MobType,
            path::{
                PathRequest, enable_break_doors_for_oracle, find_path_with_random,
                inputs_for_oracle, mounted_inputs_for_oracle, walk_samples_for_oracle,
                walk_targets_for_oracle,
            },
        },
        view::{BlockSource, SourceView, ViewFacts},
    },
};
use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
use mc_bamboo_data::{PathType, version};
use serde::Deserialize;

const USAGE: &str = "usage: path-oracle <java> [--only PREFIX] [--break-self-test] [--show N]";

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Answer {
    reached: bool,
    target: [i32; 3],
    distance: i32,
    visited: u64,
    truncated: bool,
    // 坐标、类型、惩罚、g、h、f、累计距离、是否出堆，浮点数保留原始位。
    // Position, type, malus, g, h, f, walked distance and closed, using raw float bits.
    nodes: Vec<[i32; 10]>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Entry {
    Path(Case),
    Navigation(crate::mob_oracle::navigation::Case),
}

#[derive(Deserialize)]
struct Case {
    name: String,
    mob: String,
    fills: Vec<[i32; 7]>,
    missing: Option<[i32; 2]>,
    start: [i32; 3],
    grounded: bool,
    goal: [i32; 3],
    distance: f32,
    range: i32,
    limit: i32,
    multiplier: f32,
    breaker: bool,
    baby: bool,
    mount: Option<String>,
    passive: bool,
    neutral: bool,
    sample: bool,
    #[serde(flatten)]
    facts: Facts,
    result: Option<Answer>,
}

#[derive(Default, Debug, PartialEq, Deserialize)]
struct Facts {
    #[serde(rename = "nextRandom")]
    next_random: i64,
    samples: Vec<[i32; 5]>,
    targets: Vec<i64>,
    size: [i32; 2],
    borrowed: bool,
}

#[derive(Deserialize)]
struct End {
    version: String,
    protocol: i32,
    cases: usize,
}

struct Terrain {
    states: HashMap<BlockPos, BlockState>,
    missing: Option<[i32; 2]>,
    hard: bool,
}

impl BlockSource for Terrain {
    fn block_state(&self, pos: BlockPos) -> BlockState {
        if self.missing == Some([pos.x >> 4, pos.z >> 4]) {
            return BlockState(mc_bamboo_data::blocks::VOID_AIR);
        }
        self.states.get(&pos).copied().unwrap_or(BlockState::AIR)
    }

    fn chunk_loaded(&self, chunk: ChunkPos) -> bool {
        self.missing != Some([chunk.x, chunk.z])
    }

    fn facts(&self) -> ViewFacts {
        ViewFacts {
            difficulty: if self.hard { 3 } else { 2 },
            ..ViewFacts::default()
        }
    }
}

fn set_baby(entity: &mut Entity) {
    entity.with_mob(|me, mob| {
        if mob.mob_type.uses_baby_metadata() {
            mob.set_zombie_baby(true);
        } else {
            mob.age = -24_000;
        }
        me.dimensions = mob.dimensions();
        mob.eye_height = mob.mob_type.dimensions(true).2;
    });
}

impl Case {
    fn replay(&self, facts: &mut Facts) -> Result<Option<Answer>, String> {
        let mut states = HashMap::new();
        for &[x, y, z, end_x, end_y, end_z, state] in &self.fills {
            for i in x..=end_x {
                for j in y..=end_y {
                    for k in z..=end_z {
                        states.insert(BlockPos::new(i, j, k), BlockState(state as u32));
                    }
                }
            }
        }
        let view = SourceView::new(Terrain {
            states,
            missing: self.missing,
            hard: self.breaker,
        });
        let kind =
            MobType::by_name(&self.mob).ok_or_else(|| format!("unknown mob {}", self.mob))?;
        let [x, y, z] = self.start;
        let mut entity = Entity::by_mob_type(
            kind,
            Vec3::new(f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5),
        );
        entity.on_ground = self.grounded;
        if self.baby {
            set_baby(&mut entity);
        }
        if self.neutral {
            let mob = entity.kind.mob_mut().ok_or("missing mob")?;
            for hazard in [
                PathType::Fire,
                PathType::FireInNeighbor,
                PathType::Damaging,
                PathType::DamagingInNeighbor,
                PathType::DamageCautious,
                PathType::PowderSnow,
                PathType::OnTopOfPowderSnow,
                PathType::BigMobsCloseToDanger,
            ] {
                mob.malus.set(hazard, 0.0);
            }
        }
        if self.breaker {
            enable_break_doors_for_oracle(entity.kind.mob_mut().ok_or("missing zombie")?);
        }
        let (mob, flags) = if let Some(name) = &self.mount {
            let kind = MobType::by_name(name).ok_or("unknown mount")?;
            let mut mount = Entity::by_mob_type(kind, entity.position);
            mount.on_ground = self.grounded;
            let vehicle = mount.kind.mob_mut().ok_or("missing mount")?;
            vehicle.no_ai = self.passive;
            vehicle.chicken_jockey = kind == MobType::Chicken;
            mount.id = 2;
            entity.id = 1;
            entity.vehicle = Some(mount.id);
            mount.passengers.push(entity.id);
            let (mob, flags, borrowed) =
                mounted_inputs_for_oracle(&view, &mut entity, &mut mount).ok_or("missing rider")?;
            facts.borrowed = borrowed;
            (mob, flags)
        } else {
            inputs_for_oracle(&view, &mut entity).ok_or("missing navigation")?
        };
        facts.size = [mob.width.to_bits() as i32, mob.height.to_bits() as i32];
        let [x, y, z] = self.goal;
        let request = PathRequest {
            fly_start: None,
            mob,
            flags,
            target: BlockPos::new(x, y, z),
            max_distance_from_start: self.distance,
            reach_range: self.range,
            max_visited_nodes: self.limit,
            max_visited_nodes_multiplier: self.multiplier,
        };
        if self.name.starts_with("nether_") {
            facts.targets = walk_targets_for_oracle(
                &view,
                &mut entity,
                [7, 8, 14, 15, 16, 22, 23]
                    .into_iter()
                    .map(|x| BlockPos::new(x, 60, 2)),
            )
            .ok_or("missing target scorer")?;
        }
        if self.sample {
            facts.samples = walk_samples_for_oracle(
                &view,
                &request,
                (14..=16).flat_map(|x| (59..=61).map(move |y| BlockPos::new(x, y, 2))),
            );
        }
        let mut random = mc_bamboo_blocks::entity::JavaRandom::new(31);
        let (path, visited) = find_path_with_random(&view, &request, Some(&mut random));
        facts.next_random = random.next_long();
        let limit = (self.limit as f32 * self.multiplier) as i32;
        let bits = |v: f32| v.to_bits() as i32;
        Ok(path.map(|path| Answer {
            reached: path.reached,
            target: [path.target.x, path.target.y, path.target.z],
            distance: bits(path.dist_to_target),
            visited,
            truncated: visited >= limit.max(1) as u64,
            nodes: path
                .nodes
                .iter()
                .map(|n| {
                    [
                        n.x,
                        n.y,
                        n.z,
                        n.path_type as i32,
                        bits(n.cost_malus),
                        bits(n.g),
                        bits(n.h),
                        bits(n.f),
                        bits(n.walked_distance),
                        i32::from(n.closed),
                    ]
                })
                .collect(),
        }))
    }
}

/// 运行官方寻路器并检查同一份地形上的搜索结果。
/// Compare the official finder and local searches on identical terrain.
pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let mut args = args.iter();
    let mut prefix = "";
    let mut show = 10;
    let mut break_test = false;
    while let Some(&arg) = args.next() {
        match arg {
            "--only" => prefix = args.next().ok_or(USAGE)?,
            "--show" => {
                show = args
                    .next()
                    .ok_or(USAGE)?
                    .parse::<usize>()
                    .map_err(|_| USAGE)?
            }
            "--break-self-test" => break_test = true,
            _ => return Err(USAGE.to_owned()),
        }
    }
    let output = command.arg(prefix).output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "path-oracle failed: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let text = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
    let mut lines = text.lines();
    let end: End =
        serde_json::from_str(lines.next_back().ok_or("missing end")?).map_err(|e| e.to_string())?;
    if end.version != version::GAME_VERSION || end.protocol != version::PROTOCOL_VERSION {
        return Err(format!(
            "unexpected version {} ({})",
            end.version, end.protocol
        ));
    }
    let mut names = HashSet::new();
    let mut frame_count = 0;
    let mut follows = 0;
    let (mut nodes, mut reached, mut truncated, mut mismatches, mut broken) = (0, 0, 0, 0, 0);
    for line in lines {
        let entry: Entry = serde_json::from_str(line).map_err(|e| e.to_string())?;
        let case = match entry {
            Entry::Path(case) => case,
            Entry::Navigation(nav) => {
                if !nav.name.starts_with(prefix) || !names.insert(nav.name.clone()) {
                    return Err(format!("unexpected case {}", nav.name));
                }
                follows += 1;
                let (frames, corrupted, differences) =
                    nav.compare(break_test, show.saturating_sub(mismatches))?;
                frame_count += frames;
                broken += usize::from(corrupted);
                mismatches += differences;
                continue;
            }
        };
        if !case.name.starts_with(prefix) || !names.insert(case.name.clone()) {
            return Err(format!("unexpected case {}", case.name));
        }
        let mut facts = Facts::default();
        let mut actual = case.replay(&mut facts)?;
        if let Some(expected) = &case.result {
            nodes += expected.nodes.len();
            reached += usize::from(expected.reached);
            truncated += usize::from(expected.truncated);
        }
        if break_test
            && actual == case.result
            && facts == case.facts
            && let Some(path) = &mut actual
        {
            if case.name.starts_with("fly_") && case.name.ends_with("_sealed") {
                facts.next_random = mc_bamboo_blocks::entity::JavaRandom::new(31).next_long();
            } else if let Some(sample) = facts.samples.get_mut(4) {
                sample[4] ^= 1;
            } else if path.truncated {
                path.truncated = false;
            } else if let Some(node) = path.nodes.last_mut() {
                node[5] ^= 1;
            }
            broken += 1;
        }
        if facts != case.facts {
            if mismatches < show {
                println!(
                    "{} cells: official {:?}, Bamboo {:?}",
                    case.name, case.facts, facts
                );
            }
            mismatches += 1;
        }
        if actual != case.result {
            if mismatches < show {
                println!(
                    "{}: official {:?}, Bamboo {:?}",
                    case.name, case.result, actual
                );
            }
            mismatches += 1;
        }
    }
    if names.is_empty() || names.len() != end.cases {
        return Err(format!("expected {} paths, got {}", end.cases, names.len()));
    }
    if follows > 0 {
        println!("path-oracle navigation: {follows} cases, {frame_count} frames");
    }
    println!(
        "path-oracle: {} cases, {nodes} nodes, {reached} reached, {truncated} truncated, {mismatches} mismatches",
        names.len()
    );
    if break_test && broken > 0 && broken == mismatches {
        println!("path-oracle self-test: detector works ({broken} mismatches)");
    } else if break_test || mismatches != 0 {
        return Err("path-oracle comparison failed".to_owned());
    }
    Ok(())
}
