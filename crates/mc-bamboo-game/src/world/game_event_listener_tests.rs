//! 游戏事件监听表跟着区块进出世界：读盘交付的幽匿感测体登进表、收回的区块的行删掉，
//! 不监听的方块实体始终不进表。
//!
//! The game event listener table follows chunks in and out of the level: sculk
//! sensors delivered from disk join the table, reclaimed chunks drop their rows,
//! and non-listening block entities never join it.

use mc_bamboo_blocks::{
    BlockState, World,
    behaviour::misc::sculk_entity::SculkSensorEntity,
    game_event::{GameEvent, dispatch::EventContext, registry::ListenerRef},
    world::UPDATE_ALL,
};
use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
use mc_bamboo_data::blocks;

use crate::{
    region::Region,
    world::tests::{D6TempDir, Harness},
};

const CHUNK: ChunkPos = ChunkPos::new(0, 0);
const SENSOR: BlockPos = BlockPos::new(2, -60, 2);
const HOPPER: BlockPos = BlockPos::new(6, -60, 2);

fn registered(region: &Region, pos: BlockPos) -> bool {
    region
        .game_event_listeners
        .contains(pos.chunk(), pos.y >> 4, ListenerRef::BlockEntity(pos))
}

/// 走正式的 `World::set_block`（`on_place` 建方块实体）。
fn place(region: &mut Region, pos: BlockPos, block: u32) {
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        assert!(world.set_block(pos, BlockState(block), UPDATE_ALL));
        world.into_effects()
    };
    crate::interaction::send_effects(region, None, &effects);
    region.touch(pos);
}

/// 在漏斗那一格发一次 `BLOCK_ACTIVATE`，返回感测体记下的候选（事件、源坐标）。
fn activate_near_the_sensor(region: &mut Region) -> Option<(GameEvent, Vec3)> {
    let source = Vec3::new(6.5, -59.5, 2.5);
    {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        world.game_event(
            GameEvent::BlockActivate,
            source,
            EventContext::for_state(BlockState(blocks::HOPPER)),
        );
        drop(world.into_effects());
    }
    region
        .block_entities
        .get::<SculkSensorEntity>(SENSOR)
        .and_then(SculkSensorEntity::candidate)
        .map(|(event, position, _)| (event, position))
}

/// 存盘重开之后，区块交付时（官方 `registerAllBlockEntitiesAfterLevelLoad` /
/// `promotePendingBlockEntity`）幽匿感测体重新登进表，照常收到振动；漏斗两局都不在表里。
///
/// After a save and restart, the delivered chunk registers its sculk sensor
/// again (vanilla `registerAllBlockEntitiesAfterLevelLoad` /
/// `promotePendingBlockEntity`) and it hears vibrations; the hopper is in the
/// table in neither run.
#[test]
fn a_sculk_sensor_read_from_disk_hears_vibrations() {
    let tmp = D6TempDir::new("game-event-listener-reload");
    std::fs::create_dir_all(&tmp.0).expect("temp world dir");
    mc_bamboo_storage::world_dir::WorldDir::new(&tmp.0)
        .create_layout()
        .expect("world layout");

    {
        let mut server = Harness::new_loaded_with_save(2, &tmp.0);
        server.ensure_loaded(&[CHUNK]);
        let region = server.region();
        place(region, SENSOR, blocks::SCULK_SENSOR);
        place(region, HOPPER, blocks::HOPPER);
        assert!(region.block_entities.contains(HOPPER), "漏斗有方块实体");
        assert!(registered(region, SENSOR), "放下的感测体登记");
        assert!(!registered(region, HOPPER), "漏斗不是监听者，不登记");
        region.chunks.finish_light_updates();
        server.tick();
        server.shut_down();
    }

    let mut server = Harness::new_loaded_with_save(2, &tmp.0);
    server.ensure_loaded(&[CHUNK]);
    server.tick();
    let region = server.region();
    assert!(
        region
            .block_entities
            .get::<SculkSensorEntity>(SENSOR)
            .is_some(),
        "感测体读回来了"
    );
    assert!(region.block_entities.contains(HOPPER), "漏斗读回来了");
    assert!(registered(region, SENSOR), "读盘交付的感测体登记");
    assert!(!registered(region, HOPPER), "读盘交付的漏斗不登记");
    assert_eq!(
        activate_near_the_sensor(region),
        Some((GameEvent::BlockActivate, Vec3::new(6.5, -59.5, 2.5))),
        "读回来的感测体照常收到振动"
    );
    server.shut_down();
}

/// 收回区块时这一列的监听者一并删掉（官方整个 `LevelChunk` 连同区段表丢掉），
/// 盒子放回来时按方块实体重新登记。
///
/// Reclaiming a chunk drops its listeners (vanilla drops the whole `LevelChunk`
/// with its section registries); putting the box back registers them again.
#[test]
fn reclaiming_a_chunk_drops_its_listeners_and_delivery_brings_them_back() {
    let mut server = Harness::new_loaded(2);
    server.ensure_loaded(&[CHUNK]);
    let region = server.region();
    place(region, SENSOR, blocks::SCULK_SENSOR);
    place(region, HOPPER, blocks::HOPPER);
    assert!(registered(region, SENSOR));
    assert!(!registered(region, HOPPER));

    region.chunks.finish_light_updates();
    let column = region
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足")
        .remove(&CHUNK)
        .expect("区块盒子在");
    assert!(!registered(region, SENSOR), "收回的区块不留监听者");
    assert!(
        region.game_event_listeners.is_empty(),
        "表里只有这一列的监听者，收回后是空的"
    );

    region.insert_column(CHUNK, column).expect("前提满足");
    assert!(registered(region, SENSOR), "放回来重新登记");
    assert!(!registered(region, HOPPER));
    assert_eq!(
        activate_near_the_sensor(region),
        Some((GameEvent::BlockActivate, Vec3::new(6.5, -59.5, 2.5))),
        "放回来的感测体照常收到振动"
    );
}
