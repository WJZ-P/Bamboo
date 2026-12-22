//! 改成增量之前的玩家间配对，原样留着只给测试当参照：每刻对每名玩家把 `seen_by` 里的
//! 观察者逐个查表重判，再把所在区块的观察者里还没配对的逐个判一遍。等价测试和微基准让
//! 两份实现在同一场景里逐刻跑，比每名玩家收到的全部字节和每名玩家的观察者集合。
//!
//! Player-to-player pairing as it was before it became incremental, kept
//! verbatim as a test reference: every tick each player's `seen_by` is looked
//! up and judged again one by one, then the observers of its chunk not yet
//! paired. The equivalence tests and the micro benchmark run both side by side
//! and compare every byte each player receives and every observer set.

use super::{MAX_TRACKING_RANGE, ViewerChanges, apply_viewer_changes, send_changes, visible_range};
use crate::{player::Player, region::Region};
use mc_bamboo_protocol::packet::play::GameMode;

/// 改动之前的 [`super::sync_entities`]：配对用 [`update_pairings`]，其余相同。
///
/// The old [`super::sync_entities`]: pairing by [`update_pairings`], the rest
/// unchanged.
pub(crate) fn sync_entities(region: &mut Region) {
    update_pairings(region);
    for player in region.players.values_mut() {
        send_changes(player, &mut region.links);
    }
}

/// 改动之前的配对。
///
/// The old pairing.
pub(crate) fn update_pairings(region: &mut Region) {
    let changes: Vec<ViewerChanges> = region
        .players
        .values()
        .filter_map(|target| viewer_changes(region, target))
        .collect();
    for change in changes {
        apply_viewer_changes(region, change);
    }
}

fn viewer_changes(region: &Region, target: &Player) -> Option<ViewerChanges> {
    let mut gained = Vec::new();
    let mut lost = Vec::new();
    for &viewer_id in target.sync.seen_by.iter() {
        let visible = region
            .players
            .get(&viewer_id)
            .is_some_and(|viewer| is_visible(viewer, target, region));
        if !visible {
            lost.push(viewer_id);
        }
    }
    for &viewer_id in region.chunk_observers.viewers(target.chunk_pos()) {
        if target.sync.seen_by.contains(&viewer_id) {
            continue;
        }
        if let Some(viewer) = region.players.get(&viewer_id)
            && is_visible(viewer, target, region)
        {
            gained.push(viewer_id);
        }
    }
    (!gained.is_empty() || !lost.is_empty()).then_some(ViewerChanges {
        target: target.id,
        gained,
        lost,
    })
}

/// 改动之前的可见判定，和现在的 [`super::pairing`] 里那一份逐位相同。
///
/// The old visibility test, bit-identical to the one in [`super::pairing`].
pub(crate) fn is_visible(viewer: &Player, target: &Player, region: &Region) -> bool {
    if viewer.id == target.id
        || viewer
            .hidden
            .has(mc_bamboo_plugin::abi::DATA_PLAYER, target.uuid.as_bytes())
    {
        return false;
    }
    if viewer.game_mode == GameMode::Spectator {
        if target.camera.is_some() {
            return false;
        }
    } else if target.game_mode == GameMode::Spectator {
        return false;
    }
    let range = visible_range(
        viewer.view_distance(region.view_distance),
        region
            .global
            .properties
            .scaled_tracking_range(MAX_TRACKING_RANGE),
    );
    let dx = viewer.position().x - target.position().x;
    let dz = viewer.position().z - target.position().z;
    dx * dx + dz * dz <= range * range && viewer.chunks.is_chunk_tracked(target.chunk_pos())
}
