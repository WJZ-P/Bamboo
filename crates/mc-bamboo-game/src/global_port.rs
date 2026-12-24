//! 岛对 `Global` 的写（岛的实施计划第 6 节第 5b 步）。
//!
//! 岛里读全局状态都读 [`GlobalView`](crate::global::GlobalView) 快照；要改全局状态时
//! 不直接拿 `&mut Global`，而是把改动做成一条 [`GlobalEffect`] 交给 [`GlobalPort`]：
//!
//! - **直接**模式在单岛齐步且可借用全局状态时当场应用改动并重发快照。
//! - **排队**模式用于多岛、分离执行或暂时不能借用全局状态的情况，主控在岛交回时
//!   按提交顺序应用队列中的改动。
//!
//! Islands read a [`GlobalView`](crate::global::GlobalView) snapshot and send
//! each [`GlobalEffect`] through a [`GlobalPort`].
//!
//! - **Direct** applies changes and republishes the snapshot immediately when
//!   one island runs in lockstep and can borrow global state.
//! - **Queued** collects changes for the master to apply in order at handback.
//!   Multiple islands, detached execution and unavailable global state use it.

use mc_bamboo_command::ParsedCommand;
use mc_bamboo_protocol::packet::play::GameMode;

use crate::{
    command::{
        CommandFn, CommandWorld, apply_global_action,
        borrow::{stays_on_island, store_stays_on_island},
        feedback,
        select::picked::{Picked, recall},
    },
    global::Global,
    inbound::PlayerId,
    region::Region,
    secure_chat::SessionUpdate,
};

/// 岛交给主控的一条全局改动。
///
/// One change to global state the island hands to the master.
pub(crate) enum GlobalEffect {
    PluginWorld(mc_bamboo_core::DimId, crate::plugin::WorldChange),
    PluginMessage {
        target: Option<PlayerId>,
        content: mc_bamboo_protocol::text::Component,
    },
    PluginKick {
        target: PlayerId,
        reason: mc_bamboo_protocol::text::Component,
    },
    /// 交给 `target` 所在的岛去做，他在哪儿由各岛自己认。
    /// Work for the island holding `target`; each island checks whether that is itself.
    PluginDeliver {
        target: PlayerId,
        task: crate::links::IslandTask,
    },
    PluginTicket(mc_bamboo_plugin::TicketChange),
    /// 圈区域、等区块、合着借岛。 / Regions, chunk waits and joint borrows.
    PluginRegion(crate::plugin::regions::Request),
    PluginRule {
        index: usize,
        value: String,
    },
    PluginSpawn(crate::world_state::RespawnData),
    PluginScoreboard(crate::scoreboard::plugin_api::Change),
    PluginBoss {
        owner: usize,
        id: String,
        change: crate::scoreboard::boss::Change,
        player: Option<PlayerId>,
    },
    PluginTabHeader {
        player: PlayerId,
        header: mc_bamboo_protocol::text::Component,
        footer: mc_bamboo_protocol::text::Component,
    },
    PluginTabName {
        player: PlayerId,
        name: Option<mc_bamboo_protocol::text::Component>,
    },
    /// 命令、隐身、名牌这些主控管的事。 / Commands, hiding and name tags, owned by the master.
    PluginServer(Box<crate::plugin::ServerChange>),
    PluginTask {
        at: i64,
        task: mc_bamboo_plugin::Scheduled,
    },
    /// 全局类命令（计划 4.4）：主控用权威的 `Global` 执行，失败反馈也在那时发出。
    /// 解析、签名校验和刷屏计数都已经在岛上做完。
    ///
    /// A global command (plan 4.4). The master runs it on the authoritative
    /// `Global` and reports a failure then. Parsing, signature checks and spam
    /// counting already happened on the island.
    Command {
        source: PlayerId,
        command: String,
        parsed: ParsedCommand,
        action: CommandFn,
    },
    /// 岛上跑的函数（或 `/execute` 链）里的一条全局类命令，连同排它时的来源（位置、朝向、
    /// 执行者、静默）。解析结果是共享的，排队不克隆。主控在交回时按提交顺序执行。
    ///
    /// One global command from a function (or `/execute` chain) run on an island, with
    /// the source it was queued under (position, rotation, executor, silence). The parse
    /// is shared, so queueing clones nothing. The master runs it in submission order at
    /// hand-back.
    Deferred {
        bound: crate::datapack::exec::Bound,
        command: crate::datapack::exec::SharedCommand,
        action: CommandFn,
        /// 链尾挂着 `store` 且结果以主控为准时的编号。主控跑完记下真实结果，给后面
        /// `pending` 相同的 [`GlobalEffect::Store`] 用。
        ///
        /// The token when a `store` needs the master's result. The master records
        /// the real result after running the command for the
        /// following [`GlobalEffect::Store`] with the same `pending`.
        token: Option<u64>,
        receiver: Option<crate::command_block::QueuedOutput>,
        /// 岛上试做时选中了谁，重做时照用。 / Whom the trial on the island selected.
        picked: Picked,
    },
    /// 岛上跑的 `/execute store` 的写回：命令、是它链上第几步、链尾的结果、写给谁。
    ///
    /// The write-back of an `/execute store` run on an island: the command, which step
    /// of its chain, the tail's outcome, and whom it goes to.
    Store {
        bound: crate::datapack::exec::Bound,
        command: crate::datapack::exec::SharedCommand,
        step: u32,
        outcome: crate::command::execute::Outcome,
        picked: Picked,
    },
    /// 客户端的 `set_game_rule` 包。权限已经在岛上查过。
    ///
    /// A client `set_game_rule` packet. The island already checked permission.
    GameRules {
        name: String,
        entries: Vec<(String, String)>,
    },
    /// Tab 名单里的游戏模式（`/gamemode`、F3+F4）。
    ///
    /// The game mode on the tab list (`/gamemode`, F3+F4).
    GameMode {
        player: PlayerId,
        mode: GameMode,
    },
    /// Tab 名单里的帽子层（客户端设置）。
    ///
    /// The hat layer on the tab list (client settings).
    Hat {
        player: PlayerId,
        show: bool,
    },
    /// Tab 名单里的签名聊天会话。
    ///
    /// The signed-chat session on the tab list.
    ChatSession {
        player: PlayerId,
        update: SessionUpdate,
    },
    /// 官方 `ServerPlayer.doTick` 的六个只读准则这一刻变了的值：岛算，主控写计分板。
    ///
    /// This tick's changed values of the six read-only criteria from official
    /// `ServerPlayer.doTick`: the island computes, the master writes the scoreboard.
    Criteria {
        name: String,
        changes: Vec<(usize, i32)>,
    },
    /// 被击杀生物按凶手队伍颜色获得的分数。 / A mob's score for its killer's team colour.
    TeamKillVictim {
        holder: crate::scoreboard::Holder,
        criterion: String,
    },
    /// 已销毁实体的持久 UUID。 / Persistent UUIDs of destroyed entities.
    RemoveEntityScores(Vec<[u8; 16]>),
    /// 转化中的计分板队伍移交。 / Scoreboard team transfers during conversion.
    ConvertTeamMembers(Vec<mc_bamboo_blocks::entity::store::TeamConversion>),
    /// 官方 `ServerPlayer.awardStat` / `resetStat` 和击杀、死亡事件对计分板的改动：
    /// 岛按发生顺序记下，主控找出用这些准则的目标写进去。
    ///
    /// The scoreboard changes of official `ServerPlayer.awardStat` / `resetStat` and of
    /// kill and death events: the island records them in order, the master writes the
    /// objectives that use those criteria.
    ScoreAwards {
        name: String,
        changes: Vec<(
            crate::item_use_stats::ScoreKey,
            crate::item_use_stats::ScoreChange,
        )>,
    },
    /// 玩家离开：广播「离开了游戏」。
    ///
    /// A player left: broadcast "left the game".
    LeaveMessage {
        player: PlayerId,
    },
    /// 向另一个岛上的在线主人投递宠物死亡消息。
    /// Deliver a pet's death message to its online owner on another island.
    OwnerDeathMessage {
        owner: uuid::Uuid,
        content: mc_bamboo_protocol::text::Component,
    },
    /// 玩家离开：从 Boss 栏和 Tab 名单里去掉。
    ///
    /// A player left: drop them from boss bars and the tab list.
    Left {
        player: PlayerId,
    },
    /// `WanderingTraderSpawner` 改过的存档计时（每 1200 刻一次）。
    ///
    /// The saved timer changed by `WanderingTraderSpawner` (once per 1200 ticks).
    WanderingTraderData(
        mc_bamboo_blocks::entity::mob::wandering_trader_spawner::WanderingTraderData,
    ),
    /// 主控选中的那次流浪商人刷出来了：概率重置。
    ///
    /// The wandering trader the master asked for has spawned: the chance is reset.
    WanderingTraderSpawned,
    /// 岛每刻算出的地图采样增量、失效展示框与玩家持有者同步；由主控合并进权威 [`MapStore`]
    /// 并给本岛玩家发包。
    ///
    /// Per-tick map delta (sampled pixels, stale frames, carrier markers) applied
    /// to the authoritative [`MapStore`] on the master.
    MapTick(crate::map::MapTickEffect),
    /// 合成器已取好编号的地图，按出货顺序提交。 / Maps in crafter output order.
    InsertMaps(Vec<(i32, std::sync::Arc<crate::map::MapItemSavedData>)>),
    /// 物品展示框按自身 `ServerEntity.tickCount % 10 == 0` 触发的地图广播。
    ///
    /// Framed-map 10-tick broadcast triggered by an item frame's `ServerEntity.tickCount`.
    FramedMapTick(crate::map::FramedMapTickEffect),
    /// 磁石 POI 变化和待查询的远处位置。
    /// Lodestone changes and the remote positions to check.
    Lodestones(crate::lodestone::Changes),
    /// 首次打开需要定位藏宝图的容器。 / A loot container that needs a treasure map.
    ExplorationChests(Vec<crate::exploration_map::chest::OpenChest>),
    /// 制图师需要搜索结构的报价。 / Cartographer offers that need a structure search.
    ExplorationTrades(Vec<crate::exploration_map::trade::OpenTrade>),
}

/// 主控应用一条改动时碰得到多远的玩家。
///
/// How far the master reaches for players when it applies a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Reach {
    /// 只写 `Global`、只给本岛玩家发包。
    ///
    /// Writes `Global` and sends to this island's players only.
    Island,
    /// 给别的岛上的玩家也发包，但不看他们：[`Borrow::Nobody`](crate::island::Borrow::Nobody)。
    ///
    /// Also sends to players of other islands but never looks at them:
    /// [`Borrow::Nobody`](crate::island::Borrow::Nobody).
    Links,
    /// 要看别的岛上的玩家（选择器、按名字找人、给 OP 的反馈）：
    /// [`Borrow::All`](crate::island::Borrow::All)。拿不准的归这里。
    ///
    /// Looks at players of other islands (selectors, lookups by name, feedback to ops):
    /// [`Borrow::All`](crate::island::Borrow::All). When in doubt, this one.
    Players,
}

impl GlobalEffect {
    /// 见 [`Reach`]。`region` 是交出这条改动的岛。
    ///
    /// See [`Reach`]; `region` is the island that handed the change over.
    pub(crate) fn reach(&self, region: &Region) -> Reach {
        match self {
            Self::PluginTask { .. }
            | Self::PluginTicket(_)
            | Self::PluginRegion(_)
            | Self::WanderingTraderData(_)
            | Self::WanderingTraderSpawned
            | Self::InsertMaps(_)
            | Self::MapTick(_)
            | Self::FramedMapTick(_)
            | Self::Lodestones(_)
            | Self::ExplorationChests(_)
            | Self::ExplorationTrades(_) => Reach::Island,
            // 分数和 Tab 名单的改动只广播编好的帧。
            // Score and tab-list changes only broadcast encoded frames.
            Self::Criteria { .. }
            | Self::ScoreAwards { .. }
            | Self::TeamKillVictim { .. }
            | Self::RemoveEntityScores(_)
            | Self::GameMode { .. }
            | Self::Hat { .. }
            | Self::ChatSession { .. }
            | Self::PluginDeliver { .. }
            | Self::PluginTabName { .. } => Reach::Links,
            Self::Deferred {
                bound,
                command,
                receiver: None,
                picked,
                ..
            } if stays_on_island(region, bound, command.parsed(), picked) => Reach::Links,
            Self::Store {
                bound,
                command,
                step,
                picked,
                ..
            } if store_stays_on_island(region, bound, command.parsed(), *step, picked) => {
                Reach::Links
            }
            _ => Reach::Players,
        }
    }

    /// 应用这条改动会不会动到计分板（目标、队伍或分数）。拿不准的算会。
    ///
    /// Whether applying this change may touch the scoreboard (objectives, teams or scores).
    /// When in doubt, yes.
    fn may_change_scoreboard(&self) -> bool {
        !matches!(
            self,
            Self::PluginTask { .. }
                | Self::PluginTicket(_)
                | Self::PluginRegion(_)
                | Self::WanderingTraderData(_)
                | Self::WanderingTraderSpawned
                | Self::InsertMaps(_)
                | Self::MapTick(_)
                | Self::FramedMapTick(_)
                | Self::Lodestones(_)
                | Self::ExplorationChests(_)
                | Self::ExplorationTrades(_)
                | Self::GameMode { .. }
                | Self::Hat { .. }
                | Self::ChatSession { .. }
                | Self::PluginDeliver { .. }
        )
    }
}

/// 去掉应用时什么都不会做的计分改动：没有目标在用的准则和统计，计分板上没有的实体。`board`
/// 是主控的权威副本，岛上的快照可能晚。前面留下了一条可能改计分板的改动（同一刻新建目标的
/// 函数命令）时，后面的都原样留着，由应用时按当时的计分板判断。
///
/// Drop score changes that applying would ignore: criteria and stats no objective uses, and
/// entities the scoreboard does not hold. `board` is the master's authoritative copy; an
/// island's snapshot may lag. After a kept change that may touch the scoreboard (a function
/// command creating an objective in the same tick) everything stays, and applying decides by
/// the scoreboard at that point.
pub(crate) fn skip_unused_scores(
    mut effects: Vec<GlobalEffect>,
    board: &crate::scoreboard::Scoreboard,
) -> Vec<GlobalEffect> {
    let mut settled = true;
    effects.retain(|effect| {
        if !settled {
            return true;
        }
        let keep = match effect {
            GlobalEffect::Criteria { changes, .. } => board.tracks_criteria(changes),
            GlobalEffect::ScoreAwards { changes, .. } => !board.used_awards(changes).is_empty(),
            GlobalEffect::RemoveEntityScores(uuids) => uuids.iter().any(|uuid| {
                let mut buf = uuid::Uuid::encode_buffer();
                let id = uuid::Uuid::from_bytes(*uuid);
                board.has_holder(id.hyphenated().encode_lower(&mut buf))
            }),
            _ => true,
        };
        settled = !(keep && effect.may_change_scoreboard());
        keep
    });
    effects
}

/// 混合驱动下一条排着、还没落到权威副本上的函数写的先后：先按它是哪一刻的（主控的刻号），
/// 再按产生它的岛的编号（家岛是 0，在最前），最后按岛内的提交顺序。主控只按这个先后落地，
/// 和哪个岛先跑完无关。
///
/// The order of a function write held under the hybrid drive before it lands on the
/// authoritative copy: first the tick it belongs to (the master's tick number), then the
/// id of the island that produced it (home is 0, first), then the submission order within
/// the island. The master lands writes in this order only, whatever island finishes first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct HeldKey {
    pub(crate) tick: u64,
    pub(crate) island: mc_bamboo_world::director::RegionId,
    pub(crate) seq: u64,
}

/// 岛上函数（或 `/execute` 链）排的一条全局写：[`GlobalEffect::Deferred`] /
/// [`GlobalEffect::Store`] 的可克隆形式，混合驱动下按 [`HeldKey`] 排着等落地。
///
/// A global write queued by a function (or an `/execute` chain) on an island: the
/// clonable form of [`GlobalEffect::Deferred`] / [`GlobalEffect::Store`], held under the
/// hybrid drive until it lands in [`HeldKey`] order.
#[derive(Clone)]
pub(crate) enum FunctionWrite {
    Deferred {
        bound: crate::datapack::exec::Bound,
        command: crate::datapack::exec::SharedCommand,
        action: CommandFn,
        token: Option<u64>,
        receiver: Option<crate::command_block::QueuedOutput>,
        picked: Picked,
    },
    Store {
        bound: crate::datapack::exec::Bound,
        command: crate::datapack::exec::SharedCommand,
        step: u32,
        outcome: crate::command::execute::Outcome,
        picked: Picked,
    },
    /// 清掉离世实体的分数（[`GlobalEffect::RemoveEntityScores`]）：前面还排着写时跟在它们后面，
    /// 先清掉的话，那些写又会给它记上分数。
    ///
    /// Clear the scores of entities that are gone ([`GlobalEffect::RemoveEntityScores`]), kept
    /// behind writes still held: cleared first, those writes would give them scores again.
    RemoveScores(Vec<[u8; 16]>),
}

/// 一条排着的函数写和它的先后。
///
/// One held function write and its place in the order.
#[derive(Clone)]
pub(crate) struct HeldWrite {
    pub(crate) key: HeldKey,
    pub(crate) write: FunctionWrite,
}

impl FunctionWrite {
    /// 函数写取出来；别的改动原样放进 `rest`。`behind` 是这个岛前面还有写没落地。
    ///
    /// Take a function write out; any other change goes unchanged into `rest`. `behind` when
    /// earlier writes of this island have not landed.
    pub(crate) fn take(
        effect: GlobalEffect,
        rest: &mut Vec<GlobalEffect>,
        behind: bool,
    ) -> Option<Self> {
        match effect {
            GlobalEffect::RemoveEntityScores(uuids) if behind => Some(Self::RemoveScores(uuids)),
            GlobalEffect::Deferred {
                bound,
                command,
                action,
                receiver,
                picked,
                token,
            } => Some(Self::Deferred {
                bound,
                command,
                action,
                receiver,
                picked,
                token,
            }),
            GlobalEffect::Store {
                bound,
                command,
                step,
                outcome,
                picked,
            } => Some(Self::Store {
                bound,
                command,
                step,
                outcome,
                picked,
            }),
            other => {
                rest.push(other);
                None
            }
        }
    }

    pub(crate) fn into_effect(self) -> GlobalEffect {
        match self {
            Self::Deferred {
                bound,
                command,
                action,
                receiver,
                picked,
                token,
            } => GlobalEffect::Deferred {
                bound,
                command,
                action,
                receiver,
                picked,
                token,
            },
            Self::Store {
                bound,
                command,
                step,
                outcome,
                picked,
            } => GlobalEffect::Store {
                bound,
                command,
                step,
                outcome,
                picked,
            },
            Self::RemoveScores(uuids) => GlobalEffect::RemoveEntityScores(uuids),
        }
    }

    /// 在岛自己的快照上重做一遍（岛的一刻开头，对它自己还排着的写）：只动计分板 / 命令
    /// 存储的写进影子（`global::with_shadow`，包丢掉），让岛读得到自己前几刻的写，和这些写
    /// 已经落地时一样。方块和矿车对设置的试算也照做。
    ///
    /// Replay on the island's own snapshot (at the start of the island's tick, for its own
    /// writes still held): writes that touch only the scoreboard / command storage go into
    /// the shadow (`global::with_shadow`, packets dropped) so the island reads its own
    /// earlier writes as if they had landed. Replay block and cart settings previews too.
    pub(crate) fn replay(&self, region: &mut Region) {
        match self {
            Self::Deferred {
                bound,
                command,
                action,
                receiver,
                picked,
                ..
            } => {
                let parsed = command.parsed();
                if receiver.is_some()
                    && bound.source.dim.is_none_or(|dim| dim == region.dim)
                    && crate::command::previews_settings(parsed)
                {
                    crate::global::with_settings_shadow(region, |global, region| {
                        let world = &mut CommandWorld::single(region);
                        bound.enter(|| {
                            feedback::with_silence(true, || {
                                let _ = action(global, world, bound.id, parsed);
                            })
                        });
                    });
                } else if crate::command::replays_on_snapshot(parsed) {
                    crate::global::with_shadow(region, true, |global, region| {
                        let world = &mut CommandWorld::single(region);
                        let _ = recall(picked, || {
                            bound.enter(|| action(global, world, bound.id, parsed))
                        });
                    });
                }
            }
            Self::Store {
                bound,
                command,
                step,
                outcome,
                picked,
            } => {
                let parsed = command.parsed();
                crate::global::with_shadow(region, true, |global, region| {
                    let world = &mut CommandWorld::single(region);
                    bound.enter(|| {
                        crate::command::execute::apply_queued_store(
                            global, world, bound.id, parsed, *step, *outcome, picked,
                        );
                    });
                });
            }
            Self::RemoveScores(uuids) => {
                crate::global::with_shadow(region, true, |global, region| {
                    remove_scores(global, region, uuids);
                });
            }
        }
    }
}

/// 清掉这些实体的分数和队伍，返回有没有清掉什么。
/// Clear the scores and team membership of these entities; whether there were any.
fn remove_scores(global: &mut Global, region: &mut Region, uuids: &[[u8; 16]]) -> bool {
    let mut changed = false;
    for &uuid in uuids {
        let mut buf = uuid::Uuid::encode_buffer();
        let id = uuid::Uuid::from_bytes(uuid);
        let name = id.hyphenated().encode_lower(&mut buf);
        if global.scoreboard().has_holder(name) {
            let board = global.scoreboard_mut();
            board.reset_player(name, region);
            board.leave(name, region);
            changed = true;
        }
    }
    changed
}

/// 岛写全局状态的口子。
///
/// The island's port for writing global state.
pub(crate) enum GlobalPort<'a> {
    /// 当场应用。
    ///
    /// Apply at once.
    Direct(&'a mut Global),
    /// 攒起来，交回时应用。
    ///
    /// Keep for the hand-back.
    Queued(&'a mut Vec<GlobalEffect>),
}

impl GlobalPort<'_> {
    /// 提交一条改动。直接模式下当场应用；`region` 是发起改动的岛。
    ///
    /// Submit one change. Direct mode applies it at once; `region` is the
    /// submitting island.
    pub(crate) fn submit(&mut self, region: &mut Region, effect: GlobalEffect) {
        self.submit_in(&mut CommandWorld::single(region), effect);
    }

    /// 同 [`Self::submit`]，命令在主控借来的几个维度上执行时用。
    ///
    /// Like [`Self::submit`], for a command running on the dimensions the master lent.
    pub(crate) fn submit_in(&mut self, world: &mut CommandWorld<'_>, effect: GlobalEffect) {
        match self {
            Self::Direct(global) => apply(global, world, effect),
            Self::Queued(queue) => queue.push(effect),
        }
    }
}

/// 两种实现的选择。
///
/// Which implementation the world uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PortMode {
    Direct,
    /// 现在只有单元测试用；多岛上线（第 10 步）后运行时也用。
    ///
    /// Only unit tests use it for now; multi-island mode (step 10) will use it at run time.
    #[cfg_attr(not(test), allow(dead_code))]
    Queued,
}

impl PortMode {
    /// 世界缺省用直接实现。单元测试可以用 `BAMBOO_TEST_GLOBAL_PORT=queued` 让整套测试
    /// 改走排队实现（同 `BAMBOO_TEST_LOADED`，作用于整个测试进程）。
    ///
    /// The world uses the direct implementation. Unit tests can switch the whole
    /// test process to the queued one with `BAMBOO_TEST_GLOBAL_PORT=queued` (like
    /// `BAMBOO_TEST_LOADED`).
    pub(crate) fn default_for_world() -> Self {
        #[cfg(test)]
        if std::env::var("BAMBOO_TEST_GLOBAL_PORT").is_ok_and(|value| value == "queued") {
            return Self::Queued;
        }
        Self::Direct
    }
}

/// 主控按提交顺序应用岛交回的改动。
///
/// The master applies the island's handed-back changes in submission order.
pub(crate) fn apply_all(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    effects: Vec<GlobalEffect>,
) {
    // 岛上的函数排的命令（`Deferred` / `Store`）逐条只换计分板 / 命令存储的引用；整份快照
    // 在这一批改动应用完以后发布一次，不是每条一次。
    // Commands queued by functions on the island (`Deferred` / `Store`) only swap the
    // scoreboard / storage references one by one; the full snapshot is published once
    // after the whole batch, not once per command.
    let mut publish = false;
    for effect in effects {
        publish |= matches!(
            effect,
            GlobalEffect::Deferred { .. } | GlobalEffect::Store { .. }
        );
        apply(global, region, effect);
    }
    if publish {
        global.publish(region);
    }
}

/// 在权威的 `Global` 上应用一条改动，帧发给 `region` 的玩家。改了快照里的东西就重发快照。
///
/// 这是主控在执行：写给玩家的帧先投进岛的出站信箱，做完再由岛按顺序写进各自的缓冲
/// （岛的实施计划第 2 节第 28 行），齐步下时点和顺序都和直接写一样。
///
/// Apply one change to the authoritative `Global`, sending frames to `region`'s
/// players. Republish the snapshot when it covers what changed. This is the
/// master running: frames go to the island's outbound mailbox and the island
/// writes them in order when it is done (island plan, section 2, row 28), at
/// the same point and in the same order as direct writes in lockstep.
pub(crate) fn apply(global: &mut Global, region: &mut CommandWorld<'_>, effect: GlobalEffect) {
    region.links.open_mailbox();
    apply_on_master(global, region, effect);
    region.links.deliver_mailbox();
}

fn apply_on_master(global: &mut Global, region: &mut CommandWorld<'_>, effect: GlobalEffect) {
    match effect {
        GlobalEffect::PluginMessage { target, content } => {
            crate::plugin::deliver(region, target, &content)
        }
        GlobalEffect::PluginDeliver { task, .. } => {
            task(region);
            region.links.fan_out(|| task);
        }
        GlobalEffect::PluginKick { target, reason } => region.links.kick(target, &reason),
        GlobalEffect::PluginServer(_) => unreachable!("the master takes these before they land"),
        GlobalEffect::PluginWorld(dim, change) => change.apply(global, region, dim),
        GlobalEffect::PluginTask { at, task } => global.plugin_timers.insert(at, task),
        GlobalEffect::PluginTicket(change) => global.plugin_ticket_changes.push(change),
        GlobalEffect::PluginRegion(request) => global.plugin_requests.push(request),
        GlobalEffect::PluginRule { index, value } => {
            use crate::gamerules::{Assignment, on_rule_changed};
            if let Assignment::Updated(_) = global.rules_mut().assign(index, &value) {
                global.publish(region);
                on_rule_changed(global, region, index);
            }
        }
        GlobalEffect::PluginSpawn(spawn) => {
            let frames = global.set_spawn(spawn);
            if !frames.is_empty() {
                region.links.broadcast(&frames);
            }
            global.publish(region);
        }
        GlobalEffect::PluginTabHeader {
            player,
            header,
            footer,
        } => {
            region.links.send(
                player,
                &mc_bamboo_protocol::packet::play::TabList {
                    header: &header,
                    footer: &footer,
                },
            );
        }
        GlobalEffect::PluginTabName { player, name } => {
            if let Some(frames) = global.set_tab_name(player, name) {
                frames.broadcast(region);
            }
        }
        GlobalEffect::PluginBoss {
            owner,
            id,
            change,
            player,
        } => {
            if global.plugin_session.as_ref().is_none_or(|session| {
                session
                    .hooks
                    .plugins()
                    .get(owner)
                    .is_some_and(|plugin| !plugin.disabled())
            }) {
                let viewer = player.and_then(|id| global.roster_uuid(id).map(|uuid| (id, uuid)));
                global
                    .boss_bars_mut()
                    .edit(owner, id, change, viewer, region);
                region.global.plugin_boss_bars = global.boss_bars().plugin_snapshot();
            }
        }
        GlobalEffect::PluginScoreboard(change) => {
            change.apply(global.scoreboard_mut(), region);
            global.publish_team_waypoints(region);
            global.refresh_shared(region);
        }
        GlobalEffect::Command {
            source,
            command,
            parsed,
            action,
        } => {
            match apply_global_action(action, global, region, source, &parsed) {
                Ok(()) if parsed.chain.is_empty() => {
                    crate::base_command_block::record_success(source)
                }
                Ok(()) => {}
                Err(failure) => feedback::report(region, source, &command, &failure),
            }
            global.publish(region);
        }
        GlobalEffect::Deferred {
            bound,
            command,
            action,
            receiver,
            picked,
            token,
        } => {
            let parsed = command.parsed();
            feedback::take_result();
            // 来源在函数里是静默的，错误不会显示；玩家敲的 `/execute` 链尾照常报。
            // Inside functions the source is silent and errors show nothing; the tail of
            // a typed `/execute` reports as usual.
            // 排它时的来源在哪个维度（`/execute in … run <全局类命令>`），就在哪个维度执行。
            // Run in the dimension the source was queued in (`/execute in … run <global
            // command>`).
            let dim = bound.source.dim.unwrap_or(region.current());
            let mut run = |region: &mut CommandWorld<'_>| {
                bound.enter(|| {
                    let result = region.with_dim(dim, |region| {
                        if receiver.is_some() {
                            global.refresh_settings(region);
                        }
                        recall(&picked, || {
                            apply_global_action(action, global, region, bound.id, parsed)
                        })
                    });
                    if let Err(failure) = result {
                        if !receiver.is_some_and(|r| r.forked) {
                            feedback::report(region, bound.id, &parsed.input, &failure);
                        }
                        return false;
                    }
                    true
                })
            };
            let success = match receiver {
                Some(receiver) => receiver.run(region, bound.source, run),
                None => run(region),
            };
            // 岛上的 `store` 在等这条命令的真实结果（`execute::Outcome::pending`）。
            // An island `store` is waiting for this command's real result
            // (`execute::Outcome::pending`).
            let result = feedback::take_result();
            if let Some(token) = token {
                crate::command::execute::record_deferred(
                    token,
                    success,
                    if success { result.unwrap_or(1) } else { 0 },
                );
            }
            // 后面排着的命令可能读岛上的快照：只动计分板 / 命令存储的换引用就够，别的整份
            // 发布。
            // Later queued commands may read the island's snapshot: swapping references
            // is enough for scoreboard / storage writes, anything else publishes in full.
            if crate::command::touches_only_shared(parsed) {
                global.refresh_shared(region);
            } else {
                global.publish(region);
            }
        }
        GlobalEffect::Store {
            bound,
            command,
            step,
            outcome,
            picked,
        } => {
            let parsed = command.parsed();
            bound.enter(|| {
                crate::command::execute::apply_queued_store(
                    global, region, bound.id, parsed, step, outcome, &picked,
                );
            });
            global.refresh_shared(region);
        }
        GlobalEffect::GameRules { name, entries } => {
            crate::gamerules::apply_set_packet(global, region, &name, entries);
        }
        GlobalEffect::GameMode { player, mode } => {
            if let Some(frames) = global.set_game_mode(player, mode) {
                frames.broadcast(region);
            }
        }
        GlobalEffect::Hat { player, show } => {
            if let Some(frames) = global.set_hat(player, show) {
                frames.broadcast(region);
            }
        }
        GlobalEffect::ChatSession { player, update } => {
            if let Some(frames) = global.initialize_chat(player, &update) {
                frames.broadcast(region);
            }
        }
        GlobalEffect::Criteria { name, changes } => {
            if global.scoreboard().tracks_criteria(&changes) {
                global
                    .scoreboard_mut()
                    .write_criteria(&name, &changes, region);
                global.publish(region);
            }
        }
        GlobalEffect::TeamKillVictim { holder, criterion } => {
            global.scoreboard_mut().award_holder(
                &holder,
                &[(criterion, crate::item_use_stats::ScoreChange::Add(1))],
                region,
            );
            global.publish(region);
        }
        GlobalEffect::ConvertTeamMembers(groups) => {
            let mut changed = false;
            for group in groups {
                // 计分板上玩家按名字记，其余实体按 UUID。
                // Players are held on the scoreboard by name, other entities by UUID.
                let source = region
                    .players
                    .values()
                    .find(|player| *player.uuid.as_bytes() == group.source)
                    .map_or_else(
                        || uuid::Uuid::from_bytes(group.source).to_string(),
                        |player| player.name.clone(),
                    );
                if let Some(team) = global.scoreboard().team_of(&source).map(str::to_owned) {
                    let board = global.scoreboard_mut();
                    for (index, uuid) in group.targets.into_iter().enumerate() {
                        board.join(&uuid::Uuid::from_bytes(uuid).to_string(), &team, region);
                        if index == 0 && !group.keep_source {
                            board.leave(&source, region);
                        }
                    }
                    changed = true;
                }
            }
            if changed {
                global.publish(region);
            }
        }
        GlobalEffect::RemoveEntityScores(uuids) => {
            if remove_scores(global, region, &uuids) {
                global.publish(region);
            }
        }
        GlobalEffect::ScoreAwards { name, changes } => {
            // 先只读地筛一遍：没有目标用到就不去复制计分板。
            //
            // Filter read-only first: without a matching objective the scoreboard is
            // not copied.
            let awards = global.scoreboard().used_awards(&changes);
            if !awards.is_empty() {
                global.scoreboard_mut().award(&name, &awards, region);
                global.publish(region);
            }
        }
        GlobalEffect::OwnerDeathMessage { owner, content } => {
            if let Some(id) = global.player_with_uuid(owner) {
                crate::chat::send_system_message(region, id, &content, false);
                region.links.fan_out(|| {
                    std::sync::Arc::new(move |remote| {
                        crate::chat::send_system_message(remote, id, &content, false);
                    })
                });
            }
        }
        GlobalEffect::LeaveMessage { player } => {
            if !global.screen_notice(player, mc_bamboo_plugin::abi::ANNOUNCE_QUIT)
                && let Some(frames) = global.left_message(player)
            {
                // 官方 `PlayerList.broadcastSystemMessage` 逐玩家看可见性。
                //
                // Official `PlayerList.broadcastSystemMessage` checks visibility per player.
                crate::chat::broadcast_system_message(region, &frames, None);
            }
        }
        GlobalEffect::WanderingTraderData(data) => {
            global.set_wandering_trader_data(data);
            global.publish(region);
        }
        GlobalEffect::WanderingTraderSpawned => global.wandering_trader_spawned(),
        GlobalEffect::InsertMaps(maps) => {
            let store = global.maps_mut();
            store.maps.extend(maps);
            region
                .crafted_maps
                .retain(|(id, _)| store.get(*id).is_none());
            global.publish(region);
        }
        GlobalEffect::MapTick(effect) => {
            crate::map::apply_map_tick(global, region, effect);
        }
        GlobalEffect::ExplorationChests(requests) => global.exploration_chests.extend(requests),
        GlobalEffect::ExplorationTrades(requests) => global.exploration_trades.extend(requests),
        GlobalEffect::Lodestones(changes) => global.lodestones.apply(region.dim, changes),
        GlobalEffect::FramedMapTick(effect) => {
            crate::map::apply_framed_map_tick(global, region, effect);
        }
        GlobalEffect::Left { player } => {
            // 官方玩家断开时 `entityRemoved` 直接 return，不广播 reset_score；
            // 分数和 Boss 栏的 UUID 集合都留着，下次进服还会补发 add 包。
            //
            // Official `entityRemoved` returns for players without broadcasting
            // reset_score; scores and boss-bar UUID sets stay so rejoining gets the
            // add packet again.
            if !global.maps().is_empty() {
                let name = global.roster_name(player).map(str::to_owned);
                global.maps_mut().on_player_leave(player, name.as_deref());
                global.publish(region);
            }
            global.boss_bars_mut().on_leave(player);
            // 官方 `onTrackingEnd` → `removePlayer`：别的玩家定位栏上的这个点消失。
            // Vanilla `onTrackingEnd` → `removePlayer`: the player's dot leaves
            // everyone's locator bar.
            global.remove_waypoint(player);
            if let Some(frames) = global.remove_player(player) {
                frames.broadcast(region);
            }
        }
    }
}
