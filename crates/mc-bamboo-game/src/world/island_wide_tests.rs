//! 选实体的命令逐类对照（岛的实施计划 4.5.1 第 7 节）：选择、条件、存结果、计分板、队伍、标签、
//! 传送、骑乘、物品、属性、数据、函数、消息，每一类都在「全部岛坐着」和「全部岛拼成一个」的两份
//! 世界里各跑一遍，比每个岛的内容指纹、随机源、全局状态和每名玩家收到的全部字节。
//!
//! Commands that select entities, class by class (island plan 4.5.1, section 7): selection,
//! conditions, stored results, scores, teams, tags, teleports, riding, items, attributes, data,
//! functions and messages each run in two worlds, one seating every island and one joining them
//! all, comparing each island's content, random sources, the global state and every byte each
//! player receives.

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use mc_bamboo_core::ChunkPos;

use super::{
    island_borrow_tests::{DEEP, Setting, Side, Step, compare, spot},
    island_crossing_tests::{first_of, name_of},
    island_split_tests::{with_stack, with_stacks},
};
use crate::{
    datapack::{DataGeneration, library::FunctionLibrary},
    island::BorrowBreak,
};

/// 场景里的数据包：几个函数和两个谓词。
///
/// The scene's data pack: a few functions and two predicates.
pub(super) fn install_pack(side: &mut Side) {
    use mc_bamboo_loot::{LootData, data::Kind, data::Layers};
    let mut layers = Layers::default();
    layers.layer_mut(Kind::Predicate).insert(
        "t:cow".to_owned(),
        r#"{"type":"minecraft:entity_properties","entity":"this","predicate":{"minecraft:entity_type":"minecraft:cow"}}"#,
    );
    layers.layer_mut(Kind::Predicate).insert(
        "t:chance".to_owned(),
        r#"{"type":"minecraft:random_chance","chance":0.5}"#,
    );
    let packs = &mut side.scene.server.world.master.global.packs;
    packs.data = Arc::new(DataGeneration {
        id: packs.data.id + 1,
        functions: FunctionLibrary::from_sources(
            &[
                (
                    "t:mark",
                    "tag @e[type=cow] add marked\n\
                     execute as @e[tag=marked] at @s run setblock ~ ~3 ~ minecraft:stone\n\
                     scoreboard players add @e[type=cow] hits 1\n\
                     execute store result score #cows hits if entity @e[type=cow]\n\
                     execute if score #cows hits matches 2.. run kill @e[type=item]\n\
                     tellraw @a {\"selector\":\"@e[tag=marked]\"}",
                ),
                (
                    "t:here",
                    "setblock ~ ~3 ~ minecraft:glass\n\
                     tag @s add visited\n\
                     scoreboard players operation #sum hits += @s hits",
                ),
                (
                    "t:near",
                    "return run execute if entity @e[type=cow,distance=..5]",
                ),
                ("t:count", "scoreboard players set @s hits 4\nreturn 7"),
                ("t:fail", "tag @e[tag=visited] remove visited\nreturn fail"),
                (
                    "t:each",
                    "execute as @e[type=cow] at @s run function t:here\n\
                     execute as @e[type=cow] at @s if function t:near run function t:count\n\
                     execute store success score #failed hits run function t:fail",
                ),
                ("t:named", "$tag @e[type=$(kind)] add $(tag)"),
                // 在一个岛上改了分数，换到别的岛上接着读。
                // Change a score on one island, then read it on another.
                (
                    "t:turn",
                    "setblock ~ ~3 ~ minecraft:glass\n\
                     scoreboard players add #turn hits 1\n\
                     setblock ~ ~3 ~ minecraft:stone\n\
                     execute if score #turn hits matches 2.. run setblock ~ ~4 ~ minecraft:stone",
                ),
            ],
            &[("t:both", &["t:mark", "t:each"])],
        ),
        loot: Arc::new(LootData::new(Arc::default(), layers)),
        ..Default::default()
    });
    packs.post_reload = false;
    side.scene.server.world.publish_global();
}

/// 三组里交错着生成的一群实体，都带 `herd` 标签：编号在岛之间来回跳，按编号归并才对得上。
///
/// A herd spawned back and forth over the three groups, all tagged `herd`: ids alternate
/// between islands, so only merging by id gets the order right.
fn herd(centers: &[ChunkPos]) -> Step {
    let c = |group, x, dy, z| spot(centers, group, x, dy, z);
    let mut out = Vec::new();
    for (index, group) in [2, 0, 1, 0, 2, 1].into_iter().enumerate() {
        let x = 2 + index as i32;
        out.push(format!(
            "summon minecraft:cow {} {{Tags:[\"herd\"],NoAI:1b}}",
            c(group, x, 1, 3)
        ));
        out.push(format!(
            "summon minecraft:armor_stand {} {{Tags:[\"herd\",\"stand\"]}}",
            c(group, x, 1, 5)
        ));
        out.push(format!(
            "summon minecraft:item {} {{Item:{{id:\"minecraft:stone\",count:3}},PickupDelay:32767s,Tags:[\"herd\"]}}",
            c(group, x, 1, 7)
        ));
    }
    out.push(format!(
        "summon minecraft:oak_boat {} {{Tags:[\"herd\"],Passengers:[{{id:\"minecraft:pig\",Tags:[\"rider\"],NoAI:1b}}]}}",
        c(1, 11, 1, 11)
    ));
    Step::Tick(out)
}

/// 第 1 组已加载区块外面一个区块里的一格，哪个岛都没加载它。
/// A block one chunk past group 1's loaded ground, which no island has loaded.
pub(super) fn gap(centers: &[ChunkPos]) -> String {
    let chunk = ChunkPos::new(centers[1].x + 5, centers[1].z);
    let pos = super::island_split_tests::at(chunk, 3, super::island_split_tests::Y + 1, 3);
    format!("{} {} {}", pos.x, pos.y, pos.z)
}

/// 这一步把东西放到或者看向没有岛加载的地方。
/// Whether this step puts something, or looks, where no island is loaded.
pub(super) fn off_the_ground(centers: &[ChunkPos], step: &Step) -> bool {
    let gap = gap(centers);
    let mut lines = step.lines().iter();
    lines.any(|line| line.contains(&gap) || line.contains("100000"))
}

/// 每一类选实体的命令，一类一串；坐标和玩家名按 `centers` 的岛布局。
///
/// Every class of entity-selecting command, one run per class, for the layout of `centers`.
fn wide_cases(
    centers: &[ChunkPos],
    names: &BTreeMap<usize, String>,
) -> Vec<(&'static str, Vec<Step>)> {
    let c = |group, x, dy, z| spot(centers, group, x, dy, z);
    let n = |group| names.get(&group).cloned().unwrap_or_default();
    let console = |lines: &[&str]| -> Vec<Step> {
        lines
            .iter()
            .map(|line| Step::Console((*line).to_owned()))
            .collect()
    };
    let chest = |group| c(group, 4, 1, 12);
    let chests = || {
        Step::Tick(
            (0..3)
                .map(|group| {
                    format!(
                        "setblock {} minecraft:chest{{Items:[{{Slot:0b,id:\"minecraft:apple\",count:{}}}]}}",
                        chest(group),
                        group + 2
                    )
                })
                .collect(),
        )
    };
    let start = |mut steps: Vec<Step>| {
        steps.insert(0, herd(centers));
        steps
    };
    let gap = gap(centers);
    let mut out: Vec<(&'static str, Vec<Step>)> = Vec::new();

    out.push((
        "conditions",
        start({
            let mut steps = vec![chests()];
            steps.extend(console(&[
                "execute if entity @e[tag=herd]",
                "execute unless entity @e[tag=herd]",
                "execute if entity @e[tag=herd,limit=2]",
                "execute as @a at @s if entity @e[tag=herd,distance=..16]",
                "execute as @a at @s if entity @e[distance=..5] run tag @s add near",
                "execute if entity @e[tag=herd] run say herd",
                "execute unless entity @e[tag=nobody] run say nobody",
                "execute as @e[tag=herd] at @s if block ~ ~-1 ~ #minecraft:dirt",
                "execute as @e[tag=herd] at @s if block ~ ~-1 ~ minecraft:grass_block run setblock ~ ~4 ~ minecraft:stone",
                "execute as @e[tag=herd] at @s unless block ~ ~4 ~ minecraft:air run setblock ~ ~4 ~ minecraft:air",
                "execute as @e[tag=herd] at @s if biome ~ ~ ~ minecraft:plains",
                "execute as @e[tag=herd] at @s if loaded ~ ~ ~",
                "execute as @e[tag=herd] at @s positioned ~100000 ~ ~ if loaded ~ ~ ~",
                "execute as @e[tag=herd] at @s if dimension minecraft:overworld",
                "execute as @e[tag=herd] at @s unless dimension minecraft:overworld run kill",
                "execute as @e[tag=herd] at @s if predicate t:cow run setblock ~ ~3 ~ minecraft:glass",
                "execute as @e[predicate=t:cow] at @s run setblock ~ ~3 ~ minecraft:stone",
                "execute as @e[tag=herd,predicate=t:chance] run tag @s add chosen",
                "tag @e[tag=herd,predicate=t:chance,limit=3] add few",
                "execute as @e[tag=herd] at @s if predicate t:chance run setblock ~ ~5 ~ minecraft:stone",
                "execute as @e[tag=herd] at @s if predicate {type:\"minecraft:location_check\",predicate:{block:{blocks:\"minecraft:air\"}}}",
                "execute if items entity @e[type=item] contents minecraft:stone",
                "execute as @e[type=item] if items entity @s contents minecraft:stone run tag @s add stone",
                "execute if slots entity @e[tag=herd] container.0",
                "execute as @e[tag=herd] if data entity @s Tags[0]",
                "execute if data entity @e[type=cow,tag=herd,limit=1] Health",
                "execute as @e[nbt={Tags:[\"stone\"]}] at @s run setblock ~ ~1 ~ minecraft:glass",
            ]));
            for group in 0..3 {
                steps.push(Step::Console(format!(
                    "execute if items block {} container.* minecraft:apple",
                    chest(group)
                )));
                steps.push(Step::Console(format!(
                    "execute if data block {} Items[0].count run setblock {} minecraft:stone",
                    chest(group),
                    c((group + 1) % 3, 9, 1, 9)
                )));
            }
            steps.push(Step::Console(format!(
                "execute if blocks {} {} {} all",
                c(0, 2, 0, 2),
                c(0, 6, 1, 6),
                c(1, 2, 0, 2)
            )));
            steps.push(Step::Console(format!(
                "execute if blocks {} {} {} masked run setblock {} minecraft:stone",
                c(1, 9, 0, 9),
                c(1, 10, 1, 10),
                c(2, 9, 0, 9),
                c(0, 9, 2, 9)
            )));
            steps
        }),
    ));

    out.push((
        "chains",
        start(console(&[
            "execute as @e[tag=herd] run execute at @s run execute positioned ~ ~2 ~ run setblock ~ ~ ~ minecraft:stone",
            "execute as @e[tag=herd,type=cow] at @s rotated 90 0 positioned ^ ^1 ^2 run setblock ~ ~ ~ minecraft:gold_block",
            "execute as @e[tag=herd,type=cow] at @s facing entity @e[tag=stand,sort=nearest,limit=1] feet run tp @s ^ ^ ^0.5",
            "execute as @e[tag=herd] at @s anchored eyes positioned ^ ^2 ^1 run setblock ~ ~ ~ minecraft:glass",
            "execute at @e[tag=herd] align xyz run summon minecraft:marker ~ ~ ~ {Tags:[\"mark\"]}",
            "execute as @e[tag=rider] on vehicle run tag @s add ridden",
            "execute as @e[tag=ridden] on passengers run tag @s add passenger",
            "execute as @e[tag=passenger] on vehicle at @s run setblock ~ ~3 ~ minecraft:stone",
            "execute as @e[tag=herd] on controller run say controlled",
            "execute as @e[type=cow,tag=herd] at @s summon minecraft:pig run tag @s add fresh",
            "execute as @e[tag=fresh] at @s run setblock ~ ~4 ~ minecraft:stone",
            "execute as @e[tag=herd] at @s positioned over motion_blocking run setblock ~ ~ ~ minecraft:stone",
            "execute as @e[tag=herd] positioned as @a[sort=nearest,limit=1] run setblock ~ ~3 ~ minecraft:stone",
            "execute as @e[type=cow,tag=herd] at @s rotated as @a[limit=1] positioned ^ ^ ^1 run summon minecraft:marker",
            "execute as @e[tag=herd,limit=3] in minecraft:the_nether run setblock ~ ~ ~ minecraft:stone",
            "execute as @e[tag=herd,limit=3] in minecraft:the_nether run tag @s add nether",
            "execute as @e[tag=herd] at @s run execute as @e[type=cow,distance=..3] run tag @s add close",
            "execute as @e[type=cow,tag=herd] at @s as @a[sort=nearest,limit=1] run setblock ~ ~5 ~ minecraft:stone",
            "execute at @a run execute as @e[type=cow,sort=nearest,limit=1] at @s run setblock ~ ~6 ~ minecraft:stone",
            // 十九个再分十九个，三百多条分叉。 / Nineteen times nineteen, over three hundred branches.
            "execute as @e[tag=herd] at @e[tag=herd] run setblock ~ ~7 ~ minecraft:glass",
            "execute as @e[tag=herd] as @e[tag=herd] at @s if entity @e[tag=herd,distance=..3]",
        ])),
    ));

    out.push((
        "relations",
        start({
            let mut steps = vec![Step::Tick(vec![
                format!("damage @e[type=cow,tag=herd,limit=1] 1 minecraft:mob_attack by {}", n(0)),
                format!(
                    "execute positioned {} run damage @e[type=cow,tag=herd,sort=nearest,limit=1] 1 minecraft:mob_attack by {}",
                    c(1, 8, 1, 3),
                    n(2)
                ),
            ])];
            steps.extend(console(&[
                "execute as @e[type=cow,tag=herd] on attacker run say attacked",
                "execute as @e[type=cow,tag=herd] on attacker at @s run setblock ~ ~4 ~ minecraft:stone",
                "execute as @e[tag=herd] on origin run say origin",
                "execute as @e[tag=herd] on leasher run say leasher",
                "execute as @e[tag=herd] on target run say target",
                "execute as @e[tag=herd] on owner run say owner",
            ]));
            steps
        }),
    ));

    out.push((
        "store",
        start({
            let mut steps = vec![chests()];
            steps.extend(console(&[
                "scoreboard objectives add hits dummy",
                "scoreboard objectives setdisplay sidebar hits",
                "execute store result score @e[tag=herd] hits if entity @e[tag=herd]",
                "execute as @e[tag=herd] store result score @s hits run data get entity @s Pos[0]",
                "execute store success score #killed hits run kill @e[tag=nobody]",
                "execute store result score #marked hits run tag @e[tag=stand] add marked",
                "execute as @e[tag=stand] store result entity @s Rotation[0] float 1 run scoreboard players get #marked hits",
                "execute store result entity @e[tag=stand,limit=1,sort=furthest] Rotation[1] float 0.5 if entity @e[type=item]",
                "execute store result storage t:s herd int 2 if entity @e[tag=herd]",
                "bossbar add t:b \"herd\"",
                "bossbar set t:b players @a",
                "execute store result bossbar t:b max if entity @e[tag=herd]",
                "execute store result bossbar t:b value if entity @e[type=cow,tag=herd]",
                "execute as @e[type=cow,tag=herd] at @s store result score @s hits run fill ~ ~3 ~ ~1 ~3 ~1 minecraft:glass",
                "execute as @e[type=cow,tag=herd] store success score @s hits at @s run setblock ~ ~3 ~ minecraft:stone",
            ]));
            for group in 0..3 {
                steps.push(Step::Console(format!(
                    "execute store result block {} Items[0].count int 1 if entity @e[type=cow,tag=herd]",
                    chest(group)
                )));
                steps.push(Step::Console(format!("data get block {} Items[0].count", chest(group))));
            }
            steps
        }),
    ));

    out.push((
        "scores",
        start(console(&[
            "scoreboard objectives add hits dummy",
            "scoreboard objectives add worn dummy",
            "scoreboard objectives setdisplay sidebar hits",
            "scoreboard players set @e[tag=herd] hits 3",
            "scoreboard players add @e[type=cow,tag=herd,limit=2] hits 1",
            "scoreboard players remove @e[tag=stand,sort=furthest,limit=2] hits 2",
            "scoreboard players operation @e[tag=herd] worn = @e[type=cow,limit=1] hits",
            "scoreboard players operation @e[type=cow,tag=herd] hits += @e[tag=stand] hits",
            "scoreboard players get @e[tag=herd,limit=1] hits",
            "execute as @e[scores={hits=4..}] run say many",
            "execute as @e[scores={hits=4..}] at @s run setblock ~ ~3 ~ minecraft:stone",
            "execute if score @e[type=cow,limit=1] hits > @e[tag=stand,limit=1] hits run say more",
            "execute as @e[tag=herd] if score @s hits matches 4.. run scoreboard players set @s worn 9",
            "scoreboard players reset @e[tag=stand] worn",
            "kill @e[scores={hits=4..}]",
            "scoreboard players list",
            "scoreboard players set @a hits 5",
            "scoreboard players operation @a hits -= @e[tag=stand] hits",
        ])),
    ));

    out.push((
        "teams",
        start(console(&[
            "team add red",
            "team modify red color red",
            "team add blue",
            "team join red @e[tag=herd]",
            "team join blue @a",
            "team list red",
            "execute if entity @e[team=red]",
            "execute as @e[team=red,type=cow] at @s run setblock ~ ~3 ~ minecraft:stone",
            "execute as @e[team=red,limit=2] run teammsg hello",
            "team leave @e[tag=stand]",
            "team list red",
            "kill @e[team=red,type=item]",
            "team list red",
            "execute as @e[team=!red,tag=herd] run tag @s add free",
            "team empty red",
            "team remove blue",
        ])),
    ));

    out.push((
        "tags",
        start(console(&[
            "tag @e[type=cow] add seen",
            "tag @e[tag=seen] add seen",
            "tag @e[tag=seen,limit=2] remove seen",
            "tag @e[tag=herd,sort=random,limit=3] add lucky",
            "execute as @e[tag=lucky] at @s run setblock ~ ~3 ~ minecraft:stone",
            "tag @e[tag=herd] list",
            "tag @e[type=cow,limit=1] list",
            "tag @e[tag=!herd] add wild",
            "tag @a add player",
            "tag @e[tag=player] list",
            "tag @e add all",
            "kill @e[tag=lucky]",
        ])),
    ));

    out.push((
        "kills",
        start({
            let mut steps = vec![
                Step::Console(format!(
                    "loot spawn {} loot minecraft:blocks/diamond_ore",
                    c(1, 3, 1, 9)
                )),
                Step::Console(format!(
                    "loot spawn {} loot minecraft:blocks/diamond_ore",
                    c(2, 3, 1, 9)
                )),
                Step::Player(0, "kill @e[type=item,limit=2]".to_owned()),
                Step::Player(1, "kill @e[type=item,sort=nearest,limit=2]".to_owned()),
                Step::Player(2, "kill @e[type=item]".to_owned()),
            ];
            steps.extend(console(&[
                "execute as @e[tag=stand] at @s run kill @e[type=cow,sort=nearest,limit=1]",
                "kill @e[tag=ridden]",
                "kill @e[type=oak_boat]",
                "kill @e[tag=rider]",
                "damage @e[tag=stand,limit=1] 1 minecraft:arrow",
                "execute as @e[tag=stand] run damage @s 100 minecraft:generic",
                "kill @e[type=!player]",
                "kill @e[type=!player]",
            ]));
            steps
        }),
    ));

    out.push((
        "moves",
        start({
            let mut steps = console(&[
                "execute as @e[type=cow,tag=herd] at @s run tp @s ~ ~2 ~",
                "execute as @e[type=cow,tag=herd] at @s run tp @s ~ ~ ~ 45 10",
                "tp @e[tag=stand] @e[type=cow,sort=furthest,limit=1]",
                "execute as @e[tag=stand] at @s run setblock ~ ~3 ~ minecraft:stone",
                "execute as @e[type=cow,tag=herd] at @s run teleport @s ~ ~1 ~",
            ]);
            steps.extend([
                Step::Console(format!("tp @e[type=cow,tag=herd] {}", c(0, 5, 1, 5))),
                Step::Console(format!("tp @e[type=cow,tag=herd] {}", n(1))),
                Step::Console(
                    "execute as @e[type=cow,tag=herd] at @s run setblock ~ ~3 ~ minecraft:stone"
                        .to_owned(),
                ),
                Step::Player(2, "tp @e[type=item] @s".to_owned()),
                Step::Console(format!(
                    "tp @e[tag=stand] {} facing entity {}",
                    c(2, 5, 1, 5),
                    n(0)
                )),
                Step::Console(format!("tp @e[type=oak_boat] {}", c(2, 9, 1, 9))),
                Step::Console(format!("tp @e[tag=rider] {}", c(0, 9, 1, 9))),
                Step::Console(format!("tp @e[type=cow,tag=herd,limit=2] {gap}")),
                Step::Console(
                    "execute as @e[type=cow,tag=herd] at @s run tag @s add moved".to_owned(),
                ),
                Step::Console("tp @e[type=cow,tag=herd,limit=1] 100000 -60 100000".to_owned()),
                Step::Console(format!("tp @e[tag=moved] {}", c(1, 5, 1, 9))),
                Step::Console("kill @e[tag=moved]".to_owned()),
                Step::Tick(vec![
                    format!("tp {} {}", n(0), c(1, 5, 2, 5)),
                    format!("tp @e[tag=stand] {}", n(0)),
                    format!(
                        "execute at {} run setblock ~ ~4 ~ minecraft:gold_block",
                        n(0)
                    ),
                    format!("tp @e[type=item,limit=1] {}", n(0)),
                ]),
                Step::Tick(vec![
                    format!("tp @a {}", c(2, 5, 2, 5)),
                    "execute as @a at @s run setblock ~ ~5 ~ minecraft:gold_block".to_owned(),
                    format!("tp {} {}", n(1), c(1, 5, 2, 5)),
                ]),
            ]);
            steps
        }),
    ));

    out.push((
        "riding",
        start(vec![
            Step::Console(
                "ride @e[type=cow,tag=herd,limit=1] mount @e[type=oak_boat,limit=1]".to_owned(),
            ),
            Step::Console("ride @e[tag=rider,limit=1] dismount".to_owned()),
            Step::Console(format!("ride {} mount @e[type=oak_boat,limit=1]", n(0))),
            Step::Console(format!(
                "execute as {} on vehicle at @s run setblock ~ ~4 ~ minecraft:stone",
                n(0)
            )),
            Step::Console(format!("tp @e[type=oak_boat] {}", c(2, 9, 1, 9))),
            Step::Console("execute as @e[type=oak_boat] on passengers run say aboard".to_owned()),
            Step::Console(format!("tp @e[type=oak_boat] {}", c(0, 9, 1, 9))),
            Step::Console(format!("gamemode spectator {}", n(0))),
            Step::Console(format!("gamemode creative {}", n(0))),
            Step::Console(format!("ride {} mount @e[type=oak_boat,limit=1]", n(2))),
            Step::Console(format!("ride {} dismount", n(2))),
            Step::Console(format!("ride {} mount @e[type=oak_boat,limit=1]", n(1))),
            Step::Console("kill @e[type=oak_boat]".to_owned()),
            Step::Console(
                "ride @e[tag=stand,limit=1] mount @e[type=cow,sort=furthest,limit=1]".to_owned(),
            ),
            Step::Console("execute as @e[tag=stand] on vehicle run kill @s".to_owned()),
        ]),
    ));

    out.push((
        "items",
        start({
            let mut steps = vec![chests()];
            steps.extend(console(&[
                "item replace entity @e[tag=stand] armor.head with minecraft:diamond_helmet",
                "item replace entity @e[tag=stand,limit=1] weapon.mainhand with minecraft:stone_sword",
                "item replace entity @e[type=cow,tag=herd] armor.head from entity @e[tag=stand,limit=1] armor.head",
                "execute if items entity @e[tag=stand] armor.head minecraft:diamond_helmet",
                "item modify entity @e[tag=stand] armor.head {type:\"minecraft:set_count\",count:1}",
                "enchant @e[tag=stand] minecraft:sharpness 2",
                "execute as @e[tag=stand] at @s run loot spawn ~ ~2 ~ mine ~ ~-1 ~ minecraft:diamond_pickaxe",
                "execute as @e[tag=stand] at @s run loot replace entity @s armor.legs loot minecraft:blocks/diamond_ore",
                "execute as @e[type=cow,tag=herd] at @s run loot spawn ~ ~2 ~ kill @s",
                "loot give @a kill @e[type=cow,tag=herd,sort=furthest,limit=1]",
            ]));
            steps.extend([
                Step::Console(format!("item replace block {} container.3 from entity @e[tag=stand,limit=1] armor.head", chest(1))),
                Step::Console(format!("item replace entity @e[tag=stand] armor.chest from block {} container.0", chest(2))),
                Step::Console(format!("item replace block {} container.4 from block {} container.0", chest(0), chest(1))),
                Step::Console(format!("loot insert {} mine {} minecraft:diamond_pickaxe", chest(2), c(0, 3, -1, 3))),
                Step::Console(format!("loot insert {} kill @e[type=cow,limit=1]", chest(1))),
                Step::Console(format!("loot give {} mine {}", n(2), chest(0))),
                Step::Console(format!("give {} minecraft:stone 3", n(1))),
            ]);
            steps
        }),
    ));

    out.push((
        "bodies",
        start({
            let mut steps = console(&[
                "execute as @e[type=cow,tag=herd] run attribute @s minecraft:max_health base set 20",
                "attribute @e[type=cow,tag=herd,limit=1] minecraft:max_health get",
                "execute as @e[type=cow,tag=herd] run attribute @s minecraft:max_health modifier add t:m 2 add_value",
                "attribute @e[type=cow,tag=herd,sort=furthest,limit=1] minecraft:max_health modifier value get t:m",
                "rotate @e[tag=herd,limit=1] 90 0",
                "execute as @e[tag=herd] run rotate @s 45 10",
                "execute as @e[tag=stand] run rotate @s facing entity @e[type=cow,limit=1] eyes",
                "execute as @e[tag=herd] at @s run rotate @s ~10 ~",
                "swing @e[tag=herd]",
                "swing @e[tag=stand] offhand",
                "effect give @e[tag=herd] minecraft:glowing 5",
                "execute as @e[tag=herd] run effect give @s minecraft:speed 5 1",
                "effect clear @e[type=cow,tag=herd] minecraft:speed",
                "effect clear @e[tag=herd]",
            ]);
            steps.push(Step::Console(format!(
                "rotate @e[type=cow,limit=1] facing {}",
                c(2, 5, 1, 5)
            )));
            steps.push(Step::Console(format!(
                "rotate {} facing entity @e[type=cow,tag=herd,limit=1]",
                n(1)
            )));
            steps
        }),
    ));

    out.push((
        "data",
        start({
            let mut steps = vec![chests()];
            steps.extend(console(&[
                "data get entity @e[tag=herd,limit=1]",
                "data get entity @e[tag=herd,limit=1,sort=furthest] Pos",
                "execute as @e[tag=herd] run data get entity @s Pos[1] 10",
                "execute as @e[type=cow,tag=herd] run data merge entity @s {Health:5f}",
                "execute as @e[tag=stand] run data modify entity @s Rotation[0] set value 30f",
                "data modify entity @e[type=item,limit=1] Item.count set value 9",
                "data modify storage t:s from set from entity @e[type=cow,limit=1,sort=furthest] Health",
                "execute as @e[tag=herd] run data modify storage t:s list append from entity @s Tags[0]",
                "data get storage t:s list",
                "execute as @e[tag=stand] run data modify entity @s Pos set from entity @e[type=cow,tag=herd,limit=1] Pos",
                "execute as @e[tag=stand] at @s run setblock ~ ~3 ~ minecraft:stone",
                "execute as @e[type=cow,tag=herd] run data remove entity @s Tags[1]",
                "scoreboard objectives add worth dummy",
                "scoreboard players set @e[type=cow,tag=herd] worth 3",
                "compute entity @e[type=cow,tag=herd,sort=furthest,limit=1] integer {type:\"score\",target:\"target_entity\",score:\"worth\"}",
                "execute as @e[type=cow,tag=herd] at @s run compute default float {type:\"uniform\",min:0,max:1}",
                "execute as @e[tag=stand] store result entity @s Rotation[0] float 1 run compute default integer {type:\"uniform\",min:0,max:90}",
            ]));
            for group in 0..3 {
                let oven = c(group, 6, 1, 12);
                steps.push(Step::Console(format!("setblock {oven} minecraft:smoker")));
                steps.push(Step::Console(format!(
                    "compute block {oven} integer minecraft:cooking/time_coal"
                )));
            }
            for (to, from) in [(0, 1), (1, 2), (2, 0)] {
                steps.push(Step::Console(format!(
                    "data modify block {} Items[0].count set from block {} Items[0].count",
                    chest(to),
                    chest(from)
                )));
            }
            steps.push(Step::Console(format!(
                "data modify block {} Items[0].count set from entity @e[type=item,limit=1] Item.count",
                chest(1)
            )));
            steps.push(Step::Console(format!(
                "data modify entity @e[type=item,limit=1] Item.count set from block {} Items[0].count",
                chest(2)
            )));
            steps.push(Step::Console(format!("data get block {}", chest(1))));
            steps
        }),
    ));

    out.push((
        "functions",
        start({
            let mut steps = console(&[
                "scoreboard objectives add hits dummy",
                "scoreboard objectives setdisplay sidebar hits",
                "function t:mark",
                "function t:each",
                "function #t:both",
                "execute as @e[type=cow] at @s run function t:here",
                "execute as @e[type=cow] at @s run function t:turn",
                "execute as @a at @s if function t:near run say near",
                "execute unless function t:near run say far",
                "execute store result score @e[tag=stand] hits run function t:count",
                "execute as @e[type=cow] store result score @s hits run function t:count",
                "function t:named {kind:\"cow\",tag:\"macro\"}",
                "execute as @e[tag=macro] at @s run setblock ~ ~4 ~ minecraft:stone",
                "execute as @e[type=cow] run schedule function t:mark 2t replace",
                "return run execute as @e[tag=herd] at @s run setblock ~ ~6 ~ minecraft:stone",
                "execute as @e[type=cow,tag=herd] at @s run return run setblock ~ ~7 ~ minecraft:stone",
                "say wait",
                "say wait",
                "say wait",
            ]);
            steps.push(Step::Player(1, "function t:each".to_owned()));
            steps.push(Step::Player(
                2,
                "execute at @e[type=cow] run function t:near".to_owned(),
            ));
            steps
        }),
    ));

    out.push((
        "messages",
        start({
            let mut steps = console(&[
                "say @e[type=cow,tag=herd]",
                "say @e[tag=herd,limit=2] and @a",
                "tellraw @a {\"selector\":\"@e[tag=herd]\"}",
                "tellraw @a {\"nbt\":\"Pos[0]\",\"entity\":\"@e[type=cow,tag=herd]\"}",
                "tellraw @a {\"nbt\":\"Health\",\"entity\":\"@e[type=cow,tag=herd,sort=furthest,limit=1]\"}",
                "title @a title {\"selector\":\"@e[tag=stand]\"}",
                "execute as @e[type=cow,tag=herd] run say moo",
                "execute as @e[type=cow,tag=herd] run me moos",
                "execute as @e[type=cow,tag=herd] run tellraw @a {\"selector\":\"@s\"}",
                "execute as @e[type=cow,tag=herd] at @s run tellraw @a[sort=nearest,limit=1] {\"selector\":\"@e[tag=stand,sort=nearest,limit=1]\"}",
                "execute as @e[type=cow,tag=herd] at @s run particle minecraft:flame ~ ~1 ~",
                "execute as @e[type=cow,tag=herd] at @s run playsound minecraft:block.stone.place master @a ~ ~ ~",
                "execute as @e[type=cow,tag=herd] run msg @a moo",
                "execute as @e[type=cow,tag=herd] run random value 1..100",
                "execute as @e[type=cow,tag=herd] run random roll 1..100",
                "execute as @e[type=cow,tag=herd] at @s run xp add @a[sort=nearest,limit=1] 3",
                "bossbar add t:m {\"selector\":\"@e[tag=stand,limit=1]\"}",
            ]);
            steps.insert(0, chests());
            steps.push(Step::Console(format!(
                "tellraw @a {{\"nbt\":\"Items[0].count\",\"block\":\"{}\"}}",
                chest(2)
            )));
            steps.push(Step::Player(1, "say @e[tag=stand,sort=nearest]".to_owned()));
            // 单引号写的文本里没有 `@`、`"` 和 `-`，规划时也要看出它在读方块。
            // Single-quoted text has no `@`, `"` or `-`; the plan must still see that it reads a
            // block.
            for group in 0..3 {
                let up = c(group, 4, 70, 12);
                steps.push(Step::Console(format!(
                    "setblock {up} minecraft:chest{{Items:[{{Slot:0b,id:\"minecraft:apple\",count:{}}}]}}",
                    group + 2
                )));
                steps.push(Step::Console(format!(
                    "tellraw {} {{nbt:'Items[0].count',block:'{up}'}}",
                    n(0)
                )));
            }
            steps
        }),
    ));

    out.push((
        "blocks",
        start({
            let mut steps = console(&[
                "execute at @e[type=cow,tag=herd] run fill ~ ~3 ~ ~2 ~3 ~2 minecraft:glass",
                "execute at @e[type=cow,tag=herd] run fill ~ ~3 ~ ~2 ~3 ~2 minecraft:redstone_block replace minecraft:glass",
                "execute at @e[type=cow,tag=herd] run clone ~ ~3 ~ ~1 ~3 ~1 ~ ~6 ~",
                "execute at @e[type=cow,tag=herd] run fillbiome ~ ~ ~ ~3 ~3 ~3 minecraft:desert",
                "execute at @e[type=cow,tag=herd] run setblock ~ ~6 ~ minecraft:air destroy",
                "execute at @e[type=cow,tag=herd] run fill ~ ~3 ~ ~2 ~3 ~2 minecraft:air destroy",
                "execute at @e[type=cow,tag=herd] run setblock ~ ~4 ~ minecraft:sand",
            ]);
            steps.push(Step::Console(format!(
                "execute at @e[type=cow,tag=herd] run clone ~ ~-1 ~ ~1 ~-1 ~1 {}",
                c(1, 1, 5, 1)
            )));
            steps.push(Step::Console(format!(
                "clone {} {} {} replace move",
                c(1, 1, 5, 1),
                c(1, 2, 5, 2),
                c(2, 1, 5, 1)
            )));
            steps.push(Step::Console(format!("setblock {gap} minecraft:stone")));
            steps
        }),
    ));

    out.push((
        "off the ground",
        start({
            let mut steps = vec![
                Step::Console(format!(
                    "summon minecraft:cow {gap} {{Tags:[\"lost\"],NoAI:1b}}"
                )),
                Step::Console(
                    "summon minecraft:cow 100000 -60 100000 {Tags:[\"lost\"],NoAI:1b}".to_owned(),
                ),
                Step::Console("execute if entity @e[tag=lost]".to_owned()),
                Step::Console(
                    "execute as @e[tag=lost] at @s run setblock ~ ~1 ~ minecraft:stone".to_owned(),
                ),
                Step::Console(format!(
                    "summon minecraft:pig {gap} {{Tags:[\"lost\"],NoAI:1b}}"
                )),
                Step::Console(format!(
                    "loot spawn {gap} loot minecraft:blocks/diamond_ore"
                )),
                Step::Console("tag @e[tag=lost] add found".to_owned()),
                Step::Console(format!("tp @e[tag=found,limit=1] {}", c(2, 5, 1, 5))),
                Step::Console(format!("tp @e[type=cow,tag=herd,limit=1] {gap}")),
                Step::Console("kill @e[tag=found]".to_owned()),
                Step::Console(format!("give {} minecraft:stone 5", n(1))),
                Step::Tick(vec![
                    format!("gamemode survival {}", n(1)),
                    format!("tp {} {gap}", n(1)),
                    format!("kill {}", n(1)),
                ]),
                Step::Console("kill @e[type=item]".to_owned()),
            ];
            steps.push(Step::Console("kill @e[type=!player]".to_owned()));
            steps
        }),
    ));

    // 哪个岛都没加载的位置上的实体归发起人的岛，所以这一串都由同一名玩家发。
    // An entity where no island is loaded belongs to the sender's island, so one player sends
    // this whole run.
    out.push((
        "off the ground, by a player",
        vec![
            Step::Player(
                1,
                format!("summon minecraft:pig {gap} {{Tags:[\"lost\"],NoAI:1b}}"),
            ),
            Step::Player(
                1,
                "summon minecraft:cow 100000 -60 100000 {Tags:[\"lost\"],NoAI:1b}".to_owned(),
            ),
            Step::Player(
                1,
                "execute as @e[tag=lost] at @s run setblock ~ ~1 ~ minecraft:stone".to_owned(),
            ),
            Step::Player(1, format!("tp @e[type=pig,tag=lost] {}", c(2, 5, 1, 5))),
            Step::Player(1, format!("tp @e[type=cow,tag=lost] {}", c(0, 5, 1, 5))),
            Step::Player(1, format!("tp @e[type=pig,tag=lost] {gap}")),
            Step::Player(1, "tag @e[tag=lost] add found".to_owned()),
            Step::Player(1, "kill @e[tag=found]".to_owned()),
        ],
    ));

    // 实体之间的牵连：拴绳、多层骑乘、主人、仇恨、掉落的箱子，两头在不同的岛上。
    // Ties between entities, with the two ends on different islands: leads, stacked riders,
    // owners, anger and containers that spill.
    out.push((
        "ties",
        start({
            let mut steps = vec![Step::Tick(vec![
                format!("summon minecraft:horse {} {{Tags:[\"tie\",\"held\"],NoAI:1b,UUID:[I;7,7,7,1]}}", c(0, 3, 1, 9)),
                format!("summon minecraft:pig {} {{Tags:[\"tie\",\"led\"],NoAI:1b,leash:{{UUID:[I;7,7,7,1]}}}}", c(0, 4, 1, 9)),
                format!("summon minecraft:wolf {} {{Tags:[\"tie\",\"pet\"],NoAI:1b}}", c(1, 3, 1, 9)),
                format!("summon minecraft:arrow {} {{Tags:[\"tie\",\"shot\"]}}", c(2, 3, 3, 9)),
                format!("summon minecraft:zombie {} {{Tags:[\"tie\",\"foe\"],NoAI:1b,PersistenceRequired:1b}}", c(2, 5, 1, 9)),
                format!("summon minecraft:chest_minecart {} {{Tags:[\"tie\",\"cart\"],Items:[{{Slot:0b,id:\"minecraft:apple\",count:3}}]}}", c(1, 5, 1, 9)),
                format!("summon minecraft:oak_boat {} {{Tags:[\"tie\",\"tower\"],Passengers:[{{id:\"minecraft:cow\",NoAI:1b,Tags:[\"tie\",\"mid\"],Passengers:[{{id:\"minecraft:armor_stand\",Tags:[\"tie\",\"top\"]}}]}}]}}", c(2, 9, 1, 9)),
                format!("summon minecraft:villager {} {{Tags:[\"tie\",\"folk\"],NoAI:1b}}", c(1, 7, 1, 9)),
                format!("summon minecraft:wither {} {{Tags:[\"tie\",\"boss\"],NoAI:1b,Silent:1b}}", c(2, 12, 4, 12)),
            ])];
            steps.extend(console(&[
                "execute as @e[tag=led] on leasher run tag @s add leads",
                "damage @e[tag=foe,limit=1] 2 minecraft:mob_attack by @e[tag=held,limit=1]",
                "damage @e[tag=held,limit=1] 2 minecraft:mob_attack by @e[tag=foe,limit=1]",
                "execute as @e[tag=tie] on attacker at @s run setblock ~ ~3 ~ minecraft:stone",
                "damage @e[tag=folk,limit=1] 100 minecraft:arrow by @e[tag=shot,limit=1] from @e[tag=foe,limit=1]",
            ]));
            steps.extend([
                Step::Console(format!("data modify entity @e[tag=pet,limit=1] Owner set from entity {} UUID", n(0))),
                Step::Console(format!("data modify entity @e[tag=shot,limit=1] Owner set from entity {} UUID", n(1))),
                Step::Console("execute as @e[tag=tie] on owner run say owner".to_owned()),
                Step::Console("execute as @e[tag=tie] on origin at @s run setblock ~ ~4 ~ minecraft:stone".to_owned()),
                Step::Console(format!("tp @e[tag=led] {}", c(1, 9, 1, 5))),
                Step::Console("execute as @e[tag=led] on leasher run say led".to_owned()),
                Step::Console(format!("tp @e[tag=held] {}", c(1, 10, 1, 5))),
                Step::Console(format!("tp @e[tag=tower] {}", c(0, 9, 1, 5))),
                Step::Console("execute as @e[tag=top] on vehicle on vehicle at @s run setblock ~ ~5 ~ minecraft:stone".to_owned()),
                Step::Console("ride @e[tag=tower,limit=1] mount @e[tag=cart,limit=1]".to_owned()),
                Step::Console("ride @e[tag=foe,limit=1] mount @e[tag=held,limit=1]".to_owned()),
                Step::Console(format!("tp @e[tag=mid] {}", c(1, 11, 1, 11))),
                Step::Console(format!("ride {} mount @e[tag=held,limit=1]", n(2))),
                Step::Console("ride @e[tag=foe,limit=1] dismount".to_owned()),
                Step::Console(format!("ride {} mount @e[tag=held,limit=1]", n(2))),
                Step::Tick(vec![
                    format!("tp @e[tag=held] {}", c(0, 5, 1, 9)),
                    format!("execute as {} on vehicle at @s run setblock ~ ~6 ~ minecraft:stone", n(2)),
                    "kill @e[tag=held]".to_owned(),
                    "execute at @a run setblock ~ ~6 ~ minecraft:glass".to_owned(),
                ]),
                Step::Console("kill @e[tag=cart]".to_owned()),
                Step::Console(format!("gamemode survival {}", n(1))),
                Step::Console(format!("damage {} 100 minecraft:mob_attack by @e[tag=foe,limit=1]", n(1))),
                Step::Console("kill @e[tag=boss]".to_owned()),
                Step::Console("kill @e[tag=tie]".to_owned()),
                Step::Console("kill @e[type=!player]".to_owned()),
            ]);
            steps
        }),
    ));

    // 同一刻里先写后读、换着岛读，和函数套函数。
    // Writes read back within one tick while the command moves between islands, and nested
    // functions.
    out.push((
        "read back",
        start(vec![
            Step::Tick(
                [
                    "scoreboard objectives add hits dummy",
                    "scoreboard objectives add worn dummy",
                    "team add red",
                    "execute as @e[tag=herd] store result score @s hits run scoreboard players add #all hits 1",
                    "execute as @e[scores={hits=5..9}] at @s run setblock ~ ~3 ~ minecraft:stone",
                    "execute as @e[scores={hits=5..9}] run team join red @s",
                    "execute as @e[team=red] run scoreboard players operation #red hits += @s hits",
                    "tag @e[team=red] add red",
                    "tag @e[team=red,limit=2,sort=furthest] remove red",
                    "execute as @e[tag=red] at @s run data modify storage t:r list append from entity @s Pos",
                    "execute if data storage t:r list[2] run say three",
                    "execute as @e[tag=red] store result storage t:r last double 0.5 run data get storage t:r last",
                    "execute as @e[tag=red] run execute at @s run execute as @e[tag=stand,sort=nearest,limit=1] run function t:here",
                    "execute as @e[tag=visited] at @s run function t:each",
                    "execute as @e[tag=herd] at @s if function t:near run function t:mark",
                    "execute as @e[tag=herd,limit=4] at @s run return run function t:count",
                    "execute store result score #n hits run function t:near",
                    "kill @e[tag=visited]",
                    "scoreboard players operation #left hits += @e[tag=herd] hits",
                    "execute if entity @e[team=red]",
                    "team leave @e[tag=herd]",
                    "scoreboard players reset @e[tag=herd] hits",
                    "execute as @e[scores={hits=1..}] run say kept",
                ]
                .map(str::to_owned)
                .into(),
            ),
            Step::Player(1, "function #t:both".to_owned()),
            Step::Player(2, "execute as @e[tag=herd] at @s run function #t:both".to_owned()),
        ]),
    ));

    out.push((
        "every island at once",
        start(vec![
            Step::Console(format!(
                "spreadplayers {} {} 2 10 false @e[tag=herd]",
                centers[1].x * 16 + 8,
                centers[1].z * 16 + 8
            )),
            Step::Console("execute as @e[tag=herd] at @s run setblock ~ ~3 ~ minecraft:stone".to_owned()),
            Step::Console("waypoint list".to_owned()),
            Step::Console(format!("gamemode spectator {}", n(2))),
            Step::Console(format!("spectate @e[type=cow,tag=herd,limit=1] {}", n(2))),
            Step::Tick(vec![
                "tag @e[tag=herd] add before".to_owned(),
                format!(
                    "execute as @e[type=cow,tag=herd,limit=1] at @s run spreadplayers {} {} 2 10 false @s",
                    centers[2].x * 16 + 8,
                    centers[2].z * 16 + 8
                ),
                "execute as @e[tag=before] at @s run setblock ~ ~4 ~ minecraft:stone".to_owned(),
            ]),
        ]),
    ));

    out.push((
        "one tick",
        vec![
            herd(centers),
            Step::Tick(vec![
                "scoreboard objectives add hits dummy".to_owned(),
                "tag @e[type=cow] add t1".to_owned(),
                "execute as @e[tag=t1] at @s run setblock ~ ~3 ~ minecraft:stone".to_owned(),
                format!("tp @e[tag=t1,limit=2] {}", c(1, 9, 1, 9)),
                "execute as @e[tag=t1] at @s run setblock ~ ~4 ~ minecraft:glass".to_owned(),
                "scoreboard players add @e[tag=t1] hits 1".to_owned(),
                "execute as @e[scores={hits=1}] at @s if entity @e[tag=stand,distance=..8] run tag @s add t2".to_owned(),
                "kill @e[tag=t2]".to_owned(),
                "execute if entity @e[tag=t1]".to_owned(),
                format!("tp {} {}", n(2), c(0, 9, 1, 9)),
                "execute as @a at @s run setblock ~ ~3 ~ minecraft:gold_block".to_owned(),
                "kill @e[type=item]".to_owned(),
            ]),
            Step::Console("execute if entity @e[tag=herd]".to_owned()),
        ],
    ));
    out
}

/// 把 `jobs` 分给几条线程，每件事各搭各的世界。
/// Share `jobs` out over a few threads; each builds its own worlds.
pub(super) fn share_out<T: Send + Sync + 'static>(
    jobs: Vec<T>,
    work: impl Fn(&T) + Send + Sync + 'static,
) {
    let taken = AtomicUsize::new(0);
    with_stacks(8, move || {
        while let Some(job) = jobs.get(taken.fetch_add(1, Ordering::Relaxed)) {
            work(job);
        }
    });
}

/// 逐类对照：每一类各搭两份世界。还要把全部岛拼起来的只有名单里这几条命令。
///
/// Class by class, each with its own two worlds. Only the listed commands still join every
/// island.
#[test]
fn every_class_of_selecting_command_matches_a_full_join() {
    with_stack(|| {
        let jobs = (51..54)
            .flat_map(|seed| {
                for_seed(seed)
                    .into_iter()
                    .map(move |(_, steps)| (seed, steps))
            })
            .collect();
        share_out(jobs, |(seed, steps): &(u64, Vec<Step>)| {
            for line in compare(*seed, steps, BorrowBreak::None, Setting::COWS) {
                let known = ["spreadplayers ", "waypoint ", "spectate "];
                assert!(
                    known.iter().any(|root| line.contains(root)),
                    "`{line}` 不该把全部岛拼起来"
                );
            }
        });
    });
}

/// 岛的时钟各不相同时（混合驱动下丢过刻的岛）也一样：帽子换过去要按时钟差平移，拼起来也是。
///
/// The same with every island on its own clock (as after dropped ticks under the hybrid
/// drive): the hat is rebased when it moves, and so is what is joined.
#[test]
fn islands_on_different_clocks_match_a_full_join() {
    with_stack(|| {
        let setting = Setting {
            skewed: true,
            ..Setting::COWS
        };
        share_out(for_seed(51), move |(_, steps)| {
            compare(51, steps, BorrowBreak::None, setting);
        });
    });
}

/// 几类命令的步骤打散了重排，一共 `rounds` 轮：每一轮先放那群实体，再随机抽几步。把东西放到没
/// 加载的地方的步骤除外：停在那里的实体谁也看不见，全部拼成一个时每拼一次就改归发起人的岛，
/// 按需时留在原来的岛上，等那里加载了两边都交给加载它的岛（「off the ground」两类单独对照）。
/// 骑船的玩家只留一名：两个岛的玩家先后被放上同一条船时，拆岛只能把船交给其中一名（全部拼成
/// 一个时也一样）。
///
/// `rounds` runs of steps drawn at random from every class, each spawning the herd first. Steps
/// putting something where nothing is loaded are left out: nobody can see an entity there, and
/// a full join hands it to each sender's island in turn while on demand it stays put; once the
/// spot is loaded both hand it to the island that loaded it (the two "off the ground" classes
/// compare those). Only one player rides the boat: when players of two islands are put on the
/// same boat, a split can hand it to only one of them, joined or not.
pub(super) fn shuffled(state: u64, rounds: usize) -> Vec<(u64, Vec<Step>)> {
    let mut next = super::island_split_tests::rng(state);
    let pools: BTreeMap<u64, Vec<Step>> = (51..57)
        .map(|seed| {
            let (centers, names) = layout(seed);
            let boarding = [0, 2].map(|group| format!("ride {} mount", names[&group]));
            let boards = |line: &String| boarding.iter().any(|start| line.starts_with(start));
            let all = wide_cases(&centers, &names).into_iter();
            let all = all.flat_map(|(_, steps)| steps);
            let kept = all
                .filter(|step| !off_the_ground(&centers, step) && !step.lines().iter().any(boards));
            (seed, kept.collect())
        })
        .collect();
    (0..rounds)
        .map(|_| {
            let seed = 51 + next() % 6;
            let pool = &pools[&seed];
            let mut steps: Vec<Step> = [
                "scoreboard objectives add hits dummy",
                "scoreboard objectives setdisplay sidebar hits",
                "team add red",
            ]
            .map(|line| Step::Console(line.to_owned()))
            .into();
            steps.push(herd(&super::island_split_tests::centers_for(seed)));
            steps.extend((0..12).map(|_| pool[next() as usize % pool.len()].clone()));
            (seed, steps)
        })
        .collect()
}

#[test]
fn shuffled_selecting_commands_match_a_full_join() {
    with_stack(|| {
        let jobs = shuffled(0x5eed_b077_0001, 160);
        share_out(jobs, |(seed, steps): &(u64, Vec<Step>)| {
            compare(*seed, steps, BorrowBreak::None, Setting::COWS);
        });
    });
}

/// 下界也有岛时：选择器跨维度选、`at @s` 换维度、跨维度传送和复制。
///
/// With an island in the nether too: selectors reaching both dimensions, `at @s` switching
/// dimension, teleports and copies across.
#[test]
fn several_dimensions_match_a_full_join() {
    with_stack(|| {
        let setting = Setting {
            nether: true,
            ..Setting::COWS
        };
        share_out(with_nether(), move |(seed, steps): &(u64, Vec<Step>)| {
            compare(*seed, steps, BorrowBreak::None, setting);
        });
    });
}

/// 三个种子下跨维度的那几串。 / The runs across dimensions for three seeds.
pub(super) fn with_nether() -> Vec<(u64, Vec<Step>)> {
    (51..54)
        .flat_map(|seed| {
            let (centers, names) = layout(seed);
            let runs = across_dimensions(&centers, &names).into_iter();
            runs.map(move |steps| (seed, steps))
        })
        .collect()
}

fn across_dimensions(centers: &[ChunkPos], names: &BTreeMap<usize, String>) -> Vec<Vec<Step>> {
    let c = |group, x, dy, z| spot(centers, group, x, dy, z);
    let below = || {
        Step::Tick(
            (0..4)
                .map(|x| {
                    format!(
                        "execute in minecraft:the_nether run summon minecraft:pig {} 100 3 {{Tags:[\"herd\",\"below\"],NoAI:1b,NoGravity:1b}}",
                        3 + x * 2
                    )
                })
                .collect(),
        )
    };
    let run = |lines: Vec<String>| -> Vec<Step> {
        let mut steps = vec![herd(centers), below()];
        steps.extend(lines.into_iter().map(Step::Console));
        steps
    };
    let deep = |lines: Vec<String>| -> Vec<Step> {
        let mut steps = vec![herd(centers), below()];
        steps.extend(lines.into_iter().map(|line| Step::Player(DEEP, line)));
        steps
    };
    let own = |lines: &[&str]| lines.iter().map(|line| (*line).to_owned()).collect();
    vec![
        run(own(&[
            "execute if entity @e[tag=herd]",
            "execute as @e[tag=herd] at @s run setblock ~ ~3 ~ minecraft:stone",
            "execute in minecraft:the_nether run execute as @e[distance=..100] at @s run setblock ~ ~4 ~ minecraft:glass",
            "execute as @e[tag=herd] at @s if dimension minecraft:the_nether run tag @s add low",
            "scoreboard objectives add hits dummy",
            "scoreboard objectives setdisplay sidebar hits",
            "execute store result score @e[tag=herd] hits if entity @e[tag=herd]",
            "execute as @e[tag=herd,limit=20] store result score @s hits run data get entity @s Pos[0]",
            "tag @e[tag=below] add seen",
            "effect give @e[tag=herd] minecraft:glowing 5",
            "tellraw @a {\"selector\":\"@e[tag=herd]\"}",
            "item replace entity @e[tag=stand] armor.head with minecraft:diamond_helmet",
            "item replace entity @e[tag=below] armor.head from entity @e[tag=stand,limit=1] armor.head",
            "execute as @e[tag=below] at @s run summon minecraft:marker ~ ~1 ~ {Tags:[\"herd\"]}",
            "execute as @e[type=cow,tag=herd] in minecraft:the_nether run tag @s add chosen",
            "execute as @e[tag=below] in minecraft:overworld run setblock ~ ~-150 ~ minecraft:stone",
            "kill @e[tag=herd]",
        ])),
        run(vec![
            format!("tp @e[tag=below,limit=2] {}", c(1, 5, 1, 5)),
            format!(
                "execute in minecraft:overworld run tp @e[tag=below,limit=2] {}",
                c(2, 5, 1, 5)
            ),
            "tp @e[type=cow,tag=herd] @e[tag=below,sort=furthest,limit=1]".to_owned(),
            "execute in minecraft:the_nether run tp @e[tag=stand,limit=2] 7 100 9".to_owned(),
            "execute as @e[tag=herd] at @s run setblock ~ ~3 ~ minecraft:stone".to_owned(),
            "ride @e[tag=below,limit=1] mount @e[type=oak_boat,limit=1]".to_owned(),
            format!(
                "clone from minecraft:overworld {} {} to minecraft:the_nether 9 90 9",
                c(1, 2, -1, 2),
                c(1, 4, 0, 4)
            ),
            format!(
                "clone from minecraft:the_nether 9 90 9 11 91 11 to minecraft:overworld {}",
                c(2, 9, 4, 9)
            ),
            format!("tp @e[tag=herd] {}", names[&1]),
            "kill @e[type=!player]".to_owned(),
        ]),
        // 下界的玩家发的：主世界是好几个岛的那个「别的维度」。
        // Sent by the player in the nether: the overworld is the other dimension, with several
        // islands.
        deep(vec![
            "execute if entity @e[tag=herd]".to_owned(),
            "execute as @e[tag=herd] at @s run setblock ~ ~3 ~ minecraft:stone".to_owned(),
            "execute as @a at @s run setblock ~ ~4 ~ minecraft:glass".to_owned(),
            "execute as @a at @s if entity @e[distance=..20,type=!player] run tag @s add near"
                .to_owned(),
            "effect give @a minecraft:speed 5".to_owned(),
            "tag @e[tag=herd] add seen".to_owned(),
            "tag @e[tag=below] add low".to_owned(),
            "scoreboard objectives add hits dummy".to_owned(),
            "scoreboard objectives setdisplay sidebar hits".to_owned(),
            "execute store result score @e[tag=herd] hits if entity @e[tag=herd]".to_owned(),
            "execute at @a as @e[distance=..12,type=!player] run scoreboard players add @s hits 1"
                .to_owned(),
            format!(
                "execute in minecraft:overworld run setblock {} minecraft:stone",
                c(1, 3, 1, 3)
            ),
            format!(
                "execute in minecraft:overworld run summon minecraft:cow {} {{Tags:[\"herd\"]}}",
                c(2, 5, 1, 7)
            ),
            format!(
                "clone from minecraft:overworld {} {} to minecraft:the_nether 9 90 9",
                c(1, 2, -1, 2),
                c(1, 4, 0, 4)
            ),
            "item replace entity @e[tag=stand] armor.head with minecraft:diamond_helmet".to_owned(),
            "execute in minecraft:overworld run tp @e[tag=low,limit=2] @a[limit=1,sort=furthest]"
                .to_owned(),
            "tp @e[type=cow,tag=herd,limit=3] @s".to_owned(),
            "ride @s mount @e[type=cow,sort=nearest,limit=1]".to_owned(),
            "ride @s dismount".to_owned(),
            "tellraw @a {\"selector\":\"@e[tag=herd]\"}".to_owned(),
            format!("tp {} deep", names[&1]),
            "execute as @a at @s run summon minecraft:marker ~ ~1 ~ {Tags:[\"herd\"]}".to_owned(),
            format!("tp @s {}", names[&2]),
            "execute as @e[tag=herd] at @s run setblock ~ ~2 ~ minecraft:glass".to_owned(),
            "kill @e[type=!player]".to_owned(),
        ]),
    ]
}

/// 改坏确认：每一处改坏配一小串踩得到它的命令，不改坏时两边相等，改坏时一定对不上。
///
/// Break-it checks: every break comes with a short run of commands that steps on it; unbroken
/// the run matches, broken it must not.
#[test]
fn every_break_is_caught_by_commands_that_step_on_it() {
    with_stack(|| {
        let (centers, names) = layout(51);
        let c = |group, x, dy, z| spot(&centers, group, x, dy, z);
        let gap = gap(&centers);
        let run = |lines: &[&str]| -> Vec<Step> {
            lines
                .iter()
                .map(|line| Step::Console((*line).to_owned()))
                .collect()
        };
        let after_herd = |lines: &[&str]| -> Vec<Step> {
            std::iter::once(herd(&centers)).chain(run(lines)).collect()
        };
        let other = &names[&1];
        let jobs = vec![
            (
                BorrowBreak::MissIsland,
                run(&[&format!("setblock {} minecraft:stone", c(1, 3, 1, 3))]),
            ),
            (
                BorrowBreak::MissSelector,
                run(&["tag @e[type=cow] add seen"]),
            ),
            (
                BorrowBreak::MissPlayers,
                run(&["effect give @a minecraft:speed 5"]),
            ),
            (
                BorrowBreak::MissDestination,
                run(&[&format!("tp @e[type=cow] {gap}")]),
            ),
            (
                BorrowBreak::MissUuid,
                run(&[&format!(
                    "summon minecraft:cow {} {{UUID:[I;1,2,3,4]}}",
                    c(2, 9, 1, 9)
                )]),
            ),
            (
                BorrowBreak::MissIdentity,
                run(&[&format!("tp @e[type=cow] {}", c(1, 5, 1, 5))]),
            ),
            (
                BorrowBreak::MissCandidatePlayer,
                run(&[
                    &format!("summon minecraft:oak_boat {}", c(1, 11, 1, 11)),
                    &format!("ride {other} mount @e[type=oak_boat,limit=1]"),
                    &format!("ride {other} dismount"),
                ]),
            ),
            (BorrowBreak::MissEffect, run(&["tag @e[type=cow] add seen"])),
            (
                BorrowBreak::MissMerge,
                after_herd(&["tag @e[tag=herd,limit=2] add first"]),
            ),
            (
                BorrowBreak::MissStrays,
                run(&[&format!(
                    "loot spawn {gap} loot minecraft:blocks/diamond_ore"
                )]),
            ),
            (
                BorrowBreak::MissRandom,
                run(&[&format!("summon minecraft:cow {}", c(1, 8, 1, 3))]),
            ),
            (
                BorrowBreak::MissSnapshot,
                run(&[
                    "scoreboard objectives add hits dummy",
                    "execute as @e[type=cow] at @s run function t:turn",
                ]),
            ),
        ];
        share_out(jobs, |(kind, steps): &(BorrowBreak, Vec<Step>)| {
            compare(51, steps, BorrowBreak::None, Setting::COWS);
            let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                compare(51, steps, *kind, Setting::COWS);
            }));
            assert!(caught.is_err(), "改坏 {kind:?} 没有被它自己的命令抓到");
        });
    });
}

/// 每一行都解析得了：写错的命令两边都只报错，对照就空转了。
///
/// Every line parses: a mistyped command only fails on both sides and compares nothing.
#[test]
fn every_wide_line_parses() {
    with_stack(|| {
        let mut side = Side::new(51, true);
        install_pack(&mut side);
        let data = Arc::clone(&side.scene.server.world.master.global.packs.data);
        let (centers, names) = layout(51);
        let across = across_dimensions(&centers, &names)
            .into_iter()
            .map(|steps| ("dimensions", steps));
        for (class, steps) in for_seed(51).into_iter().chain(across) {
            for line in steps.iter().flat_map(Step::lines) {
                let parsed = data.with_parser(|| {
                    crate::command::commands()
                        .graph
                        .parse(line, mc_bamboo_command::permission::OWNERS)
                });
                assert!(parsed.is_ok(), "{class}: `{line}`: {:?}", parsed.err());
            }
        }
    });
}

/// 一个种子的岛布局和每组第一名玩家的名字。
/// One seed's layout and the name of each group's first player.
fn layout(seed: u64) -> (Vec<ChunkPos>, BTreeMap<usize, String>) {
    let mut side = Side::new(seed, true);
    let mut names = BTreeMap::new();
    for group in 0..side.scene.centers.len() {
        let client = first_of(&side.scene, group);
        names.insert(group, name_of(&mut side.scene, &client));
    }
    (side.scene.centers.clone(), names)
}

/// 一个种子的岛布局下的全部类。 / Every class for one seed's layout.
pub(super) fn for_seed(seed: u64) -> Vec<(&'static str, Vec<Step>)> {
    let (centers, names) = layout(seed);
    wide_cases(&centers, &names)
}

/// 命令在别的岛上改过的区块，那个岛自己认得出来：卸载时要写盘（`region/content_id.rs`）。没碰过
/// 的区块仍算没改过。
///
/// A chunk a command changed on another island is known to that island as changed, so an unload
/// writes it (`region/content_id.rs`). A chunk nobody touched still counts as unchanged.
#[test]
fn chunks_changed_on_other_islands_still_have_to_be_saved() {
    with_stack(|| {
        let mut side = Side::new(51, false);
        install_pack(&mut side);
        let centers = side.scene.centers.clone();
        let c = |group, x, dy, z| spot(&centers, group, x, dy, z);
        let mut run = |line: &str, targets: &[ChunkPos]| {
            let world = &mut side.scene.server.world;
            let mut before = BTreeMap::new();
            for island in world.islands.iter_mut() {
                // 前面改过的都算存好了。 / Count everything changed so far as saved.
                island.drain_save_changes();
                for pos in island.region.chunks.loaded_positions() {
                    before.insert(pos, island.region.snapshot_content(pos));
                }
            }
            super::island_borrow_tests::perform(&mut side, &Step::Console(line.to_owned()));
            side.scene.server.tick();
            let world = &mut side.scene.server.world;
            assert!(!std::mem::take(&mut world.islands.last_fallback), "{line}");
            let changed: Vec<ChunkPos> = before
                .into_iter()
                .filter(|&(pos, id)| {
                    let mut islands = world.islands.iter_mut();
                    let island = islands.find(|island| island.region.chunks.is_loaded(pos));
                    island.expect("区块还在").region.unload_content(pos) != id
                })
                .map(|(pos, _)| pos)
                .collect();
            assert_eq!(changed, targets, "{line}");
        };
        let (near, far) = (centers[1], centers[2]);
        for line in [
            format!(
                "setblock {} minecraft:chest{{Items:[{{Slot:0b,id:\"minecraft:apple\",count:2}}]}}",
                c(2, 6, 1, 6)
            ),
            format!(
                "item replace block {} container.3 with minecraft:stone",
                c(2, 6, 1, 6)
            ),
            format!(
                "data modify block {} Items[0].count set value 9",
                c(2, 6, 1, 6)
            ),
            format!(
                "loot insert {} loot minecraft:blocks/diamond_ore",
                c(2, 6, 1, 6)
            ),
            format!("setblock {} minecraft:command_block", c(2, 8, 1, 6)),
            format!(
                "data modify block {} Command set value \"say hi\"",
                c(2, 8, 1, 6)
            ),
            format!(
                "setblock {} minecraft:lectern[has_book=true]",
                c(2, 9, 1, 9)
            ),
            format!(
                "data modify block {} Book set value {{id:\"minecraft:written_book\",count:1}}",
                c(2, 9, 1, 9)
            ),
            format!("setblock {} minecraft:barrel", c(2, 5, 1, 9)),
            format!(
                "item replace block {} container.0 with minecraft:coal",
                c(2, 5, 1, 9)
            ),
            format!(
                "fillbiome {} {} minecraft:desert",
                c(2, 4, 1, 4),
                c(2, 7, 1, 7)
            ),
        ] {
            run(&line, &[far]);
        }
        run(
            &format!(
                "clone {} {} {}",
                c(2, 6, 1, 6),
                c(2, 6, 1, 6),
                c(1, 6, 1, 6)
            ),
            &[near],
        );
        run(
            &format!(
                "item replace block {} container.5 with minecraft:dirt",
                c(1, 6, 1, 6)
            ),
            &[near],
        );
        run("scoreboard objectives add hits dummy", &[]);
    });
}
