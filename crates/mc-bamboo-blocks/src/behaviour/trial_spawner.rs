//! `TrialSpawner` / `TrialSpawnerState` / `TrialSpawnerStateData` 的服务端状态机。
//!
//! 官方这一个类同时管一场试炼的六个状态、玩家探测、刷怪、奖励弹出、不祥试炼切换和
//! 存档。这里把世界副作用收在 [`TrialSpawnerContext`] 里，状态机本身不碰实体表和网络包，
//! 既能挂到方块实体的 ticker 上，也能逐刻对拍。字段、codec 的省略规则、状态转移和事件
//! 编号都在 26.3 的字节码与数据包上核对过。

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{components::cursor::parse_identifier, item::ItemStack};

use crate::{
    LegacyRandom,
    archive::tag::{self, field, put},
    entity::{
        ctx::BlockView,
        mob::{MobType, natural, spawn::SpawnReason},
    },
    level::Effect,
    state::{OMINOUS, TRIAL_SPAWNER_STATE, TrialSpawnerState},
};

/// FullConfig 和状态数据省略的可选键不能从旧存档合并回来。
/// Optional keys omitted by the config or state codec must not return from preserved disk data.
pub const TRIAL_SPAWNER_KEYS: &[&str] = &[
    "normal_config",
    "ominous_config",
    "target_cooldown_length",
    "required_player_range",
    "registered_players",
    "current_mobs",
    "cooldown_ends_at",
    "next_mob_spawns_at",
    "total_mobs_spawned",
    "spawn_data",
    "ejecting_loot_table",
];

/// 官方 `TrialSpawnerConfig.DEFAULT.ticksBetweenItemSpawners()`。
pub const TICKS_BETWEEN_ITEM_SPAWNERS: i64 = 160;
/// `TrialSpawner$FullConfig` 的默认冷却和玩家范围。
pub const DEFAULT_TARGET_COOLDOWN_LENGTH: i32 = 36_000;
pub const DEFAULT_REQUIRED_PLAYER_RANGE: i32 = 14;
/// `TrialSpawnerState.DELAY_BEFORE_EJECT_AFTER_KILLING_LAST_MOB`。
const DELAY_BEFORE_EJECT: f32 = 40.0;
/// `TrialSpawnerState.TIME_BETWEEN_EACH_EJECTION`。
const TIME_BETWEEN_EACH_EJECTION: f32 = 30.0;
/// 每 20 刻扫一次附近玩家。
const DELAY_BETWEEN_PLAYER_SCANS: i64 = 20;
/// `TRIAL_OMEN_PER_BAD_OMEN_LEVEL`。
const TRIAL_OMEN_PER_BAD_OMEN_LEVEL: i32 = 18_000;

/// `LevelEvent` 里试炼刷怪笼用的编号。
pub mod level_event {
    pub const SPAWN_MOB_AT_SPAWNER: i32 = 3011;
    pub const SPAWN_MOB_AT_MOB: i32 = 3012;
    pub const DETECT_PLAYER: i32 = 3013;
    pub const EJECT_ITEM: i32 = 3014;
    pub const DETECT_PLAYER_OMINOUS: i32 = 3019;
    pub const OMINOUS_ACTIVATE: i32 = 3020;
}

/// `TrialSpawner$FlameParticle.encode()`。
pub mod flame_particle {
    pub const NORMAL: i32 = 0;
    pub const OMINOUS: i32 = 1;
}

/// 一组带权重的条目，`WeightedList` 的顺序和取数照官方。
#[derive(Debug, Clone, PartialEq)]
pub struct Weighted<T> {
    pub data: T,
    pub weight: i32,
}

impl<T> Weighted<T> {
    pub const fn new(data: T, weight: i32) -> Self {
        Self { data, weight }
    }
}

/// `TrialSpawnerConfig` 的服务端可用形式；`spawn_data` 保留官方的复合标签原样。
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub spawn_range: i32,
    pub total_mobs: f32,
    pub simultaneous_mobs: f32,
    pub total_mobs_added_per_player: f32,
    pub simultaneous_mobs_added_per_player: f32,
    pub ticks_between_spawn: i32,
    pub spawn_potentials: Vec<Weighted<Tag>>,
    pub loot_tables_to_eject: Vec<Weighted<String>>,
    pub items_to_drop_when_ominous: String,
    /// `ticks_between_item_spawners`，官方缺省 160。
    pub ticks_between_item_spawners: i64,
    /// 存档里的原始配置；注册表引用是字符串，内联配置是复合标签。
    pub raw: Tag,
}

pub const DEFAULT_LOOT_TABLE: &str = "minecraft:spawners/trial_chamber/consumables";
pub const DEFAULT_KEY_LOOT_TABLE: &str = "minecraft:spawners/trial_chamber/key";
pub const DEFAULT_ITEMS_TO_DROP_WHEN_OMINOUS: &str =
    "minecraft:spawners/trial_chamber/items_to_drop_when_ominous";

impl Default for Config {
    fn default() -> Self {
        Self {
            spawn_range: 4,
            total_mobs: 6.0,
            simultaneous_mobs: 2.0,
            total_mobs_added_per_player: 2.0,
            simultaneous_mobs_added_per_player: 1.0,
            ticks_between_spawn: 40,
            spawn_potentials: Vec::new(),
            loot_tables_to_eject: vec![
                Weighted::new(DEFAULT_LOOT_TABLE.to_owned(), 1),
                Weighted::new(DEFAULT_KEY_LOOT_TABLE.to_owned(), 1),
            ],
            items_to_drop_when_ominous: DEFAULT_ITEMS_TO_DROP_WHEN_OMINOUS.to_owned(),
            ticks_between_item_spawners: TICKS_BETWEEN_ITEM_SPAWNERS,
            raw: Tag::Compound(Vec::new()),
        }
    }
}

impl Config {
    /// 官方 `calculateTargetTotalMobs` / `calculateTargetSimultaneousMobs`：`floor(base + per * add)`。
    /// 坏配置里的 NaN / 无穷按官方的 Java 强转成 int 的饱和结果处理，不 panic。
    fn target(base: f32, per: f32, additional: i32) -> i32 {
        let value = f64::from(base) + f64::from(per) * f64::from(additional);
        if !value.is_finite() {
            return if value.is_sign_negative() {
                i32::MIN
            } else {
                i32::MAX
            };
        }
        value
            .floor()
            .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
    }

    pub fn target_total_mobs(&self, additional_players: i32) -> i32 {
        Self::target(
            self.total_mobs,
            self.total_mobs_added_per_player,
            additional_players,
        )
    }

    pub fn target_simultaneous_mobs(&self, additional_players: i32) -> i32 {
        Self::target(
            self.simultaneous_mobs,
            self.simultaneous_mobs_added_per_player,
            additional_players,
        )
    }

    /// 读取注册表引用或内联配置。单独读取失败时返回默认配置。
    /// Read a registry reference or inline config, defaulting on standalone failure.
    pub fn read(raw: &Tag) -> Self {
        Self::holder(raw).unwrap_or_default()
    }

    fn holder(raw: &Tag) -> Option<Self> {
        match raw {
            Tag::String(id) => {
                let key = parse_identifier(id).ok()?;
                registered_config(&key)
            }
            Tag::Compound(_) => Some(Self::inline(raw)),
            _ => None,
        }
    }

    fn inline(raw: &Tag) -> Self {
        let mut out = Self::default();
        let number = |key, default| {
            field(raw, key)
                .and_then(|tag| tag::java_f32(tag).ok())
                .filter(|n| n.is_finite() && *n >= 0.0)
                .unwrap_or(default)
        };
        out.spawn_range = int_in(raw, "spawn_range", out.spawn_range, 1, 128);
        out.total_mobs = number("total_mobs", out.total_mobs);
        out.simultaneous_mobs = number("simultaneous_mobs", out.simultaneous_mobs);
        out.total_mobs_added_per_player = number(
            "total_mobs_added_per_player",
            out.total_mobs_added_per_player,
        );
        out.simultaneous_mobs_added_per_player = number(
            "simultaneous_mobs_added_per_player",
            out.simultaneous_mobs_added_per_player,
        );
        out.ticks_between_spawn = int_in(
            raw,
            "ticks_between_spawn",
            out.ticks_between_spawn,
            0,
            i32::MAX,
        );
        if let Some(items) = field(raw, "spawn_potentials") {
            out.spawn_potentials = weighted(items, |data| {
                matches!(field(data, "entity"), Some(Tag::Compound(_))).then(|| data.clone())
            })
            .unwrap_or_default();
        }
        if let Some(items) =
            field(raw, "loot_tables_to_eject").and_then(|items| weighted(items, resource_key))
        {
            out.loot_tables_to_eject = items;
        }
        if let Some(table) = field(raw, "items_to_drop_when_ominous").and_then(resource_key) {
            out.items_to_drop_when_ominous = table;
        }
        out.raw = raw.clone();
        out
    }

    /// 按 `DIRECT_CODEC` 写内联配置。刷怪蛋覆盖注册表引用后也使用这些字段。
    /// Encode the direct value, including after an egg overrides a registry entry.
    pub fn write(&self) -> Vec<(String, Tag)> {
        let mut out = Vec::new();
        if self.spawn_range != 4 {
            put(&mut out, "spawn_range", Tag::Int(self.spawn_range));
        }
        for (key, value, default) in [
            ("total_mobs", self.total_mobs, 6.0),
            ("simultaneous_mobs", self.simultaneous_mobs, 2.0),
            (
                "total_mobs_added_per_player",
                self.total_mobs_added_per_player,
                2.0,
            ),
            (
                "simultaneous_mobs_added_per_player",
                self.simultaneous_mobs_added_per_player,
                1.0,
            ),
        ] {
            if value != default {
                put(&mut out, key, Tag::Float(value));
            }
        }
        if self.ticks_between_spawn != 40 {
            put(
                &mut out,
                "ticks_between_spawn",
                Tag::Int(self.ticks_between_spawn),
            );
        }
        if !self.spawn_potentials.is_empty() {
            put(
                &mut out,
                "spawn_potentials",
                write_weighted(&self.spawn_potentials, Clone::clone),
            );
        }
        if !matches!(self.loot_tables_to_eject.as_slice(), [a, b] if a.data == DEFAULT_LOOT_TABLE && b.data == DEFAULT_KEY_LOOT_TABLE && a.weight == 1 && b.weight == 1)
        {
            put(
                &mut out,
                "loot_tables_to_eject",
                write_weighted(&self.loot_tables_to_eject, |key| Tag::String(key.clone())),
            );
        }
        if self.items_to_drop_when_ominous != DEFAULT_ITEMS_TO_DROP_WHEN_OMINOUS {
            put(
                &mut out,
                "items_to_drop_when_ominous",
                Tag::String(self.items_to_drop_when_ominous.clone()),
            );
        }
        out
    }

    /// `TrialSpawnerConfig.withSpawning(type)`：其余字段照旧，刷怪表换成只有一条
    /// `{entity: {id}}`、权重 1。结果是内联配置，存档时按 `DIRECT_CODEC` 写出。
    ///
    /// `TrialSpawnerConfig.withSpawning(type)`: every other field stays, and the spawn list
    /// becomes the single entry `{entity: {id}}` with weight 1. The result is an inline config,
    /// written with `DIRECT_CODEC`.
    pub fn with_spawning(&self, entity_id: &str) -> Self {
        self.with_spawning_data(entity_id, None)
    }

    fn with_spawning_data(&self, entity_id: &str, patch: Option<&Tag>) -> Self {
        let mut entity = Tag::Compound(vec![("id".to_owned(), Tag::String(entity_id.to_owned()))]);
        if let Some(patch) = patch {
            entity.merge_from(patch);
        }
        let data = Tag::Compound(vec![("entity".to_owned(), entity)]);
        let mut config = Self {
            spawn_potentials: vec![Weighted::new(data, 1)],
            ..self.clone()
        };
        config.raw = Tag::Compound(config.write());
        config
    }
}

// 内置定义只在首次遇到引用时解码。活实例持有自己的值，后续逐刻不再查表。
// Decode built-ins on the first reference. Live spawners own their values and never look them up on tick.
fn registered_config(key: &str) -> Option<Config> {
    if let Some(world) = mc_bamboo_data::world_registries::active()
        && world.keyed(mc_bamboo_data::keyed::TRIAL_SPAWNER).is_some()
    {
        let json = mc_bamboo_data::keyed::trial_spawner(key)?;
        let mut config = Config::inline(&mc_bamboo_nbt::json::json_text_to_tag(&json)?);
        config.raw = Tag::String(key.to_owned());
        return Some(config);
    }

    static CORE: LazyLock<BTreeMap<String, Config>> = LazyLock::new(|| {
        mc_bamboo_data::world_registries::CORE_FILES
            .iter()
            .filter_map(|(file, json)| {
                let path = file
                    .strip_prefix("minecraft/trial_spawner/")?
                    .strip_suffix(".json")?;
                let tag = mc_bamboo_nbt::json::json_to_tag(&serde_json::from_str(json).ok()?);
                let mut config = Config::inline(&tag);
                let key = format!("minecraft:{path}");
                config.raw = Tag::String(key.clone());
                Some((key, config))
            })
            .collect()
    });
    CORE.get(key).cloned()
}

fn int_in(tag: &Tag, key: &str, default: i32, min: i32, max: i32) -> i32 {
    field(tag, key)
        .and_then(|value| tag::java_i32(value).ok())
        .filter(|n| (min..=max).contains(n))
        .unwrap_or(default)
}

fn resource_key(tag: &Tag) -> Option<String> {
    let Tag::String(key) = tag else { return None };
    parse_identifier(key).ok()
}

fn weighted<T>(items: &Tag, data: impl Fn(&Tag) -> Option<T>) -> Option<Vec<Weighted<T>>> {
    let Tag::List(items) = items else { return None };
    let mut total = 0_i32;
    items
        .iter()
        .map(|entry| {
            let value = data(field(entry, "data")?)?;
            let weight = int_in(entry, "weight", 1, 0, i32::MAX);
            total = total.checked_add(weight)?;
            Some(Weighted::new(value, weight))
        })
        .collect()
}

fn write_weighted<T>(items: &[Weighted<T>], data: impl Fn(&T) -> Tag) -> Tag {
    Tag::List(
        items
            .iter()
            .map(|entry| {
                Tag::Compound(vec![
                    ("data".into(), data(&entry.data)),
                    ("weight".into(), Tag::Int(entry.weight)),
                ])
            })
            .collect(),
    )
}

/// `WeightedList.getRandom(random)`：总权重为 0 时不取随机数。
fn pick<T: Clone>(items: &[Weighted<T>], random: &LegacyRandom) -> Option<T> {
    let total: i32 = items
        .iter()
        .try_fold(0_i32, |sum, item| sum.checked_add(item.weight))?;
    if total <= 0 {
        return None;
    }
    let mut ticket = random.next_int(total);
    for item in items {
        if ticket < item.weight {
            return Some(item.data.clone());
        }
        ticket -= item.weight;
    }
    None
}

/// `FullConfig`：普通 / 不祥两份配置加冷却长度、玩家范围。
#[derive(Debug, Clone, PartialEq)]
pub struct FullConfig {
    pub normal: Config,
    pub ominous: Config,
    pub target_cooldown_length: i32,
    pub required_player_range: i32,
    /// `normal_config` / `ominous_config` 的原始标签（可能是注册表引用）。
    pub normal_raw: Option<Tag>,
    pub ominous_raw: Option<Tag>,
    /// 引用还要按本世界的 `trial_spawner` 表再解析一次。进程里有包改过按键表、而读的线程
    /// 绑着的不是带启动表的世界时（世界生成和放置地物时绑的是内置数据），先按内置表读，留到
    /// 方块实体第一次在世界线程上跑时（[`FullConfig::resolve_references`]）定下来。
    ///
    /// The references still need one resolution against this world's `trial_spawner` table.
    /// When packs changed keyed tables somewhere in the process and the reading thread is bound
    /// to something other than a world with startup tables (world generation and feature
    /// placement bind the built-in data), the built-in table answers first and the block entity
    /// settles it on its first run on a world thread ([`FullConfig::resolve_references`]).
    pub pending_references: bool,
}

impl Default for FullConfig {
    fn default() -> Self {
        Self {
            normal: Config::default(),
            ominous: Config::default(),
            target_cooldown_length: DEFAULT_TARGET_COOLDOWN_LENGTH,
            required_player_range: DEFAULT_REQUIRED_PLAYER_RANGE,
            normal_raw: None,
            ominous_raw: None,
            pending_references: false,
        }
    }
}

impl FullConfig {
    pub fn read(tag: &Tag) -> Self {
        // 这个线程显式绑着内置数据（世界生成）、看不到本世界的表时，引用先留着。别的线程按它
        // 看得到的表当场定。
        // Keep the references while this thread is explicitly bound to built-in data (world
        // generation) and cannot see the world's table. Other threads settle on the table they see.
        let deferred = mc_bamboo_data::keyed::pack_tables_seen()
            && mc_bamboo_data::world_data::in_built_in_scope()
            && mc_bamboo_data::world_registries::active().is_none();
        let mut pending_references = false;
        // OptionalFieldCodec 缺键时提供部分结果，只有读不到的那份配置回到默认值。
        // OptionalFieldCodec supplies a partial result, defaulting just the unresolved holder.
        let mut holder = |key| {
            let raw = field(tag, key);
            if deferred && let Some(raw @ Tag::String(_)) = raw {
                pending_references = true;
                return (Config::read(raw), Some(raw.clone()));
            }
            match raw.and_then(Config::holder) {
                Some(value) => {
                    let saved = value.raw.clone();
                    (value, Some(saved))
                }
                None => (Config::default(), None),
            }
        };
        let (normal, normal_raw) = holder("normal_config");
        let (ominous, ominous_raw) = holder("ominous_config");
        Self {
            normal,
            normal_raw,
            ominous,
            ominous_raw,
            pending_references,
            target_cooldown_length: int_in(
                tag,
                "target_cooldown_length",
                DEFAULT_TARGET_COOLDOWN_LENGTH,
                0,
                i32::MAX,
            ),
            required_player_range: int_in(
                tag,
                "required_player_range",
                DEFAULT_REQUIRED_PLAYER_RANGE,
                1,
                128,
            ),
        }
    }

    /// 按官方 `FullConfig.MAP_CODEC` 的顺序写四个字段。
    pub fn write(&self) -> Vec<(String, Tag)> {
        let mut out = Vec::new();
        for (key, raw, config) in [
            ("normal_config", &self.normal_raw, &self.normal),
            ("ominous_config", &self.ominous_raw, &self.ominous),
        ] {
            if let Some(raw) = raw {
                let value = write_config_ref(raw, config);
                if !matches!(&value, Tag::Compound(fields) if fields.is_empty()) {
                    put(&mut out, key, value);
                }
            }
        }
        if self.target_cooldown_length != DEFAULT_TARGET_COOLDOWN_LENGTH {
            put(
                &mut out,
                "target_cooldown_length",
                Tag::Int(self.target_cooldown_length),
            );
        }
        if self.required_player_range != DEFAULT_REQUIRED_PLAYER_RANGE {
            put(
                &mut out,
                "required_player_range",
                Tag::Int(self.required_player_range),
            );
        }
        out
    }

    /// 按当前世界的 `trial_spawner` 表把留着的引用定下来（官方 `RegistryFileCodec`）。找不到的
    /// 引用和读档时一样，只有那一份配置回到默认值。
    ///
    /// Settle the kept references against the bound world's `trial_spawner` table (official
    /// `RegistryFileCodec`). A missing reference defaults only its own config, as when reading.
    pub fn resolve_references(&mut self) {
        if !self.pending_references {
            return;
        }
        self.pending_references = false;
        for (config, raw) in [
            (&mut self.normal, &mut self.normal_raw),
            (&mut self.ominous, &mut self.ominous_raw),
        ] {
            if !matches!(raw, Some(Tag::String(_))) {
                continue;
            }
            match raw.as_ref().and_then(Config::holder) {
                Some(value) => {
                    *raw = Some(value.raw.clone());
                    *config = value;
                }
                None => {
                    *raw = None;
                    *config = Config::default();
                }
            }
        }
    }

    pub fn active(&self, ominous: bool) -> &Config {
        if ominous { &self.ominous } else { &self.normal }
    }

    /// `FullConfig.overrideEntity(type)`：两份配置都换成 `withSpawning(type)` 的内联配置。
    ///
    /// `FullConfig.overrideEntity(type)`: both configs become inline `withSpawning(type)` ones.
    pub fn override_entity(&mut self, entity_id: &str) {
        self.override_entity_data(entity_id, None);
    }

    fn override_entity_data(&mut self, entity_id: &str, patch: Option<&Tag>) {
        self.normal = self.normal.with_spawning_data(entity_id, patch);
        self.ominous = self.ominous.with_spawning_data(entity_id, patch);
        self.normal_raw = Some(self.normal.raw.clone());
        self.ominous_raw = Some(self.ominous.raw.clone());
    }
}

fn write_config_ref(raw: &Tag, parsed: &Config) -> Tag {
    if !matches!(raw, Tag::Compound(_)) {
        return raw.clone();
    }
    Tag::Compound(parsed.write())
}

/// 一次扫描看到的玩家。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectedPlayer {
    pub uuid: [u8; 16],
    pub trial_omen: bool,
    pub bad_omen_amplifier: Option<i32>,
    /// 眼睛所在方块；`levelEvent(3020, ...)` 用它。
    pub eye_block: BlockPos,
}

impl Default for DetectedPlayer {
    fn default() -> Self {
        Self {
            uuid: [0; 16],
            trial_omen: false,
            bad_omen_amplifier: None,
            eye_block: BlockPos::new(0, 0, 0),
        }
    }
}

/// 世界副作用：纯逻辑状态机只通过这些回调操作世界。
pub trait TrialSpawnerContext {
    fn game_time(&self) -> i64;
    fn random(&self) -> &LegacyRandom;
    fn can_spawn_in_level(&self) -> bool;
    /// 附近符合探测器条件的玩家；`line_of_sight` 为真时还要看得见方块中心。
    fn detect_players(&self, pos: BlockPos, range: f64, line_of_sight: bool)
    -> Vec<DetectedPlayer>;
    /// 状态里的 `displayEntity` 能不能造出来；`hasSpinningMob` 为真才问。
    fn has_display_entity(&self, state: TrialSpawnerState, spawn_data: Option<&Tag>) -> bool;
    /// 这只已记录的生物是否已经不活 / 太远 / 换维度。
    fn mob_untracked(&self, uuid: [u8; 16], pos: BlockPos) -> bool;
    /// 生成一只带 `SpawnData` 的生物，返回它的 UUID；同时发出刷怪粒子和声音。
    fn spawn_mob(
        &mut self,
        pos: BlockPos,
        spawn_data: &Tag,
        ominous: bool,
        spawn_range: i32,
    ) -> Option<[u8; 16]>;
    /// `ejectReward`：按战利品表弹出一堆物品，返回有没有弹过。
    fn eject_reward(&mut self, pos: BlockPos, loot_table: &str) -> bool;
    /// `transformBadOmenIntoTrialOmen` 和激活不祥试炼的客户端事件。
    fn transform_bad_omen(&mut self, player: [u8; 16], duration: i32);
    /// 生成 `OminousItemSpawner`，成功时返回真。`stack` 是本刻从 `dispensing` 抽出的物品，
    /// `detected_players` / `current_mobs` 是这台刷怪笼记着的玩家和生物，`range` 是
    /// `getRequiredPlayerRange()`。
    ///
    /// Spawn an `OminousItemSpawner`, true on success. `stack` is the item rolled from
    /// `dispensing` this tick, `detected_players` / `current_mobs` are the players and
    /// mobs tracked by this spawner, and `range` is `getRequiredPlayerRange()`.
    fn spawn_ominous_item(
        &mut self,
        pos: BlockPos,
        stack: ItemStack,
        detected_players: &BTreeSet<[u8; 16]>,
        current_mobs: &BTreeSet<[u8; 16]>,
        range: i32,
    ) -> bool;
    /// `TrialSpawnerStateData.getDispensingItems` 的战利品表求值，返回
    /// （数量为 1 的物品堆，权重 = 原数量）。
    fn ominous_dispensing(&mut self, pos: BlockPos, loot_table: &str) -> Vec<(ItemStack, i32)>;
    /// `calculatePositionToSpawnSpawner` 的候选实体：脚底位置、碰撞箱高度和是不是玩家。
    /// 玩家只取 `detected_players` 里非创造、非旁观、活着且 `distanceToSqr(center) <= range²`
    /// 的；生物只取 `current_mobs` 里活着且离刷怪笼中心不超过 `range` 的。
    ///
    /// The candidates of `calculatePositionToSpawnSpawner`: feet, box height and whether
    /// it is a player. Players are those in `detected_players` that are not creative or
    /// spectator, alive and within `range` of the spawner centre; mobs are those of
    /// `current_mobs` still alive within `range` of the spawner centre.
    fn ominous_candidates(
        &self,
        pos: BlockPos,
        range: i32,
        detected_players: &BTreeSet<[u8; 16]>,
        current_mobs: &BTreeSet<[u8; 16]>,
    ) -> Vec<OminousCandidate>;
    /// `levelEvent(type, pos, data)`。
    fn level_event(&mut self, event: i32, pos: BlockPos, data: i32);
    /// 开关闸门的音效。
    fn shutter_sound(&mut self, pos: BlockPos, open: bool);
    /// 改变方块状态里的 `trial_spawner_state`。
    fn set_state(&mut self, state: TrialSpawnerState);
    /// 改变方块状态里的 `ominous`。
    fn set_ominous(&mut self, ominous: bool);
    /// 变成不祥试炼时让已记录的生物消失。
    fn discard_tracked_mobs(&mut self, mobs: &[[u8; 16]]);
}

/// `TrialSpawnerStateData.Packed`：官方存档里持久化的七个字段，外加运行期缓存
/// `dispensing`（不存盘，对应 `TrialSpawnerStateData.dispensing`）。
///
/// `TrialSpawnerStateData.Packed`: the seven persisted fields, plus the runtime-only
/// `dispensing` cache (not saved, matching `TrialSpawnerStateData.dispensing`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StateData {
    /// 存档键 `registered_players`。
    pub detected_players: BTreeSet<[u8; 16]>,
    pub current_mobs: BTreeSet<[u8; 16]>,
    pub cooldown_ends_at: i64,
    pub next_mob_spawns_at: i64,
    pub total_mobs_spawned: i32,
    pub next_spawn_data: Option<Tag>,
    pub ejecting_loot_table: Option<String>,
    /// `TrialSpawnerStateData.dispensing`：首次求值非空后缓存，不存盘。
    ///
    /// `TrialSpawnerStateData.dispensing`: cached once non-empty, never persisted.
    dispensing: Option<Vec<Weighted<ItemStack>>>,
}

impl StateData {
    pub fn reset_statistics(&mut self) {
        self.detected_players.clear();
        self.total_mobs_spawned = 0;
        self.next_mob_spawns_at = 0;
        self.cooldown_ends_at = 0;
    }

    pub fn reset(&mut self) {
        self.current_mobs.clear();
        self.next_spawn_data = None;
        self.reset_statistics();
    }

    pub fn additional_players(&self) -> i32 {
        (self.detected_players.len() as i32)
            .saturating_sub(1)
            .max(0)
    }

    pub fn has_finished_spawning_all_mobs(&self, config: &Config, additional: i32) -> bool {
        self.total_mobs_spawned >= config.target_total_mobs(additional)
    }

    pub fn ready_to_spawn_next_mob(&self, now: i64, config: &Config, additional: i32) -> bool {
        now >= self.next_mob_spawns_at
            && (self.current_mobs.len() as i32) < config.target_simultaneous_mobs(additional)
    }

    /// `isReadyToOpenShutter(delay, cooldownLength)`。
    pub fn ready_to_open_shutter(&self, now: i64, cooldown_length: i32) -> bool {
        let start = self
            .cooldown_ends_at
            .wrapping_sub(i64::from(cooldown_length));
        (now as f32) >= (start as f32) + DELAY_BEFORE_EJECT
    }

    /// `isReadyToEjectItems(period, cooldownLength)`：官方把 gameTime 转 float 后取模。
    pub fn ready_to_eject_items(&self, now: i64, cooldown_length: i32) -> bool {
        let start = self
            .cooldown_ends_at
            .wrapping_sub(i64::from(cooldown_length));
        let elapsed = now.wrapping_sub(start) as f32;
        elapsed % TIME_BETWEEN_EACH_EJECTION == 0.0
    }

    /// `Packed.MAP_CODEC`：等于默认值的字段全部省略。
    pub fn read(tag: &Tag) -> Self {
        let mut out = Self {
            detected_players: uuid_set(tag, "registered_players"),
            current_mobs: uuid_set(tag, "current_mobs"),
            cooldown_ends_at: tag::long_or(tag, "cooldown_ends_at", 0),
            next_mob_spawns_at: tag::long_or(tag, "next_mob_spawns_at", 0),
            total_mobs_spawned: tag::int_or(tag, "total_mobs_spawned", 0).clamp(0, i32::MAX),
            ..Self::default()
        };
        if let Some(Tag::Compound(_)) = field(tag, "spawn_data") {
            out.next_spawn_data = field(tag, "spawn_data").cloned();
        }
        if let Some(Tag::String(text)) = field(tag, "ejecting_loot_table") {
            out.ejecting_loot_table = Some(text.clone());
        }
        out
    }

    pub fn write(&self) -> Vec<(String, Tag)> {
        let mut out = Vec::new();
        if !self.detected_players.is_empty() {
            put(
                &mut out,
                "registered_players",
                uuid_list(&self.detected_players),
            );
        }
        if !self.current_mobs.is_empty() {
            put(&mut out, "current_mobs", uuid_list(&self.current_mobs));
        }
        if self.cooldown_ends_at != 0 {
            put(
                &mut out,
                "cooldown_ends_at",
                Tag::Long(self.cooldown_ends_at),
            );
        }
        if self.next_mob_spawns_at != 0 {
            put(
                &mut out,
                "next_mob_spawns_at",
                Tag::Long(self.next_mob_spawns_at),
            );
        }
        if self.total_mobs_spawned != 0 {
            put(
                &mut out,
                "total_mobs_spawned",
                Tag::Int(self.total_mobs_spawned),
            );
        }
        if let Some(data) = &self.next_spawn_data {
            put(&mut out, "spawn_data", data.clone());
        }
        if let Some(table) = &self.ejecting_loot_table {
            put(&mut out, "ejecting_loot_table", Tag::String(table.clone()));
        }
        out
    }

    /// `getUpdateTag`：只有 `next_mob_spawns_at`（ACTIVE 时）和 `spawn_data`。
    pub fn update_tag(&self, state: TrialSpawnerState) -> Tag {
        let mut out = Vec::new();
        if state == TrialSpawnerState::Active {
            put(
                &mut out,
                "next_mob_spawns_at",
                Tag::Long(self.next_mob_spawns_at),
            );
        }
        if let Some(data) = &self.next_spawn_data {
            put(&mut out, "spawn_data", data.clone());
        }
        Tag::Compound(out)
    }
}

fn uuid_set(tag: &Tag, key: &str) -> BTreeSet<[u8; 16]> {
    let Some(Tag::List(items)) = field(tag, key) else {
        return BTreeSet::new();
    };
    items.iter().filter_map(uuid_of).collect()
}

fn uuid_of(tag: &Tag) -> Option<[u8; 16]> {
    let Tag::IntArray(parts) = tag else {
        return None;
    };
    let array: [i32; 4] = parts.as_slice().try_into().ok()?;
    let mut out = [0_u8; 16];
    for (index, part) in array.iter().enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&part.to_be_bytes());
    }
    Some(out)
}

fn uuid_list(set: &BTreeSet<[u8; 16]>) -> Tag {
    Tag::List(
        set.iter()
            .map(|uuid| {
                let mut parts = Vec::with_capacity(4);
                for index in 0..4 {
                    let start = index * 4;
                    parts.push(i32::from_be_bytes([
                        uuid[start],
                        uuid[start + 1],
                        uuid[start + 2],
                        uuid[start + 3],
                    ]));
                }
                Tag::IntArray(parts)
            })
            .collect(),
    )
}

/// 一场试炼的全部运行时状态。
#[derive(Debug, Clone, PartialEq)]
pub struct TrialSpawner {
    pub state: TrialSpawnerState,
    pub ominous: bool,
    pub config: FullConfig,
    pub data: StateData,
}

impl Default for TrialSpawner {
    fn default() -> Self {
        Self {
            state: TrialSpawnerState::Inactive,
            ominous: false,
            config: FullConfig::default(),
            data: StateData::default(),
        }
    }
}

impl TrialSpawner {
    /// 官方 `loadAdditional`：`state` 和 `ominous` 来自方块状态，其余两组 codec 读同一个条目。
    pub fn read(tag: &Tag, state: TrialSpawnerState, ominous: bool) -> Self {
        Self {
            state,
            ominous,
            config: FullConfig::read(tag),
            data: StateData::read(tag),
        }
    }

    /// 官方 `saveAdditional` 写出的自有键（不含 `id` / 坐标 / `components`）。
    pub fn additional(&self) -> Vec<(String, Tag)> {
        let mut out = self.data.write();
        out.extend(self.config.write());
        out
    }

    pub fn update_tag(&self) -> Tag {
        self.data.update_tag(self.state)
    }

    /// `tickServer`：`isOminous` 从方块状态来，清掉已经不存在的怪，再跑一次状态机。
    pub fn tick<C: TrialSpawnerContext>(&mut self, pos: BlockPos, ominous: bool, ctx: &mut C) {
        self.ominous = ominous;
        let stale: Vec<[u8; 16]> = self
            .data
            .current_mobs
            .iter()
            .copied()
            .filter(|uuid| ctx.mob_untracked(*uuid, pos))
            .collect();
        if !stale.is_empty() {
            let ticks = i64::from(self.config.active(self.ominous).ticks_between_spawn);
            for uuid in stale {
                self.data.current_mobs.remove(&uuid);
            }
            self.data.next_mob_spawns_at = ctx.game_time().saturating_add(ticks);
        }
        let next = self.tick_and_get_next(pos, ctx);
        if next != self.state {
            self.state = next;
            ctx.set_state(next);
        }
    }

    /// `TrialSpawnerState.tickAndGetNext`，逐分支照官方。
    fn tick_and_get_next<C: TrialSpawnerContext>(
        &mut self,
        pos: BlockPos,
        ctx: &mut C,
    ) -> TrialSpawnerState {
        let now = ctx.game_time();
        match self.state {
            TrialSpawnerState::Inactive => {
                let data = self.get_or_create_next_spawn_data(ctx);
                if spawn_data_id(data).is_some()
                    && ctx.has_display_entity(TrialSpawnerState::WaitingForPlayers, Some(data))
                {
                    TrialSpawnerState::WaitingForPlayers
                } else {
                    TrialSpawnerState::Inactive
                }
            }
            TrialSpawnerState::WaitingForPlayers => {
                if !ctx.can_spawn_in_level() {
                    self.data.reset_statistics();
                    return TrialSpawnerState::WaitingForPlayers;
                }
                if !self.has_mob_to_spawn(ctx) {
                    return TrialSpawnerState::Inactive;
                }
                self.try_detect_players(pos, ctx);
                if self.data.detected_players.is_empty() {
                    TrialSpawnerState::WaitingForPlayers
                } else {
                    TrialSpawnerState::Active
                }
            }
            TrialSpawnerState::Active => {
                if !ctx.can_spawn_in_level() {
                    self.data.reset_statistics();
                    return TrialSpawnerState::WaitingForPlayers;
                }
                if !self.has_mob_to_spawn(ctx) {
                    return TrialSpawnerState::Inactive;
                }
                // 探测可能切换到不祥状态，本刻仍用探测前的配置和额外玩家数。
                // Detection can switch to ominous. This tick retains the previous config and player count.
                let was_ominous = self.ominous;
                let additional = self.data.additional_players();
                self.try_detect_players(pos, ctx);
                if self.ominous {
                    self.spawn_ominous_item_spawner(pos, ctx, was_ominous);
                }
                let config = self.config.active(was_ominous);
                if self.data.has_finished_spawning_all_mobs(config, additional) {
                    if self.data.current_mobs.is_empty() {
                        self.data.cooldown_ends_at =
                            now.saturating_add(i64::from(self.config.target_cooldown_length));
                        self.data.total_mobs_spawned = 0;
                        self.data.next_mob_spawns_at = 0;
                        return TrialSpawnerState::WaitingForRewardEjection;
                    }
                } else if self.data.ready_to_spawn_next_mob(now, config, additional)
                    && let Some(data) = self.data.next_spawn_data.as_ref()
                    && let Some(uuid) = ctx.spawn_mob(pos, data, self.ominous, config.spawn_range)
                {
                    self.data.current_mobs.insert(uuid);
                    self.data.total_mobs_spawned = self.data.total_mobs_spawned.saturating_add(1);
                    self.data.next_mob_spawns_at =
                        now.saturating_add(i64::from(config.ticks_between_spawn));
                    if let Some(next) = pick(&config.spawn_potentials, ctx.random()) {
                        self.data.next_spawn_data = Some(next);
                    }
                }
                TrialSpawnerState::Active
            }
            TrialSpawnerState::WaitingForRewardEjection => {
                if self
                    .data
                    .ready_to_open_shutter(now, self.config.target_cooldown_length)
                {
                    ctx.shutter_sound(pos, true);
                    TrialSpawnerState::EjectingReward
                } else {
                    TrialSpawnerState::WaitingForRewardEjection
                }
            }
            TrialSpawnerState::EjectingReward => {
                if !self
                    .data
                    .ready_to_eject_items(now, self.config.target_cooldown_length)
                {
                    return TrialSpawnerState::EjectingReward;
                }
                if let Some(first) = self.data.detected_players.iter().next().copied() {
                    if self.data.ejecting_loot_table.is_none() {
                        let config = self.config.active(self.ominous);
                        self.data.ejecting_loot_table =
                            pick(&config.loot_tables_to_eject, ctx.random());
                    }
                    if let Some(table) = self.data.ejecting_loot_table.as_deref()
                        && ctx.eject_reward(pos, table)
                    {
                        ctx.level_event(level_event::EJECT_ITEM, pos, 0);
                    }
                    let _ = first;
                    self.data.detected_players.pop_first();
                    TrialSpawnerState::EjectingReward
                } else {
                    ctx.shutter_sound(pos, false);
                    self.data.ejecting_loot_table = None;
                    TrialSpawnerState::Cooldown
                }
            }
            TrialSpawnerState::Cooldown => {
                self.try_detect_players(pos, ctx);
                if !self.data.detected_players.is_empty() {
                    self.data.total_mobs_spawned = 0;
                    self.data.next_mob_spawns_at = 0;
                    TrialSpawnerState::Active
                } else if now >= self.data.cooldown_ends_at {
                    self.remove_ominous(pos, ctx);
                    self.data.reset();
                    TrialSpawnerState::WaitingForPlayers
                } else {
                    TrialSpawnerState::Cooldown
                }
            }
        }
    }

    /// 显示实体与实际刷怪共用第一次选择，空候选也要缓存默认的 `SpawnData`。
    /// Display and spawning share one selection, including the empty default.
    fn get_or_create_next_spawn_data<C: TrialSpawnerContext>(&mut self, ctx: &C) -> &Tag {
        let config = self.config.active(self.ominous);
        self.data.next_spawn_data.get_or_insert_with(|| {
            pick(&config.spawn_potentials, ctx.random()).unwrap_or_else(|| {
                Tag::Compound(vec![("entity".to_owned(), Tag::Compound(Vec::new()))])
            })
        })
    }

    fn has_mob_to_spawn<C: TrialSpawnerContext>(&mut self, ctx: &C) -> bool {
        spawn_data_id(self.get_or_create_next_spawn_data(ctx)).is_some()
            || !self.config.active(self.ominous).spawn_potentials.is_empty()
    }

    /// `tryDetectPlayers`：`(pos.asLong + gameTime) % 20 == 0` 才扫。
    fn try_detect_players<C: TrialSpawnerContext>(&mut self, pos: BlockPos, ctx: &mut C) {
        let now = ctx.game_time();
        if pos
            .pack()
            .wrapping_add(now)
            .rem_euclid(DELAY_BETWEEN_PLAYER_SCANS)
            != 0
        {
            return;
        }
        if self.state == TrialSpawnerState::Cooldown && self.ominous {
            return;
        }
        let range = f64::from(self.config.required_player_range);
        let list = ctx.detect_players(pos, range, true);
        let mut became_ominous = false;
        if !self.ominous && !list.is_empty() {
            // TRIAL_OMEN 优先；否则记最后一个 BAD_OMEN 玩家。
            let found = list.iter().find(|player| player.trial_omen).or_else(|| {
                list.iter()
                    .rev()
                    .find(|player| player.bad_omen_amplifier.is_some())
            });
            if let Some(player) = found {
                if !player.trial_omen {
                    let amplifier = player.bad_omen_amplifier.unwrap_or(0).max(0);
                    let duration = amplifier
                        .saturating_add(1)
                        .saturating_mul(TRIAL_OMEN_PER_BAD_OMEN_LEVEL);
                    ctx.transform_bad_omen(player.uuid, duration);
                }
                ctx.level_event(level_event::OMINOUS_ACTIVATE, player.eye_block, 0);
                self.apply_ominous(pos, ctx);
                became_ominous = true;
            }
        }
        if self.state == TrialSpawnerState::Cooldown && !became_ominous {
            return;
        }
        let detected: Vec<[u8; 16]> = if self.data.detected_players.is_empty() {
            list.iter().map(|player| player.uuid).collect()
        } else {
            ctx.detect_players(pos, range, false)
                .iter()
                .map(|player| player.uuid)
                .collect()
        };
        let before = self.data.detected_players.len();
        self.data.detected_players.extend(detected);
        if self.data.detected_players.len() != before {
            self.data.next_mob_spawns_at = self.data.next_mob_spawns_at.max(now.saturating_add(40));
            if !became_ominous {
                let event = if self.ominous {
                    level_event::DETECT_PLAYER_OMINOUS
                } else {
                    level_event::DETECT_PLAYER
                };
                ctx.level_event(event, pos, self.data.detected_players.len() as i32);
            }
        }
    }

    fn apply_ominous<C: TrialSpawnerContext>(&mut self, pos: BlockPos, ctx: &mut C) {
        ctx.set_ominous(true);
        ctx.level_event(level_event::OMINOUS_ACTIVATE, pos, 1);
        self.ominous = true;
        let mobs: Vec<[u8; 16]> = self.data.current_mobs.iter().copied().collect();
        ctx.discard_tracked_mobs(&mobs);
        let ominous = &self.config.ominous;
        if !ominous.spawn_potentials.is_empty() {
            self.data.next_spawn_data = None;
        }
        self.data.total_mobs_spawned = 0;
        self.data.current_mobs.clear();
        self.data.next_mob_spawns_at = ctx
            .game_time()
            .saturating_add(i64::from(ominous.ticks_between_spawn));
        self.data.cooldown_ends_at = ctx
            .game_time()
            .saturating_add(ominous.ticks_between_item_spawners);
    }

    fn remove_ominous<C: TrialSpawnerContext>(&mut self, _pos: BlockPos, ctx: &mut C) {
        ctx.set_ominous(false);
        self.ominous = false;
    }

    /// `spawnOminousOminousItemSpawner`：每刻先从缓存的 `dispensing` 里抽一件物品
    /// （消耗 `level.random`），非空且到点后才在探测到的玩家或生物上方生成不祥物品生成器。
    ///
    /// `spawnOminousOminousItemSpawner`: rolls one item from the cached `dispensing` list
    /// every tick (consuming `level.random`), then spawns an `OminousItemSpawner` only when
    /// the stack is non-empty and the cooldown has elapsed.
    fn spawn_ominous_item_spawner<C: TrialSpawnerContext>(
        &mut self,
        pos: BlockPos,
        ctx: &mut C,
        was_ominous: bool,
    ) {
        if self.data.dispensing.is_none() {
            let config = self.config.active(was_ominous);
            let entries: Vec<Weighted<ItemStack>> = ctx
                .ominous_dispensing(pos, &config.items_to_drop_when_ominous)
                .into_iter()
                .map(|(stack, weight)| Weighted::new(stack, weight))
                .collect();
            if !entries.is_empty() {
                self.data.dispensing = Some(entries);
            }
        }
        let Some(dispensing) = self.data.dispensing.as_deref() else {
            return;
        };
        let Some(stack) = pick(dispensing, ctx.random()) else {
            return;
        };
        if stack.is_empty() {
            return;
        }
        if ctx.game_time() < self.data.cooldown_ends_at {
            return;
        }
        if ctx.spawn_ominous_item(
            pos,
            stack,
            &self.data.detected_players,
            &self.data.current_mobs,
            self.config.required_player_range,
        ) {
            self.data.cooldown_ends_at = ctx
                .game_time()
                .saturating_add(self.config.ominous.ticks_between_item_spawners);
        }
    }
}

fn spawn_data_id(tag: &Tag) -> Option<&str> {
    match field(field(tag, "entity")?, "id")? {
        Tag::String(id) if !id.is_empty() => Some(id),
        _ => None,
    }
}

/// `calculatePositionToSpawnSpawner` 的一个候选实体。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OminousCandidate {
    pub position: mc_bamboo_core::Vec3,
    pub height: f32,
    pub player: bool,
}

/// 试炼刷怪笼方块实体：持有 [`TrialSpawner`]，逐刻跑一次状态机，存档走
/// [`TrialSpawner::additional`]。方块状态里的 `trial_spawner_state` 和 `ominous`
/// 由 `set_state` / `set_ominous` 写回。
pub struct TrialSpawnerBlockEntity {
    pos: BlockPos,
    spawner: TrialSpawner,
}

impl TrialSpawnerBlockEntity {
    pub fn new(pos: BlockPos, spawner: TrialSpawner) -> Self {
        Self { pos, spawner }
    }

    /// 对拍用：读出当前的 [`TrialSpawner`] 状态机。
    pub fn trial_spawner(&self) -> &TrialSpawner {
        &self.spawner
    }

    /// `TrialSpawner.overrideEntityToSpawn(type)`（刷怪蛋点它）：清掉这一轮的数据，两份配置都只刷
    /// `entity_id`。状态换成 `inactive` 由调用方写方块。
    ///
    /// `TrialSpawner.overrideEntityToSpawn(type)` (a spawn egg): reset this round and make both
    /// configs spawn only `entity_id`. The caller writes the `inactive` block state.
    pub fn override_entity_to_spawn(&mut self, entity_id: &str) {
        self.override_entity_data(entity_id, None);
    }

    /// 两套配置都从空的 `SpawnData` 写入刷怪蛋数据。
    ///
    /// Both configurations load the egg into fresh `SpawnData`.
    pub(crate) fn override_entity_data(&mut self, entity_id: &str, patch: Option<&Tag>) {
        self.spawner.config.resolve_references();
        self.spawner.data.reset();
        self.spawner.config.override_entity_data(entity_id, patch);
    }
}

impl crate::BlockEntity for TrialSpawnerBlockEntity {
    fn pos(&self) -> BlockPos {
        self.pos
    }

    fn tick(&mut self, world: &mut crate::World) {
        self.spawner.config.resolve_references();
        // 官方 `tickServer` 每刻从方块状态读回 `state`，`ominous` 由调用方传入。
        let block = world.block_state(self.pos);
        self.spawner.state = block.get(TRIAL_SPAWNER_STATE);
        let ominous = block.get(OMINOUS);
        let mut ctx = TrialSpawnerWorld {
            world,
            pos: self.pos,
        };
        self.spawner.tick(self.pos, ominous, &mut ctx);
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn write_additional(&self) -> Result<Vec<(String, Tag)>, crate::archive::Error> {
        Ok(self.spawner.additional())
    }
}

/// [`TrialSpawnerContext`] 在 [`crate::World`] 上的实现。能直接做的读写直接做；
/// 需要游戏层数据的（不祥效果、装备表、战利品表、实体位置）转发给 [`crate::Level`]
/// 的钩子，缺省是不刷怪、不掉落、没有玩家。
struct TrialSpawnerWorld<'a, 'w> {
    world: &'a mut crate::World<'w>,
    pos: BlockPos,
}

impl TrialSpawnerWorld<'_, '_> {
    fn shutter(&mut self, open: bool) {
        let name = if open {
            "minecraft:block.trial_spawner.open_shutter"
        } else {
            "minecraft:block.trial_spawner.close_shutter"
        };
        self.world.play_block_sound(
            self.pos,
            mc_bamboo_data::sounds::sound_event(name),
            1.0,
            1.0,
        );
    }
}

impl TrialSpawnerContext for TrialSpawnerWorld<'_, '_> {
    fn game_time(&self) -> i64 {
        self.world.game_time()
    }

    fn random(&self) -> &LegacyRandom {
        self.world.random()
    }

    fn can_spawn_in_level(&self) -> bool {
        let rules = self.world.block_game_rules();
        rules.spawner_blocks_work && self.world.difficulty_id() != 0 && rules.spawn_mobs
    }

    fn detect_players(
        &self,
        pos: BlockPos,
        range: f64,
        line_of_sight: bool,
    ) -> Vec<DetectedPlayer> {
        let center = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        );
        self.world
            .trial_spawner_players(pos, range)
            .into_iter()
            .filter(|player| {
                // `PlayerDetector.inLineOfSight`：从眼睛到刷怪笼中心没有视觉遮挡。
                if !line_of_sight {
                    return true;
                }
                match BlockView::clip_visual(&*self.world, player.eye_position, center) {
                    None => true,
                    Some(hit) => hit.pos == BlockPos::containing(center),
                }
            })
            .map(|player| DetectedPlayer {
                uuid: player.uuid,
                trial_omen: player.trial_omen,
                bad_omen_amplifier: player.bad_omen_amplifier,
                eye_block: BlockPos::containing(player.eye_position),
            })
            .collect()
    }

    fn has_display_entity(&self, _state: TrialSpawnerState, spawn_data: Option<&Tag>) -> bool {
        use mc_bamboo_data::registries::entity_type;

        // 展示用的生成请求跳过常规生成限制，玩家的工厂仍然返回空。
        // Display requests ignore spawn checks, but the player factory returns null.
        let Some(id) = spawn_data.and_then(spawn_data_id) else {
            return false;
        };
        !matches!(id, "minecraft:player" | "player")
            && entity_type::NAMES
                .iter()
                .any(|name| *name == id || name.strip_prefix("minecraft:") == Some(id))
            && self.world.trial_spawner_has_display_entity()
    }

    fn mob_untracked(&self, uuid: [u8; 16], pos: BlockPos) -> bool {
        self.world.trial_spawner_mob_untracked(uuid, pos)
    }

    fn spawn_mob(
        &mut self,
        pos: BlockPos,
        spawn_data: &Tag,
        ominous: bool,
        spawn_range: i32,
    ) -> Option<[u8; 16]> {
        use crate::behaviour::machines::spawner::{non_mob_spawn_box, random_position, read_pos};
        let entity_tag = field(spawn_data, "entity")?;
        let equipment = field(spawn_data, "equipment");
        let id = tag::string_or(entity_tag, "id")?;
        let position =
            read_pos(entity_tag).unwrap_or_else(|| random_position(self.world, pos, spawn_range));
        let kind = MobType::by_name(id);
        let spawn_box = match kind {
            Some(kind) => natural::spawn_aabb_at(kind, position.x, position.y, position.z),
            None => non_mob_spawn_box(
                mc_bamboo_data::registries::entity_type::by_name(id)?,
                position,
            )?,
        };
        // `noCollision(...)`：生点周围不能撞方块 / 硬碰撞实体。
        if !natural::no_collision(self.world, spawn_box) {
            return None;
        }
        // `inLineOfSight(atCenterOf(pos), position)`：从生点到刷怪笼中心没有视觉遮挡。
        let center = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        );
        if let Some(hit) = BlockView::clip_visual(&*self.world, position, center)
            && hit.pos != BlockPos::containing(center)
        {
            return None;
        }
        // `Mob.checkSpawnObstruction`：碰撞盒不在液体里、也不挡别的实体。与普通刷怪笼
        // 共用 natural.rs 的判定。`SpawnPlacements.checkSpawnRules` 对 `TRIAL_SPAWNER`
        // 恒真（`isSpawner` 跳过脚下检查，和平难度已被 `canSpawnInLevel` 挡掉），
        // 试炼密室的 `spawn_potentials` 也不带 `custom_spawn_rules`。
        if kind.is_some_and(MobType::is_mob_class)
            && (natural::contains_any_liquid(self.world, spawn_box)
                || !natural::is_unobstructed_by_entities(self.world, spawn_box))
        {
            return None;
        }
        // `lambda$spawnMob$2`：朝向 (nextFloat*360, 0)。
        let yaw = self.world.random().next_float() * 360.0;
        let uuid = self.world.spawn_from_spawn_data(
            entity_tag,
            position,
            yaw,
            0.0,
            SpawnReason::TrialSpawner,
            equipment,
            pos,
        )?;
        let flame = if ominous {
            flame_particle::OMINOUS
        } else {
            flame_particle::NORMAL
        };
        let spawn_block = BlockPos::containing(position);
        self.world
            .level_event(level_event::SPAWN_MOB_AT_SPAWNER, pos, flame);
        self.world
            .level_event(level_event::SPAWN_MOB_AT_MOB, spawn_block, flame);
        // `TrialSpawner.spawnMob`：`level.gameEvent(entity, GameEvent.ENTITY_PLACE, spawnBlock)`。
        let uid = self.world.level().entities_table().uid_by_uuid(&uuid);
        self.world.game_event(
            crate::game_event::GameEvent::EntityPlace,
            crate::world::block_center_public(spawn_block),
            crate::game_event::dispatch::EventContext {
                source_entity: uid,
                ..Default::default()
            },
        );
        Some(uuid)
    }

    fn eject_reward(&mut self, pos: BlockPos, loot_table: &str) -> bool {
        self.world.trial_spawner_eject_reward(pos, loot_table)
    }

    fn transform_bad_omen(&mut self, player: [u8; 16], duration: i32) {
        self.world
            .push_effect(Effect::TrialSpawnerTransformBadOmen { player, duration });
    }

    fn spawn_ominous_item(
        &mut self,
        pos: BlockPos,
        stack: ItemStack,
        detected_players: &BTreeSet<[u8; 16]>,
        current_mobs: &BTreeSet<[u8; 16]>,
        range: i32,
    ) -> bool {
        let candidates = self.ominous_candidates(pos, range, detected_players, current_mobs);
        // `calculatePositionToSpawnSpawner`：附近没有玩家就返回空，不抽 `nextBoolean`。
        // No nearby player returns empty before `nextBoolean` is drawn.
        if !candidates.iter().any(|candidate| candidate.player) {
            return false;
        }
        let random = self.world.random();
        // `selectEntityToSpawnItemAbove`：`nextBoolean()` 在已记录生物和玩家之间二选一。
        let prefer_mobs = random.next_boolean();
        let pool: Vec<OminousCandidate> = candidates
            .into_iter()
            .filter(|candidate| candidate.player != prefer_mobs)
            .collect();
        let Some(chosen) = (if pool.is_empty() {
            // 官方是 `Stream.toList()` 后再从这张表随机取；空表就返回 null。
            None
        } else if pool.len() == 1 {
            Some(pool[0])
        } else {
            pool.get(random.next_int(pool.len() as i32) as usize)
                .copied()
        }) else {
            return false;
        };
        // `calculatePositionAbove`：向上 `bbHeight + 2 + nextInt(4)` 格，
        // VISUAL 视线 clip 之后回退一格；那一格碰撞形状非空则放弃。
        let rise = f64::from(chosen.height) + 2.0 + f64::from(random.next_int(4));
        let above = Vec3::new(
            chosen.position.x,
            chosen.position.y + rise,
            chosen.position.z,
        );
        let center = BlockView::clip_visual(&*self.world, chosen.position, above)
            .map_or(BlockPos::containing(above), |hit| hit.pos);
        let target = Vec3::new(
            f64::from(center.x) + 0.5,
            f64::from(center.y) - 0.5,
            f64::from(center.z) + 0.5,
        );
        let cell = BlockPos::containing(target);
        // `getCollisionShape(..., CollisionContext.empty()).isEmpty()`。
        let collision = crate::shape::collision_boxes(
            self.world.block_state(cell),
            cell,
            crate::shape::CollisionContext::Empty,
        );
        if !collision.is_empty() {
            return false;
        }
        let state = crate::entity::ominous_item_spawner::OminousItemSpawner::new(stack, random);
        // 音高：`(nextFloat - nextFloat) * 0.2 + 1`，两个随机数取自 level.random。
        let pitch = (random.next_float() - random.next_float()) * 0.2 + 1.0;
        self.world
            .spawn_entity(crate::entity::ominous_item_spawner::entity(target, state));
        self.world.play_sound(
            target,
            mc_bamboo_data::sounds::sound_event("minecraft:block.trial_spawner.spawn_item_begin"),
            mc_bamboo_data::sounds::BLOCKS,
            1.0,
            pitch,
            false,
        );
        true
    }

    fn ominous_dispensing(&mut self, pos: BlockPos, loot_table: &str) -> Vec<(ItemStack, i32)> {
        self.world.trial_spawner_dispensing(pos, loot_table)
    }

    fn ominous_candidates(
        &self,
        pos: BlockPos,
        range: i32,
        detected_players: &BTreeSet<[u8; 16]>,
        current_mobs: &BTreeSet<[u8; 16]>,
    ) -> Vec<OminousCandidate> {
        let center = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        );
        let squared = f64::from(range) * f64::from(range);
        let mut out = Vec::new();
        // `calculatePositionToSpawnSpawner`：只看 `detectedPlayers` 里非创造、非旁观、
        // 活着且 `distanceToSqr(center) <= range²` 的玩家，保留其精确脚底坐标和高度。
        //
        // `calculatePositionToSpawnSpawner`: only players in `detectedPlayers` that are
        // not creative or spectator, alive and within `range²` of the spawner centre,
        // keeping their exact feet position and bounding-box height.
        if !detected_players.is_empty() {
            self.world.level().for_each_player(&mut |player| {
                if player.uuid.is_some_and(|u| detected_players.contains(&u))
                    && !player.creative
                    && !player.spectator
                    && player.alive
                    && player.position.distance_to_sqr(center) <= squared
                {
                    out.push(OminousCandidate {
                        position: player.position,
                        height: player.height,
                        player: true,
                    });
                }
            });
        }
        // `selectEntityToSpawnItemAbove`：`currentMobs` 逐个 `level.getEntity(uuid)`，留下
        // `isAlive()` 且 `distanceToSqr(spawnerPos.getCenter()) <= square(range)` 的。按 UUID
        // 只查这几行，不扫实体表。顺序是 UUID 升序，官方是 `HashSet` 的顺序。
        //
        // `selectEntityToSpawnItemAbove`: each of `currentMobs` through
        // `level.getEntity(uuid)`, keeping the `isAlive()` ones within `square(range)` of
        // the spawner centre. Looks up just these rows by UUID instead of scanning the
        // table. The order is ascending UUID; vanilla iterates a `HashSet`.
        let table = self.world.level().entities_table();
        for uuid in current_mobs {
            let Some(public) = table.uid_by_uuid(uuid).and_then(|uid| table.public_at(uid)) else {
                continue;
            };
            // `Entity.isAlive()` = `!isRemoved()`，`LivingEntity` 另要 `getHealth() > 0`。
            let alive = !public.removed
                && match &public.kind {
                    crate::entity::KindPublic::Mob(mob) => mob.health > 0.0,
                    _ => true,
                };
            if alive && public.position.distance_to_sqr(center) <= squared {
                out.push(OminousCandidate {
                    position: public.position,
                    height: public.kind.dimensions().1,
                    player: false,
                });
            }
        }
        out
    }

    fn level_event(&mut self, event: i32, pos: BlockPos, data: i32) {
        self.world.level_event(event, pos, data);
    }

    fn shutter_sound(&mut self, _pos: BlockPos, open: bool) {
        self.shutter(open);
    }

    fn set_state(&mut self, state: TrialSpawnerState) {
        let block = self.world.block_state(self.pos);
        self.world
            .set_block_and_update(self.pos, block.with(TRIAL_SPAWNER_STATE, state));
    }

    fn set_ominous(&mut self, ominous: bool) {
        let block = self.world.block_state(self.pos);
        self.world
            .set_block_and_update(self.pos, block.with(OMINOUS, ominous));
    }

    fn discard_tracked_mobs(&mut self, mobs: &[[u8; 16]]) {
        // `resetAfterBecomingOminous`：先对每个存活在表的实体发 3012（普通火焰），再移除。
        // `resetAfterBecomingOminous`: emit 3012 (normal flame) at each entity before discarding.
        let positions: Vec<BlockPos> = {
            let table = self.world.level().entities_table();
            mobs.iter()
                .filter_map(|uuid| table.uid_by_uuid(uuid).and_then(|uid| table.public_at(uid)))
                .map(|public| public.block_position())
                .collect()
        };
        for mob_pos in positions {
            self.world.level_event(
                level_event::SPAWN_MOB_AT_MOB,
                mob_pos,
                flame_particle::NORMAL,
            );
        }
        self.world.trial_spawner_discard_mobs(mobs);
    }
}

/// `DefaultDispenseItemBehavior.spawnItem(level, stack, 2, UP, ...)` 的速度：先取
/// `g = nextDouble * 0.1 + 0.2`（UP 方向用不上，但照取），再取三次三角分布。
///
/// The velocity of `spawnItem(level, stack, 2, UP, ...)`: draws `g` (unused for UP) and then
/// three triangle samples.
pub fn reward_velocity(random: &crate::random::LegacyRandom) -> Vec3 {
    let _g = random.next_double() * 0.1 + 0.2;
    let spread = 0.017_227_5 * 2.0;
    Vec3::new(
        random.triangle(0.0, spread),
        random.triangle(0.2, spread),
        random.triangle(0.0, spread),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_core::Vec3;
    use std::cell::Cell;

    fn uuid(n: u8) -> [u8; 16] {
        let mut out = [0; 16];
        out[15] = n;
        out
    }

    fn spawn_data(id: &str) -> Tag {
        Tag::Compound(vec![(
            "entity".to_owned(),
            Tag::Compound(vec![("id".to_owned(), Tag::String(id.to_owned()))]),
        )])
    }

    fn config_with_potentials(total: f32) -> Tag {
        Tag::Compound(vec![
            ("total_mobs".to_owned(), Tag::Float(total)),
            (
                "spawn_potentials".to_owned(),
                Tag::List(vec![Tag::Compound(vec![
                    ("data".to_owned(), spawn_data("minecraft:zombie")),
                    ("weight".to_owned(), Tag::Int(1)),
                ])]),
            ),
        ])
    }

    struct Fake {
        time: i64,
        random: LegacyRandom,
        players: Vec<DetectedPlayer>,
        detected_calls: Cell<usize>,
        spawned: Vec<[u8; 16]>,
        next_uuid: u8,
        ejected: Vec<String>,
        states: Vec<TrialSpawnerState>,
        ominous: Vec<bool>,
        events: Vec<(i32, BlockPos, i32)>,
        shutters: Vec<bool>,
        ominous_items: usize,
        dispensing_calls: usize,
        live: BTreeSet<[u8; 16]>,
        display: bool,
    }

    impl Fake {
        fn new(time: i64) -> Self {
            Self {
                time,
                random: LegacyRandom::new(7),
                players: Vec::new(),
                detected_calls: Cell::new(0),
                spawned: Vec::new(),
                next_uuid: 1,
                ejected: Vec::new(),
                states: Vec::new(),
                ominous: Vec::new(),
                events: Vec::new(),
                shutters: Vec::new(),
                ominous_items: 0,
                dispensing_calls: 0,
                live: BTreeSet::new(),
                display: true,
            }
        }

        fn player(mut self, id: u8) -> Self {
            self.players.push(DetectedPlayer {
                uuid: uuid(id),
                ..DetectedPlayer::default()
            });
            self
        }
    }

    impl TrialSpawnerContext for Fake {
        fn game_time(&self) -> i64 {
            self.time
        }
        fn random(&self) -> &LegacyRandom {
            &self.random
        }
        fn can_spawn_in_level(&self) -> bool {
            true
        }
        fn detect_players(
            &self,
            _pos: BlockPos,
            range: f64,
            _line_of_sight: bool,
        ) -> Vec<DetectedPlayer> {
            self.detected_calls.set(self.detected_calls.get() + 1);
            let _ = range;
            self.players.clone()
        }
        fn has_display_entity(&self, _state: TrialSpawnerState, _spawn_data: Option<&Tag>) -> bool {
            self.display
        }
        fn mob_untracked(&self, id: [u8; 16], _pos: BlockPos) -> bool {
            !self.live.contains(&id)
        }
        fn spawn_mob(
            &mut self,
            _pos: BlockPos,
            _spawn_data: &Tag,
            _ominous: bool,
            _spawn_range: i32,
        ) -> Option<[u8; 16]> {
            let id = uuid(self.next_uuid);
            self.next_uuid += 1;
            self.spawned.push(id);
            self.live.insert(id);
            Some(id)
        }
        fn eject_reward(&mut self, _pos: BlockPos, loot_table: &str) -> bool {
            self.ejected.push(loot_table.to_owned());
            true
        }
        fn transform_bad_omen(&mut self, _player: [u8; 16], _duration: i32) {}
        fn spawn_ominous_item(
            &mut self,
            _pos: BlockPos,
            _stack: ItemStack,
            _detected_players: &BTreeSet<[u8; 16]>,
            _current_mobs: &BTreeSet<[u8; 16]>,
            _range: i32,
        ) -> bool {
            self.ominous_items += 1;
            true
        }
        fn ominous_dispensing(
            &mut self,
            _pos: BlockPos,
            _loot_table: &str,
        ) -> Vec<(ItemStack, i32)> {
            self.dispensing_calls += 1;
            vec![
                (ItemStack::new(mc_bamboo_data::items::ARROW, 1), 2),
                (ItemStack::new(mc_bamboo_data::items::WIND_CHARGE, 1), 1),
            ]
        }
        fn ominous_candidates(
            &self,
            _pos: BlockPos,
            _range: i32,
            _detected_players: &BTreeSet<[u8; 16]>,
            _current_mobs: &BTreeSet<[u8; 16]>,
        ) -> Vec<OminousCandidate> {
            Vec::new()
        }
        fn level_event(&mut self, event: i32, pos: BlockPos, data: i32) {
            self.events.push((event, pos, data));
        }
        fn shutter_sound(&mut self, _pos: BlockPos, open: bool) {
            self.shutters.push(open);
        }
        fn set_state(&mut self, state: TrialSpawnerState) {
            self.states.push(state);
        }
        fn set_ominous(&mut self, ominous: bool) {
            self.ominous.push(ominous);
        }
        fn discard_tracked_mobs(&mut self, mobs: &[[u8; 16]]) {
            for mob in mobs {
                self.live.remove(mob);
            }
        }
    }

    fn spawner_with(total: f32, state: TrialSpawnerState) -> TrialSpawner {
        let raw = config_with_potentials(total);
        let mut spawner = TrialSpawner::read(
            &Tag::Compound(vec![("normal_config".to_owned(), raw.clone())]),
            state,
            false,
        );
        spawner.config.normal = Config::read(&raw);
        spawner
    }

    #[test]
    fn trial_chamber_template_resolves_both_holders_and_saves_their_keys() {
        use mc_bamboo_worldgen::structure::template::StructureTemplate;

        let template =
            StructureTemplate::load("minecraft:trial_chambers/spawner/breeze/breeze").unwrap();
        let tag = template.blocks.iter().filter_map(|b| b.nbt.as_ref())
            .find(|tag| matches!(field(tag, "id"), Some(Tag::String(id)) if id == "minecraft:trial_spawner"))
            .unwrap();
        let entity = crate::archive::create_block_entity(
            "minecraft:trial_spawner",
            BlockPos::new(0, 64, 0),
            crate::BlockState(mc_bamboo_data::blocks::TRIAL_SPAWNER),
            tag,
        )
        .unwrap()
        .unwrap();
        let spawner = entity
            .as_any()
            .downcast_ref::<TrialSpawnerBlockEntity>()
            .unwrap()
            .trial_spawner();
        let normal = &spawner.config.normal;
        let ominous = &spawner.config.ominous;
        assert_eq!(
            normal.spawn_potentials,
            [Weighted::new(spawn_data("minecraft:breeze"), 1)]
        );
        assert_eq!(normal.spawn_potentials, ominous.spawn_potentials);
        assert_eq!((normal.total_mobs, normal.simultaneous_mobs), (2.0, 1.0));
        assert_eq!((ominous.total_mobs, ominous.simultaneous_mobs), (4.0, 2.0));
        assert_eq!(normal.target_simultaneous_mobs(2), 2);
        assert_eq!(normal.ticks_between_spawn, 20);
        assert_eq!(ominous.ticks_between_spawn, 20);
        assert_eq!(
            ominous.loot_tables_to_eject,
            [
                Weighted::new("minecraft:spawners/ominous/trial_chamber/key".into(), 3),
                Weighted::new(
                    "minecraft:spawners/ominous/trial_chamber/consumables".into(),
                    7
                ),
            ]
        );
        let saved = Tag::Compound(entity.write_additional().unwrap());
        for kind in ["normal", "ominous"] {
            let key = format!("{kind}_config");
            assert_eq!(
                field(&saved, &key),
                Some(&Tag::String(format!(
                    "minecraft:trial_chamber/breeze/{kind}"
                )))
            );
        }
        let mut config = FullConfig::read(&saved);
        config.override_entity("minecraft:cow");
        let saved = Tag::Compound(config.write());
        assert!(matches!(
            field(&saved, "normal_config"),
            Some(Tag::Compound(_))
        ));
        let loaded = FullConfig::read(&saved);
        assert_eq!(
            loaded.ominous.loot_tables_to_eject,
            ominous.loot_tables_to_eject
        );
        assert_eq!(loaded.normal.total_mobs, 2.0);
        assert_eq!(
            loaded.ominous.spawn_potentials,
            [Weighted::new(spawn_data("minecraft:cow"), 1)]
        );
    }

    #[test]
    fn missing_holder_defaults_only_its_field_and_keeps_trial_progress() {
        let tag = Tag::Compound(vec![
            (
                "normal_config".into(),
                Tag::String("trial_chamber/breeze/normal".into()),
            ),
            (
                "ominous_config".into(),
                Tag::String("minecraft:missing".into()),
            ),
            ("target_cooldown_length".into(), Tag::Int(500)),
            ("required_player_range".into(), Tag::Int(6)),
            ("total_mobs_spawned".into(), Tag::Int(3)),
        ]);
        let spawner = TrialSpawner::read(&tag, TrialSpawnerState::Active, false);
        assert_eq!(spawner.config.normal.total_mobs, 2.0);
        assert_eq!(spawner.config.ominous, Config::default());
        assert_eq!(spawner.config.target_cooldown_length, 500);
        assert_eq!(spawner.config.required_player_range, 6);
        assert_eq!(spawner.data.total_mobs_spawned, 3);
        let saved = Tag::Compound(spawner.additional());
        assert_eq!(
            field(&saved, "normal_config"),
            Some(&Tag::String("minecraft:trial_chamber/breeze/normal".into()))
        );
        assert!(field(&saved, "ominous_config").is_none());
    }

    #[test]
    fn all_builtin_trial_spawner_keys_resolve_including_weighted_and_equipped_mobs() {
        let mut count = 0;
        for (path, _) in mc_bamboo_data::world_registries::CORE_FILES {
            let Some(id) = path
                .strip_prefix("minecraft/trial_spawner/")
                .and_then(|s| s.strip_suffix(".json"))
            else {
                continue;
            };
            let config = Config::read(&Tag::String(id.into()));
            assert!(!config.spawn_potentials.is_empty(), "{id}");
            assert!(
                config
                    .spawn_potentials
                    .iter()
                    .all(|p| spawn_data_id(&p.data).is_some() && p.weight > 0),
                "{id}"
            );
            count += 1;
        }
        assert_eq!(count, 28);
        let slime = Config::read(&Tag::String(
            "trial_chamber/small_melee/slime/normal".into(),
        ));
        assert_eq!(
            slime
                .spawn_potentials
                .iter()
                .map(|p| p.weight)
                .collect::<Vec<_>>(),
            [3, 1]
        );
        let husk = Config::read(&Tag::String("trial_chamber/melee/husk/ominous".into()));
        let equipment = field(&husk.spawn_potentials[0].data, "equipment").unwrap();
        assert_eq!(
            field(equipment, "loot_table"),
            Some(&Tag::String(
                "minecraft:equipment/trial_chamber_melee".into()
            ))
        );
    }

    #[test]
    fn defaults_match_the_datapack_builder() {
        let config = Config::default();
        assert_eq!(config.spawn_range, 4);
        assert_eq!(config.target_total_mobs(0), 6);
        assert_eq!(config.target_total_mobs(2), 10);
        assert_eq!(config.target_simultaneous_mobs(0), 2);
        assert_eq!(config.target_simultaneous_mobs(3), 5);
        assert_eq!(config.ticks_between_spawn, 40);
        assert_eq!(TICKS_BETWEEN_ITEM_SPAWNERS, 160);
        assert_eq!(FullConfig::default().target_cooldown_length, 36_000);
        assert_eq!(FullConfig::default().required_player_range, 14);
    }

    #[test]
    fn one_full_round_goes_through_all_six_states() {
        let pos = BlockPos::new(0, 0, 0);
        let mut spawner = spawner_with(1.0, TrialSpawnerState::WaitingForPlayers);
        let mut fake = Fake::new(0).player(1);
        // 第一次扫描发现玩家；下一次 ACTIVE 时刷出唯一的一只怪。
        spawner.tick(pos, false, &mut fake);
        assert_eq!(spawner.state, TrialSpawnerState::Active);
        assert_eq!(fake.events[0].0, level_event::DETECT_PLAYER);
        assert_eq!(spawner.data.next_mob_spawns_at, 40);
        fake.time = 40;
        spawner.tick(pos, false, &mut fake);
        assert_eq!(fake.spawned.len(), 1);
        assert_eq!(spawner.data.total_mobs_spawned, 1);
        // 怪死了，且到了 20 的整数刻：进入等待奖励。玩家之后已经离开。
        fake.live.clear();
        fake.players.clear();
        fake.time = 80;
        spawner.tick(pos, false, &mut fake);
        assert_eq!(spawner.state, TrialSpawnerState::WaitingForRewardEjection);
        assert_eq!(spawner.data.cooldown_ends_at, 80 + 36_000);
        // 40 刻后开闸；弹出节奏是冷却起点之后每 30 刻，所以 140 给唯一的那位玩家弹一次。
        fake.time = 120;
        spawner.tick(pos, false, &mut fake);
        assert_eq!(spawner.state, TrialSpawnerState::EjectingReward);
        assert_eq!(fake.shutters, vec![true]);
        fake.time = 140;
        spawner.tick(pos, false, &mut fake);
        assert_eq!(fake.ejected.len(), 1);
        fake.time = 170;
        spawner.tick(pos, false, &mut fake);
        assert_eq!(spawner.state, TrialSpawnerState::Cooldown);
        assert_eq!(fake.shutters, vec![true, false]);
        // 冷却结束：清掉不祥标记、重置数据，回到等待玩家。
        fake.time = 80 + 36_000;
        spawner.tick(pos, false, &mut fake);
        assert_eq!(spawner.state, TrialSpawnerState::WaitingForPlayers);
        assert!(spawner.data.detected_players.is_empty());
        assert!(spawner.data.current_mobs.is_empty());
    }

    #[test]
    fn additional_players_raise_both_targets() {
        let mut spawner = spawner_with(20.0, TrialSpawnerState::Active);
        let mut fake = Fake::new(0).player(1).player(2).player(3);
        let pos = BlockPos::new(0, 0, 0);
        spawner.tick(pos, false, &mut fake);
        assert_eq!(spawner.data.detected_players.len(), 3);
        assert_eq!(spawner.data.additional_players(), 2);
        assert_eq!(spawner.config.normal.target_total_mobs(2), 24);
        assert_eq!(spawner.config.normal.target_simultaneous_mobs(2), 4);
        // 探测时把下一次刷怪推到 40 刻；到点以后同时最多 4 只，这一刻先刷 1 只。
        fake.time = 40;
        spawner.tick(pos, false, &mut fake);
        assert_eq!(fake.spawned.len(), 1);
    }

    #[test]
    fn scan_only_runs_every_twenty_ticks() {
        let mut spawner = spawner_with(1.0, TrialSpawnerState::WaitingForPlayers);
        let mut fake = Fake::new(1).player(1);
        spawner.tick(BlockPos::new(0, 0, 0), false, &mut fake);
        assert_eq!(fake.detected_calls.get(), 0);
        assert_eq!(spawner.state, TrialSpawnerState::WaitingForPlayers);
        fake.time = 20;
        spawner.tick(BlockPos::new(0, 0, 0), false, &mut fake);
        assert_eq!(fake.detected_calls.get(), 1);
        assert_eq!(spawner.state, TrialSpawnerState::Active);
    }

    #[test]
    fn bad_omen_switches_to_ominous_and_resets_the_round() {
        let mut spawner = spawner_with(4.0, TrialSpawnerState::Active);
        spawner.data.current_mobs.insert(uuid(9));
        spawner.data.total_mobs_spawned = 3;
        let mut fake = Fake::new(20).player(1);
        fake.players[0].bad_omen_amplifier = Some(1);
        fake.players[0].eye_block = BlockPos::new(1, 65, 2);
        fake.live.insert(uuid(9));
        spawner.tick(BlockPos::new(0, 0, 0), false, &mut fake);
        assert!(spawner.ominous);
        assert_eq!(fake.ominous, vec![true]);
        assert_eq!(
            fake.events[0],
            (level_event::OMINOUS_ACTIVATE, BlockPos::new(1, 65, 2), 0)
        );
        assert_eq!(
            fake.events[1],
            (level_event::OMINOUS_ACTIVATE, BlockPos::new(0, 0, 0), 1)
        );
        assert!(spawner.data.current_mobs.is_empty());
        assert_eq!(spawner.data.total_mobs_spawned, 0);
        assert_eq!(
            spawner.data.cooldown_ends_at,
            20 + TICKS_BETWEEN_ITEM_SPAWNERS
        );
        // 不祥激活后每 160 刻生成一个不祥物品。
        fake.time = 180;
        spawner.tick(BlockPos::new(0, 0, 0), true, &mut fake);
        assert_eq!(fake.ominous_items, 1);
        assert_eq!(
            spawner.data.cooldown_ends_at,
            180 + TICKS_BETWEEN_ITEM_SPAWNERS
        );
    }

    #[test]
    fn disk_round_trip_and_update_tag_follow_the_codecs() {
        let mut spawner = TrialSpawner::read(
            &Tag::Compound(vec![
                ("normal_config".to_owned(), config_with_potentials(2.0)),
                ("target_cooldown_length".to_owned(), Tag::Int(100)),
                ("required_player_range".to_owned(), Tag::Int(5)),
                (
                    "registered_players".to_owned(),
                    Tag::List(vec![Tag::IntArray(vec![1, 2, 3, 4])]),
                ),
                (
                    "current_mobs".to_owned(),
                    Tag::List(vec![Tag::IntArray(vec![5, 6, 7, 8])]),
                ),
                ("cooldown_ends_at".to_owned(), Tag::Long(700)),
                ("next_mob_spawns_at".to_owned(), Tag::Long(80)),
                ("total_mobs_spawned".to_owned(), Tag::Int(3)),
                ("spawn_data".to_owned(), spawn_data("minecraft:zombie")),
                (
                    "ejecting_loot_table".to_owned(),
                    Tag::String("minecraft:spawners/trial_chamber/key".to_owned()),
                ),
            ]),
            TrialSpawnerState::Active,
            false,
        );
        let tag = Tag::Compound(spawner.additional());
        let back = TrialSpawner::read(&tag, TrialSpawnerState::Active, false);
        assert_eq!(back.data, spawner.data);
        assert_eq!(back.config.target_cooldown_length, 100);
        assert_eq!(back.config.required_player_range, 5);
        assert_eq!(back.config.normal.target_total_mobs(0), 2);
        assert_eq!(
            field(&tag, "spawn_data"),
            Some(&spawn_data("minecraft:zombie"))
        );
        let update = spawner.update_tag();
        assert_eq!(field(&update, "next_mob_spawns_at"), Some(&Tag::Long(80)));
        assert_eq!(
            field(&update, "spawn_data"),
            Some(&spawn_data("minecraft:zombie"))
        );
        spawner.state = TrialSpawnerState::Cooldown;
        assert!(field(&spawner.update_tag(), "next_mob_spawns_at").is_none());
        // 默认值不写进存档。
        assert!(TrialSpawner::default().additional().is_empty());
    }

    /// 缺失的引用只影响对应的配置。
    /// A missing holder only defaults its own field.
    #[test]
    fn registry_references_resolve_through_the_trial_spawner_table() {
        let tag = Tag::Compound(vec![
            (
                "normal_config".to_owned(),
                Tag::String("minecraft:trial_chamber/breeze/normal".to_owned()),
            ),
            (
                "ominous_config".to_owned(),
                Tag::String("trial_chamber/breeze/ominous".to_owned()),
            ),
            ("required_player_range".to_owned(), Tag::Int(9)),
        ]);
        let config = FullConfig::read(&tag);
        assert!(!config.normal.spawn_potentials.is_empty());
        assert_eq!(config.normal.total_mobs, 2.0);
        assert_eq!(config.normal.simultaneous_mobs, 1.0);
        assert_eq!(config.normal.ticks_between_spawn, 20);
        assert_eq!(config.normal.spawn_potentials.len(), 1);
        assert_eq!(
            config.normal.spawn_potentials[0].data,
            spawn_data("minecraft:breeze")
        );
        assert_eq!(config.ominous.total_mobs, 4.0);
        assert_eq!(config.ominous.loot_tables_to_eject.len(), 2);
        assert_eq!(config.required_player_range, 9);
        let written = Tag::Compound(config.write());
        assert_eq!(
            field(&written, "normal_config"),
            Some(&Tag::String(
                "minecraft:trial_chamber/breeze/normal".to_owned()
            ))
        );

        let missing = FullConfig::read(&Tag::Compound(vec![
            (
                "normal_config".to_owned(),
                Tag::String("minecraft:trial_chamber/breeze/normal".to_owned()),
            ),
            (
                "ominous_config".to_owned(),
                Tag::String("probe:absent".to_owned()),
            ),
            ("required_player_range".to_owned(), Tag::Int(9)),
        ]));
        assert_eq!(missing.normal, config.normal);
        assert_eq!(missing.ominous, Config::default());
        assert_eq!(missing.required_player_range, 9);
        assert_eq!(
            missing.write(),
            vec![
                (
                    "normal_config".to_owned(),
                    Tag::String("minecraft:trial_chamber/breeze/normal".to_owned())
                ),
                ("required_player_range".to_owned(), Tag::Int(9)),
            ]
        );
    }

    #[test]
    fn malformed_client_data_never_panics() {
        let bad = Tag::Compound(vec![
            ("normal_config".to_owned(), Tag::List(vec![Tag::Byte(1)])),
            (
                "required_player_range".to_owned(),
                Tag::String("x".to_owned()),
            ),
            ("total_mobs_spawned".to_owned(), Tag::String("x".to_owned())),
            ("registered_players".to_owned(), Tag::Byte(3)),
            ("spawn_data".to_owned(), Tag::Int(9)),
        ]);
        let mut spawner = TrialSpawner::read(&bad, TrialSpawnerState::WaitingForPlayers, false);
        let mut fake = Fake::new(0).player(1);
        spawner.tick(BlockPos::new(0, 0, 0), false, &mut fake);
        assert_eq!(spawner.state, TrialSpawnerState::Inactive);
        let _ = Vec3::new(0.0, 0.0, 0.0);
    }

    #[test]
    fn inactive_waits_for_a_display_entity() {
        let mut spawner = spawner_with(1.0, TrialSpawnerState::Inactive);
        let mut fake = Fake::new(0);
        fake.display = false;
        spawner.tick(BlockPos::new(0, 0, 0), false, &mut fake);
        assert_eq!(spawner.state, TrialSpawnerState::Inactive);
        fake.display = true;
        spawner.tick(BlockPos::new(0, 0, 0), false, &mut fake);
        assert_eq!(spawner.state, TrialSpawnerState::WaitingForPlayers);
    }

    #[test]
    fn inactive_selects_spawn_data_once_even_before_players_arrive() {
        let mut spawner = spawner_with(1.0, TrialSpawnerState::Inactive);
        let mut fake = Fake::new(1);
        let expected = LegacyRandom::new(7);
        let _ = expected.next_int(1);
        for tick in 1..=3 {
            fake.time = tick;
            spawner.tick(BlockPos::new(0, 64, 0), false, &mut fake);
            assert_eq!(spawner.state, TrialSpawnerState::WaitingForPlayers);
            assert_eq!(
                spawner.data.next_spawn_data,
                Some(spawn_data("minecraft:zombie"))
            );
            assert_eq!(fake.random.seed(), expected.seed());
        }
    }

    #[test]
    fn inactive_without_potentials_caches_empty_spawn_data_and_stays_inactive() {
        let mut spawner = TrialSpawner::default();
        let mut fake = Fake::new(1);
        let seed = fake.random.seed();
        let empty = Tag::Compound(vec![("entity".to_owned(), Tag::Compound(Vec::new()))]);
        for tick in 1..=40 {
            fake.time = tick;
            spawner.tick(BlockPos::new(0, 64, 0), false, &mut fake);
            assert_eq!(spawner.state, TrialSpawnerState::Inactive);
            assert_eq!(spawner.data.next_spawn_data.as_ref(), Some(&empty));
            assert_eq!(fake.random.seed(), seed);
        }
        assert!(fake.states.is_empty());
    }

    /// 不祥物品选址的生物候选：只看这台刷怪笼记着的生物，留下活着、离中心不超过
    /// `required_player_range` 的；没记着的、死了的、走远的都不算。
    ///
    /// Mob candidates for the ominous item: only the mobs this spawner tracks, kept
    /// when alive and within `required_player_range` of the centre; untracked, dead
    /// and distant ones do not count.
    #[test]
    fn ominous_item_mobs_are_the_tracked_live_ones_in_range() {
        use crate::entity::Entity;
        let mut level = crate::testing::TestLevel::new();
        let mut ticks = crate::BlockTicks::new();
        let mut world = crate::World::new(&mut level, &mut ticks);
        let pos = BlockPos::new(0, 64, 0);
        let mut add = |at: Vec3, uuid: u8, health: Option<f32>| {
            let mut zombie = Entity::zombie(at);
            zombie.set_uuid([uuid; 16]);
            if let (Some(health), Some(mob)) = (health, zombie.kind.mob_mut()) {
                mob.health = health;
            }
            world.spawn_entity(zombie);
        };
        add(Vec3::new(4.5, 64.0, 0.5), 1, None);
        add(Vec3::new(5.5, 64.0, 0.5), 2, None);
        add(Vec3::new(0.5, 64.0, 7.5), 3, None);
        add(Vec3::new(2.5, 64.0, 0.5), 4, Some(0.0));
        let tracked: BTreeSet<[u8; 16]> = [[1; 16], [3; 16], [4; 16], [9; 16]].into();
        let context = TrialSpawnerWorld {
            world: &mut world,
            pos,
        };
        let empty_players = BTreeSet::new();
        let positions = |range: i32| -> Vec<Vec3> {
            context
                .ominous_candidates(pos, range, &empty_players, &tracked)
                .iter()
                .map(|candidate| {
                    assert!(!candidate.player);
                    candidate.position
                })
                .collect()
        };
        assert_eq!(
            positions(14),
            [Vec3::new(4.5, 64.0, 0.5), Vec3::new(0.5, 64.0, 7.5)]
        );
        assert_eq!(positions(5), [Vec3::new(4.5, 64.0, 0.5)]);
    }

    /// 不祥状态下 `spawnOminousOminousItemSpawner` 每刻先抽战利品（消耗随机源）再看冷却，
    /// 并且 `dispensing` 列表只向世界求值一次后缓存在状态数据里。
    ///
    /// While ominous, `spawnOminousOminousItemSpawner` draws from the dispensing list
    /// (advancing `level.random`) before checking the cooldown, and caches `dispensing`
    /// after the first non-empty evaluation.
    #[test]
    fn ominous_item_spawner_draws_random_before_cooldown_and_caches_dispensing() {
        let pos = BlockPos::new(0, 0, 0);
        let mut spawner = spawner_with(4.0, TrialSpawnerState::Active);
        spawner.config.ominous = spawner.config.normal.clone();
        spawner.ominous = true;
        spawner.data.detected_players.insert(uuid(1));
        spawner.data.cooldown_ends_at = 200;
        let mut fake = Fake::new(50);
        spawner.tick(pos, true, &mut fake);
        assert_eq!(fake.ominous_items, 0, "still on cooldown");
        assert_eq!(fake.dispensing_calls, 1, "dispensing evaluated once");
        let seed_after_first = fake.random.seed();
        // 第二刻仍在冷却期：`next_spawn_data` 已就绪，不再因刷怪表耗数，
        // 只因 `spawnOminousOminousItemSpawner` 抽战利品而推进随机源。
        // Second tick still on cooldown: `next_spawn_data` is already populated, so the
        // only RNG draw comes from `spawnOminousOminousItemSpawner`.
        fake.time = 51;
        spawner.tick(pos, true, &mut fake);
        assert_eq!(fake.ominous_items, 0);
        assert_eq!(fake.dispensing_calls, 1, "dispensing stays cached");
        assert_ne!(
            fake.random.seed(),
            seed_after_first,
            "random advances again on the next cooldown tick"
        );
    }
}
