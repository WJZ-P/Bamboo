//! 配置和 Play 阶段共享同一代的标签内容。
//! Configuration and play use the same generation's tag payload.

use std::sync::{Arc, LazyLock};

use mc_bamboo_data::{packets, tag_snapshot::TagSnapshot};
use mc_bamboo_protocol::{
    codec::{write_string, write_varint},
    frame::{FrameError, append_frame},
    packet::ClientboundPacket,
};

use crate::SharedFrames;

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

/// 一次编码的配置和 Play 标签帧。配置跨越重载时比较这份快照。
/// Preencoded configuration and play tag frames. A join keeps the snapshot sent during configuration.
pub struct NetworkTags {
    configuration: SharedFrames,
    pub(crate) play: Vec<u8>,
}

impl NetworkTags {
    /// 配置阶段的标签帧。进服的人都发同一份，压缩也只压一次。
    /// The configuration tag frame, the same for everyone who joins and compressed once.
    pub fn configuration(&self) -> &SharedFrames {
        &self.configuration
    }

    pub(super) fn encode(snapshot: &TagSnapshot) -> Result<Self, FrameError> {
        let mut configuration = Vec::new();
        append_frame(
            &mut configuration,
            &Tags::<{ packets::configuration::clientbound::UPDATE_TAGS }>(snapshot),
        )?;
        let mut play = Vec::new();
        append_frame(
            &mut play,
            &Tags::<{ packets::play::clientbound::UPDATE_TAGS }>(snapshot),
        )?;
        Ok(Self {
            configuration: SharedFrames::new(configuration),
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
    fn waking_configuration_observes_the_published_world_tags() {
        let (connection, mut world) = crate::inbound::channel();
        let mut custom = TagSnapshot::default();
        custom.bind(
            "minecraft:item",
            [("probe:empty".into(), Vec::new())].into(),
        );
        let selected = Arc::new(NetworkTags::encode(&custom).unwrap());
        let (notify, observed) = std::sync::mpsc::channel();
        world.on_initial_tags(move || notify.send(connection.configuration_tags()).unwrap());
        world.publish_initial_tags(&selected);
        assert!(Arc::ptr_eq(&observed.try_recv().unwrap(), &selected));
    }

    #[test]
    fn core_frames_match_both_packet_codecs() {
        let core = NetworkTags::core();
        let groups = mc_bamboo_data::tags::TAG_GROUPS;
        let mut config = Vec::new();
        append_frame(&mut config, &configuration::UpdateTags { groups }).unwrap();
        assert_eq!(config, core.configuration.raw());
        let mut expected = Vec::new();
        append_frame(&mut expected, &play::UpdateTags { groups }).unwrap();
        assert_eq!(expected, core.play);
    }
}
