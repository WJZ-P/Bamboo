//! 定位栏的路标包：官方 `ClientboundTrackedWaypointPacket`（`Operation` + `TrackedWaypoint`）。
//!
//! 字段顺序和宽度照官方 `StreamCodec`：操作是 VarInt；路标先写标识（`writeEither`：一个布尔，
//! 真是 UUID 两个 long，假是字符串），再写图标（样式的资源名字符串、`optional(RGB_COLOR)`：
//! 一个布尔加 r g b 三个字节），然后是类型的 VarInt 和按类型的内容。
//!
//! The locator bar's waypoint packet, official `ClientboundTrackedWaypointPacket`
//! (`Operation` + `TrackedWaypoint`). Field order and widths follow the official
//! `StreamCodec`: the operation is a VarInt; the waypoint writes its identifier
//! (`writeEither`: a boolean, then a UUID as two longs or a string), its icon (the
//! style's resource name and `optional(RGB_COLOR)`: a boolean plus r g b bytes),
//! then the type's VarInt and the contents of that type.

use mc_bamboo_data::packets::play::clientbound;
use uuid::Uuid;

use crate::{
    codec::{write_bool, write_f32, write_string, write_uuid, write_varint},
    packet::ClientboundPacket,
};

/// `ClientboundTrackedWaypointPacket.Operation`，按 ordinal 编码。
///
/// `ClientboundTrackedWaypointPacket.Operation`, encoded by ordinal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaypointOperation {
    Track,
    Untrack,
    Update,
}

impl WaypointOperation {
    fn id(self) -> i32 {
        match self {
            Self::Track => 0,
            Self::Untrack => 1,
            Self::Update => 2,
        }
    }
}

/// `TrackedWaypoint.identifier`：`Either<UUID, String>`。服务端给实体发的都是 UUID。
///
/// `TrackedWaypoint.identifier`: `Either<UUID, String>`. The server always sends
/// UUIDs for entities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaypointId<'a> {
    Uuid(Uuid),
    Name(&'a str),
}

/// `Waypoint.Icon`：样式资源名和可选的 RGB 颜色。
///
/// `Waypoint.Icon`: the style's resource name and an optional RGB colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaypointIcon<'a> {
    pub style: &'a str,
    pub color: Option<i32>,
}

impl WaypointIcon<'_> {
    /// `WaypointStyleAssets.DEFAULT` 的资源名。
    ///
    /// The resource name of `WaypointStyleAssets.DEFAULT`.
    pub const DEFAULT_STYLE: &'static str = "minecraft:default";

    /// `Waypoint.Icon.NULL`：缺省样式、没有颜色。
    ///
    /// `Waypoint.Icon.NULL`: the default style and no colour.
    pub const NULL: WaypointIcon<'static> = WaypointIcon {
        style: Self::DEFAULT_STYLE,
        color: None,
    };
}

/// `TrackedWaypoint.Type` 和它的内容。
///
/// `TrackedWaypoint.Type` and its contents.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WaypointShape {
    /// `EmptyWaypoint`：没有内容，`UNTRACK` 用它。
    ///
    /// `EmptyWaypoint`: no contents; `UNTRACK` carries it.
    Empty,
    /// `Vec3iWaypoint`：方块坐标，三个 VarInt。
    ///
    /// `Vec3iWaypoint`: a block position, three VarInts.
    Vec3i { x: i32, y: i32, z: i32 },
    /// `ChunkWaypoint`：区块坐标，两个 VarInt。
    ///
    /// `ChunkWaypoint`: a chunk position, two VarInts.
    Chunk { x: i32, z: i32 },
    /// `AzimuthWaypoint`：方位角（弧度），一个 float。
    ///
    /// `AzimuthWaypoint`: an azimuth in radians, one float.
    Azimuth(f32),
}

impl WaypointShape {
    fn type_id(self) -> i32 {
        match self {
            Self::Empty => 0,
            Self::Vec3i { .. } => 1,
            Self::Chunk { .. } => 2,
            Self::Azimuth(_) => 3,
        }
    }
}

/// `ClientboundTrackedWaypointPacket`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackedWaypoint<'a> {
    pub operation: WaypointOperation,
    pub id: WaypointId<'a>,
    pub icon: WaypointIcon<'a>,
    pub shape: WaypointShape,
}

impl TrackedWaypoint<'static> {
    /// `ClientboundTrackedWaypointPacket.removeWaypoint(uuid)`：`UNTRACK` 加
    /// `TrackedWaypoint.empty(uuid)`（缺省图标、`EMPTY`）。
    ///
    /// `ClientboundTrackedWaypointPacket.removeWaypoint(uuid)`: `UNTRACK` with
    /// `TrackedWaypoint.empty(uuid)` (the null icon, `EMPTY`).
    pub fn untrack(uuid: Uuid) -> Self {
        Self {
            operation: WaypointOperation::Untrack,
            id: WaypointId::Uuid(uuid),
            icon: WaypointIcon::NULL,
            shape: WaypointShape::Empty,
        }
    }
}

impl ClientboundPacket for TrackedWaypoint<'_> {
    const ID: i32 = clientbound::WAYPOINT;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.operation.id());
        match self.id {
            WaypointId::Uuid(uuid) => {
                write_bool(out, true);
                write_uuid(out, uuid);
            }
            WaypointId::Name(name) => {
                write_bool(out, false);
                write_string(out, name);
            }
        }
        write_string(out, self.icon.style);
        match self.icon.color {
            Some(color) => {
                write_bool(out, true);
                // `ByteBufCodecs.RGB_COLOR`：`ARGB.red` / `green` / `blue` 各一个字节，丢掉 alpha。
                // `ByteBufCodecs.RGB_COLOR`: one byte each of `ARGB.red` / `green` / `blue`;
                // alpha is dropped.
                out.push((color >> 16) as u8);
                out.push((color >> 8) as u8);
                out.push(color as u8);
            }
            None => write_bool(out, false),
        }
        write_varint(out, self.shape.type_id());
        match self.shape {
            WaypointShape::Empty => {}
            WaypointShape::Vec3i { x, y, z } => {
                write_varint(out, x);
                write_varint(out, y);
                write_varint(out, z);
            }
            WaypointShape::Chunk { x, z } => {
                write_varint(out, x);
                write_varint(out, z);
            }
            WaypointShape::Azimuth(angle) => write_f32(out, angle),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::test_util::hex;

    fn body(packet: &TrackedWaypoint<'_>) -> Vec<u8> {
        let mut out = Vec::new();
        packet.write_body(&mut out);
        out
    }

    const UUID: Uuid = Uuid::from_u128(0x0011_2233_4455_6677_8899_aabb_ccdd_eeff);

    #[test]
    fn untrack_carries_the_null_icon_and_the_empty_type() {
        let bytes = body(&TrackedWaypoint::untrack(UUID));
        let mut expected = hex("01 01 00112233445566778899aabbccddeeff");
        expected.push(17);
        expected.extend_from_slice(b"minecraft:default");
        expected.extend_from_slice(&hex("00 00"));
        assert_eq!(bytes, expected);
    }

    #[test]
    fn the_three_shapes_write_their_contents_after_the_type() {
        let icon = WaypointIcon {
            style: "minecraft:bowtie",
            color: Some(0xff12_3456_u32 as i32),
        };
        let packet = |shape| TrackedWaypoint {
            operation: WaypointOperation::Track,
            id: WaypointId::Uuid(UUID),
            icon,
            shape,
        };
        let prefix = |tail: &str| {
            let mut out = hex("00 01 00112233445566778899aabbccddeeff");
            out.push(16);
            out.extend_from_slice(b"minecraft:bowtie");
            out.extend_from_slice(&hex("01 12 34 56"));
            out.extend_from_slice(&hex(tail));
            out
        };
        assert_eq!(
            body(&packet(WaypointShape::Vec3i {
                x: 1,
                y: -1,
                z: 300
            })),
            prefix("01 01 ffffffff0f ac02")
        );
        assert_eq!(
            body(&packet(WaypointShape::Chunk { x: -2, z: 5 })),
            prefix("02 feffffff0f 05")
        );
        assert_eq!(
            body(&packet(WaypointShape::Azimuth(1.5))),
            prefix("03 3fc00000")
        );
    }

    #[test]
    fn a_name_identifier_is_a_string_after_false() {
        let bytes = body(&TrackedWaypoint {
            operation: WaypointOperation::Update,
            id: WaypointId::Name("ab"),
            icon: WaypointIcon::NULL,
            shape: WaypointShape::Chunk { x: 0, z: 0 },
        });
        let mut expected = hex("02 00 02");
        expected.extend_from_slice(b"ab");
        expected.push(17);
        expected.extend_from_slice(b"minecraft:default");
        expected.extend_from_slice(&hex("00 02 00 00"));
        assert_eq!(bytes, expected);
    }
}
