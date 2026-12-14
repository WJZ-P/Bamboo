//! 三种实体的官方存档 NBT，见 `docs/m3-storage.md` 5.5 与官方
//! `Entity.saveWithoutId` / `addAdditionalSaveData` / `readAdditionalSaveData`。
//!
//! 官方不存实体随机源、tick 计数、上一刻位置和碰撞标志；Bamboo 的这些字段读回时按
//! 构造器的默认值重建。`UUID` 从公共实体行写出。
//! 不认识的实体 `id` 整条原样保留（第二段区块盒子里做）。

use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::{blocks, registries::entity_type as kinds};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{components::archive::slots, item::ItemStack};

mod area_effect_cloud;
mod arrow;
mod decor;
mod egg;
mod shulker_bullet;
mod spit;
mod splash_potion;

use super::tag::{self, Error, Result, put};
use crate::{
    BlockState,
    entity::{
        Entity, EntityKind, EntityPersistentData, EntityRow, EntityUid, ExperienceOrb,
        FallingBlock, GroundItem, JavaRandom, LeashKnot, PrimedTnt,
    },
};

/// 存档和重连使用的持久 UUID。 / Persistent identity used for saving and rejoining.
pub fn entity_uuid_of(row: &crate::entity::EntityRow) -> [u8; 16] {
    public_uuid(&row.public)
}

/// 实体在存档和记分板上使用的 UUID。
///
/// The UUID used by entity saves and score holders.
pub fn public_uuid(public: &crate::entity::EntityPublic) -> [u8; 16] {
    public.uuid
}

/// 官方 `Entity.saveWithoutId` 写出的共通键。`EntityStore` 里的 uid 当作网络实体 ID。
pub fn write_entity(row: &EntityRow) -> Result<Tag> {
    write_fields(row, false)
}

/// 谓词读取不带类型键的实体数据，浮漂等不写入区块的实体也有通用字段。
/// Predicates read entity data without a type key, including common fields on unsaved entities.
pub fn predicate_tag(row: &EntityRow) -> Result<Tag> {
    let mut tag = write_fields(row, true)?;
    if let Tag::Compound(fields) = &mut tag {
        fields.retain(|(name, _)| name != "id");
    }
    Ok(tag)
}

fn write_fields(row: &EntityRow, predicate: bool) -> Result<Tag> {
    let mut out = Vec::new();
    let public = &row.public;
    let state = &row.state;
    let id = match &public.kind {
        crate::entity::KindPublic::FallingBlock { .. } => kinds::FALLING_BLOCK,
        crate::entity::KindPublic::Tnt { .. } => kinds::TNT,
        crate::entity::KindPublic::Item { .. } => kinds::ITEM,
        crate::entity::KindPublic::ExperienceOrb { .. } => kinds::EXPERIENCE_ORB,
        crate::entity::KindPublic::LeashKnot { .. } => kinds::LEASH_KNOT,
        crate::entity::KindPublic::Painting(_) => kinds::PAINTING,
        crate::entity::KindPublic::ItemFrame(frame) => frame.entity_type(),
        crate::entity::KindPublic::Arrow(arrow) => arrow.variant.entity_type(),
        crate::entity::KindPublic::LlamaSpit(_) => kinds::LLAMA_SPIT,
        crate::entity::KindPublic::Egg(egg) => egg.kind.entity_type(),
        crate::entity::KindPublic::SplashPotion(potion) => potion.variant.entity_type(),
        crate::entity::KindPublic::AreaEffectCloud(_) => kinds::AREA_EFFECT_CLOUD,
        crate::entity::KindPublic::SmallFireball(_) => kinds::SMALL_FIREBALL,
        crate::entity::KindPublic::LargeFireball(_) => kinds::FIREBALL,
        // 官方闪电与钓鱼浮漂不写进存档（`EntityType.canSerialize` / `noSave` 为假），这里不导出它们。
        // Vanilla lightning bolts and fishing hooks are not serialized (`noSave()`); skip them.
        crate::entity::KindPublic::LightningBolt(_) | crate::entity::KindPublic::FishingHook(_) => {
            if !predicate {
                return Ok(Tag::Compound(Vec::new()));
            }
            public.kind.entity_type()
        }
        crate::entity::KindPublic::EvokerFangs => kinds::EVOKER_FANGS,
        crate::entity::KindPublic::OminousItemSpawner(_) => kinds::OMINOUS_ITEM_SPAWNER,
        crate::entity::KindPublic::WindCharge(charge) => match charge.variant {
            crate::entity::wind_charge::WindChargeVariant::Player => kinds::WIND_CHARGE,
            crate::entity::wind_charge::WindChargeVariant::Breeze => kinds::BREEZE_WIND_CHARGE,
        },
        crate::entity::KindPublic::WitherSkull(_) => kinds::WITHER_SKULL,
        crate::entity::KindPublic::DragonFireball(_) => kinds::DRAGON_FIREBALL,
        crate::entity::KindPublic::ShulkerBullet(_) => kinds::SHULKER_BULLET,
        crate::entity::KindPublic::Boat(boat) => boat.entity_type,
        crate::entity::KindPublic::FireworkRocket(_) => kinds::FIREWORK_ROCKET,
        crate::entity::KindPublic::Minecart(cart) => cart.entity_type,
        crate::entity::KindPublic::EyeOfEnder(_) => kinds::EYE_OF_ENDER,
        crate::entity::KindPublic::EndCrystal(_) => kinds::END_CRYSTAL,
        crate::entity::KindPublic::Decor(decor) => decor.entity_type(),
        crate::entity::KindPublic::Cushion(_) => kinds::CUSHION,
        crate::entity::KindPublic::Mob(_) => return crate::entity::mob::nbt::write_mob(row),
    };
    put(
        &mut out,
        "id",
        Tag::String(
            kinds::name_of(id)
                .ok_or_else(|| Error::new("unknown entity type"))?
                .to_owned(),
        ),
    );
    put(&mut out, "Pos", vec3_tag(public.position));
    put(&mut out, "Motion", vec3_tag(public.delta));
    put(
        &mut out,
        "Rotation",
        Tag::List(vec![
            Tag::Float(public.yaw),
            Tag::Float(match &public.kind {
                crate::entity::KindPublic::Arrow(arrow) => arrow.pitch,
                crate::entity::KindPublic::LlamaSpit(spit) => spit.pitch,
                crate::entity::KindPublic::Egg(egg) => egg.x_rot,
                crate::entity::KindPublic::SplashPotion(potion) => potion.x_rot,
                crate::entity::KindPublic::WindCharge(charge) => charge.pitch,
                crate::entity::KindPublic::WitherSkull(skull) => skull.pitch,
                crate::entity::KindPublic::DragonFireball(fireball) => fireball.pitch,
                crate::entity::KindPublic::ShulkerBullet(bullet) => bullet.pitch,
                crate::entity::KindPublic::SmallFireball(fireball) => fireball.pitch,
                crate::entity::KindPublic::LargeFireball(fireball) => fireball.pitch,
                crate::entity::KindPublic::FireworkRocket(firework) => firework.pitch,
                crate::entity::KindPublic::Minecart(cart) => cart.pitch,
                crate::entity::KindPublic::ItemFrame(frame) => frame.x_rot,
                crate::entity::KindPublic::Decor(decor) => decor.x_rot,
                _ => 0.0,
            }),
        ]),
    );
    put(&mut out, "fall_distance", Tag::Double(state.fall_distance));
    put(
        &mut out,
        "Fire",
        Tag::Short(clamp_short(state.remaining_fire_ticks)),
    );
    if public.ticks_frozen > 0 {
        put(&mut out, "TicksFrozen", Tag::Int(public.ticks_frozen));
    }
    // 官方 getAirSupply() 默认 300；Bamboo 的非生物实体只有装饰实体和坐垫记了空气值。
    // Vanilla's getAirSupply() defaults to 300; among non-mobs only decor entities
    // and cushions keep an air value.
    let base = match &public.kind {
        crate::entity::KindPublic::Decor(decor) => Some(&decor.base),
        crate::entity::KindPublic::Cushion(cushion) => Some(&cushion.base),
        _ => None,
    };
    put(
        &mut out,
        "Air",
        Tag::Short(base.map_or(300, |base| base.air) as i16),
    );
    put(&mut out, "OnGround", Tag::Byte(i8::from(public.on_ground)));
    let invulnerable = match &state.kind {
        crate::entity::KindState::Item(data) => data.invulnerable,
        crate::entity::KindState::ExperienceOrb(data) => data.invulnerable,
        crate::entity::KindState::EvokerFangs(data) => data.invulnerable,
        crate::entity::KindState::EyeOfEnder(data) => data.invulnerable,
        crate::entity::KindState::OminousItemSpawner(data) => data.invulnerable,
        crate::entity::KindState::AreaEffectCloud(data) => data.invulnerable,
        crate::entity::KindState::Boat(boat) => boat.invulnerable,
        crate::entity::KindState::Minecart(cart) => cart.invulnerable,
        crate::entity::KindState::Painting(painting) => painting.invulnerable,
        crate::entity::KindState::ItemFrame(frame) => frame.invulnerable,
        crate::entity::KindState::LeashKnot(knot) => knot.invulnerable,
        crate::entity::KindState::FallingBlock(falling) => falling.invulnerable,
        crate::entity::KindState::Tnt { invulnerable, .. } => *invulnerable,
        crate::entity::KindState::ShulkerBullet(bullet) => bullet.invulnerable,
        crate::entity::KindState::WindCharge(charge) => charge.invulnerable,
        crate::entity::KindState::Arrow(arrow) => arrow.invulnerable,
        crate::entity::KindState::LlamaSpit(spit) => spit.invulnerable,
        crate::entity::KindState::Egg(egg) => egg.invulnerable,
        crate::entity::KindState::SplashPotion(potion) => potion.invulnerable,
        crate::entity::KindState::SmallFireball(fireball) => fireball.invulnerable,
        crate::entity::KindState::LargeFireball(fireball) => fireball.core.invulnerable,
        crate::entity::KindState::WitherSkull(skull) => skull.invulnerable,
        crate::entity::KindState::DragonFireball(fireball) => fireball.invulnerable,
        crate::entity::KindState::FireworkRocket(rocket) => rocket.invulnerable,
        _ => {
            matches!(&public.kind, crate::entity::KindPublic::EndCrystal(crystal) if crystal.invulnerable)
                || base.is_some_and(|base| base.invulnerable)
        }
    };
    put(&mut out, "Invulnerable", Tag::Byte(i8::from(invulnerable)));
    put(&mut out, "PortalCooldown", Tag::Int(state.portal_cooldown));
    // `invulnerable_time` 只在大于 0 时写；非生物实体里只有地上的物品记了它。
    // `invulnerable_time` only when positive; among non-mobs only ground items keep it.
    if let crate::entity::KindState::Item(item) = &state.kind
        && item.invulnerable_time > 0
    {
        put(
            &mut out,
            "invulnerable_time",
            Tag::Int(item.invulnerable_time),
        );
    }
    put(&mut out, "UUID", uuid_tag(&entity_uuid_of(row)));
    if let Some(name) = &public.base_name {
        put(&mut out, "CustomName", (**name).clone());
    }
    // `Entity.saveWithoutId`：静音才写 `Silent`，在 `UUID`（和没建模的 `CustomName`）之后。
    // `Entity.saveWithoutId` writes `Silent` only when set, after `UUID` (and the unmodelled
    // `CustomName`).
    let silent = match (&public.kind, &state.kind) {
        (crate::entity::KindPublic::Item { silent, .. }, _) => *silent,
        (crate::entity::KindPublic::FireworkRocket(data), _) => data.silent,
        (_, crate::entity::KindState::ExperienceOrb(data)) => data.silent,
        (_, crate::entity::KindState::ShulkerBullet(data)) => data.silent,
        (_, crate::entity::KindState::Arrow(data)) => data.silent,
        _ => false,
    };
    if silent {
        put(&mut out, "Silent", Tag::Byte(1));
    }
    if let Some(base) = base {
        decor::write_base_optional(base, &mut out);
    }
    // `Entity.saveWithoutId`：标签集合非空才写 `Tags`，顺序就是集合的遍历顺序。
    // `Entity.saveWithoutId`: `Tags` only when the set is non-empty, in iteration order.
    if !state.tags.is_empty() {
        put(
            &mut out,
            "Tags",
            Tag::List(state.tags.iter().cloned().map(Tag::String).collect()),
        );
    }
    if let Some(base) = base {
        decor::write_custom_data(base, &mut out);
    }

    use crate::entity::KindState;
    let predicate = match &state.kind {
        KindState::Arrow(shot) => shot.can_break.as_deref(),
        KindState::LlamaSpit(shot) => shot.can_break.as_deref(),
        KindState::Egg(shot) => shot.can_break.as_deref(),
        KindState::SplashPotion(shot) => shot.can_break.as_deref(),
        KindState::SmallFireball(shot) => shot.can_break.as_deref(),
        KindState::LargeFireball(shot) => shot.core.can_break.as_deref(),
        KindState::FireworkRocket(shot) => shot.can_break.as_deref(),
        KindState::WindCharge(shot) => shot.can_break.as_deref(),
        KindState::WitherSkull(shot) => shot.can_break.as_deref(),
        KindState::DragonFireball(shot) => shot.can_break.as_deref(),
        KindState::ShulkerBullet(shot) => shot.can_break.as_deref(),
        _ => None,
    };
    if let Some(predicate) = predicate
        && let Ok(encoded) =
            mc_bamboo_protocol::components::archive::components::encode_value(predicate, 0)
    {
        put(&mut out, "can_break", encoded.to_tag());
    }
    match &public.kind {
        crate::entity::KindPublic::FallingBlock { state: block, .. } => {
            let crate::entity::KindState::FallingBlock(saved) = &state.kind else {
                return Err(Error::new("mismatched falling block entity halves"));
            };
            put(&mut out, "BlockState", tag::encode_block_state(*block));
            put(&mut out, "Time", Tag::Int(saved.time));
            put(&mut out, "DropItem", Tag::Byte(i8::from(saved.drop_item)));
            put(
                &mut out,
                "HurtEntities",
                Tag::Byte(i8::from(saved.hurt_entities)),
            );
            put(
                &mut out,
                "FallHurtAmount",
                Tag::Float(saved.fall_damage_per_distance),
            );
            put(&mut out, "FallHurtMax", Tag::Int(saved.fall_damage_max));
            // 官方 `addAdditionalSaveData`：`blockData` 非空才写，键序在 `CancelDrop` 之前。
            // Vanilla writes `TileEntityData` only when `blockData` is set, before `CancelDrop`.
            if let Some(data) = &saved.block_data {
                put(&mut out, "TileEntityData", (**data).clone());
            }
            put(
                &mut out,
                "CancelDrop",
                Tag::Byte(i8::from(saved.cancel_drop)),
            );
        }
        crate::entity::KindPublic::Tnt { fuse } => {
            put(&mut out, "fuse", Tag::Short(clamp_short(*fuse)));
            put(
                &mut out,
                "block_state",
                tag::encode_block_state(BlockState(blocks::TNT)),
            );
            if let crate::entity::KindState::Tnt {
                owner_uuid: Some(uuid),
                ..
            } = &state.kind
            {
                put(&mut out, "owner", uuid_tag(uuid));
            }
        }
        crate::entity::KindPublic::Mob(_)
        | crate::entity::KindPublic::LightningBolt(_)
        | crate::entity::KindPublic::FishingHook(_) => {}
        crate::entity::KindPublic::Decor(data) => decor::write(data, &mut out)?,
        crate::entity::KindPublic::Cushion(cushion) => decor::write_cushion(cushion, &mut out),
        crate::entity::KindPublic::LeashKnot { pos, .. } => {
            // `BlockAttachedEntity.addAdditionalSaveData`：`block_pos` 键。
            put(
                &mut out,
                "block_pos",
                Tag::IntArray(vec![pos.x, pos.y, pos.z]),
            );
        }
        crate::entity::KindPublic::Painting(painting) => {
            if let Some(name) = &painting.custom_name {
                put(&mut out, "CustomName", name.clone());
            }
            // 官方 `Painting.addAdditionalSaveData` 顺序：`facing`（2D）、`block_pos`、`variant`。
            put(
                &mut out,
                "facing",
                Tag::Byte(painting.direction.data_2d() as i8),
            );
            put(
                &mut out,
                "block_pos",
                Tag::IntArray(vec![painting.pos.x, painting.pos.y, painting.pos.z]),
            );
            let variant_name = mc_bamboo_data::painting::name(painting.variant)
                .unwrap_or("minecraft:alban".into());
            put(&mut out, "variant", Tag::String(variant_name.into_owned()));
        }
        crate::entity::KindPublic::ItemFrame(frame) => {
            if let Some(name) = &frame.custom_name {
                put(&mut out, "CustomName", name.clone());
            }
            // 官方 `ItemFrame.addAdditionalSaveData` 顺序：`block_pos`、`Item`（非空才写）、
            // `ItemRotation`、`ItemDropChance`、`Facing`（3D）、`Invisible`、`Fixed`。
            put(
                &mut out,
                "block_pos",
                Tag::IntArray(vec![frame.pos.x, frame.pos.y, frame.pos.z]),
            );
            if !frame.item.is_empty() {
                put(
                    &mut out,
                    "Item",
                    slots::encode_item(&frame.item)
                        .map_err(|error| Error::new(error.to_string()))?,
                );
            }
            put(&mut out, "ItemRotation", Tag::Byte(frame.rotation as i8));
            put(&mut out, "ItemDropChance", Tag::Float(frame.drop_chance));
            put(&mut out, "Facing", Tag::Byte(frame.direction.id() as i8));
            put(&mut out, "Invisible", Tag::Byte(i8::from(frame.invisible)));
            put(&mut out, "Fixed", Tag::Byte(i8::from(frame.fixed)));
        }
        crate::entity::KindPublic::Arrow(_) => {
            let crate::entity::KindState::Arrow(saved) = &state.kind else {
                return Err(Error::new("mismatched arrow entity halves"));
            };
            arrow::write(saved, &mut out)?;
        }
        crate::entity::KindPublic::LlamaSpit(_) => {
            let crate::entity::KindState::LlamaSpit(saved) = &state.kind else {
                return Err(Error::new("mismatched llama spit entity halves"));
            };
            spit::write(saved, &mut out);
        }
        crate::entity::KindPublic::ShulkerBullet(_) => {
            let crate::entity::KindState::ShulkerBullet(saved) = &state.kind else {
                return Err(Error::new("mismatched shulker bullet entity halves"));
            };
            shulker_bullet::write(saved, &mut out);
        }
        crate::entity::KindPublic::Egg(_) => {
            let crate::entity::KindState::Egg(saved) = &state.kind else {
                return Err(Error::new("mismatched egg entity halves"));
            };
            egg::write(saved, &mut out)?;
        }
        crate::entity::KindPublic::SplashPotion(_) => {
            let crate::entity::KindState::SplashPotion(saved) = &state.kind else {
                return Err(Error::new("mismatched splash potion entity halves"));
            };
            splash_potion::write(saved, &mut out)?;
        }
        crate::entity::KindPublic::AreaEffectCloud(_) => {
            let crate::entity::KindState::AreaEffectCloud(saved) = &state.kind else {
                return Err(Error::new("mismatched area effect cloud entity halves"));
            };
            area_effect_cloud::write(saved, state.tick_count, &mut out)?;
        }
        crate::entity::KindPublic::LargeFireball(_) => {
            let crate::entity::KindState::LargeFireball(saved) = &state.kind else {
                return Err(Error::new("mismatched large fireball entity halves"));
            };
            // 小火球的那几个键，再加 `LargeFireball` 的 `ExplosionPower`（字节）。
            // The small fireball's keys plus `LargeFireball`'s `ExplosionPower` (a byte).
            write_fireball(&saved.core, &mut out)?;
            put(
                &mut out,
                "ExplosionPower",
                Tag::Byte(saved.explosion_power as i8),
            );
        }
        crate::entity::KindPublic::SmallFireball(_) => {
            let crate::entity::KindState::SmallFireball(saved) = &state.kind else {
                return Err(Error::new("mismatched small fireball entity halves"));
            };
            write_fireball(saved, &mut out)?;
        }
        crate::entity::KindPublic::EvokerFangs => {
            let crate::entity::KindState::EvokerFangs(saved) = &state.kind else {
                return Err(Error::new("mismatched evoker fangs entity halves"));
            };
            put(&mut out, "Warmup", Tag::Int(saved.warmup_delay_ticks));
            if let Some(uuid) = saved.owner_uuid {
                put(&mut out, "Owner", uuid_tag(&uuid));
            }
        }
        crate::entity::KindPublic::OminousItemSpawner(stack) => {
            let crate::entity::KindState::OminousItemSpawner(saved) = &state.kind else {
                return Err(Error::new("mismatched ominous item spawner entity halves"));
            };
            // 官方 `addAdditionalSaveData` 的顺序：`item`（非空才写）、`spawn_item_after_ticks`。
            if !stack.is_empty() {
                put(
                    &mut out,
                    "item",
                    slots::encode_item(stack).map_err(|error| Error::new(error.to_string()))?,
                );
            }
            put(
                &mut out,
                "spawn_item_after_ticks",
                Tag::Long(saved.spawn_item_after_ticks),
            );
        }
        crate::entity::KindPublic::EndCrystal(crystal) => {
            // `EndCrystal.addAdditionalSaveData`：`storeNullable("beam_target", BlockPos.CODEC)`
            // （整数数组，有才写），再 `ShowBottom`。
            // `EndCrystal.addAdditionalSaveData`: the nullable `beam_target`, then
            // `ShowBottom`.
            if let Some(target) = crystal.beam_target {
                put(
                    &mut out,
                    "beam_target",
                    Tag::IntArray(vec![target.x, target.y, target.z]),
                );
            }
            put(
                &mut out,
                "ShowBottom",
                Tag::Byte(i8::from(crystal.show_bottom)),
            );
        }
        crate::entity::KindPublic::EyeOfEnder(eye) => {
            // `EyeOfEnder.addAdditionalSaveData`：只写 `Item`（`ItemStack.CODEC`）。
            put(
                &mut out,
                "Item",
                slots::encode_item(&eye.item).map_err(|error| Error::new(error.to_string()))?,
            );
        }
        crate::entity::KindPublic::WindCharge(_) => {
            let crate::entity::KindState::WindCharge(saved) = &state.kind else {
                return Err(Error::new("mismatched wind charge entity halves"));
            };
            put(
                &mut out,
                "acceleration_power",
                Tag::Double(saved.acceleration_power),
            );
            if let Some(uuid) = saved.owner_uuid {
                put(&mut out, "Owner", uuid_tag(&uuid));
            }
            if saved.left_owner {
                put(&mut out, "LeftOwner", Tag::Byte(1));
            }
            put(
                &mut out,
                "HasBeenShot",
                Tag::Byte(i8::from(saved.has_been_shot)),
            );
        }
        crate::entity::KindPublic::DragonFireball(_) => {
            let crate::entity::KindState::DragonFireball(saved) = &state.kind else {
                return Err(Error::new("mismatched dragon fireball entity halves"));
            };
            // `AbstractHurtingProjectile.addAdditionalSaveData`：`acceleration_power`，然后
            // `Projectile` 的 `Owner` / `LeftOwner` / `HasBeenShot`。
            // `AbstractHurtingProjectile.addAdditionalSaveData`, then `Projectile`'s keys.
            put(
                &mut out,
                "acceleration_power",
                Tag::Double(saved.acceleration_power),
            );
            if let Some(uuid) = saved.owner_uuid {
                put(&mut out, "Owner", uuid_tag(&uuid));
            }
            if saved.left_owner {
                put(&mut out, "LeftOwner", Tag::Byte(1));
            }
            put(
                &mut out,
                "HasBeenShot",
                Tag::Byte(i8::from(saved.has_been_shot)),
            );
        }
        crate::entity::KindPublic::WitherSkull(skull) => {
            let crate::entity::KindState::WitherSkull(saved) = &state.kind else {
                return Err(Error::new("mismatched wither skull entity halves"));
            };
            // `WitherSkull.addAdditionalSaveData`：`dangerous`，然后父类的
            // `acceleration_power` / `Owner` / `LeftOwner` / `HasBeenShot`。
            // `WitherSkull.addAdditionalSaveData`: `dangerous`, then the parent's
            // `acceleration_power` / `Owner` / `LeftOwner` / `HasBeenShot`.
            put(&mut out, "dangerous", Tag::Byte(i8::from(skull.dangerous)));
            put(
                &mut out,
                "acceleration_power",
                Tag::Double(saved.acceleration_power),
            );
            if let Some(uuid) = saved.owner_uuid {
                put(&mut out, "Owner", uuid_tag(&uuid));
            }
            if saved.left_owner {
                put(&mut out, "LeftOwner", Tag::Byte(1));
            }
            put(
                &mut out,
                "HasBeenShot",
                Tag::Byte(i8::from(saved.has_been_shot)),
            );
        }
        crate::entity::KindPublic::Boat(_) => {
            let crate::entity::KindState::Boat(saved) = &state.kind else {
                return Err(Error::new("mismatched boat entity halves"));
            };
            write_boat_additional(saved, &mut out)?;
        }
        crate::entity::KindPublic::FireworkRocket(_) => {
            let crate::entity::KindState::FireworkRocket(saved) = &state.kind else {
                return Err(Error::new("mismatched firework rocket entity halves"));
            };
            // 先写 `Projectile.addAdditionalSaveData`（Owner、LeftOwner、HasBeenShot），
            // 再写 `FireworkRocketEntity.addAdditionalSaveData`（Life、LifeTime、FireworksItem、ShotAtAngle）。
            if let Some(uuid) = saved.owner_uuid {
                put(&mut out, "Owner", uuid_tag(&uuid));
            }
            if saved.left_owner {
                put(&mut out, "LeftOwner", Tag::Byte(1));
            }
            put(
                &mut out,
                "HasBeenShot",
                Tag::Byte(i8::from(saved.has_been_shot)),
            );
            put(&mut out, "Life", Tag::Int(saved.life));
            put(&mut out, "LifeTime", Tag::Int(saved.lifetime));
            let default_item = ItemStack::new(mc_bamboo_data::items::FIREWORK_ROCKET, 1);
            let item = if saved.item.is_empty() {
                &default_item
            } else {
                &saved.item
            };
            put(
                &mut out,
                "FireworksItem",
                slots::encode_item(item).map_err(|error| Error::new(error.to_string()))?,
            );
            put(
                &mut out,
                "ShotAtAngle",
                Tag::Byte(i8::from(saved.shot_at_angle)),
            );
        }
        crate::entity::KindPublic::ExperienceOrb { value } => {
            let crate::entity::KindState::ExperienceOrb(saved) = &state.kind else {
                return Err(Error::new("mismatched experience orb entity halves"));
            };
            // 官方 `ExperienceOrb.addAdditionalSaveData` 的顺序：Health、Age、Value、Count。
            // Vanilla writes Health, Age, Value and Count in this order.
            put(&mut out, "Health", Tag::Short(clamp_short(saved.health)));
            put(&mut out, "Age", Tag::Short(clamp_short(saved.age)));
            put(&mut out, "Value", Tag::Short(clamp_short(*value)));
            put(&mut out, "Count", Tag::Int(saved.count));
        }
        crate::entity::KindPublic::Item {
            stack,
            pickup_delay,
            age,
            health,
            target,
            ..
        } => {
            put(&mut out, "Health", Tag::Short(clamp_short(*health)));
            put(&mut out, "Age", Tag::Short(clamp_short(*age)));
            put(
                &mut out,
                "PickupDelay",
                Tag::Short(clamp_short(*pickup_delay)),
            );
            // `addAdditionalSaveData`：`Thrower`（`EntityReference.store`）写在 `Owner` 前面。
            // `addAdditionalSaveData` stores `Thrower` before `Owner`.
            if let crate::entity::KindState::Item(saved) = &state.kind
                && let Some(uuid) = saved.thrower
            {
                put(&mut out, "Thrower", uuid_tag(&uuid));
            }
            if let Some(uuid) = target {
                put(&mut out, "Owner", uuid_tag(uuid));
            }
            if !stack.is_empty() {
                put(
                    &mut out,
                    "Item",
                    slots::encode_item(stack).map_err(|error| Error::new(error.to_string()))?,
                );
            }
        }
        crate::entity::KindPublic::Minecart(_) => {
            let crate::entity::KindState::Minecart(saved) = &state.kind else {
                return Err(Error::new("mismatched minecart entity halves"));
            };
            write_minecart_additional(saved, state.first_tick, &mut out)?;
        }
    }
    Ok(Tag::Compound(out))
}

/// `Passengers` 嵌套的最大深度。官方读档也递归，但盘上的坏数据不能把栈打穿。
///
/// Maximum nesting depth of `Passengers`. Vanilla recurses too, but corrupt
/// disk data must not overflow the stack.
const MAX_TREE_DEPTH: usize = 64;

/// 官方 `Entity.save`：写根实体和它的整棵乘客树。乘客不单独成行，而是按
/// `saveWithoutId` 末尾的 `Passengers` 嵌在载具里；乘客自己的 `Pos` 用载具的 x/z
/// 加自己的 y。`lookup` 按 uid 取同一份存档里的行，取不到或关系对不上就跳过
/// （和官方遍历真实对象列表等价，只是坏数据不 panic）。
///
/// Vanilla `Entity.save`: write the root and its whole passenger tree. Passengers
/// are not separate rows; they nest under the vehicle as `Passengers`, with their
/// `Pos` taken from the vehicle's x/z and their own y.
pub fn write_entity_tree(
    row: &EntityRow,
    lookup: &dyn Fn(EntityUid) -> Option<EntityRow>,
) -> Result<Tag> {
    write_entity_tree_with_data(row, lookup, &EntityPersistentData::new())
}

/// 写实体树，每个成员从同一份快照查自己的持久数据。
/// Write the riding tree with each member's own persistent compound.
pub fn write_entity_tree_with_data(
    row: &EntityRow,
    lookup: &dyn Fn(EntityUid) -> Option<EntityRow>,
    data: &EntityPersistentData,
) -> Result<Tag> {
    let mut seen = std::collections::BTreeSet::new();
    seen.insert(row.public.uid);
    write_tree(row, lookup, data, &mut seen, 0)
}

fn write_tree(
    row: &EntityRow,
    lookup: &dyn Fn(EntityUid) -> Option<EntityRow>,
    data: &EntityPersistentData,
    seen: &mut std::collections::BTreeSet<EntityUid>,
    depth: usize,
) -> Result<Tag> {
    let mut tag = write_entity(row)?;
    if let Some(values) = data.get(&row.public.uid)
        && let Tag::Compound(entries) = &mut tag
    {
        put(entries, "BukkitValues", Tag::Compound(values.clone()));
    }
    let passengers = &row.public.passengers[..];
    if passengers.is_empty() {
        return Ok(tag);
    }
    if depth >= MAX_TREE_DEPTH {
        return Ok(tag);
    }
    let mut list = Vec::new();
    for &uid in passengers {
        if uid < crate::entity::FIRST_ENTITY_ID || !seen.insert(uid) {
            continue;
        }
        let Some(child) = lookup(uid) else {
            continue;
        };
        // 双向关系对不上时不信名单：坏数据里两边可能各说各话。
        if child.public.vehicle != Some(row.public.uid) {
            continue;
        }
        let mut child_tag = write_tree(&child, lookup, data, seen, depth + 1)?;
        set_pos_xz(&mut child_tag, row.public.position.x, row.public.position.z);
        list.push(child_tag);
    }
    if !list.is_empty()
        && let Tag::Compound(entries) = &mut tag
    {
        put(entries, "Passengers", Tag::List(list));
    }
    Ok(tag)
}

/// 把乘客的 `Pos` 改成载具的 x/z 加自己的 y（官方 `saveWithoutId` 的乘客分支）。
///
/// Rewrite a passenger's `Pos` to the vehicle's x/z plus its own y.
fn set_pos_xz(tag: &mut Tag, x: f64, z: f64) {
    let Tag::Compound(entries) = tag else {
        return;
    };
    for (key, value) in entries.iter_mut() {
        if key != "Pos" {
            continue;
        }
        if let Tag::List(values) = value
            && values.len() == 3
        {
            values[0] = Tag::Double(x);
            values[2] = Tag::Double(z);
        }
    }
}

/// 官方 `EntityType.loadEntityRecursive` 的 Bamboo 版：读根实体和嵌套的 `Passengers`。
/// 返回的行按深度优先排列，第一个是根；`next_uid` 从当前值起依次取号并向前推进。
/// 不认识的根 `id` 返回 [`Ok(None)`]，由调用方整条原样保留。
///
/// Vanilla `EntityType.loadEntityRecursive` in Bamboo: read the root and its nested
/// `Passengers`. Rows come depth-first with the root first; `next_uid` hands out
/// ids in turn and advances. An unknown root `id` returns [`Ok(None)`).
pub fn read_entity_tree(tag: &Tag, next_uid: &mut EntityUid) -> Result<Option<Vec<EntityRow>>> {
    read_tree(tag, next_uid, 0, None)
}

/// 读实体树，为接纳的成员按占位号收集复合标签。坏树的附加数据整体丢弃。
/// Collect compounds by placeholder ID for accepted members of a successfully decoded tree.
pub fn read_entity_tree_with_data(
    tag: &Tag,
    next: &mut EntityUid,
    data: &mut EntityPersistentData,
) -> Result<Option<Vec<EntityRow>>> {
    let mut tree_data = EntityPersistentData::new();
    let rows = read_tree(tag, next, 0, Some(&mut tree_data))?;
    data.extend(tree_data);
    Ok(rows)
}

fn read_tree(
    tag: &Tag,
    next: &mut EntityUid,
    depth: usize,
    mut data: Option<&mut EntityPersistentData>,
) -> Result<Option<Vec<EntityRow>>> {
    let uid = *next;
    *next = uid
        .checked_add(1)
        .ok_or_else(|| Error::new("entity ids exhausted"))?;
    let Some(row) = read_entity(tag, uid)? else {
        return Ok(None);
    };
    if let Some(table) = &mut data
        && let Some(Tag::Compound(values)) = tag::field(tag, "BukkitValues")
    {
        table.insert(uid, values.clone());
    }
    let mut entity = row.into_entity();
    entity.id = uid;
    let mut out = Vec::new();
    if depth < MAX_TREE_DEPTH
        && let Some(Tag::List(children)) = tag::field(tag, "Passengers")
    {
        for child_tag in children {
            let accepts = crate::entity::riding::accepts_passengers(entity.kind.entity_type());
            let child_data = if accepts { data.as_deref_mut() } else { None };
            let Some(mut sub) = read_tree(child_tag, next, depth + 1, child_data)? else {
                continue;
            };
            if !accepts {
                continue;
            }
            let child_id = sub[0].public.uid;
            // `loadPassengersRecursive` 是 `startRiding(vehicle, true, false)`：
            // 两边的关系直接建立，不看冷却和乘客数。
            sub[0].public.vehicle = Some(uid);
            sub[0].public.boarding_cooldown = 0;
            crate::entity::riding::add_passenger(&mut entity.passengers, child_id, false);
            out.extend(sub);
        }
    }
    out.insert(0, entity.split());
    Ok(Some(out))
}

/// 官方生成期加进 `WorldGenRegion` 的实体不直接进世界：`ProtoChunk.addEntity` 当场
/// `save` 成 NBT，区块升到 FULL 时 `ChunkStatusTasks.postLoadProtoChunk` 再按
/// `EntitySpawnReason.LOAD` 读回。所以生成期刷出的生物进世界前都读过一次档：
/// `Health` 夹到最大生命（马科构造时是 53，`finalizeSpawn` 才随机出上限），
/// 没主人的可驯服生物走 `setTame(false, true)`（狼因此建出 `max_health` 实例），等等。
///
/// 对一批刚生成的行（含骑手）做同一趟存读。占位号仍落在这批原有的号段里。
/// 这些生物没有文字、仇恨目标或旧式主人，不需要读档后的借世界步骤。
/// 存或读失败时原样返回（Bamboo 自己建的生物不会失败）。
///
/// Vanilla never adds a generation-time entity to the level directly:
/// `ProtoChunk.addEntity` saves it to NBT and `postLoadProtoChunk` loads it back with
/// `EntitySpawnReason.LOAD` on promotion to FULL. Generation spawns have therefore
/// been through one load: `Health` is clamped to the maximum (an equine is built with
/// 53 and only draws its maximum in `finalizeSpawn`), an ownerless tamable runs
/// `setTame(false, true)` (creating the wolf's `max_health` instance), and so on.
///
/// Runs that save and load over freshly generated rows, riders included. Placeholder
/// ids stay inside the range the rows already used. These mobs carry no text, anger
/// target or legacy owner, so no post-load world step is pending. Rows come back
/// unchanged should saving or loading fail (it does not for mobs Bamboo built).
pub fn reload_generated_rows(rows: Vec<EntityRow>) -> Vec<EntityRow> {
    let Some(mut next) = rows.iter().map(|row| row.public.uid).min() else {
        return rows;
    };
    let lookup = |uid: EntityUid| rows.iter().find(|row| row.public.uid == uid).cloned();
    let mut out = Vec::with_capacity(rows.len());
    for root in rows.iter().filter(|row| row.public.vehicle.is_none()) {
        let tree =
            write_entity_tree(root, &lookup).and_then(|tag| read_entity_tree(&tag, &mut next));
        match tree {
            Ok(Some(tree)) => out.extend(tree),
            _ => return rows,
        }
    }
    if out.len() == rows.len() { out } else { rows }
}

/// 命令在构造器之后回读数据，再用命令坐标定位。
/// Load command data after constructor initialization and snap to the command position.
pub(crate) fn prepare_nonmob(
    world: &mut crate::World,
    tag: &Tag,
    pos: Vec3,
) -> Result<Option<Entity>> {
    let Some(row) = read_entity(tag, 0)? else {
        return Ok(None);
    };
    let loaded = row.into_entity();
    if ![loaded.position.x, loaded.position.y, loaded.position.z]
        .iter()
        .all(|v| v.is_finite())
        || !tag::vec2(tag, "Rotation", [0.; 2])
            .iter()
            .all(|r| r.is_finite())
    {
        return Err(Error::new("invalid entity position or rotation"));
    }
    let yaw = loaded.y_rot;
    let delta = loaded.delta;
    let mut entity = world.prepare_entity(loaded);
    entity.y_rot = yaw;
    let clip = |v: f64| if v.abs() > 10.0 { 0.0 } else { v };
    entity.delta = Vec3::new(clip(delta.x), clip(delta.y), clip(delta.z));
    entity.position = pos;
    let cell = BlockPos::containing(pos);
    match &mut entity.kind {
        EntityKind::Item(item) if item.stack.is_empty() => entity.discard(),
        EntityKind::Painting(p) => {
            p.pos = cell;
            crate::entity::hanging::recalculate_painting(&mut entity);
        }
        EntityKind::ItemFrame(p) => {
            p.pos = cell;
            crate::entity::hanging::recalculate_item_frame(&mut entity);
        }
        EntityKind::LeashKnot(p) => {
            p.pos = cell;
            entity.position = crate::entity::leash_knot::knot_position(cell);
        }
        EntityKind::Cushion(p) => {
            p.pos = cell;
        }
        _ => {}
    }
    entity.old_position = entity.position;
    Ok(Some(entity))
}

/// Entity.load 解码 Pos，并按水平与垂直世界坐标的上限截断。
///
/// Decode the saved position with the horizontal and vertical limits used by Entity.load.
pub fn saved_position(tag: &Tag) -> Option<Vec3> {
    let coords = tag::field(tag, "Pos")?;
    let [x, y, z] = match coords {
        Tag::List(values) => {
            let [x, y, z] = values.as_slice() else {
                return None;
            };
            let number = tag::java_f64;
            [number(x).ok()?, number(y).ok()?, number(z).ok()?]
        }
        Tag::ByteArray(values) => <[_; 3]>::try_from(values.as_slice()).ok()?.map(f64::from),
        Tag::IntArray(values) => <[_; 3]>::try_from(values.as_slice()).ok()?.map(f64::from),
        Tag::LongArray(values) => <[_; 3]>::try_from(values.as_slice())
            .ok()?
            .map(|n| n as f64),
        _ => return None,
    };
    Some(Vec3::new(
        x.clamp(-3.000_051_2e7, 3.000_051_2e7),
        y.clamp(-2.0e7, 2.0e7),
        z.clamp(-3.000_051_2e7, 3.000_051_2e7),
    ))
}

/// 官方 `EntityType.loadEntityRecursive` 的单实体版本（不含 `Passengers`）。
///
/// 不认识的 `id` 返回 [`Ok(None)`]，由调用方整条原样保留。`uid` 只是占位：放进岛的
/// 实体表时重新取号，随机源也在那时从岛的种子源取种子
/// （[`crate::entity::ChunkEntities::from_parts`]）。持久 UUID 沿实体行保留。
pub fn read_entity(tag: &Tag, uid: i32) -> Result<Option<EntityRow>> {
    let id = match tag::string_or(tag, "id") {
        Some(value) => value,
        None => return Ok(None),
    };
    let position = if id == "minecraft:text_display" {
        let Vec3 { x, y, z } = saved_position(tag).unwrap_or_default();
        [x, y, z]
    } else {
        vec3_value(tag, "Pos", [0.0; 3])
    };
    let delta = vec3_value(tag, "Motion", [0.0; 3]);
    let rotation = tag::vec2(tag, "Rotation", [0.0; 2]);
    if let Some(row) = crate::entity::mob::nbt::read_mob(tag, id, uid)? {
        return Ok(Some(row));
    }
    // 船按注册表实体类型 ID 认：`id` 名映射成注册表 ID 后判断是不是船。
    let boat_type =
        kinds::by_name(id).filter(|&kind| crate::entity::boat::is_boat_entity_type(kind));
    let mut tag_capacity = mc_bamboo_protocol::components::java_hash::TagCapacity::default();
    let mut entity = Entity {
        id: uid,
        uuid: [0; 16],
        passengers: Default::default(),
        uuid_assigned: false,
        uuid_reserved: false,
        base_name: None,
        // `split` 不读尺寸，拼回来时按 `kind` 重算。
        dimensions: (0.0, 0.0),
        box_override: None,
        kind: match id {
            "minecraft:arrow" => EntityKind::Arrow(Box::new(arrow::read(
                tag,
                rotation[1],
                crate::entity::arrow::ArrowVariant::Normal,
            ))),
            "minecraft:spectral_arrow" => EntityKind::Arrow(Box::new(arrow::read(
                tag,
                rotation[1],
                crate::entity::arrow::ArrowVariant::Spectral { duration: 200 },
            ))),
            "minecraft:trident" => EntityKind::Arrow(Box::new(arrow::read(
                tag,
                rotation[1],
                crate::entity::arrow::ArrowVariant::Trident,
            ))),
            "minecraft:llama_spit" => EntityKind::LlamaSpit(Box::new(spit::read(tag, rotation[1]))),
            "minecraft:shulker_bullet" => {
                let mut bullet = shulker_bullet::read(tag, rotation[1]);
                bullet.invulnerable = tag::bool_or(tag, "Invulnerable", false);
                bullet.silent = tag::bool_or(tag, "Silent", false);
                EntityKind::ShulkerBullet(Box::new(bullet))
            }
            "minecraft:evoker_fangs" => EntityKind::EvokerFangs(Box::new(
                super::super::entity::evoker_fangs::EvokerFangs::new(
                    tag::int_or(tag, "Warmup", 0),
                    None,
                    match tag::field(tag, "Owner") {
                        Some(Tag::IntArray(values)) if values.len() == 4 => {
                            Some(uuid_bytes(values))
                        }
                        _ => None,
                    },
                ),
            )),
            "minecraft:egg" => EntityKind::Egg(Box::new(egg::read(
                tag,
                rotation[1],
                crate::entity::thrown_egg::ThrowableKind::Egg,
            ))),
            "minecraft:snowball" => EntityKind::Egg(Box::new(egg::read(
                tag,
                rotation[1],
                crate::entity::thrown_egg::ThrowableKind::Snowball,
            ))),
            "minecraft:ender_pearl" => EntityKind::Egg(Box::new(egg::read(
                tag,
                rotation[1],
                crate::entity::thrown_egg::ThrowableKind::EnderPearl,
            ))),
            "minecraft:experience_bottle" => EntityKind::Egg(Box::new(egg::read(
                tag,
                rotation[1],
                crate::entity::thrown_egg::ThrowableKind::ExperienceBottle,
            ))),
            "minecraft:splash_potion" => EntityKind::SplashPotion(Box::new(splash_potion::read(
                tag,
                rotation[1],
                crate::entity::splash_potion::PotionVariant::Splash,
            ))),
            "minecraft:lingering_potion" => {
                EntityKind::SplashPotion(Box::new(splash_potion::read(
                    tag,
                    rotation[1],
                    crate::entity::splash_potion::PotionVariant::Lingering,
                )))
            }
            "minecraft:area_effect_cloud" => {
                EntityKind::AreaEffectCloud(Box::new(area_effect_cloud::read(tag)))
            }
            "minecraft:small_fireball" => {
                EntityKind::SmallFireball(Box::new(read_fireball(tag, rotation[1])))
            }
            "minecraft:fireball" => {
                // `LargeFireball.readAdditionalSaveData`：`getByteOr("ExplosionPower", 1)`。
                // `LargeFireball.readAdditionalSaveData`: `getByteOr("ExplosionPower", 1)`.
                let explosion_power = match tag::field(tag, "ExplosionPower") {
                    Some(Tag::Byte(value)) => i32::from(*value),
                    _ => crate::entity::large_fireball::DEFAULT_EXPLOSION_POWER,
                };
                EntityKind::LargeFireball(Box::new(crate::entity::large_fireball::LargeFireball {
                    core: read_fireball(tag, rotation[1]),
                    explosion_power,
                }))
            }
            "minecraft:dragon_fireball" => EntityKind::DragonFireball(Box::new(
                crate::entity::dragon_fireball::DragonFireball {
                    owner_uuid: arrow::uuid_from(tag, "Owner"),
                    pitch: rotation[1],
                    left_owner: tag::bool_or(tag, "LeftOwner", false),
                    has_been_shot: tag::bool_or(tag, "HasBeenShot", false),
                    acceleration_power: tag::double_or(tag, "acceleration_power", 0.1),
                    ..Default::default()
                },
            )),
            "minecraft:wither_skull" => {
                EntityKind::WitherSkull(Box::new(crate::entity::wither_skull::WitherSkull {
                    owner_uuid: arrow::uuid_from(tag, "Owner"),
                    pitch: rotation[1],
                    left_owner: tag::bool_or(tag, "LeftOwner", false),
                    has_been_shot: tag::bool_or(tag, "HasBeenShot", false),
                    dangerous: tag::bool_or(tag, "dangerous", false),
                    acceleration_power: tag::double_or(tag, "acceleration_power", 0.1),
                    ..Default::default()
                }))
            }
            "minecraft:falling_block" => {
                let block = match tag::field(tag, "BlockState") {
                    Some(value) => tag::decode_block_state(value)?,
                    None => BlockState(blocks::SAND),
                };
                let mut falling = FallingBlock::new(
                    block,
                    BlockPos::new(
                        position[0].floor() as i32,
                        position[1].floor() as i32,
                        position[2].floor() as i32,
                    ),
                );
                falling.time = tag::int_or(tag, "Time", 0);
                falling.drop_item = tag::bool_or(tag, "DropItem", true);
                // `getBooleanOr("HurtEntities", blockState.is(BlockTags.ANVIL))`：铁砧缺省会砸实体。
                // `getBooleanOr("HurtEntities", blockState.is(BlockTags.ANVIL))`: anvils hurt by default.
                falling.hurt_entities = tag::bool_or(
                    tag,
                    "HurtEntities",
                    block.is_tagged(mc_bamboo_data::tags::block_tags::ANVIL),
                );
                falling.fall_damage_per_distance = tag::float_or(tag, "FallHurtAmount", 0.0);
                falling.fall_damage_max = tag::int_or(tag, "FallHurtMax", 40);
                falling.cancel_drop = tag::bool_or(tag, "CancelDrop", false);
                // `CompoundTag.CODEC`：不是复合标签就读不到，当作没有。
                // `CompoundTag.CODEC`: anything but a compound reads as absent.
                falling.block_data = match tag::field(tag, "TileEntityData") {
                    Some(data @ Tag::Compound(_)) => Some(Box::new(data.clone())),
                    _ => None,
                };
                falling.invulnerable = tag::bool_or(tag, "Invulnerable", false);
                EntityKind::FallingBlock(falling)
            }
            "minecraft:tnt" => EntityKind::Tnt(PrimedTnt {
                used_portal: false,
                fuse: i32::from(tag::short_or(tag, "fuse", 80)),
                owner: None,
                owner_uuid: arrow::uuid_from(tag, "owner"),
                invulnerable: tag::bool_or(tag, "Invulnerable", false),
            }),
            "minecraft:item" => {
                let stack = match tag::field(tag, "Item") {
                    Some(value) => slots::decode_item(value).unwrap_or_else(|_| ItemStack::empty()),
                    None => ItemStack::empty(),
                };
                EntityKind::Item(GroundItem {
                    stack,
                    age: i32::from(tag::short_or(tag, "Age", 0)),
                    pickup_delay: i32::from(tag::short_or(tag, "PickupDelay", 0)),
                    health: i32::from(tag::short_or(tag, "Health", 5)),
                    bob_offs: 0.0,
                    roll_velocity: false,
                    target: match tag::field(tag, "Owner") {
                        Some(Tag::IntArray(values)) if values.len() == 4 => {
                            Some(uuid_bytes(values))
                        }
                        _ => None,
                    },
                    thrower: arrow::uuid_from(tag, "Thrower"),
                    item_destroy_pending: false,
                    invulnerable: tag::bool_or(tag, "Invulnerable", false),
                    invulnerable_time: tag::int_or(tag, "invulnerable_time", 0),
                    silent: tag::bool_or(tag, "Silent", false),
                })
            }
            "minecraft:lightning_bolt" => EntityKind::LightningBolt(Box::default()),
            "minecraft:wind_charge" | "minecraft:breeze_wind_charge" => {
                let variant = if id == "minecraft:breeze_wind_charge" {
                    crate::entity::wind_charge::WindChargeVariant::Breeze
                } else {
                    crate::entity::wind_charge::WindChargeVariant::Player
                };
                EntityKind::WindCharge(Box::new(crate::entity::wind_charge::WindCharge {
                    acceleration_power: tag::double_or(tag, "acceleration_power", 0.1),
                    variant,
                    owner_uuid: arrow::uuid_from(tag, "Owner"),
                    pitch: rotation[1],
                    left_owner: tag::bool_or(tag, "LeftOwner", false),
                    has_been_shot: tag::bool_or(tag, "HasBeenShot", false),
                    invulnerable: tag::bool_or(tag, "Invulnerable", false),
                    ..crate::entity::wind_charge::WindCharge::new(variant)
                }))
            }
            "minecraft:ominous_item_spawner" => {
                let item = tag::field(tag, "item")
                    .and_then(|value| slots::decode_item(value).ok())
                    .unwrap_or_else(ItemStack::empty);
                EntityKind::OminousItemSpawner(Box::new(
                    crate::entity::ominous_item_spawner::OminousItemSpawner {
                        item,
                        invulnerable: tag::bool_or(tag, "Invulnerable", false),
                        spawn_item_after_ticks: tag::long_or(tag, "spawn_item_after_ticks", 0),
                    },
                ))
            }
            "minecraft:eye_of_ender" => {
                let item = tag::field(tag, "Item")
                    .and_then(|value| slots::decode_item(value).ok())
                    .unwrap_or_else(crate::entity::eye_of_ender::default_item);
                let eye = crate::entity::eye_of_ender::EyeOfEnder::new(item);
                EntityKind::EyeOfEnder(Box::new(eye))
            }
            "minecraft:end_crystal" => {
                // `EndCrystal.readAdditionalSaveData`：`beam_target` 按 `BlockPos.CODEC` 读
                // （不是三个整数就当没有），`ShowBottom` 缺省真；`Invulnerable` 是公共键。
                // `EndCrystal.readAdditionalSaveData`: `beam_target` via
                // `BlockPos.CODEC`, `ShowBottom` defaulting to true; `Invulnerable`
                // is the common key.
                let words = tag::int_array(tag, "beam_target");
                let mut crystal = crate::entity::end_crystal::EndCrystal::new();
                crystal.beam_target =
                    (words.len() == 3).then(|| BlockPos::new(words[0], words[1], words[2]));
                crystal.show_bottom = tag::bool_or(tag, "ShowBottom", true);
                crystal.invulnerable = tag::bool_or(tag, "Invulnerable", false);
                EntityKind::EndCrystal(Box::new(crystal))
            }
            "minecraft:firework_rocket" => {
                let item = tag::field(tag, "FireworksItem")
                    .and_then(|value| slots::decode_item(value).ok())
                    .filter(|stack| !stack.is_empty())
                    .unwrap_or_else(|| ItemStack::new(mc_bamboo_data::items::FIREWORK_ROCKET, 1));
                EntityKind::FireworkRocket(Box::new(
                    crate::entity::firework_rocket::FireworkRocket {
                        owner: None,
                        owner_uuid: arrow::uuid_from(tag, "Owner"),
                        item,
                        attached_to_target: None,
                        shot_at_angle: tag::bool_or(tag, "ShotAtAngle", false),
                        life: tag::int_or(tag, "Life", 0),
                        lifetime: tag::int_or(tag, "LifeTime", 0),
                        left_owner: tag::bool_or(tag, "LeftOwner", false),
                        has_been_shot: tag::bool_or(tag, "HasBeenShot", false),
                        can_break: None,
                        pitch: rotation[1],
                        needs_sync: false,
                        sync_velocity: false,
                        last_deflected_by: None,
                        exploded: false,
                        steps: Default::default(),
                        silent: tag::bool_or(tag, "Silent", false),
                        invulnerable: tag::bool_or(tag, "Invulnerable", false),
                    },
                ))
            }
            "minecraft:leash_knot" => {
                let words = tag::int_array(tag, "block_pos");
                let pos = if words.len() == 3 {
                    BlockPos::new(words[0], words[1], words[2])
                } else {
                    BlockPos::new(0, 0, 0)
                };
                EntityKind::LeashKnot(LeashKnot {
                    pos,
                    invulnerable: tag::bool_or(tag, "Invulnerable", false),
                })
            }
            "minecraft:painting" => {
                let block_pos = read_attached_block_pos(tag, position);
                let facing = Direction::from_2d_data(i32::from(tag::byte_or(tag, "facing", 0)));
                let variant = tag::string_or(tag, "variant")
                    .and_then(mc_bamboo_data::painting::id_of)
                    .unwrap_or(mc_bamboo_data::painting::DEFAULT_VARIANT);
                let mut painting =
                    crate::entity::hanging::Painting::new(block_pos, facing, variant);
                painting.custom_name = tag::field(tag, "CustomName").cloned();
                painting.invulnerable = tag::bool_or(tag, "Invulnerable", false);
                EntityKind::Painting(Box::new(painting))
            }
            "minecraft:item_frame" | "minecraft:glow_item_frame" => {
                let glowing = id == "minecraft:glow_item_frame";
                let block_pos = read_attached_block_pos(tag, position);
                // 官方 `ItemFrame.readAdditionalSaveData` 缺省 `Direction.DOWN`（3D 值 0）。
                let facing = Direction::from_id(i32::from(tag::byte_or(tag, "Facing", 0)));
                let mut frame = crate::entity::hanging::ItemFrame::new(block_pos, facing, glowing);
                frame.custom_name = tag::field(tag, "CustomName").cloned();
                let mut item = match tag::field(tag, "Item") {
                    Some(value) => {
                        slots::decode_item(value).map_err(|error| Error::new(error.to_string()))?
                    }
                    None => ItemStack::empty(),
                };
                if !item.is_empty() {
                    item.count = 1;
                }
                frame.item = item;
                frame.rotation = i32::from(tag::byte_or(tag, "ItemRotation", 0))
                    .rem_euclid(crate::entity::hanging::NUM_ROTATIONS);
                frame.drop_chance = tag::float_or(tag, "ItemDropChance", 1.0);
                frame.invisible = tag::bool_or(tag, "Invisible", false);
                frame.fixed = tag::bool_or(tag, "Fixed", false);
                frame.invulnerable = tag::bool_or(tag, "Invulnerable", false);
                EntityKind::ItemFrame(Box::new(frame))
            }
            "minecraft:experience_orb" => {
                let value = i32::from(tag::short_or(tag, "Value", 0));
                let mut orb = ExperienceOrb::new(value);
                orb.silent = tag::bool_or(tag, "Silent", false);
                orb.health = i32::from(tag::short_or(tag, "Health", 5));
                orb.age = i32::from(tag::short_or(tag, "Age", 0));
                orb.count = tag::int_or(tag, "Count", 1).max(1);
                EntityKind::ExperienceOrb(orb)
            }
            "minecraft:cushion" => {
                let block_pos = read_attached_block_pos(tag, position);
                EntityKind::Cushion(Box::new(decor::read_cushion(tag, block_pos)))
            }
            "minecraft:block_display"
            | "minecraft:item_display"
            | "minecraft:text_display"
            | "minecraft:interaction"
            | "minecraft:marker" => {
                let entity_type = kinds::by_name(id).unwrap_or(kinds::MARKER);
                let Some(data) = decor::read(tag, entity_type, rotation) else {
                    return Ok(None);
                };
                EntityKind::Decor(std::sync::Arc::new(data))
            }
            _ => {
                if let Some(entity_type) = boat_type {
                    let mut boat = crate::entity::boat::Boat::new(entity_type);
                    read_boat_additional(tag, &mut boat);
                    EntityKind::Boat(Box::new(boat))
                } else if let Some(kind) = kinds::by_name(id)
                    .and_then(crate::entity::minecart::MinecartKind::from_entity_type)
                {
                    let mut cart = crate::entity::minecart::Minecart::new(kind);
                    read_minecart_additional(tag, &mut cart);
                    if rotation[1].is_finite() {
                        cart.pitch = (rotation[1] % 360.0).clamp(-90.0, 90.0);
                    }
                    EntityKind::Minecart(Box::new(cart))
                } else {
                    return Ok(None);
                }
            }
        },
        position: Vec3::new(position[0], position[1], position[2]),
        delta: Vec3::new(delta[0], delta[1], delta[2]),
        old_position: Vec3::new(position[0], position[1], position[2]),
        known_speed: Vec3::default(),
        last_known_position: Vec3::new(position[0], position[1], position[2]),
        on_ground: tag::bool_or(tag, "OnGround", false),
        horizontal_collision: false,
        vertical_collision: false,
        vertical_collision_below: false,
        fall_distance: tag::double_or(tag, "fall_distance", 0.0),
        tick_count: 0,
        last_hurt_mob: None,
        main_supporting_block: None,
        item_no_physics: false,
        piston_deltas: None,
        on_ground_no_blocks: false,
        in_water: false,
        removed: false,
        removal_reason: crate::entity::hooks::RemoveReason::Other,
        experience_consumed: false,
        stuck_speed_multiplier: Vec3::default(),
        movement_this_tick: Vec::new(),
        final_movements: Vec::new(),
        requires_precise_position: false,
        sync_position: false,
        outside_sync: crate::entity::OutsideSync::default(),
        shared_burning: false,
        ticks_frozen: 0,
        // 占位，放进实体表时换成从岛的种子源取的种子。
        // Placeholder; replaced by a seed from the island's source on insert.
        random: JavaRandom::default(),
        y_rot: rotation[0],
        first_tick: true,
        remaining_fire_ticks: i32::from(tag::short_or(tag, "Fire", 0)),
        vehicle: None,
        boarding_cooldown: 0,
        tags: tag_capacity.read(tag::field(tag, "Tags")),
        tag_capacity,
        portal_cooldown: tag::int_or(tag, "PortalCooldown", 0),
        portal_process: None,
    };
    if !matches!(entity.kind, EntityKind::Decor(_) | EntityKind::Cushion(_)) {
        entity.ticks_frozen = tag::int_or(tag, "TicksFrozen", 0);
    }
    // 读盘不是新建实体：朝向按 `Rotation` 还原，不再取构造时的随机数，
    // `bob_offs` 这类官方不存的视觉量保持构造器默认值。
    // 悬挂实体在 `readAdditionalSaveData` 里按 `facing`/`Facing` 重算位置与朝向。
    match &entity.kind {
        EntityKind::Painting(_) => {
            crate::entity::hanging::recalculate_painting(&mut entity);
            entity.old_position = entity.position;
        }
        EntityKind::ItemFrame(_) => {
            crate::entity::hanging::recalculate_item_frame(&mut entity);
            entity.old_position = entity.position;
        }
        // `HasTicked` 读进 `Entity.firstTick`，和官方 `readAdditionalSaveData` 一致。
        // `HasTicked` loads into `Entity.firstTick`, as vanilla does.
        EntityKind::Minecart(_) => {
            entity.first_tick = tag::bool_or(tag, "HasTicked", false);
        }
        // `AreaEffectCloud.readAdditionalSaveData`：`Age` 读进 `tickCount`。
        // `AreaEffectCloud.readAdditionalSaveData`: `Age` loads into `tickCount`.
        EntityKind::AreaEffectCloud(_) => {
            entity.tick_count = tag::int_or(tag, "Age", 0);
        }
        // `Entity.load` 末尾 `setRot(yRot % 360, …)`。
        // `setRot(yRot % 360, …)` at the end of `Entity.load`.
        EntityKind::Decor(_) | EntityKind::Cushion(_) => {
            entity.y_rot = decor::yaw(rotation[0]);
        }
        _ => {}
    }
    // `Entity.load` 的 `Invulnerable`：投射物各自记一份（烟花在上面构造时已经读过）。
    // `Invulnerable` from `Entity.load`: each projectile keeps its own copy (the firework read
    // it while being built above).
    let invulnerable = tag::bool_or(tag, "Invulnerable", false);
    match &mut entity.kind {
        EntityKind::ExperienceOrb(data) => data.invulnerable = invulnerable,
        EntityKind::EvokerFangs(data) => data.invulnerable = invulnerable,
        EntityKind::EyeOfEnder(data) => data.invulnerable = invulnerable,
        EntityKind::AreaEffectCloud(data) => data.invulnerable = invulnerable,
        EntityKind::Arrow(arrow) => {
            arrow.invulnerable = invulnerable;
            arrow.silent = tag::bool_or(tag, "Silent", false);
        }
        EntityKind::LlamaSpit(spit) => spit.invulnerable = invulnerable,
        EntityKind::Egg(egg) => egg.invulnerable = invulnerable,
        EntityKind::SplashPotion(potion) => potion.invulnerable = invulnerable,
        EntityKind::SmallFireball(fireball) => fireball.invulnerable = invulnerable,
        EntityKind::LargeFireball(fireball) => fireball.core.invulnerable = invulnerable,
        EntityKind::WitherSkull(skull) => skull.invulnerable = invulnerable,
        EntityKind::DragonFireball(fireball) => fireball.invulnerable = invulnerable,
        _ => {}
    }
    if let Some(data) = tag::field(tag, "can_break") {
        let target = match &mut entity.kind {
            EntityKind::Arrow(shot) => Some(&mut shot.can_break),
            EntityKind::LlamaSpit(shot) => Some(&mut shot.can_break),
            EntityKind::Egg(shot) => Some(&mut shot.can_break),
            EntityKind::SplashPotion(shot) => Some(&mut shot.can_break),
            EntityKind::SmallFireball(shot) => Some(&mut shot.can_break),
            EntityKind::LargeFireball(shot) => Some(&mut shot.core.can_break),
            EntityKind::FireworkRocket(shot) => Some(&mut shot.can_break),
            EntityKind::WindCharge(shot) => Some(&mut shot.can_break),
            EntityKind::WitherSkull(shot) => Some(&mut shot.can_break),
            EntityKind::DragonFireball(shot) => Some(&mut shot.can_break),
            EntityKind::ShulkerBullet(shot) => Some(&mut shot.can_break),
            _ => None,
        };
        if let Some(target) = target {
            *target = mc_bamboo_protocol::components::archive::components::decode_value(
                mc_bamboo_data::registries::data_component_type::CAN_BREAK,
                data,
                0,
            )
            .ok()
            .map(Box::new);
        }
    }
    if let Some(uuid) = arrow::uuid_from(tag, "UUID") {
        entity.set_uuid(uuid);
    }
    if entity.custom_name().is_none()
        && let Some(n) = tag::field(tag, "CustomName")
    {
        entity.set_custom_name(Some(n.clone()));
    }
    Ok(Some(entity.split()))
}

/// `BlockAttachedEntity.readAdditionalSaveData`：读 `block_pos`，且必须满足
/// `blockPos.closerThan(blockPosition(), 16.0)`，否则沿用 `Pos` 所在格。
fn read_attached_block_pos(tag: &Tag, position: [f64; 3]) -> BlockPos {
    let fallback = BlockPos::containing(Vec3::new(position[0], position[1], position[2]));
    let words = tag::int_array(tag, "block_pos");
    if words.len() != 3 {
        return fallback;
    }
    let parsed = BlockPos::new(words[0], words[1], words[2]);
    if parsed.corner().subtract(fallback.corner()).length_sqr() < 16.0 * 16.0 {
        parsed
    } else {
        fallback
    }
}

/// 两种火球共用的读盘：`Fireball` 的 `Item`（读不到是一个火焰弹）、`Projectile` 的三个键和
/// `acceleration_power`（缺省 0.1）。
///
/// The load both fireballs share: `Fireball`'s `Item` (a fire charge when missing),
/// `Projectile`'s three keys and `acceleration_power` (0.1 by default).
fn read_fireball(tag: &Tag, pitch: f32) -> crate::entity::small_fireball::SmallFireball {
    let item = tag::field(tag, "Item")
        .and_then(|value| slots::decode_item(value).ok())
        .unwrap_or_else(ItemStack::empty);
    let mut fireball = crate::entity::small_fireball::SmallFireball::new(&item);
    fireball.owner_uuid = arrow::uuid_from(tag, "Owner");
    fireball.pitch = pitch;
    fireball.left_owner = tag::bool_or(tag, "LeftOwner", false);
    fireball.has_been_shot = tag::bool_or(tag, "HasBeenShot", false);
    fireball.acceleration_power = tag::double_or(
        tag,
        "acceleration_power",
        crate::entity::small_fireball::DEFAULT_ACCELERATION_POWER,
    );
    fireball
}

/// 两种火球共用的键：`Projectile` 的 `Owner` / `LeftOwner` / `HasBeenShot`，
/// `AbstractHurtingProjectile` 的 `acceleration_power`，`Fireball` 的 `Item`。
///
/// The keys both fireballs share: `Projectile`'s `Owner` / `LeftOwner` / `HasBeenShot`,
/// `AbstractHurtingProjectile`'s `acceleration_power`, then `Fireball`'s `Item`.
fn write_fireball(
    saved: &crate::entity::small_fireball::SmallFireball,
    out: &mut Vec<(String, Tag)>,
) -> Result<()> {
    // `Projectile` 的 `Owner` / `LeftOwner` / `HasBeenShot`，
    // `AbstractHurtingProjectile` 的 `acceleration_power`，`Fireball` 的 `Item`。
    // `Projectile`'s `Owner` / `LeftOwner` / `HasBeenShot`, `AbstractHurtingProjectile`'s
    // `acceleration_power`, then `Fireball`'s `Item`.
    if let Some(uuid) = saved.owner_uuid {
        put(out, "Owner", uuid_tag(&uuid));
    }
    if saved.left_owner {
        put(out, "LeftOwner", Tag::Byte(1));
    }
    put(out, "HasBeenShot", Tag::Byte(i8::from(saved.has_been_shot)));
    put(
        out,
        "acceleration_power",
        Tag::Double(saved.acceleration_power),
    );
    put(
        out,
        "Item",
        slots::encode_item(&saved.item).map_err(|error| Error::new(error.to_string()))?,
    );
    Ok(())
}

fn vec3_tag(value: Vec3) -> Tag {
    Tag::List(vec![
        Tag::Double(value.x),
        Tag::Double(value.y),
        Tag::Double(value.z),
    ])
}

fn vec3_value(tag: &Tag, key: &str, default: [f64; 3]) -> [f64; 3] {
    tag::vec3(tag, key, default)
}

/// 四个大端有符号字对应一个实体 UUID。 / Encode a UUID as four big-endian signed words.
pub fn uuid_tag(bytes: &[u8; 16]) -> Tag {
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

fn uuid_bytes(words: &[i32]) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (index, word) in words.iter().take(4).enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&(*word as u32).to_be_bytes());
    }
    out
}

fn clamp_short(value: i32) -> i16 {
    value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

/// `ContainerEntity.addChestVehicleSaveData`：有战利品表只写 `LootTable` /
/// `LootTableSeed`，否则写 `Items`。运输船和容器矿车共用这一份。
///
/// `ContainerEntity.addChestVehicleSaveData`: write `LootTable` / `LootTableSeed`
/// when a table is set, otherwise `Items`. Shared by chest boats and container carts.
fn write_entity_container_items(
    out: &mut Vec<(String, Tag)>,
    items: &[ItemStack],
    loot_table: Option<&str>,
    loot_table_seed: i64,
) -> Result<()> {
    if let Some(table) = loot_table {
        put(out, "LootTable", Tag::String(table.to_owned()));
        if loot_table_seed != 0 {
            put(out, "LootTableSeed", Tag::Long(loot_table_seed));
        }
    } else {
        let listed: Vec<slots::SlottedItem> = items
            .iter()
            .enumerate()
            .filter(|(_, stack)| !stack.is_empty())
            .map(|(index, stack)| slots::SlottedItem {
                slot: index as i32,
                stack: stack.clone(),
            })
            .collect();
        put(
            out,
            "Items",
            slots::encode_list(&listed).map_err(|error| Error::new(error.to_string()))?,
        );
    }
    Ok(())
}

/// `ContainerEntity.readChestVehicleSaveData`：读回战利品表或 `Items`。
///
/// `ContainerEntity.readChestVehicleSaveData`: read back the loot table or `Items`.
fn read_entity_container_items(
    tag: &Tag,
    items: &mut [ItemStack],
    loot_table: &mut Option<String>,
    loot_table_seed: &mut i64,
) {
    *loot_table = match tag::field(tag, "LootTable") {
        Some(Tag::String(value)) => Some(value.clone()),
        _ => None,
    };
    *loot_table_seed = tag::long_or(tag, "LootTableSeed", 0);
    if loot_table.is_none() {
        let decoded = slots::decode_list(
            tag::field(tag, "Items").unwrap_or(&Tag::List(Vec::new())),
            items.len(),
        );
        for item in decoded.items {
            let index = item.slot as usize;
            if index < items.len() {
                items[index] = item.stack;
            }
        }
    }
}

fn write_vehicle_name(out: &mut Vec<(String, Tag)>, name: Option<&Tag>, visible: bool) {
    if let Some(name) = name {
        put(out, "CustomName", name.clone());
    }
    if visible {
        put(out, "CustomNameVisible", Tag::Byte(1));
    }
}

fn read_vehicle_name(raw: &Tag) -> (Option<Tag>, bool) {
    let name = tag::field(raw, "CustomName")
        .and_then(mc_bamboo_protocol::components::text::checked_component)
        .map(|name| name.tag().clone());
    (name, tag::bool_or(raw, "CustomNameVisible", false))
}

/// 官方 `AbstractMinecart.addAdditionalSaveData` 和各子类的字段：`DisplayState` /
/// `DisplayOffset` / `FlippedRotation` / `HasTicked`，TNT 的 `fuse` 与爆炸参数，
/// 动力矿车的 `PushX` / `PushZ` / `Fuel`，漏斗矿车的 `Enabled`。
///
/// Vanilla `AbstractMinecart.addAdditionalSaveData` and its subclasses: the display
/// state/offset, flipped and ticked flags, TNT fuse and explosion parameters, furnace
/// push and fuel, and the hopper's enabled flag.
fn write_minecart_additional(
    cart: &crate::entity::minecart::Minecart,
    first_tick: bool,
    out: &mut Vec<(String, Tag)>,
) -> Result<()> {
    use crate::entity::minecart::MinecartKind;
    let kind = cart.kind();
    write_vehicle_name(out, cart.custom_name.as_ref(), cart.custom_name_visible);
    // `Entity.saveWithoutId`：静音才写 `Silent`，紧跟在 `CustomNameVisible` 后面。
    // `Entity.saveWithoutId` writes `Silent` only when set, right after `CustomNameVisible`.
    if cart.silent {
        put(out, "Silent", Tag::Byte(1));
    }
    if let Some(state) = cart.custom_display_block {
        put(out, "DisplayState", tag::encode_block_state(state));
    }
    if cart.display_offset != kind.default_display_offset() {
        put(out, "DisplayOffset", Tag::Int(cart.display_offset));
    }
    put(out, "FlippedRotation", Tag::Byte(i8::from(cart.flipped)));
    put(out, "HasTicked", Tag::Byte(i8::from(first_tick)));
    if kind == MinecartKind::Tnt {
        put(out, "fuse", Tag::Int(cart.fuse));
        if cart.explosion_power != 4.0 {
            put(out, "explosion_power", Tag::Float(cart.explosion_power));
        }
        if cart.explosion_speed_factor != 1.0 {
            put(
                out,
                "explosion_speed_factor",
                Tag::Float(cart.explosion_speed_factor),
            );
        }
    }
    if kind == MinecartKind::Furnace {
        put(out, "PushX", Tag::Double(cart.push.x));
        put(out, "PushZ", Tag::Double(cart.push.z));
        put(out, "Fuel", Tag::Short(clamp_short(cart.fuel)));
    }
    if kind == MinecartKind::Hopper {
        put(out, "Enabled", Tag::Byte(i8::from(cart.enabled)));
    }
    if let Some(command) = &cart.command_block {
        command.write(out);
    }
    if let Some(spawner) = &cart.spawner {
        out.extend(spawner.additional());
    }
    if cart.is_container() {
        write_entity_container_items(
            out,
            &cart.items,
            cart.loot_table.as_deref(),
            cart.loot_table_seed,
        )?;
    }
    Ok(())
}

/// 读回矿车自己的存档字段，`HasTicked` 由调用方写进 `Entity.first_tick`。
///
/// Read back the minecart's own save fields; the caller loads `HasTicked` into
/// `Entity.first_tick`.
fn read_minecart_additional(tag: &Tag, cart: &mut crate::entity::minecart::Minecart) {
    use crate::entity::minecart::MinecartKind;
    let kind = cart.kind();
    cart.invulnerable = tag::bool_or(tag, "Invulnerable", false);
    (cart.custom_name, cart.custom_name_visible) = read_vehicle_name(tag);
    cart.silent = tag::bool_or(tag, "Silent", false);
    cart.custom_display_block =
        tag::field(tag, "DisplayState").and_then(|value| tag::decode_block_state(value).ok());
    cart.display_offset = tag::int_or(tag, "DisplayOffset", kind.default_display_offset());
    cart.flipped = tag::bool_or(tag, "FlippedRotation", false);
    if kind == MinecartKind::Tnt {
        cart.fuse = tag::int_or(tag, "fuse", -1);
        cart.explosion_power = tag::float_or(tag, "explosion_power", 4.0).clamp(0.0, 128.0);
        cart.explosion_speed_factor =
            tag::float_or(tag, "explosion_speed_factor", 1.0).clamp(0.0, 128.0);
    }
    if kind == MinecartKind::Furnace {
        let x = tag::double_or(tag, "PushX", 0.0);
        let z = tag::double_or(tag, "PushZ", 0.0);
        cart.push = Vec3::new(x, 0.0, z);
        cart.fuel = i32::from(tag::short_or(tag, "Fuel", 0));
    }
    if kind == MinecartKind::Hopper {
        cart.enabled = tag::bool_or(tag, "Enabled", true);
    }
    if kind == MinecartKind::CommandBlock {
        cart.command_block = Some(crate::entity::minecart::CommandBlock::read(tag));
    }
    if kind == MinecartKind::Spawner {
        cart.spawner = Some(Box::new(
            crate::behaviour::machines::spawner::BaseSpawner::read(tag),
        ));
    }
    if cart.is_container() {
        read_entity_container_items(
            tag,
            &mut cart.items,
            &mut cart.loot_table,
            &mut cart.loot_table_seed,
        );
    }
}
/// 官方 `AbstractChestBoat.addChestVehicleSaveData`：有战利品表只写 `LootTable` /
/// `LootTableSeed`，否则写 `Items`。普通船没有自己的附加数据（`AbstractBoat` 只写
/// 拴绳，这里不建模）。
///
/// Vanilla `AbstractChestBoat.addChestVehicleSaveData`: write `LootTable` /
/// `LootTableSeed` when a table is set, otherwise `Items`. A plain boat has no
/// additional data of its own (leash data is not modelled).
fn write_boat_additional(
    boat: &crate::entity::boat::Boat,
    out: &mut Vec<(String, Tag)>,
) -> Result<()> {
    if let Some(data) = &boat.leash {
        put(
            out,
            "leash",
            crate::entity::mob::nbt::leash_tag(&data.attachment),
        );
    }
    write_vehicle_name(out, boat.custom_name.as_ref(), boat.custom_name_visible);
    // `Entity.saveWithoutId`：静音才写 `Silent`，紧跟在 `CustomNameVisible` 后面。
    // `Entity.saveWithoutId` writes `Silent` only when set, right after `CustomNameVisible`.
    if boat.silent {
        put(out, "Silent", Tag::Byte(1));
    }
    let Some(chest) = &boat.chest else {
        return Ok(());
    };
    write_entity_container_items(
        out,
        &chest.items,
        chest.loot_table.as_deref(),
        chest.loot_table_seed,
    )
}

/// 官方 `AbstractChestBoat.readChestVehicleSaveData`：读回 `LootTable` / `LootTableSeed`，
/// 没有战利品表时读 `Items`。
///
/// Vanilla `AbstractChestBoat.readChestVehicleSaveData`: read `LootTable` /
/// `LootTableSeed`, or `Items` when no table is set.
fn read_boat_additional(tag: &Tag, boat: &mut crate::entity::boat::Boat) {
    boat.leash = crate::entity::mob::nbt::read_leash(tag);
    boat.invulnerable = tag::bool_or(tag, "Invulnerable", false);
    (boat.custom_name, boat.custom_name_visible) = read_vehicle_name(tag);
    boat.silent = tag::bool_or(tag, "Silent", false);
    let Some(chest) = &mut boat.chest else {
        return;
    };
    read_entity_container_items(
        tag,
        &mut chest.items,
        &mut chest.loot_table,
        &mut chest.loot_table_seed,
    );
}
