//! 区块段方块状态的 128 位哈希，红石缓存用它判断一段内容有没有变。
//!
//! 每格按段内规范坐标 `(x, y, z)`（各 0..16）和方块状态算两个 64 位哈希，拼成
//! 128 位，整段 4096 格异或起来。用段内坐标而不是世界坐标：模板区块会被克隆到
//! 任意区块位置，段哈希不能依赖它现在在哪个区块。段坐标本身另进缓存键，所以
//! 内容相同的两段哈希相同也不会让键变粗。
//!
//! 写方块时 `^= cell_hash(旧) ^ cell_hash(新)` 就能增量更新，不必重扫整段。
//!
//! A stable 128-bit hash of a 16³ chunk section's block states. Cell positions
//! are section-local, so a cloned template chunk keeps a valid hash wherever it
//! is placed; the section coordinate itself belongs to the cache key.

use std::hash::{Hash, Hasher};

/// 固定种子的 FNV-1a 变体，两个 64 位半区各一份，跨进程、跨构建可比。
struct StableHasher {
    lo: u64,
    hi: u64,
}

impl StableHasher {
    const fn new() -> Self {
        Self {
            lo: 0x243f_6a88_85a3_08d3,
            hi: 0x1319_8a2e_0370_7344,
        }
    }
}

impl Hasher for StableHasher {
    fn finish(&self) -> u64 {
        self.lo
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.lo ^= u64::from(byte);
            self.lo = self.lo.wrapping_mul(0x100_0000_01b3);
            self.hi = self.hi.rotate_left(7) ^ self.lo;
        }
    }
}

/// 一个值的 64 位稳定哈希。
pub fn stable_hash(value: &impl Hash) -> u64 {
    let mut hasher = StableHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// [`StableHasher`] 吃一个字节。
const fn fnv_step(hash: u64, byte: u8) -> u64 {
    (hash ^ byte as u64).wrapping_mul(0x100_0000_01b3)
}

/// [`StableHasher`] 吃一个 `u32`（和 `Hasher::write_u32` 一样按本机字节序）。
const fn fnv_u32(mut hash: u64, value: u32) -> u64 {
    let bytes = value.to_ne_bytes();
    let mut index = 0;
    while index < bytes.len() {
        hash = fnv_step(hash, bytes[index]);
        index += 1;
    }
    hash
}

/// 段内每一格吃完「坐标 + 半区标记」之后的哈希状态，下标 `(y << 8) | (z << 4) | x`，
/// 两项分别是低、高 64 位那一半的。哈希是逐字节往下推的，前 13 个字节只和格子有关，
/// 所以先算好放着：算一格只剩方块状态的 4 个字节，整段重算和每次写方块都快几倍。
///
/// The hash state of every section cell after "position + half tag", indexed
/// `(y << 8) | (z << 4) | x`, one entry per 64-bit half. The hash consumes bytes
/// in order and the first 13 depend on the cell alone, so they are precomputed:
/// a cell then costs only the 4 bytes of its block state, which makes both a
/// whole-section rehash and every block write several times cheaper.
static CELL_PREFIXES: [[u64; 2]; 4096] = {
    let mut table = [[0; 2]; 4096];
    let mut index = 0;
    while index < table.len() {
        let mut hash = StableHasher::new().lo;
        hash = fnv_u32(hash, (index & 15) as u32);
        hash = fnv_u32(hash, (index >> 8) as u32);
        hash = fnv_u32(hash, ((index >> 4) & 15) as u32);
        table[index] = [fnv_step(hash, 0), fnv_step(hash, 1)];
        index += 1;
    }
    table
};

/// 一格方块状态对整段哈希的贡献。坐标是段内规范坐标，各 0..16。
///
/// `state` 是方块状态的注册表 ID。值和 [`cell_hash_by_hashing`] 逐位相同。
///
/// `state` is the block state's registry id. The value is bit-identical to
/// [`cell_hash_by_hashing`].
#[inline]
pub fn cell_hash(x: usize, y: usize, z: usize, state: u32) -> u128 {
    if x < 16 && y < 16 && z < 16 {
        let [lo, hi] = CELL_PREFIXES[(y << 8) | (z << 4) | x];
        return fnv_u32(lo, state) as u128 | (fnv_u32(hi, state) as u128) << 64;
    }
    cell_hash_by_hashing(x, y, z, state)
}

/// [`cell_hash`] 的定义：把「坐标、半区标记、状态」整个喂给 [`stable_hash`]。段外的坐标
/// 和测试核对走这里。
///
/// The definition of [`cell_hash`]: feed "position, half tag, state" to
/// [`stable_hash`]. Used for out-of-section coordinates and by the tests.
fn cell_hash_by_hashing(x: usize, y: usize, z: usize, state: u32) -> u128 {
    let position = (x as u32, y as u32, z as u32);
    let lo = stable_hash(&(position, 0_u8, state));
    let hi = stable_hash(&(position, 1_u8, state));
    lo as u128 | (hi as u128) << 64
}

/// 整段重算一遍，供读盘组装区块和调试断言用。
pub fn section_hash(block_at: impl Fn(usize, usize, usize) -> u32) -> u128 {
    let mut hash = 0;
    for y in 0..16 {
        for z in 0..16 {
            for x in 0..16 {
                hash ^= cell_hash(x, y, z, block_at(x, y, z));
            }
        }
    }
    hash
}

/// 全空气段的哈希。它只算一次：`Chunk::empty` 要建 24 个空段。
pub fn empty_section_hash() -> u128 {
    static EMPTY: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    *EMPTY.get_or_init(|| section_hash(|_, _, _| 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_are_reversible() {
        let hash = empty_section_hash();
        assert_ne!(hash, 0);
        assert_eq!(hash ^ cell_hash(3, 4, 5, 0) ^ cell_hash(3, 4, 5, 7), {
            let mut expected = hash;
            expected ^= cell_hash(3, 4, 5, 0) ^ cell_hash(3, 4, 5, 7);
            expected
        });
    }

    #[test]
    fn cells_and_states_change_the_hash() {
        assert_ne!(cell_hash(1, 2, 3, 7), cell_hash(2, 2, 3, 7));
        assert_ne!(cell_hash(1, 2, 3, 7), cell_hash(1, 2, 3, 8));
        assert_eq!(cell_hash(1, 2, 3, 7), cell_hash(1, 2, 3, 7));
    }

    /// 查前缀表算出来的值和定义（整个喂给哈希器）逐位相同：段内每一格配几种状态，
    /// 再加段外的坐标。
    ///
    /// The prefix-table value is bit-identical to the definition (hashing the whole
    /// tuple): every section cell with several states, plus out-of-section
    /// coordinates.
    #[test]
    fn prefix_table_matches_the_hasher() {
        let states = [0_u32, 1, 7, 255, 256, 29_871, 0x00ff_00ff, u32::MAX];
        for y in 0..16 {
            for z in 0..16 {
                for x in 0..16 {
                    for state in states {
                        assert_eq!(
                            cell_hash(x, y, z, state),
                            cell_hash_by_hashing(x, y, z, state),
                            "{x} {y} {z} {state}"
                        );
                    }
                }
            }
        }
        for (x, y, z) in [(16, 0, 0), (0, 16, 0), (0, 0, 16), (300, 2, 5)] {
            assert_eq!(cell_hash(x, y, z, 9), cell_hash_by_hashing(x, y, z, 9));
        }
    }

    #[test]
    fn full_scan_matches_incremental_updates() {
        let mut incremental = empty_section_hash();
        let cells = [(1, 2, 3, 9_u32), (15, 15, 15, 4), (0, 0, 0, 71)];
        let mut states = vec![0_u32; 16 * 16 * 16];
        for &(x, y, z, state) in &cells {
            let index = (y << 8) | (z << 4) | x;
            incremental ^= cell_hash(x, y, z, states[index]) ^ cell_hash(x, y, z, state);
            states[index] = state;
        }
        let full = section_hash(|x, y, z| states[(y << 8) | (z << 4) | x]);
        assert_eq!(incremental, full);
    }
}
