//! 望远镜：`SpyglassItem.use` 放举起的声音、记 `ITEM_USED`，再 `ItemUtils.startUsingInstantly`
//! 进「正在使用」（`startUsingItem` 发 `ITEM_INTERACT_START`，别人靠使用标志看到举镜的姿势）。
//! 松手（`releaseUsing`）和 1200 刻用满（`finishUsingItem`）都放收起的声音，随后的
//! `stopUsingItem` 发 `ITEM_INTERACT_FINISH`；倒计时和停用在 [`crate::player_consume`]。
//!
//! The spyglass: `SpyglassItem.use` plays the raise sound, awards `ITEM_USED` and enters the
//! using state through `ItemUtils.startUsingInstantly` (`startUsingItem` emits
//! `ITEM_INTERACT_START`; the using flag is what shows others the scoping pose). Releasing
//! (`releaseUsing`) and running out the 1200 ticks (`finishUsingItem`) both play the stop
//! sound before `stopUsingItem` emits `ITEM_INTERACT_FINISH`; the countdown and the stop live
//! in [`crate::player_consume`].

use mc_bamboo_blocks::game_event::GameEvent;
use mc_bamboo_core::Hand;
use mc_bamboo_data::{items, sounds};
use mc_bamboo_protocol::packet::play::Sound;

use crate::{inbound::PlayerId, player_consume::UsingItem, region::Region};

/// `SpyglassItem.USE_DURATION`。
const USE_DURATION: i32 = 1200;

/// 右键望远镜。不是望远镜返回假，交给后面的物品；是望远镜就到此为止（`CONSUME`，不挥手）。
///
/// Right-click with a spyglass. Returns false for other items; a spyglass ends the chain
/// with `CONSUME`, which never swings.
pub(crate) fn start(region: &mut Region, id: PlayerId, hand: Hand) -> bool {
    let Some(player) = region.players.get(&id) else {
        return false;
    };
    let stack = player.inventory.held(hand).clone();
    if stack.item != items::SPYGLASS {
        return false;
    }
    play(region, id, "minecraft:item.spyglass.use");
    crate::item_use_stats::award(region, id, items::SPYGLASS);
    // `LivingEntity.startUsingItem`：已经在用别的东西时什么都不做。
    // `LivingEntity.startUsingItem` does nothing while another item is in use.
    let Some(player) = region.players.get_mut(&id) else {
        return true;
    };
    if player.use_item.is_some() || player.weapon_use.is_some() {
        return true;
    }
    player.use_item = Some(UsingItem {
        hand,
        item: stack.item,
        remaining: USE_DURATION,
        total: USE_DURATION,
        bundle: false,
        consume_particles: false,
    });
    player.sync.metadata_dirty = true;
    crate::player_consume::use_vibration(region, id, &stack, GameEvent::ItemInteractStart);
    true
}

/// `SpyglassItem.stopUsing`：收起的声音。
///
/// `SpyglassItem.stopUsing`: the stop sound.
pub(crate) fn stop_sound(region: &mut Region, id: PlayerId) {
    play(region, id, "minecraft:item.spyglass.stop_using");
}

/// `Player.playSound(sound, 1.0F, 1.0F)`：`level.playSound(player, x, y, z, sound, PLAYERS, 1, 1)`，
/// 本人不收（客户端自己放），种子取一次 `soundSeedGenerator.nextLong()`。
///
/// `Player.playSound(sound, 1.0F, 1.0F)`: `level.playSound(player, x, y, z, sound, PLAYERS,
/// 1, 1)`; the player is skipped (the client plays it itself) and the seed draws one
/// `soundSeedGenerator.nextLong()`.
fn play(region: &mut Region, id: PlayerId, name: &str) {
    let Some(at) = region.players.get(&id).map(crate::player::Player::position) else {
        return;
    };
    let seed = region.sound_seed_generator.source().next_long();
    let sound = Sound {
        sound: i32::from(sounds::sound_event(name)),
        inline: None,
        source: sounds::PLAYERS,
        x: at.x,
        y: at.y,
        z: at.z,
        volume: 1.0,
        pitch: 1.0,
        seed,
    };
    crate::interaction::send_sound(region, Some(id), &sound);
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::game_event::GameEvent;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::{
        item::ItemStack,
        packet::play::{ClientInformation, GameMode},
    };
    use uuid::Uuid;

    use super::*;
    use crate::player::Player;

    fn region_with_spyglass() -> (Region, PlayerId) {
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::default(),
        );
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] = ItemStack::new(items::SPYGLASS, 1);
        region.insert_player(player);
        let _ = crate::player_fishing::tests::take_use_vibrations();
        (region, id)
    }

    /// 这条线程上到现在为止的 `causeUseVibration` 调用。
    ///
    /// The `causeUseVibration` calls on this thread so far.
    fn events_of(_region: &mut Region) -> Vec<GameEvent> {
        crate::player_fishing::tests::take_use_vibrations()
            .into_iter()
            .map(|(event, _)| event)
            .collect()
    }

    /// 举起发 `ITEM_INTERACT_START`，松手发 `ITEM_INTERACT_FINISH`，望远镜一直在手里；
    /// 别的物品不归这里管。
    ///
    /// Raising emits `ITEM_INTERACT_START`, releasing `ITEM_INTERACT_FINISH`, and the
    /// spyglass stays in hand; other items are not handled here.
    #[test]
    fn raising_and_releasing_emit_the_use_vibrations() {
        let (mut region, id) = region_with_spyglass();
        assert!(start(&mut region, id, Hand::Main));
        assert_eq!(events_of(&mut region), vec![GameEvent::ItemInteractStart]);
        let using = region.players[&id].use_item.clone().unwrap();
        assert_eq!((using.remaining, using.total), (USE_DURATION, USE_DURATION));
        // 举着的时候再点一次只放声音，不重新开始。
        // A second click while scoping only plays the sound.
        crate::player_consume::tick(&mut region);
        assert!(start(&mut region, id, Hand::Main));
        assert_eq!(events_of(&mut region), vec![]);
        assert_eq!(
            region.players[&id].use_item.as_ref().unwrap().remaining,
            USE_DURATION - 1
        );
        crate::player_consume::release(&mut region, id);
        assert_eq!(events_of(&mut region), vec![GameEvent::ItemInteractFinish]);
        assert!(region.players[&id].use_item.is_none());
        let held = region.players[&id].inventory.held(Hand::Main);
        assert_eq!((held.item, held.count), (items::SPYGLASS, 1));

        let slot = region.players[&id].inventory.hand_slot(Hand::Main);
        region.players.get_mut(&id).unwrap().inventory.slots[slot] =
            ItemStack::new(items::STICK, 1);
        assert!(!start(&mut region, id, Hand::Main));
        assert_eq!(events_of(&mut region), vec![]);
    }

    /// 举满 `USE_DURATION` 刻自己放下（`finishUsingItem`），照样发 `ITEM_INTERACT_FINISH`，
    /// 望远镜不消耗。
    ///
    /// After `USE_DURATION` ticks the spyglass lowers itself (`finishUsingItem`), still with
    /// `ITEM_INTERACT_FINISH`, and is not consumed.
    #[test]
    fn the_spyglass_lowers_itself_after_the_use_duration() {
        let (mut region, id) = region_with_spyglass();
        assert!(start(&mut region, id, Hand::Main));
        assert_eq!(events_of(&mut region), vec![GameEvent::ItemInteractStart]);
        for _ in 0..USE_DURATION - 1 {
            crate::player_consume::tick(&mut region);
        }
        assert!(region.players[&id].use_item.is_some());
        assert_eq!(events_of(&mut region), vec![]);
        crate::player_consume::tick(&mut region);
        assert!(region.players[&id].use_item.is_none());
        assert_eq!(events_of(&mut region), vec![GameEvent::ItemInteractFinish]);
        let held = region.players[&id].inventory.held(Hand::Main);
        assert_eq!((held.item, held.count), (items::SPYGLASS, 1));
    }
}
