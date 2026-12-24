//! 主控不借玩家就能做的事（[`crate::island::Borrow::Nobody`]）和借来全服玩家再做的结果
//! 相同：同一份脚本在两个世界里跑，一个按现在的做法，一个打开
//! [`always_borrow`](crate::island::Islands::always_borrow) 每次都借全服玩家，逐刻比每名
//! 玩家收到的字节、计分板、命令存储和每组的内容。
//!
//! What the master does without borrowing players ([`crate::island::Borrow::Nobody`]) ends the
//! same as borrowing everyone first: one script runs in two worlds, one as is and one with
//! [`always_borrow`](crate::island::Islands::always_borrow) borrowing everyone every time, and
//! every tick compares the bytes each player received, the scoreboard, command storage and
//! every group's content.

use mc_bamboo_protocol::packet::play::{ClientInformation, PlayRequest, RemoteChatSession};
use uuid::Uuid;

use super::{
    island_crossing_tests::{Act, act, first_of},
    island_hybrid_tests::{bounded, console, group_state, island_of_group, prepare},
    island_runtime_tests::align,
    island_split_tests::{Scene, set_up},
    tests::Harness,
};

/// 比较窗口里的一步。
///
/// One step in the compared window.
enum Step {
    Act(Act),
    /// 第几组的第一名玩家关掉帽子那一层皮肤。
    ///
    /// The first player of a group turns the hat layer off.
    Hat(usize),
    /// 第几组的第一名玩家换上签名聊天会话。
    ///
    /// The first player of a group installs a signed chat session.
    Session(usize),
    /// 换上这份 `#tick` 函数。
    ///
    /// Install this `#tick` function.
    Load(&'static str),
    /// 第几组的岛接下来这几刻不回来（只有混合驱动）。
    ///
    /// The island of a group stays away for the next ticks (hybrid drive only).
    Stall(usize, u64),
    /// 第几组的第一名玩家走到另一组的中心。
    ///
    /// The first player of a group walks to another group's centre.
    Walk(usize, usize),
}

/// 两个世界共用的签名密钥（RSA 密钥每次生成都不同）。
///
/// The signing key both worlds share (every generated RSA key differs).
struct Keys {
    private: rsa::RsaPrivateKey,
    der: Vec<u8>,
}

/// 换上每刻跑 `tick` 的函数集。
///
/// Install functions that run `tick` every tick.
pub(super) fn load(scene: &mut Scene, tick: &str) {
    let packs = &mut scene.server.world.master.global.packs;
    packs.data = std::sync::Arc::new(crate::datapack::DataGeneration {
        id: packs.data.id + 1,
        functions: crate::datapack::library::FunctionLibrary::from_sources(
            &[
                ("a:tick", tick),
                ("a:later", "scoreboard players add #later x 1"),
            ],
            &[("minecraft:tick", &["a:tick"])],
        ),
        ..Default::default()
    });
    packs.post_reload = false;
}

fn step(scene: &mut Scene, keys: &Keys, step: &Step) {
    match step {
        Step::Act(step) => act(scene, step),
        Step::Hat(group) => {
            let client = first_of(scene, *group);
            scene.server.request(
                &client,
                PlayRequest::ClientInformation(ClientInformation {
                    model_customisation: 0x3f,
                    ..super::tests::client_requesting(2)
                }),
            );
        }
        Step::Session(group) => {
            let client = first_of(scene, *group);
            let expires = 4_102_444_800_000;
            scene.server.request(
                &client,
                PlayRequest::ChatSession(RemoteChatSession {
                    session_id: Uuid::from_u128(50 + *group as u128),
                    expires_at_millis: expires,
                    public_key: keys.der.clone(),
                    key_signature: crate::chat::sign_profile(
                        &keys.private,
                        client.uuid,
                        expires,
                        &keys.der,
                    ),
                }),
            );
        }
        Step::Load(source) => load(scene, source),
        Step::Walk(group, to) => {
            let client = first_of(scene, *group);
            let center = scene.centers[*to];
            scene.server.move_to(
                &client,
                f64::from(center.x * 16) + 5.5,
                f64::from(center.z * 16) + 5.5,
            );
        }
        Step::Stall(group, ticks) => {
            if scene.server.world.hybrid() {
                let id = island_of_group(scene, *group);
                scene.server.world.stall_island(id, 1, *ticks);
            }
        }
    }
}

/// 函数写计分板和命令存储的各种样子：`@s`、名字、`@a`、写回、计划事件，和同一刻新建、删除
/// 计分目标（健康和统计都有）。
///
/// The ways functions write the scoreboard and command storage: `@s`, names, `@a`,
/// write-backs, scheduled events, and objectives created and removed within a tick (health
/// and a statistic).
const WRITES: &str = "scoreboard players add #t x 1\n\
     execute as @a run scoreboard players add @s x 1\n\
     execute as @a run scoreboard players operation #acc x *= #three x\n\
     execute as @a run scoreboard players operation #acc x += @s x\n\
     execute as @a store result score @s food run data get entity @s foodLevel\n\
     execute as @a store result storage a:b food int 1 run data get entity @s foodLevel\n\
     execute as @a run data modify storage a:b last set from entity @s XpLevel\n\
     scoreboard players add g1p0 x 10\n\
     scoreboard players add @a y 1\n\
     execute as @a run scoreboard players enable @s poke\n\
     execute if score #t x matches 3 run scoreboard objectives add fresh health\n\
     execute if score #t x matches 3 run scoreboard objectives add walked minecraft.custom:minecraft.play_time\n\
     execute if score #t x matches 3 run scoreboard objectives setdisplay below_name fresh\n\
     execute if score #t x matches 7 run scoreboard objectives remove fresh\n\
     execute if score #t x matches 7 run scoreboard objectives add fresh level\n\
     execute if score #t x matches 9 run scoreboard objectives remove walked\n\
     execute if score #t x matches 9 run schedule function a:later 3t\n\
     execute if score #t x matches 11 run scoreboard players reset * y\n\
     execute if score #t x matches 12 run team add red\n\
     execute as @a if score #t x matches 13 run team join red @s\n\
     execute as @a if score #t x matches 14 run scoreboard players reset @s x";

fn script() -> Vec<(u64, Step)> {
    use Step::{Act as A, Hat, Load, Session, Stall, Walk};
    vec![
        // 没有目标：血量、经验、统计都在变。
        // No objectives while health, experience and statistics change.
        (0, A(Act::Console("gamemode survival @a"))),
        (1, A(Act::Console("effect give @a minecraft:poison 60 1"))),
        (2, A(Act::Console("xp add {g1} 30 points"))),
        (3, Hat(1)),
        (4, Session(2)),
        (5, A(Act::Join("early"))),
        (6, A(Act::Chat(2, "signed or not"))),
        (7, A(Act::Leave(0))),
        // 建目标，显示一部分。
        // Objectives, some of them displayed.
        (8, A(Act::Console("scoreboard objectives add hp health"))),
        (
            8,
            A(Act::Console("scoreboard objectives setdisplay list hp")),
        ),
        (9, A(Act::Console("scoreboard objectives add lvl level"))),
        (
            9,
            A(Act::Console(
                "scoreboard objectives add hurt minecraft.custom:minecraft.damage_taken",
            )),
        ),
        (
            9,
            A(Act::Console("scoreboard objectives add died deathCount")),
        ),
        (
            9,
            A(Act::Console(
                "scoreboard objectives setdisplay sidebar hurt",
            )),
        ),
        (10, A(Act::Console("xp add @a 60 points"))),
        (11, A(Act::Console("damage {g1} 3"))),
        (12, A(Act::Join("late"))),
        (13, A(Act::Console("summon minecraft:cow {c1}"))),
        (
            14,
            A(Act::Console(
                "scoreboard players set @e[type=minecraft:cow] lvl 1",
            )),
        ),
        (14, A(Act::Console("scoreboard objectives add x dummy"))),
        (14, A(Act::Console("scoreboard objectives add y dummy"))),
        (14, A(Act::Console("scoreboard objectives add food dummy"))),
        (
            14,
            A(Act::Console("scoreboard objectives add poke trigger")),
        ),
        (
            14,
            A(Act::Console("scoreboard objectives setdisplay sidebar x")),
        ),
        (14, A(Act::Console("scoreboard players set #three x 3"))),
        // 数据包每刻写，中间同一刻新建和删除目标。
        // The data pack writes every tick, creating and removing objectives midway.
        (15, Load(WRITES)),
        (18, A(Act::Console("kill @e[type=minecraft:cow]"))),
        // 一个岛不回来，别的岛的写排着；这时 `@s` 换了岛，落地时要去别的岛上找他。
        // One island stays away, so the others' writes are held; an `@s` who changes islands
        // meanwhile must be found on the other island when they land.
        (19, Stall(0, 3)),
        (20, Walk(1, 2)),
        (24, A(Act::Command(2, "kill @s"))),
        (27, A(Act::Console("tp {g1} {c0}"))),
        (28, A(Act::Leave(2))),
        (29, A(Act::Chat(0, "bye"))),
        (31, A(Act::Console("scoreboard objectives remove hp"))),
        (32, A(Act::Console("xp add @a 5 levels"))),
    ]
}

/// 一次对照。`threads = 0` 是齐步，≥ 1 是混合驱动。
///
/// One comparison. `threads = 0` is lockstep, 1 or more the hybrid drive.
fn compare(seed: u64, threads: usize) {
    let (private, der) = crate::chat::service_key();
    let keys = Keys { private, der };
    let mut lean = set_up(seed, Harness::new_islands(2, threads));
    let mut full = set_up(seed, Harness::new_islands(2, threads));
    align(&mut lean, &mut full);
    for scene in [&mut lean, &mut full] {
        assert_eq!(scene.server.world.hybrid(), threads > 0);
        assert_eq!(scene.server.world.islands.len(), scene.centers.len());
        prepare(scene);
        for island in scene.server.world.islands.iter_mut() {
            assert!(
                island
                    .region
                    .service_keys
                    .replace(std::slice::from_ref(&keys.der))
            );
        }
    }
    full.server.world.islands.always_borrow = true;
    let script = script();
    let start = [&lean, &full].map(|scene| scene.server.world.islands.borrowed_everyone);
    for tick in 0..40_u64 {
        for (_, action) in script.iter().filter(|(at, _)| *at == tick) {
            step(&mut lean, &keys, action);
            step(&mut full, &keys, action);
        }
        lean.server.tick();
        full.server.tick();
        let what = format!("seed {seed} threads {threads} tick {tick}");
        for ((_, mine), (_, theirs)) in lean.clients.iter().zip(&full.clients) {
            let (mine_frames, their_frames) = (mine.take_frames(), theirs.take_frames());
            let ids = |frames: &[super::tests::Frame]| {
                frames.iter().map(|frame| frame.id).collect::<Vec<_>>()
            };
            assert!(
                mine_frames == their_frames,
                "{what}：玩家 {:?} 收到的字节不同，包 ID：{:?} 和 {:?}",
                mine.id,
                ids(&mine_frames),
                ids(&their_frames)
            );
        }
        let board = |scene: &Scene| {
            let global = scene.server.global();
            format!("{:?}\n{:?}", global.scoreboard(), global.command_storage)
        };
        assert!(
            board(&lean) == board(&full),
            "{what}：计分板或者命令存储不同"
        );
        for group in 0..lean.centers.len() {
            assert!(
                group_state(&mut lean, group) == group_state(&mut full, group),
                "{what}：第 {group} 组的内容和时钟不同"
            );
        }
        if lean.server.world.islands.all_parked() {
            lean.server.world.assert_island_invariants();
        }
        assert!(lean.server.world.islands.several(), "{what}：一直是多个岛");
    }
    let score = |name: &str, objective: &str| {
        lean.server
            .global()
            .scoreboard()
            .score_value(name, objective)
    };
    assert!(
        score("#t", "x").is_some_and(|ticks| ticks > 20),
        "函数每刻都跑了"
    );
    assert_eq!(score("#later", "x"), Some(1), "计划事件跑过一次");
    assert!(
        score("g1p0", "hurt").is_some_and(|hurt| hurt > 0),
        "统计写进了目标"
    );
    assert_eq!(score("g2p0", "died"), Some(1), "死亡计数");
    let borrowed = [&lean, &full].map(|scene| scene.server.world.islands.borrowed_everyone);
    assert!(
        borrowed[0] - start[0] < (borrowed[1] - start[1]) / 2,
        "借全服玩家的次数没有少下来：{borrowed:?}"
    );
    for scene in [&mut lean, &mut full] {
        scene.server.world.release_stalls_for_test();
        scene.server.shut_down();
    }
}

/// 齐步驱动、多个岛。
///
/// The lockstep drive with several islands.
#[test]
fn lockstep_landing_without_borrowing_matches_borrowing_everyone() {
    bounded(|| {
        for seed in [31, 32] {
            compare(seed, 0);
        }
    });
}

/// 混合驱动，中间有一个岛三刻不回来。
///
/// The hybrid drive, with one island staying away for three ticks midway.
#[test]
fn hybrid_landing_without_borrowing_matches_borrowing_everyone() {
    bounded(|| {
        for seed in [31, 32] {
            compare(seed, 4);
        }
    });
}

/// 没有目标在用时血量和经验一直变也不借任何人；建了目标以后只发包，仍然不借，分数照样写进去。
///
/// With no objective in use, changing health and experience borrow nobody; with one, the
/// change is only sent, still borrows nobody, and scores are written.
#[test]
fn criteria_never_borrow_players() {
    bounded(|| {
        for threads in [0, 4] {
            let mut scene = super::island_hybrid_tests::scene(31, threads);
            prepare(&mut scene);
            console(&scene, "gamemode survival @a");
            console(&scene, "effect give @a minecraft:poison 60 1");
            for tracked in [false, true] {
                if tracked {
                    console(&scene, "scoreboard objectives add hp health");
                    console(&scene, "scoreboard objectives setdisplay list hp");
                }
                for _ in 0..3 {
                    scene.server.tick();
                }
                let before = scene.server.world.islands.borrowed_everyone;
                let mut seen = Vec::new();
                for _ in 0..30 {
                    scene.server.tick();
                    let board = scene.server.global().scoreboard();
                    seen.extend(board.score_value("g1p0", "hp"));
                }
                assert_eq!(
                    scene.server.world.islands.borrowed_everyone, before,
                    "threads {threads}，有目标 {tracked}：借了全服玩家"
                );
                assert_eq!(!seen.is_empty(), tracked);
                assert!(
                    !tracked || seen.last() < seen.first(),
                    "分数跟着血量往下走：{seen:?}"
                );
            }
            scene.server.shut_down();
        }
    });
}

/// 几个岛的写连着落地：每批只给落地的那个岛发一次快照，全部落完再给所有岛发一次。每批都给所有
/// 岛发，花的时间就是岛数的平方。
///
/// Several islands' writes landing in a row: each batch publishes to the island it lands on,
/// and every island gets one snapshot at the end. Publishing to all of them after each batch
/// costs the square of their number.
#[test]
fn landings_in_a_row_publish_to_every_island_once() {
    bounded(|| {
        let mut scene = super::island_hybrid_tests::scene(31, 4);
        prepare(&mut scene);
        console(&scene, "scoreboard objectives add x dummy");
        let islands = scene.server.world.islands.len() as u64;
        assert_eq!(islands, 3);
        let mut publishes = |tick: &str| {
            load(&mut scene, tick);
            for _ in 0..3 {
                scene.server.tick();
            }
            let before = crate::global::full_publishes();
            for _ in 0..10 {
                scene.server.tick();
            }
            (crate::global::full_publishes() - before) / 10
        };
        let idle = publishes("");
        let writing = publishes("execute as @a run scoreboard players add @s x 1");
        assert_eq!(writing - idle, islands + islands);
        scene.server.shut_down();
    });
}

/// 哪些函数写不用借玩家，哪些照旧要借。
///
/// Which function writes borrow nobody and which still do.
#[test]
fn function_writes_borrow_only_when_they_look_at_other_players() {
    let alone = [
        "execute as @a run scoreboard players add @s x 1",
        "execute as @a run scoreboard players set @s[level=0..] x 1",
        "scoreboard players set g1p0 x 5",
        "scoreboard players operation #a x += g2p0 x",
        "scoreboard players reset * x",
        "execute as @a run scoreboard players enable @s poke",
        "execute as @a store result score @s x run data get entity @s foodLevel",
        "execute as @a store success storage a:b c byte 1 run data get entity @s foodLevel",
        "data modify storage a:b c set value 1",
        "execute as @a run data modify storage a:b c set from entity @s foodLevel",
        "schedule function a:later 4t",
    ];
    let borrows = [
        "scoreboard players add @a x 1",
        "execute as @a run scoreboard players operation @s x += @r x",
        "scoreboard players add @e[limit=1] x 1",
        "scoreboard objectives add z dummy",
        "scoreboard objectives setdisplay sidebar x",
        "execute as @a run team join red @s",
    ];
    bounded(move || {
        for threads in [0, 4] {
            let mut scene = super::island_hybrid_tests::scene(31, threads);
            prepare(&mut scene);
            console(&scene, "scoreboard objectives add x dummy");
            console(&scene, "scoreboard objectives add poke trigger");
            console(&scene, "team add red");
            for (line, expected) in alone
                .iter()
                .map(|line| (line, false))
                .chain(borrows.iter().map(|line| (line, true)))
            {
                load(&mut scene, "");
                scene.server.tick();
                scene.server.tick();
                load(&mut scene, line);
                let before = scene.server.world.islands.borrowed_everyone;
                scene.server.tick();
                scene.server.tick();
                assert_eq!(
                    scene.server.world.islands.borrowed_everyone > before,
                    expected,
                    "threads {threads}：`{line}`"
                );
            }
            scene.server.shut_down();
        }
    });
}
