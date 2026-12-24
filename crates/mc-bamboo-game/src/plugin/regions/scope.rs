//! 岛的监听位。`listen_in` 登记的事件只在岛上有这个插件的区域时才算进来，所以红石缓存这类
//! 「没人听就走快路」的地方，别的岛照旧。
//!
//! An island's subscription bits. Events from `listen_in` count only while the island holds one of
//! that plugin's regions, so places with a fast path when nobody listens, such as the redstone
//! cache, are unchanged on other islands.
use super::{Index, cross};
use crate::region::Region;
use mc_bamboo_core::{ChunkPos, DimId};
use mc_bamboo_plugin::{ExtendedHooks, HookMask, HookTable, abi};
use std::sync::Arc;

/// 区块走了以后，隔这么多刻再看能不能去掉监听位。
/// Ticks between checks for bits that can go because their chunks went.
const RECHECK: i64 = 100;

/// 不管区域都要听的。 / Heard whatever the regions are.
fn everywhere(hooks: &HookTable, index: &Index) -> (HookMask, ExtendedHooks) {
    let high = hooks.extended_hooks();
    let high = if index.reports_crossings() {
        high
    } else {
        high.without(abi::REGION_CROSS)
    };
    (hooks.hook_mask(), high)
}

/// 装插件时、还一片区域都没有时的监听位。 / The bits at start-up, without any region.
pub(crate) fn initial_hooks(hooks: &HookTable) -> (HookMask, ExtendedHooks) {
    everywhere(hooks, &Index::default())
}

/// 这些插件里有区域碰到这些区块的，监听位并在一起。
/// The joined bits of the plugins with a region over any of these chunks.
fn scoped(
    hooks: &HookTable,
    index: &Index,
    dim: DimId,
    chunks: impl Iterator<Item = ChunkPos>,
) -> (HookMask, ExtendedHooks) {
    let scopes = hooks.scoped_hooks();
    let mut bits = (0, ExtendedHooks::default());
    if scopes.is_empty() || !index.any_in(dim) {
        return bits;
    }
    let mut seen = vec![false; scopes.len()];
    let mut left = scopes.len();
    for chunk in chunks {
        index.over(dim, chunk, |plugin| {
            if let Ok(at) = scopes.binary_search_by_key(&plugin, |scope| scope.plugin)
                && !std::mem::replace(&mut seen[at], true)
            {
                left -= 1;
                bits = (bits.0 | scopes[at].low, bits.1.union(scopes[at].high));
            }
        });
        if left == 0 {
            break;
        }
    }
    bits
}

fn install(r: &mut Region, bits: (HookMask, ExtendedHooks)) {
    if (r.hook_mask, r.extended_hooks) != bits {
        (r.hook_mask, r.extended_hooks) = bits;
        crate::plugin::bind_entities(r);
    }
}

/// 岛一刻开头：换上新的区域表，隔一阵清掉用不着的监听位。
/// Start of an island's tick: take a new region table and now and then drop bits no longer needed.
#[inline]
pub(crate) fn refresh_regions(r: &mut Region) {
    let Some(local) = r.plugins.as_deref_mut() else {
        return;
    };
    if !local.session.regions.used {
        return;
    }
    if let Some(index) = &r.global.plugin_regions
        && !Arc::ptr_eq(index, &local.index)
    {
        let before = std::mem::replace(&mut local.index, index.clone());
        local.bridge.set_index(index.clone());
        if before.reports_crossings() != index.reports_crossings() {
            cross::forget_everyone(r);
        }
        rescope(r);
    } else if r.tick.game_time() % RECHECK == 0 {
        rescope(r);
    }
}

/// 按现在的区域和区块重算监听位。 / Work out the bits again from the current regions and chunks.
#[cold]
pub(crate) fn rescope(r: &mut Region) {
    let Some(local) = r.plugins.as_deref() else {
        return;
    };
    if !local.session.regions.used {
        return;
    }
    let hooks = &local.session.hooks;
    let (mut low, mut high) = everywhere(hooks, &local.index);
    let (more, further) = if r.chunks.is_loaded_mode() {
        scoped(hooks, &local.index, r.dim, r.chunks.loaded_unordered())
    } else if local.index.any_in(r.dim) {
        // 没有区块表的岛什么都拥有。 / An island without a chunk table owns everything.
        hooks
            .scoped_hooks()
            .iter()
            .fold((0, ExtendedHooks::default()), |bits, scope| {
                (bits.0 | scope.low, bits.1.union(scope.high))
            })
    } else {
        Default::default()
    };
    low |= more;
    high = high.union(further);
    install(r, (low, high));
}

/// 新来了一个区块：它在谁的区域里，就开始听谁要的。
/// A chunk arrived: start hearing what the owners of its regions want.
#[inline]
pub(crate) fn chunk_arrived(r: &mut Region, chunk: ChunkPos) {
    if let Some(local) = r.plugins.as_deref()
        && !local.session.hooks.scoped_hooks().is_empty()
    {
        let hooks = &local.session.hooks;
        let (low, high) = scoped(hooks, &local.index, r.dim, std::iter::once(chunk));
        let bits = (r.hook_mask | low, r.extended_hooks.union(high));
        install(r, bits);
    }
}

/// 并进来的岛听的也要听。 / Hear what the absorbed island heard too.
pub(crate) fn join_hooks(r: &mut Region, low: HookMask, high: ExtendedHooks) {
    let bits = (r.hook_mask | low, r.extended_hooks.union(high));
    install(r, bits);
}
