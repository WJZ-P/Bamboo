//! 视听属性只在战利品实际查询时采样。包覆盖整条定义，缺字段时不能继承旧定义。
//! Sample visual and audio attributes only for loot queries. A pack replaces a whole
//! definition, so omitted fields must not leak through from the previous definition.

use std::{collections::BTreeMap, sync::LazyLock};

use mc_bamboo_blocks::{
    sky::{has_day_timeline, lerp},
    timeline,
};
use mc_bamboo_data::{
    dimension::DimensionFacts,
    keyed,
    timeline::{Ease, Modifier, Value},
};
use serde_json::{Value as Json, json};

use super::{ATTRIBUTES, Kind, ambient, color, ease, float, identifier};

pub(crate) type Layer = BTreeMap<String, BTreeMap<String, Track>>;

#[derive(Default, Debug)]
pub(crate) struct Tables {
    pub(crate) dimensions: Layer,
    pub(crate) biomes: Layer,
    pub(crate) tracks: Layer,
}

#[derive(Debug)]
pub(crate) struct Track {
    modifier: Modifier,
    ease: Ease,
    frames: Vec<(i32, Input)>,
    period: Option<i32>,
}

#[derive(Debug, Clone)]
enum Input {
    Scalar(Value),
    Color([f32; 4]),
    Gray(f32, f32),
    Data(Json),
}

static CORE: LazyLock<Tables> = LazyLock::new(|| {
    let mut tables = Tables::default();
    for &(path, text) in mc_bamboo_data::world_registries::CORE_FILES {
        let Some(path) = path
            .strip_prefix("minecraft/")
            .and_then(|p| p.strip_suffix(".json"))
        else {
            continue;
        };
        let (layer, name) = if let Some(key) = path.strip_prefix("timeline/") {
            (&mut tables.tracks, key)
        } else if let Some(key) = path.strip_prefix("dimension_type/") {
            (&mut tables.dimensions, key)
        } else if let Some(key) = path.strip_prefix("worldgen/biome/") {
            (&mut tables.biomes, key)
        } else {
            continue;
        };
        if let Ok(json) = serde_json::from_str(text) {
            layer.insert(identifier(name), extract(&json));
        }
    }
    tables
});

fn kind(name: &str) -> Option<Kind> {
    ATTRIBUTES
        .iter()
        .find(|(key, ..)| *key == name)
        .map(|(_, kind, ..)| *kind)
}

pub(crate) fn extract(definition: &Json) -> BTreeMap<String, Track> {
    let mut entries = BTreeMap::new();
    let period = definition["period_ticks"].as_i64().map(|p| p as i32);
    if let Some(fields) = definition
        .get("tracks")
        .or_else(|| definition.get("attributes"))
        .and_then(Json::as_object)
    {
        for (name, value) in fields {
            let key = name.strip_prefix("minecraft:").unwrap_or(name);
            if (key.starts_with("visual/") || key.starts_with("audio/"))
                && let Some(track) = Track::read(key, value, period)
            {
                entries.insert(key.to_owned(), track);
            }
        }
    }
    entries
}

impl Track {
    fn read(name: &str, value: &Json, period: Option<i32>) -> Option<Self> {
        let kind = kind(name)?;
        let modifier = Modifier::by_name(value["modifier"].as_str().unwrap_or("override"))?;
        let read = |v: &Json| Input::read(kind, modifier, v);
        let ease = match value.get("ease") {
            Some(value) => ease(value).ok()?.0,
            None => Ease::Linear,
        };
        let frames = if let Some(list) = value["keyframes"].as_array() {
            list.iter()
                .map(|frame| Some((frame["ticks"].as_i64()? as i32, read(&frame["value"])?)))
                .collect::<Option<Vec<_>>>()?
        } else {
            vec![(0, read(value.get("argument").unwrap_or(value))?)]
        };
        Some(Self {
            modifier,
            frames,
            period,
            ease,
        })
    }

    fn apply(&self, ticks: i64, base: Input) -> Input {
        let argument = timeline::sample_keys(
            &self.frames,
            self.period,
            ticks,
            self.ease,
            Input::interpolate,
        );
        match argument {
            Some(value) => base.modify(self.modifier, value),
            None => base,
        }
    }
}

impl Input {
    fn read(kind: Kind, modifier: Modifier, value: &Json) -> Option<Self> {
        let scalar = |v| Some(Self::Scalar(v));
        let data =
            |tag: mc_bamboo_nbt::Tag| Some(Self::Data(mc_bamboo_loot::inline_to_json(&tag, None)));
        match kind {
            Kind::Boolean => scalar(Value::Bool(value.as_bool()?)),
            Kind::Float | Kind::Angle if modifier == Modifier::AlphaBlend => {
                scalar(Value::FloatAlpha(
                    float(value.get("value").unwrap_or(value)).ok()?,
                    value["alpha"].as_f64().unwrap_or(1.0) as f32,
                ))
            }
            Kind::Float | Kind::Angle => scalar(Value::Float(float(value).ok()?)),
            Kind::Rgb | Kind::Argb if modifier == Modifier::Other => Some(Self::Gray(
                float(&value["brightness"]).ok()?,
                float(&value["factor"]).ok()?,
            )),
            Kind::Rgb | Kind::Argb => {
                let alpha = kind == Kind::Argb || modifier == Modifier::AlphaBlend;
                let [a, r, g, b] = color(value, alpha).ok()?.to_be_bytes();
                Some(Self::Color(
                    [r, g, b, if alpha { a } else { 255 }].map(|n| f32::from(n) / 255.0),
                ))
            }
            Kind::Music => data(ambient::music(value).ok()?),
            Kind::AmbientSounds => data(ambient::sounds(value).ok()?),
            Kind::AmbientParticles => data(ambient::particles(value).ok()?),
            Kind::Particle => data(super::super::enchantment::particle(value).ok()?),
            _ => None,
        }
    }

    fn interpolate(t: f32, from: &Self, to: &Self) -> Self {
        use Value::{Float, FloatAlpha};
        match (from, to) {
            (Self::Scalar(Float(a)), Self::Scalar(Float(b))) => {
                Self::Scalar(Float(lerp(t, *a, *b)))
            }
            (Self::Scalar(FloatAlpha(a, x)), Self::Scalar(FloatAlpha(b, y))) => {
                Self::Scalar(FloatAlpha(lerp(t, *a, *b), lerp(t, *x, *y)))
            }
            (Self::Color(a), Self::Color(b)) => {
                Self::Color(std::array::from_fn(|i| lerp(t, a[i], b[i])))
            }
            (Self::Gray(a, x), Self::Gray(b, y)) => Self::Gray(lerp(t, *a, *b), lerp(t, *x, *y)),
            _ if t >= 1.0 => to.clone(),
            _ => from.clone(),
        }
    }

    fn modify(self, op: Modifier, arg: Self) -> Self {
        if op == Modifier::Override {
            return arg;
        }
        match (self, arg) {
            (Self::Scalar(a), Self::Scalar(b)) => Self::Scalar(timeline::modify(op, a, b)),
            (Self::Color(a), Self::Color(b)) => Self::Color(std::array::from_fn(|i| match op {
                Modifier::Add => a[i] + b[i],
                Modifier::Subtract => a[i] - b[i],
                Modifier::Multiply => a[i] * b[i],
                Modifier::AlphaBlend if i == 3 => a[i] + b[i] * (1.0 - a[i]),
                Modifier::AlphaBlend => lerp(b[3], a[i], b[i]),
                _ => a[i],
            })),
            (Self::Color(mut a), Self::Gray(brightness, factor)) => {
                let gray = (a[0] * 0.3 + a[1] * 0.59 + a[2] * 0.11) * brightness;
                for c in &mut a[..3] {
                    *c = lerp(factor, *c, gray);
                }
                Self::Color(a)
            }
            (Self::Data(Json::Array(mut items)), Self::Data(Json::Array(more))) => {
                items.extend(more);
                Self::Data(Json::Array(items))
            }
            (base, _) => base,
        }
    }

    fn json(self, name: &str) -> Option<Json> {
        match self {
            Self::Scalar(Value::Float(f)) => {
                let (_, _, range, _) = ATTRIBUTES.iter().find(|(key, ..)| *key == name)?;
                Some(Json::from(range.map_or(f, |(min, max)| f.clamp(min, max))))
            }
            Self::Scalar(Value::Bool(b)) => Some(Json::Bool(b)),
            Self::Color(v) => Some(json!(&v[..if kind(name)? == Kind::Argb { 4 } else { 3 }])),
            Self::Data(data) => Some(data),
            _ => None,
        }
    }
}

fn default(name: &str) -> Option<Json> {
    Some(match name {
        "visual/fog_color" | "visual/sky_color" | "visual/ambient_light_color" => json!("#000000"),
        "visual/fog_start_distance"
        | "visual/sun_angle"
        | "visual/moon_angle"
        | "visual/star_angle"
        | "visual/star_brightness" => json!(0.0),
        "visual/fog_end_distance" => json!(1024.0),
        "visual/sky_fog_end_distance" => json!(512.0),
        "visual/cloud_fog_end_distance" => json!(2048.0),
        "visual/water_fog_color" => json!("#050533"),
        "visual/water_fog_start_distance" => json!(-8.0),
        "visual/water_fog_end_distance" => json!(96.0),
        "visual/cloud_color" | "visual/sunrise_sunset_color" => json!("#00000000"),
        "visual/cloud_height" => json!(192.33),
        "visual/block_light_tint" => json!("#ffd88c"),
        "visual/sky_light_color" => json!("#ffffff"),
        "visual/night_vision_color" => json!("#999999"),
        "visual/sky_light_factor" | "audio/music_volume" => json!(1.0),
        "visual/default_dripstone_particle" => json!({"type":"minecraft:dripping_dripstone_water"}),
        "visual/ambient_particles" => json!([]),
        "audio/background_music" | "audio/ambient_sounds" => json!({}),
        "audio/firefly_bush_sounds" => json!(false),
        _ => return None,
    })
}

/// 条件值与查询到的向量、音乐和粒子按同一套编码比较。
/// Use the same representation for the expected color, music or particles.
pub(crate) fn expected(name: &str, value: &Json) -> Option<Json> {
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    if !(name.starts_with("visual/") || name.starts_with("audio/")) {
        return None;
    }
    Input::read(kind(name)?, Modifier::Override, value)?.json(name)
}

/// 维度、群系、时间线、天气逐层叠加，位置参数缺失时直接返回默认值。
/// Apply dimension, biome, timeline and weather layers, or the default without a position.
pub(crate) fn attribute(
    tables: Option<&Tables>,
    facts: &DimensionFacts,
    biome: Option<i32>,
    name: &str,
    ticks: i64,
    weather: (f32, f32),
) -> Option<Json> {
    let mut base = Input::read(kind(name)?, Modifier::Override, &default(name)?)?;
    let Some(biome) = biome else {
        return base.json(name);
    };
    let apply = |get: fn(&Tables) -> &Layer, key: &str, ticks: i64, base: Input| {
        if let Some(track) = tables
            .and_then(|t| get(t).get(key))
            .or_else(|| get(&CORE).get(key))
            .and_then(|map| map.get(name))
        {
            track.apply(ticks, base)
        } else {
            base
        }
    };
    base = apply(|t| &t.dimensions, facts.type_key, ticks, base);
    base = keyed::with_biome_key(biome, |key| {
        apply(|t| &t.biomes, key.unwrap_or_default(), ticks, base)
    });
    let active = mc_bamboo_data::timeline::active();
    if let Some(set) = active.as_ref().and_then(|w| w.timelines.as_deref()) {
        for layer in set.for_dimension(facts.type_key) {
            base = apply(
                |t| &t.tracks,
                &layer.key,
                set.ticks(&layer.clock, ticks),
                base,
            );
        }
    } else if has_day_timeline(facts) {
        base = apply(|t| &t.tracks, "minecraft:day", ticks, base);
    }
    for (amount, storm) in [(weather.0 - weather.1, false), (weather.1, true)] {
        if amount <= 0.0 {
            continue;
        }
        // `WeatherAttributes` 的颜色参数先经 `ARGB.colorFromFloat` / `ARGB.color` 量化成 8 位通道，
        // 再转回浮点；浮点修饰器的透明度不量化。
        // The colour arguments of `WeatherAttributes` pass through `ARGB.colorFromFloat` /
        // `ARGB.color`, which quantize to 8-bit channels, before becoming floats again. The
        // alpha of float modifiers is not quantized.
        let alpha: f32 = if storm { 0.52734375 } else { 0.3125 };
        let channel = |value: f32| (value * 255.0).floor() / 255.0;
        let shade = channel(if storm { 0.25 } else { 0.5 });
        let blue = channel(if storm { 0.3 } else { 0.6 });
        let (op, arg) = match name {
            "visual/sky_color" => (
                Modifier::Other,
                if storm {
                    Input::Gray(0.24, 0.94)
                } else {
                    Input::Gray(0.6, 0.75)
                },
            ),
            "visual/cloud_color" => (
                Modifier::Other,
                if storm {
                    Input::Gray(0.095, 0.94)
                } else {
                    Input::Gray(0.24, 0.5)
                },
            ),
            "visual/fog_color" | "visual/sunrise_sunset_color" => {
                (Modifier::Multiply, Input::Color([shade, shade, blue, 1.0]))
            }
            "visual/sky_light_color" => (
                Modifier::AlphaBlend,
                Input::Color([122.0 / 255.0, 122.0 / 255.0, 1.0, channel(alpha)]),
            ),
            "visual/sky_light_factor" => (
                Modifier::AlphaBlend,
                Input::Scalar(Value::FloatAlpha(0.24, alpha)),
            ),
            "visual/star_brightness" => (Modifier::Override, Input::Scalar(Value::Float(0.0))),
            _ => continue,
        };
        base = Input::interpolate(amount, &base, &base.clone().modify(op, arg));
    }
    base.json(name)
}
