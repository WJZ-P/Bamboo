//! 玩家左键近战攻击：官方 `ServerGamePacketListenerImpl.handleAttack` →
//! `Player.attack` → `ServerPlayer.crit` / `magicCrit` / `getEnchantedDamage`。
//!
//! 伤害、充能、暴击、横扫、击退、附魔加成、粒子、音效、动画、耐久和饥饿消耗
//! 都按官方 26.3 的顺序算；改动玩家状态的部分在 [`crate::player_hurt`] 的
//! 公共接缝里，发包走 [`crate::interaction::send_effects`] 和 `links`。
//!
//! Vanilla melee attack: `ServerGamePacketListenerImpl.handleAttack` →
//! `Player.attack` → `ServerPlayer.crit` / `magicCrit` / `getEnchantedDamage`.
//! Damage, charge, criticals, sweeping, knockback, enchantment bonuses, particles,
//! sounds, animations, durability and exhaustion follow vanilla 26.3's order.

use mc_bamboo_blocks::{
    CollisionContext, EntityContext, LegacyRandom, World,
    enchantment::attack::level_draw,
    entity::{
        arrow::{clip_entity, clip_including_border},
        mob::{DamageSource, MobType, PostAttack, swing::attack_swing},
        post_attack::{self, Victim},
        weapon::post_attack_effects,
    },
};
use mc_bamboo_core::{Aabb, BlockPos, Hand, Vec3, mth};
#[cfg(feature = "oracle-samples")]
use mc_bamboo_data::items;
use mc_bamboo_data::{
    SOUND_EVENTS, gamerules,
    registries::{attribute, data_component_type as kinds, mob_effect, particle_type},
    sounds,
    tags::item_tags,
};
#[cfg(test)]
use mc_bamboo_protocol::packet::play::SwingAnimationType;
use mc_bamboo_protocol::{
    codec::write_varint,
    components::{
        ComponentPatch, ComponentValue, cursor::Holder, defaults, value::KineticCondition,
    },
    item::ItemStack,
    packet::play::{
        Animate, EntityEvent, GameMode, LevelParticles, Randomization, SetEntityMotion,
    },
};

use crate::{
    durability, entity_sync, inbound::PlayerId, interaction, item_use_stats, links::encode_frames,
    player::Player, player_exhaustion, region::Region,
};

/// `getAttackStrengthScale(0.5F)` 的容差，官方 `Player.attack` 里恒为 0.5。
///
/// The tolerance of `getAttackStrengthScale(0.5F)`, always 0.5 in `Player.attack`.
const PARTIAL_TICK: f32 = 0.5;
/// `baseDamageScaleFactor()` = `0.2 + s² × 0.8`。
///
/// `baseDamageScaleFactor()` = `0.2 + s² × 0.8`.
const BASE_SCALE_MIN: f32 = 0.2;
const BASE_SCALE_SPAN: f32 = 0.8;
/// `attackStrengthScale > 0.9F` 才算满充能。
///
/// `attackStrengthScale > 0.9F` counts as a full-strength attack.
const FULL_STRENGTH: f32 = 0.9;
const CRIT_MULTIPLIER: f32 = 1.5;
/// `Player.attack` 打中之后的 `causeFoodExhaustion(0.1F)`。
///
/// `causeFoodExhaustion(0.1F)` after a landed hit in `Player.attack`.
const ATTACK_EXHAUSTION: f32 = 0.1;
/// `cannotAttackWithItem(mainHandItem, 5)` 的容差。
///
/// The tolerance of `cannotAttackWithItem(mainHandItem, 5)`.
const CHARGE_TOLERANCE: f32 = 5.0;
/// `handleAttack` 传给 `isWithinAttackRange(mainHandItem, targetBounds, 3.0)` 的缓冲区。
///
/// The buffer `handleAttack` passes to
/// `isWithinAttackRange(mainHandItem, targetBounds, 3.0)`.
const ATTACK_RANGE_BUFFER: f64 = 3.0;

/// `Player.tick`：每刻把 `attackStrengthTicker` 加一；主手物品有任何变化
/// （数量 / 组件）就刷新缓存，但只有换成另一种物品（官方 `isSameItem`，只比
/// 物品 ID）才 `resetAttackStrengthTicker`。攻击命中扣耐久改的是组件，不该清冷却。
///
/// `Player.tick`: increment `attackStrengthTicker` each tick and refresh the
/// cache on any main-hand change (count / components), but call
/// `resetAttackStrengthTicker` only when the item itself changes (vanilla
/// `isSameItem`, item id only). A durability hit only changes components and
/// must not clear the cooldown.
pub(crate) fn tick(region: &mut Region) {
    for player in region.players.values_mut() {
        player.attack_strength_ticker = player.attack_strength_ticker.wrapping_add(1);
        let held = player.inventory.held(Hand::Main);
        if *held != player.last_main_hand_item {
            // 外层的 `!=` 检测物品堆的任意变化以刷新缓存；内层 `isSameItem` 只比
            // 物品 ID，决定是否重置冷却。组件 / 耐久 / 数量变化走到这里都不重置。
            //
            // The outer `!=` detects any stack change to refresh the cache; the
            // inner `isSameItem` compares the item id and decides whether to
            // reset. Component / durability / count changes land here without
            // resetting the cooldown.
            if !held.is_same_item(&player.last_main_hand_item) {
                player.attack_strength_ticker = 0;
            }
            player.last_main_hand_item = held.clone();
        }
    }
}

/// 重放玩家对潜影弹的攻击，记录移除标志、攻击冷却和饥饿消耗。
/// Replay a player attacking a shulker bullet and record removal, cooldown and exhaustion.
#[cfg(feature = "oracle-samples")]
pub fn replay_bullet_attack(far: bool) -> [i64; 5] {
    use mc_bamboo_blocks::entity::{Entity, EntityKind};
    let mut region = Region::new(2, 20, false);
    let id = PlayerId(1);
    let mut player = Player::new(
        id,
        uuid::Uuid::from_u128(1),
        "Rider".into(),
        GameMode::Survival,
        mc_bamboo_protocol::packet::play::ClientInformation::default(),
        Vec3::new(if far { -10.5 } else { 0.5 }, 64.0, 0.5),
    );
    let sword = ItemStack::new(items::IRON_SWORD, 1);
    player.inventory.slots[36] = sword.clone();
    player.attack_strength_ticker = 20;
    let previous_target = region.entities.spawn(Entity::by_mob_type(
        mc_bamboo_blocks::entity::mob::MobType::Cow,
        Vec3::new(-4.5, 64.0, 0.5),
    ));
    player.combat_memory.record_attack(previous_target, 0);
    region.insert_player(player);
    let bullet = region.entities.spawn(Entity::new(
        EntityKind::ShulkerBullet(Box::default()),
        Vec3::new(2.5, 64.25, 0.5),
    ));
    on_attack(&mut region, id, bullet);
    player_exhaustion::flush(&mut region);
    let removed = region.entities.public_at(bullet).is_none_or(|p| p.removed);
    let player = &region.players[&id];
    [
        i64::from(removed),
        i64::from(player.attack_strength_ticker),
        i64::from(player.health.food.exhaustion.to_bits()),
        i64::from(*player.inventory.held(Hand::Main) == sword),
        i64::from(
            player
                .combat_memory
                .view(player.entity_ticks)
                .last_hurt_mob
                .is_some(),
        ),
    ]
}

/// 重放玩家左键一个 `#redirectable_projectile`：`fireball` 是大火球，`breeze` 是旋风人的风弹，
/// `wind_charge` 是 `noDeflectTicks` 走完的玩家风弹，`wind_charge_fresh` 是刚出手的；后缀
/// `_sprint` 时玩家在疾跑，`_spear` 时手里是矛。记录主人是不是玩家、速度、加速度、是否移除、
/// 攻击冷却、饥饿消耗，以及每个音效的编号和坐标。
///
/// Replay a player punching a `#redirectable_projectile`: `fireball` is a large fireball,
/// `breeze` a breeze wind charge, `wind_charge` a player wind charge past its `noDeflectTicks`
/// and `wind_charge_fresh` one just thrown; a `_sprint` suffix makes the player sprint and
/// `_spear` puts a spear in the hand. Records whether the player owns it, the velocity, the
/// acceleration, removal, the attack cooldown, the exhaustion and each sound's id and position.
#[cfg(feature = "oracle-samples")]
pub fn replay_melee_projectile(path: &str) -> Vec<i64> {
    use mc_bamboo_blocks::entity::{
        Entity, EntityKind,
        wind_charge::{WindCharge, WindChargeVariant},
    };
    let mut region = Region::new(2, 20, false);
    let id = PlayerId(1);
    let mut player = Player::new(
        id,
        uuid::Uuid::from_u128(1),
        "Rider".into(),
        GameMode::Survival,
        mc_bamboo_protocol::packet::play::ClientInformation::default(),
        Vec3::new(0.5, 64.0, 0.5),
    );
    player.yaw = -70.0;
    player.pitch = -10.0;
    player.inventory.slots[36] = ItemStack::new(
        if path.ends_with("_spear") {
            items::IRON_SPEAR
        } else {
            items::IRON_SWORD
        },
        1,
    );
    player.attack_strength_ticker = 20;
    region.insert_player(player);
    if path.ends_with("_sprint") {
        entity_sync::set_sprinting(&mut region, id, true);
    }
    let kind = if path.starts_with("fireball") {
        EntityKind::LargeFireball(Box::default())
    } else {
        let variant = if path.starts_with("breeze") {
            WindChargeVariant::Breeze
        } else {
            WindChargeVariant::Player
        };
        let mut charge = WindCharge::new(variant);
        if !path.starts_with("wind_charge_fresh") {
            charge.no_deflect_ticks = 0;
        }
        EntityKind::WindCharge(Box::new(charge))
    };
    let mut target = Entity::new(kind, Vec3::new(2.0, 65.0, 0.5));
    target.delta = Vec3::new(0.0, 0.0, -0.25);
    let target = region.entities.spawn(target);
    region.sound_effects.clear();
    on_attack(&mut region, id, target);
    player_exhaustion::flush(&mut region);
    let state = region.entities.get(target).expect("still listed");
    let (owner, power) = match &state.kind {
        EntityKind::LargeFireball(fireball) => {
            (fireball.core.owner, fireball.core.acceleration_power)
        }
        EntityKind::WindCharge(charge) => (charge.owner, charge.acceleration_power),
        _ => unreachable!("only redirectable projectiles"),
    };
    let player = &region.players[&id];
    let mut values = vec![
        i64::from(owner == Some(id.0)),
        state.delta.x.to_bits() as i64,
        state.delta.y.to_bits() as i64,
        state.delta.z.to_bits() as i64,
        power.to_bits() as i64,
        i64::from(state.removed),
        i64::from(player.attack_strength_ticker),
        i64::from(player.health.food.exhaustion.to_bits()),
    ];
    for effect in &region.sound_effects {
        if let mc_bamboo_blocks::Effect::Sound { sound, x, y, z, .. } = *effect {
            values.extend([
                i64::from(sound),
                x.to_bits() as i64,
                y.to_bits() as i64,
                z.to_bits() as i64,
            ]);
        }
    }
    values
}

/// `ServerGamePacketListenerImpl.handlePunch`：`resetAttackStrengthTicker()`，
/// 挥空也重置攻击冷却。
///
/// `ServerGamePacketListenerImpl.handlePunch`: `resetAttackStrengthTicker()`,
/// so swinging at air also resets the cooldown.
pub(crate) fn on_punch(region: &mut Region, id: PlayerId) {
    if let Some(player) = region.players.get_mut(&id) {
        player.attack_strength_ticker = 0;
    }
}

/// `getCurrentItemAttackStrengthDelay()` = `(float)(1.0 / getAttributeValue(ATTACK_SPEED) × 20)`。
///
/// `getCurrentItemAttackStrengthDelay()` = `(float)(1.0 / getAttributeValue(ATTACK_SPEED) × 20)`.
fn strength_delay(player: &Player) -> f32 {
    (1.0 / player.attributes.value(attribute::ATTACK_SPEED) * 20.0) as f32
}

/// `getAttackStrengthScale(0.5F)` = `clamp((ticker + 0.5) / delay, 0, 1)`。
///
/// `getAttackStrengthScale(0.5F)` = `clamp((ticker + 0.5) / delay, 0, 1)`.
fn strength_scale(ticker: i32, delay: f32) -> f32 {
    ((ticker as f32 + PARTIAL_TICK) / delay).clamp(0.0, 1.0)
}

/// `ItemStack.getOrDefault(MINIMUM_ATTACK_CHARGE, 0)`。
///
/// `ItemStack.getOrDefault(MINIMUM_ATTACK_CHARGE, 0)`.
fn minimum_charge(held: &ItemStack) -> f32 {
    if held.is_empty() {
        return 0.0;
    }
    let Ok(patch) = ComponentPatch::from_opaque(held) else {
        return 0.0;
    };
    match defaults::resolve(held.item, &patch, kinds::MINIMUM_ATTACK_CHARGE) {
        Some(ComponentValue::MinimumAttackCharge(value)) => *value,
        _ => 0.0,
    }
}

/// `cannotAttackWithItem(mainHandItem, 5)`。
///
/// `cannotAttackWithItem(mainHandItem, 5)`.
fn cannot_attack_with_item(ticker: i32, held: &ItemStack, delay: f32) -> bool {
    let required = minimum_charge(held);
    required > 0.0 && (ticker as f32 + CHARGE_TOLERANCE) / delay < required
}

/// `mainHandItem.has(DataComponents.PIERCING_WEAPON)`：长矛走另一条攻击路径。
///
/// `mainHandItem.has(DataComponents.PIERCING_WEAPON)`: spears take another path.
fn has_piercing_weapon(held: &ItemStack) -> bool {
    if held.is_empty() {
        return false;
    }
    let Ok(patch) = ComponentPatch::from_opaque(held) else {
        return false;
    };
    defaults::resolve(held.item, &patch, kinds::PIERCING_WEAPON).is_some()
}

/// 武器上某个附魔的等级（沿用箭矢那边的 `EnchantmentHelper` 读法）。
///
/// One enchantment's level on the weapon, via the arrow module's reader.
#[cfg(test)]
fn enchantment_level(held: &ItemStack, name: &str) -> i32 {
    mc_bamboo_blocks::entity::arrow::enchantment_level(held, name)
}

/// 武器附魔的 `armor_effectiveness` 偏移（`EnchantmentHelper.modifyArmorEffectiveness`）。
///
/// The `armor_effectiveness` offset of the weapon's enchantments
/// (`EnchantmentHelper.modifyArmorEffectiveness`).
fn armor_effectiveness(
    held: &ItemStack,
    entity_type: i32,
    kind: mc_bamboo_blocks::entity::mob::DamageKind,
    random: &LegacyRandom,
) -> f32 {
    mc_bamboo_blocks::enchantment::attack::armor_effectiveness_offset(
        held,
        Some(&mc_bamboo_blocks::enchantment::attack::Struck::of_type(
            entity_type,
        )),
        kind,
        &mut level_draw(random),
    )
}

/// `EnchantmentHelper.modifyDamage` 给近战加的伤害（见 `weapon::damage_bonus`）。条件里的
/// `random_chance` 照官方 `LootContext` 取世界随机源。
///
/// The damage `EnchantmentHelper.modifyDamage` adds to a melee hit (see `weapon::damage_bonus`).
/// `random_chance` in conditions draws from the level random, as the official `LootContext` does.
fn damage_bonus(held: &ItemStack, entity_type: i32, random: &LegacyRandom) -> f32 {
    mc_bamboo_blocks::entity::weapon::damage_bonus(held, entity_type, &mut level_draw(random))
}

/// `EntityTypePredicate.of(entityTypes, tag)`：目标实体类型是否在标签里。
///
/// `EnchantmentHelper.modifyKnockback` 的加成 + `(float) getAttributeValue(ATTACK_KNOCKBACK)`，再 `/ 2`。
///
/// `EnchantmentHelper.modifyKnockback` bonus plus `(float) getAttributeValue(ATTACK_KNOCKBACK)`, then `/ 2`.
fn attack_knockback_amount(player: &Player, held: &ItemStack, random: &LegacyRandom) -> f32 {
    mc_bamboo_blocks::enchantment::attack::knockback(
        held,
        None,
        mc_bamboo_blocks::entity::mob::DamageKind::PlayerAttack,
        player.attributes.value(attribute::ATTACK_KNOCKBACK) as f32,
        &mut level_draw(random),
    ) / 2.0
}

/// `(float) getAttributeValue(SWEEPING_DAMAGE_RATIO)`（`sweeping_edge` 附魔的
/// `Fraction(L, L+1)` 修饰符已经由属性表提供）。
///
/// `(float) getAttributeValue(SWEEPING_DAMAGE_RATIO)`; `sweeping_edge`'s
/// `Fraction(L, L+1)` modifier lives in the player attribute map.
fn sweeping_ratio(player: &Player) -> f32 {
    player.attributes.value(attribute::SWEEPING_DAMAGE_RATIO) as f32
}

/// `Player.canCriticalAttack`：下落中、不着地、不攀爬、不在水里、没有失明、
/// 没骑乘、非疾跑，且目标是生物。
///
/// `Player.canCriticalAttack`: falling, not on ground / climbable / in water /
/// blinded / riding / sprinting, and the target is living.
fn can_critical(
    player: &Player,
    blocks: &crate::player_move::PlayerBlocks<'_>,
    target_is_living: bool,
) -> bool {
    player.motion.fall_distance > 0.0
        && !player.on_ground
        && !crate::player_glide::on_climbable(player, blocks)
        // `Entity.isInWater()` 就是 `wasTouchingWater`：碰到水的流体高度。
        // `Entity.isInWater()` is `wasTouchingWater`: touching water fluid.
        && !crate::player_move::touches_fluid(
            player,
            blocks,
            mc_bamboo_data::tags::fluid_tags::WATER,
        )
        && !player.effects.has(mob_effect::BLINDNESS)
        && !player.sync.is_sprinting()
        && player.riding.vehicle.is_none()
        && target_is_living
}

/// `Player.isSweepAttack`：满充能、非暴击、非疾跑、着地、移动够慢、拿剑。
///
/// `Player.isSweepAttack`: full strength, non-critical, non-sprint, on ground,
/// slow enough, and holding a sword.
fn is_sweep_attack(
    player: &Player,
    held: &ItemStack,
    full: bool,
    crit: bool,
    sprint: bool,
) -> bool {
    if !full || crit || sprint || !player.on_ground {
        return false;
    }
    // 官方 `Player.getSpeed()` 读 `(float) getAttributeValue(MOVEMENT_SPEED)`，
    // 先 `f2d` 再乘 2.5；`Mth.square(D)` 和 `Vec3.horizontalDistanceSqr()` 都是 double。
    //
    // Vanilla's `Player.getSpeed()` reads `(float) getAttributeValue(MOVEMENT_SPEED)`,
    // widened with `f2d` before the ×2.5; both `Mth.square(D)` and
    // `Vec3.horizontalDistanceSqr()` are doubles.
    let speed = f64::from(player.attributes.value(attribute::MOVEMENT_SPEED) as f32);
    let max = speed * 2.5;
    let motion = player.motion.known_movement;
    let horizontal = motion.x * motion.x + motion.z * motion.z;
    if horizontal >= max * max {
        return false;
    }
    mc_bamboo_blocks::state::item_is_tagged(held.item, item_tags::SWORDS)
}

/// `MaceItem.SMASH_ATTACK_FALL_THRESHOLD`：摔落超过 1.5 格才算下砸。
///
/// `MaceItem.SMASH_ATTACK_FALL_THRESHOLD`: over 1.5 blocks of fall is a smash.
const SMASH_FALL_THRESHOLD: f64 = 1.5;
/// `MaceItem.hurtEnemy` 里 `setDeltaMovement(delta.with(Y, 0.009999999776482582))` 的
/// 下砸竖直速度。
///
/// The `0.009999999776482582` vertical velocity `MaceItem.hurtEnemy` sets.
const SMASH_IMPULSE_Y: f64 = 0.009_999_999_776_482_582;

/// `MaceItem.canSmashAttack`：摔落超过 1.5 格且没有滑翔。
/// `MaceItem.canSmashAttack`: falling more than 1.5 blocks without gliding.
fn can_smash_attack(player: &Player) -> bool {
    player.motion.fall_distance > SMASH_FALL_THRESHOLD && !player.sync.is_fall_flying()
}

/// 一次风爆：中心、定义（半径、粒子、音效）、`ServerExplosion` 打到的方块数和被推开的玩家
/// `(uid, 击退)`。
///
/// One wind burst: the centre, the definition (radius, particles, sound), the block count and the
/// pushed players `(uid, knockback)`.
struct WindBurst {
    center: Vec3,
    explosion: mc_bamboo_blocks::enchantment::attack::AttackerExplosion,
    block_count: i32,
    is_small: bool,
    hit_players: Vec<(i32, Vec3)>,
}

/// 风爆附魔的 `ExplodeEffect.apply`：`attribute_to_user` 缺省为假，来源实体是 `null`，
/// 所以 `playSound` 恒真；`ServerLevel.explode` 把爆炸包发给 64 格内每名玩家，各带
/// `getHitPlayers` 里自己那份击退。粒子、方块粒子表和音效都照定义（原版是风弹那一套：
/// `GUST_EMITTER_SMALL` / `GUST_EMITTER_LARGE`、空表、`entity.wind_charge.wind_burst`），
/// 半径小于 2 用小粒子。
///
/// The wind burst's `ExplodeEffect.apply`: `attribute_to_user` defaults to false, so the
/// source is `null` and `playSound` is always true; `ServerLevel.explode` sends the packet to
/// every player within 64 blocks with their own `getHitPlayers` knockback. The particles, block
/// particles and sound follow the definition (vanilla uses the wind charge set); a radius below 2
/// takes the small particle.
fn send_wind_burst_explode(region: &mut Region, burst: &WindBurst) {
    let explosion = &burst.explosion;
    let particle = if burst.is_small {
        &explosion.small_particle
    } else {
        &explosion.large_particle
    };
    let block_particles: Vec<_> = explosion
        .block_particles
        .iter()
        .map(|entry| mc_bamboo_protocol::packet::play::BlockParticle {
            particle: entry.particle.kind,
            options: &entry.particle.options,
            scaling: entry.scaling,
            speed: entry.speed,
            weight: entry.weight,
        })
        .collect();
    interaction::send_custom_explode(
        region,
        &interaction::CustomExplode {
            center: burst.center,
            radius: explosion.radius,
            block_count: burst.block_count,
            hit_players: &burst.hit_players,
            particle: particle.kind,
            particle_options: &particle.options,
            sound: &explosion.sound,
            block_particles: &block_particles,
            play_sound: true,
        },
    );
}

#[cfg(test)]
use mc_bamboo_blocks::entity::mob::melee_weapon::smash_damage as mace_smash_damage;
use mc_bamboo_blocks::entity::mob::melee_weapon::{
    RADIUS as SMASH_KNOCKBACK_RADIUS, damage_bonus as mace_attack_damage_bonus, impact_push,
    impact_sound,
};

/// 重锤范围击退的一个候选：主目标碰撞盒 inflate(3.5) 内的其它生物或玩家。
///
/// One mace area-knockback candidate: another mob or player inside the main
/// target's box inflated by 3.5.
struct MaceTarget {
    id: i32,
    position: Vec3,
    knockback_resistance: f64,
    is_player: bool,
}

/// 候选生物的有效队伍下标：先看自己所在的队；`TamableAnimal.getTeam()` 覆写——
/// 驯服动物自己没队时返回主人的队，这里也回退到主人（玩家）的队伍。
///
/// The candidate mob's effective team index: its own team first; `TamableAnimal.getTeam()`
/// falls back to the root owner's team when a tamed mob has none, mirrored here.
fn mob_team_index(
    region: &Region,
    uuid: &[u8; 16],
    mob: &mc_bamboo_blocks::entity::mob::MobPublic,
    tame: bool,
) -> Option<u32> {
    if let Some(team) = region.global.scoreboard.entity_team_index(uuid) {
        return Some(team);
    }
    if !tame {
        return None;
    }
    let owner = mob.owner?;
    region
        .players
        .values()
        .find(|player| *player.uuid.as_bytes() == owner)
        .and_then(|player| region.global.scoreboard.team_index_of(&player.name))
}

/// `MaceItem.knockbackPredicate`：在主目标扩张的碰撞盒和 3.5 格距离内收集 `LivingEntity`，排除攻击者、
/// 主目标、盟友、主目标的宠物、旁观者、飞行中的创造玩家和标记盔甲架。
///
/// `MaceItem.knockbackPredicate` selects `LivingEntity` candidates in the inflated target box and
/// within 3.5 blocks, excluding the attacker, target, allies, the target's pets, spectators,
/// flying creative players and marker armour stands.
fn collect_mace_targets(region: &Region, attacker: PlayerId, enemy: &Enemy) -> Vec<MaceTarget> {
    let main_target = enemy.id;
    let area = entity_bounds(enemy.position, enemy.dimensions).inflate(
        SMASH_KNOCKBACK_RADIUS,
        SMASH_KNOCKBACK_RADIUS,
        SMASH_KNOCKBACK_RADIUS,
    );
    let radius_sq = SMASH_KNOCKBACK_RADIUS * SMASH_KNOCKBACK_RADIUS;
    let within = |position: Vec3| position.distance_to_sqr(enemy.position) <= radius_sq;
    // `attacker.isAlliedTo(candidate)` 里的两份事实：攻击者的队伍和 UUID。
    //
    // The attacker's team and UUID, the two facts behind `attacker.isAlliedTo(candidate)`.
    let attacker_player = region.players.get(&attacker);
    let attacker_team =
        attacker_player.and_then(|player| region.global.scoreboard.team_index_of(&player.name));
    let attacker_uuid = attacker_player.map(|player| *player.uuid.as_bytes());
    let mut out: Vec<MaceTarget> = Vec::new();
    region
        .entities
        .for_each_row_by_home_section(area, None, &mut |row| {
            let public = &row.public;
            let mc_bamboo_blocks::entity::KindPublic::Mob(mob) = &public.kind else {
                return;
            };
            if public.removed
                || public.uid == main_target
                || public.uid == attacker.0
                || (mob.mob_type == MobType::ArmorStand && mob.armor_stand.is_marker())
                || !within(public.position)
            {
                return;
            }
            // `TamableAnimal.isTame()`：驯服位。
            let tame = mob.tame_flags & mc_bamboo_blocks::entity::mob::tame::FLAG_TAME != 0;
            // `attacker.isAlliedTo(candidate)`：同队，或候选是攻击者驯服的宠物
            // （`TamableAnimal.considersEntityAsAlly` 认主人）。
            //
            // `attacker.isAlliedTo(candidate)`: same team, or a pet the attacker owns
            // (`TamableAnimal.considersEntityAsAlly` treats its owner as an ally).
            // 队伍继承 `TamableAnimal.getTeam()`：候选自己没队时，驯服动物用主人的队。
            let candidate_team = mob_team_index(region, &public.uuid, mob, tame);
            let allied = (attacker_team.is_some() && candidate_team == attacker_team)
                || (tame && mob.owner == attacker_uuid);
            // `isOwnedBy(enemy)`：候选是主目标（打龙的分体时是龙）驯服的宠物。
            let owned_by_target = tame && mob.owner == Some(enemy.uuid);
            if allied || owned_by_target {
                return;
            }
            let resistance = mob.attributes.value(attribute::KNOCKBACK_RESISTANCE);
            out.push(MaceTarget {
                id: public.uid,
                position: public.position,
                knockback_resistance: resistance,
                is_player: false,
            });
        });
    let mob_count = out.len();
    for player in region.players.values() {
        if player.id == attacker
            || player.id.0 == main_target
            || player.absent()
            || (player.game_mode == GameMode::Creative && player.sync.flying)
        {
            continue;
        }
        // `attacker.isAlliedTo(player)`：玩家不是宠物，只比队伍。
        let candidate_team = region.global.scoreboard.team_index_of(&player.name);
        if attacker_team.is_some() && candidate_team == attacker_team {
            continue;
        }
        let bounds = player.bounding_box();
        let position = player.position();
        if !area.intersects_coords(
            bounds.min_x,
            bounds.min_y,
            bounds.min_z,
            bounds.max_x,
            bounds.max_y,
            bounds.max_z,
        ) || !within(position)
        {
            continue;
        }
        out.push(MaceTarget {
            id: player.id.0,
            position,
            knockback_resistance: player.attributes.value(attribute::KNOCKBACK_RESISTANCE),
            is_player: true,
        });
    }
    // 和爆炸一样把玩家插进所在段，段内保持生物访问顺序。
    // Slot players into their home sections as for explosions, preserving mob order within each section.
    if out.len() != mob_count {
        out.sort_by_key(|target| {
            (
                mc_bamboo_blocks::entity::store::home_section_key(target.position),
                !target.is_player,
            )
        });
    }
    out
}

/// `MaceItem.hurtEnemy` 的下砸收尾：范围击退和落地音效。在 `land_attack` 命中
/// 之后、`post_attack_effects` 之前调用，对应官方 `itemAttackInteraction` 里
/// `hurtEnemy` 的位置。
///
/// `MaceItem.hurtEnemy`'s smash tail: area knockback and the landing sound, called
/// after a landed hit but before `post_attack_effects`.
fn mace_smash_effects(world: &mut World<'_>, plan: &AttackPlan) {
    // `levelEvent(2013, target.getOnPos(), 750)`：地面撞击事件，位置是被打者的 `getOnPos()`。
    // `levelEvent(2013, target.getOnPos(), 750)`: the ground impact at the enemy's `getOnPos()`.
    world.level_event(2013, plan.enemy_on_pos, 750);
    // 落地音效三档：目标着地且摔落 > 5 格重音，否则普通落地音；空中是挥空音。
    let fall = plan.smash_fall_distance;
    let name = impact_sound(plan.enemy_on_ground, fall);
    // `ServerLevel.playSound(null, attacker.x/y/z, sound, attacker.getSoundSource(), 1, 1)`。
    push_sound(world, plan.position, name);
    // `MaceItem.getKnockbackPower`：`(3.5 − dist) · 0.7 · (fall>5 ? 2 : 1) · (1 − 击退抗性)`，
    // 其中 `dist` 是候选到**主目标**的距离（`candidate − target`），乘数是攻击者的摔落。
    for candidate in plan.mace_targets.iter().filter(|target| !target.is_player) {
        let vector = candidate.position.subtract(plan.enemy_position);
        let Some(push) = impact_push(vector, candidate.knockback_resistance, fall) else {
            continue;
        };
        world.push_mob(candidate.id, push);
    }
}

/// `level().playSound(null, getX(), getY(), getZ(), sound, PLAYERS, 1, 1)`。
/// 用同一个临时 `World` 把声音记进效果列表，后面统一 `send_effects` 发出去，
/// 否则玩家听不到（弓箭曾经踩过这个坑）。
///
/// `level().playSound(null, ...)` recorded into the shared `World`'s effect list,
/// then drained and delivered with `send_effects`. Without that drain no client
/// hears it (the bow path hit this bug before).
fn push_sound(world: &mut World<'_>, position: Vec3, name: &str) {
    world.play_sound(
        position,
        sounds::sound_event(name),
        sounds::PLAYERS,
        1.0,
        1.0,
        false,
    );
}

/// `ServerPlayer.crit` / `magicCrit`：`ChunkSource.sendToTrackingPlayersAndSelf(this, …)`。
/// 包里的实体是要播放动画的**被打目标**，收包的人是跟踪攻击者的人加攻击者自己。
///
/// `ServerPlayer.crit` / `magicCrit`: `sendToTrackingPlayersAndSelf(this, …)`.
/// The packet names the hit target, while recipients track the attacker.
fn send_animate(region: &mut Region, attacker: PlayerId, target: i32, action: u8) {
    let frames = encode_frames(&Animate {
        entity_id: target,
        action,
    });
    if let Some(player) = region.players.get_mut(&attacker) {
        player.sync.send_to_viewers(&mut region.links, &frames);
    }
    region.links.send_frames(attacker, &frames);
}

/// 一次 `ServerLevel.sendParticles` 的参数。
///
/// One `ServerLevel.sendParticles` request.
struct ParticleSpec {
    particle: i32,
    position: Vec3,
    spread: (f32, f32, f32),
    speed: f32,
    count: i32,
}

/// `ServerLevel.sendParticles`：32 格内（按玩家所在方块中心算）每个玩家一个包。
///
/// `ServerLevel.sendParticles`: one packet per player within 32 blocks, measured
/// from the centre of the player's block.
fn send_particles(region: &mut Region, spec: ParticleSpec) {
    let mut options = Vec::new();
    write_varint(&mut options, spec.particle);
    let packet = LevelParticles {
        options: &options,
        override_limiter: false,
        always_show: false,
        x: spec.position.x,
        y: spec.position.y,
        z: spec.position.z,
        x_dist: spec.spread.0,
        y_dist: spec.spread.1,
        z_dist: spec.spread.2,
        max_speed: [spec.speed; 3],
        count: spec.count,
        randomization: Randomization::Default,
    };
    let viewers: Vec<PlayerId> = region
        .players
        .values()
        .filter(|player| {
            let block = BlockPos::containing(player.position());
            let center = Vec3::new(
                f64::from(block.x) + 0.5,
                f64::from(block.y) + 0.5,
                f64::from(block.z) + 0.5,
            );
            let dx = center.x - spec.position.x;
            let dy = center.y - spec.position.y;
            let dz = center.z - spec.position.z;
            dx * dx + dy * dy + dz * dz < 32.0 * 32.0
        })
        .map(|player| player.id)
        .collect();
    for viewer in viewers {
        region.links.send(viewer, &packet);
    }
}

/// 目标的公共信息，够距判定和附魔条件都读它。
///
/// Public target info; reach and enchantment conditions read it.
struct TargetInfo {
    position: Vec3,
    entity_type: i32,
    /// 目标本身是不是 `LivingEntity`：暴击、`causeExtraKnockback` 的击退、`setLastHurtMob` 和
    /// `damageStatsAndHearts` 看它。末影龙分体不是。
    ///
    /// Whether the target itself is a `LivingEntity`: crits, `causeExtraKnockback`'s
    /// knockback, `setLastHurtMob` and `damageStatsAndHearts` read it. A dragon part is not.
    is_living: bool,
    health: f32,
    dimensions: (f32, f32),
    /// `itemAttackInteraction` 里 `hurtEnemy` / `postHurtEnemy` 的对象，见 [`Enemy`]。
    ///
    /// The `hurtEnemy` / `postHurtEnemy` subject in `itemAttackInteraction`; see [`Enemy`].
    enemy: Option<Enemy>,
    /// 船或矿车：`hurtOrSimulate` 走 `VehicleEntity.hurtServer`。
    ///
    /// A boat or minecart: `hurtOrSimulate` runs `VehicleEntity.hurtServer`.
    vehicle: bool,
}

/// `itemAttackInteraction` 的 `enemy`：目标是 `EnderDragonPart` 时换成 `parentMob`（龙本体），
/// 再看它是不是 `LivingEntity`。活体目标就是它自己，龙的分体是龙，别的非活体没有。武器的
/// `hurtEnemy`（`ITEM_USED`、重锤下砸的冲量、落地音和范围击退）和 `postHurtEnemy`（耐久）都对它。
///
/// `itemAttackInteraction`'s `enemy`: an `EnderDragonPart` target is swapped for its
/// `parentMob` (the dragon itself), then checked for `LivingEntity`. A living target is its own
/// enemy, a dragon part has the dragon, and other non-living targets have none. The weapon's
/// `hurtEnemy` (`ITEM_USED`, the mace smash impulse, landing sound and area knockback) and
/// `postHurtEnemy` (durability) apply to it.
struct Enemy {
    id: i32,
    position: Vec3,
    dimensions: (f32, f32),
    /// `MaceItem.hurtEnemy` 选落地音效读它。 / `MaceItem.hurtEnemy` picks the landing sound.
    on_ground: bool,
    /// 重锤范围击退的 `isOwnedBy(enemy)` 用它比候选宠物。
    ///
    /// Compared by the mace area knockback's `isOwnedBy(enemy)` against candidate pets.
    uuid: [u8; 16],
    /// `getOnPos()`，重锤 `levelEvent(2013, enemy.getOnPos(), 750)` 的位置，见 [`on_pos`]。
    ///
    /// `getOnPos()`, where the mace's `levelEvent(2013, enemy.getOnPos(), 750)` goes; see
    /// [`on_pos`].
    on_pos: BlockPos,
}

/// `Entity.getOnPos()`（偏移 `1e-5`）：有 `mainSupportingBlockPos` 时就是它，没有时是
/// `(floor(x), floor(y - 1e-5), floor(z))`。脚正好踩在方块顶上时这一格是下面那块，不是
/// `BlockPos.containing(position)`。
///
/// `Entity.getOnPos()` (offset `1e-5`): the `mainSupportingBlockPos` when there is one, else
/// `(floor(x), floor(y - 1e-5), floor(z))`. Feet resting on a block top give the block below,
/// not `BlockPos.containing(position)`.
fn on_pos(position: Vec3, supporting: Option<BlockPos>) -> BlockPos {
    supporting.unwrap_or_else(|| {
        BlockPos::new(
            mth::floor(position.x),
            mth::floor(position.y - f64::from(1.0e-5_f32)),
            mth::floor(position.z),
        )
    })
}

/// 编号是某条末影龙的分体时，分体的位置和尺寸（类型按龙算，`EnderDragonPart` 的
/// `EntityType` 就是龙的）。
///
/// When the id is a dragon part: its position and size, typed as the dragon.
fn dragon_part_target(region: &Region, entity_id: i32) -> Option<TargetInfo> {
    use mc_bamboo_blocks::entity::mob::ender_dragon;
    let (owner, part) = ender_dragon::part_owner(entity_id, |owner| {
        region
            .entities
            .public_at(owner)
            .map(mc_bamboo_blocks::entity::EntityPublic::is_ender_dragon)
    })?;
    let public = region.entities.public_at(owner)?;
    let mc_bamboo_blocks::entity::KindPublic::Mob(mob) = &public.kind else {
        return None;
    };
    if public.removed {
        return None;
    }
    let bounds = mob.dragon_parts.as_ref()?[part];
    // `EnderDragonPart` 只是 `Entity`：暴击、`damageStatsAndHearts`、`setLastHurtMob` 都按非活体
    // 走；`itemAttackInteraction` 的 `hurtEnemy` 换成龙本体。
    // `EnderDragonPart` is a plain `Entity`: crits, `damageStatsAndHearts` and
    // `setLastHurtMob` take the non-living path, while `itemAttackInteraction`'s `hurtEnemy`
    // goes to the dragon itself.
    Some(TargetInfo {
        position: Vec3::new(
            (bounds.min_x + bounds.max_x) / 2.0,
            bounds.min_y,
            (bounds.min_z + bounds.max_z) / 2.0,
        ),
        entity_type: mc_bamboo_data::registries::entity_type::ENDER_DRAGON,
        is_living: false,
        health: mob.health,
        dimensions: ender_dragon::PART_SIZES[part],
        enemy: Some(Enemy {
            id: owner,
            position: public.position,
            dimensions: public.kind.dimensions(),
            on_ground: public.on_ground,
            uuid: public.uuid,
            on_pos: on_pos(public.position, supporting_block(region, owner)),
        }),
        vehicle: false,
    })
}

/// 实体表里一行的 `mainSupportingBlockPos`。
///
/// The `mainSupportingBlockPos` of a row in the entity table.
fn supporting_block(region: &Region, uid: i32) -> Option<BlockPos> {
    let row = region.entities.row_of(uid)?;
    region.entities.row_at(row)?.state.main_supporting_block
}

fn mob_target(
    public: &mc_bamboo_blocks::entity::EntityPublic,
    supporting: Option<BlockPos>,
) -> TargetInfo {
    let is_living = matches!(public.kind, mc_bamboo_blocks::entity::KindPublic::Mob(_));
    let health = match &public.kind {
        mc_bamboo_blocks::entity::KindPublic::Mob(mob) => mob.health,
        _ => 0.0,
    };
    let enemy = is_living.then(|| Enemy {
        id: public.uid,
        position: public.position,
        dimensions: public.kind.dimensions(),
        on_ground: public.on_ground,
        uuid: public.uuid,
        on_pos: on_pos(public.position, supporting),
    });
    let vehicle = matches!(
        public.kind,
        mc_bamboo_blocks::entity::KindPublic::Boat(_)
            | mc_bamboo_blocks::entity::KindPublic::Minecart(_)
    );
    TargetInfo {
        position: public.position,
        entity_type: public.kind.entity_type(),
        is_living,
        health,
        dimensions: public.kind.dimensions(),
        enemy,
        vehicle,
    }
}

/// `handleAttack` 交给 `plan_attack` 的原始输入。
///
/// The raw inputs `handleAttack` hands to `plan_attack`.
struct AttackRequest {
    id: PlayerId,
    entity_id: i32,
    held: ItemStack,
    ticker: i32,
    position: Vec3,
    yaw: f32,
    /// 自旋攻击用 `autoSpinAttackDmg` 覆盖属性攻击力；普通攻击为 `None`。
    ///
    /// An auto-spin attack overrides the attribute damage with
    /// `autoSpinAttackDmg`; `None` for an ordinary attack.
    base_damage_override: Option<f32>,
    /// `held`（`getWeaponItem`）在哪只手里，耐久扣在那里；`None` 表示已经不在手上。
    ///
    /// The hand holding `held` (`getWeaponItem`), where the wear goes; `None` when it is
    /// no longer in a hand.
    weapon_hand: Option<Hand>,
    /// 自旋撞上（`doAutoAttackOnTouch`），不是攻击包：不查主手的长矛和蓄力门槛。
    ///
    /// An auto-spin touch (`doAutoAttackOnTouch`), not an attack packet: the main-hand spear
    /// and charge gates of the packet handler do not apply.
    touch: bool,
}

/// 一次攻击算好的所有量，交给落地和发包两个阶段用。
///
/// Everything computed for one attack, shared by the landing and delivery phases.
struct AttackPlan {
    held: ItemStack,
    /// 见 [`AttackRequest`] 的同名字段。
    ///
    /// See the field of the same name on [`AttackRequest`].
    weapon_hand: Option<Hand>,
    position: Vec3,
    yaw: f32,
    s: f32,
    base_damage: f32,
    magic_boost: f32,
    total_damage: f32,
    full: bool,
    critical: bool,
    /// `causeExtraKnockback` 的力道：`getKnockback + (疾跑 ? 0.5 : 0)`。
    /// 大于 0 时才推目标、衰减攻击者速度并取消疾跑。
    ///
    /// `causeExtraKnockback`'s strength: `getKnockback + (sprint ? 0.5 : 0)`.
    /// Only positive values push the target, damp the attacker and stop sprint.
    extra_knockback: f32,
    sweep: bool,
    sweeping_ratio: f32,
    source: DamageSource,
    knockback_sound: Option<&'static str>,
    sweep_targets: Vec<SweepTarget>,
    /// 重锤下砸：武器是重锤且 `canSmashAttack` 为真。
    ///
    /// A mace smash: the weapon is a mace and `canSmashAttack` holds.
    smash: bool,
    /// 攻击时的摔落距离。风爆的 `post_attack` 条件按附魔定义读它和 [`Self::attacker_flying`]，
    /// 附魔在什么武器上都一样。
    ///
    /// The fall distance when attacking. Wind Burst's `post_attack` requirement reads it and
    /// [`Self::attacker_flying`] through the enchantment definition, on any weapon.
    smash_fall_distance: f64,
    /// `EntityFlagsPredicate.isFlying`：攻击时在滑翔或能力里在飞。
    /// `EntityFlagsPredicate.isFlying`: gliding or flying by abilities when attacking.
    attacker_flying: bool,
    /// `hurtEnemy` 对象（见 [`Enemy`]）这一刻是否着地（`MaceItem.hurtEnemy` 选落地音效读它）。
    ///
    /// Whether the `hurtEnemy` subject (see [`Enemy`]) is on the ground (the landing sound).
    enemy_on_ground: bool,
    /// `hurtEnemy` 对象的位置，`levelEvent` 的 `getOnPos` 和范围击退的距离都从它算。
    ///
    /// The `hurtEnemy` subject's position: `levelEvent`'s `getOnPos` and the knockback distances.
    enemy_position: Vec3,
    /// `hurtEnemy` 对象的 `getOnPos()`，`levelEvent(2013)` 的位置。
    ///
    /// The `hurtEnemy` subject's `getOnPos()`, where `levelEvent(2013)` goes.
    enemy_on_pos: BlockPos,
    /// 范围击退的候选，见 [`collect_mace_targets`]。
    mace_targets: Vec<MaceTarget>,
}

/// 在入站阶段用当前碰撞盒核对攻击距离，不实际扣血。
/// Sample the live attack reach check at inbound without causing damage.
#[cfg(any(test, feature = "oracle-samples"))]
pub(crate) fn check_reach(player: &Player, bounds: Aabb) -> bool {
    let feet = player.position();
    let eye = Vec3::new(feet.x, feet.y + player.eye_height(), feet.z);
    let reach = player.attributes.value(attribute::ENTITY_INTERACTION_RANGE) as f32;
    attack_range(player.inventory.held(Hand::Main), reach).is_in_range(
        eye,
        bounds,
        ATTACK_RANGE_BUFFER,
        player.game_mode == GameMode::Creative,
    )
}

/// 客户端左键攻击实体：官方 `ServerGamePacketListenerImpl.handleAttack` + `Player.attack`。
///
/// A client left-click attack, vanilla `ServerGamePacketListenerImpl.handleAttack` +
/// `Player.attack`.
pub(crate) fn on_attack(region: &mut Region, id: PlayerId, entity_id: i32) {
    attack_inner(region, id, entity_id, None);
}

/// `Player.doAutoAttackOnTouch` -> `Player.attack`：自旋攻击时官方用
/// `autoSpinAttackDmg` 作基础伤害，其余（附魔、充能、暴击、击退、横扫、音效、
/// 统计）都走同一套 `Player.attack`。
///
/// `Player.doAutoAttackOnTouch` -> `Player.attack`: during an auto-spin attack
/// vanilla uses `autoSpinAttackDmg` as the base damage; everything else runs the
/// same `Player.attack` path.
pub(crate) fn on_attack_with_base(region: &mut Region, id: PlayerId, entity_id: i32, base: f32) {
    attack_inner(region, id, entity_id, Some(base));
}

fn attack_inner(
    region: &mut Region,
    id: PlayerId,
    entity_id: i32,
    base_damage_override: Option<f32>,
) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if player.game_mode == GameMode::Spectator || player.spawn_pending.is_some() {
        return;
    }
    let position = player.position();
    let eye_height = player.eye_height();
    let yaw = player.yaw;
    let held = player.inventory.held(Hand::Main).clone();
    let ticker = player.attack_strength_ticker;
    let game_mode = player.game_mode;
    let entity_reach = player.attributes.value(attribute::ENTITY_INTERACTION_RANGE) as f32;
    let eye = Vec3::new(position.x, position.y + eye_height, position.z);
    // `Player.attack`：自旋中（`isAutoSpinAttack`）不管这一下是撞上的还是左键打的，基础伤害
    // 都是 `autoSpinAttackDmg`，武器都是 `getWeaponItem` 给的松手那把三叉戟，哪怕它在副手、
    // 主手拿着别的东西。
    // `Player.attack`: while spinning (`isAutoSpinAttack`), touched or clicked, the base damage
    // is `autoSpinAttackDmg` and the weapon is the released trident from `getWeaponItem`, even
    // in the off hand with something else in the main hand.
    let touch = base_damage_override.is_some();
    let (weapon, weapon_hand, base_damage_override) = match crate::player_auto_spin::weapon(player)
    {
        Some((weapon, hand)) => (weapon, hand, Some(player.auto_spin_attack.damage)),
        None => (held.clone(), Some(Hand::Main), base_damage_override),
    };
    if region.hook_mask & (1 << mc_bamboo_plugin::abi::PLAYER_ATTACK_ENTITY) != 0 {
        let target = region
            .entities
            .public_at(entity_id)
            .filter(|p| !p.removed)
            .map(|p| (entity_id, p.position, p.bounding_box()))
            .or_else(|| {
                let part = dragon_part_target(region, entity_id)?;
                Some((
                    part.enemy?.id,
                    part.position,
                    entity_bounds(part.position, part.dimensions),
                ))
            })
            .or_else(|| {
                let other = region.players.get(&PlayerId(entity_id))?;
                (other.id != id).then(|| (entity_id, other.position(), player_bounds(other).1))
            });
        if let Some((subject, position, bounds)) = target
            && (touch
                || region
                    .global
                    .world_border
                    .is_within_bounds_pos(BlockPos::containing(position))
                    && attack_range(&held, entity_reach).is_in_range(
                        eye,
                        bounds,
                        ATTACK_RANGE_BUFFER,
                        game_mode == GameMode::Creative,
                    ))
            && crate::plugin::attack_entity(region, id, subject)
        {
            return;
        }
    }
    if try_attack_hanging(region, id, entity_id, eye, game_mode, entity_reach, &held) {
        return;
    }
    if try_attack_interaction(
        region,
        id,
        entity_id,
        eye,
        game_mode,
        entity_reach,
        &held,
        ticker,
    ) {
        return;
    }
    if try_deflect_projectile(
        region,
        id,
        entity_id,
        eye,
        game_mode,
        entity_reach,
        &held,
        ticker,
    ) {
        return;
    }
    if try_attack_primed_tnt(
        region,
        id,
        entity_id,
        eye,
        game_mode,
        entity_reach,
        &held,
        ticker,
    ) {
        return;
    }
    let Some(target) = resolve_target(
        region,
        id,
        entity_id,
        eye,
        game_mode,
        (!touch).then_some((entity_reach, &held)),
    ) else {
        return;
    };
    // `Player.cannotAttack` → `ArmorStand.skipAttackInteraction`：盔甲架所在那一格受出生点
    // 保护（`level.mayInteract(player, blockPosition())`）时整次攻击跳过。世界边界已经在
    // `resolve_target` 里看过。
    // `Player.cannotAttack` → `ArmorStand.skipAttackInteraction`: the whole attack is
    // skipped when the armor stand's cell is spawn protected
    // (`level.mayInteract(player, blockPosition())`). `resolve_target` already checked
    // the world border.
    if target.entity_type == mc_bamboo_data::registries::entity_type::ARMOR_STAND
        && crate::spawn_protection::protects(region, id, BlockPos::containing(target.position))
    {
        return;
    }
    let request = AttackRequest {
        id,
        entity_id,
        held: weapon,
        ticker,
        position,
        yaw,
        base_damage_override,
        weapon_hand,
        touch,
    };
    let Some(plan) = plan_attack(region, &target, &request) else {
        return;
    };
    let (was_hurt, actual_damage, wind_burst) = land_attack(region, id, entity_id, &target, &plan);
    if was_hurt {
        // `PLAYER_HURT_ENTITY` 在受伤那一方的 `hurtServer` 末尾报（生物在方块层的受伤流程，
        // 玩家在 `player_hurt`），`PLAYER_KILLED_ENTITY` 在 `awardKillScore`，这里都不报。
        // `PLAYER_HURT_ENTITY` fires at the end of the victim's `hurtServer` (the block-layer
        // hurt path for mobs, `player_hurt` for players) and `PLAYER_KILLED_ENTITY` in
        // `awardKillScore`, so neither fires here.
        finish_hit(
            region,
            id,
            entity_id,
            &target,
            &plan,
            actual_damage,
            wind_burst,
        );
    }
}

/// `BlockAttachedEntity.skipAttackInteraction`：玩家左键画 / 物品展示框时直接走
/// `hurtServer`，不触发武器横扫、暴击、耐久和饥饿消耗。返回 `true` 表示已由悬挂实体接住。
///
/// `BlockAttachedEntity.skipAttackInteraction`: left-clicking a painting or item frame
/// runs `hurtServer` directly without sweep, crits, durability loss or exhaustion.
fn try_attack_hanging(
    region: &mut Region,
    id: PlayerId,
    entity_id: i32,
    eye: Vec3,
    game_mode: GameMode,
    entity_reach: f32,
    held: &ItemStack,
) -> bool {
    let Some(public) = region.entities.public_at(entity_id) else {
        return false;
    };
    let attach_pos = match &public.kind {
        mc_bamboo_blocks::entity::KindPublic::Painting(p) => p.pos,
        mc_bamboo_blocks::entity::KindPublic::ItemFrame(f) => f.pos,
        mc_bamboo_blocks::entity::KindPublic::Cushion(c) => c.pos,
        mc_bamboo_blocks::entity::KindPublic::LeashKnot { pos, .. } => *pos,
        _ => return false,
    };
    let is_cushion = matches!(
        public.kind,
        mc_bamboo_blocks::entity::KindPublic::Cushion(_)
    );
    if public.removed {
        return true;
    }
    let creative = game_mode == GameMode::Creative;
    let range = attack_range(held, entity_reach);
    // `skipAttackInteraction` 的 `level.mayInteract(player, pos)`：挂着的那一格受出生点保护
    // 或在世界边界外时这一下什么都不做。
    // `skipAttackInteraction`'s `level.mayInteract(player, pos)`: when the attached cell is
    // spawn protected or outside the world border the hit does nothing.
    if !region
        .global
        .world_border
        .is_within_bounds_pos(BlockPos::containing(public.position))
        || !region.global.world_border.is_within_bounds_pos(attach_pos)
        || crate::spawn_protection::protects(region, id, attach_pos)
        || !range.is_in_range(eye, public.bounding_box(), ATTACK_RANGE_BUFFER, creative)
    {
        return true;
    }
    // `Cushion.isBreakingDeniedFor`：不能建造的玩家（冒险模式）打不动，`hurtServer` 是假，
    // `skipAttackInteraction` 也是假，于是接着走一遍没有伤害的 `Player.attack`。
    // `Cushion.isBreakingDeniedFor`: a player who may not build (adventure) cannot
    // break it; `hurtServer` and so `skipAttackInteraction` are false, and the
    // attack continues without damage.
    if is_cushion
        && region
            .players
            .get(&id)
            .is_some_and(|player| player.game_mode == GameMode::Adventure)
    {
        let ticker = region
            .players
            .get(&id)
            .map_or(0, |player| player.attack_strength_ticker);
        attack_without_damage(region, id, held, ticker);
        return true;
    }
    let (hurt, effects) = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        let hurt = world.hurt_hanging(
            entity_id,
            mc_bamboo_blocks::entity::hanging::HangingHurt::player(creative)
                .with_source(Some(id.0)),
        );
        (hurt, world.into_effects())
    };
    interaction::send_effects(region, Some(id), &effects);
    if hurt {
        entity_sync::broadcast_swing(region, id, Hand::Main);
    } else {
        // `skipAttackInteraction` 返回 `hurtOrSimulate` 的结果：没打动（`Invulnerable`、生存打
        // 固定展示框）时它是假，`Player.attack` 接着走一遍不受伤的攻击。附魔伤害只按
        // `#sensitive_to_*` 加成，画和展示框都不在里面，和交互实体一样。
        // `skipAttackInteraction` returns the `hurtOrSimulate` result: when the hit does
        // nothing (`Invulnerable`, a survival hit on a fixed frame) it is false and
        // `Player.attack` carries on without damage. Enchanted damage only adds for
        // `#sensitive_to_*`, which holds neither paintings nor frames, as for interactions.
        let ticker = region
            .players
            .get(&id)
            .map_or(0, |player| player.attack_strength_ticker);
        attack_without_damage(region, id, held, ticker);
    }
    true
}

/// `Interaction.skipAttackInteraction`：玩家左键交互实体时记下攻击者并触发
/// `player_hurt_entity`；`response` 为假时攻击到此为止，为真时接着走一遍没有伤害的
/// `Player.attack`（`Interaction.hurtServer` 恒假）。只接住交互实体，返回 `true`。
///
/// `Interaction.skipAttackInteraction`: record the attacker and fire
/// `player_hurt_entity`; with `response` false the attack stops, otherwise it
/// continues without damage (`Interaction.hurtServer` is always false). Returns
/// `true` only for interactions.
#[allow(clippy::too_many_arguments)]
fn try_attack_interaction(
    region: &mut Region,
    id: PlayerId,
    entity_id: i32,
    eye: Vec3,
    game_mode: GameMode,
    entity_reach: f32,
    held: &ItemStack,
    ticker: i32,
) -> bool {
    let Some(public) = region.entities.public_at(entity_id) else {
        return false;
    };
    let mc_bamboo_blocks::entity::KindPublic::Decor(data) = &public.kind else {
        return false;
    };
    if data.interaction().is_none() {
        return false;
    }
    if public.removed {
        return true;
    }
    let creative = game_mode == GameMode::Creative;
    let range = attack_range(held, entity_reach);
    // `handleAttack` 的几道门：世界边界、按碰撞箱算的攻击距离、穿刺武器、`cannotAttackWithItem`。
    // The `handleAttack` gates: world border, reach to the box, piercing weapons and
    // `cannotAttackWithItem`.
    let delay = strength_delay(&region.players[&id]);
    if !region
        .global
        .world_border
        .is_within_bounds_pos(BlockPos::containing(public.position))
        || !range.is_in_range(eye, public.bounding_box(), ATTACK_RANGE_BUFFER, creative)
        || has_piercing_weapon(held)
        || cannot_attack_with_item(ticker, held, delay)
    {
        return true;
    }
    if crate::decor::record_attack(region, id, entity_id) {
        attack_without_damage(region, id, held, ticker);
    }
    true
}

/// 目标挨打却不受伤时 `Player.attack` 剩下的部分：伤害大于零才往下走；充能清零，
/// 疾跑满充能时 `PLAYER_ATTACK_KNOCKBACK`，`hurtOrSimulate` 为假于是 `PLAYER_ATTACK_NODAMAGE`。
///
/// The rest of `Player.attack` when the target takes no damage: only with positive
/// damage; the charge resets, a full-strength sprint plays
/// `PLAYER_ATTACK_KNOCKBACK`, and the failed `hurtOrSimulate` plays
/// `PLAYER_ATTACK_NODAMAGE`.
fn attack_without_damage(region: &mut Region, id: PlayerId, held: &ItemStack, ticker: i32) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let delay = strength_delay(player);
    let s = strength_scale(ticker, delay);
    let base_damage = player.attributes.value(attribute::ATTACK_DAMAGE) as f32
        * (BASE_SCALE_MIN + s * s * BASE_SCALE_SPAN);
    let magic_boost = s * damage_bonus(
        held,
        mc_bamboo_data::registries::entity_type::INTERACTION,
        region.random.source(),
    );
    // `onAttack()` → `resetOnlyAttackStrengthTicker()`。
    player.attack_strength_ticker = 0;
    if base_damage <= 0.0 && magic_boost <= 0.0 {
        return;
    }
    let knockback = player.sync.is_sprinting() && s > FULL_STRENGTH;
    let position = player.position();
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        if knockback {
            push_sound(
                &mut world,
                position,
                "minecraft:entity.player.attack.knockback",
            );
        }
        push_sound(
            &mut world,
            position,
            "minecraft:entity.player.attack.nodamage",
        );
        world.into_effects()
    };
    interaction::send_effects(region, Some(id), &effects);
}

/// 左键点燃的 TNT：`PrimedTnt` 不覆写 `isAttackable`（默认真），`handleAttack` 过了世界边界、
/// 攻击距离、穿刺武器和 `cannotAttackWithItem` 几道门就走 `Player.attack`；`PrimedTnt.hurtServer`
/// 恒假，于是充能清零、疾跑满充能放 `PLAYER_ATTACK_KNOCKBACK`、再放 `PLAYER_ATTACK_NODAMAGE`，
/// 没有饥饿、统计和击退。附魔伤害只按 `#sensitive_to_*` 加成，TNT 不在里面，和交互实体一样。
/// 返回 `true` 表示这一下已由 TNT 接住。
///
/// Left-clicking primed TNT: `PrimedTnt` keeps the default `isAttackable` (true), so once
/// `handleAttack` passes the world border, the attack reach, piercing weapons and
/// `cannotAttackWithItem` it runs `Player.attack`; `PrimedTnt.hurtServer` is always false, so the
/// charge resets, a full-strength sprint plays `PLAYER_ATTACK_KNOCKBACK`, then
/// `PLAYER_ATTACK_NODAMAGE` plays, with no exhaustion, stats or knockback. Enchanted damage only
/// adds for `#sensitive_to_*`, which holds no TNT, as for interactions. Returns `true` when the
/// TNT took the hit.
#[allow(clippy::too_many_arguments)]
fn try_attack_primed_tnt(
    region: &mut Region,
    id: PlayerId,
    entity_id: i32,
    eye: Vec3,
    game_mode: GameMode,
    entity_reach: f32,
    held: &ItemStack,
    ticker: i32,
) -> bool {
    let Some(public) = region.entities.public_at(entity_id) else {
        return false;
    };
    if !matches!(
        public.kind,
        mc_bamboo_blocks::entity::KindPublic::Tnt { .. }
    ) {
        return false;
    }
    if public.removed {
        return true;
    }
    let creative = game_mode == GameMode::Creative;
    let delay = strength_delay(&region.players[&id]);
    if !region
        .global
        .world_border
        .is_within_bounds_pos(BlockPos::containing(public.position))
        || !attack_range(held, entity_reach).is_in_range(
            eye,
            public.bounding_box(),
            ATTACK_RANGE_BUFFER,
            creative,
        )
        || has_piercing_weapon(held)
        || cannot_attack_with_item(ticker, held, delay)
    {
        return true;
    }
    attack_without_damage(region, id, held, ticker);
    true
}

/// `Player.attack` → `deflectProjectile`：`#redirectable_projectile`（大火球、两种风弹）。
/// `handleAttack` 先挡掉穿刺武器和 `cannotAttackWithItem`；`cannotAttack` 对它们为假，先
/// `onAttack()` 把充能清零，再 `AIM_DEFLECT`（速度换成玩家的视线、主人换成玩家），成功时在
/// 玩家位置放 `PLAYER_ATTACK_NODAMAGE`，不再往下走攻击。玩家的风弹 `noDeflectTicks` 没走完时
/// `WindCharge.deflect` 拒绝，`Player.attack` 接着往下走：`AbstractHurtingProjectile.hurtServer`
/// 恒假（也不 `markHurt`），于是和交互实体一样是一遍没有伤害的攻击。返回 `true` 表示这一下
/// 已经由投射物接住。
///
/// `Player.attack` → `deflectProjectile` for the `#redirectable_projectile` entities, the
/// large fireball and both wind charges. `handleAttack` first turns away piercing weapons and
/// `cannotAttackWithItem`; `cannotAttack` is false for them, so `onAttack()` resets the charge,
/// then `AIM_DEFLECT` (the player's look becomes the velocity and the player the owner) and on
/// success `PLAYER_ATTACK_NODAMAGE` at the player; the attack goes no further. While a player
/// wind charge's `noDeflectTicks` runs `WindCharge.deflect` refuses and `Player.attack` carries
/// on: `AbstractHurtingProjectile.hurtServer` is always false (with no `markHurt`), so it is an
/// attack without damage, as for interactions. Returns `true` when the projectile took the hit.
#[allow(clippy::too_many_arguments)]
fn try_deflect_projectile(
    region: &mut Region,
    id: PlayerId,
    entity_id: i32,
    eye: Vec3,
    game_mode: GameMode,
    entity_reach: f32,
    held: &ItemStack,
    ticker: i32,
) -> bool {
    let Some(public) = region.entities.public_at(entity_id) else {
        return false;
    };
    if !public.is_redirectable_projectile() {
        return false;
    }
    if public.removed {
        return true;
    }
    let creative = game_mode == GameMode::Creative;
    if !region
        .global
        .world_border
        .is_within_bounds_pos(BlockPos::containing(public.position))
        || !attack_range(held, entity_reach).is_in_range(
            eye,
            public.bounding_box(),
            ATTACK_RANGE_BUFFER,
            creative,
        )
    {
        return true;
    }
    let Some(player) = region.players.get_mut(&id) else {
        return true;
    };
    // `handleAttack`：穿刺武器和 `cannotAttackWithItem(item, 5)` 在 `Player.attack` 之前就返回。
    // `handleAttack`: piercing weapons and `cannotAttackWithItem(item, 5)` return before
    // `Player.attack`.
    if has_piercing_weapon(held) || cannot_attack_with_item(ticker, held, strength_delay(player)) {
        return true;
    }
    // `onAttack()` → `resetOnlyAttackStrengthTicker()`。
    player.attack_strength_ticker = 0;
    let look = Vec3::view_vector(player.yaw, player.pitch);
    let uuid = *player.uuid.as_bytes();
    let position = player.position();
    let (deflected, effects) = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        let deflected = world.deflect_redirectable_projectile(entity_id, id.0, uuid, look);
        if deflected {
            push_sound(
                &mut world,
                position,
                "minecraft:entity.player.attack.nodamage",
            );
        }
        (deflected, world.into_effects())
    };
    interaction::send_effects(region, Some(id), &effects);
    if !deflected {
        // 附魔伤害只按 `#sensitive_to_*` 加成，风弹不在里面，和交互实体一样。
        // Enchanted damage only adds for `#sensitive_to_*`, which holds no wind charge, as
        // for interactions.
        attack_without_damage(region, id, held, ticker);
    }
    true
}

/// `handleAttack` 的目标解析：世界边界、够距、可攻击和自己不能打自己。
/// 非法目标（掉落物 / 经验球 / 不可攻击的箭）官方断开连接，这里只忽略。
/// `reach` 是交互距离和主手物品；自旋撞上时是 `None`，`Player.attack` 本身不看世界边界和够距。
///
/// `handleAttack` target resolution: world border, reach, attackable and no
/// self-hits. Vanilla disconnects on invalid targets; we ignore them. `reach` is the
/// interaction range and main-hand item; `None` for an auto-spin touch, since
/// `Player.attack` itself checks neither the border nor the reach.
fn resolve_target(
    region: &Region,
    attacker: PlayerId,
    entity_id: i32,
    eye: Vec3,
    game_mode: GameMode,
    reach: Option<(f32, &ItemStack)>,
) -> Option<TargetInfo> {
    let creative = game_mode == GameMode::Creative;
    let in_reach = |position: Vec3, bounds: Aabb| {
        reach.is_none_or(|(entity_reach, held)| {
            region
                .global
                .world_border
                .is_within_bounds_pos(BlockPos::containing(position))
                && attack_range(held, entity_reach).is_in_range(
                    eye,
                    bounds,
                    ATTACK_RANGE_BUFFER,
                    creative,
                )
        })
    };
    if let Some(public) = region.entities.public_at(entity_id) {
        if public.removed || !is_attackable(&public.kind) {
            return None;
        }
        // `level.getWorldBorder().isWithinBounds(target.blockPosition())` 和够距。
        //
        // `level.getWorldBorder().isWithinBounds(target.blockPosition())` and the reach.
        return in_reach(public.position, public.bounding_box())
            .then(|| mob_target(public, supporting_block(region, entity_id)));
    }
    // 末影龙的分体：客户端打的是 `龙的编号 + 1 + 下标`（`level.getEntityOrPart`），够不够得着
    // 按分体自己的碰撞盒算；伤害由 `hurtServer` 交给龙按分体分派。
    // A dragon part: the client attacks `dragon id + 1 + index`; the reach uses
    // the part's own box and the damage goes to the dragon per part.
    if let Some(target) = dragon_part_target(region, entity_id) {
        let bounds = Aabb::new(
            target.position.x - f64::from(target.dimensions.0 / 2.0),
            target.position.y,
            target.position.z - f64::from(target.dimensions.0 / 2.0),
            target.position.x + f64::from(target.dimensions.0 / 2.0),
            target.position.y + f64::from(target.dimensions.1),
            target.position.z + f64::from(target.dimensions.0 / 2.0),
        );
        return in_reach(target.position, bounds).then_some(target);
    }
    let other = region.players.get(&PlayerId(entity_id))?;
    // 官方 `handleAttack` 不在选目标时判 `ServerPlayer.canHarmPlayer`（PVP 规则加
    // `doTeamsAllowDamage`）：照常走 `Player.attack`，由 `ServerPlayer.hurtServer` 拒绝，
    // 攻击者照样重置充能并播 `PLAYER_ATTACK_NODAMAGE`。
    //
    // Vanilla `handleAttack` does not check `ServerPlayer.canHarmPlayer` (the PVP rule
    // plus `doTeamsAllowDamage`) while picking the target: `Player.attack` runs as usual
    // and `ServerPlayer.hurtServer` refuses, so the attacker still resets its charge and
    // plays `PLAYER_ATTACK_NODAMAGE`.
    if entity_id == attacker.0 {
        return None;
    }
    let (dimensions, bounds) = player_bounds(other);
    in_reach(other.position(), bounds).then(|| TargetInfo {
        position: other.position(),
        entity_type: mc_bamboo_data::registries::entity_type::PLAYER,
        is_living: true,
        health: other.health.health,
        dimensions,
        enemy: Some(Enemy {
            id: entity_id,
            position: other.position(),
            dimensions,
            on_ground: other.on_ground,
            uuid: *other.uuid.as_bytes(),
            on_pos: on_pos(other.position(), other.motion.supporting_block),
        }),
        vehicle: false,
    })
}

/// 被点的玩家的宽高和碰撞盒，左键和右键的够距都按它算。
///
/// A clicked player's width, height and box; attack and interaction reach both use it.
pub(crate) fn player_bounds(player: &Player) -> ((f32, f32), Aabb) {
    // 蹲下时玩家只有 1.5 高，横扫盒和伤害指示粒子都读这个尺寸，
    // 所以从真正的包围盒取，不能写死站立尺寸。
    //
    // A crouching player is only 1.5 tall; both the sweep box and the
    // damage-indicator particle read this size, so take it from the real
    // bounding box instead of hard-coding the standing size.
    let bounds = player.bounding_box();
    let dimensions = (
        (bounds.max_x - bounds.min_x) as f32,
        (bounds.max_y - bounds.min_y) as f32,
    );
    // EntityDimensions 在 float 上算半宽，再转 double 构建碰撞盒。
    // EntityDimensions halves the float width before widening it for the box.
    (dimensions, entity_bounds(player.position(), dimensions))
}

/// 官方 `AttackRange` 里玩家攻击者读得到的几项。`mob_factor` 只对非玩家
/// 攻击者生效，玩家攻击永远走 `min/minCreative` / `max/maxCreative`。
///
/// The `AttackRange` fields a player attacker reads. `mob_factor` only applies
/// to non-player attackers, so players always use `min/minCreative` and
/// `max/maxCreative`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct AttackRange {
    min_reach: f32,
    max_reach: f32,
    min_creative_reach: f32,
    max_creative_reach: f32,
    hitbox_margin: f32,
}

impl AttackRange {
    /// `AttackRange.defaultFor(livingEntity)`：`maxReach` 和 `maxCreativeReach`
    /// 取 `ENTITY_INTERACTION_RANGE`，其余全 0。
    ///
    /// `AttackRange.defaultFor(livingEntity)`: `maxReach` and `maxCreativeReach`
    /// take `ENTITY_INTERACTION_RANGE`, everything else is 0.
    fn default_for(entity_interaction_range: f32) -> Self {
        Self {
            min_reach: 0.0,
            max_reach: entity_interaction_range,
            min_creative_reach: 0.0,
            max_creative_reach: entity_interaction_range,
            hitbox_margin: 0.0,
        }
    }

    /// `AttackRange.isInRange(attacker, AABB, extraBuffer)`：眼睛到目标碰撞盒的
    /// 距离落在 `[min − margin − buffer, max + margin + buffer]` 闭区间内。
    ///
    /// `AttackRange.isInRange(attacker, AABB, extraBuffer)`: the eye-to-box
    /// distance lies in the closed `[min − margin − buffer, max + margin + buffer]`.
    fn is_in_range(self, eye: Vec3, bounds: Aabb, buffer: f64, creative: bool) -> bool {
        let (min, max) = if creative {
            (self.min_creative_reach, self.max_creative_reach)
        } else {
            (self.min_reach, self.max_reach)
        };
        let distance = bounds.distance_to_sqr(eye).sqrt();
        let margin = f64::from(self.hitbox_margin);
        distance >= f64::from(min) - margin - buffer && distance <= f64::from(max) + margin + buffer
    }
}

/// `LivingEntity.getAttackRangeWith(weaponItem)`：武器带 `ATTACK_RANGE` 组件
/// 就用它，否则 `AttackRange.defaultFor`。
///
/// `LivingEntity.getAttackRangeWith(weaponItem)`: use the weapon's `ATTACK_RANGE`
/// component when present, otherwise `AttackRange.defaultFor`.
fn attack_range(held: &ItemStack, entity_reach: f32) -> AttackRange {
    if !held.is_empty()
        && let Ok(patch) = ComponentPatch::from_opaque(held)
        && let Some(ComponentValue::AttackRange {
            min_reach,
            max_reach,
            min_creative_reach,
            max_creative_reach,
            hitbox_margin,
            ..
        }) = defaults::resolve(held.item, &patch, kinds::ATTACK_RANGE)
    {
        return AttackRange {
            min_reach: *min_reach,
            max_reach: *max_reach,
            min_creative_reach: *min_creative_reach,
            max_creative_reach: *max_creative_reach,
            hitbox_margin: *hitbox_margin,
        };
    }
    AttackRange::default_for(entity_reach)
}

/// 目标实体的碰撞盒，官方 `Entity.makeBoundingBox(position)`：以脚底位置为中心、
/// 宽 `width` 高 `height`。
///
/// The target's collision box, vanilla `Entity.makeBoundingBox(position)`: a
/// `width × height` box centred on the feet position.
fn entity_bounds(position: Vec3, dimensions: (f32, f32)) -> Aabb {
    let half = f64::from(dimensions.0 / 2.0);
    let height = f64::from(dimensions.1);
    Aabb::new(
        position.x - half,
        position.y,
        position.z - half,
        position.x + half,
        position.y + height,
        position.z + half,
    )
}

/// `Player.attack` 的伤害算式：`s`、`baseDamage`、`magicBoost`、暴击 / 横扫 /
/// 疾跑判定，以及 `onAttack()` 重置冷却。`PIERCING_WEAPON` 和
/// `MINIMUM_ATTACK_CHARGE` 也在这一层挡下。
///
/// `Player.attack`'s damage maths: `s`, `baseDamage`, `magicBoost`, the crit /
/// sweep / sprint decisions and `onAttack()` resetting the cooldown.
/// `PIERCING_WEAPON` and `MINIMUM_ATTACK_CHARGE` gate here too.
fn plan_attack(
    region: &mut Region,
    target: &TargetInfo,
    req: &AttackRequest,
) -> Option<AttackPlan> {
    let (id, entity_id, held, ticker, position, yaw, base_damage_override) = (
        req.id,
        req.entity_id,
        &req.held,
        req.ticker,
        req.position,
        req.yaw,
        req.base_damage_override,
    );
    let delay = strength_delay(&region.players[&id]);
    // 长矛和蓄力门槛是 `handleAttack` 看主手做的，自旋撞上不经过它。
    // The spear and charge gates belong to `handleAttack` and read the main hand; an
    // auto-spin touch does not pass through it.
    let main_hand = region.players[&id].inventory.held(Hand::Main);
    if !req.touch
        && (has_piercing_weapon(main_hand) || cannot_attack_with_item(ticker, main_hand, delay))
    {
        return None;
    }
    let s = strength_scale(ticker, delay);
    // `Item.getAttackDamageBonus` 只有重锤覆写（下砸加伤），其余物品（含剑）默认
    // 返回 0。它在 `baseDamageScaleFactor` 之后、暴击之前加，不乘 `s`。
    //
    // Only `MaceItem` overrides `Item.getAttackDamageBonus` (smash damage);
    // every other item (swords included) returns 0. It is added after
    // `baseDamageScaleFactor` and before the crit, and is not scaled by `s`.
    let base_damage_0 = base_damage_override.unwrap_or_else(|| {
        region.players[&id]
            .attributes
            .value(attribute::ATTACK_DAMAGE) as f32
    });
    let magic_boost = s * damage_bonus(held, target.entity_type, region.random.source());
    let mut base_damage = base_damage_0 * (BASE_SCALE_MIN + s * s * BASE_SCALE_SPAN);
    // `onAttack()` → `resetOnlyAttackStrengthTicker()`。
    if let Some(player) = region.players.get_mut(&id) {
        player.attack_strength_ticker = 0;
    }
    // `Player.attack` 在 `baseDamage > 0 || magicBoost > 0` 之外整段跳过：不 hurt、
    // 不发包，连 `nodamage` 音都不播。正常路径 `ATTACK_DAMAGE` 基值 1.0 让
    // `baseDamage >= 0.2`，这道门槛只在伤害被减到 0 时生效。
    //
    // `Player.attack` skips everything outside `baseDamage > 0 || magicBoost > 0`:
    // no hurt, no packets, not even the `nodamage` sound. The base
    // `ATTACK_DAMAGE` of 1.0 keeps `baseDamage >= 0.2`, so this only matters when
    // damage is reduced to zero.
    if base_damage <= 0.0 && magic_boost <= 0.0 {
        return None;
    }
    let player = &region.players[&id];
    let full = s > FULL_STRENGTH;
    let sprinting = player.sync.is_sprinting();
    let knockback_attack = sprinting && full;
    // 疾跑满充能的 `PLAYER_ATTACK_KNOCKBACK` 音效在伤害之前播。
    //
    // The full-strength sprint `PLAYER_ATTACK_KNOCKBACK` sound precedes damage.
    let knockback_sound = knockback_attack.then_some("minecraft:entity.player.attack.knockback");
    // `getKnockback(target, damageSource) + (knockbackAttack ? 0.5 : 0)`：
    // `Player.attack` 把它传给 `causeExtraKnockback`，这里先算好给落地阶段用。
    //
    // `getKnockback(target, damageSource) + (knockbackAttack ? 0.5 : 0)`:
    // `Player.attack` passes it to `causeExtraKnockback`; computed here for the
    // landing phase.
    let extra_knockback = attack_knockback_amount(player, held, region.random.source())
        + if knockback_attack { 0.5 } else { 0.0 };
    // `weapon.getItem().getAttackDamageBonus(target, baseDamage, damageSource)`：
    // 重锤下砸加伤（含致密），在暴击前加。
    // `MaceItem` 的 `getAttackDamageBonus` / `getItemDamageSource` / `hurtEnemy` 只在武器
    // 是重锤时才被调到：剑从高处跳下来打不算下砸。
    // `MaceItem`'s `getAttackDamageBonus` / `getItemDamageSource` / `hurtEnemy` only run when
    // the weapon is a mace: a sword hit after a drop is not a smash.
    let smash_fall = can_smash_attack(player);
    let smash = smash_fall && held.item == mc_bamboo_data::items::MACE;
    let smash_fall_distance = player.motion.fall_distance;
    if smash {
        base_damage += mace_attack_damage_bonus(
            held,
            smash_fall_distance,
            &mut level_draw(region.random.source()),
        );
    }
    let critical = full && {
        let blocks = crate::player_move::PlayerBlocks::new(&region.chunks, &region.block_entities);
        can_critical(player, &blocks, target.is_living)
    };
    if critical {
        base_damage *= CRIT_MULTIPLIER;
    }
    let total_damage = base_damage + magic_boost;
    // `isSweepAttack` 看的是主手（`getItemInHand(MAIN_HAND)`），不是 `getWeaponItem`。
    // `isSweepAttack` reads the main hand (`getItemInHand(MAIN_HAND)`), not `getWeaponItem`.
    let sweep = is_sweep_attack(
        player,
        player.inventory.held(Hand::Main),
        full,
        critical,
        knockback_attack,
    );
    let sweep_ratio = sweeping_ratio(player);
    // 横扫的候选来自实体表，要在借用 `block_level()` 之前取好。
    //
    // Sweep candidates come from the entity store, collected before `block_level()`.
    let sweep_targets = if sweep {
        collect_sweep_targets(region, id, entity_id, target, position)
    } else {
        Vec::new()
    };
    // 重锤范围击退候选同样要在借用 `block_level()` 之前取好。
    let mace_targets = match &target.enemy {
        Some(enemy) if smash => collect_mace_targets(region, id, enemy),
        _ => Vec::new(),
    };
    let creative = player_is_creative(region, id);
    let mut source = DamageSource::player(id.0, position, creative);
    // 打中之后 `itemAttackInteraction` 跑 `doPostAttackEffectsWithItemSource`；打玩家的伤害
    // 延后落地，由落地的一方看它补跑被打者一侧。
    // After a hit `itemAttackInteraction` runs `doPostAttackEffectsWithItemSource`; a hit on a
    // player lands later and whoever lands it reads this to run the victim side.
    source.post_attack = PostAttack::OnHurt;
    if !held.is_empty()
        && let Ok(weapon) = u16::try_from(held.item)
    {
        source = source.with_weapon(weapon);
    }
    // `getSecondsToDisableBlocking`：武器（`getWeaponItem`）就是 `getActiveItem()`（没在用
    // 物品时是主手，否则是在用的那只手）时，它的 `weapon` 组件能打掉对方举起的盾。
    // `getSecondsToDisableBlocking`: when the weapon (`getWeaponItem`) is `getActiveItem()`
    // (the main hand when nothing is in use, else the hand in use), its `weapon` component
    // can knock a raised shield down.
    let active_hand = if active_is_off_hand(&region.players[&id]) {
        Hand::Off
    } else {
        Hand::Main
    };
    source.disable_blocking_seconds = if req.weapon_hand == Some(active_hand) {
        mc_bamboo_blocks::shield::weapon_disable_seconds(held)
    } else {
        0.0
    };
    // `MaceItem.getItemDamageSource`：下砸时伤害类型换成 `minecraft:mace_smash`。
    if smash {
        source.kind = mc_bamboo_blocks::entity::mob::DamageKind::Mace;
    }
    // 附魔的 `armor_effectiveness`（原版破甲每级 -0.15），受击路径把它加进护甲减伤比例。
    let offset = armor_effectiveness(
        held,
        target.entity_type,
        source.kind,
        region.random.source(),
    );
    if offset != 0.0 {
        source = source.with_armor_effectiveness(offset);
    }
    Some(AttackPlan {
        held: held.clone(),
        weapon_hand: req.weapon_hand,
        position,
        yaw,
        s,
        base_damage,
        magic_boost,
        total_damage,
        full,
        critical,
        extra_knockback,
        sweep,
        sweeping_ratio: sweep_ratio,
        source,
        knockback_sound,
        sweep_targets,
        smash,
        smash_fall_distance,
        attacker_flying: player.sync.is_fall_flying() || player.abilities().flying,
        enemy_on_ground: target.enemy.as_ref().is_some_and(|enemy| enemy.on_ground),
        enemy_position: target
            .enemy
            .as_ref()
            .map_or(target.position, |enemy| enemy.position),
        enemy_on_pos: target
            .enemy
            .as_ref()
            .map_or(BlockPos::containing(target.position), |enemy| enemy.on_pos),
        mace_targets,
    })
}

/// 一次 `World` 里按官方顺序做完 `hurtOrSimulate`、额外击退、横扫、攻击后效果，
/// 再把所有效果（含攻击音效）一次 `send_effects` 发出去。
///
/// One `World` runs `hurtOrSimulate`, extra knockback, sweeping and post-attack
/// effects in vanilla order; all effects (attack sounds included) are then
/// delivered by a single `send_effects`.
fn land_attack(
    region: &mut Region,
    id: PlayerId,
    entity_id: i32,
    target: &TargetInfo,
    plan: &AttackPlan,
) -> (bool, f32, Option<WindBurst>) {
    let hits_player = player_target(region, entity_id);
    let harmable = !hits_player || can_harm_player(region, id, entity_id);
    // 官方在 `hurtOrSimulate` 之前记下目标的旧速度，最后用
    // `ServerPlayer.syncVelocity` 那一支把服务端速度改回去，只把新速度发给客户端。
    //
    // Vanilla captures the target's old velocity before `hurtOrSimulate` and,
    // through the `ServerPlayer.syncVelocity` branch, puts the server-side
    // velocity back afterwards; only the client is told the new one.
    let old_target_movement = if hits_player
        && harmable
        && let Some(player) = region.players.get_mut(&PlayerId(entity_id))
        && !plan.source.kind.no_impact()
        && (player.health.damage_cooldown <= 10 || plan.source.kind.bypasses_cooldown())
    {
        let old = (
            player.motion.delta,
            player.on_ground,
            player.motion.travel_active,
        );
        (player.motion.delta, player.on_ground) =
            crate::player_move::melee_motion(&region.chunks, player);
        Some(old)
    } else {
        None
    };
    // 风爆打到的方块数和被推开的玩家，先在这个块里算出来。
    // The wind burst's block count and pushed players are computed in this block.
    let mut wind_burst = None;
    let sweep_hooks = (plan.sweep
        && region.hook_mask & (1 << mc_bamboo_plugin::abi::PLAYER_ATTACK_ENTITY) != 0)
        .then(|| {
            region
                .plugins
                .as_ref()
                .map(|p| (p.bridge.clone(), region.dim))
        })
        .flatten();
    let hit = {
        // 格挡和无敌帧要在决定是否触发后续攻击效果之前结算。
        // Resolve shields and invulnerability before applying hit effects.
        let (mut level, ticks, _) = region.split_level(hits_player);
        let mut world = World::new(&mut level, ticks);
        if let Some(name) = plan.knockback_sound {
            push_sound(&mut world, plan.position, name);
        }
        let hit = if hits_player {
            harmable && hurt_player_target(&mut world, entity_id, plan.source, plan.total_damage)
        } else if target.vehicle {
            world.hurt_vehicle_directly(entity_id, &plan.source, plan.total_damage)
        } else {
            world.hurt_mob(entity_id, plan.source, plan.total_damage)
        };
        if hit {
            if target.is_living && old_target_movement.is_none() {
                apply_extra_knockback(
                    &mut world,
                    entity_id,
                    plan.extra_knockback,
                    plan.yaw,
                    hits_player,
                    (plan.source.attacker, plan.total_damage, true),
                );
            } else if !target.is_living {
                push_non_living(&mut world, entity_id, plan.extra_knockback, plan.yaw);
            }
            if plan.sweep {
                let spec = SweepSpec {
                    held: &plan.held,
                    base_damage: plan.base_damage,
                    sweeping_ratio: plan.sweeping_ratio,
                    s: plan.s,
                    player_position: plan.position,
                    creative: plan.source.creative_player,
                    yaw: plan.yaw,
                };
                do_sweep(
                    &mut world,
                    id,
                    &plan.sweep_targets,
                    &spec,
                    sweep_hooks.as_ref(),
                );
            }
            // `attackVisualEffects`：暴击音 + CRITICAL_HIT 动画，或 strong/weak 音；
            // 附魔加成 > 0 时再发 MAGIC_CRITICAL_HIT 动画。
            //
            // `attackVisualEffects`: crit sound + animation, or strong/weak sound;
            // a positive magic boost also sends the MAGIC_CRITICAL_HIT animation.
            if plan.critical {
                push_sound(
                    &mut world,
                    plan.position,
                    "minecraft:entity.player.attack.crit",
                );
            } else if !plan.sweep {
                push_sound(
                    &mut world,
                    plan.position,
                    if plan.full {
                        "minecraft:entity.player.attack.strong"
                    } else {
                        "minecraft:entity.player.attack.weak"
                    },
                );
            }
            if plan.sweep {
                push_sound(
                    &mut world,
                    plan.position,
                    "minecraft:entity.player.attack.sweep",
                );
            }
            // `itemAttackInteraction` 里的 `hurtEnemy`：重锤下砸的范围击退和落地音（打龙的分体时
            // 对龙本体）。
            // `hurtEnemy` in `itemAttackInteraction`: the mace smash's area knockback and landing
            // sound (on the dragon itself for a dragon part).
            if plan.smash && target.enemy.is_some() {
                mace_smash_effects(&mut world, plan);
            }
            // `doPostAttackEffectsWithItemSource`：先是被打者一侧（荆棘），再是武器上的风爆、
            // 火焰附加、节肢杀手。
            // `doPostAttackEffectsWithItemSource`: the victim side (Thorns) first, then the
            // weapon's Wind Burst, Fire Aspect and Bane of Arthropods.
            victim_post_attack(&mut world, entity_id, hits_player, &plan.source);
            // 风爆 `wind_burst`：post_attack 的 explode，对攻击者生效。需求是
            // `direct_attacker !is_flying && fall_distance >= 1.5`（下砸才有）。
            // `doPostAttackEffectsWithItemSource` 对非生物目标也跑，打船照样炸。
            // `doPostAttackEffectsWithItemSource` runs for non-living targets too, so a smash
            // on a boat bursts as well.
            let attacker = mc_bamboo_blocks::enchantment::attack::Attacker {
                entity_type: mc_bamboo_data::registries::entity_type::PLAYER,
                position: [plan.position.x, plan.position.y, plan.position.z],
                on_ground: false,
                flying: plan.attacker_flying,
                fall_distance: plan.smash_fall_distance,
            };
            let struck = mc_bamboo_blocks::enchantment::attack::Struck::of_type(target.entity_type);
            let explosion = mc_bamboo_blocks::enchantment::attack::attacker_explosion(
                &plan.held,
                Some(&struck),
                plan.source.kind,
                &attacker,
                &mut level_draw(world.random()),
            );
            if let Some(explosion) = explosion {
                // `ExplodeEffect.apply`：中心是受影响实体的位置加 `offset`。
                // `ExplodeEffect.apply`: the centre is the affected entity's position plus `offset`.
                let [dx, dy, dz] = explosion.offset;
                let center = plan.position.add(Vec3::new(dx, dy, dz));
                let (block_count, hit_players, is_small) =
                    world.explode_enchantment(center, &explosion, &plan.source);
                wind_burst = Some(WindBurst {
                    center,
                    explosion,
                    is_small,
                    block_count,
                    hit_players,
                });
            }
            post_attack_effects(
                &mut world,
                entity_id,
                &plan.held,
                target.entity_type,
                hits_player,
                plan.source.attacker,
            );
        } else {
            push_sound(
                &mut world,
                plan.position,
                "minecraft:entity.player.attack.nodamage",
            );
        }
        let effects = world.drain_effects();
        interaction::send_effects(region, Some(id), &effects);
        hit
    };
    // MaceItem 直接给被推开的玩家发速度，Entity.push 另标记旁观者同步。
    // MaceItem sends directly to pushed players. Entity.push also requests observer updates.
    if hit && plan.smash && target.enemy.is_some() {
        for candidate in plan.mace_targets.iter().filter(|target| target.is_player) {
            let vector = candidate.position.subtract(plan.enemy_position);
            let Some(push) = impact_push(
                vector,
                candidate.knockback_resistance,
                plan.smash_fall_distance,
            ) else {
                continue;
            };
            let id = PlayerId(candidate.id);
            let Some(player) = region.players.get_mut(&id) else {
                continue;
            };
            let (velocity, grounded) = crate::player_move::melee_motion(&region.chunks, player);
            player.on_ground = grounded;
            player.motion.delta = velocity.add(push);
            player.motion.travel_active = true;
            player.sync.needs_sync = true;
            region.links.send(
                id,
                &SetEntityMotion {
                    entity_id: id.0,
                    movement: player.motion.delta,
                },
            );
        }
    }
    if let Some((old, grounded, travel_active)) = old_target_movement
        && let Some(player) = region.players.get_mut(&PlayerId(entity_id))
    {
        // 即使没有额外击退，markHurt 也要求把默认击退发给受击者。
        // markHurt sends the victim the default knockback even without an extra impulse.
        if hit && std::mem::take(&mut player.sync.sync_velocity) {
            if plan.extra_knockback > 0.0 {
                crate::player_hurt::apply_player_knockback(
                    &region.entities.hooks,
                    player,
                    f64::from(plan.extra_knockback),
                    knockback_direction(plan.yaw),
                );
            }
            region.links.send(
                PlayerId(entity_id),
                &SetEntityMotion {
                    entity_id,
                    movement: player.motion.delta,
                },
            );
        }
        player.motion.delta = old;
        player.motion.travel_active = travel_active;
        player.on_ground = grounded;
    }
    // 风爆的爆炸包和攻击者自己弹起来的那一下速度，交给 `finish_hit` 在
    // 重锤下砸冲量（`set_entity_motion`）之后发。
    (
        hit,
        damage_taken(region, entity_id, target.health),
        wind_burst,
    )
}

/// 命中之后：衰减攻击者速度 / 取消疾跑、暴击 / 附魔暴击动画、横扫 / 伤害指示
/// 粒子、`DAMAGE_DEALT` 统计、武器耐久、`lastHurtMob`、饥饿消耗和挥手。
///
/// After a hit: attacker velocity damp / sprint cancel, crit / magic-crit
/// animations, sweep / damage-indicator particles, the `DAMAGE_DEALT` stat,
/// weapon durability, `lastHurtMob`, exhaustion and the swing.
fn finish_hit(
    region: &mut Region,
    id: PlayerId,
    entity_id: i32,
    target: &TargetInfo,
    plan: &AttackPlan,
    actual_damage: f32,
    wind_burst: Option<WindBurst>,
) {
    // `Player.causeExtraKnockback` 在命中之后衰减攻击者速度并取消疾跑，
    // 力道大于 0 才做；它和伤害、横扫、动画的先后顺序不影响后面读到的状态。
    //
    // `Player.causeExtraKnockback` damps the attacker and stops sprint after a
    // landed hit, only when its strength is positive; its exact position among
    // damage, sweep and animations does not change any state read afterwards.
    if plan.extra_knockback > 0.0 {
        damp_attacker(region, id);
    }
    if plan.critical {
        send_animate(region, id, entity_id, Animate::CRITICAL_HIT);
    }
    if plan.magic_boost > 0.0 {
        send_animate(region, id, entity_id, Animate::MAGIC_CRITICAL_HIT);
    }
    let center_y = target.position.y + f64::from(target.dimensions.1) * 0.5;
    let indicator = Vec3::new(target.position.x, center_y, target.position.z);
    if plan.sweep {
        let radians = f64::from(plan.yaw * (std::f32::consts::PI / 180.0));
        let dx = -mth::sin(radians);
        let dz = mth::cos(radians);
        let player_center = player_center_y(region, id);
        send_particles(
            region,
            ParticleSpec {
                particle: particle_type::SWEEP_ATTACK,
                position: Vec3::new(
                    plan.position.x + f64::from(dx),
                    player_center,
                    plan.position.z + f64::from(dz),
                ),
                spread: (dx, 0.0, dz),
                speed: 0.0,
                count: 0,
            },
        );
    }
    // `Player.damageStatsAndHearts`：先 `awardStat(DAMAGE_DEALT, round(实际伤害 × 10))`，
    // 再按 `actualDamage > 2` 发伤害指示粒子。统计只在会话内累计（不写 stats 文件）。
    // 整段只对 `LivingEntity`：打船、矿车、末影水晶不记 0 也不标脏。
    //
    // `Player.damageStatsAndHearts`: first `awardStat(DAMAGE_DEALT, round(actual
    // damage × 10))`, then the damage-indicator particles when `actualDamage > 2`.
    // The stat accumulates for this session only (no stats file). The whole method is
    // for a `LivingEntity` only: hitting a boat, minecart or end crystal awards nothing,
    // not even a dirty 0.
    if target.is_living {
        item_use_stats::award_damage_dealt(region, id, (actual_damage * 10.0).round() as i32);
    }
    if target.is_living && actual_damage > 2.0 {
        let count = (actual_damage * 0.5) as i32;
        send_particles(
            region,
            ParticleSpec {
                particle: particle_type::DAMAGE_INDICATOR,
                position: indicator,
                spread: (0.1, 0.0, 0.1),
                speed: 0.2,
                count,
            },
        );
    }
    // `itemAttackInteraction` → `ItemStack.hurtEnemy`：带 `WEAPON` 组件的
    // 武器除了扣耐久，还给攻击者记一次 `Stats.ITEM_USED.get(item)`。
    //
    // `itemAttackInteraction` → `ItemStack.hurtEnemy`: a weapon with the
    // `WEAPON` component also awards one `Stats.ITEM_USED.get(item)`.
    if target.enemy.is_some() && weapon_component(&plan.held) {
        item_use_stats::award(region, id, plan.held.item);
    }
    // `itemAttackInteraction`：`postHurtEnemy` 扣武器的耐久（打龙的分体时对象是龙本体，
    // 照样扣）。
    //
    // `itemAttackInteraction`: `postHurtEnemy` wears the weapon (on the dragon itself for a
    // dragon part, so it still costs).
    // 自旋时是松手那把三叉戟所在的手（见 [`crate::player_auto_spin::weapon`]）。
    // While spinning it is the hand holding the released trident.
    if target.enemy.is_some()
        && let Some(hand) = plan.weapon_hand
    {
        wear_weapon(region, id, hand, &plan.held);
    }
    // 打中之后记 `lastHurtMob`，加 0.1 饥饿消耗（pending，tick 末尾 flush），挥手。
    //
    // After a hit: record `lastHurtMob`, add 0.1 exhaustion (pending, flushed
    // at tick end) and swing.
    if let Some(player) = region.players.get_mut(&id) {
        let now = player.entity_ticks;
        player
            .combat_memory
            .set_last_hurt_mob(target.is_living.then_some(entity_id), now);
        let sync = player.health_sync.rebase_food(player);
        player.health_sync = sync;
    }
    // `MaceItem.hurtEnemy` 的下砸竖直速度和 `postHurtEnemy` 的摔落清零：
    // 命中之后把攻击者的竖直速度设成下砸冲量、摔落距离归零，并像官方那样给
    // 攻击者自己补一个 `set_entity_motion`（`ServerPlayer` 的 `connection.send`）。
    if plan.smash
        && target.enemy.is_some()
        && let Some(player) = region.players.get_mut(&id)
    {
        player.motion.fall_distance = 0.0;
        let movement = Vec3 {
            y: SMASH_IMPULSE_Y,
            ..player.motion.delta
        };
        if let Some(movement) =
            crate::player_hurt::accepted_velocity(&region.entities.hooks, player, movement)
        {
            player.carried_save.start_impulse(player.position(), true);
            player.motion.delta = movement;
            player.motion.travel_active = true;
            let packet = encode_frames(&SetEntityMotion {
                entity_id: id.0,
                movement,
            });
            region.links.send_frames(id, &packet);
        }
    }
    // 下砸速度包先发，风爆再给所有命中的玩家叠加冲量。
    // Send the smash velocity first, then apply Wind Burst to every affected player.
    if let Some(burst) = wind_burst {
        interaction::apply_explosion_hits(region, &burst.hit_players, None);
        send_wind_burst_explode(region, &burst);
    }
    player_exhaustion::add_in(region, id, ATTACK_EXHAUSTION);
    entity_sync::broadcast_swing(region, id, Hand::Main);
}

/// `ItemStack.has(DataComponents.WEAPON)`：官方 `hurtEnemy` 只有带这个组件的
/// 武器才记 `ITEM_USED`，空手 / 其它物品不记。
///
/// `ItemStack.has(DataComponents.WEAPON)`: vanilla `hurtEnemy` awards
/// `ITEM_USED` only for stacks with this component.
fn weapon_component(held: &ItemStack) -> bool {
    weapon_damage_per_attack(held).is_some()
}

/// `Weapon.itemDamagePerAttack`：剑、矛、三叉戟和重锤 1 点，斧、镐、锹、锄 2 点；钓鱼竿、
/// 弓、剪刀和打火石这些没有 `WEAPON` 组件的物品是 `None`。
///
/// `Weapon.itemDamagePerAttack`: one point for swords, spears, tridents and maces, two for axes,
/// pickaxes, shovels and hoes, and `None` for items without the `WEAPON` component such as
/// fishing rods, bows, shears and flint and steel.
fn weapon_damage_per_attack(held: &ItemStack) -> Option<i32> {
    if held.is_empty() {
        return None;
    }
    match defaults::resolve(held.item, &held.patch(), kinds::WEAPON) {
        Some(ComponentValue::Weapon {
            item_damage_per_attack,
            ..
        }) => Some(*item_damage_per_attack),
        _ => None,
    }
}

/// `ItemStack.postHurtEnemy`：打中生物之后扣 `hand` 里武器的耐久。没有 `WEAPON` 组件的不扣。
///
/// `ItemStack.postHurtEnemy`: wear the weapon in `hand` after it hit a living entity. Nothing
/// without the `WEAPON` component.
fn wear_weapon(region: &mut Region, id: PlayerId, hand: Hand, held: &ItemStack) {
    let Some(amount) = weapon_damage_per_attack(held).filter(|amount| *amount > 0) else {
        return;
    };
    durability::run(region, id, hand, |region| {
        let (mut level, ticks) = region.block_level();
        let world = World::new(&mut level, ticks);
        mc_bamboo_blocks::durability::hurt_hand(&world, hand, amount);
    });
}

fn player_is_creative(region: &Region, id: PlayerId) -> bool {
    region
        .players
        .get(&id)
        .is_some_and(|player| player.game_mode == GameMode::Creative)
}

/// `ServerPlayer.canHarmPlayer`：PVP 开着，并且 `doTeamsAllowDamage` 放行（不是同队，
/// 或者队伍许友军伤害）。
///
/// `ServerPlayer.canHarmPlayer`: PVP is on and `doTeamsAllowDamage` agrees (not
/// teammates, or the team allows friendly fire).
fn can_harm_player(region: &Region, attacker: PlayerId, target: i32) -> bool {
    let (Some(attacker), Some(target)) = (
        region.players.get(&attacker),
        region.players.get(&PlayerId(target)),
    ) else {
        return false;
    };
    region.global.rules.bool(gamerules::PVP)
        && region
            .global
            .scoreboard
            .holders_allow_damage(&attacker.name, &target.name)
}

fn player_target(region: &Region, entity_id: i32) -> bool {
    region.players.contains_key(&PlayerId(entity_id))
}

/// 玩家打玩家走 `hurt_player_from_mob` 的同一条精确落地路径。
///
/// Player-on-player damage uses the same precise `hurt_player_from_mob` path.
/// `getActiveItem()` 是副手那件：正在用的物品在副手。
///
/// `getActiveItem()` is the off-hand stack: the item in use is in the off hand.
fn active_is_off_hand(player: &crate::player::Player) -> bool {
    player
        .weapon_use
        .as_ref()
        .map(|using| using.hand)
        .or(player.use_item.as_ref().map(|using| using.hand))
        == Some(Hand::Off)
}

fn hurt_player_target(
    world: &mut World<'_>,
    entity_id: i32,
    source: DamageSource,
    amount: f32,
) -> bool {
    world.hurt_player_from_mob(entity_id, source, amount, None)
}

fn damage_taken(region: &Region, entity_id: i32, old_health: f32) -> f32 {
    if player_target(region, entity_id) {
        return region
            .players
            .get(&PlayerId(entity_id))
            .map_or(0.0, |p| (old_health - p.health.health).max(0.0));
    }
    region
        .entities
        .public_at(entity_id)
        .map(|public| match &public.kind {
            mc_bamboo_blocks::entity::KindPublic::Mob(mob) => (old_health - mob.health).max(0.0),
            _ => 0.0,
        })
        .unwrap_or(0.0)
}

fn player_center_y(region: &Region, id: PlayerId) -> f64 {
    let Some(player) = region.players.get(&id) else {
        return 0.0;
    };
    // `Entity.getY(0.5)` = `position.y + getBbHeight() * 0.5`：`getBbHeight` 是
    // float，这一点 `1.8F * 0.5` 的舍入必须保留，否则高度少一位、粒子位置对不上。
    //
    // `Entity.getY(0.5)` is `position.y + getBbHeight() * 0.5`; `getBbHeight` is
    // a float, so the rounding of `1.8F * 0.5` must be kept or the particle
    // position differs in the last bits.
    let box3d = player.bounding_box();
    let height = (box3d.max_y - box3d.min_y) as f32;
    player.position().y + f64::from(height * 0.5)
}

/// 由通常的玩家攻击流程结算的实体类型。船、矿车和末影水晶不是生物，`Player.attack` 照样走完
/// 整条路：击退音、`hurtOrSimulate`、`causeExtraKnockback`（非生物走 `push`）、横扫、攻击音和
/// 附魔暴击动画、`doPostAttackEffectsWithItemSource`、0.1 饥饿；没打进去放 `nodamage`。
/// `damageStatsAndHearts`、`hurtEnemy` 和耐久只对生物。
///
/// Entity kinds handled by the normal player attack path. Boats, minecarts and end crystals are
/// not living, yet `Player.attack` runs its whole path on them: the knockback sound,
/// `hurtOrSimulate`, `causeExtraKnockback` (a `push` for non-living targets), the sweep, the
/// attack sounds and magic-crit animation, `doPostAttackEffectsWithItemSource` and 0.1
/// exhaustion, or `nodamage` when the hit fails. `damageStatsAndHearts`, `hurtEnemy` and
/// durability are for living targets only.
fn is_attackable(kind: &mc_bamboo_blocks::entity::KindPublic) -> bool {
    matches!(
        kind,
        mc_bamboo_blocks::entity::KindPublic::Mob(_)
            | mc_bamboo_blocks::entity::KindPublic::ShulkerBullet(_)
            | mc_bamboo_blocks::entity::KindPublic::Boat(_)
            | mc_bamboo_blocks::entity::KindPublic::Minecart(_)
            | mc_bamboo_blocks::entity::KindPublic::EndCrystal(_)
    )
}

/// `Player.causeExtraKnockback` 对生物目标的那一下 `LivingEntity.knockback`：
/// 默认受伤击退之外的第二下，用攻击者朝向，力道是已经算好的
/// `getKnockback + (疾跑 ? 0.5 : 0)`；非生物目标（载具、末影水晶、潜影弹）改走
/// [`push_non_living`]。攻击者自己的速度衰减和取消疾跑见 [`damp_attacker`]，在命中之后
/// 单独落地。
///
/// The `LivingEntity.knockback` that `Player.causeExtraKnockback` applies to a
/// mob target: a second push along the attacker's facing with the precomputed
/// `getKnockback + (sprint ? 0.5 : 0)`; a non-living target (vehicle, end crystal, shulker
/// bullet) takes [`push_non_living`] instead. The attacker's own velocity damp and
/// sprint cancellation land separately in [`damp_attacker`] after the hit.
///
/// `hit` 是 `causeExtraKnockback` 透传给 `LivingEntity.knockback` 的攻击者、伤害量和
/// `extra`（`attack` 和第二下刺击为真，第一下 0.4 的刺击为假），只有吞了方块的硫磺方块怪读。
///
/// `hit` is the attacker, damage and `extra` flag that `causeExtraKnockback` passes on to
/// `LivingEntity.knockback` (true for `attack` and the second stab push, false for the first
/// 0.4 stab push); only a sulfur cube holding a block reads them.
fn apply_extra_knockback(
    world: &mut World<'_>,
    entity_id: i32,
    amount: f32,
    yaw: f32,
    is_player: bool,
    (attacker, damage, extra): (Option<i32>, f32, bool),
) {
    if amount <= 0.0 {
        return;
    }
    let (dx, dz) = knockback_direction(yaw);
    if is_player {
        world.knock_back_player(entity_id, f64::from(amount), (dx, dz));
    } else {
        world.knockback_mob_from(
            entity_id,
            f64::from(amount),
            (dx, dz),
            attacker,
            damage,
            extra,
        );
    }
}

fn knockback_direction(yaw: f32) -> (f64, f64) {
    let radians = f64::from(yaw * (std::f32::consts::PI / 180.0));
    (f64::from(mth::sin(radians)), -f64::from(mth::cos(radians)))
}

/// `Player.causeExtraKnockback` 的收尾：`setDeltaMovement(×0.6, 1.0, ×0.6)`
/// 和 `setSprinting(false)`，只在 `knockbackAmount > 0` 的命中之后做。
///
/// The tail of `Player.causeExtraKnockback`: `setDeltaMovement(×0.6, 1.0, ×0.6)`
/// and `setSprinting(false)`, done only after a hit whose knockback is positive.
fn damp_attacker(region: &mut Region, id: PlayerId) {
    entity_sync::set_sprinting(region, id, false);
    if let Some(player) = region.players.get_mut(&id) {
        player.motion.delta = player.motion.delta.multiply(0.6, 1.0, 0.6);
    }
}

/// 横扫的一个候选。
///
/// One sweeping candidate.
struct SweepTarget {
    id: i32,
    entity_type: i32,
    is_player: bool,
}

/// `Player.doSweepAttack` 的候选：主目标的整个碰撞盒 inflate(1, 0.25, 1) 与
/// 候选自己的碰撞盒相交、距玩家小于 3 格的其它 `LivingEntity`（玩家也算，
/// 攻击者和主目标不算）。玩家排在生物的后面，因为玩家不在实体表里。
///
/// `Player.doSweepAttack` candidates: other `LivingEntity`s whose own collision
/// box intersects the main target's box inflated by (1, 0.25, 1) and that are
/// within 3 blocks of the player (players included, the attacker and the main
/// target excluded). Players come after mobs because they are not in the entity
/// store.
fn collect_sweep_targets(
    region: &Region,
    attacker: PlayerId,
    main_target: i32,
    target: &TargetInfo,
    player_position: Vec3,
) -> Vec<SweepTarget> {
    let area = entity_bounds(target.position, target.dimensions).inflate(1.0, 0.25, 1.0);
    let within_reach = |position: Vec3| {
        (position.x - player_position.x).powi(2)
            + (position.y - player_position.y).powi(2)
            + (position.z - player_position.z).powi(2)
            < 9.0
    };
    // `this.isAlliedTo(candidate)` 的两份事实：攻击者的队伍和 UUID。
    // The attacker's team and UUID behind `this.isAlliedTo(candidate)`.
    let attacker_player = region.players.get(&attacker);
    let attacker_team =
        attacker_player.and_then(|player| region.global.scoreboard.team_index_of(&player.name));
    let attacker_uuid = attacker_player.map(|player| *player.uuid.as_bytes());
    let mut out: Vec<SweepTarget> = Vec::new();
    region
        .entities
        .for_each_row_by_home_section(area, None, &mut |row| {
            let public = &row.public;
            let mc_bamboo_blocks::entity::KindPublic::Mob(mob) = &public.kind else {
                return;
            };
            if public.removed
                || public.uid == main_target
                || public.uid == attacker.0
                // `!(entity instanceof ArmorStand armorStand && armorStand.isMarker())`。
                || (mob.mob_type == MobType::ArmorStand && mob.armor_stand.is_marker())
                || !within_reach(public.position)
            {
                return;
            }
            // `!this.isAlliedTo(entity)`：同队，或攻击者驯服的宠物（`considersEntityAsAlly`）；
            // 驯服动物自己没队时用主人的队。
            // `!this.isAlliedTo(entity)`: the same team, or a pet the attacker tamed
            // (`considersEntityAsAlly`); a tamed animal without a team uses its owner's.
            let tame = mob.tame_flags & mc_bamboo_blocks::entity::mob::tame::FLAG_TAME != 0;
            let candidate_team = mob_team_index(region, &public.uuid, mob, tame);
            if (attacker_team.is_some() && candidate_team == attacker_team)
                || (tame && mob.owner == attacker_uuid)
            {
                return;
            }
            out.push(SweepTarget {
                id: public.uid,
                entity_type: public.kind.entity_type(),
                is_player: false,
            });
        });
    // `getEntitiesOfClass(LivingEntity.class, ...)` 也包含玩家，同队的照样跳过。
    //
    // `getEntitiesOfClass(LivingEntity.class, ...)` includes players too; teammates are
    // skipped the same way.
    for player in region.players.values() {
        let bounds = player.bounding_box();
        let position = player.position();
        if player.id == attacker
            || player.id.0 == main_target
            || (attacker_team.is_some()
                && region.global.scoreboard.team_index_of(&player.name) == attacker_team)
            || !area.intersects_coords(
                bounds.min_x,
                bounds.min_y,
                bounds.min_z,
                bounds.max_x,
                bounds.max_y,
                bounds.max_z,
            )
            || !within_reach(position)
        {
            continue;
        }
        out.push(SweepTarget {
            id: player.id.0,
            entity_type: mc_bamboo_data::registries::entity_type::PLAYER,
            is_player: true,
        });
    }
    out
}

/// `do_sweep` 的固定参数。
///
/// The fixed parameters of `do_sweep`.
struct SweepSpec<'a> {
    held: &'a ItemStack,
    base_damage: f32,
    sweeping_ratio: f32,
    s: f32,
    player_position: Vec3,
    /// 官方 `doSweepAttack` 复用 `Player.attack` 的同一个 `damageSource`，
    /// 其 `isCreativePlayer()` 动态取攻击者能力；这里把主攻击那一份的
    /// `creative_player` 透传过来，创造模式攻击者才能绕过目标的受伤无敌帧。
    ///
    /// Vanilla `doSweepAttack` reuses the same `damageSource` from `Player.attack`,
    /// whose `isCreativePlayer()` reads the attacker's abilities dynamically; pass
    /// the main attack's `creative_player` through so a creative attacker bypasses
    /// the target's temporary invulnerability here too.
    creative: bool,
    yaw: f32,
}

/// `Player.doSweepAttack`：给候选生物各打 `getEnchantedDamage(1 + ratio ×
/// baseDamage) × s` 点，命中后按攻击者朝向追加 0.4 击退，再补一次攻击后附魔
/// 效果（火焰附加 / 节肢杀手）。
///
/// `Player.doSweepAttack`: hit each candidate with
/// `getEnchantedDamage(1 + ratio × baseDamage) × s`, knock back 0.4 along the
/// attacker's facing, then apply the post-attack enchantment effects
/// (Fire Aspect / Bane of Arthropods) to that target too.
fn do_sweep(
    world: &mut World<'_>,
    attacker: PlayerId,
    nearby: &[SweepTarget],
    spec: &SweepSpec<'_>,
    hooks: Option<&(
        std::sync::Arc<crate::plugin::EntityBridge>,
        mc_bamboo_core::DimId,
    )>,
) {
    let sweep_base = 1.0 + spec.sweeping_ratio * spec.base_damage;
    let radians = f64::from(spec.yaw * (std::f32::consts::PI / 180.0));
    let dx = mth::sin(radians);
    let dz = -mth::cos(radians);
    for target in nearby {
        if let Some((hooks, dim)) = hooks
            && let Some(subject) = world.subject_of(target.id)
            && hooks.sweep_attack(*dim, attacker, subject)
        {
            continue;
        }
        let enchanted =
            (sweep_base + damage_bonus(spec.held, target.entity_type, world.random())) * spec.s;
        let mut source = DamageSource::player(attacker.0, spec.player_position, spec.creative);
        source.post_attack = PostAttack::OnHurt;
        if !spec.held.is_empty()
            && let Ok(weapon) = u16::try_from(spec.held.item)
        {
            source = source.with_weapon(weapon);
        }
        let hurt = if target.is_player {
            world.hurt_player_from_mob(target.id, source, enchanted, None)
        } else {
            world.hurt_mob(target.id, source, enchanted)
        };
        if hurt {
            if target.is_player {
                world.knock_back_player(
                    target.id,
                    f64::from(0.4_f32),
                    (f64::from(dx), f64::from(dz)),
                );
            } else {
                world.knockback_mob_from(
                    target.id,
                    f64::from(0.4_f32),
                    (f64::from(dx), f64::from(dz)),
                    source.attacker,
                    enchanted,
                    false,
                );
            }
            // 官方 `doSweepAttack` 对每个打中的 nearby 也调一次 `doPostAttackEffects`。
            // Vanilla `doSweepAttack` also calls `doPostAttackEffects` on each hurt nearby.
            victim_post_attack(world, target.id, target.is_player, &source);
            post_attack_effects(
                world,
                target.id,
                spec.held,
                target.entity_type,
                target.is_player,
                source.attacker,
            );
        }
    }
}

/// `doPostAttackEffects` 的被打者一侧：被打生物装备上的荆棘反打这名玩家（玩家受伤延后成
/// 效果，这一批效果发出时落地）。被打的是玩家时伤害已经延后，这一刻读不到装备，落地时由效果
/// 阶段补跑。
///
/// The victim side of `doPostAttackEffects`: Thorns on the hit mob's equipment hits this
/// player back (the player's hurt is deferred as an effect and lands when this batch is sent).
/// A hit player was deferred and cannot be read now; the effect phase runs it on landing.
fn victim_post_attack(world: &mut World<'_>, target: i32, is_player: bool, source: &DamageSource) {
    let victim = if is_player {
        Victim::Player(target)
    } else {
        Victim::Mob(target)
    };
    post_attack::after_world_hit(world, None, victim, source);
}

// ===== 长矛穿刺（PiercingWeapon） =====

/// `piercing_weapon` 组件里读出来的几样。
struct PiercingSpec {
    deals_knockback: bool,
    _dismounts: bool,
    sound: Option<String>,
    hit_sound: Option<String>,
}

/// 穿刺命中的目标是哪一类：`Player.stabAttack` 对 `LivingEntity`、载具和依附实体各走一条路。
///
/// Which kind of target a stab hit: `Player.stabAttack` takes a different path for a
/// `LivingEntity`, a vehicle and a block-attached entity.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SpearTarget {
    /// 生物或玩家。 / A mob or a player.
    Living,
    /// 船或矿车：`VehicleEntity.hurtServer`。 / A boat or minecart.
    Vehicle,
    /// 画、展示框、拴绳结或坐垫（`BlockAttachedEntity`）。`may_interact` 是
    /// `level.mayInteract(player, pos)`：边界内且不受出生点保护。
    ///
    /// A painting, item frame, leash knot or cushion (`BlockAttachedEntity`).
    /// `may_interact` is `level.mayInteract(player, pos)`: inside the border and not spawn
    /// protected.
    Attached { may_interact: bool, cushion: bool },
    /// 末影水晶或潜影弹：`EndCrystal.hurtServer` 挨打就炸、`ShulkerBullet.hurtServer` 挨打就碎，
    /// 都不是生物。
    ///
    /// An end crystal or a shulker bullet: `EndCrystal.hurtServer` blows it up and
    /// `ShulkerBullet.hurtServer` breaks it on any hit; neither is a `LivingEntity`.
    Fragile,
    /// 点燃的 TNT：`hurtServer` 恒假，带击退时 `Entity.push` 照样算命中。
    ///
    /// Primed TNT: `hurtServer` is always false, and a knockback `Entity.push` still counts as
    /// a hit.
    Inert,
    /// 下落方块：`FallingBlockEntity.isAttackable()` 假，`stabAttack` 一开头的 `cannotAttack`
    /// 就返回假，不受伤（也不 `markHurt`）、不被推、不算命中。
    ///
    /// A falling block: `FallingBlockEntity.isAttackable()` is false, so `cannotAttack` at the
    /// top of `stabAttack` returns false; no hurt (not even `markHurt`), no push, no hit.
    Unattackable,
    /// 交互实体：`skipAttackInteraction` 记下攻击，`response` 为假时到此为止；
    /// `hurtServer` 恒假，带击退时 `push` 照样算命中。
    ///
    /// An interaction: `skipAttackInteraction` records the attack and stops when `response`
    /// is false; `hurtServer` is always false, and a knockback `push` still counts as a hit.
    Interaction { response: bool },
    /// `#redirectable_projectile`（大火球、风弹）：带击退时 `deflectProjectile` 把它打回去，
    /// 算命中但不做攻击收尾；玩家的风弹 `noDeflectTicks` 没走完时打不回去，
    /// `AbstractWindCharge.push` 是空的，击退照样算命中、走收尾。不带击退时
    /// `AbstractHurtingProjectile.hurtServer` 恒假，`stabAttack` 返回假，什么都不发生。
    ///
    /// A `#redirectable_projectile` (large fireball, wind charge): with knockback
    /// `deflectProjectile` sends it back, which counts as a hit without the attack tail; a
    /// player wind charge still in its `noDeflectTicks` refuses, `AbstractWindCharge.push` does
    /// nothing, and the knockback counts as a hit with the tail. Without knockback
    /// `AbstractHurtingProjectile.hurtServer` is always false, `stabAttack` returns false and
    /// nothing happens.
    Redirectable,
    /// 末影龙的分体（编号 = 龙的编号 + 1 + 下标）。龙本身 `isPickable` 假，矛刺到的是分体；
    /// `EnderDragonPart.hurtServer` 交给龙按分体分派伤害，击退是分体自己的 `Entity.push`
    /// （分体不 tick，看不出来）。它不是 `LivingEntity`，但 `itemAttackInteraction` 把
    /// `hurtEnemy` 换成龙本体，照样扣耐久、记 `ITEM_USED`。
    ///
    /// An ender dragon part (id = the dragon's id + 1 + index). The dragon itself is not
    /// pickable, so the spear meets its parts; `EnderDragonPart.hurtServer` hands the damage to
    /// the dragon per part, and the knockback is the part's own `Entity.push` (parts do not
    /// tick, so nothing shows). It is no `LivingEntity`, yet `itemAttackInteraction` swaps
    /// `hurtEnemy` to the dragon itself, which still spends durability and awards `ITEM_USED`.
    ///
    /// 只有穿刺（`PiercingWeapon.attack`）这样打分体；蓄力冲刺（`KineticWeapon.damageEntities`）
    /// 先把分体换成 `parentMob`，按活体打龙本身，见 [`kinetic_target`]。
    ///
    /// Only the stab (`PiercingWeapon.attack`) hits parts like this; the charge
    /// (`KineticWeapon.damageEntities`) swaps a part for its `parentMob` first and hits the
    /// dragon itself as a living target, see [`kinetic_target`].
    DragonPart,
}

/// 一次穿刺命中的目标。
#[derive(Clone, Copy)]
struct SpearHit {
    id: i32,
    entity_type: i32,
    is_player: bool,
    /// 命中前的血量，`damageStatsAndHearts` 用它算 `DAMAGE_DEALT` 统计。
    health: f32,
    target: SpearTarget,
}

/// 把 `sound` / `hit_sound` 的 `Holder` 换成注册表名字。
fn spear_sound_name(
    sound: &Option<Holder<mc_bamboo_protocol::components::value::SoundEvent>>,
) -> Option<String> {
    match sound {
        Some(Holder::Id(id)) => Some(SOUND_EVENTS[*id as usize].name.to_string()),
        Some(Holder::Inline(sound)) => Some(sound.location.clone()),
        None => None,
    }
}

/// `ItemStack.get(PIERCING_WEAPON)`。
fn piercing_spec(held: &ItemStack) -> Option<PiercingSpec> {
    if held.is_empty() {
        return None;
    }
    let Ok(patch) = ComponentPatch::from_opaque(held) else {
        return None;
    };
    match defaults::resolve(held.item, &patch, kinds::PIERCING_WEAPON) {
        Some(ComponentValue::PiercingWeapon {
            deals_knockback,
            dismounts,
            sound,
            hit_sound,
        }) => Some(PiercingSpec {
            deals_knockback: *deals_knockback,
            _dismounts: *dismounts,
            sound: spear_sound_name(sound),
            hit_sound: spear_sound_name(hit_sound),
        }),
        _ => None,
    }
}

/// 长矛一次刺击的射线参数，`on_stab` 开头读玩家算好。
struct StabSetup {
    held: ItemStack,
    spec: PiercingSpec,
    position: Vec3,
    eye: Vec3,
    look: Vec3,
    min_point: Vec3,
    max_point: Vec3,
    margin: f32,
    creative: bool,
    yaw: f32,
    pitch: f32,
    base_damage: f32,
    /// `attack_knockback_amount(player, held)`，第二个 `causeExtraKnockback` 的力道。
    knockback: f32,
    s: f32,
    crouching: bool,
    fall_distance: f64,
    /// 刺的人的 UUID，载具伤害来源要。 / The attacker's UUID, for the vehicle damage source.
    uuid: [u8; 16],
}

/// `PlayerActionKind::Stab` 的分发：`handlePlayerAction` 的 STAB 分支 →
/// `PiercingWeapon.attack(player, MAINHAND)`。
///
/// The `PlayerActionKind::Stab` dispatch: the STAB arm of `handlePlayerAction`
/// → `PiercingWeapon.attack(player, MAINHAND)`.
pub(crate) fn on_stab(region: &mut Region, id: PlayerId) {
    let Some(setup) = stab_setup(region, id) else {
        return;
    };
    let mut hits = spear_hits(region, id, &setup);
    if region.hook_mask & (1 << mc_bamboo_plugin::abi::PLAYER_ATTACK_ENTITY) != 0 {
        hits.retain(|hit| !crate::plugin::attack_entity(region, id, hit.id));
    }
    // `cannotAttack` → `Interaction.skipAttackInteraction`：记下攻击者、触发
    // `PLAYER_HURT_ENTITY`，返回值是 `!response`。只碰交互实体自己和进度，提前按目标顺序做。
    // `cannotAttack` → `Interaction.skipAttackInteraction`: record the attacker and fire
    // `PLAYER_HURT_ENTITY`, returning `!response`. It only touches the interaction and
    // advancements, so it runs ahead in target order.
    for hit in &mut hits {
        if let SpearTarget::Interaction { response } = &mut hit.target {
            *response = crate::decor::record_attack(region, id, hit.id);
        }
    }
    let mut hit_targets = Vec::new();
    // `PiercingWeapon.attack` 的 `hit |= stabAttack(...)`：打回去的火球也算，但不进收尾。
    // `PiercingWeapon.attack`'s `hit |= stabAttack(...)`: a deflected fireball counts too but
    // skips the attack tail.
    let mut any_hit = false;
    // `causeExtraKnockback` 每推一下（力道大于零）攻击者自己 `×0.6` 并停止疾跑。
    // Each `causeExtraKnockback` with a positive strength damps the attacker by 0.6 and
    // stops its sprint.
    let mut damps = 0;
    let adventure = region
        .players
        .get(&id)
        .is_some_and(|player| player.game_mode == GameMode::Adventure);
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        for target in &hits {
            let knockback = setup.spec.deals_knockback;
            let landed = match target.target {
                SpearTarget::Living => stab_hit(&mut world, id, &setup, target),
                SpearTarget::Vehicle | SpearTarget::Fragile | SpearTarget::DragonPart => {
                    // 不在用物品：`magicBoost × s`、`base × baseDamageScaleFactor`。
                    // Not using an item: `magicBoost × s`, `base × baseDamageScaleFactor`.
                    let magic =
                        damage_bonus(&setup.held, target.entity_type, world.random()) * setup.s;
                    let base =
                        setup.base_damage * (BASE_SCALE_MIN + setup.s * setup.s * BASE_SCALE_SPAN);
                    stab_vehicle(
                        &mut world,
                        id,
                        &setup,
                        target,
                        Some(base + magic),
                        knockback,
                    )
                }
                // `Interaction.hurtServer` 恒假；击退走 `Entity.push`。
                // `Interaction.hurtServer` is always false; the knockback is `Entity.push`.
                SpearTarget::Interaction { response } => {
                    stab_unhurtable(&mut world, &setup, target.id, response && knockback, true)
                }
                SpearTarget::Inert => {
                    stab_unhurtable(&mut world, &setup, target.id, knockback, true)
                }
                SpearTarget::Unattackable => false,
                SpearTarget::Redirectable => {
                    match stab_redirectable(&mut world, id, &setup, target.id, knockback) {
                        Some(landed) => landed,
                        None => {
                            any_hit = true;
                            continue;
                        }
                    }
                }
                SpearTarget::Attached {
                    may_interact,
                    cushion,
                } => stab_attached(
                    &mut world,
                    id,
                    &setup,
                    target,
                    (may_interact, cushion && adventure),
                    knockback,
                ),
            };
            if landed {
                if setup.spec.deals_knockback {
                    damps += 1 + usize::from(setup.knockback > 0.0);
                }
                any_hit = true;
                hit_targets.push(*target);
            }
        }
        // `makeHitSound` / `makeSound`：命中才发 `hit_sound`，`sound` 恒发。
        if any_hit && let Some(name) = &setup.spec.hit_sound {
            push_sound(&mut world, setup.position, name);
        }
        if let Some(name) = &setup.spec.sound {
            push_sound(&mut world, setup.position, name);
        }
        world.drain_effects()
    };
    interaction::send_effects(region, Some(id), &effects);
    for _ in 0..damps {
        damp_attacker(region, id);
    }
    // `onAttack()`：重置攻击冷却。
    if let Some(player) = region.players.get_mut(&id) {
        player.attack_strength_ticker = 0;
    }
    // `itemAttackInteraction` 的耐久 / 统计 / `lastHurtMob` / 饥饿。
    finish_stab(region, id, &setup, &hit_targets);
    // `postPiercingAttack()`：突进附魔 `lunge` 的前冲、耐久、饥饿和音效。
    post_piercing_attack(region, id, &setup);
    // `swingAndResetAttackStrength(MAIN_HAND, swingAnim, false)`：`swingAnim` 是
    // 武器 `attack_animation` 组件给的动画（长矛是 `stab` + 对应时长），不是缺省挥手。
    let (animation, duration) = attack_swing(&setup.held);
    entity_sync::broadcast_swing_with(region, id, Hand::Main, animation, duration);
}

/// `handlePlayerAction` STAB 分支的读玩家部分，也把 `PiercingWeapon.attack`
/// 的 `baseDamage`、`range` 和射线参数算好。
fn stab_setup(region: &Region, id: PlayerId) -> Option<StabSetup> {
    let player = region.players.get(&id)?;
    if player.game_mode == GameMode::Spectator || player.spawn_pending.is_some() {
        return None;
    }
    let held = player.inventory.held(Hand::Main).clone();
    let delay = strength_delay(player);
    if !has_piercing_weapon(&held)
        || cannot_attack_with_item(player.attack_strength_ticker, &held, delay)
    {
        return None;
    }
    let spec = piercing_spec(&held)?;
    let position = player.position();
    let eye_height = player.eye_height();
    let eye = Vec3::new(position.x, position.y + eye_height, position.z);
    let look = Vec3::view_vector(player.yaw, player.pitch);
    let entity_reach = player.attributes.value(attribute::ENTITY_INTERACTION_RANGE) as f32;
    let range = attack_range(&held, entity_reach);
    let creative = player.game_mode == GameMode::Creative;
    let (min_reach, max_reach) = if creative {
        (range.min_creative_reach, range.max_creative_reach)
    } else {
        (range.min_reach, range.max_reach)
    };
    // `getHitEntitiesAlong` 的两端：实体射线从 `min_point`（`effectiveMinRange`）开始，到
    // `max_point`（`effectiveMaxRange + max(0, look · knownMovement)`）或先碰到的方块为止。
    // Both ends of `getHitEntitiesAlong`: the entity ray runs from `min_point`
    // (`effectiveMinRange`) to `max_point` or the first block in the way, so nothing closer than
    // the minimum range is hit.
    let movement = player.motion.known_movement;
    let speed = look.x * movement.x + look.y * movement.y + look.z * movement.z;
    let min_point = eye.add(look.scale(f64::from(min_reach)));
    let max_point = eye.add(look.scale(f64::from(max_reach) + speed.max(0.0)));
    let knockback = attack_knockback_amount(player, &held, region.random.source());
    Some(StabSetup {
        held,
        spec,
        position,
        eye,
        look,
        min_point,
        max_point,
        margin: range.hitbox_margin,
        creative,
        yaw: player.yaw,
        pitch: player.pitch,
        base_damage: player.attributes.value(attribute::ATTACK_DAMAGE) as f32,
        knockback,
        s: strength_scale(player.attack_strength_ticker, delay),
        crouching: player.sync.is_crouching(),
        fall_distance: player.motion.fall_distance,
        uuid: *player.uuid.as_bytes(),
    })
}

/// 长矛攻击者的 `CollisionContext.of(entity)`。
fn spear_collision_context(setup: &StabSetup) -> CollisionContext {
    CollisionContext::Entity(EntityContext {
        fall_distance: setup.fall_distance,
        bottom: setup.position.y,
        falling_block: false,
        descending: setup.crouching,
        placement: false,
        powder_snow_walkable: false,
        stands_on_lava: false,
    })
}

/// `ProjectileUtil.getManyEntityHitResult` 对单个候选包围盒的命中判定（含
/// `b8` 的「眼在盒内」和 `hitbox_margin` 的膨胀盒擦边分支）。
fn spear_clip_hit(
    view: &dyn mc_bamboo_blocks::entity::ctx::BlockView,
    bb: Aabb,
    from: Vec3,
    to: Vec3,
    context: CollisionContext,
    margin: f64,
) -> bool {
    if bb.contains(from.x, from.y, from.z) {
        return true;
    }
    if clip_entity(bb, from, to).is_some() {
        return true;
    }
    if margin <= 0.0 {
        return false;
    }
    let Some(outside) = clip_entity(bb.inflated(margin), from, to) else {
        return false;
    };
    let center = bb.center();
    let inside =
        clip_including_border(view, outside, center, context).map_or(center, |hit| hit.location);
    clip_entity(bb, outside, inside).is_some()
}

/// `ProjectileUtil.getHitEntitiesAlong`：先方块裁剪，再在 `min_point` 起、
/// `hitbox_margin` 厚、向 `max_point` 展开的搜索盒里收命中目标。候选在
/// `block_level` 借期之间收集，逐目标遮挡判定在借期里做。
fn spear_hits(region: &mut Region, id: PlayerId, setup: &StabSetup) -> Vec<SpearHit> {
    let margin = f64::from(setup.margin);
    // 方块裁剪：`to2` 是最远点，被方块截断时提前。
    let mut to2 = setup.max_point;
    {
        let context = spear_collision_context(setup);
        let (mut level, ticks) = region.block_level();
        let world = World::new(&mut level, ticks);
        if let Some(hit) = clip_including_border(&world, setup.eye, to2, context) {
            to2 = hit.location;
            if setup.eye.distance_to_sqr(to2) < setup.eye.distance_to_sqr(setup.min_point) {
                return Vec::new();
            }
        }
    }
    // 搜索盒：`AABB.ofSize(min_point, margin).expandTowards(to2 - min_point).inflate(1)`。
    let half = margin / 2.0;
    let area = Aabb::new(
        setup.min_point.x - half,
        setup.min_point.y - half,
        setup.min_point.z - half,
        setup.min_point.x + half,
        setup.min_point.y + half,
        setup.min_point.z + half,
    );
    let expand = to2.subtract(setup.min_point);
    let area = area
        .expanded_towards(expand.x, expand.y, expand.z)
        .inflated(1.0);
    // 候选收集（不借 `block_level`）。`PiercingWeapon.canHitEntity`：活着、不是
    // `Invulnerable`、`canBeHitByProjectile`（生物、船、矿车和依附实体都 `isPickable`），
    // 而且和刺的人不在同一棵骑乘树上（`isPassengerOfSameVehicle`）。
    // Candidates, collected without borrowing `block_level`. `PiercingWeapon.canHitEntity`:
    // alive, not `Invulnerable`, `canBeHitByProjectile` (mobs, boats, minecarts and
    // block-attached entities are all `isPickable`), and not in the attacker's riding tree
    // (`isPassengerOfSameVehicle`).
    use mc_bamboo_blocks::entity::{KindPublic, KindState};
    let root_of = |uid: i32, vehicle: Option<i32>| {
        vehicle.map_or(uid, |vehicle| crate::riding::root_vehicle(region, vehicle))
    };
    let attacker_root = root_of(
        id.0,
        region
            .players
            .get(&id)
            .and_then(|player| player.riding.vehicle),
    );
    let mut candidates: Vec<(Aabb, SpearHit, Option<BlockPos>)> = Vec::new();
    let mut parts = Vec::new();
    region
        .entities
        .for_each_row_by_home_section(area, None, &mut |row| {
            let public = &row.public;
            if public.removed {
                return;
            }
            // 依附实体的 `mayInteract` 先占位，借完实体表再补。
            // An attached entity's `mayInteract` is a placeholder until the table borrow ends.
            let attached = |cushion| SpearTarget::Attached {
                may_interact: false,
                cushion,
            };
            // `Level.getEntities` 把末影龙的分体排在别的实体后面；龙本身 `isPickable` 假。
            // `Level.getEntities` lists dragon parts after the other entities; the dragon
            // itself is not pickable.
            if let KindPublic::Mob(mob) = &public.kind
                && let Some(boxes) = &mob.dragon_parts
            {
                for (index, bb) in boxes.iter().enumerate() {
                    if bb.intersects(area) {
                        parts.push((
                            *bb,
                            SpearHit {
                                id: public.uid + 1 + index as i32,
                                entity_type: public.kind.entity_type(),
                                is_player: false,
                                health: 0.0,
                                target: SpearTarget::DragonPart,
                            },
                            None,
                        ));
                    }
                }
                return;
            }
            let (target, health, attach_pos) = match (&public.kind, &row.state.kind) {
                (KindPublic::Mob(mob), _) if mob.health > 0.0 => {
                    (SpearTarget::Living, mob.health, None)
                }
                (_, KindState::Boat(boat)) if !boat.invulnerable => {
                    (SpearTarget::Vehicle, 0.0, None)
                }
                (_, KindState::Minecart(cart)) if !cart.invulnerable => {
                    (SpearTarget::Vehicle, 0.0, None)
                }
                (_, KindState::Painting(painting)) if !painting.invulnerable => {
                    (attached(false), 0.0, Some(painting.pos))
                }
                (_, KindState::ItemFrame(frame)) if !frame.invulnerable => {
                    (attached(false), 0.0, Some(frame.pos))
                }
                (KindPublic::LeashKnot { pos, invulnerable }, _) if !invulnerable => {
                    (attached(false), 0.0, Some(*pos))
                }
                (KindPublic::Cushion(seat), _) if !seat.base.invulnerable => {
                    (attached(true), 0.0, Some(seat.pos))
                }
                (KindPublic::EndCrystal(crystal), _) if !crystal.invulnerable => {
                    (SpearTarget::Fragile, 0.0, None)
                }
                // 潜影弹、点燃的 TNT 和下落方块 `isPickable`；`Invulnerable` 的照
                // `isInvulnerableToPiercingWeapon` 穿过去。
                // Shulker bullets, primed TNT and falling blocks are pickable; invulnerable
                // ones are passed through by `isInvulnerableToPiercingWeapon`.
                (_, KindState::ShulkerBullet(bullet)) if !bullet.invulnerable => {
                    (SpearTarget::Fragile, 0.0, None)
                }
                (
                    _,
                    KindState::Tnt {
                        invulnerable: false,
                        ..
                    },
                ) => (SpearTarget::Inert, 0.0, None),
                (_, KindState::FallingBlock(falling)) if !falling.invulnerable => {
                    (SpearTarget::Unattackable, 0.0, None)
                }
                (_, KindState::WindCharge(charge)) if charge.invulnerable => return,
                (_, KindState::LargeFireball(fireball)) if fireball.core.invulnerable => return,
                // `canHitEntity` 先放行交互实体（它的 `canBeHitByProjectile` 是假）。
                // `canHitEntity` lets interactions through first (their `canBeHitByProjectile`
                // is false).
                (KindPublic::Decor(data), _)
                    if data.interaction().is_some() && !data.base.invulnerable =>
                {
                    (SpearTarget::Interaction { response: false }, 0.0, None)
                }
                // `Projectile.isPickable` 只认 `#redirectable_projectile`（大火球、风弹）。
                // `Projectile.isPickable` only holds for `#redirectable_projectile` (large
                // fireballs and wind charges).
                _ if public.is_redirectable_projectile() => (SpearTarget::Redirectable, 0.0, None),
                _ => return,
            };
            if root_of(public.uid, public.vehicle) == attacker_root {
                return;
            }
            candidates.push((
                public.bounding_box(),
                SpearHit {
                    id: public.uid,
                    entity_type: public.kind.entity_type(),
                    is_player: false,
                    health,
                    target,
                },
                attach_pos,
            ));
        });
    // `Level.mayInteract(player, pos)`：挂着的那一格在世界边界内、不受出生点保护。
    // `Level.mayInteract(player, pos)`: the attached cell is inside the border and not spawn
    // protected.
    for (_, hit, attach_pos) in &mut candidates {
        if let (Some(pos), SpearTarget::Attached { may_interact, .. }) =
            (*attach_pos, &mut hit.target)
        {
            *may_interact = region.global.world_border.is_within_bounds_pos(pos)
                && !crate::spawn_protection::protects(region, id, pos);
        }
    }
    // `PiercingWeapon.canHitEntity`：目标和刺的人都是玩家、而 `canHarmPlayer` 为假
    // （PVP 关着，或者同队且不许友军伤害）时，射线直接穿过，不算命中。
    // `PiercingWeapon.canHitEntity`: when both are players and `canHarmPlayer` is false
    // (PVP off, or teammates without friendly fire) the ray passes through.
    for player in region.players.values() {
        if player.id.0 == 0
            || player.absent()
            || player.health.health <= 0.0
            || !can_harm_player(region, id, player.id.0)
            || root_of(player.id.0, player.riding.vehicle) == attacker_root
        {
            continue;
        }
        let bb = player.bounding_box();
        if bb.intersects(area) {
            candidates.push((
                bb,
                SpearHit {
                    id: player.id.0,
                    entity_type: mc_bamboo_data::registries::entity_type::PLAYER,
                    is_player: true,
                    health: player.health.health,
                    target: SpearTarget::Living,
                },
                None,
            ));
        }
    }
    candidates.append(&mut parts);
    // 逐目标命中判定（借 `block_level` 做遮挡）。
    let context = spear_collision_context(setup);
    let mut hits = Vec::new();
    let (mut level, ticks) = region.block_level();
    let world = World::new(&mut level, ticks);
    for (bb, hit, _) in candidates {
        if spear_clip_hit(&world, bb, setup.min_point, to2, context, margin) {
            hits.push(hit);
        }
    }
    hits
}

/// 单目标 `Player.stabAttack`：伤害、两下击退和攻击后附魔效果。命中后的动画、
/// 耐久、统计和饥饿在 [`finish_stab`] 里统一收尾。击退不看伤没伤到；伤到或者带击退都算
/// 命中（返回真），攻击后附魔效果只在伤到时跑。
///
/// One `Player.stabAttack` on a living target: the damage, both knockbacks and the
/// post-attack enchantment effects; [`finish_stab`] does the rest. The knockback does not
/// depend on the hurt; a hurt or a knockback counts as a hit (returns true), and the
/// post-attack effects only run on a hurt.
fn stab_hit(
    world: &mut World<'_>,
    attacker: PlayerId,
    setup: &StabSetup,
    target: &SpearHit,
) -> bool {
    let magic = damage_bonus(&setup.held, target.entity_type, world.random());
    // 长矛挥击不是「正在使用」，所以 `magicBoost *= s`、`base *= baseDamageScaleFactor`。
    let magic_boost = magic * setup.s;
    let base = setup.base_damage * (BASE_SCALE_MIN + setup.s * setup.s * BASE_SCALE_SPAN);
    let total = base + magic_boost;
    let mut source = DamageSource::player(attacker.0, setup.position, setup.creative);
    source.kind = mc_bamboo_blocks::entity::mob::DamageKind::Spear;
    source.post_attack = PostAttack::OnHurt;
    if let Ok(weapon) = u16::try_from(setup.held.item) {
        source = source.with_weapon(weapon);
    }
    let offset = armor_effectiveness(&setup.held, target.entity_type, source.kind, world.random());
    if offset != 0.0 {
        source = source.with_armor_effectiveness(offset);
    }
    let hit = if target.is_player {
        hurt_player_target(world, target.id, source, total)
    } else {
        world.hurt_mob(target.id, source, total)
    };
    if setup.spec.deals_knockback {
        // `causeExtraKnockback(0.4)` 再 `causeExtraKnockback(getKnockback)`。
        apply_extra_knockback(
            world,
            target.id,
            0.4,
            setup.yaw,
            target.is_player,
            (source.attacker, total, false),
        );
        apply_extra_knockback(
            world,
            target.id,
            setup.knockback,
            setup.yaw,
            target.is_player,
            (source.attacker, total, true),
        );
    }
    if hit {
        // `itemAttackInteraction(..., hurt)`：被打者一侧，再是武器一侧。
        // `itemAttackInteraction(..., hurt)`: the victim side, then the weapon side.
        victim_post_attack(world, target.id, target.is_player, &source);
        post_attack_effects(
            world,
            target.id,
            &setup.held,
            target.entity_type,
            target.is_player,
            source.attacker,
        );
    }
    hit || setup.spec.deals_knockback
}

/// `Player.stabAttack` 打船、矿车、末影水晶或潜影弹（[`SpearTarget::Fragile`]，挨打就没，击退和
/// 载具一样是 `Entity.push`），或末影龙的分体（[`SpearTarget::DragonPart`]）：`hurtOrSimulate` 走 `VehicleEntity.hurtServer`（和普通攻击、
/// 爆炸、投射物共用 [`World::hurt_vehicle_directly`]），击退是 `Entity.push`。受伤了还要跑
/// 武器的 `doPostAttackEffectsWithItemSource`（火焰附加点着载具）。返回 `stabAttack` 的结果：
/// 受伤或带击退都算命中。
///
/// `Player.stabAttack` on a boat or minecart (end crystals, shulker bullets and dragon parts go
/// through `World::hurt_mob` instead): `hurtOrSimulate` runs `VehicleEntity.hurtServer`
/// (shared with melee, explosions and projectiles through [`World::hurt_vehicle_directly`]) and
/// the knockback is `Entity.push`. A hurt vehicle also gets the weapon's
/// `doPostAttackEffectsWithItemSource` (Fire Aspect sets it alight). Returns what `stabAttack`
/// returns: hurt or knocked back counts as a hit.
///
/// `amount` 是 `dealsDamage` 时的伤害（`None` 不调 `hurtOrSimulate`），`knockback` 是
/// `dealsKnockback`。 / `amount` is the damage when `dealsDamage` (`None` skips
/// `hurtOrSimulate`); `knockback` is `dealsKnockback`.
fn stab_vehicle(
    world: &mut World<'_>,
    attacker: PlayerId,
    setup: &StabSetup,
    target: &SpearHit,
    amount: Option<f32>,
    knockback: bool,
) -> bool {
    let hurt = amount.is_some_and(|amount| {
        let mut source = DamageSource::player(attacker.0, setup.position, setup.creative);
        source.kind = mc_bamboo_blocks::entity::mob::DamageKind::Spear;
        source.attacker_uuid = Some(setup.uuid);
        if let Ok(weapon) = u16::try_from(setup.held.item) {
            source = source.with_weapon(weapon);
        }
        if matches!(
            target.target,
            SpearTarget::Fragile | SpearTarget::DragonPart
        ) {
            // `EndCrystal.hurtServer` 挨打就炸、`ShulkerBullet.hurtServer` 挨打就碎，
            // `EnderDragonPart.hurtServer` 交给龙按分体分派，`World::hurt_mob` 分给它们。
            // `EndCrystal.hurtServer` blows up and `ShulkerBullet.hurtServer` breaks on any
            // hit, and `EnderDragonPart.hurtServer` hands the damage to the dragon per part;
            // `World::hurt_mob` dispatches to them.
            world.hurt_mob(target.id, source, amount)
        } else {
            world.hurt_vehicle_directly(target.id, &source, amount)
        }
    });
    if knockback {
        // `causeExtraKnockback(0.4)` 再 `causeExtraKnockback(getKnockback)`，非生物走 `push`。
        push_non_living(world, target.id, 0.4, setup.yaw);
        push_non_living(world, target.id, setup.knockback, setup.yaw);
    }
    if hurt {
        post_attack_effects(
            world,
            target.id,
            &setup.held,
            target.entity_type,
            false,
            Some(attacker.0),
        );
    }
    hurt || knockback
}

/// `Player.causeExtraKnockback` 对非生物目标：`push(-sin(yRot)·k, 0.1, cos(yRot)·k)`，
/// 力道不大于零时什么都不做。
///
/// `Player.causeExtraKnockback` on a non-living target: `push(-sin(yRot)·k, 0.1, cos(yRot)·k)`;
/// nothing for a strength of zero or less.
fn push_non_living(world: &mut World<'_>, entity_id: i32, amount: f32, yaw: f32) {
    if amount <= 0.0 {
        return;
    }
    let radians = f64::from(yaw * (std::f32::consts::PI / 180.0));
    let dx = f64::from(-mth::sin(radians) * amount);
    let dz = f64::from(mth::cos(radians) * amount);
    world.push_mob(entity_id, Vec3::new(dx, 0.1, dz));
}

/// `Player.stabAttack` 打 `hurtServer` 恒假的非生物（交互实体、点燃的 TNT，打不回去的
/// 风弹）：伤害不成立，`knockback` 时两下 `causeExtraKnockback` 走 `Entity.push`（`pushes` 为假时
/// 是 `AbstractWindCharge.push` 那样的空推），算命中；否则 `stabAttack` 返回假。
///
/// `Player.stabAttack` on a non-living target whose `hurtServer` is always false (an
/// interaction, primed TNT, a wind charge that refuses the deflection): the
/// damage fails, and with `knockback` both `causeExtraKnockback`s go through `Entity.push`
/// (a no-op like `AbstractWindCharge.push` when `pushes` is false) and count as a hit;
/// otherwise `stabAttack` returns false.
fn stab_unhurtable(
    world: &mut World<'_>,
    setup: &StabSetup,
    target: i32,
    knockback: bool,
    pushes: bool,
) -> bool {
    if knockback && pushes {
        push_non_living(world, target, 0.4, setup.yaw);
        push_non_living(world, target, setup.knockback, setup.yaw);
    }
    knockback
}

/// `Player.stabAttack` 打 `#redirectable_projectile`，见 [`SpearTarget::Redirectable`]：
/// 带击退时先 `deflectProjectile`，打回去了在玩家位置放 `PLAYER_ATTACK_NODAMAGE` 并返回
/// `None`（算命中、不走收尾）；否则返回 `stabAttack` 的结果。
///
/// `Player.stabAttack` on a `#redirectable_projectile`, see [`SpearTarget::Redirectable`]:
/// with knockback `deflectProjectile` runs first, and a deflection plays
/// `PLAYER_ATTACK_NODAMAGE` at the player and returns `None` (a hit without the attack tail);
/// otherwise the `stabAttack` result.
fn stab_redirectable(
    world: &mut World<'_>,
    attacker: PlayerId,
    setup: &StabSetup,
    target: i32,
    knockback: bool,
) -> Option<bool> {
    if knockback
        && world.deflect_redirectable_projectile(target, attacker.0, setup.uuid, setup.look)
    {
        push_sound(
            world,
            setup.position,
            "minecraft:entity.player.attack.nodamage",
        );
        return None;
    }
    // 打不回去的只有 `noDeflectTicks` 里的玩家风弹，它的 `push` 是空的。
    // Only a player wind charge within `noDeflectTicks` refuses, and its `push` is a no-op.
    let pushes = !world.entity(target).is_some_and(|entity| {
        matches!(
            entity.kind,
            mc_bamboo_blocks::entity::EntityKind::WindCharge(_)
        )
    });
    Some(stab_unhurtable(world, setup, target, knockback, pushes))
}

/// `Player.stabAttack` 打依附实体：`cannotAttack` 先跑 `BlockAttachedEntity.skipAttackInteraction`，
/// `mayInteract` 不成立就到此为止，否则用普通的 `playerAttack` 伤害 0 打一下，打碎了也到此为止
/// （不算命中）。打不碎的只有不许建造的玩家对坐垫、非创造玩家对固定展示框（`Invulnerable` 的
/// 早在 `isInvulnerableToPiercingWeapon` 被射线穿过）；矛的伤害对它们同样不成立，带击退时
/// `push` 把坐垫推碎（固定展示框不理 `push`），算命中。
///
/// `Player.stabAttack` on a block-attached entity: `cannotAttack` first runs
/// `BlockAttachedEntity.skipAttackInteraction`, which stops on a failed `mayInteract` and
/// otherwise hits with a plain `playerAttack` of 0; breaking it also stops there (not a hit).
/// Only a cushion against a player who may not build and a fixed item frame against a
/// non-creative player survive (an `Invulnerable` one was already passed through by
/// `isInvulnerableToPiercingWeapon`); the spear damage fails on them too, and with knockback
/// the `push` breaks the cushion (a fixed frame ignores `push`), which counts as a hit.
///
/// `knockback` 是 `dealsKnockback`。 / `knockback` is `dealsKnockback`.
fn stab_attached(
    world: &mut World<'_>,
    attacker: PlayerId,
    setup: &StabSetup,
    target: &SpearHit,
    (may_interact, cushion_denied): (bool, bool),
    knockback: bool,
) -> bool {
    if !may_interact {
        return false;
    }
    let hit = mc_bamboo_blocks::entity::hanging::HangingHurt::player(setup.creative)
        .with_source(Some(attacker.0));
    let broken = !cushion_denied && world.hurt_hanging(target.id, hit);
    if broken || !knockback {
        return false;
    }
    world.push_attached(target.id, &hit.told);
    true
}

/// `Player.stabAttack` 命中之后的收尾：附魔暴击动画、伤害统计、耐久、`lastHurtMob`
/// 和饥饿。每个命中目标各做一遍。
fn finish_stab(region: &mut Region, id: PlayerId, setup: &StabSetup, hits: &[SpearHit]) {
    for target in hits {
        let magic = damage_bonus(&setup.held, target.entity_type, region.random.source()) * setup.s;
        if magic > 0.0 {
            send_animate(region, id, target.id, Animate::MAGIC_CRITICAL_HIT);
        }
        // 载具和依附实体不是 `LivingEntity`：`setLastHurtMob` 记成空，`itemAttackInteraction`
        // 没有 `hurtEnemy`（不掉耐久、不记 `ITEM_USED`），`damageStatsAndHearts` 什么都不做，
        // 只剩饥饿。末影龙的分体也不是，但 `hurtEnemy` 换成龙本体照样跑。
        // Vehicles and attached entities are not a `LivingEntity`: `setLastHurtMob` stores
        // null, `itemAttackInteraction` has no `hurtEnemy` (no durability, no `ITEM_USED`) and
        // `damageStatsAndHearts` does nothing, leaving only the exhaustion. Nor is a dragon
        // part, but its `hurtEnemy` still runs on the dragon itself.
        if target.target != SpearTarget::Living {
            if let Some(player) = region.players.get_mut(&id) {
                let now = player.entity_ticks;
                player.combat_memory.set_last_hurt_mob(None, now);
            }
            if target.target == SpearTarget::DragonPart {
                dragon_part_hurt_enemy(region, id, &setup.held);
            }
            player_exhaustion::add_in(region, id, ATTACK_EXHAUSTION);
            continue;
        }
        // `damageStatsAndHearts`：`DAMAGE_DEALT` 统计和伤害指示粒子。
        let actual_damage = damage_taken(region, target.id, target.health);
        item_use_stats::award_damage_dealt(region, id, (actual_damage * 10.0).round() as i32);
        // 耐久、`ITEM_USED` 统计、`lastHurtMob` 和饥饿按官方顺序落到主手武器上。
        if weapon_component(&setup.held) {
            item_use_stats::award(region, id, setup.held.item);
        }
        wear_weapon(region, id, Hand::Main, &setup.held);
        // `damageStatsAndHearts` 的另一半：`actualDamage > 2` 时在目标半高处发伤害指示粒子，
        // 和左键、蓄力冲刺一样。
        // The other half of `damageStatsAndHearts`: damage-indicator particles at half the
        // target's height when `actualDamage > 2`, as for a left click or a charge.
        if actual_damage > 2.0
            && let Some((position, height)) = kinetic_target_center(region, target)
        {
            send_particles(
                region,
                ParticleSpec {
                    particle: particle_type::DAMAGE_INDICATOR,
                    position: Vec3::new(
                        position.x,
                        position.y + f64::from(height) * 0.5,
                        position.z,
                    ),
                    spread: (0.1, 0.0, 0.1),
                    speed: 0.2,
                    count: (actual_damage * 0.5) as i32,
                },
            );
        }
        if let Some(player) = region.players.get_mut(&id) {
            let now = player.entity_ticks;
            player.combat_memory.record_attack(target.id, now);
            let sync = player.health_sync.rebase_food(player);
            player.health_sync = sync;
        }
        player_exhaustion::add_in(region, id, ATTACK_EXHAUSTION);
    }
}

/// 矛刺到末影龙分体时 `itemAttackInteraction` 的 `hurtEnemy`：对象换成龙本体，带 `WEAPON`
/// 组件的武器记一次 `ITEM_USED`，主手扣武器自己的耐久。
///
/// `itemAttackInteraction`'s `hurtEnemy` when a spear meets a dragon part: the dragon itself is
/// the enemy, so a `WEAPON` item awards `ITEM_USED` and wears by its own amount.
fn dragon_part_hurt_enemy(region: &mut Region, id: PlayerId, held: &ItemStack) {
    if weapon_component(held) {
        item_use_stats::award(region, id, held.item);
    }
    wear_weapon(region, id, Hand::Main, held);
}

/// `LivingEntity.postPiercingAttack` → `EnchantmentHelper.doPostPiercingAttackEffects`：
/// 突进附魔 `lunge` 的 `post_piercing_attack` 效果（前冲、扣耐久、饥饿和音效）。附魔读的是
/// 这时的 `getWeaponItem()`：刺中时矛用坏了，主手已经空了，不突进。
///
/// `LivingEntity.postPiercingAttack` → `EnchantmentHelper.doPostPiercingAttackEffects`: the
/// `lunge` enchantment's `post_piercing_attack` effects. They read `getWeaponItem()` as it is
/// now: a spear that broke on the stab has left the main hand empty, so there is no lunge.
fn post_piercing_attack(region: &mut Region, id: PlayerId, setup: &StabSetup) {
    // `runIterationOnItem` 遇到空物品堆什么都不做；用坏的矛数量是 0，组件还在。
    // `runIterationOnItem` does nothing for an empty stack; a broken spear has count 0 but
    // keeps its components.
    let Some(held) = region
        .players
        .get(&id)
        .map(|player| player.inventory.held(Hand::Main))
        .filter(|held| !held.is_empty())
        .cloned()
    else {
        return;
    };
    mc_bamboo_blocks::enchantment::with_table(|table| {
        mc_bamboo_blocks::entity::mob::damage::for_each_enchantment(&held, |enchantment, level| {
            let Some(definition) = table.get(enchantment) else {
                return;
            };
            for effect in &definition.effects.post_piercing_attack {
                let holds = effect.requirements.as_ref().is_none_or(|condition| {
                    let Some(facts) = stabber_facts(region, id) else {
                        return false;
                    };
                    let mut context = StabberContext {
                        me: &facts,
                        random: level_draw(region.random.source()),
                    };
                    mc_bamboo_blocks::enchantment::eval::test(condition, level, &mut context)
                });
                if holds {
                    apply_self_effect(region, id, setup, &effect.effect, level);
                }
            }
        });
    });
}

/// 刺击者自己的事实，给 `post_piercing_attack` 的条件（实体上下文，`THIS_ENTITY` 是刺击者）。
/// The stabber's own facts for `post_piercing_attack` conditions (entity context, `THIS_ENTITY`
/// is the stabber).
struct StabberFacts {
    position: [f64; 3],
    on_ground: bool,
    in_water: bool,
    fall_flying: bool,
    flying: bool,
    has_vehicle: bool,
    game_mode: &'static str,
    food_level: i32,
    saturation: f32,
}

fn stabber_facts(region: &Region, id: PlayerId) -> Option<StabberFacts> {
    let player = region.players.get(&id)?;
    let blocks = crate::player_move::PlayerBlocks::new(&region.chunks, &region.block_entities);
    let position = player.position();
    Some(StabberFacts {
        position: [position.x, position.y, position.z],
        on_ground: player.on_ground,
        in_water: crate::player_move::touches_fluid(
            player,
            &blocks,
            mc_bamboo_data::tags::fluid_tags::WATER,
        ),
        fall_flying: player.sync.is_fall_flying(),
        flying: player.sync.is_fall_flying() || player.abilities().flying,
        has_vehicle: player.riding.vehicle.is_some(),
        game_mode: match player.game_mode {
            GameMode::Survival => "survival",
            GameMode::Creative => "creative",
            GameMode::Adventure => "adventure",
            GameMode::Spectator => "spectator",
        },
        food_level: player.health.food.food_level,
        saturation: player.health.food.saturation,
    })
}

impl mc_bamboo_blocks::enchantment::eval::EntityFacts for StabberFacts {
    fn entity_type(&self) -> i32 {
        mc_bamboo_data::registries::entity_type::PLAYER
    }
    fn position(&self) -> [f64; 3] {
        self.position
    }
    fn on_ground(&self) -> bool {
        self.on_ground
    }
    fn in_water(&self) -> bool {
        self.in_water
    }
    fn fall_flying(&self) -> bool {
        self.fall_flying
    }
    fn flying(&self) -> bool {
        self.flying
    }
    fn has_vehicle(&self) -> bool {
        self.has_vehicle
    }
    fn player(&self) -> Option<(&'static str, i32, f32)> {
        Some((self.game_mode, self.food_level, self.saturation))
    }
}

struct StabberContext<'a, R: FnMut() -> f32> {
    me: &'a StabberFacts,
    random: R,
}

impl<R: FnMut() -> f32> mc_bamboo_blocks::enchantment::eval::Facts for StabberContext<'_, R> {
    fn entity(
        &self,
        target: mc_bamboo_data::enchantment::EntityTarget,
    ) -> Option<&dyn mc_bamboo_blocks::enchantment::eval::EntityFacts> {
        (target == mc_bamboo_data::enchantment::EntityTarget::This)
            .then_some(self.me as &dyn mc_bamboo_blocks::enchantment::eval::EntityFacts)
    }
    fn origin(&self) -> Option<[f64; 3]> {
        Some(self.me.position)
    }
    fn random_float(&mut self) -> f32 {
        (self.random)()
    }
}

/// 作用在刺击者自己身上的实体效果（原版突进：前冲、扣耐久、饥饿和音效）。别的效果类型在
/// 这里没有落地点，什么也不做。
///
/// Entity effects acting on the stabber itself (vanilla lunge: the impulse, durability,
/// exhaustion and sound). Other effect types have no landing here and do nothing.
fn apply_self_effect(
    region: &mut Region,
    id: PlayerId,
    setup: &StabSetup,
    effect: &mc_bamboo_data::enchantment::EntityEffect,
    level: i32,
) {
    use mc_bamboo_data::enchantment::{EntityEffect, FloatProvider};
    match effect {
        EntityEffect::AllOf(effects) => {
            for effect in effects {
                apply_self_effect(region, id, setup, effect, level);
            }
        }
        EntityEffect::ApplyImpulse {
            direction,
            coordinate_scale,
            magnitude,
        } => {
            // `ApplyEntityImpulse`：方向经视线四元数旋转，按 `coordinate_scale` 逐分量缩放，再乘
            // `magnitude`（`LevelBasedValue` 的 `float` 放宽成 `double`）。原版的 `[0,0,1]` 旋转后
            // 就是视线向量。
            // `ApplyEntityImpulse`: the direction turned by the look quaternion, scaled per
            // component by `coordinate_scale`, times `magnitude` (the `float` of
            // `LevelBasedValue` widened to `double`). Vanilla's `[0,0,1]` turns into the look
            // vector.
            let turned = look_rotate(setup, *direction);
            let magnitude = f64::from(magnitude.calculate(level));
            let impulse = Vec3::new(
                turned.x * coordinate_scale[0] * magnitude,
                turned.y * coordinate_scale[1] * magnitude,
                turned.z * coordinate_scale[2] * magnitude,
            );
            let Some(player) = region.players.get_mut(&id) else {
                return;
            };
            let movement = player.motion.delta.add(impulse);
            // 插件的速度事件可以拒绝这次冲量。 / The plugin's velocity event may veto the impulse.
            let Some(movement) =
                crate::player_hurt::accepted_velocity(&region.entities.hooks, player, movement)
            else {
                return;
            };
            player.motion.delta = movement;
            player.carried_save.apply_lunge_grace();
            // `ServerPlayer` 补发 `set_entity_motion`。 / `ServerPlayer` resends the motion.
            let packet = encode_frames(&SetEntityMotion {
                entity_id: id.0,
                movement,
            });
            region.links.send_frames(id, &packet);
        }
        EntityEffect::ChangeItemDamage(amount) => {
            let amount = amount.calculate(level) as i32;
            durability::run(region, id, Hand::Main, |region| {
                let (mut level, ticks) = region.block_level();
                let world = World::new(&mut level, ticks);
                mc_bamboo_blocks::durability::hurt_hand(&world, Hand::Main, amount);
            });
        }
        EntityEffect::ApplyExhaustion(amount) => {
            player_exhaustion::add_in(region, id, amount.calculate(level));
        }
        EntityEffect::PlaySound {
            sounds: choices,
            volume,
            pitch,
        } => {
            // `PlaySoundEffect`：按等级取 `clamp(level - 1, 0, size - 1)`；原版突进的音量音高是
            // 常数，不取随机数。区间写法用世界随机源近似（玩家没有单独的随机源可取）。
            // `PlaySoundEffect` picks `clamp(level - 1, 0, size - 1)`; vanilla lunge has
            // constant volume and pitch and draws nothing. Ranged providers fall back to the
            // level random (the player's own random is not reachable here).
            if choices.is_empty() {
                return;
            }
            let index = (level - 1).clamp(0, choices.len() as i32 - 1) as usize;
            let sound = &choices[index];
            let sample = |provider: &FloatProvider, region: &mut Region| match *provider {
                FloatProvider::Constant(value) => value,
                FloatProvider::Uniform {
                    min_inclusive,
                    max_exclusive,
                } => {
                    crate::player_weapon::level_random_float(region)
                        * (max_exclusive - min_inclusive)
                        + min_inclusive
                }
                FloatProvider::ClampedNormal { mean, min, max, .. } => mean.clamp(min, max),
                FloatProvider::Trapezoid { min, max, .. } => (min + max) / 2.0,
            };
            let volume = sample(volume, region);
            let pitch = sample(pitch, region);
            let effects = {
                let (mut level, ticks) = region.block_level();
                let mut world = World::new(&mut level, ticks);
                world.play_sound_ref(setup.position, sound, sounds::PLAYERS, volume, pitch);
                world.drain_effects()
            };
            interaction::send_effects(region, Some(id), &effects);
        }
        _ => {}
    }
}

/// `Entity.getLookQuaternion().transform(direction)`：`[0,0,1]` 正好是视线向量；其余方向按
/// 先绕 X 轴转俯仰、再绕 Y 轴转偏航算。
///
/// `Entity.getLookQuaternion().transform(direction)`: `[0,0,1]` is exactly the look vector; other
/// directions turn by the pitch about X, then by the yaw about Y.
fn look_rotate(setup: &StabSetup, direction: [f64; 3]) -> Vec3 {
    if direction == [0.0, 0.0, 1.0] {
        return setup.look;
    }
    let [x, y, z] = direction;
    let pitch = f64::from(setup.pitch).to_radians();
    let yaw = -f64::from(setup.yaw).to_radians();
    let (y1, z1) = (
        y * pitch.cos() - z * pitch.sin(),
        y * pitch.sin() + z * pitch.cos(),
    );
    let (x2, z2) = (
        x * yaw.cos() + z1 * yaw.sin(),
        -x * yaw.sin() + z1 * yaw.cos(),
    );
    Vec3::new(x2, y1, z2)
}

// ===== 长矛蓄力冲刺（KineticWeapon） =====

/// `kinetic_weapon` 组件里读出来的几样。
struct KineticSpec {
    contact_cooldown_ticks: i32,
    delay_ticks: i32,
    dismount: Option<KineticCondition>,
    knockback: Option<KineticCondition>,
    damage: Option<KineticCondition>,
    damage_multiplier: f32,
    sound: Option<String>,
}

/// `mainHandItem.has(DataComponents.KINETIC_WEAPON)`：长矛蓄力走使用物品这一条。
pub(crate) fn is_kinetic_weapon(held: &ItemStack) -> bool {
    kinetic_spec(held).is_some()
}

/// `Item.use` 对 kinetic_weapon 的 `makeSound`：开始蓄力时播的 charge 音效。
pub(crate) fn kinetic_start_sound(held: &ItemStack) -> Option<String> {
    kinetic_spec(held).and_then(|spec| spec.sound)
}

/// `ItemStack.get(KINETIC_WEAPON)`。
fn kinetic_spec(held: &ItemStack) -> Option<KineticSpec> {
    if held.is_empty() {
        return None;
    }
    let Ok(patch) = ComponentPatch::from_opaque(held) else {
        return None;
    };
    match defaults::resolve(held.item, &patch, kinds::KINETIC_WEAPON) {
        Some(ComponentValue::KineticWeapon {
            contact_cooldown_ticks,
            delay_ticks,
            dismount_conditions,
            knockback_conditions,
            damage_conditions,
            damage_multiplier,
            sound,
            ..
        }) => Some(KineticSpec {
            contact_cooldown_ticks: *contact_cooldown_ticks,
            delay_ticks: *delay_ticks,
            dismount: *dismount_conditions,
            knockback: *knockback_conditions,
            damage: *damage_conditions,
            damage_multiplier: *damage_multiplier,
            sound: spear_sound_name(sound),
        }),
        _ => None,
    }
}

/// `KineticWeapon.Condition.test(dur, speed, rel, mult)`。
fn kinetic_condition(cond: &KineticCondition, dur: i32, speed: f64, rel: f64, mult: f64) -> bool {
    dur <= cond.max_duration_ticks
        && speed >= f64::from(cond.min_speed) * mult
        && rel >= f64::from(cond.min_relative_speed) * mult
}

/// `KineticWeapon.damageEntities` 的一次逐刻调用。`time_held` 是已用刻数
/// （`getUseDuration - useTicks`，kinetic_weapon 的 useDuration 恒 72000）。
///
/// One per-tick `KineticWeapon.damageEntities` call. `time_held` is the elapsed
/// use ticks (`getUseDuration - useTicks`; a kinetic weapon's use duration is
/// always 72000).
pub(crate) fn kinetic_tick(region: &mut Region, id: PlayerId, time_held: i32) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if player.game_mode == GameMode::Spectator || player.spawn_pending.is_some() {
        return;
    }
    let held = player.inventory.held(Hand::Main).clone();
    let Some(spec) = kinetic_spec(&held) else {
        return;
    };
    // `dur = getUseDuration - useTicks - delayTicks`；小于 delayTicks 直接返回。
    let dur = time_held - spec.delay_ticks;
    if dur < 0 {
        return;
    }
    // `look = getLookAngle()`；`speed = look · getMotion(attacker)`，其中
    // `getMotion` 对玩家是 `lastKnownClientMovement × 20`（方块 / 秒）。
    let position = player.position();
    let eye = Vec3::new(position.x, position.y + player.eye_height(), position.z);
    let look = Vec3::view_vector(player.yaw, player.pitch);
    let movement = player.motion.known_movement;
    let speed = (look.x * movement.x + look.y * movement.y + look.z * movement.z) * 20.0;
    let base = player.attributes.base(attribute::ATTACK_DAMAGE);
    let knockback = attack_knockback_amount(player, &held, region.random.source());
    let entity_reach = player.attributes.value(attribute::ENTITY_INTERACTION_RANGE) as f32;
    let range = attack_range(&held, entity_reach);
    let creative = player.game_mode == GameMode::Creative;
    let (min_reach, max_reach) = if creative {
        (range.min_creative_reach, range.max_creative_reach)
    } else {
        (range.min_reach, range.max_reach)
    };
    // 射线两端和穿刺那一条完全一样（`ProjectileUtil.getHitEntitiesAlong`）。
    let ray_speed = look.x * movement.x + look.y * movement.y + look.z * movement.z;
    let min_point = eye.add(look.scale(f64::from(min_reach)));
    let max_point = eye.add(look.scale(f64::from(max_reach) + ray_speed.max(0.0)));
    // 原版长矛总是同时带穿刺组件；命令给出的自定义物品可能只有 `kinetic_weapon`，
    // 这时不打，避免让服务器崩溃。
    // Vanilla spears always carry the piercing component; a custom item from a
    // command may only have `kinetic_weapon`, so skip it instead of panicking.
    let Some(piercing) = piercing_spec(&held) else {
        return;
    };
    let setup = StabSetup {
        held: held.clone(),
        spec: piercing,
        position,
        eye,
        look,
        min_point,
        max_point,
        margin: range.hitbox_margin,
        creative,
        yaw: player.yaw,
        pitch: player.pitch,
        base_damage: base as f32,
        knockback,
        s: 1.0,
        crouching: player.sync.is_crouching(),
        fall_distance: player.motion.fall_distance,
        uuid: *player.uuid.as_bytes(),
    };
    let hits = spear_hits(region, id, &setup);
    // 逐实体：分体换成龙本身，`wasRecentlyStabbed` 跳过，`rememberStabbedEntity` 先记下（条件
    // 全假的也记），再算 `rel` 和三组条件，全假跳过。同一刻里先记下的那个也算「刚刺过」。
    // Per entity: a part becomes the dragon itself, `wasRecentlyStabbed` skips,
    // `rememberStabbedEntity` records it first (even when every condition fails), then `rel`
    // and the three conditions, skipping when all fail. One recorded earlier in the same tick
    // counts as recently stabbed too.
    let now = region.players[&id].entity_ticks;
    let mut to_hit: Vec<(SpearHit, KineticHitPlan)> = Vec::new();
    let mut remembered: Vec<i32> = Vec::new();
    for hit in hits {
        let Some(hit) = kinetic_target(region, hit) else {
            continue;
        };
        if remembered.contains(&hit.id)
            || region.players[&id]
                .recent_kinetic_enemies
                .get(&hit.id)
                .is_some_and(|stamp| now - *stamp < spec.contact_cooldown_ticks)
        {
            continue;
        }
        remembered.push(hit.id);
        let delta = kinetic_entity_delta(region, &hit);
        let tspeed = look.x * delta.x + look.y * delta.y + look.z * delta.z;
        let rel = (speed - tspeed).max(0.0);
        let dism = spec
            .dismount
            .is_some_and(|cond| kinetic_condition(&cond, dur, speed, rel, 1.0));
        let knock = spec
            .knockback
            .is_some_and(|cond| kinetic_condition(&cond, dur, speed, rel, 1.0));
        let dmg = spec
            .damage
            .is_some_and(|cond| kinetic_condition(&cond, dur, speed, rel, 1.0));
        if !dism && !knock && !dmg {
            continue;
        }
        if region.hook_mask & (1 << mc_bamboo_plugin::abi::PLAYER_ATTACK_ENTITY) != 0
            && crate::plugin::attack_entity(region, id, hit.id)
        {
            remembered.pop();
            continue;
        }
        let plan = KineticHitPlan {
            dmg_amt: base as f32 + mth::floor(rel * f64::from(spec.damage_multiplier)) as f32,
            damage: dmg,
            knockback: knock,
        };
        to_hit.push((hit, plan));
    }
    // `rememberStabbedEntity`。
    if let Some(player) = region.players.get_mut(&id) {
        for uid in remembered {
            player.recent_kinetic_enemies.insert(uid, now);
        }
    }
    if to_hit.is_empty() {
        return;
    }
    // `stabAttack` 的 `cannotAttack` → `Interaction.skipAttackInteraction`，见 [`on_stab`]。
    // `stabAttack`'s `cannotAttack` → `Interaction.skipAttackInteraction`; see [`on_stab`].
    for (hit, _) in &mut to_hit {
        if let SpearTarget::Interaction { response } = &mut hit.target {
            *response = crate::decor::record_attack(region, id, hit.id);
        }
    }
    let mut hit_targets: Vec<(SpearHit, f32)> = Vec::new();
    let mut deflected = false;
    let mut damps = 0;
    let adventure = region.players[&id].game_mode == GameMode::Adventure;
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        for (hit, plan) in &to_hit {
            let magic = damage_bonus(&setup.held, hit.entity_type, world.random());
            let landed = match hit.target {
                SpearTarget::Living => {
                    kinetic_stab_hit(&mut world, id, &setup, hit, plan).is_some()
                }
                SpearTarget::Interaction { response } => {
                    stab_unhurtable(&mut world, &setup, hit.id, response && plan.knockback, true)
                }
                SpearTarget::Inert => {
                    stab_unhurtable(&mut world, &setup, hit.id, plan.knockback, true)
                }
                SpearTarget::Unattackable => false,
                SpearTarget::Redirectable => {
                    match stab_redirectable(&mut world, id, &setup, hit.id, plan.knockback) {
                        Some(landed) => landed,
                        None => {
                            deflected = true;
                            continue;
                        }
                    }
                }
                SpearTarget::Vehicle | SpearTarget::Fragile | SpearTarget::DragonPart => {
                    stab_vehicle(
                        &mut world,
                        id,
                        &setup,
                        hit,
                        plan.damage.then_some(plan.dmg_amt + magic),
                        plan.knockback,
                    )
                }
                SpearTarget::Attached {
                    may_interact,
                    cushion,
                } => stab_attached(
                    &mut world,
                    id,
                    &setup,
                    hit,
                    (may_interact, cushion && adventure),
                    plan.knockback,
                ),
            };
            if landed {
                if plan.knockback {
                    damps += 1 + usize::from(setup.knockback > 0.0);
                }
                hit_targets.push((*hit, magic));
            }
        }
        world.drain_effects()
    };
    interaction::send_effects(region, Some(id), &effects);
    for _ in 0..damps {
        damp_attacker(region, id);
    }
    let hit_any = deflected || !hit_targets.is_empty();
    // `Player.stabAttack` 命中后的收尾：附魔暴击动画、伤害统计、耐久、`lastHurtMob`
    // 和饥饿（每命中目标一遍）。
    for (target, magic) in &hit_targets {
        if *magic > 0.0 {
            send_animate(region, id, target.id, Animate::MAGIC_CRITICAL_HIT);
        }
        // 载具和依附实体不是 `LivingEntity`，见 [`finish_stab`]。
        // Vehicles and attached entities are not a `LivingEntity`; see [`finish_stab`].
        if target.target != SpearTarget::Living {
            if let Some(player) = region.players.get_mut(&id) {
                let now = player.entity_ticks;
                player.combat_memory.set_last_hurt_mob(None, now);
            }
            player_exhaustion::add_in(region, id, ATTACK_EXHAUSTION);
            continue;
        }
        let actual_damage = damage_taken(region, target.id, target.health);
        item_use_stats::award_damage_dealt(region, id, (actual_damage * 10.0).round() as i32);
        // `damageStatsAndHearts`：`actualDamage > 2` 时发伤害指示粒子。
        if actual_damage > 2.0
            && let Some((position, height)) = kinetic_target_center(region, target)
        {
            send_particles(
                region,
                ParticleSpec {
                    particle: particle_type::DAMAGE_INDICATOR,
                    position: Vec3::new(
                        position.x,
                        position.y + f64::from(height) * 0.5,
                        position.z,
                    ),
                    spread: (0.1, 0.0, 0.1),
                    speed: 0.2,
                    count: (actual_damage * 0.5) as i32,
                },
            );
        }
        if weapon_component(&setup.held) {
            item_use_stats::award(region, id, setup.held.item);
        }
        wear_weapon(region, id, Hand::Main, &setup.held);
        if let Some(player) = region.players.get_mut(&id) {
            let now = player.entity_ticks;
            player.combat_memory.record_attack(target.id, now);
            let sync = player.health_sync.rebase_food(player);
            player.health_sync = sync;
        }
        player_exhaustion::add_in(region, id, ATTACK_EXHAUSTION);
    }
    if hit_any {
        // `broadcastEntityEvent(attacker, 2)`：HIT_FEEDBACK_TICKS，客户端据此播
        // 命中音效（`onKineticHit` → `makeLocalHitSound`）。对拍里 `seen_by` 不建模，
        // 走 `links.broadcast` 和官方 `FakeLevel` 的单流收集一致。
        let frames = encode_frames(&EntityEvent {
            entity_id: id.0,
            event: 2,
        });
        region.links.broadcast(&frames);
        // `SPEAR_MOBS_TRIGGER.trigger(player, stabbedEntities(isAlive))`：官方不判数量，
        // 一个都没活下来也照样触发。
        // Vanilla triggers even when none of the stabbed entities is still alive.
        let stabbed = region.players[&id]
            .recent_kinetic_enemies
            .keys()
            .filter(|&&uid| {
                region
                    .entities
                    .public_at(uid)
                    .is_some_and(|public| !public.removed)
            })
            .count() as i32;
        crate::advancement_triggers::record(
            region,
            id,
            "minecraft:spear_mobs",
            serde_json::json!({ "count": stabbed }),
        );
    }
}

/// `KineticWeapon.damageEntities` 的 `entity instanceof EnderDragonPart part ? part.parentMob`：
/// 分体换成龙本身，按活体打（`EnderDragon.hurtServer` 算身体那一节）；龙已经不在了就跳过。
///
/// `KineticWeapon.damageEntities`'s `entity instanceof EnderDragonPart part ? part.parentMob`:
/// a part becomes the dragon itself, hit as a living target (`EnderDragon.hurtServer` takes it
/// as the body); skipped when the dragon is gone.
fn kinetic_target(region: &Region, hit: SpearHit) -> Option<SpearHit> {
    use mc_bamboo_blocks::entity::{KindPublic, mob::MobType};
    if hit.target != SpearTarget::DragonPart {
        return Some(hit);
    }
    let dragon_health = |uid| {
        region
            .entities
            .public_at(uid)
            .map(|public| match &public.kind {
                KindPublic::Mob(mob) if mob.mob_type == MobType::EnderDragon => Some(mob.health),
                _ => None,
            })
    };
    let (dragon, _) = mc_bamboo_blocks::entity::mob::ender_dragon::part_owner(hit.id, |uid| {
        dragon_health(uid).map(|health| health.is_some())
    })?;
    Some(SpearHit {
        id: dragon,
        entity_type: MobType::EnderDragon.entity_type(),
        is_player: false,
        health: dragon_health(dragon)??,
        target: SpearTarget::Living,
    })
}

/// 命中目标的位置和高度，伤害指示粒子的中心用它。
fn kinetic_target_center(region: &Region, hit: &SpearHit) -> Option<(Vec3, f32)> {
    if hit.is_player {
        let player = region.players.get(&PlayerId(hit.id))?;
        let bounds = player.bounding_box();
        return Some((player.position(), (bounds.max_y - bounds.min_y) as f32));
    }
    let public = region.entities.public_at(hit.id)?;
    Some((public.position, public.kind.dimensions().1))
}

/// 长矛蓄力冲刺命中一个实体时，它的速度（`getKnownSpeed().scale(20)`）：玩家读
/// `lastKnownClientMovement`，生物读 `delta`。骑乘的载具回退没建模（对拍里都是静止牛）。
fn kinetic_entity_delta(region: &Region, hit: &SpearHit) -> Vec3 {
    if hit.is_player {
        return region
            .players
            .get(&PlayerId(hit.id))
            .map_or(Vec3::default(), |player| player.motion.delta);
    }
    region
        .entities
        .public_at(hit.id)
        .map_or(Vec3::default(), |public| public.delta)
}

/// 一次蓄力冲刺命中算好的量：`dmgAmt` 和伤害 / 击退两组条件的判定结果。
/// dismount 条件只参与「全假跳过」的判断，没有可观察的效果（目标不骑乘）。
struct KineticHitPlan {
    dmg_amt: f32,
    damage: bool,
    knockback: bool,
}

/// `Player.stabAttack` 的「正在使用」分支：`isUsingItem() && 同手` 时不乘 `s`、
/// 不乘 `baseDamageScaleFactor`，`dmgAmt` 已经是 `base + floor(rel × multiplier)`。
/// 命中后 `causeExtraKnockback` 两下（0.4 和 `getKnockback`）、攻击后附魔效果。
fn kinetic_stab_hit(
    world: &mut World<'_>,
    attacker: PlayerId,
    setup: &StabSetup,
    target: &SpearHit,
    plan: &KineticHitPlan,
) -> Option<f32> {
    let magic = damage_bonus(&setup.held, target.entity_type, world.random());
    let total = if plan.damage {
        plan.dmg_amt + magic
    } else {
        0.0
    };
    let mut source = DamageSource::player(attacker.0, setup.position, setup.creative);
    source.kind = mc_bamboo_blocks::entity::mob::DamageKind::Spear;
    source.post_attack = PostAttack::OnHurt;
    if let Ok(weapon) = u16::try_from(setup.held.item) {
        source = source.with_weapon(weapon);
    }
    let offset = armor_effectiveness(&setup.held, target.entity_type, source.kind, world.random());
    if offset != 0.0 {
        source = source.with_armor_effectiveness(offset);
    }
    let hurt = if target.is_player {
        world.hurt_player_from_mob(target.id, source, total, None)
    } else {
        world.hurt_mob(target.id, source, total)
    };
    if plan.knockback {
        apply_extra_knockback(
            world,
            target.id,
            0.4,
            setup.yaw,
            target.is_player,
            (source.attacker, total, false),
        );
        apply_extra_knockback(
            world,
            target.id,
            setup.knockback,
            setup.yaw,
            target.is_player,
            (source.attacker, total, true),
        );
    }
    if hurt || plan.knockback {
        if hurt {
            victim_post_attack(world, target.id, target.is_player, &source);
            post_attack_effects(
                world,
                target.id,
                &setup.held,
                target.entity_type,
                target.is_player,
                source.attacker,
            );
        }
        return Some(magic);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_blocks::entity::{JavaRandom, weapon::bane_slowness};
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};

    pub(crate) use crate::world::tests::frames_with_id;

    fn stack(item: i32) -> ItemStack {
        ItemStack::new(item, 1)
    }

    /// `ItemStack.hurtEnemy` 的 `WEAPON` 组件判定：带它的武器记
    /// `ITEM_USED`，空手和不带该组件的物品不记。
    ///
    /// `ItemStack.hurtEnemy`'s `WEAPON` component gate: weapons carrying it
    /// award `ITEM_USED`, empty hands and other items do not.
    #[test]
    fn weapon_component_gates_the_extra_item_used_stat() {
        assert!(weapon_component(&stack(mc_bamboo_data::items::TRIDENT)));
        assert!(weapon_component(&stack(
            mc_bamboo_data::items::DIAMOND_SWORD
        )));
        assert!(!weapon_component(&ItemStack::empty()));
        assert!(!weapon_component(&stack(mc_bamboo_data::items::STICK)));
    }

    /// 重锤下砸分段加伤：`<=3 → 4·fall`、`(3,8] → 12+2·(fall−3)`、`>8 → 22+fall−8`。
    #[test]
    fn mace_smash_damage_follows_the_three_segments() {
        assert_eq!(mace_smash_damage(1.0), 4.0);
        assert_eq!(mace_smash_damage(3.0), 12.0);
        assert_eq!(mace_smash_damage(5.0), 16.0);
        assert_eq!(mace_smash_damage(8.0), 22.0);
        assert_eq!(mace_smash_damage(10.0), 24.0);
    }

    /// 重锤下砸阈值：摔落 ≤ 1.5 不加伤、非重锤不加伤；致密每级再加 0.5×摔落。
    #[test]
    fn mace_bonus_gates_on_fall_and_item() {
        let mace = stack(mc_bamboo_data::items::MACE);
        assert_eq!(mace_attack_damage_bonus(&mace, 1.5, &mut || 0.0), 0.0);
        assert_eq!(mace_attack_damage_bonus(&mace, 2.0, &mut || 0.0), 8.0);
        assert_eq!(
            mace_attack_damage_bonus(&stack(mc_bamboo_data::items::STICK), 2.0, &mut || 0.0),
            0.0
        );
        // 致密 III：3×0.5=1.5，2 格 → 8 + 1.5×2 = 11。
        let density = enchanted(mc_bamboo_data::items::MACE, "minecraft:density", 3);
        assert_eq!(mace_attack_damage_bonus(&density, 2.0, &mut || 0.0), 11.0);
    }

    #[test]
    fn fall_flying_disables_a_mace_smash() {
        let mut player = Player::new(
            PlayerId(1),
            uuid::Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        player.motion.fall_distance = 8.0;
        assert!(can_smash_attack(&player));
        player.sync.set_fall_flying(true);
        assert!(!can_smash_attack(&player));
    }

    /// 破甲偏移：每级 -0.15，夹到 [0,1] 后按比例穿透护甲（改坏确认用）。
    #[test]
    fn breach_offset_is_per_level_minus_point_fifteen() {
        let mace = stack(mc_bamboo_data::items::MACE);
        assert_eq!(enchantment_level(&mace, "minecraft:breach"), 0);
        let breach = enchanted(mc_bamboo_data::items::MACE, "minecraft:breach", 4);
        let offset = -0.15 * enchantment_level(&breach, "minecraft:breach").max(0) as f32;
        assert_eq!(offset, -0.6);
    }

    fn enchanted(item: i32, name: &str, level: i32) -> ItemStack {
        let id = mc_bamboo_data::registries::SYNCED_REGISTRIES
            .iter()
            .find(|registry| registry.name == "minecraft:enchantment")
            .and_then(|registry| registry.entries.iter().position(|entry| *entry == name))
            .expect("the enchantment exists") as i32;
        let mut patch = ComponentPatch::new();
        patch.put(
            kinds::ENCHANTMENTS,
            PatchEntry::Set(ComponentValue::Enchantments(vec![(id, level)])),
        );
        let (added, removed) = patch.to_opaque();
        ItemStack {
            item,
            count: 1,
            bundle_selected: None,
            added,
            removed,
        }
    }

    /// 官方 `Player.canCriticalAttack` 的六个已建模前置：下落中、不着地、无失明
    /// （`isMobilityRestricted`）、非疾跑（`isSprinting`）、无载具（`isPassenger`）、
    /// 目标是生物。`onClimbable` / `isInWater` 是 README 已知限制里按缺省值处理的
    /// 两项也一起断言。
    ///
    /// Vanilla `Player.canCriticalAttack`'s six modelled preconditions: falling,
    /// off ground, no blindness (`isMobilityRestricted`), not sprinting
    /// (`isSprinting`), no vehicle (`isPassenger`), living target. `onClimbable` /
    /// `isInWater` are asserted too.
    #[test]
    fn can_critical_requires_every_modelled_precondition() {
        use mc_bamboo_blocks::entity::mob::effects::{EffectInstance, EffectMap};

        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            uuid::Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        player.motion.fall_distance = 1.0;
        player.on_ground = false;
        region.insert_player(player);
        let crit = |region: &Region, living: bool| {
            let blocks =
                crate::player_move::PlayerBlocks::new(&region.chunks, &region.block_entities);
            can_critical(&region.players[&id], &blocks, living)
        };

        // 全部前置满足才算暴击；目标不是生物则否。
        // All preconditions met means crit; a non-living target cannot be crit.
        assert!(crit(&region, true));
        assert!(!crit(&region, false));

        // 着地（`onGround`）。
        // On ground.
        region.players.get_mut(&id).unwrap().on_ground = true;
        assert!(!crit(&region, true));
        region.players.get_mut(&id).unwrap().on_ground = false;

        // 没有下落（fallDistance）。
        // Not falling.
        region.players.get_mut(&id).unwrap().motion.fall_distance = 0.0;
        assert!(!crit(&region, true));
        region.players.get_mut(&id).unwrap().motion.fall_distance = 1.0;

        // 失明（hasEffect(BLINDNESS)）。
        // Blindness.
        region
            .players
            .get_mut(&id)
            .unwrap()
            .effects
            .add(EffectInstance::with_amplifier(
                mob_effect::BLINDNESS,
                600,
                0,
            ));
        assert!(!crit(&region, true));
        region.players.get_mut(&id).unwrap().effects = EffectMap::new();

        // 疾跑（isSprinting）。
        // Sprinting.
        entity_sync::set_sprinting(&mut region, id, true);
        assert!(!crit(&region, true));
        entity_sync::set_sprinting(&mut region, id, false);

        // 骑乘（isPassenger）。
        // Riding a vehicle.
        region.players.get_mut(&id).unwrap().riding.vehicle = Some(7);
        assert!(!crit(&region, true));
        region.players.get_mut(&id).unwrap().riding.vehicle = None;
        assert!(crit(&region, true));

        // 攀爬（`onClimbable`）：脚下是梯子。
        // Climbing (`onClimbable`): a ladder at the feet.
        let feet = mc_bamboo_core::BlockPos::new(0, 64, 0);
        region
            .chunks
            .set_block(feet, mc_bamboo_data::blocks::LADDER);
        assert!(!crit(&region, true));

        // 在水里（`isInWater`）。
        // In water (`isInWater`).
        region.chunks.set_block(feet, mc_bamboo_data::blocks::WATER);
        assert!(!crit(&region, true));
        region.chunks.set_block(feet, mc_bamboo_data::blocks::AIR);
        assert!(crit(&region, true));
    }

    /// 官方 `Player.isSweepAttack` 的前置：满充能、非暴击、非疾跑、着地、水平
    /// 移动够慢、拿剑。`getSpeed()` 这里按 README 已知限制写死 f32 基值 0.1；
    /// 阈值在 double 里算，约 0.0625000019。
    ///
    /// Vanilla `Player.isSweepAttack`'s gates: full strength, non-critical,
    /// non-sprint, on ground, slow horizontal movement, holding a sword.
    /// `getSpeed()` is the README-known-limit f32 0.1 base; the threshold is
    /// computed in double and is about 0.0625000019.
    #[test]
    fn is_sweep_attack_requires_full_charge_ground_and_a_sword() {
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            uuid::Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        player.on_ground = true;
        player.motion.known_movement = Vec3::new(0.0, 0.0, 0.0);
        region.insert_player(player);
        let sword = stack(mc_bamboo_data::items::DIAMOND_SWORD);
        let axe = stack(mc_bamboo_data::items::DIAMOND_AXE);
        let sweep = |region: &Region, held: &ItemStack, full, crit, sprint| {
            is_sweep_attack(&region.players[&id], held, full, crit, sprint)
        };

        // 满充能、着地、拿剑、静止 → 横扫。
        // Full strength, on ground, sword, still → sweep.
        assert!(sweep(&region, &sword, true, false, false));
        // 非满充能 / 暴击 / 疾跑 / 不是剑 → 不横扫。
        // Not full / critical / sprinting / not a sword → no sweep.
        assert!(!sweep(&region, &sword, false, false, false));
        assert!(!sweep(&region, &sword, true, true, false));
        assert!(!sweep(&region, &sword, true, false, true));
        assert!(!sweep(&region, &axe, true, false, false));

        // 离地 → 不横扫。
        // Off ground → no sweep.
        region.players.get_mut(&id).unwrap().on_ground = false;
        assert!(!sweep(&region, &sword, true, false, false));
        region.players.get_mut(&id).unwrap().on_ground = true;

        // 水平位移平方 ≥ (0.1F×2.5)² → 不横扫；慢于它 → 横扫。
        // Horizontal distance squared ≥ (0.1F×2.5)² → no sweep; slower → sweep.
        region.players.get_mut(&id).unwrap().motion.known_movement = Vec3::new(0.3, 0.0, 0.0);
        assert!(!sweep(&region, &sword, true, false, false));
        // 0.25² = 0.0625 仍略小于 double 里的阈值 0.0625000019，官方会横扫；
        // 用 f32 算阈值会把它错判成不横扫。
        // 0.25² = 0.0625 is still just under the double threshold 0.0625000019,
        // so vanilla sweeps; an f32 threshold would wrongly reject it.
        region.players.get_mut(&id).unwrap().motion.known_movement = Vec3::new(0.25, 0.0, 0.0);
        assert!(sweep(&region, &sword, true, false, false));
        // 阈值本身严格排除（`dcmpg >= 0` → false）。
        // The threshold itself is excluded (`dcmpg >= 0` → false).
        let max = f64::from(0.1_f32) * 2.5;
        region.players.get_mut(&id).unwrap().motion.known_movement = Vec3::new(max, 0.0, 0.0);
        assert!(!sweep(&region, &sword, true, false, false));
        region.players.get_mut(&id).unwrap().motion.known_movement = Vec3::new(0.2, 0.0, 0.0);
        assert!(sweep(&region, &sword, true, false, false));
    }

    /// `Player.attack` 在 `baseDamage > 0 || magicBoost > 0` 之外整段跳过：
    /// `onAttack()` 已经把冷却清零，但既不 hurt、也不发攻击音效。武器把
    /// `ATTACK_DAMAGE` 减到 0、又没有任何附魔加成时才会走到这里。
    ///
    /// Vanilla `Player.attack` skips everything outside
    /// `baseDamage > 0 || magicBoost > 0`: `onAttack()` has already reset the
    /// cooldown, but there is no hurt and no attack sound. A weapon that reduces
    /// `ATTACK_DAMAGE` to zero without an enchantment boost reaches this gate.
    #[test]
    fn a_zero_damage_attack_skips_the_hit_and_its_sound() {
        use mc_bamboo_data::{items, packets::play::clientbound, sounds};
        use mc_bamboo_protocol::{codec::Reader, packet::play::PlayRequest};

        use crate::world::tests::Harness;

        let mut server = Harness::new(8);
        let client = server.join("Kitten");
        server.tick();
        client.take_frames();
        let region = &mut server.world.islands.region;
        let position = region.players.get(&client.id).unwrap().position();
        let cow = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::cow(position));
        // 主手武器上一条 `ATTACK_DAMAGE = -1` 的 ADD_VALUE 修饰符，把玩家的
        // 基础 1.0 减到 0。官方 `Player.createAttributes()` 的基值就是 1.0。
        //
        // One `ATTACK_DAMAGE = -1` ADD_VALUE modifier on the main-hand weapon
        // cancels the player's base 1.0 from `Player.createAttributes()`.
        let mut patch = ComponentPatch::new();
        patch.put(
            kinds::ATTRIBUTE_MODIFIERS,
            PatchEntry::Set(ComponentValue::AttributeModifiers(vec![
                mc_bamboo_protocol::components::value::AttributeEntry {
                    attribute: mc_bamboo_data::registries::attribute::ATTACK_DAMAGE,
                    modifier: mc_bamboo_protocol::components::value::AttributeModifier {
                        id: "minecraft:base_attack_damage".to_owned(),
                        amount: -1.0,
                        operation: 0,
                    },
                    slot: 1,
                    display: mc_bamboo_protocol::components::value::AttributeDisplay::Default,
                },
            ])),
        );
        let (added, removed) = patch.to_opaque();
        {
            let player = region.players.get_mut(&client.id).unwrap();
            let slot = player.inventory.hand_slot(Hand::Main);
            player.inventory.slots[slot] = ItemStack {
                item: items::DIAMOND_SWORD,
                count: 1,
                bundle_selected: None,
                added,
                removed,
            };
            crate::player_attributes::rebuild_player(player, false);
            player.attack_strength_ticker = 100;
            player.on_ground = true;
            player.motion.fall_distance = 0.0;
        }
        let health_before = region
            .entities
            .get(cow)
            .and_then(|entity| entity.kind.mob().map(|mob| mob.health))
            .expect("cow");

        server.request(&client, PlayRequest::Attack { entity_id: cow });
        server.tick();
        let frames = client.take_frames();
        let ids: Vec<i32> = frames_with_id(&frames, clientbound::SOUND)
            .iter()
            .filter_map(|frame| Reader::new(&frame.body).varint().ok())
            .map(|id| id - 1)
            .collect();
        let sound = |name| i32::from(sounds::sound_event(name));
        for absent in [
            "minecraft:entity.player.attack.weak",
            "minecraft:entity.player.attack.strong",
            "minecraft:entity.player.attack.crit",
            "minecraft:entity.player.attack.sweep",
            "minecraft:entity.player.attack.nodamage",
        ] {
            assert!(!ids.contains(&sound(absent)), "{absent} must not be sent");
        }
        let health_after = server
            .world
            .islands
            .region
            .entities
            .get(cow)
            .and_then(|entity| entity.kind.mob().map(|mob| mob.health))
            .expect("cow");
        assert_eq!(health_after, health_before, "no hurt without damage");
        // `onAttack()` 仍然把冷却清零：这一刻开头的 +1 之后没有再涨。
        // `onAttack()` still resets the cooldown: after this tick's leading +1
        // the ticker stays at zero instead of continuing to charge.
        assert_eq!(
            server
                .world
                .islands
                .region
                .players
                .get(&client.id)
                .unwrap()
                .attack_strength_ticker,
            0,
            "the skipped attack still resets the cooldown"
        );
    }

    fn player_holding(mode: GameMode, held: ItemStack) -> Player {
        let mut p = Player::new(
            PlayerId(1),
            uuid::Uuid::nil(),
            "Test".to_owned(),
            mode,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        let slot = p.inventory.hand_slot(Hand::Main);
        p.inventory.slots[slot] = held;
        crate::player_attributes::rebuild_player(&mut p, false);
        p
    }

    /// `ItemStack.postHurtEnemy` 扣 `Weapon.itemDamagePerAttack`：剑 1 点，斧、镐、锹、锄 2 点
    /// （`Item.Properties.axe` / `tool` 里的 `new Weapon(2, …)`）；没有 `WEAPON` 组件的钓鱼竿、
    /// 弓、剪刀不扣。
    ///
    /// `ItemStack.postHurtEnemy` spends `Weapon.itemDamagePerAttack`: 1 for swords, 2 for axes,
    /// pickaxes, shovels and hoes (`new Weapon(2, …)` in `Item.Properties.axe` / `tool`), and
    /// nothing for fishing rods, bows and shears, which have no `WEAPON` component.
    #[test]
    fn hitting_a_mob_wears_each_tool_by_its_own_amount() {
        use mc_bamboo_blocks::entity::{Entity, mob::MobType};
        use mc_bamboo_data::items;
        for (item, wear) in [
            (items::DIAMOND_SWORD, 1),
            (items::TRIDENT, 1),
            (items::MACE, 1),
            (items::IRON_AXE, 2),
            (items::DIAMOND_PICKAXE, 2),
            (items::STONE_SHOVEL, 2),
            (items::IRON_HOE, 2),
            (items::FISHING_ROD, 0),
            (items::BOW, 0),
            (items::SHEARS, 0),
        ] {
            let mut region = Region::new(2, 20, false);
            let mut player = player_holding(GameMode::Survival, stack(item));
            player.attack_strength_ticker = 100;
            region.insert_player(player);
            let id = PlayerId(1);
            let mut cow = Entity::by_mob_type(MobType::Cow, Vec3::new(0.5, 64.0, 2.0));
            cow.with_mob(|_, mob| mob.no_ai = true);
            let cow = region.entities.spawn(cow);

            on_attack(&mut region, id, cow);

            let hurt = region
                .entities
                .get(cow)
                .and_then(|entity| entity.kind.mob().map(|mob| mob.health < 10.0));
            assert_eq!(hurt, Some(true), "{item}");
            let held = region.players[&id].inventory.held(Hand::Main);
            assert_eq!(
                mc_bamboo_blocks::durability::damage_of(held).unwrap_or(0),
                wear,
                "{item}"
            );
        }
    }

    /// 副手激流、主手拿着别的东西时撞上一头牛：`Player.getWeaponItem` 给的是松手的那把
    /// 三叉戟，伤害是 `autoSpinAttackDmg` 8（满充能、不暴击），主手锋利 V 的钻石剑不加伤也不
    /// 掉耐久，耐久扣在副手三叉戟上；主手拿长矛也照样撞得上（`Player.attack` 不查长矛和够距）。
    ///
    /// An off-hand riptide with something else in the main hand touching a cow:
    /// `Player.getWeaponItem` is the released trident, the damage is `autoSpinAttackDmg` 8 (full
    /// charge, no crit), the main-hand Sharpness V sword adds nothing and keeps its durability,
    /// and the wear lands on the off-hand trident; a main-hand spear still lands the touch
    /// (`Player.attack` checks neither the spear nor the reach).
    #[test]
    fn an_off_hand_riptide_hits_with_the_released_trident() {
        use mc_bamboo_blocks::entity::{Entity, KindPublic, mob::MobType};

        for main in [
            enchanted(
                mc_bamboo_data::items::DIAMOND_SWORD,
                "minecraft:sharpness",
                5,
            ),
            stack(mc_bamboo_data::items::IRON_SPEAR),
        ] {
            let mut region = Region::new(2, 20, false);
            let mut player = player_holding(GameMode::Survival, main.clone());
            player.attack_strength_ticker = 100;
            let trident = enchanted(mc_bamboo_data::items::TRIDENT, "minecraft:riptide", 1);
            let off = player.inventory.hand_slot(Hand::Off);
            player.inventory.slots[off] = trident.clone();
            region.insert_player(player);
            let id = PlayerId(1);
            let mut cow = Entity::by_mob_type(MobType::Cow, Vec3::new(0.9, 64.0, 0.5));
            cow.with_mob(|_, mob| mob.no_ai = true);
            let cow = region.entities.spawn(cow);
            crate::player_auto_spin::start(&mut region, id, 20, 8.0, trident, Hand::Off);

            crate::player_auto_spin::tick(&mut region);

            let health = match region.entities.public_at(cow).map(|p| &p.kind) {
                Some(KindPublic::Mob(mob)) => mob.health,
                _ => panic!("牛还在"),
            };
            assert_eq!(health, 2.0, "{main:?}");
            let player = &region.players[&id];
            assert_eq!(player.inventory.held(Hand::Main), &main);
            assert_eq!(
                mc_bamboo_blocks::durability::damage_of(player.inventory.held(Hand::Off)),
                Some(1)
            );
            assert!(!player.auto_spin_attack.is_active());
        }
    }

    #[test]
    fn cooldown_scale_matches_vanilla() {
        // 空手 ATTACK_SPEED=4 → delay=5；ticker=0 时 s=0.1，ticker=5 时 s=1。
        let player = player_holding(GameMode::Survival, ItemStack::empty());
        let delay = strength_delay(&player);
        assert_eq!(delay, 5.0);
        assert_eq!(strength_scale(0, delay), 0.1);
        assert_eq!(strength_scale(4, delay), 0.9);
        assert_eq!(strength_scale(5, delay), 1.0);
        assert_eq!(BASE_SCALE_MIN + 1.0_f32 * 1.0 * BASE_SCALE_SPAN, 1.0);
        assert!((BASE_SCALE_MIN + 0.1_f32 * 0.1 * BASE_SCALE_SPAN - 0.208).abs() < 1.0e-6);
    }

    #[test]
    fn diamond_sword_slows_the_attack() {
        // 钻石剑 ATTACK_SPEED 修饰符 −2.4 → 1.6 → delay = 12.5。
        let player = player_holding(
            GameMode::Survival,
            stack(mc_bamboo_data::items::DIAMOND_SWORD),
        );
        assert!((strength_delay(&player) - 12.5).abs() < 0.001);
        assert!((player.attributes.value(attribute::ATTACK_SPEED) - 1.6).abs() < 0.001);
    }

    #[test]
    fn damage_enchantments_follow_the_generated_tables() {
        let cow = mc_bamboo_data::registries::entity_type::COW;
        let zombie = mc_bamboo_data::registries::entity_type::ZOMBIE;
        let spider = mc_bamboo_data::registries::entity_type::SPIDER;
        let squid = mc_bamboo_data::registries::entity_type::SQUID;

        let sharp = enchanted(
            mc_bamboo_data::items::DIAMOND_SWORD,
            "minecraft:sharpness",
            3,
        );
        assert_eq!(damage_bonus(&sharp, cow, &LegacyRandom::new(0)), 2.0);
        assert_eq!(damage_bonus(&sharp, zombie, &LegacyRandom::new(0)), 2.0);

        let smite = enchanted(mc_bamboo_data::items::DIAMOND_SWORD, "minecraft:smite", 2);
        assert_eq!(damage_bonus(&smite, cow, &LegacyRandom::new(0)), 0.0);
        assert_eq!(damage_bonus(&smite, zombie, &LegacyRandom::new(0)), 5.0);

        let bane = enchanted(
            mc_bamboo_data::items::DIAMOND_SWORD,
            "minecraft:bane_of_arthropods",
            2,
        );
        assert_eq!(damage_bonus(&bane, spider, &LegacyRandom::new(0)), 5.0);
        assert_eq!(damage_bonus(&bane, zombie, &LegacyRandom::new(0)), 0.0);

        let impaling = enchanted(mc_bamboo_data::items::TRIDENT, "minecraft:impaling", 3);
        assert_eq!(damage_bonus(&impaling, squid, &LegacyRandom::new(0)), 7.5);
        assert_eq!(damage_bonus(&impaling, cow, &LegacyRandom::new(0)), 0.0);
    }

    /// `Player.attack` 对船这样的非生物目标照样把 `getEnchantedDamage` 的附魔
    /// 加成算进 `f`：锋利无条件，亡灵 / 节肢 / 穿刺按船的实体类型标签过滤。
    ///
    /// `Player.attack` includes the enchanted damage bonus even when the target
    /// is a non-living boat: Sharpness is unconditional, and Smite / Bane /
    /// Impaling are filtered by the boat's entity-type tags.
    #[test]
    fn boat_attack_keeps_the_enchanted_damage_bonus() {
        let boat = mc_bamboo_data::registries::entity_type::OAK_CHEST_BOAT;
        let sharp = enchanted(
            mc_bamboo_data::items::DIAMOND_SWORD,
            "minecraft:sharpness",
            3,
        );
        let smite = enchanted(mc_bamboo_data::items::DIAMOND_SWORD, "minecraft:smite", 5);
        let bane = enchanted(
            mc_bamboo_data::items::DIAMOND_SWORD,
            "minecraft:bane_of_arthropods",
            5,
        );
        let impaling = enchanted(mc_bamboo_data::items::TRIDENT, "minecraft:impaling", 5);
        assert_eq!(damage_bonus(&sharp, boat, &LegacyRandom::new(0)), 2.0);
        assert_eq!(damage_bonus(&smite, boat, &LegacyRandom::new(0)), 0.0);
        assert_eq!(damage_bonus(&bane, boat, &LegacyRandom::new(0)), 0.0);
        assert_eq!(damage_bonus(&impaling, boat, &LegacyRandom::new(0)), 0.0);

        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        // 木棍打得不碎船：`(1 + 2) × 10 = 30`，不过 40。
        // A stick does not break the boat: `(1 + 2) × 10 = 30`, below 40.
        let sharp_stick = enchanted(mc_bamboo_data::items::STICK, "minecraft:sharpness", 3);
        let mut player = player_holding(GameMode::Survival, sharp_stick);
        // 满充能：`s = 1`，`baseDamage = ATTACK_DAMAGE`，`magicBoost = 2.0`。
        player.attack_strength_ticker = 20;
        let base = player.attributes.value(attribute::ATTACK_DAMAGE) as f32;
        region.insert_player(player);
        let boat_id = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::boat(
                boat,
                Vec3::new(1.5, 64.0, 1.5),
            ));
        on_attack(&mut region, id, boat_id);
        // `VehicleEntity.hurtServer` 累计 `damage += f * 10`。
        assert_eq!(vehicle_damage(&region, boat_id), (base + 2.0) * 10.0);
    }

    /// 船或矿车受的累计伤害。没打到时是 0。
    ///
    /// The accumulated damage of a boat or minecart; 0 when it was never hit.
    fn vehicle_damage(region: &Region, entity_id: i32) -> f32 {
        use mc_bamboo_blocks::entity::EntityKind;
        match region.entities.get(entity_id).expect("载具还在").kind {
            EntityKind::Boat(ref boat) => boat.damage,
            EntityKind::Minecart(ref cart) => cart.damage,
            _ => panic!("不是载具"),
        }
    }

    /// 官方 `handleAttack` 对所有目标都先查 `isWithinAttackRange(mainHandItem, bounds, 3.0)`，
    /// 船和矿车也一样。客户端报一个远处载具的实体 ID 不能把它打坏。
    ///
    /// Vanilla `handleAttack` checks `isWithinAttackRange(mainHandItem, bounds, 3.0)` for
    /// every target, boats and minecarts included. A client naming a distant vehicle's
    /// entity id must not damage it.
    #[test]
    fn vehicles_out_of_reach_are_not_hurt() {
        use mc_bamboo_data::registries::entity_type;
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let mut player = player_holding(GameMode::Survival, ItemStack::empty());
        player.attack_strength_ticker = 20;
        region.insert_player(player);
        let far = Vec3::new(20.5, 64.0, 0.5);
        let boat = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::boat(
                entity_type::OAK_BOAT,
                far,
            ));
        let cart = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::minecart(
                mc_bamboo_blocks::entity::minecart::MinecartKind::Rideable,
                far,
            ));

        crate::player_hurt::on_attack(&mut region, id, boat);
        crate::player_hurt::on_attack(&mut region, id, cart);

        assert_eq!(vehicle_damage(&region, boat), 0.0, "20 格外的船打不到");
        assert_eq!(vehicle_damage(&region, cart), 0.0, "20 格外的矿车打不到");
    }

    /// 官方 `handleAttack` 开头就是 `!this.player.isSpectator()`。
    ///
    /// Vanilla `handleAttack` starts with `!this.player.isSpectator()`.
    #[test]
    fn spectators_cannot_hurt_vehicles() {
        use mc_bamboo_data::registries::entity_type;
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let mut player = player_holding(GameMode::Spectator, ItemStack::empty());
        player.attack_strength_ticker = 20;
        region.insert_player(player);
        let boat = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::boat(
                entity_type::OAK_BOAT,
                Vec3::new(1.5, 64.0, 1.5),
            ));

        crate::player_hurt::on_attack(&mut region, id, boat);

        assert_eq!(vehicle_damage(&region, boat), 0.0);
    }

    /// 够得着的船照常受伤，上面两条不是因为别的原因才通过。
    ///
    /// A boat within reach is still hurt, so the two tests above do not pass for
    /// another reason.
    #[test]
    fn a_vehicle_within_reach_is_hurt() {
        use mc_bamboo_data::registries::entity_type;
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let mut player = player_holding(GameMode::Survival, ItemStack::empty());
        player.attack_strength_ticker = 20;
        region.insert_player(player);
        let boat = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::boat(
                entity_type::OAK_BOAT,
                Vec3::new(1.5, 64.0, 1.5),
            ));

        crate::player_hurt::on_attack(&mut region, id, boat);

        assert!(vehicle_damage(&region, boat) > 0.0);
    }

    /// 末影水晶不是生物，`Player.attack` 对它照样走完非生物那一支：打炸之后记 0.1 饥饿，
    /// `damageStatsAndHearts` 不跑，`DAMAGE_DEALT` 不记也不标脏；一个永久无敌的水晶
    /// `hurtServer` 不成立，一点饥饿都不扣。
    ///
    /// An end crystal is not living, yet `Player.attack` runs the non-living branch on it: once
    /// it blows up the attacker owes 0.1 exhaustion, while `damageStatsAndHearts` is skipped so
    /// `DAMAGE_DEALT` is neither awarded nor dirty; a permanently invulnerable crystal refuses
    /// `hurtServer` and costs no exhaustion at all.
    #[test]
    fn hitting_an_end_crystal_runs_the_non_living_attack_tail() {
        use crate::stats::StatKind;
        use mc_bamboo_data::registries::custom_stat::DAMAGE_DEALT;
        for invulnerable in [false, true] {
            let mut region = Region::new(2, 20, false);
            let id = PlayerId(1);
            let mut player = player_holding(GameMode::Survival, ItemStack::empty());
            player.attack_strength_ticker = 20;
            region.insert_player(player);
            let mut crystal =
                mc_bamboo_blocks::entity::end_crystal::entity(Vec3::new(0.5, 64.0, 2.5));
            if let mc_bamboo_blocks::entity::EntityKind::EndCrystal(data) = &mut crystal.kind {
                data.invulnerable = invulnerable;
            }
            let crystal = region.entities.spawn(crystal);

            on_attack(&mut region, id, crystal);

            let gone = region
                .entities
                .get(crystal)
                .is_none_or(|entity| entity.removed);
            assert_eq!(gone, !invulnerable, "只有能挨打的水晶会炸");
            let player = region.players.get_mut(&id).expect("攻击者");
            let owed = if invulnerable { 0.0 } else { ATTACK_EXHAUSTION };
            assert_eq!(player.pending_exhaustion, owed);
            assert_eq!(player.item_use_stats.custom(DAMAGE_DEALT), 0);
            assert!(
                player
                    .item_use_stats
                    .counter
                    .take_dirty_of(StatKind::Custom)
                    .iter()
                    .all(|&(stat, _)| stat != DAMAGE_DEALT),
                "非生物目标不标脏 DAMAGE_DEALT"
            );
        }
    }

    /// 重锤范围内的玩家和生物按所在段混排，负 z 段排在同 x 的非负 z 段后面。
    ///
    /// Order nearby mobs and players by their home section, with negative z after nonnegative z
    /// within the same x section.
    #[test]
    fn mace_targets_include_players_in_section_order() {
        use mc_bamboo_blocks::entity::{Entity, mob::MobType};

        let mut region = Region::new(2, 20, false);
        let negative_z = Vec3::new(16.5, 64.0, -0.5);
        let left = Vec3::new(15.5, 64.0, 0.5);
        let right = Vec3::new(16.5, 64.0, 0.5);
        let last_mob = region
            .entities
            .spawn(Entity::by_mob_type(MobType::Cow, negative_z));
        let first_mob = region
            .entities
            .spawn(Entity::by_mob_type(MobType::Cow, left));
        let middle_mob = region
            .entities
            .spawn(Entity::by_mob_type(MobType::Cow, right));
        for (id, position) in [(3, left), (1, negative_z), (2, right)] {
            region.insert_player(Player::new(
                PlayerId(id),
                uuid::Uuid::from_u128(id as u128),
                format!("Player{id}"),
                GameMode::Survival,
                mc_bamboo_protocol::packet::play::ClientInformation::default(),
                position,
            ));
        }
        let enemy = Enemy {
            id: region.entities.spawn(Entity::by_mob_type(
                MobType::Cow,
                Vec3::new(16.0, 64.0, 0.0),
            )),
            position: Vec3::new(16.0, 64.0, 0.0),
            dimensions: (0.9, 1.4),
            on_ground: true,
            uuid: [0; 16],
            on_pos: BlockPos::new(16, 63, 0),
        };
        let hits: Vec<_> = collect_mace_targets(&region, PlayerId(4), &enemy)
            .into_iter()
            .map(|target| target.id)
            .collect();
        assert_eq!(hits, [3, first_mob, 2, middle_mob, 1, last_mob]);
    }

    /// `Player.doSweepAttack` 的候选排除盟友（同队，或攻击者驯服的宠物）和标记盔甲架，
    /// 普通盔甲架、别人的狼、不同队的玩家照样挨横扫。
    ///
    /// `Player.doSweepAttack` candidates leave out allies (the same team, or a pet the attacker
    /// tamed) and marker armour stands; a plain stand, someone else's wolf and a player of
    /// another team are still swept.
    #[test]
    fn sweep_targets_skip_allies_and_marker_stands() {
        use mc_bamboo_blocks::entity::{Entity, mob::MobType};

        let mut region = Region::new(2, 20, false);
        let attacker_uuid = uuid::Uuid::from_u128(1);
        let position = Vec3::new(0.5, 64.0, 0.5);
        let target_position = Vec3::new(0.5, 64.0, 2.0);
        let near = Vec3::new(1.2, 64.0, 2.0);
        let main = region
            .entities
            .spawn(Entity::by_mob_type(MobType::Cow, target_position));
        let mut marker = Entity::by_mob_type(MobType::ArmorStand, near);
        marker.with_mob(|_, mob| mob.armor_stand.set_marker(true));
        region.entities.spawn(marker);
        let stand = region
            .entities
            .spawn(Entity::by_mob_type(MobType::ArmorStand, near));
        let pet = |owner: u128| {
            let mut wolf = Entity::by_mob_type(MobType::Wolf, near);
            wolf.with_mob(|_, mob| {
                mc_bamboo_blocks::entity::mob::tame::set_tame(mob, true, false);
                mob.tame.owner = Some(*uuid::Uuid::from_u128(owner).as_bytes());
            });
            wolf
        };
        region.entities.spawn(pet(1));
        let stranger_pet = region.entities.spawn(pet(9));
        let teammate_cow = region
            .entities
            .spawn(Entity::by_mob_type(MobType::Cow, near));
        let teammate_uuid = region
            .entities
            .get(teammate_cow)
            .map(|cow| uuid::Uuid::from_bytes(cow.uuid).to_string())
            .expect("牛在");
        for (id, uuid) in [
            (1, attacker_uuid),
            (2, uuid::Uuid::from_u128(2)),
            (3, uuid::Uuid::from_u128(3)),
        ] {
            let player = Player::new(
                PlayerId(id),
                uuid,
                format!("Player{id}"),
                GameMode::Survival,
                mc_bamboo_protocol::packet::play::ClientInformation::default(),
                if id == 1 { position } else { near },
            );
            region.insert_player(player);
        }
        {
            let board = std::sync::Arc::make_mut(&mut region.global.scoreboard);
            board.insert_team("Player1", 0);
            board.insert_team("Player2", 0);
            board.insert_team(&teammate_uuid, 0);
            board.insert_team("Player3", 1);
        }
        let target = TargetInfo {
            position: target_position,
            entity_type: mc_bamboo_data::registries::entity_type::COW,
            is_living: true,
            health: 10.0,
            dimensions: (0.9, 1.4),
            enemy: None,
            vehicle: false,
        };
        let hits: Vec<_> = collect_sweep_targets(&region, PlayerId(1), main, &target, position)
            .into_iter()
            .map(|target| target.id)
            .collect();
        assert_eq!(hits, [stand, stranger_pet, 3]);
    }

    #[test]
    fn mace_targets_exclude_spectators_creative_flyers_and_marker_stands() {
        use mc_bamboo_blocks::entity::{Entity, mob::MobType};

        let mut region = Region::new(2, 20, false);
        let position = Vec3::new(0.5, 64.0, 0.5);
        let candidate_position = Vec3::new(1.5, 64.0, 0.5);
        let enemy = Enemy {
            id: region
                .entities
                .spawn(Entity::by_mob_type(MobType::Cow, position)),
            position,
            dimensions: (0.9, 1.4),
            on_ground: true,
            uuid: [0; 16],
            on_pos: BlockPos::new(0, 63, 0),
        };
        let mut marker = Entity::by_mob_type(MobType::ArmorStand, candidate_position);
        marker.with_mob(|_, mob| mob.armor_stand.set_marker(true));
        region.entities.spawn(marker);
        let stand = region
            .entities
            .spawn(Entity::by_mob_type(MobType::ArmorStand, candidate_position));
        for (id, mode, flying) in [
            (1, GameMode::Survival, false),
            (2, GameMode::Spectator, true),
            (3, GameMode::Creative, true),
            (4, GameMode::Creative, false),
            (5, GameMode::Adventure, false),
        ] {
            let mut player = Player::new(
                PlayerId(id),
                uuid::Uuid::from_u128(id as u128),
                format!("Player{id}"),
                mode,
                mc_bamboo_protocol::packet::play::ClientInformation::default(),
                candidate_position,
            );
            player.sync.flying = flying;
            region.insert_player(player);
        }
        let hits: Vec<_> = collect_mace_targets(&region, PlayerId(1), &enemy)
            .into_iter()
            .map(|target| target.id)
            .collect();
        assert_eq!(hits, [4, 5, stand]);
    }

    /// 一条龙停在玩家正前方，八个分体都挪到 (0.5, 64, 3)，玩家满充能、悬空下落 2 格（够暴击，
    /// 也够重锤下砸）。返回区域、玩家和龙的编号；龙头分体的编号是龙 + 1。
    ///
    /// A dragon right in front of the player with all eight parts moved to (0.5, 64, 3), and a
    /// fully charged player falling through the air for 2 blocks (enough for a crit and for a
    /// mace smash). Returns the region, the player and the dragon id; the head part is dragon + 1.
    fn dragon_part_region(held: ItemStack) -> (Region, PlayerId, i32) {
        use mc_bamboo_blocks::entity::{Entity, mob::MobType};
        let mut region = Region::new(2, 20, false);
        let mut player = player_holding(GameMode::Survival, held);
        player.attack_strength_ticker = 100;
        player.on_ground = false;
        player.motion.fall_distance = 2.0;
        region.insert_player(player);
        let mut dragon = Entity::by_mob_type(MobType::EnderDragon, Vec3::new(0.5, 64.0, 4.0));
        if let Some(mob) = dragon.kind.mob_mut() {
            for part in &mut mob.dragon.parts {
                part.position = Vec3::new(0.5, 64.0, 3.0);
            }
        }
        let dragon = region.entities.spawn(dragon);
        (region, PlayerId(1), dragon)
    }

    /// 打末影龙的分体照 `Player.attack` 的非活体一支走：`EnderDragonPart` 不是 `LivingEntity`，
    /// 所以不暴击、`damageStatsAndHearts` 不记 `DAMAGE_DEALT`、`setLastHurtMob` 记成空；
    /// `itemAttackInteraction` 的 `hurtEnemy` 换成龙本体，剑照样记 `ITEM_USED`、扣 1 点耐久。
    ///
    /// Hitting a dragon part takes `Player.attack`'s non-living path: `EnderDragonPart` is no
    /// `LivingEntity`, so there is no crit, `damageStatsAndHearts` awards no `DAMAGE_DEALT` and
    /// `setLastHurtMob` stores nothing; `itemAttackInteraction`'s `hurtEnemy` moves on to the
    /// dragon itself, so the sword still awards `ITEM_USED` and spends one durability point.
    #[test]
    fn hitting_a_dragon_part_is_not_a_living_hit() {
        use crate::stats::StatKind;
        use mc_bamboo_data::{items::DIAMOND_SWORD, registries::custom_stat::DAMAGE_DEALT};
        let (mut region, id, dragon) = dragon_part_region(stack(DIAMOND_SWORD));

        on_attack(&mut region, id, dragon + 1);

        let health = region
            .entities
            .get(dragon)
            .and_then(|entity| entity.kind.mob().map(|mob| mob.health))
            .expect("龙");
        assert_eq!(health, 193.0, "不暴击：7 点原样落到龙头上");
        let player = region.players.get_mut(&id).expect("攻击者");
        assert_eq!(player.item_use_stats.custom(DAMAGE_DEALT), 0);
        assert!(
            player
                .item_use_stats
                .counter
                .take_dirty_of(StatKind::Custom)
                .iter()
                .all(|&(stat, _)| stat != DAMAGE_DEALT),
            "分体不标脏 DAMAGE_DEALT"
        );
        assert_eq!(player.item_use_stats.item_used(DIAMOND_SWORD), 1);
        let slot = player.inventory.hand_slot(Hand::Main);
        assert_eq!(
            mc_bamboo_blocks::durability::damage_of(&player.inventory.slots[slot]),
            Some(1)
        );
        let now = player.entity_ticks;
        assert_eq!(player.combat_memory.view(now).last_hurt_mob, None);
        assert_eq!(player.pending_exhaustion, ATTACK_EXHAUSTION);
    }

    /// 重锤下砸的 `levelEvent(2013, enemy.getOnPos(), 750)`：脚正踩在方块顶上（y = 64）、没有
    /// `mainSupportingBlockPos` 时是下面那格（y = 63），有时就是它；不是 `containing(position)`。
    /// 改坏确认：换回 `BlockPos::containing(enemy_position)` 时这条失败。
    ///
    /// The mace smash's `levelEvent(2013, enemy.getOnPos(), 750)`: feet resting on a block top
    /// (y = 64) without a `mainSupportingBlockPos` give the cell below (y = 63), and the
    /// supporting block when there is one; never `containing(position)`.
    /// 摔落 2 格后用剑打：`MaceItem` 的几个方法都不会被调到，不算下砸，伤害类型还是
    /// `player_attack`、不收集范围击退的候选；同样的下落换成重锤才是下砸。
    ///
    /// A sword hit after a two-block fall: none of `MaceItem`'s methods run, so it is no
    /// smash, the damage type stays `player_attack` and no knockback candidates are
    /// collected; the same fall with a mace is a smash.
    #[test]
    fn only_a_mace_turns_a_falling_hit_into_a_smash() {
        use mc_bamboo_blocks::entity::{Entity, mob::DamageKind, mob::MobType};
        for (item, smash) in [
            (mc_bamboo_data::items::DIAMOND_SWORD, false),
            (mc_bamboo_data::items::MACE, true),
        ] {
            let mut region = Region::new(2, 20, false);
            let held = stack(item);
            let mut player = player_holding(GameMode::Survival, held.clone());
            player.attack_strength_ticker = 100;
            player.on_ground = false;
            player.motion.fall_distance = 2.0;
            region.insert_player(player);
            let id = PlayerId(1);
            let cow = region
                .entities
                .spawn(Entity::by_mob_type(MobType::Cow, Vec3::new(0.5, 64.0, 2.0)));
            region
                .entities
                .spawn(Entity::by_mob_type(MobType::Pig, Vec3::new(1.5, 64.0, 2.0)));
            let eye = Vec3::new(0.5, 64.0 + f64::from(1.62_f32), 0.5);
            let target = resolve_target(
                &region,
                id,
                cow,
                eye,
                GameMode::Survival,
                Some((3.0, &held)),
            )
            .expect("够得着");
            let request = AttackRequest {
                id,
                entity_id: cow,
                held,
                ticker: 100,
                position: Vec3::new(0.5, 64.0, 0.5),
                yaw: 0.0,
                base_damage_override: None,
                weapon_hand: Some(Hand::Main),
                touch: false,
            };
            let plan = plan_attack(&mut region, &target, &request).expect("打得出");
            assert_eq!(plan.smash, smash, "{item}");
            assert_eq!(plan.smash_fall_distance, 2.0);
            assert!(!plan.attacker_flying);
            assert_eq!(plan.source.kind == DamageKind::Mace, smash, "{item}");
            assert_eq!(plan.mace_targets.is_empty(), !smash, "{item}");
            assert!(plan.critical);
        }
    }

    #[test]
    fn a_mace_smash_event_sits_at_the_enemys_on_pos() {
        use mc_bamboo_blocks::entity::{Entity, mob::MobType};
        for supporting in [None, Some(BlockPos::new(1, 63, 2))] {
            let mut region = Region::new(2, 20, false);
            let held = stack(mc_bamboo_data::items::MACE);
            let mut player = player_holding(GameMode::Survival, held.clone());
            player.attack_strength_ticker = 100;
            player.on_ground = false;
            player.motion.fall_distance = 2.0;
            region.insert_player(player);
            let id = PlayerId(1);
            let mut cow = Entity::by_mob_type(MobType::Cow, Vec3::new(0.5, 64.0, 2.0));
            cow.main_supporting_block = supporting;
            let cow = region.entities.spawn(cow);
            let eye = Vec3::new(0.5, 64.0 + f64::from(1.62_f32), 0.5);
            let target = resolve_target(
                &region,
                id,
                cow,
                eye,
                GameMode::Survival,
                Some((3.0, &held)),
            )
            .expect("够得着");
            let request = AttackRequest {
                id,
                entity_id: cow,
                held,
                ticker: 100,
                position: Vec3::new(0.5, 64.0, 0.5),
                yaw: 0.0,
                base_damage_override: None,
                weapon_hand: Some(Hand::Main),
                touch: false,
            };
            let plan = plan_attack(&mut region, &target, &request).expect("下砸");
            assert!(plan.smash);
            assert_eq!(
                plan.enemy_on_pos,
                supporting.unwrap_or(BlockPos::new(0, 63, 2))
            );
        }
    }

    /// 重锤下砸打龙的分体：`MaceItem.hurtEnemy` 的对象是龙本体，范围击退的中心是龙、不推龙
    /// 自己；攻击者照样拿到下砸冲量。
    ///
    /// A mace smash on a dragon part: `MaceItem.hurtEnemy` gets the dragon itself, so the area
    /// knockback centres on the dragon and never pushes it, while the attacker still receives
    /// the smash impulse.
    #[test]
    fn a_mace_smash_on_a_dragon_part_centres_on_the_dragon() {
        let (mut region, id, dragon) = dragon_part_region(stack(mc_bamboo_data::items::MACE));

        on_attack(&mut region, id, dragon + 1);

        let delta = region.entities.get(dragon).expect("龙").delta;
        assert_eq!(delta, Vec3::default(), "龙不是自己下砸的击退候选");
        let player = &region.players[&id];
        assert_eq!(player.motion.delta.y, SMASH_IMPULSE_Y);
        assert_eq!(player.motion.fall_distance, 0.0);
    }

    /// 正前方（+Z）两格、悬在眼睛高度的一个实体前面站一个满充能、拿铁长矛的玩家。
    ///
    /// A fully charged player holding an iron spear, facing +Z at a target two blocks away at
    /// eye height.
    fn spear_region(mode: GameMode) -> (Region, PlayerId) {
        let mut region = Region::new(2, 20, false);
        let mut player = player_holding(mode, stack(mc_bamboo_data::items::IRON_SPEAR));
        player.attack_strength_ticker = 100;
        region.insert_player(player);
        (region, PlayerId(1))
    }

    /// 矛刺末影龙：龙本身 `isPickable` 假，刺到的是分体（`Level.getEntities` 把它们排在最后）。
    /// `EnderDragonPart` 不是 `LivingEntity`：`setLastHurtMob` 记成空、不记 `DAMAGE_DEALT`；
    /// `hurtEnemy` 换成龙本体，照样记 `ITEM_USED`、扣 1 点耐久，伤害由龙按分体分派。改坏确认：
    /// 候选不收分体、龙本身照生物算时这条失败。
    ///
    /// A spear meets an ender dragon's parts, not the dragon: the dragon is not pickable and
    /// `Level.getEntities` lists the parts last. `EnderDragonPart` is no `LivingEntity`, so
    /// `setLastHurtMob` stores nothing and `DAMAGE_DEALT` is not awarded, while `hurtEnemy` moves
    /// on to the dragon itself (one `ITEM_USED`, one durability point) and the dragon takes the
    /// damage per part.
    #[test]
    fn a_spear_stab_meets_dragon_parts_instead_of_the_dragon() {
        use mc_bamboo_blocks::entity::{Entity, mob::MobType};
        use mc_bamboo_data::{items::IRON_SPEAR, registries::custom_stat::DAMAGE_DEALT};
        let (mut region, id) = spear_region(GameMode::Survival);
        let mut dragon = Entity::by_mob_type(MobType::EnderDragon, Vec3::new(0.5, 64.0, 4.0));
        if let Some(mob) = dragon.kind.mob_mut() {
            for (index, part) in mob.dragon.parts.iter_mut().enumerate() {
                part.position = if index == 0 {
                    Vec3::new(0.5, 65.0, 2.5)
                } else {
                    Vec3::new(0.5, 64.0, 40.0)
                };
            }
        }
        let dragon = region.entities.spawn(dragon);

        on_stab(&mut region, id);

        let health = region
            .entities
            .get(dragon)
            .and_then(|entity| entity.kind.mob().map(|mob| mob.health))
            .expect("龙");
        assert!(health < 200.0, "龙头分体把伤害交给龙：{health}");
        let player = region.players.get_mut(&id).expect("攻击者");
        assert_eq!(player.item_use_stats.custom(DAMAGE_DEALT), 0);
        assert_eq!(player.item_use_stats.item_used(IRON_SPEAR), 1);
        let slot = player.inventory.hand_slot(Hand::Main);
        assert_eq!(
            mc_bamboo_blocks::durability::damage_of(&player.inventory.slots[slot]),
            Some(1)
        );
        let now = player.entity_ticks;
        assert_eq!(player.combat_memory.view(now).last_hurt_mob, None);
    }

    /// 蓄力冲刺（`KineticWeapon.damageEntities`）先把分体换成 `parentMob`：龙按活体挨打
    /// （`EnderDragon.hurtServer` 算身体那一节），记 `DAMAGE_DEALT`、`lastHurtMob` 是龙，
    /// 记下「刚刺过」的也是龙本身。改坏确认：冲刺照穿刺那样打分体时这条失败。
    ///
    /// The charge (`KineticWeapon.damageEntities`) swaps a part for its `parentMob` first: the
    /// dragon is hit as a living target (`EnderDragon.hurtServer` takes it as the body),
    /// `DAMAGE_DEALT` is awarded, `lastHurtMob` is the dragon, and the dragon itself is what gets
    /// remembered as recently stabbed.
    #[test]
    fn a_spear_charge_hits_the_dragon_itself_through_its_parts() {
        use mc_bamboo_blocks::entity::{Entity, mob::MobType};
        use mc_bamboo_data::registries::custom_stat::DAMAGE_DEALT;
        let (mut region, id) = spear_region(GameMode::Survival);
        let mut dragon = Entity::by_mob_type(MobType::EnderDragon, Vec3::new(0.5, 64.0, 4.0));
        if let Some(mob) = dragon.kind.mob_mut() {
            for (index, part) in mob.dragon.parts.iter_mut().enumerate() {
                part.position = if index < 2 {
                    Vec3::new(0.5, 65.0, 2.5)
                } else {
                    Vec3::new(0.5, 64.0, 40.0)
                };
            }
        }
        let dragon = region.entities.spawn(dragon);
        region
            .players
            .get_mut(&id)
            .expect("玩家")
            .motion
            .known_movement = Vec3::new(0.0, 0.0, 0.5);

        kinetic_tick(&mut region, id, 32);

        let health = region
            .entities
            .get(dragon)
            .and_then(|entity| entity.kind.mob().map(|mob| mob.health))
            .expect("龙");
        assert!(health < 200.0, "龙按身体挨打：{health}");
        let player = region.players.get_mut(&id).expect("攻击者");
        assert!(player.item_use_stats.custom(DAMAGE_DEALT) > 0);
        let now = player.entity_ticks;
        assert_eq!(player.combat_memory.view(now).last_hurt_mob, Some(dragon));
        assert_eq!(
            player
                .recent_kinetic_enemies
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            vec![dragon]
        );
    }

    /// `rememberStabbedEntity` 在三组条件之前：站着不动、条件全假，碰到的牛也记下，
    /// 但不挨打。改坏确认：只记真打到的目标时这条失败。
    ///
    /// `rememberStabbedEntity` comes before the three conditions: standing still with every
    /// condition failing, the touched cow is still remembered, though not hit.
    #[test]
    fn a_spear_charge_remembers_targets_that_fail_every_condition() {
        use mc_bamboo_blocks::entity::Entity;
        let (mut region, id) = spear_region(GameMode::Survival);
        let cow = region
            .entities
            .spawn(Entity::cow(Vec3::new(0.5, 64.5, 2.5)));

        kinetic_tick(&mut region, id, 32);

        let health = region
            .entities
            .get(cow)
            .and_then(|entity| entity.kind.mob().map(|mob| mob.health))
            .expect("牛");
        assert_eq!(health, 10.0);
        let player = region.players.get(&id).expect("攻击者");
        assert_eq!(
            player.recent_kinetic_enemies.get(&cow),
            Some(&player.entity_ticks)
        );
    }

    /// 铁长矛打 2 到 4.5 格：眼睛和最近点之间的打不到，再远一点的、排成一串的都打得到，
    /// 超出最远点和墙后面的打不到。改坏确认：射线从眼睛打到最近点时这条失败。
    ///
    /// An iron spear reaches from 2 to 4.5 blocks: nothing between the eyes and the minimum
    /// range is hit, everything in line beyond it is, and nothing past the maximum or behind a
    /// wall.
    #[test]
    fn a_spear_reaches_between_its_minimum_and_maximum_range() {
        use mc_bamboo_blocks::entity::Entity;
        let hit = |distances: &[f64], wall: Option<i32>| {
            let (mut region, id) = spear_region(GameMode::Survival);
            if let Some(z) = wall {
                assert!(
                    region
                        .chunks
                        .set_block(BlockPos::new(0, 65, z), mc_bamboo_data::blocks::STONE)
                );
            }
            let cows: Vec<_> = distances
                .iter()
                .map(|z| Entity::cow(Vec3::new(0.5, 64.8, 0.5 + z)))
                .map(|cow| region.entities.spawn(cow))
                .collect();
            on_stab(&mut region, id);
            let health = |cow: &i32| {
                let cow = region.entities.get(*cow).expect("牛");
                cow.kind.mob().expect("牛").health
            };
            cows.iter()
                .map(|cow| health(cow) < 10.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(hit(&[1.2, 3.0, 4.5, 6.0], None), [false, true, true, false]);
        assert_eq!(hit(&[3.0, 4.5], Some(4)), [true, false]);
    }

    /// `PiercingWeapon.canHitEntity` 只要 `canBeHitByProjectile`：船也算，`Player.stabAttack`
    /// 走 `VehicleEntity.hurtServer`。
    ///
    /// `PiercingWeapon.canHitEntity` only asks for `canBeHitByProjectile`, which boats pass,
    /// and `Player.stabAttack` runs `VehicleEntity.hurtServer`.
    #[test]
    fn a_spear_stab_hurts_a_boat_in_its_path() {
        use mc_bamboo_data::registries::entity_type;
        let (mut region, id) = spear_region(GameMode::Survival);
        let boat = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::boat(
                entity_type::OAK_BOAT,
                Vec3::new(0.5, 65.3, 2.5),
            ));

        on_stab(&mut region, id);

        assert!(vehicle_damage(&region, boat) > 0.0);
    }

    /// `isPassengerOfSameVehicle`：刺的人坐着的船不在候选里。
    ///
    /// `isPassengerOfSameVehicle`: the boat the attacker rides is not a candidate.
    #[test]
    fn a_spear_stab_skips_the_attackers_own_boat() {
        use mc_bamboo_data::registries::entity_type;
        let (mut region, id) = spear_region(GameMode::Survival);
        let boat = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::boat(
                entity_type::OAK_BOAT,
                Vec3::new(0.5, 65.3, 2.5),
            ));
        region.players.get_mut(&id).expect("玩家").riding.vehicle = Some(boat);

        on_stab(&mut region, id);

        assert_eq!(vehicle_damage(&region, boat), 0.0);
    }

    /// `Invulnerable` 的载具 `isInvulnerableToPiercingWeapon`，射线直接穿过。
    ///
    /// An `Invulnerable` vehicle is `isInvulnerableToPiercingWeapon`; the ray passes through.
    #[test]
    fn a_spear_stab_passes_through_an_invulnerable_minecart() {
        use mc_bamboo_blocks::entity::{Entity, EntityKind, minecart::MinecartKind};
        let (mut region, id) = spear_region(GameMode::Creative);
        let mut entity = Entity::minecart(MinecartKind::Rideable, Vec3::new(0.5, 65.3, 2.5));
        if let EntityKind::Minecart(cart) = &mut entity.kind {
            cart.invulnerable = true;
        }
        let cart = region.entities.spawn(entity);

        on_stab(&mut region, id);

        // 创造模式的攻击者照官方能打无敌载具，所以没受伤只能是因为被过滤掉了。
        // A creative attacker could hurt an invulnerable vehicle, so no damage means filtered.
        assert_eq!(vehicle_damage(&region, cart), 0.0);
        assert!(region.entities.public_at(cart).is_some_and(|p| !p.removed));
    }

    /// 依附实体：`skipAttackInteraction` 用普通攻击打碎画，`stabAttack` 到此为止。
    ///
    /// Attached entities: `skipAttackInteraction` breaks the painting with a plain player
    /// attack and `stabAttack` stops there.
    #[test]
    fn a_spear_stab_breaks_a_painting() {
        use mc_bamboo_core::Direction;
        let (mut region, id) = spear_region(GameMode::Survival);
        let painting = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::painting(
                BlockPos::new(0, 65, 3),
                Direction::North,
                0,
            ));

        on_stab(&mut region, id);

        assert!(
            region
                .entities
                .public_at(painting)
                .is_none_or(|public| public.removed)
        );
    }

    /// 末影水晶 `isPickable`，是矛的候选：`stabAttack` 的 `hurtOrSimulate` 走
    /// `EndCrystal.hurtServer`，一刺就炸；`Invulnerable` 的水晶被射线穿过。
    ///
    /// An end crystal `isPickable`, so it is a spear candidate: `stabAttack`'s
    /// `hurtOrSimulate` runs `EndCrystal.hurtServer` and one stab blows it up; an
    /// `Invulnerable` crystal is passed through.
    #[test]
    fn a_spear_stab_blows_up_an_end_crystal() {
        for invulnerable in [false, true] {
            let (mut region, id) = spear_region(GameMode::Survival);
            let mut crystal =
                mc_bamboo_blocks::entity::end_crystal::entity(Vec3::new(0.5, 64.0, 2.5));
            if let mc_bamboo_blocks::entity::EntityKind::EndCrystal(data) = &mut crystal.kind {
                data.invulnerable = invulnerable;
            }
            let crystal = region.entities.spawn(crystal);

            on_stab(&mut region, id);

            let gone = region
                .entities
                .get(crystal)
                .is_none_or(|entity| entity.removed);
            assert_eq!(gone, !invulnerable, "只有能挨打的水晶会炸");
        }
    }

    /// 潜影弹 `isPickable`，是矛的候选：`ShulkerBullet.hurtServer` 一刺就碎；它不是生物，
    /// 收尾只剩 `lastHurtMob` 清空和饥饿。
    ///
    /// A shulker bullet `isPickable`, so it is a spear candidate: `ShulkerBullet.hurtServer`
    /// breaks it at once; it is no `LivingEntity`, so the tail only clears `lastHurtMob` and
    /// adds exhaustion.
    #[test]
    fn a_spear_stab_breaks_a_shulker_bullet() {
        use mc_bamboo_blocks::entity::{Entity, EntityKind};
        let (mut region, id) = spear_region(GameMode::Survival);
        let bullet = region.entities.spawn(Entity::new(
            EntityKind::ShulkerBullet(Box::default()),
            Vec3::new(0.5, 65.45, 2.5),
        ));

        on_stab(&mut region, id);

        assert!(
            region
                .entities
                .get(bullet)
                .is_none_or(|entity| entity.removed)
        );
        let player = &region.players[&id];
        assert_eq!(player.pending_exhaustion, ATTACK_EXHAUSTION);
        assert_eq!(
            player.combat_memory.view(player.entity_ticks).last_hurt_mob,
            None
        );
    }

    /// 点燃的 TNT 和下落方块都 `isPickable`。TNT 的 `hurtServer` 恒假，带击退的矛照样 `push` 它
    /// （偏航 0 朝 +Z），算命中、走收尾；下落方块 `isAttackable()` 假，`stabAttack` 一开头的
    /// `cannotAttack` 就返回假：不被推、不 `markHurt`、不算命中。改坏确认：下落方块照 TNT 那样
    /// 推时这条失败。
    ///
    /// Primed TNT and falling blocks are both pickable. TNT's `hurtServer` is always false, but
    /// a knockback spear still `push`es it (yaw 0 faces +Z), which counts as a hit with the tail;
    /// a falling block is not `isAttackable()`, so `cannotAttack` at the top of `stabAttack`
    /// returns false: no push, no `markHurt`, no hit.
    #[test]
    fn a_spear_stab_pushes_primed_tnt_but_not_falling_blocks() {
        use mc_bamboo_blocks::entity::Entity;
        for falling in [false, true] {
            let (mut region, id) = spear_region(GameMode::Survival);
            let mut entity = if falling {
                Entity::falling_block(
                    BlockPos::new(0, 65, 2),
                    mc_bamboo_blocks::BlockState(mc_bamboo_data::blocks::SAND),
                )
            } else {
                Entity::primed_tnt(Vec3::new(0.5, 65.0, 2.5), 0.0)
            };
            entity.delta = Vec3::default();
            let uid = region.entities.spawn(entity);
            let hurt_before = region
                .entities
                .get(uid)
                .map(|entity| entity.split().public.outside_sync.hurt);

            on_stab(&mut region, id);

            let entity = region.entities.get(uid).expect("还在");
            assert!(!entity.removed);
            assert_eq!(entity.delta.x, 0.0);
            if falling {
                assert_eq!(entity.delta, Vec3::default());
                assert_eq!(Some(entity.split().public.outside_sync.hurt), hurt_before);
                assert_eq!(region.players[&id].pending_exhaustion, 0.0);
                continue;
            }
            assert!(entity.delta.y >= 0.1, "{:?}", entity.delta);
            assert!(entity.delta.z >= 0.4, "{:?}", entity.delta);
            assert_eq!(region.players[&id].pending_exhaustion, ATTACK_EXHAUSTION);
        }
    }

    /// 风弹在 `#redirectable_projectile` 里：带击退的矛把旋风人的风弹按视线打回去（不走收尾、
    /// 不加饥饿）；玩家的风弹 `noDeflectTicks` 没走完时打不回去，`AbstractWindCharge.push` 是空的，
    /// 速度不动，但击退照样算命中、走收尾。
    ///
    /// Wind charges are `#redirectable_projectile`: a knockback spear sends a breeze's back
    /// along the look (no tail, no exhaustion); a player's within `noDeflectTicks` refuses,
    /// `AbstractWindCharge.push` is a no-op so its velocity stays, yet the knockback counts as a
    /// hit with the tail.
    #[test]
    fn a_spear_stab_deflects_a_wind_charge_once_it_may_be_deflected() {
        use mc_bamboo_blocks::entity::{
            Entity, EntityKind,
            wind_charge::{WindChargeShot, WindChargeVariant},
        };
        for variant in [WindChargeVariant::Breeze, WindChargeVariant::Player] {
            let (mut region, id) = spear_region(GameMode::Survival);
            let uid = region.entities.spawn(Entity::wind_charge(&WindChargeShot {
                position: Vec3::new(0.5, 65.45, 2.5),
                direction: Vec3::new(0.0, 0.0, -1.0),
                power: 0.0,
                uncertainty: 0.0,
                variant,
                owner: None,
                owner_uuid: None,
            }));

            on_stab(&mut region, id);

            let charge = region.entities.get(uid).expect("还在");
            let EntityKind::WindCharge(state) = &charge.kind else {
                panic!("风弹");
            };
            let player = &region.players[&id];
            if variant == WindChargeVariant::Breeze {
                assert_eq!(charge.delta, Vec3::view_vector(player.yaw, player.pitch));
                assert_eq!(state.owner, Some(id.0));
                assert_eq!(player.pending_exhaustion, 0.0);
            } else {
                assert_eq!(charge.delta, Vec3::default());
                assert_eq!(state.owner, None);
                assert_eq!(player.pending_exhaustion, ATTACK_EXHAUSTION);
            }
        }
    }

    /// 带击退的矛把大火球按视线打回去、改认玩家做主人；`Invulnerable` 的大火球
    /// `isInvulnerableToPiercingWeapon`，射线穿过去，火球不动。改坏确认：候选不看大火球的
    /// `invulnerable` 时这条失败。
    ///
    /// A knockback spear sends a large fireball back along the look and makes the player its
    /// owner; an `Invulnerable` one is `isInvulnerableToPiercingWeapon`, so the ray passes
    /// through and the fireball keeps going.
    #[test]
    fn a_spear_stab_passes_through_an_invulnerable_large_fireball() {
        use mc_bamboo_blocks::entity::{Entity, EntityKind};
        for invulnerable in [false, true] {
            let (mut region, id) = spear_region(GameMode::Survival);
            let mut entity = Entity::new(
                EntityKind::LargeFireball(Box::default()),
                Vec3::new(0.5, 65.0, 2.5),
            );
            if let EntityKind::LargeFireball(fireball) = &mut entity.kind {
                fireball.core.invulnerable = invulnerable;
            }
            let uid = region.entities.spawn(entity);

            on_stab(&mut region, id);

            let fireball = region.entities.get(uid).expect("还在");
            let EntityKind::LargeFireball(state) = &fireball.kind else {
                panic!("大火球");
            };
            let player = &region.players[&id];
            if invulnerable {
                assert_eq!(state.core.owner, None);
                assert_eq!(fireball.delta, Vec3::default());
            } else {
                assert_eq!(state.core.owner, Some(id.0));
                assert_eq!(fireball.delta, Vec3::view_vector(player.yaw, player.pitch));
            }
        }
    }

    /// 拿矛左键大火球：`handleAttack` 碰到穿刺武器直接返回，火球不被打回去、冷却不清零。
    ///
    /// A spear in the hand: `handleAttack` returns on a piercing weapon, so the fireball is not
    /// sent back and the cooldown stays.
    #[test]
    fn a_spear_in_hand_does_not_punch_a_fireball_back() {
        use mc_bamboo_blocks::entity::{Entity, EntityKind};
        let (mut region, id) = spear_region(GameMode::Survival);
        let fireball = region.entities.spawn(Entity::new(
            EntityKind::LargeFireball(Box::default()),
            Vec3::new(0.5, 65.3, 2.0),
        ));

        on_attack(&mut region, id, fireball);

        let EntityKind::LargeFireball(state) = &region.entities.get(fireball).expect("还在").kind
        else {
            panic!("大火球");
        };
        assert_eq!(state.core.owner, None);
        assert_eq!(region.players[&id].attack_strength_ticker, 100);
    }

    /// `Invulnerable` 的画 `isInvulnerableToPiercingWeapon`，射线直接穿过：不然生存模式的矛
    /// 打不动它，击退的 `push` 会把它推下墙。
    ///
    /// An `Invulnerable` painting is `isInvulnerableToPiercingWeapon`, so the ray passes
    /// through; otherwise a survival spear would fail to hurt it and the knockback `push`
    /// would knock it off the wall.
    #[test]
    fn a_spear_stab_passes_through_an_invulnerable_painting() {
        use mc_bamboo_blocks::entity::{Entity, EntityKind};
        use mc_bamboo_core::Direction;
        let (mut region, id) = spear_region(GameMode::Survival);
        let mut entity = Entity::painting(BlockPos::new(0, 65, 3), Direction::North, 0);
        if let EntityKind::Painting(painting) = &mut entity.kind {
            painting.invulnerable = true;
        }
        let painting = region.entities.spawn(entity);

        on_stab(&mut region, id);

        assert!(
            region
                .entities
                .public_at(painting)
                .is_some_and(|public| !public.removed)
        );
    }

    /// 拴绳结和画一样：`Invulnerable` 时 `isInvulnerableToPiercingWeapon`，矛的射线穿过去；
    /// 不无敌的一刺就掉。改坏确认：候选不看拴绳结的 `invulnerable` 时这条失败。
    ///
    /// Leash knots work like paintings: an `Invulnerable` one is
    /// `isInvulnerableToPiercingWeapon` and the spear ray passes through, while a vulnerable
    /// one breaks on the first stab.
    #[test]
    fn a_spear_stab_passes_through_an_invulnerable_leash_knot() {
        use mc_bamboo_blocks::entity::{Entity, EntityKind};
        for invulnerable in [false, true] {
            let (mut region, id) = spear_region(GameMode::Survival);
            let mut entity = Entity::leash_knot(BlockPos::new(0, 65, 3));
            if let EntityKind::LeashKnot(knot) = &mut entity.kind {
                knot.invulnerable = invulnerable;
            }
            let knot = region.entities.spawn(entity);

            on_stab(&mut region, id);

            let alive = region
                .entities
                .public_at(knot)
                .is_some_and(|public| !public.removed);
            assert_eq!(alive, invulnerable);
        }
    }

    /// 官方 `ApplyMobEffect` 对节肢杀手的三次取数全来自受害者自己的随机源，
    /// 顺序是 `nextInt(1)`、时长、等级；等级恒为 3，L=1 时时长恒 30 刻。
    ///
    /// Vanilla `ApplyMobEffect` for Bane of Arthropods makes all three draws from
    /// the victim's random in the order `nextInt(1)`, duration, amplifier. The
    /// amplifier is always 3 and L=1 always yields 30 ticks.
    #[test]
    fn bane_slowness_draws_three_times_from_the_mob_random() {
        let mut random = JavaRandom::new(12_345);
        let mut reference = JavaRandom::new(12_345);
        let (ticks, amplifier) = bane_slowness(&mut random, 1);
        let _ = reference.next_int_bounded(1);
        let _ = reference.next_float();
        let _ = reference.next_float();
        assert_eq!(ticks, 30, "L=1 duration is the constant 1.5s");
        assert_eq!(amplifier, 3);
        // 三次取数之后两个随机源的状态一致。
        // Both sources are in the same state after the three draws.
        assert_eq!(random.next_long(), reference.next_long());

        // L=3：时长落在 [30, 50) 刻。
        // L=3: the duration lands in [30, 50) ticks.
        let mut random = JavaRandom::new(7);
        let mut reference = JavaRandom::new(7);
        let (ticks, _) = bane_slowness(&mut random, 3);
        let _ = reference.next_int_bounded(1);
        let duration = reference.next_float() * (2.5 - 1.5) + 1.5;
        assert_eq!(ticks, (duration * 20.0).round() as i32);
        assert!((30..50).contains(&ticks), "{ticks}");
    }

    /// 攻击路径确实从**受害者**的随机源取数：打完蜘蛛后它的随机源正好前进三次，
    /// 缓慢时长与按同样三次取数算出来的一致。世界随机源不在这一步被消耗。
    ///
    /// The attack path really draws from the **victim's** random: after hitting a
    /// spider its random is exactly three draws ahead and the Slowness duration
    /// matches the same three draws. The world random is not touched here.
    #[test]
    fn bane_slowness_draws_from_the_victim_in_the_attack_path() {
        use mc_bamboo_blocks::entity::mob::MobType;

        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let player = Player::new(
            id,
            uuid::Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        region.insert_player(player);
        let slot = region.players[&id].inventory.hand_slot(Hand::Main);
        region.players.get_mut(&id).unwrap().inventory.slots[slot] = enchanted(
            mc_bamboo_data::items::DIAMOND_SWORD,
            "minecraft:bane_of_arthropods",
            3,
        );
        crate::player_attributes::rebuild(&mut region);
        region.players.get_mut(&id).unwrap().attack_strength_ticker = 100;
        let spider = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::by_mob_type(
                MobType::Spider,
                Vec3::new(2.5, 64.0, 0.5),
            ));
        let before = region.entities.get(spider).expect("spider").random;
        let sword = enchanted(
            mc_bamboo_data::items::DIAMOND_SWORD,
            "minecraft:bane_of_arthropods",
            3,
        );
        // 直接调 `land_attack` 命中后调的 `post_attack_effects`，跳过 `hurt_mob`
        // 里受伤音高的两次取数，才能精确锁住这三次。
        //
        // Call the `post_attack_effects` that `land_attack` runs on a hit,
        // skipping the two hurt-sound pitch draws inside `hurt_mob`, so the
        // three draws can be pinned exactly.
        let mut expected = before;
        let (ticks, amplifier) = bane_slowness(&mut expected, 3);
        {
            let (mut level, block_ticks) = region.block_level();
            let mut world = World::new(&mut level, block_ticks);
            post_attack_effects(
                &mut world,
                spider,
                &sword,
                mc_bamboo_data::registries::entity_type::SPIDER,
                false,
                None,
            );
        }

        let entity = region.entities.get(spider).expect("spider");
        let effect = entity
            .kind
            .mob()
            .and_then(|mob| mob.effects.get(mob_effect::SLOWNESS))
            .expect("Bane of Arthropods applies Slowness");
        assert_eq!(effect.duration, ticks);
        assert_eq!(effect.amplifier, amplifier);
        assert_eq!(
            entity.random.state(),
            expected.state(),
            "the victim random advanced by exactly the three ApplyMobEffect draws"
        );
    }

    /// 完整的 `on_attack` 走到节肢杀手：蜘蛛被挂上缓慢 IV（等级 3），时长落在
    /// `[30, 50)` 刻。这里不复述精确取数——`hurt_mob` 的受伤音高也会消耗两次
    /// 受害者随机数，精确值由上面那条直接调 `post_attack_effects` 的测试锁住。
    ///
    /// The full `on_attack` reaches Bane of Arthropods: the spider gets Slowness IV
    /// (amplifier 3) for `[30, 50)` ticks. This does not pin the exact draw because
    /// `hurt_mob`'s hurt-sound pitch also consumes two victim draws; the exact
    /// values are pinned by the `post_attack_effects` test above.
    #[test]
    fn attack_applies_bane_slowness_to_a_spider() {
        use mc_bamboo_blocks::entity::mob::MobType;

        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let player = Player::new(
            id,
            uuid::Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        region.insert_player(player);
        let slot = region.players[&id].inventory.hand_slot(Hand::Main);
        region.players.get_mut(&id).unwrap().inventory.slots[slot] = enchanted(
            mc_bamboo_data::items::DIAMOND_SWORD,
            "minecraft:bane_of_arthropods",
            3,
        );
        crate::player_attributes::rebuild(&mut region);
        region.players.get_mut(&id).unwrap().attack_strength_ticker = 100;
        let spider = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::by_mob_type(
                MobType::Spider,
                Vec3::new(2.5, 64.0, 0.5),
            ));

        on_attack(&mut region, id, spider);

        let entity = region.entities.get(spider).expect("spider");
        let effect = entity
            .kind
            .mob()
            .and_then(|mob| mob.effects.get(mob_effect::SLOWNESS))
            .expect("Bane of Arthropods applies Slowness");
        assert_eq!(effect.amplifier, 3);
        assert!((30..50).contains(&effect.duration), "{}", effect.duration);
    }

    /// 包新增的附魔按定义生效：一把带包里“霜咬”（命中给目标缓慢 II，时长 `[2, 2 + 等级]` 秒）
    /// 的剑打牛，牛挂上缓慢；包把锋利改成每级加 5 点，加成按包的数字算。
    ///
    /// A pack's new enchantment takes effect from its definition: hitting a cow with a sword
    /// carrying the pack's "frostbite" (Slowness II on the victim for `[2, 2 + level]` seconds)
    /// leaves the cow slowed; the pack's sharpness, +5 per level, adds by the pack's numbers.
    #[test]
    fn a_pack_enchantment_runs_on_a_melee_hit() {
        use mc_bamboo_blocks::entity::Entity;

        let root = std::env::temp_dir().join(format!(
            "bamboo-attack-pack-enchantment-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let write = |relative: &str, text: &str| {
            let path = root.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "frost/pack.mcmeta",
            r#"{"pack": {"description": "x", "min_format": 121, "max_format": 121}}"#,
        );
        write(
            "frost/data/probe/enchantment/frostbite.json",
            r##"{"description":"Frostbite","supported_items":"#minecraft:enchantable/weapon","weight":2,"max_level":3,"min_cost":{"base":5,"per_level_above_first":8},"max_cost":{"base":25,"per_level_above_first":8},"anvil_cost":4,"slots":["mainhand"],"effects":{"minecraft:post_attack":[{"enchanted":"attacker","affected":"victim","effect":{"type":"minecraft:apply_mob_effect","to_apply":"minecraft:slowness","min_duration":2,"max_duration":{"type":"minecraft:linear","base":3,"per_level_above_first":1},"min_amplifier":1,"max_amplifier":1}}]}}"##,
        );
        write(
            "frost/data/minecraft/enchantment/sharpness.json",
            r##"{"description":"Keen","supported_items":"#minecraft:enchantable/sharp_weapon","weight":3,"max_level":2,"min_cost":{"base":1,"per_level_above_first":11},"max_cost":{"base":21,"per_level_above_first":11},"anvil_cost":2,"slots":["mainhand"],"effects":{"minecraft:damage":[{"effect":{"type":"minecraft:add","value":{"type":"minecraft:linear","base":5,"per_level_above_first":5}}}]}}"##,
        );
        let config = mc_bamboo_datapack::PackConfig {
            enabled: vec!["vanilla".to_owned(), "file/frost".to_owned()],
            disabled: Vec::new(),
        };
        let packs = crate::datapack::PackState::open(Some(root.clone()), &config, 2).unwrap();
        let bound = packs.data.bind();

        let frostbite = mc_bamboo_loot::enchantment_id("probe:frostbite").expect("registered");
        let sharpness = mc_bamboo_loot::enchantment_id("minecraft:sharpness").expect("有锋利");
        let mut patch = ComponentPatch::new();
        patch.put(
            kinds::ENCHANTMENTS,
            PatchEntry::Set(ComponentValue::Enchantments(vec![
                (frostbite, 1),
                (sharpness, 2),
            ])),
        );
        let (added, removed) = patch.to_opaque();
        let sword = ItemStack {
            item: mc_bamboo_data::items::DIAMOND_SWORD,
            count: 1,
            bundle_selected: None,
            added,
            removed,
        };
        assert_eq!(
            mc_bamboo_blocks::entity::weapon::damage_bonus(
                &sword,
                mc_bamboo_data::registries::entity_type::COW,
                &mut || 0.0
            ),
            10.0
        );

        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let player = Player::new(
            id,
            uuid::Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        region.insert_player(player);
        let slot = region.players[&id].inventory.hand_slot(Hand::Main);
        region.players.get_mut(&id).unwrap().inventory.slots[slot] = sword;
        crate::player_attributes::rebuild(&mut region);
        region.players.get_mut(&id).unwrap().attack_strength_ticker = 100;
        let cow = region
            .entities
            .spawn(Entity::cow(Vec3::new(2.5, 64.0, 0.5)));

        on_attack(&mut region, id, cow);

        let entity = region.entities.get(cow).expect("cow");
        let effect = entity
            .kind
            .mob()
            .and_then(|mob| mob.effects.get(mob_effect::SLOWNESS))
            .expect("frostbite applies Slowness");
        assert_eq!(effect.amplifier, 1);
        assert!((40..=60).contains(&effect.duration), "{}", effect.duration);
        drop(bound);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn dropped_experience(region: &Region) -> i32 {
        use mc_bamboo_blocks::entity::EntityKind;

        region
            .entities
            .iter()
            .filter_map(|entity| match &entity.kind {
                EntityKind::ExperienceOrb(orb) if !entity.removed => Some(orb.value * orb.count),
                _ => None,
            })
            .sum()
    }

    // 50 拆成 37 + 7 + 3 + 3。两颗 3 点球可能合并，拾取一次只消耗一份。
    // 50 splits into 37 + 7 + 3 + 3. The two threes can merge; each pickup takes one.
    #[test]
    fn merged_death_experience_is_counted_once_per_pickup() {
        use mc_bamboo_blocks::entity::{Entity, EntityKind};

        let mut region = Region::new(2, 20, false);
        let player = player_holding(GameMode::Survival, ItemStack::empty());
        let id = player.id;
        let mut merged = Entity::experience_orb(player.position(), 3);
        let EntityKind::ExperienceOrb(orb) = &mut merged.kind else {
            unreachable!()
        };
        orb.count = 2;
        region.insert_player(player);
        region.entities.spawn(merged);
        assert_eq!(dropped_experience(&region), 6);
        for (remaining, collected) in [(3, 3), (3, 3), (0, 6)] {
            crate::drops::pickup_nearby(&mut region);
            assert_eq!(dropped_experience(&region), remaining);
            assert_eq!(region.players[&id].experience.total, collected);
        }
    }

    /// 包里的 `mob_experience` 按定义改死亡经验：一把带“赏金”（目标是牛时 `set 50`）和包里
    /// 每级加 5 的锋利 II 的剑一击打死牛，掉的经验球加起来正好 50；没有赏金时是原版的
    /// `1 + nextInt(3)`。
    ///
    /// A pack's `mob_experience` changes death experience per its definition: a sword carrying
    /// "bounty" (`set 50` when the target is a cow) and the pack's +5 per level Sharpness II kills
    /// a cow in one blow, and the dropped orbs add up to exactly 50; without the bounty it is the
    /// vanilla `1 + nextInt(3)`.
    #[test]
    fn a_pack_mob_experience_effect_sets_the_death_experience() {
        use mc_bamboo_blocks::entity::Entity;

        let root =
            std::env::temp_dir().join(format!("bamboo-attack-pack-bounty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |relative: &str, text: &str| {
            let path = root.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "bounty/pack.mcmeta",
            r#"{"pack": {"description": "x", "min_format": 121, "max_format": 121}}"#,
        );
        write(
            "bounty/data/probe/enchantment/bounty.json",
            r##"{"description":"Bounty","supported_items":"#minecraft:enchantable/weapon","weight":2,"max_level":1,"min_cost":{"base":5,"per_level_above_first":8},"max_cost":{"base":25,"per_level_above_first":8},"anvil_cost":4,"slots":["mainhand"],"effects":{"minecraft:mob_experience":[{"effect":{"type":"minecraft:set","value":50},"requirements":{"type":"minecraft:entity_properties","entity":"this","predicate":{"minecraft:entity_type":"minecraft:cow"}}}]}}"##,
        );
        write(
            "bounty/data/minecraft/enchantment/sharpness.json",
            r##"{"description":"Keen","supported_items":"#minecraft:enchantable/sharp_weapon","weight":3,"max_level":2,"min_cost":{"base":1,"per_level_above_first":11},"max_cost":{"base":21,"per_level_above_first":11},"anvil_cost":2,"slots":["mainhand"],"effects":{"minecraft:damage":[{"effect":{"type":"minecraft:add","value":{"type":"minecraft:linear","base":5,"per_level_above_first":5}}}]}}"##,
        );
        let config = mc_bamboo_datapack::PackConfig {
            enabled: vec!["vanilla".to_owned(), "file/bounty".to_owned()],
            disabled: Vec::new(),
        };
        let packs = crate::datapack::PackState::open(Some(root.clone()), &config, 2).unwrap();
        let bound = packs.data.bind();

        let orbs_after_kill = |with_bounty: bool| {
            let bounty = mc_bamboo_loot::enchantment_id("probe:bounty").expect("registered");
            let sharpness = mc_bamboo_loot::enchantment_id("minecraft:sharpness").expect("有锋利");
            let mut levels = vec![(sharpness, 2)];
            if with_bounty {
                levels.push((bounty, 1));
            }
            let mut patch = ComponentPatch::new();
            patch.put(
                kinds::ENCHANTMENTS,
                PatchEntry::Set(ComponentValue::Enchantments(levels)),
            );
            let (added, removed) = patch.to_opaque();
            let sword = ItemStack {
                item: mc_bamboo_data::items::DIAMOND_SWORD,
                count: 1,
                bundle_selected: None,
                added,
                removed,
            };
            let mut region = Region::new(2, 20, false);
            let id = PlayerId(1);
            region.insert_player(Player::new(
                id,
                uuid::Uuid::nil(),
                "Test".to_owned(),
                GameMode::Survival,
                mc_bamboo_protocol::packet::play::ClientInformation::default(),
                Vec3::new(0.5, 64.0, 0.5),
            ));
            let slot = region.players[&id].inventory.hand_slot(Hand::Main);
            region.players.get_mut(&id).unwrap().inventory.slots[slot] = sword;
            crate::player_attributes::rebuild(&mut region);
            region.players.get_mut(&id).unwrap().attack_strength_ticker = 100;
            let cow = region
                .entities
                .spawn(Entity::cow(Vec3::new(1.5, 64.0, 0.5)));
            on_attack(&mut region, id, cow);
            let dropped = dropped_experience(&region);
            // 最多四次拾取，每次间隔两刻。
            // At most four pickups, two ticks apart.
            for _ in 0..8 {
                crate::drops::pickup_nearby(&mut region);
            }
            assert_eq!(region.players[&id].experience.total, dropped);
            assert_eq!(dropped_experience(&region), 0);
            dropped
        };
        assert_eq!(orbs_after_kill(true), 50);
        assert!((1..=3).contains(&orbs_after_kill(false)));
        drop(bound);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 创造模式攻击者横扫时，官方 `doSweepAttack` 复用的 `damageSource` 带着
    /// `isCreativePlayer()`，能绕过被横扫目标的临时无敌帧。横扫来源如果写死成
    /// 非创造，带无敌帧的第二头牛就漏了伤害。
    ///
    /// A creative attacker's sweep reuses the `damageSource` from `Player.attack`,
    /// whose `isCreativePlayer()` bypasses the swept target's temporary
    /// invulnerability. Hard-coding the sweep source as non-creative would drop
    /// the damage on an invulnerable second cow.
    #[test]
    fn creative_sweep_bypasses_swept_target_invulnerability() {
        use mc_bamboo_blocks::entity::Entity;

        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            uuid::Uuid::nil(),
            "Test".to_owned(),
            GameMode::Creative,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        player.on_ground = true;
        player.motion.fall_distance = 0.0;
        player.attack_strength_ticker = 100;
        region.insert_player(player);
        let sword = stack(mc_bamboo_data::items::DIAMOND_SWORD);
        let slot = region.players[&id].inventory.hand_slot(Hand::Main);
        region.players.get_mut(&id).unwrap().inventory.slots[slot] = sword.clone();
        region.players.get_mut(&id).unwrap().last_main_hand_item = sword;
        crate::player_attributes::rebuild(&mut region);
        let main = region
            .entities
            .spawn(Entity::cow(Vec3::new(2.5, 64.0, 0.5)));
        let swept = region
            .entities
            .spawn(Entity::cow(Vec3::new(3.0, 64.0, 0.5)));
        // 临时无敌帧：只有 `creative_player` 为真的伤害源能打进去。
        // Temporary invulnerability: only a `creative_player` source gets through.
        region.entities.with_mut(swept, |entity| {
            if let Some(mob) = entity.kind.mob_mut() {
                mob.invulnerable_time = 10;
            }
        });
        let cow_health = |region: &Region, uid: i32| {
            region
                .entities
                .get(uid)
                .and_then(|entity| entity.kind.mob().map(|mob| mob.health))
                .unwrap_or(0.0)
        };
        let before = cow_health(&region, swept);

        on_attack(&mut region, id, main);

        let after = cow_health(&region, swept);
        assert!(
            after < before,
            "a creative sweep must bypass the swept target's invulnerability"
        );
    }

    #[test]
    fn knockback_and_sweeping_use_the_generated_formulas() {
        let knock = enchanted(
            mc_bamboo_data::items::DIAMOND_SWORD,
            "minecraft:knockback",
            2,
        );
        let knock_player = player_holding(GameMode::Survival, knock.clone());
        assert_eq!(
            attack_knockback_amount(&knock_player, &knock, &LegacyRandom::new(0)),
            1.0
        );
        let sweeping = enchanted(
            mc_bamboo_data::items::DIAMOND_SWORD,
            "minecraft:sweeping_edge",
            3,
        );
        let sweep_player = player_holding(GameMode::Survival, sweeping);
        assert_eq!(sweeping_ratio(&sweep_player), 0.75);
        let plain_player = player_holding(
            GameMode::Survival,
            stack(mc_bamboo_data::items::DIAMOND_SWORD),
        );
        assert_eq!(sweeping_ratio(&plain_player), 0.0);
    }

    #[test]
    fn strength_ticker_resets_on_item_swap_and_punch() {
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            uuid::Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        player.attack_strength_ticker = 7;
        region.insert_player(player);
        // 主手没换，`aiStep` 只把计数加一。
        //
        // No item swap: `aiStep` only increments the ticker.
        tick(&mut region);
        assert_eq!(region.players[&id].attack_strength_ticker, 8);

        // 把主手换成另一种物品，下一刻重置冷却。
        //
        // Swapping the main-hand item resets the cooldown on the next tick.
        let slot = region.players[&id].inventory.hand_slot(Hand::Main);
        region.players.get_mut(&id).unwrap().inventory.slots[slot] =
            stack(mc_bamboo_data::items::DIAMOND_SWORD);
        tick(&mut region);
        assert_eq!(region.players[&id].attack_strength_ticker, 0);

        region.players.get_mut(&id).unwrap().attack_strength_ticker = 12;
        on_punch(&mut region, id);
        assert_eq!(region.players[&id].attack_strength_ticker, 0);
    }

    /// 官方 `Player.aiStep` 的内层判据是 `ItemStack.isSameItem`，只比物品 ID：
    /// 攻击扣耐久（写 `DAMAGE` 组件）、附魔组件变化都只刷新缓存，不清冷却；
    /// 换成另一种物品才清。这条测试锁住「同物品不同组件」不重置冷却，
    /// 否则每次攻击扣完耐久，下一刻冷却就被自己清掉。
    ///
    /// Vanilla `Player.aiStep`'s inner check is `ItemStack.isSameItem`, item id
    /// only: a durability hit (writing the `DAMAGE` component) or an enchantment
    /// change only refreshes the cache, while swapping the item resets the
    /// cooldown. This guards that a component-only change keeps the cooldown,
    /// so an attack cannot clear its own charge on the next tick.
    #[test]
    fn component_only_changes_keep_the_attack_cooldown() {
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let player = Player::new(
            id,
            uuid::Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        region.insert_player(player);
        let slot = region.players[&id].inventory.hand_slot(Hand::Main);

        // 主手放剑、缓存对齐到同一把剑，模拟 `aiStep` 已经同步过；ticker 给 7。
        // Put a sword in hand and align the cache to the same stack, as if
        // `aiStep` already synced it; start the ticker at 7.
        let bare = stack(mc_bamboo_data::items::DIAMOND_SWORD);
        region.players.get_mut(&id).unwrap().inventory.slots[slot] = bare.clone();
        region.players.get_mut(&id).unwrap().last_main_hand_item = bare.clone();
        region.players.get_mut(&id).unwrap().attack_strength_ticker = 7;

        // 耐久：攻击扣 5 点耐久写入 `DAMAGE` 组件，物品 ID 不变。
        // Durability: a 5-point hit writes the `DAMAGE` component; item id unchanged.
        let mut damaged = bare.clone();
        mc_bamboo_blocks::durability::set_damage_value(&mut damaged, 5);
        assert!(damaged.is_same_item(&bare), "same sword id");
        assert_ne!(damaged, bare, "a durability hit changes the components");
        region.players.get_mut(&id).unwrap().inventory.slots[slot] = damaged.clone();
        tick(&mut region);
        assert_eq!(region.players[&id].attack_strength_ticker, 8);

        // 附魔：换成带锋利的同一把剑，仍是同物品不同组件。
        // Enchantment: the same sword with Sharpness, still same item, new components.
        let sharp = enchanted(
            mc_bamboo_data::items::DIAMOND_SWORD,
            "minecraft:sharpness",
            1,
        );
        assert!(sharp.is_same_item(&damaged));
        assert_ne!(sharp, damaged);
        region.players.get_mut(&id).unwrap().inventory.slots[slot] = sharp;
        tick(&mut region);
        assert_eq!(region.players[&id].attack_strength_ticker, 9);

        // 换成另一种物品才真的重置冷却。
        // Only swapping to a different item resets the cooldown.
        region.players.get_mut(&id).unwrap().inventory.slots[slot] =
            stack(mc_bamboo_data::items::DIAMOND_AXE);
        tick(&mut region);
        assert_eq!(region.players[&id].attack_strength_ticker, 0);
    }

    /// 官方 `Player.causeExtraKnockback` 在 `knockbackAmount > 0` 的命中之后
    /// 把攻击者水平速度 ×0.6 并 `setSprinting(false)`。
    ///
    /// Vanilla `Player.causeExtraKnockback` damps the attacker's horizontal
    /// velocity by 0.6 and calls `setSprinting(false)` after a hit whose
    /// `knockbackAmount > 0`.
    #[test]
    fn extra_knockback_damps_the_attacker_and_stops_sprint() {
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            uuid::Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        player.motion.delta = Vec3::new(1.0, 0.0, -0.5);
        region.insert_player(player);
        entity_sync::set_sprinting(&mut region, id, true);
        assert!(region.players[&id].sync.is_sprinting());

        damp_attacker(&mut region, id);

        let player = &region.players[&id];
        assert!(!player.sync.is_sprinting(), "sprint must be cancelled");
        assert!((player.motion.delta.x - 0.6).abs() < 1.0e-9);
        assert_eq!(player.motion.delta.y, 0.0);
        assert!((player.motion.delta.z + 0.3).abs() < 1.0e-9);
    }

    /// `getAttributeValue(ENTITY_INTERACTION_RANGE)`：生存 3.0，创造再 +2.0。
    /// 攻击距离用它算，不是方块交互的 4.5。
    ///
    /// `getAttributeValue(ENTITY_INTERACTION_RANGE)`: 3.0 in survival and 3.0 +
    /// 2.0 in creative. Attack reach uses it, not the 4.5 block-interaction one.
    #[test]
    fn entity_interaction_range_follows_the_creative_modifier() {
        let reach = |mode| {
            player_holding(mode, ItemStack::empty())
                .attributes
                .value(attribute::ENTITY_INTERACTION_RANGE) as f32
        };
        assert_eq!(reach(GameMode::Survival), 3.0);
        assert_eq!(reach(GameMode::Creative), 5.0);
        assert_eq!(reach(GameMode::Adventure), 3.0);
    }

    /// 没有 `ATTACK_RANGE` 组件的武器走 `AttackRange.defaultFor`：上限是实体
    /// 交互距离、缓冲 3.0，闭区间；创造模式用 `maxCreativeReach`。
    ///
    /// A weapon without an `ATTACK_RANGE` component uses
    /// `AttackRange.defaultFor`: the eye-to-box distance must lie in the closed
    /// `[−3.0, max + 3.0]` window, and creative uses `maxCreativeReach`.
    #[test]
    fn default_attack_range_uses_the_entity_interaction_range() {
        let empty = ItemStack::empty();
        let range = attack_range(&empty, 3.0);
        assert_eq!(range.max_reach, 3.0);
        assert_eq!(range.max_creative_reach, 3.0);
        assert_eq!(range.hitbox_margin, 0.0);

        // 眼睛高度 1.62、牛盒 0.9×1.4：D=6.4 时距离约 5.96（命中），
        // D=6.5 时约 6.06（超出 6.0）。
        //
        // Eye at 1.62 and a 0.9×1.4 cow box: D=6.4 gives about 5.96 (hit),
        // D=6.5 gives about 6.06 (past the 6.0 limit).
        let eye = Vec3::new(0.5, 65.62, 0.5);
        let near = entity_bounds(Vec3::new(6.9, 64.0, 0.5), (0.9, 1.4));
        let far = entity_bounds(Vec3::new(7.0, 64.0, 0.5), (0.9, 1.4));
        assert!(range.is_in_range(eye, near, ATTACK_RANGE_BUFFER, false));
        assert!(!range.is_in_range(eye, far, ATTACK_RANGE_BUFFER, false));

        // 创造模式上限 8.0：同一头牛在生存打不到，创造打得到。
        //
        // Creative max is 8.0, so the same cow is out of survival reach but
        // inside creative reach.
        let creative_range = attack_range(&empty, 5.0);
        assert!(creative_range.is_in_range(eye, far, ATTACK_RANGE_BUFFER, true));
    }

    /// 边界是闭区间：距离正好等于上限时仍然算命中（`isInRange` 用 `<=`）。
    ///
    /// The bounds are closed: a distance exactly at the limit still hits
    /// (`isInRange` uses `<=`).
    /// `LivingEntity.getAttackRangeWith(weaponItem)`：武器上的 `ATTACK_RANGE`
    /// 组件逐字段覆盖 `defaultFor`，玩家攻击者读 min/max（创造读 min/maxCreative），
    /// `hitbox_margin` 同时放宽下界和上界。`mob_factor` 只对非玩家生效。
    ///
    /// `LivingEntity.getAttackRangeWith(weaponItem)`: an `ATTACK_RANGE`
    /// component overrides `defaultFor` field by field. Player attackers read
    /// min/max (creative reads min/maxCreative); `hitbox_margin` widens both
    /// ends. `mob_factor` only applies to non-player attackers.
    #[test]
    fn a_weapon_attack_range_component_overrides_the_default() {
        let mut patch = ComponentPatch::new();
        patch.put(
            kinds::ATTACK_RANGE,
            PatchEntry::Set(ComponentValue::AttackRange {
                min_reach: 2.0,
                max_reach: 4.0,
                min_creative_reach: 1.0,
                max_creative_reach: 7.0,
                hitbox_margin: 0.5,
                mob_factor: 0.25,
            }),
        );
        let (added, removed) = patch.to_opaque();
        let weapon = ItemStack {
            item: mc_bamboo_data::items::DIAMOND_SWORD,
            count: 1,
            bundle_selected: None,
            added,
            removed,
        };
        assert_eq!(
            attack_range(&weapon, 3.0),
            AttackRange {
                min_reach: 2.0,
                max_reach: 4.0,
                min_creative_reach: 1.0,
                max_creative_reach: 7.0,
                hitbox_margin: 0.5,
            }
        );
        // `isInRange` 的窗口是 `[min − margin − buffer, max + margin + buffer]`：
        // 眼睛到盒子的距离正好 3.0 时，下界 2.0 − 0.5 − 3.0 = −1.5，
        // 上界 4.0 + 0.5 + 3.0 = 7.5，落在里面。创造模式的上界是 10.5。
        //
        // `isInRange` uses `[min − margin − buffer, max + margin + buffer]`.
        let eye = Vec3::new(0.5, 64.0, 0.5);
        let bounds = Aabb::new(3.5, 63.5, 0.0, 4.0, 65.0, 1.0);
        let range = attack_range(&weapon, 3.0);
        assert!(range.is_in_range(eye, bounds, ATTACK_RANGE_BUFFER, false));
        assert!(range.is_in_range(eye, bounds, ATTACK_RANGE_BUFFER, true));
        // 没有组件时同一个盒子也在范围内，但上界只有 6.0：更远的盒子只有带
        // 组件的武器（或创造模式）够得到。
        //
        // Without the component the same box is still in range, but the upper
        // limit is 6.0: a farther box needs the component or creative mode.
        let far = Aabb::new(7.9, 63.5, 0.0, 8.4, 65.0, 1.0);
        assert!(!attack_range(&ItemStack::empty(), 3.0).is_in_range(
            eye,
            far,
            ATTACK_RANGE_BUFFER,
            false
        ));
        assert!(range.is_in_range(eye, far, ATTACK_RANGE_BUFFER, false));
    }

    /// `resolve_target` 对玩家目标用 `Player.bounding_box()` 的真实尺寸：
    /// 蹲下时只有 1.5 高（站着是 1.8），横扫盒和伤害指示粒子都读这个尺寸。
    /// 写死站立尺寸会让蹲着的受害者被当成更高的盒子。
    ///
    /// `resolve_target` takes the player target's size from its real
    /// `bounding_box()`: crouching is 1.5 tall (standing 1.8), and both the
    /// sweep box and the damage-indicator particle read it. Hard-coding the
    /// standing height would model a crouching victim as a taller box.
    #[test]
    fn a_crouching_player_target_keeps_its_real_collision_box() {
        let mut region = Region::new(2, 20, false);
        let attacker = PlayerId(1);
        let victim = PlayerId(2);
        let mut a = Player::new(
            attacker,
            uuid::Uuid::nil(),
            "Attacker".to_owned(),
            GameMode::Survival,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        a.game_mode = GameMode::Survival;
        region.insert_player(a);
        let mut v = Player::new(
            victim,
            uuid::Uuid::nil(),
            "Victim".to_owned(),
            GameMode::Survival,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            Vec3::new(2.5, 64.0, 0.5),
        );
        v.game_mode = GameMode::Survival;
        region.insert_player(v);
        let eye = Vec3::new(0.5, 65.62, 0.5);
        let held = ItemStack::empty();
        let standing = resolve_target(
            &region,
            attacker,
            victim.0,
            eye,
            GameMode::Survival,
            Some((3.0, &held)),
        )
        .expect("the standing victim is a valid target");
        assert_eq!(standing.dimensions, (0.6, 1.8));

        entity_sync::on_player_input(
            &mut region,
            victim,
            mc_bamboo_protocol::packet::play::INPUT_FLAG_SHIFT,
        );
        let box3d = region.players[&victim].bounding_box();
        assert!((box3d.max_y - box3d.min_y - 1.5).abs() < 1.0e-9);
        let crouching = resolve_target(
            &region,
            attacker,
            victim.0,
            eye,
            GameMode::Survival,
            Some((3.0, &held)),
        )
        .expect("the crouching victim is a valid target");
        assert_eq!(crouching.dimensions, (0.6, 1.5));
    }

    #[test]
    fn attack_range_bounds_are_inclusive() {
        let range = AttackRange {
            min_reach: 0.0,
            max_reach: 6.0,
            min_creative_reach: 0.0,
            max_creative_reach: 6.0,
            hitbox_margin: 0.0,
        };
        let eye = Vec3::new(0.5, 64.0, 0.5);
        // 盒子从 x=6.5 起，眼睛到盒子的距离正好 6.0。
        // The box starts at x=6.5, so the eye-to-box distance is exactly 6.0.
        let bounds = Aabb::new(6.5, 63.5, 0.0, 7.0, 65.0, 1.0);
        assert!(range.is_in_range(eye, bounds, 0.0, false));
        let past = Aabb::new(6.500_001, 63.5, 0.0, 7.0, 65.0, 1.0);
        assert!(!range.is_in_range(eye, past, 0.0, false));
    }

    /// 长矛的 `attack_animation` 组件是刺击（kind 2、时长 19），别的武器是缺省挥手
    /// （whack、时长 6）。
    #[test]
    fn spear_attack_animation_is_a_stab() {
        let spear = stack(mc_bamboo_data::items::IRON_SPEAR);
        assert_eq!(attack_swing(&spear), (SwingAnimationType::Stab, 19));
        let mace = stack(mc_bamboo_data::items::MACE);
        assert_eq!(attack_swing(&mace), (SwingAnimationType::Whack, 6));
        assert_eq!(
            attack_swing(&ItemStack::empty()),
            (SwingAnimationType::Whack, 6)
        );
    }

    /// 铁长矛的 `kinetic_weapon` 组件按官方 26.3 的数值解析出来。
    #[test]
    fn iron_spear_kinetic_spec_matches_26_3() {
        let spec = kinetic_spec(&stack(mc_bamboo_data::items::IRON_SPEAR))
            .expect("iron spear has a kinetic component");
        assert_eq!(spec.contact_cooldown_ticks, 10);
        assert_eq!(spec.delay_ticks, 12);
        assert_eq!(spec.damage_multiplier, 0.95);
        let damage = spec.damage.expect("damage conditions");
        assert_eq!(damage.max_duration_ticks, 225);
        assert_eq!(damage.min_speed, 0.0);
        assert_eq!(damage.min_relative_speed, 4.6);
        let knockback = spec.knockback.expect("knockback conditions");
        assert_eq!(knockback.max_duration_ticks, 135);
        assert_eq!(knockback.min_speed, 5.1);
    }

    /// `KineticWeapon.Condition.test`：时长、绝对速度和相对速度三个门槛都过了才真。
    #[test]
    fn kinetic_condition_requires_all_three_gates() {
        let cond = KineticCondition {
            max_duration_ticks: 225,
            min_speed: 0.0,
            min_relative_speed: 4.6,
        };
        let mult = 1.0;
        assert!(kinetic_condition(&cond, 100, 6.0, 5.0, mult));
        // 时长超了。
        assert!(!kinetic_condition(&cond, 226, 6.0, 5.0, mult));
        // 相对速度不够。
        assert!(!kinetic_condition(&cond, 100, 6.0, 4.5, mult));
        // 绝对速度不够。
        let speed_gate = KineticCondition {
            max_duration_ticks: 50,
            min_speed: 11.0,
            min_relative_speed: 0.0,
        };
        assert!(!kinetic_condition(&speed_gate, 10, 10.0, 0.0, mult));
        assert!(kinetic_condition(&speed_gate, 10, 11.0, 0.0, mult));
    }

    /// `TamableAnimal.getTeam()` 覆写：驯服动物自己没队时返回主人的队。这里钉住
    /// `mob_team_index` 的回退：狼自己没队、主人（玩家）在 0 队时，有效队伍是 0。
    #[test]
    fn tamed_mob_inherits_its_owners_team() {
        use mc_bamboo_blocks::entity::{Entity, mob::MobType};
        use uuid::Uuid;

        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let player = Player::new(
            id,
            Uuid::from_u128(1),
            "Kitten".to_owned(),
            GameMode::Survival,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        region.insert_player(player);
        std::sync::Arc::make_mut(&mut region.global.scoreboard).insert_team("Kitten", 0);

        let uid = region.entities.spawn(Entity::by_mob_type(
            MobType::Wolf,
            Vec3::new(2.5, 64.0, 2.5),
        ));
        region.entities.with_mut(uid, |entity| {
            if let Some(mob) = entity.kind.mob_mut() {
                mob.tame.flags |= mc_bamboo_blocks::entity::mob::tame::FLAG_TAME;
                mob.tame.owner = Some(*Uuid::from_u128(1).as_bytes());
            }
        });
        let public = region.entities.public_at(uid).expect("the wolf exists");
        let mc_bamboo_blocks::entity::KindPublic::Mob(mob) = &public.kind else {
            panic!("expected a mob");
        };
        // 自己没队、驯服 → 回退到主人（Kitten）的 0 队。
        assert_eq!(mob_team_index(&region, &public.uuid, mob, true), Some(0));
        // 没驯服（tame 假）→ 不回退。
        assert_eq!(mob_team_index(&region, &public.uuid, mob, false), None);
    }
}
