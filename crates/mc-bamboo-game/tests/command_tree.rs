//! 新命令根节点和官方 `commands.json` 逐节点对比。
//!
//! 只比较本分支和 main 的计分板分支注册的根；`command/mod.rs` 里的
//! `official_tree` 另有一份手工整理的可执行节点/解析器清单。

use std::{collections::BTreeMap, fs, path::Path};

use mc_bamboo_command::{ArgumentType, CommandGraph, NodeKind, StringKind, permission};
use serde_json::Value;

/// 两条命令分支新增的根节点，按名字排列。
const ROOTS: &[&str] = &[
    "bossbar",
    "clone",
    "defaultgamemode",
    "enchant",
    "item",
    "fillbiome",
    "loot",
    "locate",
    "place",
    "random",
    "difficulty",
    "scoreboard",
    "team",
    "seed",
    "setworldspawn",
    "spawnpoint",
    "stopsound",
    "weather",
    "tellraw",
    "title",
    "playsound",
    "particle",
    "op",
    "deop",
    "ban",
    "ban-ip",
    "banlist",
    "pardon",
    "pardon-ip",
    "whitelist",
    "stop",
    "setidletimeout",
    "transfer",
    "version",
    "worldborder",
    "execute",
    "trigger",
    "stopwatch",
    "function",
    "return",
    "schedule",
    "datapack",
    "reload",
    "tag",
    "teammsg",
    "tm",
    "rotate",
    "swing",
    "attribute",
    "spectate",
    "spreadplayers",
    "forceload",
    "recipe",
    "debug",
    "perf",
    "jfr",
    "fetchprofile",
];

/// 从官方报告里取一个根节点。
fn official(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/vanilla/generated/reports/commands.json");
    let report: Value = serde_json::from_str(
        &fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display())),
    )
    .expect("commands.json is valid JSON");
    report["children"][name].clone()
}

/// 把一棵树的一个节点转成官方报告的形状。
fn describe(graph: &CommandGraph, id: usize) -> Value {
    let node = graph.node(id);
    let mut object = BTreeMap::new();
    match &node.kind {
        NodeKind::Root => {
            object.insert("type", "root".into());
        }
        NodeKind::Literal(_) => {
            object.insert("type", "literal".into());
        }
        NodeKind::Argument { name: _, kind } => {
            object.insert("type", "argument".into());
            // 官方报告里节点名就是它在 children 里的键，不在节点里重复写。
            object.insert("parser", kind.parser_name().into());
            if let Some(properties) = argument_properties(kind) {
                object.insert("properties", properties);
            }
        }
    }
    if node.executable {
        object.insert("executable", true.into());
    }
    if let Some(redirect) = node.redirect {
        // 官方报告把重定向写成从根到目标的路径；指回根（`execute run`）时不写。
        // The report writes a redirect as the path from the root; a redirect to the
        // root itself (`execute run`) is omitted.
        match &graph.node(redirect).kind {
            NodeKind::Literal(name) => {
                object.insert("redirect", serde_json::json!([name]));
            }
            NodeKind::Root => {}
            NodeKind::Argument { .. } => panic!("redirect to an argument node"),
        }
    }
    if node.requires > 0 {
        object.insert("permissions", permission_object(node.requires));
    }
    let children: BTreeMap<String, Value> = node
        .children
        .iter()
        .map(|&child| (child_key(graph, child), describe(graph, child)))
        .collect();
    if !children.is_empty() {
        object.insert("children", serde_json::to_value(children).unwrap());
    }
    serde_json::to_value(object).unwrap()
}

/// 官方报告用子节点名做键。
fn child_key(graph: &CommandGraph, id: usize) -> String {
    match &graph.node(id).kind {
        NodeKind::Literal(name) => name.clone(),
        NodeKind::Argument { name, .. } => name.clone(),
        NodeKind::Root => "root".to_owned(),
    }
}

fn permission_object(level: u8) -> Value {
    let level = match level {
        permission::MODERATORS => "moderators",
        permission::GAMEMASTERS => "gamemasters",
        permission::ADMINS => "admins",
        permission::OWNERS => "owners",
        _ => panic!("unexpected permission level {level}"),
    };
    serde_json::json!({
        "type": "minecraft:require",
        "permission": {
            "type": "minecraft:command_level",
            "level": level,
        }
    })
}

/// 数值参数的上下界。两端都是默认值时返回 `None`，报告里就没有 `properties`。
fn bounds<T: Into<Value>>(has_min: bool, min: T, has_max: bool, max: T) -> Option<Value> {
    let mut properties = serde_json::Map::new();
    if has_min {
        properties.insert("min".to_owned(), min.into());
    }
    if has_max {
        properties.insert("max".to_owned(), max.into());
    }
    (!properties.is_empty()).then_some(Value::Object(properties))
}

/// 参数类型和属性。没有属性时返回 `None`，和报告里省略 `properties` 一致。
fn argument_properties(kind: &ArgumentType) -> Option<Value> {
    Some(match *kind {
        ArgumentType::Integer {
            min: i32::MIN,
            max: i32::MAX,
        } => return None,
        ArgumentType::Integer { min, max: i32::MAX } => serde_json::json!({"min": min}),
        ArgumentType::Integer { min, max } => serde_json::json!({"min": min, "max": max}),
        ArgumentType::Long {
            min: i64::MIN,
            max: i64::MAX,
        } => return None,
        ArgumentType::Long { min, max } => bounds(min != i64::MIN, min, max != i64::MAX, max)?,
        // 官方报告和网络编码一样，等于类型默认界限的一端不写。
        ArgumentType::Float { min, max } => bounds(min != -f32::MAX, min, max != f32::MAX, max)?,
        ArgumentType::Double { min, max } => bounds(min != -f64::MAX, min, max != f64::MAX, max)?,
        ArgumentType::String(kind) => {
            let kind = match kind {
                StringKind::SingleWord => "word",
                StringKind::Quotable => "phrase",
                StringKind::Greedy => "greedy",
            };
            serde_json::json!({"type": kind})
        }
        ArgumentType::Entity {
            single,
            players_only,
        } => serde_json::json!({
            "type": if players_only { "players" } else { "entities" },
            "amount": if single { "single" } else { "multiple" },
        }),
        ArgumentType::Time { minimum } => serde_json::json!({"min": minimum}),
        ArgumentType::Resource { registry }
        | ArgumentType::ResourceOrTag { registry }
        | ArgumentType::ResourceOrTagKey { registry }
        | ArgumentType::ResourceKey { registry } => {
            serde_json::json!({"registry": registry})
        }
        ArgumentType::ScoreHolder { multiple } => {
            serde_json::json!({"amount": if multiple { "multiple" } else { "single" }})
        }
        _ => return None,
    })
}

/// 去掉报告里 Bamboo 还没实现的自定义补全字段；注册时按官方补上即可。
fn normalize(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, _)| key.as_str() != "suggestions")
                .map(|(key, value)| (key.clone(), normalize(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(normalize).collect()),
        _ => value.clone(),
    }
}

#[test]
fn new_roots_match_the_official_report() {
    let (graph, actions) = mc_bamboo_game::test_commands();
    let root = graph.root();
    for &name in ROOTS {
        let child =
            graph.node(root).children.iter().copied().find(
                |&id| matches!(&graph.node(id).kind, NodeKind::Literal(text) if text == name),
            );
        let child = child.unwrap_or_else(|| panic!("missing root command {name}"));
        let ours = describe(&graph, child);
        let expected = normalize(&official(name));
        assert_eq!(ours, expected, "command tree of /{name}");
        // 官方报告写 `executable` 的节点必须有动作，其余节点可以没有。
        if expected.get("executable") == Some(&Value::Bool(true)) {
            assert!(actions[child], "/{name} root must be executable");
        }
    }
}

/// 官方给函数名、计划事件 id、包名挂了服务端补全（`.suggests(...)`），网络命令树里
/// 这些参数节点带 `minecraft:ask_server`。报告里没有补全字段（`normalize` 也去掉了），
/// 所以单独查节点。
///
/// The official tree attaches server-side suggestions (`.suggests(...)`) to function
/// names, schedule ids and pack names; the network tree carries `minecraft:ask_server`
/// on those argument nodes. The report has no suggestion field (`normalize` drops it
/// too), so the nodes are checked directly.
#[test]
fn function_schedule_and_datapack_arguments_ask_the_server() {
    let (graph, _) = mc_bamboo_game::test_commands();

    fn literal(graph: &CommandGraph, name: &str) -> usize {
        graph
            .node(graph.root())
            .children
            .iter()
            .copied()
            .find(|&id| matches!(&graph.node(id).kind, NodeKind::Literal(text) if text == name))
            .expect("root literal")
    }
    fn asking(graph: &CommandGraph, root: usize) -> Vec<String> {
        fn visit(graph: &CommandGraph, id: usize, out: &mut Vec<String>) {
            let node = graph.node(id);
            if let NodeKind::Argument { name, .. } = &node.kind
                && node.suggestion == Some("minecraft:ask_server")
            {
                out.push(name.clone());
            }
            for &child in &node.children {
                visit(graph, child, out);
            }
        }
        let mut out = Vec::new();
        visit(graph, root, &mut out);
        out.sort();
        out
    }

    // `function <name>`、`schedule function <fn>` + `schedule clear <fn>`。
    // `function <name>`, `schedule function <fn>` and `schedule clear <fn>`.
    assert_eq!(asking(&graph, literal(&graph, "function")), vec!["name"]);
    assert_eq!(
        asking(&graph, literal(&graph, "schedule")),
        vec!["function", "function"]
    );
    // `enable <name>`, `enable .. before/after <existing>`, `disable <name>`；`create <id>`
    // 没有补全。
    // `enable <name>`, `enable .. before/after <existing>`, `disable <name>`; `create <id>`
    // has none.
    assert_eq!(
        asking(&graph, literal(&graph, "datapack")),
        vec!["existing", "existing", "name", "name"]
    );
}

/// 组件、方块实体和选择器后缀由客户端参数解析器补全。
/// The client argument parsers provide component, block data, and selector completions.
#[test]
fn suffix_argument_nodes_keep_client_suggestions() {
    let (graph, _) = mc_bamboo_game::test_commands();
    for node in graph.nodes() {
        if let NodeKind::Argument { kind, .. } = &node.kind
            && matches!(
                kind.parser_name(),
                "minecraft:block_state"
                    | "minecraft:block_predicate"
                    | "minecraft:item_stack"
                    | "minecraft:item_predicate"
                    | "minecraft:entity"
                    | "minecraft:slot_source"
            )
        {
            assert_eq!(node.suggestion, None, "{kind:?}");
        }
    }
}
