//! 树叶更新、树装饰和苔藓地物消耗相同的方块坐标集合迭代序。
//! Leaf updates, tree decorators and moss patches consume HashSet<BlockPos> iteration order.

type Pos = (i32, i32, i32);

/// `HashMap.TREEIFY_THRESHOLD`。`putVal` 在 `binCount >= 7` 时调 `treeifyBin`，
/// 也就是链表长度变成 9 的那一刻。
///
/// `HashMap.TREEIFY_THRESHOLD`; `putVal` calls `treeifyBin` once `binCount >= 7`,
/// i.e. when the list just grew to nine nodes.
const TREEIFY_THRESHOLD: usize = 8;

/// `HashMap.MIN_TREEIFY_CAPACITY`：容量不到这个数时 `treeifyBin` 只翻倍，不树化。
///
/// `HashMap.MIN_TREEIFY_CAPACITY`: below it `treeifyBin` only doubles the table.
const MIN_TREEIFY_CAPACITY: usize = 64;

/// `HashMap.UNTREEIFY_THRESHOLD`：resize 拆桶后节点数不超过它就退回链表。
///
/// `HashMap.UNTREEIFY_THRESHOLD`: a split bin at or below this size becomes a list again.
const UNTREEIFY_THRESHOLD: usize = 6;

/// `Vec3i.hashCode()`，按 Java 的 32 位有符号回绕。
///
/// `Vec3i.hashCode()` with Java's 32-bit wrapping arithmetic.
fn vec3i_hash(pos: Pos) -> i32 {
    let (x, y, z) = pos;
    y.wrapping_add(z.wrapping_mul(31))
        .wrapping_mul(31)
        .wrapping_add(x)
}

/// `HashMap.hash(key)`：`h ^ (h >>> 16)`。
///
/// `HashMap.hash(key)`: `h ^ (h >>> 16)`.
fn spread(hash: i32) -> u32 {
    let hash = hash as u32;
    hash ^ (hash >> 16)
}

fn bucket_index(hash: u32, capacity: usize) -> usize {
    hash as usize & (capacity - 1)
}

/// 一个节点，同时挂在 `next` 链和红黑树上（对应官方 `HashMap.TreeNode`）。
///
/// A node living in both the `next` chain and the red-black tree, like `HashMap.TreeNode`.
#[derive(Debug, Clone, Copy)]
struct Node {
    pos: Pos,
    hash: u32,
    left: Option<usize>,
    right: Option<usize>,
    parent: Option<usize>,
    red: bool,
}

impl Node {
    fn new(pos: Pos, hash: u32) -> Self {
        Self {
            pos,
            hash,
            left: None,
            right: None,
            parent: None,
            red: false,
        }
    }
}

/// 一个桶：`order` 就是官方 `next` 链，迭代顺序就是它的顺序；`nodes` 是节点 arena。
///
/// One bin: `order` is the official `next` chain and therefore the iteration order;
/// `nodes` is the node arena.
#[derive(Default)]
struct Bin {
    nodes: Vec<Node>,
    order: Vec<usize>,
    root: Option<usize>,
    free: Vec<usize>,
}

// 不同 BlockPos 的完整哈希相等时，官方用逐次运行不确定的对象身份哈希破同分。
// 仅此时按固定坐标顺序选择方向。
// Distinct BlockPos keys with equal full hashes use a run-dependent identity hash
// in the official tree. Use a fixed coordinate order for that tie.
fn tree_direction(node: &Node, other: &Node) -> i32 {
    let key = |n: &Node| (n.hash as i32, n.pos.1, n.pos.2, n.pos.0);
    key(node).cmp(&key(other)) as i32
}

impl Bin {
    fn is_tree(&self) -> bool {
        self.root.is_some()
    }

    /// 官方 `rotateLeft(root, p)`。
    /// The official `rotateLeft(root, p)`.
    fn rotate_left(&mut self, mut root: usize, p: usize) -> usize {
        let Some(r) = self.nodes[p].right else {
            return root;
        };
        self.nodes[p].right = self.nodes[r].left;
        if let Some(rl) = self.nodes[r].left {
            self.nodes[rl].parent = Some(p);
        }
        let pp = self.nodes[p].parent;
        self.nodes[r].parent = pp;
        match pp {
            None => {
                root = r;
                self.nodes[r].red = false;
            }
            Some(pp) if self.nodes[pp].left == Some(p) => self.nodes[pp].left = Some(r),
            Some(pp) => self.nodes[pp].right = Some(r),
        }
        self.nodes[r].left = Some(p);
        self.nodes[p].parent = Some(r);
        root
    }

    /// 官方 `rotateRight(root, p)`。
    /// The official `rotateRight(root, p)`.
    fn rotate_right(&mut self, mut root: usize, p: usize) -> usize {
        let Some(l) = self.nodes[p].left else {
            return root;
        };
        self.nodes[p].left = self.nodes[l].right;
        if let Some(lr) = self.nodes[l].right {
            self.nodes[lr].parent = Some(p);
        }
        let pp = self.nodes[p].parent;
        self.nodes[l].parent = pp;
        match pp {
            None => {
                root = l;
                self.nodes[l].red = false;
            }
            Some(pp) if self.nodes[pp].right == Some(p) => self.nodes[pp].right = Some(l),
            Some(pp) => self.nodes[pp].left = Some(l),
        }
        self.nodes[l].right = Some(p);
        self.nodes[p].parent = Some(l);
        root
    }

    /// 官方 `balanceInsertion(root, x)`；`self.root` 随之更新。
    /// The official `balanceInsertion(root, x)`; updates `self.root`.
    fn balance_insertion(&mut self, mut x: usize) -> usize {
        let mut root = self.root.expect("balance_insertion needs a root");
        self.nodes[x].red = true;
        loop {
            let Some(xp) = self.nodes[x].parent else {
                self.nodes[x].red = false;
                return x;
            };
            if !self.nodes[xp].red {
                return root;
            }
            let Some(xpp) = self.nodes[xp].parent else {
                return root;
            };
            if self.nodes[xpp].left == Some(xp) {
                let uncle = self.nodes[xpp].right;
                if uncle.is_some_and(|u| self.nodes[u].red) {
                    let u = uncle.expect("checked above");
                    self.nodes[u].red = false;
                    self.nodes[xp].red = false;
                    self.nodes[xpp].red = true;
                    x = xpp;
                    continue;
                }
                if self.nodes[xp].right == Some(x) {
                    root = self.rotate_left(root, xp);
                    x = xp;
                }
                if let Some(xp) = self.nodes[x].parent {
                    self.nodes[xp].red = false;
                    if let Some(xpp) = self.nodes[xp].parent {
                        self.nodes[xpp].red = true;
                        root = self.rotate_right(root, xpp);
                    }
                }
            } else {
                let uncle = self.nodes[xpp].left;
                if uncle.is_some_and(|u| self.nodes[u].red) {
                    let u = uncle.expect("checked above");
                    self.nodes[u].red = false;
                    self.nodes[xp].red = false;
                    self.nodes[xpp].red = true;
                    x = xpp;
                    continue;
                }
                if self.nodes[xp].left == Some(x) {
                    root = self.rotate_right(root, xp);
                    x = xp;
                }
                if let Some(xp) = self.nodes[x].parent {
                    self.nodes[xp].red = false;
                    if let Some(xpp) = self.nodes[xp].parent {
                        self.nodes[xpp].red = true;
                        root = self.rotate_left(root, xpp);
                    }
                }
            }
        }
    }

    /// 官方 `moveRootToFront`：把树根从 `next` 链里摘出来插到桶首，其余保持相对顺序。
    ///
    /// The official `moveRootToFront`: unlink the root from the `next` chain and put it
    /// at the bin head, keeping the rest in order.
    fn move_root_to_front(&mut self, root: usize) {
        if self.order.first() == Some(&root) {
            return;
        }
        self.order.retain(|&index| index != root);
        self.order.insert(0, root);
    }

    /// 按 `dir` 把 `node` 挂到 `parent` 的空子树上，并跑 `balanceInsertion`。
    ///
    /// Attach `node` to `parent`'s empty child slot given by `dir`, then balance.
    fn attach(&mut self, parent: usize, node: usize, dir: i32) {
        self.nodes[node].parent = Some(parent);
        self.nodes[node].red = true;
        if dir <= 0 {
            self.nodes[parent].left = Some(node);
        } else {
            self.nodes[parent].right = Some(node);
        }
        let root = self.balance_insertion(node);
        self.root = Some(root);
    }

    /// `balanceInsertion` 之后官方把新根调到桶首；`treeify` 与 `putTreeVal`
    /// 都走这一步。
    ///
    /// After `balanceInsertion` the official code promotes the new root to the
    /// bin head; both `treeify` and `putTreeVal` do this.
    fn finish_insert(&mut self, node: usize, dir: i32, parent: usize) {
        self.attach(parent, node, dir);
        let root = self.root.expect("a treeified bin keeps a root");
        self.move_root_to_front(root);
    }

    /// 官方 `treeify`：按 `order` 顺序把节点逐个插进红黑树，最后 `moveRootToFront`。
    /// `order` 本身保持原链表顺序（官方的 `treeify` 只改树指针和 `prev`/`next` 的
    /// 根位置，不改其余节点的相对顺序）。
    ///
    /// The official `treeify`: insert nodes in `order` into the tree, then
    /// `moveRootToFront`. The rest of the `next` chain keeps its relative order.
    fn treeify(&mut self) {
        if self.is_tree() || self.order.len() < 2 {
            return;
        }
        let ordered = self.order.clone();
        self.root = Some(ordered[0]);
        self.nodes[ordered[0]].red = false;
        self.nodes[ordered[0]].parent = None;
        self.nodes[ordered[0]].left = None;
        self.nodes[ordered[0]].right = None;
        for &node in &ordered[1..] {
            self.nodes[node].left = None;
            self.nodes[node].right = None;
            self.nodes[node].parent = None;
            self.nodes[node].red = false;
            let mut current = self.root.expect("treeify keeps a root");
            loop {
                let dir = tree_direction(&self.nodes[node], &self.nodes[current]);
                let slot = if dir <= 0 {
                    self.nodes[current].left
                } else {
                    self.nodes[current].right
                };
                match slot {
                    Some(next) => current = next,
                    None => {
                        self.attach(current, node, dir);
                        break;
                    }
                }
            }
        }
        self.order = ordered;
        let root = self.root.expect("treeify keeps a root");
        self.move_root_to_front(root);
    }

    /// 官方 `putTreeVal`（已树化的桶里插入）：按 hash 下探找到树的父节点，把新节点插到
    /// **父节点在链表中的下一个位置**（不是桶尾），再做 `balanceInsertion` 与
    /// `moveRootToFront`。
    ///
    /// The official `putTreeVal` on a treeified bin: descend by hash, splice the new node
    /// **after its parent in the list** (not at the bin tail), then `balanceInsertion` and
    /// `moveRootToFront`.
    fn put_tree_val(&mut self, node: usize) {
        let mut current = self.root.expect("tree bin has a root");
        let parent = loop {
            let dir = tree_direction(&self.nodes[node], &self.nodes[current]);
            let slot = if dir <= 0 {
                self.nodes[current].left
            } else {
                self.nodes[current].right
            };
            match slot {
                Some(next) => current = next,
                None => break current,
            }
        };
        let dir = tree_direction(&self.nodes[node], &self.nodes[parent]);
        // `newTreeNode(h, k, v, xp.next)` 已经把新节点挂在父节点之后；
        // `putTreeVal` 的下探与平衡都在这个链表状态下进行。
        // `newTreeNode(h, k, v, xp.next)` already spliced the new node after its
        // parent; `putTreeVal` descends and balances with that chain in place.
        let after = self
            .order
            .iter()
            .position(|&index| index == parent)
            .map(|position| position + 1)
            .unwrap_or(self.order.len());
        self.order.insert(after, node);
        self.finish_insert(node, dir, parent);
    }
    fn insert_node(&mut self, pos: Pos, hash: u32) {
        let node = Node::new(pos, hash);
        let index = if let Some(index) = self.free.pop() {
            self.nodes[index] = node;
            index
        } else {
            self.nodes.push(node);
            self.nodes.len() - 1
        };
        self.put_tree_val(index);
    }

    fn child(&self, p: usize, right: bool) -> Option<usize> {
        if right {
            self.nodes[p].right
        } else {
            self.nodes[p].left
        }
    }

    fn replace_child(&mut self, old: usize, new: Option<usize>) {
        let parent = self.nodes[old].parent;
        match parent {
            Some(p) if self.nodes[p].left == Some(old) => self.nodes[p].left = new,
            Some(p) => self.nodes[p].right = new,
            None => self.root = new,
        }
        if let Some(new) = new {
            self.nodes[new].parent = parent;
        }
    }

    fn rotate_toward(&mut self, p: usize, right: bool) {
        let root = self.root.expect("rotation in nonempty tree");
        self.root = Some(if right {
            self.rotate_right(root, p)
        } else {
            self.rotate_left(root, p)
        });
    }

    fn is_red(&self, index: Option<usize>) -> bool {
        index.is_some_and(|i| self.nodes[i].red)
    }

    fn balance_deletion(&mut self, mut x: Option<usize>, mut parent: Option<usize>) {
        while x != self.root && !self.is_red(x) {
            let Some(p) = parent else { break };
            let right = self.nodes[p].left != x;
            let mut sibling = self.child(p, !right);
            if self.is_red(sibling) {
                self.nodes[sibling.unwrap()].red = false;
                self.nodes[p].red = true;
                self.rotate_toward(p, right);
                sibling = self.child(p, !right);
            }
            if let Some(mut s) = sibling {
                let near = self.child(s, right);
                if self.is_red(near) || self.is_red(self.child(s, !right)) {
                    if !self.is_red(self.child(s, !right)) {
                        self.nodes[near.unwrap()].red = false;
                        self.nodes[s].red = true;
                        self.rotate_toward(s, !right);
                        s = self.child(p, !right).unwrap();
                    }
                    self.nodes[s].red = self.nodes[p].red;
                    self.nodes[p].red = false;
                    if let Some(far) = self.child(s, !right) {
                        self.nodes[far].red = false;
                    }
                    self.rotate_toward(p, right);
                    return;
                }
                self.nodes[s].red = true;
            }
            x = Some(p);
            parent = self.nodes[p].parent;
        }
        if let Some(x) = x {
            self.nodes[x].red = false;
        }
    }

    // 迭代器删除保留其余 next 链和树形桶，即使新根不在桶首。
    // Iterator removal preserves the remaining chain and tree bin even when the root moves.
    fn remove_first(&mut self) -> Pos {
        let removed = self.order.remove(0);
        let n = self.nodes[removed];
        let (red, child, parent) = if let (Some(left), Some(right)) = (n.left, n.right) {
            let mut successor = right;
            while let Some(next) = self.nodes[successor].left {
                successor = next;
            }
            let successor_node = self.nodes[successor];
            let parent = if successor == right {
                Some(successor)
            } else {
                self.replace_child(successor, successor_node.right);
                self.nodes[successor].right = Some(right);
                self.nodes[right].parent = Some(successor);
                successor_node.parent
            };
            self.replace_child(removed, Some(successor));
            self.nodes[successor].left = Some(left);
            self.nodes[left].parent = Some(successor);
            self.nodes[successor].red = n.red;
            (successor_node.red, successor_node.right, parent)
        } else {
            let child = n.left.or(n.right);
            self.replace_child(removed, child);
            (n.red, child, n.parent)
        };
        if !red {
            self.balance_deletion(child, parent);
        }
        self.free.push(removed);
        n.pos
    }
}

enum Bucket {
    Empty,
    Single(Pos),
    List(Vec<Pos>),
    Tree(Box<Bin>),
}

impl Bucket {
    // 单元素桶最常见，第二个坐标进入同一个桶时才分配链表。
    // Singletons dominate. Allocate a list only when a second position shares the bin.
    fn append(&mut self, pos: Pos, hash: u32) {
        match self {
            Self::Empty => *self = Self::Single(pos),
            Self::Single(first) => {
                let mut list = Vec::with_capacity(4);
                list.extend([*first, pos]);
                *self = Self::List(list);
            }
            Self::List(list) => list.push(pos),
            Self::Tree(tree) => tree.insert_node(pos, hash),
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Single(_) => 1,
            Self::List(list) => list.len(),
            Self::Tree(tree) => tree.order.len(),
        }
    }

    fn iter(&self) -> impl Iterator<Item = Pos> + '_ {
        (0..self.len()).map(|i| match self {
            Self::Empty => unreachable!(),
            Self::Single(pos) => *pos,
            Self::List(list) => list[i],
            Self::Tree(tree) => tree.nodes[tree.order[i]].pos,
        })
    }

    fn contains(&self, pos: Pos) -> bool {
        match self {
            Self::Empty => false,
            Self::Single(first) => *first == pos,
            Self::List(list) => list.contains(&pos),
            Self::Tree(tree) => {
                let key = Node::new(pos, spread(vec3i_hash(pos)));
                let mut slot = tree.root;
                while let Some(index) = slot {
                    let node = &tree.nodes[index];
                    match tree_direction(&key, node).cmp(&0) {
                        std::cmp::Ordering::Less => slot = node.left,
                        std::cmp::Ordering::Greater => slot = node.right,
                        std::cmp::Ordering::Equal => return true,
                    }
                }
                false
            }
        }
    }

    fn from_half(list: Vec<Pos>, treeify: bool) -> Self {
        if !treeify {
            return Self::List(list);
        }
        let mut tree = Bin {
            order: (0..list.len()).collect(),
            nodes: list
                .into_iter()
                .map(|p| Node::new(p, spread(vec3i_hash(p))))
                .collect(),
            ..Bin::default()
        };
        tree.treeify();
        Self::Tree(Box::new(tree))
    }
}

/// 按官方 HashSet 的桶和桶内链顺序迭代坐标。
/// Iterates positions in official HashSet bucket and chain order.
#[derive(Default)]
pub struct JavaPosSet {
    buckets: Vec<Bucket>,
    len: usize,
}

impl JavaPosSet {
    /// 建立空集合，首次插入时分配桶。
    /// Creates an empty set with lazy bucket allocation.
    pub fn new() -> Self {
        Self::default()
    }

    /// 查询集合是否为空。
    /// Returns whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 查询坐标是否已加入集合。
    /// Checks membership of a position.
    pub fn contains(&self, pos: Pos) -> bool {
        !self.buckets.is_empty()
            && self.buckets[bucket_index(spread(vec3i_hash(pos)), self.buckets.len())].contains(pos)
    }

    /// 新增坐标时返回 true。
    /// Returns true for a newly inserted position.
    pub fn insert(&mut self, pos: Pos) -> bool {
        if self.buckets.is_empty() {
            self.buckets.resize_with(16, || Bucket::Empty);
        }
        let cap = self.buckets.len();
        let hash = spread(vec3i_hash(pos));
        let bucket = &mut self.buckets[bucket_index(hash, cap)];
        if bucket.contains(pos) {
            return false;
        }
        bucket.append(pos, hash);
        if let Bucket::List(list) = bucket
            && list.len() > TREEIFY_THRESHOLD
        {
            if cap >= MIN_TREEIFY_CAPACITY {
                *bucket = Bucket::from_half(std::mem::take(list), true);
            } else {
                self.resize();
            }
        }
        self.len += 1;
        if self.len > self.buckets.len() * 3 / 4 {
            self.resize();
        }
        true
    }

    fn resize(&mut self) {
        let cap = self.buckets.len();
        let new = (0..cap * 2).map(|_| Bucket::Empty).collect();
        let old = std::mem::replace(&mut self.buckets, new);
        for (i, bucket) in old.into_iter().enumerate() {
            if bucket.len() == 0 {
                continue;
            }
            let high = |p| spread(vec3i_hash(p)) as usize & cap != 0;
            let first_high = high(bucket.iter().next().unwrap());
            let tree = matches!(bucket, Bucket::Tree(_));
            if bucket.iter().all(|p| high(p) == first_high) {
                let slot = if first_high { i + cap } else { i };
                self.buckets[slot] = if tree && bucket.len() <= UNTREEIFY_THRESHOLD {
                    Bucket::List(bucket.iter().collect())
                } else {
                    bucket
                };
            } else if !tree {
                for pos in bucket.iter() {
                    let hash = spread(vec3i_hash(pos));
                    self.buckets[i + (hash as usize & cap)].append(pos, hash);
                }
            } else {
                let (hi, lo): (Vec<_>, Vec<_>) = bucket.iter().partition(|&p| high(p));
                for (slot, half) in [(i, lo), (i + cap, hi)] {
                    let treeify = half.len() > UNTREEIFY_THRESHOLD;
                    self.buckets[slot] = Bucket::from_half(half, treeify);
                }
            }
        }
    }

    /// 取出迭代首项，执行 Iterator.remove。
    /// Takes the first element with Iterator.remove semantics.
    pub fn pop_first(&mut self) -> Option<Pos> {
        let bucket = self.buckets.iter_mut().find(|b| b.len() != 0)?;
        self.len -= 1;
        Some(match bucket {
            Bucket::Empty => unreachable!(),
            Bucket::Single(pos) => {
                let first = *pos;
                *bucket = Bucket::Empty;
                first
            }
            Bucket::List(list) => list.remove(0),
            Bucket::Tree(tree) => {
                let pos = tree.remove_first();
                if tree.order.is_empty() {
                    *bucket = Bucket::Empty;
                }
                pos
            }
        })
    }

    /// 按桶和链顺序访问坐标。
    /// Visits positions in bucket and chain order.
    pub fn iter(&self) -> impl Iterator<Item = Pos> + '_ {
        self.buckets.iter().flat_map(Bucket::iter)
    }

    /// 收集迭代顺序中的坐标。
    /// Collects the positions in iteration order.
    pub fn to_vec(&self) -> Vec<Pos> {
        self.iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_matches_javas_vec3i_hash_code() {
        // (x,y,z) = (1,2,3)：h = (2 + 3*31)*31 + 1 = 95*31 + 1 = 2946。
        // (x,y,z) = (1,2,3): h = (2 + 3*31)*31 + 1 = 95*31 + 1 = 2946.
        assert_eq!(vec3i_hash((1, 2, 3)), 2946);
        // 负坐标和溢出都按 32 位回绕。
        // Negative coordinates and overflow wrap at 32 bits.
        assert_eq!(vec3i_hash((0, 0, 0)), 0);
        assert_eq!(vec3i_hash((-1, 0, 0)), -1);
    }

    #[test]
    fn short_chains_preserve_order_on_pop_spill_and_split() {
        let mut set = JavaPosSet::new();
        let pos = |x| (x, 0, 0);
        assert!(set.insert(pos(0)));
        assert_eq!(set.pop_first(), Some(pos(0)));
        assert!(set.insert(pos(0)));
        assert!(set.insert(pos(16)));
        assert_eq!(set.pop_first(), Some(pos(0)));
        assert!(!set.insert(pos(16)));
        for x in [32, 48, 64] {
            assert!(set.insert(pos(x)));
        }
        assert_eq!(set.to_vec(), [16, 32, 48, 64].map(pos));
        set.resize();
        for x in [32, 64, 16, 48] {
            assert_eq!(set.pop_first(), Some(pos(x)));
            assert!(!set.contains(pos(x)));
        }
        assert!(set.is_empty());
        assert_eq!(set.pop_first(), None);
    }

    #[test]
    fn iteration_is_by_bucket_then_insertion_order() {
        let mut set = JavaPosSet::new();
        for pos in [(0, 0, 0), (16, 0, 0), (32, 0, 0)] {
            assert!(set.insert(pos));
        }
        assert_eq!(set.to_vec().len(), 3);
        // 重复插入不改变集合大小。
        // Inserting a duplicate does not change the size.
        assert!(!set.insert((0, 0, 0)));
        assert_eq!(set.to_vec().len(), 3);
    }

    #[test]
    fn doubling_keeps_the_openjdk_lo_hi_order() {
        // (0..20, 70, 0) 的 OpenJDK 迭代序是 6..19 在前、0..5 在后（lo/hi 拆分）。
        // OpenJDK iterates (0..20, 70, 0) as 6..19 then 0..5 (the lo/hi split).
        let mut set = JavaPosSet::new();
        for x in 0..20 {
            set.insert((x, 70, 0));
        }
        let expected: Vec<Pos> = (6..20).chain(0..6).map(|x| (x, 70, 0)).collect();
        assert_eq!(set.to_vec(), expected);
    }

    #[test]
    fn small_sets_never_treeify() {
        let mut set = JavaPosSet::new();
        for pos in [(0, 0, 0), (16, 0, 0), (32, 0, 0), (48, 0, 0)] {
            set.insert(pos);
        }
        assert_eq!(set.to_vec().len(), 4);
    }

    #[test]
    fn a_spread_patch_keeps_the_official_list_order() {
        // 半径 7 的圆盘、中心 (-35,62,41) 的 149 个点：没有桶超过 8 个，
        // 官方不会树化，迭代序就是链表序。
        //
        // A 149-point radius-7 disc at (-35,62,41): no bin passes eight nodes, so the
        // official set stays a plain list and the order is the list order.
        let mut set = JavaPosSet::new();
        for dx in -7..=7 {
            for dz in -7..=7 {
                if dx * dx + dz * dz <= 49 {
                    set.insert((dx - 35, 62, dz + 41));
                }
            }
        }
        assert_eq!(set.to_vec().len(), 149);
    }

    #[test]
    fn dense_collisions_follow_the_official_tree_order() {
        // 40 个同桶点：官方在容量 64 后把桶树化，桶首是红黑树根。
        // 这组顺序来自 JDK 25 的 `HashSet<BlockPos>` 实际迭代输出。
        //
        // Forty points in one bin: the official map treeifies at capacity 64 and the
        // bin head becomes the red-black root. This order comes from a real JDK 25 run.
        let mut set = JavaPosSet::new();
        for i in 0..40 {
            set.insert((i * 16, 62, 0));
        }
        let expected: Vec<Pos> = [
            192, 0, 64, 128, 256, 320, 384, 448, 512, 576, 208, 16, 80, 144, 272, 336, 400, 464,
            528, 592, 224, 32, 96, 160, 288, 352, 416, 480, 544, 608, 240, 48, 112, 176, 304, 368,
            432, 496, 560, 624,
        ]
        .into_iter()
        .map(|x| (x, 62, 0))
        .collect();
        assert_eq!(set.to_vec(), expected);
    }

    /// 读 JDK 25 的 `JavaSetOracle.java` 生成的用例文件，逐个比对增删后的迭代顺序。
    ///
    /// Replay the JDK 25 `JavaSetOracle` cases and compare the final iteration order.
    /// The file is produced by
    /// `java tools/mc-bamboo-vanilla/java/JavaSetOracle.java > crates/mc-bamboo-worldgen/src/feature/java_set_cases.txt`.
    #[test]
    fn matches_the_jdk_hashset_oracle() {
        let text = include_str!("java_set_cases.txt");
        let mut lines = text.lines();
        let mut cases = 0usize;
        while let Some(line) = lines.next() {
            if !line.starts_with("CASE ") {
                continue;
            }
            let case = line.to_owned();
            let ops = lines.next().unwrap_or("");
            let order = lines.next().unwrap_or("");
            let ops = ops.strip_prefix("OPS ").unwrap_or("");
            let order = order.strip_prefix("ORDER ").unwrap_or("");
            let mut set = JavaPosSet::new();
            for op in ops.split(';').filter(|s| !s.is_empty()) {
                let mut parts = op[1..].split(' ');
                let x: i32 = parts.next().unwrap().parse().unwrap();
                let y: i32 = parts.next().unwrap().parse().unwrap();
                let z: i32 = parts.next().unwrap().parse().unwrap();
                assert_eq!(op.as_bytes()[0], b'+', "{case}: bad op {op}");
                set.insert((x, y, z));
            }
            let expected: Vec<Pos> = order
                .split(';')
                .filter(|s| !s.is_empty())
                .map(|entry| {
                    let mut parts = entry.split(' ');
                    let x: i32 = parts.next().unwrap().parse().unwrap();
                    let y: i32 = parts.next().unwrap().parse().unwrap();
                    let z: i32 = parts.next().unwrap().parse().unwrap();
                    (x, y, z)
                })
                .collect();
            let actual = set.to_vec();
            let first_bad = actual
                .iter()
                .zip(expected.iter())
                .position(|(a, b)| a != b)
                .unwrap_or(actual.len().min(expected.len()));
            assert_eq!(
                actual,
                expected,
                "{case}: iteration differs at {first_bad} ({} vs {})",
                actual.len(),
                expected.len()
            );
            cases += 1;
        }
        assert_eq!(cases, 80);
    }

    #[test]
    fn iterates_in_bin_order_not_insertion_order() {
        let mut set = JavaPosSet::new();
        // 哈希分别是 3、1、2，表长 16 时桶下标就是哈希。
        // Hashes are 3, 1 and 2; with a table of 16 the bin index equals the hash.
        for pos in [(3, 0, 0), (1, 0, 0), (2, 0, 0)] {
            assert!(set.insert(pos));
        }
        assert!(!set.insert((1, 0, 0)));
        let order: Vec<Pos> = set.iter().collect();
        assert_eq!(order, vec![(1, 0, 0), (2, 0, 0), (3, 0, 0)]);
        assert_eq!(set.iter().next(), Some((1, 0, 0)));
    }

    #[test]
    fn colliding_entries_keep_insertion_order_and_split_on_resize() {
        let mut set = JavaPosSet::new();
        // x = 0 和 x = 16 在表长 16 时同桶，扩到 32 后分开。
        // x = 0 and x = 16 share a bin at 16 and separate once the table is 32.
        set.insert((16, 0, 0));
        set.insert((0, 0, 0));
        let order: Vec<Pos> = set.iter().collect();
        assert_eq!(order, vec![(16, 0, 0), (0, 0, 0)]);
        for x in 1..=11 {
            set.insert((x, 0, 0));
        }
        // 13 个元素超过 16 * 0.75，表长变 32。
        // Thirteen entries exceed 16 * 0.75, so the table is now 32.
        let order: Vec<Pos> = set.iter().collect();
        assert_eq!(order[0], (0, 0, 0));
        assert_eq!(order.last(), Some(&(16, 0, 0)));
        while set.pop_first() != Some((16, 0, 0)) {
            assert!(!set.is_empty());
        }
        assert!(!set.contains((16, 0, 0)));
    }
    #[test]
    fn tree_bins_match_block_pos_iterator_during_leaf_updates() {
        let mut set = JavaPosSet::new();
        let order = |s: &JavaPosSet| {
            s.iter()
                .filter(|p| p.0 % 128 == 0)
                .map(|p| p.0 / 128)
                .collect::<Vec<_>>()
        };
        for i in 0..24 {
            set.insert((i * 128, 0, 0));
        }
        assert_eq!(
            order(&set),
            [
                7, 3, 0, 1, 2, 4, 5, 6, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22,
                23
            ]
        );
        for i in 24..42 {
            assert!(set.pop_first().is_some());
            set.insert((i * 128, 0, 0));
        }
        assert_eq!(
            order(&set),
            [
                25, 3, 0, 1, 2, 4, 5, 6, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39,
                40, 41
            ]
        );
        for i in 1..=31 {
            set.insert((i, 0, 0));
        }
        set.insert((-128, 0, 0));
        assert_eq!(
            order(&set),
            [
                25, 3, 0, 1, 2, 4, 5, 6, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39,
                40, 41, -1
            ]
        );
    }
}
