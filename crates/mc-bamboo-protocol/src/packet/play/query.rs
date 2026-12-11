//! F3+I 的查询回包（官方 `ClientboundTagQueryPacket`）和进服时的服务器数据
//! （`ClientboundServerDataPacket`）。
//!
//! The F3+I query reply (vanilla `ClientboundTagQueryPacket`) and the server data sent on
//! join (`ClientboundServerDataPacket`).

use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_nbt::Tag;

use crate::{
    codec::{write_bool, write_byte_array, write_varint},
    packet::ClientboundPacket,
    text::Component,
};

/// `ClientboundServerDataPacket`：介绍文字和可选的图标（PNG 原始字节）。
///
/// `ClientboundServerDataPacket`: the description and an optional icon (raw PNG bytes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ServerData<'a> {
    pub motd: &'a Component,
    pub icon: Option<&'a [u8]>,
}

impl ClientboundPacket for ServerData<'_> {
    const ID: i32 = clientbound::SERVER_DATA;

    fn write_body(&self, out: &mut Vec<u8>) {
        self.motd.write(out);
        write_bool(out, self.icon.is_some());
        if let Some(icon) = self.icon {
            write_byte_array(out, icon);
        }
    }
}

/// `ClientboundTagQueryPacket`：事务号加一个可空的复合标签（`writeNbt(null)` 写一个
/// `TAG_End` 字节）。
///
/// `ClientboundTagQueryPacket`: the transaction id and a nullable compound
/// (`writeNbt(null)` writes one `TAG_End` byte).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TagQuery<'a> {
    pub transaction_id: i32,
    pub tag: Option<&'a Tag>,
}

impl ClientboundPacket for TagQuery<'_> {
    const ID: i32 = clientbound::TAG_QUERY;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.transaction_id);
        match self.tag {
            Some(tag) => tag.write_network(out),
            None => out.push(0),
        }
    }
}

/// `ClientboundTestInstanceBlockStatus`：测试实例方块界面上的说明文字和可选的结构尺寸。
///
/// `ClientboundTestInstanceBlockStatus`: the description shown on the test instance block
/// screen and an optional structure size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TestInstanceBlockStatus<'a> {
    pub status: &'a Component,
    pub size: Option<[i32; 3]>,
}

impl ClientboundPacket for TestInstanceBlockStatus<'_> {
    const ID: i32 = clientbound::TEST_INSTANCE_BLOCK_STATUS;

    fn write_body(&self, out: &mut Vec<u8>) {
        self.status.write(out);
        write_bool(out, self.size.is_some());
        for value in self.size.into_iter().flatten() {
            write_varint(out, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_nbt::Tag;

    use super::{ServerData, TagQuery};
    use crate::{packet::ClientboundPacket, text::Component};

    #[test]
    fn server_data_is_the_motd_and_an_optional_byte_array() {
        let motd = Component::text("m");
        let mut out = Vec::new();
        ServerData {
            motd: &motd,
            icon: Some(&[7, 8]),
        }
        .write_body(&mut out);
        assert_eq!(out, [8, 0, 1, b'm', 1, 2, 7, 8]);
        let mut out = Vec::new();
        ServerData {
            motd: &motd,
            icon: None,
        }
        .write_body(&mut out);
        assert_eq!(out, [8, 0, 1, b'm', 0]);
    }

    #[test]
    fn test_instance_status_is_a_component_and_an_optional_vec3i() {
        let status = Component::text("s");
        let mut out = Vec::new();
        super::TestInstanceBlockStatus {
            status: &status,
            size: Some([1, 300, -1]),
        }
        .write_body(&mut out);
        assert_eq!(
            out,
            [
                8, 0, 1, b's', 1, 1, 0xac, 0x02, 0xff, 0xff, 0xff, 0xff, 0x0f
            ]
        );
        let mut out = Vec::new();
        super::TestInstanceBlockStatus {
            status: &status,
            size: None,
        }
        .write_body(&mut out);
        assert_eq!(out, [8, 0, 1, b's', 0]);
    }

    #[test]
    fn a_missing_tag_is_one_end_byte() {
        let mut out = Vec::new();
        TagQuery {
            transaction_id: 300,
            tag: None,
        }
        .write_body(&mut out);
        assert_eq!(out, [0xac, 0x02, 0x00]);
        let mut out = Vec::new();
        let tag = Tag::Compound(vec![("a".to_owned(), Tag::Int(1))]);
        TagQuery {
            transaction_id: 1,
            tag: Some(&tag),
        }
        .write_body(&mut out);
        assert_eq!(out[0], 1);
        assert_eq!(out[1], 10);
    }
}
