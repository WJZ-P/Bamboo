//! 插件自己的线程回到世界的路。句柄是一个编号，表里只有弱引用：插件停用、关服、整张表都没了以后，
//! 旧编号只会得到 `NO_CONTEXT`，不会碰到已经放掉的东西。
//!
//! The way back into the world from a plugin's own threads. A handle is a number and the table
//! behind it holds weak references only: once the plugin is disabled, the server stops or the
//! whole hook table is gone, an old number answers `NO_CONTEXT` and touches nothing freed.
use super::{
    Scheduled, admit,
    args::{Result, check},
    timers,
};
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
    let dead = || crate::fail!(NO_CONTEXT, "the remote is no longer valid");
    let (frozen, index) = found.ok_or_else(dead)?;
    let plugin = frozen.plugins[index].clone();
    if plugin.disabled() || frozen.stopped.load(Ordering::SeqCst) {
        return Err(dead());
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
    check(task.call.is_some(), (), "the task has no function")?;
    let target = timers::target(&plan).ok_or_else(|| {
        crate::fail!(
            INVALID,
            "target kind {} does not exist, or its chunk is outside the world",
            plan.kind
        )
    })?;
    with(remote, |hooks, index, plugin| {
        admit(hooks, plugin)?;
        let timer = match plan.period {
            0 => Ok(0),
            period => plugin.timers.reserve(period),
        };
        let sent = timer.and_then(|timer| {
            let status = hooks.return_to_world(Scheduled {
                timer,
                goal: false,
                counted: true,
                plugin: index,
                target,
                delay: plan.delay.max(1),
                task,
                promised: false,
            });
            if status != Status::OK {
                plugin.timers.remove(timer);
                return Err(status);
            }
            Ok(())
        });
        sent.inspect_err(|_| plugin.settled())
    })
}

pub(super) fn log(remote: Handle, level: u8, text: &str) -> Result<()> {
    with(remote, |_, _, plugin| {
        plugin.logs.write(level, text);
        Ok(())
    })
}
