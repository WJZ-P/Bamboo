use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::{
    BlockState, HopperEntity, behaviour::machines::FurnaceEntity, state::FACING_HOPPER,
    world::UPDATE_ALL,
};
use mc_bamboo_core::{BlockPos, ChunkPos, Direction};
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::item::ItemStack;
use std::{path::Path, sync::Mutex};

use super::super::tests::Harness;

/// 把每个燃料的燃烧刻数改成 100、每件的冶炼时长改成 50，拒绝所有漏斗搬运。
/// Rewrites every fuel's burn ticks to 100 and every smelt to 50 ticks, and refuses every
/// hopper move.
struct Stoker(Api);
/// (事件, 物品, 官方数值或数量) / (event, item, vanilla amount or count).
static SEEN: Mutex<Vec<(u16, i32, i32)>> = Mutex::new(Vec::new());

static SEARCHES: Mutex<Vec<(u8, u8)>> = Mutex::new(Vec::new());

impl Plugin for Stoker {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::FURNACE_BURN, abi::NORMAL, false, 0)?;
        reg.event(abi::COOK_START, abi::NORMAL, false, 0)?;
        reg.event(abi::INVENTORY_SEARCH, abi::NORMAL, false, 0)?;
        reg.event(abi::INVENTORY_MOVE_ITEM, abi::NORMAL, false, 0)?;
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
            EventData::FurnaceBurn(burn) => {
                let amount = self.0.event_amount()?;
                assert_eq!(amount, burn.burn_time);
                assert_eq!(self.0.set_event_amount(-1), Err(Status::INVALID));
                self.0.set_event_amount(100)?;
                assert_eq!(self.0.event_amount()?, 100);
                SEEN.lock()
                    .unwrap()
                    .push((abi::FURNACE_BURN, burn.fuel, amount));
            }
            EventData::CookStart(start) => {
                // 不可取消。 / Not cancellable.
                assert_eq!(event.set_cancelled(true), Status::INVALID);
                assert_eq!(self.0.set_event_amount(0), Err(Status::INVALID));
                self.0.set_event_amount(50)?;
                SEEN.lock()
                    .unwrap()
                    .push((abi::COOK_START, start.item, start.total));
            }
            EventData::InventorySearch(v) => {
                assert_eq!(v.target.y, v.origin.y + if v.pull != 0 { 1 } else { -1 });
                assert_eq!((v.cart, v.container, v.dropper), (0, 0, 0));
                SEARCHES.lock().unwrap().push((v.pull, v.found));
            }
            EventData::InventoryMoveItem(moved) => {
                assert_eq!(self.0.event_amount(), Err(Status::UNAVAILABLE));
                assert_eq!(event.set_cancelled(true), Status::OK);
                SEEN.lock()
                    .unwrap()
                    .push((abi::INVENTORY_MOVE_ITEM, moved.item, moved.count));
            }
            _ => {}
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Stoker, static_when = test);

/// 熔炉的燃料事件经 `event_amount` 改成 100 刻、开始冶炼改成 50 刻；漏斗往下送泥土被拒绝，
/// 箱子保持空。
///
/// The furnace's fuel event is rewritten to 100 ticks and its smelt start to 50 through
/// `event_amount`; a hopper pushing dirt down is refused and the chest stays empty.
#[test]
fn a_stoker_rewrites_burn_time_and_refuses_hoppers() {
    let mut h = Harness::new_with_island_threads(2, false, 0);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("stoker", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    h.ensure_loaded(&[ChunkPos::new(0, 0)]);
    let furnace = BlockPos::new(3, 80, 3);
    let hopper = BlockPos::new(6, 80, 3);
    let chest = hopper.below();
    {
        let region = h.region();
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.set_block(furnace, BlockState(blocks::FURNACE), UPDATE_ALL);
        world.with_block_entity::<FurnaceEntity, _>(furnace, |entity, _| {
            entity.set_item(0, ItemStack::new(items::RAW_IRON, 1));
            entity.set_item(1, ItemStack::new(items::COAL, 1));
        });
        world.set_block(chest, BlockState(blocks::CHEST), UPDATE_ALL);
        let down = BlockState(blocks::HOPPER).with(FACING_HOPPER, Direction::Down);
        world.set_block(hopper, down, UPDATE_ALL);
        if world
            .with_block_entity::<HopperEntity, _>(hopper, |_, _| ())
            .is_none()
        {
            world.set_block_entity(Box::new(HopperEntity::new(hopper)));
        }
        drop(world);
        crate::container::entry_in(
            &mut region.containers,
            hopper,
            crate::container::ContainerKind::Hopper,
        )
        .slots[0] = ItemStack::new(items::DIRT, 1);
        region.touch(hopper);
    }
    let _owner = h.join("Owner");
    for _ in 0..4 {
        h.tick();
    }
    let region = h.region();
    let (mut level, ticks) = region.block_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    let [_, total, _, cook_total] = world
        .with_block_entity::<FurnaceEntity, _>(furnace, |entity, _| entity.data_values())
        .unwrap_or_default();
    drop(world);
    let stored: i32 = region
        .containers
        .get(&chest)
        .map_or(0, |entry| entry.slots.iter().map(|s| s.count).sum());
    let kept: i32 = region
        .containers
        .get(&hopper)
        .map_or(0, |entry| entry.slots.iter().map(|s| s.count).sum());
    assert_eq!(kept, 1);
    let searches = std::mem::take(&mut *SEARCHES.lock().unwrap());
    assert_eq!(searches, [(0, 1), (1, 0)]);
    let seen = std::mem::take(&mut *SEEN.lock().unwrap());
    assert_eq!(total, 100, "{seen:?}");
    assert_eq!(stored, 0);
    assert_eq!(cook_total, 50, "{seen:?}");
    assert_eq!(seen[0], (abi::FURNACE_BURN, items::COAL, 1600));
    assert_eq!(seen[1], (abi::COOK_START, items::RAW_IRON, 200));
    assert!(
        seen[2..]
            .iter()
            .all(|&e| e == (abi::INVENTORY_MOVE_ITEM, items::DIRT, 1)),
        "{seen:?}"
    );
    assert!(seen.len() > 2, "{seen:?}");
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
