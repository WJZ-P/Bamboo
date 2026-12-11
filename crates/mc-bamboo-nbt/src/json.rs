//! JSON 和 NBT 之间按官方 `DynamicOps.convertTo` 的规则互转。
//!
//! 数据包里的 JSON 走 `JsonOps.convertTo(NbtOps, json)`：布尔写成字节，整数取能装下它的
//! 最窄整数标签，小数先试 `float`；方向反过来是 `NbtOps.convertTo(JsonOps, tag)`：
//! 数值都是 JSON 数字，三种数组和列表都是 JSON 数组。
//!
//! Converts between JSON and NBT with the rules of the official `DynamicOps.convertTo`.
//! Data-pack JSON goes through `JsonOps.convertTo(NbtOps, json)`: booleans become bytes,
//! integers take the narrowest integer tag that fits and fractions try `float` first.
//! The other direction is `NbtOps.convertTo(JsonOps, tag)`: every number is a JSON number
//! and the three array tags, like lists, are JSON arrays.

use crate::Tag;
use serde_json::{Map, Number, Value};

/// `long` 能精确表示的浮点范围上界，2^63。
///
/// The exclusive bound of doubles that fit a `long`, 2^63.
const LONG_LIMIT: f64 = 9_223_372_036_854_775_808.0;

/// 官方 `JsonOps.convertTo(NbtOps, json)`。
///
/// 数字先按 `BigDecimal.longValueExact` 试整数（`1.0` 也是整数 1），依次落到
/// byte / short / int / long；不是整数或超出 `long` 时，`(float) d == d` 写 `float`，
/// 否则写 `double`。`null` 官方是 `EndTag`，这里没有这个变体，写成字节 0。
///
/// The official `JsonOps.convertTo(NbtOps, json)`. A number is first tried as an exact
/// `long` (so `1.0` is the integer 1) and narrows to byte, short, int or long. Otherwise
/// it is a `float` when `(float) d == d` and a `double` if not. Vanilla turns `null` into
/// an `EndTag`, which this tag type lacks, so it becomes the byte 0.
pub fn json_to_tag(value: &Value) -> Tag {
    match value {
        Value::Null => Tag::Byte(0),
        Value::Bool(value) => Tag::Byte(i8::from(*value)),
        Value::Number(number) => number_to_tag(number),
        Value::String(value) => Tag::String(value.clone()),
        Value::Array(values) => Tag::List(values.iter().map(json_to_tag).collect()),
        Value::Object(entries) => Tag::Compound(
            entries
                .iter()
                .map(|(name, value)| (name.clone(), json_to_tag(value)))
                .collect(),
        ),
    }
}

/// 解析一段 JSON 文本再按 [`json_to_tag`] 转成 NBT；不是合法 JSON 时是 `None`。
///
/// Parse JSON text and convert it with [`json_to_tag`]; `None` when the text is not valid JSON.
pub fn json_text_to_tag(text: &str) -> Option<Tag> {
    serde_json::from_str::<Value>(text)
        .ok()
        .map(|value| json_to_tag(&value))
}

fn number_to_tag(number: &Number) -> Tag {
    if let Some(value) = number.as_i64() {
        return integer_tag(value);
    }
    let value = number.as_f64().unwrap_or(0.0);
    if value.fract() == 0.0 && (-LONG_LIMIT..LONG_LIMIT).contains(&value) {
        return integer_tag(value as i64);
    }
    let as_float = value as f32;
    if f64::from(as_float) == value {
        Tag::Float(as_float)
    } else {
        Tag::Double(value)
    }
}

fn integer_tag(value: i64) -> Tag {
    if let Ok(value) = i8::try_from(value) {
        Tag::Byte(value)
    } else if let Ok(value) = i16::try_from(value) {
        Tag::Short(value)
    } else if let Ok(value) = i32::try_from(value) {
        Tag::Int(value)
    } else {
        Tag::Long(value)
    }
}

/// 官方 `NbtOps.convertTo(JsonOps, tag)`。字节不会变回布尔：`JsonOps.createByte` 写的是数字。
///
/// The official `NbtOps.convertTo(JsonOps, tag)`. A byte does not turn back into a
/// boolean, because `JsonOps.createByte` writes a number.
pub fn tag_to_json(tag: &Tag) -> Value {
    match tag {
        Tag::Byte(value) => Value::from(*value),
        Tag::Short(value) => Value::from(*value),
        Tag::Int(value) => Value::from(*value),
        Tag::Long(value) => Value::from(*value),
        Tag::Float(value) => Value::from(*value),
        Tag::Double(value) => Value::from(*value),
        Tag::String(value) => Value::String(value.clone()),
        Tag::List(values) => Value::Array(values.iter().map(tag_to_json).collect()),
        Tag::Compound(entries) => Value::Object(
            entries
                .iter()
                .map(|(name, value)| (name.clone(), tag_to_json(value)))
                .collect::<Map<String, Value>>(),
        ),
        Tag::ByteArray(values) => Value::Array(values.iter().map(|v| Value::from(*v)).collect()),
        Tag::IntArray(values) => Value::Array(values.iter().map(|v| Value::from(*v)).collect()),
        Tag::LongArray(values) => Value::Array(values.iter().map(|v| Value::from(*v)).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_take_the_narrowest_tag_like_json_ops() {
        assert_eq!(json_to_tag(&json!(1)), Tag::Byte(1));
        assert_eq!(json_to_tag(&json!(1.0)), Tag::Byte(1));
        assert_eq!(json_to_tag(&json!(300)), Tag::Short(300));
        assert_eq!(json_to_tag(&json!(70000)), Tag::Int(70000));
        assert_eq!(
            json_to_tag(&json!(5_000_000_000_i64)),
            Tag::Long(5_000_000_000)
        );
        assert_eq!(json_to_tag(&json!(0.5)), Tag::Float(0.5));
        assert_eq!(json_to_tag(&json!(0.1)), Tag::Double(0.1));
        assert_eq!(json_to_tag(&json!(1e30)), Tag::Double(1e30));
        assert_eq!(json_to_tag(&json!(true)), Tag::Byte(1));
    }

    #[test]
    fn compounds_and_lists_convert_both_ways() {
        let value = json!({"a": [1, 2], "b": {"c": "x"}});
        let tag = json_to_tag(&value);
        assert_eq!(
            tag,
            Tag::Compound(vec![
                ("a".to_owned(), Tag::List(vec![Tag::Byte(1), Tag::Byte(2)])),
                (
                    "b".to_owned(),
                    Tag::Compound(vec![("c".to_owned(), Tag::String("x".to_owned()))])
                ),
            ])
        );
        assert_eq!(tag_to_json(&tag), value);
        assert_eq!(tag_to_json(&Tag::IntArray(vec![1, 2])), json!([1, 2]));
    }
}
