use super::super::tests::Harness;
use crate::{book, lectern};
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::{BlockState, state::HAS_BOOK};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::item::ItemStack;
use mc_bamboo_protocol::packet::play::GameMode;
use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Books;
static EDITS: AtomicUsize = AtomicUsize::new(0);
static TAKES: AtomicUsize = AtomicUsize::new(0);
impl Plugin for Books {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::LECTERN_TAKE, abi::NORMAL, false, 0)?;
        reg.event(abi::BOOK_EDIT, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if let EventData::BookEdit { slot, title, pages } = event.data {
            EDITS.fetch_add(1, Ordering::Relaxed);
            assert_eq!(pages.get(pages.len()), None);
            if slot == 40 {
                assert_eq!(title, None);
                assert!(pages.is_empty());
            } else {
                assert_eq!(slot, 0);
                assert_eq!(pages.len(), 100);
                assert_eq!(pages.get(99), Some("桦木"));
            }
            assert_eq!(event.set_cancelled(title == Some("deny")), Status::OK);
            return Ok(());
        }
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

#[test]
fn book_edit_checks_the_slot_and_preserves_cancelled_signatures() {
    bamboo_plugin::export_plugin!(Books, static_when = test);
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
    let hooks = loader.freeze().unwrap();
    assert!(hooks.listens(128) && hooks.listens(127));
    assert!(!hooks.listens(0) && !hooks.listens(129) && !hooks.listens(u16::MAX));
    h.world.install_plugins(hooks, false);

    let r = h.region();
    let original = ItemStack::new(items::WRITABLE_BOOK, 1);
    for slot in [36, 45] {
        r.players.get_mut(&id).unwrap().inventory.slots[slot] = original.clone();
    }
    for slot in [i32::MIN, 9, 1, i32::MAX] {
        book::on_edit_book(r, id, slot, vec![], None);
    }
    assert_eq!(EDITS.load(Ordering::Relaxed), 0);
    book::on_edit_book(r, id, 40, vec![], None);
    let mut pages = vec![String::new(); 100];
    pages[99] = "桦木".into();
    book::on_edit_book(r, id, 0, pages.clone(), Some("deny".into()));
    assert_eq!(r.players[&id].inventory.slots[36], original);
    book::on_edit_book(r, id, 0, pages, Some("allow".into()));
    assert_eq!(r.players[&id].inventory.slots[36].item, items::WRITTEN_BOOK);
    assert_eq!(EDITS.load(Ordering::Relaxed), 3);
}
