use super::*;

/// 随便一个整 21 分钟的时刻，各种格子都从这里开始。
/// Some moment at a whole multiple of 21 minutes, where cells of every size begin.
const START: u64 = 1_260 * 1_427_000 * 1_000;

fn second(tps: f64, peak: f64) -> Second {
    Second {
        tps: Some(tps),
        mspt: Some(peak / 2.0),
        mspt_peak: Some(peak),
        island_peak: Some(peak as f32 / 4.0),
        players: 3,
        islands: Some(2),
        cpu: 12.5,
        system_cpu: 40.0,
        memory: 512 << 20,
        system_memory: 9 << 30,
    }
}

fn recorder(directory: &Path) -> Recorder {
    let recorder = Recorder::default();
    recorder.keep_in(directory);
    recorder
}

/// 从 `START` 起第 `from` 到第 `to` 秒都开着服。 / A server running over these seconds.
fn run(recorder: &Recorder, seconds: Range<u64>, sample: impl Fn(u64) -> Second) {
    for at in seconds {
        recorder.push(START + at * 1_000, &sample(at));
    }
}

fn at(seconds: u64) -> u64 {
    START + seconds * 1_000
}

#[test]
fn packed_numbers_stay_within_a_thirtieth_of_a_percent() {
    for value in [0.0, 0.01, 1.0, 7.99, 8.0, 15.99, 16.0, 19.98, 50.0, 100.0] {
        assert!((unpack(pack(value)) - value).abs() <= 0.5 / FINE + value * 3e-4);
    }
    let mut value = 1.0_f32;
    let mut last = 0;
    while value <= LARGEST {
        let packed = pack(value);
        assert!(packed >= last, "大的数编出来也大");
        last = packed;
        let error = (unpack(packed) - value).abs();
        assert!(error <= 0.5 / FINE + value * 2.5e-4, "{value}: {error}");
        value *= 1.003;
    }
    assert!(unpack(pack(f32::NAN)).is_nan());
    assert!(pack(f32::INFINITY) < MISSING);
    assert_eq!(pack(f32::INFINITY), pack(LARGEST));
    assert_eq!(unpack(pack(-1.0)), 0.0);
    let bytes = encode(7, &second(20.0, 40.0).row());
    let (key, row) = decode(&bytes).unwrap();
    assert_eq!((key, row[0], row[3], row[9]), (7, 20.0, 40.0, 512.0));
    let mut torn = bytes;
    torn[12..].fill(0);
    assert!(decode(&torn).is_none());
    assert!(decode(&[0; SLOT]).is_none(), "没写过的不算");
}

/// 平均的照平均，最慢的一秒、最忙的一刻不管缩到多小都还在。
/// Means stay means, and the slowest second survives however far the chart is zoomed out.
#[test]
fn peaks_survive_every_zoom() {
    let directory = tempfile();
    let recorder = recorder(directory.path());
    run(&recorder, 0..3_600, |at| {
        if at == 1_234 {
            second(4.0, 812.0)
        } else {
            second(20.0, 10.0)
        }
    });
    let now = at(3_599);
    for (range, points, step) in [
        (HistoryRange::Hour, 480, 10),
        (HistoryRange::Hour, 7, 520),
        (HistoryRange::Day, 480, 180),
        (HistoryRange::Week, 480, 1_260),
        (HistoryRange::Week, 1, 604_800),
    ] {
        let history = recorder.read(range, points, now);
        assert_eq!(history.step_ms, step * 1_000);
        assert!(history.tps.len() <= points);
        let most =
            |column: &[Option<f64>]| column.iter().flatten().fold(0.0, |a, b| f64::max(a, *b));
        assert_eq!(most(&history.mspt_peak), 812.0, "{range:?} {points}");
        assert_eq!(most(&history.island_peak), 203.0);
        let least = history
            .tps_min
            .iter()
            .flatten()
            .fold(99.0, |a, b| f64::min(a, *b));
        assert_eq!(least, 4.0);
        let mean = history
            .tps
            .iter()
            .flatten()
            .fold(99.0, |a, b| f64::min(a, *b));
        assert!((18.3..=20.0).contains(&mean), "{range:?}: {mean}");
        assert_eq!(history.players.iter().flatten().max(), Some(&3));
        assert_eq!(history.memory.iter().flatten().max(), Some(&(512 << 20)));
        assert_eq!(
            history.system_memory.iter().flatten().max(),
            Some(&(9 << 30))
        );
        assert_eq!(history.from_ms % history.step_ms, 0);
        assert!(history.from_ms + history.step_ms * history.cpu.len() as u64 > now);
    }
    let hour = recorder.read(HistoryRange::Hour, 480, now);
    assert_eq!(hour.tps.len(), 360);
    assert!(hour.tps.iter().all(Option::is_some), "正在攒的那一格也有");
}

/// 没开服的时段是空的；重启后接得上，隔了一天的旧格子不会冒出来。
/// Time without a server is empty, a restart carries on, and slots from a day ago stay away.
#[test]
fn gaps_stay_empty_and_restarts_carry_on() {
    let directory = tempfile();
    let first = recorder(directory.path());
    run(&first, 0..600, |_| second(20.0, 10.0));
    first.rest();
    drop(first);

    let again = recorder(directory.path());
    let quiet = again.read(HistoryRange::Hour, 480, at(1_800));
    assert_eq!(quiet.tps.iter().flatten().count(), 60);
    run(&again, 1_800..2_400, |_| second(15.0, 30.0));
    let history = again.read(HistoryRange::Hour, 480, at(2_399));
    let cells: Vec<usize> = (0..history.tps.len())
        .filter(|&cell| history.tps[cell].is_some())
        .collect();
    assert_eq!(cells.len(), 120);
    assert_eq!(cells[60] - cells[59], 121, "中间二十分钟是断开的");
    assert!(
        history.cpu[cells[59] + 1..cells[60]]
            .iter()
            .all(Option::is_none)
    );

    // 第二天同一时刻，圈转回来，旧的那格不能当成今天的。
    // The same time tomorrow: the ring has come round and yesterday's slot is not today's.
    let tomorrow = again.read(HistoryRange::Hour, 480, at(86_400 + 2_399));
    assert!(tomorrow.tps.iter().all(Option::is_none));
    let day = again.read(HistoryRange::Day, 480, at(86_400));
    assert_eq!(
        day.tps.iter().flatten().count(),
        7,
        "昨天那两段还在一天之内"
    );
    let week = again.read(HistoryRange::Week, 480, at(6 * 86_400));
    assert!(week.tps.iter().flatten().count() >= 1);
    run(&again, 86_400..86_460, |_| second(19.0, 10.0));
    again.rest();
    let day = again.read(HistoryRange::Day, 2_000, at(86_460));
    let last = day.tps.iter().flatten().next_back();
    assert_eq!(last, Some(&19.0));
}

/// 卡得厉害马上重启，新一次开服落在同一格里：重启前的尖峰还在，平均数两段都算，再停一次、钟往回
/// 调也一样。
///
/// Restarted at once because of heavy lag, within the same slot: the peak before it stays, the
/// means cover both parts, and another stop or a clock set back changes nothing.
#[test]
fn a_restart_within_a_slot_keeps_what_came_before() {
    let directory = tempfile();
    let first = recorder(directory.path());
    let laggy = |at| match at {
        44 => second(2.0, 900.0),
        _ => second(10.0, 10.0),
    };
    run(&first, 0..45, laggy);
    first.rest();
    let check = |recorder: &Recorder| {
        for range in [HistoryRange::Day, HistoryRange::Week] {
            let history = recorder.read(range, 2_000, at(119));
            let peaks = history.mspt_peak.iter().flatten();
            assert_eq!(peaks.fold(0.0, |a, b| f64::max(a, *b)), 900.0, "{range:?}");
            let slowest = history.tps_min.iter().flatten();
            assert_eq!(slowest.fold(99.0, |a, b| f64::min(a, *b)), 2.0, "{range:?}");
        }
        // 45 秒约 9.8、13 秒 20，按长短并。 / 45 seconds at about 9.8 and 13 at 20, by length.
        let row = recorder.lock().slots(1, minute(0)..minute(0) + 1)[0].1;
        assert!((11.8..12.4).contains(&row[0]), "{row:?}");
        assert_eq!(row[5], 3.0);
    };
    run(&first, 47..60, |_| second(20.0, 10.0));
    check(&first);
    first.rest();
    check(&first);
    drop(first);

    // 整个面板也重开了，钟又往回调了半分钟。 / The panel restarted too and the clock went back.
    let again = recorder(directory.path());
    again.push(at(59), &second(12.0, 10.0));
    again.rest();
    run(&again, 60..120, |_| second(20.0, 10.0));
    check(&again);
}

fn minute(seconds: u64) -> u32 {
    (at(seconds) / 1_000) as u32 / MINUTES.step
}

/// 最近 10 分钟按秒看；刚重启、每秒的数据没有了，用文件里 10 秒一格的顶上。
/// The last ten minutes by the second; after a restart the file's ten-second slots stand in.
#[test]
fn the_last_ten_minutes_come_by_the_second() {
    let directory = tempfile();
    let first = recorder(directory.path());
    run(&first, 0..900, |at| {
        second(if at == 890 { 3.0 } else { 20.0 }, 10.0)
    });
    let fine = first.read(HistoryRange::TenMinutes, 600, at(899));
    assert_eq!((fine.step_ms, fine.tps.len()), (1_000, 600));
    assert_eq!(
        fine.tps.iter().flatten().filter(|tps| **tps == 3.0).count(),
        1
    );
    assert_eq!(
        first.read(HistoryRange::TenMinutes, 480, at(899)).step_ms,
        2_000
    );
    first.rest();
    drop(first);

    let again = recorder(directory.path());
    run(&again, 902..905, |_| second(18.0, 10.0));
    let mixed = again.read(HistoryRange::TenMinutes, 600, at(904));
    let tail = &mixed.tps[mixed.tps.len() - 5..];
    assert_eq!(tail[2..], [Some(18.0); 3]);
    assert_eq!(mixed.tps.iter().flatten().count(), 600, "{tail:?}");
    assert_eq!(
        mixed.tps[mixed.tps.len() - 15],
        Some(18.3),
        "那 10 秒的平均"
    );
}

/// 断电写坏一格只丢那一格；不是我们的文件就重新开始；写不了的目录还有最近 10 分钟。
/// A torn slot loses itself alone, a foreign file starts over, and without a directory the last
/// ten minutes remain.
#[test]
fn damage_never_spreads() {
    let directory = tempfile();
    let path = directory.path().join(FILE);
    let first = recorder(directory.path());
    run(&first, 0..600, |_| second(20.0, 10.0));
    first.rest();
    drop(first);
    let size = std::fs::metadata(&path).unwrap().len();
    assert_eq!(size, FILE_SIZE);
    assert!(size < 640 * 1024);

    let mut file = OpenOptions::new().write(true).open(&path).unwrap();
    let key = (START / 1_000) as u32 / TENS.step + 30;
    let slot = TENS.start + u64::from(key % TENS.slots) * SLOT as u64;
    file.seek(SeekFrom::Start(slot + 9)).unwrap();
    file.write_all(&[0xff; 11]).unwrap();
    drop(file);
    let again = recorder(directory.path());
    let hour = again.read(HistoryRange::Hour, 480, at(600));
    assert_eq!(hour.tps.iter().flatten().count(), 59);
    drop(again);

    std::fs::write(&path, "something else").unwrap();
    let fresh = recorder(directory.path());
    let hour = fresh.read(HistoryRange::Hour, 480, at(600));
    assert!(hour.tps.iter().all(Option::is_none));
    run(&fresh, 600..700, |_| second(20.0, 10.0));
    let hour = fresh.read(HistoryRange::Hour, 480, at(699));
    assert_eq!(hour.tps.iter().flatten().count(), 10);

    let homeless = recorder(&directory.path().join("missing"));
    run(&homeless, 0..60, |_| second(20.0, 10.0));
    let minutes = homeless.read(HistoryRange::TenMinutes, 600, at(59));
    assert_eq!(minutes.tps.iter().flatten().count(), 60);
}

/// 暂停、冲刺时有的数没有，别的照记。 / Numbers missing while paused leave the others alone.
#[test]
fn missing_numbers_are_empty_and_the_rest_is_kept() {
    let recorder = Recorder::default();
    let paused = Second {
        cpu: 3.0,
        memory: 1 << 30,
        ..Second::default()
    };
    recorder.push(START, &paused);
    let history = recorder.read(HistoryRange::Hour, 480, START);
    let json = serde_json::to_value(&history).unwrap();
    let last = history.tps.len() - 1;
    assert_eq!(json["tpsMin"][last], serde_json::Value::Null);
    assert_eq!(json["islands"][last], serde_json::Value::Null);
    assert_eq!(
        (&json["players"][last], &json["cpu"][last]),
        (&0.into(), &3.0.into())
    );
    assert_eq!(json["memory"][last], 1 << 30);
    assert_eq!(json["stepMs"], 10_000);

    let unset = Recorder::default();
    unset.push(5_000, &paused);
    let history = unset.read(HistoryRange::Week, 480, 5_000);
    assert_eq!((history.from_ms, history.cpu[0]), (0, Some(3.0)));
}

/// 到了页面上还是一两位小数。 / Numbers still have a decimal or two when they reach the page.
#[test]
fn numbers_reach_the_page_rounded() {
    let recorder = Recorder::default();
    let odd = Second {
        cpu: 3.3,
        ..second(19.98, 0.7)
    };
    recorder.push(START, &odd);
    for range in [HistoryRange::TenMinutes, HistoryRange::Hour] {
        let json = serde_json::to_value(recorder.read(range, 480, START)).unwrap();
        let last = |column: &str| json[column].as_array().unwrap().last().unwrap().clone();
        assert_eq!(last("tps"), 19.98);
        assert_eq!(last("mspt"), 0.35);
        assert_eq!(last("msptPeak"), 0.7);
        assert_eq!(last("cpu"), 3.3);
    }
}

fn tempfile() -> Folder {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("bamboo-history-{}-{next}", std::process::id()));
    std::fs::create_dir_all(&path).unwrap();
    Folder(path)
}

struct Folder(std::path::PathBuf);

impl Folder {
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 报数用：`cargo test --release … cost -- --ignored --nocapture`。
/// For the figures: `cargo test --release … cost -- --ignored --nocapture`.
#[test]
#[ignore = "只报数字"]
fn cost() {
    let directory = tempfile();
    let recorder = recorder(directory.path());
    let day = 86_400;
    let started = std::time::Instant::now();
    run(&recorder, 0..day, |at| second(20.0, (at % 50) as f64));
    let each = started.elapsed() / day as u32;
    let seconds = recorder.lock().seconds.capacity() * std::mem::size_of::<(u32, Row)>();
    let book = std::mem::size_of::<Book>() + seconds;
    println!(
        "一秒一次采样 {each:?}；常驻内存约 {} KB；文件 {} KB",
        book / 1024,
        FILE_SIZE / 1024
    );
    for range in [
        HistoryRange::TenMinutes,
        HistoryRange::Hour,
        HistoryRange::Day,
        HistoryRange::Week,
    ] {
        let started = std::time::Instant::now();
        for _ in 0..200 {
            std::hint::black_box(recorder.read(range, 480, at(day - 1)));
        }
        let each = started.elapsed() / 200;
        let json = serde_json::to_value(recorder.read(range, 480, at(day - 1))).unwrap();
        let size = json.to_string().len();
        println!("{range:?} 480 格：{each:?}，JSON {} KB", size / 1024);
    }
}
