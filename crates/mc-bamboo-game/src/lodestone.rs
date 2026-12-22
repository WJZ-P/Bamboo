use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, mpsc},
};

use mc_bamboo_core::{BlockPos, DimId, Hand, PerDim};
use mc_bamboo_data::{items, registries::data_component_type::LODESTONE_TRACKER, sounds};
use mc_bamboo_world::{
    LevelHeight,
    director::Owner,
    poi::{PoiStore, PoiType},
    store::ChunkStore,
};

use crate::{
    global_port::{GlobalEffect, GlobalPort},
    hosts::Hosts,
    island::Islands,
};

use mc_bamboo_protocol::{
    components::{ComponentPatch, ComponentValue, PatchEntry, value::GlobalPos},
    item::ItemStack,
    packet::play::GameMode,
};

use crate::{inbound::PlayerId, interaction, inventory, region::Region};

/// 绑定手里的指南针。生存模式单个直接改，其余情况往物品栏加入一个绑定后的副本。
/// Bind the held compass in place for a single survival compass, or add a bound copy.
pub(crate) fn bind(
    region: &mut Region,
    id: PlayerId,
    hand: Hand,
    pos: BlockPos,
    held: &ItemStack,
) -> bool {
    let Ok(mut patch) = ComponentPatch::from_opaque(held) else {
        return false;
    };
    let target = GlobalPos {
        dimension: region.dim.key().to_owned(),
        pos,
    };
    patch.put(
        LODESTONE_TRACKER,
        PatchEntry::Set(ComponentValue::LodestoneTracker {
            target: Some(target),
            tracked: true,
        }),
    );
    let mut bound = held.clone();
    bound.count = 1;
    (bound.added, bound.removed) = patch.to_opaque();
    let Some(player) = region.players.get(&id) else {
        return false;
    };
    let creative = player.game_mode == GameMode::Creative;
    let in_place = !creative && held.count == 1;

    interaction::send_effects(
        region,
        None,
        &[mc_bamboo_blocks::Effect::Sound {
            sound: i32::from(sounds::sound_event("minecraft:item.lodestone_compass.lock")),
            source: sounds::PLAYERS,
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y) + 0.5,
            z: f64::from(pos.z) + 0.5,
            volume: 1.0,
            pitch: 1.0,
            except_initiator: false,
            seed: None,
        }],
    );

    if let Some(player) = region.players.get_mut(&id) {
        let slot = player.inventory.hand_slot(hand);
        if in_place {
            player.inventory.slots[slot] = bound;
            inventory::send_slot(player, &mut region.links, slot);
            return true;
        }
        if !creative {
            player.inventory.slots[slot].count -= 1;
            inventory::send_slot(player, &mut region.links, slot);
        }
    }
    inventory::give_or_drop(region, id, bound);
    true
}

/// 磁石已登记与否。有键而值为空时查询还未完成。
/// Lodestone presence. A key with no value has a pending lookup.
pub(crate) type Facts = BTreeMap<BlockPos, Option<bool>>;

type PendingRead = mpsc::Receiver<Result<bool, String>>;

/// 主控持有维度级查询状态。岛读取只读快照，磁盘读由区块 IO 线程完成。
/// Dimension-wide lodestone lookups. Islands read snapshots and chunk IO reads storage.
#[derive(Default)]
pub(crate) struct Cache {
    pub(crate) facts: PerDim<Arc<Facts>>,
    waiting: BTreeSet<(DimId, BlockPos)>,
    reading: BTreeMap<(DimId, BlockPos), PendingRead>,
}

/// 岛每刻提交的磁石变化和新查询。
/// An island’s lodestone changes and lookup requests for this tick.
pub(crate) struct Changes {
    changed: BTreeMap<BlockPos, bool>,
    requested: BTreeSet<BlockPos>,
}

fn poi_type() -> PoiType {
    mc_bamboo_world::poi::poi_for_state(mc_bamboo_data::blocks::LODESTONE)
        .expect("磁石有对应的注册 POI")
}

impl Cache {
    /// 合并岛的增删。活区块发生变化时，丢弃这个位置的旧读盘请求。
    /// Apply island changes and discard any older disk lookup for changed positions.
    pub(crate) fn apply(&mut self, dim: DimId, changes: Changes) {
        let facts = Arc::make_mut(&mut self.facts[dim]);
        for (pos, exists) in changes.changed {
            facts.insert(pos, Some(exists));
            self.waiting.remove(&(dim, pos));
            self.reading.remove(&(dim, pos));
        }
        for pos in changes.requested {
            if let std::collections::btree_map::Entry::Vacant(entry) = facts.entry(pos) {
                entry.insert(None);
                self.waiting.insert((dim, pos));
            }
        }
    }

    /// 读取已放回主控的岛和异步 IO 回执。
    /// Read parked islands and collect completed asynchronous disk reads.
    pub(crate) fn poll(&mut self, islands: &Islands, hosts: &Hosts) {
        self.reading.retain(|&(dim, pos), result| {
            if let Some(exists) = loaded(islands, dim, pos) {
                Arc::make_mut(&mut self.facts[dim]).insert(pos, Some(exists));
                return false;
            }
            if hosts.get(dim).is_some_and(|host| waits_for_island(host, pos)) {
                return true;
            }
            match result.try_recv() {
                Ok(Ok(exists)) => {
                    Arc::make_mut(&mut self.facts[dim]).insert(pos, Some(exists));
                    false
                }
                Ok(Err(error)) => {
                    tracing::warn!(%dim, ?pos, %error, "could not read lodestone point of interest");
                    false
                }
                Err(error) => error == mpsc::TryRecvError::Empty,
            }
        });
        self.waiting.retain(|&(dim, pos)| {
            if let Some(exists) = loaded(islands, dim, pos) {
                Arc::make_mut(&mut self.facts[dim]).insert(pos, Some(exists));
                return false;
            }
            let Some(host) = hosts.get(dim) else {
                return true;
            };
            if waits_for_island(host, pos) {
                return true;
            }
            if let Some(io) = host.io() {
                let facts = mc_bamboo_data::dimension::DimensionFacts::of(dim);
                let height = LevelHeight::new(facts.min_y, facts.height);
                self.reading
                    .insert((dim, pos), io.check_poi(pos, poi_type(), height));
            } else {
                Arc::make_mut(&mut self.facts[dim]).insert(pos, Some(false));
            }
            false
        });
    }
}

fn waits_for_island(host: &crate::director_host::DirectorHost, pos: BlockPos) -> bool {
    matches!(
        host.director().owner_at(pos.chunk()),
        Some(Owner::Region(_) | Owner::Delivering | Owner::Reclaiming)
    )
}

fn loaded(islands: &Islands, dim: DimId, pos: BlockPos) -> Option<bool> {
    let island = islands.get(islands.island_of_chunk_in(dim, pos.chunk())?)?;
    Some(island.region.poi.exists_at_position(poi_type(), pos))
}

struct View<'a> {
    dim: DimId,
    chunks: &'a ChunkStore,
    poi: &'a PoiStore,
    facts: &'a Facts,
}

impl View<'_> {
    fn exists(&self, pos: BlockPos) -> Option<bool> {
        if !self.chunks.height().contains(pos.y)
            || !(-30_000_000..30_000_000).contains(&pos.x)
            || !(-30_000_000..30_000_000).contains(&pos.z)
        {
            return Some(false);
        }
        if self.chunks.is_loaded(pos.chunk()) {
            return Some(self.poi.exists_at_position(poi_type(), pos));
        }
        self.facts.get(&pos).copied().flatten()
    }

    /// 指着的磁石没了时换上的组件字节；没变是 `None`。
    ///
    /// The component bytes to put in when the lodestone pointed at is gone; `None` when nothing
    /// changes.
    fn tick_stack(&self, stack: &ItemStack, requested: &mut BTreeSet<BlockPos>) -> Option<Vec<u8>> {
        if stack.item != items::COMPASS || stack.is_empty() {
            return None;
        }
        let (_, bytes) = stack
            .added
            .iter()
            .find(|(kind, _)| *kind == LODESTONE_TRACKER)?;
        let mut cursor = mc_bamboo_protocol::components::cursor::Cursor::new(bytes);
        let Ok(ComponentValue::LodestoneTracker {
            target: Some(target),
            tracked: true,
        }) = ComponentValue::read(&mut cursor, LODESTONE_TRACKER)
        else {
            return None;
        };
        if DimId::from_key(&target.dimension) != Some(self.dim) {
            return None;
        }
        match self.exists(target.pos) {
            Some(false) => {
                let mut lost = Vec::new();
                ComponentValue::LodestoneTracker {
                    target: None,
                    tracked: true,
                }
                .write(&mut lost);
                Some(lost)
            }
            Some(true) => None,
            None => {
                if !self.facts.contains_key(&target.pos) {
                    requested.insert(target.pos);
                }
                None
            }
        }
    }
}

/// 玩家库存刻更新磁石指南针；只有解析出有效组件才读区块或请求查询。
/// Tick player inventory compasses, reading the world only when the tracker is relevant.
pub(crate) fn tick(port: &mut GlobalPort<'_>, region: &mut Region) {
    let mut changes = Changes {
        changed: std::mem::take(&mut region.block_changes.lodestones),
        requested: BTreeSet::new(),
    };
    let view = View {
        dim: region.dim,
        chunks: &region.chunks,
        poi: &region.poi,
        facts: &region.global.lodestones,
    };
    for player in region.players.values_mut() {
        for slot in inventory::ARMOR_START..player.inventory.slots.len() {
            let Some(lost) = view.tick_stack(&player.inventory.slots[slot], &mut changes.requested)
            else {
                continue;
            };
            if let Some((_, bytes)) = player.inventory.slots[slot]
                .added
                .iter_mut()
                .find(|(kind, _)| *kind == LODESTONE_TRACKER)
            {
                *bytes = lost;
            }
            inventory::send_slot(player, &mut region.links, slot);
        }
    }
    if !changes.changed.is_empty() || !changes.requested.is_empty() {
        port.submit(region, GlobalEffect::Lodestones(changes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_lodestone_change_supersedes_an_unloaded_poi_read() {
        let mut cache = Cache::default();
        let dim = DimId::Nether;
        let pos = BlockPos::new(0, 16, 0);
        cache.apply(
            dim,
            Changes {
                changed: BTreeMap::new(),
                requested: BTreeSet::from([pos]),
            },
        );
        assert_eq!(cache.facts[dim].get(&pos), Some(&None));
        let (reply, pending) = mpsc::channel();
        cache.waiting.remove(&(dim, pos));
        cache.reading.insert((dim, pos), pending);
        cache.apply(
            dim,
            Changes {
                changed: BTreeMap::from([(pos, false)]),
                requested: BTreeSet::from([pos]),
            },
        );
        assert!(reply.send(Ok(true)).is_err());
        assert!(cache.waiting.is_empty());
        assert_eq!(cache.facts[dim].get(&pos), Some(&Some(false)));
        assert!(!cache.facts[DimId::Overworld].contains_key(&pos));
    }
}
