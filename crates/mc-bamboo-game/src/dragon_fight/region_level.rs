//! 岛上的 [`FightLevel`]：龙战在持有它的岛上读写这个岛的区块、玩家和实体。
//!
//! 改方块（出口门、折跃门、龙蛋）每次开一个方块层的 `World`，效果当场交给
//! `interaction::send_effects`，和玩家放方块走同一条路（邻居更新、广播、掉落）。龙战调用很少
//! （扫描、龙死、中止重生），每格开一次不用省；重生龙重放柱子一次几万格，走批量的
//! `remove_blocks` / `set_blocks`，一根柱子只开一个 `World`。
//!
//! 龙战这时不在岛上（`with_fight` 取出来了），方块层报来的龙战效果（水晶被毁、龙的
//! `updateDragon`）先攒在 `deferred` 里，龙战放回去以后再交给它。
//!
//! The island's [`FightLevel`]: the fight reads and writes the island's
//! chunks, players and entities. Block writes open a block-layer `World`
//! each and hand the effects to `interaction::send_effects`.

use mc_bamboo_blocks::{
    BlockState, Effect, World,
    entity::{EntityKind, KindPublic},
};
use mc_bamboo_core::{Aabb, BlockPos, ChunkPos, Vec3};
use mc_bamboo_data::registries::{block_entity_type, entity_type};
use mc_bamboo_world::chunk::HeightmapKind;

use super::FightLevel;
use crate::{inbound::PlayerId, interaction, region::Region};

/// 一个岛借给龙战的世界。
///
/// An island lent to the dragon fight.
pub(crate) struct RegionFightLevel<'a> {
    pub(crate) region: &'a mut Region,
    /// 龙战不在岛上时报来的龙战效果，放回去以后再处理。
    ///
    /// Fight effects raised while the fight is out, handled once it is back.
    pub(crate) deferred: Vec<Effect>,
}

impl<'a> RegionFightLevel<'a> {
    pub(crate) const fn new(region: &'a mut Region) -> Self {
        Self {
            region,
            deferred: Vec::new(),
        }
    }

    /// 攒下的龙战效果。 / The queued fight effects.
    pub(crate) fn into_deferred(self) -> Vec<Effect> {
        self.deferred
    }
}

impl RegionFightLevel<'_> {
    /// 在这个岛的方块层上做一件事，效果交给游戏层；龙战效果先攒着。
    fn with_world(&mut self, f: impl FnOnce(&mut World<'_>)) {
        let mut effects = {
            let (mut level, ticks) = self.region.block_level();
            let mut world = World::new(&mut level, ticks);
            f(&mut world);
            world.into_effects()
        };
        let mut index = 0;
        while index < effects.len() {
            if matches!(
                effects[index],
                Effect::EndCrystalDestroyed { .. }
                    | Effect::EnderDragonKilled { .. }
                    | Effect::EnderDragonUpdated { .. }
                    | Effect::DragonRespawnTry
            ) {
                self.deferred.push(effects.remove(index));
            } else {
                index += 1;
            }
        }
        interaction::send_effects(self.region, None, &effects);
    }

    /// 活着的、UUID 是这个的末影水晶的编号和位置。
    fn crystal(&self, uuid: [u8; 16]) -> Option<(i32, Vec3)> {
        self.region
            .entities
            .iter_public()
            .find_map(|public| match &public.kind {
                KindPublic::EndCrystal(crystal) if !public.removed && crystal.uuid == uuid => {
                    Some((public.uid, public.position))
                }
                _ => None,
            })
    }

    /// UUID 是 `uuid` 的末影龙的实体编号。
    fn dragon_uid(&self, uuid: [u8; 16]) -> Option<i32> {
        self.region
            .entities
            .iter_public()
            .find_map(|public| match &public.kind {
                KindPublic::Mob(mob)
                    if !public.removed
                        && public.kind.entity_type() == entity_type::ENDER_DRAGON
                        && mob.uuid == uuid =>
                {
                    Some(public.uid)
                }
                _ => None,
            })
    }
}

impl FightLevel for RegionFightLevel<'_> {
    fn min_y(&self) -> i32 {
        self.region.facts.min_y
    }

    fn block_state(&self, pos: BlockPos) -> Option<BlockState> {
        if pos.y < self.region.facts.min_y
            || pos.y >= self.region.facts.min_y + self.region.facts.height
        {
            // 世界外是 `void_air`，官方 `BlockInWorld` 照样读得到。
            return self
                .region
                .chunks
                .is_loaded(pos.chunk())
                .then_some(BlockState(mc_bamboo_data::blocks::VOID_AIR));
        }
        self.region.chunks.block(pos).map(BlockState)
    }

    fn heightmap_y(&self, kind: HeightmapKind, x: i32, z: i32) -> i32 {
        self.region
            .chunks
            .column_height(kind, x, z)
            .unwrap_or(self.region.facts.min_y)
    }

    fn end_portal_block_entities(&self, chunk: ChunkPos) -> Vec<BlockPos> {
        if !self.region.chunks.is_loaded(chunk) {
            return Vec::new();
        }
        self.region
            .chunks
            .chunk(chunk)
            .block_entities()
            .filter(|entity| {
                entity.kind == block_entity_type::END_PORTAL
                    || entity.kind == block_entity_type::END_GATEWAY
            })
            .map(|entity| {
                BlockPos::new(
                    chunk.x * 16 + entity.x as i32,
                    entity.y,
                    chunk.z * 16 + entity.z as i32,
                )
            })
            .collect()
    }

    fn chunk_block_ticking(&self, chunk: ChunkPos) -> bool {
        if !self.region.chunks.is_loaded(chunk) {
            return false;
        }
        self.region.tick_levels.has_block_ticking_status(chunk)
    }

    fn entities_loaded(&self, chunk: ChunkPos) -> bool {
        self.region.chunks.is_loaded(chunk)
    }

    fn scan_area_ready(&self) -> bool {
        (-super::ARENA_SIZE_CHUNKS..=super::ARENA_SIZE_CHUNKS).all(|x| {
            (-super::ARENA_SIZE_CHUNKS..=super::ARENA_SIZE_CHUNKS)
                .all(|z| self.region.chunks.is_loaded(ChunkPos::new(x, z)))
        })
    }

    fn players(&self) -> Vec<(PlayerId, Vec3, bool)> {
        self.region
            .players
            .values()
            .map(|player| (player.id, player.position(), player.health.health > 0.0))
            .collect()
    }

    fn crystals_in(&self, area: Aabb) -> i32 {
        self.region
            .entities
            .iter_public()
            .filter(|public| {
                !public.removed
                    && matches!(public.kind, KindPublic::EndCrystal(_))
                    && public.bounding_box().intersects(area)
            })
            .count() as i32
    }

    fn reset_crystals_in(&mut self, area: Aabb) {
        let uids: Vec<i32> = self
            .region
            .entities
            .iter_public()
            .filter(|public| {
                !public.removed
                    && matches!(public.kind, KindPublic::EndCrystal(_))
                    && public.bounding_box().intersects(area)
            })
            .map(|public| public.uid)
            .collect();
        for uid in uids {
            self.region.entities.with_mut(uid, |entity| {
                if let EntityKind::EndCrystal(crystal) = &mut entity.kind {
                    crystal.invulnerable = false;
                    crystal.beam_target = None;
                }
            });
        }
    }

    fn crystals_at(&self, area: Aabb) -> Vec<[u8; 16]> {
        self.region
            .entities
            .iter_public()
            .filter_map(|public| match &public.kind {
                KindPublic::EndCrystal(crystal)
                    if !public.removed && public.bounding_box().intersects(area) =>
                {
                    Some(crystal.uuid)
                }
                _ => None,
            })
            .collect()
    }

    fn crystal_position(&self, uuid: [u8; 16]) -> Option<Vec3> {
        self.crystal(uuid).map(|(_, position)| position)
    }

    fn set_crystal_beam(&mut self, uuid: [u8; 16], target: Option<BlockPos>) {
        let Some((uid, _)) = self.crystal(uuid) else {
            return;
        };
        self.region.entities.with_mut(uid, |entity| {
            if let EntityKind::EndCrystal(crystal) = &mut entity.kind {
                crystal.beam_target = target;
            }
        });
    }

    fn explode_crystal(&mut self, uuid: [u8; 16], position: Vec3) {
        // 被前一颗的爆炸打掉的水晶还在表里（只是标了移除）时照样用它的编号当伤害的直接来源。
        // A crystal killed by the previous blast may still be listed; its id
        // stays the damage's direct source.
        let source = self
            .region
            .entities
            .iter_public()
            .find_map(|public| match &public.kind {
                KindPublic::EndCrystal(crystal) if crystal.uuid == uuid => Some(public.uid),
                _ => None,
            });
        self.with_world(|world| world.explode_respawn_crystal(source, position));
    }

    fn discard_crystal(&mut self, uuid: [u8; 16]) {
        if let Some((uid, _)) = self.crystal(uuid) {
            self.with_world(|world| world.remove_entity(uid));
        }
    }

    fn explode_pillar(&mut self, center: Vec3) {
        self.with_world(|world| world.explode_respawn_pillar(center));
    }

    fn remove_blocks(&mut self, positions: &[BlockPos]) {
        self.with_world(|world| {
            for &pos in positions {
                world.remove_block(pos);
            }
        });
    }

    fn set_blocks(&mut self, writes: &[(BlockPos, BlockState)]) {
        self.with_world(|world| {
            for &(pos, state) in writes {
                world.set_block_and_update(pos, state);
            }
        });
    }

    fn spawn_spike_crystal(&mut self, position: Vec3, beam: Option<BlockPos>, invulnerable: bool) {
        self.with_world(|world| {
            mc_bamboo_blocks::entity::end_crystal::spawn_spike_crystal(
                world,
                position,
                beam,
                invulnerable,
            );
        });
    }

    fn summoned_dragon(&mut self, player: PlayerId) {
        crate::advancement_triggers::record(
            self.region,
            player,
            "minecraft:summoned_entity",
            serde_json::json!({"entity": {"type": "minecraft:ender_dragon"}}),
        );
    }

    fn dragons(&self) -> Vec<[u8; 16]> {
        self.region
            .entities
            .iter_public()
            .filter_map(|public| match &public.kind {
                KindPublic::Mob(mob)
                    if !public.removed
                        && public.kind.entity_type() == entity_type::ENDER_DRAGON =>
                {
                    Some(mob.uuid)
                }
                _ => None,
            })
            .collect()
    }

    fn discard_dragon(&mut self, uuid: [u8; 16]) {
        if let Some(uid) = self.dragon_uid(uuid) {
            self.with_world(|world| world.remove_entity(uid));
        }
    }

    fn create_dragon(
        &mut self,
        position: Vec3,
        yaw: f32,
        origin: BlockPos,
        fight: mc_bamboo_blocks::entity::mob::ender_dragon::FightView,
    ) -> Option<[u8; 16]> {
        let mut uuid = None;
        self.with_world(|world| {
            uuid = mc_bamboo_blocks::entity::mob::ender_dragon::spawn_for_fight(
                world, position, yaw, origin, fight,
            );
        });
        uuid
    }

    fn random_float(&mut self) -> f32 {
        self.region.random.source().next_float()
    }

    fn dragon_crystal_destroyed(
        &mut self,
        dragon: [u8; 16],
        crystal: &crate::dragon_fight::CrystalDeath,
    ) {
        let Some(uid) = self.dragon_uid(dragon) else {
            return;
        };
        self.with_world(|world| {
            mc_bamboo_blocks::entity::mob::ender_dragon::on_crystal_destroyed(
                world,
                uid,
                crystal.uid,
                crystal.pos,
                crystal.position,
                crystal.attacker,
            );
        });
    }

    fn set_dragon_ticket(&mut self, _add: bool) {
        // 票由主控照 `DragonFight::ticket` 挂和撤（`world/dragon_fight.rs`）。
        // The master places and removes the ticket from `DragonFight::ticket`.
    }

    fn set_block_and_update(&mut self, pos: BlockPos, state: BlockState) {
        self.with_world(|world| {
            world.set_block_and_update(pos, state);
        });
    }

    fn destroy_block(&mut self, pos: BlockPos) {
        self.with_world(|world| {
            world.destroy_block(pos, true, mc_bamboo_blocks::world::UPDATE_LIMIT);
        });
    }

    fn level_event(&mut self, event: i32, pos: BlockPos, data: i32) {
        self.with_world(|world| world.level_event(event, pos, data));
    }

    fn send(&mut self, player: PlayerId, frame: &[u8]) {
        self.region.links.send_frames(player, frame);
    }
}
