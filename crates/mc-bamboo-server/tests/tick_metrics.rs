//! A loopback world with no game clients exercises the real scheduler and console.
use mc_bamboo_server::{Server, ServerConfig, ServerHandle, TickMetrics, TickPhase};
use std::time::Duration;
use tokio::{
    net::TcpListener,
    sync::oneshot,
    time::{sleep, timeout},
};

async fn wait_for(handle: &ServerHandle, condition: impl Fn(TickMetrics) -> bool) -> TickMetrics {
    timeout(Duration::from_secs(15), async {
        loop {
            if let Some(tick) = handle.tick_metrics()
                && condition(tick)
            {
                return tick;
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("last sample: {:?}", handle.tick_metrics()))
}

async fn server(pause: i32) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = ServerConfig::default();
    config.properties.pause_when_empty_seconds = pause;
    Server::new(listener, config).unwrap()
}

#[tokio::test]
async fn samples_are_opt_in_and_follow_rate_and_freeze() {
    let mut server = server(0).await;
    let handle = server.handle();
    assert!(handle.tick_metrics().is_none());
    server.enable_tick_metrics();
    let (stop, done) = oneshot::channel();
    let task = tokio::spawn(server.run(async {
        let _ = done.await;
    }));
    let active = wait_for(&handle, |m| {
        m.phase == TickPhase::Running && m.window.is_some()
    })
    .await;
    assert_eq!(active.target_tps, 20.0);
    let window = active.window.unwrap();
    assert!(window.over_budget.is_some_and(|n| n <= window.ticks));
    assert!(window.islands.total >= 1);
    assert_eq!(window.islands.occupied, 0);
    assert!(window.islands.in_flight <= window.islands.total);
    assert!(window.ticks > 0 && window.tps > 0.0);
    assert!(window.mean_mspt > 0.0 && window.peak_mspt >= window.mean_mspt);

    assert!(handle.console_command("tick freeze"));
    let frozen = wait_for(&handle, |m| m.phase == TickPhase::Frozen).await;
    assert!(frozen.window.is_none());
    assert!(handle.console_command("tick rate 10"));
    assert!(handle.console_command("tick unfreeze"));
    let changed = wait_for(&handle, |m| {
        m.phase == TickPhase::Running && m.target_tps == 10.0 && m.window.is_some()
    })
    .await;
    assert!(!changed.stale);
    assert!(changed.window.unwrap().over_budget.is_some());
    stop.send(()).unwrap();
    timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn empty_pause_is_not_reported_as_a_healthy_twenty_tps() {
    let mut server = server(1).await;
    server.enable_tick_metrics();
    let handle = server.handle();
    let (stop, done) = oneshot::channel();
    let task = tokio::spawn(server.run(async {
        let _ = done.await;
    }));
    let idle = wait_for(&handle, |m| m.phase == TickPhase::EmptyPaused).await;
    assert!(idle.window.is_none());
    assert!(!idle.stale);
    stop.send(()).unwrap();
    timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap();
}
