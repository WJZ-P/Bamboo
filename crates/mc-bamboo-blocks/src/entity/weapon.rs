//! 武器附魔的命中加成和命中后效果。 / Weapon enchantment damage and post-hit effects.
use super::{JavaRandom, mob::effects::EffectInstance};
use crate::World;
use crate::enchantment::attack::{PostAttackSite, Struck};
use mc_bamboo_data::enchantment::Target;
use mc_bamboo_protocol::item::ItemStack;

/// `EnchantmentHelper.modifyDamage`：附魔给近战加的伤害，按武器上附魔定义里的 `damage` 效果
/// （原版是锋利、亡灵杀手、节肢杀手、穿刺）在伤害上下文里求值。返回加在 `baseDamage` 上的总和，
/// 即 `getEnchantedDamage − baseDamage`。目标不是 `LivingEntity` 时（例如船）依然按目标实体类型
/// 过一遍条件，官方 `Player.attack` 不会因为目标不是生物而跳过 `magicBoost`。
///
/// `EnchantmentHelper.modifyDamage`: the damage enchantments add to a melee hit, from the `damage`
/// effects in the weapon's enchantment definitions (vanilla sharpness, smite, bane of arthropods
/// and impaling) evaluated in damage context. Returns the sum added to `baseDamage`. A non-living
/// target such as a boat still goes through the same target-type conditions: vanilla
/// `Player.attack` does not skip `magicBoost` for entities that are not `LivingEntity`.
pub fn damage_bonus(held: &ItemStack, entity_type: i32) -> f32 {
    crate::enchantment::attack::damage_bonus(
        held,
        &Struck::of_type(entity_type),
        crate::entity::mob::DamageKind::PlayerAttack,
    )
}

/// `EnchantmentHelper.doPostAttackEffectsWithItemSource` 的攻击者一半：武器上附魔定义里
/// `enchanted: attacker` 的 `post_attack`（原版是火焰附加点燃目标、节肢杀手给节肢目标挂缓慢 IV）。
///
/// The attacker half of `EnchantmentHelper.doPostAttackEffectsWithItemSource`: the
/// `enchanted: attacker` `post_attack` effects in the weapon's definitions (vanilla fire aspect
/// ignites the target and bane of arthropods slows arthropods).
pub fn post_attack_effects(
    world: &mut World<'_>,
    entity_id: i32,
    held: &ItemStack,
    entity_type: i32,
    is_player: bool,
) {
    let mut site = WorldSite {
        world,
        victim: entity_id,
        victim_is_player: is_player,
    };
    crate::enchantment::attack::attacker_post_attack(
        held,
        &Struck::of_type(entity_type),
        crate::entity::mob::DamageKind::PlayerAttack,
        &mut site,
    );
}

/// 近战命中后效果的落地点：被打的是实体表里的生物或玩家。攻击者自己受影响的效果（包里才有）
/// 还不落地。
///
/// The landing site of melee post-attack effects: the victim is a mob in the entity table or a
/// player. Effects that affect the attacker itself (only packs have them) do not land yet.
struct WorldSite<'w, 'a> {
    world: &'w mut World<'a>,
    victim: i32,
    victim_is_player: bool,
}

impl PostAttackSite for WorldSite<'_, '_> {
    fn level_random_float(&mut self) -> f32 {
        self.world.random().next_float()
    }

    fn affected_next_int(&mut self, affected: Target, bound: i32) -> Option<i32> {
        if affected != Target::Victim || bound <= 0 {
            return None;
        }
        if self.victim_is_player {
            // 玩家的随机源只能取 `nextFloat`；二的幂上界和它推进种子的步数相同，结果按同一个
            // 高位算。
            // A player's random only offers `nextFloat`; a power-of-two bound advances the seed
            // by the same single step and takes its result from the same high bits.
            let draw = self.world.player_random_float_now(self.victim)?;
            return Some(((draw * bound as f32) as i32).clamp(0, bound - 1));
        }
        self.world
            .with_mob_random(self.victim, |random| random.next_int_bounded(bound))
    }

    fn affected_next_float(&mut self, affected: Target) -> Option<f32> {
        if affected != Target::Victim {
            return None;
        }
        if self.victim_is_player {
            return self.world.player_random_float_now(self.victim);
        }
        self.world
            .with_mob_random(self.victim, |random| random.next_float())
    }

    fn ignite(&mut self, affected: Target, ticks: i32) {
        if affected != Target::Victim {
            return;
        }
        if self.victim_is_player {
            self.world.ignite_player_from_mob(self.victim, ticks);
        } else {
            self.world.ignite_mob(self.victim, ticks);
        }
    }

    fn add_effect(&mut self, affected: Target, effect: i32, duration: i32, amplifier: i32) {
        if affected != Target::Victim {
            return;
        }
        let instance = EffectInstance::with_amplifier(effect, duration, amplifier);
        if self.victim_is_player {
            self.world.give_player_effect(self.victim, instance);
        } else {
            self.world.add_mob_effect(self.victim, instance);
        }
    }
}

/// `ApplyMobEffect` 给节肢杀手挂的缓慢 IV：三次取数都用受害者自己的随机源，
/// 顺序是 `getRandomElement`、时长、等级。单元素 `HolderSet` 也消费一次
/// `nextInt(1)`，已由 `HolderSet.Direct.getRandomElement` → `Util.getRandomSafe`
/// → `Util.getRandom`（`list.get(random.nextInt(list.size()))`）确认，不是推断；
/// 时长、等级各取一次 `Mth.randomBetween` 的 `nextFloat`。时长
/// `[1.5, 1.5 + 0.5×(L−1)]` 秒 ×20 取整，等级 `[3, 3]`。
///
/// The Slowness IV `ApplyMobEffect` applies for Bane of Arthropods: three draws
/// from the victim's own random, in vanilla order — `getRandomElement`, duration,
/// amplifier. A single-element `HolderSet` still consumes `nextInt(1)`, confirmed
/// by `HolderSet.Direct.getRandomElement` → `Util.getRandomSafe` →
/// `Util.getRandom` (`list.get(random.nextInt(list.size()))`), not inferred; the
/// duration and amplifier each take one `Mth.randomBetween` `nextFloat`. Duration
/// is `[1.5, 1.5 + 0.5×(L−1)]` seconds ×20, rounded; amplifier is 3.
pub fn bane_slowness(random: &mut JavaRandom, level: i32) -> (i32, i32) {
    let min_seconds = 1.5_f32;
    let max_seconds = 1.5 + 0.5 * (level - 1) as f32;
    let min_amplifier = 3.0_f32;
    let max_amplifier = 3.0_f32;
    let _ = random.next_int_bounded(1);
    let duration = random.next_float() * (max_seconds - min_seconds) + min_seconds;
    let amplifier = random.next_float() * (max_amplifier - min_amplifier) + min_amplifier;
    (
        (duration * 20.0).round() as i32,
        amplifier.round().max(0.0) as i32,
    )
}
