//! `entity-data`：用官方 26.3 的同步数据表核对 Bamboo 发的实体元数据。
//!
//! `EntityDataOracle.java` 给每种实体类型输出 `SynchedEntityData` 的全部槽位：序列化器 ID
//! 和 `defineSynchedData` 的初始值按 `DataValue.write` 编出的字节。这里对每种 Bamboo 读得出的
//! 实体（`read_entity` 只给 `id`），查两件事：
//!
//! - 配对时发的每一项（[`pairing_metadata`]）槽位存在、序列化器相同；
//! - 每个槽位从非默认回到默认时发的值（[`metadata_reset`]）槽位存在，并且和官方初始值逐字节相同。
//!
//! 序列化器对不上时，原版客户端的 `SynchedEntityData.assignValue` 抛 `IllegalStateException`，
//! 处理包出错直接断线。`--break-self-test` 把地上物品的 index 8 换回旧的 `LivingFlags(0)`，
//! 必须报出差异。
//!
//! Check Bamboo's entity metadata against the official 26.3 synched data tables.
//! `EntityDataOracle.java` prints every `SynchedEntityData` slot of every entity type:
//! the serializer id and the `DataValue.write` bytes of the `defineSynchedData` initial
//! value. For every entity Bamboo can read from an `id`-only tag this checks that each
//! pairing item ([`pairing_metadata`]) hits an existing slot with the same serializer,
//! and that each reset value ([`metadata_reset`]) equals the official initial value byte
//! for byte. A serializer mismatch makes the vanilla client's
//! `SynchedEntityData.assignValue` throw and disconnect. `--break-self-test` puts the
//! old `LivingFlags(0)` back at a ground item's index 8 and must be caught.

use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

use mc_bamboo_blocks::archive::read_entity;
use mc_bamboo_game::entity_tracking::{Snapshot, metadata_reset, pairing_metadata};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    frame::packet_body,
    packet::play::{EntityData, SetEntityData},
};
use serde::Deserialize;

use crate::oracle::collect_log;

const USAGE: &str = "usage: entity-data <java> [--show N] [--break-self-test]";
const DEFAULT_SHOW: usize = 20;
/// 官方实体最多 28 个槽位（文字展示实体）；多查一截，Bamboo 不该在更高的 index 上发东西。
///
/// The official maximum is 28 slots (text display); look a bit further, Bamboo must
/// never send anything at higher indices.
const MAX_INDEX: u8 = 63;

/// 官方一种实体类型的同步数据表。
///
/// One official entity type's synched data table.
#[derive(Debug, Deserialize)]
struct OfficialType {
    name: String,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    slots: Vec<OfficialSlot>,
}

/// 官方的一个槽位：序列化器 ID、初始值的编码（十六进制），以及初始值是否每个实例都一样。
///
/// One official slot: serializer id, the encoded initial value (hex), and whether the
/// initial value is the same for every instance.
#[derive(Debug, Deserialize)]
struct OfficialSlot {
    id: u8,
    serializer: i32,
    initial: String,
    text: String,
    stable: bool,
}

struct Options {
    show: usize,
    break_self_test: bool,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self, String> {
        let mut options = Self {
            show: DEFAULT_SHOW,
            break_self_test: false,
        };
        let mut args = args.iter();
        while let Some(&arg) = args.next() {
            match arg {
                "--break-self-test" => options.break_self_test = true,
                "--show" => {
                    let value = args.next().ok_or(USAGE)?;
                    options.show = value.parse().map_err(|_| USAGE)?;
                }
                _ => return Err(USAGE.to_owned()),
            }
        }
        Ok(options)
    }
}

/// 一次比较的计数。
///
/// The counts of one comparison.
#[derive(Debug, Default)]
struct Tally {
    types: usize,
    unmodeled: Vec<String>,
    pairing_items: usize,
    resets: usize,
    random_initial: usize,
    no_reset_slots: usize,
    mismatches: usize,
}

pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let options = Options::parse(args)?;
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run java: {error}"))?;
    let log = collect_log(&mut child)?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;
    let mut official = Vec::new();
    for line in BufReader::new(stdout).lines() {
        let line = line.map_err(|error| format!("cannot read java output: {error}"))?;
        let parsed: OfficialType =
            serde_json::from_str(&line).map_err(|error| format!("bad JSON: {error}\n{line}"))?;
        official.push(parsed);
    }
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for java: {error}"))?;
    let log = log.recv().unwrap_or_default().join("\n");
    if !status.success() {
        return Err(format!("EntityDataOracle.java failed: {status}\n{log}"));
    }
    if official.is_empty() {
        return Err(format!("java printed nothing\n{log}"));
    }
    if let Some(broken) = official.iter().find(|entry| entry.error.is_some()) {
        return Err(format!(
            "official side could not create {}: {}",
            broken.name,
            broken.error.as_deref().unwrap_or_default()
        ));
    }

    if options.break_self_test {
        let tally = compare(&official, true, 0)?;
        println!(
            "entity-data break item-reset: {} mismatches",
            tally.mismatches
        );
        if tally.mismatches == 0 {
            return Err("break item-reset was not caught".to_owned());
        }
        return Ok(());
    }

    let tally = compare(&official, false, options.show)?;
    println!(
        "entity-data: {} official types, {} compared, {} pairing items, {} reset values \
         ({} on slots with a random official initial value), {} slots without a reset, \
         {} mismatches",
        official.len(),
        tally.types,
        tally.pairing_items,
        tally.resets,
        tally.random_initial,
        tally.no_reset_slots,
        tally.mismatches
    );
    println!(
        "entity-data: not read from an id-only tag ({}): {}",
        tally.unmodeled.len(),
        tally.unmodeled.join(" ")
    );
    if tally.mismatches > 0 {
        return Err(format!("{} mismatches", tally.mismatches));
    }
    Ok(())
}

/// 逐种实体比较；`broken` 时把地上物品的 index 8 换回旧的错误值。
///
/// Compare every entity type; `broken` swaps the old wrong value back in at a ground
/// item's index 8.
fn compare(official: &[OfficialType], broken: bool, show: usize) -> Result<Tally, String> {
    let mut tally = Tally::default();
    let report = |tally: &mut Tally, line: String| {
        tally.mismatches += 1;
        if tally.mismatches <= show {
            eprintln!("{line}");
        }
    };
    for entry in official {
        let tag = Tag::Compound(vec![("id".into(), Tag::String(entry.name.clone()))]);
        let row = match read_entity(&tag, 1) {
            Ok(Some(row)) => row,
            Ok(None) => {
                tally.unmodeled.push(entry.name.clone());
                continue;
            }
            Err(error) => {
                tally.unmodeled.push(format!("{}({error})", entry.name));
                continue;
            }
        };
        tally.types += 1;
        let slots: BTreeMap<u8, &OfficialSlot> =
            entry.slots.iter().map(|slot| (slot.id, slot)).collect();
        let snapshot = Snapshot::of(&row.public);
        for item in pairing_metadata(&snapshot) {
            tally.pairing_items += 1;
            let (index, serializer, _) = encode(&item)?;
            match slots.get(&index) {
                None => report(
                    &mut tally,
                    format!(
                        "{} pairing slot {index} does not exist: {item:?}",
                        entry.name
                    ),
                ),
                Some(slot) if slot.serializer != serializer => report(
                    &mut tally,
                    format!(
                        "{} pairing slot {index}: serializer {serializer}, official {} ({item:?})",
                        entry.name, slot.serializer
                    ),
                ),
                Some(_) => {}
            }
        }
        for index in 0..=MAX_INDEX {
            let mut reset = metadata_reset(&snapshot, index);
            if broken && entry.name == "minecraft:item" && index == 8 {
                reset = Some(EntityData::LivingFlags(0));
            }
            let Some(item) = reset else {
                if slots.contains_key(&index) {
                    tally.no_reset_slots += 1;
                }
                continue;
            };
            tally.resets += 1;
            let (written, serializer, bytes) = encode(&item)?;
            let Some(slot) = slots.get(&index) else {
                report(
                    &mut tally,
                    format!("{} reset slot {index} does not exist: {item:?}", entry.name),
                );
                continue;
            };
            if written != index {
                report(
                    &mut tally,
                    format!(
                        "{} reset for slot {index} writes slot {written}: {item:?}",
                        entry.name
                    ),
                );
            } else if slot.serializer != serializer {
                report(
                    &mut tally,
                    format!(
                        "{} reset slot {index}: serializer {serializer}, official {} ({item:?}, official {})",
                        entry.name, slot.serializer, slot.text
                    ),
                );
            } else if !slot.stable {
                // 官方初始值每个实例随机，客户端新建的实体也是随机的：配对时省掉这一项，
                // 客户端看到的就是随机值，所以这一项必须一直发、不能有「回到默认」。
                // The official initial value is random per instance, and so is the client's
                // fresh entity: omitting the slot on pairing shows a random value, so it
                // must always be sent and never reset.
                tally.random_initial += 1;
                report(
                    &mut tally,
                    format!(
                        "{} reset slot {index}: the official initial value is random, the slot \
                         must always be sent ({item:?})",
                        entry.name
                    ),
                );
            } else if hex(&bytes) != slot.initial {
                report(
                    &mut tally,
                    format!(
                        "{} reset slot {index}: bytes {}, official {} ({item:?}, official {})",
                        entry.name,
                        hex(&bytes),
                        slot.initial,
                        slot.text
                    ),
                );
            }
        }
    }
    Ok(tally)
}

/// 一项元数据单独编码：返回（index，序列化器 ID，`DataValue.write` 的字节）。
///
/// Encode one metadata item alone: (index, serializer id, the `DataValue.write` bytes).
fn encode(item: &EntityData) -> Result<(u8, i32, Vec<u8>), String> {
    let empty = packet_body(&SetEntityData {
        entity_id: 0,
        items: &[],
    });
    let full = packet_body(&SetEntityData {
        entity_id: 0,
        items: std::slice::from_ref(item),
    });
    // 空包是「包 ID、实体 ID、结束字节」；去掉同样的前缀和结尾的结束字节就是这一项。
    // The empty packet is "packet id, entity id, end byte"; strip that prefix and the
    // trailing end byte to get the item alone.
    let prefix = empty.len() - 1;
    let bytes = full
        .get(prefix..full.len() - 1)
        .ok_or("SetEntityData shorter than its header")?
        .to_vec();
    let (&index, rest) = bytes.split_first().ok_or("empty entity data item")?;
    let mut serializer = 0_i32;
    for (shift, byte) in rest.iter().take(5).enumerate() {
        serializer |= i32::from(byte & 0x7f) << (7 * shift);
        if byte & 0x80 == 0 {
            return Ok((index, serializer, bytes));
        }
    }
    Err(format!("bad serializer varint in {}", hex(&bytes)))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}
