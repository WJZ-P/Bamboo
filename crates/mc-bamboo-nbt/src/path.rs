//! 官方 `NbtPathArgument.NbtPath` 的子集：`a.b[2]`、`"带点"` 这类路径。
//!
//! 路径的节点只有「复合标签的键」和「列表的下标 / 全匹配 / 带筛选的复合标签」。
//! 求值返回所有匹配到的标签；写入时只改最后一个节点。官方在路径不存在时
//! 按 `get` / `remove` / `modify` 分别报不同的错，由调用方决定。
//!
//! A subset of official `NbtPathArgument.NbtPath`: `a.b[2]`, quoted keys,
//! list indices and matchers. Evaluation returns all matching tags; writes
//! only touch the last node.

use crate::Tag;

/// 路径的一个节点。
#[derive(Debug, Clone, PartialEq)]
enum Node {
    /// 复合标签里的一个键。
    Key(String),
    /// 列表里的一个下标（负数从末尾数）。
    Index(i32),
    /// 列表里的全部元素。
    All,
    /// 列表里满足 `{键=值}` 的元素。
    Match(Tag),
}

/// 一条 NBT 路径。
#[derive(Debug, Clone, PartialEq)]
pub struct NbtPath {
    text: String,
    nodes: Vec<Node>,
    /// 每个节点在原文里结束的字节位置（官方 `nodeToOriginalPosition`）。
    ends: Vec<usize>,
}

/// 路径解析失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathError;

impl NbtPath {
    /// 解析一条路径文本。空路径是合法的（指向整条复合标签）。
    pub fn parse(text: &str) -> Result<Self, PathError> {
        let mut nodes = Vec::new();
        let mut ends = Vec::new();
        let chars: Vec<char> = text.chars().collect();
        let byte_at = |at: usize| chars[..at].iter().map(|c| c.len_utf8()).sum::<usize>();
        let mut at = 0;
        while at < chars.len() {
            if chars[at] == '.' {
                at += 1;
                continue;
            }
            if chars[at] == '[' {
                let (node, next) = parse_bracket(&chars, at)?;
                nodes.push(node);
                at = next;
                ends.push(byte_at(at));
                continue;
            }
            let (key, next) = parse_key(&chars, at)?;
            nodes.push(Node::Key(key));
            at = next;
            ends.push(byte_at(at));
        }
        Ok(Self {
            text: text.to_owned(),
            nodes,
            ends,
        })
    }

    /// 官方 `NbtPath.toString()`：路径原文。
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// 路径从根复合标签读取的首个键（空路径没有键）。
    /// The first key the path reads from the root compound (none for an empty path).
    pub fn root_key(&self) -> Option<&str> {
        match self.nodes.first() {
            Some(Node::Key(key)) => Some(key),
            _ => None,
        }
    }

    /// 官方 `NbtPath.get(tag)`：所有匹配到的标签（按出现顺序）。
    pub fn get<'a>(&self, root: &'a Tag) -> Vec<&'a Tag> {
        let mut current = vec![root];
        for node in &self.nodes {
            current = step(node, current);
        }
        current
    }

    /// 官方 `NbtPath.get` 一个都没找到时 `arguments.nbtpath.nothing_found` 的参数
    /// （`createNotFoundException`）：原文截到第一个取空的节点为止。官方按节点对象记位置，
    /// `[]` 全路径共用一个对象，所以它记的是最后一个 `[]` 的位置。找到了时是 `None`。
    ///
    /// The argument of `arguments.nbtpath.nothing_found` when vanilla `NbtPath.get` finds
    /// nothing (`createNotFoundException`): the text up to the first node that comes back
    /// empty. Vanilla keys positions by node object and every `[]` shares one, so it holds
    /// the last `[]`'s position. `None` when something is found.
    pub fn not_found_prefix(&self, root: &Tag) -> Option<&str> {
        let mut current = vec![root];
        for (index, node) in self.nodes.iter().enumerate() {
            current = step(node, current);
            if current.is_empty() {
                let index = if matches!(node, Node::All) {
                    self.nodes
                        .iter()
                        .rposition(|node| matches!(node, Node::All))
                        .unwrap_or(index)
                } else {
                    index
                };
                let end = self.ends.get(index).copied().unwrap_or(self.text.len());
                return Some(self.text.get(..end).unwrap_or(&self.text));
            }
        }
        None
    }

    /// 官方 `NbtPath.getOrCreate(tag)`：为写入建出路径；只支持键和整数下标。
    /// 返回叶子节点的可变引用列表。
    pub fn get_mut<'a>(&self, root: &'a mut Tag) -> Vec<&'a mut Tag> {
        let mut current: Vec<&mut Tag> = vec![root];
        for node in &self.nodes {
            let mut next: Vec<&mut Tag> = Vec::new();
            for tag in current {
                match (node, tag) {
                    (Node::Key(key), Tag::Compound(entries)) => {
                        let index = match entries.iter().position(|(name, _)| name == key) {
                            Some(index) => index,
                            None => {
                                entries.push((key.clone(), Tag::Compound(Vec::new())));
                                entries.len() - 1
                            }
                        };
                        next.push(&mut entries[index].1);
                    }
                    (Node::Index(index), Tag::List(items)) => {
                        let position = resolve_index(items.len(), *index);
                        if let Some(position) = position
                            && let Some(value) = items.get_mut(position)
                        {
                            next.push(value);
                        }
                    }
                    (Node::All, Tag::List(items)) => next.extend(items.iter_mut()),
                    _ => {}
                }
            }
            current = next;
        }
        current
    }

    /// 按下一节点选择缺失的父容器，末端用调用者提供的值。
    ///
    /// Create missing parents according to the next node and seed missing leaves.
    pub fn get_or_create<'a>(&self, root: &'a mut Tag, leaf: &Tag) -> Vec<&'a mut Tag> {
        self.write_targets(root, leaf, false)
    }

    /// 替换全部匹配项。末端筛选器只在列表为空时插入新元素。
    ///
    /// Replace every match. A terminal filter inserts only into an empty list.
    pub fn replace(&self, root: &mut Tag, value: &Tag) {
        if self.nodes.is_empty() || too_deep(value, self.nodes.len()) {
            return;
        }
        for slot in self.write_targets(root, value, true) {
            *slot = value.clone();
        }
    }

    fn write_targets<'a>(
        &self,
        root: &'a mut Tag,
        leaf: &Tag,
        replacing: bool,
    ) -> Vec<&'a mut Tag> {
        if self.nodes.len() >= 512 {
            return Vec::new();
        }
        let mut current = vec![root];
        for (i, node) in self.nodes.iter().enumerate() {
            let following = self.nodes.get(i + 1);
            let create = || match following {
                Some(Node::Key(_)) => Tag::Compound(Vec::new()),
                Some(_) => Tag::List(Vec::new()),
                None => leaf.clone(),
            };
            let mut next = Vec::new();
            for parent in current {
                match (node, parent) {
                    (Node::Key(key), Tag::Compound(entries)) => {
                        let index = entries
                            .iter()
                            .position(|(name, _)| name == key)
                            .unwrap_or_else(|| {
                                entries.push((key.clone(), create()));
                                entries.len() - 1
                            });
                        next.push(&mut entries[index].1);
                    }
                    (Node::Index(index), Tag::List(items)) => {
                        if let Some(index) = resolve_index(items.len(), *index) {
                            next.push(&mut items[index]);
                        }
                    }
                    (Node::All, Tag::List(items)) => {
                        if items.is_empty() {
                            items.push(create());
                        }
                        next.extend(items.iter_mut());
                    }
                    (Node::Match(pattern), Tag::List(items)) => {
                        if replacing && following.is_none() && items.is_empty() {
                            items.push(create());
                        } else if !(replacing && following.is_none())
                            && !items.iter().any(|item| matches_pattern(item, pattern))
                        {
                            items.push(pattern.clone());
                        }
                        next.extend(
                            items
                                .iter_mut()
                                .filter(|item| matches_pattern(item, pattern)),
                        );
                    }
                    _ => {}
                }
            }
            current = next;
        }
        current
    }

    /// 官方 `NbtPath.remove(tag)`：删掉路径末端，返回删掉的条数。
    pub fn remove(&self, root: &mut Tag) -> usize {
        if self.nodes.is_empty() {
            return 0;
        }
        let parents = NbtPath {
            text: self.text.clone(),
            nodes: self.nodes[..self.nodes.len() - 1].to_vec(),
            ends: self.ends[..self.nodes.len() - 1].to_vec(),
        };
        let last = &self.nodes[self.nodes.len() - 1];
        let mut removed = 0;
        for parent in parents.get_mut(root) {
            match (last, parent) {
                (Node::Key(key), Tag::Compound(entries)) => {
                    let before = entries.len();
                    entries.retain(|(name, _)| name != key);
                    removed += before - entries.len();
                }
                (Node::Index(index), Tag::List(items)) => {
                    if let Some(position) = resolve_index(items.len(), *index) {
                        items.remove(position);
                        removed += 1;
                    }
                }
                (Node::All, Tag::List(items)) => {
                    removed += items.len();
                    items.clear();
                }
                _ => {}
            }
        }
        removed
    }
}

fn too_deep(tag: &Tag, depth: usize) -> bool {
    depth >= 512
        || match tag {
            Tag::Compound(entries) => entries.iter().any(|(_, tag)| too_deep(tag, depth + 1)),
            Tag::List(items) => items.iter().any(|tag| too_deep(tag, depth + 1)),
            _ => false,
        }
}

fn at_index(items: &[Tag], index: i32) -> Option<&Tag> {
    resolve_index(items.len(), index).and_then(|position| items.get(position))
}

fn resolve_index(len: usize, index: i32) -> Option<usize> {
    let at = if index < 0 {
        len as i64 + i64::from(index)
    } else {
        i64::from(index)
    };
    (at >= 0 && at < len as i64).then_some(at as usize)
}

fn matches_pattern(tag: &Tag, pattern: &Tag) -> bool {
    let Tag::Compound(entries) = pattern else {
        return false;
    };
    let Tag::Compound(values) = tag else {
        return false;
    };
    entries
        .iter()
        .all(|(key, want)| values.iter().any(|(name, got)| name == key && got == want))
}

/// 路径的一步：从这一层的标签里取出下一层（官方 `Node.get`）。
///
/// One path step: the next layer of tags from this one (vanilla `Node.get`).
fn step<'a>(node: &Node, current: Vec<&'a Tag>) -> Vec<&'a Tag> {
    let mut next = Vec::new();
    for tag in current {
        match (node, tag) {
            (Node::Key(key), Tag::Compound(entries)) => {
                if let Some((_, value)) = entries.iter().find(|(name, _)| name == key) {
                    next.push(value);
                }
            }
            (Node::Index(index), Tag::List(items)) => {
                if let Some(value) = at_index(items, *index) {
                    next.push(value);
                }
            }
            (Node::All, Tag::List(items)) => next.extend(items.iter()),
            (Node::Match(pattern), Tag::List(items)) => {
                for item in items {
                    if matches_pattern(item, pattern) {
                        next.push(item);
                    }
                }
            }
            _ => {}
        }
    }
    next
}

fn parse_key(chars: &[char], start: usize) -> Result<(String, usize), PathError> {
    let quoted = matches!(chars.get(start), Some('"' | '\''));
    let quote = if quoted { Some(chars[start]) } else { None };
    let mut at = start + usize::from(quoted);
    let mut out = String::new();
    while at < chars.len() {
        let c = chars[at];
        if let Some(end) = quote {
            if c == end {
                return Ok((out, at + 1));
            }
            if c == '\\' && at + 1 < chars.len() {
                out.push(chars[at + 1]);
                at += 2;
                continue;
            }
            out.push(c);
            at += 1;
        } else if c == '.' || c == '[' {
            break;
        } else {
            out.push(c);
            at += 1;
        }
    }
    if quoted || out.is_empty() {
        return Err(PathError);
    }
    Ok((out, at))
}

fn parse_bracket(chars: &[char], start: usize) -> Result<(Node, usize), PathError> {
    let mut at = start + 1;
    while at < chars.len() && chars[at].is_ascii_whitespace() {
        at += 1;
    }
    if at >= chars.len() {
        return Err(PathError);
    }
    if chars[at] == '{' {
        // 复合标签筛选器：交给 SNBT 解析器读一个值，再原样转成 Tag。
        let text: String = chars[at..].iter().collect();
        let (tag, used) = crate::parse_snbt_prefix(&text).map_err(|_| PathError)?;
        let consumed: usize = text[..used].chars().count();
        at += consumed;
        while at < chars.len() && chars[at].is_ascii_whitespace() {
            at += 1;
        }
        if chars.get(at) != Some(&']') {
            return Err(PathError);
        }
        return Ok((Node::Match(tag), at + 1));
    }
    if chars[at] == ']' {
        return Ok((Node::All, at + 1));
    }
    let mut number = String::new();
    while at < chars.len() && (chars[at].is_ascii_digit() || chars[at] == '-') {
        number.push(chars[at]);
        at += 1;
    }
    while at < chars.len() && chars[at].is_ascii_whitespace() {
        at += 1;
    }
    if chars.get(at) != Some(&']') {
        return Err(PathError);
    }
    let index = number.parse::<i32>().map_err(|_| PathError)?;
    Ok((Node::Index(index), at + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compound(entries: Vec<(&str, Tag)>) -> Tag {
        Tag::Compound(
            entries
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        )
    }

    #[test]
    fn keys_indices_and_removal() {
        let mut root = compound(vec![("Items", Tag::List(vec![Tag::Int(7), Tag::Int(9)]))]);
        let path = NbtPath::parse("Items[1]").unwrap();
        assert_eq!(path.get(&root), vec![&Tag::Int(9)]);
        assert_eq!(path.remove(&mut root), 1);
        assert_eq!(path.get(&root), Vec::<&Tag>::new());
        assert_eq!(NbtPath::parse("").unwrap().get(&root), vec![&root]);
    }

    /// `createNotFoundException` 截到第一个取空的节点；`[]` 用最后一个 `[]` 的位置。
    ///
    /// `createNotFoundException` cuts at the first empty node; `[]` uses the last `[]`.
    #[test]
    fn not_found_names_the_prefix_up_to_the_empty_node() {
        let root = compound(vec![
            ("Items", Tag::List(Vec::new())),
            (
                "a",
                Tag::List(vec![compound(vec![("b", Tag::List(Vec::new()))])]),
            ),
        ]);
        let prefix = |text: &str| {
            NbtPath::parse(text)
                .unwrap()
                .not_found_prefix(&root)
                .map(str::to_owned)
        };
        assert_eq!(prefix("Items[0].Slot").as_deref(), Some("Items[0]"));
        assert_eq!(prefix("Missing.x").as_deref(), Some("Missing"));
        assert_eq!(prefix("a[].b[].c").as_deref(), Some("a[].b[]"));
        assert_eq!(prefix("a[].b").as_deref(), None);
        assert_eq!(prefix("\"é\".x").as_deref(), Some("\"é\""));
    }

    #[test]
    fn missing_intermediate_keys_are_created_for_writes() {
        let mut root = compound(vec![]);
        let path = NbtPath::parse("a.b").unwrap();
        for leaf in path.get_mut(&mut root) {
            *leaf = Tag::Int(3);
        }
        assert_eq!(path.get(&root), vec![&Tag::Int(3)]);
    }
}
