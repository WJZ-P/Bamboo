use mc_bamboo_data::sounds;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{components::archive::slots, item::ItemStack};

use super::{Error, Result, put, tag, uuid_tag};
use crate::entity::arrow::{Arrow, ArrowVariant, Pickup, arrow_hit_sound};

pub(super) fn write(arrow: &Arrow, out: &mut Vec<(String, Tag)>) -> Result<()> {
    if arrow.no_gravity {
        put(out, "NoGravity", Tag::Byte(1));
    }
    if let Some(uuid) = arrow.owner_uuid {
        put(out, "Owner", uuid_tag(&uuid));
    }
    if arrow.left_owner {
        put(out, "LeftOwner", Tag::Byte(1));
    }
    put(out, "HasBeenShot", Tag::Byte(i8::from(arrow.has_been_shot)));
    put(out, "life", Tag::Short(arrow.life as i16));
    if let Some(state) = arrow.last_state {
        put(out, "inBlockState", tag::encode_block_state(state));
    }
    put(out, "shake", Tag::Byte(arrow.shake_time as i8));
    put(out, "inGround", Tag::Byte(i8::from(arrow.in_ground)));
    let pickup = match arrow.pickup {
        Pickup::Disallowed => 0,
        Pickup::Allowed => 1,
        Pickup::CreativeOnly => 2,
    };
    put(out, "pickup", Tag::Byte(pickup));
    put(out, "damage", Tag::Double(arrow.base_damage));
    put(out, "crit", Tag::Byte(i8::from(arrow.critical)));
    put(out, "PierceLevel", Tag::Byte(arrow.pierce));
    if let Some(sound) = sounds::SOUND_EVENTS.get(usize::from(arrow.sound)) {
        put(out, "SoundEvent", Tag::String(sound.name.to_owned()));
    }
    put(out, "item", encode_item(&arrow.pickup_item)?);
    if let Some(weapon) = &arrow.weapon {
        put(out, "weapon", encode_item(weapon)?);
    }
    if let ArrowVariant::Spectral { duration } = arrow.variant {
        put(out, "Duration", Tag::Int(duration));
    }
    if arrow.variant.is_trident() {
        // `ThrownTrident.addAdditionalSaveData`。
        put(out, "DealtDamage", Tag::Byte(i8::from(arrow.dealt_damage)));
    }
    Ok(())
}

pub(super) fn read(input: &Tag, pitch: f32, variant: ArrowVariant) -> Arrow {
    let mut arrow = Arrow::default();
    arrow.pitch = pitch;
    arrow.variant = match variant {
        ArrowVariant::Spectral { .. } => ArrowVariant::Spectral {
            duration: tag::int_or(input, "Duration", 200),
        },
        other => other,
    };
    arrow.no_gravity = tag::bool_or(input, "NoGravity", false);
    arrow.owner_uuid = uuid_from(input, "Owner");
    arrow.left_owner = tag::bool_or(input, "LeftOwner", false);
    arrow.has_been_shot = tag::bool_or(input, "HasBeenShot", false);
    arrow.life = i32::from(tag::short_or(input, "life", 0));
    arrow.last_state =
        tag::field(input, "inBlockState").and_then(|t| tag::decode_block_state(t).ok());
    arrow.shake_time = tag::byte_or(input, "shake", 0) as u8;
    arrow.in_ground = tag::bool_or(input, "inGround", false);
    arrow.pickup = match tag::byte_or(input, "pickup", 0) {
        1 => Pickup::Allowed,
        2 => Pickup::CreativeOnly,
        _ => Pickup::Disallowed,
    };
    arrow.base_damage = tag::double_or(input, "damage", 2.0);
    arrow.critical = tag::bool_or(input, "crit", false);
    arrow.pierce = tag::byte_or(input, "PierceLevel", 0);
    arrow.sound = tag::string_or(input, "SoundEvent")
        .and_then(|name| {
            sounds::SOUND_EVENTS
                .iter()
                .position(|event| event.name == name)
        })
        .map(|id| id as u16)
        .unwrap_or_else(|| {
            if variant.is_trident() {
                sounds::sound_event("minecraft:item.trident.hit_ground")
            } else {
                arrow_hit_sound()
            }
        });
    arrow.pickup_item = tag::field(input, "item")
        .and_then(|t| slots::decode_item(t).ok())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            use mc_bamboo_data::items;
            mc_bamboo_protocol::item::ItemStack::new(
                match variant {
                    ArrowVariant::Normal => items::ARROW,
                    ArrowVariant::Spectral { .. } => items::SPECTRAL_ARROW,
                    ArrowVariant::Trident => items::TRIDENT,
                },
                1,
            )
        });
    arrow.weapon = tag::field(input, "weapon").and_then(|t| slots::decode_item(t).ok());
    if arrow.variant.is_trident() {
        // `ThrownTrident.readAdditionalSaveData`：读回 `DealtDamage`，并从拾取物品
        // 重算 `ID_LOYALTY` / `ID_FOIL`（这两项不进存档）。
        //
        // `ThrownTrident.readAdditionalSaveData`: restore `DealtDamage` and
        // recompute `ID_LOYALTY`/`ID_FOIL` from the pickup item (not saved).
        arrow.dealt_damage = tag::bool_or(input, "DealtDamage", false);
        // 读档时拿不到世界随机源；原版忠诚没有随机条件，这里的取数只影响包里写了
        // `random_chance` 的定义，用固定种子。
        // No level random while loading; vanilla loyalty has no random condition, so the draw
        // only matters for pack definitions with `random_chance` and uses a fixed seed.
        let fixed = crate::random::LegacyRandom::new(0);
        arrow.loyalty = crate::entity::arrow::loyalty_from_item(
            &arrow.pickup_item,
            &mut crate::enchantment::attack::level_draw(&fixed),
        );
        arrow.foil = crate::entity::arrow::has_foil(&arrow.pickup_item);
    }
    arrow
}

pub(super) fn uuid_from(input: &Tag, key: &str) -> Option<[u8; 16]> {
    let Tag::IntArray(words) = tag::field(input, key)? else {
        return None;
    };
    let [a, b, c, d] = words.as_slice() else {
        return None;
    };
    let mut bytes = [0; 16];
    for (output, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip([a, b, c, d]) {
        output.copy_from_slice(&word.to_be_bytes());
    }
    Some(bytes)
}

fn encode_item(stack: &ItemStack) -> Result<Tag> {
    slots::encode_item(stack).map_err(|error| Error::new(error.to_string()))
}
