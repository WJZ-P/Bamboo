//! 装饰实体（展示实体、交互实体、标记）和坐垫的存档：`Entity.saveWithoutId` 里生物以外
//! 很少写的那几项公共键，加上 `Display` / `Interaction` / `Cushion` 的
//! `addAdditionalSaveData` / `readAdditionalSaveData`。
//!
//! Saves of decor entities (displays, interactions, markers) and cushions: the
//! common `Entity.saveWithoutId` keys other non-mobs rarely write, plus the
//! `Display` / `Interaction` / `Cushion` additional save data.

use mc_bamboo_core::BlockPos;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::components::{archive::slots, text::checked_component};

use super::{arrow::uuid_from, put, tag, uuid_tag};
use crate::{
    BlockState,
    archive::tag::{Error, Result},
    entity::{
        cushion::{Cushion, DYE_COLOR_NAMES},
        decor::{
            BILLBOARD_NAMES, Decor, DecorKind, DisplayCommon, EntityBase,
            ITEM_DISPLAY_CONTEXT_NAMES, InteractionData, PlayerAction, TextData, Transformation,
        },
    },
};

/// `ComponentSerialization.CODEC` 读一个文本组件，解不开就当没有。
///
/// Read a component through `ComponentSerialization.CODEC`; undecodable means absent.
fn component(value: &Tag) -> Option<Tag> {
    checked_component(value).map(|component| component.tag().clone())
}

/// `Entity.load` 里这几种实体自己记的公共键。
///
/// The common `Entity.load` keys these entities keep themselves.
pub(super) fn read_base(input: &Tag) -> EntityBase {
    EntityBase {
        uuid: uuid_from(input, "UUID").unwrap_or([0; 16]),
        custom_name: tag::field(input, "CustomName").and_then(component),
        custom_name_visible: tag::bool_or(input, "CustomNameVisible", false),
        silent: tag::bool_or(input, "Silent", false),
        no_gravity: tag::bool_or(input, "NoGravity", false),
        glowing: tag::bool_or(input, "Glowing", false),
        invulnerable: tag::bool_or(input, "Invulnerable", false),
        has_visual_fire: tag::bool_or(input, "HasVisualFire", false),
        ticks_frozen: tag::int_or(input, "TicksFrozen", 0),
        air: tag::int_or(input, "Air", crate::entity::decor::DEFAULT_AIR),
        // `CustomData.CODEC`：只认复合标签，空的等于没有。
        // `CustomData.CODEC`: compounds only; an empty one equals none.
        custom_data: match tag::field(input, "data") {
            Some(data @ Tag::Compound(entries)) if !entries.is_empty() => Some(data.clone()),
            _ => None,
        },
    }
}

/// `Entity.saveWithoutId` 在 `UUID` 之后、`Tags` 之前的可选键。
///
/// The optional `Entity.saveWithoutId` keys between `UUID` and `Tags`.
pub(super) fn write_base_optional(base: &EntityBase, out: &mut Vec<(String, Tag)>) {
    if let Some(name) = &base.custom_name {
        put(out, "CustomName", name.clone());
    }
    if base.custom_name_visible {
        put(out, "CustomNameVisible", Tag::Byte(1));
    }
    if base.silent {
        put(out, "Silent", Tag::Byte(1));
    }
    if base.no_gravity {
        put(out, "NoGravity", Tag::Byte(1));
    }
    if base.glowing {
        put(out, "Glowing", Tag::Byte(1));
    }
    if base.ticks_frozen > 0 {
        put(out, "TicksFrozen", Tag::Int(base.ticks_frozen));
    }
    if base.has_visual_fire {
        put(out, "HasVisualFire", Tag::Byte(1));
    }
}

/// `Entity.saveWithoutId` 在 `Tags` 之后的 `data`。
///
/// The `data` key after `Tags`.
pub(super) fn write_custom_data(base: &EntityBase, out: &mut Vec<(String, Tag)>) {
    if let Some(data) = &base.custom_data {
        put(out, "data", data.clone());
    }
}

/// `ExtraCodecs.VECTOR3F`：恰好三个数的列表（数组也行，`NbtOps` 都能流式读）。
///
/// `ExtraCodecs.VECTOR3F`: a list of exactly three numbers.
fn floats<const N: usize>(value: &Tag) -> Option<[f32; N]> {
    let numbers: Vec<f32> = match value {
        Tag::List(values) => values
            .iter()
            .map(|value| tag::java_f32(value).ok())
            .collect::<Option<_>>()?,
        Tag::ByteArray(values) => values.iter().map(|&value| f32::from(value)).collect(),
        Tag::IntArray(values) => values.iter().map(|&value| value as f32).collect(),
        Tag::LongArray(values) => values.iter().map(|&value| value as f32).collect(),
        _ => return None,
    };
    numbers.try_into().ok()
}

/// `Quaternionf.normalize()`（JOML 不开 FMA：`x*x + (y*y + (z*z + w*w))`，
/// `invsqrt = 1 / (float) sqrt(double)`）。
///
/// `Quaternionf.normalize()` as JOML computes it without FMA.
fn normalize([x, y, z, w]: [f32; 4]) -> [f32; 4] {
    let norm = x * x + (y * y + (z * z + w * w));
    let inverse = 1.0 / (f64::from(norm).sqrt() as f32);
    [x * inverse, y * inverse, z * inverse, w * inverse]
}

/// JOML `Math.cosFromSin(sin, angle)`：开方再按角所在的半圈定符号。
///
/// JOML `Math.cosFromSin(sin, angle)`.
fn cos_from_sin(sin: f32, angle: f32) -> f32 {
    let cos = (f64::from(1.0 - sin * sin).sqrt()) as f32;
    let shifted = angle + std::f32::consts::FRAC_PI_2;
    let turn = 6.283_185_5_f32;
    let mut b = shifted - (shifted / turn) as i32 as f32 * turn;
    if f64::from(b) < 0.0 {
        b += turn;
    }
    if b >= std::f32::consts::PI { -cos } else { cos }
}

/// `ExtraCodecs.QUATERNIONF`：四个数（读完归一化），或者 `{angle, axis}`（`AxisAngle4f` 转
/// 四元数，不归一化）。
///
/// `ExtraCodecs.QUATERNIONF`: four numbers (normalized), or `{angle, axis}`
/// converted through `AxisAngle4f` (not normalized).
fn quaternion(value: &Tag) -> Option<[f32; 4]> {
    if let Some(components) = floats::<4>(value) {
        return Some(normalize(components));
    }
    let angle = tag::java_f32(tag::field(value, "angle")?).ok()?;
    let [x, y, z] = floats::<3>(tag::field(value, "axis")?)?;
    let turn = 6.283_185_5_f32;
    // `AxisAngle4f(angle, x, y, z)`：角度先折进 `[0, 2π)`。
    // `AxisAngle4f(angle, x, y, z)` folds the angle into `[0, 2π)` first.
    let angle = if f64::from(angle) < 0.0 {
        turn + angle % turn
    } else {
        angle
    } % turn;
    let half = angle * 0.5;
    let sin = (f64::from(half).sin()) as f32;
    let cos = cos_from_sin(sin, half);
    Some([x * sin, y * sin, z * sin, cos])
}

/// `Transformation.EXTENDED_CODEC`：四项都要有（`fieldOf`），解不开时官方再试 16 个数的
/// 矩阵；矩阵形式要做 SVD 分解，这里不支持，和解不开一样落回单位变换。
///
/// `Transformation.EXTENDED_CODEC`: all four fields are required; the 16-number
/// matrix alternative needs an SVD decomposition, unsupported here, which falls
/// back to the identity like an undecodable value.
fn transformation(value: &Tag) -> Option<Transformation> {
    Some(Transformation {
        translation: floats::<3>(tag::field(value, "translation")?)?,
        left_rotation: quaternion(tag::field(value, "left_rotation")?)?,
        scale: floats::<3>(tag::field(value, "scale")?)?,
        right_rotation: quaternion(tag::field(value, "right_rotation")?)?,
    })
}

fn float_list(values: &[f32]) -> Tag {
    Tag::List(values.iter().map(|&value| Tag::Float(value)).collect())
}

/// `StringRepresentable` 枚举的存档名查 ID；不认识就是 `None`（官方读不出，用缺省值）。
///
/// Look up a `StringRepresentable` save name; unknown names read as absent.
fn enum_id(input: &Tag, key: &str, names: &[&str]) -> Option<u8> {
    let name = tag::string_or(input, key)?;
    names
        .iter()
        .position(|known| *known == name)
        .map(|id| id as u8)
}

fn read_display(input: &Tag) -> DisplayCommon {
    let defaults = DisplayCommon::default();
    DisplayCommon {
        transformation: tag::field(input, "transformation")
            .and_then(transformation)
            .unwrap_or(Transformation::IDENTITY),
        interpolation_duration: tag::int_or(input, "interpolation_duration", 0),
        interpolation_start: tag::int_or(input, "start_interpolation", 0),
        teleport_duration: tag::int_or(input, "teleport_duration", 0).clamp(0, 59),
        billboard: enum_id(input, "billboard", &BILLBOARD_NAMES).unwrap_or(0),
        view_range: tag::float_or(input, "view_range", defaults.view_range),
        shadow_radius: tag::float_or(input, "shadow_radius", defaults.shadow_radius),
        shadow_strength: tag::float_or(input, "shadow_strength", defaults.shadow_strength),
        width: tag::float_or(input, "width", defaults.width),
        height: tag::float_or(input, "height", defaults.height),
        glow_color: tag::int_or(input, "glow_color_override", -1),
        // `Brightness.CODEC`：`block` / `sky` 两项都要在 0..=15 里，打包成 `block << 4 | sky << 20`。
        // `Brightness.CODEC`: both `block` and `sky` in 0..=15, packed as
        // `block << 4 | sky << 20`.
        brightness: tag::field(input, "brightness")
            .and_then(|value| {
                let block = tag::java_i32(tag::field(value, "block")?).ok()?;
                let sky = tag::java_i32(tag::field(value, "sky")?).ok()?;
                ((0..=15).contains(&block) && (0..=15).contains(&sky))
                    .then_some(block << 4 | sky << 20)
            })
            .unwrap_or(-1),
    }
}

fn write_display(display: &DisplayCommon, out: &mut Vec<(String, Tag)>) {
    let transformation = display.transformation;
    put(
        out,
        "transformation",
        Tag::Compound(vec![
            (
                "translation".to_owned(),
                float_list(&transformation.translation),
            ),
            (
                "left_rotation".to_owned(),
                float_list(&transformation.left_rotation),
            ),
            ("scale".to_owned(), float_list(&transformation.scale)),
            (
                "right_rotation".to_owned(),
                float_list(&transformation.right_rotation),
            ),
        ]),
    );
    put(
        out,
        "billboard",
        Tag::String(BILLBOARD_NAMES[usize::from(display.billboard) % 4].to_owned()),
    );
    put(
        out,
        "interpolation_duration",
        Tag::Int(display.interpolation_duration),
    );
    put(
        out,
        "teleport_duration",
        Tag::Int(display.teleport_duration),
    );
    put(out, "view_range", Tag::Float(display.view_range));
    put(out, "shadow_radius", Tag::Float(display.shadow_radius));
    put(out, "shadow_strength", Tag::Float(display.shadow_strength));
    put(out, "width", Tag::Float(display.width));
    put(out, "height", Tag::Float(display.height));
    put(out, "glow_color_override", Tag::Int(display.glow_color));
    if display.brightness != -1 {
        put(
            out,
            "brightness",
            Tag::Compound(vec![
                ("block".to_owned(), Tag::Int(display.brightness >> 4 & 15)),
                ("sky".to_owned(), Tag::Int(display.brightness >> 20 & 15)),
            ]),
        );
    }
}

fn read_player_action(input: &Tag, key: &str) -> Option<PlayerAction> {
    let value = tag::field(input, key)?;
    let player = uuid_from(value, "player")?;
    let timestamp = tag::java_i64(tag::field(value, "timestamp")?).ok()?;
    Some(PlayerAction { player, timestamp })
}

fn write_player_action(action: PlayerAction) -> Tag {
    Tag::Compound(vec![
        ("player".to_owned(), uuid_tag(&action.player)),
        ("timestamp".to_owned(), Tag::Long(action.timestamp)),
    ])
}

/// 读一个装饰实体：`Entity.load` 的公共键加各自的 `readAdditionalSaveData`。`rotation`
/// 是 `Rotation` 的原值，俯仰角照 `setXRot` 取模再夹到 ±90。
///
/// Read a decor entity: the common `Entity.load` keys and each type's
/// `readAdditionalSaveData`. The pitch follows `setXRot`.
pub(super) fn read(input: &Tag, entity_type: i32, rotation: [f32; 2]) -> Option<Decor> {
    let mut decor = Decor::of_type(entity_type)?;
    decor.base = read_base(input);
    decor.x_rot = pitch(rotation[1]);
    match &mut decor.kind {
        DecorKind::Block { display, state } => {
            *display = read_display(input);
            // `BlockState.CODEC` 只认裸注册名或 `{id, properties}`；`Name` / `Properties`
            // 这种旧写法官方读不出来，展示实体就是空气（区块里那条兼容只为 Bamboo 的旧存档）。
            // `BlockState.CODEC` takes a bare name or `{id, properties}`; the legacy
            // `Name` / `Properties` form fails in vanilla and leaves the display as air.
            *state = tag::field(input, "block_state")
                .filter(|value| {
                    !matches!(value, Tag::Compound(_)) || tag::field(value, "id").is_some()
                })
                .and_then(|value| super::tag::decode_block_state(value).ok())
                .unwrap_or(BlockState::AIR);
        }
        DecorKind::Item {
            display,
            stack,
            context,
        } => {
            *display = read_display(input);
            if let Some(item) =
                tag::field(input, "item").and_then(|value| slots::decode_item(value).ok())
            {
                *stack = item;
            }
            *context = enum_id(input, "item_display", &ITEM_DISPLAY_CONTEXT_NAMES).unwrap_or(0);
        }
        DecorKind::Text { display, text } => {
            *display = read_display(input);
            let defaults = TextData::default();
            let mut flags = 0;
            for (key, bit) in [("shadow", 1), ("see_through", 2), ("default_background", 4)] {
                if tag::bool_or(input, key, false) {
                    flags |= bit;
                }
            }
            match tag::string_or(input, "alignment") {
                Some("left") => flags |= 8,
                Some("right") => flags |= 16,
                _ => {}
            }
            *text = TextData {
                text: tag::field(input, "text")
                    .and_then(component)
                    .unwrap_or(defaults.text),
                line_width: tag::int_or(input, "line_width", defaults.line_width),
                background: tag::int_or(input, "background", defaults.background),
                opacity: tag::byte_or(input, "text_opacity", defaults.opacity),
                flags,
            };
        }
        DecorKind::Interaction(data) => {
            *data = InteractionData {
                width: tag::float_or(input, "width", 1.0),
                height: tag::float_or(input, "height", 1.0),
                response: tag::bool_or(input, "response", false),
                attack: read_player_action(input, "attack"),
                interaction: read_player_action(input, "interaction"),
            };
        }
        DecorKind::Marker => {}
    }
    Some(decor)
}

/// 各自的 `addAdditionalSaveData`。
///
/// Each type's `addAdditionalSaveData`.
pub(super) fn write(decor: &Decor, out: &mut Vec<(String, Tag)>) -> Result<()> {
    match &decor.kind {
        DecorKind::Block { display, state } => {
            write_display(display, out);
            put(out, "block_state", super::tag::encode_block_state(*state));
        }
        DecorKind::Item {
            display,
            stack,
            context,
        } => {
            write_display(display, out);
            if !stack.is_empty() {
                put(
                    out,
                    "item",
                    slots::encode_item(stack).map_err(|error| Error::new(error.to_string()))?,
                );
            }
            put(
                out,
                "item_display",
                Tag::String(
                    ITEM_DISPLAY_CONTEXT_NAMES
                        .get(usize::from(*context))
                        .copied()
                        .unwrap_or("none")
                        .to_owned(),
                ),
            );
        }
        DecorKind::Text { display, text } => {
            write_display(display, out);
            put(out, "text", text.text.clone());
            put(out, "line_width", Tag::Int(text.line_width));
            put(out, "background", Tag::Int(text.background));
            put(out, "text_opacity", Tag::Byte(text.opacity));
            put(out, "shadow", Tag::Byte(i8::from(text.flags & 1 != 0)));
            put(out, "see_through", Tag::Byte(i8::from(text.flags & 2 != 0)));
            put(
                out,
                "default_background",
                Tag::Byte(i8::from(text.flags & 4 != 0)),
            );
            let alignment = if text.flags & 8 != 0 {
                "left"
            } else if text.flags & 16 != 0 {
                "right"
            } else {
                "center"
            };
            put(out, "alignment", Tag::String(alignment.to_owned()));
        }
        DecorKind::Interaction(data) => {
            put(out, "width", Tag::Float(data.width));
            put(out, "height", Tag::Float(data.height));
            if let Some(action) = data.attack {
                put(out, "attack", write_player_action(action));
            }
            if let Some(action) = data.interaction {
                put(out, "interaction", write_player_action(action));
            }
            put(out, "response", Tag::Byte(i8::from(data.response)));
        }
        DecorKind::Marker => {}
    }
    Ok(())
}

/// `Entity.setXRot`：先 `% 360`，再夹到 ±90；不是有限数时保持 0。
///
/// `Entity.setXRot`: `% 360`, then clamped to ±90; non-finite stays 0.
pub(super) fn pitch(value: f32) -> f32 {
    if value.is_finite() {
        (value % 360.0).clamp(-90.0, 90.0)
    } else {
        0.0
    }
}

/// `Entity.load` 末尾 `setRot(yRot % 360, …)`：偏航角取模；不是有限数时保持 0。
///
/// `setRot(yRot % 360, …)` at the end of `Entity.load`; non-finite stays 0.
pub(super) fn yaw(value: f32) -> f32 {
    if value.is_finite() {
        value % 360.0
    } else {
        0.0
    }
}

/// 读坐垫：`BlockAttachedEntity` 的 `block_pos`（要在 `Pos` 所在格 16 格内）和 `color`。
///
/// Read a cushion: `block_pos` (within 16 of the `Pos` cell) and `color`.
pub(super) fn read_cushion(input: &Tag, block_pos: BlockPos) -> Cushion {
    let mut cushion = Cushion::new(block_pos);
    cushion.base = read_base(input);
    cushion.color = enum_id(input, "color", &DYE_COLOR_NAMES).unwrap_or(0);
    cushion
}

/// `Cushion.addAdditionalSaveData`：`block_pos`，再 `color`。
///
/// `Cushion.addAdditionalSaveData`: `block_pos`, then `color`.
pub(super) fn write_cushion(
    cushion: &crate::entity::cushion::CushionPublic,
    out: &mut Vec<(String, Tag)>,
) {
    put(
        out,
        "block_pos",
        Tag::IntArray(vec![cushion.pos.x, cushion.pos.y, cushion.pos.z]),
    );
    put(
        out,
        "color",
        Tag::String(DYE_COLOR_NAMES[usize::from(cushion.color & 15)].to_owned()),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_angle_follows_joml() {
        // 绕 y 轴转 90°：sin(π/4) 与 cos 由 `cosFromSin` 给。
        let value = Tag::Compound(vec![
            ("angle".to_owned(), Tag::Float(std::f32::consts::FRAC_PI_2)),
            (
                "axis".to_owned(),
                Tag::List(vec![Tag::Float(0.0), Tag::Float(1.0), Tag::Float(0.0)]),
            ),
        ]);
        let [x, y, z, w] = quaternion(&value).expect("axis angle");
        assert_eq!((x, z), (0.0, 0.0));
        assert!((y - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        assert!((w - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
    }

    #[test]
    fn component_quaternions_are_normalized() {
        let value = Tag::List(vec![
            Tag::Float(0.0),
            Tag::Float(0.0),
            Tag::Float(0.0),
            Tag::Float(2.0),
        ]);
        assert_eq!(quaternion(&value), Some([0.0, 0.0, 0.0, 1.0]));
    }

    #[test]
    fn a_partial_transformation_falls_back_to_identity() {
        let input = Tag::Compound(vec![(
            "transformation".to_owned(),
            Tag::Compound(vec![(
                "scale".to_owned(),
                Tag::List(vec![Tag::Float(2.0), Tag::Float(2.0), Tag::Float(2.0)]),
            )]),
        )]);
        assert_eq!(
            read_display(&input).transformation,
            Transformation::IDENTITY
        );
    }
}
