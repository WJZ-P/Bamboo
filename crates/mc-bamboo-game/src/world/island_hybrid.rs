//! 混合驱动（岛的实施计划 5.5，第 10 步第三段）。
//!
//! 多岛开着、分离驱动时，主控每一刻把停放着的岛派给 tick 线程池，只等到这一刻的截止
//! 时间；到点没回来的岛这一刻不等，主控和别的岛照常进下一刻，慢岛欠着刻、回来以后连续
//! 追赶。所有岛都按时回来时，每一步的先后和以前「全部等齐」一行不差。
//!
//! 这里放的是只属于混合驱动的东西：
//!
//! - 一刻里的收岛、派出、等待、落地、追赶（计划 5.5.1）；
//! - 岛没停放时主控的事怎么排队（计划 5.5.2）：玩家的入站消息按来源排、等全部岛停放的
//!   事整件排，能做的时候按原来的先后做；
//! - 给不在主控手里的岛的出站投递（计划 5.5.3）；
//! - 存盘名单留给不在的岛、关服时把岛收回来、岛 panic 时收齐再抛（计划 5.5.5）；
//! - 测试专用的「某岛第 N 到 M 刻不回来」（计划 5.5.7）。
//!
//! 别的驱动下这里的队列和表一直是空的，[`World::accept_message`]、[`World::run_or_hold`]、
//! [`World::land_island`] 都退化成当场做。
//!
//! The hybrid drive (island plan 5.5, step 10 part three). With multi-island
//! mode on and the detached drive, the master hands the parked islands to the
//! tick threads every tick and waits only until that tick's deadline; an
//! island that is not back is not waited for, the master and the other
//! islands go on, and the slow island owes ticks and catches up back to back
//! once it returns. When every island is on time, each step happens in the
//! same order as the old wait-for-all drive.
//!
//! This module holds what belongs to the hybrid drive alone: taking islands
//! in, dispatching, waiting, landing and catching up (5.5.1); queueing the
//! master's work while islands are away (5.5.2); deferred outbound delivery
//! for islands that are away (5.5.3); save lists kept for absent islands,
//! recalling islands at shutdown and raising an island panic once the others
//! are back (5.5.5); and the test-only "island X stays away for ticks N to M"
//! (5.5.7). Under the other drives its queues stay empty and
//! [`World::accept_message`], [`World::run_or_hold`] and
//! [`World::land_island`] simply act at once.

use std::{
    any::Any,
    collections::{BTreeMap, BTreeSet, VecDeque},
    ops::ControlFlow,
    time::{Duration, Instant},
};

use mc_bamboo_core::{ChunkPos, scope_profile::scope};
use mc_bamboo_protocol::packet::play::PlayRequest;
use mc_bamboo_storage::player_data::PlayerData;
use mc_bamboo_world::director::{HOME_REGION, Owner, RegionId, TicketOp};
use tracing::{error, warn};

use super::{ISLAND_SLOW_REPORT, ISLAND_WAIT_SLICE, World, WorldStop};
use crate::{
    command::console,
    inbound::{Inbound, JoinRequest, PlayerId, Sequenced},
    island::{Borrow, IslandAccess, IslandDrive, SavePlan, SaveReport},
    island_pool::{HandBack, Wait},
    links::FanOut,
    profiler::{Metric, Phase},
    world_state::RespawnData,
};

/// 岛最多欠这么多刻（2 秒，同 `MAX_CATCH_UP`）；回来时欠得更多就全部丢掉（计划 5.5.1）。
///
/// The most ticks an island may owe (2 seconds, as `MAX_CATCH_UP`); owing
/// more when it returns drops them all (plan 5.5.1).
pub(crate) const MAX_DEBT: u32 = 40;

/// 一件等着做的事是谁发起的：同一来源的事严格按先后做（计划 5.5.2）。
///
/// Who started a piece of held work; work of one source runs strictly in
/// order (plan 5.5.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Source {
    /// 主控自己：控制台命令、白名单重载、`/save-all` 和它的反馈、自动保存。
    Master,
    /// 一名玩家：他的进服、请求和离开。
    Player(PlayerId),
}

/// 主控发起、要等全部岛停放的一件事。
///
/// A piece of master work that waits for every island to be parked.
pub(crate) type Work = Box<dyn FnOnce(&mut World) + Send>;

/// 一件排着队的事（计划 5.5.2）。
///
/// One piece of held work (plan 5.5.2).
pub(crate) enum Held {
    /// 一条入站消息，要的岛还没停放。
    Message(Box<Inbound>),
    /// 票已经挂上、等目标岛停放的进服。
    Join(Box<PendingJoin>),
    /// 主控自己的一件事，等全部岛停放。
    Work(Work),
}

impl Held {
    /// 还没进来的玩家的进服请求。 / The request of a player who is not in yet.
    fn join_request(&self) -> Option<&JoinRequest> {
        match self {
            Self::Join(pending) => Some(&pending.request),
            Self::Message(message) => match &**message {
                Inbound::Join(request) => Some(request),
                _ => None,
            },
            Self::Work(_) => None,
        }
    }
}

/// 进服的前一半做完以后留下的东西（见 `World::begin_join`）。
///
/// What the first half of a join leaves behind (see `World::begin_join`).
pub(crate) struct PendingJoin {
    pub(crate) request: JoinRequest,
    pub(crate) permission_level: u8,
    pub(crate) is_op: bool,
    pub(crate) restored: Option<PlayerData>,
    pub(crate) lookup_rider_anger: bool,
    pub(crate) game_mode: mc_bamboo_protocol::packet::play::GameMode,
    pub(crate) join_spawn: RespawnData,
    pub(crate) difficulty_frames: Vec<u8>,
    pub(crate) spawn_chunk: ChunkPos,
}

/// 混合驱动的状态，全部只由主控线程读写（计划 5.5.6）。
///
/// The hybrid drive's state, read and written by the master thread only
/// (plan 5.5.6).
#[derive(Default)]
pub(crate) struct HybridState {
    frozen_ticks: u64,
    home_frozen_debt: u32,
    /// 岛交回（落座）时并进来的信箱计数（交付，收回）：岛这一刻在自己的线程上收下 /
    /// 交还了多少区块。每刻的统计点记进剖析器后清零。只是统计。
    ///
    /// Mailbox counts (delivered, reclaimed) folded in as islands are seated:
    /// how many chunks each took / gave back on its own thread in that tick.
    /// Cleared once the per-tick recording point has recorded them. Statistics only.
    pub(crate) mail_counts: (usize, usize),
    /// 这一刻等岛等到什么时候。`None`（直接调 `World::tick`）等全部岛回来。
    ///
    /// How long this tick waits for islands. `None` (a direct `World::tick`)
    /// waits for every island.
    pub(crate) deadline: Option<Instant>,
    /// 混合驱动跑到第几刻（从 1 起）。
    pub(crate) tick: u64,
    /// 每个不在主控手里的岛的出站队列（计划 5.5.3）。停放着的岛没有条目。
    ///
    /// The outbound queue of each island that is away (plan 5.5.3). Parked
    /// islands have no entry.
    pub(crate) fan_out: BTreeMap<RegionId, Vec<FanOut>>,
    /// 排着队的事，按来源分；每条带着排进来的先后。
    ///
    /// Held work by source, each entry with its arrival order.
    held: BTreeMap<Source, VecDeque<(u64, Held)>>,
    held_order: u64,
    /// 正在进服的玩家：票已经挂上，人还没放进岛。
    ///
    /// Players still joining: ticket placed, not on an island yet.
    pub(crate) joining: BTreeSet<PlayerId>,
    /// 留给不在主控手里的岛的存盘名单，落地时并进它的名单（计划 5.5.5）。
    ///
    /// Save lists kept for islands that are away, merged in when they land
    /// (plan 5.5.5).
    pub(crate) plans: BTreeMap<RegionId, SavePlan>,
    /// 落后的岛落地时交出来的存盘报告，下一次排名单时用。
    ///
    /// Save reports handed over when lagging islands landed, used by the next
    /// save planning.
    ///
    /// 每个维度一份：各维度的宿主各排各的名单。
    /// One per dimension: each dimension's host plans its own list.
    pub(crate) reports: mc_bamboo_core::PerDim<SaveReport>,
    /// 落后的岛落地时取走的名单改动，这一刻末尾一起发布。
    pub(crate) admin: crate::admin::AdminChanges,
    /// 家岛欠得太多、整段丢掉的刻数，等下一个函数阶段由主控替它补上那几刻上下文无关的
    /// `#tick`（`World::run_dropped_home_ticks`）。
    ///
    /// Ticks home owed and dropped whole; the next function phase has the master make up
    /// their context-free `#tick` share (`World::run_dropped_home_ticks`).
    pub(crate) home_dropped: u64,
    /// 排着的函数写的全局提交序号（[`crate::global_port::HeldKey::seq`]）。
    ///
    /// The global submission counter of held function writes
    /// ([`crate::global_port::HeldKey::seq`]).
    pub(crate) held_seq: u64,
    /// 有岛在 tick 线程上 panic 了：载荷，收齐别的岛以后在主控线程上抛出。
    ///
    /// An island panicked on its tick thread: the payload, re-raised on the
    /// master thread once the other islands are back.
    panic: Option<Box<dyn Any + Send>>,
    /// 等岛的时候已经等够了关服的超时：关服不用再等一遍。
    gave_up: bool,
    /// 登录包里的人数上限（家岛不在主控手里时进服复查名单要用）。
    pub(crate) max_players: i32,
    /// 岛卡死的兜底（计划 5.6）：玩家的第二个出口、等着判死的岛、判死记录。
    ///
    /// The dead-island fallback (plan 5.6): players' second exits, islands
    /// waiting to be declared dead and the death records.
    pub(crate) death: super::island_death::DeathState,
    /// 测试专用：哪个岛在哪几刻不回来（计划 5.5.7）。
    #[cfg(test)]
    pub(crate) stalls: Vec<Stall>,
    /// 测试专用：故意改坏的开关（改坏确认）。
    #[cfg(test)]
    pub(crate) breaks: Breaks,
}

impl HybridState {
    /// 这个人的进服做到一半，存档已经选好了。
    /// This person is halfway through joining, with their save already chosen.
    pub(super) fn is_joining(&self, uuid: uuid::Uuid) -> bool {
        let mut held = self.held.values().flatten();
        held.any(|(_, held)| matches!(held, Held::Join(join) if join.request.uuid == uuid))
    }

    /// 取出还没进来（在等目标岛，或者在等同一账号的上一次离开）的玩家的队列里已经到达的
    /// 消息。他们的队列还没挂到任何岛上，不取的话他的离开永远到不了，等着的进服也就撤不掉。
    ///
    /// Drain the queues of players still joining (waiting for the target
    /// island, or for the same account's previous leave). Their queues hang on
    /// no island yet; without this a leave would never arrive and the waiting
    /// join could not be cancelled.
    pub(super) fn drain_joining(&self, out: &mut Vec<Sequenced>) {
        for queue in self.held.values() {
            for (_, held) in queue {
                if let Some(request) = held.join_request() {
                    request.inbox.drain_into(out);
                }
            }
        }
    }

    /// 丢掉一个来源排着队的全部事（它的岛被判死了，计划 5.6.2）。
    ///
    /// Drop everything held for one source (its island was declared dead,
    /// plan 5.6.2).
    pub(crate) fn forget_source(&mut self, source: Source) {
        self.held.remove(&source);
    }

    /// 主控这边还排着这名玩家的事（他后面的请求要接着排，不能交给岛先做）。
    ///
    /// Whether the master still holds work of this player (later requests
    /// queue behind it and cannot go to the island first).
    pub(crate) fn holds(&self, player: PlayerId) -> bool {
        self.held
            .get(&Source::Player(player))
            .is_some_and(|queue| !queue.is_empty())
    }

    /// 排着队的事的件数。
    #[cfg(test)]
    pub(crate) fn held_len(&self) -> usize {
        self.held.values().map(VecDeque::len).sum()
    }

    /// 这名玩家排着队、还没做的请求。
    ///
    /// The requests of this player that are held and not run yet.
    #[cfg(test)]
    pub(crate) fn held_requests(&self, player: PlayerId, mut each: impl FnMut(&PlayRequest)) {
        for (_, held) in self.held.get(&Source::Player(player)).into_iter().flatten() {
            if let Held::Message(message) = held
                && let Inbound::Request { request, .. } = &**message
            {
                each(request);
            }
        }
    }
}

/// 测试专用：岛 `island` 在混合驱动的第 `from` 到 `to` 刻（含）派出去以后不回来。
///
/// Test only: island `island`, once dispatched during hybrid ticks `from` to
/// `to` (inclusive), does not come back.
#[cfg(test)]
pub(crate) struct Stall {
    pub(crate) island: RegionId,
    pub(crate) from: u64,
    pub(crate) to: u64,
    /// 已经卡在 tick 线程上：开闸用的标志。
    gate: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

/// 测试专用：故意改坏混合驱动的某一处，确认对应的测试会因为它失败。正式构建里不存在。
///
/// Test only: break one part of the hybrid drive on purpose to confirm the
/// matching test fails because of it. Absent in production builds.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Breaks {
    /// 不给投给不存在的岛编号的信建岛（上一任的疑点 3 原样）。
    pub(crate) no_islands_for_mail: bool,
    /// 命令不等全部岛停放，只作用于停放着的岛。
    pub(crate) commands_do_not_wait: bool,
    /// 丢掉给不在的岛的出站投递。
    pub(crate) drop_fan_out: bool,
    /// 给不在的岛的出站投递落地时倒着发。
    pub(crate) reverse_fan_out: bool,
    /// 慢岛回来以后不追赶。
    pub(crate) no_catch_up: bool,
    /// 排着队的事倒着做。
    pub(crate) held_backwards: bool,
    /// 排着队的事排进来就丢掉。
    pub(crate) drop_held: bool,
    /// 给不在的岛的出站投递抄两份（发两遍）。
    pub(crate) fan_out_twice: bool,
    /// 卷进不在的岛的拆合直接丢掉，不留着。
    pub(crate) forget_blocked_topology: bool,
}

impl World {
    /// 是不是混合驱动：多岛开着并且分离驱动（计划 5.5）。
    ///
    /// Whether the hybrid drive is in charge: multi-island mode with the
    /// detached drive (plan 5.5).
    pub(crate) fn hybrid(&self) -> bool {
        self.master.islands_mode && self.master.drive == IslandDrive::Detached
    }

    /// 未签名消息和过期判断用的现在（照停放着的岛的；测试可以钉死）。
    pub(super) fn clock_millis(&self) -> i64 {
        match self.islands.template() {
            Some(id) => self.islands.get(id).expect("停放着").region.now_millis(),
            None => crate::secure_chat::now_millis(),
        }
    }

    /// 登录包里的人数上限。
    pub(super) fn max_players(&self) -> i32 {
        match self.islands.template() {
            Some(id) => self.islands.get(id).expect("停放着").region.max_players(),
            None => self.master.hybrid.max_players,
        }
    }

    /// 给这名玩家发反馈时在哪个岛上做：他所在的岛，不然是家岛（或者别的停放着的岛）。
    ///
    /// The island to run feedback for this player on: theirs, otherwise home
    /// (or another parked island).
    pub(super) fn island_for_feedback(&self, source: PlayerId) -> RegionId {
        self.islands
            .island_of_player(source)
            .filter(|&id| self.islands.is_parked(id))
            .or_else(|| self.islands.template())
            .unwrap_or(HOME_REGION)
    }

    // ---- 排队（计划 5.5.2） / Holding (plan 5.5.2) ----

    /// 处理一条入站消息：现在能做就做；它要的岛没停放，或者同一来源前面还有事排着，就
    /// 排进这个来源的队列，保持先后。关服消息由调用方处理。
    ///
    /// Handle one inbound message: run it now if possible; if an island it
    /// needs is not parked, or its source already has held work, queue it
    /// behind that source to keep the order. Shutdown is the caller's.
    pub(crate) fn accept_message(&mut self, message: Inbound) {
        let source = match &message {
            Inbound::Join(request) => Source::Player(request.id),
            Inbound::Request { player, .. } | Inbound::Leave { player } => Source::Player(*player),
            Inbound::Latency { player, millis } => {
                self.master.global.set_latency(*player, *millis);
                return;
            }
            Inbound::Panel(ask) if ask.looks() => {
                if let Inbound::Panel(ask) = message {
                    self.answer_look(*ask);
                }
                return;
            }
            // 看一个人身上的，和他自己的请求排一条队；他不在线就现在答，不等别的事。
            // What someone carries is in line with their own requests. With them offline it is
            // answered now, behind nothing.
            Inbound::Panel(ask) if ask.of_player().is_some() => {
                let uuid = ask.of_player().expect("刚看过");
                match self.master.global.player_with_uuid(uuid) {
                    Some(player) => Source::Player(player),
                    None => {
                        if let Err(held) = self.try_message(message) {
                            self.hold(Source::Master, held);
                        }
                        return;
                    }
                }
            }
            Inbound::WhitelistReload(_)
            | Inbound::ConsoleCommand(_)
            | Inbound::ConsoleRequest(..)
            | Inbound::Management(_)
            | Inbound::Panel(_)
            | Inbound::RconCommand(..)
            | Inbound::Backup(_)
            | Inbound::Shutdown => Source::Master,
        };
        if self
            .master
            .hybrid
            .held
            .get(&source)
            .is_some_and(|queue| !queue.is_empty())
        {
            if let Inbound::Leave { player } = &message
                && self.cancel_pending_join(*player)
            {
                return;
            }
            self.hold(source, Held::Message(Box::new(message)));
            return;
        }
        if let Err(held) = self.try_message(message) {
            self.hold(source, held);
        }
    }

    /// 主控自己的一件要全部岛停放的事：全部停放着、前面也没有排着的就当场做，不然排队。
    ///
    /// A piece of master work that needs every island parked: run now if they
    /// all are and nothing of the master's is held, otherwise queue it.
    pub(super) fn run_or_hold(&mut self, work: Work) {
        let queued = self
            .master
            .hybrid
            .held
            .get(&Source::Master)
            .is_some_and(|queue| !queue.is_empty());
        if !queued && self.islands.all_parked() {
            work(self);
        } else {
            self.hold(Source::Master, Held::Work(work));
        }
    }

    fn hold(&mut self, source: Source, held: Held) {
        #[cfg(test)]
        if self.master.hybrid.breaks.drop_held {
            return;
        }
        let state = &mut self.master.hybrid;
        state.held_order += 1;
        state
            .held
            .entry(source)
            .or_default()
            .push_back((state.held_order, held));
    }

    /// 这名玩家的进服还在等、他就离开了：撤票，整条队列作废。返回是不是这种情况。
    ///
    /// The player left while their join was still waiting: drop the ticket and
    /// the whole queue. Returns whether that was the case.
    fn cancel_pending_join(&mut self, player: PlayerId) -> bool {
        let source = Source::Player(player);
        let waiting = self
            .master
            .hybrid
            .held
            .get(&source)
            .and_then(VecDeque::front)
            .is_some_and(|(_, held)| held.join_request().is_some());
        if !waiting {
            return false;
        }
        self.master.hybrid.held.remove(&source);
        self.master.hybrid.joining.remove(&player);
        self.master
            .refused_inboxes
            .retain(|(refused, _)| *refused != player);
        self.apply_ticket_ops([TicketOp::PlayerMoved {
            id: u64::from(player.0 as u32),
            to: None,
        }]);
        true
    }

    /// 试着做一件事。它要的岛没停放时原样退回（计划 5.5.2 的三种等法）。
    ///
    /// Try one piece of work; it is handed back when an island it needs is
    /// not parked (the three kinds of waiting in plan 5.5.2).
    fn try_held(&mut self, held: Held) -> Result<(), Held> {
        match held {
            Held::Message(message) => self.try_message(*message),
            Held::Join(pending) => self.finish_join(pending).map_err(Held::Join),
            Held::Work(work) => {
                if !self.islands.all_parked() {
                    return Err(Held::Work(work));
                }
                work(self);
                Ok(())
            }
        }
    }

    /// 试着处理一条入站消息（见 [`Self::try_held`]）。
    ///
    /// Try one inbound message (see [`Self::try_held`]).
    fn try_message(&mut self, message: Inbound) -> Result<(), Held> {
        let wait = |message: Inbound| Err(Held::Message(Box::new(message)));
        match message {
            Inbound::Join(request) => {
                // 同一账号的上一个玩家还在：他的离开已经发出来了（连接层保证先离开再进），只是
                // 他的岛没停放，还没轮到。等它做完、存好档再进，不然进来用的是旧存档。官方也是
                // 先移走旧的再放新的进来。
                // The same account's previous player is still here: their leave has been sent
                // (the connection layer guarantees leave before join) but their island is away.
                // Wait until it is done and saved, or this join would start from an old save.
                // Vanilla too removes the old player before letting the new one in.
                if self.master.global.player_with_uuid(request.uuid).is_some() {
                    return wait(Inbound::Join(request));
                }
                match self.begin_join(*request) {
                    Some(pending) => self.finish_join(pending).map_err(Held::Join),
                    None => Ok(()),
                }
            }
            Inbound::Request {
                player,
                request,
                in_flight,
            } => {
                let island = self.islands.island_of_player(player);
                let blocked = match island {
                    // 他自己的岛不在主控手里：等它停放。
                    // Their own island is away: wait for it.
                    Some(island) if !self.islands.is_parked(island) => true,
                    Some(_) => self.needs_everyone(player, &request) && !self.islands.all_parked(),
                    None => false,
                };
                if blocked {
                    return wait(Inbound::Request {
                        player,
                        request,
                        in_flight,
                    });
                }
                self.on_request(player, request);
                drop(in_flight);
                Ok(())
            }
            Inbound::Leave { player } => {
                self.collect_pearl_events();
                if !self.owned_pearls_ready(player)
                    || self
                        .islands
                        .island_of_player(player)
                        .is_some_and(|island| !self.islands.is_parked(island))
                {
                    return wait(Inbound::Leave { player });
                }
                self.on_leave(player);
                Ok(())
            }
            Inbound::Latency { player, millis } => {
                self.master.global.set_latency(player, millis);
                Ok(())
            }
            Inbound::WhitelistReload(reload) => {
                if !self.islands.all_parked() {
                    return wait(Inbound::WhitelistReload(reload));
                }
                self.master.global.admin.reload_whitelist(reload.entries);
                let home = self.islands.template().unwrap_or(HOME_REGION);
                self.on_master(home, Borrow::All, |global, region| {
                    crate::command::admin::after_reload(global, region);
                });
                Ok(())
            }
            Inbound::Backup(request) => {
                // 和 `/save-all` 一样，全部岛停放时才能拍下同一时刻的世界。
                // Like `/save-all`, every island must be parked for one consistent moment.
                if !self.islands.all_parked() {
                    return wait(Inbound::Backup(request));
                }
                self.begin_backup(request);
                Ok(())
            }
            // 连接层的控制台线程读到的命令，在世界线程里用服务器控制台来源执行。
            // 控制台没有岛，在主控上执行，别的岛上的玩家借到家岛上（计划 4.4）。
            // A console line read by the connection layer runs here with the
            // server-console source, on the master with every player borrowed (plan 4.4).
            // 开发重启只认服务器控制台：RCON、玩家和命令方块都不走这里。
            // Dev restart is for the server console only: not RCON, players or command blocks.
            Inbound::ConsoleCommand(line)
                if self.plugins.is_some()
                    && self.master.dev_restart.is_some()
                    && crate::dev_restart::is_command(&line) =>
            {
                self.request_dev_restart();
                Ok(())
            }
            Inbound::ConsoleRequest(line, reply) => {
                if !self.islands.all_parked() {
                    return wait(Inbound::ConsoleRequest(line, reply));
                }
                let before = self.master.console_saves.len();
                console::listen(console::Answer::default());
                let done = self.try_message(Inbound::ConsoleCommand(line));
                debug_assert!(done.is_ok(), "岛都停放着，不会再等");
                let answer = console::heard();
                match self.master.console_saves.get_mut(before) {
                    // `save-all` 成没成要等落盘，见 `World::report_save`。
                    // How `save-all` went is known once it is on disk, see `World::report_save`.
                    Some(save) => *save = (answer, Some(reply)),
                    None => reply(answer),
                }
                Ok(())
            }
            Inbound::Management(request) => {
                if !self.islands.all_parked() {
                    return wait(Inbound::Management(request));
                }
                let crate::management::Request {
                    method,
                    argument,
                    reply,
                } = *request;
                let response = self.on_master(HOME_REGION, Borrow::All, |global, region| {
                    crate::management::call(global, region, method, &argument)
                });
                self.follow_player_limit();
                if method == "server/save"
                    && response.is_ok()
                    && let Some(service) = &mut self.master.global.management
                    && let Some(crate::save_session::SaveCommand::SaveAll { source, .. }) =
                        self.master.global.save_requests.last_mut()
                {
                    *source = service.save(reply);
                } else {
                    reply(response);
                }
                Ok(())
            }
            Inbound::Panel(ask) if ask.of_player().is_some() => self
                .answer_carried(*ask)
                .or_else(|ask| wait(Inbound::Panel(Box::new(ask)))),
            Inbound::Panel(ask) => {
                if !self.islands.all_parked() {
                    return wait(Inbound::Panel(ask));
                }
                self.answer_panel(*ask);
                Ok(())
            }
            command @ (Inbound::ConsoleCommand(_) | Inbound::RconCommand(..)) => {
                if !self.islands.all_parked() {
                    return wait(command);
                }
                let (line, source, reply) = match command {
                    Inbound::ConsoleCommand(line) => (line, crate::command::console::SOURCE, None),
                    Inbound::RconCommand(line, reply) => {
                        (line, crate::command::console::RCON, Some(reply))
                    }
                    _ => unreachable!(),
                };
                if source == crate::command::console::SOURCE
                    && crate::plugin::world_events::console_command(&mut self.master.global, &line)
                {
                    return Ok(());
                }
                let borrow = crate::command::borrow::plan_borrow(
                    &self.islands,
                    HOME_REGION,
                    source,
                    line.strip_prefix('/').unwrap_or(&line),
                );
                if self.plugins.is_some() {
                    self.begin_plugin_borrow(HOME_REGION);
                }
                let saves = self.console_saves_asked();
                self.on_master_world(HOME_REGION, borrow, |global, world| {
                    if let Some(reply) = reply {
                        reply(crate::command::console::on_rcon_command_in(
                            global, world, &line,
                        ));
                    } else {
                        crate::command::console::on_console_command_in(global, world, &line);
                    }
                });
                if self.plugins.is_some() {
                    self.finish_plugin_borrow(HOME_REGION);
                }
                for _ in saves..self.console_saves_asked() {
                    self.master.console_saves.push_back(Default::default());
                }
                Ok(())
            }
            Inbound::Shutdown => Ok(()),
        }
    }

    /// 这条请求要看得见全部岛上的玩家：命令（`@a`、玩家名可能指向任何岛上的人）和改规则包
    /// （给全部 OP 的反馈）。规则是「等」，不会只作用于停放的岛（计划 5.5.2）。
    ///
    /// This request must see every island's players: commands (`@a` and names
    /// may point at anyone) and game-rule packets (feedback to every op). The
    /// rule is to wait, never to act on the parked islands only (plan 5.5.2).
    fn needs_everyone(&self, player: PlayerId, request: &PlayRequest) -> bool {
        #[cfg(test)]
        if self.master.hybrid.breaks.commands_do_not_wait {
            return false;
        }
        matches!(
            request,
            PlayRequest::ChatCommand { .. }
                | PlayRequest::SetGameRule { .. }
                | PlayRequest::SetStructureBlock(_)
                | PlayRequest::JigsawGenerate { .. }
        ) || matches!(
            request,
            PlayRequest::TestInstanceBlockAction(action)
                if !crate::test_block_editor::is_query(action.action)
        ) || matches!(
            request,
            PlayRequest::CommandSuggestion { command, .. }
                if self.completion_selects_entities(player, command)
        )
    }

    /// 见 [`crate::command::completion_selects_entities`]。他自己的岛不在时先当不用：反正要等
    /// 它停放，停放后会再问一次。
    ///
    /// See [`crate::command::completion_selects_entities`]. While the player's own island is
    /// away the answer is no: the request waits for it anyway and asks again once it is parked.
    pub(super) fn completion_selects_entities(&self, player: PlayerId, line: &str) -> bool {
        let home = self.islands.island_of_player(player);
        self.islands
            .parked()
            .find(|island| Some(island.id) == home)
            .is_some_and(|home| {
                let level = crate::command::source::level(&home.region, player);
                crate::command::completion_selects_entities(&home.region, player, line, level)
            })
    }

    /// 有没有一件排在队头、要等全部岛停放的事（有的话第 ④ 段先不派岛出去追赶，留到下一刻
    /// 开头凑齐，计划 5.5.2）。
    ///
    /// Whether some queue head waits for every island (if so, part 4 holds
    /// back catch-up dispatches so the islands meet at the next tick start,
    /// plan 5.5.2).
    fn everyone_awaited(&self) -> bool {
        self.master.hybrid.held.values().any(|queue| {
            queue.front().is_some_and(|(_, held)| match held {
                Held::Work(_) => true,
                Held::Join(pending) => pending.lookup_rider_anger,
                Held::Message(message) => match &**message {
                    Inbound::ConsoleCommand(_)
                    | Inbound::ConsoleRequest(..)
                    | Inbound::Management(_)
                    | Inbound::RconCommand(..)
                    | Inbound::Backup(_)
                    | Inbound::WhitelistReload(_) => true,
                    Inbound::Panel(ask) => ask.of_player().is_none(),
                    Inbound::Request {
                        player, request, ..
                    } => {
                        self.needs_everyone(*player, request)
                            && self
                                .islands
                                .island_of_player(*player)
                                .is_some_and(|island| self.islands.is_parked(island))
                    }
                    _ => false,
                },
            })
        })
    }

    /// 把排着队的事里现在能做的做掉，按排进来的先后：每次在各来源的队头里挑最早排进来、
    /// 现在做得动的那一件做，做完重新挑，直到谁的队头都做不动。同一来源永远只看队头，
    /// 所以它的先后不变。别的驱动下队列一直是空的。
    ///
    /// Run whatever held work can run now, in arrival order: each step takes
    /// the earliest-arrived queue head that can run, then looks again, until
    /// no head can move. Only heads are considered, so each source keeps its
    /// order. The queues are always empty under the other drives.
    pub(super) fn drain_held(&mut self) {
        // 判死的岛的后事先办完（撤票、丢掉的区块、让别人看到它的玩家离开），排着的事看到
        // 的才是收拾好的世界（计划 5.6.2）。
        // Finish what dead islands left first (tickets, lost chunks, showing
        // the departures), so held work sees a settled world (plan 5.6.2).
        self.hold_funerals();
        if self.master.hybrid.held.is_empty() {
            return;
        }
        loop {
            let mut heads: Vec<(u64, Source)> = self
                .master
                .hybrid
                .held
                .iter()
                .filter_map(|(source, queue)| self.head_order(queue).map(|order| (order, *source)))
                .collect();
            heads.sort_unstable();
            let mut progressed = false;
            for (_, source) in heads {
                let Some((order, held)) = self.pop_held(source) else {
                    continue;
                };
                match self.try_held(held) {
                    Ok(()) => {
                        // 做了一件可能改全局状态的事以后重发快照，下一件读到的是最新的。
                        // Republish after work that may change global state.
                        self.publish_global();
                        progressed = true;
                        break;
                    }
                    Err(held) => self.unpop_held(source, order, held),
                }
            }
            if !progressed {
                break;
            }
        }
        self.master.hybrid.held.retain(|_, queue| !queue.is_empty());
    }

    fn head_order(&self, queue: &VecDeque<(u64, Held)>) -> Option<u64> {
        #[cfg(test)]
        if self.master.hybrid.breaks.held_backwards {
            return queue.back().map(|(order, _)| *order);
        }
        queue.front().map(|(order, _)| *order)
    }

    fn pop_held(&mut self, source: Source) -> Option<(u64, Held)> {
        let queue = self.master.hybrid.held.get_mut(&source)?;
        #[cfg(test)]
        if self.master.hybrid.breaks.held_backwards {
            return queue.pop_back();
        }
        queue.pop_front()
    }

    fn unpop_held(&mut self, source: Source, order: u64, held: Held) {
        let queue = self.master.hybrid.held.entry(source).or_default();
        #[cfg(test)]
        if self.master.hybrid.breaks.held_backwards {
            queue.push_back((order, held));
            return;
        }
        queue.push_front((order, held));
    }

    // ---- 延后投递（计划 5.5.3） / Deferred delivery (plan 5.5.3) ----

    /// 主控当场做完一件事以后，给每个不在主控手里的岛各抄一份它那部分的投递，接在它的
    /// 出站队列后面。
    ///
    /// After the master did something at once, copy the absent islands' share
    /// of the deliveries onto each one's outbound queue.
    pub(super) fn post_fan_out(&mut self, away: &[RegionId], items: Vec<FanOut>) {
        if items.is_empty() {
            return;
        }
        #[cfg(test)]
        if self.master.hybrid.breaks.drop_fan_out {
            return;
        }
        let cost: usize = items.iter().map(FanOut::cost).sum();
        let (max_items, max_bytes) = self.master.hybrid.death.fan_out_limit();
        for &id in away {
            let queue = self.master.hybrid.fan_out.entry(id).or_default();
            queue.extend(items.iter().cloned());
            #[cfg(test)]
            if self.master.hybrid.breaks.fan_out_twice {
                queue.extend(items.iter().cloned());
            }
            // 出站队列有上限（计划 5.6.5）：超了不丢包，下一个判定点把这个岛判死。
            // The queue is bounded (plan 5.6.5): past the limit nothing is
            // dropped; the island is declared dead at the next check.
            let items_now = queue.len();
            let bytes = self
                .master
                .hybrid
                .death
                .fan_out_bytes
                .entry(id)
                .or_default();
            *bytes = bytes.saturating_add(cost);
            if items_now > max_items || *bytes > max_bytes {
                self.master.hybrid.death.doomed.insert(id);
            }
        }
    }

    // ---- 落地（计划 5.5.1） / Landing (plan 5.5.1) ----

    /// 一个停放着的岛的落地：先按顺序发它不在期间排给它的出站投递，收下留给它的存盘
    /// 名单，再交回（回执给 Director、排队的全局改动由主控应用）。别的驱动下前两样一直
    /// 是空的，就是原来的交回。
    ///
    /// Landing of one parked island: first the outbound deliveries queued
    /// while it was away, in order, and the save list kept for it; then the
    /// hand-back (acks to the Director, queued global changes applied by the
    /// master). Under the other drives the first two are always empty and
    /// this is the old hand-back.
    pub(super) fn land_island(&mut self, id: RegionId) {
        self.master.hybrid.death.fan_out_bytes.remove(&id);
        self.master.hybrid.death.doomed.remove(&id);
        #[cfg_attr(not(test), allow(unused_mut))]
        if let Some(mut items) = self.master.hybrid.fan_out.remove(&id) {
            #[cfg(test)]
            if self.master.hybrid.breaks.reverse_fan_out {
                items.reverse();
            }
            let region = &mut self.islands.get_mut(id).expect("停放着").region;
            crate::links::deliver(region, &items);
        }
        if let Some(plan) = self.master.hybrid.plans.remove(&id) {
            self.islands
                .get_mut(id)
                .expect("停放着")
                .save_plan
                .absorb(plan);
        }
        self.hand_back_island(id);
    }

    /// 落后的岛落地的最后一步：刷它的出站缓冲，存盘报告和名单改动先存到主控手里（岛可能
    /// 马上又派出去追赶）。
    ///
    /// The last step of a lagging island's landing: flush its outbound
    /// buffers and stash its save report and list changes with the master
    /// (the island may be dispatched again at once to catch up).
    pub(super) fn flush_island(&mut self, id: RegionId) {
        let Some(island) = self.islands.get_mut(id) else {
            return;
        };
        let _ = std::mem::take(&mut island.flushed_bytes) + island.region.links.flush();
        let report = std::mem::take(&mut island.save_report);
        let changes = crate::command::admin::take_changes(&mut island.region);
        let dim = island.region.dim;
        self.master.hybrid.reports[dim].absorb(report);
        self.master.hybrid.admin.merge(changes);
    }

    /// 岛交回来了：放回槽位（停放），记下跑它的线程和它这一刻的耗时。欠刻超过上限就
    /// 全部丢掉。它要是 panic 了，记下载荷。返回岛的编号。
    ///
    /// An island is back: seat it in its slot (parked), remember its thread
    /// and tick time, drop the ticks it owes if past the limit, and keep the
    /// payload if it panicked. Returns its id.
    ///
    /// 派出号对不上它的槽位（槽位没了，或者同一个编号后来建了新岛）说明它被判死过：
    /// 整个丢弃，返回 `None`（计划 5.6.1）。
    ///
    /// A ticket matching no slot (the slot is gone, or a new island took the
    /// id) means it was declared dead: it is discarded whole and `None` is
    /// returned (plan 5.6.1).
    ///
    /// `waiting_since`：主控从什么时候起闲着等岛（`None` 表示主控没在等，比如第 ⓪ 段不等待地
    /// 收岛）。交接耗时按岛记两半（计划 5.5，第 10 步 d 段补上交回那一半）：派出到线程开跑
    /// （线程空着时；全部线程都忙、岛进了公共队列时这一段另记 `island_queue_wait`），加上
    /// 主控在等时岛跑完到主控接着干活。
    ///
    /// `waiting_since`: since when the master has been idle waiting for
    /// islands (`None` when it was not waiting, e.g. part 0 taking islands in
    /// without waiting). The hand-over is recorded per island in two halves:
    /// dispatch to start on a thread (when one was idle; with every thread
    /// busy, the island waited in the shared queue and that goes to
    /// `island_queue_wait`), plus, while the master waits, the island
    /// finishing to the master carrying on.
    fn seat(&mut self, back: HandBack, waiting_since: Option<Instant>) -> Option<RegionId> {
        let seated = Instant::now();
        let HandBack {
            mut island,
            ticket,
            worker,
            started,
            finished,
            queued,
            panic,
        } = back;
        if self.islands.away_ticket(island.id) != Some(ticket) {
            self.discard_zombie(island, ticket);
            return None;
        }
        let dispatched = self
            .islands
            .away(island.id)
            .map_or(started, |away| away.dispatched);
        island.park();
        island.last_worker = worker;
        let (delivered, reclaimed) = island.mailbox.counters_this_tick();
        let counts = &mut self.master.hybrid.mail_counts;
        *counts = (counts.0 + delivered, counts.1 + reclaimed);
        let start = started.saturating_duration_since(dispatched);
        let back_half = waiting_since.map_or(Duration::ZERO, |since| {
            seated.saturating_duration_since(finished.max(since))
        });
        let busy = finished.saturating_duration_since(started);
        self.record_bench_island(island.id, busy);
        let mut errand = island.errand.take();
        if let Some(live) = &mut self.master.live {
            live.island_ran(island.id, start, busy, finished, errand.as_deref_mut());
        }
        if let Some(lag) = &mut self.master.lag {
            // 要在子段并进主控之前看。 / Look before its sub-phases join the master's.
            lag.island_ran(island.id, start, busy, errand, &island.region);
        }
        let profiler = &mut *self.master.profiler;
        profiler.record_island_run(island.id, busy);
        profiler.note_island_run(island.id, busy, &island.region.profiler);
        if queued {
            profiler.record_duration(Metric::IslandQueueWait, start);
            profiler.record_duration(Metric::IslandHandoff, back_half);
        } else {
            profiler.record_duration(Metric::IslandHandoff, start + back_half);
        }
        // 岛这一刻（含开头收信）记的子段并进主控这一刻的合计。
        // The sub-phases the island recorded (mail at its start included) join
        // the master's totals for this tick.
        profiler.absorb_sub_totals(&mut island.region.profiler);
        let id = island.id;
        let slot = self.islands.slot_mut(id).expect("交出去的岛回到自己的槽位");
        slot.put(island);
        if slot.debt > MAX_DEBT {
            warn!(
                island = id,
                ticks = slot.debt,
                "an island can't keep up; dropping the ticks it owes"
            );
            let dropped = u64::from(slot.debt);
            slot.debt = 0;
            self.master.profiler.record_island_dropped(id, dropped);
            if id == HOME_REGION {
                self.master.hybrid.home_dropped += dropped.saturating_sub(u64::from(
                    std::mem::take(&mut self.master.hybrid.home_frozen_debt),
                ));
            }
        }
        if let Some(payload) = panic {
            // 当场记下是哪个岛、哪条线程、什么消息；重新抛出时只剩载荷。
            // Record which island, which thread and what message right here;
            // the re-raise only carries the payload.
            error!(
                island = id,
                worker,
                message = crate::diagnostics::panic_text(payload.as_ref()),
                "an island panicked during its tick"
            );
            if self.master.hybrid.panic.is_none() {
                self.master.hybrid.panic = Some(payload);
            }
        }
        Some(id)
    }

    /// 刚放回槽位的岛按编号落地、刷出，再把排着队的事里能做的做掉。有岛 panic 了就改成
    /// 收齐别的岛、抛出。
    ///
    /// Land and flush the islands just seated, by id, then run what held work
    /// can run. If an island panicked, recall the others and re-raise instead.
    fn land_seated(&mut self, mut ids: Vec<RegionId>) {
        self.raise_island_panic();
        if ids.is_empty() {
            return;
        }
        ids.sort_unstable();
        for &id in &ids {
            if self.islands.is_parked(id) {
                self.land_island(id);
            }
        }
        for &id in &ids {
            self.flush_island(id);
        }
        self.drain_held();
    }

    /// 不等待地收下已经交回的岛并落地。
    ///
    /// Take in, without waiting, the islands that have come back, and land them.
    fn take_in_returned(&mut self) {
        let mut ids = Vec::new();
        loop {
            let pool = self.master.pool.as_mut().expect("分离驱动一定有线程池");
            match pool.wait(Duration::ZERO) {
                Wait::Back(back) => ids.extend(self.seat(*back, None)),
                Wait::Lost => {
                    panic!("every island tick thread is gone; the islands cannot come back")
                }
                Wait::Pending => break,
            }
        }
        // 收完已经交回的再判死：刚好跑完的岛不会被误判（计划 5.6.1）。
        // Judge only after taking in what is back, so an island that just
        // finished is never misjudged (plan 5.6.1).
        self.bury_overdue();
        self.land_seated(ids);
    }

    /// 有岛在 tick 线程上 panic 了：不再派任何岛，把别的还在跑的岛收回来（最多等
    /// `island_stop_timeout`），然后在主控线程上原样抛出，走世界线程原来的崩溃处理。
    /// 别的岛的数据不受影响（计划 5.5.5）。没有 panic 时什么都不做。
    ///
    /// An island panicked on its tick thread: dispatch nothing more, recall
    /// the islands still running (waiting at most `island_stop_timeout`),
    /// then re-raise on the master thread, on the world thread's existing
    /// crash path. The other islands' data is untouched (plan 5.5.5). A no-op
    /// without a panic.
    fn raise_island_panic(&mut self) {
        let Some(payload) = self.master.hybrid.panic.take() else {
            return;
        };
        error!("an island tick thread panicked; taking the world thread's crash path");
        self.recall(self.master.island_stop_timeout);
        std::panic::resume_unwind(payload);
    }

    /// 等不在主控手里的岛回来，最多等 `budget`；回来的只放回槽位。
    ///
    /// Wait up to `budget` for the islands that are away; those that return
    /// are only seated.
    fn recall(&mut self, budget: Duration) {
        let started = Instant::now();
        while !self.islands.all_parked() {
            let left = budget.saturating_sub(started.elapsed());
            if left.is_zero() {
                break;
            }
            let pool = self.master.pool.as_mut().expect("分离驱动一定有线程池");
            match pool.wait(left.min(ISLAND_WAIT_SLICE)) {
                Wait::Back(back) => {
                    let _ = self.seat(*back, None);
                }
                Wait::Lost => break,
                Wait::Pending => {}
            }
        }
    }

    /// 关服前把不在主控手里的岛收回来（计划 5.5.5）：总共最多等 `island_stop_timeout`
    /// （等岛的时候已经等够了就不再等）。还没回来的列进日志，之后只处理停放着的岛。
    ///
    /// Before shutdown, recall the islands that are away (plan 5.5.5),
    /// waiting at most `island_stop_timeout` in total (not again if the wait
    /// for islands already used it up). Those still out are logged and only
    /// the parked islands are handled afterwards.
    pub(super) fn recall_for_shutdown(&mut self) {
        let budget = if std::mem::take(&mut self.master.hybrid.gave_up) {
            Duration::ZERO
        } else {
            self.master.island_stop_timeout
        };
        self.recall(budget);
        self.raise_island_panic();
        // 到点还没回来的岛按同一套判死（计划 5.6.6）：同样的日志和收拾，玩家收到关服的
        // 断开原因；之后世界里只剩停放着的岛，走平常的关服顺序。还排在线程池里没开跑的
        // 岛拿回来照常存。
        // Islands still out are declared dead by the same procedure (plan
        // 5.6.6): the same log and clean-up, with the shutdown reason for
        // their players; afterwards only parked islands remain for the usual
        // shutdown order. Islands still queued in the pool, never started,
        // are taken back and saved as usual.
        let away = self.islands.away_ids();
        if !away.is_empty() {
            error!(
                islands = ?away,
                timeout_secs = self.master.island_stop_timeout.as_secs_f64(),
                "islands did not hand back after the shutdown request; declaring them dead"
            );
            self.stopping_as(WorldStop::Unsaved);
        }
        for id in away {
            self.bury(id, super::island_death::DeathCause::Shutdown);
        }
        // 判死的那一刻正好跑完的岛不判死，它的交回在通道里，收下来照常存。
        // An island that finished right at the verdict is not dead; its
        // hand-back is in the channel and it is saved as usual.
        if !self.islands.all_parked() {
            self.recall(ISLAND_WAIT_SLICE);
            for id in self.islands.away_ids() {
                self.bury(id, super::island_death::DeathCause::Shutdown);
            }
        }
    }

    // ---- 一刻（计划 5.5.1） / One tick (plan 5.5.1) ----

    /// 第 ⓪ 段：收下已经交回的岛、落地，排着队的事能做的做掉。
    ///
    /// Part 0: take in the islands that are back, land them, and run what
    /// held work can run.
    pub(super) fn begin_hybrid_tick(&mut self) -> ControlFlow<()> {
        self.master.hybrid.tick += 1;
        self.master.hybrid.frozen_ticks = (self.master.hybrid.frozen_ticks << 1)
            | u64::from(!self.master.global.tick_rate.snapshot.runs_normally);
        #[cfg(test)]
        self.release_stalls();
        self.collect_hybrid_returns();
        ControlFlow::Continue(())
    }

    pub(super) fn collect_hybrid_returns(&mut self) {
        self.take_in_returned();
        // 这一刻没有岛刚回来时也试一遍：全部岛可能在上一刻的末尾就都停放了。
        // Try even when no island just came back: they may all have parked at
        // the end of the last tick.
        self.drain_held();
    }

    /// 把一个停放着的岛派给 tick 线程。
    ///
    /// Hand one parked island to a tick thread.
    fn dispatch_island(&mut self, id: RegionId) {
        #[cfg(test)]
        self.arm_stall(id);
        let errand = self.master.errand(id);
        let pool = self.master.pool.as_mut().expect("分离驱动一定有线程池");
        let ticket = self.islands.next_ticket();
        let tick = self.master.hybrid.tick;
        let slot = self.islands.slot_mut(id).expect("岛在表里");
        // 这次跑的是主控的哪一刻，以及岛自己还排着的写（见 `world/held_writes.rs`）。
        // Which master tick this dispatch runs, and the island's own held writes (see
        // `world/held_writes.rs`).
        let tick_key = tick.saturating_sub(u64::from(slot.debt));
        let replay = slot.held.clone();
        let mut island = slot.take(ticket);
        // 欠刻重放当时的模拟决定。最多保留 40 刻；超过的欠刻会在落座时丢掉。
        // Replay the simulation decision of the owed tick. Seating drops debt beyond forty.
        const {
            assert!(MAX_DEBT < u64::BITS);
        }
        island.region.global.ticking.runs_normally =
            (self.master.hybrid.frozen_ticks >> slot.debt) & 1 == 0;
        island.tick_key = tick_key;
        island.replay = replay;
        island.errand = errand;
        island.dispatch();
        let hint = island.last_worker;
        if let Err(mut island) = pool.dispatch(hint, island, ticket) {
            island.park();
            slot.put(island);
            panic!("the island tick threads are gone");
        }
    }

    /// 现在还在等的岛：不在主控手里、也不是测试故意卡住的。
    ///
    /// Whether some island is still waited for: away and not stalled on
    /// purpose by a test.
    fn awaited(&self) -> bool {
        self.islands
            .away_ids()
            .into_iter()
            .any(|id| !self.is_stalled(id))
    }

    fn is_stalled(&self, id: RegionId) -> bool {
        #[cfg(test)]
        {
            self.master
                .hybrid
                .stalls
                .iter()
                .any(|stall| stall.island == id && stall.gate.is_some())
        }
        #[cfg(not(test))]
        {
            let _ = id;
            false
        }
    }

    // 普通轮和追赶都只在等岛时借出。落地和下一次发岛要用真宿主，提前退出也先收回。
    // Both rounds and catch-up lend only while waiting. Recall even on early
    // exit, before landing or dispatching the next island needs the real host.
    fn wait_with_director(&mut self, first: bool) -> ControlFlow<(), Vec<RegionId>> {
        let threaded = self.directors.iter().any(|(_, runtime)| runtime.is_some());
        if threaded {
            self.lend_director();
        }
        let wait = scope(if first {
            "tick.catch_up_wait"
        } else {
            "tick.await_islands"
        });
        let flow = self.await_islands(self.master.hybrid.deadline, first);
        drop(wait);
        if threaded {
            let _recall = scope("tick.recall_wait");
            self.recall_director();
        }
        flow
    }

    /// 等岛交回：等到没有还在等的岛、或者到 `deadline`；`first` 为真时回来一个就返回。
    /// 回来的岛放回槽位，返回它们的编号。没有截止时间（直接调 `World::tick`）时一直等，
    /// 每隔一段报告一次；收到关服请求之后再等 `island_stop_timeout`，还不回来就关服
    /// （不带它们），返回 `Break`。tick 线程全没了当成崩溃。
    ///
    /// Wait for islands until none is waited for or `deadline` passes; with
    /// `first`, return as soon as one is back. Returned islands are seated
    /// and their ids returned. Without a deadline (a direct `World::tick`)
    /// the wait goes on, reporting periodically; after a shutdown request it
    /// lasts `island_stop_timeout` more and then shuts down without them,
    /// returning `Break`. Losing every tick thread is a crash.
    fn await_islands(
        &mut self,
        deadline: Option<Instant>,
        first: bool,
    ) -> ControlFlow<(), Vec<RegionId>> {
        let began = Instant::now();
        let mut next_report = ISLAND_SLOW_REPORT;
        let mut stop_requested: Option<Instant> = None;
        let mut ids = Vec::new();
        while self.awaited() && !(first && !ids.is_empty()) {
            let slice = match deadline {
                Some(at) => {
                    let now = Instant::now();
                    if now >= at {
                        break;
                    }
                    (at - now).min(ISLAND_WAIT_SLICE)
                }
                None => ISLAND_WAIT_SLICE,
            };
            let pool = self.master.pool.as_mut().expect("分离驱动一定有线程池");
            match pool.wait_for_tick(slice) {
                Wait::Back(back) => {
                    ids.extend(self.seat(*back, Some(began)));
                    continue;
                }
                Wait::Lost => {
                    panic!("every island tick thread is gone; the islands cannot come back")
                }
                Wait::Pending => {}
            }
            // 等的每一个时间片都判一次：没有截止时间、等全部岛的时候，卡死的岛判死以后
            // 就不用再等它（计划 5.6.1）。后事等岛落地了再办。
            // Judge every slice: with no deadline, waiting for every island,
            // a stuck island stops being waited for once it is declared dead
            // (plan 5.6.1). What it leaves is handled once islands have landed.
            self.bury_overdue();
            if deadline.is_some() {
                continue;
            }
            let running = began.elapsed();
            if running >= next_report {
                // 带上每个在跑的派出号和它信标上最后跑完的阶段。
                // Include each running dispatch and its beacon's last finished phase.
                let phases: Vec<(u64, Option<&'static str>)> =
                    self.master.pool.as_ref().map_or_else(Vec::new, |pool| {
                        pool.slow(Duration::ZERO)
                            .into_iter()
                            .map(|(ticket, _, progress)| (ticket, progress.last_phase))
                            .collect()
                    });
                warn!(
                    seconds = running.as_secs(),
                    islands = ?self.islands.away_ids(),
                    ?phases,
                    "island ticks are still running"
                );
                next_report += ISLAND_SLOW_REPORT;
            }
            if stop_requested.is_none() && self.master.shutdown_requested() {
                stop_requested = Some(Instant::now());
            }
            if let Some(since) = stop_requested
                && since.elapsed() >= self.master.island_stop_timeout
            {
                self.raise_island_panic();
                self.master.hybrid.gave_up = true;
                // 关服的消息留在 `held_inbound` 里；世界循环到此结束。
                // The shutdown message stays in `held_inbound`; the loop ends here.
                self.shut_down()?;
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(ids)
    }

    /// 第 ② 段：停放着的岛全部派出（不在的岛欠一刻），主控同时推进 Director，然后等到
    /// 截止时间或者全部回来。回来的岛只放回槽位，落地在第 ③ 段按编号做，和以前
    /// 「全部等齐」的先后相同。
    ///
    /// Part 2: dispatch every parked island (absent ones owe a tick), advance
    /// the Director meanwhile, then wait until the deadline or until all are
    /// back. Returned islands are only seated; they land in part 3 by id, in
    /// the old wait-for-all order.
    pub(super) fn run_hybrid_round(&mut self) -> ControlFlow<()> {
        for id in self.islands.away_ids() {
            if let Some(slot) = self.islands.slot_mut(id) {
                slot.debt = slot.debt.saturating_add(1);
                if id == HOME_REGION && slot.debt > MAX_DEBT {
                    // 达到丢刻门槛时从历史位图数起，再累计后续冻结刻。
                    // Count the history at the drop threshold, then accumulate beyond it.
                    if slot.debt == MAX_DEBT + 1 {
                        let mask = (1_u64 << (MAX_DEBT + 1)) - 1;
                        self.master.hybrid.home_frozen_debt =
                            (self.master.hybrid.frozen_ticks & mask).count_ones();
                    } else if !self.master.global.tick_rate.snapshot.runs_normally {
                        self.master.hybrid.home_frozen_debt =
                            self.master.hybrid.home_frozen_debt.saturating_add(1);
                    }
                }
            }
        }
        let dispatch = scope("tick.dispatch");
        for id in self.islands.parked_ids() {
            self.dispatch_island(id);
        }
        drop(dispatch);
        // 岛在 tick 线程上跑；这里只碰主控自己的状态，信件只投进邮筒。
        // The islands run on tick threads; only master state is touched
        // here and mail is only posted.
        let master_started = Instant::now();
        let step = scope("tick.director_step");
        self.master.director_step(&mut IslandAccess::Away);
        drop(step);
        let master_done = Instant::now();
        let flow = self.wait_with_director(false);
        let resumed = Instant::now();
        if flow.is_break() {
            return ControlFlow::Break(());
        }
        self.raise_island_panic();
        self.master.island_wait = resumed.saturating_duration_since(master_done);
        let profiler = self.profiler();
        profiler.restart_lap();
        let director = master_done.saturating_duration_since(master_started);
        profiler.record_phase(
            Phase::Delivery,
            director.as_nanos().min(u128::from(u64::MAX)) as u64,
        );
        // 交接按岛记在落座时（[`Self::seat`]）。
        // The hand-over is recorded per island when it is seated ([`Self::seat`]).
        self.finish_partition_tick();
        self.record_delivery_metrics();
        ControlFlow::Continue(())
    }

    /// 第 ④ 段：还欠刻的岛在这一刻剩下的时间里追赶（计划 5.5.1）。停放着、欠刻的岛做完
    /// 「开头」里属于它自己的几步就再派出去；回来就落地；直到谁都不欠、或者到点。有等全部
    /// 岛的事排着时不派，留到下一刻开头凑齐。
    ///
    /// Part 4: islands that owe ticks catch up in what is left of this tick
    /// (plan 5.5.1). A parked island owing ticks does its own share of the
    /// tick start and is dispatched again; when it returns it lands; until
    /// nobody owes or time is up. Nothing is dispatched while work waiting
    /// for every island is held, so the islands meet at the next tick start.
    pub(super) fn catch_up(&mut self) -> ControlFlow<()> {
        let deadline = self.master.hybrid.deadline;
        loop {
            self.take_in_returned();
            #[cfg(test)]
            let allowed = !self.master.hybrid.breaks.no_catch_up;
            #[cfg(not(test))]
            let allowed = true;
            if allowed && !self.everyone_awaited() {
                for id in self.islands.parked_ids() {
                    if self.islands.debt(id) > 0 {
                        self.turn_around(id);
                    }
                }
            }
            if !self.awaited() || deadline.is_some_and(|at| Instant::now() >= at) {
                // 追赶的这些岛也跑完了一刻，睡眠计数按最新状态汇总。
                self.aggregate_sleep();
                return ControlFlow::Continue(());
            }
            // 追赶时等岛的时间也不算主控干活（`master_busy`）。
            // Waiting for islands while catching up is not master work either.
            let waiting = Instant::now();
            let ids = self.wait_with_director(true)?;
            self.master.island_wait += waiting.elapsed();
            self.land_seated(ids);
        }
    }

    /// 追赶时把一个停放着的岛再派出去之前，做「开头」里属于它自己的几步：收信、处理它的
    /// 玩家的入站消息、按玩家的新位置挂票、重发全局快照。处理消息可能让它被并进别的岛，
    /// 那样就不派了。
    ///
    /// Before a parked island is dispatched again to catch up, do its own
    /// share of the tick start: take mail, handle its players' inbound
    /// messages, move tickets, republish the snapshot. Handling messages may
    /// merge it into another island, in which case it is not dispatched.
    fn turn_around(&mut self, id: RegionId) {
        let _scope = scope("tick.turn_around");
        let Some(island) = self.islands.get_mut(id) else {
            return;
        };
        island.mailbox.begin_tick();
        self.take_island_mail(id);
        let mut batch = Vec::new();
        for player in self
            .islands
            .get(id)
            .expect("停放着")
            .region
            .players
            .values()
        {
            player.inbox.drain_into(&mut batch);
        }
        crate::inbound::merge(&mut batch);
        // 只碰本岛的请求交给岛自己在这次追赶开头做（`island_inbound`）。
        // Island-only requests go to the island for the start of this catch-up
        // run (`island_inbound`).
        for Sequenced { message, .. } in self.hand_requests_to_islands(batch) {
            self.accept_message(message);
        }
        self.sync_player_tickets();
        if !self.islands.is_parked(id) {
            return;
        }
        self.publish_global();
        if let Some(slot) = self.islands.slot_mut(id) {
            slot.debt = slot.debt.saturating_sub(1);
        }
        self.dispatch_island(id);
    }

    // ---- 存盘（计划 5.5.5） / Saving (plan 5.5.5) ----

    /// 自动保存：存全部在线玩家和 `level.dat` / `data/`（只入队）。等全部岛停放。
    ///
    /// Autosave: every online player plus `level.dat` and `data/` (enqueue
    /// only). Waits for every island.
    pub(super) fn autosave(&mut self) {
        // 空服暂停前的那次保存不看备份开关，会改到备份正在读的文件。
        // The save before an empty-server pause ignores the hold and would touch those files.
        if let Some(save) = &mut self.master.save {
            save.break_backup();
        }
        if let Some(service) = &self.master.global.management {
            service.notify("server/saving", None);
        }
        crate::plugin::world_events::save(
            &mut self.master.global,
            mc_bamboo_plugin::abi::SAVE_AUTO,
            false,
        );
        // 自动保存照官方 autoSave：只入队，不 join、不排阻塞栅栏（R5 / F3）。
        // Autosave like official autoSave: enqueue only, never join or block.
        self.save_all_players();
        let raid_tables = self.raid_tables();
        self.stage_dragon_fight_save();
        let master = &mut self.master;
        let files = master.save.as_mut().map(|save| {
            save.encode_saves(
                &master.global,
                &raid_tables,
                crate::admin::now_millis(),
                Some((&master.host, false)),
            )
        });
        match files {
            Some(Ok(files)) => self.master.host.submit_file_writes(files),
            Some(Err(error)) => warn!(%error, "could not encode level data for autosave"),
            None => {}
        }
        self.master.host.check_disk_space();
        if let Some(service) = &self.master.global.management {
            service.notify("server/saved", None);
        }
    }

    /// 把一份存盘名单分给各岛。全部岛都停放着时和以前一样按「谁加载着这个位置」分；有岛
    /// 不在主控手里时，停放的岛都没加载的位置按 Director 记的归属找岛，归属的岛不在就留在
    /// 主控手里、等它落地（「放回改动集合」那份不会标到别的岛上去）。
    ///
    /// Hand one save list out to the islands. With every island parked this
    /// splits by who has each position loaded, as before; with islands away,
    /// a position no parked island has loaded goes to its owner per the
    /// Director, and waits with the master when that owner is away (the
    /// "put back" entries never land on the wrong island).
    ///
    /// 只分给维度 `dim` 的岛：名单来自这个维度的宿主（只有主世界时就是全部岛）。
    /// Only `dim`'s islands get a share: the list comes from that dimension's
    /// host (with only the overworld, that is every island).
    pub(super) fn assign_save_plan_in(&mut self, dim: mc_bamboo_core::DimId, plan: SavePlan) {
        let mine = |id: &RegionId| crate::island::dim_of(*id) == dim;
        let away: Vec<RegionId> = self.islands.away_ids().into_iter().filter(mine).collect();
        if away.is_empty() {
            let mut islands = self.islands.all_mut_in(dim);
            let plans = crate::director_host::split_plan(&islands, plan);
            for (island, plan) in islands.iter_mut().zip(plans) {
                island.save_plan = plan;
            }
            return;
        }
        let SavePlan {
            remark,
            encode,
            metrics,
            drain,
            entities,
        } = plan;
        let parked: Vec<RegionId> = self.islands.parked_ids().into_iter().filter(mine).collect();
        let mut plans: BTreeMap<RegionId, SavePlan> = parked
            .iter()
            .chain(&away)
            .map(|&id| {
                (
                    id,
                    SavePlan {
                        drain,
                        entities,
                        ..SavePlan::default()
                    },
                )
            })
            .collect();
        // 都没加载、归属也查不到的位置：给第一个停放着的岛（编出来是 `None`，下次重试）；
        // 一个停放的都没有就给第一个不在的岛。
        // Positions nobody has loaded and no owner is known for go to the
        // first parked island (they encode to `None` and are retried), or to
        // the first absent one when nothing is parked.
        let fallback = parked.first().copied().unwrap_or(away[0]);
        let owner = |world: &Self, pos: ChunkPos| -> RegionId {
            if let Some(id) = world.islands.island_of_chunk_in(dim, pos) {
                return id;
            }
            let Some(host) = world.master.host.get(dim) else {
                return fallback;
            };
            match host.director().owner_at(pos) {
                Some(Owner::Region(id)) if away.contains(&id) => id,
                _ => fallback,
            }
        };
        for pos in remark {
            let id = owner(self, pos);
            plans.entry(id).or_default().remark.push(pos);
        }
        for pos in encode {
            let id = owner(self, pos);
            plans.entry(id).or_default().encode.push(pos);
        }
        plans.entry(fallback).or_default().metrics = metrics;
        for (id, plan) in plans {
            match self.islands.is_parked(id) {
                true => self
                    .islands
                    .get_mut(id)
                    .expect("停放着")
                    .save_plan
                    .absorb(plan),
                false => self.master.hybrid.plans.entry(id).or_default().absorb(plan),
            }
        }
    }

    // ---- 测试专用（计划 5.5.7） / Test only (plan 5.5.7) ----

    /// 测试专用：从现在起的第 `first` 到 `last` 个混合驱动的刻（1 = 下一刻），岛 `island`
    /// 派出去以后不回来；过了以后主控开闸、等它回来（计划 5.5.7）。
    ///
    /// Test only: for the `first`-th to `last`-th hybrid tick from now (1 is
    /// the next one), island `island` does not come back once dispatched;
    /// afterwards the master opens the gate and waits for it (plan 5.5.7).
    #[cfg(test)]
    pub(crate) fn stall_island(&mut self, island: RegionId, first: u64, last: u64) {
        assert!(first >= 1 && last >= first);
        let now = self.master.hybrid.tick;
        self.master.hybrid.stalls.push(Stall {
            island,
            from: now.saturating_add(first),
            to: now.saturating_add(last),
            gate: None,
        });
    }

    /// 测试专用：岛在登记的那几刻里派出时，让它在 tick 线程上这一刻开头等闸。
    #[cfg(test)]
    fn arm_stall(&mut self, id: RegionId) {
        let tick = self.master.hybrid.tick;
        let Some(stall) = self.master.hybrid.stalls.iter_mut().find(|stall| {
            stall.island == id && stall.gate.is_none() && (stall.from..=stall.to).contains(&tick)
        }) else {
            return;
        };
        let gate = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        stall.gate = Some(std::sync::Arc::clone(&gate));
        self.islands.get_mut(id).expect("停放着").test_hook =
            Some(crate::island::IslandTestHook::Stall(gate));
    }

    /// 测试专用：过了登记的那几刻的岛开闸，并等它回来（放回槽位，落地由调用方接着做）。
    #[cfg(test)]
    fn release_stalls(&mut self) {
        let tick = self.master.hybrid.tick;
        let (due, kept): (Vec<Stall>, Vec<Stall>) = std::mem::take(&mut self.master.hybrid.stalls)
            .into_iter()
            .partition(|stall| tick > stall.to);
        self.master.hybrid.stalls = kept;
        let mut ids = Vec::new();
        for stall in due {
            let Some(gate) = stall.gate else {
                continue;
            };
            gate.store(true, std::sync::atomic::Ordering::Release);
            while !self.islands.is_parked(stall.island) {
                let pool = self.master.pool.as_mut().expect("分离驱动一定有线程池");
                match pool.wait(ISLAND_WAIT_SLICE) {
                    Wait::Back(back) => ids.extend(self.seat(*back, None)),
                    Wait::Lost => panic!("every island tick thread is gone"),
                    Wait::Pending => {}
                }
            }
        }
        self.land_seated(ids);
    }

    /// 测试专用：岛 `id` 被判死了，它的闸交给「僵尸」名单：同编号的新岛不算卡住，
    /// [`Self::release_stalls_for_test`] 还能开闸让死岛回来。
    #[cfg(test)]
    pub(super) fn retire_stalls(&mut self, id: RegionId) {
        let (dead, kept): (Vec<Stall>, Vec<Stall>) = std::mem::take(&mut self.master.hybrid.stalls)
            .into_iter()
            .partition(|stall| stall.island == id && stall.gate.is_some());
        self.master.hybrid.stalls = kept;
        self.master
            .hybrid
            .death
            .zombie_gates
            .extend(dead.into_iter().filter_map(|stall| stall.gate));
    }

    /// 测试专用：把全部闸打开（还卡着的岛和被判死的岛都放掉）。判死的岛回来以后被丢弃
    /// （计划 5.6.7）；每条卡死的测试收尾时调它，免得线程留在进程里空转。
    ///
    /// Test only: open every gate (islands still stalled and islands declared
    /// dead). A dead island that returns is discarded (plan 5.6.7); every
    /// test that sticks an island calls this at the end so no thread keeps
    /// spinning in the process.
    #[cfg(test)]
    pub(crate) fn release_stalls_for_test(&mut self) {
        use std::sync::atomic::Ordering;
        for stall in &self.master.hybrid.stalls {
            if let Some(gate) = &stall.gate {
                gate.store(true, Ordering::Release);
            }
        }
        for gate in &self.master.hybrid.death.zombie_gates {
            gate.store(true, Ordering::Release);
        }
    }
}
