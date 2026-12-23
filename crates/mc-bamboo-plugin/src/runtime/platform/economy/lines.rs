//! 账本文件的每一行，和把整个文件读成账目。
//!
//! 第一行是 `bamboo-ledger-v2 名字 精度`。接着是余额快照：每个账户一行，每个还记得的请求号一行，
//! 最后一行总数；新开的账本只有总数那一行。再往后一笔一行，带连续的序号。每行末尾是它的校验和。
//! 快照先整个落了盘，文件才改成正式的名字，所以快照不完整一定是坏了。
//!
//! 攒着写的几笔算一批，一批落了盘才写下一批，批里头一行带时间。所以断电只会弄坏最后一批：
//! 坏的那行没有换行，或者有没写进去、读出来全是零的一段，后面也不会再有新的一批。这种把尾巴
//! 截掉；别的坏法一律拒绝，说出第几行，文件不动。
//!
//! The lines of a ledger file, and reading a whole file into accounts.
//!
//! The first line is `bamboo-ledger-v2 name decimals`. A snapshot follows: a line per account, one
//! per remembered reference, and one with the totals, which is all a new ledger has. Then comes a
//! line per payment with consecutive numbers. Every line ends with its own checksum. The file gets
//! its real name only once the snapshot is on disk, so an incomplete snapshot is always damage.
//!
//! Payments written together form a batch, the next batch is written once the last one is on disk,
//! and the first line of each carries the time. A power cut therefore only damages the last batch:
//! the broken line has no line break or contains unwritten zeroes, and no batch follows. Such a tail
//! is cut off. Any other damage is refused with its line number and the file is left alone.
use super::books::{Books, Entry, Id, Payment, Seen, writer_name};
use crate::abi::AccountInfo;
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Write};

/// 多久记一次时间。 / Spacing of remembered times.
const HOUR: i64 = 3600;

pub(super) fn header(name: &str, decimals: u8, version: u8) -> String {
    format!("bamboo-ledger-v{version} {name} {decimals}\n")
}

/// 请求号的新旧：从哪个序号起是什么时间。 / Age of references: the time from a sequence number on.
#[derive(Default)]
pub(super) struct History {
    /// 每段之内的都不晚于开头一小时。 / Nothing within a span is over an hour later than its start.
    times: Vec<(u64, i64)>,
    /// 还记得的最早一笔。 / The earliest payment still remembered.
    pub(super) first: u64,
    /// 最近一笔。 / The latest payment.
    pub(super) latest: u64,
}

impl History {
    pub(super) fn new() -> Self {
        Self {
            first: 1,
            ..Default::default()
        }
    }

    pub(super) fn note(&mut self, seq: u64, at: i64) {
        if self
            .times
            .last()
            .is_none_or(|last| at >= last.1.saturating_add(HOUR))
        {
            self.times.push((seq, at));
        }
    }

    /// 最近 `recent` 笔里、`since` 以后的才留，返回该留的第一笔。
    /// Keep what is both among the latest `recent` payments and not older than `since`; returns the
    /// first one to keep.
    pub(super) fn keep_from(&self, recent: u64, since: i64) -> u64 {
        let next = self.latest + 1;
        self.times
            .iter()
            .find(|time| time.1.saturating_add(HOUR) >= since)
            .map_or(next, |time| time.0)
            .max(next.saturating_sub(recent))
            .max(self.first)
    }

    /// 这之前的都忘掉。 / Forget everything before this one.
    pub(super) fn forget(&mut self, from: u64) {
        self.first = from;
        let old = self.times.partition_point(|time| time.0 <= from);
        self.times.drain(..old.saturating_sub(1));
        if from > self.latest {
            self.times.clear();
        }
    }
}

/// v1 的一行也是这个样子，只有后四项。 / A v1 line looks the same with only the last four fields.
#[derive(Serialize, Deserialize)]
struct EntryLine<'a> {
    #[serde(default)]
    seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by: Option<&'a str>,
    reference: u64,
    debit: Option<Id>,
    credit: Option<Id>,
    amount: i64,
}

#[derive(Serialize, Deserialize)]
struct AccountLine {
    account: Id,
    balance: i64,
    revision: u64,
}

#[derive(Serialize, Deserialize)]
struct SeenLine<'a> {
    seen: u64,
    seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by: Option<&'a str>,
    same: u64,
}

#[derive(Serialize, Deserialize)]
struct TotalLine {
    snapshot: u64,
    supply: i64,
    accounts: u64,
    seen: u64,
}

/// 断电留下的样子：没写到换行，或者有没写进去的零。零盖住了换行、把下一批的开头也连进来的不算，
/// 能有下一批，说明前面那行落过盘。
///
/// What a power cut leaves: no line break, or zeroes never written. Not when the zeroes hide a line
/// break and the line runs on into the next batch, for a next batch means this one was on disk.
fn cut_short(text: &[u8], whole: bool, version: u8) -> bool {
    // v1 每行自成一批；v2 的批以时间开头，自己是开头的话，时间不会比这更靠后。
    // Every v1 line is a batch; a v2 batch starts with the time, never further in than this.
    const OWN: usize = b"{\"seq\":18446744073709551615".len();
    let (start, own) = match version {
        1 => (&b"{\"reference\":"[..], 0),
        _ => (&b",\"at\":"[..], OWN),
    };
    let next_batch = text
        .windows(start.len())
        .skip(own + 1)
        .any(|part| part == start);
    (!whole || text.contains(&0)) && !next_batch
}

enum Line<'a> {
    Entry(EntryLine<'a>),
    Account(AccountLine),
    Seen(SeenLine<'a>),
    Total(TotalLine),
}

/// `,"crc":"01234567"}` 的长度。 / Length of `,"crc":"01234567"}`.
const SUFFIX: usize = 18;

fn put(out: &mut Vec<u8>, line: &impl Serialize) {
    let start = out.len();
    serde_json::to_writer(&mut *out, line).expect("writing to memory");
    let crc = crc32fast::hash(&out[start..]);
    out.pop();
    writeln!(out, ",\"crc\":\"{crc:08x}\"}}").expect("writing to memory");
}

fn parse(text: &[u8]) -> Result<Line<'_>, String> {
    let split = text
        .len()
        .checked_sub(SUFFIX)
        .ok_or("the line is too short")?;
    let (body, suffix) = text.split_at(split);
    let crc = suffix
        .strip_prefix(b",\"crc\":\"")
        .and_then(|rest| rest.strip_suffix(b"\"}"))
        .and_then(|crc| std::str::from_utf8(crc).ok())
        .and_then(|crc| u32::from_str_radix(crc, 16).ok())
        .ok_or("the line has no checksum")?;
    let mut hash = crc32fast::Hasher::new();
    hash.update(body);
    hash.update(b"}");
    if hash.finalize() != crc {
        return Err("the checksum does not match".into());
    }
    fn read<'a, T: Deserialize<'a>>(text: &'a [u8]) -> Result<T, String> {
        serde_json::from_slice(text).map_err(|e| e.to_string())
    }
    if body.starts_with(b"{\"seq\"") {
        read(text).map(Line::Entry)
    } else if body.starts_with(b"{\"account\"") {
        read(text).map(Line::Account)
    } else if body.starts_with(b"{\"seen\"") {
        read(text).map(Line::Seen)
    } else if body.starts_with(b"{\"snapshot\"") {
        read(text).map(Line::Total)
    } else {
        Err("the line is of no known kind".into())
    }
}

/// 一批写成几行，头一行带时间。 / Lines of one batch, the first carrying the time.
pub(super) fn batch(entries: &[Entry], writers: &[String], at: i64) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = Some(at);
    for entry in entries {
        let by = writer_name(writers, entry.writer);
        let Payment {
            reference,
            debit,
            credit,
            amount,
        } = entry.payment;
        put(
            &mut out,
            &EntryLine {
                seq: entry.seq,
                at: at.take(),
                by: (!by.is_empty()).then_some(by),
                reference,
                debit,
                credit,
                amount,
            },
        );
    }
    out
}

/// 写一份全新的文件：标题、余额快照、还记得的请求号、总数。
/// Write a whole new file: header, balances, remembered references and totals.
pub(super) fn snapshot(
    out: &mut impl Write,
    header: &str,
    books: &Books,
    history: &History,
) -> io::Result<()> {
    out.write_all(header.as_bytes())?;
    let mut line = Vec::new();
    let mut write = |fill: &dyn Fn(&mut Vec<u8>)| {
        line.clear();
        fill(&mut line);
        out.write_all(&line)
    };
    for (&account, info) in &books.accounts {
        write(&|line| {
            put(
                line,
                &AccountLine {
                    account,
                    balance: info.balance,
                    revision: info.revision,
                },
            );
        })?;
    }
    let mut seen: Vec<_> = books.seen.iter().map(|(&key, &seen)| (seen, key)).collect();
    seen.sort_unstable_by_key(|(seen, _)| seen.seq);
    let mut times = history.times.iter().copied().peekable();
    for (Seen { seq, fingerprint }, (writer, reference)) in &seen {
        let mut at = None;
        while let Some(time) = times.next_if(|time| time.0 <= *seq) {
            at = Some(time.1);
        }
        let by = writer_name(&books.writers, *writer);
        write(&|line| {
            put(
                line,
                &SeenLine {
                    seen: *reference,
                    seq: *seq,
                    at,
                    by: (!by.is_empty()).then_some(by),
                    same: *fingerprint,
                },
            );
        })?;
    }
    write(&|line| {
        put(
            line,
            &TotalLine {
                snapshot: books.seq,
                supply: books.supply,
                accounts: books.accounts.len() as u64,
                seen: seen.len() as u64,
            },
        );
    })
}

/// 从文件读出来的账目。 / Accounts read from a file.
pub(super) struct Loaded {
    pub(super) books: Books,
    pub(super) history: History,
    pub(super) version: u8,
    /// 到这里为止是好的。 / Everything up to here is good.
    pub(super) end: u64,
    /// 断电时没写完的尾巴从第几行开始。 / Line where a tail left by a power cut begins.
    pub(super) torn: Option<u64>,
    /// 最后一行是完整的，只差换行。 / The last line is whole and only lacks its line break.
    pub(super) unended: bool,
}

pub(super) enum Trouble {
    Io(io::Error),
    /// 第几行、哪里不对。 / Which line and what is wrong with it.
    Damaged(u64, String),
    /// 名字、精度不对，或者是更新的服务端写的。 / Wrong name or decimals, or written by a newer server.
    Foreign(String),
}
impl From<io::Error> for Trouble {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// `writers` 是内存里已有的插件编号，读出来的编号和它一致。
/// `writers` are the plugin numbers already used in memory; the result agrees with them.
pub(super) fn load(
    mut from: impl BufRead,
    name: &str,
    decimals: u8,
    writers: Vec<String>,
    now: i64,
) -> Result<Loaded, Trouble> {
    let mut line = Vec::new();
    from.read_until(b'\n', &mut line)?;
    let version = [1, 2]
        .into_iter()
        .find(|&version| line == header(name, decimals, version).as_bytes())
        .ok_or_else(|| {
            Trouble::Foreign(format!(
                "the first line is {:?}, expected {:?}",
                String::from_utf8_lossy(&line[..line.len().min(200)]).trim_end(),
                header(name, decimals, 2).trim_end(),
            ))
        })?;
    let mut loaded = Loaded {
        books: Books::with_writers(writers),
        history: History::new(),
        version,
        end: line.len() as u64,
        torn: None,
        unended: false,
    };
    let mut number = 1;
    // 还在快照里的话，是最近一个请求号的序号。 / Inside the snapshot: the last reference's number.
    let mut snapshot = (version == 2).then_some(0);
    loop {
        line.clear();
        if from.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        number += 1;
        let (text, whole) = match line.strip_suffix(b"\n") {
            Some(text) => (text, true),
            None => (&line[..], false),
        };
        let parsed = if version == 1 {
            serde_json::from_slice(text)
                .map(Line::Entry)
                .map_err(|e| e.to_string())
        } else {
            parse(text)
        };
        if let Some(torn) = loaded.torn {
            // v1 一笔一落盘，每行都算新的一批。 / v1 synced every line, so each is a batch.
            if matches!(&parsed, Ok(Line::Entry(entry)) if version == 1 || entry.at.is_some()) {
                return Err(Trouble::Damaged(
                    torn,
                    format!("the line is broken although line {number} was written later"),
                ));
            }
            continue;
        }
        let parsed = match parsed {
            Ok(parsed) => parsed,
            Err(_) if snapshot.is_none() && cut_short(text, whole, version) => {
                loaded.torn = Some(number);
                continue;
            }
            Err(why) => return Err(Trouble::Damaged(number, why)),
        };
        loaded
            .take(parsed, &mut snapshot, now)
            .map_err(|why| Trouble::Damaged(number, why))?;
        loaded.end += line.len() as u64;
        loaded.unended = !whole;
    }
    if snapshot.is_some() {
        return Err(Trouble::Damaged(number, "the snapshot has no end".into()));
    }
    loaded.history.latest = loaded.books.seq;
    Ok(loaded)
}

impl Loaded {
    fn take(&mut self, line: Line<'_>, snapshot: &mut Option<u64>, now: i64) -> Result<(), String> {
        let books = &mut self.books;
        match (line, *snapshot) {
            (Line::Entry(entry), None) => {
                let next = books.seq + 1;
                if self.version == 1 {
                    self.history.note(next, now);
                } else if entry.seq != next {
                    return Err(format!(
                        "this is payment {}, but payment {next} should be here",
                        entry.seq
                    ));
                }
                if let Some(at) = entry.at {
                    self.history.note(next, at);
                }
                let writer = books.writer(entry.by.unwrap_or_default());
                let payment = Payment {
                    reference: entry.reference,
                    debit: entry.debit,
                    credit: entry.credit,
                    amount: entry.amount,
                };
                if books.seen.contains_key(&(writer, entry.reference)) {
                    return Err(format!("reference {} was used before", entry.reference));
                }
                match books.post(writer, payment) {
                    Ok(_) => Ok(()),
                    Err(_) => Err("the balances before this payment do not allow it".to_owned()),
                }
            }
            (Line::Entry(_), Some(_)) => Err("a payment inside the snapshot".into()),
            (_, None) => Err("a snapshot line after the snapshot".into()),
            (Line::Account(line), Some(_)) => {
                let info = AccountInfo {
                    balance: line.balance,
                    revision: line.revision,
                };
                books.supply = books
                    .supply
                    .checked_add(line.balance)
                    .filter(|_| line.balance >= 0 && line.account != (0, 0))
                    .ok_or("the balance is not possible")?;
                match books.accounts.insert(line.account, info) {
                    None => Ok(()),
                    Some(_) => Err("the account is listed twice".into()),
                }
            }
            (Line::Seen(line), Some(last)) => {
                if line.seq <= last {
                    return Err("the references are not in order".into());
                }
                if last == 0 {
                    self.history.first = line.seq;
                }
                *snapshot = Some(line.seq);
                if let Some(at) = line.at {
                    self.history.note(line.seq, at);
                }
                let writer = books.writer(line.by.unwrap_or_default());
                let seen = Seen {
                    seq: line.seq,
                    fingerprint: line.same,
                };
                match books.seen.insert((writer, line.seen), seen) {
                    None => Ok(()),
                    Some(_) => Err("the reference is listed twice".into()),
                }
            }
            (Line::Total(total), Some(last)) => {
                *snapshot = None;
                books.seq = total.snapshot;
                if last == 0 {
                    self.history.first = total.snapshot + 1;
                }
                if total.supply != books.supply
                    || total.accounts != books.accounts.len() as u64
                    || total.seen != books.seen.len() as u64
                    || last > total.snapshot
                {
                    return Err(format!(
                        "the snapshot adds up to {} in {} accounts, but should be {} in {}",
                        books.supply,
                        books.accounts.len(),
                        total.supply,
                        total.accounts
                    ));
                }
                Ok(())
            }
        }
    }
}
