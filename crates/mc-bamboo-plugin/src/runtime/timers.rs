//! Plugin-local timer ownership. No lock is held across a game or plugin callback.
use super::{Handle, Scheduled, Status, Target, abi, active, context, early};
use std::{
    collections::BTreeMap,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
};

/// A cancelled entry stays charged until delivery so cancel/resubmit cannot
/// grow the world's delayed queue without bound. Legacy tasks bypass this table.
#[derive(Default)]
pub(crate) struct Timers(Mutex<BTreeMap<Handle, Option<u32>>>);

impl Timers {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<Handle, Option<u32>>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
    pub(super) fn reserve(&self, period: u32) -> Result<Handle, Status> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut slots = self.lock();
        if slots.len() >= 4096 {
            return Err(Status::REFUSED);
        }
        let id = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
            .map_err(|_| Status::REFUSED)?;
        slots.insert(id, Some(period));
        Ok(id)
    }
    fn cancel(&self, id: Handle) -> bool {
        self.lock().get_mut(&id).and_then(Option::take).is_some()
    }
    pub(super) fn pending(&self, id: Handle) -> bool {
        self.lock().get(&id).is_some_and(Option::is_some)
    }
    pub(super) fn remove(&self, id: Handle) {
        self.lock().remove(&id);
    }
    pub(super) fn begin(&self, id: Handle, retired: bool) -> Option<u32> {
        let mut slots = self.lock();
        let period = slots.get(&id).copied().flatten();
        if retired || !matches!(period, Some(1..)) {
            slots.remove(&id);
        }
        period.map(|v| if retired { 0 } else { v })
    }
}

/// 计划说的目标，种类或坐标不对是 `None`。 / Where a plan runs, `None` for a bad kind or chunk.
pub(super) fn target(plan: &abi::TaskPlan) -> Option<Target> {
    Some(match plan.kind {
        abi::TASK_GLOBAL => Target::Global,
        abi::TASK_CHUNK
            if plan.chunk_x.unsigned_abs() <= 1_875_000
                && plan.chunk_z.unsigned_abs() <= 1_875_000 =>
        {
            Target::At(plan.dimension, plan.chunk_x, plan.chunk_z)
        }
        abi::TASK_PLAYER => Target::Player(plan.uuid),
        abi::TASK_ENTITY => Target::Entity(plan.uuid),
        _ => return None,
    })
}

pub(crate) unsafe extern "C" fn schedule(
    plan: abi::TaskPlan,
    task: abi::Task,
    out: *mut Handle,
) -> Status {
    if task.call.is_none() || out.is_null() {
        return early!(
            INVALID,
            "the task has no function, or the output pointer is null"
        );
    }
    let Some(target) = target(&plan) else {
        return early!(
            INVALID,
            "target kind {} does not exist, or its chunk is outside the world",
            plan.kind
        );
    };
    context(|ctx, plugin| {
        active(|frame| {
            let Some(frame) = frame else {
                return Status::NO_CONTEXT;
            };
            if frame.hooks.frozen.executor.closed() {
                return super::stopping();
            }
            let delay = plan.delay.max(1);
            if ctx.tick().checked_add(i64::from(delay)).is_none() {
                return Status::REFUSED;
            }
            let timers = &frame.plugin.timers;
            let Ok(timer) = timers.reserve(plan.period) else {
                return crate::fail!(REFUSED, "this plugin already has 4096 timers");
            };
            let status = ctx.schedule(Scheduled {
                goal: false,
                counted: false,
                plugin,
                target,
                delay,
                task,
                timer,
                promised: false,
            });
            if status == Status::OK {
                unsafe { out.write(timer) }
            } else {
                timers.remove(timer)
            }
            status
        })
    })
}

pub(crate) unsafe extern "C" fn cancel_task(id: Handle, cancelled: *mut u8) -> Status {
    if id == 0 || cancelled.is_null() {
        return early!(INVALID, "the timer is 0, or the output pointer is null");
    }
    context(|_, _| {
        active(|frame| {
            let Some(frame) = frame else {
                return Status::NO_CONTEXT;
            };
            unsafe { cancelled.write(frame.plugin.timers.cancel(id).into()) };
            Status::OK
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellation_is_owned_and_retirement_is_terminal() {
        let a = Timers::default();
        let b = Timers::default();
        let once = a.reserve(0).unwrap();
        assert_eq!(a.begin(once, false), Some(0));
        assert_eq!(a.begin(once, false), None);
        let id = a.reserve(3).unwrap();
        assert!(!b.cancel(id));
        assert_eq!(a.begin(id, false), Some(3));
        assert!(a.cancel(id));
        assert!(!a.cancel(id));
        assert_eq!(a.begin(id, false), None);
        let id = a.reserve(2).unwrap();
        assert_eq!(a.begin(id, true), Some(0));
        assert!(!a.pending(id));
        assert!(a.lock().is_empty());
    }
}
