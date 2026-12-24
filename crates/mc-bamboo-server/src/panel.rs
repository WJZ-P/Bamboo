//! 界面直接问、直接改正在运行的世界：同一个进程里走，不经过管理端口，也不拼命令。
//!
//! 每个请求等世界线程做完再回来；岛卡住时会等很久，调用方自己加时限。世界停了返回 [`Stopped`]。
//!
//! The admin UI asks and changes the running world directly, within the process, with neither the
//! management port nor command strings.
//!
//! Each request returns once the world thread has done it. A stuck island makes that long, so
//! callers add a time limit. [`Stopped`] means the world is gone.

pub use crate::roster::{MAX_REASON, reason, until};
pub use mc_bamboo_data::gamerules::{GameRuleDef, GameRuleKind, RULES};
pub use mc_bamboo_game::{
    Difficulty,
    management::{
        SettingValue,
        panel::*,
        roster::{Changed as RosterChanged, Rosters},
    },
    server_properties::{difficulty_name, game_mode_name},
};
use std::path::{Path, PathBuf};

use mc_bamboo_game::{
    Inbound,
    admin::NameAndId,
    management::{
        carried::Carried,
        panel,
        roster::{Change, Changed, Refusal, Subject},
    },
};
use tokio::sync::{oneshot, watch};
pub use uuid::Uuid;

use crate::{
    RosterChange, RosterError, ServerHandle, config::ForwardingMode, server::SettingsInUse,
};

/// 世界已经停了，没人回答。 / The world has stopped and nobody answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped;

/// 世界文件夹有多大、它所在的磁盘还剩多少，单位字节。要把每个文件都看一眼，别在请求里等。
///
/// How big a world folder is and how much room its disk has left, in bytes. It looks at every
/// file, so do not make a request wait for it.
pub fn world_size(root: &Path) -> Option<(u64, u64)> {
    fn size(directory: &Path) -> u64 {
        // 正在存盘，文件随时会换掉；看不到的不算。
        // Files come and go while saving; what cannot be seen does not count.
        let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
        entries
            .map(|entry| match entry.metadata() {
                Ok(meta) if meta.is_dir() => size(&entry.path()),
                Ok(meta) => meta.len(),
                Err(_) => 0,
            })
            .sum()
    }
    let free = mc_bamboo_storage::chunk_io::available_space(root)?;
    Some((size(root), free))
}

impl ServerHandle {
    async fn ask<T: Send + 'static>(
        &self,
        message: impl FnOnce(Box<dyn FnOnce(T) + Send>) -> Inbound,
    ) -> Result<T, Stopped> {
        let (send, answer) = oneshot::channel();
        let message = message(Box::new(move |value| {
            let _ = send.send(value);
        }));
        self.shared.inbox.send(message).map_err(|_| Stopped)?;
        answer.await.map_err(|_| Stopped)
    }

    /// 世界存在哪个文件夹；测试用的内存世界没有。
    /// The folder the world is saved in; an in-memory test world has none.
    pub fn world_directory(&self) -> Option<&PathBuf> {
        self.shared.config.world_dir.as_ref()
    }

    /// 世界现在什么样。不等岛，世界线程在下一刻开头当场答。
    /// What the world is like now, answered at the start of the next tick without waiting for
    /// islands.
    pub async fn look(&self) -> Result<View, Stopped> {
        self.ask(panel::look).await
    }

    /// 全部游戏规则的值，顺序和 `mc_bamboo_data::gamerules::RULES` 一样。
    /// Every game rule's value, in the order of `mc_bamboo_data::gamerules::RULES`.
    pub async fn game_rules(&self) -> Result<Vec<SettingValue>, Stopped> {
        self.ask(panel::rules).await
    }

    /// 改世界的一项。 / Change one thing about the world.
    pub async fn change_world(&self, change: WorldChange) -> Result<WorldChanged, Stopped> {
        self.ask(|reply| panel::change_world(change, reply)).await
    }

    /// 对大家或者几个人说一句，返回几个人收到。
    /// Say something to everyone or to some, and return how many got it.
    pub async fn say(
        &self,
        text: String,
        place: SayPlace,
        to: Option<Vec<Uuid>>,
    ) -> Result<usize, Stopped> {
        self.ask(|reply| panel::say(text, place, to, reply)).await
    }

    /// 对几个在线的人做一件事。`done` 在世界线程上、被踢被封的人断开之前叫，给大事记用，不能等。
    /// One action on players online. `done` is for the timeline: it runs on the world thread before
    /// anyone kicked or banned is disconnected, and must not wait.
    pub async fn player_action(
        &self,
        to: Vec<Uuid>,
        action: PlayerAction,
        done: impl FnOnce(&Outcome) + Send + 'static,
    ) -> Result<Outcome, Stopped> {
        self.ask(|reply| {
            panel::player_action(to, action, move |outcome| {
                done(&outcome);
                reply(outcome);
            })
        })
        .await
    }

    /// 抄一份一个人身上和末影箱里的东西。只等他自己的岛，别的岛照跑；不在线时 `player` 是空的。
    /// 说成给人看的样子用 [`crate::known_players::PlayerInventory`]。
    /// Copy what a player carries and keeps in the ender chest. It waits for that player's island
    /// only, with the others running on, and `player` is `None` when they are offline. For a form
    /// people can read see [`crate::known_players::PlayerInventory`].
    pub async fn carried(&self, uuid: Uuid) -> Result<Carried, Stopped> {
        self.ask(|reply| panel::carried(uuid, reply)).await
    }

    /// 存盘，真的落盘了再返回。 / Save and return once it is on disk.
    pub async fn save_world(&self) -> Result<SaveEnd, Stopped> {
        self.ask(panel::save).await
    }

    /// 改几项开着服就能用上的设置，返回用上了哪几项、现在是多少。名字是管理协议 `serversettings/` 后面那段。
    /// Set several settings a running server can take up and return which ones it did and what they
    /// are now. Names are what follows `serversettings/` in the management protocol.
    pub async fn apply_settings(
        &self,
        values: Vec<(&'static str, SettingValue)>,
    ) -> Result<Vec<(&'static str, SettingValue)>, Stopped> {
        self.ask(|reply| panel::apply_settings(values, reply)).await
    }

    /// 开服以后改过、已经在用的 `server.properties` 项：界面、管理协议和命令改的都算。能等它变。
    /// The `server.properties` entries changed and taken up since the start, whether by the UI, the
    /// management protocol or a command. Changes can be awaited.
    pub fn settings_in_use(&self) -> watch::Receiver<SettingsInUse> {
        self.shared.in_use.subscribe()
    }

    /// 四份管理名单（管理员、封禁、白名单、IP 封禁）现在的内容；给了 `change` 就先改这一条。
    /// 由世界线程执行，和 `/op`、`/ban` 改的是同一份，存盘也走同一条路；没见过
    /// 的正版名字先在这里查好，世界线程不等网络。
    ///
    /// The four admin lists as they are now, after applying `change` if there is one. The world thread does it on the lists `/op` and `/ban` use, and they
    /// are saved the same way. An unknown name is looked up out here first, so the world thread
    /// does not wait for the network.
    ///
    /// `done` 在真的改了的时候叫一次，时机和 [`Self::player_action`] 的一样。
    /// `done` is called once if something really changed, at the same moment as that of
    /// [`Self::player_action`].
    pub async fn rosters(
        &self,
        change: Option<RosterChange>,
        done: impl Fn(&Changed) + Clone + Send + 'static,
    ) -> Result<Rosters, RosterError> {
        let proxied = self.shared.config.forwarding != ForwardingMode::Off;
        let change = change.map(|change| change.check(proxied)).transpose()?;
        let answer = self.roster(change.clone(), done.clone()).await?;
        let refusal = match answer {
            Ok(answer) => return Ok(answer),
            Err(refusal) => refusal,
        };
        let name = match &change {
            Some(Change::Add {
                who: Subject::Name { name, .. },
                ..
            }) => name.clone(),
            _ => String::new(),
        };
        if refusal == Refusal::AskMojang
            && let Some(profiles) = &self.shared.services
            && let Some((uuid, name)) = profiles.find(&name).await
            && let Some(Change::Add {
                list,
                reason,
                until_ms,
                ..
            }) = change
        {
            let who = Subject::Found(NameAndId { uuid, name });
            let change = Change::Add {
                list,
                who,
                reason,
                until_ms,
            };
            let answer = self.roster(Some(change), done).await?;
            return answer.map_err(|refusal| RosterError::of(refusal, String::new()));
        }
        Err(RosterError::of(refusal, name))
    }

    async fn roster(
        &self,
        change: Option<Change>,
        done: impl Fn(&Changed) + Send + 'static,
    ) -> Result<Result<Rosters, Refusal>, RosterError> {
        self.ask(|reply| {
            panel::rosters(change, move |answer| {
                reply(answer.map(|(rosters, changed)| {
                    if let Some(changed) = &changed {
                        done(changed);
                    }
                    rosters
                }));
            })
        })
        .await
        .map_err(|Stopped| RosterError::Stopped)
    }
}
