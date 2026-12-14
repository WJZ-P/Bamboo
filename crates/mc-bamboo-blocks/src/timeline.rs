//! 通用的时间线采样：包改了时间线时，服务端读的环境属性按本世界的时间线表求值。
//!
//! 照官方 `KeyframeTrackSampler`（`bakeSegments` 补环绕段、`getSegmentAt` 找段、`sample` 插值）、
//! `EasingType`、`LerpFunction` 和各 `AttributeModifier` 写，逐步保持 `float` / `double` 的运算
//! 顺序。属性按 `EnvironmentAttributeSystem` 的层次叠：调用方给出维度层（和群系层）之后的值，这里
//! 按维度类型 `timelines` 的顺序把每条时间线上这个属性的轨道用它的修饰叠上去；天气层和最后的取值
//! 范围由调用方处理。没有包碰时间线时不走这里，[`crate::sky`] 的快路径直接按原版关键帧算。
//!
//! Generic timeline sampling: when packs change timelines, the environment attributes the server
//! reads are evaluated from the world's timeline table, after the official `KeyframeTrackSampler`,
//! `EasingType`, `LerpFunction` and attribute modifiers, keeping every `float` / `double` step in
//! order. Callers pass the value after the dimension (and biome) layers; the timelines of the
//! dimension type are applied on top in order, and callers handle the weather layers and the final
//! range. Without pack timelines nothing comes here and [`crate::sky`] takes the fast path.

use mc_bamboo_data::{
    dimension::DimensionFacts,
    timeline::{Attribute, Ease, Modifier, TimelineSet, Track, Value},
};

/// 包改了时间线时这个维度上属性的值；没改时是 `None`，调用方走快路径。`base` 是维度层之后的值，
/// 每条时间线使用自己的时钟。
///
/// The attribute's value in this dimension when packs changed timelines; `None` otherwise, and
/// the caller takes the fast path. `base` is the value after the dimension layer; timelines are
/// sampled on their respective clocks.
#[inline]
pub fn value(
    attribute: Attribute,
    dimension: &DimensionFacts,
    base: Value,
    clock_ticks: i64,
) -> Option<Value> {
    layered(attribute, dimension, base, clock_ticks, &[])
}

/// 同 [`value`]，在维度的时间线之后再叠 `extra`（本世界时间线表的下标，测试环境追加的层）。
///
/// Like [`value`], with `extra` (indexes into the world's timeline table, the layers a test
/// environment appends) applied after the dimension's timelines.
#[inline]
pub fn layered(
    attribute: Attribute,
    dimension: &DimensionFacts,
    base: Value,
    clock_ticks: i64,
    extra: &[u16],
) -> Option<Value> {
    let world = mc_bamboo_data::timeline::active()?;
    let set = world.timelines.as_deref()?;
    let value = apply(set, dimension.type_key, attribute, base, clock_ticks);
    Some(append(set, extra, attribute, value, clock_ticks))
}

/// 官方 `EnvironmentAttributeSystem.Builder.addTimelineLayer` 追加的层：按 `extra` 的顺序叠。
/// 没有包时间线时原样返回。
///
/// The layers vanilla `EnvironmentAttributeSystem.Builder.addTimelineLayer` appends, applied in
/// the order of `extra`. Returns the value unchanged without pack timelines.
pub fn appended(extra: &[u16], attribute: Attribute, value: Value, clock_ticks: i64) -> Value {
    if extra.is_empty() {
        return value;
    }
    let Some(world) = mc_bamboo_data::timeline::active() else {
        return value;
    };
    match world.timelines.as_deref() {
        Some(set) => append(set, extra, attribute, value, clock_ticks),
        None => value,
    }
}

fn append(
    set: &TimelineSet,
    extra: &[u16],
    attribute: Attribute,
    mut value: Value,
    clock_ticks: i64,
) -> Value {
    for &index in extra {
        if let Some(timeline) = set.timelines.get(usize::from(index))
            && let Some(track) = timeline.track(attribute)
        {
            let argument = sample(
                track,
                timeline.period,
                set.ticks(&timeline.clock, clock_ticks),
            );
            value = modify(track.modifier, value, argument);
        }
    }
    value
}

/// 有包时间线时才取时钟，避免给默认路径增加世界读操作。
/// Read the clock only for pack timelines so the core path needs no extra world reads.
pub(crate) fn boolean(
    attribute: Attribute,
    dimension: &DimensionFacts,
    base: bool,
    clock: impl FnOnce() -> i64,
) -> bool {
    if let Some(world) = mc_bamboo_data::timeline::active()
        && let Some(set) = world.timelines.as_deref()
        && let Value::Bool(value) = apply(
            set,
            dimension.type_key,
            attribute,
            Value::Bool(base),
            clock(),
        )
    {
        value
    } else {
        base
    }
}

/// 床规则只能覆盖。后面的时间线优先，提示与规则取自同一帧。
/// Bed rules only support override. The last track wins, including its optional message.
pub fn bed_frame<R>(
    dimension: &DimensionFacts,
    straw: bool,
    clock: impl FnOnce() -> i64,
    read: impl FnOnce(&mc_bamboo_data::timeline::BedFrame) -> R,
) -> Option<R> {
    let world = mc_bamboo_data::timeline::active()?;
    let set = world.timelines.as_deref()?;
    let attribute = if straw {
        Attribute::StrawBedRule
    } else {
        Attribute::BedRule
    };
    let (timeline, track) = set
        .for_dimension(dimension.type_key)
        .filter_map(|t| Some((t, t.track(attribute)?)))
        .last()?;
    let Value::Bed(index) = sample(track, timeline.period, set.ticks(&timeline.clock, clock()))
    else {
        return None;
    };
    timeline.beds.get(index as usize).map(read)
}

/// 维度的床规则叠上包里的时间线。 / Layer timeline bed rules over the dimension defaults.
pub(crate) fn bed_rule(
    dimension: &DimensionFacts,
    straw: bool,
    clock: impl FnOnce() -> i64,
) -> mc_bamboo_data::dimension::BedRule {
    bed_frame(dimension, straw, clock, |frame| frame.rule).unwrap_or(if straw {
        dimension.attributes.straw_bed_rule
    } else {
        dimension.attributes.bed_rule
    })
}

/// 官方 `EnvironmentAttributeSystem` 里时间线那几层：按维度类型 `timelines` 的顺序，每条时间线上
/// 这个属性的轨道按时钟刻采样，再用轨道的修饰叠到上一层的值上。
///
/// The timeline layers of the official `EnvironmentAttributeSystem`: in the order of the dimension
/// type's `timelines`, each timeline's track for the attribute is sampled at the clock tick and
/// applied to the previous value with the track's modifier.
pub fn apply(
    set: &TimelineSet,
    type_key: &str,
    attribute: Attribute,
    base: Value,
    clock_ticks: i64,
) -> Value {
    let mut value = base;
    for timeline in set.for_dimension(type_key) {
        if let Some(track) = timeline.track(attribute) {
            let argument = sample(
                track,
                timeline.period,
                set.ticks(&timeline.clock, clock_ticks),
            );
            value = modify(track.modifier, value, argument);
        }
    }
    value
}

/// 一段：`(起点刻, 起点值, 终点刻, 终点值)`。 / One segment: `(from ticks, from, to ticks, to)`.
type Segment<'a, T> = (i64, &'a T, i64, &'a T);

/// 官方 `KeyframeTrackSampler.sample(ticks)`：有周期时先 `Math.floorMod` 折回，找到段后在段首之前
/// 取段首值、段尾之后取段尾值，中间按缓动和插值函数求。
///
/// Official `KeyframeTrackSampler.sample(ticks)`: wrap with `Math.floorMod` when periodic, then
/// before the segment start take the start value, after its end the end value, and in between
/// ease and interpolate.
pub fn sample(track: &Track, period: Option<i32>, ticks: i64) -> Value {
    sample_keys(
        &track.keyframes,
        period,
        ticks,
        track.ease,
        |alpha, a, b| lerp(alpha, *a, *b),
    )
    .unwrap_or(Value::Bool(false))
}

/// 让颜色、音乐和粒子复用相同的分段与缓动规则。
/// Sample colors, music and particles with the same segment selection and easing.
pub fn sample_keys<T: Clone>(
    frames: &[(i32, T)],
    period: Option<i32>,
    ticks: i64,
    easing: Ease,
    interpolate: impl FnOnce(f32, &T, &T) -> T,
) -> Option<T> {
    let ticks = match period {
        Some(period) if period > 0 => ticks.rem_euclid(i64::from(period)),
        _ => ticks,
    };
    let (from_ticks, from, to_ticks, to) = segment_at(frames, period, ticks)?;
    if ticks <= from_ticks {
        return Some(from.clone());
    }
    if ticks >= to_ticks {
        return Some(to.clone());
    }
    let alpha = (ticks - from_ticks) as f32 / (to_ticks - from_ticks) as f32;
    Some(interpolate(ease(easing, alpha), from, to))
}

/// 官方 `bakeSegments` 加 `getSegmentAt`：不先建表，按段的顺序找第一个 `ticks < 段尾` 的段，都不满足
/// 时取最后一段。只有一个关键帧时是首尾相同的一段。有周期时前后各补一段环绕：
/// `(末帧, 末帧刻 - 周期) → (首帧, 首帧刻)`，以及 `(末帧, 末帧刻) → (首帧, 首帧刻 + 周期)`。
///
/// Official `bakeSegments` plus `getSegmentAt`, without building the list: the first segment in
/// order with `ticks < end`, else the last one. A single keyframe is one segment from itself to
/// itself. Periodic tracks get wrap segments before and after.
fn segment_at<T>(frames: &[(i32, T)], period: Option<i32>, ticks: i64) -> Option<Segment<'_, T>> {
    let (&(first_ticks, ref first), &(last_ticks, ref last)) = (frames.first()?, frames.last()?);
    let (first_ticks, last_ticks) = (i64::from(first_ticks), i64::from(last_ticks));
    if frames.len() == 1 {
        return Some((first_ticks, first, first_ticks, first));
    }
    let period = period.map(i64::from);
    if let Some(period) = period {
        let segment = (last_ticks - period, last, first_ticks, first);
        if ticks < segment.2 {
            return Some(segment);
        }
    }
    let mut found = None;
    for pair in frames.windows(2) {
        let segment = (
            i64::from(pair[0].0),
            &pair[0].1,
            i64::from(pair[1].0),
            &pair[1].1,
        );
        found = Some(segment);
        if ticks < segment.2 {
            return found;
        }
    }
    if let Some(period) = period {
        return Some((last_ticks, last, first_ticks + period, first));
    }
    found
}

/// 关键帧之间的插值：数值用 `Mth.lerp`（`LerpFunction.ofFloat`，角度的关键帧插值也是它）；带透明度
/// 的数值两个分量各自 `Mth.lerp`；布尔、三态、月相、活动这些不插值的类型是 `ofStep(1)`，在段内
/// 一直取段首值。
///
/// Interpolation between keyframes: numbers use `Mth.lerp` (`LerpFunction.ofFloat`, also the
/// keyframe lerp of angles); float-with-alpha lerps both parts; booleans, tri-states, moon phases
/// and activities are `ofStep(1)` and keep the start value inside a segment.
fn lerp(alpha: f32, from: Value, to: Value) -> Value {
    match (from, to) {
        (Value::Float(a), Value::Float(b)) => Value::Float(crate::sky::lerp(alpha, a, b)),
        (Value::FloatAlpha(a, a_alpha), Value::FloatAlpha(b, b_alpha)) => Value::FloatAlpha(
            crate::sky::lerp(alpha, a, b),
            crate::sky::lerp(alpha, a_alpha, b_alpha),
        ),
        _ if alpha >= 1.0 => to,
        _ => from,
    }
}

/// 官方各 `AttributeModifier.apply(上一层的值, 参数)`。
///
/// The official `AttributeModifier.apply(previous value, argument)`.
pub fn modify(modifier: Modifier, base: Value, argument: Value) -> Value {
    match (modifier, base, argument) {
        (Modifier::Override, _, argument) => argument,
        (_, Value::Bool(a), Value::Bool(b)) => Value::Bool(match modifier {
            Modifier::And => a && b,
            Modifier::Nand => !(a && b),
            Modifier::Or => a || b,
            Modifier::Nor => !(a || b),
            Modifier::Xor => a ^ b,
            Modifier::Xnor => a == b,
            _ => a,
        }),
        (Modifier::AlphaBlend, Value::Float(a), Value::FloatAlpha(value, alpha)) => {
            Value::Float(crate::sky::lerp(alpha, a, value))
        }
        (_, Value::Float(a), Value::Float(b)) => Value::Float(match modifier {
            Modifier::Add => a + b,
            Modifier::Subtract => a - b,
            Modifier::Multiply => a * b,
            Modifier::Minimum => java_min(a, b),
            Modifier::Maximum => java_max(a, b),
            _ => a,
        }),
        _ => base,
    }
}

/// `Math.min(float, float)`：NaN 优先，`-0.0` 小于 `0.0`。
/// `Math.min(float, float)`: NaN wins and `-0.0` is below `0.0`.
fn java_min(a: f32, b: f32) -> f32 {
    if a.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 && b.is_sign_negative() {
        return b;
    }
    if a <= b { a } else { b }
}

/// `Math.max(float, float)`：NaN 优先，`0.0` 大于 `-0.0`。
/// `Math.max(float, float)`: NaN wins and `0.0` is above `-0.0`.
fn java_max(a: f32, b: f32) -> f32 {
    if a.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 && a.is_sign_negative() {
        return b;
    }
    if a >= b { a } else { b }
}

/// 官方 `EasingType.apply`：`constant` 恒为 0，`linear` 原样，具名缓动是 `net.minecraft.util.Ease`
/// 里的同名函数，`cubic_bezier` 是三次贝塞尔。
///
/// Official `EasingType.apply`: `constant` is always 0, `linear` is the identity, named easings are
/// the functions of `net.minecraft.util.Ease`, and `cubic_bezier` is a cubic Bézier curve.
pub fn ease(ease: Ease, x: f32) -> f32 {
    match ease {
        Ease::Constant => 0.0,
        Ease::Linear => x,
        Ease::Bezier(controls) => crate::sky::cubic_bezier(controls, x),
        Ease::Named(index) => named(index, x),
    }
}

fn square(x: f32) -> f32 {
    x * x
}

fn cube(x: f32) -> f32 {
    x * x * x
}

/// `Math.pow(2, exponent)`。
fn pow2(exponent: f64) -> f64 {
    2.0_f64.powf(exponent)
}

/// 一个具名缓动，下标对应 [`mc_bamboo_data::timeline::EASE_NAMES`]。
/// One named easing, indexed like [`mc_bamboo_data::timeline::EASE_NAMES`].
fn named(index: u8, x: f32) -> f32 {
    use mc_bamboo_core::mth;
    const ELASTIC: f64 = 2.094_395_160_675_049;
    const IN_OUT_ELASTIC: f64 = 1.396_263_480_186_462_4;
    let xd = f64::from(x);
    match index {
        // in_back
        0 => square(x) * (2.70158 * x - 1.70158),
        // in_bounce
        1 => 1.0 - out_bounce(1.0 - x),
        // in_circ
        2 => (-(f64::from(1.0 - x * x).sqrt())) as f32 + 1.0,
        // in_cubic
        3 => cube(x),
        // in_elastic
        4 => {
            if x == 0.0 {
                0.0
            } else if x == 1.0 {
                1.0
            } else {
                (-pow2(10.0 * xd - 10.0) * ((xd * 10.0 - 10.75) * ELASTIC).sin()) as f32
            }
        }
        // in_expo
        5 => {
            if x == 0.0 {
                0.0
            } else {
                pow2(10.0 * xd - 10.0) as f32
            }
        }
        // in_quad
        6 => x * x,
        // in_quart
        7 => square(square(x)),
        // in_quint
        8 => square(square(x)) * x,
        // in_sine
        9 => 1.0 - mth::cos(f64::from(x * 1.570_796_4)),
        // in_out_back
        10 => {
            if x < 0.5 {
                4.0 * x * x * (7.189_819 * x - 2.594_909_4) / 2.0
            } else {
                let y = 2.0 * x - 2.0;
                (y * y * (3.594_909_4 * y + 2.594_909_4) + 2.0) / 2.0
            }
        }
        // in_out_bounce
        11 => {
            if x < 0.5 {
                (1.0 - out_bounce(1.0 - 2.0 * x)) / 2.0
            } else {
                (1.0 + out_bounce(2.0 * x - 1.0)) / 2.0
            }
        }
        // in_out_circ
        12 => {
            if x < 0.5 {
                ((1.0 - (1.0 - (2.0 * xd).powf(2.0)).sqrt()) / 2.0) as f32
            } else {
                (((1.0 - (-2.0 * xd + 2.0).powf(2.0)).sqrt() + 1.0) / 2.0) as f32
            }
        }
        // in_out_cubic
        13 => {
            if x < 0.5 {
                4.0 * cube(x)
            } else {
                (1.0 - (-2.0 * xd + 2.0).powf(3.0) / 2.0) as f32
            }
        }
        // in_out_elastic
        14 => {
            if x == 0.0 {
                0.0
            } else if x == 1.0 {
                1.0
            } else {
                let wave = ((20.0 * xd - 11.125) * IN_OUT_ELASTIC).sin();
                if x < 0.5 {
                    (-(pow2(20.0 * xd - 10.0) * wave) / 2.0) as f32
                } else {
                    (pow2(-20.0 * xd + 10.0) * wave / 2.0 + 1.0) as f32
                }
            }
        }
        // in_out_expo
        15 => {
            if x < 0.5 {
                if x == 0.0 {
                    0.0
                } else {
                    (pow2(20.0 * xd - 10.0) / 2.0) as f32
                }
            } else if x == 1.0 {
                1.0
            } else {
                ((2.0 - pow2(-20.0 * xd + 10.0)) / 2.0) as f32
            }
        }
        // in_out_quad
        16 => {
            if x < 0.5 {
                2.0 * square(x)
            } else {
                (1.0 - (-2.0 * xd + 2.0).powf(2.0) / 2.0) as f32
            }
        }
        // in_out_quart
        17 => {
            if x < 0.5 {
                8.0 * square(square(x))
            } else {
                (1.0 - (-2.0 * xd + 2.0).powf(4.0) / 2.0) as f32
            }
        }
        // in_out_quint
        18 => {
            if xd < 0.5 {
                16.0 * x * x * x * x * x
            } else {
                (1.0 - (-2.0 * xd + 2.0).powf(5.0) / 2.0) as f32
            }
        }
        // in_out_sine
        19 => -(mth::cos(f64::from(std::f32::consts::PI * x)) - 1.0) / 2.0,
        // out_back
        20 => 1.0 + 2.70158 * cube(x - 1.0) + 1.70158 * square(x - 1.0),
        // out_bounce
        21 => out_bounce(x),
        // out_circ
        22 => f64::from(1.0 - square(x - 1.0)).sqrt() as f32,
        // out_cubic
        23 => 1.0 - cube(1.0 - x),
        // out_elastic
        24 => {
            if x == 0.0 {
                0.0
            } else if x == 1.0 {
                1.0
            } else {
                (pow2(-10.0 * xd) * ((xd * 10.0 - 0.75) * ELASTIC).sin() + 1.0) as f32
            }
        }
        // out_expo
        25 => {
            if x == 1.0 {
                1.0
            } else {
                1.0 - pow2(-10.0 * xd) as f32
            }
        }
        // out_quad
        26 => 1.0 - square(1.0 - x),
        // out_quart
        27 => 1.0 - square(square(1.0 - x)),
        // out_quint
        28 => 1.0 - (1.0 - xd).powf(5.0) as f32,
        // out_sine
        29 => mth::sin(f64::from(x * 1.570_796_4)),
        _ => x,
    }
}

/// `Ease.outBounce`。
fn out_bounce(x: f32) -> f32 {
    if x < 0.363_636_37 {
        7.5625 * square(x)
    } else if x < 0.727_272_75 {
        7.5625 * square(x - 0.545_454_56) + 0.75
    } else if f64::from(x) < 0.909_090_909_090_909_1 {
        7.5625 * square(x - 0.818_181_8) + 0.9375
    } else {
        7.5625 * square(x - 0.954_545_44) + 0.984_375
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::timeline::{Attribute, Ease, Modifier, Timeline, Track, Value};

    fn track(modifier: Modifier, ease: Ease, keyframes: Vec<(i32, Value)>) -> Track {
        Track {
            attribute: Attribute::SkyLightLevel,
            modifier,
            ease,
            keyframes,
        }
    }

    /// 周期轨道首尾补环绕段，段首之前取段首值，段尾之后取段尾值；没有周期的轨道在两端停住。
    /// Periodic tracks wrap around; tracks without a period hold their ends.
    #[test]
    fn segments_wrap_with_a_period_and_hold_without_one() {
        let frames = vec![(100, Value::Float(0.0)), (200, Value::Float(10.0))];
        let periodic = track(Modifier::Override, Ease::Linear, frames.clone());
        assert_eq!(sample(&periodic, Some(400), 150), Value::Float(5.0));
        // 200 → 500（下一周期的 100）：300 刻里从 10 走到 0。
        // 200 → 500 (100 of the next period): from 10 to 0 over 300 ticks.
        assert_eq!(sample(&periodic, Some(400), 350), Value::Float(5.0));
        // 50 落在补出来的首段 -200 → 100 上。 / 50 falls on the prepended wrap segment.
        let wrap = |ticks: f32| Value::Float(crate::sky::lerp(ticks / 300.0, 10.0, 0.0));
        assert_eq!(sample(&periodic, Some(400), 0), wrap(200.0));
        assert_eq!(sample(&periodic, Some(400), 450), wrap(250.0));
        let open = track(Modifier::Override, Ease::Linear, frames);
        assert_eq!(sample(&open, None, 0), Value::Float(0.0));
        assert_eq!(sample(&open, None, 1_000), Value::Float(10.0));
        let step = track(
            Modifier::Or,
            Ease::Linear,
            vec![(10, Value::Bool(true)), (20, Value::Bool(false))],
        );
        assert_eq!(sample(&step, Some(30), 15), Value::Bool(true));
        assert_eq!(sample(&step, Some(30), 25), Value::Bool(false));
        assert_eq!(sample(&step, Some(30), 5), Value::Bool(false));
        assert_eq!(sample(&step, Some(30), 10), Value::Bool(true));
    }

    /// 修饰按官方的操作数顺序：`subtract` 是上一层减参数，`alpha_blend` 朝参数混；布尔修饰照真值表。
    /// Modifiers keep the official operand order; boolean modifiers follow their truth tables.
    #[test]
    fn modifiers_follow_the_official_operations() {
        assert_eq!(
            modify(Modifier::Subtract, Value::Float(5.0), Value::Float(2.0)),
            Value::Float(3.0)
        );
        assert_eq!(
            modify(
                Modifier::AlphaBlend,
                Value::Float(15.0),
                Value::FloatAlpha(4.0, 0.5)
            ),
            Value::Float(9.5)
        );
        assert_eq!(
            modify(Modifier::Maximum, Value::Float(0.0), Value::Float(-0.0)),
            Value::Float(0.0)
        );
        for (modifier, table) in [
            (Modifier::And, [false, false, false, true]),
            (Modifier::Nand, [true, true, true, false]),
            (Modifier::Or, [false, true, true, true]),
            (Modifier::Nor, [true, false, false, false]),
            (Modifier::Xor, [false, true, true, false]),
            (Modifier::Xnor, [true, false, false, true]),
        ] {
            for (index, expected) in table.into_iter().enumerate() {
                let (a, b) = (index & 2 != 0, index & 1 != 0);
                assert_eq!(
                    modify(modifier, Value::Bool(a), Value::Bool(b)),
                    Value::Bool(expected),
                    "{modifier:?} {a} {b}"
                );
            }
        }
    }

    /// 具名缓动的端点和几个中点值（照 `net.minecraft.util.Ease` 的公式算）。
    /// Named easings at their ends and a few midpoints (from `net.minecraft.util.Ease`).
    #[test]
    fn named_easings_hit_their_ends() {
        for index in 0..30 {
            let start = named(index, 0.0);
            let end = named(index, 1.0);
            assert!(start.abs() < 1e-3, "{index} {start}");
            assert!((end - 1.0).abs() < 1e-3, "{index} {end}");
        }
        assert_eq!(named(6, 0.5), 0.25);
        assert_eq!(named(26, 0.5), 0.75);
        assert_eq!(
            named(21, 0.5),
            7.5625 * (0.5 - 0.545_454_56) * (0.5 - 0.545_454_56) + 0.75
        );
    }

    /// 维度类型的时间线按顺序叠：先 `or` 再 `override`。
    /// A dimension type's timelines apply in order: `or` then `override`.
    #[test]
    fn timelines_layer_in_dimension_order() {
        let timeline = |key: &str, modifier, value| Timeline {
            key: key.to_owned(),
            clock: "minecraft:overworld".to_owned(),
            period: None,
            tracks: vec![Track {
                attribute: Attribute::MonstersBurn,
                modifier,
                ease: Ease::Linear,
                keyframes: vec![(0, Value::Bool(value))],
            }],
            beds: Vec::new(),
            spawns: Vec::new(),
            markers: Vec::new(),
        };
        let set = TimelineSet::new(
            vec![
                timeline("probe:a", Modifier::Or, true),
                timeline("probe:b", Modifier::Override, false),
            ],
            vec![
                ("minecraft:overworld".to_owned(), vec![0, 1]),
                ("minecraft:the_nether".to_owned(), vec![0]),
            ],
        );
        let at = |key| apply(&set, key, Attribute::MonstersBurn, Value::Bool(false), 0);
        assert_eq!(at("minecraft:overworld"), Value::Bool(false));
        assert_eq!(at("minecraft:the_nether"), Value::Bool(true));
        assert_eq!(at("minecraft:the_end"), Value::Bool(false));
    }
}
