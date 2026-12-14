//! 寻路结果的金样：一片带各种路径类型的随机地形上，多种体型和求值器发出的请求，
//! 结果（节点序列的全部字段、展开数）压成一个摘要，必须和记下来的值逐位相同。
//!
//! 搜索内部的缓存、节点表、开放表怎么改都不许改变这个摘要；官方行为真的变了才更新它。
//!
//! Golden pathfinding results: requests from several body sizes and evaluators over a
//! random terrain with many path types. The results (every field of every node and the
//! visited counts) fold into one digest that must stay bit-identical. Internal caches,
//! node tables and open lists may change freely; only a real behaviour change may
//! update the digest.

use std::collections::HashMap;

use mc_bamboo_core::{BlockPos, ChunkPos, Direction, LightLayer, Vec3};
use mc_bamboo_data::{PathType, blocks};

use super::{
    EvaluatorFlags, Malus, MultiTargetPathRequest, Path, PathMob, PathRequest,
    find_path_to_targets, find_path_with_nodes,
};
use crate::{
    BlockGameRules, BlockHit,
    entity::{
        ctx::BlockView,
        view::{BlockSource, SourceView, ViewFacts},
    },
    shape::{Aabb, CollisionContext, EntityContext},
    state::{BlockState, FluidState, SupportType},
};

/// `SplitMix64`，地形和请求都从它取数，换平台也一样。
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u32) -> i32 {
        (self.next() % u64::from(bound)) as i32
    }

    fn range(&mut self, low: i32, high: i32) -> i32 {
        low + self.below((high - low + 1) as u32)
    }

    fn chance(&mut self, per_mille: u32) -> bool {
        (self.next() % 1000) < u64::from(per_mille)
    }
}

/// 一片随机地形：起伏的地面、坑、墙、栅栏、门、水、岩浆和各种有危险邻居的方块。
struct Terrain {
    cells: HashMap<BlockPos, BlockState>,
    ground: HashMap<(i32, i32), i32>,
    /// 有危险邻居方块的段（没登记的格子是空气，不危险）。
    dangerous_sections: std::collections::HashSet<(i32, i32, i32)>,
}

const HALF: i32 = 36;

impl Terrain {
    fn new(seed: u64, base: i32) -> Self {
        let mut rng = Rng(seed);
        let mut cells = HashMap::new();
        let mut ground = HashMap::new();
        // 每 4×4 一块的基准高度，再逐格抖一格。
        // A base height per 4×4 patch, jittered by one per cell.
        let mut patch = HashMap::new();
        for px in -(HALF / 4 + 1)..=HALF / 4 + 1 {
            for pz in -(HALF / 4 + 1)..=HALF / 4 + 1 {
                patch.insert((px, pz), rng.range(0, 3));
            }
        }
        for x in -HALF..=HALF {
            for z in -HALF..=HALF {
                let mut top = base + patch[&(x.div_euclid(4), z.div_euclid(4))];
                if rng.chance(150) {
                    top += rng.range(-1, 1);
                }
                if rng.chance(12) {
                    // 坑：比摔落距离还深的也有。
                    // Pits, some deeper than the fall distance.
                    top -= rng.range(2, 6);
                }
                for y in base - 8..top {
                    cells.insert(BlockPos::new(x, y, z), BlockState(blocks::STONE));
                }
                let surface = match rng.below(1000) {
                    0..=19 => blocks::WATER,
                    20..=27 => blocks::LAVA,
                    28..=37 => blocks::MAGMA_BLOCK,
                    38..=47 => blocks::POWDER_SNOW,
                    48..=57 => blocks::HONEY_BLOCK,
                    58..=65 => blocks::SOUL_SAND,
                    66..=75 => blocks::DIRT_PATH,
                    _ => blocks::GRASS_BLOCK,
                };
                cells.insert(BlockPos::new(x, top, z), BlockState(surface));
                if surface == blocks::WATER {
                    // 水坑往下一到两格。
                    // Water pools one or two deep.
                    for depth in 1..=rng.range(1, 2) {
                        cells.insert(BlockPos::new(x, top - depth, z), BlockState(blocks::WATER));
                    }
                }
                ground.insert((x, z), top);
                let above = BlockPos::new(x, top + 1, z);
                let decoration = match rng.below(1000) {
                    0..=39 => Some((blocks::STONE, 2)),
                    40..=59 => Some((blocks::OAK_FENCE, 1)),
                    60..=69 => Some((blocks::COBBLESTONE_WALL, 1)),
                    70..=79 => Some((blocks::CACTUS, 1)),
                    80..=89 => Some((blocks::SWEET_BERRY_BUSH, 1)),
                    90..=99 => Some((blocks::OAK_DOOR, 1)),
                    100..=104 => Some((blocks::IRON_DOOR, 1)),
                    105..=114 => Some((blocks::OAK_TRAPDOOR, 1)),
                    115..=129 => Some((blocks::RAIL, 1)),
                    130..=139 => Some((blocks::OAK_LEAVES, 1)),
                    140..=159 => Some((blocks::OAK_SLAB, 1)),
                    160..=169 => Some((blocks::OAK_STAIRS, 1)),
                    170..=179 => Some((blocks::WHITE_CARPET, 1)),
                    180..=184 => Some((blocks::POINTED_DRIPSTONE, 1)),
                    185..=189 => Some((blocks::FIRE, 1)),
                    190..=194 => Some((blocks::CAMPFIRE, 1)),
                    195..=199 => Some((blocks::COBWEB, 1)),
                    200..=204 => Some((blocks::WITHER_ROSE, 1)),
                    205..=209 => Some((blocks::SNOW, 1)),
                    210..=214 => Some((blocks::SCAFFOLDING, 1)),
                    215..=219 => Some((blocks::OAK_FENCE_GATE, 1)),
                    220..=224 => Some((blocks::OAK_SAPLING, 1)),
                    225..=229 => Some((blocks::SHULKER_BOX, 1)),
                    230..=232 => Some((blocks::MOVING_PISTON, 1)),
                    _ => None,
                };
                if surface == blocks::WATER && rng.chance(200) {
                    cells.insert(above, BlockState(blocks::LILY_PAD));
                } else if let Some((block, height)) = decoration
                    && surface != blocks::WATER
                    && surface != blocks::LAVA
                {
                    for dy in 0..height {
                        cells.insert(above.offset(0, dy, 0), BlockState(block));
                    }
                }
            }
        }
        let dangerous_sections = cells
            .iter()
            .filter(|&(_, &state)| dangerous(state))
            .map(|(pos, _)| (pos.x >> 4, pos.y >> 4, pos.z >> 4))
            .collect();
        Self {
            cells,
            ground,
            dangerous_sections,
        }
    }

    fn ground(&self, x: i32, z: i32) -> i32 {
        self.ground.get(&(x, z)).copied().unwrap_or(0)
    }
}

impl BlockSource for Terrain {
    fn block_state(&self, pos: BlockPos) -> BlockState {
        self.cells.get(&pos).copied().unwrap_or(BlockState::AIR)
    }

    fn facts(&self) -> ViewFacts {
        ViewFacts::default()
    }

    /// 世界高度内、没有危险邻居方块的段算安全；世界高度外的段按不安全回答。
    ///
    /// Sections inside the build height without a dangerous neighbour are safe; those
    /// outside answer false.
    fn section_is_safe_path_neighbor(
        &self,
        section_x: i32,
        section_y: i32,
        section_z: i32,
    ) -> bool {
        let facts = self.facts();
        (facts.min_y >> 4..=facts.max_y >> 4).contains(&section_y)
            && !self
                .dangerous_sections
                .contains(&(section_x, section_y, section_z))
    }
}

/// 段计数用的判定：`neighbor_path_type_of_state` 不是 `OPEN` 就算危险（区块段的计数也这样算）。
fn dangerous(state: BlockState) -> bool {
    mc_bamboo_data::neighbor_path_type_of_state(state.0) != Some(PathType::Open)
}

/// 段安全的前提：段计数认为不危险的状态，在 `checkNeighbourBlocks` 里也一定不改类型。
/// 每一个方块状态都核对一遍。
///
/// The premise of section safety: every state the section count treats as harmless
/// also leaves `checkNeighbourBlocks` unchanged. Checked for every block state.
#[test]
fn harmless_neighbour_states_never_change_the_neighbour_check() {
    let mut harmless = 0;
    for id in 0..blocks::TOTAL_STATES {
        let state = BlockState(id);
        if dangerous(state) {
            continue;
        }
        harmless += 1;
        let found = super::state_path_type(state);
        assert!(
            !matches!(
                found,
                PathType::Damaging
                    | PathType::Fire
                    | PathType::Lava
                    | PathType::Water
                    | PathType::DamageCautious
            ),
            "状态 {id} 算作安全邻居，但路径类型是 {found:?}"
        );
    }
    assert!(harmless > 20_000, "安全的状态太少：{harmless}");
}

/// 只转发的视图，另外把 `x >= 24` 的区块当成没加载：走 [`BlockView`] 的缺省实现，
/// 覆盖没加载区块读成虚空空气那一支。
///
/// A forwarding view that treats chunks at `x >= 24` as unloaded, exercising the
/// default [`BlockView`] methods and the void-air branch.
struct Patchy<'a>(&'a SourceView<Terrain>);

impl BlockView for Patchy<'_> {
    fn block_state(&self, pos: BlockPos) -> BlockState {
        self.0.block_state(pos)
    }
    fn moving_piston_shape(&self, pos: BlockPos) -> Option<Vec<Aabb>> {
        self.0.moving_piston_shape(pos)
    }
    fn shulker_box_shape(&self, pos: BlockPos) -> Option<Aabb> {
        self.0.shulker_box_shape(pos)
    }
    fn fluid_state(&self, pos: BlockPos) -> FluidState {
        self.0.fluid_state(pos)
    }
    fn block_collisions(
        &self,
        box_: Aabb,
        context: CollisionContext,
    ) -> Vec<(BlockPos, Vec<Aabb>)> {
        self.0.block_collisions(box_, context)
    }
    fn find_supporting_block(
        &self,
        position: Vec3,
        box_: Aabb,
        context: CollisionContext,
    ) -> Option<BlockPos> {
        self.0.find_supporting_block(position, box_, context)
    }
    fn clip_fall_damage_resetting(&self, from: Vec3, to: Vec3) -> bool {
        self.0.clip_fall_damage_resetting(from, to)
    }
    fn clip_collider_source_water(
        &self,
        from: Vec3,
        to: Vec3,
        context: CollisionContext,
    ) -> Option<BlockHit> {
        self.0.clip_collider_source_water(from, to, context)
    }
    fn clip_collider(&self, from: Vec3, to: Vec3, context: CollisionContext) -> Option<BlockHit> {
        self.0.clip_collider(from, to, context)
    }
    fn is_face_sturdy(&self, pos: BlockPos, face: Direction, support: SupportType) -> bool {
        self.0.is_face_sturdy(pos, face, support)
    }
    fn is_loaded(&self, pos: BlockPos) -> bool {
        pos.x < 24 && self.0.is_loaded(pos)
    }
    fn is_in_world_bounds(&self, pos: BlockPos) -> bool {
        self.0.is_in_world_bounds(pos)
    }
    fn min_y(&self) -> i32 {
        self.0.min_y()
    }
    fn max_y(&self) -> i32 {
        self.0.max_y()
    }
    fn brightness(&self, layer: LightLayer, pos: BlockPos) -> i32 {
        self.0.brightness(layer, pos)
    }
    fn block_game_rules(&self) -> BlockGameRules {
        self.0.block_game_rules()
    }
    fn fluid_height(&self, fluid: FluidState, pos: BlockPos) -> f32 {
        self.0.fluid_height(fluid, pos)
    }
    fn any_hopper_in(&self, min: BlockPos, max: BlockPos) -> bool {
        self.0.any_hopper_in(min, max)
    }
    fn chunk_ticks_entities(&self, chunk: ChunkPos) -> bool {
        self.0.chunk_ticks_entities(chunk)
    }
}

/// FNV-1a 64，摘要不依赖标准库哈希的实现。
struct Digest(u64);

impl Digest {
    fn new() -> Self {
        Self(0xCBF2_9CE4_8422_2325)
    }

    fn word(&mut self, value: u64) {
        for byte in value.to_le_bytes() {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x0100_0000_01B3);
        }
    }

    fn path(&mut self, path: Option<&Path>) {
        let Some(path) = path else {
            self.word(u64::MAX);
            return;
        };
        self.word(path.nodes.len() as u64);
        for node in &path.nodes {
            self.word(node.x as u32 as u64);
            self.word(node.y as u32 as u64);
            self.word(node.z as u32 as u64);
            self.word(node.heap_idx as u32 as u64);
            self.word(u64::from(node.g.to_bits()));
            self.word(u64::from(node.h.to_bits()));
            self.word(u64::from(node.f.to_bits()));
            self.word(node.came_from.map_or(u64::MAX - 1, |index| index as u64));
            self.word(u64::from(node.closed));
            self.word(u64::from(node.walked_distance.to_bits()));
            self.word(u64::from(node.cost_malus.to_bits()));
            self.word(node.path_type as u64);
        }
        self.word(path.next_node_index as u64);
        self.word(path.target.x as u32 as u64);
        self.word(path.target.y as u32 as u64);
        self.word(path.target.z as u32 as u64);
        self.word(u64::from(path.dist_to_target.to_bits()));
        self.word(u64::from(path.reached));
    }
}

/// 第 `index` 种生物：体型、跨步、摔落距离、代价表、求值器开关、碰撞上下文。
fn body(index: usize) -> (f32, f32, f32, i32, Malus, EvaluatorFlags, bool) {
    let walk = EvaluatorFlags::default();
    let mut water_averse = Malus::monster();
    water_averse.set(PathType::Water, -1.0);
    water_averse.set(PathType::DoorOpen, 4.0);
    // (宽, 高, 跨步, 摔落, 代价, 开关, 站岩浆)
    match index % 12 {
        // 僵尸
        0 => (0.6, 1.95, 0.6, 3, Malus::monster(), walk, false),
        // 牛：会浮
        1 => (
            0.9,
            1.4,
            0.6,
            3,
            Malus::animal(),
            EvaluatorFlags {
                can_float: true,
                ..walk
            },
            false,
        ),
        // 蜘蛛：宽体
        2 => (1.4, 0.9, 0.6, 3, Malus::monster(), walk, false),
        // 劫掠兽：大体型、跨一格
        3 => (1.95, 2.2, 1.0, 3, Malus::monster(), walk, false),
        // 村民：开门、会浮
        4 => (
            0.6,
            1.95,
            0.6,
            3,
            water_averse,
            EvaluatorFlags {
                can_open_doors: true,
                can_float: true,
                ..walk
            },
            false,
        ),
        // 海龟：两栖
        5 => (
            1.2,
            0.4,
            1.0,
            3,
            Malus::animal(),
            EvaluatorFlags {
                amphibious: true,
                can_float: true,
                ..walk
            },
            false,
        ),
        // 青蛙
        6 => (
            0.5,
            0.5,
            1.0,
            3,
            Malus::animal(),
            EvaluatorFlags {
                amphibious: true,
                frog: true,
                can_float: true,
                ..walk
            },
            false,
        ),
        // 鹦鹉：飞
        7 => (
            0.5,
            0.9,
            0.6,
            3,
            Malus::animal(),
            EvaluatorFlags { fly: true, ..walk },
            false,
        ),
        // 海豚：游，不出水
        8 => (
            0.9,
            0.6,
            0.6,
            3,
            Malus::animal(),
            EvaluatorFlags {
                swim: Some(false),
                ..walk
            },
            false,
        ),
        // 鱿鱼一类：游，可出水
        9 => (
            0.8,
            0.8,
            0.6,
            3,
            Malus::animal(),
            EvaluatorFlags {
                swim: Some(true),
                ..walk
            },
            false,
        ),
        // 马：翻栅栏、跨一格
        10 => (
            1.3965,
            1.6,
            1.0,
            6,
            Malus::animal(),
            EvaluatorFlags {
                can_walk_over_fences: true,
                can_pass_doors: false,
                ..walk
            },
            false,
        ),
        // 炽足兽：站岩浆
        _ => (0.9, 1.7, 0.6, 3, Malus::monster(), walk, true),
    }
}

/// 在 `view` 上跑 `count` 条随机请求（单目标、多目标交替），返回摘要、展开总数和
/// 到达终点的条数。
fn run(view: &dyn BlockView, terrain: &Terrain, seed: u64, count: usize) -> (u64, u64, usize) {
    let mut rng = Rng(seed);
    let mut digest = Digest::new();
    let mut visited_total = 0;
    let mut found = 0;
    for index in 0..count {
        let (width, height, step, fall, malus, flags, stands_on_lava) = body(index);
        let x = rng.range(-28, 28);
        let z = rng.range(-28, 28);
        let ground = terrain.ground(x, z);
        let y = match rng.below(10) {
            0 => ground,
            1 => ground + 2,
            _ => ground + 1,
        };
        let context = match rng.below(4) {
            0 => CollisionContext::Empty,
            _ => CollisionContext::Entity(EntityContext {
                fall_distance: 0.0,
                bottom: f64::from(y),
                falling_block: false,
                descending: false,
                placement: false,
                powder_snow_walkable: false,
                stands_on_lava,
            }),
        };
        let mob = PathMob {
            position: Vec3::new(
                f64::from(x) + 0.25 + f64::from(rng.below(50)) / 100.0,
                f64::from(y),
                f64::from(z) + 0.25 + f64::from(rng.below(50)) / 100.0,
            ),
            on_ground: rng.below(5) != 0,
            in_floatable_fluid: rng.below(6) == 0,
            in_water: rng.below(6) == 0,
            width,
            height,
            max_up_step: step,
            max_fall_distance: fall,
            malus,
            context,
        };
        let follow = [16.0_f32, 24.0, 32.0, 48.0][rng.below(4) as usize];
        let target_at = |rng: &mut Rng| {
            let tx = (x + rng.range(-24, 24)).clamp(-HALF, HALF);
            let tz = (z + rng.range(-24, 24)).clamp(-HALF, HALF);
            BlockPos::new(tx, terrain.ground(tx, tz) + 1 + rng.below(2), tz)
        };
        let reach_range = rng.below(3);
        let max_visited_nodes = (follow * 16.0) as i32;
        if index % 3 == 2 {
            let targets: Vec<BlockPos> =
                (0..rng.range(1, 5)).map(|_| target_at(&mut rng)).collect();
            let request = MultiTargetPathRequest {
                mob,
                flags,
                targets: &targets,
                max_distance_from_start: follow,
                reach_range,
                max_visited_nodes,
                max_visited_nodes_multiplier: 1.0,
            };
            let path = find_path_to_targets(view, &request);
            found += usize::from(path.as_ref().is_some_and(|path| path.reached));
            digest.path(path.as_ref());
        } else {
            let request = PathRequest {
                fly_start: None,
                mob,
                flags,
                target: target_at(&mut rng),
                max_distance_from_start: follow,
                reach_range,
                max_visited_nodes,
                max_visited_nodes_multiplier: 1.0,
            };
            let (path, visited) = find_path_with_nodes(view, &request);
            visited_total += visited;
            digest.word(visited);
            found += usize::from(path.as_ref().is_some_and(|path| path.reached));
            digest.path(path.as_ref());
        }
    }
    (digest.0, visited_total, found)
}

/// 地面在 y = 64 附近的地形，和贴着世界底部（`min_y = -64`）的地形，各两种视图。
/// 摘要是改动前的实现算出来的。
///
/// Terrain around y = 64 and terrain against the world bottom, each through two
/// views. The digests come from the implementation before the change.
#[test]
fn path_results_match_the_recorded_digests() {
    let mut seen = Vec::new();
    for (seed, base) in [(1_u64, 62), (2, -64)] {
        let view = SourceView::new(Terrain::new(seed, base));
        let terrain = &view.0;
        let source = run(&view, terrain, seed * 7, 300);
        let patchy = run(&Patchy(&view), terrain, seed * 7, 300);
        seen.push(source);
        seen.push(patchy);
    }
    for &(_, visited, found) in &seen {
        assert!(visited > 10_000, "展开数太少，夹具没测到东西：{seen:?}");
        assert!(found > 50, "到达终点的路径太少，夹具没测到东西：{seen:?}");
    }
    let expected: [(u64, u64, usize); 4] = [
        (16_731_781_948_883_783_115, 37_297, 80),
        (12_283_356_469_709_642_750, 34_473, 71),
        (13_626_484_827_954_903_313, 39_885, 96),
        (11_443_303_069_443_109_876, 37_993, 84),
    ];
    assert_eq!(seen, expected);
}

/// 平地加零散石墙的追逐地形：草地 `y = 62`，约 4% 的格子立两格高的石墙。
///
/// Chase terrain: grass at `y = 62` with two-high stone walls on about 4% of cells.
fn chase_terrain(seed: u64) -> Terrain {
    let mut rng = Rng(seed);
    let mut cells = HashMap::new();
    let mut ground = HashMap::new();
    for x in -HALF..=HALF {
        for z in -HALF..=HALF {
            cells.insert(BlockPos::new(x, 62, z), BlockState(blocks::GRASS_BLOCK));
            ground.insert((x, z), 62);
            if rng.chance(40) {
                cells.insert(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
                cells.insert(BlockPos::new(x, 64, z), BlockState(blocks::STONE));
            }
        }
    }
    let dangerous_sections = cells
        .iter()
        .filter(|&(_, &state)| dangerous(state))
        .map(|(pos, _)| (pos.x >> 4, pos.y >> 4, pos.z >> 4))
        .collect();
    Terrain {
        cells,
        ground,
        dangerous_sections,
    }
}

/// 僵尸追玩家：追踪距离 35、展开上限 560，终点在 12–30 格外。
fn run_chase(view: &dyn BlockView, seed: u64, count: usize) -> (u64, u64) {
    let mut rng = Rng(seed);
    let mut digest = Digest::new();
    let mut visited_total = 0;
    for _ in 0..count {
        let x = rng.range(-20, 20);
        let z = rng.range(-20, 20);
        let mob = PathMob {
            position: Vec3::new(f64::from(x) + 0.5, 63.0, f64::from(z) + 0.5),
            on_ground: true,
            in_floatable_fluid: false,
            in_water: false,
            width: 0.6,
            height: 1.95,
            max_up_step: 0.6,
            max_fall_distance: 3,
            malus: Malus::monster(),
            context: CollisionContext::Empty,
        };
        let distance = rng.range(12, 30);
        let angle = f64::from(rng.below(360)).to_radians();
        let target = BlockPos::new(
            x + (f64::from(distance) * angle.cos()) as i32,
            63,
            z + (f64::from(distance) * angle.sin()) as i32,
        );
        let request = PathRequest {
            fly_start: None,
            mob,
            flags: EvaluatorFlags::default(),
            target,
            max_distance_from_start: 35.0,
            reach_range: 1,
            max_visited_nodes: 560,
            max_visited_nodes_multiplier: 1.0,
        };
        let (path, visited) = find_path_with_nodes(view, &request);
        visited_total += visited;
        digest.word(visited);
        digest.path(path.as_ref());
    }
    (digest.0, visited_total)
}

/// 单线程寻路微基准：同一批请求反复跑，报每轮耗时的最小值和中位数（机器忙时看最小值）。
/// `PATH_BENCH_ROUNDS` 设轮数（缺省 15）。
///
/// Single-threaded pathfinding micro-benchmark: the same requests run repeatedly,
/// reporting the minimum and median round time (use the minimum on a busy machine).
#[test]
#[ignore = "性能测量，手动跑"]
fn path_search_bench() {
    let rounds: usize = std::env::var("PATH_BENCH_ROUNDS")
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(15);
    let mixed = SourceView::new(Terrain::new(1, 62));
    let chase = SourceView::new(chase_terrain(3));
    let report = |name: &str, work: &dyn Fn() -> (u64, u64)| {
        let mut times = Vec::with_capacity(rounds);
        let mut result = (0, 0);
        for _ in 0..rounds {
            let start = std::time::Instant::now();
            result = work();
            times.push(start.elapsed().as_secs_f64() * 1e3);
        }
        times.sort_by(f64::total_cmp);
        println!(
            "path-bench {name}: min={:.3}ms median={:.3}ms visited={} digest={:016x}",
            times[0],
            times[times.len() / 2],
            result.1,
            result.0
        );
    };
    report("mixed", &|| {
        let (digest, visited, _) = run(&mixed, &mixed.0, 7, 300);
        (digest, visited)
    });
    report("chase", &|| run_chase(&chase, 11, 200));
}
