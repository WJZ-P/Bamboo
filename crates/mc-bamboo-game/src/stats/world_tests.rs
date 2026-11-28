//! 统计在整个世界里的行为：存档、进服和每个记统计的调用点。
//!
//! Statistics inside a whole world: saving, joining and every call site that awards one.

use mc_bamboo_data::registries::{custom_stat, stat_type};
use uuid::Uuid;

use super::*;
use crate::world::tests::{Client, D6TempDir, Harness};

fn stat_of(server: &mut Harness, client: &Client, stat: Stat) -> i32 {
    server.region().players[&client.id]
        .item_use_stats
        .counter
        .get(stat)
}

fn custom_of(server: &mut Harness, client: &Client, id: i32) -> i32 {
    stat_of(server, client, Stat::custom(id))
}

/// 官方 `ServerPlayer.doTick`：`PLAY_TIME` 和 `TOTAL_WORLD_TIME` 每刻加 1，活着才加
/// `TIME_SINCE_DEATH`，没睡觉才加 `TIME_SINCE_REST`，没按潜行键不加 `sneak_time`。
///
/// Official `ServerPlayer.doTick`: `PLAY_TIME` and `TOTAL_WORLD_TIME` gain 1 every tick,
/// `TIME_SINCE_DEATH` only while alive, `TIME_SINCE_REST` only while awake, and
/// `sneak_time` not without the sneak key.
#[test]
fn the_tick_timers_are_stored_without_any_objective() {
    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    let before = custom_of(&mut server, &client, custom_stat::PLAY_TIME);
    for _ in 0..5 {
        server.tick();
    }
    for stat in [
        custom_stat::PLAY_TIME,
        custom_stat::TOTAL_WORLD_TIME,
        custom_stat::TIME_SINCE_DEATH,
        custom_stat::TIME_SINCE_REST,
    ] {
        assert_eq!(custom_of(&mut server, &client, stat), before + 5);
    }
    assert_eq!(custom_of(&mut server, &client, custom_stat::SNEAK_TIME), 0);
    server
        .region()
        .players
        .get_mut(&client.id)
        .unwrap()
        .sync
        .shift_key_down = true;
    server.tick();
    assert_eq!(custom_of(&mut server, &client, custom_stat::SNEAK_TIME), 1);
}

/// 官方 `PlayerList.remove`：先 `awardStat(LEAVE_GAME)` 再存盘，文件在
/// `players/stats/<uuid>.json`。重进时读回来，`markAllDirty` 之后第一次请求全部发出。
///
/// Official `PlayerList.remove`: `awardStat(LEAVE_GAME)` and then the save, into
/// `players/stats/<uuid>.json`. A rejoin reads it back and, after `markAllDirty`, the
/// first request sends everything.
#[test]
fn leaving_saves_the_file_and_rejoining_restores_and_resends_it() {
    let tmp = D6TempDir::new("stats");
    let uuid = Uuid::from_u128(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef);
    let mut server = Harness::new(8);
    server.world.master.world_dir = Some(tmp.0.clone());
    let first = server.join_uuid("Kitten", uuid);
    server.tick();
    crate::item_use_stats::award_stat(server.region(), first.id, Stat::new(StatKind::Mined, 1), 3);
    server.leave(&first);
    server.tick();

    let text = crate::save_session::load_player_stats(&tmp.0, uuid.as_bytes())
        .expect("the stats file is written on leave");
    let saved = StatsCounter::parse(&text);
    assert_eq!(saved.get(Stat::custom(custom_stat::LEAVE_GAME)), 1);
    assert_eq!(saved.get(Stat::new(StatKind::Mined, 1)), 3);
    assert!(saved.get(Stat::custom(custom_stat::PLAY_TIME)) > 0);
    assert!(text.ends_with(&format!(
        "\"DataVersion\": {}\n}}",
        mc_bamboo_data::version::DATA_VERSION
    )));

    let again = server.join_uuid_with_files("Kitten", uuid, None, Some(text));
    server.tick();
    assert_eq!(
        stat_of(&mut server, &again, Stat::new(StatKind::Mined, 1)),
        3
    );
    again.take_frames();
    server.request(
        &again,
        mc_bamboo_protocol::packet::play::PlayRequest::ClientCommand {
            action: mc_bamboo_protocol::packet::play::ClientCommandKind::RequestStats,
        },
    );
    server.tick();
    let frames = again.take_frames();
    let sent = crate::world::tests::award_stats_entries(
        crate::world::tests::frames_with_id(
            &frames,
            mc_bamboo_data::packets::play::clientbound::AWARD_STATS,
        )[0],
    );
    assert!(sent.contains(&(stat_type::MINED, 1, 3)), "{sent:?}");
    assert!(
        sent.contains(&(stat_type::CUSTOM, custom_stat::LEAVE_GAME, 1)),
        "{sent:?}"
    );
}

/// 自动保存和 `save-all` 走 `save_all_players`，在线玩家的统计也写盘。
///
/// Autosave and `save-all` go through `save_all_players`, which writes online players'
/// statistics too.
#[test]
fn saving_all_players_writes_online_statistics() {
    let tmp = D6TempDir::new("stats-all");
    let uuid = Uuid::from_u128(77);
    let mut server = Harness::new(8);
    server.world.master.world_dir = Some(tmp.0.clone());
    let client = server.join_uuid("Kitten", uuid);
    server.tick();
    server.world.save_all_players();
    let text = crate::save_session::load_player_stats(&tmp.0, uuid.as_bytes())
        .expect("the stats file is written by a full save");
    let saved = StatsCounter::parse(&text);
    assert_eq!(saved.get(Stat::custom(custom_stat::LEAVE_GAME)), 0);
    assert_eq!(
        saved.get(Stat::custom(custom_stat::PLAY_TIME)),
        custom_of(&mut server, &client, custom_stat::PLAY_TIME)
    );
}
