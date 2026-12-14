//! `mc-bamboo-vanilla saved-data <java 路径>`：把 Bamboo 编码器写出的
//! `game_rules.dat` / `world_border.dat` / `world_clocks.dat` / `raids.dat` /
//! `world_gen_settings.dat` / `wandering_trader.dat` / `weather.dat` 交给官方 `GameRuleMap.CODEC` /
//! `WorldBorder.Settings.CODEC` / `PackedClockStates.CODEC` / `Raids.CODEC` /
//! `WorldGenSettings.CODEC` / `WanderingTraderData.CODEC` 解码，逐项核对；超平坦和三种噪声世界的
//! `world_gen_settings.dat` 都复核，再故意写坏一个键、一个噪声生成器类型和
//! `raids.dat` 的一条状态名，确认官方 codec 会报错。
//!
//! Compare Bamboo's `game_rules.dat` / `world_border.dat` / `world_clocks.dat` /
//! `raids.dat` / `world_gen_settings.dat` / `wandering_trader.dat` / `weather.dat` against the official
//! codecs: decode them and check the values. Both the flat and the three noise
//! `world_gen_settings.dat` shapes are validated; then deliberately break one
//! key, one noise generator type and one raid status to confirm rejection.

use std::{
    fs,
    path::{Path, PathBuf},
};

use mc_bamboo_game::world_options::{LevelType, WorldGenConfig};
use mc_bamboo_nbt::Tag;
use mc_bamboo_storage::world_dir::{WorldDir, read_saved_data_at, write_saved_data_at};
use serde::Deserialize;
use serde_json::{Value, json};

const SOURCE: &str = "tools/mc-bamboo-vanilla/java/SavedDataOracle.java";

#[derive(Debug, Deserialize)]
struct Report {
    game_rules: Vec<RuleEntry>,
    world_border: BorderReport,
    world_clocks: Vec<ClockEntry>,
    raids: RaidReport,
    world_gen_settings: GenReport,
    noise_generators: Vec<NoiseGenReport>,
    wandering_trader: TraderReport,
    weather: WeatherReport,
}

/// 官方 `WeatherData.CODEC` 解出的五个字段。
///
/// The five fields decoded by the official `WeatherData.CODEC`.
#[derive(Debug, Deserialize, PartialEq)]
struct WeatherReport {
    clear_weather_time: i32,
    rain_time: i32,
    thunder_time: i32,
    raining: bool,
    thundering: bool,
}

/// 官方 `TimerQueue.CODEC` 重新编码后报告的事件列表。
///
/// The event list reported after the official `TimerQueue.CODEC` re-encodes it.
#[derive(Debug, Deserialize)]
struct ScheduledReport {
    events: Vec<ScheduledEvent>,
}

/// 一条计划事件：`callback` 的 type / id 和事件本身的字段。
///
/// One scheduled event: the callback's type/id plus the event's own fields.
#[derive(Debug, Deserialize)]
struct ScheduledEvent {
    trigger_time: i64,
    id: String,
    #[serde(rename = "type")]
    kind: String,
    callback_id: String,
}

/// 官方 `WanderingTraderData.CODEC` 解出的两个字段。
/// The two fields decoded by the official `WanderingTraderData.CODEC`.
#[derive(Debug, Deserialize)]
struct TraderReport {
    spawn_delay: i32,
    spawn_chance: i32,
}

#[derive(Debug, Deserialize)]
struct RaidReport {
    next_id: i32,
    tick: i32,
    entries: Vec<RaidEntry>,
}

#[derive(Debug, Deserialize)]
struct RaidEntry {
    id: i32,
    started: bool,
    active: bool,
    ticks_active: i64,
    raid_omen_level: i32,
    groups_spawned: i32,
    cooldown_ticks: i32,
    post_raid_ticks: i32,
    total_health: f32,
    group_count: i32,
    status: String,
    center: [i32; 3],
    heroes: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct GenReport {
    layers: Vec<GenLayer>,
    biome: String,
}

/// 官方 `WorldGenSettings.CODEC` 解出的 Bamboo 世界生成设置：主世界生成器的形状和全部
/// `LevelStem`。
/// A Bamboo world-gen settings file as the official codec decodes it: the
/// overworld generator's shape and every `LevelStem`.
#[derive(Debug, Deserialize)]
struct NoiseGenReport {
    generator: String,
    settings: String,
    biome_source: String,
    preset: String,
    seed: i64,
    generate_structures: bool,
    bonus_chest: bool,
    stems: Vec<StemReport>,
}

/// 一个 `LevelStem`：键、维度类型、生成器类型、噪声设置、群系源（多噪声带预设）。
/// One `LevelStem`: key, dimension type, generator type, noise settings and
/// biome source (multi-noise with its preset).
#[derive(Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
struct StemReport {
    key: String,
    #[serde(rename = "type")]
    kind: String,
    generator: String,
    settings: String,
    biome_source: String,
}

#[derive(Debug, Deserialize)]
struct GenLayer {
    block: String,
    height: i32,
}

#[derive(Debug, Deserialize)]
struct RuleEntry {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    value: Value,
}

#[derive(Debug, Deserialize)]
struct BorderReport {
    center_x: f64,
    center_z: f64,
    damage_per_block: f64,
    safe_zone: f64,
    warning_blocks: i32,
    warning_time: i32,
    size: f64,
    lerp_time: i64,
    lerp_target: f64,
}

/// 官方 `ClockState.CODEC` 解出的一项世界时钟。
/// One world clock decoded by the official `ClockState.CODEC`.
#[derive(Debug, Deserialize)]
struct ClockEntry {
    name: String,
    total_ticks: i64,
    partial_tick: f32,
    rate: f32,
    paused: bool,
}

// 每个存档文件都是独立的命令行参数，逐个列名比打包成结构体更直白。
// Each saved-data file is its own command-line argument; naming them one by one
// reads clearer than bundling them into a struct.
#[allow(clippy::too_many_arguments)]
fn decode(
    java: &str,
    game_rules: &Path,
    world_border: &Path,
    world_clocks: &Path,
    raids: &Path,
    world_gen_settings: &Path,
    wandering_trader: &Path,
    weather: &Path,
    noise_files: &[&Path],
) -> Result<Report, String> {
    let mut command = crate::official_program(java, SOURCE)?;
    command
        .arg(game_rules)
        .arg(world_border)
        .arg(world_clocks)
        .arg(raids)
        .arg(world_gen_settings)
        .arg(wandering_trader)
        .arg(weather);
    for path in noise_files {
        command.arg(path);
    }
    let output = command
        .output()
        .map_err(|error| format!("cannot run java: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "official codec rejected the files: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|error| format!("official oracle stdout is not UTF-8: {error}"))?;
    serde_json::from_str(&text).map_err(|error| format!("bad oracle JSON {text:?}: {error}"))
}

/// 官方 codec 解出的三个 `LevelStem` 要和 Bamboo 写的逐项一样：主世界照这一局的世界类型，
/// 下界、末地照官方世界预设。
///
/// The three stems the official codec decodes must match what Bamboo wrote:
/// the overworld per the level type, the nether and end per the vanilla presets.
fn check_stems(
    config: &WorldGenConfig,
    settings: &str,
    got: &NoiseGenReport,
) -> Result<(), String> {
    let overworld = if config.level_type.is_flat() {
        if got.generator != "minecraft:flat" {
            return Err(format!("flat generator shape differs: {got:?}"));
        }
        StemReport {
            key: "minecraft:overworld".to_owned(),
            kind: "minecraft:overworld".to_owned(),
            generator: "minecraft:flat".to_owned(),
            settings: String::new(),
            biome_source: String::new(),
        }
    } else {
        if got.generator != "minecraft:noise"
            || got.settings != *settings
            || got.biome_source != "minecraft:multi_noise"
            || got.preset != "minecraft:overworld"
        {
            return Err(format!("noise generator shape differs: {got:?}"));
        }
        StemReport {
            key: "minecraft:overworld".to_owned(),
            kind: "minecraft:overworld".to_owned(),
            generator: "minecraft:noise".to_owned(),
            settings: (*settings).to_owned(),
            biome_source: "minecraft:multi_noise/minecraft:overworld".to_owned(),
        }
    };
    // 三个维度的 `LevelStem` 都在、形状照官方世界预设（官方的维度表是 `HashMap`，先后不定，
    // 排序后比）。
    // All three stems are present and shaped like the vanilla world presets
    // (vanilla's map is a `HashMap` with no fixed order, so compare sorted).
    let mut want = vec![
        overworld,
        StemReport {
            key: "minecraft:the_nether".to_owned(),
            kind: "minecraft:the_nether".to_owned(),
            generator: "minecraft:noise".to_owned(),
            settings: "minecraft:nether".to_owned(),
            biome_source: "minecraft:multi_noise/minecraft:nether".to_owned(),
        },
        StemReport {
            key: "minecraft:the_end".to_owned(),
            kind: "minecraft:the_end".to_owned(),
            generator: "minecraft:noise".to_owned(),
            settings: "minecraft:end".to_owned(),
            biome_source: "minecraft:the_end".to_owned(),
        },
    ];
    want.sort();
    let mut stems: Vec<&StemReport> = got.stems.iter().collect();
    stems.sort();
    if stems != want.iter().collect::<Vec<_>>() {
        return Err(format!(
            "level stems differ for {settings:?}: official {stems:?}, expected {want:?}"
        ));
    }
    Ok(())
}

fn check_rule(report: &Report, name: &str, kind: &str, value: &Value) -> Result<(), String> {
    let entry = report
        .game_rules
        .iter()
        .find(|r| r.name == name)
        .ok_or_else(|| format!("official codec did not decode {name}"))?;
    if entry.kind != kind || entry.value != *value {
        return Err(format!(
            "{name}: expected {kind} {value}, got {} {}",
            entry.kind, entry.value
        ));
    }
    Ok(())
}

/// 让官方 `TimerQueue.CODEC` 解码 Bamboo 写出的 scheduled_events.dat，并让官方
/// 编码写出一份给 Bamboo 读；返回官方报告的 Bamboo 文件里的事件。
///
/// Have the official `TimerQueue.CODEC` decode Bamboo's scheduled_events.dat and
/// encode an official one for Bamboo to read; return the reported Bamboo events.
fn decode_scheduled(
    java: &str,
    bamboo_path: &Path,
    official_path: &Path,
) -> Result<ScheduledReport, String> {
    let output = crate::official_program(java, SOURCE)?
        .arg("scheduled")
        .arg(bamboo_path)
        .arg(official_path)
        .output()
        .map_err(|error| format!("cannot run java: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "official TimerQueue.CODEC rejected scheduled_events.dat: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|error| format!("official oracle stdout is not UTF-8: {error}"))?;
    serde_json::from_str(&text).map_err(|error| format!("bad oracle JSON {text:?}: {error}"))
}

/// 官方 `TicketStorage.CODEC` 对 Bamboo 的 `chunk_tickets.dat` 的报告。
///
/// The official `TicketStorage.CODEC` report on Bamboo's `chunk_tickets.dat`.
#[derive(Debug, Deserialize)]
struct TicketReport {
    tickets: Vec<String>,
    forced: Vec<String>,
    empty: String,
}

/// `chunk_tickets.dat` 双向对拍：官方解码 Bamboo 写出的强制票（每张票的区块、等级、类型和
/// `getForceLoadedChunks` 都要对上），Bamboo 读回官方 `updateChunkForced` 写出的文件；空表两边都是
/// `{}`。另比混合票表的列表顺序、关服停用和重新激活。
///
/// Bidirectional chunk_tickets.dat check: the official codec decodes Bamboo's forced
/// tickets (each ticket's chunk, level and type plus `getForceLoadedChunks` must match),
/// and Bamboo reads back the file official `updateChunkForced` wrote; both sides write `{}`
/// when empty. Mixed ticket lists also check order, shutdown and reactivation.
fn check_chunk_tickets(java: &str, dir: &Path) -> Result<(), String> {
    let forced = [(0, 0), (1, 0), (-1, -1), (31, -7), (-100_000, 250_000)];
    let bamboo_path = dir.join("chunk_tickets.dat");
    let official_path = dir.join("official_chunk_tickets.dat");
    write_saved_data_at(&bamboo_path, &mc_bamboo_game::chunk_tickets_sample(&forced))
        .map_err(|error| format!("cannot write chunk_tickets.dat: {error}"))?;
    let output = crate::official_program(java, SOURCE)?
        .arg("tickets")
        .arg(&bamboo_path)
        .arg(&official_path)
        .output()
        .map_err(|error| format!("cannot run java: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "official TicketStorage.CODEC rejected chunk_tickets.dat: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|error| format!("official oracle stdout is not UTF-8: {error}"))?;
    let report: TicketReport = serde_json::from_str(&text)
        .map_err(|error| format!("bad oracle JSON {text:?}: {error}"))?;
    let mut expected_tickets: Vec<String> = forced
        .iter()
        .map(|(x, z)| format!("{x},{z},31,minecraft:forced"))
        .collect();
    expected_tickets.sort();
    let mut expected_forced: Vec<String> = forced.iter().map(|(x, z)| format!("{x},{z}")).collect();
    expected_forced.sort();
    if report.tickets != expected_tickets || report.forced != expected_forced {
        return Err(format!(
            "official decoded chunk_tickets.dat differs: {:?} / {:?}, expected {expected_tickets:?} / {expected_forced:?}",
            report.tickets, report.forced
        ));
    }
    // 空的 `TicketStorage` 官方写 `{}`（`tickets` 键省略），Bamboo 也是。
    // An empty `TicketStorage` is `{}` in vanilla (no `tickets` key), and in Bamboo too.
    if report.empty != "{}"
        || mc_bamboo_game::chunk_tickets_sample(&[]) != Tag::Compound(Vec::new())
    {
        return Err(format!(
            "empty chunk_tickets.dat differs: official {}",
            report.empty
        ));
    }
    // Bamboo 读回官方写出的强制区块：（0,0）（5,-9）（-123456,654321），（-1,0）又撤掉了。
    // Bamboo reads back the official forced chunks: (0,0) (5,-9) (-123456,654321); (-1,0)
    // was removed again.
    let official = read_saved_data_at(&official_path)
        .ok_or("official chunk_tickets.dat missing or unreadable")?;
    let mut restored = mc_bamboo_game::chunk_tickets_forced(&official);
    restored.sort_unstable();
    let mut wanted = vec![(0, 0), (5, -9), (-123_456, 654_321)];
    wanted.sort_unstable();
    if restored != wanted {
        return Err(format!(
            "Bamboo restored {restored:?} from the official chunk_tickets.dat, expected {wanted:?}"
        ));
    }
    // 再按 Bamboo 写回：和官方文件按集合相等（列表顺序不比）。
    // Written back by Bamboo, it equals the official file as a set (list order aside).
    let again = mc_bamboo_game::chunk_tickets_sample(&restored);
    let tickets = |tag: &Tag| -> Vec<String> {
        let list = match tag {
            Tag::Compound(entries) => entries
                .iter()
                .find(|(key, _)| key == "tickets")
                .map(|(_, value)| value),
            _ => None,
        };
        let mut out: Vec<String> = match list {
            Some(Tag::List(items)) => items.iter().map(|item| format!("{item:?}")).collect(),
            _ => Vec::new(),
        };
        out.sort();
        out
    };
    if tickets(&again) != tickets(&official) {
        return Err(format!(
            "Bamboo's chunk_tickets.dat write-back differs from the official one: {again:?} vs {official:?}"
        ));
    }
    use mc_bamboo_core::ChunkPos;
    use mc_bamboo_world::ticket::{TicketTable, TicketType};
    let mut table = TicketTable::new();
    for i in 0..44 {
        table.set_forced(ChunkPos::new(i * 17, -i), true);
    }
    for i in 1..35 {
        table.set_forced(ChunkPos::new(i * 17, -i), false);
    }
    table.add(TicketType::EnderPearl, ChunkPos::new(-5, 1), 31);
    for i in 0..18 {
        table.add(TicketType::Portal, ChunkPos::new(-i, i * 7), 30);
    }
    for _ in 0..17 {
        table.tick_idle();
    }
    table.add(TicketType::Portal, ChunkPos::new(0, 0), 31);
    let active = mc_bamboo_game::chunk_ticket_snapshot(&table, false);
    for (suffix, actual) in [
        ("active", active.clone()),
        (
            "closing",
            mc_bamboo_game::chunk_ticket_snapshot(&table, true),
        ),
        ("reload", mc_bamboo_game::chunk_ticket_reload(&active)),
    ] {
        let expected = read_saved_data_at(&official_path.with_extension(suffix))
            .ok_or_else(|| format!("missing {suffix} ticket file"))?;
        if !nbt_semantic_eq(&expected, &actual) {
            return Err(format!(
                "{suffix} ticket list differs: {actual:?} vs {expected:?}"
            ));
        }
    }
    Ok(())
}

/// NBT 复合标签是无序 map：按键比较值，忽略键的物理顺序。存档格式对拍要按语义比，
/// 不能直接用 `Tag` 的 `PartialEq`（它把 Compound 当有序序列）；官方 `CompoundTag`
/// 的键顺序由内部 map 的迭代决定，逐字节追它没有意义。
///
/// NBT compounds are unordered maps: compare values by key and ignore physical
/// key order. The saved-data check is semantic, not `Tag`'s `PartialEq` (which
/// treats a Compound as an ordered sequence); the official `CompoundTag` orders
/// keys by its internal map iteration, so byte-exact key order is meaningless.
fn nbt_semantic_eq(a: &Tag, b: &Tag) -> bool {
    match (a, b) {
        (Tag::Compound(a), Tag::Compound(b)) => {
            a.len() == b.len()
                && a.iter().all(|(key, value)| {
                    b.iter()
                        .find(|(other, _)| other == key)
                        .is_some_and(|(_, other)| nbt_semantic_eq(value, other))
                })
        }
        (Tag::List(a), Tag::List(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| nbt_semantic_eq(x, y))
        }
        _ => a == b,
    }
}

/// scheduled_events.dat 双向对拍：官方解码 Bamboo 写出的文件、Bamboo 读回官方
/// 写出的文件，逐字段核对。
///
/// Bidirectional scheduled_events.dat check: the official codec decodes Bamboo's
/// file and Bamboo reads back the official one, compared field by field.
fn check_scheduled_events(java: &str, dir: &Path) -> Result<(), String> {
    let bamboo_path = dir.join("scheduled_events.dat");
    let official_path = dir.join("official_scheduled_events.dat");
    let sample = mc_bamboo_game::scheduled_events_sample();
    write_saved_data_at(&bamboo_path, &sample)
        .map_err(|error| format!("cannot write scheduled_events.dat: {error}"))?;

    let report = decode_scheduled(java, &bamboo_path, &official_path)?;
    // 官方按（触发时间，序号）排好序；callback.type 的序列化名要和 Bamboo 写出的一致。
    // The official codec sorts by (trigger time, sequence); the callback type name
    // must match what Bamboo wrote.
    let expected = [
        (10_i64, "#pack:tick", "minecraft:function_tag", "pack:tick"),
        (20, "pack:first", "minecraft:function", "pack:first"),
        (20, "pack:second", "minecraft:function", "pack:second"),
        (30, "pack:late", "minecraft:function", "pack:late"),
    ];
    if report.events.len() != expected.len() {
        return Err(format!(
            "official decoded {} scheduled events, expected {}",
            report.events.len(),
            expected.len()
        ));
    }
    for (got, (time, id, kind, callback_id)) in report.events.iter().zip(expected) {
        if got.trigger_time != time
            || got.id.as_str() != id
            || got.kind.as_str() != kind
            || got.callback_id.as_str() != callback_id
        {
            return Err(format!(
                "official decoded scheduled event differs: {got:?}, expected ({time}, {id}, {kind}, {callback_id})"
            ));
        }
    }

    // Bamboo 读回官方写出的文件、再写回，内容必须逐字段一致（键顺序无关）。
    // Bamboo reads the official file back and re-encodes it; contents must match
    // field by field, ignoring key order.
    let official = read_saved_data_at(&official_path)
        .ok_or("official scheduled_events.dat missing or unreadable")?;
    let round_trip = mc_bamboo_game::scheduled_events_round_trip(&official);
    if !nbt_semantic_eq(&round_trip, &official) {
        return Err(format!(
            "official -> Bamboo scheduled_events.dat round-trip differs: {official:?} vs {round_trip:?}"
        ));
    }
    Ok(())
}

/// scoreboard.dat 双向对拍：官方解码 Bamboo 写出的文件再编码，必须和原文件一样（字段名、
/// 缺省值省略都对上）；Bamboo 读回官方拼的非缺省计分板再写回，也必须一样。
///
/// Bidirectional scoreboard.dat check: the official codec decodes Bamboo's file and
/// re-encodes it, which must equal the original (field names and default omission agree);
/// Bamboo reads back an official board full of non-default values and writes it again,
/// which must also be equal.
fn check_scoreboard(java: &str, dir: &Path) -> Result<(), String> {
    check_two_way(
        java,
        dir,
        "scoreboard",
        &mc_bamboo_game::scoreboard_sample(),
        mc_bamboo_game::scoreboard_round_trip,
    )
}

/// custom_boss_events.dat 双向对拍，做法同 [`check_scoreboard`]。
///
/// Bidirectional custom_boss_events.dat check, the same way as [`check_scoreboard`].
fn check_boss_events(java: &str, dir: &Path) -> Result<(), String> {
    check_two_way(
        java,
        dir,
        "custom_boss_events",
        &mc_bamboo_game::boss_bars_sample(),
        mc_bamboo_game::boss_bars_round_trip,
    )
}

/// weather.dat 双向对拍，做法同 [`check_scoreboard`]。
///
/// Bidirectional weather.dat check, the same way as [`check_scoreboard`].
fn check_weather(java: &str, dir: &Path) -> Result<(), String> {
    check_two_way(
        java,
        dir,
        "weather",
        &mc_bamboo_game::weather_sample(),
        mc_bamboo_game::weather_round_trip,
    )
}

/// random_sequences.dat 双向对拍，做法同 [`check_scoreboard`]；另外两边都从读回的序列里按名字
/// 各取一个 `nextLong`（存过的接着取，没存过的按读回的默认参数新建），必须一样。
///
/// Bidirectional random_sequences.dat check, the same way as [`check_scoreboard`]; both sides
/// also draw one `nextLong` per name from the loaded sequences (saved ones continue, missing
/// ones are created from the loaded defaults), which must match.
fn check_random_sequences(java: &str, dir: &Path) -> Result<(), String> {
    const SEED: i64 = -4_172_144_997_891_168_315;
    const NAMES: [&str; 4] = [
        "minecraft:dice",
        "minecraft:coins",
        "pack:cards",
        "minecraft:fresh",
    ];
    let sample = mc_bamboo_game::random_sequences_sample(SEED);
    let bamboo_path = dir.join("random_sequences.dat");
    let again_path = dir.join("random_sequences_again.dat");
    let official_path = dir.join("official_random_sequences.dat");
    let draws_path = dir.join("random_sequences_draws.txt");
    write_saved_data_at(&bamboo_path, &sample)
        .map_err(|error| format!("cannot write random_sequences.dat: {error}"))?;
    let output = crate::official_program(java, SOURCE)?
        .arg("random_sequences")
        .arg(&bamboo_path)
        .arg(&again_path)
        .arg(&official_path)
        .arg(&draws_path)
        .arg(SEED.to_string())
        .args(NAMES)
        .output()
        .map_err(|error| format!("cannot run java: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "official codec rejected random_sequences.dat: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let again = read_saved_data_at(&again_path)
        .ok_or("official re-encoded random_sequences.dat missing")?;
    if !nbt_semantic_eq(&again, &sample) {
        return Err(format!(
            "official re-encoding of Bamboo's random_sequences.dat differs: {sample:?} vs {again:?}"
        ));
    }
    let official_draws: Vec<i64> = fs::read_to_string(&draws_path)
        .map_err(|error| format!("cannot read official draws: {error}"))?
        .lines()
        .map(|line| {
            line.parse::<i64>()
                .map_err(|error| format!("bad draw {line}: {error}"))
        })
        .collect::<Result<_, _>>()?;
    let ours = mc_bamboo_game::random_sequences_draws(&sample, SEED, &NAMES);
    if ours != official_draws {
        return Err(format!(
            "draws after loading random_sequences.dat differ: official {official_draws:?}, Bamboo {ours:?}"
        ));
    }
    let official = read_saved_data_at(&official_path)
        .ok_or("official random_sequences.dat missing or unreadable")?;
    let back = mc_bamboo_game::random_sequences_round_trip(&official);
    if !nbt_semantic_eq(&back, &official) {
        return Err(format!(
            "official -> Bamboo random_sequences.dat round-trip differs: {official:?} vs {back:?}"
        ));
    }
    Ok(())
}

/// 官方解码 Bamboo 写的 `<name>.dat` 再编码，必须和原文件一样；Bamboo 读回官方写的那份再写回，
/// 也必须一样。
///
/// The official codec decodes Bamboo's `<name>.dat` and re-encodes it, which must equal the
/// original; Bamboo reads back the official file and writes it again, which must also equal.
fn check_two_way(
    java: &str,
    dir: &Path,
    name: &str,
    sample: &mc_bamboo_nbt::Tag,
    round_trip: fn(&mc_bamboo_nbt::Tag) -> mc_bamboo_nbt::Tag,
) -> Result<(), String> {
    let bamboo_path = dir.join(format!("{name}.dat"));
    let again_path = dir.join(format!("{name}_again.dat"));
    let official_path = dir.join(format!("official_{name}.dat"));
    write_saved_data_at(&bamboo_path, sample)
        .map_err(|error| format!("cannot write {name}.dat: {error}"))?;
    let output = crate::official_program(java, SOURCE)?
        .arg(name)
        .arg(&bamboo_path)
        .arg(&again_path)
        .arg(&official_path)
        .output()
        .map_err(|error| format!("cannot run java: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "official codec rejected {name}.dat: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let again = read_saved_data_at(&again_path)
        .ok_or_else(|| format!("official re-encoded {name}.dat missing"))?;
    if !nbt_semantic_eq(&again, sample) {
        return Err(format!(
            "official re-encoding of Bamboo's {name}.dat differs: {sample:?} vs {again:?}"
        ));
    }
    let official = read_saved_data_at(&official_path)
        .ok_or_else(|| format!("official {name}.dat missing or unreadable"))?;
    let back = round_trip(&official);
    if !nbt_semantic_eq(&back, &official) {
        return Err(format!(
            "official -> Bamboo {name}.dat round-trip differs: {official:?} vs {back:?}"
        ));
    }
    Ok(())
}

pub fn run(java: &str) -> Result<(), String> {
    let (game_rules_tag, world_border_tag, world_clocks_tag) = mc_bamboo_game::saved_data_samples();
    use mc_bamboo_blocks::entity::mob::wandering_trader_spawner as wt_spawner;
    let wandering_trader_tag = mc_bamboo_game::save_data::wandering_trader_tag(
        wt_spawner::WanderingTraderData::from_tag(12_000, 50),
    );
    let dir = crate::workspace_root().join("target/vanilla/saved-data-check");
    let _ = fs::remove_dir_all(&dir);
    let world = WorldDir::new(&dir);
    world
        .create_layout()
        .map_err(|error| format!("cannot create check dir: {error}"))?;
    let game_rules_path = world.saved_data("minecraft:game_rules");
    let world_border_path = world.world_border_dat(mc_bamboo_core::DimId::Overworld);
    let world_clocks_path = world.saved_data("minecraft:world_clocks");
    let raids_path = world.raids_dat(mc_bamboo_core::DimId::Overworld);
    let world_gen_path = world.saved_data("minecraft:world_gen_settings");
    let wandering_trader_path = world.saved_data("minecraft:wandering_trader");
    let weather_path = world.saved_data("minecraft:weather");
    write_saved_data_at(&weather_path, &mc_bamboo_game::rain_sample())
        .map_err(|error| format!("cannot write weather.dat: {error}"))?;
    write_saved_data_at(&game_rules_path, &game_rules_tag)
        .map_err(|error| format!("cannot write game_rules.dat: {error}"))?;
    write_saved_data_at(&world_border_path, &world_border_tag)
        .map_err(|error| format!("cannot write world_border.dat: {error}"))?;
    write_saved_data_at(&world_clocks_path, &world_clocks_tag)
        .map_err(|error| format!("cannot write world_clocks.dat: {error}"))?;
    let raids_tag = mc_bamboo_game::raids_sample();
    write_saved_data_at(&raids_path, &raids_tag)
        .map_err(|error| format!("cannot write raids.dat: {error}"))?;
    let world_gen_tag = mc_bamboo_nbt::parse_snbt(mc_bamboo_data::saved_world::WORLD_GEN_SETTINGS)
        .map_err(|error| format!("cannot parse generated world_gen_settings SNBT: {error}"))?;
    write_saved_data_at(&world_gen_path, &world_gen_tag)
        .map_err(|error| format!("cannot write world_gen_settings.dat: {error}"))?;
    write_saved_data_at(&wandering_trader_path, &wandering_trader_tag)
        .map_err(|error| format!("cannot write wandering_trader.dat: {error}"))?;

    // 三种噪声世界各写一份 world_gen_settings.dat，交给官方 WorldGenSettings.CODEC 复核形状。
    // Write one world_gen_settings.dat per noise world for the official codec to validate.
    let noise_cases: Vec<(WorldGenConfig, &str)> = vec![
        (
            WorldGenConfig {
                seed: 12345,
                level_type: LevelType::Normal,
                generate_structures: true,
                ..WorldGenConfig::default()
            },
            "minecraft:overworld",
        ),
        (
            WorldGenConfig {
                seed: -7,
                level_type: LevelType::LargeBiomes,
                generate_structures: true,
                ..WorldGenConfig::default()
            },
            "minecraft:large_biomes",
        ),
        (
            WorldGenConfig {
                seed: 99,
                level_type: LevelType::Amplified,
                generate_structures: false,
                ..WorldGenConfig::default()
            },
            "minecraft:amplified",
        ),
    ];
    // 超平坦也要写全三个 LevelStem：Bamboo 自己编的一份也交给官方 codec。
    // Superflat writes all three stems too: Bamboo's own encoding goes to the codec.
    let mut noise_cases = noise_cases;
    noise_cases.push((
        WorldGenConfig {
            seed: 5,
            level_type: LevelType::Flat,
            generate_structures: true,
            ..WorldGenConfig::default()
        },
        "",
    ));
    let mut noise_paths: Vec<PathBuf> = Vec::with_capacity(noise_cases.len());
    for (index, (config, _)) in noise_cases.iter().enumerate() {
        let path = dir.join(format!("noise_world_gen_settings_{index}.dat"));
        let tag = mc_bamboo_game::world_gen_settings_sample(config);
        write_saved_data_at(&path, &tag)
            .map_err(|error| format!("cannot write noise world_gen_settings.dat: {error}"))?;
        noise_paths.push(path);
    }
    let noise_refs: Vec<&Path> = noise_paths.iter().map(PathBuf::as_path).collect();

    // 1. 官方 codec 能解码 Bamboo 写出的文件，且值一致。
    // The official codecs decode Bamboo's files and the values match.
    let report = decode(
        java,
        &game_rules_path,
        &world_border_path,
        &world_clocks_path,
        &raids_path,
        &world_gen_path,
        &wandering_trader_path,
        &weather_path,
        &noise_refs,
    )?;
    check_rule(&report, "minecraft:random_tick_speed", "int", &json!(7))?;
    check_rule(&report, "minecraft:fire_damage", "bool", &json!(false))?;
    // `Raids.CODEC` 解出的两场袭击每个字段都和写出的示例一致。
    // Every field of both raids decoded by `Raids.CODEC` matches the sample.
    if report.raids.next_id != 12 || report.raids.tick != 777 {
        return Err(format!("raids.dat counters differ: {:?}", report.raids));
    }
    if report.raids.entries.len() != 2 {
        return Err(format!(
            "raids.dat has {} entries, expected 2",
            report.raids.entries.len()
        ));
    }
    let first = &report.raids.entries[0];
    if first.id != 1
        || !first.started
        || !first.active
        || first.ticks_active != 1234
        || first.raid_omen_level != 3
        || first.groups_spawned != 2
        || first.cooldown_ticks != 42
        || first.post_raid_ticks != 0
        || first.total_health != 96.5
        || first.group_count != 5
        || first.status != "ongoing"
        || first.center != [16, 68, -32]
        || first.heroes != vec!["a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1".to_owned()]
    {
        return Err(format!("raids.dat first raid differs: {first:?}"));
    }
    let second = &report.raids.entries[1];
    if second.id != 7
        || second.started
        || second.active
        || second.post_raid_ticks != 40
        || second.total_health != 0.0
        || second.group_count != 7
        || second.status != "victory"
        || second.center != [-100, 72, 240]
        || second.heroes != vec!["5e5e5e5e-5e5e-5e5e-5e5e-5e5e5e5e5e5e".to_owned()]
    {
        return Err(format!("raids.dat second raid differs: {second:?}"));
    }
    // 故意把 raids.dat 的一条状态名写坏，官方 codec 必须拒绝整个文件。
    let broken_raids = corrupt_raid_status(&raids_tag);
    write_saved_data_at(&raids_path, &broken_raids)
        .map_err(|error| format!("cannot write broken raids.dat: {error}"))?;
    if decode(
        java,
        &game_rules_path,
        &world_border_path,
        &world_clocks_path,
        &raids_path,
        &world_gen_path,
        &wandering_trader_path,
        &weather_path,
        &noise_refs,
    )
    .is_ok()
    {
        return Err("official codec accepted a raids.dat with a broken status".to_owned());
    }
    write_saved_data_at(&raids_path, &raids_tag)
        .map_err(|error| format!("cannot restore raids.dat: {error}"))?;
    // `WeatherData.CODEC` 解出的五个字段要和 Bamboo 编码器写出的值一致。
    // The five fields `WeatherData.CODEC` decodes must match Bamboo's encoder.
    let expected_weather = WeatherReport {
        clear_weather_time: 17,
        rain_time: 4_321,
        thunder_time: 98_765,
        raining: true,
        thundering: false,
    };
    if report.weather != expected_weather {
        return Err(format!("weather.dat differs: {:?}", report.weather));
    }
    // `WanderingTraderData.CODEC` 解出的两个字段要和 Bamboo 编码器写出的值一致。
    if report.wandering_trader.spawn_delay != 12_000 || report.wandering_trader.spawn_chance != 50 {
        return Err(format!(
            "wandering_trader.dat differs: {:?}",
            report.wandering_trader
        ));
    }
    // 两份世界时钟的四个字段都要和 Bamboo 编码器写出的值一致。
    // All four fields of both world clocks must match Bamboo's encoder.
    let expected_clocks = [
        // 官方 `ServerClockInstance` 的缺省是 running；旧的正午暂停特例已去掉。
        // Official `ServerClockInstance` defaults to running; the old noon-paused
        // special case is gone.
        ("minecraft:overworld", 12_345_i64, 0.0_f32, 2.5_f32, false),
        ("minecraft:the_end", 678, 0.0, 1.0, false),
    ];
    if report.world_clocks.len() != expected_clocks.len() {
        return Err(format!(
            "expected {} world clocks, got {}",
            expected_clocks.len(),
            report.world_clocks.len()
        ));
    }
    for (name, total, partial, rate, paused) in expected_clocks {
        let clock = report
            .world_clocks
            .iter()
            .find(|clock| clock.name == name)
            .ok_or_else(|| format!("official codec did not decode {name}"))?;
        if clock.total_ticks != total
            || clock.partial_tick != partial
            || clock.rate != rate
            || clock.paused != paused
        {
            return Err(format!("world_clocks {name} differs: {clock:?}"));
        }
    }
    let b = &report.world_border;
    for (name, got, want) in [
        ("center_x", b.center_x, 12.5),
        ("center_z", b.center_z, -8.0),
        ("damage_per_block", b.damage_per_block, 0.3),
        ("safe_zone", b.safe_zone, 4.0),
        ("size", b.size, 123.0),
        ("lerp_target", b.lerp_target, 200.0),
    ] {
        if got != want {
            return Err(format!("world_border {name}: expected {want}, got {got}"));
        }
    }
    // 官方 codec 解出的超平坦层要和 Bamboo 的模板逐项一致，
    // 这样官方接着生成的新区块和 Bamboo 的模板相同。
    let expected: Vec<(String, i32)> = mc_bamboo_world::flat::archive_layers()
        .into_iter()
        .map(|(name, height)| (name.to_owned(), height))
        .collect();
    let actual: Vec<(String, i32)> = report
        .world_gen_settings
        .layers
        .iter()
        .map(|layer| (layer.block.clone(), layer.height))
        .collect();
    if actual != expected {
        return Err(format!(
            "flat layers differ: official {actual:?}, Bamboo {expected:?}"
        ));
    }
    if report.world_gen_settings.biome != "minecraft:plains" {
        return Err(format!(
            "flat biome is {}, expected minecraft:plains",
            report.world_gen_settings.biome
        ));
    }
    if b.warning_blocks != 7 || b.warning_time != 42 || b.lerp_time != 99 {
        return Err(format!(
            "world_border int fields differ: blocks={} time={} lerp={}",
            b.warning_blocks, b.warning_time, b.lerp_time
        ));
    }
    // 官方 codec 解出的三种噪声生成器形状要和 Bamboo 的编码逐项一致。
    // The decoded noise generator shapes must match Bamboo's encoding field by field.
    if report.noise_generators.len() != noise_cases.len() {
        return Err(format!(
            "expected {} noise generators, got {}",
            noise_cases.len(),
            report.noise_generators.len()
        ));
    }
    for ((config, settings), got) in noise_cases.iter().zip(&report.noise_generators) {
        check_stems(config, settings, got)?;
        if got.seed != config.seed
            || got.generate_structures != config.generate_structures
            || got.bonus_chest
        {
            return Err(format!(
                "noise world options differ for {settings}: {got:?}"
            ));
        }
    }

    // 2. 故意把一份噪声 world_gen_settings.dat 的 generator type 改坏，官方 codec 必须报错。
    // Deliberately corrupt a noise generator type; the official codec must reject it.
    let broken_noise_path = dir.join("noise_world_gen_settings_broken.dat");
    let broken = corrupt_generator_type(&mc_bamboo_game::world_gen_settings_sample(
        &noise_cases[0].0,
    ));
    write_saved_data_at(&broken_noise_path, &broken)
        .map_err(|error| format!("cannot write broken noise world_gen_settings.dat: {error}"))?;
    if decode(
        java,
        &game_rules_path,
        &world_border_path,
        &world_clocks_path,
        &raids_path,
        &world_gen_path,
        &wandering_trader_path,
        &weather_path,
        &[broken_noise_path.as_path()],
    )
    .is_ok()
    {
        return Err(
            "official codec accepted a noise world_gen_settings.dat with a broken generator type"
                .to_owned(),
        );
    }

    // 2b. 改坏确认：少写末地的 `LevelStem`（官方 codec 照样收），逐项比较必须报出来。
    // Break check: drop the end stem (the codec still accepts it); the stem
    // comparison must report it.
    let missing_end_path = dir.join("noise_world_gen_settings_missing_end.dat");
    let mut missing_end = mc_bamboo_game::world_gen_settings_sample(&noise_cases[0].0);
    if let Tag::Compound(fields) = &mut missing_end
        && let Some((_, Tag::Compound(dimensions))) =
            fields.iter_mut().find(|(key, _)| key == "dimensions")
    {
        dimensions.retain(|(key, _)| key != "minecraft:the_end");
    }
    write_saved_data_at(&missing_end_path, &missing_end)
        .map_err(|error| format!("cannot write world_gen_settings.dat without the end: {error}"))?;
    let report_missing = decode(
        java,
        &game_rules_path,
        &world_border_path,
        &world_clocks_path,
        &raids_path,
        &world_gen_path,
        &wandering_trader_path,
        &weather_path,
        &[missing_end_path.as_path()],
    )?;
    let missing = report_missing
        .noise_generators
        .first()
        .ok_or("no report for the file without the end stem")?;
    if check_stems(&noise_cases[0].0, noise_cases[0].1, missing).is_ok() {
        return Err("a world_gen_settings.dat without the end stem was not caught".to_owned());
    }

    // 3. 故意写坏一个键名，官方 codec 必须报错（非 0 退出）。
    // Deliberately break a key; the official codec must reject it.
    let Tag::Compound(entries) = &world_border_tag else {
        return Err("world_border sample is not a compound".to_owned());
    };
    let renamed: Vec<(String, Tag)> = entries
        .iter()
        .map(|(key, value)| {
            let key = if key == "center_x" {
                "center_x_BROKEN".to_owned()
            } else {
                key.clone()
            };
            (key, value.clone())
        })
        .collect();
    write_saved_data_at(&world_border_path, &Tag::Compound(renamed))
        .map_err(|error| format!("cannot write broken world_border.dat: {error}"))?;
    if decode(
        java,
        &game_rules_path,
        &world_border_path,
        &world_clocks_path,
        &raids_path,
        &world_gen_path,
        &wandering_trader_path,
        &weather_path,
        &[],
    )
    .is_ok()
    {
        return Err("official codec accepted a world_border.dat with a broken key".to_owned());
    }

    // 4. 故意写坏一份 world_clocks.dat：必填的 total_ticks 挪成错的键名，
    // 官方 `ClockState.CODEC` 必须拒绝整个文件。
    // 4. Deliberately break world_clocks.dat: rename the required total_ticks
    // key; the official ClockState.CODEC must reject the whole file.
    let Tag::Compound(entries) = &world_clocks_tag else {
        return Err("world_clocks sample is not a compound".to_owned());
    };
    let broken_clocks = Tag::Compound(
        entries
            .iter()
            .map(|(name, value)| {
                let value = match value {
                    Tag::Compound(fields) => Tag::Compound(
                        fields
                            .iter()
                            .map(|(key, field)| {
                                let key = if key == "total_ticks" {
                                    "total_ticks_BROKEN".to_owned()
                                } else {
                                    key.clone()
                                };
                                (key, field.clone())
                            })
                            .collect(),
                    ),
                    other => other.clone(),
                };
                (name.clone(), value)
            })
            .collect(),
    );
    write_saved_data_at(&world_clocks_path, &broken_clocks)
        .map_err(|error| format!("cannot write broken world_clocks.dat: {error}"))?;
    if decode(
        java,
        &game_rules_path,
        &world_border_path,
        &world_clocks_path,
        &raids_path,
        &world_gen_path,
        &wandering_trader_path,
        &weather_path,
        &[],
    )
    .is_ok()
    {
        return Err("official codec accepted a world_clocks.dat with a broken key".to_owned());
    }

    // 5. scheduled_events.dat 双向对拍。
    // 5. Bidirectional scheduled_events.dat comparison.
    check_scheduled_events(java, &dir)?;

    // 6. chunk_tickets.dat（`/forceload`）双向对拍。
    // 6. Bidirectional chunk_tickets.dat (`/forceload`) comparison.
    check_chunk_tickets(java, &dir)?;

    // 7. scoreboard.dat 双向对拍。
    // 7. Bidirectional scoreboard.dat comparison.
    check_scoreboard(java, &dir)?;

    // 8. weather.dat 双向对拍。
    // 8. Bidirectional weather.dat comparison.
    check_weather(java, &dir)?;

    // 9. custom_boss_events.dat 双向对拍。
    // 9. Bidirectional custom_boss_events.dat comparison.
    check_boss_events(java, &dir)?;

    // 10. random_sequences.dat 双向对拍，外加读档后的取数。
    // 10. Bidirectional random_sequences.dat comparison, plus draws after loading.
    check_random_sequences(java, &dir)?;

    let _ = fs::remove_dir_all(&dir);
    println!(
        "SAVED-DATA RESULT: game_rules.dat, world_border.dat, world_clocks.dat, raids.dat, wandering_trader.dat, scheduled_events.dat, chunk_tickets.dat, scoreboard.dat, weather.dat, custom_boss_events.dat, random_sequences.dat (with draws after loading) and the flat, Bamboo flat and three noise world_gen_settings.dat (all three LevelStems) match the official codecs; broken keys, broken raid status, broken noise generator and a missing end stem rejected"
    );
    Ok(())
}

/// 把 `raids.dat` 里第一条袭击的 `status` 改成一个不存在的序列化名。
/// Replace the first raid's `status` with a name the official codec rejects.
fn corrupt_raid_status(tag: &Tag) -> Tag {
    match tag {
        Tag::Compound(entries) => Tag::Compound(
            entries
                .iter()
                .map(|(key, value)| {
                    let value = match (key.as_str(), value) {
                        ("status", Tag::String(_)) => Tag::String("not_a_raid_status".to_owned()),
                        ("raids", Tag::List(list)) => Tag::List(
                            list.iter()
                                .enumerate()
                                .map(|(index, entry)| {
                                    if index == 0 {
                                        corrupt_raid_status(entry)
                                    } else {
                                        entry.clone()
                                    }
                                })
                                .collect(),
                        ),
                        _ => value.clone(),
                    };
                    (key.clone(), value)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// 把 `data` 复合标签里 `minecraft:noise` 的 generator `type` 换成一个不存在的注册名，
/// 用来做官方 codec 的自检。
/// Replace the `minecraft:noise` generator `type` in a `data` compound with a
/// nonexistent id for the official-codec self-test.
fn corrupt_generator_type(tag: &Tag) -> Tag {
    match tag {
        Tag::Compound(entries) => Tag::Compound(
            entries
                .iter()
                .map(|(key, value)| {
                    let value = if key == "type"
                        && matches!(value, Tag::String(s) if s == "minecraft:noise")
                    {
                        Tag::String("minecraft:bogus_generator".to_owned())
                    } else {
                        corrupt_generator_type(value)
                    };
                    (key.clone(), value)
                })
                .collect(),
        ),
        Tag::List(items) => Tag::List(items.iter().map(corrupt_generator_type).collect()),
        other => other.clone(),
    }
}
