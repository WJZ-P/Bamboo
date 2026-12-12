//! 冲突桶的树决定插入点，迭代仍然走链。下标 0 代表黑色空叶，其他下标从 1 开始。
//! A tree picks insertion points but iteration follows the linked order. Index zero
//! denotes a black leaf. Real nodes are numbered from one.

use super::Node;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Links {
    parent: usize,
    child: [usize; 2],
    red: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Tree {
    links: Vec<Links>,
    root: usize,
    order: Vec<usize>,
}

impl Tree {
    pub(super) fn build(bucket: &[Node]) -> Self {
        let mut tree = Self {
            links: vec![Links::default()],
            root: 0,
            order: (1..=bucket.len()).collect(),
        };
        for end in 1..=bucket.len() {
            tree.attach(&bucket[..end]);
        }
        tree.root_first();
        tree
    }

    pub(super) fn index(&self, position: usize) -> usize {
        self.order[position] - 1
    }

    pub(super) fn insert(&mut self, bucket: &[Node]) {
        let parent = self.attach(bucket);
        let after = self
            .order
            .iter()
            .position(|&i| i == parent)
            .map_or(0, |p| p + 1);
        self.order.insert(after, bucket.len());
        self.root_first();
    }

    fn root_first(&mut self) {
        if let Some(at) = self.order.iter().position(|&i| i == self.root) {
            self.order[..=at].rotate_right(1);
        }
    }

    fn attach(&mut self, bucket: &[Node]) -> usize {
        let node = bucket.len();
        let key = &bucket[node - 1];
        let mut parent = 0;
        let mut next = self.root;
        let mut side = 0;
        while next != 0 {
            parent = next;
            let other = &bucket[parent - 1];
            let cmp = (key.hash as i32)
                .cmp(&(other.hash as i32))
                .then_with(|| key.key.encode_utf16().cmp(other.key.encode_utf16()));
            side = usize::from(cmp.is_gt());
            next = self.links[parent].child[side];
        }
        self.links.push(Links {
            parent,
            red: true,
            child: [0; 2],
        });
        if parent == 0 {
            self.root = node;
        } else {
            self.links[parent].child[side] = node;
        }
        self.balance_insert(node);
        parent
    }

    fn side(&self, node: usize) -> usize {
        usize::from(self.links[self.links[node].parent].child[1] == node)
    }

    fn replace(&mut self, old: usize, new: usize) {
        let parent = self.links[old].parent;
        if parent == 0 {
            self.root = new;
        } else {
            let side = self.side(old);
            self.links[parent].child[side] = new;
        }
        self.links[new].parent = parent;
    }

    fn promote(&mut self, node: usize) {
        let side = self.side(node);
        let parent = self.links[node].parent;
        let inner = self.links[node].child[1 - side];
        self.replace(parent, node);
        self.links[parent].child[side] = inner;
        if inner != 0 {
            self.links[inner].parent = parent;
        }
        self.links[node].child[1 - side] = parent;
        self.links[parent].parent = node;
    }

    fn balance_insert(&mut self, mut node: usize) {
        while self.links[self.links[node].parent].red {
            let parent = self.links[node].parent;
            let grand = self.links[parent].parent;
            let side = self.side(parent);
            let uncle = self.links[grand].child[1 - side];
            if self.links[uncle].red {
                self.links[parent].red = false;
                self.links[uncle].red = false;
                self.links[grand].red = true;
                node = grand;
            } else {
                let pivot = if self.side(node) != side {
                    self.promote(node);
                    node
                } else {
                    parent
                };
                self.links[pivot].red = false;
                self.links[grand].red = true;
                self.promote(pivot);
                break;
            }
        }
        self.links[self.root].red = false;
    }
}
