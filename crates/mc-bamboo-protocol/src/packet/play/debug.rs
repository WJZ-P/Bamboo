//! 调试订阅与跟踪包。 / Debug subscriptions and tracking packets.

use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::packets::play::clientbound;

use crate::{
    codec::{DecodeError, Reader, write_block_pos, write_bool, write_i64, write_varint},
    packet::ClientboundPacket,
};

/// 按内置注册顺序编号。 / In built-in registry order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DebugSubscription {
    /// 独立服的刻耗时。 / Dedicated server tick time.
    TickTime,
    /// 蜜蜂。 / Bees.
    Bees,
    /// 大脑。 / Brains.
    Brains,
    /// 旋风人。 / Breezes.
    Breezes,
    /// 目标选择器。 / Goal selectors.
    GoalSelectors,
    /// 导航路径。 / Navigation paths.
    EntityPaths,
    /// 实体扫过的方块。 / Blocks swept by entities.
    EntityBlockIntersections,
    /// 蜂巢。 / Bee hives.
    BeeHives,
    /// 兴趣点。 / Points of interest.
    Pois,
    /// 实验红石朝向。 / Experimental wire orientations.
    RedstoneWireOrientations,
    /// 村庄区段。 / Village sections.
    VillageSections,
    /// 袭击。 / Raids.
    Raids,
    /// 结构。 / Structures.
    Structures,
    /// 游戏事件监听器。 / Game event listeners.
    GameEventListeners,
    /// 邻居更新。 / Neighbor updates.
    NeighborUpdates,
    /// 游戏事件。 / Game events.
    GameEvents,
}

/// 每次请求替换整个集合，重复 ID 只计一次。 / Each request replaces the whole set.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DebugSubscriptions(u16);

impl DebugSubscriptions {
    pub(super) fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let mut set = Self::default();
        for _ in 0..reader.count(32)? {
            let id = reader.varint()?;
            set.0 |= 1u16
                .checked_shl(id as u32)
                .ok_or(DecodeError::InvalidEnum(id))?;
        }
        Ok(set)
    }

    /// 是否订阅。 / Whether this channel is requested.
    pub const fn contains(self, channel: DebugSubscription) -> bool {
        self.0 & (1 << channel as u8) != 0
    }

    /// 没有订阅。 / No active channels.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 汇总在线玩家的订阅。 / Aggregate online subscriptions.
    pub fn include(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// 值由各订阅项的编码器写出，空值清掉先前的显示。
/// Payloads use the channel's codec. Absence clears an earlier update.
#[derive(Debug, Clone, Copy)]
pub struct DebugUpdate<'a>(pub DebugSubscription, pub Option<&'a [u8]>);

impl DebugUpdate<'_> {
    fn write(self, out: &mut Vec<u8>) {
        write_varint(out, self.0 as i32);
        write_bool(out, self.1.is_some());
        if let Some(bytes) = self.1 {
            out.extend_from_slice(bytes);
        }
    }
}

/// 方块调试值。 / Block debug value.
pub struct DebugBlockValue<'a>(pub BlockPos, pub DebugUpdate<'a>);

impl ClientboundPacket for DebugBlockValue<'_> {
    const ID: i32 = clientbound::DEBUG_BLOCK_VALUE;
    fn write_body(&self, out: &mut Vec<u8>) {
        write_block_pos(out, self.0);
        self.1.write(out);
    }
}

/// 区块调试值。 / Chunk debug value.
pub struct DebugChunkValue<'a>(pub ChunkPos, pub DebugUpdate<'a>);

impl ClientboundPacket for DebugChunkValue<'_> {
    const ID: i32 = clientbound::DEBUG_CHUNK_VALUE;
    fn write_body(&self, out: &mut Vec<u8>) {
        write_i64(
            out,
            (i64::from(self.0.z) << 32) | i64::from(self.0.x as u32),
        );
        self.1.write(out);
    }
}

/// 实体调试值。 / Entity debug value.
pub struct DebugEntityValue<'a>(pub i32, pub DebugUpdate<'a>);

impl ClientboundPacket for DebugEntityValue<'_> {
    const ID: i32 = clientbound::DEBUG_ENTITY_VALUE;
    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.0);
        self.1.write(out);
    }
}

/// 瞬时事件的值没有可选标记。 / Events have no presence bit.
pub struct DebugEvent<'a>(pub DebugSubscription, pub &'a [u8]);

impl ClientboundPacket for DebugEvent<'_> {
    const ID: i32 = clientbound::DEBUG_EVENT;
    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.0 as i32);
        out.extend_from_slice(self.1);
    }
}

/// 整刻、服务端刻、计划任务和空闲耗时，单位纳秒。
/// Full tick, server tick, scheduled tasks and idle time in nanoseconds.
pub struct DebugSample(pub [i64; 4]);

impl ClientboundPacket for DebugSample {
    const ID: i32 = clientbound::DEBUG_SAMPLE;
    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, 4);
        for nanos in self.0 {
            write_i64(out, nanos);
        }
        write_varint(out, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::{
        play::PlayRequest,
        test_util::{frame, hex},
    };

    #[test]
    fn debug_subscription_bounds_and_duplicates() {
        let mut request = vec![23, 32];
        request.extend((0..16).chain(0..16));
        assert_eq!(
            PlayRequest::decode(&request),
            Ok(PlayRequest::DebugSubscriptionRequest(DebugSubscriptions(
                u16::MAX
            )))
        );
        for data in [
            "17 21",
            "17 01 10",
            "17 01 ff ff ff ff 0f",
            "17 01",
            "17 00 00",
        ] {
            assert!(PlayRequest::decode(&hex(data)).is_err(), "{data}");
        }
    }

    #[test]
    fn debug_packets_distinguish_events_updates_and_removals() {
        use DebugSubscription::*;
        assert_eq!(
            frame(&DebugBlockValue(
                BlockPos::new(0, 1, 0),
                DebugUpdate(Pois, None)
            )),
            hex("0b 1a 0000000000000001 08 00")
        );
        assert_eq!(
            frame(&DebugChunkValue(
                ChunkPos::new(-2, 1),
                DebugUpdate(Raids, Some(&[0]))
            )),
            hex("0c 1b 00000001fffffffe 0b 01 00")
        );
        assert_eq!(
            frame(&DebugEntityValue(
                300,
                DebugUpdate(GoalSelectors, Some(&[0]))
            )),
            hex("06 1c ac02 04 01 00")
        );
        assert_eq!(
            frame(&DebugEvent(NeighborUpdates, &[0; 8])),
            hex("0a 1d 0e 0000000000000000")
        );
        assert_eq!(
            frame(&DebugSample([4, 3, 1, 0])),
            hex("23 1e 04 0000000000000004 0000000000000003 0000000000000001 0000000000000000 00")
        );
    }
}
