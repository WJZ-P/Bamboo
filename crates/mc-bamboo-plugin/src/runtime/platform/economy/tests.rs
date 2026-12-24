//! 用真文件断电、写满、写坏，每一步都核对总额。
//! Power cuts, full disks and damage on real files, checking the totals every step of the way.
use super::{
    books::{Books, Id, Payment},
    journal::{Batch, Journal, Rules, Step},
    ledger::Ledger,
    lines::{self, Trouble},
};
use crate::abi::Status;
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

mod random;

type Plan = Box<dyn FnMut(Step, usize) -> io::Result<usize> + Send>;

/// 替盘答话。 / Answers for the disk.
#[derive(Clone, Default)]
pub(super) struct Faults(Arc<Mutex<(Vec<Step>, Option<Plan>)>>);

impl Faults {
    pub(super) fn step(&self, step: Step, len: usize) -> io::Result<usize> {
        let mut inner = self.0.lock().unwrap();
        inner.0.push(step);
        inner.1.as_mut().map_or(Ok(len), |plan| plan(step, len))
    }
    fn plan(&self, plan: impl FnMut(Step, usize) -> io::Result<usize> + Send + 'static) {
        self.0.lock().unwrap().1 = Some(Box::new(plan));
    }
    fn heal(&self) {
        self.0.lock().unwrap().1 = None;
    }
    fn take_log(&self) -> Vec<Step> {
        std::mem::take(&mut self.0.lock().unwrap().0)
    }
}

const A: Id = (0, 7);
const B: Id = (1, 2);
const C: Id = (u64::MAX, 9);

fn issue(reference: u64, to: Id, amount: i64) -> Payment {
    Payment {
        reference,
        debit: None,
        credit: Some(to),
        amount,
    }
}
fn take(reference: u64, from: Id, amount: i64) -> Payment {
    Payment {
        reference,
        debit: Some(from),
        credit: None,
        amount,
    }
}
fn give(reference: u64, from: Id, to: Id, amount: i64) -> Payment {
    Payment {
        reference,
        debit: Some(from),
        credit: Some(to),
        amount,
    }
}

/// 总额对得上，返回每个账户的钱。 / Balances of every account, once they add up to the supply.
fn audit(books: &Books) -> BTreeMap<Id, i64> {
    let balances: BTreeMap<_, _> = books
        .accounts
        .iter()
        .map(|(&id, account)| (id, account.balance))
        .collect();
    assert!(balances.values().all(|&balance| balance >= 0));
    let sum: i128 = balances.values().map(|&balance| i128::from(balance)).sum();
    assert_eq!(sum, i128::from(books.supply));
    balances
}

fn open(directory: &Path) -> Result<(Journal, Books), Status> {
    Journal::open(directory, "coins", 2, Rules::default())
}
fn file(directory: &Path) -> PathBuf {
    directory.join("coins.jsonl")
}
fn read(directory: &Path) -> Vec<u8> {
    std::fs::read(file(directory)).unwrap()
}
fn write(journal: &mut Journal, books: &mut Books, payments: &[Payment]) -> io::Result<()> {
    let entries: Vec<_> = payments
        .iter()
        .map(|&payment| books.post(0, payment).unwrap().unwrap())
        .collect();
    journal.append(&Batch::new(&entries, &books.writers, 1000))
}
/// 只有这一个文件的新目录。 / A new directory holding just this file.
fn holding(bytes: &[u8]) -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(file(directory.path()), bytes).unwrap();
    directory
}
fn damage(bytes: &[u8]) -> (u64, String) {
    match lines::load(bytes, "coins", 2, Vec::new(), 0) {
        Err(Trouble::Damaged(line, why)) => (line, why),
        Err(Trouble::Io(error)) => panic!("{error}"),
        Err(Trouble::Foreign(why)) => panic!("{why}"),
        Ok(loaded) => panic!("accepted {} payments", loaded.books.seq),
    }
}
/// 拒绝打开，文件一个字节都没动，旁边也没多出能当真的文件。
/// Refused, without changing a byte or leaving anything that could pass for a ledger.
fn refused(bytes: &[u8]) {
    let directory = holding(bytes);
    assert_eq!(
        open(directory.path()).err(),
        Some(Status::UNAVAILABLE),
        "{}",
        String::from_utf8_lossy(bytes)
    );
    assert_eq!(read(directory.path()), bytes);
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2);
}

const FIRST: [Payment; 3] = [
    Payment {
        reference: 1,
        debit: None,
        credit: Some(A),
        amount: 1000,
    },
    Payment {
        reference: 2,
        debit: Some(A),
        credit: Some(B),
        amount: 300,
    },
    Payment {
        reference: 3,
        debit: None,
        credit: Some(C),
        amount: 50,
    },
];
const SECOND: [Payment; 4] = [
    Payment {
        reference: 4,
        debit: Some(B),
        credit: Some(C),
        amount: 120,
    },
    Payment {
        reference: 5,
        debit: Some(A),
        credit: None,
        amount: 700,
    },
    Payment {
        reference: 6,
        debit: Some(C),
        credit: Some(A),
        amount: 170,
    },
    Payment {
        reference: 7,
        debit: None,
        credit: Some(B),
        amount: 9,
    },
];

/// 两批落了盘的账、第一批结束的位置，和记完每一笔以后的余额。
/// Two synced batches, where the first ends, and the balances after every payment.
fn two_batches() -> (Vec<u8>, usize, Vec<BTreeMap<Id, i64>>) {
    let directory = tempfile::tempdir().unwrap();
    let (mut journal, mut books) = open(directory.path()).unwrap();
    write(&mut journal, &mut books, &FIRST).unwrap();
    let first = read(directory.path()).len();
    write(&mut journal, &mut books, &SECOND).unwrap();
    let mut states = vec![BTreeMap::new()];
    let mut books = Books::default();
    for payment in FIRST.into_iter().chain(SECOND) {
        books.post(0, payment).unwrap().unwrap();
        states.push(audit(&books));
    }
    (read(directory.path()), first, states)
}

/// 打得开的话一定是记完前几笔的样子，返回是几笔；接着能记，再打开还对。
/// If it opens it must hold the first few payments exactly; it takes more, and reopens the same.
fn prefix(bytes: &[u8], states: &[BTreeMap<Id, i64>]) -> Option<usize> {
    let directory = holding(bytes);
    let (mut journal, mut books) = open(directory.path()).ok()?;
    let count = books.seq as usize;
    assert_eq!(audit(&books), states[count]);
    assert_eq!(books.seen.len(), count);
    write(&mut journal, &mut books, &[issue(900, A, 1)]).unwrap();
    let after = audit(&books);
    drop(journal);
    let (_, books) = open(directory.path()).unwrap();
    assert_eq!((books.seq as usize, audit(&books)), (count + 1, after));
    Some(count)
}

#[test]
fn a_power_cut_at_any_byte_keeps_every_whole_payment() {
    let (bytes, first, states) = two_batches();
    let whole = |len: usize| bytes[..len].iter().filter(|&&b| b == b'\n').count() - 2;
    for len in first..=bytes.len() {
        // 只差换行的那行是完整的。 / A line lacking only its line break is whole.
        let expected = whole((len + 1).min(bytes.len()));
        assert_eq!(prefix(&bytes[..len], &states), Some(expected), "{len}");
        if len % 5 != 0 {
            continue;
        }
        // 长度已经改了，内容没写进去：读出来是零。 / The length grew but the content reads as zeroes.
        let mut zeroed = bytes[..len].to_vec();
        zeroed.resize(bytes.len(), 0);
        assert_eq!(prefix(&zeroed, &states), Some(whole(len)), "{len}");
    }
    // 中间一段没写进去，后面同一批的写进去了。 / A hole with later lines of the same batch written.
    for from in (first..bytes.len() - 40).step_by(7) {
        let mut hole = bytes.clone();
        hole[from..from + 40].fill(0);
        assert_eq!(prefix(&hole, &states), Some(whole(from)), "{from}");
    }
}

#[test]
fn damage_anywhere_never_changes_the_money() {
    let (bytes, first, states) = two_batches();
    for at in 0..bytes.len() {
        for flip in [1, 0x20] {
            let mut broken = bytes.clone();
            broken[at] ^= flip;
            if let Some(count) = prefix_or_foreign(&broken, &states) {
                // 只有最后一行丢了换行才当成断电；校验和大小写不算坏。
                // Only a lost final line break passes for a power cut; the case of a checksum is
                // no damage.
                let last = at == bytes.len() - 1;
                assert_eq!(count, if last { 6 } else { 7 }, "{at}");
                assert!(last || flip == 0x20 && bytes[at].is_ascii_hexdigit());
            }
        }
        if at >= header() && at < first {
            // 落过盘的那批里有洞：后面还有新的一批，是坏了，不是断电。
            // A hole in a synced batch: another batch follows, so this is damage, not a power cut.
            let mut hole = bytes.clone();
            hole[at] = 0;
            refused(&hole);
            let line = 1 + bytes[..at].iter().filter(|&&b| b == b'\n').count() as u64;
            assert_eq!(damage(&hole).0, line);
        }
    }
    // 整行丢了、重复了、换了顺序，校验和都对，序号不对。
    // Whole lines lost, repeated or swapped: the checksums hold but the numbers do not.
    let lines: Vec<_> = bytes.split_inclusive(|&b| b == b'\n').collect();
    let joined = |order: &[usize]| {
        order
            .iter()
            .flat_map(|&i| lines[i].to_vec())
            .collect::<Vec<_>>()
    };
    refused(&joined(&[0, 1, 2, 4, 5, 6, 7, 8]));
    refused(&joined(&[0, 1, 2, 3, 3, 4, 5, 6, 7, 8]));
    refused(&joined(&[0, 1, 3, 2, 4, 5, 6, 7, 8]));
    assert_eq!(damage(&joined(&[0, 1, 2, 4, 5])).0, 4);
}
fn header() -> usize {
    lines::header("coins", 2, 2).len()
}
fn prefix_or_foreign(bytes: &[u8], states: &[BTreeMap<Id, i64>]) -> Option<usize> {
    let directory = holding(bytes);
    if open(directory.path()).is_err() {
        assert_eq!(read(directory.path()), bytes);
        return None;
    }
    prefix(bytes, states)
}

#[test]
fn the_file_format_stays_readable() {
    let directory = tempfile::tempdir().unwrap();
    let (mut journal, mut books) = open(directory.path()).unwrap();
    let shop = books.writer("shop");
    let entries = [
        books.post(0, issue(11, A, 15)).unwrap().unwrap(),
        books.post(shop, give(11, A, B, 4)).unwrap().unwrap(),
    ];
    journal
        .append(&Batch::new(&entries, &books.writers, 1_766_500_000))
        .unwrap();
    // 发布过的样子，读不了它就读不了玩家的钱。 / As released: failing to read this loses players' money.
    let released = concat!(
        "bamboo-ledger-v2 coins 2\n",
        "{\"snapshot\":0,\"supply\":0,\"accounts\":0,\"seen\":0,\"crc\":\"524639b0\"}\n",
        "{\"seq\":1,\"at\":1766500000,\"reference\":11,\"debit\":null,\"credit\":[0,7],\"amount\":15,\"crc\":\"fe90da4e\"}\n",
        "{\"seq\":2,\"by\":\"shop\",\"reference\":11,\"debit\":[0,7],\"credit\":[1,2],\"amount\":4,\"crc\":\"b878548b\"}\n",
    );
    assert_eq!(String::from_utf8(read(directory.path())).unwrap(), released);
    let fingerprint = give(11, A, B, 4).fingerprint();
    assert_eq!(fingerprint, 9_044_877_325_919_322_746);
}

fn v1(payments: &[Payment]) -> Vec<u8> {
    let mut text = lines::header("coins", 2, 1);
    for payment in payments {
        let id = |id: Option<Id>| id.map_or("null".into(), |(a, b)| format!("[{a},{b}]"));
        text += &format!(
            "{{\"reference\":{},\"debit\":{},\"credit\":{},\"amount\":{}}}\n",
            payment.reference,
            id(payment.debit),
            id(payment.credit),
            payment.amount
        );
    }
    text.into_bytes()
}

#[test]
fn an_old_ledger_is_upgraded_and_kept() {
    let states = two_batches().2;
    let all: Vec<_> = FIRST.into_iter().chain(SECOND).collect();
    let old = v1(&all);
    let last = v1(&all[..6]).len();
    for len in last..=old.len() {
        for zeroes in [false, true] {
            let mut bytes = old[..len].to_vec();
            if zeroes {
                bytes.resize(old.len(), 0);
            }
            let directory = holding(&bytes);
            let (mut journal, mut books) = open(directory.path()).unwrap();
            let whole = len == old.len() || len == old.len() - 1 && !zeroes;
            let count = if whole { 7 } else { 6 };
            assert_eq!(
                (books.seq, audit(&books)),
                (count, states[count as usize].clone())
            );
            let kept = directory.path().join(format!("coins.jsonl.{count}.old"));
            assert_eq!(std::fs::read(&kept).unwrap(), bytes);
            // 旧的请求号还认得。 / Old references are still known.
            assert_eq!(books.post(0, FIRST[1]).unwrap().err(), Some(2));
            assert_eq!(books.post(0, issue(2, A, 5)).err(), Some(Status::REFUSED));
            write(&mut journal, &mut books, &[take(8, B, 9)]).unwrap();
            drop(journal);
            let (_, again) = open(directory.path()).unwrap();
            assert_eq!((again.seq, audit(&again)), (count + 1, audit(&books)));
            assert_eq!(again.seen, books.seen);
            assert_eq!(std::fs::read(&kept).unwrap(), bytes);
        }
    }
    // 中间坏了：说出第几行，不升级，不动文件。 / Damage in the middle names its line and changes nothing.
    let text = String::from_utf8(old.clone()).unwrap();
    for (broken, line) in [
        (text.replacen("\"amount\":300", "\"amount\":3x0", 1), 3),
        (text.replacen("\"amount\":300", "\"amount\":3000", 1), 3),
        (text.replacen("\"reference\":3", "\"reference\":1", 1), 4),
        (text.replacen("\"amount\":300", "\"amount\":3\0\0", 1), 3),
        (text.replacen("\"amount\":9}", "\"amount\":-9}", 1), 8),
        (text.replacen('\n', "\n\n", 1), 2),
        // 倒数第二行的换行没了，它可是落过盘的。 / The line break lost here belongs to a synced line.
        (text.replacen("170}\n", "170}\0", 1), 7),
    ] {
        assert_ne!(broken, text);
        refused(broken.as_bytes());
        assert_eq!(damage(broken.as_bytes()).0, line, "{broken}");
    }
    // 升级时写不下：旧文件还在，下次再来。 / No room to upgrade: the old file stays for next time.
    let directory = holding(&old);
    let rules = Rules::default();
    rules.faults.plan(|step, len| match step {
        Step::WriteNew => Ok(len / 2),
        _ => Ok(len),
    });
    assert!(Journal::open(directory.path(), "coins", 2, rules).is_err());
    assert_eq!(read(directory.path()), old);
    assert_eq!(audit(&open(directory.path()).unwrap().1), states[7]);
}

#[test]
fn the_wrong_file_is_never_taken_over() {
    let (bytes, ..) = two_batches();
    let directory = holding(&bytes);
    let open_as = |name, decimals| {
        Journal::open(directory.path(), name, decimals, Rules::default()).map(|_| ())
    };
    assert_eq!(open_as("coins", 1), Err(Status::INVALID));
    let held = open(directory.path()).unwrap();
    assert_eq!(open_as("coins", 2), Err(Status::REFUSED));
    drop(held);
    assert_eq!(open_as("coins", 2), Ok(()));
    let newer = String::from_utf8(bytes.clone())
        .unwrap()
        .replacen("-v2 ", "-v3 ", 1);
    std::fs::write(file(directory.path()), &newer).unwrap();
    assert_eq!(open_as("coins", 2), Err(Status::INVALID));
    assert_eq!(read(directory.path()), newer.as_bytes());

    // 快照本身坏了，截到哪里都不能当成一本空账。 / A damaged snapshot must never pass for an empty ledger.
    let (mut journal, _) = {
        std::fs::write(file(directory.path()), &bytes).unwrap();
        open(directory.path()).unwrap()
    };
    journal.shorten(Vec::new(), 1000).unwrap();
    drop(journal);
    let short = read(directory.path());
    for len in 16..short.len() - 1 {
        assert!(open(holding(&short[..len]).path()).is_err(), "{len}");
        let mut zeroed = short[..len].to_vec();
        zeroed.resize(short.len(), 0);
        assert!(open(holding(&zeroed).path()).is_err(), "{len}");
        // 只坏一个字节，说得出是哪一行，不是笼统一句「快照没有结尾」。
        // With a single bad byte it names that line rather than a missing end.
        if len >= header() {
            let mut hole = short.clone();
            hole[len] = 0;
            let line = 1 + short[..len].iter().filter(|&&b| b == b'\n').count() as u64;
            assert_eq!(damage(&hole).0, line);
        }
    }
    // 正在用的不见了，只剩换下来的旧文件：不能从零开始。
    // The current file is gone and only a replaced one remains: do not start from nothing.
    for lost in [None, Some(&b""[..])] {
        match lost {
            None => std::fs::remove_file(file(directory.path())).unwrap(),
            Some(bytes) => std::fs::write(file(directory.path()), bytes).unwrap(),
        }
        assert_eq!(open_as("coins", 2), Err(Status::UNAVAILABLE));
    }
    // 建到一半断电的还没有账。 / One cut short while being created has no payments yet.
    for start in ["", "bamboo-ledger-v1 co", "\0\0\0"] {
        assert_eq!(open(holding(start.as_bytes()).path()).unwrap().1.seq, 0);
    }
}

fn ledger(directory: &Path, rules: Rules) -> Arc<Ledger> {
    Ledger::open(directory, "coins", 2, rules).unwrap()
}
fn close(ledger: &Ledger) {
    ledger.close();
    ledger.finish();
}
fn balances(ledger: &Ledger) -> BTreeMap<Id, i64> {
    ledger.read(|books| audit(books)).unwrap()
}
fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_full_disk_stops_payments_and_loses_none() {
    for step in [Step::Append, Step::Sync] {
        let directory = tempfile::tempdir().unwrap();
        let rules = Rules::default();
        let faults = rules.faults.clone();
        let bank = ledger(directory.path(), rules);
        bank.post("", issue(1, A, 500)).unwrap();
        bank.sync().unwrap();
        let safe = balances(&bank);
        faults.plan(move |at, len| match at {
            at if at != step => Ok(len),
            Step::Append => Ok(len.min(100)),
            _ => Err(io::ErrorKind::StorageFull.into()),
        });
        bank.post("", give(2, A, B, 200)).unwrap();
        bank.post("", issue(3, C, 70)).unwrap();
        assert_eq!(bank.sync(), Err(Status::UNAVAILABLE));
        // 内存里的还读得到，但不再收新的。 / Memory can still be read, but nothing new is taken.
        let ahead = balances(&bank);
        assert_ne!(ahead, safe);
        assert_eq!(bank.post("", issue(4, C, 1)), Err(Status::UNAVAILABLE));
        assert_eq!(balances(&bank), ahead);
        // 这时断电：盘上是整笔整笔的，不会只扣不加。 / Losing power now leaves whole payments only.
        for _ in 0..50 {
            let (_, books) = open(holding(&read(directory.path())).path()).unwrap();
            let found = audit(&books);
            assert!((1..=3).contains(&books.seq), "{found:?}");
            assert_eq!(found[&A] + found.get(&B).copied().unwrap_or_default(), 500);
        }
        // 腾出地方就接着记，一笔不少也不多。 / With room again it goes on, nothing lost or doubled.
        faults.heal();
        until("recovery", || bank.sync().is_ok());
        assert_eq!(bank.post("", give(2, A, B, 200)), Ok(2));
        assert_eq!(bank.post("", issue(4, C, 1)), Ok(4));
        let last = balances(&bank);
        close(&bank);
        assert_eq!(bank.post("", issue(5, C, 1)), Err(Status::UNAVAILABLE));
        assert_eq!(audit(&open(directory.path()).unwrap().1), last);

        // 到关服也没好：盘上停在最后一次落盘的样子，不卡关服。
        // Still broken at shutdown: the disk keeps the last synced state and shutdown is not held up.
        let rules = Rules::default();
        let faults = rules.faults.clone();
        let bank = ledger(directory.path(), rules);
        faults.plan(move |at, len| match at {
            at if at != step => Ok(len),
            // 前一笔整个写进去了，后一笔只有一半。 / The first payment fits whole, the second only in part.
            Step::Append => Ok(len - 20),
            _ => Err(io::ErrorKind::StorageFull.into()),
        });
        bank.post("", issue(6, A, 9)).unwrap();
        bank.post("", issue(7, A, 9)).unwrap();
        let start = Instant::now();
        close(&bank);
        assert!(start.elapsed() < Duration::from_secs(2));
        assert_eq!(audit(&open(directory.path()).unwrap().1), last);
    }
}

#[test]
fn payments_never_wait_for_the_disk() {
    let directory = tempfile::tempdir().unwrap();
    let rules = Rules::default();
    let faults = rules.faults.clone();
    let bank = ledger(directory.path(), rules);
    let (stuck, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    faults.plan(move |step, len| {
        if step == Step::Sync {
            stuck.send(()).unwrap();
            let _ = released.recv();
        }
        Ok(len)
    });
    bank.post("", issue(1, A, 1)).unwrap();
    waiting.recv_timeout(Duration::from_secs(20)).unwrap();
    // 盘卡在落盘上，这时记账、读余额、看排行都照常。
    // The disk hangs in a sync; posting, reading and ranking all go on.
    std::thread::scope(|scope| {
        for island in 0..4u64 {
            let bank = &bank;
            scope.spawn(move || {
                for i in 0..500 {
                    bank.post("", issue(2 + island * 500 + i, (island, 1), 2))
                        .unwrap();
                    bank.read(|books| books.top(0, 10)).unwrap();
                }
            });
        }
    });
    assert_eq!(balances(&bank).values().sum::<i64>(), 4001);
    let synced = std::thread::scope(|scope| {
        let waiter = scope.spawn(|| bank.sync());
        std::thread::sleep(Duration::from_millis(20));
        assert!(!waiter.is_finished(), "nothing is on disk yet");
        drop(release);
        waiter.join().unwrap()
    });
    assert_eq!(synced, Ok(()));
    let (_, books) = open(holding(&read(directory.path())).path()).unwrap();
    assert_eq!((books.seq, books.supply), (2001, 4001));
    close(&bank);
}

/// 盘彻底没反应也要能关服。 / Shutdown gets through even when the disk never answers.
#[test]
fn a_hung_disk_does_not_hold_shutdown_forever() {
    let directory = tempfile::tempdir().unwrap();
    let rules = Rules::default();
    let faults = rules.faults.clone();
    let bank = ledger(directory.path(), rules);
    let (release, released) = mpsc::channel::<()>();
    faults.plan(move |step, len| {
        if step == Step::Sync {
            let _ = released.recv();
        }
        Ok(len)
    });
    bank.post("", issue(1, A, 1)).unwrap();
    // 等落盘的后台任务也不会永远占着线程。 / Nor does a task waiting for the disk keep its thread.
    assert_eq!(bank.sync(), Err(Status::UNAVAILABLE));
    let start = Instant::now();
    close(&bank);
    let once = start.elapsed();
    close(&bank);
    assert!(
        start.elapsed() < once + Duration::from_secs(1),
        "waited twice"
    );
    assert!(once < Duration::from_secs(10));
    assert_eq!(bank.post("", issue(2, A, 1)), Err(Status::UNAVAILABLE));
    drop(release);
    until("the writer", || {
        let copy = holding(&read(directory.path()));
        open(copy.path()).unwrap().1.supply == 1
    });
}

/// 关服那一刻还在付款：说收下了的都在盘上，说没收的都不在。
/// Paying right while closing: whatever was accepted is on disk and whatever was refused is not.
#[test]
fn closing_never_accepts_a_payment_it_does_not_write() {
    for _ in 0..200 {
        let directory = tempfile::tempdir().unwrap();
        let bank = ledger(directory.path(), Rules::default());
        let accepted = std::thread::scope(|scope| {
            let payer = scope.spawn(|| {
                (1..)
                    .take_while(|&n| bank.post("", issue(n, A, 1)).is_ok())
                    .count()
            });
            std::thread::sleep(Duration::from_micros(300));
            close(&bank);
            payer.join().unwrap()
        });
        let (_, books) = open(directory.path()).unwrap();
        assert_eq!(
            (books.seq, books.supply),
            (accepted as u64, accepted as i64)
        );
    }
}

#[test]
fn islands_moving_money_at_once_keep_the_total() {
    let directory = tempfile::tempdir().unwrap();
    let rules = Rules {
        recent: 200,
        least: 300,
        ..Default::default()
    };
    let faults = rules.faults.clone();
    let bank = ledger(directory.path(), rules);
    let people: Vec<Id> = (1..=6).map(|n| (n, n)).collect();
    for (i, &id) in people.iter().enumerate() {
        bank.post("", issue(1 + i as u64, id, 1000)).unwrap();
    }
    bank.sync().unwrap();
    /// 断言失败、提前退出时也叫停检查线程，不然 `scope` 一直等它。
    /// Stops the checking thread on a failed assertion too, or `scope` would wait for it forever.
    struct Stop<'a>(&'a AtomicBool);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Relaxed);
        }
    }
    let running = AtomicBool::new(true);
    std::thread::scope(|scope| {
        let _stop = Stop(&running);
        let islands: Vec<_> = (0..4u64)
            .map(|island| {
                let (bank, people) = (&bank, &people);
                scope.spawn(move || {
                    let mut random = island + 1;
                    for i in 0..5000u64 {
                        random = random
                            .wrapping_mul(6_364_136_223_846_793_005)
                            .wrapping_add(1);
                        let pick = |shift: u32| people[(random >> shift) as usize % people.len()];
                        let (from, to) = (pick(33), pick(43));
                        let amount = (random >> 53) as i64 % 400 + 1;
                        let payment = give(100 + island * 10_000 + i, from, to, amount);
                        match bank.post("", payment) {
                            Ok(seq) => {
                                // 重复请求不再动钱。 / Repeating it moves nothing.
                                assert_eq!(bank.post("", payment), Ok(seq));
                            }
                            Err(status) => assert_eq!(
                                status,
                                if from == to {
                                    Status::INVALID
                                } else {
                                    Status::REFUSED
                                }
                            ),
                        }
                        if i % 64 == 0 {
                            assert_eq!(balances(bank).values().sum::<i64>(), 6000);
                        }
                    }
                })
            })
            .collect();
        // 进程随时可能没了：那一刻的文件打得开，总额不变。
        // The process may vanish at any time: the file at that moment opens with the same total.
        scope.spawn(|| {
            while running.load(Ordering::Relaxed) {
                let (_, books) = open(holding(&read(directory.path())).path()).unwrap();
                assert_eq!(audit(&books).values().sum::<i64>(), 6000);
            }
        });
        for island in islands {
            island.join().unwrap();
        }
        bank.sync().unwrap();
    });
    let last = balances(&bank);
    let seq = bank.read(|books| books.seq).unwrap();
    close(&bank);
    assert!(
        faults.take_log().contains(&Step::Replace),
        "the file was never replaced meanwhile"
    );
    let (_, books) = open(directory.path()).unwrap();
    assert_eq!((books.seq, audit(&books)), (seq, last));
}

#[test]
fn a_crash_at_any_step_of_replacing_the_file_keeps_the_money() {
    let (bytes, _, states) = two_batches();
    let rules = || Rules {
        recent: 3,
        ..Default::default()
    };
    let shorten = |directory: &Path, rules: &Rules| {
        let (mut journal, _) = Journal::open(directory, "coins", 2, rules.clone()).unwrap();
        rules.faults.take_log();
        let done = journal.shorten(Vec::new(), 2000).is_ok();
        (journal, done)
    };
    let clean = rules();
    let directory = holding(&bytes);
    let (journal, done) = shorten(directory.path(), &clean);
    assert!(done);
    let steps = clean.faults.take_log();
    // 新的先落盘，旧的留好，再顶掉。 / The new one is on disk and the old one kept before it takes over.
    let at = |step| steps.iter().position(|&s| s == step).unwrap();
    assert!(at(Step::WriteNew) < at(Step::SyncNew));
    assert!(at(Step::SyncNew) < at(Step::KeepOld));
    assert!(at(Step::KeepOld) < at(Step::SyncDirectory));
    assert!(at(Step::SyncDirectory) < at(Step::Replace));
    drop(journal);
    let short = read(directory.path());
    assert!(short.starts_with(lines::header("coins", 2, 2).as_bytes()));
    let known = open(directory.path()).unwrap().1.seen;
    let mut known: Vec<_> = known.values().map(|seen| seen.seq).collect();
    known.sort_unstable();
    assert_eq!(known, [5, 6, 7], "exactly the latest three references");
    let old = directory.path().join("coins.jsonl.7.old");
    assert_eq!(std::fs::read(&old).unwrap(), bytes);

    for at in 0..steps.len() {
        for forever in [true, false] {
            // `forever`：从这一步起什么都做不成，等于进程没了。否则只坏这一步。
            // With `forever` nothing works from this step on, as if the process were gone; otherwise
            // only this step fails.
            for half in [false, true] {
                let rules = rules();
                let directory = holding(&bytes);
                let mut seen = 0;
                let faults = rules.faults.clone();
                let (mut journal, mut books) =
                    Journal::open(directory.path(), "coins", 2, rules).unwrap();
                faults.plan(move |_, len| {
                    seen += 1;
                    if seen <= at || !forever && seen > at + 1 {
                        Ok(len)
                    } else if half && len > 1 && seen == at + 1 {
                        Ok(len / 2)
                    } else {
                        Err(io::Error::other("gone"))
                    }
                });
                let _ = journal.shorten(Vec::new(), 2000);
                if forever {
                    drop(journal);
                    let (mut journal, mut books) = open(directory.path()).unwrap();
                    assert_eq!(audit(&books), states[7], "step {at}");
                    assert_eq!(books.post(0, SECOND[3]).unwrap().err(), Some(7));
                    write(&mut journal, &mut books, &[issue(50, A, 4)]).unwrap();
                    drop(journal);
                    assert_eq!(audit(&open(directory.path()).unwrap().1), audit(&books));
                } else {
                    // 没换成也接着用旧的。 / A failed replacement goes on with the old file.
                    faults.heal();
                    write(&mut journal, &mut books, &[issue(50, A, 4)]).unwrap();
                    drop(journal);
                    let (_, again) = open(directory.path()).unwrap();
                    assert_eq!((again.seq, audit(&again)), (8, audit(&books)), "step {at}");
                }
            }
        }
    }
}

#[test]
fn a_name_change_that_is_not_on_disk_yet_does_not_count_as_written() {
    let (bytes, ..) = two_batches();
    let directory = holding(&bytes);
    let rules = Rules::default();
    let faults = rules.faults.clone();
    let (mut journal, mut books) = Journal::open(directory.path(), "coins", 2, rules).unwrap();
    journal.shorten(Vec::new(), 2000).unwrap();
    // 新名字还没落盘，断电会回到旧文件，这时记的账就没了，所以不能说写成了。
    // Until the new name is on disk a power cut brings back the old file without this payment.
    faults.plan(|step, len| match step {
        Step::SyncDirectory => Err(io::Error::other("busy")),
        _ => Ok(len),
    });
    let entry = books.post(0, issue(50, A, 4)).unwrap().unwrap();
    let batch = Batch::new(&[entry], &[], 1000);
    assert!(journal.append(&batch).is_err());
    faults.heal();
    journal.append(&batch).unwrap();
    drop(journal);
    let (_, again) = open(directory.path()).unwrap();
    assert_eq!((again.seq, audit(&again)), (8, audit(&books)));
}

#[test]
fn the_total_never_overflows() {
    let mut books = Books::default();
    assert!(books.post(0, issue(1, A, i64::MAX - 5)).unwrap().is_ok());
    assert_eq!(books.post(0, issue(2, B, 6)).err(), Some(Status::REFUSED));
    assert_eq!(books.post(0, issue(2, A, 6)).err(), Some(Status::REFUSED));
    assert!(books.post(0, issue(2, B, 5)).unwrap().is_ok());
    assert_eq!(books.supply, i64::MAX);
    // 总额满了照样能转，转不出范围。 / Transfers still work at the limit and stay within it.
    assert!(books.post(0, give(3, A, B, i64::MAX - 5)).unwrap().is_ok());
    assert_eq!(audit(&books)[&B], i64::MAX);
    assert_eq!(books.post(0, issue(4, C, 1)).err(), Some(Status::REFUSED));
    for wrong in [
        issue(5, A, 0),
        issue(5, A, i64::MIN),
        issue(0, A, 1),
        issue(5, (0, 0), 1),
        give(5, B, B, 1),
        take(5, (0, 0), 1),
    ] {
        assert_eq!(books.post(0, wrong).err(), Some(Status::INVALID));
    }
    assert_eq!(books.seq, 3);
    audit(&books);
}

#[test]
fn every_plugin_has_its_own_references() {
    let directory = tempfile::tempdir().unwrap();
    let bank = ledger(directory.path(), Rules::default());
    for (plugin, seq) in [("", 1), ("shop", 2), ("jobs", 3)] {
        assert_eq!(bank.post(plugin, issue(1, A, 10)), Ok(seq));
        assert_eq!(bank.post(plugin, issue(1, A, 10)), Ok(seq));
        assert_eq!(bank.post(plugin, issue(1, A, 11)), Err(Status::REFUSED));
    }
    assert_eq!(balances(&bank)[&A], 30);
    close(&bank);
    let bank = ledger(directory.path(), Rules::default());
    // 装载次序变了，号还是各人的。 / Still each their own after posting in another order.
    for (plugin, seq) in [("jobs", 3), ("", 1), ("shop", 2)] {
        assert_eq!(bank.post(plugin, issue(1, A, 10)), Ok(seq));
    }
    assert_eq!(balances(&bank)[&A], 30);
    close(&bank);
}

#[test]
fn a_long_ledger_becomes_short_and_forgets_only_old_references() {
    let directory = tempfile::tempdir().unwrap();
    let rules = || Rules {
        recent: 50,
        least: 100,
        ..Default::default()
    };
    let bank = ledger(directory.path(), rules());
    for reference in 1..=400 {
        let plugin = if reference % 3 == 0 { "shop" } else { "" };
        bank.post(plugin, issue(reference, A, 1)).unwrap();
        if reference % 40 == 0 {
            bank.sync().unwrap();
        }
    }
    bank.sync().unwrap();
    until("the shorter file", || {
        bank.read(|books| books.seen.len() < 200).unwrap()
    });
    let known = bank.read(|books| books.seen.clone()).unwrap();
    assert!(known.len() >= 50);
    assert_eq!(balances(&bank)[&A], 400);
    // 忘掉的号可以再用，记得的不行。 / Forgotten references work again, remembered ones do not.
    assert_eq!(bank.post("", issue(400, A, 1)), Ok(400));
    assert_eq!(bank.post("", issue(1, A, 1)), Ok(401));
    close(&bank);
    let olds = || {
        let names = std::fs::read_dir(directory.path()).unwrap();
        names
            .filter(|n| {
                n.as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|e| e == "old")
            })
            .count()
    };
    assert!(olds() >= 1);
    let (_, books) = open(directory.path()).unwrap();
    assert_eq!((books.seq, audit(&books)[&A]), (401, 401));
    // 最近五十笔一个不少。 / None of the latest fifty is missing.
    for (key, seen) in known.iter().filter(|(_, seen)| seen.seq > 351) {
        assert_eq!(books.seen.get(key), Some(seen));
    }
}

#[test]
fn a_payment_made_while_the_file_is_replaced_is_remembered() {
    let directory = tempfile::tempdir().unwrap();
    let rules = Rules {
        recent: 10,
        least: 20,
        ..Default::default()
    };
    let faults = rules.faults.clone();
    let bank = ledger(directory.path(), rules);
    let (reached, replacing) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    faults.plan(move |step, len| {
        if step == Step::Replace {
            let _ = reached.send(());
            let _ = released.recv();
        }
        Ok(len)
    });
    for reference in 1..=40 {
        bank.post("", issue(reference, A, 1)).unwrap();
    }
    replacing.recv_timeout(Duration::from_secs(20)).unwrap();
    assert_eq!(bank.post("", issue(99, A, 5)), Ok(41));
    drop(release);
    until("the shorter file", || {
        bank.read(|books| books.seen.len()).unwrap() < 20
    });
    // 忘旧号的时候没把刚记的也忘了，不然这一笔会付两次。
    // Forgetting old numbers must not forget this one, or it would be paid twice.
    assert_eq!(bank.post("", issue(99, A, 5)), Ok(41));
    let last = balances(&bank);
    assert_eq!(last[&A], 45);
    close(&bank);
    assert_eq!(audit(&open(directory.path()).unwrap().1), last);
}

#[test]
fn references_are_kept_for_their_whole_time() {
    const DAY: i64 = 24 * 3600;
    let mut history = lines::History::new();
    // 每天一百笔，记四十天。 / A hundred payments a day for forty days.
    for day in 0..40 {
        for hour in 0..24 {
            history.latest += 4;
            history.note(history.latest - 3, day * DAY + hour * 3600);
        }
    }
    let now = 40 * DAY;
    let from = history.keep_from(1 << 20, now - 30 * DAY);
    assert!((9 * 96 + 1..=10 * 96 + 1).contains(&from), "{from}");
    assert_eq!(history.keep_from(100, now - 30 * DAY), history.latest - 99);
    assert_eq!(history.keep_from(1 << 20, now + DAY), history.latest + 1);
    // 时钟往回拨过，只会多记，不会少记。 / A clock set back only keeps more, never less.
    let mut odd = lines::History::new();
    for (seq, at) in [(1, 100 * DAY), (2, 5 * DAY), (3, 6 * DAY)] {
        odd.latest = seq;
        odd.note(seq, at);
    }
    assert_eq!(odd.keep_from(1 << 20, 50 * DAY), 1);
    // 忘掉一段以后，留下的还知道自己的时间。 / What remains still knows its age.
    history.forget(from);
    assert_eq!(history.keep_from(1 << 20, now - 30 * DAY), from);
    let later = history.keep_from(1 << 20, now - 20 * DAY);
    assert!((19 * 96..=20 * 96 + 1).contains(&later), "{later}");
}

#[test]
fn the_ranking_follows_every_payment() {
    let mut books = Books::default();
    let mut random = 5u64;
    for reference in 1..=3000 {
        random = random
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        let pick = |shift: u32| ((random >> shift) % 40 + 1, 0);
        let amount = (random >> 50) as i64 % 100 + 1;
        let _ = books.post(
            0,
            match reference % 3 {
                0 => issue(reference, pick(20), amount),
                1 => give(reference, pick(20), pick(30), amount),
                _ => take(reference, pick(20), amount),
            },
        );
        if reference == 1000 {
            books.top(0, 1);
        }
    }
    let ranked: Vec<_> = books
        .top(0, 100)
        .iter()
        .map(|r| (r.player, r.balance))
        .collect();
    let mut expected: Vec<_> = audit(&books).into_iter().collect();
    expected.sort_by_key(|&(id, balance)| (std::cmp::Reverse(balance), id));
    let id = |uuid: crate::abi::Uuid| (uuid.high, uuid.low);
    assert_eq!(
        ranked.iter().map(|&(p, b)| (id(p), b)).collect::<Vec<_>>(),
        expected
    );
    let page: Vec<_> = books.top(10, 5).iter().map(|r| r.balance).collect();
    assert_eq!(
        page,
        expected[10..15].iter().map(|e| e.1).collect::<Vec<_>>()
    );
    assert!(books.top(1000, 5).is_empty());
}

fn beside(directory: &Path, suffix: &str) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(directory).unwrap();
    let mut paths: Vec<_> = entries.map(|entry| entry.unwrap().path()).collect();
    paths.retain(|path| path.to_str().unwrap().ends_with(suffix));
    paths.sort();
    paths
}

/// 恢复过备份，序号一样、账不一样的旧文件已经在了：两份都留。
/// After a restored backup an older file has the same number but other payments: both are kept.
#[test]
fn files_already_kept_are_never_replaced() {
    let (bytes, first, _) = two_batches();
    let directory = holding(&bytes);
    let other = directory.path().join("coins.jsonl.7.old");
    std::fs::write(&other, "another history").unwrap();
    for _ in 0..2 {
        std::fs::write(file(directory.path()), &bytes).unwrap();
        let (mut journal, _) = open(directory.path()).unwrap();
        journal.shorten(Vec::new(), 2000).unwrap();
    }
    assert_eq!(std::fs::read(&other).unwrap(), b"another history");
    let kept: Vec<_> = beside(directory.path(), ".old")
        .iter()
        .map(|path| std::fs::read(path).unwrap())
        .collect();
    assert_eq!(kept.iter().filter(|&kept| *kept == bytes).count(), 2);
    assert_eq!(kept.len(), 3);

    // 同一秒里截两次尾巴，也是两份。 / Two tails cut within the same second are two files as well.
    for n in 1..=2 {
        std::fs::write(file(directory.path()), &bytes[..first + 10 + n]).unwrap();
        open(directory.path()).unwrap();
        let mut torn = beside(directory.path(), ".torn");
        torn.retain(|path| std::fs::read(path).unwrap() == bytes[first..first + 10 + n]);
        assert_eq!(torn.len(), 1, "{n}");
    }
    assert_eq!(beside(directory.path(), ".torn").len(), 2);
}

#[cfg(unix)]
#[test]
fn a_private_ledger_stays_private() {
    use std::os::unix::fs::PermissionsExt;
    let (bytes, first, _) = two_batches();
    let old = v1(&FIRST);
    for bytes in [&old[..], &bytes[..first + 10], &bytes] {
        let directory = holding(bytes);
        let private = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(file(directory.path()), private).unwrap();
        let (mut journal, _) = open(directory.path()).unwrap();
        journal.shorten(Vec::new(), 2000).unwrap();
        for path in std::fs::read_dir(directory.path()).unwrap() {
            let path = path.unwrap().path();
            let mode = path.metadata().unwrap().permissions().mode() & 0o777;
            let lock = path.extension().is_some_and(|end| end == "lock");
            assert!(lock || mode == 0o600, "{} {mode:o}", path.display());
        }
    }
}

/// 建账本时断了电，再开时换到一半又断：还没有账，不能从此打不开。
/// Cut short while being created and again while starting over: there are no payments, and it must
/// not stay closed for good.
#[test]
fn an_empty_ledger_survives_two_power_cuts() {
    for step in [Step::WriteNew, Step::SyncNew, Step::KeepOld, Step::Replace] {
        let directory = holding(b"bamboo-ledger-v1 co");
        let rules = Rules::default();
        rules.faults.plan(move |at, len| {
            if at == step {
                return Err(io::Error::other("gone"));
            }
            Ok(len)
        });
        let _ = Journal::open(directory.path(), "coins", 2, rules);
        assert_eq!(
            open(directory.path()).map(|(_, books)| books.seq),
            Ok(0),
            "{step:?}"
        );
    }
}

/// 1.3 的服务端锁着账本自己：不能在它脚下把文件换掉。
/// A server before 1.4 locks the ledger itself: its file must not be replaced underneath it.
#[test]
fn a_ledger_an_older_server_uses_is_left_alone() {
    let old = v1(&FIRST);
    let directory = holding(&old);
    let mut options = std::fs::OpenOptions::new();
    // Windows 上只能追加的文件锁不了。 / Windows cannot lock a file opened for appending only.
    let held = options
        .read(true)
        .append(true)
        .open(file(directory.path()))
        .unwrap();
    held.try_lock().unwrap();
    assert_eq!(open(directory.path()).err(), Some(Status::REFUSED));
    assert!(beside(directory.path(), ".old").is_empty());
    drop(held);
    assert_eq!(read(directory.path()), old);
    assert_eq!(open(directory.path()).unwrap().1.seq, 3);
}
