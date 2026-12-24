//! 一批任务一起撤，一批玩家各做一件。 / Withdrawing tasks together, and one task per player.
use super::{
    error::{Outcome, Result, blame},
    id::PlayerId,
    player::Player,
    server::Server,
};
use crate::Status;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// 一批任务和流程，一次全撤掉，用在一局小游戏上：开局建一个，散场 `cancel()`。
///
/// 撤掉的那一刻起，组里还没跑的都不会再跑，已经在路上的到期直接丢掉；正在跑的那一次会跑完，流程停在
/// 下一个 `.await`。撤过的组不再收新任务：再加进来的也不会跑，下一局另建一个。
///
/// A batch of tasks and flows withdrawn in one go, such as a minigame round: create one at the
/// start and `cancel()` at the end.
///
/// From then on nothing in the group starts, and what is already on its way is dropped when due.
/// A run in progress finishes, and a flow ends at its next `.await`. A cancelled group stays
/// closed: tasks added later never run either, so create a new one for the next round.
#[derive(Clone, Debug, Default)]
pub struct TaskGroup(Arc<AtomicBool>);
impl TaskGroup {
    /// 空的一组。 / An empty group.
    pub fn new() -> Self {
        Self::default()
    }
    /// 全部撤掉，任何线程都行。 / Withdraws everything, from any thread.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    /// 撤过了没有。 / Whether it was cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// 对一批玩家各做一件事，每个人都在自己的岛上。人不在就跳过，不算错。
/// One task for each of several players, each on their own island. Those offline are skipped.
#[must_use = "要用 `each` 才会提交 / submit it with `each`"]
pub struct Players<'a> {
    server: Server<'a>,
    ids: Vec<PlayerId>,
    delay: u32,
    group: Option<TaskGroup>,
}
impl Players<'_> {
    /// 等多少刻再跑，缺省一刻。 / How many ticks to wait, one by default.
    pub fn after(mut self, ticks: u32) -> Self {
        self.delay = ticks;
        self
    }
    /// 归到一组。 / Joins a group.
    pub fn group(mut self, group: &TaskGroup) -> Self {
        self.group = Some(group.clone());
        self
    }
    /// 各投一件，返回投出去几件。各座岛同时在跑，先后没有保证。
    /// Submits one each and returns how many. Islands run at the same time in no fixed order.
    #[track_caller]
    pub fn each<P: 'static, O: Outcome, F>(self, f: F) -> Result<usize>
    where
        F: Fn(&P, Player<'_>) -> O + Send + Sync + 'static,
    {
        blame!({
            let (f, mut sent) = (Arc::new(f), 0);
            for id in self.ids {
                if self.server.core.handle(id) == 0 {
                    continue;
                }
                let (f, mut task) = (f.clone(), self.server.with(id).after(self.delay));
                if let Some(group) = &self.group {
                    task = task.group(group);
                }
                match task.run(move |me: &P, player: Player| f(me, player)) {
                    Ok(_) => sent += 1,
                    // 刚好这时走了。 / Left at this very moment.
                    Err(error)
                        if matches!(error.status(), Some(Status::NOT_FOUND | Status::GONE)) => {}
                    Err(error) => return Err(error),
                }
            }
            Ok(sent)
        })
    }
}
impl<'a> Server<'a> {
    /// 对这些玩家各做一件事，接着调 [`Players::each`]。
    /// One task for each of these players; go on with [`Players::each`].
    pub fn players(self, ids: impl IntoIterator<Item = PlayerId>) -> Players<'a> {
        Players {
            server: self,
            ids: ids.into_iter().collect(),
            delay: 1,
            group: None,
        }
    }
    /// 对每名在线玩家各做一件事，返回投出去几件。
    /// One task for everyone online, returning how many were submitted.
    #[track_caller]
    pub fn each<P: 'static, O: Outcome, F>(self, f: F) -> Result<usize>
    where
        F: Fn(&P, Player<'_>) -> O + Send + Sync + 'static,
    {
        blame!(
            self.players(self.online()?.into_iter().map(Player::id))
                .each(f)
        )
    }
}
