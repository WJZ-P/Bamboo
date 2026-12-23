//! 标题、动作栏、声音和粒子：对方在哪座岛、回调借着什么都送得到，不在线才报 `NOT_OWNED`。
//! Titles, action bars, sounds and particles reach a player on any island from any callback;
//! only somebody offline is `NOT_OWNED`.

use super::super::tests::{Client, Harness, body_of};
use super::*;
use crate::links::encode_frames;
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::{Entity, mob::MobType};
use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
use mc_bamboo_data::{items, registries::particle_type, sounds};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{
        LevelParticles, Randomization, SetActionBarText, SetSubtitleText, SetTitleText, Sound,
        SystemChat,
    },
    text::Component,
};
use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
};

/// 要给谁看。 / Whom to show things to.
static TARGET: AtomicU64 = AtomicU64::new(0);
/// 前后各发一条消息。 / Send a message before and after.
static CHATTY: AtomicBool = AtomicBool::new(true);
/// 下一个送到的区块也触发一次。 / The next delivered chunk triggers it as well.
static CHUNK: AtomicBool = AtomicBool::new(false);
/// 每次回调的上下文和四个函数的返回。 / The context and the four results of each callback.
#[expect(clippy::type_complexity)]
static LOG: Mutex<Vec<(u8, [Result<(), Status>; 4])>> = Mutex::new(Vec::new());
static TURN: Mutex<()> = Mutex::new(());

struct Herald(Api);

impl Herald {
    fn announce(&self) -> Result<(), Status> {
        let (a, who) = (self.0, TARGET.load(Relaxed));
        // 和消息走同一条路，先后不乱。 / Messages take the same way, so the order holds.
        let chatty = CHATTY.load(Relaxed);
        if chatty {
            let _ = a.message(who, "First");
        }
        let results = [
            a.title(who, "Heading", "Below"),
            a.action_bar(who, "Bar"),
            a.sound(who, 3, 0.5, 1.25),
            a.particles(who, "minecraft:flame", 7),
        ];
        if chatty {
            let _ = a.message(who, "Done");
        }
        // 参数先查，和人在哪里无关。 / Arguments are checked first, wherever the player is.
        assert_eq!(a.sound(who, 3, -1.0, 1.0), Err(Status::INVALID));
        assert_eq!(a.particles(who, "flame", -1), Err(Status::INVALID));
        assert_eq!(a.particles(who, "no_such", 1), Err(Status::INVALID));
        LOG.lock().unwrap().push((a.context_kind()?, results));
        Ok(())
    }
}

impl Plugin for Herald {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("herald", 0, 0)?;
        for kind in [
            abi::FOOD_CHANGE,
            abi::ENTITY_HURT,
            abi::BLOCK_PLACE,
            abi::CHUNK_DELIVERED,
        ] {
            reg.event(kind, abi::NORMAL, false, 0)?;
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
        match event.data {
            EventData::FoodChange(_) | EventData::EntityHurt(_) | EventData::Place(..) => {
                self.announce()
            }
            EventData::ChunkDelivered(_) if CHUNK.swap(false, Relaxed) => self.announce(),
            _ => Ok(()),
        }
    }
    fn on_command(&self, p: u64, args: &str, _: u64) -> Result<(), Status> {
        match args.trim() {
            "global" => self.0.run_global(1, 0),
            "all" => self.0.run_exclusive(1, 0),
            "food" => self.0.set_food(
                p,
                abi::Food {
                    level: 11,
                    saturation: 1.0,
                },
            ),
            _ => self.announce(),
        }
    }
    fn on_task(&self, _: u64, _: u64) -> Result<(), Status> {
        self.announce()
    }
}
bamboo_plugin::export_plugin!(Herald, static_when = test);

const CONTEXTS: [u8; 6] = [
    abi::CONTEXT_ISLAND,
    abi::CONTEXT_GLOBAL,
    abi::CONTEXT_WORLD,
    abi::CONTEXT_SUBJECT,
    abi::CONTEXT_ENTITY,
    abi::CONTEXT_PLACING,
];

struct Stage {
    h: Harness,
    alice: Client,
    bob: Client,
    cow: i32,
}

impl Stage {
    fn new(threads: usize) -> Self {
        let mut h = Harness::new_islands(2, threads);
        if let Some(session) = h.world.plugins.take() {
            session.hooks.disable();
            h.world.master.global.plugin_timers = Default::default();
        }
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe {
            loader
                .register("herald", std::path::Path::new("."), bamboo_plugin_v1())
                .unwrap();
        }
        h.world.install_plugins(loader.freeze().unwrap(), true);
        let alice = h.join_and_settle("Alice");
        let bob = h.join_and_settle("Bob");
        h.move_to(&bob, 640.5, 8.5);
        h.receive_all_chunks(&bob);
        assert_ne!(
            h.world.islands.island_of_player(alice.id),
            h.world.islands.island_of_player(bob.id)
        );
        // 命令敲得多，普通玩家会被当成刷屏踢掉。 / So many commands would kick anyone but an operator.
        let player = h.player_region(&alice).players.get_mut(&alice.id).unwrap();
        (player.is_op, player.permission_level) = (true, 4);
        let at = player.position();
        let mut cow = Entity::by_mob_type(MobType::Cow, at.add(Vec3::new(2.0, 0.0, 0.0)));
        cow.with_mob(|_, mob| mob.no_ai = true);
        let cow = h.player_region(&alice).entities.spawn(cow);
        h.tick();
        Self { h, alice, bob, cow }
    }

    /// 让插件在 `context` 里给 `target` 看一遍，返回那四个函数的结果。
    /// Has the plugin show everything to `target` from `context`; returns the four results.
    fn announce(&mut self, context: u8, target: u64) -> [Result<(), Status>; 4] {
        TARGET.store(target, Relaxed);
        let id = self.alice.id;
        let command = |line| PlayRequest::unsigned_command(line);
        let request = match context {
            abi::CONTEXT_ISLAND => command("herald"),
            abi::CONTEXT_GLOBAL => command("herald global"),
            abi::CONTEXT_WORLD => command("herald all"),
            abi::CONTEXT_SUBJECT => {
                let player = self.h.player_region(&self.alice).players.get_mut(&id);
                player.unwrap().health.food.food_level = 20;
                command("herald food")
            }
            abi::CONTEXT_ENTITY => {
                let region = self.h.player_region(&self.alice);
                let player = region.players.get_mut(&id).unwrap();
                player.attack_strength_ticker = 100;
                let at = player.position().add(Vec3::new(2.0, 0.0, 0.0));
                region.entities.with_mut(self.cow, |cow| {
                    (cow.position, cow.delta) = (at, Vec3::default());
                    cow.with_mob(|_, mob| {
                        mob.health = 10.0;
                        (mob.invulnerable_time, mob.damage_cooldown) = (0, 0);
                    });
                });
                PlayRequest::Attack {
                    entity_id: self.cow,
                }
            }
            _ => {
                let region = self.h.player_region(&self.alice);
                let player = region.players.get_mut(&id).unwrap();
                let floor = BlockPos::containing(player.position()).offset(0, -1, 2);
                let slot = player.inventory.hand_slot(Hand::Main);
                player.inventory.slots[slot] = ItemStack::new(items::STONE, 1);
                region.chunks.set_block(floor.above(), 0);
                PlayRequest::UseItemOn {
                    hand: Hand::Main,
                    pos: floor,
                    face: Direction::Up,
                    cursor: (0.5, 1.0, 0.5),
                    inside: false,
                    world_border_hit: false,
                    sequence: 1,
                }
            }
        };
        self.alice.take_frames();
        self.bob.take_frames();
        LOG.lock().unwrap().clear();
        self.h.request(&self.alice, request);
        // 独占任务要等全部岛都停下，别的岛上的人要等那座岛落地。
        // An exclusive task waits for every island to stop, and a player elsewhere for that
        // island to land.
        for _ in 0..100 {
            self.h.tick();
            if !LOG.lock().unwrap().is_empty() {
                break;
            }
        }
        for _ in 0..4 {
            self.h.tick();
        }
        let log = std::mem::take(&mut *LOG.lock().unwrap());
        let [(seen, results)] = log[..] else {
            panic!("context {context}: {log:?}");
        };
        assert_eq!(seen, context);
        results
    }

    /// `client` 该收到的包，声音和粒子在他站的地方。
    /// The packets `client` should get, with the sound and particles where they stand.
    fn expected(&self, client: &Client, chatty: bool) -> Vec<Vec<u8>> {
        let at = self.h.player(client).position();
        let text = Component::text;
        let mut flame = Vec::new();
        mc_bamboo_protocol::codec::write_varint(&mut flame, particle_type::FLAME);
        let message = |line| {
            encode_frames(&SystemChat {
                content: &text(line),
                overlay: false,
            })
        };
        let mut frames = vec![
            encode_frames(&SetSubtitleText {
                text: &text("Below"),
            }),
            encode_frames(&SetTitleText {
                text: &text("Heading"),
            }),
            encode_frames(&SetActionBarText { text: &text("Bar") }),
            encode_frames(&Sound {
                sound: 3,
                inline: None,
                source: sounds::MASTER,
                x: at.x,
                y: at.y,
                z: at.z,
                volume: 0.5,
                pitch: 1.25,
                seed: 0,
            }),
            encode_frames(&LevelParticles {
                options: &flame,
                override_limiter: false,
                always_show: false,
                x: at.x,
                y: at.y,
                z: at.z,
                x_dist: 0.0,
                y_dist: 0.0,
                z_dist: 0.0,
                max_speed: [0.0; 3],
                count: 7,
                randomization: Randomization::Default,
            }),
        ];
        if chatty {
            frames.insert(0, message("First"));
            frames.push(message("Done"));
        }
        frames.into_iter().map(body_of).collect()
    }
}

#[test]
fn titles_sounds_and_particles_reach_players_on_other_islands() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    for threads in [0, 2] {
        let mut stage = Stage::new(threads);
        for (far, chatty) in [(true, true), (true, false), (false, true)] {
            CHATTY.store(chatty, Relaxed);
            for context in CONTEXTS {
                let case = format!("threads {threads}, far {far}, {chatty}, context {context}");
                let target = if far { stage.bob.id } else { stage.alice.id };
                let results = stage.announce(context, crate::plugin::handle(target));
                assert_eq!(results, [Ok(()); 4], "{case}");
                let (to, other) = if far {
                    (&stage.bob, &stage.alice)
                } else {
                    (&stage.alice, &stage.bob)
                };
                let expected = stage.expected(to, chatty);
                let got: Vec<_> = to
                    .take_frames()
                    .into_iter()
                    .map(|frame| frame.body)
                    .filter(|body| expected.contains(body))
                    .collect();
                assert_eq!(got, expected, "{case}");
                let others = stage.expected(other, true);
                assert!(
                    other
                        .take_frames()
                        .iter()
                        .all(|frame| !others.contains(&frame.body)),
                    "{case}"
                );
            }
        }

        // 区块送到时的回调没有岛可借，照样送得到别的岛。
        // The callback of a delivered chunk borrows no island and still reaches other islands.
        TARGET.store(crate::plugin::handle(stage.alice.id), Relaxed);
        stage.alice.take_frames();
        CHUNK.store(true, Relaxed);
        stage.h.move_to(&stage.bob, 1280.5, 8.5);
        for _ in 0..4 {
            stage.h.tick();
        }
        assert_eq!(
            std::mem::take(&mut *LOG.lock().unwrap()),
            [(abi::CONTEXT_GLOBAL, [Ok(()); 4])]
        );
        let frames = stage.alice.take_frames();
        for body in stage.expected(&stage.alice, true) {
            assert!(frames.iter().any(|frame| frame.body == body));
        }

        // 下线了、从来没有过的编号、不是玩家：哪里都是 `NOT_OWNED`。
        // Gone, never seen, or no player at all: `NOT_OWNED` everywhere.
        let gone = crate::plugin::handle(stage.bob.id);
        stage.h.leave(&stage.bob);
        stage.h.tick();
        let cow = crate::plugin::handle(PlayerId(stage.cow));
        for target in [gone, 999_999, cow, u64::MAX] {
            for context in CONTEXTS {
                let results = stage.announce(context, target);
                assert_eq!(
                    results,
                    [Err(Status::NOT_OWNED); 4],
                    "threads {threads}, target {target}, context {context}"
                );
            }
        }
        stage.h.shut_down();
    }
}
