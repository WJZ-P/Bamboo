//! 命令槽的装备写入。Equipment changes through command slot access.

use crate::{command::select::Target, interaction, region::Region};
use mc_bamboo_blocks::{
    World,
    entity::{JavaRandom, mob::MobType},
    game_event::{GameEvent, dispatch::EventContext},
};
use mc_bamboo_core::Vec3;
use mc_bamboo_data::{registries::data_component_type as components, sounds};
use mc_bamboo_protocol::{
    components::{ComponentValue, cursor::Holder, defaults},
    item::ItemStack,
    packet::play::{EquipmentSlot, GameMode, Sound},
};

use super::slots::{can_use_slot, equipment_accepts};

struct Wearer {
    position: Vec3,
    context: EventContext,
    kind: Option<MobType>,
    underwater: bool,
    silent: bool,
}

struct Change {
    wearer: Wearer,
    event: Option<GameEvent>,
    sound: Option<(Sound, Option<f32>)>,
}

impl Wearer {
    fn change(
        self,
        slot: EquipmentSlot,
        old: &ItemStack,
        new: &ItemStack,
        random: &mut JavaRandom,
    ) -> Option<Change> {
        if old.is_same_item_same_components(new) {
            return None;
        }
        let patch = new.patch();
        let equip = match defaults::resolve(new.item, &patch, components::EQUIPPABLE) {
            Some(ComponentValue::Equippable(equip)) if !new.is_empty() => Some(equip),
            _ => None,
        };
        let sound = equip
            .filter(|e| super::slots::wire_slot_of_registry(e.slot) == slot && !self.silent)
            .map(|e| {
                let saddle = (slot == EquipmentSlot::Saddle)
                    .then(|| match self.kind? {
                        MobType::Pig => Some("minecraft:entity.pig.saddle"),
                        MobType::Strider => Some("minecraft:entity.strider.saddle"),
                        MobType::Camel => Some("minecraft:entity.camel.saddle"),
                        MobType::CamelHusk => Some("minecraft:entity.camel_husk.saddle"),
                        MobType::Nautilus | MobType::ZombieNautilus => {
                            Some(mc_bamboo_blocks::entity::mob::nautilus::saddle_equip_sound(
                                self.underwater,
                            ))
                        }
                        kind if kind.is_equine() => Some("minecraft:entity.horse.saddle"),
                        _ => None,
                    })
                    .flatten();
                let (id, inline, range) = match (saddle, &e.equip_sound) {
                    (Some(name), _) => (i32::from(sounds::sound_event(name)), None, None),
                    (None, Holder::Id(id)) => (*id, None, None),
                    (None, Holder::Inline(sound)) => {
                        (0, Some(sound.location.clone()), sound.fixed_range)
                    }
                };
                let source = match self.kind {
                    None => sounds::PLAYERS,
                    Some(kind) if kind.sound_is_hostile() => sounds::HOSTILE,
                    _ => sounds::NEUTRAL,
                };
                (
                    Sound {
                        sound: id,
                        inline,
                        source,
                        x: self.position.x,
                        y: self.position.y,
                        z: self.position.z,
                        volume: 1.0,
                        pitch: 1.0,
                        seed: random.next_long(),
                    },
                    range,
                )
            });
        let emit = self.kind.is_some()
            || matches!(
                slot,
                EquipmentSlot::Feet
                    | EquipmentSlot::Legs
                    | EquipmentSlot::Chest
                    | EquipmentSlot::Head
            );
        let event = emit.then_some(if equip.is_some() {
            GameEvent::Equip
        } else {
            GameEvent::Unequip
        });
        Some(Change {
            wearer: self,
            event,
            sound,
        })
    }
}

fn emit(region: &mut Region, change: Option<Change>) {
    let Some(change) = change else {
        return;
    };
    if let Some((sound, range)) = change.sound {
        interaction::send_ranged_sound(&region.players, &mut region.links, None, &sound, range);
    }
    if let Some(event) = change.event {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        world.game_event(event, change.wearer.position, change.wearer.context);
        let effects = world.into_effects();
        interaction::send_effects(region, None, &effects);
    }
}

pub(super) fn set(
    region: &mut Region,
    target: Target,
    slot: EquipmentSlot,
    stack: ItemStack,
) -> bool {
    match target {
        Target::Player(id) => {
            let Some(player) = region.players.get_mut(&id) else {
                return false;
            };
            if !equipment_accepts(slot, &stack, |_| true) {
                return false;
            }
            let position = player.position();
            let spectator = player.absent();
            let Some(worn) = player.inventory.equipment_mut(slot) else {
                return false;
            };
            let old = std::mem::replace(worn, stack);
            let change = if player.entity_ticks > 0 && player.game_mode != GameMode::Spectator {
                Wearer {
                    position,
                    kind: None,
                    silent: false,
                    underwater: false,
                    context: EventContext {
                        source_entity: Some(id.0),
                        source_player: Some(id.0),
                        sneaking: player.sync.shift_key_down,
                        spectator,
                        ..Default::default()
                    },
                }
                .change(slot, &old, worn, &mut player.random)
            } else {
                None
            };
            let index = player.inventory.equipment_index(slot);
            emit(region, change);
            if let Some(index) = index
                && let Some(player) = region.players.get_mut(&id)
            {
                crate::menu::station::mark_inventory_slot(player, index);
                if !region.menus.contains_key(&id) {
                    crate::inventory::send_slot(player, &mut region.links, index);
                }
            }
            true
        }
        Target::World(uid) => {
            let result = region
                .entities
                .with_mut(uid, |entity| {
                    let mc_bamboo_blocks::entity::EntityKind::Mob(mob) = &mut entity.kind else {
                        return None;
                    };
                    if !equipment_accepts(slot, &stack, |s| can_use_slot(mob, s)) {
                        return None;
                    }
                    let change = if entity.first_tick {
                        None
                    } else {
                        Wearer {
                            position: entity.position,
                            context: EventContext {
                                source_entity: Some(uid),
                                ..Default::default()
                            },
                            kind: Some(mob.mob_type),
                            silent: mob.silent,
                            underwater: entity.in_water && mob.was_eye_in_water,
                        }
                        .change(
                            slot,
                            mob.equipment.get(slot),
                            &stack,
                            &mut entity.random,
                        )
                    };
                    mob.equipment.set(slot, stack);
                    Some(change)
                })
                .flatten();
            if let Some(change) = result {
                emit(region, change);
                // 父类的装备事件在先，相同物品覆写也要通知生物。
                // Base equipment events come first. Equal stacks still trigger the mob hook.
                let (mut level, ticks) = region.entity_level();
                World::new(&mut level, ticks)
                    .run_on_mob(uid, |me, mob, ctx| mob.on_item_slot_set(me, ctx));
                true
            } else {
                false
            }
        }
    }
}
