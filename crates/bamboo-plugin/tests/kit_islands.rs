//! 高层写法里管地方的那几样，在真世界里：等区块、占区块、圈地、几个人合在一起、合岛、货币、跟着世界走的数据。
//!
//! The high-level style's calls about places, in a real world: waiting for and keeping chunks,
//! marked areas, several players joined, merging islands, currencies and data kept in the world.
use bamboo_plugin::{PayError, prelude::*};
use bamboo_plugin_test::{MenuClick, Mode, Player as Fake, World as Test};
use std::sync::Mutex;

const WORLD: Dimension = Dimension::Overworld;
/// 离谁都远的一块。 / A chunk far from everyone.
const FAR: [i32; 2] = [60, -60];

struct Isle {
    coins: Coins,
    notes: Saved<Vec<String>>,
    hits: IslandState<u32>,
    kept: Mutex<Vec<Ticket>>,
    yard: Mutex<Option<Region>>,
    quiet: Mutex<Option<Region>>,
    draft: PlayerMap<u32>,
}
fn cube(x: i32, z: i32) -> [abi::BlockPos; 2] {
    let y = |x, y, z| abi::BlockPos { x, y, z };
    [y(x + 3, 0, z + 3), y(x, -64, z)]
}
impl Isle {
    /// 去没人的地方盖一块，留着不卸载，再从别处看得到。
    /// Builds where nobody is and keeps the place loaded, so it can be seen from elsewhere.
    fn build(&self, player: Player) -> Result {
        let me = player.id();
        player.flow(move |my: Me<Self>, cx: Flow| async move {
            let at = abi::BlockPos {
                x: FAR[0] * 16,
                y: 0,
                z: FAR[1] * 16,
            };
            {
                let island = cx.load(WORLD, FAR, 1, 200).await?;
                assert!(island.owns(WORLD, FAR) && island.block(WORLD, at)?.is("air"));
                island.set_block(WORLD, at, &Block::new("gold_block"))?;
                assert!(island.time_left()? <= 50_000);
                my.kept
                    .lock()
                    .unwrap()
                    .push(island.keep_loaded(WORLD, FAR, 0)?);
            }
            cx.sleep(200).await?;
            let there = cx.hop_to(WORLD, FAR).await?.block(WORLD, at)?;
            cx.hop(me).await?.send(there.name())
        })?;
        Ok(())
    }
    /// 等不到的地方说得出原因。 / A place that never comes says why.
    fn beyond(&self, player: Player) -> Result {
        let me = player.id();
        player.flow(move |_: Me<Self>, cx: Flow| async move {
            let why = cx.load(WORLD, FAR, 0, 1).await.err().unwrap().why_gone();
            cx.hop(me).await?.send(format!("{why:?}"))
        })?;
        Ok(())
    }
    /// 两个人的背包一起动，中间谁也看不到一半。 / Touches both inventories at once.
    fn trade(&self, player: Player, other: PlayerId) -> Result {
        let me = player.id();
        player
            .server()
            .together([me, other])
            .gone(move |_: &Self, server: Server, why| {
                server
                    .with(me)
                    .run(move |_: &Self, player: Player| player.send(format!("没换成 {why:?}")))?;
                Ok(())
            })
            .run(move |_: &Self, island: Island| {
                let [a, b] = [me, other].map(|id| island.player_here(id));
                let (a, b) = (a.context("a")?, b.context("b")?);
                if !a.take(island.item("diamond", 1)?, 1)? {
                    return Err(Error::new("no diamond"));
                }
                b.give(island.item("diamond", 1)?)?;
                b.send(format!("{} 给了你一颗钻石", a.name()))
            })?;
        Ok(())
    }
    fn mark(&self, player: Player) -> Result {
        let server = player.server();
        *self.yard.lock().unwrap() = Some(server.region(WORLD, cube(8, 0), Watch::Ask)?);
        *self.quiet.lock().unwrap() = Some(server.region(WORLD, cube(0, 8), Watch::Listen)?);
        player.send("圈好了")
    }
    fn unmark(&self, player: Player) -> Result {
        *self.yard.lock().unwrap() = None;
        // 在后台线程上丢掉也撤得了。 / Dropping it on a background thread removes it too.
        let quiet = self.quiet.lock().unwrap().take();
        let task = player.server().background(move |_: &Self| drop(quiet));
        task.then(|_: &Self, _, ()| {})?;
        player.send("撤了")
    }
    fn crossed(&self, e: On<RegionCross>) -> Result {
        let yard = self.yard.lock().unwrap().as_ref().map(Region::id);
        assert_eq!(yard, Some(e.region));
        assert_eq!(e.to.dim(), WORLD);
        if e.is_entering() && e.player().name() == "Sam" {
            e.cancel();
            return Err(Error::say("不让进"));
        }
        e.player()
            .send(if e.is_entering() { "进来" } else { "出去" })
    }
    fn pay(&self, player: Player, who: PlayerId, amount: String) -> Result {
        let amount = self.coins.parse(&amount).say("写错了")?;
        match self.coins.transfer(player.id(), who, amount) {
            Ok(_) => player.send(self.coins.format(self.coins.balance(player.id())?)),
            Err(PayError::Insufficient { .. }) => Err(Error::say("钱不够")),
            Err(error) => Err(error.into()),
        }
    }
    fn status(&self, call: Call) -> Result {
        let now = call.server().metrics()?;
        call.reply(format!("{} 人", now.players))
    }
    fn list(&self, player: Player) -> Result {
        let all = (0..20).map(|i| show(Icon::new("stone").name(format!("{i}"))));
        let close = button(Icon::new("barrier"), |_: &Self, _: Press| After::Close);
        Menu::pages("清单", 3, all.collect())
            .put(22, close)
            .open(player)
    }
}
impl Plugin for Isle {
    fn load(app: &mut App<Self>) -> Result<Self> {
        app.on(Self::crossed);
        app.on(|_: &Self, e: On<BlockBreak>| {
            e.cancel();
            e.player().send("别挖")
        })
        .in_regions();
        app.on(|me: &Self, e: On<PlayerQuit>| {
            // 退出时还读得到，之后就没了。 / Still there while quitting, gone after.
            let draft = me.draft.get(e.player()).unwrap_or_default();
            e.server().info(format!("草稿 {draft}"));
        });
        app.command(
            cmd("isle")
                .sub(cmd("build").run(Self::build))
                .sub(cmd("beyond").run(Self::beyond))
                .sub(cmd("trade").arg(arg::anyone("who")).run(Self::trade))
                .sub(cmd("mark").run(Self::mark))
                .sub(cmd("unmark").run(Self::unmark))
                .sub(
                    cmd("pay")
                        .arg(arg::anyone("who"))
                        .arg(arg::word("amount"))
                        .run(Self::pay),
                )
                .sub(cmd("status").run(Self::status))
                .sub(cmd("slow").run(|_: &Self, player: Player| {
                    let work = player.server().background(|_: &Self| {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    });
                    work.then_with(player.id(), |_: &Self, player, ()| player.send("算完了"))?;
                    player.flow(|_: Me<Self>, cx: Flow| async move {
                        cx.background(|| {
                            std::thread::sleep(std::time::Duration::from_millis(100));
                        })
                        .await?;
                        cx.player()?.send("算完了")
                    })?;
                    Ok(())
                }))
                .sub(cmd("list").run(Self::list))
                .sub(cmd("draft").run(|me: &Self, player: Player| {
                    let count = me.draft.with(player, |n| {
                        *n += 1;
                        *n
                    });
                    player.send(count.to_string())
                }))
                .sub(cmd("hit").run(|me: &Self, player: Player| {
                    let hits = me.hits.edit(player.island(), |hits| {
                        *hits += 1;
                        Ok(*hits)
                    })?;
                    player.send(hits.to_string())
                }))
                .sub(cmd("bridge").run(|me: &Self, player: Player| {
                    let ticket = player.server().keep_loaded(WORLD, [13, 0], 13)?;
                    me.kept.lock().unwrap().push(ticket);
                    Ok(())
                }))
                .sub(cmd("note").arg(arg::rest("line")).run(
                    |me: &Self, player: Player, line: String| {
                        me.notes.edit(|notes| {
                            notes.push(line);
                            Ok(())
                        })?;
                        player.send(me.notes.read().join(","))
                    },
                )),
        );
        Ok(Self {
            coins: app.currency("coins", 2),
            notes: app.saved_in_world("notes")?,
            hits: app.island_state_merged(|kept: u32, dropped| kept + dropped),
            kept: Mutex::default(),
            yard: Mutex::default(),
            quiet: Mutex::default(),
            draft: app.player_map(),
        })
    }
    fn enable(&self, _: Server) -> Result {
        self.coins.share_with("till")?;
        Ok(())
    }
}
plugin!(Isle, static_when = test);

/// 用别人的货币：发工资。 / Pays in the other plugin's currency.
mod till {
    use super::*;
    struct Till(Coins);
    impl Plugin for Till {
        fn load(app: &mut App<Self>) -> Result<Self> {
            app.command(cmd("wage").run(|me: &Self, player: Player| {
                me.0.deposit(player.id(), 1000)?;
                player.send(me.0.format(me.0.balance(player.id())?))
            }));
            Ok(Self(app.currency_of_another("coins")))
        }
    }
    plugin!(Till, static_when = test);
}

/// 命令、自己的线程、隐身、聊天和公告的改写：服务端那一半接上以后，用高层写法各走一遍。
/// Commands, own threads, hiding and edited chat and announcements, each through the high-level style
/// against the real server.
mod desk {
    use super::*;
    pub struct Desk;
    impl Plugin for Desk {
        fn load(app: &mut App<Self>) -> Result<Self> {
            app.on(|_: &Self, e: On<PlayerChat>| {
                if let Some(rest) = e.text().strip_prefix('!') {
                    e.show_as(format!("喊：{rest}"))?;
                } else if e.text().starts_with('~') {
                    e.only_to([])?;
                }
                Ok(())
            });
            app.on(|_: &Self, e: On<Announcement>| {
                e.set_text(format!("{} 有动静", e.player().name()))
            });
            let run = |_: &Self, player: Player| {
                let me = player.id();
                player.flow(move |_: Me<Self>, cx: Flow| async move {
                    let mut all = Vec::new();
                    for line in ["list", "time set 500", "no such command"] {
                        all.push(cx.run_command(line).await?);
                    }
                    cx.hop(me).await?.send(format!("{all:?}"))
                })?;
                player.server().run_command("say 控制台")
            };
            let thread = |_: &Self, player: Player| {
                let (remote, me) = (player.server().remote()?, player.id());
                std::thread::spawn(move || {
                    remote.info("线程里").unwrap();
                    let back = |_: &Self, player: Player| player.send("回到玩家");
                    remote.with(me).run(back).unwrap();
                    let there = move |_: &Self, island: Island| {
                        assert!(island.owns(WORLD, [0, 0]));
                        island.player_here(me).unwrap().send("回到区块")
                    };
                    remote.at(WORLD, [0, 0]).after(3).run(there).unwrap();
                    let all = |_: &Self, server: Server| server.broadcast("回到全局");
                    remote.global().after(6).run(all).unwrap();
                });
                Ok(())
            };
            let hide = |_: &Self, player: Player, hidden: bool| player.set_hidden(hidden);
            let menu = |_: &Self, player: Player| {
                let run = |line: &'static str| {
                    let icon = Icon::new("stone");
                    button(icon, move |_: &Self, _: Press| After::Run(line.into()))
                };
                let menu = Menu::chest("点", 1);
                menu.put(0, run("whoami"))
                    .put(1, run("secret"))
                    .open(player)
            };
            app.command(
                cmd("desk")
                    .sub(cmd("run").run(run))
                    .sub(cmd("thread").run(thread))
                    .sub(cmd("hide").arg(arg::flag("on")).run(hide))
                    .sub(cmd("menu").run(menu)),
            );
            app.command(cmd("whoami").run(|_: &Self, call: Call| {
                let name = call.player()?.name().to_owned();
                call.reply(name)
            }));
            // 菜单里的命令按 0 级算，用不了缺省要 2 级的，哪怕点的人是管理员。
            // A menu's command counts as level 0 and cannot use what needs level 2, even for operators.
            let secret = |_: &Self, call: Call| call.reply("秘密");
            app.command(cmd("secret").permission("desk.secret", 2).run(secret));
            let help = |_: &Self, call: Call| call.reply("自己的帮助");
            app.command(cmd("help").replace_vanilla().run(help));
            Ok(Self)
        }
    }
    plugin!(Desk, static_when = test);
}

const MODES: [Mode; 2] = [Mode::Lockstep, Mode::ParallelIslands(2)];
fn open(mode: Mode) -> Test {
    let builder = Test::builder().mode(mode);
    let builder = builder.plugin("isle", bamboo_plugin_v1);
    builder
        .plugin("till", till::bamboo_plugin_v1)
        .build()
        .unwrap()
}
/// 一直走到有话说为止。 / Ticks until they are told something.
fn hear(world: &mut Test, player: Fake) -> Vec<String> {
    for _ in 0..1000 {
        let lines = world.lines(player);
        if !lines.is_empty() {
            return lines;
        }
        world.tick(1);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("nothing was said")
}

#[test]
fn far_chunks_load_and_stay() {
    for mode in MODES {
        let mut world = open(mode);
        let ari = world.join("Ari").unwrap();
        world.run(ari, "/isle beyond");
        assert_eq!(hear(&mut world, ari), ["Some(Timeout)"], "{mode:?}");
        world.run(ari, "/isle build");
        assert_eq!(hear(&mut world, ari), ["minecraft:gold_block"], "{mode:?}");
    }
}

#[test]
fn two_players_trade_at_once() {
    for mode in MODES {
        let mut world = open(mode);
        let (ari, sam) = (world.join("Ari").unwrap(), world.join("Sam").unwrap());
        world.give(ari, "diamond", 1);
        world.lines(sam);
        world.run(ari, "/isle trade Sam");
        world.tick(3);
        let lines = world.lines(sam);
        assert!(lines.contains(&"Ari 给了你一颗钻石".into()), "{lines:?}");
        let count = |world: &Test, player| -> i32 {
            let all = world.inventory(player);
            all.values().map(|item| item.count).sum()
        };
        assert_eq!((count(&world, ari), count(&world, sam)), (0, 1), "{mode:?}");
        world.leave(sam);
        world.tick(3);
        world.lines(ari);
        world.run(ari, "/isle trade Sam");
        assert_eq!(hear(&mut world, ari), ["没换成 Offline"], "{mode:?}");
    }
}

#[test]
fn marked_areas_keep_people_out_and_bound_listeners() {
    for mode in MODES {
        let mut world = open(mode);
        let at = |x: f64, z: f64| [x, -60., z];
        let ari = world.join_with("Ari", |j| j.at(at(6.5, 1.5))).unwrap();
        let sam = world.join_with("Sam", |j| j.at(at(6.5, 2.5))).unwrap();
        world.run(ari, "/isle mark");
        world.tick(2);
        world.lines(ari);
        assert!(world.walk(ari, at(9.5, 1.5)));
        assert_eq!(world.lines(ari), ["进来"], "{mode:?}");
        world.lines(sam);
        assert!(!world.walk(sam, at(9.5, 2.5)), "{mode:?}");
        assert!(world.lines(sam).contains(&"不让进".to_owned()), "{mode:?}");
        // 最后一格还在里面，过了就出来。 / The last block is still inside, one more is out.
        assert!(world.walk(ari, at(11.9, 1.5)));
        assert_eq!(world.lines(ari), [""; 0], "{mode:?}");
        assert!(world.walk(ari, at(12.5, 1.5)));
        assert_eq!(world.lines(ari), ["出去"], "{mode:?}");
        for (x, z, kept) in [(3, 11, true), (4, 11, false), (3, 12, false)] {
            world.teleport(ari, at(3.5, 9.5));
            world.set_block([x, -60, z], "stone");
            assert_eq!(world.break_block(ari, [x, -60, z]), !kept, "{x} {z}");
        }
        // 撤了以后都不管了。 / Nothing applies once they are removed.
        world.run(ari, "/isle unmark");
        world.settle_background();
        world.tick(3);
        assert!(world.break_block(ari, [3, -60, 11]), "{mode:?}");
        world.teleport(sam, at(6.5, 2.5));
        assert!(world.walk(sam, at(9.5, 2.5)), "{mode:?}");
    }
}

#[test]
fn money_and_notes_survive_a_restart() {
    for mode in MODES {
        let mut world = open(mode);
        let (ari, sam) = (world.join("Ari").unwrap(), world.join("Sam").unwrap());
        assert_eq!(world.run(ari, "/wage"), ["10.00"]);
        assert_eq!(world.run(ari, "/isle pay Sam 2.50"), ["7.50"], "{mode:?}");
        assert_eq!(world.run(ari, "/isle pay Sam 8"), ["钱不够"]);
        assert_eq!(world.run(ari, "/isle pay Sam 1.234"), ["写错了"]);
        assert_eq!(world.run(sam, "/isle note a"), ["a"]);
        assert_eq!(world.run(sam, "/isle status"), ["2 人"]);
        world.restart();
        let sam = world.join("Sam").unwrap();
        assert_eq!(world.run(sam, "/wage"), ["12.50"], "{mode:?}");
        assert_eq!(world.run(sam, "/isle note b"), ["a,b"], "{mode:?}");
        // 插件目录里没有：它在世界里。 / Not in the plugin's directory, since it is in the world.
        assert!(!world.directory("isle").join("notes.json").exists());
    }
}

#[test]
fn leaving_clears_what_was_kept_for_a_player() {
    for mode in MODES {
        let mut world = open(mode);
        let ari = world.join("Ari").unwrap();
        assert_eq!(world.run(ari, "/isle draft"), ["1"]);
        assert_eq!(world.run(ari, "/isle draft"), ["2"]);
        world.leave(ari);
        world.tick(2);
        let logs = world.logs();
        assert!(logs.iter().any(|log| log.text == "草稿 2"), "{logs:?}");
        let ari = world.join("Ari").unwrap();
        assert_eq!(world.run(ari, "/isle draft"), ["1"], "{mode:?}");
    }
}

/// 等后台的时候人走了、服关了，都是常事，不算插件出错；这里的世界见到错误就不通过。
/// Someone leaving or the server stopping while background work runs is routine and no plugin
/// error, on which these worlds would fail.
#[test]
fn background_work_that_comes_too_late_is_no_error() {
    for mode in MODES {
        let mut world = open(mode);
        let (ari, sam) = (world.join("Ari").unwrap(), world.join("Sam").unwrap());
        world.lines(sam);
        world.run(ari, "/isle slow");
        world.leave(ari);
        world.settle_background();
        world.tick(3);
        world.run(sam, "/isle slow");
        world.settle_background();
        world.tick(3);
        let lines = world.lines(sam);
        assert_eq!(lines.iter().filter(|l| *l == "算完了").count(), 2);
        // 等着的时候关服。 / The server stops while they wait.
        world.run(sam, "/isle slow");
        world.run(sam, "/isle trade Sam");
        world.restart();
        world.tick(1);
    }
}

#[test]
fn merged_islands_add_up() {
    let mut world = open(Mode::MultiIsland);
    let (ari, sam) = (world.join("Ari").unwrap(), world.join("Sam").unwrap());
    world.tick(5);
    assert_ne!(world.island(ari), world.island(sam));
    world.run(ari, "/isle hit");
    world.run(ari, "/isle hit");
    assert_eq!(world.run(sam, "/isle hit"), ["1"]);
    world.run(ari, "/isle bridge");
    for _ in 0..400 {
        world.tick(1);
        if world.island(ari) == world.island(sam) {
            break;
        }
    }
    assert_eq!(world.island(ari), world.island(sam));
    world.tick(2);
    assert_eq!(world.run(ari, "/isle hit"), ["4"]);
}

/// 分页菜单里自己摆的格子翻页以后还在。 / Slots placed on a paged menu stay when the page turns.
#[test]
fn own_buttons_stay_on_every_page() {
    let mut world = open(Mode::Lockstep);
    let ari = world.join("Ari").unwrap();
    world.run(ari, "/isle list");
    for (slot, shown) in [(26, 18), (18, 2)] {
        world.click_menu_with(ari, slot, MenuClick::Left);
        world.tick(2);
        let menu = world.menu(ari).unwrap();
        let slots = menu.own_slots();
        assert!(slots[22].is_some(), "{slots:?}");
        assert_eq!(slots[..18].iter().flatten().count(), 20 - shown);
    }
    world.click_menu(ari, 22);
    world.tick(2);
    assert!(world.menu(ari).is_none());
}

#[test]
fn commands_threads_hiding_and_words_reach_the_real_server() {
    for mode in MODES {
        let mut world = Test::builder().mode(mode);
        world = world.plugin("desk", desk::bamboo_plugin_v1);
        let mut world = world.build().unwrap();
        let (ari, sam) = (world.join("Ari").unwrap(), world.join("Sam").unwrap());
        world.tick(3);
        let heard = world.lines(ari);
        assert!(heard.contains(&"Sam 有动静".into()), "{mode:?} {heard:?}");

        world.lines(sam);
        world.run(ari, "/desk run");
        world.tick(12);
        let lines = world.lines(ari);
        assert!(lines.contains(&"[2, 500, 0]".into()), "{mode:?} {lines:?}");
        assert!(
            lines.iter().any(|line| line.contains("控制台")),
            "{lines:?}"
        );

        world.run(ari, "/desk thread");
        let mut lines = Vec::new();
        world.wait_until("all three come back", 400, |world| {
            std::thread::sleep(std::time::Duration::from_millis(1));
            lines.extend(world.lines(ari));
            lines.len() >= 3
        });
        assert_eq!(lines, ["回到玩家", "回到区块", "回到全局"], "{mode:?}");
        assert!(world.logs().iter().any(|log| log.text == "线程里"));

        world.lines(sam);
        world.chat(ari, "!你好");
        world.chat(ari, "~悄悄话");
        world.tick(3);
        let lines = world.lines(sam);
        assert!(
            lines.iter().any(|line| line.contains("喊：你好")),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.contains("悄悄话")),
            "{lines:?}"
        );
        assert!(world.lines(ari).iter().any(|line| line.contains("悄悄话")));

        assert_eq!(world.run(ari, "/help"), ["自己的帮助"]);
        assert_ne!(world.run(ari, "/minecraft:help"), ["自己的帮助"]);
        world.op(ari, 4);
        assert_eq!(world.run(ari, "/secret"), ["秘密"]);
        world.run(ari, "/desk menu");
        world.lines(ari);
        world.click_menu(ari, 0);
        world.tick(4);
        assert_eq!(world.lines(ari), ["Ari"], "{mode:?}");
        world.run(ari, "/desk menu");
        world.click_menu(ari, 1);
        world.tick(4);
        let lines = world.lines(ari);
        assert!(
            !lines.is_empty() && !lines.contains(&"秘密".into()),
            "{lines:?}"
        );

        assert_eq!(world.listed(sam), ["Ari", "Sam"]);
        world.run(ari, "/desk hide true");
        world.tick(3);
        assert_eq!(world.listed(sam), ["Sam"], "{mode:?}");
        assert!(!world.sees(sam, ari));
        world.run(ari, "/desk hide false");
        world.tick(3);
        assert_eq!(world.listed(sam), ["Ari", "Sam"], "{mode:?}");
    }
}

/// 排着命令的时候关服，等着结果的一步也有交代。 / A step waiting for a command hears when the server stops.
#[test]
fn stopping_answers_steps_that_wait_for_a_command() {
    for mode in MODES {
        let mut world = Test::builder().mode(mode);
        world = world.plugin("desk", desk::bamboo_plugin_v1);
        let mut world = world.build().unwrap();
        let ari = world.join("Ari").unwrap();
        world.tick(3);
        world.run(ari, "/desk run");
        world.restart();
        world.tick(1);
    }
}
