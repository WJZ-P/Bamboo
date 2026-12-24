//! 文本组件。落成宿主认的 JSON，不带样式的直接走纯文本入口。
//! Text components, written as the JSON the host takes; unstyled text skips the JSON.
use std::{borrow::Cow, ops::Add};

type Str = Cow<'static, str>;

/// 一段文本组件，收文字的地方都能直接给字符串：`text("你好").gold().bold() + 名字`。
/// A text component. Wherever text is taken a string works too:
/// `text("Hi").gold().bold() + name`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    body: Body,
    style: Style,
    pub(super) extra: Vec<Text>,
}

#[derive(Clone, Debug, PartialEq)]
enum Body {
    Plain(Str),
    Lang {
        key: Str,
        fallback: Option<Str>,
        args: Vec<Text>,
    },
    Key(Str),
}
impl Default for Body {
    fn default() -> Self {
        Self::Plain(Cow::Borrowed(""))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Style {
    color: Option<Color>,
    flags: [Option<bool>; 5],
    click: Option<Click>,
    hover: Option<Box<Text>>,
    insertion: Option<Str>,
}

/// 十六种命名颜色或任意 RGB。 / The sixteen named colors or any RGB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Color {
    /// 命名颜色，编号和 `&0`–`&f` 一样。 / A named color, numbered like `&0` to `&f`.
    Named(u8),
    /// `0xRRGGBB`。
    Rgb(u32),
}
const NAMED: [(&str, u32); 16] = [
    ("black", 0x000000),
    ("dark_blue", 0x0000AA),
    ("dark_green", 0x00AA00),
    ("dark_aqua", 0x00AAAA),
    ("dark_red", 0xAA0000),
    ("dark_purple", 0xAA00AA),
    ("gold", 0xFFAA00),
    ("gray", 0xAAAAAA),
    ("dark_gray", 0x555555),
    ("blue", 0x5555FF),
    ("green", 0x55FF55),
    ("aqua", 0x55FFFF),
    ("red", 0xFF5555),
    ("light_purple", 0xFF55FF),
    ("yellow", 0xFFFF55),
    ("white", 0xFFFFFF),
];
impl Color {
    /// 认命名颜色和 `#rrggbb`。 / Reads a color name or `#rrggbb`.
    pub fn parse(name: &str) -> Option<Self> {
        if let Some(hex) = name.strip_prefix('#') {
            return (hex.len() == 6)
                .then(|| u32::from_str_radix(hex, 16).ok())
                .flatten()
                .map(Self::Rgb);
        }
        let at = NAMED.iter().position(|(known, _)| *known == name)?;
        Some(Self::Named(at as u8))
    }
    fn rgb(self) -> u32 {
        match self {
            Self::Named(at) => NAMED[at as usize].1,
            Self::Rgb(value) => value,
        }
    }
}

/// 点击动作。 / What a click does.
#[derive(Clone, Debug, PartialEq)]
pub enum Click {
    /// 用点击者自己的权限执行命令。 / Runs a command with the clicker's own permissions.
    Run(Str),
    /// 填进输入框。 / Fills the chat box.
    Suggest(Str),
    /// 打开网址。 / Opens a URL.
    Url(Str),
    /// 复制到剪贴板。 / Copies to the clipboard.
    Copy(Str),
}

impl Click {
    /// 动作名、字段名和内容。 / The action, its field and the value.
    pub(super) fn parts(&self) -> (&'static str, &'static str, &str) {
        match self {
            Self::Run(value) => ("run_command", "command", value),
            Self::Suggest(value) => ("suggest_command", "command", value),
            Self::Url(value) => ("open_url", "url", value),
            Self::Copy(value) => ("copy_to_clipboard", "value", value),
        }
    }
}

/// 纯文本：字符串和数字都行，内容不会被当成标记解析。
/// Plain text from a string or number; its content is never parsed as markup.
pub fn text(content: impl Into<Text>) -> Text {
    content.into()
}
fn plain(content: String) -> Text {
    Text {
        body: Body::Plain(content.into()),
        ..Text::default()
    }
}
/// 原版翻译键，按客户端语言显示。插件自己的多语言文字见 [`Messages`](super::Messages)。
/// A vanilla translation key, shown in the client's language. For your own languages see
/// [`Messages`](super::Messages).
pub fn tr(key: impl Into<Str>, args: impl IntoIterator<Item = Text>) -> Text {
    Text {
        body: Body::Lang {
            key: key.into(),
            fallback: None,
            args: args.into_iter().collect(),
        },
        ..Text::default()
    }
}
/// 显示客户端绑定的按键，例如 `key.jump`。 / The key bound on the client, such as `key.jump`.
pub fn keybind(key: impl Into<Str>) -> Text {
    Text {
        body: Body::Key(key.into()),
        ..Text::default()
    }
}

macro_rules! colors {
    ($($(#[$doc:meta])* $name:ident = $at:literal),*) => {
        $(#[doc = concat!("颜色 `", stringify!($name), "`。 / The color `", stringify!($name), "`.")] pub fn $name(self) -> Self { self.color(Color::Named($at)) })*
    };
}
macro_rules! flags {
    ($($name:ident = $at:literal),*) => {
        $(#[doc = concat!("样式 `", stringify!($name), "`。 / The style `", stringify!($name), "`.")] pub fn $name(self) -> Self { self.flag($at, true) })*
    };
}
impl Text {
    colors!(
        black = 0,
        dark_blue = 1,
        dark_green = 2,
        dark_aqua = 3,
        dark_red = 4,
        dark_purple = 5,
        gold = 6,
        gray = 7,
        dark_gray = 8,
        blue = 9,
        green = 10,
        aqua = 11,
        red = 12,
        light_purple = 13,
        yellow = 14,
        white = 15
    );
    flags!(
        bold = 0,
        italic = 1,
        underlined = 2,
        strikethrough = 3,
        obfuscated = 4
    );

    /// 任意颜色。 / Any color.
    pub fn color(mut self, color: Color) -> Self {
        self.style.color = Some(color);
        self
    }
    /// 任意 RGB 颜色，`0xRRGGBB`。 / Any RGB color as `0xRRGGBB`.
    pub fn rgb(self, value: u32) -> Self {
        self.color(Color::Rgb(value & 0xFF_FFFF))
    }
    pub(super) fn flag(mut self, at: usize, on: bool) -> Self {
        self.style.flags[at] = Some(on);
        self
    }
    /// 明确不要斜体，物品名和描述缺省是斜体。
    /// Explicitly upright; item names and lore default to italic.
    pub fn upright(self) -> Self {
        self.flag(1, false)
    }
    /// 客户端没有这个翻译键时显示的文本。 / Shown when the client lacks the translation key.
    pub fn or(mut self, text: impl Into<Str>) -> Self {
        if let Body::Lang { fallback, .. } = &mut self.body {
            *fallback = Some(text.into());
        }
        self
    }
    /// 点击动作。 / What a click does.
    pub fn click(mut self, click: Click) -> Self {
        self.style.click = Some(click);
        self
    }
    /// 点一下就执行命令。 / Runs a command when clicked.
    pub fn run(self, command: impl Into<Str>) -> Self {
        self.click(Click::Run(command.into()))
    }
    /// 点一下把命令填进输入框。 / Fills the chat box when clicked.
    pub fn suggest(self, command: impl Into<Str>) -> Self {
        self.click(Click::Suggest(command.into()))
    }
    /// 悬浮提示。 / A tooltip.
    pub fn hover(mut self, tip: impl Into<Text>) -> Self {
        self.style.hover = Some(Box::new(tip.into()));
        self
    }
    /// 按住 Shift 点击时插入输入框的文本。 / Inserted into the chat box on shift-click.
    pub fn insertion(mut self, value: impl Into<Str>) -> Self {
        self.style.insertion = Some(value.into());
        self
    }
    /// 接在后面，继承本段的样式。 / Appends a part that inherits this style.
    pub fn child(mut self, next: impl Into<Text>) -> Self {
        self.extra.push(next.into());
        self
    }
    /// 用分隔符连起来。 / Joins parts with a separator.
    pub fn join(items: impl IntoIterator<Item = Text>, separator: impl Into<Text>) -> Self {
        let separator = separator.into();
        let mut all = Text::default();
        for (at, item) in items.into_iter().enumerate() {
            if at > 0 {
                all.extra.push(separator.clone());
            }
            all.extra.push(item);
        }
        match all.extra.len() {
            1 => all.extra.remove(0),
            _ => all,
        }
    }
    /// 从左到右渐变；已经有颜色的子段保持原样。
    /// A gradient from left to right; parts that already have a color keep it.
    pub fn gradient(mut self, stops: &[Color]) -> Self {
        fn count(text: &Text) -> usize {
            if text.style.color.is_some() {
                return 0;
            }
            let own = match &text.body {
                Body::Plain(content) => content.chars().count(),
                _ => 1,
            };
            own + text.extra.iter().map(count).sum::<usize>()
        }
        fn paint(text: &mut Text, at: &mut usize, pick: &dyn Fn(usize) -> Color) {
            if text.style.color.is_some() {
                return;
            }
            let mut painted = Vec::new();
            match &text.body {
                Body::Plain(content) => {
                    for ch in content.chars() {
                        painted.push(self::text(ch.to_string()).color(pick(*at)));
                        *at += 1;
                    }
                    text.body = Body::default();
                }
                _ => {
                    text.style.color = Some(pick(*at));
                    *at += 1;
                }
            }
            for child in &mut text.extra {
                paint(child, at, pick);
            }
            painted.append(&mut text.extra);
            text.extra = painted;
        }
        let total = count(&self);
        if stops.is_empty() || total == 0 {
            return self;
        }
        let pick = |at: usize| {
            if stops.len() == 1 || total == 1 {
                return stops[0];
            }
            let place = at as f32 / (total - 1) as f32 * (stops.len() - 1) as f32;
            let left = (place as usize).min(stops.len() - 2);
            let share = place - left as f32;
            let (a, b) = (stops[left].rgb(), stops[left + 1].rgb());
            let mix = |shift: u32| {
                let (x, y) = ((a >> shift & 255) as f32, (b >> shift & 255) as f32);
                ((x + (y - x) * share).round() as u32) << shift
            };
            Color::Rgb(mix(16) | mix(8) | mix(0))
        };
        paint(&mut self, &mut 0, &pick);
        self
    }

    /// 子段都没有样式时并进自己，JSON 短一截。
    /// Takes in parts that have no style of their own, for shorter JSON.
    pub(super) fn tidy(mut self) -> Self {
        let bare = matches!(&self.body, Body::Plain(own) if own.is_empty());
        if bare && self.extra.iter().all(|part| part.as_plain().is_some()) {
            self.body = Body::Plain(self.plain().into());
            self.extra.clear();
        }
        self
    }
    /// 没说要不要斜体时就不要；物品名缺省是斜体。
    /// Upright unless stated otherwise; item names default to italic.
    pub(super) fn settle(mut self) -> Self {
        self.style.flags[1].get_or_insert(false);
        self
    }
    /// 拼进别的 JSON 结构时用。 / For embedding in other JSON.
    pub(super) fn value(&self) -> serde_json::Value {
        serde_json::from_str(&self.json()).unwrap_or_default()
    }
    /// 没有样式和子段时借出原文，发送时可以跳过 JSON。
    /// The content when there is no style or parts, so sending can skip the JSON.
    pub(super) fn as_plain(&self) -> Option<&str> {
        match &self.body {
            Body::Plain(content) if self.extra.is_empty() && self.style == Style::default() => {
                Some(content)
            }
            _ => None,
        }
    }
    /// 去掉样式后的文字；翻译键用后备文本或键名代替。
    /// Without styles; translation keys become their fallback or name.
    pub fn plain(&self) -> String {
        let mut out = String::new();
        self.write_plain(&mut out);
        out
    }
    fn write_plain(&self, out: &mut String) {
        match &self.body {
            Body::Plain(content) => out.push_str(content),
            Body::Lang { key, fallback, .. } => out.push_str(fallback.as_ref().unwrap_or(key)),
            Body::Key(key) => out.push_str(key),
        }
        for next in &self.extra {
            next.write_plain(out);
        }
    }

    /// 宿主认的 JSON。 / The JSON the host takes.
    pub fn json(&self) -> String {
        let mut out = String::with_capacity(64);
        self.write_json(&mut out);
        out
    }
    fn write_json(&self, out: &mut String) {
        let mut fields = Fields { out, any: false };
        fields.out.push('{');
        match &self.body {
            Body::Plain(content) => fields.string("text", content),
            Body::Lang {
                key,
                fallback,
                args,
            } => {
                fields.string("translate", key);
                if let Some(fallback) = fallback {
                    fields.string("fallback", fallback);
                }
                if !args.is_empty() {
                    fields.list("with", args);
                }
            }
            Body::Key(key) => fields.string("keybind", key),
        }
        match self.style.color {
            Some(Color::Named(at)) => fields.string("color", NAMED[at as usize].0),
            Some(Color::Rgb(value)) => fields.string("color", &format!("#{value:06X}")),
            None => {}
        }
        const FLAGS: [&str; 5] = [
            "bold",
            "italic",
            "underlined",
            "strikethrough",
            "obfuscated",
        ];
        for (name, on) in FLAGS.iter().zip(self.style.flags) {
            if let Some(on) = on {
                fields.name(name);
                fields.out.push_str(if on { "true" } else { "false" });
            }
        }
        if let Some(click) = &self.style.click {
            let (action, field, value) = click.parts();
            fields.name("click_event");
            let mut inner = Fields {
                out: fields.out,
                any: false,
            };
            inner.out.push('{');
            inner.string("action", action);
            inner.string(field, value);
            inner.out.push('}');
        }
        if let Some(tip) = &self.style.hover {
            fields.name("hover_event");
            fields.out.push_str("{\"action\":\"show_text\",\"value\":");
            tip.write_json(fields.out);
            fields.out.push('}');
        }
        if let Some(insertion) = &self.style.insertion {
            fields.string("insertion", insertion);
        }
        if !self.extra.is_empty() {
            fields.list("extra", &self.extra);
        }
        fields.out.push('}');
    }
}

struct Fields<'a> {
    out: &'a mut String,
    any: bool,
}
impl Fields<'_> {
    fn name(&mut self, name: &str) {
        if std::mem::replace(&mut self.any, true) {
            self.out.push(',');
        }
        self.out.push('"');
        self.out.push_str(name);
        self.out.push_str("\":");
    }
    fn string(&mut self, name: &str, value: &str) {
        self.name(name);
        quote(self.out, value);
    }
    fn list(&mut self, name: &str, items: &[Text]) {
        self.name(name);
        self.out.push('[');
        for (at, item) in items.iter().enumerate() {
            if at > 0 {
                self.out.push(',');
            }
            item.write_json(self.out);
        }
        self.out.push(']');
    }
}
fn quote(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
}

impl From<&str> for Text {
    fn from(value: &str) -> Self {
        plain(value.to_owned())
    }
}
impl From<&String> for Text {
    fn from(value: &String) -> Self {
        plain(value.clone())
    }
}
impl From<String> for Text {
    fn from(value: String) -> Self {
        plain(value)
    }
}
impl From<Cow<'static, str>> for Text {
    fn from(value: Cow<'static, str>) -> Self {
        Self {
            body: Body::Plain(value),
            ..Self::default()
        }
    }
}
impl From<&Text> for Text {
    fn from(value: &Text) -> Self {
        value.clone()
    }
}
macro_rules! shown {
    ($($ty:ty),*) => {$(
        impl From<$ty> for Text {
            fn from(value: $ty) -> Self {
                plain(value.to_string())
            }
        }
    )*};
}
shown!(i32, i64, u32, u64, usize, f32, f64);
impl<T: Into<Text>> Add<T> for Text {
    type Output = Text;
    fn add(self, next: T) -> Text {
        // 左边已经是无样式的容器就直接追加，避免一层层嵌套。
        // A plain container on the left just grows instead of nesting deeper.
        if self.style == Style::default() && matches!(&self.body, Body::Plain(s) if s.is_empty()) {
            return self.child(next);
        }
        Text::default().child(self).child(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn shown(text: &Text) -> Value {
        serde_json::from_str(&text.json()).unwrap()
    }

    #[test]
    fn builders_write_the_json_the_client_knows() {
        let line = text("点这里")
            .gold()
            .bold()
            .run("/home")
            .hover(text("回家").gray());
        assert_eq!(
            shown(&line),
            json!({
                "text": "点这里", "color": "gold", "bold": true,
                "click_event": { "action": "run_command", "command": "/home" },
                "hover_event": { "action": "show_text", "value": { "text": "回家", "color": "gray" } }
            })
        );
        assert_eq!(
            shown(&tr("block.minecraft.stone", [text("x").red()]).or("石头")),
            json!({ "translate": "block.minecraft.stone", "fallback": "石头",
                    "with": [{ "text": "x", "color": "red" }] })
        );
        assert_eq!(
            shown(&keybind("key.jump")),
            json!({ "keybind": "key.jump" })
        );
        // 引号、换行、控制字符都要转义，拼出来的永远是合法 JSON。
        // Quotes, newlines and control characters are escaped, so the JSON is always valid.
        let odd = "\"\\\n\u{1}{x}";
        assert_eq!(shown(&text(odd).red())["text"], odd);
    }
    #[test]
    fn plain_text_never_pays_for_json() {
        assert_eq!(text("hi").as_plain(), Some("hi"));
        assert_eq!(text("hi").red().as_plain(), None);
        assert_eq!((text("a").red() + "b" + 3).plain(), "ab3");
        assert_eq!(
            Text::join([text("a"), text("b").red()], ", ").plain(),
            "a, b"
        );
    }
    #[test]
    fn gradients_walk_across_child_segments() {
        let ends = [Color::Rgb(0xFF0000), Color::Rgb(0x0000FF)];
        let painted = Text::from("ab")
            .child(text("X").gold())
            .child("c")
            .gradient(&ends);
        let parts = shown(&painted);
        let colors: Vec<_> = parts["extra"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["color"].clone())
            .collect();
        assert_eq!(colors[..2], [json!("#FF0000"), json!("#800080")]);
        assert_eq!(parts.to_string().matches("gold").count(), 1);
        assert_eq!(painted.plain(), "abXc");
    }
}
