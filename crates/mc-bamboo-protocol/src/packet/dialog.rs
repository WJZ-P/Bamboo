//! 配置阶段和游玩阶段共用的对话框包。
//!
//! Dialog packets shared by configuration and play.

use mc_bamboo_nbt::{Accounter, Tag};

use crate::{
    codec::{DecodeError, Reader},
    components::cursor::parse_identifier,
};

/// 按当前世界同步的对话框表查网络编号：核心的三个，加上世界启用的包里的。
///
/// Find a dialog's index in the bound world's synchronized table: the three core dialogs plus
/// those of the world's packs.
pub fn registered_id(name: &str) -> Option<i32> {
    crate::components::dialog::registered_id(name)
}

pub use crate::components::dialog::with_loading_table;

/// 按官方直接 codec 校验和整理内联对话框的字段。
///
/// Validate and normalize an inline dialog for its direct codec.
pub fn inline_definition(tag: &Tag) -> Result<Tag, DecodeError> {
    if !matches!(tag, Tag::Compound(_)) {
        return Err(DecodeError::InvalidComponentValue(
            "expected a dialog definition",
        ));
    }
    crate::components::dialog::rewrite(tag, 0)
}

/// 游玩阶段的对话框引用或内联定义。
///
/// A registry reference or an inline dialog in play.
pub enum ShowDialog<'a> {
    /// 注册表里的对话框，值是线上编号。
    ///
    /// A registered dialog by wire id.
    Registered(i32),
    Inline(&'a Tag),
}

impl super::ClientboundPacket for ShowDialog<'_> {
    const ID: i32 = mc_bamboo_data::packets::play::clientbound::SHOW_DIALOG;

    fn write_body(&self, out: &mut Vec<u8>) {
        match self {
            Self::Registered(id) => crate::codec::write_varint(out, id + 1),
            Self::Inline(tag) => {
                crate::codec::write_varint(out, 0);
                tag.write_network(out);
            }
        }
    }
}

/// 配置阶段直接发送对话框定义，此时客户端还没安装注册表。
///
/// Send a direct definition before the client has installed the registries.
pub struct ConfigurationShowDialog<'a>(pub &'a Tag);

impl super::ClientboundPacket for ConfigurationShowDialog<'_> {
    const ID: i32 = mc_bamboo_data::packets::configuration::clientbound::SHOW_DIALOG;

    fn write_body(&self, out: &mut Vec<u8>) {
        self.0.write_network(out);
    }
}

/// 关闭游玩阶段的对话框。 Close the current play dialog.
pub struct ClearDialog;

impl super::ClientboundPacket for ClearDialog {
    const ID: i32 = mc_bamboo_data::packets::play::clientbound::CLEAR_DIALOG;

    fn write_body(&self, _out: &mut Vec<u8>) {}
}

/// 关闭配置阶段的对话框。 Close the current configuration dialog.
pub struct ConfigurationClearDialog;

impl super::ClientboundPacket for ConfigurationClearDialog {
    const ID: i32 = mc_bamboo_data::packets::configuration::clientbound::CLEAR_DIALOG;

    fn write_body(&self, _out: &mut Vec<u8>) {}
}

/// 玩家点击对话框中的自定义动作。
///
/// A custom action clicked in a dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomClickAction {
    pub id: String,
    pub payload: Option<Tag>,
}

impl CustomClickAction {
    pub(super) fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let id = parse_identifier(reader.string(32767)?)?;
        let bytes = reader.byte_array(65536)?;
        let payload =
            mc_bamboo_nbt::Reader::new(bytes, Accounter::with_depth(32768, 16)).any_tag()?;
        Ok(Self { id, payload })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{write_string, write_varint};
    use crate::packet::{configuration::ConfigurationRequest, play::PlayRequest};
    use mc_bamboo_data::packets::{configuration, play};

    fn decode_both(payload: &[u8]) -> Result<CustomClickAction, DecodeError> {
        let mut frame = vec![configuration::serverbound::CUSTOM_CLICK_ACTION as u8];
        write_string(&mut frame, "test");
        write_varint(&mut frame, payload.len() as i32);
        frame.extend_from_slice(payload);
        let config = ConfigurationRequest::decode(&frame).map(|request| match request {
            ConfigurationRequest::CustomClickAction(action) => action,
            _ => panic!("配置阶段应解码点击包"),
        });
        frame[0] = play::serverbound::CUSTOM_CLICK_ACTION as u8;
        let play = PlayRequest::decode(&frame).map(|request| match request {
            PlayRequest::CustomClickAction(action) => action,
            _ => panic!("游玩阶段应解码点击包"),
        });
        assert_eq!(config, play);
        play
    }

    #[test]
    fn custom_click_action_uses_a_bounded_slice_and_nullable_tag() {
        assert_eq!(
            decode_both(&[0]).unwrap(),
            CustomClickAction {
                id: "minecraft:test".into(),
                payload: None
            }
        );
        assert_eq!(decode_both(&[1, 13]).unwrap().payload, Some(Tag::Byte(13)));
        assert!(decode_both(&[]).is_err());
        assert!(decode_both(&[0; 65536]).is_ok());
        assert!(decode_both(&[0; 65537]).is_err());
    }

    #[test]
    fn custom_click_action_limits_heap_and_depth_separately() {
        let array = |size: usize| {
            let mut tag = vec![7];
            tag.extend_from_slice(&(size as i32).to_be_bytes());
            tag.resize(5 + size, 0);
            tag
        };
        assert!(decode_both(&array(32768 - 24)).is_ok());
        assert!(decode_both(&array(32768 - 23)).is_err());
        let nested = |depth: usize| {
            let mut tag = vec![10];
            for _ in 1..depth {
                tag.extend([10, 0, 0]);
            }
            tag.resize(tag.len() + depth, 0);
            tag
        };
        assert!(decode_both(&nested(16)).is_ok());
        assert!(decode_both(&nested(17)).is_err());
    }
}
