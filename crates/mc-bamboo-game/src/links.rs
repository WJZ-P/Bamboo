//! 每名玩家的出站链路。
//!
//! 一 tick 里写给同一名玩家的包都攒在它的缓冲区里，tick 末尾交给连接层一次。
//! 世界线程只和缓冲区打交道，不会等 socket。

mod multicast;

pub(crate) use multicast::Viewers;
use multicast::{Multicasts, Reader};

use std::{collections::BTreeMap, mem, sync::Arc};

use mc_bamboo_protocol::{
    frame::{FrameError, append_frame},
    packet::{ClientboundPacket, play::Disconnect},
    text::Component,
};
use tracing::warn;

use crate::{
    inbound::{PlayerId, PlayerSink, Waking},
    outgoing::{Outgoing, SharedFrames},
};

/// 包太大编码不出来时踢人用的原因。客户端可以靠超长的物品组件走到这里。
pub(crate) const PACKET_ERROR: &str = "disconnect.packetError";

/// 把一个要发给多人的包编码成帧。这种包的内容都不是客户端能撑大的，
/// 真的放不下时只丢掉这个包，不影响任何人的连接。
pub(crate) fn encode_frames<P: ClientboundPacket>(packet: &P) -> Vec<u8> {
    let mut frames = Vec::new();
    append_frames(&mut frames, packet);
    frames
}

/// 同 [`encode_frames`]，但接在已有的字节后面，不另外分配。
///
/// Like [`encode_frames`], appending to existing bytes without a fresh allocation.
pub(crate) fn append_frames<P: ClientboundPacket>(out: &mut Vec<u8>, packet: &P) {
    if let Err(error) = append_frame(out, packet) {
        warn!(
            %error,
            packet = std::any::type_name::<P>(),
            "dropping a packet that cannot be encoded"
        );
    }
}

/// 不经链路表、直接经一个出口踢人：发带原因的 `disconnect` 包，再关闭连接。主控把一个
/// 卡死的岛判死时用（岛的实施计划 5.6.2），那些玩家的链路在死岛里。
///
/// Kick through a bare sink, outside the link table: the `disconnect` packet
/// with its reason, then close. Used when the master declares a stuck island
/// dead (island plan 5.6.2); those players' links are inside the dead island.
pub(crate) fn kick_through(sink: &mut dyn PlayerSink, reason: &Component) {
    sink.kicked(reason);
    let frames = encode_frames(&Disconnect { reason });
    if !frames.is_empty() {
        let _ = sink.send(Outgoing::from_raw(frames));
    }
    sink.close();
}

struct Link {
    sink: Box<dyn PlayerSink>,
    buffer: Outgoing,
    /// 关闭之后所有写入都丢弃。
    open: bool,
    /// 有监听时空切片表示等待踢出，写包后保存原始文本组件至离服回调。
    /// For subscribed players an empty slice waits for a kick, then retains its component until leave.
    kick_reason: Option<Box<[u8]>>,
    reader: Reader,
}

impl Link {
    /// 返回交给连接层的未压缩字节数；拒收时不算进去。
    fn flush(&mut self) -> u64 {
        if self.buffer.is_empty() {
            return 0;
        }
        let bytes = self.buffer.len_bytes() as u64;
        if !self.sink.send(mem::take(&mut self.buffer)) {
            self.close();
            return 0;
        }
        bytes
    }

    /// 同 [`Self::flush`]，但要叫醒连接任务时把叫醒的办法放进 `wakes`（见
    /// [`PlayerSink::send_deferred`]）。拒收时照样当场关闭。
    ///
    /// Like [`Self::flush`], but a due wake goes into `wakes` (see
    /// [`PlayerSink::send_deferred`]). A refusal still closes on the spot.
    fn flush_deferred(&mut self, wakes: &mut Vec<std::task::Waker>) -> u64 {
        if self.buffer.is_empty() {
            return 0;
        }
        let bytes = self.buffer.len_bytes() as u64;
        if !self.sink.send_deferred(mem::take(&mut self.buffer), wakes) {
            self.close();
            return 0;
        }
        bytes
    }

    fn close(&mut self) {
        self.open = false;
        self.buffer = Outgoing::default();
        self.sink.close();
    }

    /// 见 [`Links::send_with`]；`to` 只用在日志里。
    /// See [`Links::send_with`]; `to` is only for the log.
    fn send_with(
        &mut self,
        to: PlayerId,
        encode: impl FnOnce(&mut Vec<u8>) -> Result<(), FrameError>,
    ) {
        if !self.open {
            return;
        }
        if let Err(error) = encode(self.buffer.raw_buffer()) {
            warn!(%error, player = to.0, "kicking a player whose packet cannot be encoded");
            self.kick(to, &Component::translate(PACKET_ERROR, []));
        }
    }

    /// 见 [`Links::kick`]。 / See [`Links::kick`].
    fn kick(&mut self, to: PlayerId, reason: &Component) {
        if !self.open {
            return;
        }
        let out = self.buffer.raw_buffer();
        let start = out.len();
        if let Err(error) = append_frame(out, &Disconnect { reason }) {
            warn!(%error, player = to.0, "cannot encode the disconnect reason");
        } else if let Some(body) = &mut self.kick_reason {
            // 跳过帧长与包号，复用刚写完的组件，避免再次编码。
            // Skip the frame length and packet id to reuse the encoded component.
            let mut reader = mc_bamboo_protocol::codec::Reader::new(&out[start..]);
            if reader.varint().is_ok() && reader.varint().is_ok() {
                *body = reader.rest().into();
            }
        }
        self.sink.kicked(reason);
        let _ = self.flush();
        if self.open {
            self.close();
        }
    }
}

/// 一名玩家自己的出口，从 [`Links::outlets`] 借来：每名接收方各写各的缓冲时，不同线程可以
/// 各拿几名玩家的。写法和经 [`Links`] 写给他完全一样。
///
/// One player's own outlet, borrowed through [`Links::outlets`]: when every receiver only
/// writes their own buffer, different threads can each take a few players'. Writing here is
/// exactly writing to that player through [`Links`].
pub(crate) struct Outlet<'a> {
    id: PlayerId,
    link: &'a mut Link,
    multicasts: &'a Multicasts,
}

impl Outlet<'_> {
    pub(crate) fn id(&self) -> PlayerId {
        self.id
    }

    /// 见 [`Links::send`]。 / See [`Links::send`].
    pub(crate) fn send<P: ClientboundPacket>(&mut self, packet: &P) {
        self.link.catch_up(self.multicasts);
        self.link
            .send_with(self.id, |frames| append_frame(frames, packet));
    }

    /// 见 [`Links::send_encoded`]。 / See [`Links::send_encoded`].
    pub(crate) fn send_encoded(&mut self, frames: &[u8]) {
        self.link.catch_up(self.multicasts);
        if self.link.open {
            self.link.buffer.push_raw(frames);
        }
    }
}

/// 主控投给这个岛的一个出站包（岛的实施计划第 2 节第 28 行：只有玩家所在的岛写他的
/// 缓冲，主控产生的帧经岛的信箱）。
///
/// One outbound packet the master posts to this island (island plan, section 2,
/// row 28: only a player's own island writes their buffer; master frames go
/// through the island's mailbox).
enum FrameMail {
    To(PlayerId, Vec<u8>),
    Shared(PlayerId, Arc<SharedFrames>),
    All(Vec<u8>),
    Kick(PlayerId, Component),
    FanOut(IslandTask),
}

/// 在一个岛上执行的一小段投递（系统消息逐个看接收者的聊天可见性、命令反馈逐个看是不是
/// OP、签名聊天逐个接收者打包）。主控当场做一件事时，不在主控手里的岛的那一份记成它，
/// 岛落地时在自己身上执行（计划 5.5.3）。
///
/// A small delivery run on one island (a system message checking each
/// receiver's chat visibility, command feedback checking for ops, signed chat
/// packed per receiver). When the master does something at once, the share of
/// an island that is away is recorded as one of these and runs on that island
/// when it lands (plan 5.5.3).
pub(crate) type IslandTask = Arc<dyn Fn(&mut crate::region::Region) + Send + Sync>;

/// 主控延后投给一个不在手里的岛的一条出站投递（计划 5.5.3），岛落地时按顺序执行。
///
/// One outbound delivery the master defers for an island that is away (plan
/// 5.5.3); the island applies them in order when it lands.
#[derive(Clone)]
pub(crate) enum FanOut {
    /// 给这个岛上所有人的帧。
    All(Arc<[u8]>),
    /// 给这个岛上某一名玩家的帧（不在这个岛上就丢掉）。
    To(PlayerId, Arc<[u8]>),
    /// 踢掉这个岛上的某一名玩家。
    Kick(PlayerId, Component),
    /// 在这个岛上执行的一小段投递。
    Run(IslandTask),
}

impl FanOut {
    /// 这一条占出站队列多少字节（给上限记账，岛的实施计划 5.6.5）：帧按长度算，踢人和
    /// 在岛上执行的投递按一个固定的小数算。
    ///
    /// What this entry costs against the queue's byte limit (island plan
    /// 5.6.5): frames by length, kicks and island-side deliveries a small
    /// fixed amount.
    pub(crate) fn cost(&self) -> usize {
        match self {
            Self::All(frames) | Self::To(_, frames) => frames.len(),
            Self::Kick(..) | Self::Run(_) => 64,
        }
    }
}

/// 在一个停放着的岛上按先后做完这些投递。
///
/// Run these deliveries on a parked island, in order.
pub(crate) fn deliver(region: &mut crate::region::Region, items: &[FanOut]) {
    for item in items {
        match item {
            FanOut::Run(task) => task(region),
            other => region.links.apply_fan_out(other),
        }
    }
}

/// 主控当场做一件事时对「不在主控手里的岛」的收集（计划 5.5.3）。
struct Absent {
    /// 那些岛上的玩家。`None` 是所有不在这个岛上的人（[`Links::begin_fan_out_elsewhere`]）。
    ///
    /// The players on those islands; `None` is everyone not on this island
    /// ([`Links::begin_fan_out_elsewhere`]).
    ids: Option<std::collections::BTreeSet<PlayerId>>,
    /// 按发生的先后记下的投递。
    out: Vec<FanOut>,
}

/// 所有玩家的出站链路。
#[derive(Default)]
pub(crate) struct Links {
    /// 打开时，写不到的部分（给所有人的帧、给不在场玩家的帧）按先后记在这里。
    ///
    /// While set, what cannot be written here (frames for everyone, frames for
    /// players who are away) is recorded in order.
    absent: Option<Absent>,
    /// 岛自己的一刻里要说给别的岛上的人听的，交回时由主控投递（[`Self::tell_others`]）。
    ///
    /// What this island's own tick has to tell players of other islands, delivered by the master
    /// at hand-back ([`Self::tell_others`]).
    for_others: Vec<IslandTask>,
    links: BTreeMap<PlayerId, Link>,
    /// 多人共用的定长实体事件帧，第一次广播才分配。
    /// Allocate the fixed-size event frame on the first multicast.
    event_frame: Vec<u8>,
    /// 岛的出站信箱：主控执行时打开，写给玩家的包先按顺序投进这里，主控做完这件事
    /// 岛再按原顺序写进各名玩家的缓冲。`depth` 是嵌套层数，回到 0 才应用。
    ///
    /// The island's outbound mailbox: open while the master runs something,
    /// packets for players are posted here in order, and the island writes them
    /// into each player's buffer in the same order once the master is done.
    /// `depth` counts nesting; the mail is applied when it returns to 0.
    mail: Vec<FrameMail>,
    depth: usize,
    muted: usize,
    /// 身体隐掉了的人，见 [`crate::plugin::hiding::Cloak`]。 / Players with hidden bodies.
    pub(crate) cloak: Option<Box<crate::plugin::hiding::Cloak>>,
    /// 刻末叫醒连接任务的派送口（一组链路一个，即一个岛一个），从第一个给得出的出口要来。
    /// 没有时刷出的线程当场叫醒。
    ///
    /// The end-of-tick outlet for waking connection tasks (one per set of
    /// links, so one per island), taken from the first sink that offers one.
    /// Without it the flushing thread wakes on the spot.
    waking: Option<Box<dyn Waking>>,
    multicasts: Multicasts,
}

impl Links {
    /// 主控开始在这个岛上执行一件事（全局类命令、控制台命令、交回的全局改动）：
    /// 之后写给玩家的包都先进岛的出站信箱。可以嵌套。
    ///
    /// The master starts running something on this island (a global or console
    /// command, a handed-back global change): packets go to the island's
    /// outbound mailbox from now on. May nest.
    pub(crate) fn open_mailbox(&mut self) {
        self.depth += 1;
    }

    /// 主控做完了：最外层时岛按投递顺序把信箱里的包写进各名玩家的缓冲。齐步和现在的
    /// 分离驱动都在这一刻应用，所以写进缓冲的顺序和时点和直接写一样。
    ///
    /// The master is done: at the outermost level the island writes the posted
    /// packets into each buffer in posting order. Both drives apply it right
    /// here for now, so order and timing match direct writes.
    pub(crate) fn deliver_mailbox(&mut self) {
        debug_assert!(self.depth > 0, "信箱没有打开");
        self.depth = self.depth.saturating_sub(1);
        if self.depth > 0 {
            return;
        }
        self.empty_mailbox();
    }

    fn empty_mailbox(&mut self) {
        for mail in std::mem::take(&mut self.mail) {
            match mail {
                FrameMail::To(to, frames) => self.send_frames(to, &frames),
                FrameMail::Shared(to, frames) => self.send_shared(to, frames),
                FrameMail::All(frames) => self.broadcast(&frames),
                FrameMail::Kick(to, reason) => self.kick(to, &reason),
                FrameMail::FanOut(task) => self.fan_out(|| task),
            }
        }
    }

    /// 信箱开着的时候要在岛之间搬链路（命令做到一半发现要拼岛）：把投进去的当场写掉、关上，
    /// 搬完用 [`Self::resume_mailbox`] 照原来的层数开回来。写的先后和一直开着相同。
    ///
    /// Links have to move between islands while the mailbox is open (a command finds halfway
    /// that it must join islands): write what was posted and close it, then reopen to the same
    /// depth with [`Self::resume_mailbox`]. Packets keep the order they would have had.
    pub(crate) fn pause_mailbox(&mut self) -> usize {
        debug_assert_eq!(self.muted, 0, "不出声的一段里不拼岛");
        let depth = std::mem::take(&mut self.depth);
        self.empty_mailbox();
        depth
    }

    /// 见 [`Self::pause_mailbox`]。 / See [`Self::pause_mailbox`].
    pub(crate) fn resume_mailbox(&mut self, depth: usize) {
        debug_assert!(!self.posting(), "信箱已经开着");
        self.depth = depth;
    }

    fn posting(&self) -> bool {
        self.depth > 0
    }

    /// 开始收集给不在主控手里的岛的投递；`ids` 是那些岛上的玩家（计划 5.5.3）。
    ///
    /// Start collecting deliveries for islands that are away; `ids` are the
    /// players on them (plan 5.5.3).
    pub(crate) fn begin_fan_out(&mut self, ids: std::collections::BTreeSet<PlayerId>) {
        self.collect_for(Some(ids));
    }

    /// 同 [`Self::begin_fan_out`]，但凡是这个岛上没有链路的玩家都算不在场：别的岛上的人一个
    /// 都没借时用，不必先列出他们。
    ///
    /// Like [`Self::begin_fan_out`], but every player without a link here counts as away: for
    /// work that borrows nobody from the other islands and need not list them first.
    pub(crate) fn begin_fan_out_elsewhere(&mut self) {
        self.collect_for(None);
    }

    fn collect_for(&mut self, ids: Option<std::collections::BTreeSet<PlayerId>>) {
        debug_assert!(self.absent.is_none(), "收集已经开着");
        self.absent = Some(Absent {
            ids,
            out: Vec::new(),
        });
    }

    /// 结束收集，取走记下的投递（按发生的先后）。
    ///
    /// Stop collecting and take the recorded deliveries, in order.
    pub(crate) fn end_fan_out(&mut self) -> Vec<FanOut> {
        debug_assert!(!self.posting(), "出站信箱还开着就结束收集");
        self.absent
            .take()
            .map(|absent| absent.out)
            .unwrap_or_default()
    }

    /// 开始一段「不出声」的执行：之后写给玩家的包先进信箱，[`Self::end_muted`] 把它们丢掉。
    /// 岛上的函数先在自己的快照上试做一条计分板 / 命令存储命令时用——真正的包由主控
    /// 在交回时重做这条命令时发。返回值交给 `end_muted`。
    ///
    /// Start a muted stretch: packets for players go to the mailbox and
    /// [`Self::end_muted`] throws them away. Used when a function on an island first
    /// applies a scoreboard / command-storage command to its own snapshot; the real
    /// packets go out when the master replays the command at hand-back. The returned mark
    /// goes to `end_muted`.
    pub(crate) fn begin_muted(&mut self) -> usize {
        self.depth += 1;
        self.muted += 1;
        self.mail.len()
    }

    /// 见 [`Self::begin_muted`]：丢掉这一段里进信箱的包，外层信箱里原有的留着。
    ///
    /// See [`Self::begin_muted`]: drop what this stretch posted and keep what an outer
    /// mailbox already held.
    pub(crate) fn end_muted(&mut self, mark: usize) {
        self.mail.truncate(mark);
        self.muted -= 1;
        self.depth = self.depth.saturating_sub(1);
    }

    /// 正在预演一条稍后回放的命令。 / Whether this is a command preview before replay.
    pub(crate) fn muted(&self) -> bool {
        self.muted != 0
    }

    /// 在信箱里的同一序列中记下跨岛投递。 / Preserve delivery order with the outbound mailbox.
    pub(crate) fn fan_out_ordered(&mut self, task: impl FnOnce() -> IslandTask) {
        if self.absent.is_none() {
            return;
        }
        if self.posting() {
            self.mail.push(FrameMail::FanOut(task()));
        } else {
            self.fan_out(task);
        }
    }

    /// 正在收集时记下一小段要在不在场的岛上执行的投递；没在收集时什么都不做。
    ///
    /// Record a delivery to run on the islands that are away, if collecting.
    pub(crate) fn fan_out(&mut self, task: impl FnOnce() -> IslandTask) {
        if let Some(absent) = &mut self.absent {
            absent.out.push(FanOut::Run(task()));
        }
    }

    /// 说给全服听的话，这里的人（`here`）已经收到了：正在收集时和 [`Self::fan_out`] 一样记下，否则
    /// （岛在跑自己的一刻）等交回时发给别的岛上的人。`tell` 发给一个岛上的人，跳过名单里的；拆合岛
    /// 和搬家可能让收到过的人换了岛，所以带着名单。
    ///
    /// Something everyone on the server should hear and the players here (`here`) have: recorded
    /// like [`Self::fan_out`] while collecting, otherwise (the island runs its own tick) kept for
    /// the other islands at hand-back. `tell` tells one island's players except those listed;
    /// splits, merges and moves may put someone who has heard it on another island.
    pub(crate) fn tell_others(
        &mut self,
        here: std::collections::BTreeSet<PlayerId>,
        tell: impl Fn(&mut crate::region::Region, &std::collections::BTreeSet<PlayerId>)
        + Send
        + Sync
        + 'static,
    ) {
        if self.muted() {
            return;
        }
        let task: IslandTask = Arc::new(move |region| tell(region, &here));
        if self.absent.is_some() {
            self.fan_out(|| task);
        } else {
            self.for_others.push(task);
        }
    }

    /// 接过另一份链路用 [`Self::tell_others`] 留下的。
    /// Take over what another set of links kept through [`Self::tell_others`].
    pub(crate) fn keep_for_others(&mut self, mut tasks: Vec<IslandTask>) {
        self.for_others.append(&mut tasks);
    }

    /// 取走 [`Self::tell_others`] 留下的。 / Take what [`Self::tell_others`] kept.
    pub(crate) fn take_for_others(&mut self) -> Vec<IslandTask> {
        std::mem::take(&mut self.for_others)
    }

    /// 正在收集并且这名玩家在不在场的岛上。
    fn is_absent(&self, id: PlayerId) -> bool {
        self.absent
            .as_ref()
            .is_some_and(|absent| match &absent.ids {
                Some(ids) => ids.contains(&id),
                None => !self.links.contains_key(&id),
            })
    }

    /// 岛落地时照着做一条延后的投递（[`FanOut::Run`] 由调用方在整个岛上执行，见 [`deliver`]）。
    ///
    /// Apply one deferred delivery when the island lands ([`FanOut::Run`] is
    /// run by the caller on the whole island).
    pub(crate) fn apply_fan_out(&mut self, item: &FanOut) {
        match item {
            FanOut::All(frames) => self.broadcast(frames),
            FanOut::To(to, frames) => self.send_frames(*to, frames),
            FanOut::Kick(to, reason) => self.kick(*to, reason),
            FanOut::Run(_) => {}
        }
    }

    /// 岛拆分：`players` 的链路（连同还没刷出去的缓冲）搬进一份新的。只在岛停放时调用，
    /// 这时出站信箱是关着的、空的。
    ///
    /// Island split: move the links of `players`, buffers included. Only while
    /// the island is parked, when the outbound mailbox is closed and empty.
    pub(crate) fn split_off(&mut self, players: &std::collections::BTreeSet<PlayerId>) -> Self {
        debug_assert!(self.depth == 0 && self.mail.is_empty(), "出站信箱还开着");
        self.settle_here();
        let mut out = Self {
            cloak: self.cloak.clone(),
            ..Self::default()
        };
        for id in players {
            if let Some(mut link) = self.links.remove(id) {
                self.multicasts.leave(link.reader);
                link.reader = out.multicasts.join();
                out.links.insert(*id, link);
            }
        }
        out.waking = out.links.values().find_map(|link| link.sink.waking());
        out
    }

    /// 岛合并：另一份的链路并进来。
    ///
    /// Island merge: take the other side's links.
    pub(crate) fn absorb(&mut self, mut other: Self) {
        debug_assert!(self.depth == 0 && self.mail.is_empty(), "出站信箱还开着");
        debug_assert!(other.depth == 0 && other.mail.is_empty(), "出站信箱还开着");
        other.settle_here();
        self.for_others.append(&mut other.for_others);
        // 来的人里有隐身的，在这里弄出的动静也得瞒着。
        // Hidden people among those arriving keep making no noise here.
        if let Some(cloak) = other.cloak.take() {
            crate::plugin::hiding::Cloak::join(&mut self.cloak, *cloak);
        }
        for (id, mut link) in other.links {
            link.reader = self.multicasts.join();
            let previous = self.links.insert(id, link);
            debug_assert!(previous.is_none(), "玩家在两个岛上");
        }
        if self.waking.is_none() {
            self.waking = other.waking;
        }
    }

    /// 有链路的玩家，按编号升序。测试核对拆合用。
    #[cfg(test)]
    pub(crate) fn players(&self) -> Vec<PlayerId> {
        self.links.keys().copied().collect()
    }

    pub(crate) fn add(&mut self, id: PlayerId, sink: Box<dyn PlayerSink>) {
        if self.waking.is_none() {
            self.waking = sink.waking();
        }
        let link = Link {
            sink,
            buffer: Outgoing::default(),
            open: true,
            kick_reason: None,
            reader: self.multicasts.join(),
        };
        if let Some(previous) = self.links.insert(id, link) {
            self.multicasts.leave(previous.reader);
        }
    }

    pub(crate) fn watch_kick(&mut self, id: PlayerId) {
        if let Some(link) = self.open_link(id) {
            link.kick_reason = Some(Box::default());
        }
    }

    pub(crate) fn take_kick_reason(&mut self, id: PlayerId) -> Option<Box<[u8]>> {
        self.links
            .get_mut(&id)?
            .kick_reason
            .take()
            .filter(|body| !body.is_empty())
    }

    /// 连接已经结束，丢掉这名玩家的链路和还没发出去的包。
    pub(crate) fn remove(&mut self, id: PlayerId) {
        if let Some(link) = self.links.remove(&id) {
            self.multicasts.leave(link.reader);
        }
    }

    /// 这名玩家还能收包。没有这名玩家，或者它已经被踢时是 `false`。
    pub(crate) fn is_open(&self, id: PlayerId) -> bool {
        self.links.get(&id).is_some_and(|link| link.open)
    }

    /// 这名玩家开着的链路，之前发给他的都已经在缓冲里。
    ///
    /// This player's open link, with everything sent to them so far in its buffer.
    fn open_link(&mut self, id: PlayerId) -> Option<&mut Link> {
        let link = self.links.get_mut(&id).filter(|link| link.open)?;
        link.catch_up(&self.multicasts);
        Some(link)
    }

    /// 发一个包。包太大编码不出来时踢掉这名玩家，别的玩家不受影响。
    pub(crate) fn send<P: ClientboundPacket>(&mut self, to: PlayerId, packet: &P) {
        self.send_with(to, |frames| append_frame(frames, packet));
    }

    /// 让可跳过的包在原缓冲区内处理编码失败，普通包仍然走断开路径。
    /// Let skippable packets handle encoding failure in place. Other errors still disconnect.
    pub(crate) fn send_with(
        &mut self,
        to: PlayerId,
        encode: impl FnOnce(&mut Vec<u8>) -> Result<(), FrameError>,
    ) {
        if self.posting() {
            // 不在场的玩家（混合驱动下他的岛不在主控手里）照样投：信箱应用时会记成给他
            // 那个岛的延后投递。
            // A player who is away (their island is, under the hybrid drive)
            // is still posted to: applying the mailbox records a deferred
            // delivery for their island.
            if !self.is_open(to) && !self.is_absent(to) {
                return;
            }
            let mut frames = Vec::new();
            match encode(&mut frames) {
                Ok(()) => self.mail.push(FrameMail::To(to, frames)),
                Err(error) => self.kick_unencodable(to, &error),
            }
            return;
        }
        if self.is_absent(to) {
            let mut frames = Vec::new();
            let item = match encode(&mut frames) {
                Ok(()) => FanOut::To(to, frames.into()),
                Err(error) => {
                    warn!(%error, player = to.0, "kicking a player whose packet cannot be encoded");
                    FanOut::Kick(to, Component::translate(PACKET_ERROR, []))
                }
            };
            if let Some(absent) = &mut self.absent {
                absent.out.push(item);
            }
            return;
        }
        if let Some(link) = self.open_link(to) {
            link.send_with(to, encode);
        }
    }

    /// 要发给他的包编码不出来：断开。
    ///
    /// A packet meant for this player cannot be encoded: disconnect them.
    pub(crate) fn kick_unencodable(&mut self, to: PlayerId, error: &FrameError) {
        warn!(%error, player = to.0, "kicking a player whose packet cannot be encoded");
        self.kick(to, &Component::translate(PACKET_ERROR, []));
    }

    /// 所有玩家各自的出口，按编号升序。主控正在这个岛上执行、或者有玩家不在场时给不出来：
    /// 那时的包要按先后进信箱，不能各写各的。
    ///
    /// Everyone's own outlet, ascending by id. None while the master is running something on
    /// this island or with players away: packets then go to the mailbox in order and cannot be
    /// written side by side.
    pub(crate) fn outlets(&mut self) -> Option<impl Iterator<Item = Outlet<'_>>> {
        if self.posting() || self.absent.is_some() {
            return None;
        }
        let multicasts = &self.multicasts;
        Some(self.links.iter_mut().map(move |(&id, link)| Outlet {
            id,
            link,
            multicasts,
        }))
    }

    /// `broadcastEntityEvent`：先按编号顺序投给观察者，再投给玩家本人。
    /// Deliver to observers in order, then to the player itself.
    pub(crate) fn send_entity_event(
        &mut self,
        viewers: &std::collections::BTreeSet<PlayerId>,
        player: Option<PlayerId>,
        packet: &mc_bamboo_protocol::packet::play::EntityEvent,
    ) {
        if viewers.len() + usize::from(player.is_some()) <= 1 {
            if let Some(to) = player.or_else(|| viewers.first().copied()) {
                self.send(to, packet);
            }
            return;
        }
        let mut frame = mem::take(&mut self.event_frame);
        frame.clear();
        append_frames(&mut frame, packet);
        if self.posting() || self.absent.is_some() {
            for &id in viewers {
                self.send_encoded(id, &frame);
            }
        } else {
            self.send_frames_to_each(viewers, &frame);
        }
        if let Some(id) = player {
            self.send_encoded(id, &frame);
        }
        self.event_frame = frame;
    }

    /// 发一个已经编码好的完整帧，投递规则和 [`Links::send`] 逐条相同（主控执行时既没开着也
    /// 不在场的玩家直接丢掉）。给同一刻要把同一个包发给许多人、只想编码一次的调用方用。
    ///
    /// Send one already encoded frame with exactly the delivery rules of
    /// [`Links::send`] (while the master runs, a player neither open nor away is
    /// dropped). For callers sending one packet to many in a tick that want to
    /// encode it once.
    pub(crate) fn send_encoded(&mut self, to: PlayerId, frame: &[u8]) {
        if self.posting() {
            if !self.is_open(to) && !self.is_absent(to) {
                return;
            }
            self.mail.push(FrameMail::To(to, frame.to_vec()));
            return;
        }
        if self.is_absent(to) {
            if let Some(absent) = &mut self.absent {
                absent.out.push(FanOut::To(to, frame.into()));
            }
            return;
        }
        if let Some(link) = self.open_link(to) {
            link.buffer.push_raw(frame);
        }
    }

    /// 发一份和别人共用的帧，投递规则和 [`Links::send`] 逐条相同；连接层只压一次。
    ///
    /// Send frames shared with other players, with exactly the delivery rules of
    /// [`Links::send`]; the connection layer compresses them once.
    pub(crate) fn send_common(&mut self, to: PlayerId, frames: &Arc<SharedFrames>) {
        if self.posting() || self.is_absent(to) {
            self.send_encoded(to, frames.raw());
        } else if let Some(link) = self.open_link(to) {
            link.buffer.push_shared(Arc::clone(frames));
        }
    }

    /// 发已经编码好的帧。
    pub(crate) fn send_frames(&mut self, to: PlayerId, frames: &[u8]) {
        if frames.is_empty() {
            return;
        }
        if self.posting() {
            self.mail.push(FrameMail::To(to, frames.to_vec()));
            return;
        }
        if self.is_absent(to) {
            if let Some(absent) = &mut self.absent {
                absent.out.push(FanOut::To(to, frames.into()));
            }
            return;
        }
        if let Some(link) = self.open_link(to) {
            link.buffer.push_raw(frames);
        }
    }

    /// 同一批已经编码好的帧发给一组玩家（一名实体的全部观察者），结果和对每人调一次
    /// [`Links::send_frames`] 逐字节相同。观察者占在线人数不小的一部分时，按编号并排走一遍
    /// 链路表，不逐个查找；主控执行或有不在场的玩家时照逐个的路子走。空的帧不产生任何字节，
    /// 直接跳过。
    ///
    /// Send one batch of encoded frames to a set of players (all observers of
    /// an entity); byte for byte the same as one [`Links::send_frames`] each.
    /// When the observers are a sizeable share of the links, walk the link table
    /// alongside them by id instead of looking each up; while the master runs or
    /// with players away, go one by one. Empty frames produce no bytes and are
    /// skipped.
    pub(crate) fn send_frames_to_each(
        &mut self,
        to: &std::collections::BTreeSet<PlayerId>,
        frames: &[u8],
    ) {
        if frames.is_empty() || to.is_empty() {
            return;
        }
        if self.posting() || self.absent.is_some() || to.len() * 4 < self.links.len() {
            for &id in to {
                self.send_frames(id, frames);
            }
            return;
        }
        let (Some(&first), Some(&last)) = (to.first(), to.last()) else {
            return;
        };
        let mut links = self.links.range_mut(first..=last).peekable();
        for &id in to {
            while links.next_if(|(linked, _)| **linked < id).is_some() {}
            if let Some((_, link)) = links.next_if(|(linked, _)| **linked == id)
                && link.open
            {
                link.catch_up(&self.multicasts);
                link.buffer.push_raw(frames);
            }
        }
    }

    /// 发多共用的、已经编码好的帧（区块包）。
    pub(crate) fn send_shared(&mut self, to: PlayerId, frames: Arc<SharedFrames>) {
        if self.posting() {
            self.mail.push(FrameMail::Shared(to, frames));
            return;
        }
        if let Some(link) = self.open_link(to) {
            link.buffer.push_shared(frames);
        }
    }

    /// 发给所有人，帧只编码一次。
    pub(crate) fn broadcast(&mut self, frames: &[u8]) {
        if self.posting() {
            self.mail.push(FrameMail::All(frames.to_vec()));
            return;
        }
        for link in self.links.values_mut().filter(|link| link.open) {
            link.catch_up(&self.multicasts);
            link.buffer.push_raw(frames);
        }
        if let Some(absent) = &mut self.absent {
            absent.out.push(FanOut::All(frames.into()));
        }
    }

    /// 发给除 `except` 以外的所有人。进服消息改用 `broadcast_system_message` 后只剩测试用。
    ///
    /// Send to everyone except `except`. Test-only since the join message moved to
    /// `broadcast_system_message`.
    #[cfg(test)]
    pub(crate) fn broadcast_except(&mut self, except: PlayerId, frames: &[u8]) {
        if self.posting() {
            let ids: Vec<PlayerId> = self.links.keys().copied().collect();
            for id in ids.into_iter().filter(|&id| id != except) {
                self.send_frames(id, frames);
            }
            return;
        }
        for (_, link) in self
            .links
            .iter_mut()
            .filter(|(id, link)| **id != except && link.open)
        {
            link.catch_up(&self.multicasts);
            link.buffer.push_raw(frames);
        }
    }

    /// 告诉客户端断开的原因，然后关闭链路，之后写给它的包都丢弃。
    ///
    /// 玩家留在世界里，直到连接层的 [`Inbound::Leave`](crate::Inbound::Leave) 到达。
    pub(crate) fn kick(&mut self, to: PlayerId, reason: &Component) {
        if self.posting() {
            self.mail.push(FrameMail::Kick(to, reason.clone()));
            return;
        }
        if self.is_absent(to) {
            if let Some(absent) = &mut self.absent {
                absent.out.push(FanOut::Kick(to, reason.clone()));
            }
            return;
        }
        if let Some(link) = self.open_link(to) {
            link.kick(to, reason);
        }
    }

    /// 开发重启：给每个人发转服包后关闭链路，客户端随即连回这个地址。只在关服时、岛全停放
    /// 着用，信箱和不在场收集都关着。
    ///
    /// Dev restart: send everyone a transfer and close the link; the client reconnects to
    /// that address. Used only at shutdown with every island parked.
    pub(crate) fn transfer_all(&mut self, host: &str, port: u16) {
        debug_assert!(!self.posting() && self.absent.is_none());
        self.settle_here();
        let packet = mc_bamboo_protocol::packet::play::Transfer {
            host,
            port: port.into(),
        };
        for (id, link) in self.links.iter_mut().filter(|(_, link)| link.open) {
            if let Err(error) = append_frame(link.buffer.raw_buffer(), &packet) {
                warn!(%error, player = id.0, "cannot encode the transfer");
            }
            let _ = link.flush();
            if link.open {
                link.close();
            }
        }
    }

    /// 踢掉所有人。
    pub(crate) fn kick_all(&mut self, reason: &Component) {
        let ids: Vec<PlayerId> = self.links.keys().copied().collect();
        for id in ids {
            self.kick(id, reason);
        }
    }

    /// 把攒下的包交给连接层。连接层拒收时关闭这条链路。
    /// 返回这一刻所有玩家实际交出去的未压缩字节数，给剖析器记账。
    ///
    /// 有派送口时帧照样当场进各条连接的队列（记账、拒收、和关闭的先后都不变），只有叫醒
    /// 连接任务攒到最后一次交给派送口：刷出的线程（岛的 tick 线程）不再对每条连接各付
    /// 一次跨线程叫醒。
    ///
    /// Hand the buffered packets to the connection layer, closing a link whose
    /// connection refuses them. Returns the uncompressed bytes handed over this
    /// tick, for the profiler.
    ///
    /// With a waking outlet the frames still enter each connection's queue on
    /// the spot (accounting, refusal and the order against closes unchanged);
    /// only the wakes of the connection tasks are gathered and handed to the
    /// outlet once, so the flushing thread (the island's tick thread) no longer
    /// pays a cross-thread wake per connection.
    pub(crate) fn flush(&mut self) -> u64 {
        debug_assert!(!self.posting(), "出站信箱还开着就刷出");
        self.settle_here();
        let Some(waking) = &mut self.waking else {
            return self
                .links
                .values_mut()
                .filter(|link| link.open)
                .map(|link| link.flush())
                .sum();
        };
        let mut wakes = Vec::new();
        let bytes = self
            .links
            .values_mut()
            .filter(|link| link.open)
            .map(|link| link.flush_deferred(&mut wakes))
            .sum();
        if !wakes.is_empty() {
            waking.wake_all(wakes);
        }
        bytes
    }

    /// 同 [`Self::flush`]，但只刷 `players`，别人攒着的包留到刻末。人少，当场逐个叫醒，不经
    /// 派送口多转一手。
    ///
    /// Like [`Self::flush`] for `players` only; what others have buffered stays
    /// until the end of the tick. They are few, so each connection is woken on
    /// the spot instead of taking the detour through the outlet.
    pub(crate) fn flush_to(&mut self, players: &[PlayerId]) -> u64 {
        debug_assert!(!self.posting(), "出站信箱还开着就刷出");
        players
            .iter()
            .filter_map(|&id| self.open_link(id).map(Link::flush))
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use mc_bamboo_protocol::{
        frame::MAX_PACKET_LEN,
        packet::play::{ChunkBatchFinished, KeepAlive, LevelChunkWithLight},
    };

    use super::*;

    const ALICE: PlayerId = PlayerId(1);
    const BOB: PlayerId = PlayerId(2);

    #[derive(Default)]
    struct SinkState {
        batches: Vec<Vec<u8>>,
        closes: usize,
        refuses: bool,
    }

    #[derive(Clone, Default)]
    struct TestSink(Arc<Mutex<SinkState>>);

    impl TestSink {
        fn bytes(&self) -> Vec<u8> {
            self.0.lock().unwrap().batches.concat()
        }

        fn batches(&self) -> usize {
            self.0.lock().unwrap().batches.len()
        }

        fn closes(&self) -> usize {
            self.0.lock().unwrap().closes
        }

        fn refuse(&self) {
            self.0.lock().unwrap().refuses = true;
        }
    }

    impl PlayerSink for TestSink {
        fn send(&mut self, frames: Outgoing) -> bool {
            let mut state = self.0.lock().unwrap();
            if state.refuses {
                return false;
            }
            state.batches.push(frames.to_raw_bytes());
            true
        }

        fn close(&mut self) {
            self.0.lock().unwrap().closes += 1;
        }
    }

    /// 内容比一帧的上限还大的包。
    struct Oversized;

    impl ClientboundPacket for Oversized {
        const ID: i32 = 1;

        fn write_body(&self, out: &mut Vec<u8>) {
            out.resize(out.len() + MAX_PACKET_LEN + 1, 0);
        }
    }

    fn links_with(ids: &[PlayerId]) -> (Links, Vec<TestSink>) {
        let mut links = Links::default();
        let sinks: Vec<TestSink> = ids.iter().map(|_| TestSink::default()).collect();
        for (&id, sink) in ids.iter().zip(&sinks) {
            links.add(id, Box::new(sink.clone()));
        }
        (links, sinks)
    }

    fn frame<P: ClientboundPacket>(packet: &P) -> Vec<u8> {
        encode_frames(packet)
    }

    #[test]
    fn entity_event_multicast_matches_individual_writes() {
        let ids = [ALICE, BOB, PlayerId(3), PlayerId(4)];
        for posting in [false, true] {
            let (mut direct, expected) = links_with(&ids);
            let (mut grouped, actual) = links_with(&ids);
            for links in [&mut direct, &mut grouped] {
                links.kick(ids[3], &Component::text("bye"));
                if posting {
                    links.open_mailbox();
                }
            }
            for count in 0..=ids.len() {
                let viewers = ids[..count].iter().copied().collect();
                for player in [None, Some(ids[2])] {
                    let packet = mc_bamboo_protocol::packet::play::EntityEvent {
                        entity_id: 5000,
                        event: count as u8,
                    };
                    for &id in &ids[..count] {
                        direct.send(id, &packet);
                    }
                    if let Some(id) = player {
                        direct.send(id, &packet);
                    }
                    grouped.send_entity_event(&viewers, player, &packet);
                }
            }
            for links in [&mut direct, &mut grouped] {
                if posting {
                    links.deliver_mailbox();
                }
                links.flush();
            }
            for (left, right) in expected.iter().zip(&actual) {
                assert_eq!(left.bytes(), right.bytes());
            }
        }
    }

    #[test]
    fn one_flush_hands_over_everything_written_in_the_tick() {
        let (mut links, sinks) = links_with(&[ALICE]);
        let first = KeepAlive { id: 1 };
        let second = ChunkBatchFinished { batch_size: 9 };

        links.send(ALICE, &first);
        links.send(ALICE, &second);
        assert_eq!(sinks[0].batches(), 0);
        links.flush();
        links.flush();

        assert_eq!(sinks[0].batches(), 1);
        assert_eq!(sinks[0].bytes(), [frame(&first), frame(&second)].concat());
    }

    #[test]
    fn shared_frames_keep_their_place_between_raw_frames() {
        let (mut links, sinks) = links_with(&[ALICE]);
        let packet = LevelChunkWithLight {
            x: 3,
            z: -2,
            body: &[1; 300],
        };
        let mut shared_bytes = Vec::new();
        append_frame(&mut shared_bytes, &packet).unwrap();
        let shared = Arc::new(SharedFrames::new(shared_bytes.clone()));
        let first = KeepAlive { id: 1 };
        let last = ChunkBatchFinished { batch_size: 1 };

        links.send(ALICE, &first);
        links.send_shared(ALICE, Arc::clone(&shared));
        links.send(ALICE, &last);
        links.flush();

        assert_eq!(
            sinks[0].bytes(),
            [frame(&first), shared_bytes, frame(&last)].concat()
        );
        assert_eq!(sinks[0].batches(), 1);
    }

    #[test]
    fn flush_reports_the_uncompressed_bytes_it_handed_over() {
        let (mut links, sinks) = links_with(&[ALICE, BOB]);
        let first = KeepAlive { id: 1 };
        let second = ChunkBatchFinished { batch_size: 9 };
        let shared = Arc::new(SharedFrames::new(vec![1, 2, 3, 4, 5]));

        links.send(ALICE, &first);
        links.send_shared(ALICE, Arc::clone(&shared));
        links.send(BOB, &second);
        let expected = (frame(&first).len() + shared.raw().len() + frame(&second).len()) as u64;

        assert_eq!(links.flush(), expected);
        assert_eq!(links.flush(), 0, "空缓冲不再记账");
        assert_eq!(
            sinks[0].bytes().len() + sinks[1].bytes().len(),
            expected as usize
        );
    }

    #[test]
    fn refused_bytes_are_not_counted_as_flushed() {
        let (mut links, sinks) = links_with(&[ALICE, BOB]);
        sinks[0].refuse();

        links.broadcast(&[1, 2, 3]);
        assert_eq!(links.flush(), 3, "拒收的那名玩家不算");
        assert_eq!(sinks[1].bytes(), [1, 2, 3]);
    }

    #[test]
    fn one_shared_frame_can_be_handed_to_many_players() {
        let (mut links, sinks) = links_with(&[ALICE, BOB]);
        let shared = Arc::new(SharedFrames::new(vec![1, 2, 3]));

        links.send_shared(ALICE, Arc::clone(&shared));
        links.send_shared(BOB, Arc::clone(&shared));
        links.flush();

        assert_eq!(sinks[0].bytes(), [1, 2, 3]);
        assert_eq!(sinks[1].bytes(), [1, 2, 3]);
    }

    #[test]
    fn broadcast_reaches_everyone_and_except_skips_one() {
        let (mut links, sinks) = links_with(&[ALICE, BOB]);

        links.broadcast(&[1]);
        links.broadcast_except(ALICE, &[2]);
        links.send_frames(ALICE, &[3]);
        links.flush();

        assert_eq!(sinks[0].bytes(), [1, 3]);
        assert_eq!(sinks[1].bytes(), [1, 2]);
    }

    #[test]
    fn writing_to_an_unknown_player_is_harmless() {
        let (mut links, sinks) = links_with(&[ALICE]);

        links.send(BOB, &KeepAlive { id: 1 });
        links.send_frames(BOB, &[1]);
        links.kick(BOB, &Component::text("bye"));
        links.remove(BOB);
        links.flush();

        assert!(!links.is_open(BOB));
        assert_eq!(sinks[0].batches(), 0);
    }

    #[test]
    fn kick_flushes_the_reason_closes_and_drops_later_writes() {
        let (mut links, sinks) = links_with(&[ALICE]);
        let reason = Component::text("bye");
        let queued = KeepAlive { id: 1 };

        links.send(ALICE, &queued);
        links.kick(ALICE, &reason);
        let expected = [frame(&queued), frame(&Disconnect { reason: &reason })].concat();
        assert_eq!(sinks[0].bytes(), expected);
        assert_eq!(sinks[0].closes(), 1);
        assert!(!links.is_open(ALICE));

        links.send(ALICE, &queued);
        links.broadcast(&[1]);
        links.kick(ALICE, &reason);
        links.flush();
        assert_eq!(sinks[0].bytes(), expected);
        assert_eq!(sinks[0].closes(), 1);
    }

    #[test]
    fn refused_frames_close_the_link_and_later_writes_are_dropped() {
        let (mut links, sinks) = links_with(&[ALICE, BOB]);
        sinks[0].refuse();

        links.broadcast(&[1]);
        links.flush();

        assert!(!links.is_open(ALICE));
        assert_eq!(sinks[0].closes(), 1);
        assert!(links.is_open(BOB));
        assert_eq!(sinks[1].bytes(), [1]);

        links.broadcast(&[2]);
        links.flush();
        assert_eq!(sinks[0].closes(), 1);
        assert_eq!(sinks[0].batches(), 0);
        assert_eq!(sinks[1].bytes(), [1, 2]);
    }

    #[test]
    fn kicking_a_refusing_sink_closes_it_once() {
        let (mut links, sinks) = links_with(&[ALICE]);
        sinks[0].refuse();

        links.kick(ALICE, &Component::text("bye"));

        assert_eq!(sinks[0].closes(), 1);
    }

    #[test]
    fn oversized_packet_kicks_only_its_receiver() {
        let (mut links, sinks) = links_with(&[ALICE, BOB]);
        let queued = KeepAlive { id: 1 };

        links.send(ALICE, &queued);
        links.send(ALICE, &Oversized);
        links.send(BOB, &queued);
        links.flush();

        let reason = Component::translate(PACKET_ERROR, []);
        assert_eq!(
            sinks[0].bytes(),
            [frame(&queued), frame(&Disconnect { reason: &reason })].concat()
        );
        assert_eq!(sinks[0].closes(), 1);
        assert!(!links.is_open(ALICE));
        assert_eq!(sinks[1].bytes(), frame(&queued));
        assert!(links.is_open(BOB));
    }

    /// 主控执行期间写的包先进岛的出站信箱，应用之前一个字节都不进缓冲；应用后和直接
    /// 写的字节、顺序、踢人效果逐位相同（含编码失败转成的踢人、踢人之后被丢掉的包）。
    ///
    /// Packets written while the master runs stay in the island's outbound
    /// mailbox until applied; afterwards the bytes, order and kicks match direct
    /// writes exactly (including an encode failure turned into a kick and the
    /// packets dropped after a kick).
    #[test]
    fn mailbox_writes_match_direct_writes_and_wait_for_delivery() {
        fn script(links: &mut Links) {
            let shared = Arc::new(SharedFrames::new(vec![9, 9]));
            links.send(ALICE, &KeepAlive { id: 1 });
            links.broadcast(&[1, 2]);
            links.send_shared(BOB, Arc::clone(&shared));
            links.send(BOB, &Oversized);
            links.send_frames(BOB, &[7]);
            links.broadcast_except(ALICE, &[3]);
            links.kick(ALICE, &Component::text("bye"));
            links.send(ALICE, &ChunkBatchFinished { batch_size: 2 });
        }
        let (mut direct, direct_sinks) = links_with(&[ALICE, BOB]);
        script(&mut direct);
        direct.flush();

        let (mut posted, posted_sinks) = links_with(&[ALICE, BOB]);
        posted.open_mailbox();
        posted.open_mailbox();
        script(&mut posted);
        posted.deliver_mailbox();
        assert!(posted.is_open(ALICE), "内层关上时还没应用");
        assert_eq!(posted_sinks[0].batches(), 0, "应用之前不碰缓冲");
        posted.deliver_mailbox();
        posted.flush();

        for (direct, posted) in direct_sinks.iter().zip(&posted_sinks) {
            assert_eq!(direct.bytes(), posted.bytes());
            assert_eq!(direct.closes(), posted.closes());
        }
        assert!(!posted.is_open(ALICE));
        assert!(!posted.is_open(BOB), "编码失败照样踢掉");
    }

    /// 一组观察者一次发和逐个 `send_frames` 逐字节相同：观察者多（并排走）和少（逐个查）、
    /// 有不在链路表里的编号、有已经关掉的链路、在主控信箱里写，几种都比。
    ///
    /// Sending to a set of observers at once matches one `send_frames` each,
    /// byte for byte: many observers (walking alongside) and few (lookups), ids
    /// with no link, a closed link, and writes through the master's mailbox.
    #[test]
    fn sending_to_each_matches_one_send_at_a_time() {
        let ids: Vec<PlayerId> = (1..=12).map(PlayerId).collect();
        let sets: Vec<std::collections::BTreeSet<PlayerId>> = vec![
            (1..=12).map(PlayerId).collect(),
            [2, 3, 5, 8, 13, 40].into_iter().map(PlayerId).collect(),
            [0, 4, 6, 7].into_iter().map(PlayerId).collect(),
            [0, 7].into_iter().map(PlayerId).collect(),
            [12].into_iter().map(PlayerId).collect(),
            std::collections::BTreeSet::new(),
        ];
        for posting in [false, true] {
            let (mut single, single_sinks) = links_with(&ids);
            let (mut batched, batched_sinks) = links_with(&ids);
            for links in [&mut single, &mut batched] {
                links.kick(PlayerId(5), &Component::text("bye"));
                links.send_shared(PlayerId(3), Arc::new(SharedFrames::new(vec![9, 9])));
                if posting {
                    links.open_mailbox();
                }
            }
            for (round, set) in sets.iter().enumerate() {
                let frames = [round as u8, 1, 2];
                for &id in set {
                    single.send_frames(id, &frames);
                }
                batched.send_frames_to_each(set, &frames);
                for &id in set {
                    single.send_frames(id, &[]);
                }
                batched.send_frames_to_each(set, &[]);
            }
            for links in [&mut single, &mut batched] {
                if posting {
                    links.deliver_mailbox();
                }
                links.flush();
            }
            for (single, batched) in single_sinks.iter().zip(&batched_sinks) {
                assert_eq!(single.bytes(), batched.bytes());
                assert_eq!(single.batches(), batched.batches());
            }
            assert_eq!(batched_sinks[1].bytes(), [0, 1, 2, 1, 1, 2]);
        }
    }

    /// 先编码好的帧走 `send_encoded`，和直接 `send` 同一个包逐字节相同：直接写、主控信箱里
    /// 写（含已经踢掉、不再开着的玩家）两种。
    ///
    /// A frame encoded up front through `send_encoded` matches `send` of the
    /// same packet byte for byte, written directly and through the master's
    /// mailbox (including a kicked player whose link is no longer open).
    #[test]
    fn send_encoded_matches_send() {
        let first = KeepAlive { id: 7 };
        let second = ChunkBatchFinished { batch_size: 3 };
        for posting in [false, true] {
            let (mut plain, plain_sinks) = links_with(&[ALICE, BOB]);
            let (mut encoded, encoded_sinks) = links_with(&[ALICE, BOB]);
            for links in [&mut plain, &mut encoded] {
                links.kick(BOB, &Component::text("bye"));
                if posting {
                    links.open_mailbox();
                }
            }
            plain.send(ALICE, &first);
            plain.send(BOB, &first);
            plain.send(ALICE, &second);
            encoded.send_encoded(ALICE, &frame(&first));
            encoded.send_encoded(BOB, &frame(&first));
            encoded.send_encoded(ALICE, &frame(&second));
            for links in [&mut plain, &mut encoded] {
                if posting {
                    links.deliver_mailbox();
                }
                links.flush();
            }
            for (plain, encoded) in plain_sinks.iter().zip(&encoded_sinks) {
                assert_eq!(plain.bytes(), encoded.bytes());
            }
            assert_eq!(
                encoded_sinks[0].bytes(),
                [frame(&first), frame(&second)].concat()
            );
        }
    }

    /// 数自己被叫醒了几次的叫醒办法。
    struct CountWake(std::sync::atomic::AtomicUsize);

    impl std::task::Wake for CountWake {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// 记下每一包叫醒办法的个数，再逐个叫醒。
    struct RecordingWaking(Arc<Mutex<Vec<usize>>>);

    impl Waking for RecordingWaking {
        fn wake_all(&mut self, wakes: Vec<std::task::Waker>) {
            self.0.lock().unwrap().push(wakes.len());
            for waker in wakes {
                waker.wake();
            }
        }
    }

    /// 支持延后叫醒的出口：延后放进来的照样记字节，交出一个数次数的叫醒办法；每要一次
    /// 派送口记一次。
    #[derive(Clone)]
    struct DeferringSink {
        inner: TestSink,
        woken: Arc<CountWake>,
        bundles: Arc<Mutex<Vec<usize>>>,
        outlets: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl PlayerSink for DeferringSink {
        fn send(&mut self, frames: Outgoing) -> bool {
            self.inner.send(frames)
        }

        fn close(&mut self) {
            self.inner.close();
        }

        fn send_deferred(&mut self, frames: Outgoing, wakes: &mut Vec<std::task::Waker>) -> bool {
            if !self.inner.send(frames) {
                return false;
            }
            wakes.push(std::task::Waker::from(Arc::clone(&self.woken)));
            true
        }

        fn waking(&self) -> Option<Box<dyn Waking>> {
            self.outlets
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Some(Box::new(RecordingWaking(Arc::clone(&self.bundles))))
        }
    }

    #[test]
    fn a_flush_hands_every_wake_to_the_outlet_at_once() {
        use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

        let bundles = Arc::new(Mutex::new(Vec::new()));
        let outlets = Arc::new(AtomicUsize::new(0));
        let sinks: Vec<DeferringSink> = (0..4)
            .map(|_| DeferringSink {
                inner: TestSink::default(),
                woken: Arc::new(CountWake(AtomicUsize::new(0))),
                bundles: Arc::clone(&bundles),
                outlets: Arc::clone(&outlets),
            })
            .collect();
        let plain = TestSink::default();
        let mut links = Links::default();
        for (id, sink) in (1..).map(PlayerId).zip(&sinks) {
            links.add(id, Box::new(sink.clone()));
        }
        links.add(PlayerId(9), Box::new(plain.clone()));
        assert_eq!(outlets.load(Relaxed), 1, "一组链路只要一个派送口");

        let keep_alive = KeepAlive { id: 5 };
        for id in [1, 2, 3, 4, 9] {
            links.send(PlayerId(id), &keep_alive);
        }
        // 4 号刷出前拒收：当场关闭，不交叫醒。
        sinks[3].inner.refuse();
        let expected_bytes = 3 * frame(&keep_alive).len() as u64 + frame(&keep_alive).len() as u64;
        assert_eq!(links.flush(), expected_bytes);
        assert_eq!(*bundles.lock().unwrap(), [3], "一刻的叫醒一次交出去");
        for sink in &sinks[..3] {
            assert_eq!(sink.woken.0.load(Relaxed), 1);
            assert_eq!(sink.inner.bytes(), frame(&keep_alive));
        }
        assert_eq!(sinks[3].inner.closes(), 1);
        assert_eq!(sinks[3].woken.0.load(Relaxed), 0);
        assert_eq!(plain.bytes(), frame(&keep_alive), "不支持延后的出口照常收");

        // 没攒东西的一刻不交空包；踢人当场刷出、当场关闭，不走派送口。
        assert_eq!(links.flush(), 0);
        links.send(PlayerId(1), &keep_alive);
        links.kick(PlayerId(1), &Component::text("bye"));
        assert_eq!(*bundles.lock().unwrap(), [3]);
        assert_eq!(sinks[0].inner.closes(), 1);
        assert_eq!(sinks[0].inner.batches(), 2);

        // 拆出去的一组另要一个派送口，并回来时留原来那个。
        let mut away = links.split_off(&[PlayerId(2)].into_iter().collect());
        assert_eq!(outlets.load(Relaxed), 2);
        away.send(PlayerId(2), &keep_alive);
        links.send(PlayerId(3), &keep_alive);
        away.flush();
        links.flush();
        assert_eq!(*bundles.lock().unwrap(), [3, 1, 1]);
        links.absorb(away);
        links.send(PlayerId(2), &keep_alive);
        links.send(PlayerId(3), &keep_alive);
        links.flush();
        assert_eq!(*bundles.lock().unwrap(), [3, 1, 1, 2]);
        assert_eq!(outlets.load(Relaxed), 2);
    }

    /// 交替计时：`BENCH_PLAYERS` 名玩家（缺省 80）人人互见，每刻每人一批 40 字节的帧发给
    /// 其余所有人，逐个 `send_frames` 和一次 `send_frames_to_each` 各跑一份，刷出后比字节。
    ///
    /// Alternating timing: everyone sees everyone; each tick every player sends
    /// 40 bytes to all the others, one `send_frames` each against one
    /// `send_frames_to_each`, and the flushed bytes are compared.
    #[test]
    #[ignore = "基准，用 release 手动跑"]
    fn dispatch_bench() {
        let players: i32 = std::env::var("BENCH_PLAYERS")
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(80);
        let ids: Vec<PlayerId> = (1..=players).map(PlayerId).collect();
        let (mut single, single_sinks) = links_with(&ids);
        let (mut batched, batched_sinks) = links_with(&ids);
        let viewers: Vec<std::collections::BTreeSet<PlayerId>> = ids
            .iter()
            .map(|&me| ids.iter().copied().filter(|&id| id != me).collect())
            .collect();
        for round in 0..4 {
            let (mut single_nanos, mut batched_nanos) = (0_u128, 0_u128);
            for tick in 0..200_u32 {
                let frames = [tick as u8; 40];
                let mut time_single = || {
                    let start = std::time::Instant::now();
                    for set in &viewers {
                        for &id in set {
                            single.send_frames(id, &frames);
                        }
                    }
                    single_nanos += start.elapsed().as_nanos();
                };
                let mut time_batched = || {
                    let start = std::time::Instant::now();
                    for set in &viewers {
                        batched.send_frames_to_each(set, &frames);
                    }
                    batched_nanos += start.elapsed().as_nanos();
                };
                if tick % 2 == 0 {
                    time_single();
                    time_batched();
                } else {
                    time_batched();
                    time_single();
                }
                single.flush();
                batched.flush();
            }
            for (single, batched) in single_sinks.iter().zip(&batched_sinks) {
                assert_eq!(single.bytes(), batched.bytes());
            }
            println!(
                "DISPATCH-BENCH round={round} players={players} single={:.3}us batched={:.3}us",
                single_nanos as f64 / 200_000.0,
                batched_nanos as f64 / 200_000.0,
            );
        }
    }

    #[test]
    fn kick_all_reaches_every_open_link() {
        let (mut links, sinks) = links_with(&[ALICE, BOB]);
        let reason = Component::text("bye");
        links.kick(BOB, &reason);

        links.kick_all(&reason);

        assert_eq!(sinks[0].closes(), 1);
        assert_eq!(sinks[1].closes(), 1);
    }
}
