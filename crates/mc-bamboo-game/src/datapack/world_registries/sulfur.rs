//! `SulfurCubeArchetype.DIRECT_CODEC` 的网络投影和服务端定义。
//! The network representation and server model of `SulfurCubeArchetype.DIRECT_CODEC`.

use super::{
    enchantment::float_provider,
    int,
    keyed::float,
    string, top_level_order,
    variants::{identifier, object, sound},
};
use mc_bamboo_data::{
    enchantment::{AttributeOperation, FloatProvider, HolderSet},
    registries::attribute,
    sulfur::{Archetype, Contact, Explosion, Modifier, SoundSettings},
};
use mc_bamboo_nbt::Tag;
use serde_json::{Map, Value};

type Fields = Map<String, Value>;

fn required<'a>(fields: &'a Fields, key: &str) -> Result<&'a Value, String> {
    fields.get(key).ok_or_else(|| format!("No key {key}"))
}

fn boolean(fields: &Fields, key: &str) -> Result<bool, String> {
    required(fields, key)?
        .as_bool()
        .ok_or_else(|| format!("Invalid boolean {key}"))
}

fn items(value: &Value) -> Result<(HolderSet, Tag), String> {
    if let Some(tag) = value.as_str().and_then(|key| key.strip_prefix('#')) {
        let name = mc_bamboo_datapack::ident::parse(tag)
            .ok_or_else(|| format!("Invalid item tag {tag}"))?;
        return Ok((
            HolderSet::Tag(name.clone()),
            Tag::String(format!("#{name}")),
        ));
    }
    let values = value
        .as_array()
        .map_or(std::slice::from_ref(value), Vec::as_slice);
    let mut keys = Vec::with_capacity(values.len());
    let mut ids = Vec::with_capacity(values.len());
    for item in values {
        let key = identifier(Some(item), "items")?;
        let id =
            mc_bamboo_data::item_id_by_name(&key).ok_or_else(|| format!("Unknown item {key}"))?;
        keys.push(Tag::String(key));
        ids.push(id);
    }
    let network = if keys.len() == 1 {
        keys.remove(0)
    } else {
        Tag::List(keys)
    };
    Ok((HolderSet::Ids(ids), network))
}

fn modifier(value: &Value) -> Result<(Modifier, Tag), String> {
    let fields = object(value, "attribute_modifiers")?;
    let key = identifier(fields.get("attribute"), "attribute")?;
    let attribute = attribute::by_name(&key).ok_or_else(|| format!("Unknown attribute {key}"))?;
    let id = identifier(fields.get("id"), "id")?;
    let amount = required(fields, "amount")?
        .as_f64()
        .ok_or("Invalid amount")?;
    let op = string(fields.get("operation"), "operation")?;
    let operation = match op {
        "add_value" => AttributeOperation::AddValue,
        "add_multiplied_base" => AttributeOperation::AddMultipliedBase,
        "add_multiplied_total" => AttributeOperation::AddMultipliedTotal,
        _ => return Err(format!("Invalid operation {op}")),
    };
    let tag = top_level_order(vec![
        ("attribute".into(), Tag::String(key)),
        ("id".into(), Tag::String(id.clone())),
        ("amount".into(), Tag::Double(amount)),
        ("operation".into(), Tag::String(op.into())),
    ]);
    Ok((
        Modifier {
            attribute,
            id,
            amount,
            operation,
        },
        tag,
    ))
}

fn amount(value: &Value) -> Result<(FloatProvider, Tag), String> {
    let tag = float_provider(value)?;
    let provider = if let Tag::Float(x) = tag {
        if x < 0.0 {
            return Err("Negative contact damage".into());
        }
        FloatProvider::Constant(x)
    } else {
        let fields = object(value, "amount")?;
        let name = identifier(fields.get("type"), "type")?;
        let uniform = name == "minecraft:uniform";
        let min = float(fields, if uniform { "min_inclusive" } else { "min" })?;
        let max = float(fields, if uniform { "max_exclusive" } else { "max" })?;
        if min < 0.0 || max < min || (uniform && min == max) {
            return Err("Invalid damage range".into());
        }
        match name.as_str() {
            "minecraft:uniform" => FloatProvider::Uniform {
                min_inclusive: min,
                max_exclusive: max,
            },
            "minecraft:clamped_normal" => FloatProvider::ClampedNormal {
                mean: float(fields, "mean")?,
                deviation: float(fields, "deviation")?,
                min,
                max,
            },
            "minecraft:trapezoid" => {
                let plateau = float(fields, "plateau")?;
                if plateau > max - min {
                    return Err("Invalid plateau".into());
                }
                FloatProvider::Trapezoid { min, max, plateau }
            }
            _ => return Err(format!("Unknown float provider {name}")),
        }
    };
    Ok((provider, tag))
}

pub(super) fn decode(
    value: &Value,
    known_damage: impl Fn(&str) -> bool,
) -> Result<(Archetype, Tag), String> {
    let fields = object(value, "")?;
    let (items, item_tag) = items(required(fields, "items")?)?;
    let (modifiers, tags): (Vec<_>, Vec<_>) = required(fields, "attribute_modifiers")?
        .as_array()
        .ok_or("Expected attribute_modifiers list")?
        .iter()
        .map(modifier)
        .collect::<Result<_, _>>()?;
    let mut out = vec![
        ("items".into(), item_tag),
        ("attribute_modifiers".into(), Tag::List(tags)),
    ];
    let buoyant = fields.contains_key("buoyant") && boolean(fields, "buoyant")?;
    if buoyant {
        out.push(("buoyant".into(), Tag::Byte(1)))
    }
    let explosion = if let Some(value) = fields.get("explosion") {
        let fields = object(value, "explosion")?;
        let power = int(fields.get("power"), "power")?;
        let causes_fire = boolean(fields, "causes_fire")?;
        let fuse = int(fields.get("fuse"), "fuse")?;
        if power < 0 || fuse <= 0 {
            return Err("Invalid explosion power or fuse".into());
        }
        out.push((
            "explosion".into(),
            top_level_order(vec![
                ("power".into(), Tag::Int(power)),
                ("causes_fire".into(), Tag::Byte(causes_fire.into())),
                ("fuse".into(), Tag::Int(fuse)),
            ]),
        ));
        Some(Explosion {
            power,
            causes_fire,
            fuse,
        })
    } else {
        None
    };
    let contact = if let Some(value) = fields.get("contact_damage") {
        let fields = object(value, "contact_damage")?;
        let damage_type = identifier(fields.get("damage_type"), "damage_type")?;
        if !known_damage(&damage_type) {
            return Err(format!("Unknown damage type {damage_type}"));
        }
        let (amount, tag) = amount(required(fields, "amount")?)?;
        let attribute_to_source = boolean(fields, "attribute_to_source")?;
        out.push((
            "contact_damage".into(),
            top_level_order(vec![
                ("damage_type".into(), Tag::String(damage_type.clone())),
                ("amount".into(), tag),
                (
                    "attribute_to_source".into(),
                    Tag::Byte(attribute_to_source.into()),
                ),
            ]),
        ));
        Some(Contact {
            damage_type,
            amount,
            attribute_to_source,
        })
    } else {
        None
    };
    let kb = object(
        required(fields, "knockback_modifiers")?,
        "knockback_modifiers",
    )?;
    let horizontal_power = float(kb, "horizontal_power")?;
    let vertical_power = float(kb, "vertical_power")?;
    out.push((
        "knockback_modifiers".into(),
        top_level_order(vec![
            ("horizontal_power".into(), Tag::Float(horizontal_power)),
            ("vertical_power".into(), Tag::Float(vertical_power)),
        ]),
    ));
    let sounds = object(required(fields, "sound_settings")?, "sound_settings")?;
    let (hit, hit_tag) = sound(sounds.get("hit_sound"), "hit_sound")?;
    let (push, push_tag) = sound(sounds.get("push_sound"), "push_sound")?;
    let threshold = float(sounds, "push_sound_impulse_threshold")?;
    let cooldown = float(sounds, "push_sound_cooldown")?;
    out.push((
        "sound_settings".into(),
        top_level_order(vec![
            ("hit_sound".into(), hit_tag),
            ("push_sound".into(), push_tag),
            ("push_sound_impulse_threshold".into(), Tag::Float(threshold)),
            ("push_sound_cooldown".into(), Tag::Float(cooldown)),
        ]),
    ));
    Ok((
        Archetype {
            items,
            modifiers,
            buoyant,
            explosion,
            contact,
            horizontal_power,
            vertical_power,
            sounds: SoundSettings {
                hit_sound: hit,
                push_sound: push,
                push_sound_impulse_threshold: threshold,
                push_sound_cooldown: cooldown,
            },
        },
        top_level_order(out),
    ))
}
