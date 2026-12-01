//! 潜影弹的存档：`Projectile` 的 `Owner` / `LeftOwner` / `HasBeenShot`，再加
//! `ShulkerBullet.addAdditionalSaveData` 的 `Target`、`Dir`、`Steps`、`TXD`、`TYD`、`TZD`。
//!
//! Shulker bullet saves: `Projectile`'s `Owner` / `LeftOwner` / `HasBeenShot`, then
//! `ShulkerBullet.addAdditionalSaveData`'s `Target`, `Dir`, `Steps`, `TXD`, `TYD`, `TZD`.

use mc_bamboo_core::Vec3;
use mc_bamboo_nbt::Tag;

use super::{arrow::uuid_from, put, tag, uuid_tag};
use crate::entity::shulker_bullet::ShulkerBullet;

pub(super) fn write(bullet: &ShulkerBullet, out: &mut Vec<(String, Tag)>) {
    if let Some(uuid) = bullet.owner_uuid {
        put(out, "Owner", uuid_tag(&uuid));
    }
    if bullet.left_owner {
        put(out, "LeftOwner", Tag::Byte(1));
    }
    put(
        out,
        "HasBeenShot",
        Tag::Byte(i8::from(bullet.has_been_shot)),
    );
    if let Some(uuid) = bullet.target_uuid {
        put(out, "Target", uuid_tag(&uuid));
    }
    // `storeNullable("Dir", LEGACY_ID_CODEC, currentMoveDirection)`：为空时不写。
    // `storeNullable("Dir", LEGACY_ID_CODEC, currentMoveDirection)`: omitted when null.
    if let Some(direction) = bullet.direction {
        put(out, "Dir", Tag::Byte(direction.id() as i8));
    }
    put(out, "Steps", Tag::Int(bullet.flight_steps));
    put(out, "TXD", Tag::Double(bullet.target_delta.x));
    put(out, "TYD", Tag::Double(bullet.target_delta.y));
    put(out, "TZD", Tag::Double(bullet.target_delta.z));
}

pub(super) fn read(input: &Tag, pitch: f32) -> ShulkerBullet {
    ShulkerBullet {
        uuid: uuid_from(input, "UUID").unwrap_or([0; 16]),
        owner_uuid: uuid_from(input, "Owner"),
        left_owner: tag::bool_or(input, "LeftOwner", false),
        has_been_shot: tag::bool_or(input, "HasBeenShot", false),
        flight_steps: tag::int_or(input, "Steps", 0),
        target_delta: Vec3::new(
            tag::double_or(input, "TXD", 0.0),
            tag::double_or(input, "TYD", 0.0),
            tag::double_or(input, "TZD", 0.0),
        ),
        direction: crate::entity::mob::shulker::legacy_direction(input, "Dir"),
        target_uuid: uuid_from(input, "Target"),
        pitch,
        ..ShulkerBullet::default()
    }
}
