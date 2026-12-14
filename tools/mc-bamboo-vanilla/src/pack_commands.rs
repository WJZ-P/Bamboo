//! 带包世界里的名字参数：同一组命令在官方和 Bamboo 里各跑一遍，比较每条命令的反馈和它
//! 写回的两个分数。
//!
//! 命令里的谓词、战利品表按名字和内联两种写法都有；函数在编译时绑定名字（引用不到名字
//! 的那个函数加载不上）；进度的函数奖励以获奖玩家为来源跑同样的名字。包写成一个目录和
//! 一个归档各跑一遍。
//!
//! Named arguments in a world with a pack: the same commands run in official and in
//! Bamboo, and each command's feedback and the two scores it stored are compared.
//!
//! The commands use predicates and loot tables both by name and inline; functions bind
//! names when they compile (one referencing a missing name fails to load); and an
//! advancement's function reward runs the same names with the awarded player as its
//! source. The pack is written as a directory and as an archive, each run once.

use std::{fs, path::Path};

use mc_bamboo_datapack::PackConfig;
use serde_json::{Value, json};

const FILES: &[(&str, &str)] = &[
    (
        "pack.mcmeta",
        r#"{"pack":{"description":"Fixture","min_format":121,"max_format":121}}"#,
    ),
    (
        "data/test/predicate/yes.json",
        r#"{"type":"minecraft:all_of","terms":[]}"#,
    ),
    (
        "data/test/predicate/no.json",
        r#"{"type":"minecraft:inverted","term":"test:yes"}"#,
    ),
    (
        "data/test/predicate/both.json",
        r#"{"type":"minecraft:all_of","terms":["test:yes",{"type":"minecraft:inverted","term":"test:no"}]}"#,
    ),
    (
        "data/test/tags/predicate/group.json",
        r#"{"values":["test:no","test:yes"]}"#,
    ),
    (
        "data/test/predicate/tagged.json",
        r##"{"type":"minecraft:any_of","terms":"#test:group"}"##,
    ),
    ("data/test/context_int_provider/five.json", "5"),
    (
        "data/test/item_modifier/three.json",
        r#"{"type":"minecraft:set_count","count":3}"#,
    ),
    (
        "data/test/item_modifier/five.json",
        r#"{"type":"minecraft:set_count","count":"test:five"}"#,
    ),
    (
        "data/test/loot_table/gift.json",
        r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:stick","condition":"test:yes","modifier":"test:three"}]}]}"#,
    ),
    (
        "data/test/loot_table/none.json",
        r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:stick","condition":"test:no"}]}]}"#,
    ),
    (
        "data/test/function/count.mcfunction",
        "scoreboard players add #fn result 1\n\
         execute if predicate test:yes run scoreboard players add #fn result 10\n\
         execute if predicate test:no run scoreboard players add #fn result 100\n\
         execute unless predicate test:no run scoreboard players add #fn result 1000\n\
         execute if predicate {type:\"minecraft:inverted\",term:\"test:no\"} run scoreboard players add #fn result 10000\n\
         execute if predicate test:tagged run scoreboard players add #fn result 100000\n\
         return 7\n",
    ),
    (
        "data/test/function/broken.mcfunction",
        "execute if predicate test:absent run scoreboard players add #fn result 1\n",
    ),
    (
        "data/test/function/reward.mcfunction",
        "execute if predicate test:both run scoreboard players add #reward result 5\n\
         execute unless predicate test:no store result score #reward_loot result run loot spawn ~ ~ ~ loot test:gift\n",
    ),
    (
        "data/test/function/grant.mcfunction",
        "advancement grant @s only test:prize\n",
    ),
    (
        "data/test/function/revoke.mcfunction",
        "advancement revoke @s only test:prize\n",
    ),
    (
        "data/test/advancement/prize.json",
        r#"{"criteria":{"never":{"trigger":"minecraft:impossible"}},"rewards":{"function":"test:reward"}}"#,
    ),
    // 包加的画变种：命令里的 `painting/variant` 组件是 `RegistryCodecs.holder`，名字要查这
    // 一代的世界注册表才认。
    // A painting variant from the pack: the `painting/variant` component in a command is a
    // `RegistryCodecs.holder`, so its name only resolves against this generation's world
    // registries.
    (
        "data/test/painting_variant/custom.json",
        r#"{"width":3,"height":2,"asset_id":"test:custom"}"#,
    ),
];

fn commands() -> Vec<String> {
    let store = "execute store success score #success result store result score #result result";
    // 先把后面要读的三个分数置 0：置 0 的反馈走 multiple，数量是 0（官方只数值不是 0 的
    // 持有者）。
    // Zero the three scores read later first: setting 0 reports the multiple message with
    // a count of 0 (the official command only counts holders whose value is not 0).
    let mut list: Vec<String> = ["#fn", "#reward", "#reward_loot"]
        .iter()
        .map(|holder| format!("scoreboard players set {holder} result 0"))
        .collect();
    for condition in [
        "if predicate test:yes",
        "if predicate test:no",
        "unless predicate test:no",
        "if predicate test:both",
        "if predicate test:tagged",
        "if predicate test:absent",
        r#"if predicate {type:"minecraft:inverted",term:"test:no"}"#,
        r#"if predicate {type:"minecraft:inverted",term:"test:absent"}"#,
        "if predicate {chance:0.5}",
    ] {
        list.push(format!("{store} {condition}"));
    }
    list.push(format!("{store} run function test:count"));
    list.push("scoreboard players get #fn result".to_owned());
    list.push("function test:broken".to_owned());
    for table in [
        "test:gift",
        "test:none",
        "test:absent",
        r#"{pools:[{rolls:1,entries:[{type:"minecraft:item",name:"minecraft:stick",modifier:"test:five"}]}]}"#,
        r#"{pools:[{rolls:1,entries:[{type:"minecraft:item",name:"minecraft:stick",modifier:"test:absent"}]}]}"#,
    ] {
        list.push(format!("{store} run loot spawn 8 -60 8 loot {table}"));
    }
    // 进度命令放在函数里跑：函数里的命令不出反馈，这里只看奖励函数留下的分数。
    // The advancement commands run inside functions, whose commands give no feedback: only
    // the scores the reward function leaves are compared here.
    list.push(format!("{store} run function test:grant"));
    list.push("scoreboard players get #reward result".to_owned());
    list.push("scoreboard players get #reward_loot result".to_owned());
    // 已经完成的进度再发一次不给奖励；收回以后再发才给。
    // Granting a completed advancement again gives no reward; revoking it first does.
    list.push(format!("{store} run function test:grant"));
    list.push("scoreboard players get #reward result".to_owned());
    list.push(format!("{store} run function test:revoke"));
    list.push(format!("{store} run function test:grant"));
    list.push("scoreboard players get #reward result".to_owned());
    // 直接跑的进度命令：反馈带进度名和玩家名，失败的那几条也一样。这个进度没有显示信息，
    // 名字就是它的标识符。
    // The advancement commands run directly: their feedback carries the advancement name
    // and the player name, failures included. This advancement has no display info, so
    // its name is its identifier.
    for command in [
        "advancement grant @s only test:prize",
        "advancement revoke @s only test:prize",
        "advancement revoke @s only test:prize",
        "advancement grant @s only test:prize never",
        "advancement grant @s only test:prize never",
        "advancement grant @s only test:prize absent",
        "advancement revoke @s from test:prize",
        "advancement revoke @s from test:absent",
    ] {
        list.push(format!("{store} run {command}"));
    }
    list.push("scoreboard players get #reward result".to_owned());
    // 组件里按名字引用注册表：`painting/variant` 是 `RegistryFixedCodec`，名字查的是这一代的
    // 世界注册表，所以包加的 `test:custom` 要认、原版的名字还要照旧认，不认识的名字和内联
    // 写法两边报同一条解析错误。这里只用 `execute if items` 的写法：包世界的假场景跑不了
    // `item replace entity`，也跑不了真动物品栏的 `clear`（官方侧抛异常，报 `command.failed`）。
    // Registry references by name inside a component: `painting/variant` is a
    // `RegistryFixedCodec` resolved against this generation's world registries, so the
    // pack's `test:custom` has to resolve, a vanilla name still has to, and an unknown
    // name or an inline value has to fail the same way on both sides. Only the item
    // `execute if items` forms are used: the pack world's fake scene can run neither
    // `item replace entity` nor a `clear` that really takes items (vanilla throws there
    // and reports `command.failed`).
    for command in [
        r#"execute if items entity @s weapon.mainhand painting[painting/variant="test:custom"]"#,
        r#"execute if items entity @s weapon.mainhand painting[painting/variant="minecraft:kebab"]"#,
        r#"execute if items entity @s weapon.mainhand painting[painting/variant="test:absent"]"#,
        r#"execute if items entity @s weapon.mainhand painting[painting/variant={width:1,height:1,asset_id:"test:inline"}]"#,
    ] {
        list.push(format!("{store} run {command}"));
    }
    list
}

pub(super) fn run(java: &str) -> Result<(), String> {
    run_pack(java, FILES, &commands())
}

/// 把 `files` 写成一个目录包和一个归档包，在两种包的世界里各跑一遍 `commands`，比较每条
/// 命令的反馈和写回的两个分数。命令表里的 `@tick` 让世界过一刻。
///
/// Write `files` as a directory pack and an archive pack, run `commands` in a world with
/// each, and compare every command's feedback and the two scores it stored. An `@tick` in
/// the list advances the world by one tick.
pub(super) fn run_pack(
    java: &str,
    files: &[(&str, &str)],
    commands: &[String],
) -> Result<(), String> {
    let root = super::workspace_root()
        .join("target/vanilla")
        .join(format!("pack-commands-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).map_err(|e| e.to_string())?;
    let result = compare(java, &root, files, commands);
    fs::remove_dir_all(root).map_err(|e| e.to_string())?;
    result
}

fn compare(
    java: &str,
    root: &Path,
    files: &[(&str, &str)],
    commands: &[String],
) -> Result<(), String> {
    let entries: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(path, text)| (*path, text.as_bytes()))
        .collect();
    super::pack_menu::write_pack(root, "named", &entries)?;
    let packs = ["file/named", "file/named.zip"];
    let output =
        super::official_program(java, "tools/mc-bamboo-vanilla/java/PackCommandsOracle.java")?
            .arg(root)
            .arg(serde_json::to_string(commands).map_err(|e| e.to_string())?)
            .args(packs)
            .output()
            .map_err(|e| format!("cannot run java: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    if std::env::var_os("PACK_COMMANDS_DEBUG").is_some() {
        eprintln!("{}", String::from_utf8_lossy(&output.stderr));
    }
    let lines: Vec<&str> = std::str::from_utf8(&output.stdout)
        .map_err(|e| e.to_string())?
        .lines()
        .collect();
    if lines.len() != packs.len() {
        return Err(format!("official reported {} packs", lines.len()));
    }
    let mut differences = 0;
    for (pack, line) in packs.iter().zip(lines) {
        let official: Vec<Value> = serde_json::from_str(line).map_err(|e| e.to_string())?;
        let config = PackConfig {
            enabled: vec!["vanilla".into(), (*pack).to_owned()],
            disabled: packs
                .iter()
                .filter(|name| name != &pack)
                .map(|name| (*name).to_owned())
                .collect(),
        };
        let ours = mc_bamboo_game::command::replay_pack_commands(root, &config, commands)
            .map_err(|e| e.to_string())?;
        if ours.len() != official.len() || ours.len() != commands.len() {
            return Err(format!("{pack}: command counts differ"));
        }
        let mut differing = 0;
        for ((command, row), expected) in commands.iter().zip(&ours).zip(&official) {
            let got = json!([row.feedback, row.scores]);
            if std::env::var_os("PACK_COMMANDS_DEBUG").is_some() {
                eprintln!("{pack}: {command}\n    {expected}");
            }
            if &got != expected {
                differing += 1;
                println!("  {pack}: {command}\n    official {expected}\n    bamboo   {got}");
            }
        }
        println!(
            "{pack}: {} commands, {differing} differences",
            commands.len()
        );
        differences += differing;
    }
    if differences == 0 {
        Ok(())
    } else {
        Err(format!("{differences} commands differ"))
    }
}
