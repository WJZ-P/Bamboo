//! 开启压缩之后，帧里的负载换成 [`解压后长度 VarInt`][压缩数据]。
//!
//! 格式和官方 `CompressionEncoder`、`CompressionDecoder` 相同：
//! 长度是 0 时后面是原始的包，长度非 0 时后面是 zlib 压缩的包。
//! 压缩层在帧长前缀里面，所以外层帧的 21 位长度限制仍然管着压缩后的数据。

use std::{cell::RefCell, io::Write};

use flate2::{Compression as Level, Decompress, FlushDecompress, write::ZlibEncoder};

use crate::{
    codec::{DecodeError, MAX_VARINT_LEN, decode_varint, encode_varint, write_varint},
    frame::{FrameError, MAX_FRAME_LEN, MAX_PACKET_LEN, find_packet_frame},
};

/// 官方 `CompressionDecoder.MAXIMUM_UNCOMPRESSED_LENGTH`。解压后超过这个长度的包是畸形的。
pub const MAX_UNCOMPRESSED_LEN: usize = MAX_PACKET_LEN;

/// 压缩层出错的原因。文案和官方的异常相同。
#[derive(Debug, thiserror::Error)]
pub enum CompressionError {
    #[error(transparent)]
    VarInt(#[from] DecodeError),
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error("frame batch ends in the middle of a frame")]
    IncompleteFrame,
    #[error("packet of {len} bytes is too big, the maximum is {max} bytes")]
    PacketTooBig { len: usize, max: usize },
    #[error(
        "badly compressed packet - size of {size} is below the server threshold of {threshold}"
    )]
    BelowThreshold { size: i32, threshold: i32 },
    #[error(
        "badly compressed packet - size of {size} is larger than the protocol maximum of {max}"
    )]
    UncompressedTooLong { size: i32, max: usize },
    #[error(
        "badly compressed packet - the payload inflates to {actual} bytes, not the declared {declared}"
    )]
    LengthMismatch { declared: usize, actual: usize },
    #[error("badly compressed packet - the payload is not valid zlib data")]
    InvalidData,
}

/// 按压缩帧的格式写一个包：够阈值就压缩，不够就写一个 0 长度前缀。
///
/// `threshold` 是服务端的 `network-compression-threshold`，调用方只在它非负时使用压缩层。
pub fn encode(out: &mut Vec<u8>, payload: &[u8], threshold: i32) -> Result<(), CompressionError> {
    if payload.len() > MAX_UNCOMPRESSED_LEN {
        return Err(CompressionError::PacketTooBig {
            len: payload.len(),
            max: MAX_UNCOMPRESSED_LEN,
        });
    }
    if (payload.len() as i32) < threshold {
        write_varint(out, 0);
        out.extend_from_slice(payload);
        return Ok(());
    }

    write_varint(out, payload.len() as i32);
    ENCODER.with(|encoder| {
        let mut encoder = encoder.borrow_mut();
        // 直接追加到已有帧和长度前缀之后。收尾时取回同一份缓冲区。
        // Append after earlier frames and the prefix, then reclaim the buffer at reset.
        *encoder.get_mut() = std::mem::take(out);
        encoder
            .write_all(payload)
            .expect("writing into a Vec cannot fail");
        *out = encoder
            .reset(Vec::new())
            .expect("finishing a Vec cannot fail");
    });
    Ok(())
}

thread_local! {
    /// 每条线程一份 zlib 压缩器，包和包之间复位后复用。新建一份要分配并清零几百 KB
    /// 的状态，刚过阈值的小包这一项比压缩本身还贵；复位之后的状态和新建的一样，
    /// 压出来的字节也一样。和官方一样用 zlib 包装；官方的 Deflater 是 6 级，这里用 5 级，
    /// 真实区块包只大 0.4%，CPU 少四分之一。
    ///
    /// One zlib compressor per thread, reset and reused between packets.
    /// Building one allocates and clears a few hundred KB of state, which costs
    /// more than compressing a packet just over the threshold; a reset
    /// compressor is in the same state as a new one and writes the same bytes.
    /// The zlib wrapper matches vanilla. Vanilla's Deflater uses level 6; level 5 here
    /// makes real chunk packets 0.4% larger for a quarter less CPU.
    static ENCODER: RefCell<ZlibEncoder<Vec<u8>>> =
        RefCell::new(ZlibEncoder::new(Vec::new(), Level::new(5)));
}

/// 读一个压缩帧的负载，返回解压后的包。
///
/// `threshold` 是服务端声明的阈值。和官方一样，长度非 0 但小于阈值的包直接判为畸形。
pub fn decode(payload: &[u8], threshold: i32) -> Result<Vec<u8>, CompressionError> {
    decode_limited(payload, threshold, MAX_UNCOMPRESSED_LEN)
}

/// 和 [`decode`] 相同，但解压后的长度不能超过 `max_len`，在分配内存之前就检查。
///
/// 进入 Play 之前 Bamboo 把帧限制得比官方小，压缩打开后这个限制要管到解压后的包，
/// 不然一个很小的压缩帧也能让服务端分配到协议上限那么大的内存。
pub fn decode_limited(
    payload: &[u8],
    threshold: i32,
    max_len: usize,
) -> Result<Vec<u8>, CompressionError> {
    let max_len = max_len.min(MAX_UNCOMPRESSED_LEN);
    let (declared, header_len) = decode_varint(payload)?;
    let data = &payload[header_len..];
    if declared == 0 {
        return Ok(data.to_vec());
    }
    if declared < threshold {
        return Err(CompressionError::BelowThreshold {
            size: declared,
            threshold,
        });
    }
    if declared as usize > max_len {
        return Err(CompressionError::UncompressedTooLong {
            size: declared,
            max: max_len,
        });
    }

    // 这里 declared 是正数，并且不超过协议上限。
    let declared = declared as usize;
    let mut out = vec![0; declared];
    let mut inflater = Decompress::new(true);
    inflater
        .decompress(data, &mut out, FlushDecompress::Finish)
        .map_err(|_| CompressionError::InvalidData)?;
    // 官方只比较实际解压出的长度：压缩流更长时，前面的 declared 个字节就算数。
    let actual = usize::try_from(inflater.total_out()).unwrap_or(usize::MAX);
    if actual != declared {
        return Err(CompressionError::LengthMismatch { declared, actual });
    }
    Ok(out)
}

/// 把一批未压缩的帧逐个换成压缩帧。
///
/// 世界线程按包组好批次，一次写进 socket；压缩要按包做，所以这里重新拆开每一帧。
pub fn encode_frames(frames: &[u8], threshold: i32) -> Result<Vec<u8>, CompressionError> {
    let mut out = Vec::with_capacity(frames.len());
    let mut rest = frames;
    while !rest.is_empty() {
        // 交来的帧是未压缩的包，最长 8 MiB；压缩后的帧才受 21 位长度管。
        // The frames handed in are uncompressed packets of up to 8 MiB; the
        // 21-bit length governs the compressed frame.
        let Some(bounds) = find_packet_frame(rest)? else {
            return Err(CompressionError::IncompleteFrame);
        };
        let payload = &rest[bounds.header_len..bounds.header_len + bounds.payload_len];

        // 不够阈值的包最常见（移动、转头、定位栏……）：负载前加一个 0，帧长就是负载长加一，
        // 直接写帧头，不用先占位再把整段挪回来。写出的字节和下面的通用路径相同。
        // Packets below the threshold are the common case (movement, head turns,
        // the locator bar...): the payload gets a leading 0, so the frame length
        // is the payload length plus one and the header is written up front
        // instead of reserving room and moving the body back. Same bytes as the
        // general path below.
        if (payload.len() as i32) < threshold && payload.len() <= MAX_UNCOMPRESSED_LEN {
            let body_len = payload.len() + 1;
            if body_len > MAX_FRAME_LEN {
                return Err(FrameError::TooLong {
                    len: body_len,
                    max: MAX_FRAME_LEN,
                }
                .into());
            }
            write_varint(&mut out, body_len as i32);
            out.push(0);
            out.extend_from_slice(payload);
            rest = &rest[bounds.header_len + bounds.payload_len..];
            continue;
        }

        let header_start = out.len();
        out.extend_from_slice(&[0; MAX_VARINT_LEN]);
        let body_start = out.len();
        encode(&mut out, payload, threshold)?;
        let body_len = out.len() - body_start;
        if body_len > MAX_FRAME_LEN {
            return Err(FrameError::TooLong {
                len: body_len,
                max: MAX_FRAME_LEN,
            }
            .into());
        }

        let (header, header_len) = encode_varint(body_len as i32);
        out[header_start..header_start + header_len].copy_from_slice(&header[..header_len]);
        out.copy_within(body_start.., header_start + header_len);
        out.truncate(header_start + header_len + body_len);

        rest = &rest[bounds.header_len + bounds.payload_len..];
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一个未压缩的完整帧。
    fn frame(payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        write_varint(&mut out, payload.len() as i32);
        out.extend_from_slice(payload);
        out
    }

    fn encoded(payload: &[u8], threshold: i32) -> Vec<u8> {
        let mut out = Vec::new();
        encode(&mut out, payload, threshold).unwrap();
        out
    }

    /// 逐帧拆开一批压缩帧，返回解压后的包。
    fn decode_batch(mut frames: &[u8], threshold: i32) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        while !frames.is_empty() {
            let bounds = crate::frame::find_frame(frames, MAX_FRAME_LEN)
                .unwrap()
                .unwrap();
            let end = bounds.header_len + bounds.payload_len;
            packets.push(decode(&frames[bounds.header_len..end], threshold).unwrap());
            frames = &frames[end..];
        }
        packets
    }

    /// 每个包新建一份压缩器（复用之前的做法）。
    fn fresh(payload: &[u8]) -> Vec<u8> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Level::new(5));
        encoder.write_all(payload).unwrap();
        encoder.finish().unwrap()
    }

    /// 有结构的伪随机负载：一小组 64 位字反复出现，夹着成段的 0 和 0xFF，像区块包。
    fn payload(len: usize, seed: u64) -> Vec<u8> {
        let mut state = seed | 1;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let words: Vec<u64> = (0..16).map(|_| next()).collect();
        let mut out = Vec::with_capacity(len);
        while out.len() < len {
            match next() % 8 {
                0 => out.extend(std::iter::repeat_n(0, (next() % 300) as usize)),
                1 => out.extend(std::iter::repeat_n(0xFF, (next() % 300) as usize)),
                _ => out.extend_from_slice(&words[(next() % 16) as usize].to_le_bytes()),
            }
        }
        out.truncate(len);
        out
    }

    #[test]
    fn compression_appends_to_the_existing_batch_across_stream_resets() {
        let mut out = Vec::with_capacity(1 << 20);
        out.extend_from_slice(&[0x82, 1, 0, 42]);
        let original = out.as_ptr();
        let mut expected = out.clone();
        for len in [300, 150_000, 14, 32_768] {
            let bytes = payload(len, len as u64);
            write_varint(&mut expected, len as i32);
            expected.extend_from_slice(&fresh(&bytes));
            encode(&mut out, &bytes, 0).unwrap();
            assert_eq!(out.as_ptr(), original);
            assert_eq!(out, expected);
        }
    }

    /// 复用的压缩器和每次新建的压出一样的字节：各种大小交替着压，复位不留上一个包的状态。
    /// 改坏确认：收尾之后不复位就接着用时，第二个包就出错。
    ///
    /// The reused compressor writes the same bytes as a fresh one for packets of
    /// mixed sizes; a reset leaves nothing behind from the previous packet.
    #[test]
    fn the_reused_compressor_writes_the_same_bytes_as_a_fresh_one() {
        for (index, len) in [300, 40_000, 0, 1, 2_000, 300, 200_000, 7, 30_000]
            .into_iter()
            .enumerate()
        {
            let payload = payload(len, index as u64 + 1);
            let mut out = Vec::new();
            encode(&mut out, &payload, 0).unwrap();
            let (declared, header) = decode_varint(&out).unwrap();
            assert_eq!(declared as usize, len);
            assert_eq!(
                &out[header..],
                fresh(&payload),
                "packet {index}, {len} bytes"
            );
        }
    }

    /// 压缩的吞吐：刚过阈值的小包和区块大小的包，每次新建压缩器 vs 复用。手工跑：
    /// `cargo test -p mc-bamboo-protocol --release --lib compression::tests::encode_throughput -- --ignored --nocapture`。
    ///
    /// Compression throughput for small and chunk-sized packets, a fresh
    /// compressor per packet against the reused one.
    #[test]
    #[ignore = "基准，用 release 手动跑"]
    fn encode_throughput() {
        use std::time::Instant;
        for (len, count) in [(300, 20_000), (2_000, 5_000), (30_000, 500)] {
            let packets: Vec<Vec<u8>> = (0..64).map(|seed| payload(len, seed + 1)).collect();
            let mut fresh_runs = Vec::new();
            let mut reused_runs = Vec::new();
            for _ in 0..5 {
                let start = Instant::now();
                for index in 0..count {
                    std::hint::black_box(fresh(&packets[index % packets.len()]));
                }
                fresh_runs.push(start.elapsed().as_secs_f64() / count as f64);
                let start = Instant::now();
                for index in 0..count {
                    let mut out = Vec::new();
                    encode(&mut out, &packets[index % packets.len()], 0).unwrap();
                    std::hint::black_box(out);
                }
                reused_runs.push(start.elapsed().as_secs_f64() / count as f64);
            }
            fresh_runs.sort_by(f64::total_cmp);
            reused_runs.sort_by(f64::total_cmp);
            let ratio = fresh(&packets[0]).len() as f64 / len as f64;
            println!(
                "BENCH compress {len:6} B: fresh {:8.2} us, reused {:8.2} us per packet (ratio {ratio:.3})",
                fresh_runs[2] * 1e6,
                reused_runs[2] * 1e6,
            );
        }
    }

    #[test]
    fn packets_below_the_threshold_keep_their_bytes() {
        let payload = vec![7; 255];

        assert_eq!(encoded(&payload, 256), [&[0][..], &payload].concat());
    }

    #[test]
    fn packets_at_or_above_the_threshold_are_compressed() {
        for len in [256, 257, 1024] {
            let payload = vec![7; len];
            let compressed = encoded(&payload, 256);

            assert_ne!(compressed[0], 0, "{len} byte packet should be compressed");
            assert_eq!(decode(&compressed, 256).unwrap(), payload);
        }
    }

    #[test]
    fn a_zero_threshold_compresses_every_packet() {
        let payload = [1, 2, 3];
        let compressed = encoded(&payload, 0);

        assert_ne!(compressed[0], 0);
        assert_eq!(decode(&compressed, 0).unwrap(), payload);
    }

    #[test]
    fn the_decoder_refuses_a_compressed_packet_below_the_threshold() {
        let compressed = encoded(&[0; 10], 0);

        assert!(matches!(
            decode(&compressed, 256),
            Err(CompressionError::BelowThreshold {
                size: 10,
                threshold: 256
            })
        ));
    }

    #[test]
    fn the_decoder_refuses_a_declared_size_over_the_protocol_maximum() {
        let mut payload = Vec::new();
        write_varint(&mut payload, MAX_UNCOMPRESSED_LEN as i32 + 1);
        payload.push(0);

        assert!(matches!(
            decode(&payload, 0),
            Err(CompressionError::UncompressedTooLong { size, .. })
                if size == MAX_UNCOMPRESSED_LEN as i32 + 1
        ));
    }

    #[test]
    fn the_decoder_refuses_a_declared_size_over_the_actual_size() {
        let compressed = encoded(&[0; 10], 0);
        let (_, header_len) = decode_varint(&compressed).unwrap();
        let mut lying = Vec::new();
        write_varint(&mut lying, 11);
        lying.extend_from_slice(&compressed[header_len..]);

        assert!(matches!(
            decode(&lying, 0),
            Err(CompressionError::LengthMismatch {
                declared: 11,
                actual: 10
            })
        ));
    }

    #[test]
    fn a_limit_below_the_declared_length_rejects_before_inflating() {
        let mut frame = Vec::new();
        encode(&mut frame, &[7; 2000], 256).expect("够阈值的包能压缩");

        assert!(decode_limited(&frame, 256, 2000).is_ok());
        assert!(matches!(
            decode_limited(&frame, 256, 1024),
            Err(CompressionError::UncompressedTooLong {
                size: 2000,
                max: 1024
            })
        ));
    }

    #[test]
    fn a_stream_that_inflates_to_more_than_declared_stops_at_the_declared_length() {
        // 官方的 Inflater 只往声明大小的缓冲区里写，多出来的部分不看。
        let compressed = encoded(&[7; 20], 0);
        let (_, header_len) = decode_varint(&compressed).unwrap();
        let mut shorter = Vec::new();
        write_varint(&mut shorter, 10);
        shorter.extend_from_slice(&compressed[header_len..]);

        assert_eq!(decode(&shorter, 0).unwrap(), vec![7; 10]);
    }

    #[test]
    fn the_decoder_refuses_corrupt_zlib_data() {
        let mut payload = Vec::new();
        write_varint(&mut payload, 3);
        payload.extend_from_slice(&[0xff, 0xff, 0xff]);

        assert!(matches!(
            decode(&payload, 0),
            Err(CompressionError::InvalidData)
        ));
    }

    #[test]
    fn a_zero_length_prefix_passes_the_payload_through_unchecked() {
        // 官方看到 0 就直接放行，即使包比阈值短。
        let mut payload = vec![0];
        payload.extend_from_slice(&[1, 2, 3]);

        assert_eq!(decode(&payload, 256).unwrap(), [1, 2, 3]);
    }

    #[test]
    fn the_decoder_refuses_a_truncated_varint() {
        assert!(matches!(
            decode(&[0x80], 0),
            Err(CompressionError::VarInt(DecodeError::UnexpectedEnd))
        ));
    }

    #[test]
    fn the_encoder_refuses_a_packet_over_the_protocol_maximum() {
        let payload = vec![0; MAX_UNCOMPRESSED_LEN + 1];

        assert!(matches!(
            encode(&mut Vec::new(), &payload, 256),
            Err(CompressionError::PacketTooBig { len, .. }) if len == MAX_UNCOMPRESSED_LEN + 1
        ));
    }

    #[test]
    fn a_batch_of_frames_is_compressed_packet_by_packet() {
        let mut batch = frame(&[1; 300]);
        batch.extend(frame(&[2; 10]));
        batch.extend(frame(&[3; 700]));

        let compressed = encode_frames(&batch, 256).unwrap();

        assert_eq!(
            decode_batch(&compressed, 256),
            [vec![1; 300], vec![2; 10], vec![3; 700]]
        );
    }

    /// 官方 `CompressionEncoder` 收下不超过 8 MiB 的包，只要压缩后的帧放得进 21 位长度。
    /// 塞满文字的区块能到几 MiB，压缩后很小，不能在 2 MiB 处就拒掉。
    ///
    /// Official `CompressionEncoder` takes packets up to 8 MiB as long as the
    /// compressed frame fits the 21-bit length. A chunk full of text reaches
    /// several MiB and compresses to little; it must not be refused at 2 MiB.
    #[test]
    fn a_packet_over_the_wire_frame_limit_is_compressed_like_any_other() {
        for len in [MAX_FRAME_LEN + 1, 3 << 20, MAX_UNCOMPRESSED_LEN] {
            let mut batch = Vec::new();
            crate::frame::append_frame(&mut batch, &Filler(len - 1)).unwrap();
            batch.extend(frame(&[2; 10]));

            let compressed = encode_frames(&batch, 256).unwrap();

            let packets = decode_batch(&compressed, 256);
            assert_eq!(packets.len(), 2);
            assert_eq!(packets[0].len(), len);
            assert_eq!(packets[0][0], 0x2a);
            assert!(packets[0][1..].iter().all(|&byte| byte == 7));
            assert_eq!(packets[1], [2; 10]);
        }
    }

    #[test]
    fn a_packet_over_the_protocol_maximum_is_not_framed() {
        let mut batch = vec![9];
        assert!(crate::frame::append_frame(&mut batch, &Filler(MAX_UNCOMPRESSED_LEN)).is_err());
        assert_eq!(batch, [9]);
    }

    /// 包体是 `len` 个 7 的测试包，连包 ID 一共 `len + 1` 字节。
    ///
    /// A test packet whose body is `len` sevens, `len + 1` bytes with the id.
    struct Filler(usize);

    impl crate::packet::ClientboundPacket for Filler {
        const ID: i32 = 0x2a;

        fn write_body(&self, out: &mut Vec<u8>) {
            out.resize(out.len() + self.0, 7);
        }
    }

    #[test]
    fn compressing_an_empty_batch_produces_no_bytes() {
        assert!(encode_frames(&[], 256).unwrap().is_empty());
    }

    #[test]
    fn a_batch_that_ends_mid_frame_is_refused() {
        let mut batch = frame(&[1; 10]);
        batch.truncate(batch.len() - 1);

        assert!(matches!(
            encode_frames(&batch, 256),
            Err(CompressionError::IncompleteFrame)
        ));
    }

    /// 加快速路径之前的 [`encode_frames`]，原样留给测试对照。
    ///
    /// [`encode_frames`] before the fast path, kept verbatim for comparison.
    fn encode_frames_reference(frames: &[u8], threshold: i32) -> Result<Vec<u8>, CompressionError> {
        let mut out = Vec::with_capacity(frames.len());
        let mut rest = frames;
        while !rest.is_empty() {
            let Some(bounds) = find_packet_frame(rest)? else {
                return Err(CompressionError::IncompleteFrame);
            };
            let payload = &rest[bounds.header_len..bounds.header_len + bounds.payload_len];
            let header_start = out.len();
            out.extend_from_slice(&[0; MAX_VARINT_LEN]);
            let body_start = out.len();
            encode(&mut out, payload, threshold)?;
            let body_len = out.len() - body_start;
            if body_len > MAX_FRAME_LEN {
                return Err(FrameError::TooLong {
                    len: body_len,
                    max: MAX_FRAME_LEN,
                }
                .into());
            }
            let (header, header_len) = encode_varint(body_len as i32);
            out[header_start..header_start + header_len].copy_from_slice(&header[..header_len]);
            out.copy_within(body_start.., header_start + header_len);
            out.truncate(header_start + header_len + body_len);
            rest = &rest[bounds.header_len + bounds.payload_len..];
        }
        Ok(out)
    }

    /// 一批随机长度的帧（1 字节到阈值两边、跨帧头一字节和两字节的分界 127 / 128），几种阈值下
    /// 和原来的写法逐字节相同。
    ///
    /// Batches of random frame lengths (around the threshold and across the
    /// one/two byte header boundary at 127/128) match the old code byte for
    /// byte under several thresholds.
    #[test]
    fn fast_path_matches_the_general_path() {
        let mut seed = 7_u64;
        let mut next = move |n: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        for threshold in [0, 1, 2, 64, 127, 128, 129, 256, 1024] {
            for _ in 0..40 {
                let mut batch = Vec::new();
                for _ in 0..next(60) + 1 {
                    let len = match next(4) {
                        0 => next(8) as usize + 1,
                        1 => (threshold.max(1) as usize + next(5) as usize)
                            .saturating_sub(2)
                            .max(1),
                        2 => 125 + next(6) as usize,
                        _ => next(600) as usize + 1,
                    };
                    let payload: Vec<u8> = (0..len).map(|i| (i * 31 + len) as u8).collect();
                    batch.extend(frame(&payload));
                }
                assert_eq!(
                    encode_frames(&batch, threshold).unwrap(),
                    encode_frames_reference(&batch, threshold).unwrap(),
                    "threshold {threshold}"
                );
            }
        }
    }

    /// 交替计时：一批 150 个 20–60 字节的小包（聚集时每人每刻收到的那种），阈值 256，
    /// 原来的写法和现在的各编 `BENCH_CALLS` 次（缺省 20000）。
    ///
    /// Alternating timing: a batch of 150 small packets of 20-60 bytes, the
    /// kind each player gets per tick in a crowd, at threshold 256.
    #[test]
    #[ignore = "基准，用 release 手动跑"]
    fn small_frames_bench() {
        let calls: usize = std::env::var("BENCH_CALLS")
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(20_000);
        let mut batch = Vec::new();
        for i in 0..150_usize {
            let payload: Vec<u8> = (0..20 + i % 41).map(|j| (i + j) as u8).collect();
            batch.extend(frame(&payload));
        }
        assert_eq!(
            encode_frames(&batch, 256).unwrap(),
            encode_frames_reference(&batch, 256).unwrap()
        );
        for round in 0..4 {
            let (mut old, mut new) = (0_u128, 0_u128);
            for call in 0..calls {
                let time = |f: fn(&[u8], i32) -> Result<Vec<u8>, CompressionError>| {
                    let start = std::time::Instant::now();
                    std::hint::black_box(f(std::hint::black_box(&batch), 256).unwrap());
                    start.elapsed().as_nanos()
                };
                if call % 2 == 0 {
                    old += time(encode_frames_reference);
                    new += time(encode_frames);
                } else {
                    new += time(encode_frames);
                    old += time(encode_frames_reference);
                }
            }
            println!(
                "SMALL-FRAMES-BENCH round={round} bytes={} old={:.3}us new={:.3}us",
                batch.len(),
                old as f64 / calls as f64 / 1000.0,
                new as f64 / calls as f64 / 1000.0,
            );
        }
    }
}
