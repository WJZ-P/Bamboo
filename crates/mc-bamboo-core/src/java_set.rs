//! 坐标与实体编号共用的集合迭代序。 / Hash set iteration for positions and entity ids.

use std::cmp::Ordering;

/// 集合键的原始哈希及完整哈希碰撞时的次序。
/// Raw key hash and ordering for full hash collisions.
pub trait SetKey: Copy + Eq + Default {
    /// 打散前的哈希值。 / Hash before spreading.
    fn hash_code(self) -> i32;
    /// 完整哈希相同时区分键。 / Resolve a full hash tie.
    fn tie(self, other: Self) -> Ordering;
}

impl SetKey for i32 {
    fn hash_code(self) -> i32 {
        self
    }

    fn tie(self, other: Self) -> Ordering {
        self.cmp(&other)
    }
}

impl SetKey for (i32, i32, i32) {
    fn hash_code(self) -> i32 {
        let (x, y, z) = self;
        y.wrapping_add(z.wrapping_mul(31))
            .wrapping_mul(31)
            .wrapping_add(x)
    }

    fn tie(self, other: Self) -> Ordering {
        // 身份哈希随进程变化，完整碰撞沿用固定坐标序。
        // Identity hashes vary by run. Retain a deterministic coordinate tie-break.
        (self.1, self.2, self.0).cmp(&(other.1, other.2, other.0))
    }
}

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
struct Node<K> {
    key: K,
    hash: u32,
    left: Option<usize>,
    right: Option<usize>,
    parent: Option<usize>,
    red: bool,
}

impl<K: SetKey> Node<K> {
    fn new(key: K, hash: u32) -> Self {
        Self {
            key,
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
struct Bin<K> {
    nodes: Vec<Node<K>>,
    order: Vec<usize>,
    root: Option<usize>,
    free: Vec<usize>,
}

fn tree_direction<K: SetKey>(node: &Node<K>, other: &Node<K>) -> i32 {
    (node.hash as i32)
        .cmp(&(other.hash as i32))
        .then_with(|| node.key.tie(other.key)) as i32
}

impl<K: SetKey> Bin<K> {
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
    fn insert_node(&mut self, key: K, hash: u32) {
        let node = Node::new(key, hash);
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

    fn remove_at(&mut self, index: usize) -> K {
        let removed = self.order.remove(index);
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
        n.key
    }
}

enum Bucket<K> {
    Empty,
    Single(K),
    List(Vec<K>),
    Tree(Box<Bin<K>>),
}

impl<K: SetKey> Bucket<K> {
    // 单元素桶最常见，第二个键进入同一个桶时才分配链表。
    // Singletons dominate. Allocate a list only when a second key shares the bin.
    fn append(&mut self, key: K, hash: u32) {
        match self {
            Self::Empty => *self = Self::Single(key),
            Self::Single(first) => {
                let mut list = Vec::with_capacity(4);
                list.extend([*first, key]);
                *self = Self::List(list);
            }
            Self::List(list) => list.push(key),
            Self::Tree(tree) => tree.insert_node(key, hash),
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

    fn iter(&self) -> impl Iterator<Item = K> + '_ {
        (0..self.len()).map(|i| match self {
            Self::Empty => unreachable!(),
            Self::Single(key) => *key,
            Self::List(list) => list[i],
            Self::Tree(tree) => tree.nodes[tree.order[i]].key,
        })
    }

    fn contains(&self, key: K) -> bool {
        match self {
            Self::Empty => false,
            Self::Single(first) => *first == key,
            Self::List(list) => list.contains(&key),
            Self::Tree(tree) => {
                let key = Node::new(key, spread(key.hash_code()));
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

    fn from_half(list: Vec<K>, treeify: bool) -> Self {
        if !treeify {
            return Self::List(list);
        }
        let mut tree = Bin {
            order: (0..list.len()).collect(),
            nodes: list
                .into_iter()
                .map(|p| Node::new(p, spread(p.hash_code())))
                .collect(),
            ..Bin::default()
        };
        tree.treeify();
        Self::Tree(Box::new(tree))
    }
}

/// 按官方 HashSet 的桶和桶内链顺序迭代键。
/// Iterates keys in official HashSet bucket and chain order.
#[derive(Default)]
pub struct JavaSet<K> {
    buckets: Box<[Bucket<K>]>,
    len: usize,
}

impl<K: SetKey> JavaSet<K> {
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

    /// 查询键是否已加入集合。
    /// Checks membership of a key.
    pub fn contains(&self, key: K) -> bool {
        !self.buckets.is_empty()
            && self.buckets[bucket_index(spread(key.hash_code()), self.buckets.len())].contains(key)
    }

    /// 新增键时返回 true。
    /// Returns true for a newly inserted key.
    pub fn insert(&mut self, key: K) -> bool {
        if self.buckets.is_empty() {
            self.buckets = (0..16).map(|_| Bucket::Empty).collect();
        }
        let cap = self.buckets.len();
        let hash = spread(key.hash_code());
        let bucket = &mut self.buckets[bucket_index(hash, cap)];
        if bucket.contains(key) {
            return false;
        }
        bucket.append(key, hash);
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
            let high = |p: K| spread(p.hash_code()) as usize & cap != 0;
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
                for key in bucket.iter() {
                    let hash = spread(key.hash_code());
                    self.buckets[i + (hash as usize & cap)].append(key, hash);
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

    /// 已登记的键数。 / Number of keys.
    pub fn len(&self) -> usize {
        self.len
    }

    /// 按键删除时，树桶可能退回链表，否则把新根移到桶首。迭代器删除跳过这两步。
    /// Key removal can revert a tree to a list or move its root to the front.
    /// Iterator removal skips both steps.
    pub fn remove(&mut self, key: K) -> bool {
        if self.buckets.is_empty() {
            return false;
        }
        let index = bucket_index(spread(key.hash_code()), self.buckets.len());
        let bucket = &mut self.buckets[index];
        let Some(at) = bucket.iter().position(|entry| entry == key) else {
            return false;
        };
        match bucket {
            Bucket::Empty => unreachable!(),
            Bucket::Single(_) => *bucket = Bucket::Empty,
            Bucket::List(list) => {
                list.remove(at);
            }
            Bucket::Tree(tree) => {
                let root = tree.nodes[tree.root.expect("nonempty tree")];
                if root.right.is_none() || root.left.and_then(|i| tree.nodes[i].left).is_none() {
                    tree.order.remove(at);
                    *bucket = Bucket::List(tree.order.iter().map(|&i| tree.nodes[i].key).collect());
                } else {
                    tree.remove_at(at);
                    if let Some(root) = tree.root {
                        tree.move_root_to_front(root);
                    }
                }
            }
        }
        self.len -= 1;
        true
    }

    /// 取出迭代首项，执行 Iterator.remove。
    /// Takes the first element with Iterator.remove semantics.
    pub fn pop_first(&mut self) -> Option<K> {
        let bucket = self.buckets.iter_mut().find(|b| b.len() != 0)?;
        self.len -= 1;
        Some(match bucket {
            Bucket::Empty => unreachable!(),
            Bucket::Single(key) => {
                let first = *key;
                *bucket = Bucket::Empty;
                first
            }
            Bucket::List(list) => list.remove(0),
            Bucket::Tree(tree) => {
                let key = tree.remove_at(0);
                if tree.order.is_empty() {
                    *bucket = Bucket::Empty;
                }
                key
            }
        })
    }

    /// 按桶和链顺序访问键。
    /// Visits keys in bucket and chain order.
    pub fn iter(&self) -> impl Iterator<Item = K> + '_ {
        self.buckets.iter().flat_map(Bucket::iter)
    }

    /// 收集迭代顺序中的键。
    /// Collects the keys in iteration order.
    pub fn to_vec(&self) -> Vec<K> {
        self.iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_chains_preserve_order_on_pop_spill_and_split() {
        let mut set = JavaSet::<(i32, i32, i32)>::new();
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
    fn removing_a_singleton_or_a_short_chain_entry_keeps_the_rest() {
        let mut set = JavaSet::<(i32, i32, i32)>::new();
        let pos = |x| (x, 0, 0);
        for x in [0, 16, 1] {
            assert!(set.insert(pos(x)));
        }
        assert!(set.remove(pos(1)));
        assert!(!set.remove(pos(1)));
        assert!(set.remove(pos(0)));
        assert_eq!(set.to_vec(), [pos(16)]);
        assert!(set.insert(pos(1)));
        assert_eq!(set.to_vec(), [pos(16), pos(1)]);
        assert_eq!(set.len(), 2);
    }
}
