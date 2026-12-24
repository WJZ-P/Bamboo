//! 在线玩家表：登录的准入表，不是游戏状态。

use std::{
    sync::{
        Arc, OnceLock,
        atomic::{AtomicI32, Ordering},
    },
    time::Instant,
};

use mc_bamboo_auth::Profile;
use mc_bamboo_protocol::packet::profile::ProfileProperty;
use tokio_util::sync::{CancellationToken, WaitForCancellationFuture};
use tracing::info;
use uuid::Uuid;

use crate::{
    event::{PlayerInfo, ServerEvent},
    server::Shared,
    timeline::LeaveReason,
};

/// 玩家进不了服务器的原因。Login 阶段的断开原因是 JSON 文本组件，
/// 这里和官方一样用翻译键，让客户端按自己的语言显示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JoinRefusal {
    ServerFull,
}

/// 下一个可用的实体 ID。
static NEXT_ENTITY_ID: AtomicI32 = AtomicI32::new(1);
/// 玩家表和这名玩家的连接之间的两个信号。
#[derive(Clone, Default)]
pub(crate) struct SessionSignals {
    /// 取消它，连接就会结束。
    kick: CancellationToken,
    /// 这名玩家离开玩家表时取消。
    gone: CancellationToken,
}

/// 玩家表里的一项。
#[derive(Clone)]
pub(crate) struct OnlinePlayer {
    pub(crate) info: PlayerInfo,
    signals: SessionSignals,
    /// 官方 `ServerOpList.canBypassPlayerLimit`：满员时只有这个位为真的 OP 能进。
    pub(crate) bypasses_player_limit: bool,
    /// 进服先后的序号。
    ///
    /// The join sequence number.
    pub(crate) joined: Option<u64>,
    /// 客户端是否允许在样本中显示姓名。
    /// Whether this player allows their name in the status sample.
    pub(crate) allows_listing: bool,
}

/// 玩家加不进玩家表的原因。
pub(crate) enum AddPlayerError {
    Full,
    /// 同名玩家还在线，这是它的信号。
    Duplicate(SessionSignals),
}

impl OnlinePlayer {
    pub(crate) fn signals(&self) -> SessionSignals {
        self.signals.clone()
    }
}

/// 一名玩家的在线状态。销毁时自动从玩家表移除，所以连接无论怎么结束都不会留下幽灵玩家。
pub(crate) struct PlayerSession {
    shared: Arc<Shared>,
    signals: SessionSignals,
    pub(crate) name: String,
    pub(crate) uuid: Uuid,
    /// session server 或者代理给出的皮肤等属性。离线模式没有属性。
    pub(crate) properties: Vec<ProfileProperty>,
    pub(crate) entity_id: i32,
    /// 此次登录使用了转移握手。
    ///
    /// This login used a transfer handshake.
    pub(crate) transferred: bool,
    /// 插件放行的，世界线程不再按名单复查。
    /// Let in by a plugin; the world thread does not check the lists again.
    pub(crate) admitted: bool,
    /// 域名和品牌，进服时交给世界线程。 / Host name and brand, handed over on join.
    pub(crate) origin: mc_bamboo_game::ClientOrigin,
    /// 登录时玩家表里的人数，世界线程按权威名单复查满员用。
    pub(crate) online_at_login: usize,
    /// 交给世界线程了。没走到这一步的不算进过游戏，离开时不记。
    ///
    /// Handed to the world thread. Anyone who never got here was not in the game, and their
    /// leaving is not logged.
    pub(crate) entered: bool,
    /// 世界线程真的放他进世界的时刻。 / When the world thread really let them in.
    inside_since: OnceLock<Instant>,
    /// 怎么离开的；没填就走了的是连接任务自己出了错。
    /// How they left; still unset when the connection task itself failed.
    pub(crate) parting: Option<(LeaveReason, Option<String>)>,
}

impl PlayerSession {
    /// 把玩家加入玩家表。`profile` 是正版验证或者代理转发的结果，离线模式下由玩家名现编。
    ///
    /// 同名玩家在线时和官方一样踢掉旧连接，等它离开之后再进入。断网时旧连接要等心跳超时才会结束，
    /// 这段时间拒绝重连的话玩家就进不来了。这里没有自己的时限，调用方的 `pre_play_timeout` 兜底。
    /// `admitted`：插件看过原版的结论还是放行，人数上限也不再算。
    /// `admitted`: a plugin let the player in despite the vanilla verdict, player limit included.
    pub(crate) async fn join(
        shared: &Arc<Shared>,
        profile: Profile,
        admitted: bool,
    ) -> Result<Self, JoinRefusal> {
        let Profile {
            uuid,
            name,
            properties,
        } = profile;
        // 名单每次变更都会发布新快照，`/op`、`/deop` 和文件重载都即时生效。
        let bypasses_player_limit = shared
            .admin
            .read()
            .expect("管理名单的锁不应该中毒")
            .bypasses_player_limit(uuid)
            || admitted;
        let player = OnlinePlayer {
            info: PlayerInfo {
                name: name.clone(),
                uuid: uuid.to_string(),
            },
            signals: SessionSignals::default(),
            bypasses_player_limit,
            joined: None,
            allows_listing: false,
        };
        loop {
            match shared.add_player(uuid, &player) {
                Ok(()) => break,
                Err(AddPlayerError::Full) => return Err(JoinRefusal::ServerFull),
                Err(AddPlayerError::Duplicate(old)) => {
                    old.kick.cancel();
                    old.gone.cancelled().await;
                }
            }
        }

        Ok(Self {
            shared: Arc::clone(shared),
            signals: player.signals(),
            name,
            uuid,
            properties,
            transferred: false,
            admitted,
            origin: Default::default(),
            entity_id: NEXT_ENTITY_ID.fetch_add(1, Ordering::Relaxed),
            online_at_login: shared.online_count().saturating_sub(1),
            entered: false,
            inside_since: OnceLock::new(),
            parting: None,
        })
    }

    /// 真的进了世界；`first` 是头一回来。再调一次没有作用。
    /// Really in the world now, for the `first` time ever or not. Calling it again does nothing.
    pub(crate) fn enter_world(&self, first: bool) {
        if self.inside_since.set(Instant::now()).is_ok() {
            self.shared.publish(ServerEvent::PlayerJoined(self.info()));
            self.shared.journal.joined(self.uuid, &self.name, first);
        }
    }

    /// 进过世界没有。 / Whether they got into the world.
    pub(crate) fn was_inside(&self) -> bool {
        self.inside_since.get().is_some()
    }

    fn info(&self) -> PlayerInfo {
        PlayerInfo {
            name: self.name.clone(),
            uuid: self.uuid.to_string(),
        }
    }

    /// 同名玩家登录时完成，这个连接要让位。
    pub(crate) fn kicked(&self) -> WaitForCancellationFuture<'_> {
        self.signals.kick.cancelled()
    }
}

impl Drop for PlayerSession {
    fn drop(&mut self) {
        if self.shared.remove_player(self.uuid).is_some() {
            if let Some(since) = self.inside_since.get() {
                let (reason, detail) = self.parting.take().unwrap_or((LeaveReason::Error, None));
                self.shared.publish(ServerEvent::PlayerLeft(self.info()));
                self.shared
                    .journal
                    .left(self.uuid, &self.name, since.elapsed(), reason, detail);
            } else {
                self.shared.publish(ServerEvent::LoginEnded(self.info()));
            }
            if self.entered {
                info!("{} left the game", self.name);
            }
        }
        self.signals.gone.cancel();
    }
}
