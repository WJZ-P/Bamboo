//! 按圆形半径找人找实体。宿主按方块范围查，有一列不在手里就整个拒绝；这里拆开重查，跳过不在手里的。
//! Finding players and entities within a radius. The host queries boxes and refuses the whole box
//! when one column is not at hand, so this asks again per column and skips those.
use super::{
    error::Result,
    island::{Entity, Island},
    math::LocationExt,
    player::Player,
};
use crate::{Status, abi};
use std::ops::{Deref, DerefMut};

/// 找到的，由近到远。用起来就是一个 `Vec`。 / What was found, nearest first; it acts as a `Vec`.
#[derive(Clone, Debug)]
pub struct Nearby<T> {
    /// 找到的。 / What was found.
    pub found: Vec<T>,
    /// 这么多个区块没加载或在别的岛上，没有看。不是 0 时结果不全。
    /// This many chunks were unloaded or on another island and not searched. The result is
    /// incomplete unless it is 0.
    pub skipped: u32,
}
impl<T> Deref for Nearby<T> {
    type Target = Vec<T>;
    fn deref(&self) -> &Vec<T> {
        &self.found
    }
}
impl<T> DerefMut for Nearby<T> {
    fn deref_mut(&mut self) -> &mut Vec<T> {
        &mut self.found
    }
}
impl<T> IntoIterator for Nearby<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.found.into_iter()
    }
}
/// 半径上限，再大就该按维度分开投任务了。 / The largest radius; split larger searches into tasks.
const WIDEST: f64 = 256.;

/// 半径里的每个区块列分成一块查，`query` 只在整片都在手里时才成。
/// Searches the radius, one box if it is all at hand and otherwise column by column.
fn search<T>(
    island: Island<'_>,
    at: abi::Location,
    radius: f64,
    query: impl Fn(abi::Area) -> Result<Vec<T>, Status>,
) -> Result<(Vec<T>, u32)> {
    if !(0. ..=WIDEST).contains(&radius) {
        return Err(Status::INVALID.into());
    }
    let (low, high) = (
        at.plus([-radius, -radius, -radius]).block(),
        at.plus([radius, radius, radius]).block(),
    );
    let area = |x: [i32; 2], z: [i32; 2], y: [i32; 2]| abi::Area {
        dimension: at.dimension,
        min: abi::BlockPos {
            x: x[0],
            y: y[0],
            z: z[0],
        },
        max: abi::BlockPos {
            x: x[1] + 1,
            y: y[1] + 1,
            z: z[1] + 1,
        },
    };
    let ys = [low.y, high.y];
    match query(area([low.x, high.x], [low.z, high.z], ys)) {
        Err(Status::NOT_OWNED | Status::REFUSED) => {}
        whole => return Ok((whole?, 0)),
    }
    let (mut found, mut skipped) = (Vec::new(), 0);
    for x in low.x >> 4..=high.x >> 4 {
        for z in low.z >> 4..=high.z >> 4 {
            // 角上的区块可能整个在圆外。 / A corner chunk may lie outside the circle.
            let gap = |chunk: i32, at: f64| {
                let edge = f64::from(chunk * 16);
                (edge - at).max(at - edge - 16.).max(0.)
            };
            if gap(x, at.x).hypot(gap(z, at.z)) > radius {
                continue;
            }
            if !island.api().owns_chunk(at.dimension, x, z)? {
                skipped += 1;
                continue;
            }
            let side =
                |chunk: i32, low: i32, high: i32| [low.max(chunk * 16), high.min(chunk * 16 + 15)];
            let (xs, zs) = (side(x, low.x, high.x), side(z, low.z, high.z));
            split(&query, &mut found, area(xs, zs, ys))?;
        }
    }
    Ok((found, skipped))
}
/// 结果太多时沿最长的一边对半分，直到问得过来。
/// Halves the longest side while the results overflow.
fn split<T>(
    query: &impl Fn(abi::Area) -> Result<Vec<T>, Status>,
    found: &mut Vec<T>,
    area: abi::Area,
) -> Result {
    let abi::Area { min, max, .. } = area;
    let sides = [max.x - min.x, max.y - min.y, max.z - min.z];
    let longest = sides[0].max(sides[1]).max(sides[2]);
    match query(area) {
        Err(Status::REFUSED) if longest > 1 => {
            let (mut first, mut second) = (area, area);
            if longest == sides[1] {
                first.max.y = min.y.midpoint(max.y);
                second.min.y = first.max.y;
            } else if longest == sides[0] {
                first.max.x = min.x.midpoint(max.x);
                second.min.x = first.max.x;
            } else {
                first.max.z = min.z.midpoint(max.z);
                second.min.z = first.max.z;
            }
            split(query, found, first)?;
            split(query, found, second)
        }
        rows => {
            found.extend(rows?);
            Ok(())
        }
    }
}
fn nearest<T>(rows: impl IntoIterator<Item = (f64, T)>, radius: f64) -> Vec<T> {
    let mut rows: Vec<_> = rows.into_iter().filter(|row| row.0 <= radius).collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.into_iter().map(|row| row.1).collect()
}

pub(super) fn players<'a>(
    island: Island<'a>,
    at: abi::Location,
    radius: f64,
) -> Result<Nearby<Player<'a>>> {
    let (rows, skipped) = search(island, at, radius, |area| island.api().players_in(area))?;
    let rows = rows.into_iter().filter_map(|handle| {
        let player = Player::new(**island, handle);
        Some((player.location().ok()?.distance(at)?, player))
    });
    Ok(Nearby {
        found: nearest(rows, radius),
        skipped,
    })
}
pub(super) fn entities<'a>(
    island: Island<'a>,
    at: abi::Location,
    radius: f64,
    kind: Option<&str>,
) -> Result<Nearby<Entity<'a>>> {
    let api = island.api();
    let kind = kind
        .map(|kind| api.registry_id(abi::REGISTRY_ENTITY_TYPE, kind))
        .transpose()?;
    let (rows, skipped) = search(island, at, radius, |area| api.entities_in(area, kind))?;
    let rows = rows
        .into_iter()
        .filter_map(|row| Some((row.location.distance(at)?, Entity::new(island, row.entity))));
    Ok(Nearby {
        found: nearest(rows, radius),
        skipped,
    })
}
