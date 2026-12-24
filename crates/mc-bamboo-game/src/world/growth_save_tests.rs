//! 随机刻带来的自然生长什么时候存盘：不占每刻的名额，等自动保存那一刻；卸载、`/save-all`
//! 和关服照样写；别的来源的改动照旧很快就写。
//!
//! When growth from random ticks is saved: not at the paced per-tick rate but on the autosave
//! tick, and still by unloads, `/save-all` and shutdown. Any other change is saved soon.

use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::blocks;
use mc_bamboo_world::director::TicketOp;

use super::{
    island_hybrid_tests::block_on_disk,
    tests::{D6TempDir, Harness},
};
use crate::{inbound::PlayerId, island::IslandDrive, save_session::SaveCommand};

const CHUNK: ChunkPos = ChunkPos::new(0, 0);
const PLANT: BlockPos = BlockPos::new(3, -60, 3);
const EDIT: BlockPos = BlockPos::new(9, -60, 9);

/// 接了存档、区块都已经存好的世界；自动保存 300 刻一次。
/// A world with a save and its chunk already written; autosave every 300 ticks.
fn saved_world(tag: &str, drive: IslandDrive) -> (D6TempDir, Harness) {
    let tmp = D6TempDir::new(tag);
    let mut server = Harness::new_loaded_with_save_threads_and_drive(2, &tmp.0, 0, drive);
    server.ensure_loaded(&[CHUNK]);
    save_all(&mut server);
    assert!(block_on_disk(&tmp.0, PLANT).is_some(), "区块先存好");
    let ticks = server.world.master.global.server_ticks();
    server.world.master.global.tick_rate.set_rate(1.0, ticks);
    (tmp, server)
}

fn save_all(server: &mut Harness) {
    let region = server.region();
    region.touch(PLANT);
    server
        .world
        .master
        .global
        .save_requests
        .push(SaveCommand::SaveAll {
            flush: true,
            source: PlayerId(1),
        });
    run(server, 3);
}

fn run(server: &mut Harness, ticks: usize) {
    for _ in 0..ticks {
        server.tick();
    }
    server.world.master.host.flush_io();
}

/// 随机刻写一格。 / A block written by a random tick.
fn grow(server: &mut Harness) {
    let region = server.region();
    region.dirty.set_growing(true);
    region.chunks.set_block(PLANT, blocks::MELON);
    region.touch(PLANT);
    region.dirty.set_growing(false);
}

#[test]
fn growth_waits_for_the_autosave_tick() {
    for drive in [IslandDrive::Lockstep, IslandDrive::Detached] {
        let (tmp, mut server) = saved_world("growth-autosave", drive);
        grow(&mut server);
        run(&mut server, 250);
        assert_ne!(
            block_on_disk(&tmp.0, PLANT),
            Some(blocks::MELON),
            "{drive:?}：长出来的不占每刻的名额"
        );
        run(&mut server, 80);
        assert_eq!(
            block_on_disk(&tmp.0, PLANT),
            Some(blocks::MELON),
            "{drive:?}：自动保存那一刻开始写"
        );
        assert!(!server.region().dirty.growth().contains(&CHUNK));
    }
}

#[test]
fn unloads_full_saves_and_shutdown_write_growth() {
    for drive in [IslandDrive::Lockstep, IslandDrive::Detached] {
        for way in ["unload", "save-all", "shutdown"] {
            let (tmp, mut server) = saved_world("growth-all", drive);
            grow(&mut server);
            run(&mut server, 2);
            assert_ne!(block_on_disk(&tmp.0, PLANT), Some(blocks::MELON));
            match way {
                "unload" => {
                    server.set_reclaim_delay(1);
                    server.world.apply_ticket_ops([TicketOp::Forced {
                        pos: CHUNK,
                        forced: false,
                    }]);
                    run(&mut server, 60);
                    assert!(server.world.islands.island_of_chunk(CHUNK).is_none());
                }
                "save-all" => {
                    server
                        .world
                        .master
                        .global
                        .save_requests
                        .push(SaveCommand::SaveAll {
                            flush: true,
                            source: PlayerId(1),
                        });
                    run(&mut server, 3);
                }
                _ => server.shut_down(),
            }
            assert_eq!(
                block_on_disk(&tmp.0, PLANT),
                Some(blocks::MELON),
                "{drive:?} {way}"
            );
        }
    }
}

/// 同一个区块里别的改动照旧在冷却之内存下，长出来的一起写。
/// Another change in the same chunk is saved within the cooldown, along with the growth.
#[test]
fn an_edit_in_a_growing_chunk_is_saved_soon() {
    for drive in [IslandDrive::Lockstep, IslandDrive::Detached] {
        let (tmp, mut server) = saved_world("growth-edit", drive);
        grow(&mut server);
        let region = server.region();
        region.chunks.set_block(EDIT, blocks::GOLD_BLOCK);
        region.touch(EDIT);
        run(&mut server, 210);
        assert_eq!(block_on_disk(&tmp.0, EDIT), Some(blocks::GOLD_BLOCK));
        assert_eq!(block_on_disk(&tmp.0, PLANT), Some(blocks::MELON));
        assert!(
            !server.region().dirty.growth().contains(&CHUNK),
            "已经一起存下，自动保存时不用再写"
        );
    }
}

/// 真的随机刻：压在石头下的草方块变成泥土算自然生长，排的计划刻也算；同一刻里玩家改的不算。
/// Real random ticks: grass turning to dirt under stone is growth.
#[test]
fn random_ticks_record_growth() {
    let mut server = Harness::new(2);
    let _client = server.join_and_settle("Kitten");
    let chunk = server
        .region()
        .players
        .values()
        .next()
        .expect("在线")
        .chunk_pos();
    let grass = BlockPos::new(chunk.x * 16 + 5, -61, chunk.z * 16 + 5);
    let region = server.region();
    assert_eq!(region.chunks.block(grass), Some(blocks::GRASS_BLOCK));
    region.chunks.set_block(grass.above(), blocks::STONE);
    region.global.block_rules.random_tick_speed = 20_000;
    let _ = region.dirty.take();
    let _ = region.block_ticks.take_dirty();
    crate::interaction::run_random_ticks(region, None);
    assert_eq!(region.chunks.block(grass), Some(blocks::DIRT));
    assert!(region.dirty.growth().contains(&chunk));
    assert!(!region.dirty.pending_contains(chunk));
    region.touch(grass);
    assert!(region.dirty.pending_contains(chunk), "随机刻结束以后照旧");
}
