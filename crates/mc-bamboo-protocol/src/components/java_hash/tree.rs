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

    // 删除前按根附近的形状判断是否退回链表，和扩容时按长度判断不同。
    // On removal the shape near the root decides whether the bin reverts to a list.
    pub(super) fn remove(&mut self, index: usize) -> bool {
        let node = index + 1;
        let [left, right] = self.links[self.root].child;
        let keep = right != 0 && left != 0 && self.links[left].child[0] != 0;
        if keep {
            self.unlink(node);
            self.root_first();
        }
        self.order.retain(|&i| i != node);
        let shift = |i: &mut usize| *i -= usize::from(*i > node);
        self.order.iter_mut().for_each(shift);
        if keep {
            self.links.remove(node);
            shift(&mut self.root);
            for links in &mut self.links {
                shift(&mut links.parent);
                links.child.iter_mut().for_each(shift);
            }
        }
        keep
    }

    fn unlink(&mut self, node: usize) {
        let [left, right] = self.links[node].child;
        let mut removed_red = self.links[node].red;
        let child;
        if left == 0 || right == 0 {
            child = left.max(right);
            self.replace(node, child);
        } else {
            let mut successor = right;
            while self.links[successor].child[0] != 0 {
                successor = self.links[successor].child[0];
            }
            child = self.links[successor].child[1];
            removed_red = self.links[successor].red;
            if successor == right {
                self.links[child].parent = successor;
            } else {
                self.replace(successor, child);
                self.links[successor].child[1] = right;
                self.links[right].parent = successor;
            }
            self.replace(node, successor);
            self.links[successor].child[0] = left;
            self.links[left].parent = successor;
            self.links[successor].red = self.links[node].red;
        }
        if !removed_red {
            self.balance_remove(child);
        }
        self.links[0].parent = 0;
    }

    fn balance_remove(&mut self, mut node: usize) {
        while node != self.root && !self.links[node].red {
            let parent = self.links[node].parent;
            let side = self.side(node);
            let mut sibling = self.links[parent].child[1 - side];
            if self.links[sibling].red {
                self.links[sibling].red = false;
                self.links[parent].red = true;
                self.promote(sibling);
                sibling = self.links[parent].child[1 - side];
            }
            let near = self.links[sibling].child[side];
            let far = self.links[sibling].child[1 - side];
            if !self.links[near].red && !self.links[far].red {
                self.links[sibling].red = sibling != 0;
                node = parent;
                continue;
            }
            if !self.links[far].red {
                self.links[near].red = false;
                self.links[sibling].red = true;
                self.promote(near);
                sibling = near;
            }
            self.links[sibling].red = self.links[parent].red;
            self.links[parent].red = false;
            let far = self.links[sibling].child[1 - side];
            self.links[far].red = false;
            self.promote(sibling);
            break;
        }
        self.links[node].red = false;
    }

    pub(super) fn into_list(self, nodes: Vec<Node>) -> Vec<Node> {
        let mut values: Vec<_> = nodes.into_iter().map(Some).collect();
        self.order
            .into_iter()
            .filter_map(|i| values[i - 1].take())
            .collect()
    }
}
