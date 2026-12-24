//! 用起来顺手的货币：自动发请求号、说得清为什么没付成、按精度读写金额。
//! A currency that is pleasant to use: references are numbered for you, failures say why, and
//! amounts are read and written with the right precision.
use crate::{Api, Status, abi};
use abi::Uuid;
use std::{
    fmt,
    hash::{BuildHasher, Hasher, RandomState},
    sync::atomic::{AtomicU64, Ordering},
};

/// 一种货币。金额都是最小单位的整数：精度 2 时 `500` 是 5.00。
///
/// 任何回调里都能用，后台任务里也行，从不等磁盘。付款的每个方法都换一个新的请求号；同一笔可能
/// 重来的（重启以后补单）用 [`Self::pay`]，自己给一个固定的号。
///
/// ```no_run
/// # use bamboo_plugin::{Api, Currency, PayError, abi::Uuid};
/// # fn buy(api: Api, buyer: Uuid, seller: Uuid) -> Result<String, PayError> {
/// let coins = Currency::open(api, "coins", 2)?; // on_enable 里开一次，存进插件
/// match coins.transfer(buyer, seller, 1250) {
///     Ok(_) => Ok(format!("Paid {}", coins.format(1250))), // Paid 12.50
///     Err(PayError::Insufficient { balance }) => {
///         Ok(format!("You only have {}", coins.format(balance)))
///     }
///     Err(other) => Err(other),
/// }
/// # }
/// ```
///
/// One currency. Amounts are integers in the smallest unit: with 2 decimals `500` is 5.00.
///
/// Works in any callback and in background tasks, and never waits for the disk. Each paying method
/// uses a fresh reference. For a payment that may be repeated, such as an order finished after a
/// restart, use [`Self::pay`] with a fixed reference of your own.
pub struct Currency {
    api: Api,
    name: String,
    decimals: u8,
    next: AtomicU64,
}

/// 一笔账：谁付、谁收。 / One payment: who pays and who receives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Payment {
    /// 凭空发给这个人。 / Issue new money to this player.
    Deposit(Uuid),
    /// 从这个人手里收回。 / Take money out of circulation from this player.
    Withdraw(Uuid),
    /// 从前一个人转给后一个人。 / From the first player to the second.
    Transfer(Uuid, Uuid),
}

/// 为什么没付成。没付成的一分钱都没动。 / Why a payment did not happen. Nothing moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayError {
    /// 付款的人钱不够，现在有这么多。 / The payer cannot afford it and has this much.
    Insufficient {
        /// 付款人现在的余额。 / The payer's balance now.
        balance: i64,
    },
    /// 金额不是正数，请求号是 0，UUID 全零，或者付给自己。
    /// The amount is not positive, the reference is 0, a UUID is all zero, or it pays oneself.
    Invalid,
    /// 全服的总额会超出上限。 / The money in circulation would exceed the limit.
    TooMuch,
    /// 这个请求号已经付过另一笔。 / The reference already paid for something else.
    ReferenceUsed,
    /// 不是这种货币的提供者，也没得到它的准许，见 [`Currency::share_with`]。
    /// Neither the provider nor allowed by it, see [`Currency::share_with`].
    NotAllowed,
    /// 没人开过这种货币。 / Nobody opened this currency.
    Missing,
    /// 账本停了：磁盘写不进去、文件坏了，或者提供者停用了。服务端日志里有原因。
    /// The ledger is down: the disk refuses, the file is damaged or its provider is disabled. The
    /// server log tells which.
    Down,
    /// 别的错误。 / Any other error.
    Other(Status),
}

impl fmt::Display for PayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Insufficient { balance } => write!(f, "the payer only has {balance}"),
            Self::Invalid => f.write_str("the amount, reference or players are not valid"),
            Self::TooMuch => f.write_str("there would be too much money in circulation"),
            Self::ReferenceUsed => f.write_str("the reference already paid for something else"),
            Self::NotAllowed => {
                f.write_str("the currency's provider does not let this plugin post payments")
            }
            Self::Missing => f.write_str("no plugin opened this currency"),
            Self::Down => f.write_str("the ledger is down, see the server log"),
            Self::Other(status) => write!(f, "{status}"),
        }
    }
}
impl std::error::Error for PayError {}

/// 回调里可以直接用 `?`。 / Lets callbacks use `?` directly.
impl From<PayError> for Status {
    fn from(error: PayError) -> Self {
        match error {
            PayError::Invalid => Self::INVALID,
            PayError::Missing => Self::NOT_FOUND,
            PayError::Down => Self::UNAVAILABLE,
            PayError::Other(status) => status,
            PayError::Insufficient { .. }
            | PayError::TooMuch
            | PayError::ReferenceUsed
            | PayError::NotAllowed => Self::REFUSED,
        }
    }
}
impl From<Status> for PayError {
    fn from(status: Status) -> Self {
        match status {
            Status::INVALID => Self::Invalid,
            Status::NOT_FOUND => Self::Missing,
            Status::UNAVAILABLE => Self::Down,
            status => Self::Other(status),
        }
    }
}

/// 玩家写的金额哪里不对。 / What is wrong with an amount someone typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AmountError {
    /// 不是数字。 / Not a number.
    NotANumber,
    /// 小数位太多，最多这么多位。 / Too many decimals, this many are allowed.
    TooPrecise(u8),
    /// 太大了。 / Too large.
    TooLarge,
}
impl fmt::Display for AmountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotANumber => f.write_str("that is not an amount"),
            Self::TooPrecise(0) => f.write_str("only whole amounts are allowed"),
            Self::TooPrecise(decimals) => write!(f, "at most {decimals} decimals are allowed"),
            Self::TooLarge => f.write_str("the amount is too large"),
        }
    }
}
impl std::error::Error for AmountError {}

impl Currency {
    /// 开一种自己管的货币，`decimals` 是小数位数，0–9，定了就不能改。在 `on_enable` 里开。
    /// Open a currency this plugin manages, with 0–9 decimals that can never change. Do it in
    /// `on_enable`.
    pub fn open(api: Api, name: &str, decimals: u8) -> Result<Self, PayError> {
        api.open_currency(name, decimals)
            .map_err(|status| match status {
                Status::REFUSED => PayError::NotAllowed,
                status => status.into(),
            })?;
        Ok(Self::with(api, name, decimals))
    }

    /// 用别的插件开的货币。看余额随便，付款要它先 [`Self::share_with`]。
    /// Use a currency another plugin opened. Reading is free; paying needs its [`Self::share_with`].
    pub fn find(api: Api, name: &str) -> Result<Self, PayError> {
        let decimals = api.currency_decimals(name)?;
        Ok(Self::with(api, name, decimals))
    }

    fn with(api: Api, name: &str, decimals: u8) -> Self {
        // 从随机数往上数：重启、时钟往回拨都不会撞上以前的号。标准库里的随机数就是这么取的。
        // Counting up from a random number never meets earlier references, not even after a restart
        // or a clock set back. This is how the standard library hands out randomness.
        let start = RandomState::new().build_hasher().finish() | 1;
        Self {
            api,
            name: name.to_owned(),
            decimals,
            next: AtomicU64::new(start),
        }
    }

    /// 货币的名字。 / Name of the currency.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// 小数位数。 / Number of decimals.
    pub fn decimals(&self) -> u8 {
        self.decimals
    }

    /// 准许另一个插件付款，`*` 是全部插件。只管这一次运行，每次 `on_enable` 都要给。
    /// Let another plugin pay with this currency, `*` for all. It lasts for this run, so grant it
    /// in every `on_enable`.
    pub fn share_with(&self, plugin: &str) -> Result<(), PayError> {
        self.api
            .share_currency(&self.name, plugin)
            .map_err(|status| match status {
                Status::REFUSED => PayError::NotAllowed,
                status => status.into(),
            })
    }

    /// 余额，没有账户是 0。不在线也查得到。 / Balance, 0 without an account; works for offline players.
    pub fn balance(&self, player: impl Into<Uuid>) -> Result<i64, PayError> {
        Ok(self.api.balance(&self.name, player.into())?)
    }

    /// 富豪榜：跳过前 `offset` 名，取 `limit` 名，一次最多 1024。
    /// The richest: skip `offset` accounts and return up to `limit`, at most 1024.
    pub fn top(&self, offset: u32, limit: u32) -> Result<Vec<abi::AccountRow>, PayError> {
        Ok(self.api.currency_top(&self.name, offset, limit)?)
    }

    /// 有账户的人数，给排行翻页用。 / Number of accounts, for paging through the ranking.
    pub fn accounts(&self) -> Result<u32, PayError> {
        Ok(self.api.currency_accounts(&self.name)?)
    }

    /// 全服一共有多少钱。 / Money in circulation.
    pub fn supply(&self) -> Result<i64, PayError> {
        Ok(self.api.currency_supply(&self.name)?)
    }

    /// 发钱，返回交易序号。 / Issue money; returns the transaction number.
    pub fn deposit(&self, player: impl Into<Uuid>, amount: i64) -> Result<u64, PayError> {
        self.pay(self.reference(), Payment::Deposit(player.into()), amount)
    }
    /// 收钱，返回交易序号。 / Take money away; returns the transaction number.
    pub fn withdraw(&self, player: impl Into<Uuid>, amount: i64) -> Result<u64, PayError> {
        self.pay(self.reference(), Payment::Withdraw(player.into()), amount)
    }
    /// 转账，返回交易序号。要么两边都动，要么都不动。
    /// Transfer; returns the transaction number. Either both balances change or neither does.
    pub fn transfer(
        &self,
        from: impl Into<Uuid>,
        to: impl Into<Uuid>,
        amount: i64,
    ) -> Result<u64, PayError> {
        let both = Payment::Transfer(from.into(), to.into());
        self.pay(self.reference(), both, amount)
    }

    /// 一个没用过的请求号。先存进订单再付款，重启以后就能拿同一个号再付一遍，不会付两次。
    /// An unused reference. Store it with an order before paying, and after a restart the same
    /// payment can be repeated without paying twice.
    pub fn reference(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    /// 用自己的请求号付款。同一个号、同样的内容再付一遍，返回原来的交易序号，不再动钱。号记
    /// 30 天，而且只记最近的一百来万笔，更早的可能已经忘了。
    ///
    /// Pay with a reference of your own. Paying the same thing with it again returns the original
    /// transaction number and moves nothing. References are remembered for 30 days, within the
    /// latest million or so payments; older ones may be forgotten.
    pub fn pay(&self, reference: u64, payment: Payment, amount: i64) -> Result<u64, PayError> {
        let (api, name) = (self.api, &*self.name);
        // 拒绝以后再问一次为什么；这中间别的岛可能刚好给了钱，那就再付一次。
        // After a refusal, ask why. Another island may have paid in meanwhile; then try again.
        for _ in 0..4 {
            let status = match payment {
                Payment::Deposit(to) => api.deposit(name, to, amount, reference),
                Payment::Withdraw(from) => api.withdraw(name, from, amount, reference),
                Payment::Transfer(from, to) => api.transfer(name, from, to, amount, reference),
            };
            match status {
                Err(Status::REFUSED) => {}
                Ok(number) => return Ok(number),
                Err(status) => return Err(status.into()),
            }
            match api.transaction_id(name, reference) {
                Err(Status::NOT_FOUND) => {}
                Err(Status::REFUSED) => return Err(PayError::NotAllowed),
                Err(status) => return Err(status.into()),
                Ok(_) => return Err(PayError::ReferenceUsed),
            }
            let (Payment::Withdraw(from) | Payment::Transfer(from, _)) = payment else {
                return Err(PayError::TooMuch);
            };
            let balance = self.balance(from)?;
            if balance < amount {
                return Err(PayError::Insufficient { balance });
            }
        }
        Err(PayError::Other(Status::REFUSED))
    }

    /// 等到现在为止的账都写进磁盘。平时不用：正常关服会写完，断电最多丢最后几十毫秒。只能在
    /// `run_async` 的任务里，别处是 [`Status::NO_CONTEXT`]。
    ///
    /// Wait until everything so far is on disk. Rarely needed: a normal shutdown writes everything
    /// and a power cut loses at most the last few dozen milliseconds. Only inside a `run_async`
    /// task, [`Status::NO_CONTEXT`] elsewhere.
    pub fn sync(&self) -> Result<(), PayError> {
        Ok(self.api.sync_currency(&self.name)?)
    }

    /// 按精度写成给人看的：精度 2 时 `1250` 是 `12.50`。
    /// Write an amount for people: with 2 decimals `1250` is `12.50`.
    pub fn format(&self, amount: i64) -> String {
        format_amount(amount, self.decimals)
    }

    /// 读玩家写的金额：精度 2 时 `12.5` 是 `1250`。不收负数、空格和千位分隔。
    /// Read an amount someone typed: with 2 decimals `12.5` is `1250`. Negative numbers, spaces and
    /// thousands separators are not accepted.
    pub fn parse(&self, text: &str) -> Result<i64, AmountError> {
        parse_amount(text, self.decimals)
    }
}

/// 同 [`Currency::format`]，自己给精度。 / As [`Currency::format`] for a given precision.
pub fn format_amount(amount: i64, decimals: u8) -> String {
    let digits = format!(
        "{:0width$}",
        amount.unsigned_abs(),
        width = usize::from(decimals) + 1
    );
    let (whole, part) = digits.split_at(digits.len() - usize::from(decimals));
    let sign = if amount < 0 { "-" } else { "" };
    let dot = if part.is_empty() { "" } else { "." };
    format!("{sign}{whole}{dot}{part}")
}

/// 同 [`Currency::parse`]，自己给精度。 / As [`Currency::parse`] for a given precision.
pub fn parse_amount(text: &str, decimals: u8) -> Result<i64, AmountError> {
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    if whole.len() + part.len() == 0 || !digits(whole) || !digits(part) {
        return Err(AmountError::NotANumber);
    }
    // 多出来的位数是零也行：12.500 就是 12.50。 / Surplus zeroes are fine: 12.500 is 12.50.
    let part = part.trim_end_matches('0');
    let missing = usize::from(decimals)
        .checked_sub(part.len())
        .ok_or(AmountError::TooPrecise(decimals))?;
    whole
        .bytes()
        .chain(part.bytes())
        .chain(std::iter::repeat_n(b'0', missing))
        .try_fold(0i64, |sum, digit| {
            sum.checked_mul(10)?.checked_add(i64::from(digit - b'0'))
        })
        .ok_or(AmountError::TooLarge)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_read_back_as_written() {
        for (amount, decimals, text) in [
            (0, 0, "0"),
            (7, 0, "7"),
            (0, 2, "0.00"),
            (5, 2, "0.05"),
            (1250, 2, "12.50"),
            (i64::MAX, 2, "92233720368547758.07"),
            (i64::MAX, 9, "9223372036.854775807"),
        ] {
            assert_eq!(format_amount(amount, decimals), text);
            assert_eq!(parse_amount(text, decimals), Ok(amount));
        }
        assert_eq!(format_amount(-5, 2), "-0.05");
        assert_eq!(format_amount(i64::MIN, 0), "-9223372036854775808");
    }

    #[test]
    fn typed_amounts_are_checked() {
        for (text, amount) in [
            ("12", 1200),
            ("12.", 1200),
            ("12.5", 1250),
            (".5", 50),
            ("0012.500", 1250),
        ] {
            assert_eq!(parse_amount(text, 2), Ok(amount), "{text}");
        }
        for text in [
            "", ".", "-1", "+1", "1e5", "1,000", " 1", "1.2.3", "١٢", "NaN", "0x10",
        ] {
            assert_eq!(
                parse_amount(text, 2),
                Err(AmountError::NotANumber),
                "{text}"
            );
        }
        assert_eq!(parse_amount("1.005", 2), Err(AmountError::TooPrecise(2)));
        assert_eq!(parse_amount("1.5", 0), Err(AmountError::TooPrecise(0)));
        for text in ["92233720368547758.08", &"9".repeat(400)] {
            assert_eq!(parse_amount(text, 2), Err(AmountError::TooLarge));
        }
    }
}
