//! 界面和世界线程之间的一条路：同一个进程里直接递有类型的请求，不经过管理端口，也不拼命令。
//!
//! 请求从主控队列进来，和控制台命令排同一条队，所以和游戏里的命令谁先谁后只有一个答案。只看的
//! （[`look`]、[`rules`]）当场答，不等岛；看一个人身上的（[`carried`]）只等他自己的岛；要改的等全部
//! 岛停放，在刻间做，别处的岛照样按时跑。
//! 世界线程只搬数据：JSON、给人看的句子、参数对不对，都在外面办。
//!
//! The admin UI's way to the world thread: typed requests within the process, with neither the
//! management port nor command strings in between.
//!
//! Requests come in through the master's queue, in line with console commands, so there is one
//! answer to which of a request and an in-game command came first. Those that only look ([`look`],
//! [`rules`]) are answered at once without waiting for islands, and what someone carries
//! ([`carried`]) waits for that player's island only; changes wait until every island is parked and
//! run between ticks. The world thread only moves data: JSON, sentences for people and
//! checking the arguments happen outside.

pub use mc_bamboo_core::{BlockPos, DimId, Vec3};
use mc_bamboo_data::gamerules::{self, RULES};
pub use mc_bamboo_protocol::packet::play::GameMode;
use mc_bamboo_protocol::text::Component;
use mc_bamboo_world::director::RegionId;
use uuid::Uuid;

use super::{SettingValue, carried::Carried, lists, roster, settings};
use crate::{
    admin::NameAndId,
    command::{
        CommandWorld,
        console::{SOURCE, with_mailbox},
        feedback, players, teleport, title,
    },
    gamerules::Assignment,
    global::Global,
    inbound::{Inbound, PlayerId},
    region::Region,
    save_session::SaveCommand,
    world_state::{Difficulty, RespawnData, Weather as WeatherState},
};

pub use crate::command::weather::Kind as Sky;
/// 世界边界最大多宽、中心最远多远。 / How wide a world border may be and how far its centre.
pub use crate::command::world_border::{MAX_CENTER_COORDINATE, MAX_SIZE, border_text};

/// 官方 `Level.isInSpawnableBounds`：水平坐标的范围，和高度的范围。
/// Vanilla `Level.isInSpawnableBounds`: how far coordinates go sideways, and up or down.
pub const MAX_HORIZONTAL: f64 = 30_000_000.0;
/// 见 [`MAX_HORIZONTAL`]。 / See [`MAX_HORIZONTAL`].
pub const MAX_VERTICAL: f64 = 20_000_000.0;

pub(crate) type Work = Box<dyn FnOnce(&mut Global, &mut CommandWorld<'_>) + Send>;

/// 递给世界线程的一件事，用下面的函数做出来。
/// Something for the world thread, made by the functions below.
pub struct Ask(pub(crate) Kind);

pub(crate) enum Kind {
    /// 只看，当场答。 / Only looks; answered at once.
    Look(Box<dyn FnOnce(View) + Send>),
    /// 只看规则。 / Only looks at the rules.
    Rules(Box<dyn FnOnce(Vec<SettingValue>) + Send>),
    /// 看一个人身上的东西，只等他的岛。 / What someone carries; waits for their island only.
    Carried(Uuid, Box<dyn FnOnce(Carried) + Send>),
    /// 要改，等全部岛停放。`true` 是要每个维度各借一份，不只借玩家。
    /// Changes something once every island is parked. `true` borrows every dimension, not only
    /// the players.
    Work(bool, Work),
    /// 存盘，真的落盘了再答。 / Saves and answers once it is on disk.
    Save(Box<dyn FnOnce(SaveEnd) + Send>),
}

impl Ask {
    /// 只看的不用等岛停放。 / Those that only look need no parked islands.
    pub(crate) fn looks(&self) -> bool {
        matches!(self.0, Kind::Look(_) | Kind::Rules(_))
    }

    /// 只看这一个人，只要他的岛。 / Only about this player, needing only their island.
    pub(crate) fn of_player(&self) -> Option<Uuid> {
        match self.0 {
            Kind::Carried(uuid, _) => Some(uuid),
            _ => None,
        }
    }
}

fn ask(kind: Kind) -> Inbound {
    Inbound::Panel(Box::new(Ask(kind)))
}

fn work(
    everywhere: bool,
    work: impl FnOnce(&mut Global, &mut CommandWorld<'_>) + Send + 'static,
) -> Inbound {
    ask(Kind::Work(everywhere, Box::new(work)))
}

/// 世界现在的样子。 / What the world is like now.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub seed: i64,
    pub hardcore: bool,
    /// 主世界时钟的总刻数，一天 24000。 / Total ticks of the overworld clock, 24000 a day.
    pub time: i64,
    /// 时间在往前走。 / Time moves on.
    pub time_running: bool,
    pub weather: Sky,
    /// 还有多少刻自己变天；不会自己变的是空的。
    /// Ticks until the weather changes by itself; `None` when it will not.
    pub weather_left: Option<i32>,
    pub difficulty: Difficulty,
    pub difficulty_locked: bool,
    pub default_mode: GameMode,
    pub spawn: (DimId, BlockPos),
    pub borders: [Border; DimId::COUNT],
    pub autosave: bool,
    /// 开着的和关着的数据包。 / Data packs that are on, and those that are off.
    pub packs: (Vec<String>, Vec<String>),
    /// 各维度强制加载的区块数。 / Force-loaded chunks per dimension.
    pub forced: [usize; DimId::COUNT],
    /// 停在主控手里的岛。 / Islands parked with the master.
    pub islands: Vec<Counts>,
    /// 还在外面跑的岛：不等它们，用上一次看到的数。
    /// Islands still running. Nothing waits for them; use what was last seen.
    pub away: Vec<RegionId>,
}

/// 一个维度的世界边界。 / One dimension's world border.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Border {
    pub center: [f64; 2],
    pub size: f64,
    pub target: f64,
    /// 还要多少刻走到 `target`。 / Ticks until it reaches `target`.
    pub left: i64,
}

/// 一个岛上有多少东西。 / How much an island holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub id: RegionId,
    pub dim: DimId,
    pub players: usize,
    pub chunks: usize,
    pub entities: usize,
}

/// 天气还有多少刻自己变，照官方 `ServerLevel.advanceWeatherCycle` 倒数的几个数。
///
/// Ticks until the weather changes by itself, from what vanilla
/// `ServerLevel.advanceWeatherCycle` counts down.
pub fn weather_now(weather: &WeatherParts, advances: bool) -> (Sky, Option<i32>) {
    let sky = match (weather.raining, weather.thundering) {
        (true, true) => Sky::Thunder,
        (true, false) => Sky::Rain,
        (false, _) => Sky::Clear,
    };
    // 晴天只等下雨；下雨时雨停、打雷哪个先到都算变天。
    // Clear skies only wait for rain; in the rain, whichever of the two comes first counts.
    let left = match sky {
        Sky::Clear if weather.clear_time > 0 => weather.clear_time,
        Sky::Clear => weather.rain_time,
        Sky::Rain | Sky::Thunder if weather.thunder_time > 0 => {
            weather.rain_time.min(weather.thunder_time)
        }
        Sky::Rain | Sky::Thunder => weather.rain_time,
    };
    (sky, (advances && left > 0).then_some(left))
}

/// 天气存在盘上的那几个数。 / The numbers the weather is saved as.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WeatherParts {
    pub raining: bool,
    pub thundering: bool,
    pub clear_time: i32,
    pub rain_time: i32,
    pub thunder_time: i32,
}

impl From<WeatherState> for WeatherParts {
    fn from(weather: WeatherState) -> Self {
        Self {
            raining: weather.raining,
            thundering: weather.thundering,
            clear_time: weather.clear_time,
            rain_time: weather.rain_time,
            thunder_time: weather.thunder_time,
        }
    }
}

impl View {
    /// 除了岛上的数。 / Everything but what is on the islands.
    pub(crate) fn of(global: &Global) -> Self {
        let state = global.state();
        let clock = global.clock();
        let rules = global.rules();
        let (weather, weather_left) = weather_now(
            &state.weather.into(),
            rules.bool(gamerules::ADVANCE_WEATHER),
        );
        let packs = global.packs.config();
        Self {
            seed: state.seed,
            hardcore: state.hardcore,
            time: clock.total_ticks,
            // `/tick freeze` 时钟也不走。 / `/tick freeze` holds the clock too.
            time_running: rules.bool(gamerules::ADVANCE_TIME)
                && !clock.paused
                && clock.rate > 0.0
                && global.tick_rate.snapshot.runs_normally,
            weather,
            weather_left,
            difficulty: state.difficulty,
            difficulty_locked: state.difficulty_locked,
            default_mode: state.default_game_mode,
            spawn: (state.spawn.dim, state.spawn.pos),
            borders: std::array::from_fn(|index| {
                let dim = DimId::from_index(index).expect("三个维度");
                let border = global.world_border_of(dim);
                Border {
                    center: [border.center_x(), border.center_z()],
                    size: border.size(),
                    target: border.lerp_target(),
                    left: border.lerp_time(),
                }
            }),
            autosave: global.save_auto,
            packs: (packs.enabled.clone(), packs.disabled.clone()),
            forced: std::array::from_fn(|index| {
                let dim = DimId::from_index(index).expect("三个维度");
                global.forced_in(dim).len()
            }),
            islands: Vec::new(),
            away: Vec::new(),
        }
    }
}

/// 服务器停着时，存档里的世界。 / The world as saved, while the server is stopped.
#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    /// 岛和强制加载的区块数都空着。 / Without islands and force-loaded chunks.
    pub view: View,
    /// 顺序和 [`RULES`] 一样。 / In the order of [`RULES`].
    pub rules: Vec<SettingValue>,
}

/// 有存档，但是读不出来：`level.dat` 和它的备份都坏了，或者是旧版本的布局。
/// There is a save that cannot be read: `level.dat` and its backup are both damaged, or the layout
/// is an old one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable;

/// 只读地看一眼存档，读法和开服时一样；还没有世界时是空的。
/// Look at a save without touching it, read as at a start. `None` when there is no world yet.
pub fn saved(root: &std::path::Path) -> Result<Option<Saved>, Unreadable> {
    use crate::save_data::{DimensionStartup, StartupData, apply_level_data};
    use mc_bamboo_storage::world_dir::{
        LevelSource, WorldDir, load_level_data, read_saved_data, read_saved_data_at,
    };
    let dir = WorldDir::new(root);
    let level = load_level_data(&dir);
    match level.source {
        LevelSource::Primary | LevelSource::Fallback => {}
        LevelSource::Fresh => return Ok(None),
        LevelSource::Damaged | LevelSource::Legacy => return Err(Unreadable),
    }
    let mut global = Global::default();
    apply_level_data(global.state_mut(), &level.data);
    let border = |dim| read_saved_data_at(&dir.world_border_dat(dim));
    StartupData {
        game_rules: read_saved_data(&dir, "minecraft:game_rules"),
        world_border: border(DimId::Overworld),
        world_clocks: read_saved_data(&dir, "minecraft:world_clocks"),
        weather: read_saved_data(&dir, "minecraft:weather"),
        elsewhere: [DimId::Nether, DimId::End].map(|dim| DimensionStartup {
            world_border: border(dim),
            ..Default::default()
        }),
        ..Default::default()
    }
    .apply(&mut global, &mut Region::new(2, 1, false), level.data.time);
    let mut view = View::of(&global);
    view.seed = read_saved_data(&dir, "minecraft:world_gen_settings")
        .as_ref()
        .and_then(crate::world_gen_settings::saved_seed)
        .unwrap_or_default();
    let packs = level.data.data_packs.unwrap_or_default();
    view.packs = (packs.enabled, packs.disabled);
    Ok(Some(Saved {
        rules: rule_values(&global),
        view,
    }))
}

/// 看一眼世界。不等岛，也不叫醒世界线程：赶在下一刻开头答。
/// Look at the world. It neither waits for islands nor wakes the world thread; the answer comes at
/// the start of the next tick.
pub fn look(reply: impl FnOnce(View) + Send + 'static) -> Inbound {
    ask(Kind::Look(Box::new(reply)))
}

/// 全部游戏规则的值，顺序和 [`RULES`] 一样。 / Every rule's value, in the order of [`RULES`].
pub fn rules(reply: impl FnOnce(Vec<SettingValue>) + Send + 'static) -> Inbound {
    ask(Kind::Rules(Box::new(reply)))
}

/// 抄一份一个人身上的东西。他的岛停放着就在下一刻开头答，不然等它回来，别的岛都不等。
/// Copy what someone carries: at the start of the next tick if their island is parked, else once
/// it is back. No other island is waited for.
pub fn carried(uuid: Uuid, reply: impl FnOnce(Carried) + Send + 'static) -> Inbound {
    ask(Kind::Carried(uuid, Box::new(reply)))
}

pub(crate) fn rule_values(global: &Global) -> Vec<SettingValue> {
    (0..RULES.len()).map(|index| rule(global, index)).collect()
}

fn rule(global: &Global, index: usize) -> SettingValue {
    match RULES[index].kind {
        gamerules::GameRuleKind::Bool => global.rules().bool(index).into(),
        gamerules::GameRuleKind::Int => global.rules().int(index).into(),
    }
}

/// 改世界的一项。取值范围在交过来之前就查过了。
/// One change to the world; ranges have been checked before it gets here.
#[derive(Debug, Clone, PartialEq)]
pub enum WorldChange {
    /// 往前走到一天里的这一刻，天数照样往前算。
    /// Forward to this tick of the day; the day count goes on.
    Time(u32),
    Weather(Sky),
    Difficulty(Difficulty),
    DefaultMode(GameMode),
    /// 规则在 [`RULES`] 里的下标和新值。 / A rule's index in [`RULES`] and its new value.
    Rule(usize, SettingValue),
    Spawn(DimId, BlockPos),
    Border {
        dim: DimId,
        size: f64,
        center: [f64; 2],
        ticks: u32,
    },
    Autosave(bool),
}

/// 改之前和改之后。规则不在 [`View`] 里，单独给。
/// Before and after. Rules are not part of [`View`] and come separately.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldChanged {
    pub before: View,
    pub after: View,
    pub rule: Option<(SettingValue, SettingValue)>,
}

/// 改世界的一项。 / Change one thing about the world.
pub fn change_world(
    change: WorldChange,
    reply: impl FnOnce(WorldChanged) + Send + 'static,
) -> Inbound {
    let everywhere = matches!(change, WorldChange::Border { .. });
    work(everywhere, move |global, world| {
        let before = View::of(global);
        let rule = apply(global, world, change);
        reply(WorldChanged {
            before,
            after: View::of(global),
            rule,
        });
    })
}

fn apply(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    change: WorldChange,
) -> Option<(SettingValue, SettingValue)> {
    use crate::command::{time, weather, world_border, world_settings};
    match change {
        WorldChange::Time(ticks) => time::forward_to(global, world, SOURCE, ticks.into()),
        WorldChange::Weather(sky) => weather::set(global, world, SOURCE, sky, -1),
        // 这两项开服时照 `server.properties` 来，只改存档的话一重启就没了，所以走设置那条路。
        // These two come from `server.properties` at every start, so changing only the save would
        // not survive a restart. They go the way of settings.
        WorldChange::Difficulty(to) => {
            let before = global.state().difficulty;
            if before != to
                && settings::set(global, world, "difficulty", &to.name().into()).is_ok()
                && global.state().difficulty == to
            {
                let name = Component::translate(global.state().difficulty.display_name(), []);
                let done = Component::translate("commands.difficulty.success", [name.into()]);
                feedback::success(world, SOURCE, done, true);
            }
        }
        WorldChange::DefaultMode(to) => {
            let name = crate::server_properties::game_mode_name(to);
            if global.state().default_game_mode != to
                && settings::set(global, world, "game_mode", &name.into()).is_ok()
            {
                let name = Component::translate(format!("gameMode.{name}"), []);
                let done = Component::translate("commands.defaultgamemode.success", [name.into()]);
                feedback::success(world, SOURCE, done, true);
            }
        }
        WorldChange::Rule(index, value) => {
            let before = rule(global, index);
            if let Assignment::Updated(text) = global.rules_mut().assign(index, &value.property()) {
                global.publish(world);
                crate::gamerules::on_rule_changed(global, world, index);
                let done = Component::translate(
                    "commands.gamerule.set",
                    [RULES[index].identifier.into(), text.as_str().into()],
                );
                feedback::success(world, SOURCE, done, true);
            }
            return Some((before, rule(global, index)));
        }
        WorldChange::Spawn(dim, pos) => {
            let spawn = RespawnData::of(dim, pos, 0.0, 0.0);
            world_settings::put_spawn(global, world, SOURCE, spawn);
        }
        WorldChange::Border {
            dim,
            size,
            center,
            ticks,
        } => world.with_dim(dim, |world| {
            world_border::reshape(global, world, SOURCE, size, center, ticks.into());
        }),
        WorldChange::Autosave(on) => {
            if global.save_auto != on {
                global.save_auto = on;
                global.save_requests.push(if on {
                    SaveCommand::SaveOn
                } else {
                    SaveCommand::SaveOff
                });
                let key = if on {
                    "commands.save.enabled"
                } else {
                    "commands.save.disabled"
                };
                feedback::success(world, SOURCE, Component::translate(key, []), true);
            }
        }
    }
    None
}

/// 话显示在哪。 / Where the words appear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SayPlace {
    /// 聊天栏，和 `/say` 一样写着是服务器说的。
    /// The chat, signed by the server like `/say`.
    Chat,
    /// 屏幕中间的大字。 / Large, in the middle of the screen.
    Title,
    /// 物品栏上面那行。 / The line above the hotbar.
    Bar,
}

/// 对大家（`to` 空着）或者几个人说一句，回答有几个人收到。文字原样显示，不当格式也不当选择器。
///
/// Say something to everyone, or to those in `to`, and answer how many got it. The text is shown
/// as it is and means neither formatting nor selectors.
pub fn say(
    text: String,
    place: SayPlace,
    to: Option<Vec<Uuid>>,
    reply: impl FnOnce(usize) + Send + 'static,
) -> Inbound {
    work(false, move |_, world| {
        let region: &mut Region = world;
        let targets: Vec<PlayerId> = region
            .players
            .iter()
            .filter(|(id, player)| {
                region.links.is_open(**id) && to.as_ref().is_none_or(|to| to.contains(&player.uuid))
            })
            .map(|(id, _)| *id)
            .collect();
        let content = Component::text(text.as_str());
        let reached = match place {
            SayPlace::Chat => players::server_says(region, &targets, &content),
            SayPlace::Title => title::show(region, &targets, &content),
            SayPlace::Bar => title::show_bar(region, &targets, &content),
        };
        reply(reached);
    })
}

/// 对几个在线的人做一件事。 / One action on players online.
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerAction {
    /// 悄悄话，和 `/msg` 一样。 / A private message, like `/msg`.
    Message(String),
    /// 踢下线；理由空着就用官方那句。 / Kick; an empty reason uses the vanilla sentence.
    Kick(String),
    Ban {
        reason: String,
        /// 空的是永久。 / Empty is forever.
        until_ms: Option<i64>,
        /// 连他现在用的 IP 一起封，同一个 IP 上的别人也会断开。
        /// Their current IP too, which also disconnects others on it.
        with_ip: bool,
    },
    Mode(GameMode),
    Teleport(Destination),
}

/// 传送到哪。 / Where to teleport to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Destination {
    Player(Uuid),
    Place(DimId, Vec3),
    /// 世界出生点。 / The world spawn.
    Spawn,
}

/// 没做成的原因。 / Why it did not happen to someone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// 不在线，或者正在看末地片尾。 / Not online, or watching the end credits.
    Offline,
    /// 插件不让。 / A plugin refused.
    Protected,
    /// 要去的地方没有了，比如要找的人下线了。 / Nowhere to go, as when that player has left.
    NoPlace,
}

/// 各人怎么样了。 / How it went for each.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub done: Vec<NameAndId>,
    pub failed: Vec<(Uuid, Why)>,
}

/// 对几个在线的人做一件事。按 UUID 认人，对不上的进 [`Outcome::failed`]，不整批失败。`reply` 之后
/// 被踢、被封的人才真的断开，要先记一笔的赶得上。
///
/// Do something to players online. People are told by UUID; whoever does not match ends up in
/// [`Outcome::failed`] and the rest go on. Those kicked or banned are only disconnected after
/// `reply`, in time for whoever has to note it first.
pub fn player_action(
    to: Vec<Uuid>,
    action: PlayerAction,
    reply: impl FnOnce(Outcome) + Send + 'static,
) -> Inbound {
    // 改模式要看人脚下有没有地（创造换过来时还飞不飞）。
    // A new mode depends on the ground below: whether someone leaving creative goes on flying.
    let everywhere = matches!(action, PlayerAction::Teleport(_) | PlayerAction::Mode(_));
    let act_on_all = move |global: &mut Global, world: &mut CommandWorld<'_>| {
        let mut outcome = Outcome::default();
        let mut addresses = Vec::new();
        for uuid in to {
            let found = global.player_with_uuid(uuid);
            let result = found.map_or(Err(Why::Offline), |id| {
                act(global, world, id, &action, &mut addresses)
            });
            match result {
                Ok(name) => outcome.done.push(NameAndId { uuid, name }),
                Err(why) => outcome.failed.push((uuid, why)),
            }
        }
        for address in addresses {
            lists::add(global, world, address);
        }
        reply(outcome);
    };
    work(everywhere, move |global, world| {
        if everywhere {
            act_on_all(global, world);
        } else {
            with_mailbox(world, |world| act_on_all(global, world));
        }
    })
}

/// `addresses`：要一起封的 IP。封 IP 会断开同一个 IP 上的所有人，所以等点到名的都封完再封，不然
/// 排在后面的小号先掉线，就算不在线、没封上。
///
/// `addresses` collects the IPs to ban along. Banning one disconnects everyone on it, so that waits
/// until all those named are banned; otherwise an alt further down the list would be gone already
/// and count as offline instead of being banned.
fn act(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    action: &PlayerAction,
    addresses: &mut Vec<lists::Addition>,
) -> Result<String, Why> {
    let target = crate::command::select::Target::Player(id);
    let region = world.region_of(target);
    // 被踢了、还没轮到离开的也算不在了。 / Kicked and only waiting to leave counts as gone.
    let player = region.players.get(&id).filter(|_| region.links.is_open(id));
    let player = player.ok_or(Why::Offline)?;
    let (uuid, name) = (player.uuid, player.name.clone());
    match action {
        PlayerAction::Message(text) => players::whisper(region, id, text),
        PlayerAction::Kick(reason) => {
            let reason = if reason.is_empty() {
                Component::translate("multiplayer.disconnect.kicked", [])
            } else {
                Component::text(reason.as_str())
            };
            region.links.kick(id, &reason);
            let done = Component::translate(
                "commands.kick.success",
                [Component::text(name.as_str()).into(), reason.into()],
            );
            feedback::success(region, SOURCE, done, true);
        }
        PlayerAction::Ban {
            reason,
            until_ms,
            with_ip,
        } => {
            // 踢人之前先记下 IP。 / Note the IP before the kick.
            let ip = region.peer_ip(id).filter(|_| *with_ip).map(str::to_owned);
            let who = NameAndId {
                uuid,
                name: name.clone(),
            };
            let ban = roster::ban(region, who, Some(reason.clone()), *until_ms);
            lists::add(global, region, ban);
            let shown = if reason.is_empty() {
                Component::translate("multiplayer.disconnect.banned.reason.default", [])
            } else {
                Component::text(reason.as_str())
            };
            let done = Component::translate(
                "commands.ban.success",
                [Component::text(name.as_str()).into(), shown.into()],
            );
            feedback::success(region, SOURCE, done, true);
            if let Some(ip) = ip {
                let entry = roster::ban_entry(region, ip, Some(reason.clone()), *until_ms);
                addresses.push(lists::Addition::Banned(None, entry));
            }
        }
        PlayerAction::Mode(mode) => {
            let region = world.region_around(target);
            players::switch_mode(global, region, SOURCE, id, *mode);
            // 本来就是这个模式也算成了；没变成的是插件不让。
            // Being in it already counts as done; if it is another one, a plugin refused.
            let now = region.players.get(&id).map(|player| player.game_mode);
            if now != Some(*mode) {
                return Err(Why::Protected);
            }
        }
        PlayerAction::Teleport(to) => {
            let (dim, position) = match *to {
                Destination::Player(other) => teleport::place_of(global, world, other),
                Destination::Place(dim, position) => Some((dim, position)),
                Destination::Spawn => {
                    let spawn = global.state().spawn;
                    let at = world.with_dim(spawn.dim, |world| {
                        world.stand_at(spawn.dim, spawn.pos);
                        crate::spawn_landing::above_ground(world, spawn.pos)
                    });
                    Some((spawn.dim, at))
                }
            }
            .ok_or(Why::NoPlace)?;
            if !world.with_dim(dim, |world| teleport::send(world, id, position)) {
                return Err(Why::Protected);
            }
        }
    }
    Ok(name)
}

/// 改几项开着服就能用上的设置，回答用上了哪几项、现在是多少（极限模式的难度改不动，也就不写回）。
/// 名字是管理协议 `serversettings/` 后面那段。
///
/// Set several settings that a running server can take up, and answer which ones it did and what
/// they are now: a hardcore world keeps its difficulty and then writes nothing back. Names are what follows `serversettings/`
/// in the management protocol.
pub fn apply_settings(
    values: Vec<(&'static str, SettingValue)>,
    reply: impl FnOnce(Vec<(&'static str, SettingValue)>) + Send + 'static,
) -> Inbound {
    work(false, move |global, world| {
        let mut applied = Vec::with_capacity(values.len());
        for (name, value) in values {
            match settings::set(global, world, name, &value) {
                Ok(now) => applied.push((name, now)),
                Err(error) => tracing::warn!(%error, name, "a setting could not be applied"),
            }
        }
        reply(applied);
    })
}

/// 四份名单；给了 `change` 就先改这一条。改名单要踢的人在 `reply` 之后才断开。
/// The four lists, after applying `change`. Whoever that kicks is disconnected after `reply`.
pub fn rosters(
    change: Option<roster::Change>,
    reply: impl FnOnce(Result<(roster::Rosters, Option<roster::Changed>), roster::Refusal>)
    + Send
    + 'static,
) -> Inbound {
    work(false, move |global, world| {
        with_mailbox(world, |world| {
            let changed = match change {
                Some(change) => roster::change(global, world, change),
                None => Ok(None),
            };
            let now = world.now_millis();
            reply(changed.map(|changed| (roster::Rosters::of(&global.admin, now), changed)));
        });
    })
}

/// 存盘的结果。 / How saving went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveEnd {
    /// 都在盘上了。 / Everything is on disk.
    Done,
    /// 有东西没写进去，原因在日志里。 / Something was not written; the log says why.
    Failed,
    /// 正在备份，现在存会让那一份作废，所以没有存。
    /// A backup is reading the files and saving now would spoil it, so nothing was saved.
    BackingUp,
}

/// 存盘，真的落盘了（或者没存成）再答。和 `/save-all flush` 存的一样多。
/// Save, and answer once it is on disk or has failed. It saves as much as `/save-all flush`.
pub fn save(reply: impl FnOnce(SaveEnd) + Send + 'static) -> Inbound {
    ask(Kind::Save(Box::new(reply)))
}

#[cfg(test)]
#[path = "panel_tests.rs"]
mod tests;
