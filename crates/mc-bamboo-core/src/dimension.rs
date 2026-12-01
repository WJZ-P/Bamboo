//! 维度标识：Bamboo 只做官方的三个维度（主世界、下界、末地），不做数据包自定义维度。
//!
//! 维度的只读参数（`DimensionType` 和维度层的环境属性）在 `mc-bamboo-data` 的
//! `dimension` 模块里，按 [`DimId`] 取。
//!
//! Dimension identifiers. Bamboo only supports the three vanilla dimensions (the
//! overworld, the nether and the end), not data-pack dimensions. The read-only
//! parameters of each dimension live in `mc-bamboo-data`'s `dimension` module.

use std::{
    fmt,
    ops::{Index, IndexMut},
};

/// 一个维度，官方的 `ResourceKey<Level>`。判别值就是 [`PerDim`] 的下标。
///
/// [`DimId::ALL`] 的顺序是 主世界 → 下界 → 末地。官方 `MinecraftServer.levels` 只保证
/// 主世界第一（其余按 `Registry.entrySet()` 的散列顺序），Bamboo 固定成这个顺序。
///
/// A dimension, vanilla's `ResourceKey<Level>`. The discriminant is the
/// [`PerDim`] index. Vanilla only guarantees the overworld ticks first; Bamboo
/// fixes the order overworld, nether, end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum DimId {
    /// `Level.OVERWORLD`。
    #[default]
    Overworld = 0,
    /// `Level.NETHER`。
    Nether = 1,
    /// `Level.END`。
    End = 2,
}

/// 资源键的命名空间：三个维度都是 `minecraft`。
const NAMESPACE: &str = "minecraft";

impl DimId {
    /// 维度个数。
    pub const COUNT: usize = 3;

    /// 全部维度，主世界 → 下界 → 末地。
    pub const ALL: [Self; Self::COUNT] = [Self::Overworld, Self::Nether, Self::End];

    /// [`PerDim`] 的下标。
    pub const fn index(self) -> usize {
        self as usize
    }

    /// 下标对应的维度，越界时 `None`。
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Overworld),
            1 => Some(Self::Nether),
            2 => Some(Self::End),
            _ => None,
        }
    }

    /// 带命名空间的资源键，`Level.OVERWORLD` 等的 `identifier().toString()`；
    /// 同一个名字也是 `LevelStem` 的键。
    ///
    /// The namespaced resource key; the same name keys the `LevelStem`.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Overworld => "minecraft:overworld",
            Self::Nether => "minecraft:the_nether",
            Self::End => "minecraft:the_end",
        }
    }

    /// 资源键的路径部分（`Identifier.getPath()`）。存档目录
    /// `dimensions/minecraft/<路径>` 用它（`DimensionType.getStorageFolder`）。
    ///
    /// The path part of the key, used for the save folder
    /// `dimensions/minecraft/<path>` (`DimensionType.getStorageFolder`).
    pub const fn path(self) -> &'static str {
        match self {
            Self::Overworld => "overworld",
            Self::Nether => "the_nether",
            Self::End => "the_end",
        }
    }

    /// 资源键的命名空间部分，三个维度都是 `minecraft`。
    pub const fn namespace(self) -> &'static str {
        NAMESPACE
    }

    /// 按资源键找维度。照官方 `Identifier.parse`：没有冒号或冒号在开头时命名空间是
    /// `minecraft`，所以 `overworld` 和 `minecraft:overworld` 是同一个。不认识的键返回 `None`。
    ///
    /// Look a dimension up by resource key. Like vanilla `Identifier.parse`, a
    /// missing or empty namespace means `minecraft`. Unknown keys give `None`.
    pub fn from_key(key: &str) -> Option<Self> {
        let (namespace, path) = match key.split_once(':') {
            Some(("", path)) => (NAMESPACE, path),
            Some((namespace, path)) => (namespace, path),
            None => (NAMESPACE, key),
        };
        if namespace != NAMESPACE {
            return None;
        }
        Self::ALL.into_iter().find(|dim| dim.path() == path)
    }

    /// 按 [`DimId::ALL`] 的顺序遍历。
    pub fn iter() -> impl Iterator<Item = Self> {
        Self::ALL.into_iter()
    }
}

impl fmt::Display for DimId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

/// 每个维度一份 `T`，按 [`DimId`] 下标。全服状态里「每维度一份」的东西用它。
///
/// One `T` per dimension, indexed by [`DimId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PerDim<T>(pub [T; DimId::COUNT]);

impl<T> PerDim<T> {
    /// 按维度逐个构造。
    pub fn from_fn(mut make: impl FnMut(DimId) -> T) -> Self {
        Self(DimId::ALL.map(&mut make))
    }

    /// 按 [`DimId::ALL`] 的顺序遍历 `(维度, 值)`。
    pub fn iter(&self) -> impl Iterator<Item = (DimId, &T)> {
        DimId::ALL.into_iter().zip(self.0.iter())
    }

    /// 同 [`Self::iter`]，可变。
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (DimId, &mut T)> {
        DimId::ALL.into_iter().zip(self.0.iter_mut())
    }

    /// 逐个维度换成另一种值。
    pub fn map<U>(self, mut f: impl FnMut(DimId, T) -> U) -> PerDim<U> {
        let mut dims = DimId::ALL.into_iter();
        PerDim(
            self.0
                .map(|value| f(dims.next().expect("维度个数和数组长度相同"), value)),
        )
    }
}

impl<T> Index<DimId> for PerDim<T> {
    type Output = T;

    fn index(&self, dim: DimId) -> &T {
        &self.0[dim.index()]
    }
}

impl<T> IndexMut<DimId> for PerDim<T> {
    fn index_mut(&mut self, dim: DimId) -> &mut T {
        &mut self.0[dim.index()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip() {
        for dim in DimId::iter() {
            assert_eq!(DimId::from_key(dim.key()), Some(dim));
            assert_eq!(DimId::from_key(dim.path()), Some(dim));
            assert_eq!(DimId::from_key(&format!(":{}", dim.path())), Some(dim));
            assert_eq!(DimId::from_index(dim.index()), Some(dim));
            assert_eq!(dim.to_string(), dim.key());
            assert_eq!(
                dim.key(),
                format!("{}:{}", dim.namespace(), dim.path()),
                "键 = 命名空间:路径"
            );
        }
        assert_eq!(DimId::from_key("minecraft:overworld_caves"), None);
        assert_eq!(DimId::from_key("bamboo:overworld"), None);
        assert_eq!(DimId::from_key("minecraft:"), None);
        assert_eq!(DimId::from_key(""), None);
        assert_eq!(DimId::from_index(DimId::COUNT), None);
        assert_eq!(DimId::default(), DimId::Overworld);
    }

    #[test]
    fn order_is_overworld_nether_end() {
        assert_eq!(
            DimId::iter().map(DimId::index).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert!(DimId::Overworld < DimId::Nether && DimId::Nether < DimId::End);
    }

    #[test]
    fn per_dim_indexes_by_dimension() {
        let mut names = PerDim::from_fn(DimId::path);
        assert_eq!(names[DimId::Nether], "the_nether");
        names[DimId::End] = "end";
        assert_eq!(
            names
                .iter()
                .map(|(dim, name)| (dim, *name))
                .collect::<Vec<_>>(),
            [
                (DimId::Overworld, "overworld"),
                (DimId::Nether, "the_nether"),
                (DimId::End, "end")
            ]
        );
        for (dim, name) in names.iter_mut() {
            if dim == DimId::Overworld {
                *name = "home";
            }
        }
        let lengths = names.map(|_, name| name.len());
        assert_eq!(lengths.0, [4, 10, 3]);
    }
}
