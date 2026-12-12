use super::super::tests::Harness;
use crate::lectern;
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::{BlockState, state::HAS_BOOK};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::packet::play::GameMode;
use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Books;
static TAKES: AtomicUsize = AtomicUsize::new(0);
impl Plugin for Books {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::LECTERN_TAKE, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let EventData::LecternTake(e) = event.data else {
            unreachable!()
        };
        assert_eq!((e.item, e.page), (items::WRITABLE_BOOK, 0));
        assert_eq!(
            event.set_cancelled(TAKES.fetch_add(1, Ordering::Relaxed) == 0),
            Status::OK
        );
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Books, static_when = test);

#[test]
fn lectern_take_requires_build_permission_and_keeps_a_cancelled_book() {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let client = h.join_and_settle("Maple");
    let id = client.id;
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("books", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let pos = BlockPos::containing(h.player(&client).position()).offset(1, 0, 0);

    let r = h.region();

    r.chunks
        .set_block(pos, BlockState(blocks::LECTERN).with(HAS_BOOK, true).0);
    assert!(lectern::open(r, id, pos));
    let container = r.players[&id].container_counter;
    let has_book =
        |r: &crate::region::Region| BlockState(r.chunks.block(pos).unwrap()).get(HAS_BOOK);
    let carries = |r: &crate::region::Region| {
        r.players[&id]
            .inventory
            .slots
            .iter()
            .any(|s| s.item == items::WRITABLE_BOOK)
    };
    r.players.get_mut(&id).unwrap().game_mode = GameMode::Adventure;
    lectern::on_button(r, id, container, 3);
    r.players.get_mut(&id).unwrap().game_mode = GameMode::Survival;
    lectern::on_button(r, id, container + 1, 3);
    assert_eq!(TAKES.load(Ordering::Relaxed), 0);
    lectern::on_button(r, id, container, 3);
    assert!(has_book(r) && !carries(r));
    lectern::on_button(r, id, container, 3);
    assert!(!has_book(r) && carries(r));
    assert_eq!(TAKES.load(Ordering::Relaxed), 2);
}
