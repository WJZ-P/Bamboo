//! 文本组件：Configuration 和 Play 状态里给玩家看的文字，线上是 NBT。
//!
//! 客户端解码失败时会断线，比如颜色名不存在、`extra` 是空列表。
//! 所以这里只提供写不出这些内容的构造方法。

use std::mem::{discriminant, take};

use mc_bamboo_nbt::Tag;

/// 一段文本组件。内部的标签只可能是 `Tag::String` 或 `Tag::Compound`。
#[derive(Debug, Clone, PartialEq)]
pub struct Component(Tag);

impl Component {
    /// 取出内部标签。深标签接着要 [`Tag::release`]，不能靠自动 `Drop`。
    ///
    /// Take the inner tag. A deep tag must then be [`Tag::release`]d.
    pub fn into_tag(self) -> Tag {
        self.0
    }

    /// 一段字面文本。没有样式和子组件时写成 `TAG_String`。
    pub fn text(text: impl Into<String>) -> Self {
        Self(Tag::String(text.into()))
    }

    /// 一段翻译文本，客户端按自己的语言显示 `key`，再把 `args` 依次填进占位符。
    pub fn translate(key: impl Into<String>, args: impl IntoIterator<Item = TranslateArg>) -> Self {
        let mut entries = vec![("translate".to_owned(), Tag::String(key.into()))];
        let mut with: Vec<Tag> = args.into_iter().map(|arg| arg.0).collect();
        if !with.is_empty() {
            unify_elements(&mut with);
            entries.push(("with".to_owned(), Tag::List(with)));
        }
        Self(Tag::Compound(entries))
    }

    /// 构造保留参数类型的翻译组件，混合列表由 NBT 写入器按官方规则打包。
    ///
    /// Preserve each translation argument's type, with mixed lists packed by the NBT encoder.
    pub fn translate_typed(
        key: impl Into<String>,
        args: impl IntoIterator<Item = TranslateArg>,
    ) -> Self {
        let mut entries = vec![("translate".to_owned(), Tag::String(key.into()))];
        let args: Vec<_> = args.into_iter().map(TranslateArg::into_tag).collect();
        if !args.is_empty() {
            entries.push(("with".to_owned(), Tag::List(args)));
        }
        Self(Tag::Compound(entries))
    }

    /// 设置颜色。子组件和翻译参数会继承它。
    pub fn color(self, color: Color) -> Self {
        self.with_entry("color", Tag::String(color.name().to_owned()))
    }

    /// 设置斜体。子组件和翻译参数会继承它。
    pub fn italic(self) -> Self {
        self.with_entry("italic", Tag::Byte(1))
    }

    /// 设置下划线。子组件和翻译参数会继承它。
    pub fn underlined(self) -> Self {
        self.with_entry("underlined", Tag::Byte(1))
    }

    /// 悬停时显示另一段文本。
    ///
    /// Shows another component while the pointer rests on this one.
    pub fn hover_show_text(self, text: Self) -> Self {
        let event = Tag::Compound(vec![
            ("action".to_owned(), Tag::String("show_text".to_owned())),
            ("value".to_owned(), text.0),
        ]);
        self.with_entry("hover_event", event)
    }

    /// Shift 点击时插入聊天框的文字。
    ///
    /// Text inserted into the chat box on shift-click.
    pub fn insertion(self, text: impl Into<String>) -> Self {
        self.with_entry("insertion", Tag::String(text.into()))
    }

    /// 用已经按官方文本编解码校验过的标签构造。
    ///
    /// Builds a component from a tag the official text codec already accepted.
    pub fn trusted(tag: Tag) -> Self {
        Self(tag)
    }

    /// 点击时把 `command` 填进聊天框。
    ///
    /// 客户端解码这个字段时检查 [`is_allowed_chat_character`]，所以不合法的字符不写。
    pub fn suggest_command(self, command: &str) -> Self {
        let command: String = command
            .chars()
            .filter(|&character| is_allowed_chat_character(character))
            .collect();
        let event = Tag::Compound(vec![
            (
                "action".to_owned(),
                Tag::String("suggest_command".to_owned()),
            ),
            ("command".to_owned(), Tag::String(command)),
        ]);
        self.with_entry("click_event", event)
    }

    /// 官方 `ComponentUtils.copyOnClickText(text)`：绿色的文本，点击复制到剪贴板，
    /// 悬停显示 `chat.copy.click`，Shift 点击插入原文，最后套上方括号。
    ///
    /// Official `ComponentUtils.copyOnClickText`: green text with a copy-to-clipboard
    /// click event, `chat.copy.click` hover text, insertion and square brackets.
    pub fn copy_on_click(text: &str) -> Self {
        let click = Tag::Compound(vec![
            (
                "action".to_owned(),
                Tag::String("copy_to_clipboard".to_owned()),
            ),
            ("value".to_owned(), Tag::String(text.to_owned())),
        ]);
        let hover = Tag::Compound(vec![
            ("action".to_owned(), Tag::String("show_text".to_owned())),
            (
                "value".to_owned(),
                Component::translate("chat.copy.click", []).into_tag(),
            ),
        ]);
        let wrapped = Self::text(text)
            .color(Color::Green)
            .with_entry("click_event", click)
            .with_entry("hover_event", hover)
            .with_entry("insertion", Tag::String(text.to_owned()));
        Component::translate("chat.square_brackets", [wrapped.into()])
    }

    /// 在末尾追加一个子组件。
    pub fn extra(self, child: Self) -> Self {
        let mut entries = self.into_entries();
        let children = entries.iter_mut().find_map(|(key, value)| match value {
            Tag::List(children) if key == "extra" => Some(children),
            _ => None,
        });
        match children {
            Some(children) => {
                children.push(child.0);
                unify_elements(children);
            }
            None => entries.push(("extra".to_owned(), Tag::List(vec![child.0]))),
        }
        Self(Tag::Compound(entries))
    }

    /// 一次设置全部子组件，保留混合列表里每个子组件的标签类型。
    /// Set all children, preserving each component's tag type in mixed lists.
    pub fn with_children(self, children: impl IntoIterator<Item = Self>) -> Self {
        let children: Vec<_> = children.into_iter().map(Self::into_tag).collect();
        if children.is_empty() {
            self
        } else {
            self.with_entry("extra", Tag::List(children))
        }
    }

    /// 按网络格式写入。
    pub fn write(&self, out: &mut Vec<u8>) {
        self.0.write_network(out);
    }

    /// 从线上读到的 NBT 标签构造。调用方要先按 [`crate::components::text`] 校验过。
    ///
    /// 原样保留标签而不是解析成结构体：官方的 `CompoundTag` 用 `HashMap`，
    /// 键序由哈希决定，复述读到的顺序才能把字节原样写回去。
    pub(crate) const fn from_tag(tag: Tag) -> Self {
        Self(tag)
    }

    /// 线上的 NBT 标签。
    pub const fn tag(&self) -> &Tag {
        &self.0
    }

    fn into_entries(self) -> Vec<(String, Tag)> {
        match self.0 {
            Tag::Compound(entries) => entries,
            text => vec![("text".to_owned(), text)],
        }
    }

    /// 设置一个键，已经有这个键时替换。供 `keybind`/`object` 这类动态组件内容用。
    ///
    /// Sets one entry, replacing an existing one. For dynamic content such as `keybind`.
    pub fn with_entry(self, key: &str, value: Tag) -> Self {
        let mut entries = self.into_entries();
        match entries.iter_mut().find(|(existing, _)| existing == key) {
            Some(entry) => entry.1 = value,
            None => entries.push((key.to_owned(), value)),
        }
        Self(Tag::Compound(entries))
    }
}

/// 聊天里允许出现的字符：小于 32、127 和 `§` 以外的都可以。
pub const fn is_allowed_chat_character(character: char) -> bool {
    character >= ' ' && character != '\u{7f}' && character != '§'
}

/// 翻译文本的一个参数：组件、字符串或整数。
#[derive(Debug, Clone, PartialEq)]
pub struct TranslateArg(Tag);

impl TranslateArg {
    /// 参数自己的线上标签，供需要按官方键序自己拼组件的调用方使用。
    ///
    /// The argument's wire tag, for callers that assemble a component with the
    /// official key order.
    pub fn into_tag(self) -> Tag {
        self.0
    }
}

impl From<Component> for TranslateArg {
    fn from(component: Component) -> Self {
        Self(component.0)
    }
}

impl From<&str> for TranslateArg {
    fn from(text: &str) -> Self {
        Self(Tag::String(text.to_owned()))
    }
}

impl From<String> for TranslateArg {
    fn from(text: String) -> Self {
        Self(Tag::String(text))
    }
}

impl From<i32> for TranslateArg {
    fn from(value: i32) -> Self {
        Self(Tag::Int(value))
    }
}

impl From<i64> for TranslateArg {
    fn from(value: i64) -> Self {
        Self(Tag::Long(value))
    }
}

impl From<f32> for TranslateArg {
    fn from(value: f32) -> Self {
        Self(Tag::Float(value))
    }
}

impl From<f64> for TranslateArg {
    fn from(value: f64) -> Self {
        Self(Tag::Double(value))
    }
}

impl From<bool> for TranslateArg {
    fn from(value: bool) -> Self {
        Self(Tag::Byte(i8::from(value)))
    }
}

/// 文本的 16 种命名颜色。写错颜色名客户端会断线，所以不接受任意字符串。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    Black,
    DarkBlue,
    DarkGreen,
    DarkAqua,
    DarkRed,
    DarkPurple,
    Gold,
    Gray,
    DarkGray,
    Blue,
    Green,
    Aqua,
    Red,
    LightPurple,
    Yellow,
    White,
}

impl Color {
    /// 线上的颜色名。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Black => "black",
            Self::DarkBlue => "dark_blue",
            Self::DarkGreen => "dark_green",
            Self::DarkAqua => "dark_aqua",
            Self::DarkRed => "dark_red",
            Self::DarkPurple => "dark_purple",
            Self::Gold => "gold",
            Self::Gray => "gray",
            Self::DarkGray => "dark_gray",
            Self::Blue => "blue",
            Self::Green => "green",
            Self::Aqua => "aqua",
            Self::Red => "red",
            Self::LightPurple => "light_purple",
            Self::Yellow => "yellow",
            Self::White => "white",
        }
    }
}

/// NBT 列表只能有一种元素类型。类型混杂时把元素都写成 `{text:"..."}`，显示的内容不变。
fn unify_elements(elements: &mut [Tag]) {
    let uniform = elements
        .windows(2)
        .all(|pair| discriminant(&pair[0]) == discriminant(&pair[1]));
    if uniform {
        return;
    }
    for element in elements {
        let text = match element {
            Tag::String(text) => take(text),
            Tag::Int(value) => value.to_string(),
            Tag::Long(value) => value.to_string(),
            Tag::Float(value) => java_float(*value),
            Tag::Double(value) => java_double(*value),
            Tag::Byte(value) => (*value != 0).to_string(),
            _ => continue,
        };
        *element = Tag::Compound(vec![("text".to_owned(), Tag::String(text))]);
    }
}

/// 官方的 `Float.toString`：整数也带 `.0`，特殊值用 `Infinity` 和 `NaN`。
///
/// Official `Float.toString`: integers keep `.0`, and the special values are `Infinity` and `NaN`.
fn java_float(value: f32) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    with_decimal_point(value.to_string())
}

/// 官方的 `Double.toString`，规则和 [`java_float`] 相同。
///
/// Official `Double.toString`, with the same rules as [`java_float`].
fn java_double(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    with_decimal_point(value.to_string())
}

fn with_decimal_point(text: String) -> String {
    if text.contains(['.', 'e', 'E']) {
        text
    } else {
        format!("{text}.0")
    }
}

/// 专用服务端的语言表，第一次用到时解开。 / The dedicated server language, parsed on first use.
static LANGUAGE: std::sync::LazyLock<std::collections::HashMap<String, String>> =
    std::sync::LazyLock::new(|| {
        serde_json::from_str(mc_bamboo_data::SERVER_LANGUAGE).expect("内置语言表应为字符串映射")
    });

/// 官方 `Component.getString()`：按专用服务端的语言表（`en_us`）展开翻译，拼出纯文本。
/// 计分板、选择器和 NBT 这些没展开的内容是空的。
///
/// Vanilla `Component.getString()`: translations resolved with the dedicated server language
/// (`en_us`), flattened to plain text. Unresolved score, selector and NBT contents are empty.
pub fn append_string(tag: &Tag, out: &mut String) {
    append_until::<{ usize::MAX }>(tag, out);
}

/// 只需要短预览时，够用后就不再展开子组件。
/// Stop expanding child components once the preview has enough bytes.
pub fn append_until<const LIMIT: usize>(tag: &Tag, out: &mut String) {
    if out.len() >= LIMIT {
        return;
    }
    match tag {
        Tag::String(s) => out.push_str(s),
        Tag::Byte(v) => out.push_str(&v.to_string()),
        Tag::Short(v) => out.push_str(&v.to_string()),
        Tag::Int(v) => out.push_str(&v.to_string()),
        Tag::Long(v) => out.push_str(&v.to_string()),
        Tag::Float(v) => out.push_str(&mc_bamboo_nbt::java_float_to_string(*v)),
        Tag::Double(v) => out.push_str(&mc_bamboo_nbt::java_double_to_string(*v)),
        Tag::List(rows) => {
            for row in rows {
                if out.len() >= LIMIT {
                    break;
                }
                append_until::<LIMIT>(row, out);
            }
        }
        Tag::Compound(rows) => {
            let field = |key| rows.iter().find(|(k, _)| k == key).map(|(_, v)| v);
            if let Some(Tag::String(key)) = field("translate") {
                let fallback = match field("fallback") {
                    Some(Tag::String(s)) => s,
                    _ => key,
                };
                let format = LANGUAGE.get(key).unwrap_or(fallback);
                let args = match field("with") {
                    Some(Tag::List(args)) => args.as_slice(),
                    _ => &[],
                };
                let start = out.len();
                if format_into::<LIMIT>(format, args, out).is_none() {
                    out.truncate(start);
                    out.push_str(format);
                }
            } else if let Some(text) = field("text").or_else(|| field("keybind")) {
                append_until::<LIMIT>(text, out);
            }
            if let Some(extra) = field("extra") {
                append_until::<LIMIT>(extra, out);
            }
        }
        _ => {}
    }
}

fn format_into<const LIMIT: usize>(
    mut pattern: &str,
    args: &[Tag],
    out: &mut String,
) -> Option<()> {
    let mut sequential = 0;
    while let Some((prefix, mut tail)) = pattern.split_once('%') {
        if out.len() >= LIMIT {
            return Some(());
        }
        out.push_str(prefix);
        if let Some(rest) = tail.strip_prefix('%') {
            out.push('%');
            pattern = rest;
            continue;
        }
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        let index = if digits != 0 && tail[digits..].starts_with('$') {
            let index = tail[..digits].parse::<usize>().ok()?.checked_sub(1)?;
            tail = &tail[digits + 1..];
            index
        } else {
            sequential += 1;
            sequential - 1
        };
        let width = tail
            .bytes()
            .take_while(|b| b.is_ascii_digit() || *b == b'.')
            .count();
        let (specifier, rest) = tail[width..].split_at_checked(1)?;
        if !matches!(specifier, "d" | "f") && !(width == 0 && specifier == "s") {
            return None;
        }
        append_until::<LIMIT>(args.get(index)?, out);
        pattern = rest;
    }
    out.push_str(pattern);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::test_util::{hex, string_entry};

    fn bytes(component: &Component) -> Vec<u8> {
        let mut out = Vec::new();
        component.write(&mut out);
        out
    }

    #[test]
    fn plain_text_stays_a_string_tag() {
        assert_eq!(bytes(&Component::text("hi")), hex("08 00 02 68 69"));
        assert_eq!(
            bytes(&Component::text("竹子")),
            hex("08 00 06 e7 ab b9 e5 ad 90")
        );
    }

    #[test]
    fn join_message_matches_the_official_bytes() {
        let component = Component::translate("multiplayer.player.joined", ["Kitten".into()])
            .color(Color::Yellow);

        let expected = hex("0a
             08 00 09 74 72 61 6e 73 6c 61 74 65
                00 19 6d 75 6c 74 69 70 6c 61 79 65 72 2e 70 6c 61 79 65 72 2e 6a 6f 69 6e 65 64
             09 00 04 77 69 74 68
                08 00 00 00 01
                00 06 4b 69 74 74 65 6e
             08 00 05 63 6f 6c 6f 72
                00 06 79 65 6c 6c 6f 77
             00");
        assert_eq!(expected.len(), 77);
        assert_eq!(bytes(&component), expected);
    }

    #[test]
    fn mixed_arguments_all_become_compounds() {
        let component = Component::translate(
            "chat.type.text",
            [
                Component::text("Kitten").color(Color::Gold).into(),
                "hello".into(),
            ],
        );

        let mut expected = vec![0x0a];
        expected.extend(string_entry("translate", "chat.type.text"));
        expected.extend(hex("09 00 04"));
        expected.extend_from_slice(b"with");
        expected.extend(hex("0a 00 00 00 02"));
        expected.extend(string_entry("text", "Kitten"));
        expected.extend(string_entry("color", "gold"));
        expected.push(0);
        expected.extend(string_entry("text", "hello"));
        expected.push(0);
        expected.push(0);
        assert_eq!(bytes(&component), expected);
    }

    #[test]
    fn integer_arguments_stay_integers_when_alone() {
        // 官方的字节，只是这里的键序不同，键序不影响解码。
        let component = Component::translate("build.tooHigh", [319.into()]).color(Color::Red);

        let mut expected = vec![0x0a];
        expected.extend(string_entry("translate", "build.tooHigh"));
        expected.extend(hex("09 00 04"));
        expected.extend_from_slice(b"with");
        expected.extend(hex("03 00 00 00 01 00 00 01 3f"));
        expected.extend(string_entry("color", "red"));
        expected.push(0);
        assert_eq!(bytes(&component), expected);
    }

    #[test]
    fn mixed_integer_arguments_turn_into_text() {
        let component = Component::translate("a", [1.into(), "b".into()]);
        let expected = Component(Tag::Compound(vec![
            ("translate".to_owned(), Tag::String("a".to_owned())),
            (
                "with".to_owned(),
                Tag::List(vec![
                    Tag::Compound(vec![("text".to_owned(), Tag::String("1".to_owned()))]),
                    Tag::Compound(vec![("text".to_owned(), Tag::String("b".to_owned()))]),
                ]),
            ),
        ]));
        assert_eq!(component, expected);
    }

    #[test]
    fn no_arguments_means_no_with_key() {
        let mut expected = vec![0x0a];
        expected.extend(string_entry("translate", "disconnect.timeout"));
        expected.push(0);
        assert_eq!(
            bytes(&Component::translate("disconnect.timeout", [])),
            expected
        );
    }

    #[test]
    fn color_turns_text_into_a_compound_and_can_be_replaced() {
        let component = Component::text("x").color(Color::Red).color(Color::Aqua);

        let mut expected = vec![0x0a];
        expected.extend(string_entry("text", "x"));
        expected.extend(string_entry("color", "aqua"));
        expected.push(0);
        assert_eq!(bytes(&component), expected);
    }

    #[test]
    fn extra_children_are_nested_in_order() {
        let component = Component::text("")
            .color(Color::Red)
            .extra(Component::translate("command.unknown.command", []));

        let mut expected = vec![0x0a];
        expected.extend(string_entry("text", ""));
        expected.extend(string_entry("color", "red"));
        expected.extend(hex("09 00 05"));
        expected.extend_from_slice(b"extra");
        expected.extend(hex("0a 00 00 00 01"));
        expected.extend(string_entry("translate", "command.unknown.command"));
        expected.push(0);
        expected.push(0);
        assert_eq!(bytes(&component), expected);
    }

    #[test]
    fn extra_keeps_plain_strings_while_they_are_uniform() {
        let component = Component::text("a")
            .extra(Component::text("b"))
            .extra(Component::text("c"));
        let expected = Component(Tag::Compound(vec![
            ("text".to_owned(), Tag::String("a".to_owned())),
            (
                "extra".to_owned(),
                Tag::List(vec![
                    Tag::String("b".to_owned()),
                    Tag::String("c".to_owned()),
                ]),
            ),
        ]));
        assert_eq!(component, expected);
    }

    #[test]
    fn a_styled_child_turns_earlier_plain_children_into_compounds() {
        let component = Component::text("a")
            .extra(Component::text("b"))
            .extra(Component::text("c").color(Color::Red));
        let expected = Component(Tag::Compound(vec![
            ("text".to_owned(), Tag::String("a".to_owned())),
            (
                "extra".to_owned(),
                Tag::List(vec![
                    Tag::Compound(vec![("text".to_owned(), Tag::String("b".to_owned()))]),
                    Tag::Compound(vec![
                        ("text".to_owned(), Tag::String("c".to_owned())),
                        ("color".to_owned(), Tag::String("red".to_owned())),
                    ]),
                ]),
            ),
        ]));
        assert_eq!(component, expected);
    }

    #[test]
    fn italic_and_underlined_are_written_once_as_bytes() {
        let component = Component::text("x")
            .italic()
            .underlined()
            .italic()
            .underlined();
        let expected = Component(Tag::Compound(vec![
            ("text".to_owned(), Tag::String("x".to_owned())),
            ("italic".to_owned(), Tag::Byte(1)),
            ("underlined".to_owned(), Tag::Byte(1)),
        ]));
        assert_eq!(component, expected);
    }

    #[test]
    fn copy_on_click_text_has_the_official_style() {
        let component = Component::copy_on_click("42");
        let Tag::Compound(entries) = component.tag() else {
            panic!("方括号翻译是复合标签");
        };
        assert_eq!(entries[0].0, "translate");
        assert_eq!(entries[0].1, Tag::String("chat.square_brackets".to_owned()));
        let Tag::List(with) = &entries[1].1 else {
            panic!("with 是列表");
        };
        let Tag::Compound(inner) = &with[0] else {
            panic!("绿色文本是复合标签");
        };
        let keys: Vec<&str> = inner.iter().map(|(key, _)| key.as_str()).collect();
        assert!(keys.contains(&"color"));
        assert!(keys.contains(&"click_event"));
        assert!(keys.contains(&"hover_event"));
        assert!(keys.contains(&"insertion"));
        let click = inner.iter().find(|(key, _)| key == "click_event").unwrap();
        assert_eq!(
            click.1,
            Tag::Compound(vec![
                (
                    "action".to_owned(),
                    Tag::String("copy_to_clipboard".to_owned())
                ),
                ("value".to_owned(), Tag::String("42".to_owned())),
            ])
        );
        // 客户端必须能用自己的 Codec 再解码一次这个组件。
        assert!(crate::components::text::is_fully_checked(&component));
    }

    #[test]
    fn suggest_command_writes_a_click_event() {
        let component = Component::text("").suggest_command("/foo bar");

        let mut expected = vec![0x0a];
        expected.extend(string_entry("text", ""));
        expected.extend(hex("0a 00 0b"));
        expected.extend_from_slice(b"click_event");
        expected.extend(string_entry("action", "suggest_command"));
        expected.extend(string_entry("command", "/foo bar"));
        expected.push(0);
        expected.push(0);
        assert_eq!(bytes(&component), expected);
    }

    #[test]
    fn suggest_command_leaves_out_what_the_client_would_refuse() {
        assert_eq!(
            Component::text("").suggest_command("/a§b\u{7f}c\nd"),
            Component::text("").suggest_command("/abcd")
        );
    }

    #[test]
    fn allowed_chat_characters_match_the_game() {
        let illegal = (0..32).chain([127, 167]);
        for code in illegal {
            let character = char::from_u32(code).unwrap();
            assert!(!is_allowed_chat_character(character), "{code}");
        }
        for character in [' ', '~', '\u{80}', '¦', '¨', '竹', '🎋'] {
            assert!(is_allowed_chat_character(character), "{character}");
        }
    }

    #[test]
    fn color_names_match_the_game() {
        let names = [
            (Color::Black, "black"),
            (Color::DarkBlue, "dark_blue"),
            (Color::DarkGreen, "dark_green"),
            (Color::DarkAqua, "dark_aqua"),
            (Color::DarkRed, "dark_red"),
            (Color::DarkPurple, "dark_purple"),
            (Color::Gold, "gold"),
            (Color::Gray, "gray"),
            (Color::DarkGray, "dark_gray"),
            (Color::Blue, "blue"),
            (Color::Green, "green"),
            (Color::Aqua, "aqua"),
            (Color::Red, "red"),
            (Color::LightPurple, "light_purple"),
            (Color::Yellow, "yellow"),
            (Color::White, "white"),
        ];
        for (color, name) in names {
            assert_eq!(color.name(), name);
        }
    }
}
