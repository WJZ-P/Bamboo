//! 游戏阶段推送和撤掉资源包。 / Pushing and removing resource packs during play.

use mc_bamboo_data::packets::play::clientbound;

use crate::{
    codec::{write_bool, write_uuid},
    packet::{ClientboundPacket, configuration},
};

/// `ClientboundResourcePackPushPacket`（游戏阶段）。 / `ClientboundResourcePackPushPacket` in play.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResourcePackPush<'a>(pub configuration::ResourcePackPush<'a>);

impl ClientboundPacket for ResourcePackPush<'_> {
    const ID: i32 = clientbound::RESOURCE_PACK_PUSH;

    fn write_body(&self, out: &mut Vec<u8>) {
        self.0.write(out);
    }
}

/// `ClientboundResourcePackPopPacket`，没有编号就是全部。
/// `ClientboundResourcePackPopPacket`; without an id it removes every pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourcePackPop {
    /// 推送时用的编号。 / The id it was pushed with.
    pub id: Option<uuid::Uuid>,
}

impl ClientboundPacket for ResourcePackPop {
    const ID: i32 = clientbound::RESOURCE_PACK_POP;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_bool(out, self.id.is_some());
        if let Some(id) = self.id {
            write_uuid(out, id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::test_util::{body, frame, hex};

    #[test]
    fn play_uses_its_own_ids_with_the_shared_body() {
        let id = uuid::Uuid::from_u64_pair(1, 2);
        let push = configuration::ResourcePackPush {
            id,
            url: "http://a",
            hash: "",
            required: true,
            prompt: None,
        };
        assert_eq!(body(&ResourcePackPush(push)), body(&push));
        assert_eq!(frame(&ResourcePackPush(push))[1], 82);
        assert_eq!(frame(&ResourcePackPop { id: None }), hex("02 51 00"));
        assert_eq!(
            body(&ResourcePackPop { id: Some(id) }),
            hex("01 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 02")
        );
    }
}
