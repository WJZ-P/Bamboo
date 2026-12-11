//! 选项界面的难度按钮接在真实的世界循环上：官方 `handleChangeDifficulty` /
//! `handleLockDifficulty` 的权限、锁定和广播。
//!
//! The options screen's difficulty buttons on the real world loop: permissions, locking and
//! broadcasting of vanilla `handleChangeDifficulty` / `handleLockDifficulty`.

use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_protocol::packet::play::PlayRequest;

use super::tests::{Client, Harness, frames_with_id};
use crate::{inbound::PlayerId, world_state::Difficulty};

fn set_permission(server: &mut Harness, id: PlayerId, level: u8) {
    let island = server
        .world
        .islands
        .island_of_player(id)
        .expect("玩家在某个岛上");
    let region = &mut server.world.islands.get_mut(island).expect("在表里").region;
    region
        .players
        .get_mut(&id)
        .expect("玩家在")
        .permission_level = level;
}

/// 推进一刻，返回这名玩家收到的难度包的包体（`Difficulty` id 的 VarInt 加锁定标志）。
///
/// Tick once and return the difficulty packet bodies this player received (the `Difficulty`
/// id VarInt and the lock flag).
fn difficulty_bodies(server: &mut Harness, client: &Client) -> Vec<Vec<u8>> {
    server.tick();
    frames_with_id(&client.take_frames(), clientbound::CHANGE_DIFFICULTY)
        .into_iter()
        .map(|frame| frame.body.clone())
        .collect()
}

#[test]
fn difficulty_buttons_need_game_master_permission_and_respect_the_lock() {
    let mut server = Harness::new_loaded(2);
    let op = server.join_and_settle("Op");
    let guest = server.join_and_settle("Guest");
    set_permission(&mut server, op.id, 2);
    set_permission(&mut server, guest.id, 0);
    server.tick();
    op.take_frames();
    guest.take_frames();
    let before = server.global().state().difficulty;
    assert_ne!(before, Difficulty::Hard);

    // 没有权限：难度不变，谁也收不到难度包。
    // Without permission: the difficulty stays and nobody gets a difficulty packet.
    server.request(&guest, PlayRequest::ChangeDifficulty { difficulty: 3 });
    assert!(difficulty_bodies(&mut server, &op).is_empty());
    assert_eq!(server.global().state().difficulty, before);
    server.request(&guest, PlayRequest::LockDifficulty { locked: true });
    assert!(difficulty_bodies(&mut server, &op).is_empty());
    assert!(!server.global().state().difficulty_locked);

    // 有权限：改成困难，所有人（包括没权限的）都收到难度包。
    // With permission: hard, and everyone (the guest too) gets the difficulty packet.
    server.request(&op, PlayRequest::ChangeDifficulty { difficulty: 3 });
    assert_eq!(difficulty_bodies(&mut server, &op), [vec![3, 0]]);
    assert_eq!(
        frames_with_id(&guest.take_frames(), clientbound::CHANGE_DIFFICULTY).len(),
        1
    );
    assert_eq!(server.global().state().difficulty, Difficulty::Hard);

    // 同样的难度再点一次也照样广播（`setDifficulty` 不比较新旧）。
    // Clicking the same difficulty again still broadcasts (`setDifficulty` does not compare).
    server.request(&op, PlayRequest::ChangeDifficulty { difficulty: 3 });
    assert_eq!(difficulty_bodies(&mut server, &op), [vec![3, 0]]);

    // 锁定后再改难度不生效、不广播；锁定本身广播带锁定标志的包。
    // Once locked a change neither applies nor broadcasts; locking itself broadcasts the flag.
    server.request(&op, PlayRequest::LockDifficulty { locked: true });
    assert_eq!(difficulty_bodies(&mut server, &op), [vec![3, 1]]);
    assert!(server.global().state().difficulty_locked);
    server.request(&op, PlayRequest::ChangeDifficulty { difficulty: 1 });
    assert!(difficulty_bodies(&mut server, &op).is_empty());
    assert_eq!(server.global().state().difficulty, Difficulty::Hard);
    server.shut_down();
}
