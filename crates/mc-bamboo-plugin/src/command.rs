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
        if scope > abi::COMMAND_WORLD || nodes.is_null() || !(1..=4096).contains(&count) {
            return crate::fail!(
                INVALID,
                "a null node list, an unknown scope, or not 1-4096 nodes"
            );
        }
        let nodes = unsafe { std::slice::from_raw_parts(nodes, count) };
        let Some(mut nodes) = validate(nodes) else {
            return Status::INVALID;
        };
        if !permissions.is_null() {
            for (entry, key) in nodes
                .iter_mut()
                .zip(unsafe { std::slice::from_raw_parts(permissions, count) })
            {
                let Some(key) = (unsafe { key.as_str() }) else {
                    return crate::fail!(INVALID, "a permission node is not valid UTF-8");
                };
                if !key.is_empty() {
                    if entry.level != 0 || !super::valid_permission_key(key) {
                        return crate::fail!(
                            INVALID,
                            "{} has permission {key:?}: it must be a valid node, with level 0",
                            entry.name
                        );
                    }
                    entry.permission = Some(key.to_owned());
                }
            }
        }
        let name = &nodes[0].name;
        if frame.commands.iter().any(|command| &command.name == name)
            || frame.trees.iter().any(|tree| &tree.nodes[0].name == name)
        {
            return crate::fail!(INVALID, "/{name} is already registered");
        }
        frame.trees.push(CommandTree {
            plugin: frame.index,
            world: scope == abi::COMMAND_WORLD,
            nodes,
        });
        Status::OK
    })
}

/// 命令名和参数名：官方接受任何不含空格的文字，中文也行。冒号留给 `/插件:命令` 的写法。
/// Command and argument names: anything without spaces, Chinese included, as in the official
/// server. The colon is reserved for `/plugin:command`.
pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.contains(|c: char| c.is_whitespace() || c.is_control() || matches!(c, ':' | '/'))
}

fn validate(raw: &[abi::CommandTreeNode]) -> Option<Vec<CommandNode>> {
    let mut nodes = Vec::with_capacity(raw.len());
    let mut depths = Vec::with_capacity(raw.len());
    let mut names = HashSet::with_capacity(raw.len());
    for (index, node) in raw.iter().enumerate() {
        let Some(name) = (unsafe { node.name.as_str() }) else {
            return refuse(index, "", "the name is not valid UTF-8");
        };
        let problem = if !valid_name(name) {
            "names are 1-64 bytes without spaces, ':' or '/'"
        } else if node.level > 4 {
            "the permission level is 0-4"
        } else if !valid_kind(node) {
            "the argument kind, bounds or flags are invalid"
        } else if node.kind == abi::ARG_LITERAL && node.suggest.is_some() {
            "literals take no suggestions"
        } else {
            ""
        };
        if !problem.is_empty() {
            return refuse(index, name, problem);
        }
        let parent = if index == 0 {
            if node.parent != abi::COMMAND_ROOT || node.kind != abi::ARG_LITERAL {
                return refuse(
                    index,
                    name,
                    "the first node must be a literal without a parent",
                );
            }
            None
        } else {
            Some((node.parent as usize).min(index))
        };
        let depth = match parent {
            Some(parent) => *depths.get(parent)? + 1,
            None => 0,
        };
        if depth >= 64 || !names.insert((parent, node.kind == abi::ARG_LITERAL, name)) {
            return refuse(index, name, "the tree is too deep or repeats a sibling");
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
    Some(nodes)
}

#[cold]
fn refuse<T>(node: usize, name: &str, problem: &str) -> Option<T> {
    tracing::error!(node, name, problem, "command tree refused");
    let _ = crate::fail!(INVALID, "node {node} {name:?}: {problem}");
    None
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
