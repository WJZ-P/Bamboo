//! 账目本身：余额、已经用过的请求号和排行。只在内存里，不碰文件。
//! The accounts themselves: balances, used reference numbers and the ranking. Memory only.
use crate::{
    abi::{self, AccountInfo, Status},
    fail,
};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

pub(super) type Id = (u64, u64);

/// 一笔账：没有付款人是发行，没有收款人是收回。
/// One payment. Without a debit it issues money, without a credit it takes money back.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Payment {
    pub(super) reference: u64,
    pub(super) debit: Option<Id>,
    pub(super) credit: Option<Id>,
    pub(super) amount: i64,
}

impl Payment {
    /// 核对「是不是同一笔」用的数，写进文件，不能改算法。只差一个数时一定不同。
    /// Tells whether two payments are the same one. It is stored in files, so the algorithm is
    /// fixed. Payments differing in a single number never share it.
    pub(super) fn fingerprint(&self) -> u64 {
        let (debit, credit) = (
            self.debit.unwrap_or_default(),
            self.credit.unwrap_or_default(),
        );
        [debit.0, debit.1, credit.0, credit.1, self.amount as u64]
            .into_iter()
            .fold(0x9e37_79b9_7f4a_7c15, |hash: u64, word| {
                let hash = (hash ^ word).wrapping_mul(0xff51_afd7_ed55_8ccd);
                hash ^ (hash >> 32)
            })
    }
}

/// 记下来的一笔。`writer` 是 [`Books::writers`] 的下标加一，0 是提供者自己。
/// A recorded payment. `writer` is an index into [`Books::writers`] plus one, 0 the provider.
#[derive(Clone, Copy, Debug)]
pub(super) struct Entry {
    pub(super) seq: u64,
    pub(super) writer: u32,
    pub(super) payment: Payment,
}

/// 用过的请求号。各个插件的请求号互不相干，不然两个插件碰巧用了同一个号，后一笔就不动钱。
/// A used reference. Numbers are separate per plugin; otherwise two plugins picking the same one
/// would leave the second payment without effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Seen {
    pub(super) seq: u64,
    pub(super) fingerprint: u64,
}

#[derive(Default)]
pub(super) struct Books {
    pub(super) accounts: BTreeMap<Id, AccountInfo>,
    pub(super) seen: BTreeMap<(u32, u64), Seen>,
    /// 提供者以外记过账的插件，只增不减。 / Plugins other than the provider that posted; only grows.
    pub(super) writers: Vec<String>,
    pub(super) supply: i64,
    /// 最近一笔的交易序号。 / Sequence number of the latest payment.
    pub(super) seq: u64,
    /// 有人看排行才建，之后跟着记账更新。 / Built on the first ranking request, then kept up to date.
    ranks: Option<BTreeSet<(Reverse<i64>, Id)>>,
}

/// 编号对应的插件，提供者自己是空串。 / The plugin behind a number, empty for the provider.
pub(super) fn writer_name(writers: &[String], writer: u32) -> &str {
    match writer {
        0 => "",
        writer => &writers[writer as usize - 1],
    }
}

impl Books {
    pub(super) fn with_writers(writers: Vec<String>) -> Self {
        Self {
            writers,
            ..Default::default()
        }
    }

    /// 空串是提供者自己。 / The empty string is the provider itself.
    pub(super) fn writer(&mut self, plugin: &str) -> u32 {
        if plugin.is_empty() {
            return 0;
        }
        let index = self.writers.iter().position(|w| w == plugin);
        let index = index.unwrap_or_else(|| {
            self.writers.push(plugin.to_owned());
            self.writers.len() - 1
        });
        index as u32 + 1
    }

    pub(super) fn validate(&self, p: Payment) -> Result<(), Status> {
        if p.amount <= 0
            || p.reference == 0
            || p.debit == p.credit
            || p.debit == Some((0, 0))
            || p.credit == Some((0, 0))
        {
            return Err(fail!(
                INVALID,
                "the amount and the reference must be positive, and the two sides different players"
            ));
        }
        let allowed = match p.debit {
            Some(from) => self
                .accounts
                .get(&from)
                .is_some_and(|account| account.balance >= p.amount),
            // 每个余额都不超过总额，所以总额不溢出时余额也不会。
            // No balance exceeds the supply, so none overflows while the supply does not.
            None => self.supply.checked_add(p.amount).is_some(),
        };
        allowed.then_some(()).ok_or_else(|| {
            if p.debit.is_some() {
                fail!(REFUSED, "the payer has less than {}", p.amount)
            } else {
                fail!(REFUSED, "the supply would no longer fit")
            }
        })
    }

    /// 记一笔。同一个请求号再来一次、内容也一样，返回原来的序号，不再动钱。
    /// Post a payment. The same reference with the same content yields the original sequence number
    /// and moves nothing.
    pub(super) fn post(
        &mut self,
        writer: u32,
        payment: Payment,
    ) -> Result<Result<Entry, u64>, Status> {
        if let Some(seen) = self.seen.get(&(writer, payment.reference)) {
            return if seen.fingerprint == payment.fingerprint() {
                Ok(Err(seen.seq))
            } else {
                Err(fail!(
                    REFUSED,
                    "reference {} was already used for another payment",
                    payment.reference
                ))
            };
        }
        self.validate(payment)?;
        Ok(Ok(self.apply(writer, payment)))
    }

    /// 只给 [`Self::validate`] 放行过的。 / Only for what [`Self::validate`] let through.
    fn apply(&mut self, writer: u32, payment: Payment) -> Entry {
        self.seq += 1;
        match payment.debit {
            Some(from) => self.change(from, -payment.amount),
            None => self.supply += payment.amount,
        }
        match payment.credit {
            Some(to) => self.change(to, payment.amount),
            None => self.supply -= payment.amount,
        }
        let entry = Entry {
            seq: self.seq,
            writer,
            payment,
        };
        self.remember(entry);
        entry
    }

    fn change(&mut self, id: Id, by: i64) {
        let account = self.accounts.entry(id).or_default();
        let before = account.balance;
        account.balance += by;
        account.revision = self.seq;
        if let Some(ranks) = &mut self.ranks {
            ranks.remove(&(Reverse(before), id));
            ranks.insert((Reverse(account.balance), id));
        }
    }

    pub(super) fn remember(&mut self, entry: Entry) {
        let seen = Seen {
            seq: entry.seq,
            fingerprint: entry.payment.fingerprint(),
        };
        self.seen
            .insert((entry.writer, entry.payment.reference), seen);
    }

    /// 余额从多到少，同样多的按 UUID。 / By descending balance, equal ones by UUID.
    pub(super) fn top(&mut self, offset: usize, limit: usize) -> Vec<abi::AccountRow> {
        let accounts = &self.accounts;
        self.ranks
            .get_or_insert_with(|| {
                accounts
                    .iter()
                    .map(|(&id, account)| (Reverse(account.balance), id))
                    .collect()
            })
            .iter()
            .skip(offset)
            .take(limit)
            .map(|&(Reverse(balance), (high, low))| abi::AccountRow {
                player: abi::Uuid { high, low },
                balance,
            })
            .collect()
    }
}
