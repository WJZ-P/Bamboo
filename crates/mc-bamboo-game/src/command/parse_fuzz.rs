//! 命令解析和补全的随机输入测试：任何输入都不能让世界线程 panic。
//!
//! Random-input tests for command parsing and suggestions: no input may panic
//! the world thread.

use mc_bamboo_command::NodeKind;

use super::{commands, on_command, on_suggestion, tests::world_with};

/// 容易踩到边界的参数片段。
///
/// Argument fragments that tend to hit edge cases.
const FRAGMENTS: &[&str] = &[
    "",
    "@",
    "@e",
    "@e[",
    "@e[]",
    "@a[nbt=",
    "@e[nbt={",
    "@e[scores={",
    "@e[scores={a=",
    "@e[x=",
    "@e[type=",
    "@e[type=!",
    "@e[type=#",
    "@e[limit=",
    "@e[limit=0]",
    "@e[sort=",
    "@e[distance=..",
    "@e[level=1..",
    "@e[name=\"",
    "@e[name=!",
    "@e[tag=",
    "@e[team=!",
    "@e[advancements={",
    "@e[advancements={a={",
    "@e[predicate=",
    "@e[gamemode=!",
    "@s[",
    "@p[x=1,",
    "@e[x=1,y",
    "@x",
    "{",
    "{a",
    "{a:",
    "{a:[",
    "{a:[I;",
    "{a:1b,",
    "[",
    "[B;",
    "[L;1",
    "[a,",
    "\"",
    "'",
    "\"\\",
    "'\\u",
    "'\\x",
    "\"\\N{",
    "\"a\\\"",
    "~",
    "~ ",
    "~ ~",
    "~ ~ ~",
    "^",
    "^ ^",
    "^ ^ ^",
    "~1 ^",
    "1 ~ ^",
    "-",
    ".",
    "..",
    "1..",
    "..1",
    "1..2",
    "-1..-",
    "1.",
    "1e",
    "0x",
    "1b",
    "1.5f",
    "1 2",
    "1 2 3",
    "0 0",
    "2147483648",
    "-2147483649",
    "9999999999999999999",
    "NaN",
    "Infinity",
    "a",
    "a:",
    "a:b",
    ":",
    "a:b:c",
    "#",
    "#a",
    "#minecraft:",
    "minecraft:",
    "minecraft:stone",
    "stone[",
    "stone[a",
    "stone[a=",
    "stone[facing=north",
    "stone{",
    "stone[]{",
    "stone[a=b]{a:",
    "#logs[",
    "*",
    "*[",
    "*[count=",
    "stone[count~",
    "stone[!",
    "stone[a|",
    "1t",
    "1d",
    "1s",
    "1x",
    "-1t",
    "0.5d",
    "true",
    "false",
    "x",
    "xyz",
    "xx",
    "eyes",
    "feet",
    "container.",
    "container.0",
    "hotbar.9",
    "weapon.*",
    "armor.",
    "=",
    "<",
    "><",
    "+=",
    "%=",
    "list",
    "sidebar",
    "sidebar.team.",
    "red",
    "reset",
    "dummy",
    "minecraft.used:",
    "minecraft.used:minecraft.",
    "foo.bar[0]",
    "a[",
    "a[{",
    "a{",
    "a.\"",
    "{}",
    "[]",
    "\"\"",
    "''",
    "{\"text\":",
    "{text:\"a\",extra:[",
    "[\"\",{",
    "dust",
    "dust{",
    "block{block_state:",
    "item{item:",
    "é",
    "🙂",
    "a🙂",
    "@e[name=🙂",
    "{🙂:",
    "0",
    "1",
    "-0",
    "00",
    "+1",
    "1_0",
    "1__",
    "0b",
    "0b2",
    "1e400",
    "1.0E-400d",
    "bool(",
    "uuid(",
    "uuid(\"",
    "bool(1,",
    "{a:bool(",
    "sb",
    "ub",
    "1ub",
    "256ub",
    "-1ub",
];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

/// 沿命令树随机走一条路：字面量照写，参数换成随机片段，最后随机截断。
///
/// Walk a random path down the tree: literals verbatim, arguments replaced by a
/// random fragment, then truncate at a random point.
fn random_line(rng: &mut Rng, level: u8) -> String {
    let graph = &commands().graph;
    let mut node = graph.root();
    let mut line = String::new();
    for _ in 0..rng.below(12) + 1 {
        let current = graph.node(node);
        let target = current.redirect.unwrap_or(node);
        let children: Vec<usize> = graph
            .node(target)
            .children
            .iter()
            .copied()
            .filter(|&child| graph.can_use(child, level))
            .collect();
        if children.is_empty() {
            break;
        }
        let child = children[rng.below(children.len())];
        if !line.is_empty() {
            line.push(' ');
        }
        match &graph.node(child).kind {
            NodeKind::Literal(name) if rng.below(20) != 0 => line.push_str(name),
            _ => {
                for _ in 0..rng.below(3) + 1 {
                    line.push_str(FRAGMENTS[rng.below(FRAGMENTS.len())]);
                }
            }
        }
        node = child;
    }
    if rng.below(4) == 0 {
        let chars: Vec<char> = line.chars().collect();
        let keep = rng.below(chars.len() + 1);
        line = chars[..keep].iter().collect();
    }
    if rng.below(8) == 0 {
        line.push(' ');
    }
    line
}

fn panics(run: impl FnOnce() + std::panic::UnwindSafe) -> bool {
    std::panic::catch_unwind(run).is_err()
}

#[test]
fn parsing_and_suggesting_never_panic() {
    let graph = &commands().graph;
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut failed = Vec::new();
    for round in 0..8_000 {
        let level = if round % 3 == 0 { 0 } else { 4 };
        let line = random_line(&mut rng, level);
        let cursor = line.chars().count();
        let bad = panics(|| {
            let _ = graph.parse(&line, level);
        }) || panics(|| {
            graph.suggestions(&line, cursor, level, &["Kitten"]);
        }) || panics(|| {
            graph.signable_messages(&line, level);
        });
        if bad && !failed.contains(&line) {
            failed.push(line);
        }
    }
    failed.truncate(40);
    assert!(failed.is_empty(), "these lines panic: {failed:#?}");
}

/// 没有权限的玩家用得了的命令，连执行带补全都不能 panic。
///
/// Commands open to players without permissions must not panic when run or
/// completed either.
#[test]
fn unprivileged_commands_never_panic() {
    let mut rng = Rng(0x1234_5678_9ABC_DEF1);
    let mut failed = Vec::new();
    for _ in 0..300 {
        let line = random_line(&mut rng, 0);
        let bad = panics(|| {
            let (mut global, mut region, id) = world_with("Kitten", 0);
            on_command(&mut global, &mut region, id, &line, None);
            let snapshot = crate::datapack::suggestion_snapshot(&global);
            on_suggestion(
                &mut crate::command::CommandWorld::single(&mut region),
                id,
                1,
                &format!("/{line}"),
                snapshot,
            );
        });
        if bad && !failed.contains(&line) {
            failed.push(line);
        }
    }
    failed.truncate(40);
    assert!(failed.is_empty(), "these lines panic: {failed:#?}");
}

/// `run` 后面什么都没有：官方报「未知或不完整的命令」，不能 panic。
///
/// Nothing after `run`: vanilla reports an unknown or incomplete command; this
/// must not panic.
#[test]
fn execute_run_without_a_tail_is_a_parse_error() {
    let graph = &commands().graph;
    for line in [
        "execute run",
        "execute as @a run",
        "execute if entity @s run",
    ] {
        let failure = graph.parse(line, 4).expect_err(line);
        assert_eq!(failure.error.key, "command.unknown.command", "{line}");
    }
}

/// `run` 前面有非 ASCII 字符时，链尾命令要按字符位置切，不是按字节。
///
/// With non-ASCII text before `run`, the tail is cut by character position, not
/// by byte.
#[test]
fn the_run_tail_is_cut_by_characters() {
    let graph = &commands().graph;
    for name in ["小明", "é", "🙂🙂"] {
        let line = format!("execute as @a[name=\"{name}\"] run say 你好");
        let parsed = graph.parse(&line, 4).expect(&line);
        assert_eq!(parsed.run_command.as_deref(), Some("say 你好"), "{line}");
    }
}

/// 嵌到上限的 SNBT 和文本组件要在世界线程那么大的栈（默认 2 MiB）上解析、复制和释放；
/// 超过上限的是解析错误，不是栈溢出。
///
/// SNBT and text components nested to the limit must parse, clone and drop on a
/// stack the size of the world thread's (the 2 MiB default); past the limit it is
/// a parse error, not a stack overflow.
#[test]
fn deeply_nested_arguments_fit_the_world_thread_stack() {
    let run = || {
        let graph = &commands().graph;
        for depth in [511usize, 512, 513, 5000] {
            let lines = [
                format!(
                    "data merge entity @s {}1{}",
                    "{a:".repeat(depth),
                    "}".repeat(depth)
                ),
                format!(
                    "data merge entity @s {{a:{}{}}}",
                    "[".repeat(depth),
                    "]".repeat(depth)
                ),
                format!("tellraw @a {}\"x\"{}", "[".repeat(depth), "]".repeat(depth)),
                format!(
                    "tellraw @a {}\"x\"{}",
                    "{text:\"\",extra:[".repeat(depth),
                    "]}".repeat(depth)
                ),
                format!("say {}", "@e[nbt={a:".repeat(depth.min(20))),
                format!(
                    "give @s stone[custom_data={}1{}]",
                    "{a:".repeat(depth),
                    "}".repeat(depth)
                ),
            ];
            for line in &lines {
                let parsed = graph.parse(line, 4);
                let _ = parsed.clone();
                graph.suggestions(line, line.chars().count(), 4, &["Kitten"]);
            }
        }
    };
    // 世界线程一进门就绑上自己那个世界的一代；这里把测试线程的绑定（内置表）带过去。
    // 不绑的话第一次读标签就 panic，还会毒死半路初始化的 `LazyLock`，同进程里后面的用例
    // 跟着挂。
    // The world thread binds its world's generation at its entry; carry the test thread's
    // binding (the built-in tables) over. Unbound, the first tag read panics and poisons
    // whatever `LazyLock` was initialising, taking later tests in the process down with it.
    let world = mc_bamboo_data::world_data::carry();
    std::thread::Builder::new()
        .spawn(move || {
            let _bound = world.bind();
            run();
        })
        .expect("thread")
        .join()
        .expect("no panic");
}
