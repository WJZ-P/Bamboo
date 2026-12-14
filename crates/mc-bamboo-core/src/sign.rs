//! 告示牌的内容，对应官方的 `SignText`、`SignTextSlot` 和 `DyeColor`。
//!
//! 每一行是一段文本组件，存的是官方 `ComponentSerialization.CODEC` 编出来的 NBT：纯文本就是
//! 字符串标签，带样式、点击事件的是复合标签。玩家编辑后的行是纯文本组件，样式沿用原来那一行。
//!
//! The content of a sign, matching vanilla `SignText`, `SignTextSlot` and `DyeColor`.
//! Every line is a text component stored as the NBT vanilla `ComponentSerialization.CODEC`
//! produces: plain text is a string tag, styled lines and click events are compounds. A line
//! a player edits becomes a plain text component that keeps the old line's style.

use mc_bamboo_nbt::Tag;

/// 一面告示牌的行数，官方 `SignText.LINES`。
pub const LINES: usize = 4;

/// 一行的最大字符数，官方 `SignText` 的 `MAX_STRING_LENGTH`。
pub const MAX_LINE_CHARS: usize = 384;

/// 空行，官方 `CommonComponents.EMPTY`（`Component.empty()`）编出来是空字符串。
///
/// An empty line: vanilla `CommonComponents.EMPTY` (`Component.empty()`) encodes as an empty
/// string.
pub const EMPTY_LINE: Tag = Tag::String(String::new());

/// 一面告示牌，官方的 `SignText`。
///
/// `filtered` 是聊天过滤后的四行，`None` 表示和原文相同；官方
/// `filteredMessagesForSerialization` 也只在两份不同时才写。
///
/// One side of a sign, vanilla `SignText`. `filtered` holds the four chat-filtered lines;
/// `None` means they equal the raw lines, which is also when vanilla
/// `filteredMessagesForSerialization` leaves them out.
#[derive(Debug, Clone, PartialEq)]
pub struct SignText {
    pub messages: [Tag; LINES],
    pub filtered: Option<Box<[Tag; LINES]>>,
    pub color: DyeColor,
    pub glowing: bool,
}

impl SignText {
    /// 刚放下的告示牌，官方 `SignText.EMPTY`。
    pub const EMPTY: Self = Self {
        messages: [EMPTY_LINE, EMPTY_LINE, EMPTY_LINE, EMPTY_LINE],
        filtered: None,
        color: DyeColor::Black,
        glowing: false,
    };

    /// 四行纯文本。 / Four plain text lines.
    pub fn plain(lines: [&str; LINES]) -> Self {
        Self {
            messages: lines.map(|line| Tag::String(line.to_owned())),
            ..Self::EMPTY
        }
    }

    /// `SignText.getMessages`：开了聊天过滤的玩家看过滤后的四行。
    ///
    /// `SignText.getMessages`: a player with chat filtering sees the filtered lines.
    pub fn messages(&self, filtered: bool) -> &[Tag; LINES] {
        match &self.filtered {
            Some(lines) if filtered => lines,
            _ => &self.messages,
        }
    }

    /// `SignText.Mutable.setLine(index, raw, filtered)`：两份都写，相同时不另存过滤的那份。
    ///
    /// `SignText.Mutable.setLine(index, raw, filtered)`: write both, and drop the filtered copy
    /// when the two end up equal.
    pub fn set_line(&mut self, index: usize, raw: Tag, filtered: Tag) {
        if self.filtered.is_none() && raw == filtered {
            self.messages[index] = raw;
            return;
        }
        let mut lines = self
            .filtered
            .take()
            .unwrap_or_else(|| Box::new(self.messages.clone()));
        lines[index] = filtered;
        self.messages[index] = raw;
        if *lines != self.messages {
            self.filtered = Some(lines);
        }
    }

    /// 读盘时的过滤行：和原文一样就不另存。
    ///
    /// Filtered lines read from disk: not kept separately when they equal the raw lines.
    pub fn with_filtered(mut self, lines: [Tag; LINES]) -> Self {
        self.filtered = (lines != self.messages).then(|| Box::new(lines));
        self
    }

    /// `SignText.hasEditableText`：每一行都是空组件或者纯文本内容（`PlainTextContents`），
    /// 只看根节点的内容，样式和子节点不管。
    ///
    /// `SignText.hasEditableText`: every line is the empty component or has plain text contents
    /// (`PlainTextContents`); only the root contents count, not the style or siblings.
    pub fn has_editable_text(&self, filtered: bool) -> bool {
        self.messages(filtered).iter().all(is_plain_text)
    }

    /// `SignText.withColor`：颜色没变时原样返回。
    pub fn with_color(self, color: DyeColor) -> Self {
        if self.color == color {
            self
        } else {
            Self { color, ..self }
        }
    }

    /// `SignText.withGlowingText`。
    pub fn with_glowing_text(self, glowing: bool) -> Self {
        if self.glowing == glowing {
            self
        } else {
            Self { glowing, ..self }
        }
    }
}

impl Default for SignText {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// 根节点的内容是不是纯文本：字符串标签，带 `text` 键（或者 `type` 是 `text`）的复合标签；
/// 列表看第一项（官方 `createFromList` 拿第一项当根）。
///
/// Whether the root contents are plain text: a string tag, a compound with a `text` key (or
/// `type` set to `text`); a list looks at its first entry (vanilla `createFromList` makes it the
/// root).
pub fn is_plain_text(line: &Tag) -> bool {
    match line {
        Tag::String(_) => true,
        Tag::List(items) => items.first().is_some_and(is_plain_text),
        Tag::Compound(entries) => {
            match entries
                .iter()
                .find(|(key, _)| key == "type")
                .map(|(_, value)| value)
            {
                Some(Tag::String(kind)) => kind == "text",
                Some(_) => false,
                None => entries.iter().any(|(key, _)| key == "text"),
            }
        }
        _ => false,
    }
}

/// 一行的样式：复合标签里除了内容和 `extra` 以外的键（官方 `Component.getStyle`）。
/// 字符串标签和列表的根没有样式时是空的。
///
/// A line's style: the keys of a compound other than its contents and `extra` (vanilla
/// `Component.getStyle`). Empty for a string tag or a list whose root has none.
pub fn line_style(line: &Tag) -> Vec<(String, Tag)> {
    match line {
        Tag::List(items) => items.first().map(line_style).unwrap_or_default(),
        Tag::Compound(entries) => entries
            .iter()
            .filter(|(key, _)| STYLE_KEYS.contains(&key.as_str()))
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

/// 官方 `Style.Serializer.MAP_CODEC` 的键。 / The keys of vanilla `Style.Serializer.MAP_CODEC`.
const STYLE_KEYS: [&str; 11] = [
    "color",
    "shadow_color",
    "bold",
    "italic",
    "underlined",
    "strikethrough",
    "obfuscated",
    "click_event",
    "hover_event",
    "insertion",
    "font",
];

/// `Component.literal(text).setStyle(style)` 编出来的 NBT：没有样式时是字符串标签，
/// 否则是先 `text` 再样式键的复合标签（官方编码器的字段顺序）。
///
/// The NBT of `Component.literal(text).setStyle(style)`: a string tag without a style,
/// otherwise a compound with `text` first and then the style keys (vanilla encoder order).
pub fn styled_literal(text: String, style: Vec<(String, Tag)>) -> Tag {
    if style.is_empty() {
        return Tag::String(text);
    }
    let mut entries = Vec::with_capacity(style.len() + 1);
    entries.push(("text".to_owned(), Tag::String(text)));
    entries.extend(style);
    Tag::Compound(entries)
}

/// 这一行根节点样式里的点击事件（官方 `Style.getClickEvent()`）。
///
/// The click event in this line's root style (vanilla `Style.getClickEvent()`).
pub fn click_event(line: &Tag) -> Option<&[(String, Tag)]> {
    let style_owner = match line {
        Tag::List(items) => items.first()?,
        other => other,
    };
    let Tag::Compound(entries) = style_owner else {
        return None;
    };
    match entries
        .iter()
        .find(|(key, _)| key == "click_event")
        .map(|(_, value)| value)?
    {
        Tag::Compound(event) => Some(event),
        _ => None,
    }
}

/// 点击事件的动作名（官方 `ClickEvent.action()`）。
///
/// The click event's action name (vanilla `ClickEvent.action()`).
pub fn click_action(line: &Tag) -> Option<&str> {
    match click_event(line)?
        .iter()
        .find(|(key, _)| key == "action")
        .map(|(_, value)| value)?
    {
        Tag::String(action) => Some(action),
        _ => None,
    }
}

/// 告示牌的哪一面，枚举值就是网络上的 ID。官方 `SignTextSlot`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignTextSlot {
    Back = 0,
    Front = 1,
}

impl SignTextSlot {
    /// 从网络 ID 解码。官方用的 ID 映射越界时取默认值，也就是背面。
    pub const fn from_id(id: i32) -> Self {
        match id {
            1 => Self::Front,
            _ => Self::Back,
        }
    }

    /// 网络 ID。
    pub const fn id(self) -> i32 {
        self as i32
    }
}

/// 告示牌的一面加上两面共用的状态，对应官方 `SignBlockEntity` 存下来的字段。
#[derive(Debug, Clone, PartialEq)]
pub struct SignContent {
    pub front: SignText,
    pub back: SignText,
    pub waxed: bool,
    /// 官方 `allow_op_features`：为真时点击事件才真的执行，读进来的行按告示牌来源展开。
    ///
    /// Vanilla `allow_op_features`: only then do click events run, and loaded lines resolve
    /// against the sign as a source.
    pub allow_op_features: bool,
    /// 正在编辑的玩家的 UUID，官方 `playerWhoMayEdit`。离线模式用不到账号，只比较字节。
    pub editor: Option<[u8; 16]>,
}

impl SignContent {
    /// 还没写过的告示牌。
    pub const BLANK: Self = Self {
        front: SignText::EMPTY,
        back: SignText::EMPTY,
        waxed: false,
        allow_op_features: false,
        editor: None,
    };

    /// 这一面的文字。
    pub const fn text(&self, slot: SignTextSlot) -> &SignText {
        match slot {
            SignTextSlot::Front => &self.front,
            SignTextSlot::Back => &self.back,
        }
    }

    /// 改写这一面的文字。
    pub const fn text_mut(&mut self, slot: SignTextSlot) -> &mut SignText {
        match slot {
            SignTextSlot::Front => &mut self.front,
            SignTextSlot::Back => &mut self.back,
        }
    }
}

impl Default for SignContent {
    fn default() -> Self {
        Self::BLANK
    }
}

/// 告示牌的颜色，枚举值就是网络上的 ID。官方 `DyeColor`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DyeColor {
    White = 0,
    Orange = 1,
    Magenta = 2,
    LightBlue = 3,
    Yellow = 4,
    Lime = 5,
    Pink = 6,
    Gray = 7,
    LightGray = 8,
    Cyan = 9,
    Purple = 10,
    Blue = 11,
    Brown = 12,
    Green = 13,
    Red = 14,
    Black = 15,
}

impl DyeColor {
    /// 全部颜色，顺序就是官方的 `VALUES`。
    pub const ALL: [Self; 16] = [
        Self::White,
        Self::Orange,
        Self::Magenta,
        Self::LightBlue,
        Self::Yellow,
        Self::Lime,
        Self::Pink,
        Self::Gray,
        Self::LightGray,
        Self::Cyan,
        Self::Purple,
        Self::Blue,
        Self::Brown,
        Self::Green,
        Self::Red,
        Self::Black,
    ];

    /// 从网络 ID 解码。越界时官方取映射的默认值，也就是白色。
    pub const fn from_id(id: i32) -> Self {
        if id >= 0 && id < Self::ALL.len() as i32 {
            Self::ALL[id as usize]
        } else {
            Self::White
        }
    }

    /// 网络 ID。
    pub const fn id(self) -> i32 {
        self as i32
    }

    /// 官方的序列化名，比如 `light_blue`。NBT 和聊天格式里都用它。
    pub const fn name(self) -> &'static str {
        match self {
            Self::White => "white",
            Self::Orange => "orange",
            Self::Magenta => "magenta",
            Self::LightBlue => "light_blue",
            Self::Yellow => "yellow",
            Self::Lime => "lime",
            Self::Pink => "pink",
            Self::Gray => "gray",
            Self::LightGray => "light_gray",
            Self::Cyan => "cyan",
            Self::Purple => "purple",
            Self::Blue => "blue",
            Self::Brown => "brown",
            Self::Green => "green",
            Self::Red => "red",
            Self::Black => "black",
        }
    }

    /// 官方 `DyeColor.getFireworkColor()`：烟花的颜色，和服务端版本绑定的 RGB 常量。
    pub const fn firework_color(self) -> i32 {
        match self {
            Self::White => 0x00F0_F0F0,
            Self::Orange => 0x00EB_8844,
            Self::Magenta => 0x00C3_54CD,
            Self::LightBlue => 0x0066_89D3,
            Self::Yellow => 0x00DE_CF2A,
            Self::Lime => 0x0041_CD34,
            Self::Pink => 0x00D8_8198,
            Self::Gray => 0x0043_4343,
            Self::LightGray => 0x00AB_ABAB,
            Self::Cyan => 0x0028_7697,
            Self::Purple => 0x007B_2FBE,
            Self::Blue => 0x0025_3192,
            Self::Brown => 0x0051_301A,
            Self::Green => 0x003B_511A,
            Self::Red => 0x00B3_312C,
            Self::Black => 0x001E_1B1B,
        }
    }

    /// 官方 `DyeColor.getTextureDiffuseColor()`：带不透明 alpha (`0xFF`) 的 ARGB 常量，
    /// 信标光柱染色和染色玻璃用它。
    ///
    /// Official `DyeColor.getTextureDiffuseColor()`: opaque ARGB (`0xFF_RRGGBB`), used by
    /// beacon beams and stained glass.
    pub const fn texture_diffuse_color(self) -> i32 {
        let rgb: u32 = match self {
            Self::White => 0x00F9_FFFE,
            Self::Orange => 0x00F9_801D,
            Self::Magenta => 0x00C7_4EBD,
            Self::LightBlue => 0x003A_B3DA,
            Self::Yellow => 0x00FE_D83D,
            Self::Lime => 0x0080_C71F,
            Self::Pink => 0x00F3_8BAA,
            Self::Gray => 0x0047_4F52,
            Self::LightGray => 0x009D_9D97,
            Self::Cyan => 0x0016_9C9C,
            Self::Purple => 0x0089_32B8,
            Self::Blue => 0x003C_44AA,
            Self::Brown => 0x0083_5432,
            Self::Green => 0x005E_7C16,
            Self::Red => 0x00B0_2E26,
            Self::Black => 0x001D_1D21,
        };
        (0xFF00_0000_u32 | rgb) as i32
    }
}

/// `ChatFormatting.stripFormatting`：去掉 `§` 加一个格式码。
///
/// 官方的正则 `(?i)§[0-9A-FK-OR]` 从左往右不重叠地替换，所以 `§§a` 只去掉后面一对，
/// 留下前面那个 `§`。这里按同样的顺序一个字符一个字符地看。
pub fn strip_formatting(text: &str) -> String {
    let mut stripped = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '§' && characters.peek().copied().is_some_and(is_format_code) {
            characters.next();
        } else {
            stripped.push(character);
        }
    }
    stripped
}

/// 格式码：颜色 `0-9A-F`、样式 `K-O`、重置 `R`，不分大小写。
fn is_format_code(character: char) -> bool {
    matches!(
        character.to_ascii_lowercase(),
        '0'..='9' | 'a'..='f' | 'k'..='o' | 'r'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_text_is_editable() {
        let empty = SignText::EMPTY;
        assert!(empty.has_editable_text(false));
        assert_eq!(empty.color, DyeColor::Black);
        assert!(!empty.glowing);
        assert_eq!(
            SignContent::BLANK.text(SignTextSlot::Front),
            &SignText::EMPTY
        );
    }

    fn compound(entries: &[(&str, Tag)]) -> Tag {
        Tag::Compound(
            entries
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect(),
        )
    }

    /// `hasEditableText`：只看根节点的内容是不是 `PlainTextContents`。
    ///
    /// `hasEditableText` only checks whether the root contents are `PlainTextContents`.
    #[test]
    fn only_plain_text_roots_are_editable() {
        let styled = compound(&[
            ("text", Tag::String("hi".to_owned())),
            ("color", Tag::String("red".to_owned())),
        ]);
        let translated =
            compound(&[("translate", Tag::String("block.minecraft.stone".to_owned()))]);
        let mut text = SignText::EMPTY;
        text.messages[0] = styled;
        assert!(text.has_editable_text(false));
        text.messages[1] = translated.clone();
        assert!(!text.has_editable_text(false));
        // 过滤后的那一份才是开了过滤的玩家看的。
        // The filtered copy is what a filtering player checks.
        let mut filtered = SignText::EMPTY;
        filtered.messages[1] = translated;
        let filtered = SignText::EMPTY.with_filtered(filtered.messages);
        assert!(filtered.has_editable_text(false));
        assert!(!filtered.has_editable_text(true));
        assert!(is_plain_text(&Tag::List(vec![Tag::String("a".to_owned())])));
        assert!(!is_plain_text(&compound(&[
            ("type", Tag::String("keybind".to_owned())),
            ("text", Tag::String("a".to_owned())),
        ])));
    }

    /// `setLine` 两份都写；相同时不另存过滤的那份。
    ///
    /// `setLine` writes both copies and drops the filtered one once they are equal.
    #[test]
    fn set_line_keeps_the_filtered_copy_only_while_it_differs() {
        let mut text = SignText::EMPTY;
        text.set_line(
            0,
            Tag::String("raw".to_owned()),
            Tag::String("raw".to_owned()),
        );
        assert_eq!(text.filtered, None);
        text.set_line(
            1,
            Tag::String("bad".to_owned()),
            Tag::String("***".to_owned()),
        );
        assert_eq!(text.messages(true)[1], Tag::String("***".to_owned()));
        assert_eq!(text.messages(false)[1], Tag::String("bad".to_owned()));
        text.set_line(
            1,
            Tag::String("ok".to_owned()),
            Tag::String("ok".to_owned()),
        );
        assert_eq!(text.filtered, None);
    }

    /// 编辑后的行是带原来样式的纯文本组件，没有样式时是字符串标签。
    ///
    /// An edited line is a plain text component with the old style; a string tag without one.
    #[test]
    fn edited_lines_keep_the_old_style() {
        let old = compound(&[
            ("text", Tag::String("old".to_owned())),
            ("extra", Tag::List(vec![Tag::String("x".to_owned())])),
            ("bold", Tag::Byte(1)),
        ]);
        assert_eq!(
            styled_literal("new".to_owned(), line_style(&old)),
            compound(&[
                ("text", Tag::String("new".to_owned())),
                ("bold", Tag::Byte(1)),
            ])
        );
        assert_eq!(
            styled_literal("new".to_owned(), line_style(&Tag::String("old".to_owned()))),
            Tag::String("new".to_owned())
        );
    }

    #[test]
    fn click_actions_are_read_from_the_root_style() {
        let line = compound(&[
            ("text", Tag::String("go".to_owned())),
            (
                "click_event",
                compound(&[
                    ("action", Tag::String("run_command".to_owned())),
                    ("command", Tag::String("say hi".to_owned())),
                ]),
            ),
        ]);
        assert_eq!(click_action(&line), Some("run_command"));
        assert_eq!(click_action(&Tag::String("go".to_owned())), None);
    }

    #[test]
    fn changing_a_style_returns_a_new_text_only_when_it_changes() {
        let text = SignText::EMPTY;
        assert_eq!(text.clone().with_color(DyeColor::Black), text);
        assert_eq!(text.clone().with_glowing_text(false), text);
        assert_ne!(text.clone().with_color(DyeColor::Red), text);
        assert_ne!(text.clone().with_glowing_text(true), text);
    }

    #[test]
    fn slots_read_back_the_side_they_name() {
        let mut content = SignContent::BLANK;
        content.text_mut(SignTextSlot::Front).messages[0] = Tag::String("front".to_owned());
        content.text_mut(SignTextSlot::Back).messages[0] = Tag::String("back".to_owned());
        assert_eq!(content.front.messages[0], Tag::String("front".to_owned()));
        assert_eq!(content.back.messages[0], Tag::String("back".to_owned()));
    }

    #[test]
    fn slot_ids_are_back_zero_and_front_one() {
        assert_eq!(SignTextSlot::from_id(0), SignTextSlot::Back);
        assert_eq!(SignTextSlot::from_id(1), SignTextSlot::Front);
        // 官方 ID 映射越界时取默认值。
        assert_eq!(SignTextSlot::from_id(2), SignTextSlot::Back);
        assert_eq!(SignTextSlot::from_id(-1), SignTextSlot::Back);
        assert_eq!(SignTextSlot::Front.id(), 1);
    }

    #[test]
    fn dye_ids_and_names_follow_the_registry() {
        assert_eq!(DyeColor::ALL.len(), 16);
        for (id, color) in DyeColor::ALL.into_iter().enumerate() {
            assert_eq!(color.id(), id as i32);
            assert_eq!(DyeColor::from_id(id as i32), color);
        }
        assert_eq!(DyeColor::LightBlue.name(), "light_blue");
        assert_eq!(DyeColor::LightGray.name(), "light_gray");
        assert_eq!(DyeColor::Black.name(), "black");
        // 越界时官方取映射的默认值。
        assert_eq!(DyeColor::from_id(16), DyeColor::White);
        assert_eq!(DyeColor::from_id(-1), DyeColor::White);
        assert_eq!(
            DyeColor::White.texture_diffuse_color(),
            0xFF_F9FFFE_u32 as i32
        );
        assert_eq!(
            DyeColor::Red.texture_diffuse_color(),
            0xFF_B02E26_u32 as i32
        );
        assert_eq!(
            DyeColor::Black.texture_diffuse_color(),
            0xFF_1D1D21_u32 as i32
        );
    }

    #[test]
    fn formatting_codes_are_removed_and_nothing_else_is() {
        let cases = [
            ("plain", "plain"),
            ("§a绿色", "绿色"),
            ("§L§NBold§r", "Bold"),
            ("§1§2§3§4§5§6§7§8§9§0", ""),
            // 不认识的格式码保留。
            ("§z§", "§z§"),
            // 正则不重叠：第一对里第二个 `§` 不是格式码，留下它。
            ("§§a", "§"),
            // 中文和代理对不受影响。
            ("竹🎋§x", "竹🎋§x"),
        ];
        for (input, expected) in cases {
            assert_eq!(strip_formatting(input), expected, "input {input:?}");
        }
    }
}
