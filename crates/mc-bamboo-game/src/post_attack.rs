//! 游戏层的命中后附魔效果：延后落地的打玩家伤害在效果阶段补跑
//! `EnchantmentHelper.doPostAttackEffects`，以及荆棘一类伤害落到取不到随机源的玩家攻击者
//! 身上时在这里取数再打。解释器本身在 [`mc_bamboo_blocks::entity::post_attack`]。
//!
//! Post-attack enchantment effects in the game layer: a hit on a player deferred to the
//! effect phase runs `EnchantmentHelper.doPostAttackEffects` here once it lands, and a
//! Thorns-like damage on a player attacker whose random could not be reached draws and lands
//! here. The interpreter itself lives in [`mc_bamboo_blocks::entity::post_attack`].

use mc_bamboo_blocks::{
    World,
    entity::{
        mob::DamageSource,
        post_attack::{self, Victim},
    },
};

use crate::{inbound::PlayerId, region::Region};

/// 延后落地、而且打中了的攻击：被打玩家装备上的被打者一侧效果，再是攻击者（表里的生物、
/// 直接伤害）武器上的攻击者一侧效果。官方在 `hurtServer` 返回真之后当场跑这一步；这里在
/// 同一刻的效果阶段、伤害落地之后紧接着跑。
///
/// A deferred attack that landed: the victim-side effects on the hit player's equipment, then
/// the attacker-side effects of the attacker's weapon (a table mob, direct damage). Vanilla
/// runs this right after `hurtServer` returns true; here it runs in the same tick's effect
/// phase, right after the damage lands.
pub(crate) fn after_deferred_player_hit(
    region: &mut Region,
    target: PlayerId,
    source: &DamageSource,
) {
    let effects = {
        let (mut level, ticks) = region.entity_level();
        let mut world = World::new(&mut level, ticks);
        post_attack::after_world_hit(&mut world, None, Victim::Player(target.0), source);
        // 火焰附加、节肢杀手要 `is_direct`：造成者就是直接实体（近战）。
        // Fire Aspect and Bane of Arthropods need `is_direct`: the cause is the direct entity.
        if let Some(attacker) = source.attacker
            && source.direct == Some(attacker)
        {
            post_attack::table_weapon_effects(&mut world, attacker, Victim::Player(target.0));
        }
        world.drain_effects()
    };
    if !effects.is_empty() {
        crate::interaction::send_effects(region, None, &effects);
    }
}

/// [`mc_bamboo_blocks::Effect::HurtPlayerBetween`]：从玩家自己的随机源取
/// `Mth.randomBetween(min, max)`，再按生物打人落地。
///
/// [`mc_bamboo_blocks::Effect::HurtPlayerBetween`]: draw `Mth.randomBetween(min, max)` from
/// the player's own random, then land it like a mob hit.
pub(crate) fn hurt_player_between(
    region: &mut Region,
    target: PlayerId,
    source: DamageSource,
    min: f32,
    max: f32,
) {
    let Some(player) = region.players.get_mut(&target) else {
        return;
    };
    let amount = post_attack::random_between(player.random.next_float(), min, max);
    crate::player_hurt::land_mob_hit(region, target, source, amount);
}
