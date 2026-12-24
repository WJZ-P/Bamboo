//! 装着插件的多岛世界：命令逐岛执行、进度回岛再判、公告攒着发，和插件的事件、改写、取消放在一起。
//!
//! Several islands with plugins: commands acting island by island, advancements judged back home and
//! announcements sent at hand-back, together with what plugins hear, rewrite and cancel.

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Mutex, MutexGuard},
};

use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_data::packets::play::clientbound;

use super::{
    island_crossing_tests::first_of,
    island_hybrid_tests::console,
    island_split_tests::{region_of_player, with_stack},
    island_trigger_tests::{From, LINES, Stage},
    tests::{D6TempDir, Harness, frames_with_id},
};

static HEARD: [Mutex<Vec<String>>; 2] = [const { Mutex::new(Vec::new()) }; 2];
/// 公告怎么办：0 原样，1 改成别的话，2 取消。 / Announcements: 0 as is, 1 rewritten, 2 cancelled.
static ANSWER: Mutex<u8> = Mutex::new(0);

/// 导出的插件一个进程只有一份。 / An exported plugin has one instance per process.
fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(|error| error.into_inner())
}

/// 记下一次一回的事：谁、什么事。 / Notes what happens once each: who and what.
struct Listener<const SIDE: usize>(Api);

impl<const SIDE: usize> Plugin for Listener<SIDE> {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in abi::PLAYER_JOIN..abi::EVENT_COUNT as u16 {
            reg.event(kind, abi::NORMAL, false, 0)?;
        }
        reg.command("veil", 0, 0)?;
        Ok(Self(reg.api()))
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let line = match event.data {
            EventData::Announcement {
                kind, text, killer, ..
            } => {
                match *ANSWER.lock().unwrap() {
                    1 => self.0.set_event_text(r#"{"text":"rewritten"}"#)?,
                    2 => {
                        event.set_cancelled(true);
                    }
                    _ => {}
                }
                format!("announcement {kind} {killer} {text}")
            }
            EventData::MoveBlock(_) | EventData::MoveChunk(_) => return Ok(()),
            ref data => {
                let text = format!("{data:?}");
                let name = text.split(['(', ' ', '{']).next().unwrap_or_default();
                name.to_owned()
            }
        };
        let line = format!("{} {line}", event.player);
        HEARD[SIDE].lock().unwrap().push(line);
        Ok(())
    }

    fn on_command(&self, _: abi::Handle, args: &str, _: u64) -> Result<(), Status> {
        let who = args.parse().map_err(|_| Status::INVALID)?;
        self.0.set_hidden(who, abi::HIDE_BODY)
    }
}

mod first {
    bamboo_plugin::export_plugin!(super::Listener<0>, static_when = test);
}
mod second {
    bamboo_plugin::export_plugin!(super::Listener<1>, static_when = test);
}

fn install(h: &mut Harness, side: usize) {
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
        h.world.master.global.packs.commands = None;
    }
    let entry = [first::bamboo_plugin_v1, second::bamboo_plugin_v1][side];
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe { loader.register("mixed", Path::new("."), entry()) }.unwrap();
    h.world.install_plugins(loader.freeze().unwrap(), true);
    heard(side);
}

fn uninstall(h: &mut Harness) {
    if let Some(session) = &h.world.plugins {
        session.hooks.disable();
    }
}

fn heard(side: usize) -> BTreeMap<String, usize> {
    let lines = std::mem::take(&mut *HEARD[side].lock().unwrap());
    let mut count = BTreeMap::new();
    for line in lines {
        *count.entry(line).or_default() += 1;
    }
    count
}

/// 每条命令：几个岛上插件听到的事件，和只有一个岛时一样多，不多一次也不少一次；玩家得到的也一样。
/// Every line: with several islands the plugin hears each event as often as with one, never twice
/// nor lost, and players end up the same.
fn hears_the_same(threads: usize) {
    let _alone = alone();
    *ANSWER.lock().unwrap() = 1;
    let mut one = Stage::new(None);
    let mut several = Stage::new(Some(threads));
    install(&mut one.scene.server, 0);
    install(&mut several.scene.server, 1);
    let mut wrong = Vec::new();
    for (index, (line, _)) in LINES.iter().enumerate() {
        let line = line
            .replace("FAR", &one.names[2])
            .replace("OTHER", &one.names[1])
            .replace("NEAR", &one.names[0]);
        let mut seen = Vec::new();
        for (side, stage) in [&mut one, &mut several].into_iter().enumerate() {
            stage.clear();
            heard(side);
            let from = if index % 2 == 0 {
                From::Console
            } else {
                From::Group(index % 3)
            };
            for line in line.lines() {
                stage.send(&from, line);
            }
            stage.settle(if line.contains("the_nether") { 60 } else { 12 });
            seen.push((stage.states(), heard(side)));
        }
        let (many, single) = (seen.pop().unwrap(), seen.pop().unwrap());
        for (name, one) in &single.0 {
            let several = &many.0[name];
            if one != several {
                let (one, several) = (one.beyond(several), several.beyond(one));
                wrong.push(format!("{line}\n  {name}\n    {one}\n    {several}"));
            }
        }
        for line_heard in single.1.keys().chain(many.1.keys()) {
            let [one, several] = [&single.1, &many.1].map(|heard| heard.get(line_heard));
            // 触发了、还没回岛判就撤掉的，从来没做完过，不算进度事件。
            // What is revoked before being judged at home was never completed: no event.
            let revoked = line.contains("revoke") && line_heard.contains("Advancement");
            if one != several && !(revoked && several < one) {
                wrong.push(format!("{line}\n  {line_heard}: {one:?} {several:?}"));
            }
        }
    }
    uninstall(&mut one.scene.server);
    uninstall(&mut several.scene.server);
    assert!(wrong.is_empty(), "{threads} 条线程：\n{}", wrong.join("\n"));
}

#[test]
fn plugins_hear_commands_as_with_one_island() {
    with_stack(|| hears_the_same(0));
}

#[test]
fn plugins_hear_commands_as_with_one_island_under_the_hybrid_drive() {
    with_stack(|| hears_the_same(2));
}

/// 别的岛上的死亡、回岛再判的进度、触发了就断线的进度：插件各问一次，改过的话一人一条，取消了
/// 谁也看不到，原话不漏出去。
/// Deaths on other islands, advancements judged back home and those of someone who leaves at once:
/// plugins are asked once, everyone reads the rewritten words once, a cancelled one is read by
/// nobody, and the original never leaks.
#[test]
fn far_announcements_are_asked_about_once_and_read_as_rewritten() {
    with_stack(|| {
        let _alone = alone();
        for threads in [None, Some(0), Some(2)] {
            for answer in 0..3 {
                *ANSWER.lock().unwrap() = 1;
                let mut stage = Stage::new(threads);
                install(&mut stage.scene.server, 0);
                *ANSWER.lock().unwrap() = answer;
                let (near, far) = (stage.names[0].clone(), stage.names[2].clone());
                let leaver = first_of(&stage.scene, 2);
                for (what, line) in [
                    ("death", format!("kill {far}")),
                    ("death", format!("damage {near} 1000 cactus")),
                    ("advancement", format!("recipe give {far} minecraft:stick")),
                    ("leave", format!("recipe give {far} minecraft:stick")),
                ] {
                    stage.clear();
                    for (_, client) in &stage.scene.clients {
                        client.take_frames();
                    }
                    heard(0);
                    console(&stage.scene, &line);
                    if what == "leave" {
                        stage.scene.server.leave(&leaver);
                    }
                    let mut frames = BTreeMap::<_, Vec<_>>::new();
                    for _ in 0..12 {
                        stage.scene.server.tick();
                        for (_, client) in &stage.scene.clients {
                            let new = client.take_frames();
                            frames.entry(client.id).or_default().extend(new);
                        }
                    }
                    let case = format!("{threads:?} {answer} {line} {what}");
                    let asked: usize = heard(0)
                        .iter()
                        .filter(|(line, _)| line.contains("announcement"))
                        .map(|(_, count)| count)
                        .sum();
                    let said = 1 + usize::from(what == "leave");
                    assert_eq!(asked, said, "{case}");
                    for (id, frames) in frames {
                        if what == "leave" && id == leaver.id {
                            continue;
                        }
                        let chat = frames_with_id(&frames, clientbound::SYSTEM_CHAT);
                        let count = |text: &[u8]| {
                            let has = |body: &[u8]| body.windows(text.len()).any(|at| at == text);
                            chat.iter().filter(|frame| has(&frame.body)).count()
                        };
                        let rewritten = count(b"rewritten");
                        let original = count(b"death.attack")
                            + count(b"chat.type.advancement")
                            + count(b"player.left");
                        let wanted = [(0, said), (said, 0), (0, 0)][usize::from(answer)];
                        assert_eq!((rewritten, original), wanted, "{case} {id:?}");
                    }
                    for island in stage.scene.server.world.islands.parked_mut() {
                        for player in island.region.players.values_mut() {
                            player.dead = false;
                            player.health.health = 20.0;
                        }
                    }
                }
                uninstall(&mut stage.scene.server);
            }
        }
    });
}

/// 插件听公告时也一样：同一刻里晚进来的人读不到前面的死亡消息和进服消息。
/// With a plugin asked about announcements it stays so: someone joining later in the same tick does
/// not read the death and join messages before them.
#[test]
fn newcomers_do_not_read_earlier_rewritten_words() {
    with_stack(|| {
        let _alone = alone();
        *ANSWER.lock().unwrap() = 1;
        for threads in [None, Some(0), Some(2)] {
            let mut stage = Stage::new(threads);
            install(&mut stage.scene.server, 0);
            stage.heard.clear();
            console(&stage.scene, &format!("kill {}", stage.names[2]));
            let first = stage.scene.server.join("first");
            let second = stage.scene.server.join("second");
            stage.settle(12);
            let read = |client: &super::tests::Client| {
                frames_with_id(&client.take_frames(), clientbound::SYSTEM_CHAT).len()
            };
            assert_eq!((read(&first), read(&second)), (1, 0), "{threads:?}");
            let near = first_of(&stage.scene, 0);
            let heard = &stage.heard[&near.id];
            assert_eq!(heard[&clientbound::SYSTEM_CHAT], 3, "{threads:?}");
            uninstall(&mut stage.scene.server);
        }
    });
}

/// 控制台、别的岛上的人伤到隐身的人：他身边的人照样听不见他。
/// The console or someone on another island hurts a hidden player: those beside him still hear
/// nothing of him.
#[test]
fn a_far_hidden_player_makes_no_noise_when_commands_reach_him() {
    with_stack(|| {
        let _alone = alone();
        *ANSWER.lock().unwrap() = 0;
        for threads in [None, Some(0), Some(2)] {
            for hidden in [false, true] {
                let mut stage = Stage::new(threads);
                install(&mut stage.scene.server, 0);
                let ghost = first_of(&stage.scene, 2);
                let near = stage.scene.server.join_and_settle("bystander");
                let at = region_of_player(&mut stage.scene.server.world, ghost.id).players
                    [&ghost.id]
                    .position();
                stage.scene.server.move_to(&near, at.x + 1.0, at.z + 1.0);
                stage.scene.server.receive_all_chunks(&near);
                stage.settle(10);
                if hidden {
                    let who = crate::plugin::handle(ghost.id);
                    console(&stage.scene, &format!("veil {who}"));
                }
                stage.settle(4);
                let mut noises = [0; 2];
                for (noise, from) in noises.iter_mut().zip([From::Console, From::Group(0)]) {
                    stage.settle(25);
                    near.take_frames();
                    stage.send(&from, &format!("damage {} 1 cactus", stage.names[2]));
                    stage.settle(3);
                    let frames = near.take_frames();
                    *noise = [clientbound::SOUND, clientbound::SOUND_ENTITY]
                        .iter()
                        .map(|&kind| frames_with_id(&frames, kind).len())
                        .sum();
                }
                assert_eq!(
                    noises.map(|n| n > 0),
                    [!hidden; 2],
                    "{threads:?} {noises:?}"
                );
                uninstall(&mut stage.scene.server);
            }
        }
    });
}

/// 命令刚让别的岛上的人做完进度，同一刻就关服：等着回岛再判的进度和欠着的战利品都在存档里。
/// Someone on another island completes advancements by command and the server stops in the same
/// tick: the save has both what waited to be judged at home and the loot still owed.
#[test]
fn stopping_in_the_same_tick_keeps_far_advancements_and_their_loot() {
    with_stack(|| {
        let _alone = alone();
        *ANSWER.lock().unwrap() = 0;
        for (threads, plugins) in [(0, false), (2, false), (0, true)] {
            let dir = D6TempDir::new("mixed-stop");
            let harness = Harness::new_islands_hybrid_with_save(2, &dir.0, threads, 0, false);
            let mut stage = Stage::over(harness, true);
            if plugins {
                install(&mut stage.scene.server, 0);
            }
            stage.clear();
            let far = first_of(&stage.scene, 2);
            for recipe in ["stick", "bucket"] {
                let line = format!("recipe give {} minecraft:{recipe}", stage.names[2]);
                console(&stage.scene, &line);
            }
            let uuid = far.uuid;
            stage.scene.server.shut_down();
            let saved = std::fs::read_to_string(
                dir.0
                    .join("players/advancements")
                    .join(format!("{uuid}.json")),
            )
            .expect("存了进度");
            assert!(saved.contains("t:air_quiet") && saved.contains("t:here"));
            let states = stage.states();
            let far = &states[&{
                let world = &mut stage.scene.server.world;
                region_of_player(world, far.id).players[&far.id]
                    .name
                    .clone()
            }];
            let text = format!("{far:?}");
            for name in ["t:air_quiet", "t:here"] {
                assert!(text.contains(name), "{threads} {plugins} {name}：{text}");
            }
            let emerald = format!(", {}, 1)", mc_bamboo_data::items::EMERALD);
            assert!(text.contains(&emerald), "{threads} {plugins}：{text}");
            uninstall(&mut stage.scene.server);
        }
    });
}
