use std::fs;

use mc_bamboo_game::lag::LagCost;
use serde_json::{Value, json};

use super::*;
use crate::run_marker::bad_end;

const SOURCE: &str = "192.0.2.1";

struct Desk {
    directory: tempfile::TempDir,
    timeline: Timeline,
    journal: Journal,
    now: Instant,
}

impl Desk {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let timeline = Timeline::open(directory.path());
        let journal = Journal::new(Some(timeline.clone()));
        journal.begin();
        Self {
            directory,
            timeline,
            journal,
            now: Instant::now(),
        }
    }

    /// 记下的事，早的在前。 / What was recorded, earliest first.
    fn seen(&self) -> Vec<Value> {
        let page = self.timeline.page(None, 1_000, None);
        let events = page.events.into_iter().rev();
        events.map(|entry| Value::clone(&entry)).collect()
    }

    fn kinds(&self) -> Vec<String> {
        let kinds = self.seen().into_iter();
        kinds
            .map(|entry| entry["kind"].as_str().unwrap().to_owned())
            .collect()
    }

    fn refuse(&self, name: &str, source: &str, reason: RefuseReason, after: Duration) {
        let refusal = Refusal {
            uuid: None,
            name: Some(name.to_owned()),
            source: source.parse().unwrap(),
            reason,
            detail: None,
        };
        let now = self.now + after;
        self.journal.notes().refused(&self.timeline, refusal, now);
    }

    fn lag(&self, detail: &LagDetail, after: Duration) {
        let now = self.now + after;
        self.journal.notes().lagging(&self.timeline, detail, now);
    }

    fn settle(&self, after: Duration) {
        self.journal
            .notes()
            .settle(&self.timeline, self.now + after);
    }

    /// 文件里几行，改写也各算一行。 / Lines in the file, every rewrite being one.
    fn lines(&self) -> usize {
        self.timeline.flush();
        let path = self.directory.path().join("bamboo-timeline.jsonl");
        fs::read_to_string(path).unwrap().lines().count()
    }

    fn calm(&self, after: Duration) {
        self.journal
            .notes()
            .caught_up(&self.timeline, self.now + after);
    }
}

fn seconds(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn slow(player: &str, tick_ms: f64, cause: LagCause) -> LagDetail {
    LagDetail {
        since_ms: 0,
        until_ms: None,
        causes: vec![cause],
        place: LagPlace::Area {
            dimension: "minecraft:overworld",
            players: vec![player.to_owned()],
            player_count: 1,
        },
        tps: 10.0,
        target_tps: 20.0,
        tick_ms,
        costs: Vec::new(),
        spots: Vec::new(),
        entities: 0,
        functions: Vec::new(),
        plugins: Vec::new(),
        machine: None,
        island: None,
    }
}

const MOBS: LagCause = LagCause::Work {
    cost: LagCost::Entities,
};

#[test]
fn a_run_goes_from_the_start_to_the_stop() {
    let desk = Desk::new();
    let journal = &desk.journal;
    let marker = desk.directory.path().join("bamboo-running.json");
    assert!(marker.exists(), "还没打开世界就写了：这时被杀也要知道");
    journal.started_by(Who::Panel);
    journal.opened();
    journal.opened();
    let (steve, alex) = (Uuid::from_u128(1), Uuid::from_u128(2));
    journal.joined(steve, "Steve", true);
    journal.joined(alex, "Alex", false);
    journal.left(
        steve,
        "Steve",
        seconds(61),
        LeaveReason::Kicked,
        Some("bye".into()),
    );
    journal.refresh(Instant::now());
    let running: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    assert_eq!(running["online"], json!(["Alex"]));

    // 世界说是谁停的；宿主后来说的不算。 / The world said who; the host's later word is moot.
    journal.stopping(Some(NameAndId {
        uuid: alex,
        name: "Alex".into(),
    }));
    journal.stopped_by(Who::System);
    journal.left(alex, "Alex", seconds(60), LeaveReason::Quit, None);
    journal.ended(WorldStop::Saved);
    assert!(!marker.exists());

    let seen = desk.seen();
    assert_eq!(
        desk.kinds(),
        ["started", "joined", "joined", "left", "left", "stopped"]
    );
    assert_eq!(seen[0]["by"], json!({ "kind": "panel" }));
    assert_eq!(
        (&seen[1]["first"], &seen[2]["first"]),
        (&true.into(), &false.into())
    );
    assert_eq!(seen[3]["reason"], "kicked");
    assert_eq!(
        (&seen[3]["detail"], &seen[3]["stayedMs"]),
        (&"bye".into(), &61_000.into())
    );
    assert_eq!(seen[4]["reason"], "shutdown", "关服时断开的不是自己走的");
    assert_eq!(
        seen[5]["by"],
        json!({ "kind": "player", "uuid": alex.to_string(), "name": "Alex" })
    );
}

#[test]
fn a_crash_names_the_report_and_who_was_online() {
    let desk = Desk::new();
    let reports = desk.directory.path().join("crash-reports");
    fs::create_dir(&reports).unwrap();
    fs::write(
        reports.join("crash-now-server.txt"),
        "---- Bamboo Crash Report ----",
    )
    .unwrap();
    let journal = &desk.journal;
    journal.opened();
    let steve = Uuid::from_u128(1);
    journal.joined(steve, "Steve", false);
    // 世界线程没了，连接随后都断开。 / The world thread is gone and the connections follow.
    journal.left(steve, "Steve", seconds(5), LeaveReason::Shutdown, None);
    journal.ended(WorldStop::Failed);
    let crash = desk.seen().pop().unwrap();
    assert_eq!(crash["kind"], "crashed");
    assert_eq!(crash["reason"], "error");
    assert_eq!(crash["report"], "crash-now-server.txt");
    assert_eq!(crash["online"], json!(["Steve"]));
    let kept = bad_end(desk.directory.path()).expect("界面重开还要看");
    assert_eq!(kept.reason, CrashReason::Error);

    let next = Journal::new(Some(desk.timeline.clone()));
    next.begin();
    assert_eq!(bad_end(desk.directory.path()), None, "下次开服清掉");
    next.opened();
    next.ended(WorldStop::Unsaved);
    let unsaved = desk.seen().pop().unwrap();
    assert_eq!(
        (&unsaved["reason"], &unsaved["report"]),
        (&"unsaved".into(), &Value::Null)
    );
    assert_eq!(
        bad_end(desk.directory.path()).unwrap().reason,
        CrashReason::Unsaved
    );
}

#[test]
fn a_start_that_failed_changes_nothing() {
    let desk = Desk::new();
    desk.journal.opened();
    desk.journal.ended(WorldStop::Unsaved);
    let before = (desk.kinds(), bad_end(desk.directory.path()));
    let failed = Journal::new(Some(desk.timeline.clone()));
    failed.begin();
    failed.ended(WorldStop::Failed);
    assert_eq!((desk.kinds(), bad_end(desk.directory.path())), before);
    assert!(before.1.is_some());

    // 开到一半真的崩了：有报告，记一条，提醒也留着，那时多半没人看着。
    // A real crash on the way up: there is a report, so it is recorded and stays on show.
    let crashed = Journal::new(Some(desk.timeline.clone()));
    crashed.begin();
    let reports = desk.directory.path().join("crash-reports");
    fs::create_dir(&reports).unwrap();
    fs::write(reports.join("crash-now-server.txt"), "Crash Report").unwrap();
    crashed.ended(WorldStop::Failed);
    let crash = desk.seen().pop().unwrap();
    assert_eq!(crash["report"], "crash-now-server.txt");
    let kept = bad_end(desk.directory.path()).unwrap();
    assert_eq!(kept.reason, CrashReason::Error);

    // 没有服务器目录的嵌入用法什么都不记。 / Embedded use without a directory records nothing.
    let embedded = Journal::new(None);
    embedded.begin();
    embedded.opened();
    embedded.joined(Uuid::nil(), "Steve", true);
    embedded.ended(WorldStop::Saved);
}

#[test]
fn someone_who_keeps_trying_is_one_entry() {
    let desk = Desk::new();
    for n in 0..60 {
        desk.refuse("Alex", SOURCE, RefuseReason::Whitelist, seconds(n * 5));
    }
    let seen = desk.seen();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(seen[0]["times"].as_u64().unwrap() > 20, "{seen:?}");
    // 不再试了，攒着没写的次数补上。 / Once they give up, the count held back is written.
    desk.settle(seconds(900));
    assert_eq!(desk.seen()[0]["times"], 60);
    assert!(desk.lines() < 12, "改写越来越稀：{} 行", desk.lines());

    // 换了原因、隔了很久再来，都是新的一条。 / Another reason or much later is another entry.
    desk.refuse("Alex", SOURCE, RefuseReason::Banned, seconds(910));
    desk.refuse("Alex", SOURCE, RefuseReason::Whitelist, seconds(1_600));
    let seen = desk.seen();
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert_eq!(seen[2].get("times"), None);
}

/// 扫端口的每次换一个名字：一个地址占不满，全部加起来也占不满；之后每种原因一条，只数次数。
/// 过一个小时重新算。
///
/// A scanner with a new name every time: neither one address nor all of them can fill the
/// timeline. The rest is one entry per reason with a count, and an hour later it starts afresh.
#[test]
fn a_flood_of_strangers_leaves_the_timeline_readable() {
    let desk = Desk::new();
    for n in 0..500 {
        desk.refuse(
            &format!("bot{n}"),
            SOURCE,
            RefuseReason::Auth,
            seconds(n / 2),
        );
    }
    assert_eq!(desk.seen().len(), PER_SOURCE + 1);
    let rest = desk.seen().pop().unwrap();
    assert_eq!(
        (&rest["name"], &rest["reason"]),
        (&Value::Null, &"auth".into())
    );
    // 别的地址来的朋友不受影响。 / A friend from elsewhere still shows.
    desk.refuse(
        "Alex",
        "198.51.100.7",
        RefuseReason::Whitelist,
        seconds(250),
    );
    assert_eq!(desk.seen().pop().unwrap()["name"], "Alex");

    for n in 0..5_000 {
        let source = format!("10.0.{}.{}", n / 250, n % 250);
        desk.refuse(
            &format!("net{n}"),
            &source,
            RefuseReason::Auth,
            seconds(251),
        );
    }
    assert_eq!(desk.seen().len(), PER_WINDOW + 1);
    let sources = desk.journal.notes().budget.sources.len();
    assert!(sources <= PER_WINDOW, "{sources}");
    desk.settle(seconds(900));
    let counted: u64 = desk
        .seen()
        .iter()
        .map(|entry| entry["times"].as_u64().unwrap_or(1))
        .sum();
    assert_eq!(counted, 5_501, "一次都没漏数");

    desk.refuse("Late", SOURCE, RefuseReason::Auth, seconds(3_700));
    assert_eq!(desk.seen().pop().unwrap()["name"], "Late");
}

/// 走内网穿透、转发的人地址都一样：一群朋友个个有名字。同一个宿舍来的也够用。
/// Behind a tunnel or relay everyone has the same address: a group of friends keep their names,
/// and so do those from one dormitory.
#[test]
fn friends_behind_one_address_keep_their_names() {
    for source in [
        "127.0.0.1",
        "::1",
        "192.168.1.1",
        "100.100.1.2",
        "fd00::1",
        SOURCE,
    ] {
        let desk = Desk::new();
        let count = if source == SOURCE { 12 } else { PER_WINDOW };
        for n in 0..count {
            let name = format!("Friend{n}");
            desk.refuse(&name, source, RefuseReason::Whitelist, seconds(n as u64));
        }
        let seen = desk.seen();
        assert_eq!(seen.len(), count, "{source}");
        assert!(seen.iter().all(|entry| entry["name"].is_string()));
        // 总数还是有限的。 / The total is still limited.
        for n in 0..100 {
            desk.refuse(&format!("bot{n}"), source, RefuseReason::Auth, seconds(60));
        }
        assert!(desk.seen().len() <= PER_WINDOW + 1, "{source}");
    }
}

#[test]
fn lag_is_one_entry_from_its_beginning_to_its_end() {
    let desk = Desk::new();
    desk.lag(&slow("Steve", 80.0, MOBS), seconds(0));
    // 十几秒后才点得出插件的名字，也更厉害了。 / A plugin gets its name after a while.
    let shop = LagCause::Plugin {
        name: "shop".into(),
    };
    desk.lag(&slow("Steve", 90.04, shop.clone()), seconds(5));
    desk.lag(&slow("Steve", 70.0, MOBS), seconds(12));
    let seen = desk.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0]["cause"]["name"], "shop", "照最厉害的那几秒写");
    assert_eq!(
        (&seen[0]["worstMs"], &seen[0]["endedAtMs"]),
        (&90.0.into(), &Value::Null)
    );
    desk.calm(seconds(20));
    desk.calm(seconds(30));
    let ended = desk.seen()[0]["endedAtMs"].clone();
    assert!(ended.as_u64().is_some());

    // 刚好起来又卡：还是那一条。 / Lagging again right away continues the entry.
    desk.lag(&slow("Steve", 60.0, MOBS), seconds(60));
    assert_eq!(desk.seen().len(), 1);
    assert_eq!(desk.seen()[0]["endedAtMs"], Value::Null);
    desk.calm(seconds(70));
    assert!(desk.seen()[0]["endedAtMs"].as_u64().is_some());
    // 别人那里卡、或者隔了很久，是另一次。 / Elsewhere, or much later, it is another spell.
    desk.lag(&slow("Alex", 60.0, MOBS), seconds(80));
    desk.calm(seconds(90));
    desk.lag(&slow("Alex", 60.0, MOBS), seconds(400));
    assert_eq!(desk.seen().len(), 3);
    // 停服时还在卡的到停服为止。 / Lag still going on ends with the server.
    desk.journal.opened();
    desk.journal.ended(WorldStop::Saved);
    assert!(desk.seen()[2]["endedAtMs"].as_u64().is_some());
}

/// 两处轮流时好时坏一整天：还是两条，写得也越来越稀，最后的样子对得上。
///
/// Two places lagging on and off in turn for a whole day: still two entries, written ever more
/// slowly, and right in the end.
#[test]
fn endless_flapping_does_not_fill_the_file() {
    let desk = Desk::new();
    let day = 24 * 3_600;
    for at in (0..day).step_by(20) {
        let who = if at % 40 == 0 { "Steve" } else { "Alex" };
        desk.lag(&slow(who, 60.0, MOBS), seconds(at));
        desk.calm(seconds(at + 10));
        desk.settle(seconds(at + 15));
    }
    desk.settle(seconds(day + 300));
    let seen = desk.seen();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(seen.iter().all(|lag| lag["endedAtMs"].as_u64().is_some()));
    assert!(desk.lines() < 400, "{} 行", desk.lines());
}

#[test]
fn small_hiccups_are_recorded_once_and_longer_ones_again() {
    let desk = Desk::new();
    let mut notes = desk.journal.notes();
    let mut counts = |ms: f64, after: u64| notes.counts(ms, desk.now + seconds(after));
    assert!(counts(300.0, 0));
    assert!(!counts(320.0, 60));
    assert!(!counts(260.0, 300));
    assert!(counts(900.0, 310), "长得多的要记");
    assert!(!counts(400.0, 600));
    assert!(counts(400.0, 950), "十分钟后重新算");
    drop(notes);
    let hitch = |ms| HitchDetail {
        at_ms: 0,
        ms,
        place: LagPlace::Process,
        costs: Vec::new(),
    };
    desk.journal.hitch(&hitch(500.0));
    desk.journal.hitch(&hitch(612.345));
    let seen = desk.seen();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(
        (&seen[0]["ms"], &seen[0]["place"]["kind"]),
        (&612.3.into(), &"process".into())
    );
}

/// 不等存盘就退出：进程马上没了，当场要写进文件。
/// Quitting without the save: the process is about to be gone, so it must be in the file now.
#[test]
fn a_forced_quit_is_in_the_file_at_once() {
    let desk = Desk::new();
    desk.journal.opened();
    desk.journal.joined(Uuid::from_u128(1), "Steve", false);
    // 正卡着、又有人反复进不来：最常强退的时候。 / Mid-lag, with someone knocking all along.
    desk.journal.lagging(&slow("Steve", 80.0, MOBS));
    for _ in 0..20 {
        desk.refuse("Alex", SOURCE, RefuseReason::Whitelist, Duration::ZERO);
    }
    desk.journal.stopping(None);
    desk.journal.forced();
    let path = desk.directory.path();
    let text = fs::read_to_string(path.join("bamboo-timeline.jsonl")).unwrap();
    let latest = |kind: &str| {
        let mut entries = text.lines().rev().map(|line| {
            let entry = serde_json::from_str::<Value>(line);
            entry.unwrap()
        });
        entries.find(|entry| entry["kind"] == kind).unwrap()
    };
    assert!(latest("lag")["endedAtMs"].is_u64(), "卡到退出为止");
    assert_eq!(latest("refused")["times"], 20);
    let last: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    assert_eq!(
        (&last["kind"], &last["reason"]),
        (&"crashed".into(), &"unsaved".into())
    );
    assert_eq!(last["online"], json!(["Steve"]));
    assert_eq!(
        bad_end(desk.directory.path()).unwrap().reason,
        CrashReason::Unsaved
    );
}

/// 还没开起来就被强制退出：和没开过一样。 / Forced to quit before it opened: as if never started.
#[test]
fn a_quit_before_the_world_opened_is_no_loss() {
    let desk = Desk::new();
    desk.journal.forced();
    assert_eq!(desk.seen(), Vec::<Value>::new());
    assert_eq!(bad_end(desk.directory.path()), None);
    assert!(!desk.directory.path().join("bamboo-running.json").exists());
}
