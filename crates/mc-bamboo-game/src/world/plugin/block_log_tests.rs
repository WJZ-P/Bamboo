//! `BlockChanges`：各种原因记得对不对，只记有人要的，红石缓存照样命中。
//! `BlockChanges`: causes are told right, only what is wanted is recorded, and the redstone cache
//! keeps hitting.
use super::{
    super::tests::{Client, Harness},
    *,
};
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::{
    BlockState,
    cache::RedstoneCache,
    entity::{Entity, EntityKind, PrimedTnt},
    state::FACING,
};
use mc_bamboo_core::{BlockPos, ChunkPos, Direction, Hand, Vec3};
use mc_bamboo_data::{blocks, registries::entity_type};
use mc_bamboo_protocol::packet::play::{GameMode, PlayerActionKind};
use std::{
    collections::BTreeSet,
    sync::{Mutex, MutexGuard, PoisonError, atomic::AtomicU32, atomic::Ordering::Relaxed},
};

static TURN: Mutex<()> = Mutex::new(());
/// 两个插件各要哪些，零就不登记。 / What the two plugins ask for; zero asks for nothing.
static CAUSES: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
static WAY: AtomicU32 = AtomicU32::new(PLAIN);
const PLAIN: u32 = 0;
/// 第二个只在区域里听，第一个不听。 / The second listens in regions only and the first not at all.
const SCOPED: u32 = 1;
/// 拦骨粉。这个会停掉红石缓存。 / Refuse bone meal, which does turn the redstone cache off.
const REFUSING: u32 = 2;
static SEEN: [Mutex<Vec<Vec<abi::BlockChange>>>; 2] =
    [Mutex::new(Vec::new()), Mutex::new(Vec::new())];

struct Ledger<const N: usize>(Api);

impl<const N: usize> Plugin for Ledger<N> {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command(["first", "second"][N], 0, 0)?;
        for bad in [0, 1, 1 << 12] {
            assert_eq!(reg.watch_blocks(bad), Err(Status::INVALID));
        }
        let causes = CAUSES[N].load(Relaxed);
        // 一位一位要，加在一起。 / Asked for bit by bit, which adds up.
        for cause in (1..12).filter(|cause| causes & 1 << cause != 0) {
            reg.watch_blocks(1 << cause)?;
        }
        let way = WAY.load(Relaxed);
        if way != SCOPED {
            reg.monitor(abi::BLOCK_CHANGES, false, 0)?;
        } else if N == 1 {
            reg.listen_in(abi::BLOCK_CHANGES, abi::MONITOR, false, 0)?;
        }
        if way == REFUSING {
            reg.event(abi::BLOCK_FERTILIZE, abi::NORMAL, false, 0)?;
        }
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        event.set_cancelled(true);
        Ok(())
    }
    fn on_monitor(&self, event: &Event<'_>, _: u64) -> Result<(), Status> {
        let EventData::BlockChanges(dim, changes) = event.data else {
            return Err(Status::INVALID);
        };
        assert_eq!((dim, event.player), (0, 0));
        assert!((1..=4096).contains(&changes.len()));
        SEEN[N].lock().unwrap().push(changes.to_vec());
        Ok(())
    }
    fn on_command(&self, _: u64, args: &str, _: u64) -> Result<(), Status> {
        let words: Vec<&str> = args.split_whitespace().collect();
        let [x, y, z, wide, high] = [1, 2, 3, 4, 5].map(|at| words[at].parse::<i32>().unwrap());
        let area = abi::Area {
            dimension: 0,
            min: abi::BlockPos { x, y, z },
            max: abi::BlockPos {
                x: x + wide,
                y: y + high,
                z: z + wide,
            },
        };
        match words[0] {
            "panic" => panic!("on purpose"),
            "region" => self
                .0
                .watch_region(area, abi::WATCH_LISTEN_ONLY, 0)
                .map(drop),
            "gold" => {
                let gold = self.0.parse_state("minecraft:gold_block")?;
                self.0
                    .fill_blocks(area, gold, &[], abi::EDIT_QUIET)
                    .map(drop)
            }
            // 正好九次，一次换一种。 / Exactly nine times, alternating.
            "flood" => {
                let [a, b] = ["stone", "gold_block"].map(|block| self.0.parse_state(block));
                for state in [a?, b?].into_iter().cycle().take(9) {
                    self.0.fill_blocks(area, state, &[], abi::EDIT_QUIET)?;
                }
                Ok(())
            }
            _ => Err(Status::INVALID),
        }
    }
}

mod first {
    type Plugin = super::Ledger<0>;
    bamboo_plugin::export_plugin!(Plugin, static_when = test);
}
mod second {
    type Plugin = super::Ledger<1>;
    bamboo_plugin::export_plugin!(Plugin, static_when = test);
}

const ALL: u32 = (1 << 12) - 2;
/// 超平坦的地面往上一格。 / One above the superflat ground.
const Y: i32 = -60;

struct Stage {
    h: Harness,
    alice: Client,
    _turn: MutexGuard<'static, ()>,
}

fn at(x: i32, y: i32, z: i32) -> BlockPos {
    BlockPos::new(x, y, z)
}

fn spot(pos: BlockPos) -> abi::BlockPos {
    abi::BlockPos {
        x: pos.x,
        y: pos.y,
        z: pos.z,
    }
}

fn is(state: u64, block: u32) -> bool {
    BlockState(state as u32).is_same_block(BlockState(block))
}

impl Stage {
    fn new(threads: usize, causes: [u32; 2], way: u32) -> Self {
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        WAY.store(way, Relaxed);
        for (at, causes) in causes.into_iter().enumerate() {
            CAUSES[at].store(causes, Relaxed);
            SEEN[at]
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
        }
        let mut h = Harness::new_islands(2, threads);
        let mut loader = mc_bamboo_plugin::Loader::default();
        let here = std::path::Path::new(".");
        // 静态描述符存活至进程结束。 / Static descriptors live for the process.
        unsafe {
            loader
                .register("first", here, first::bamboo_plugin_v1())
                .unwrap();
            loader
                .register("second", here, second::bamboo_plugin_v1())
                .unwrap();
        }
        h.world.install_plugins(loader.freeze().unwrap(), true);
        let alice = h.join_and_settle("Alice");
        let player = h.player_region(&alice).players.get_mut(&alice.id).unwrap();
        player.game_mode = GameMode::Creative;
        player.is_op = true;
        player.permission_level = 4;
        let mut stage = Self {
            h,
            alice,
            _turn: turn,
        };
        stage.ticks(3);
        stage.take(0);
        stage.take(1);
        stage
    }

    fn ticks(&mut self, count: usize) {
        for _ in 0..count {
            self.h.tick();
        }
    }

    fn region(&mut self) -> &mut Region {
        self.h.player_region(&self.alice)
    }

    fn run(&mut self, command: &str) {
        self.h
            .request(&self.alice, PlayRequest::unsigned_command(command));
        self.ticks(2);
    }

    /// 悄悄放好，不算变化。 / Put in place without counting as a change.
    fn put(&mut self, pos: BlockPos, state: u32) {
        self.region().chunks.set_block(pos, state);
    }

    fn take(&self, plugin: usize) -> Vec<abi::BlockChange> {
        std::mem::take(&mut *SEEN[plugin].lock().unwrap()).concat()
    }

    /// 等到有这样一条，返回它。 / Wait for such an entry and return it.
    fn find(&mut self, what: &str, wanted: impl Fn(&abi::BlockChange) -> bool) -> abi::BlockChange {
        let mut seen = Vec::new();
        for _ in 0..400 {
            seen.extend(self.take(0));
            if let Some(found) = seen.iter().find(|change| wanted(change)) {
                return *found;
            }
            self.h.tick();
        }
        panic!("没等到{what}：{seen:?}")
    }

    fn change(&mut self, pos: BlockPos) -> abi::BlockChange {
        let pos = spot(pos);
        self.find(&format!("{pos:?}"), |change| change.pos == pos)
    }

    fn by_alice(&self, change: &abi::BlockChange) -> bool {
        let uuid = self.h.player(&self.alice).uuid.as_u64_pair();
        change.actor == crate::plugin::handle(self.alice.id)
            && (change.actor_uuid.high, change.actor_uuid.low) == uuid
            && change.actor_type == entity_type::PLAYER
    }

    fn dig(&mut self, pos: BlockPos) {
        let dig = PlayRequest::PlayerAction {
            action: PlayerActionKind::StartDestroyBlock,
            pos,
            face: Direction::Up,
            sequence: 1,
        };
        self.h.request(&self.alice, dig);
        self.h.tick();
    }

    fn click(&mut self, pos: BlockPos) {
        let click = PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos,
            face: Direction::Up,
            cursor: (0.5, 0.5, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 1,
        };
        self.h.request(&self.alice, click);
        self.h.tick();
    }
}

const NOBODY: (u64, i32) = (0, -1);

#[test]
fn every_cause_is_told() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads, [ALL, 0], PLAIN);
        // 实体一个个跑、几条线程一起跑，走两条路。 / Entities one by one and on threads take two paths.
        s.h.set_entity_threads(threads.max(1));
        let feet = s.h.player(&s.alice).position();
        let (x, z) = (feet.x.floor() as i32 + 2, feet.z.floor() as i32);

        // 玩家挖，上面的火把掉。 / A player digs and the torch on top drops.
        s.put(at(x, Y, z), blocks::STONE);
        s.put(at(x, Y + 1, z), blocks::TORCH);
        s.dig(at(x, Y, z));
        let dug = s.change(at(x, Y, z));
        assert_eq!(dug.cause, abi::CAUSE_PLAYER);
        assert_eq!((dug.before, dug.after), (blocks::STONE.into(), 0));
        assert!(s.by_alice(&dug));
        s.put(at(x, Y, z), blocks::STONE);
        s.put(at(x, Y + 1, z), blocks::TORCH);
        s.dig(at(x, Y, z));
        let fell = s.change(at(x, Y + 1, z));
        assert_eq!(fell.cause, abi::CAUSE_DROP);
        assert!(s.by_alice(&fell));

        // 拉杆算人的，灯算红石的。 / The lever is the player's, the lamp redstone's.
        let lever = BlockState(blocks::LEVER)
            .try_with_text("face", "floor")
            .unwrap();
        s.put(at(x, Y, z), blocks::REDSTONE_LAMP);
        s.put(at(x, Y + 1, z), lever.0);
        s.click(at(x, Y + 1, z));
        s.ticks(2);
        let seen = s.take(0);
        let cause = |pos| seen.iter().find(|c| c.pos == spot(pos)).unwrap();
        assert_eq!(cause(at(x, Y + 1, z)).cause, abi::CAUSE_PLAYER);
        assert_eq!(cause(at(x, Y, z)).cause, abi::CAUSE_REDSTONE);
        s.put(at(x, Y + 1, z), 0);
        s.put(at(x, Y, z), 0);

        // 命令放水，水自己流。 / A command places water, which then flows by itself.
        s.run(&format!("setblock {x} {Y} {z} water"));
        let placed = s.change(at(x, Y, z));
        assert_eq!(placed.cause, abi::CAUSE_COMMAND);
        assert!(s.by_alice(&placed));
        s.run(&format!("setblock {x} {Y} {z} water"));
        let flowed = s.change(at(x + 1, Y, z));
        assert_eq!(flowed.cause, abi::CAUSE_FLUID);
        assert_eq!((flowed.actor, flowed.actor_type), NOBODY);
        s.run(&format!(
            "fill {} {Y} {} {} {Y} {} air",
            x - 8,
            z - 8,
            x + 8,
            z + 8
        ));
        s.ticks(10);
        s.take(0);

        // 火烧着烧着自己变。 / Fire changes by itself as it burns.
        s.run(&format!("setblock {x} {Y} {z} fire"));
        let burnt = s.find("火", |change| {
            change.pos == spot(at(x, Y, z)) && change.cause != abi::CAUSE_COMMAND
        });
        assert_eq!(burnt.cause, abi::CAUSE_FIRE);
        s.run(&format!("setblock {x} {Y} {z} air"));

        // TNT 炸。 / TNT explodes.
        let mut tnt = PrimedTnt::new();
        tnt.fuse = 1;
        let position = Vec3::new(f64::from(x + 8), f64::from(Y), f64::from(z));
        let tnt = Entity::new(EntityKind::Tnt(tnt), position);
        let region = s.region();
        let id = region.entities.spawn(tnt);
        let tnt = region.entities.get(id).unwrap();
        let uuid = uuid::Uuid::from_bytes(tnt.uuid).as_u64_pair();
        let blown = s.find("爆炸", |change| change.cause == abi::CAUSE_EXPLOSION);
        assert_eq!(blown.after, 0);
        assert_eq!(blown.actor_type, entity_type::TNT);
        assert_eq!((blown.actor_uuid.high, blown.actor_uuid.low), uuid);
        s.ticks(5);
        s.take(0);

        // 沙子掉下去、落地。 / Sand falls and lands.
        // 等几刻再掉：实体阶段说过的到这时不能还算数。
        // It falls after some ticks, when nothing the entity phase said may still hold.
        s.put(at(x, Y + 5, z), blocks::SAND);
        let sand = mc_bamboo_data::block_id_of_state(blocks::SAND).unwrap();
        let normal = mc_bamboo_blocks::TickPriority::Normal;
        let ticks = &mut s.region().block_ticks;
        ticks.schedule(at(x, Y + 5, z), sand, 5, normal);
        let left = s.find("沙子离开", |change| is(change.before, blocks::SAND));
        assert_eq!(left.cause, abi::CAUSE_DROP);
        let landed = s.find("沙子落地", |change| {
            is(change.after, blocks::SAND) && change.pos.y == Y
        });
        assert_eq!(landed.cause, abi::CAUSE_DROP);
        assert_eq!(landed.actor_type, entity_type::FALLING_BLOCK);
        s.put(at(x, Y, z), 0);

        // 雪傀儡留下雪。 / A snow golem leaves snow.
        s.run(&format!("summon snow_golem {x} {Y} {z}"));
        let trail = s.find("雪", |change| is(change.after, blocks::SNOW));
        assert_eq!(trail.cause, abi::CAUSE_MOB);
        assert_eq!(trail.actor_type, entity_type::SNOW_GOLEM);
        assert_ne!(trail.actor, 0);
        s.run("kill @e[type=snow_golem]");
        s.ticks(2);
        s.take(0);

        // 活塞推。 / A piston pushes.
        let up = |state| BlockState(state).with(FACING, Direction::Up).0;
        s.put(at(x, Y, z), up(blocks::PISTON));
        s.put(at(x, Y + 1, z), blocks::STONE);
        s.run(&format!("setblock {} {Y} {z} redstone_block", x + 1));
        let pushed = s.find("推出去", |change| {
            is(change.after, blocks::STONE) && change.pos.y == Y + 2
        });
        assert_eq!(pushed.cause, abi::CAUSE_PISTON);

        // 随机刻：盖住的草变泥土。 / Random ticks turn covered grass into dirt.
        s.put(at(x, Y - 1, z), blocks::GRASS_BLOCK);
        s.region().global.block_rules.random_tick_speed = 0;
        s.run("gamerule random_tick_speed 4000");
        let died = s.find("草", |change| is(change.after, blocks::DIRT));
        assert_eq!(died.cause, abi::CAUSE_GROWTH);
        s.run("gamerule random_tick_speed 0");
        s.ticks(3);
        s.take(0);

        // 插件成片写和零星写。 / A plugin writes in bulk and one by one.
        for (wide, count) in [(20, 8000), (2, 8)] {
            s.run(&format!(
                "first gold {x} 100 {z} {wide} {}",
                count / wide / wide
            ));
            let gold = s.take(0);
            assert_eq!(gold.len(), count as usize);
            for change in &gold {
                assert_eq!(change.cause, abi::CAUSE_PLUGIN);
                assert_eq!((change.actor, change.actor_type), NOBODY);
                assert!(is(change.after, blocks::GOLD_BLOCK));
            }
            let cells: BTreeSet<_> = gold.iter().map(|c| (c.pos.x, c.pos.y, c.pos.z)).collect();
            assert_eq!(cells.len(), gold.len());
            s.run(&format!("fill {x} 100 {z} {} 119 {} air", x + 19, z + 19));
            let cleared = s.take(0);
            assert_eq!(cleared.len(), count as usize);
            assert!(cleared.iter().all(|c| c.cause == abi::CAUSE_COMMAND));
        }
        s.h.shut_down();
    }
}

/// 命令写到别的岛上，或者把别的岛拼过来写，都算发命令的那个人；做完以后哪座岛都不再算他的。
/// A command that writes on another island, or joins one to write, is its sender's doing; once done
/// no island puts anything else down to them.
#[test]
fn a_command_names_its_sender_on_every_island() {
    for threads in [0, 2] {
        for way in [PLAIN, SCOPED] {
            let mut s = Stage::new(threads, [ALL, ALL], way);
            let bob = s.h.join_and_settle("Bob");
            s.h.move_to(&bob, 648.5, 8.5);
            s.h.receive_all_chunks(&bob);
            s.h.ensure_loaded(&[ChunkPos::new(40, 0)]);
            s.ticks(3);
            let islands = &s.h.world.islands;
            let homes = [&s.alice, &bob].map(|who| islands.island_of_player(who.id).unwrap());
            assert_ne!(homes[0], homes[1]);
            if way == SCOPED {
                // 只有 Bob 那座岛在听。 / Only Bob's island listens.
                s.h.request(
                    &bob,
                    PlayRequest::unsigned_command("second region 640 90 0 16 20"),
                );
                s.ticks(5);
                assert!(s.region().block_changes.log.is_none());
            }
            s.take(1);
            for (line, pos) in [
                (
                    "setblock 648 100 8 barrel{Items:[{Slot:0b,id:stone}]}",
                    at(648, 100, 8),
                ),
                ("execute at Bob run setblock ~ 101 ~ stone", at(648, 101, 8)),
                ("clone 648 100 8 648 100 8 8 100 8", at(8, 100, 8)),
                ("clone 8 100 8 8 100 8 650 100 8", at(650, 100, 8)),
                ("fill 648 100 8 650 101 8 air destroy", at(650, 100, 8)),
            ] {
                s.run(line);
                let seen = s.take(1);
                if way == PLAIN || pos.x > 100 {
                    assert!(seen.iter().any(|c| c.pos == spot(pos)), "{line}");
                }
                for change in seen {
                    assert_eq!(change.cause, abi::CAUSE_COMMAND, "{line}: {change:?}");
                    assert!(s.by_alice(&change), "{line}: {change:?}");
                }
            }
            for x in [8, 648] {
                let line = format!("setblock {x} 105 8 stone");
                s.h.world.accept_message(Inbound::ConsoleCommand(line));
            }
            s.ticks(2);
            let seen = s.take(1);
            assert_eq!(seen.len(), if way == PLAIN { 2 } else { 1 });
            assert!(seen.iter().all(|c| (c.actor, c.actor_type) == NOBODY));
            s.h.shut_down();
        }
    }
}

/// 骨粉催的树、催的草被插件拦下，写回去的不留记录。
/// Bone meal refused by a plugin leaves no record of what was written and taken back.
#[test]
fn refused_changes_are_not_recorded() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads, [ALL, 0], REFUSING);
        let feet = s.h.player(&s.alice).position();
        let ground = at(feet.x.floor() as i32 + 2, Y - 1, feet.z.floor() as i32);
        s.run("item replace entity @s weapon.mainhand with bone_meal 64");
        s.click(ground);
        s.ticks(3);
        let seen = s.take(0);
        assert!(seen.is_empty(), "{seen:?}");
        let above = s.region().chunks.block(ground.offset(0, 1, 0));
        assert_eq!(above, Some(blocks::AIR));
        s.h.shut_down();
    }
}

#[test]
fn each_plugin_hears_only_what_it_asked_for() {
    for threads in [0, 2] {
        let causes = [1 << abi::CAUSE_PLUGIN, 1 << abi::CAUSE_COMMAND];
        let mut s = Stage::new(threads, causes, PLAIN);
        s.run("first gold 0 100 0 3 1");
        s.run("setblock 0 100 0 stone");
        s.run("setblock 5 200 5 water");
        s.ticks(12);
        let plugin = s.take(0);
        assert_eq!(plugin.len(), 9);
        assert!(plugin.iter().all(|c| c.cause == abi::CAUSE_PLUGIN));
        let command = s.take(1);
        assert_eq!(command.len(), 2);
        assert!(command.iter().all(|c| c.cause == abi::CAUSE_COMMAND));
        // 同一刻两样都有，各拿各的。 / Both in one tick, each gets its own.
        for line in ["first gold 0 110 0 3 1", "setblock 0 100 0 dirt"] {
            s.h.request(&s.alice, PlayRequest::unsigned_command(line));
        }
        s.ticks(2);
        assert_eq!((s.take(0).len(), s.take(1).len()), (9, 1));

        // 停用以后没了，另一个照旧。 / Nothing after it is disabled; the other goes on.
        s.run("second panic 0 0 0 0 0");
        assert!(s.h.world.plugins.as_ref().unwrap().hooks.plugins()[1].disabled());
        s.run("setblock 0 100 0 stone");
        s.run("first gold 0 120 0 3 1");
        assert_eq!((s.take(0).len(), s.take(1).len()), (9, 0));
        let log = s.region().block_changes.log.as_ref();
        assert_eq!(log.unwrap().wanted(), 1 << abi::CAUSE_PLUGIN);
        s.h.shut_down();
    }
}

#[test]
fn an_island_without_listeners_keeps_no_log() {
    for threads in [0, 2] {
        // 听了却没说要什么。 / It listens without asking for anything.
        let mut s = Stage::new(threads, [0, 0], PLAIN);
        s.run("setblock 0 100 0 stone");
        assert!(s.region().block_changes.log.is_none());
        s.h.shut_down();
        drop(s);
        // 只在区域里听，还没有区域。 / It listens in regions only and there is none yet.
        let mut s = Stage::new(threads, [0, ALL], SCOPED);
        s.run("setblock 0 100 0 stone");
        assert!(s.region().block_changes.log.is_none());
        s.run("second region 0 90 0 16 20");
        s.ticks(3);
        s.run("setblock 0 100 0 dirt");
        assert_eq!(s.take(1).len(), 1);
        // 区域外的不给它。 / Nothing from outside its region.
        s.run("setblock 0 150 0 dirt");
        assert_eq!((s.take(0).len(), s.take(1).len()), (0, 0));
        s.h.shut_down();
    }
}

/// 有人听也照样重放，次数和没人听时一样；重放的和真跑的记得一样。
/// Replays happen as often with a listener as without, and record the same as real runs.
#[test]
fn the_redstone_cache_keeps_hitting_and_records_the_same() {
    for threads in [0, 2] {
        let mut clocks = Vec::new();
        for (causes, enabled) in [(0, true), (ALL, true), (ALL, false)] {
            let mut s = Stage::new(threads, [causes, 0], PLAIN);
            s.run("gamerule random_tick_speed 0");
            let region = s.region();
            let mut config = *region.redstone_cache.config();
            (config.enabled, config.min_work, config.observer_min_work) = (enabled, 0, 0);
            region.redstone_cache = RedstoneCache::new(config);
            // 侦测器时钟，旁边的灯和活塞跟着动。 / An observer clock driving a lamp and a piston.
            let west = at(4, 100, 8);
            for (pos, facing) in [
                (west, Direction::East),
                (west.offset(1, 0, 0), Direction::West),
            ] {
                let observer = BlockState(blocks::OBSERVER).with(FACING, facing);
                region.chunks.set_block(pos, observer.0);
            }
            region
                .chunks
                .set_block(west.offset(-1, 0, 0), blocks::REDSTONE_LAMP);
            let piston = BlockState(blocks::PISTON).with(FACING, Direction::Up);
            region.chunks.set_block(west.offset(2, 0, 0), piston.0);
            let observer = mc_bamboo_data::block_id_of_state(blocks::OBSERVER).unwrap();
            let normal = mc_bamboo_blocks::TickPriority::Normal;
            region.block_ticks.schedule(west, observer, 2, normal);
            s.ticks(60);
            s.take(0);
            let before = s.region().redstone_cache.stats().replays;
            s.ticks(120);
            let replays = s.region().redstone_cache.stats().replays - before;
            let log: Vec<_> = s
                .take(0)
                .iter()
                .map(|c| {
                    (
                        (c.pos.x, c.pos.y, c.pos.z),
                        c.cause,
                        c.before,
                        c.after,
                        c.actor,
                    )
                })
                .collect();
            clocks.push((replays, log));
            s.h.shut_down();
        }
        let [silent, heard, uncached] = clocks.try_into().unwrap();
        assert!(silent.0 > 0, "时钟在走，缓存在命中");
        assert_eq!(silent.0, heard.0);
        assert_eq!(uncached.0, 0);
        assert!(silent.1.is_empty());
        assert_eq!(heard.1, uncached.1);
        for cause in [abi::CAUSE_REDSTONE, abi::CAUSE_PISTON] {
            assert!(heard.1.iter().any(|change| change.1 == cause));
        }
    }
}

/// 一刻改得太多：记满为止，分批交，少了多少写进日志。
/// Too many changes in one tick: recorded up to the cap and handed over in batches.
#[test]
fn a_flood_is_cut_at_the_cap() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads, [1 << abi::CAUSE_PLUGIN, 0], PLAIN);
        s.h.request(
            &s.alice,
            PlayRequest::unsigned_command("first flood -20 100 -20 40 40"),
        );
        s.ticks(2);
        let batches = std::mem::take(&mut *SEEN[0].lock().unwrap());
        assert!(batches.iter().all(|batch| batch.len() == 4096));
        let total: usize = batches.iter().map(Vec::len).sum();
        assert_eq!(total, crate::plugin::block_log::CELLS);
        assert!(total < 9 * 64_000);
        // 下一刻照常。 / The next tick is back to normal.
        s.run("first gold 0 200 0 1 1");
        assert_eq!(s.take(0).len(), 1);
        s.h.shut_down();
    }
}

/// 记到一半岛合了又拆，一条不少，是谁也对。
/// Islands join and part with changes on record; none is lost and the actors stay right.
#[test]
fn records_follow_their_blocks_through_a_merge_and_a_split() {
    let mut s = Stage::new(0, [ALL, 0], PLAIN);
    let far = ChunkPos::new(60, 0);
    let x = far.x * 16;
    s.h.ensure_loaded(&[far]);
    let id = s.alice.id;
    let alice = s
        .region()
        .player_blame(mc_bamboo_blocks::block_hooks::Cause::Player, id);
    let plugin = crate::plugin::block_log::PLUGIN;
    let write = |region: &mut Region, x: i32, blame| {
        let outer = region.block_changes.blame(blame);
        let log = region.block_changes.log.as_mut().unwrap();
        log.note(at(x, 90, 0), blocks::AIR, blocks::STONE, 0);
        region.block_changes.blame(outer);
    };
    let count = |region: &Region| region.block_changes.log.as_ref().unwrap().len();
    write(s.region(), 3, alice);
    let islands = &mut s.h.world.islands;
    let there = islands.island_of_chunk(far).unwrap();
    assert_ne!(there, islands.island_of_player(id).unwrap());
    let other = &mut islands.get_mut(there).unwrap().region;
    write(other, x, plugin);
    let blank = other.blank_like();
    let other = std::mem::replace(other, blank);
    let chunks: BTreeSet<ChunkPos> = other.chunks.loaded_unordered().collect();

    let home = s.region();
    let late = home.tick.game_time() - other.tick.game_time();
    home.absorb_island(other, late);
    assert_eq!(count(home), 2);
    write(home, x + 1, alice);
    let origin = crate::island_partition::SectionPos::of(far);
    let random = home.derive_island_random(0, origin);
    let parted = home
        .split_off_island(&chunks, &BTreeSet::new(), random)
        .unwrap();
    assert_eq!((count(home), count(&parted)), (1, 2));
    s.h.world.islands.get_mut(there).unwrap().region = parted;
    s.ticks(2);
    let mut told: Vec<_> = s.take(0).iter().map(|c| (c.pos.x, c.actor)).collect();
    told.sort_unstable();
    let alice = crate::plugin::handle(id);
    assert_eq!(told, [(3, alice), (x, 0), (x + 1, alice)]);
    s.h.shut_down();
}

#[cfg(target_os = "macos")]
fn instructions() -> u64 {
    // SAFETY: 全零是有效初值，内核按指定版本填充整个结构。
    // SAFETY: Zero is valid and the buffer matches the requested kernel ABI.
    unsafe {
        let mut info: libc::rusage_info_v4 = std::mem::zeroed();
        let id = std::process::id() as libc::c_int;
        let status = libc::proc_pid_rusage(id, libc::RUSAGE_INFO_V4, (&raw mut info).cast());
        assert_eq!(status, 0);
        info.ri_instructions
    }
}

/// 写一格和交出去各花多少。 / What writing a cell and handing the log over cost.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "measurement"]
fn log_costs() {
    use mc_bamboo_blocks::{World as Blocks, world::UPDATE_CLIENTS};
    use std::time::Instant;
    const CELLS: i32 = 200_000;
    let cell = |i: i32| at(i & 31, 100 + (i >> 10) % 100, i >> 5 & 31);
    for (name, causes) in [("nobody", 0), ("another cause", 1 << 1), ("wanted", ALL)] {
        let mut s = Stage::new(0, [causes, 0], PLAIN);
        let region = s.region();
        let mut least = (u64::MAX, u128::MAX);
        for round in 0..9 {
            let state = BlockState([blocks::STONE, blocks::DIRT][round % 2]);
            let (mut level, ticks) = region.block_level();
            let mut world = Blocks::new(&mut level, ticks);
            let (before, start) = (instructions(), Instant::now());
            for i in 0..CELLS {
                world.set_block(cell(i), state, UPDATE_CLIENTS);
            }
            let spent = (instructions() - before, start.elapsed().as_nanos());
            least = (least.0.min(spent.0), least.1.min(spent.1));
            region.block_changes.changed.clear();
            if round < 8
                && let Some(log) = &mut region.block_changes.log
            {
                drop(log.split_off(|_| true));
            }
        }
        let start = Instant::now();
        crate::plugin::block_log::deliver(region);
        let told = s.take(0).len();
        println!(
            "{name}: {} instructions and {} ns per write, {told} handed over in {:?}",
            least.0 / CELLS as u64,
            least.1 / CELLS as u128,
            start.elapsed()
        );
        s.h.shut_down();
    }
}
