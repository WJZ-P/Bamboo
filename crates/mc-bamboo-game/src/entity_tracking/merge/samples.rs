//! 固定同步点上的属性和实体引用。 / Attributes and entity references at fixed sync points.

use super::*;
use mc_bamboo_blocks::entity::mob::{MobType, effects::EffectInstance, leash, living};
use mc_bamboo_data::{packets::play::clientbound, registries::mob_effect};
use mc_bamboo_protocol::codec::Reader;

pub(super) fn passenger_range(vehicle_visible: bool) -> Vec<Vec<Vec<u8>>> {
    use mc_bamboo_blocks::{World, entity::hooks::RideReason};
    use mc_bamboo_data::registries::entity_type;

    let (mut region, capture) = scene();
    let at = |visible| Vec3::new(if visible { 46.5 } else { 46.75 }, -60.0, 0.5);
    let mut boat = Entity::boat(entity_type::OAK_BOAT, at(vehicle_visible));
    let mut rider = Entity::ground_item(at(!vehicle_visible), ItemStack::new(items::GRAVEL, 1));
    boat.passengers.push(FIRST_ENTITY_ID + 1);
    rider.vehicle = Some(FIRST_ENTITY_ID);
    for (i, mut row) in [boat, rider].into_iter().enumerate() {
        let id = FIRST_ENTITY_ID + i as i32;
        row.set_uuid((id as u128).to_be_bytes());
        row.delta = Vec3::default();
        assert_eq!(region.entities.spawn_row(row.split()), id);
    }
    let rider = FIRST_ENTITY_ID + 1;
    let mut steps = Vec::new();
    for step in 1..=if vehicle_visible { 4 } else { 41 } {
        if matches!(step, 2 | 22) {
            crate::riding::entity_remove_vehicle(&mut region, rider, RideReason::Voluntary);
        } else if step == 3 {
            region.entities.with_mut(rider, |e| e.boarding_cooldown = 0);
            let (mut level, ticks) = region.block_level();
            assert!(World::new(&mut level, ticks).start_riding(rider, FIRST_ENTITY_ID));
        } else if step == 21 {
            region.entities.with_mut(rider, |e| {
                e.y_rot = 90.0;
                e.delta.y = -0.125;
                e.position.y = -59.0;
            });
        }
        sync(&mut region);
        steps.push(capture.take(&mut region));
    }
    steps
}

pub(super) fn attributes(name: &str) -> Vec<Vec<Vec<u8>>> {
    let (mut region, capture) = scene();
    let at = Vec3::new(2.5, -60.0, 0.5);
    let mut target = if name == "attributes_stand" {
        Entity::by_mob_type(MobType::ArmorStand, at)
    } else {
        let mut cow = Entity::cow(at);
        cow.with_mob(|_, mob| mob.no_ai = true);
        cow
    };
    target.y_rot = 0.0;
    let id = region.entities.spawn_row(target.split());
    let other = region
        .entities
        .spawn_row(Entity::ground_item(at, ItemStack::new(items::GRAVEL, 1)).split());
    sync(&mut region);
    capture.take(&mut region);
    if name == "attributes_leash" {
        let uuid = region.entities.public_at(other).unwrap().uuid;
        region.entities.with_mut(id, |e| {
            e.with_mob(|_, mob| {
                mob.leash = Some(leash::LeashData::new(
                    other,
                    leash::LeashDelayed::Entity(uuid),
                ));
            });
        });
    } else if name == "attributes_ridden" {
        let (mut level, ticks) = region.block_level();
        assert!(mc_bamboo_blocks::World::new(&mut level, ticks).start_riding(other, id));
    }
    let effects = name == "attributes_effect";
    let mut steps = Vec::new();
    for step in 1..=if effects { 27 } else { 6 } {
        if effects && matches!(step, 6 | 9 | 12 | 15 | 18 | 21 | 24) {
            region.entities.with_mut(id, |e| {
                e.with_mob(|_, mob| {
                    if step == 24 {
                        living::add_effect(
                            mob,
                            EffectInstance::new(mob_effect::WATER_BREATHING, 60),
                        );
                    } else if step != 15 {
                        let duration = if matches!(step, 6 | 18 | 21) {
                            100
                        } else {
                            200
                        };
                        living::add_effect(
                            mob,
                            EffectInstance::with_amplifier(
                                mob_effect::SPEED,
                                duration,
                                i32::from(step == 12),
                            ),
                        );
                    }
                    if matches!(step, 15 | 18) {
                        living::remove_effect(mob, mob_effect::SPEED);
                    }
                });
            });
        }
        interaction::run_entity_ticks(0, &mut region, None);
        sync(&mut region);
        let mut packets = capture.take(&mut region);
        if step == 5 && name == "attributes_leash" {
            let snapshot = Snapshot::of(region.entities.public_at(id).unwrap());
            packets.extend(region.entity_tracking.tracked[&id].pairing_packets(&snapshot));
        }
        packets.retain(|bytes| {
            matches!(
                Reader::new(bytes).varint().unwrap(),
                clientbound::UPDATE_ATTRIBUTES
                    | clientbound::SET_ENTITY_LINK
                    | clientbound::SET_PASSENGERS
            )
        });
        steps.push(packets);
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_keeps_unseen_ids_and_only_vehicle_viewers_receive_changes() {
        let vehicle = FIRST_ENTITY_ID;
        let list = packet_body(&SetPassengers {
            vehicle,
            passengers: &[vehicle + 1],
        });
        let boat = passenger_range(true);
        let rider = passenger_range(false);
        assert_eq!(boat[0].len(), 6);
        assert_eq!(boat[0][2], list);
        assert_eq!(boat[0][4], list);
        assert_eq!(
            boat[1],
            [packet_body(&SetPassengers {
                vehicle,
                passengers: &[]
            })]
        );
        assert_eq!(boat[2], std::slice::from_ref(&list));
        assert!(boat[3].is_empty());
        assert_eq!(rider[0].len(), 6);
        assert_eq!(rider[0][3], list);
        assert!(rider[1..20].iter().all(Vec::is_empty));
        assert_eq!(
            rider[20],
            [packet_body(&MoveEntityRot {
                entity_id: vehicle + 1,
                yaw: 64,
                pitch: 0,
                on_ground: false,
            })]
        );
        assert!(rider[21..40].iter().all(Vec::is_empty));
        assert_eq!(rider[40].len(), 2);
        let ids: Vec<_> = rider[40]
            .iter()
            .map(|packet| Reader::new(packet).varint().unwrap())
            .collect();
        assert_eq!(
            ids,
            [
                clientbound::SET_ENTITY_MOTION,
                clientbound::ENTITY_POSITION_SYNC
            ]
        );
    }

    #[test]
    fn speed_refresh_and_transient_changes_are_dirty_even_at_the_same_value() {
        let steps = attributes("attributes_effect");
        let changed: Vec<_> = steps
            .iter()
            .enumerate()
            .filter_map(|(index, packets)| (!packets.is_empty()).then_some(index + 1))
            .collect();
        assert_eq!(changed, [3, 6, 9, 12, 15, 18, 21]);
        assert_eq!(steps[5], steps[8]);
        assert_eq!(steps[2], steps[17]);
        assert_ne!(steps[8], steps[11]);
        assert_eq!(steps[14], steps[17]);
    }
}
