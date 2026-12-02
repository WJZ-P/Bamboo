use mc_bamboo_core::{BlockPos, Hand};
use mc_bamboo_data::{registries::data_component_type::LODESTONE_TRACKER, sounds};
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
            crate::advancement_triggers::inventory_changed(region, id);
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
