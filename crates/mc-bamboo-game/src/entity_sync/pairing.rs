//! 玩家之间的配对增量：只重判输入可能变了的（观察者，目标）对。
//!
//! 一对的判定（[`judge`]，和改动之前的 `is_visible` 逐位相同）读：双方是否旁观、目标有没有
//! 镜头、观察者的可见距离、双方的水平位置、观察者对目标所在区块的已发状态；进入还要看观察者
//! 在不在目标所在区块的观察者名单里，离开看他在不在目标的 `seen_by` 里。
//!
//! 每刻先比出**变了的玩家**：新来的、走了的、上面这些输入里除位置以外任何一项变了的（视图
//! 变了也算）、离自己的锚点超过 [`SKIN`] 的；变了的玩家重新落锚，他和所有人的对都重判（作为
//! 目标时整个重判，作为观察者时每个目标都带上他）。其余的对只在两种情况下重判：
//!
//! - 观察者这期间有区块进出过待发集合（[`ChunkTracker::drain_tracked_changes`]），而目标就在
//!   这些区块里：已发状态可能变了；
//! - 按两人的锚点算，这一对的距离离可见距离不到 `2·SKIN`（**没定**的对，记在目标那一行）：
//!   两人各自还能再走 `SKIN`，距离判定可能翻。
//!
//! 剩下的对，两人离锚点都不到 `SKIN`，按锚点算的距离离边界超过 `2·SKIN`，距离判定和上次判定
//! 时相同；别的输入也没变（变了的话其中一人就是变了的玩家），所以判定结果和上次相同。上次判定
//! 之后 `seen_by` 已经跟着结果改过，于是这一刻这一对既不会进入也不会离开，跳过它和整个重判
//! 发出的包逐字节相同。
//!
//! 进入 / 离开照旧按目标的 `PlayerId` 升序、每个目标先离开后进入、各自按观察者升序发出。
//!
//! Incremental player-to-player pairing: only (viewer, target) pairs whose
//! inputs may have changed are judged again. A pair's test ([`judge`],
//! bit-identical to the old `is_visible`) reads both spectator states, the
//! target's camera, the viewer's range, both horizontal positions and the
//! viewer's sent state for the target's chunk; entering also needs the viewer
//! among the observers of the target's chunk, leaving needs him in `seen_by`.
//! Each tick the **changed players** are found first: new, gone, any input but
//! the position changed (the view included), or farther than [`SKIN`] from
//! their anchor. They are re-anchored and every pair they are part of is judged.
//! Other pairs are judged only when the viewer's chunks entered or left
//! `pending` and the target stands in one of them, or when, by anchors, the
//! pair's distance is within `2·SKIN` of the range (an **unsettled** pair, kept
//! on the target's row). Every remaining pair has both players within `SKIN`
//! of their anchors and the anchored distance more than `2·SKIN` from the edge,
//! so the distance test, like every other input, is what it was at the last
//! judgement; `seen_by` already follows that result, so the pair can neither
//! enter nor leave and skipping it sends exactly the bytes a full pass would.

use mc_bamboo_core::ChunkPos;
use mc_bamboo_protocol::packet::play::GameMode;

use super::{MAX_TRACKING_RANGE, ViewerChanges, apply_viewer_changes, visible_range};
use crate::{
    chunk_tracking::{ChunkObservers, ChunkView},
    inbound::PlayerId,
    player::Player,
    region::Region,
};

/// 玩家离开锚点多远（水平，格）以内不算动：两人各走这么远，一对的距离最多变 `2·SKIN`。
/// 和一个区块一样宽：走出一个区块本来就要重判（目标所在区块变了），锚点再近也省不下多少。
///
/// How far (horizontally, in blocks) a player may stray from the anchor without
/// counting as moved: with both players that far, a pair's distance changes by
/// at most `2·SKIN`. One chunk wide: leaving a chunk forces a re-judgement
/// anyway (the target's chunk changed), so a closer anchor saves little.
pub(super) const SKIN: f64 = 16.0;

/// 一对按锚点算的距离离边界超过这么多才算定了：`2·SKIN`，加一点吸收浮点误差的余量
/// （坐标不超过三千万格时减法误差在 1e-8 格的量级）。
///
/// How far from the edge a pair's anchored distance must be to count as
/// settled: `2·SKIN` plus slack for floating-point error (around 1e-8 blocks
/// for coordinates up to thirty million).
const MARGIN: f64 = 2.0 * SKIN + 1.0 / 64.0;

/// 一对的判定里玩家自己那一侧除位置以外的全部输入。两刻之间它没变、人也没离开锚点，
/// 这名玩家参与的对就只可能因为对方或者已发区块而变。
///
/// Every input of a pair's test on one player's side except the position.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Key {
    spectator: bool,
    camera: bool,
    /// `Player::view_distance`：观察者的可见距离。
    view_distance: i32,
    /// 目标所在区块：观察者对它的已发状态、它的观察者名单都看这个。
    chunk: ChunkPos,
    /// 观察者的跟踪范围：变了的话已发状态和观察者名单都可能变。
    view: Option<ChunkView>,
    /// 配对之外改过 `seen_by` 的次数（离开、换维度）。
    epoch: u32,
    /// 插件让他隐了哪几位、他看不看得见隐身的人。 / Hidden bits and whether he sees hidden players.
    vanish: u8,
}

impl Key {
    fn of(player: &Player, server_view_distance: i32) -> Self {
        Self {
            spectator: player.game_mode == GameMode::Spectator,
            camera: player.camera.is_some(),
            view_distance: player.view_distance(server_view_distance),
            chunk: player.chunk_pos(),
            view: player.chunks.view(),
            epoch: player.sync.pairing_epoch,
            vanish: player.vanish,
        }
    }
}

/// 一名玩家在配对里的记录，按 `PlayerId` 升序存。
///
/// One player's pairing record, kept in ascending `PlayerId` order.
#[derive(Debug)]
struct Row {
    id: PlayerId,
    key: Key,
    /// 上次落锚时的水平位置。
    anchor: (f64, f64),
    /// 这一刻是变了的玩家。
    fresh: bool,
    /// 以这名玩家为目标、还没定的观察者（升序）：每刻都重判。
    unsettled: Vec<PlayerId>,
}

/// 玩家之间配对的增量状态，一个 [`Region`] 一份。
///
/// The incremental state of player-to-player pairing, one per [`Region`].
#[derive(Debug, Default)]
pub(crate) struct PlayerPairing {
    /// 上次配对时的服务端视距和缩放后的玩家追踪范围；变了就全部重判。
    globals: Option<(i32, i32)>,
    rows: Vec<Row>,
    /// 以下是每刻复用的缓冲。
    spare: Vec<Row>,
    /// 变了的玩家，含走了的，升序。
    changed: Vec<PlayerId>,
    /// （观察者，已发状态可能变了的区块）。
    logged: Vec<(PlayerId, ChunkPos)>,
    /// （区块，站在里面的玩家），按区块排序。
    by_chunk: Vec<(ChunkPos, PlayerId)>,
    /// 区块日志带出的（目标，观察者），升序去重。
    touched: Vec<(PlayerId, PlayerId)>,
    /// 一个目标这一刻要重判的观察者。
    candidates: Vec<PlayerId>,
}

impl PlayerPairing {
    /// 忘掉全部记录，下一刻每一对都重判。岛拆分、合并时调用。
    ///
    /// Forget every record so every pair is judged next tick. Called on island
    /// splits and merges.
    pub(crate) fn reset(&mut self) {
        self.globals = None;
        self.rows.clear();
    }

    /// 测试用：没定的对一共多少。
    ///
    /// Test only: how many pairs are unsettled.
    #[cfg(test)]
    pub(crate) fn unsettled_pairs(&self) -> usize {
        self.rows.iter().map(|row| row.unsettled.len()).sum()
    }
}

/// 一对判定要用的一名玩家的数据，这一刻按 `PlayerId` 升序建一次。
///
/// One player's data for pair tests, built once per tick in ascending order.
struct Seat<'p> {
    id: PlayerId,
    x: f64,
    z: f64,
    anchor: (f64, f64),
    /// [`visible_range`]：作为观察者时的可见距离，格。
    range: f64,
    spectator: bool,
    camera: bool,
    chunk: ChunkPos,
    player: &'p Player,
}

/// 这一刻的配对：只重判可能变了的对，进入 / 离开和整个重判逐字节相同。
///
/// This tick's pairing: only pairs that may have changed are judged; entries and
/// exits are byte-identical to a full pass.
pub(super) fn update_pairings(region: &mut Region) {
    let globals = (
        region.view_distance,
        region
            .global
            .properties
            .scaled_tracking_range(MAX_TRACKING_RANGE),
    );
    refresh(&mut region.player_pairing, &mut region.players, globals);
    let changes = judge_changed_pairs(
        &mut region.player_pairing,
        &region.players,
        &region.chunk_observers,
        globals.1,
    );
    for change in changes {
        apply_viewer_changes(region, change);
    }
}

/// 第一遍：比出变了的玩家、给他们落锚，取走每名玩家的已发区块日志。
///
/// First pass: find the changed players and re-anchor them, and take every
/// player's sent-chunk log.
fn refresh(
    pairing: &mut PlayerPairing,
    players: &mut crate::player::PlayerMap,
    globals: (i32, i32),
) {
    let everyone = pairing.globals != Some(globals);
    pairing.globals = Some(globals);
    let PlayerPairing {
        rows,
        spare,
        changed,
        logged,
        ..
    } = pairing;
    changed.clear();
    logged.clear();
    spare.clear();
    let mut previous = rows.drain(..).peekable();
    for player in players.values_mut() {
        while let Some(gone) = previous.next_if(|row| row.id < player.id) {
            changed.push(gone.id);
        }
        let key = Key::of(player, globals.0);
        let position = (player.position().x, player.position().z);
        let (mut fresh, anchor, mut unsettled) = match previous.next_if(|row| row.id == player.id) {
            Some(row) if !everyone && row.key == key && within_skin(row.anchor, position) => {
                (false, row.anchor, row.unsettled)
            }
            Some(row) => (true, position, row.unsettled),
            None => (true, position, Vec::new()),
        };
        let mark = logged.len();
        let complete = player
            .chunks
            .drain_tracked_changes(|chunk| logged.push((player.id, chunk)));
        if fresh || !complete {
            // 整个重判的玩家不用日志；记不全的日志等于什么都可能变了。
            // A fully re-judged player needs no log; an incomplete log means
            // anything may have changed.
            logged.truncate(mark);
            fresh = true;
        }
        if fresh {
            changed.push(player.id);
            unsettled.clear();
        }
        spare.push(Row {
            id: player.id,
            key,
            anchor: if fresh { position } else { anchor },
            fresh,
            unsettled,
        });
    }
    changed.extend(previous.map(|gone| gone.id));
    std::mem::swap(rows, spare);
}

/// 离锚点不超过 [`SKIN`]。位置是 NaN 时不成立，于是每刻都重判。
///
/// Within [`SKIN`] of the anchor; false for NaN positions, which are then
/// re-judged every tick.
fn within_skin(anchor: (f64, f64), position: (f64, f64)) -> bool {
    let dx = position.0 - anchor.0;
    let dz = position.1 - anchor.1;
    dx * dx + dz * dz <= SKIN * SKIN
}

/// 第二遍：逐个目标重判要判的对，返回有进入或离开的目标（按目标升序）。
///
/// Second pass: judge each target's pairs that need it; returns the targets with
/// entries or exits, ascending.
fn judge_changed_pairs(
    pairing: &mut PlayerPairing,
    players: &crate::player::PlayerMap,
    observers: &ChunkObservers,
    entity_range: i32,
) -> Vec<ViewerChanges> {
    let PlayerPairing {
        globals,
        rows,
        changed,
        logged,
        by_chunk,
        touched,
        candidates,
        ..
    } = pairing;
    let server_view_distance = globals.map_or(0, |globals| globals.0);
    let seats: Vec<Seat<'_>> = players
        .values()
        .zip(rows.iter())
        .map(|(player, row)| Seat {
            id: player.id,
            x: player.position().x,
            z: player.position().z,
            anchor: row.anchor,
            range: visible_range(player.view_distance(server_view_distance), entity_range),
            spectator: row.key.spectator,
            camera: row.key.camera,
            chunk: row.key.chunk,
            player,
        })
        .collect();
    debug_assert_eq!(seats.len(), rows.len(), "配对记录和玩家表要一一对应");

    // 已发状态可能变了的区块里站着的目标，和那名观察者组成一对。
    // Targets standing in chunks whose sent state may have changed, paired
    // with that viewer.
    touched.clear();
    if !logged.is_empty() {
        by_chunk.clear();
        by_chunk.extend(seats.iter().map(|seat| (seat.chunk, seat.id)));
        by_chunk.sort_unstable();
        for &(viewer, chunk) in logged.iter() {
            let start = by_chunk.partition_point(|&(at, _)| at < chunk);
            for &(_, target) in by_chunk[start..].iter().take_while(|&&(at, _)| at == chunk) {
                touched.push((target, viewer));
            }
        }
        touched.sort_unstable();
        touched.dedup();
    }

    let mut out = Vec::new();
    let mut touched_at = 0;
    for (target, row) in seats.iter().zip(rows.iter_mut()) {
        let touched_start = touched_at;
        while touched
            .get(touched_at)
            .is_some_and(|&(id, _)| id == target.id)
        {
            touched_at += 1;
        }
        let watching = observers.viewers(target.chunk);
        let seen_by = &target.player.sync.seen_by;
        let mut lost = Vec::new();
        let mut gained = Vec::new();
        let mut cursor = 0;
        if row.fresh {
            // 整个重判：`seen_by` 和区块观察者两路并排走，和改动之前同一批候选、同一个顺序。
            // A full pass: `seen_by` and the chunk's observers side by side, the
            // same candidates in the same order as before.
            row.unsettled.clear();
            let mut seen = seen_by.iter().copied().peekable();
            let mut near = watching.iter().copied().peekable();
            loop {
                let (viewer, in_seen, in_near) = match (seen.peek(), near.peek()) {
                    (None, None) => break,
                    (Some(&a), Some(&b)) if a == b => {
                        seen.next();
                        near.next();
                        (a, true, true)
                    }
                    (Some(&a), Some(&b)) if a < b => {
                        seen.next();
                        (a, true, false)
                    }
                    (Some(&a), None) => {
                        seen.next();
                        (a, true, false)
                    }
                    (_, Some(&b)) => {
                        near.next();
                        (b, false, true)
                    }
                };
                let (visible, unsettled) = find_seat(&seats, &mut cursor, viewer)
                    .map_or((false, false), |viewer| judge(viewer, target));
                record(viewer, in_seen, in_near, visible, &mut lost, &mut gained);
                if unsettled {
                    row.unsettled.push(viewer);
                }
            }
        } else {
            candidates.clear();
            candidates.extend_from_slice(changed);
            candidates.extend_from_slice(&row.unsettled);
            candidates.extend(
                touched[touched_start..touched_at]
                    .iter()
                    .map(|&(_, viewer)| viewer),
            );
            if candidates.is_empty() {
                continue;
            }
            candidates.sort_unstable();
            candidates.dedup();
            row.unsettled.clear();
            for &viewer in candidates.iter() {
                if viewer == target.id {
                    continue;
                }
                let in_seen = seen_by.contains(&viewer);
                let (visible, unsettled) = find_seat(&seats, &mut cursor, viewer)
                    .map_or((false, false), |viewer| judge(viewer, target));
                let in_near = !in_seen && visible && watching.binary_search(&viewer).is_ok();
                record(viewer, in_seen, in_near, visible, &mut lost, &mut gained);
                if unsettled {
                    row.unsettled.push(viewer);
                }
            }
        }
        if !lost.is_empty() || !gained.is_empty() {
            out.push(ViewerChanges {
                target: target.id,
                gained,
                lost,
            });
        }
    }
    out
}

/// 一对的结论：在 `seen_by` 里却看不见了是离开；不在、在区块观察者里、看得见是进入。
///
/// A pair's outcome: in `seen_by` but no longer visible leaves; not in it,
/// among the chunk's observers and visible enters.
fn record(
    viewer: PlayerId,
    in_seen: bool,
    in_near: bool,
    visible: bool,
    lost: &mut Vec<PlayerId>,
    gained: &mut Vec<PlayerId>,
) {
    if in_seen {
        if !visible {
            lost.push(viewer);
        }
    } else if in_near && visible {
        gained.push(viewer);
    }
}

/// 在按 `PlayerId` 升序的表里找 `id`；同一轮里查的 ID 也是升序，游标只往前走。
///
/// Find `id` in the ascending table; the ids queried in one pass ascend too, so
/// the cursor only moves forward.
fn find_seat<'s, 'p>(
    seats: &'s [Seat<'p>],
    cursor: &mut usize,
    id: PlayerId,
) -> Option<&'s Seat<'p>> {
    while seats.get(*cursor).is_some_and(|seat| seat.id < id) {
        *cursor += 1;
    }
    seats.get(*cursor).filter(|seat| seat.id == id)
}

/// 一对的判定：`viewer` 看不看得见 `target`（和改动之前的 `is_visible` 逐位相同），以及这一对
/// 定没定（按锚点算的距离离边界不到 [`MARGIN`]，下一刻要再判）。
///
/// One pair: whether `viewer` sees `target` (bit-identical to the old
/// `is_visible`) and whether the pair is unsettled (its anchored distance is
/// within [`MARGIN`] of the range, so it must be judged again next tick).
fn judge(viewer: &Seat<'_>, target: &Seat<'_>) -> (bool, bool) {
    if viewer.id == target.id
        || viewer.player.hidden.has(target.player.uuid.as_bytes())
        || target.player.veiled_from(viewer.player)
    {
        return (false, false);
    }
    // 旁观：官方 `ServerPlayer.broadcastToPlayer`。
    // Spectators: official `ServerPlayer.broadcastToPlayer`.
    if viewer.spectator {
        if target.camera {
            return (false, false);
        }
    } else if target.spectator {
        return (false, false);
    }
    // 区块还没发到时不配对：`add_entity` 到达时区块要已经加载了。这个判定和距离无关，
    // 它的变化由区块日志和视图带出来，所以不算没定。
    // No pairing before the chunk was sent. It does not depend on the
    // distance; its changes come from the chunk log and the view, so it never
    // leaves a pair unsettled.
    if !viewer.player.chunks.is_chunk_tracked(target.chunk) {
        return (false, false);
    }
    let range = viewer.range;
    let dx = viewer.x - target.x;
    let dz = viewer.z - target.z;
    let visible = dx * dx + dz * dz <= range * range;
    let ax = viewer.anchor.0 - target.anchor.0;
    let az = viewer.anchor.1 - target.anchor.1;
    let anchored = ax * ax + az * az;
    let inner = range - MARGIN;
    let outer = range + MARGIN;
    let settled = (inner > 0.0 && anchored < inner * inner) || anchored > outer * outer;
    (visible, !settled)
}

#[cfg(test)]
mod tests;
