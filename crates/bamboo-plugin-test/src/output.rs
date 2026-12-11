use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_nbt::{Accounter, DEFAULT_QUOTA, Reader, json::tag_to_json};
use serde_json::Value;

/// 服务端发给玩家的文本组件。 / Text component sent to a player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text(Value);

impl Text {
    /// 取根组件的字面文本。 / Return the root's literal text, if present.
    pub fn literal(&self) -> Option<&str> {
        self.0.as_str().or_else(|| self.0.get("text")?.as_str())
    }

    /// 整个组件的 JSON 表示。 / JSON representation of the entire component.
    pub fn json(&self) -> String {
        self.0.to_string()
    }
}

/// 假客户端收到的文本。 / Text received by the fake client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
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
