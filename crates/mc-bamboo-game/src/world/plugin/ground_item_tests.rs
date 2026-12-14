use super::super::tests::Harness;
use crate::{inbound::PlayerId, plugin::handle};
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::{ChunkPos, Vec3};
use mc_bamboo_data::items;
use mc_bamboo_protocol::item::ItemStack;
use std::{path::Path, sync::Mutex};

struct Preserve;
static SEEN: Mutex<Vec<(abi::Handle, abi::Handle, i32, i32)>> = Mutex::new(Vec::new());

impl Plugin for Preserve {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::ITEM_DESPAWN, abi::NORMAL, false, 0)?;
        reg.event(abi::ITEM_MERGE, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let (entry, item) = match event.data {
            EventData::ItemDespawn(e) => ((e.subject.entity, 0, e.count, 0), e.item_id),
            EventData::ItemMerge(e) => (
                (e.subject.entity, e.target, e.count, e.target_count),
                e.item_id,
            ),
            _ => unreachable!(),
        };
        SEEN.lock().unwrap().push(entry);
        if item == items::STONE {
            assert_eq!(event.set_cancelled(true), Status::OK);
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Preserve, static_when = test);

#[test]
fn item_despawn_and_merge_decisions_precede_removal() {
    // 两种驱动都在移除前询问。并行驱动在双方都算完这一刻之后才合并，拾取延迟少一刻。
    // Both drivers ask before removal. The parallel driver merges after both stacks ticked, one delay tick later.
    for threads in [0, 4] {
        decisions_precede_removal(threads);
    }
}

fn decisions_precede_removal(threads: usize) {
    SEEN.lock().unwrap().clear();
    let mut h = Harness::new(2);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    h.ensure_loaded(&[ChunkPos::new(0, 0)]);
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("preserve", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let r = h.region();
    let mut spawn = |x, item, count, age, tick, delay| {
        let mut e = Entity::ground_item_with_delta(
            Vec3::new(x, 70.5, 8.5),
            ItemStack::new(item, count),
            Vec3::default(),
        );
        e.tick_count = tick;
        let ground = e.ground_mut().unwrap();
        ground.age = age;
        ground.pickup_delay = delay;
        r.entities.spawn(e)
    };
    let kept = spawn(1.5, items::STONE, 7, 5999, 1, 0);
    let expired = spawn(2.5, items::DIRT, 1, 5999, 1, 0);
    let infinite = spawn(3.5, items::STONE, 1, -32768, 1, 0);
    let left = spawn(5.5, items::STONE, 2, 40, 39, 8);
    let right = spawn(5.5, items::STONE, 2, 20, 1, 3);
    let large = spawn(8.5, items::DIRT, 4, 90, 39, 2);
    let small = spawn(8.5, items::DIRT, 1, 10, 1, 7);
    r.advance_tick();
    r.block_ticks.set_time(r.tick.game_time());
    assert_eq!(
        crate::interaction::run_entity_ticks_with_mode(threads, r, None).1,
        threads == 0
    );
    let snapshot = |uid| {
        r.entities.get(uid).map(|e| {
            let g = e.ground().unwrap();
            (g.stack.count, g.age, g.pickup_delay)
        })
    };
    assert_eq!(snapshot(kept), Some((7, 0, 0)));
    assert_eq!(snapshot(expired), None);
    assert_eq!(snapshot(infinite), Some((1, -32768, 0)));
    assert_eq!(snapshot(left), Some((2, 41, 7)));
    assert_eq!(snapshot(right), Some((2, 21, 2)));
    assert_eq!(
        snapshot(large),
        Some((5, 11, if threads == 0 { 7 } else { 6 }))
    );
    assert_eq!(snapshot(small), None);
    let id = |uid| handle(PlayerId(uid));
    assert_eq!(
        *SEEN.lock().unwrap(),
        [
            (id(kept), 0, 7, 0),
            (id(expired), 0, 1, 0),
            (id(left), id(right), 2, 2),
            (id(small), id(large), 1, 4),
        ]
    );
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
