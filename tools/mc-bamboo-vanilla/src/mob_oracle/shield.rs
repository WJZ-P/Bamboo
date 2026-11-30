//! 盾牌 / 图腾场景在 Bamboo 一侧的起始状态和逐刻状态，和 Java 的 `ShieldScenes`
//! 一一对应：0 号玩家副手的盾或图腾、开场举盾、0 号生物主手的物品，每刻比玩家的
//! 血量 / 吸收 / 随机源 / 用物品状态 / 两只手 / 盾牌冷却 / 速度 / 效果，以及每只生物的
//! 吸收 / 主手 / 效果。
//!
//! The Bamboo side of the shield / totem scenes, mirroring Java's `ShieldScenes`.

use mc_bamboo_blocks::entity::mob::Mob;
use mc_bamboo_game::ReplayPlayers;
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

/// `ShieldScenes.setupMob`：0 号生物主手的物品。
///
/// `ShieldScenes.setupMob`: mob 0's main-hand item.
pub(super) fn setup_mob(setup: Option<[i32; 3]>, index: usize, mob: &mut Mob) {
    let Some([_, _, hand]) = setup else {
        return;
    };
    if index == 0 && hand != 0 {
        mob.equipment
            .set(EquipmentSlot::MainHand, ItemStack::new(hand, 1));
    }
}

/// `ShieldScenes.setupPlayer`：副手的物品，`raise >= 0` 时开场就举起来并拨到已举 `raise` 刻。
///
/// `ShieldScenes.setupPlayer`: the off-hand item; with `raise >= 0` it is raised at the
/// start and set to `raise` ticks held.
pub(super) fn setup_player(setup: Option<[i32; 3]>, game: &mut ReplayPlayers, player: i32) {
    let Some([off, raise, _]) = setup else {
        return;
    };
    if off == 0 {
        return;
    }
    game.set_off_hand(player, off);
    if raise >= 0 {
        game.raise_off_hand(player, raise);
    }
}

/// `ShieldScenes.tickPlayer` 加 `startLate`：每刻推进用物品倒计时和物品冷却；
/// `raise < -1` 时第 `-raise` 刻才举盾。
///
/// `ShieldScenes.tickPlayer` plus `startLate`: advance the use countdown and the item
/// cooldowns each tick; with `raise < -1` the shield goes up at tick `-raise`.
pub(super) fn tick_player(
    setup: Option<[i32; 3]>,
    game: &mut ReplayPlayers,
    player: i32,
    tick: usize,
) {
    let Some([_, raise, _]) = setup else {
        return;
    };
    game.shield_tick();
    if raise < -1 && i64::try_from(tick).ok() == Some(-i64::from(raise)) {
        game.raise_off_hand(player, 0);
    }
}

/// 一只生物的盾牌场景状态：吸收位、主手物品和数量、效果。
///
/// A mob's shield-scene state: absorption bits, main-hand item and count, effects.
pub(super) fn mob_state(mob: &Mob) -> Vec<i64> {
    let held = mob.equipment.get(EquipmentSlot::MainHand);
    let mut out = vec![
        i64::from(mob.absorption.to_bits() as i32),
        if held.is_empty() {
            0
        } else {
            i64::from(held.item)
        },
        if held.is_empty() {
            0
        } else {
            i64::from(held.count)
        },
    ];
    for effect in mob.effects.entries() {
        out.extend([
            i64::from(effect.effect),
            i64::from(effect.duration),
            i64::from(effect.amplifier),
        ]);
    }
    out
}
