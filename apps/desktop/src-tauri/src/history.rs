//! 性能的历史：开着服时每秒一份采样，攒成 24 小时里每 10 秒一格、7 天里每分钟一格，存在服务器
//! 目录的 `bamboo-history.bin` 里，重启后接着画。没开着页面也记；没开服的时段没有格子。
//!
//! 文件大小固定（约 0.6 MB），是首尾相接的两圈格子。位置由时刻算出来，每格 32 字节，自己带着
//! 时刻和校验，所以旧的、没写过的、断电写坏的都认得出来，不用另外维护哪里是开头。一格攒满才
//! 写一次，查询时现读，平时不占内存；只有最近 10 分钟的每秒数据留在内存里。
//!
//! Performance over time: while the server runs, one sample a second is gathered into ten-second
//! slots for a day and one-minute slots for a week. They live in `bamboo-history.bin` in the
//! server directory and carry on after a restart. It records with no page open; time without a
//! running server has no slots.
//!
//! The file has a fixed size, about 0.6 MB: two rings of slots. A slot's place follows from its
//! time, and its 32 bytes include that time and a checksum, so stale, unwritten and torn slots
//! show themselves and nothing has to track where a ring begins. A slot is written once, when
//! full, and read when asked for; only the seconds of the last ten minutes stay in memory.

use std::{
    collections::VecDeque,
    fs::{File, OpenOptions},
    io::{self, Read as _, Seek as _, SeekFrom, Write as _},
    ops::Range,
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

use serde::Serialize;

use crate::api::performance::HistoryRange;

const FILE: &str = "bamboo-history.bin";
/// 一次最多给这么多格，屏幕再宽也用不了更多。 / More cells than any screen can show.
const MAX_POINTS: usize = 2_000;
/// 每秒的数据留最近 10 分钟。 / Seconds are kept for ten minutes.
const SECONDS: usize = 600;

/// 一秒、或者一格里的数，没有的是 NaN。 / The numbers of a second or a slot, NaN where missing.
type Row = [f32; COLUMNS];
const COLUMNS: usize = 11;
const EMPTY: Row = [f32::NAN; COLUMNS];
const MIB: f64 = 1_048_576.0;

/// 一秒的采样。 / One second.
#[derive(Debug, Clone, Copy, Default)]
pub struct Second {
    pub tps: Option<f64>,
    pub mspt: Option<f64>,
    pub mspt_peak: Option<f64>,
    pub island_peak: Option<f32>,
    pub players: usize,
    pub islands: Option<usize>,
    pub cpu: f32,
    pub system_cpu: f32,
    pub memory: u64,
    pub system_memory: u64,
}

impl Second {
    fn row(&self) -> Row {
        let some = |value: Option<f64>| value.map_or(f32::NAN, |value| value as f32);
        [
            some(self.tps),
            some(self.tps),
            some(self.mspt),
            some(self.mspt_peak),
            self.island_peak.unwrap_or(f32::NAN),
            self.players as f32,
            some(self.islands.map(|islands| islands as f64)),
            self.cpu,
            self.system_cpu,
            (self.memory as f64 / MIB) as f32,
            (self.system_memory as f64 / MIB) as f32,
        ]
    }
}

#[derive(Clone, Copy)]
enum Merge {
    Mean,
    Least,
    Most,
}
use Merge::{Least, Mean, Most};

/// 一格里的各秒怎么并成一个数，顺序和 [`Second::row`] 一样。
/// How the seconds of a slot become one number, in the order of [`Second::row`].
const OF_SECONDS: [Merge; COLUMNS] = [
    Mean, Least, Mean, Most, Most, Most, Most, Mean, Mean, Most, Most,
];
/// 几格（10 分钟的图里是几秒）并成图上的一点：平均的两列照旧，其余取最值，尖峰才不会被抹平。
/// How slots, or seconds in the ten-minute chart, become one point: the two means stay means, the
/// rest keep their extreme so that peaks are not smoothed away.
const OF_SLOTS: [Merge; COLUMNS] = [
    Mean, Least, Mean, Most, Most, Most, Most, Most, Most, Most, Most,
];

/// 正在合并的一格。 / A cell being merged.
#[derive(Clone, Copy)]
struct Cell {
    values: [f64; COLUMNS],
    counts: [u32; COLUMNS],
}

impl Cell {
    const NEW: Self = Self {
        values: [0.0; COLUMNS],
        counts: [0; COLUMNS],
    };

    /// 接着写一格写过的，它大约是这么多秒并成的。平均数按秒数算，最值原样留着。
    /// Carry on with a slot written before, made of about this many seconds: means weigh that
    /// much, extremes stay as they are.
    fn resumed(row: &Row, seconds: u32) -> Self {
        let mut cell = Self::NEW;
        for (column, (&value, rule)) in row.iter().zip(&OF_SECONDS).enumerate() {
            if value.is_nan() {
                continue;
            }
            cell.counts[column] = seconds;
            cell.values[column] = match rule {
                Mean => f64::from(value) * f64::from(seconds),
                Least | Most => f64::from(value),
            };
        }
        cell
    }

    fn add(&mut self, row: &Row, rules: &[Merge; COLUMNS]) {
        for (column, (&value, rule)) in row.iter().zip(rules).enumerate() {
            if value.is_nan() {
                continue;
            }
            let value = f64::from(value);
            let so_far = &mut self.values[column];
            *so_far = match rule {
                Mean => *so_far + value,
                _ if self.counts[column] == 0 => value,
                Least => so_far.min(value),
                Most => so_far.max(value),
            };
            self.counts[column] += 1;
        }
    }

    fn row(&self, rules: &[Merge; COLUMNS]) -> Row {
        std::array::from_fn(|column| match (self.counts[column], rules[column]) {
            (0, _) => f32::NAN,
            (count, Mean) => (self.values[column] / f64::from(count)) as f32,
            _ => self.values[column] as f32,
        })
    }

    fn is_empty(&self) -> bool {
        self.counts.iter().all(|&count| count == 0)
    }
}

/// 文件里的一圈。 / One ring of the file.
struct Ring {
    /// 一格几秒。 / Seconds per slot.
    step: u32,
    slots: u32,
    start: u64,
}

const HEADER: usize = 64;
const SLOT: usize = 32;
const TENS: Ring = Ring {
    step: 10,
    slots: 24 * 360,
    start: HEADER as u64,
};
const MINUTES: Ring = Ring {
    step: 60,
    slots: 7 * 1_440,
    start: TENS.start + TENS.slots as u64 * SLOT as u64,
};
const RINGS: [Ring; 2] = [TENS, MINUTES];
const FILE_SIZE: u64 = MINUTES.start + MINUTES.slots as u64 * SLOT as u64;

/// 认文件用；格子的排法变了就换一个数，旧文件重新开始。
/// Identifies the file; a new layout gets another number and starts over.
fn header() -> [u8; HEADER] {
    let mut header = [0; HEADER];
    header[..16].copy_from_slice(b"bamboo history 1");
    header
}

/// 图上要的一段，各列一样长；没开服、没采到的是空的。和界面的 `History` 一一对应。小数用 f64：
/// 回答要先变成 `serde_json::Value`，f32 的 20.02 到了页面上会是 20.020000457763672。
///
/// A stretch of history with columns of one length, empty where nothing ran. Matches `History` in
/// the UI. Decimals are f64 because answers go through `serde_json::Value`, where the f32 20.02
/// turns into 20.020000457763672.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    from_ms: u64,
    step_ms: u64,
    tps: Vec<Option<f64>>,
    tps_min: Vec<Option<f64>>,
    mspt: Vec<Option<f64>>,
    mspt_peak: Vec<Option<f64>>,
    island_peak: Vec<Option<f64>>,
    players: Vec<Option<u32>>,
    islands: Vec<Option<u32>>,
    cpu: Vec<Option<f64>>,
    system_cpu: Vec<Option<f64>>,
    memory: Vec<Option<u64>>,
    system_memory: Vec<Option<u64>>,
}

impl History {
    fn push(&mut self, row: &Row) {
        let round = |value: f32, places: f64| {
            (!value.is_nan()).then(|| (f64::from(value) * places).round() / places)
        };
        let whole = |value: f32| (!value.is_nan()).then(|| value.round() as u32);
        let bytes = |value: f32| (!value.is_nan()).then(|| (f64::from(value) * MIB).round() as u64);
        self.tps.push(round(row[0], 100.0));
        self.tps_min.push(round(row[1], 100.0));
        self.mspt.push(round(row[2], 100.0));
        self.mspt_peak.push(round(row[3], 100.0));
        self.island_peak.push(round(row[4], 100.0));
        self.players.push(whole(row[5]));
        self.islands.push(whole(row[6]));
        self.cpu.push(round(row[7], 10.0));
        self.system_cpu.push(round(row[8], 10.0));
        self.memory.push(bytes(row[9]));
        self.system_memory.push(bytes(row[10]));
    }
}

/// 采样线程写，请求读。 / Written by the sampling thread, read by requests.
#[derive(Default)]
pub struct Recorder(Mutex<Book>);

#[derive(Default)]
struct Book {
    /// 打不开时没有，只剩最近 10 分钟。 / None if it cannot be opened: only ten minutes then.
    file: Option<File>,
    failing: bool,
    seconds: VecDeque<(u32, Row)>,
    /// 两圈里各自还没攒满的一格。 / The slot being filled in each ring.
    open: [Option<(u32, Cell)>; RINGS.len()],
}

impl Recorder {
    /// 历史存在这个服务器目录里。 / Keep the history in this server directory.
    pub fn keep_in(&self, directory: &Path) {
        match open(&directory.join(FILE)) {
            Ok(file) => self.lock().file = Some(file),
            Err(error) => {
                tracing::warn!(%error, "cannot open {FILE}; the charts will only cover the last ten minutes");
            }
        }
    }

    /// 开着服的一秒。 / One second of a running server.
    pub fn push(&self, at_ms: u64, second: &Second) {
        let mut book = self.lock();
        let (at, row) = ((at_ms / 1_000) as u32, second.row());
        if book.seconds.len() == SECONDS {
            book.seconds.pop_front();
        }
        book.seconds.push_back((at, row));
        for (index, ring) in RINGS.iter().enumerate() {
            let key = at / ring.step;
            if book.open[index].is_none_or(|(open, _)| open != key) {
                book.close(index);
                // 停下马上又开、钟往回调了一点：这一格写过了，接着攒，之前的尖峰才还在。
                // Started again within the slot, or the clock was set back a little: go on with
                // what is written, or the peak before the restart would be lost.
                let before = book.slots(index, key..key + 1).pop();
                let cell = before.map_or(Cell::NEW, |(_, row)| {
                    Cell::resumed(&row, (at % ring.step).max(1))
                });
                book.open[index] = Some((key, cell));
            }
            if let Some((_, cell)) = &mut book.open[index] {
                cell.add(&row, &OF_SECONDS);
            }
        }
    }

    /// 服务器没开着：攒到一半的先写下来。 / No server is running: write what has gathered.
    pub fn rest(&self) {
        let mut book = self.lock();
        for index in 0..RINGS.len() {
            book.close(index);
        }
    }

    /// 到 `now_ms` 为止的一段，最多 `points` 格。 / The stretch up to now in at most that many cells.
    pub fn read(&self, range: HistoryRange, points: usize, now_ms: u64) -> History {
        let (span, base, ring) = match range {
            HistoryRange::TenMinutes => (600, 1, 0),
            HistoryRange::Hour => (3_600, 10, 0),
            HistoryRange::Day => (86_400, 10, 0),
            HistoryRange::Week => (604_800, 60, 1),
        };
        let points = points.clamp(1, MAX_POINTS) as u32;
        let step = u32::div_ceil(span, points).div_ceil(base) * base;
        let count = span.div_ceil(step);
        // 格子的边界不跟着现在走，每次刷新才不会抖。
        // Cells keep fixed edges, or the chart would shimmer with every refresh.
        let end = (now_ms / 1_000) as u32 / step + 1;
        // 没对过时的机器上现在可能是 1970 年。 / A machine with its clock unset may be in 1970.
        let first = end.saturating_sub(count);
        let mut cells = vec![Cell::NEW; count as usize];
        let mut book = self.lock();
        if range == HistoryRange::TenMinutes {
            for (at, row) in &book.seconds {
                let index = (at / step).checked_sub(first);
                if let Some(cell) = index.and_then(|index| cells.get_mut(index as usize)) {
                    cell.add(row, &OF_SLOTS);
                }
            }
        }
        // 刚重启时每秒的还没有，用 10 秒的顶上。
        // Right after a restart there are no seconds yet; the ten-second slots stand in.
        let mut coarse = vec![Cell::NEW; count as usize];
        let width = RINGS[ring].step;
        for (key, row) in book.slots(ring, first * step / width..(end * step).div_ceil(width)) {
            let from = (key * width / step).max(first);
            for cell in from..(key * width + width).div_ceil(step).min(end) {
                coarse[(cell - first) as usize].add(&row, &OF_SLOTS);
            }
        }
        let mut history = History {
            from_ms: u64::from(first * step) * 1_000,
            step_ms: u64::from(step) * 1_000,
            ..History::default()
        };
        for (cell, coarse) in cells.iter().zip(&coarse) {
            let best = if cell.is_empty() { coarse } else { cell };
            history.push(&best.row(&OF_SLOTS));
        }
        history
    }

    fn lock(&self) -> MutexGuard<'_, Book> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Book {
    fn close(&mut self, index: usize) {
        let Some((key, cell)) = self.open[index].take() else {
            return;
        };
        let Some(file) = &mut self.file else {
            return;
        };
        let ring = &RINGS[index];
        let slot = encode(key, &cell.row(&OF_SECONDS));
        let at = ring.start + u64::from(key % ring.slots) * SLOT as u64;
        let written = file
            .seek(SeekFrom::Start(at))
            .and_then(|_| file.write_all(&slot));
        // 磁盘满着时每 10 秒都会失败，只说一次。 / A full disk fails every ten seconds; say so once.
        if let Err(error) = &written
            && !self.failing
        {
            tracing::warn!(%error, "cannot write {FILE}");
        }
        self.failing = written.is_err();
    }

    /// 一圈里 `keys` 这些格，连同还没写的那一格。 / These slots of a ring, the open one included.
    fn slots(&mut self, index: usize, keys: Range<u32>) -> Vec<(u32, Row)> {
        let ring = &RINGS[index];
        let mut slots = Vec::new();
        if let Some(file) = &mut self.file {
            let mut from = keys.end.saturating_sub(ring.slots).max(keys.start);
            while from < keys.end {
                let place = from % ring.slots;
                let count = (ring.slots - place).min(keys.end - from);
                let mut bytes = vec![0; count as usize * SLOT];
                let read = file
                    .seek(SeekFrom::Start(ring.start + u64::from(place) * SLOT as u64))
                    .and_then(|_| file.read_exact(&mut bytes));
                if let Err(error) = read {
                    tracing::debug!(%error, "cannot read {FILE}");
                    break;
                }
                let decoded = bytes.as_chunks().0.iter().filter_map(decode);
                slots.extend(decoded.filter(|(key, _)| keys.contains(key)));
                from += count;
            }
        }
        if let Some((key, cell)) = &self.open[index]
            && keys.contains(key)
        {
            slots.retain(|(written, _)| written != key);
            slots.push((*key, cell.row(&OF_SECONDS)));
        }
        slots
    }
}

fn open(path: &Path) -> io::Result<File> {
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    let mut found = [0; HEADER];
    let ours = file.read_exact(&mut found).is_ok() && found == header();
    if !ours {
        file.set_len(0)?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&header())?;
    }
    // 一次占好大小，没写过的地方读出来是零，不算数。
    // Give it its full size at once; what was never written reads as zeroes, which do not count.
    file.set_len(FILE_SIZE)?;
    Ok(file)
}

fn encode(key: u32, row: &Row) -> [u8; SLOT] {
    let mut slot = [0; SLOT];
    slot[..4].copy_from_slice(&key.to_le_bytes());
    for (place, value) in slot[4..].as_chunks_mut().0.iter_mut().zip(row) {
        *place = pack(*value).to_le_bytes();
    }
    let check = checksum(&slot[..SLOT - 4]).to_le_bytes();
    slot[SLOT - 4..].copy_from_slice(&check);
    slot
}

fn decode(slot: &[u8; SLOT]) -> Option<(u32, Row)> {
    let (body, check) = slot.split_at(SLOT - 4);
    if checksum(body).to_le_bytes() != check {
        return None;
    }
    let mut row = EMPTY;
    for (value, packed) in row.iter_mut().zip(body[4..].as_chunks().0) {
        *value = unpack(u16::from_le_bytes(*packed));
    }
    Some((u32::from_le_bytes(body[..4].try_into().ok()?), row))
}

/// FNV-1a，认得出写了一半的格子就够了。 / FNV-1a, enough to tell a torn slot.
fn checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193)
    })
}

const MISSING: u16 = u16::MAX;
/// 小数的精细程度：最小一档 1/256。 / The finest step is 1/256.
const FINE: f32 = 256.0;
/// 记得下的最大的数，用得到的都远没有这么大。 / The largest number, far beyond anything recorded.
const LARGEST: f32 = 1e10;

/// 不带符号的小浮点数：5 位指数、11 位尾数，误差不到 0.03%。
/// An unsigned little float with 5 bits of exponent and 11 of mantissa, within 0.03%.
fn pack(value: f32) -> u16 {
    if value.is_nan() {
        return MISSING;
    }
    let steps = (value.clamp(0.0, LARGEST) * FINE).round() as u64;
    let shift = (64 - steps.leading_zeros()).saturating_sub(12);
    if shift == 0 {
        return steps as u16;
    }
    // 四舍五入可能进到下一档。 / Rounding may carry into the next exponent.
    let rounded = (steps + (1 << (shift - 1))) >> shift;
    ((u64::from(shift) << 11) + rounded) as u16
}

fn unpack(packed: u16) -> f32 {
    if packed == MISSING {
        return f32::NAN;
    }
    let (exponent, mantissa) = (packed >> 11, u64::from(packed & 0x7ff));
    let steps = match exponent {
        0 | 1 => u64::from(packed),
        _ => (mantissa + 0x800) << (exponent - 1),
    };
    steps as f32 / FINE
}

#[cfg(test)]
#[path = "history/tests.rs"]
mod tests;
