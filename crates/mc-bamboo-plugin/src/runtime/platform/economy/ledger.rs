//! 一种货币的账本：记账只改内存，落盘由它自己的写线程成批做。
//!
//! 锁里只有内存操作，世界线程从不等盘。盘写不进去时停止记账，写线程拿着没落盘的那批反复重试，
//! 写成了再接着记，一笔不丢；到关服还写不成，就在日志里说清楚少了哪几笔。
//!
//! The ledger of one currency. Posting only changes memory; its own writer thread puts batches on
//! disk.
//!
//! The lock covers memory operations only, so world threads never wait for the disk. When the disk
//! refuses, posting stops and the writer keeps retrying the batch it holds. Once that works posting
//! resumes with nothing lost; if it still fails at shutdown the log says which payments are missing.
use super::{
    books::{Books, Entry, Payment},
    journal::{self, Batch, Journal, Rules},
};
use crate::{abi::Status, fail};
use std::{
    path::Path,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// 攒这么久写一次。 / How long payments gather before a write.
const GATHER: Duration = Duration::from_millis(50);
/// 写不进去时隔这么久再试。 / Pause between attempts while the disk refuses.
const RETRY: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 5000 });
/// 换文件没成时隔这么久再试。 / Pause after a failed replacement.
const LATER: Duration = Duration::from_secs(3600);
/// 关服和等落盘的最多等写线程这么久，盘彻底没反应也不能一直卡着。
/// How long shutdown and syncs wait for the writer, so a disk that never answers cannot hold them
/// forever.
const GRACE: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 30 });
/// 没落盘的最多这么多笔，再多说明盘跟不上了。 / Most payments off disk; more means it cannot keep up.
const BEHIND: usize = 1 << 20;

pub(super) struct Ledger {
    state: Mutex<State>,
    /// 叫醒写线程。 / Wakes the writer.
    work: Condvar,
    /// 叫醒等落盘的。 / Wakes whoever waits for the disk.
    done: Condvar,
}

struct State {
    books: Books,
    pending: Vec<Entry>,
    /// 到这一笔为止都落盘了。 / Everything up to this payment is on disk.
    written: u64,
    /// 盘写不进去，暂停记账。 / The disk refuses; posting is suspended.
    failing: bool,
    /// 有人在等落盘，不攒了。 / Someone waits for the disk; stop gathering.
    urgent: bool,
    closing: bool,
    finished: bool,
}

impl Ledger {
    pub(super) fn open(
        directory: &Path,
        name: &str,
        decimals: u8,
        rules: Rules,
    ) -> Result<Arc<Self>, Status> {
        let (journal, books) = Journal::open(directory, name, decimals, rules)?;
        let ledger = Arc::new(Self {
            state: Mutex::new(State {
                written: books.seq,
                books,
                pending: Vec::new(),
                failing: false,
                urgent: false,
                closing: false,
                finished: false,
            }),
            work: Condvar::new(),
            done: Condvar::new(),
        });
        let writer = Writer {
            ledger: Arc::clone(&ledger),
            currency: name.to_owned(),
        };
        std::thread::Builder::new()
            .name(format!("bamboo-ledger-{name}"))
            .spawn(move || writer.run(journal))
            .map_err(|error| {
                tracing::error!(currency = name, %error, "cannot start the ledger writer");
                Status::UNAVAILABLE
            })?;
        Ok(ledger)
    }

    fn state(&self) -> Result<MutexGuard<'_, State>, Status> {
        self.state.lock().map_err(|_| Status::UNAVAILABLE)
    }

    /// 只看内存，盘写不进去时也能读。 / Memory only, which works even while the disk refuses.
    pub(super) fn read<T>(&self, look: impl FnOnce(&mut Books) -> T) -> Result<T, Status> {
        let mut state = self.state()?;
        if state.finished {
            return Err(fail!(UNAVAILABLE, "the ledger is closed"));
        }
        Ok(look(&mut state.books))
    }

    /// 记一笔，返回交易序号。 / Post one payment and return its sequence number.
    pub(super) fn post(&self, plugin: &str, payment: Payment) -> Result<u64, Status> {
        let mut state = self.state()?;
        // 已经在收尾的话，写线程可能不会再来看一眼。 / Once closing, the writer may never look again.
        if state.closing {
            return Err(fail!(UNAVAILABLE, "the ledger is closed"));
        }
        if state.failing || state.pending.len() >= BEHIND {
            return Err(cannot_write());
        }
        let writer = state.books.writer(plugin);
        let entry = match state.books.post(writer, payment)? {
            Ok(entry) => entry,
            Err(earlier) => return Ok(earlier),
        };
        let first = state.pending.is_empty();
        state.pending.push(entry);
        drop(state);
        if first {
            self.work.notify_one();
        }
        Ok(entry.seq)
    }

    /// 等到现在为止的账都落盘。 / Wait until everything posted so far is on disk.
    pub(super) fn sync(&self) -> Result<(), Status> {
        let deadline = Instant::now() + GRACE;
        let mut state = self.state()?;
        let target = state.books.seq;
        while state.written < target {
            let left = deadline.saturating_duration_since(Instant::now());
            if state.failing || state.finished || left.is_zero() {
                return Err(cannot_write());
            }
            state.urgent = true;
            self.work.notify_one();
            let waited = self.done.wait_timeout(state, left);
            (state, _) = waited.map_err(|_| Status::UNAVAILABLE)?;
        }
        Ok(())
    }

    /// 叫写线程写完就收工。 / Tell the writer to finish.
    pub(super) fn close(&self) {
        if let Ok(mut state) = self.state() {
            state.closing = true;
            self.work.notify_one();
        }
    }

    /// 等写线程写完、放开文件。 / Wait for the writer to finish and release the file.
    pub(super) fn finish(&self) {
        let Ok(state) = self.state() else { return };
        let Ok((mut state, _)) = self
            .done
            .wait_timeout_while(state, GRACE, |state| !state.finished)
        else {
            return;
        };
        if !state.finished {
            tracing::error!(
                waited = ?GRACE,
                payments = state.books.seq - state.written,
                "the disk does not answer; the last payments may be missing from the ledger"
            );
            // 不再等第二遍。 / Nobody waits for it a second time.
            state.finished = true;
        }
    }
}

fn cannot_write() -> Status {
    fail!(
        UNAVAILABLE,
        "the ledger cannot be written to disk at the moment; the server log says why"
    )
}

struct Writer {
    ledger: Arc<Ledger>,
    currency: String,
}

/// 写线程无论怎么结束，等着的人都要被叫醒。 / However the writer ends, whoever waits is woken.
impl Drop for Writer {
    fn drop(&mut self) {
        let mut state = match self.ledger.state.lock() {
            Ok(state) => state,
            Err(broken) => broken.into_inner(),
        };
        state.closing = true;
        state.finished = true;
        drop(state);
        self.ledger.done.notify_all();
    }
}

impl Writer {
    fn run(self, mut journal: Journal) {
        let mut patience = Instant::now();
        while let Some((entries, writers)) = self.gather() {
            let batch = Batch::new(&entries, &writers, journal::now());
            if !self.write(&mut journal, &batch) {
                break;
            }
            let now = journal::now();
            if journal.due(now) && Instant::now() >= patience && !self.shorten(&mut journal, now) {
                patience = Instant::now() + LATER;
            }
        }
        // 先放开文件再说写完了，同一进程里才能马上重新打开。
        // Release the file before saying so, letting the same process open it again at once.
        drop(journal);
    }

    /// 等到有账要写；关服且写完了返回空。 / Wait for payments; none once closing and drained.
    fn gather(&self) -> Option<(Vec<Entry>, Vec<String>)> {
        let ledger = &*self.ledger;
        let state = ledger.state.lock().ok()?;
        let state = ledger
            .work
            .wait_while(state, |state| state.pending.is_empty() && !state.closing)
            .ok()?;
        let (mut state, _) = ledger
            .work
            .wait_timeout_while(state, GATHER, |state| !state.urgent && !state.closing)
            .ok()?;
        state.urgent = false;
        let pending = std::mem::take(&mut state.pending);
        if pending.is_empty() {
            return None;
        }
        let writers = state.books.writers.clone();
        drop(state);
        Some((pending, writers))
    }

    /// 写到写成为止；关服时再试一次还不行就放弃。
    /// Write until it works; when closing, one more failure gives up.
    fn write(&self, journal: &mut Journal, batch: &Batch) -> bool {
        let ledger = &*self.ledger;
        let mut failed = false;
        loop {
            let result = journal.append(batch);
            let Ok(mut state) = ledger.state.lock() else {
                return false;
            };
            let Err(error) = result else {
                state.written = batch.last;
                state.failing = false;
                drop(state);
                ledger.done.notify_all();
                if failed {
                    tracing::info!(
                        currency = self.currency,
                        "the ledger is on disk again; payments resume"
                    );
                }
                return true;
            };
            state.failing = true;
            ledger.done.notify_all();
            if !failed {
                tracing::error!(
                    currency = self.currency, %error,
                    "cannot write the ledger; payments are refused until the disk works again. Nothing posted is lost while the server runs"
                );
            }
            failed = true;
            if state.closing {
                tracing::error!(
                    currency = self.currency, %error,
                    first = state.written + 1, last = state.books.seq,
                    "the ledger could not be written; these payments are missing from it"
                );
                return false;
            }
            let waited = ledger
                .work
                .wait_timeout_while(state, RETRY, |state| !state.closing);
            if waited.is_err() {
                return false;
            }
        }
    }

    /// 换成短的文件，顺便忘掉内存里的旧请求号。 / Switch to a shorter file and forget old references in memory too.
    fn shorten(&self, journal: &mut Journal, now: i64) -> bool {
        let ledger = &*self.ledger;
        let Ok(state) = ledger.state.lock() else {
            return false;
        };
        let writers = state.books.writers.clone();
        drop(state);
        let mut fresh = match journal.shorten(writers, now) {
            Ok(fresh) => fresh,
            Err(why) => {
                tracing::warn!(
                    currency = self.currency,
                    why,
                    "could not shorten the ledger; the present file stays in use"
                );
                return false;
            }
        };
        let Ok(mut state) = ledger.state.lock() else {
            return false;
        };
        for entry in &state.pending {
            fresh.remember(*entry);
        }
        // 旧表很大，放开锁以后再扔。 / The old table is large; drop it after the lock.
        std::mem::swap(&mut state.books.seen, &mut fresh.seen);
        drop(state);
        tracing::info!(
            currency = self.currency,
            payments = journal.history.latest,
            "started a shorter ledger file; the previous one is kept beside it as .old"
        );
        true
    }
}
