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
