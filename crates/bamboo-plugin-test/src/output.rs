use super::Item;
use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_nbt::{Accounter, DEFAULT_QUOTA, Reader, json::tag_to_json};
use mc_bamboo_protocol::components::{ComponentPatch, cursor::Cursor};
use serde_json::Value;

fn stack(cursor: &mut Cursor<'_>) -> Option<Option<Item>> {
    let count = cursor.varint().ok()?;
    if count == 0 {
        return Some(None);
    }
    let name = mc_bamboo_data::items::ITEMS
        .get(cursor.varint().ok()? as usize)?
        .name;
    ComponentPatch::read(cursor).ok()?;
    Some(Some(Item { name, count }))
}

/// 服务端发给玩家的文本组件。 / Text component sent to a player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text(Value);

impl Text {
    pub(crate) fn new(component: Value) -> Self {
        Self(component)
    }

    /// 客户端显示出来的字：子组件接在后面，翻译键换成英文。
    /// The words a client shows: children appended, translation keys turned into English.
    pub fn plain(&self) -> String {
        crate::wire::plain(&self.0)
    }

    /// 取根组件的字面文本。 / Return the root's literal text, if present.
    pub fn literal(&self) -> Option<&str> {
        self.0.as_str().or_else(|| self.0.get("text")?.as_str())
    }

    /// 整个组件的 JSON 表示。 / JSON representation of the entire component.
    pub fn json(&self) -> String {
        self.0.to_string()
    }
}

impl std::fmt::Display for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.plain())
    }
}

/// 假客户端收到的文本。 / Text received by the fake client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// 开窗包。 / An open screen packet.
    OpenScreen {
        container: i32,
        menu_type: i32,
        title: Text,
    },
    /// 非背包窗口完整同步。 / Full state of a non-inventory menu.
    MenuContent {
        container: i32,
        state: i32,
        slots: Vec<Option<Item>>,
        carried: Option<Item>,
    },
    /// 服务端关窗。 / A server-initiated close.
    CloseScreen(i32),
    /// 原版内联对话框，内容为解码后的网络 NBT。 / Decoded inline dialog.
    Dialog(Value),
    /// 系统消息。 / System message.
    SystemMessage {
        /// 消息内容。 / Message content.
        text: Text,
        /// 是否在快捷栏上方显示。 / Whether displayed above the hotbar.
        overlay: bool,
    },
    /// 标题。 / Title.
    Title(Text),
    /// 副标题。 / Subtitle.
    Subtitle(Text),
}

pub(super) fn decode(id: i32, body: &[u8]) -> Option<Output> {
    let mut wire = mc_bamboo_protocol::codec::Reader::new(body);
    match id {
        clientbound::OPEN_SCREEN => {
            let container = wire.varint().ok()?;
            let menu_type = wire.varint().ok()?;
            let mut reader = Reader::new(wire.rest(), Accounter::new(DEFAULT_QUOTA));
            let tag = reader.any_tag().ok()??;
            let title = Text(tag_to_json(&tag));
            tag.release();
            return Some(Output::OpenScreen {
                container,
                menu_type,
                title,
            });
        }
        clientbound::CONTAINER_SET_CONTENT => {
            let container = wire.varint().ok()?;
            if container == 0 {
                return None;
            }
            let state = wire.varint().ok()?;
            let count = wire.varint().ok()?;
            let mut cursor = Cursor::new(wire.rest());
            let slots = (0..count)
                .map(|_| stack(&mut cursor))
                .collect::<Option<Vec<_>>>()?;
            let carried = stack(&mut cursor)?;
            cursor.finish().ok()?;
            return Some(Output::MenuContent {
                container,
                state,
                slots,
                carried,
            });
        }
        clientbound::CONTAINER_CLOSE => return Some(Output::CloseScreen(wire.varint().ok()?)),
        _ => {}
    }
    if id == clientbound::SHOW_DIALOG {
        // A zero VarInt denotes an inline dialog, otherwise this is a registry ID.
        let (&0, data) = body.split_first()? else {
            return None;
        };
        let mut reader = Reader::new(data, Accounter::new(DEFAULT_QUOTA));
        let tag = reader
            .any_tag()
            .expect("valid dialog")
            .expect("inline definition");
        let dialog = tag_to_json(&tag);
        tag.release();
        return Some(Output::Dialog(dialog));
    }
    if !matches!(
        id,
        clientbound::SYSTEM_CHAT | clientbound::SET_TITLE_TEXT | clientbound::SET_SUBTITLE_TEXT
    ) {
        return None;
    }
    let mut reader = Reader::new(body, Accounter::new(DEFAULT_QUOTA));
    let tag = reader
        .any_tag()
        .expect("有效的出站文本")
        .expect("出站文本存在");
    let text = Text(tag_to_json(&tag));
    tag.release();
    Some(match id {
        clientbound::SYSTEM_CHAT => Output::SystemMessage {
            text,
            overlay: body[reader.read()] != 0,
        },
        clientbound::SET_TITLE_TEXT => Output::Title(text),
        _ => Output::Subtitle(text),
    })
}
