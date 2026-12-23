//! 迷你标记，给服主写在配置文件里。 / Mini markup for server owners to write in settings files.
use super::text::{Click, Color, Text, keybind, text, tr};
use std::fmt;

/// 预先解析好的迷你标记，配置文件里直接写。占位符只当纯文本填，玩家起什么名字都注入不了标签。
///
/// - `<gold>`、`<#ff8800>`、`<b> <i> <u> <s> <obf>`，`</gold>` 或 `</>` 关掉；
/// - `<click:run:/spawn>`（还有 `suggest`、`url`、`copy`）、`<hover:提示>`、`<gradient:red:blue>`；
/// - `<lang:原版翻译键:参数>`、`<key:key.jump>`、`<br>`，占位符写 `{player}`；
/// - `&a`、`&l`、`&r`、`&#ff8800` 和 `§` 的写法也认，颜色码会清掉前面的格式码；
/// - 要原样写出 `<`、`{`、`&` 时前面加 `\`。
///
/// Parsed mini markup, written right in settings files. Placeholders are filled as plain text, so
/// no player name can inject a tag.
///
/// - `<gold>`, `<#ff8800>` and `<b> <i> <u> <s> <obf>`, closed by `</gold>` or `</>`;
/// - `<click:run:/spawn>` (also `suggest`, `url` and `copy`), `<hover:tip>`, `<gradient:red:blue>`;
/// - `<lang:vanilla.key:argument>`, `<key:key.jump>`, `<br>`, and placeholders as `{player}`;
/// - `&a`, `&l`, `&r`, `&#ff8800` and their `§` forms, where a color ends the format codes before it;
/// - a `\` before `<`, `{` or `&` keeps it as written.
#[derive(Clone, Debug, PartialEq)]
pub struct Markup(Vec<Op>);

#[derive(Clone, Debug, PartialEq)]
enum Op {
    Text(String),
    Arg(String),
    Open(Tag),
    Close,
}
#[derive(Clone, Debug, PartialEq)]
enum Tag {
    Color(Color),
    Flag(usize),
    Click(String, Vec<Op>),
    Hover(Markup),
    Gradient(Vec<Color>),
    Lang(String, Vec<Markup>),
    Key(String),
}

impl Tag {
    fn name(&self) -> &'static str {
        match self {
            Self::Color(_) => "color",
            Self::Flag(at) => ["b", "i", "u", "s", "obf"][*at],
            Self::Click(..) => "click",
            Self::Hover(_) => "hover",
            Self::Gradient(_) => "gradient",
            Self::Lang(..) => "lang",
            Self::Key(_) => "key",
        }
    }
}

/// 标记写错了：第几个字符、错在哪。 / A markup mistake: where and why.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkupError {
    /// 从 1 起算的字符位置。 / The character, counted from 1.
    pub column: usize,
    /// 原因。 / Why.
    pub reason: String,
}
impl fmt::Display for MarkupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "第 {} 个字符 / character {0}: {}",
            self.column, self.reason
        )
    }
}
impl std::error::Error for MarkupError {}

impl Markup {
    /// 解析，写法见 [`Markup`]。 / Parses it; see [`Markup`] for the syntax.
    pub fn parse(source: &str) -> std::result::Result<Self, MarkupError> {
        Self::parse_at(source, 0, true)
    }
    /// `codes` 认不认 `&a`；命令和网址里的 `&` 就是 `&`。
    /// `codes` accepts `&a`; within commands and URLs an `&` is just that.
    fn parse_at(source: &str, base: usize, codes: bool) -> std::result::Result<Self, MarkupError> {
        let chars: Vec<char> = source.chars().collect();
        let mut ops = Vec::new();
        let mut open: Vec<(&'static str, usize)> = Vec::new();
        let mut plain = String::new();
        let fail = |column: usize, reason: String| MarkupError {
            column: base + column + 1,
            reason,
        };
        let mut at = 0;
        while at < chars.len() {
            match chars[at] {
                '\\' if chars.get(at + 1).is_some_and(|c| "<{&§\\".contains(*c)) => {
                    plain.push(chars[at + 1]);
                    at += 2;
                }
                '&' | '§' if codes && let Some((code, len)) = code(&chars[at + 1..]) => {
                    flush(&mut plain, &mut ops);
                    // 颜色和 `&r` 会清掉前面的颜色码，格式码叠在上面。
                    // A color or `&r` ends the codes before it; format codes stack on top.
                    if !matches!(code, Some(Tag::Flag(_))) {
                        end_codes(&mut open, &mut ops);
                    }
                    if let Some(tag) = code {
                        open.push((CODE, at));
                        ops.push(Op::Open(tag));
                    }
                    at += 1 + len;
                }
                '{' => {
                    let end = (at + 1..chars.len())
                        .find(|i| chars[*i] == '}')
                        .ok_or_else(|| {
                            fail(at, "占位符缺少 } / a placeholder without its }".into())
                        })?;
                    let name: String = chars[at + 1..end].iter().collect();
                    if name.is_empty()
                        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    {
                        return Err(fail(
                            at,
                            format!("占位符名不合法 / not a placeholder name: {{{name}}}"),
                        ));
                    }
                    flush(&mut plain, &mut ops);
                    ops.push(Op::Arg(name));
                    at = end + 1;
                }
                '<' => {
                    let end = close_of(&chars, at)
                        .ok_or_else(|| fail(at, "标签缺少 >，要写小于号用 \\< / a tag without its >, write \\< for a plain one".into()))?;
                    let body: String = chars[at + 1..end].iter().collect();
                    flush(&mut plain, &mut ops);
                    if let Some(name) = body.strip_prefix('/') {
                        end_codes(&mut open, &mut ops);
                        let known = open.pop();
                        match known {
                            None => {
                                return Err(fail(
                                    at,
                                    format!("</{name}> 没有对应的开始标签 / closes nothing"),
                                ));
                            }
                            Some((top, _)) if !name.is_empty() && !closes(name, top) => {
                                return Err(fail(
                                    at,
                                    format!(
                                        "</{name}> 之前要先关掉 <{top}> / close <{top}> before </{name}>"
                                    ),
                                ));
                            }
                            _ => {}
                        }
                        ops.push(Op::Close);
                    } else if body == "br" {
                        ops.push(Op::Text("\n".into()));
                    } else {
                        let tag = tag(&body, base + at + 1).map_err(|mut error| {
                            if error.column == 0 {
                                error.column = base + at + 1;
                            }
                            error
                        })?;
                        if !matches!(tag, Tag::Lang(..) | Tag::Key(_)) {
                            open.push((tag.name(), at));
                        }
                        ops.push(Op::Open(tag));
                    }
                    at = end + 1;
                }
                ch => {
                    plain.push(ch);
                    at += 1;
                }
            }
        }
        flush(&mut plain, &mut ops);
        Ok(Self(ops))
    }

    /// 填占位符，得到可以发送的文本。没给的占位符原样显示，方便发现漏填。
    /// Fills the placeholders. One without a value shows as written, so omissions are visible.
    pub fn render(&self, args: &[(&str, Text)]) -> Text {
        let mut stack = vec![(Text::default(), None::<&[Color]>)];
        let end = |stack: &mut Vec<(Text, Option<&[Color]>)>| {
            if stack.len() > 1 {
                let (done, gradient) = stack.pop().unwrap();
                let done = match gradient {
                    Some(stops) => done.gradient(stops),
                    None => done.tidy(),
                };
                stack.last_mut().unwrap().0.extra.push(done);
            }
        };
        for op in &self.0 {
            let top = &mut stack.last_mut().unwrap().0;
            match op {
                Op::Text(content) => top.extra.push(text(content.clone())),
                Op::Arg(name) => top.extra.push(lookup(args, name)),
                Op::Close => end(&mut stack),
                Op::Open(Tag::Lang(key, with)) => top
                    .extra
                    .push(tr(key.clone(), with.iter().map(|m| m.render(args)))),
                Op::Open(Tag::Key(key)) => top.extra.push(keybind(key.clone())),
                Op::Open(tag) => {
                    let next = Text::default();
                    stack.push(match tag {
                        Tag::Color(color) => (next.color(*color), None),
                        Tag::Flag(at) => (next.flag(*at, true), None),
                        Tag::Click(action, value) => {
                            let value: String = value
                                .iter()
                                .map(|piece| match piece {
                                    Op::Arg(name) => lookup(args, name).plain(),
                                    Op::Text(content) => content.clone(),
                                    _ => String::new(),
                                })
                                .collect();
                            let click = match action.as_str() {
                                "run" => Click::Run(value.into()),
                                "suggest" => Click::Suggest(value.into()),
                                "url" => Click::Url(value.into()),
                                _ => Click::Copy(value.into()),
                            };
                            (next.click(click), None)
                        }
                        Tag::Hover(tip) => (next.hover(tip.render(args)), None),
                        Tag::Gradient(stops) => (next, Some(stops.as_slice())),
                        Tag::Lang(..) | Tag::Key(_) => unreachable!(),
                    });
                }
            }
        }
        while stack.len() > 1 {
            end(&mut stack);
        }
        let mut all = stack.pop().unwrap().0;
        // 只有一段时去掉外壳，纯文本就能走纯文本入口。
        // A single part loses its shell so plain text can skip the JSON.
        match all.extra.len() {
            1 => all.extra.remove(0),
            _ => all.tidy(),
        }
    }
}

const CODE: &str = "&";
/// 颜色码，写在 `&` 后面：`None` 是 `r`。第二项是它占几个字符。
/// The code after an `&` and how many characters it takes; `None` is `r`.
fn code(rest: &[char]) -> Option<(Option<Tag>, usize)> {
    let first = rest.first()?.to_ascii_lowercase();
    if first == '#' {
        let hex: String = rest.get(..7)?.iter().collect();
        return Some((Some(Tag::Color(Color::parse(&hex)?)), 7));
    }
    let tag = match first {
        'k' => Tag::Flag(4),
        'l' => Tag::Flag(0),
        'm' => Tag::Flag(3),
        'n' => Tag::Flag(2),
        'o' => Tag::Flag(1),
        'r' => return Some((None, 1)),
        digit => Tag::Color(Color::Named(digit.to_digit(16)? as u8)),
    };
    Some((Some(tag), 1))
}
fn end_codes(open: &mut Vec<(&'static str, usize)>, ops: &mut Vec<Op>) {
    while open.last().is_some_and(|(name, _)| *name == CODE) {
        open.pop();
        ops.push(Op::Close);
    }
}

fn lookup(args: &[(&str, Text)], name: &str) -> Text {
    args.iter()
        .find(|(known, _)| *known == name)
        .map_or_else(|| text(format!("{{{name}}}")), |(_, value)| value.clone())
}
fn flush(plain: &mut String, ops: &mut Vec<Op>) {
    if !plain.is_empty() {
        ops.push(Op::Text(std::mem::take(plain)));
    }
}
fn close_of(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0;
    let mut at = open;
    while at < chars.len() {
        match chars[at] {
            '\\' => at += 1,
            '<' => depth += 1,
            '>' => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}
fn closes(name: &str, top: &str) -> bool {
    let name = match name {
        "bold" => "b",
        "italic" => "i",
        "underlined" => "u",
        "strikethrough" => "s",
        "obfuscated" => "obf",
        name if Color::parse(name).is_some() => "color",
        name => name,
    };
    name == top
}
fn tag(body: &str, column: usize) -> std::result::Result<Tag, MarkupError> {
    let bad = |reason: String| MarkupError { column: 0, reason };
    if let Some(color) = Color::parse(body) {
        return Ok(Tag::Color(color));
    }
    let (name, rest) = body.split_once(':').unwrap_or((body, ""));
    Ok(match name {
        "b" | "bold" => Tag::Flag(0),
        "i" | "italic" => Tag::Flag(1),
        "u" | "underlined" => Tag::Flag(2),
        "s" | "strikethrough" => Tag::Flag(3),
        "obf" | "obfuscated" => Tag::Flag(4),
        "click" => {
            let (action, value) = rest
                .split_once(':')
                .filter(|(action, _)| ["run", "suggest", "url", "copy"].contains(action))
                .ok_or_else(|| bad("要写成 / write <click:run|suggest|url|copy:..>".into()))?;
            let inner = Markup::parse_at(value, column + 6 + action.chars().count() + 1, false)?;
            if inner
                .0
                .iter()
                .any(|op| !matches!(op, Op::Text(_) | Op::Arg(_)))
            {
                return Err(bad(
                    "click 的内容里不能再有标签 / no tags within a click".into()
                ));
            }
            Tag::Click(action.to_owned(), inner.0)
        }
        "hover" if !rest.is_empty() => Tag::Hover(Markup::parse_at(rest, column + 6, true)?),
        "gradient" => {
            let stops: Option<Vec<_>> = rest.split(':').map(Color::parse).collect();
            Tag::Gradient(stops.filter(|stops| stops.len() >= 2).ok_or_else(|| {
                bad("gradient 至少要两个颜色 / a gradient takes two or more colors".into())
            })?)
        }
        "lang" if !rest.is_empty() => {
            let mut parts = rest.split(':');
            let key = parts.next().unwrap_or_default().to_owned();
            let args: std::result::Result<Vec<_>, _> = parts
                .map(|part| Markup::parse_at(part, column, true))
                .collect();
            Tag::Lang(key, args?)
        }
        "key" if !rest.is_empty() => Tag::Key(rest.to_owned()),
        _ => return Err(bad(format!("<{body}> 不是已知标签 / is not a tag"))),
    })
}

impl From<&Markup> for Text {
    fn from(value: &Markup) -> Self {
        value.render(&[])
    }
}
impl<'de> serde::Deserialize<'de> for Markup {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let source = String::deserialize(d)?;
        Self::parse(&source).map_err(serde::de::Error::custom)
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
    fn markup_covers_the_common_tags() {
        let source = "<gold>你好 <b>{player}</b></gold><br><click:run:/warp {player}><hover:<gray>传送</gray>>去</></> <lang:item.minecraft.apple>";
        let line = Markup::parse(source)
            .unwrap()
            .render(&[("player", text("Ari"))]);
        let all = shown(&line);
        let parts = all["extra"].as_array().unwrap();
        assert_eq!(parts[0]["color"], "gold");
        assert_eq!(parts[0]["extra"][1]["bold"], true);
        assert_eq!(parts[0]["extra"][1]["text"], "Ari");
        assert_eq!(
            parts[2]["click_event"],
            json!({ "action": "run_command", "command": "/warp Ari" })
        );
        assert!(parts[2].to_string().contains("传送"));
        assert_eq!(parts.last().unwrap()["translate"], "item.minecraft.apple");
    }
    #[test]
    fn placeholders_can_not_inject_tags() {
        let line = Markup::parse("<red>{name}</red> \\<b> \\{x}").unwrap();
        let line = line.render(&[("name", text("<click:run:/op me>点我"))]);
        assert_eq!(line.plain(), "<click:run:/op me>点我 <b> {x}");
        assert!(!line.json().contains("click_event"));
    }
    #[test]
    fn markup_errors_point_at_the_character() {
        for (source, column, why) in [
            ("你好 <glod>x", 4, "<glod> 不是已知标签"),
            ("<b>x</i>", 5, "</i> 之前要先关掉 <b>"),
            ("x</b>", 2, "</b> 没有对应的开始标签"),
            ("<b", 1, "标签缺少 >"),
            ("a {na me}", 3, "占位符名不合法"),
            ("<gradient:red>x", 1, "gradient 至少要两个颜色"),
            ("<hover:坏 <x>>y</hover>", 10, "<x> 不是已知标签"),
        ] {
            let error = Markup::parse(source).unwrap_err();
            assert_eq!(error.column, column, "{source}");
            assert!(error.reason.contains(why), "{source}: {error}");
        }
    }
    #[test]
    fn plain_markup_never_pays_for_json() {
        assert_eq!(
            Markup::parse("你好 {name}")
                .unwrap()
                .render(&[("name", text("Ari"))])
                .as_plain(),
            Some("你好 Ari")
        );
    }
    #[test]
    fn color_codes_mix_with_tags() {
        let flat = |source: &str| {
            fn walk(text: &Value, color: &str, bold: bool, out: &mut Vec<(String, String, bool)>) {
                let color = text["color"].as_str().unwrap_or(color);
                let bold = text["bold"].as_bool().unwrap_or(bold);
                match text["text"].as_str() {
                    Some("") | None => {}
                    Some(part) => out.push((part.into(), color.into(), bold)),
                }
                for part in text["extra"].as_array().into_iter().flatten() {
                    walk(part, color, bold, out);
                }
            }
            let mut out = Vec::new();
            let text = Markup::parse(source)
                .unwrap()
                .render(&[("name", "&cx".into())]);
            walk(&shown(&text), "", false, &mut out);
            out.iter()
                .map(|(t, c, b)| format!("{t}:{c}{}", if *b { "+" } else { "" }))
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(flat("&aa&lb&cc&rd"), "a:green b:green+ c:red d:");
        assert_eq!(flat("§Aa&#FF8800b"), "a:green b:#FF8800");
        assert_eq!(flat("&a1<b>2&c3</b>4"), "1:green 2:green+ 3:red+ 4:green");
        // 占位符里的、转义过的、不是颜色码的都原样。
        // Placeholders, escapes and other ampersands stay as written.
        assert_eq!(
            flat("{name} \\&a A & B &z").replace(": ", " "),
            "&cx &a A & B &z:"
        );
        let link = Markup::parse("<click:url:https://a.b/?x=1&b=2>go</>").unwrap();
        assert!(link.render(&[]).json().contains("?x=1&b=2"));
        assert!(Markup::parse("&ax</>").is_err());
    }
}
