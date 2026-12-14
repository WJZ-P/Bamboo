use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::{BlockState, state::STAGE};
use mc_bamboo_core::{BlockPos, ChunkPos, Direction, Hand, Vec3};
use mc_bamboo_data::{blocks, items};
use std::{path::Path, sync::Mutex};

use super::super::tests::Harness;

/// x 小于零的树整棵拒绝；其余的树只留树苗那一层。
/// Trees with negative x are refused; others keep only the sapling's layer.
struct Arborist(Api);
/// (骨粉标志, 玩家句柄, 原状态是橡树树苗, 列表长度) / (bone meal, player, was a sapling, cells).
static SEEN: Mutex<Vec<(u8, u64, bool, usize)>> = Mutex::new(Vec::new());

impl Plugin for Arborist {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::STRUCTURE_GROW, abi::NORMAL, false, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let EventData::StructureGrow(grow) = event.data else {
            return Ok(());
        };
        let name = self.0.block_name(grow.previous)?;
        let cells = self.0.event_blocks()?;
        assert!(
            cells.iter().any(|c| c.y > grow.pos.y),
            "a tree grows upward"
        );
        SEEN.lock().unwrap().push((
            grow.bonemeal,
            grow.player,
            name == "minecraft:oak_sapling",
            cells.len(),
        ));
        if grow.pos.x < 0 {
            assert_eq!(event.set_cancelled(true), Status::OK);
        } else {
            self.0.retain_event_blocks(|c| c.y <= grow.pos.y)?;
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Arborist, static_when = test);

/// 随机刻和骨粉都走 `TreeGrower.growTree`：整棵拒绝时树苗留着、没有原木；收窄到树苗那一层时
/// 只剩最底下一节原木。骨粉的事件带上玩家。
///
/// Both random ticks and bone meal reach `TreeGrower.growTree`: a refused tree leaves the
/// sapling and no logs; narrowing to the sapling's layer leaves just the bottom log. Bone meal
/// events carry the player.
#[test]
fn an_arborist_refuses_or_trims_trees() {
    let mut h = Harness::new_with_island_threads(2, false, 0);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("arborist", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    h.ensure_loaded(&[
        ChunkPos::new(-1, -1),
        ChunkPos::new(-1, 0),
        ChunkPos::new(0, -1),
        ChunkPos::new(0, 0),
    ]);
    let region = h.region();
    let left = BlockPos::new(-6, 80, 6);
    let right = BlockPos::new(6, 80, 6);
    let grown = BlockState(blocks::OAK_SAPLING).with(STAGE, 1);
    for pos in [left, right] {
        region.chunks.set_block(pos.below(), blocks::DIRT);
        region.chunks.set_block(pos, grown.0);
    }
    let actor = mc_bamboo_blocks::Actor {
        uid: 41,
        uuid: [0; 16],
        position: Vec3::new(6.5, 81.0, 8.5),
        yaw: 0.0,
        head_yaw: 0.0,
        pitch: 0.0,
        secondary_use: false,
        main_hand: items::BONE_MEAL,
        off_hand: items::AIR,
        eye_height: 1.62,
        block_interaction_range: 5.0,
        may_build: true,
        prevents_block_drops: false,
        can_use_game_master_blocks: false,
        text_filtering: false,
        respawn: None,
    };
    {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        // 左边：直接走树苗的 `performBonemeal`，没有骨粉物品，等同随机刻的那一步。
        // Left: the sapling's own `performBonemeal`, as the random tick's step does.
        grown.perform_bonemeal(&mut world, left);
    }
    // 右边：玩家用骨粉，成功率 0.45，多点几次直到长成。
    // Right: a player's bone meal, 45% per use, repeated until the tree grows.
    let hit = mc_bamboo_blocks::BlockHit {
        pos: right,
        face: Direction::Up,
        location: Vec3::new(6.5, 80.5, 6.5),
        inside: false,
    };
    for _ in 0..64 {
        if SEEN.lock().unwrap().len() == 2 {
            break;
        }
        let (mut level, ticks) = region.block_level();
        mc_bamboo_blocks::use_item_on(&mut level, ticks, &actor, Hand::Main, &hit);
    }
    let block = |region: &mut crate::region::Region, pos| region.chunks.block(pos);
    assert_eq!(block(region, left), Some(grown.0));
    assert_eq!(block(region, left.above()), Some(0));
    assert_eq!(block(region, right), Some(blocks::OAK_LOG));
    assert_eq!(block(region, right.above()), Some(0));
    let seen = std::mem::take(&mut *SEEN.lock().unwrap());
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_eq!((seen[0].0, seen[0].1, seen[0].2), (0, 0, true));
    assert_eq!((seen[1].0, seen[1].1, seen[1].2), (1, 42, true));
    assert!(seen.iter().all(|&(.., cells)| cells > 4));
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
