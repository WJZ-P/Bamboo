//! Queue world changes like command effects. Islands only read their published view.
use super::*;
use crate::command::{time, world_border};
use crate::global::Global;
use mc_bamboo_data::dimension::DimensionFacts;
pub(crate) enum WorldChange {
    Time(i64),
    Add(i64),
    Rate(f32),
    Pause(bool),
    Weather(u8, i32),
    Center(f64, f64),
    Size(f64, i32),
    Damage(f64, f64),
    Warning(i32, i32),
}
pub(super) fn clock(dim: DimId) -> Result<&'static str, Status> {
    DimensionFacts::of(dim)
        .default_clock
        .ok_or(Status::UNAVAILABLE)
}
impl WorldChange {
    fn validate(&self, dim: DimId) -> Result<(), Status> {
        let valid = match *self {
            Self::Weather(k, t) => {
                if dim != DimId::Overworld {
                    return Err(Status::UNAVAILABLE);
                }
                matches!(
                    k,
                    abi::WEATHER_CLEAR | abi::WEATHER_RAIN | abi::WEATHER_THUNDER
                ) && t > 0
            }
            Self::Center(x, z) => x.abs() <= 29_999_984. && z.abs() <= 29_999_984.,
            Self::Size(s, t) => (1.0..=59_999_968.).contains(&s) && t >= 0,
            Self::Damage(d, b) => {
                (0.0..=1_000_000.).contains(&d) && (0.0..=29_999_984.).contains(&b)
            }
            Self::Warning(b, s) => b >= 0 && s >= 0,
            _ => {
                clock(dim)?;
                match *self {
                    Self::Time(t) => (0..=i64::MAX / 2).contains(&t),
                    Self::Rate(v) => (0.0..=100.).contains(&v),
                    _ => true,
                }
            }
        };
        valid.then_some(()).ok_or(Status::INVALID)
    }

    pub(crate) fn apply(self, global: &mut Global, world: &mut CommandWorld<'_>, dim: DimId) {
        world.with_dim(dim, |r| {
            let now = global.time().0;
            match self {
                Self::Weather(k, t) => {
                    let before = global.state().weather;
                    let w = &mut global.state_mut().weather;
                    w.raining = k != abi::WEATHER_CLEAR;
                    w.thundering = k == abi::WEATHER_THUNDER;
                    w.clear_time = if w.raining { 0 } else { t };
                    w.rain_time = if w.raining { t } else { 0 };
                    w.thunder_time = w.rain_time;
                    world_events::weather(global, before);
                    global.publish(r);
                }
                Self::Time(_) | Self::Add(_) | Self::Rate(_) | Self::Pause(_) => {
                    let Ok(name) = clock(dim) else { return };
                    let Some(c) = global.clock_named_mut(name) else {
                        return;
                    };
                    let before = c.total_ticks;
                    match self {
                        Self::Time(t) => c.set_total_ticks(t),
                        Self::Add(delta) => {
                            c.set_total_ticks(before.saturating_add(delta).clamp(0, i64::MAX / 2))
                        }
                        Self::Rate(rate) => c.set_rate(rate),
                        Self::Pause(v) => c.set_paused(v),
                        _ => unreachable!(),
                    }
                    let after = c.total_ticks;
                    world_events::time(global, dim, before, after);
                    global.publish(r);
                    time::publish(global, r, name)
                }
                _ => {
                    let b = global.world_border_of_mut(dim);
                    let (first, next) = match self {
                        Self::Center(x, z) => (b.set_center(x, z), None),
                        Self::Size(size, 0) => (b.set_size(size), None),
                        Self::Size(size, t) => {
                            (b.lerp_size_between(b.size(), size, t.into(), now), None)
                        }
                        Self::Damage(d, s) => (b.set_damage_per_block(d), Some(b.set_safe_zone(s))),
                        Self::Warning(blocks, seconds) => (
                            b.set_warning_blocks(blocks),
                            Some(b.set_warning_time(seconds)),
                        ),
                        _ => unreachable!(),
                    };
                    world_border::apply(global, r, first);
                    if let Some(event) = next {
                        world_border::apply(global, r, event)
                    }
                }
            }
        });
    }
}
impl Call<'_, '_> {
    pub(super) fn change_world(&mut self, dim: Handle, op: WorldChange) -> Result<(), Status> {
        let dim = self.dimension_region(dim)?.dim;
        op.validate(dim)?;
        self.effects.push(GlobalEffect::PluginWorld(dim, op));
        Ok(())
    }
}
