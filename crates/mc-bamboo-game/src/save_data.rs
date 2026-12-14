//! `level.dat` 的运行时字段、`data/minecraft/game_rules.dat`、
//! 主世界维度 `data/` 下的 `raids.dat` 和
//! `dimensions/minecraft/overworld/data/minecraft/world_border.dat` 的编解码。
//!
//! 这一层只做「运行时状态 ⇄ NBT 复合标签」的翻译，不碰世界目录（读写在
//! [`SaveSession`](crate::save_session::SaveSession) 和 `mc-bamboo-storage`）。
//! 格式照 26.3 官方 codec：
//! - `GameRuleMap.CODEC`（`Codec.dispatchedMap`）：键是带命名空间的规则标识符，
//!   布尔规则是 NBT `Byte`，整数规则是 `Int`；只写默认特性开着的规则。
//! - `WorldBorder.Settings.CODEC`（`RecordCodecBuilder`）：九个必填字段，
//!   双精度是 `Double`、整数是 `Int`、`lerp_time` 是 `Long`。
//! - `PackedClockStates.CODEC`：`minecraft:world_clocks` 的注册名 → `ClockState`。
//! - `Raids.CODEC`：`raids.dat` 的 `raids` / `next_id` / `tick`。
//! - `PrimaryLevelData.createTag`：`GameType` / `spawn` / `difficulty_settings`。
//!
//! Translation between runtime state and the NBT compounds for `level.dat`,
//! `data/minecraft/game_rules.dat`, `data/minecraft/world_clocks.dat`,
//! the overworld's per-dimension `raids.dat` and `world_border.dat`.
//! This layer only maps state to NBT; file IO lives in `SaveSession` and
//! `mc-bamboo-storage`. Layout follows the 26.3 official codecs.

use mc_bamboo_blocks::{entity::raid::Raids, world_border::BorderSettings};
use mc_bamboo_core::{BlockPos, DimId};
use mc_bamboo_nbt::Tag;
use mc_bamboo_storage::level_dat::LevelData;
use mc_bamboo_world::{
    director::TicketOp,
    ticket::{SavedTicket, TicketTable, TicketType},
};

use crate::{
    gamerules::{GameRuleSet, Stored},
    global::Clock,
    player_save::game_mode_from_id,
    world_state::{Difficulty, RespawnData, WorldState},
};

/// 从一个复合标签里按键取值。
/// Look up a key in a compound tag.
fn get<'a>(tag: &'a Tag, key: &str) -> Option<&'a Tag> {
    match tag {
        Tag::Compound(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn get_int(tag: &Tag, key: &str) -> Option<i32> {
    match get(tag, key) {
        Some(Tag::Int(v)) => Some(*v),
        _ => None,
    }
}

fn get_long(tag: &Tag, key: &str) -> Option<i64> {
    match get(tag, key) {
        Some(Tag::Long(v)) => Some(*v),
        _ => None,
    }
}

fn get_double(tag: &Tag, key: &str) -> Option<f64> {
    match get(tag, key) {
        Some(Tag::Double(v)) => Some(*v),
        _ => None,
    }
}

/// 把当前游戏规则编成 `game_rules.dat` 的 `data` 复合标签，后面接上读档时留下的、
/// 默认特性没开的规则（[`unmodelled_game_rules`]）。
///
/// Encode the current game rules into the `data` compound of `game_rules.dat`,
/// followed by the rules the default feature set leaves disabled that were kept from
/// the loaded file ([`unmodelled_game_rules`]).
pub(crate) fn game_rules_tag(rules: &GameRuleSet, unmodelled: &[(String, Tag)]) -> Tag {
    let entries = rules
        .saved()
        .into_iter()
        .map(|(name, value)| {
            let value = match value {
                Stored::Bool(v) => Tag::Byte(i8::from(v)),
                Stored::Int(v) => Tag::Int(v),
            };
            (name.to_owned(), value)
        })
        .chain(unmodelled.iter().cloned())
        .collect();
    Tag::Compound(entries)
}

/// 整份 `game_rules.dat` 解出来的结果：启用规则的值，加上默认特性没开、Bamboo
/// 不跑的规则的原始条目。
///
/// A whole decoded `game_rules.dat`: values of the enabled rules, plus the raw
/// entries of rules the default feature set leaves disabled, which Bamboo does not run.
struct ParsedGameRules {
    values: Vec<(usize, Stored)>,
    unmodelled: Vec<(String, Tag)>,
}

/// 官方 `GameRuleMap.CODEC` 是 `Registry.byNameCodec().dispatchedMap(...)`，
/// 整份 map 一次解码；`SavedDataStorage.readSavedData` 用 `resultOrPartial`，
/// 解码失败返回 null，`computeIfAbsent` 用 `constructor()` 造全默认的 map。
/// 所以任何一条坏条目都不能「只忽略这一条」：整份解码失败，返回 `None`。
/// 注册表里有、但默认特性没开的规则（`max_minecart_speed`）codec 照样认：
/// 官方由 `GameRules` 的构造函数按世界的特性决定留不留，这里原样留着写回。
///
/// Vanilla decodes the whole dispatched map at once and falls back to the all-default
/// constructor if it fails, so a single bad entry invalidates the entire file and this
/// returns `None`. A registered rule the default feature set disables
/// (`max_minecart_speed`) still decodes: vanilla's `GameRules` constructor keeps or
/// drops it by the world's features, and Bamboo keeps it to write it back.
fn parse_game_rules(tag: &Tag) -> Option<ParsedGameRules> {
    let Tag::Compound(entries) = tag else {
        return None;
    };
    let mut parsed = ParsedGameRules {
        values: Vec::with_capacity(entries.len()),
        unmodelled: Vec::new(),
    };
    for (name, value) in entries {
        // 官方 codec 只认注册表里带命名空间的规则；布尔是 Byte、整数是 Int，
        // 整数还要在规则自己的 [min, max] 里。任一条不合格就整份作废。
        // The official codec only accepts registered namespaced rules, with Byte
        // for booleans and Int (in range) for integers; reject the whole file
        // on any mismatch instead of dropping the offending entry.
        let stored = match value {
            Tag::Byte(v) => Stored::Bool(*v != 0),
            Tag::Int(v) => Stored::Int(*v),
            _ => return None,
        };
        let index = mc_bamboo_data::gamerules::find(name)?;
        let rule = &mc_bamboo_data::gamerules::RULES[index];
        let valid = match (rule.kind, stored) {
            (mc_bamboo_data::gamerules::GameRuleKind::Bool, Stored::Bool(_)) => true,
            (mc_bamboo_data::gamerules::GameRuleKind::Int, Stored::Int(v)) => {
                (rule.min..=rule.max).contains(&v)
            }
            _ => false,
        };
        if !valid {
            return None;
        }
        if rule.enabled {
            parsed.values.push((index, stored));
        } else {
            parsed.unmodelled.push((name.clone(), value.clone()));
        }
    }
    Some(parsed)
}

/// 把 `game_rules.dat` 的 `data` 复合标签套回游戏规则；整份解码失败时全部保持默认
/// （见 [`parse_game_rules`]）。
///
/// Apply a `game_rules.dat` `data` compound back onto the game rules; when the whole
/// file fails to decode every rule keeps its default (see [`parse_game_rules`]).
pub(crate) fn apply_game_rules(rules: &mut GameRuleSet, tag: &Tag) {
    let Some(parsed) = parse_game_rules(tag) else {
        return;
    };
    for (index, stored) in parsed.values {
        rules.set_saved(index, stored);
    }
}

/// 读进来的 `game_rules.dat` 里默认特性没开的规则，存盘时原样写回；整份解码失败时
/// 为空（官方那时也是全默认）。
///
/// Rules in the loaded `game_rules.dat` that the default feature set disables, written
/// back as they were; empty when the whole file fails to decode (vanilla then uses
/// all defaults too).
pub(crate) fn unmodelled_game_rules(tag: &Tag) -> Vec<(String, Tag)> {
    parse_game_rules(tag).map_or_else(Vec::new, |parsed| parsed.unmodelled)
}

/// 把所有世界时钟编成 `world_clocks.dat` 的 `data` 复合标签。
/// 官方 `PackedClockStates.CODEC` 是 `Codec.unboundedMap(WorldClock.CODEC, ClockState.CODEC)`，
/// 键是注册名字符串；`ClockState.CODEC` 必填 `total_ticks`，其余三项是可选字段。
///
/// Encode all registered clocks into the `data` compound of `world_clocks.dat`.
/// Vanilla uses `Codec.unboundedMap(WorldClock.CODEC, ClockState.CODEC)` with
/// registry-name keys; `ClockState.CODEC` requires `total_ticks` and makes the
/// other three fields optional.
pub(crate) fn world_clocks_tag(global: &crate::global::Global) -> Tag {
    let entries = global
        .registered_clocks()
        .map(|(name, clock)| {
            (
                name.to_owned(),
                Tag::Compound(vec![
                    ("total_ticks".to_owned(), Tag::Long(clock.total_ticks)),
                    ("partial_tick".to_owned(), Tag::Float(clock.partial_tick)),
                    ("rate".to_owned(), Tag::Float(clock.rate)),
                    ("paused".to_owned(), Tag::Byte(i8::from(clock.paused))),
                ]),
            )
        })
        .collect();
    Tag::Compound(entries)
}

/// 解出 `world_clocks.dat`；任一条坏数据都让整份作废（官方 `resultOrPartial` +
/// `computeIfAbsent` 的默认构造），返回空表时不改运行时的时钟。
/// 未知注册名按官方 `unboundedMap` 由键 codec 拒绝，同样整份作废。
///
/// Decode `world_clocks.dat`; any bad entry invalidates the whole file (vanilla's
/// `resultOrPartial` plus the default constructor). Unknown registry names are
/// rejected by the official key codec, so they invalidate it too.
fn parse_world_clocks<'a>(
    tag: &'a Tag,
    global: &crate::global::Global,
) -> Option<Vec<(&'a str, Clock)>> {
    let Tag::Compound(entries) = tag else {
        return None;
    };
    let mut parsed = Vec::with_capacity(entries.len());
    for (name, value) in entries {
        let clock_name = name.as_str();
        global.clock_named(clock_name)?;
        let total_ticks = get_long(value, "total_ticks")?;
        let partial_tick = match get(value, "partial_tick") {
            Some(Tag::Float(v)) if v.is_finite() => *v,
            Some(_) => return None,
            None => 0.0,
        };
        // `ExtraCodecs.POSITIVE_FLOAT` 是 (0, Float.MAX] 的闭区间检查，NaN 也过不了。
        // `ExtraCodecs.POSITIVE_FLOAT` checks (0, MAX]; NaN fails it too.
        let rate = match get(value, "rate") {
            Some(Tag::Float(v)) if *v > 0.0 && v.is_finite() => *v,
            Some(_) => return None,
            None => 1.0,
        };
        let paused = match get(value, "paused") {
            Some(Tag::Byte(v)) => *v != 0,
            Some(_) => return None,
            None => false,
        };
        parsed.push((
            clock_name,
            Clock {
                total_ticks,
                partial_tick,
                rate,
                paused,
            },
        ));
    }
    Some(parsed)
}

/// `WanderingTraderData.CODEC`：`spawn_delay` / `spawn_chance` 两个
/// `optionalFieldOf` 字段，缺省 24000 / 25；值等于缺省时官方 codec 仍写入。
///
/// `WanderingTraderData.CODEC`: the two optional fields `spawn_delay` and
/// `spawn_chance`, defaulting to 24000 / 25.
pub fn wandering_trader_tag(
    data: mc_bamboo_blocks::entity::mob::wandering_trader_spawner::WanderingTraderData,
) -> Tag {
    let (delay, chance) = data.tag();
    Tag::Compound(vec![
        ("spawn_delay".to_owned(), Tag::Int(delay)),
        ("spawn_chance".to_owned(), Tag::Int(chance)),
    ])
}

/// 解 `wandering_trader.dat`；坏档 / 缺字段走官方 `resultOrPartial` 的默认值。
/// 未知字段按 codec 忽略。
///
/// Decode `wandering_trader.dat`; a missing or invalid field falls back to the
/// official codec defaults. Unknown fields are ignored.
pub fn parse_wandering_trader(
    tag: &Tag,
) -> mc_bamboo_blocks::entity::mob::wandering_trader_spawner::WanderingTraderData {
    use mc_bamboo_blocks::entity::mob::wandering_trader_spawner as spawner;
    let delay = match get(tag, "spawn_delay") {
        Some(Tag::Int(value)) => *value,
        _ => spawner::DEFAULT_SPAWN_DELAY,
    };
    let chance = match get(tag, "spawn_chance") {
        Some(Tag::Int(value)) => *value,
        _ => spawner::MIN_SPAWN_CHANCE,
    };
    spawner::WanderingTraderData::from_tag(delay, chance)
}

/// `WeatherData.CODEC`：五个必填字段，按 codec 的顺序写
/// `clear_weather_time` / `rain_time` / `thunder_time` / `raining` / `thundering`。
///
/// `WeatherData.CODEC`: five required fields in codec order.
pub(crate) fn weather_tag(weather: &crate::world_state::Weather) -> Tag {
    Tag::Compound(vec![
        (
            "clear_weather_time".to_owned(),
            Tag::Int(weather.clear_time),
        ),
        ("rain_time".to_owned(), Tag::Int(weather.rain_time)),
        ("thunder_time".to_owned(), Tag::Int(weather.thunder_time)),
        ("raining".to_owned(), Tag::Byte(i8::from(weather.raining))),
        (
            "thundering".to_owned(),
            Tag::Byte(i8::from(weather.thundering)),
        ),
    ])
}

/// `RandomSequences.CODEC`：`salt` 必填，两个开关缺省为真、等于缺省时不写，`sequences` 是
/// 序列名到 `{source: [seedLo, seedHi]}` 的映射（`XoroshiroRandomSource.CODEC` 只存两个种子，
/// 不存高斯缓存）。
///
/// `RandomSequences.CODEC`: `salt` is required, the two switches default to true and are left
/// out at the default, and `sequences` maps each name to `{source: [seedLo, seedHi]}`
/// (`XoroshiroRandomSource.CODEC` keeps only the two seeds, not the Gaussian cache).
pub(crate) fn random_sequences_tag(sequences: &mc_bamboo_loot::RandomSequences) -> Tag {
    let (salt, include_world_seed, include_sequence_id) = sequences.seed_defaults();
    let mut entries = vec![("salt".to_owned(), Tag::Int(salt))];
    if !include_world_seed {
        entries.push(("include_world_seed".to_owned(), Tag::Byte(0)));
    }
    if !include_sequence_id {
        entries.push(("include_sequence_id".to_owned(), Tag::Byte(0)));
    }
    let map = sequences
        .states()
        .into_iter()
        .map(|(key, (seed_lo, seed_hi))| {
            (
                key,
                Tag::Compound(vec![(
                    "source".to_owned(),
                    Tag::LongArray(vec![seed_lo, seed_hi]),
                )]),
            )
        })
        .collect();
    entries.push(("sequences".to_owned(), Tag::Compound(map)));
    Tag::Compound(entries)
}

/// 把 `random_sequences.dat` 装进 `sequences`。缺 `salt` / `sequences` 或开关不是数值时整份
/// 作废（官方读不出就 `computeIfAbsent` 新建一份，新建的是脏的）；单条序列名或种子坏了只丢
/// 那一条（`resultOrPartial` 留下解得开的）。读成功后不脏。
///
/// Load `random_sequences.dat` into `sequences`. A missing `salt` / `sequences` or a
/// non-numeric switch voids the whole file (vanilla's `computeIfAbsent` then creates a fresh,
/// dirty set); a bad sequence name or seed drops only that entry (`resultOrPartial` keeps the
/// decodable ones). A successful load is clean.
pub(crate) fn load_random_sequences(tag: &Tag, sequences: &mut mc_bamboo_loot::RandomSequences) {
    let flag = |key: &str| -> Option<bool> {
        match get(tag, key) {
            None => Some(true),
            Some(value) => Some(number(value)? as i8 != 0),
        }
    };
    let Some(salt) = get(tag, "salt").and_then(number) else {
        return;
    };
    let (Some(include_world_seed), Some(include_sequence_id)) =
        (flag("include_world_seed"), flag("include_sequence_id"))
    else {
        return;
    };
    let Some(Tag::Compound(map)) = get(tag, "sequences") else {
        return;
    };
    sequences.set_seed_defaults(salt as i32, include_world_seed, include_sequence_id);
    sequences.clear();
    for (key, entry) in map {
        let Some(id) = mc_bamboo_command::Identifier::parse(key) else {
            continue;
        };
        let Some([seed_lo, seed_hi]) = get(entry, "source").and_then(long_pair) else {
            continue;
        };
        sequences.restore(&id.to_registry_name(), seed_lo, seed_hi);
    }
    sequences.mark_clean();
}

/// `Codec.LONG_STREAM` 加 `Util.fixedSize(…, 2)`：NBT 里的长整数组，或全是数值的列表 / 数组，
/// 必须正好两个。
///
/// `Codec.LONG_STREAM` with `Util.fixedSize(…, 2)`: an NBT long array, or any list / array of
/// numbers, with exactly two elements.
fn long_pair(tag: &Tag) -> Option<[i64; 2]> {
    let values: Vec<i64> = match tag {
        Tag::LongArray(values) => values.clone(),
        Tag::IntArray(values) => values.iter().map(|v| i64::from(*v)).collect(),
        Tag::ByteArray(values) => values.iter().map(|v| i64::from(*v)).collect(),
        Tag::List(values) => values.iter().map(number).collect::<Option<_>>()?,
        _ => return None,
    };
    values.try_into().ok()
}

/// `NbtOps.getNumberValue`：任何数值标签，取整数部分。
///
/// `NbtOps.getNumberValue`: any numeric tag, integral part.
fn number(tag: &Tag) -> Option<i64> {
    Some(match tag {
        Tag::Byte(v) => i64::from(*v),
        Tag::Short(v) => i64::from(*v),
        Tag::Int(v) => i64::from(*v),
        Tag::Long(v) => *v,
        Tag::Float(v) => *v as i64,
        Tag::Double(v) => *v as i64,
        _ => return None,
    })
}

/// `NbtOps.getNumberValue(...).intValue()`：任何数值标签都认，长整数按 Java 的 `(int)` 截断，
/// 浮点按 `(int)` 饱和取整。
///
/// `NbtOps.getNumberValue(...).intValue()`: any numeric tag; longs wrap like Java's `(int)`
/// and floats saturate.
fn numeric_int(tag: &Tag, key: &str) -> Option<i32> {
    Some(match get(tag, key)? {
        Tag::Byte(v) => i32::from(*v),
        Tag::Short(v) => i32::from(*v),
        Tag::Int(v) => *v,
        Tag::Long(v) => *v as i32,
        Tag::Float(v) => *v as i32,
        Tag::Double(v) => *v as i32,
        _ => return None,
    })
}

/// `Codec.BOOL` 从 NBT 读：数值标签的 `byteValue() != 0`。
///
/// `Codec.BOOL` from NBT: a numeric tag's `byteValue() != 0`.
fn numeric_bool(tag: &Tag, key: &str) -> Option<bool> {
    numeric_int(tag, key).map(|value| value as i8 != 0)
}

/// 解 `weather.dat`；字段全是必填，缺一个或类型不对时官方 codec 读失败，
/// `SavedDataStorage` 按默认构造（全 0、不下雨），这里返回 `None` 让调用方用默认值。
///
/// Decode `weather.dat`. Every field is required; a missing or mistyped one fails the
/// official codec and `SavedDataStorage` falls back to the default (all zero, clear), so
/// this returns `None` and the caller keeps the default.
fn parse_weather(tag: &Tag) -> Option<crate::world_state::Weather> {
    Some(crate::world_state::Weather {
        clear_time: numeric_int(tag, "clear_weather_time")?,
        rain_time: numeric_int(tag, "rain_time")?,
        thunder_time: numeric_int(tag, "thunder_time")?,
        raining: numeric_bool(tag, "raining")?,
        thundering: numeric_bool(tag, "thundering")?,
        ..crate::world_state::Weather::default()
    })
}

/// 启动时按 `ServerLevel.prepareWeather` 初始化当前强度，上一刻的值保持为零。
/// Initialize current levels at startup as in `ServerLevel.prepareWeather`, leaving previous levels at zero.
pub(crate) fn restore_weather(tag: &Tag) -> crate::world_state::Weather {
    let mut weather = parse_weather(tag).unwrap_or_default();
    if weather.raining {
        weather.rain_level = 1.0;
        if weather.thundering {
            weather.thunder_level = 1.0;
        }
    }
    weather
}

/// 把世界边界设置编成 `world_border.dat` 的 `data` 复合标签（九个必填字段）。
/// Encode border settings into the `data` compound (nine required fields).
pub(crate) fn world_border_tag(s: &BorderSettings) -> Tag {
    Tag::Compound(vec![
        ("center_x".to_owned(), Tag::Double(s.center_x)),
        ("center_z".to_owned(), Tag::Double(s.center_z)),
        (
            "damage_per_block".to_owned(),
            Tag::Double(s.damage_per_block),
        ),
        ("safe_zone".to_owned(), Tag::Double(s.safe_zone)),
        ("warning_blocks".to_owned(), Tag::Int(s.warning_blocks)),
        ("warning_time".to_owned(), Tag::Int(s.warning_time)),
        ("size".to_owned(), Tag::Double(s.size)),
        ("lerp_time".to_owned(), Tag::Long(s.lerp_time)),
        ("lerp_target".to_owned(), Tag::Double(s.lerp_target)),
    ])
}

/// 解出 `world_border.dat` 的九个字段；缺一或类型不对返回 `None`（调用方用默认）。
/// Decode the nine fields; return `None` (use defaults) if any is missing.
pub(crate) fn parse_world_border(tag: &Tag) -> Option<BorderSettings> {
    Some(BorderSettings {
        center_x: get_double(tag, "center_x")?,
        center_z: get_double(tag, "center_z")?,
        damage_per_block: get_double(tag, "damage_per_block")?,
        safe_zone: get_double(tag, "safe_zone")?,
        warning_blocks: get_int(tag, "warning_blocks")?,
        warning_time: get_int(tag, "warning_time")?,
        size: get_double(tag, "size")?,
        lerp_time: get_long(tag, "lerp_time")?,
        lerp_target: get_double(tag, "lerp_target")?,
    })
}

/// 把运行时状态写回 `LevelData`，逐字段对应官方
/// `PrimaryLevelData.setTagData`（`createTag` 的私有实现）读取的运行时字段。
///
/// Bamboo 没有运行时状态的字段（`LevelName`、`allowCommands`、数据包和
/// 特性列表、`removed_features`、单人 UUID）不动：官方把 `LevelSettings.parse` /
/// `PrimaryLevelData.parse` 读进来的值原样留着再写回。新世界的这些值在
/// [`crate::save_session::SaveSession::open`] 里按官方 `createNewWorldData` 定好。
///
/// Copy runtime state into `LevelData`, field by field, matching what vanilla's
/// `PrimaryLevelData.setTagData` reads.
///
/// Fields Bamboo has no runtime state for (`LevelName`, `allowCommands`,
/// data packs and features, `removed_features`, the single-player UUID) are left
/// alone: vanilla keeps what `LevelSettings.parse` / `PrimaryLevelData.parse` read
/// and writes it back. A fresh world gets them in
/// [`crate::save_session::SaveSession::open`], as `createNewWorldData` does.
pub(crate) fn sync_level_data(
    level: &mut LevelData,
    state: &WorldState,
    time: i64,
    last_played: i64,
) {
    // `settings.gameType()`：新玩家进服时的默认游戏模式。
    level.game_type = state.default_game_mode as i32;
    // `respawnData`：`GlobalPos`（维度 + 出生点）加 yaw/pitch，照 `LevelData.RespawnData.CODEC`。
    level.spawn.dimension = state.spawn.dim.key().to_owned();
    level.spawn.x = state.spawn.pos.x;
    level.spawn.y = state.spawn.pos.y;
    level.spawn.z = state.spawn.pos.z;
    level.spawn.yaw = state.spawn.yaw;
    level.spawn.pitch = state.spawn.pitch;
    // `settings.difficultySettings()`：hardcore 来自新世界的 `server.properties`，
    // 之后跟着存档走；locked 走 `/difficulty` 的运行态。
    // `settings.difficultySettings()`: hardcore comes from `server.properties` for a
    // new world and then follows the save; locked is the `/difficulty` runtime state.
    level.difficulty.difficulty = state.difficulty.name().to_owned();
    level.difficulty.hardcore = state.hardcore;
    level.difficulty.locked = state.difficulty_locked;
    // `gameTime` / `Util.getEpochMillis()`。
    level.time = time;
    level.last_played = last_played;
    // `MinecraftServer.loadLevel` 的 `setModdedInfo("vanilla", false)`：品牌表是
    // `LinkedHashSet`，没有 vanilla 才追加到末尾；`wasModded |= false` 不变。
    // `setModdedInfo("vanilla", false)` in `MinecraftServer.loadLevel`: the brands are
    // a `LinkedHashSet`, so vanilla is appended only when missing; `wasModded |=
    // false` leaves it as it was.
    if !level.server_brands.iter().any(|brand| brand == "vanilla") {
        level.server_brands.push("vanilla".to_owned());
    }
    // `initialized` 一开局就 true（官方 parse 缺字段时也是 true）；世界已经建好了。
    level.initialized = true;
    // `writeVersionHistory`：末项不是当前 DataVersion 时追加。
    // `writeVersionHistory`: append the current DataVersion unless it is already last.
    let current = mc_bamboo_data::version::DATA_VERSION;
    if level.version_history.last() != Some(&current) {
        level.version_history.push(current);
    }
    level.data_version = current;
    level.version = Default::default();
    level.format_version = mc_bamboo_storage::level_dat::LEVEL_FORMAT_VERSION;
}

/// 把启动读到的 `level.dat` 套回运行时世界设置（进服序列和命令都从这里读）。
/// Apply the loaded `level.dat` back onto runtime world settings at startup.
pub(crate) fn apply_level_data(state: &mut WorldState, level: &LevelData) {
    state.default_game_mode = game_mode_from_id(level.game_type);
    // 不认识的维度键按主世界：官方 `MinecraftServer.findRespawnDimension` 找不到这个
    // 维度时也退回主世界。
    // An unknown dimension key falls back to the overworld, like vanilla
    // `MinecraftServer.findRespawnDimension`.
    state.spawn = RespawnData::of(
        DimId::from_key(&level.spawn.dimension).unwrap_or_default(),
        BlockPos::new(level.spawn.x, level.spawn.y, level.spawn.z),
        level.spawn.yaw,
        level.spawn.pitch,
    );
    if let Some(difficulty) = Difficulty::ALL
        .iter()
        .copied()
        .find(|d| d.name() == level.difficulty.difficulty)
    {
        state.difficulty = difficulty;
    }
    state.difficulty_locked = level.difficulty.locked;
    state.hardcore = level.difficulty.hardcore;
}

/// 把各岛的袭击汇总成一份 `raids.dat` 的 `data` 复合标签。
///
/// 官方一个维度一份 `Raids`，Bamboo 每岛一份，存盘时并成一张表。每场袭击的 id
/// **原样保留**：袭击者把它存在自己的 NBT 里（`RaidId`，随区块存盘），重新编号
/// 会让读回来的袭击者找不到自己的袭击。各岛共用一个 `next_id` 计数器，id 本来
/// 就不会相同。`next_id` / `tick` 取所有表里的最大值。
///
/// Roll every island's raids into one `raids.dat` `data` compound. Every raid
/// **keeps its id**: raiders store it in their own NBT (`RaidId`, saved with the
/// chunk), so renumbering would leave reloaded raiders unable to find their raid.
/// Islands share one `next_id` counter, so ids never collide. `next_id` and
/// `tick` are the maxima over all tables.
pub(crate) fn raids_tag(islands: &[(u32, Raids)]) -> Tag {
    let mut out = Raids::new();
    if let Some(next_id) = islands.iter().map(|(_, raids)| raids.next_id.get()).max() {
        out.next_id = mc_bamboo_blocks::entity::raid::RaidIds::starting_at(next_id);
    }
    out.tick = islands
        .iter()
        .map(|(_, raids)| raids.tick)
        .max()
        .unwrap_or(0);
    for (_, raids) in islands {
        for (&id, raid) in &raids.raids {
            out.raids.entry(id).or_insert_with(|| raid.clone());
        }
    }
    out.to_tag()
}

/// `TicketStorage.CODEC` 省略空列表，`Ticket.CODEC` 省略零剩余刻数。
/// Empty lists and zero remaining lifetimes are omitted by the respective codecs.
pub(crate) fn chunk_tickets_tag(saved: &[SavedTicket]) -> Tag {
    if saved.is_empty() {
        return Tag::Compound(Vec::new());
    }
    let tickets = saved
        .iter()
        .filter_map(|ticket| {
            let kind = match ticket.ty {
                TicketType::Forced => "minecraft:forced",
                TicketType::Portal => "minecraft:portal",
                _ => return None,
            };
            let mut fields = vec![
                (
                    "chunk_pos".to_owned(),
                    Tag::IntArray(vec![ticket.pos.x, ticket.pos.z]),
                ),
                ("level".to_owned(), Tag::Int(ticket.level)),
                ("type".to_owned(), Tag::String(kind.to_owned())),
            ];
            if ticket.ticks_left != 0 {
                fields.push(("ticks_left".to_owned(), Tag::Long(ticket.ticks_left)));
            }
            Some(Tag::Compound(fields))
        })
        .collect();
    Tag::Compound(vec![("tickets".to_owned(), Tag::List(tickets))])
}

/// 计时和槽序取自维度宿主。开服后第一刻之前或同刻有待处理命令时，合并还没送达的票。
/// The dimension host owns timers and slot order. Include pending startup and command changes.
pub(crate) fn saved_tickets(
    global: &crate::global::Global,
    dim: DimId,
    source: Option<(&crate::hosts::Hosts, bool)>,
) -> Tag {
    let table = source
        .and_then(|(hosts, _)| hosts.get(dim))
        .map(|host| host.director().tickets());
    let closing = source.is_some_and(|(_, closing)| closing);
    let pending = global
        .ticket_requests
        .iter()
        .filter(|_| dim == DimId::Overworld)
        .chain(
            global
                .dim_ticket_requests
                .iter()
                .filter(|(d, _)| *d == dim)
                .map(|(_, op)| op),
        );
    let forced = global.forced_in(dim);
    let mut saved = table
        .map(|t| t.tickets_for_save(closing))
        .unwrap_or_default();
    if table.is_none() || pending.clone().next().is_some() {
        let mut snapshot = TicketTable::new();
        for ticket in saved.drain(..) {
            snapshot.restore_ticket(ticket);
        }
        for op in pending {
            match *op {
                TicketOp::Restore(ticket) => snapshot.restore_ticket(ticket),
                TicketOp::Forced { pos, forced } => snapshot.set_forced(pos, forced),
                _ => {}
            }
        }
        for &pos in forced {
            if !snapshot
                .tickets_at(pos)
                .iter()
                .any(|t| t.ty == TicketType::Forced)
            {
                snapshot.set_forced(pos, true);
            }
        }
        saved = snapshot.tickets_for_save(closing);
    }
    // 测试世界的预加载和插件拥有自己的票，不能变成 /forceload。
    // Test-world preloads and plugin tickets must not become /forceload entries.
    saved.retain(|t| t.ty != TicketType::Forced || forced.contains(&t.pos));
    chunk_tickets_tag(&saved)
}

pub(crate) fn parse_chunk_tickets(tag: &Tag) -> Vec<SavedTicket> {
    let Some(Tag::List(tickets)) = get(tag, "tickets") else {
        return Vec::new();
    };
    tickets
        .iter()
        .filter_map(|ticket| {
            let Tag::String(kind) = get(ticket, "type")? else {
                return None;
            };
            let ty = match kind.strip_prefix("minecraft:").unwrap_or(kind) {
                "forced" => TicketType::Forced,
                "portal" => TicketType::Portal,
                _ => return None,
            };
            let (x, z) = match get(ticket, "chunk_pos")? {
                Tag::IntArray(values) if values.len() == 2 => (values[0], values[1]),
                Tag::List(values) if values.len() == 2 => match (&values[0], &values[1]) {
                    (Tag::Int(x), Tag::Int(z)) => (*x, *z),
                    _ => return None,
                },
                _ => return None,
            };
            Some(SavedTicket {
                pos: mc_bamboo_core::ChunkPos::new(x, z),
                ty,
                level: get_int(ticket, "level")?,
                ticks_left: get_long(ticket, "ticks_left").unwrap_or(0),
            })
        })
        .collect()
}

#[cfg(any(test, feature = "oracle-samples"))]
pub(crate) fn parse_forced_chunks(tag: &Tag) -> Vec<mc_bamboo_core::ChunkPos> {
    parse_chunk_tickets(tag)
        .into_iter()
        .filter(|t| t.ty == TicketType::Forced)
        .map(|t| t.pos)
        .collect()
}

fn restore_tickets(global: &mut crate::global::Global, dim: DimId, tag: &Tag) {
    for ticket in TicketTable::activation_order(parse_chunk_tickets(tag)) {
        if ticket.ty == TicketType::Forced {
            global.forced_in_mut(dim).insert(ticket.pos);
        }
        let op = TicketOp::Restore(ticket);
        if dim == DimId::Overworld {
            global.ticket_requests.push(op);
        } else {
            global.dim_ticket_requests.push((dim, op));
        }
    }
}

/// 启动时从 `data/` 读到的 saved data，供 `World::build` 采用。
/// Saved-data compounds loaded from `data/` at startup for `World::build`.
#[derive(Debug, Default)]
pub(crate) struct StartupData {
    pub(crate) game_rules: Option<Tag>,
    pub(crate) world_border: Option<Tag>,
    pub(crate) world_clocks: Option<Tag>,
    /// `raids.dat` 的 `data` 复合标签。官方覆盖整个维度，Bamboo 在家岛加载。
    pub(crate) raids: Raids,
    /// `data/minecraft/maps/last_id.dat` 与 `data/minecraft/maps/<id>.dat` 读回的地图表。
    pub(crate) maps: crate::map::MapStore,
    /// 全局 `data/minecraft/wandering_trader.dat` 的 `data` 复合标签。
    pub(crate) wandering_trader: Option<Tag>,
    /// 全局 `data/minecraft/weather.dat` 的 `data` 复合标签（`WeatherData.TYPE`）。
    ///
    /// The `data` compound of the global `data/minecraft/weather.dat` (`WeatherData.TYPE`).
    pub(crate) weather: Option<Tag>,
    /// 每个命名空间一份 `command_storage.dat` 的 `data` 复合标签。
    pub(crate) command_storage: Vec<(String, Tag)>,
    /// 全局 `data/minecraft/stopwatches.dat` 的 `data` 复合标签。
    ///
    /// The `data` compound of the global `data/minecraft/stopwatches.dat`.
    pub(crate) stopwatches: Option<Tag>,
    /// 全局 `data/minecraft/scoreboard.dat` 的 `data` 复合标签（计分板和队伍）。
    ///
    /// The `data` compound of the global `data/minecraft/scoreboard.dat` (scoreboard and
    /// teams).
    pub(crate) scoreboard: Option<Tag>,
    /// 全局 `data/minecraft/custom_boss_events.dat` 的 `data` 复合标签（命令建的 Boss 栏）。
    ///
    /// The `data` compound of the global `data/minecraft/custom_boss_events.dat` (command-made
    /// boss bars).
    pub(crate) boss_bars: Option<Tag>,
    /// 全局 `data/minecraft/random_sequences.dat` 的 `data` 复合标签（`/random` 和 `/loot` 用的
    /// 按名随机序列）。
    ///
    /// The `data` compound of the global `data/minecraft/random_sequences.dat` (the named
    /// random sequences of `/random` and `/loot`).
    pub(crate) random_sequences: Option<Tag>,
    /// 全局 `data/minecraft/scheduled_events.dat` 的 `data` 复合标签（`/schedule` 的队列）。
    ///
    /// The `data` compound of the global `data/minecraft/scheduled_events.dat` (the
    /// `/schedule` queue).
    pub(crate) scheduled_events: Option<Tag>,
    /// 维度 `data/minecraft/chunk_tickets.dat` 的 `data` 复合标签（`/forceload` 的票）。
    ///
    /// The `data` compound of the dimension's `data/minecraft/chunk_tickets.dat`
    /// (`/forceload`'s tickets).
    pub(crate) chunk_tickets: Option<Tag>,
    /// 下界、末地各自 `data/minecraft/` 下读回的边界和强制加载（主世界的是上面那几项）。
    /// 下标是 `DimId::index() - 1`。
    ///
    /// The nether's and end's own `data/minecraft/` border and force-loads
    /// (the overworld's are the fields above), indexed by `DimId::index() - 1`.
    pub(crate) elsewhere: [DimensionStartup; 2],
}

/// 一个维度（下界或末地）自己的 `data/minecraft/` 里启动时读回的东西。
///
/// What one dimension's (the nether's or end's) own `data/minecraft/` holds
/// at start-up.
#[derive(Debug, Default)]
pub(crate) struct DimensionStartup {
    pub(crate) world_border: Option<Tag>,
    pub(crate) chunk_tickets: Option<Tag>,
}

impl StartupData {
    /// 把游戏规则、边界和世界时钟套到 `Global`/`Region` 上。边界的 `restore`
    /// 要传存档里的游戏时间，和官方 `applyInitialSettings(getGameTime())` 一致。
    ///
    /// Apply game rules, border and world clocks to `Global`/`Region`; `restore`
    /// takes the saved game time, like vanilla's
    /// `applyInitialSettings(getGameTime())`.
    pub(crate) fn apply(
        &self,
        global: &mut crate::global::Global,
        region: &mut crate::region::Region,
        game_time: i64,
    ) {
        if let Some(tag) = &self.game_rules {
            apply_game_rules(global.rules_mut(), tag);
        }
        if let Some(settings) = self.world_border.as_ref().and_then(parse_world_border) {
            *global.world_border_mut() =
                mc_bamboo_blocks::world_border::WorldBorder::restore(settings, game_time);
        }
        if let Some(clocks) = self
            .world_clocks
            .as_ref()
            .and_then(|tag| parse_world_clocks(tag, global))
        {
            for (name, state) in clocks {
                global.restore_clock(name, state);
            }
            global.publish_clock_ticks();
        }
        if let Some(tag) = &self.weather {
            global.state_mut().weather = restore_weather(tag);
        }
        if let Some(tag) = &self.wandering_trader {
            // `GlobalView` 是全服一份的权威副本，启动时读档只改它。
            // `GlobalView` is the authoritative global copy; loading changes it.
            region.global.wandering_trader_data = parse_wandering_trader(tag);
        }
        for (namespace, tag) in &self.command_storage {
            global.command_storage.load_namespace(namespace, tag);
        }
        if let Some(tag) = &self.stopwatches {
            // 官方 `Stopwatches.unpack`：读回的每只秒表从此刻重新起算。
            // The official `Stopwatches.unpack`: each loaded stopwatch restarts now.
            global.stopwatches = crate::command::stopwatch::Stopwatches::from_tag(
                tag,
                crate::command::stopwatch::current_time(),
            );
        }
        if let Some(tag) = &self.scoreboard {
            *global.scoreboard_mut() = crate::scoreboard::Scoreboard::from_saved_tag(tag);
        }
        if let Some(tag) = &self.boss_bars {
            global.boss_bars_mut().load_saved(tag);
        }
        if let Some(tag) = &self.random_sequences {
            load_random_sequences(tag, &mut global.random_sequences);
        }
        if let Some(tag) = &self.scheduled_events {
            global.packs.schedule = crate::datapack::schedule::TimerQueue::from_tag(tag);
        }
        if let Some(tag) = &self.chunk_tickets {
            restore_tickets(global, DimId::Overworld, tag);
        }
        // 下界、末地的边界和强制加载（每个维度一份，多维度设计稿 2.3）。强制票交给那个
        // 维度的宿主，第一刻就把它建出来。
        // The nether's and end's borders and force-loads (one per dimension,
        // dimension design 2.3). Forced tickets go to that dimension's host,
        // which the first tick builds.
        for (dim, loaded) in [mc_bamboo_core::DimId::Nether, mc_bamboo_core::DimId::End]
            .into_iter()
            .zip(&self.elsewhere)
        {
            if let Some(settings) = loaded.world_border.as_ref().and_then(parse_world_border) {
                *global.world_border_of_mut(dim) =
                    mc_bamboo_blocks::world_border::WorldBorder::restore(settings, game_time);
            }
            if let Some(tag) = &loaded.chunk_tickets {
                restore_tickets(global, dim, tag);
            }
        }
        // `raids.dat` 是维度级的：只有家岛在启动时加载，别的岛从它拆出去。
        // `raids.dat` is dimension-wide: only the home island loads it at
        // startup; other islands get their raids from a later split.
        region.raids = self.raids.clone();
        // 地图索引与地图数据全服一份，权威副本放在 `Global`，随 `GlobalView` 发布给各岛。
        // Map index and data are server-wide on `Global`, published to every island via `GlobalView`.
        global.set_maps(self.maps.clone());
        global.publish(region);
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::gamerules;

    use super::*;

    #[test]
    fn game_rules_round_trip_keeps_an_edited_rule() {
        let mut rules = GameRuleSet::vanilla();
        let index = gamerules::find("minecraft:random_tick_speed").unwrap();
        assert!(matches!(
            rules.assign(index, "7"),
            crate::gamerules::Assignment::Updated(_)
        ));
        let tag = game_rules_tag(&rules, &[]);
        assert!(matches!(
            get(&tag, "minecraft:random_tick_speed"),
            Some(Tag::Int(7))
        ));
        // 布尔规则写成 Byte（本版本的规则名是 fire_damage）。
        assert!(matches!(
            get(&tag, "minecraft:fire_damage"),
            Some(Tag::Byte(_))
        ));

        let mut restored = GameRuleSet::vanilla();
        apply_game_rules(&mut restored, &tag);
        assert_eq!(restored.int(index), 7);
    }

    /// 官方 `SavedDataStorage` 读坏整份 saved data 就用默认构造；坏一条不能
    /// 只忽略那一条、把同文件里其它好条目套上去。
    #[test]
    fn a_bad_game_rule_entry_invalidates_the_whole_file() {
        let mut rules = GameRuleSet::vanilla();
        let index = gamerules::find("minecraft:random_tick_speed").unwrap();
        assert!(matches!(
            rules.assign(index, "7"),
            crate::gamerules::Assignment::Updated(_)
        ));
        let mut entries = match game_rules_tag(&rules, &[]) {
            Tag::Compound(entries) => entries,
            _ => unreachable!("game rules tag is a compound"),
        };
        // 一条坏条目：未知的规则名。
        entries.push(("minecraft:not_a_rule".to_owned(), Tag::Byte(1)));

        let mut restored = GameRuleSet::vanilla();
        apply_game_rules(&mut restored, &Tag::Compound(entries));
        assert_eq!(
            restored,
            GameRuleSet::vanilla(),
            "整份解码失败，全部退回默认值"
        );

        // 类型不符 / 越界 / 非复合标签也一律整份作废。
        for bad in [
            Tag::Compound(vec![(
                "minecraft:random_tick_speed".to_owned(),
                Tag::String("7".to_owned()),
            )]),
            Tag::Compound(vec![(
                "minecraft:random_tick_speed".to_owned(),
                Tag::Int(-1),
            )]),
            Tag::List(Vec::new()),
        ] {
            let mut restored = GameRuleSet::vanilla();
            apply_game_rules(&mut restored, &bad);
            assert_eq!(restored, GameRuleSet::vanilla(), "坏档 {bad:?}");
        }
    }

    #[test]
    fn world_border_round_trips_all_nine_fields() {
        let settings = BorderSettings {
            center_x: 12.5,
            center_z: -8.0,
            damage_per_block: 0.3,
            safe_zone: 4.0,
            warning_blocks: 7,
            warning_time: 42,
            size: 123.0,
            lerp_time: 99,
            lerp_target: 200.0,
        };
        let tag = world_border_tag(&settings);
        assert_eq!(parse_world_border(&tag), Some(settings));
        // 少一个字段就当坏档退回默认。
        let broken = Tag::Compound(vec![("center_x".to_owned(), Tag::Double(0.0))]);
        assert!(parse_world_border(&broken).is_none());
    }

    /// `world_clocks.dat` 把两份时钟的四个字段都存在，重新启动时逐字段套回。
    /// The four fields of both clocks round-trip through `world_clocks.dat`.
    #[test]
    fn world_clocks_round_trip_all_four_fields() {
        let mut global = crate::global::Global::default();
        let overworld = global.clock_named_mut("minecraft:overworld").unwrap();
        overworld.total_ticks = 42_000;
        overworld.partial_tick = 0.25;
        overworld.rate = 2.5;
        overworld.paused = false;
        let end = global.clock_named_mut("minecraft:the_end").unwrap();
        end.total_ticks = 123;
        end.paused = true;
        let tag = world_clocks_tag(&global);
        let parsed = parse_world_clocks(&tag, &global).expect("合法的世界时钟存档");
        assert_eq!(parsed.len(), 2);

        let mut restored = crate::global::Global::default();
        for (name, state) in parsed {
            restored.restore_clock(name, state);
        }
        assert_eq!(restored.clocks(), global.clocks());

        // 官方 `ClockState.CODEC` 的三个可选字段：缺了就补默认值。
        let minimal = Tag::Compound(vec![(
            "minecraft:overworld".to_owned(),
            Tag::Compound(vec![("total_ticks".to_owned(), Tag::Long(7))]),
        )]);
        let parsed = parse_world_clocks(&minimal, &global).expect("只带必填字段也合法");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].1.total_ticks, 7);
        assert_eq!(parsed[0].1.partial_tick, 0.0);
        assert_eq!(parsed[0].1.rate, 1.0);
        assert!(!parsed[0].1.paused);
    }

    /// 官方 `SavedDataStorage` 读坏整份 saved data 就用默认构造；一条坏的时钟
    /// 不能只忽略那一条、把同文件里其它好条目套上去。
    /// A bad entry invalidates the whole file, as official `resultOrPartial`
    /// plus the default constructor do.
    #[test]
    fn a_bad_world_clock_entry_invalidates_the_whole_file() {
        let good = (
            "minecraft:overworld".to_owned(),
            Tag::Compound(vec![("total_ticks".to_owned(), Tag::Long(9))]),
        );
        let bad = [
            // 必填字段缺失 / 类型错。
            Tag::Compound(vec![
                good.clone(),
                (
                    "minecraft:the_end".to_owned(),
                    Tag::Compound(vec![("rate".to_owned(), Tag::Float(1.0))]),
                ),
            ]),
            Tag::Compound(vec![(
                "minecraft:overworld".to_owned(),
                Tag::Compound(vec![("total_ticks".to_owned(), Tag::Int(1))]),
            )]),
            // 未知注册名（官方键 codec 会拒绝）。
            Tag::Compound(vec![
                good.clone(),
                (
                    "minecraft:not_a_clock".to_owned(),
                    Tag::Compound(vec![("total_ticks".to_owned(), Tag::Long(1))]),
                ),
            ]),
            // rate 必须严格大于 0；paused / partial_tick 类型不对也坏档。
            Tag::Compound(vec![(
                "minecraft:overworld".to_owned(),
                Tag::Compound(vec![
                    ("total_ticks".to_owned(), Tag::Long(1)),
                    ("rate".to_owned(), Tag::Float(0.0)),
                ]),
            )]),
            Tag::Compound(vec![(
                "minecraft:overworld".to_owned(),
                Tag::Compound(vec![
                    ("total_ticks".to_owned(), Tag::Long(1)),
                    ("paused".to_owned(), Tag::Int(1)),
                ]),
            )]),
            Tag::Compound(vec![(
                "minecraft:overworld".to_owned(),
                Tag::Compound(vec![
                    ("total_ticks".to_owned(), Tag::Long(1)),
                    ("partial_tick".to_owned(), Tag::Float(f32::NAN)),
                ]),
            )]),
            Tag::List(Vec::new()),
        ];
        for tag in bad {
            assert!(
                parse_world_clocks(&tag, &crate::global::Global::default()).is_none(),
                "坏档 {tag:?}"
            );
        }
    }

    /// `weather.dat` 的五个字段照 `WeatherData.CODEC` 写读；缺一个字段或类型不对时整份按
    /// 默认（不读）。整数和布尔照 `NbtOps` 认任何数值标签。
    ///
    /// `weather.dat`'s five fields round-trip per `WeatherData.CODEC`; a missing or
    /// mistyped field drops the whole file. Ints and booleans take any numeric tag as
    /// `NbtOps` does.
    #[test]
    fn weather_round_trips_and_rejects_partial_files() {
        let weather = crate::world_state::Weather {
            raining: true,
            rain_time: 321,
            thundering: false,
            thunder_time: 45,
            clear_time: 6000,
            rain_level: 0.5,
            ..crate::world_state::Weather::default()
        };
        let tag = weather_tag(&weather);
        let Tag::Compound(entries) = &tag else {
            panic!("weather is a compound");
        };
        let keys: Vec<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "clear_weather_time",
                "rain_time",
                "thunder_time",
                "raining",
                "thundering"
            ]
        );
        let parsed = parse_weather(&tag).expect("五个字段齐全");
        assert_eq!(
            (parsed.clear_time, parsed.rain_time, parsed.thunder_time),
            (6000, 321, 45)
        );
        assert!(parsed.raining && !parsed.thundering);
        assert_eq!(parsed.rain_level, 0.0, "强度不存档");

        let mut partial = entries.clone();
        partial.retain(|(key, _)| key != "thundering");
        assert_eq!(parse_weather(&Tag::Compound(partial)), None);
        let mut mistyped = entries.clone();
        mistyped[0].1 = Tag::String("6000".to_owned());
        assert_eq!(parse_weather(&Tag::Compound(mistyped)), None);
        let numeric = Tag::Compound(vec![
            ("clear_weather_time".to_owned(), Tag::Long(7)),
            ("rain_time".to_owned(), Tag::Short(8)),
            ("thunder_time".to_owned(), Tag::Double(9.9)),
            ("raining".to_owned(), Tag::Int(256)),
            ("thundering".to_owned(), Tag::Int(2)),
        ]);
        let parsed = parse_weather(&numeric).expect("数值标签都认");
        assert_eq!(
            (parsed.clear_time, parsed.rain_time, parsed.thunder_time),
            (7, 8, 9)
        );
        // `byteValue()`：256 截成 0。
        assert!(!parsed.raining && parsed.thundering);
    }

    #[test]
    fn wandering_trader_saved_data_round_trips() {
        use mc_bamboo_blocks::entity::mob::wandering_trader_spawner as spawner;
        let data = spawner::WanderingTraderData::from_tag(12_000, 50);
        let tag = wandering_trader_tag(data);
        assert_eq!(parse_wandering_trader(&tag), data);
        // 缺字段 / 类型坏都按官方 codec 的缺省值。
        assert_eq!(
            parse_wandering_trader(&Tag::Compound(vec![])),
            spawner::WanderingTraderData::default()
        );
        let bad = Tag::Compound(vec![
            ("spawn_delay".to_owned(), Tag::String("oops".to_owned())),
            ("spawn_chance".to_owned(), Tag::Int(75)),
        ]);
        assert_eq!(parse_wandering_trader(&bad).spawn_delay, 24000);
        assert_eq!(parse_wandering_trader(&bad).spawn_chance, 75);
    }

    #[test]
    fn level_runtime_values_round_trip() {
        let mut level = LevelData::default();
        let state = WorldState {
            default_game_mode: mc_bamboo_protocol::packet::play::GameMode::Survival,
            difficulty: Difficulty::Hard,
            difficulty_locked: true,
            spawn: RespawnData::of(DimId::Nether, BlockPos::new(100, 70, -200), 45.0, 20.0),
            ..Default::default()
        };
        sync_level_data(&mut level, &state, 4242, 999);
        assert_eq!(level.spawn.dimension, "minecraft:the_nether");
        assert_eq!(level.game_type, 0);
        assert_eq!(level.time, 4242);
        assert_eq!(level.difficulty.difficulty, "hard");
        assert!(level.difficulty.locked);

        let mut applied = WorldState::default();
        apply_level_data(&mut applied, &level);
        assert_eq!(
            applied.default_game_mode,
            mc_bamboo_protocol::packet::play::GameMode::Survival
        );
        assert_eq!(applied.difficulty, Difficulty::Hard);
        assert!(applied.difficulty_locked);
        assert_eq!(applied.spawn.pos, BlockPos::new(100, 70, -200));
        assert_eq!(applied.spawn.dim, DimId::Nether);
    }

    /// 出生点的维度照 `Identifier.parse` 读（可以不带命名空间）；不认识的维度按主世界，
    /// 和官方 `findRespawnDimension` 找不到维度时一样。
    #[test]
    fn spawn_dimension_parses_like_an_identifier() {
        for (key, dim) in [
            ("minecraft:the_end", DimId::End),
            ("the_nether", DimId::Nether),
            ("minecraft:overworld", DimId::Overworld),
            ("bamboo:moon", DimId::Overworld),
        ] {
            let mut level = LevelData::default();
            level.spawn.dimension = key.to_owned();
            let mut applied = WorldState::default();
            apply_level_data(&mut applied, &level);
            assert_eq!(applied.spawn.dim, dim, "{key}");
        }
    }

    /// `setTagData` 的字段：有运行时状态的写运行时的真值，没有的（`LevelSettings` /
    /// `PrimaryLevelData.parse` 读进来就不再变的）保留读入的值；品牌和版本历史照官方追加。
    ///
    /// `setTagData` fields: those with runtime state take the runtime value, the rest
    /// (read by `LevelSettings` / `PrimaryLevelData.parse` and never changed) keep the
    /// loaded value; brands and version history append as vanilla does.
    #[test]
    fn level_dat_fields_come_from_runtime_state_or_stay_as_loaded() {
        use mc_bamboo_storage::level_dat::{DataPacks, LEVEL_FORMAT_VERSION, OVERWORLD};

        let mut level = LevelData {
            level_name: "stale name".to_owned(),
            server_brands: vec!["modded".to_owned()],
            was_modded: true,
            removed_features: vec!["minecraft:trade_rebalance".to_owned()],
            version_history: vec![100, 200],
            data_version: 1,
            game_type: 3,
            allow_commands: true,
            initialized: false,
            data_packs: Some(DataPacks {
                enabled: vec!["bamboo:pack".to_owned()],
                disabled: Vec::new(),
            }),
            enabled_features: vec!["bamboo:feature".to_owned()],
            singleplayer_uuid: Some([1, 2, 3, 4]),
            spawn: mc_bamboo_storage::level_dat::SpawnData {
                dimension: "minecraft:the_end".to_owned(),
                ..Default::default()
            },
            difficulty: mc_bamboo_storage::level_dat::DifficultySettings {
                difficulty: "peaceful".to_owned(),
                hardcore: true,
                locked: false,
            },
            ..Default::default()
        };
        let state = WorldState::default();
        let loaded = level.clone();
        sync_level_data(&mut level, &state, 77, 888);

        assert_eq!(level.game_type, 1, "GameType 来自运行时默认游戏模式");
        assert_eq!(level.spawn.dimension, OVERWORLD);
        assert_eq!(level.difficulty.difficulty, "easy", "难度来自运行态");
        assert!(!level.difficulty.hardcore, "hardcore 来自运行时状态");
        assert_eq!(level.time, 77);
        assert_eq!(level.last_played, 888);
        assert!(level.initialized);
        assert_eq!(level.data_version, mc_bamboo_data::version::DATA_VERSION);
        assert_eq!(level.format_version, LEVEL_FORMAT_VERSION);
        assert_eq!(level.level_name, loaded.level_name, "LevelName 保留");
        assert!(level.allow_commands, "allowCommands 保留");
        assert!(level.was_modded, "wasModded |= false");
        assert_eq!(level.removed_features, loaded.removed_features);
        assert_eq!(level.data_packs, loaded.data_packs);
        assert_eq!(level.enabled_features, loaded.enabled_features);
        assert_eq!(level.singleplayer_uuid, loaded.singleplayer_uuid);
        assert_eq!(
            level.server_brands,
            vec!["modded".to_owned(), "vanilla".to_owned()]
        );
        assert_eq!(
            level.version_history,
            vec![100, 200, mc_bamboo_data::version::DATA_VERSION]
        );
        // 再存一次不重复追加。
        // A second save appends nothing more.
        sync_level_data(&mut level, &state, 78, 889);
        assert_eq!(level.server_brands.len(), 2);
        assert_eq!(level.version_history.len(), 3);
    }

    /// 两个岛的袭击汇总成一份 raids.dat：每场袭击的 id 原样保留（袭击者的
    /// `RaidId` 指着它），`next_id` 是共用计数器的当前值，tick 取最大值；读回后
    /// 字段完整（运行时字段按官方清空）。
    ///
    /// Two islands roll up into one raids.dat: every raid keeps its id (raiders'
    /// `RaidId` point at it), `next_id` is the shared counter's value and tick is
    /// the maximum; the fields survive the round trip.
    #[test]
    fn raids_tag_rolls_up_islands_keeping_every_raid_id() {
        use mc_bamboo_blocks::entity::raid::{Raid, RaidIds, RaidStatus};
        let mut home = Raids::new();
        home.next_id = RaidIds::starting_at(9);
        home.tick = 120;
        let mut ongoing = Raid::new(BlockPos::new(0, 64, 0), 2);
        ongoing.started = true;
        ongoing.raid_omen_level = 3;
        home.raids.insert(4, ongoing.clone());
        let mut victory = Raid::new(BlockPos::new(1000, 70, 0), 3);
        victory.status = RaidStatus::Victory;
        home.raids.insert(7, victory.clone());

        // 拆出去的岛带走中心在它那边的袭击，之后又自己开了一场。
        // The island split off takes the raid centred on its side, then starts one.
        let mut away = home.split_off(|center| center.x >= 500);
        away.tick = 300;
        let fresh = away.unique_id();
        assert_eq!(fresh, 10, "官方 `++nextId`");
        away.raids
            .insert(fresh, Raid::new(BlockPos::new(2000, 64, 0), 2));

        let tag = raids_tag(&[(0, home), (1, away)]);
        let decoded = Raids::from_tag(&tag);
        assert_eq!(decoded.next_id.get(), 10, "共用计数器的当前值");
        assert_eq!(decoded.tick, 300);
        let ids: Vec<i32> = decoded.raids.keys().copied().collect();
        assert_eq!(ids, [4, 7, 10], "每场袭击还在自己的 id 下");
        assert_eq!(decoded.raids[&4].center, ongoing.center);
        assert_eq!(decoded.raids[&4].raid_omen_level, 3);
        assert_eq!(decoded.raids[&7].status, RaidStatus::Victory);
        assert_eq!(decoded.raids[&7].center, BlockPos::new(1000, 70, 0));
        assert_eq!(decoded.raids[&10].center, BlockPos::new(2000, 64, 0));
        assert!(decoded.raids[&4].raiders.is_empty(), "运行时名册不存档");
    }

    /// 没有岛时仍写出合法的空 raids.dat，字段形状照官方。
    #[test]
    fn raids_tag_without_islands_is_a_valid_empty_table() {
        assert_eq!(raids_tag(&[]), Raids::new().to_tag());
    }
}
