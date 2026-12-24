//! 命令让别的岛上的玩家触发的进度：官方只有一个世界，命令一做完谁的进度都算。每一条都在单岛和
//! 多岛（齐步、混合驱动）的世界里各跑一遍，比每名玩家做完的进度、奖励、统计和身上的东西。
//!
//! Advancements that commands trigger for players of other islands: vanilla has one world, so
//! everyone's count as soon as the command is done. Every line runs in a one-island world and in
//! several islands (lockstep and hybrid), comparing each player's completed advancements, rewards,
//! statistics and belongings.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, OnceLock},
};

use mc_bamboo_core::DimId;
use mc_bamboo_data::{packets::play::clientbound, registries::custom_stat};

use super::{
    datapack_tests::WorldDir,
    island_crossing_tests::{first_of, make_op, name_of},
    island_hybrid_tests::{command, console},
    island_split_tests::{Scene, region_of_player, set_up, with_stack},
    tests::Harness,
};
use crate::{
    datapack::{DataGeneration, PackState},
    inbound::PlayerId,
    island::IslandDrive,
};

/// 每种触发器一个进度，都不带条件。 / One advancement per trigger, without conditions.
const TRIGGERS: &[&str] = &[
    "effects_changed",
    "inventory_changed",
    "recipe_unlocked",
    "item_durability_changed",
    "entity_hurt_player",
    "entity_killed_player",
    "player_hurt_entity",
    "player_killed_entity",
    "started_riding",
    "used_totem",
    "levitation",
    "changed_dimension",
];

/// 函数里发的命令，和 [`LINES`] 里的一样由谁发都行。
/// Commands issued from a function, whoever runs it.
const FUNCTION: &str = "effect give @a minecraft:haste 5\n\
     recipe give @a minecraft:stick\n\
     execute as @a run damage @s 1 minecraft:cactus\n\
     give @a minecraft:dirt\n";

/// 必须写的条件。 / The conditions a trigger cannot do without.
fn of(trigger: &str) -> &'static str {
    match trigger {
        "recipe_unlocked" => r#""recipes":["minecraft:stick","minecraft:bowl"]"#,
        _ => "",
    }
}

fn generation() -> Arc<DataGeneration> {
    static DATA: OnceLock<Arc<DataGeneration>> = OnceLock::new();
    Arc::clone(DATA.get_or_init(|| {
        let dir = WorldDir::new("far-triggers");
        for trigger in TRIGGERS {
            dir.write(
                &format!("datapacks/counter/data/t/advancement/{trigger}.json"),
                &format!(
                    r#"{{"criteria":{{"it":{{"trigger":"minecraft:{trigger}","conditions":{{{}}}}}}},
                        "rewards":{{"experience":3,"function":"t:reward"}}}}"#,
                    of(trigger),
                ),
            );
        }
        // 脚边那一格是空气才算：看的是玩家自己那里的方块，发起人的岛没加载它。
        // Counts only in air: judged by the block where the player is, which the sender's island
        // has not loaded.
        // 前一个全服公告。 / The first is announced to the whole server.
        const SHOWN: &str = r#""display":{"title":"air","description":"","icon":{"id":"minecraft:stone"},
            "background":"minecraft:block/stone"},"#;
        for (name, trigger, display) in [
            ("air_recipe", "recipe_unlocked", SHOWN),
            ("air_quiet", "recipe_unlocked", ""),
            ("air_item", "inventory_changed", ""),
        ] {
            dir.write(
                &format!("datapacks/counter/data/t/advancement/{name}.json"),
                &format!(
                    r#"{{{display}"criteria":{{"it":{{"trigger":"minecraft:{trigger}","conditions":{{{}"player":
                        {{"type":"minecraft:entity_properties","entity":"this","predicate":
                        {{"minecraft:location":{{"block":{{"blocks":"minecraft:air"}}}}}}}}}}}}}}}}"#,
                    of(trigger).replace(']', "],"),
                ),
            );
        }
        // 奖励里再发东西，接着触发别的进度。
        // The reward hands out more and triggers further advancements.
        dir.write(
            "datapacks/counter/data/t/advancement/loot.json",
            r#"{"criteria":{"it":{"trigger":"minecraft:effects_changed"}},
                "rewards":{"recipes":["minecraft:ladder"],"loot":["minecraft:blocks/gold_ore"]}}"#,
        );
        // 奖励的战利品表也看玩家自己那里的方块。
        // The reward's loot table looks at the block where the player is as well.
        dir.write(
            "datapacks/counter/data/t/loot_table/here.json",
            r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:emerald"}],
                "condition":{"type":"minecraft:location_check",
                    "offsetY":-1,"predicate":{"block":{"blocks":
                        ["minecraft:grass_block","minecraft:stone","minecraft:dirt"]}}}}]}"#,
        );
        dir.write(
            "datapacks/counter/data/t/advancement/here.json",
            r#"{"criteria":{"it":{"trigger":"minecraft:recipe_unlocked",
                "conditions":{"recipes":["minecraft:bucket"]}}},"rewards":{"loot":["t:here"]}}"#,
        );
        dir.write(
            "datapacks/counter/data/t/function/reward.mcfunction",
            "scoreboard players add @s won 1",
        );
        dir.write("datapacks/counter/data/t/function/all.mcfunction", FUNCTION);
        dir.write(
            "datapacks/counter/data/counter/function/tick.mcfunction",
            "execute if score #go won matches 1 run function t:all",
        );
        let data = PackState::open(Some(dir.root().join("datapacks")), &Default::default(), 2)
            .expect("数据包读得进来")
            .data;
        for name in TRIGGERS.iter().chain(&["air_recipe", "air_quiet", "air_item", "loot", "here"]) {
            assert!(
                data.advancements.tree().index(&format!("t:{name}")).is_some(),
                "{name} 解析得了"
            );
        }
        data
    }))
}

/// 谁发的命令。 / Who sends a command.
pub(super) enum From {
    Console,
    Group(usize),
}

pub(super) struct Stage {
    pub(super) scene: Scene,
    pub(super) names: [String; 3],
    several: bool,
    /// 每人从上次清空以来收到的 [`HEARD`] 各几个包。
    /// How many of each [`HEARD`] packet everyone received since last cleared.
    pub(super) heard: BTreeMap<PlayerId, BTreeMap<i32, usize>>,
}

/// 给玩家听、看的包。 / Packets the player hears or reads.
const HEARD: &[i32] = &[
    clientbound::SOUND,
    clientbound::SOUND_ENTITY,
    clientbound::LEVEL_PARTICLES,
    clientbound::LEVEL_EVENT,
    clientbound::SYSTEM_CHAT,
    clientbound::RECIPE_BOOK_ADD,
    clientbound::RECIPE_BOOK_REMOVE,
    clientbound::UPDATE_MOB_EFFECT,
    clientbound::DAMAGE_EVENT,
];

/// 一名玩家身上比得出来的一切。 / Everything about a player that is compared.
#[derive(Debug, PartialEq)]
pub(super) struct State {
    done: BTreeSet<String>,
    place: (DimId, bool),
    experience: (i32, f32),
    won: Option<i32>,
    recipes: String,
    items: Vec<(usize, i32, i32)>,
    stats: Vec<i32>,
    heard: BTreeMap<i32, usize>,
}

impl State {
    /// 和 `other` 不一样的那些。 / What differs from `other`.
    pub(super) fn beyond(&self, other: &Self) -> String {
        let mut out = format!(
            "{:?}",
            self.done.difference(&other.done).collect::<Vec<_>>()
        );
        for (mine, theirs) in [
            (format!("{:?}", self.place), format!("{:?}", other.place)),
            (
                format!("{:?}", self.experience),
                format!("{:?}", other.experience),
            ),
            (format!("{:?}", self.won), format!("{:?}", other.won)),
            (self.recipes.clone(), other.recipes.clone()),
            (format!("{:?}", self.items), format!("{:?}", other.items)),
            (format!("{:?}", self.stats), format!("{:?}", other.stats)),
            (format!("{:?}", self.heard), format!("{:?}", other.heard)),
        ] {
            if mine != theirs {
                out += &format!(" {mine}");
            }
        }
        out
    }
}

impl Stage {
    pub(super) fn new(threads: Option<usize>) -> Self {
        let harness = match threads {
            None => Harness::new_loaded_with_drive(2, IslandDrive::Lockstep),
            Some(threads) => Harness::new_islands(2, threads),
        };
        Self::over(harness, threads.is_some())
    }

    pub(super) fn over(harness: Harness, several: bool) -> Self {
        let mut scene = set_up(32, harness);
        let world = &mut scene.server.world;
        world.master.global.packs.data = generation();
        world.publish_global();
        for island in world.islands.parked_mut() {
            crate::advancements::reload(&mut island.region);
        }
        let names = [0, 1, 2].map(|group| {
            let client = first_of(&scene, group);
            make_op(&mut scene, &client);
            name_of(&mut scene, &client)
        });
        let mut stage = Self {
            scene,
            names,
            several,
            heard: BTreeMap::new(),
        };
        console(&stage.scene, "scoreboard objectives add won dummy");
        console(&stage.scene, "gamemode survival @a");
        // 掉落往哪边飞是随机的，谁捡到也就不一定。
        // Drops scatter at random, and so does who picks them up.
        console(&stage.scene, "gamerule mob_drops false");
        // 生物都不动、不出声；每组脚边一头，编号按组排。
        // The mobs neither move nor sound; one beside each group, tagged by group.
        for group in 0..3 {
            let client = first_of(&stage.scene, group);
            let at = region_of_player(&mut stage.scene.server.world, client.id).players[&client.id]
                .position();
            console(
                &stage.scene,
                &format!(
                    "summon minecraft:pig {} {} {} {{NoAI:1b,Silent:1b,Tags:[\"g{group}\"],PersistenceRequired:1b}}",
                    at.x + 2.0,
                    at.y,
                    at.z
                ),
            );
        }
        stage.settle(30);
        assert_eq!(
            stage.scene.server.world.islands.len(),
            if stage.several { 3 } else { 1 }
        );
        stage
    }

    pub(super) fn settle(&mut self, ticks: usize) {
        for _ in 0..ticks {
            self.scene.server.tick();
            self.scene.server.world.assert_island_invariants();
            for (_, client) in &self.scene.clients {
                for frame in client.take_frames() {
                    if frame.id == clientbound::CHUNK_BATCH_FINISHED {
                        self.scene.server.acknowledge_batch(client, 64.0);
                    } else if HEARD.contains(&frame.id) {
                        *self
                            .heard
                            .entry(client.id)
                            .or_default()
                            .entry(frame.id)
                            .or_default() += 1;
                    }
                }
            }
        }
    }

    /// 全部清掉再来一条。清空本身也触发进度，所以清两遍。
    /// Clear everything for another line; clearing triggers advancements itself, hence twice.
    pub(super) fn clear(&mut self) {
        for _ in 0..2 {
            for line in [
                "effect give @a minecraft:instant_health",
                "effect clear @a",
                "clear @a",
                "recipe take @a *",
                "experience set @a 0 levels",
                "experience set @a 0 points",
                "scoreboard players reset * won",
                "advancement revoke @a everything",
            ] {
                console(&self.scene, line);
            }
            self.settle(6);
        }
        self.heard.clear();
    }

    pub(super) fn send(&mut self, from: &From, line: &str) {
        match from {
            From::Console => console(&self.scene, line),
            From::Group(group) => command(&self.scene, *group, line),
        }
    }

    pub(super) fn states(&mut self) -> BTreeMap<String, State> {
        let clients = self.scene.clients.clone();
        let data = generation();
        let tree = data.advancements.tree();
        clients
            .iter()
            .map(|(_, client)| {
                let won = {
                    let name = name_of(&mut self.scene, client);
                    self.scene
                        .server
                        .global()
                        .scoreboard()
                        .score_value(&name, "won")
                };
                let region = region_of_player(&mut self.scene.server.world, client.id);
                assert!(region.pending_triggers.is_empty(), "没有剩下没派发的事件");
                let player = &region.players[&client.id];
                let done = player
                    .advancements
                    .progress
                    .iter()
                    .filter(|(_, progress)| progress.is_done())
                    .map(|(&index, _)| tree.nodes[index].id.to_string())
                    .collect();
                let items = player
                    .inventory
                    .slots
                    .iter()
                    .enumerate()
                    .filter(|(_, stack)| !stack.is_empty())
                    .map(|(at, stack)| (at, stack.item, stack.count))
                    .collect();
                let state = State {
                    done,
                    place: (player.dim, player.dead),
                    experience: (player.experience.level, player.experience.progress),
                    won,
                    recipes: {
                        mc_bamboo_recipes::RecipeManager::global()
                            .all()
                            .iter()
                            .map(|recipe| recipe.id)
                            .filter(|id| player.recipe_book.contains(id))
                            .collect::<Vec<_>>()
                            .join(" ")
                    },
                    items,
                    stats: [
                        custom_stat::DAMAGE_TAKEN,
                        custom_stat::DAMAGE_DEALT,
                        custom_stat::MOB_KILLS,
                        custom_stat::PLAYER_KILLS,
                        custom_stat::DEATHS,
                    ]
                    .map(|stat| player.item_use_stats.custom(stat))
                    .to_vec(),
                    heard: self.heard.remove(&client.id).unwrap_or_default(),
                };
                (player.name.clone(), state)
            })
            .collect()
    }
}

/// 每条命令和它要让人得到的进度（对照没有空转）。`NEAR`、`OTHER`、`FAR` 是第 0、1、2 组的人。
/// Every line with the advancements it must give someone, so that the comparison is not empty.
/// `NEAR`, `OTHER` and `FAR` are players of groups 0, 1 and 2.
pub(super) const LINES: &[(&str, &[&str])] = &[
    (
        "effect give @a minecraft:speed 5",
        &["effects_changed", "loot"],
    ),
    (
        "effect give FAR minecraft:levitation 1",
        &["effects_changed", "levitation"],
    ),
    (
        "give @a minecraft:diamond 2",
        &["inventory_changed", "air_item"],
    ),
    (
        "item replace entity @a weapon.mainhand with minecraft:stone",
        &["inventory_changed"],
    ),
    (
        "loot give FAR loot minecraft:blocks/iron_ore",
        &["inventory_changed"],
    ),
    // 「获得了进度」是在他自己的岛上算出来的，全服都看得到。
    // The advancement is earned on their own island and announced to the whole server.
    (
        "loot give FAR loot minecraft:blocks/diamond_ore",
        &["inventory_changed"],
    ),
    (
        "recipe give @a minecraft:stick",
        &["recipe_unlocked", "air_recipe"],
    ),
    // 触发以后马上撤掉的，回到自己的岛上也不能再算。
    // Revoked right after being triggered: it must not count back on their own island.
    (
        "recipe give FAR minecraft:stick\nadvancement revoke FAR only t:air_quiet",
        &["recipe_unlocked", "air_recipe"],
    ),
    ("recipe give @a minecraft:bucket", &["here"]),
    ("advancement grant FAR only t:here", &["here"]),
    ("experience add @a 5 points", &[]),
    ("damage FAR 1 minecraft:cactus", &["entity_hurt_player"]),
    (
        "damage @e[tag=g1,limit=1] 1 minecraft:player_attack by FAR",
        &["player_hurt_entity"],
    ),
    (
        "damage FAR 1 minecraft:player_attack by NEAR",
        &["entity_hurt_player"],
    ),
    (
        "damage NEAR 1 minecraft:player_attack by FAR",
        &["player_hurt_entity"],
    ),
    (
        "function t:all",
        &[
            "effects_changed",
            "recipe_unlocked",
            "entity_hurt_player",
            "inventory_changed",
        ],
    ),
    (
        "execute as @a run effect give @s minecraft:luck 5",
        &["effects_changed"],
    ),
    (
        "execute as FAR at @s run recipe give @s minecraft:bowl",
        &["recipe_unlocked", "air_recipe"],
    ),
    ("ride FAR mount @e[tag=g2,limit=1]", &["started_riding"]),
    ("ride FAR dismount", &[]),
    (
        "damage @e[tag=g1,limit=1] 100 minecraft:player_attack by FAR",
        &["player_killed_entity"],
    ),
    (
        "item replace entity FAR armor.head with minecraft:iron_helmet\ndamage FAR 4 minecraft:mob_attack by @e[tag=g0,limit=1]",
        &["entity_hurt_player", "item_durability_changed"],
    ),
    (
        "item replace entity FAR weapon.offhand with minecraft:totem_of_undying\ndamage FAR 100 minecraft:magic",
        &["used_totem", "effects_changed"],
    ),
    (
        "execute in minecraft:the_nether run tp FAR 100.5 70 100.5",
        &["changed_dimension"],
    ),
    (
        "damage OTHER 1000 minecraft:mob_attack by @e[tag=g0,limit=1]",
        &["entity_killed_player"],
    ),
];

fn same_as_one_island(threads: usize, joined: bool, from: impl Fn(usize) -> From) {
    let mut one = Stage::new(None);
    let mut several = Stage::new(Some(threads));
    several.scene.server.world.islands.borrow_all_islands = joined;
    let mut wrong = Vec::new();
    for (index, (line, wanted)) in LINES.iter().enumerate() {
        let line = line
            .replace("FAR", &one.names[2])
            .replace("OTHER", &one.names[1])
            .replace("NEAR", &one.names[0]);
        let from = from(index);
        let mut seen = Vec::new();
        for stage in [&mut one, &mut several] {
            stage.clear();
            for line in line.lines() {
                stage.send(&from, line);
            }
            // 换维度要等那边的区块。 / A dimension change waits for the chunks there.
            stage.settle(if line.contains("the_nether") { 60 } else { 12 });
            seen.push(stage.states());
        }
        if wanted.contains(&"here") {
            let far = &seen[0][&one.names[2]].items;
            assert!(
                far.iter()
                    .any(|&(_, item, _)| item == mc_bamboo_data::items::EMERALD),
                "单岛：{line} 发了战利品：{far:?}"
            );
        }
        for name in *wanted {
            let done = format!("t:{name}");
            assert!(
                seen[0].values().any(|state| state.done.contains(&done)),
                "单岛：{line} 触发 {name}：{:?}",
                seen[0]
            );
        }
        for (name, one) in &seen[0] {
            let several = &seen[1][name];
            if one != several {
                wrong.push(format!(
                    "{line}\n  {name} 一个岛 {}\n  {name} 几个岛 {}",
                    one.beyond(several),
                    several.beyond(one)
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{threads} 条线程：\n{}", wrong.join("\n"));
}

#[test]
fn far_players_keep_what_console_commands_trigger() {
    with_stack(|| same_as_one_island(0, false, |_| From::Console));
}

#[test]
fn far_players_keep_what_console_commands_trigger_under_the_hybrid_drive() {
    with_stack(|| same_as_one_island(2, false, |_| From::Console));
}

#[test]
fn far_players_keep_what_other_players_commands_trigger() {
    with_stack(|| {
        for threads in [0, 2] {
            same_as_one_island(threads, false, |index| From::Group(index % 2));
        }
    });
}

/// 把全部岛拼起来做的命令（`/locate`、`/spreadplayers` 那几个）拆回去时也各归各的。
/// Commands that join every island (`/locate`, `/spreadplayers` and the like) sort them out when
/// the islands are split again.
#[test]
fn far_players_keep_what_commands_joining_every_island_trigger() {
    with_stack(|| same_as_one_island(0, true, |_| From::Console));
}

/// `#tick` 函数、计划事件和命令方块在各自的岛上跑，一部分命令交给主控落地：谁得到了效果、配方、
/// 伤害和物品，谁就有对应的进度。
///
/// `#tick` functions, scheduled ones and command blocks run on their islands, some of their commands
/// landing on the master: whoever got the effect, recipe, damage and item has the advancement.
#[test]
fn functions_and_command_blocks_lose_no_triggers() {
    with_stack(|| {
        for threads in [None, Some(0), Some(2)] {
            let mut stage = Stage::new(threads);
            let spot = {
                let client = first_of(&stage.scene, 1);
                let region = region_of_player(&mut stage.scene.server.world, client.id);
                let at = region.players[&client.id].position();
                format!("{} {} {}", at.x as i32 + 4, at.y as i32, at.z as i32)
            };
            // 命令方块只看得见自己那个岛上的人（第 1 组）。
            // A command block sees its own island's players only (group 1).
            for (line, everyone) in [
                ("scoreboard players set #go won 1".to_owned(), true),
                ("schedule function t:all 1t".to_owned(), true),
                (
                    format!(
                        "setblock {spot} minecraft:command_block{{auto:1b,Command:\"function t:all\"}}"
                    ),
                    false,
                ),
            ] {
                stage.clear();
                stage.send(&From::Console, &line);
                stage.settle(12);
                let states = stage.states();
                for (group, client) in stage.scene.clients.clone() {
                    let state = &states[&name_of(&mut stage.scene, &client)];
                    if everyone || group == 1 {
                        for name in [
                            "effects_changed",
                            "recipe_unlocked",
                            "entity_hurt_player",
                            "inventory_changed",
                        ] {
                            assert!(
                                state.done.contains(&format!("t:{name}")),
                                "{threads:?}：{line} 给第 {group} 组触发 {name}：{state:?}"
                            );
                        }
                    }
                }
            }
        }
    });
}

/// 玩家在自己的岛上死掉，死亡消息全服都看得到，一人一条；队伍规则照旧。
/// A player dying on their own island: everyone on the server reads the death message once, and
/// team rules still apply.
#[test]
fn everyone_reads_a_death_message_from_another_island() {
    with_stack(|| {
        for threads in [None, Some(0), Some(2)] {
            for hidden in [false, true] {
                let mut stage = Stage::new(threads);
                if hidden {
                    console(&stage.scene, "team add quiet");
                    console(
                        &stage.scene,
                        "team modify quiet deathMessageVisibility hideForOtherTeams",
                    );
                    console(&stage.scene, &format!("team join quiet {}", stage.names[1]));
                    console(&stage.scene, &format!("team join quiet {}", stage.names[2]));
                }
                stage.settle(4);
                let victim = first_of(&stage.scene, 2);
                let mate = first_of(&stage.scene, 1);
                let region = region_of_player(&mut stage.scene.server.world, victim.id);
                let player = region.players.get_mut(&victim.id).expect("在这个岛上");
                player.health.health = 0.5;
                stage.heard.clear();
                console(
                    &stage.scene,
                    &format!("effect give {} minecraft:wither 5 10", stage.names[2]),
                );
                stage.settle(12);
                let states = stage.states();
                assert!(states[&stage.names[2]].place.1, "{threads:?}：死了");
                for (_, client) in stage.scene.clients.clone() {
                    let state = &states[&name_of(&mut stage.scene, &client)];
                    let read = state.heard.get(&clientbound::SYSTEM_CHAT).copied();
                    // 同队的规则不发给死者自己。 / The team rule leaves out the victim.
                    let wanted = !hidden || client.id == mate.id;
                    assert_eq!(
                        read.unwrap_or(0),
                        usize::from(wanted),
                        "{threads:?} {hidden}：{:?}",
                        client.id
                    );
                }
            }
        }
    });
}

/// 命令刚给他触发了进度，他同一刻就断线：进度照样算，别人看得到公告。
/// A command triggers an advancement for a player who disconnects in the same tick: it still
/// counts, and the others read the announcement.
#[test]
fn leaving_in_the_same_tick_keeps_the_advancement() {
    with_stack(|| {
        let read = |threads| {
            let mut stage = Stage::new(threads);
            stage.clear();
            let leaving = first_of(&stage.scene, 2);
            console(
                &stage.scene,
                &format!("recipe give {} minecraft:stick", stage.names[2]),
            );
            stage.scene.server.leave(&leaving);
            stage.settle(12);
            stage.heard.remove(&leaving.id);
            stage
                .heard
                .iter()
                .map(|(&id, heard)| (id, heard.get(&clientbound::SYSTEM_CHAT).copied()))
                .collect::<Vec<_>>()
        };
        let one = read(None);
        // 公告和「离开了游戏」。 / The announcement and "left the game".
        assert!(one.iter().all(|(_, read)| *read == Some(2)), "{one:?}");
        for threads in [0, 2] {
            assert_eq!(one, read(Some(threads)), "{threads}");
        }
    });
}

/// 进服之前的死亡消息和进服消息，同一刻才进来的人读不到。
/// Someone joining later in the same tick does not read earlier death and join messages.
#[test]
fn newcomers_do_not_read_what_was_said_before_they_joined() {
    with_stack(|| {
        for threads in [None, Some(0), Some(2)] {
            let mut stage = Stage::new(threads);
            stage.heard.clear();
            console(&stage.scene, &format!("kill {}", stage.names[2]));
            let first = stage.scene.server.join("first");
            let second = stage.scene.server.join("second");
            stage.settle(12);
            let read = |client: &super::tests::Client| {
                let frames = client.take_frames();
                super::tests::frames_with_id(&frames, clientbound::SYSTEM_CHAT).len()
            };
            assert_eq!((read(&first), read(&second)), (1, 0), "{threads:?}");
            let near = first_of(&stage.scene, 0);
            let heard = &stage.heard[&near.id];
            // 死亡消息和两条进服消息。 / The death message and two join messages.
            assert_eq!(heard[&clientbound::SYSTEM_CHAT], 3, "{threads:?}");
        }
    });
}

/// 命令换到别的维度里说给全服听的话，那里有没有岛都是一人一条。
/// What a command says to the whole server from another dimension is read once by each, whether
/// or not that dimension has an island.
#[test]
fn words_from_another_dimension_reach_everyone() {
    with_stack(|| {
        for (threads, nether) in [
            (None, false),
            (Some(0), false),
            (Some(2), false),
            (Some(0), true),
            (Some(2), true),
        ] {
            let mut stage = Stage::new(threads);
            if nether {
                let world = &mut stage.scene.server.world;
                world.force_chunk_in(DimId::Nether, mc_bamboo_core::ChunkPos::new(0, 0), true);
                stage.settle(20);
                assert_eq!(stage.scene.server.world.islands.len(), 4);
            }
            stage.heard.clear();
            for _ in 0..2 {
                console(
                    &stage.scene,
                    "execute in minecraft:the_nether run random roll 1..6",
                );
            }
            stage.settle(4);
            for (_, client) in stage.scene.clients.clone() {
                let heard = stage.heard.get(&client.id);
                let read = heard.and_then(|heard| heard.get(&clientbound::SYSTEM_CHAT));
                assert_eq!(read, Some(&2), "{threads:?} {nether}：{:?}", client.id);
            }
        }
    });
}
