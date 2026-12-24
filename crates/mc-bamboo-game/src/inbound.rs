//! 世界线程和连接任务之间的约定。

use std::sync::{
    Arc, Mutex, PoisonError, RwLock,
    atomic::{AtomicU64, AtomicUsize, Ordering},
    mpsc::{self, Receiver, Sender, TryRecvError},
};

use mc_bamboo_protocol::{
    packet::{
        play::{ClientInformation, PlayRequest, PlayerCommandKind},
        profile::ProfileProperty,
    },
    text::Component,
};
use uuid::Uuid;

use crate::{bell::Bell, outgoing::Outgoing, player_files::PlayerFiles, save_session::PlayerSaves};

/// 一次登录对应的玩家 ID，同时也是这名玩家的实体 ID。
///
/// 每次登录都分配新值，不用 UUID：同一账号快速重连时，
/// 旧连接的 [`Inbound::Leave`] 不会误删新连接的玩家。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlayerId(pub i32);

/// 世界线程发包的出口，连接层负责实现。两个方法都不能阻塞。
pub trait PlayerSink: Send {
    /// 交出一批完整的帧。积压太多或者连接已经结束时返回 `false`。
    fn send(&mut self, frames: Outgoing) -> bool;

    /// 已经交出的帧都写完之后关闭连接。
    fn close(&mut self);

    /// 这名玩家真的进了世界时调一次。`first` 是他没有存档，头一回来。被世界线程按名单挡下的
    /// 不会走到这里。
    ///
    /// Called once when this player really is in the world; `first` means there was no save of
    /// theirs. Anyone the world thread turns away by its lists never gets here.
    fn joined(&mut self, first: bool) {
        let _ = first;
    }

    /// 踢人时调一次，把给玩家看的原因也告诉连接层，它要写进日志。排在断开包前面：客户端收到
    /// 包就会关连接，那时连接层已经要用这个原因了。
    ///
    /// Called once on a kick, telling the connection layer the reason the player sees so it can
    /// log it. It comes before the disconnect packet: the client closes on receiving that, and
    /// the connection layer needs the reason by then.
    fn kicked(&mut self, reason: &Component) {
        let _ = reason;
    }

    /// 指向同一条连接的第二个出口。世界平时只经玩家所在的岛写他的出口；岛的 tick 线程
    /// 卡死、岛被判死时（`docs/island-implementation-plan.md` 5.6），主控够不着那个出口，
    /// 靠这一个发断开包并关闭连接。之后原来那个出口再写的帧必须被丢掉（连接已经结束）。
    /// 给不出第二个出口时返回 `None`：那样的玩家在他的岛被判死时不会被主动断开。
    ///
    /// A second exit to the same connection. The world normally writes a
    /// player's sink only through the island they are on; when that island's
    /// tick thread is stuck and the island is declared dead
    /// (`docs/island-implementation-plan.md` 5.6) the master cannot reach it
    /// and uses this one to send the disconnect and close. Frames the first
    /// sink writes afterwards must be dropped (the connection has ended).
    /// `None` when no second exit exists; such a player is not disconnected
    /// actively when their island dies.
    fn second_handle(&self) -> Option<Box<dyn PlayerSink>> {
        None
    }

    /// 同 [`Self::send`]（同样的记账、同样的拒收，帧当场进连接的队列），只是不当场叫醒
    /// 连接任务：要叫醒的话把叫醒的办法放进 `wakes`，调用方攒齐一刻的之后一次交给
    /// [`Waking`]。岛刻末刷出时用，免得岛的线程对每条连接各叫醒一次。缺省就是 `send`。
    ///
    /// Like [`Self::send`] (same accounting, same refusal, the frames enter the
    /// connection's queue right away) but without waking the connection task
    /// here: a wake that is due goes into `wakes`, and the caller hands a
    /// whole tick's worth to a [`Waking`] at once. Used by an island's
    /// end-of-tick flush so its thread does not wake every connection itself.
    /// Defaults to `send`.
    fn send_deferred(&mut self, frames: Outgoing, wakes: &mut Vec<std::task::Waker>) -> bool {
        let _ = wakes;
        self.send(frames)
    }

    /// 给持有这个出口的一组链路（一个岛）开一个刻末叫醒连接任务的派送口。给不出时
    /// `None`，那样刷出时在刷出的线程上当场叫醒。
    ///
    /// Open an end-of-tick waking outlet for the set of links (one island)
    /// holding this sink. `None` when there is none; the flushing thread then
    /// wakes on the spot.
    fn waking(&self) -> Option<Box<dyn Waking>> {
        None
    }
}

/// 一个岛刻末叫醒连接任务的派送口，连接层实现：岛的线程把一刻攒下的叫醒办法一次交过来，
/// 由连接层自己的线程去叫醒，岛的线程只付一次交接。不能阻塞。
///
/// An island's end-of-tick outlet for waking connection tasks, implemented
/// by the connection layer: the island thread hands over a tick's worth of
/// wakes at once and the connection layer's own threads do the waking, so the
/// island thread pays for a single hand-over. Must not block.
pub trait Waking: Send {
    /// 叫醒这些连接任务（顺序无关，每个叫醒一次）。
    ///
    /// Wake these connection tasks (any order, each once).
    fn wake_all(&mut self, wakes: Vec<std::task::Waker>);
}

/// 客户端从哪来、是什么客户端，没报的是空串。
/// Where the client came from and what it is; empty when not reported.
#[derive(Debug, Clone, Default)]
pub struct ClientOrigin {
    /// 握手里的地址，去掉转发和模组附加的部分。
    /// The handshake address without what forwarding and mod loaders append.
    pub host: String,
    /// `minecraft:brand`。
    pub brand: String,
}

/// 一名玩家进入世界需要的全部信息。
pub struct JoinRequest {
    pub id: PlayerId,
    pub uuid: Uuid,
    pub name: String,
    /// session server 或者代理给出的皮肤等属性。离线模式没有属性。
    pub properties: Vec<ProfileProperty>,
    /// Configuration 阶段收到的客户端设置，没收到时是默认值。
    pub client: ClientInformation,
    /// 配置时已经发给此连接的标签。
    /// The tag frames sent during this connection’s configuration.
    pub configuration_tags: Option<Arc<crate::NetworkTags>>,
    /// 转移登录时跳过服务器状态包。
    ///
    /// Skip the server status packet on a transfer login.
    pub transferred: bool,
    /// `ops.json` 里的权限等级，0 到 4。不在表里就是 0。
    ///
    /// Permission level from `ops.json`, 0 through 4. Missing players are 0.
    pub permission_level: u8,
    /// 是否列在 `ops.json` 里。等级 0 的 OP 也算 OP，刷屏豁免按这个判断。
    /// 进服时世界线程会按自己的权威副本重算这两个值。
    ///
    /// Whether the player is listed in `ops.json`. A level-0 op still counts for the spam
    /// exemption. The world thread recomputes both fields from its authoritative copy on join.
    pub is_op: bool,
    /// 连接层的对端 IP 文本（不含端口），供世界线程复查 IP 封禁。
    pub peer_ip: String,
    /// 进服日志里写的地址，`log-ips` 关着时是 `IP hidden`。
    ///
    /// The address for the join log line, `IP hidden` with `log-ips` off.
    pub address: String,
    /// 连接时填的域名和客户端品牌，只给插件看。
    /// The host name the client connected to and its brand, for plugins only.
    pub origin: ClientOrigin,
    /// 连接层判断满员时那一刻的在线人数，供世界线程按权威名单复查。
    pub online_at_login: usize,
    /// 插件看过原版的登录结论还是放行，世界线程不再按名单复查。
    /// A plugin let the player in despite the vanilla verdict; the lists are not checked again.
    pub admitted: bool,
    /// 连接层读出并解析好的存档。
    /// The save files, read and parsed by the connection layer.
    pub saves: PlayerSaves,
    pub sink: Box<dyn PlayerSink>,
    /// 这名玩家自己的入站队列的收端，进服后挂在玩家上。发端由连接任务留着。
    ///
    /// The receiving end of this player's own inbound queue; it moves onto the
    /// player on join. The connection task keeps the sending end.
    pub inbox: PlayerInbox,
}

/// 连接任务发给世界线程的消息。
///
/// 每条消息发出时盖一个递增的序号（[`Sequenced`]），世界线程按序号处理。
/// 一名玩家的 [`Request`](Inbound::Request) 和 [`Leave`](Inbound::Leave) 走他自己的队列
/// （[`PlayerSender`] → [`PlayerInbox`]，收端挂在世界里的玩家上），其余消息走主控队列
/// （[`InboundSender`] → [`InboundReceiver`]）。同一连接的消息序号递增、不会乱序；
/// 同一账号的 `Leave` 发出之后下一次 [`Join`](Inbound::Join) 才会发出，所以序号也更小。
///
/// Messages from the connection tasks to the world thread. Each is stamped with
/// an increasing sequence number when sent ([`Sequenced`]) and the world handles
/// them in that order. A player's `Request` and `Leave` go through that player's
/// own queue (its receiving end lives on the player in the world); everything
/// else goes through the master queue. One connection's messages have increasing
/// numbers, and an account's `Leave` is sent before its next `Join`, so it also
/// has the smaller number.
pub enum Inbound {
    Join(Box<JoinRequest>),
    Request {
        player: PlayerId,
        request: PlayRequest,
        /// 世界线程处理完这条消息后归还的配额。
        in_flight: InFlight,
    },
    /// 心跳算出的新延迟，单位是毫秒。
    Latency {
        player: PlayerId,
        millis: i32,
    },
    /// 连接结束了。不占配额，所以连接无论怎么结束都能送达。
    Leave {
        player: PlayerId,
    },
    /// `/whitelist reload` 从连接层读回来的白名单。
    WhitelistReload(crate::admin::WhitelistReload),
    /// 控制台输入线程从 stdin 读到的一行命令，世界线程按服务器控制台来源执行。
    ///
    /// A console line read from stdin by the input thread, executed by the world thread
    /// with the server-console source.
    ConsoleCommand(String),
    /// 同上，另外把这条命令自己的输出交回来：管理界面的命令栏等着看。日志里照样有。
    ///
    /// The same, handing the command's own output back too, for an admin UI's command bar. The
    /// log gets it as always.
    ConsoleRequest(String, crate::command::console::Reply),
    /// 在刻边界执行已认证连接的命令，回调只交付结果。
    ///
    /// Run an authenticated command at the tick boundary; the callback delivers its output.
    RconCommand(String, Box<dyn FnOnce(String) + Send>),
    /// 已认证的管理操作。 / Authenticated management call.
    Management(Box<crate::management::Request>),
    /// 界面在同一个进程里递来的请求。 / A request from the admin UI in this process.
    Panel(Box<crate::management::panel::Ask>),
    /// 开始一次在线备份。 / Start an online backup.
    Backup(crate::save_session::BackupRequest),
    /// 踢出所有玩家并结束世界线程。
    Shutdown,
}

impl Inbound {
    /// 发出去要不要叫醒世界线程（见 [`crate::bell`]）：发的人在等回应。每刻都有的移动、客户端
    /// 自己已经做完只是来报一声的（换格、放创造物品、关容器、按键状态）、以及要在刻里做的都不用。
    /// 没列在这里的请求等到下一刻开头，或者搭别人的铃一起做。
    ///
    /// Whether sending this wakes the world thread (see [`crate::bell`]): its
    /// sender awaits an answer. Moves that come every tick, things the client
    /// has already done and only reports (hotbar slot, creative items, closing
    /// a container, key state) and what belongs to the tick do not. A request
    /// not listed waits for the next tick start or rides along with another ring.
    pub(crate) fn rings(&self) -> bool {
        match self {
            Self::ConsoleCommand(_)
            | Self::ConsoleRequest(..)
            | Self::RconCommand(..)
            | Self::Management(_) => true,
            // 界面每秒看一眼世界，不值得叫醒；存盘和备份一样在刻里做。
            // The UI looks once a second, which is not worth waking for; saving belongs to the
            // tick like a backup.
            Self::Panel(ask) => matches!(ask.0, crate::management::panel::Kind::Work(..)),
            Self::Request { request, .. } => match request {
                PlayRequest::PlayerAction { .. }
                | PlayRequest::UseItemOn { .. }
                | PlayRequest::UseItem { .. }
                | PlayRequest::Attack { .. }
                | PlayRequest::Interact { .. }
                | PlayRequest::PickItemFromBlock { .. }
                | PlayRequest::PickItemFromEntity { .. }
                | PlayRequest::ContainerClick { .. }
                | PlayRequest::ContainerButtonClick { .. }
                | PlayRequest::ContainerSlotStateChanged { .. }
                | PlayRequest::RenameItem { .. }
                | PlayRequest::SelectTrade { .. }
                | PlayRequest::SetBeacon { .. }
                | PlayRequest::PlaceRecipe { .. }
                | PlayRequest::SignUpdate { .. }
                | PlayRequest::EditBook { .. }
                | PlayRequest::Chat { .. }
                | PlayRequest::ChatCommand { .. }
                | PlayRequest::CommandSuggestion { .. }
                | PlayRequest::ClientCommand { .. }
                | PlayRequest::ChangeDifficulty { .. }
                | PlayRequest::LockDifficulty { .. }
                | PlayRequest::ChangeGameMode { .. }
                | PlayRequest::SetGameRule { .. }
                | PlayRequest::SetCommandBlock { .. }
                | PlayRequest::SetCommandMinecart { .. }
                | PlayRequest::SetStructureBlock(_)
                | PlayRequest::SetJigsawBlock(_)
                | PlayRequest::JigsawGenerate { .. }
                | PlayRequest::SetTestBlock { .. }
                | PlayRequest::TestInstanceBlockAction(_)
                | PlayRequest::SpectatorAction { .. }
                | PlayRequest::TeleportToEntity { .. }
                | PlayRequest::BlockEntityTagQuery { .. }
                | PlayRequest::EntityTagQuery { .. }
                | PlayRequest::CustomClickAction(_) => true,
                PlayRequest::PlayerCommand { action, .. } => matches!(
                    action,
                    PlayerCommandKind::OpenInventory | PlayerCommandKind::StopSleeping
                ),
                _ => false,
            },
            _ => false,
        }
    }

    /// 只在刻里做、不在刻间做的消息：进服和离开（要挂票、撤票、等区块），以及要停下整个
    /// 世界的几件事。
    ///
    /// Messages handled only inside a tick, never between ticks: joining and
    /// leaving (tickets, waiting for chunks) and what stops the whole world.
    pub(crate) fn belongs_to_the_tick(&self) -> bool {
        matches!(
            self,
            Self::Join(_)
                | Self::Leave { .. }
                | Self::WhitelistReload(_)
                | Self::Backup(_)
                | Self::Shutdown
        ) || matches!(
            self,
            Self::Panel(ask) if !matches!(ask.0, crate::management::panel::Kind::Work(..))
        )
    }
}

/// 一条排队中的请求占用的配额，销毁时自动归还。
///
/// 连接任务靠计数限制积压：世界线程卡住或者客户端发包太快时断开连接，
/// 而不是停止读 socket，否则连接任务就读不到心跳回应了。
pub struct InFlight(Arc<AtomicUsize>);

impl InFlight {
    /// 占用一个配额。计数已经达到 `limit` 时返回 `None`。
    pub fn acquire(counter: &Arc<AtomicUsize>, limit: usize) -> Option<Self> {
        if counter.fetch_add(1, Ordering::Relaxed) < limit {
            Some(Self(Arc::clone(counter)))
        } else {
            counter.fetch_sub(1, Ordering::Relaxed);
            None
        }
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// 盖了序号的一条入站消息。序号在一个世界的所有发端之间共享、严格递增，
/// 世界线程按它把主控队列和各玩家的队列归并成一条（岛的实施计划第 6 节第 4 步）。
///
/// One stamped inbound message. The number is shared by every sender of one
/// world and strictly increasing; the world thread merges the master queue and
/// every player's queue by it (island plan, section 6, step 4).
pub struct Sequenced {
    pub seq: u64,
    pub message: Inbound,
}

/// 新建主控队列。返回的发端可以克隆，也能给每名玩家开一条自己的队列
/// （[`InboundSender::player_channel`]），它们共用同一个序号计数器。
///
/// Create the master queue. The sender can be cloned and can open a queue per
/// player ([`InboundSender::player_channel`]); all of them share one counter.
pub fn channel() -> (InboundSender, InboundReceiver) {
    let (sender, receiver) = mpsc::channel();
    let tags = ConfigurationTags(Arc::new(RwLock::new(crate::NetworkTags::core())));
    let registries = Arc::new(std::sync::OnceLock::new());
    let world_data = Arc::<mc_bamboo_data::world_data::Shared>::default();
    let player_files = Arc::<PlayerFiles>::default();
    let bell = Arc::<Bell>::default();
    let sender = InboundSender {
        tags: tags.clone(),
        registries: Arc::clone(&registries),
        world_data: Arc::clone(&world_data),
        player_files: Arc::clone(&player_files),
        stamp: Stamp(Arc::new(AtomicU64::new(0))),
        bell: Arc::clone(&bell),
        sender,
    };
    (
        sender,
        InboundReceiver {
            receiver,
            tags,
            registries,
            world_data,
            player_files,
            bell,
            tags_ready: None,
            stopping: None,
        },
    )
}

/// 收端已经不在了（世界线程结束，或者世界已经不收这名玩家的消息）。
///
/// The receiving end is gone (the world thread ended, or the world no longer
/// takes this player's messages).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed;

/// 序号计数器。一次原子加；同一发端连发的消息序号递增。
#[derive(Clone)]
struct Stamp(Arc<AtomicU64>);

impl Stamp {
    fn seal(&self, message: Inbound) -> Sequenced {
        Sequenced {
            seq: self.0.fetch_add(1, Ordering::Relaxed),
            message,
        }
    }
}

/// 主控队列的发端：进服、延迟、名单重载、控制台命令、关服都走这里。
/// 玩家的请求和离开也可以走这里（测试和没有玩家队列的场合），世界线程一样按序号处理。
///
/// The master queue's sender: join, latency, list reloads, console commands and
/// shutdown. A player's requests and leave may also come this way (tests, or
/// places without a player queue); the world handles them by number all the same.
#[derive(Clone)]
pub struct InboundSender {
    tags: ConfigurationTags,
    registries: Arc<std::sync::OnceLock<Arc<crate::NetworkRegistries>>>,
    world_data: Arc<mc_bamboo_data::world_data::Shared>,
    player_files: Arc<PlayerFiles>,
    stamp: Stamp,
    bell: Arc<Bell>,
    sender: Sender<Sequenced>,
}

impl InboundSender {
    /// 本世界最近一次提交的配置标签。
    /// The latest configuration tags committed by this world.
    pub fn configuration_tags(&self) -> Arc<crate::NetworkTags> {
        Arc::clone(&self.tags.0.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// 本世界冻结的注册表帧；沿用核心表的世界没有，连接用生成好的核心帧。
    /// 只在世界宣布配置就绪之后读。
    ///
    /// The registry frames frozen for this world. A world on the core tables has none and
    /// connections use the generated core frames. Read only after the world announced that
    /// configuration is ready.
    pub fn configuration_registries(&self) -> Option<&Arc<crate::NetworkRegistries>> {
        self.registries.get()
    }

    /// 把本世界现在这一代的标签和启动表绑到当前线程，直到守卫析构。连接任务、控制台这些
    /// 不在世界线程上的代码，凡是要编解码物品、聊天类型、画这类跟着世界走的数据，都先绑
    /// 一次。守卫不是 `Send`，不能留过 `.await`：每段同步的活绑一次。世界还没开完档时
    /// 绑到的是内置表。
    ///
    /// Bind this world's current tags and startup registries to the current thread until the
    /// guard is dropped. Code off the world thread (connection tasks, the console) binds
    /// once before it encodes or decodes anything that follows the world: items, chat types,
    /// paintings. The guard is not `Send` and cannot be held across an `.await`: bind once
    /// per synchronous piece of work. Before the world finished opening this binds the
    /// built-in tables.
    pub fn bind_world_data(&self) -> mc_bamboo_data::world_data::Bound {
        self.world_data.bind()
    }

    /// 本世界「现在这一代」的单元格，给自己起线程的调用方带过去。
    ///
    /// The cell of this world's current generation, for callers that start their own
    /// threads.
    pub fn world_data(&self) -> &Arc<mc_bamboo_data::world_data::Shared> {
        &self.world_data
    }

    /// 读出并解析一名要进来的玩家的存档、统计和进度，连接任务进服时调用。上一次离开时写的
    /// 还没落盘的话，用留在内存里的那份。物品里的附魔、纹饰这些按本世界的启动表解析。
    ///
    /// Read and parse the save, statistics and advancements of a player about to join, called
    /// by the connection task. What the last leave wrote but has not reached the disk comes
    /// from memory. Enchantments, trims and the like on items are looked up in this world's
    /// startup registries.
    pub fn load_player(&self, root: &std::path::Path, uuid: &[u8; 16]) -> PlayerSaves {
        PlayerSaves::load(root, uuid, &self.world_data, &self.player_files)
    }

    /// 盖上序号发出。世界线程已经结束时失败。
    pub fn send(&self, message: Inbound) -> Result<(), Closed> {
        send(&self.sender, &self.stamp, &self.bell, message)
    }

    /// 给一名玩家开一条自己的队列：发端留给连接任务，收端放进 [`JoinRequest::inbox`]。
    ///
    /// Open a queue for one player: the connection task keeps the sender and the
    /// receiver goes into [`JoinRequest::inbox`].
    pub fn player_channel(&self) -> (PlayerSender, PlayerInbox) {
        let (sender, receiver) = mpsc::channel();
        let inbox = PlayerInbox::from_receiver(receiver, Arc::clone(&self.bell));
        (
            PlayerSender {
                stamp: self.stamp.clone(),
                bell: Arc::clone(&self.bell),
                sender,
                farewell: inbox.farewell.clone(),
            },
            inbox,
        )
    }
}

/// 盖上序号放进队列，要及时回应的再按铃。先进队列、后按铃（见 [`crate::bell`]）。
///
/// Stamp the message and queue it, then ring for one that wants a prompt
/// answer. Queue first, ring second (see [`crate::bell`]).
fn send(
    sender: &Sender<Sequenced>,
    stamp: &Stamp,
    bell: &Bell,
    message: Inbound,
) -> Result<(), Closed> {
    let rings = message.rings();
    sender.send(stamp.seal(message)).map_err(|_| Closed)?;
    if rings {
        bell.ring();
    }
    Ok(())
}

/// 主控队列的收端，世界线程持有。
///
/// The master queue's receiver, held by the world thread.
pub struct InboundReceiver {
    receiver: Receiver<Sequenced>,
    tags: ConfigurationTags,
    registries: Arc<std::sync::OnceLock<Arc<crate::NetworkRegistries>>>,
    world_data: Arc<mc_bamboo_data::world_data::Shared>,
    player_files: Arc<PlayerFiles>,
    bell: Arc<Bell>,
    tags_ready: Option<Box<dyn FnOnce() + Send>>,
    stopping: Option<Box<dyn FnOnce(Option<crate::admin::NameAndId>) + Send>>,
}

#[derive(Clone)]
pub(crate) struct ConfigurationTags(Arc<RwLock<Arc<crate::NetworkTags>>>);

impl ConfigurationTags {
    pub(crate) fn publish(&self, snapshot: &Arc<crate::NetworkTags>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = Arc::clone(snapshot);
    }
}

/// 按序号阻塞地逐条取，所有发端都没了时结束。给替换世界线程的测试用。
///
/// Blocking iteration in order until every sender is gone; for tests that
/// replace the world thread.
impl IntoIterator for InboundReceiver {
    type Item = Inbound;
    type IntoIter = std::iter::Map<mpsc::IntoIter<Sequenced>, fn(Sequenced) -> Inbound>;

    fn into_iter(self) -> Self::IntoIter {
        self.receiver.into_iter().map(|sealed| sealed.message)
    }
}

impl InboundReceiver {
    /// 存档里的标签可以用于连接配置时通知一次。
    /// Notify once when the world's initial tags are available for configuration.
    pub fn on_initial_tags(&mut self, ready: impl FnOnce() + Send + 'static) {
        self.tags_ready = Some(Box::new(ready));
    }

    /// 这些队列共用的铃，世界线程两刻之间睡在上面。
    ///
    /// The bell these queues share; the world thread sleeps on it between ticks.
    pub(crate) fn bell(&self) -> &Arc<Bell> {
        &self.bell
    }

    /// 世界开始关服（还没存盘）时通知一次，连接层据此不再接受新连接。玩家用 `/stop` 停的
    /// 带上他是谁。在世界线程上调用，不能等待。
    /// Notify once when the world begins to shut down, before saving, so the
    /// connection layer stops accepting; names the player when it was their
    /// `/stop`. Called on the world thread, so it must not wait.
    pub fn on_stopping(
        &mut self,
        stopping: impl FnOnce(Option<crate::admin::NameAndId>) + Send + 'static,
    ) {
        self.stopping = Some(Box::new(stopping));
    }

    pub(crate) fn announce_stopping(&mut self, by: Option<crate::admin::NameAndId>) {
        if let Some(stopping) = self.stopping.take() {
            stopping(by);
        }
    }

    /// 本世界「现在这一代」的单元格：世界开档后发布第一代，以后每次换代再发布。
    ///
    /// The cell of this world's current generation: the world publishes the first one after
    /// opening the save and again on every swap.
    pub(crate) fn world_data(&self) -> &Arc<mc_bamboo_data::world_data::Shared> {
        &self.world_data
    }

    /// 交给 IO 线程写的玩家文件的账，和连接任务共用。
    /// The books on player files handed to the IO thread, shared with the connection tasks.
    pub(crate) fn player_files(&self) -> &Arc<PlayerFiles> {
        &self.player_files
    }

    /// 发布本世界冻结的注册表帧，要在 [`publish_initial_tags`](Self::publish_initial_tags) 之前。
    /// Publish the registry frames frozen for this world, before
    /// [`publish_initial_tags`](Self::publish_initial_tags).
    pub(crate) fn publish_registries(&mut self, frames: &Arc<crate::NetworkRegistries>) {
        let _ = self.registries.set(Arc::clone(frames));
    }

    pub(crate) fn publish_initial_tags(
        &mut self,
        tags: &Arc<crate::NetworkTags>,
    ) -> ConfigurationTags {
        self.tags.publish(tags);
        if let Some(ready) = self.tags_ready.take() {
            ready();
        }
        self.tags.clone()
    }

    /// 阻塞等下一条。所有发端都没了时返回 `None`。
    pub fn recv(&self) -> Option<Sequenced> {
        self.receiver.recv().ok()
    }

    /// 不等待地取一条，没有就返回 `None`。
    pub fn try_recv(&self) -> Option<Sequenced> {
        self.receiver.try_recv().ok()
    }

    /// 取出已经到达的全部消息，追加到 `out`。返回发端是不是已经全没了。
    pub(crate) fn drain_into(&self, out: &mut Vec<Sequenced>) -> bool {
        loop {
            match self.receiver.try_recv() {
                Ok(message) => out.push(message),
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => return true,
            }
        }
    }
}

/// 一名玩家的离开消息由谁写进日志。平时世界处理他的离开时写；关服时世界不再处理离开，照官方也
/// 要在 `lost connection` 之后有这一行，就把话留在这里，由连接结束时写。两边先后不定，恰好一次。
///
/// Who logs a player's leave message. Normally the world does when it handles the leave. At
/// shutdown it no longer handles leaves, yet vanilla still writes the line after `lost
/// connection`, so the words are left here for the end of the connection to write. Whichever side
/// comes last writes it, exactly once.
#[derive(Clone, Default)]
pub(crate) struct Farewell(Arc<Mutex<FarewellState>>);

#[derive(Default)]
enum FarewellState {
    #[default]
    Connected,
    Lost,
    Words(Component),
}

impl Farewell {
    fn turn(&self, next: FarewellState) -> FarewellState {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut state, next)
    }

    /// 世界不会再处理他的离开了。 / The world will not handle this leave any more.
    pub(crate) fn leave_words(&self, words: Component) {
        if let FarewellState::Lost = self.turn(FarewellState::Words(words.clone())) {
            crate::chat::log_told(&words);
        }
    }

    fn lost(&self) {
        if let FarewellState::Words(words) = self.turn(FarewellState::Lost) {
            crate::chat::log_told(&words);
        }
    }
}

/// 一名玩家自己的队列的发端，连接任务持有，只发这名玩家的
/// [`Request`](Inbound::Request) 和 [`Leave`](Inbound::Leave)。
///
/// The sender of one player's own queue, held by the connection task. It only
/// carries that player's `Request` and `Leave`. Cloning gives another handle
/// to the same queue; the shared stamp keeps their sequence numbers ordered.
#[derive(Clone)]
pub struct PlayerSender {
    stamp: Stamp,
    bell: Arc<Bell>,
    sender: Sender<Sequenced>,
    farewell: Farewell,
}

impl PlayerSender {
    /// 连接结束了，告诉世界他走了。世界已经停下时不用通知，它留了话就写进日志。
    /// The connection ended: tell the world the player left. A world that has stopped needs no
    /// telling; the words it left are logged.
    pub fn leave(&self, player: PlayerId) {
        let _ = self.send(Inbound::Leave { player });
        self.farewell.lost();
    }

    /// 盖上序号发出。世界已经不收这名玩家的消息时失败。
    pub fn send(&self, message: Inbound) -> Result<(), Closed> {
        debug_assert!(matches!(
            message,
            Inbound::Request { .. } | Inbound::Leave { .. }
        ));
        send(&self.sender, &self.stamp, &self.bell, message)
    }
}

/// 一名玩家自己的队列的收端。进服后挂在世界里的玩家上，跟着玩家走。
/// 包一层锁只是为了让持有它的类型能在线程之间共享引用（`mpsc::Receiver` 不是
/// `Sync`）；同一时刻只有主控或者玩家所在的岛之一在碰它，锁永远没有争用。
///
/// 分离驱动下主控收包时把只碰本岛的请求放回这里交给岛（[`Self::hand_to_island`]），岛在
/// 自己这一刻的开头取走（[`Self::take_for_island`]）；岛那时发现做不了的再交还主控
/// （[`Self::defer`]）。主控下次取的时候三处一起取，按序号归并。
///
/// The receiver of one player's own queue. After join it lives on the player
/// in the world and moves with them. The lock only makes types holding it
/// shareable across threads (`mpsc::Receiver` is not `Sync`); at any moment
/// only the master or the player's island touches it, so the lock is never
/// contended. Under the detached drive the master hands island-only requests
/// back here for the island ([`Self::hand_to_island`]), which takes them at
/// the start of its tick ([`Self::take_for_island`]) and hands back what it
/// turns out unable to do ([`Self::defer`]). The master's next drain takes
/// all three and merges them by number.
pub struct PlayerInbox {
    state: Mutex<InboxState>,
    bell: Arc<Bell>,
    pub(crate) farewell: Farewell,
}

struct InboxState {
    receiver: Receiver<Sequenced>,
    /// 主控交给岛的请求，按序号。
    for_island: Vec<Sequenced>,
    /// 岛交还主控的消息，按序号。
    deferred: Vec<Sequenced>,
}

impl PlayerInbox {
    fn state(&self) -> std::sync::MutexGuard<'_, InboxState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 取出已经到达的全部消息，追加到 `out`：岛还没取走的、岛交还的、队列里新到的。
    /// 前两样的序号都比队列里的小。
    ///
    /// Append every message that has arrived to `out`: what the island has
    /// not taken yet, what it handed back, and what is new in the queue. The
    /// first two have smaller numbers than the queue.
    pub(crate) fn drain_into(&self, out: &mut Vec<Sequenced>) {
        let mut state = self.state();
        out.append(&mut state.for_island);
        out.append(&mut state.deferred);
        while let Ok(message) = state.receiver.try_recv() {
            out.push(message);
        }
    }

    /// 主控把一条只碰本岛的请求交给岛（按序号一条条交）。
    ///
    /// The master hands an island-only request to the island (in order).
    pub(crate) fn hand_to_island(&self, message: Sequenced) {
        self.state().for_island.push(message);
    }

    /// 岛取走主控交给它的请求。
    ///
    /// The island takes the requests the master handed it.
    pub(crate) fn take_for_island(&self, out: &mut Vec<Sequenced>) {
        out.append(&mut self.state().for_island);
    }

    /// 岛处理不了的消息交还主控。同一名玩家后面的消息也要跟着交还（调用方按序号来）。
    ///
    /// Hand a message the island cannot handle back to the master. Later
    /// messages of the player must follow (callers go in sequence order).
    ///
    /// 照样按铃：主控这一刻做完就能接着做，不必再等一刻。
    /// Rings as usual: the master can take it right after this tick instead of the next.
    pub(crate) fn defer(&self, message: Sequenced) {
        let rings = message.message.rings();
        self.state().deferred.push(message);
        if rings {
            self.bell.ring();
        }
    }

    /// 替这名玩家按一次「重生」，和他自己发来的走同一条路。
    /// Press "respawn" for this player, taking the same road as their own request.
    pub(crate) fn respawn(&self, player: PlayerId) {
        self.defer(Sequenced {
            seq: 0,
            message: Inbound::Request {
                player,
                request: PlayRequest::ClientCommand {
                    action: mc_bamboo_protocol::packet::play::ClientCommandKind::PerformRespawn,
                },
                in_flight: InFlight(Arc::new(AtomicUsize::new(1))),
            },
        });
    }

    /// 有没有交还主控的消息。
    pub(crate) fn has_deferred(&self) -> bool {
        !self.state().deferred.is_empty()
    }

    /// 世界已经取到、还没做的请求：交给岛还没取走的和岛交还主控的。测试用来判断确认该在哪一刻到。
    ///
    /// Requests the world has taken but not run yet: those handed to the island
    /// and not taken, and those the island handed back. Tests use it to know
    /// which tick an acknowledgement is due in.
    #[cfg(test)]
    pub(crate) fn unrun_requests(&self, mut each: impl FnMut(&PlayRequest)) {
        let state = self.state();
        for Sequenced { message, .. } in state.for_island.iter().chain(&state.deferred) {
            if let Inbound::Request { request, .. } = message {
                each(request);
            }
        }
    }
}

impl Default for PlayerInbox {
    /// 一条没有发端的空队列，给不经过连接层建出来的玩家用。
    fn default() -> Self {
        Self::from_receiver(mpsc::channel().1, Arc::default())
    }
}

impl PlayerInbox {
    fn from_receiver(receiver: Receiver<Sequenced>, bell: Arc<Bell>) -> Self {
        Self {
            state: Mutex::new(InboxState {
                receiver,
                for_island: Vec::new(),
                deferred: Vec::new(),
            }),
            bell,
            farewell: Farewell::default(),
        }
    }
}

/// 按序号把这一刻取到的消息归并成一条。每条队列本身已经按序号递增，
/// 序号全局唯一，所以结果和「所有消息走一条通道」的到达顺序相同。
///
/// Merge this tick's messages by number. Each queue is already increasing and
/// numbers are unique, so the result is the arrival order of a single channel.
pub(crate) fn merge(batch: &mut [Sequenced]) {
    batch.sort_unstable_by_key(|message| message.seq);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_flight_quota_is_returned_on_drop() {
        let counter = Arc::new(AtomicUsize::new(0));
        let first = InFlight::acquire(&counter, 2);
        let second = InFlight::acquire(&counter, 2);

        assert!(first.is_some() && second.is_some());
        assert!(InFlight::acquire(&counter, 2).is_none());
        drop(first);
        assert!(InFlight::acquire(&counter, 2).is_some());
    }
}
