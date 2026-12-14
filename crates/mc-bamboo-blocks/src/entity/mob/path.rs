//! 寻路：官方 `PathFinder`、`BinaryHeap`、`Node`、`Path`、`WalkNodeEvaluator` 的逐位移植。
//!
//! 开放表是和官方同一套上滤 / 下滤规则的二叉堆，等 `f` 的节点按同样的顺序出堆；
//! 邻居按 北、东、南、西、东北、东南、西南、西北 的顺序产生。节点缓存按官方的
//! 32 位 `Node.createHash` 做键，牛的搜索半径内不会撞键。
//!
//! 寻路只读一个只读视图（[`BlockView`]），没有副作用，算一次是一个纯函数：给定起点、
//! 终点和世界，结果唯一。精确模式下当场同步调用；以后挪到独立的寻路阶段时，
//! 请求就是 [`PathRequest`]、结果就是 [`Path`]。
//!
//! Pathfinding: a bit-exact port of vanilla `PathFinder`, `BinaryHeap`, `Node`, `Path`
//! and `WalkNodeEvaluator`. The search reads a read-only [`BlockView`] and has no side
//! effects; [`PathRequest`] and [`Path`] are the seam for moving it to its own phase later.

use std::{cell::Cell, collections::HashMap};

use foldhash::fast::FixedState;
use mc_bamboo_core::{Aabb, BlockPos, Direction, Vec3, mth};
use mc_bamboo_data::{BlockAncestor, PathType, blocks, tags::fluid_tags};

use crate::{
    entity::{JavaRandom, ctx::BlockView},
    shape::{self, CollisionContext},
    state::BlockState,
};

/// 默认的路径类型代价，`PathType.getMalus()`，按枚举顺序。
const DEFAULT_MALUS: [f32; 27] = [
    -1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, -1.0, -1.0, 8.0, 8.0, 0.0, -1.0, 8.0, 16.0, 8.0, -1.0,
    0.0, -1.0, -1.0, 4.0, -1.0, 8.0, 0.0, 0.0, 0.0, 4.0,
];

/// `PathType.getMalus()`。
pub fn default_malus(path_type: PathType) -> f32 {
    DEFAULT_MALUS[path_type as usize]
}

/// 生物自己设的路径代价，`Mob.pathfindingMalus`；没设的用默认值。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Malus {
    overrides: [Option<f32>; 27],
}

impl Malus {
    /// `Animal` 构造函数：邻格着火 16，着火 -1。
    pub fn animal() -> Self {
        let mut malus = Self::default();
        malus.set(PathType::FireInNeighbor, 16.0);
        malus.set(PathType::Fire, -1.0);
        malus
    }

    /// `Monster` 继承 `PathfinderMob`，没有 `Animal` 那两项覆盖。
    pub fn monster() -> Self {
        Self::default()
    }

    pub fn set(&mut self, path_type: PathType, value: f32) {
        self.overrides[path_type as usize] = Some(value);
    }

    /// `Mob.getPathfindingMalus`。
    pub fn get(&self, path_type: PathType) -> f32 {
        self.overrides[path_type as usize].unwrap_or_else(|| default_malus(path_type))
    }
}

/// 寻路时要知道的生物事实，由调用方从生物当时的状态拍下来。
///
/// The mob facts the search needs, snapshotted by the caller.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathMob {
    pub position: Vec3,
    pub on_ground: bool,
    /// `isInFloatableFluid()`。
    pub in_floatable_fluid: bool,
    /// `isInWater()`：两栖求值器在水里时换一种起点。
    ///
    /// `isInWater()`: the amphibious evaluator starts differently in water.
    pub in_water: bool,
    pub width: f32,
    pub height: f32,
    /// `maxUpStep()`。
    pub max_up_step: f32,
    /// `getMaxFallDistance()`。
    pub max_fall_distance: i32,
    pub malus: Malus,
    /// `CollisionContext.of(mob)`。
    pub context: CollisionContext,
}

impl PathMob {
    fn small_flier(&self) -> bool {
        let b = self.bounding_box();
        ((b.max_x - b.min_x) + (b.max_y - b.min_y) + (b.max_z - b.min_z)) / 3.0 < 1.0
    }

    fn block_position(&self) -> BlockPos {
        BlockPos::containing(self.position)
    }

    /// `getBoundingBox()`。
    pub fn bounding_box(&self) -> Aabb {
        let half = f64::from(self.width / 2.0);
        Aabb::new(
            self.position.x - half,
            self.position.y,
            self.position.z - half,
            self.position.x + half,
            self.position.y + f64::from(self.height),
            self.position.z + half,
        )
    }
}

/// 节点求值器的开关，`NodeEvaluator` 的四个布尔字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EvaluatorFlags {
    pub can_pass_doors: bool,
    pub can_open_doors: bool,
    pub can_float: bool,
    pub can_walk_over_fences: bool,
    /// `Some(allowBreaching)` 时用 `SwimNodeEvaluator`（`WaterBoundPathNavigation`），
    /// `None` 是 `WalkNodeEvaluator`。
    ///
    /// `Some(allowBreaching)` selects `SwimNodeEvaluator` (`WaterBoundPathNavigation`);
    /// `None` is `WalkNodeEvaluator`.
    pub swim: Option<bool>,
    /// `AmphibiousNodeEvaluator`：`WalkNodeEvaluator` 把水当成可走的路，另外允许上下
    /// 竖直邻居。海龟和美西螈用。
    ///
    /// `AmphibiousNodeEvaluator`: a `WalkNodeEvaluator` that treats water as walkable and
    /// also accepts vertical neighbours. Turtles and axolotls use it.
    pub amphibious: bool,
    /// `Frog.FrogNodeEvaluator`（`AmphibiousNodeEvaluator(true)` 的子类）：水里的起点不加
    /// 0.5，脚下是 `#frog_prefer_jump_to` 的格子算 `OPEN`，深水邻居每次加一点代价。
    ///
    /// `Frog.FrogNodeEvaluator` (a subclass of `AmphibiousNodeEvaluator(true)`): the
    /// in-water start skips the 0.5, cells above `#frog_prefer_jump_to` count as `OPEN`
    /// and deep-water neighbours get one more cost each time.
    pub frog: bool,
    /// `FlyNodeEvaluator`（`FlyingPathNavigation`）：六向加十二个斜向邻居，`WALKABLE`
    /// 格子的代价加一。鹦鹉在用。
    ///
    /// `FlyNodeEvaluator` (`FlyingPathNavigation`): six axis neighbours plus twelve
    /// diagonal ones, with one extra cost on `WALKABLE` cells. Parrots use it.
    pub fly: bool,
}

impl Default for EvaluatorFlags {
    fn default() -> Self {
        Self {
            can_pass_doors: true,
            can_open_doors: false,
            can_float: false,
            can_walk_over_fences: false,
            swim: None,
            amphibious: false,
            frog: false,
            fly: false,
        }
    }
}

impl EvaluatorFlags {
    /// 导航类型的几个开关压成一个小整数，给寻路阶段去重和测试探针共用。
    pub(crate) fn nav_id(self) -> u16 {
        let mut id = 0;
        for bit in [
            self.can_pass_doors,
            self.can_open_doors,
            self.can_float,
            self.can_walk_over_fences,
            self.amphibious,
            self.frog,
            self.fly,
        ] {
            id = id << 1 | u16::from(bit);
        }
        id = id << 2
            | match self.swim {
                None => 0,
                Some(false) => 1,
                Some(true) => 2,
            };
        id
    }
}

/// 路径上的一个节点，官方 `Node` 的字段。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Node {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub heap_idx: i32,
    pub g: f32,
    pub h: f32,
    pub f: f32,
    pub came_from: Option<usize>,
    pub closed: bool,
    pub walked_distance: f32,
    pub cost_malus: f32,
    pub path_type: PathType,
}

impl Node {
    fn new(x: i32, y: i32, z: i32) -> Self {
        Self {
            x,
            y,
            z,
            heap_idx: -1,
            g: 0.0,
            h: 0.0,
            f: 0.0,
            came_from: None,
            closed: false,
            walked_distance: 0.0,
            cost_malus: 0.0,
            path_type: PathType::Blocked,
        }
    }

    /// `Node.createHash`。
    pub fn create_hash(x: i32, y: i32, z: i32) -> i32 {
        (y & 255)
            | ((x & 32767) << 8)
            | ((z & 32767) << 24)
            | if x < 0 { i32::MIN } else { 0 }
            | if z < 0 { 32768 } else { 0 }
    }

    pub const fn pos(&self) -> BlockPos {
        BlockPos::new(self.x, self.y, self.z)
    }

    /// `Node.distanceTo(Node)`。
    fn distance_to(&self, x: i32, y: i32, z: i32) -> f32 {
        let dx = (x - self.x) as f32;
        let dy = (y - self.y) as f32;
        let dz = (z - self.z) as f32;
        mth::sqrt_f32(dx * dx + dy * dy + dz * dz)
    }

    /// `Node.distanceManhattan`。
    fn distance_manhattan(&self, x: i32, y: i32, z: i32) -> f32 {
        (x - self.x).abs() as f32 + (y - self.y).abs() as f32 + (z - self.z).abs() as f32
    }

    const fn in_open_set(&self) -> bool {
        self.heap_idx >= 0
    }
}

/// 一条路径，官方 `Path`。
#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    /// 寻路完成时的开放节点和目标。 / Open nodes and targets when the search finished.
    pub debug: Option<std::sync::Arc<PathDebug>>,
    pub nodes: Vec<Node>,
    /// 搜索预算和线上索引均为 32 位，留出调试数据指针的位置。
    /// Both the search budget and wire index are 32-bit, leaving room for the debug pointer.
    pub next_node_index: u32,
    pub target: BlockPos,
    pub dist_to_target: f32,
    pub reached: bool,
}

/// 只在订阅期间构造。 / Built only for subscribed searches.
#[derive(Clone, Debug, PartialEq)]
pub struct PathDebug {
    /// 尚未展开的节点，按堆顺序。 / Open nodes in heap order.
    pub open: Vec<Node>,
    /// 目标节点。 / Target nodes.
    pub targets: Vec<Node>,
}

impl Path {
    fn with_debug(mut self, search: &Search<'_>, targets: &[Target]) -> Self {
        if search.view.debug_paths() {
            self.debug = Some(std::sync::Arc::new(PathDebug {
                open: search
                    .heap
                    .iter()
                    .map(|&index| search.nodes[index])
                    .collect(),
                targets: targets.iter().map(|t| Node::new(t.x, t.y, t.z)).collect(),
            }));
        }
        self
    }

    fn new(nodes: Vec<Node>, target: BlockPos, reached: bool) -> Self {
        let dist_to_target = nodes.last().map_or(f32::MAX, |node| {
            node.distance_manhattan(target.x, target.y, target.z)
        });
        Self {
            nodes,
            debug: None,
            next_node_index: 0,
            target,
            dist_to_target,
            reached,
        }
    }

    pub fn advance(&mut self) {
        self.next_node_index = self.next_node_index.saturating_add(1);
    }

    /// 节点表下标。 / Index into the node list.
    pub const fn next_index(&self) -> usize {
        self.next_node_index as usize
    }

    pub fn is_done(&self) -> bool {
        self.next_index() >= self.nodes.len()
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn next_node(&self) -> &Node {
        &self.nodes[self.next_index()]
    }

    pub fn next_node_pos(&self) -> BlockPos {
        self.nodes[self.next_index()].pos()
    }

    pub fn end_node(&self) -> Option<&Node> {
        self.nodes.last()
    }

    /// `getEntityPosAtNode`：`(int)(bbWidth + 1.0F)` 是截断，不是向下取整。
    pub fn entity_pos_at_node(&self, width: f32, index: usize) -> Vec3 {
        let node = &self.nodes[index];
        let offset = f64::from((width + 1.0) as i32) * 0.5;
        Vec3::new(
            f64::from(node.x) + offset,
            f64::from(node.y),
            f64::from(node.z) + offset,
        )
    }

    pub fn next_entity_pos(&self, width: f32) -> Vec3 {
        self.entity_pos_at_node(width, self.next_index())
    }

    /// `Path.sameAs`：节点表按 `Node.equals`（坐标）相等。
    pub fn same_as(&self, other: Option<&Path>) -> bool {
        other.is_some_and(|other| {
            self.nodes.len() == other.nodes.len()
                && self
                    .nodes
                    .iter()
                    .zip(&other.nodes)
                    .all(|(a, b)| a.x == b.x && a.y == b.y && a.z == b.z)
        })
    }
}

/// 对拍从真实生物的流体状态和导航取值，避免在夹具里重写求值器选择逻辑。
/// Sample fluid state and navigation from the mob instead of duplicating evaluator selection.
#[cfg(feature = "oracle-samples")]
pub fn inputs_for_oracle(
    view: &dyn BlockView,
    entity: &mut crate::entity::Entity,
) -> Option<(PathMob, EvaluatorFlags)> {
    entity.with_mob(|me, mob| {
        let _ = super::motion::update_fluid_interaction(me, mob, view, None);
        (
            super::living::nav_mob_own(me, mob, view).path,
            mob.navigation.flags,
        )
    })
}

/// 走乘客刻实际的借用和归还流程，读取骑手发起寻路时用的快照。
/// Use the passenger tick's borrow and restore sequence to sample a rider request.
#[cfg(feature = "oracle-samples")]
pub fn mounted_inputs_for_oracle(
    view: &dyn BlockView,
    rider: &mut crate::entity::Entity,
    vehicle: &mut crate::entity::Entity,
) -> Option<(PathMob, EvaluatorFlags, bool)> {
    use crate::entity::riding;
    inputs_for_oracle(view, vehicle)?;
    inputs_for_oracle(view, rider)?;
    let borrowed = riding::begin_nav_borrow(rider, vehicle, view);
    let inputs = rider.kind.mob().map(|mob| {
        (
            super::living::nav_mob(rider, mob, view).path,
            mob.navigation.flags,
            borrowed,
        )
    });
    if borrowed {
        let _ = riding::end_nav_borrow(rider);
    }
    inputs
}

/// 对拍时按实际生物的包围盒取路径类型和惩罚，包括未入堆的格子。
/// Sample mob-sized path types and penalties even for cells never put on the heap.
#[cfg(feature = "oracle-samples")]
pub fn walk_samples_for_oracle(
    view: &dyn BlockView,
    request: &PathRequest,
    positions: impl Iterator<Item = BlockPos>,
) -> Vec<[i32; 5]> {
    let search = Search::new(view, request.mob, request.flags);
    positions
        .map(|pos| {
            let kind = search.path_type_of_mob(pos.x, pos.y, pos.z);
            [
                pos.x,
                pos.y,
                pos.z,
                kind as i32,
                search.malus(kind).to_bits() as i32,
            ]
        })
        .collect()
}

/// 让对拍中的僵尸按实际流程获得破门能力。
/// Enable the door-breaking goal and its navigation flag together.
#[cfg(feature = "oracle-samples")]
pub fn enable_break_doors_for_oracle(mob: &mut super::Mob) {
    super::zombie_spawn::set_can_break_doors(mob, true);
}

/// 分别取传感器找到的驱赶物和候选目标的评分。
/// Sample the sensed repellent and the walk-target scores independently of path costs.
#[cfg(feature = "oracle-samples")]
pub fn walk_targets_for_oracle(
    view: &dyn BlockView,
    entity: &mut crate::entity::Entity,
    targets: impl Iterator<Item = BlockPos>,
) -> Option<Vec<i64>> {
    let origin = entity.block_position();
    let mob = entity.kind.mob_mut()?;
    let repellent = match mob.mob_type {
        super::MobType::Hoglin => {
            mob.hoglin.nearest_repellent = super::hoglin_ai::find_nearest_repellent(view, origin);
            mob.hoglin.nearest_repellent
        }
        super::MobType::Piglin => super::piglin_ai::find_nearest_repellent(view, origin),
        _ => None,
    };
    let mut values = vec![repellent.map_or(i64::MIN, BlockPos::pack)];
    values
        .extend(targets.map(|pos| {
            i64::from(super::goals::walk_target_value(mob, view, pos).to_bits() as i32)
        }));
    Some(values)
}

/// 寻路请求：起点由生物快照决定，终点一个格子。以后独立的寻路阶段按它去重。
///
/// A path request; a later dedicated pathfinding phase can deduplicate on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathRequest {
    /// 小型飞行生物在提交请求时用实体随机源选定的起点。
    /// A small flier's start, chosen with its own random before queueing.
    pub fly_start: Option<BlockPos>,
    pub mob: PathMob,
    pub flags: EvaluatorFlags,
    pub target: BlockPos,
    pub max_distance_from_start: f32,
    pub reach_range: i32,
    pub max_visited_nodes: i32,
    pub max_visited_nodes_multiplier: f32,
}

impl PathRequest {
    /// 在实体刻选择飞行起点，挂起和重放都不能重复取随机数。
    /// Choose the flying start on the entity tick. Queuing and replay must not draw again.
    pub(super) fn prepare_fly_start(&mut self, view: &dyn BlockView, random: &mut JavaRandom) {
        if self.flags.fly && self.mob.small_flier() {
            let search = Search::new(view, self.mob, self.flags);
            self.fly_start = Some(search.fly_origin(Some(random)));
        }
    }
}

/// 多目标寻路请求：对应官方 `PathFinder.findPath(PathNavigationRegion, Mob, Set<BlockPos>, ...)`。
/// 一次 A\* 同时追踪全部候选终点，`h` 取到最近目标的距离，到达任一目标即停。
///
/// Multi-target path request matching vanilla `PathFinder.findPath(..., Set<BlockPos>, ...)`.
/// A single A\* search tracks all candidate goals, using the minimum distance as `h` and
/// stopping as soon as any goal is reached.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MultiTargetPathRequest<'a> {
    pub mob: PathMob,
    pub flags: EvaluatorFlags,
    pub targets: &'a [BlockPos],
    pub max_distance_from_start: f32,
    pub reach_range: i32,
    pub max_visited_nodes: i32,
    pub max_visited_nodes_multiplier: f32,
}

/// 一次搜索的终点，`Target`。
struct Target {
    x: i32,
    y: i32,
    z: i32,
    pos: BlockPos,
    best_heuristic: f32,
    best_node: Option<usize>,
    reached: bool,
}

/// 一次搜索的工作区：节点表、开放表、按格缓存。
///
/// 节点表、开放表和缓存来自这条线程上一次搜索留下的 [`Workspace`]，搜索结束时还回去。
///
/// One search's workspace: node table, open list and per-cell caches, borrowed from the
/// thread's previous search and handed back when the search ends.
struct Search<'a> {
    view: &'a dyn BlockView,
    mob: PathMob,
    flags: EvaluatorFlags,
    nodes: Vec<Node>,
    by_hash: HashMap<i32, usize, FixedState>,
    heap: Vec<usize>,
    caches: Caches,
    entity_width: i32,
    entity_height: i32,
    entity_depth: i32,
    min_y: i32,
    max_y: i32,
}

/// 方块状态缓存的位数（`2^13` 格）。
const STATE_CACHE_BITS: u32 = 13;
/// 两张路径类型缓存的位数（各 `2^12` 格）。
const TYPE_CACHE_BITS: u32 = 12;

/// 格子的紧凑坐标：x、z 各 26 位，y 12 位，和 `BlockPos.asLong` 一样的布局。
/// 装不下的格子返回 `None`，调用方就不缓存。
///
/// A cell's packed coordinates in the `BlockPos.asLong` layout; `None` when they do not
/// fit, in which case the caller skips the cache.
#[inline]
fn cell_key(pos: BlockPos) -> Option<u64> {
    let x = pos.x.wrapping_add(1 << 25) as u32;
    let z = pos.z.wrapping_add(1 << 25) as u32;
    let y = pos.y.wrapping_add(1 << 11) as u32;
    if (x | z) >= 1 << 26 || y >= 1 << 12 {
        return None;
    }
    Some(u64::from(x) << 38 | u64::from(z) << 12 | u64::from(y))
}

/// 缓存里的一项：格子的紧凑坐标、写入时的搜索代号和值。
#[derive(Clone, Copy)]
struct CellEntry<V> {
    key: u64,
    stamp: u32,
    value: V,
}

/// 一次搜索里按格子缓存纯函数结果的直接映射表：撞位就覆盖，换一次搜索就换代号，
/// 旧代号的项一律不认。
///
/// 一次搜索只读一份不变的视图，方块状态、单格路径类型、生物路径类型在搜索里都是
/// 坐标的纯函数，所以命中的值和重新算一遍逐位相同；被挤掉的项下次重新算，结果也一样。
///
/// A direct-mapped per-cell cache of pure functions within one search. Collisions
/// overwrite, and a new search bumps the stamp so older entries never match. A search
/// reads one unchanging view, so every cached value equals a recomputation bit for bit.
struct CellCache<V: Copy> {
    entries: Box<[Cell<CellEntry<V>>]>,
    stamp: u32,
    bits: u32,
}

impl<V: Copy> Default for CellCache<V> {
    fn default() -> Self {
        Self {
            entries: Box::default(),
            stamp: 0,
            bits: 0,
        }
    }
}

impl<V: Copy> CellCache<V> {
    /// 开始一次新的搜索：第一次用时才分配，之后只换代号。
    fn begin(&mut self, bits: u32, fill: V) {
        if self.entries.is_empty() {
            self.entries = (0..1_usize << bits)
                .map(|_| {
                    Cell::new(CellEntry {
                        key: 0,
                        stamp: 0,
                        value: fill,
                    })
                })
                .collect();
            self.bits = bits;
            self.stamp = 0;
        }
        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == 0 {
            // 代号绕回 0：把所有项的代号清掉，免得四十多亿次搜索之前的项被认出来。
            // The stamp wrapped: clear every entry so ancient entries cannot match.
            for entry in &*self.entries {
                entry.set(CellEntry {
                    stamp: 0,
                    ..entry.get()
                });
            }
            self.stamp = 1;
        }
    }

    #[inline]
    fn slot(&self, key: u64) -> &Cell<CellEntry<V>> {
        let index = (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - self.bits)) as usize;
        &self.entries[index]
    }

    /// 命中就给缓存的值，否则算一遍记下来。
    #[inline]
    fn get_or(&self, pos: BlockPos, compute: impl FnOnce() -> V) -> V {
        let Some(key) = cell_key(pos) else {
            return compute();
        };
        let entry = self.slot(key).get();
        if entry.key == key && entry.stamp == self.stamp {
            return entry.value;
        }
        let value = compute();
        self.slot(key).set(CellEntry {
            key,
            stamp: self.stamp,
            value,
        });
        value
    }
}

/// 一次搜索的按格缓存。
#[derive(Default)]
struct Caches {
    /// `PathNavigationRegion.getBlockState`。
    states: CellCache<BlockState>,
    /// 单格的 `getPathType`（`getPathTypeStatic`，飞行求值器用自己那一版）。
    cells: CellCache<PathType>,
    /// `getPathTypeOfMob`，官方的 `pathTypesByPosCacheByMob`。
    mobs: CellCache<PathType>,
    /// 按段坐标：这一段 16³ 里没有寻路的危险邻居方块。
    sections: CellCache<bool>,
}

/// 段安全缓存的位数（`2^8` 段）。
const SECTION_CACHE_BITS: u32 = 8;

impl Caches {
    fn begin(&mut self) {
        self.states.begin(STATE_CACHE_BITS, BlockState::AIR);
        self.cells.begin(TYPE_CACHE_BITS, PathType::Blocked);
        self.mobs.begin(TYPE_CACHE_BITS, PathType::Blocked);
        self.sections.begin(SECTION_CACHE_BITS, false);
    }
}

/// 一条线程上留着复用的搜索工作区。
///
/// The search workspace kept for reuse on one thread.
#[derive(Default)]
struct Workspace {
    nodes: Vec<Node>,
    by_hash: HashMap<i32, usize, FixedState>,
    heap: Vec<usize>,
    caches: Caches,
}

thread_local! {
    /// 这条线程上一次搜索还回来的工作区；下一次搜索清空后接着用，省掉重新分配。
    ///
    /// The workspace the thread's previous search handed back; the next search clears
    /// and reuses it instead of allocating again.
    static WORKSPACE: Cell<Option<Workspace>> = const { Cell::new(None) };
}

impl Drop for Search<'_> {
    fn drop(&mut self) {
        let workspace = Workspace {
            nodes: std::mem::take(&mut self.nodes),
            by_hash: std::mem::take(&mut self.by_hash),
            heap: std::mem::take(&mut self.heap),
            caches: std::mem::take(&mut self.caches),
        };
        // 线程正在退出时放不回去，直接丢掉。
        // During thread teardown the slot is gone; just drop the workspace.
        let _ = WORKSPACE.try_with(|slot| slot.set(Some(workspace)));
    }
}

/// `PathFinder.findPath` 加上 `PathNavigation.createPath` 里那段 `findPath` 调用。
///
/// 独立寻路阶段打开时走 [`find_path_with_nodes`]，把展开节点数交给预算统计；
/// 精确模式仍走这个同步入口，语句顺序和官方一致。
pub fn find_path(view: &dyn BlockView, request: &PathRequest) -> Option<Path> {
    find_path_with_nodes(view, request).0
}

/// 同 [`find_path`]，另外返回 `PathFinder.run` 弹出的节点数（A* 展开数）。
pub fn find_path_with_nodes(view: &dyn BlockView, request: &PathRequest) -> (Option<Path>, u64) {
    find_path_with_random(view, request, None)
}

/// 同步寻路可以直接取实体随机数，独立寻路阶段直接用预选的起点。
/// Synchronous navigation draws from the mob. Queued work uses the selected start.
pub fn find_path_with_random(
    view: &dyn BlockView,
    request: &PathRequest,
    random: Option<&mut JavaRandom>,
) -> (Option<Path>, u64) {
    super::timing::span!(Path);
    let mut search = Search::new(view, request.mob, request.flags);
    let start = if request.flags.swim.is_some() {
        search.swim_start()
    } else if request.flags.fly {
        let at = request
            .fly_start
            .unwrap_or_else(|| search.fly_origin(random));
        search.get_start_node(at)
    } else {
        search.get_start()
    };
    let mut target = {
        let node = search.get_node(request.target.x, request.target.y, request.target.z);
        let node = search.nodes[node];
        Target {
            x: node.x,
            y: node.y,
            z: node.z,
            pos: request.target,
            best_heuristic: f32::MAX,
            best_node: None,
            reached: false,
        }
    };
    let visited = search.run(start, &mut target, request);
    // 压测探针：一条进 A\* 的请求、展开了多少节点、成没成功、能不能按起点格 / 终点 /
    // 体型 / 导航类型去重。正式构建里整段是空操作。
    #[cfg(test)]
    {
        use super::timing::imp::PathKey;
        let start_node = search.nodes[start];
        let key = PathKey {
            start: (start_node.x, start_node.y, start_node.z),
            target: (target.x, target.y, target.z),
            size: (request.mob.width.to_bits(), request.mob.height.to_bits()),
            nav: request.flags.nav_id(),
        };
        super::timing::record_path!(key, visited, target.best_node.is_some());
    }
    let Some(best) = target.best_node else {
        return (None, visited);
    };
    let chain = search.reconstruct(best);
    (
        Some(Path::new(chain, request.target, target.reached).with_debug(&search, &[target])),
        visited,
    )
}

/// 官方 `PathFinder.findPath(PathNavigationRegion, Mob, Set<BlockPos>, ...)`：
/// 一次多目标 A\*，结果顺序与官方 `HashMap<Target, BlockPos>` /
/// `Sets.newHashSetWithExpectedSize` 桶序及 `Stream.min` 比较规则逐位一致。
///
/// Vanilla `PathFinder.findPath(..., Set<BlockPos>, ...)`: a single multi-target A\*
/// search whose tie-breaking matches vanilla's `HashMap<Target, BlockPos>` and
/// `Sets.newHashSetWithExpectedSize` bucket order and `Stream.min` comparators.
pub fn find_path_to_targets(
    view: &dyn BlockView,
    request: &MultiTargetPathRequest<'_>,
) -> Option<Path> {
    if request.targets.is_empty() {
        return None;
    }
    super::timing::span!(Path);
    let mut search = Search::new(view, request.mob, request.flags);
    let start = if request.flags.swim.is_some() {
        search.swim_start()
    } else if request.flags.fly {
        let at = search.fly_origin(None);
        search.get_start_node(at)
    } else {
        search.get_start()
    };
    // 去重并按 Java `HashMap<Target, BlockPos>` 桶序排列（`Target.hashCode() = Node.createHash`）。
    // Deduplicate and order by Java's `HashMap<Target, BlockPos>` bucket order.
    let mut unique: Vec<BlockPos> = Vec::with_capacity(request.targets.len());
    for &pos in request.targets {
        if !unique.contains(&pos) {
            unique.push(pos);
        }
    }
    java_hashmap_order(&mut unique, 16, |p| Node::create_hash(p.x, p.y, p.z));
    let mut targets: Vec<Target> = unique
        .into_iter()
        .map(|pos| {
            let node = search.get_node(pos.x, pos.y, pos.z);
            let node = search.nodes[node];
            Target {
                x: node.x,
                y: node.y,
                z: node.z,
                pos,
                best_heuristic: f32::MAX,
                best_node: None,
                reached: false,
            }
        })
        .collect();
    let (visited, mut reached_indices) = search.run_multi(start, &mut targets, request);
    #[cfg(test)]
    {
        use super::timing::imp::PathKey;
        let start_node = search.nodes[start];
        let first = targets[0].pos;
        let key = PathKey {
            start: (start_node.x, start_node.y, start_node.z),
            target: (first.x, first.y, first.z),
            size: (request.mob.width.to_bits(), request.mob.height.to_bits()),
            nav: request.flags.nav_id(),
        };
        let any_ok = !reached_indices.is_empty() || targets.iter().any(|t| t.best_node.is_some());
        super::timing::record_path!(key, visited, any_ok);
    }
    let _ = visited;
    if !reached_indices.is_empty() {
        // `Sets.newHashSetWithExpectedSize(targetSet.size())` 的初始容量。
        let cap = guava_hashset_capacity(targets.len());
        java_hashmap_order(&mut reached_indices, cap, |&idx| {
            let t = &targets[idx];
            Node::create_hash(t.x, t.y, t.z)
        });
        let mut best: Option<Path> = None;
        for idx in reached_indices {
            let t = &targets[idx];
            let Some(best_node) = t.best_node else {
                continue;
            };
            let path = Path::new(search.reconstruct(best_node), t.pos, true);
            let better = best
                .as_ref()
                .is_none_or(|cur| path.node_count() < cur.node_count());
            if better {
                best = Some(path);
            }
        }
        return best.map(|path| path.with_debug(&search, &targets));
    }
    // 未达任一目标：按 `(dist_to_target as f64, node_count)` 取最小，并列保留遍历序第一个。
    let mut best: Option<Path> = None;
    for t in &targets {
        let Some(best_node) = t.best_node else {
            continue;
        };
        let path = Path::new(search.reconstruct(best_node), t.pos, false);
        let better = best.as_ref().is_none_or(|cur| {
            let cmp = f64::from(path.dist_to_target).total_cmp(&f64::from(cur.dist_to_target));
            cmp.is_lt() || (cmp.is_eq() && path.node_count() < cur.node_count())
        });
        if better {
            best = Some(path);
        }
    }
    best.map(|path| path.with_debug(&search, &targets))
}

/// Guava `Sets.newHashSetWithExpectedSize(expected)` -> `Maps.capacity(expected)` ->
/// Java `HashMap.tableSizeFor(cap)`。
fn guava_hashset_capacity(expected: usize) -> usize {
    let cap = if expected < 3 {
        expected + 1
    } else {
        ((expected as f32) / 0.75 + 1.0) as usize
    };
    cap.max(1).next_power_of_two()
}

/// 按 Java `HashMap` 桶序稳定排序：`spread = h ^ (h >>> 16)`，桶号 `spread & (cap - 1)`，
/// 同桶保留插入顺序。
fn java_hashmap_order<T>(items: &mut Vec<T>, initial_cap: usize, hash: impl Fn(&T) -> i32) {
    let mut cap = initial_cap.max(1).next_power_of_two();
    while items.len() > cap * 3 / 4 {
        cap *= 2;
    }
    let mask = cap - 1;
    let mut keyed: Vec<(usize, usize, T)> = items
        .drain(..)
        .enumerate()
        .map(|(idx, item)| {
            let h = hash(&item) as u32;
            let spread = h ^ (h >> 16);
            ((spread as usize) & mask, idx, item)
        })
        .collect();
    keyed.sort_by_key(|&(bucket, idx, _)| (bucket, idx));
    items.extend(keyed.into_iter().map(|(_, _, item)| item));
}

impl<'a> Search<'a> {
    fn new(view: &'a dyn BlockView, mob: PathMob, flags: EvaluatorFlags) -> Self {
        let mut workspace = WORKSPACE
            .try_with(Cell::take)
            .ok()
            .flatten()
            .unwrap_or_default();
        workspace.nodes.clear();
        workspace.by_hash.clear();
        workspace.heap.clear();
        workspace.caches.begin();
        Self {
            view,
            mob,
            flags,
            nodes: workspace.nodes,
            by_hash: workspace.by_hash,
            heap: workspace.heap,
            caches: workspace.caches,
            entity_width: mth::floor_f32(mob.width + 1.0),
            entity_height: mth::floor_f32(mob.height + 1.0),
            entity_depth: mth::floor_f32(mob.width + 1.0),
            min_y: view.min_y(),
            max_y: view.max_y(),
        }
    }

    // ---- 区域读取：`PathNavigationRegion` 把没加载的区块当成虚空 ----

    /// 世界高度外是空气，没加载的区块是虚空空气，其余读视图；按格缓存。
    ///
    /// Air outside the build height, void air in unloaded chunks, otherwise the view;
    /// cached per cell.
    fn state(&self, pos: BlockPos) -> BlockState {
        if pos.y < self.min_y || pos.y > self.max_y {
            return BlockState::AIR;
        }
        self.caches.states.get_or(pos, || {
            if self.view.is_loaded(pos) {
                self.view.block_state(pos)
            } else {
                BlockState(blocks::VOID_AIR)
            }
        })
    }

    /// 空上下文的碰撞形状。潜影盒的形状只在这一格真是潜影盒时才去读：
    /// `block_collision_boxes` 对别的方块不看那个参数。
    ///
    /// The empty-context collision shape. The shulker-box shape is only read when the
    /// cell is a shulker box; `block_collision_boxes` ignores it otherwise.
    fn collision_shape_empty(&self, pos: BlockPos) -> shape::Boxes {
        let state = self.state(pos);
        let piston = state
            .is(blocks::MOVING_PISTON)
            .then(|| self.view.moving_piston_shape(pos))
            .flatten();
        let shulker = if state.is_a(BlockAncestor::ShulkerBoxBlock) {
            self.view.shulker_box_shape(pos)
        } else {
            None
        };
        shape::block_collision_boxes(
            state,
            pos,
            CollisionContext::Empty,
            piston.as_deref(),
            shulker,
        )
    }

    // ---- 节点表 ----

    fn get_node(&mut self, x: i32, y: i32, z: i32) -> usize {
        let hash = Node::create_hash(x, y, z);
        if let Some(&index) = self.by_hash.get(&hash) {
            return index;
        }
        self.nodes.push(Node::new(x, y, z));
        let index = self.nodes.len() - 1;
        self.by_hash.insert(hash, index);
        index
    }

    // ---- 二叉堆，`BinaryHeap` ----

    fn heap_insert(&mut self, node: usize) {
        self.heap.push(node);
        let index = self.heap.len() - 1;
        self.nodes[node].heap_idx = index as i32;
        self.up_heap(index);
    }

    fn heap_pop(&mut self) -> usize {
        let top = self.heap[0];
        let last = self.heap.pop().expect("非空");
        if !self.heap.is_empty() {
            self.heap[0] = last;
            self.nodes[last].heap_idx = 0;
            self.down_heap(0);
        }
        self.nodes[top].heap_idx = -1;
        top
    }

    fn change_cost(&mut self, node: usize, cost: f32) {
        let old = self.nodes[node].f;
        self.nodes[node].f = cost;
        let index = self.nodes[node].heap_idx as usize;
        if cost < old {
            self.up_heap(index);
        } else {
            self.down_heap(index);
        }
    }

    fn up_heap(&mut self, mut index: usize) {
        let node = self.heap[index];
        let cost = self.nodes[node].f;
        while index > 0 {
            let parent_index = (index - 1) >> 1;
            let parent = self.heap[parent_index];
            if !less(cost, self.nodes[parent].f) {
                break;
            }
            self.heap[index] = parent;
            self.nodes[parent].heap_idx = index as i32;
            index = parent_index;
        }
        self.heap[index] = node;
        self.nodes[node].heap_idx = index as i32;
    }

    fn down_heap(&mut self, mut index: usize) {
        let node = self.heap[index];
        let cost = self.nodes[node].f;
        let size = self.heap.len();
        loop {
            let left_index = 1 + (index << 1);
            let right_index = left_index + 1;
            if left_index >= size {
                break;
            }
            let left = self.heap[left_index];
            let left_cost = self.nodes[left].f;
            let (right, right_cost) = if right_index >= size {
                (None, f32::INFINITY)
            } else {
                let right = self.heap[right_index];
                (Some(right), self.nodes[right].f)
            };
            if left_cost < right_cost {
                if !less(left_cost, cost) {
                    break;
                }
                self.heap[index] = left;
                self.nodes[left].heap_idx = index as i32;
                index = left_index;
            } else {
                if !less(right_cost, cost) {
                    break;
                }
                let right = right.expect("右孩子的代价不是无穷大");
                self.heap[index] = right;
                self.nodes[right].heap_idx = index as i32;
                index = right_index;
            }
        }
        self.heap[index] = node;
        self.nodes[node].heap_idx = index as i32;
    }

    // ---- `PathFinder.findPath` 的主循环 ----

    fn reconstruct(&self, best: usize) -> Vec<Node> {
        let mut chain = vec![self.nodes[best]];
        let mut current = self.nodes[best].came_from;
        while let Some(index) = current {
            chain.push(self.nodes[index]);
            current = self.nodes[index].came_from;
        }
        chain.reverse();
        chain
    }

    fn best_h(&self, node: usize, target: &mut Target) -> f32 {
        let distance = self.nodes[node].distance_to(target.x, target.y, target.z);
        if distance < target.best_heuristic {
            target.best_heuristic = distance;
            target.best_node = Some(node);
        }
        mth::java_min_f32(distance, f32::MAX)
    }

    fn best_h_multi(&self, node: usize, targets: &mut [Target]) -> f32 {
        let mut min = f32::MAX;
        for target in targets.iter_mut() {
            let distance = self.nodes[node].distance_to(target.x, target.y, target.z);
            if distance < target.best_heuristic {
                target.best_heuristic = distance;
                target.best_node = Some(node);
            }
            min = mth::java_min_f32(distance, min);
        }
        min
    }

    /// 多目标版本的 `PathFinder.findPath` 主循环。
    fn run_multi(
        &mut self,
        start: usize,
        targets: &mut [Target],
        request: &MultiTargetPathRequest<'_>,
    ) -> (u64, Vec<usize>) {
        self.nodes[start].g = 0.0;
        let h = self.best_h_multi(start, targets);
        self.nodes[start].h = h;
        self.nodes[start].f = h;
        self.heap.clear();
        self.heap_insert(start);
        let max_visited =
            (request.max_visited_nodes as f32 * request.max_visited_nodes_multiplier) as i32;
        let max_distance = request.max_distance_from_start;
        let mut visited = 0;
        let mut reached = Vec::new();
        let mut neighbours = Vec::with_capacity(8);
        while !self.heap.is_empty() {
            visited += 1;
            if visited >= max_visited {
                break;
            }
            let current = self.heap_pop();
            self.nodes[current].closed = true;
            let node = self.nodes[current];
            for (idx, target) in targets.iter_mut().enumerate() {
                if node.distance_manhattan(target.x, target.y, target.z)
                    <= request.reach_range as f32
                {
                    target.reached = true;
                    reached.push(idx);
                }
            }
            if !reached.is_empty() {
                break;
            }
            let start_node = self.nodes[start];
            if node.distance_to(start_node.x, start_node.y, start_node.z) >= max_distance {
                continue;
            }
            neighbours.clear();
            self.get_neighbors(current, &mut neighbours);
            for &neighbour in &neighbours {
                let other = self.nodes[neighbour];
                let current_node = self.nodes[current];
                let distance = current_node.distance_to(other.x, other.y, other.z);
                self.nodes[neighbour].walked_distance = current_node.walked_distance + distance;
                let g = current_node.g + distance + other.cost_malus;
                let in_open = self.nodes[neighbour].in_open_set();
                if self.nodes[neighbour].walked_distance < max_distance
                    && (!in_open || g < self.nodes[neighbour].g)
                {
                    self.nodes[neighbour].came_from = Some(current);
                    self.nodes[neighbour].g = g;
                    let h = self.best_h_multi(neighbour, targets) * 1.5;
                    self.nodes[neighbour].h = h;
                    let f = g + h;
                    if in_open {
                        self.change_cost(neighbour, f);
                    } else {
                        self.nodes[neighbour].f = f;
                        self.heap_insert(neighbour);
                    }
                }
            }
        }
        (visited.max(0) as u64, reached)
    }

    /// 返回这一轮从开放表里弹出的节点数，也就是 A\* 展开的节点数。
    fn run(&mut self, start: usize, target: &mut Target, request: &PathRequest) -> u64 {
        self.nodes[start].g = 0.0;
        let h = self.best_h(start, target);
        self.nodes[start].h = h;
        self.nodes[start].f = h;
        self.heap.clear();
        self.heap_insert(start);
        let max_visited =
            (request.max_visited_nodes as f32 * request.max_visited_nodes_multiplier) as i32;
        let max_distance = request.max_distance_from_start;
        let mut visited = 0;
        let mut neighbours = Vec::with_capacity(8);
        while !self.heap.is_empty() {
            visited += 1;
            if visited >= max_visited {
                break;
            }
            let current = self.heap_pop();
            self.nodes[current].closed = true;
            let node = self.nodes[current];
            if node.distance_manhattan(target.x, target.y, target.z) <= request.reach_range as f32 {
                target.reached = true;
                break;
            }
            let start_node = self.nodes[start];
            if node.distance_to(start_node.x, start_node.y, start_node.z) >= max_distance {
                continue;
            }
            neighbours.clear();
            self.get_neighbors(current, &mut neighbours);
            for &neighbour in &neighbours {
                let other = self.nodes[neighbour];
                let current_node = self.nodes[current];
                let distance = current_node.distance_to(other.x, other.y, other.z);
                self.nodes[neighbour].walked_distance = current_node.walked_distance + distance;
                let g = current_node.g + distance + other.cost_malus;
                let in_open = self.nodes[neighbour].in_open_set();
                if self.nodes[neighbour].walked_distance < max_distance
                    && (!in_open || g < self.nodes[neighbour].g)
                {
                    self.nodes[neighbour].came_from = Some(current);
                    self.nodes[neighbour].g = g;
                    let h = self.best_h(neighbour, target) * 1.5;
                    self.nodes[neighbour].h = h;
                    let f = g + h;
                    if in_open {
                        self.change_cost(neighbour, f);
                    } else {
                        self.nodes[neighbour].f = f;
                        self.heap_insert(neighbour);
                    }
                }
            }
        }
        // 展开数不会为负（`i32` 是为了和官方的 `maxVisitedNodes` 比较）。
        visited.max(0) as u64
    }

    // ---- `WalkNodeEvaluator` ----

    fn malus(&self, path_type: PathType) -> f32 {
        // `AmphibiousNodeEvaluator.prepare` 临时把三种类型的代价改掉。
        // `AmphibiousNodeEvaluator.prepare` temporarily overrides three costs.
        if self.flags.amphibious {
            match path_type {
                PathType::Water => return 0.0,
                PathType::Walkable => return 6.0,
                PathType::WaterBorder => return 4.0,
                _ => {}
            }
        }
        self.mob.malus.get(path_type)
    }

    fn mob_jump_height(&self) -> f64 {
        mth::java_max(1.125, f64::from(self.mob.max_up_step))
    }

    /// `getStart`。
    fn get_start(&mut self) -> usize {
        let mob = self.mob;
        // `AmphibiousNodeEvaluator.getStart`：在水里时取包围盒最小角，y 加 0.5 再取整。
        // `AmphibiousNodeEvaluator.getStart`: in water, the box's minimum corner with y
        // floored after adding 0.5.
        if self.flags.amphibious && mob.in_water {
            let bounds = mob.bounding_box();
            return self.get_start_node(BlockPos::new(
                mth::floor(bounds.min_x),
                mth::floor(bounds.min_y + if self.flags.frog { 0.0 } else { 0.5 }),
                mth::floor(bounds.min_z),
            ));
        }
        let mut y = mth::floor(mob.position.y);
        let containing =
            |y: i32| BlockPos::new(mth::floor(mob.position.x), y, mth::floor(mob.position.z));
        let mut state = self.state(containing(y));
        // `mob.canStandOnFluid(fluid)`（炽足兽站在岩浆上）：往上越过岩浆，起点是最上面
        // 那格岩浆。
        // `mob.canStandOnFluid(fluid)` (a strider on lava): climb through the lava and start
        // on the topmost lava cell.
        let stands_on_lava =
            matches!(mob.context, CollisionContext::Entity(entity) if entity.stands_on_lava);
        if stands_on_lava && state.fluid().is_lava() {
            while state.fluid().is_lava() {
                y += 1;
                state = self.state(containing(y));
            }
            y -= 1;
        } else if self.flags.can_float && mob.in_floatable_fluid {
            while state.fluid().is_tagged(fluid_tags::ENTITY_FLOATABLE) {
                y += 1;
                state = self.state(containing(y));
            }
            y -= 1;
        } else if mob.on_ground {
            y = mth::floor(mob.position.y + 0.5);
        } else {
            let mut cursor = mth::floor(mob.position.y + 1.0);
            while cursor > self.min_y {
                y = cursor;
                cursor -= 1;
                let below = self.state(containing(cursor));
                if !below.is_air() && !is_pathfindable_land(below) {
                    break;
                }
            }
        }
        let block = mob.block_position();
        if !self.can_start_at(BlockPos::new(block.x, y, block.z)) {
            let bounds = mob.bounding_box();
            let corners = [
                (bounds.min_x, bounds.min_z),
                (bounds.min_x, bounds.max_z),
                (bounds.max_x, bounds.min_z),
                (bounds.max_x, bounds.max_z),
            ];
            for (x, z) in corners {
                let pos = BlockPos::new(mth::floor(x), y, mth::floor(z));
                if self.can_start_at(pos) {
                    return self.get_start_node(pos);
                }
            }
        }
        self.get_start_node(BlockPos::new(block.x, y, block.z))
    }

    fn get_start_node(&mut self, pos: BlockPos) -> usize {
        let node = self.get_node(pos.x, pos.y, pos.z);
        let path_type = self.cached_path_type(pos.x, pos.y, pos.z);
        self.nodes[node].path_type = path_type;
        self.nodes[node].cost_malus = self.malus(path_type);
        node
    }

    fn can_start_at(&mut self, pos: BlockPos) -> bool {
        let path_type = self.cached_path_type(pos.x, pos.y, pos.z);
        path_type != PathType::Open && self.malus(path_type) >= 0.0
    }

    /// `getNeighbors`：北、东、南、西，然后四个对角。
    fn get_neighbors(&mut self, parent: usize, out: &mut Vec<usize>) {
        if let Some(allow_breaching) = self.flags.swim {
            return self.swim_neighbors(parent, allow_breaching, out);
        }
        if self.flags.fly {
            return self.fly_neighbors(parent, out);
        }
        let node = self.nodes[parent];
        let mut jump_size = 0;
        let above = self.cached_path_type(node.x, node.y + 1, node.z);
        let here = self.cached_path_type(node.x, node.y, node.z);
        if self.malus(above) >= 0.0 && here != PathType::StickyHoney {
            jump_size = mth::floor_f32(mth::java_max_f32(1.0, self.mob.max_up_step));
        }
        let floor = self.floor_level(node.pos());
        let mut reusable: [Option<usize>; 4] = [None; 4];
        for direction in HORIZONTAL {
            let (dx, _, dz) = direction.normal();
            let found = self.find_accepted_node(
                node.x + dx,
                node.y,
                node.z + dz,
                jump_size,
                floor,
                direction,
                here,
            );
            reusable[data_2d(direction)] = found;
            if self.is_neighbor_valid(found, parent) {
                out.push(found.expect("刚检查过"));
            }
        }
        for direction in HORIZONTAL {
            let clockwise = direction.clockwise();
            if self.is_diagonal_valid(
                parent,
                reusable[data_2d(direction)],
                reusable[data_2d(clockwise)],
            ) {
                let (dx, _, dz) = direction.normal();
                let (cx, _, cz) = clockwise.normal();
                let found = self.find_accepted_node(
                    node.x + dx + cx,
                    node.y,
                    node.z + dz + cz,
                    jump_size,
                    floor,
                    direction,
                    here,
                );
                if self.is_diagonal_node_valid(found) {
                    out.push(found.expect("刚检查过"));
                }
            }
        }
        if self.flags.amphibious {
            // `AmphibiousNodeEvaluator.getNeighbors`：再接受上下两个水里的邻居。
            // `AmphibiousNodeEvaluator.getNeighbors`: also accept the water cells above
            // and below.
            let floor = self.floor_level(node.pos());
            let up = self.find_accepted_node(
                node.x,
                node.y + 1,
                node.z,
                jump_size.saturating_sub(1).max(0),
                floor,
                Direction::Up,
                here,
            );
            let down = self.find_accepted_node(
                node.x,
                node.y - 1,
                node.z,
                jump_size,
                floor,
                Direction::Down,
                here,
            );
            if self.is_vertical_neighbor_valid(up, parent) {
                out.push(up.expect("刚检查过"));
            }
            if self.is_vertical_neighbor_valid(down, parent) && here != PathType::Trapdoor {
                out.push(down.expect("刚检查过"));
            }
        }
        if self.flags.frog {
            // `prefersShallowSwimming`：海平面下 10 格以外的水邻居，每被列出一次代价加一。
            // `prefersShallowSwimming`: a water neighbour more than ten blocks below sea
            // level costs one more every time it is listed.
            let deep = self.view.sea_level() - 10;
            for &index in out.iter() {
                let node = &mut self.nodes[index];
                if node.path_type == PathType::Water && node.y < deep {
                    node.cost_malus += 1.0;
                }
            }
        }
    }

    /// `AmphibiousNodeEvaluator.isVerticalNeighborValid`：邻居合法并且是水。
    ///
    /// `AmphibiousNodeEvaluator.isVerticalNeighborValid`: a valid water neighbour.
    fn is_vertical_neighbor_valid(&self, node: Option<usize>, parent: usize) -> bool {
        node.is_some_and(|index| {
            self.is_neighbor_valid(Some(index), parent)
                && self.nodes[index].path_type == PathType::Water
        })
    }

    fn is_neighbor_valid(&self, node: Option<usize>, parent: usize) -> bool {
        node.is_some_and(|index| {
            let node = &self.nodes[index];
            !node.closed && (node.cost_malus >= 0.0 || self.nodes[parent].cost_malus < 0.0)
        })
    }

    fn is_diagonal_valid(&self, root: usize, first: Option<usize>, second: Option<usize>) -> bool {
        let (Some(first), Some(second)) = (first, second) else {
            return false;
        };
        let root = &self.nodes[root];
        let (a, b) = (&self.nodes[first], &self.nodes[second]);
        if b.y > root.y || a.y > root.y {
            return false;
        }
        if a.path_type == PathType::WalkableDoor || b.path_type == PathType::WalkableDoor {
            return false;
        }
        if self.mob.width > 1.0 && (a.cost_malus > 0.0 || b.cost_malus > 0.0) {
            return false;
        }
        let fence_like = b.path_type == PathType::Fence
            && a.path_type == PathType::Fence
            && f64::from(self.mob.width) < 0.5;
        (b.y < root.y || b.cost_malus >= 0.0 || fence_like)
            && (a.y < root.y || a.cost_malus >= 0.0 || fence_like)
    }

    fn is_diagonal_node_valid(&self, node: Option<usize>) -> bool {
        node.is_some_and(|index| {
            let node = &self.nodes[index];
            !node.closed && node.path_type != PathType::WalkableDoor && node.cost_malus >= 0.0
        })
    }

    #[expect(clippy::too_many_arguments, reason = "官方方法就是这几个参数")]
    fn find_accepted_node(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        jump_size: i32,
        parent_floor: f64,
        direction: Direction,
        parent_type: PathType,
    ) -> Option<usize> {
        let mut node = None;
        let floor = self.floor_level(BlockPos::new(x, y, z));
        if floor - parent_floor > self.mob_jump_height() {
            return None;
        }
        let path_type = self.cached_path_type(x, y, z);
        let malus = self.malus(path_type);
        if malus >= 0.0 {
            node = Some(self.node_with_cost(x, y, z, path_type, malus));
        }
        if partial_collision(parent_type)
            && let Some(index) = node
            && self.nodes[index].cost_malus >= 0.0
            && !self.can_reach_without_collision(index)
        {
            node = None;
        }
        if path_type == PathType::Walkable {
            return node;
        }
        // `AmphibiousNodeEvaluator` 把水当成可走的路，不再往水下找地面。
        // `AmphibiousNodeEvaluator` treats water as walkable and does not search below.
        if path_type == PathType::Water && self.flags.amphibious {
            return node;
        }
        let blocked = node.is_none_or(|index| self.nodes[index].cost_malus < 0.0);
        if blocked
            && jump_size > 0
            && (path_type != PathType::Fence || self.flags.can_walk_over_fences)
            && path_type != PathType::UnpassableRail
            && path_type != PathType::Trapdoor
            && path_type != PathType::PowderSnow
        {
            node = self.try_jump_on(x, y, z, jump_size, parent_floor, direction, parent_type);
        } else if path_type == PathType::Water && !self.flags.can_float {
            node = self.first_non_water_below(x, y, z, node);
        } else if path_type == PathType::Open {
            node = self.first_ground_below(x, y, z);
        } else if partial_collision(path_type) && node.is_none() {
            node = Some(self.closed_node(x, y, z, path_type));
        }
        node
    }

    fn node_with_cost(&mut self, x: i32, y: i32, z: i32, path_type: PathType, malus: f32) -> usize {
        let node = self.get_node(x, y, z);
        self.nodes[node].path_type = path_type;
        self.nodes[node].cost_malus = mth::java_max_f32(self.nodes[node].cost_malus, malus);
        node
    }

    fn blocked_node(&mut self, x: i32, y: i32, z: i32) -> usize {
        let node = self.get_node(x, y, z);
        self.nodes[node].path_type = PathType::Blocked;
        self.nodes[node].cost_malus = -1.0;
        node
    }

    fn closed_node(&mut self, x: i32, y: i32, z: i32, path_type: PathType) -> usize {
        let node = self.get_node(x, y, z);
        self.nodes[node].closed = true;
        self.nodes[node].path_type = path_type;
        self.nodes[node].cost_malus = default_malus(path_type);
        node
    }

    #[expect(clippy::too_many_arguments, reason = "官方方法就是这几个参数")]
    fn try_jump_on(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        jump_size: i32,
        parent_floor: f64,
        direction: Direction,
        parent_type: PathType,
    ) -> Option<usize> {
        let index = self.find_accepted_node(
            x,
            y + 1,
            z,
            jump_size - 1,
            parent_floor,
            direction,
            parent_type,
        )?;
        if self.mob.width >= 1.0 {
            return Some(index);
        }
        let node = self.nodes[index];
        if node.path_type != PathType::Open && node.path_type != PathType::Walkable {
            return Some(index);
        }
        let (sx, _, sz) = direction.normal();
        let centre_x = f64::from(x - sx) + 0.5;
        let centre_z = f64::from(z - sz) + 0.5;
        let half = f64::from(self.mob.width) / 2.0;
        let bottom = self.floor_level(BlockPos::new(
            mth::floor(centre_x),
            y + 1,
            mth::floor(centre_z),
        )) + 0.001;
        let top = f64::from(self.mob.height) + self.floor_level(node.pos()) - 0.002;
        // 官方 `AABB` 的构造函数逐轴取小、取大。
        // The vanilla `AABB` constructor takes the min and max per axis.
        let bounds = Aabb::new(
            centre_x - half,
            mth::java_min(bottom, top),
            centre_z - half,
            centre_x + half,
            mth::java_max(bottom, top),
            centre_z + half,
        );
        if self.has_collisions(bounds) {
            None
        } else {
            Some(index)
        }
    }

    fn first_non_water_below(
        &mut self,
        x: i32,
        mut y: i32,
        z: i32,
        mut node: Option<usize>,
    ) -> Option<usize> {
        y -= 1;
        while y > self.min_y {
            let path_type = self.cached_path_type(x, y, z);
            if path_type != PathType::Water {
                return node;
            }
            let malus = self.malus(path_type);
            node = Some(self.node_with_cost(x, y, z, path_type, malus));
            y -= 1;
        }
        node
    }

    fn first_ground_below(&mut self, x: i32, y: i32, z: i32) -> Option<usize> {
        let mut current = y - 1;
        while current >= self.min_y {
            if y - current > self.mob.max_fall_distance {
                return Some(self.blocked_node(x, current, z));
            }
            let path_type = self.cached_path_type(x, current, z);
            let malus = self.malus(path_type);
            if path_type != PathType::Open {
                if malus >= 0.0 {
                    return Some(self.node_with_cost(x, current, z, path_type, malus));
                }
                return Some(self.blocked_node(x, current, z));
            }
            current -= 1;
        }
        Some(self.blocked_node(x, y, z))
    }

    /// `canReachWithoutCollision`：从生物现在的碰撞盒扫过去，不是从父节点。
    fn can_reach_without_collision(&self, node: usize) -> bool {
        let node = self.nodes[node];
        let mut bounds = self.mob.bounding_box();
        let size_x = bounds.max_x - bounds.min_x;
        let size_y = bounds.max_y - bounds.min_y;
        let size_z = bounds.max_z - bounds.min_z;
        let mut delta = Vec3::new(
            f64::from(node.x) - self.mob.position.x + size_x / 2.0,
            f64::from(node.y) - self.mob.position.y + size_y / 2.0,
            f64::from(node.z) - self.mob.position.z + size_z / 2.0,
        );
        let size = (size_x + size_y + size_z) / 3.0;
        let steps = mth::ceil(delta.length() / size);
        delta = delta.scale(f64::from(1.0_f32 / steps as f32));
        for _ in 1..=steps {
            bounds = bounds.moved(delta.x, delta.y, delta.z);
            if self.has_collisions(bounds) {
                return false;
            }
        }
        true
    }

    /// `hasCollisions`：`!noCollision(mob, box)`，方块按生物的碰撞上下文，加上世界边界。
    fn has_collisions(&self, bounds: Aabb) -> bool {
        has_block_collision(self.view, bounds, self.mob.context, |pos| self.state(pos))
    }

    fn floor_level(&self, pos: BlockPos) -> f64 {
        if (self.flags.can_float || self.flags.amphibious)
            && self
                .state(pos)
                .fluid()
                .is_tagged(fluid_tags::ENTITY_FLOATABLE)
        {
            return f64::from(pos.y) + 0.5;
        }
        let below = pos.below();
        f64::from(below.y) + max_y(&self.collision_shape_empty(below))
    }

    fn cached_path_type(&self, x: i32, y: i32, z: i32) -> PathType {
        self.caches
            .mobs
            .get_or(BlockPos::new(x, y, z), || self.path_type_of_mob(x, y, z))
    }

    /// `getPathTypeWithinMobBB` 里的每一次 `getPathType` 都是虚分派：飞行的求值器
    /// 用自己那一版，其余仍是 `getPathTypeStatic`。按格缓存。
    ///
    /// Every `getPathType` in `getPathTypeWithinMobBB` is virtual: the flying evaluator
    /// uses its own version, the rest keep `getPathTypeStatic`. Cached per cell.
    fn cell_type(&self, pos: BlockPos) -> PathType {
        self.caches.cells.get_or(pos, || {
            if self.flags.fly {
                self.fly_path_type(pos)
            } else {
                self.path_type_static(pos)
            }
        })
    }

    /// `getPathTypeOfMob`。
    fn path_type_of_mob(&self, x: i32, y: i32, z: i32) -> PathType {
        let mut types = [false; 27];
        let mut count = 0;
        let cell_type = |pos: BlockPos| self.cell_type(pos);
        for i in 0..self.entity_width {
            for j in 0..self.entity_height {
                for k in 0..self.entity_depth {
                    let mut path_type = cell_type(BlockPos::new(i + x, j + y, k + z));
                    // `FrogNodeEvaluator.getPathType`：脚下是偏好落点时直接算 `OPEN`。
                    // `FrogNodeEvaluator.getPathType`: `OPEN` above a preferred jump block.
                    let lily = self.flags.frog
                        && self
                            .state(BlockPos::new(i + x, j + y - 1, k + z))
                            .is_tagged(mc_bamboo_data::tags::block_tags::FROG_PREFER_JUMP_TO);
                    if lily {
                        path_type = PathType::Open;
                    }
                    if !lily && self.flags.amphibious && path_type == PathType::Water {
                        // `AmphibiousNodeEvaluator.getPathType`：水贴着任意一个
                        // `BLOCKED` 邻居时算 `WATER_BORDER`。
                        // Water next to any `BLOCKED` cell becomes `WATER_BORDER`.
                        let here = BlockPos::new(i + x, j + y, k + z);
                        for direction in Direction::ALL {
                            let (dx, dy, dz) = direction.normal();
                            let neighbour =
                                self.state(BlockPos::new(here.x + dx, here.y + dy, here.z + dz));
                            if state_path_type(neighbour) == PathType::Blocked {
                                path_type = PathType::WaterBorder;
                                break;
                            }
                        }
                    }
                    let mob_pos = self.mob.block_position();
                    if path_type == PathType::DoorWoodClosed
                        && self.flags.can_open_doors
                        && self.flags.can_pass_doors
                    {
                        path_type = PathType::WalkableDoor;
                    }
                    if path_type == PathType::DoorOpen && !self.flags.can_pass_doors {
                        path_type = PathType::Blocked;
                    }
                    if path_type == PathType::Rail
                        && cell_type(mob_pos) != PathType::Rail
                        && cell_type(mob_pos.below()) != PathType::Rail
                    {
                        path_type = PathType::UnpassableRail;
                    }
                    if !types[path_type as usize] {
                        types[path_type as usize] = true;
                        count += 1;
                    }
                }
            }
        }
        let ordered = ALL_PATH_TYPES
            .iter()
            .copied()
            .filter(|&t| types[t as usize]);
        if count == 1 {
            return ordered.clone().next().expect("一种");
        }
        if types[PathType::Fence as usize] {
            return PathType::Fence;
        }
        if types[PathType::UnpassableRail as usize] {
            return PathType::UnpassableRail;
        }
        let mut best = PathType::Blocked;
        let mut best_malus = self.malus(PathType::Blocked);
        for path_type in ordered {
            let malus = self.malus(path_type);
            if malus < 0.0 {
                return path_type;
            }
            if malus >= best_malus {
                best_malus = malus;
                best = path_type;
            }
        }
        let centre = cell_type(BlockPos::new(x, y, z));
        if self.entity_width > 1 {
            let lower = self.malus(centre) < best_malus;
            let danger = lower && self.malus(PathType::BigMobsCloseToDanger) < best_malus;
            return if danger {
                PathType::BigMobsCloseToDanger
            } else {
                best
            };
        }
        if centre == PathType::Open && best != PathType::Open && best_malus == 0.0 {
            return PathType::Open;
        }
        best
    }

    fn path_type_static(&self, pos: BlockPos) -> PathType {
        path_type_static_with(
            &|pos| self.state(pos),
            &|pos| self.neighbours_safe(pos),
            self.min_y,
            pos,
        )
    }

    /// 这一格 3×3×3 邻域覆盖到的段都没有寻路的危险邻居方块：`checkNeighbourBlocks`
    /// 读到的每一格都只会是这些段里的状态，一个危险的都没有，结果一定是传入的类型。
    ///
    /// Every section covering this cell's 3×3×3 neighbourhood is free of dangerous
    /// pathfinding neighbours, so every cell `checkNeighbourBlocks` reads is a state of
    /// those sections and the result is the type passed in.
    fn neighbours_safe(&self, pos: BlockPos) -> bool {
        let (low_x, high_x) = (pos.x.wrapping_sub(1) >> 4, pos.x.wrapping_add(1) >> 4);
        let (low_y, high_y) = (pos.y.wrapping_sub(1) >> 4, pos.y.wrapping_add(1) >> 4);
        let (low_z, high_z) = (pos.z.wrapping_sub(1) >> 4, pos.z.wrapping_add(1) >> 4);
        for section_x in low_x..=high_x {
            for section_y in low_y..=high_y {
                for section_z in low_z..=high_z {
                    let safe = self.caches.sections.get_or(
                        BlockPos::new(section_x, section_y, section_z),
                        || {
                            self.view
                                .section_is_safe_path_neighbor(section_x, section_y, section_z)
                        },
                    );
                    if !safe {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// `FlyNodeEvaluator.getPathType`：`OPEN` 格只被下方改成 `FIRE` / `DAMAGING` /
    /// `COCOA` / `FENCE` / `WALKABLE`，保留 `OPEN` 时要按传入的类型再查一遍邻居。
    ///
    /// `FlyNodeEvaluator.getPathType`: an `OPEN` cell only changes to `FIRE` / `DAMAGING` /
    /// `COCOA` / `FENCE` / `WALKABLE` from below, and the neighbour scan keeps the type it
    /// was given.
    fn fly_path_type(&self, pos: BlockPos) -> PathType {
        let state_at = |pos: BlockPos| self.state(pos);
        let mut path_type = state_path_type(state_at(pos));
        if path_type == PathType::Open && pos.y > self.min_y {
            let below_pos = pos.below();
            let below = state_path_type(state_at(below_pos));
            path_type = match below {
                PathType::Fire | PathType::Lava => PathType::Fire,
                PathType::Damaging => PathType::Damaging,
                PathType::Cocoa => PathType::Cocoa,
                // 自己站着的那格是栅栏时不算栅栏，保持 `OPEN`。
                // A fence directly under the mob itself stays `OPEN`.
                PathType::Fence if below_pos != self.mob.block_position() => PathType::Fence,
                other
                    if !matches!(other, PathType::Walkable | PathType::Open | PathType::Water) =>
                {
                    PathType::Walkable
                }
                _ => PathType::Open,
            };
        }
        if matches!(path_type, PathType::Walkable | PathType::Open) && !self.neighbours_safe(pos) {
            path_type = check_neighbour_blocks_or(&state_at, pos, path_type);
        }
        path_type
    }
}

/// `WalkNodeEvaluator.getPathTypeStatic(mob, pos)`：直接读世界，不经寻路区域。
pub fn static_path_type(view: &dyn BlockView, pos: BlockPos) -> PathType {
    path_type_static_with(&|pos| view.block_state(pos), &|_| false, view.min_y(), pos)
}

/// `getPathTypeStatic`。
///
/// `neighbours_safe(pos)` 为真时这一格的邻居里没有危险方块，省掉逐格扫描；
/// 给假就照常扫。
///
/// When `neighbours_safe(pos)` holds, no neighbour is dangerous and the scan is skipped;
/// false scans as usual.
fn path_type_static_with(
    state_at: &impl Fn(BlockPos) -> BlockState,
    neighbours_safe: &impl Fn(BlockPos) -> bool,
    min_y: i32,
    pos: BlockPos,
) -> PathType {
    let own = state_path_type(state_at(pos));
    if own != PathType::Open || pos.y < min_y + 1 {
        return own;
    }
    match state_path_type(state_at(pos.below())) {
        PathType::Open | PathType::Water | PathType::Lava | PathType::Walkable => PathType::Open,
        PathType::Fire => PathType::Fire,
        PathType::Damaging => PathType::Damaging,
        PathType::StickyHoney => PathType::StickyHoney,
        PathType::PowderSnow => PathType::OnTopOfPowderSnow,
        PathType::DamageCautious => PathType::DamageCautious,
        PathType::Trapdoor => PathType::OnTopOfTrapdoor,
        _ if neighbours_safe(pos) => PathType::Walkable,
        _ => check_neighbour_blocks(state_at, pos),
    }
}

/// `checkNeighbourBlocks(ctx, x, y, z, WALKABLE)`：按 x、y、z 的顺序，第一个危险的邻居说了算。
fn check_neighbour_blocks(state_at: &impl Fn(BlockPos) -> BlockState, pos: BlockPos) -> PathType {
    check_neighbour_blocks_or(state_at, pos, PathType::Walkable)
}

/// `checkNeighbourBlocks(..., blockPathType)`：没有危险邻居时返回传入的类型。
fn check_neighbour_blocks_or(
    state_at: &impl Fn(BlockPos) -> BlockState,
    pos: BlockPos,
    unchanged: PathType,
) -> PathType {
    for dx in -1..=1 {
        for dy in -1..=1 {
            for dz in -1..=1 {
                if dx == 0 && dz == 0 {
                    continue;
                }
                match state_path_type(state_at(pos.offset(dx, dy, dz))) {
                    PathType::Damaging => return PathType::DamagingInNeighbor,
                    PathType::Fire | PathType::Lava => return PathType::FireInNeighbor,
                    PathType::Water => return PathType::WaterBorder,
                    PathType::DamageCautious => return PathType::DamageCautious,
                    _ => {}
                }
            }
        }
    }
    unchanged
}

/// Java 的 `a < b`：有 NaN 时为假。堆的上滤、下滤写成「不小于就停」。
fn less(first: f32, second: f32) -> bool {
    first.partial_cmp(&second) == Some(std::cmp::Ordering::Less)
}

/// `Direction.Plane.HORIZONTAL` 的顺序。
const HORIZONTAL: [Direction; 4] = [
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
];

/// `Direction.get2DDataValue`。
const fn data_2d(direction: Direction) -> usize {
    match direction {
        Direction::South => 0,
        Direction::West => 1,
        Direction::North => 2,
        _ => 3,
    }
}

const ALL_PATH_TYPES: [PathType; 27] = [
    PathType::Blocked,
    PathType::Open,
    PathType::Walkable,
    PathType::WalkableDoor,
    PathType::Trapdoor,
    PathType::PowderSnow,
    PathType::OnTopOfPowderSnow,
    PathType::Fence,
    PathType::Lava,
    PathType::Water,
    PathType::WaterBorder,
    PathType::Rail,
    PathType::UnpassableRail,
    PathType::FireInNeighbor,
    PathType::Fire,
    PathType::DamagingInNeighbor,
    PathType::Damaging,
    PathType::DoorOpen,
    PathType::DoorWoodClosed,
    PathType::DoorIronClosed,
    PathType::Breach,
    PathType::Leaves,
    PathType::StickyHoney,
    PathType::Cocoa,
    PathType::DamageCautious,
    PathType::OnTopOfTrapdoor,
    PathType::BigMobsCloseToDanger,
];

fn partial_collision(path_type: PathType) -> bool {
    matches!(
        path_type,
        PathType::Fence | PathType::DoorWoodClosed | PathType::DoorIronClosed
    )
}

/// `VoxelShape.max(Y)`，空形状不调用。
pub(crate) fn max_y(shape: &[Aabb]) -> f64 {
    if shape.is_empty() {
        return 0.0;
    }
    shape
        .iter()
        .map(|bounds| bounds.max_y)
        .fold(f64::NEG_INFINITY, f64::max)
}

/// `WalkNodeEvaluator.getPathTypeFromState`。表里没有的是形状依赖方块实体或实体的
/// 那几种方块（竹子、潜影盒、移动活塞、滴水石锥、细雪、脚手架、硫磺刺）；它们走同一条
/// 判断链，链上用到的只有标签、流体和生成期导出的 `isPathfindable(LAND)`，都和形状无关。
///
/// `WalkNodeEvaluator.getPathTypeFromState`. States missing from the table (dynamic
/// shapes) take the same chain, which only needs tags, the fluid and the exported
/// `isPathfindable(LAND)`.
pub fn state_path_type(state: BlockState) -> PathType {
    if let Some(found) = mc_bamboo_data::path_type_of_state(state.0) {
        return found;
    }
    if state.is_air() {
        return PathType::Open;
    }
    if state.is(blocks::POWDER_SNOW) {
        return PathType::PowderSnow;
    }
    if state.is_tagged(mc_bamboo_data::tags::block_tags::SPELEOTHEMS) {
        return PathType::DamageCautious;
    }
    let fluid = state.fluid();
    if fluid.is_tagged(fluid_tags::LAVA) {
        return PathType::Lava;
    }
    if !state.is_pathfindable_land() {
        return PathType::Blocked;
    }
    if fluid.is_tagged(fluid_tags::WATER) {
        return PathType::Water;
    }
    PathType::Open
}

/// `BlockBehaviour.isPathfindable(state, LAND)`，生成期从官方逐状态导出。
pub fn is_pathfindable_land(state: BlockState) -> bool {
    state.is_pathfindable_land()
}

/// `CollisionGetter.noCollision(entity, box)` 的反面，没有实体碰撞体。
pub(crate) fn has_block_collision(
    view: &dyn BlockView,
    bounds: Aabb,
    context: CollisionContext,
    state_at: impl Fn(BlockPos) -> BlockState,
) -> bool {
    let collisions = crate::world::collect_block_collisions(
        bounds,
        context,
        crate::world::CollisionBlocks {
            block_at: |pos| state_at(pos),
            piston_at: |pos| view.moving_piston_shape(pos),
            shulker_at: |pos| view.shulker_box_shape(pos),
        },
    );
    if !collisions.is_empty() {
        return true;
    }
    let centre_x = (bounds.min_x + bounds.max_x) / 2.0;
    let centre_z = (bounds.min_z + bounds.max_z) / 2.0;
    !view
        .world_border()
        .no_border_collision(centre_x, centre_z, bounds)
}

// ---- `SwimNodeEvaluator` ----

/// `Direction.values()` 的顺序：下、上、北、南、西、东。
///
/// The order of `Direction.values()`: down, up, north, south, west, east.
const SWIM_DIRECTIONS: [(i32, i32, i32); 6] = [
    (0, -1, 0),
    (0, 1, 0),
    (0, 0, -1),
    (0, 0, 1),
    (-1, 0, 0),
    (1, 0, 0),
];

/// `Direction.Plane.HORIZONTAL`（北、东、南、西）在 [`SWIM_DIRECTIONS`] 里的下标，
/// 和各自 `getClockWise()` 的下标。
///
/// Indices into [`SWIM_DIRECTIONS`] of `Direction.Plane.HORIZONTAL` (north, east, south,
/// west), each paired with its `getClockWise()`.
const SWIM_DIAGONALS: [(usize, usize); 4] = [(2, 5), (5, 3), (3, 4), (4, 2)];

impl Search<'_> {
    /// `SwimNodeEvaluator.getStart`：包围盒最小角，y 加 0.5 再取整。
    ///
    /// `SwimNodeEvaluator.getStart`: the box's minimum corner, y floored after adding 0.5.
    fn swim_start(&mut self) -> usize {
        let bounds = self.mob.bounding_box();
        self.get_node(
            mth::floor(bounds.min_x),
            mth::floor(bounds.min_y + 0.5),
            mth::floor(bounds.min_z),
        )
    }

    fn swim_open(&self, slot: Option<usize>) -> Option<usize> {
        slot.filter(|&index| !self.nodes[index].closed)
    }

    fn swim_has_malus(&self, slot: Option<usize>) -> bool {
        slot.is_some_and(|index| self.nodes[index].cost_malus >= 0.0)
    }

    /// `SwimNodeEvaluator.getNeighbors`：六个方向，再加两边都可走的四个水平对角。
    ///
    /// `SwimNodeEvaluator.getNeighbors`: the six directions, then the four horizontal
    /// diagonals whose two sides are both passable.
    fn swim_neighbors(&mut self, parent: usize, breaching: bool, out: &mut Vec<usize>) {
        let node = self.nodes[parent];
        let mut found = [None; 6];
        for (slot, (dx, dy, dz)) in found.iter_mut().zip(SWIM_DIRECTIONS) {
            *slot = self.swim_accepted_node(node.x + dx, node.y + dy, node.z + dz, breaching);
            out.extend(self.swim_open(*slot));
        }
        for (first, second) in SWIM_DIAGONALS {
            if !self.swim_has_malus(found[first]) || !self.swim_has_malus(found[second]) {
                continue;
            }
            let x = node.x + SWIM_DIRECTIONS[first].0 + SWIM_DIRECTIONS[second].0;
            let z = node.z + SWIM_DIRECTIONS[first].2 + SWIM_DIRECTIONS[second].2;
            let diagonal = self.swim_accepted_node(x, node.y, z, breaching);
            out.extend(self.swim_open(diagonal));
        }
    }

    /// `SwimNodeEvaluator.findAcceptedNode`。没有流体的格子每被问到一次就再加 8，
    /// 和官方一样会累加。
    ///
    /// `SwimNodeEvaluator.findAcceptedNode`. A fluid-less cell gains another 8 every time
    /// it is asked for, accumulating exactly as vanilla does.
    fn swim_accepted_node(&mut self, x: i32, y: i32, z: i32, breaching: bool) -> Option<usize> {
        let path_type = self.swim_cached_path_type(x, y, z);
        if !(breaching && path_type == PathType::Breach || path_type == PathType::Water) {
            return None;
        }
        let cost = self.malus(path_type);
        if cost < 0.0 {
            return None;
        }
        let index = self.get_node(x, y, z);
        let dry = self.state(BlockPos::new(x, y, z)).fluid().is_empty();
        let node = &mut self.nodes[index];
        node.path_type = path_type;
        node.cost_malus = mth::java_max_f32(node.cost_malus, cost);
        if dry {
            node.cost_malus += 8.0;
        }
        Some(index)
    }

    fn swim_cached_path_type(&self, x: i32, y: i32, z: i32) -> PathType {
        self.caches
            .mobs
            .get_or(BlockPos::new(x, y, z), || self.swim_path_type(x, y, z))
    }

    /// `SwimNodeEvaluator.getPathTypeOfMob`：实体占的每一格都要是水（或可以跃出的空气），
    /// 循环结束后再看最后一格能不能在水里寻路。
    ///
    /// `SwimNodeEvaluator.getPathTypeOfMob`: every cell the entity covers must be water
    /// (or breachable air); after the loop the last visited cell decides between water
    /// and blocked.
    fn swim_path_type(&self, x: i32, y: i32, z: i32) -> PathType {
        let mut last = BlockPos::new(x, y, z);
        for xx in x..x + self.entity_width {
            for yy in y..y + self.entity_height {
                for zz in z..z + self.entity_depth {
                    last = BlockPos::new(xx, yy, zz);
                    let state = self.state(last);
                    let fluid = state.fluid();
                    let below = self.state(last.below());
                    if fluid.is_empty() && below.is_pathfindable_water() && state.is_air() {
                        return PathType::Breach;
                    }
                    if !fluid.is_tagged(fluid_tags::WATER) {
                        return PathType::Blocked;
                    }
                }
            }
        }
        if self.state(last).is_pathfindable_water() {
            PathType::Water
        } else {
            PathType::Blocked
        }
    }
}

impl Search<'_> {
    /// `FlyNodeEvaluator.getStart`。小型生物按需抽取最多十个点，其余看包围盒四角。
    /// Small mobs sample up to ten points lazily. Larger mobs try the box corners.
    fn fly_origin(&self, random: Option<&mut JavaRandom>) -> BlockPos {
        let mob = self.mob;
        let start_y = if self.flags.can_float && mob.in_water {
            let mut y = mth::floor(mob.position.y);
            let at =
                |y: i32| BlockPos::new(mth::floor(mob.position.x), y, mth::floor(mob.position.z));
            while self.state(at(y)).is(blocks::WATER) {
                y += 1;
            }
            y
        } else {
            mth::floor(mob.position.y + 0.5)
        };
        let start = BlockPos::new(
            mth::floor(mob.position.x),
            start_y,
            mth::floor(mob.position.z),
        );
        if !self.fly_can_start_at(start) {
            let bounds = mob.bounding_box();
            if mob.small_flier() {
                let Some(random) = random else { return start };
                let expand = |size: f64| (f64::from(1.1_f32) - size).max(0.0);
                let area = bounds.inflate(
                    expand(bounds.max_x - bounds.min_x),
                    expand(bounds.max_y - bounds.min_y),
                    expand(bounds.max_z - bounds.min_z),
                );
                let mut sample = |min, max| {
                    let lo = mth::floor(min);
                    lo + random.next_int_bounded(mth::floor(max) - lo + 1)
                };
                for _ in 0..10 {
                    let pos = BlockPos::new(
                        sample(area.min_x, area.max_x),
                        sample(area.min_y, area.max_y),
                        sample(area.min_z, area.max_z),
                    );
                    if self.fly_can_start_at(pos) {
                        return pos;
                    }
                }
                return start;
            }
            let block_y = mth::floor(mob.position.y);
            let corners = [
                (bounds.min_x, bounds.min_z),
                (bounds.min_x, bounds.max_z),
                (bounds.max_x, bounds.min_z),
                (bounds.max_x, bounds.max_z),
            ];
            for (x, z) in corners {
                let pos = BlockPos::new(mth::floor(x), block_y, mth::floor(z));
                if self.fly_can_start_at(pos) {
                    return pos;
                }
            }
        }
        start
    }

    /// `FlyNodeEvaluator.canStartAt`：只要求代价非负，不排除 `OPEN`。
    ///
    /// `FlyNodeEvaluator.canStartAt`: only a non-negative malus, `OPEN` included.
    fn fly_can_start_at(&self, pos: BlockPos) -> bool {
        let path_type = self.cached_path_type(pos.x, pos.y, pos.z);
        self.malus(path_type) >= 0.0
    }

    fn fly_open(&self, slot: Option<usize>) -> Option<usize> {
        slot.filter(|&index| !self.nodes[index].closed)
    }

    fn fly_has_malus(&self, slot: Option<usize>) -> bool {
        slot.is_some_and(|index| self.nodes[index].cost_malus >= 0.0)
    }

    /// `FlyNodeEvaluator.getNeighbors`：六个轴向，再加十二个斜向；斜向要求中间经过的
    /// 轴向邻居都有非负代价。
    ///
    /// `FlyNodeEvaluator.getNeighbors`: the six axis neighbours plus twelve diagonals,
    /// each diagonal requiring the axis neighbours it passes through to have a
    /// non-negative malus.
    fn fly_neighbors(&mut self, parent: usize, out: &mut Vec<usize>) {
        let node = self.nodes[parent];
        let (x, y, z) = (node.x, node.y, node.z);
        // 官方的探测顺序：六个轴向、四个单轴斜向、四个水平对角、八个斜向角。
        // 每次探测都会改节点的代价，所以顺序不能变。
        // Vanilla's probe order: six axis, four slanted, four horizontal diagonals, then
        // eight corners. Every probe changes node costs, so the order matters.
        let south = self.fly_probe(x, y, z + 1);
        out.extend(self.fly_open(south));
        let west = self.fly_probe(x - 1, y, z);
        out.extend(self.fly_open(west));
        let east = self.fly_probe(x + 1, y, z);
        out.extend(self.fly_open(east));
        let north = self.fly_probe(x, y, z - 1);
        out.extend(self.fly_open(north));
        let up = self.fly_probe(x, y + 1, z);
        out.extend(self.fly_open(up));
        let down = self.fly_probe(x, y - 1, z);
        out.extend(self.fly_open(down));

        let south_up = self.fly_probe(x, y + 1, z + 1);
        if self.fly_has_malus(south) && self.fly_has_malus(up) {
            out.extend(self.fly_open(south_up));
        }
        let west_up = self.fly_probe(x - 1, y + 1, z);
        if self.fly_has_malus(west) && self.fly_has_malus(up) {
            out.extend(self.fly_open(west_up));
        }
        let east_up = self.fly_probe(x + 1, y + 1, z);
        if self.fly_has_malus(east) && self.fly_has_malus(up) {
            out.extend(self.fly_open(east_up));
        }
        let north_up = self.fly_probe(x, y + 1, z - 1);
        if self.fly_has_malus(north) && self.fly_has_malus(up) {
            out.extend(self.fly_open(north_up));
        }
        let south_down = self.fly_probe(x, y - 1, z + 1);
        if self.fly_has_malus(south) && self.fly_has_malus(down) {
            out.extend(self.fly_open(south_down));
        }
        let west_down = self.fly_probe(x - 1, y - 1, z);
        if self.fly_has_malus(west) && self.fly_has_malus(down) {
            out.extend(self.fly_open(west_down));
        }
        let east_down = self.fly_probe(x + 1, y - 1, z);
        if self.fly_has_malus(east) && self.fly_has_malus(down) {
            out.extend(self.fly_open(east_down));
        }
        let north_down = self.fly_probe(x, y - 1, z - 1);
        if self.fly_has_malus(north) && self.fly_has_malus(down) {
            out.extend(self.fly_open(north_down));
        }

        let north_east = self.fly_probe(x + 1, y, z - 1);
        if self.fly_has_malus(north) && self.fly_has_malus(east) {
            out.extend(self.fly_open(north_east));
        }
        let south_east = self.fly_probe(x + 1, y, z + 1);
        if self.fly_has_malus(south) && self.fly_has_malus(east) {
            out.extend(self.fly_open(south_east));
        }
        let north_west = self.fly_probe(x - 1, y, z - 1);
        if self.fly_has_malus(north) && self.fly_has_malus(west) {
            out.extend(self.fly_open(north_west));
        }
        let south_west = self.fly_probe(x - 1, y, z + 1);
        if self.fly_has_malus(south) && self.fly_has_malus(west) {
            out.extend(self.fly_open(south_west));
        }

        let north_east_up = self.fly_probe(x + 1, y + 1, z - 1);
        if self.fly_open(north_east_up).is_some()
            && self.fly_corner_open([north_east, north, east, up, north_up, east_up])
        {
            out.extend(self.fly_open(north_east_up));
        }
        let south_east_up = self.fly_probe(x + 1, y + 1, z + 1);
        if self.fly_open(south_east_up).is_some()
            && self.fly_corner_open([south_east, south, east, up, south_up, east_up])
        {
            out.extend(self.fly_open(south_east_up));
        }
        let north_west_up = self.fly_probe(x - 1, y + 1, z - 1);
        if self.fly_open(north_west_up).is_some()
            && self.fly_corner_open([north_west, north, west, up, north_up, west_up])
        {
            out.extend(self.fly_open(north_west_up));
        }
        let south_west_up = self.fly_probe(x - 1, y + 1, z + 1);
        if self.fly_open(south_west_up).is_some()
            && self.fly_corner_open([south_west, south, west, up, south_up, west_up])
        {
            out.extend(self.fly_open(south_west_up));
        }
        let north_east_down = self.fly_probe(x + 1, y - 1, z - 1);
        if self.fly_open(north_east_down).is_some()
            && self.fly_corner_open([north_east, north, east, down, north_down, east_down])
        {
            out.extend(self.fly_open(north_east_down));
        }
        let south_east_down = self.fly_probe(x + 1, y - 1, z + 1);
        if self.fly_open(south_east_down).is_some()
            && self.fly_corner_open([south_east, south, east, down, south_down, east_down])
        {
            out.extend(self.fly_open(south_east_down));
        }
        let north_west_down = self.fly_probe(x - 1, y - 1, z - 1);
        if self.fly_open(north_west_down).is_some()
            && self.fly_corner_open([north_west, north, west, down, north_down, west_down])
        {
            out.extend(self.fly_open(north_west_down));
        }
        let south_west_down = self.fly_probe(x - 1, y - 1, z + 1);
        if self.fly_open(south_west_down).is_some()
            && self.fly_corner_open([south_west, south, west, down, south_down, west_down])
        {
            out.extend(self.fly_open(south_west_down));
        }
    }

    /// `FlyNodeEvaluator.getNeighbors` 里的 `isOpen` 加 `hasMalus`。
    ///
    /// `isOpen` and `hasMalus` from `FlyNodeEvaluator.getNeighbors`.
    fn fly_corner_open(&self, nodes: [Option<usize>; 6]) -> bool {
        nodes.iter().all(|slot| self.fly_has_malus(*slot))
    }
    /// `FlyNodeEvaluator.findAcceptedNode`：代价非负就建节点，`WALKABLE` 再加一。
    ///
    /// `FlyNodeEvaluator.findAcceptedNode`: non-negative costs build a node, and
    /// `WALKABLE` adds one more.
    fn fly_probe(&mut self, x: i32, y: i32, z: i32) -> Option<usize> {
        let path_type = self.cached_path_type(x, y, z);
        let malus = self.malus(path_type);
        if malus < 0.0 {
            return None;
        }
        let index = self.get_node(x, y, z);
        let node = &mut self.nodes[index];
        node.path_type = path_type;
        node.cost_malus = mth::java_max_f32(node.cost_malus, malus);
        if path_type == PathType::Walkable {
            node.cost_malus += 1.0;
        }
        Some(index)
    }
}

#[cfg(test)]
mod tests;
