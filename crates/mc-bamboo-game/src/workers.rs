//! 玩家段里「每个人各算各的」的活分给实体工作池。
//!
//! 一个岛的一刻在一条线程上跑，人扎堆时全落在这条线程上。其中有些活每名玩家只读共同的数据、
//! 只写自己的状态和自己的出站缓冲，可以切成几段同时做；切成几段、谁先做完都不影响结果。
//! 用的就是实体算阶段那份工作池（这时它闲着），不另外起线程。
//!
//! Hands the per-player work of the player segment to the entity worker pool.
//!
//! An island's tick runs on one thread, so a crowd lands on that thread as a whole. Some of
//! the work reads only shared data and writes only the player's own state and outbound
//! buffer; it can be cut into shares that run at once, and neither the number of shares nor
//! their finishing order changes the result. It borrows the pool of the entity compute phase
//! (idle at that point) instead of starting threads.

use mc_bamboo_blocks::entity::parallel::{Executor, WorkerPool};

/// 岛的一刻手里的工作池：齐步驱动传进来的那份，或者 tick 线程自己留的那份。
///
/// The worker pool an island's tick has at hand: the one the lockstep drive passes in, or the
/// one the tick thread keeps for itself.
#[derive(Clone, Copy)]
pub(crate) struct Workers<'p> {
    pool: Option<&'p WorkerPool>,
    threads: usize,
}

impl<'p> Workers<'p> {
    /// 只用当前线程。 / The current thread only.
    pub(crate) const NONE: Self = Self {
        pool: None,
        threads: 0,
    };

    pub(crate) fn new(pool: Option<&'p WorkerPool>, threads: usize) -> Self {
        Self { pool, threads }
    }

    /// [`Self::share`] 会把这么多件活切成几段；1 是整个在当前线程上做。
    ///
    /// How many shares [`Self::share`] cuts this much work into; 1 means the current thread does
    /// all of it.
    pub(crate) fn parts(self, items: usize, least: usize) -> usize {
        let threads = self.pool.map_or(self.threads, Executor::parallelism);
        if threads < 2 || items < least {
            return 1;
        }
        // 段数是线程数的两倍：哪条线程来晚了，它那份别人能接走。
        // Twice as many shares as threads: a late thread's part is picked up by the others.
        items.min(threads * 2)
    }

    /// `items` 有 `least` 个以上时切成几段分给工作池，每段在一条线程上按原来的先后做；不够多
    /// 或者没有工作池时整个在当前线程上做（叫醒别的线程也要几微秒）。都做完才返回。
    ///
    /// With at least `least` items, cut them into shares for the pool, each handled in order on
    /// one thread; with fewer, or without a pool, do them all on the current thread (waking
    /// others costs microseconds too). Returns once everything is done.
    pub(crate) fn share<T: Send>(
        self,
        items: &mut [T],
        least: usize,
        work: impl Fn(&mut [T]) + Sync,
    ) {
        let parts = self.parts(items.len(), least);
        if parts == 1 {
            work(items);
            return;
        }
        let share = items.len().div_ceil(parts);
        let work = &work;
        let jobs = items
            .chunks_mut(share)
            .map(|items| {
                let job: Box<dyn FnOnce() + Send + '_> = Box::new(move || work(items));
                job
            })
            .collect();
        match self.pool {
            Some(pool) => pool.run(jobs),
            None => crate::interaction::with_local_entity_pool(self.threads, |pool| pool.run(jobs)),
        }
    }
}
