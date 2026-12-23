//! 坐骑带着人走也按走路那样报 12 和 13：能记、能拦，报的位置一直接得上。
//! Being carried by a mount is reported like walking, through events 12 and 13: it can be
//! tracked and refused, and the reported positions always join up.

use super::super::tests::{Client, Harness};
use super::*;
use crate::command::select::Target;
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::{Entity, minecart::MinecartKind, mob::MobType};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{blocks, items, packets::play::clientbound, registries::entity_type};
use mc_bamboo_protocol::{
    codec::Reader,
    item::ItemStack,
    packet::play::{EquipmentSlot, GameMode},
};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// 不让去的地方。 / Where riders may not go.
#[derive(Clone, Copy)]
enum Rule {
    Open,
    /// 这名玩家（零是谁都算）不许到 `x` 以东。 / This player, or anyone for zero, may not reach `x`.
    West(u64, i32),
    /// 只许待在这一格。 / Only this cell is allowed.
    Only([i32; 3]),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Seen {
    Block([i32; 3], [i32; 3], bool),
    Chunk(i32, i32),
    /// 上车为真。 / True for getting on.
    Ride(bool),
    Quit,
}

static RULE: Mutex<Rule> = Mutex::new(Rule::Open);
static SEEN: Mutex<Vec<(u64, Seen)>> = Mutex::new(Vec::new());
static TURN: Mutex<()> = Mutex::new(());

struct Border;

fn cell(at: abi::Location) -> [i32; 3] {
    [at.x, at.y, at.z].map(|v| v.floor() as i32)
}

impl Plugin for Border {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [
            abi::MOVE_BLOCK,
            abi::MOVE_CHUNK,
            abi::ENTITY_RIDE,
            abi::PLAYER_QUIT,
        ] {
            reg.event(kind, abi::NORMAL, false, 0)?;
        }
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let seen = match event.data {
            EventData::MoveBlock(e) => {
                let to = cell(e.to);
                let refused = match *RULE.lock().unwrap() {
                    Rule::Open => false,
                    Rule::West(who, x) => (who == 0 || who == e.player) && to[0] >= x,
                    Rule::Only(cell) => to != cell,
                };
                event.set_cancelled(refused);
                Seen::Block(cell(e.from), to, refused)
            }
            EventData::MoveChunk(e) => {
                let chunk = |at: abi::Location| (at.x.floor() as i32) >> 4;
                Seen::Chunk(chunk(e.from), chunk(e.to))
            }
            EventData::EntityRide(e) => Seen::Ride(e.mounting != 0),
            EventData::Quit => Seen::Quit,
            _ => return Ok(()),
        };
        SEEN.lock().unwrap().push((event.player, seen));
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Border, static_when = test);

struct Lane {
    h: Harness,
    alice: Client,
    bob: Client,
    /// 爱丽丝进服时站的地方；坐骑从东边一格出发。
    /// Where Alice joined; mounts start one block to the east.
    at: Vec3,
    _turn: MutexGuard<'static, ()>,
}

impl Lane {
    fn new(threads: usize) -> Self {
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        *RULE.lock().unwrap_or_else(PoisonError::into_inner) = Rule::Open;
        let mut h = Harness::new_islands(2, threads);
        super::install_fixture(&mut h, bamboo_plugin_v1);
        let alice = h.join_and_settle("Alice");
        let bob = h.join_and_settle("Bob");
        let at = h.player(&alice).position();
        let mut lane = Self {
            h,
            alice,
            bob,
            at,
            _turn: turn,
        };
        for id in [lane.alice.id, lane.bob.id] {
            let player = lane.region().players.get_mut(&id).unwrap();
            player.game_mode = GameMode::Survival;
        }
        lane.take();
        lane
    }

    fn region(&mut self) -> &mut crate::region::Region {
        self.h.player_region(&self.alice)
    }

    fn spawn(&mut self, mut entity: Entity, east: f64) -> i32 {
        entity.position = self.at.add(Vec3::new(east, 0.0, 0.0));
        entity.on_ground = true;
        entity.with_mob(|_, mob| {
            mob.no_ai = true;
            mob.equipment
                .set(EquipmentSlot::Saddle, ItemStack::new(items::SADDLE, 1));
        });
        self.region().entities.spawn(entity)
    }

    /// 坐上去，并确认座位那次传送。 / Get on and confirm the seat's position sync.
    fn mount(&mut self, bob: bool, vehicle: i32) -> bool {
        let id = if bob { self.bob.id } else { self.alice.id };
        crate::riding::mount(self.region(), id, vehicle);
        self.confirm();
        self.h.tick();
        self.region().players[&id].riding.vehicle == Some(vehicle)
    }

    fn confirm(&mut self) {
        for client in [&self.alice, &self.bob] {
            let player = self.h.player(client);
            if let Some(at) = player.teleport.awaiting_position {
                self.h.request(
                    client,
                    PlayRequest::AcceptTeleportation {
                        id: player.teleport.latest_id,
                        x: at.x,
                        y: at.y,
                        z: at.z,
                        yaw: player.yaw,
                        pitch: player.pitch,
                    },
                );
            }
        }
    }

    fn drive(&mut self, x: f64) {
        self.steer(x, -90.0);
    }

    fn steer(&mut self, x: f64, yaw: f32) {
        let position = Vec3::new(x, self.at.y, self.at.z);
        self.h.request(
            &self.alice,
            PlayRequest::MoveVehicle {
                position,
                yaw,
                pitch: 0.0,
                on_ground: true,
            },
        );
    }

    /// 这段时间里爱丽丝被拉回到的坐骑位置。 / Where Alice's mount was snapped back to, if it was.
    fn snapped_back(&self) -> Option<f64> {
        self.alice
            .take_frames()
            .iter()
            .rfind(|frame| frame.id == clientbound::MOVE_VEHICLE)
            .map(|frame| Reader::new(&frame.body).f64().unwrap())
    }

    fn mount_x(&mut self, vehicle: i32) -> f64 {
        self.region()
            .entities
            .public_at(vehicle)
            .unwrap()
            .position
            .x
    }

    fn x(&self, client: &Client) -> i32 {
        self.h.player(client).position().x.floor() as i32
    }

    fn take(&mut self) -> Vec<(u64, Seen)> {
        std::mem::take(&mut SEEN.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// 这名玩家换格的 `(从, 到, 被拒)`，只看东西向。
    /// One player's cell changes as `(from, to, refused)` along x.
    fn steps(&mut self, client: PlayerId) -> Vec<(i32, i32, bool)> {
        let who = crate::plugin::handle(client);
        self.take()
            .into_iter()
            .filter_map(|(player, seen)| match seen {
                Seen::Block(from, to, refused) if player == who && from[0] != to[0] => {
                    Some((from[0], to[0], refused))
                }
                _ => None,
            })
            .collect()
    }
}

/// 骑手自己开的船和马：每进一格问一次，跨区块再问 13，从上船那一步起首尾相接；不许去的那格
/// 进不去，坐骑停在上一步，客户端被拉回，人还在原来那格。
///
/// A boat and a horse driven by their rider: one question per cell plus event 13 per chunk,
/// joined end to end from boarding on. The refused cell is never entered: the mount stays at
/// the last step, the client is snapped back and the rider stays in the old cell.
#[test]
fn a_driven_mount_is_asked_about_every_cell() {
    for threads in [0, 2] {
        for horse in [false, true] {
            let mut lane = Lane::new(threads);
            let mount = if horse {
                Entity::by_mob_type(MobType::Horse, Vec3::default())
            } else {
                Entity::boat(entity_type::OAK_BOAT, Vec3::default())
            };
            let mount = lane.spawn(mount, 1.0);
            *RULE.lock().unwrap() = Rule::West(0, 18);
            assert!(lane.mount(false, mount));
            lane.snapped_back();

            let mut x = lane.mount_x(mount);
            let back = loop {
                x += 0.5;
                assert!(x < 20.0, "没拦住 / never refused");
                lane.drive(x);
                lane.h.tick();
                if let Some(back) = lane.snapped_back() {
                    break back;
                }
            };
            assert_eq!((x, back), (18.0, 17.5));
            // 顶着边界再开，还是进不去。 / Pushing on against the border changes nothing.
            for _ in 0..3 {
                lane.drive(18.0);
                lane.h.tick();
                assert_eq!(lane.snapped_back(), Some(17.5));
            }
            assert_eq!((lane.mount_x(mount), lane.x(&lane.alice)), (17.5, 17));

            let who = crate::plugin::handle(lane.alice.id);
            let seen = lane.take();
            let chunks: Vec<_> = seen
                .iter()
                .filter(|(_, seen)| matches!(seen, Seen::Chunk(..)))
                .collect();
            assert_eq!(chunks, [&(who, Seen::Chunk(0, 1))]);
            SEEN.lock().unwrap().extend(seen);
            let mut want: Vec<_> = (8..17).map(|x| (x, x + 1, false)).collect();
            want.extend([(17, 18, true); 4]);
            assert_eq!(lane.steps(lane.alice.id), want, "horse {horse}");

            // 同一刻两个包：第二个从第一个到的地方算起。
            // Two packets in one tick: the second starts where the first one ended.
            *RULE.lock().unwrap() = Rule::Open;
            lane.drive(18.5);
            lane.drive(19.5);
            lane.h.tick();
            assert_eq!(
                lane.steps(lane.alice.id),
                [(17, 18, false), (18, 19, false)]
            );
            assert_eq!(lane.x(&lane.alice), 19);
            lane.h.shut_down();
        }
    }
}

/// 一条船两个人，后座的那位不许去：整条船停下。同一个包里前座已经问过、通过了，给他补报一次
/// 回来，插件记的位置还对得上。
///
/// Two people in a boat and the one behind is refused: the boat stops. The front seat was
/// asked and allowed within the same packet, so their return is reported and the position
/// plugins track still holds.
#[test]
fn one_refused_passenger_stops_the_boat_for_everyone() {
    for threads in [0, 2] {
        let mut lane = Lane::new(threads);
        let boat = lane.spawn(Entity::boat(entity_type::OAK_BOAT, Vec3::default()), 1.0);
        lane.region().entities.with_mut(boat, |e| e.y_rot = -90.0);
        assert!(lane.mount(false, boat) && lane.mount(true, boat));
        lane.drive(17.5);
        for _ in 0..2 {
            lane.h.tick();
        }
        // 前座在 17.7，后座在 16.9。 / The front seat is at 17.7, the back seat at 16.9.
        assert_eq!((lane.x(&lane.alice), lane.x(&lane.bob)), (17, 16));
        lane.take();
        *RULE.lock().unwrap() = Rule::West(crate::plugin::handle(lane.bob.id), 18);
        for x in [18.5, 19.5] {
            lane.drive(x);
            lane.h.tick();
        }
        assert_eq!(lane.mount_x(boat), 18.5);
        assert_eq!((lane.x(&lane.alice), lane.x(&lane.bob)), (18, 17));
        let seen = lane.take();
        SEEN.lock().unwrap().extend(seen.iter().copied());
        assert_eq!(lane.steps(lane.bob.id), [(16, 17, false), (17, 18, true)]);
        SEEN.lock().unwrap().extend(seen);
        assert_eq!(
            lane.steps(lane.alice.id),
            [(17, 18, false), (18, 19, false), (19, 18, false)]
        );
        // 原地掉头会把后座甩到前面去：不许时朝向也退回。
        // Turning around on the spot swings the back seat to the front: a refusal undoes the turn.
        lane.steer(18.5, 90.0);
        lane.h.tick();
        assert_eq!(lane.steps(lane.bob.id), [(17, 19, true)]);
        let boat = lane.region().entities.public_at(boat).unwrap();
        assert_eq!((boat.position.x, boat.yaw), (18.5, -90.0));
        lane.h.shut_down();
    }
}

/// 不归骑手开的坐骑：轨道上的矿车，和被别的东西推着走的船、马。每进一格问一次；不许去时坐骑
/// 退回上一刻的地方停下，人留在原来那格。
///
/// Mounts the rider does not drive: a minecart on rails, and a boat or horse shoved along by
/// something else. One question per cell; a refusal puts the mount back where it was a tick
/// ago, stopped, with the rider in the old cell.
#[test]
fn a_mount_that_moves_by_itself_stops_at_the_border() {
    for threads in [0, 2] {
        let mut lane = Lane::new(threads);
        let rail =
            mc_bamboo_worldgen::feature::state::with_property(blocks::RAIL, "shape", "east_west")
                .unwrap();
        for east in 1..12 {
            let pos = BlockPos::containing(lane.at.add(Vec3::new(f64::from(east), 0.0, 0.0)));
            lane.region().chunks.set_block(pos, rail);
        }
        let cart = lane.spawn(
            Entity::minecart(MinecartKind::Rideable, Vec3::default()),
            1.0,
        );
        *RULE.lock().unwrap() = Rule::West(0, 13);
        assert!(lane.mount(false, cart));
        lane.region()
            .entities
            .with_mut(cart, |cart| cart.delta = Vec3::new(0.4, 0.0, 0.0));
        for _ in 0..40 {
            lane.h.tick();
            assert!(lane.mount_x(cart) < 13.0);
        }
        let stopped = lane.region().entities.public_at(cart).unwrap();
        assert_eq!(stopped.delta, Vec3::default());
        assert!(stopped.position.x > 12.0);
        assert_eq!(lane.x(&lane.alice), 12);
        let want: Vec<_> = (8..13).map(|x| (x, x + 1, x == 12)).collect();
        assert_eq!(lane.steps(lane.alice.id), want);
        lane.h.shut_down();
        drop(lane);

        for horse in [false, true] {
            let mut lane = Lane::new(threads);
            let mount = if horse {
                Entity::by_mob_type(MobType::Horse, Vec3::default())
            } else {
                Entity::boat(entity_type::OAK_BOAT, Vec3::default())
            };
            let mount = lane.spawn(mount, 1.0);
            assert!(lane.mount(false, mount));
            lane.snapped_back();
            lane.take();
            *RULE.lock().unwrap() = Rule::West(0, 10);
            for _ in 0..3 {
                lane.region().entities.with_mut(mount, |mount| {
                    mount.position.x += 0.4;
                    mount.delta.x = 0.4;
                });
                lane.h.tick();
            }
            // 被这样留住的骑手不算在飞。 / A rider held back like this is not flying.
            let id = lane.alice.id;
            let riding = &mut lane.region().players.get_mut(&id).unwrap().riding;
            (riding.client_vehicle_floating, riding.floating_ticks) = (true, 60);
            lane.region()
                .entities
                .with_mut(mount, |mount| mount.position.x += 0.4);
            lane.h.tick();
            let riding = &lane.region().players[&id].riding;
            assert_eq!(
                (riding.client_vehicle_floating, riding.floating_ticks),
                (false, 0)
            );
            // 9.5 → 9.9，再一下就出格：退回 9.9，之后每次都退回。
            // 9.5 → 9.9; the next shove leaves the cell and is undone, as is every later one.
            assert!((lane.mount_x(mount) - 9.9).abs() < 1.0e-9);
            assert_eq!(lane.x(&lane.alice), 9);
            assert_eq!(lane.steps(lane.alice.id), [(9, 10, true); 3]);
            // 开它的客户端自己算位置，得告诉它退回来了。
            // The driving client works the position out itself, so it has to be told.
            assert!((lane.snapped_back().unwrap() - 9.9).abs() < 1.0e-9);
            lane.h.shut_down();
        }
    }
}

/// 上坐骑和下坐骑也会换格：座位不许去就坐不上（46 的「上」有「下」配着），落点不许去就在座位上
/// 下来。`/ride` 一样。
///
/// Getting on and off changes cells too: a refused seat keeps the player off (event 46 reports
/// getting off after getting on), and a refused landing spot leaves them at the seat. `/ride`
/// does the same.
#[test]
fn getting_on_and_off_asks_about_the_other_cell() {
    for threads in [0, 2] {
        for command in [false, true] {
            let mut lane = Lane::new(threads);
            let boat = lane.spawn(Entity::boat(entity_type::OAK_BOAT, Vec3::default()), 2.0);
            let id = lane.alice.id;
            let who = crate::plugin::handle(id);
            let start = cell(abi::Location {
                x: lane.at.x,
                y: lane.at.y,
                z: lane.at.z,
                ..Default::default()
            });
            let get_on = |lane: &mut Lane| {
                if command {
                    let target = Target::Player(id);
                    crate::command::ride::force_mount(lane.region(), target, boat);
                    lane.region().players[&id].riding.vehicle == Some(boat)
                } else {
                    lane.mount(false, boat)
                }
            };

            *RULE.lock().unwrap() = Rule::Only(start);
            assert!(!get_on(&mut lane));
            assert_eq!(lane.h.player(&lane.alice).position(), lane.at);
            let seat = [start[0] + 2, start[1], start[2]];
            let seat = match lane.take()[..] {
                [
                    (a, Seen::Ride(true)),
                    (b, Seen::Block(from, to, true)),
                    (c, Seen::Ride(false)),
                ] if [a, b, c] == [who; 3] && from == start && to[0] == seat[0] => to,
                ref other => panic!("{other:?}"),
            };

            *RULE.lock().unwrap() = Rule::Open;
            assert!(get_on(&mut lane));
            lane.h.tick();
            assert_eq!(
                lane.take(),
                [
                    (who, Seen::Ride(true)),
                    (who, Seen::Block(start, seat, false))
                ]
            );

            for rule in [Rule::Only(seat), Rule::Open] {
                *RULE.lock().unwrap() = rule;
                let before = lane.h.player(&lane.alice).position();
                crate::riding::dismount(lane.region(), id);
                let after = lane.h.player(&lane.alice).position();
                let landed = cell(abi::Location {
                    x: after.x,
                    y: after.y,
                    z: after.z,
                    ..Default::default()
                });
                assert_eq!(lane.region().players[&id].riding.vehicle, None);
                let refused = matches!(rule, Rule::Only(_));
                let seen = lane.take();
                assert_eq!(seen[0], (who, Seen::Ride(false)));
                let [(_, Seen::Block(from, to, stopped))] = seen[1..] else {
                    panic!("{seen:?}");
                };
                assert_eq!((from, stopped), (seat, refused));
                assert_ne!(to, seat);
                if refused {
                    assert_eq!(after, before);
                    *RULE.lock().unwrap() = Rule::Open;
                    assert!(get_on(&mut lane));
                    lane.take();
                } else {
                    assert_eq!(landed, to);
                }
            }
            lane.h.shut_down();
        }
    }
}

/// 骑着东西下线：`PlayerQuit` 之后只剩 46 的「下」，不再说他走进了哪一格，插件按人记的东西
/// 才不会又长出来。同车的人还在时也一样。
///
/// Leaving while riding: after `PlayerQuit` only event 46 reports getting off. No cell change
/// follows, so what a plugin keeps per player does not come back. The same with someone else
/// still aboard.
#[test]
fn a_rider_who_leaves_is_not_reported_moving_again() {
    for threads in [0, 2] {
        for (horse, shared) in [(false, false), (true, false), (false, true)] {
            let mut lane = Lane::new(threads);
            let mount = if horse {
                Entity::by_mob_type(MobType::Horse, Vec3::default())
            } else {
                Entity::boat(entity_type::OAK_BOAT, Vec3::default())
            };
            let mount = lane.spawn(mount, 1.0);
            assert!(lane.mount(true, mount));
            if shared {
                assert!(lane.mount(false, mount));
            }
            lane.h.tick();
            lane.take();
            lane.h.leave(&lane.bob);
            for _ in 0..3 {
                lane.h.tick();
            }
            let bob = crate::plugin::handle(lane.bob.id);
            let seen = lane.take();
            let about_bob: Vec<_> = seen.iter().filter(|(who, _)| *who == bob).collect();
            assert_eq!(
                about_bob,
                [&(bob, Seen::Quit), &(bob, Seen::Ride(false))],
                "horse {horse}, shared {shared}"
            );
            lane.h.shut_down();
        }
    }
}

/// 骑着马跳起来撞上插件的边界，还一直按着前进：停在半空的是服务端，不算他在飞，不能踢。
/// 被拉回的客户端每次都原地回一个包，那个包也不算。放行以后真悬着的照旧踢。
///
/// A horse jumps into a plugin's border with forward held down. The server keeps it in mid-air,
/// so the rider is not flying and is not kicked, nor for the packet a client answers every
/// snap-back with. Once allowed, really hovering still gets kicked.
#[test]
fn a_mount_held_in_the_air_by_a_refusal_is_not_flying() {
    for threads in [0, 2] {
        let mut lane = Lane::new(threads);
        let horse = lane.spawn(Entity::by_mob_type(MobType::Horse, Vec3::default()), 1.0);
        assert!(lane.mount(false, horse));
        let (x, z) = (lane.mount_x(horse), lane.at.z);
        let ride = |lane: &mut Lane, x: f64, y: f64| {
            lane.h.request(
                &lane.alice,
                PlayRequest::MoveVehicle {
                    position: Vec3::new(x, y, z),
                    yaw: -90.0,
                    pitch: 0.0,
                    on_ground: false,
                },
            );
        };
        let mut y = lane.at.y;
        for _ in 0..4 {
            y += 0.275;
            ride(&mut lane, x, y);
            lane.h.tick();
        }
        let floating = |lane: &mut Lane| {
            let id = lane.alice.id;
            lane.region().players[&id].riding.client_vehicle_floating
        };
        assert!(floating(&mut lane), "离地了 / off the ground");

        *RULE.lock().unwrap() = Rule::West(0, x.floor() as i32 + 1);
        lane.snapped_back();
        for _ in 0..200 {
            ride(&mut lane, x + 1.0, y - 0.08);
            lane.h.tick();
            assert_eq!(lane.snapped_back(), Some(x));
            ride(&mut lane, x, y);
        }
        lane.h.tick();
        assert!(!lane.alice.is_closed(), "threads {threads}");

        *RULE.lock().unwrap() = Rule::Open;
        for _ in 0..100 {
            ride(&mut lane, x, y);
            lane.h.tick();
        }
        assert!(lane.alice.is_closed(), "threads {threads}");
        lane.h.shut_down();
    }
}
