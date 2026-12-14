//! 展示实体、交互实体、标记和坐垫的静态对拍：官方和 Bamboo 用同一份 `/summon` NBT 读出实体，
//! 比配对包（`add_entity` + `set_entity_data`）、第一刻 `sendChanges` 的包、存档和读回再存，
//! 带补丁的再照 `/data merge entity` 改一遍，比下一刻的包和改后的存档。
//!
//! Static parity for displays, interactions, markers and cushions: both sides
//! load one `/summon` NBT and compare the pairing packets, the first
//! `sendChanges`, the save and its reload; with a patch, a `/data merge entity`
//! follows and the next packets and the save are compared too.

use mc_bamboo_blocks::{archive, entity::KindPublic};
use mc_bamboo_game::entity_tracking::{EntityTracking, Snapshot};
use mc_bamboo_nbt::Tag;
use serde::Deserialize;

use super::{Report, canonical_tag, save_field, sort_attribute_list};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DecorCase {
    name: String,
    entity_type: String,
    summon: String,
    merge: String,
    id: i32,
    pairing: Vec<String>,
    first: Vec<String>,
    merged: Vec<String>,
    nbt: String,
    reloaded: String,
    merged_nbt: String,
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub(super) fn decode(input: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buffer = 0_u32;
    let mut bits = 0;
    for byte in input.bytes() {
        let Some(value) = ALPHABET.iter().position(|&candidate| candidate == byte) else {
            break;
        };
        buffer = buffer << 6 | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    out
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 从 `bytes[*at..]` 读一个 VarInt，读不出来给 `None`。
///
/// Read one VarInt from `bytes[*at..]`, `None` when it does not parse.
fn varint(bytes: &[u8], at: &mut usize) -> Option<i32> {
    let mut value = 0_u32;
    for shift in 0..5 {
        let byte = *bytes.get(*at)?;
        *at += 1;
        value |= u32::from(byte & 0x7f) << (7 * shift);
        if byte & 0x80 == 0 {
            return Some(value as i32);
        }
    }
    None
}

/// `update_attributes` 的条目按属性 ID 排好再比，别的包原样返回。官方
/// `AttributeMap.getSyncableAttributes` / `getAttributesToSync` 按 `Holder` 的身份哈希遍历，
/// 两条以上时每个 JVM 的顺序都可能不同；客户端不看顺序。
///
/// Sort the entries of an `update_attributes` by attribute id; other packets come back
/// unchanged. Vanilla walks `getSyncableAttributes` / `getAttributesToSync` in `Holder`
/// identity-hash order, so with two or more entries the order varies per JVM; clients
/// ignore it.
fn canonical_packet(bytes: Vec<u8>) -> Vec<u8> {
    use mc_bamboo_protocol::packet::{ClientboundPacket, play::UpdateAttributes};
    let parse = |bytes: &[u8]| -> Option<Vec<u8>> {
        let mut at = 0;
        if varint(bytes, &mut at)? != UpdateAttributes::ID {
            return None;
        }
        varint(bytes, &mut at)?;
        let count = varint(bytes, &mut at)?;
        let header = at;
        let mut entries = Vec::new();
        for _ in 0..count {
            let start = at;
            let id = varint(bytes, &mut at)?;
            at += 8;
            for _ in 0..varint(bytes, &mut at)? {
                let length = usize::try_from(varint(bytes, &mut at)?).ok()?;
                at += length + 8;
                varint(bytes, &mut at)?;
            }
            entries.push((id, bytes.get(start..at)?));
        }
        if at != bytes.len() {
            return None;
        }
        entries.sort_by_key(|entry| entry.0);
        let mut out = bytes[..header].to_vec();
        for (_, entry) in entries {
            out.extend_from_slice(entry);
        }
        Some(out)
    };
    parse(&bytes).unwrap_or(bytes)
}

/// 官方 `CompoundTag.merge`：复合标签逐键递归合并，别的值整个替换。
///
/// Vanilla `CompoundTag.merge`: compounds merge key by key, other values replace.
fn merge(root: &mut Tag, patch: &Tag) {
    let (Tag::Compound(entries), Tag::Compound(additions)) = (root, patch) else {
        return;
    };
    for (key, value) in additions {
        match entries.iter_mut().find(|(name, _)| name == key) {
            Some((_, slot @ Tag::Compound(_))) if matches!(value, Tag::Compound(_)) => {
                merge(slot, value);
            }
            Some((_, slot)) => *slot = value.clone(),
            None => entries.push((key.clone(), value.clone())),
        }
    }
}

/// `/summon <type> 0.5 64 0.5 <nbt>`：去掉 `id` / `Pos`，补上类型和命令里的坐标再读。
///
/// `/summon <type> 0.5 64 0.5 <nbt>`: drop `id` / `Pos`, add the type and the
/// command position, then load.
fn summon_tag(entity_type: &str, snbt: &str) -> Result<Tag, String> {
    let Tag::Compound(mut fields) =
        mc_bamboo_nbt::parse_snbt(snbt).map_err(|error| format!("{error:?}"))?
    else {
        return Err("summon NBT is not a compound".to_owned());
    };
    fields.retain(|(key, _)| key != "id" && key != "Pos");
    fields.push(("id".to_owned(), Tag::String(entity_type.to_owned())));
    fields.push((
        "Pos".to_owned(),
        Tag::List(vec![Tag::Double(0.5), Tag::Double(64.0), Tag::Double(0.5)]),
    ));
    Ok(Tag::Compound(fields))
}

fn load(tag: &Tag, id: i32) -> Result<mc_bamboo_blocks::entity::EntityRow, String> {
    let row = archive::read_entity(tag, id)
        .map_err(|error| format!("{error:?}"))?
        .ok_or("unknown entity id")?;
    let mut entity = row.into_entity();
    entity.id = id;
    Ok(entity.split())
}

impl Report {
    pub(super) fn compare_packets(&mut self, label: &str, want: &[String], got: &[Vec<u8>]) {
        self.steps += 1;
        let want: Vec<Vec<u8>> = want
            .iter()
            .map(|text| canonical_packet(decode(text)))
            .collect();
        let got: Vec<Vec<u8>> = got.iter().cloned().map(canonical_packet).collect();
        if want.len() != got.len() {
            self.mismatch(format!(
                "{label}: official sent {} packets {:?}, bamboo {} {:?}",
                want.len(),
                want.iter().map(|bytes| hex(bytes)).collect::<Vec<_>>(),
                got.len(),
                got.iter().map(|bytes| hex(bytes)).collect::<Vec<_>>()
            ));
            return;
        }
        for (index, (want, got)) in want.iter().zip(&got).enumerate() {
            if want != got {
                self.mismatch(format!(
                    "{label} packet {index}: official {}, bamboo {}",
                    hex(want),
                    hex(got)
                ));
            }
        }
    }

    fn compare_saves(&mut self, label: &str, official: &Tag, ours: &Tag) {
        let expected = canonical_tag(official);
        let actual = canonical_tag(ours);
        let (Tag::Compound(want), Tag::Compound(got)) = (&expected, &actual) else {
            self.mismatch(format!("{label}: a save is not a compound"));
            return;
        };
        for (key, value) in want {
            self.steps += 1;
            let mut ours = save_field(&actual, key).cloned();
            let mut value = value.clone();
            if key == "attributes" {
                // 官方按身份哈希写这个列表，按 `id` 排好再比。
                // Vanilla writes this list in identity-hash order; sort it by `id` first.
                value = sort_attribute_list(&value);
                ours = ours.map(|tag| sort_attribute_list(&tag));
            }
            if ours.as_ref() != Some(&value) {
                self.mismatch(format!(
                    "{label} NBT {key}: official {value:?}, bamboo {ours:?}"
                ));
            }
        }
        for (key, _) in got {
            if save_field(&expected, key).is_none() {
                self.mismatch(format!("{label} NBT {key}: bamboo writes an extra key"));
            }
        }
    }

    pub(super) fn replay_decor(&mut self, case: &DecorCase) {
        let result = self.replay_decor_inner(case);
        if let Err(error) = result {
            self.mismatch(format!("{}: {error}", case.name));
        }
        println!("{}: decor entity compared", case.name);
    }

    fn replay_decor_inner(&mut self, case: &DecorCase) -> Result<(), String> {
        let parse =
            |text: &str| mc_bamboo_nbt::parse_snbt(text).map_err(|error| format!("{error:?}"));
        let row = load(&summon_tag(&case.entity_type, &case.summon)?, case.id)?;
        let is_marker = matches!(&row.public.kind, KindPublic::Decor(data) if data.is_marker());
        let mut tracking = EntityTracking::default();
        if is_marker {
            // 标记从不发给客户端：配对表里根本不该有它。
            // A marker is never sent, so it never pairs.
            if !case.pairing.is_empty() || !case.first.is_empty() {
                self.mismatch(format!("{}: official sent marker packets", case.name));
            }
        } else {
            let snapshot = Snapshot::of(&row.public);
            let tracked = tracking.tracked_for_oracle(&snapshot);
            let pairing = tracked.pairing_packets(&snapshot);
            let first = tracked.step(&snapshot, snapshot.needs_sync, snapshot.sync_velocity);
            self.compare_packets(&format!("{} pairing", case.name), &case.pairing, &pairing);
            self.compare_packets(&format!("{} first tick", case.name), &case.first, &first);
        }
        let ours = archive::write_entity(&row).map_err(|error| format!("{error:?}"))?;
        self.compare_saves(
            &format!("{} summoned", case.name),
            &parse(&case.nbt)?,
            &ours,
        );
        let reread = load(&parse(&case.nbt)?, case.id)?;
        let rewritten = archive::write_entity(&reread).map_err(|error| format!("{error:?}"))?;
        self.compare_saves(
            &format!("{} round trip", case.name),
            &parse(&case.reloaded)?,
            &rewritten,
        );
        if case.merge.is_empty() {
            return Ok(());
        }
        // `/data merge entity`：自己的存档并上补丁再读回，替换实体；展示实体强制置脏插值开始。
        // `/data merge entity`: our save merged with the patch, read back and swapped
        // in; displays force the interpolation start dirty.
        let mut data = ours;
        merge(&mut data, &parse(&case.merge)?);
        let rebuilt = load(&data, case.id)?;
        if let KindPublic::Decor(data) = &rebuilt.public.kind {
            tracking.force_reload_dirty(case.id, data);
        }
        if !is_marker {
            let snapshot = Snapshot::of(&rebuilt.public);
            let merged = tracking.tracked_for_oracle(&snapshot).step(
                &snapshot,
                snapshot.needs_sync,
                snapshot.sync_velocity,
            );
            self.compare_packets(&format!("{} merged", case.name), &case.merged, &merged);
        }
        let after = archive::write_entity(&rebuilt).map_err(|error| format!("{error:?}"))?;
        self.compare_saves(
            &format!("{} merged", case.name),
            &parse(&case.merged_nbt)?,
            &after,
        );
        Ok(())
    }
}

/// 坐垫场景的一步，字段和 [`mc_bamboo_game::decor_oracle::CushionStep`] 一一对应。
///
/// One cushion scene step, field for field like the game crate's `CushionStep`.
#[derive(Debug, Deserialize)]
pub(super) struct CushionStepLine {
    label: String,
    result: String,
    cushions: Vec<[i64; 8]>,
    items: Vec<(i32, i32, String, [i64; 3])>,
    sounds: Vec<String>,
    passengers: usize,
    player: Vec<i64>,
    held: i32,
}

#[derive(Debug, Deserialize)]
pub(super) struct CushionScene {
    name: String,
    steps: Vec<CushionStepLine>,
}

impl Report {
    pub(super) fn replay_cushion_scene(&mut self, scene: &CushionScene) {
        let ours = match mc_bamboo_game::decor_oracle::replay_cushion_scene(&scene.name) {
            Ok(steps) => steps,
            Err(error) => {
                self.mismatch(format!("{}: {error}", scene.name));
                return;
            }
        };
        if ours.len() != scene.steps.len() {
            self.mismatch(format!(
                "{}: official {} steps, bamboo {}",
                scene.name,
                scene.steps.len(),
                ours.len()
            ));
            return;
        }
        for (want, got) in scene.steps.iter().zip(&ours) {
            self.steps += 1;
            let label = format!("{} {}", scene.name, want.label);
            if want.label != got.label {
                self.mismatch(format!("{label}: bamboo step is {}", got.label));
                continue;
            }
            let mut check = |field: &str, same: bool, detail: String| {
                if !same {
                    self.mismatch(format!("{label} {field}: {detail}"));
                }
            };
            check(
                "result",
                want.result == got.result,
                format!("official {}, bamboo {}", want.result, got.result),
            );
            check(
                "cushions",
                want.cushions == got.cushions,
                format!("official {:?}, bamboo {:?}", want.cushions, got.cushions),
            );
            check(
                "items",
                want.items == got.items,
                format!("official {:?}, bamboo {:?}", want.items, got.items),
            );
            check(
                "sounds",
                want.sounds == got.sounds,
                format!("official {:?}, bamboo {:?}", want.sounds, got.sounds),
            );
            check(
                "passengers",
                want.passengers == got.passengers,
                format!("official {}, bamboo {}", want.passengers, got.passengers),
            );
            check(
                "player",
                want.player == got.player,
                format!("official {:?}, bamboo {:?}", want.player, got.player),
            );
            check(
                "held",
                want.held == got.held,
                format!("official {}, bamboo {}", want.held, got.held),
            );
        }
        println!("{}: cushion scene compared", scene.name);
    }
}
