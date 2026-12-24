//! 官方 `ComponentSerialization.CODEC` 的解码和重编码。
//!
//! 解出来的值按 `Codec` 再写回去：丢掉不认识的键，默认值不写，布尔写成字节，
//! 没有样式的纯文本塌成字符串。键序是声明顺序放进新的 `HashMap` 之后的桶序。
//!
//! Decode and re-encode `ComponentSerialization.CODEC`. Unknown keys are dropped,
//! defaults are omitted, booleans become bytes, and plain text with an empty style
//! collapses to a string. Keys are emitted in Java `HashMap` bucket order.

use mc_bamboo_data::component_registries::registry_names::ENTITY_TYPE;
use mc_bamboo_nbt::Tag;
use uuid::Uuid;

use super::{
    archive::{
        self,
        read::{self, identifier},
        stack::{decode_template_tag, encode_template_tag},
    },
    dialog,
    java_hash::{hash_order, iteration_order},
    nbt_path, selector,
    syntax::block_pos,
    value::{GameProfile, PartialProfile, ResolvableProfile},
};
use crate::{codec::DecodeError, text::is_allowed_chat_character};

const MAX_DEPTH: u32 = 512;
const COLORS: [&str; 16] = [
    "black",
    "dark_blue",
    "dark_green",
    "dark_aqua",
    "dark_red",
    "dark_purple",
    "gold",
    "gray",
    "dark_gray",
    "blue",
    "green",
    "aqua",
    "red",
    "light_purple",
    "yellow",
    "white",
];

/// 把一段文本解出来，再写成官方 `Codec` 会写出的标签。
///
/// Decode one component and write the tag the official codec would emit.
pub(crate) fn canonical(tag: &Tag, depth: u32) -> Result<Tag, DecodeError> {
    canonical_with_dynamic(tag, depth, &mut false)
}

/// 解码时顺手记下要从世界查询的组件，不再扫描已经规整的静态文字。
///
/// Record world-dependent contents during decoding without a second walk of static text.
pub(super) fn canonical_with_dynamic(
    tag: &Tag,
    depth: u32,
    dynamic: &mut bool,
) -> Result<Tag, DecodeError> {
    crate::stack_hop::guard(|| {
        if depth >= MAX_DEPTH {
            return Err(bad("nested too deep"));
        }
        Ok(encode(decode(tag, depth, dynamic)?))
    })
}

/// 官方 `Style.Serializer.CODEC`：单独一份样式，解出来再写回去。
///
/// Official `Style.Serializer.CODEC`: decode a standalone style and write it back.
pub(super) fn canonical_style(tag: &Tag) -> Result<Tag, DecodeError> {
    let Tag::Compound(entries) = tag else {
        return Err(bad("style must be a compound"));
    };
    Ok(finish(style(entries, 0, &mut false)?))
}

/// `show_item` 和对话框里的物品，按 `ItemStackTemplate.MAP_CODEC` 重写。
///
/// An item inside `show_item` or a dialog, rewritten through `ItemStackTemplate.MAP_CODEC`.
pub(crate) fn item_template(tag: &Tag) -> Result<Tag, DecodeError> {
    let template = decode_template_tag(tag).map_err(|_| bad("show_item is not an item"))?;
    let encoded = encode_template_tag(&template).map_err(|_| bad("show_item is not an item"))?;
    Ok(hash_order(encoded))
}

struct Piece {
    content: Vec<(String, Tag)>,
    extra: Vec<Tag>,
    style: Vec<(String, Tag)>,
}

fn decode(tag: &Tag, depth: u32, dynamic: &mut bool) -> Result<Piece, DecodeError> {
    crate::stack_hop::guard(|| decode_frame(tag, depth, dynamic))
}

fn decode_frame(tag: &Tag, depth: u32, dynamic: &mut bool) -> Result<Piece, DecodeError> {
    match tag {
        Tag::String(text) => Ok(Piece {
            content: vec![("text".to_owned(), Tag::String(text.clone()))],
            extra: Vec::new(),
            style: Vec::new(),
        }),
        Tag::List(items) if !items.is_empty() => {
            let mut parts = Vec::with_capacity(items.len());
            for item in items {
                parts.push(decode(item, depth + 1, dynamic)?);
            }
            let mut first = parts.remove(0);
            for rest in parts {
                first.extra.push(encode(rest));
            }
            Ok(first)
        }
        Tag::List(_) => Err(bad("empty component list")),
        Tag::Compound(entries) => decode_compound(entries, depth, dynamic),
        _ => Err(bad("not a string, list or compound")),
    }
}

/// 命令需要显示各候选解码器的失败原因。只在普通解码失败后构造诊断。
/// Commands display errors from each alternative. Build them only after decoding fails.
#[cold]
pub(super) fn diagnostic(tag: &Tag, error: DecodeError, depth: u32) -> String {
    let DecodeError::InvalidTextComponent(reason) = error else {
        return error.to_string();
    };
    if depth >= MAX_DEPTH {
        return reason.to_owned();
    }
    let map = match tag {
        Tag::Compound(entries) => {
            let kind = field(entries, "type");
            if let Some(extra) = field(entries, "extra")
                && decode_content(entries, depth, &mut false).is_ok()
            {
                let detail = list_error(extra, depth);
                if !detail.is_empty() {
                    return detail;
                }
            }
            match reason {
                "type must be a string" => "Not a string".to_owned(),
                "unknown content type" => match kind {
                    Some(Tag::String(name)) => format!("Unknown element id: {name}"),
                    _ => "Not a string".to_owned(),
                },
                "no matching content type" => "No matching codec found".to_owned(),
                "missing string field" => {
                    let Some(Tag::String(name)) = kind else {
                        return field_error(entries, reason);
                    };
                    let key = match name.as_str() {
                        "translatable" => "translate",
                        "text" | "keybind" | "selector" | "nbt" => name.as_str(),
                        _ => return field_error(entries, reason),
                    };
                    if field(entries, key).is_none() {
                        format!("No key {key} in MapLike[{}]", tag.to_snbt())
                    } else {
                        "Not a string".to_owned()
                    }
                }
                _ => return field_error(entries, reason),
            }
        }
        _ => format!("Not a map: {}", tag.to_snbt()),
    };
    let list = list_error(tag, depth);
    format!(
        "Failed to parse either. First: Failed to parse either. First: Not a string; Second: {list}; Second: {map}"
    )
}

fn field_error(entries: &[(String, Tag)], reason: &str) -> String {
    match (reason, field(entries, "color")) {
        ("color must be a string", _) => "Not a string".to_owned(),
        ("style flag must be a number", _) => "Not a number".to_owned(),
        ("invalid color name", Some(Tag::String(color))) => format!("Invalid color name: {color}"),
        ("invalid color value", Some(Tag::String(color))) => {
            format!("Invalid color value: {color}")
        }
        ("color value out of range", Some(Tag::String(color))) => {
            format!("Color value out of range: {color}")
        }
        _ => reason.to_owned(),
    }
}

fn list_error(tag: &Tag, depth: u32) -> String {
    let Tag::List(items) = tag else {
        return format!("Not a list: {}", tag.to_snbt());
    };
    let mut messages = Vec::new();
    for item in items {
        if let Err(error) = decode(item, depth + 1, &mut false) {
            messages.push(crate::stack_hop::guard(|| {
                diagnostic(item, error, depth + 1)
            }));
        }
    }
    if messages.len() == items.len() {
        messages.push("List must have contents".to_owned());
    }
    messages.join("; ")
}

fn encode(piece: Piece) -> Tag {
    let plain = matches!(piece.content.as_slice(), [(key, Tag::String(_))] if key == "text")
        && piece.extra.is_empty()
        && piece.style.is_empty();
    if plain {
        return piece.content.into_iter().next().unwrap().1;
    }
    let mut fields = piece.content;
    if !piece.extra.is_empty() {
        fields.push(("extra".to_owned(), Tag::List(piece.extra)));
    }
    fields.extend(piece.style);
    finish(fields)
}

fn decode_content(
    entries: &[(String, Tag)],
    depth: u32,
    dynamic: &mut bool,
) -> Result<Vec<(String, Tag)>, DecodeError> {
    match field(entries, "type") {
        Some(Tag::String(kind)) => decode_typed(kind, entries, depth, dynamic),
        Some(_) => Err(bad("type must be a string")),
        None => decode_fuzzy(entries, depth, dynamic),
    }
}

fn decode_compound(
    entries: &[(String, Tag)],
    depth: u32,
    dynamic: &mut bool,
) -> Result<Piece, DecodeError> {
    let content = decode_content(entries, depth, dynamic)?;
    let extra = match field(entries, "extra") {
        Some(Tag::List(items)) if !items.is_empty() => items
            .iter()
            .map(|item| canonical_with_dynamic(item, depth + 1, dynamic))
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err(bad("extra must be a non-empty component list")),
        None => Vec::new(),
    };
    Ok(Piece {
        content,
        extra,
        style: style(entries, depth, dynamic)?,
    })
}

fn decode_typed(
    kind: &str,
    entries: &[(String, Tag)],
    depth: u32,
    dynamic: &mut bool,
) -> Result<Vec<(String, Tag)>, DecodeError> {
    match kind {
        "text" | "translatable" | "keybind" | "score" | "selector" | "nbt" | "object" => {
            content(kind, entries, depth, dynamic)
        }
        _ => Err(bad("unknown content type")),
    }
}

fn decode_fuzzy(
    entries: &[(String, Tag)],
    depth: u32,
    dynamic: &mut bool,
) -> Result<Vec<(String, Tag)>, DecodeError> {
    for kind in [
        "text",
        "translatable",
        "keybind",
        "score",
        "selector",
        "nbt",
        "object",
    ] {
        let mut children_dynamic = false;
        if let Ok(fields) = content(kind, entries, depth, &mut children_dynamic) {
            *dynamic |= children_dynamic;
            return Ok(fields);
        }
    }
    Err(bad("no matching content type"))
}

fn content(
    kind: &str,
    entries: &[(String, Tag)],
    depth: u32,
    dynamic: &mut bool,
) -> Result<Vec<(String, Tag)>, DecodeError> {
    match kind {
        "text" => Ok(vec![(
            "text".to_owned(),
            Tag::String(string_field(entries, "text")?),
        )]),
        "translatable" => translatable(entries, depth, dynamic),
        "keybind" => Ok(vec![(
            "keybind".to_owned(),
            Tag::String(string_field(entries, "keybind")?),
        )]),
        "score" => {
            let value = score(entries)?;
            *dynamic |= depth <= 100;
            Ok(value)
        }
        "selector" => {
            let value = selector_content(entries, depth)?;
            *dynamic |= depth <= 100;
            Ok(value)
        }
        "nbt" => {
            let value = nbt_content(entries, depth)?;
            *dynamic |= depth <= 100;
            Ok(value)
        }
        "object" => object_content(entries, depth, dynamic),
        _ => Err(bad("unknown content type")),
    }
}

fn translatable(
    entries: &[(String, Tag)],
    depth: u32,
    dynamic: &mut bool,
) -> Result<Vec<(String, Tag)>, DecodeError> {
    let mut fields = vec![(
        "translate".to_owned(),
        Tag::String(string_field(entries, "translate")?),
    )];
    if let Some(Tag::String(fallback)) = field(entries, "fallback") {
        fields.push(("fallback".to_owned(), Tag::String(fallback.clone())));
    }
    if let Some(with) = field(entries, "with") {
        fields.push(("with".to_owned(), arguments(with, depth, dynamic)?));
    }
    Ok(fields)
}

fn arguments(tag: &Tag, depth: u32, dynamic: &mut bool) -> Result<Tag, DecodeError> {
    let items = read::list(tag).map_err(|_| bad("with must be a list"))?;
    let mut values = Vec::with_capacity(items.len());
    for item in items {
        values.push(argument(&item, depth, dynamic)?);
    }
    Ok(Tag::List(values))
}

fn argument(tag: &Tag, depth: u32, dynamic: &mut bool) -> Result<Tag, DecodeError> {
    if is_number(tag) || matches!(tag, Tag::String(_)) {
        return Ok(tag.clone());
    }
    let encoded = canonical_with_dynamic(tag, depth + 1, dynamic)?;
    Ok(encoded)
}

fn score(entries: &[(String, Tag)]) -> Result<Vec<(String, Tag)>, DecodeError> {
    let Some(Tag::Compound(score)) = field(entries, "score") else {
        return Err(bad("score must be a compound"));
    };
    let name = string_field(score, "name")?;
    let objective = string_field(score, "objective")?;
    Ok(vec![(
        "score".to_owned(),
        finish(vec![
            ("name".to_owned(), Tag::String(name)),
            ("objective".to_owned(), Tag::String(objective)),
        ]),
    )])
}

fn selector_content(
    entries: &[(String, Tag)],
    depth: u32,
) -> Result<Vec<(String, Tag)>, DecodeError> {
    let selector = string_field(entries, "selector")?;
    if !selector::parse(&selector) {
        return Err(bad("selector is invalid"));
    }
    let mut fields = vec![("selector".to_owned(), Tag::String(selector))];
    if let Some(separator) = field(entries, "separator") {
        fields.push(("separator".to_owned(), canonical(separator, depth + 1)?));
    }
    Ok(fields)
}

fn nbt_content(entries: &[(String, Tag)], depth: u32) -> Result<Vec<(String, Tag)>, DecodeError> {
    let path = string_field(entries, "nbt")?;
    if !nbt_path::parse(&path) {
        return Err(bad("nbt path is invalid"));
    }
    let interpret = lenient_bool(field(entries, "interpret"));
    let plain = lenient_bool(field(entries, "plain"));
    if interpret && plain {
        return Err(bad("interpret and plain cannot both be set"));
    }
    let mut fields = vec![("nbt".to_owned(), Tag::String(path))];
    if interpret {
        fields.push(("interpret".to_owned(), Tag::Byte(1)));
    }
    if plain {
        fields.push(("plain".to_owned(), Tag::Byte(1)));
    }
    if let Some(separator) = field(entries, "separator")
        && let Ok(separator) = canonical(separator, depth + 1)
    {
        fields.push(("separator".to_owned(), separator));
    }
    fields.extend(data_source(entries)?);
    Ok(fields)
}

fn data_source(entries: &[(String, Tag)]) -> Result<Vec<(String, Tag)>, DecodeError> {
    let source = field(entries, "source").and_then(|tag| match tag {
        Tag::String(value) => Some(value.as_str()),
        _ => None,
    });
    let try_entity = source.is_none() || source == Some("entity");
    let try_block = source.is_none() || source == Some("block");
    let try_storage = source.is_none() || source == Some("storage");
    if try_entity
        && let Some(entity) = string_field_opt(entries, "entity")
        && selector::parse(&entity)
    {
        return Ok(vec![("entity".to_owned(), Tag::String(entity))]);
    }
    if try_block
        && let Some(block) = string_field_opt(entries, "block")
        && block_pos(&block)
    {
        return Ok(vec![("block".to_owned(), Tag::String(block))]);
    }
    if try_storage
        && let Some(storage) = string_field_opt(entries, "storage")
        && let Ok(storage) = identifier(&Tag::String(storage))
    {
        return Ok(vec![("storage".to_owned(), Tag::String(storage))]);
    }
    if source.is_some() {
        return Err(bad("unknown data source"));
    }
    Err(bad("nbt content needs a data source"))
}

fn object_content(
    entries: &[(String, Tag)],
    depth: u32,
    dynamic: &mut bool,
) -> Result<Vec<(String, Tag)>, DecodeError> {
    let object = field(entries, "object").and_then(|tag| match tag {
        Tag::String(value) => Some(value.as_str()),
        _ => None,
    });
    let mut fields = if object.is_none() || object == Some("atlas") {
        match atlas(entries) {
            Some(atlas) => atlas,
            None if object == Some("atlas") => return Err(bad("atlas sprite is invalid")),
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };
    if fields.is_empty() && (object.is_none() || object == Some("player")) {
        fields = player(entries)?;
    }
    if fields.is_empty() {
        return Err(bad("object content needs an object info"));
    }
    if let Some(fallback) = field(entries, "fallback") {
        fields.push((
            "fallback".to_owned(),
            canonical_with_dynamic(fallback, depth + 1, dynamic)?,
        ));
    }
    Ok(fields)
}

fn atlas(entries: &[(String, Tag)]) -> Option<Vec<(String, Tag)>> {
    let sprite = identifier(field(entries, "sprite")?).ok()?;
    let atlas = match field(entries, "atlas") {
        Some(tag) => identifier(tag).ok()?,
        None => "minecraft:blocks".to_owned(),
    };
    let mut fields = Vec::new();
    if atlas != "minecraft:blocks" {
        fields.push(("atlas".to_owned(), Tag::String(atlas)));
    }
    fields.push(("sprite".to_owned(), Tag::String(sprite)));
    Some(fields)
}

fn player(entries: &[(String, Tag)]) -> Result<Vec<(String, Tag)>, DecodeError> {
    let Some(profile) = field(entries, "player") else {
        return Ok(Vec::new());
    };
    let decoded =
        archive::decode_profile_tag(profile).map_err(|_| bad("player profile is invalid"))?;
    let mut fields = vec![("player".to_owned(), profile_tag(&decoded))];
    if field(entries, "hat").is_some() {
        let hat = read::bool_value(field(entries, "hat").unwrap())
            .map_err(|_| bad("hat must be a number"))?;
        if !hat {
            fields.push(("hat".to_owned(), Tag::Byte(0)));
        }
    }
    Ok(fields)
}

fn profile_tag(profile: &ResolvableProfile) -> Tag {
    let mut fields = Vec::new();
    match &profile.profile {
        Ok(GameProfile {
            id,
            name,
            properties,
        }) => {
            fields.push(("id".to_owned(), uuid_ints(*id)));
            fields.push(("name".to_owned(), Tag::String(name.clone())));
            if !properties.is_empty() {
                fields.push(("properties".to_owned(), properties_tag(properties)));
            }
        }
        Err(PartialProfile {
            name,
            id,
            properties,
        }) => {
            if let Some(name) = name {
                fields.push(("name".to_owned(), Tag::String(name.clone())));
            }
            if let Some(id) = id {
                fields.push(("id".to_owned(), uuid_ints(*id)));
            }
            if !properties.is_empty() {
                fields.push(("properties".to_owned(), properties_tag(properties)));
            }
        }
    }
    if let Some(texture) = &profile.skin_patch.body {
        fields.push(("texture".to_owned(), Tag::String(texture.clone())));
    }
    if let Some(cape) = &profile.skin_patch.cape {
        fields.push(("cape".to_owned(), Tag::String(cape.clone())));
    }
    if let Some(elytra) = &profile.skin_patch.elytra {
        fields.push(("elytra".to_owned(), Tag::String(elytra.clone())));
    }
    if let Some(slim) = profile.skin_patch.slim {
        fields.push((
            "model".to_owned(),
            Tag::String(if slim { "slim" } else { "wide" }.to_owned()),
        ));
    }
    finish(fields)
}

fn properties_tag(properties: &[super::value::Property]) -> Tag {
    Tag::List(
        properties
            .iter()
            .map(|property| {
                let mut fields = vec![
                    ("name".to_owned(), Tag::String(property.name.clone())),
                    ("value".to_owned(), Tag::String(property.value.clone())),
                ];
                if let Some(signature) = &property.signature {
                    fields.push(("signature".to_owned(), Tag::String(signature.clone())));
                }
                finish(fields)
            })
            .collect(),
    )
}

fn style(
    entries: &[(String, Tag)],
    depth: u32,
    dynamic: &mut bool,
) -> Result<Vec<(String, Tag)>, DecodeError> {
    let mut fields = Vec::new();
    if let Some(color) = field(entries, "color") {
        let Tag::String(color) = color else {
            return Err(bad("color must be a string"));
        };
        fields.push(("color".to_owned(), Tag::String(canonical_color(color)?)));
    }
    if let Some(shadow) = field(entries, "shadow_color") {
        fields.push(("shadow_color".to_owned(), Tag::Int(argb(shadow)?)));
    }
    for name in [
        "bold",
        "italic",
        "underlined",
        "strikethrough",
        "obfuscated",
    ] {
        if let Some(flag) = field(entries, name) {
            let value = read::bool_value(flag).map_err(|_| bad("style flag must be a number"))?;
            fields.push((name.to_owned(), Tag::Byte(if value { 1 } else { 0 })));
        }
    }
    if let Some(click) = field(entries, "click_event") {
        fields.push(("click_event".to_owned(), click_event(click, depth)?));
    }
    if let Some(hover) = field(entries, "hover_event") {
        fields.push((
            "hover_event".to_owned(),
            hover_event(hover, depth, dynamic)?,
        ));
    }
    if let Some(insertion) = field(entries, "insertion") {
        let Tag::String(insertion) = insertion else {
            return Err(bad("insertion must be a string"));
        };
        fields.push(("insertion".to_owned(), Tag::String(insertion.clone())));
    }
    if let Some(font) = field(entries, "font") {
        let font = identifier(font).map_err(|_| bad("font is not a resource location"))?;
        fields.push(("font".to_owned(), Tag::String(font)));
    }
    Ok(fields)
}

fn canonical_color(color: &str) -> Result<String, DecodeError> {
    if let Some(hex) = color.strip_prefix('#') {
        let value = i64::from_str_radix(hex, 16).map_err(|_| bad("invalid color value"))?;
        if !(0..=0x00ff_ffff).contains(&value) {
            return Err(bad("color value out of range"));
        }
        return Ok(format!("#{value:06X}"));
    }
    if COLORS.contains(&color) {
        Ok(color.to_owned())
    } else {
        Err(bad("invalid color name"))
    }
}

fn argb(tag: &Tag) -> Result<i32, DecodeError> {
    if is_number(tag) {
        return strict_i32(tag);
    }
    let values =
        read::list(tag).map_err(|_| bad("shadow_color must be a number or four floats"))?;
    if values.len() != 4 || !values.iter().all(is_number) {
        return Err(bad("shadow_color must be a number or four floats"));
    }
    let channel = |tag: &Tag| -> Result<i32, DecodeError> {
        let value =
            read::float(tag).map_err(|_| bad("shadow_color must be a number or four floats"))?;
        Ok(value.mul_add(255.0, 0.0).floor() as i32)
    };
    let red = channel(&values[0])?;
    let green = channel(&values[1])?;
    let blue = channel(&values[2])?;
    let alpha = channel(&values[3])?;
    Ok((alpha & 0xff) << 24 | (red & 0xff) << 16 | (green & 0xff) << 8 | (blue & 0xff))
}

fn click_event(tag: &Tag, depth: u32) -> Result<Tag, DecodeError> {
    let entries = read::compound(tag).map_err(|_| bad("click_event must be a compound"))?;
    let action = string_field(entries, "action")?;
    let mut fields = vec![("action".to_owned(), Tag::String(action.clone()))];
    match action.as_str() {
        "open_url" => fields.push((
            "url".to_owned(),
            Tag::String(dialog_url(string_field(entries, "url")?)?),
        )),
        "run_command" | "suggest_command" => {
            let command = string_field(entries, "command")?;
            if !command.chars().all(is_allowed_chat_character) {
                return Err(bad("disallowed chat character"));
            }
            fields.push(("command".to_owned(), Tag::String(command)));
        }
        "show_dialog" => {
            let dialog = field(entries, "dialog")
                .ok_or_else(|| bad("dialog must be a name or a definition"))?;
            fields.push(("dialog".to_owned(), dialog::rewrite(dialog, depth + 1)?));
        }
        "change_page" => {
            let page = field(entries, "page").ok_or_else(|| bad("page must be a number"))?;
            let page = strict_i32(page)?;
            if page < 1 {
                return Err(bad("page must be positive"));
            }
            fields.push(("page".to_owned(), Tag::Int(page)));
        }
        "copy_to_clipboard" => fields.push((
            "value".to_owned(),
            Tag::String(string_field(entries, "value")?),
        )),
        "custom" => {
            fields.push((
                "id".to_owned(),
                Tag::String(
                    identifier(field(entries, "id").ok_or_else(|| bad("missing id"))?)
                        .map_err(|_| bad("field is not a resource location"))?,
                ),
            ));
            if let Some(payload) = field(entries, "payload") {
                fields.push(("payload".to_owned(), payload.clone()));
            }
        }
        _ => return Err(bad("click event action not allowed")),
    }
    Ok(finish(fields))
}

fn hover_event(tag: &Tag, depth: u32, dynamic: &mut bool) -> Result<Tag, DecodeError> {
    let entries = read::compound(tag).map_err(|_| bad("hover_event must be a compound"))?;
    let action = string_field(entries, "action")?;
    let mut fields = vec![("action".to_owned(), Tag::String(action.clone()))];
    match action.as_str() {
        "show_text" => {
            let value = field(entries, "value").ok_or_else(|| bad("show_text needs a value"))?;
            fields.push((
                "value".to_owned(),
                canonical_with_dynamic(value, depth + 1, dynamic)?,
            ));
        }
        "show_item" => {
            let mut item = Vec::new();
            if let Some(id) = field(entries, "id") {
                item.push(("id".to_owned(), id.clone()));
            }
            if let Some(count) = field(entries, "count") {
                item.push(("count".to_owned(), count.clone()));
            }
            if let Some(components) = field(entries, "components") {
                item.push(("components".to_owned(), components.clone()));
            }
            let encoded = item_template(&Tag::Compound(item))?;
            if let Tag::Compound(parts) = encoded {
                for (key, value) in parts {
                    if key != "action" {
                        fields.push((key, value));
                    }
                }
            }
        }
        "show_entity" => {
            let id = identifier(field(entries, "id").ok_or_else(|| bad("missing id"))?)
                .map_err(|_| bad("field is not a resource location"))?;
            if !ENTITY_TYPE.contains(&id.as_str()) {
                return Err(bad("unknown entity type"));
            }
            let uuid =
                field(entries, "uuid").ok_or_else(|| bad("uuid must be a string or four ints"))?;
            fields.push(("id".to_owned(), Tag::String(id)));
            fields.push(("uuid".to_owned(), uuid_tag(uuid)?));
            if let Some(name) = field(entries, "name") {
                fields.push(("name".to_owned(), canonical(name, depth + 1)?));
            }
        }
        _ => return Err(bad("unknown hover event action")),
    }
    Ok(finish(fields))
}

fn uuid_tag(tag: &Tag) -> Result<Tag, DecodeError> {
    let uuid = match tag {
        Tag::String(text) => {
            Uuid::parse_str(text).map_err(|_| bad("uuid must be a string or four ints"))?
        }
        Tag::IntArray(values) if values.len() == 4 => uuid_from_ints(values),
        // `Codec.INT_STREAM` 也收数字列表；经过 JSON 的文本（战利品表的名字）就是这样。
        // `Codec.INT_STREAM` takes a list of numbers too, which is what text that went through
        // JSON (names from loot tables) holds.
        Tag::List(values) if values.len() == 4 => {
            let ints: Result<Vec<i32>, _> = values.iter().map(strict_i32).collect();
            uuid_from_ints(&ints.map_err(|_| bad("uuid must be a string or four ints"))?)
        }
        _ => return Err(bad("uuid must be a string or four ints")),
    };
    Ok(uuid_ints(uuid))
}

fn uuid_ints(uuid: Uuid) -> Tag {
    let (most, least) = uuid.as_u64_pair();
    Tag::IntArray(vec![
        (most >> 32) as i32,
        most as i32,
        (least >> 32) as i32,
        least as i32,
    ])
}

fn uuid_from_ints(values: &[i32]) -> Uuid {
    let most = ((values[0] as u32 as u64) << 32) | values[1] as u32 as u64;
    let least = ((values[2] as u32 as u64) << 32) | values[3] as u32 as u64;
    Uuid::from_u64_pair(most, least)
}

fn dialog_url(url: String) -> Result<String, DecodeError> {
    super::uri::check(&url).map_err(bad)?;
    Ok(url)
}

fn strict_i32(tag: &Tag) -> Result<i32, DecodeError> {
    if !is_number(tag) {
        return Err(bad("expected a number"));
    }
    match tag {
        Tag::Float(value) if !value.is_finite() => return Err(bad("expected a number")),
        Tag::Double(value) if !value.is_finite() => return Err(bad("expected a number")),
        _ => {}
    }
    let value = read::double(tag).map_err(|_| bad("expected a number"))?;
    if !(i32::MIN as f64..=i32::MAX as f64).contains(&value) {
        return Err(bad("number is out of range"));
    }
    Ok(value as i32)
}

fn lenient_bool(tag: Option<&Tag>) -> bool {
    tag.and_then(|tag| read::bool_value(tag).ok())
        .unwrap_or(false)
}

fn string_field(entries: &[(String, Tag)], name: &str) -> Result<String, DecodeError> {
    match field(entries, name) {
        Some(Tag::String(value)) => Ok(value.clone()),
        _ => Err(bad("missing string field")),
    }
}

fn string_field_opt(entries: &[(String, Tag)], name: &str) -> Option<String> {
    match field(entries, name) {
        Some(Tag::String(value)) => Some(value.clone()),
        _ => None,
    }
}

fn field<'a>(entries: &'a [(String, Tag)], name: &str) -> Option<&'a Tag> {
    entries
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

fn is_number(tag: &Tag) -> bool {
    matches!(
        tag,
        Tag::Byte(_) | Tag::Short(_) | Tag::Int(_) | Tag::Long(_) | Tag::Float(_) | Tag::Double(_)
    )
}

fn finish(fields: Vec<(String, Tag)>) -> Tag {
    // 把条目搬进新顺序。克隆后再丢掉会按层递归 `Drop`，512 层把栈打穿。
    //
    // Move entries into the new order. Cloning and then dropping recurses per
    // level, and 512 levels overflow the stack.
    let keys: Vec<String> = fields.iter().map(|(key, _)| key.clone()).collect();
    let order = iteration_order(&keys);
    let mut fields: Vec<Option<(String, Tag)>> = fields.into_iter().map(Some).collect();
    Tag::Compound(
        order
            .into_iter()
            .map(|index| fields[index].take().expect("key is ordered once"))
            .collect(),
    )
}

fn bad(reason: &'static str) -> DecodeError {
    DecodeError::InvalidTextComponent(reason)
}
