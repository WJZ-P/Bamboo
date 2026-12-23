//! 选实体的命令每刻跑一次要多久，和岛数的关系。
//!
//! 每个岛一处「基地」：两名玩家，一批不会动的生物、散着的掉落物、箱子和漏斗，视距 10。命令从
//! 三个入口发：控制台（主控上执行，要看全部岛）、`#minecraft:tick` 函数（各岛在自己的一刻里
//! 跑）、循环命令方块（在它所在的岛上跑）。齐步驱动，全在一条线程上，所以指令数和耗时不受
//! 别的程序影响，减掉「什么都不发」的那一档就是命令自己的开销。
//!
//! `cargo test -p mc-bamboo-game --release --lib wide_command_bench -- --ignored --nocapture --test-threads 1`
//!
//! 环境变量：`BENCH_ISLANDS`（岛数，缺省 `1,10,30`）、`BENCH_TICKS`（每一档量几刻，缺省 20）、
//! `BENCH_FROM`（`console` / `function` / `blocks` 里只跑一个）、`BENCH_ONLY`（只跑名字里含这一段
//! 的）、`BENCH_VIEW`（视距，缺省 10）。
//!
//! What a command that selects entities costs when it runs every tick, against the number of
//! islands. Each island is a small base: two players, a crowd of motionless mobs, dropped items,
//! chests and hoppers, view distance 10. Commands come in three ways: the console (runs on the
//! master and sees every island), a `#minecraft:tick` function (each island runs it in its own
//! tick) and repeating command blocks (run on their own island). The drive is lockstep on one
//! thread, so instruction counts do not depend on other programs; subtracting the idle row leaves
//! the command alone.

use std::time::Instant;

use mc_bamboo_blocks::{
    HopperEntity,
    entity::{Entity, mob::MobType},
};
use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
use mc_bamboo_data::{blocks, items, packets::play::clientbound};
use mc_bamboo_protocol::item::ItemStack;

use super::{
    WorldConfig,
    entity_phase_bench::{list_from_env, number_from_env, process_counters},
    island_split_tests::{Y, region_at, with_stack},
    tests::{Client, Harness, client_requesting},
};
use crate::{
    container::{ContainerKind, entry_in},
    inbound::Inbound,
};

/// 每个岛上不会动的生物。前 [`MANY`] 头牛带 `many` 标签。
/// Motionless mobs per island. The first [`MANY`] cows are tagged `many`.
const MOBS: usize = 120;
const MANY: usize = 10;
/// 前几个岛各有一头带 `few` 标签的牛。 / The first few islands hold one cow tagged `few`.
const FEW: usize = 3;
const ITEMS: usize = 48;
/// 这一档每刻之前在每个岛上丢一个带 `junk` 标签的掉落物，让命令有东西可杀。
/// This case drops one item tagged `junk` on every island before each tick, for it to kill.
const KILL_JUNK: &str = "kill-items";
/// 这一档每刻之前在最后一个岛上放一颗末影水晶。
/// This case puts one end crystal on the last island before each tick.
const KILL_CRYSTAL: &str = "kill-crystal";

struct Scene {
    server: Harness,
    clients: Vec<Client>,
    centers: Vec<ChunkPos>,
}

/// 和压测工具一样的方形螺旋，两处相隔 40 个区块。
/// The square spiral of the load test tool, 40 chunks apart.
fn center(mut n: i32) -> ChunkPos {
    if n == 0 {
        return ChunkPos::new(0, 0);
    }
    n -= 1;
    let mut ring = 1;
    while n >= 8 * ring {
        n -= 8 * ring;
        ring += 1;
    }
    let (side, k) = (2 * ring, n % (2 * ring));
    let (x, z) = [
        (ring, -ring + 1 + k),
        (ring - 1 - k, ring),
        (-ring, ring - 1 - k),
        (-ring + 1 + k, -ring),
    ][(n / side) as usize];
    ChunkPos::new(x * 40, z * 40)
}

impl Scene {
    fn new(islands: usize) -> Self {
        let view = number_from_env("BENCH_VIEW", 10) as i32;
        let mut server = Harness::from_config(
            WorldConfig {
                view_distance: view,
                max_players: 1000,
                online_mode: false,
                enforce_secure_profile: false,
                island_threads: 0,
                islands: true,
                ..Default::default()
            },
            true,
        );
        let rules = server.world.master.global.rules_mut();
        rules.assign(mc_bamboo_data::gamerules::RANDOM_TICK_SPEED, "0");
        rules.assign(mc_bamboo_data::gamerules::SPAWN_MOBS, "false");
        server.world.publish_global();
        let centers: Vec<ChunkPos> = (0..islands as i32).map(center).collect();
        let mut clients = Vec::new();
        for (index, at) in centers.iter().enumerate() {
            for seat in 0..2 {
                let client =
                    server.join_with(&format!("B{index:02}{seat}"), client_requesting(view as i8));
                server.tick();
                server.confirm_teleport(&client);
                server.load_player(&client);
                server.tick();
                server.move_to(
                    &client,
                    f64::from(at.x * 16) + 8.5 + f64::from(seat),
                    f64::from(at.z * 16) + 8.5,
                );
                clients.push(client);
            }
        }
        let mut scene = Self {
            server,
            clients,
            centers,
        };
        let mut quiet = 0;
        while quiet < 30 {
            quiet = if scene.tick() == 0 { quiet + 1 } else { 0 };
        }
        for (index, at) in scene.centers.clone().into_iter().enumerate() {
            scene.furnish(index, at);
        }
        for _ in 0..5 {
            scene.tick();
        }
        assert_eq!(
            scene.server.world.islands.ids().len(),
            islands,
            "一处一个岛"
        );
        scene
    }

    fn furnish(&mut self, index: usize, at: ChunkPos) {
        let region = region_at(&mut self.server.world, at);
        let kinds = [
            MobType::Cow,
            MobType::Sheep,
            MobType::Pig,
            MobType::Chicken,
            MobType::Villager,
            MobType::Zombie,
        ];
        let spot = |i: usize, dy: i32| {
            Vec3::new(
                f64::from(at.x * 16 - 40 + (i as i32 % 12) * 7) + 0.5,
                f64::from(Y + dy),
                f64::from(at.z * 16 - 40 + (i as i32 / 12) * 7) + 0.5,
            )
        };
        for i in 0..MOBS {
            let mut mob = Entity::by_mob_type(kinds[i % kinds.len()], spot(i, 1));
            if let Some(state) = mob.kind.mob_mut() {
                state.no_ai = true;
                state.no_gravity = true;
            }
            if i % kinds.len() == 0 {
                if i / kinds.len() < MANY {
                    mob.tags_mut().push("many".into());
                }
                if i == 0 && index < FEW {
                    mob.tags_mut().push("few".into());
                }
            }
            region.entities.spawn(mob);
        }
        for i in 0..ITEMS {
            region.entities.spawn(Entity::ground_item_with_delta(
                spot(i, 2).add(Vec3::new(3.0, 0.0, 3.0)),
                ItemStack::new(items::IRON_INGOT, 1),
                Vec3::default(),
            ));
        }
        for i in 0..40 {
            let pos = BlockPos::containing(spot(i, 5));
            region.chunks.set_block(pos, blocks::HOPPER);
            entry_in(&mut region.containers, pos, ContainerKind::Hopper);
            region
                .block_entities
                .insert(Box::new(HopperEntity::new(pos)));
            entry_in(
                &mut region.containers,
                pos.offset(1, 0, 0),
                ContainerKind::Chest,
            )
            .slots[0] = ItemStack::new(items::DIAMOND, 1);
        }
    }

    /// 跑一刻，收下包、确认区块批次。返回这一刻收到的批次数。
    /// Run one tick, take the packets and acknowledge chunk batches; returns how many came.
    fn tick(&mut self) -> usize {
        self.server.tick();
        let mut batches = 0;
        for client in &self.clients {
            for frame in client.take_frames() {
                if frame.id == clientbound::CHUNK_BATCH_FINISHED {
                    self.server.acknowledge_batch(client, 64.0);
                    batches += 1;
                }
            }
        }
        batches
    }

    fn drop_junk(&mut self) {
        for at in &self.centers {
            let mut junk = Entity::ground_item_with_delta(
                Vec3::new(
                    f64::from(at.x * 16) + 0.5,
                    f64::from(Y + 2),
                    f64::from(at.z * 16) + 60.5,
                ),
                ItemStack::new(items::DIRT, 1),
                Vec3::default(),
            );
            junk.tags_mut().push("junk".into());
            region_at(&mut self.server.world, *at).entities.spawn(junk);
        }
    }

    fn place_crystal(&mut self) {
        let at = *self.centers.last().expect("有岛");
        let spot = Vec3::new(
            f64::from(at.x * 16) + 0.5,
            f64::from(Y + 2),
            f64::from(at.z * 16) + 60.5,
        );
        region_at(&mut self.server.world, at)
            .entities
            .spawn(mc_bamboo_blocks::entity::end_crystal::entity(spot));
    }

    fn console(&self, line: &str) {
        self.server
            .inbox_sender()
            .send(Inbound::ConsoleCommand(line.to_owned()))
            .expect("世界还在");
    }

    /// 装上（或者去掉）每刻函数。 / Install (or remove) the tick function.
    fn install(&mut self, body: Option<&str>) {
        let packs = &mut self.server.world.master.global.packs;
        let sources: Vec<(&str, &str)> = body.map(|body| ("b:tick", body)).into_iter().collect();
        let tick: &[&str] = if body.is_some() { &["b:tick"] } else { &[] };
        packs.data = std::sync::Arc::new(crate::datapack::DataGeneration {
            id: packs.data.id + 1,
            functions: crate::datapack::library::FunctionLibrary::from_sources(
                &sources,
                &[("minecraft:tick", tick)],
            ),
            ..Default::default()
        });
        packs.post_reload = false;
        self.server.world.publish_global();
    }
}

/// 从哪里发。 / Where the lines come from.
#[derive(Clone, Copy, PartialEq)]
enum From {
    Console,
    Function,
    Blocks,
}

/// 每刻跑的几行命令。 / The lines run every tick.
struct Case {
    name: &'static str,
    lines: &'static [&'static str],
}

const CASES: &[Case] = &[
    Case {
        name: "as-0",
        lines: &["execute as @e[type=cow,tag=nobody] at @s run particle flame ~ ~1 ~"],
    },
    Case {
        name: "as-few",
        lines: &["execute as @e[type=cow,tag=few] at @s run particle flame ~ ~1 ~"],
    },
    // 不写 `type=`：标签没有索引，全部实体都要看一遍。
    // No `type=`: tags have no index, so every entity is looked at.
    Case {
        name: "as-tag-only",
        lines: &["execute as @e[tag=few] at @s run particle flame ~ ~1 ~"],
    },
    Case {
        name: "as-many",
        lines: &["execute as @e[type=cow,tag=many] at @s run particle flame ~ ~1 ~"],
    },
    Case {
        name: "as-many-block",
        lines: &["execute as @e[type=cow,tag=many] at @s run fill ~ ~3 ~ ~ ~3 ~ air"],
    },
    Case {
        name: "near-players",
        lines: &[
            "execute as @a at @s if entity @e[type=!player,distance=..5] run effect give @s speed 5 0 true",
        ],
    },
    Case {
        name: "kill-0",
        lines: &["kill @e[type=arrow]"],
    },
    Case {
        name: KILL_JUNK,
        lines: &["kill @e[type=item,tag=junk]"],
    },
    Case {
        name: KILL_CRYSTAL,
        lines: &["kill @e[type=end_crystal]"],
    },
    Case {
        name: "if-entity",
        lines: &["execute if entity @e[type=cow,tag=many]"],
    },
    Case {
        name: "if-entity-run",
        lines: &["execute if entity @e[type=cow,tag=many] run scoreboard players set #a x 1"],
    },
    Case {
        name: "score-many",
        lines: &["scoreboard players set @e[type=cow,tag=many] x 1"],
    },
    Case {
        name: "tag-many",
        lines: &[
            "tag @e[type=cow,tag=many] add seen",
            "tag @e[type=cow,tag=many] remove seen",
        ],
    },
    Case {
        name: "tp-few",
        lines: &["execute as @e[type=cow,tag=few] at @s run tp @s ~ ~ ~"],
    },
    Case {
        name: "tp-many",
        lines: &["execute as @e[type=cow,tag=many] at @s run tp @s ~ ~ ~"],
    },
    Case {
        name: "effect-many",
        lines: &["effect give @e[type=cow,tag=many] speed 5 0 true"],
    },
    Case {
        name: "store-data",
        lines: &[
            "execute store result score #h x run data get entity @e[type=cow,limit=1,sort=arbitrary] Health",
        ],
    },
    Case {
        name: "ten",
        lines: &[
            "execute as @e[type=cow,tag=nobody] at @s run particle flame ~ ~1 ~",
            "execute as @e[type=cow,tag=few] at @s run particle flame ~ ~1 ~",
            "execute as @e[type=cow,tag=many] at @s run particle flame ~ ~1 ~",
            "execute as @a at @s if entity @e[type=!player,distance=..5] run effect give @s speed 5 0 true",
            "kill @e[type=arrow]",
            "execute if entity @e[type=cow,tag=many] run scoreboard players set #a x 1",
            "scoreboard players set @e[type=cow,tag=many] x 1",
            "tag @e[type=cow,tag=many] add seen",
            "execute as @e[type=cow,tag=few] at @s run tp @s ~ ~ ~",
            "execute store result score #h x run data get entity @e[type=cow,limit=1,sort=arbitrary] Health",
        ],
    },
];

struct Cost {
    instructions: f64,
    ms: f64,
    joins: f64,
}

fn measure(scene: &mut Scene, from: From, case: Option<&Case>, ticks: usize) -> Cost {
    let lines = case.map_or(&[][..], |case| case.lines);
    match from {
        From::Function => {
            // 函数只有主控换代那一刻要等，先装好再量。
            scene.install((!lines.is_empty()).then(|| lines.join("\n")).as_deref());
        }
        From::Blocks => {
            for (index, line) in lines.iter().enumerate() {
                let line = line.replace('"', "\\\"");
                scene.console(&format!(
                    "setblock {} {} 40 repeating_command_block{{auto:1b,TrackOutput:0b,Command:\"{line}\"}}",
                    2 * index,
                    Y + 8,
                ));
            }
        }
        From::Console => {}
    }
    for _ in 0..3 {
        scene.tick();
    }
    let joined = scene.server.world.islands.unified;
    let (mut spent, mut used) = (0, 0);
    for _ in 0..ticks {
        if case.is_some_and(|case| case.name == KILL_JUNK) {
            scene.drop_junk();
        }
        if case.is_some_and(|case| case.name == KILL_CRYSTAL) {
            scene.place_crystal();
        }
        if from == From::Console {
            for line in lines {
                scene.console(line);
            }
        }
        for host in scene.server.world.master.host.iter() {
            host.flush_io();
        }
        let before = process_counters();
        let began = Instant::now();
        assert!(scene.server.world.tick().is_continue());
        spent += began.elapsed().as_nanos();
        if let (Some(before), Some(after)) = (before, process_counters()) {
            used += after.0 - before.0;
        }
        for client in &scene.clients {
            client.discard_frames();
        }
    }
    let joins = scene.server.world.islands.unified - joined;
    match from {
        From::Function => scene.install(None),
        From::Blocks => scene.console(&format!("fill 0 {} 40 40 {} 40 air", Y + 8, Y + 8)),
        From::Console => {}
    }
    scene.tick();
    Cost {
        instructions: used as f64 / ticks as f64 / 1e6,
        ms: spent as f64 / ticks as f64 / 1e6,
        joins: joins as f64 / ticks as f64,
    }
}

#[test]
#[ignore = "选实体的命令每刻一次 / commands that select entities, once a tick"]
fn wide_commands() {
    with_stack(|| {
        let ticks = number_from_env("BENCH_TICKS", 20);
        let entrance = std::env::var("BENCH_FROM").ok();
        let only = std::env::var("BENCH_ONLY").ok();
        for islands in list_from_env("BENCH_ISLANDS", &[1, 10, 30]) {
            let mut scene = Scene::new(islands);
            scene.console("scoreboard objectives add x dummy");
            scene.tick();
            let (chunks, entities) = scene
                .server
                .world
                .islands
                .iter()
                .map(|island| {
                    (
                        island.region.chunks.loaded_count().unwrap_or(0),
                        island.region.entities.len(),
                    )
                })
                .fold((0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1));
            println!(
                "WIDE islands={islands} centers={} chunks={chunks} entities={entities}",
                scene.centers.len()
            );
            for (label, from) in [
                ("console", From::Console),
                ("function", From::Function),
                ("blocks", From::Blocks),
            ] {
                if entrance.as_deref().is_some_and(|one| one != label) {
                    continue;
                }
                let idle = measure(&mut scene, from, None, ticks);
                println!(
                    "WIDE islands={islands} from={label} case=idle ins={:.2}M ms={:.3} joins=0",
                    idle.instructions, idle.ms
                );
                for case in CASES {
                    if only
                        .as_deref()
                        .is_some_and(|only| !case.name.contains(only))
                    {
                        continue;
                    }
                    let cost = measure(&mut scene, from, Some(case), ticks);
                    println!(
                        "WIDE islands={islands} from={label} case={} ins=+{:.2}M ms=+{:.3} joins={:.1}",
                        case.name,
                        cost.instructions - idle.instructions,
                        cost.ms - idle.ms,
                        cost.joins,
                    );
                }
            }
            scene.server.shut_down();
        }
    });
}
