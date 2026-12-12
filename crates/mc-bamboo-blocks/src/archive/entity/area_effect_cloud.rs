//! `minecraft:area_effect_cloud` 的存档字段，照 `AreaEffectCloud.addAdditionalSaveData` /
//! `readAdditionalSaveData`：`Age`（就是 `tickCount`）、`Duration`、`WaitTime`、
//! `ReapplicationDelay`、`DurationOnUse`、`RadiusOnUse`、`RadiusPerTick`、`Radius`、
//! `custom_particle`、`Owner`，`potion_contents` 不是空才写，`potion_duration_scale` 不是 1 才写。
//!
//! The `minecraft:area_effect_cloud` save fields, following `AreaEffectCloud`'s save and load:
//! `Age` (the `tickCount`), `Duration`, `WaitTime`, `ReapplicationDelay`, `DurationOnUse`,
//! `RadiusOnUse`, `RadiusPerTick`, `Radius`, `custom_particle`, `Owner`, `potion_contents`
//! unless empty and `potion_duration_scale` unless 1.

use mc_bamboo_data::registries::data_component_type as kinds;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::components::archive::components;

use super::{Error, Result, put, tag, uuid_tag};
use crate::entity::area_effect_cloud::AreaEffectCloud;

pub(super) fn write(
    cloud: &AreaEffectCloud,
    tick_count: i32,
    out: &mut Vec<(String, Tag)>,
) -> Result<()> {
    if let Some(data) = &cloud.custom_data {
        put(out, "data", data.clone());
    }
    put(out, "Age", Tag::Int(tick_count));
    put(out, "Duration", Tag::Int(cloud.duration));
    put(out, "WaitTime", Tag::Int(cloud.wait_time));
    put(
        out,
        "ReapplicationDelay",
        Tag::Int(cloud.reapplication_delay),
    );
    put(out, "DurationOnUse", Tag::Int(cloud.duration_on_use));
    put(out, "RadiusOnUse", Tag::Float(cloud.radius_on_use));
    put(out, "RadiusPerTick", Tag::Float(cloud.radius_per_tick));
    put(out, "Radius", Tag::Float(cloud.radius));
    if let Some(particle) = &cloud.custom_particle {
        put(out, "custom_particle", particle.clone());
    }
    if let Some(uuid) = cloud.owner_uuid {
        put(out, "Owner", uuid_tag(&uuid));
    }
    if !cloud.contents_empty() {
        let value = components::encode_value(&cloud.contents_value(), 0)
            .map_err(|error| Error::new(error.to_string()))?;
        put(out, "potion_contents", value.to_tag());
    }
    if cloud.potion_duration_scale != 1.0 {
        put(
            out,
            "potion_duration_scale",
            Tag::Float(cloud.potion_duration_scale),
        );
    }
    Ok(())
}

/// 读回一朵云；`Age` 由调用方写进 `tickCount`。读不懂的 `custom_particle` /
/// `potion_contents` 当作没有（官方 `ValueInput.read` 解码失败时给空）。
///
/// Reads a cloud back; the caller puts `Age` into `tickCount`. An unreadable
/// `custom_particle` / `potion_contents` counts as absent, as vanilla's failed decode does.
pub(super) fn read(input: &Tag) -> AreaEffectCloud {
    let mut cloud = AreaEffectCloud {
        duration: tag::int_or(input, "Duration", -1),
        wait_time: tag::int_or(input, "WaitTime", 20),
        reapplication_delay: tag::int_or(input, "ReapplicationDelay", 20),
        duration_on_use: tag::int_or(input, "DurationOnUse", 0),
        radius_on_use: tag::float_or(input, "RadiusOnUse", 0.0),
        radius_per_tick: tag::float_or(input, "RadiusPerTick", 0.0),
        owner_uuid: super::arrow::uuid_from(input, "Owner"),
        custom_data: tag::field(input, "data")
            .filter(|tag| matches!(tag, Tag::Compound(entries) if !entries.is_empty()))
            .cloned(),
        custom_particle: tag::field(input, "custom_particle").and_then(read_particle),
        potion_duration_scale: tag::float_or(input, "potion_duration_scale", 1.0),
        ..AreaEffectCloud::default()
    };
    cloud.set_radius(tag::float_or(input, "Radius", 3.0));
    if let Some(value) = tag::field(input, "potion_contents")
        .and_then(|value| components::decode_value(kinds::POTION_CONTENTS, value, 0).ok())
    {
        cloud.set_contents(&value);
    }
    cloud
}

/// `ValueInput.read` 对解码失败的选项返回空，不能把它们重新存盘。
/// A failed option decode leaves no particle for the next save.
fn read_particle(value: &Tag) -> Option<Tag> {
    let Tag::Compound(entries) = value else {
        return None;
    };
    let name =
        mc_bamboo_protocol::components::cursor::parse_identifier(tag::string_or(value, "type")?)
            .ok()?;
    let id = mc_bamboo_protocol::particle::particle_id(&name)?;
    mc_bamboo_protocol::particle::encode_options(id, entries).ok()?;
    let mut out = vec![("type".to_owned(), Tag::String(name))];
    out.extend(
        entries
            .iter()
            .filter(|(key, _)| key != "type")
            .map(|(key, value)| (key.clone(), value.clone())),
    );
    Some(Tag::Compound(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_particle_options_are_checked_before_resaving() {
        for (name, valid) in [
            ("flame", true),
            ("dust", false),
            ("item", false),
            ("block", false),
        ] {
            let particle = Tag::Compound(vec![("type".into(), Tag::String(name.into()))]);
            let input = Tag::Compound(vec![("custom_particle".into(), particle)]);
            let cloud = read(&input);
            assert_eq!(cloud.custom_particle.is_some(), valid, "{name}");
            let mut saved = Vec::new();
            write(&cloud, 0, &mut saved).unwrap();
            assert_eq!(saved.iter().any(|(key, _)| key == "custom_particle"), valid);
        }
    }
}
