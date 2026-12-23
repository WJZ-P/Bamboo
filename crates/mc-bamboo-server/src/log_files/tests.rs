use std::{fs, io::Write};

use flate2::{Compression, write::GzEncoder};

use super::*;

fn gz(path: &Path, text: &[u8]) {
    let mut out = GzEncoder::new(fs::File::create(path).unwrap(), Compression::fast());
    out.write_all(text).unwrap();
    out.finish().unwrap();
}

fn logs() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("logs")).unwrap();
    temp
}

fn page(dir: &Path, day: &str, offset: usize, limit: usize, query: &str) -> LogPage {
    read(dir, day, offset, limit, query).unwrap().unwrap()
}

fn messages(page: &LogPage) -> Vec<&str> {
    page.lines.iter().map(|line| &*line.message).collect()
}

#[test]
fn a_day_is_its_archives_in_order_and_the_file_being_written() {
    let temp = logs();
    let dir = temp.path();
    let logs = dir.join("logs");
    let today = Local::now().date_naive();
    // 10 排在 9 后面，不按字母排。 / 10 comes after 9, not by the alphabet.
    for number in [10, 9] {
        let line = format!("{today} 08:00:00.250  INFO a::b: part {number}\n");
        gz(
            &logs.join(format!("{today}-{number}.log.gz")),
            line.as_bytes(),
        );
    }
    let latest = format!("{today} 09:00:00.500  WARN last: now k=1\n  at frame: one\r\nno break");
    fs::write(logs.join("latest.log"), latest).unwrap();
    fs::write(logs.join("2020-02-02-1.log"), "old\n").unwrap();
    fs::write(logs.join("2020-02-30-1.log"), "没有这一天\n").unwrap();
    fs::write(logs.join("notes.txt"), "x").unwrap();

    let days = days(dir).unwrap();
    let names: Vec<_> = days.iter().map(|day| &*day.day).collect();
    let today = today.to_string();
    assert_eq!(names, [&*today, "2020-02-02"]);
    assert_eq!(days[1].bytes, 4);

    let all = page(dir, &today, 0, 100, "");
    assert_eq!(
        messages(&all),
        [
            "part 9",
            "part 10",
            "now k=1",
            "  at frame: one",
            "no break"
        ]
    );
    assert!(!all.more);
    let ids: Vec<_> = all.lines.iter().map(|line| line.id).collect();
    assert_eq!(ids, [0, 1, 2, 3, 4]);
    assert_eq!(
        (all.lines[0].level, &*all.lines[0].target),
        ("INFO", "a::b")
    );
    // 没写时间的行跟着上一行。 / Lines without a time follow the one before.
    let (warn, frame) = (&all.lines[2], &all.lines[3]);
    assert_eq!((frame.level, &*frame.target), ("WARN", ""));
    assert_eq!(frame.timestamp_ms, warn.timestamp_ms);
    assert_eq!(warn.timestamp_ms - all.lines[1].timestamp_ms, 3_600_250);

    // 分页接得上，跳着翻、重复翻也一样。 / Pages fit together, in any order and again.
    for _ in 0..2 {
        for offset in [0, 1, 2, 3, 4, 2] {
            let one = page(dir, &today, offset, 1, "");
            assert_eq!(one.lines, all.lines[offset..=offset]);
            assert_eq!(one.more, offset < 4);
        }
    }
    assert_eq!(page(dir, &today, 9, 5, ""), LogPage::default());

    // 搜索不分大小写，行号还是原来的；没写时间的行照样有时间。
    // A search ignores case, keeps line numbers, and lines without a time still get one.
    let found = page(dir, &today, 1, 1, "PART");
    assert_eq!((messages(&found), found.lines[0].id), (vec!["part 10"], 1));
    assert!(!found.more);
    assert_eq!(page(dir, &today, 0, 9, "frame").lines, all.lines[3..4]);

    for wrong in ["2020-02-01", "../logs", "latest", "", "2020-02-30"] {
        assert_eq!(read(dir, wrong, 0, 10, "").unwrap(), None, "{wrong}");
    }
}

#[test]
fn a_damaged_archive_gives_what_it_has_and_says_so() {
    let temp = logs();
    let path = temp.path().join("logs/2026-01-01-1.log.gz");
    let mut text = String::new();
    let mut seed = 1u32;
    for number in 0..5000 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        text += &format!("line {number} {seed}\n");
    }
    gz(&path, text.as_bytes());
    let whole = fs::read(&path).unwrap();
    fs::write(&path, &whole[..whole.len() / 2]).unwrap();
    fs::write(temp.path().join("logs/2026-01-01-2.log"), "after\n").unwrap();
    let mut offset = 0;
    let mut last = Vec::new();
    loop {
        let page = page(temp.path(), "2026-01-01", offset, 1000, "");
        offset += page.lines.len();
        last.extend(page.lines);
        if !page.more {
            break;
        }
    }
    assert!(offset > 1000, "{offset}");
    let [.., note, after] = &last[..] else {
        panic!()
    };
    assert!(
        note.level == "WARN" && note.message.contains("2026-01-01-1.log.gz"),
        "{note:?}"
    );
    assert_eq!(after.message, "after");
}

/// 没有换行的一大坨、很多行：一行、一页都有上限。
/// One huge line and very many lines: a line and a page both have a limit.
#[test]
fn a_page_is_bounded_whatever_the_file_holds() {
    let temp = logs();
    let logs = temp.path().join("logs");
    gz(&logs.join("2026-01-01-1.log.gz"), &vec![b'x'; 2 << 20]);
    let huge = page(temp.path(), "2026-01-01", 0, 10, "");
    assert_eq!(
        (huge.lines.len(), huge.lines[0].message.len()),
        (1, MAX_LINE)
    );
    gz(
        &logs.join("2026-01-02-1.log.gz"),
        "0123456789\n".repeat(3000).as_bytes(),
    );
    assert_eq!(
        page(temp.path(), "2026-01-02", 0, usize::MAX, "")
            .lines
            .len(),
        MAX_LINES
    );
    let long = "y".repeat(MAX_LINE) + "\n";
    gz(
        &logs.join("2026-01-03-1.log.gz"),
        long.repeat(40).as_bytes(),
    );
    let full = page(temp.path(), "2026-01-03", 0, 1000, "");
    assert_eq!((full.lines.len(), full.more), (MAX_PAGE / MAX_LINE, true));
    let kept = HALF_READ.lock().unwrap();
    assert!(kept.len() <= KEPT);
}

#[cfg(unix)]
#[test]
fn only_listed_reports_are_read_and_links_are_not_followed() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    assert!(reports(dir).unwrap().is_empty() && days(dir).unwrap().is_empty());
    let folder = dir.join("crash-reports");
    fs::create_dir(&folder).unwrap();
    fs::write(dir.join("secret.txt"), "secret").unwrap();
    let crash = "crash-2026-12-23_21.40.05-server.txt";
    let dead = "island-dead-2026-12-23_21.40.06-2-server.txt";
    fs::write(folder.join(crash), "boom").unwrap();
    fs::write(folder.join(dead), "stuck").unwrap();
    fs::write(folder.join("other.txt"), "x").unwrap();
    let link = "crash-2026-12-24_00.00.00-server.txt";
    std::os::unix::fs::symlink(dir.join("secret.txt"), folder.join(link)).unwrap();

    let listed = reports(dir).unwrap();
    let names: Vec<_> = listed.iter().map(|report| &*report.name).collect();
    assert_eq!(names, [dead, crash]);
    assert_eq!(listed[0].kind, ReportKind::IslandDead);
    assert_eq!(listed[0].at_ms - listed[1].at_ms, 1000);
    assert_eq!(listed[1].bytes, 4);
    assert_eq!(read_report(dir, crash).unwrap().unwrap(), "boom");
    let climb = format!("../crash-reports/{crash}");
    for wrong in [
        link,
        "other.txt",
        "../secret.txt",
        &climb,
        &crash.to_uppercase(),
        "",
    ] {
        assert_eq!(read_report(dir, wrong).unwrap(), None, "{wrong}");
    }
}
