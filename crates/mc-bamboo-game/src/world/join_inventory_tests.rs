//! 重进服务器时客户端能看见自己的物品：官方 `PlayerList.placeNewPlayer` 在能力包之后发
//! `set_held_slot`，最后用 `initInventoryMenu` 发整套物品栏。
//!
//! A rejoining client sees its own items: vanilla `PlayerList.placeNewPlayer` sends
//! `set_held_slot` after the abilities and the whole inventory in the final
//! `initInventoryMenu`.

use mc_bamboo_data::{items, packets::play::clientbound};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::{
        ClientboundPacket,
        play::{ContainerSetContent, SetHeldSlot},
    },
};
use uuid::Uuid;

use crate::world::tests::{D6TempDir, Frame, Harness, frames_with_id};

fn body(packet: &impl ClientboundPacket) -> Vec<u8> {
    let mut out = Vec::new();
    packet.write_body(&mut out);
    out
}

fn only(frames: &[Frame], id: i32) -> &Frame {
    let found = frames_with_id(frames, id);
    assert_eq!(found.len(), 1, "packet {id} is sent once per join");
    found[0]
}

/// 穿着装备退出，再用盘上的存档进来：客户端收到的整套物品栏和选中的格跟离开时一样。
///
/// Leave wearing gear and rejoin from the file on disk: the client receives the same
/// inventory and hotbar selection it left with.
#[test]
fn rejoining_sends_the_saved_inventory_and_selected_slot() {
    let tmp = D6TempDir::new("join-inventory");
    let uuid = Uuid::from_u128(0x1ce);
    let mut server = Harness::new_loaded_with_save(2, &tmp.0);

    let first = server.join_uuid("Kitten", uuid);
    server.tick();
    let mut expected = vec![ItemStack::empty(); 46];
    for (slot, item) in [
        (5, items::DIAMOND_HELMET),
        (6, items::ELYTRA),
        (7, items::DIAMOND_LEGGINGS),
        (8, items::DIAMOND_BOOTS),
        (9, items::STONE),
        (39, items::TRIDENT),
        (45, items::SHIELD),
    ] {
        expected[slot] = ItemStack::new(item, 1);
    }
    let player = server.region().players.get_mut(&first.id).unwrap();
    player.inventory.slots.clone_from_slice(&expected);
    player.inventory.selected = 3;
    server.leave(&first);

    // 离开先经过岛那一趟才存档，字节由 IO 线程写。
    // A leave is saved after the island's own pass, and the IO thread writes the bytes.
    let saved = (0..40)
        .find_map(|_| {
            server.tick();
            server.world.master.host.flush_io();
            crate::save_session::load_player_bytes(&tmp.0, uuid.as_bytes())
        })
        .expect("the player file is written on leave");
    let again = server.join_uuid_with_data("Kitten", uuid, Some(saved));
    server.tick();
    let frames = again.take_frames();

    assert_eq!(
        only(&frames, clientbound::CONTAINER_SET_CONTENT).body,
        body(&ContainerSetContent {
            container_id: 0,
            state_id: 0,
            items: &expected,
            carried: &ItemStack::empty(),
        })
    );
    assert_eq!(
        only(&frames, clientbound::SET_HELD_SLOT).body,
        body(&SetHeldSlot { slot: 3 })
    );
    let at = |id| frames.iter().position(|frame| frame.id == id).unwrap();
    assert!(at(clientbound::PLAYER_ABILITIES) < at(clientbound::SET_HELD_SLOT));
    assert!(at(clientbound::SET_HELD_SLOT) < at(clientbound::CONTAINER_SET_CONTENT));
}

/// 新玩家也收到一份（全空的）物品栏和第 0 格，和官方一样。
///
/// A new player receives an (empty) inventory and slot 0 too, like vanilla.
#[test]
fn a_new_player_receives_an_empty_inventory() {
    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    let frames = client.take_frames();
    assert_eq!(
        only(&frames, clientbound::CONTAINER_SET_CONTENT).body,
        body(&ContainerSetContent {
            container_id: 0,
            state_id: 0,
            items: &vec![ItemStack::empty(); 46],
            carried: &ItemStack::empty(),
        })
    );
    assert_eq!(
        only(&frames, clientbound::SET_HELD_SLOT).body,
        body(&SetHeldSlot { slot: 0 })
    );
}
