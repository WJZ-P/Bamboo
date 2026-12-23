//! 世界本身：时间、天气、难度、规则、出生点、边界，和对大家说话。
//!
//! 开着服时直接问、直接改世界线程；它只搬数据，核对参数、拼 JSON、读存档都在这里做。
//!
//! The world itself: time, weather, difficulty, rules, spawn, borders, and talking to everyone.
//!
//! While the server runs this asks and changes the world thread directly. That thread only moves
//! data; checking arguments, making JSON and reading saves happen here.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

use mc_bamboo_server::{
    ServerHandle,
    panel::{
        self, BlockPos, Counts, Difficulty, DimId, GameMode, GameRuleKind, MAX_CENTER_COORDINATE,
        MAX_HORIZONTAL, MAX_SIZE, MAX_VERTICAL, RULES, SaveEnd, SettingValue, Sky, Vec3, View,
        WorldChanged, border_text, difficulty_name, game_mode_name,
    },
    timeline::{Area, Event},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{sync::Notify, task};

use super::Context;
use crate::{
    backend::{Backend, within},
    controller::now_ms,
    host::{self, AppHandle, emit},
    settings::{self, ServerSettings},
    text::{Answer, Text, text},
};

const WORLD_EVENT: &str = "bamboo://world";

/// 看一眼世界最多等这么久。世界线程每刻都答，等不到就是整台卡住了。
/// The longest wait for a look. The world thread answers every tick; no answer means everything
/// is stuck.
const LOOK_WAIT: Duration = Duration::from_secs(10);
/// 改世界要等每个岛做完手上的一刻。 / A change waits for every island to finish its tick.
pub const CHANGE_WAIT: Duration = Duration::from_secs(30);
/// 大世界存一次可能要好几分钟。 / Saving a large world may take minutes.
const SAVE_WAIT: Duration = Duration::from_secs(600);

/// 有人看着时，这么久看一眼变了没有。 / How often to look for changes while someone listens.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// 没变也这么久推一次，给时间和岛上的数对表。
/// Pushed this often even without a change, to set the clock and the counts right.
const SYNC_EVERY: Duration = Duration::from_secs(10);
/// 时间和界面自己往前数的差出这么多刻，就是有人拨了钟，或者服务器慢了。
/// Off by this many ticks from what the UI counts on its own: someone set the clock, or the server
/// has slowed down.
const DRIFT: i64 = 60;
const MS_PER_TICK: i64 = 50;
const DAY: i64 = 24_000;

/// 世界文件夹多大，这么久算一次。 / How often the world folder is measured.
const MEASURE_EVERY: Duration = Duration::from_secs(600);

/// 一句话最多这么多个字。 / The most characters in one message.
const MAX_WORDS: usize = 1000;

/// 世界里的一个地方。 / A place in the world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub dim: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GameModeName {
    Survival,
    Creative,
    Adventure,
    Spectator,
}

impl From<GameModeName> for GameMode {
    fn from(name: GameModeName) -> Self {
        match name {
            GameModeName::Survival => Self::Survival,
            GameModeName::Creative => Self::Creative,
            GameModeName::Adventure => Self::Adventure,
            GameModeName::Spectator => Self::Spectator,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DifficultyName {
    Peaceful,
    Easy,
    Normal,
    Hard,
}

impl From<DifficultyName> for Difficulty {
    fn from(name: DifficultyName) -> Self {
        match name {
            DifficultyName::Peaceful => Self::Peaceful,
            DifficultyName::Easy => Self::Easy,
            DifficultyName::Normal => Self::Normal,
            DifficultyName::Hard => Self::Hard,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Weather {
    Clear,
    Rain,
    Thunder,
}

impl From<Weather> for Sky {
    fn from(weather: Weather) -> Self {
        match weather {
            Weather::Clear => Self::Clear,
            Weather::Rain => Self::Rain,
            Weather::Thunder => Self::Thunder,
        }
    }
}

/// 改世界的一项，马上生效。 / One change to the world, in effect at once.
#[derive(Debug, Clone, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum WorldChange {
    Time {
        to: TimeOfDay,
    },
    Weather {
        to: Weather,
    },
    Difficulty {
        to: DifficultyName,
    },
    DefaultMode {
        to: GameModeName,
    },
    Rule {
        id: String,
        /// 布尔或者整数。 / A boolean or an integer.
        value: Value,
    },
    Spawn {
        at: Place,
    },
    Border {
        dim: String,
        size: f64,
        center: [f64; 2],
        seconds: u32,
    },
    Autosave {
        on: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum TimeOfDay {
    Named(NamedTime),
    Ticks(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NamedTime {
    Day,
    Noon,
    Night,
    Midnight,
}

impl TimeOfDay {
    /// 和 `/time set day` 那几个一样。 / The same as `/time set day` and the others.
    fn ticks(self) -> u32 {
        match self {
            Self::Named(NamedTime::Day) => 1000,
            Self::Named(NamedTime::Noon) => 6000,
            Self::Named(NamedTime::Night) => 13_000,
            Self::Named(NamedTime::Midnight) => 18_000,
            Self::Ticks(ticks) => ticks,
        }
    }
}

/// 话显示在哪。 / Where the words appear.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SayPlace {
    Chat,
    Title,
    Bar,
}

impl From<SayPlace> for panel::SayPlace {
    fn from(place: SayPlace) -> Self {
        match place {
            SayPlace::Chat => Self::Chat,
            SayPlace::Title => Self::Title,
            SayPlace::Bar => Self::Bar,
        }
    }
}

/// 界面上的 `WorldInfo` 和它一一对应。 / Matches `WorldInfo` in the UI.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorldInfo {
    source: Source,
    name: String,
    seed: String,
    hardcore: bool,
    day: i64,
    day_time: i64,
    time_running: bool,
    weather: &'static str,
    weather_left_ticks: Option<i32>,
    difficulty: &'static str,
    difficulty_locked: bool,
    default_mode: &'static str,
    spawn: Place,
    borders: Vec<Border>,
    autosave: bool,
    last_saved_ms: Option<u64>,
    packs: Vec<Pack>,
    dims: Vec<Dim>,
    size: Option<Size>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Source {
    Running,
    Saved,
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Border {
    dim: &'static str,
    x: f64,
    z: f64,
    size: f64,
    target_size: f64,
    left_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct Pack {
    id: String,
    on: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
struct Dim {
    id: &'static str,
    players: usize,
    chunks: usize,
    entities: usize,
    forced: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Size {
    bytes: u64,
    at_ms: u64,
    disk_free: u64,
}

impl WorldInfo {
    fn new(source: Source, name: String, view: View) -> Self {
        let (dim, at) = view.spawn;
        let (on, off) = view.packs;
        let packs = |ids: Vec<String>, on| ids.into_iter().map(move |id| Pack { id, on });
        Self {
            source,
            name,
            seed: view.seed.to_string(),
            hardcore: view.hardcore,
            day: view.time.div_euclid(DAY),
            day_time: view.time.rem_euclid(DAY),
            time_running: view.time_running && source == Source::Running,
            weather: view.weather.name(),
            weather_left_ticks: view.weather_left,
            difficulty: difficulty_name(view.difficulty),
            difficulty_locked: view.difficulty_locked,
            default_mode: game_mode_name(view.default_mode),
            spawn: Place {
                dim: dim.key().to_owned(),
                x: at.x.into(),
                y: at.y.into(),
                z: at.z.into(),
            },
            borders: DimId::ALL
                .iter()
                .zip(view.borders)
                .map(|(dim, border)| Border {
                    dim: dim.key(),
                    x: border.center[0],
                    z: border.center[1],
                    size: border.size,
                    target_size: border.target,
                    left_ms: border.left * MS_PER_TICK,
                })
                .collect(),
            autosave: view.autosave,
            last_saved_ms: None,
            packs: packs(on, true).chain(packs(off, false)).collect(),
            dims: Vec::new(),
            size: None,
        }
    }

    /// 除了自己会慢慢变的那些：时间、倒计时、正在移动的边界、岛上有多少东西。
    /// Without what drifts by itself: time, countdowns, a moving border, how much islands hold.
    fn settled(&self) -> Self {
        let mut settled = self.clone();
        (settled.day, settled.day_time) = (0, 0);
        settled.weather_left_ticks = self.weather_left_ticks.map(|_| 0);
        for border in &mut settled.borders {
            if border.left_ms > 0 {
                (border.size, border.left_ms) = (0.0, 1);
            }
        }
        for dim in &mut settled.dims {
            (dim.chunks, dim.entities) = (0, 0);
        }
        settled
    }

    /// 推了这一份之后过了 `passed`，界面照它自己往前数，数出来的和 `now` 对不对得上。
    /// `passed` after this one was pushed, whether what the UI has counted on to still fits `now`.
    fn still_fits(&self, now: &Self, passed: Duration) -> bool {
        let ticks = passed.as_millis() as i64 / MS_PER_TICK;
        let time = |info: &Self| info.day * DAY + info.day_time;
        let expected = time(self) + if self.time_running { ticks } else { 0 };
        // 服务器歇着时天气的倒计时也停着，停着和照走都算对得上。
        // The countdown stands still while the server is paused: either way fits.
        let weather = match (self.weather_left_ticks, now.weather_left_ticks) {
            (Some(before), Some(now)) => {
                let gone = i64::from(before) - i64::from(now);
                gone.abs().min((gone - ticks).abs())
            }
            _ => 0,
        };
        (time(now) - expected).abs() <= DRIFT && weather <= DRIFT && self.settled() == now.settled()
    }
}

/// 各处共用的一份：世界有多大，各个岛上次看到有多少东西，最近推了什么。
/// Shared by everything here: how big the world is, how much each island held when last seen, and
/// what was pushed last.
#[derive(Default)]
pub struct WorldHub {
    seen: Mutex<Seen>,
    measuring: AtomicBool,
    /// 刚改过，不等下一秒就看一眼。 / Something was changed; look now.
    touched: Notify,
}

#[derive(Default)]
struct Seen {
    counts: HashMap<u32, Counts>,
    size: Option<(PathBuf, Instant, Size)>,
    pushed: Option<WorldInfo>,
}

impl WorldHub {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 从界面改了东西：马上看一眼，推给别的窗口。
    /// The UI changed something: look at once and tell the other windows.
    pub fn touch(&self) {
        self.touched.notify_one();
    }

    /// 掉队的标签页要补的那份。 / What a tab that fell behind has to catch up on.
    #[cfg_attr(not(feature = "panel"), allow(dead_code))]
    pub fn catch_up(&self) -> Option<(&'static str, Value)> {
        let seen = self.seen();
        seen.pushed.as_ref().map(|info| (WORLD_EVENT, json!(info)))
    }

    /// 每个维度有多少东西。还在外面跑的岛用上次看到的数。
    /// How much each dimension holds, using what was last seen of islands still running.
    fn dims(&self, view: &View) -> Vec<Dim> {
        let counts = &mut self.seen().counts;
        counts.retain(|id, _| view.away.contains(id));
        counts.extend(view.islands.iter().map(|island| (island.id, *island)));
        let mut dims: Vec<Dim> = DimId::ALL
            .iter()
            .zip(view.forced)
            .map(|(dim, forced)| Dim {
                id: dim.key(),
                forced,
                ..Dim::default()
            })
            .collect();
        for island in counts.values() {
            let dim = &mut dims[island.dim.index()];
            dim.players += island.players;
            dim.chunks += island.chunks;
            dim.entities += island.entities;
        }
        dims
    }

    fn size(&self, directory: &Path) -> Option<Size> {
        let seen = self.seen();
        let (_, _, size) = seen.size.as_ref().filter(|(of, ..)| of == directory)?;
        Some(*size)
    }
}

/// 世界文件夹还没量过，或者量过很久了，就在后台量一次，量完推出去。要看遍每个文件，不让请求等。
/// Measure the world folder in the background when it has not been measured for long, and push the
/// result. It looks at every file, so no request waits for it.
fn measure(cx: Context<'_>, directory: &Path) {
    let hub = &cx.backend.world;
    let fresh = matches!(&hub.seen().size,
        Some((of, at, _)) if of == directory && at.elapsed() < MEASURE_EVERY);
    if fresh || hub.measuring.swap(true, Ordering::AcqRel) {
        return;
    }
    let (host, backend) = (cx.host.clone(), Arc::clone(cx.backend));
    let directory = directory.to_owned();
    host::spawn(async move {
        let measured = directory.clone();
        let size = task::spawn_blocking(move || panel::world_size(&measured)).await;
        let hub = &backend.world;
        if let Ok(Some((bytes, disk_free))) = size {
            let at_ms = now_ms();
            let size = Size {
                bytes,
                at_ms,
                disk_free,
            };
            hub.seen().size = Some((directory, Instant::now(), size));
        }
        hub.measuring.store(false, Ordering::Release);
        let cx = Context {
            host: &host,
            backend: &backend,
        };
        if cx.backend.server.handle().await.is_some() {
            hub.touch();
        } else if size.is_ok_and(|size| size.is_some())
            && let Ok(info) = info(cx).await
        {
            let _ = emit(&host, WORLD_EVENT, info);
        }
    });
}

/// 读停着的存档。读不出来时要说清楚：这时开服会在同一个文件夹里另建一个世界。
/// Read the stopped save. One that cannot be read has to be said: a start would make another world
/// in the same folder.
async fn read_save(directory: PathBuf) -> Answer<Option<panel::Saved>> {
    let name = folder_name(&directory);
    task::spawn_blocking(move || panel::saved(&directory))
        .await
        .map_err(|error| text!("读存档中断：{error}", "Reading the save failed: {error}"))?
        .map_err(|panel::Unreadable| {
            text!(
                "世界「{name}」的存档读不出来：level.dat 坏了，或者是旧版本的存档。先别开服，\
                 从备份恢复。",
                "The save of the world \"{name}\" cannot be read: level.dat is damaged, or it is \
                 from an old version. Do not start the server yet; restore a backup first."
            )
        })
}

fn not_running() -> Text {
    text!(
        "服务器没有在运行，启动之后才能做这件事。",
        "The server is not running. Start it to do this."
    )
}

pub fn stopping() -> Text {
    text!(
        "服务器正在停止，没有做成。",
        "The server is stopping; nothing was done."
    )
}

/// 世界的名字：它的文件夹叫什么。 / A world's name is that of its folder.
fn folder_name(directory: &Path) -> String {
    let name = directory.file_name().unwrap_or(directory.as_os_str());
    name.to_string_lossy().into_owned()
}

/// `level.dat` 每次存盘最后写，它的时间就是上次存完的时候。
/// Every save writes `level.dat`, so its time is when the last one happened.
fn last_saved(directory: &Path) -> Option<u64> {
    let written = std::fs::metadata(directory.join("level.dat")).ok()?;
    let since = written.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(since.as_millis() as u64)
}

/// 正在运行的世界。 / The running world.
async fn running(cx: Context<'_>, server: &ServerHandle) -> Answer<WorldInfo> {
    match tokio::time::timeout(LOOK_WAIT, server.look()).await {
        Ok(Ok(view)) => Ok(fill(cx, server, view).await),
        Ok(Err(panel::Stopped)) => Err(text!(
            "服务器正在停止，等它停好再看。",
            "The server is stopping. Look again once it has."
        )),
        Err(_) => Err(text!(
            "服务器卡住了，现在看不到世界。",
            "The server is stuck, so the world cannot be seen right now."
        )),
    }
}

/// 补上世界线程不管的几样。 / Add what the world thread does not know.
async fn fill(cx: Context<'_>, server: &ServerHandle, view: View) -> WorldInfo {
    let hub = &cx.backend.world;
    let dims = hub.dims(&view);
    let directory = server.world_directory().cloned().unwrap_or_default();
    let mut info = WorldInfo::new(Source::Running, folder_name(&directory), view);
    info.dims = dims;
    info.size = hub.size(&directory);
    let saved = task::spawn_blocking(move || last_saved(&directory)).await;
    info.last_saved_ms = saved.ok().flatten();
    info
}

/// 停着的世界，或者还没有的。 / The stopped world, or one that is yet to be made.
async fn stopped(cx: Context<'_>) -> Answer<WorldInfo> {
    let settings = settings::current(cx.host)?;
    let directory = host::server_directory(cx.host)?.join(&settings.level_name);
    let Some(saved) = read_save(directory.clone()).await? else {
        return Ok(unmade(&settings));
    };
    let mut info = WorldInfo::new(Source::Saved, folder_name(&directory), saved.view);
    info.last_saved_ms = last_saved(&directory);
    info.size = cx.backend.world.size(&directory);
    measure(cx, &directory);
    Ok(info)
}

/// 还没有世界：照设置说开服会建出什么样的。
/// No world yet: what a start would make, by the settings.
fn unmade(settings: &ServerSettings) -> WorldInfo {
    let named = |name: &str| match name {
        "peaceful" => "peaceful",
        "easy" => "easy",
        "hard" => "hard",
        _ => "normal",
    };
    let mode = |name: &str| match name {
        "creative" => "creative",
        "adventure" => "adventure",
        "spectator" => "spectator",
        _ => "survival",
    };
    WorldInfo {
        source: Source::None,
        name: settings.level_name.clone(),
        seed: settings.level_seed.clone(),
        hardcore: settings.hardcore,
        day: 0,
        day_time: 0,
        time_running: false,
        weather: Sky::Clear.name(),
        weather_left_ticks: None,
        difficulty: named(&settings.difficulty),
        difficulty_locked: false,
        default_mode: mode(&settings.game_mode),
        spawn: Place {
            dim: DimId::Overworld.key().to_owned(),
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        borders: Vec::new(),
        autosave: true,
        last_saved_ms: None,
        packs: Vec::new(),
        dims: Vec::new(),
        size: None,
    }
}

pub async fn info(cx: Context<'_>) -> Answer<WorldInfo> {
    match cx.backend.server.handle().await {
        Some(server) => running(cx, &server).await,
        None => stopped(cx).await,
    }
}

/// 跟着一次运行，世界变了就推 `bamboo://world`。服务端停下时由控制器取消。没有界面开着时不去看。
///
/// Follow one run and push `bamboo://world` when the world changes. The controller cancels it
/// when the server stops. It does not look while no UI is open.
pub async fn follow(host: AppHandle, backend: Arc<Backend>, server: ServerHandle) {
    let cx = Context {
        host: &host,
        backend: &backend,
    };
    // 上一次运行的岛和这一次的编号会重。 / Islands of the last run may share numbers with these.
    {
        let mut seen = backend.world.seen();
        seen.counts.clear();
        seen.pushed = None;
    }
    server.world_opened().await;
    let directory = server.world_directory().cloned();
    let mut every = tokio::time::interval(LOOK_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut pushed_at: Option<Instant> = None;
    loop {
        tokio::select! {
            _ = every.tick() => {}
            () = backend.world.touched.notified() => {}
        }
        if !host::listened(&host) {
            pushed_at = None;
            continue;
        }
        if let Some(directory) = &directory {
            measure(cx, directory);
        }
        let Ok(now) = running(cx, &server).await else {
            continue;
        };
        let known = {
            let seen = backend.world.seen();
            let passed = pushed_at.map(|at| at.elapsed());
            passed.is_some_and(|passed| {
                let last = seen.pushed.as_ref();
                passed < SYNC_EVERY && last.is_some_and(|last| last.still_fits(&now, passed))
            })
        };
        if !known {
            backend.world.seen().pushed = Some(now.clone());
            pushed_at = Some(Instant::now());
            let _ = emit(&host, WORLD_EVENT, now);
        }
    }
}

/// 界面给的维度名。 / A dimension by its name.
fn dimension(key: &str) -> Answer<DimId> {
    DimId::from_key(key).ok_or_else(|| {
        text!(
            "没有叫「{key}」的维度。",
            "There is no dimension called \"{key}\"."
        )
    })
}

/// 核对一个地方到得了。范围照官方 `Level.isInSpawnableBounds`。
/// Check that a place can be reached, within vanilla's `Level.isInSpawnableBounds`.
pub fn place(place: &Place) -> Answer<(DimId, Vec3)> {
    let dim = dimension(&place.dim)?;
    let sideways = |value: f64| (-MAX_HORIZONTAL..MAX_HORIZONTAL).contains(&value);
    if !sideways(place.x) || !sideways(place.z) || !(-MAX_VERTICAL..MAX_VERTICAL).contains(&place.y)
    {
        return Err(text!(
            "这个坐标在世界外面。",
            "Those coordinates are outside the world."
        ));
    }
    Ok((dim, Vec3::new(place.x, place.y, place.z)))
}

impl WorldChange {
    /// 核对好，换成世界线程认的样子。 / Checked, in the form the world thread takes.
    fn check(self) -> Answer<panel::WorldChange> {
        Ok(match self {
            Self::Time { to } => {
                let ticks = to.ticks();
                if i64::from(ticks) >= DAY {
                    return Err(text!(
                        "一天里的时间在 0 到 23999 之间。",
                        "The time of day is between 0 and 23999."
                    ));
                }
                panel::WorldChange::Time(ticks)
            }
            Self::Weather { to } => panel::WorldChange::Weather(to.into()),
            Self::Difficulty { to } => panel::WorldChange::Difficulty(to.into()),
            Self::DefaultMode { to } => panel::WorldChange::DefaultMode(to.into()),
            Self::Rule { id, value } => rule_change(&id, &value)?,
            Self::Spawn { at } => {
                let (dim, at) = place(&at)?;
                panel::WorldChange::Spawn(dim, BlockPos::containing(at))
            }
            Self::Border {
                dim,
                size,
                center,
                seconds,
            } => {
                let dim = dimension(&dim)?;
                if !(1.0..=MAX_SIZE).contains(&size) {
                    return Err(text!(
                        "世界边界的边长在 1 到 {MAX_SIZE} 之间。",
                        "A world border is between 1 and {MAX_SIZE} blocks wide."
                    ));
                }
                let near = |value: &f64| value.abs() <= MAX_CENTER_COORDINATE;
                if !center.iter().all(near) {
                    return Err(text!(
                        "世界边界的中心离原点最远 {MAX_CENTER_COORDINATE} 格。",
                        "The centre of a world border is at most {MAX_CENTER_COORDINATE} blocks \
                         from the origin."
                    ));
                }
                let ticks = seconds.checked_mul(20).filter(|t| *t <= i32::MAX as u32);
                let ticks = ticks.ok_or_else(|| {
                    text!(
                        "边界移动的时间太长了。",
                        "The border would take too long to move."
                    )
                })?;
                panel::WorldChange::Border {
                    dim,
                    size,
                    center,
                    ticks,
                }
            }
            Self::Autosave { on } => panel::WorldChange::Autosave(on),
        })
    }
}

fn rule_change(id: &str, value: &Value) -> Answer<panel::WorldChange> {
    let index = RULES
        .iter()
        .position(|rule| rule.identifier == id && rule.enabled);
    let index = index.ok_or_else(|| {
        text!(
            "没有叫「{id}」的游戏规则。",
            "There is no game rule called \"{id}\"."
        )
    })?;
    let rule = &RULES[index];
    let value = match rule.kind {
        GameRuleKind::Bool => value
            .as_bool()
            .map(SettingValue::from)
            .ok_or_else(|| text!("这条规则只能开或者关。", "This rule can only be on or off.")),
        GameRuleKind::Int => {
            let (min, max) = (rule.min, rule.max);
            let number = value.as_i64().and_then(|value| i32::try_from(value).ok());
            let number = number.filter(|value| (min..=max).contains(value));
            number.map(SettingValue::from).ok_or_else(|| {
                text!(
                    "这条规则要一个 {min} 到 {max} 之间的整数。",
                    "This rule takes a whole number between {min} and {max}."
                )
            })
        }
    }?;
    Ok(panel::WorldChange::Rule(index, value))
}

/// 这次真的改了什么，给大事记。写法和命令改的一样。
/// What really changed, for the timeline, written like changes made by commands.
fn changed(change: &panel::WorldChange, done: &WorldChanged) -> Option<Event> {
    use panel::WorldChange::*;
    let (before, after) = (&done.before, &done.after);
    let both = |write: &dyn Fn(&View) -> String| (write(before), write(after));
    let mut area = Area::World;
    let (what, (from, to)) = match change {
        Time(_) => ("time", both(&|view| view.time.rem_euclid(DAY).to_string())),
        Weather(_) => ("weather", both(&|view| view.weather.name().to_owned())),
        Difficulty(_) => (
            "difficulty",
            both(&|view| difficulty_name(view.difficulty).to_owned()),
        ),
        DefaultMode(_) => (
            "defaultMode",
            both(&|view| game_mode_name(view.default_mode).to_owned()),
        ),
        Rule(index, _) => {
            area = Area::Rule;
            let (from, to) = done.rule.as_ref()?;
            (RULES[*index].identifier, (from.property(), to.property()))
        }
        Spawn(..) => (
            "spawn",
            both(&|view| {
                let (dim, at) = view.spawn;
                format!("{} {} {} {}", dim.key(), at.x, at.y, at.z)
            }),
        ),
        Border { dim, .. } => (
            "border",
            both(&|view| {
                let border = &view.borders[dim.index()];
                border_text(*dim, border.target, border.center)
            }),
        ),
        Autosave(_) => ("autosave", both(&|view| view.autosave.to_string())),
    };
    (from != to).then(|| Event::Changed {
        by: host::WHO,
        area,
        what: what.to_owned(),
        from,
        to,
    })
}

pub async fn change(cx: Context<'_>, change: WorldChange) -> Answer<WorldInfo> {
    let change = change.check()?;
    let server = cx.backend.server.handle().await.ok_or_else(not_running)?;
    let (host, backend) = (cx.host.clone(), Arc::clone(cx.backend));
    within(CHANGE_WAIT, async move {
        let cx = Context {
            host: &host,
            backend: &backend,
        };
        let done = server.change_world(change.clone()).await;
        let done = done.map_err(|panel::Stopped| stopping())?;
        if let panel::WorldChange::Difficulty(to) = change
            && done.after.difficulty != to
        {
            return Err(text!(
                "极限模式的难度固定是困难。",
                "A hardcore world always stays on hard."
            ));
        }
        if let Some(event) = changed(&change, &done) {
            backend.note(&host, &event);
        }
        backend.world.touch();
        // 岛都停放着时才改，那一眼没有数岛上的东西，另看一次。
        // The change does not count what islands hold, so look once more.
        running(cx, &server).await
    })
    .await
}

/// 界面上的 `GameRule`。 / `GameRule` in the UI.
#[derive(Debug, Serialize)]
pub struct GameRule {
    id: &'static str,
    category: &'static str,
    value: Value,
    default: Value,
    min: Option<i32>,
    max: Option<i32>,
}

pub async fn rules(cx: Context<'_>) -> Answer<Vec<GameRule>> {
    let values = match cx.backend.server.handle().await {
        Some(server) => match tokio::time::timeout(LOOK_WAIT, server.game_rules()).await {
            Ok(Ok(values)) => Some(values),
            Ok(Err(panel::Stopped)) => return Err(stopping()),
            Err(_) => {
                return Err(text!(
                    "服务器卡住了，现在看不到游戏规则。",
                    "The server is stuck, so the game rules cannot be seen right now."
                ));
            }
        },
        None => {
            let settings = settings::current(cx.host)?;
            let directory = host::server_directory(cx.host)?.join(&settings.level_name);
            read_save(directory).await?.map(|saved| saved.rules)
        }
    };
    let shown = |(index, rule): (usize, &'static panel::GameRuleDef)| {
        let default = match rule.kind {
            GameRuleKind::Bool => SettingValue::from(rule.default_bool),
            GameRuleKind::Int => rule.default_int.into(),
        };
        let value = values.as_ref().map_or(&default, |values| &values[index]);
        let int = rule.kind == GameRuleKind::Int;
        GameRule {
            id: rule.identifier,
            category: rule.category.trim_start_matches("minecraft:"),
            value: value.clone().into(),
            default: default.into(),
            min: int.then_some(rule.min),
            max: int.then_some(rule.max),
        }
    };
    let rules = RULES.iter().enumerate().filter(|(_, rule)| rule.enabled);
    Ok(rules.map(shown).collect())
}

/// 一句要给人看的话：去掉两头的空白，不能是空的，也不能太长。
/// Something for people to read: trimmed, neither empty nor too long.
pub fn words(text: &str) -> Answer<String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(text!("要说的话是空的。", "There is nothing to say."));
    }
    if text.chars().count() > MAX_WORDS {
        return Err(text!(
            "一次最多说 {MAX_WORDS} 个字。",
            "At most {MAX_WORDS} characters at a time."
        ));
    }
    Ok(text.to_owned())
}

pub async fn say(
    cx: Context<'_>,
    text: String,
    place: SayPlace,
    to: Option<Vec<String>>,
) -> Answer<Value> {
    let text = words(&text)?;
    // 认不出的当作不在线。 / An unreadable one counts as not online.
    let to = to.map(|to| to.iter().filter_map(|uuid| uuid.parse().ok()).collect());
    let server = cx.backend.server.handle().await.ok_or_else(not_running)?;
    let (host, backend) = (cx.host.clone(), Arc::clone(cx.backend));
    within(CHANGE_WAIT, async move {
        let said = server.say(text.clone(), place.into(), to).await;
        let reached = said.map_err(|panel::Stopped| stopping())?;
        // 没有人听到就不算说过。 / Nobody heard it, so nothing was said.
        if reached > 0 {
            let by = host::WHO;
            backend.note(&host, &Event::Said { by, text });
        }
        Ok(json!({ "reached": reached }))
    })
    .await
}

pub async fn save(cx: Context<'_>) -> Answer<Value> {
    let server = cx.backend.server.handle().await.ok_or_else(not_running)?;
    let begun = Instant::now();
    match tokio::time::timeout(SAVE_WAIT, server.save_world()).await {
        Ok(Ok(SaveEnd::Done)) => {
            cx.backend.world.touch();
            Ok(json!({ "tookMs": begun.elapsed().as_millis() as u64 }))
        }
        Ok(Ok(SaveEnd::Failed)) => Err(text!(
            "有东西没能写进硬盘。控制台里的红字写着原因，多半是硬盘满了或者没有权限。",
            "Something could not be written to disk. The red lines in the console say why; a full \
             disk or missing permission is most likely."
        )),
        Ok(Ok(SaveEnd::BackingUp)) => Err(text!(
            "正在备份世界，等它做完再存。",
            "The world is being backed up. Save once that is done."
        )),
        Ok(Err(panel::Stopped)) => Err(text!(
            "服务器正在停止，停的时候会存盘。",
            "The server is stopping, and saves as it does."
        )),
        Err(_) => Err(text!(
            "十分钟还没存完，它还在后台继续存。",
            "Saving has taken over ten minutes and still goes on in the background."
        )),
    }
}

#[cfg(test)]
impl WorldHub {
    /// 上一次运行推过的。 / Something a run pushed.
    #[cfg_attr(not(feature = "panel"), allow(dead_code))]
    pub fn pretend_pushed(&self) {
        self.seen().pushed = Some(unmade(&ServerSettings::default()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> WorldInfo {
        WorldInfo {
            source: Source::Running,
            weather: "rain",
            weather_left_ticks: Some(5000),
            time_running: true,
            day: 3,
            day_time: 23_990,
            borders: vec![Border {
                dim: "minecraft:overworld",
                x: 0.0,
                z: 0.0,
                size: 90.0,
                target_size: 50.0,
                left_ms: 4000,
            }],
            dims: vec![Dim {
                id: "minecraft:overworld",
                chunks: 100,
                ..Dim::default()
            }],
            ..unmade(&ServerSettings::default())
        }
    }

    /// 界面自己数得出来的不用再推；真的变了的马上推。
    /// What the UI can count on its own is not pushed again; a real change is, at once.
    #[test]
    fn only_real_changes_are_pushed_before_the_next_sync() {
        let before = world();
        let second = Duration::from_secs(1);
        let mut now = before.clone();
        // 过了半夜，天数加一。 / Past midnight the day goes up.
        (now.day, now.day_time) = (4, 10);
        now.weather_left_ticks = Some(4980);
        (now.borders[0].size, now.borders[0].left_ms) = (80.0, 3000);
        now.dims[0].chunks = 140;
        assert!(before.still_fits(&now, second));
        assert!(!before.still_fits(&now, second * 9), "the server is slow");
        let mut slept = now.clone();
        slept.day_time = 1000;
        assert!(!before.still_fits(&slept, second));
        type Edit = fn(&mut WorldInfo);
        let edits: [Edit; 7] = [
            |info| info.weather = "clear",
            |info| info.weather_left_ticks = None,
            |info| info.borders[0].target_size = 60.0,
            |info| info.borders[0].left_ms = 0,
            |info| info.dims[0].players = 1,
            |info| info.autosave = false,
            |info| info.last_saved_ms = Some(1),
        ];
        for (index, edit) in edits.into_iter().enumerate() {
            let mut changed = now.clone();
            edit(&mut changed);
            assert!(!before.still_fits(&changed, second), "{index}");
        }
    }

    fn checked(change: Value) -> Answer<panel::WorldChange> {
        serde_json::from_value::<WorldChange>(change)
            .unwrap()
            .check()
    }

    #[test]
    fn changes_are_checked_before_they_reach_the_world() {
        for (change, expected) in [
            (
                json!({"kind": "time", "to": "midnight"}),
                panel::WorldChange::Time(18_000),
            ),
            (
                json!({"kind": "time", "to": 0}),
                panel::WorldChange::Time(0),
            ),
            (
                json!({"kind": "border", "dim": "minecraft:the_end", "size": 1, "center": [0.5, -3],
                    "seconds": 60}),
                panel::WorldChange::Border {
                    dim: DimId::End,
                    size: 1.0,
                    center: [0.5, -3.0],
                    ticks: 1200,
                },
            ),
            (
                json!({"kind": "spawn",
                    "at": {"dim": "minecraft:overworld", "x": -0.5, "y": 64, "z": 7.9}}),
                panel::WorldChange::Spawn(
                    DimId::Overworld,
                    BlockPos::containing(Vec3::new(-1.0, 64.0, 7.0)),
                ),
            ),
        ] {
            assert_eq!(checked(change.clone()), Ok(expected), "{change}");
        }
        let border = |size: f64, x: f64, seconds: u32| {
            json!({"kind": "border", "dim": "minecraft:overworld", "size": size,
                "center": [x, 0], "seconds": seconds})
        };
        for bad in [
            json!({"kind": "time", "to": 24_000}),
            json!({"kind": "rule", "id": "minecraft:nothing", "value": true}),
            json!({"kind": "rule", "id": "minecraft:keep_inventory", "value": 1}),
            json!({"kind": "rule", "id": "minecraft:random_tick_speed", "value": -1}),
            json!({"kind": "rule", "id": "minecraft:random_tick_speed", "value": 1.5}),
            json!({"kind": "rule", "id": "minecraft:random_tick_speed", "value": 1u64 << 40}),
            json!({"kind": "spawn", "at": {"dim": "here", "x": 0, "y": 0, "z": 0}}),
            json!({"kind": "spawn", "at": {"dim": "minecraft:overworld", "x": 3e7, "y": 0, "z": 0}}),
            border(0.5, 0.0, 0),
            border(1e9, 0.0, 0),
            border(100.0, 1e9, 0),
            border(100.0, 0.0, u32::MAX),
        ] {
            assert!(checked(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn words_are_trimmed_and_neither_empty_nor_endless() {
        assert_eq!(words(" /stop @a \n").unwrap(), "/stop @a");
        assert!(words(" \n ").is_err());
        assert!(words(&"长".repeat(MAX_WORDS)).is_ok());
        assert!(words(&"长".repeat(MAX_WORDS + 1)).is_err());
    }
}
