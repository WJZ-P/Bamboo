//! 固定同步点上的属性和实体引用。 / Attributes and entity references at fixed sync points.

use super::*;
use mc_bamboo_blocks::entity::mob::{MobType, effects::EffectInstance, leash, living};
use mc_bamboo_data::{packets::play::clientbound, registries::mob_effect};
use mc_bamboo_protocol::codec::Reader;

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
