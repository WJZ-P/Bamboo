//! 粒子存档选项和网络编码，供效果云与命令参数共用。
//! Particle options and network encoding shared by clouds and command arguments.

use crate::{
    block_state_nbt,
    codec::{write_f32, write_f64, write_i32, write_varint},
    components::{
        ComponentPatch, archive::stack::decode_patch, cursor::parse_identifier,
        stack::ItemStackTemplate,
    },
};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{block_by_name, item_by_name, registries::particle_type};
use mc_bamboo_nbt::Tag;

/// 按注册名查粒子的数字 ID。
pub fn particle_id(name: &str) -> Option<i32> {
    particle_type::NAMES
        .iter()
        .position(|candidate| *candidate == name)
        .map(|index| index as i32)
}

/// 把 `ParticleTypes.CODEC` 的存档形式（`{type: ..., 选项...}`）编成
/// `ParticleTypes.STREAM_CODEC` 的字节；类型不认识或选项不合法时是 `None`。
/// 区域效果云的自定义粒子同步时用。
///
/// Encodes the saved `ParticleTypes.CODEC` form (`{type: ..., options...}`) into
/// `ParticleTypes.STREAM_CODEC` bytes; `None` for an unknown type or bad options. Used to
/// sync an area effect cloud's custom particle.
pub fn encode_particle_tag(tag: &Tag) -> Option<Vec<u8>> {
    let Tag::Compound(entries) = tag else {
        return None;
    };
    let name = entries.iter().find_map(|(key, value)| match value {
        Tag::String(name) if key == "type" => Some(name.as_str()),
        _ => None,
    })?;
    let name = parse_identifier(name).ok()?;
    let id = particle_id(&name)?;
    encode_options(id, entries).ok()
}

/// 校验粒子选项并写出含类型的网络数据。
/// Validate the particle options and encode them with their type.
pub fn encode_options(id: i32, entries: &[(String, Tag)]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    write_varint(&mut out, id);
    let name = particle_type::NAMES
        .get(id as usize)
        .copied()
        .ok_or("unknown particle")?;
    match name {
        "minecraft:block"
        | "minecraft:block_marker"
        | "minecraft:block_crumble"
        | "minecraft:dust_pillar"
        | "minecraft:falling_dust" => {
            let state = block_state(entries)?;
            write_varint(&mut out, state as i32);
        }
        "minecraft:item" => write_item(entries, &mut out)?,
        "minecraft:dust" | "minecraft:dust_color_transition" => {
            write_dust(name, entries, &mut out)?;
        }
        "minecraft:effect" | "minecraft:instant_effect" => {
            // `SpellParticleOption`：颜色和缩放都有默认值。
            match field(entries, "color") {
                Some(_) => write_i32(
                    &mut out,
                    rgb_color(entries, "color").ok_or("invalid color")?,
                ),
                None => write_i32(&mut out, -1),
            }
            write_f32(&mut out, float(entries, "power").unwrap_or(1.0));
        }
        "minecraft:entity_effect" | "minecraft:flash" | "minecraft:tinted_leaves" => {
            let color = argb_color(entries, "color").ok_or("No key color")?;
            write_i32(&mut out, color);
        }
        "minecraft:sculk_charge" => {
            write_f32(&mut out, float(entries, "roll").ok_or("No key roll")?);
        }
        "minecraft:shriek" => {
            let delay = int(entries, "delay").ok_or("No key delay")?;
            write_varint(&mut out, delay.max(0));
        }
        "minecraft:geyser" | "minecraft:geyser_plume" => {
            let blocks = int(entries, "water_blocks").ok_or("No key water_blocks")?;
            if blocks <= 0 {
                return Err("water_blocks must be positive".into());
            }
            write_i32(&mut out, blocks);
        }
        "minecraft:geyser_base" | "minecraft:geyser_poof" => {
            let blocks = int(entries, "water_blocks").ok_or("No key water_blocks")?;
            if blocks <= 0 {
                return Err("water_blocks must be positive".into());
            }
            write_i32(&mut out, blocks);
            write_f32(
                &mut out,
                float(entries, "burst_impulse_base").ok_or("No key burst_impulse_base")?,
            );
        }
        "minecraft:trail" => write_trail(entries, &mut out)?,
        "minecraft:vibration" => write_vibration(entries, &mut out)?,
        // 简单类型会忽略额外字段，和官方 `SimpleParticleType.codec()` 一样。
        _ => {}
    }
    Ok(out)
}

/// `BlockParticleOption` 的 `block_state`：`BlockState.CODEC`（裸注册名是默认状态，
/// `{ id, properties }` 带属性，属性读不出来取默认值），裸名再走一遍 `BLOCK.byNameCodec()`
/// 的备选，结果一样。存档里旧的 `{ Name, Properties }` 键官方这里不认。
///
/// `block_state` of a `BlockParticleOption`: `BlockState.CODEC` (a bare name is the default
/// state, `{ id, properties }` carries properties with the lenient defaults), with
/// `BLOCK.byNameCodec()` as an alternative that gives the same result. The old
/// `{ Name, Properties }` keys are not accepted here.
fn block_state(entries: &[(String, Tag)]) -> Result<u32, String> {
    let tag = field(entries, "block_state").ok_or("No key block_state")?;
    let (name, properties) = match tag {
        Tag::String(text) => (text, None),
        Tag::Compound(parts) => match field(parts, "id") {
            Some(Tag::String(text)) => (text, field(parts, "properties")),
            _ => return Err("No key id".into()),
        },
        _ => return Err("block_state is not a block".into()),
    };
    let name = parse_identifier(name).map_err(|_| "invalid block id")?;
    let block = block_by_name(&name).ok_or("unknown block")?;
    Ok(block_state_nbt::with_properties(block, properties))
}

fn write_item(entries: &[(String, Tag)], out: &mut Vec<u8>) -> Result<(), String> {
    let tag = field(entries, "item").ok_or("No key item")?;
    // 官方 `ItemStackTemplate.CODEC`：`Item.CODEC` 的字符串简写，或 `MAP_CODEC` 的
    // `{id, count, components}`。`components` 走 `DataComponentPatch.CODEC`，
    // 键带 `!` 前缀表示移除，值按每个组件自己的存档 codec 解。
    // Official `ItemStackTemplate.CODEC`: the `Item.CODEC` string shorthand, or the
    // `MAP_CODEC` `{id, count, components}`. `components` is `DataComponentPatch.CODEC`:
    // a `!` prefix removes, and a value decodes through that component's archive codec.
    let (name, count, components) = match tag {
        Tag::String(text) => (text.clone(), 1, ComponentPatch::new()),
        Tag::Compound(parts) => {
            let name = match field(parts, "id") {
                Some(Tag::String(text)) => text.clone(),
                _ => return Err("No key id".into()),
            };
            let count = match field(parts, "count") {
                Some(tag) => int_in(tag).ok_or("count is not a number")?,
                None => 1,
            };
            let components = match field(parts, "components") {
                Some(tag) => decode_patch(tag, 0).map_err(|error| error.message)?,
                None => ComponentPatch::new(),
            };
            (name, count, components)
        }
        _ => return Err("item is not an item".into()),
    };
    if count <= 0 {
        return Err("item count must be positive".into());
    }
    let name = parse_identifier(&name).map_err(|_| "invalid item id")?;
    let item = item_by_name(&name).ok_or("unknown item")?;
    let id = mc_bamboo_data::items::ITEMS
        .iter()
        .position(|candidate| candidate.name == item.name)
        .ok_or("unknown item id")? as i32;
    let template = ItemStackTemplate {
        item: id,
        count,
        components,
    };
    ItemStackTemplate::write(out, &template);
    Ok(())
}

fn write_dust(name: &str, entries: &[(String, Tag)], out: &mut Vec<u8>) -> Result<(), String> {
    if name == "minecraft:dust_color_transition" {
        write_i32(
            out,
            rgb_color(entries, "from_color").ok_or("No key from_color")?,
        );
        write_i32(
            out,
            rgb_color(entries, "to_color").ok_or("No key to_color")?,
        );
    } else {
        write_i32(out, rgb_color(entries, "color").ok_or("No key color")?);
    }
    let scale = float(entries, "scale").ok_or("No key scale")?;
    if !(0.01..=4.0).contains(&scale) {
        return Err("scale out of range".into());
    }
    write_f32(out, scale);
    Ok(())
}

fn write_trail(entries: &[(String, Tag)], out: &mut Vec<u8>) -> Result<(), String> {
    let target = field(entries, "target").ok_or("No key target")?;
    let Tag::List(values) = target else {
        return Err("target must be a list".into());
    };
    if values.len() != 3 {
        return Err("target must have three doubles".into());
    }
    for value in values {
        write_f64(out, number(value).ok_or("target is not a number")?);
    }
    let color = rgb_color(entries, "color").ok_or("No key color")?;
    write_i32(out, color);
    let duration = int(entries, "duration").ok_or("No key duration")?;
    write_varint(out, duration.max(0));
    Ok(())
}

fn write_vibration(entries: &[(String, Tag)], out: &mut Vec<u8>) -> Result<(), String> {
    let destination = compound(field(entries, "destination").ok_or("No key destination")?)?;
    let kind = match field(destination, "type") {
        Some(Tag::String(text)) => text.as_str(),
        _ => return Err("destination needs a type".into()),
    };
    if !matches!(kind, "block" | "minecraft:block" | ":block") {
        return Err("only block position sources are supported".into());
    }
    // PositionSource.STREAM_CODEC：来源类型 VarInt，再写内容。
    write_varint(out, 0);
    let pos = field(destination, "pos").ok_or("No key pos")?;
    let mut coordinates = [0; 3];
    match pos {
        Tag::List(values) if values.len() == 3 => {
            for (coordinate, value) in coordinates.iter_mut().zip(values) {
                *coordinate = int_in(value).ok_or("pos is not an int")?;
            }
        }
        Tag::IntArray(values) if values.len() == 3 => coordinates.copy_from_slice(values),
        _ => return Err("pos must have three ints".into()),
    }
    crate::codec::write_i64(
        out,
        BlockPos::new(coordinates[0], coordinates[1], coordinates[2]).pack(),
    );
    write_varint(
        out,
        int(entries, "arrival_in_ticks")
            .ok_or("No key arrival_in_ticks")?
            .max(0),
    );
    Ok(())
}

/// `ExtraCodecs.RGB_COLOR_CODEC`：整数原样，或者三个 float 组成 alpha=255 的颜色。
fn rgb_color(entries: &[(String, Tag)], name: &str) -> Option<i32> {
    let tag = field(entries, name)?;
    if let Some(value) = int_in(tag) {
        return Some(value);
    }
    let Tag::List(values) = tag else {
        return None;
    };
    if values.len() != 3 {
        return None;
    }
    let mut rgb = 0;
    for (index, value) in values.iter().enumerate() {
        let channel = ((number(value)? as f32) * 255.0).floor() as i32;
        rgb |= (channel & 0xff) << (16 - index * 8);
    }
    Some(0xff00_0000u32 as i32 | rgb)
}

/// `ExtraCodecs.ARGB_COLOR_CODEC`：整数原样，或者四个 float（alpha, r, g, b）。
fn argb_color(entries: &[(String, Tag)], name: &str) -> Option<i32> {
    let tag = field(entries, name)?;
    if let Some(value) = int_in(tag) {
        return Some(value);
    }
    let Tag::List(values) = tag else {
        return None;
    };
    if values.len() != 4 {
        return None;
    }
    // `Vector4f` 的第 4 个分量 w 是 alpha，前三个是 r/g/b。
    let mut argb = 0;
    let shifts = [16, 8, 0, 24];
    for (value, shift) in values.iter().zip(shifts) {
        let channel = ((number(value)? as f32) * 255.0).floor() as i32;
        argb |= (channel & 0xff) << shift;
    }
    Some(argb)
}

fn float(entries: &[(String, Tag)], name: &str) -> Option<f32> {
    number(field(entries, name)?).map(|value| value as f32)
}

fn int(entries: &[(String, Tag)], name: &str) -> Option<i32> {
    int_in(field(entries, name)?)
}

fn int_in(tag: &Tag) -> Option<i32> {
    match tag {
        Tag::Byte(value) => Some(i32::from(*value)),
        Tag::Short(value) => Some(i32::from(*value)),
        Tag::Int(value) => Some(*value),
        Tag::Long(value) => i32::try_from(*value).ok(),
        Tag::Float(value) => Some(*value as i32),
        Tag::Double(value) => Some(*value as i32),
        _ => None,
    }
}

fn number(tag: &Tag) -> Option<f64> {
    match tag {
        Tag::Byte(value) => Some(f64::from(*value)),
        Tag::Short(value) => Some(f64::from(*value)),
        Tag::Int(value) => Some(f64::from(*value)),
        Tag::Long(value) => Some(*value as f64),
        Tag::Float(value) => Some(f64::from(*value)),
        Tag::Double(value) => Some(*value),
        _ => None,
    }
}

fn compound(tag: &Tag) -> Result<&[(String, Tag)], String> {
    match tag {
        Tag::Compound(entries) => Ok(entries),
        _ => Err("expected a compound".into()),
    }
}

fn field<'a>(entries: &'a [(String, Tag)], name: &str) -> Option<&'a Tag> {
    entries
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}
