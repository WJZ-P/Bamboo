//! 龙战跟着末地 (0, 0) 区块走（`world/dragon_fight.rs`）的测试：开服时主控持有；(0, 0) 加载进
//! 末地的岛以后对账落到岛上；区块卸载、岛拆掉以后回到主控；存盘写出 `ender_dragon_fight.dat`，
//! 重开以后读回来。改坏确认：主控不对账（[`super::dragon_fight::NO_RECONCILE`]）时龙战留在主控。
//!
//! Tests for the dragon fight following the end's chunk (0, 0): held by the
//! master at start-up, moved to the end island once (0, 0) loads, back to the
//! master when the island goes, saved and read back. Break check: without
//! the reconciliation the fight never leaves the master.

use mc_bamboo_core::{ChunkPos, DimId};

use super::{dragon_fight::NO_RECONCILE, tests::Harness};
use crate::island::IslandDrive;

const ORIGIN: ChunkPos = ChunkPos::new(0, 0);

/// 末地里拥有 (0, 0) 的岛手上有没有龙战；主控手上有没有。
fn holders(server: &Harness) -> (bool, bool) {
    let island = server
        .world
        .islands
        .island_of_chunk_in(DimId::End, ORIGIN)
        .and_then(|id| server.world.islands.get(id))
        .is_some_and(|island| island.region.dragon_fight.is_some());
    (island, server.world.master.dragon_fight.is_some())
}

/// 强制加载末地 (0, 0)，推进到它进了岛再多一刻（对账在下一刻的收包阶段）；返回两边的持有情况。
fn load_origin(server: &mut Harness) -> (bool, bool) {
    server.world.force_chunk_in(DimId::End, ORIGIN, true);
    for _ in 0..64 {
        if server
            .world
            .islands
            .island_of_chunk_in(DimId::End, ORIGIN)
            .is_some()
        {
            break;
        }
        server.tick();
    }
    server.tick();
    holders(server)
}

fn run(root: &std::path::Path, broken: bool) -> (bool, bool, bool) {
    let _ = std::fs::remove_dir_all(root);
    NO_RECONCILE.with(|flag| flag.set(broken));
    let mut server =
        Harness::new_loaded_with_save_threads_and_drive(2, root, 0, IslandDrive::Lockstep);
    assert_eq!(holders(&server), (false, true), "开服时主控持有龙战");
    let gateways = server
        .world
        .master
        .dragon_fight
        .as_ref()
        .expect("主控持有")
        .gateways
        .clone();
    let loaded = load_origin(&mut server);
    // 撤掉强制加载：区块卸载、空岛拆掉以后龙战回到主控。
    server.world.force_chunk_in(DimId::End, ORIGIN, false);
    for _ in 0..200 {
        if server
            .world
            .islands
            .island_of_chunk_in(DimId::End, ORIGIN)
            .is_none()
        {
            break;
        }
        server.tick();
    }
    server.tick();
    let back = holders(&server) == (false, true);
    server.shut_down();
    NO_RECONCILE.with(|flag| flag.set(false));
    // 存盘写在末地的 `data/` 下，重开读回同一组折跃门。
    let file = mc_bamboo_storage::world_dir::WorldDir::new(root)
        .dimension_data_dir(DimId::End)
        .join("ender_dragon_fight.dat");
    let tag = mc_bamboo_storage::world_dir::read_saved_data_at(&file).expect("写出了龙战");
    let reread = crate::dragon_fight::DragonFight::from_tag(&tag, 0, [0; 16]).expect("读得回来");
    assert_eq!(reread.gateways, gateways, "存档里的折跃门顺序");
    (loaded.0 && !loaded.1, back, true)
}

/// (0, 0) 加载进末地的岛以后龙战落到岛上，卸载以后回主控，存盘读回；改坏时留在主控。
#[test]
fn the_dragon_fight_follows_the_end_origin() {
    let root = std::env::temp_dir().join(format!("bamboo-dim-d9-fight-{}", std::process::id()));
    let (on_island, back, _) = run(&root, false);
    assert!(on_island, "(0, 0) 加载以后龙战在末地的岛上");
    assert!(back, "岛没了以后龙战回到主控");
    let (on_island, _, _) = run(&root, true);
    assert!(!on_island, "改坏（不对账）时龙战留在主控，没被抓到");
    let _ = std::fs::remove_dir_all(&root);
}
