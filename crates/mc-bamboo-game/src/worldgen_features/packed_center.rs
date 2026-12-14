//! 仅在地物缓存内压缩中心写，合并与光照仍读原世界坐标。
//! Compact center writes only while cached. Merge and lighting still read world coordinates.

use super::BlockDelta;

const HEIGHT: u32 = mc_bamboo_world::WORLD_HEIGHT as u32;

/// 低八位是列号，高 24 位为状态乘以 384 再加相对高度。保留原顺序及重复写。
/// The low byte indexes the column. The upper 24 bits hold state times 384 plus relative y.
/// Order and repeated writes are preserved.
pub(super) struct PackedCenter {
    origin: (i32, i32, i32),
    codes: Box<[u32]>,
}

impl PackedCenter {
    /// 超出表示范围的整组保留原写入，绝不截断坐标或状态。
    /// Fall back for the whole group instead of truncating a coordinate or state.
    pub(super) fn pack(cx: i32, cz: i32, min_y: i32, writes: &[BlockDelta]) -> Option<Self> {
        if writes.is_empty() {
            return None;
        }
        let origin = (cx.checked_mul(16)?, min_y, cz.checked_mul(16)?);
        let mut codes = Vec::with_capacity(writes.len());
        for &(x, y, z, state) in writes {
            let dy = y.wrapping_sub(min_y) as u32;
            if x >> 4 != cx || z >> 4 != cz || dy >= HEIGHT || state >= (1 << 24) / HEIGHT {
                return None;
            }
            let column = ((x & 15) << 4) | (z & 15);
            codes.push(((state * HEIGHT + dy) << 8) | column as u32);
        }
        Some(Self {
            origin,
            codes: codes.into_boxed_slice(),
        })
    }

    /// 只计实际保留的堆空间。
    /// Charge the exact retained heap storage.
    pub(super) fn bytes(&self) -> usize {
        size_of_val(&*self.codes)
    }

    /// 按原次序恢复绝对坐标。
    /// Decode absolute coordinates in input order.
    pub(super) fn iter(&self) -> impl ExactSizeIterator<Item = BlockDelta> + '_ {
        let (x, y, z) = self.origin;
        self.codes.iter().map(move |&code| {
            let value = code >> 8;
            (
                x + ((code >> 4) & 15) as i32,
                y.wrapping_add((value % HEIGHT) as i32),
                z + (code & 15) as i32,
                value / HEIGHT,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_center_preserves_order_duplicates_and_full_state_ids() {
        let writes = [
            (-17, 319, 32, 33774),
            (-32, -64, 47, 0),
            (-17, 319, 32, (1 << 24) / HEIGHT - 1),
        ];
        let packed = PackedCenter::pack(-2, 2, -64, &writes).unwrap();
        assert_eq!(packed.bytes(), 12);
        assert_eq!(packed.iter().collect::<Vec<_>>(), writes);
        for invalid in [
            (-33, 0, 32, 1),
            (-17, 0, 48, 1),
            (-17, -65, 32, 0),
            (-17, 320, 32, 0),
            (-17, 0, 32, u32::MAX),
        ] {
            assert!(PackedCenter::pack(-2, 2, -64, &[writes[0], invalid]).is_none());
        }
    }
}
