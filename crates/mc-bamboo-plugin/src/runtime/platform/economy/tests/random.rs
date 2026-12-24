//! 随机乱来，再和一份只按文档写的参照账对照：付款、重复付款、几座岛同时付、盘写不进去、任何一步
//! 断电。落了盘的一笔不能少，没收下的一笔不能多。
//!
//! Random abuse checked against reference accounts written from the documentation alone: payments,
//! repeats, several islands at once, a failing disk and a power cut at any step. Nothing known to be
//! on disk may go missing, and nothing that was refused may appear.
use super::*;
use std::{collections::HashMap, sync::atomic::AtomicU64};

struct Random(u64);
impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) % n
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

const PLUGINS: [&str; 3] = ["", "shop", "jobs"];

/// 收下的每一笔，按交易序号排。 / Every accepted payment in order of its number.
#[derive(Clone, Default)]
struct Model {
    log: Vec<(&'static str, Payment)>,
    money: HashMap<Id, i64>,
    used: HashMap<(&'static str, u64), usize>,
}
impl Model {
    fn replay(log: &[(&'static str, Payment)]) -> Self {
        let mut model = Self::default();
        for &(plugin, payment) in log {
            assert_eq!(model.fresh(payment), Ok(()), "{payment:?}");
            model.accept(plugin, payment);
        }
        model
    }
    fn fresh(&self, p: Payment) -> Result<(), Status> {
        if p.amount < 1 || p.reference == 0 || p.debit == p.credit {
            return Err(Status::INVALID);
        }
        match p.debit {
            Some(from) if self.money.get(&from).copied().unwrap_or(0) < p.amount => {
                Err(Status::REFUSED)
            }
            _ => Ok(()),
        }
    }
    fn accept(&mut self, plugin: &'static str, p: Payment) {
        if let Some(from) = p.debit {
            *self.money.get_mut(&from).unwrap() -= p.amount;
        }
        if let Some(to) = p.credit {
            *self.money.entry(to).or_default() += p.amount;
        }
        self.log.push((plugin, p));
        self.used.insert((plugin, p.reference), self.log.len());
    }
    /// 付一次，核对答复。号太旧的，记得和忘了都算对。
    /// Pay once and check the answer. A reference that is old enough may be known or forgotten.
    fn pay(&mut self, bank: &Ledger, plugin: &'static str, p: Payment, recent: u64, broken: bool) {
        let answer = bank.post(plugin, p);
        if answer == Err(Status::UNAVAILABLE) {
            assert!(broken, "refused although the disk works");
            return;
        }
        let latest = self.log.len();
        if let Some(&seq) = self.used.get(&(plugin, p.reference)) {
            let same = self.log[seq - 1].1 == p;
            let known = if same {
                Ok(seq as u64)
            } else {
                Err(Status::REFUSED)
            };
            if answer == known || seq as u64 + recent > latest as u64 {
                assert_eq!(answer, known, "{p:?} was payment {seq} of {latest}");
                return;
            }
        }
        let fresh = self.fresh(p).map(|()| latest as u64 + 1);
        assert_eq!(answer, fresh, "{p:?}");
        if fresh.is_ok() {
            self.accept(plugin, p);
        }
    }
    fn matches(&self, books: &Books) {
        let mut money = audit(books);
        money.retain(|_, balance| *balance != 0);
        let mut expected: BTreeMap<_, _> = self.money.iter().map(|(&a, &b)| (a, b)).collect();
        expected.retain(|_, balance| *balance != 0);
        assert_eq!(money, expected);
        assert_eq!(books.seq, self.log.len() as u64);
    }
}

fn anything(random: &mut Random, references: u64) -> Payment {
    let mut who = || match random.below(40) {
        n if n < 6 => None,
        n => Some((n % 5, 1)),
    };
    let (debit, credit) = (who(), who());
    let amount = match random.below(30) {
        0 => 0,
        1 => -5,
        n => (n * n) as i64,
    };
    Payment {
        reference: random.below(references),
        // 多发一些，不然没钱可转。 / Issue more often, or there is little to move.
        debit: debit.filter(|_| random.chance(75)),
        credit,
        amount,
    }
}

/// 断电后的文件，和那时已经确认的最后一笔。
/// The file after the power cut and the last payment confirmed by then.
type Left = (Vec<u8>, u64);

/// 从宿主做的每一步推出断电以后盘上可能是什么样。
/// Works out from every step the host takes what a power cut could leave on the disk.
struct Disk {
    directory: PathBuf,
    random: Random,
    /// 坏多少次（百分比），第几步断电。 / How often steps fail, in percent, and the step of the power cut.
    failing: u64,
    cut_at: u64,
    steps: u64,
    /// 一定在盘上的内容。 / Content certainly on disk.
    safe: Vec<u8>,
    /// 新写的那份落了盘的内容。 / Synced content of the replacement.
    new: Vec<u8>,
    /// 名字还没落盘时，断电可能回到的旧文件。 / What a power cut may bring back while names are not synced.
    before: Option<Vec<u8>>,
    confirmed: Arc<AtomicU64>,
    left: Arc<Mutex<Option<Left>>>,
}
impl Disk {
    fn main(&self) -> Vec<u8> {
        std::fs::read(file(&self.directory)).unwrap_or_default()
    }
    fn step(&mut self, step: Step, len: usize) -> io::Result<usize> {
        self.steps += 1;
        if self.steps > self.cut_at {
            return Err(io::Error::other("gone"));
        }
        if self.steps == self.cut_at {
            let left = self.power_cut();
            let confirmed = self.confirmed.load(Ordering::SeqCst);
            *self.left.lock().unwrap() = Some((left, confirmed));
            return Err(io::Error::other("gone"));
        }
        if self.random.chance(self.failing) {
            // 写了一半，或者什么都没做。 / Half written, or not done at all.
            return if len > 1 && self.random.chance(70) {
                Ok(self.random.below(len as u64) as usize)
            } else {
                Err(io::Error::other("full"))
            };
        }
        match step {
            Step::Sync => self.safe = self.main(),
            Step::SyncNew => self.new = std::fs::read(self.directory.join("coins.jsonl.new"))?,
            Step::Replace => {
                // 换过一次还没落盘就又换，断电回到的还是最早那份。
                // Replaced again before the names were synced: the earliest file may still return.
                let old = std::mem::take(&mut self.safe);
                self.before.get_or_insert(old);
                self.safe.clone_from(&self.new);
            }
            Step::SyncDirectory => self.before = None,
            _ => {}
        }
        Ok(len)
    }
    fn power_cut(&mut self) -> Vec<u8> {
        if let Some(before) = self.before.take()
            && self.random.chance(50)
        {
            return before;
        }
        let mut left = self.main();
        let safe = self.safe.len();
        if left.len() <= safe {
            return self.safe.clone();
        }
        assert_eq!(left[..safe], self.safe, "synced content was changed");
        let loose = (left.len() - safe) as u64;
        // 任意一段没写进去，读出来是零；再在任意字节截断。
        // Any stretch may never have been written and read as zeroes; then cut at any byte.
        if self.random.chance(50) {
            let from = safe + self.random.below(loose) as usize;
            let to = from + 1 + self.random.below(300) as usize;
            let to = to.min(left.len());
            left[from..to].fill(0);
        }
        if self.random.chance(60) {
            left.truncate(safe + self.random.below(loose + 1) as usize);
        }
        left
    }
}

/// 从开服到关服或断电，几次；返回断电几次、换文件几次。
/// Several runs, each ending in a shutdown or a power cut; returns how many cuts and replacements.
fn abuse(seed: u64) -> (u64, u64) {
    let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut directory = tempfile::tempdir().unwrap();
    let mut model = Model::default();
    let (mut cuts, mut replaced) = (0, 0);
    if random.chance(30) {
        // 从旧格式起步。 / Start from the old format.
        let mut used = std::collections::HashSet::new();
        for _ in 0..random.below(60) {
            let payment = anything(&mut random, 1000);
            if used.insert(payment.reference) && model.fresh(payment).is_ok() {
                model.accept("", payment);
            }
        }
        let all: Vec<_> = model.log.iter().map(|&(_, payment)| payment).collect();
        std::fs::write(file(directory.path()), v1(&all)).unwrap();
    }
    let references = 30 + random.below(400);
    let recent = 20 + random.below(100);
    for _ in 0..6 {
        let rules = Rules {
            recent,
            least: 10 + random.below(60),
            ..Default::default()
        };
        let confirmed = Arc::new(AtomicU64::new(model.log.len() as u64));
        let left = Arc::new(Mutex::new(None));
        let failing = [0, 0, 5, 30][random.below(4) as usize];
        let cut_at = if random.chance(70) {
            1 + random.below(90)
        } else {
            u64::MAX
        };
        let mut disk = Disk {
            directory: directory.path().to_owned(),
            random: Random(random.below(u64::MAX >> 34) | 1),
            failing,
            cut_at,
            steps: 0,
            safe: std::fs::read(file(directory.path())).unwrap_or_default(),
            new: Vec::new(),
            before: None,
            confirmed: Arc::clone(&confirmed),
            left: Arc::clone(&left),
        };
        let faults = rules.faults.clone();
        faults.plan(move |step, len| disk.step(step, len));
        let broken = failing > 0 || cut_at < u64::MAX;
        match Ledger::open(directory.path(), "coins", 2, rules) {
            // 打开的时候就写不进去：没有账，下次再来。 / The disk failed while opening; nothing was posted.
            Err(status) => assert!(broken && status == Status::UNAVAILABLE, "{status}"),
            Ok(bank) => {
                bank.read(|books| model.matches(books)).unwrap();
                let settle = |random: &mut Random| {
                    if random.chance(4) {
                        let posted = bank.read(|books| books.seq).unwrap();
                        match bank.sync() {
                            Ok(()) => drop(confirmed.fetch_max(posted, Ordering::SeqCst)),
                            Err(status) => assert!(broken && status == Status::UNAVAILABLE),
                        }
                    }
                };
                for _ in 0..random.below(300) {
                    let plugin = PLUGINS[random.below(3) as usize];
                    let payment = match model.log.last() {
                        // 刚付过的再付一遍。 / Repeat a recent one.
                        Some(_) if random.chance(15) => {
                            let back = random.below(model.log.len().min(60) as u64) as usize;
                            model.log[model.log.len() - 1 - back].1
                        }
                        _ => anything(&mut random, references),
                    };
                    model.pay(&bank, plugin, payment, recent, broken);
                    settle(&mut random);
                }
                bank.read(|books| model.matches(books)).unwrap();
                // 几座岛一起付，请求号各不相同。 / Several islands pay at once with distinct references.
                let start = 1_000_000 + model.log.len() as u64 * 1000;
                let mut accepted: Vec<_> = std::thread::scope(|scope| {
                    let islands: Vec<_> = (0..4)
                        .map(|island| {
                            let mut random = Random(random.below(1 << 30) | 1);
                            let (bank, settle) = (&bank, &settle);
                            scope.spawn(move || {
                                let mut accepted = Vec::new();
                                for i in 0..random.below(80) {
                                    let mut payment = anything(&mut random, 2);
                                    payment.reference = start + island * 100 + i;
                                    let plugin = PLUGINS[random.below(3) as usize];
                                    if let Ok(seq) = bank.post(plugin, payment) {
                                        accepted.push((seq, plugin, payment));
                                        let again = bank.post(plugin, payment);
                                        let down = Err(Status::UNAVAILABLE);
                                        if again == Ok(seq) || broken && again == down {
                                            settle(&mut random);
                                            continue;
                                        }
                                        // 这条线程停了一会儿，别的岛付了很多，旧号已经可以忘。
                                        // This thread paused while other islands paid so much that
                                        // the reference may be forgotten.
                                        let latest = match again {
                                            Ok(later) => {
                                                accepted.push((later, plugin, payment));
                                                later - 1
                                            }
                                            Err(_) => bank.read(|books| books.seq).unwrap(),
                                        };
                                        assert!(seq + recent <= latest, "{seq} {again:?}");
                                    }
                                    settle(&mut random);
                                }
                                accepted
                            })
                        })
                        .collect();
                    let islands = islands.into_iter();
                    islands.flat_map(|island| island.join().unwrap()).collect()
                });
                accepted.sort_unstable_by_key(|entry| entry.0);
                for (seq, plugin, payment) in accepted {
                    assert_eq!(seq, model.log.len() as u64 + 1);
                    assert_eq!(model.fresh(payment), Ok(()));
                    model.accept(plugin, payment);
                }
                bank.read(|books| model.matches(books)).unwrap();
                close(&bank);
            }
        }
        replaced += faults
            .take_log()
            .iter()
            .filter(|&&step| step == Step::Replace)
            .count() as u64;
        faults.heal();
        let mut least = confirmed.load(Ordering::SeqCst);
        if let Some((bytes, confirmed)) = left.lock().unwrap().take() {
            cuts += 1;
            least = confirmed;
            let next = tempfile::tempdir().unwrap();
            // 一开始就没有文件的，断电后也还没有。 / Without a file to begin with there still is none.
            if !bytes.is_empty() {
                std::fs::write(file(next.path()), bytes).unwrap();
            }
            directory = next;
        } else if !broken {
            least = model.log.len() as u64;
        }
        // 盘上是收下的前几笔，不比确认过的少。 / The disk has the first payments accepted, none confirmed missing.
        let copy = tempfile::tempdir().unwrap();
        if let Ok(bytes) = std::fs::read(file(directory.path())) {
            std::fs::write(file(copy.path()), bytes).unwrap();
        }
        let (_, books) = open(copy.path()).expect("the ledger opens after anything");
        let kept = books.seq as usize;
        assert!(
            (least as usize..=model.log.len()).contains(&kept),
            "{least} confirmed, {kept} on disk, {} accepted",
            model.log.len()
        );
        model = Model::replay(&model.log[..kept]);
        model.matches(&books);
    }
    (cuts, replaced)
}

#[test]
fn random_abuse_never_differs_from_the_reference_accounts() {
    let next = AtomicU64::new(1);
    let totals = Mutex::new((0, 0));
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, Ordering::Relaxed);
                    if seed > 120 {
                        return;
                    }
                    let done = std::panic::catch_unwind(|| abuse(seed));
                    let (cuts, replaced) = done.unwrap_or_else(|_| panic!("seed {seed}"));
                    let mut totals = totals.lock().unwrap();
                    totals.0 += cuts;
                    totals.1 += replaced;
                }
            });
        }
    });
    let (cuts, replaced) = totals.into_inner().unwrap();
    println!("{cuts} power cuts, {replaced} replaced files");
    assert!(
        cuts > 100 && replaced > 100,
        "{cuts} cuts, {replaced} replacements"
    );
}
