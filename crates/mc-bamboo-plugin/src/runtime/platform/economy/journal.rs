//! 账本文件在盘上的样子：打开、接着写、换成新文件。每一步都可能遇到断电或写不进去。
//!
//! `coins.jsonl` 是正在用的。换文件先把新的写成 `coins.jsonl.new` 并落盘，给旧的另起一个名字
//! `coins.jsonl.<序号>.old`，再用新的顶掉 `coins.jsonl`。顶掉是一步完成的，任何时候断电，
//! `coins.jsonl` 不是完整的旧文件就是完整的新文件。
//!
//! The ledger file on disk: opening, appending and replacing it. Any step may meet a power cut or a
//! full disk.
//!
//! `coins.jsonl` is the one in use. A replacement is written to `coins.jsonl.new` and synced, the old
//! file gets a second name `coins.jsonl.<number>.old`, and then the new one takes over `coins.jsonl`.
//! That last step is atomic, so whenever the power fails `coins.jsonl` is either the whole old file
//! or the whole new one.
use super::{
    books::{Books, Entry},
    lines::{self, History, Loaded, Trouble},
};
use crate::{abi::Status, fail};
use std::{
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, ErrorKind, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// 什么时候换文件、请求号记多久。 / When to replace the file and how long to remember references.
#[derive(Clone)]
pub(super) struct Rules {
    /// 最近这么多笔以外的请求号可以忘。 / References beyond this many payments may go.
    pub(super) recent: u64,
    /// 早于这么多秒的请求号可以忘。 / References older than this many seconds may go.
    pub(super) keep: i64,
    /// 至少有这么多可以忘的才值得换。 / Replacing is worth it from this many forgettable ones.
    pub(super) least: u64,
    #[cfg(test)]
    pub(super) faults: super::tests::Faults,
}
impl Default for Rules {
    fn default() -> Self {
        Self {
            recent: 1 << 20,
            keep: 30 * 24 * 3600,
            least: 100_000,
            #[cfg(test)]
            faults: Default::default(),
        }
    }
}

/// 碰盘的每一步，测试在这里弄坏它。 / Every step that touches the disk; tests break them here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) enum Step {
    Append,
    Sync,
    Cut,
    WriteNew,
    SyncNew,
    KeepOld,
    Replace,
    SyncDirectory,
    RemoveNew,
}

impl Rules {
    /// 这一步能写进去多少字节；不写东西的步骤传 0。 / How many bytes this step may write, 0 for steps without any.
    #[cfg(not(test))]
    #[inline]
    #[allow(clippy::unnecessary_wraps, clippy::unused_self)]
    fn step(&self, _: Step, len: usize) -> io::Result<usize> {
        Ok(len)
    }
    #[cfg(test)]
    fn step(&self, step: Step, len: usize) -> io::Result<usize> {
        self.faults.step(step, len)
    }

    fn write(&self, step: Step, mut out: impl Write, bytes: &[u8]) -> io::Result<()> {
        let fits = self.step(step, bytes.len())?;
        out.write_all(&bytes[..fits])?;
        if fits < bytes.len() {
            return Err(ErrorKind::StorageFull.into());
        }
        Ok(())
    }
}

pub(super) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

pub(super) struct Journal {
    directory: PathBuf,
    name: String,
    decimals: u8,
    rules: Rules,
    /// 换文件换到一半时没有。 / Absent halfway through a replacement.
    file: Option<File>,
    /// 已经落盘的长度。 / Length known to be on disk.
    end: u64,
    /// 换过名字，但目录还没落盘。 / Names changed but the directory is not on disk yet.
    renamed: bool,
    pub(super) history: History,
    _lock: File,
}

impl Journal {
    /// 打开或新建。坏了的文件原样留着，在日志里说是哪个文件的第几行。
    /// Open or create. A damaged file is left as it is, and the log names the file and line.
    pub(super) fn open(
        directory: &Path,
        name: &str,
        decimals: u8,
        rules: Rules,
    ) -> Result<(Self, Books), Status> {
        let path = directory.join(format!("{name}.jsonl"));
        let failed = |what: &str, error: &io::Error| {
            tracing::error!(file = %path.display(), %error, "cannot {what} the ledger; the currency stays closed");
            fail!(UNAVAILABLE, "cannot {what} the ledger: {error}")
        };
        make_directory(directory).map_err(|e| failed("create the directory of", &e))?;
        // 锁单独一个文件，换文件时一直拿着。 / A file of its own, so replacing the ledger keeps the lock.
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(directory.join(format!("{name}.jsonl.lock")))
            .map_err(|e| failed("lock", &e))?;
        if lock.try_lock().is_err() {
            tracing::error!(file = %path.display(), "the ledger is in use by another server");
            return Err(fail!(REFUSED, "the ledger is in use by another server"));
        }
        // 1.3 的服务端锁的是账本自己；它开着的时候换掉文件，它后面记的账就全没了。只看一眼，不拿着。
        // Servers before 1.4 lock the ledger itself. Replacing the file under one of them would
        // lose everything it posts from then on. Only tested here, not held.
        if let Ok(file) = File::open(&path)
            && file.try_lock().is_err()
        {
            tracing::error!(file = %path.display(), "the ledger is in use by another, older server");
            return Err(fail!(
                REFUSED,
                "the ledger is in use by another, older server"
            ));
        }
        let mut journal = Self {
            directory: directory.to_owned(),
            name: name.to_owned(),
            decimals,
            rules,
            file: None,
            end: 0,
            renamed: false,
            history: History::new(),
            _lock: lock,
        };
        let books = match journal.read_or_create() {
            Ok(books) => books,
            Err(Trouble::Io(error)) => return Err(failed("open", &error)),
            Err(Trouble::Foreign(why)) => {
                tracing::error!(file = %path.display(), why, "this ledger belongs to another name, precision or newer server");
                return Err(fail!(INVALID, "the ledger file does not fit: {why}"));
            }
            Err(Trouble::Damaged(line, why)) => {
                tracing::error!(file = %path.display(), line, why, "the ledger is damaged and was left untouched; restore a backup or repair that line");
                return Err(fail!(
                    UNAVAILABLE,
                    "line {line} of the ledger is damaged: {why}"
                ));
            }
        };
        Ok((journal, books))
    }

    fn path(&self) -> PathBuf {
        self.beside("")
    }
    fn beside(&self, suffix: &str) -> PathBuf {
        self.directory.join(format!("{}.jsonl{suffix}", self.name))
    }

    fn read_or_create(&mut self) -> Result<Books, Trouble> {
        let path = self.path();
        let mut file = match OpenOptions::new().read(true).write(true).open(&path) {
            Ok(file) if !self.blank(&file)? => file,
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
            // 没有正在用的文件。有过旧文件的话，不能当成一枚币都没有的新账本。
            // Nothing in use. If older files exist this must not start over without a single coin.
            _ => {
                if let Some(old) = self.kept()? {
                    return Err(Trouble::Io(io::Error::other(format!(
                        "it is missing or empty, but the older {old} exists; restore the ledger, or move the .old files away to start from nothing"
                    ))));
                }
                // 里面没有账，不用留。留了的话，换到一半再断一次电就会被当成丢了账本。
                // Holds no payments, so nothing to keep. Kept, it would look like a lost ledger if
                // the power failed again halfway through the replacement.
                if path.exists() {
                    std::fs::remove_file(&path)?;
                }
                let books = Books::default();
                self.replace(&books)?;
                self.sync_directory()?;
                return Ok(books);
            }
        };
        let now = now();
        let mut loaded = self.load(&file, Vec::new(), now)?;
        self.history = std::mem::take(&mut loaded.history);
        if let Some(line) = loaded.torn {
            tracing::warn!(
                file = %path.display(), line, payments = loaded.books.seq,
                "the ledger ends in lines that were never completely written; everything before them is kept"
            );
        }
        if loaded.version == 1 {
            // 旧文件原样留着，尾巴也不截。 / The old file stays as it is, tail included.
            self.replace(&loaded.books)?;
            self.sync_directory()?;
            tracing::info!(file = %path.display(), payments = loaded.books.seq, "upgraded the ledger; the previous file is kept beside it as .old");
            return Ok(loaded.books);
        }
        if loaded.torn.is_some() {
            self.keep_tail(&mut file, loaded.end);
            self.rules.step(Step::Cut, 0)?;
            file.set_len(loaded.end)?;
        }
        if loaded.unended {
            file.seek(SeekFrom::Start(loaded.end))?;
            self.rules.write(Step::Append, &file, b"\n")?;
            loaded.end += 1;
        }
        // 上次可能是进程崩了，读到的还只在系统缓存里；落了盘才能接着写下一批。
        // After a crash of the process this may only be in the system's cache; sync before
        // another batch follows.
        self.rules.step(Step::Sync, 0)?;
        flush(&file)?;
        self.file = Some(file);
        self.end = loaded.end;
        Ok(loaded.books)
    }

    fn load(&self, file: &File, writers: Vec<String>, now: i64) -> Result<Loaded, Trouble> {
        lines::load(
            BufReader::with_capacity(1 << 16, file),
            &self.name,
            self.decimals,
            writers,
            now,
        )
    }

    /// 建文件时断了电：连标题都没写完，一定还没有账。
    /// The power failed while creating it: without a whole header there were no payments yet.
    fn blank(&self, mut file: &File) -> io::Result<bool> {
        let header = lines::header(&self.name, self.decimals, 1);
        if file.metadata()?.len() >= header.len() as u64 {
            return Ok(false);
        }
        let mut start = Vec::new();
        file.read_to_end(&mut start)?;
        file.rewind()?;
        Ok(header.as_bytes().starts_with(&start) || start.iter().all(|&byte| byte == 0))
    }

    /// 换下来的旧文件，随便一个。 / Any file that was replaced.
    fn kept(&self) -> io::Result<Option<String>> {
        let prefix = format!("{}.jsonl.", self.name);
        for entry in std::fs::read_dir(&self.directory)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if name.starts_with(&prefix) && name.ends_with(".old") {
                return Ok(Some(name));
            }
        }
        Ok(None)
    }

    /// 截掉之前留一份，留不下也不要紧。 / Keep a copy of the tail being cut off if possible.
    fn keep_tail(&self, file: &mut File, from: u64) {
        let time = now();
        let path = free(|n| self.beside(&format!(".{time}{n}.torn")));
        let copied = file.seek(SeekFrom::Start(from)).and_then(|_| {
            let mut copy = File::create_new(&path)?;
            same_access(file, &copy);
            io::copy(file, &mut copy)?;
            flush(&copy)
        });
        if let Err(error) = copied {
            tracing::warn!(file = %path.display(), %error, "could not keep a copy of the incomplete lines");
        }
    }

    /// 接着写一批并落盘。没写成时什么都没变，同一批可以再来。
    /// Append one batch and sync it. A failure changes nothing and the same batch can be retried.
    pub(super) fn append(&mut self, batch: &Batch) -> io::Result<()> {
        let done = self.try_append(&batch.bytes);
        if done.is_ok() {
            self.end += batch.bytes.len() as u64;
            self.history.note(batch.first, batch.at);
            self.history.latest = batch.last;
        } else if let Some(file) = &self.file
            && self.rules.step(Step::Cut, 0).is_ok()
        {
            // 去掉写了一半的；去不掉也不要紧，下次写之前还会去。
            // Drop a half-written batch; if that fails, the next attempt does it first.
            let _ = file.set_len(self.end);
        }
        done
    }

    fn try_append(&mut self, bytes: &[u8]) -> io::Result<()> {
        let path = self.path();
        let file = match &mut self.file {
            Some(file) => file,
            closed => closed.insert(OpenOptions::new().read(true).write(true).open(path)?),
        };
        let len = file.metadata()?.len();
        if len < self.end {
            return Err(io::Error::other(format!(
                "the ledger was cut from {} to {len} bytes by someone else",
                self.end
            )));
        }
        if len > self.end {
            self.rules.step(Step::Cut, 0)?;
            file.set_len(self.end)?;
        }
        file.seek(SeekFrom::Start(self.end))?;
        self.rules.write(Step::Append, &*file, bytes)?;
        self.rules.step(Step::Sync, 0)?;
        flush(file)?;
        self.sync_directory()
    }

    /// 旧的够多了，值得换一份短的。 / Whether enough is old to make a shorter file worthwhile.
    pub(super) fn due(&self, now: i64) -> bool {
        let from = self
            .history
            .keep_from(self.rules.recent, now - self.rules.keep);
        let (forgettable, kept) = (from - self.history.first, self.history.latest + 1 - from);
        forgettable >= self.rules.least.max(kept)
    }

    /// 重新读一遍文件，换成余额快照加最近的请求号。返回的账目里只有还记得的请求号。全程不碰内存里
    /// 那份，世界照常记账。
    ///
    /// Read the file again and replace it with a snapshot and the recent references. The books
    /// returned know only those. The live ones are not involved, so the world keeps posting.
    pub(super) fn shorten(&mut self, writers: Vec<String>, now: i64) -> Result<Books, String> {
        let file = File::open(self.path()).map_err(|e| e.to_string())?;
        let loaded = match self.load(&file, writers, now) {
            Ok(loaded) => loaded,
            Err(Trouble::Io(error)) => return Err(error.to_string()),
            Err(Trouble::Foreign(why)) => return Err(why),
            Err(Trouble::Damaged(line, why)) => return Err(format!("line {line}: {why}")),
        };
        drop(file);
        let mut books = loaded.books;
        if books.seq != self.history.latest || loaded.end != self.end || loaded.torn.is_some() {
            return Err("the file is not what this server wrote".into());
        }
        let from = self
            .history
            .keep_from(self.rules.recent, now - self.rules.keep);
        books.seen.retain(|_, seen| seen.seq >= from);
        self.history.forget(from);
        let replaced = self.replace(&books);
        if let Err(error) = replaced {
            // 文件没换成，新旧程度照文件里的来。 / The file is the old one, and so is its history.
            self.history = loaded.history;
            return Err(error.to_string());
        }
        Ok(books)
    }

    /// 写一份新文件顶掉正在用的，旧的留着。返回错误时正在用的还是旧文件。
    /// Write a new file and let it take over, keeping the old one. On an error the old one is
    /// still in use.
    fn replace(&mut self, books: &Books) -> io::Result<()> {
        let new = self.beside(".new");
        let done = self.try_replace(&new, books);
        if done.is_err() && self.rules.step(Step::RemoveNew, 0).is_ok() {
            let _ = std::fs::remove_file(&new);
        }
        done
    }

    fn try_replace(&mut self, new: &Path, books: &Books) -> io::Result<()> {
        struct Checked<'a>(&'a Rules, &'a File);
        impl Write for Checked<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.write(Step::WriteNew, self.1, bytes)?;
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let path = self.path();
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(new)?;
        // 服主把账本改成只有自己能读的，换了文件也得是。
        // Where the owner made the ledger private, its replacement has to be private too.
        if let Ok(old) = File::open(&path) {
            same_access(&old, &file);
        }
        let mut out = BufWriter::with_capacity(1 << 16, Checked(&self.rules, &file));
        let header = lines::header(&self.name, self.decimals, 2);
        lines::snapshot(&mut out, &header, books, &self.history)?;
        out.flush()?;
        drop(out);
        self.rules.step(Step::SyncNew, 0)?;
        flush(&file)?;
        let end = file.metadata()?.len();
        if path.exists() {
            self.rules.step(Step::KeepOld, 0)?;
            keep(&path, |n| self.beside(&format!(".{}{n}.old", books.seq)))?;
            self.renamed = true;
            self.sync_directory()?;
        }
        // Windows 不让顶掉还开着的文件。 / Windows does not replace a file that is still open.
        self.file = None;
        self.rules.step(Step::Replace, 0)?;
        std::fs::rename(new, &path)?;
        self.file = Some(file);
        self.end = end;
        self.renamed = true;
        Ok(())
    }

    /// 改过的名字也要落盘，不然断电后又是旧文件，后来记的账就没了。
    /// New names need to reach the disk too; otherwise a power cut brings back the old file
    /// without anything posted since.
    pub(super) fn sync_directory(&mut self) -> io::Result<()> {
        if self.renamed {
            self.rules.step(Step::SyncDirectory, 0)?;
            sync(&self.directory)?;
            self.renamed = false;
        }
        Ok(())
    }
}

/// 给旧文件另起一个名字；文件系统不支持就拷一份。名字被别的内容占着时换一个，从不覆盖：恢复过备份
/// 以后，序号一样的两份账可以不一样。
///
/// Give the old file a second name, or copy it where the file system has no such thing. A name taken
/// by other content is never overwritten, another one is used: once a backup was restored, two
/// ledgers with the same number may differ.
fn keep(from: &Path, name: impl Fn(&str) -> PathBuf) -> io::Result<()> {
    let first = name("");
    // 上次断在这之后，已经留好了。 / Interrupted here before, so it is kept already.
    if first.exists() && same_content(from, &first)? {
        return Ok(());
    }
    let to = free(name);
    if std::fs::hard_link(from, &to).is_ok() {
        return Ok(());
    }
    let part = to.with_extension("part");
    std::fs::copy(from, &part)?;
    flush(&OpenOptions::new().write(true).open(&part)?)?;
    std::fs::rename(&part, to)
}

/// 第一个没人用的名字：先不加，再加 `-2`、`-3`。 / The first unused name: plain, then with `-2`, `-3`.
fn free(name: impl Fn(&str) -> PathBuf) -> PathBuf {
    let names = std::iter::once(String::new()).chain((2..).map(|n| format!("-{n}")));
    let mut paths = names.map(|n| name(&n));
    paths
        .find(|path| !path.exists())
        .expect("the names never run out")
}

fn same_content(a: &Path, b: &Path) -> io::Result<bool> {
    let (a, b) = (File::open(a)?, File::open(b)?);
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (BufReader::new(a), BufReader::new(b));
    loop {
        let (left, right) = (a.fill_buf()?, b.fill_buf()?);
        let len = left.len().min(right.len());
        if len == 0 || left[..len] != right[..len] {
            return Ok(left.is_empty() && right.is_empty());
        }
        a.consume(len);
        b.consume(len);
    }
}

/// 权限照旧文件的来；办不到也照样记账。 / Same permissions as the old file; payments go on if that fails.
fn same_access(old: &File, new: &File) {
    if let Err(error) = old
        .metadata()
        .and_then(|old| new.set_permissions(old.permissions()))
    {
        tracing::warn!(%error, "could not give the new ledger file the permissions of the old one");
    }
}

/// 新建的每一层目录都落盘，不然断电后连同账本一起没了。
/// Sync every directory level that is new; a power cut could otherwise take it and the ledger along.
fn make_directory(directory: &Path) -> io::Result<()> {
    let new = directory.ancestors().take_while(|path| !path.exists());
    let new = new.filter(|path| !path.as_os_str().is_empty()).count();
    std::fs::create_dir_all(directory)?;
    for parent in directory.ancestors().skip(1).take(new) {
        let here = parent.as_os_str().is_empty();
        sync(if here { Path::new(".") } else { parent })?;
    }
    Ok(())
}

/// 等它真的写到盘上。测试看的是先后和成败，不必真等，那要慢几十倍。
/// Wait until it really is on disk. Tests look at order and failure only and skip the wait, which
/// would make them many times slower.
fn flush(file: &File) -> io::Result<()> {
    if cfg!(test) { Ok(()) } else { file.sync_all() }
}

#[cfg(unix)]
fn sync(directory: &Path) -> io::Result<()> {
    flush(&File::open(directory)?)
}
/// Windows 没有这回事，改名由文件系统的日志管。 / Windows has no such call; its journal covers renames.
#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
fn sync(_: &Path) -> io::Result<()> {
    Ok(())
}

/// 要写的一批，写不进去时原样再写。 / A batch to write, kept as it is for retries.
pub(super) struct Batch {
    bytes: Vec<u8>,
    at: i64,
    first: u64,
    pub(super) last: u64,
}

impl Batch {
    pub(super) fn new(entries: &[Entry], writers: &[String], at: i64) -> Self {
        Self {
            bytes: lines::batch(entries, writers, at),
            at,
            first: entries.first().map_or(0, |entry| entry.seq),
            last: entries.last().map_or(0, |entry| entry.seq),
        }
    }
}
