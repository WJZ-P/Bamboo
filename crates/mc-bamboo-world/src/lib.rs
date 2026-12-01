//! 世界层：区块、方块、光照和世界生成。
//!
//! 这一层只描述游戏世界本身，不知道网络的存在。
//! 把区块编码成数据包的工作在 `mc-bamboo-game` 里完成。

pub mod chunk;
pub mod column;
pub mod director;
pub mod flat;
pub mod light;
pub mod palette;
pub mod poi;
pub mod store;
pub mod ticket;

use mc_bamboo_data::dimension::DimensionFacts;

/// 主世界的最低方块高度。
pub const MIN_Y: i32 = -64;
/// 主世界的总高度。
pub const WORLD_HEIGHT: i32 = 384;
/// 一个区块段的边长。
pub const SECTION_SIZE: i32 = 16;
/// 主世界一个区块里的区块段数量。别的维度读 [`LevelHeight::section_count`]。
pub const SECTION_COUNT: usize = (WORLD_HEIGHT / SECTION_SIZE) as usize;
/// 一个区块最多的区块段数，按段定长的数组按它开。现在最高的是主世界。
///
/// The most block sections a chunk can have; per-section fixed arrays use it.
/// The overworld is the tallest dimension.
pub const MAX_SECTION_COUNT: usize = SECTION_COUNT;
/// 一个区块最多的光照段数：区块段上下各多一段。
///
/// The most light sections a column can have: one extra below and above.
pub const MAX_LIGHT_SECTION_COUNT: usize = MAX_SECTION_COUNT + 2;

/// 一个维度的世界高度，官方的 `LevelHeightAccessor`：最低方块高度和区块段数。
///
/// 区块、区块柱、光照存储、POI 表各带一份，建的时候给，之后不变。只有两种值：
/// 主世界的 −64..320（[`OVERWORLD`](Self::OVERWORLD)），下界和末地的 0..256。
/// 按段定长的数组一律按 [`MAX_SECTION_COUNT`] / [`MAX_LIGHT_SECTION_COUNT`] 开，主世界的
/// 内存布局不变。光照柱的数组按主世界的段号排（−5 到 20），0..256 的维度用其中的 −1 到 16，
/// 段号换算因此和维度无关、只减一个常数。
///
/// A dimension's world height, vanilla's `LevelHeightAccessor`: the lowest block
/// and the number of sections. Chunks, columns, light storage and the POI table
/// each carry one, fixed at construction. Per-section fixed arrays are sized by
/// the maximum, so the overworld layout is unchanged. Light column arrays are
/// indexed by the overworld's section numbers (−5 to 20) and the 0..256
/// dimensions use −1 to 16 of them, so slot arithmetic is one constant
/// subtraction whatever the dimension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LevelHeight {
    /// 最低方块高度，16 的倍数。
    min_y: i16,
    /// 区块段数，不超过 [`MAX_SECTION_COUNT`]。
    sections: u8,
}

impl LevelHeight {
    /// 主世界：−64..320，24 段。
    pub const OVERWORLD: Self = Self::new(MIN_Y, WORLD_HEIGHT);

    /// 最低方块高度 `min_y`、总高度 `height` 的世界。两个数都必须是 16 的倍数，
    /// 段数在 1 到 [`MAX_SECTION_COUNT`] 之间，否则 panic（只来自事实表，不来自客户端）。
    ///
    /// A world from `min_y` spanning `height` blocks. Both must be multiples of
    /// 16 and the section count must lie in `1..=MAX_SECTION_COUNT`; anything
    /// else panics (values come from the fact table, never from clients).
    pub const fn new(min_y: i32, height: i32) -> Self {
        assert!(
            min_y % SECTION_SIZE == 0 && height % SECTION_SIZE == 0,
            "世界高度要按区块段对齐"
        );
        let sections = height / SECTION_SIZE;
        assert!(
            sections >= 1 && sections <= MAX_SECTION_COUNT as i32,
            "区块段数超出了上限"
        );
        assert!(
            min_y >= i16::MIN as i32 && min_y <= i16::MAX as i32,
            "最低高度超出了范围"
        );
        Self {
            min_y: min_y as i16,
            sections: sections as u8,
        }
    }

    /// 一个维度的世界高度。
    pub const fn of(facts: &DimensionFacts) -> Self {
        Self::new(facts.min_y, facts.height)
    }

    /// `getMinY`：最低的一层。
    #[inline]
    pub const fn min_y(self) -> i32 {
        self.min_y as i32
    }

    /// `getHeight`：总层数。
    #[inline]
    pub const fn height(self) -> i32 {
        self.sections as i32 * SECTION_SIZE
    }

    /// `getMaxY`：最高的一层（含）。
    #[inline]
    pub const fn max_y(self) -> i32 {
        self.min_y() + self.height() - 1
    }

    /// 最高一层再往上一层：`min_y()..top_y()` 就是世界的全部高度。
    #[inline]
    pub const fn top_y(self) -> i32 {
        self.min_y() + self.height()
    }

    /// `getSectionsCount`。
    #[inline]
    pub const fn section_count(self) -> usize {
        self.sections as usize
    }

    /// `getMinSectionY`。
    #[inline]
    pub const fn min_section_y(self) -> i32 {
        self.min_y() >> 4
    }

    /// `getMaxSectionY`（含）。
    #[inline]
    pub const fn max_section_y(self) -> i32 {
        self.min_section_y() + self.sections as i32 - 1
    }

    /// `LevelLightEngine.getLightSectionCount`：区块段上下各多一段。
    #[inline]
    pub const fn light_section_count(self) -> usize {
        self.sections as usize + 2
    }

    /// `LevelLightEngine.getMinLightSection`。
    #[inline]
    pub const fn min_light_section(self) -> i32 {
        self.min_section_y() - 1
    }

    /// 这一层在世界高度里（`!isOutsideBuildHeight`）。
    #[inline]
    pub const fn contains(self, y: i32) -> bool {
        y >= self.min_y() && y < self.top_y()
    }

    /// `getSectionIndexFromSectionY`：`section_y`（`y >> 4`）在区块里的下标，超出时是 `None`。
    #[inline]
    pub const fn section_index(self, section_y: i32) -> Option<usize> {
        let index = section_y - self.min_section_y();
        if index >= 0 && index < self.sections as i32 {
            Some(index as usize)
        } else {
            None
        }
    }
}

impl Default for LevelHeight {
    /// 缺省是主世界：还没区分维度的地方都按主世界建。
    fn default() -> Self {
        Self::OVERWORLD
    }
}
