//! 游戏阶段的自定义载荷。 / Play-phase custom payloads.

use mc_bamboo_data::packets::play::clientbound;

use crate::{
    codec::{DecodeError, Reader, write_string},
    components::cursor::{MAX_STRING, identifier_parts},
    packet::ClientboundPacket,
};

/// 未知入站通道的数据上限。 / Inbound fallback payload limit.
pub const SERVERBOUND_PAYLOAD_LIMIT: usize = 32767;
/// 未知出站通道的数据上限。 / Outbound fallback payload limit.
pub const CLIENTBOUND_PAYLOAD_LIMIT: usize = 1048576;

/// 借用帧中的命名空间、路径和剩余字节。 / Borrow a channel and its bytes from a frame.
#[derive(Debug, PartialEq, Eq)]
pub struct IncomingPayload<'a> {
    /// 省略时为 minecraft。 / Defaults to minecraft.
    pub namespace: &'a str,
    /// 标识符路径。 / Channel path.
    pub path: &'a str,
    /// 通道名后的全部字节。 / All bytes following the channel name.
    pub data: &'a [u8],
}

impl<'a> IncomingPayload<'a> {
    /// 读取包体。内置品牌通道在校验后由连接直接丢弃。
    /// Decode a packet body, consuming the built-in brand without forwarding it.
    pub fn read(mut reader: Reader<'a>) -> Result<Option<Self>, DecodeError> {
        let (namespace, path) = identifier_parts(reader.string(MAX_STRING)?)?;
        if (namespace, path) == ("minecraft", "brand") {
            reader.string(MAX_STRING)?;
            reader.finish()?;
            return Ok(None);
        }
        let data = reader.rest();
        if data.len() > SERVERBOUND_PAYLOAD_LIMIT {
            return Err(DecodeError::PayloadTooLarge {
                limit: SERVERBOUND_PAYLOAD_LIMIT,
            });
        }
        Ok(Some(Self {
            namespace,
            path,
            data,
        }))
    }
}

/// 往一个具名通道写入没有额外长度前缀的数据。 / A named channel followed by unframed bytes.
#[derive(Debug, PartialEq, Eq)]
pub struct CustomPayload<'a> {
    channel: &'a str,
    data: &'a [u8],
}

impl<'a> CustomPayload<'a> {
    /// 构造前校验完整通道名和出站上限。 / Check a qualified channel and the outbound limit.
    pub fn new(channel: &'a str, data: &'a [u8]) -> Result<Self, DecodeError> {
        identifier_parts(channel)?;
        if channel.starts_with(':') || !channel.contains(':') || channel.len() > MAX_STRING {
            return Err(DecodeError::InvalidIdentifier);
        }
        if data.len() > CLIENTBOUND_PAYLOAD_LIMIT {
            return Err(DecodeError::PayloadTooLarge {
                limit: CLIENTBOUND_PAYLOAD_LIMIT,
            });
        }
        Ok(Self { channel, data })
    }
}

impl ClientboundPacket for CustomPayload<'_> {
    const ID: i32 = clientbound::CUSTOM_PAYLOAD;
    fn write_body(&self, out: &mut Vec<u8>) {
        write_string(out, self.channel);
        out.extend_from_slice(self.data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::test_util::{frame, hex};

    #[test]
    fn channel_bytes_are_unframed_in_both_directions() {
        let wire = hex("0d 62 75 6e 67 65 65 63 6f 72 64 3a 6d 63 00 ff 02");
        let payload = IncomingPayload::read(Reader::new(&wire)).unwrap().unwrap();
        assert_eq!(
            (payload.namespace, payload.path, payload.data),
            ("bungeecord", "mc", &[0, 255, 2][..])
        );
        let packet = CustomPayload::new("bungeecord:mc", payload.data).unwrap();
        assert_eq!(frame(&packet), [&[0x12, 0x18][..], &wire].concat());
    }

    #[test]
    fn inbound_and_outbound_limits_exclude_the_channel() {
        let mut wire = vec![1, b'x'];
        wire.resize(2 + SERVERBOUND_PAYLOAD_LIMIT, 42);
        let value = IncomingPayload::read(Reader::new(&wire)).unwrap().unwrap();
        assert_eq!(
            (value.namespace, value.path, value.data.len()),
            ("minecraft", "x", 32767)
        );
        wire.push(0);
        assert_eq!(
            IncomingPayload::read(Reader::new(&wire)),
            Err(DecodeError::PayloadTooLarge { limit: 32767 })
        );
        let data = vec![0; CLIENTBOUND_PAYLOAD_LIMIT + 1];
        assert!(CustomPayload::new("foo:bar", &data[..CLIENTBOUND_PAYLOAD_LIMIT]).is_ok());
        assert_eq!(
            CustomPayload::new("foo:bar", &data),
            Err(DecodeError::PayloadTooLarge { limit: 1048576 })
        );
    }

    #[test]
    fn brand_uses_its_string_codec_and_stays_private() {
        for channel in ["brand", ":brand", "minecraft:brand"] {
            let mut wire = Vec::new();
            write_string(&mut wire, channel);
            write_string(&mut wire, "vanilla");
            assert_eq!(IncomingPayload::read(Reader::new(&wire)), Ok(None));
            wire.pop();
            assert_eq!(
                IncomingPayload::read(Reader::new(&wire)),
                Err(DecodeError::UnexpectedEnd)
            );
        }
        assert_eq!(
            IncomingPayload::read(Reader::new(b"\x01A")),
            Err(DecodeError::InvalidIdentifier)
        );
        for channel in ["brand", ":bar", "foo:Bar", "../x:x"] {
            assert_eq!(
                CustomPayload::new(channel, &[]),
                Err(DecodeError::InvalidIdentifier)
            );
        }
    }
}
