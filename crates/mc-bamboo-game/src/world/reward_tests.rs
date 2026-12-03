//! 验证自然合成产生的奖励在岛之间只交回一次。
//! Verify exactly-once delivery of a natural crafting reward across islands.

use std::sync::{Arc, OnceLock};

use mc_bamboo_core::DimId;

use super::{
    World,
    datapack_tests::WorldDir,
    island_hybrid_tests::{bounded, console, island_of_group, scene},
    island_split_tests::Scene,
};
use crate::{
    advancement_rewards::Remote,
    datapack::{DataGeneration, PackState},
    inbound::PlayerId,
    island::{Borrow, BorrowClass},
};

fn generation() -> Arc<DataGeneration> {
    static DATA: OnceLock<Arc<DataGeneration>> = OnceLock::new();
    Arc::clone(DATA.get_or_init(|| {
        let dir = WorldDir::new("reward-boundary");
        dir.write("datapacks/counter/data/counter/advancement/craft.json",
            r#"{"criteria":{"made":{"trigger":"minecraft:recipe_crafted","conditions":{"recipes":"minecraft:stick"}}},"rewards":{"function":"counter:award"}}"#);
        dir.write("datapacks/counter/data/counter/function/award.mcfunction","function counter:targets {amount:1}");
        dir.write("datapacks/counter/data/counter/function/targets.mcfunction",
            "execute store result score #seen x if entity @a\n$scoreboard players add #runs x $(amount)\nexecute if entity @s run scoreboard players add #self x 1\nexecute if dimension minecraft:overworld run scoreboard players add #origin x 1");
        dir.write("datapacks/counter/data/counter/advancement/local.json",
            r#"{"criteria":{"made":{"trigger":"minecraft:recipe_crafted","conditions":{"recipes":"minecraft:oak_planks"}}},"rewards":{"function":"counter:local"}}"#);
        dir.write("datapacks/counter/data/counter/function/local.mcfunction", "function counter:xp");
        dir.write("datapacks/counter/data/counter/function/xp.mcfunction", "xp add @s 2 points");
        PackState::open(Some(dir.root().join("datapacks")), &Default::default(), 2).unwrap().data
    }))
}

fn install(scene: &mut Scene) {
    let world = &mut scene.server.world;
    world.master.global.packs.data = generation();
    world.publish_global();
    for island in world.islands.parked_mut() {
        crate::advancements::reload(&mut island.region);
    }
}

fn craft(world: &mut World, owner: PlayerId) -> mc_bamboo_world::director::RegionId {
    let island = world.islands.island_of_player(owner).unwrap();
    let region = &mut world.islands.get_mut(island).unwrap().region;
    crate::advancement_triggers::fire(
        region,
        owner,
        "minecraft:recipe_crafted",
        &serde_json::json!({"recipe_id":"minecraft:stick","ingredients":["minecraft:oak_planks"]}),
    );
    assert!(matches!(
        region.remote_advancements.as_slice(),
        [Remote::Reward(_)]
    ));
    island
}

fn score(scene: &Scene, name: &str) -> Option<i32> {
    scene.server.global().scoreboard().score_value(name, "x")
}

#[test]
fn three_islands_deliver_once_at_first_full_borrow_after_removal() {
    bounded(|| {
        let mut scene = scene(61, 4);
        assert_eq!(scene.clients.len(), 3);
        console(&scene, "scoreboard objectives add x dummy");
        for _ in 0..3 {
            scene.server.tick();
        }
        install(&mut scene);
        let victim = island_of_group(&mut scene, 1);
        scene.server.world.stall_island(victim, 2, 8);
        let owner = scene.clients[0].1.id;
        let mut submitted = None;
        let mut landed = None;
        for step in 1..=14 {
            scene.server.tick();
            let world = &mut scene.server.world;
            let tick = world.master.global.server_ticks();
            if step >= 3 && !world.islands.is_parked(victim) && submitted.is_none() {
                let from = craft(world, owner);
                world.route_remote_advancements(from);
                world.master.global.packs.data = Arc::default();
                world.publish_global();
                submitted = Some(tick);
            }
            if submitted.is_some() && !world.islands.is_parked(victim) && landed.is_none() {
                assert_eq!(score(&scene, "#runs"), None);
            } else if submitted.is_some() && landed.is_none() {
                assert_eq!(score(&scene, "#runs"), Some(1));
                landed = Some(tick);
            }
        }
        assert!(landed.unwrap() > submitted.unwrap());
        assert_eq!(
            (
                score(&scene, "#runs"),
                score(&scene, "#seen"),
                score(&scene, "#self"),
                score(&scene, "#origin")
            ),
            (Some(1), Some(3), Some(1), Some(1))
        );
        scene.server.shut_down();
    });
}

#[test]
fn offline_reward_keeps_its_origin_and_runs_for_remaining_players() {
    bounded(|| {
        let mut scene = scene(61, 0);
        console(&scene, "scoreboard objectives add x dummy");
        scene.server.tick();
        install(&mut scene);
        let owner = scene.clients[0].1.id;
        let world = &mut scene.server.world;
        let from = craft(world, owner);
        world.on_leave(owner);
        world.route_remote_advancements(from);
        assert_eq!(
            (
                score(&scene, "#seen"),
                score(&scene, "#runs"),
                score(&scene, "#self"),
                score(&scene, "#origin")
            ),
            (Some(2), Some(1), None, Some(1))
        );
        scene.server.shut_down();
    });
}

#[test]
fn moved_reward_keeps_its_source_dimension_and_finds_the_live_executor() {
    bounded(|| {
        let mut scene = scene(61, 0);
        console(&scene, "scoreboard objectives add x dummy");
        scene.server.tick();
        install(&mut scene);
        let owner = scene.clients[0].1.id;
        let world = &mut scene.server.world;
        let from = craft(world, owner);
        let Remote::Reward(job) = world
            .islands
            .get_mut(from)
            .unwrap()
            .region
            .remote_advancements
            .pop()
            .unwrap()
        else {
            unreachable!()
        };
        world
            .islands
            .get_mut(from)
            .unwrap()
            .region
            .players
            .get_mut(&owner)
            .unwrap()
            .permission_level = 4;
        scene.server.request(
            &scene.clients[0].1,
            mc_bamboo_protocol::packet::play::PlayRequest::unsigned_command(
                "execute in minecraft:the_nether run tp @s 100.5 70 100.5",
            ),
        );
        for _ in 0..6 {
            scene.server.tick();
        }
        let world = &mut scene.server.world;
        let into = world.islands.island_of_player(owner).unwrap();
        assert_eq!(crate::island::dim_of(into), DimId::Nether);
        world.on_master_world(
            into,
            Borrow::World(BorrowClass::Other),
            |global, regions| job.deliver(global, regions),
        );
        assert_eq!(
            (
                score(&scene, "#seen"),
                score(&scene, "#runs"),
                score(&scene, "#self"),
                score(&scene, "#origin")
            ),
            (Some(3), Some(1), Some(1), Some(1))
        );
        scene.server.shut_down();
    });
}

#[test]
fn local_nested_reward_updates_the_player_before_the_island_returns() {
    bounded(|| {
        let mut scene = scene(61, 4);
        install(&mut scene);
        let owner = scene.clients[0].1.id;
        let world = &mut scene.server.world;
        let from = world.islands.island_of_player(owner).unwrap();
        let region = &mut world.islands.get_mut(from).unwrap().region;
        assert!(region.global.functions_on_islands);
        let before = region.players[&owner].experience.total;
        crate::advancement_triggers::fire(
            region,
            owner,
            "minecraft:recipe_crafted",
            &serde_json::json!({"recipe_id":"minecraft:oak_planks","ingredients":["minecraft:oak_log"]}),
        );
        assert_eq!(region.players[&owner].experience.total, before + 2);
        assert!(region.remote_advancements.is_empty());
        scene.server.shut_down();
    });
}
