//! 配置和 Play 阶段共享同一代的标签内容。
//! Configuration and play use the same generation's tag payload.

use std::sync::{Arc, LazyLock};

use mc_bamboo_data::{packets, tag_snapshot::TagSnapshot};
use mc_bamboo_protocol::{
    codec::{write_string, write_varint},
    frame::{FrameError, append_frame},
    packet::{ClientboundPacket, configuration::FinishConfiguration},
};

struct Tags<'a, const ID: i32>(&'a TagSnapshot);

impl<const ID: i32> ClientboundPacket for Tags<'_, ID> {
    const ID: i32 = ID;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.0.network_groups().count() as i32);
        for (registry, group) in self.0.network_groups() {
            write_string(out, registry);
            write_varint(out, group.len() as i32);
            group.for_each(|name, ids| {
                write_string(out, name);
                write_varint(out, ids.len() as i32);
                for &id in ids {
                    write_varint(out, id);
                }
            });
        }
    }
}

/// 一次编码的配置结尾和 Play 标签帧。配置跨越重载时比较这份快照。
/// Preencoded configuration tail and play tags. A join keeps the snapshot sent during configuration.
pub struct NetworkTags {
    configuration: Vec<u8>,
    pub(crate) play: Vec<u8>,
}

impl NetworkTags {
    /// 配置里的标签和结束帧。
    /// The tag and finish frames in configuration.
    pub fn configuration(&self) -> &[u8] {
        &self.configuration
    }

    pub(super) fn encode(snapshot: &TagSnapshot) -> Result<Self, FrameError> {
        let mut configuration = Vec::new();
        append_frame(
            &mut configuration,
            &Tags::<{ packets::configuration::clientbound::UPDATE_TAGS }>(snapshot),
        )?;
        append_frame(&mut configuration, &FinishConfiguration)?;
        let mut play = Vec::new();
        append_frame(
            &mut play,
            &Tags::<{ packets::play::clientbound::UPDATE_TAGS }>(snapshot),
        )?;
        Ok(Self {
            configuration,
            play,
        })
    }

    pub(crate) fn core() -> Arc<Self> {
        static CORE: LazyLock<Arc<NetworkTags>> = LazyLock::new(|| {
            Arc::new(NetworkTags::encode(&TagSnapshot::default()).expect("valid core tag packet"))
        });
        Arc::clone(&CORE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_protocol::packet::{configuration, play};

    #[test]
    fn core_frames_match_both_packet_codecs() {
        let core = NetworkTags::core();
        let groups = mc_bamboo_data::tags::TAG_GROUPS;
        let mut config = Vec::new();
        append_frame(&mut config, &configuration::UpdateTags { groups }).unwrap();
        append_frame(&mut config, &FinishConfiguration).unwrap();
        assert_eq!(config, core.configuration);
        let mut expected = Vec::new();
        append_frame(&mut expected, &play::UpdateTags { groups }).unwrap();
        assert_eq!(expected, core.play);
    }
}
