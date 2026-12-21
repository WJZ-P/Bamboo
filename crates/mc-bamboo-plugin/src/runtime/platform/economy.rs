//! One writer per currency. Persist a complete transfer before publishing either balance.
use super::{Active, Arc, BTreeMap, Mutex, Platform, Status, check_name};
use crate::abi;
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Seek, Write},
    path::Path,
};

type Id = (u64, u64);
fn id(p: abi::Uuid) -> Result<Id, Status> {
    let key = (p.high, p.low);
    (key != (0, 0)).then_some(key).ok_or(Status::INVALID)
}
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
struct Payment {
    reference: u64,
    debit: Option<Id>,
    credit: Option<Id>,
    amount: i64,
}
#[derive(Default)]
struct Books {
    balances: BTreeMap<Id, abi::AccountInfo>,
    entries: BTreeMap<u64, (Payment, u64)>,
    supply: i64,
}
impl Books {
    fn validate(&self, p: Payment) -> Result<(), Status> {
        if p.amount <= 0
            || p.reference == 0
            || p.debit == p.credit
            || p.debit == Some((0, 0))
            || p.credit == Some((0, 0))
        {
            return Err(Status::INVALID);
        }
        if let Some(from) = p.debit {
            if self
                .balances
                .get(&from)
                .is_none_or(|a| a.balance < p.amount)
            {
                return Err(Status::REFUSED);
            }
        } else if self.supply.checked_add(p.amount).is_none() {
            return Err(Status::REFUSED);
        }
        Ok(())
    }
    fn apply(&mut self, p: Payment) -> u64 {
        let revision = self.entries.len() as u64 + 1;
        if let Some(from) = p.debit {
            let a = self.balances.entry(from).or_default();
            a.balance -= p.amount;
            a.revision = revision;
        } else {
            self.supply += p.amount
        }
        if let Some(to) = p.credit {
            let a = self.balances.entry(to).or_default();
            a.balance += p.amount;
            a.revision = revision;
        } else {
            self.supply -= p.amount
        }
        self.entries.insert(p.reference, (p, revision));
        revision
    }
}

struct Ledger {
    file: File,
    books: Books,
    failed: bool,
}
impl Ledger {
    fn open(dir: &Path, name: &str, decimals: u8) -> Result<Self, Status> {
        let bad = |_| Status::UNAVAILABLE;
        std::fs::create_dir_all(dir).map_err(bad)?;
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(dir.join(format!("{name}.jsonl")))
            .map_err(bad)?;
        file.try_lock().map_err(|_| Status::REFUSED)?;
        let header = format!("bamboo-ledger-v1 {name} {decimals}\n");
        if file.metadata().map_err(bad)?.len() == 0 {
            file.write_all(header.as_bytes())
                .and_then(|_| file.sync_all())
                .map_err(bad)?;
        }
        file.rewind().map_err(bad)?;
        let mut reader = BufReader::new(&file);
        let mut line = String::new();
        reader.read_line(&mut line).map_err(bad)?;
        if line != header {
            return Err(Status::INVALID);
        }
        let mut books = Books::default();
        loop {
            line.clear();
            if reader.read_line(&mut line).map_err(bad)? == 0 {
                break;
            }
            if !line.ends_with('\n') {
                return Err(Status::UNAVAILABLE);
            }
            let p: Payment = serde_json::from_str(&line).map_err(|_| Status::UNAVAILABLE)?;
            if books.entries.contains_key(&p.reference) || books.validate(p).is_err() {
                return Err(Status::UNAVAILABLE);
            }
            books.apply(p);
        }
        Ok(Self {
            file,
            books,
            failed: false,
        })
    }
    fn commit(&mut self, p: Payment) -> Result<u64, Status> {
        if self.failed {
            return Err(Status::UNAVAILABLE);
        }
        if let Some(&(old, seq)) = self.books.entries.get(&p.reference) {
            return if old == p {
                Ok(seq)
            } else {
                Err(Status::REFUSED)
            };
        }
        self.books.validate(p)?;
        let mut line = serde_json::to_vec(&p).map_err(|_| Status::UNAVAILABLE)?;
        line.push(b'\n');
        if self
            .file
            .write_all(&line)
            .and_then(|_| self.file.sync_data())
            .is_err()
        {
            self.failed = true;
            return Err(Status::UNAVAILABLE);
        }
        Ok(self.books.apply(p))
    }
}

pub(super) struct Currency {
    owner: usize,
    decimals: u8,
    ledger: Mutex<Ledger>,
}
impl Platform {
    fn currency(&self, f: &Active<'_>, name: &str, write: bool) -> Result<Arc<Currency>, Status> {
        check_name(name)?;
        let c = self
            .currencies
            .lock()
            .map_err(|_| Status::UNAVAILABLE)?
            .get(name)
            .cloned()
            .ok_or(Status::NOT_FOUND)?;
        if f.hooks.plugins()[c.owner].disabled() {
            return Err(Status::UNAVAILABLE);
        }
        if write && c.owner != f.index {
            return Err(Status::REFUSED);
        }
        Ok(c)
    }
    fn ledger<T>(
        &self,
        f: &Active<'_>,
        name: &str,
        owner_only: bool,
        work: impl FnOnce(&mut Ledger) -> Result<T, Status>,
    ) -> Result<T, Status> {
        let currency = self.currency(f, name, owner_only)?;
        let mut bank = currency
            .ledger
            .try_lock()
            .map_err(|_| Status::UNAVAILABLE)?;
        if bank.failed {
            return Err(Status::UNAVAILABLE);
        }
        work(&mut bank)
    }
    pub(in crate::runtime) fn open_currency(
        &self,
        f: &Active<'_>,
        name: &str,
        decimals: u8,
    ) -> Result<(), Status> {
        check_name(name)?;
        if decimals > 9 {
            return Err(Status::INVALID);
        }
        {
            let map = self.currencies.lock().map_err(|_| Status::UNAVAILABLE)?;
            if let Some(c) = map.get(name) {
                return if c.owner == f.index && c.decimals == decimals {
                    Ok(())
                } else {
                    Err(Status::REFUSED)
                };
            }
            if map.len() >= 64 {
                return Err(Status::REFUSED);
            }
        }
        let root = f
            .plugin
            .pack_folder
            .parent()
            .ok_or(Status::UNAVAILABLE)?
            .join("ledger")
            .join(f.plugin.id());
        let ledger = Mutex::new(Ledger::open(&root, name, decimals)?);
        let mut map = self.currencies.lock().map_err(|_| Status::UNAVAILABLE)?;
        if map.contains_key(name) || map.len() >= 64 {
            return Err(Status::REFUSED);
        }
        map.insert(
            name.into(),
            Arc::new(Currency {
                owner: f.index,
                decimals,
                ledger,
            }),
        );
        Ok(())
    }
    pub(in crate::runtime) fn currency_provider(
        &self,
        f: &Active<'_>,
        name: &str,
    ) -> Result<String, Status> {
        Ok(f.hooks.plugins()[self.currency(f, name, false)?.owner]
            .id()
            .to_owned())
    }
    pub(in crate::runtime) fn currency_decimals(
        &self,
        f: &Active<'_>,
        name: &str,
    ) -> Result<u8, Status> {
        Ok(self.currency(f, name, false)?.decimals)
    }
    pub(in crate::runtime) fn account(
        &self,
        f: &Active<'_>,
        name: &str,
        player: abi::Uuid,
    ) -> Result<abi::AccountInfo, Status> {
        let key = id(player)?;
        self.ledger(f, name, false, |l| {
            Ok(l.books.balances.get(&key).copied().unwrap_or_default())
        })
    }
    pub(in crate::runtime) fn balance(
        &self,
        f: &Active<'_>,
        name: &str,
        player: abi::Uuid,
    ) -> Result<i64, Status> {
        Ok(self.account(f, name, player)?.balance)
    }
    pub(in crate::runtime) fn can_afford(
        &self,
        f: &Active<'_>,
        name: &str,
        player: abi::Uuid,
        amount: i64,
    ) -> Result<bool, Status> {
        if amount < 0 {
            return Err(Status::INVALID);
        }
        Ok(self.balance(f, name, player)? >= amount)
    }
    pub(in crate::runtime) fn deposit(
        &self,
        f: &Active<'_>,
        name: &str,
        player: abi::Uuid,
        amount: i64,
        reference: u64,
    ) -> Result<u64, Status> {
        self.ledger(f, name, true, |l| {
            l.commit(Payment {
                reference,
                debit: None,
                credit: Some(id(player)?),
                amount,
            })
        })
    }
    pub(in crate::runtime) fn withdraw(
        &self,
        f: &Active<'_>,
        name: &str,
        player: abi::Uuid,
        amount: i64,
        reference: u64,
    ) -> Result<u64, Status> {
        self.ledger(f, name, true, |l| {
            l.commit(Payment {
                reference,
                debit: Some(id(player)?),
                credit: None,
                amount,
            })
        })
    }
    pub(in crate::runtime) fn transfer(
        &self,
        f: &Active<'_>,
        name: &str,
        from: abi::Uuid,
        to: abi::Uuid,
        amount: i64,
        reference: u64,
    ) -> Result<u64, Status> {
        self.ledger(f, name, true, |l| {
            l.commit(Payment {
                reference,
                debit: Some(id(from)?),
                credit: Some(id(to)?),
                amount,
            })
        })
    }
    pub(in crate::runtime) fn transaction_id(
        &self,
        f: &Active<'_>,
        name: &str,
        reference: u64,
    ) -> Result<u64, Status> {
        self.ledger(f, name, true, |l| {
            l.books
                .entries
                .get(&reference)
                .map(|v| v.1)
                .ok_or(Status::NOT_FOUND)
        })
    }
    pub(in crate::runtime) fn currency_accounts(
        &self,
        f: &Active<'_>,
        name: &str,
    ) -> Result<u32, Status> {
        self.ledger(f, name, false, |l| Ok(l.books.balances.len() as u32))
    }
    pub(in crate::runtime) fn currency_supply(
        &self,
        f: &Active<'_>,
        name: &str,
    ) -> Result<i64, Status> {
        self.ledger(f, name, false, |l| Ok(l.books.supply))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ledger_refuses_conflicting_replay_and_incomplete_records() {
        let tmp = tempfile::tempdir().unwrap();
        let name = "tokens";
        let mut bank = Ledger::open(tmp.path(), name, 0).unwrap();
        let credit = Payment {
            reference: 11,
            debit: None,
            credit: Some((0, 7)),
            amount: 15,
        };
        assert_eq!(bank.commit(credit), Ok(1));
        assert!(Ledger::open(tmp.path(), name, 0).is_err());
        drop(bank);
        assert!(Ledger::open(tmp.path(), name, 1).is_err());
        let mut restored = Ledger::open(tmp.path(), name, 0).unwrap();
        assert_eq!(restored.commit(credit), Ok(1));
        assert_eq!(
            restored.commit(Payment {
                amount: 16,
                ..credit
            }),
            Err(Status::REFUSED)
        );
        assert_eq!(restored.books.supply, 15);
        drop(restored);
        let file = tmp.path().join("tokens.jsonl");
        OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(b"{")
            .unwrap();
        let damaged = std::fs::read(&file).unwrap();
        assert!(Ledger::open(tmp.path(), name, 0).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), damaged);
    }
}
