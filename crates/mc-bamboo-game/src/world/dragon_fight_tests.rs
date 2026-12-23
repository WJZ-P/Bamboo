//! 龙战跟着末地 (0, 0) 区块走（`world/dragon_fight.rs`）的测试：开服时主控持有；(0, 0) 加载进
//! 末地的岛以后对账落到岛上；区块卸载、岛拆掉以后回到主控；存盘写出 `ender_dragon_fight.dat`，
//! 重开以后读回来。改坏确认：主控不对账（[`super::dragon_fight::NO_RECONCILE`]）时龙战留在主控。
//!
//! Tests for the dragon fight following the end's chunk (0, 0): held by the
//! master at start-up, moved to the end island once (0, 0) loads, back to the
//! master when the island goes, saved and read back. Break check: without
//! the reconciliation the fight never leaves the master.

use mc_bamboo_blocks::entity::{Entity, end_crystal, mob::MobType};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};

use super::{dragon_fight::NO_RECONCILE, tests::Harness};
use crate::{
    dragon_fight::{DragonFight, RespawnStage},
    island::IslandDrive,
    region::Region,
};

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

/// 末地的岛拿着龙战，主世界另有几个岛。 / The end's island has the fight; the overworld has several.
struct Arena {
    server: Harness,
}

impl Arena {
    fn new(joined: bool) -> Self {
        let mut server = Harness::new_islands(2, 0);
        server.join_and_settle("kitten");
        server.world.force_chunk_in(DimId::End, ORIGIN, true);
        for x in 1..4 {
            let chunk = ChunkPos::new(x * 40, 40);
            server.world.force_chunk_in(DimId::Overworld, chunk, true);
        }
        for _ in 0..20 {
            server.tick();
        }
        let islands = &mut server.world.islands;
        islands.borrow_all_islands = joined;
        assert!(islands.len() >= 4, "{} 个岛", islands.len());
        let mut arena = Self { server };
        assert_eq!(holders(&arena.server), (true, false));
        // 刚接手的龙战要等竞技场加载好才扫描，这里直接当它扫过了。
        // A fresh fight waits for the arena before scanning; take that as done.
        arena.fight().needs_state_scanning = false;
        arena
    }

    fn region(&mut self, dim: DimId, chunk: ChunkPos) -> &mut Region {
        let islands = &mut self.server.world.islands;
        let id = islands.island_of_chunk_in(dim, chunk).expect("加载了");
        &mut islands.get_mut(id).expect("在表里").region
    }

    fn fight(&mut self) -> &mut DragonFight {
        let region = self.region(DimId::End, ORIGIN);
        region.dragon_fight.as_mut().expect("龙战在主岛上")
    }

    /// 在这个区块上放一个带标签的实体。 / Put a tagged entity on this chunk.
    fn place(&mut self, dim: DimId, chunk: ChunkPos, tag: &str, mut entity: Entity) -> [u8; 16] {
        entity.tags_mut().push(tag.into());
        let region = self.region(dim, chunk);
        let uid = region.entities.spawn(entity);
        region.entities.public_at(uid).expect("刚放下").uuid
    }

    /// 发一条控制台命令跑一刻，返回拼了几次、是不是全部拼起来。
    /// Run one console command for a tick; returns how often islands were joined and whether all
    /// were.
    fn console(&mut self, line: &str) -> (usize, bool) {
        let islands = &mut self.server.world.islands;
        islands.unified = 0;
        islands.last_fallback = false;
        let sender = self.server.inbox_sender();
        sender
            .send(crate::inbound::Inbound::ConsoleCommand(line.to_owned()))
            .expect("世界还在");
        self.server.tick();
        let islands = &self.server.world.islands;
        (islands.unified, islands.last_fallback)
    }

    /// 龙战的状态、出口门中心那一列，和末地里剩什么实体。
    /// The fight's state, the column at the exit portal and the entities left in the end.
    fn state(&mut self) -> String {
        let fight = self.fight();
        let fight = format!(
            "{:?} 水晶 {} 重生 {:?} {:?} 血条 {}",
            fight.to_tag(),
            fight.alive_crystals,
            fight.respawn_stage,
            fight.respawn_time,
            fight.boss.visible
        );
        let region = self.region(DimId::End, ORIGIN);
        let column: Vec<_> = (0..128)
            .filter_map(|y| region.chunks.block(BlockPos::new(0, y, 0)))
            .collect();
        let entities: Vec<_> = region
            .entities
            .iter_public()
            .filter(|public| !public.removed)
            .map(|public| public.kind.entity_type())
            .collect();
        format!("{fight}\n{column:?}\n{entities:?}")
    }
}

/// 杀末影龙和末影水晶一个岛都不拼：末地里它和龙战在同一个岛上，别的维度没有龙战。结果和把全部岛
/// 拼起来一样。
///
/// Killing a dragon or an end crystal joins no islands: in the end it shares the fight's island and
/// other dimensions have no fight. The outcome is that of joining every island.
#[test]
fn killing_dragons_and_crystals_joins_no_islands() {
    super::island_split_tests::with_stack(|| {
        let crystal = |chunk: ChunkPos| {
            end_crystal::entity(Vec3::new(
                f64::from(chunk.x * 16) + 3.5,
                100.0,
                f64::from(chunk.z * 16) + 8.5,
            ))
        };
        let run = |joined: bool| {
            let mut out = Vec::new();
            let mut note = |arena: &mut Arena, line: &str| {
                let joins = arena.console(line);
                if !joined {
                    assert_eq!(joins, (0, false), "{line}");
                }
                out.push(format!("{line}：{}", arena.state()));
            };
            let mut arena = Arena::new(joined);
            // 不是重生用的水晶：重新数一遍。 / Not a respawn crystal: recounted.
            for line in ["kill @e[tag=one]", "damage @e[tag=one,limit=1] 1"] {
                arena.place(DimId::End, ORIGIN, "one", crystal(ORIGIN));
                arena.fight().alive_crystals = 99;
                note(&mut arena, line);
                assert_eq!(arena.fight().alive_crystals, 0);
            }
            // 主世界的水晶没有龙战。 / A crystal in the overworld has no fight.
            let far = ChunkPos::new(80, 40);
            arena.place(DimId::Overworld, far, "two", crystal(far));
            arena.fight().alive_crystals = 99;
            note(&mut arena, "kill @e[tag=two]");
            assert_eq!(arena.fight().alive_crystals, 99);
            assert!(
                !arena
                    .region(DimId::Overworld, far)
                    .entities
                    .iter_public()
                    .any(|public| !public.removed),
                "水晶没了"
            );
            // 重生用的水晶：中止重生。 / A respawn crystal: the respawn is aborted.
            let uuid = arena.place(DimId::End, ORIGIN, "three", crystal(ORIGIN));
            let fight = arena.fight();
            fight.dragon_killed = true;
            fight.respawn_stage = Some(RespawnStage::Start);
            fight.respawn_crystals = vec![uuid];
            note(&mut arena, "kill @e[tag=three]");
            assert_eq!(arena.fight().respawn_stage, None);

            let mut arena = Arena::new(joined);
            let dragon = Entity::by_mob_type(MobType::EnderDragon, Vec3::new(8.5, 100.0, 8.5));
            let uuid = arena.place(DimId::End, ORIGIN, "four", dragon);
            let fight = arena.fight();
            fight.dragon_uuid = Some(uuid);
            fight.boss.visible = true;
            note(&mut arena, "kill @e[tag=four]");
            let fight = arena.fight();
            assert!(fight.dragon_killed && fight.exit_portal_location.is_some());
            out
        };
        for (joined, seated) in run(true).into_iter().zip(run(false)) {
            assert_eq!(joined, seated);
        }
    });
}
