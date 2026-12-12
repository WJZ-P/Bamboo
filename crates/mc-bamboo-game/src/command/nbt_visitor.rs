//! 官方 `TextComponentTagVisitor("")` 的等价实现，供文本组件 `nbt` 的非 `interpret`
//! 分支把单个 NBT 标签渲染成文本。
//!
//! 缩进固定为空串（`NbtContents` 就是这么构造的），所以复合标签和列表都在一行里：
//! 键与值之间是 `: `，条目之间是 `, `，数组前缀之后每个元素前有一个空格。`plain` 为真时
//! 没有任何颜色；否则按官方 `RichStyling` 给键、字符串、数字、数值后缀和折叠标记上色。
//!
//! The equivalent of official `TextComponentTagVisitor("")`, used by the
//! non-`interpret` branch of the `nbt` text component to render one NBT tag as text.
//!
//! Indentation is always the empty string (that is how `NbtContents` builds it), so
//! compounds and lists stay on one line: `: ` between a key and its value, `, `
//! between entries, and one space before every array element. `plain` drops all colours;
//! otherwise the official `RichStyling` colours keys, strings, numbers, number-type
//! suffixes and the folded marker.

use mc_bamboo_nbt::{Tag, java_double_to_string, java_float_to_string, quote_and_escape};
use mc_bamboo_protocol::text::{Color, Component};

/// 官方 `TextComponentTagVisitor.Styling` 给一段文本上的色；`Plain` 是结构符号，
/// 富文本模式下也不上色。
///
/// The colour official `TextComponentTagVisitor.Styling` applies to a run of text;
/// `Plain` covers structural symbols and stays uncoloured even in rich mode.
#[derive(Clone, Copy)]
enum Style {
    Plain,
    Key,
    String,
    Number,
    NumberType,
    Folded,
}

impl Style {
    fn color(self) -> Option<Color> {
        match self {
            Self::Plain => None,
            Self::Key => Some(Color::Aqua),
            Self::String => Some(Color::Green),
            Self::Number => Some(Color::Gold),
            Self::NumberType => Some(Color::Red),
            Self::Folded => Some(Color::Gray),
        }
    }
}

/// 官方 `TextComponentTagVisitor`：把 `tag` 渲染成 `{text:"",extra:[...]}` 组件。
///
/// Official `TextComponentTagVisitor`: render `tag` as a `{text:"",extra:[...]}` component.
pub(crate) fn visit(tag: &Tag, rich: bool) -> Component {
    let mut visitor = Visitor {
        pieces: Vec::new(),
        rich,
        depth: 0,
    };
    visitor.tag(tag);
    if visitor.pieces.is_empty() {
        return Component::text("");
    }
    Component::trusted(Tag::Compound(vec![
        ("text".to_owned(), Tag::String(String::new())),
        ("extra".to_owned(), Tag::List(visitor.pieces)),
    ]))
}

struct Visitor {
    pieces: Vec<Tag>,
    rich: bool,
    depth: usize,
}

impl Visitor {
    fn push(&mut self, text: &str, style: Style) {
        let color = if self.rich { style.color() } else { None };
        self.pieces.push(match color {
            Some(color) => Tag::Compound(vec![
                ("text".to_owned(), Tag::String(text.to_owned())),
                ("color".to_owned(), Tag::String(color.name().to_owned())),
            ]),
            None => Tag::String(text.to_owned()),
        });
    }

    /// `appendSubTag`：子标签的深度加一，空缩进下 `indent` 不改变输出。
    ///
    /// `appendSubTag`: a child's depth grows by one; `indent` changes nothing with an
    /// empty indentation.
    fn sub_tag(&mut self, tag: &Tag) {
        self.depth += 1;
        self.tag(tag);
        self.depth -= 1;
    }

    fn tag(&mut self, tag: &Tag) {
        match tag {
            Tag::Byte(value) => {
                self.push(&value.to_string(), Style::Number);
                self.push("b", Style::NumberType);
            }
            Tag::Short(value) => {
                self.push(&value.to_string(), Style::Number);
                self.push("s", Style::NumberType);
            }
            Tag::Int(value) => self.push(&value.to_string(), Style::Number),
            Tag::Long(value) => {
                self.push(&value.to_string(), Style::Number);
                self.push("L", Style::NumberType);
            }
            Tag::Float(value) => {
                self.push(&java_float_to_string(*value), Style::Number);
                self.push("f", Style::NumberType);
            }
            Tag::Double(value) => {
                self.push(&java_double_to_string(*value), Style::Number);
                self.push("d", Style::NumberType);
            }
            Tag::String(value) => self.string(value),
            Tag::ByteArray(values) => self.byte_array(values),
            Tag::IntArray(values) => self.int_array(values),
            Tag::LongArray(values) => self.long_array(values),
            Tag::List(values) => self.list(values),
            Tag::Compound(entries) => self.compound(entries),
        }
    }

    /// `visitString`：引号原样，中间内容上字符串色。
    ///
    /// `visitString`: the quotes stay plain, the inner content gets the string colour.
    fn string(&mut self, value: &str) {
        let quoted = quote_and_escape(value);
        // `quote_and_escape` 的首尾都是同一个 ASCII 引号字符，可以按下标切一个字节。
        // `quote_and_escape` opens and closes with the same ASCII quote, so one byte
        // can be sliced off each end.
        let quote = &quoted[..1];
        let inner = &quoted[1..quoted.len() - 1];
        self.push(quote, Style::Plain);
        self.push(inner, Style::String);
        self.push(quote, Style::Plain);
    }

    /// `handleEscapePretty`：简单键整体上一个颜色，否则引号内的内容上色。
    ///
    /// `handleEscapePretty`: a simple key is coloured as a whole; otherwise only the
    /// quoted inner content is coloured.
    fn key(&mut self, key: &str) {
        if simple_value(key) {
            self.push(key, Style::Key);
            return;
        }
        let quoted = quote_and_escape(key);
        let quote = &quoted[..1];
        let inner = &quoted[1..quoted.len() - 1];
        self.push(quote, Style::Plain);
        self.push(inner, Style::Key);
        self.push(quote, Style::Plain);
    }

    fn byte_array(&mut self, values: &[i8]) {
        self.push("[", Style::Plain);
        self.push("B", Style::NumberType);
        self.push(";", Style::Plain);
        for (index, value) in values.iter().take(128).enumerate() {
            self.push(" ", Style::Plain);
            self.push(&value.to_string(), Style::Number);
            self.push("b", Style::NumberType);
            if index != values.len() - 1 {
                self.push(",", Style::Plain);
            }
        }
        if values.len() > 128 {
            self.push("<...>", Style::Folded);
        }
        self.push("]", Style::Plain);
    }

    fn int_array(&mut self, values: &[i32]) {
        self.push("[", Style::Plain);
        self.push("I", Style::NumberType);
        self.push(";", Style::Plain);
        for (index, value) in values.iter().take(128).enumerate() {
            self.push(" ", Style::Plain);
            self.push(&value.to_string(), Style::Number);
            if index != values.len() - 1 {
                self.push(",", Style::Plain);
            }
        }
        if values.len() > 128 {
            self.push("<...>", Style::Folded);
        }
        self.push("]", Style::Plain);
    }

    fn long_array(&mut self, values: &[i64]) {
        self.push("[", Style::Plain);
        self.push("L", Style::NumberType);
        self.push(";", Style::Plain);
        for (index, value) in values.iter().take(128).enumerate() {
            self.push(" ", Style::Plain);
            self.push(&value.to_string(), Style::Number);
            self.push("L", Style::NumberType);
            if index != values.len() - 1 {
                self.push(",", Style::Plain);
            }
        }
        if values.len() > 128 {
            self.push("<...>", Style::Folded);
        }
        self.push("]", Style::Plain);
    }

    /// `visitList`：超过 8 个元素或全是数值时不换行，其余最多渲染 128 个后折叠。
    ///
    /// `visitList`: lists of eight or more elements, or all-numeric lists, stay inline;
    /// others render at most 128 elements before the folded marker.
    fn list(&mut self, values: &[Tag]) {
        self.push("[", Style::Plain);
        if values.is_empty() {
            self.push("]", Style::Plain);
            return;
        }
        if self.depth >= 64 {
            self.push("<...>", Style::Folded);
            self.push("]", Style::Plain);
            return;
        }
        if !should_wrap(values) {
            for (index, value) in values.iter().enumerate() {
                if index != 0 {
                    self.push(",", Style::Plain);
                    self.push(" ", Style::Plain);
                }
                self.sub_tag(value);
            }
        } else {
            for (index, value) in values.iter().take(128).enumerate() {
                self.push("", Style::Plain);
                self.sub_tag(value);
                if index != values.len() - 1 {
                    self.push(",", Style::Plain);
                    self.push(" ", Style::Plain);
                }
            }
            if values.len() > 128 {
                self.push("", Style::Plain);
                self.push("<...>", Style::Folded);
            }
        }
        self.push("]", Style::Plain);
    }

    /// `CompoundTag.keySet` 按桶序遍历，每个键前带一个缩进组件。
    /// Compound keys follow hash bucket order and each has an indentation component.
    fn compound(&mut self, entries: &[(String, Tag)]) {
        self.push("{", Style::Plain);
        if entries.is_empty() {
            self.push("}", Style::Plain);
            return;
        }
        if self.depth >= 64 {
            self.push("<...>", Style::Folded);
            self.push("}", Style::Plain);
            return;
        }
        let keys: Vec<_> = entries.iter().map(|(key, _)| key.clone()).collect();
        let order = mc_bamboo_protocol::components::java_hash::iteration_order(&keys);
        for (index, entry) in order.into_iter().enumerate() {
            let (key, value) = &entries[entry];
            self.push("", Style::Plain);
            self.key(key);
            self.push(":", Style::Plain);
            self.push(" ", Style::Plain);
            self.sub_tag(value);
            if index != entries.len() - 1 {
                self.push(",", Style::Plain);
                self.push(" ", Style::Plain);
            }
        }
        self.push("}", Style::Plain);
    }
}

/// 官方 `SIMPLE_VALUE = [A-Za-z0-9._+-]+`。
///
/// Official `SIMPLE_VALUE = [A-Za-z0-9._+-]+`.
fn simple_value(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._+-".contains(character))
}

/// 官方 `shouldWrapListElements`：八个及以上、或全是数值标签时不换行。
///
/// Official `shouldWrapListElements`: no wrapping for eight or more elements, or for
/// an all-numeric list.
fn should_wrap(values: &[Tag]) -> bool {
    if values.len() >= 8 {
        return false;
    }
    values.iter().any(|value| {
        !matches!(
            value,
            Tag::Byte(_)
                | Tag::Short(_)
                | Tag::Int(_)
                | Tag::Long(_)
                | Tag::Float(_)
                | Tag::Double(_)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 把组件里所有 `text` 段拼起来，只比字面文本。
    ///
    /// Concatenate every `text` run of a component; compare literal text only.
    fn literal(component: &Component) -> String {
        fn collect(tag: &Tag, out: &mut String) {
            match tag {
                Tag::String(text) => out.push_str(text),
                Tag::Compound(entries) => {
                    if let Some((_, Tag::String(text))) = entries.iter().find(|(k, _)| k == "text")
                    {
                        out.push_str(text);
                    }
                    for (key, value) in entries {
                        if key == "extra" {
                            collect(value, out);
                        }
                    }
                }
                Tag::List(items) => {
                    for item in items {
                        collect(item, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = String::new();
        collect(component.tag(), &mut out);
        out
    }

    #[test]
    fn scalar_and_string_match_the_visitor_text() {
        assert_eq!(literal(&visit(&Tag::Int(42), true)), "42");
        assert_eq!(literal(&visit(&Tag::Byte(1), true)), "1b");
        assert_eq!(literal(&visit(&Tag::Float(1.5), true)), "1.5f");
        assert_eq!(literal(&visit(&Tag::String("hi".into()), true)), "\"hi\"");
        assert_eq!(literal(&visit(&Tag::String("a\"b".into()), true)), "'a\"b'");
    }

    #[test]
    fn compound_and_list_use_the_official_spacing() {
        let tag = Tag::Compound(vec![
            ("Health".into(), Tag::Float(10.0)),
            ("Items".into(), Tag::List(vec![Tag::Int(1), Tag::Int(2)])),
        ]);
        assert_eq!(
            literal(&visit(&tag, false)),
            "{Health: 10.0f, Items: [1, 2]}"
        );
        assert_eq!(
            literal(&visit(&Tag::ByteArray(vec![1, 2]), false)),
            "[B; 1b, 2b]"
        );
        assert_eq!(
            literal(&visit(&Tag::IntArray(vec![3, 4]), false)),
            "[I; 3, 4]"
        );
        assert_eq!(literal(&visit(&Tag::LongArray(vec![5]), false)), "[L; 5L]");
        assert_eq!(literal(&visit(&Tag::Compound(vec![]), false)), "{}");
        assert_eq!(literal(&visit(&Tag::List(vec![]), false)), "[]");
    }

    #[test]
    fn rich_and_plain_have_the_same_text_but_rich_adds_colours() {
        let tag = Tag::Byte(7);
        assert_eq!(literal(&visit(&tag, true)), literal(&visit(&tag, false)));
        let Tag::Compound(entries) = visit(&tag, true).tag().clone() else {
            panic!("rich component is a compound");
        };
        let Some((_, Tag::List(pieces))) = entries.iter().find(|(k, _)| k == "extra") else {
            panic!("rich component has extra pieces");
        };
        assert!(pieces.iter().any(|piece| matches!(
            piece,
            Tag::Compound(fields) if fields.iter().any(|(k, v)| k == "color" && *v == Tag::String("red".into()))
        )));
    }
}
