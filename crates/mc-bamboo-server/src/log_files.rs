//! 翻旧日志和崩溃报告，给管理界面用。只读，不占着文件。
//!
//! 一天的日志是那天的几份 `YYYY-MM-DD-N.log.gz` 接上还在写的 `latest.log`。压缩过的边解边扔，
//! 内存里只有一页，几百 MB 也一样。往后翻的时候解压器留着接着用，不从头再来。
//!
//! Older logs and crash reports for an admin UI. Read only, and no file is held open for long.
//!
//! A day is its `YYYY-MM-DD-N.log.gz` files followed by the `latest.log` still being written.
//! Archives are decompressed as a stream and only one page is ever kept, whatever their size. The
//! decompressor is kept for the next page, which then does not start over.

use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader, Read},
    path::Path,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use cap_std::{ambient_authority, fs::Dir};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime};
use flate2::bufread::GzDecoder;
use serde::Serialize;

use crate::backup::regular;

const LATEST: &str = "latest.log";
/// 一行最多留这么长，再长的截断：坏文件可能一个换行都没有。
/// The most kept of one line; a damaged file may not have a single line break.
const MAX_LINE: usize = 64 * 1024;
/// 时间、级别都在一行的这么多字节里。 / Time and level are within this much of a line.
const HEAD: usize = 32;
/// 一页最多这么多行、这么大。 / The most lines and bytes in one page.
const MAX_LINES: usize = 1000;
const MAX_PAGE: usize = 2 * 1024 * 1024;
/// 报告最多读这么多。 / The most read of a report.
const MAX_REPORT: u64 = 1024 * 1024;
/// 留着几处翻到一半的，多久没人接着翻就丢掉。
/// How many half-read places are kept, and for how long.
const KEPT: usize = 4;
const KEPT_FOR: Duration = Duration::from_secs(120);

/// 有日志的一天。 / A day with log files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogDay {
    pub day: String,
    /// 这天的文件在盘上多大，压缩过的按压缩后算。 / Size on disk, compressed or not.
    pub bytes: u64,
}

/// 一行，和实时日志一个样子。 / One line, shaped like the live log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogLine {
    /// 这天里的第几行，从 0 数。 / Position within the day, from 0.
    pub id: u64,
    pub timestamp_ms: i64,
    pub level: &'static str,
    pub target: String,
    pub message: String,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct LogPage {
    pub lines: Vec<LogLine>,
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrashReport {
    pub name: String,
    pub at_ms: i64,
    pub kind: ReportKind,
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReportKind {
    /// 有线程崩了，或者看门狗停的服。 / A thread crashed, or the watchdog stopped the server.
    Crash,
    /// 一个岛停掉了，服务器接着跑。 / One island was given up; the server went on.
    IslandDead,
}

/// 有哪几天，新的在前。 / Which days there are, newest first.
pub fn days(server_dir: &Path) -> io::Result<Vec<LogDay>> {
    let Some((_, files)) = files(server_dir)? else {
        return Ok(Vec::new());
    };
    let mut days = BTreeMap::<NaiveDate, u64>::new();
    for file in files {
        *days.entry(file.day).or_default() += file.bytes;
    }
    let days = days.into_iter().rev();
    Ok(days
        .map(|(day, bytes)| LogDay {
            day: day.to_string(),
            bytes,
        })
        .collect())
}

/// 一天里从第 `offset` 行起的一页。`query` 不空时只数、只留包含它的行，不分英文大小写。一页
/// 可能比 `limit` 短（行太长时），还有没有看 `more`。`None` 是没有这一天。
///
/// A page of one day from line `offset`. With a `query` only lines containing it count and are
/// kept, whatever the case of ASCII letters. A page of very long lines may be shorter than
/// `limit`; `more` tells whether anything follows. `None` means there is no such day.
pub fn read(
    server_dir: &Path,
    day: &str,
    offset: usize,
    limit: usize,
    query: &str,
) -> io::Result<Option<LogPage>> {
    let Ok(date) = day.parse::<NaiveDate>() else {
        return Ok(None);
    };
    let Some((dir, mut files)) = files(server_dir)? else {
        return Ok(None);
    };
    files.retain(|file| file.day == date);
    if files.is_empty() {
        return Ok(None);
    }
    // 还在写的那份一直在长，不拿它认是不是同一批文件。
    // The file being written keeps growing, so it does not tell whether the set is the same.
    let archives = files.iter().filter(|file| file.number.is_some());
    let place = Place {
        server: server_dir.to_path_buf(),
        day: date,
        archives: archives
            .map(|file| (file.name.clone(), file.bytes))
            .collect(),
        query: query.to_ascii_lowercase(),
    };
    let mut reader = match take(&place, offset) {
        Some(reader) => reader,
        None => {
            let mut reader = Reader::new(dir, date, files, place.query.clone());
            for _ in 0..offset {
                if reader.advance()?.is_none() {
                    return Ok(Some(LogPage::default()));
                }
            }
            reader
        }
    };
    let mut page = LogPage::default();
    let mut bytes = 0;
    let limit = limit.clamp(1, MAX_LINES);
    while page.lines.len() < limit && bytes < MAX_PAGE {
        let Some(line) = reader.next()? else {
            return Ok(Some(page));
        };
        bytes += line.message.len() + line.target.len();
        page.lines.push(line);
    }
    page.more = reader.peek()?;
    if page.more && !reader.at_latest() {
        keep(place, offset + page.lines.len(), reader);
    }
    Ok(Some(page))
}

/// 崩溃报告，新的在前。 / Crash reports, newest first.
pub fn reports(server_dir: &Path) -> io::Result<Vec<CrashReport>> {
    let Some(dir) = open_dir(server_dir, "crash-reports")? else {
        return Ok(Vec::new());
    };
    let mut reports = Vec::new();
    for entry in dir.entries()? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let (Some(kind), Ok(meta)) = (report_kind(&name), entry.metadata()) else {
            continue;
        };
        if meta.is_file() {
            let written = || meta.modified().map_or(0, |time| millis(time.into_std()));
            reports.push(CrashReport {
                at_ms: report_time(&name).unwrap_or_else(written),
                kind,
                bytes: meta.len(),
                name,
            });
        }
    }
    reports.sort_unstable_by(|a, b| (b.at_ms, &b.name).cmp(&(a.at_ms, &a.name)));
    Ok(reports)
}

/// 一份报告的内容，太长的只给开头。名字只认 [`reports`] 列出来的，`None` 是没有这一份。
/// The text of one report, the beginning of one that is too long. Only names that [`reports`]
/// lists count; `None` means there is no such report.
pub fn read_report(server_dir: &Path, name: &str) -> io::Result<Option<String>> {
    if !reports(server_dir)?
        .iter()
        .any(|report| report.name == name)
    {
        return Ok(None);
    }
    let Some(dir) = open_dir(server_dir, "crash-reports")? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    let file = regular(&dir, name)?;
    file.take(MAX_REPORT).read_to_end(&mut bytes)?;
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

fn report_kind(name: &str) -> Option<ReportKind> {
    name.ends_with(".txt").then_some(())?;
    if name.starts_with("crash-") {
        Some(ReportKind::Crash)
    } else if name.starts_with("island-dead-") {
        Some(ReportKind::IslandDead)
    } else {
        None
    }
}

/// 文件名里的时刻：`crash-2026-12-23_21.40.05-server.txt`。
/// The time in the file name.
fn report_time(name: &str) -> Option<i64> {
    let start = name.find(|c: char| c.is_ascii_digit())?;
    let stamp = name.get(start..start + "2026-12-23_21.40.05".len())?;
    local(NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d_%H.%M.%S").ok()?)
}

fn millis(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |passed| passed.as_millis() as i64)
}

fn local(time: NaiveDateTime) -> Option<i64> {
    Some(
        time.and_local_timezone(Local)
            .earliest()?
            .timestamp_millis(),
    )
}

/// 目录本身可以是链接（有人把日志放在别的盘），里面的文件不跟着链接走。没有就是空的。
/// The directory itself may be a link, as some keep logs on another disk; links inside it are not
/// followed. `None` when it does not exist.
fn open_dir(server_dir: &Path, name: &str) -> io::Result<Option<Dir>> {
    match Dir::open_ambient_dir(server_dir.join(name), ambient_authority()) {
        Ok(dir) => Ok(Some(dir)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LogFile {
    name: String,
    day: NaiveDate,
    /// 那天的第几份，还在写的没有。 / Which of the day's files; none for the one being written.
    number: Option<u32>,
    bytes: u64,
}

/// 全部日志文件，按写的先后。 / Every log file in the order it was written.
fn files(server_dir: &Path) -> io::Result<Option<(Dir, Vec<LogFile>)>> {
    let Some(dir) = open_dir(server_dir, "logs")? else {
        return Ok(None);
    };
    let mut files = Vec::new();
    for entry in dir.entries()? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        // 正好在这时被归档掉的跳过。 / Skip one archived at this very moment.
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let (day, number) = if name == LATEST {
            let written = meta.modified().map(cap_std::time::SystemTime::into_std);
            let written = written.unwrap_or_else(|_| SystemTime::now());
            (DateTime::<Local>::from(written).date_naive(), None)
        } else if let Some((day, number)) = archive_name(&name) {
            (day, Some(number))
        } else {
            continue;
        };
        files.push(LogFile {
            name,
            day,
            number,
            bytes: meta.len(),
        });
    }
    files.sort_unstable_by_key(|file| (file.day, file.number.unwrap_or(u32::MAX)));
    Ok(Some((dir, files)))
}

/// `2026-12-23-4.log.gz` 或没压缩成的 `2026-12-23-4.log`。
fn archive_name(name: &str) -> Option<(NaiveDate, u32)> {
    let stem = name
        .strip_suffix(".log.gz")
        .or_else(|| name.strip_suffix(".log"))?;
    let (day, number) = stem.rsplit_once('-')?;
    Some((day.parse().ok()?, number.parse().ok()?))
}

/// 翻到哪了：同一个目录、同一天、同样的几份文件、同一个搜索词。
/// What is being read: the same directory, day, files and search.
#[derive(Debug, PartialEq, Eq)]
struct Place {
    server: std::path::PathBuf,
    day: NaiveDate,
    archives: Vec<(String, u64)>,
    query: String,
}

struct Kept {
    place: Place,
    offset: usize,
    reader: Reader,
    at: Instant,
}

static HALF_READ: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

fn take(place: &Place, offset: usize) -> Option<Reader> {
    let mut kept = HALF_READ.lock().unwrap_or_else(PoisonError::into_inner);
    kept.retain(|kept| kept.at.elapsed() < KEPT_FOR);
    let found = kept
        .iter()
        .position(|kept| kept.offset == offset && kept.place == *place)?;
    Some(kept.remove(found).reader)
}

fn keep(place: Place, offset: usize, reader: Reader) {
    let mut kept = HALF_READ.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.len() >= KEPT {
        kept.remove(0);
    }
    kept.push(Kept {
        place,
        offset,
        reader,
        at: Instant::now(),
    });
}

/// 一天的几份文件接起来，一行行读。 / The files of one day, read line by line as one.
struct Reader {
    dir: Dir,
    files: std::vec::IntoIter<LogFile>,
    open: Option<(LogFile, Box<dyn BufRead + Send>)>,
    query: String,
    /// 已经读过几行，不管留没留。 / Lines read so far, kept or not.
    seen: u64,
    line: Vec<u8>,
    lower: Vec<u8>,
    /// 最近一个写了时间的行的开头，要用时才拆。 / The head of the last line with a time.
    stamped: Vec<u8>,
    last: (i64, &'static str),
    ahead: Option<LogLine>,
}

impl Reader {
    fn new(dir: Dir, day: NaiveDate, files: Vec<LogFile>, query: String) -> Self {
        Self {
            dir,
            files: files.into_iter(),
            open: None,
            query,
            seen: 0,
            line: Vec::new(),
            lower: Vec::new(),
            stamped: Vec::new(),
            last: (local(day.and_time(NaiveTime::MIN)).unwrap_or(0), "INFO"),
            ahead: None,
        }
    }

    /// 剩下的只有还在写的那份：不留着它的句柄，Windows 上会挡着归档。
    /// Only the file being written is left. Its handle is not kept: on Windows that would get in
    /// the way of archiving it.
    fn at_latest(&self) -> bool {
        self.open
            .as_ref()
            .is_some_and(|(file, _)| file.number.is_none())
    }

    fn peek(&mut self) -> io::Result<bool> {
        if self.ahead.is_none() {
            self.ahead = self.next()?;
        }
        Ok(self.ahead.is_some())
    }

    fn next(&mut self) -> io::Result<Option<LogLine>> {
        if self.ahead.is_some() {
            return Ok(self.ahead.take());
        }
        let Some(broken) = self.advance()? else {
            return Ok(None);
        };
        let id = self.seen - 1;
        // 没写时间的行跟着最近一个写了的。 / Lines without a time follow the last one that has it.
        if let Some((timestamp, level, ..)) = parse(&String::from_utf8_lossy(&self.stamped)) {
            self.last = (timestamp, level);
        }
        let (timestamp_ms, level) = self.last;
        if let Some(message) = broken {
            return Ok(Some(LogLine {
                id,
                timestamp_ms,
                level: "WARN",
                target: "bamboo-log".to_owned(),
                message,
            }));
        }
        let line = String::from_utf8_lossy(&self.line);
        let (target, message) =
            parse(&line).map_or(("", &*line), |(.., target, message)| (target, message));
        Ok(Some(LogLine {
            id,
            timestamp_ms,
            level,
            target: target.to_owned(),
            message: message.to_owned(),
        }))
    }

    /// 走到下一个要的行，放在 `line` 里。跳过的行不拆开看，几千万行也快。返回的文字是说这份
    /// 文件后面读不出来了；`None` 是都读完了。
    ///
    /// Move to the next wanted line, left in `line`. Skipped lines are not taken apart, which
    /// keeps tens of millions of them quick. A returned text says that the rest of a file cannot
    /// be read; `None` is the end of the day.
    fn advance(&mut self) -> io::Result<Option<Option<String>>> {
        loop {
            let Some((file, input)) = &mut self.open else {
                let Some(file) = self.files.next() else {
                    return Ok(None);
                };
                match regular(&self.dir, &file.name) {
                    Ok(opened) => {
                        let raw = BufReader::with_capacity(64 * 1024, opened);
                        let input: Box<dyn BufRead + Send> = if file.name.ends_with(".gz") {
                            Box::new(BufReader::with_capacity(64 * 1024, GzDecoder::new(raw)))
                        } else {
                            Box::new(raw)
                        };
                        self.open = Some((file, input));
                    }
                    // 列出来之后正好被归档掉了。 / Archived since it was listed.
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
                continue;
            };
            match read_line(input, &mut self.line) {
                Ok(true) => {}
                Ok(false) => {
                    self.open = None;
                    continue;
                }
                // 压缩到一半被杀掉的那种：读得出来的照样给，说清后面没了。
                // An archive cut short by a kill: what is readable counts, and a line says so.
                Err(error) => {
                    let note = format!("the rest of {} cannot be read: {error}", file.name);
                    self.open = None;
                    self.seen += 1;
                    if self.query.is_empty() {
                        return Ok(Some(Some(note)));
                    }
                    continue;
                }
            }
            self.seen += 1;
            if self.line.get(4) == Some(&b'-') && self.line[0].is_ascii_digit() {
                self.stamped.clear();
                let head = self.line.len().min(HEAD);
                self.stamped.extend_from_slice(&self.line[..head]);
            }
            if self.query.is_empty() || self.matches() {
                return Ok(Some(None));
            }
        }
    }

    fn matches(&mut self) -> bool {
        self.lower.clear();
        self.lower.extend_from_slice(&self.line);
        self.lower.make_ascii_lowercase();
        String::from_utf8_lossy(&self.lower).contains(&self.query)
    }
}

/// 读一行放进 `line`，不带换行，太长的扔掉后面的。读完了返回假。
/// Read one line without its break into `line`, dropping what is too long. False at the end.
fn read_line(input: &mut dyn BufRead, line: &mut Vec<u8>) -> io::Result<bool> {
    line.clear();
    let mut any = false;
    loop {
        let chunk = match input.fill_buf() {
            Ok(chunk) => chunk,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if chunk.is_empty() {
            break;
        }
        any = true;
        let end = chunk.iter().position(|&byte| byte == b'\n');
        let part = &chunk[..end.unwrap_or(chunk.len())];
        line.extend_from_slice(&part[..part.len().min(MAX_LINE - line.len())]);
        let used = end.map_or(chunk.len(), |end| end + 1);
        input.consume(used);
        if end.is_some() {
            break;
        }
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Ok(any)
}

/// `2026-12-23 21:40:05.123  INFO mc_bamboo_server::server: 消息`
fn parse(line: &str) -> Option<(i64, &'static str, &str, &str)> {
    const STAMP: usize = "2026-12-23 21:40:05.123".len();
    let (stamp, rest) = line.split_at_checked(STAMP)?;
    if stamp.as_bytes()[4] != b'-' || stamp.as_bytes()[10] != b' ' {
        return None;
    }
    let time = NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d %H:%M:%S%.3f").ok()?;
    let (level, rest) = rest.trim_start().split_once(' ')?;
    let level = ["ERROR", "WARN", "INFO", "DEBUG", "TRACE"]
        .into_iter()
        .find(|&known| known == level)?;
    let (target, message) = rest
        .split_once(": ")
        .filter(|(target, _)| !target.contains(' '))
        .unwrap_or(("", rest));
    Some((local(time)?, level, target, message))
}

#[cfg(test)]
mod tests;
