//! 一个区块段的一层光照，官方的 `DataLayer`。
//!
//! 官方在没写过的时候不分配数组，只记一个默认值。“空”说的就是这种没分配、默认值又是 0 的状态，
//! 不是“每格都是 0”：区块包按它决定这一段发数据还是只在掩码里标一位，所以这里要一模一样地记下来。
//!
//! 写过的数据有三种放法，读出来没有区别：整段一个值的只记那个值，刚写过的独占一份数组，
//! 定下来的几处共用一份。已加载的区块里绝大多数段是前一种（地下的天空光全 0、地面以上全 15、
//! 没有光源的方块光全 0），引擎、给别人读的那份和存盘快照又各要一份，合起来省掉一半多。

use std::{ptr::NonNull, sync::Arc};

/// 一层光照的字节数：4096 格，每格 4 位。
pub const LAYER_BYTES: usize = 2048;
/// 一个 16×16 平面的字节数，`repeatFirstLayer` 复制的就是最底下这一片。
const SLICE_BYTES: usize = 128;

/// 整段一个值时的 2048 字节，下标是那个值。
static UNIFORM: [[u8; LAYER_BYTES]; 16] = {
    let mut layers = [[0; LAYER_BYTES]; 16];
    let mut value = 0;
    while value < 16 {
        layers[value] = [pack(value as u8); LAYER_BYTES];
        value += 1;
    }
    layers
};

/// 一个区块段的一层光照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataLayer {
    /// 还没写过，每一格都是这个值。
    Filled(u8),
    /// 写过。每格 4 位，下标顺序是 y、z、x，同一字节里低 4 位在前。
    Data(LayerData),
}

/// 写过的一层光照的内容。怎么放只影响内存，比较和读写都只看内容。
///
/// 不管怎么放都拿着 2048 字节的地址，所以读一格不用管是哪种放法，和直接拿着数组一样快。
///
/// The contents of a written layer. The storage form affects memory only;
/// comparison, reads and writes see just the contents. Every form holds the
/// address of its 2048 bytes, so reading a cell never looks at the form and is as
/// fast as holding the array directly.
pub struct LayerData {
    bytes: NonNull<[u8; LAYER_BYTES]>,
    form: Form,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// 每一格都是同一个值，指向 [`UNIFORM`] 里那一项。
    /// Every cell holds one value; points into [`UNIFORM`].
    Uniform,
    /// 独占的数组（`Box`），引擎正在写的段。
    /// An array of its own (a `Box`), for sections the engine is writing.
    Owned,
    /// 几处共用的数组（`Arc`），要写的时候先复制一份。
    /// An array shared by several holders (an `Arc`), copied before a write.
    Shared,
}

// SAFETY: 三种放法指向的字节分别是静态的、独占的、只读共用的，和 `&'static`、`Box`、`Arc` 一样
// 可以跨线程。
// SAFETY: the bytes are static, exclusively owned or shared read-only, so they cross threads
// just as `&'static`, `Box` and `Arc` do.
unsafe impl Send for LayerData {}
unsafe impl Sync for LayerData {}

impl LayerData {
    /// 每一格都是 `value`。 / Every cell holds `value`.
    fn uniform(value: u8) -> Self {
        Self {
            bytes: NonNull::from(&UNIFORM[usize::from(value & 15)]),
            form: Form::Uniform,
        }
    }

    fn owned(bytes: Box<[u8; LAYER_BYTES]>) -> Self {
        Self {
            bytes: NonNull::from(Box::leak(bytes)),
            form: Form::Owned,
        }
    }

    /// 共用的数组，克隆只加引用计数。
    /// A shared array; clones only bump a count.
    pub fn shared(bytes: [u8; LAYER_BYTES]) -> Self {
        let bytes = Arc::into_raw(Arc::new(bytes)).cast_mut();
        Self {
            // SAFETY: `Arc::into_raw` 不会是空指针。 / `Arc::into_raw` is never null.
            bytes: unsafe { NonNull::new_unchecked(bytes) },
            form: Form::Shared,
        }
    }

    /// 2048 字节。
    #[inline]
    pub fn bytes(&self) -> &[u8; LAYER_BYTES] {
        // SAFETY: 三种放法的字节都活到 `self` 析构；独占的那种只在 `&mut self` 下写。
        // SAFETY: every form's bytes live until `self` drops, and only `&mut self` writes
        // the owned form.
        unsafe { self.bytes.as_ref() }
    }

    /// 独占的数组才给写。 / Writable only when the array is its own.
    #[inline]
    fn owned_mut(&mut self) -> Option<&mut [u8; LAYER_BYTES]> {
        // SAFETY: `Owned` 的数组只有 `self` 拿着。 / Only `self` holds an `Owned` array.
        if self.form == Form::Owned {
            Some(unsafe { self.bytes.as_mut() })
        } else {
            None
        }
    }
}

impl Clone for LayerData {
    fn clone(&self) -> Self {
        match self.form {
            Form::Uniform => {}
            Form::Owned => return Self::owned(Box::new(*self.bytes())),
            // SAFETY: 地址来自 `Arc::into_raw`，`self` 还占着一份计数。
            // SAFETY: the address came from `Arc::into_raw` and `self` still holds a count.
            Form::Shared => unsafe { Arc::increment_strong_count(self.bytes.as_ptr()) },
        }
        Self {
            bytes: self.bytes,
            form: self.form,
        }
    }
}

impl Drop for LayerData {
    fn drop(&mut self) {
        // SAFETY: 地址来自对应的 `Box::leak` / `Arc::into_raw`，每个 `LayerData` 只还一次。
        // SAFETY: the address came from the matching `Box::leak` / `Arc::into_raw`, and each
        // `LayerData` gives its own back once.
        match self.form {
            Form::Uniform => {}
            Form::Owned => drop(unsafe { Box::from_raw(self.bytes.as_ptr()) }),
            Form::Shared => drop(unsafe { Arc::from_raw(self.bytes.as_ptr()) }),
        }
    }
}

impl std::fmt::Debug for LayerData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("LayerData")
            .field(&self.form)
            .field(self.bytes())
            .finish()
    }
}

impl PartialEq for LayerData {
    fn eq(&self, other: &Self) -> bool {
        self.bytes == other.bytes || self.bytes() == other.bytes()
    }
}

impl Eq for LayerData {}

impl DataLayer {
    /// 官方的 `new DataLayer()`。
    pub const EMPTY: Self = Self::Filled(0);

    fn index(x: usize, y: usize, z: usize) -> usize {
        (y << 8) | (z << 4) | x
    }

    /// 读一格，参数是区块段内的坐标。
    #[inline]
    pub fn get(&self, x: usize, y: usize, z: usize) -> u8 {
        match self {
            Self::Filled(value) => *value,
            Self::Data(data) => {
                let index = Self::index(x, y, z);
                data.bytes()[index / 2] >> (index % 2 * 4) & 15
            }
        }
    }

    /// 写一格。第一次写时才分配数组，哪怕写进去的值和默认值一样也算写过。
    #[inline]
    pub fn set(&mut self, x: usize, y: usize, z: usize, value: u8) {
        let index = Self::index(x, y, z);
        if let Self::Data(data) = self
            && let Some(bytes) = data.owned_mut()
        {
            write_nibble(bytes, index, value);
        } else {
            self.write_unowned(index, value);
        }
    }

    /// 手里没有独占的数组时写一格：换成独占的再写。整段本来就全是 `value` 时只标成写过。
    ///
    /// A write without an array of its own: switch to one first. A layer that is
    /// already `value` everywhere is only marked as written.
    #[cold]
    fn write_unowned(&mut self, index: usize, value: u8) {
        let uniform = match self {
            Self::Filled(filled) => Some(*filled & 15),
            Self::Data(data) if data.form == Form::Uniform => Some(data.bytes()[0] & 15),
            Self::Data(_) => None,
        };
        *self = Self::Data(if uniform == Some(value & 15) {
            LayerData::uniform(value)
        } else {
            let mut bytes = Box::new(*self.layer_bytes());
            write_nibble(&mut bytes, index, value);
            LayerData::owned(bytes)
        });
    }

    /// 等同于 4096 次 `set`，之后算写过。
    /// Equivalent to 4096 calls to `set`, including marking the layer as written.
    pub(super) fn set_all(&mut self, value: u8) {
        *self = Self::Data(LayerData::uniform(value));
    }

    /// `fill`：丢掉数组，每一格都变成 `value`。
    pub fn fill(&mut self, value: u8) {
        *self = Self::Filled(value);
    }

    /// `isEmpty`：没写过，默认值是 0。
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Filled(0))
    }

    /// `getData`：发给客户端的 2048 字节。
    pub fn bytes(&self) -> &[u8] {
        self.layer_bytes()
    }

    fn layer_bytes(&self) -> &[u8; LAYER_BYTES] {
        match self {
            Self::Filled(value) => &UNIFORM[usize::from(value & 15)],
            Self::Data(data) => data.bytes(),
        }
    }

    /// 光照定下来以后换成省内存的放法：整段一个值的只记值，别的改成共用的数组，
    /// 之后克隆只加引用计数。内容不变。
    ///
    /// Switch a settled layer to its compact form: one value when uniform,
    /// otherwise a shared array whose clones only bump a count. Contents are
    /// unchanged.
    pub(crate) fn settle(&mut self) {
        let Self::Data(data) = self else {
            return;
        };
        if data.form != Form::Owned {
            return;
        }
        let bytes = data.bytes();
        let first = bytes[0];
        *data = if first == pack(first)
            && bytes.iter().fold(0, |all, &byte| all | (byte ^ first)) == 0
        {
            LayerData::uniform(first)
        } else {
            LayerData::shared(*bytes)
        };
    }

    /// `SkyLightSectionStorage.repeatFirstLayer`：把最底下一片复制 16 遍。没分配数组时原样复制。
    pub(crate) fn repeat_first_layer(&self) -> Self {
        let Self::Data(data) = self else {
            return self.clone();
        };
        if data.form == Form::Uniform {
            return self.clone();
        }
        let slice = &data.bytes()[..SLICE_BYTES];
        let mut repeated = Box::new([0; LAYER_BYTES]);
        for start in (0..LAYER_BYTES).step_by(SLICE_BYTES) {
            repeated[start..start + SLICE_BYTES].copy_from_slice(slice);
        }
        let mut layer = Self::Data(LayerData::owned(repeated));
        layer.settle();
        layer
    }
}

fn write_nibble(bytes: &mut [u8; LAYER_BYTES], index: usize, value: u8) {
    let shift = index % 2 * 4;
    let byte = &mut bytes[index / 2];
    *byte = *byte & !(15 << shift) | (value & 15) << shift;
}

/// 一个字节里两格都是 `value`。
const fn pack(value: u8) -> u8 {
    value & 15 | (value & 15) << 4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_layer_writes_match_individual_sets_even_for_the_default() {
        let mut layer = DataLayer::Filled(15);
        for level in [15, 0, 15] {
            let mut expected = layer.clone();
            for y in 0..16 {
                for z in 0..16 {
                    for x in 0..16 {
                        expected.set(x, y, z, level);
                    }
                }
            }
            layer.set_all(level);
            assert_eq!(layer, expected);
        }
    }

    #[test]
    fn reads_the_default_until_written() {
        let layer = DataLayer::Filled(15);
        assert_eq!(layer.get(3, 7, 9), 15);
        assert!(!layer.is_empty());
        assert!(DataLayer::EMPTY.is_empty());
    }

    #[test]
    fn writing_allocates_even_the_same_value() {
        let mut layer = DataLayer::EMPTY;
        layer.set(0, 0, 0, 0);

        assert!(!layer.is_empty());
        assert!(matches!(layer, DataLayer::Data(_)));
        assert!(layer.bytes().iter().all(|&byte| byte == 0));
    }

    #[test]
    fn nibbles_follow_the_official_order() {
        let mut layer = DataLayer::Filled(15);
        layer.set(1, 0, 0, 3);
        layer.set(0, 1, 0, 4);

        let bytes = layer.bytes();
        // x = 1 是第一个字节的高 4 位，y = 1 从第 128 个字节开始。
        assert_eq!(bytes[0], 0x3f);
        assert_eq!(bytes[128], 0xf4);
        assert_eq!(layer.get(1, 0, 0), 3);
        assert_eq!(layer.get(0, 1, 0), 4);
        assert_eq!(layer.get(2, 0, 0), 15);
    }

    #[test]
    fn fill_drops_the_array() {
        let mut layer = DataLayer::EMPTY;
        layer.set(5, 5, 5, 9);
        layer.fill(0);
        assert!(layer.is_empty());
    }

    #[test]
    fn repeat_first_layer_copies_the_bottom_slice() {
        let mut layer = DataLayer::EMPTY;
        layer.set(4, 0, 6, 12);
        layer.set(4, 9, 6, 1);

        let repeated = layer.repeat_first_layer();
        for y in 0..16 {
            assert_eq!(repeated.get(4, y, 6), 12);
        }
        assert_eq!(
            DataLayer::Filled(15).repeat_first_layer(),
            DataLayer::Filled(15)
        );
    }
}
