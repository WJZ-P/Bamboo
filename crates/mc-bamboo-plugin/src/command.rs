use std::collections::HashSet;

use super::{
    CURRENT, abi,
    runtime::fault::{early, traced},
};
use abi::Status;

/// 冻结后的插件命令树。 / A frozen plugin command tree.
pub struct CommandTree {
    /// 所属插件的装载序。 / Owning plugin's load index.
    pub plugin: usize,
    /// 回调是否借到全部世界。 / Whether execution borrows the world.
    pub world: bool,
    /// 节点按父节点优先排列。 / Nodes in parent-first order.
    pub nodes: Vec<CommandNode>,
}

/// 一个冻结的插件命令节点。 / One frozen plugin command node.
pub struct CommandNode {
    /// 父节点下标。 / Parent index.
    pub parent: Option<usize>,
    /// 字面量或参数名。 / Literal or argument name.
    pub name: String,
    /// ABI 参数编号。 / ABI argument identifier.
    pub kind: u8,
    /// 最低权限等级。 / Minimum permission level.
    pub level: u8,
    /// 权限节点，与 OP 等级二选一。 / Named permission in place of an OP level.
    pub permission: Option<String>,
    /// 选择器标志。 / Selector flags.
    pub flags: u8,
    /// 下限。 / Lower bound.
    pub min: i64,
    /// 上限。 / Upper bound.
    pub max: i64,
    /// 可执行节点的入口。 / Entry for an executable node.
    pub execute: Option<abi::ParsedCommandFn>,
    /// 自定义补全入口。 / Custom suggestion entry.
    pub suggest: Option<abi::SuggestionFn>,
    /// 执行的插件自有值。 / Execution cookie.
    pub user: u64,
    /// 补全的插件自有值。 / Suggestion cookie.
    pub suggest_user: u64,
}

/// 跨线程拥有的参数值。 / Argument value owned across threads.
#[derive(Clone)]
pub enum ArgumentValue {
    /// 布尔和整型。 / Boolean and integer.
    Integer(i64),
    /// 浮点。 / Floating point.
    Number(f64),
    /// 字符串。 / String.
    Text(String),
    /// 按发起者解析的位置。 / Source-resolved coordinates.
    Position(abi::Location),
    /// 选择器解析结果。 / Selector results.
    Targets(Vec<abi::CommandTarget>),
}

/// 跨线程拥有的带名参数。 / Named argument owned across threads.
#[derive(Clone)]
pub struct Argument {
    /// 参数名。 / Parameter name.
    pub name: String,
    /// ABI 参数编号。 / ABI argument ID.
    pub kind: u8,
    /// 已解析值。 / Parsed value.
    pub value: ArgumentValue,
}

/// 完整的补全输入快照。 / Owned suggestion input snapshot.
pub struct SuggestionInput {
    /// 玩家名字。 / Player name.
    pub player: String,
    /// 玩家 UUID。 / Player UUID.
    pub uuid: abi::Uuid,
    /// 玩家权限。 / Player permission level.
    pub level: u8,
    /// 完整输入。 / Whole input.
    pub input: String,
    /// 光标 UTF-16 下标。 / Cursor in UTF-16 units.
    pub cursor: u32,
    /// 即将替换的文本。 / Text being replaced.
    pub remaining: String,
    /// 此处已解析的参数。 / Parsed arguments at this position.
    pub arguments: Vec<Argument>,
}

impl Argument {
    fn view(&self) -> abi::CommandArgument {
        let mut view = abi::CommandArgument {
            name: abi::Str::borrowed(&self.name),
            kind: self.kind,
            ..Default::default()
        };
        match &self.value {
            ArgumentValue::Integer(value) => view.integer = *value,
            ArgumentValue::Number(value) => view.number = *value,
            ArgumentValue::Text(value) => view.text = abi::Str::borrowed(value),
            ArgumentValue::Position(value) => view.location = *value,
            ArgumentValue::Targets(values) => {
                view.targets = values.as_ptr();
                view.target_count = values.len();
            }
        }
        view
    }
}

pub(super) fn with_arguments<R>(
    args: &[Argument],
    work: impl FnOnce(abi::CommandArguments) -> R,
) -> R {
    let views: Vec<_> = args.iter().map(Argument::view).collect();
    work(abi::CommandArguments {
        ptr: views.as_ptr(),
        len: views.len(),
    })
}

impl SuggestionInput {
    pub(super) fn call(
        &self,
        callback: abi::SuggestionFn,
        user: u64,
        values: &mut Vec<String>,
    ) -> Status {
        with_arguments(&self.arguments, |arguments| {
            let request = abi::SuggestionRequest {
                player: abi::Str::borrowed(&self.player),
                uuid: self.uuid,
                level: self.level,
                input: abi::Str::borrowed(&self.input),
                cursor: self.cursor,
                remaining: abi::Str::borrowed(&self.remaining),
                arguments,
            };
            unsafe {
                callback(
                    &request,
                    add_suggestion,
                    (values as *mut Vec<String>).cast(),
                    user,
                )
            }
        })
    }
}

unsafe extern "C" fn add_suggestion(output: *mut u8, text: abi::Str) -> Status {
    let values = unsafe { &mut *output.cast::<Vec<String>>() };
    if values.len() >= 1000 || text.len > 1024 {
        return Status::REFUSED;
    }
    let Some(text) = (unsafe { text.as_str() }) else {
        return Status::INVALID;
    };
    values.push(text.to_owned());
    Status::OK
}

pub(super) unsafe extern "C" fn command_tree(
    scope: u8,
    nodes: *const abi::CommandTreeNode,
    count: usize,
) -> Status {
    traced!(unsafe { register(scope, nodes, std::ptr::null(), count) })
}

pub(super) unsafe extern "C" fn permission_tree(
    scope: u8,
    nodes: *const abi::CommandTreeNode,
    permissions: *const abi::Str,
    count: usize,
) -> Status {
    if permissions.is_null() {
        return early!(INVALID, "the permission list is null");
    }
    traced!(unsafe { register(scope, nodes, permissions, count) })
}

unsafe fn register(
    scope: u8,
    nodes: *const abi::CommandTreeNode,
    permissions: *const abi::Str,
    count: usize,
) -> Status {
    CURRENT.with_borrow_mut(|frame| {
        let Some(frame) = frame else {
            return Status::NO_CONTEXT;
        };
        let refused = |node, name: &str, problem| refused(&frame.plugin.id, node, name, problem);
        if scope > abi::COMMAND_WORLD || nodes.is_null() || !(1..=4096).contains(&count) {
            return refused(0, "", "the scope is unknown, the nodes are null or there are not 1-4096 of them");
        }
        let raw = unsafe { std::slice::from_raw_parts(nodes, count) };
        let mut nodes = match validate(raw) {
            Ok(nodes) => nodes,
            Err((node, problem)) => {
                let name = unsafe { raw[node].name.as_str() }.unwrap_or("(not UTF-8)");
                return refused(node, name, problem);
            }
        };
        if !permissions.is_null() {
            let keys = unsafe { std::slice::from_raw_parts(permissions, count) };
            for (node, (entry, key)) in nodes.iter_mut().zip(keys).enumerate() {
                match unsafe { key.as_str() } {
                    Some("") => {}
                    Some(key) if entry.level == 0 && super::valid_permission_key(key) => {
                        entry.permission = Some(key.to_owned());
                    }
                    _ => {
                        let problem = "a permission node takes no spaces, 255 bytes at most, and goes with level 0";
                        return refused(node, &entry.name, problem);
                    }
                }
            }
        }
        let name = &nodes[0].name;
        if frame.commands.iter().any(|command| &command.name == name)
            || frame.trees.iter().any(|tree| &tree.nodes[0].name == name)
        {
            return refused(0, name, TAKEN);
        }
        frame.trees.push(CommandTree {
            plugin: frame.index,
            world: scope == abi::COMMAND_WORLD,
            nodes,
        });
        Status::OK
    })
}

pub(super) const TAKEN: &str = "this plugin already registered a command with this name";

/// 写明哪个插件的哪个名字没登记上、为什么。 / Say whose command was refused, and why.
#[cold]
pub(super) fn refused(plugin: &str, node: usize, name: &str, problem: &str) -> Status {
    tracing::error!(plugin, node, name, problem, "command refused");
    crate::fail!(INVALID, "node {node} {name:?}: {problem}")
}

/// 命令里的词哪里不合规。官方只按空格分词，所以 `//set`、`warp-set` 和中文都行；控制字符和
/// `§` 客户端发不出来，登记了也没人打得出。
///
/// What is wrong with a command word. Vanilla splits on spaces only, so `//set`, `warp-set` and
/// Chinese all work. Clients cannot send control characters or `§`, so nobody could type those.
pub(super) fn word_problem(name: &str) -> Option<&'static str> {
    if !(1..=64).contains(&name.chars().count()) {
        Some("a command word has 1-64 characters")
    } else if name.contains(|c: char| c.is_whitespace() || c.is_control() || c == '§') {
        Some("a command word takes no spaces, control characters or '§'")
    } else {
        None
    }
}

/// 参数名只显示给人看，非空就行；上限是协议里一个字符串的长度。
/// Argument names are only displayed and may be anything; the limit is one protocol string.
fn argument_problem(name: &str) -> Option<&'static str> {
    (!(1..=32767).contains(&name.len())).then_some("an argument name has 1-32767 bytes")
}

fn validate(raw: &[abi::CommandTreeNode]) -> Result<Vec<CommandNode>, (usize, &'static str)> {
    let mut nodes = Vec::with_capacity(raw.len());
    let mut depths = Vec::with_capacity(raw.len());
    let mut names = HashSet::with_capacity(raw.len());
    for (index, node) in raw.iter().enumerate() {
        let literal = node.kind == abi::ARG_LITERAL;
        let name = unsafe { node.name.as_str() }.ok_or((index, "the name is not UTF-8"))?;
        let problem = if literal {
            word_problem(name)
        } else {
            argument_problem(name)
        };
        let first = index == 0;
        let shape = [
            (node.level > 4, "the permission level is 0-4"),
            (
                !valid_kind(node),
                "the argument kind, bounds or flags are invalid",
            ),
            (
                literal && node.suggest.is_some(),
                "literals take no suggestions",
            ),
            (
                first && (!literal || node.parent != abi::COMMAND_ROOT),
                "the first node must be a literal without a parent",
            ),
            (
                !first && node.parent as usize >= index,
                "a parent must come before its children",
            ),
        ];
        let shape = shape.into_iter().find(|(wrong, _)| *wrong);
        if let Some(problem) = problem.or(shape.map(|(_, problem)| problem)) {
            return Err((index, problem));
        }
        let parent = (!first).then_some(node.parent as usize);
        let depth = parent.map_or(0, |parent| depths[parent] + 1);
        if depth >= 64 || !names.insert((parent, literal, name)) {
            return Err((index, "the tree is too deep or repeats a sibling"));
        }
        depths.push(depth);
        nodes.push(CommandNode {
            parent,
            name: name.to_owned(),
            kind: node.kind,
            level: node.level,
            permission: None,
            flags: node.flags,
            min: node.min,
            max: node.max,
            execute: node.execute,
            suggest: node.suggest,
            user: node.user,
            suggest_user: node.suggest_user,
        });
    }
    Ok(nodes)
}

fn valid_kind(node: &abi::CommandTreeNode) -> bool {
    match node.kind {
        abi::ARG_ENTITY | abi::ARG_PLAYER => node.flags & !abi::SELECT_SINGLE == 0,
        _ if node.flags != 0 => false,
        abi::ARG_INTEGER => {
            node.min >= i64::from(i32::MIN)
                && node.max <= i64::from(i32::MAX)
                && node.min <= node.max
        }
        abi::ARG_LONG => node.min <= node.max,
        abi::ARG_FLOAT | abi::ARG_DOUBLE => {
            let lo = f64::from_bits(node.min as u64);
            let hi = f64::from_bits(node.max as u64);
            lo.is_finite()
                && hi.is_finite()
                && lo <= hi
                && (node.kind == abi::ARG_DOUBLE
                    || lo >= -f64::from(f32::MAX) && hi <= f64::from(f32::MAX))
        }
        kind => kind <= abi::ARG_IDENTIFIER,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(parent: u32, name: &'static str, kind: u8) -> abi::CommandTreeNode {
        abi::CommandTreeNode {
            parent,
            name: abi::Str::borrowed(name),
            kind,
            ..Default::default()
        }
    }

    #[test]
    fn a_command_word_is_anything_a_player_can_type() {
        let long = "长".repeat(64);
        for name in ["/set", "warp-set", "创建:圆形", "+1", "\"quoted\"", &long] {
            assert_eq!(word_problem(name), None, "{name:?}");
        }
        let longer = "x".repeat(65);
        for name in [
            "",
            "two words",
            "全角　空格",
            "a\tb",
            "\n",
            "\u{7f}",
            "§a",
            &longer,
        ] {
            assert!(word_problem(name).is_some(), "{name:?}");
        }
    }

    #[test]
    fn a_refused_tree_says_which_node_and_why() {
        use abi::{ARG_LITERAL as LITERAL, ARG_WORD as WORD, COMMAND_ROOT as ROOT};
        let root = node(ROOT, "home", LITERAL);
        let high = abi::CommandTreeNode { level: 5, ..root };
        for (nodes, refused) in [
            (vec![root, node(0, "家的 名字", WORD)], None),
            (
                vec![root, node(0, "two words", LITERAL)],
                Some((1, "spaces")),
            ),
            (vec![root, node(0, "", WORD)], Some((1, "argument name"))),
            (vec![high], Some((0, "level"))),
            (vec![node(ROOT, "x", WORD)], Some((0, "first node"))),
            (vec![node(0, "x", LITERAL)], Some((0, "first node"))),
            (vec![root, node(1, "x", LITERAL)], Some((1, "before"))),
            (vec![root, node(ROOT, "x", LITERAL)], Some((1, "before"))),
            (
                vec![root, node(0, "x", LITERAL), node(0, "x", LITERAL)],
                Some((2, "sibling")),
            ),
        ] {
            match (validate(&nodes), refused) {
                (Ok(kept), None) => assert_eq!(kept.len(), nodes.len()),
                (Err((node, problem)), Some((expected, word))) => {
                    assert!(
                        node == expected && problem.contains(word),
                        "{node} {problem}"
                    );
                }
                (result, _) => panic!("{refused:?}: {:?}", result.map(|nodes| nodes.len())),
            }
        }
    }

    /// 登记没成的命令写进日志：哪个插件、哪个名字、为什么。别的命令和插件本身照常。
    /// A refused command is logged with its plugin, name and reason; the plugin itself still loads.
    #[test]
    fn refusals_are_logged_with_plugin_name_and_reason() {
        unsafe extern "C" fn load(host: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
            unsafe extern "C" fn run(_: abi::Handle, _: abi::Str, _: u64) -> Status {
                Status::OK
            }
            let host = unsafe { &*host };
            let command = |name, level| unsafe {
                host.command.unwrap()(abi::Str::borrowed(name), level, Some(run), 0)
            };
            assert_eq!(command("two words", 0), Status::INVALID);
            assert_eq!(command("steep", 5), Status::INVALID);
            assert_eq!(command("home", 0), Status::OK);
            let tree = [node(abi::COMMAND_ROOT, "home", abi::ARG_LITERAL)];
            let nodes = tree.as_ptr();
            let refused = unsafe { host.command_tree.unwrap()(abi::COMMAND_SENDER, nodes, 1) };
            assert_eq!(refused, Status::INVALID);
            let bad = abi::Str::borrowed("bad node");
            let tree = [node(abi::COMMAND_ROOT, "other", abi::ARG_LITERAL)];
            let refused = unsafe {
                host.permission_tree.unwrap()(abi::COMMAND_SENDER, tree.as_ptr(), &bad, 1)
            };
            assert_eq!(refused, Status::INVALID);
            Status::OK
        }
        extern "C" fn idle() -> Status {
            Status::OK
        }
        static LINES: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
        struct Lines;
        impl std::io::Write for Lines {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                LINES.lock().unwrap().extend(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(|| Lines)
            .finish();
        let descriptor = abi::PluginDescriptor {
            size: size_of::<abi::PluginDescriptor>() as u32,
            abi_major: abi::ABI_MAJOR,
            abi_minor: abi::ABI_MINOR,
            on_load: Some(load),
            on_enable: Some(idle),
            on_disable: Some(idle),
        };
        // 别的测试线程先碰到这行日志、又没有订阅者时会把它关掉，多登记一个就不会。
        // A second dispatcher keeps other tests' threads from switching these lines off.
        let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new());
        let table = tracing::subscriber::with_default(subscriber, || {
            let mut loader = crate::Loader::default();
            let here = std::path::Path::new(".");
            unsafe { loader.register("demo", here, &descriptor).unwrap() };
            loader.freeze().unwrap()
        });
        assert_eq!(table.commands().len(), 1);
        let log = String::from_utf8(LINES.lock().unwrap().clone()).unwrap();
        for (name, problem) in [
            ("two words", "takes no spaces"),
            ("steep", "level is 0-4"),
            ("home", "already registered"),
            ("other", "permission node"),
        ] {
            let found = log.lines().any(|line| {
                line.contains(r#"plugin="demo""#)
                    && line.contains(&format!("name={name:?}"))
                    && line.contains(problem)
            });
            assert!(found, "{name} {problem}\n{log}");
        }
    }
}
