//! 命令树的节点。建树只负责结构，解析和执行在 [`crate::dispatcher`]。

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use crate::{Value, argument::ArgumentType};

/// 一个节点的类型。根节点不属于任何命令。
#[derive(Debug, Clone, PartialEq)]
pub enum NodeKind {
    Root,
    Literal(String),
    Argument { name: String, kind: ArgumentType },
}

/// 命令树里的一个节点。下标就是它的 ID。
#[derive(Debug, Clone)]
pub struct Node {
    pub kind: NodeKind,
    /// 使用这个节点需要的权限等级。
    pub requires: u8,
    /// 节点本身是不是可以直接执行，对应 Brigadier 的 `Command` 不为空。
    pub executable: bool,
    /// 重定向目标的节点 ID。有重定向时解析会跳到目标节点。
    pub redirect: Option<usize>,
    /// 自定义补全的标识符。非空时命令树带上官方的自定义补全标志。
    ///
    /// Custom suggestion id. Non-empty values set the official custom-suggestions flag.
    pub suggestion: Option<&'static str>,
    /// 服务端补全。参数是已经解析的参数，以及光标前这段的小写文本。
    ///
    /// Server-side suggestions. The arguments are the values parsed so far and the
    /// lowercased text before the cursor.
    pub suggest: Option<SuggestFn>,
    pub children: Vec<usize>,
}

/// 服务端补全函数。参数是已经解析的参数，以及光标前这段的小写文本。
///
/// A server-side suggestion function. The arguments are the values parsed so far and the
/// lowercased text before the cursor.
pub type BuiltinSuggest = fn(&[(String, Value)], &str, &mut Vec<String>);

/// 服务端补全入口。 / Server-side suggestion provider.
#[derive(Debug, Clone, Copy)]
pub enum SuggestFn {
    /// 原生命令的同步补全。 / Synchronous built-in provider.
    Builtin(BuiltinSuggest),
    /// 交给宿主的插件树和节点下标。 / Plugin tree and node indices for the host.
    Plugin(usize, usize),
}

/// 一棵命令树。0 号永远是根节点。
#[derive(Debug, Clone)]
pub struct CommandGraph {
    nodes: Arc<Vec<Node>>,
    root_literals: Arc<HashMap<String, usize>>,
    permissions: Option<Arc<BTreeMap<usize, bool>>>,
    /// 选择器能不能用，没有决定时看等级。 / Whether selectors are allowed; the level decides without one.
    selectors: Option<bool>,
    /// 短名让给别人、自己改叫 `minecraft:<名字>` 的顶层命令。
    /// Roots that gave their short name away and are now called `minecraft:<name>`.
    renamed: Arc<BTreeMap<String, usize>>,
}

impl Default for CommandGraph {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandGraph {
    pub fn new() -> Self {
        Self {
            root_literals: Arc::default(),
            permissions: None,
            selectors: None,
            renamed: Arc::default(),
            nodes: Arc::new(vec![Node {
                kind: NodeKind::Root,
                requires: 0,
                executable: false,
                redirect: None,
                suggestion: None,
                suggest: None,
                children: Vec::new(),
            }]),
        }
    }

    pub const fn root(&self) -> usize {
        0
    }

    /// 查顶层字面量。 / Look up a top-level literal.
    pub fn root_literal(&self, name: &str) -> Option<usize> {
        self.root_literals.get(name).copied()
    }

    /// 把顶层命令改叫 `minecraft:<name>`，节点编号不变，短名空出来。
    /// Call a root `minecraft:<name>` from now on, keeping its node and freeing the short name.
    pub fn rename_root(&mut self, name: &str) -> bool {
        let Some(node) = self.root_literal(name) else {
            return false;
        };
        let long = format!("minecraft:{name}");
        Arc::make_mut(&mut self.nodes)[node].kind = NodeKind::Literal(long.clone());
        let roots = Arc::make_mut(&mut self.root_literals);
        roots.remove(name);
        roots.insert(long, node);
        Arc::make_mut(&mut self.renamed).insert(name.to_owned(), node);
        true
    }

    /// 原版的这条顶层命令，改过名的也找得到。 / This vanilla root, found even when renamed.
    pub fn vanilla_root(&self, name: &str) -> Option<usize> {
        self.renamed
            .get(name)
            .copied()
            .or_else(|| self.root_literal(name))
    }

    /// 改过名的原版命令写成它本来的样子，别的原样。按文字认命令的地方看这个。
    /// Write a renamed vanilla command under its own name and leave the rest alone, for code that
    /// recognizes commands by their text.
    pub fn canonical<'a>(&self, input: &'a str) -> &'a str {
        if self.renamed.is_empty() {
            return input;
        }
        match input.strip_prefix("minecraft:") {
            Some(rest)
                if self
                    .renamed
                    .contains_key(rest.split(' ').next().unwrap_or("")) =>
            {
                rest
            }
            _ => input,
        }
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn node(&self, id: usize) -> &Node {
        &self.nodes[id]
    }

    /// 取或新建一个子节点。同名节点会合并，权限取较高的那个。
    pub fn literal(&mut self, parent: usize, name: &str, requires: u8) -> usize {
        if let Some(&existing) = self.nodes[parent].children.iter().find(
            |&&child| matches!(&self.nodes[child].kind, NodeKind::Literal(text) if text == name),
        ) {
            Arc::make_mut(&mut self.nodes)[existing].requires =
                self.nodes[existing].requires.max(requires);
            return existing;
        }
        self.add(parent, NodeKind::Literal(name.to_owned()), requires)
    }

    pub fn argument(
        &mut self,
        parent: usize,
        name: &str,
        kind: ArgumentType,
        requires: u8,
    ) -> usize {
        if let Some(&existing) = self.nodes[parent].children.iter().find(|&&child| {
            matches!(
                &self.nodes[child].kind,
                NodeKind::Argument { name: child_name, kind: child_kind }
                    if child_name == name && child_kind == &kind
            )
        }) {
            Arc::make_mut(&mut self.nodes)[existing].requires =
                self.nodes[existing].requires.max(requires);
            return existing;
        }
        self.add(
            parent,
            NodeKind::Argument {
                name: name.to_owned(),
                kind,
            },
            requires,
        )
    }

    fn add(&mut self, parent: usize, kind: NodeKind, requires: u8) -> usize {
        let id = self.nodes.len();
        if parent == self.root()
            && let NodeKind::Literal(name) = &kind
        {
            Arc::make_mut(&mut self.root_literals).insert(name.clone(), id);
        }
        let nodes = Arc::make_mut(&mut self.nodes);
        nodes.push(Node {
            kind,
            requires,
            executable: false,
            redirect: None,
            suggestion: None,
            suggest: None,
            children: Vec::new(),
        });
        nodes[parent].children.push(id);
        id
    }

    /// 把节点标记成可执行。
    pub fn executable(&mut self, node: usize) -> usize {
        Arc::make_mut(&mut self.nodes)[node].executable = true;
        node
    }

    /// 让一个节点重定向到另一个节点。官方用它做命令别名。
    pub fn redirect(&mut self, node: usize, target: usize) {
        Arc::make_mut(&mut self.nodes)[node].redirect = Some(target);
    }

    /// 给参数节点挂上官方的自定义补全。`id` 发给客户端，`suggest` 在服务端产生建议。
    ///
    /// Attaches an official custom suggestion provider. `id` is sent to the client and
    /// `suggest` produces the suggestions on the server.
    pub fn suggest_with(&mut self, node: usize, id: &'static str, suggest: BuiltinSuggest) {
        Arc::make_mut(&mut self.nodes)[node].suggestion = Some(id);
        Arc::make_mut(&mut self.nodes)[node].suggest = Some(SuggestFn::Builtin(suggest));
    }

    /// 自定义补全由服务器向插件请求。 / Ask the server for plugin-provided suggestions.
    pub fn suggest_with_plugin(&mut self, node: usize, tree: usize, entry: usize) {
        Arc::make_mut(&mut self.nodes)[node].suggestion = Some("minecraft:ask_server");
        Arc::make_mut(&mut self.nodes)[node].suggest = Some(SuggestFn::Plugin(tree, entry));
    }

    /// 官方 `CommandNode.canUse`。
    pub fn can_use(&self, node: usize, permission_level: u8) -> bool {
        self.permissions
            .as_ref()
            .and_then(|permissions| permissions.get(&node))
            .copied()
            .unwrap_or_else(|| permission_level >= self.nodes[node].requires)
    }

    /// 带本次权限决定的树，共用节点和原有下标。 / Apply per-node decisions while sharing nodes and their indices.
    pub fn with_permissions(&self, permissions: BTreeMap<usize, bool>) -> Self {
        Self {
            permissions: Some(Arc::new(permissions)),
            ..self.clone()
        }
    }

    /// 同上，另外定下选择器能不能用。 / As above, also settling whether selectors may be used.
    pub fn with_rights(&self, permissions: BTreeMap<usize, bool>, selectors: Option<bool>) -> Self {
        Self {
            selectors,
            ..self.with_permissions(permissions)
        }
    }

    /// 官方 `EntitySelectorParser.allowSelectors`。
    pub fn allows_selectors(&self, permission_level: u8) -> bool {
        self.selectors
            .unwrap_or(permission_level >= crate::permission::GAMEMASTERS)
    }

    /// 客户端命令树中的权限限制位。 / Whether a client command node is restricted.
    pub fn restricted(&self, node: usize) -> bool {
        self.nodes[node].requires != 0
            || self
                .permissions
                .as_ref()
                .is_some_and(|permissions| permissions.contains_key(&node))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_merge_and_keep_the_higher_permission() {
        let mut graph = CommandGraph::new();
        let first = graph.literal(graph.root(), "gamemode", 2);
        let second = graph.literal(graph.root(), "gamemode", 3);
        assert_eq!(first, second);
        assert_eq!(graph.node(first).requires, 3);
        assert_eq!(graph.node(graph.root()).children, [first]);
    }

    #[test]
    fn arguments_merge_only_when_name_and_type_match() {
        let mut graph = CommandGraph::new();
        let command = graph.literal(graph.root(), "time", 0);
        let first = graph.argument(
            command,
            "value",
            ArgumentType::Integer { min: 0, max: 10 },
            0,
        );
        let same = graph.argument(
            command,
            "value",
            ArgumentType::Integer { min: 0, max: 10 },
            0,
        );
        let other = graph.argument(command, "value", ArgumentType::Time { minimum: 0 }, 0);
        assert_eq!(first, same);
        assert_ne!(first, other);
    }

    #[test]
    fn a_renamed_root_keeps_its_node_and_frees_the_short_name() {
        let mut graph = CommandGraph::new();
        let vanilla = graph.literal(graph.root(), "give", 2);
        graph.executable(vanilla);
        assert_eq!(graph.canonical("minecraft:give a"), "minecraft:give a");
        assert!(graph.rename_root("give"));
        assert!(!graph.rename_root("give"));
        let plugin = graph.literal(graph.root(), "give", 0);
        graph.executable(plugin);
        assert_eq!(graph.vanilla_root("give"), Some(vanilla));
        assert_eq!(graph.parse("give", 0).unwrap().action, plugin);
        let parsed = graph.parse("minecraft:give", 2).unwrap();
        assert_eq!((parsed.action, parsed.input.as_str()), (vanilla, "give"));
        assert!(graph.parse("minecraft:give", 0).is_err());
        assert_eq!(graph.canonical("minecraft:given a"), "minecraft:given a");
        assert_eq!(graph.canonical("give a"), "give a");
    }

    #[test]
    fn permission_levels_gate_nodes() {
        let mut graph = CommandGraph::new();
        let node = graph.literal(graph.root(), "op", 2);
        assert!(!graph.can_use(node, 0));
        assert!(!graph.can_use(node, 1));
        assert!(graph.can_use(node, 2));
        assert!(graph.can_use(node, 4));
    }
}
