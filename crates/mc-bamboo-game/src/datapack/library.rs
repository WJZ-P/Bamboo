//! 函数库：加载时把每个 `.mcfunction` 编译成指令序列（官方 `ServerFunctionLibrary`、
//! `FunctionBuilder`、`MacroFunction`）。
//!
//! The function library: every `.mcfunction` is compiled into a sequence of instructions
//! at load time (official `ServerFunctionLibrary`, `FunctionBuilder` and `MacroFunction`).

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

use mc_bamboo_command::{NodeKind, ParsedCommand};
use mc_bamboo_datapack::{
    ResourceManager,
    function::{self as source, LineKind, Template},
    tags,
};
use mc_bamboo_nbt::Tag;
use tracing::error;

use crate::command::{
    Action, Commands, commands,
    feedback::{CommandFail, fail_with},
};

/// 官方 `MacroFunction.MAX_CACHE_ENTRIES`。
///
/// Official `MacroFunction.MAX_CACHE_ENTRIES`.
const MAX_CACHE_ENTRIES: usize = 8;

/// 一条命令在执行器里怎么走。
///
/// How the executor treats one command.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum EntryKind {
    /// 普通命令：执行一次记一次开销。
    ///
    /// A plain command: one unit of cost per run.
    Plain,
    /// `function`、`return`、`execute`：官方的自定义执行器 / 修饰符，开销自己记。
    ///
    /// `function`, `return` and `execute`: official custom executors or modifiers that
    /// account for their own cost.
    Custom,
}

/// 一条编译好的命令：参数已经解析成值，动作已经查好。
///
/// One compiled command: its arguments are parsed values and its action is resolved.
#[derive(Clone)]
pub(crate) struct Entry {
    pub parsed: ParsedCommand,
    pub action: Option<Action>,
    pub kind: EntryKind,
}

/// 一条解析好的命令是不是自定义执行器。
///
/// Whether a parsed command is a custom executor.
pub(crate) fn kind_of(parsed: &ParsedCommand) -> EntryKind {
    // 插件的命令都不是执行器，名字一样也不是。 / No plugin command is one, whatever its name.
    if crate::command::is_plugin(parsed) {
        return EntryKind::Plain;
    }
    let action = commands().graph.node(parsed.action);
    let chain_root = matches!(
        &action.kind,
        NodeKind::Literal(name) if name == "execute" || name == "return"
    );
    let root = parsed.input.split(' ').next().unwrap_or("");
    if chain_root || matches!(root, "function" | "return") {
        EntryKind::Custom
    } else {
        EntryKind::Plain
    }
}

/// 函数按哪棵命令树、什么等级编译。 / The command tree and level functions are compiled with.
#[derive(Clone)]
pub(crate) struct Compiler {
    /// 装了插件时含插件的命令，`None` 是原版那棵。
    /// Includes plugin commands when there are any; `None` is the vanilla tree.
    pub commands: Option<Arc<Commands>>,
    pub permission: u8,
}

impl Compiler {
    /// 把一行命令编译成 [`Entry`]（官方 `CommandFunction.parseCommand`）。
    ///
    /// Compile one command line into an [`Entry`] (official `CommandFunction.parseCommand`).
    fn compile(&self, line: &str) -> Result<Entry, mc_bamboo_command::ParseFailure> {
        let commands = self.commands.as_deref().unwrap_or_else(|| commands());
        let parsed = commands.graph.parse(line, self.permission)?;
        let action = commands.actions.get(parsed.action).copied().flatten();
        let kind = kind_of(&parsed);
        Ok(Entry {
            parsed,
            action,
            kind,
        })
    }
}

enum MacroEntry {
    Plain(Entry),
    /// `indexes[i]` 是模板第 `i` 个变量在函数参数表里的下标。
    ///
    /// `indexes[i]` is the position of the template's variable `i` in the function's
    /// parameter list.
    Template {
        template: Template,
        indexes: Vec<usize>,
    },
}

/// 官方 `MacroFunction`：参数表、各行、按参数值缓存的实例。
///
/// Official `MacroFunction`: the parameters, the lines and instances cached by argument
/// values.
pub(crate) struct MacroBody {
    entries: Vec<MacroEntry>,
    parameters: Vec<String>,
    compiler: Compiler,
    /// 最近用的在后面；满了丢最前面的（官方 `getAndMoveToLast` / `removeFirst`）。
    ///
    /// Most recently used last; the first is evicted when full (official
    /// `getAndMoveToLast` / `removeFirst`).
    cache: Mutex<VecDeque<Instance>>,
}

/// 缓存里的一份实例：参数值列表和代入以后的指令序列。
///
/// One cached instance: the argument values and the sequence they produce.
type Instance = (Vec<String>, Arc<[Entry]>);

pub(crate) enum Body {
    Plain(Arc<[Entry]>),
    Macro(MacroBody),
}

/// 一个编译好的函数。
///
/// One compiled function.
pub(crate) struct Function {
    /// 规范的 `namespace:path`。
    ///
    /// The canonical `namespace:path`.
    pub id: Box<str>,
    pub body: Body,
}

impl Function {
    pub(crate) fn is_macro(&self) -> bool {
        matches!(self.body, Body::Macro(_))
    }

    /// 官方 `CommandFunction.instantiate`。普通函数直接返回自己的指令序列；宏函数按参数
    /// 值查缓存，没有就代入后重新解析。错误是官方 `FunctionInstantiationException` 的消息。
    ///
    /// Official `CommandFunction.instantiate`. A plain function returns its own sequence;
    /// a macro looks its argument values up in the cache and otherwise substitutes and
    /// parses again. The error is the message of official
    /// `FunctionInstantiationException`.
    pub(crate) fn instantiate(&self, arguments: Option<&Tag>) -> Result<Arc<[Entry]>, CommandFail> {
        let body = match &self.body {
            Body::Plain(entries) => return Ok(Arc::clone(entries)),
            Body::Macro(body) => body,
        };
        let id = || self.id.to_string();
        let Some(Tag::Compound(fields)) = arguments else {
            return Err(fail_with(
                "commands.function.error.missing_arguments",
                [id().into()],
            ));
        };
        let mut values = Vec::with_capacity(body.parameters.len());
        for parameter in &body.parameters {
            let Some((_, value)) = fields.iter().find(|(name, _)| name == parameter) else {
                return Err(fail_with(
                    "commands.function.error.missing_argument",
                    [id().into(), parameter.clone().into()],
                ));
            };
            values.push(stringify(value));
        }
        let mut cache = body
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(position) = cache.iter().position(|(key, _)| *key == values) {
            let hit = cache.remove(position).expect("刚查到的下标");
            let entries = Arc::clone(&hit.1);
            cache.push_back(hit);
            return Ok(entries);
        }
        if cache.len() >= MAX_CACHE_ENTRIES {
            cache.pop_front();
        }
        let entries = body.substitute(&self.id, &values)?;
        cache.push_back((values, Arc::clone(&entries)));
        Ok(entries)
    }
}

impl MacroBody {
    /// 官方 `MacroFunction.substituteAndParse`。
    ///
    /// Official `MacroFunction.substituteAndParse`.
    fn substitute(&self, id: &str, values: &[String]) -> Result<Arc<[Entry]>, CommandFail> {
        let mut entries = Vec::with_capacity(self.entries.len());
        for entry in &self.entries {
            let (template, indexes) = match entry {
                MacroEntry::Plain(entry) => {
                    entries.push(entry.clone());
                    continue;
                }
                MacroEntry::Template { template, indexes } => (template, indexes),
            };
            let selected: Vec<&str> = indexes
                .iter()
                .map(|&index| values[index].as_str())
                .collect();
            let parse_error = |command: String, reason: mc_bamboo_protocol::text::Component| {
                fail_with(
                    "commands.function.error.parse",
                    [id.to_owned().into(), command.into(), reason.into()],
                )
            };
            let command = template.substitute(&selected).map_err(|reason| {
                parse_error(
                    String::new(),
                    mc_bamboo_protocol::text::Component::text(reason),
                )
            })?;
            match self.compiler.compile(&command) {
                Ok(entry) => entries.push(entry),
                Err(failure) => {
                    // 官方第三个参数是 `CommandSyntaxException.getMessage()` 的字符串。
                    // Vanilla's third argument is the `CommandSyntaxException.getMessage()`
                    // string.
                    let reason = crate::command::feedback::fail_parse(
                        &command,
                        &failure.error,
                        failure.cursor,
                    );
                    let reason = crate::command::feedback::syntax_message(&command, &reason);
                    return Err(parse_error(
                        command,
                        mc_bamboo_protocol::text::Component::text(reason),
                    ));
                }
            }
        }
        Ok(entries.into())
    }
}

/// 官方 `MacroFunction.stringify`：`float` / `double` 用 `DecimalFormat("#")`（最多 15 位
/// 小数），`byte` / `short` / `long` 只写数字，字符串取原文，其余写 SNBT。
///
/// Official `MacroFunction.stringify`: `float` / `double` use `DecimalFormat("#")` (at
/// most 15 fraction digits), `byte` / `short` / `long` are bare numbers, strings are
/// taken verbatim and everything else is SNBT.
fn stringify(tag: &Tag) -> String {
    match tag {
        Tag::Float(value) => decimal(f64::from(*value)),
        Tag::Double(value) => decimal(*value),
        Tag::Byte(value) => value.to_string(),
        Tag::Short(value) => value.to_string(),
        Tag::Long(value) => value.to_string(),
        Tag::String(value) => value.clone(),
        other => other.to_snbt(),
    }
}

/// Java `DecimalFormat("#")` 加 `setMaximumFractionDigits(15)`，`Locale.ROOT`：不分组，
/// 整数部分为 0 时不写（`0.5` 写成 `.5`），最多 15 位小数，去掉末尾的 0。
///
/// Java `DecimalFormat("#")` with `setMaximumFractionDigits(15)` in `Locale.ROOT`: no
/// grouping, no integer digit when it is zero (`0.5` becomes `.5`), at most 15 fraction
/// digits and no trailing zeros.
fn decimal(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "∞" } else { "-∞" }.to_owned();
    }
    // Java 从最短的往返十进制出发；小数超过 15 位时再舍入。
    // Java starts from the shortest round-trip decimal and rounds only when it has more
    // than 15 fraction digits.
    let mut text = format!("{value}");
    let fraction = text.split_once('.').map_or(0, |(_, digits)| digits.len());
    if fraction > 15 {
        text = format!("{value:.15}");
    }
    if text.contains('.') {
        let trimmed = text.trim_end_matches('0').trim_end_matches('.');
        text.truncate(trimmed.len());
    }
    let (sign, digits) = match text.strip_prefix('-') {
        Some(digits) => ("-", digits),
        None => ("", text.as_str()),
    };
    match digits.strip_prefix("0.") {
        Some(fraction) => format!("{sign}.{fraction}"),
        None => format!("{sign}{digits}"),
    }
}

/// 官方 `FunctionBuilder`：出现第一条宏行以后整个函数变成宏函数。
///
/// Official `FunctionBuilder`: the first macro line turns the whole function into a
/// macro function.
fn build(id: &str, text: &str, compiler: &Compiler) -> Result<Function, String> {
    let mut entries = Vec::new();
    let mut parameters: Vec<String> = Vec::new();
    let mut has_macro = false;
    for line in source::read_lines(text)? {
        match line.kind {
            LineKind::Command(command) => {
                let entry = compiler.compile(&command).map_err(|failure| {
                    format!(
                        "Whilst parsing command on line {}: {} at position {}",
                        line.number, failure.error.key, failure.cursor
                    )
                })?;
                entries.push(MacroEntry::Plain(entry));
            }
            LineKind::Macro(template) => {
                has_macro = true;
                let indexes = template
                    .variables
                    .iter()
                    .map(|variable| {
                        parameters
                            .iter()
                            .position(|known| known == variable)
                            .unwrap_or_else(|| {
                                parameters.push(variable.clone());
                                parameters.len() - 1
                            })
                    })
                    .collect();
                entries.push(MacroEntry::Template { template, indexes });
            }
        }
    }
    let body = if has_macro {
        Body::Macro(MacroBody {
            entries,
            parameters,
            compiler: compiler.clone(),
            cache: Mutex::new(VecDeque::with_capacity(MAX_CACHE_ENTRIES)),
        })
    } else {
        let plain: Vec<Entry> = entries
            .into_iter()
            .filter_map(|entry| match entry {
                MacroEntry::Plain(entry) => Some(entry),
                MacroEntry::Template { .. } => None,
            })
            .collect();
        Body::Plain(plain.into())
    };
    Ok(Function {
        id: id.into(),
        body,
    })
}

/// 官方 `ServerFunctionLibrary`：全部函数和函数标签。
///
/// Official `ServerFunctionLibrary`: every function and function tag.
#[derive(Default)]
pub(crate) struct FunctionLibrary {
    functions: HashMap<String, Arc<Function>>,
    tags: HashMap<String, Arc<[Arc<Function>]>>,
    /// `#minecraft:tick` 和 `#minecraft:load`，换代时解析好。
    ///
    /// `#minecraft:tick` and `#minecraft:load`, resolved when the generation is built.
    pub tick: Arc<[Arc<Function>]>,
    pub load: Arc<[Arc<Function>]>,
}

impl FunctionLibrary {
    /// 官方 `ServerFunctionLibrary.reload`：编译不过的函数记一条错误后丢掉。
    ///
    /// Official `ServerFunctionLibrary.reload`: a function that does not compile is
    /// logged and dropped.
    pub(crate) fn load(resources: &ResourceManager, compiler: &Compiler) -> std::io::Result<Self> {
        let mut functions = HashMap::new();
        for resource in resources.list(source::DIRECTORY, source::EXTENSION) {
            let id = resource.id(source::DIRECTORY, source::EXTENSION);
            let built = build(&id, &String::from_utf8_lossy(&resource.read()?), compiler);
            match built {
                Ok(function) => {
                    functions.insert(id, Arc::new(function));
                }
                Err(reason) => error!("Failed to load function {id}: {reason}"),
            }
        }
        Self::with_functions(functions, resources)
    }

    fn with_functions(
        functions: HashMap<String, Arc<Function>>,
        resources: &ResourceManager,
    ) -> std::io::Result<Self> {
        let builders = tags::load(resources, source::TAG_DIRECTORY)?;
        let tags: HashMap<String, Arc<[Arc<Function>]>> =
            tags::build(&builders, |id| functions.get(id).cloned(), Arc::ptr_eq)
                .into_iter()
                .map(|(id, members)| (id, members.into()))
                .collect();
        let tagged = |id: &str| tags.get(id).cloned().unwrap_or_else(|| Arc::from([]));
        Ok(Self {
            tick: tagged("minecraft:tick"),
            load: tagged("minecraft:load"),
            functions,
            tags,
        })
    }

    pub(crate) fn function(&self, id: &str) -> Option<&Arc<Function>> {
        self.functions.get(id)
    }

    /// 官方 `ServerFunctionLibrary.getTag`：不存在的标签是空表。
    ///
    /// Official `ServerFunctionLibrary.getTag`: a missing tag is the empty list.
    pub(crate) fn tag(&self, id: &str) -> Arc<[Arc<Function>]> {
        self.tags.get(id).cloned().unwrap_or_else(|| Arc::from([]))
    }

    pub(crate) fn function_count(&self) -> usize {
        self.functions.len()
    }

    /// 官方 `ServerFunctionManager.getFunctionNames`：补全用，全部函数名。
    ///
    /// Official `ServerFunctionManager.getFunctionNames`: every function name, for
    /// suggestions.
    pub(crate) fn function_names(&self) -> impl Iterator<Item = &str> {
        self.functions.keys().map(String::as_str)
    }

    /// 官方 `ServerFunctionManager.getTagNames`：补全用，全部函数标签名。
    ///
    /// Official `ServerFunctionManager.getTagNames`: every function tag name, for
    /// suggestions.
    pub(crate) fn tag_names(&self) -> impl Iterator<Item = &str> {
        self.tags.keys().map(String::as_str)
    }

    /// 测试用：直接从源文本建一个函数库，不读盘。
    ///
    /// For tests: build a library straight from source text, without the disk.
    #[cfg(test)]
    pub(crate) fn from_sources(sources: &[(&str, &str)], tags: &[(&str, &[&str])]) -> Self {
        let compiler = Compiler {
            commands: None,
            permission: 2,
        };
        let functions: HashMap<String, Arc<Function>> = sources
            .iter()
            .map(|(id, text)| {
                let function =
                    build(id, text, &compiler).unwrap_or_else(|reason| panic!("{id}: {reason}"));
                ((*id).to_owned(), Arc::new(function))
            })
            .collect();
        let mut library = Self::with_functions(functions, &ResourceManager::default()).unwrap();
        for (id, members) in tags {
            let members: Vec<Arc<Function>> = members
                .iter()
                .map(|member| Arc::clone(&library.functions[*member]))
                .collect();
            library.tags.insert((*id).to_owned(), members.into());
        }
        library.tick = library.tag("minecraft:tick");
        library.load = library.tag("minecraft:load");
        library
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vanilla(permission: u8) -> Compiler {
        Compiler {
            commands: None,
            permission,
        }
    }

    #[test]
    fn decimals_follow_java_decimal_format() {
        let cases: [(f64, &str); 12] = [
            (0.0, "0"),
            (-0.0, "-0"),
            (1.0, "1"),
            (0.5, ".5"),
            (-0.5, "-.5"),
            (12.25, "12.25"),
            (1e20, "100000000000000000000"),
            (1e-3, ".001"),
            (1e-20, "0"),
            (0.1 + 0.2, ".3"),
            (f64::from(0.1_f32), ".100000001490116"),
            (123_456_789.123_456_79, "123456789.12345679"),
        ];
        for (value, expected) in cases {
            assert_eq!(decimal(value), expected, "{value:e}");
        }
        assert_eq!(decimal(f64::NAN), "NaN");
        assert_eq!(decimal(f64::NEG_INFINITY), "-∞");
    }

    #[test]
    fn values_are_stringified_like_the_official_macro() {
        assert_eq!(stringify(&Tag::Byte(1)), "1");
        assert_eq!(stringify(&Tag::Long(-7)), "-7");
        assert_eq!(stringify(&Tag::Int(5)), "5");
        assert_eq!(stringify(&Tag::String("a b".to_owned())), "a b");
        assert_eq!(stringify(&Tag::Float(1.5)), "1.5");
    }

    #[test]
    fn plain_functions_compile_once_and_bad_lines_void_them() {
        let function = build("a:b", "say hi\n# note\nsay again", &vanilla(2)).expect("函数有效");
        let Body::Plain(entries) = &function.body else {
            panic!("没有宏行就是普通函数");
        };
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|entry| entry.kind == EntryKind::Plain));
        assert!(entries[0].action.is_some());
        let error = build("a:b", "say hi\nnosuchcommand 1", &vanilla(2))
            .err()
            .expect("解析不了");
        assert!(error.contains("line 2"), "{error}");
        // 权限不够的命令在编译时就解析不了。
        // A command above the compile permission does not parse.
        assert!(build("a:b", "stop", &vanilla(2)).is_err());
        assert!(build("a:b", "stop", &vanilla(4)).is_ok());
    }

    #[test]
    fn execute_tails_are_parsed_at_compile_time() {
        let function = build(
            "a:b",
            "execute if score a b matches 1 run say hi",
            &vanilla(2),
        )
        .expect("有效");
        let Body::Plain(entries) = &function.body else {
            panic!("普通函数");
        };
        assert_eq!(entries[0].kind, EntryKind::Custom);
        let tail = entries[0].parsed.run_parsed.as_ref().expect("链尾已经解析");
        assert_eq!(tail.input, "say hi");
    }

    #[test]
    fn macros_cache_eight_instances_by_argument_values() {
        let function =
            build("a:m", "say fixed\n$say $(x) $(y) $(x)", &vanilla(2)).expect("函数有效");
        assert!(function.is_macro());
        let arguments = |x: i32, y: &str| {
            Tag::Compound(vec![
                ("y".to_owned(), Tag::String(y.to_owned())),
                ("x".to_owned(), Tag::Int(x)),
                ("unused".to_owned(), Tag::Int(0)),
            ])
        };
        let instantiate = |x: i32| {
            function
                .instantiate(Some(&arguments(x, "a")))
                .ok()
                .expect("能实例化")
        };
        let first = instantiate(1);
        assert_eq!(first.len(), 2);
        assert_eq!(first[1].parsed.input, "say 1 a 1");
        let again = instantiate(1);
        assert!(Arc::ptr_eq(&first, &again), "同样的参数值命中缓存");
        // 再塞 8 组不同的值，最早那份被挤掉。
        // Eight more distinct value lists evict the oldest instance.
        for x in 2..10 {
            instantiate(x);
        }
        let rebuilt = instantiate(1);
        assert!(!Arc::ptr_eq(&first, &rebuilt));
    }

    #[test]
    fn macro_instantiation_reports_the_official_errors() {
        let function = build(
            "a:m",
            "$say $(x)\n$scoreboard players set a b $(v)",
            &vanilla(2),
        )
        .expect("有效");
        let key = |result: Result<Arc<[Entry]>, CommandFail>| {
            let failure = result.err().expect("应该失败");
            format!("{:?}", failure.message.tag())
        };
        assert!(
            key(function.instantiate(None)).contains("commands.function.error.missing_arguments")
        );
        let only_x = Tag::Compound(vec![("x".to_owned(), Tag::Int(1))]);
        assert!(
            key(function.instantiate(Some(&only_x)))
                .contains("commands.function.error.missing_argument")
        );
        let bad = Tag::Compound(vec![
            ("x".to_owned(), Tag::Int(1)),
            ("v".to_owned(), Tag::String("notanumber".to_owned())),
        ]);
        assert!(key(function.instantiate(Some(&bad))).contains("commands.function.error.parse"));
        // 第三个参数是 `CommandSyntaxException.getMessage()` 的纯文本：英文消息、位置和
        // 游标前十个字符。
        // The third argument is the plain text of `CommandSyntaxException.getMessage()`:
        // the English message, the position and the ten characters before the cursor.
        let spaced = Tag::Compound(vec![
            ("x".to_owned(), Tag::Int(1)),
            ("v".to_owned(), Tag::String("1 + 2".to_owned())),
        ]);
        assert!(
            key(function.instantiate(Some(&spaced)))
                .contains("Incorrect argument for command at position 29: ...set a b 1 <--[HERE]"),
            "{}",
            key(function.instantiate(Some(&spaced)))
        );
    }
}
