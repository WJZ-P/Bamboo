//! 管理界面看的实况：名单是世界里的人，有人看时每人一行、每岛一行，岛上有什么数得出来。
//! 全走真的连接。各种驱动、拆合、岛回不来这些在 `mc-bamboo-game` 里测。
//!
//! Live data for the admin UI over real connections: the list is whoever is in the world, there is
//! a row for each of them and each island while someone watches, and an island can be counted.
//! The drives, splits and stuck islands are tested in `mc-bamboo-game`.

mod common;

use std::{collections::HashSet, sync::Arc, time::Duration};

use common::{
    TestServer,
    player::{Answers, offline_uuid},
    wire::move_position,
};
use mc_bamboo_server::{
    ServerConfig,
    live::{Cells, Frame, IslandState, Latest, Live, PlayerRow, SurveyError},
};
use tokio::time::timeout;

const DEADLINE: Duration = Duration::from_secs(30);

fn config() -> ServerConfig {
    ServerConfig {
        view_distance: 2,
        islands: true,
        island_threads: 2,
        ..ServerConfig::default()
    }
}

/// 等到 `found` 满意为止，每换一份问一次。 / Ask about each new version until `found` is happy.
async fn until<T>(live: &Live, what: &str, mut found: impl FnMut(&Latest) -> Option<T>) -> T {
    let waited = timeout(DEADLINE, async {
        loop {
            if let Some(found) = found(&live.latest()) {
                return found;
            }
            live.changed().await;
        }
    });
    waited.await.unwrap_or_else(|_| panic!("没等到：{what}"))
}

fn names(latest: &Latest) -> Vec<&str> {
    let online = latest.roster.iter();
    online.map(|online| online.name.as_str()).collect()
}

fn row(latest: &Latest, name: &str) -> Option<PlayerRow> {
    let id = latest.roster.iter().find(|online| online.name == name)?.id;
    let rows = &latest.frame.as_ref()?.players.as_ref()?.rows;
    rows.iter().find(|row| row.id == id).copied()
}

#[tokio::test]
async fn whoever_is_still_loading_is_not_on_the_list() {
    let mut server = TestServer::start(config()).await;
    let live = server.handle.live();
    live.follow_roster();
    let mut loading = server.connect().await;
    loading.configure("Steve").await;
    server.wait_for_players(&["Steve"]).await;
    let alex = server.enter("Alex").await;
    until(&live, "Alex 进来", |latest| {
        (names(latest) == ["Alex"]).then_some(())
    })
    .await;

    loading.finish_configuration().await;
    let roster = until(&live, "Steve 读完条", |latest| {
        (latest.roster.len() == 2).then(|| Arc::clone(&latest.roster))
    })
    .await;
    for online in &*roster {
        assert_eq!(online.uuid, offline_uuid(&online.name));
        assert_eq!((online.mode, online.op_level), ("creative", 0));
        assert!(online.joined_ms > 1_700_000_000_000);
    }
    assert!(live.latest().frame.is_none(), "没人看就没有帧");

    drop(alex);
    until(&live, "Alex 走了", |latest| {
        (names(latest) == ["Steve"]).then_some(())
    })
    .await;
    // 同一个人再来是新的编号。 / The same person coming back gets a new number.
    let _alex = server.enter("Alex").await;
    let again = until(&live, "Alex 又来", |latest| {
        (latest.roster.len() == 2).then(|| Arc::clone(&latest.roster))
    })
    .await;
    let numbers: HashSet<_> = roster
        .iter()
        .chain(&*again)
        .map(|online| online.id)
        .collect();
    assert_eq!(numbers.len(), 3);
    server.shutdown().await;
}

#[tokio::test]
async fn players_and_islands_show_while_someone_watches() {
    let mut server = TestServer::start(config()).await;
    let live = server.handle.live();
    live.follow_roster();
    live.watch(true, true);
    let near = server.enter("Near").await;
    let _far = server.spawn_player("Far", 2, Answers::default()).await;
    let command = |line: &str| assert!(server.handle.console_command(line));
    command("tp Far 3000 -60 3000");
    let (here, there, frame) = until(&live, "各在各的岛上", |latest| {
        let (here, there) = (row(latest, "Near")?, row(latest, "Far")?);
        let apart = here.island != there.island && there.position.x > 2000.0;
        let frame = latest.frame.clone()?;
        // 岛刚建好的那一帧里还没有区块，也没跑过一刻。
        // The frame right after an island appears has no chunks and no finished tick yet.
        let rows = &frame.islands.as_ref()?.rows;
        let running = |id| {
            rows.iter()
                .any(|row| row.id == id && row.chunks > 0 && row.tps > 10.0)
        };
        (apart && running(here.island) && running(there.island)).then_some((here, there, frame))
    })
    .await;
    assert_eq!((here.health, here.max_health, here.food), (20.0, 20.0, 20));
    assert!(!here.dead && !here.asleep);
    let island = |frame: &Frame, id: u32| {
        let rows = &frame.islands.as_ref().unwrap().rows;
        rows.iter().find(|row| row.id == id).cloned()
    };
    for player in [here, there] {
        let island = island(&frame, player.island).expect("人在的岛都有一行");
        assert_eq!(island.players, [player.id]);
        assert_eq!(island.state, IslandState::Ok);
        let shape = island.shape.expect("看着岛就有形状");
        assert_eq!(shape.len(), island.chunks);
        assert!(!Cells::of(&shape).data.is_empty());
    }

    let (x, y, z) = near.position;
    near.send(&move_position(x + 1.0, y, z, true)).await;
    until(&live, "走了一步", |latest| {
        let now = row(latest, "Near")?.position;
        (now.x - here.position.x > 0.9).then_some(())
    })
    .await;

    for _ in 0..5 {
        command("execute at Far run summon minecraft:cow ~3 ~ ~3");
    }
    let found = loop {
        let found = live.survey(there.island).await.expect("岛还在");
        if found.entities >= 5 {
            break found;
        }
    };
    let cows = found.kinds.iter().find(|kind| kind.id == "minecraft:cow");
    assert_eq!(cows.expect("数得到牛").count, 5);
    assert_eq!(live.survey(77).await, Err(SurveyError::Gone));

    // 走到一起，那边的岛没了人也没了区块。 / Together again, and the other island empties out.
    command("tp Far Near");
    until(&live, "到了一个岛上", |latest| {
        let (near, far) = (row(latest, "Near")?, row(latest, "Far")?);
        let together = near.island == far.island;
        (together && island(latest.frame.as_ref()?, there.island).is_none()).then_some(())
    })
    .await;

    command("kill Near");
    until(&live, "死了等重生", |latest| {
        let row = row(latest, "Near")?;
        (row.dead && row.health == 0.0).then_some(())
    })
    .await;

    // 不看了：旧的一帧收走，之后不再有。 / Nobody watches: the old frame goes and none follows.
    live.watch(false, false);
    until(&live, "停下来", |latest| {
        latest.frame.is_none().then_some(())
    })
    .await;
    assert!(
        timeout(Duration::from_millis(1500), live.changed())
            .await
            .is_err()
    );
    server.shutdown().await;
    assert_eq!(live.survey(0).await, Err(SurveyError::Stopped));
}
