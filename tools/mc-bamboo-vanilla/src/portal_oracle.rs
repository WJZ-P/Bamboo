//! 下界传送门的对拍（多维度 D7）。
//!
//! `PortalOracle.java` 在假世界里按种子造地形，跑官方 `PortalForcer.createPortal`、
//! `BlockUtil.getLargestRectangleAround` 和 `PortalShape.getRelativePosition`；这里用同一个
//! `java.util.Random` 序列造同样的地形，跑 `mc_bamboo_blocks::portal_travel` 的
//! `create_portal`、`largest_rectangle_around`、`relative_position`，逐项比较：写的每一格（位置、
//! 方块、标志、先后）、建出的矩形、门里的最大矩形、相对位置（逐位）。
//!
//! `--break-self-test` 在 Bamboo 一侧改坏三处（高度图低两格、矩形两条边对调、相对位置不扣实体
//! 宽度），确认都被抓到。
//!
//! Nether portal oracle (multi-dimension D7): vanilla `createPortal`,
//! `getLargestRectangleAround` and `getRelativePosition` on seeded terrain
//! against Bamboo's pure functions.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

use mc_bamboo_blocks::{
    BlockState,
    entity::JavaRandom,
    portal_travel::{self, FoundRectangle, PortalLevel},
    state::HORIZONTAL_AXIS,
    world_border::WorldBorder,
};
use mc_bamboo_core::{Axis, BlockPos, DimId, Vec3};
use mc_bamboo_data::{blocks, dimension::DimensionFacts, tags::block_tags};
use serde_json::{Value, json};

use crate::oracle::collect_log;

const USAGE: &str = "usage: portal-oracle <java> [--break-self-test] [--show N]";
const DEFAULT_SHOW: usize = 8;
/// 和 `PortalOracle.SEED` 一样。 / Same as `PortalOracle.SEED`.
const SEED: i64 = 7_000_003;

/// Bamboo 一侧的改坏（`--break-self-test`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Break {
    HeightmapDown,
    SwapSides,
    IgnoreWidth,
}

/// 假的目标维度：方块表、高度范围、缺省边界。
struct Level {
    blocks: HashMap<BlockPos, BlockState>,
    min_y: i32,
    max_y: i32,
    logical_height: i32,
    border: WorldBorder,
    heightmap_bias: i32,
}

impl PortalLevel for Level {
    fn block_state(&self, pos: BlockPos) -> BlockState {
        self.blocks
            .get(&pos)
            .copied()
            .unwrap_or(BlockState(blocks::AIR))
    }

    fn motion_blocking_height(&self, x: i32, z: i32) -> i32 {
        for y in (self.min_y..=self.max_y).rev() {
            let state = self.block_state(BlockPos::new(x, y, z));
            if state.is_tagged(block_tags::BLOCKS_MOTION_IN_HEIGHTMAP) || !state.fluid().is_empty()
            {
                return y + 1 + self.heightmap_bias;
            }
        }
        self.min_y
    }

    fn min_y(&self) -> i32 {
        self.min_y
    }

    fn max_y(&self) -> i32 {
        self.max_y
    }

    fn logical_height(&self) -> i32 {
        self.logical_height
    }

    fn border(&self) -> WorldBorder {
        self.border.clone()
    }
}

/// `PortalOracle.Scene.build`，取随机数的顺序一模一样。
fn build_scene(random: &mut JavaRandom, level: &mut Level, in_nether: bool) -> (BlockPos, Axis) {
    let tx = random.next_int_bounded(200) - 100;
    let tz = random.next_int_bounded(200) - 100;
    let base = if in_nether {
        30 + random.next_int_bounded(60)
    } else {
        50 + random.next_int_bounded(30)
    };
    let ty = random.next_int_bounded(260) - 80;
    let axis = if random.next_boolean() {
        Axis::X
    } else {
        Axis::Z
    };
    let style = random.next_int_bounded(4);
    let ground = BlockState(if in_nether {
        blocks::NETHERRACK
    } else {
        blocks::STONE
    });
    let fluid = BlockState(if in_nether {
        blocks::LAVA
    } else {
        blocks::WATER
    });
    for x in tx - 20..=tx + 20 {
        for z in tz - 20..=tz + 20 {
            let top = match style {
                1 => base + random.next_int_bounded(5),
                3 => base + 40,
                _ => base,
            };
            for y in top - 6..=top {
                level.blocks.insert(BlockPos::new(x, y, z), ground);
            }
            if style == 2 {
                for y in top + 1..=top + 3 {
                    level.blocks.insert(BlockPos::new(x, y, z), fluid);
                }
            }
            if in_nether {
                level
                    .blocks
                    .insert(BlockPos::new(x, 127, z), BlockState(blocks::BEDROCK));
            }
        }
    }
    (BlockPos::new(tx, ty, tz), axis)
}

fn describe(state: BlockState) -> String {
    let name = if state.is(blocks::OBSIDIAN) {
        "minecraft:obsidian"
    } else if state.is(blocks::AIR) {
        "minecraft:air"
    } else if state.is(blocks::NETHER_PORTAL) {
        return match state.get(HORIZONTAL_AXIS) {
            Axis::Z => "minecraft:nether_portal[axis=z]".to_owned(),
            _ => "minecraft:nether_portal[axis=x]".to_owned(),
        };
    } else {
        "?"
    };
    name.to_owned()
}

fn rectangle(rect: FoundRectangle) -> Value {
    json!([
        rect.min_corner.x,
        rect.min_corner.y,
        rect.min_corner.z,
        rect.axis1_size,
        rect.axis2_size
    ])
}

/// 一个场景在 Bamboo 一侧的结果，键和 Java 一侧一样。
fn bamboo_case(index: i64, which: Option<Break>) -> Value {
    let mut random =
        JavaRandom::new(SEED.wrapping_add(index.wrapping_mul(0x9E37_79B9_7F4A_7C15_u64 as i64)));
    let in_nether = random.next_int_bounded(2) == 0;
    let facts = DimensionFacts::of(if in_nether {
        DimId::Nether
    } else {
        DimId::Overworld
    });
    let mut level = Level {
        blocks: HashMap::new(),
        min_y: facts.min_y,
        max_y: facts.min_y + facts.height - 1,
        logical_height: facts.logical_height,
        border: WorldBorder::default(),
        heightmap_bias: if which == Some(Break::HeightmapDown) {
            -2
        } else {
            0
        },
    };
    let (target, axis) = build_scene(&mut random, &mut level, in_nether);
    let axis_name = if axis == Axis::X { "x" } else { "z" };
    let mut out = json!({
        "case": index,
        "dim": if in_nether { "nether" } else { "overworld" },
        "target": [target.x, target.y, target.z],
        "axis": axis_name,
    });
    let Some((writes, mut rect)) = portal_travel::create_portal(&level, target, axis) else {
        out["writes"] = json!([]);
        out["rect"] = Value::Null;
        return out;
    };
    out["writes"] = Value::Array(
        writes
            .iter()
            .map(|write| {
                json!([
                    write.pos.x,
                    write.pos.y,
                    write.pos.z,
                    describe(write.state),
                    if write.update { 3 } else { 18 }
                ])
            })
            .collect(),
    );
    for write in &writes {
        level.blocks.insert(write.pos, write.state);
    }
    if which == Some(Break::SwapSides) {
        std::mem::swap(&mut rect.axis1_size, &mut rect.axis2_size);
    }
    out["rect"] = rectangle(rect);
    let step = |pos: BlockPos, n: i32| match axis {
        Axis::X => pos.offset(n, 0, 0),
        _ => pos.offset(0, 0, n),
    };
    let cell =
        step(rect.min_corner, random.next_int_bounded(2)).offset(0, random.next_int_bounded(3), 0);
    let state = level.block_state(cell);
    let around = portal_travel::largest_rectangle_around(cell, axis, 21, Axis::Y, 21, |at| {
        level.block_state(at) == state
    });
    let spot = Vec3::new(
        f64::from(cell.x) + random.next_double(),
        f64::from(cell.y) + random.next_double(),
        f64::from(cell.z) + random.next_double(),
    );
    let width = 0.25 + random.next_int_bounded(8) as f32 * 0.25;
    let height = 0.5 + random.next_int_bounded(8) as f32 * 0.5;
    let width = if which == Some(Break::IgnoreWidth) {
        0.0
    } else {
        width
    };
    let relative = portal_travel::relative_position(around, axis, spot, width, height);
    out["around"] = rectangle(around);
    out["relative"] = json!([relative.x, relative.y, relative.z]);
    out
}

pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let mut show = DEFAULT_SHOW;
    let mut break_self_test = false;
    let mut rest = args.iter();
    while let Some(&arg) = rest.next() {
        match arg {
            "--break-self-test" => break_self_test = true,
            "--show" => {
                show = rest
                    .next()
                    .and_then(|value| value.parse().ok())
                    .ok_or(USAGE)?;
            }
            _ => return Err(USAGE.to_owned()),
        }
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run java: {error}"))?;
    let log = collect_log(&mut child)?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;
    let mut lines = Vec::new();
    for line in BufReader::new(stdout).lines() {
        let line = line.map_err(|error| format!("cannot read java output: {error}"))?;
        lines.push(
            serde_json::from_str::<Value>(&line)
                .map_err(|error| format!("bad JSON {line}: {error}"))?,
        );
    }
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for java: {error}"))?;
    let log = log.recv().unwrap_or_default().join("\n");
    if !status.success() || lines.is_empty() {
        return Err(format!("PortalOracle.java failed: {status}\n{log}"));
    }
    let compare = |which: Option<Break>, show: usize| -> (usize, usize) {
        let (mut checks, mut mismatches) = (0, 0);
        for official in &lines {
            let index = official["case"].as_i64().unwrap_or(-1);
            let bamboo = bamboo_case(index, which);
            for key in [
                "dim", "target", "axis", "writes", "rect", "around", "relative",
            ] {
                checks += 1;
                let theirs = official.get(key).unwrap_or(&Value::Null);
                let ours = bamboo.get(key).unwrap_or(&Value::Null);
                if theirs != ours {
                    mismatches += 1;
                    if mismatches <= show {
                        eprintln!("case {index} {key}:\n  official {theirs}\n  bamboo   {ours}");
                    }
                }
            }
        }
        (checks, mismatches)
    };
    if break_self_test {
        let mut caught = Vec::new();
        for which in [Break::HeightmapDown, Break::SwapSides, Break::IgnoreWidth] {
            let (_, mismatches) = compare(Some(which), 0);
            caught.push(format!("{which:?}={mismatches}"));
            if mismatches == 0 {
                return Err(format!("portal-oracle break {which:?} was not caught"));
            }
        }
        println!("portal-oracle break checks: {}", caught.join(" "));
        return Ok(());
    }
    let (checks, mismatches) = compare(None, show);
    let built = lines.iter().filter(|line| !line["rect"].is_null()).count();
    let platforms = lines
        .iter()
        .filter(|line| line["writes"].to_string().contains("minecraft:air"))
        .count();
    let nether = lines.iter().filter(|line| line["dim"] == "nether").count();
    println!("portal-oracle: {platforms} cases fell back to a platform, {nether} in the nether");
    println!(
        "portal-oracle: {} cases ({built} built), {checks} checks, {mismatches} mismatches",
        lines.len()
    );
    if mismatches > 0 {
        return Err(format!("portal-oracle: {mismatches} mismatches"));
    }
    Ok(())
}
