//! 启用时才打开的货币；账本和付款都在 [`Currency`]。
//! A currency opened when the plugin is enabled; the ledger and payments are in [`Currency`].
use crate::Currency;
use std::{
    ops::Deref,
    sync::{Arc, OnceLock},
};

/// 一种货币，用起来就是 [`Currency`]，玩家直接给 [`PlayerId`](super::PlayerId)：
/// `self.coins.transfer(buyer.id(), seller, 1250)?`。启用时打开，`load` 里还不能用。
///
/// A currency, used as a [`Currency`] with a [`PlayerId`](super::PlayerId) for players:
/// `self.coins.transfer(buyer.id(), seller, 1250)?`. It opens when the plugin is enabled and does
/// not work within `load`.
#[derive(Clone, Default)]
pub struct Coins(Arc<OnceLock<Currency>>);
impl Coins {
    pub(super) fn set(&self, currency: Currency) {
        let _ = self.0.set(currency);
    }
}
impl Deref for Coins {
    type Target = Currency;
    fn deref(&self) -> &Currency {
        self.0.get().expect(
            "货币在启用时才打开，`load` 里还不能用 / a currency opens when the plugin is enabled and is not ready within `load`",
        )
    }
}
