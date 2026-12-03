//! 配置阶段和游玩阶段共用的对话框包。
//!
//! Dialog packets shared by configuration and play.

use mc_bamboo_nbt::{Accounter, Tag};

use crate::{
    codec::{DecodeError, Reader},
    components::cursor::parse_identifier,
};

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
