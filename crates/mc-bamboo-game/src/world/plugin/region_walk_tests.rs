//! 两个人随便走、骑、传、死、换维度、进出服，区域同时增删开关，岛合了又拆。只按插件听到的进出
//! 记账，每一步都要等于「按坐标算他该在哪些区域里」。
//!
//! Two players walk, ride, teleport, die, change dimension, leave and join at random while regions
//! come, go and refuse, and islands join and part. A ledger kept from nothing but what the plugin
//! heard must equal the regions their coordinates say they are in, after every step.
use super::super::super::tests::frames_with_id;
use super::*;
use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_plugin::HookTable;
use std::collections::BTreeSet;

struct Random(u64);
impl Random {
    fn below(&mut self, limit: i32) -> i32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 16) % limit as u64) as i32
    }
    fn chance(&mut self, percent: i32) -> bool {
        self.below(100) < percent
    }
}

struct Walk {
    s: Stage,
    random: Random,
    people: Vec<Option<Client>>,
    /// 插件账上每个人在哪些区域里。 / Regions each player is in by the plugin's ledger.
    ledger: BTreeMap<u64, BTreeSet<u64>>,
    regions: BTreeMap<u64, (abi::Area, u64)>,
    next: u64,
    log: Vec<String>,
    refused: usize,
    heard: usize,
    confirmed: BTreeMap<PlayerId, i32>,
}

const NAMES: [&str; 2] = ["Wren", "Finch"];

impl Walk {
    /// 在主控上当场跑一段插件代码。 / Run plugin code on the master right away.
    fn master<T: Send + 'static>(&mut self, job: impl FnOnce(Api) -> T + Send + 'static) -> T {
        let (send, receive) = mpsc::channel();
        let job: Job = Box::new(move |api, _| drop(send.send(job(api))));
        JOBS.lock().unwrap().insert(1, job);
        let session = self.s.h.world.plugins.clone().unwrap();
        let hooks: &HookTable = &session.hooks;
        self.s.h.world.with_global_plugin(|ctx| {
            assert_eq!(hooks.command(0, 0, "1 here", ctx), Status::OK);
        });
        receive.recv().unwrap()
    }

    fn settled(&mut self, client: &Client) -> bool {
        let islands = &self.s.h.world.islands;
        islands.island_of_player(client.id).is_some()
            && !self
                .s
                .h
                .world
                .master
                .dim_transits
                .players
                .iter()
                .any(|t| t.player == client.id)
            && {
                let player = self.s.h.player(client);
                player.spawn_pending.is_none()
            }
    }

    fn settle(&mut self) {
        for round in 0..400 {
            let people = std::mem::take(&mut self.people);
            let mut quiet = true;
            for client in people.iter().flatten() {
                // 真客户端一直在收包、回区块批次。 / A real client keeps reading and answers batches.
                let frames = client.take_frames();
                for frame in frames_with_id(&frames, clientbound::CHUNK_BATCH_FINISHED) {
                    let _ = frame;
                    self.s.h.acknowledge_batch(client, 64.0);
                }
                if let Some(kick) = frames_with_id(&frames, clientbound::DISCONNECT).first() {
                    self.log.push(format!(
                        "{:?} kicked: {}",
                        client.id,
                        String::from_utf8_lossy(&kick.body)
                    ));
                }
                quiet &= self.settled(client);
                if self.s.h.world.islands.island_of_player(client.id).is_some() {
                    let teleport = &self.s.h.player(client).teleport;
                    let (waiting, id) = (teleport.awaiting_position.is_some(), teleport.latest_id);
                    quiet &= !waiting;
                    // 同一次传送只能确认一回。 / Each teleport may be confirmed once only.
                    if waiting && self.confirmed.insert(client.id, id) != Some(id) {
                        self.s.confirm(client);
                    }
                }
                assert!(!client.is_closed(), "被踢了：{:#?}", self.log);
            }
            self.people = people;
            self.s.h.tick();
            if quiet && round > 3 {
                return;
            }
        }
        panic!("安定不下来：{:#?}", self.log);
    }

    /// 把听到的记上账。换开关之前也要记，不然认不出哪几次是被拒的。
    /// Enter what was heard. Also before regions open, or refusals could not be told apart.
    fn listen(&mut self) {
        for seen in self.s.take() {
            let Seen::Cross(who, region, entered, cause, asked, from, to) = seen else {
                continue;
            };
            self.heard += 1;
            self.log.push(format!(
                "  heard {who:x} region {region} in={entered} cause={cause} asked={asked} {from}->{to}"
            ));
            if asked && SHUT.lock().unwrap().contains(&region) {
                self.refused += 1;
                continue;
            }
            let inside = self.ledger.entry(who).or_default();
            let changed = if entered {
                inside.insert(region)
            } else {
                inside.remove(&region)
            };
            assert!(changed, "报重了：{:#?}", self.log);
        }
    }

    fn check(&mut self) {
        self.listen();
        let mut online = BTreeSet::new();
        for client in self.people.iter().flatten() {
            let player = self.s.h.player(client);
            let (dim, at) = (player.dim, player.position());
            let truth: BTreeSet<u64> = self
                .regions
                .iter()
                .filter(|(_, (area, _))| {
                    let within =
                        |v: f64, low: i32, high: i32| (low..high).contains(&(v.floor() as i32));
                    area.dimension == dim.index() as u64
                        && within(at.x, area.min.x, area.max.x)
                        && within(at.y, area.min.y, area.max.y)
                        && within(at.z, area.min.z, area.max.z)
                })
                .map(|(&id, _)| id)
                .collect();
            let who = crate::plugin::handle(client.id);
            online.insert(who);
            let told = self.ledger.get(&who).cloned().unwrap_or_default();
            assert_eq!(told, truth, "{dim:?} {at:?}：{:#?}", self.log);
        }
        for (who, told) in &self.ledger {
            assert!(
                online.contains(who) || told.is_empty(),
                "走了还在：{:#?}",
                self.log
            );
        }
        // 只留最近几步，出错时看得过来。 / Keep only the recent steps for reading failures.
        let extra = self.log.len().saturating_sub(60);
        self.log.drain(..extra);
    }

    fn join(&mut self, who: usize) {
        let client = self.s.h.join_and_settle(NAMES[who]);
        let region = self.s.h.player_region(&client);
        let player = region.players.get_mut(&client.id).unwrap();
        player.game_mode = GameMode::Creative;
        (player.is_op, player.permission_level) = (true, 4);
        self.people[who] = Some(client);
    }

    fn region(&mut self) {
        let id = self.next;
        self.next += 1;
        let size = [2, 5, 30, 700][self.random.below(4) as usize];
        // 围着现在的某个人圈，不然多半碰不到。 / Around somebody, or most would never be met.
        let near = self.people[self.random.below(2) as usize]
            .as_ref()
            .map(|client| {
                let player = self.s.h.player(client);
                (player.dim.index() as u64, player.position())
            });
        let (dimension, at) = near.unwrap_or((0, Vec3::new(8.0, -60.0, 8.0)));
        let corner = |random: &mut Random, v: f64| v.floor() as i32 - random.below(size + 3);
        let min = abi::BlockPos {
            x: corner(&mut self.random, at.x) + 2,
            y: at.y.floor() as i32 - self.random.below(3),
            z: corner(&mut self.random, at.z) + 2,
        };
        let area = abi::Area {
            dimension,
            min,
            max: abi::BlockPos {
                x: min.x + size,
                y: min.y + 40,
                z: min.z + size,
            },
        };
        let flags =
            [abi::WATCH_ASK, abi::WATCH_CROSSING, abi::WATCH_ASK][self.random.below(3) as usize];
        self.log.push(format!("watch {id} {area:?} {flags}"));
        let handle = self.master(move |api| api.watch_region(area, flags, id).unwrap());
        self.regions.insert(id, (area, handle));
        if flags == abi::WATCH_ASK && self.random.chance(60) {
            self.log.push(format!("shut {id}"));
            SHUT.lock().unwrap().push(id);
        }
    }

    fn unwatch(&mut self) {
        let nth = self.random.below(self.regions.len().max(1) as i32) as usize;
        let Some((&id, &(_, handle))) = self.regions.iter().nth(nth) else {
            return;
        };
        self.log.push(format!("unwatch {id}"));
        self.master(move |api| api.unwatch_region(handle).unwrap());
        self.regions.remove(&id);
    }

    fn say(&mut self, who: usize, line: String) {
        self.log.push(format!("{} /{line}", NAMES[who]));
        let client = self.people[who].as_ref().unwrap();
        self.s
            .h
            .request(client, PlayRequest::unsigned_command(&line));
    }

    fn act(&mut self, who: usize) {
        if self.people[who].is_none() {
            self.log.push(format!("{} joins", NAMES[who]));
            return self.join(who);
        }
        let client = self.people[who].take().unwrap();
        let player = self.s.h.player(&client);
        let (dim, at, riding) = (player.dim, player.position(), player.riding.vehicle);
        let step = |random: &mut Random| f64::from(random.below(5) - 2) * 0.7;
        let kind = self.random.below(100);
        let mut line = None;
        match kind {
            0..45 => {
                for n in 1..=self.random.below(4) + 1 {
                    let (dx, dz) = (step(&mut self.random), step(&mut self.random));
                    let to = at.add(Vec3::new(dx * f64::from(n), 0.0, dz * f64::from(n)));
                    self.log
                        .push(format!("{} moves {to:?} riding={riding:?}", NAMES[who]));
                    if riding.is_some() {
                        self.s.h.request(
                            &client,
                            PlayRequest::MoveVehicle {
                                position: to,
                                yaw: self.random.below(360) as f32 - 180.0,
                                pitch: 0.0,
                                on_ground: true,
                            },
                        );
                    } else {
                        self.s.h.request(
                            &client,
                            PlayRequest::MovePlayer {
                                position: Some(to),
                                rotation: None,
                                on_ground: true,
                                horizontal_collision: false,
                            },
                        );
                    }
                    // 一个客户端刻只能有一个位置包。 / One position packet per client tick.
                    self.s.h.client_tick_end(&client);
                    if self.random.chance(50) {
                        self.s.h.tick();
                    }
                }
            }
            45..60 => {
                // 坐骑自己动：被水冲、被推。 / The mount moves by itself, carried or pushed.
                let drift = self.random.chance(40);
                let by = Vec3::new(step(&mut self.random), 0.0, step(&mut self.random));
                // 坐到另一个人的船上，两个人一起走。 / Share the other's boat, so that both are carried.
                let shared = self.people[1 - who].as_ref().and_then(|other| {
                    let other = self.s.h.player(other);
                    let near =
                        other.dim == dim && other.position().subtract(at).length_sqr() < 60.0;
                    other.riding.vehicle.filter(|_| near)
                });
                let region = self.s.h.player_region(&client);
                if let Some(boat) = riding.filter(|_| drift) {
                    self.log
                        .push(format!("{}'s boat drifts {by:?}", NAMES[who]));
                    region
                        .entities
                        .with_mut(boat, |boat| boat.position = boat.position.add(by));
                } else if let Some(boat) = shared
                    .filter(|boat| riding.is_none() && region.entities.public_at(*boat).is_some())
                {
                    self.log
                        .push(format!("{} joins the other's boat", NAMES[who]));
                    crate::riding::mount(region, client.id, boat);
                } else if riding.is_some() {
                    self.log.push(format!("{} gets off", NAMES[who]));
                    crate::riding::dismount(region, client.id);
                } else {
                    self.log.push(format!("{} boards", NAMES[who]));
                    let mut boat = Entity::boat(entity_type::OAK_BOAT, Vec3::default());
                    boat.position = at.add(Vec3::new(0.6, 0.0, 0.0));
                    boat.on_ground = true;
                    let boat = region.entities.spawn(boat);
                    crate::riding::mount(region, client.id, boat);
                }
            }
            60..76 => {
                let far = if self.random.chance(30) { 408.0 } else { 8.0 };
                let x = far + step(&mut self.random) * 4.0;
                let z = 8.5 + step(&mut self.random) * 4.0;
                line = Some(format!("tp @s {x} {} {z}", at.y));
            }
            76..84 => {
                let (key, y) = if dim == DimId::Overworld {
                    ("the_nether", 100)
                } else {
                    ("overworld", -60)
                };
                let x = 8 + self.random.below(9);
                line = Some(format!("execute in minecraft:{key} run tp @s {x} {y} 8"));
            }
            84..92 => {
                self.people[who] = Some(client);
                self.say(who, "kill @s".to_owned());
                self.s.ticks(2);
                self.s.h.request(
                    self.people[who].as_ref().unwrap(),
                    PlayRequest::ClientCommand {
                        action: ClientCommandKind::PerformRespawn,
                    },
                );
                return;
            }
            _ => {
                self.log.push(format!("{} leaves", NAMES[who]));
                self.s.h.leave(&client);
                return;
            }
        }
        self.people[who] = Some(client);
        if let Some(line) = line {
            self.say(who, line);
        }
    }

    fn islands(&mut self) {
        let world = &mut self.s.h.world;
        let mut ids: Vec<_> = self
            .people
            .iter()
            .flatten()
            .filter_map(|client| world.islands.island_of_player(client.id))
            .collect();
        // 家岛总是接收的那个。 / The home island always absorbs.
        ids.sort();
        let [a, b] = ids[..] else { return };
        if crate::island::dim_of(a) != DimId::Overworld
            || crate::island::dim_of(b) != DimId::Overworld
        {
            return;
        }
        let partition = world.master.host.partition_mut().expect("多岛");
        if a == b {
            self.log.push("islands part".to_owned());
            partition.force_split(a);
        } else {
            self.log.push("islands join".to_owned());
            if !partition.force_merge(a, b) {
                return;
            }
        }
        world.master.host.take_partition_ops();
        world.settle_islands();
    }
}

fn wander(seed: u64, threads: usize, steps: usize) -> (usize, usize) {
    let turn = turn();
    let mut h = Harness::new_islands(2, threads);
    with_script(&mut h);
    let alice = h.join_and_settle("Alice");
    let mut w = Walk {
        s: Stage {
            h,
            alice,
            next: 1000,
            _turn: turn,
        },
        random: Random(seed),
        people: vec![None, None],
        ledger: BTreeMap::new(),
        regions: BTreeMap::new(),
        next: 1,
        log: vec![format!("seed {seed} threads {threads}")],
        refused: 0,
        heard: 0,
        confirmed: BTreeMap::new(),
    };
    // 旁边站着的那个不进账。 / The bystander is not part of the ledger.
    let alice = w.s.alice.id;
    w.s.h.leave(&w.s.alice);
    w.s.until("旁人走了", |h| {
        h.world.islands.island_of_player(alice).is_none()
    });
    w.s.take();
    for _ in 0..steps {
        for _ in 0..=w.random.below(2) {
            match w.random.below(100) {
                0..18 if w.regions.len() < 9 => w.region(),
                0..26 => w.unwatch(),
                26..29 => {
                    w.listen();
                    SHUT.lock().unwrap().clear();
                    w.log.push("all open".to_owned());
                }
                29..35 => w.islands(),
                _ => {
                    let who = w.random.below(2) as usize;
                    w.act(who);
                }
            }
        }
        w.settle();
        w.check();
    }
    w.s.h.shut_down();
    let people = std::mem::take(&mut w.people);
    drop(people);
    w.check();
    (w.heard, w.refused)
}

#[test]
fn what_the_plugin_hears_always_matches_where_players_are() {
    let runs: u64 = std::env::var("REGION_SEEDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(3);
    let (mut heard, mut refused) = (0, 0);
    for seed in 1..=runs {
        for threads in [0, 2] {
            let (more, no) = wander(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15), threads, 120);
            heard += more;
            refused += no;
        }
    }
    assert!(
        heard > 300 && refused > 5,
        "{heard} heard, {refused} refused"
    );
}
