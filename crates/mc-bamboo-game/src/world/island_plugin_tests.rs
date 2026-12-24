//! 装着插件时，选实体的命令也和把全部岛拼成一个一样（岛的实施计划 4.5.1 第 7 节）。两份世界各装
//! 一个什么事件都听的插件，每一步比较它收到的每个事件：内容和先后、算在哪个岛的槽和随机游标上、
//! 回调里看得到什么；它否掉的、广播的和排下的事都落在世界和玩家收到的字节里，由对照本身比。
//!
//! With a plugin installed, commands that select entities still equal a full join (island plan
//! 4.5.1, section 7). Each world gets a plugin listening to everything, and every step compares
//! the events it receives: contents and order, the island whose slots and random cursor they
//! count on, and what the callback can see. What it vetoes, broadcasts and schedules lands in
//! the world and in the bytes players receive, which the comparison covers anyway.

use std::{
    cell::RefCell,
    path::Path,
    sync::{Arc, LazyLock, Mutex},
};

use bamboo_plugin::{Api, Event, EventData, IslandLocal, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::{FIRST_ENTITY_ID, hooks};
use mc_bamboo_world::director::HOME_REGION;

use super::{
    island_borrow_tests::{DEEP, Setting, Side, Step, compare, perform, pool_for, spot},
    island_split_tests::{centers_for, with_stack},
    island_wide_tests::{for_seed, off_the_ground, share_out, shuffled, with_nether},
};
use crate::{island::BorrowBreak, plugin::Session};

thread_local! {
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// 这个岛收到过几个事件。 / How many events this island has received.
const SEEN: IslandLocal<u64> = IslandLocal::new(0);

struct Recorder(Api);

impl Plugin for Recorder {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        for kind in abi::PLAYER_JOIN..abi::EVENT_COUNT as u16 {
            registrar.event(kind, abi::NORMAL, false, 0)?;
        }
        registrar.command("probe", 0, 0)?;
        Ok(Self(registrar.api()))
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }

    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let api = self.0;
        let seen = SEEN.get(api);
        if let Ok(count) = seen {
            SEEN.set(api, &(count + 1))?;
        }
        let player = api.player(event.player);
        let below = player.map(|player| {
            let pos = abi::BlockPos {
                x: player.x.floor() as i32,
                y: player.y.floor() as i32 - 1,
                z: player.z.floor() as i32,
            };
            api.read_block(player.dimension, pos)
        });
        let index = record(format!(
            "{:?} seen {seen:?} random {:?} tick {:?} player {player:?} below {below:?}",
            event.data,
            api.island_random(),
            api.game_tick(),
        ));
        // 输入照常放行，不然命令自己就没了。 / Input passes, or the command itself is gone.
        let input = matches!(
            event.data,
            EventData::Command(_) | EventData::ConsoleCommand(_)
        );
        if index.is_multiple_of(4) && !input {
            event.set_cancelled(true);
        }
        if index.is_multiple_of(3) {
            api.message(0, &format!("event {index}"))?;
        }
        if index.is_multiple_of(16) {
            api.run_global(1, index as u64)?;
        }
        Ok(())
    }

    /// `probe x y z …`：这几格的方块（三个维度都问）和世界里最早的几十个实体，各看得到哪些。
    /// `probe x y z ...`: which of these blocks, in every dimension, and of the world's first
    /// few dozen entities can be seen.
    fn on_command(&self, sender: abi::Handle, args: &str, _: u64) -> Result<(), Status> {
        let api = self.0;
        let numbers: Vec<i32> = args.split(' ').filter_map(|n| n.parse().ok()).collect();
        let cells = numbers
            .as_chunks()
            .0
            .iter()
            .flat_map(|&[x, y, z]| (0..3).map(move |dim| (dim, abi::BlockPos { x, y, z })));
        let blocks: Vec<_> = cells.map(|(dim, pos)| api.read_block(dim, pos)).collect();
        let seen: Vec<i32> = (FIRST_ENTITY_ID..FIRST_ENTITY_ID + 48)
            .filter(|&id| api.entity_by_id(id).is_ok())
            .collect();
        record(format!(
            "probe {:?} {blocks:?} {seen:?} {:?}",
            api.player(sender),
            api.island_random()
        ));
        api.message(0, "probed")
    }

    fn on_task(&self, _: abi::Handle, user: u64) -> Result<(), Status> {
        record(format!("task {user}"));
        Ok(())
    }
}

/// 记一行（去掉里面的内存地址），返回这一步里是第几行。
/// Note one line without the addresses in it; returns its number within the step.
fn record(line: String) -> usize {
    let mut parts = line.split("0x");
    let mut kept = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        kept.push_str(part.trim_start_matches(|c: char| c.is_ascii_hexdigit()));
    }
    LOG.with_borrow_mut(|log| {
        log.push(kept);
        log.len()
    })
}

/// 取走这条线程上记下的事件。 / Take the events noted on this thread.
pub(super) fn take_events() -> Vec<String> {
    LOG.take()
}

type Entry = extern "C" fn() -> *const abi::PluginDescriptor;

/// 一个入口同时只装得进一个世界：每条线程要两个。
/// An entry serves one world at a time: every thread needs two.
macro_rules! entries {
    ($($entry:ident)*) => {
        $(mod $entry {
            bamboo_plugin::export_plugin!(super::Recorder, static_when = test);
        })*
        static FREE: LazyLock<Mutex<Vec<Entry>>> =
            LazyLock::new(|| Mutex::new(vec![$($entry::bamboo_plugin_v1),*]));
    };
}
entries!(e0 e1 e2 e3 e4 e5 e6 e7 e8 e9 e10 e11 e12 e13 e14 e15 e16 e17 e18 e19 e20 e21 e22 e23);

/// 装在一份世界上的记录插件，丢掉时停用、交还入口。
/// The recorder installed in one world; dropping it disables it and gives the entry back.
pub(super) struct Installed {
    session: Arc<Session>,
    entry: Entry,
}

impl Installed {
    pub(super) fn new(side: &mut Side) -> Self {
        let world = &mut side.scene.server.world;
        if let Some(session) = world.plugins.take() {
            session.hooks.disable();
            world.master.global.plugin_timers = Default::default();
        }
        let entry = FREE.lock().unwrap().pop().expect("入口够每条线程用");
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe {
            loader
                .register("recorder", Path::new("."), entry())
                .expect("描述符是好的");
        }
        world.install_plugins(loader.freeze().expect("都登记得上"), true);
        let session = world.plugins.clone().expect("刚装上");
        Self { session, entry }
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        self.session.hooks.disable();
        FREE.lock().unwrap().push(self.entry);
    }
}

const RECORDED: Setting = Setting {
    recorder: true,
    ..Setting::COWS
};

/// 逐条命令逐形态（`pool_for`）、逐类、跨维度、各岛时钟不同和打散了重排的几串，两份世界都装着
/// 记录插件。把东西放到没加载的地方的步骤除外：那里的实体出的事，全部拼成一个时算发起人的岛的，
/// 按需时算动手的那个岛的，和那个岛自己一刻里一样。
///
/// Every command shape (`pool_for`), every class, across dimensions, on skewed clocks and
/// shuffled, with the recorder installed in both worlds. Steps putting something where nothing
/// is loaded are left out: what happens to an entity there counts on the sender's island when
/// every island is joined, and on demand on the island acted on, as in that island's own tick.
#[test]
fn a_plugin_sees_what_a_full_join_shows_it() {
    with_stack(|| {
        let classes = |seed, setting| {
            let centers = centers_for(seed);
            for_seed(seed).into_iter().map(move |(_, mut steps)| {
                steps.retain(|step| !off_the_ground(&centers, step));
                (seed, steps, setting)
            })
        };
        let mut jobs: Vec<(u64, Vec<Step>, Setting)> = Vec::new();
        for seed in 51..54 {
            jobs.extend(classes(seed, RECORDED));
            let centers = centers_for(seed);
            let mut shapes = pool_for(seed);
            shapes.retain(|steps| !steps.iter().any(|step| off_the_ground(&centers, step)));
            jobs.extend(shapes.into_iter().map(|steps| (seed, steps, RECORDED)));
        }
        let skewed = Setting {
            skewed: true,
            ..RECORDED
        };
        jobs.extend(classes(51, skewed));
        let nether = Setting {
            nether: true,
            ..RECORDED
        };
        let below = with_nether().into_iter();
        jobs.extend(below.map(|(seed, steps)| (seed, steps, nether)));
        let mixed = shuffled(0x5eed_b077_0002, 60).into_iter();
        jobs.extend(mixed.map(|(seed, steps)| (seed, steps, RECORDED)));
        share_out(jobs, |(seed, steps, setting)| {
            compare(*seed, steps, BorrowBreak::None, *setting);
        });
    });
}

/// 插件的命令接在链尾、以别的岛上的实体执行时，回调照样只看得到发起人的岛；到了发起人以外的
/// 维度，看得到那里的每一个岛。
///
/// When a plugin's command ends a chain run as an entity on another island, its callback still
/// sees the sender's island only; in a dimension other than the sender's it sees every island.
#[test]
fn a_plugin_command_ending_a_chain_matches_a_full_join() {
    with_stack(|| {
        let centers = centers_for(51);
        let mut grounds: Vec<String> = (0..3).map(|g| spot(&centers, g, 3, -1, 3)).collect();
        grounds.push("8 0 8".to_owned());
        let probe = format!("probe {}", grounds.join(" "));
        let console = |line: String| Step::Console(line);
        let steps = [
            console(probe.clone()),
            console(format!("execute as @e[type=cow] at @s run {probe}")),
            console(format!("execute as @e[type=cow] run return run {probe}")),
            Step::Player(1, format!("execute as @e[type=cow] at @s run {probe}")),
            console("execute in minecraft:the_nether run summon minecraft:pig 9 100 9".to_owned()),
            console(format!("execute in minecraft:the_nether run {probe}")),
            console(format!("execute as @e[type=pig] at @s run {probe}")),
            Step::Player(DEEP, probe.clone()),
            Step::Player(DEEP, format!("execute as @e[type=cow] run {probe}")),
            Step::Player(DEEP, format!("execute as @e[type=cow] at @s run {probe}")),
            Step::Player(DEEP, format!("execute in minecraft:overworld run {probe}")),
            Step::Tick(vec![
                format!("execute as @e[type=cow,limit=2] run {probe}"),
                "execute as @e[type=cow] at @s run setblock ~ ~3 ~ minecraft:glass".to_owned(),
                format!("execute as @a run {probe}"),
                "kill @e[type=cow]".to_owned(),
            ]),
        ];
        let nether = Setting {
            nether: true,
            ..RECORDED
        };
        compare(51, &steps, BorrowBreak::None, nether);
    });
}

/// 只有玩家脚下的岛有插件听效果事件、发起人的岛没有时，`/effect` 照样站到那个岛上，事件一条不少。
///
/// When a plugin listens to effect events on the island below a player but not on the sender's,
/// `/effect` still stands there and no event is lost.
#[test]
fn an_effect_is_heard_on_the_island_below_its_player() {
    with_stack(|| {
        let mut side = Side::new(51, false);
        let _recorder = Installed::new(&mut side);
        let mut listening = 0;
        for island in side.scene.server.world.islands.iter_mut() {
            if island.id == HOME_REGION {
                island.region.entities.hooks.mask &= !hooks::POTION;
            } else {
                listening += island.region.players.len();
            }
        }
        assert!(listening > 1, "别的岛上要有人");
        take_events();
        let line = "effect give @a minecraft:speed 5".to_owned();
        perform(&mut side, &Step::Console(line));
        side.scene.server.tick();
        let events = take_events();
        let heard = events
            .iter()
            .filter(|event| event.starts_with("EntityPotionEffect"))
            .count();
        assert_eq!(heard, listening, "{events:#?}");
    });
}

/// 改坏确认：戴上帽子的岛的钩子没接到家的桥上，回调广播的那句话就晚到。
/// Break-it check: with the hooks of the island wearing the hat left alone, what a callback
/// broadcasts arrives late.
#[test]
fn unconnected_hooks_are_caught() {
    with_stack(|| {
        let steps = [Step::Console("kill @e[type=cow]".to_owned())];
        compare(51, &steps, BorrowBreak::None, RECORDED);
        let caught = std::panic::catch_unwind(|| {
            compare(51, &steps, BorrowBreak::MissHooks, RECORDED);
        });
        assert!(caught.is_err(), "钩子没接上，对照没有发现");
    });
}
