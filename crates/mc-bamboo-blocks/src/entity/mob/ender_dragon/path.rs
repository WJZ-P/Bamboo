//! 24 个路径点和 A*：`EnderDragon.findClosestNode`、`findPath`、`reconstructPath`，
//! 开放表照 `BinaryHeap` 的上浮 / 下沉（同代价时的先后决定了路径）。
//!
//! The 24 path nodes and the A* search, with vanilla's `BinaryHeap` order.

use mc_bamboo_core::{BlockPos, mth};

use super::DragonState;
use crate::entity::ctx::BlockView;

/// `nodeAdjacency`：第 i 个点能直飞到哪些点（位掩码）。
pub const ADJACENCY: [i32; 24] = [
    6146, 8197, 8202, 16404, 32808, 32848, 65696, 131_392, 131_712, 263_424, 526_848, 525_313,
    1_581_057, 3_166_214, 2_138_120, 6_373_424, 4_358_208, 12_910_976, 9_044_480, 9_706_496,
    15_216_640, 13_688_832, 11_763_712, 8_257_536,
];

/// 一条路径（官方 `Path` 用到的那几样）：节点位置和下一个要去的下标。
///
/// A path: the node positions and the next index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DragonPath {
    pub nodes: Vec<BlockPos>,
    pub next: usize,
}

impl DragonPath {
    /// `isDone()`。
    pub fn is_done(&self) -> bool {
        self.next >= self.nodes.len()
    }

    /// `getNextNodePos()`（只在没走完时调）。
    pub fn next_pos(&self) -> BlockPos {
        self.nodes[self.next]
    }

    /// `advance()`。
    pub fn advance(&mut self) {
        self.next += 1;
    }
}

/// `findClosestNode()` 第一次建点：外圈 12 个（半径 60，高 +5）、中圈 8 个（半径 40，
/// 高 +15）、内圈 4 个（半径 20，高 +5），高度取 `MOTION_BLOCKING_NO_LEAVES`，不低于 73。
///
/// The 24 nodes built on the first `findClosestNode()`.
pub fn build_nodes(view: &dyn BlockView) -> [BlockPos; 24] {
    std::array::from_fn(|index| {
        let i = index as i32;
        let (radius, step, local, lift) = if i < 12 {
            (60.0_f32, 0.261_799_4_f32, i, 5)
        } else if i < 20 {
            // `(float) (Math.PI / 8)` 和 `(float) (Math.PI / 4)` 就是这两个常量。
            (40.0, std::f32::consts::FRAC_PI_8, i - 12, 15)
        } else {
            (20.0, std::f32::consts::FRAC_PI_4, i - 20, 5)
        };
        let angle = f64::from(2.0 * (-std::f32::consts::PI + step * local as f32));
        let x = mth::floor_f32(radius * mth::cos(angle));
        let z = mth::floor_f32(radius * mth::sin(angle));
        let top = view.motion_blocking_no_leaves_y(BlockPos::new(x, 0, z));
        BlockPos::new(x, 73.max(top + lift), z)
    })
}

/// `Node.distanceToSqr(Node)`：整数差先转 `float`。
fn distance_sqr(a: BlockPos, b: BlockPos) -> f32 {
    let dx = (b.x - a.x) as f32;
    let dy = (b.y - a.y) as f32;
    let dz = (b.z - a.z) as f32;
    dx * dx + dy * dy + dz * dz
}

/// `Node.distanceTo(Node)`：`Mth.sqrt(float)`。
fn distance(a: BlockPos, b: BlockPos) -> f32 {
    mth::sqrt_f32(distance_sqr(a, b))
}

/// 起点下标：没有龙战、或者水晶全没了，只在内两圈（12 往后）找。
fn first_index(state: &DragonState) -> usize {
    if state.alive_crystals().is_none_or(|alive| alive == 0) {
        12
    } else {
        0
    }
}

/// `findClosestNode()`：没建点就先建，再按龙的位置找最近的点。
///
/// `findClosestNode()`.
pub fn find_closest_node_to_self(
    state: &mut DragonState,
    view: &dyn BlockView,
    position: mc_bamboo_core::Vec3,
) -> usize {
    if state.nodes.is_none() {
        state.nodes = Some(Box::new(build_nodes(view)));
    }
    find_closest_node(state, position.x, position.y, position.z)
}

/// `findClosestNode(x, y, z)`：距离平方（`float`）严格小于 10000 和当前最好的才换；
/// 一个都不够近时返回 0。
///
/// `findClosestNode(x, y, z)`.
pub fn find_closest_node(state: &DragonState, x: f64, y: f64, z: f64) -> usize {
    let probe = BlockPos::new(mth::floor(x), mth::floor(y), mth::floor(z));
    let mut best = 10_000.0_f32;
    let mut found = 0;
    let Some(nodes) = &state.nodes else {
        return 0;
    };
    for (index, node) in nodes.iter().enumerate().skip(first_index(state)) {
        let d = distance_sqr(*node, probe);
        if d < best {
            best = d;
            found = index;
        }
    }
    found
}

/// A* 的一个节点：`Node` 里 A* 要的字段。
#[derive(Debug, Clone, Copy)]
struct Search {
    g: f32,
    h: f32,
    f: f32,
    came_from: Option<usize>,
    closed: bool,
    heap_idx: i32,
}

impl Default for Search {
    fn default() -> Self {
        Self {
            g: 0.0,
            h: 0.0,
            f: 0.0,
            came_from: None,
            closed: false,
            heap_idx: -1,
        }
    }
}

/// `BinaryHeap` 里的 `<`（代价不会是 NaN）。
fn less(a: f32, b: f32) -> bool {
    a < b
}

/// `BinaryHeap`：存节点下标，代价读 `Search.f`。
struct Heap {
    items: Vec<usize>,
}

impl Heap {
    fn insert(&mut self, search: &mut [Search; 24], node: usize) {
        self.items.push(node);
        let index = self.items.len() - 1;
        search[node].heap_idx = index as i32;
        self.up(search, index);
    }

    fn pop(&mut self, search: &mut [Search; 24]) -> usize {
        let top = self.items[0];
        let last = self.items.pop().expect("非空才弹");
        if !self.items.is_empty() {
            self.items[0] = last;
            search[last].heap_idx = 0;
            self.down(search, 0);
        }
        search[top].heap_idx = -1;
        top
    }

    fn change_cost(&mut self, search: &mut [Search; 24], node: usize, cost: f32) {
        let old = search[node].f;
        search[node].f = cost;
        let index = search[node].heap_idx as usize;
        if cost < old {
            self.up(search, index);
        } else {
            self.down(search, index);
        }
    }

    fn up(&mut self, search: &mut [Search; 24], mut index: usize) {
        let node = self.items[index];
        let cost = search[node].f;
        while index > 0 {
            let parent_index = (index - 1) >> 1;
            let parent = self.items[parent_index];
            if !less(cost, search[parent].f) {
                break;
            }
            self.items[index] = parent;
            search[parent].heap_idx = index as i32;
            index = parent_index;
        }
        self.items[index] = node;
        search[node].heap_idx = index as i32;
    }

    fn down(&mut self, search: &mut [Search; 24], mut index: usize) {
        let node = self.items[index];
        let cost = search[node].f;
        let size = self.items.len();
        loop {
            let left_index = 1 + (index << 1);
            let right_index = left_index + 1;
            if left_index >= size {
                break;
            }
            let left = self.items[left_index];
            let left_cost = search[left].f;
            let (right, right_cost) = if right_index >= size {
                (None, f32::INFINITY)
            } else {
                let right = self.items[right_index];
                (Some(right), search[right].f)
            };
            if left_cost < right_cost {
                if !less(left_cost, cost) {
                    break;
                }
                self.items[index] = left;
                search[left].heap_idx = index as i32;
                index = left_index;
            } else {
                if !less(right_cost, cost) {
                    break;
                }
                let right = right.expect("右孩子的代价不是无穷大");
                self.items[index] = right;
                search[right].heap_idx = index as i32;
                index = right_index;
            }
        }
        self.items[index] = node;
        search[node].heap_idx = index as i32;
    }
}

/// `findPath(start, end, finalNode)`：在 24 个点上跑 A*，邻居只看起点下标往后的点。
/// 到了终点（或者开放表空了、退到离终点最近的点）就倒推路径；给了 `finalNode` 时它接在
/// 最后。找不到、最近的点就是起点时返回 `None`。
///
/// `findPath(start, end, finalNode)`.
pub fn find_path(
    state: &DragonState,
    start: usize,
    end: usize,
    last: Option<BlockPos>,
) -> Option<DragonPath> {
    let nodes = state.nodes.as_deref()?;
    let mut search = [Search::default(); 24];
    let target = nodes[end];
    search[start].g = 0.0;
    search[start].h = distance(nodes[start], target);
    search[start].f = search[start].h;
    let mut heap = Heap { items: Vec::new() };
    heap.insert(&mut search, start);
    let mut closest = start;
    let from = first_index(state);
    while !heap.items.is_empty() {
        let current = heap.pop(&mut search);
        if nodes[current] == target {
            return Some(reconstruct(nodes, &search, current, last));
        }
        if distance(nodes[current], target) < distance(nodes[closest], target) {
            closest = current;
        }
        search[current].closed = true;
        for next in from..24 {
            if ADJACENCY[current] & (1 << next) <= 0 || search[next].closed {
                continue;
            }
            let g = search[current].g + distance(nodes[current], nodes[next]);
            let open = search[next].heap_idx >= 0;
            if !open || g < search[next].g {
                search[next].came_from = Some(current);
                search[next].g = g;
                search[next].h = distance(nodes[next], target);
                if open {
                    let cost = search[next].g + search[next].h;
                    heap.change_cost(&mut search, next, cost);
                } else {
                    search[next].f = search[next].g + search[next].h;
                    heap.insert(&mut search, next);
                }
            }
        }
    }
    if closest == start {
        return None;
    }
    Some(reconstruct(nodes, &search, closest, last))
}

/// `reconstructPath(start, end)`：从终点顺着 `cameFrom` 倒推；`finalNode` 接在终点后面。
fn reconstruct(
    nodes: &[BlockPos; 24],
    search: &[Search; 24],
    end: usize,
    last: Option<BlockPos>,
) -> DragonPath {
    let mut chain = Vec::new();
    if let Some(last) = last {
        chain.push(last);
    }
    let mut current = Some(end);
    while let Some(index) = current {
        chain.push(nodes[index]);
        current = search[index].came_from;
    }
    chain.reverse();
    DragonPath {
        nodes: chain,
        next: 0,
    }
}
