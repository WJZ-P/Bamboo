//! 攻击一侧的附魔效果：官方 `EnchantmentHelper.modifyDamage` / `modifyKnockback` /
//! `modifyArmorEffectiveness` / `modifyFallBasedDamage` 这几个按伤害上下文改值的入口，以及攻击者
//! 武器上的 `post_attack`（`doPostAttackEffectsWithItemSource` 的攻击者一半）。
//!
//! 伤害上下文（`Enchantment.damageContext`）：`THIS_ENTITY` 是被打的实体，`ORIGIN` 是它的位置，
//! `DAMAGE_SOURCE` 是这次伤害。调用方只给出被打实体的类型和位置；问到它别的状态或攻击者的条件
//! 不成立。
//!
//! Attack-side enchantment effects: the official `EnchantmentHelper.modifyDamage` /
//! `modifyKnockback` / `modifyArmorEffectiveness` / `modifyFallBasedDamage` entry points that
//! change a value in damage context, and `post_attack` on the attacker's weapon (the attacker half
//! of `doPostAttackEffectsWithItemSource`).
//!
//! Damage context (`Enchantment.damageContext`): `THIS_ENTITY` is the entity struck, `ORIGIN` its
//! position, `DAMAGE_SOURCE` this damage. Callers only give the struck entity's type and position;
//! conditions about its other state or about the attacker fail.

use mc_bamboo_data::enchantment::{
    BlockInteraction, Conditional, Effects, EntityEffect, EntityTarget, FloatProvider, HolderSet,
    Target, ValueEffect,
};
use mc_bamboo_data::variant::SoundRef;
use mc_bamboo_protocol::item::ItemStack;

use super::eval::{self, DamageFacts, EntityFacts, Facts, WorldFacts};
use crate::entity::mob::DamageKind;
use crate::random::LegacyRandom;

/// 被打的实体：类型和位置。
///
/// The entity struck: its type and position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Struck {
    pub entity_type: i32,
    pub position: [f64; 3],
}

impl Struck {
    /// 只知道类型（位置当作原点）。
    /// Only the type is known (the position counts as the origin).
    pub const fn of_type(entity_type: i32) -> Self {
        Self {
            entity_type,
            position: [0.0; 3],
        }
    }

    /// 类型和位置。 / A type at a position.
    pub const fn at(entity_type: i32, position: mc_bamboo_core::Vec3) -> Self {
        Self {
            entity_type,
            position: [position.x, position.y, position.z],
        }
    }
}

impl EntityFacts for Struck {
    fn entity_type(&self) -> i32 {
        self.entity_type
    }
    fn position(&self) -> [f64; 3] {
        self.position
    }
    fn on_ground(&self) -> bool {
        false
    }
}

/// 一次命中的伤害上下文：被打的实体、伤害类型、直接实体（箭、三叉戟）和源头实体（射手）。
/// 直接实体和源头实体都没给时算直接伤害（近战）。
///
/// The damage context of one hit: the entity struck, the damage type, the direct entity (an
/// arrow, a trident) and the causing entity (the shooter). With neither given the damage counts
/// as direct (melee).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub struck: Option<Struck>,
    pub kind: DamageKind,
    pub direct: Option<Struck>,
    pub attacker: Option<Struck>,
}

impl Hit {
    /// 近战：只知道被打的实体。 / Melee: only the entity struck is known.
    pub const fn melee(struck: Option<Struck>, kind: DamageKind) -> Self {
        Self {
            struck,
            kind,
            direct: None,
            attacker: None,
        }
    }
}

/// 伤害上下文。
/// Damage context.
struct DamageContext<'a> {
    hit: &'a Hit,
    random: &'a mut dyn FnMut() -> f32,
}

impl Hit {
    /// 伤害上下文里 `EntityTarget` 对应的实体。
    /// The entity an `EntityTarget` names in damage context.
    pub(super) fn entity(&self, target: EntityTarget) -> Option<&dyn EntityFacts> {
        let entity = match target {
            EntityTarget::This => self.struck.as_ref(),
            EntityTarget::DirectAttacker => self.direct.as_ref().or(self.attacker.as_ref()),
            EntityTarget::Attacker => self.attacker.as_ref(),
            _ => None,
        };
        entity.map(|entity| entity as &dyn EntityFacts)
    }

    /// 伤害来源的事实。 / The facts of the damage source.
    pub(super) fn damage(&self) -> DamageFacts<'_> {
        let direct = self.direct.as_ref().or(self.attacker.as_ref());
        DamageFacts {
            kind: self.kind,
            is_direct: self.direct.is_none(),
            direct: direct.map(|entity| entity as &dyn EntityFacts),
            source: self
                .attacker
                .as_ref()
                .map(|entity| entity as &dyn EntityFacts),
        }
    }
}

impl Facts for DamageContext<'_> {
    fn entity(&self, target: EntityTarget) -> Option<&dyn EntityFacts> {
        self.hit.entity(target)
    }
    fn damage(&self) -> Option<DamageFacts<'_>> {
        Some(self.hit.damage())
    }
    fn origin(&self) -> Option<[f64; 3]> {
        self.hit.struck.map(|struck| struck.position)
    }
    fn random_float(&mut self) -> f32 {
        (self.random)()
    }
}

/// 落地点给的伤害上下文：世界事实和 `level.random` 都从落地点取。
/// Damage context from a landing site: world facts and `level.random` come from the site.
struct SiteContext<'a> {
    hit: &'a Hit,
    site: &'a mut dyn PostAttackSite,
}

impl Facts for SiteContext<'_> {
    fn entity(&self, target: EntityTarget) -> Option<&dyn EntityFacts> {
        self.hit.entity(target)
    }
    fn damage(&self) -> Option<DamageFacts<'_>> {
        Some(self.hit.damage())
    }
    fn origin(&self) -> Option<[f64; 3]> {
        self.hit.struck.map(|struck| struck.position)
    }
    fn world(&self) -> Option<&dyn WorldFacts> {
        self.site.world_facts()
    }
    fn random_float(&mut self) -> f32 {
        self.site.level_random_float()
    }
}

/// 按武器上附魔的顺序，让每个附魔里 `select` 选出的值效果在伤害上下文里改 `value`
/// （`Enchantment.modifyDamageFilteredValue`）。`random` 是条件用的 `level.random`。
///
/// Let every enchantment on the weapon, in component order, change `value` with the value effects
/// `select` picks, conditions tested in damage context (`Enchantment.modifyDamageFilteredValue`).
/// `random` is `level.random` for conditions.
pub fn modify_value(
    held: &ItemStack,
    select: impl Fn(&Effects) -> &[Conditional<ValueEffect>],
    hit: &Hit,
    random: &mut dyn FnMut() -> f32,
    value: f32,
) -> f32 {
    let mut value = value;
    super::with_table(|table| {
        crate::entity::mob::damage::for_each_enchantment(held, |id, level| {
            let Some(definition) = table.get(id) else {
                return;
            };
            for effect in select(&definition.effects) {
                let mut facts = DamageContext {
                    hit,
                    random: &mut *random,
                };
                if effect
                    .requirements
                    .as_ref()
                    .is_none_or(|condition| eval::test(condition, level, &mut facts))
                {
                    value = eval::apply_value(&effect.effect, level, None, value);
                }
            }
        });
    });
    value
}

/// 官方 `LootContext.Builder.create` 没指定随机源时用 `level.getRandom()`：附魔条件里的
/// `random_chance` 都从世界随机源取。原版附魔在这些上下文里没有随机条件，不取数。
///
/// Official `LootContext.Builder.create` falls back to `level.getRandom()`: `random_chance` in
/// enchantment conditions draws from the level random. Vanilla enchantments have no random
/// conditions in these contexts and draw nothing.
pub fn level_draw(random: &LegacyRandom) -> impl FnMut() -> f32 + '_ {
    move || random.next_float()
}

/// `EnchantmentHelper.modifyDamage(level, weapon, target, source, 0) `：附魔给近战加的伤害
/// （原版的锋利、亡灵杀手、节肢杀手、穿刺）。
///
/// `EnchantmentHelper.modifyDamage(level, weapon, target, source, 0)`: the damage enchantments add
/// to a melee hit (vanilla sharpness, smite, bane of arthropods, impaling).
pub fn damage_bonus(
    held: &ItemStack,
    struck: &Struck,
    kind: DamageKind,
    random: &mut dyn FnMut() -> f32,
) -> f32 {
    modify_value(
        held,
        |effects| &effects.damage,
        &Hit::melee(Some(*struck), kind),
        random,
        0.0,
    )
}

/// `EnchantmentHelper.modifyKnockback(level, weapon, target, source, base)`：原版是击退附魔。
///
/// `EnchantmentHelper.modifyKnockback(level, weapon, target, source, base)`: vanilla knockback.
pub fn knockback(
    held: &ItemStack,
    struck: Option<&Struck>,
    kind: DamageKind,
    base: f32,
    random: &mut dyn FnMut() -> f32,
) -> f32 {
    modify_value(
        held,
        |effects| &effects.knockback,
        &Hit::melee(struck.copied(), kind),
        random,
        base,
    )
}

/// `EnchantmentHelper.modifyArmorEffectiveness` 相对 0 的偏移（原版破甲每级 -0.15）。受击时加在
/// 护甲减伤比例上。
///
/// The offset `EnchantmentHelper.modifyArmorEffectiveness` makes from 0 (vanilla breach, -0.15 per
/// level). It is added to the armor fraction when the hit lands.
pub fn armor_effectiveness_offset(
    held: &ItemStack,
    struck: Option<&Struck>,
    kind: DamageKind,
    random: &mut dyn FnMut() -> f32,
) -> f32 {
    modify_value(
        held,
        |effects| &effects.armor_effectiveness,
        &Hit::melee(struck.copied(), kind),
        random,
        0.0,
    )
}

/// `EnchantmentHelper.modifyFallBasedDamage(level, weapon, target, source, 0)`：每格下落额外加的
/// 伤害（原版致密每级 0.5）。
///
/// `EnchantmentHelper.modifyFallBasedDamage(level, weapon, target, source, 0)`: the extra damage
/// per block fallen (vanilla density, 0.5 per level).
pub fn smash_damage_per_fallen_block(
    held: &ItemStack,
    struck: Option<&Struck>,
    kind: DamageKind,
    random: &mut dyn FnMut() -> f32,
) -> f32 {
    modify_value(
        held,
        |effects| &effects.smash_damage_per_fallen_block,
        &Hit::melee(struck.copied(), kind),
        random,
        0.0,
    )
}

/// 近战的直接攻击者：条件会问它在不在飞、摔了多远（原版风爆）。
/// The direct attacker of a melee hit: conditions ask whether it flies and how far it fell
/// (vanilla wind burst).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Attacker {
    pub entity_type: i32,
    pub position: [f64; 3],
    pub on_ground: bool,
    /// `EntityFlagsPredicate.isFlying`：鞘翅滑翔或玩家能力里的飞行。
    /// `EntityFlagsPredicate.isFlying`: gliding, or flying in the player's abilities.
    pub flying: bool,
    pub fall_distance: f64,
}

impl EntityFacts for Attacker {
    fn entity_type(&self) -> i32 {
        self.entity_type
    }
    fn position(&self) -> [f64; 3] {
        self.position
    }
    fn on_ground(&self) -> bool {
        self.on_ground
    }
    fn flying(&self) -> bool {
        self.flying
    }
    fn fall_distance(&self) -> f64 {
        self.fall_distance
    }
}

/// 攻击者就是直接攻击者的近战伤害上下文。
/// Melee damage context whose attacker is the direct attacker.
struct MeleeContext<'a> {
    struck: Option<&'a Struck>,
    kind: DamageKind,
    attacker: &'a Attacker,
    random: &'a mut dyn FnMut() -> f32,
}

impl Facts for MeleeContext<'_> {
    fn entity(&self, target: EntityTarget) -> Option<&dyn EntityFacts> {
        match target {
            EntityTarget::This => self.struck.map(|struck| struck as &dyn EntityFacts),
            EntityTarget::DirectAttacker | EntityTarget::Attacker => {
                Some(self.attacker as &dyn EntityFacts)
            }
            _ => None,
        }
    }
    fn damage(&self) -> Option<DamageFacts<'_>> {
        Some(DamageFacts {
            kind: self.kind,
            is_direct: true,
            direct: Some(self.attacker as &dyn EntityFacts),
            source: Some(self.attacker as &dyn EntityFacts),
        })
    }
    fn origin(&self) -> Option<[f64; 3]> {
        self.struck.map(|struck| struck.position)
    }
    fn random_float(&mut self) -> f32 {
        (self.random)()
    }
}

/// 一次附魔爆炸：按等级算好的半径和击退倍率，以及定义里的粒子和音效（发爆炸包用）。
///
/// One enchantment explosion: the radius and knockback multiplier for the level, plus the
/// definition's particles and sound (for the explosion packet).
#[derive(Debug, Clone, PartialEq)]
pub struct AttackerExplosion {
    /// 爆炸是否归因于玩家。 / Attribute the event and damage to the player.
    pub attribute_to_user: bool,
    /// 省略时仍有击退。 / Omission preserves knockback without damage.
    pub damage: Option<DamageKind>,
    /// 有集合时只看集合，缺省用通常的方块和流体抗性。
    /// An explicit set replaces normal block and fluid resistance.
    pub immune_blocks: Option<std::sync::Arc<HolderSet>>,
    /// 处理命中格后点火。 / Attempt ignition after block interaction.
    pub create_fire: bool,
    /// 由世界规则决定是否掉落及衰减。 / World rules determine drops and decay.
    pub block_interaction: BlockInteraction,
    /// 爆炸中心相对受影响实体位置的偏移。 / The centre's offset from the affected entity.
    pub offset: [f64; 3],
    pub radius: f32,
    pub knockback_multiplier: f32,
    pub small_particle: mc_bamboo_data::enchantment::Particle,
    pub large_particle: mc_bamboo_data::enchantment::Particle,
    pub block_particles: Vec<mc_bamboo_data::enchantment::ExplosionParticle>,
    pub sound: SoundRef,
}

/// 攻击者武器上 `enchanted: attacker`、`affected: attacker` 的 `explode`（原版风爆）在近战伤害
/// 上下文里成立的第一个。击退倍率没写时是 1（默认的 `ExplosionDamageCalculator`）；半径照
/// `ExplodeEffect.apply` 取 `max(radius, 0)`。
///
/// The first `explode` with `enchanted: attacker` and `affected: attacker` on the attacker's
/// weapon (vanilla wind burst) that holds in melee damage context. Without a knockback multiplier
/// it is 1 (the default `ExplosionDamageCalculator`); the radius is `max(radius, 0)` as
/// `ExplodeEffect.apply` takes it.
pub fn attacker_explosion(
    held: &ItemStack,
    struck: Option<&Struck>,
    kind: DamageKind,
    attacker: &Attacker,
    random: &mut dyn FnMut() -> f32,
) -> Option<AttackerExplosion> {
    let mut found = None;
    super::with_table(|table| {
        crate::entity::mob::damage::for_each_enchantment(held, |id, level| {
            if found.is_some() {
                return;
            }
            let Some(definition) = table.get(id) else {
                return;
            };
            for effect in &definition.effects.post_attack {
                if effect.enchanted != Target::Attacker || effect.affected != Target::Attacker {
                    continue;
                }
                let EntityEffect::Explode(explode) = &effect.effect else {
                    continue;
                };
                if let Some(condition) = &effect.requirements {
                    let mut facts = MeleeContext {
                        struck,
                        kind,
                        attacker,
                        random: &mut *random,
                    };
                    if !eval::test(condition, level, &mut facts) {
                        continue;
                    }
                }
                let multiplier = explode
                    .knockback_multiplier
                    .as_ref()
                    .map_or(1.0, |value| value.calculate(level));
                found = Some(AttackerExplosion {
                    attribute_to_user: explode.attribute_to_user,
                    damage: explode.damage_type.as_deref().map(|key| {
                        key.strip_prefix("minecraft:")
                            .and_then(DamageKind::by_name)
                            .unwrap_or(DamageKind::Generic)
                    }),
                    immune_blocks: explode.immune_blocks.clone(),
                    create_fire: explode.create_fire,
                    block_interaction: explode.block_interaction,
                    offset: explode.offset,
                    radius: explode.radius.calculate(level).max(0.0),
                    knockback_multiplier: multiplier,
                    small_particle: explode.small_particle.clone(),
                    large_particle: explode.large_particle.clone(),
                    block_particles: explode.block_particles.clone(),
                    sound: explode.sound.clone(),
                });
                return;
            }
        });
    });
    found
}

/// 攻击者武器上 `post_attack` 效果落地的地方。
///
/// Where `post_attack` effects on the attacker's weapon land.
pub trait PostAttackSite {
    /// `level.random.nextFloat()`，条件用。 / `level.random.nextFloat()`, for conditions.
    fn level_random_float(&mut self) -> f32;
    /// 受影响实体自己的随机源取一次 `nextInt(bound)`；实体不在时 `None`。
    /// One `nextInt(bound)` from the affected entity's own random; `None` when it is gone.
    fn affected_next_int(&mut self, affected: Target, bound: i32) -> Option<i32>;
    /// 受影响实体自己的随机源取一次 `nextFloat`。
    /// One `nextFloat` from the affected entity's own random.
    fn affected_next_float(&mut self, affected: Target) -> Option<f32>;
    /// `Entity.igniteForTicks`。
    fn ignite(&mut self, affected: Target, ticks: i32);
    /// `LivingEntity.addEffect(new MobEffectInstance(effect, duration, amplifier))`。
    fn add_effect(&mut self, affected: Target, effect: i32, duration: i32, amplifier: i32);
    /// 条件要的世界事实（天气、露天、方块）；给不出时问到它们的条件不成立。
    /// World facts for conditions (weather, open sky, blocks); conditions asking for them fail
    /// when there are none.
    fn world_facts(&self) -> Option<&dyn WorldFacts> {
        None
    }
    /// 受影响实体自己的随机源取一次 `nextGaussian`（`clamped_normal` 音量 / 音高）。
    /// One `nextGaussian` from the affected entity's own random (a `clamped_normal` volume or
    /// pitch).
    fn affected_next_gaussian(&mut self, _affected: Target) -> Option<f64> {
        None
    }
    /// 受影响实体静音时 `PlaySoundEffect` 什么也不做。
    /// `PlaySoundEffect` does nothing for a silent affected entity.
    fn affected_silent(&self, _affected: Target) -> bool {
        false
    }
    /// `SummonEntityEffect.apply`：在受影响实体的位置生成 `entities` 里随机的一种（`level.random`
    /// 挑），`join_team` 时加进它的队伍。落地点只生成它支持的类型。
    /// `SummonEntityEffect.apply`: spawn a random one of `entities` (picked with `level.random`) at
    /// the affected entity, joining its team when `join_team`. A site spawns only the types it
    /// supports.
    fn summon(&mut self, _affected: Target, _entities: &HolderSet, _join_team: bool) {}
    /// `PlaySoundEffect.apply` 的发声：在受影响实体的位置、用它的声音类别播放。
    /// The sound of `PlaySoundEffect.apply`: at the affected entity, in its sound source.
    fn play_sound(&mut self, _affected: Target, _sound: &SoundRef, _volume: f32, _pitch: f32) {}
}

/// 官方 `Enchantment.doPostAttack(level, enchLevel, item, ATTACKER, victim, source)` 跑攻击者武器
/// 上的每个附魔（`runIterationOnItem(weapon, MAINHAND, attacker)`）。只落地点燃和药水效果；包里
/// 别的实体效果写在攻击者一侧时还不执行。
///
/// Official `Enchantment.doPostAttack(level, enchLevel, item, ATTACKER, victim, source)` for each
/// enchantment on the attacker's weapon (`runIterationOnItem(weapon, MAINHAND, attacker)`). Only
/// ignition and mob effects land; other entity effects a pack puts on the attacker side do not run
/// yet.
pub fn attacker_post_attack(held: &ItemStack, hit: &Hit, site: &mut dyn PostAttackSite) {
    super::with_table(|table| {
        crate::entity::mob::damage::for_each_enchantment(held, |id, level| {
            let Some(definition) = table.get(id) else {
                return;
            };
            for effect in &definition.effects.post_attack {
                if effect.enchanted != Target::Attacker {
                    continue;
                }
                if let Some(condition) = &effect.requirements {
                    let mut facts = SiteContext {
                        hit,
                        site: &mut *site,
                    };
                    if !eval::test(condition, level, &mut facts) {
                        continue;
                    }
                }
                apply(&effect.effect, level, effect.affected, site);
            }
        });
    });
}

fn apply(effect: &EntityEffect, level: i32, affected: Target, site: &mut dyn PostAttackSite) {
    match effect {
        EntityEffect::AllOf(parts) => {
            for part in parts {
                apply(part, level, affected, site);
            }
        }
        EntityEffect::Ignite(duration) => {
            // `igniteForSeconds(duration)` → `igniteForTicks(Mth.floor(seconds * 20))`。
            let ticks = (duration.calculate(level) * 20.0).floor() as i32;
            site.ignite(affected, ticks);
        }
        EntityEffect::ApplyMobEffect {
            effects,
            min_duration,
            max_duration,
            min_amplifier,
            max_amplifier,
        } => {
            // `ApplyMobEffect.apply`：受影响生物自己的随机源依次取元素、时长、等级。
            // `ApplyMobEffect.apply`: the affected mob's own random picks the element, then the
            // duration, then the amplifier.
            let mut gone = false;
            let picked = effects.random_element("minecraft:mob_effect", |bound| {
                site.affected_next_int(affected, bound).unwrap_or_else(|| {
                    gone = true;
                    0
                })
            });
            if gone {
                return;
            }
            let Some(mob_effect) = picked else {
                return;
            };
            let Some(duration_draw) = site.affected_next_float(affected) else {
                return;
            };
            let Some(amplifier_draw) = site.affected_next_float(affected) else {
                return;
            };
            let seconds = crate::entity::post_attack::random_between(
                duration_draw,
                min_duration.calculate(level),
                max_duration.calculate(level),
            );
            let amplifier = crate::entity::post_attack::random_between(
                amplifier_draw,
                min_amplifier.calculate(level),
                max_amplifier.calculate(level),
            );
            site.add_effect(
                affected,
                mob_effect,
                (seconds * 20.0).round() as i32,
                amplifier.round().max(0.0) as i32,
            );
        }
        EntityEffect::SummonEntity {
            entities,
            join_team,
        } => site.summon(affected, entities, *join_team),
        EntityEffect::PlaySound {
            sounds,
            volume,
            pitch,
        } => {
            // `PlaySoundEffect.apply`：静音就不播；按等级取第 `clamp(level - 1, 0, size - 1)` 个，
            // 音量、音高依次用受影响实体自己的随机源取样。
            // `PlaySoundEffect.apply`: nothing when silent; the sound at `clamp(level - 1, 0,
            // size - 1)`, volume then pitch sampled from the affected entity's own random.
            if sounds.is_empty() || site.affected_silent(affected) {
                return;
            }
            let index = (level - 1).clamp(0, sounds.len() as i32 - 1) as usize;
            let Some(volume) = sample_float(volume, affected, site) else {
                return;
            };
            let Some(pitch) = sample_float(pitch, affected, site) else {
                return;
            };
            site.play_sound(affected, &sounds[index], volume, pitch);
        }
        _ => {}
    }
}

/// 方块命中上下文（`Enchantment.blockHitContext`）：`THIS_ENTITY` 是投射物，`ORIGIN` 是命中点。
/// Block hit context (`Enchantment.blockHitContext`): `THIS_ENTITY` is the projectile, `ORIGIN`
/// the hit point.
struct BlockHitContext<'a> {
    projectile: &'a Struck,
    origin: [f64; 3],
    site: &'a mut dyn PostAttackSite,
}

impl Facts for BlockHitContext<'_> {
    fn entity(&self, target: EntityTarget) -> Option<&dyn EntityFacts> {
        (target == EntityTarget::This).then_some(self.projectile as &dyn EntityFacts)
    }
    fn origin(&self) -> Option<[f64; 3]> {
        Some(self.origin)
    }
    fn world(&self) -> Option<&dyn WorldFacts> {
        self.site.world_facts()
    }
    fn random_float(&mut self) -> f32 {
        self.site.level_random_float()
    }
}

/// 官方 `EnchantmentHelper.onHitBlock`：武器上每个附魔的 `hit_block` 效果在方块命中上下文里求值，
/// 落在 `origin`（命中点夹进方块格以内）。效果作用的实体是投射物，在 `site` 里记作
/// [`Target::Victim`]。
///
/// Official `EnchantmentHelper.onHitBlock`: the `hit_block` effects of every enchantment on the
/// weapon, evaluated in block hit context and landing at `origin` (the hit point clamped inside
/// the block cell). The entity the effects act on is the projectile, passed to `site` as
/// [`Target::Victim`].
pub fn hit_block_effects(
    weapon: &ItemStack,
    projectile: &Struck,
    origin: [f64; 3],
    site: &mut dyn PostAttackSite,
) {
    super::with_table(|table| {
        crate::entity::mob::damage::for_each_enchantment(weapon, |id, level| {
            let Some(definition) = table.get(id) else {
                return;
            };
            for effect in &definition.effects.hit_block {
                if let Some(condition) = &effect.requirements {
                    let mut facts = BlockHitContext {
                        projectile,
                        origin,
                        site: &mut *site,
                    };
                    if !eval::test(condition, level, &mut facts) {
                        continue;
                    }
                }
                apply(&effect.effect, level, Target::Victim, site);
            }
        });
    });
}

/// 官方 `FloatProvider.sample`，随机数取自受影响实体；取不到时 `None`。
/// Official `FloatProvider.sample` from the affected entity's random; `None` when it cannot draw.
fn sample_float(
    provider: &FloatProvider,
    affected: Target,
    site: &mut dyn PostAttackSite,
) -> Option<f32> {
    Some(match *provider {
        FloatProvider::Constant(value) => value,
        // `Mth.randomBetween`。
        FloatProvider::Uniform {
            min_inclusive,
            max_exclusive,
        } => site.affected_next_float(affected)? * (max_exclusive - min_inclusive) + min_inclusive,
        // `Mth.clamp(Mth.normal(random, mean, deviation), min, max)`。
        FloatProvider::ClampedNormal {
            mean,
            deviation,
            min,
            max,
        } => {
            let normal = mean + site.affected_next_gaussian(affected)? as f32 * deviation;
            mc_bamboo_core::mth::clamp_f32(normal, min, max)
        }
        // `TrapezoidFloat.sample`：`min + nextFloat × (range − half) + nextFloat × half`，
        // `half = (range − plateau) / 2`。
        FloatProvider::Trapezoid { min, max, plateau } => {
            let range = max - min;
            let half = (range - plateau) / 2.0;
            let start = range - half;
            let first = site.affected_next_float(affected)?;
            let second = site.affected_next_float(affected)?;
            min + first * start + second * half
        }
    })
}

/// `SummonEntityEffect.apply` 前半：`Level.isInSpawnableBounds` 之后用 `level.random` 从
/// `entities` 挑一种；集合为空时不取数。
///
/// The first half of `SummonEntityEffect.apply`: after `Level.isInSpawnableBounds`, pick one of
/// `entities` with `level.random`; an empty set draws nothing.
pub fn pick_summoned(entities: &HolderSet, level_next_int: impl FnMut(i32) -> i32) -> Option<i32> {
    entities.random_element("minecraft:entity_type", level_next_int)
}

impl WorldFacts for crate::World<'_> {
    fn block(&self, pos: [i32; 3]) -> crate::state::BlockState {
        self.block_state(mc_bamboo_core::BlockPos::new(pos[0], pos[1], pos[2]))
    }
    fn can_see_sky(&self, pos: [i32; 3]) -> bool {
        self.level()
            .can_see_sky(mc_bamboo_core::BlockPos::new(pos[0], pos[1], pos[2]))
    }
    fn raining(&self) -> bool {
        self.is_raining()
    }
    fn thundering(&self) -> bool {
        self.is_thundering()
    }
}
