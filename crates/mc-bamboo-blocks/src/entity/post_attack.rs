//! 命中后的附魔效果：官方 `EnchantmentHelper.doPostAttackEffects` 被打者一侧的通用解释器，
//! 以及它在各条命中路径上的落地点。
//!
//! 官方每次伤害成立后（`hurtServer` 返回真）调 `doPostAttackEffectsWithItemSourceOnBreak`：
//! 先在被打者是 `LivingEntity` 时按 `EquipmentSlot.VALUES` 逐件装备、逐个附魔跑
//! `Enchantment.doPostAttack(VICTIM)`，再对攻击者的武器跑 `doPostAttack(ATTACKER)`。
//! 每条 `TargetedConditionalEffect` 先求条件（`random_chance` 从 `level.random` 取数），
//! 再按 `affected` 取实体，为空就跳过。被打者一侧的效果（26.3 只有荆棘）由这里按生成表
//! [`mc_bamboo_data::post_attack::POST_ATTACK`] 逐条解释；攻击者一侧的火焰附加、节肢杀手、
//! 风爆、引雷各有专门实现（见 [`super::weapon`]、玩家攻击和三叉戟）。
//!
//! 落地点分两种（[`Site`]）：攻击者正被驱动拿在手里（生物近战）时直接改它
//! （[`HeldSite`]）；攻击者在实体表里或者是玩家时按 uid 从世界里找（[`WorldSite`]）。
//! 打玩家的伤害延后到游戏层的效果阶段落地时，伤害来源带着
//! [`DamageSource::post_attack`]，由落地那一方补跑这一步。
//!
//! Post-attack enchantment effects: a generic interpreter for the victim side of vanilla
//! `EnchantmentHelper.doPostAttackEffects`, and where it lands on each hit path.
//!
//! After every successful hurt vanilla calls `doPostAttackEffectsWithItemSourceOnBreak`: when the
//! victim is a `LivingEntity` it first runs `Enchantment.doPostAttack(VICTIM)` per equipped item
//! (in `EquipmentSlot.VALUES` order) and enchantment, then `doPostAttack(ATTACKER)` on the
//! attacker's weapon. Each `TargetedConditionalEffect` evaluates its condition first
//! (`random_chance` draws from `level.random`), then resolves `affected` and skips a missing one.
//! Victim-side effects (only Thorns in 26.3) are interpreted here entry by entry from the
//! generated table; the attacker-side Fire Aspect, Bane of Arthropods, Wind Burst and Channeling
//! have dedicated implementations.
//!
//! There are two kinds of landing [`Site`]: a held attacker (mob melee) is edited directly
//! ([`HeldSite`]); an attacker in the entity table or a player is found by uid
//! ([`WorldSite`]). When a hit on a player is deferred to the game layer's effect phase, the
//! damage source carries [`DamageSource::post_attack`] and whoever lands it runs this step.

use mc_bamboo_data::enchantment::{EntityEffect, EntityTarget, Target};
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::{
    Entity, EntityUid,
    ctx::EntityCtx,
    mob::{DamageKind, DamageSource, Mob, damage, equipment},
};
use crate::World;

thread_local! {
    /// 对拍的改坏确认开关：0 正常，1 几率系数、2 伤害区间、3 耐久点数、4 荆棘音高。正式构建里
    /// `set_oracle_break` 不会被调用，恒为 0。
    static ORACLE_BREAK: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// 由 `mob-oracle` 按 `--break-self-test thorns_*` 设置，其他驱动不调用。为真时复刻改坏
/// 后的行为，确认对拍能抓到。开关只在荆棘真的有效果要跑时读，没有附魔的热路径不碰它。
///
/// Set by `mob-oracle` from `--break-self-test thorns_*`; no other driver calls this. When
/// set, the broken behaviour is reproduced so the comparison catches it. The switch is only
/// read once an effect actually has to run, so the hot path without enchantments never
/// touches it.
pub fn set_oracle_break(name: &str) {
    let value = match name {
        "thorns_chance" => 1,
        "thorns_damage" => 2,
        "thorns_item_damage" => 3,
        "thorns_sound" => 4,
        _ => 0,
    };
    ORACLE_BREAK.with(|cell| cell.set(value));
}

pub(crate) fn oracle_break() -> u8 {
    ORACLE_BREAK.with(|cell| cell.get())
}

/// 被打者装备上要跑的一条 `post_attack` 效果：所在的装备槽、附魔等级，以及它在当前世界附魔表
/// 里的位置（附魔 ID、`post_attack` 列表下标）。
///
/// One `post_attack` effect to run from the victim's equipment: its slot, the enchantment level,
/// and where it sits in the bound world's enchantment table (enchantment id, index into
/// `post_attack`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VictimEffect {
    pub slot: EquipmentSlot,
    pub level: i32,
    pub enchantment: i32,
    pub index: usize,
}

/// 被打者：实体表里的生物，或者玩家。
///
/// The victim: a mob in the entity table, or a player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Victim {
    Mob(EntityUid),
    Player(EntityUid),
}

impl Victim {
    pub const fn uid(self) -> EntityUid {
        match self {
            Self::Mob(uid) | Self::Player(uid) => uid,
        }
    }
}

/// 附魔物品的持有者（`EnchantedItemInUse.owner()`），也就是被打者：`DamageEntity` 的伤害
/// 来源是它（`new DamageSource(type, owner)`，造成者和直接实体都是它）。
///
/// The enchanted item's owner (`EnchantedItemInUse.owner()`), i.e. the victim: `DamageEntity`
/// uses it as the damage source (`new DamageSource(type, owner)`, both causing and direct).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wearer {
    pub uid: EntityUid,
    pub uuid: Option<[u8; 16]>,
    pub position: mc_bamboo_core::Vec3,
    pub player: bool,
    pub creative: bool,
    pub entity_type: i32,
}

impl Wearer {
    /// `new DamageSource(type, owner)`。26.3 里 `post_attack` 用到的伤害类型（`thorns`）都按
    /// `when_caused_by_living_non_player` 缩放，所以非玩家持有者时打开难度缩放（有测试守着）。
    ///
    /// `new DamageSource(type, owner)`. Every damage type 26.3 `post_attack` uses (`thorns`)
    /// scales `when_caused_by_living_non_player`, so a non-player owner turns on difficulty
    /// scaling (a test guards this).
    pub fn damage_source(&self, kind: DamageKind) -> DamageSource {
        let mut source = DamageSource::environment(kind).with_non_player_cause(!self.player);
        source.attacker = Some(self.uid);
        source.direct = Some(self.uid);
        source.attacker_is_player = self.player;
        source.creative_player = self.creative;
        source.position = Some(self.position);
        source.attacker_uuid = self.uuid;
        source.attacker_type = Some(self.entity_type);
        source
    }
}

/// 官方 `runIterationOnEquipment` 走到的每一条被打者一侧效果：装备按传进来的顺序（调用方给
/// `EquipmentSlot.VALUES` 的顺序），每件物品按附魔组件的顺序，只留 `matchingSlot` 成立的附魔
/// 里 `enchanted == victim` 的效果。没有附魔的物品不解组件，空装备不分配。
///
/// Each victim-side effect vanilla `runIterationOnEquipment` reaches: equipment in the given
/// order (callers pass `EquipmentSlot.VALUES` order), each item's enchantments in component
/// order, keeping the `enchanted == victim` effects of enchantments whose `matchingSlot`
/// holds. Items without enchantments are not decoded, and empty equipment allocates nothing.
pub fn victim_effects<'a>(
    equipment: impl IntoIterator<Item = (EquipmentSlot, &'a ItemStack)>,
) -> Vec<VictimEffect> {
    let mut effects = Vec::new();
    damage::for_each_equipped_enchantment(equipment, |slot, id, enchantment, level| {
        for (index, effect) in enchantment.effects.post_attack.iter().enumerate() {
            if effect.enchanted == Target::Victim {
                effects.push(VictimEffect {
                    slot,
                    level,
                    enchantment: id,
                    index,
                });
            }
        }
    });
    effects
}

/// 一只生物装备上的被打者一侧效果。
///
/// The victim-side effects on a mob's equipment.
pub(crate) fn mob_victim_effects(mob: &Mob) -> Vec<VictimEffect> {
    victim_effects(
        equipment::SLOTS
            .into_iter()
            .map(|slot| (slot, mob.equipment.get(slot))),
    )
}

/// 效果落地需要的三件事。实现决定攻击者在哪、被打者的装备怎么扣。
///
/// The three operations an effect needs. Implementations decide where the attacker lives and
/// how the victim's equipment is damaged.
pub trait Site {
    /// `level.getRandom().nextFloat()`：`random_chance` 的取数。
    ///
    /// `level.getRandom().nextFloat()`: the `random_chance` draw.
    fn level_random_float(&mut self) -> f32;
    /// `DamageEntity` 落到攻击者身上：`Mth.randomBetween(attacker.getRandom(), min, max)`，
    /// 再 `attacker.hurtServer(level, new DamageSource(kind, wearer), amount)`。
    ///
    /// `DamageEntity` on the attacker: `Mth.randomBetween(attacker.getRandom(), min, max)`, then
    /// `attacker.hurtServer(level, new DamageSource(kind, wearer), amount)`.
    fn damage_attacker(&mut self, kind: DamageKind, min: f32, max: f32);
    /// `ChangeItemDamage`：被打者这个槽的物品有 `MAX_DAMAGE` 和 `DAMAGE` 时
    /// `hurtAndBreak(amount, level, owner as ServerPlayer?, onBreak)`。
    ///
    /// `ChangeItemDamage`: with `MAX_DAMAGE` and `DAMAGE` on the victim's item in this slot,
    /// `hurtAndBreak(amount, level, owner as ServerPlayer?, onBreak)`.
    fn damage_victim_item(&mut self, slot: EquipmentSlot, amount: i32);
}

/// 按官方顺序跑被打者一侧的效果。`has_attacker` 是 `source.getEntity() != null`：为假时条件
/// 照样求值（几率照样取数），效果一个也不落。
///
/// Run the victim-side effects in vanilla order. `has_attacker` is
/// `source.getEntity() != null`: when false the conditions are still evaluated (the chance is
/// still drawn) and no effect lands.
pub fn run(effects: &[VictimEffect], has_attacker: bool, site: &mut dyn Site) {
    /// 被打者一侧条件的上下文：只有 `level.random`；问到实体的条件不成立。
    /// The context of victim-side conditions: only `level.random`; entity conditions fail.
    struct SiteFacts<'a> {
        site: &'a mut dyn Site,
    }
    impl crate::enchantment::eval::Facts for SiteFacts<'_> {
        fn entity(
            &self,
            _target: EntityTarget,
        ) -> Option<&dyn crate::enchantment::eval::EntityFacts> {
            None
        }
        fn random_float(&mut self) -> f32 {
            let draw = self.site.level_random_float();
            // 改坏确认：几率减半，等于把取数翻倍再比。
            // Break check: halving the chance equals comparing twice the draw.
            if oracle_break() == 1 {
                draw * 2.0
            } else {
                draw
            }
        }
    }
    crate::enchantment::with_table(|table| {
        for entry in effects {
            let Some(effect) = table
                .get(entry.enchantment)
                .and_then(|enchantment| enchantment.effects.post_attack.get(entry.index))
            else {
                continue;
            };
            if let Some(condition) = &effect.requirements {
                let mut facts = SiteFacts { site: &mut *site };
                if !crate::enchantment::eval::test(condition, entry.level, &mut facts) {
                    continue;
                }
            }
            if effect.affected != Target::Attacker || !has_attacker {
                continue;
            }
            apply(&effect.effect, entry, site);
        }
    });
}

fn apply(effect: &EntityEffect, entry: &VictimEffect, site: &mut dyn Site) {
    match effect {
        EntityEffect::AllOf(parts) => {
            for part in parts {
                apply(part, entry, site);
            }
        }
        EntityEffect::DamageEntity {
            damage_type,
            min_damage,
            max_damage,
        } => {
            let Some(kind) = DamageKind::from_key(damage_type) else {
                return;
            };
            let mut min = min_damage.calculate(entry.level);
            let mut max = max_damage.calculate(entry.level);
            if oracle_break() == 2 {
                min += 1.0;
                max += 1.0;
            }
            site.damage_attacker(kind, min, max);
        }
        EntityEffect::ChangeItemDamage(amount) => {
            // `(int) amount.calculate(level)`。 / `(int) amount.calculate(level)`.
            let mut amount = amount.calculate(entry.level) as i32;
            if oracle_break() == 3 {
                amount += 1;
            }
            site.damage_victim_item(entry.slot, amount);
        }
        _ => {}
    }
}

/// `Mth.randomBetween(random, min, max)`：`nextFloat() * (max - min) + min`。
///
/// `Mth.randomBetween(random, min, max)`: `nextFloat() * (max - min) + min`.
pub fn random_between(next_float: f32, min: f32, max: f32) -> f32 {
    next_float * (max - min) + min
}

/// 攻击者正被驱动拿在手里（生物近战）时的落地点：攻击者就是 `me` / `mob`，被打者和世界随机数
/// 经精确上下文的世界去碰。并行驱动的算阶段没有世界，不会走到这里。
///
/// The landing site when the attacker is held by the driver (mob melee): the attacker is
/// `me` / `mob`; the victim and the level random go through the precise context's world.
/// The parallel driver's compute phase has no world and never gets here.
pub struct HeldSite<'a> {
    pub me: &'a mut Entity,
    pub mob: &'a mut Mob,
    pub ctx: &'a mut dyn EntityCtx,
    pub victim: Victim,
    pub wearer: Wearer,
}

impl Site for HeldSite<'_> {
    fn level_random_float(&mut self) -> f32 {
        let mut value = 0.0;
        self.ctx
            .with_world(&mut |world| value = world.random().next_float());
        value
    }

    fn damage_attacker(&mut self, kind: DamageKind, min: f32, max: f32) {
        let amount = random_between(self.me.random.next_float(), min, max);
        let mut source = self.wearer.damage_source(kind);
        if self.wearer.player {
            let uid = self.wearer.uid;
            let mut attack = None;
            let victim = crate::enchantment::attack::Struck::at(
                self.me.kind.entity_type(),
                self.me.position,
            );
            self.ctx.with_world(&mut |world| {
                attack = world.level().player_mob_attack(uid, &source, Some(&victim));
            });
            if let Some(attack) = attack {
                source = source.with_player_mob_attack(attack);
            }
        }
        super::mob::living::hurt_server(self.me, self.mob, self.ctx, source, amount);
    }

    fn damage_victim_item(&mut self, slot: EquipmentSlot, amount: i32) {
        let victim = self.victim;
        self.ctx
            .with_world(&mut |world| world.post_attack_damage_item(victim, slot, amount));
    }
}

/// 攻击者从世界里按 uid 找的落地点：实体表里的生物，或者玩家（钩子做不到时转成延后效果）。
/// `held` 是正在 tick、不在表里的直接实体（投射物）：攻击者就是它自己时（没有主人的箭）从它
/// 的随机源取数，`Projectile.hurtServer` 不掉血也不改别的，只标 `hurtMarked`，这里不建模。
///
/// The landing site that finds the attacker by uid: a mob in the entity table, or a player
/// (deferred as an effect when the hooks cannot land it now). `held` is the ticking direct
/// entity outside the table (a projectile): when it is its own attacker (an ownerless arrow)
/// the draw comes from its random; `Projectile.hurtServer` deals no damage and only sets
/// `hurtMarked`, which is not modelled here.
pub struct WorldSite<'w, 'a> {
    pub world: &'w mut World<'a>,
    pub attacker: Option<EntityUid>,
    pub held: Option<&'w mut Entity>,
    pub victim: Victim,
    pub wearer: Wearer,
}

impl Site for WorldSite<'_, '_> {
    fn level_random_float(&mut self) -> f32 {
        self.world.random().next_float()
    }

    fn damage_attacker(&mut self, kind: DamageKind, min: f32, max: f32) {
        let Some(attacker) = self.attacker else {
            return;
        };
        let source = self.wearer.damage_source(kind);
        if let Some(held) = self.held.as_deref_mut()
            && held.id == attacker
        {
            let _ = held.random.next_float();
            return;
        }
        if self.world.level().player_view(attacker).is_some() {
            self.world.hurt_player_between(attacker, source, min, max);
            return;
        }
        let Some(draw) = self
            .world
            .with_mob_random(attacker, |random| random.next_float())
        else {
            return;
        };
        self.world
            .hurt_mob(attacker, source, random_between(draw, min, max));
    }

    fn damage_victim_item(&mut self, slot: EquipmentSlot, amount: i32) {
        self.world
            .post_attack_damage_item(self.victim, slot, amount);
    }
}

/// 生物近战打中之后（攻击者在手里）：被打者一侧，再是武器的火焰附加 / 节肢杀手。
/// 被打的玩家这一刻读不到装备（伤害已延后到效果阶段）时什么也不做，延后的伤害带着
/// [`DamageSource::post_attack`]，落地时补跑。
///
/// After a mob's melee hit lands (attacker held): the victim side, then the weapon's Fire
/// Aspect / Bane of Arthropods. When the hit player's equipment cannot be read now (the hit
/// was deferred to the effect phase) nothing happens here; the deferred damage carries
/// [`DamageSource::post_attack`] and runs this when it lands.
pub fn after_held_hit(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    victim: Victim,
    source: &DamageSource,
) {
    if let Some(victim_type) = held_victim_side(me, mob, ctx, victim, source) {
        held_weapon_effects(me.id, mob, ctx, victim, victim_type);
    }
}

/// [`after_held_hit`] 的被打者一侧。这一刻读不到被打者（延后的玩家伤害、不在表里）时返回
/// `None`，读到了返回被打者的实体类型，调用方接着跑攻击者一侧。
///
/// The victim side of [`after_held_hit`]. Returns `None` when the victim cannot be read now
/// (a deferred player hit, not in the table), otherwise the victim's entity type for the
/// caller to go on with the attacker side.
pub fn held_victim_side(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    victim: Victim,
    source: &DamageSource,
) -> Option<i32> {
    let mut found = None;
    if !ctx.with_world(&mut |world| found = world.post_attack_victim(victim)) {
        return None;
    }
    let (effects, wearer) = found?;
    if !effects.is_empty() {
        let has_attacker = source.attacker.is_some();
        run(
            &effects,
            has_attacker,
            &mut HeldSite {
                me,
                mob,
                ctx,
                victim,
                wearer,
            },
        );
    }
    Some(wearer.entity_type)
}

/// 攻击者一侧：`runIterationOnItem(getWeaponItem(), MAINHAND, attacker)`。生物近战是直接伤害，
/// 火焰附加和节肢杀手的 `is_direct` 成立；风爆（要攻击者下落 1.5 格以上）对生物没接，引雷要
/// 直接实体是三叉戟，近战不会成立。
///
/// The attacker side: `runIterationOnItem(getWeaponItem(), MAINHAND, attacker)`. Mob melee is
/// direct damage, so Fire Aspect's and Bane of Arthropods' `is_direct` holds; Wind Burst (an
/// attacker that fell 1.5 blocks or more) is not wired for mobs, and Channeling needs a trident
/// as the direct entity, which melee never is.
fn held_weapon_effects(
    attacker: EntityUid,
    mob: &Mob,
    ctx: &mut dyn EntityCtx,
    victim: Victim,
    victim_type: i32,
) {
    let weapon = mob.equipment.get(EquipmentSlot::MainHand);
    if !has_any_enchantment(weapon) {
        return;
    }
    let weapon = weapon.clone();
    ctx.with_world(&mut |world| {
        super::weapon::post_attack_effects(
            world,
            victim.uid(),
            &weapon,
            victim_type,
            matches!(victim, Victim::Player(_)),
            Some(attacker),
        );
    });
}

/// 物品上有没有附魔（快路径：空物品、补丁里没有附魔组件且默认组件也没有时为假）。
///
/// Whether an item carries any enchantment (fast path: false for an empty item or one
/// without the component in its patch or defaults).
fn has_any_enchantment(stack: &ItemStack) -> bool {
    let mut any = false;
    damage::for_each_enchantment(stack, |_, _| any = true);
    any
}

/// 打中之后攻击者在世界里（投射物的主人、尖牙的召唤者、玩家、落到表里的生物）：只跑被打者
/// 一侧。`held` 是正在 tick 的投射物。被打的玩家这一刻读不到装备时什么也不做（伤害已延后，
/// 落地时补跑）。
///
/// After a hit whose attacker lives in the world (a projectile's owner, the fangs' caster, a
/// player, a mob back in the table): the victim side only. `held` is the ticking projectile.
/// When the hit player's equipment cannot be read now, nothing happens (the damage was
/// deferred and runs this when it lands).
pub fn after_world_hit(
    world: &mut World<'_>,
    held: Option<&mut Entity>,
    victim: Victim,
    source: &DamageSource,
) {
    let Some((effects, wearer)) = world.post_attack_victim(victim) else {
        return;
    };
    if effects.is_empty() {
        return;
    }
    run(
        &effects,
        source.attacker.is_some(),
        &mut WorldSite {
            world,
            attacker: source.attacker,
            held,
            victim,
            wearer,
        },
    );
}

/// 并行驱动落地一条带着命中后效果的伤害命令（[`crate::entity::ctx::Command::HurtMob`] /
/// [`crate::entity::ctx::Command::HurtPlayer`]）：发命令的是生物时它整个拿在手里，走
/// [`after_held_hit`]；是尖牙时攻击者（召唤者）在世界里，走 [`after_world_hit`]。精确驱动的
/// 这些攻击当场落地、自己跑，不发带效果的命令；被驱动拿走了生物数据的占位实体两样都不是，
/// 这里什么也不做。
///
/// The parallel commit of a damage command that carries post-attack effects
/// ([`crate::entity::ctx::Command::HurtMob`] / [`crate::entity::ctx::Command::HurtPlayer`]):
/// a mob sender is held whole and goes through [`after_held_hit`]; for evoker fangs the
/// attacker (the caster) lives in the world and [`after_world_hit`] runs. The precise driver
/// lands these attacks on the spot and runs the effects itself without such commands; a
/// placeholder whose mob data the driver took out is neither, and nothing happens.
pub fn after_command_hit(
    me: &mut Entity,
    world: &mut World<'_>,
    victim: Victim,
    source: &DamageSource,
) {
    if matches!(me.kind, crate::entity::EntityKind::EvokerFangs(_)) {
        after_world_hit(world, Some(me), victim, source);
        return;
    }
    let _ = me.with_mob(|me, mob| {
        let mut ctx = crate::entity::ctx::PreciseCtx::new(world, me.id);
        after_held_hit(me, mob, &mut ctx, victim, source);
    });
}

/// 攻击者是表里的生物时，它武器上的攻击者一侧效果（延后落地的生物近战）。
///
/// The attacker-side effects of a table mob's weapon (a deferred mob melee hit).
pub fn table_weapon_effects(world: &mut World<'_>, attacker: EntityUid, victim: Victim) {
    let Some(row) = world.level().entities_table().row_of(attacker) else {
        return;
    };
    let weapon = match world
        .level()
        .entities_table()
        .row_at(row)
        .map(|row| &row.state.kind)
    {
        Some(super::store::KindState::Mob(mob)) => {
            let weapon = mob.equipment.get(EquipmentSlot::MainHand);
            if !has_any_enchantment(weapon) {
                return;
            }
            weapon.clone()
        }
        _ => return,
    };
    let victim_type = match victim {
        Victim::Player(_) => mc_bamboo_data::registries::entity_type::PLAYER,
        Victim::Mob(uid) => match world.level().entities_table().public_at(uid) {
            Some(public) => public.kind.entity_type(),
            None => return,
        },
    };
    super::weapon::post_attack_effects(
        world,
        victim.uid(),
        &weapon,
        victim_type,
        matches!(victim, Victim::Player(_)),
        Some(attacker),
    );
}

impl World<'_> {
    /// 被打者装备上被打者一侧的效果，和效果里伤害来源要用的持有者。被打者不在表里（末影龙的
    /// 分体不是 `LivingEntity`）或者是这一刻读不到的玩家时是 `None`。
    ///
    /// The victim-side effects on the victim's equipment, plus the owner the effects' damage
    /// source uses. `None` when the victim is not in the table (an ender dragon part is no
    /// `LivingEntity`) or is a player this level cannot read now.
    pub(crate) fn post_attack_victim(
        &mut self,
        victim: Victim,
    ) -> Option<(Vec<VictimEffect>, Wearer)> {
        match victim {
            Victim::Player(uid) => {
                let view = self.level().player_view(uid)?;
                let effects = self.level().player_victim_effects_now(uid)?;
                Some((
                    effects,
                    Wearer {
                        uid,
                        uuid: view.uuid,
                        position: view.position,
                        player: true,
                        creative: view.creative,
                        entity_type: mc_bamboo_data::registries::entity_type::PLAYER,
                    },
                ))
            }
            Victim::Mob(uid) => {
                let table = self.level().entities_table();
                let row = table.row_at(table.row_of(uid)?)?;
                let super::store::KindState::Mob(mob) = &row.state.kind else {
                    return None;
                };
                Some((
                    mob_victim_effects(mob),
                    Wearer {
                        uid,
                        uuid: Some(row.public.uuid),
                        position: row.public.position,
                        player: false,
                        creative: false,
                        entity_type: row.public.kind.entity_type(),
                    },
                ))
            }
        }
    }

    /// `ChangeItemDamage` 落到被打者这个槽的物品上：生物照 `change_item_damage` 的
    /// `hurtAndBreak`（耐久附魔从 `level.random` 取数，坏了广播破损事件、撤掉属性和 location
    /// 效果）；玩家交给游戏层（创造模式不扣、`item_durability_changed`、`broken` 统计）。
    ///
    /// `ChangeItemDamage` on the item in this slot of the victim: a mob runs
    /// `change_item_damage`'s `hurtAndBreak` (durability enchantments draw from `level.random`;
    /// a break broadcasts the break event and drops the item's attributes and location
    /// effects); a player goes to the game layer (no wear in creative,
    /// `item_durability_changed`, the `broken` stat).
    pub(crate) fn post_attack_damage_item(
        &mut self,
        victim: Victim,
        slot: EquipmentSlot,
        amount: i32,
    ) {
        match victim {
            Victim::Player(uid) => {
                let _ = self.level_mut().damage_player_item_now(uid, slot, amount);
            }
            Victim::Mob(uid) => {
                let _ = self.run_on_mob(uid, |me, mob, ctx| {
                    super::mob::enchantment_wiring::damage_item(me, mob, ctx, slot, amount);
                });
            }
        }
    }

    /// `DamageEntity` 落到玩家攻击者身上：能当场取玩家的随机源就当场取数、当场打（打不到时
    /// 延后成 [`crate::Effect::HurtPlayer`]），否则整件事延后成
    /// [`crate::Effect::HurtPlayerBetween`]，由游戏层取数再打。
    ///
    /// `DamageEntity` on a player attacker: draw from the player's random and hurt at once when
    /// possible (deferring the hurt as [`crate::Effect::HurtPlayer`] if it cannot land),
    /// otherwise defer the whole thing as [`crate::Effect::HurtPlayerBetween`] for the game
    /// layer to draw and hurt.
    pub(crate) fn hurt_player_between(
        &mut self,
        target: EntityUid,
        source: DamageSource,
        min: f32,
        max: f32,
    ) {
        match self.level_mut().player_random_float_now(target) {
            Some(draw) => {
                let _ =
                    self.hurt_player_from_mob(target, source, random_between(draw, min, max), None);
            }
            None => self.push_effect(crate::Effect::HurtPlayerBetween {
                target,
                source,
                min,
                max,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::enchantment::{Chance, Condition, LevelValue};

    fn enchantment_id(name: &str) -> i32 {
        crate::enchantment::core()
            .id(name)
            .expect("enchantment exists")
    }

    /// 核心表里带某一侧 `post_attack` 效果的附魔，按 ID 排。
    /// The core enchantments with `post_attack` effects on one side, by id.
    fn post_attack_side(victim: bool) -> Vec<i32> {
        crate::enchantment::core()
            .enchantments
            .iter()
            .enumerate()
            .filter(|(_, enchantment)| {
                enchantment
                    .effects
                    .post_attack
                    .iter()
                    .any(|effect| (effect.enchanted == Target::Victim) == victim)
            })
            .map(|(id, _)| id as i32)
            .collect()
    }

    #[test]
    fn the_victim_side_is_exactly_thorns() {
        assert_eq!(
            post_attack_side(true),
            vec![enchantment_id("minecraft:thorns")]
        );
    }

    /// 攻击者一侧都是专门实现：这里列的附魔以外再出现新的，就要补实现。
    /// The attacker side has dedicated implementations; a new name here needs one.
    #[test]
    fn attacker_side_enchantments_have_dedicated_implementations() {
        let mut expected = [
            "minecraft:bane_of_arthropods",
            "minecraft:channeling",
            "minecraft:fire_aspect",
            "minecraft:wind_burst",
        ]
        .map(enchantment_id)
        .to_vec();
        expected.sort_unstable();
        assert_eq!(post_attack_side(false), expected);
    }

    /// `Wearer::damage_source` 按 `when_caused_by_living_non_player` 缩放；表里用到的伤害类型
    /// 都必须是这种缩放，Bamboo 也都得认识。
    /// `Wearer::damage_source` scales `when_caused_by_living_non_player`; every damage type the
    /// table uses must scale that way and be known to Bamboo.
    #[test]
    fn damage_entity_types_are_known_and_scale_with_living_non_players() {
        fn visit(effect: &EntityEffect, out: &mut Vec<String>) {
            match effect {
                EntityEffect::AllOf(parts) => parts.iter().for_each(|part| visit(part, out)),
                EntityEffect::DamageEntity { damage_type, .. } => out.push(damage_type.clone()),
                _ => {}
            }
        }
        let mut types = Vec::new();
        for enchantment in &crate::enchantment::core().enchantments {
            for effect in &enchantment.effects.post_attack {
                visit(&effect.effect, &mut types);
            }
        }
        assert!(!types.is_empty());
        for name in types {
            let short = name.strip_prefix("minecraft:").unwrap();
            assert!(DamageKind::by_name(short).is_some(), "{name}");
            let file = format!("minecraft/damage_type/{short}.json");
            let json = mc_bamboo_data::world_registries::CORE_FILES
                .iter()
                .find(|(path, _)| *path == file)
                .map(|(_, json)| *json)
                .expect("damage type file");
            assert!(
                json.contains("\"scaling\":\"when_caused_by_living_non_player\""),
                "{name}: {json}"
            );
        }
    }

    /// `DamageKind::ALL` 就是 `damage_type` 注册表，顺序相同；每个短名都能 `by_name` 找回
    /// （以前漏了 `wind_charge`，也没有 `campfire`、`dragon_breath`）。核心定义和官方数据包的
    /// 逐条比对在 `mc-bamboo-game` 的启动表测试里。
    ///
    /// `DamageKind::ALL` is the `damage_type` registry in the same order; every short name is found
    /// by `by_name` (`wind_charge` used to be missing, and `campfire` and `dragon_breath` did not
    /// exist). The core definitions are compared with the official pack in the startup table tests
    /// of `mc-bamboo-game`.
    #[test]
    fn every_registered_damage_type_has_a_kind() {
        let registry = mc_bamboo_data::registries::SYNCED_REGISTRIES
            .iter()
            .find(|registry| registry.name == "minecraft:damage_type")
            .expect("damage_type registry");
        let names: Vec<_> = DamageKind::ALL.iter().map(|kind| kind.name()).collect();
        assert_eq!(names, registry.entries);
        for (id, kind) in DamageKind::ALL.into_iter().enumerate() {
            let name = kind.name();
            let short = name.strip_prefix("minecraft:").unwrap();
            assert_eq!(DamageKind::by_name(short), Some(kind), "{short}");
            assert_eq!(mc_bamboo_data::damage_type_id(&name), Some(id as i32));
        }
        assert_eq!(
            DamageKind::by_name("wind_charge"),
            Some(DamageKind::WindCharge)
        );
        assert_eq!(DamageKind::by_name("minecraft:wind_charge"), None);
        assert_eq!(DamageKind::by_name("nope"), None);
    }

    struct Recorder {
        draws: Vec<f32>,
        log: Vec<String>,
    }

    impl Site for Recorder {
        fn level_random_float(&mut self) -> f32 {
            self.log.push("chance".to_owned());
            self.draws.remove(0)
        }

        fn damage_attacker(&mut self, kind: DamageKind, min: f32, max: f32) {
            self.log.push(format!("damage {} {min} {max}", kind.name()));
        }

        fn damage_victim_item(&mut self, slot: EquipmentSlot, amount: i32) {
            self.log.push(format!("item {slot:?} {amount}"));
        }
    }

    fn thorns(level: i32, slot: EquipmentSlot) -> VictimEffect {
        VictimEffect {
            slot,
            level,
            enchantment: enchantment_id("minecraft:thorns"),
            index: 0,
        }
    }

    #[test]
    fn thorns_rolls_then_hurts_the_attacker_then_wears_the_item() {
        // 3 级几率 0.45：0.44 命中，0.46 不中。
        // Level 3 gives 0.45: 0.44 hits, 0.46 misses.
        let mut site = Recorder {
            draws: vec![0.44, 0.46],
            log: Vec::new(),
        };
        run(
            &[
                thorns(3, EquipmentSlot::Chest),
                thorns(3, EquipmentSlot::Legs),
            ],
            true,
            &mut site,
        );
        assert_eq!(
            site.log,
            [
                "chance",
                "damage minecraft:thorns 1 5",
                "item Chest 2",
                "chance"
            ]
        );
    }

    #[test]
    fn a_missing_attacker_still_draws_the_chance() {
        let mut site = Recorder {
            draws: vec![0.0],
            log: Vec::new(),
        };
        run(&[thorns(1, EquipmentSlot::Feet)], false, &mut site);
        assert_eq!(site.log, ["chance"]);
    }

    #[test]
    fn thorns_chance_is_fifteen_percent_per_level() {
        let thorns = crate::enchantment::core()
            .get(enchantment_id("minecraft:thorns"))
            .unwrap();
        let Some(Condition::RandomChance(Chance::EnchantmentLevel(chance))) =
            &thorns.effects.post_attack[0].requirements
        else {
            panic!("random chance");
        };
        assert_eq!(
            *chance,
            LevelValue::Linear {
                base: 0.15,
                per_level_above_first: 0.15
            }
        );
        assert!((chance.calculate(2) - 0.3).abs() < 1e-6);
    }

    #[test]
    fn victim_effects_follow_slot_order_and_skip_plain_items() {
        use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
        let thorns_id = enchantment_id("minecraft:thorns");
        let enchanted = |item: i32, level: i32| {
            let mut patch = ComponentPatch::new();
            patch.put(
                mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
                PatchEntry::Set(ComponentValue::Enchantments(vec![(thorns_id, level)])),
            );
            let (added, removed) = patch.to_opaque();
            ItemStack {
                item,
                count: 1,
                bundle_selected: None,
                added,
                removed,
            }
        };
        let chest = enchanted(mc_bamboo_data::items::DIAMOND_CHESTPLATE, 3);
        let sword = enchanted(mc_bamboo_data::items::DIAMOND_SWORD, 1);
        let plain = ItemStack {
            item: mc_bamboo_data::items::DIAMOND_BOOTS,
            count: 1,
            bundle_selected: None,
            added: Vec::new(),
            removed: Vec::new(),
        };
        let effects = victim_effects([
            (EquipmentSlot::MainHand, &sword),
            (EquipmentSlot::Feet, &plain),
            (EquipmentSlot::Chest, &chest),
        ]);
        let slots: Vec<_> = effects
            .iter()
            .map(|effect| (effect.slot, effect.level))
            .collect();
        assert_eq!(
            slots,
            [(EquipmentSlot::MainHand, 1), (EquipmentSlot::Chest, 3)]
        );
        assert!(victim_effects([(EquipmentSlot::Feet, &plain)]).is_empty());
    }
}
