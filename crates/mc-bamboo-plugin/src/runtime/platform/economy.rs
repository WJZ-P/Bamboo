//! 共享的货币。账本的样子见 [`lines`]，怎么落盘见 [`journal`] 和 [`ledger`]。
//! Shared currencies. See [`lines`] for the file format, [`journal`] and [`ledger`] for the disk.
use super::{Active, Arc, Mutex, Platform, Status, check_name};
use crate::{abi, fail};
use books::{Id, Payment};
use ledger::Ledger;
use std::collections::BTreeSet;

mod books;
mod journal;
mod ledger;
mod lines;
#[cfg(test)]
mod tests;

fn id(p: abi::Uuid) -> Result<Id, Status> {
    let key = (p.high, p.low);
    (key != (0, 0))
        .then_some(key)
        .ok_or_else(|| fail!(INVALID, "the player id is all zero"))
}

pub(super) struct Currency {
    owner: usize,
    decimals: u8,
    ledger: Arc<Ledger>,
    /// 提供者准许记账的插件，`*` 是全部。 / Plugins the provider lets post, `*` for all.
    shared: Mutex<BTreeSet<String>>,
}

impl Currency {
    /// 这个插件记账时记在谁名下，空串是提供者自己；没得到准许的 `REFUSED`。
    /// Whose name this plugin posts under, empty for the provider; `REFUSED` without permission.
    fn writer<'a>(&self, f: &'a Active<'_>) -> Result<&'a str, Status> {
        if self.owner == f.index {
            return Ok("");
        }
        let id = f.plugin.id();
        let shared = self.shared.lock().map_err(|_| Status::UNAVAILABLE)?;
        (shared.contains(id) || shared.contains("*"))
            .then_some(id)
            .ok_or_else(|| {
                fail!(
                    REFUSED,
                    "the provider of this currency has not let {id} post to it"
                )
            })
    }
}
impl Platform {
    fn currency(&self, f: &Active<'_>, name: &str) -> Result<Arc<Currency>, Status> {
        check_name(name)?;
        let c = self
            .currencies
            .lock()
            .map_err(|_| Status::UNAVAILABLE)?
            .get(name)
            .cloned()
            .ok_or_else(|| fail!(NOT_FOUND, "there is no currency {name}"))?;
        let owner = &f.hooks.plugins()[c.owner];
        if owner.disabled() {
            return Err(fail!(
                UNAVAILABLE,
                "{}, which provides {name}, is disabled",
                owner.id()
            ));
        }
        Ok(c)
    }
    fn pay(&self, f: &Active<'_>, name: &str, payment: Payment) -> Result<u64, Status> {
        let currency = self.currency(f, name)?;
        currency.ledger.post(currency.writer(f)?, payment)
    }
    /// 关服时把账都写完、放开文件。 / Write everything out and release the files at shutdown.
    pub(crate) fn close(&self) {
        let currencies = match self.currencies.lock() {
            Ok(map) => map.values().cloned().collect::<Vec<_>>(),
            Err(_) => return,
        };
        for currency in &currencies {
            currency.ledger.close();
        }
        for currency in &currencies {
            currency.ledger.finish();
        }
    }
    pub(in crate::runtime) fn share_currency(
        &self,
        f: &Active<'_>,
        name: &str,
        plugin: &str,
    ) -> Result<(), Status> {
        let currency = self.currency(f, name)?;
        if currency.owner != f.index {
            return Err(fail!(REFUSED, "only the provider can share {name}"));
        }
        let mut shared = currency.shared.lock().map_err(|_| Status::UNAVAILABLE)?;
        if shared.len() >= 1024 && !shared.contains(plugin) {
            return Err(fail!(REFUSED, "{name} is already shared with 1024 plugins"));
        }
        shared.insert(plugin.to_owned());
        Ok(())
    }
    pub(in crate::runtime) fn currency_top(
        &self,
        f: &Active<'_>,
        name: &str,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<abi::AccountRow>, Status> {
        self.currency(f, name)?
            .ledger
            .read(|books| books.top(offset as usize, limit as usize))
    }
    /// 会等盘，只许后台任务来。 / Waits for the disk; background tasks only.
    pub(in crate::runtime) fn sync_currency(
        &self,
        f: &Active<'_>,
        name: &str,
    ) -> Result<(), Status> {
        self.currency(f, name)?.ledger.sync()
    }
    pub(in crate::runtime) fn open_currency(
        &self,
        f: &Active<'_>,
        name: &str,
        decimals: u8,
    ) -> Result<(), Status> {
        check_name(name)?;
        if decimals > 9 {
            return Err(fail!(INVALID, "more than nine decimals"));
        }
        {
            let map = self.currencies.lock().map_err(|_| Status::UNAVAILABLE)?;
            if let Some(c) = map.get(name) {
                return if c.owner == f.index && c.decimals == decimals {
                    Ok(())
                } else {
                    Err(fail!(
                        REFUSED,
                        "{name} is open already, by {} with {} decimals",
                        f.hooks.plugins()[c.owner].id(),
                        c.decimals
                    ))
                };
            }
            if map.len() >= 64 {
                return Err(fail!(REFUSED, "64 currencies are open already"));
            }
        }
        let root = f
            .plugin
            .pack_folder
            .parent()
            .ok_or(Status::UNAVAILABLE)?
            .join("ledger")
            .join(f.plugin.id());
        let ledger = Ledger::open(&root, name, decimals, Default::default())?;
        let mut map = self.currencies.lock().map_err(|_| Status::UNAVAILABLE)?;
        if map.contains_key(name) || map.len() >= 64 {
            ledger.close();
            return Err(fail!(
                REFUSED,
                "another plugin opened {name} first, or 64 currencies are open"
            ));
        }
        map.insert(
            name.into(),
            Arc::new(Currency {
                owner: f.index,
                decimals,
                ledger,
                shared: Mutex::default(),
            }),
        );
        Ok(())
    }
    pub(in crate::runtime) fn currency_provider(
        &self,
        f: &Active<'_>,
        name: &str,
    ) -> Result<String, Status> {
        Ok(f.hooks.plugins()[self.currency(f, name)?.owner]
            .id()
            .to_owned())
    }
    pub(in crate::runtime) fn currency_decimals(
        &self,
        f: &Active<'_>,
        name: &str,
    ) -> Result<u8, Status> {
        Ok(self.currency(f, name)?.decimals)
    }
    pub(in crate::runtime) fn account(
        &self,
        f: &Active<'_>,
        name: &str,
        player: abi::Uuid,
    ) -> Result<abi::AccountInfo, Status> {
        let key = id(player)?;
        self.currency(f, name)?
            .ledger
            .read(|books| books.accounts.get(&key).copied().unwrap_or_default())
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
            return Err(fail!(INVALID, "the amount is negative"));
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
        let payment = Payment {
            reference,
            debit: None,
            credit: Some(id(player)?),
            amount,
        };
        self.pay(f, name, payment)
    }
    pub(in crate::runtime) fn withdraw(
        &self,
        f: &Active<'_>,
        name: &str,
        player: abi::Uuid,
        amount: i64,
        reference: u64,
    ) -> Result<u64, Status> {
        let payment = Payment {
            reference,
            debit: Some(id(player)?),
            credit: None,
            amount,
        };
        self.pay(f, name, payment)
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
        let payment = Payment {
            reference,
            debit: Some(id(from)?),
            credit: Some(id(to)?),
            amount,
        };
        self.pay(f, name, payment)
    }
    pub(in crate::runtime) fn transaction_id(
        &self,
        f: &Active<'_>,
        name: &str,
        reference: u64,
    ) -> Result<u64, Status> {
        let currency = self.currency(f, name)?;
        let plugin = currency.writer(f)?;
        currency
            .ledger
            .read(|books| {
                let writer = books.writer(plugin);
                books.seen.get(&(writer, reference)).map(|seen| seen.seq)
            })?
            .ok_or_else(|| {
                fail!(
                    NOT_FOUND,
                    "no payment with reference {reference} is remembered"
                )
            })
    }
    pub(in crate::runtime) fn currency_accounts(
        &self,
        f: &Active<'_>,
        name: &str,
    ) -> Result<u32, Status> {
        self.currency(f, name)?
            .ledger
            .read(|books| books.accounts.len() as u32)
    }
    pub(in crate::runtime) fn currency_supply(
        &self,
        f: &Active<'_>,
        name: &str,
    ) -> Result<i64, Status> {
        self.currency(f, name)?.ledger.read(|books| books.supply)
    }
}

/// 世界没有正常关掉时也把账写完。 / Write everything out even when the world was not closed properly.
impl Drop for Platform {
    fn drop(&mut self) {
        self.close();
    }
}
