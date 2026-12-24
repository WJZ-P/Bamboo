//! 多岛的跨岛部分（岛的实施计划第 6 节第 10 步 b 段、4.1、4.4）：主控借玩家执行命令和
//! 聊天、跨岛传送的离境和到达、进出服。齐步驱动下，凡是不涉及「玩家换岛」的事都和整个
//! 世界一个岛时逐位相同；换岛的传送晚一刻（计划 4.3），单独核对不变量。
//!
//! Cross-island parts of multi-island mode (island plan, step 10 part b, 4.1,
//! 4.4): the master borrowing players for commands and chat, departures and
//! arrivals for cross-island teleports, joins and leaves. Under the lockstep
//! drive everything that does not move a player between islands matches the
//! single-island world bit for bit; a teleport that changes islands lands a
//! tick later (plan 4.3) and is checked through invariants.

use mc_bamboo_blocks::entity::{Entity, mob::MobType};
use mc_bamboo_core::{BlockPos, DimId, Vec3};
use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_protocol::{codec::Reader, packet::play::PlayRequest};
use mc_bamboo_world::director::RegionId;

use super::{
    island_split_tests::{Scene, Y, at, region_of_player, set_up, with_stack},
    tests::{Client, Frame, Harness},
};

/// 名单里这名玩家的名字。
pub(super) fn name_of(scene: &mut Scene, client: &Client) -> String {
    region_of_player(&mut scene.server.world, client.id).players[&client.id]
        .name
        .clone()
}

/// 让这名玩家成为 OP（权限等级 4）。
pub(super) fn make_op(scene: &mut Scene, client: &Client) {
    region_of_player(&mut scene.server.world, client.id)
        .players
        .get_mut(&client.id)
        .expect("在世界里")
        .permission_level = 4;
}

pub(super) fn island_of(scene: &Scene, client: &Client) -> RegionId {
    scene
        .server
        .world
        .islands
        .island_of_player(client.id)
        .expect("在某个岛上")
}

/// 第 `group` 组的第一名玩家。
pub(super) fn first_of(scene: &Scene, group: usize) -> Client {
    scene
        .clients
        .iter()
        .find(|(index, _)| *index == group)
        .map(|(_, client)| client.clone())
        .expect("每组至少一名玩家")
}

/// 回归：主控借玩家执行 `/tp` 时，被传送的玩家在发起人岛的玩家网格里留下的登记要跟着
/// 还回去。原来只借玩家表、出站链路、对端 IP 和最后操作时刻，网格条目写进了发起人的岛，
/// 还回去以后那里多一个幽灵，玩家自己岛上的网格还是旧位置。
///
/// Regression: when the master borrows players for `/tp`, the teleported
/// player's grid entry must go back with them. The borrow used to cover only
/// the player table, link, peer IP and last action, so the entry landed in
/// the sender's island grid (a ghost after the return) while the player's
/// own island kept the old cell.
#[test]
fn a_teleport_command_leaves_no_ghost_in_the_senders_player_grid() {
    with_stack(|| {
        let mut scene = set_up(21, Harness::new_islands(2, 0));
        let sender = first_of(&scene, 0);
        let target = first_of(&scene, 1);
        make_op(&mut scene, &sender);
        let (here, there) = (island_of(&scene, &sender), island_of(&scene, &target));
        assert_ne!(here, there, "两人在不同的岛上");
        // 传送到目标自己那一组里的另一点：他不换岛。
        // Somewhere else in the target's own group: no island change.
        let to = at(scene.centers[1], 12, Y + 1, 12);
        let name = name_of(&mut scene, &target);
        scene.server.request(
            &sender,
            PlayRequest::unsigned_command(format!("tp {name} {} {} {}", to.x, to.y, to.z)),
        );
        scene.server.tick();
        let world = &scene.server.world;
        let grid_of = |id: RegionId| {
            world
                .islands
                .get(id)
                .expect("在表里")
                .region
                .player_grid
                .placed_players()
        };
        assert!(
            !grid_of(here).contains(&target.id),
            "发起人的岛的网格里没有被传送的人"
        );
        assert!(grid_of(there).contains(&target.id));
        let region = &world.islands.get(there).expect("在表里").region;
        let position = region.players[&target.id].position();
        assert_eq!(
            (position.x, position.z),
            (f64::from(to.x) + 0.5, f64::from(to.z) + 0.5),
            "整数坐标落在格子中心"
        );
        let near: Vec<_> = region
            .player_grid
            .near(position.x, position.z, 1.0)
            .collect();
        assert!(near.contains(&target.id), "网格里是新位置");
        scene.server.world.assert_island_invariants();
    });
}

/// 比较窗口里的一步：谁在第几刻做什么。
pub(super) enum Act {
    /// 第几组的第一名玩家发一条命令（不带斜杠）。
    Command(usize, &'static str),
    /// 第几组的第一名玩家发一条聊天。
    Chat(usize, &'static str),
    /// 控制台命令。
    Console(&'static str),
    /// 新玩家进服（出生点在第 0 组）。
    Join(&'static str),
    /// 第几组的最后一名玩家离开。
    Leave(usize),
}

/// 做一步。`{gN}` 换成第 N 组第一名玩家的名字，`{cN}` 换成第 N 组中心旁边一格的坐标。
pub(super) fn act(scene: &mut Scene, step: &Act) {
    let expand = |scene: &mut Scene, text: &str| {
        let mut out = text.to_owned();
        for group in 0..scene.centers.len() {
            let client = first_of(scene, group);
            let name = name_of(scene, &client);
            out = out.replace(&format!("{{g{group}}}"), &name);
            let spot = at(scene.centers[group], 11, Y + 1, 5);
            out = out.replace(
                &format!("{{c{group}}}"),
                &format!("{} {} {}", spot.x, spot.y, spot.z),
            );
        }
        out
    };
    match *step {
        Act::Command(group, text) => {
            let client = first_of(scene, group);
            let line = expand(scene, text);
            scene
                .server
                .request(&client, PlayRequest::unsigned_command(line));
        }
        Act::Chat(group, text) => {
            let client = first_of(scene, group);
            scene
                .server
                .request(&client, PlayRequest::unsigned_chat(text));
        }
        Act::Console(text) => {
            let line = expand(scene, text);
            scene
                .server
                .inbox_sender()
                .send(crate::inbound::Inbound::ConsoleCommand(line))
                .expect("世界还在");
        }
        Act::Join(name) => {
            let client = scene.server.join(name);
            scene.clients.push((0, client));
        }
        Act::Leave(group) => {
            let client = scene
                .clients
                .iter()
                .rev()
                .find(|(index, _)| *index == group)
                .map(|(_, client)| client.clone())
                .expect("这一组有人");
            scene.server.leave(&client);
        }
    }
}

/// 不换岛的跨岛命令、聊天、控制台命令、进出服：齐步驱动下多岛和整个世界一个岛逐位相同
/// （每刻比每组的内容、岛的时钟、每名玩家收到的全部字节；窗口里不取岛的随机数、不生成
/// 新实体）。主控借玩家执行，选择器 `@a`、玩家名、广播、给 OP 的反馈、Tab 名单都和一个岛
/// 时一样，跨岛也不晚一刻。
///
/// Cross-island commands that move nobody between islands, chat, console
/// commands, joins and leaves: under the lockstep drive the multi-island world
/// matches the single-island one bit for bit (per-group content, island
/// clocks and every player's bytes each tick; no island random draws and no
/// new entities in the window). The master borrows players, so `@a`, names,
/// broadcasts, op feedback and the tab list behave as on one island, with no
/// extra tick across islands.
#[test]
fn cross_island_commands_and_chat_match_one_island() {
    with_stack(|| {
        for seed in [31_u64, 32] {
            run_cross_island(seed, false);
        }
    });
}

/// 改坏确认：借玩家时一个都不借，上面的对照要报出来（`@a` 只到得了本岛的人）。
///
/// Break-it check: borrowing nobody must fail the comparison above (`@a`
/// only reaches the sender's island).
#[test]
fn borrowing_nobody_is_caught() {
    with_stack(|| {
        let caught = std::panic::catch_unwind(|| run_cross_island(31, true));
        assert!(caught.is_err(), "不借玩家没有被抓到");
    });
}

/// [`cross_island_commands_and_chat_match_one_island`] 的一次运行；`lend_nothing` 为真时
/// 多岛那份借玩家时一个都不借。
fn run_cross_island(seed: u64, lend_nothing: bool) {
    let script: Vec<(u64, Act)> = vec![
        (1, Act::Command(0, "gamemode creative @a")),
        // 放东西用 `/loot give`（官方只 `Inventory.add`）：`/give` 照官方每堆从岛的音效种子源取数、
        // 丢假物品，多岛时各岛的随机源和实体种子本来就和对照的不同（计划 3.3），逐字节比不了。
        // 跨岛的 `/give` 由 `island_command_tests` 和 `command_dims_tests` 看。
        // Items arrive through `/loot give` (vanilla only calls `Inventory.add`): `/give` draws
        // from the island's sound seed source and drops a fake item per stack like vanilla,
        // and island random sources and entity seeds differ from the control's by design
        // (plan 3.3), so it cannot be compared byte for byte. `island_command_tests` and
        // `command_dims_tests` cover `/give` across islands.
        // 给的东西不完成会公告的进度：公告跨岛晚一刻到，只有一个岛时当刻到。
        // What is given completes no announced advancement: an announcement reaches the other
        // islands a tick later, but arrives at once with a single island.
        (
            2,
            Act::Command(1, "loot give @a loot minecraft:blocks/granite"),
        ),
        (3, Act::Command(2, "tellraw @a {\"text\":\"hi\"}")),
        (4, Act::Chat(2, "hello everyone")),
        (5, Act::Console("say from the console")),
        (6, Act::Command(0, "tp {g1} {c1}")),
        (7, Act::Command(1, "msg {g2} psst")),
        (8, Act::Command(2, "gamemode survival {g0}")),
        (9, Act::Command(0, "time set 1000")),
        (
            10,
            Act::Console("loot give {g2} loot minecraft:blocks/dirt"),
        ),
        (11, Act::Join("late")),
        (13, Act::Command(1, "clear @a minecraft:granite")),
        (15, Act::Leave(2)),
        (16, Act::Chat(0, "bye")),
        (18, Act::Command(0, "list")),
        // 按名随机序列全世界一份（在主控上）：两个岛上先后取同一条序列，接着往下走。
        // One named sequence per world (on the master): two islands draw from it in turn.
        (
            19,
            Act::Command(1, "random value 1..1000000 minecraft:shared"),
        ),
        (
            20,
            Act::Command(0, "random value 1..1000000 minecraft:shared"),
        ),
        (
            21,
            Act::Command(1, "loot give @a loot minecraft:blocks/gravel"),
        ),
        // `@e` 现在也看非玩家实体；`/tp` 与 `/kill` 的范围要按 `SCOPES` 拼整个世界。
        // 没有非玩家实体时选择器照样走同一条路径，反馈在两个世界里逐位相同。
        (22, Act::Command(0, "kill @e[type=minecraft:item]")),
        // `/damage` 能选中非玩家实体，范围按 `SCOPES` 和 `/kill` 一样拼整个世界。
        (23, Act::Command(1, "damage @e[type=minecraft:item] 1")),
        (24, Act::Console("setblock 8 -60 8 minecraft:stone")),
    ];
    run_script(seed, lend_nothing, &script, None, Packets::InOrder);
}

/// 主控不借玩家就落地的计分改动、进出服和函数写，齐步驱动下多岛和一个岛结果相同：每刻的
/// 计分板、每组的内容、每名玩家收到的包一样。目标在进行中建立、显示和删除。分数包在同一刻里
/// 的位置本来就不同（一个岛时当场发，多岛时等岛交回），所以每刻的包排了序再比。另一遍有每刻
/// 写分数的函数，有一次在同一刻里删除又新建目标；函数阶段和同一刻的命令、进出服谁先也本来
/// 就不同，这一遍没有人进出，也不比包（多岛之间逐字节的比较在 `borrow_nobody_tests`）。
///
/// Score changes, joins, leaves and function writes the master lands without borrowing players
/// end the same with several islands (lockstep) as with one: the scoreboard, every group's
/// content and the packets each player gets, every tick. Objectives appear, are displayed and go
/// away midway. Score packets sit elsewhere within the tick by design (sent at once with one
/// island, at hand-back with several), so each tick's packets are sorted before comparing. The
/// other pass has a function writing scores every tick, once removing and recreating an
/// objective within the tick; whether functions run before the same tick's commands, joins
/// and leaves also differs by design, so in that pass nobody comes or goes and the packets are
/// skipped (`borrow_nobody_tests` compares several islands byte for byte).
#[test]
fn score_changes_match_one_island() {
    let mut script = vec![
        (1, Act::Console("xp add @a 7 points")),
        (2, Act::Console("scoreboard objectives add lvl level")),
        (2, Act::Console("scoreboard objectives setdisplay list lvl")),
        (2, Act::Console("scoreboard objectives add x dummy")),
        (2, Act::Console("scoreboard objectives add y dummy")),
        (
            2,
            Act::Console("scoreboard objectives setdisplay sidebar x"),
        ),
        (3, Act::Console("xp add {g1} 3 levels")),
        (
            5,
            Act::Console("scoreboard objectives add played minecraft.custom:minecraft.play_time"),
        ),
        (9, Act::Console("xp add {g0} 2 levels")),
        (10, Act::Console("xp add @a 1 levels")),
        (13, Act::Console("xp add @a 1 levels")),
        (15, Act::Console("scoreboard objectives remove lvl")),
        (17, Act::Console("xp add @a 1 levels")),
    ];
    let functions = "execute as @a run scoreboard players add @s y 1\n\
         execute as @a store result score @s y run data get entity @s foodLevel\n\
         scoreboard players add #t x 1\n\
         scoreboard players add g1p0 x 2\n\
         execute if score #t x matches 8 run scoreboard objectives add fresh level\n\
         execute if score #t x matches 8 run scoreboard objectives setdisplay below_name fresh\n\
         execute if score #t x matches 11 run scoreboard objectives remove fresh\n\
         execute if score #t x matches 11 run scoreboard objectives add fresh level\n";
    with_stack(move || {
        for seed in [31_u64, 32] {
            let functions = Some((3, functions));
            run_script(seed, false, &script, functions, Packets::Ignored);
        }
        script.extend([
            (4, Act::Join("late")),
            (7, Act::Leave(2)),
            (19, Act::Join("later")),
        ]);
        for seed in [31_u64, 32] {
            run_script(seed, false, &script, None, Packets::AnyOrder);
        }
    });
}

/// [`run_script`] 怎么比每刻收到的包。
///
/// How [`run_script`] compares the packets of each tick.
#[derive(Clone, Copy)]
enum Packets {
    InOrder,
    AnyOrder,
    Ignored,
}

/// 多岛（齐步）和一个岛各跑一遍 `script`，逐刻比每组的内容、时钟、计分板和每名玩家收到的字节。
/// `functions` 是第几刻换上哪一份 `#tick` 函数。
///
/// Run `script` with several islands (lockstep) and with one, comparing every group's content,
/// the clocks, the scoreboard and every player's bytes each tick. `functions` is the tick at
/// which a `#tick` function is installed.
fn run_script(
    seed: u64,
    lend_nothing: bool,
    script: &[(u64, Act)],
    functions: Option<(u64, &str)>,
    packets: Packets,
) {
    use super::island_runtime_tests::{
        align, assert_in_place, assert_no_draws, print_control, print_islands, random_states,
    };
    let mut multi = set_up(seed, Harness::new_islands(2, 0));
    let mut control = set_up(
        seed,
        Harness::new_loaded_with_drive(2, crate::island::IslandDrive::Lockstep),
    );
    align(&mut multi, &mut control);
    multi.server.world.islands.lend_nothing = lend_nothing;
    // 对照是精确模式：全局改动当场应用，不看 `BAMBOO_TEST_GLOBAL_PORT`（多岛时主控借玩家
    // 当场执行，本来就不排队）。
    // The control is exact mode: global changes apply at once regardless of
    // `BAMBOO_TEST_GLOBAL_PORT` (multi-island borrowing runs at once anyway).
    control.server.world.master.port_mode = crate::global_port::PortMode::Direct;
    assert_eq!(multi.server.world.islands.len(), multi.centers.len());
    for scene in [&mut multi, &mut control] {
        for group in 0..scene.centers.len() {
            let client = first_of(scene, group);
            make_op(scene, &client);
        }
        // 聊天包带服务端的墙上时钟毫秒，两个世界跑的时刻不同：固定住。
        // Chat carries the server's wall-clock millis; pin it for both worlds.
        for island in scene.server.world.islands.iter_mut() {
            island.region.clock_millis = Some(1_700_000_000_000);
        }
    }
    for tick in 0..30_u64 {
        if let Some((_, source)) = functions.filter(|(at, _)| *at == tick) {
            super::borrow_nobody_tests::load(&mut multi, source);
            super::borrow_nobody_tests::load(&mut control, source);
        }
        for (_, step) in script.iter().filter(|(at, _)| *at == tick) {
            act(&mut multi, step);
            act(&mut control, step);
        }
        let draws = (random_states(&multi), random_states(&control));
        multi.server.tick();
        control.server.tick();
        let what = format!("seed {seed} tick {tick}");
        assert_no_draws(&draws.0, &random_states(&multi), &what);
        assert_no_draws(&draws.1, &random_states(&control), &what);
        assert_in_place(&multi, &what);
        let (groups, clocks) = print_islands(&mut multi);
        let expected = print_control(&mut control);
        for (group, (left, right)) in groups.iter().zip(&expected).enumerate() {
            assert_eq!(left, right, "{what}：第 {group} 组的内容");
        }
        let clock = control.server.world.islands.region.tick.game_time();
        assert_eq!(clocks, std::collections::BTreeSet::from([clock]), "{what}");
        for ((_, mine), (_, theirs)) in multi.clients.iter().zip(&control.clients) {
            let (mut left, mut right) = (mine.take_frames(), theirs.take_frames());
            match packets {
                Packets::InOrder => {}
                Packets::AnyOrder => {
                    for frames in [&mut left, &mut right] {
                        frames.sort_by(|a, b| (a.id, &a.body).cmp(&(b.id, &b.body)));
                    }
                }
                Packets::Ignored => continue,
            }
            assert_eq!(left, right, "{what}：玩家 {:?} 收到的字节", mine.id);
        }
        let board = |scene: &Scene| format!("{:?}", scene.server.global().scoreboard());
        assert_eq!(board(&multi), board(&control), "{what}：计分板");
        multi.server.world.assert_island_invariants();
    }
    assert!(
        multi.server.world.islands.several(),
        "seed {seed}：一直是多个岛"
    );
}

/// 借玩家的入口可以只借某几名玩家所在的岛（[`crate::island::Borrow::PlayersOf`]）：别的岛上的
/// 玩家不动，还回去以后每个人回到自己的岛，七类表一样不少。
///
/// The borrowing entry can borrow only the islands of some players
/// ([`crate::island::Borrow::PlayersOf`]): other islands' players stay put, and
/// after the return everyone is back home with all seven tables.
#[test]
fn borrowing_some_players_leaves_the_other_islands_alone() {
    use crate::island::Borrow;
    with_stack(|| {
        let mut scene = set_up(22, Harness::new_islands(2, 0));
        let (a, b, c) = (
            first_of(&scene, 0),
            first_of(&scene, 1),
            first_of(&scene, 2),
        );
        let (home, there, third) = (
            island_of(&scene, &a),
            island_of(&scene, &b),
            island_of(&scene, &c),
        );
        let islands = &mut scene.server.world.islands;
        let gathered = islands.gather(home, &Borrow::PlayersOf(vec![b.id]));
        let here = &islands.get(home).expect("在表里").region;
        assert!(here.players.contains_key(&b.id), "借来了 b 所在的岛的人");
        assert!(here.player_grid.placed_players().contains(&b.id));
        assert!(!here.players.contains_key(&c.id), "别的岛的人没借");
        assert!(
            islands
                .get(there)
                .expect("在表里")
                .region
                .players
                .is_empty()
        );
        assert!(
            islands
                .get(third)
                .expect("在表里")
                .region
                .players
                .contains_key(&c.id)
        );
        islands.scatter(home, gathered);
        for (client, id) in [(&a, home), (&b, there), (&c, third)] {
            let region = &islands.get(id).expect("在表里").region;
            assert!(region.players.contains_key(&client.id));
            assert!(region.player_grid.placed_players().contains(&client.id));
            assert!(region.links.is_open(client.id));
        }
        scene.server.world.assert_island_invariants();
    });
}

/// 借玩家不搬「区块 → 观察者」索引（`region/island_split.rs` 的 `LentViews`）：借出去期间
/// 原岛留着登记、借入的岛不登记；期间跟踪范围变了的、人没回来的，还的时候两边的索引都要
/// 和玩家的跟踪范围对得上。
///
/// Borrowing leaves the chunk-observer index in place (`LentViews` in
/// `region/island_split.rs`): the home island keeps its entries and the
/// borrowing island adds none; for a view that changed meanwhile, or a player
/// who did not come back, both indexes match the players' views after the return.
#[test]
fn borrowing_players_leaves_the_observer_index_in_place() {
    use crate::island::Borrow;
    with_stack(|| {
        let mut scene = set_up(22, Harness::new_islands(2, 0));
        let (a, b, c) = (
            first_of(&scene, 0),
            first_of(&scene, 1),
            first_of(&scene, 2),
        );
        let (home, there, third) = (
            island_of(&scene, &a),
            island_of(&scene, &b),
            island_of(&scene, &c),
        );
        let islands = &mut scene.server.world.islands;
        let view_of = |islands: &crate::island::Islands, island, player| {
            islands.get(island).expect("在表里").region.players[&player]
                .chunks
                .view()
                .expect("已经有跟踪范围")
        };
        let (view_b, view_c) = (view_of(islands, there, b.id), view_of(islands, third, c.id));
        let lists = |islands: &crate::island::Islands,
                     island,
                     view: crate::chunk_tracking::ChunkView,
                     player| {
            let region = &islands.get(island).expect("在表里").region;
            view.chunks()
                .filter(|&pos| region.chunk_observers.viewers(pos).contains(&player))
                .count()
        };
        let whole = view_b.chunks().count();

        // 原样借、原样还：两边的索引都没动过。
        // Lent and returned unchanged: neither index is touched.
        let gathered = islands.gather(home, &Borrow::All);
        assert_eq!(lists(islands, home, view_b, b.id), 0, "借入的岛不登记");
        assert_eq!(lists(islands, there, view_b, b.id), whole, "原岛留着登记");
        islands.scatter(home, gathered);
        assert_eq!(lists(islands, home, view_b, b.id), 0);
        assert_eq!(lists(islands, there, view_b, b.id), whole);

        // 借出去期间 b 的跟踪范围变了、c 离开了：还回去以后 b 的登记换到新范围，c 的撤掉，
        // 借入的岛上什么都不留。
        // While on loan b's view changes and c leaves: after the return b is
        // listed for the new view, c is gone, and nothing stays on the borrower.
        let gathered = islands.gather(home, &Borrow::All);
        let here = &mut islands.get_mut(home).expect("在表里").region;
        let center = mc_bamboo_core::ChunkPos::new(view_b.center.x + 3, view_b.center.z);
        here.set_player_view_for_test(b.id, center, view_b.view_distance);
        assert!(here.remove_player(c.id).is_some());
        islands.scatter(home, gathered);
        let moved = view_of(islands, there, b.id);
        assert_eq!(moved.center, center);
        assert_eq!(lists(islands, there, moved, b.id), whole);
        assert_eq!(lists(islands, third, view_c, c.id), 0, "没回来的人撤掉登记");
        for island in [home, there, third] {
            let region = &islands.get(island).expect("在表里").region;
            assert_eq!(
                region.chunk_observers.mismatch_with(&region.players),
                None,
                "岛 {island} 的索引和玩家的跟踪范围一致"
            );
        }
    });
}

/// 跑几刻，每刻断言不变量、每名在线玩家恰好在一个岛上。
pub(super) fn run_checked(scene: &mut Scene, ticks: usize, online: &[&Client]) {
    for _ in 0..ticks {
        scene.server.tick();
        let world = &mut scene.server.world;
        world.assert_island_invariants();
        for client in online {
            let holders = world
                .islands
                .iter()
                .filter(|island| island.region.players.contains_key(&client.id))
                .count();
            assert_eq!(holders, 1, "玩家 {:?} 恰好在一个岛上", client.id);
        }
        for (_, client) in &scene.clients {
            for _ in 0..super::tests::frames_with_id(
                &client.take_frames(),
                mc_bamboo_data::packets::play::clientbound::CHUNK_BATCH_FINISHED,
            )
            .len()
            {
                scene.server.acknowledge_batch(client, 64.0);
            }
        }
    }
}

/// 换岛的 `/tp`（计划 4.1「离境和到达」）：传送自己到别的岛的玩家身边、把别人传送到另一组、
/// 把人传送到谁都没加载的远处（分区器新建一个岛）。玩家在原来的岛上等它把视野和配对清
/// 干净（通常就是下一刻），再整个搬到目的地的岛；全程恰好在一个岛上，到了以后收得到那里
/// 的区块、看得见那里的人。比一个岛时晚一刻（计划 4.3），所以不逐字节比。
///
/// Island-changing `/tp` (plan 4.1): to a player on another island, another
/// player into a different group, and someone to a spot nobody has loaded (the
/// partitioner makes a new island). The player waits on the old island until
/// it has cleared their view and pairings (normally the next tick) and then
/// moves whole; they are on exactly one island throughout and afterwards get
/// the chunks and see the players there. It lands a tick later than on one
/// island (plan 4.3), so bytes are not compared.
#[test]
fn teleport_commands_move_players_between_islands() {
    with_stack(|| {
        let mut scene = set_up(23, Harness::new_islands(2, 0));
        let (a, b, c) = (
            first_of(&scene, 0),
            first_of(&scene, 1),
            first_of(&scene, 2),
        );
        make_op(&mut scene, &a);
        let everyone = [&a, &b, &c];
        // a 传送到 b 身边。
        // a goes to b.
        let b_name = name_of(&mut scene, &b);
        scene
            .server
            .request(&a, PlayRequest::unsigned_command(format!("tp {b_name}")));
        run_checked(&mut scene, 3, &everyone);
        assert_eq!(
            island_of(&scene, &a),
            island_of(&scene, &b),
            "a 到了 b 的岛"
        );
        run_checked(&mut scene, 4, &everyone);
        let world = &scene.server.world;
        let region = &world
            .islands
            .get(island_of(&scene, &b))
            .expect("在表里")
            .region;
        assert!(
            region.players[&a.id].sync.seen_by().contains(&b.id),
            "b 看得见 a"
        );
        assert!(
            region.players[&a.id]
                .chunks
                .is_chunk_tracked(scene.centers[1]),
            "a 跟踪着那一组的中心区块"
        );
        // a 把 c 传送到第 0 组（那里现在没人，岛还在：区块还没收回）。
        // a sends c to group 0.
        let c_name = name_of(&mut scene, &c);
        let spot = at(scene.centers[0], 6, Y + 1, 6);
        scene.server.request(
            &a,
            PlayRequest::unsigned_command(format!("tp {c_name} {} {} {}", spot.x, spot.y, spot.z)),
        );
        run_checked(&mut scene, 6, &everyone);
        let home_of_group = scene
            .server
            .world
            .islands
            .island_of_chunk(scene.centers[0])
            .expect("第 0 组还加载着");
        assert_eq!(island_of(&scene, &c), home_of_group, "c 到了第 0 组的岛");
        // a 把 b 传送到谁都没加载的远处：新建一个岛，b 到了那里，区块交付过去。
        // a sends b far away: a new island, b moves there, chunks follow.
        let before: std::collections::BTreeSet<RegionId> =
            scene.server.world.islands.ids().into_iter().collect();
        scene.server.request(
            &a,
            PlayRequest::unsigned_command(format!("tp {b_name} 4000 -59 4000")),
        );
        run_checked(&mut scene, 12, &everyone);
        let far = mc_bamboo_core::ChunkPos::new(4000 >> 4, 4000 >> 4);
        let island = island_of(&scene, &b);
        assert!(!before.contains(&island), "b 在一个新岛上");
        assert_eq!(
            scene.server.world.islands.island_of_chunk(far),
            Some(island),
            "b 脚下的区块交付到了 b 的岛"
        );
    });
}

/// 跨岛传送途中掉线（计划第 6 节第 10 步「跨岛传送途中玩家掉线」）：命令和离开在同一刻、
/// 离开在等原来的岛清理的那一刻、离开在刚搬到新岛的那一刻。三种都不留人、不留票、不留
/// 在途记录，不变量一直成立。
///
/// Disconnecting during a cross-island teleport: in the same tick as the
/// command, while waiting for the old island to clear, and right after the
/// move. None leaves the player, the ticket or the transit record behind.
#[test]
fn leaving_during_a_cross_island_teleport_leaves_nothing_behind() {
    with_stack(|| {
        for wait in [0_usize, 1, 2, 3] {
            let mut scene = set_up(24, Harness::new_islands(2, 0));
            let (a, b) = (first_of(&scene, 0), first_of(&scene, 1));
            make_op(&mut scene, &a);
            let b_name = name_of(&mut scene, &b);
            scene
                .server
                .request(&a, PlayRequest::unsigned_command(format!("tp {b_name}")));
            run_checked(&mut scene, wait, &[&b]);
            scene.server.leave(&a);
            run_checked(&mut scene, 3, &[&b]);
            let world = &mut scene.server.world;
            assert!(
                world.islands.island_of_player(a.id).is_none(),
                "wait {wait}：哪个岛都没有 a"
            );
            assert!(!world.master.transit.contains_key(&a.id), "wait {wait}");
            assert!(
                !world.master.ticket_centers.contains_key(&a.id),
                "wait {wait}：a 的票撤了"
            );
            let region = &world
                .islands
                .get(world.islands.island_of_player(b.id).expect("b 还在"))
                .expect("在表里")
                .region;
            assert!(
                !region.players[&b.id].sync.seen_by().contains(&a.id),
                "wait {wait}：b 不再记着 a"
            );
            world.assert_island_invariants();
        }
    });
}

/// 命令把实体放到别的岛的已加载区块上（`/loot spawn` 到另一组）：执行完马上搬到那个岛，
/// 发起人的岛上不留。那一组唯一的玩家在同一刻、命令之前或之后离开，也一样（那个岛的区块
/// 还没收回，实体跟着区块走）。
///
/// A command puts an entity on another island's loaded chunk (`/loot spawn`
/// into another group): it moves to that island right away, nothing stays on
/// the sender's island. The same holds when that group's only player leaves in
/// the same tick, before or after the command (the chunks are not reclaimed
/// yet and the entity goes with them).
#[test]
fn entities_a_command_puts_on_another_island_move_there() {
    use mc_bamboo_blocks::entity::KindPublic;
    with_stack(|| {
        for leave in [None, Some(true), Some(false)] {
            let mut scene = set_up(25, Harness::new_islands(2, 0));
            let (a, c) = (first_of(&scene, 0), first_of(&scene, 2));
            make_op(&mut scene, &a);
            let spot = at(scene.centers[2], 3, Y + 1, 9);
            let target = island_of(&scene, &c);
            let sender = island_of(&scene, &a);
            let alone = scene
                .clients
                .iter()
                .filter(|(group, _)| *group == 2)
                .count()
                == 1;
            let command = PlayRequest::unsigned_command(format!(
                "loot spawn {} {} {} loot minecraft:blocks/diamond_ore",
                spot.x, spot.y, spot.z
            ));
            let items = |scene: &Scene, id: RegionId| {
                scene.server.world.islands.get(id).map_or(0, |island| {
                    island
                        .region
                        .entities
                        .iter_public()
                        .filter(|public| matches!(public.kind, KindPublic::Item { .. }))
                        .count()
                })
            };
            let before = items(&scene, target);
            if leave == Some(true) {
                scene.server.leave(&c);
            }
            scene.server.request(&a, command);
            if leave == Some(false) {
                scene.server.leave(&c);
            }
            scene.server.tick();
            let world = &mut scene.server.world;
            world.assert_island_invariants();
            assert_eq!(items(&scene, sender), 0, "{leave:?}：发起人的岛上没有留下");
            assert_eq!(
                items(&scene, target),
                before + 1,
                "{leave:?}：物品到了第 2 组的岛（独自一人：{alone}）"
            );
        }
    });
}

/// 多岛时天气用主控自己的随机源（计划 3.3「岛的随机源」第 4 条）：不带时长的 `/weather`
/// 从它取时长，不碰发令人所在的岛（也不碰别的岛）的随机源。
///
/// With several islands the weather uses the master's own random source
/// (plan 3.3 item 4): `/weather` without a duration draws from it and leaves
/// every island's sources, the sender's included, untouched.
#[test]
fn weather_commands_draw_from_the_masters_source_with_several_islands() {
    use super::island_runtime_tests::{assert_no_draws, random_states};
    with_stack(|| {
        let mut scene = set_up(26, Harness::new_islands(2, 0));
        let a = first_of(&scene, 1);
        make_op(&mut scene, &a);
        let before = random_states(&scene);
        let master = format!("{:?}", scene.server.world.master.global.weather_random);
        scene
            .server
            .request(&a, PlayRequest::unsigned_command("weather rain"));
        scene.server.tick();
        assert_no_draws(&before, &random_states(&scene), "/weather rain");
        assert_ne!(
            master,
            format!("{:?}", scene.server.world.master.global.weather_random),
            "时长从主控的天气随机源取"
        );
        assert!(scene.server.world.master.global.state().weather.raining);
    });
}

/// `/xp add @a` 的目标跨两个岛：多岛借玩家执行时，每一名玩家的反馈字节、
/// `set_experience` 包和经验三字段都要和「整个世界一个岛」逐位相同。
///
/// `/xp add @a` targets players on two islands: while the master borrows
/// them, every player's feedback bytes, `set_experience` packet and the three
/// experience fields must match the single-island world bit for bit.
#[test]
fn an_experience_command_across_islands_matches_one_island() {
    use super::island_runtime_tests::align;
    use crate::island::IslandDrive;

    with_stack(|| {
        let seed = 73;
        let mut multi = set_up(seed, Harness::new_islands(2, 0));
        let mut control = set_up(
            seed,
            Harness::new_loaded_with_drive(2, IslandDrive::Lockstep),
        );
        align(&mut multi, &mut control);
        // 命令反馈带服务端的墙上时钟毫秒；两边固定成同一个值。
        // Command feedback carries the server's wall-clock millis; pin it.
        for scene in [&mut multi, &mut control] {
            for island in scene.server.world.islands.iter_mut() {
                island.region.clock_millis = Some(1_700_000_000_000);
            }
        }
        let sender = first_of(&multi, 0);
        let target = first_of(&multi, 1);
        let control_sender = first_of(&control, 0);
        make_op(&mut multi, &sender);
        make_op(&mut control, &control_sender);
        assert_ne!(
            island_of(&multi, &sender),
            island_of(&multi, &target),
            "发起人和目标在不同的岛上"
        );
        assert!(multi.server.world.islands.several(), "多岛世界有多个岛");

        multi
            .server
            .request(&sender, PlayRequest::unsigned_command("xp add @a 7 levels"));
        control.server.request(
            &control_sender,
            PlayRequest::unsigned_command("xp add @a 7 levels"),
        );
        multi.server.tick();
        control.server.tick();

        let experience = |scene: &Scene| -> Vec<(i32, i32, u32, i32)> {
            let mut out: Vec<_> = scene
                .server
                .world
                .islands
                .iter()
                .flat_map(|island| {
                    island.region.players.values().map(|player| {
                        (
                            player.id.0,
                            player.experience.level,
                            player.experience.progress.to_bits(),
                            player.experience.total,
                        )
                    })
                })
                .collect();
            out.sort_unstable();
            out
        };
        assert_eq!(
            experience(&multi),
            experience(&control),
            "每个玩家的经验等级、进度和总经验"
        );
        assert!(
            experience(&multi)
                .iter()
                .all(|(_, level, _, _)| *level == 7),
            "所有目标都加了 7 级"
        );
        for ((_, mine), (_, theirs)) in multi.clients.iter().zip(&control.clients) {
            assert_eq!(
                mine.take_frames(),
                theirs.take_frames(),
                "玩家 {:?} 收到的字节",
                mine.id
            );
        }
        multi.server.world.assert_island_invariants();
    });
}

/// 有人骑着的载具被 `/tp` 送到别的岛（官方 `Entity.teleport → teleportSameDimension`：乘客按
/// `calculatePassengerTransition` 跟着走，`asPassenger` 不下车）。主控借岛执行完以后按岛拆回去，
/// 载具已经在目的地的区块上、骑手还记在原来的岛上，拆的时候不能把两者拆到两个岛（以前在
/// `split_off_island_parts` 的骑乘断言上 panic，世界线程崩）。到了以后骑手还骑着、站在
/// 目的地旁边，载具和骑手在同一个岛上。
///
/// A ridden vehicle sent to another island by `/tp` (vanilla `Entity.teleport
/// → teleportSameDimension`: passengers follow through
/// `calculatePassengerTransition` and stay mounted as passengers). When the
/// master splits the borrowed islands back, the vehicle already sits on the
/// destination's chunk while the rider is recorded on the old island; the
/// split must not cut them apart (it used to panic on the riding assertion of
/// `split_off_island_parts`, killing the world thread). Afterwards the rider
/// still rides, stands at the destination, and shares an island with the
/// vehicle.
#[test]
fn teleporting_a_ridden_vehicle_to_another_island_keeps_the_rider_on_it() {
    fn check(threads: usize) {
        let mut scene = set_up(31, Harness::new_islands(2, threads));
        let (a, b) = (first_of(&scene, 0), first_of(&scene, 1));
        make_op(&mut scene, &a);
        assert_ne!(
            island_of(&scene, &a),
            island_of(&scene, &b),
            "两人在不同的岛上"
        );
        let everyone = [&a, &b];
        // `/summon` 还不认船：直接在 a 脚下放一条，再让 a 右键上船（`AbstractBoat.interact`）。
        // `/summon` has no boats yet: put one at a's feet and let a board it by
        // right-clicking (`AbstractBoat.interact`).
        let region = region_of_player(&mut scene.server.world, a.id);
        let feet = region.players[&a.id].position();
        let boat = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::boat(
                mc_bamboo_data::registries::entity_type::OAK_BOAT,
                feet,
            ));
        let values = vec![("example:vessel".into(), mc_bamboo_nbt::Tag::Int(3))];
        region
            .entities
            .persistent_data_mut()
            .insert(boat, values.clone());
        crate::riding::mount(region, a.id, boat);
        run_checked(&mut scene, 2, &everyone);
        assert_eq!(
            region_of_player(&mut scene.server.world, a.id).players[&a.id]
                .riding
                .vehicle,
            Some(boat),
            "a 坐上了船"
        );
        // b 的岛上也有一只非玩家实体：`/tp` 带实体目标时规划器借进所有有实体的岛，
        // 命令在拼起来的岛上执行，做完按岛拆回去（`Islands::divide`）。
        // A non-player entity on b's island too: with entity targets the
        // planner borrows every island holding entities, so the command runs on
        // the joined islands and they are split back (`Islands::divide`).
        let region = region_of_player(&mut scene.server.world, b.id);
        let near_b = region.players[&b.id]
            .position()
            .add(mc_bamboo_core::Vec3::new(3.0, 0.0, 3.0));
        region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::by_mob_type(
                mc_bamboo_blocks::entity::mob::MobType::Cow,
                near_b,
            ));
        run_checked(&mut scene, 1, &everyone);
        let b_name = name_of(&mut scene, &b);
        scene.server.request(
            &a,
            PlayRequest::unsigned_command(format!(
                "tp @e[type=minecraft:oak_boat,limit=1] {b_name}"
            )),
        );
        run_checked(&mut scene, 8, &everyone);
        assert_eq!(
            island_of(&scene, &a),
            island_of(&scene, &b),
            "a 跟着船到了 b 的岛"
        );
        let world = &mut scene.server.world;
        let destination = region_of_player(world, b.id).players[&b.id].position();
        let region = region_of_player(world, a.id);
        assert_eq!(
            region.players[&a.id].riding.vehicle,
            Some(boat),
            "a 还骑着船"
        );
        assert_eq!(region.entities.persistent_data().get(&boat), Some(&values));
        let boat_at = region
            .entities
            .public_at(boat)
            .expect("船和骑手在同一个岛上")
            .position;
        let rider_at = region.players[&a.id].position();
        for (what, position) in [("船", boat_at), ("a", rider_at)] {
            let gap = (position.x - destination.x).hypot(position.z - destination.z);
            assert!(gap < 2.0, "{what} 到了 b 身边：差 {gap}");
        }
    }
    for threads in [0, 2] {
        with_stack(move || check(threads));
    }
}

/// 同上，看的是客户端：留在原岛的玩家收一次移除，目的地的玩家收一次生成；骑手和官方一样，新地方
/// 的区块发到之前先收移除，发到以后再收一次生成。
///
/// The same seen by the clients: a player staying behind gets one removal and one at the
/// destination one spawn; the rider, as in vanilla, gets a removal until the chunks of the new
/// place arrive and one spawn afterwards.
#[test]
fn a_ridden_vehicle_sent_to_another_island_changes_viewers_once() {
    with_stack(|| {
        for threads in [0, 2] {
            let (mut h, old, new) = tracking_islands(threads);
            let rider = h.join_and_settle("Rider");
            let at = h.player(&rider).position();
            let region = h.player_region(&rider);
            let boat = region.entities.spawn(Entity::boat(
                mc_bamboo_data::registries::entity_type::OAK_BOAT,
                at,
            ));
            crate::riding::mount(region, rider.id, boat);
            for _ in 0..4 {
                h.tick();
            }
            assert_eq!(
                entity_packets(&old, boat).first(),
                Some(&clientbound::ADD_ENTITY)
            );
            assert_eq!(
                entity_packets(&rider, boat).first(),
                Some(&clientbound::ADD_ENTITY)
            );
            assert!(entity_packets(&new, boat).is_empty());
            h.request(
                &old,
                PlayRequest::unsigned_command(
                    "tp @e[type=minecraft:oak_boat,limit=1] AwayKeeper".to_owned(),
                ),
            );
            for _ in 0..12 {
                h.tick();
            }
            assert_eq!(entity_packets(&old, boat), [clientbound::REMOVE_ENTITIES]);
            let shown = entity_packets(&new, boat);
            assert_eq!(shown.first(), Some(&clientbound::ADD_ENTITY), "{shown:?}");
            assert!(
                shown[1..].iter().copied().all(is_position_sync),
                "{shown:?}"
            );
            let own = entity_packets(&rider, boat);
            assert_eq!(
                own[..2],
                [clientbound::REMOVE_ENTITIES, clientbound::ADD_ENTITY],
                "骑手：{own:?}"
            );
            assert!(own[2..].iter().copied().all(is_position_sync), "{own:?}");
            let region = h.player_region(&new);
            assert_eq!(region.players[&rider.id].riding.vehicle, Some(boat));
            h.shut_down();
        }
    });
}

/// 从别的岛上杀掉玩家骑着的船：命令做完拆岛时船已经离表，「谁被甩下来」的记录跟着玩家回到他
/// 自己的岛，落点和在自己岛上杀的一样。
///
/// Killing a ridden boat from another island: the boat has left the table by the time the islands
/// split again, and the record of who was thrown off goes home with the player, who lands where
/// they would had it been killed from their own island.
#[test]
fn killing_a_ridden_boat_from_another_island_lands_its_rider_in_the_same_place() {
    with_stack(|| {
        for threads in [0, 2] {
            let land = |from_afar: bool| {
                let (mut h, old, new) = tracking_islands(threads);
                h.player_region(&new)
                    .players
                    .get_mut(&new.id)
                    .unwrap()
                    .permission_level = 4;
                let rider = h.join_and_settle("Rider");
                let at = h.player(&rider).position();
                let region = h.player_region(&rider);
                let boat = region.entities.spawn(Entity::boat(
                    mc_bamboo_data::registries::entity_type::OAK_BOAT,
                    at.add(Vec3::new(3.0, 0.0, 2.0)),
                ));
                crate::riding::mount(region, rider.id, boat);
                for _ in 0..4 {
                    h.tick();
                }
                let sender = if from_afar { &new } else { &old };
                h.request(
                    sender,
                    PlayRequest::unsigned_command(
                        "kill @e[type=minecraft:oak_boat,limit=1]".to_owned(),
                    ),
                );
                for _ in 0..4 {
                    h.tick();
                }
                let player = h.player(&rider);
                assert_eq!(player.riding.vehicle, None);
                let landed = player.position();
                assert_ne!(landed, at, "落在船那里");
                h.shut_down();
                landed
            };
            assert_eq!(land(true), land(false), "{threads} 条线程");
        }
    });
}

/// `/ride` 骑上别的岛上的坐骑：主控借岛执行完拆回去时，坐骑在别的岛的区块上、骑手记在
/// 自己的岛上，骑乘树跟着骑手走，之后连人带坐骑搬到坐骑脚下的岛（以前同样撞上拆岛的
/// 骑乘断言）。
///
/// `/ride` onto a mount standing on another island: when the borrowed
/// islands are split back, the mount sits on the other island's chunk while
/// the rider is recorded on their own island; the riding tree follows the
/// rider and both later move to the island under the mount (this used to
/// hit the same riding assertion of the split).
#[test]
fn riding_a_mount_on_another_island_moves_the_rider_there() {
    with_stack(|| {
        let mut scene = set_up(32, Harness::new_islands(2, 0));
        let (a, b) = (first_of(&scene, 0), first_of(&scene, 1));
        make_op(&mut scene, &a);
        assert_ne!(island_of(&scene, &a), island_of(&scene, &b));
        let everyone = [&a, &b];
        let region = region_of_player(&mut scene.server.world, b.id);
        let near_b = region.players[&b.id]
            .position()
            .add(mc_bamboo_core::Vec3::new(2.0, 0.0, 2.0));
        let horse = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::by_mob_type(
                mc_bamboo_blocks::entity::mob::MobType::Horse,
                near_b,
            ));
        run_checked(&mut scene, 1, &everyone);
        scene.server.request(
            &a,
            PlayRequest::unsigned_command(
                "ride @s mount @e[type=minecraft:horse,limit=1]".to_owned(),
            ),
        );
        run_checked(&mut scene, 8, &everyone);
        assert_eq!(
            island_of(&scene, &a),
            island_of(&scene, &b),
            "a 到了马所在的岛"
        );
        let region = region_of_player(&mut scene.server.world, a.id);
        assert_eq!(
            region.players[&a.id].riding.vehicle,
            Some(horse),
            "a 骑着马"
        );
        assert!(
            region.entities.public_at(horse).is_some(),
            "马和骑手在同一个岛上"
        );
    });
}

/// 牛跨岛和同岛的往返都按落点移除、添加和同步。
///
/// Cross-island and same-island trips both pair and sync the cow at its destination.
#[test]
fn cross_island_teleport_replaces_a_cows_viewers() {
    with_stack(|| {
        for threads in [0, 2] {
            let (mut h, old, new) = tracking_islands(threads);
            let far = h.join_and_settle("FarKeeper");
            h.move_to(&far, 452.5, 8.5);
            h.receive_all_chunks(&far);
            assert_eq!(
                h.world.islands.island_of_player(new.id),
                h.world.islands.island_of_player(far.id)
            );
            let (uid, uuid) = spawn_tracked_cow(&mut h, &old);
            assert!(entity_packets(&new, uid).is_empty());
            assert!(entity_packets(&far, uid).is_empty());

            for (previous, next, command) in [
                (&old, &new, format!("tp {uuid} AwayKeeper")),
                (&new, &far, format!("tp {uuid} FarKeeper")),
                (&far, &new, format!("tp {uuid} AwayKeeper")),
                (
                    &new,
                    &old,
                    "execute as @e[type=minecraft:cow] run tp Keeper".to_owned(),
                ),
            ] {
                h.request(&old, PlayRequest::unsigned_command(command.clone()));
                assert_viewer_transfer(&mut h, uid, previous, next, &command);
                for client in [&old, &new, &far] {
                    if client.id != previous.id && client.id != next.id {
                        assert!(entity_packets(client, uid).is_empty(), "{command}");
                    }
                }
            }
            h.shut_down();
        }
    });
}

/// `spreadplayers` 和重读实体的 `Pos` 也能把观察者留在切口另一边。
///
/// Both `spreadplayers` and reloading an entity's `Pos` can leave viewers across the cut.
#[test]
fn spread_and_data_commands_reassign_entity_viewers() {
    with_stack(|| {
        for threads in [0, 2] {
            let (mut h, old, new) = tracking_islands(threads);
            let (uid, uuid) = spawn_tracked_cow(&mut h, &old);

            let spread = format!("spreadplayers 408.5 8.5 0 1 false {uuid}");
            h.request(&old, PlayRequest::unsigned_command(spread.clone()));
            assert_viewer_transfer(&mut h, uid, &old, &new, &spread);

            let position = h.player(&old).position();
            let data = format!(
                "data merge entity {uuid} {{Pos:[{}d,{}d,{}d]}}",
                position.x, position.y, position.z,
            );
            h.request(&old, PlayRequest::unsigned_command(data.clone()));
            assert_viewer_transfer(&mut h, uid, &new, &old, &data);
            h.shut_down();
        }
    });
}

fn check_data_position_command(
    threads: usize,
    borrowed: usize,
    command: impl FnOnce(uuid::Uuid) -> String,
) {
    let (mut h, old, new) = tracking_islands(threads);
    let (uid, uuid) = spawn_tracked_cow(&mut h, &old);
    let command = command(uuid);
    h.request(&old, PlayRequest::unsigned_command(command.clone()));
    assert_viewer_transfer(&mut h, uid, &old, &new, &command);
    assert_eq!(h.world.islands.last_borrowed, borrowed, "{command}");
    assert!(!h.world.islands.last_fallback, "{command}");
    h.shut_down();
}

#[test]
fn data_position_merge_reassigns_entity_viewers() {
    with_stack(|| {
        for threads in [0, 2] {
            check_data_position_command(threads, 2, |uuid| {
                format!("data merge entity {uuid} {{Pos:[408.5d,-60d,8.5d]}}")
            });
        }
    });
}

#[test]
fn data_position_modify_value_reassigns_entity_viewers() {
    with_stack(|| {
        for threads in [0, 2] {
            check_data_position_command(threads, 2, |uuid| {
                format!(r#"data modify entity {uuid} "Pos"[-3] set value 408.5d"#)
            });
        }
    });
}

#[test]
fn data_position_modify_from_entity_reassigns_entity_viewers() {
    with_stack(|| {
        for threads in [0, 2] {
            check_data_position_command(threads, 2, |uuid| {
                format!("data modify entity {uuid} Pos set from entity AwayKeeper Pos")
            });
        }
    });
}

#[test]
fn data_position_remove_reassigns_entity_viewers() {
    with_stack(|| {
        for threads in [0, 2] {
            let (mut h, new, old) = tracking_islands(threads);
            h.player_region(&old)
                .players
                .get_mut(&old.id)
                .unwrap()
                .permission_level = 4;
            let (uid, uuid) = spawn_tracked_cow(&mut h, &old);
            let command = format!("data remove entity {uuid} Pos");
            h.request(&old, PlayRequest::unsigned_command(command.clone()));
            assert_viewer_transfer(&mut h, uid, &old, &new, &command);
            assert_eq!(h.world.islands.last_borrowed, 2);
            assert!(!h.world.islands.last_fallback);
            h.shut_down();
        }
    });
}

#[test]
fn data_position_execute_store_reassigns_entity_viewers() {
    with_stack(|| {
        for threads in [0, 2] {
            check_data_position_command(threads, 2, |uuid| {
                format!(
                    "execute store result entity {uuid} Pos[0] double 408.5 run \
                     data get entity {uuid} NoAI"
                )
            });
        }
    });
}

#[test]
fn data_position_ordinary_commands_keep_borrowing_only_the_source_island() {
    with_stack(|| {
        for threads in [0, 2] {
            let (mut h, old, new) = tracking_islands(threads);
            let (uid, uuid) = spawn_tracked_cow(&mut h, &old);
            let position = h
                .player_region(&old)
                .entities
                .public_at(uid)
                .unwrap()
                .position;
            for command in [
                format!("data get entity {uuid} Pos"),
                format!("data merge entity {uuid} {{Silent:1b}}"),
            ] {
                h.request(&old, PlayRequest::unsigned_command(command.clone()));
                h.tick();
                assert_eq!(h.world.islands.last_borrowed, 1, "{command}");
                assert!(!h.world.islands.last_fallback, "{command}");
                assert!(
                    h.player_region(&old).entity_data_moves.is_empty(),
                    "{command}"
                );
                assert_eq!(
                    h.player_region(&old)
                        .entities
                        .public_at(uid)
                        .unwrap()
                        .position,
                    position,
                    "{command}"
                );
                assert!(entity_packets(&new, uid).is_empty(), "{command}");
            }
            h.shut_down();
        }
    });
}

#[test]
fn data_position_scheduled_function_reassigns_entity_viewers() {
    with_stack(|| {
        for threads in [0, 2] {
            let (mut h, old, new) = tracking_islands(threads);
            let (uid, uuid) = spawn_tracked_cow(&mut h, &old);
            let body = format!("data merge entity {uuid} {{Pos:[408.5d,-60d,8.5d]}}");
            let packs = &mut h.world.master.global.packs;
            packs.data = std::sync::Arc::new(crate::datapack::DataGeneration {
                id: packs.data.id + 1,
                functions: crate::datapack::library::FunctionLibrary::from_sources(
                    &[("test:move_cow", &body)],
                    &[],
                ),
                ..Default::default()
            });
            packs.post_reload = false;
            h.request(
                &old,
                PlayRequest::unsigned_command("schedule function test:move_cow 2t".to_owned()),
            );
            assert_viewer_transfer(&mut h, uid, &old, &new, &body);
            h.shut_down();
        }
    });
}

#[test]
fn data_position_command_block_reassigns_entity_viewers() {
    with_stack(|| {
        for threads in [0, 2] {
            let (mut h, old, new) = tracking_islands(threads);
            let (uid, uuid) = spawn_tracked_cow(&mut h, &old);
            let pos = BlockPos::containing(h.player(&old).position()).east();
            h.request(
                &old,
                PlayRequest::unsigned_command("gamemode creative".to_owned()),
            );
            h.request(
                &old,
                PlayRequest::unsigned_command(format!(
                    "setblock {} {} {} command_block",
                    pos.x, pos.y, pos.z
                )),
            );
            h.tick();
            let command = format!("data merge entity {uuid} {{Pos:[408.5d,-60d,8.5d]}}");
            h.request(
                &old,
                PlayRequest::SetCommandBlock {
                    pos,
                    command: command.clone(),
                    mode: mc_bamboo_protocol::packet::play::CommandBlockMode::Redstone,
                    track_output: true,
                    conditional: false,
                    automatic: true,
                },
            );
            assert_viewer_transfer(&mut h, uid, &old, &new, &command);
            h.shut_down();
        }
    });
}

#[test]
fn data_position_in_an_unloaded_chunk_is_hidden_until_the_chunk_loads() {
    check_unloaded_landing(|uuid| {
        format!("data merge entity {uuid} {{Pos:[808.5d,-60d,8.5d],Motion:[0.125d,0d,0d]}}")
    });
}

/// `/tp` 到哪个岛都没加载的地方：实体留在那里不动，区块在哪个岛上加载，就归哪个岛、那里的
/// 玩家就看得见。
///
/// `/tp` to where no island is loaded: the entity stays there untouched, and whichever island
/// loads the chunk gets it, with its players seeing it.
#[test]
fn an_entity_teleported_into_an_unloaded_chunk_is_handed_over_once_it_loads() {
    check_unloaded_landing(|uuid| format!("tp {uuid} 808.5 -60 8.5"));
    check_unloaded_landing(|uuid| {
        format!("execute as {uuid} positioned 808.5 -60 8.5 run tp ~ ~ ~")
    });
}

fn check_unloaded_landing(command: fn(uuid::Uuid) -> String) {
    with_stack(move || {
        for threads in [0, 2] {
            let (mut h, old, new) = tracking_islands(threads);
            let (uid, uuid) = spawn_tracked_cow(&mut h, &old);
            let position = Vec3::new(808.5, -60.0, 8.5);
            let chunk = BlockPos::containing(position).chunk();
            assert_eq!(h.world.islands.island_of_chunk(chunk), None);
            h.request(&old, PlayRequest::unsigned_command(command(uuid)));
            for _ in 0..8 {
                h.tick();
            }
            assert_eq!(h.world.islands.island_of_chunk(chunk), None);
            assert_eq!(h.world.master.host.island_of(chunk), None);
            assert_eq!(entity_packets(&old, uid), [clientbound::REMOVE_ENTITIES]);
            assert!(entity_packets(&new, uid).is_empty());
            assert_eq!(
                h.player_region(&old)
                    .entities
                    .public_at(uid)
                    .unwrap()
                    .position,
                position,
                "unloaded entities do not tick"
            );

            h.move_to(&new, position.x, position.z);
            let mut added = 0;
            for _ in 0..32 {
                h.tick();
                let frames = new.take_frames();
                if frames
                    .iter()
                    .any(|frame| frame.id == clientbound::CHUNK_BATCH_FINISHED)
                {
                    h.acknowledge_batch(&new, 64.0);
                }
                added += entity_packet_ids(frames, uid)
                    .into_iter()
                    .filter(|id| *id == clientbound::ADD_ENTITY)
                    .count();
            }
            assert_eq!(added, 1);
            assert_eq!(h.player_region(&new).entity_tracking.seen_by(uid), [new.id]);
            assert!(entity_packets(&old, uid).is_empty());
            h.shut_down();
        }
    });
}

/// 命令从乘客岛发出。首次定位之前原区块从未入表提升到只入表、未进模拟距离。
/// Issue the command on the passenger island. Promote the old chunk to listed
/// outside simulation range before the first positioning.
#[test]
fn riding_mob_crosses_after_the_source_chunk_enters_the_tick_list() {
    with_stack(|| {
        for threads in [0, 2] {
            let (mut h, old, new) = tracking_islands(threads);
            let destination = h.world.islands.island_of_player(new.id).unwrap();
            h.world.islands.get_mut(destination).unwrap().entity_threads = threads;
            let (cow, uuid) = spawn_tracked_cow(&mut h, &old);
            let origin = h
                .player_region(&old)
                .entities
                .public_at(cow)
                .unwrap()
                .chunk_position();
            let mut horse = Entity::by_mob_type(MobType::Horse, h.player(&new).position());
            horse.with_mob(|_, mob| {
                mob.no_ai = true;
                mob.no_gravity = true;
            });
            let region = h.player_region(&new);
            let horse = region.entities.spawn(horse);
            let mount = uuid::Uuid::from_bytes(region.entities.public_at(horse).unwrap().uuid);
            let change = |loading| mc_bamboo_world::ticket::LevelChange {
                pos: origin,
                loading: (0, loading),
                simulation: (0, 33),
            };
            h.player_region(&old)
                .tick_levels
                .level_changed(&[change(33)]);
            h.request(
                &old,
                PlayRequest::unsigned_command(format!("ride {uuid} mount {mount}")),
            );
            for _ in 0..4 {
                h.tick();
            }
            let region = h.player_region(&new);
            let rider = region.entities.public_at(cow).unwrap();
            assert_eq!(rider.vehicle, Some(horse));
            assert_eq!(rider.chunk_position(), origin);
            assert!(!region.tick_levels.entity_listed(origin));
            h.player_region(&old)
                .tick_levels
                .level_changed(&[change(31)]);
            for _ in 0..4 {
                h.tick();
            }
            let region = h.player_region(&new);
            let rider = region.entities.public_at(cow).unwrap();
            assert_eq!(rider.vehicle, Some(horse));
            assert_eq!(
                rider.chunk_position(),
                region.entities.public_at(horse).unwrap().chunk_position()
            );
            assert!(region.tick_levels.rider_origins.is_empty());
            assert!(!region.tick_levels.has_entity_ticking_status(origin));
            assert!(!region.tick_levels.chunk_ticks_entities(origin));
            h.shut_down();
        }
    });
}

/// 骑上别的岛的马时，生物和载具到载具的岛；传送乘客时按原版先下马。
///
/// A mob mounting across islands goes with its mount; teleporting the passenger dismounts it.
#[test]
fn riding_mob_crosses_islands_and_dismounts_on_teleport() {
    with_stack(|| {
        for threads in [0, 2] {
            let (mut h, old, new) = tracking_islands(threads);
            h.player_region(&new)
                .players
                .get_mut(&new.id)
                .unwrap()
                .permission_level = 4;
            let mut horse = Entity::by_mob_type(MobType::Horse, h.player(&new).position());
            horse.with_mob(|_, mob| {
                mob.no_ai = true;
                mob.no_gravity = true;
            });
            let horse = h.player_region(&new).entities.spawn(horse);
            let (cow, uuid) = spawn_tracked_cow(&mut h, &old);
            assert_eq!(
                entity_packets(&new, horse).first(),
                Some(&clientbound::ADD_ENTITY)
            );
            assert!(entity_packets(&old, horse).is_empty());

            h.request(
                &new,
                PlayRequest::unsigned_command(format!(
                    "ride {uuid} mount @e[type=minecraft:horse,limit=1]"
                )),
            );
            for _ in 0..8 {
                h.tick();
            }
            assert_eq!(entity_packets(&old, cow), [clientbound::REMOVE_ENTITIES]);
            assert_eq!(
                entity_packets(&new, cow).first(),
                Some(&clientbound::ADD_ENTITY)
            );
            assert!(
                entity_packets(&new, horse)
                    .into_iter()
                    .all(is_position_sync)
            );
            let region = h.player_region(&new);
            assert_eq!(region.entities.public_at(cow).unwrap().vehicle, Some(horse));
            assert_eq!(
                region.entities.public_at(horse).unwrap().passengers[..],
                [cow]
            );

            let command = format!("tp {uuid} Keeper");
            h.request(&new, PlayRequest::unsigned_command(command.clone()));
            assert_viewer_transfer(&mut h, cow, &new, &old, &command);
            assert_eq!(
                h.player_region(&old)
                    .entities
                    .public_at(cow)
                    .unwrap()
                    .vehicle,
                None
            );
            assert!(
                h.player_region(&new)
                    .entities
                    .public_at(horse)
                    .unwrap()
                    .passengers
                    .is_empty()
            );
            h.shut_down();
        }
    });
}

/// 换维度时在离境侧移除，目的维度在到达后配对。
///
/// A dimension change removes on departure and pairs again in the destination dimension.
#[test]
fn cross_dimension_teleport_replaces_a_cows_viewers() {
    with_stack(|| {
        for threads in [0, 2] {
            let (mut h, old, new) = tracking_islands(threads);
            h.request(
                &old,
                PlayRequest::unsigned_command(
                    "execute in minecraft:the_nether run tp AwayKeeper 24.5 100 8.5".to_owned(),
                ),
            );
            for _ in 0..32 {
                h.tick();
                let player = h.player(&new);
                if player.dim == DimId::Nether {
                    let position = player.position();
                    h.request(
                        &new,
                        PlayRequest::AcceptTeleportation {
                            id: player.teleport.latest_id,
                            x: position.x,
                            y: position.y,
                            z: position.z,
                            yaw: player.yaw,
                            pitch: player.pitch,
                        },
                    );
                    break;
                }
            }
            h.load_player(&new);
            h.receive_all_chunks(&new);
            assert_eq!(h.player(&new).dim, DimId::Nether);
            let (uid, uuid) = spawn_tracked_cow(&mut h, &old);
            assert!(entity_packets(&new, uid).is_empty());

            let command = format!("tp {uuid} AwayKeeper");
            h.request(&old, PlayRequest::unsigned_command(command.clone()));
            assert_viewer_transfer(&mut h, uid, &old, &new, &command);
            assert!(h.player_region(&old).entities.public_at(uid).is_none());
            h.shut_down();
        }
    });
}

fn tracking_islands(threads: usize) -> (Harness, Client, Client) {
    let mut h = Harness::new_islands(2, threads);
    assert_eq!(h.world.hybrid(), threads != 0);
    let old = h.join_and_settle("Keeper");
    let new = h.join_and_settle("AwayKeeper");
    h.move_to(&new, 408.5, 8.5);
    h.receive_all_chunks(&new);
    assert_ne!(
        h.world.islands.island_of_player(old.id),
        h.world.islands.island_of_player(new.id)
    );
    h.player_region(&old)
        .players
        .get_mut(&old.id)
        .unwrap()
        .permission_level = 4;
    (h, old, new)
}

fn spawn_tracked_cow(h: &mut Harness, viewer: &Client) -> (i32, uuid::Uuid) {
    let from = h.player(viewer).position();
    let mut cow = Entity::cow(from);
    cow.with_mob(|_, mob| {
        mob.no_ai = true;
        mob.no_gravity = true;
    });
    let uid = h.player_region(viewer).entities.spawn(cow);
    let uuid = uuid::Uuid::from_bytes(
        h.player_region(viewer)
            .entities
            .public_at(uid)
            .unwrap()
            .uuid,
    );
    for _ in 0..4 {
        h.tick();
    }
    let packets = entity_packets(viewer, uid);
    assert_eq!(packets.first(), Some(&clientbound::ADD_ENTITY));
    assert_eq!(
        h.player_region(viewer).entity_tracking.seen_by(uid),
        [viewer.id]
    );
    (uid, uuid)
}

fn assert_viewer_transfer(
    h: &mut Harness,
    uid: i32,
    previous: &Client,
    next: &Client,
    command: &str,
) {
    for _ in 0..8 {
        h.tick();
    }
    let previous_packets = entity_packets(previous, uid);
    let next_packets = entity_packets(next, uid);
    assert_eq!(
        previous_packets,
        [clientbound::REMOVE_ENTITIES],
        "{command}, destination packets: {next_packets:?}"
    );
    assert_eq!(
        next_packets.first(),
        Some(&clientbound::ADD_ENTITY),
        "{command}"
    );
    assert!(
        next_packets[1..].iter().copied().all(is_position_sync),
        "{command}"
    );
    for _ in 0..3 {
        let region = h.player_region(next);
        assert_eq!(region.entity_tracking.seen_by(uid), [next.id], "{command}");
        region
            .entities
            .with_mut(uid, |entity| entity.position.x += 0.5)
            .expect("实体在目的地岛上");
        for _ in 0..4 {
            h.tick();
        }
        assert!(entity_packets(previous, uid).is_empty(), "{command}");
        let packets = entity_packets(next, uid);
        assert!(
            !packets.is_empty() && packets.into_iter().all(is_position_sync),
            "{command}"
        );
    }
}

fn is_position_sync(id: i32) -> bool {
    matches!(
        id,
        clientbound::MOVE_ENTITY_POS
            | clientbound::MOVE_ENTITY_POS_ROT
            | clientbound::ENTITY_POSITION_SYNC
    )
}

fn entity_packets(client: &Client, uid: i32) -> Vec<i32> {
    entity_packet_ids(client.take_frames(), uid)
}

fn entity_packet_ids(frames: Vec<Frame>, uid: i32) -> Vec<i32> {
    frames
        .into_iter()
        .filter_map(|frame| {
            let mut body = Reader::new(&frame.body);
            match frame.id {
                clientbound::REMOVE_ENTITIES => {
                    let count = body.varint().unwrap();
                    (0..count)
                        .any(|_| body.varint().unwrap() == uid)
                        .then_some(frame.id)
                }
                id if id == clientbound::ADD_ENTITY || is_position_sync(id) => {
                    (body.varint().unwrap() == uid).then_some(id)
                }
                _ => None,
            }
        })
        .collect()
}

/// 把主控执行命令和刷包放在两次岛刻之间，模拟收岛后才执行的传送。
/// Run the command and flush between island ticks, as for a teleport held until hand-back.
#[test]
fn command_teleport_confirmed_before_the_next_island_tick() {
    with_stack(|| {
        for delay in [false, true] {
            let mut server = Harness::new_islands(2, crate::island::recommended_island_threads());
            let client = server.join_and_settle("Traveller");
            let old = Vec3::new(625.5, 96.0, 0.5);
            let target = Vec3::new(225.5, 96.0, 0.5);
            server.move_to_position(&client, old);
            region_of_player(&mut server.world, client.id)
                .players
                .get_mut(&client.id)
                .unwrap()
                .permission_level = 4;
            server.request(&client, PlayRequest::unsigned_command("tp @s 225.5 96 0.5"));
            assert!(server.world.process_inbox().is_continue());
            let region = region_of_player(&mut server.world, client.id);
            region.links.flush();
            let frames = client.take_frames();
            let mut positions = frames
                .iter()
                .filter(|f| f.id == clientbound::PLAYER_POSITION);
            let mut reader = Reader::new(&positions.next().unwrap().body);
            let id = reader.varint().unwrap();
            assert_eq!(
                Vec3::new(
                    reader.f64().unwrap(),
                    reader.f64().unwrap(),
                    reader.f64().unwrap()
                ),
                target
            );
            assert!(positions.next().is_none());
            let confirm = |id, pos: Vec3| PlayRequest::AcceptTeleportation {
                id,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                yaw: 0.0,
                pitch: 0.0,
            };
            let step = |position| PlayRequest::MovePlayer {
                position: Some(position),
                rotation: None,
                on_ground: false,
                horizontal_collision: false,
            };
            server.request(&client, confirm(id - 1, old));
            server.request(&client, step(old));
            server.client_tick_end(&client);
            if delay {
                server.tick();
                let player = &region_of_player(&mut server.world, client.id).players[&client.id];
                assert_eq!(player.teleport.awaiting_position, Some(target));
                assert_eq!(player.position(), target);
            }
            server.request(&client, confirm(id, target));
            let next = Vec3::new(225.75, 96.0, 0.5);
            server.request(&client, step(next));
            server.tick();
            assert!(!client.is_closed());
            assert!(
                !client
                    .take_frames()
                    .iter()
                    .any(|f| f.id == clientbound::PLAYER_POSITION),
                "不能把确认落点当作移动了 -400 格"
            );
            let player = &region_of_player(&mut server.world, client.id).players[&client.id];
            assert_eq!(player.teleport.awaiting_position, None);
            assert_eq!(player.position(), next);
        }
    });
}
