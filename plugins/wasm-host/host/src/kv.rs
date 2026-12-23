//! 组件自己的数据：一张键值表，所有实例共用。要留住的存进世界目录，由一条后台线程合并着写，
//! 任何回调都不等磁盘。
//!
//! A component's own data: one key-value table shared by its instances. What is to be kept goes to
//! the world directory from a background thread that merges writes; no callback waits for the disk.
use crate::limits;
use mc_bamboo_plugin_abi::Status;
use parking_lot::{Condvar, Mutex};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    ops::Bound,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Answer<T> = Result<T, i32>;

struct Value {
    data: Box<[u8]>,
    keep: bool,
}

#[derive(Default)]
struct Table {
    values: BTreeMap<Box<str>, Value>,
    /// 键和值一共多少字节，每项另算 [`ENTRY`]。 / Bytes of keys and values, plus [`ENTRY`] each.
    bytes: usize,
    /// 要留住的内容改过几次。 / How often kept content changed.
    version: u64,
    /// 存到第几次了。 / The version on disk.
    saved: u64,
    /// 上一次没存成，已经报过了。 / The last write failed and was reported.
    failing: bool,
    /// 存在哪里；`None` 时世界不存盘。 / Where it is saved; `None` for a world that is not.
    file: Option<PathBuf>,
}

/// 一项在大小里另加的字节数。 / Bytes added per entry.
const ENTRY: usize = 64;
const MAGIC: &[u8; 8] = b"BWASMKV1";
/// 两次写盘之间至少隔这么久。 / Least time between two writes.
const EVERY: Duration = Duration::from_secs(1);

/// 一个组件的表。第一次用到时才读盘。 / One component's table, read from disk on first use.
#[derive(Default)]
pub(crate) struct Store {
    table: OnceLock<Result<Arc<Mutex<Table>>, i32>>,
    /// 同一时间只有一个在写这个文件。 / Only one thread writes this file at a time.
    writing: Arc<Mutex<()>>,
}

fn check(key: &str) -> Answer<()> {
    if (1..=limits::KV_KEY_BYTES).contains(&key.len()) {
        Ok(())
    } else {
        Err(Status::INVALID.0)
    }
}

fn number(data: &[u8]) -> Answer<i64> {
    data.try_into()
        .map(i64::from_le_bytes)
        .map_err(|_| Status::INVALID.0)
}

impl Table {
    fn set(&mut self, key: &str, data: &[u8], keep: bool) -> Answer<()> {
        if data.len() > limits::KV_VALUE_BYTES {
            return Err(Status::INVALID.0);
        }
        let old = self.values.get(key);
        if old.is_some_and(|old| *old.data == *data && old.keep == keep) {
            return Ok(());
        }
        let before = old.map_or(0, |old| key.len() + old.data.len() + ENTRY);
        let bytes = self.bytes - before + key.len() + data.len() + ENTRY;
        if bytes > limits::KV_BYTES && bytes > self.bytes {
            return Err(Status::REFUSED.0);
        }
        self.bytes = bytes;
        self.version += u64::from(keep || old.is_some_and(|old| old.keep));
        self.values.insert(
            key.into(),
            Value {
                data: data.into(),
                keep,
            },
        );
        Ok(())
    }

    fn remove(&mut self, key: &str) -> bool {
        let Some(old) = self.values.remove(key) else {
            return false;
        };
        self.bytes -= key.len() + old.data.len() + ENTRY;
        self.version += u64::from(old.keep);
        true
    }

    /// 文件内容：开头八个字节，项数，每项是两个长度、键、值，最后是前面全部内容的校验和。校验和由
    /// [`write`] 放开表以后再补：16 MiB 要算十几毫秒，各岛的读写都等着这把锁。
    /// The file: eight leading bytes, the entry count, two lengths with key and value per entry,
    /// then a checksum of all of it. [`write`] appends the checksum after letting go of the table:
    /// over 16 MiB it takes more than ten milliseconds, while every island waits for this lock.
    fn encode(&self) -> Vec<u8> {
        let kept = || self.values.iter().filter(|(_, value)| value.keep);
        let mut out = Vec::with_capacity(self.bytes + 64);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(kept().count() as u32).to_le_bytes());
        for (key, value) in kept() {
            out.extend_from_slice(&(key.len() as u32).to_le_bytes());
            out.extend_from_slice(&(value.data.len() as u32).to_le_bytes());
            out.extend_from_slice(key.as_bytes());
            out.extend_from_slice(&value.data);
        }
        out
    }

    fn decode(data: &[u8]) -> Option<Self> {
        let (body, sum) = data.split_last_chunk::<8>()?;
        if checksum(body) != u64::from_le_bytes(*sum) {
            return None;
        }
        let mut rest = body.strip_prefix(MAGIC)?;
        let mut take = |len: usize| {
            let (head, tail) = rest.split_at_checked(len)?;
            rest = tail;
            Some(head)
        };
        let length = |bytes: &[u8]| Some(u32::from_le_bytes(bytes.try_into().ok()?) as usize);
        let mut table = Self::default();
        for _ in 0..length(take(4)?)? {
            let (key, value) = (length(take(4)?)?, length(take(4)?)?);
            let key = std::str::from_utf8(take(key)?).ok()?;
            table.set(key, take(value)?, true).ok()?;
        }
        (table.version, table.saved) = (0, 0);
        rest.is_empty().then_some(table)
    }
}

/// FNV-1a。只为认出写了一半或被改坏的文件。 / FNV-1a, to notice truncated or damaged files.
fn checksum(data: &[u8]) -> u64 {
    data.iter().fold(0xCBF2_9CE4_8422_2325, |sum, byte| {
        (sum ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01B3)
    })
}

impl Store {
    /// `directory` 只在第一次用到时问；`Ok(None)` 是世界不存盘。
    /// `directory` is asked on first use only; `Ok(None)` means the world is not saved.
    fn table(
        &self,
        directory: impl FnOnce() -> Answer<Option<PathBuf>>,
    ) -> Answer<&Arc<Mutex<Table>>> {
        let table = match self.table.get() {
            Some(table) => table,
            None => {
                // 这一次问不到目录不代表以后也问不到，不记下来。
                // Not learning the directory this time says nothing about the next, so keep no trace.
                let directory = directory()?;
                self.table.get_or_init(|| {
                    let Some(directory) = directory else {
                        return Ok(Arc::default());
                    };
                    let file = directory.join("store.bin");
                    let mut table = open(&file)?;
                    table.file = Some(file);
                    Ok(Arc::new(Mutex::new(table)))
                })
            }
        };
        table.as_ref().map_err(|status| *status)
    }

    /// 在表上做一件事；改了要留住的内容就叫醒写盘的线程。
    /// Work on the table, waking the writer when kept content changed.
    pub(crate) fn with<T>(
        &self,
        directory: impl FnOnce() -> Answer<Option<PathBuf>>,
        work: impl FnOnce(&mut View<'_>) -> Answer<T>,
    ) -> Answer<T> {
        let table = self.table(directory)?;
        let mut guard = table.lock();
        let clean = guard.version == guard.saved;
        let result = work(&mut View(&mut guard));
        let dirty = clean && guard.version != guard.saved && guard.file.is_some();
        drop(guard);
        if dirty {
            Writer::get().push(Job {
                table: table.clone(),
                writing: self.writing.clone(),
            });
        }
        result
    }

    /// 关服前把还没写的写完。 / Write what is left before the server stops.
    pub(crate) fn flush(&self) {
        if let Some(Ok(table)) = self.table.get() {
            write(table, &self.writing);
        }
    }
}

/// 回调里看到的表。 / The table as a callback sees it.
pub(crate) struct View<'a>(&'a mut Table);

impl View<'_> {
    pub(crate) fn get(&self, key: &str) -> Answer<Option<Vec<u8>>> {
        check(key)?;
        Ok(self.0.values.get(key).map(|value| value.data.to_vec()))
    }
    pub(crate) fn set(&mut self, key: &str, data: &[u8], keep: bool) -> Answer<()> {
        check(key)?;
        self.0.set(key, data, keep)
    }
    pub(crate) fn remove(&mut self, key: &str) -> Answer<bool> {
        check(key)?;
        Ok(self.0.remove(key))
    }
    pub(crate) fn add(&mut self, key: &str, delta: i64, keep: bool) -> Answer<i64> {
        check(key)?;
        let now = match self.0.values.get(key) {
            Some(value) => number(&value.data)?,
            None => 0,
        };
        let next = now.checked_add(delta).ok_or(Status::REFUSED.0)?;
        self.0.set(key, &next.to_le_bytes(), keep)?;
        Ok(next)
    }
    pub(crate) fn swap(
        &mut self,
        key: &str,
        old: Option<&[u8]>,
        new: &[u8],
        keep: bool,
    ) -> Answer<bool> {
        check(key)?;
        if self.0.values.get(key).map(|value| &*value.data) != old {
            return Ok(false);
        }
        self.0.set(key, new, keep).map(|()| true)
    }
    pub(crate) fn list(
        &self,
        prefix: &str,
        after: &str,
        limit: u32,
    ) -> Answer<Vec<(String, Vec<u8>)>> {
        let start = if after < prefix {
            Bound::Included(prefix)
        } else {
            Bound::Excluded(after)
        };
        let mut bytes = 0;
        Ok(self
            .0
            .values
            .range::<str, _>((start, Bound::Unbounded))
            .take_while(|(key, _)| key.starts_with(prefix))
            .take(limit.min(limits::KV_ROWS) as usize)
            .take_while(|(key, value)| {
                // 第一项总会给，不然翻不过去。 / The first always fits, or paging would stall.
                let first = bytes == 0;
                bytes += key.len() + value.data.len();
                first || bytes <= limits::INPUT_BYTES
            })
            .map(|(key, value)| (key.to_string(), value.data.to_vec()))
            .collect())
    }
}

/// 读文件。坏的改名留着，从空的开始；读不了就整个不给用，免得拿空表盖掉还好的数据。
/// Read the file. A damaged one is renamed and kept while the table starts empty; one that
/// cannot be read makes the store unusable rather than overwriting good data with nothing.
fn open(file: &Path) -> Answer<Table> {
    let data = match fs::read(file) {
        Ok(data) => data,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Table::default()),
        Err(error) => {
            report(&format!("cannot read {}: {error}", file.display()));
            return Err(Status::UNAVAILABLE.0);
        }
    };
    if let Some(table) = Table::decode(&data) {
        return Ok(table);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let aside = file.with_extension(format!("broken-{}", now.as_millis()));
    match fs::rename(file, &aside) {
        Ok(()) => {
            report(&format!(
                "{} is damaged; it was kept as {} and the component starts without its data",
                file.display(),
                aside.display()
            ));
            Ok(Table::default())
        }
        Err(error) => {
            report(&format!(
                "{} is damaged and cannot be moved away: {error}",
                file.display()
            ));
            Err(Status::UNAVAILABLE.0)
        }
    }
}

fn report(text: &str) {
    crate::host::log(mc_bamboo_plugin_abi::LOG_ERROR, text);
}

/// 有没写的就写：先写临时文件并落盘，再换名。返回还要不要再试。
/// Write what is pending to a temporary file, sync it, then rename. Tells whether to retry.
fn write(table: &Mutex<Table>, writing: &Mutex<()>) -> bool {
    let _one = writing.lock();
    let (mut data, version, file) = {
        let table = table.lock();
        let Some(file) = &table.file else {
            return false;
        };
        if table.version == table.saved {
            return false;
        }
        (table.encode(), table.version, file.clone())
    };
    let sum = checksum(&data);
    data.extend_from_slice(&sum.to_le_bytes());
    let partial = file.with_extension("partial");
    let result = (|| {
        if let Some(directory) = file.parent() {
            fs::create_dir_all(directory)?;
        }
        let mut out = fs::File::create(&partial)?;
        out.write_all(&data)?;
        out.sync_all()?;
        fs::rename(&partial, &file)
    })();
    match result {
        Ok(()) => {
            let mut table = table.lock();
            table.saved = version;
            table.failing = false;
            table.version != version
        }
        Err(error) => {
            // 每秒都会再试，只在刚开始失败时说一次。 / Retried every second, reported once.
            if !std::mem::replace(&mut table.lock().failing, true) {
                report(&format!(
                    "cannot save {}, trying again every second: {error}",
                    file.display()
                ));
            }
            true
        }
    }
}

struct Job {
    table: Arc<Mutex<Table>>,
    writing: Arc<Mutex<()>>,
}

/// 写盘的线程。有组件存过东西才起。 / The writing thread, started once a component saves something.
struct Writer {
    jobs: Mutex<Vec<Job>>,
    wake: Condvar,
}

impl Writer {
    fn get() -> &'static Self {
        static WRITER: OnceLock<Writer> = OnceLock::new();
        static STARTED: OnceLock<()> = OnceLock::new();
        let writer = WRITER.get_or_init(|| Self {
            jobs: Mutex::default(),
            wake: Condvar::new(),
        });
        STARTED.get_or_init(|| {
            let started = std::thread::Builder::new()
                .name("wasm_host store".into())
                .spawn(|| writer.run());
            if let Err(error) = started {
                // 关服时的 `flush` 还会写。 / `flush` still writes when the server stops.
                report(&format!(
                    "cannot start the thread saving component data: {error}"
                ));
            }
        });
        writer
    }

    fn push(&self, job: Job) {
        self.jobs.lock().push(job);
        self.wake.notify_one();
    }

    fn run(&self) {
        loop {
            let jobs = {
                let mut jobs = self.jobs.lock();
                while jobs.is_empty() {
                    self.wake.wait(&mut jobs);
                }
                std::mem::take(&mut *jobs)
            };
            // 等一会儿，把这一阵的改动合成一次写。 / Wait to merge a burst into one write.
            let started = Instant::now();
            std::thread::sleep(EVERY);
            for job in jobs {
                if write(&job.table, &job.writing) {
                    self.push(job);
                }
            }
            debug_assert!(started.elapsed() >= EVERY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn here(directory: &Path) -> impl FnOnce() -> Answer<Option<PathBuf>> + use<> {
        let directory = directory.to_owned();
        move || Ok(Some(directory))
    }
    fn nowhere() -> Answer<Option<PathBuf>> {
        Ok(None)
    }

    #[test]
    fn values_are_counted_swapped_and_paged() {
        let store = Store::default();
        store
            .with(nowhere, |kv| {
                assert_eq!(kv.get("a")?, None);
                assert_eq!(kv.add("a", 5, false)?, 5);
                assert_eq!(kv.add("a", -7, true)?, -2);
                assert_eq!(kv.add("a", i64::MIN, false), Err(Status::REFUSED.0));
                assert_eq!(kv.get("a")?, Some((-2i64).to_le_bytes().to_vec()));
                kv.set("text", b"hi", false)?;
                assert_eq!(kv.add("text", 1, false), Err(Status::INVALID.0));
                assert!(!kv.swap("text", None, b"no", false)?);
                assert!(!kv.swap("text", Some(b"ho"), b"no", false)?);
                assert!(kv.swap("text", Some(b"hi"), b"yes", false)?);
                assert!(kv.swap("new", None, b"", false)?);
                for key in ["w/a", "w/b", "w/c", "x"] {
                    kv.set(key, key.as_bytes(), false)?;
                }
                let keys = |rows: Vec<(String, Vec<u8>)>| -> Vec<String> {
                    rows.into_iter().map(|(key, _)| key).collect()
                };
                assert_eq!(keys(kv.list("w/", "", 2)?), ["w/a", "w/b"]);
                assert_eq!(keys(kv.list("w/", "w/b", 9)?), ["w/c"]);
                assert_eq!(keys(kv.list("w/", "x", 9)?), Vec::<String>::new());
                assert!(kv.remove("x")?);
                assert!(!kv.remove("x")?);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn keys_values_and_the_total_are_bounded() {
        let store = Store::default();
        store
            .with(nowhere, |kv| {
                let long = "k".repeat(limits::KV_KEY_BYTES + 1);
                assert_eq!(kv.set("", b"", false), Err(Status::INVALID.0));
                assert_eq!(kv.set(&long, b"", false), Err(Status::INVALID.0));
                let value = vec![0; limits::KV_VALUE_BYTES + 1];
                assert_eq!(kv.set("k", &value, false), Err(Status::INVALID.0));
                let value = &value[1..];
                let mut written = 0;
                while kv.set(&format!("{written}"), value, false).is_ok() {
                    written += 1;
                }
                assert_eq!(written, limits::KV_BYTES / limits::KV_VALUE_BYTES - 1);
                // 满了以后还能改小、能删。 / Shrinking and removing still work when full.
                kv.set("0", b"small", false)?;
                assert!(kv.remove("1")?);
                assert_eq!(kv.list("", "", 1024)?.len(), 4);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn only_kept_values_come_back_and_damage_is_set_aside() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::default();
        store
            .with(here(directory.path()), |kv| {
                kv.set("kept", b"1", true)?;
                kv.set("gone", b"2", false)
            })
            .unwrap();
        store.flush();
        let again = Store::default();
        let read = |kv: &mut View<'_>| Ok((kv.get("kept")?, kv.get("gone")?));
        let found = again.with(here(directory.path()), read).unwrap();
        assert_eq!(found, (Some(b"1".to_vec()), None));

        // 原来留着的改成不留，盘上那份也要去掉。 / Turning a kept value transient removes it from disk.
        again
            .with(here(directory.path()), |kv| kv.set("kept", b"1", false))
            .unwrap();
        again.flush();
        let third = Store::default();
        assert_eq!(
            third.with(here(directory.path()), read).unwrap(),
            (None, None)
        );

        // 只坏了值里的一位，长度都对，要靠校验和认出来。
        // One flipped bit inside a value leaves every length right; only the checksum tells.
        third
            .with(here(directory.path()), |kv| kv.set("kept", b"1", true))
            .unwrap();
        third.flush();
        let file = directory.path().join("store.bin");
        let mut data = fs::read(&file).unwrap();
        let value = data.len() - 9;
        assert_eq!(data[value], b'1');
        data[value] ^= 1;
        fs::write(&file, &data).unwrap();
        let fourth = Store::default();
        fourth
            .with(here(directory.path()), |kv| kv.set("kept", b"3", true))
            .unwrap();
        fourth.flush();
        let broken = fs::read_dir(directory.path())
            .unwrap()
            .flatten()
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("store.broken-")
            })
            .unwrap();
        assert_eq!(fs::read(broken.path()).unwrap(), data);
        assert!(Table::decode(&fs::read(&file).unwrap()).is_some());
    }

    #[test]
    fn changes_reach_the_disk_without_a_flush() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::default();
        for turn in 0..100i64 {
            store
                .with(here(directory.path()), |kv| kv.add("n", turn, true))
                .unwrap();
        }
        let file = directory.path().join("store.bin");
        let deadline = Instant::now() + Duration::from_secs(20);
        while !file.exists() {
            assert!(Instant::now() < deadline, "nothing was written");
            std::thread::sleep(Duration::from_millis(20));
        }
        let table = Table::decode(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(number(&table.values["n"].data), Ok(4950));
    }
}
