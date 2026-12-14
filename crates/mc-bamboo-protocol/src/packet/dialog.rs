//! 配置阶段和游玩阶段共用的对话框包。
//!
//! Dialog packets shared by configuration and play.

use mc_bamboo_nbt::{Accounter, Tag};

use crate::{
    codec::{DecodeError, Reader},
    components::cursor::parse_identifier,
};

pub use crate::components::dialog::{LoadScope, with_load_scope};

/// 按当前世界对话框注册表的同步顺序查网络编号。
///
/// Find a built-in dialog's index in the synchronized registry.
pub fn registered_id(name: &str) -> Option<i32> {
    crate::components::dialog::dialog_id(name)
}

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

    /// `ServerLinksDialog.MAP_CODEC` 和对话框列表一样带 `button_width`（缺省 150，1 到 1024）。
    ///
    /// `ServerLinksDialog.MAP_CODEC` carries `button_width` like dialog lists (default 150,
    /// 1 to 1024).
    #[test]
    fn server_links_keep_their_button_width() {
        let dialog = |width: &str| {
            mc_bamboo_nbt::parse_snbt(&format!(
                "{{type:\"minecraft:server_links\",title:\"t\"{width}}}"
            ))
            .unwrap()
        };
        let written = inline_definition(&dialog(",button_width:310")).unwrap();
        let Tag::Compound(fields) = written else {
            panic!("a compound");
        };
        assert!(fields.contains(&("button_width".to_owned(), Tag::Int(310))));
        let Tag::Compound(fields) = inline_definition(&dialog(",button_width:150")).unwrap() else {
            panic!("a compound");
        };
        assert!(!fields.iter().any(|(name, _)| name == "button_width"));
        assert!(inline_definition(&dialog(",button_width:1025")).is_err());
    }

    /// 加载范围里的引用按范围里的键和标签校验，范围结束后回到当前世界。
    ///
    /// Inside a load scope references check against the scope's keys and tags; afterwards the
    /// bound world applies again.
    #[test]
    fn a_load_scope_decides_which_dialogs_exist() {
        let list = |dialogs: &str| {
            mc_bamboo_nbt::parse_snbt(&format!(
                "{{type:\"minecraft:dialog_list\",title:\"t\",dialogs:{dialogs}}}"
            ))
            .unwrap()
        };
        let by_key = list("[\"probe:a\"]");
        let by_tag = list("\"#probe:b\"");
        assert!(inline_definition(&by_key).is_err());
        assert!(inline_definition(&by_tag).is_err());
        let scope = || LoadScope {
            names: vec!["probe:a".to_owned()],
            tags: vec!["probe:b".to_owned()],
        };
        assert!(with_load_scope(scope(), || inline_definition(&by_key)).is_ok());
        assert!(with_load_scope(scope(), || inline_definition(&by_tag)).is_ok());
        assert!(inline_definition(&by_key).is_err());
        assert_eq!(registered_id("minecraft:server_links"), Some(2));
    }
}
