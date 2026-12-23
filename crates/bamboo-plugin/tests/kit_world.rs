//! 高层写法在真正的测试世界里跑：事件、任务、流程、命令、菜单、冷却、玩家数据，单岛和多岛各一遍。
//! The high-level style in a real test world: events, tasks, flows, commands, menus, cooldowns and
//! player data, on one island and on several.
use bamboo_plugin::{Status, prelude::*};
use bamboo_plugin_test::{ContainerInput, Mode, Output, Player as Fake, World as Test};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU32, Ordering},
};

static DROPPED: AtomicU32 = AtomicU32::new(0);

#[derive(Default, Serialize, Deserialize)]
struct Homes(BTreeMap<String, [f64; 3]>);

struct Kit {
    trips: PlayerMap<Task>,
    talked: PlayerMap<u32>,
    homes: Stored<Homes>,
    cooldown: Cooldown,
}
/// 闭包捕获它，用来确认停用时没跑完的任务也释放了。
/// Captured by closures to see that tasks unfinished at the stop are freed too.
struct Witness;
impl Drop for Witness {
    fn drop(&mut self) {
        DROPPED.fetch_add(1, Ordering::Relaxed);
    }
}

impl Kit {
    /// 取消之后又失败：照样拦下，插件继续工作。
    /// Cancels and then fails: still prevented, and the plugin goes on.
    fn chat(&self, e: On<PlayerChat>) -> Result {
        let count = self.talked.with(e.player(), |count| {
            *count += 1;
            *count
        });
        if e.text().contains("bad") {
            e.cancel();
            e.player().send(format!("第 {count} 句"))?;
            return Err(Error::new("cleaning up failed"));
        }
        if e.text() == "help" {
            return Err(Error::say(text("问别人去").yellow()));
        }
        Ok(())
    }
    /// 站着不动三秒才传送，动了就取消；再来一次会顶掉上一次。
    /// Stand still for three seconds; moving cancels, and another try replaces this one.
    fn warp(&self, player: Player) -> Result {
        let from = player.location()?;
        let mut left = 3;
        let trip =
            player
                .server()
                .with(player.id())
                .every(20, move |_: &Self, player: Player| {
                    let now = player.location()?;
                    if (now.x - from.x).abs() + (now.z - from.z).abs() > 0.5 {
                        return Err(Error::say("你动了，传送取消。"));
                    }
                    if left == 0 {
                        player.send("到了")?;
                        return Ok(Next::Stop);
                    }
                    player.send(format!("{left}……"))?;
                    left -= 1;
                    Ok(Next::Again)
                })?;
        if let Some(old) = self.trips.insert(player, trip) {
            old.cancel();
        }
        Ok(())
    }
    fn roll(&self, player: Player, sides: i32, times: i32, note: Option<String>) -> Result {
        self.cooldown.take(player)?;
        player.send(format!("{times}d{sides} {}", note.unwrap_or_default()))
    }
    /// 对方多半在别的岛上：投递过去再做。 / They are likely on another island, so send a task.
    fn wave(&self, call: Call, who: PlayerId) -> Result {
        let from = call.name();
        call.server()
            .with(who)
            .run(move |_: &Self, player: Player| {
                player.title(format!("{from} 向你挥手"), "")?;
                player.send(format!("你在 {:.0}", player.location()?.x))
            })?;
        call.reply("挥了")
    }
    fn home(&self, player: Player, name: String) -> Result {
        let at = player.location()?;
        let count = self.homes.edit(player, |homes| {
            homes.0.insert(name, [at.x, at.y, at.z]);
            Ok(homes.0.len())
        })?;
        player.send(format!("记了 {count} 个家"))
    }
    /// 后台算，算完回到这名玩家的岛上。 / Computes in the background and comes back to them.
    fn think(&self, player: Player) -> Result {
        player
            .server()
            .background(|_: &Self| (1..=100u64).sum::<u64>())
            .then_with(player.id(), |_, player, sum| player.send(format!("{sum}")))?;
        Ok(())
    }
    /// 传送到另一名玩家身边：倒数、去他的岛上问坐标、回来传送、后台算一下，写成一段。
    /// To another player: a countdown, a visit to their island for the position, the teleport and
    /// some background work, all in one piece.
    fn goto(&self, player: Player, other: PlayerId) -> Result {
        let me = player.id();
        player.flow(move |_: Me<Self>, cx: Flow| async move {
            let from = cx.player()?.location()?;
            for left in (1..=3).rev() {
                cx.player()?.send(format!("{left}……"))?;
                cx.sleep(20).await?;
                if (cx.player()?.location()?.x - from.x).abs() > 0.5 {
                    return Err(Error::say("你动了，传送取消。"));
                }
            }
            let to = cx.hop(other).await.say("他下线了。")?.location()?;
            cx.hop(me).await?;
            cx.teleport(to, 0.0, 0.0).await?;
            let twice = cx.background(move || (to.x * 2.0) as i64).await?;
            cx.player()?.send(format!("到了 {twice}"))
        })?;
        Ok(())
    }
    /// 回家：等目的地加载、查落脚处、回到人身上、传送、记返回点。
    /// Home: wait for the place to load, look where to stand, go back to the player, teleport and
    /// remember the way back.
    fn travel(&self, player: Player, name: String) -> Result {
        let homes = self.homes.get(player)?.0;
        let [x, y, z] = *homes.get(&name).say("没有这个名字的家。")?;
        let me = player.id();
        player.flow(move |my: Me<Self>, cx: Flow| async move {
            let world = Dimension::Overworld;
            let to = world.at(x, y, z);
            let mut tries = 0;
            while cx.hop_to(world, to.chunk()).await.is_err() {
                tries += 1;
                if tries > 20 {
                    return Err(Error::say("那边一直没加载出来。"));
                }
                cx.sleep(5).await?;
            }
            for up in 0..2 {
                let block = cx.island()?.block(world, to.block().plus(0, up, 0))?;
                if !block.is("air") {
                    return Err(Error::say("目的地被挡住，已取消传送。"));
                }
            }
            let from = cx.hop(me).await?.location()?;
            cx.teleport(to, 0.0, 0.0)
                .await
                .say("传送取消，原返回点不变。")?;
            my.homes.edit(cx.player()?, |homes| {
                homes.0.insert("back".into(), [from.x, from.y, from.z]);
                Ok(())
            })?;
            cx.player()?.send("已到达。")
        })?;
        Ok(())
    }
    fn list(&self, player: Player) -> Result {
        let all = (0..20).map(|i| {
            button(
                Icon::new("minecraft:stone").name(format!("第 {i} 项")),
                move |_: &Self, press: Press| {
                    press.player.send(format!("点了 {i}"))?;
                    Ok(After::Close)
                },
            )
        });
        Menu::pages("清单", 3, all.collect()).open(player)
    }
}
impl Plugin for Kit {
    fn load(app: &mut App<Self>) -> Result<Self> {
        app.on(Self::chat).skip_cancelled();
        app.watch(|_: &Self, e: Seen<PlayerChat>| {
            if e.is_cancelled() {
                e.server().info("拦下了一句话");
            }
        });
        // 死亡时只借到当事玩家：标题当场就能发，背包要推到下一刻。
        // A death borrows only the player: titles work at once, the inventory waits a tick.
        app.on(|_: &Self, e: On<PlayerDeath>| {
            let player = e.player();
            let now = e.server().api().set_health(player.handle(), 1.0);
            assert_eq!(now, Err(Status::UNAVAILABLE));
            player.title(format!("{} 倒下了", player.name()), "")?;
            player.defer(|_: &Self, player| player.send(format!("血 {}", player.health()?)))?;
            Ok(())
        });
        app.command(
            cmd("kit")
                .sub(cmd("warp").about("回出生点").run(Self::warp))
                .sub(cmd("home").arg(arg::word("name")).run(Self::home))
                .sub(cmd("think").run(Self::think))
                .sub(cmd("list").run(Self::list))
                .sub(cmd("wave").arg(arg::player("who")).run(Self::wave))
                .sub(
                    cmd("roll")
                        .about("掷骰子")
                        .arg(arg::int("sides").range(2..=100))
                        .arg(arg::int("times").range(1..=9).or(1))
                        .arg(arg::rest("note").optional())
                        .run(Self::roll),
                )
                .sub(cmd("goto").arg(arg::player("who")).run(Self::goto))
                .sub(cmd("travel").arg(arg::word("name")).run(Self::travel))
                .sub(cmd("spoil").run(|_: &Self, player: Player| {
                    let homes = PersistentKey::<Vec<u8>>::new("homes");
                    player.write(&homes, &b"{".to_vec())
                }))
                .sub(cmd("die").run(|_: &Self, player: Player| player.set_health(0.0)))
                .sub(cmd("stuck").run(|_: &Self, player: Player| {
                    player.flow(|_: Me<Self>, _| std::future::pending::<Result>())?;
                    Ok(())
                }))
                .sub(
                    cmd("secret")
                        .level(4)
                        .run(|_: &Self, call: Call| call.reply("嘘")),
                )
                .sub(
                    cmd("boom")
                        .run(|_: &Self, player: Player| -> Result { player.set_health(-1.0) }),
                )
                .sub(cmd("wait").run(|_: &Self, player: Player| {
                    let witness = Witness;
                    player.every(1000, move |_: &Self, _| {
                        let _ = &witness;
                    })?;
                    player.flow(|_: Me<Self>, cx: Flow| async move {
                        let _witness = Witness;
                        cx.sleep(1000).await
                    })?;
                    player
                        .server()
                        .with(player.id())
                        .after(1000)
                        .gone(|_: &Self, server: Server, _| server.broadcast("有人没等到"))
                        .run(|_: &Self, player: Player| player.send("等到了"))?;
                    Ok(())
                })),
        );
        Ok(Self {
            trips: app.player_map(),
            talked: app.player_map(),
            homes: app.stored("homes"),
            cooldown: app.cooldown(400),
        })
    }
}
plugin!(Kit, static_when = test);

struct Stage {
    world: Test,
}
fn stage(mode: Mode) -> Stage {
    let builder = Test::builder().mode(mode);
    let world = builder.plugin("kit", bamboo_plugin_v1).build().unwrap();
    Stage { world }
}
impl Stage {
    fn lines(&mut self, player: Fake) -> Vec<String> {
        self.world
            .take_output(player)
            .iter()
            .filter_map(|message| match message {
                // 根节点是空串、内容在子节点里的，整个看 JSON。
                // With an empty root and its content in the parts, look at the whole JSON.
                Output::SystemMessage { text, .. } => Some(
                    text.literal()
                        .filter(|line| !line.is_empty())
                        .map_or_else(|| text.json(), str::to_owned),
                ),
                _ => None,
            })
            .collect()
    }
    fn run(&mut self, player: Fake, command: &str, ticks: usize) -> Vec<String> {
        self.world.take_output(player);
        assert!(self.world.command(player, command));
        self.world.tick(ticks);
        self.lines(player)
    }
}
const MODES: [Mode; 2] = [Mode::Lockstep, Mode::ParallelIslands(2)];

#[test]
fn a_failing_handler_still_cancels_and_never_stops_the_plugin() {
    for mode in MODES {
        let mut stage = stage(mode);
        let player = stage.world.join("Ari").unwrap();
        stage.lines(player);
        for at in 1..=3 {
            stage.world.take_events();
            assert!(stage.world.chat(player, "bad words"));
            stage.world.tick(3);
            let chat: Vec<_> = stage
                .world
                .take_events()
                .into_iter()
                .filter(|event| event.kind == abi::PLAYER_CHAT)
                .map(|event| event.cancelled)
                .collect();
            assert_eq!(chat, [true]);
            assert_eq!(stage.lines(player), [format!("第 {at} 句")]);
        }
        assert!(stage.world.chat(player, "help"));
        stage.world.tick(3);
        let lines = stage.lines(player);
        assert!(
            lines.iter().any(|line| line.contains("问别人去")),
            "{lines:?}"
        );
        // 宿主调用失败也只是这条命令失败，宿主会告诉发送者。
        // A failed host call fails just this command, and the host tells the sender.
        let lines = stage.run(player, "/kit boom", 3);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("command.failed"), "{lines:?}");
        assert_eq!(stage.world.expect_failures()[0].errors, 4);
        // 记的是插件里的那一行，不是 SDK 里的。 / The line named is the plugin's, not the SDK's.
        let logs = stage.world.logs();
        let own: Vec<_> = logs.iter().filter(|log| log.own).collect();
        assert!(own.iter().all(|log| !log.text.contains("/kit/")), "{own:?}");
        let boom = own.iter().find(|log| log.text.contains("/kit boom"));
        assert!(boom.unwrap().text.contains("kit_world.rs:"), "{own:?}");
        assert_eq!(stage.run(player, "/kit roll 6", 3), ["1d6 "]);
    }
}

#[test]
fn a_countdown_keeps_its_own_state_and_stops_when_told() {
    for mode in MODES {
        let mut stage = stage(mode);
        let player = stage.world.join("Ari").unwrap();
        assert_eq!(
            stage.run(player, "/kit warp", 85),
            ["3……", "2……", "1……", "到了"]
        );
        stage.world.tick(60);
        assert!(stage.lines(player).is_empty());
        // 第二次顶掉第一次，不会两个倒计时一起跑。 / The second replaces the first.
        stage.run(player, "/kit warp", 5);
        assert_eq!(
            stage.run(player, "/kit warp", 85),
            ["3……", "2……", "1……", "到了"]
        );
        stage.run(player, "/kit warp", 25);
        let [x, y, z] = stage.world.position(player).unwrap();
        for step in 1..=4 {
            let to = [x + 0.25 * f64::from(step), y, z];
            assert!(stage.world.move_player(player, to, true));
            stage.world.tick(1);
        }
        stage.world.tick(60);
        assert_eq!(stage.lines(player), ["你动了，传送取消。"]);
    }
}

#[test]
fn commands_parse_check_and_explain_themselves() {
    let mut stage = stage(Mode::Lockstep);
    let player = stage.world.join("Ari").unwrap();
    assert_eq!(
        stage.run(player, "/kit roll 20 3 for luck", 3),
        ["3d20 for luck"]
    );
    assert_eq!(
        stage.run(player, "/kit roll 20", 3),
        ["Wait another 20 seconds."]
    );
    stage.world.tick(200);
    assert!(stage.run(player, "/kit roll 20", 3)[0].contains("Wait another"));
    stage.world.tick(200);
    assert_eq!(stage.run(player, "/kit roll 20", 3), ["1d20 "]);
    let lines = stage.run(player, "/kit roll 1", 3);
    assert!(
        lines.iter().any(|l| l.contains("argument.integer.low")),
        "{lines:?}"
    );
    let help = stage.run(player, "/kit", 3).join("\n");
    assert!(help.contains("/kit roll <sides> [times] [note]"), "{help}");
    assert!(help.contains("掷骰子"), "{help}");
    // 权限不够的子命令对客户端来说就是不存在。 / Without permission it does not exist.
    let lines = stage.run(player, "/kit secret", 3);
    assert!(lines.iter().all(|l| !l.contains('嘘')), "{lines:?}");
    // 一人一份：她还在冷却，别人照样能用；退出重进也不清。
    // One each: hers still runs while someone else rolls, and rejoining does not clear it.
    let sam = stage.world.join("Sam").unwrap();
    assert_eq!(stage.run(sam, "/kit roll 6", 3), ["1d6 "]);
    assert!(stage.world.leave(player));
    stage.world.tick(2);
    let player = stage.world.join("Ari").unwrap();
    assert!(stage.run(player, "/kit roll 6", 3)[0].contains("Wait another"));
}

#[test]
fn work_reaches_players_on_other_islands() {
    for mode in MODES {
        let mut stage = stage(mode);
        let ari = stage.world.join("Ari").unwrap();
        let sam = stage.world.join("Sam").unwrap();
        stage.world.take_output(sam);
        assert_eq!(stage.run(ari, "/kit wave Sam", 4), ["挥了"]);
        let there = stage.world.position(sam).unwrap()[0];
        let output = stage.world.take_output(sam);
        assert!(
            output
                .iter()
                .any(|m| matches!(m, Output::Title(t) if t.literal() == Some("Ari 向你挥手"))),
            "{output:?}"
        );
        assert!(output.iter().any(
            |m| matches!(m, Output::SystemMessage { text, .. } if text.literal() == Some(&*format!("你在 {there:.0}")))
        ));
    }
}

#[test]
fn what_a_death_callback_can_not_do_works_one_tick_later() {
    for mode in MODES {
        let mut stage = stage(mode);
        let player = stage.world.join("Ari").unwrap();
        stage.world.take_output(player);
        assert!(stage.world.command(player, "/kit die"));
        stage.world.tick(4);
        let output = stage.world.take_output(player);
        assert!(
            output
                .iter()
                .any(|m| matches!(m, Output::Title(t) if t.literal() == Some("Ari 倒下了"))),
            "{output:?}"
        );
        assert!(output.iter().any(|m| matches!(m, Output::SystemMessage { text, .. } if text.literal() == Some("血 0"))), "{output:?}");
        // 断言没有炸掉回调，插件还在。 / The assertion held, so the plugin is still there.
        assert_eq!(stage.run(player, "/kit roll 6", 3).len(), 1);
    }
}

#[test]
fn background_results_come_back_to_the_player() {
    let mut stage = stage(Mode::ParallelIslands(2));
    let player = stage.world.join("Ari").unwrap();
    stage.run(player, "/kit think", 1);
    let mut lines = Vec::new();
    for _ in 0..200 {
        std::thread::sleep(std::time::Duration::from_millis(5));
        stage.world.tick(1);
        lines.extend(stage.lines(player));
        if !lines.is_empty() {
            break;
        }
    }
    assert_eq!(lines, ["5050"]);
}

#[test]
fn stored_data_is_written_through_and_leaving_cleans_up() {
    for mode in MODES {
        let mut stage = stage(mode);
        let ari = stage.world.join("Ari").unwrap();
        let sam = stage.world.join("Sam").unwrap();
        assert_eq!(stage.run(ari, "/kit home a", 3), ["记了 1 个家"]);
        assert_eq!(stage.run(ari, "/kit home b", 3), ["记了 2 个家"]);
        assert_eq!(stage.run(sam, "/kit home a", 3), ["记了 1 个家"]);
        // 存坏了就报错，不会当成空的再盖掉。 / Damaged data is an error and never overwritten.
        stage.run(sam, "/kit spoil", 3);
        for _ in 0..2 {
            let lines = stage.run(sam, "/kit home b", 3);
            assert!(lines[0].contains("command.failed"), "{lines:?}");
        }
        stage.world.expect_failures();
        let before = DROPPED.load(Ordering::Relaxed);
        stage.run(ari, "/kit wait", 3);
        assert_eq!(DROPPED.load(Ordering::Relaxed), before);
        stage.world.take_output(sam);
        assert!(stage.world.leave(ari));
        stage.world.tick(1100);
        let lines = stage.lines(sam);
        assert!(lines.contains(&"有人没等到".to_owned()), "{lines:?}");
        assert_eq!(DROPPED.load(Ordering::Relaxed), before + 2);
        // 关服时没跑完的任务也要释放闭包。 / Unfinished tasks free their closures at the stop.
        stage.run(sam, "/kit wait", 3);
        drop(stage);
        assert_eq!(DROPPED.load(Ordering::Relaxed), before + 4);
    }
}

#[test]
fn a_flow_visits_another_island_and_comes_back() {
    for mode in MODES {
        let mut stage = stage(mode);
        let ari = stage.world.join("Ari").unwrap();
        let sam = stage.world.join("Sam").unwrap();
        let there = stage.world.position(sam).unwrap();
        let lines = stage.run(ari, "/kit goto Sam", 60);
        assert_eq!(lines, ["3……", "2……", "1……"]);
        let mut lines = Vec::new();
        for _ in 0..200 {
            std::thread::sleep(std::time::Duration::from_millis(2));
            stage.world.tick(1);
            lines.extend(stage.lines(ari));
            if !lines.is_empty() {
                break;
            }
        }
        assert_eq!(
            lines,
            [format!("到了 {}", (there[0] * 2.0) as i64)],
            "{mode:?}"
        );
        let here = stage.world.position(ari).unwrap();
        assert!(
            (here[0] - there[0]).abs() < 1.0 && (here[2] - there[2]).abs() < 1.0,
            "{here:?} {there:?}"
        );
        // 走到一半对方下线：流程收到错误，换成一句话说给发起的人。
        // They quit halfway: the flow sees the error and tells whoever started it.
        stage.run(ari, "/kit goto Sam", 30);
        assert!(stage.world.leave(sam));
        stage.world.tick(60);
        let lines = stage.lines(ari);
        assert_eq!(lines.last().unwrap(), "他下线了。", "{lines:?}");
        // 等别的 future 永远等不到，当场报错而不是悄悄挂住。
        // Another future would never wake, so it is an error at once rather than a silent hang.
        stage.run(ari, "/kit stuck", 5);
        stage.world.expect_failures();
        assert_eq!(stage.run(ari, "/kit roll 6", 3), ["1d6 "]);
    }
}

#[test]
fn long_menus_turn_pages_and_buttons_know_their_item() {
    let mut stage = stage(Mode::ParallelIslands(2));
    let player = stage.world.join("Ari").unwrap();
    stage.world.join("Sam").unwrap();
    let content = |packets: &[Output]| {
        let found = packets.iter().rev().find_map(|p| match p {
            Output::MenuContent {
                container,
                state,
                slots,
                ..
            } => Some((*container, *state, slots.clone())),
            _ => None,
        });
        found.unwrap_or_else(|| panic!("{packets:?}"))
    };
    assert!(stage.world.command(player, "/kit list"));
    stage.world.tick(3);
    let (first, state, slots) = content(&stage.world.take_output(player));
    assert_eq!(slots[17].unwrap().name, "minecraft:stone");
    assert_eq!(slots[26].unwrap().name, "minecraft:arrow");
    assert!(slots[18].is_none());
    let left = ContainerInput::Pickup;
    // 翻页在原来的窗口里换，不重开，鼠标不会跳。
    // A turned page changes in the same window instead of reopening, so the cursor stays put.
    assert!(stage.world.click_slot(player, first, state, 26, 0, left));
    stage.world.tick(3);
    let packets = stage.world.take_output(player);
    assert!(
        !packets
            .iter()
            .any(|p| matches!(p, Output::OpenScreen { .. } | Output::CloseScreen(_))),
        "{packets:?}"
    );
    assert!(stage.world.click_slot(player, first, state, 1, 0, left));
    stage.world.tick(3);
    let output = stage.world.take_output(player);
    assert!(output.contains(&Output::CloseScreen(first)), "{output:?}");
    assert!(
        output.iter().any(
            |m| matches!(m, Output::SystemMessage { text, .. } if text.literal() == Some("点了 19"))
        ),
        "{output:?}"
    );
    // 关掉的窗口再点没有反应。 / Clicking a closed window does nothing.
    assert!(stage.world.click_slot(player, first, state, 1, 0, left));
    stage.world.tick(3);
    assert!(stage.lines(player).is_empty());
}

/// 来回一趟，再试一次落脚处被挡。 / There and back, then once with the way blocked.
#[test]
fn a_trip_waits_looks_teleports_and_remembers_the_way_back() {
    for mode in MODES {
        let mut stage = stage(mode);
        let ari = stage.world.join("Ari").unwrap();
        stage.world.join("Sam").unwrap();
        let home = stage.world.position(ari).unwrap();
        assert_eq!(stage.run(ari, "/kit travel a", 3), ["没有这个名字的家。"]);
        stage.run(ari, "/kit home a", 3);
        let away = [home[0] + 4.0, home[1], home[2]];
        assert!(stage.world.move_player(ari, away, true));
        stage.world.tick(2);
        assert_eq!(stage.run(ari, "/kit travel a", 20), ["已到达。"]);
        assert_eq!(stage.world.position(ari), Some(home));
        assert_eq!(stage.run(ari, "/kit travel back", 20), ["已到达。"]);
        assert_eq!(stage.world.position(ari), Some(away));
        let head = [
            home[0].floor() as i32,
            home[1] as i32 + 1,
            home[2].floor() as i32,
        ];
        assert!(stage.world.set_block(head, "minecraft:stone"));
        assert_eq!(
            stage.run(ari, "/kit travel a", 20),
            ["目的地被挡住，已取消传送。"]
        );
        assert_eq!(stage.world.position(ari), Some(away));
    }
}
