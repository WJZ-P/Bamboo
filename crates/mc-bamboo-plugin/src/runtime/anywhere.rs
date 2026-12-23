//! 哪条线程都能调的入口。它们不借岛，只读游戏层发布的东西；游戏层在装插件时把实现交进来，快照
//! 是什么类型、什么时候换由实现自己定。没交之前一律返回 `UNAVAILABLE`。
//!
//! Entry points callable on any thread. They borrow no island and only read what the game layer
//! publishes. The game hands in the implementations when it installs plugins and decides itself
//! what the snapshots are and when to replace them; until then every call is `UNAVAILABLE`.
use super::{
    Lease, args::Result, blocks::BlocksAnywhere, frame, players::PlayersAnywhere,
    regions::RegionsAnywhere, server::ServerAnywhere,
};
use crate::{HookTable, abi::Status};
use std::{
    cell::Cell,
    sync::{Arc, OnceLock},
};

/// 游戏层交进来的实现，每样最多一个。 / Implementations from the game layer, at most one of each.
#[derive(Default)]
pub(crate) struct Sources {
    players: OnceLock<Arc<dyn PlayersAnywhere>>,
    blocks: OnceLock<Arc<dyn BlocksAnywhere>>,
    regions: OnceLock<Arc<dyn RegionsAnywhere>>,
    server: OnceLock<Arc<dyn ServerAnywhere>>,
}

macro_rules! sources {
    ($($field:ident: $source:ident, $serve:ident;)*) => {
        impl HookTable {$(
            #[doc = concat!("交进 [`", stringify!($source), "`] 的实现，只认第一次。实现里不要存 `HookTable`，会互相拿着不放。")]
            #[doc = ""]
            #[doc = concat!("Hand in the [`", stringify!($source), "`] implementation; only the first counts. Do not keep a `HookTable` inside it, that would be a reference cycle.")]
            pub fn $serve(&self, source: Arc<dyn $source>) {
                let _ = self.frozen.anywhere.$field.set(source);
            }

            pub(super) fn $field(&self) -> &dyn $source {
                self.frozen.anywhere.$field.get().map_or(&(), |source| &**source)
            }
        )*}
        $(impl $source for () {})*
    };
}
sources! {
    players: PlayersAnywhere, serve_players;
    blocks: BlocksAnywhere, serve_blocks;
    regions: RegionsAnywhere, serve_regions;
    server: ServerAnywhere, serve_server;
}

thread_local! {
    /// 补全线程上没有回调帧，这里记着是替谁算。
    /// The suggestion worker has no callback frame; this tells whom it works for.
    static READER: Cell<Option<(*const HookTable, usize)>> = const { Cell::new(None) };
}

/// 这段时间里本线程算在 `plugin` 名下。 / Calls on this thread count as `plugin`'s meanwhile.
pub(super) fn reading_as<T>(hooks: &HookTable, plugin: usize, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<(*const HookTable, usize)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            READER.set(self.0);
        }
    }
    let _restore = Restore(READER.replace(Some((hooks, plugin))));
    work()
}

/// 回调、后台任务、网络回调和补全里都行；第二个参数是插件的装载序。
/// Works in callbacks, background tasks, network callbacks and suggestions; the second argument
/// is the plugin's load index.
pub(super) fn anywhere<T>(work: impl FnOnce(&HookTable, usize) -> Result<T>) -> Result<T> {
    frame(|active| match active {
        Some(active) if active.lease.is_some_and(Lease::revoked) => Err(Status::NO_CONTEXT),
        Some(active) => work(active.hooks, active.index),
        // 指针只在 `reading_as` 里有效，那里的借用比这次调用活得久。
        // Set only inside `reading_as`, whose borrow outlives this call.
        None => match READER.get() {
            Some((hooks, plugin)) => work(unsafe { &*hooks }, plugin),
            None => Err(Status::NO_CONTEXT),
        },
    })
}
