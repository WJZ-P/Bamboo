//! 标签循环里先加入的边胜出。资源按文件名排序，再依次经过两张哈希表。
//! The first edge wins a tag cycle. Resource paths pass through two hash tables.

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Key<'a> {
    hash: i32,
    path: &'a str,
    namespace: &'a str,
    id: &'a String,
}

impl<'a> Key<'a> {
    fn new(id: &'a String) -> Self {
        let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
        let hash = string_hash(namespace)
            .wrapping_mul(31)
            .wrapping_add(string_hash(path)) as u32;
        Self {
            hash: (hash ^ (hash >> 16)) as i32,
            path,
            namespace,
            id,
        }
    }
}

fn string_hash(text: &str) -> i32 {
    text.encode_utf16().fold(0_i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    })
}

pub(super) fn java_hash_map_order<'a>(keys: impl Iterator<Item = &'a String>) -> Vec<&'a String> {
    let mut files: Vec<_> = keys.map(Key::new).collect();
    files.sort_unstable_by(|a, b| {
        a.path
            .bytes()
            .chain(*b".json")
            .cmp(b.path.bytes().chain(*b".json"))
            .then_with(|| a.namespace.cmp(b.namespace))
    });
    let builders = traverse(files, true);
    traverse(builders, false)
        .into_iter()
        .map(|key| key.id)
        .collect()
}

// TagLoader 用 computeIfAbsent 头插，DependencySorter 用 put 尾插。
// TagLoader prepends via computeIfAbsent. DependencySorter appends via put.
fn traverse(keys: Vec<Key<'_>>, prepend: bool) -> Vec<Key<'_>> {
    let mut bins = Vec::new();
    bins.resize_with(16, Bin::default);
    for (size, key) in keys.into_iter().enumerate() {
        if prepend && size > bins.len() / 4 * 3 {
            grow(&mut bins);
        }
        let index = key.hash as usize & (bins.len() - 1);
        let bin = &mut bins[index];
        if let Some(tree) = bin.tree.as_mut() {
            tree.insert(key, true);
        } else {
            if prepend {
                bin.list.insert(0, key);
            } else {
                bin.list.push(key);
            }
            if bin.list.len() >= (if prepend { 8 } else { 9 }) {
                if bins.len() < 64 {
                    grow(&mut bins);
                } else {
                    bins[index].treeify();
                }
            }
        }
        if !prepend && size + 1 > bins.len() / 4 * 3 {
            grow(&mut bins);
        }
    }
    bins.into_iter().flat_map(Bin::into_list).collect()
}

#[derive(Default)]
struct Bin<'a> {
    list: Vec<Key<'a>>,
    tree: Option<Box<Tree<'a>>>,
}

impl<'a> Bin<'a> {
    fn treeify(&mut self) {
        let mut tree = Tree::default();
        for key in std::mem::take(&mut self.list) {
            tree.insert(key, false);
        }
        tree.root_first();
        self.tree = Some(Box::new(tree));
    }

    fn into_list(self) -> Vec<Key<'a>> {
        let Some(tree) = self.tree else {
            return self.list;
        };
        let mut current = Some(tree.first);
        let mut keys = Vec::with_capacity(tree.nodes.len());
        while let Some(i) = current {
            let node = &tree.nodes[i];
            keys.push(node.key);
            current = node.next;
        }
        keys
    }
}

fn grow(bins: &mut Vec<Bin<'_>>) {
    let capacity = bins.len();
    bins.resize_with(capacity * 2, Bin::default);
    for i in 0..capacity {
        let old = std::mem::take(&mut bins[i]);
        let tree = old.tree.is_some();
        if let Some(tree) = &old.tree {
            // 没拆开的树保留原来的形状。
            // Unsplit trees retain their shape.
            let half = tree.nodes[0].key.hash as usize & capacity;
            if tree
                .nodes
                .iter()
                .all(|node| node.key.hash as usize & capacity == half)
            {
                bins[i + half] = old;
                continue;
            }
        }
        for key in old.into_list() {
            bins[i + (key.hash as usize & capacity)].list.push(key);
        }
        if tree {
            for j in [i, i + capacity] {
                if bins[j].list.len() > 6 {
                    bins[j].treeify();
                }
            }
        }
    }
}

// 树决定插入点和桶头，遍历仍走双向链表。
// The tree decides insertion points and the head. Iteration follows the linked list.
#[derive(Default)]
struct Tree<'a> {
    nodes: Vec<Node<'a>>,
    root: usize,
    first: usize,
}

struct Node<'a> {
    key: Key<'a>,
    red: bool,
    parent: Option<usize>,
    children: [Option<usize>; 2],
    prev: Option<usize>,
    next: Option<usize>,
}

impl<'a> Tree<'a> {
    fn insert(&mut self, key: Key<'a>, live: bool) {
        let i = self.nodes.len();
        self.nodes.push(Node {
            key,
            red: i != 0,
            parent: None,
            children: [None; 2],
            prev: None,
            next: None,
        });
        if i == 0 {
            return;
        }
        let mut p = self.root;
        loop {
            let side = usize::from(key > self.nodes[p].key);
            if let Some(child) = self.nodes[p].children[side] {
                p = child;
            } else {
                self.nodes[p].children[side] = Some(i);
                self.nodes[i].parent = Some(p);
                break;
            }
        }
        let prev = if live { p } else { i - 1 };
        let next = self.nodes[prev].next;
        self.link(Some(prev), Some(i));
        self.link(Some(i), next);
        self.balance(i);
        if live {
            self.root_first();
        }
    }

    fn link(&mut self, prev: Option<usize>, next: Option<usize>) {
        if let Some(p) = prev {
            self.nodes[p].next = next;
        } else if let Some(i) = next {
            self.first = i;
        }
        if let Some(i) = next {
            self.nodes[i].prev = prev;
        }
    }

    fn root_first(&mut self) {
        let root = self.root;
        if self.first != root {
            self.link(self.nodes[root].prev, self.nodes[root].next);
            self.link(Some(root), Some(self.first));
            self.link(None, Some(root));
        }
    }

    fn side(&self, parent: usize, child: usize) -> usize {
        usize::from(self.nodes[parent].children[1] == Some(child))
    }

    fn rotate(&mut self, old: usize, side: usize) {
        let Some(new) = self.nodes[old].children[side] else {
            return;
        };
        let middle = self.nodes[new].children[1 - side];
        self.nodes[old].children[side] = middle;
        if let Some(m) = middle {
            self.nodes[m].parent = Some(old);
        }
        let parent = self.nodes[old].parent;
        if let Some(p) = parent {
            let dir = self.side(p, old);
            self.nodes[p].children[dir] = Some(new);
        } else {
            self.root = new;
        }
        self.nodes[new].parent = parent;
        self.nodes[new].children[1 - side] = Some(old);
        self.nodes[old].parent = Some(new);
    }

    fn balance(&mut self, mut i: usize) {
        while let Some(p) = self.nodes[i].parent {
            if !self.nodes[p].red {
                break;
            }
            let Some(g) = self.nodes[p].parent else { break };
            let dir = self.side(g, p);
            if let Some(uncle) = self.nodes[g].children[1 - dir].filter(|&u| self.nodes[u].red) {
                self.nodes[p].red = false;
                self.nodes[uncle].red = false;
                self.nodes[g].red = true;
                i = g;
                continue;
            }
            if self.side(p, i) != dir {
                self.rotate(p, 1 - dir);
                self.nodes[i].red = false;
            } else {
                self.nodes[p].red = false;
            }
            self.nodes[g].red = true;
            self.rotate(g, dir);
            break;
        }
        self.nodes[self.root].red = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colliding_optional_cycles_keep_the_same_edges_as_the_loader() {
        let ids: Vec<_> = (0..12)
            .map(|n| {
                let suffix: String = (0..4)
                    .map(|i| if n & (1 << i) == 0 { "an" } else { "c0" })
                    .collect();
                format!("test:{suffix}")
            })
            .collect();
        // 互相可选引用的十二个标签，按官方展开的条目数从多到少排列。
        // Twelve mutually optional tags in decreasing order of resolved size.
        let order: Vec<_> = java_hash_map_order(ids.iter())
            .into_iter()
            .map(|id| &id[5..])
            .collect();
        assert_eq!(
            order,
            [
                "c0ananc0", "c0ananan", "c0c0anan", "c0c0anc0", "c0c0c0an", "c0anc0an", "anc0c0an",
                "anc0anc0", "anc0anan", "ananc0an", "anananc0", "anananan",
            ]
        );
    }
}
