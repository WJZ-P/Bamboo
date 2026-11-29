//! 在 TCP 上承载数据包的长度前缀帧。
//!
//! 有两种帧，只差长度的上限：
//!
//! - 线上的帧：长度前缀最多三个字节（21 位），官方 `Varint21FrameDecoder` /
//!   `Varint21LengthFieldPrepender`。开了压缩时这个长度量的是压缩后的数据。
//! - 世界线程交给连接任务的帧：一个还没压缩的包，最大 [`MAX_PACKET_LEN`]（官方
//!   `CompressionEncoder` 的上限），长度前缀最多四个字节。不超过 [`MAX_FRAME_LEN`]
//!   时它和线上的帧一字不差，不开压缩的连接直接把它写出去。
//!
//! Length-prefixed frames that carry packets over TCP.
//!
//! There are two kinds, differing only in the length cap:
//!
//! - Wire frames: a length prefix of at most three bytes (21 bits), official
//!   `Varint21FrameDecoder` / `Varint21LengthFieldPrepender`. With compression
//!   on, that length measures the compressed data.
//! - Frames the world thread hands to a connection task: one packet, not yet
//!   compressed, up to [`MAX_PACKET_LEN`] (the official `CompressionEncoder`
//!   cap) with a prefix of at most four bytes. Up to [`MAX_FRAME_LEN`] such a
//!   frame is byte-for-byte a wire frame, and a connection without compression
//!   writes it out as is.

use crate::{
    codec::{decode_varint, encode_varint, write_varint},
    packet::ClientboundPacket,
};

/// 线上帧的长度限制在 21 位以内，正好能放进三个字节的 VarInt。
///
/// A wire frame's length fits 21 bits, exactly a three-byte VarInt.
pub const MAX_FRAME_LEN: usize = (1 << 21) - 1;

/// 一个未压缩的包最长多少字节。官方 `CompressionEncoder` 超过 8388608 就抛异常，
/// `CompressionDecoder.MAXIMUM_UNCOMPRESSED_LENGTH` 是同一个数。
///
/// The longest uncompressed packet. Official `CompressionEncoder` throws past
/// 8388608, the same number as `CompressionDecoder.MAXIMUM_UNCOMPRESSED_LENGTH`.
pub const MAX_PACKET_LEN: usize = 8_388_608;

const MAX_HEADER_LEN: usize = 3;

/// [`MAX_PACKET_LEN`] 的 VarInt 占四个字节。
///
/// The VarInt of [`MAX_PACKET_LEN`] takes four bytes.
const MAX_PACKET_HEADER_LEN: usize = 4;

/// 把 `packet` 写成「包 ID 的 VarInt + 包体」，不带帧长前缀。
///
/// 官方 `StreamCodec.encode` 写进 `FriendlyByteBuf` 的就是这一段；对拍逐刻比它，
/// 线上真正发出去的帧则另有长度前缀。
///
/// Writes the packet as the "VarInt packet id + body" form without the frame
/// length prefix. This is what vanilla's `StreamCodec.encode` puts into a
/// `FriendlyByteBuf`; the oracle compares these bytes tick by tick, while the
/// wire frames carry an additional length prefix.
pub fn packet_body<P: ClientboundPacket>(packet: &P) -> Vec<u8> {
    let mut out = Vec::new();
    write_varint(&mut out, P::ID);
    packet.write_body(&mut out);
    out
}

/// 字节流不是合法帧序列的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("frame length is wider than 21 bits")]
    LengthTooWide,
    #[error("frame length cannot be zero")]
    Empty,
    #[error("frame of {len} bytes exceeds the limit of {max} bytes")]
    TooLong { len: usize, max: usize },
}

/// 缓冲区开头一个完整帧的范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameBounds {
    pub header_len: usize,
    pub payload_len: usize,
}

/// 在 `buffer` 开头查找一个完整的线上帧。
///
/// 数据还不够时返回 `Ok(None)`。超过 `max_len` 的帧在帧头到达时就会被拒绝，
/// 所以不需要先把它的内容缓存下来。
pub fn find_frame(buffer: &[u8], max_len: usize) -> Result<Option<FrameBounds>, FrameError> {
    find_with_header(buffer, MAX_HEADER_LEN, max_len)
}

/// 在 `buffer` 开头查找一个世界线程交来的帧：一个未压缩的包，最长 [`MAX_PACKET_LEN`]。
///
/// Finds one frame handed over by the world thread at the start of `buffer`: an
/// uncompressed packet of at most [`MAX_PACKET_LEN`] bytes.
pub fn find_packet_frame(buffer: &[u8]) -> Result<Option<FrameBounds>, FrameError> {
    find_with_header(buffer, MAX_PACKET_HEADER_LEN, MAX_PACKET_LEN)
}

fn find_with_header(
    buffer: &[u8],
    max_header_len: usize,
    max_len: usize,
) -> Result<Option<FrameBounds>, FrameError> {
    let header = &buffer[..buffer.len().min(max_header_len)];
    let (payload_len, header_len) = match decode_varint(header) {
        Ok((len, header_len)) => (len as usize, header_len),
        Err(_) if header.len() == max_header_len => return Err(FrameError::LengthTooWide),
        Err(_) => return Ok(None),
    };

    if payload_len == 0 {
        return Err(FrameError::Empty);
    }
    if payload_len > max_len {
        return Err(FrameError::TooLong {
            len: payload_len,
            max: max_len,
        });
    }
    if buffer.len() < header_len + payload_len {
        return Ok(None);
    }
    Ok(Some(FrameBounds {
        header_len,
        payload_len,
    }))
}

/// 检查一批世界线程交来的帧能不能原样当线上帧写出去：每一帧都不超过 [`MAX_FRAME_LEN`]。
///
/// 不开压缩的连接用。官方这时由 `Varint21LengthFieldPrepender` 抛异常断开连接。
/// 整批不比一个最大的线上帧长时里面不可能有超长的帧，不用逐帧看。
///
/// Checks that a batch of frames from the world thread can go out unchanged as
/// wire frames: none longer than [`MAX_FRAME_LEN`]. Used by connections without
/// compression, where vanilla's `Varint21LengthFieldPrepender` throws and drops
/// the connection. A batch no longer than one maximal wire frame cannot hold an
/// oversized frame, so it is not walked.
pub fn check_wire_frames(mut frames: &[u8]) -> Result<(), FrameError> {
    if frames.len() <= MAX_HEADER_LEN + MAX_FRAME_LEN {
        return Ok(());
    }
    while !frames.is_empty() {
        let Some(bounds) = find_packet_frame(frames)? else {
            return Ok(());
        };
        if bounds.payload_len > MAX_FRAME_LEN {
            return Err(FrameError::TooLong {
                len: bounds.payload_len,
                max: MAX_FRAME_LEN,
            });
        }
        frames = &frames[bounds.header_len + bounds.payload_len..];
    }
    Ok(())
}

/// 把 `packet` 作为一帧追加到 `out`。
///
/// 用追加的方式，多个数据包可以共用一个缓冲区，一次写入 socket。
/// 出错时 `out` 保持原样。
///
/// 包最长 [`MAX_PACKET_LEN`]。超过 [`MAX_FRAME_LEN`] 的包只有压缩后才发得出去，
/// 由连接任务在写之前判断（[`check_wire_frames`] 和压缩层）。
///
/// The packet may be up to [`MAX_PACKET_LEN`] long. One past [`MAX_FRAME_LEN`]
/// can only leave compressed; the connection task decides that before writing
/// ([`check_wire_frames`] and the compression layer).
pub fn append_frame<P: ClientboundPacket>(out: &mut Vec<u8>, packet: &P) -> Result<(), FrameError> {
    let frame_start = out.len();
    out.extend_from_slice(&[0; MAX_HEADER_LEN]);
    let payload_start = out.len();
    write_varint(out, P::ID);
    packet.write_body(out);

    let payload_len = out.len() - payload_start;
    if payload_len > MAX_PACKET_LEN {
        out.truncate(frame_start);
        return Err(FrameError::TooLong {
            len: payload_len,
            max: MAX_PACKET_LEN,
        });
    }

    // 到这里才知道实际长度。帧头不足三字节时，要把预留的空隙合上；
    // 超过 21 位的包很少见，帧头要四个字节，把包体往后挪一格。
    // Only now is the length known. A header shorter than three bytes closes the
    // reserved gap; the rare packet past 21 bits needs four, so its body moves
    // back by one.
    let (header, header_len) = encode_varint(payload_len as i32);
    if header_len > MAX_HEADER_LEN {
        out.insert(payload_start, 0);
        out[frame_start..frame_start + header_len].copy_from_slice(&header[..header_len]);
        return Ok(());
    }
    out[frame_start..frame_start + header_len].copy_from_slice(&header[..header_len]);
    out.copy_within(payload_start.., frame_start + header_len);
    out.truncate(frame_start + header_len + payload_len);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 内容是 `len` 个零字节的测试数据包。
    struct Filler {
        len: usize,
    }

    impl ClientboundPacket for Filler {
        const ID: i32 = 0x2a;

        fn write_body(&self, out: &mut Vec<u8>) {
            out.resize(out.len() + self.len, 0);
        }
    }

    #[test]
    fn waits_for_a_complete_header() {
        assert_eq!(find_frame(&[], MAX_FRAME_LEN), Ok(None));
        assert_eq!(find_frame(&[0x80], MAX_FRAME_LEN), Ok(None));
        assert_eq!(find_frame(&[0x80, 0x80], MAX_FRAME_LEN), Ok(None));
    }

    #[test]
    fn waits_for_a_complete_payload() {
        assert_eq!(find_frame(&[0x03, 1, 2], MAX_FRAME_LEN), Ok(None));
    }

    #[test]
    fn finds_a_complete_frame_and_ignores_what_follows() {
        let bounds = FrameBounds {
            header_len: 1,
            payload_len: 2,
        };
        assert_eq!(find_frame(&[0x02, 1, 2], MAX_FRAME_LEN), Ok(Some(bounds)));
        assert_eq!(
            find_frame(&[0x02, 1, 2, 0x05, 9], MAX_FRAME_LEN),
            Ok(Some(bounds))
        );
    }

    #[test]
    fn rejects_zero_length() {
        assert_eq!(find_frame(&[0x00], MAX_FRAME_LEN), Err(FrameError::Empty));
    }

    #[test]
    fn rejects_a_length_wider_than_21_bits() {
        assert_eq!(
            find_frame(&[0x80, 0x80, 0x80, 0x01], MAX_FRAME_LEN),
            Err(FrameError::LengthTooWide)
        );
    }

    #[test]
    fn rejects_an_oversized_frame_from_its_header_alone() {
        assert_eq!(
            find_frame(&[0xff, 0xff, 0x7f], 1024),
            Err(FrameError::TooLong {
                len: MAX_FRAME_LEN,
                max: 1024
            })
        );
    }

    #[test]
    fn appended_frames_can_be_found_at_every_header_width() {
        // 负载比内容多一个字节，也就是数据包 ID。
        for body_len in [0, 126, 127, 16_382, 16_383, MAX_FRAME_LEN - 1] {
            let mut out = vec![0xee];
            append_frame(&mut out, &Filler { len: body_len }).unwrap();

            assert_eq!(out[0], 0xee, "bytes before the frame must stay intact");
            let frame = &out[1..];
            let bounds = find_frame(frame, MAX_FRAME_LEN).unwrap().unwrap();
            assert_eq!(bounds.payload_len, body_len + 1);
            assert_eq!(frame.len(), bounds.header_len + bounds.payload_len);
            assert_eq!(frame[bounds.header_len], 0x2a);
            assert!(frame[bounds.header_len + 1..].iter().all(|&byte| byte == 0));
        }
    }

    #[test]
    fn appends_several_frames_to_one_buffer() {
        let mut out = Vec::new();
        append_frame(&mut out, &Filler { len: 1 }).unwrap();
        append_frame(&mut out, &Filler { len: 2 }).unwrap();
        assert_eq!(out, [0x02, 0x2a, 0, 0x03, 0x2a, 0, 0]);
    }

    #[test]
    fn oversized_packet_leaves_the_buffer_unchanged() {
        let mut out = vec![1, 2, 3];
        assert_eq!(
            append_frame(
                &mut out,
                &Filler {
                    len: MAX_PACKET_LEN
                }
            ),
            Err(FrameError::TooLong {
                len: MAX_PACKET_LEN + 1,
                max: MAX_PACKET_LEN
            })
        );
        assert_eq!(out, [1, 2, 3]);
    }

    /// 超过 21 位的包帧头占四个字节，线上帧的查找不认它，包帧的查找认。
    ///
    /// A packet past 21 bits gets a four-byte header: not a wire frame, but a
    /// valid packet frame.
    #[test]
    fn a_packet_past_the_wire_limit_gets_a_four_byte_header() {
        for body_len in [MAX_FRAME_LEN, MAX_FRAME_LEN + 7, MAX_PACKET_LEN - 1] {
            let mut out = vec![0xee];
            append_frame(&mut out, &Filler { len: body_len }).unwrap();
            append_frame(&mut out, &Filler { len: 2 }).unwrap();

            assert_eq!(out[0], 0xee);
            let frame = &out[1..];
            assert_eq!(
                find_frame(frame, MAX_FRAME_LEN),
                Err(FrameError::LengthTooWide)
            );
            let bounds = find_packet_frame(frame).unwrap().unwrap();
            assert_eq!(bounds.header_len, 4);
            assert_eq!(bounds.payload_len, body_len + 1);
            assert_eq!(frame[4], 0x2a);
            assert_eq!(&frame[4 + bounds.payload_len..], [0x03, 0x2a, 0, 0]);
        }
    }

    #[test]
    fn only_batches_of_wire_sized_frames_pass_the_wire_check() {
        let mut small = Vec::new();
        for _ in 0..3 {
            append_frame(
                &mut small,
                &Filler {
                    len: MAX_FRAME_LEN - 1,
                },
            )
            .unwrap();
        }
        assert_eq!(check_wire_frames(&small), Ok(()));
        assert_eq!(check_wire_frames(&[]), Ok(()));

        let mut wide = Vec::new();
        append_frame(&mut wide, &Filler { len: 5 }).unwrap();
        append_frame(&mut wide, &Filler { len: MAX_FRAME_LEN }).unwrap();
        assert_eq!(
            check_wire_frames(&wide),
            Err(FrameError::TooLong {
                len: MAX_FRAME_LEN + 1,
                max: MAX_FRAME_LEN
            })
        );
    }
}
