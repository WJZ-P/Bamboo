//! 生物的存档 NBT：官方 `Entity.saveWithoutId` / `load` 加上 `LivingEntity`、`Mob`、
//! `AgeableMob`、`Animal`、`Cow` 各层的 `addAdditionalSaveData` / `readAdditionalSaveData`。
//!
//! 读写的键、类型、缺省值和「只在非默认时写」的条件逐条照官方字节码。官方有、这里
//! 不建模的键（装备、拴绳、`data`、睡觉位置……）读进来放进
//! [`Mob::passthrough`]，存盘时原样写回；不认识的键和官方一样丢掉。
//! `active_effects` 按官方 `MobEffectInstance.CODEC` 建模读写。
//! `/summon` 的 NBT 也走这里（官方 `SummonCommand` 用 `EntityType.loadEntityRecursive`）。
//!
//! Mob archive NBT, following vanilla `Entity.saveWithoutId` / `load` and each
//! layer's additional save data. Vanilla keys that are not modelled go into
//! [`Mob::passthrough`] and are written back verbatim; unknown keys are dropped
//! like vanilla does. `/summon` NBT goes through here too.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::registries::{attribute, mob_effect};
use mc_bamboo_nbt::Tag;

use super::{
    CowSoundVariant, CowVariant, MobType,
    attributes::{Attribute, Attributes, Modifier, Operation},
    effects::{EffectInstance, EffectMap},
    living,
};
use crate::{
    archive::tag::{self, Error, Result, put},
    entity::{Entity, EntityRow, KindPublic, KindState},
};

/// 官方有、这里不建模，原样保留写回的键。
///
/// Vanilla keys kept verbatim and written back.
const PASSTHROUGH: &[&str] = &["data", "HasVisualFire", "locator_bar_icon"];

/// `MobEffectInstance.CODEC` 的一项：`id` 加 `Details` 的六个字段（可递归的
/// `hidden_effect`）。官方 `optionalFieldOf` 在等于缺省值时省键：
/// `amplifier` 用 UNSIGNED_BYTE 编（BYTE 标签）、`duration` 用 INT、
/// `ambient` 缺省 false、`show_particles` 缺省 true；`show_icon` 是
/// `Optional<Boolean>` 但 getter 永远返回 `Optional.of(...)`，所以总写。
/// 读档时缺省值由 `Details.create` 补齐（`show_icon` 缺省等于 `show_particles`）。
///
/// One entry of `MobEffectInstance.CODEC`. Vanilla's `optionalFieldOf`
/// omits default values; `show_icon` is always written.
pub fn effect_tag(instance: &EffectInstance) -> Tag {
    let mut out = vec![(
        "id".to_owned(),
        Tag::String(
            mob_effect::name_of(instance.effect)
                .unwrap_or("minecraft:speed")
                .to_owned(),
        ),
    )];
    put_details(&mut out, instance);
    Tag::Compound(out)
}

/// `Details.MAP_CODEC` 的字段（递归的 `hidden_effect` 没有 `id`）。
fn effect_details_tag(instance: &EffectInstance) -> Tag {
    let mut out = Vec::new();
    put_details(&mut out, instance);
    Tag::Compound(out)
}

fn put_details(out: &mut Vec<(String, Tag)>, instance: &EffectInstance) {
    // `ExtraCodecs.UNSIGNED_BYTE` 在 NBT 里是 ByteTag。
    if instance.amplifier != 0 {
        put(
            out,
            "amplifier",
            Tag::Byte(instance.amplifier.min(255) as i8),
        );
    }
    if instance.duration != 0 {
        put(out, "duration", Tag::Int(instance.duration));
    }
    if instance.ambient {
        put(out, "ambient", Tag::Byte(1));
    }
    if !instance.visible {
        put(out, "show_particles", Tag::Byte(0));
    }
    put(out, "show_icon", Tag::Byte(i8::from(instance.show_icon)));
    if let Some(hidden) = &instance.hidden {
        put(out, "hidden_effect", effect_details_tag(hidden));
    }
}

/// `active_effects` 列表，按效果 ID 升序（官方按 HashMap 序，这里取确定顺序）。
pub fn effects_tag(effects: &EffectMap) -> Tag {
    Tag::List(effects.entries().iter().map(effect_tag).collect())
}

/// 读一项 `MobEffectInstance.CODEC`。未知效果 ID 官方会解码失败整表丢弃，
/// 这里按「跳过这一项」处理，坏数据不会 panic。
///
/// Reads one `MobEffectInstance.CODEC` entry. Vanilla fails the whole list on
/// an unknown effect id; here bad entries are skipped so disk data cannot panic.
pub fn read_effect(tag: &Tag) -> Option<EffectInstance> {
    let id = tag::string_or(tag, "id").and_then(mob_effect::by_name)?;
    let mut instance = EffectInstance {
        effect: id,
        duration: tag::int_or(tag, "duration", 0),
        amplifier: amplifier_field(tag),
        ambient: tag::bool_or(tag, "ambient", false),
        visible: tag::bool_or(tag, "show_particles", true),
        show_icon: match tag::field(tag, "show_icon") {
            Some(value) => tag::java_i64(value).unwrap_or(0) != 0,
            None => tag::bool_or(tag, "show_particles", true),
        },
        hidden: None,
    };
    instance.hidden = tag::field(tag, "hidden_effect")
        .map(|hidden| read_hidden_effect(hidden, id))
        .map(Box::new);
    Some(instance)
}

/// `ExtraCodecs.UNSIGNED_BYTE` 把 0..255 存成 Java 的 byte（-128..127），
/// 读回来要按无符号还原。官方写 `255` 时 NBT 里是 `Byte(-1)`。
///
/// `ExtraCodecs.UNSIGNED_BYTE` stores 0..255 in a Java byte; read it back
/// as unsigned (255 is written as `Byte(-1)`).
fn amplifier_field(tag: &Tag) -> i32 {
    match tag::field(tag, "amplifier") {
        Some(Tag::Byte(value)) => i32::from(*value as u8),
        Some(value) => tag::java_i32(value).unwrap_or(0).clamp(0, 255),
        None => 0,
    }
}

fn read_hidden_effect(tag: &Tag, effect: i32) -> EffectInstance {
    let mut instance = EffectInstance::new(effect, tag::int_or(tag, "duration", 0));
    instance.amplifier = amplifier_field(tag);
    instance.ambient = tag::bool_or(tag, "ambient", false);
    instance.visible = tag::bool_or(tag, "show_particles", true);
    instance.show_icon = match tag::field(tag, "show_icon") {
        Some(value) => tag::java_i64(value).unwrap_or(0) != 0,
        None => instance.visible,
    };
    instance.hidden = tag::field(tag, "hidden_effect")
        .map(|hidden| read_hidden_effect(hidden, effect))
        .map(Box::new);
    instance
}

/// 读实体存档里的 `active_effects` 字段。不是列表时按空表处理。
pub fn read_effects(tag: &Tag) -> EffectMap {
    tag::field(tag, "active_effects")
        .map(read_effects_tag)
        .unwrap_or_default()
}

/// 读一个已经是 `active_effects` 列表的标签（玩家存档层直接持有这个标签）。
///
/// Reads a tag that already is the `active_effects` list.
pub fn read_effects_tag(tag: &Tag) -> EffectMap {
    let mut map = EffectMap::new();
    if let Tag::List(entries) = tag {
        let instances: Vec<EffectInstance> = entries.iter().filter_map(read_effect).collect();
        map.load(instances);
    }
    map
}

/// 写一个生物：官方 `Entity.save` 的结果（含 `id`）。
pub fn write_mob(row: &EntityRow) -> Result<Tag> {
    let public = &row.public;
    let state = &row.state;
    let (KindPublic::Mob(_), KindState::Mob(mob)) = (&public.kind, &state.kind) else {
        return Err(Error::new("mismatched mob entity halves"));
    };
    let mut out = Vec::new();
    put(&mut out, "id", Tag::String(mob.mob_type.name().to_owned()));
    // ---- Entity.saveWithoutId ----
    put(&mut out, "Pos", vec3_tag(public.position));
    put(&mut out, "Motion", vec3_tag(public.delta));
    put(
        &mut out,
        "Rotation",
        Tag::List(vec![Tag::Float(public.yaw), Tag::Float(mob.x_rot)]),
    );
    put(&mut out, "fall_distance", Tag::Double(state.fall_distance));
    put(
        &mut out,
        "Fire",
        Tag::Short(state.remaining_fire_ticks as i16),
    );
    put(&mut out, "Air", Tag::Short(mob.air_supply as i16));
    put(&mut out, "OnGround", Tag::Byte(i8::from(public.on_ground)));
    put(
        &mut out,
        "Invulnerable",
        Tag::Byte(i8::from(mob.invulnerable)),
    );
    put(&mut out, "PortalCooldown", Tag::Int(mob.portal_cooldown));
    if mob.invulnerable_time > 0 {
        put(
            &mut out,
            "invulnerable_time",
            Tag::Int(mob.invulnerable_time),
        );
    }
    put(&mut out, "UUID", uuid_tag(&public.uuid));
    if let Some(name) = &mob.custom_name {
        put(&mut out, "CustomName", name.clone());
    }
    if mob.custom_name_visible {
        put(&mut out, "CustomNameVisible", Tag::Byte(1));
    }
    if mob.silent {
        put(&mut out, "Silent", Tag::Byte(1));
    }
    if mob.no_gravity {
        put(&mut out, "NoGravity", Tag::Byte(1));
    }
    if mob.glowing {
        put(&mut out, "Glowing", Tag::Byte(1));
    }
    if mob.ticks_frozen > 0 {
        put(&mut out, "TicksFrozen", Tag::Int(mob.ticks_frozen));
    }
    if !mob.tags.is_empty() {
        put(
            &mut out,
            "Tags",
            Tag::List(mob.tags.iter().cloned().map(Tag::String).collect()),
        );
    }
    // ---- LivingEntity ----
    put(&mut out, "Health", Tag::Float(mob.health));
    put(&mut out, "HurtTime", Tag::Short(mob.hurt_time as i16));
    put(&mut out, "DeathTime", Tag::Short(mob.death_time as i16));
    put(&mut out, "AbsorptionAmount", Tag::Float(mob.absorption));
    put(
        &mut out,
        "current_impulse_context_reset_grace_time",
        Tag::Int(mob.impulse_grace_time),
    );
    if let Some(impact) = mob.impulse_impact {
        put(&mut out, "current_explosion_impact_pos", vec3_tag(impact));
    }
    put(&mut out, "attributes", attributes_tag(&mob.attributes));
    if !mob.effects.is_empty() {
        put(&mut out, "active_effects", effects_tag(&mob.effects));
    }
    put(&mut out, "FallFlying", Tag::Byte(i8::from(mob.fall_flying)));
    put(
        &mut out,
        "Brain",
        super::brain::nbt::write(mob.brain.as_deref()),
    );
    if let Some(uuid) = &mob.last_hurt_by_player_ref {
        put(&mut out, "last_hurt_by_player", uuid_tag(uuid));
        put(
            &mut out,
            "last_hurt_by_player_memory_time",
            Tag::Int(mob.last_hurt_by_player_memory_time),
        );
    }
    if let Some(uuid) = &mob.last_hurt_by_mob_ref {
        put(&mut out, "last_hurt_by_mob", uuid_tag(uuid));
        put(
            &mut out,
            "ticks_since_last_hurt_by_mob",
            Tag::Int(
                state
                    .tick_count
                    .wrapping_sub(mob.last_hurt_by_mob_timestamp),
            ),
        );
    }
    // `LivingEntity`：装备非空才写 `equipment`（`EntityEquipment.CODEC`）。
    if !mob.equipment.is_empty() {
        put(&mut out, "equipment", mob.equipment.equipment_tag());
    }
    if let Some(pos) = mob.villager.sleeping_pos {
        put(&mut out, "sleeping_pos", block_pos_tag(pos));
    }
    // 盔甲架不是 `Mob` / `AgeableMob`：官方父类链只到 `LivingEntity`，
    // 这些 Mob 层和年龄 / 求爱键一概不写。
    // The armour stand is not a `Mob` / `AgeableMob`: its parent chain stops at
    // `LivingEntity`, so none of these Mob / age / love keys are written.
    if !matches!(mob.mob_type, MobType::ArmorStand | MobType::Mannequin) {
        // ---- Mob ----
        // `SulfurCube.canPickUpLoot()` = `!hasBodyItem()`，存档写的是覆写后的值。
        let can_pick_up_loot = if mob.mob_type == MobType::SulfurCube {
            !super::sulfur_cube::has_body_item(mob)
        } else if mob.mob_type == MobType::Allay {
            super::allay::can_pick_up_loot(mob)
        } else {
            mob.can_pick_up_loot
        };
        put(
            &mut out,
            "CanPickUpLoot",
            Tag::Byte(i8::from(can_pick_up_loot)),
        );
        put(
            &mut out,
            "PersistenceRequired",
            Tag::Byte(i8::from(mob.persistence_required)),
        );
        // `Mob`：掉落几率不是 `DropChances.DEFAULT` 才写，等于缺省值的槽省略。
        if !mob.equipment.default_drop_chances() {
            put(&mut out, "drop_chances", mob.equipment.drop_chances_tag());
        }
        // `Leashable.writeLeashData`：`leash` 键。
        if let Some(data) = &mob.leash {
            put(&mut out, "leash", leash_tag(&data.attachment));
        }
        if let Some((pos, radius)) = mob.home {
            put(&mut out, "home_radius", Tag::Int(radius));
            put(&mut out, "home_pos", block_pos_tag(pos));
        }
        put(&mut out, "LeftHanded", Tag::Byte(i8::from(mob.left_handed)));
        if let Some(table) = mob.loot_table.as_deref() {
            put(&mut out, "DeathLootTable", Tag::String(table.to_owned()));
        }
        if mob.loot_table_seed != 0 {
            put(
                &mut out,
                "DeathLootTableSeed",
                Tag::Long(mob.loot_table_seed),
            );
        }
        if mob.no_ai {
            put(&mut out, "NoAI", Tag::Byte(1));
        }
        // ---- AgeableMob / Animal / Cow ----
        if mob.mob_type.is_ageable() && mob.mob_type.can_be_a_baby() {
            put(&mut out, "Age", Tag::Int(mob.age));
            put(&mut out, "ForcedAge", Tag::Int(mob.forced_age));
            put(&mut out, "AgeLocked", Tag::Byte(i8::from(mob.age_locked)));
        }
        // 史莱姆和鱿鱼一支是 `AgeableMob` 但不是 `Animal`，没有求爱的两个键。
        // Slimes and the squid branch are `AgeableMob`s but not `Animal`s, so they
        // lack the two love keys.
        // `ZombieNautilus` 虽然是 `Monster`，但它继承的 `Animal.addAdditionalSaveData`
        // 仍写 `InLove`；Bamboo 的 `is_animal()` 只对非怪物为真，这里显式补上。
        // `ZombieNautilus` is a `Monster`, yet its inherited
        // `Animal.addAdditionalSaveData` still writes `InLove`; `is_animal()` is
        // false for monsters, so include it explicitly here.
        if (mob.mob_type.is_animal() || mob.mob_type == MobType::ZombieNautilus)
            && !mob.mob_type.is_slime_like()
        {
            put(&mut out, "InLove", Tag::Int(mob.in_love));
            if let Some(uuid) = &mob.love_cause {
                put(&mut out, "LoveCause", uuid_tag(uuid));
            }
        }
    }
    // ---- AbstractCubeMob ----
    if mob.mob_type.is_cube_mob() {
        put(&mut out, "Size", Tag::Int(mob.cube.size - 1));
        put(
            &mut out,
            "wasOnGround",
            Tag::Byte(i8::from(mob.cube.was_on_ground)),
        );
    }
    // ---- HappyGhast ----
    if mob.mob_type == MobType::HappyGhast {
        // `HappyGhast.addAdditionalSaveData`：无条件写 `still_timeout`。
        // `HappyGhast.addAdditionalSaveData`: `still_timeout` is always written.
        put(
            &mut out,
            super::happy_ghast::STILL_TIMEOUT_KEY,
            Tag::Int(mob.happy_ghast.still_timeout),
        );
    }
    // ---- SulfurCube ----
    if mob.mob_type == MobType::SulfurCube {
        put(
            &mut out,
            "pickup_timer",
            Tag::Int(mob.sulfur_cube.pickup_timer),
        );
        put(
            &mut out,
            "from_bucket",
            Tag::Byte(i8::from(mob.sulfur_cube.from_bucket)),
        );
        put(&mut out, "fuse", Tag::Int(mob.sulfur_cube.fuse));
    }
    // ---- Creaking ----
    if mob.mob_type == MobType::Creaking
        && let Some(home) = mob.creaking.home_pos
    {
        put(&mut out, "home_pos", super::creaking::home_tag(home));
    }
    // ---- Skeleton / Bogged ----
    if mob.mob_type == MobType::Skeleton {
        // `ConversionTracker.addAdditionalSaveData`：`isAfflicted` 是存档这一刻的
        // `isInPowderSnow`。
        // `ConversionTracker.addAdditionalSaveData`: `isAfflicted` is `isInPowderSnow` at
        // save time.
        mob.freeze_conversion.write(
            &mut out,
            super::conversion::STRAY_CONVERSION_KEY,
            super::conversion::FREEZING_KEY,
            mob.in_powder_snow,
        );
    }
    if mob.mob_type == MobType::Bogged {
        put(&mut out, "sheared", Tag::Byte(i8::from(mob.bogged_sheared)));
    }
    // ---- PatrollingMonster / Raider / Pillager ----
    if mob.mob_type.is_raider() {
        mob.raider.save(&mut out);
    }
    if mob.mob_type == MobType::Pillager {
        super::pillager::save(mob, &mut out);
    }
    if mob.mob_type == MobType::Vindicator {
        super::vindicator::save(mob, &mut out);
    }
    if mob.mob_type == MobType::Ravager {
        super::ravager::save(mob, &mut out);
    }
    if mob.mob_type == MobType::Evoker {
        super::evoker::save(mob, &mut out);
    }
    if mob.mob_type == MobType::Illusioner {
        super::illusioner::save(mob, &mut out);
    }
    if mob.mob_type == MobType::Vex {
        super::vex::save(mob, &mut out);
    }
    if mob.mob_type == MobType::GlowSquid {
        put(
            &mut out,
            "DarkTicksRemaining",
            Tag::Int(mob.squid.dark_ticks),
        );
    }
    // ---- Phantom.addAdditionalSaveData ----
    if mob.mob_type == MobType::Phantom {
        if let Some(anchor) = mob.phantom.anchor {
            put(&mut out, "anchor_pos", block_pos_tag(anchor));
        }
        put(&mut out, "size", Tag::Int(mob.phantom.size));
    }
    // ---- Bat.addAdditionalSaveData ----
    if mob.mob_type == MobType::Bat {
        put(&mut out, "BatFlags", Tag::Byte(mob.bat.flags as i8));
    }
    if mob.mob_type == MobType::Bee {
        super::bee::write_nbt(mob, &mut out);
    }
    // ---- Endermite.addAdditionalSaveData ----
    if mob.mob_type == MobType::Endermite {
        put(&mut out, "Lifetime", Tag::Int(mob.endermite.life));
    }
    // ---- Ghast.addAdditionalSaveData ----
    if mob.mob_type == MobType::Ghast {
        super::ghast::save(mob, &mut out);
    }
    // ---- Turtle.addAdditionalSaveData ----
    if mob.mob_type == MobType::Turtle {
        put(&mut out, "home_pos", block_pos_tag(mob.turtle.home_pos));
        put(&mut out, "has_egg", Tag::Byte(i8::from(mob.turtle.has_egg)));
    }
    if mob.mob_type == MobType::Rabbit {
        put(&mut out, "RabbitType", Tag::Int(mob.rabbit.variant.id()));
        put(
            &mut out,
            "MoreCarrotTicks",
            Tag::Int(mob.rabbit.more_carrot_ticks),
        );
    }
    // ---- Fox.addAdditionalSaveData ----
    if mob.mob_type == MobType::Fox {
        let trusted = mob.fox.trusted.iter().flatten().map(uuid_tag).collect();
        put(&mut out, "Trusted", Tag::List(trusted));
        let fox = &mob.fox;
        put(&mut out, "Sleeping", Tag::Byte(i8::from(fox.is_sleeping())));
        put(&mut out, "Type", Tag::String(fox.variant.name().to_owned()));
        let sitting = fox.has(super::fox::FLAG_SITTING);
        put(&mut out, "Sitting", Tag::Byte(i8::from(sitting)));
        let crouching = fox.has(super::fox::FLAG_CROUCHING);
        put(&mut out, "Crouching", Tag::Byte(i8::from(crouching)));
    }
    if super::tame::is_tamable(mob.mob_type) {
        write_tame(&mut out, mob);
    }
    if mob.mob_type == MobType::ZombieNautilus {
        // `VariantUtils.writeVariant`：僵尸鹦鹉螺的 `variant` 键。
        // `VariantUtils.writeVariant`: the zombie nautilus's `variant` key.
        let name = super::nautilus::Variant::from_id(mob.nautilus.variant).name();
        put(&mut out, "variant", Tag::String(name.to_owned()));
    }
    if mob.mob_type == MobType::Wolf {
        write_wolf(&mut out, mob);
    }
    if mob.mob_type == MobType::IronGolem {
        super::iron_golem::write_nbt(mob, &mut out);
    }
    if mob.mob_type == MobType::SnowGolem {
        super::snow_golem::write_nbt(mob, &mut out);
    }
    // ---- AbstractVillager / Villager / WanderingTrader / TraderLlama ----
    if matches!(mob.mob_type, MobType::Villager | MobType::WanderingTrader) {
        mob.villager.write_abstract_nbt(&mut out);
    }
    if mob.mob_type == MobType::Villager {
        mob.villager.write_villager_nbt(&mut out);
    }
    if mob.mob_type == MobType::WanderingTrader {
        put(
            &mut out,
            "DespawnDelay",
            Tag::Int(mob.wandering_trader.despawn_delay),
        );
        if let Some(target) = mob.wandering_trader.wander_target {
            put(&mut out, "wander_target", block_pos_tag(target));
        }
    }
    if mob.mob_type == MobType::TraderLlama {
        put(
            &mut out,
            "DespawnDelay",
            Tag::Int(mob.trader_llama.despawn_delay),
        );
    }
    if mob.mob_type == MobType::ZombieVillager {
        mob.zombie_villager.write_nbt(&mob.villager, &mut out);
    }
    // ---- Sheep / Chicken ----
    if mob.mob_type == MobType::Sheep {
        put(
            &mut out,
            "Sheared",
            Tag::Byte(i8::from(super::sheep::is_sheared(mob))),
        );
        put(
            &mut out,
            "Color",
            Tag::Byte(super::sheep::color(mob).id() as i8),
        );
    }
    if mob.mob_type == MobType::Armadillo {
        put(
            &mut out,
            "state",
            Tag::String(mob.armadillo.state.name().to_owned()),
        );
        put(&mut out, "scute_time", Tag::Int(mob.armadillo.scute_time));
    }
    if mob.mob_type == MobType::Allay {
        // `Allay.addAdditionalSaveData`：`Inventory` / `listener` / `DuplicationCooldown`。
        super::allay::write_nbt(mob, &mut out);
    }
    if super::piglin::is_piglin(mob.mob_type) {
        // `AbstractPiglin` / `Piglin.addAdditionalSaveData`。
        super::piglin::write_nbt(mob, &mut out);
    }
    if mob.mob_type == MobType::CopperGolem {
        // `CopperGolem.addAdditionalSaveData`：两个键无条件写出。
        // `CopperGolem.addAdditionalSaveData`: both keys are always written.
        put(
            &mut out,
            "next_weather_age",
            Tag::Long(mob.copper_golem.next_weathering_tick),
        );
        put(
            &mut out,
            "weather_state",
            Tag::String(mob.copper_golem.weather_state.name().to_owned()),
        );
    }
    if mob.mob_type == MobType::Warden {
        // `Warden.addAdditionalSaveData`：`anger` 走 `AngerManagement.codec`，
        // `listener` 走 `VibrationSystem.Data.CODEC`。
        // `Warden.addAdditionalSaveData`: `anger` via `AngerManagement.codec`,
        // `listener` via `VibrationSystem.Data.CODEC`.
        put(&mut out, "anger", mob.warden.anger.write_codec());
        put(
            &mut out,
            "listener",
            Tag::Compound(mob.warden.listener.write_codec()),
        );
    }
    if mob.mob_type == MobType::EnderDragon {
        // `EnderDragon.addAdditionalSaveData`：阶段、死亡计时、坐着受的伤。
        // `EnderDragon.addAdditionalSaveData`: phase, death time, sitting damage.
        super::ender_dragon::write_nbt(mob, &mut out);
    }
    if mob.mob_type == MobType::Wither {
        // `WitherBoss.addAdditionalSaveData`：只多写一个 `Invul`。
        // `WitherBoss.addAdditionalSaveData`: writes only the `Invul` key.
        put(&mut out, "Invul", Tag::Int(mob.wither.invulnerable_ticks));
    }
    if mob.mob_type == MobType::Shulker {
        // `Shulker.addAdditionalSaveData`：`AttachFace`、`Peek`、`Color`。
        // `Shulker.addAdditionalSaveData`: `AttachFace`, `Peek` and `Color`.
        super::shulker::write_nbt(mob, &mut out);
    }
    if mob.mob_type == MobType::Frog {
        // `Frog.addAdditionalSaveData`：`VariantUtils.writeVariant`。
        // `Frog.addAdditionalSaveData`: `VariantUtils.writeVariant`.
        put(
            &mut out,
            "variant",
            Tag::String(mob.frog.variant.key().to_owned()),
        );
    }
    if mob.mob_type == MobType::SkeletonHorse {
        let state = mob.skeleton_horse.as_ref();
        put(
            &mut out,
            "SkeletonTrap",
            Tag::Byte(i8::from(state.is_some_and(|state| state.trap))),
        );
        put(
            &mut out,
            "SkeletonTrapTime",
            Tag::Int(state.map_or(0, |state| state.trap_time)),
        );
    }
    if mob.mob_type.is_camel() {
        // `Camel.addAdditionalSaveData`：`output.putLong("LastPoseTick", entityData.get(LAST_POSE_CHANGE_TICK))`。
        // `Camel.addAdditionalSaveData`: writes the synced pose tick as `LastPoseTick`.
        put(
            &mut out,
            "LastPoseTick",
            Tag::Long(mob.camel.last_pose_change_tick),
        );
    }
    if mob.mob_type == MobType::Goat {
        // `Goat.addAdditionalSaveData`。
        // `Goat.addAdditionalSaveData`.
        let goat = mob.goat;
        put(
            &mut out,
            "IsScreamingGoat",
            Tag::Byte(i8::from(goat.screaming)),
        );
        put(&mut out, "HasLeftHorn", Tag::Byte(i8::from(goat.left_horn)));
        put(
            &mut out,
            "HasRightHorn",
            Tag::Byte(i8::from(goat.right_horn)),
        );
    }
    if mob.mob_type == MobType::Hoglin {
        // `Hoglin.addAdditionalSaveData`。
        // `Hoglin.addAdditionalSaveData`.
        let hoglin = mob.hoglin;
        put(
            &mut out,
            "IsImmuneToZombification",
            Tag::Byte(i8::from(hoglin.immune_to_zombification)),
        );
        put(
            &mut out,
            "TimeInOverworld",
            Tag::Int(hoglin.time_in_overworld),
        );
        put(
            &mut out,
            "CannotBeHunted",
            Tag::Byte(i8::from(hoglin.cannot_be_hunted)),
        );
    }
    if mob.mob_type == MobType::Mooshroom {
        super::mooshroom::write_nbt(mob, &mut out);
    }
    if mob.mob_type == MobType::PolarBear {
        super::polar_bear::write_nbt(mob, &mut out);
    }
    if mob.mob_type == MobType::Panda {
        super::panda::write_nbt(mob, &mut out);
    }
    if mob.mob_type == MobType::Ocelot {
        super::ocelot::write_nbt(mob, &mut out);
    }
    if mob.mob_type == MobType::Cat {
        super::cat::write_nbt(mob, &mut out);
    }
    if mob.mob_type == MobType::Parrot {
        super::parrot::write_nbt(mob, &mut out);
    }
    if mob.mob_type == MobType::Chicken {
        put(
            &mut out,
            "IsChickenJockey",
            Tag::Byte(i8::from(mob.chicken_jockey)),
        );
        put(&mut out, "EggLayTime", Tag::Int(mob.egg_time));
    }
    if matches!(mob.mob_type, MobType::Cow | MobType::Pig | MobType::Chicken) {
        put(
            &mut out,
            "variant",
            Tag::String(mob.variant.name().to_owned()),
        );
        let sound = match mob.mob_type {
            MobType::Pig => mob.pig_sound_variant.name(),
            MobType::Chicken => mob.chicken_sound_variant.name(),
            _ => mob.sound_variant.name(),
        };
        put(&mut out, "sound_variant", Tag::String(sound.to_owned()));
    }
    super::equine::save(mob, &mut out)?;
    // ---- Zombie ----
    // `Zoglin.addAdditionalSaveData`：只有 `IsBaby`。
    // `Zoglin.addAdditionalSaveData`: only `IsBaby`.
    if mob.mob_type == MobType::Zoglin {
        put(&mut out, "IsBaby", Tag::Byte(i8::from(mob.zombie_baby)));
    }
    if mob.mob_type.is_zombie() {
        put(&mut out, "IsBaby", Tag::Byte(i8::from(mob.zombie_baby)));
        put(
            &mut out,
            "CanBreakDoors",
            Tag::Byte(i8::from(mob.can_break_doors)),
        );
        // `Zombie.addAdditionalSaveData` 的 `drowningTracker`：`isAfflicted` 是存档这一刻的
        // `isEyeInFluid(WATER)`。
        //
        // The `drowningTracker` part of `Zombie.addAdditionalSaveData`: `isAfflicted` is
        // `isEyeInFluid(WATER)` at save time.
        let afflicted = living::eye_in_fluid(mob, mc_bamboo_data::tags::fluid_tags::WATER);
        mob.drown_conversion.write(
            &mut out,
            super::drowned::DROWNED_CONVERSION_KEY,
            super::drowned::IN_WATER_TIME_KEY,
            afflicted,
        );
    }
    // `ZombifiedPiglin.addAdditionalSaveData`：僵尸那一层之后 `addPersistentAngerSaveData`。
    // `ZombifiedPiglin.addAdditionalSaveData`: `addPersistentAngerSaveData` after the zombie
    // layer.
    if mob.mob_type == MobType::ZombifiedPiglin {
        super::neutral::write_nbt(mob, &mut out);
    }
    if mob.mob_type == MobType::Creeper {
        super::creeper::write_nbt(mob, &mut out);
    }
    if mob.mob_type == MobType::Enderman {
        super::enderman::write_nbt(mob, &mut out);
    }
    // ---- AbstractFish / Salmon / TropicalFish / Pufferfish ----
    if super::fish::is_fish(mob.mob_type) {
        put(
            &mut out,
            "FromBucket",
            Tag::Byte(i8::from(mob.fish.from_bucket)),
        );
    }
    if mob.mob_type == MobType::Tadpole {
        // `Tadpole.addAdditionalSaveData`。
        put(&mut out, "Age", Tag::Int(mob.tadpole_age));
        put(&mut out, "AgeLocked", Tag::Byte(i8::from(mob.age_locked)));
    }
    match mob.mob_type {
        MobType::Salmon => put(
            &mut out,
            "type",
            Tag::String(super::fish::salmon_variant_name(mob.fish.variant).to_owned()),
        ),
        MobType::TropicalFish => put(&mut out, "Variant", Tag::Int(mob.fish.variant)),
        MobType::Pufferfish => put(&mut out, "PuffState", Tag::Int(mob.fish.puff_state)),
        // `Dolphin.addAdditionalSaveData`: GotFish / Moistness.
        MobType::Dolphin => {
            put(
                &mut out,
                "GotFish",
                Tag::Byte(i8::from(mob.dolphin.got_fish)),
            );
            put(&mut out, "Moistness", Tag::Int(mob.dolphin.moistness));
        }
        // `Axolotl.addAdditionalSaveData`: Variant (int codec) / FromBucket.
        MobType::Axolotl => {
            put(&mut out, "Variant", Tag::Int(mob.axolotl.variant));
            put(
                &mut out,
                "FromBucket",
                Tag::Byte(i8::from(mob.axolotl.from_bucket)),
            );
        }
        _ => {}
    }
    if mob.mob_type == MobType::ArmorStand {
        // `ArmorStand.addAdditionalSaveData`：六个布尔、`DisabledSlots` 与 `Pose`。
        // `ArmorStand.addAdditionalSaveData`: the six booleans, `DisabledSlots` and `Pose`.
        mob.armor_stand.write_nbt(mob, &mut out);
    }
    if let Some(mannequin) = &mob.mannequin {
        mannequin.write(&mut out)?;
    }
    for (key, value) in &mob.passthrough {
        if key == "Owner" && mob.tame.owner.is_some() {
            continue;
        }
        out.retain(|(existing, _)| existing != key);
        out.push((key.clone(), value.clone()));
    }
    if let Some(remaining) = mob.anger_read.as_ref().and_then(|read| read.remaining) {
        // 信箱里的柱可能在交付前退回磁盘，此时还没有读档当刻的世界时间。
        // A mailbox column can return to disk before receiving the loading world's clock.
        out.retain(|(key, _)| key != "anger_end_time");
        put(&mut out, "AngerTime", Tag::Int(remaining));
    }
    Ok(Tag::Compound(out))
}

/// 读一个生物；不是这一轮支持的生物时返回 `None`，交回调用方照旧处理。
pub fn read_mob(tag: &Tag, id: &str, uid: i32) -> Result<Option<EntityRow>> {
    let Some(kind) = MobType::by_name(id) else {
        return Ok(None);
    };
    let mut entity = Entity::by_mob_type(kind, Vec3::default());
    entity.id = uid;
    // 读盘的实体不是新建的：构造时的随机数（UUID、朝向）不取，缺 `UUID` 时全零。
    // A loaded entity is not freshly built: the constructor draws are skipped.
    load_into(&mut entity, tag)?;
    entity.with_mob(|me, mob| {
        // 读盘的生物随机源在放进世界时才定：大脑的洗牌种子和传感器延迟改用 UUID 算，
        // 不取任何随机源（官方这两样本来就不可复现）。
        // A loaded mob's random is set when it joins the world, so the brain's shuffle
        // seeds and sensor delays come from the UUID without drawing (vanilla's are not
        // reproducible anyway).
        if let Some(brain) = mob.brain.as_mut() {
            let seed = i64::from_be_bytes(me.uuid[..8].try_into().unwrap_or_default())
                ^ i64::from_be_bytes(me.uuid[8..].try_into().unwrap_or_default());
            brain.seed_shuffles(seed);
            brain.randomly_delay_start(&mut crate::entity::JavaRandom::new(seed));
        }
    });
    Ok(Some(entity.split()))
}

/// 官方 `Entity.load`：把 `tag` 读进一个已经构造好的牛。缺的键按官方缺省值，
/// 所以 `/summon` 不带 NBT 时朝向也会被设成 0（官方就是这样）。
///
/// Vanilla `Entity.load` into an already built cow. Missing keys take vanilla
/// defaults, so a bare `/summon` resets the facing to 0 just like vanilla.
pub fn load_into(entity: &mut Entity, tag: &Tag) -> Result<()> {
    let position = tag::vec3(tag, "Pos", [0.0; 3]);
    let motion = tag::vec3(tag, "Motion", [0.0; 3]);
    let rotation = tag::vec2(tag, "Rotation", [0.0; 2]);
    let clip = |value: f64| if value.abs() > 10.0 { 0.0 } else { value };
    let position = Vec3::new(
        position[0].clamp(-3.000_051_2e7, 3.000_051_2e7),
        position[1].clamp(-2.0e7, 2.0e7),
        position[2].clamp(-3.000_051_2e7, 3.000_051_2e7),
    );
    if !(position.x.is_finite() && position.y.is_finite() && position.z.is_finite()) {
        return Err(Error::new("Entity has invalid position"));
    }
    if !(rotation[0].is_finite() && rotation[1].is_finite()) {
        return Err(Error::new("Entity has invalid rotation"));
    }
    if let Some(uuid) = uuid_field(tag, "UUID") {
        entity.set_uuid(uuid);
    }
    let loaded = entity.with_mob(|me, mob| {
        me.delta = Vec3::new(clip(motion[0]), clip(motion[1]), clip(motion[2]));
        // `Entity.load` 的 `reapplyPosition()` 走 `Shulker.setPos`：读进来就钉到方块中心
        // （`setOldPosAndRot` 在它之前，旧位置留着读到的原值）。
        // `Entity.load`'s `reapplyPosition()` goes through `Shulker.setPos`, pinning the
        // loaded position to the block centre (`setOldPosAndRot` runs before it, so the
        // old position keeps the raw value).
        me.position = if mob.mob_type == MobType::Shulker {
            super::shulker::snap(position)
        } else {
            position
        };
        me.old_position = position;
        me.y_rot = rotation[0];
        me.fall_distance = tag::double_or(tag, "fall_distance", 0.0);
        me.remaining_fire_ticks = i32::from(tag::short_or(tag, "Fire", 0));
        me.on_ground = tag::bool_or(tag, "OnGround", false);
        mob.x_rot = rotation[1];
        mob.y_rot_o = me.y_rot;
        mob.x_rot_o = mob.x_rot;
        mob.y_head_rot = if mob.mob_type == MobType::Goat {
            super::goat::clamped_head_rot(mob.y_body_rot, me.y_rot)
        } else {
            me.y_rot
        };
        mob.y_head_rot_o = me.y_rot;
        mob.y_body_rot = me.y_rot;
        mob.y_body_rot_o = me.y_rot;
        mob.air_supply = tag::int_or(tag, "Air", mob.mob_type.max_air_supply());
        mob.invulnerable = tag::bool_or(tag, "Invulnerable", false);
        mob.invulnerable_time = tag::int_or(tag, "invulnerable_time", 0);
        mob.portal_cooldown = tag::int_or(tag, "PortalCooldown", 0);
        mob.custom_name = tag::field(tag, "CustomName").map(normalize_component);
        mob.custom_name_visible = tag::bool_or(tag, "CustomNameVisible", false);
        mob.silent = tag::bool_or(tag, "Silent", false);
        mob.no_gravity = tag::bool_or(tag, "NoGravity", false);
        mob.glowing = tag::bool_or(tag, "Glowing", false);
        mob.ticks_frozen = tag::int_or(tag, "TicksFrozen", 0);
        // `Entity.load`：`Tags` 逐个加进 `HashSet`，按它的遍历顺序、去重。
        // `Entity.load`: `Tags` go into a `HashSet` one by one, in its iteration order and
        // deduplicated.
        mob.tags = crate::archive::entity::read_tags(tag);
        // `AbstractCubeMob.readAdditionalSaveData`：`setSize(Size + 1, false)` 在
        // `super.readAdditionalSaveData` 之前，后面读到的 `attributes` 和 `Health` 盖在它上面。
        // `AbstractCubeMob.readAdditionalSaveData`: `setSize(Size + 1, false)` runs ahead of
        // `super.readAdditionalSaveData`, so the saved `attributes` and `Health` land on top.
        if mob.mob_type.is_cube_mob() {
            // Java 的 `int` 加法：`Size` 是 `Integer.MAX_VALUE` 时绕回最小值，夹成 1。
            // Java `int` addition: an `Integer.MAX_VALUE` size wraps to the minimum and
            // clamps to 1.
            let size = tag::int_or(tag, "Size", 0).wrapping_add(1);
            if mob.mob_type == MobType::SulfurCube {
                super::sulfur_cube::set_size(me, mob, size, false);
            } else {
                super::slime::set_size(me, mob, size, false);
            }
            mob.cube.was_on_ground = tag::bool_or(tag, "wasOnGround", false);
        }
        // ---- LivingEntity.readAdditionalSaveData ----
        mob.absorption = tag::float_or(tag, "AbsorptionAmount", 0.0).max(0.0);
        if let Some(tag) = tag::field(tag, "attributes") {
            read_attributes_tag(&mut mob.attributes, tag);
        }
        // 官方先读 `attributes` 再读 `active_effects`，然后按效果重建修饰，
        // `Health` 才按新的最大血量夹。读盘不触发 `onEffectAdded` 的包。
        // Vanilla reads `attributes` then `active_effects`, rebuilds the
        // modifiers, and only then clamps `Health`; loading sends no packets.
        mob.effects.replace(read_effects(tag));
        mob.effects.rebuild_attributes(&mut mob.attributes);
        let max = mob.attributes.value(attribute::MAX_HEALTH) as f32;
        mob.health = mc_bamboo_core::mth::clamp_f32(tag::float_or(tag, "Health", max), 0.0, max);
        mob.hurt_time = i32::from(tag::short_or(tag, "HurtTime", 0));
        mob.death_time = i32::from(tag::short_or(tag, "DeathTime", 0));
        mob.fall_flying = tag::bool_or(tag, "FallFlying", false);
        mob.last_hurt_by_player_ref = uuid_field(tag, "last_hurt_by_player");
        mob.last_hurt_by_player = None;
        mob.last_hurt_by_player_memory_time =
            tag::int_or(tag, "last_hurt_by_player_memory_time", 0);
        mob.last_hurt_by_mob_ref = uuid_field(tag, "last_hurt_by_mob");
        mob.last_hurt_by_mob = None;
        mob.last_hurt_by_mob_timestamp =
            me.tick_count
                .wrapping_sub(tag::int_or(tag, "ticks_since_last_hurt_by_mob", 0));
        let [x, y, z] = tag::vec3(tag, "current_explosion_impact_pos", [f64::NAN; 3]);
        mob.impulse_impact =
            (x.is_finite() && y.is_finite() && z.is_finite()).then_some(Vec3::new(x, y, z));
        mob.impulse_grace_time = tag::int_or(tag, "current_impulse_context_reset_grace_time", 0);
        // `equipment`：官方读失败时取部分结果，坏的条目丢掉、好的留下。
        mob.equipment.read_equipment(tag::field(tag, "equipment"));
        let sleep = tag::int_array(tag, "sleeping_pos");
        if sleep.len() == 3 && mob.mob_type == MobType::Villager {
            let pos = BlockPos::new(sleep[0], sleep[1], sleep[2]);
            mob.villager.sleeping_pos = Some(pos);
            mob.villager.sleeping = true;
            me.dimensions = (0.2, 0.2);
            mob.eye_height = 0.2;
        }
        // ---- Mob.readAdditionalSaveData ----
        mob.can_pick_up_loot = tag::bool_or(tag, "CanPickUpLoot", false);
        mob.persistence_required = tag::bool_or(tag, "PersistenceRequired", false);
        mob.equipment
            .read_drop_chances(tag::field(tag, "drop_chances"));
        // `Leashable.readLeashData`：`leash` 键。
        mob.leash = read_leash(tag);
        let radius = tag::int_or(tag, "home_radius", -1);
        mob.home = (radius >= 0).then(|| {
            let pos = tag::int_array(tag, "home_pos");
            let pos = if pos.len() == 3 {
                BlockPos::new(pos[0], pos[1], pos[2])
            } else {
                BlockPos::new(0, 0, 0)
            };
            (pos, radius)
        });
        // `LivingEntity.readAdditionalSaveData`：有 `Brain` 键就 `makeBrain(packed)`，
        // 传感器的起始延迟再从生物随机源取一遍。
        // `LivingEntity.readAdditionalSaveData`: a `Brain` key rebuilds the brain, drawing
        // the sensors' start delays from the mob's random again.
        if let Some(saved) = tag::field(tag, "Brain")
            && let Some(mut brain) = super::new_brain(mob.mob_type)
        {
            brain.seed_shuffles(me.random.state());
            brain.randomly_delay_start(&mut me.random);
            super::brain::nbt::read(&mut brain, saved);
            mob.brain = Some(brain);
        }
        mob.left_handed = tag::bool_or(tag, "LeftHanded", false);
        if !matches!(mob.mob_type, MobType::ArmorStand | MobType::Mannequin) {
            mob.loot_table = match tag::field(tag, "DeathLootTable") {
                Some(Tag::String(raw)) => {
                    mc_bamboo_protocol::components::cursor::parse_identifier(raw)
                        .ok()
                        .map(String::into_boxed_str)
                }
                _ => None,
            };
            mob.loot_table_seed = tag::long_or(tag, "DeathLootTableSeed", 0);
        }
        mob.no_ai = tag::bool_or(tag, "NoAI", false);
        // ---- AgeableMob / Animal / Cow ----
        if mob.mob_type.is_ageable() && mob.mob_type.can_be_a_baby() {
            living::set_age(me, mob, tag::int_or(tag, "Age", 0));
            mob.forced_age = tag::int_or(tag, "ForcedAge", 0);
            mob.age_locked = tag::bool_or(tag, "AgeLocked", false);
        }
        if mob.mob_type.is_animal() || mob.mob_type == MobType::ZombieNautilus {
            mob.in_love = tag::int_or(tag, "InLove", 0);
            mob.love_cause = uuid_field(tag, "LoveCause");
        }
        // ---- Skeleton / Bogged ----
        if mob.mob_type == MobType::Skeleton {
            mob.freeze_conversion.read(
                tag,
                super::conversion::STRAY_CONVERSION_KEY,
                super::conversion::FREEZING_KEY,
            );
        }
        if mob.mob_type == MobType::Bogged {
            mob.bogged_sheared = tag::bool_or(tag, "sheared", false);
        }
        // ---- PatrollingMonster / Raider / Pillager ----
        if mob.mob_type.is_raider() {
            mob.raider = super::raider::Raider::load(tag);
        }
        if mob.mob_type == MobType::Pillager {
            super::pillager::load(mob, tag);
        }
        if mob.mob_type == MobType::Vindicator {
            mob.vindicator.johnny = super::vindicator::load_johnny(tag);
        }
        if mob.mob_type == MobType::Ravager {
            mob.ravager = super::ravager::load(tag);
        }
        if mob.mob_type == MobType::Evoker {
            super::evoker::load(mob, tag);
        }
        if mob.mob_type == MobType::Illusioner {
            super::illusioner::load(mob, tag);
        }
        if mob.mob_type == MobType::Vex {
            super::vex::load(mob, tag);
        }
        if mob.mob_type == MobType::GlowSquid {
            mob.squid.dark_ticks = tag::int_or(tag, "DarkTicksRemaining", 0);
        }
        if mob.mob_type == MobType::Bat {
            mob.bat.flags = tag::byte_or(tag, "BatFlags", 0) as u8;
        }
        if mob.mob_type == MobType::Bee {
            super::bee::read_nbt(mob, tag);
        }
        if mob.mob_type == MobType::Endermite {
            mob.endermite.life = tag::int_or(tag, "Lifetime", 0);
        }
        if mob.mob_type == MobType::Ghast {
            super::ghast::load(mob, tag);
        }
        if mob.mob_type == MobType::HappyGhast {
            // `HappyGhast.readAdditionalSaveData`：读 `still_timeout` 并同步标志。
            // `HappyGhast.readAdditionalSaveData`: read `still_timeout` and sync the flag.
            let timeout = tag::int_or(tag, super::happy_ghast::STILL_TIMEOUT_KEY, 0);
            mob.happy_ghast.set_still_timeout(timeout);
        }
        if mob.mob_type == MobType::Creaking
            && let Some(home) = tag::field(tag, "home_pos").and_then(super::creaking::home_from_tag)
        {
            super::creaking::bind(mob, home);
        }
        if mob.mob_type == MobType::SulfurCube {
            let state = &mut mob.sulfur_cube;
            state.pickup_timer = tag::int_or(tag, "pickup_timer", 0);
            state.from_bucket = tag::bool_or(tag, "from_bucket", false);
            state.fuse = tag::int_or(tag, "fuse", -1);
            state.max_fuse = state.fuse;
            // BODY 槽里的物品决定原型派生值；读盘时不移除任何属性修饰，
            // 存档里已经带着它们。
            let body = mob
                .equipment
                .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Body)
                .clone();
            super::sulfur_cube::collect_equipment_changes(mob, body);
        }
        if mob.mob_type == MobType::Phantom {
            let pos = tag::int_array(tag, "anchor_pos");
            mob.phantom.anchor = (pos.len() == 3).then(|| BlockPos::new(pos[0], pos[1], pos[2]));
            super::phantom::set_size(me, mob, tag::int_or(tag, "size", 0));
        }
        // `Turtle.readAdditionalSaveData`：先读自己的家方块，再交给父类。
        // `Turtle.readAdditionalSaveData`: the home first, then the superclass.
        if mob.mob_type == MobType::Turtle {
            let pos = tag::int_array(tag, "home_pos");
            mob.turtle.home_pos = if pos.len() == 3 {
                BlockPos::new(pos[0], pos[1], pos[2])
            } else {
                me.block_position()
            };
            mob.turtle.has_egg = tag::bool_or(tag, "has_egg", false);
        }
        if mob.mob_type == MobType::Rabbit {
            super::rabbit::set_variant(
                mob,
                super::rabbit::Variant::from_id(tag::int_or(tag, "RabbitType", 0)),
            );
            mob.rabbit.more_carrot_ticks = tag::int_or(tag, "MoreCarrotTicks", 0);
        }
        if mob.mob_type == MobType::Fox {
            read_fox(mob, tag);
        }
        if super::tame::is_tamable(mob.mob_type) {
            read_tame(mob, tag);
        }
        if mob.mob_type == MobType::ZombieNautilus
            && let Some(variant) =
                tag::string_or(tag, "variant").and_then(super::nautilus::Variant::from_name)
        {
            mob.nautilus.variant = variant.registry_id();
        }
        if mob.mob_type == MobType::Wolf {
            read_wolf(mob, tag);
        }
        // ---- Sheep / Chicken ----
        if mob.mob_type == MobType::Sheep {
            super::sheep::set_sheared(mob, tag::bool_or(tag, "Sheared", false));
            let color = tag::int_or(tag, "Color", 0);
            super::sheep::set_color(mob, mc_bamboo_core::sign::DyeColor::from_id(color));
        }
        if mob.mob_type == MobType::Armadillo {
            read_armadillo(mob, tag);
        }
        if mob.mob_type == MobType::CopperGolem {
            read_copper_golem(mob, tag);
        }
        if mob.mob_type == MobType::Frog {
            // `Frog.readAdditionalSaveData`：读不出品种就保留原来的。
            // `Frog.readAdditionalSaveData`: an unreadable variant keeps the current one.
            if let Some(variant) =
                tag::string_or(tag, "variant").and_then(super::frog::Variant::from_name)
            {
                mob.frog.variant = variant;
            }
        }
        if mob.mob_type == MobType::Allay {
            // `Allay.readAdditionalSaveData`：背包、监听者、复制冷却。
            super::allay::read_nbt(mob, tag);
        }
        if super::piglin::is_piglin(mob.mob_type) {
            // `AbstractPiglin` / `Piglin.readAdditionalSaveData`。
            super::piglin::read_nbt(me, mob, tag);
        }
        if mob.mob_type == MobType::Warden {
            // `Warden.readAdditionalSaveData`：读不出的键回到缺省值，再同步客户端愤怒等级。
            // `Warden.readAdditionalSaveData`: unreadable keys fall back to defaults,
            // then the client anger level is synced.
            if let Some(anger) = tag::field(tag, "anger") {
                mob.warden.anger = super::warden::AngerManagement::read_codec(anger);
            }
            if let Some(listener) = tag::field(tag, "listener") {
                mob.warden.listener =
                    crate::archive::passive::read_listener_for_vibration(listener);
            }
            mob.warden.client_anger_level = mob.warden.anger.get_active_anger(None);
        }
        if mob.mob_type == MobType::EnderDragon {
            // `EnderDragon.readAdditionalSaveData`：`DragonPhase` 有才设，越界当 `HOLDING_PATTERN`。
            // `EnderDragon.readAdditionalSaveData`: `DragonPhase` only when present.
            super::ender_dragon::read_nbt(mob, tag);
        }
        if mob.mob_type == MobType::Wither {
            // `WitherBoss.readAdditionalSaveData`：`Invul` 缺省 0。
            // `WitherBoss.readAdditionalSaveData`: `Invul` defaults to 0.
            mob.wither.invulnerable_ticks = tag::int_or(tag, "Invul", 0);
        }
        if mob.mob_type == MobType::Shulker {
            // `Shulker.readAdditionalSaveData`：贴面、开合、颜色。
            // `Shulker.readAdditionalSaveData`: face, lid and colour.
            super::shulker::read_nbt(mob, tag);
            super::shulker::sync_box(me, mob);
        }
        if mob.mob_type == MobType::SkeletonHorse
            && let Some(state) = mob.skeleton_horse.as_mut()
        {
            let trap = tag::bool_or(tag, "SkeletonTrap", false);
            state.trap_time = tag::int_or(tag, "SkeletonTrapTime", 0);
            crate::entity::mob::skeleton_horse::set_trap(mob, trap);
        }
        if mob.mob_type.is_camel() {
            // `Camel.readAdditionalSaveData`：读 `LastPoseTick`（缺省 0），负数设成坐姿。
            // `Camel.readAdditionalSaveData`: read `LastPoseTick` (default 0), negative
            // means sitting.
            super::camel::read_pose(mob, tag::long_or(tag, "LastPoseTick", 0));
        }
        if mob.mob_type == MobType::Goat {
            // `Goat.readAdditionalSaveData`：缺省不尖叫、两只角都在。
            // `Goat.readAdditionalSaveData`: not screaming and both horns by default.
            mob.goat.screaming = tag::bool_or(tag, "IsScreamingGoat", false);
            mob.goat.left_horn = tag::bool_or(tag, "HasLeftHorn", true);
            mob.goat.right_horn = tag::bool_or(tag, "HasRightHorn", true);
        }
        if mob.mob_type == MobType::Hoglin {
            // `Hoglin.readAdditionalSaveData`：三项缺省都是假 / 0。
            // `Hoglin.readAdditionalSaveData`: all three default to false / 0.
            mob.hoglin.immune_to_zombification =
                tag::bool_or(tag, "IsImmuneToZombification", false);
            mob.hoglin.time_in_overworld = tag::int_or(tag, "TimeInOverworld", 0);
            mob.hoglin.cannot_be_hunted = tag::bool_or(tag, "CannotBeHunted", false);
        }
        if mob.mob_type == MobType::Mooshroom {
            super::mooshroom::read_nbt(mob, tag);
        }
        if mob.mob_type == MobType::PolarBear {
            super::polar_bear::read_nbt(mob, tag);
        }
        if mob.mob_type == MobType::Panda {
            super::panda::read_nbt(mob, tag);
        }
        if mob.mob_type == MobType::Ocelot {
            super::ocelot::read_nbt(mob, tag);
        }
        if mob.mob_type == MobType::Cat {
            super::cat::read_nbt(mob, tag);
        }
        if mob.mob_type == MobType::Parrot {
            super::parrot::read_nbt(mob, tag);
        }
        if mob.mob_type == MobType::IronGolem {
            super::iron_golem::read_nbt(mob, tag);
        }
        if mob.mob_type == MobType::SnowGolem {
            super::snow_golem::read_nbt(mob, tag);
        }
        if matches!(mob.mob_type, MobType::Villager | MobType::WanderingTrader) {
            mob.villager.read_abstract_nbt(tag);
        }
        if mob.mob_type == MobType::Villager {
            mob.villager.read_villager_nbt(tag);
            // `Villager.readAdditionalSaveData` 末尾按读出的年龄与职业刷新大脑，
            // 保留从 `Brain` 标签读回的可序列化记忆。
            // `Villager.readAdditionalSaveData` refreshes the brain for the loaded age and
            // profession, keeping serialisable memories read from the `Brain` tag.
            super::villager_ai::refresh_brain_offline(me, mob);
        }
        if mob.mob_type == MobType::WanderingTrader {
            mob.wandering_trader.despawn_delay = tag::int_or(tag, "DespawnDelay", 0);
            let pos = tag::int_array(tag, "wander_target");
            mob.wandering_trader.wander_target =
                (pos.len() == 3).then(|| BlockPos::new(pos[0], pos[1], pos[2]));
            mob.age = mob.age.max(0);
        }
        if mob.mob_type == MobType::TraderLlama {
            mob.trader_llama.despawn_delay = tag::int_or(
                tag,
                "DespawnDelay",
                super::trader_llama::DEFAULT_DESPAWN_DELAY,
            );
        }
        if mob.mob_type == MobType::ZombieVillager {
            mob.zombie_villager.read_nbt(&mut mob.villager, tag);
        }
        if mob.mob_type == MobType::Chicken {
            mob.chicken_jockey = tag::bool_or(tag, "IsChickenJockey", false);
            // `input.getInt("EggLayTime").ifPresent`：没有这个键时保留构造时抽的值。
            // A missing key keeps the constructor's roll.
            mob.egg_time = tag::int_or(tag, "EggLayTime", mob.egg_time);
        }
        if matches!(mob.mob_type, MobType::Cow | MobType::Pig | MobType::Chicken) {
            if let Some(variant) = tag::string_or(tag, "variant").and_then(|name| {
                if mob.mob_type != MobType::Cow && !name.contains(':') {
                    CowVariant::from_name(&format!("minecraft:{name}"))
                } else {
                    CowVariant::from_name(name)
                }
            }) {
                mob.variant = variant;
            }
            let sound = tag::string_or(tag, "sound_variant");
            if mob.mob_type == MobType::Chicken {
                if let Some(variant) = sound.and_then(super::chicken::SoundVariant::from_name) {
                    mob.chicken_sound_variant = variant;
                }
            } else if mob.mob_type == MobType::Pig {
                if let Some(variant) = sound.and_then(super::pig::SoundVariant::from_name) {
                    mob.pig_sound_variant = variant;
                }
            } else if let Some(variant) = sound.and_then(CowSoundVariant::from_name) {
                mob.sound_variant = variant;
            }
        }
        // ---- AbstractFish / Salmon / TropicalFish / Pufferfish ----
        if mob.mob_type == MobType::Tadpole {
            // `Tadpole.readAdditionalSaveData`；`setFromBucket` 是空的，桶标志不读。存档里
            // 年龄已经到了的，下一刻长一刻时就变。
            // `Tadpole.readAdditionalSaveData`; `setFromBucket` is empty, so the bucket flag
            // is not read. A saved age already past the limit converts on the next tick.
            mob.tadpole_age = tag::int_or(tag, "Age", 0);
            mob.age_locked = tag::bool_or(tag, "AgeLocked", false);
        } else if super::fish::is_fish(mob.mob_type) {
            mob.fish.from_bucket = tag::bool_or(tag, "FromBucket", false);
        }
        if mob.mob_type == MobType::Dolphin {
            mob.dolphin.got_fish = tag::bool_or(tag, "GotFish", false);
            mob.dolphin.moistness = tag::int_or(tag, "Moistness", super::dolphin::TOTAL_MOISTNESS);
        }
        if mob.mob_type == MobType::Axolotl {
            mob.axolotl.variant = tag::int_or(tag, "Variant", super::axolotl::DEFAULT_VARIANT);
            mob.axolotl.from_bucket = tag::bool_or(tag, "FromBucket", false);
        }
        match mob.mob_type {
            MobType::Salmon => {
                let variant = tag::string_or(tag, "type")
                    .and_then(super::fish::salmon_variant_from_name)
                    .unwrap_or(1);
                mob.fish.variant = variant;
                super::fish::refresh_dimensions(me, mob);
            }
            MobType::TropicalFish => {
                mob.fish.variant = tag::int_or(tag, "Variant", 0);
            }
            MobType::Pufferfish => {
                mob.fish.puff_state = tag::int_or(tag, "PuffState", 0).min(2);
                super::fish::refresh_dimensions(me, mob);
            }
            _ => {}
        }
        super::equine::load(mob, tag);
        // ---- Zombie ----
        if mob.mob_type.uses_baby_metadata() {
            let baby = tag::bool_or(tag, "IsBaby", false);
            mob.set_zombie_baby(baby);
            let (width, height, eye) = mob.mob_type.dimensions(baby);
            me.dimensions = (width, height);
            mob.eye_height = eye;
        }
        if mob.mob_type.is_zombie() {
            mob.can_break_doors = tag::bool_or(tag, "CanBreakDoors", false);
            if mob.can_break_doors {
                mob.navigation.flags.can_open_doors = true;
                mob.goals.insert_break_door();
            }
            mob.drown_conversion.read(
                tag,
                super::drowned::DROWNED_CONVERSION_KEY,
                super::drowned::IN_WATER_TIME_KEY,
            );
            mob.drowned_converting = mob.drown_conversion.converting;
        }
        if mob.mob_type == MobType::ZombifiedPiglin {
            super::neutral::read_nbt(mob, tag);
        }
        if mob.mob_type == MobType::Creeper {
            super::creeper::read_nbt(mob, tag);
        }
        if mob.mob_type == MobType::Enderman {
            super::enderman::read_nbt(mob, tag);
        }
        super::neutral::begin_read(me, mob, tag);
        if mob.mob_type == MobType::ArmorStand {
            // `ArmorStand.readAdditionalSaveData`：读专属键，`NoAI` 恒真，并按标志恢复尺寸。
            // `ArmorStand.readAdditionalSaveData`: the keys, no AI, and the flag-driven size.
            mob.armor_stand.read_nbt(tag);
            mob.no_ai = true;
            // `readAdditionalSaveData` 读完 `Marker` 之后：`noPhysics = !hasPhysics()`，标记或
            // 无重力的盔甲架不做碰撞、不被推，`AbstractHurtingProjectile` 也打不到它。
            // After reading `Marker`, `readAdditionalSaveData` sets `noPhysics = !hasPhysics()`:
            // a marker or gravity-free armour stand skips collisions and pushes, and
            // `AbstractHurtingProjectile` never hits it.
            mob.no_physics = !mob.armor_stand.has_physics(mob.no_gravity);
            let (width, height, eye) = mob.armor_stand.dimensions();
            me.dimensions = (width, height);
            mob.eye_height = eye;
        }
        if mob.mob_type == MobType::Mannequin {
            let mannequin = super::mannequin::Mannequin::read(tag);
            let (width, height, eye) = mannequin.dimensions();
            mob.eye_height = eye;
            me.dimensions = (width, height);
            mob.no_ai = true;
            mob.mannequin = Some(std::sync::Arc::new(mannequin));
        }
        mob.passthrough = match tag {
            Tag::Compound(entries) => entries
                .iter()
                .filter(|(key, value)| {
                    PASSTHROUGH.contains(&key.as_str())
                        || (key == "Owner"
                            && matches!(value, Tag::String(_))
                            && super::tame::is_tamable(mob.mob_type))
                })
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
    });
    loaded.ok_or_else(|| Error::new("not a mob"))
}

/// 读一个已经是 `attributes` 列表的标签（玩家存档层和生物层共用）。
/// 非列表或坏条目直接跳过，绝不 panic。
///
/// Reads a tag that is already the `attributes` list (shared by players and mobs).
/// Non-list tags and malformed entries are skipped without panicking.
pub fn read_attributes_tag(attributes: &mut Attributes, tag: &Tag) {
    if let Tag::List(entries) = tag {
        apply_attributes(attributes, entries);
    }
}

/// `AttributeMap.apply`：逐条找实例（懒创建）、设基础值、加永久修饰符。
/// 实体没有的属性官方记一条警告跳过。
fn apply_attributes(attributes: &mut Attributes, entries: &[Tag]) {
    for entry in entries {
        let Some(id) = tag::string_or(entry, "id").and_then(attribute::by_name) else {
            continue;
        };
        let Some(instance) = attributes.instance(id) else {
            continue;
        };
        if let Some(base) = tag::field(entry, "base").and_then(|value| tag::java_f64(value).ok()) {
            instance.base = base;
        }
        let Some(Tag::List(modifiers)) = tag::field(entry, "modifiers") else {
            continue;
        };
        for modifier in modifiers {
            let (Some(name), Some(operation)) = (
                tag::string_or(modifier, "id"),
                tag::string_or(modifier, "operation").and_then(operation_from_name),
            ) else {
                continue;
            };
            let amount = tag::double_or(modifier, "amount", 0.0);
            instance.modifiers.retain(|existing| existing.id != name);
            instance.modifiers.push(Modifier {
                id: name.to_owned(),
                amount,
                operation,
                permanent: true,
            });
        }
    }
}

/// `AttributeInstance.Packed.LIST_CODEC`：懒创建过的实例，`base` 总写，`modifiers`
/// 只写永久的、空时省掉。官方按哈希序遍历（每次开服都可能不同），这里按注册表 ID。
/// 负零按官方 `DoubleTag.valueOf` 归一成正零。
///
/// Instantiated attributes only; `base` always, permanent `modifiers` when any.
/// Vanilla iterates in identity-hash order; this writes in registry id order.
/// Negative zero is normalized to positive zero like `DoubleTag.valueOf`.
pub fn attributes_tag(attributes: &Attributes) -> Tag {
    let zero_double = |v: f64| Tag::Double(if v == 0.0 { 0.0 } else { v });
    let mut entries: Vec<&Attribute> = attributes
        .entries
        .iter()
        .filter(|entry| entry.instantiated)
        .collect();
    entries.sort_by_key(|entry| entry.id);
    Tag::List(
        entries
            .into_iter()
            .map(|entry| {
                let mut out = vec![
                    (
                        "id".to_owned(),
                        Tag::String(attribute::name_of(entry.id).unwrap_or("").to_owned()),
                    ),
                    ("base".to_owned(), zero_double(entry.base)),
                ];
                let modifiers: Vec<Tag> = entry
                    .modifiers
                    .iter()
                    .filter(|modifier| modifier.permanent)
                    .map(|modifier| {
                        Tag::Compound(vec![
                            ("id".to_owned(), Tag::String(modifier.id.clone())),
                            ("amount".to_owned(), zero_double(modifier.amount)),
                            (
                                "operation".to_owned(),
                                Tag::String(operation_name(modifier.operation).to_owned()),
                            ),
                        ])
                    })
                    .collect();
                if !modifiers.is_empty() {
                    out.push(("modifiers".to_owned(), Tag::List(modifiers)));
                }
                Tag::Compound(out)
            })
            .collect(),
    )
}

const fn operation_name(operation: Operation) -> &'static str {
    match operation {
        Operation::AddValue => "add_value",
        Operation::AddMultipliedBase => "add_multiplied_base",
        Operation::AddMultipliedTotal => "add_multiplied_total",
    }
}

fn operation_from_name(name: &str) -> Option<Operation> {
    match name {
        "add_value" => Some(Operation::AddValue),
        "add_multiplied_base" => Some(Operation::AddMultipliedBase),
        "add_multiplied_total" => Some(Operation::AddMultipliedTotal),
        _ => None,
    }
}

/// `ComponentSerialization.CODEC` 写回时，只有 `text` 一个键的组件写成裸字符串。
///
/// A component that is only `{text: ...}` is written back as a bare string.
fn normalize_component(value: &Tag) -> Tag {
    if let Tag::Compound(entries) = value
        && let [(key, Tag::String(text))] = entries.as_slice()
        && key == "text"
    {
        return Tag::String(text.clone());
    }
    value.clone()
}

fn vec3_tag(value: Vec3) -> Tag {
    Tag::List(vec![
        Tag::Double(value.x),
        Tag::Double(value.y),
        Tag::Double(value.z),
    ])
}

/// `BlockPos.CODEC` 是三个 int 的数组。
fn block_pos_tag(pos: BlockPos) -> Tag {
    Tag::IntArray(vec![pos.x, pos.y, pos.z])
}

/// `LeashData.CODEC`：实体牵引者写 `{UUID: [I; ...]}`，拴绳结写 `[I; x, y, z]`。
pub(crate) fn leash_tag(attachment: &super::leash::LeashDelayed) -> Tag {
    match attachment {
        super::leash::LeashDelayed::Entity(uuid) => {
            Tag::Compound(vec![("UUID".to_owned(), uuid_tag(uuid))])
        }
        super::leash::LeashDelayed::Knot(pos) => block_pos_tag(*pos),
    }
}

/// 读 `leash` 键：实体牵引者是 `{UUID: [I; ...]}`，拴绳结是 `[I; x, y, z]`。
pub(crate) fn read_leash(tag: &Tag) -> Option<super::leash::LeashData> {
    let leash = tag::field(tag, "leash")?;
    match leash {
        Tag::Compound(_) => {
            let uuid = uuid_field(leash, "UUID")?;
            Some(super::leash::LeashData::from_disk(
                super::leash::LeashDelayed::Entity(uuid),
            ))
        }
        Tag::IntArray(words) if words.len() == 3 => Some(super::leash::LeashData::from_disk(
            super::leash::LeashDelayed::Knot(BlockPos::new(words[0], words[1], words[2])),
        )),
        _ => None,
    }
}

/// `UUIDUtil.CODEC`：四个 int，大端拆开。
pub(crate) fn uuid_tag(bytes: &[u8; 16]) -> Tag {
    let mut words = [0i32; 4];
    for (index, word) in words.iter_mut().enumerate() {
        let mut value = 0u32;
        for &byte in &bytes[index * 4..index * 4 + 4] {
            value = value << 8 | u32::from(byte);
        }
        *word = value as i32;
    }
    Tag::IntArray(words.to_vec())
}

/// `Fox.readAdditionalSaveData`：清空信任名单再逐个加回，最后 `setTargetGoals`。
///
/// `Fox.readAdditionalSaveData`: refill the trusted list, then `setTargetGoals`.
/// `Armadillo.readAdditionalSaveData`：`state` 缺省 `idle`，`scute_time` 没有时保留构造时抽的值。
///
/// `Armadillo.readAdditionalSaveData`: `state` defaults to `idle`; a missing
/// `scute_time` keeps the constructor's roll.
fn read_armadillo(mob: &mut super::Mob, tag: &Tag) {
    let state = tag::string_or(tag, "state")
        .and_then(super::armadillo::State::from_name)
        .unwrap_or_default();
    if mob.armadillo.state != state {
        mob.armadillo.state = state;
        mob.armadillo.in_state_ticks = 0;
    }
    mob.armadillo.scute_time = tag::int_or(tag, "scute_time", mob.armadillo.scute_time);
}

/// `CopperGolem.readAdditionalSaveData`：`next_weather_age` 缺省 -1，`weather_state`
/// 缺省 `unaffected`；读不出的字符串保留缺省值。
///
/// `CopperGolem.readAdditionalSaveData`: `next_weather_age` defaults to -1 and
/// `weather_state` to `unaffected`; an unreadable string keeps the default.
fn read_copper_golem(mob: &mut super::Mob, tag: &Tag) {
    mob.copper_golem.next_weathering_tick = tag::long_or(
        tag,
        "next_weather_age",
        super::copper_golem::UNSET_WEATHERING_TICK,
    );
    mob.copper_golem.weather_state = tag::string_or(tag, "weather_state")
        .and_then(super::copper_golem::WeatherState::from_name)
        .unwrap_or_default();
}

fn read_fox(mob: &mut super::Mob, tag: &Tag) {
    mob.fox.trusted = [None, None];
    if let Some(Tag::List(entries)) = tag::field(tag, "Trusted") {
        for entry in entries {
            if let Some(uuid) = uuid_words(entry) {
                mob.fox.add_trusted(uuid);
            }
        }
    }
    let fox = &mut mob.fox;
    fox.set(
        super::fox::FLAG_SLEEPING,
        tag::bool_or(tag, "Sleeping", false),
    );
    fox.variant = tag::string_or(tag, "Type")
        .and_then(super::fox::Variant::from_name)
        .unwrap_or_default();
    fox.set(
        super::fox::FLAG_SITTING,
        tag::bool_or(tag, "Sitting", false),
    );
    fox.set(
        super::fox::FLAG_CROUCHING,
        tag::bool_or(tag, "Crouching", false),
    );
    super::fox::set_target_goals(mob);
}

/// `TamableAnimal.addAdditionalSaveData`：`Owner`（有才写）和 `Sitting`。
fn write_tame(out: &mut Vec<(String, Tag)>, mob: &super::Mob) {
    if let Some(owner) = &mob.tame.owner {
        put(out, "Owner", uuid_tag(owner));
    }
    put(out, "Sitting", Tag::Byte(i8::from(mob.tame.ordered_to_sit)));
}

/// `Wolf.addAdditionalSaveData`：项圈（字节 ID）、品种、持续仇恨、叫声。
fn write_wolf(out: &mut Vec<(String, Tag)>, mob: &super::Mob) {
    let wolf = &mob.wolf;
    put(out, "CollarColor", Tag::Byte(wolf.collar as i8));
    put(out, "variant", Tag::String(wolf.variant_name().to_owned()));
    put(out, "anger_end_time", Tag::Long(wolf.anger_end_time));
    if let Some(target) = &wolf.angry_at {
        put(out, "angry_at", uuid_tag(target));
    }
    put(
        out,
        "sound_variant",
        Tag::String(wolf.sound_variant_name().to_owned()),
    );
}

/// `TamableAnimal.readAdditionalSaveData`：有主人就 `setTame(true, false)`，
/// 没有就 `setTame(false, true)`（带副作用，狼的最大生命回到 8）；坐姿跟着 `Sitting`。
/// 旧存档中的字符串主人交给区块接收方解析。在此之前保留狼存档里的最大生命。
///
/// Defer legacy owner strings until column delivery. Preserve a wolf's saved maximum health meanwhile.
fn read_tame(mob: &mut super::Mob, tag: &Tag) {
    match uuid_field(tag, "Owner") {
        Some(owner) => {
            mob.tame.owner = Some(owner);
            super::tame::set_tame(mob, true, false);
        }
        None => {
            mob.tame.owner = None;
            super::tame::set_tame(mob, false, tag::string_or(tag, "Owner").is_none());
        }
    }
    mob.tame.ordered_to_sit = tag::bool_or(tag, "Sitting", false);
    let sitting = mob.tame.ordered_to_sit;
    mob.tame.set_in_sitting_pose(sitting);
}

/// 狼的专用存档字段。 / Wolf-specific save fields.
fn read_wolf(mob: &mut super::Mob, tag: &Tag) {
    if let Some(variant) = tag::string_or(tag, "variant").and_then(super::wolf::variant_id) {
        mob.wolf.variant = variant;
    }
    mob.wolf.collar = match tag::field(tag, "CollarColor") {
        Some(Tag::Byte(id)) if (0..16).contains(id) => i32::from(*id),
        Some(Tag::Byte(_)) => 0,
        _ => 14,
    };
    mob.wolf.anger_end_time = tag::long_or(tag, "anger_end_time", -1);
    mob.wolf.angry_at = uuid_field(tag, "angry_at");
    mob.wolf.angry_at_uid = None;
    if let Some(sound) =
        tag::string_or(tag, "sound_variant").and_then(super::wolf::sound_variant_id)
    {
        mob.wolf.sound_variant = sound;
    }
}

fn uuid_words(tag: &Tag) -> Option<[u8; 16]> {
    match tag {
        Tag::IntArray(words) if words.len() == 4 => {
            let mut out = [0u8; 16];
            for (index, word) in words.iter().enumerate() {
                out[index * 4..index * 4 + 4].copy_from_slice(&(*word as u32).to_be_bytes());
            }
            Some(out)
        }
        _ => None,
    }
}

pub(crate) fn uuid_field(tag: &Tag, key: &str) -> Option<[u8; 16]> {
    match tag::field(tag, key) {
        Some(Tag::IntArray(words)) if words.len() == 4 => {
            let mut out = [0u8; 16];
            for (index, word) in words.iter().enumerate() {
                out[index * 4..index * 4 + 4].copy_from_slice(&(*word as u32).to_be_bytes());
            }
            Some(out)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 监守者存档往返保留 `anger` / `listener`；读档的愤怒先按 UUID 暂存，
    /// 客户端等级按官方 `syncClientAngerLevel` 仍是 0。
    ///
    /// A warden save round-trips `anger` / `listener`; loaded anger stays
    /// UUID-staged and the client level is 0 as in vanilla `syncClientAngerLevel`.
    #[test]
    fn warden_nbt_round_trip_keeps_anger_and_listener() {
        let mut entity = Entity::by_mob_type(MobType::Warden, Vec3::new(0.5, 64.0, 0.5));
        entity.with_mob(|_, mob| {
            mob.warden.anger.increase_anger(1, [7; 16], 95, true);
            mob.warden.client_anger_level = 95;
        });
        let row = entity.split();
        let tag = write_mob(&row).expect("write warden");
        let Tag::Compound(entries) = &tag else {
            panic!("mob NBT is a compound");
        };
        let has = |key: &str| entries.iter().any(|(name, _)| name == key);
        assert!(has("anger"));
        assert!(has("listener"));
        let loaded = read_mob(&tag, "minecraft:warden", 7)
            .expect("read warden")
            .expect("modelled");
        let mut rebuilt = loaded.into_entity();
        rebuilt.with_mob(|_, mob| {
            assert_eq!(mob.mob_type, MobType::Warden);
            assert_eq!(mob.warden.anger.anger_by_uuid, vec![([7; 16], 95)]);
            assert_eq!(mob.warden.client_anger_level, 0);
        });
    }

    /// 凋灵存档往返保留 `Invul`（无敌刻数）。
    ///
    /// A wither save round-trips `Invul` (the invulnerability ticks).
    #[test]
    fn wither_nbt_round_trip_keeps_invul() {
        let mut entity = Entity::by_mob_type(MobType::Wither, Vec3::new(0.5, 64.0, 0.5));
        entity.with_mob(|_, mob| {
            mob.wither.invulnerable_ticks = 137;
        });
        let row = entity.split();
        let tag = write_mob(&row).expect("write wither");
        let Tag::Compound(entries) = &tag else {
            panic!("mob NBT is a compound");
        };
        assert!(
            entries
                .iter()
                .any(|(name, value)| name == "Invul" && *value == Tag::Int(137))
        );
        let loaded = read_mob(&tag, "minecraft:wither", 7)
            .expect("read wither")
            .expect("modelled");
        let mut rebuilt = loaded.into_entity();
        rebuilt.with_mob(|_, mob| {
            assert_eq!(mob.mob_type, MobType::Wither);
            assert_eq!(mob.wither.invulnerable_ticks, 137);
        });
    }

    fn round_trip(instances: Vec<EffectInstance>) -> EffectMap {
        let mut map = EffectMap::new();
        map.load(instances);
        let tag = Tag::Compound(vec![("active_effects".to_owned(), effects_tag(&map))]);
        read_effects(&tag)
    }

    #[test]
    fn effect_archive_round_trips_all_fields() {
        let mut instance =
            EffectInstance::with_flags(mob_effect::REGENERATION, 1234, 3, true, false);
        instance.show_icon = false;
        instance.hidden = Some(Box::new(EffectInstance::with_amplifier(
            mob_effect::REGENERATION,
            600,
            1,
        )));
        let mut infinite = EffectInstance::with_amplifier(mob_effect::SPEED, -1, 255);
        infinite.ambient = true;
        let map = round_trip(vec![instance.clone(), infinite.clone()]);
        assert_eq!(map.entries(), vec![infinite, instance]);
    }

    #[test]
    fn effect_archive_defaults_match_the_vanilla_codec() {
        let tag = effect_tag(&EffectInstance::new(mob_effect::SPEED, 100));
        assert_eq!(tag::string_or(&tag, "id"), Some("minecraft:speed"));
        // 官方 codec 省掉等于缺省值的键：`amplifier` / `ambient` /
        // `show_particles` 都不写，`duration` 和 `show_icon` 写。
        assert!(tag::field(&tag, "amplifier").is_none());
        assert!(tag::field(&tag, "ambient").is_none());
        assert!(tag::field(&tag, "show_particles").is_none());
        assert_eq!(tag::int_or(&tag, "duration", -1), 100);
        assert!(tag::bool_or(&tag, "show_icon", false));
        // 非缺省值时写 Byte 标签，读回来按任意数值标签取值。
        let tagged = effect_tag(&EffectInstance::with_flags(
            mob_effect::REGENERATION,
            1234,
            2,
            true,
            false,
        ));
        assert!(matches!(
            tag::field(&tagged, "amplifier"),
            Some(Tag::Byte(2))
        ));
        assert_eq!(tag::int_or(&tagged, "amplifier", -1), 2);
        assert!(tag::bool_or(&tagged, "ambient", false));
        assert!(!tag::bool_or(&tagged, "show_particles", true));
        // 改坏确认：把 show_icon 写成 false，往返会丢掉图标。
        let mut broken = EffectInstance::new(mob_effect::SPEED, 100);
        broken.show_icon = false;
        assert!(!tag::bool_or(&effect_tag(&broken), "show_icon", true));
        assert!(tag::bool_or(&tag, "show_icon", false));
    }

    #[test]
    fn unknown_effect_ids_and_bad_tags_are_skipped() {
        let tag = Tag::Compound(vec![(
            "active_effects".to_owned(),
            Tag::List(vec![
                Tag::Compound(vec![
                    (
                        "id".to_owned(),
                        Tag::String("minecraft:not_an_effect".to_owned()),
                    ),
                    ("duration".to_owned(), Tag::Int(100)),
                ]),
                Tag::String("not a compound".to_owned()),
                effect_tag(&EffectInstance::new(mob_effect::HASTE, 42)),
            ]),
        )]);
        let map = read_effects(&tag);
        assert_eq!(map.len(), 1);
        assert_eq!(map.get(mob_effect::HASTE).unwrap().duration, 42);
    }

    /// `equipment` 跟在 `LivingEntity` 的键后面、`drop_chances` 跟在 `PersistenceRequired`
    /// 后面；读回来装备和几率都一样，属性修饰符要等第一刻的装备比较才挂上。
    #[test]
    fn equipment_and_drop_chances_round_trip_in_the_vanilla_key_order() {
        use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

        let mut zombie = Entity::zombie(Vec3::new(0.5, 64.0, 0.5));
        let helmet = ItemStack::new(mc_bamboo_data::items::IRON_HELMET, 1);
        if let Some(mob) = zombie.kind.mob_mut() {
            mob.equipment.set(EquipmentSlot::Head, helmet.clone());
            mob.equipment.set_drop_chance(
                EquipmentSlot::Head,
                super::super::equipment::GUARANTEED_DROP_CHANCE,
            );
        }
        let tag = write_mob(&zombie.split()).expect("zombie saves");
        let Tag::Compound(entries) = &tag else {
            panic!("a compound");
        };
        let keys: Vec<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
        let at = |key: &str| keys.iter().position(|candidate| *candidate == key).unwrap();
        assert!(at("equipment") > at("Brain"));
        assert!(at("equipment") < at("CanPickUpLoot"));
        assert_eq!(at("drop_chances"), at("PersistenceRequired") + 1);
        let row = read_mob(&tag, "minecraft:zombie", 3)
            .expect("reads")
            .expect("a zombie");
        let entity = row.into_entity();
        let mob = entity.kind.mob().expect("a mob");
        assert_eq!(mob.equipment.get(EquipmentSlot::Head), &helmet);
        assert!(mob.equipment.is_preserved(EquipmentSlot::Head));
    }

    /// 牛没有装备、几率是缺省值：两个键都不写。
    #[test]
    fn a_cow_writes_no_equipment_keys() {
        let cow = Entity::cow(Vec3::new(0.5, 64.0, 0.5));
        let tag = write_mob(&cow.split()).expect("cow saves");
        assert!(tag::field(&tag, "equipment").is_none());
        assert!(tag::field(&tag, "drop_chances").is_none());
    }

    /// `leash` 键：实体牵引者写 `{UUID: [I; ...]}`，拴绳结写 `[I; x, y, z]`，读回来
    /// 都变成延迟身份、等 tick 重连。
    #[test]
    fn leash_round_trips_both_kinds_of_attachment() {
        use super::super::leash::{LeashData, LeashDelayed};

        let uuid = [
            0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
            0xff, 0x00,
        ];
        let mut cow = Entity::cow(Vec3::new(0.5, 64.0, 0.5));
        cow.with_mob(|_, mob| {
            mob.leash = Some(LeashData::new(1, LeashDelayed::Entity(uuid)));
        });
        let tag = write_mob(&cow.split()).expect("cow saves");
        let leash = tag::field(&tag, "leash").expect("leash written");
        match leash {
            Tag::Compound(entries) => {
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].0, "UUID");
            }
            other => panic!("expected a compound, got {other:?}"),
        }
        let row = read_mob(&tag, "minecraft:cow", 3)
            .expect("reads")
            .expect("a cow");
        let mob = row.into_entity().kind.mob().cloned().expect("a mob");
        let data = mob.leash.expect("leash read back");
        assert_eq!(data.holder, None);
        assert_eq!(data.attachment, LeashDelayed::Entity(uuid));

        let mut cow = Entity::cow(Vec3::new(0.5, 64.0, 0.5));
        cow.with_mob(|_, mob| {
            mob.leash = Some(LeashData::new(
                1,
                LeashDelayed::Knot(BlockPos::new(3, 4, 5)),
            ));
        });
        let tag = write_mob(&cow.split()).expect("cow saves");
        match tag::field(&tag, "leash").expect("leash written") {
            Tag::IntArray(words) => assert_eq!(words, &[3, 4, 5]),
            other => panic!("expected an int array, got {other:?}"),
        }
        let row = read_mob(&tag, "minecraft:cow", 3)
            .expect("reads")
            .expect("a cow");
        let mob = row.into_entity().kind.mob().cloned().expect("a mob");
        let data = mob.leash.expect("leash read back");
        assert_eq!(data.holder, None);
        assert_eq!(data.attachment, LeashDelayed::Knot(BlockPos::new(3, 4, 5)));
    }

    /// `DeathLootTable` / `DeathLootTableSeed` 读写档按官方 `Mob` 字节码：
    /// 合法资源名规范化、空串成 `minecraft:`、非法或非字符串丢弃、`ArmorStand` / `Mannequin` 忽略。
    ///
    /// `DeathLootTable` / `DeathLootTableSeed` round-trip per vanilla `Mob` bytecode:
    /// valid ids normalize, empty string becomes `minecraft:`, invalid or non-string tags
    /// are dropped, and `ArmorStand` / `Mannequin` ignore both keys.
    #[test]
    fn death_loot_table_nbt_round_trips_and_validates_like_vanilla() {
        let roundtrip = |id: &str, extra: Vec<(&str, Tag)>| {
            let mut entries = vec![
                (
                    "Pos".to_owned(),
                    Tag::List(vec![Tag::Double(0.5), Tag::Double(64.0), Tag::Double(0.5)]),
                ),
                ("UUID".to_owned(), Tag::IntArray(vec![1, 2, 3, 4])),
            ];
            for (k, v) in extra {
                entries.push((k.to_owned(), v));
            }
            let input = Tag::Compound(entries);
            let row = read_mob(&input, id, 3)
                .expect("reads")
                .expect("known entity");
            write_mob(&row.into_entity().split()).expect("writes")
        };

        // 短名补 `minecraft:`，且键序在 `LeftHanded` 之后、`DeathLootTableSeed` 之前。
        // Short names gain `minecraft:`, saved right between `LeftHanded` and `DeathLootTableSeed`.
        let saved = roundtrip(
            "minecraft:zombie",
            vec![
                (
                    "DeathLootTable",
                    Tag::String("blocks/diamond_block".to_owned()),
                ),
                ("DeathLootTableSeed", Tag::Long(99)),
            ],
        );
        assert_eq!(
            tag::field(&saved, "DeathLootTable"),
            Some(&Tag::String("minecraft:blocks/diamond_block".to_owned()))
        );
        assert_eq!(
            tag::field(&saved, "DeathLootTableSeed"),
            Some(&Tag::Long(99))
        );
        let Tag::Compound(entries) = &saved else {
            panic!("compound");
        };
        let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
        let at = |k: &str| keys.iter().position(|c| *c == k).unwrap();
        assert_eq!(at("DeathLootTable"), at("LeftHanded") + 1);
        assert_eq!(at("DeathLootTableSeed"), at("DeathLootTable") + 1);

        // 空串和 `empty` 按 `Identifier.CODEC` 都是合法键。
        // Empty string and `empty` are both valid `Identifier.CODEC` keys.
        let empty_str = roundtrip(
            "minecraft:cow",
            vec![("DeathLootTable", Tag::String(String::new()))],
        );
        assert_eq!(
            tag::field(&empty_str, "DeathLootTable"),
            Some(&Tag::String("minecraft:".to_owned()))
        );
        let empty_key = roundtrip(
            "minecraft:cow",
            vec![("DeathLootTable", Tag::String("empty".to_owned()))],
        );
        assert_eq!(
            tag::field(&empty_key, "DeathLootTable"),
            Some(&Tag::String("minecraft:empty".to_owned()))
        );

        // 非法资源名或非字符串丢弃；种子为 0 不写，非零种子无表也写。
        // Invalid ids or non-strings are dropped; seed 0 is omitted, non-zero seed saves alone.
        let invalid = roundtrip(
            "minecraft:cow",
            vec![
                ("DeathLootTable", Tag::String("INVALID!".to_owned())),
                ("DeathLootTableSeed", Tag::Long(0)),
            ],
        );
        assert_eq!(tag::field(&invalid, "DeathLootTable"), None);
        assert_eq!(tag::field(&invalid, "DeathLootTableSeed"), None);

        let seed_only = roundtrip(
            "minecraft:pig",
            vec![
                ("DeathLootTable", Tag::Int(7)),
                ("DeathLootTableSeed", Tag::Long(-42)),
            ],
        );
        assert_eq!(tag::field(&seed_only, "DeathLootTable"), None);
        assert_eq!(
            tag::field(&seed_only, "DeathLootTableSeed"),
            Some(&Tag::Long(-42))
        );

        // `ArmorStand` 与 `Mannequin` 不是 `Mob`，两个键都忽略。
        // `ArmorStand` and `Mannequin` are not `Mob`s and ignore both keys.
        for non_mob in ["minecraft:armor_stand", "minecraft:mannequin"] {
            let saved = roundtrip(
                non_mob,
                vec![
                    (
                        "DeathLootTable",
                        Tag::String("minecraft:blocks/diamond_block".to_owned()),
                    ),
                    ("DeathLootTableSeed", Tag::Long(7)),
                ],
            );
            assert_eq!(tag::field(&saved, "DeathLootTable"), None, "{non_mob}");
            assert_eq!(tag::field(&saved, "DeathLootTableSeed"), None, "{non_mob}");
        }
    }
}
