//! 刻间处理请求：世界线程等下一刻的时候，要及时回应的请求到了就做掉、把回应发出去。
//!
//! 两刻之间世界不动，所以一条请求在刻间做、还是等到下一刻开头收包时做，做出来的结果一样；
//! 差别只是回应早发出去最多一刻。每一轮和刻首收包走同一条路（[`World::collect_inbound`]、
//! [`World::accept_message`]），按同一套序号，所以先后不变。官方刻间随到随做的只有聊天和
//! 命令，别的游戏包攒到下一刻开头做；Paper 和 Folia 刻间全做。
//!
//! 规则：
//!
//! - 只有在等回应的请求才叫醒世界线程（[`Inbound::rings`]），移动这类包搭别人的车或者等到刻首。
//!   两轮之间至少隔一小段，同时来的请求攒成一轮（[`crate::pacing`]）。
//! - 进服、离开、名单重载、备份、关服在刻里做。遇到它们这一轮就停，它们和排在后面的全部
//!   原样留到刻首，这次等待里不再开新的一轮，所以谁先谁后不变。
//! - 做到离开刻只剩一点点时也停，剩下的留给刻首，不推迟开刻。
//! - 只刷给提请求的人。旁人收到的（方块变化、聊天、命令的结果）和下一刻的包一起走，和以前
//!   一样最多等一刻：人多时一人挖一格、说一句就给每个人各写一次套接字，很贵。
//! - 方块操作的确认（`block_changed_ack`）官方在下一刻的连接阶段发。这里提前到这一轮末尾：
//!   先发这一轮的方块变化、再发确认，客户端看到的先后和官方一样。挖得不够、转成「延迟破坏」的
//!   那次不提前确认：方块要过几刻才真的碎，早确认只会让客户端把方块多闪回来一会儿。
//! - 回应提前了，客户端的回话也可能赶在下一刻之前到。官方两者之间一定隔着一次连接刻，唯一有
//!   影响的是传送：那里会重置速度检查的起点，所以这一轮末尾替刚被服务端挪走的人先做掉。
//! - 有岛还在自己线程上跑时不动它：它的玩家的包留在他们自己的队列里，要全部岛的命令排队，
//!   和刻首收包的规则相同（岛的实施计划 5.5.2）。
//!
//! Requests between ticks: while the world thread waits for the next tick,
//! requests that want a prompt answer are handled as they come and the answer
//! goes out at once.
//!
//! The world stands still between two ticks, so running a request there or at
//! the start of the next tick gives the same result; the answer just leaves up
//! to one tick earlier. A round takes the same path as the tick-start inbound
//! ([`World::collect_inbound`], [`World::accept_message`]) with the same
//! sequence numbers, so the order does not change. Vanilla runs only chat and
//! commands between ticks and keeps other game packets for the next tick
//! start; Paper and Folia run them all between ticks.
//!
//! The rules:
//!
//! - Only requests awaiting an answer wake the world thread
//!   ([`Inbound::rings`]); moves and the like ride along or wait for the tick.
//!   Rounds keep a short distance so that simultaneous requests share one
//!   ([`crate::pacing`]).
//! - Joins, leaves, list reloads, backups and shutdown belong to the tick. A
//!   round stops at the first of them; it and everything behind it stay for
//!   the tick start and no further round runs in this wait, so nothing
//!   overtakes anything.
//! - A round also stops just before the tick is due and leaves the rest to it.
//! - Only whoever asked is flushed. What bystanders get (block changes, chat,
//!   the effects of commands) leaves with the next tick's packets, at most a
//!   tick later as before: in a crowd, one socket write per player for every
//!   dug block or chat line is expensive.
//! - Vanilla sends the acknowledgement of block actions
//!   (`block_changed_ack`) in the next tick's connection phase. Here it goes
//!   out at the end of the round, behind the round's block changes, so clients
//!   see the vanilla order. A dig that fell short and became a delayed
//!   destroy is not acknowledged early: the block breaks some ticks later and
//!   an early acknowledgement would only flash it back for longer.
//! - Since answers leave earlier, the client's reply may arrive before the
//!   next tick, while vanilla always has a connection tick in between. That
//!   matters only for teleports: the connection tick resets the origin of the
//!   speed check, so the end of a round does it for players just moved by the
//!   server.
//! - Islands still running on their threads are left alone: their players'
//!   packets stay in their queues and commands needing every island are held,
//!   as at the tick start (island plan 5.5.2).

use std::{collections::BTreeSet, ops::ControlFlow, sync::Arc, time::Instant};

use mc_bamboo_core::scope_profile::scope;

use super::World;
use crate::{
    chunk_broadcast,
    inbound::{Inbound, PlayerId, Sequenced},
    interaction,
    pacing::Timing,
    player_move,
    profiler::Metric,
};

impl World {
    /// 等到 `deadline`，等的时候做刻间的请求。没在空服暂停时，等着的宿主借给 Director 线程，
    /// 每一轮之前收回、做完再借出。
    ///
    /// Wait until `deadline`, handling requests meanwhile. Unless paused for
    /// an empty server, the host is lent to the Director thread while waiting,
    /// recalled before each round and lent again after it.
    pub(super) fn idle_until<T: Timing>(&mut self, deadline: Instant, timing: &mut T) {
        let pacer = self.master.pacer;
        let bell = Arc::clone(self.master.inbox.bell());
        let lend = !self.master.paused;
        // W1 刻间窗口：借给 Director 线程推进流水线。开关关着时借出、收回都是空操作。
        // W1, the inter-tick window: lend the host to the Director thread. Both
        // calls are no-ops when it is off.
        if lend {
            self.lend_director();
        }
        pacer.wait_until(deadline, timing, &bell, |timing, limit| {
            if lend {
                self.recall_director();
            }
            let flow = self.serve_between_ticks(limit, timing);
            if lend {
                self.lend_director();
            }
            flow
        });
        if lend {
            self.recall_director();
        }
    }

    /// 一轮：把已经到的消息按序号做掉、发出回应，最晚做到 `limit`。返回 `Break` 表示遇到了
    /// 要在刻里做的消息，它和后面的都留到刻首。
    ///
    /// One round: run what has arrived in sequence order and send the answers,
    /// going on until `limit` at the latest. `Break` means a message that
    /// belongs to the tick came up; it and all behind it wait for the tick start.
    fn serve_between_ticks<T: Timing>(&mut self, limit: Instant, timing: &T) -> ControlFlow<()> {
        let _scope = scope("between_ticks");
        let _bound = self.bind_data();
        let began = timing.now();
        self.master.inbox.bell().answer();
        // 发端全没了（该关服）不在这里管，刻首收包时再看到。
        // Senders all gone (time to shut down) is left for the tick start to notice.
        let (messages, _) = self.collect_inbound();
        // 上一刻交回时应用的全局改动，岛上的快照还没有。
        // The islands' snapshots lack the global changes applied at the last hand-back.
        self.publish_global();
        // 在等回应的人；搭车的移动不算。
        // Who awaits an answer; moves riding along do not count.
        let mut askers = BTreeSet::new();
        let mut flow = ControlFlow::Continue(());
        let mut handled = 0;
        let mut messages = messages.into_iter();
        while let Some(sealed) = messages.next() {
            let tick_only = sealed.message.belongs_to_the_tick();
            if tick_only || timing.now() >= limit {
                if tick_only {
                    flow = ControlFlow::Break(());
                }
                self.master.held_inbound.push(sealed);
                self.master.held_inbound.extend(messages);
                break;
            }
            let Sequenced { message, .. } = sealed;
            let request = matches!(message, Inbound::Request { .. });
            if let Inbound::Request { player, .. } = &message
                && message.rings()
            {
                askers.insert(*player);
            }
            self.accept_message(message);
            if !request {
                self.publish_global();
            }
            handled += 1;
        }
        self.master.served_between_ticks += handled;
        self.send_answers(&askers);
        let spent = timing.now() - began;
        self.master.between_ticks += spent;
        self.profiler().record_duration(Metric::BetweenTicks, spent);
        flow
    }

    /// 把这一轮的回应发给 `askers`：他们所在的岛先广播方块变化、再确认方块操作，然后刷出。
    ///
    /// Send a round's answers to `askers`: on their islands broadcast block
    /// changes, then acknowledge block actions, then flush.
    fn send_answers(&mut self, askers: &BTreeSet<PlayerId>) {
        if askers.is_empty() {
            return;
        }
        for island in self.islands.parked_mut() {
            let region = &mut island.region;
            let here: Vec<PlayerId> = askers
                .iter()
                .copied()
                .filter(|id| region.players.contains_key(id))
                .collect();
            if here.is_empty() {
                continue;
            }
            chunk_broadcast::broadcast_changes(region);
            interaction::send_early_block_changed_acks(region, &here);
            player_move::reset_origin_of_relocated(region, &here);
            island.flushed_bytes += region.links.flush_to(&here);
        }
        // 片尾中的玩家不在任何岛上，他们提的请求也要回。
        // Players in the credits are on no island; answer them too.
        self.master.dim_transits.credits.flush();
    }
}
