//! `EuclideanGameEventListenerRegistry`：每个区段一份监听者列表，按岛存放。
//!
//! 官方每个区块的每个区段一个 `ArrayList`，按登记先后遍历；这里用
//! `(区块, sectionY)` 做键，拆岛 / 合岛按区块搬行。

use std::collections::{BTreeMap, BTreeSet, HashMap};

use mc_bamboo_core::{BlockPos, ChunkPos};

use crate::{block_entity::BlockEntity, entity::EntityUid};

/// `EntityBlock.getListener` 非空：方块实体是不是游戏事件监听者。26.3 里实现
/// `GameEventListener.Provider` 的方块实体只有幽匿感测体（含校频幽匿感测体）、幽匿尖啸体和
/// 幽匿催发体，也没有方块覆盖 `getListener`；Bamboo 里它们正是 `listener_radius` 给出
/// `Some` 的那几种。
///
/// Whether `EntityBlock.getListener` is non-null for this block entity. In 26.3
/// only the sculk sensor (with the calibrated one), sculk shrieker and sculk
/// catalyst implement `GameEventListener.Provider`, and no block overrides
/// `getListener`; in Bamboo they are exactly the kinds whose `listener_radius` is `Some`.
pub fn is_listener(entity: &dyn BlockEntity) -> bool {
    entity.listener_radius().is_some()
}

/// 监听者是谁：方块实体按位置，实体按 uid。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListenerRef {
    /// 方块实体（幽匿感测体等）。
    BlockEntity(BlockPos),
    /// 实体（监守者、悦灵等）。
    Entity(EntityUid),
}

/// 实体监听者这一刻的两个区段：脚下 `blockPosition()` 所在的实体区段（官方
/// `EntitySectionStorage` 按它分段，变了才回调 `onSectionChange`），和监听点
/// （`EntityPositionSource`，眼睛）所在的区段（`DynamicGameEventListener.move` 登记到这里）。
///
/// The two sections of an entity listener right now: the entity section holding its
/// `blockPosition()` (vanilla `EntitySectionStorage` keys entities by it and calls
/// `onSectionChange` only when it changes), and the section of the listener point
/// (`EntityPositionSource`, the eye) where `DynamicGameEventListener.move` registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListenerSections {
    /// 脚下的实体区段。
    /// The entity section under the feet.
    pub feet: (ChunkPos, i32),
    /// 监听点（眼睛）所在的区段。
    /// The section of the listener point (the eye).
    pub eye: (ChunkPos, i32),
}

/// 一个实体监听者的登记记录。
/// One entity listener's registration record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EntityRecord {
    /// 登记在哪个区段：官方 `DynamicGameEventListener.lastSection`。
    /// Where it is registered: vanilla `DynamicGameEventListener.lastSection`.
    registered: (ChunkPos, i32),
    /// 上次 `move` 时脚下的实体区段。
    /// The entity section under the feet at the last `move`.
    feet: (ChunkPos, i32),
}

/// 调试事件在本岛收集，刻末按跟踪范围分发。
/// Collect events on the island and filter by tracking at the end of the tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DebugEvent {
    /// 邻居更新。 / Neighbor update.
    Neighbor(BlockPos),
    /// 至少有一个范围内监听者的事件。 / An event with an in-range listener.
    Game(super::GameEvent, mc_bamboo_core::Vec3),
    /// 登记监听者。 / A newly registered listener.
    Listener(ListenerRef),
    /// 流体、方块或空气。 / Fluid, block or air.
    Intersection(BlockPos, u8),
}

/// 没有管理员订阅时不建表。 / Absent without an operator subscription.
#[derive(Clone, Debug, Default)]
pub struct DebugEvents {
    /// 监听邻居更新。 / Observe neighbor updates.
    pub neighbors: bool,
    /// 监听游戏事件。 / Observe game events.
    pub game: bool,
    /// 监听新登记。 / Observe new registrations.
    pub listeners: bool,
    /// 监听碰撞检查。 / Observe inside checks.
    pub intersections: bool,
    /// 收集寻路调试数据。 / Capture path search data.
    pub paths: bool,
    /// 本刻记录。 / Current tick's records.
    pub pending: Vec<DebugEvent>,
}

impl DebugEvent {
    /// 流体优先于方块。 / Fluid takes precedence over block contact.
    pub fn intersection(pos: BlockPos, block: bool, fluid: bool) -> Self {
        Self::Intersection(
            pos,
            if fluid {
                1
            } else if block {
                0
            } else {
                2
            },
        )
    }
}

/// 按岛的监听者登记表。
#[derive(Clone, Debug, Default)]
pub struct GameEventListeners {
    /// 仅在有订阅时启用。 / Active only while subscribed.
    pub debug: Option<Box<DebugEvents>>,
    /// 对拍时记录实际投递入口的事件、发生位置及来源实体。
    /// Events at dispatch, their positions and source entities during replay.
    #[cfg(any(test, feature = "oracle-samples"))]
    pub observed: Option<
        Vec<(
            super::GameEvent,
            mc_bamboo_core::Vec3,
            super::dispatch::EventContext,
        )>,
    >,
    sections: HashMap<(ChunkPos, i32), Vec<ListenerRef>>,
    /// 实体监听者当前登记在哪个区段（对应官方 `DynamicGameEventListener.lastSection`），
    /// 以及上次 `move` 时脚下的实体区段。用 `BTreeMap` 让每刻的同步按 uid 升序，精确与
    /// 并行驱动逐位一致。
    ///
    /// Which section each entity listener is registered in (vanilla
    /// `DynamicGameEventListener.lastSection`) and the entity section under its feet at
    /// the last `move`. A `BTreeMap` keeps the per-tick sync in ascending uid order so
    /// precise and parallel drives agree bit for bit.
    entity_sections: BTreeMap<EntityUid, EntityRecord>,
}

impl GameEventListeners {
    /// `register`：追加到这一区段列表末尾，已登记的不重复加。
    pub fn register(&mut self, chunk: ChunkPos, section_y: i32, listener: ListenerRef) {
        let list = self.sections.entry((chunk, section_y)).or_default();
        if !list.contains(&listener) {
            list.push(listener);
            if let Some(debug) = &mut self.debug
                && debug.listeners
            {
                debug.pending.push(DebugEvent::Listener(listener));
            }
        }
    }

    /// `unregister`：列表空了就删掉这一区段（官方的 `onEmptyAction`）。
    pub fn unregister(&mut self, chunk: ChunkPos, section_y: i32, listener: ListenerRef) {
        let key = (chunk, section_y);
        if let Some(list) = self.sections.get_mut(&key) {
            list.retain(|l| *l != listener);
            if list.is_empty() {
                self.sections.remove(&key);
            }
        }
    }

    /// 这一区段的监听者，按登记先后。返回副本：投递期间登记表可能变。
    pub fn section(&self, chunk: ChunkPos, section_y: i32) -> Vec<ListenerRef> {
        self.listeners_in(chunk, section_y).to_vec()
    }

    /// 这一区段的监听者，按登记先后，不复制。只在不改登记表的遍历里用（分发收集候选）。
    ///
    /// This section's listeners in registration order, borrowed. Only for walks
    /// that leave the table alone (collecting dispatch candidates).
    pub fn listeners_in(&self, chunk: ChunkPos, section_y: i32) -> &[ListenerRef] {
        self.sections
            .get(&(chunk, section_y))
            .map_or(&[], Vec::as_slice)
    }

    /// `LevelChunk.addGameEventListener`：方块实体是 `GameEventListener.Provider`
    /// （幽匿感测体、校频幽匿感测体、幽匿尖啸体、幽匿催发体，见 [`is_listener`]）才登进
    /// 所在区段；别的方块实体（漏斗、熔炉、移动中的活塞……）什么也不做。
    ///
    /// `LevelChunk.addGameEventListener`: only a block entity that is a
    /// `GameEventListener.Provider` (sculk sensor, calibrated sculk sensor, sculk
    /// shrieker, sculk catalyst; see [`is_listener`]) joins its section; any
    /// other block entity is a no-op.
    pub fn add_block_entity(&mut self, entity: &dyn BlockEntity) {
        if is_listener(entity) {
            let pos = entity.pos();
            self.register(pos.chunk(), pos.y >> 4, ListenerRef::BlockEntity(pos));
        }
    }

    /// `LevelChunk.removeGameEventListener`：注销这一格的方块实体监听者，没登记过就什么也不做。
    ///
    /// `LevelChunk.removeGameEventListener`: unregister this cell's block entity
    /// listener; a no-op when none is registered.
    pub fn remove_block_entity(&mut self, pos: BlockPos) {
        self.unregister(pos.chunk(), pos.y >> 4, ListenerRef::BlockEntity(pos));
    }

    /// 这一区段当前是否还登记着 `listener`（投递中被注销的要跳过）。
    pub fn contains(&self, chunk: ChunkPos, section_y: i32, listener: ListenerRef) -> bool {
        self.sections
            .get(&(chunk, section_y))
            .is_some_and(|l| l.contains(&listener))
    }

    /// 官方什么时候调 `DynamicGameEventListener.move`：第一次见到（`onTrackingStart` 的
    /// `add`）和脚下的实体区段变了（`onSectionChange`）。脚下区段没变时眼睛跨了区段也不动，
    /// 监听者留在原区段，分发时按眼睛的当前位置量距离。`move` 本身是监听点区段没变就不动，
    /// 变了就注销旧的、登记新的。
    ///
    /// When vanilla calls `DynamicGameEventListener.move`: on first sight (`add` from
    /// `onTrackingStart`) and when the entity section under the feet changes
    /// (`onSectionChange`). An eye crossing a section while the feet stay put moves
    /// nothing; the listener stays where it is and dispatch measures from the current
    /// eye. `move` itself is a no-op when the listener point's section is unchanged,
    /// otherwise it unregisters the old one and registers the new one.
    pub fn sync_entity(&mut self, uid: EntityUid, at: ListenerSections) {
        let old = match self.entity_sections.get_mut(&uid) {
            Some(record) if record.feet == at.feet => return,
            Some(record) => {
                record.feet = at.feet;
                if record.registered == at.eye {
                    return;
                }
                Some(std::mem::replace(&mut record.registered, at.eye))
            }
            None => {
                self.entity_sections.insert(
                    uid,
                    EntityRecord {
                        registered: at.eye,
                        feet: at.feet,
                    },
                );
                None
            }
        };
        let listener = ListenerRef::Entity(uid);
        if let Some((old_chunk, old_y)) = old {
            self.unregister(old_chunk, old_y, listener);
        }
        self.register(at.eye.0, at.eye.1, listener);
    }

    /// `DynamicGameEventListener.remove`：按记录的区段注销。
    ///
    /// `DynamicGameEventListener.remove`: unregister from the recorded section.
    pub fn remove_entity(&mut self, uid: EntityUid) {
        if let Some(record) = self.entity_sections.remove(&uid) {
            let (chunk, y) = record.registered;
            self.unregister(chunk, y, ListenerRef::Entity(uid));
        }
    }

    /// 当前跟踪的实体监听者 uid，按升序。
    ///
    /// The tracked entity-listener uids, in ascending order.
    pub fn entity_listener_uids(&self) -> Vec<EntityUid> {
        self.entity_sections.keys().copied().collect()
    }

    /// 某实体监听者当前登记的区段。
    ///
    /// The section an entity listener is currently registered in.
    pub fn entity_section(&self, uid: EntityUid) -> Option<(ChunkPos, i32)> {
        self.entity_sections
            .get(&uid)
            .map(|record| record.registered)
    }

    /// 区块卸载：丢掉这一列的全部区段。
    pub fn remove_chunk(&mut self, chunk: ChunkPos) {
        self.sections.retain(|(c, _), _| *c != chunk);
        self.entity_sections
            .retain(|_, record| record.registered.0 != chunk);
    }

    /// 一批区块卸载：丢掉这些列的全部区段。官方卸载时整个 `LevelChunk` 连同它的区段
    /// 登记表一起丢掉，实体监听者随实体离开（`onTrackingEnd`）注销。表空时什么也不做。
    ///
    /// A batch of chunks unloads: drop every section of these columns. Vanilla
    /// drops the whole `LevelChunk` with its section registries, and entity
    /// listeners leave with their entities (`onTrackingEnd`). A no-op on an empty table.
    pub fn remove_chunks(&mut self, chunks: &BTreeSet<ChunkPos>) {
        if self.is_empty() || chunks.is_empty() {
            return;
        }
        self.sections.retain(|(c, _), _| !chunks.contains(c));
        self.entity_sections
            .retain(|_, record| !chunks.contains(&record.registered.0));
    }

    /// 拆岛：把这些区块的行搬到新表。
    pub fn split_off(&mut self, chunks: &BTreeSet<ChunkPos>) -> Self {
        let mut moved = Self::default();
        self.sections.retain(|key, list| {
            if chunks.contains(&key.0) {
                moved.sections.insert(*key, std::mem::take(list));
                false
            } else {
                true
            }
        });
        self.entity_sections.retain(|uid, record| {
            if chunks.contains(&record.registered.0) {
                moved.entity_sections.insert(*uid, *record);
                false
            } else {
                true
            }
        });
        moved
    }

    /// 合岛：把另一张表的行并进来。两边区块不相交。
    pub fn absorb(&mut self, other: Self) {
        self.sections.extend(other.sections);
        self.entity_sections.extend(other.entity_sections);
    }

    /// 不变量：没有空列表，每行的区块都在 `chunks` 里。
    pub fn check_invariants(&self, chunks: &BTreeSet<ChunkPos>) -> Result<(), String> {
        for ((chunk, y), list) in &self.sections {
            if list.is_empty() {
                return Err(format!("empty listener section {chunk:?} y={y}"));
            }
            if !chunks.contains(chunk) {
                return Err(format!("listener section {chunk:?} y={y} outside island"));
            }
        }
        for (uid, record) in &self.entity_sections {
            let (chunk, y) = &record.registered;
            if !chunks.contains(chunk) {
                return Err(format!("entity listener {uid} outside island"));
            }
            if !self
                .sections
                .get(&(*chunk, *y))
                .is_some_and(|list| list.contains(&ListenerRef::Entity(*uid)))
            {
                return Err(format!("entity listener {uid} missing from its section"));
            }
        }
        Ok(())
    }

    /// 登记表是否为空。
    pub fn is_empty(&self) -> bool {
        self.sections.is_empty() && self.entity_sections.is_empty()
    }

    /// 是否有登记的监听者或开启的对拍观测器。
    ///
    /// Whether any listener is registered or an oracle event observer is active.
    #[inline]
    pub fn has_observers(&self) -> bool {
        #[cfg(any(test, feature = "oracle-samples"))]
        if self.observed.is_some() {
            return true;
        }
        !self.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_order_and_split() {
        let c = ChunkPos::new(0, 0);
        let mut t = GameEventListeners::default();
        let a = ListenerRef::BlockEntity(BlockPos::new(1, 2, 3));
        let b = ListenerRef::BlockEntity(BlockPos::new(4, 2, 3));
        t.register(c, 0, a);
        t.register(c, 0, b);
        t.register(c, 0, a);
        assert_eq!(t.section(c, 0), vec![a, b]);
        let moved = t.split_off(&[c].into_iter().collect());
        assert!(t.is_empty());
        t.absorb(moved);
        assert!(t.check_invariants(&[c].into_iter().collect()).is_ok());
        t.unregister(c, 0, a);
        t.unregister(c, 0, b);
        assert!(t.is_empty());
    }

    #[test]
    fn entity_listener_moves_across_sections_and_survives_island_changes() {
        let a = ChunkPos::new(0, 0);
        let b = ChunkPos::new(1, 0);
        let uid = 7;
        let at = |chunk, feet, eye| ListenerSections {
            feet: (chunk, feet),
            eye: (chunk, eye),
        };
        let mut t = GameEventListeners::default();
        t.sync_entity(uid, at(a, 4, 4));
        assert_eq!(t.entity_section(uid), Some((a, 4)));
        assert_eq!(t.section(a, 4), vec![ListenerRef::Entity(uid)]);
        // 同区段是幂等的 `move`。
        t.sync_entity(uid, at(a, 4, 4));
        assert_eq!(t.section(a, 4), vec![ListenerRef::Entity(uid)]);
        // 脚下的实体区段没变、眼睛跨到上一段：官方不调 `move`，留在原区段。
        // The feet stay in their entity section while the eye crosses up: vanilla does
        // not call `move`, so the listener stays.
        t.sync_entity(uid, at(a, 4, 5));
        assert_eq!(t.entity_section(uid), Some((a, 4)));
        assert!(t.section(a, 5).is_empty());
        // 脚下跨区段：`onSectionChange` 按眼睛重新登记，旧区段注销。
        // The feet cross a section: `onSectionChange` re-registers at the eye.
        t.sync_entity(uid, at(a, 5, 5));
        assert!(t.section(a, 4).is_empty());
        assert_eq!(t.section(a, 5), vec![ListenerRef::Entity(uid)]);
        assert_eq!(t.entity_section(uid), Some((a, 5)));
        // 拆岛把实体记录按区块一起搬走。
        let moved = t.split_off(&[a].into_iter().collect());
        assert!(t.is_empty());
        assert_eq!(moved.entity_section(uid), Some((a, 5)));
        assert!(moved.check_invariants(&[a].into_iter().collect()).is_ok());
        // 合岛并进另一张表的实体记录，uid 仍升序。
        let mut other = GameEventListeners::default();
        other.sync_entity(9, at(b, 2, 2));
        let mut joined = GameEventListeners::default();
        joined.absorb(moved);
        joined.absorb(other);
        assert_eq!(joined.entity_listener_uids(), vec![7, 9]);
        assert!(
            joined
                .check_invariants(&[a, b].into_iter().collect())
                .is_ok()
        );
        // 移除与区块卸载都清掉记录。
        joined.remove_entity(7);
        assert_eq!(joined.entity_section(7), None);
        assert!(joined.section(a, 5).is_empty());
        joined.remove_chunk(b);
        assert_eq!(joined.entity_section(9), None);
        assert!(joined.is_empty());
    }
}
