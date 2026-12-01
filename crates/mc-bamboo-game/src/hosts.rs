//! 每个维度一个 Director 宿主（多维度设计稿 2.2）。
//!
//! 主世界的宿主开服就建、一直在；下界和末地的宿主懒建：第一次有票（强制加载、以后的传送门
//! 和换维度）时才建，没建的维度每刻不花一点钱（第 14 节「空维度零开销」）。[`Hosts`] 经
//! `Deref` 指向主世界那一份，所以只跟主世界打交道的老调用点一行不用改；要按维度走的地方
//! 用 [`Hosts::get_mut`] / [`Hosts::of`] / [`Hosts::iter_mut`]。
//!
//! One Director host per dimension (dimension design 2.2). The overworld's
//! exists from start-up; the nether's and the end's are built lazily, on the
//! first ticket (force-loading now, portals and dimension changes later), so a
//! dimension never built costs nothing per tick (section 14, "empty dimensions
//! cost nothing"). [`Hosts`] derefs to the overworld's, so call sites that only
//! deal with the overworld stay as they are; per-dimension code uses
//! [`Hosts::get_mut`] / [`Hosts::of`] / [`Hosts::iter_mut`].

use std::ops::{Deref, DerefMut};

use mc_bamboo_core::DimId;
use mc_bamboo_world::director::RegionId;

use crate::director_host::DirectorHost;

/// 三个维度的宿主。主世界的一直在。
///
/// The three dimensions' hosts. The overworld's always exists.
pub(crate) struct Hosts {
    /// 主世界的宿主。用 `Box` 是为了 Director 线程模式的独占交接（借出时换指针）。
    ///
    /// The overworld's host, boxed for the Director-thread pointer swap.
    overworld: Box<DirectorHost>,
    /// 下界、末地的宿主，没建时是 `None`。下标是 `DimId::index() - 1`。
    ///
    /// The nether's and the end's hosts, `None` until built; indexed by
    /// `DimId::index() - 1`.
    others: [Option<Box<DirectorHost>>; DimId::COUNT - 1],
}

impl Hosts {
    pub(crate) fn new(overworld: Box<DirectorHost>) -> Self {
        Self {
            overworld,
            others: [None, None],
        }
    }

    /// 维度 `dim` 的宿主（还没建时是 `None`）。
    ///
    /// The host of `dim` (`None` before it is built).
    pub(crate) fn get(&self, dim: DimId) -> Option<&DirectorHost> {
        match dim {
            DimId::Overworld => Some(&self.overworld),
            other => self.others[other.index() - 1].as_deref(),
        }
    }

    pub(crate) fn get_mut(&mut self, dim: DimId) -> Option<&mut DirectorHost> {
        match dim {
            DimId::Overworld => Some(&mut self.overworld),
            other => self.others[other.index() - 1].as_deref_mut(),
        }
    }

    /// 维度 `dim` 的宿主的 `Box`（Director 线程借出 / 收回时换指针用）。
    ///
    /// The box of `dim`'s host (swapped by the Director thread's lend / recall).
    pub(crate) fn boxed_mut(&mut self, dim: DimId) -> Option<&mut Box<DirectorHost>> {
        match dim {
            DimId::Overworld => Some(&mut self.overworld),
            other => self.others[other.index() - 1].as_mut(),
        }
    }

    /// 维度 `dim` 的宿主建了没有。
    ///
    /// Whether `dim`'s host has been built.
    pub(crate) fn contains(&self, dim: DimId) -> bool {
        self.get(dim).is_some()
    }

    /// 放进一个新建的下界 / 末地宿主（按它自己的维度）。主世界的不能换。
    ///
    /// Seat a newly built nether / end host (by its own dimension). The
    /// overworld's cannot be replaced.
    pub(crate) fn insert(&mut self, host: Box<DirectorHost>) {
        let dim = host.dim();
        assert_ne!(dim, DimId::Overworld, "主世界的宿主开服就有");
        let slot = &mut self.others[dim.index() - 1];
        debug_assert!(slot.is_none(), "{dim} 的宿主建了两次");
        *slot = Some(host);
    }

    /// 已经建了的维度，按 主世界 → 下界 → 末地 的顺序。
    ///
    /// The dimensions whose host exists, overworld → nether → end.
    pub(crate) fn dims(&self) -> impl Iterator<Item = DimId> + '_ {
        DimId::iter().filter(|&dim| self.contains(dim))
    }

    /// 除了主世界还有没有别的宿主（没有时多维度的逐宿主循环一律跳过，主世界逐字节不变）。
    ///
    /// Whether any host besides the overworld's exists (when none does, every
    /// per-host loop is skipped and the overworld stays byte-for-byte the same).
    pub(crate) fn has_others(&self) -> bool {
        self.others.iter().any(Option::is_some)
    }

    /// 岛 `id` 所在维度的宿主。岛只会在它的维度的宿主建好以后才有（宿主的信建出岛），
    /// 所以一定在；真不在时退回主世界的并在调试构建里断言。
    ///
    /// The host of island `id`'s dimension. Islands only appear after their
    /// dimension's host exists (its mail creates them), so it is there; if
    /// not, fall back to the overworld's and assert in debug builds.
    pub(crate) fn of(&mut self, id: RegionId) -> &mut DirectorHost {
        let dim = crate::island::dim_of(id);
        if self.contains(dim) {
            self.get_mut(dim).expect("刚看过")
        } else {
            debug_assert!(false, "岛 {id:#x} 所在的维度 {dim} 没有宿主");
            &mut self.overworld
        }
    }

    /// 全部已建的宿主，按维度顺序。
    ///
    /// Every built host, in dimension order.
    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut DirectorHost> {
        std::iter::once(&mut *self.overworld).chain(
            self.others
                .iter_mut()
                .filter_map(|host| host.as_deref_mut()),
        )
    }

    /// 全部已建的宿主（只读），按维度顺序。
    ///
    /// Every built host (read-only), in dimension order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &DirectorHost> {
        std::iter::once(&*self.overworld)
            .chain(self.others.iter().filter_map(|host| host.as_deref()))
    }

    /// 下界、末地里已建的宿主。
    ///
    /// The built nether / end hosts.
    pub(crate) fn others_mut(&mut self) -> impl Iterator<Item = &mut DirectorHost> {
        self.others
            .iter_mut()
            .filter_map(|host| host.as_deref_mut())
    }
}

impl Deref for Hosts {
    type Target = Box<DirectorHost>;

    fn deref(&self) -> &Box<DirectorHost> {
        &self.overworld
    }
}

impl DerefMut for Hosts {
    fn deref_mut(&mut self) -> &mut Box<DirectorHost> {
        &mut self.overworld
    }
}
