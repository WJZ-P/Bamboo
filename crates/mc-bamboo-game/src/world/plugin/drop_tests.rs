use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::BlockState;
use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::item::ItemStack;
use std::{path::Path, sync::Mutex};

use super::super::tests::Harness;

/// 把玩家挖掉的方块的掉落换成一颗钻石。 / Replaces a mined block's drops with one diamond.
struct Jeweller(Api);
/// (原因, 玩家句柄, 官方掉落) / (cause, player handle, vanilla drops).
type Seen = (u8, u64, Vec<(i32, i32)>);
static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());

impl Plugin for Jeweller {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::BLOCK_DROP_ITEM, abi::NORMAL, false, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if let EventData::BlockDropItem(drop) = event.data {
            // 不可取消。 / Not cancellable.
            assert_eq!(event.set_cancelled(true), Status::INVALID);
            let vanilla = self
                .0
                .event_items()?
                .iter()
                .map(|item| (item.id, item.count))
                .collect();
            SEEN.lock()
                .unwrap()
                .push((drop.cause, drop.player, vanilla));
            // 比原列表长、数量越界都不行。 / Longer lists and bad counts are refused.
            let diamond = abi::Item {
                id: items::DIAMOND,
                count: 1,
            };
            assert_eq!(
                self.0.set_event_items(&[diamond, diamond]),
                Err(Status::INVALID)
            );
            assert_eq!(
                self.0.set_event_items(&[abi::Item {
                    id: items::DIAMOND,
                    count: 0,
                }]),
                Err(Status::INVALID)
            );
            self.0.set_event_items(&[diamond])?;
            assert_eq!(self.0.event_items()?.len(), 1);
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Jeweller, static_when = test);

/// 真插件经桥改玩家挖掘的掉落：泥土掉的是一颗钻石，事件带着玩家和官方的那一堆泥土。
/// A real plugin rewrites a player's mining drops through the bridge: dirt drops one diamond,
/// and the event carries the player and vanilla's dirt.
#[test]
fn a_real_plugin_rewrites_mined_drops() {
    let mut h = Harness::new_with_island_threads(2, false, 0);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("jeweller", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    h.ensure_loaded(&[ChunkPos::new(0, 0)]);
    let at = BlockPos::new(4, 80, 4);
    let region = h.region();
    region.chunks.set_block(at, blocks::DIRT);
    crate::block_drops::drop_broken_block(
        region,
        BlockState(blocks::DIRT),
        at,
        crate::inbound::PlayerId(5),
        &ItemStack::empty(),
        None,
    );
    let dropped: Vec<(i32, i32)> = region
        .entities
        .iter()
        .filter_map(|entity| entity.ground().map(|g| (g.stack.item, g.stack.count)))
        .collect();
    assert_eq!(dropped, vec![(items::DIAMOND, 1)]);
    let seen = std::mem::take(&mut *SEEN.lock().unwrap());
    // 玩家句柄是运行时编号加一。 / Player handles are the runtime id plus one.
    assert_eq!(
        seen,
        vec![(abi::DROP_PLAYER, 6, vec![(items::DIRT, 1)])],
        "{seen:?}"
    );
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
