//! 下界传送门的对拍（多维度 D7 及后续补全）。
//!
//! `PortalOracle.java` 输出四类场景（每行 JSON 带 `"type"`）：
//! 1. `create`：按种子造地形，跑官方 `PortalForcer.createPortal`、`BlockUtil.getLargestRectangleAround`
//!    和 `PortalShape.getRelativePosition`；
//! 2. `closest`：在内存 `PoiManager` 上跑官方 `PortalForcer.findClosestPortalPosition`（距离平方、Y、
//!    边界、半径 16/128、水平轴属性和 POI 类型过滤）；
//! 3. `free`：在障碍物布局上跑官方 `PortalShape.findCollisionFreePosition`（出口防卡位）；
//! 4. `entity`：物品（`ItemEntity`）与生物（`Pig`）从下界穿到主世界（出口轴旋转 90°）的逐刻状态。
//!
//! `--break-self-test` 在 Bamboo 一侧对四类各做改坏确认：
//! - `HeightmapDown`、`SwapSides`、`IgnoreWidth`（建门 / 矩形 / 相对位置）；
//! - `ClosestIgnoresY`（找门丢掉按 Y 打破平局）；
//! - `SkipCollisionFree`（跳过出口防卡位）；
//! - `EntityWrongYaw`、`EntityWrongCooldown`（实体过门不转向 / 冷却错位）。
//!
//! Nether portal oracle: vanilla `createPortal`, `findClosestPortalPosition`,
//! `findCollisionFreePosition`, and tick-by-tick entity travel (item and pig)
//! against Bamboo, with break-self-tests for every category.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

use mc_bamboo_blocks::{
    BlockState, CollisionContext,
    entity::{
        JavaRandom,
        view::{BlockSource, SourceView, ViewFacts},
    },
    portal_travel::{self, FoundRectangle, PortalLevel},
    state::{HORIZONTAL_AXIS, SLAB_TYPE, SlabType},
    world_border::WorldBorder,
};
use mc_bamboo_core::{Axis, BlockPos, DimId, Vec3};
use mc_bamboo_data::{blocks, dimension::DimensionFacts, poi::poi_type_id, tags::block_tags};
use mc_bamboo_game::{PortalEntityKind, replay_entity_portal_travel};
use mc_bamboo_world::{
    LevelHeight,
    poi::{Occupancy, PoiStore},
};
use serde_json::{Value, json};

use crate::oracle::collect_log;

const USAGE: &str = "usage: portal-oracle <java> [--break-self-test] [--show N]";
const DEFAULT_SHOW: usize = 8;
/// 和 `PortalOracle.java` 的种子常量一致。 / Same seed constants as `PortalOracle.java`.
const SEED: i64 = 7_000_003;
const CLOSEST_SEED: i64 = 9_000_011;
const FREE_SEED: i64 = 11_000_023;
const ENTITY_TICKS: usize = 8;

/// Bamboo 一侧的改坏（`--break-self-test`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Break {
    HeightmapDown,
    SwapSides,
    IgnoreWidth,
    ClosestIgnoresY,
    SkipCollisionFree,
    EntityWrongYaw,
    EntityWrongCooldown,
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

/// 只读方块表视图，供 `find_collision_free_position` 使用。
struct MapSource {
    blocks: HashMap<BlockPos, BlockState>,
    facts: ViewFacts,
}

impl BlockSource for MapSource {
    fn block_state(&self, pos: BlockPos) -> BlockState {
        self.blocks
            .get(&pos)
            .copied()
            .unwrap_or(BlockState(blocks::AIR))
    }

    fn facts(&self) -> ViewFacts {
        self.facts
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

/// 1. 建门场景在 Bamboo 一侧的结果。
fn bamboo_create_case(index: i64, which: Option<Break>) -> Value {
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
        "type": "create",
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

/// 2. `findClosestPortalPosition` 在 Bamboo 一侧的结果。
fn bamboo_closest_case(index: i64, which: Option<Break>) -> Value {
    let mut random = JavaRandom::new(
        CLOSEST_SEED.wrapping_add(index.wrapping_mul(0x9E37_79B9_7F4A_7C15_u64 as i64)),
    );
    let to_nether = random.next_int_bounded(2) == 0;
    let radius = portal_travel::portal_search_radius(to_nether);
    let dim = if to_nether {
        DimId::Nether
    } else {
        DimId::Overworld
    };
    let facts = DimensionFacts::of(dim);
    let mut poi = PoiStore::with_height(LevelHeight::of(facts));
    let mut cell_blocks: HashMap<BlockPos, BlockState> = HashMap::new();
    let portal_kind = poi_type_id("minecraft:nether_portal").expect("有 nether_portal POI");
    let home_kind = poi_type_id("minecraft:home").expect("有 home POI");

    let ox = random.next_int_bounded(200) - 100;
    let oy = if to_nether {
        20 + random.next_int_bounded(80)
    } else {
        -20 + random.next_int_bounded(140)
    };
    let oz = random.next_int_bounded(200) - 100;
    let origin = BlockPos::new(ox, oy, oz);
    let mut border = WorldBorder::default();
    let shrunk = random.next_int_bounded(3) == 0;
    if shrunk {
        let cx = f64::from(ox + random.next_int_bounded(21) - 10);
        let cz = f64::from(oz + random.next_int_bounded(21) - 10);
        let size = f64::from(
            (if to_nether { 10 } else { 60 })
                + random.next_int_bounded(if to_nether { 24 } else { 180 }),
        );
        border.set_center(cx, cz);
        border.set_size(size);
    }
    let count = 6 + random.next_int_bounded(7);
    let force_empty = index % 8 == 7;
    let ensure_chunk = |poi: &mut PoiStore, pos: BlockPos| {
        if !poi.is_chunk_loaded(pos.chunk()) {
            poi.install_chunk(pos.chunk(), None);
        }
    };
    for i in 0..count {
        if i == 0 && !force_empty {
            let d = 2 + random.next_int_bounded((radius / 4).max(2));
            let hy = 1 + random.next_int_bounded(6);
            let high = BlockPos::new(ox + d, oy + hy, oz);
            let low = BlockPos::new(ox + d, oy - hy, oz);
            let ps = BlockState(blocks::NETHER_PORTAL);
            cell_blocks.insert(high, ps);
            cell_blocks.insert(low, ps);
            ensure_chunk(&mut poi, high);
            ensure_chunk(&mut poi, low);
            poi.add(high, portal_kind);
            poi.add(low, portal_kind);
            continue;
        }
        let (dx, dy, dz) = if i == 1 {
            (radius + 1, 0, 0)
        } else if i == 2 && !force_empty {
            (radius, 0, 0)
        } else {
            let span = radius + 6;
            (
                random.next_int_bounded(span * 2 + 1) - span,
                random.next_int_bounded(31) - 15,
                random.next_int_bounded(span * 2 + 1) - span,
            )
        };
        let at = BlockPos::new(ox + dx, oy + dy, oz + dz);
        let mut kind = random.next_int_bounded(6);
        if force_empty {
            kind = if i % 2 == 0 { 4 } else { 5 };
        }
        ensure_chunk(&mut poi, at);
        if kind == 4 {
            cell_blocks.insert(at, BlockState(blocks::STONE));
            poi.add(at, portal_kind);
        } else if kind == 5 {
            cell_blocks.insert(at, BlockState(blocks::NETHER_PORTAL));
            poi.add(at, home_kind);
        } else {
            let ax = if kind % 2 == 0 { Axis::X } else { Axis::Z };
            cell_blocks.insert(
                at,
                BlockState(blocks::NETHER_PORTAL).with(HORIZONTAL_AXIS, ax),
            );
            poi.add(at, portal_kind);
        }
    }

    let records = poi.get_in_square(|ty| ty == portal_kind, origin, radius, Occupancy::Any);
    let found = if which == Some(Break::ClosestIgnoresY) {
        // 改坏：等距时取 Y 更大的，而不是官方的 Y 更小。
        let mut best: Option<(i64, i32, BlockPos)> = None;
        for record in records {
            let pos = record.pos;
            if !border.is_within_bounds_pos(pos)
                || !cell_blocks
                    .get(&pos)
                    .copied()
                    .unwrap_or(BlockState(blocks::AIR))
                    .has(HORIZONTAL_AXIS)
            {
                continue;
            }
            let dx = i64::from(pos.x - origin.x);
            let dy = i64::from(pos.y - origin.y);
            let dz = i64::from(pos.z - origin.z);
            let dist = dx * dx + dy * dy + dz * dz;
            if best
                .as_ref()
                .is_none_or(|&(d, y, _)| dist < d || (dist == d && pos.y > y))
            {
                best = Some((dist, pos.y, pos));
            }
        }
        best.map(|(.., p)| p)
    } else {
        portal_travel::select_closest_portal(
            origin,
            to_nether,
            &border,
            records.into_iter().map(|r| r.pos),
            |pos| {
                cell_blocks
                    .get(&pos)
                    .copied()
                    .unwrap_or(BlockState(blocks::AIR))
                    .has(HORIZONTAL_AXIS)
            },
        )
    };
    json!({
        "type": "closest",
        "case": index,
        "nether": to_nether,
        "origin": [origin.x, origin.y, origin.z],
        "found": found.map(|p| json!([p.x, p.y, p.z])).unwrap_or(Value::Null),
    })
}

/// 3. `findCollisionFreePosition` 在 Bamboo 一侧的结果。
fn bamboo_free_case(index: i64, which: Option<Break>) -> Value {
    let sizes: [(f32, f32); 6] = [
        (0.25, 0.25),
        (0.6, 1.8),
        (0.9, 0.9),
        (1.4, 2.7),
        (4.5, 1.8),
        (0.6, 4.5),
    ];
    let obstacles: [BlockState; 5] = [
        BlockState(blocks::STONE),
        BlockState(blocks::OBSIDIAN),
        BlockState(blocks::STONE_SLAB).with(SLAB_TYPE, SlabType::Bottom),
        BlockState(blocks::STONE_SLAB).with(SLAB_TYPE, SlabType::Top),
        BlockState(blocks::OAK_FENCE),
    ];
    let mut random = JavaRandom::new(
        FREE_SEED.wrapping_add(index.wrapping_mul(0x9E37_79B9_7F4A_7C15_u64 as i64)),
    );
    let mut map: HashMap<BlockPos, BlockState> = HashMap::new();
    let bx = random.next_int_bounded(40) - 20;
    let by = 64;
    let bz = random.next_int_bounded(40) - 20;
    let style = index % 6;
    let size = sizes[random.next_int_bounded(sizes.len() as i32) as usize];
    let px = f64::from(bx) + 0.1 + random.next_double() * 0.8;
    let py = f64::from(by) + random.next_double() * 0.4;
    let pz = f64::from(bz) + 0.1 + random.next_double() * 0.8;
    for dx in -3..=3 {
        for dz in -3..=3 {
            map.insert(
                BlockPos::new(bx + dx, by - 1, bz + dz),
                BlockState(blocks::STONE),
            );
        }
    }
    match style {
        1 => {
            let side = random.next_int_bounded(4);
            let ox = if side == 0 {
                1
            } else if side == 1 {
                -1
            } else {
                0
            };
            let oz = if side == 2 {
                1
            } else if side == 3 {
                -1
            } else {
                0
            };
            for dy in 0..=3 {
                map.insert(
                    BlockPos::new(bx + ox, by + dy, bz + oz),
                    BlockState(blocks::OBSIDIAN),
                );
            }
        }
        2 => {
            let roof = obstacles[random.next_int_bounded(obstacles.len() as i32) as usize];
            for dx in -1..=1 {
                for dz in -1..=1 {
                    map.insert(BlockPos::new(bx + dx, by + 2, bz + dz), roof);
                }
            }
        }
        3 => {
            for _ in 0..10 {
                let dx = random.next_int_bounded(5) - 2;
                let dy = random.next_int_bounded(4);
                let dz = random.next_int_bounded(5) - 2;
                let block = obstacles[random.next_int_bounded(obstacles.len() as i32) as usize];
                map.insert(BlockPos::new(bx + dx, by + dy, bz + dz), block);
            }
        }
        4 => {
            for dx in -2..=2 {
                for dy in 0..=4 {
                    for dz in -2..=2 {
                        map.insert(
                            BlockPos::new(bx + dx, by + dy, bz + dz),
                            BlockState(blocks::STONE),
                        );
                    }
                }
            }
        }
        5 => {
            map.insert(
                BlockPos::new(bx, by, bz),
                BlockState(blocks::STONE_SLAB).with(SLAB_TYPE, SlabType::Bottom),
            );
            map.insert(BlockPos::new(bx + 1, by, bz), BlockState(blocks::OBSIDIAN));
            map.insert(
                BlockPos::new(bx + 1, by + 1, bz),
                BlockState(blocks::OBSIDIAN),
            );
        }
        _ => {}
    }
    let input = Vec3::new(px, py, pz);
    let free = if which == Some(Break::SkipCollisionFree) {
        input
    } else {
        let view = SourceView::new(MapSource {
            blocks: map,
            facts: ViewFacts::default(),
        });
        portal_travel::find_collision_free_position(&view, input, size, CollisionContext::Empty)
    };
    json!({
        "type": "free",
        "case": index,
        "pos": [free.x, free.y, free.z],
    })
}

/// 4. 实体过门逐刻结果在 Bamboo 一侧的重放。
fn bamboo_entity_case(kind_name: &str, which: Option<Break>) -> Result<Value, String> {
    let kind = match kind_name {
        "item" => PortalEntityKind::Item,
        "pig" => PortalEntityKind::Pig,
        other => return Err(format!("unknown entity kind {other}")),
    };
    let mut ticks = replay_entity_portal_travel(kind, ENTITY_TICKS);
    if which == Some(Break::EntityWrongYaw) {
        for snap in &mut ticks {
            if snap.dim == DimId::Overworld {
                snap.yaw -= 90.0;
            }
        }
    } else if which == Some(Break::EntityWrongCooldown) {
        for snap in &mut ticks {
            if snap.cooldown > 0 {
                snap.cooldown -= 1;
            }
        }
    }
    let json_ticks: Vec<Value> = ticks
        .into_iter()
        .map(|t| {
            json!({
                "tick": t.tick,
                "dim": if t.dim == DimId::Overworld { "overworld" } else { "nether" },
                "pos": t.pos,
                "vel": t.vel,
                "yaw": t.yaw,
                "cooldown": t.cooldown,
                "in_portal": t.in_portal,
            })
        })
        .collect();
    Ok(json!({
        "type": "entity",
        "kind": kind_name,
        "ticks": json_ticks,
    }))
}

/// 比较两个三维浮点数组，允许 1e-9 的末位平台浮点误差。
fn vec3_close(a: &Value, b: &Value, eps: f64) -> bool {
    let (Some(aa), Some(bb)) = (a.as_array(), b.as_array()) else {
        return a == b;
    };
    if aa.len() != 3 || bb.len() != 3 {
        return a == b;
    }
    aa.iter()
        .zip(bb.iter())
        .all(|(x, y)| match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => (x - y).abs() <= eps,
            _ => x == y,
        })
}

fn compare_all(
    lines: &[Value],
    which: Option<Break>,
    show: usize,
) -> Result<(usize, usize), String> {
    let (mut checks, mut mismatches) = (0, 0);
    let mut record = |label: String, theirs: &Value, ours: &Value, close: bool| {
        checks += 1;
        let ok = if close {
            vec3_close(theirs, ours, 1e-9)
        } else {
            theirs == ours
        };
        if !ok {
            mismatches += 1;
            if mismatches <= show {
                eprintln!("{label}:\n  official {theirs}\n  bamboo   {ours}");
            }
        }
    };
    for official in lines {
        match official["type"].as_str() {
            Some("create") => {
                let index = official["case"].as_i64().unwrap_or(-1);
                let bamboo = bamboo_create_case(index, which);
                for key in [
                    "dim", "target", "axis", "writes", "rect", "around", "relative",
                ] {
                    let theirs = official.get(key).unwrap_or(&Value::Null);
                    let ours = bamboo.get(key).unwrap_or(&Value::Null);
                    record(format!("create {index} {key}"), theirs, ours, false);
                }
            }
            Some("closest") => {
                let index = official["case"].as_i64().unwrap_or(-1);
                let bamboo = bamboo_closest_case(index, which);
                for key in ["nether", "origin", "found"] {
                    let theirs = official.get(key).unwrap_or(&Value::Null);
                    let ours = bamboo.get(key).unwrap_or(&Value::Null);
                    record(format!("closest {index} {key}"), theirs, ours, false);
                }
            }
            Some("free") => {
                let index = official["case"].as_i64().unwrap_or(-1);
                let bamboo = bamboo_free_case(index, which);
                let theirs = official.get("pos").unwrap_or(&Value::Null);
                let ours = bamboo.get("pos").unwrap_or(&Value::Null);
                record(format!("free {index} pos"), theirs, ours, true);
            }
            Some("entity") => {
                let kind = official["kind"]
                    .as_str()
                    .ok_or("entity case missing kind")?;
                let bamboo = bamboo_entity_case(kind, which)?;
                let theirs_ticks = official["ticks"]
                    .as_array()
                    .ok_or("official entity ticks missing")?;
                let ours_ticks = bamboo["ticks"]
                    .as_array()
                    .ok_or("bamboo entity ticks missing")?;
                record(
                    format!("entity {kind} len"),
                    &json!(theirs_ticks.len()),
                    &json!(ours_ticks.len()),
                    false,
                );
                for (i, (t, o)) in theirs_ticks.iter().zip(ours_ticks.iter()).enumerate() {
                    for (key, close) in [
                        ("dim", false),
                        ("pos", true),
                        ("vel", true),
                        ("yaw", false),
                        ("cooldown", false),
                        ("in_portal", false),
                    ] {
                        let tv = t.get(key).unwrap_or(&Value::Null);
                        let ov = o.get(key).unwrap_or(&Value::Null);
                        record(format!("entity {kind} tick {i} {key}"), tv, ov, close);
                    }
                }
            }
            other => return Err(format!("unknown portal-oracle line type {other:?}")),
        }
    }
    Ok((checks, mismatches))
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
    if break_self_test {
        let mut caught = Vec::new();
        for which in [
            Break::HeightmapDown,
            Break::SwapSides,
            Break::IgnoreWidth,
            Break::ClosestIgnoresY,
            Break::SkipCollisionFree,
            Break::EntityWrongYaw,
            Break::EntityWrongCooldown,
        ] {
            let (_, mismatches) = compare_all(&lines, Some(which), 0)?;
            caught.push(format!("{which:?}={mismatches}"));
            if mismatches == 0 {
                return Err(format!("portal-oracle break {which:?} was not caught"));
            }
        }
        println!("portal-oracle break checks: {}", caught.join(" "));
        return Ok(());
    }
    let (checks, mismatches) = compare_all(&lines, None, show)?;
    let creates: Vec<&Value> = lines.iter().filter(|l| l["type"] == "create").collect();
    let built = creates
        .iter()
        .filter(|line| !line["rect"].is_null())
        .count();
    let platforms = creates
        .iter()
        .filter(|line| line["writes"].to_string().contains("minecraft:air"))
        .count();
    let nether = creates
        .iter()
        .filter(|line| line["dim"] == "nether")
        .count();
    let closest_n = lines.iter().filter(|l| l["type"] == "closest").count();
    let free_n = lines.iter().filter(|l| l["type"] == "free").count();
    let entity_n = lines.iter().filter(|l| l["type"] == "entity").count();
    println!(
        "portal-oracle: create={} ({built} built, {platforms} platform fallback, {nether} nether), closest={closest_n}, free={free_n}, entity={entity_n}",
        creates.len()
    );
    println!(
        "portal-oracle: {} cases, {checks} checks, {mismatches} mismatches",
        lines.len()
    );
    if mismatches > 0 {
        return Err(format!("portal-oracle: {mismatches} mismatches"));
    }
    Ok(())
}
