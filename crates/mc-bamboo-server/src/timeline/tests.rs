use std::fs::File;

use super::*;

fn joined(name: &str) -> Event {
    Event::Joined {
        uuid: String::new(),
        name: name.to_owned(),
        first: false,
    }
}

fn hitch(ms: f64) -> Event {
    Event::Hitch {
        ms,
        place: LagPlace::Server,
    }
}

fn names(page: &Page) -> Vec<&str> {
    let names = page.events.iter().map(|entry| entry["name"].as_str());
    names.map(Option::unwrap_or_default).collect()
}

#[test]
fn pages_run_from_the_newest_and_updates_keep_their_place() {
    let directory = tempfile::tempdir().unwrap();
    let timeline = Timeline::open(directory.path());
    let mut changes = timeline.subscribe();
    for name in ["a", "b", "c"] {
        timeline.record(&joined(name));
    }
    let id = timeline.record(&hitch(120.0));
    let page = timeline.page(None, 2, None);
    assert!(page.more);
    assert_eq!(page.events[0]["kind"], "hitch");
    assert_eq!(page.events[1]["name"], "c");
    let rest = timeline.page(page.events[1]["id"].as_u64(), 10, None);
    assert_eq!((names(&rest), rest.more), (vec!["b", "a"], false));

    let at = page.events[0]["atMs"].clone();
    timeline.update(id, &hitch(300.0));
    let only = timeline.page(None, 10, Some(&["hitch".to_owned()]));
    assert_eq!(only.events.len(), 1);
    assert_eq!(only.events[0]["ms"], 300.0);
    assert_eq!(only.events[0]["atMs"], at);
    let seen = std::iter::from_fn(|| changes.try_recv().ok()).count();
    assert_eq!(seen, 5);
}

#[test]
fn entries_read_like_the_types_of_the_ui() {
    let directory = tempfile::tempdir().unwrap();
    let timeline = Timeline::open(directory.path());
    timeline.record(&Event::Roster {
        by: Who::Player {
            uuid: "u".into(),
            name: "Zhu".into(),
        },
        list: Roster::IpBans,
        add: true,
        name: "192.0.2.7".into(),
    });
    let entry = &timeline.page(None, 1, None).events[0];
    assert_eq!(entry["kind"], "roster");
    assert_eq!(entry["list"], "ipBans");
    assert_eq!(
        entry["by"],
        serde_json::json!({ "kind": "player", "uuid": "u", "name": "Zhu" })
    );

    let refused = |times| Event::Refused {
        uuid: None,
        name: Some("Alex".into()),
        reason: RefuseReason::Whitelist,
        detail: None,
        times,
    };
    timeline.record(&refused(1));
    timeline.record(&refused(3));
    let page = timeline.page(None, 2, None);
    assert_eq!(page.events[0]["times"], 3);
    assert_eq!(page.events[1].get("times"), None, "只有一次时不写");
    assert_eq!(page.events[1]["detail"], Value::Null);

    // 插件的 id 曾经盖掉这一条自己的编号，整条就读不回来了。
    // The plugin's id used to overwrite the entry's own, and the entry could not be read back.
    let number = timeline.record(&Event::Plugin {
        by: Who::Panel,
        plugin: "shop".into(),
        what: PluginChange::Installed,
        detail: Some("1.0.0".into()),
    });
    let page = timeline.page(None, 1, Some(&["plugin".into()]));
    assert_eq!(page.events[0]["id"], number);
    assert_eq!(page.events[0]["plugin"], "shop");
}

/// 重新打开接着往下编号；写坏的行、断电留下的半行只坏自己那一条。
///
/// Opening again carries the numbers on. A damaged line, or half a line left by a power cut,
/// only loses that entry.
#[test]
fn a_timeline_survives_restarts_and_damaged_lines() {
    let directory = tempfile::tempdir().unwrap();
    let timeline = Timeline::open(directory.path());
    let first = timeline.record(&joined("a"));
    let changed = timeline.record(&hitch(120.0));
    timeline.update(changed, &hitch(260.0));
    drop(timeline);

    let path = directory.path().join(FILE);
    let mut text = fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().count(), 3, "{text}");
    text.push_str("not json\n{\"id\":77}\n\0\0\0\n{\"id\":3,\"atMs\":1,\"kind\":\"join");
    fs::write(&path, text).unwrap();

    let timeline = Timeline::open(directory.path());
    let page = timeline.page(None, 10, None);
    assert_eq!(page.events.len(), 2);
    assert_eq!(page.events[0]["ms"], 260.0);
    assert_eq!(timeline.record(&joined("b")), changed + 1);
    drop(timeline);
    let timeline = Timeline::open(directory.path());
    let page = timeline.page(None, 10, None);
    assert_eq!(names(&page), ["b", "", "a"]);
    assert_eq!(page.events[2]["id"], first);
}

/// 一个目录只有一份：同一个进程再打开拿到的是同一份；别的进程占着时看得到旧的，自己记的只留
/// 在内存里，不往文件里插。
///
/// A directory has one timeline. This process opening it again gets the same one; while another
/// process has it, the old entries show and new ones stay in memory, out of its file.
#[test]
fn only_one_process_writes_a_directory() {
    let directory = tempfile::tempdir().unwrap();
    let timeline = Timeline::open(directory.path());
    let again = Timeline::open(&directory.path().join("."));
    timeline.record(&joined("a"));
    assert_eq!(names(&again.page(None, 5, None)), ["a"]);
    timeline.flush();
    drop((timeline, again));

    let written = fs::read(directory.path().join(FILE)).unwrap();
    let theirs = File::open(directory.path().join("bamboo.lock")).unwrap();
    theirs.try_lock().unwrap();
    let watching = Timeline::open(directory.path());
    assert!(watching.home().is_none());
    watching.record(&joined("b"));
    watching.flush();
    assert_eq!(names(&watching.page(None, 5, None)), ["b", "a"]);
    drop(watching);
    assert_eq!(fs::read(directory.path().join(FILE)).unwrap(), written);

    // 目录没了也不能把服务器拖垮。 / A directory that is gone must not take the server down.
    let gone = Timeline::open(&directory.path().join("gone"));
    gone.record(&joined("c"));
    assert_eq!(names(&gone.page(None, 5, None)), ["c"]);
}

/// 写满 1 MB 换一份，最多留两份；翻页一直翻得到最早的，编号不重。
///
/// The file is replaced at 1 MB and two are kept at most. Pages reach the oldest entry left, and
/// no id comes twice.
#[test]
fn old_entries_are_read_from_the_files_and_the_files_stay_small() {
    let directory = tempfile::tempdir().unwrap();
    let timeline = Timeline::open(directory.path());
    let long = "x".repeat(200);
    let lag = timeline.record(&hitch(1.0));
    for n in 0..3_000 {
        timeline.record(&joined(&format!("{n}{long}")));
    }
    // 早就不在内存里的那一条还改得了，时刻不变。 / An entry that left the memory can be changed.
    timeline.flush();
    timeline.update(lag, &hitch(9.0));
    timeline.flush();
    let kinds = ["hitch".to_owned()];
    let found = timeline.page(None, 5, Some(&kinds));
    assert_eq!(found.events.len(), 1);
    assert_eq!(found.events[0]["ms"], 9.0);
    assert!(!directory.path().join(OLDER_FILE).exists());

    for n in 3_000..12_000 {
        timeline.record(&joined(&format!("{n}{long}")));
    }
    timeline.flush();
    let size = |name| fs::metadata(directory.path().join(name)).unwrap().len();
    assert!((MAX_FILE..MAX_FILE + 1_000).contains(&size(OLDER_FILE)));
    assert!(size(FILE) < MAX_FILE);

    let check = |timeline: &Timeline| {
        let mut before = None;
        let mut ids = Vec::new();
        loop {
            let page = timeline.page(before, 1_700, None);
            ids.extend(
                page.events
                    .iter()
                    .map(|entry| entry["id"].as_u64().unwrap()),
            );
            before = ids.last().copied();
            if !page.more {
                break;
            }
        }
        assert!(ids.is_sorted_by(|a, b| a > b), "从新到旧，不重");
        assert_eq!(ids[0], 12_001);
        assert_eq!(
            ids.len() as u64,
            ids[0] - ids[ids.len() - 1] + 1,
            "中间不缺"
        );
        assert!(ids.len() > 4_000, "{}", ids.len());
        let mut walked = 0;
        timeline.walk(|_| {
            walked += 1;
            ControlFlow::Continue(())
        });
        assert_eq!(walked, ids.len());
    };
    check(&timeline);
    drop(timeline);
    check(&Timeline::open(directory.path()));
}

/// 旧的那份正被别的程序占着、换不了：照样一条不少地写下去，放开之后再换。
/// Another program holds the older file so it cannot be replaced: every entry is still written,
/// and it is replaced once let go.
#[test]
fn a_file_that_cannot_be_replaced_loses_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let older = directory.path().join(OLDER_FILE);
    fs::create_dir_all(older.join("held")).unwrap();
    let written = || {
        let text = fs::read_to_string(directory.path().join(FILE)).unwrap();
        text.lines().count()
    };
    let timeline = Timeline::open(directory.path());
    let long = "x".repeat(1_000);
    for _ in 0..1_500 {
        timeline.record(&joined(&long));
    }
    timeline.flush();
    assert_eq!(written(), 1_500);
    for name in ["a", "b", "c"] {
        timeline.record(&joined(name));
    }
    timeline.flush();
    assert_eq!(written(), 1_503);

    fs::remove_dir_all(&older).unwrap();
    timeline.record(&joined("d"));
    timeline.flush();
    timeline.record(&joined("e"));
    timeline.flush();
    assert_eq!(written(), 1);
    drop(timeline);
    let again = Timeline::open(directory.path());
    assert_eq!(again.page(None, 2_000, None).events.len(), 1_505);
}

/// 文件一时写不进去：等着的那一方多等一会儿，写成了才算完。
/// The file cannot be written for a moment: whoever waits gets it written, not just an attempt.
#[test]
fn a_flush_tries_again_until_it_is_written() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(FILE);
    let timeline = Timeline::open(directory.path());
    fs::create_dir(&path).unwrap();
    let freed = thread::spawn({
        let path = path.clone();
        move || {
            thread::sleep(Duration::from_millis(400));
            fs::remove_dir(path).unwrap();
        }
    });
    timeline.record(&joined("a"));
    timeline.record(&joined("b"));
    timeline.flush();
    assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 2);
    freed.join().unwrap();
}

/// 上一次跑着跑着没了：补记一条，时刻是最后活着的时候；没说完的卡顿也到那时为止。
///
/// The last run vanished: it gets an entry at the time of its last sign of life, and the lag it
/// left open ends there.
#[test]
fn a_run_that_vanished_is_recorded_when_the_directory_is_opened() {
    let directory = tempfile::tempdir().unwrap();
    let timeline = Timeline::open(directory.path());
    let lag = |ended_at_ms| Event::Lag {
        ended_at_ms,
        place: LagPlace::Server,
        cause: LagCause::Starved,
        spot: None,
        worst_ms: 80.0,
    };
    timeline.record_at(500, &lag(Some(700)));
    timeline.record_at(1_000, &lag(None));
    let marker = RunMarker::begin(directory.path());
    marker.refresh(vec!["Steve".to_owned()]);
    drop((marker, timeline));

    let timeline = Timeline::open(directory.path());
    let page = timeline.page(None, 5, None);
    let [crash, lag, before] = &page.events[..] else {
        panic!("{page:?}")
    };
    assert_eq!(before["endedAtMs"], 700, "早就好了的不动");
    assert_eq!(crash["kind"], "crashed");
    assert_eq!(crash["reason"], "killed");
    assert_eq!(crash["online"], serde_json::json!(["Steve"]));
    assert_eq!(crash["atMs"], crash["lastAliveMs"]);
    assert_eq!(lag["endedAtMs"], crash["lastAliveMs"]);
    assert_eq!(
        (&lag["atMs"], &lag["worstMs"]),
        (&1_000.into(), &80.0.into())
    );
    let known = run_marker::bad_end(directory.path()).unwrap();
    assert_eq!(known.at_ms, crash["atMs"].as_u64().unwrap());
    drop(timeline);
    let again = Timeline::open(directory.path());
    assert_eq!(again.page(None, 5, None).events.len(), 3, "只补记一次");
}

/// 重启时停下了却没再开起来：当场记一条，关掉再开还提醒，也不会再补记一次；下次开服才清掉。
///
/// A restart that did not come back: recorded at once, still known after closing and opening
/// again without a second entry, and cleared by the next start.
#[test]
fn a_restart_that_stayed_down_is_known_until_the_next_start() {
    let directory = tempfile::tempdir().unwrap();
    let timeline = Timeline::open(directory.path());
    timeline.stayed_down();
    // 崩在开服路上的已经记过一条。 / A crash on the way up has its entry already.
    timeline.stayed_down();
    drop(timeline);
    let timeline = Timeline::open(directory.path());
    let page = timeline.page(None, 5, None);
    let [crash] = &page.events[..] else {
        panic!("{page:?}")
    };
    assert_eq!(
        (&crash["kind"], &crash["reason"]),
        (&"crashed".into(), &"error".into())
    );
    let known = run_marker::bad_end(directory.path()).unwrap();
    assert_eq!(known.reason, CrashReason::Error);
    RunMarker::begin(directory.path()).clear();
    assert_eq!(run_marker::bad_end(directory.path()), None);
}
