//! 借用比较之前的 [`super::sync_dirty`]，原样留作测试参照（只在 `cfg(test)` 下编译）：
//! 每名玩家每刻都先建含修饰符的快照，再逐项和上次发出的比。等价测试和微基准拿它和现在的
//! 写法比发出的字节和留下的快照。
//!
//! [`super::sync_dirty`] as it was before the borrowed comparison, kept verbatim as a
//! test reference (`cfg(test)` only): every player builds a snapshot with modifiers
//! each tick before comparing it item by item with the last one sent. The equivalence
//! test and the micro benchmark compare sent bytes and kept snapshots with it.

use super::{attribute_frames, full_frames, syncable_states};
use crate::{inbound::PlayerId, region::Region};

pub(super) fn sync_dirty(region: &mut Region) {
    let ids: Vec<PlayerId> = region.players.keys().copied().collect();
    for id in ids {
        let (frames, viewers, current) = {
            let Some(player) = region.players.get(&id) else {
                continue;
            };
            let current = syncable_states(player);
            let sent = &player.sync.sent_attributes;
            let frames = if sent.is_empty() {
                full_frames(player)
            } else {
                let changed: Vec<i32> = current
                    .iter()
                    .filter(|state| {
                        !sent.iter().any(|prev| {
                            prev.0 == state.0
                                && prev.1 == state.1
                                && prev.2 == state.2
                                && prev.3 == state.3
                        })
                    })
                    .map(|state| state.0)
                    .collect();
                if changed.is_empty() {
                    None
                } else {
                    attribute_frames(player, Some(&changed))
                }
            };
            let viewers: Vec<PlayerId> = player.sync.seen_by().iter().copied().collect();
            (frames, viewers, current)
        };
        if let Some(frames) = frames {
            // 官方 `ServerEntity.sendDirtyEntityData` 调 `sendToTrackingPlayersAndSelf`：
            // 脏属性发给所有正在追踪的观察者以及玩家自己，这样客户端的最大生命、移速、
            // 挖掘速度等状态和服务端保持一致。观察者与自己共享同一份字节。
            //
            // Vanilla `ServerEntity.sendDirtyEntityData` calls
            // `sendToTrackingPlayersAndSelf`, sending dirty attributes to every
            // tracking observer and the player themselves. All recipients share
            // the same encoded bytes.
            for viewer in &viewers {
                region.links.send_frames(*viewer, &frames);
            }
            region.links.send_frames(id, &frames);
        }
        if let Some(player) = region.players.get_mut(&id) {
            player.sync.sent_attributes = current;
        }
    }
}
