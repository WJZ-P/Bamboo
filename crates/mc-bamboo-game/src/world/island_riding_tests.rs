//! 几个岛的玩家被命令放上同一辆载具：官方只有一个世界，谁都坐得住。
//!
//! Players of several islands put on the same vehicle by commands: vanilla has one world, so all
//! of them stay on.

use mc_bamboo_blocks::entity::{Entity, mob::MobType};
use mc_bamboo_core::Vec3;
use mc_bamboo_data::packets::play::clientbound;

use super::{
    island_crossing_tests::{first_of, island_of, name_of, run_checked},
    island_split_tests::{Scene, furnish_scene, region_of_player, set_up, with_stack},
    tests::{Client, Harness, frames_with_id},
};
use crate::inbound::Inbound;

/// 三个岛各一名玩家，第二个岛上有一匹骆驼（坐两个人）。
/// A player on each of three islands and a camel, which seats two, on the second.
struct Stage {
    scene: Scene,
    riders: [Client; 3],
    names: [String; 3],
    camel: i32,
}

impl Stage {
    fn new(threads: Option<usize>) -> Self {
        let harness = match threads {
            None => Harness::new_one_island(2),
            Some(threads) => Harness::new_islands(2, threads),
        };
        let mut scene = set_up(32, harness);
        let riders = [0, 1, 2].map(|group| first_of(&scene, group));
        let names = [0, 1, 2].map(|at: usize| name_of(&mut scene, &riders[at]));
        let region = region_of_player(&mut scene.server.world, riders[1].id);
        let at = region.players[&riders[1].id].position();
        let mut camel = Entity::by_mob_type(MobType::Camel, at.add(Vec3::new(2.0, 0.0, 2.0)));
        camel.with_mob(|_, mob| {
            mob.no_ai = true;
        });
        let camel = region.entities.spawn(camel);
        let mut stage = Self {
            scene,
            riders,
            names,
            camel,
        };
        stage.settle(2);
        stage
    }

    fn settle(&mut self, ticks: usize) {
        let online = [&self.riders[0], &self.riders[1], &self.riders[2]];
        run_checked(&mut self.scene, ticks, &online);
    }

    /// 控制台在同一刻里发这几条。 / The console sends these in one tick.
    fn console(&mut self, lines: &[String]) {
        for line in lines {
            self.scene
                .server
                .inbox_sender()
                .send(Inbound::ConsoleCommand(line.clone()))
                .expect("世界还在");
        }
    }

    fn ride(&self, rider: usize) -> String {
        format!("ride {} mount @e[type=camel,limit=1]", self.names[rider])
    }

    /// 这两个人都骑着骆驼，在同一个岛上，先后和上去的一样。
    /// Both ride the camel, on one island, in the order they got on.
    fn assert_both_ride(&mut self, first: usize, second: usize, what: &str) {
        let (a, b) = (&self.riders[first], &self.riders[second]);
        assert_eq!(
            island_of(&self.scene, a),
            island_of(&self.scene, b),
            "{what}"
        );
        assert_eq!(
            island_of(&self.scene, a),
            island_of(&self.scene, &self.riders[1]),
            "{what}：到了骆驼那边"
        );
        let region = region_of_player(&mut self.scene.server.world, a.id);
        assert_eq!(
            region
                .entities
                .public_at(self.camel)
                .expect(what)
                .passengers[..],
            [a.id.0, b.id.0],
            "{what}"
        );
        for rider in [a, b] {
            assert_eq!(
                region.players[&rider.id].riding.vehicle,
                Some(self.camel),
                "{what}"
            );
        }
    }
}

/// 先后上去、同一刻上去、先坐稳了再来一个，后来的都坐得住。
/// One after another, in the same tick, or once the first has settled: the later one stays on.
#[test]
fn riders_of_two_islands_share_a_vehicle() {
    with_stack(|| {
        for threads in [None, Some(0), Some(2)] {
            // 骆驼自己那个岛的人也算一种。 / Someone of the camel's own island is a case too.
            for (first, second) in [(0, 2), (2, 0), (1, 2), (2, 1), (1, 0)] {
                for wait in [0, 1, 2, 12] {
                    let what = format!("{threads:?} {first} {second} 隔 {wait} 刻");
                    let mut stage = Stage::new(threads);
                    if wait == 0 {
                        stage.console(&[stage.ride(first), stage.ride(second)]);
                    } else {
                        stage.console(&[stage.ride(first)]);
                        stage.settle(wait);
                        stage.console(&[stage.ride(second)]);
                    }
                    stage.settle(16);
                    stage.assert_both_ride(first, second, &what);
                }
            }
        }
    });
}

/// 先传送到载具旁边再骑上去，一刻里做完：传送过的人还记在原来的岛上。
/// Teleported beside the vehicle and mounted within one tick: whoever teleported still belongs to
/// the old island.
#[test]
fn riders_teleported_in_the_same_tick_stay_on() {
    with_stack(|| {
        for threads in [None, Some(0), Some(2)] {
            let mut stage = Stage::new(threads);
            let to = |stage: &Stage, rider: usize| {
                format!("tp {} @e[type=camel,limit=1]", stage.names[rider])
            };
            stage.console(&[to(&stage, 0), stage.ride(0), to(&stage, 2), stage.ride(2)]);
            stage.settle(16);
            stage.assert_both_ride(0, 2, &format!("{threads:?}"));
        }
    });
}

/// 坐着两个人的载具被传送到别的岛，两个人都跟着。
/// A vehicle with two riders teleported to another island takes both along.
#[test]
fn a_shared_vehicle_teleports_with_everyone_on_it() {
    with_stack(|| {
        for threads in [None, Some(0), Some(2)] {
            let what = format!("{threads:?}");
            let mut stage = Stage::new(threads);
            stage.console(&[stage.ride(0), stage.ride(1)]);
            stage.settle(16);
            stage.assert_both_ride(0, 1, &what);
            let far = stage.names[2].clone();
            stage.console(&[format!("tp @e[type=camel] {far}")]);
            stage.settle(16);
            let there = island_of(&stage.scene, &stage.riders[2]);
            for rider in [0, 1] {
                let rider = &stage.riders[rider];
                assert_eq!(island_of(&stage.scene, rider), there, "{what}");
                let region = region_of_player(&mut stage.scene.server.world, rider.id);
                assert_eq!(
                    region.players[&rider.id].riding.vehicle,
                    Some(stage.camel),
                    "{what}"
                );
            }
        }
    });
}

/// 换岛的人原来看得见的人和实体，当场从他的客户端里移除；看得见他的人那边也一样。
/// Whoever switches islands has the players and entities they saw removed from their client at
/// once, and is removed for those who saw them.
#[test]
fn switching_islands_to_ride_clears_what_was_in_sight() {
    with_stack(|| {
        for threads in [Some(0), Some(2)] {
            let mut stage = Stage::new(threads);
            let rider = stage.riders[2].clone();
            let region = region_of_player(&mut stage.scene.server.world, rider.id);
            let at = region.players[&rider.id].position();
            let mut cow = Entity::cow(at.add(Vec3::new(2.0, 0.0, 0.0)));
            cow.with_mob(|_, mob| {
                mob.no_ai = true;
            });
            let cow = region.entities.spawn(cow);
            stage.settle(4);
            let region = region_of_player(&mut stage.scene.server.world, rider.id);
            assert!(region.entity_tracking.seen_by(cow).contains(&rider.id));
            furnish_scene(&mut stage.scene);
            let region = region_of_player(&mut stage.scene.server.world, rider.id);
            assert!(region.menus.contains_key(&rider.id) || region.lecterns.has_view(rider.id));
            stage.console(&[stage.ride(1), stage.ride(2)]);
            let mut removed = 0;
            for _ in 0..16 {
                stage.scene.server.tick();
                let frames = rider.take_frames();
                removed += frames_with_id(&frames, clientbound::REMOVE_ENTITIES)
                    .into_iter()
                    .filter(|frame| {
                        let mut body = mc_bamboo_protocol::codec::Reader::new(&frame.body);
                        let count = body.varint().expect("个数");
                        (0..count).any(|_| body.varint().expect("编号") == cow)
                    })
                    .count();
            }
            assert_eq!(removed, 1, "{threads:?}");
            stage.assert_both_ride(1, 2, &format!("{threads:?}"));
            let region = region_of_player(&mut stage.scene.server.world, rider.id);
            assert!(!region.menus.contains_key(&rider.id) && !region.lecterns.has_view(rider.id));
        }
    });
}
