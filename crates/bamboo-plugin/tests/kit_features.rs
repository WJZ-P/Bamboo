//! 高层写法里新添的能力：物品、方块、附近的人、能改的事件、一组任务、信号、存盘、岛的数据、文案、
//! 整个世界的命令、能放东西的菜单。单岛和多岛各跑一遍。
//!
//! What the high-level style adds: items, blocks, who is nearby, editable events, task groups,
//! signals, saved data, island data, phrases, whole-world commands and menus that take items. On one
//! island and on several.
use bamboo_plugin::{
    Status,
    kit::{EventType, Reach, Relaxed},
    prelude::*,
};
use bamboo_plugin_test::{ContainerInput, Mode, Output, Player as Fake, World as Test};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Mutex, MutexGuard},
};

#[derive(Clone, Default, Serialize, Deserialize)]
struct Warps(BTreeMap<String, abi_pos::Spot>);
mod abi_pos {
    #[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
    pub struct Spot {
        pub x: i32,
        pub z: i32,
    }
}

struct Lab {
    ruby: ItemDef,
    warps: Saved<Warps>,
    hits: IslandState<u32>,
    round: Mutex<TaskGroup>,
    ready: Signal,
}
const TIER: PersistentKey<i32> = PersistentKey::new("tier");
const WORLD: Dimension = Dimension::Overworld;

/// 声明的范围和宿主说的一样。 / The declared reach is what the host says.
fn reach<E: Relaxed + EventType>(app: &mut App<Lab>) {
    app.on(|_: &Lab, e: On<E>| {
        let kind = e.server().api().context_kind().unwrap_or(0);
        assert_eq!(kind, E::Reach::KIND, "{}", E::NAME);
    });
}

impl Lab {
    fn items(&self, player: Player) -> Result {
        let server = player.server();
        let ruby = self.ruby.make(server, 3)?.write(&TIER, &7)?;
        let plain = server.item("diamond", 1)?.named(text("钻石").aqua())?;
        player.give(ruby)?;
        player.give(plain)?;
        let bag = player.items();
        let held = bag.slot(0)?.context("第一格是空的")?;
        assert!(self.ruby.is(held)? && !self.ruby.is(plain)?);
        assert!(held.is("diamond")? && held.is("minecraft:diamond")?);
        assert_eq!((held.count()?, held.read(&TIER)?), (3, Some(7)));
        // 样子一样才算同一种。 / Only the same components count as the same.
        assert!(held.same_as(ruby)? && !held.same_as(plain)?);
        assert_eq!((bag.count(ruby)?, bag.count(plain)?), (3, 1));
        assert!(!player.take(ruby, 4)?, "不够就一件不拿");
        assert_eq!(bag.count(ruby)?, 3);
        assert!(player.take(ruby, 2)?);
        assert_eq!(bag.count(ruby)?, 1);
        let bytes = held.to_bytes()?;
        assert!(self.ruby.is(server.item_from(&bytes)?)?);
        let sharp = server.item("diamond_sword", 1)?.enchanted("sharpness", 5)?;
        assert!(format!("{:?}", sharp.component("enchantments")?).contains("sharpness"));
        assert_eq!(
            sharp.enchanted("sharpness", 0)?.component("custom_data")?,
            None
        );
        let name = format!("{:?}", plain.component("custom_name")?);
        assert!(name.contains("钻石") && ruby.component("minecraft:lore")?.is_some());
        bag.set_slot(0, None)?;
        assert!(bag.slot(0)?.is_none());
        // 箱子也是同样的几样。 / Chests take the same calls.
        let at = player.location()?.block().plus(2, 0, 2);
        let island = player.island();
        island.set_block(WORLD, at, &Block::new("chest"))?;
        let chest = island.container(WORLD, at);
        assert_eq!(chest.give(ruby.with_count(40)?)?, 0);
        assert!(chest.give_all(plain)? && chest.count(ruby)? == 40);
        assert!(chest.room(ruby)? >= 24 + 25 * 64);
        player.send("物品没问题")
    }
    fn blocks(&self, player: Player) -> Result {
        let (island, feet) = (player.island(), player.location()?.block());
        let chest = Block::new("chest").with("facing", Direction::North);
        // 朝北时左半边的另一半在东边。 / Facing north, the left half's other half is to the east.
        let [left, right] = [feet.plus(3, 0, 0), feet.plus(4, 0, 0)];
        island.set_block(WORLD, left, &chest.clone().with("type", "left"))?;
        island.set_block(WORLD, right, &chest.clone().with("type", "right"))?;
        assert_eq!(island.other_half(WORLD, left)?, Some(right));
        assert_eq!(island.other_half(WORLD, right)?, Some(left));
        let read = island.block(WORLD, left)?;
        assert_eq!(
            (read.get("type"), read.facing()),
            (Some("left"), Some(Direction::North))
        );
        let turned =
            player
                .server()
                .turn(&read, Default::default(), bamboo_plugin::kit::Turn::Right)?;
        assert_eq!(turned.facing(), Some(Direction::East));
        island.set_block(WORLD, right, &Block::air())?;
        assert!(
            island
                .set_block(WORLD, left, &Block::new("chest").with("facing", "up"))
                .is_err()
        );
        let floor = [feet.plus(5, 0, 5), feet.plus(7, 1, 7)];
        assert_eq!(island.fill(WORLD, floor, &Block::new("stone"), true)?, 18);
        assert_eq!(island.fill(WORLD, floor, &Block::air(), true)?, 18);
        assert!(island.owns(WORLD, feet.chunk()) && !island.owns(WORLD, [9000, 9000]));
        player.send("方块没问题")
    }
    /// 站着的人、放下的牛，和伸到没加载的地方。 / A player, a cow and a reach past what is loaded.
    fn near(&self, player: Player) -> Result {
        let (island, at) = (player.island(), player.location()?);
        let cow = island.spawn("cow", at.plus([3., 0., 0.]))?;
        let pig = island.spawn("pig", at.plus([2., 0., 0.]))?;
        let kinds = |all: &[Entity]| -> Vec<_> { all.iter().map(|e| e.handle()).collect() };
        let all = island.entities_near(at, 4., None)?;
        assert_eq!(kinds(&all), [pig.handle(), cow.handle()], "由近到远");
        let cows = island.entities_near(at, 4., Some("cow"))?;
        assert_eq!((kinds(&cows), cows.skipped), (vec![cow.handle()], 0));
        assert!(island.entities_near(at, 1.5, None)?.is_empty());
        let me = island.players_near(at, 1.)?;
        // 单岛时两个人出生在同一处。 / On one island both players start at the same spot.
        assert!(me.iter().any(|near| near.id() == player.id()) && me.len() <= 2);
        // 一大圈：宿主整片都不给，拆开以后照样找得到，跳过几块说得出来。
        // A wide circle: the host refuses the whole, and column by column still finds them and
        // says how many were skipped.
        let wide = island.entities_near(at, 250., Some("cow"))?;
        assert!(
            kinds(&wide).contains(&cow.handle()) && wide.skipped > 0,
            "{}",
            wide.skipped
        );
        assert!(island.entities_near(at, 300., None).is_err());
        assert!(cow.hurt(1., "generic", Some(player))? > 0.);
        cow.push(Vec3::UP * 0.3)?;
        cow.set_name(Some(text("老牛").gold()))?;
        let uuid = cow.info()?.uuid;
        assert_eq!(
            island.entity_here(uuid).map(Entity::handle),
            Some(cow.handle())
        );
        player
            .server()
            .with_entity(uuid)
            .run(|_: &Self, cow: Entity| cow.remove())?;
        pig.remove()?;
        player.send("附近没问题")
    }
    /// 一组任务一次撤掉，流程也在里面。 / A group withdrawn at once, flows included.
    fn round(&self, player: Player) -> Result {
        let group = TaskGroup::new();
        std::mem::replace(&mut *self.round.lock().unwrap(), group.clone()).cancel();
        let (server, me) = (player.server(), player.id());
        server
            .with(me)
            .group(&group)
            .every(5, |_: &Self, player: Player| player.send("滴"))?;
        server
            .with(me)
            .after(12)
            .group(&group)
            .run(|_: &Self, player: Player| player.send("开门"))?;
        server
            .with(me)
            .group(&group)
            .flow(|_: Me<Self>, cx: Flow| async move {
                cx.sleep(12).await?;
                cx.player()?.send("流程")
            })?;
        Ok(())
    }
    fn stop(&self, call: Call) -> Result {
        let group = self.round.lock().unwrap().clone();
        group.cancel();
        // 撤过的组不收新的。 / A cancelled group takes nothing new.
        let late = call.server().global().group(&group);
        late.run(|_: &Self, server: Server| server.broadcast("不该出现"))?;
        call.reply("停了")
    }
    /// 等人喊，最多等两秒。 / Waits for the call, two seconds at most.
    fn wait(&self, player: Player) -> Result {
        player.flow(|me: Me<Self>, cx: Flow| async move {
            let woken = cx.wait(&me.ready, 40).await?;
            cx.player()?.send(if woken { "听到了" } else { "没等到" })
        })?;
        Ok(())
    }
    /// 名单里有不在的人，跳过。 / Someone on the list is away and gets skipped.
    fn party(&self, call: Call) -> Result {
        let away = PlayerId::from(abi::Uuid { high: 1, low: 1 });
        let mut ids: Vec<_> = call
            .server()
            .online()?
            .into_iter()
            .map(Player::id)
            .collect();
        ids.push(away);
        let sent = call
            .server()
            .players(ids)
            .each(|_: &Self, player: Player| player.send(format!("请柬 {}", player.name())))?;
        call.reply(format!("发了 {sent} 份"))
    }
    fn ban(&self, call: Call, who: PlayerId, time: Span) -> Result {
        let name = call.server().name_of(who).unwrap_or_default();
        let online = call.server().player(who).is_some();
        let left = call.server().span(time, None).plain();
        call.reply(format!("{name} {online} {time} {left}"))
    }
    fn count(&self, player: Player) -> Result {
        let hits = self.hits.edit(player.island(), |hits| {
            *hits += 1;
            Ok(*hits)
        })?;
        player.send(format!("本岛第 {hits} 次"))
    }
    /// 手里没有岛的约束，两座岛上的人一起动。 / Touches players of two islands together.
    fn everyone(&self, world: World, call: Call) -> Result {
        let mut names = Vec::new();
        for seat in world.online()? {
            let player = world.player_here(seat.id()).context("整个世界里都够得着")?;
            player.set_food(7, 0.)?;
            names.push(player.name());
        }
        names.sort();
        call.reply(names.join(" "))
    }
    fn vault(&self, player: Player) -> Result {
        Menu::chest("寄存", 1)
            .put(0, input())
            .put(
                8,
                button(
                    Icon::new("lever").name("看看"),
                    |_: &Self, press: Press| {
                        let seen = press.item(0)?.map(|item| item.count()).transpose()?;
                        press.player.send(format!("里面 {seen:?}"))
                    },
                ),
            )
            .on_close(|_: &Self, closed: bamboo_plugin::kit::Closed| {
                let Some(item) = closed.take(0)? else {
                    return closed.player.send("没放东西");
                };
                // 单数不收，全还给他。 / Odd numbers are refused and go back.
                if item.count()? % 2 == 1 {
                    return Err(Error::say("要双数"));
                }
                closed.player.send(format!("收下 {}", item.count()?))
            })
            .open(player)
    }
}
impl Plugin for Lab {
    fn load(app: &mut App<Self>) -> Result<Self> {
        reach::<PlayerJoin>(app);
        reach::<PlayerQuit>(app);
        reach::<PlayerChat>(app);
        reach::<PlayerDeath>(app);
        reach::<PlayerHurt>(app);
        reach::<EntityHurt>(app);
        reach::<EntitySpawn>(app);
        reach::<EntityDrops>(app);
        reach::<EntityDeath>(app);
        reach::<WindowClick>(app);
        reach::<WindowClose>(app);
        reach::<PreLogin>(app);
        reach::<BlockBreak>(app);
        reach::<ChunkDelivered>(app);
        reach::<Announcement>(app);
        app.on(|_: &Self, e: On<PlayerChat>| match e.text() {
            "shout" => e.replace(text("喊！").red()),
            _ => Ok(()),
        });
        // 猪掉三个金锭。 / Pigs drop three gold ingots.
        app.on(|_: &Self, e: On<EntityDrops>| {
            // 人死时留着东西，也来一次，是空的。 / A dying player who keeps items sends an empty one.
            if e.items()?.is_empty() {
                return Ok(());
            }
            let gold = e.server().item("gold_ingot", 3)?;
            e.set_items(&[gold])?;
            e.set_amount(0)
        });
        app.on(|_: &Self, e: On<PlayerDeath>| {
            e.set_outcome(
                bamboo_plugin::kit::DeathOutcome::default()
                    .keep_items()
                    .respawn_now(),
            )
        });
        app.on(|_: &Self, e: On<PlayerHurt>| {
            assert!(e.damage()? > 0.);
            e.set_damage(1.)
        });
        let messages = [
            ("zh_cn", &[("lab.about", "实验")][..]),
            (
                "en_us",
                &[("lab.about", "Lab"), ("lab.hi", "Hello <b>{name}</b>")][..],
            ),
        ];
        app.phrases(Messages::fixed(messages)?)?;
        app.command(
            cmd("lab")
                .about("lab.about")
                .sub(cmd("items").about("lab.about").run(Self::items))
                .sub(cmd("blocks").run(Self::blocks))
                .sub(cmd("near").run(Self::near))
                .sub(cmd("round").run(Self::round))
                .sub(cmd("stop").run(Self::stop))
                .sub(cmd("wait").run(Self::wait))
                .sub(cmd("raise").run(|me: &Self, _: Call| me.ready.raise()))
                .sub(cmd("lower").run(|me: &Self, _: Call| me.ready.lower()))
                .sub(cmd("party").run(Self::party))
                .sub(
                    cmd("ban")
                        .arg(arg::anyone("who"))
                        .arg(arg::duration("time").or(Span::FOREVER))
                        .run(Self::ban),
                )
                .sub(cmd("count").run(Self::count))
                .sub(cmd("vault").run(Self::vault))
                .sub(cmd("sticks").arg(arg::int("count")).run(
                    |_: &Self, player: Player, count: i32| {
                        player
                            .items()
                            .set_slot(0, Some(player.server().item("stick", count)?))
                    },
                ))
                .sub(cmd("hi").run(|_: &Self, call: Call| {
                    call.tell("lab.hi", &[("name", call.name().into())])
                }))
                .sub(cmd("pages").arg(arg::int("page").or(1)).run(
                    |_: &Self, call: Call, page: i32| {
                        call.pages("/lab pages", page, 3, (1..=7).map(|n| format!("第 {n} 行")))
                    },
                ))
                .sub(cmd("warp").arg(arg::word("name")).run(
                    |me: &Self, player: Player, name: String| {
                        let at = player.location()?.block();
                        let count = me.warps.edit(|warps| {
                            if name == "bad" {
                                warps.0.clear();
                                return Err(Error::say("不许"));
                            }
                            warps.0.insert(name, abi_pos::Spot { x: at.x, z: at.z });
                            Ok(warps.0.len())
                        })?;
                        assert_eq!(count, me.warps.read().0.len());
                        player.send(format!("{count} 个传送点"))
                    },
                ))
                .sub(cmd("hurt").run(|_: &Self, player: Player| {
                    // 测试里进服是创造模式。 / Test players join in creative.
                    player.set_game_mode(0)?;
                    player.hurt(9., "generic", None)?;
                    player.send(format!("还剩 {}", player.health()?))
                }))
                .sub(cmd("die").run(|_: &Self, player: Player| {
                    player.give(player.server().item("stick", 5)?)?;
                    player.set_health(0.)?;
                    player.after(3, |_: &Self, player| {
                        let stick = player.server().item("stick", 1)?;
                        player.send(format!("还有 {} 根", player.items().count(stick)?))
                    })?;
                    Ok(())
                }))
                .sub(cmd("butcher").run(|_: &Self, player: Player| {
                    let (island, at) = (player.island(), player.location()?.plus([4., 0., 0.]));
                    let cow = island.spawn("cow", at)?;
                    player.server().api().set_entity_health(cow.handle(), 1.)?;
                    cow.hurt(100., "player_attack", Some(player))?;
                    player.server().at(WORLD, at.chunk()).after(3).run(
                        move |_: &Self, island: Island| {
                            let drops = island.entities_near(at, 4., Some("item"))?;
                            island.broadcast(format!("掉了 {} 堆", drops.len()))
                        },
                    )?;
                    Ok(())
                })),
        );
        app.command(cmd("feedall").whole_world().run(Self::everyone));
        let ruby = Icon::new("diamond").name("红宝石").line("很红").glint();
        Ok(Self {
            ruby: app.item("ruby", ruby),
            warps: app.saved("warps")?,
            hits: app.island_state_merged(|kept: u32, dropped| kept + dropped),
            round: Mutex::default(),
            ready: Signal::new(),
        })
    }
}
plugin!(Lab, static_when = test);

static ONE_WORLD: Mutex<()> = Mutex::new(());
struct Stage {
    world: Test,
    _guard: MutexGuard<'static, ()>,
}
fn stage(mode: Mode, dir: &Path) -> Stage {
    let guard = ONE_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let mut builder = Test::builder().mode(mode);
    unsafe { builder.register("lab", dir, bamboo_plugin_v1) };
    Stage {
        world: builder.build().unwrap(),
        _guard: guard,
    }
}
impl Stage {
    fn lines(&mut self, player: Fake) -> Vec<String> {
        let output = self.world.take_output(player);
        let lines = output.iter().filter_map(|message| match message {
            Output::SystemMessage { text, .. } => Some(
                text.literal()
                    .filter(|line| !line.is_empty())
                    .map_or_else(|| text.json(), str::to_owned),
            )
            // 拿到东西会顺带得进度。 / Getting items earns advancements along the way.
            .filter(|line| !line.contains("chat.type.advancement")),
            _ => None,
        });
        lines.collect()
    }
    /// 聊天走后台线程，不一定下一刻就到。 / Chat goes through a background thread and may take a while.
    fn next_line(&mut self, player: Fake) -> String {
        for _ in 0..200 {
            self.world.tick(1);
            if let Some(line) = self.lines(player).into_iter().next() {
                return line;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("nothing arrived")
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
fn items_blocks_and_who_is_nearby() {
    for mode in MODES {
        let dir = tempfile::tempdir().unwrap();
        let mut stage = stage(mode, dir.path());
        let ari = stage.world.join("Ari").unwrap();
        stage.world.join("Sam").unwrap();
        assert_eq!(stage.run(ari, "/lab items", 3), ["物品没问题"], "{mode:?}");
        assert_eq!(stage.run(ari, "/lab blocks", 3), ["方块没问题"], "{mode:?}");
        assert_eq!(stage.run(ari, "/lab near", 3), ["附近没问题"], "{mode:?}");
    }
}

#[test]
fn events_can_be_edited() {
    for mode in MODES {
        let dir = tempfile::tempdir().unwrap();
        let mut stage = stage(mode, dir.path());
        let ari = stage.world.join("Ari").unwrap();
        stage.world.take_output(ari);
        assert!(stage.world.chat(ari, "shout"));
        assert!(stage.next_line(ari).contains("喊！"));
        // 刚进服有几秒不受伤，从区块到齐算起，要等多久不一定。
        // Nobody is hurt in the first seconds after the chunks arrive, however long those take.
        // 隔二十刻问一次，不然会被当成刷屏踢掉。 / Asking faster than this would be kicked as spam.
        let hurt = (0..20)
            .map(|_| stage.run(ari, "/lab hurt", 20))
            .find(|lines| lines[0] == "还剩 19");
        assert!(hurt.is_some(), "{mode:?}");
        assert_eq!(stage.run(ari, "/lab butcher", 6), ["掉了 1 堆"], "{mode:?}");
        // 死了东西还在，也不用点重生。 / The items stay and nobody clicks to respawn.
        let lines = stage.run(ari, "/lab die", 8);
        assert!(lines.contains(&"还有 5 根".to_owned()), "{lines:?}");
    }
}

#[test]
fn groups_signals_and_parties() {
    for mode in MODES {
        let dir = tempfile::tempdir().unwrap();
        let mut stage = stage(mode, dir.path());
        let ari = stage.world.join("Ari").unwrap();
        let sam = stage.world.join("Sam").unwrap();
        let lines = stage.run(ari, "/lab round", 16);
        let count = |lines: &[String], what: &str| lines.iter().filter(|l| *l == what).count();
        assert!(count(&lines, "滴") >= 2, "{lines:?}");
        assert_eq!(
            (count(&lines, "开门"), count(&lines, "流程")),
            (1, 1),
            "{lines:?}"
        );
        // 撤的时候三样都还在路上，之后一样都不来。
        // All three are on their way when withdrawn, and none of them arrives.
        stage.run(ari, "/lab round", 3);
        assert_eq!(stage.run(ari, "/lab stop", 40), ["停了"], "{mode:?}");
        // 别人喊一声，等着的就醒；没人喊就到时间。
        // A call from someone else wakes the wait; without one the time runs out.
        assert!(stage.run(ari, "/lab wait", 10).is_empty());
        stage.run(sam, "/lab raise", 4);
        assert_eq!(stage.lines(ari), ["听到了"], "{mode:?}");
        assert_eq!(stage.run(ari, "/lab wait", 4), ["听到了"], "举着就不用等");
        stage.run(sam, "/lab lower", 2);
        assert!(stage.run(ari, "/lab wait", 30).is_empty());
        stage.world.tick(20);
        assert_eq!(stage.lines(ari), ["没等到"]);
        stage.world.take_output(sam);
        let lines = stage.run(ari, "/lab party", 4);
        assert!(lines.contains(&"发了 2 份".to_owned()) && lines.contains(&"请柬 Ari".to_owned()));
        assert_eq!(stage.lines(sam), ["请柬 Sam"]);
        assert_eq!(stage.run(ari, "/feedall", 4), ["Ari Sam"], "{mode:?}");
    }
}

#[test]
fn arguments_phrases_and_pages() {
    let dir = tempfile::tempdir().unwrap();
    let mut stage = stage(Mode::ParallelIslands(2), dir.path());
    let ari = stage.world.join("Ari").unwrap();
    let sam = stage.world.join("Sam").unwrap();
    assert_eq!(
        stage.run(ari, "/lab ban sam 1d12h", 3),
        ["Sam true 1d12h 1 天 12 小时"]
    );
    // 走了的人也认得。 / Someone who left is still known.
    assert!(stage.world.leave(sam));
    stage.world.tick(3);
    assert_eq!(stage.run(ari, "/lab ban Sam", 3), ["Sam false perm 永久"]);
    let lines = stage.run(ari, "/lab ban Nobody 1d", 3);
    assert_eq!(lines, ["Nobody called Nobody has been here."]);
    let lines = stage.run(ari, "/lab ban Sam soon", 3);
    assert!(
        lines[0].starts_with("\"soon\" is not a length of time"),
        "{lines:?}"
    );
    assert!(stage.run(ari, "/lab hi", 3)[0].contains("Ari"));
    // 说明写的是文案的键，按他的语言显示。 / The help line is a phrase key, shown in their language.
    let help = stage.run(ari, "/lab", 3).join("\n");
    assert!(
        help.contains("Lab") && !help.contains("lab.about"),
        "{help}"
    );
    let page = stage.run(ari, "/lab pages 2", 3).join("\n");
    for part in [
        "第 4 行",
        "第 6 行",
        "Page 2 of 3",
        "/lab pages 1",
        "/lab pages 3",
    ] {
        assert!(page.contains(part), "{part}: {page}");
    }
    assert!(!page.contains("第 7 行") && !page.contains("第 3 行"));
    assert_eq!(
        stage.run(ari, "/lab pages 9", 3),
        ["There are only 3 pages."]
    );
}

#[test]
fn each_island_counts_for_itself() {
    let dir = tempfile::tempdir().unwrap();
    let mut stage = stage(Mode::ParallelIslands(2), dir.path());
    let ari = stage.world.join("Ari").unwrap();
    let sam = stage.world.join("Sam").unwrap();
    assert_eq!(stage.run(ari, "/lab count", 3), ["本岛第 1 次"]);
    assert_eq!(stage.run(ari, "/lab count", 3), ["本岛第 2 次"]);
    assert_eq!(stage.run(sam, "/lab count", 3), ["本岛第 1 次"]);
}

#[test]
fn saved_data_reaches_the_disk_while_running_and_is_never_lost_to_a_bad_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("warps.json");
    let read = || -> BTreeMap<String, serde_json::Value> {
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap()
    };
    {
        let mut stage = stage(Mode::ParallelIslands(2), dir.path());
        let ari = stage.world.join("Ari").unwrap();
        assert_eq!(stage.run(ari, "/lab warp a", 3), ["1 个传送点"]);
        assert_eq!(stage.run(ari, "/lab warp b", 3), ["2 个传送点"]);
        assert!(!file.exists(), "攒一会儿再写");
        // 服还开着就已经在盘上了，崩了也只丢一秒。
        // On disk while the server still runs, so a crash loses a second at most.
        for _ in 0..200 {
            stage.world.tick(1);
            if file.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(read().len(), 2);
        // 闭包返回错误就当没改过。 / An error from the closure changes nothing.
        assert_eq!(stage.run(ari, "/lab warp bad", 3), ["不许"]);
        // 关服前刚改的也写完。 / Changes right before the stop are written too.
        assert_eq!(stage.run(ari, "/lab warp c", 1), ["3 个传送点"]);
    }
    assert_eq!(read().len(), 3);
    assert!(!dir.path().join("warps.json.partial").exists());
    // 坏文件：插件装不上，文件原样留着。 / A bad file: the plugin does not load and it stays.
    let _guard = ONE_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::write(&file, "{\"a\":").unwrap();
    let mut builder = Test::builder();
    unsafe { builder.register("lab", dir.path(), bamboo_plugin_v1) };
    assert!(builder.build().is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"{\"a\":");
}

#[test]
fn a_menu_slot_keeps_or_returns_what_the_player_put_in() {
    for mode in MODES {
        let dir = tempfile::tempdir().unwrap();
        let mut stage = stage(mode, dir.path());
        let ari = stage.world.join("Ari").unwrap();
        for (count, seen, said, left) in [
            (6, "里面 Some(6)", "收下 6", 0),
            (5, "里面 Some(5)", "要双数", 5),
        ] {
            stage.run(ari, &format!("/lab sticks {count}"), 2);
            stage.run(ari, "/lab vault", 0);
            stage.world.tick(3);
            let output = stage.world.take_output(ari);
            let open = output.iter().rev().find_map(|p| match p {
                Output::MenuContent {
                    container, state, ..
                } => Some((*container, *state)),
                _ => None,
            });
            let (container, state) = open.unwrap_or_else(|| panic!("{output:?}"));
            // 快捷栏第一格在窗口里是 9 + 27。 / The first hotbar slot is 9 + 27 in this window.
            for slot in [36, 0, 8] {
                let pick = ContainerInput::Pickup;
                assert!(stage.world.click_slot(ari, container, state, slot, 0, pick));
                stage.world.tick(2);
            }
            assert_eq!(stage.lines(ari), [seen], "{mode:?}");
            assert!(stage.world.close_menu(ari, container));
            stage.world.tick(3);
            assert_eq!(stage.lines(ari), [said], "{mode:?}");
            let sticks = (0..36).filter_map(|slot| stage.world.inventory_slot(ari, slot));
            assert_eq!(sticks.map(|item| item.count).sum::<i32>(), left, "{mode:?}");
        }
        // 直接关掉也来一次。 / Closing without anything still tells.
        stage.run(ari, "/lab vault", 3);
        let away = stage.world.leave(ari);
        stage.world.tick(3);
        assert!(away);
    }
}

#[test]
fn unprovided_functions_say_so() {
    // 还没接上的原样交给作者，不假装做成了。
    // What the server does not provide is told as it is, never as done.
    let error = Error::from(Status::UNAVAILABLE);
    assert!(error.to_string().contains("does not provide it yet"));
}
