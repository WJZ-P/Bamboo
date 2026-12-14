//! `execute-oracle`：整条 `/execute` 命令的副作用和反馈对拍。
//!
//! Java 侧 `ExecuteOracle.java` 在假世界里用官方 `Commands.performCommand`
//! 跑固定脚本，输出每条命令以后的方块、计分板和「翻译键 + 参数 + 子组件」。
//! 展开的反馈；Rust 侧用 `mc-bamboo-game::replay_execute` 在同样的小世界里重放并逐项比较。
//! `--break-self-test` 改坏一项副作用；`--break-group NAME` 按类别改坏一个字段。
//! 命令方块的逐刻对拍也在这里（`command_block_oracle`），`--command-blocks-only` 只跑那一段。
//!
//! `execute-oracle`: compare whole `/execute` commands by side effects and
//! feedback. `--break-self-test` deliberately corrupts one effect.

use std::process::Command;

use serde_json::Value as Json;

const USAGE: &str = "usage: execute-oracle <java> [--show N] [--break-self-test] [--break-group NAME] [--command-blocks-only | --dialogs-only | --give-clear-only]";

/// 一类改坏确认：名字、命中这类场景的判定、要改坏的字段下标。
type BreakGroup = (&'static str, fn(&str) -> bool, usize);

/// 每类改坏确认：把这一类的一个字段按位翻转，确认对拍会失败。
const BREAK_GROUPS: &[BreakGroup] = &[
    ("run", |line| line.contains("run setblock"), 0),
    (
        "conditions",
        |line| line.contains(" if ") || line.contains(" unless "),
        4,
    ),
    ("as", |line| line.contains(" as "), 0),
    (
        "at",
        |line| line.contains(" at ") || line.contains(" at @s"),
        1,
    ),
    ("positioned", |line| line.contains(" positioned "), 0),
    ("rotated", |line| line.contains(" rotated "), 0),
    ("facing", |line| line.contains(" facing "), 0),
    ("align", |line| line.contains(" align "), 0),
    ("anchored", |line| line.contains(" anchored "), 0),
    ("blocks", |line| line.contains(" blocks "), 0),
    ("store", |line| line.contains(" store "), 3),
    // `/effect` 的改坏组：反馈哈希（5）、效果状态哈希（6）。
    ("effect_feedback", |line| line.starts_with("effect "), 5),
    ("effect_state", |line| line.starts_with("effect give"), 6),
    (
        "effect_clear_state",
        |line| line.contains("effect clear"),
        6,
    ),
    // 条件写在链尾：反馈哈希（5）。
    // Conditions at the tail: the feedback hash (5).
    (
        "tail",
        |line| line.starts_with("execute ") && !line.contains(" run "),
        5,
    ),
    // `if predicate` 和 `if biome|dimension|loaded`：链尾方块有没有放下（0）。
    // `if predicate` and `if biome|dimension|loaded`: whether the tail block landed (0).
    (
        "predicate",
        |line| line.contains(" predicate ") && line.contains(" run "),
        0,
    ),
    // 这次加的命令：反馈哈希（5）；`/spreadplayers` 的落点经计分板（3）。
    // The commands added here: the feedback hash (5); `/spreadplayers` landings through
    // the scoreboard (3).
    ("tag", |line| line.contains("tag @"), 5),
    ("attribute", |line| line.contains("attribute @"), 5),
    ("rotate", |line| line.starts_with("rotate "), 5),
    ("roll", |line| line.contains("random roll "), 5),
    (
        "packs",
        |line| {
            line.contains("datapack ")
                || line.ends_with("run reload")
                || line.ends_with(";; reload")
        },
        6,
    ),
    ("structure_tag", |line| line.contains("structures:\"#"), 5),
    ("save", |line| line.contains("save-all"), 6),
    ("version", |line| line.ends_with("run version"), 5),
    ("recipe", |line| line.contains("recipe "), 5),
    ("spreadplayers", |line| line.contains("spreadplayers "), 5),
    ("test", |line| line.contains("test r"), 5),
    (
        "spread_landing",
        |line| line.contains("spreadplayers ") && line.contains("#total"),
        3,
    ),
    (
        "world_conditions",
        |line| {
            [" biome ", " dimension ", " loaded "]
                .iter()
                .any(|word| line.contains(word))
                && line.contains(" run ")
        },
        0,
    ),
];

/// Java 和 Rust 都按这个脚本跑；每条命令从同一份干净场景开始。
const SCENARIOS: &[&str] = &[
    "compute default integer minecraft:brewing/uses_default",
    "compute default float minecraft:cooking/fast_speed_multiplier",
    "compute default float {type:\"constant\",value:-1.25f}",
    "execute store result score #total result run compute block 4 -60 6 float {type:\"constant\",value:1.5f} 4",
    "compute entity @e[type=cow,limit=1] integer {type:\"constant\",value:7}",
    "compute default integer {type:\"div\",left:5,right:0}",
    "compute default integer minecraft:missing",
    "execute positioned 4 -60 6 run setblock 4 -60 6 stone",
    "execute if block 4 -60 6 stone run setblock 4 -60 6 stone",
    "execute unless block 4 -60 6 stone run setblock 4 -60 6 stone",
    "execute if block 2 -60 2 stone run setblock 4 -60 6 stone",
    "execute unless block 2 -60 2 stone run setblock 4 -60 6 stone",
    "execute if entity @e[type=cow] run setblock 4 -60 6 stone",
    "execute unless entity @e[type=cow] run setblock 4 -60 6 stone",
    "execute unless entity @e[type=slime] run setblock 4 -60 6 stone",
    "execute as @e[type=cow] at @s run setblock ~ ~ ~ stone",
    "execute at @e[type=cow] run setblock ~ ~ ~ stone",
    "execute as @e[type=cow,sort=nearest,limit=2] at @s run setblock ~ ~ ~ stone",
    "execute as @e[type=cow,sort=nearest,limit=1] at @s run setblock 4 -60 6 stone",
    "execute as @e[type=cow,sort=furthest,limit=1] at @s run setblock 4 -60 6 stone",
    "execute as @s at @s run setblock 4 -60 6 stone",
    "execute positioned 2 -60 2 run setblock ~ ~ ~ stone",
    "execute positioned as @e[type=cow,limit=1,sort=nearest] run setblock 4 -60 6 stone",
    "execute rotated 90 0 run setblock 4 -60 6 stone",
    "execute rotated as @s run setblock 4 -60 6 stone",
    "execute facing 4 -60 6 run setblock 4 -60 6 stone",
    "execute facing entity @e[type=cow,limit=1,sort=nearest] eyes run setblock 4 -60 6 stone",
    "execute facing entity @e[type=cow,limit=1,sort=nearest] feet run setblock 4 -60 6 stone",
    "execute align xyz run setblock 4 -60 6 stone",
    "execute anchored eyes run setblock 4 -60 6 stone",
    "execute anchored feet run setblock 4 -60 6 stone",
    "execute if blocks 2 -60 2 2 -60 2 6 -60 6 all run setblock 4 -60 6 stone",
    "execute unless blocks 2 -60 2 2 -60 2 6 -60 6 masked run setblock 4 -60 6 stone",
    "execute store result score #total result run setblock 4 -60 6 stone",
    "execute store success score #total result run setblock 4 -60 6 stone",
    // `/trigger` 的真实返回值给 `execute store result`。
    // The real `/trigger` return value flows into `execute store result`.
    "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; execute store result score #total result run trigger t add 5",
    "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; execute store result score #total result run trigger t set -7",
    "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; execute store result score #total result run trigger t",
    // `store` 在分叉前后的回调次数、失败分支写 0、数据类型和倍数、`/data get` 的返回值。
    // `store` callbacks before and after a fork, 0 from failing branches, data type and scale, `/data get` results.
    "execute store success score #total result as @e[type=cow] run setblock 4 -60 6 stone",
    "execute store result score #total result as @e[type=cow] run setblock 4 -60 6 stone",
    "execute as @e[type=cow] store success score @s result run setblock 4 -60 6 stone ;; execute as @e[type=cow,scores={result=0}] run scoreboard players add #total result 1",
    "execute as @e[type=cow] at @s store result score @s result run setblock ~ ~ ~ stone ;; execute as @e[type=cow,scores={result=1}] run scoreboard players add #total result 1",
    "execute store success score #total result store result score @s result as @e[type=cow] run setblock 4 -60 6 stone",
    // `run execute` 接着同一条链：内层每个分支回调外层 `store`，零个分支不回调。
    // `run execute` continues the chain: each inner branch calls the outer `store`, none means no call.
    "execute store success score #total result run execute as @e[type=cow] run setblock 4 -60 6 stone",
    "execute store result score #total result run execute as @e[type=zombie] run setblock 4 -60 6 stone",
    "execute store result score #total result run execute if entity @e[type=cow]",
    "execute as @e[type=cow] store success score @s result run execute at @s run setblock ~ ~ ~ stone ;; execute as @e[type=cow,scores={result=1}] run scoreboard players add #total result 1",
    "execute store success score #total result unless entity @e[type=cow] run setblock 4 -60 6 stone",
    "execute store result storage minecraft:t v double 0.5 run setblock 4 -60 6 stone ;; execute store result score #total result run data get storage minecraft:t v 10",
    "execute store result storage minecraft:t v byte 300 run setblock 4 -60 6 stone ;; execute store result score #total result run data get storage minecraft:t v",
    "data merge storage minecraft:t {s:\"ab\",l:[1,2,3]} ;; execute store result score #total result run data get storage minecraft:t l",
    "data merge storage minecraft:t {s:\"ab\",l:[1,2,3]} ;; execute store result score #total result run data get storage minecraft:t s",
    "execute store result score #total nope run setblock 4 -60 6 stone",
    "execute store result score #total result if entity @e[type=cow]",
    "execute store success score #total result unless entity @e[type=cow]",
    "execute store result score #total result if blocks 2 -60 2 3 -60 3 8 -60 8 all",
    // 乘客谓词：假世界里没有乘客，两边都判假。
    // Passenger predicate: the fake world has no passengers, so both sides test false.
    "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{passenger:{entity_type:\"minecraft:pig\"}}} run setblock ~ ~ ~ stone",
    "execute as @e[type=cow] at @s store success score #total result run setblock ~ ~ ~ stone",
    "execute as @e[type=cow] at @s store result score #total result run setblock ~ ~ ~ stone",
    "execute if score #total result matches 0 run setblock 4 -60 6 stone",
    "execute unless score #total result matches 0 run setblock 4 -60 6 stone",
    "execute if score #total result = #total result run setblock 4 -60 6 stone",
    "execute if block 4 -60 6 stone store success score #total result run setblock 4 -60 6 stone",
    "execute unless block 4 -60 6 stone store result score #total result run setblock 4 -60 6 stone",
    "data merge storage minecraft:test {Value:7}",
    "data get storage minecraft:test Value",
    "data remove storage minecraft:test Value",
    "data modify storage minecraft:test Other set value 3",
    "execute if data storage minecraft:test Value run setblock 4 -60 6 stone",
    "execute unless data storage minecraft:test Missing run setblock 4 -60 6 stone",
    "execute store result storage minecraft:test Value int 1 run setblock 4 -60 6 stone",
    // `/effect give|clear` 的副作用与反馈
    "effect give @s minecraft:speed 30 1",
    "effect give @s minecraft:speed infinite 2",
    "effect give @s minecraft:speed 1000000 255",
    "effect give @s minecraft:speed 3 0 true",
    "effect give @e[type=cow] minecraft:regeneration 12 1",
    "effect give @s minecraft:instant_health 5 2",
    "effect clear @s",
    "effect clear @s minecraft:speed",
    "effect clear @e[type=cow]",
    "effect give @s minecraft:speed 30 1 ;; effect clear @s minecraft:haste",
    "effect give @s minecraft:speed 30 1 ;; effect clear @s",
    "effect give @s minecraft:speed 30 1 ;; effect clear @s minecraft:speed",
    "effect give @e[type=item] minecraft:speed 10",
    // 条件写在链尾：官方走条件节点自己的 executes
    "execute if block 4 -60 6 air",
    "execute unless block 4 -60 6 air",
    "execute if entity @e[type=cow]",
    "execute unless entity @e[type=cow]",
    "execute unless entity @e[type=slime]",
    "execute if blocks 2 -60 2 2 -60 2 6 -60 6 all",
    "execute unless blocks 2 -60 2 2 -60 2 6 -60 6 masked",
    "execute if score #total result matches 0",
    "execute unless score #total result matches 0",
    "execute as @e[type=cow] if entity @s",
    // biome / dimension / loaded / stopwatch
    "execute if biome 4 -60 6 minecraft:plains run setblock 4 -60 6 stone",
    "execute unless biome 4 -60 6 minecraft:plains run setblock 4 -60 6 stone",
    "execute if biome 4 -60 6 minecraft:desert run setblock 4 -60 6 stone",
    "execute if biome 4 -60 6 #minecraft:is_overworld run setblock 4 -60 6 stone",
    "execute if biome 4 -60 6 #minecraft:is_nether run setblock 4 -60 6 stone",
    "execute unless biome 4 -60 6 #minecraft:is_nether run setblock 4 -60 6 stone",
    "execute if biome 4 -60 6 minecraft:plains",
    "execute if biome 4 -60 6 minecraft:desert",
    "execute if dimension minecraft:overworld run setblock 4 -60 6 stone",
    "execute unless dimension minecraft:overworld run setblock 4 -60 6 stone",
    "execute if dimension minecraft:nope run setblock 4 -60 6 stone",
    "execute if dimension minecraft:overworld",
    "execute if loaded 4 -60 6 run setblock 4 -60 6 stone",
    "execute unless loaded 4 -60 6 run setblock 4 -60 6 stone",
    "execute if loaded 4 -60 6",
    "execute if stopwatch minecraft:nope 0.. run setblock 4 -60 6 stone",
    "execute if dimension minecraft:nope",
    "execute if stopwatch minecraft:nope 0..",
    // `/stopwatch` 和真实秒表上的 `if stopwatch`（不比读数，只比范围两端）。
    // `/stopwatch` and `if stopwatch` on a real stopwatch (ranges only, no readings).
    "stopwatch create minecraft:w ;; execute if stopwatch minecraft:w 0.. run setblock 4 -60 6 stone",
    "stopwatch create w ;; execute if stopwatch w ..-1 run setblock 4 -60 6 stone",
    "stopwatch create w ;; execute unless stopwatch w ..-0.5 run setblock 4 -60 6 stone",
    "stopwatch create w ;; execute if stopwatch w 0..1000",
    "stopwatch create w ;; execute if stopwatch w 5..1",
    "stopwatch create w ;; stopwatch create minecraft:w",
    "stopwatch create w ;; stopwatch remove w ;; execute if stopwatch w 0..",
    "stopwatch create w ;; execute store result score #total result run stopwatch restart w",
    "stopwatch restart nope",
    "stopwatch remove nope",
    "stopwatch query nope 2",
    "execute as @e[type=cow] run setblock 4 -60 6 stone",
    "execute as @e[type=cow] if dimension minecraft:nope run setblock 4 -60 6 stone",
    "execute as @e[type=cow] unless entity @s",
    // if predicate：引用、实体类型、效果、NBT、队伍、闪电、玩家
    "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{}} run setblock 4 -60 6 stone",
    "execute unless predicate {type:\"entity_properties\",entity:\"this\",predicate:{}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{}}",
    "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/lightning\":{}}}",
    "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{team:\"red\"}}",
    "execute unless predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{}}}}",
    "execute if predicate {type:\"entity_scores\",entity:\"this\",scores:{result:{min:-9}}}",
    "execute if predicate {type:\"location_check\",predicate:{fluid:{fluids:\"#minecraft:water\"}}}",
    "execute if predicate {type:\"location_check\",predicate:{biomes:\"#minecraft:is_nether\"}}",
    "execute unless predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{gamemode:[\"survival\"]}}}",
    "execute if predicate {type:entity_properties,entity:this,predicate:{'type_specific/player':{level:{min:0b,max:1b}},flags:{is_sneaking:0b}}} run setblock 4 -60 6 stone",
    "execute if predicate {type:int_value_check,value:1b,test:{min:1b}} run setblock 4 -60 6 stone",
    "execute unless predicate {type:float_value_check,value:0b,test:1b} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"minecraft:entity_type\":\"minecraft:player\"}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{entity_type:\"cow\"}} run setblock 4 -60 6 stone",
    "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{entity_type:\"cow\"}} run setblock ~ ~ ~ stone",
    "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{entity_type:\"#minecraft:undead\"}} run setblock ~ ~ ~ stone",
    "effect give @e[type=cow,sort=nearest,limit=1] minecraft:speed 30 1 ;; execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{}}}} run setblock ~ ~ ~ stone",
    "effect give @e[type=cow,sort=nearest,limit=1] minecraft:speed 30 1 ;; execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{amplifier:1}}}} run setblock ~ ~ ~ stone",
    "effect give @e[type=cow,sort=nearest,limit=1] minecraft:speed 30 1 ;; execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{amplifier:{min:2}}}}} run setblock ~ ~ ~ stone",
    "effect give @e[type=cow,sort=nearest,limit=1] minecraft:speed 30 1 ;; execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{duration:{min:100},ambient:false,visible:true}}}} run setblock ~ ~ ~ stone",
    "effect give @e[type=cow,sort=nearest,limit=1] minecraft:speed 30 1 ;; execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{duration:{max:100}}}}} run setblock ~ ~ ~ stone",
    "effect give @e[type=cow,sort=nearest,limit=1] minecraft:speed 30 1 ;; execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{},\"minecraft:haste\":{}}}} run setblock ~ ~ ~ stone",
    "effect give @e[type=cow,sort=nearest,limit=1] minecraft:speed 30 1 ;; execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{}}} run setblock ~ ~ ~ stone",
    "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{}}}} run setblock 4 -60 6 stone",
    "effect give @s minecraft:speed 30 0 true ;; execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{speed:{visible:false}}}} run setblock 4 -60 6 stone",
    "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{nbt:\"{Health:10.0f}\"}} run setblock ~ ~ ~ stone",
    "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{nbt:{Health:10.0f}}} run setblock ~ ~ ~ stone",
    "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{nbt:\"{Health:10}\"}} run setblock ~ ~ ~ stone",
    "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{nbt:\"{Health:11.0f}\"}} run setblock ~ ~ ~ stone",
    "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{nbt:\"{}\"}} run setblock ~ ~ ~ stone",
    "team add red ;; team join red @s ;; execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{team:\"red\"}} run setblock 4 -60 6 stone",
    "team add red ;; team join red @s ;; execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{team:\"blue\"}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{team:\"red\"}} run setblock 4 -60 6 stone",
    "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/lightning\":{}}} run setblock ~ ~ ~ stone",
    "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"minecraft:type_specific/player\":{}}} run setblock ~ ~ ~ stone",
    "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{}}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{gamemode:[\"creative\"],level:0,food:{level:{min:20},saturation:{max:5.0}}}}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{gamemode:[\"survival\",\"adventure\"]}}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{level:{min:1}}}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{food:{level:{max:19}}}}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/lightning\":{}}} run setblock 4 -60 6 stone",
    // entity_scores
    "scoreboard players set @s result 5 ;; execute if predicate {type:\"entity_scores\",entity:\"this\",scores:{result:{min:1,max:9}}} run setblock 4 -60 6 stone",
    "scoreboard players set @s result 5 ;; execute if predicate {type:\"minecraft:entity_scores\",entity:\"this\",scores:{result:5}} run setblock 4 -60 6 stone",
    "scoreboard players set @s result 5 ;; execute if predicate {type:\"entity_scores\",entity:\"this\",scores:{result:7}} run setblock 4 -60 6 stone",
    "scoreboard players set @s result 5 ;; execute if predicate {type:\"entity_scores\",entity:\"this\",scores:{result:{min:6}}} run setblock 4 -60 6 stone",
    "scoreboard players set @s result 5 ;; execute if predicate {type:\"entity_scores\",entity:\"this\",scores:{missing:5}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"entity_scores\",entity:\"this\",scores:{result:{min:-9}}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"entity_scores\",entity:\"this\",scores:{}} run setblock 4 -60 6 stone",
    "execute as @e[type=cow] at @s if predicate {type:\"entity_scores\",entity:\"this\",scores:{result:{min:-9}}} run setblock ~ ~ ~ stone",
    // location_check：流体和群系
    "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{fluids:\"#minecraft:water\"}}} run setblock 4 -60 6 stone",
    "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{fluids:\"minecraft:water\"}}} run setblock 4 -60 6 stone",
    "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{fluids:\"minecraft:flowing_water\"}}} run setblock 4 -60 6 stone",
    "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{fluids:[\"minecraft:lava\",\"minecraft:flowing_lava\"]}}} run setblock 4 -60 6 stone",
    "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{state:{falling:\"false\"}}}} run setblock 4 -60 6 stone",
    "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{state:{falling:\"true\"}}}} run setblock 4 -60 6 stone",
    "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{state:{level:\"8\"}}}} run setblock 4 -60 6 stone",
    "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{fluids:\"minecraft:water\",state:{falling:{min:\"false\",max:\"true\"}}}}} run setblock 4 -60 6 stone",
    "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{}}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"location_check\",predicate:{fluid:{fluids:\"minecraft:empty\"}}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"location_check\",predicate:{fluid:{fluids:\"#minecraft:water\"}}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"location_check\",predicate:{fluid:{state:{falling:\"false\"}}}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"location_check\",predicate:{biomes:\"minecraft:plains\"}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"location_check\",predicate:{biomes:\"#minecraft:is_nether\"}} run setblock 4 -60 6 stone",
    "setblock 2 -60 2 stone ;; execute positioned 2 -59 2 if predicate {type:\"location_check\",offsetY:-1,predicate:{block:{blocks:\"minecraft:stone\"}}} run setblock 4 -60 6 stone",
    // if|unless items|slots（字面量槽位范围、实体访问器、链尾数值条件）
    "item replace entity @e[type=cow] weapon.mainhand with stone[custom_data={a:1b,b:2}] 4 ;; execute if items entity @e[type=cow] weapon.* *[custom_data~{a:1b},count={min:3}]",
    "item replace entity @e[type=cow] weapon.mainhand with stone[custom_data={a:1b}] ;; execute if items entity @e[type=cow] weapon.* *[custom_data={a:1}|damage]",
    "setblock 2 -60 2 chest{LootTable:'minecraft:chests/simple_dungeon'} strict ;; execute if block 2 -60 2 chest{LootTable:'minecraft:chests/simple_dungeon'}",
    "setblock 2 -60 2 chest{Items:[]} strict ;; execute if block 2 -60 2 chest{Items:[{id:'minecraft:stone'}]}",
    "execute if entity @e[type=cow,nbt={OnGround:0b},predicate=!tool/can_shear]",
    "execute if entity @s[advancements={story/root={crafting_table=false}}]",
    "execute if entity @s[predicate=!test:missing]",
    "execute if items entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand minecraft:stone run setblock 4 -60 6 stone",
    "execute unless items entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand minecraft:stone run setblock 4 -60 6 stone",
    "execute if slots entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand run setblock 4 -60 6 stone",
    "execute unless slots entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand run setblock 4 -60 6 stone",
    "execute if slots entity @e[type=cow,limit=1,sort=nearest] armor.head run setblock 4 -60 6 stone",
    "execute if items entity @e[type=cow,limit=1,sort=nearest] container.0 minecraft:stone run setblock 4 -60 6 stone",
    "execute if slots entity @e[type=cow] weapon.mainhand run setblock 4 -60 6 stone",
    "execute if items entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand minecraft:stone",
    "execute unless items entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand minecraft:stone",
    "execute if slots entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand",
    "execute unless slots entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand",
    "execute if slots entity @e[type=cow,limit=1,sort=nearest] weapon.* run setblock 4 -60 6 stone",
    "execute if items entity @e[type=cow,limit=1,sort=nearest] weapon.* minecraft:stone",
    // execute on（来源实体没有这些关系，全部空分支）
    "execute as @e[type=cow,limit=1,sort=nearest] on vehicle run setblock 4 -60 6 stone",
    "execute as @e[type=cow,limit=1,sort=nearest] on passengers run setblock 4 -60 6 stone",
    "execute as @e[type=cow,limit=1,sort=nearest] on owner run setblock 4 -60 6 stone",
    "execute as @e[type=cow,limit=1,sort=nearest] on attacker run setblock 4 -60 6 stone",
    "execute as @e[type=cow,limit=1,sort=nearest] on target run setblock 4 -60 6 stone",
    "execute as @e[type=cow,limit=1,sort=nearest] on leasher run setblock 4 -60 6 stone",
    "execute as @e[type=cow,limit=1,sort=nearest] on controller run setblock 4 -60 6 stone",
    "execute as @e[type=cow,limit=1,sort=nearest] on origin run setblock 4 -60 6 stone",
    "summon falling_block 4 -60 6 {Passengers:[{id:\"minecraft:tnt\",Passengers:[{id:\"minecraft:item\",Item:{id:\"minecraft:stone\",count:1},Passengers:[{id:\"minecraft:cow\"}]}]}]} ;; execute as @e[type=cow] on vehicle on vehicle on vehicle if entity @s[type=falling_block] run setblock 4 -60 6 stone",
    "summon minecart 4 -60 6 {UUID:[I;324508639,0,0,1]} ;; execute as 13579bdf-0000-0000-0000-000000000001 if entity @s[type=minecart] run setblock 4 -60 6 stone",
    // positioned over / summon
    "execute positioned over world_surface run setblock 4 -60 6 stone",
    "execute positioned over motion_blocking run setblock 4 -60 6 stone",
    "execute summon minecraft:oak_boat if entity @s[type=oak_boat] run setblock 4 -60 6 stone",
    "execute summon minecraft:chest_minecart at @s run setblock 4 -60 6 stone",
    "execute summon minecraft:wither_skull if entity @s[type=wither_skull] run setblock 4 -60 6 stone",
    "summon oak_boat 4 -60 6 {Passengers:[{id:'minecraft:cow',Passengers:[{id:'minecraft:sheep'}]}]} ;; execute as @e[type=sheep] on vehicle on vehicle if entity @s[type=oak_boat] run setblock 4 -60 6 stone",
    "execute summon minecraft:cow run setblock 4 -60 6 stone",
    "execute summon minecraft:pig at @s run setblock 4 -60 6 stone",
    "setblock 2 -58 2 stone strict ;; setblock 2 -57 2 water strict ;; execute positioned 2 500 2 positioned over ocean_floor if block ~ ~-1 ~ stone run setblock 4 -60 6 stone",
    "setblock 2 -58 2 stone strict ;; setblock 2 -57 2 water strict ;; execute positioned 2 500 2 positioned over motion_blocking if block ~ ~-1 ~ water run setblock 4 -60 6 stone",
    "setblock 2 -58 2 stone strict ;; setblock 2 -56 2 oak_leaves strict ;; execute positioned 2 500 2 positioned over motion_blocking_no_leaves if block ~ ~-1 ~ stone run setblock 4 -60 6 stone",
    "setblock 2 -60 2 chest strict ;; execute if slots block 2 -60 2 container.26 run setblock 4 -60 6 stone",
    "execute summon minecraft:pig if entity @s[type=pig] run setblock 4 -60 6 stone",
    "execute as @e[type=cow,limit=1,sort=nearest] positioned 4 -61 6 anchored eyes run setblock ^ ^ ^ stone",
    "execute if slots entity @e[type=cow,limit=1,sort=nearest] [{type:\"slot_range\",slots:\"weapon.mainhand\"}, {type:\"slot_range\",slots:\"weapon.mainhand\"}]",
    "execute unless slots entity @e[type=cow,limit=1,sort=nearest] {type:\"empty\"} run setblock 4 -60 6 stone",
    // location_check 的 structures：超平坦世界没有结构，两边都判 false
    "execute if predicate {type:\"location_check\",predicate:{structures:\"minecraft:stronghold\"}} run setblock 4 -60 6 stone",
    "execute unless predicate {type:\"location_check\",predicate:{structures:\"#minecraft:eye_of_ender_located\"}} run setblock 4 -60 6 stone",
    "execute unless predicate {type:\"location_check\",predicate:{structures:\"#dolphin_located\"}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"location_check\",predicate:{structures:\"#minecraft:village\"}}",
    "execute if predicate {type:\"location_check\",predicate:{structures:\"#minecraft:unknown\"}}",
    "execute unless predicate {type:\"location_check\",predicate:{structures:\"minecraft:stronghold\"}} run setblock 4 -60 6 stone",
    // 实体子谓词 minecraft:slots（牛的空主手）
    "execute as @e[type=cow,limit=1,sort=nearest] if predicate {type:\"entity_properties\",entity:\"this\",predicate:{slots:{\"weapon.mainhand\":{}}}} run setblock 4 -60 6 stone",
    "execute as @e[type=cow,limit=1,sort=nearest] if predicate {type:\"entity_properties\",entity:\"this\",predicate:{slots:{\"weapon.mainhand\":{items:\"minecraft:stone\"}}}} run setblock 4 -60 6 stone",
    // /tag：加删、重复、选择器 tag=、返回值、列表（排序）、非生物实体
    "tag @s add vip",
    "tag @s add vip ;; tag @s add vip",
    "tag @s remove vip",
    "tag @s add vip ;; tag @s remove vip",
    "tag @e[type=cow] add herd",
    "tag @e[type=cow] add herd ;; execute as @e[type=cow,tag=herd] at @s run setblock ~ ~ ~ stone",
    "tag @e[type=cow,limit=1,sort=nearest] add herd ;; execute as @e[type=cow,tag=!herd] at @s run setblock ~ ~ ~ stone",
    "tag @e[type=cow] add herd ;; execute store result score #total result run tag @e[type=cow] remove herd",
    "tag @e[type=cow,limit=1,sort=furthest] add herd ;; execute store result score #total result run tag @e[type=cow] add herd",
    "execute if entity @s[tag=] run setblock 4 -60 6 stone",
    "tag @s add vip ;; execute if entity @s[tag=] run setblock 4 -60 6 stone",
    "execute if entity @s[tag=!] run setblock 4 -60 6 stone",
    "tag @s add vip ;; execute if entity @s[tag=!] run setblock 4 -60 6 stone",
    "tag @s add b ;; tag @s add a ;; tag @s add c ;; tag @s list",
    "tag @s add b ;; tag @s add a ;; execute store result score #total result run tag @s list",
    "tag @e[type=cow] list",
    "tag @e[type=cow] add herd ;; tag @e[type=cow,limit=1,sort=nearest] add calf ;; execute store result score #total result run tag @e[type=cow] list",
    "summon minecraft:command_block_minecart 4 -60 6 ;; tag @e[type=command_block_minecart] add m ;; execute if entity @e[type=command_block_minecart,tag=m] run setblock 4 -60 6 stone",
    "summon minecraft:pig 4 -60 6 {Tags:[\"b\",\"a\",\"b\"]} ;; tag @e[type=pig] list",
    // /attribute：取值、倍数、基础值、修饰符、各种失败
    "execute store result score #total result run attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health get",
    "attribute @e[type=cow,limit=1,sort=nearest] minecraft:movement_speed get 1000",
    "execute store result score #total result run attribute @e[type=cow,limit=1,sort=nearest] minecraft:movement_speed base get 1000",
    "attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health base set 30 ;; execute store result score #total result run attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health base get",
    "attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health base set 30",
    "attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health base set 30 ;; attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health base reset",
    "attribute @e[type=cow,limit=1,sort=nearest] minecraft:armor modifier add bamboo:plate 4 add_value",
    "attribute @e[type=cow,limit=1,sort=nearest] minecraft:armor modifier add bamboo:plate 4 add_value ;; execute store result score #total result run attribute @e[type=cow,limit=1,sort=nearest] minecraft:armor get",
    "attribute @e[type=cow,limit=1,sort=nearest] minecraft:armor modifier add bamboo:plate 4 add_value ;; attribute @e[type=cow,limit=1,sort=nearest] minecraft:armor modifier add bamboo:plate 1 add_value",
    "attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health modifier add bamboo:m 0.5 add_multiplied_base ;; execute store result score #total result run attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health get 10",
    "attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health modifier add bamboo:m 1 add_multiplied_total ;; execute store result score #total result run attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health get",
    "attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health modifier add bamboo:m 2 add_value ;; execute store result score #total result run attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health modifier value get bamboo:m 3",
    "attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health modifier add bamboo:m 2 add_value ;; attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health modifier remove bamboo:m",
    "attribute @e[type=cow,limit=1,sort=nearest] minecraft:armor modifier remove bamboo:none",
    "attribute @e[type=cow,limit=1,sort=nearest] minecraft:armor modifier value get bamboo:none",
    "attribute @e[type=cow,limit=1,sort=nearest] minecraft:block_interaction_range get",
    "attribute @e[type=cow,limit=1,sort=nearest] minecraft:block_interaction_range base reset",
    "execute store result score #total result run attribute @s minecraft:max_health get",
    "summon minecraft:command_block_minecart 4 -60 6 ;; attribute @e[type=command_block_minecart,limit=1] minecraft:max_health get",
    // /rotate：绝对、相对、看向坐标、看向实体、多目标报错
    "rotate @s 90 45",
    "rotate @s 90 45 ;; execute if entity @s[y_rotation=89..91,x_rotation=44..46] run setblock 4 -60 6 stone",
    "rotate @s ~10 ~-5 ;; execute if entity @s[y_rotation=9..11,x_rotation=-6..-4] run setblock 4 -60 6 stone",
    "rotate @s 0 120 ;; execute if entity @s[x_rotation=89..91] run setblock 4 -60 6 stone",
    "rotate @s facing 8.5 -60 20 ;; execute if entity @s[y_rotation=-1..1,x_rotation=-1..1] run setblock 4 -60 6 stone",
    "rotate @e[type=cow,limit=1,sort=nearest] facing 4.5 -60 6.5 ;; execute as @e[type=cow,limit=1,sort=nearest] at @s rotated as @s run setblock ^ ^ ^2 stone",
    "rotate @e[type=cow,limit=1,sort=nearest] facing entity @e[type=cow,limit=1,sort=furthest] ;; execute as @e[type=cow,limit=1,sort=nearest] if entity @s[y_rotation=134..136] run setblock 4 -60 6 stone",
    "execute store result score #total result run rotate @e[type=cow,limit=1,sort=nearest] 10 10",
    "rotate @e[type=cow] 10 10",
    // /swing：多目标、指定手和动作、来源实体、非生物
    "swing @e[type=cow]",
    "execute store result score #total result run swing @e[type=cow] offhand stab 3",
    "execute as @e[type=cow,limit=1,sort=nearest] run swing",
    "swing @e[type=cow,limit=1,sort=nearest] mainhand none",
    "summon minecraft:command_block_minecart 4 -60 6 ;; swing @e[type=command_block_minecart]",
    // /spectate：玩家不在旁观模式、附身自己
    "spectate @e[type=cow,limit=1,sort=nearest]",
    "spectate @s",
    "spectate",
    // /teammsg /tm：没有队伍、有队伍时的收件人数
    "teammsg hello",
    "team add red ;; team join red @s ;; execute store result score #total result run teammsg hello",
    "team add red ;; team join red @s ;; execute store result score #total result run tm hello",
    // /recipe：给、收回、全部、特殊配方、实体谓词 recipes
    "recipe give @s minecraft:oak_planks",
    "recipe give @s minecraft:oak_planks ;; recipe give @s minecraft:oak_planks",
    "recipe take @s minecraft:oak_planks",
    "recipe give @s minecraft:oak_planks ;; execute store result score #total result run recipe take @s *",
    "execute store result score #total result run recipe give @s *",
    "execute store result score #total result run recipe give @s minecraft:map_cloning",
    "recipe give @s minecraft:repair_item",
    "recipe give @s minecraft:no_such_recipe",
    "recipe give @s minecraft:oak_planks ;; execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{recipes:{\"minecraft:oak_planks\":true}}}} run setblock 4 -60 6 stone",
    "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{recipes:{\"minecraft:oak_planks\":true}}}} run setblock 4 -60 6 stone",
    // /spreadplayers：固定线程随机种子；超平坦地面、高台、水面、队伍、失败
    "spreadplayers 0 0 1 10 false @e[type=cow]",
    "spreadplayers 0 0 2 30 false @e[type=cow]",
    "spreadplayers 0 0 1 10 true @e[type=cow]",
    "spreadplayers 100 -40 3 8 under 100 false @e[type=cow]",
    "spreadplayers 0 0 50 1 false @e[type=cow]",
    "spreadplayers 0 0 1 10 under -100 false @e[type=cow]",
    "fill -12 -61 -12 12 -61 12 water strict ;; spreadplayers 0 0 1 10 false @e[type=cow]",
    "fill -12 -61 -12 12 -61 12 water strict ;; fill 3 -61 3 3 -61 3 stone strict ;; spreadplayers 0 0 1 10 false @e[type=cow]",
    "spreadplayers 0 0 1 10 under -62 false @e[type=cow]",
    "spreadplayers 0 0 1 10 false @e[type=cow] ;; execute as @e[type=cow] store result score @s result run data get entity @s Pos[0] 10 ;; execute as @e[type=cow] run scoreboard players operation #total result += @s result",
    "spreadplayers 100 -40 3 8 under 100 false @e[type=cow] ;; execute as @e[type=cow] store result score @s result run data get entity @s Pos[2] 10 ;; execute as @e[type=cow] run scoreboard players operation #total result += @s result",
    "fill -2 -55 -2 2 -55 2 stone strict ;; spreadplayers 0 0 1 4 false @e[type=cow]",
    "fill -2 -55 -2 2 -55 2 stone strict ;; spreadplayers 0 0 1 4 false @e[type=cow] ;; execute as @e[type=cow] at @s if block ~ ~-1 ~ stone run scoreboard players add #total result 1",
    // 各命令的真实返回值交给 `execute store result|success`（官方 `Command.run` 的 int；
    // 抛错的分支 success 写 0）。
    // The real `Command.run` result of each command flows into `execute store
    // result|success`; a branch that throws stores 0 for success.
    // scoreboard
    "execute store result score #total result run scoreboard players set #a result 7",
    "execute store result score #total result run scoreboard players add @e[type=cow] result 3",
    "scoreboard players set #a result 5 ;; execute store result score #total result run scoreboard players remove #a result 2",
    "scoreboard players set #a result 5 ;; execute store result score #total result run scoreboard players get #a result",
    "execute store success score #total result run scoreboard players get #missing result",
    "scoreboard players set #a result 6 ;; scoreboard players set #b result 4 ;; execute store result score #total result run scoreboard players operation #a result *= #b result",
    "scoreboard players set #a result 6 ;; execute store result score #total result run scoreboard players reset #a",
    "execute store result score #total result run scoreboard objectives add extra dummy",
    "execute store result score #total result run scoreboard objectives list",
    "execute store success score #total result run scoreboard objectives modify result displayname \"R\"",
    "execute store result score #total result run scoreboard objectives modify result displayname \"R\"",
    "execute store success score #total result run scoreboard objectives add result dummy",
    "execute store success score #total result run scoreboard objectives setdisplay sidebar result",
    "execute store result score #total result run scoreboard objectives setdisplay sidebar result",
    "execute store result score #total result run scoreboard players list",
    "scoreboard objectives add t trigger ;; execute store result score #total result run scoreboard players enable @s t",
    "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; execute store success score #total result run scoreboard players enable @s t",
    "execute store result score #total result run scoreboard players display name #total result \"X\"",
    // team
    "execute store result score #total result run team add red",
    "team add red ;; execute store result score #total result run team list",
    "team add red ;; execute store result score #total result run team join red @e[type=cow]",
    "team add red ;; execute store result score #total result run team modify red prefix \"p\"",
    "team add red ;; execute store result score #total result run team modify red color blue",
    "team add red ;; execute store success score #total result run team modify red color blue",
    "team add red ;; execute store success score #total result run team empty red",
    "team add red ;; team join red @e[type=cow] ;; execute store result score #total result run team empty red",
    // effect
    "execute store result score #total result run effect give @e[type=cow] minecraft:speed 10",
    "execute store success score #total result run effect clear @s",
    "effect give @s minecraft:speed 30 ;; execute store result score #total result run effect clear @s minecraft:speed",
    // blocks
    "setblock 4 -60 6 stone ;; execute store success score #total result run setblock 4 -60 6 stone",
    "execute store result score #total result run fill 0 -60 0 1 -60 1 stone",
    "fill 0 -60 0 1 -60 1 stone ;; execute store success score #total result run fill 0 -60 0 1 -60 1 stone",
    "fill 0 -60 0 1 -60 1 stone ;; execute store result score #total result run clone 0 -60 0 1 -60 1 4 -60 4",
    // gamerule
    "execute store result score #total result run gamerule max_entity_cramming",
    "execute store result score #total result run gamerule keep_inventory",
    "execute store result score #total result run gamerule max_entity_cramming 30",
    "execute store success score #total result run gamerule max_entity_cramming 24",
    // experience
    "execute store result score #total result run experience add @s 5 levels",
    "experience add @s 3 levels ;; execute store result score #total result run experience query @s levels",
    "execute store success score #total result run experience set @s 100 points",
    "execute store result score #total result run experience set @s 3 points",
    // players
    "execute store result score #total result run gamemode creative @s",
    "execute store success score #total result run gamemode creative @s",
    "execute store success score #total result run enchant @s minecraft:sharpness",
    "execute store result score #total result run title @s actionbar \"hi\"",
    "execute store result score #total result run title @s clear",
    "execute store result score #total result run playsound minecraft:block.stone.break master @s",
    "execute store result score #total result run stopsound @s",
    "execute store result score #total result run particle minecraft:flame 8.5 -60 8.5 0 0 0 0 1 force @s",
    "execute store result score #total result run spawnpoint @s 1 -60 1",
    // entities
    "execute store result score #total result run tp @e[type=cow] @s",
    "execute store result score #total result run summon minecraft:pig 1 -60 1",
    "execute store result score #total result run damage @e[type=cow,limit=1,sort=nearest] 1",
    "execute store success score #total result run ride @s dismount",
    "execute store success score #total result run random value 5..5",
    // bossbar
    "execute store result score #total result run bossbar add minecraft:b \"B\"",
    "bossbar add b \"B\" ;; execute store result score #total result run bossbar get b max",
    "bossbar add b \"B\" ;; execute store result score #total result run bossbar set b value 40",
    "bossbar add b \"B\" ;; execute store result score #total result run bossbar set b color red",
    "bossbar add b \"B\" ;; execute store result score #total result run bossbar get b visible",
    "bossbar add b \"B\" ;; execute store result score #total result run bossbar set b players @s",
    "bossbar add b \"B\" ;; execute store result score #total result run bossbar list",
    "bossbar add b \"B\" ;; execute store result score #total result run bossbar remove b",
    "execute store success score #total result run bossbar get nope value",
    // time
    "execute store result score #total result run time query gametime",
    // 别的根命令
    // Other root commands
    "execute store result score #total result run setworldspawn 1 -60 1 90",
    "execute store result score #total result run kill @e[type=cow]",
    "execute store success score #total result run kill @e[type=minecraft:pig]",
    "execute store result score #total result run teleport @e[type=cow] 2 -60 2",
    "execute store result score #total result run xp query @s points",
    "execute store result score #total result run xp add @s 2 levels",
    "execute store result score #total result run msg @s hi",
    "execute store result score #total result run tell @s hi",
    "execute store result score #total result run w @s hi",
    "execute store result score #total result run help tp",
    "execute store success score #total result run help nope",
    "execute store result score #total result run weather rain 100",
    "execute store result score #total result run weather clear 30s",
    "execute store result score #total result run weather thunder 2d",
    "execute store result score #total result run worldborder get",
    "execute store result score #total result run worldborder set 100",
    "worldborder set 100 ;; execute store success score #total result run worldborder set 100",
    "execute store result score #total result run worldborder center 3 4",
    "execute store result score #total result run worldborder damage amount 0.5",
    "execute store result score #total result run worldborder damage buffer 2",
    "execute store result score #total result run worldborder warning distance 7",
    "execute store result score #total result run worldborder warning time 9",
    "worldborder set 100 ;; execute store result score #total result run worldborder add -10",
    "execute store success score #total result run worldborder set 0",
    "execute store result score #total result run difficulty",
    "execute store result score #total result run difficulty hard",
    "execute store result score #total result run difficulty easy",
    "difficulty hard ;; execute store result score #total result run difficulty",
    "difficulty peaceful ;; execute store success score #total result run difficulty peaceful",
    "execute store result score #total result run defaultgamemode adventure",
    "execute store result score #total result run defaultgamemode creative",
    "execute store result score #total result run seed",
    "execute store result score #total result run setworldspawn 1 -60 1",
    "execute store result score #total result run setworldspawn 1 -60 1 90 10",
    "execute store result score #total result run setworldspawn",
    "execute store result score #total result run tp @s 3 -60 3",
    "execute store result score #total result run tp 3 -60 3",
    "execute store result score #total result run teleport @s ~1 ~ ~",
    "execute store result score #total result run say hi",
    "execute store result score #total result run me waves",
    "execute store result score #total result run list",
    "execute store result score #total result run list uuids",
    "execute store result score #total result run tellraw @s \"x\"",
    "execute store result score #total result run tellraw @a {\"text\":\"y\",\"color\":\"red\"}",
    "execute store result score #total result run tellraw @a[gamemode=survival] \"z\"",
    "execute store result score #total result run fillbiome 0 -60 0 3 -57 3 minecraft:desert",
    "execute store result score #total result run fillbiome 0 -60 0 3 -57 3 minecraft:plains",
    "execute store result score #total result run fillbiome 0 -60 0 3 -57 3 minecraft:desert replace minecraft:plains",
    "execute store result score #total result run fillbiome 0 -60 0 3 -57 3 minecraft:desert replace #minecraft:is_ocean",
    "execute store result score #total result run setworldspawn 0 400 0",
    "execute store result score #total result run setworldspawn 30000000 -60 0",
    "execute store result score #total result run setworldspawn ~ ~ ~ ~ ~",
    "execute store result score #total result run tp @s 0 400 0",
    "execute store result score #total result run tp @s 30000001 -60 0",
    "execute store result score #total result run tp @s 3 -60 3 90 45",
    "execute store result score #total result run tp @s 3 -60 3 facing 0 -60 0",
    "execute store result score #total result run tp @s @e[type=cow,limit=1,sort=nearest]",
    "execute store result score #total result run fillbiome 0 -60 0 300 -57 300 minecraft:desert",
    "execute store result score #total result run fillbiome 0 -64 0 15 319 15 minecraft:desert",
    "execute store result score #total result run fillbiome 0 -60 0 3 -57 3 minecraft:nope",
    "fillbiome 0 -60 0 3 -57 3 minecraft:desert ;; execute store result score #total result run fillbiome 0 -60 0 7 -57 7 minecraft:desert",
    "fillbiome 0 -60 0 3 -57 3 minecraft:desert ;; execute store result score #total result run fillbiome 0 -60 0 7 -57 7 minecraft:badlands replace minecraft:desert",
    "difficulty normal ;; execute store result score #total result run difficulty",
    "execute store success score #total result run difficulty normal",
    "defaultgamemode survival ;; execute store result score #total result run defaultgamemode survival",
    "execute store result score #total result run tellraw @a[gamemode=creative] \"c\"",
    "execute store result score #total result run tellraw @a[name=Observer] {\"translate\":\"chat.type.text\",\"with\":[\"a\",\"b\"]}",
    "execute store result score #total result run tellraw @p \"p\"",
    "#owner execute store result score #total result run ban Steve",
    "#owner execute store result score #total result run ban Steve griefing the base",
    "#owner ban Steve ;; execute store result score #total result run ban Steve",
    "#owner ban Steve ;; execute store result score #total result run pardon Steve",
    "#owner execute store result score #total result run pardon Steve",
    "#owner ban Steve spam ;; ban Alex ;; ban-ip 10.0.0.1 why ;; execute store result score #total result run banlist",
    "#owner ban Steve spam ;; ban Alex ;; execute store result score #total result run banlist players",
    "#owner ban-ip 10.0.0.1 why ;; ban-ip 192.168.1.20 ;; execute store result score #total result run banlist ips",
    "#owner execute store result score #total result run banlist",
    "#owner execute store result score #total result run ban-ip 10.0.0.1",
    "#owner execute store result score #total result run ban-ip 10.0.0.1 no reason given",
    "#owner ban-ip 10.0.0.1 ;; execute store result score #total result run ban-ip 10.0.0.1",
    "#owner ban-ip 10.0.0.1 ;; execute store result score #total result run pardon-ip 10.0.0.1",
    "#owner execute store result score #total result run pardon-ip 10.0.0.1",
    "#owner execute store result score #total result run pardon-ip notanip",
    "#owner execute store result score #total result run ban-ip Nobody",
    "#owner execute store result score #total result run op Steve",
    "#owner op Steve ;; execute store result score #total result run op Steve",
    "#owner op Steve ;; execute store result score #total result run deop Steve",
    "#owner execute store result score #total result run deop Steve",
    "#owner execute store result score #total result run whitelist add Steve",
    "#owner whitelist add Steve ;; execute store result score #total result run whitelist add Steve",
    "#owner whitelist add Steve ;; whitelist add Alex ;; execute store result score #total result run whitelist list",
    "#owner execute store result score #total result run whitelist list",
    "#owner whitelist add Steve ;; execute store result score #total result run whitelist remove Steve",
    "#owner execute store result score #total result run whitelist remove Steve",
    "#owner execute store result score #total result run whitelist on",
    "#owner whitelist on ;; execute store result score #total result run whitelist on",
    "#owner execute store result score #total result run whitelist off",
    "execute store result score #total result run ban Steve",
    "#owner execute store result score #total result run op @a",
    "#owner execute store result score #total result run whitelist add @a",
    "#owner whitelist add @a ;; execute store result score #total result run whitelist list",
    "#owner execute store result score #total result run ban Observer",
    "#owner execute store result score #total result run deop Observer",
    "#owner op Steve ;; op Alex ;; op Kitten ;; execute store result score #total result run deop @a",
    "#owner ban Steve ;; ban Alex ;; ban Bob ;; ban Carol ;; pardon Alex ;; execute store result score #total result run banlist players",
    "#owner execute store result score #total result run whitelist add NoSuchPlayerName_",
    "#owner execute store result score #total result run ban @e[type=cow]",
    "#owner execute store result score #total result run op @s",
    "#owner execute store result score #total result run whitelist add @p",
    "damage @s 1",
    "damage @e[type=cow,limit=1,sort=nearest] 2 minecraft:magic at 4 -60 6 ;; data get entity @e[type=cow,limit=1,sort=nearest] Health",
    "damage @e[type=cow,limit=1,sort=nearest] 2 minecraft:mob_attack by @e[type=cow,limit=1,sort=furthest] from @s",
    "damage @e[type=cow,limit=1,sort=nearest] 4 ;; damage @e[type=cow,limit=1,sort=nearest] 2",
    "ride @s mount @e[type=cow,limit=1,sort=nearest]",
    "ride @e[type=cow,limit=1,sort=nearest] mount @s",
    "summon pig 4 -60 6 {Passengers:[{id:'minecraft:sheep'}]} ;; ride @e[type=sheep,limit=1] mount @s",
    "summon pig 4 -60 6 {Passengers:[{id:'minecraft:sheep'}]} ;; ride @e[type=pig,limit=1] mount @e[type=sheep,limit=1]",
    "summon pig 4 -60 6 {Passengers:[{id:'minecraft:sheep'}]} ;; ride @e[type=sheep,limit=1] dismount ;; execute as @e[type=pig] on passengers run scoreboard players add #total result 1",
    "rotate @s -540 91 ;; execute if entity @s[y_rotation=180,x_rotation=90] run setblock 4 -60 6 stone",
    "rotate @s facing entity @s eyes",
    "spreadplayers ~ ~ 0 1 false @e[type=pig]",
    "spreadplayers 0 0 0 1 under -64 false @e[type=cow,limit=1,sort=nearest]",
    "summon pig 4 -60 6 {Pos:[99d,12d,9d],Rotation:[45f,30f],Tags:['p'],NoAI:1b} ;; data get entity @e[tag=p,limit=1] Rotation",
    "summon item 4 -60 6 {Item:{id:'minecraft:stick',count:3},PickupDelay:37s,Age:19s} ;; data get entity @e[type=item,limit=1] PickupDelay",
    "summon pig 4 -60 6 {id:'minecraft:cow',Tags:['forced']} ;; execute if entity @e[type=pig,tag=forced]",
    "summon pig 4 -60 6 {Passengers:[{id:'example:absent'},{id:'minecraft:sheep',Tags:['child']}]} ;; execute as @e[tag=child] on vehicle if entity @s[type=pig]",
    "execute store result score #total result run random value -100..100 example:oracle",
    "random value 1..30 example:oracle ;; execute store result score #total result run random value 1..30 example:oracle",
    "random reset example:oracle 37 false false ;; execute store result score #total result run random value -7..42 example:oracle",
    "random value 1..10 example:a ;; random value 1..10 example:b ;; execute store result score #total result run random reset *",
    "random value ..2147483647",
    "stopwatch create example:clock ;; execute store result score #total result run stopwatch remove example:clock",
    "stopwatch create example:clock ;; stopwatch restart example:clock ;; execute unless stopwatch example:clock ..-1",
    "#owner transfer example.invalid",
    "#owner execute store result score #total result run transfer example.invalid 25566 @a",
    "#owner transfer example.invalid 0 @s",
    "#owner transfer example.invalid 25565 @a[name=Offline]",
    "ride @s mount @e[type=cow,limit=1,sort=nearest] ;; ride @s dismount",
    "ride @e[type=cow,limit=1,sort=nearest] dismount",
    "ride @e[type=cow,limit=1,sort=nearest] mount @e[type=cow,limit=1,sort=furthest]",
    "rotate @s 179 -10 ;; execute if entity @s[y_rotation=170..-170,x_rotation=350]",
    "rotate @s -15 5 ;; execute if entity @s[y_rotation=..20]",
    "rotate @s -90 -5 ;; execute if entity @s[y_rotation=250..,x_rotation=340..]",
    "#owner transfer example.invalid 65536",
    "#owner transfer example.invalid 65535 @s",
    "summon pig 4 -60 6 {Tags:['a','b','c','d','e','f','g','h','i','j','k','l','m']} ;; data merge entity @e[type=pig,limit=1] {Tags:['a']} ;; tag @e[type=pig] add p ;; data get entity @e[type=pig,limit=1] Tags",
    "#owner execute store result score #total result run kick Observer",
    "#owner execute store result score #total result run kick @a[name=Observer] Maintenance",
    "#owner kick @a[name=Absent]",
    "#owner execute store result score #total result run datapack list",
    "#owner execute store result score #total result run datapack list enabled",
    "#owner execute store result score #total result run datapack list available",
    "#owner execute store result score #total result run datapack disable \"file/active\"",
    "#owner execute store result score #total result run datapack disable \"file/extra\"",
    "#owner execute store result score #total result run datapack disable missing",
    "#owner execute store result score #total result run datapack enable minecart_improvements",
    "#owner execute store result score #total result run datapack enable trade_rebalance",
    "#owner execute store result score #total result run datapack enable redstone_experiments",
    "#owner execute store result score #total result run datapack disable trade_rebalance",
    "#owner execute store result score #total result run datapack enable vanilla",
    "#owner execute store result score #total result run datapack enable missing",
    "#owner execute store result score #total result run datapack enable \"file/extra\"",
    "#owner execute store result score #total result run datapack enable \"file/extra\" first",
    "#owner execute store result score #total result run datapack enable \"file/extra\" last",
    "#owner execute store result score #total result run datapack enable \"file/extra\" before vanilla",
    "#owner execute store result score #total result run datapack enable \"file/extra\" after vanilla",
    "#owner execute store result score #total result run datapack enable \"file/extra\" before missing",
    "#owner execute store result score #total result run datapack create new \"Hello\"",
    "#owner execute store result score #total result run datapack create active \"Already here\"",
    "#owner execute store result score #total result run datapack create \"a/b\" \"Invalid\"",
    "#owner execute store result score #total result run datapack create con.txt \"Reserved\"",
    "#owner execute store result score #total result run reload",
    "#owner execute store success score #total result run reload",
    "#owner datapack create new \"Hello\" ;; datapack list available",
    "#owner datapack create new \"Hello\" ;; reload",
    "#owner save-all",
    "#owner save-all flush",
    "#owner execute store result score #total result run save-all",
    "#owner save-off ;; execute store success score #total result run save-all flush",
    "#owner #save_failure save-all",
    "#owner #save_failure save-all flush",
    "#owner execute store result score #total result run save-off",
    "#owner save-off ;; execute store result score #total result run save-on",
    "#owner save-off ;; save-off",
    "#owner save-on",
    "#owner execute store result score #total result run setidletimeout 0",
    "#owner execute store result score #total result run setidletimeout 23",
    "#owner setidletimeout -1",
    "#owner execute store result score #total result run stop",
    "#owner execute store result score #total result run version",
    "damage @s -0.1",
    "damage @s -1",
    "spreadplayers ~ ~ 4 0 false @a",
    "summon pig ~ ~ ~ {Passengers:[}",
    "summon pig ~ ~ ~ {Passengers:[{id:'minecraft:sheep',Tags:['child'],Passengers:[{id:'minecraft:chicken',Tags:['baby']}]}]} ;; execute as @e[tag=baby] on vehicle if entity @s[tag=child]",
    "summon pig ~ ~ ~ {Health:5f,Age:-24000,Silent:1b,Invulnerable:1b,Tags:['test']} ;; data get entity @e[tag=test,limit=1] Health",
    "summon minecraft:item ~ ~ ~ {Item:{id:'minecraft:diamond',count:4,components:{'minecraft:custom_name':'Gem'}},Age:-32768s} ;; data get entity @e[type=item,limit=1] Age",
    "summon armor_stand 4 -60 6 {Small:1b,ShowArms:1b,NoBasePlate:1b,Tags:['stand']} ;; data get entity @e[tag=stand,limit=1] Small",
    "random roll 1..10 example:roll",
    "random value 1..1 example:roll",
    "stopwatch query example:missing",
    "stopwatch create example:clock ;; stopwatch create example:clock",
    "rotate @s 360 100 ;; execute if entity @s[y_rotation=0,x_rotation=90] run setblock 4 -60 6 stone",
    "locate structure example:missing",
    "locate biome example:missing",
    "locate poi example:missing",
    "place feature example:missing",
    "place structure example:missing",
    "place jigsaw example:missing example:target 1",
    "execute as @e[type=cow,limit=1,sort=nearest] run random roll 1..10 example:roll",
    "execute as @a[name=Observer] run random roll 1..10 example:roll",
    // `/test`：选择器在解析期按 `test_instance` 表核对，找不到时的反馈和上下文行；没有测试在跑
    // 时的 `stop` 和 `runfailed`。要放结构、查测试方块的子命令假世界里跑不了。
    // `/test`: selectors are checked against the `test_instance` table while parsing, with the
    // feedback and context line of a miss; `stop` and `runfailed` with nothing running. The
    // subcommands placing structures or looking up test blocks cannot run in the fake level.
    "test run nothing:*",
    "test run minecraft:missing",
    "test locate nothing:*",
    "test verify nothing:*",
    "test stop",
    "test runfailed",
    "test runmultiple minecraft:missing 2",
    "execute store result score #total result run test stop",
    "execute store result score #total result run test run nothing:*",
    "test run missing",
    "test run *:nothing 2",
    "execute if entity @s run test verify nothing:*",
    "test run",
];

/// 三个维度的题（Java 侧 `DimensionCommandCases.CASES`，两边同一份）：`/execute in`、跨维度和
/// 限定世界的选择器、`at` 换维度、`/clone` 跨维度、`/forceload` 在下界、`/time` 的缺省时钟。
///
/// The three-dimension cases (the Java side's `DimensionCommandCases.CASES`, the same list):
/// `/execute in`, cross-dimension and world-limited selectors, `at` switching dimensions,
/// cross-dimension `/clone`, `/forceload` in the nether and `/time`'s default clock.
const DIMENSION_SCENARIOS: &[&str] = &[
    "execute in minecraft:the_nether run waypoint modify @s color red ;; execute in minecraft:the_nether store result score #total result run waypoint list",
    "execute in minecraft:the_nether run setblock 4 64 6 stone",
    "execute in minecraft:the_end run setblock 4 64 6 stone",
    "execute in minecraft:the_nether run setblock 4 -60 6 stone",
    "execute in minecraft:the_nether if dimension minecraft:the_nether run setblock 4 64 6 stone",
    "execute in minecraft:the_nether unless dimension minecraft:overworld run setblock 4 64 6 stone",
    "execute as @e[type=cow] at @s run setblock ~ ~1 ~ stone",
    "execute as @e[type=cow,limit=2] at @s run setblock ~ ~1 ~ stone",
    "execute as @e[type=cow,sort=furthest,limit=1] at @s run setblock ~ ~1 ~ stone",
    "execute in minecraft:the_nether positioned 2 64 2 as @e[type=cow,sort=nearest,limit=1] at @s run setblock ~ ~1 ~ stone",
    "execute in minecraft:the_nether if entity @e[type=cow,distance=..1000] run setblock 4 64 6 stone",
    "execute in minecraft:the_nether store result score #total result if entity @e[type=cow]",
    "execute in minecraft:the_nether store result score #total result if entity @e[type=cow,distance=..1000]",
    "execute store result score #total result if entity @e[type=cow,distance=..1000]",
    "execute at @e[type=cow,sort=furthest,limit=1] if dimension minecraft:the_nether run setblock 4 64 6 stone",
    "execute as @e[type=cow,sort=furthest,limit=1] if dimension minecraft:the_nether run setblock 4 64 6 stone",
    "execute in minecraft:the_nether run summon minecraft:cow 1 64 1",
    "execute in minecraft:the_nether run forceload add 0 0",
    "execute in minecraft:the_nether run forceload add 0 0 ;; forceload query 0 0",
    "execute in minecraft:the_nether run forceload add 0 0 ;; execute in minecraft:the_nether run forceload query 0 0",
    "execute in minecraft:the_nether run forceload add 0 0 ;; execute in minecraft:the_nether run forceload query",
    "execute in minecraft:the_nether run setblock 2 64 2 stone ;; clone from minecraft:the_nether 2 64 2 2 64 2 to minecraft:overworld 4 -60 6",
    "execute in minecraft:the_nether run setblock 2 64 2 stone ;; clone from minecraft:the_nether 2 64 2 2 64 2 4 -60 6",
    "setblock 4 -60 6 stone ;; clone 4 -60 6 4 -60 6 to minecraft:the_nether 4 64 6",
    "execute in minecraft:the_nether run clone 2 64 2 2 64 2 to minecraft:the_end 4 64 6",
    "execute in minecraft:the_nether run time query time",
];

/// 三维度题的九个观测值，顺序和 Java 侧的 JSON 字段一致。
///
/// The nine observations of a three-dimension case, in the Java JSON field order.
const DIMENSION_FIELDS: [&str; 9] = [
    "overworld",
    "overworld_cows",
    "nether",
    "end",
    "alive",
    "nether_cows",
    "forced",
    "score",
    "feedback",
];

/// Java 侧 `GiveClearCases.CASES` 的题数。
///
/// The number of cases in the Java side's `GiveClearCases.CASES`.
const GIVE_CLEAR_CASES: usize = 25;

#[derive(Debug)]
struct Options {
    show: usize,
    break_self_test: bool,
    break_group: Option<String>,
    /// 只跑命令方块那一段（Java 侧 `commandblocks` 模式）。
    /// Only the command block part (the Java side's `commandblocks` mode).
    command_blocks_only: bool,
    dialogs_only: bool,
    /// 只跑 `/give`、`/clear` 那一段（Java 侧 `giveclear` 模式）。
    /// Only the `/give` and `/clear` part (the Java side's `giveclear` mode).
    give_clear_only: bool,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self, String> {
        let mut options = Self {
            show: 8,
            break_self_test: false,
            break_group: None,
            command_blocks_only: false,
            dialogs_only: false,
            give_clear_only: false,
        };
        let mut args = args.iter();
        while let Some(&arg) = args.next() {
            match arg {
                "--show" => {
                    options.show = args.next().ok_or(USAGE)?.parse().map_err(|_| USAGE)?;
                }
                "--break-self-test" => options.break_self_test = true,
                "--dialogs-only" => options.dialogs_only = true,
                "--command-blocks-only" => options.command_blocks_only = true,
                "--give-clear-only" => options.give_clear_only = true,
                "--break-group" => {
                    options.break_group = Some((*args.next().ok_or(USAGE)?).to_owned());
                }
                _ => return Err(USAGE.to_owned()),
            }
        }
        Ok(options)
    }
}

pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let options = Options::parse(args)?;
    let only = [
        options.dialogs_only,
        options.command_blocks_only,
        options.give_clear_only,
    ];
    if only.iter().filter(|&&set| set).count() > 1 {
        return Err(USAGE.to_owned());
    }
    if options.dialogs_only {
        command.arg("dialogs");
    } else if options.command_blocks_only {
        command.arg("commandblocks");
    } else if options.give_clear_only {
        command.arg("giveclear");
    }
    let output = command
        .output()
        .map_err(|error| format!("cannot run java: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "ExecuteOracle.java failed: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    // 设了 `EXECUTE_ORACLE_TRACE` 时把官方侧的反馈原文和异常栈原样转出来。
    // With `EXECUTE_ORACLE_TRACE` set, pass through the official side's raw feedback
    // and stack traces.
    if std::env::var_os("EXECUTE_ORACLE_TRACE").is_some() {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|error| format!("oracle stdout is not UTF-8: {error}"))?;
    let mut cases = 0usize;
    let mut foreign_seen = false;
    let mut dialog_cases = 0;
    let mut give_clear_cases = 0;
    let mut command_block_cases = Vec::new();
    let mut dimension_cases: Vec<String> = Vec::new();
    let mut mismatches = Vec::new();
    for line in text
        .lines()
        .filter(|line| line.trim_start().starts_with('{'))
    {
        let value: Json =
            serde_json::from_str(line).map_err(|error| format!("bad oracle line: {error}"))?;
        match value.get("type").and_then(Json::as_str) {
            Some("header") => {
                if value.get("version").and_then(Json::as_str)
                    != Some(mc_bamboo_data::version::GAME_VERSION)
                {
                    return Err("oracle version does not match the generated data".to_owned());
                }
            }
            Some("foreign_waypoint") => {
                foreign_seen = true;
                let ours = serde_json::json!(mc_bamboo_game::command::replay_foreign_waypoint());
                if value["batches"] != ours {
                    mismatches.push(format!(
                        "foreign waypoint: java {}, rust {ours}",
                        value["batches"]
                    ));
                }
                println!(
                    "foreign waypoint: {} packet batches",
                    ours.as_array().map_or(0, Vec::len)
                );
            }
            Some("waypoint") => {
                let steps = value["steps"].as_array().ok_or("missing waypoint steps")?;
                let lines: Vec<_> = steps
                    .iter()
                    .map(|v| v["line"].as_str().ok_or("missing command"))
                    .collect::<Result<_, _>>()?;
                if lines.len() != 34 {
                    return Err("missing waypoint commands".to_owned());
                }
                let ours = mc_bamboo_game::command::replay_waypoints(&lines);
                for (expected, ours) in steps
                    .iter()
                    .zip(ours["steps"].as_array().ok_or("missing replay steps")?)
                {
                    if expected != ours {
                        mismatches.push(format!("waypoint: java {expected}, rust {ours}"));
                    }
                }
                println!("waypoint commands and packet bytes: {} cases", steps.len());
            }
            Some("post_effects") => {
                let steps = value["steps"]
                    .as_array()
                    .ok_or("missing post effect steps")?;
                let lines: Vec<_> = steps
                    .iter()
                    .map(|v| v["line"].as_str().ok_or("missing command"))
                    .collect::<Result<_, _>>()?;
                if lines.len() != 10 {
                    return Err("missing post effect commands".to_owned());
                }
                let ours = mc_bamboo_game::command::replay_post_effects(&lines);
                if ours != value {
                    mismatches.push(format!("post effects: java {value}, rust {ours}"));
                }
                println!(
                    "post effect commands and packet bytes: {} cases",
                    steps.len()
                );
            }
            Some("give_clear") => {
                let input = value["line"]
                    .as_str()
                    .ok_or("give and clear line missing its case")?;
                let ours = replay_give_clear_on_large_stack(input)?;
                if ours != value {
                    let fields: Vec<String> = value
                        .as_object()
                        .into_iter()
                        .flatten()
                        .filter(|(key, expected)| ours.get(key.as_str()) != Some(*expected))
                        .map(|(key, expected)| {
                            format!("{key}: java {expected}, rust {}", ours[key])
                        })
                        .collect();
                    mismatches.push(format!("give/clear {input}: {}", fields.join("; ")));
                }
                give_clear_cases += 1;
            }
            Some("dialog") => {
                let input = value["line"]
                    .as_str()
                    .ok_or("dialog line missing command")?;
                let ours = mc_bamboo_game::command::replay_dialog_command(input);
                if ours != value {
                    mismatches.push(format!("dialog: java {value}, rust {ours}"));
                }
                dialog_cases += 1;
            }
            Some("case") => {
                let input = value
                    .get("input")
                    .and_then(Json::as_str)
                    .ok_or("case line missing input")?;
                let expected = effects(&value)?;
                let mut ours = replay_on_large_stack(input)?;
                if options.break_self_test && cases == 0 {
                    ours[0] ^= 1;
                }
                if let Some(group) = &options.break_group
                    && let Some((_, matches, field)) =
                        BREAK_GROUPS.iter().find(|(name, _, _)| name == group)
                    && matches(input)
                {
                    // 故意改坏这一类的一个字段：正常比较会在下面报出差异。
                    ours[*field] = ours[*field].wrapping_add(1);
                }
                cases += 1;
                if ours != expected {
                    mismatches.push(format!("{input}: java {expected:?}, rust {ours:?}"));
                }
            }
            Some("command_block_case") => {
                let (name, mismatch) = crate::command_block_oracle::compare(&value)?;
                mismatches.extend(mismatch);
                command_block_cases.push(name);
            }
            Some("dimension_case") => {
                let input = value
                    .get("input")
                    .and_then(Json::as_str)
                    .ok_or("dimension case line missing input")?;
                let mut expected = [0; 9];
                for (slot, name) in expected.iter_mut().zip(DIMENSION_FIELDS) {
                    *slot = value
                        .get(name)
                        .and_then(Json::as_i64)
                        .and_then(|number| i32::try_from(number).ok())
                        .ok_or_else(|| format!("dimension case line missing {name}"))?;
                }
                let mut ours = replay_dimension_on_large_stack(input)?;
                if options.break_self_test && dimension_cases.is_empty() {
                    ours[0] ^= 1;
                }
                if let Some(group) = &options.break_group
                    && group == "dimensions"
                {
                    // 故意改坏三维度题的下界观测值：正常比较会在下面报出差异。
                    // Corrupt the nether observation of the dimension cases on purpose.
                    ours[2] ^= 1;
                }
                if ours != expected {
                    mismatches.push(format!(
                        "dimension {input}: java {expected:?}, rust {ours:?}"
                    ));
                }
                dimension_cases.push(input.to_owned());
            }
            Some("end") => {}
            other => return Err(format!("unexpected oracle line type {other:?}")),
        }
    }
    if !options.command_blocks_only && !options.give_clear_only {
        if dialog_cases != 10 {
            return Err(format!("expected 10 dialog cases, got {dialog_cases}"));
        }
        println!("dialog commands and packet bytes: {dialog_cases} cases");
    }
    if !options.dialogs_only && !options.command_blocks_only {
        if give_clear_cases != GIVE_CLEAR_CASES {
            return Err(format!(
                "expected {GIVE_CLEAR_CASES} give and clear cases, got {give_clear_cases}"
            ));
        }
        println!("give and clear inventories, cursors, drops and sounds: {give_clear_cases} cases");
    }
    if !options.dialogs_only && !options.command_blocks_only && !options.give_clear_only {
        for scenario in SCENARIOS {
            if !text.contains(&format!("\"input\":{}", quoted(scenario))) {
                return Err(format!("oracle did not emit scenario {scenario}"));
            }
        }
        for scenario in DIMENSION_SCENARIOS {
            if !dimension_cases.iter().any(|emitted| emitted == scenario) {
                return Err(format!("oracle did not emit dimension case {scenario}"));
            }
        }
    }
    if !options.command_blocks_only
        && !options.dialogs_only
        && !options.give_clear_only
        && !foreign_seen
    {
        return Err("missing foreign waypoint packet batches".to_owned());
    }
    for name in crate::command_block_oracle::CASES
        .iter()
        .filter(|_| !options.dialogs_only && !options.give_clear_only)
    {
        if !command_block_cases.iter().any(|emitted| emitted == name) {
            return Err(format!("oracle did not emit command block case {name}"));
        }
    }
    for mismatch in mismatches.iter().take(options.show) {
        println!("{mismatch}");
    }
    let command_blocks = command_block_cases.len();
    let dimensions = dimension_cases.len();
    if mismatches.is_empty() {
        println!(
            "execute-oracle: {cases} commands, {command_blocks} command block cases and \
             {dimensions} dimension cases, all side effects and feedback matched"
        );
        Ok(())
    } else {
        Err(format!(
            "execute-oracle: {} mismatch(es) in {cases} commands, {command_blocks} command \
             block cases and {dimensions} dimension cases",
            mismatches.len()
        ))
    }
}

pub(crate) fn effects(value: &Json) -> Result<[i32; 7], String> {
    let mut out = [0; 7];
    for (index, name) in [
        "stone_4_6",
        "stone_cow_a",
        "stone_cow_b",
        "score",
        "ran",
        "feedback",
        "effects",
    ]
    .iter()
    .enumerate()
    {
        out[index] = value
            .get(name)
            .and_then(Json::as_i64)
            .and_then(|number| i32::try_from(number).ok())
            .ok_or_else(|| format!("case line missing {name}"))?;
    }
    Ok(out)
}

/// 在一个大栈的线程上重放一条命令。debug 构建下命令链的栈帧很大，主线程 1 MB 的栈在第一题
/// 就溢出（合并基线上也一样）；岛线程本来就用大栈。
///
/// Replay one command on a thread with a large stack. In debug builds the command chain's
/// frames are big enough to overflow the 1 MB main-thread stack on the first case (the
/// merge base does too); island threads use a large stack anyway.
pub(crate) fn replay_on_large_stack(input: &str) -> Result<[i32; 7], String> {
    const STACK: usize = 64 << 20;
    let input = input.to_owned();
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            // 重放线程不替哪个世界干活：绑内置表，重放里开的世界自己再绑。
            // The replay thread works for no world: bind the built-in tables; worlds the
            // replay opens bind for themselves.
            let _bound = mc_bamboo_data::world_data::bind_built_in();
            mc_bamboo_game::replay_execute(&input)
        })
        .map_err(|error| format!("cannot start the replay thread: {error}"))?
        .join()
        .map_err(|_| "the replay thread panicked".to_owned())
}

/// 同 [`replay_on_large_stack`]，重放一道三维度题。
///
/// Like [`replay_on_large_stack`], for a three-dimension case.
fn replay_dimension_on_large_stack(input: &str) -> Result<[i32; 9], String> {
    const STACK: usize = 64 << 20;
    let input = input.to_owned();
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            let _bound = mc_bamboo_data::world_data::bind_built_in();
            mc_bamboo_game::replay_dimension_command(&input)
        })
        .map_err(|error| format!("cannot start the replay thread: {error}"))?
        .join()
        .map_err(|_| "the replay thread panicked".to_owned())
}

/// 同 [`replay_dimension_on_large_stack`]，跑一道 `/give`、`/clear` 题。
///
/// Like [`replay_dimension_on_large_stack`], for one `/give` or `/clear` case.
fn replay_give_clear_on_large_stack(input: &str) -> Result<Json, String> {
    const STACK: usize = 64 << 20;
    let input = input.to_owned();
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            let _bound = mc_bamboo_data::world_data::bind_built_in();
            mc_bamboo_game::command::replay_give_clear(&input)
        })
        .map_err(|error| format!("cannot start the replay thread: {error}"))?
        .join()
        .map_err(|_| "the replay thread panicked".to_owned())
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned())
}
