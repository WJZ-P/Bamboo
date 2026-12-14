//! 函数执行的进程内对拍：同一个数据包里的一组函数，官方和 Bamboo 各跑一遍，比较每一步的
//! 反馈（含发给玩家的系统消息）和写回的两个分数，其余分数和命令存储用后面的读取命令比。
//!
//! 覆盖宏函数（`$` 行；参数来自内联复合标签、命令存储、实体和方块，以及各种标签类型的
//! 文本化）、`/return`（`return <值>`、`return fail`、`return run`）、函数标签、
//! `execute if|unless function`、`execute … run function` 的返回值和 `store`、递归碰到
//! `max_command_sequence_length` 截断、`/schedule`（替换、追加、标签、清除）和
//! `#minecraft:load` / `#minecraft:tick`。命令表里的 `@tick` 让世界过一刻：先跑函数阶段，
//! 再把游戏时间加一、跑到期的计划事件（官方 `tickChildren` 和 `ServerLevel.tickTime`）。
//!
//! In-process comparison of function execution: the same functions of one pack run in
//! vanilla and in Bamboo, comparing each step's feedback (system messages to players
//! included) and the two scores it stored; other scores and command storage are compared
//! through later read commands.
//!
//! Covers macro functions (`$` lines; arguments from an inline compound, command storage,
//! an entity and a block, and how each tag type turns into text), `/return` (`return
//! <value>`, `return fail`, `return run`), function tags, `execute if|unless function`, the
//! return value and `store` of `execute … run function`, recursion cut off by
//! `max_command_sequence_length`, `/schedule` (replace, append, tags, clear) and
//! `#minecraft:load` / `#minecraft:tick`. An `@tick` in the list advances the world by one
//! tick: the function phase first, then the game time plus one and the due scheduled events
//! (vanilla `tickChildren` and `ServerLevel.tickTime`).

const FILES: &[(&str, &str)] = &[
    (
        "pack.mcmeta",
        r#"{"pack":{"description":"Functions","min_format":121,"max_format":121}}"#,
    ),
    (
        "data/fn/function/add.mcfunction",
        "scoreboard players add #calls result 1\n",
    ),
    (
        "data/fn/function/bump_m.mcfunction",
        "$scoreboard players add #seen result $(n)\n\
         data modify storage fn:ms n set value 5\n\
         return run scoreboard players get #seen result\n",
    ),
    (
        "data/fn/function/ret5.mcfunction",
        "scoreboard players add #calls result 1\n\
         return 5\n\
         scoreboard players add #calls result 100\n",
    ),
    (
        "data/fn/function/ret_fail.mcfunction",
        "scoreboard players add #calls result 1\n\
         return fail\n",
    ),
    (
        "data/fn/function/ret_run.mcfunction",
        "return run scoreboard players get #calls result\n",
    ),
    (
        "data/fn/function/ret_run_fail.mcfunction",
        "return run execute if entity @e[type=minecraft:pig]\n",
    ),
    (
        "data/fn/function/ret_run_function.mcfunction",
        "return run function fn:ret5\n",
    ),
    (
        "data/fn/function/silent.mcfunction",
        "scoreboard players add #calls result 1\n",
    ),
    (
        "data/fn/function/nested.mcfunction",
        "function fn:ret5\n\
         scoreboard players add #after result 1\n\
         return 2\n",
    ),
    (
        "data/fn/function/early.mcfunction",
        "execute if score #calls result matches 3.. run return 9\n\
         return 1\n",
    ),
    (
        "data/fn/function/fork.mcfunction",
        "execute as @a run return run scoreboard players add #fork result 1\n\
         return 4\n",
    ),
    (
        "data/fn/function/macro.mcfunction",
        "$scoreboard players set #m result $(v)\n\
         $tellraw @a \"$(s)\"\n",
    ),
    (
        "data/fn/function/macro_store.mcfunction",
        "$data modify storage fn:out value set value $(c)\n",
    ),
    (
        "data/fn/function/macro_mixed.mcfunction",
        "scoreboard players add #calls result 1\n\
         $return $(v)\n",
    ),
    (
        "data/fn/function/macro_quoted.mcfunction",
        "$data modify storage fn:out value set value \"$(c)\"\n",
    ),
    (
        "data/fn/function/macro_text.mcfunction",
        "$data modify storage fn:out text set value \"$(color)\"\n",
    ),
    (
        "data/fn/function/rec.mcfunction",
        "scoreboard players add #depth result 1\n\
         function fn:rec\n",
    ),
    (
        "data/fn/function/load.mcfunction",
        "scoreboard players add #load result 1\n",
    ),
    (
        "data/fn/function/tick.mcfunction",
        "scoreboard players add #tick result 1\n",
    ),
    (
        "data/fn/function/sched.mcfunction",
        "scoreboard players add #sched result 1\n",
    ),
    (
        "data/fn/function/sched_more.mcfunction",
        "scoreboard players add #sched result 10\n\
         schedule function fn:sched 1t append\n",
    ),
    (
        "data/fn/tags/function/group.json",
        r#"{"values":["fn:ret5","fn:add","fn:ret_fail"]}"#,
    ),
    (
        "data/fn/tags/function/plain.json",
        r#"{"values":["fn:add","fn:silent"]}"#,
    ),
    (
        "data/minecraft/tags/function/load.json",
        r#"{"values":["fn:load"]}"#,
    ),
    (
        "data/minecraft/tags/function/tick.json",
        r#"{"values":["fn:tick"]}"#,
    ),
];

fn commands() -> Vec<String> {
    let store = "execute store success score #success result store result score #result result";
    let mut list: Vec<String> = [
        "#calls", "#after", "#m", "#depth", "#fork", "#load", "#tick", "#sched",
    ]
    .iter()
    .map(|holder| format!("scoreboard players set {holder} result 0"))
    .collect();
    let get = |holder: &str| format!("scoreboard players get {holder} result");

    // 普通函数、返回值和 `return`。
    // Plain functions, return values and `return`.
    for function in [
        "fn:add",
        "fn:ret5",
        "fn:ret_fail",
        "fn:ret_run",
        "fn:ret_run_fail",
        "fn:ret_run_function",
        "fn:silent",
        "fn:nested",
        "fn:early",
        "fn:fork",
        "#fn:group",
        "#fn:plain",
        "fn:absent",
        "#fn:absent",
    ] {
        list.push(format!("function {function}"));
        list.push(format!("{store} run function {function}"));
    }
    list.push(get("#calls"));
    list.push(get("#after"));
    list.push(get("#fork"));
    for command in [
        "execute if function fn:ret5 run scoreboard players add #calls result 1000",
        "execute if function fn:silent run scoreboard players add #calls result 1000",
        "execute unless function fn:ret_fail run scoreboard players add #calls result 1000",
        "execute if function #fn:plain run scoreboard players add #calls result 1000",
        "execute as @a run function fn:ret5",
    ] {
        list.push(command.to_owned());
        list.push(format!("{store} run {command}"));
    }
    list.push(get("#calls"));
    list.push("return 3".to_owned());
    list.push(format!("{store} run return 3"));
    list.push(format!("{store} run return fail"));

    // 宏函数：内联参数、缺参数、参数拼出来的命令坏了、各种标签类型的文本化。
    // Macros: inline arguments, missing arguments, a broken substituted command, and how
    // each tag type turns into text.
    for arguments in [
        r#"{v:7,s:"hi"}"#,
        r#"{v:8b,s:'it''s'}"#,
        "",
        "{v:7}",
        r#"{v:"1 + 2",s:"a"}"#,
        r#"{v:2147483647,s:"max",extra:1}"#,
    ] {
        list.push(
            format!("function fn:macro {arguments}")
                .trim_end()
                .to_owned(),
        );
        list.push(get("#m"));
    }
    list.push(format!(r#"{store} run function fn:macro {{v:9,s:"x"}}"#));
    for value in [
        "{a:1b,b:[1,2],c:\"q\"}",
        "1.5d",
        "1.5f",
        "3b",
        "-7s",
        "\"text\"",
        "'\"quoted\"'",
        "[I;1,2]",
        "[B;1b]",
        "[L;5L]",
        "[]",
        "{}",
        "0.1f",
    ] {
        list.push(format!("function fn:macro_store {{c:{value}}}"));
        list.push("data get storage fn:out value".to_owned());
    }
    // 长整数和大浮点数文本化后不是合法的整数 SNBT，放进引号里看文本本身。
    // A long and a large double do not print as valid integer SNBT: quote them to compare
    // the text itself.
    for value in [
        "2147483648L",
        "1.0E10d",
        "1.0E-5f",
        "-0.0d",
        "123456789.125d",
    ] {
        list.push(format!("function fn:macro_quoted {{c:{value}}}"));
        list.push("data get storage fn:out value".to_owned());
    }
    list.push("function fn:macro_mixed {v:6}".to_owned());
    list.push(format!("{store} run function fn:macro_mixed {{v:6}}"));
    list.push(format!("{store} run function fn:macro_mixed {{v:fail}}"));
    // 参数来自命令存储、实体和方块。
    // Arguments from command storage, an entity and a block.
    for command in [
        r#"data modify storage fn:in args set value {v:12,s:"from storage"}"#,
        "function fn:macro with storage fn:in args",
        "function fn:macro with storage fn:in",
        "function fn:macro with storage fn:in absent",
        "function fn:macro with storage fn:in args.v",
        "function fn:macro with storage fn:nothing",
        r#"summon minecraft:marker 8 -60 8 {data:{v:21,s:"from entity"}}"#,
        "function fn:macro with entity @e[type=minecraft:marker,limit=1] data",
        "function fn:macro with entity @e[type=minecraft:marker,limit=1]",
        "setblock 9 -60 9 minecraft:oak_sign",
        "function fn:macro_text with block 9 -60 9 front_text",
        "data get storage fn:out text",
        "function fn:macro with block 9 -60 8",
    ] {
        list.push(command.to_owned());
    }
    list.push(get("#m"));

    // 递归碰到命令序列长度上限。
    // Recursion cut off by the command sequence length limit.
    list.push("gamerule max_command_sequence_length 50".to_owned());
    list.push("function fn:rec".to_owned());
    list.push(get("#depth"));
    list.push("scoreboard players set #depth result 0".to_owned());
    list.push(format!("{store} run function fn:rec"));
    list.push(get("#depth"));
    list.push("gamerule max_command_sequence_length 65536".to_owned());

    // 计划函数和 `#load` / `#tick`。
    // Scheduled functions and `#load` / `#tick`.
    for command in [
        "schedule function fn:sched 2t",
        "schedule function fn:sched 2t",
        "schedule function fn:sched 3t append",
        "schedule function #fn:plain 1t",
        "schedule function fn:absent 1t",
        "schedule function fn:sched 0t",
        "schedule clear fn:sched",
        "schedule clear fn:nothing",
        "schedule function fn:sched 2t",
        "schedule function fn:sched_more 1t",
    ] {
        list.push(command.to_owned());
    }
    for _ in 0..4 {
        list.push("@tick".to_owned());
        list.push(get("#sched"));
        list.push(get("#calls"));
    }
    list.push(get("#load"));
    list.push(get("#tick"));
    list.push(format!("{store} run schedule function fn:sched 5s"));
    list.push(format!("{store} run schedule function #fn:plain 1d append"));
    list.push(format!("{store} run schedule clear #fn:plain"));
    list.push(format!("{store} run schedule clear fn:sched"));
    list.push("@tick".to_owned());
    list.push(get("#tick"));
    list.push(get("#load"));

    // 多个来源跑带参数的函数：参数什么时候读（函数体会改参数来源）。
    // Several sources running a function with arguments: when the arguments are read (the
    // body changes where they come from).
    list.push("summon minecraft:marker 8 -60 10 {Tags:[\"two\"]}".to_owned());
    list.push("summon minecraft:marker 8 -60 11 {Tags:[\"two\"]}".to_owned());
    for run in [
        "execute as @e[type=minecraft:marker,tag=two] store result score @s result run function fn:bump_m with storage fn:ms",
        "execute as @e[type=minecraft:marker,tag=two] run function fn:bump_m with storage fn:ms",
        "execute as @e[type=minecraft:marker,tag=two] store success score @s result run function fn:bump_m with storage fn:ms",
    ] {
        list.push("data modify storage fn:ms n set value 1".to_owned());
        list.push("scoreboard players set #seen result 0".to_owned());
        list.push(run.to_owned());
        list.push(get("#seen"));
        list.push("execute as @e[type=minecraft:marker,tag=two] run scoreboard players operation #sum result += @s result".to_owned());
        list.push(get("#sum"));
    }
    list
}

pub(super) fn run(java: &str) -> Result<(), String> {
    super::pack_commands::run_pack(java, FILES, &commands())
}
