//! 合并时分别采集实体阶段和紧随其后的跟踪同步发给同一观察者的全部包。
//! Capture the entity phase and the following tracking pass separately for one viewer.

use std::sync::{Arc, Mutex};

use mc_bamboo_blocks::entity::{Entity, EntityKind, EntityStore, FIRST_ENTITY_ID};
use mc_bamboo_data::items;
use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};

use super::*;
use crate::{inbound::PlayerSink, interaction, outgoing::Outgoing};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl PlayerSink for Capture {
    fn send(&mut self, frames: Outgoing) -> bool {
        self.0.lock().unwrap().extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {}
}

impl Capture {
    fn take(&self, region: &mut Region) -> Vec<Vec<u8>> {
        use mc_bamboo_protocol::frame::{MAX_FRAME_LEN, find_frame};
        region.links.flush();
        let bytes = std::mem::take(&mut *self.0.lock().unwrap());
        let mut rest = bytes.as_slice();
        let mut packets = Vec::new();
        while !rest.is_empty() {
            let frame = find_frame(rest, MAX_FRAME_LEN).unwrap().unwrap();
            let end = frame.header_len + frame.payload_len;
            packets.push(rest[frame.header_len..end].to_vec());
            rest = &rest[end..];
        }
        packets
    }
}

fn scene() -> (Region, Capture) {
    let mut region = Region::new(2, 20, false);
    region.entities = EntityStore::with_next_id(FIRST_ENTITY_ID);
    let id = PlayerId(1);
    let capture = Capture::default();
    region.links.add(id, Box::new(capture.clone()));
    region.insert_player(Player::new(
        id,
        Uuid::from_u128(1),
        "Viewer".into(),
        GameMode::Creative,
        ClientInformation::default(),
        Vec3::new(14.5, -60.0, 0.5),
    ));
    region.set_player_view_for_test(id, ChunkPos::new(0, 0), 2);
    (region, capture)
}

/// 这一刻直接发出的包、下一次同步包和两堆剩余数量，-1 表示已离表。
/// Direct packets, next sync packets and remaining counts, with -1 for an absent row.
#[derive(Debug)]
pub struct MergeStep {
    /// 实体阶段发出的包。 / Packets from the entity phase.
    pub immediate: Vec<Vec<u8>>,
    /// 随后跟踪同步的包。 / Packets from the subsequent tracking pass.
    pub sync: Vec<Vec<u8>>,
    /// 按编号升序的数量。 / Counts in ascending id order.
    pub counts: [i32; 2],
}

/// 第 2 刻由大编号实体发起合并。经验球的编号差必须是 40 的倍数。
/// The higher id merges on tick two. Orb ids must differ by a multiple of 40.
pub fn replay(orb: bool, threads: usize) -> Vec<MergeStep> {
    let (mut region, capture) = scene();
    let ids = [1, 2].map(|count| {
        let at = Vec3::new(2.5, -60.0, 0.5);
        let mut entity = if orb {
            if count == 2 {
                region.entities.ids_handle().allocate_many(39);
            }
            Entity::experience_orb(at, 7)
        } else {
            Entity::ground_item(at, ItemStack::new(items::GRAVEL, count))
        };
        entity.on_ground = true;
        entity.tick_count = match (orb, count) {
            (true, 1) => 1,
            (true, _) => 19,
            (false, 1) => 0,
            (false, _) => 38,
        };
        region.entities.spawn_row(entity.split())
    });
    sync(&mut region);
    capture.take(&mut region);
    let mut steps = Vec::new();
    for _ in 0..4 {
        interaction::run_entity_ticks(threads, &mut region, None);
        let immediate = capture.take(&mut region);
        let counts = ids.map(|id| match region.entities.get(id).map(|e| e.kind) {
            Some(EntityKind::ExperienceOrb(orb)) => orb.count,
            Some(EntityKind::Item(item)) => item.stack.count,
            _ => -1,
        });
        sync(&mut region);
        steps.push(MergeStep {
            immediate,
            sync: capture.take(&mut region),
            counts,
        });
    }
    if threads != 0 {
        interaction::release_local_entity_pool();
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_removes_an_already_ticked_item_before_sync_in_both_drivers() {
        for threads in [0, 2] {
            let steps = replay(false, threads);
            assert_eq!(steps[0].counts, [1, 2]);
            assert_eq!(steps[1].counts, [-1, 3]);
            assert_eq!(
                steps[1].immediate,
                [packet_body(&RemoveEntities {
                    entity_ids: &[FIRST_ENTITY_ID],
                })],
                "threads={threads}"
            );
            assert_eq!(
                steps[1].sync,
                [
                    packet_body(&SetEntityMotion {
                        entity_id: FIRST_ENTITY_ID + 1,
                        movement: Vec3::new(0.0, -0.04, 0.0),
                    }),
                    packet_body(&SetEntityData {
                        entity_id: FIRST_ENTITY_ID + 1,
                        items: &[EntityData::Item(ItemStack::new(items::GRAVEL, 3))],
                    })
                ]
            );
            for step in &steps[2..] {
                assert!(step.immediate.is_empty() && step.sync.is_empty());
            }
        }
    }

    #[test]
    fn pickup_ends_each_pairing_after_its_take_before_the_next_pickup() {
        let (mut region, capture) = scene();
        let at = Vec3::new(2.5, -60.0, 0.5);
        region.insert_player(Player::new(
            PlayerId(2),
            Uuid::from_u128(2),
            "Picker".into(),
            GameMode::Survival,
            ClientInformation::default(),
            at,
        ));
        let item = region
            .entities
            .spawn_row(Entity::ground_item(at, ItemStack::new(items::GRAVEL, 3)).split());
        let orb = region
            .entities
            .spawn_row(Entity::experience_orb(at, 1).split());
        sync(&mut region);
        capture.take(&mut region);
        crate::drops::pickup_before_entities(&mut region);
        assert_eq!(
            capture.take(&mut region),
            [
                packet_body(&TakeItemEntity {
                    item_id: item,
                    player_id: 2,
                    amount: 3
                }),
                packet_body(&RemoveEntities {
                    entity_ids: &[item]
                }),
                packet_body(&TakeItemEntity {
                    item_id: orb,
                    player_id: 2,
                    amount: 1
                }),
                packet_body(&RemoveEntities { entity_ids: &[orb] }),
            ]
        );
        sync(&mut region);
        assert!(capture.take(&mut region).is_empty());
    }

    #[test]
    fn mob_pickup_broadcasts_take_before_removal_in_both_drivers() {
        use mc_bamboo_blocks::entity::mob::MobType;
        for threads in [0, 2] {
            let (mut region, capture) = scene();
            let at = Vec3::new(2.5, -60.0, 0.5);
            let item = region
                .entities
                .spawn_row(Entity::ground_item(at, ItemStack::new(items::IRON_INGOT, 3)).split());
            let taker = region
                .entities
                .spawn_row(Entity::by_mob_type(MobType::Dolphin, at).split());
            sync(&mut region);
            capture.take(&mut region);
            interaction::run_entity_ticks(threads, &mut region, None);
            assert_eq!(
                capture.take(&mut region),
                [
                    packet_body(&TakeItemEntity {
                        item_id: item,
                        player_id: taker,
                        amount: 3,
                    }),
                    packet_body(&RemoveEntities {
                        entity_ids: &[item]
                    }),
                ],
                "threads={threads}"
            );
            assert!(region.entities.get(item).is_none());
            if threads != 0 {
                interaction::release_local_entity_pool();
            }
        }
    }

    #[test]
    fn a_discard_before_pairing_leaves_no_tracking_entry() {
        let (mut region, capture) = scene();
        let id = region
            .entities
            .spawn(Entity::experience_orb(Vec3::new(2.5, -60.0, 0.5), 1));
        region.entities.with_mut(id, Entity::discard);
        sync(&mut region);
        assert!(!region.entity_tracking.tracked.contains_key(&id));
        assert!(capture.take(&mut region).is_empty());
    }

    #[test]
    fn discard_preserves_preceding_events_and_departure_order() {
        use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource, MobEvent};
        use mc_bamboo_protocol::packet::play::EntityEvent;
        let (mut region, capture) = scene();
        let at = Vec3::new(2.5, -60.0, 0.5);
        let orb = region
            .entities
            .spawn_row(Entity::experience_orb(at, 1).split());
        let victim = region.entities.spawn_row(Entity::cow(at).split());
        sync(&mut region);
        capture.take(&mut region);
        let effects = {
            let (mut level, ticks) = region.entity_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.with_listed_entity_mut(victim, &mut |entity| {
                entity.kind.mob_mut().unwrap().events.push(MobEvent::Death);
                entity.discard();
            });
            assert!(world.hurt_mob(orb, DamageSource::environment(DamageKind::Generic), 10.0));
            assert!(world.entity(orb).is_none());
            world.into_effects()
        };
        interaction::send_effects(&mut region, None, &effects);
        assert_eq!(
            capture.take(&mut region),
            [
                packet_body(&EntityEvent {
                    entity_id: victim,
                    event: 3
                }),
                packet_body(&RemoveEntities {
                    entity_ids: &[victim]
                }),
                packet_body(&RemoveEntities { entity_ids: &[orb] }),
            ]
        );
        sync(&mut region);
        assert!(capture.take(&mut region).is_empty());
    }
}
