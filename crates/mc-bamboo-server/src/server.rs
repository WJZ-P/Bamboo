//! 监听端口、接受连接，并管理服务端的生命周期。

use std::{
    any::Any,
    collections::{HashMap, HashSet},
    future::Future,
    io,
    net::SocketAddr,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, OnceLock, PoisonError, RwLock,
        mpsc::{self, Receiver},
    },
    thread,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use mc_bamboo_auth::{ProfileKeySchedule, ProfileLookup, ServerKeyPair, Timeouts};
use mc_bamboo_data::{registries, world_registries};
use mc_bamboo_game::{
    Inbound, InboundReceiver, InboundSender, ServiceProfileKeys, World, WorldConfig, WorldStop,
    admin::{AdminInit, AdminMessage, AdminSnapshot, LoginRefusal, WhitelistReload},
    management::NetworkSettings,
};
use mc_bamboo_protocol::{
    GAME_VERSION, PROTOCOL_VERSION,
    compression::{self, CompressionError},
    frame::{FrameError, append_frame},
    packet::{
        configuration::{
            Brand, CodeOfConduct, FinishConfiguration, ResourcePackPush, SelectKnownPacks,
            ServerLink, ServerLinks, UpdateEnabledFeatures,
        },
        status::StatusResponse,
    },
};
use rand::{Rng, seq::SliceRandom};
use serde_json::json;
#[cfg(test)]
use tokio::time::timeout;
use tokio::{
    net::TcpListener,
    sync::{Semaphore, broadcast, watch},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tracing::{error, warn};
use uuid::Uuid;

use crate::{
    config::{ForwardingMode, ServerConfig},
    connection,
    event::{PlayerInfo, ServerEvent},
    journal::Journal,
    lists::ListDirectory,
    players::{AddPlayerError, OnlinePlayer},
    timeline::{Timeline, Who},
};

#[cfg(target_os = "macos")]
mod process_policy;

const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(100);
const EVENT_BUFFER_LEN: usize = 256;
const SERVER_BRAND: &str = "Bamboo";
const WORLD_THREAD_NAME: &str = "bamboo-world";
/// 关服等待期间每隔这么久打一条「还在保存」的日志，照官方 `stopServer` 的进度提示。
/// How often to log "still saving" while waiting for the world thread.
#[cfg(not(test))]
const WORLD_SAVE_LOG_INTERVAL: Duration = Duration::from_secs(5);
/// 测试构建的关服等待上限：正常时一个 tick 就结束，卡死时不能让测试挂住。
/// 带存档的集成测试用 [`Server::set_world_stop_timeout`] 放宽，等存完。
/// Test-build cap so a stuck world thread cannot hang a test; save integration
/// tests widen it with `Server::set_world_stop_timeout` to wait for the save.
#[cfg(test)]
const WORLD_STOP_TIMEOUT: Duration = Duration::from_millis(200);

/// 对所有客户端都一样的响应，启动时编码一次，之后直接发送。
#[derive(Clone)]
pub(crate) struct PreEncodedResponses {
    /// 配置阶段开头的几个包。
    pub(crate) configuration_start: Vec<u8>,
    compressed_confirmed: OnceLock<Vec<u8>>,
    compressed_full: OnceLock<Vec<u8>>,
    /// 每种语言的行为准则帧（语言小写），按读到的顺序；空表示没有这一步。
    ///
    /// The code of conduct frame per language (lowercase), in reading order; empty means
    /// there is no such step.
    code_of_conduct: Vec<(String, Vec<u8>)>,
    /// 世界标签（和行为准则）之后发送的资源包推送或结束配置通知。
    /// Resource pack push or finish notice following the world's tags (and the code of
    /// conduct).
    pub(crate) after_tags: Vec<u8>,
    /// 单独的结束配置通知，资源包回应之后发。
    ///
    /// The finish notice on its own, sent after the resource pack answer.
    pub(crate) finish_configuration: Vec<u8>,
}

impl PreEncodedResponses {
    /// 官方 `ServerConfigurationPacketListenerImpl.startConfiguration` 的顺序：品牌、服务器链接
    /// （有的话）、启用的特性，然后 `SynchronizeRegistriesTask` 问已知数据包；客户端回答后
    /// 发注册表和标签，再是可选的 `ServerResourcePackConfigurationTask`，最后
    /// `JoinWorldTask` 结束配置。
    ///
    /// The order of vanilla `ServerConfigurationPacketListenerImpl.startConfiguration`:
    /// brand, server links (when any), enabled features, then `SynchronizeRegistriesTask`
    /// asks for known packs; after the answer come registries and tags, then the
    /// optional `ServerResourcePackConfigurationTask`, and `JoinWorldTask` finishes.
    fn new(config: &ServerConfig) -> Result<Self, FrameError> {
        let mut configuration_start = Vec::new();
        append_frame(&mut configuration_start, &Brand { name: SERVER_BRAND })?;
        if let Some(link) = &config.bug_report_link {
            // `ServerLinks.KnownLinkType.BUG_REPORT` 的 ID 是 0。
            // The id of `ServerLinks.KnownLinkType.BUG_REPORT` is 0.
            append_frame(
                &mut configuration_start,
                &ServerLinks {
                    links: &[ServerLink {
                        known_type: 0,
                        url: link,
                    }],
                },
            )?;
        }
        append_frame(
            &mut configuration_start,
            &UpdateEnabledFeatures {
                features: registries::ENABLED_FEATURES,
            },
        )?;
        append_frame(
            &mut configuration_start,
            &SelectKnownPacks {
                packs: registries::KNOWN_PACKS,
            },
        )?;

        let mut finish_configuration = Vec::new();
        append_frame(&mut finish_configuration, &FinishConfiguration)?;
        let mut after_tags = Vec::new();
        match &config.resource_pack {
            Some(pack) => append_frame(
                &mut after_tags,
                &ResourcePackPush {
                    id: pack.id,
                    url: &pack.url,
                    hash: &pack.hash,
                    required: pack.required,
                    prompt: pack.prompt.as_ref(),
                },
            )?,
            None => after_tags.extend_from_slice(&finish_configuration),
        }

        let code_of_conduct = config
            .code_of_conduct
            .iter()
            .map(|(language, text)| {
                let mut frame = Vec::new();
                append_frame(&mut frame, &CodeOfConduct { text })?;
                Ok((language.clone(), frame))
            })
            .collect::<Result<_, FrameError>>()?;

        Ok(Self {
            configuration_start,
            compressed_confirmed: OnceLock::new(),
            compressed_full: OnceLock::new(),
            code_of_conduct,
            after_tags,
            finish_configuration,
        })
    }

    /// 官方 `ServerCodeOfConductConfigurationTask` 的文本：先按客户端语言（转小写）找，
    /// 没有就 `en_us`，再没有就第一份。没开行为准则时是 `None`。
    ///
    /// The text of vanilla `ServerCodeOfConductConfigurationTask`: the client's language
    /// (lowercased) first, then `en_us`, then the first one. `None` without a code of conduct.
    pub(crate) fn code_of_conduct(&self, language: &str) -> Option<&[u8]> {
        let find = |wanted: &str| {
            self.code_of_conduct
                .iter()
                .find(|(language, _)| language == wanted)
        };
        find(&language.to_lowercase())
            .or_else(|| find("en_us"))
            .or_else(|| self.code_of_conduct.first())
            .map(|(_, frame)| frame.as_slice())
    }

    /// 全服连接协商同一个压缩阈值。首次请求才压缩对应的注册表帧。
    /// All connections negotiate the server threshold. Compress each registry reply on first use.
    pub(crate) fn core_registry_reply(
        &self,
        confirmed: bool,
        threshold: Option<i32>,
    ) -> Result<&[u8], CompressionError> {
        let (frames, cache) = if confirmed {
            (world_registries::CORE_CONFIRMED, &self.compressed_confirmed)
        } else {
            (world_registries::CORE_FULL, &self.compressed_full)
        };
        let Some(threshold) = threshold else {
            return Ok(frames);
        };
        if let Some(bytes) = cache.get() {
            return Ok(bytes);
        }
        let bytes = compression::encode_frames(frames, threshold)?;
        Ok(cache.get_or_init(|| bytes))
    }
}

/// 官方 `MinecraftServer.STATUS_EXPIRE_TIME_NANOS`：服务器列表响应（含随机的玩家样本）
/// 最多用 5 秒就重建。
///
/// Vanilla `MinecraftServer.STATUS_EXPIRE_TIME_NANOS`: the server list response (with
/// its random player sample) is rebuilt after at most 5 seconds.
const STATUS_EXPIRY: Duration = Duration::from_secs(5);
/// 官方 `buildPlayerStatus` 的样本上限。
///
/// The sample cap of vanilla `buildPlayerStatus`.
const STATUS_SAMPLE_LIMIT: usize = 12;
/// 官方 `MinecraftServer.ANONYMOUS_PLAYER_PROFILE` 的名字，UUID 是全零。
///
/// The name of vanilla `MinecraftServer.ANONYMOUS_PLAYER_PROFILE`; the UUID is nil.
const ANONYMOUS_PLAYER_NAME: &str = "Anonymous Player";

/// 服务器列表响应的缓存和它建好的时刻。
///
/// The cached server list response and when it was built.
struct StatusCache {
    frame: Arc<[u8]>,
    built: Option<std::time::Instant>,
}

/// 官方 `buildPlayerStatus`：`hide-online-players` 时没有样本；否则按进服顺序随机取一段
/// 至多 12 名玩家，不许列出的换成匿名玩家，再打乱。
///
/// Vanilla `buildPlayerStatus`: no sample with `hide-online-players`; otherwise a random
/// run of at most 12 players in join order, those that disallow listing replaced by the
/// anonymous player, then shuffled.
fn status_sample(
    players: &HashMap<Uuid, OnlinePlayer>,
    unlisted: &HashSet<Uuid>,
    hide: bool,
) -> (usize, Vec<(String, Uuid)>) {
    let playing = players.iter().filter(|(uuid, player)| {
        player.joined.is_some() && (unlisted.is_empty() || !unlisted.contains(*uuid))
    });
    if hide {
        return (playing.count(), Vec::new());
    }
    let mut joined: Vec<_> = playing.collect();
    let online = joined.len();
    let size = online.min(STATUS_SAMPLE_LIMIT);
    let mut rng = rand::thread_rng();
    let offset = rng.gen_range(0..=online - size);
    // 两次划分就能取出按进服顺序相邻的一段，无需给全服排序。
    // Partition twice to select a consecutive run without sorting the whole roster.
    if offset > 0 {
        joined.select_nth_unstable_by_key(offset, |(_, player)| player.joined);
    }
    let remaining = &mut joined[offset..];
    if size < remaining.len() {
        remaining.select_nth_unstable_by_key(size, |(_, player)| player.joined);
    }
    let mut sample: Vec<_> = remaining[..size]
        .iter()
        .map(|(uuid, player)| {
            if player.allows_listing {
                (player.info.name.clone(), **uuid)
            } else {
                (ANONYMOUS_PLAYER_NAME.to_owned(), Uuid::nil())
            }
        })
        .collect();
    sample.shuffle(&mut rng);
    (online, sample)
}

/// 官方 `MinecraftServer.loadStatusIcon`：服务器目录的 `server-icon.png`，没有时用世界目录的
/// `icon.png`。必须是 64x64 的 PNG，否则记错误、不用图标。
///
/// Vanilla `MinecraftServer.loadStatusIcon`: `server-icon.png` in the server directory,
/// else `icon.png` in the world directory. It must be a 64x64 PNG; otherwise the error is
/// logged and there is no icon.
fn load_server_icon(config: &ServerConfig) -> Option<Arc<[u8]>> {
    let server_icon = config.list_directory.join("server-icon.png");
    let path = if server_icon.is_file() {
        server_icon
    } else {
        let world_icon = config.world_dir.as_ref()?.join("icon.png");
        if !world_icon.is_file() {
            return None;
        }
        world_icon
    };
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            error!(%error, path = %path.display(), "Couldn't load server icon");
            return None;
        }
    };
    match png_size(&bytes) {
        Some((64, 64)) => Some(bytes.into()),
        Some((width, height)) => {
            error!(
                "Couldn't load server icon {}: it is {width}x{height} pixels but must be exactly 64x64. Resize it and restart; until then the server list shows no icon",
                path.display()
            );
            None
        }
        None => {
            error!(
                "Couldn't load server icon {}: it is not a PNG image. Renaming a JPG or WebP to .png is not enough: export it as PNG at 64x64 pixels and restart",
                path.display()
            );
            None
        }
    }
}

/// 官方 `PngInfo.fromBytes` 的检查：PNG 签名、长度 13 的 `IHDR`、合法的位深和颜色类型。
/// 返回宽和高。
///
/// The checks of vanilla `PngInfo.fromBytes`: the PNG signature, a 13-byte `IHDR`, a
/// valid bit depth and colour type. Returns the width and height.
pub(crate) fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let int = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    if bytes.get(..8)? != SIGNATURE || int(8)? != 13 || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let (width, height) = (int(16)?, int(20)?);
    let bit_depth = *bytes.get(24)?;
    let colour_type = *bytes.get(25)?;
    let valid = width > 0
        && height > 0
        && matches!(bit_depth, 1 | 2 | 4 | 8 | 16)
        && matches!(colour_type, 0 | 2 | 3 | 4 | 6);
    valid.then_some((width, height))
}

/// 编码服务器列表的响应（官方 `buildServerStatus`）。
///
/// Encode the server list response (vanilla `buildServerStatus`).
fn encode_status(
    max_players: u32,
    motd: &str,
    online: usize,
    sample: &[(String, Uuid)],
    enforces_secure_chat: bool,
    favicon: Option<&str>,
) -> Result<Arc<[u8]>, FrameError> {
    let mut players = json!({ "max": max_players, "online": online });
    // `lenientOptionalFieldOf("sample", List.of())`：空样本不写。
    // `lenientOptionalFieldOf("sample", List.of())`: an empty sample is omitted.
    if !sample.is_empty() {
        players["sample"] = sample
            .iter()
            .map(|(name, id)| json!({ "id": id.to_string(), "name": name }))
            .collect();
    }
    let mut status = json!({
        "version": { "name": format!("Bamboo {GAME_VERSION}"), "protocol": PROTOCOL_VERSION },
        "players": players,
        "description": { "text": motd },
        "enforcesSecureChat": enforces_secure_chat,
    });
    if let Some(favicon) = favicon {
        status["favicon"] = favicon.into();
    }
    let status_json = status.to_string();

    let mut frame = Vec::new();
    append_frame(&mut frame, &StatusResponse { json: &status_json })?;
    Ok(frame.into())
}

/// 所有连接共享的状态。
pub(crate) struct Shared {
    pub(crate) management: Option<Arc<crate::management::Hub>>,
    pub(crate) network_plugins: OnceLock<crate::network_plugins::NetworkPlugins>,
    unlisted: RwLock<HashSet<Uuid>>,
    pub(crate) configuration_ready: OnceLock<CancellationToken>,
    /// 世界没能打开的原因，见 [`ServerHandle::world_failure`]。
    /// Why the world did not open, see [`ServerHandle::world_failure`].
    world_failure: Arc<OnceLock<String>>,
    pub(crate) rate_registrations: Option<crate::rate::Registrations>,
    pub(crate) report_limit: Arc<connection::ReportLimit>,
    /// 大事记和运行标记。 / The timeline and the run marker.
    pub(crate) journal: Arc<Journal>,
    /// 这次运行的在线备份；世界不在服务器目录里时没有。
    /// Online backups of this run; none when the world lies outside the server directory.
    pub(crate) backups: OnceLock<Arc<crate::backup::online::Online>>,
    pub(crate) config: ServerConfig,
    /// 服务器列表和登录现在用的几项设置，运行中能改；名单写盘线程换。
    /// The settings the server list and logins use now. They can change at run time; the list
    /// writer swaps them.
    network: RwLock<NetworkSettings>,
    /// 开服以后改过、已经在用的 `server.properties` 项。
    /// The `server.properties` entries changed and taken up since the start.
    pub(crate) in_use: watch::Sender<SettingsInUse>,
    pub(crate) responses: PreEncodedResponses,
    /// 世界线程发布出来的管理名单快照，登录准入只读这一份。
    pub(crate) admin: RwLock<Arc<AdminSnapshot>>,
    /// 四份名单文件所在的目录。
    pub(crate) lists: ListDirectory,
    /// 每次服务端启动时生成的会话 ID。
    pub(crate) session_id: Uuid,
    /// 这次启动的 RSA 密钥对，只有开了正版验证才有。官方不管开不开都生成，
    /// 但是关掉的时候它一次也用不上，生成 1024 位的钥匙又要花掉启动时间。
    pub(crate) keypair: Option<ServerKeyPair>,
    /// Mojang 用来签玩家公钥的钥匙。连接任务写，世界线程只读。
    ///
    /// The keys Mojang uses to sign player public keys. Connection tasks write them.
    /// The world thread only reads.
    pub(crate) profile_keys: Arc<ServiceProfileKeys>,
    /// 正版模式的登录、证书和名字查询共用一份服务地址。
    /// Shared online service endpoints.
    pub(crate) services: Option<Arc<ProfileLookup>>,
    /// 第一次取钥（成功或失败）结束时变成 `true`。登录在这之前等着。
    ///
    /// Becomes `true` when the first key fetch finishes, successfully or not.
    /// Login waits until then.
    keys_ready: watch::Sender<bool>,
    /// 发给世界线程的消息。世界线程结束后发送会失败。
    pub(crate) inbox: InboundSender,
    status: RwLock<StatusCache>,
    /// 官方 `loadStatusIcon` 读到的图标（PNG 原始字节）和它的 `favicon` 文本。
    ///
    /// The icon read by vanilla `loadStatusIcon` (raw PNG bytes) and its `favicon` text.
    pub(crate) server_icon: Option<Arc<[u8]>>,
    favicon: Option<String>,
    players: Mutex<HashMap<Uuid, OnlinePlayer>>,
    events: broadcast::Sender<ServerEvent>,
    tick_metrics: OnceLock<Arc<crate::tick_metrics::Latest>>,
    lag: crate::lag::Latest,
    live: crate::live::Live,
    /// 第二次 Ctrl+C / 桌面端再按一次停止时取消：强制退出，不等存盘。
    /// Cancelled by a second Ctrl+C / a second desktop stop press: force quit.
    pub(crate) force_stop: CancellationToken,
    /// 启动时发现的插件；`plugins/` 里没有包时为 `None`。
    /// Plugins found at startup; `None` when `plugins/` holds no package.
    plugins: Option<mc_bamboo_plugin::Report>,
    /// 这次运行接受开发重启命令（装了插件，嵌入方能重启）。
    /// This run accepts the dev restart command (plugins loaded, the embedder can restart).
    dev_restart: std::sync::atomic::AtomicBool,
}

impl Shared {
    pub(crate) fn current<T>(&self, read: impl FnOnce(&NetworkSettings) -> T) -> T {
        read(&self.network.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// 换上新的，返回原来的。 / Swap in new ones and return the old.
    fn take_up(&self, settings: NetworkSettings) -> NetworkSettings {
        let mut network = self.network.write().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut network, settings)
    }

    fn note_in_use(&self, key: &'static str, value: String) {
        self.in_use.send_if_modified(|settings| {
            let changed = settings.get(key) != Some(&value);
            if changed {
                Arc::make_mut(settings).insert(key, value);
            }
            changed
        });
    }

    pub(crate) fn invalidate_status(&self) {
        self.status.write().expect("状态缓存的锁不应该中毒").built = None;
    }

    /// 当前的服务器列表响应。用了 5 秒的重建一次，玩家样本跟着换（官方每 5 秒重建）。
    ///
    /// The current server list response, rebuilt once it is 5 seconds old so the player
    /// sample changes (vanilla rebuilds it every 5 seconds).
    pub(crate) fn status_frame(&self) -> Arc<[u8]> {
        let cached = || {
            let status = self.status.read().expect("状态缓存的锁不应该中毒");
            status
                .built
                .filter(|time| time.elapsed() < STATUS_EXPIRY)
                .map(|_| Arc::clone(&status.frame))
        };
        if let Some(frame) = cached() {
            return frame;
        }
        let players = self.players.lock().expect("玩家表的锁不应该中毒");
        // 一批状态请求同时遇到过期帧时，只让第一个重新抽样。
        // Only the first concurrent request to see an expired frame resamples the roster.
        if let Some(frame) = cached() {
            return frame;
        }
        self.refresh_status(&players);
        let status = self.status.read().expect("状态缓存的锁不应该中毒");
        Arc::clone(&status.frame)
    }

    pub(crate) fn query_count(&self) -> usize {
        let players = self.players.lock().expect("玩家表锁不应中毒");
        let unlisted = self.unlisted.read().expect("隐身名单的锁不应该中毒");
        let seen =
            |(uuid, p): &(&Uuid, &OnlinePlayer)| p.joined.is_some() && !unlisted.contains(*uuid);
        players.iter().filter(seen).count()
    }

    pub(crate) fn query_names(&self) -> Vec<String> {
        let players = self.players.lock().expect("玩家表锁不应中毒");
        let unlisted = self.unlisted.read().expect("隐身名单的锁不应该中毒");
        let mut names: Vec<_> = players
            .iter()
            .filter(|(uuid, _)| !unlisted.contains(*uuid))
            .filter_map(|(_, p)| Some((p.joined?, p.info.name.clone())))
            .collect();
        drop(unlisted);
        drop(players);
        names.sort_unstable_by_key(|p| p.0);
        names.into_iter().map(|p| p.1).collect()
    }

    /// 调用方要拿着玩家表的锁。否则两条连接同时进出时，先算出的人数可能最后才写进缓存，
    /// 服务器列表就会一直显示错的人数，直到下一次有人进出。
    fn refresh_status(&self, players: &HashMap<Uuid, OnlinePlayer>) {
        let enforced = enforces_secure_chat(&self.config, &self.profile_keys);
        let (online, sample) = status_sample(
            players,
            &self.unlisted.read().expect("隐身名单的锁不应该中毒"),
            self.current(|c| c.hide_players),
        );
        match self.current(|config| {
            encode_status(
                config.max_players.max(0) as u32,
                &config.motd,
                online,
                &sample,
                enforced,
                self.favicon.as_deref(),
            )
        }) {
            Ok(frame) => {
                *self.status.write().expect("状态缓存的锁不应该中毒") = StatusCache {
                    frame,
                    built: Some(std::time::Instant::now()),
                };
            }
            Err(error) => warn!(%error, "failed to refresh the server status"),
        }
    }

    /// 插件把这些人从名单里隐掉了：服务器列表和查询协议里也没有他们。
    /// Plugins hide these players from lists: the server list and the query protocol omit them too.
    pub(crate) fn set_unlisted(&self, unlisted: HashSet<Uuid>) {
        *self.unlisted.write().expect("隐身名单的锁不应该中毒") = unlisted;
        self.invalidate_status();
    }

    /// 配置结束后才出现在服务器列表里，后续客户端设置也从这里更新。
    /// List players once they finish configuration and track subsequent listing preferences.
    pub(crate) fn set_player_listing(&self, uuid: Uuid, allows_listing: bool) {
        let mut players = self.players.lock().expect("玩家表的锁不应该中毒");
        if let Some(player) = players.get_mut(&uuid)
            && (player.joined.is_none() || player.allows_listing != allows_listing)
        {
            static NEXT_JOIN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            player.joined.get_or_insert_with(|| {
                NEXT_JOIN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            });
            player.allows_listing = allows_listing;
            self.status.write().expect("状态缓存的锁不应该中毒").built = None;
        }
    }

    /// 满员判断要和官方 `PlayerList.canPlayerLogin` 一样放在封禁、白名单、IP 封禁之后，
    /// 所以先由 [`Self::login_refusal`] 检查前三项，这里只做带锁的原子人数判断。
    pub(crate) fn add_player(
        &self,
        uuid: Uuid,
        player: &OnlinePlayer,
    ) -> Result<(), AddPlayerError> {
        let mut players = self.players.lock().expect("玩家表的锁不应该中毒");
        if let Some(existing) = players.get(&uuid) {
            return Err(AddPlayerError::Duplicate(existing.signals()));
        }
        if players.len() >= self.current(|c| c.max_players).max(0) as usize
            && !player.bypasses_player_limit
        {
            return Err(AddPlayerError::Full);
        }
        players.insert(uuid, player.clone());
        Ok(())
    }

    /// 登录准入前三项：玩家封禁、白名单、IP 封禁。读世界线程发布的只读快照。
    pub(crate) fn login_refusal(&self, uuid: Uuid, ip: &str) -> Option<LoginRefusal> {
        let snapshot = self.admin.read().expect("管理名单的锁不应该中毒");
        snapshot.login_refusal(uuid, ip, mc_bamboo_game::admin::now_millis())
    }

    /// 现在满员，他也不能绕过上限。同名的旧连接会让位，不算满。
    /// The server is full and this player cannot pass the limit; an old connection of the same
    /// player would make room and does not count.
    pub(crate) fn full_for(&self, uuid: Uuid) -> Option<LoginRefusal> {
        let players = self.players.lock().expect("玩家表的锁不应该中毒");
        let full = players.len() >= self.current(|c| c.max_players) as usize
            && !players.contains_key(&uuid);
        drop(players);
        let admin = self.admin.read().expect("管理名单的锁不应该中毒");
        (full && !admin.bypasses_player_limit(uuid)).then_some(LoginRefusal::ServerFull)
    }

    /// 当前玩家表的人数，供世界线程按权威名单复查满员。
    pub(crate) fn online_count(&self) -> usize {
        self.players.lock().expect("玩家表的锁不应该中毒").len()
    }

    pub(crate) fn remove_player(&self, uuid: Uuid) -> Option<OnlinePlayer> {
        let mut players = self.players.lock().expect("玩家表的锁不应该中毒");
        let removed = players.remove(&uuid);
        if removed
            .as_ref()
            .is_some_and(|player| player.joined.is_some())
        {
            self.status.write().expect("状态缓存的锁不应该中毒").built = None;
        }
        removed
    }

    pub(crate) fn publish(&self, event: ServerEvent) {
        // 没有订阅者时发送会失败，这是正常情况。
        let _ = self.events.send(event);
    }
}

/// 开服以后改过、已经在用的 `server.properties` 项和它们的值。
/// The `server.properties` entries changed and taken up since the start, with their values.
pub type SettingsInUse = Arc<std::collections::BTreeMap<&'static str, String>>;

/// 从外部观察运行中服务端的句柄，可以随意克隆。
#[derive(Clone)]
pub struct ServerHandle {
    pub(crate) shared: Arc<Shared>,
}

impl ServerHandle {
    /// Last completed master-tick window, or None before observation starts.
    pub fn tick_metrics(&self) -> Option<crate::TickMetrics> {
        self.shared.tick_metrics.get()?.snapshot()
    }

    /// 现在卡不卡、为什么；世界开始推进约半分钟后才有。
    /// Whether the server lags and why; available about half a minute into ticking.
    pub fn lag_report(&self) -> Option<Arc<crate::LagReport>> {
        self.shared.lag.snapshot()
    }

    /// 谁在线、各人在哪、各个岛忙不忙，给管理界面看。名单是世界里的：还在登录、读条的人不算。
    ///
    /// Who is online, where they are and how busy each island is, for an admin UI. The list is the
    /// world's: nobody still logging in or loading is on it.
    pub fn live(&self) -> crate::live::Live {
        self.shared.live.clone()
    }

    /// 返回当前在线的玩家。
    /// 登录了、还没进到世界里的也算。 / Includes those logged in but not in the world yet.
    pub fn online_players(&self) -> Vec<PlayerInfo> {
        let players = self.shared.players.lock().expect("玩家表的锁不应该中毒");
        players.values().map(|player| player.info.clone()).collect()
    }

    /// 在线几个人，和服务器列表里显示的一样。 / How many are online, as the server list shows.
    pub fn player_count(&self) -> usize {
        self.shared.query_count()
    }

    /// 接下来的停服是谁要的，写进大事记。在发出停服信号之前说，先说的算；不说的话算系统信号。
    ///
    /// Who asks for the stop that follows, for the timeline. Say so before giving the stop
    /// signal; the first one counts. Without it the stop counts as a system signal.
    pub fn stopped_by(&self, who: Who) {
        self.shared.journal.stopped_by(who);
    }

    /// 订阅之后发生的服务端事件。
    pub fn subscribe(&self) -> broadcast::Receiver<ServerEvent> {
        self.shared.events.subscribe()
    }

    /// 等世界打开。有存档目录的世界要先读数据包、冻结注册表，配置阶段在这之前发不出注册表帧，
    /// 连进来的客户端只能等；嵌入方（和集成测试）可以先等这一步再放人进来。没有存档目录也没开启管理端口的世界
    /// 不用等，立刻返回。世界线程没能打开世界时不会返回，调用方自己加时限。
    ///
    /// Wait until the world has opened. A world with a save directory reads its data packs and
    /// freezes the registries first; until then the configuration phase cannot send registry
    /// frames and a connected client just waits. Embedders (and integration tests) can wait
    /// here before letting anyone in. With neither a save directory nor a management port, this returns at once. This
    /// never returns when the world thread fails to open the world, so callers add a time limit.
    pub async fn world_opened(&self) {
        if let Some(hub) = &self.shared.management {
            hub.ready.cancelled().await;
        }
        if self.shared.config.world_dir.is_none() {
            return;
        }
        let ready = self
            .shared
            .configuration_ready
            .get_or_init(CancellationToken::new)
            .clone();
        ready.cancelled().await;
    }

    /// 世界没能打开的原因（被别的程序占着、缺数据包……），给人看的。打开了、还没开完，或者
    /// 停下来是别的原因时是 `None`。
    ///
    /// Why the world could not be opened (in use elsewhere, missing data packs, ...), for people
    /// to read. `None` when it opened, is still opening, or the server stopped for another
    /// reason.
    pub fn world_failure(&self) -> Option<String> {
        self.shared.world_failure.get().cloned()
    }

    /// 正在跑的世界的目录和名字；配置文件里的可能已经改成下次要开的了。没有存档时是空的。
    /// Directory and name of the running world. The settings files may already name the next one.
    /// `None` when nothing is saved.
    pub fn world(&self) -> Option<(&std::path::Path, &str)> {
        let config = &self.shared.config;
        Some((config.world_dir.as_deref()?, &config.level_name))
    }

    /// 占住，准备开着服备份一份；做起来要一阵，拿到的东西放到能等的线程上跑。已经在备份、世界
    /// 不在服务器目录里、和写给用户看的 `world` 对不上时说明原因。
    ///
    /// Get ready to back up the running server. The work takes a while; run what is returned on a
    /// thread that may block. Fails with the reason when a backup is being made, the world lies
    /// outside the server directory, or it is not the `world` the user was shown.
    pub fn claim_backup(&self, world: &str) -> io::Result<crate::backup::OnlineBackup> {
        let backups = self.shared.backups.get();
        backups
            .ok_or_else(|| {
                crate::backup::Reason::error(
                    io::ErrorKind::Unsupported,
                    "这个世界不在服务器目录里，不能在这里备份",
                    "This world is not in the server directory and cannot be backed up here",
                )
            })?
            .claim(Some(world))
    }

    /// 自动备份怎么安排的。 / How automatic backups are set up in this run.
    pub fn backup_plan(&self) -> Option<crate::backup::Plan> {
        Some(self.shared.backups.get()?.plan())
    }

    /// 第二次按停止 / 再按一次 Ctrl+C：强制退出，不再等世界线程存盘。
    /// 第一次停止是优雅关服，会一直等到存档写完。
    /// A second stop request: force quit instead of waiting for the save.
    /// The first stop is graceful and waits for the save to finish.
    pub fn force_stop(&self) {
        self.shared.force_stop.cancel();
    }

    /// 把一行命令当成服务器控制台输入交给世界线程：和命令行版从 stdin 读到的一行走同一条路
    /// （[`Inbound::ConsoleCommand`]），权限 4，输出打进日志。桌面端的命令输入栏用它。
    /// 行尾的换行去掉，空行不发；世界线程已经结束时返回 `false`。
    ///
    /// Hand one line to the world thread as server-console input, the same path a
    /// line read from stdin takes in the CLI: permission 4, feedback to the log.
    /// The desktop command bar uses it. Trailing line terminators are removed and
    /// an empty line sends nothing; `false` means the world thread has ended.
    pub fn console_command(&self, line: &str) -> bool {
        crate::console::handle_line(&self.shared.inbox, line)
    }

    /// 同 [`Self::console_command`]，另外等这条命令自己的输出，和日志里的一样；`save-all` 等到真的
    /// 存完。世界线程结束了返回 `None`，时限由调用方加。
    ///
    /// Like [`Self::console_command`], and waits for the command's own output, the same lines the
    /// log gets; `save-all` is answered once the save is done. `None` when the world thread has
    /// ended. Callers add a time limit.
    pub async fn console_request(&self, line: &str) -> Option<mc_bamboo_game::ConsoleAnswer> {
        let (send, answer) = tokio::sync::oneshot::channel();
        let reply = move |answer| {
            let _ = send.send(answer);
        };
        let request = Inbound::ConsoleRequest(line.trim().to_owned(), Box::new(reply));
        self.shared.inbox.send(request).ok()?;
        answer.await.ok()
    }

    /// 启动时发现的插件和它们现在的状态（禁用位、回调耗时在调用时读）。没装插件时返回空
    /// 列表，不分配。
    ///
    /// The plugins found at startup with their current state (disabled flags and callback
    /// times are read now). Empty, without allocating, when no plugins were found.
    pub fn plugins(&self) -> Vec<mc_bamboo_plugin::PluginInfo> {
        self.shared
            .plugins
            .as_ref()
            .map_or_else(Vec::new, mc_bamboo_plugin::Report::snapshot)
    }

    /// 装上的插件回调累计用了多少纳秒。 / Total callback nanoseconds of each loaded plugin.
    pub fn plugin_nanos(&self) -> Vec<(String, u64)> {
        let plugins = self.shared.plugins.iter();
        plugins
            .flat_map(mc_bamboo_plugin::Report::callback_nanos)
            .map(|(id, nanos)| (id.to_owned(), nanos))
            .collect()
    }

    /// 这次运行能不能做插件开发重启。 / Whether this run can do a plugin dev restart.
    pub fn dev_restart_available(&self) -> bool {
        self.shared
            .dev_restart
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 发起插件开发重启，和在服务器控制台输入 [`crate::dev_restart::COMMAND`] 是同一条路。
    /// 不能开发重启或者世界线程已经结束时返回 `false`。
    ///
    /// Start a plugin dev restart, the same path as typing [`crate::dev_restart::COMMAND`]
    /// on the server console. `false` when unavailable or the world thread has ended.
    pub fn request_dev_restart(&self) -> bool {
        self.dev_restart_available() && self.console_command(crate::dev_restart::COMMAND)
    }

    /// 把这个服务端的世界现在这一代的标签和启动表（画、聊天类型的编号）绑到当前线程，直到
    /// 守卫析构。嵌入方在自己的线程上编解码这个世界的物品、实体数据之前先绑；不绑读到的
    /// 是内置表。守卫不能留过 `.await`。世界还没开完档时绑到的是内置表。
    ///
    /// Bind the current generation of this server's world (tags and startup registries: the
    /// ids of paintings and chat types) to the current thread until the guard is dropped. An
    /// embedder binds before it encodes or decodes this world's items or entity data on its
    /// own thread; unbound code reads the built-in tables. The guard must not be held across
    /// an `.await`. Before the world finished opening this binds the built-in tables.
    pub fn bind_world_data(&self) -> mc_bamboo_data::world_data::Bound {
        self.shared.inbox.bind_world_data()
    }
}

/// 绑定好端口、等待运行的服务端。
pub struct Server {
    plugins: Option<mc_bamboo_plugin::HookTable>,
    listener: TcpListener,
    shared: Arc<Shared>,
    inbox: InboundReceiver,
    rate_samples: Option<crate::rate::Samples>,
    /// 每跑完一刻加一，见 [`Self::count_ticks`]。
    tick_count: Option<tokio::sync::watch::Sender<u64>>,
    /// 见 [`WorldConfig::chunks_checked`]。 / See [`WorldConfig::chunks_checked`].
    chunks_checked: bool,
    admin: AdminInit,
    /// 世界线程发布名单变更的接收端，由 `run` 里的写盘任务消费。
    message_receiver: Receiver<AdminMessage>,
    inbox_sender: InboundSender,
    /// 测试构建里等世界线程结束的上限，可由集成测试放宽。
    /// Test-build wait cap; integration tests widen it to wait for a real save.
    #[cfg(test)]
    world_stop_timeout: Duration,
}

/// 服务端起不来的原因。 / Why the server cannot start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// 存档不是这个版本能打开的，在加载插件、报告就绪之前就拒绝。
    ///
    /// The save is not one this version can open, refused before loading plugins or reporting
    /// readiness.
    #[error("{0}")]
    World(std::io::Error),
    /// 现代转发没有密钥。不能当成没开转发：代理后面的离线模式服务器会让人直接冒名进来。
    ///
    /// Modern forwarding has no secret. It cannot count as no forwarding: an offline-mode server
    /// behind a proxy would then let anyone in under any name.
    #[error(
        "代理转发是 modern，但没有填密钥（bamboo.toml 的 forwarding_secret）。服务器没有启动。\
         请填上 Velocity 目录里 forwarding.secret 文件的内容；不用代理就把 forwarding 改成 \"off\""
    )]
    ForwardingSecret,
    /// 预先编码的回应超出帧长。 / A pre-encoded response exceeds the frame limit.
    #[error(transparent)]
    Frame(#[from] FrameError),
    /// 管理服务器配不起来，官方此时也起不来。
    ///
    /// The management server cannot be set up; vanilla fails to start then too.
    #[error(transparent)]
    Management(#[from] crate::management::ManagementStartError),
    /// 打开了行为准则却读不了它的目录，官方此时也起不来。
    ///
    /// The code of conduct is enabled but its folder cannot be read; vanilla fails to start
    /// then too.
    #[error(transparent)]
    CodeOfConduct(#[from] crate::code_of_conduct::CodeOfConductError),
}

impl Server {
    /// 超出合法范围的配置项在这里修正，见 [`ServerConfig`] 各字段的说明。开了管理服务器时
    /// 照官方在这里校验密钥、配 TLS 并绑定它的地址，失败就起不来。
    ///
    /// Out-of-range settings are corrected here. With the management server enabled, its
    /// secret, TLS and address are checked and bound here as vanilla does; failure stops
    /// the start.
    pub fn new(listener: TcpListener, config: ServerConfig) -> Result<Self, StartError> {
        Self::build(listener, config, false)
    }

    pub(crate) fn build(
        listener: TcpListener,
        config: ServerConfig,
        fresh_libraries: bool,
    ) -> Result<Self, StartError> {
        let timeline = config.properties_directory.as_deref().map(Timeline::open);
        let journal = Arc::new(Journal::new(timeline));
        let mut config = config.normalized();
        if config.forwarding == ForwardingMode::Modern && config.forwarding_secret.is_empty() {
            return Err(StartError::ForwardingSecret);
        }
        let chunks_checked = match config.world_dir.as_deref() {
            Some(root) => {
                if let (Some(server), Some(world)) = (
                    root.parent(),
                    root.file_name().and_then(|name| name.to_str()),
                ) {
                    crate::backup::finish_restore(server, world).map_err(StartError::World)?;
                }
                mc_bamboo_game::save_session::check_world(root).map_err(StartError::World)?
            }
            None => false,
        };
        let management = config
            .management
            .as_deref()
            .map(|settings| {
                let base = config
                    .properties_directory
                    .as_deref()
                    .unwrap_or(std::path::Path::new("."));
                crate::management::Bound::new(settings, base)
            })
            .transpose()?;
        if let Some(directory) = &config.code_of_conduct_directory
            && config.code_of_conduct.is_empty()
        {
            config.code_of_conduct = crate::code_of_conduct::CodeOfConducts::read(directory)?.texts;
        }
        let responses = PreEncodedResponses::new(&config)?;
        let profile_keys = Arc::new(ServiceProfileKeys::empty());
        let (keys_ready, _) = watch::channel(false);
        let server_icon = load_server_icon(&config);
        let favicon = server_icon
            .as_deref()
            .map(|icon| format!("data:image/png;base64,{}", STANDARD.encode(icon)));
        let status = encode_status(
            config.max_players,
            &config.motd,
            0,
            &[],
            false,
            favicon.as_deref(),
        )?;
        let (events, _) = broadcast::channel(EVENT_BUFFER_LEN);
        let (inbox_sender, inbox) = mc_bamboo_game::inbound_channel();
        let keypair = config.online_mode.then(ServerKeyPair::generate);
        // 官方也是在世界线程启动之前读一次这些名单。
        let lists = ListDirectory::at(config.list_directory.clone());
        let mut snapshot = lists.load();
        snapshot.using_whitelist = config.white_list;
        let user_cache = lists.load_user_cache();
        let (messages, message_receiver) = mpsc::channel();
        let (rate_registrations, rate_samples) = (config.rate_limit > 0)
            .then(|| crate::rate::Samples::new(config.rate_limit))
            .unzip();
        let plugins_dir = config
            .plugins_directory
            .clone()
            .unwrap_or_else(|| config.list_directory.join("plugins"));
        let mc_bamboo_plugin::Discovery {
            hooks: plugins,
            report,
        } = mc_bamboo_plugin::discover_for_world(
            &plugins_dir,
            config.world_dir.as_deref(),
            fresh_libraries,
        );
        let network = NetworkSettings {
            motd: config.motd.clone(),
            max_players: config.max_players.min(i32::MAX as u32) as i32,
            transfers: config.accepts_transfers,
            replies: config.enable_status,
            hide_players: config.hide_online_players,
            heartbeat: config.management.as_ref().map_or(0, |v| v.heartbeat),
        };
        let shared = Arc::new(Shared {
            network: RwLock::new(network),
            in_use: watch::Sender::default(),
            services: config.online_mode.then(|| {
                Arc::new(ProfileLookup::new(
                    &config.session_server_url,
                    Timeouts {
                        connect: config.auth_connect_timeout,
                        read: config.auth_read_timeout,
                    },
                ))
            }),
            management: management.map(|bound| Arc::new(crate::management::Hub::new(bound))),
            network_plugins: OnceLock::new(),
            unlisted: RwLock::default(),
            configuration_ready: OnceLock::new(),
            world_failure: Arc::default(),
            rate_registrations,
            report_limit: Arc::default(),
            journal,
            backups: OnceLock::new(),
            config,
            responses,
            admin: RwLock::new(Arc::new(snapshot.clone())),
            lists: lists.clone(),
            session_id: Uuid::new_v4(),
            keypair,
            profile_keys,
            keys_ready,
            inbox: inbox_sender.clone(),
            status: RwLock::new(StatusCache {
                frame: status,
                built: Some(std::time::Instant::now()),
            }),
            server_icon,
            favicon,
            players: Mutex::new(HashMap::new()),
            events,
            tick_metrics: OnceLock::new(),
            lag: crate::lag::Latest::default(),
            live: crate::live::Live::default(),
            force_stop: CancellationToken::new(),
            plugins: report,
            dev_restart: std::sync::atomic::AtomicBool::new(false),
        });
        Ok(Self {
            plugins,
            listener,
            shared,
            inbox,
            rate_samples,
            tick_count: None,
            chunks_checked,
            admin: AdminInit {
                snapshot,
                user_cache,
                messages: Some(messages),
            },
            message_receiver,
            inbox_sender,
            #[cfg(test)]
            world_stop_timeout: WORLD_STOP_TIMEOUT,
        })
    }

    /// 放宽测试构建里等世界线程结束的上限，让带存档的集成测试能等到存完
    /// （默认 200ms 是给「世界线程卡死」的测试兜底用的）。
    /// Widen the test-build wait cap so a save integration test can wait for the
    /// world thread to finish saving (the 200ms default catches stuck threads).
    #[cfg(test)]
    pub(crate) fn set_world_stop_timeout(&mut self, timeout: Duration) {
        self.world_stop_timeout = timeout;
    }

    /// 实际监听的地址。绑定 0 号端口时可以用它拿到系统分配的端口。
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub fn handle(&self) -> ServerHandle {
        ServerHandle {
            shared: Arc::clone(&self.shared),
        }
    }

    /// 测试用，起服之前调：世界每跑完一刻加一（空服暂停时也算），加的时候这一刻的包已经发出去了。
    ///
    /// For tests, called before running: goes up by one after every world tick
    /// (paused ones too), once that tick's packets are on their way.
    #[doc(hidden)]
    pub fn count_ticks(&mut self) -> tokio::sync::watch::Receiver<u64> {
        self.tick_count
            .get_or_insert_with(|| tokio::sync::watch::Sender::new(0))
            .subscribe()
    }

    /// Opt in before running the server. No sampler or UI thread runs in the CLI.
    pub fn enable_tick_metrics(&mut self) {
        self.shared.tick_metrics.get_or_init(Arc::default);
    }

    /// 谁开的服，写进大事记；不说就算控制台。运行之前调。
    /// Who starts the server, for the timeline; the console unless said. Call it before running.
    pub fn started_by(&mut self, who: Who) {
        self.shared.journal.started_by(who);
    }

    /// 持续接受连接，直到 `shutdown` 完成，然后关闭所有连接再返回。
    ///
    /// 装了插件、监听套接字来自 [`crate::dev_restart::inherited_or_bind`]（命令行版）时，
    /// 控制台的开发重启命令关服后重新执行本进程，监听套接字交给新的映像。
    ///
    /// With plugins loaded and the listener from
    /// [`crate::dev_restart::inherited_or_bind`] (the CLI), the console dev restart command
    /// shuts down and re-executes this process, handing the listener to the new image.
    ///
    /// 返回停下来的结果（重新执行失败时是 [`Stopped::Failed`]），命令行入口照它定退出码。
    ///
    /// Returns how it ended ([`Stopped::Failed`] when the re-execution fails); the CLI
    /// turns it into the exit status.
    ///
    /// [`Stopped::Failed`]: crate::dev_restart::Stopped::Failed
    pub async fn run(self, shutdown: impl Future<Output = ()>) -> crate::dev_restart::Stopped {
        let restartable = crate::dev_restart::can_reexec();
        match self.serve(shutdown, restartable).await {
            crate::dev_restart::Stopped::DevRestart(restart) => {
                restart.reexec();
                crate::dev_restart::Stopped::Failed
            }
            stopped => stopped,
        }
    }

    /// 同 [`run`](Self::run)，但开发重启时不重新执行本进程，而是把还开着的监听套接字交回
    /// 调用方（桌面版用它在进程内重起，见 [`crate::dev_restart::DevRestart::into_server`]）。
    ///
    /// Like [`run`](Self::run), but a dev restart hands the still-open listener back to
    /// the caller instead of re-executing (the desktop restarts in process with it, see
    /// [`crate::dev_restart::DevRestart::into_server`]).
    pub async fn run_until_stopped(
        self,
        shutdown: impl Future<Output = ()>,
    ) -> crate::dev_restart::Stopped {
        self.serve(shutdown, true).await
    }

    async fn serve(
        mut self,
        shutdown: impl Future<Output = ()>,
        restartable: bool,
    ) -> crate::dev_restart::Stopped {
        #[cfg(target_os = "macos")]
        process_policy::prepare();

        // 进度树和世界线程一起开始准备，第一个进服的玩家不在世界线程上等它解析。
        // The advancement tree is prepared alongside the world thread so the
        // first player to join does not wait for it to parse on the world thread.
        mc_bamboo_game::advancements::warm_up_in_background();
        mc_bamboo_game::worldgen_cache::set_memory(usable_memory());
        raise_open_file_limit();
        let mut config = world_config(&self.shared.config, self.shared.server_icon.clone());
        config.chunks_checked = self.chunks_checked;
        // 只有装上了插件才接开发重启；没装插件时这里什么都不建。
        // Only loaded plugins enable the dev restart; nothing is built without them.
        let dev = self
            .plugins
            .is_some()
            .then(|| {
                if !restartable {
                    return None;
                }
                let local = self.listener.local_addr().ok()?;
                let signal = CancellationToken::new();
                let notify = signal.clone();
                let journal = Arc::clone(&self.shared.journal);
                config.dev_restart = Some(mc_bamboo_game::dev_restart::DevRestartLink::new(
                    crate::dev_restart::transfer_target(&self.shared.config, local),
                    move || {
                        journal.stopping(None);
                        notify.cancel();
                    },
                ));
                self.shared
                    .dev_restart
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                Some(signal)
            })
            .flatten();
        let link = config.dev_restart.clone();
        let journal = Arc::clone(&self.shared.journal);
        journal.begin();
        let keys = Arc::clone(&self.shared.profile_keys);
        let lookup = self.shared.services.clone().map(|profiles| {
            let timeouts = Timeouts {
                connect: self.shared.config.auth_connect_timeout,
                read: self.shared.config.auth_read_timeout,
            };
            let runtime = tokio::runtime::Handle::current();
            // 名字决定本条命令的目标。只在缓存未命中时等连接层，给发现和查询各留一轮时限。
            // The name selects this command's target. Wait only on a cache miss, allowing
            // one timeout window each for discovery and lookup.
            let limit = timeouts
                .connect
                .saturating_add(timeouts.read)
                .saturating_mul(2);
            move |name: &str| {
                let profiles = profiles.clone();
                let name = name.to_owned();
                let (send, receive) = mpsc::sync_channel(1);
                let task = runtime.spawn(async move {
                    let _ = send.send(profiles.find(&name).await);
                });
                let Ok(profile) = receive.recv_timeout(limit) else {
                    task.abort();
                    return None;
                };
                profile.map(|(uuid, name)| mc_bamboo_game::admin::NameAndId { uuid, name })
            }
        });
        let admin = self.admin.split();
        // 命令行版（从 server.properties 建的配置）才起读 stdin 的控制台线程；
        // 嵌入式用法不读进程 stdin。连接线程读到的命令经 Inbound 交给世界线程。
        // Only the CLI (config built from server.properties) starts the stdin console
        // thread; embedded use does not read process stdin. Its lines reach the world
        // thread as Inbound messages.
        if self.shared.config.console_enabled {
            crate::console::spawn(self.inbox_sender.clone());
        }
        // 无存档的世界启动时只可能使用内置标签。
        // An in-memory world always starts with the core tags.
        let ready = config.world_dir.as_ref().map(|_| {
            self.shared
                .configuration_ready
                .get_or_init(CancellationToken::new)
                .clone()
        });
        let mut samples = self.rate_samples.take();
        let tick_count = self.tick_count.take();
        let ticks = self.shared.tick_metrics.get().cloned();
        let live = self.shared.live.feed();
        let (send_lag, lag_told) = crate::lag::listen(self.shared.lag.clone(), journal.clone());
        let management = self.shared.management.clone();
        let network_settings = self.shared.current(Clone::clone);
        let failure = Arc::clone(&self.shared.world_failure);
        // 对拍用的空插件表（`BAMBOO_TEST_PLUGIN`）只替补没有真插件的时候；开发重启上面已经
        // 按真插件定好，不随它打开。
        // The parity table (`BAMBOO_TEST_PLUGIN`) only stands in without real plugins; the
        // dev restart was decided above from real plugins and is not enabled by it.
        let plugins = self
            .plugins
            .take()
            .or_else(mc_bamboo_plugin::parity_from_env);
        let network = plugins.as_ref().map(|hooks| {
            let net = self
                .shared
                .network_plugins
                .get_or_init(|| crate::network_plugins::NetworkPlugins::new(hooks.clone()));
            (net.hooks.clone(), net.ready.clone())
        });
        let stopping = CancellationToken::new();
        let announce = stopping.clone();
        let stopping_journal = journal.clone();
        let notes = journal.clone();
        let attending = tokio::spawn(journal.clone().attend(ready.clone()));
        let watching = tokio::spawn({
            let (shared, ready) = (Arc::clone(&self.shared), ready.clone());
            async move {
                let plugins = shared.plugins.as_ref();
                crate::plugin_watch::attend(plugins, &shared.journal, ready).await;
            }
        });
        let world_open = ready.clone();
        let shared = self.shared.clone();
        let (kept, stop) = self
            .serve_world(
                move |mut inbox| {
                    inbox.on_stopping(move |by| {
                        stopping_journal.stopping(by);
                        announce.cancel();
                    });
                    if let Some(ready) = ready {
                        inbox.on_initial_tags(move || ready.cancel());
                    }
                    let mut world =
                        World::with_admin_and_plugins(config, inbox, keys, admin, plugins);
                    if let Some(message) = world.startup_error() {
                        let _ = failure.set(message.to_owned());
                    }
                    if let Some(lookup) = lookup {
                        world.set_profile_lookup(lookup);
                    }
                    world.watch_lag(send_lag);
                    world.feed_live(live);
                    world.enable_live_settings(network_settings);
                    world.note_changes(move |note| notes.noted(note));
                    if network.is_some() {
                        world.watch_unlisted(move |players| shared.set_unlisted(players));
                    }
                    if let Some(hub) = management {
                        world.enable_management(hub.service());
                    }
                    if let Some((hooks, ready)) = network
                        && hooks.ready()
                    {
                        ready.cancel();
                    }
                    let after_tick = move || {
                        if let Some(samples) = &mut samples {
                            samples.tick();
                        }
                        if let Some(count) = &tick_count {
                            count.send_modify(|ticks| *ticks += 1);
                        }
                    };
                    if let Some(latest) = ticks {
                        let mut reporter = crate::tick_metrics::Reporter::new(latest);
                        world.run_observed_with_islands(after_tick, move |tick, islands| {
                            reporter.record_with_islands(tick, islands);
                        })
                    } else {
                        world.run_with_tick_hook(after_tick)
                    }
                },
                shutdown,
                stopping,
                dev,
            )
            .await;
        if stop == WorldStop::Unsaved {
            error!("the server stopped, but not everything was saved; see the errors above");
        }
        attending.abort();
        watching.abort();
        let opened = world_open.is_none_or(|open| open.is_cancelled());
        let _ = tokio::task::spawn_blocking(move || {
            // 刚打开就停了的，那条「开服」还没来得及记。
            // Stopped right after opening, before the start was recorded.
            if opened {
                journal.opened();
            }
            // 诊断线程手里最后几件事要在「停服」之前。世界线程已经结束，它马上就做完。
            // The diagnosis thread's last events come before the stop. The world thread is gone,
            // so it finishes at once.
            let _ = lag_told.recv_timeout(Duration::from_secs(1));
            journal.ended(stop);
        })
        .await;
        match (kept, link, stop) {
            (Some(listener), Some(link), _) if link.requested() => {
                crate::dev_restart::Stopped::DevRestart(crate::dev_restart::DevRestart { listener })
            }
            (.., WorldStop::Saved) => crate::dev_restart::Stopped::Normal,
            (.., WorldStop::Unsaved) => crate::dev_restart::Stopped::Unsaved,
            (.., WorldStop::Failed) => crate::dev_restart::Stopped::Failed,
        }
    }

    /// [`run`](Self::run) 的本体。测试用它换掉世界线程的内容。
    #[cfg(test)]
    async fn run_with_world(
        self,
        world: impl FnOnce(InboundReceiver) + Send + 'static,
        shutdown: impl Future<Output = ()>,
    ) -> WorldStop {
        let world = |inbox| {
            world(inbox);
            WorldStop::Saved
        };
        let stopping = CancellationToken::new();
        self.serve_world(world, shutdown, stopping, None).await.1
    }

    /// 接受连接直到停止。世界线程开始关服时取消 `stopping`，照官方 `stopServer` 先停止接受
    /// 再存盘。`dev_restart` 被取消（世界线程开始开发重启）时马上停止接受，并把监听套接字
    /// 留着返回；其余情况先放开端口。第二项是世界停下来的结果。
    ///
    /// Accept until stopped. The world thread cancels `stopping` when it begins to shut
    /// down: like vanilla `stopServer`, stop accepting before saving. When `dev_restart` is
    /// cancelled (the world thread began a dev restart) stop accepting at once and return
    /// the listener still open; otherwise release the port first. The second item is how
    /// the world stopped.
    async fn serve_world(
        self,
        world: impl FnOnce(InboundReceiver) -> WorldStop + Send + 'static,
        shutdown: impl Future<Output = ()>,
        stopping: CancellationToken,
        dev_restart: Option<CancellationToken>,
    ) -> (Option<TcpListener>, WorldStop) {
        let Self {
            listener,
            shared,
            inbox,
            rate_samples: _,
            tick_count: _,
            chunks_checked: _,
            plugins: _,
            admin: _,
            message_receiver,
            inbox_sender,
            #[cfg(test)]
            world_stop_timeout,
        } = self;

        let slots = Arc::new(Semaphore::new(shared.config.max_pre_play_connections));
        let cancel = CancellationToken::new();
        let tasks = TaskTracker::new();
        if shared.config.management.is_some()
            && let Err(error) = crate::management::start(&shared, &tasks, cancel.clone()).await
        {
            error!(%error,"failed to start management server");
            return (None, WorldStop::Failed);
        }
        spawn_admin_writer(Arc::clone(&shared), message_receiver, inbox_sender);
        if shared.config.enable_rcon
            && let Ok(address) = listener.local_addr()
        {
            crate::rcon::start(address, shared.clone(), &tasks, cancel.clone()).await;
        }
        if shared.config.enable_query
            && let Ok(address) = listener.local_addr()
        {
            crate::query::start(address, shared.clone(), &tasks, cancel.clone()).await;
        }
        let world_stopped = CancellationToken::new();
        tokio::pin!(shutdown);

        let outcome = Arc::new(OnceLock::new());
        if let Err(error) = spawn_world(world, inbox, world_stopped.clone(), outcome.clone()) {
            error!(%error, "failed to start the world thread");
            world_stopped.cancel();
        }
        let scheduled = start_backups(&shared);
        if let Some(services) = shared.services.clone() {
            let refreshing = Arc::clone(&shared);
            let stop = cancel.clone();
            tokio::spawn(async move {
                tokio::select! {
                    () = services.refresh_discovery() => {},
                    () = refresh_profile_keys(refreshing, stop, &services) => {},
                }
            });
        }

        let restarting = async {
            match &dev_restart {
                Some(signal) => signal.cancelled().await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(restarting);
        let mut keep_listener = false;
        let mut asked = false;
        loop {
            let (stream, peer) = tokio::select! {
                () = &mut shutdown => {
                    asked = true;
                    shared.journal.stopped_by(Who::System);
                    break;
                }
                () = world_stopped.cancelled() => break,
                () = stopping.cancelled() => break,
                () = &mut restarting => {
                    keep_listener = true;
                    break;
                }
                accepted = listener.accept() => match accepted {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        // 通常是 socket 耗尽了，马上重试只会空转。
                        warn!(%error, "failed to accept a connection");
                        tokio::time::sleep(ACCEPT_RETRY_DELAY).await;
                        continue;
                    }
                },
            };

            let Ok(slot) = Arc::clone(&slots).try_acquire_owned() else {
                connection::turned_away(peer, &shared);
                continue;
            };
            let shared = Arc::clone(&shared);
            let cancel = cancel.clone();
            tasks.spawn(async move {
                connection::handle(stream, peer, shared, slot, cancel).await;
            });
        }

        // 先放开端口，桌面端可以马上重新启动。开发重启留着它：转服回来的客户端在监听队列里
        // 等新的服务端。
        // Release the port first so the desktop can restart at once. A dev restart keeps
        // it: reconnecting clients wait in the backlog for the new server.
        let kept = if keep_listener {
            Some(listener)
        } else {
            drop(listener);
            None
        };
        // 先让在线备份停手：它读到一半的文件马上要被最后一次存盘改掉。
        // Stop an online backup first: the final save is about to rewrite its files.
        if let Some(backups) = shared.backups.get() {
            backups.finish(scheduled).await;
        }
        // 世界线程已经结束时发送会失败，下面的等待也会马上结束。
        let _ = shared.inbox.send(Inbound::Shutdown);
        // 照官方 `stopServer`：正常构建一直等世界线程把存档写完，不能被一个
        // 固定超时砍掉；每 5 秒打一条「还在保存」，第二次 Ctrl+C / 桌面端
        // 再按一次停止才强制退出。测试构建保留短上限，卡死的测试不会挂住，
        // 带存档的集成测试用 set_world_stop_timeout 放宽。
        // Like official stopServer: wait as long as the world thread needs to
        // save. Log "still saving" every 5s; only a second Ctrl+C / desktop
        // stop forces quit. Test builds keep a short cap (widenable for save
        // integration tests) so a stuck-thread test cannot hang.
        #[cfg(test)]
        if timeout(world_stop_timeout, world_stopped.cancelled())
            .await
            .is_err()
        {
            error!("the world thread did not stop in time, leaving it behind");
        }
        #[cfg(test)]
        let _ = asked;
        #[cfg(not(test))]
        wait_for_world_to_finish_saving(&shared, &world_stopped, (!asked).then_some(shutdown))
            .await;

        // 世界线程已经把关闭的原因写进了每个连接的出站队列，这里只是让连接任务不再等客户端。
        // 它写不了的时候，连接任务发现取消之后自己补发。
        cancel.cancel();
        tasks.close();
        tasks.wait().await;
        // 没填就是世界线程没起来，或者（测试里）没等到它停。
        // Unset: the world thread never started or, in tests, was left behind.
        let stop = outcome.get().copied().unwrap_or(WorldStop::Failed);
        (kept, stop)
    }
}

/// 世界就在服务器目录里时，这次运行可以备份；开着自动备份的话把定时的也起来。
///
/// Allow backups in this run when the world lives in the server directory, and start the
/// scheduled ones when they are on.
fn start_backups(shared: &Arc<Shared>) -> Option<thread::JoinHandle<()>> {
    let config = &shared.config;
    let server_dir = config.properties_directory.clone()?;
    if config.world_dir.as_ref()? != &server_dir.join(&config.level_name) {
        return None;
    }
    let schedule = crate::backup::online::Schedule {
        server_dir,
        world: config.level_name.clone(),
        interval: config.backup_interval,
        keep: config.backup_keep,
    };
    let backups = shared
        .backups
        .get_or_init(|| crate::backup::online::Online::new(schedule, shared.inbox.clone()));
    let (players, records) = (Arc::clone(shared), Arc::clone(shared));
    backups
        .start(
            move || players.online_count() > 0,
            move |event| records.journal.record(event),
        )
        .inspect_err(|error| warn!(%error, "could not start automatic backups"))
        .ok()
        .flatten()
}

/// 命令行版第二次 Ctrl+C：注册一个新的监听者（第一次关服信号已经消费掉了）。
/// 注册失败就永不就绪，不会因为一次注册错误误判成「用户按了第二次」。
/// A second Ctrl+C: register a fresh listener (the first signal was consumed).
/// If registration fails this future never resolves, so an error is not mistaken
/// for a real second press.
#[cfg(not(test))]
async fn second_ctrl_c() {
    if tokio::signal::ctrl_c().await.is_err() {
        warn!("cannot listen for a second Ctrl+C; waiting for the save to finish");
        std::future::pending::<()>().await;
    }
}

/// 正常构建：一直等世界线程存完（官方 `stopServer` 没有外部超时把它砍断），
/// 每 5 秒打一条进度日志；第二次 Ctrl+C 或桌面端再次停止才强制退出。`first` 是还没用掉的
/// 关服信号（用 `/stop` 关服时）：先等到它，之后的才算第二次。
/// Release build: wait as long as saving needs (official `stopServer` has no
/// external timeout), log progress every 5s, and force quit only on a second
/// Ctrl+C or a second desktop stop press. `first` is the stop signal if it has
/// not been used yet (a `/stop`): it is awaited before counting a second one.
#[cfg(not(test))]
async fn wait_for_world_to_finish_saving(
    shared: &Arc<Shared>,
    world_stopped: &CancellationToken,
    first: Option<impl Future<Output = ()>>,
) {
    if world_stopped.is_cancelled() {
        return;
    }
    let second = async {
        if let Some(first) = first {
            first.await;
        }
        second_ctrl_c().await;
    };
    tokio::pin!(second);
    let mut log_interval = tokio::time::interval(WORLD_SAVE_LOG_INTERVAL);
    log_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    log_interval.tick().await; // 第一次 tick 立刻完成，先丢掉它。
    loop {
        tokio::select! {
            () = world_stopped.cancelled() => return,
            () = shared.force_stop.cancelled() => {
                error!("a second stop request forced quit; unsaved changes will be lost");
                shared.journal.forced();
                mc_bamboo_game::diagnostics::flush_log();
                std::process::exit(1);
            }
            // Only the CLI owns terminal signals. A first Ctrl+C sent to an
            // embedded host while it is saving must never count as a second stop.
            _ = &mut second, if shared.config.console_enabled => {
                error!("a second Ctrl+C forced quit; unsaved changes will be lost");
                shared.journal.forced();
                mc_bamboo_game::diagnostics::flush_log();
                std::process::exit(1);
            }
            _ = log_interval.tick() => {
                if shared.config.console_enabled {
                    warn!("the world is still saving; press Ctrl+C again to force quit");
                } else {
                    warn!("the world is still saving; waiting before host exit");
                }
            }
        }
    }
}

fn enforces_secure_chat(config: &ServerConfig, keys: &ServiceProfileKeys) -> bool {
    config.enforce_secure_profile && config.online_mode && keys.can_validate()
}

/// 记下第一次取钥已经结束。`watch::Sender::send` 在没有接收者时会丢掉这次写入，值还停在 `false`。
/// 取钥通常在任何人登录之前就结束，后来的登录必须能直接读到 `true`，否则会一直等到 `slow_login`。
///
/// Records that the first key fetch has finished. `watch::Sender::send` drops the write when there
/// is no receiver, so the value stays `false`. The fetch usually finishes before anyone logs in,
/// and a later login has to read `true` directly. Otherwise it waits until `slow_login`.
fn mark_keys_ready(shared: &Shared) {
    shared.keys_ready.send_replace(true);
}

/// 等第一次取钥结束。取钥在后台按官方的间隔重试，这里不自己发请求。
///
/// Waits until the first key fetch finishes. The background task retries on the official
/// schedule. This function does not send its own request.
pub(crate) async fn ensure_profile_keys(shared: &Arc<Shared>) {
    if !shared.config.online_mode {
        return;
    }
    let mut ready = shared.keys_ready.subscribe();
    if *ready.borrow() {
        return;
    }
    let _ = ready.changed().await;
}

/// 后台取 Mojang 的公钥。失败按 `RetryableFetch` 退避，成功后 24 小时刷新。世界线程不碰网络。
///
/// Fetches Mojang's public keys in the background. Failures back off like `RetryableFetch`,
/// and a success refreshes after 24 hours. The world thread never touches the network.
async fn refresh_profile_keys(
    shared: Arc<Shared>,
    cancel: CancellationToken,
    services: &ProfileLookup,
) {
    let mut has_keys = false;
    let mut schedule = ProfileKeySchedule::default();
    loop {
        if cancel.is_cancelled() {
            mark_keys_ready(&shared);
            return;
        }
        match services.profile_keys().await {
            Ok(keys) => {
                if shared.profile_keys.replace(&keys) {
                    let players = shared.players.lock().expect("玩家表的锁不应该中毒");
                    shared.refresh_status(&players);
                    has_keys = true;
                } else {
                    warn!(
                        "discarding Mojang profile keys because one of them is not an RSA public key"
                    );
                }
            }
            Err(error) => {
                warn!(%error, "could not fetch Mojang profile keys; will retry");
            }
        };
        // 上次的结果还在时，刷新失败也沿用一天的间隔。
        // Cached results keep the daily refresh interval even after a failed request.
        let delay = if has_keys {
            schedule.after_success()
        } else {
            schedule.after_failure()
        };
        mark_keys_ready(&shared);
        let stop = tokio::select! {
            () = cancel.cancelled() => true,
            () = tokio::time::sleep(delay) => false,
        };
        if stop {
            return;
        }
    }
}

/// 把进程能打开的文件数提到够用。macOS 从访达和终端启动只给 256 个，Linux 多为 1024：
/// 三个维度的区域文件缓存加上玩家连接会超过它，之后存盘和进服全部失败。
///
/// Raise how many files the process may open. macOS grants 256 to programs started
/// from Finder or a terminal and Linux usually 1024; the region-file caches of three
/// dimensions plus the player connections exceed that, after which every save and
/// join fails.
#[cfg(unix)]
fn raise_open_file_limit() {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    let limit = getrlimit(Resource::Nofile);
    let Some(current) = limit.current else {
        return;
    };
    // 硬上限写着无限时，macOS 仍按 `kern.maxfilesperproc` 拒绝过大的值，所以逐档往下试。
    // With an unlimited hard limit macOS still rejects values above
    // `kern.maxfilesperproc`, so smaller steps are tried in turn.
    for wanted in [65_536, 10_240, 4_096] {
        let wanted = limit.maximum.map_or(wanted, |maximum| maximum.min(wanted));
        if wanted <= current {
            break;
        }
        let raised = Rlimit {
            current: Some(wanted),
            maximum: limit.maximum,
        };
        if setrlimit(Resource::Nofile, raised).is_ok() {
            return;
        }
    }
    if current < 1_024 {
        tracing::warn!(
            limit = current,
            "the open file limit is low and could not be raised; saving may fail in large worlds"
        );
    }
}

#[cfg(not(unix))]
fn raise_open_file_limit() {}

/// 服务端能用的内存：机器内存，容器里再按 cgroup 限制收紧；查不到是 0。
///
/// Memory available to the server: the machine's, tightened by a cgroup limit; 0 if unknown.
fn usable_memory() -> u64 {
    let Ok(mut system) = sysinfo::System::new() else {
        return 0;
    };
    system.refresh_memory();
    let total = system.total_memory();
    system
        .cgroup_limits()
        .map_or(total, |limits| limits.total_memory.min(total))
}

fn world_config(config: &ServerConfig, server_icon: Option<Arc<[u8]>>) -> WorldConfig {
    WorldConfig {
        view_distance: i32::from(config.view_distance),
        max_players: i32::try_from(config.max_players).unwrap_or(i32::MAX),
        online_mode: config.online_mode,
        enforce_secure_profile: config.enforce_secure_profile,
        admin: AdminSnapshot::default(),
        entity_threads: config.entity_threads,
        max_entity_collisions: config.max_entity_collisions,
        mob_throttle_distance: config.mob_throttle_distance,
        mob_sleep_distance: config.mob_sleep_distance,
        mob_wakeups_scale: config.mob_wakeups_scale,
        mob_pathfinding_phase: config.mob_pathfinding_phase,
        mob_pathfinding_budget: config.mob_pathfinding_budget,
        mob_pathfinding_fail_cooldown: config.mob_pathfinding_fail_cooldown,
        villager_lobotomize: config.villager_lobotomize,
        villager_lobotomize_interval: config.villager_lobotomize_interval,
        villager_lobotomize_wait_trade_lock: config.villager_lobotomize_wait_trade_lock,
        villager_sleep_brain_interval: config.villager_sleep_brain_interval,
        redstone_cache: config.redstone_cache,
        chunk_worker_threads: config.chunk_worker_threads,
        worldgen_cache: config.worldgen_cache,
        spawn_per_player_cap: config.spawn_per_player_cap,
        mail_budget: config.mail_budget,
        // `bamboo.toml` 的 `director_mode`，缺省 `thread`；没有计算池时世界按 `tick` 跑，
        // `tick` 的行为与没有这个开关时逐字节一致。
        // `director_mode` from `bamboo.toml`, default `thread`; without a compute
        // pool the world runs it as `tick`, which is byte-identical to not having
        // the switch.
        director_mode: config.director_mode,
        island_threads: config.island_threads,
        islands: config.islands,
        island_dead_timeout: config.island_dead_timeout,
        world_dir: config.world_dir.clone(),
        chunks_checked: false,
        world_gen: config.world_gen.clone(),
        initial_data_packs: config.initial_data_packs.clone(),
        world_preset: config.world_preset.clone(),
        warm_up_worldgen: true,
        spawn_radius: config.spawn_radius,
        broadcast_console_to_ops: config.broadcast_console_to_ops,
        properties: config.properties,
        // 压测钩子由 `mc-bamboo-loadtest serve` 在起服前装好；正式服务端是 `None`。
        bench: mc_bamboo_game::bench::installed(),
        server_data: Some(mc_bamboo_game::JoinServerData {
            motd: config.motd.clone(),
            icon: server_icon,
        }),
        dev_restart: None,
    }
}

/// 消费世界线程发布的名单变更：先在专门的线程上写盘，再更新登录用的快照。
/// `/whitelist reload` 在这里读盘，结果用 `Inbound` 送回世界线程。
fn spawn_admin_writer(shared: Arc<Shared>, receiver: Receiver<AdminMessage>, inbox: InboundSender) {
    // 这条线程只读写名单文件和 `server.properties`，不读标签也不读启动表，所以不绑定。
    // This thread only reads and writes the list files and `server.properties`; it reads
    // neither tags nor startup registries and binds nothing.
    thread::Builder::new()
        .name("bamboo-admin-lists".to_owned())
        .spawn(move || {
            while let Ok(message) = receiver.recv() {
                match message {
                    AdminMessage::Update(update) => {
                        *shared.admin.write().expect("管理名单的锁不应该中毒") =
                            Arc::new(update.snapshot.clone());
                        shared.lists.save(&update.snapshot, update.changes);
                    }
                    AdminMessage::SaveUserCache(entries) => {
                        shared.lists.save_user_cache(&entries);
                    }
                    AdminMessage::ReloadWhitelist => {
                        let entries = shared.lists.load_whitelist();
                        let _ = inbox.send(Inbound::WhitelistReload(WhitelistReload { entries }));
                    }
                    AdminMessage::StoreProperty { key, value } => {
                        store_property(&shared.config, key, &value);
                        shared.note_in_use(key, value);
                    }
                    AdminMessage::Network(settings) => {
                        let heartbeat = settings.heartbeat;
                        let before = shared.take_up(settings);
                        shared.invalidate_status();
                        if before.heartbeat != heartbeat
                            && let Some(hub) = &shared.management
                        {
                            hub.set_heartbeat(heartbeat);
                        }
                    }
                }
            }
        })
        .expect("写盘线程应该能启动");
}

/// 官方 `Settings.update`：命令改了会持久化的项时重写 `server.properties`。
/// 嵌入用法没有配置文件目录，不写。
///
/// Official `Settings.update`: rewrite `server.properties` when a command changed a
/// persisted entry. Embedded use has no config directory and writes nothing.
fn store_property(config: &ServerConfig, key: &str, value: &str) {
    let Some(directory) = &config.properties_directory else {
        return;
    };
    if let Err(error) = crate::config_files::store_property(directory, key, value) {
        warn!(%error, key, "could not write server.properties back");
    }
}

/// 在专门的线程上运行世界。线程因为任何原因结束时 `stopped` 都会被取消，取消之前
/// 停下来的结果已经写进 `outcome`。
///
/// 世界线程 panic 之后状态可能已经不一致，所以不重启，走关闭流程。
///
/// Run the world on its own thread. `stopped` is cancelled however the thread ends, after
/// `outcome` has been set. A panicked world is not restarted: its state may be inconsistent.
fn spawn_world(
    world: impl FnOnce(InboundReceiver) -> WorldStop + Send + 'static,
    inbox: InboundReceiver,
    stopped: CancellationToken,
    outcome: Arc<OnceLock<WorldStop>>,
) -> io::Result<()> {
    // 世界线程自己绑：`World::build` 开完档就绑上这个世界的标签和启动表，`World::run`
    // 一直绑到关服。
    // The world thread binds for itself: `World::build` binds this world's tags and startup
    // registries once the save is open, and `World::run` keeps them bound until shutdown.
    thread::Builder::new()
        .name(WORLD_THREAD_NAME.to_owned())
        .stack_size(mc_bamboo_game::WORLD_THREAD_STACK)
        .spawn(move || {
            let _stopped = stopped.drop_guard();
            let stop = catch_unwind(AssertUnwindSafe(|| world(inbox))).unwrap_or_else(|panic| {
                error!(
                    reason = panic_message(panic.as_ref()),
                    "the world thread panicked, shutting down"
                );
                WorldStop::Failed
            });
            let _ = outcome.set(stop);
        })?;
    Ok(())
}

fn panic_message(panic: &(dyn Any + Send)) -> &str {
    panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("unknown panic")
}

#[cfg(test)]
mod tests {
    use std::{future::pending, sync::Barrier, time::Duration};

    use mc_bamboo_auth::Profile;
    use mc_bamboo_data::packets::{configuration, login, play};
    use mc_bamboo_protocol::{
        PROTOCOL_VERSION,
        codec::{Reader, write_string, write_uuid, write_varint},
        frame::{MAX_FRAME_LEN, find_frame},
        packet::{ClientboundPacket, play::Disconnect},
        text::Component,
    };
    use serde_json::Value;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
        sync::oneshot,
    };

    use super::*;
    use crate::{connection::MAX_QUEUED_BYTES, players::PlayerSession};
    use mc_bamboo_game::Outgoing;

    const DEADLINE: Duration = Duration::from_secs(5);

    /// 行为准则按客户端语言（不分大小写）找，找不到用 `en_us`，再没有用第一份；没开时没有。
    ///
    /// The code of conduct is looked up by the client's language (case-insensitively), then
    /// `en_us`, then the first one; there is none when it is off.
    #[test]
    fn the_code_of_conduct_falls_back_to_en_us_then_the_first_text() {
        let frame = |text: &str| {
            let mut frame = Vec::new();
            append_frame(&mut frame, &CodeOfConduct { text }).unwrap();
            frame
        };
        let with = |texts: &[(&str, &str)]| {
            PreEncodedResponses::new(&ServerConfig {
                code_of_conduct: texts
                    .iter()
                    .map(|(language, text)| ((*language).to_owned(), (*text).to_owned()))
                    .collect(),
                ..ServerConfig::default()
            })
            .unwrap()
        };
        assert_eq!(with(&[]).code_of_conduct("en_us"), None);
        let both = with(&[("de_de", "D"), ("en_us", "E")]);
        assert_eq!(both.code_of_conduct("De_DE"), Some(frame("D").as_slice()));
        assert_eq!(both.code_of_conduct("ja_jp"), Some(frame("E").as_slice()));
        let no_english = with(&[("fr_fr", "F"), ("de_de", "D")]);
        assert_eq!(
            no_english.code_of_conduct("ja_jp"),
            Some(frame("F").as_slice())
        );
    }

    /// 这里的连接只检查进出游戏之外的部分，所以关掉压缩；
    /// 压缩由 `tests/` 里的客户端覆盖。
    async fn test_server() -> (Server, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let config = ServerConfig {
            compression_threshold: -1,
            ..ServerConfig::default()
        };
        let server = Server::new(listener, config).unwrap();
        (server, address)
    }

    #[tokio::test]
    async fn management_socket_authenticates_before_dispatch_and_streams_notifications() {
        check_management_socket(crate::ManagementConfig {
            tls_enabled: false,
            port: 39251,
            ..Default::default()
        })
        .await;
    }

    #[tokio::test]
    async fn management_tls_authenticates_and_serves_requests() {
        check_management_socket(crate::ManagementConfig {
            tls_enabled: true,
            port: 39253,
            keystore: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/localhost.p12").into(),
            keystore_password: "test-only".into(),
            ..Default::default()
        })
        .await;
    }

    async fn check_management_socket(mut cfg: crate::ManagementConfig) {
        cfg.host = "127.0.0.1".into();
        let listener = TcpListener::bind((cfg.host.as_str(), cfg.port as u16 - 1))
            .await
            .unwrap();
        let config = ServerConfig {
            management: Some(Box::new(cfg.clone())),
            ..Default::default()
        };
        let server = Server::new(listener, config).unwrap();
        let tasks = TaskTracker::new();
        let stop = CancellationToken::new();
        crate::management::start(&server.shared, &tasks, stop.clone())
            .await
            .unwrap();
        let hub = server.shared.management.as_ref().unwrap();
        let _service = hub.service();
        timeout(DEADLINE, async {
            let socket = TcpStream::connect((cfg.host.as_str(), cfg.port as u16))
                .await
                .unwrap();
            if cfg.tls_enabled {
                let cert = native_tls::Certificate::from_der(include_bytes!(
                    "../tests/fixtures/localhost.der"
                ))
                .unwrap();
                let connector = native_tls::TlsConnector::builder()
                    .disable_built_in_roots(true)
                    .add_root_certificate(cert)
                    .build()
                    .unwrap();
                let socket = tokio_native_tls::TlsConnector::from(connector)
                    .connect("localhost", socket)
                    .await
                    .unwrap();
                management_exchange(socket, &server, &cfg.secret).await;
            } else {
                management_exchange(socket, &server, &cfg.secret).await;
            }
        })
        .await
        .unwrap();
        stop.cancel();
        tasks.close();
        tasks.wait().await;
    }

    async fn management_exchange(
        mut socket: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
        server: &Server,
        secret: &str,
    ) {
        async fn read_text(socket: &mut (impl tokio::io::AsyncRead + Unpin)) -> Value {
            assert_eq!(socket.read_u8().await.unwrap(), 129);
            let len = match socket.read_u8().await.unwrap() {
                126 => socket.read_u16().await.unwrap() as usize,
                n @ 0..=125 => n as usize,
                n => panic!("unexpected frame length {n}"),
            };
            let mut frame = vec![0; len];
            socket.read_exact(&mut frame).await.unwrap();
            serde_json::from_slice(&frame).unwrap()
        }
        async fn send(socket: &mut (impl tokio::io::AsyncWrite + Unpin), request: &[u8]) {
            socket
                .write_all(&[129, 128 | request.len() as u8, 0, 0, 0, 0])
                .await
                .unwrap();
            socket.write_all(request).await.unwrap();
        }
        let upgrade = format!(
            "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
            Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\
            Authorization: Bearer {secret}\r\n\r\n"
        );
        socket.write_all(upgrade.as_bytes()).await.unwrap();
        let mut data = Vec::new();
        while !data.ends_with(b"\r\n\r\n") {
            data.push(socket.read_u8().await.unwrap());
        }
        assert!(data.starts_with(b"HTTP/1.1 101"));
        send(
            &mut socket,
            br#"{"jsonrpc":"2.0","id":4,"method":"rpc.discover"}"#,
        )
        .await;
        let discovery = read_text(&mut socket).await;
        assert_eq!(discovery["id"], 4);
        assert_eq!(discovery["jsonrpc"], "2.0");
        assert_eq!(discovery["result"]["methods"].as_array().unwrap().len(), 89);
        send(
            &mut socket,
            br#"{"jsonrpc":"2.0","id":5,"method":"players"}"#,
        )
        .await;
        let request = loop {
            if let Some(message) = server.inbox.try_recv() {
                break message.message;
            }
            tokio::task::yield_now().await;
        };
        let Inbound::Management(request) = request else {
            panic!("管理请求")
        };
        assert_eq!(request.method, "players");
        (request.reply)(Ok(json!([])));
        assert_eq!(
            read_text(&mut socket).await,
            json!({"id":5,"jsonrpc":"2.0","result":[]})
        );
        server.shared.management.as_ref().unwrap().activity();
        assert_eq!(
            read_text(&mut socket).await,
            json!({"jsonrpc":"2.0","method":"minecraft:notification/server/activity"})
        );
    }

    fn frame(payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        write_varint(&mut out, payload.len() as i32);
        out.extend_from_slice(payload);
        out
    }

    /// 读到指定 ID 的帧，返回 ID 之后的内容。
    async fn read_until(stream: &mut TcpStream, buffer: &mut Vec<u8>, id: i32) -> Vec<u8> {
        loop {
            while let Some(bounds) = find_frame(buffer, MAX_FRAME_LEN).unwrap() {
                let end = bounds.header_len + bounds.payload_len;
                let payload = buffer[bounds.header_len..end].to_vec();
                buffer.drain(..end);
                let mut reader = Reader::new(&payload);
                if reader.varint().unwrap() == id {
                    return reader.rest().to_vec();
                }
            }
            let read = stream.read_buf(buffer).await.unwrap();
            assert_ne!(read, 0, "server closed the connection before the frame");
        }
    }

    /// 走完登录和配置，这时服务端会发 `Join` 给世界线程。
    async fn join(stream: &mut TcpStream, buffer: &mut Vec<u8>) {
        let mut handshake = vec![0x00];
        write_varint(&mut handshake, PROTOCOL_VERSION);
        write_string(&mut handshake, "localhost");
        handshake.extend_from_slice(&25565u16.to_be_bytes());
        write_varint(&mut handshake, 2);
        stream.write_all(&frame(&handshake)).await.unwrap();

        let mut hello = vec![login::serverbound::HELLO as u8];
        write_string(&mut hello, "Kitten");
        write_uuid(&mut hello, Uuid::nil());
        stream.write_all(&frame(&hello)).await.unwrap();

        read_until(stream, buffer, login::clientbound::LOGIN_FINISHED).await;
        let acknowledged = [login::serverbound::LOGIN_ACKNOWLEDGED as u8];
        stream.write_all(&frame(&acknowledged)).await.unwrap();

        let known_packs = configuration::clientbound::SELECT_KNOWN_PACKS;
        read_until(stream, buffer, known_packs).await;
        let mut packs = vec![configuration::serverbound::SELECT_KNOWN_PACKS as u8];
        write_varint(&mut packs, 1);
        write_string(&mut packs, "minecraft");
        write_string(&mut packs, "core");
        write_string(&mut packs, GAME_VERSION);
        stream.write_all(&frame(&packs)).await.unwrap();

        let finish = configuration::clientbound::FINISH_CONFIGURATION;
        read_until(stream, buffer, finish).await;
        let finished = [configuration::serverbound::FINISH_CONFIGURATION as u8];
        stream.write_all(&frame(&finished)).await.unwrap();
    }

    #[tokio::test]
    async fn stopped_token_fires_after_a_panic_and_after_a_normal_end() {
        let (_sender, inbox) = mc_bamboo_game::inbound_channel();
        let stopped = CancellationToken::new();
        let outcome = Arc::new(OnceLock::new());
        spawn_world(
            |_inbox| panic!("世界线程的测试 panic"),
            inbox,
            stopped.clone(),
            outcome.clone(),
        )
        .unwrap();
        timeout(DEADLINE, stopped.cancelled())
            .await
            .expect("线程 panic 后要通知服务端");
        assert_eq!(outcome.get(), Some(&WorldStop::Failed));

        let (_sender, inbox) = mc_bamboo_game::inbound_channel();
        let stopped = CancellationToken::new();
        let outcome = Arc::new(OnceLock::new());
        spawn_world(
            |_inbox| WorldStop::Unsaved,
            inbox,
            stopped.clone(),
            outcome.clone(),
        )
        .unwrap();
        timeout(DEADLINE, stopped.cancelled())
            .await
            .expect("线程结束后要通知服务端");
        assert_eq!(outcome.get(), Some(&WorldStop::Unsaved));
    }

    #[test]
    fn panic_message_reads_both_payload_types() {
        let text: Box<dyn Any + Send> = Box::new("boom");
        assert_eq!(panic_message(text.as_ref()), "boom");

        let formatted: Box<dyn Any + Send> = Box::new(format!("boom {}", 1));
        assert_eq!(panic_message(formatted.as_ref()), "boom 1");

        let other: Box<dyn Any + Send> = Box::new(1);
        assert_eq!(panic_message(other.as_ref()), "unknown panic");
    }

    #[tokio::test]
    async fn accept_loop_stops_when_the_world_thread_ends() {
        let (server, address) = test_server().await;

        let stop = timeout(
            DEADLINE,
            server.run_with_world(|_inbox| panic!("世界线程的测试 panic"), pending()),
        )
        .await
        .expect("世界线程结束后服务端要停下来");

        assert_eq!(stop, WorldStop::Failed);
        assert!(TcpStream::connect(address).await.is_err());
    }

    #[tokio::test]
    async fn players_are_told_why_when_the_world_thread_dies() {
        let (server, address) = test_server().await;
        let world = |inbox: InboundReceiver| {
            for message in inbox {
                if matches!(message, Inbound::Join(_)) {
                    panic!("世界线程的测试 panic");
                }
            }
        };
        let running = tokio::spawn(server.run_with_world(world, pending()));

        let mut stream = TcpStream::connect(address).await.unwrap();
        let mut buffer = Vec::new();
        timeout(DEADLINE, async {
            join(&mut stream, &mut buffer).await;
            let body = read_until(&mut stream, &mut buffer, play::clientbound::DISCONNECT).await;
            let reason = Component::translate("multiplayer.disconnect.server_shutdown", []);
            let mut expected = Vec::new();
            Disconnect { reason: &reason }.write_body(&mut expected);
            assert_eq!(body, expected);
        })
        .await
        .expect("连接任务要补发断开原因");

        drop(stream);
        timeout(DEADLINE, running)
            .await
            .expect("世界线程结束后服务端要停下来")
            .unwrap();
    }

    /// 世界线程卡住了：不处理任何消息，直到 `release` 被丢掉。
    fn stalled_world() -> (
        mpsc::Sender<()>,
        impl FnOnce(InboundReceiver) + Send + 'static,
    ) {
        let (release, released) = mpsc::channel::<()>();
        let world = move |inbox: InboundReceiver| {
            let _ = released.recv();
            drop(inbox);
        };
        (release, world)
    }

    #[tokio::test]
    async fn requests_over_the_quota_disconnect_the_player() {
        let (server, address) = test_server().await;
        let (release, world) = stalled_world();
        let running = tokio::spawn(server.run_with_world(world, pending()));

        let mut stream = TcpStream::connect(address).await.unwrap();
        let mut buffer = Vec::new();
        join(&mut stream, &mut buffer).await;

        // 世界线程不处理消息，所以配额只出不进，第 4097 条超过上限。
        let status_only = frame(&[play::serverbound::MOVE_PLAYER_STATUS_ONLY as u8, 0x01]);
        stream.write_all(&status_only.repeat(4097)).await.unwrap();

        let body = timeout(
            DEADLINE,
            read_until(&mut stream, &mut buffer, play::clientbound::DISCONNECT),
        )
        .await
        .expect("超过配额的玩家要被断开");
        let reason = Component::translate("disconnect.exceeded_packet_rate", []);
        let mut expected = Vec::new();
        Disconnect { reason: &reason }.write_body(&mut expected);
        assert_eq!(body, expected);

        drop(release);
        drop(stream);
        timeout(DEADLINE, running).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn quota_does_not_count_packets_the_world_never_sees() {
        let (server, address) = test_server().await;
        let (release, world) = stalled_world();
        let running = tokio::spawn(server.run_with_world(world, pending()));

        let mut stream = TcpStream::connect(address).await.unwrap();
        let mut buffer = Vec::new();
        join(&mut stream, &mut buffer).await;

        // 没解码、也不会进世界线程的包。`client_tick_end` 现在要转发给世界。
        //
        // An undecoded packet that never reaches the world. `client_tick_end` is forwarded now.
        let ignored = frame(&[0x7f]);
        stream.write_all(&ignored.repeat(5000)).await.unwrap();

        // 连接任务还在正常工作：不进配额的包不影响 ping 的回应。
        let mut ping = vec![play::serverbound::PING_REQUEST as u8];
        ping.extend_from_slice(&7i64.to_be_bytes());
        stream.write_all(&frame(&ping)).await.unwrap();
        let body = timeout(
            DEADLINE,
            read_until(&mut stream, &mut buffer, play::clientbound::PONG_RESPONSE),
        )
        .await
        .expect("连接任务自己回 ping，不用等世界线程");
        assert_eq!(body, 7i64.to_be_bytes());

        drop(release);
        drop(stream);
        timeout(DEADLINE, running).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn keep_alive_does_not_depend_on_the_world_thread() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let config = ServerConfig {
            keep_alive_interval: Duration::from_millis(50),
            compression_threshold: -1,
            ..ServerConfig::default()
        };
        let server = Server::new(listener, config).unwrap();
        let (release, world) = stalled_world();
        let running = tokio::spawn(server.run_with_world(world, pending()));

        let mut stream = TcpStream::connect(address).await.unwrap();
        let mut buffer = Vec::new();
        join(&mut stream, &mut buffer).await;

        for _ in 0..3 {
            let id = timeout(
                DEADLINE,
                read_until(&mut stream, &mut buffer, play::clientbound::KEEP_ALIVE),
            )
            .await
            .expect("世界线程卡住时心跳照常");
            let mut answer = vec![play::serverbound::KEEP_ALIVE as u8];
            answer.extend_from_slice(&id);
            stream.write_all(&frame(&answer)).await.unwrap();
        }

        drop(release);
        drop(stream);
        timeout(DEADLINE, running).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn outbound_overflow_aborts_the_connection_without_a_farewell() {
        let (server, address) = test_server().await;
        let world = |inbox: InboundReceiver| {
            let mut sinks = Vec::new();
            for message in inbox {
                match message {
                    Inbound::Join(mut request) => {
                        assert!(
                            !request
                                .sink
                                .send(Outgoing::from_raw(vec![0; MAX_QUEUED_BYTES + 1]))
                        );
                        sinks.push(request.sink);
                    }
                    Inbound::Shutdown => return,
                    _ => {}
                }
            }
        };
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let running = tokio::spawn(server.run_with_world(world, async {
            let _ = stopped.await;
        }));

        let mut stream = TcpStream::connect(address).await.unwrap();
        let mut buffer = Vec::new();
        join(&mut stream, &mut buffer).await;

        // 连接马上结束，队列里排着的东西都不写，也没有断开包。
        let mut rest = Vec::new();
        timeout(DEADLINE, stream.read_to_end(&mut rest))
            .await
            .expect("积压超过上限的连接要立刻中止")
            .ok();
        assert!(rest.is_empty());

        drop(stop);
        timeout(DEADLINE, running).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn stopping_does_not_wait_forever_for_a_stuck_world_thread() {
        let (server, address) = test_server().await;
        let (release, world) = stalled_world();
        let (stop, stopped) = oneshot::channel::<()>();
        let running = tokio::spawn(server.run_with_world(world, async {
            let _ = stopped.await;
        }));

        let mut stream = TcpStream::connect(address).await.unwrap();
        let mut buffer = Vec::new();
        join(&mut stream, &mut buffer).await;
        drop(stop);

        // 世界线程发不了断开包，这时要靠连接任务补发。
        let body = timeout(
            DEADLINE,
            read_until(&mut stream, &mut buffer, play::clientbound::DISCONNECT),
        )
        .await
        .expect("世界线程卡死时玩家也要知道服务端关了");
        let reason = Component::translate("multiplayer.disconnect.server_shutdown", []);
        let mut expected = Vec::new();
        Disconnect { reason: &reason }.write_body(&mut expected);
        assert_eq!(body, expected);

        drop(stream);
        timeout(DEADLINE, running)
            .await
            .expect("世界线程卡死时关闭流程也要结束")
            .unwrap();
        drop(release);
    }

    /// F5：放宽测试上限之后，关服会一直等世界线程「存完」再返回，
    /// 不会被 200ms 的兜底超时砍掉。
    /// F5: with a widened test cap, shutdown waits for the world's slow save
    /// instead of cutting it off at the 200ms fallback.
    #[tokio::test]
    async fn widened_stop_timeout_waits_for_a_slow_save() {
        let (mut server, _address) = test_server().await;
        server.set_world_stop_timeout(Duration::from_secs(5));
        let (stop, stopped) = oneshot::channel::<()>();
        let started = std::time::Instant::now();
        let running = tokio::spawn(server.run_with_world(
            |inbox: InboundReceiver| {
                for message in inbox {
                    if matches!(message, Inbound::Shutdown) {
                        // 模拟一次慢存盘（编码 + flush），比 200ms 兜底长。
                        std::thread::sleep(Duration::from_millis(400));
                        return;
                    }
                }
            },
            async {
                let _ = stopped.await;
            },
        ));
        drop(stop);
        timeout(DEADLINE, running)
            .await
            .expect("the server must stop")
            .unwrap();
        assert!(
            started.elapsed() >= Duration::from_millis(350),
            "shutdown must wait for the world to finish saving, not cut it off"
        );
    }

    /// F5：第二次停止（桌面端再按一次）能取消等待，强制退出。
    /// F5: a second stop request cancels the wait to force quit.
    #[tokio::test]
    async fn force_stop_cancels_the_wait() {
        let (server, _address) = test_server().await;
        let handle = server.handle();
        assert!(!server.shared.force_stop.is_cancelled());
        handle.force_stop();
        assert!(server.shared.force_stop.is_cancelled());
    }

    /// 桌面端的命令输入栏：句柄送进来的一行和 stdin 读到的一样交给世界线程。
    /// The desktop command bar: a line sent through the handle reaches the world
    /// thread just like one read from stdin.
    #[tokio::test]
    async fn console_commands_from_the_handle_reach_the_world_thread() {
        let (server, _address) = test_server().await;
        let handle = server.handle();
        assert!(handle.console_command("say hi\n"));
        assert!(matches!(
            server.inbox.recv().unwrap().message,
            Inbound::ConsoleCommand(command) if command == "say hi"
        ));
        drop(server);
        assert!(!handle.console_command("list"));
    }

    /// 服务器列表响应里的在线人数。
    fn online_in_status(shared: &Shared) -> i64 {
        let frame = shared.status_frame();
        let bounds = find_frame(&frame, MAX_FRAME_LEN).unwrap().unwrap();
        let mut reader = Reader::new(&frame[bounds.header_len..]);
        reader.varint().unwrap();
        let status: Value = serde_json::from_str(reader.string(32767).unwrap()).unwrap();
        status["players"]["online"].as_i64().unwrap()
    }

    /// 插件从名单里隐掉的人，服务器列表和查询协议里都没有。
    /// Players a plugin hides from lists are absent from the server list and the query protocol.
    #[tokio::test]
    async fn players_hidden_from_lists_are_not_counted_or_named() {
        let (server, _) = test_server().await;
        let shared = &server.shared;
        let mut sessions = Vec::new();
        for name in ["Alice", "Bob"] {
            let profile = Profile {
                uuid: Uuid::new_v4(),
                name: name.to_owned(),
                properties: Vec::new(),
            };
            let session = PlayerSession::join(shared, profile, false).await;
            let session = session.expect("进得来");
            shared.set_player_listing(session.uuid, true);
            sessions.push(session);
        }
        assert_eq!(online_in_status(shared), 2);
        shared.set_unlisted(HashSet::from([sessions[0].uuid]));
        assert_eq!(online_in_status(shared), 1);
        let frame = String::from_utf8_lossy(&shared.status_frame()).into_owned();
        assert!(frame.contains("Bob") && !frame.contains("Alice"));
        assert_eq!(
            (shared.query_count(), shared.query_names()),
            (1, vec!["Bob".to_owned()])
        );
        // 满员照真的人数算。 / The player limit still counts everyone.
        assert_eq!(shared.online_count(), 2);
        shared.set_unlisted(HashSet::new());
        assert_eq!((online_in_status(shared), shared.query_count()), (2, 2));
    }

    /// 修好之前这里大约每 20 轮就有一轮留下错的人数，所以 5000 轮足够抓到它。
    #[tokio::test]
    async fn status_is_not_left_stale_when_players_leave_together() {
        const ROUNDS: usize = 5000;
        let (server, _) = test_server().await;
        let barrier = Arc::new(Barrier::new(2));

        let players = ["Alice", "Bob"].map(|name| {
            let shared = Arc::clone(&server.shared);
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap();
                let uuid = Uuid::new_v4();
                let mut stale_rounds = 0;
                for _ in 0..ROUNDS {
                    let session = runtime
                        .block_on(PlayerSession::join(
                            &shared,
                            Profile {
                                uuid,
                                name: name.to_owned(),
                                properties: Vec::new(),
                            },
                            false,
                        ))
                        .unwrap();
                    barrier.wait();
                    drop(session);
                    barrier.wait();
                    stale_rounds += usize::from(online_in_status(&shared) != 0);
                    barrier.wait();
                }
                stale_rounds
            })
        });

        for player in players {
            assert_eq!(player.join().unwrap(), 0);
        }
    }

    #[tokio::test]
    async fn config_is_normalized_before_anyone_uses_it() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = ServerConfig {
            view_distance: 0,
            max_players: u32::MAX,
            ..ServerConfig::default()
        };

        let server = Server::new(listener, config).unwrap();

        let world = world_config(&server.shared.config, None);
        assert_eq!(world.view_distance, 2);
        assert_eq!(world.max_players, i32::MAX);
    }
    mod listing_tests;
    mod plugin_tests;
}
