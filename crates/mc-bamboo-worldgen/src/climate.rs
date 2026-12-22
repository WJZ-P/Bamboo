//! 官方 `net.minecraft.world.level.biome.Climate`：六个气候参数和找最近群系的 R 树。
//!
//! 参数全是定点数（原值乘一万再截断成 long），所以查找里没有浮点。
//! 树的形状会影响平局时挑哪一个，官方的 `build` 怎么排序、怎么分桶，这里照抄。
//! 查找还带着「上一次的结果」当初始候选，平局时上一次赢，所以这个状态也要留着。

mod columns;

use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

pub(crate) use columns::Columns;

use crate::math::quart_to_block;

/// `Climate.PARAMETER_COUNT`。
pub const PARAMETER_COUNT: usize = 7;
/// `Climate.QUANTIZATION_FACTOR`。
const QUANTIZATION_FACTOR: f32 = 10_000.0;
/// `Climate.RTree.CHILDREN_PER_NODE`。
const CHILDREN_PER_NODE: usize = 19;

/// `Climate.quantizeCoord(coord)`。
pub fn quantize(coord: f32) -> i64 {
    (coord * QUANTIZATION_FACTOR) as i64
}

/// `Climate.Parameter`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parameter {
    pub min: i64,
    pub max: i64,
}

impl Parameter {
    pub fn point(value: i64) -> Self {
        Self {
            min: value,
            max: value,
        }
    }

    /// `Climate.Parameter.distance(target)`。
    #[inline]
    fn distance(self, target: i64) -> i64 {
        let above = target.wrapping_sub(self.max);
        let below = self.min.wrapping_sub(target);
        if above > 0 { above } else { below.max(0) }
    }

    /// `Climate.Parameter.span(other)`，`other` 是空的时候返回自己。
    fn span(self, other: Option<Self>) -> Self {
        match other {
            None => self,
            Some(other) => Self {
                min: self.min.min(other.min),
                max: self.max.max(other.max),
            },
        }
    }

    /// 排序用的中心，官方是 `(min + max) / 2L`，long 除法往零取整。
    fn center(self) -> i64 {
        self.min.wrapping_add(self.max) / 2
    }
}

/// `Climate.TargetPoint`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetPoint {
    pub temperature: i64,
    pub humidity: i64,
    pub continentalness: i64,
    pub erosion: i64,
    pub depth: i64,
    pub weirdness: i64,
}

impl TargetPoint {
    /// `Climate.target(...)`：六个浮点量化成定点。
    pub fn of(values: [f32; 6]) -> Self {
        Self {
            temperature: quantize(values[0]),
            humidity: quantize(values[1]),
            continentalness: quantize(values[2]),
            erosion: quantize(values[3]),
            depth: quantize(values[4]),
            weirdness: quantize(values[5]),
        }
    }

    /// `Climate.TargetPoint.toParameterArray()`：第七项是 0，对应 `offset`。
    fn to_array(self) -> [i64; PARAMETER_COUNT] {
        [
            self.temperature,
            self.humidity,
            self.continentalness,
            self.erosion,
            self.depth,
            self.weirdness,
            0,
        ]
    }
}

/// `Climate.ParameterPoint`：六个区间加一个 `offset`，一共七维。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParameterPoint {
    pub space: [Parameter; PARAMETER_COUNT],
}

impl ParameterPoint {
    /// 从生成器导出的 13 个定点数造出来：六个区间加一个 `offset`。
    pub fn from_quantized(values: [i64; 13]) -> Self {
        let mut space = [Parameter::point(0); PARAMETER_COUNT];
        for (index, slot) in space.iter_mut().take(6).enumerate() {
            *slot = Parameter {
                min: values[index * 2],
                max: values[index * 2 + 1],
            };
        }
        space[6] = Parameter::point(values[12]);
        Self { space }
    }

    /// `Climate.ParameterPoint.fitness(target)`，暴力查找用。
    pub fn fitness(&self, target: TargetPoint) -> i64 {
        let array = target.to_array();
        let mut sum: i64 = 0;
        for (parameter, value) in self.space.iter().zip(array) {
            let distance = parameter.distance(value);
            sum = sum.wrapping_add(distance.wrapping_mul(distance));
        }
        sum
    }
}

/// R 树的一个节点。叶子存的是条目下标。
#[derive(Debug)]
enum Node {
    Leaf(usize),
    SubTree {
        space: [Parameter; PARAMETER_COUNT],
        children: Vec<Node>,
    },
}

impl Node {
    fn space<'a>(&'a self, leaves: &'a [ParameterPoint]) -> &'a [Parameter; PARAMETER_COUNT] {
        match self {
            Self::Leaf(index) => &leaves[*index].space,
            Self::SubTree { space, .. } => space,
        }
    }
}

/// `Climate.RTree.Node.distance(target)`。
#[inline]
fn node_distance(space: &[Parameter; PARAMETER_COUNT], target: &[i64; PARAMETER_COUNT]) -> i64 {
    let mut distance: i64 = 0;
    for (parameter, value) in space.iter().zip(target) {
        let delta = parameter.distance(*value);
        distance = distance.wrapping_add(delta.wrapping_mul(delta));
    }
    distance
}

/// `Climate.ParameterList`：一串（参数点，值），带一棵 R 树。
#[derive(Debug)]
pub struct ParameterList<T> {
    points: Arc<[ParameterPoint]>,
    values: Arc<[T]>,
    tree: Arc<SearchTree>,
    /// 按 `depth` 区间分组的条目；区间种类太多时没有。
    /// The entries grouped by `depth` span; absent when there are too many distinct spans.
    groups: Option<Arc<columns::Groups>>,
    /// 该表在进程内的唯一编号，用来索引线程本地的 `lastResult` 槽。
    ///
    /// Process-unique id indexing this table's `lastResult` slot in thread-local storage.
    id: usize,
}

/// 给每个 `ParameterList` 分配一个编号。R 树结构只读、可以全进程共享；官方
/// `Climate.RTree.lastResult` 是实例上的 `ThreadLocal`，所以「上一次命中的叶子」要按
/// 「线程 + 表」分开存，不能放进共享的只读数据里（`Cell` 会让类型变成 `!Sync`）。
///
/// Assign an id to each `ParameterList`. The R-tree is read-only and shareable
/// process-wide; vanilla's `Climate.RTree.lastResult` is a `ThreadLocal` on the
/// instance, so the last-hit leaf is kept per (thread, table) and cannot live in the
/// shared data (a `Cell` would make the type `!Sync`).
static NEXT_PARAMETER_LIST_ID: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    // 按编号索引的「上一次命中叶子」，每条线程一份，编号不够时按需增长。
    // Last-hit leaf indexed by id, one per thread, grown on demand.
    static LAST_RESULTS: RefCell<Vec<Option<usize>>> = const { RefCell::new(Vec::new()) };
}

impl<T> ParameterList<T> {
    /// `new Climate.ParameterList(values)`。
    pub fn new(entries: Vec<(ParameterPoint, T)>) -> Self {
        Self::with_children_per_node(entries, CHILDREN_PER_NODE)
    }

    /// `rebuildWithChildrenPerNode`，测试用。
    pub fn with_children_per_node(
        entries: Vec<(ParameterPoint, T)>,
        children_per_node: usize,
    ) -> Self {
        assert!(
            !entries.is_empty(),
            "need at least one value to build the search tree"
        );
        let mut points = Vec::with_capacity(entries.len());
        let mut values = Vec::with_capacity(entries.len());
        for (point, value) in entries {
            points.push(point);
            values.push(value);
        }
        let leaves: Vec<Node> = (0..points.len()).map(Node::Leaf).collect();
        let root = build(leaves, &points, children_per_node);
        let tree = Arc::new(SearchTree::new(&root, &points));
        let groups = columns::Groups::new(&tree, &points).map(Arc::new);
        Self {
            points: points.into(),
            values: values.into(),
            tree,
            groups,
            id: NEXT_PARAMETER_LIST_ID.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// 另建一份实例：R 树、参数点和值都共用，只有 `lastResult` 槽（`id`）是新的。
    /// 官方每份 `ParameterList` 的 `ThreadLocal` 都是独立的，共用槽会改变搜索起点。
    ///
    /// A second instance sharing the tree, points and values, with a fresh `lastResult`
    /// slot (`id`). Vanilla gives every `ParameterList` its own `ThreadLocal`; sharing
    /// the slot would change the search start point.
    pub fn fork(&self) -> Self {
        Self {
            points: Arc::clone(&self.points),
            values: Arc::clone(&self.values),
            tree: Arc::clone(&self.tree),
            groups: self.groups.clone(),
            id: NEXT_PARAMETER_LIST_ID.fetch_add(1, Ordering::Relaxed),
        }
    }

    pub fn entries(&self) -> impl Iterator<Item = (&ParameterPoint, &T)> {
        self.points.iter().zip(self.values.iter())
    }

    /// `Climate.ParameterList.findValue(target)`，走 R 树。
    #[inline]
    pub fn find_value(&self, target: TargetPoint) -> &T {
        &self.values[self.find_leaf(target)]
    }

    /// [`find_value`](Self::find_value) 命中的那片叶子的下标（条目在表里的序号），同样
    /// 把它记成当前线程的「上一次命中」。
    ///
    /// The index (entry position in the list) of the leaf
    /// [`find_value`](Self::find_value) hits; likewise recorded as this thread's
    /// last hit.
    #[inline]
    pub fn find_leaf(&self, target: TargetPoint) -> usize {
        let array = target.to_array();
        LAST_RESULTS.with(|slots| {
            let mut slots = slots.borrow_mut();
            if slots.len() <= self.id {
                slots.resize(self.id + 1, None);
            }
            let leaf = self.tree.find(&array, slots[self.id], &self.points);
            slots[self.id] = Some(leaf);
            leaf
        })
    }

    /// 给一批竖列备好查找，每列只有 `depth` 不同；这张表分不了组时是 `None`。
    ///
    /// [`Columns::find`] 和 [`find_leaf`](Self::find_leaf) 命中同一片叶子，但「上一次命中」由
    /// 调用方带着，最后用 [`set_last_leaf`](Self::set_last_leaf) 写回。
    ///
    /// Prepare lookups for a batch of columns that vary in `depth` only; `None` when the table
    /// cannot be grouped. [`Columns::find`] hits the same leaf as [`find_leaf`](Self::find_leaf),
    /// but the caller carries the last hit and writes it back with
    /// [`set_last_leaf`](Self::set_last_leaf).
    pub(crate) fn columns(
        &self,
        targets: impl Iterator<Item = TargetPoint>,
    ) -> Option<Columns<'_>> {
        Some(self.groups.as_ref()?.columns(&self.points, targets))
    }

    /// 下标为 `leaf` 的条目的值。
    /// The value of the entry at index `leaf`.
    pub fn value_of(&self, leaf: usize) -> &T {
        &self.values[leaf]
    }

    /// 当前线程上这张表「上一次命中的叶子」，没查过或清掉以后是 `None`。
    ///
    /// This table's last hit leaf on the current thread; `None` before any
    /// lookup or after a reset.
    pub fn last_leaf(&self) -> Option<usize> {
        LAST_RESULTS.with(|slots| slots.borrow().get(self.id).copied().flatten())
    }

    /// 把当前线程上这张表的「上一次命中」拨成 `leaf`（必须是表里条目的下标）。重放一串
    /// 已经知道结果的查询时用：拨到那一串最后命中的叶子，状态就和真查了一遍一样。
    ///
    /// Move this table's last hit on the current thread to `leaf` (which must be
    /// an entry index). Used to replay a sequence of lookups whose results are
    /// known: moving to the sequence's final leaf leaves the same state as
    /// really running it.
    pub fn set_last_leaf(&self, leaf: Option<usize>) {
        debug_assert!(leaf.is_none_or(|leaf| leaf < self.points.len()));
        LAST_RESULTS.with(|slots| {
            let mut slots = slots.borrow_mut();
            if slots.len() <= self.id {
                slots.resize(self.id + 1, None);
            }
            slots[self.id] = leaf;
        });
    }

    /// 清掉当前线程中这张表的「上一次的结果」，从确定的起点重新开始。
    ///
    /// Clear this table's previous result on the current thread to start from a fixed state.
    pub fn reset(&self) {
        self.set_last_leaf(None);
    }
}

/// 查找用的树：每个子树的子节点范围和去向各自连续存放，逐个比较时只扫一段内存。
/// 形状、子节点次序和比较次序都照 [`build`] 的结果，所以平局时挑中的叶子不变。
///
/// The tree used for lookups: each subtree keeps its children's bounds and links
/// in one contiguous run, so comparing them scans a single block of memory. Shape,
/// child order and comparison order all come from [`build`], so ties resolve to
/// the same leaf.
#[derive(Debug)]
struct SearchTree {
    root: Link,
    /// 每个子树的子节点在 `spaces` / `links` 里的范围。
    /// Each subtree's child range in `spaces` / `links`.
    nodes: Vec<(u32, u32)>,
    spaces: Vec<[Parameter; PARAMETER_COUNT]>,
    links: Vec<Link>,
}

#[derive(Debug, Clone, Copy)]
enum Link {
    Leaf(u32),
    SubTree(u32),
}

impl SearchTree {
    fn new(root: &Node, leaves: &[ParameterPoint]) -> Self {
        let mut tree = Self {
            root: Link::Leaf(0),
            nodes: Vec::new(),
            spaces: Vec::new(),
            links: Vec::new(),
        };
        tree.root = tree.add(root, leaves);
        tree
    }

    fn add(&mut self, node: &Node, leaves: &[ParameterPoint]) -> Link {
        let narrow = |value: usize| u32::try_from(value).expect("下标放得进 u32");
        match node {
            Node::Leaf(index) => Link::Leaf(narrow(*index)),
            Node::SubTree { children, .. } => {
                let id = self.nodes.len();
                let start = self.links.len();
                let end = start + children.len();
                self.nodes.push((narrow(start), narrow(end)));
                self.spaces
                    .extend(children.iter().map(|child| *child.space(leaves)));
                self.links.resize(end, Link::Leaf(0));
                for (offset, child) in children.iter().enumerate() {
                    self.links[start + offset] = self.add(child, leaves);
                }
                Link::SubTree(narrow(id))
            }
        }
    }

    /// 全部叶子，按 [`Self::search`] 碰到它们的次序。
    /// Every leaf in the order [`Self::search`] meets them.
    fn visiting_order(&self) -> Vec<u32> {
        fn visit(tree: &SearchTree, link: Link, out: &mut Vec<u32>) {
            match link {
                Link::Leaf(index) => out.push(index),
                Link::SubTree(node) => {
                    let (start, end) = tree.nodes[node as usize];
                    for link in &tree.links[start as usize..end as usize] {
                        visit(tree, *link, out);
                    }
                }
            }
        }
        let mut order = Vec::new();
        visit(self, self.root, &mut order);
        order
    }

    /// `Climate.RTree.search`：根是叶子时直接返回它，否则从 `candidate` 出发往下找。
    ///
    /// `Climate.RTree.search`: a leaf root is the answer; otherwise descend
    /// starting from `candidate`.
    #[inline]
    fn find(
        &self,
        target: &[i64; PARAMETER_COUNT],
        candidate: Option<usize>,
        leaves: &[ParameterPoint],
    ) -> usize {
        match self.root {
            Link::Leaf(index) => index as usize,
            Link::SubTree(node) => {
                let distance = candidate.map_or(i64::MAX, |index| {
                    node_distance(&leaves[index].space, target)
                });
                self.search(node as usize, target, candidate, distance)
                    .0
                    .expect("搜索至少会进一个子节点")
            }
        }
    }

    /// `Climate.RTree.Node.search`。`min_distance` 是 `closest` 到目标的距离（没有候选时
    /// 是 `i64::MAX`），返回找到的叶子和它的距离：官方每进一层、每回一层各重算一次的
    /// 就是这两个数，这里直接带着走。
    ///
    /// `Climate.RTree.Node.search`. `min_distance` is the distance of `closest`
    /// (`i64::MAX` without a candidate) and the result carries the found leaf with
    /// its distance: these are the two values vanilla recomputes on every descent
    /// and return, carried along here instead.
    fn search(
        &self,
        node: usize,
        target: &[i64; PARAMETER_COUNT],
        mut closest: Option<usize>,
        mut min_distance: i64,
    ) -> (Option<usize>, i64) {
        let (start, end) = self.nodes[node];
        let range = start as usize..end as usize;
        for (space, link) in self.spaces[range.clone()].iter().zip(&self.links[range]) {
            let child_distance = node_distance(space, target);
            if min_distance > child_distance {
                match *link {
                    // 官方比较的是引用：子节点本身就是叶子时距离不用重算。
                    Link::Leaf(index) => {
                        min_distance = child_distance;
                        closest = Some(index as usize);
                    }
                    Link::SubTree(child) => {
                        let (leaf, leaf_distance) =
                            self.search(child as usize, target, closest, min_distance);
                        if min_distance > leaf_distance {
                            min_distance = leaf_distance;
                            closest = leaf;
                        }
                    }
                }
            }
        }
        (closest, min_distance)
    }
}

/// `Climate.RTree.Node.search` 的逐字写法，只给测试当参照。
/// The literal `Climate.RTree.Node.search`, kept as the reference for tests.
#[cfg(test)]
fn search_reference(
    node: &Node,
    target: &[i64; PARAMETER_COUNT],
    candidate: Option<usize>,
    leaves: &[ParameterPoint],
) -> usize {
    match node {
        Node::Leaf(index) => *index,
        Node::SubTree { children, .. } => {
            let mut min_distance = candidate.map_or(i64::MAX, |index| {
                node_distance(&leaves[index].space, target)
            });
            let mut closest = candidate;
            for child in children {
                let child_distance = node_distance(child.space(leaves), target);
                if min_distance > child_distance {
                    let leaf = search_reference(child, target, closest, leaves);
                    let leaf_distance = if matches!(child, Node::Leaf(_)) {
                        child_distance
                    } else {
                        node_distance(&leaves[leaf].space, target)
                    };
                    if min_distance > leaf_distance {
                        min_distance = leaf_distance;
                        closest = Some(leaf);
                    }
                }
            }
            closest.expect("搜索至少会进一个子节点")
        }
    }
}

/// `Climate.RTree.build`。
fn build(mut children: Vec<Node>, leaves: &[ParameterPoint], children_per_node: usize) -> Node {
    assert!(
        !children.is_empty(),
        "need at least one child to build a node"
    );
    if children.len() == 1 {
        return children.pop().expect("只有一个子节点");
    }
    if children.len() <= children_per_node {
        // 官方按七个维度的中心的绝对值之和排序。
        children.sort_by_key(|child| {
            child.space(leaves).iter().fold(0_i64, |sum, parameter| {
                sum.wrapping_add(parameter.center().abs())
            })
        });
        return sub_tree(children, leaves);
    }

    let mut min_cost = i64::MAX;
    let mut min_dimension = 0;
    let mut min_buckets: Vec<Vec<Node>> = Vec::new();
    for dimension in 0..PARAMETER_COUNT {
        sort_nodes(&mut children, leaves, dimension, false);
        let buckets = bucketize(&children, leaves, children_per_node);
        let total_cost = buckets.iter().fold(0_i64, |sum, bucket| {
            sum.wrapping_add(cost(&build_parameter_space(bucket, leaves)))
        });
        if min_cost > total_cost {
            min_cost = total_cost;
            min_dimension = dimension;
            min_buckets = buckets;
        }
    }

    // 官方在这里排的是桶（按桶的范围的中心的绝对值），再对每个桶递归。
    let mut bucket_nodes: Vec<Node> = min_buckets
        .into_iter()
        .map(|bucket| sub_tree(bucket, leaves))
        .collect();
    sort_nodes(&mut bucket_nodes, leaves, min_dimension, true);
    let children = bucket_nodes
        .into_iter()
        .map(|bucket| match bucket {
            Node::SubTree { children, .. } => build(children, leaves, children_per_node),
            leaf @ Node::Leaf(_) => leaf,
        })
        .collect();
    sub_tree(children, leaves)
}

/// `Climate.RTree.sort`：先按指定维度，再按后面的维度依次打破平局。
fn sort_nodes(nodes: &mut [Node], leaves: &[ParameterPoint], dimension: usize, absolute: bool) {
    let key = |node: &Node| {
        let space = node.space(leaves);
        let mut keys = [0_i64; PARAMETER_COUNT];
        for offset in 0..PARAMETER_COUNT {
            let center = space[(dimension + offset) % PARAMETER_COUNT].center();
            keys[offset] = if absolute { center.abs() } else { center };
        }
        keys
    };
    nodes.sort_by_key(key);
}

/// `Climate.RTree.bucketize`。
fn bucketize(
    nodes: &[Node],
    leaves: &[ParameterPoint],
    children_per_node: usize,
) -> Vec<Vec<Node>> {
    let count = nodes.len() as f64;
    let per_node = children_per_node as f64;
    let expected = per_node.powf(((count - 0.01).ln() / per_node.ln()).floor()) as usize;
    let mut buckets = Vec::new();
    let mut current: Vec<Node> = Vec::new();
    for node in nodes {
        current.push(clone_node(node, leaves));
        if current.len() >= expected {
            buckets.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        buckets.push(current);
    }
    buckets
}

/// `Climate.RTree.cost(parameterSpace)`。
fn cost(space: &[Parameter; PARAMETER_COUNT]) -> i64 {
    space.iter().fold(0_i64, |sum, parameter| {
        sum.wrapping_add(parameter.max.wrapping_sub(parameter.min).abs())
    })
}

/// `Climate.RTree.buildParameterSpace(children)`。
fn build_parameter_space(
    children: &[Node],
    leaves: &[ParameterPoint],
) -> [Parameter; PARAMETER_COUNT] {
    assert!(!children.is_empty(), "sub tree needs at least one child");
    let mut bounds: [Option<Parameter>; PARAMETER_COUNT] = [None; PARAMETER_COUNT];
    for child in children {
        let space = child.space(leaves);
        for (index, slot) in bounds.iter_mut().enumerate() {
            *slot = Some(space[index].span(*slot));
        }
    }
    bounds.map(|bound| bound.expect("每个维度都有范围"))
}

fn sub_tree(children: Vec<Node>, leaves: &[ParameterPoint]) -> Node {
    let space = build_parameter_space(&children, leaves);
    Node::SubTree { space, children }
}

/// 分桶时官方把节点放进新的列表，这里只搬动叶子下标和子树，所以照原样重建。
fn clone_node(node: &Node, leaves: &[ParameterPoint]) -> Node {
    match node {
        Node::Leaf(index) => Node::Leaf(*index),
        Node::SubTree { children, .. } => {
            let children = children
                .iter()
                .map(|child| clone_node(child, leaves))
                .collect();
            sub_tree(children, leaves)
        }
    }
}

/// `Climate.Sampler`：六个密度函数采样器加上 quart 坐标到方块坐标的换算。
#[derive(Debug)]
pub struct Sampler<'a> {
    pub temperature: &'a crate::sampler::Sampler,
    pub humidity: &'a crate::sampler::Sampler,
    pub continentalness: &'a crate::sampler::Sampler,
    pub erosion: &'a crate::sampler::Sampler,
    pub depth: &'a crate::sampler::Sampler,
    pub weirdness: &'a crate::sampler::Sampler,
}

impl Sampler<'_> {
    /// `Climate.Sampler.sample(quartX, quartY, quartZ)`。
    pub fn sample(
        &self,
        context: &mut crate::sampler::Context,
        quart_x: i32,
        quart_y: i32,
        quart_z: i32,
    ) -> TargetPoint {
        let x = quart_to_block(quart_x);
        let y = quart_to_block(quart_y);
        let z = quart_to_block(quart_z);
        let path = crate::sampler::Path::Point;
        TargetPoint::of([
            self.temperature.sample(context, path, x, y, z),
            self.humidity.sample(context, path, x, y, z),
            self.continentalness.sample(context, path, x, y, z),
            self.erosion.sample(context, path, x, y, z),
            self.depth.sample(context, path, x, y, z),
            self.weirdness.sample(context, path, x, y, z),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(temperature: i64, humidity: i64) -> ParameterPoint {
        ParameterPoint::from_quantized([
            temperature,
            temperature,
            humidity,
            humidity,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ])
    }

    fn target(temperature: i64, humidity: i64) -> TargetPoint {
        TargetPoint {
            temperature,
            humidity,
            continentalness: 0,
            erosion: 0,
            depth: 0,
            weirdness: 0,
        }
    }

    #[test]
    fn quantization_truncates_towards_zero() {
        assert_eq!(quantize(0.4), 4000);
        assert_eq!(quantize(-0.4), -4000);
        assert_eq!(quantize(1.0), 10_000);
    }

    #[test]
    fn parameter_distance_is_zero_inside_the_span() {
        let parameter = Parameter {
            min: -100,
            max: 100,
        };
        assert_eq!(parameter.distance(0), 0);
        assert_eq!(parameter.distance(100), 0);
        assert_eq!(parameter.distance(150), 50);
        assert_eq!(parameter.distance(-150), 50);
    }

    /// R 树找到的那一条和最小的 fitness 一样。
    ///
    /// 不能直接和暴力查找比值：平局时两边挑的不是同一条（暴力取列表里最靠前的，
    /// R 树取遍历先碰到的），官方也是这样。
    fn check_nearest<T: std::fmt::Debug + PartialEq>(
        list: &ParameterList<T>,
        target: TargetPoint,
        place: &str,
    ) {
        let best = list
            .entries()
            .map(|(point, _)| point.fitness(target))
            .min()
            .expect("至少一条");
        let found = list.find_value(target);
        let found_fitness = list
            .entries()
            .find(|(_, value)| *value == found)
            .map(|(point, _)| point.fitness(target))
            .expect("找到的那一条在表里");
        assert_eq!(found_fitness, best, "{place}");
    }

    /// 条目少到不用分桶时，R 树找的是最近的一条。
    #[test]
    fn shallow_trees_find_a_nearest_entry() {
        let mut entries = Vec::new();
        for temperature in -2..=2_i64 {
            for humidity in -2..=2_i64 {
                entries.push((
                    point(temperature * 5000, humidity * 5000),
                    format!("{temperature}:{humidity}"),
                ));
            }
        }
        let list = ParameterList::new(entries);
        for temperature in -20..=20_i64 {
            for humidity in -20..=20_i64 {
                let target = target(temperature * 500, humidity * 500);
                check_nearest(&list, target, &format!("{temperature} {humidity}"));
            }
        }
    }

    /// 条目多到要分桶、要分层时也一样。
    #[test]
    fn deep_trees_find_a_nearest_entry() {
        let mut entries = Vec::new();
        for index in 0..200_i64 {
            entries.push((
                point((index % 17 - 8) * 1200, (index / 17 - 5) * 1500),
                index,
            ));
        }
        let list = ParameterList::new(entries);
        for index in -40..40_i64 {
            let target = target(index * 250, index * -300);
            check_nearest(&list, target, &format!("{index}"));
        }
    }

    /// 「上一次的结果」会被当成初始候选，平局时它赢。
    #[test]
    fn the_previous_result_wins_ties() {
        let entries = vec![(point(-1000, 0), "a"), (point(1000, 0), "b")];
        let list = ParameterList::new(entries);
        list.reset();
        // 正中间的目标到两条的距离相同。
        let first = *list.find_value(target(0, 0));
        let again = *list.find_value(target(0, 0));
        assert_eq!(first, again);
    }

    /// 扁平树和逐字照抄的递归查找挑中同一片叶子：平局很多的表、各种初始候选、
    /// 浅树深树都比一遍。
    ///
    /// The flattened tree picks the same leaf as the literal recursive search,
    /// over tie-heavy tables, every kind of starting candidate and both shallow
    /// and deep trees.
    #[test]
    fn flattened_search_matches_the_recursive_reference() {
        for (count, children_per_node) in [(1, 6), (5, 6), (40, 3), (400, 6), (400, 19)] {
            let mut state = 0x9e37_79b9_7f4a_7c15_u64 ^ count as u64;
            let mut next = |modulus: u64| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state % modulus) as i64
            };
            let points: Vec<ParameterPoint> = (0..count)
                .map(|_| {
                    let mut values = [0_i64; 13];
                    for dimension in 0..6 {
                        let low = (next(9) - 4) * 500;
                        values[dimension * 2] = low;
                        values[dimension * 2 + 1] = low + next(3) * 500;
                    }
                    values[12] = next(2) * 250;
                    ParameterPoint::from_quantized(values)
                })
                .collect();
            let leaves: Vec<Node> = (0..count).map(Node::Leaf).collect();
            let root = build(leaves, &points, children_per_node);
            let tree = SearchTree::new(&root, &points);
            assert_eq!(tree.spaces.len(), tree.links.len());
            let mut ties = 0;
            for round in 0..4000 {
                let mut target = [0_i64; PARAMETER_COUNT];
                for value in target.iter_mut().take(6) {
                    *value = (next(21) - 10) * 250;
                }
                let candidate = (round % 3 != 0).then(|| next(count as u64) as usize);
                let expected = search_reference(&root, &target, candidate, &points);
                assert_eq!(
                    tree.find(&target, candidate, &points),
                    expected,
                    "{count} entries, {children_per_node} per node, round {round}"
                );
                let best = node_distance(&points[expected].space, &target);
                ties += points
                    .iter()
                    .filter(|point| node_distance(&point.space, &target) == best)
                    .count()
                    - 1;
            }
            assert!(count == 1 || ties > 0, "the table should produce ties");
        }
    }

    #[test]
    fn tie_history_is_isolated_by_thread_and_table() {
        let entries = [(point(-1000, 0), "a"), (point(1000, 0), "b")];
        let first = ParameterList::new(entries.to_vec());
        let second = ParameterList::new(entries.to_vec());
        let tie = target(0, 0);
        assert_eq!(*first.find_value(target(-1000, 0)), "a");
        assert_eq!(*second.find_value(target(1000, 0)), "b");

        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    assert_eq!(*first.find_value(target(1000, 0)), "b");
                    assert_eq!(*first.find_value(tie), "b");
                    first.reset();
                })
                .join()
                .unwrap();
        });

        assert_eq!(*first.find_value(tie), "a");
        assert_eq!(*second.find_value(tie), "b");
    }
}
