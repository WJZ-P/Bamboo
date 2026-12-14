//! 时间线的粒子、音乐和环境音轨道。
//! Particle, music and ambient sound tracks used for synchronization and loot.

use mc_bamboo_nbt::Tag;
use serde_json::Value;

use super::super::{
    enchantment::particle,
    int,
    variants::{object, sound},
};
use super::{float, non_negative};

type R<T> = Result<T, String>;

pub(super) fn particles(value: &Value) -> R<Tag> {
    let entries = value.as_array().ok_or("Expected ambient particle list")?;
    let mut tags = Vec::with_capacity(entries.len());
    for entry in entries {
        let probability = float(&entry["probability"])?;
        if !(0.0..=1.0).contains(&probability) {
            return Err("Particle probability outside [0,1]".into());
        }
        tags.push(Tag::Compound(vec![
            ("particle".into(), particle(&entry["particle"])?),
            ("probability".into(), Tag::Float(probability)),
        ]));
    }
    Ok(Tag::List(tags))
}

pub(super) fn music(value: &Value) -> R<Tag> {
    let fields = object(value, "background_music")?;
    let mut out = Vec::new();
    for name in ["default", "creative", "underwater"] {
        if let Some(music) = fields.get(name) {
            let mut track = vec![
                ("sound".into(), sound(music.get("sound"), "sound")?.1),
                (
                    "min_delay".into(),
                    Tag::Int(non_negative(&music["min_delay"])?),
                ),
                (
                    "max_delay".into(),
                    Tag::Int(non_negative(&music["max_delay"])?),
                ),
            ];
            if let Some(replace) = music.get("replace_current_music")
                && replace
                    .as_bool()
                    .ok_or("Expected boolean replace_current_music")?
            {
                track.push(("replace_current_music".into(), Tag::Byte(1)));
            }
            out.push((name.into(), Tag::Compound(track)));
        }
    }
    Ok(Tag::Compound(out))
}

pub(super) fn sounds(value: &Value) -> R<Tag> {
    let fields = object(value, "ambient_sounds")?;
    let mut out = Vec::new();
    if let Some(entry) = fields.get("loop") {
        out.push(("loop".into(), sound(Some(entry), "loop")?.1));
    }
    if let Some(mood) = fields.get("mood") {
        let ticks = int(mood.get("tick_delay"), "tick_delay")?;
        let extent = int(mood.get("block_search_extent"), "block_search_extent")?;
        let offset = mood["offset"].as_f64().ok_or("Expected mood offset")?;
        out.push((
            "mood".into(),
            Tag::Compound(vec![
                ("sound".into(), sound(mood.get("sound"), "sound")?.1),
                ("tick_delay".into(), Tag::Int(ticks)),
                ("block_search_extent".into(), Tag::Int(extent)),
                ("offset".into(), Tag::Double(offset)),
            ]),
        ));
    }
    if let Some(extra) = fields.get("additions") {
        let chance = extra["tick_chance"]
            .as_f64()
            .ok_or("Expected tick_chance")?;
        out.push((
            "additions".into(),
            Tag::Compound(vec![
                ("sound".into(), sound(extra.get("sound"), "sound")?.1),
                ("tick_chance".into(), Tag::Double(chance)),
            ]),
        ));
    }
    Ok(Tag::Compound(out))
}
