//! 分离驱动下岛自己做入站请求（`island_inbound`）：同一名玩家的先后、交还主控、真的在岛上做。
//!
//! Island-side inbound requests under the detached drive (`island_inbound`):
//! one player's order, hand-backs to the master, and that islands really run them.

use mc_bamboo_core::Hand;
use mc_bamboo_data::items;
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{GameMode, PlayRequest},
};

use super::tests::{Client, Harness};
use crate::profiler::{Phase, Series};

/// 分离驱动（两条 tick 线程、一个岛）的世界和一名创造模式的管理员。
fn detached_admin() -> (Harness, Client) {
    let mut server = Harness::new_with_island_threads(2, false, 2);
    assert_eq!(
        server.world.master.drive,
        crate::island::IslandDrive::Detached
    );
    let client = server.join("Admin");
    server.tick();
    server.confirm_teleport(&client);
    server.load_player(&client);
    let player = server.region().players.get_mut(&client.id).expect("刚进服");
    player.permission_level = 4;
    player.game_mode = GameMode::Creative;
    server.tick();
    client.take_frames();
    (server, client)
}

fn slot(server: &mut Harness, client: &Client, index: usize) -> ItemStack {
    server.region().players[&client.id].inventory.slots[index].clone()
}

fn creative_slot(index: i16, item: i32) -> PlayRequest {
    PlayRequest::SetCreativeModeSlot {
        slot: index,
        stack: ItemStack::new(item, 1),
    }
}

/// 只碰本岛的请求交给岛做：一刻之内就生效，而且岛的剖析器记到了 `island_inbox`。改坏确认：
/// 岛不做交给它的请求，物品栏不会变。
///
/// Island-only requests go to the island: they take effect within the tick
/// and the island's profiler records `island_inbox`. Break-it: an island that
/// skips them leaves the inventory unchanged.
#[test]
fn island_only_requests_run_on_the_island_within_the_tick() {
    let (mut server, client) = detached_admin();
    let before = server
        .region()
        .profiler
        .histogram(Series::Phase(Phase::IslandInbox))
        .count();
    server.request(&client, creative_slot(36, items::STONE));
    server.request(&client, PlayRequest::SetCarriedItem { slot: 0 });
    server.tick();
    assert_eq!(slot(&mut server, &client, 36).item, items::STONE);
    let after = server
        .region()
        .profiler
        .histogram(Series::Phase(Phase::IslandInbox))
        .count();
    assert!(after > before, "岛在自己这一刻开头记了 island_inbox");
}

/// 一名玩家这一刻里有一条要主控的请求（命令）：他这一刻的请求全在主控按先后做，命令夹在
/// 两次改物品栏中间。改坏确认：只把命令留给主控、别的照样交给岛，`clear` 会先于前面那次
/// 放石头生效，石头留在栏位里。
///
/// A player with one master-only request (a command) this tick: all their
/// requests run on the master in order, the command between two inventory
/// edits. Break-it: keeping only the command on the master and handing the
/// rest to the island lets `clear` run before the earlier stone edit, so
/// the stone stays.
#[test]
fn a_command_between_island_requests_keeps_the_players_order() {
    let (mut server, client) = detached_admin();
    server.request(&client, creative_slot(36, items::STONE));
    server.request(&client, PlayRequest::unsigned_command("clear @s"));
    server.request(&client, creative_slot(37, items::DIRT));
    server.tick();
    server.tick();
    assert!(
        slot(&mut server, &client, 36).is_empty(),
        "先放石头、再清空"
    );
    assert_eq!(
        slot(&mut server, &client, 37).item,
        items::DIRT,
        "清空以后才放泥土"
    );
}

/// 主控按收包时的手里的东西分的流：前一条换上了空地图，后面那条「使用」到岛上才发现要主控
/// （写全局地图表），它和这名玩家后面的请求一起交还主控，下一刻按先后做：地图做出来了，
/// 最后选中的格子是第 0 格。改坏确认：岛不管前面交还过没有、照做后面的请求，换回第 0 格先
/// 生效，「使用」拿的就不是地图了。
///
/// The master routes by what is in hand at inbound time: an earlier request
/// puts an empty map in hand, so the later use turns out to need the master
/// (the global map store) on the island; it and the player's later requests
/// go back to the master and run next tick in order: the map gets filled and
/// slot 0 ends up selected. Break-it: an island that runs later requests
/// regardless of the hand-back switches back to slot 0 first, and the use no
/// longer holds a map.
#[test]
fn a_request_that_turns_out_to_need_the_master_goes_back_with_the_rest() {
    let (mut server, client) = detached_admin();
    server.request(&client, creative_slot(37, items::MAP));
    server.tick();
    assert_eq!(slot(&mut server, &client, 37).item, items::MAP);
    server.request(&client, PlayRequest::SetCarriedItem { slot: 1 });
    server.request(
        &client,
        PlayRequest::UseItem {
            hand: Hand::Main,
            sequence: 1,
            yaw: 0.0,
            pitch: 0.0,
        },
    );
    server.request(&client, PlayRequest::SetCarriedItem { slot: 0 });
    for _ in 0..3 {
        server.tick();
    }
    let player = &server.region().players[&client.id];
    assert_eq!(player.inventory.selected, 0, "最后选中第 0 格");
    assert!(
        player
            .inventory
            .slots
            .iter()
            .any(|stack| stack.item == items::FILLED_MAP),
        "空地图用掉了，做出一张地图"
    );
    assert!(!player.inbox.has_deferred(), "交还主控的请求都做完了");
}
