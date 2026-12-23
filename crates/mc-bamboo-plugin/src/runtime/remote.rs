//! 插件自己的线程回到世界的路。句柄是一个编号，表里只有弱引用：插件停用、关服、整张表都没了以后，
//! 旧编号只会得到 `NO_CONTEXT`，不会碰到已经放掉的东西。
//!
//! The way back into the world from a plugin's own threads. A handle is a number and the table
//! behind it holds weak references only: once the plugin is disabled, the server stops or the
//! whole hook table is gone, an old number answers `NO_CONTEXT` and touches nothing freed.
use super::{Scheduled, args::Result, timers};
use crate::{
    Frozen, HookTable, Plugin,
    abi::{self, Handle, Status},
};
use std::{
    collections::HashMap,
    sync::{
        LazyLock, PoisonError, RwLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

/// 一个插件最多这么多件在等。 / Tasks one plugin may have waiting.
pub(crate) const WAITING: usize = 65_536;

type Table = HashMap<Handle, (Weak<Frozen>, usize)>;
static REMOTES: LazyLock<RwLock<Table>> = LazyLock::new(RwLock::default);

/// 这个插件的句柄，同一个插件每次拿到的一样。 / This plugin's handle, the same on every call.
pub(super) fn issue(hooks: &HookTable, index: usize) -> Handle {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    *hooks.frozen.plugins[index].remote.get_or_init(|| {
        let handle = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut table = REMOTES.write().unwrap_or_else(PoisonError::into_inner);
        table.retain(|_, (frozen, _)| frozen.strong_count() != 0);
        table.insert(handle, (std::sync::Arc::downgrade(&hooks.frozen), index));
        handle
    })
}

/// 句柄还有效时用它的插件。 / Use the plugin behind a handle that is still valid.
fn with<T>(
    remote: Handle,
    work: impl FnOnce(&HookTable, usize, &Plugin) -> Result<T>,
) -> Result<T> {
    let found = REMOTES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&remote)
        .and_then(|(frozen, index)| Some((frozen.upgrade()?, *index)));
    let (frozen, index) = found.ok_or(Status::NO_CONTEXT)?;
    let plugin = frozen.plugins[index].clone();
    if plugin.disabled() || frozen.stopped.load(Ordering::SeqCst) {
        return Err(Status::NO_CONTEXT);
    }
    let hooks = HookTable {
        frozen,
        parity: false,
        #[cfg(feature = "test-observer")]
        observer: None,
    };
    work(&hooks, index, &plugin)
}

pub(super) fn schedule(remote: Handle, plan: abi::TaskPlan, task: abi::Task) -> Result<()> {
    let target = timers::target(&plan).ok_or(Status::INVALID)?;
    with(remote, |hooks, index, plugin| {
        let reserved = plugin
            .waiting
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                (count < WAITING).then_some(count + 1)
            });
        reserved.map_err(|_| Status::REFUSED)?;
        let timer = match plan.period {
            0 => Ok(0),
            period => plugin.timers.reserve(period),
        };
        let sent = timer.and_then(|timer| {
            let status = hooks.queue_return(Scheduled {
                timer,
                goal: false,
                plugin: index,
                target,
                delay: plan.delay.max(1),
                task,
                counted: true,
            });
            if status != Status::OK {
                plugin.timers.remove(timer);
                return Err(status);
            }
            Ok(())
        });
        if sent.is_err() {
            plugin.settled();
        }
        sent
    })
}

pub(super) fn log(remote: Handle, level: u8, text: &str) -> Result<()> {
    with(remote, |_, _, plugin| {
        plugin.logs.write(level, text);
        Ok(())
    })
}
