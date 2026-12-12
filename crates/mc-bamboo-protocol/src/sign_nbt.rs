//! 告示牌方块实体的 NBT：官方 `SignText.DIRECT_CODEC` 和 `SignBlockEntity.loadAdditional` /
//! `saveAdditional`。读盘、`/data block`、重存和区块包共用这一份。
//!
//! The NBT of a sign block entity: vanilla `SignText.DIRECT_CODEC` with
//! `SignBlockEntity.loadAdditional` / `saveAdditional`. Disk loads, `/data block`, resaving
//! and chunk packets share it.

use mc_bamboo_core::sign::{DyeColor, LINES, SignContent, SignText};
use mc_bamboo_nbt::Tag;

/// 一面文字的 NBT，和官方 `SignText.CODEC` 编出来的一样：`messages`、和原文不同时才有的
/// `filtered_messages`、总是写出的 `color` 和 `has_glowing_text`。
///
/// One side of a sign as vanilla `SignText.CODEC` writes it: `messages`, `filtered_messages`
/// only when it differs, then the always-present `color` and `has_glowing_text`.
pub fn sign_text_tag(text: &SignText) -> Tag {
    let mut entries = Vec::with_capacity(4);
    entries.push(("messages".to_owned(), Tag::List(text.messages.to_vec())));
    if let Some(filtered) = &text.filtered {
        entries.push(("filtered_messages".to_owned(), Tag::List(filtered.to_vec())));
    }
    entries.push((
        "color".to_owned(),
        Tag::String(text.color.name().to_owned()),
    ));
    entries.push(("has_glowing_text".to_owned(), Tag::Byte(text.glowing as i8)));
    Tag::Compound(entries)
}

/// 告示牌方块实体条目里的内容，官方 `SignBlockEntity.loadAdditional`：`allow_op_features`、
/// 两面文字和 `is_waxed`。解不开的那一面是空白的。
///
/// `allow_op_features` 为真时官方每一面再过 `resolveLines`：`SignText.asMutable()` 把原文同时
/// 抄成过滤后的那份，所以过滤后的文字丢掉了。展开选择器、计分板和 NBT 那一步这里不做。
///
/// The content of a sign block entity entry, vanilla `SignBlockEntity.loadAdditional`:
/// `allow_op_features`, both sides and `is_waxed`. A side that fails to decode is blank.
/// With `allow_op_features` vanilla also runs each side through `resolveLines`, where
/// `SignText.asMutable()` copies the raw lines over the filtered ones, so the filtered text is
/// lost. Resolving selectors, scores and NBT there is not done here.
pub fn decode_sign_content(tag: &Tag) -> SignContent {
    let mut content = SignContent::BLANK;
    content.allow_op_features = flag(field(tag, "allow_op_features"));
    let side = |key: &str| {
        let text = field(tag, key)
            .and_then(decode_sign_text)
            .unwrap_or(SignText::EMPTY);
        if content.allow_op_features {
            let raw = text.messages.clone();
            text.with_filtered(raw)
        } else {
            text
        }
    };
    content.front = side("front_text");
    content.back = side("back_text");
    content.waxed = flag(field(tag, "is_waxed"));
    content
}

/// 告示牌方块实体的附加字段，官方 `SignBlockEntity.saveAdditional`：`allow_op_features`
/// 只在为真时写。
///
/// The extra fields of a sign block entity, vanilla `SignBlockEntity.saveAdditional`:
/// `allow_op_features` is written only when true.
pub fn sign_content_fields(content: &SignContent) -> Vec<(String, Tag)> {
    let mut entries = Vec::with_capacity(4);
    if content.allow_op_features {
        entries.push(("allow_op_features".to_owned(), Tag::Byte(1)));
    }
    entries.push(("front_text".to_owned(), sign_text_tag(&content.front)));
    entries.push(("back_text".to_owned(), sign_text_tag(&content.back)));
    entries.push(("is_waxed".to_owned(), Tag::Byte(content.waxed as i8)));
    entries
}

/// 官方 `SignText.DIRECT_CODEC` 解一面文字，`TagValueInput.read` 收下局部结果：
/// - `messages` 必填，正好四行，每行过 `ComponentSerialization.CODEC`，不行整面解不开；
/// - `filtered_messages` 是 `lenientOptionalFieldOf`，解不开就当没有；
/// - `color` 和 `has_glowing_text` 是 `optionalAlwaysPresentFieldOf`：没有或解不开都取默认值
///   （解不开时官方记一条序列化错误，局部结果里是默认值）。
///
/// Vanilla `SignText.DIRECT_CODEC` for one side, with `TagValueInput.read` taking the partial
/// result: `messages` is required, exactly four lines, each through
/// `ComponentSerialization.CODEC`, or the side fails; `filtered_messages` is
/// `lenientOptionalFieldOf` and counts as absent when it fails; `color` and `has_glowing_text`
/// are `optionalAlwaysPresentFieldOf`, defaulting when absent or invalid (vanilla logs a
/// serialization error and the partial result holds the default).
pub fn decode_sign_text(tag: &Tag) -> Option<SignText> {
    if !matches!(tag, Tag::Compound(_)) {
        return None;
    }
    let mut text = SignText::EMPTY;
    text.messages = field(tag, "messages").and_then(sign_lines)?;
    if let Some(filtered) = field(tag, "filtered_messages").and_then(sign_lines) {
        text = text.with_filtered(filtered);
    }
    if let Some(Tag::String(name)) = field(tag, "color")
        && let Some(color) = DyeColor::ALL.iter().find(|color| color.name() == name)
    {
        text.color = *color;
    }
    text.glowing = flag(field(tag, "has_glowing_text"));
    Some(text)
}

/// 四行文本组件；哪一行过不了 `ComponentSerialization.CODEC`、或者不是正好四行，就是 `None`。
/// 解出来的是 `Codec` 重新编码的标签，存回去和官方逐字节相同。
///
/// Four text components; `None` when any line fails `ComponentSerialization.CODEC` or there
/// are not exactly four. The lines are what the codec encodes again, so saving them back
/// matches vanilla byte for byte.
fn sign_lines(tag: &Tag) -> Option<[Tag; LINES]> {
    let Tag::List(lines) = tag else {
        return None;
    };
    if lines.len() != LINES {
        return None;
    }
    let mut out = SignText::EMPTY.messages;
    for (slot, line) in out.iter_mut().zip(lines) {
        *slot = crate::components::text::checked_component(line)?.into_tag();
    }
    Some(out)
}

/// `Codec.BOOL` 在 `NbtOps` 上：数字标签取 `byteValue() != 0`，别的标签解不开。
///
/// `Codec.BOOL` over `NbtOps`: a numeric tag reads `byteValue() != 0`; anything else fails.
fn bool_value(tag: &Tag) -> Option<bool> {
    match tag {
        Tag::Byte(value) => Some(*value != 0),
        Tag::Short(value) => Some(*value as i8 != 0),
        Tag::Int(value) => Some(*value as i8 != 0),
        Tag::Long(value) => Some(*value as i8 != 0),
        Tag::Float(value) => Some(*value as i32 as i8 != 0),
        Tag::Double(value) => Some(*value as i32 as i8 != 0),
        _ => None,
    }
}

/// `ValueInput.getBooleanOr(key, false)`：数字标签取 `byteValue() != 0`，别的当假。
///
/// `ValueInput.getBooleanOr(key, false)`: a numeric tag reads `byteValue() != 0`; anything
/// else is false.
fn flag(tag: Option<&Tag>) -> bool {
    tag.and_then(bool_value).unwrap_or(false)
}

/// 复合标签里的键，重复时取最后一个（官方 `CompoundTag` 后写的覆盖先写的）。
///
/// A key of a compound; with duplicates the last wins (a later put overwrites in vanilla).
fn field<'a>(tag: &'a Tag, key: &str) -> Option<&'a Tag> {
    let Tag::Compound(entries) = tag else {
        return None;
    };
    entries
        .iter()
        .rev()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(texts: [&str; 4]) -> Tag {
        Tag::List(
            texts
                .iter()
                .map(|text| Tag::String((*text).to_owned()))
                .collect(),
        )
    }

    /// 带样式和点击事件的行原样留下，过滤后的那份只在不同时写出。
    ///
    /// Styled lines with click events survive, and the filtered copy is written only when it
    /// differs.
    #[test]
    fn styled_lines_and_filtered_messages_round_trip() {
        let styled = Tag::Compound(vec![
            ("text".to_owned(), Tag::String("Go".to_owned())),
            ("color".to_owned(), Tag::String("red".to_owned())),
            ("bold".to_owned(), Tag::Byte(1)),
            (
                "click_event".to_owned(),
                Tag::Compound(vec![
                    ("action".to_owned(), Tag::String("run_command".to_owned())),
                    ("command".to_owned(), Tag::String("say hi".to_owned())),
                ]),
            ),
        ]);
        let side = Tag::Compound(vec![
            (
                "messages".to_owned(),
                Tag::List(vec![
                    styled.clone(),
                    Tag::String(String::new()),
                    Tag::String(String::new()),
                    Tag::String(String::new()),
                ]),
            ),
            ("filtered_messages".to_owned(), lines(["Go", "", "", ""])),
            ("color".to_owned(), Tag::String("blue".to_owned())),
            ("has_glowing_text".to_owned(), Tag::Byte(1)),
        ]);
        let text = decode_sign_text(&side).expect("解得开");
        assert_eq!(text.color, DyeColor::Blue);
        assert!(text.glowing);
        assert!(text.filtered.is_some());
        let again = decode_sign_text(&sign_text_tag(&text)).expect("再解一次");
        assert_eq!(again, text);

        // 过滤后的和原文一样时不写。 / Not written when equal to the raw lines.
        let plain = decode_sign_text(&Tag::Compound(vec![
            ("messages".to_owned(), lines(["a", "", "", ""])),
            ("filtered_messages".to_owned(), lines(["a", "", "", ""])),
        ]))
        .unwrap();
        let Tag::Compound(entries) = sign_text_tag(&plain) else {
            unreachable!()
        };
        let keys: Vec<_> = entries.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, ["messages", "color", "has_glowing_text"]);
    }

    /// `messages` 缺了、行数不对时整面解不开；`color` / `has_glowing_text` 解不开取默认值，
    /// `filtered_messages` 解不开就当没有。
    ///
    /// A missing `messages` or a wrong line count fails the side; an invalid `color` /
    /// `has_glowing_text` takes the default and a bad `filtered_messages` counts as absent.
    #[test]
    fn decode_failures_follow_the_field_codecs() {
        let with = |extra: Vec<(String, Tag)>| {
            let mut entries = vec![("messages".to_owned(), lines(["x", "", "", ""]))];
            entries.extend(extra);
            decode_sign_text(&Tag::Compound(entries))
        };
        assert!(decode_sign_text(&Tag::Compound(Vec::new())).is_none());
        assert!(
            decode_sign_text(&Tag::Compound(vec![(
                "messages".to_owned(),
                Tag::List(vec![Tag::String("x".to_owned())]),
            )]))
            .is_none()
        );
        let bad_color = with(vec![(
            "color".to_owned(),
            Tag::String("rainbow".to_owned()),
        )])
        .unwrap();
        assert_eq!(bad_color.color, DyeColor::Black);
        assert_eq!(bad_color.messages[0], Tag::String("x".to_owned()));
        assert_eq!(
            with(vec![("color".to_owned(), Tag::Int(1))]).map(|text| text.color),
            Some(DyeColor::Black)
        );
        assert_eq!(
            with(vec![(
                "has_glowing_text".to_owned(),
                Tag::String("yes".to_owned())
            )])
            .map(|text| text.glowing),
            Some(false)
        );
        // `byteValue()`：256 截成 0。 / `byteValue()`: 256 truncates to 0.
        assert_eq!(
            with(vec![("has_glowing_text".to_owned(), Tag::Int(256))]).map(|text| text.glowing),
            Some(false)
        );
        let lenient = with(vec![(
            "filtered_messages".to_owned(),
            Tag::List(vec![Tag::String("y".to_owned())]),
        )])
        .unwrap();
        assert!(lenient.filtered.is_none());
    }

    /// 一面解不开时 `loadAdditional` 换成空白的那一面，另一面和上蜡不受影响；
    /// `allow_op_features` 为真时过滤后的文字丢掉。
    ///
    /// When a side fails `loadAdditional` falls back to a blank side; the other side and the
    /// wax are untouched. With `allow_op_features` the filtered text is lost.
    #[test]
    fn a_failed_side_is_blank_and_the_rest_loads() {
        let entry = Tag::Compound(vec![
            ("allow_op_features".to_owned(), Tag::Byte(1)),
            (
                "front_text".to_owned(),
                Tag::Compound(vec![(
                    "messages".to_owned(),
                    Tag::List(vec![Tag::String("a".to_owned())]),
                )]),
            ),
            (
                "back_text".to_owned(),
                Tag::Compound(vec![
                    ("messages".to_owned(), lines(["b", "", "", ""])),
                    ("filtered_messages".to_owned(), lines(["*", "", "", ""])),
                ]),
            ),
            ("is_waxed".to_owned(), Tag::Byte(1)),
        ]);
        let content = decode_sign_content(&entry);
        assert_eq!(content.front, SignText::EMPTY);
        assert_eq!(content.back.messages[0], Tag::String("b".to_owned()));
        assert!(content.back.filtered.is_none());
        assert!(content.waxed);
        assert!(content.allow_op_features);
        let fields = sign_content_fields(&content);
        assert_eq!(fields[0], ("allow_op_features".to_owned(), Tag::Byte(1)));

        // 不带 `allow_op_features` 时过滤后的文字留着。
        // Without `allow_op_features` the filtered text stays.
        let Tag::Compound(mut entries) = entry else {
            unreachable!()
        };
        entries.remove(0);
        let kept = decode_sign_content(&Tag::Compound(entries));
        assert!(kept.back.filtered.is_some());
    }
}
