//! F3+I 的查询回包：官方 `ClientboundTagQueryPacket`。
//!
//! The F3+I query reply: vanilla `ClientboundTagQueryPacket`.

use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_nbt::Tag;

use crate::{codec::write_varint, packet::ClientboundPacket};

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

    use super::TagQuery;
    use crate::packet::ClientboundPacket;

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
