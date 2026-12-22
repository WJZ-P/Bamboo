//! 密度的上界：从世界顶部往下，哪些行的最终密度必定不大于 0。
//!
//! 主世界的列有 384 行，地表以上大半是空气。那里的密度只有正负号有用，用区间算一遍
//! 上界就能知道是负的，不必真的采样噪声。逐 8 行一带往下看，遇到第一带可能为正的就停；
//! 下面的行照旧成批求值，值逐位不变：求值里只有插值跨格，它的格子按绝对坐标对齐，
//! 少几行顶部不影响下面的格角。
//!
//! Upper bounds on the density: which rows, going down from the top of the world, are certain not
//! to be positive. Most of a 384-row overworld column is air above the surface, where only the sign
//! of the density matters, and interval arithmetic proves it negative without sampling the noise.
//! Bands of 8 rows are checked from the top down until one might be positive; the rows below are
//! sampled as before with identical bits, since interpolation alone crosses cells and its cells are
//! aligned to absolute coordinates.

use std::ops::Range;

use super::{Axis, Context, Sampler, corner_volume, slice_y_volume};
use crate::{
    density::{UnaryOp, unary_range},
    interval::Interval,
    volume::Volume,
};

/// 一次看几行。取插值格子的高度，格角不用重复算。
/// Rows checked at a time: the interpolation cell height.
const BAND: i32 = 8;

/// 插值和 `lerp` 的舍入误差余量，相对区间里最大的绝对值。`f32` 的一次舍入是 6e-8，一格插值
/// 不超过 50 次。
///
/// Allowance for rounding in interpolation and `lerp`, relative to the largest magnitude in the
/// interval. One `f32` rounding is 6e-8 and filling a cell takes fewer than 50.
const ROUNDING: f32 = 1.0e-5;

/// 一个 `cache` 格子在成批求值里见到的体积形状：外面套着的插值格子，和切掉 y 之后的坐标。
/// The shape of volume a `cache` cell sees: the enclosing interpolation cell and the y it is
/// sliced at.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Shape {
    cell: Option<(i32, i32)>,
    y: Option<i32>,
}

/// 求上界时的状态：二维子树照原来的体积真的采样，结果留着给下面的带用。
/// State for one search. Two-dimensional subtrees are really sampled, on the volume the full pass
/// uses, and remembered for the bands below.
struct Search<'a> {
    context: &'a mut Context,
    flat: Vec<(*const Sampler, Volume, Interval)>,
}

impl Sampler {
    /// `volume` 从底往上要求值多少行：再往上的行，值必定不大于 0。
    ///
    /// 只有 [`Self::height_is_free`] 时才能少求几行。
    ///
    /// How many rows of `volume`, from the bottom, need sampling: every row above is certain not to
    /// be positive. Dropping rows is only allowed when [`Self::height_is_free`].
    pub(crate) fn positive_rows(&self, context: &mut Context, volume: &Volume) -> i32 {
        let mut search = Search {
            context,
            flat: Vec::new(),
        };
        let mut rows = volume.size_y;
        while rows > 0 {
            let from = (rows - 1) / BAND * BAND;
            let band = Volume {
                size_y: rows - from,
                min_y: volume.block_y(from),
                ..*volume
            };
            if search.may_be_positive(self, &band) {
                break;
            }
            rows = from;
        }
        rows
    }

    /// `volume` 里值可能为正的行都在这一段里。
    ///
    /// 起点落在里面每一种插值格子的边界上：格子里沿 y 的插值是从格底逐次累加的，从半格开始
    /// 会差最后一位。
    ///
    /// Every row of `volume` that may be positive lies in this window. It starts on a boundary of
    /// every interpolation cell inside: interpolation accumulates upwards from the cell floor, so
    /// starting mid-cell would change the last bit.
    pub(crate) fn positive_window(&self, context: &mut Context, volume: &Volume) -> Range<i32> {
        let end = self.positive_rows(context, volume);
        let mut search = Search {
            context,
            flat: Vec::new(),
        };
        let mut start = 0;
        while start + BAND < end {
            let band = Volume {
                size_y: BAND,
                min_y: volume.block_y(start),
                ..*volume
            };
            if search.may_be_positive(self, &band) {
                break;
            }
            start += BAND;
        }
        while start > 0 && !self.starts_cells(volume.block_y(start)) {
            start -= BAND;
        }
        start..end
    }

    /// `y` 是不是里面每一种插值格子的边界。 / Whether `y` bounds a cell of every interpolation.
    fn starts_cells(&self, y: i32) -> bool {
        let mut heights = Vec::new();
        self.visit(&mut |sampler| {
            if let Self::Interpolated { cell_size_y, .. } = sampler {
                heights.push(*cell_size_y);
            }
        });
        heights.iter().all(|height| y.rem_euclid(*height) == 0)
    }

    /// 求值时会碰到的 `cache` 格子。 / The `cache` cells an evaluation touches.
    pub(crate) fn cache_ids(&self) -> Vec<usize> {
        let mut ids = Vec::new();
        self.visit(&mut |sampler| {
            if let Self::Cached { id, .. } = sampler {
                ids.push(*id);
            }
        });
        ids
    }

    /// 成批求值时改变高度，`others` 之后读到的 `cache` 格子是否不变。
    ///
    /// 格子记住的体积会影响之后的单点求值。`others` 会读的格子都必须切掉了 y、而且始终是
    /// 同一种体积，这样高度不影响它，求上界时提前采样也不影响它。
    ///
    /// Whether sampling this at another height leaves every `cache` cell that `others` read later
    /// unchanged. The volume a cell remembers decides later point lookups, so each cell `others`
    /// read must be sliced in y and always see one volume; then neither the height nor sampling it
    /// early for the bounds matters.
    pub(crate) fn height_is_free<'a>(&self, others: impl IntoIterator<Item = &'a Self>) -> bool {
        let start = Shape {
            cell: None,
            y: None,
        };
        let mut own = Vec::new();
        if !self.cache_shapes(start, &mut own) {
            return false;
        }
        let mut read = Vec::new();
        for other in others {
            other.cache_shapes(start, &mut read);
        }
        own.iter().all(|&(id, shape)| {
            !read.iter().any(|&(other, _)| other == id)
                || (shape.y.is_some()
                    && own.iter().all(|&(same, seen)| same != id || seen == shape))
        })
    }

    /// 列出走得到的 `cache` 格子和它们见到的体积形状。里面有按单点求值的节点时返回 `false`。
    /// List the reachable `cache` cells with the volume shape each sees. Returns `false` when some
    /// node samples its input point by point.
    fn cache_shapes(&self, shape: Shape, out: &mut Vec<(usize, Shape)>) -> bool {
        let shape = match self {
            Self::Cached { id, .. } => {
                out.push((*id, shape));
                shape
            }
            Self::Interpolated {
                cell_size_xz,
                cell_size_y,
                ..
            } => Shape {
                cell: Some((*cell_size_xz, *cell_size_y)),
                ..shape
            },
            Self::SliceY { y, .. } => Shape {
                y: Some(*y),
                ..shape
            },
            // 切掉 x 或 z 的体积不算「同一种」，按没切 y 处理。
            // A volume sliced in x or z is another one; treat it as unsliced in y.
            Self::SliceX { .. } | Self::SliceZ { .. } | Self::SliceXz { .. } => {
                Shape { y: None, ..shape }
            }
            _ => shape,
        };
        let mut volumes = !matches!(self, Self::FindTopSurface { .. });
        self.children(&mut |child| volumes &= child.cache_shapes(shape, out));
        volumes
    }

    fn visit(&self, f: &mut dyn FnMut(&Self)) {
        f(self);
        self.children(&mut |child| child.visit(f));
    }

    /// 直接的子采样器。 / The direct children.
    fn children(&self, f: &mut dyn FnMut(&Self)) {
        match self {
            Self::Constant(_)
            | Self::Beardifier
            | Self::Noise { .. }
            | Self::ShiftB { .. }
            | Self::EndIsland { .. }
            | Self::DistanceToPoint { .. }
            | Self::GradientClamped { .. }
            | Self::GradientRepeat { .. }
            | Self::GradientMirroredRepeat { .. } => {}
            Self::Unary { input, .. }
            | Self::RoundInteger { input, .. }
            | Self::Clamp { input, .. }
            | Self::RangeChoiceConst { input, .. }
            | Self::BlendDensity(input)
            | Self::ConstAdd { left: input, .. }
            | Self::ConstSub { right: input, .. }
            | Self::ConstMul { left: input, .. }
            | Self::ConstDiv { right: input, .. }
            | Self::ConstMin { left: input, .. }
            | Self::ConstMax { left: input, .. }
            | Self::PowConstBase {
                exponent: input, ..
            }
            | Self::PowConstExponent { base: input, .. }
            | Self::Interpolated { input, .. }
            | Self::SliceX { input, .. }
            | Self::SliceY { input, .. }
            | Self::SliceZ { input, .. }
            | Self::SliceXz { input, .. } => f(input),
            Self::Cached { input, .. } => f(input),
            Self::Round {
                input: left,
                multiple: right,
                ..
            }
            | Self::Add { left, right }
            | Self::Sub { left, right }
            | Self::Mul { left, right }
            | Self::Div { left, right }
            | Self::Min { left, right, .. }
            | Self::Max { left, right, .. }
            | Self::Pow {
                base: left,
                exponent: right,
            }
            | Self::LerpConstFirst {
                alpha: left,
                second: right,
                ..
            }
            | Self::LerpConstSecond {
                alpha: left,
                first: right,
                ..
            }
            | Self::ShiftedXz {
                shift_x: left,
                shift_z: right,
                ..
            }
            | Self::FindTopSurface {
                density: left,
                upper_bound: right,
                ..
            } => {
                f(left);
                f(right);
            }
            Self::Lerp {
                alpha: first,
                first: second,
                second: third,
            }
            | Self::RangeChoice {
                input: first,
                when_in_range: second,
                when_out_of_range: third,
                ..
            }
            | Self::IntervalSelectSingle {
                input: first,
                if_below: second,
                if_above: third,
                ..
            }
            | Self::ShiftedXyz {
                shift_x: first,
                shift_y: second,
                shift_z: third,
                ..
            } => {
                f(first);
                f(second);
                f(third);
            }
            Self::Spline { coordinates, .. } => coordinates.iter().for_each(f),
            Self::IntervalSelect {
                input, samplers, ..
            } => {
                f(input);
                samplers.iter().for_each(f);
            }
        }
    }
}

impl Search<'_> {
    fn may_be_positive(&mut self, sampler: &Sampler, volume: &Volume) -> bool {
        let range = self.range(sampler, volume);
        range.is_nai() || range.max() > 0.0
    }

    /// `sampler` 在 `volume` 每个点上成批求出来的值都落在这个区间里；估不出来就给无穷。
    /// Every value `sampler` gives on `volume` lies in this interval; infinite when unknown.
    fn range(&mut self, sampler: &Sampler, volume: &Volume) -> Interval {
        match sampler {
            Sampler::Constant(value) => Interval::of_exact(*value),
            Sampler::Beardifier => {
                if self.context.beardifier_misses(volume) {
                    Interval::of_exact(0.0)
                } else {
                    Interval::INFINITE
                }
            }
            Sampler::Noise { noise, .. }
            | Sampler::ShiftedXz { noise, .. }
            | Sampler::ShiftedXyz { noise, .. } => Interval::of_symmetric(noise.magnitude()),
            Sampler::GradientClamped { axis, .. } => {
                let (first, last) = match axis {
                    Axis::X => (volume.min_x, volume.block_x(volume.size_x - 1)),
                    Axis::Y => (volume.min_y, volume.block_y(volume.size_y - 1)),
                    Axis::Z => (volume.min_z, volume.block_z(volume.size_z - 1)),
                };
                Interval::encapsulating_values(sampler.gradient(first), sampler.gradient(last))
            }
            Sampler::Unary { op, input, .. } => match op {
                UnaryOp::Abs
                | UnaryOp::Square
                | UnaryOp::Cube
                | UnaryOp::HalfNegative
                | UnaryOp::QuarterNegative
                | UnaryOp::Negate
                | UnaryOp::Squeeze => widen(unary_range(*op, self.range(input, volume))),
                _ => Interval::INFINITE,
            },
            Sampler::Add { left, right } => {
                Interval::add_of(self.range(left, volume), self.range(right, volume))
            }
            Sampler::ConstAdd { left, right } => {
                Interval::add_of(self.range(left, volume), Interval::of_exact(*right))
            }
            Sampler::Sub { left, right } => {
                Interval::sub_of(self.range(left, volume), self.range(right, volume))
            }
            Sampler::ConstSub { left, right } => {
                Interval::sub_of(Interval::of_exact(*left), self.range(right, volume))
            }
            Sampler::Mul { left, right } => {
                Interval::mul_of(self.range(left, volume), self.range(right, volume))
            }
            Sampler::ConstMul { left, right } => {
                Interval::mul_of(self.range(left, volume), Interval::of_exact(*right))
            }
            Sampler::Min { left, right, .. } => {
                Interval::min_of(self.range(left, volume), self.range(right, volume))
            }
            Sampler::ConstMin { left, right } => {
                Interval::min_of(self.range(left, volume), Interval::of_exact(*right))
            }
            Sampler::Max { left, right, .. } => {
                Interval::max_of(self.range(left, volume), self.range(right, volume))
            }
            Sampler::ConstMax { left, right } => {
                Interval::max_of(self.range(left, volume), Interval::of_exact(*right))
            }
            Sampler::LerpConstFirst {
                alpha,
                first,
                second,
            } => {
                let alpha = self.range(alpha, volume);
                let second = self.range(second, volume);
                lerp(alpha, Interval::of_exact(*first), second)
            }
            Sampler::LerpConstSecond {
                alpha,
                first,
                second,
            } => {
                let alpha = self.range(alpha, volume);
                let first = self.range(first, volume);
                lerp(alpha, first, Interval::of_exact(*second))
            }
            Sampler::Lerp {
                alpha,
                first,
                second,
            } => {
                let alpha = self.range(alpha, volume);
                let first = self.range(first, volume);
                lerp(alpha, first, self.range(second, volume))
            }
            Sampler::Clamp { input, min, max } if min <= max => {
                Interval::clamp(self.range(input, volume), *min, *max)
            }
            Sampler::RangeChoiceConst {
                input,
                min_inclusive,
                max_exclusive,
                when_in_range,
                when_out_of_range,
            } => match side(self.range(input, volume), *min_inclusive, *max_exclusive) {
                Some(true) => Interval::of_exact(*when_in_range),
                Some(false) => Interval::of_exact(*when_out_of_range),
                None => Interval::encapsulating_values(*when_in_range, *when_out_of_range),
            },
            Sampler::RangeChoice {
                input,
                min_inclusive,
                max_exclusive,
                when_in_range,
                when_out_of_range,
            } => match side(self.range(input, volume), *min_inclusive, *max_exclusive) {
                Some(true) => self.range(when_in_range, volume),
                Some(false) => self.range(when_out_of_range, volume),
                None => either(
                    self.range(when_in_range, volume),
                    self.range(when_out_of_range, volume),
                ),
            },
            Sampler::IntervalSelectSingle {
                if_below, if_above, ..
            } => either(self.range(if_below, volume), self.range(if_above, volume)),
            Sampler::IntervalSelect { samplers, .. } => samplers
                .iter()
                .map(|sampler| self.range(sampler, volume))
                .reduce(either)
                .unwrap_or(Interval::NaI),
            Sampler::Cached { input, .. } => self.range(input, volume),
            Sampler::BlendDensity(input) => self.range(input, volume),
            Sampler::Interpolated {
                input,
                cell_size_xz,
                cell_size_y,
            } if (volume.step_x, volume.step_y, volume.step_z) == (1, 1, 1) => {
                widen(self.range(input, &corner_volume(volume, *cell_size_xz, *cell_size_y)))
            }
            Sampler::SliceY { input, y } => self.flat(input, &slice_y_volume(volume, *y)),
            _ => Interval::INFINITE,
        }
    }

    /// 切掉 y 的子树只有几十个点，直接采样。
    /// A subtree sliced in y has only a few dozen points: sample it.
    fn flat(&mut self, sampler: &Sampler, slice: &Volume) -> Interval {
        let key = std::ptr::from_ref(sampler);
        if let Some((.., range)) = self
            .flat
            .iter()
            .find(|(node, volume, _)| *node == key && volume == slice)
        {
            return *range;
        }
        let mut values = self.context.acquire(slice.len());
        sampler.sample_volume(self.context, &mut values, slice);
        let mut range = Interval::of_exact(values[0]);
        for &value in &values {
            range = if value.is_nan() {
                Interval::NaI
            } else {
                either(range, Interval::of_exact(value))
            };
        }
        self.context.release(values);
        self.flat.push((key, *slice, range));
        range
    }
}

/// 两个区间的并。 / The union of two intervals.
fn either(first: Interval, second: Interval) -> Interval {
    if first.is_nai() || second.is_nai() {
        Interval::NaI
    } else {
        Interval::encapsulating_all(&[first, second])
    }
}

/// `range_choice` 的输入整段在范围里（`true`）、整段在外（`false`），或者说不准。
/// Whether a `range_choice` input is entirely inside (`true`), entirely outside, or unknown.
fn side(input: Interval, min_inclusive: f32, max_exclusive: f32) -> Option<bool> {
    if input.min() >= min_inclusive && input.max() < max_exclusive {
        Some(true)
    } else if input.max() < min_inclusive || input.min() >= max_exclusive {
        Some(false)
    } else {
        None
    }
}

fn lerp(alpha: Interval, first: Interval, second: Interval) -> Interval {
    let finite = |range: Interval| range.min().is_finite() && range.max().is_finite();
    if finite(alpha) && finite(first) && finite(second) {
        widen(Interval::lerp(alpha, first, second))
    } else {
        Interval::INFINITE
    }
}

fn widen(range: Interval) -> Interval {
    if range.is_nai() {
        return range;
    }
    let slack = range.min().abs().max(range.max().abs()) * ROUNDING;
    Interval::add_of(range, Interval::of_symmetric(slack))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Worldgen, chunk::Generator};

    /// 留下的行逐位相同，丢掉的行都不为正；主世界真的丢掉了一截。
    /// Kept rows are bit-identical and dropped rows are never positive, and the overworld really
    /// drops some.
    #[test]
    fn dropped_rows_are_never_positive_and_kept_rows_keep_their_bits() {
        let data = Worldgen::shared().unwrap();
        let generator = Generator::new(data, 20_261_116).unwrap();
        let density = &generator.samplers().final_density;
        let mut dropped = 0;
        for step in 0..16 {
            let volume = Volume::blocks((16, 384, 16), (step * 592, -64, step * step * 176));
            let mut full = vec![0.0; volume.len()];
            density.sample_volume(&mut Context::new(64), &mut full, &volume);
            let mut context = Context::new(64);
            let rows = density.positive_rows(&mut context, &volume);
            let trimmed = Volume {
                size_y: rows,
                ..volume
            };
            let mut kept = vec![0.0; trimmed.len()];
            density.sample_volume(&mut context, &mut kept, &trimmed);
            for (column, kept) in full.chunks(384).zip(kept.chunks(rows as usize)) {
                let (low, high) = column.split_at(rows as usize);
                assert!(
                    low.iter()
                        .map(|v| v.to_bits())
                        .eq(kept.iter().map(|v| v.to_bits()))
                );
                assert!(high.iter().all(|&value| value <= 0.0));
            }
            dropped += 384 - rows;
        }
        assert!(dropped > 16 * 100, "{dropped}");
    }

    /// 任何一种噪声的值都不超过 [`crate::noise::Noise::magnitude`]。
    /// No noise value exceeds [`crate::noise::Noise::magnitude`].
    #[test]
    fn noise_values_stay_within_their_magnitude() {
        let data = Worldgen::shared().unwrap();
        let generator = Generator::new(data, 5).unwrap();
        let mut seen = 0;
        generator.samplers().final_density.visit(&mut |sampler| {
            let Sampler::Noise {
                noise,
                xz_scale,
                y_scale,
            } = sampler
            else {
                return;
            };
            seen += 1;
            let limit = noise.magnitude();
            for step in 0..4 {
                let volume = Volume::new(
                    (16, 48, 16),
                    (step * 9_001 - 14_000, -64, step * 7_777),
                    (3, 8, 5),
                );
                let mut out = vec![0.0; volume.len()];
                noise.add_to_volume(&mut out, &volume, *xz_scale, *y_scale, 1.0);
                assert!(out.iter().all(|value| value.abs() <= limit));
            }
        });
        assert!(seen > 10);
    }
}
