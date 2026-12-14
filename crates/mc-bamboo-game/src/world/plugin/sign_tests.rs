use super::super::tests::{Harness, frames_with_id};
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_core::{BlockPos, Direction, Hand};
use mc_bamboo_data::{blocks, items, packets::play::clientbound};
use mc_bamboo_protocol::{item::ItemStack, packet::play::PlayRequest};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Editor;
static CALLS: AtomicUsize = AtomicUsize::new(0);
impl Plugin for Editor {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::PLAYER_OPEN_SIGN, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if let EventData::PlayerOpenSign(e) = event.data {
            assert_eq!((e.pos.x, e.pos.y, e.pos.z), (11, -60, 8));
            assert_ne!(e.player, 0);
            if CALLS.fetch_add(1, Ordering::Relaxed) == 0 {
                assert_eq!(e.side, 1);
                assert_eq!(event.set_cancelled(true), Status::OK);
            }
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Editor, static_when = test);

#[test]
fn veto_keeps_the_placed_sign_without_authorizing_an_editor() {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    client.take_frames();
    super::install_fixture(&mut server, bamboo_plugin_v1);
    let ground = BlockPos::new(11, -61, 8);
    let pos = ground.above();
    server.request(
        &client,
        PlayRequest::SetCreativeModeSlot {
            slot: 36,
            stack: ItemStack::new(items::OAK_SIGN, 1),
        },
    );
    server.request(
        &client,
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos: ground,
            face: Direction::Up,
            cursor: (0.5, 1.0, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 1,
        },
    );
    server.tick();

    let frames = client.take_frames();

    assert!(frames_with_id(&frames, clientbound::OPEN_SIGN_EDITOR).is_empty());
    assert_eq!(server.region().chunks.block(pos), Some(blocks::OAK_SIGN));
    assert_eq!(server.region().chunks.sign(pos).unwrap().editor, None);
    server.request(
        &client,
        PlayRequest::SetCreativeModeSlot {
            slot: 36,
            stack: ItemStack::empty(),
        },
    );
    server.request(
        &client,
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos,
            face: Direction::Up,
            cursor: (0.5, 1.0, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 2,
        },
    );
    server.tick();
    assert_eq!(CALLS.load(Ordering::Relaxed), 2);
    assert_eq!(
        frames_with_id(&client.take_frames(), clientbound::OPEN_SIGN_EDITOR).len(),
        1
    );
    assert_eq!(
        server.region().chunks.sign(pos).unwrap().editor,
        Some(*client.uuid.as_bytes())
    );
}
