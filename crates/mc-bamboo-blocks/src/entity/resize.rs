//! 生物尺寸增大时，按官方规则在旧碰撞箱附近寻找空位。
//!
//! Vanilla free-position search near the old bounding box after an entity grows.

use mc_bamboo_core::{Aabb, Axis, Vec3, mth};

use super::{Entity, ctx::BlockView};
use crate::CollisionContext;

/// 载具移除时在乘客碰撞盒内找最近的无碰撞落点。
/// Find the nearest free dismount inside the passenger box when the vehicle is removed.
pub fn removed_vehicle_landing(
    view: &dyn BlockView,
    context: CollisionContext,
    feet: Vec3,
    (width, height): (f64, f64),
) -> Vec3 {
    if width > 4.0 || height > 4.0 {
        return feet;
    }
    let offset = Vec3::new(0.0, height / 2.0, 0.0);
    let center = feet.add(offset);
    find_free_position(
        view,
        context,
        of_size(center, width, height, width),
        center,
        [width, height, width],
    )
    .map_or(feet, |free| free.add(Vec3::new(0.0, -height / 2.0, 0.0)))
}

/// `Entity.fudgePositionAfterSizeChange`：先尝试新尺寸，宽高同时增大时再尝试保留旧高度。
///
/// `Entity.fudgePositionAfterSizeChange`: try the new size first and retry at the old
/// height if both dimensions grew.
pub(super) fn fudge_position(
    view: &dyn BlockView,
    entity: &Entity,
    (old_width, old_height): (f32, f32),
) -> Option<Vec3> {
    let (width, height) = entity.dimensions;
    let old_half_height = f64::from(old_height) / 2.0;
    let center = entity.position.add(Vec3::new(0.0, old_half_height, 0.0));
    let width_delta = f64::from((width - old_width).max(0.0)) + 1.0e-6;
    let height_delta = f64::from((height - old_height).max(0.0)) + 1.0e-6;
    let context = entity.collision_context();
    let (sx, sy) = (f64::from(width), f64::from(height));
    let allowed = of_size(center, width_delta, height_delta, width_delta);
    if let Some(free) = find_free_position(view, context, allowed, center, [sx, sy, sx]) {
        return Some(free.add(Vec3::new(0.0, -sy / 2.0, 0.0)));
    }
    if width <= old_width || height <= old_height {
        return None;
    }
    let allowed = of_size(center, width_delta, 1.0e-6, width_delta);
    find_free_position(
        view,
        context,
        allowed,
        center,
        [sx, f64::from(old_height), sx],
    )
    .map(|free| free.add(Vec3::new(0.0, -old_half_height + 1.0e-6, 0.0)))
}

/// `AABB.ofSize`。
fn of_size(center: Vec3, x: f64, y: f64, z: f64) -> Aabb {
    Aabb::new(
        center.x - x / 2.0,
        center.y - y / 2.0,
        center.z - z / 2.0,
        center.x + x / 2.0,
        center.y + y / 2.0,
        center.z + z / 2.0,
    )
}

/// `CollisionGetter.findFreePosition`：把边界内的方块碰撞盒各向外扩半个尺寸，从允许的
/// 中心盒里挖掉，再取离首选点最近的点。
///
/// `CollisionGetter.findFreePosition`: inflate in-border block boxes by half the size,
/// cut them from the allowed centres and take the point nearest the preferred one.
pub(crate) fn find_free_position(
    view: &dyn BlockView,
    context: CollisionContext,
    allowed: Aabb,
    preferred: Vec3,
    [sx, sy, sz]: [f64; 3],
) -> Option<Vec3> {
    // `Shapes.create` 对任何一边小于 1e-7 的盒子给空形状。
    // `Shapes.create` yields an empty shape when a side is below 1e-7.
    if [Axis::X, Axis::Y, Axis::Z]
        .into_iter()
        .any(|axis| allowed.max(axis) - allowed.min(axis) < 1.0e-7)
    {
        return None;
    }
    let border = view.world_border();
    let mut solids = Vec::new();
    for (_, shapes) in view.block_collisions(allowed.inflate(sx, sy, sz), context) {
        let Some(bounds) = shapes.iter().copied().reduce(union) else {
            continue;
        };
        if border.is_within_bounds_aabb(bounds) {
            solids.extend(
                shapes
                    .iter()
                    .map(|shape| shape.inflate(sx / 2.0, sy / 2.0, sz / 2.0)),
            );
        }
    }
    closest_free_point(allowed, &solids, preferred)
}

fn union(a: Aabb, b: Aabb) -> Aabb {
    Aabb::new(
        a.min_x.min(b.min_x),
        a.min_y.min(b.min_y),
        a.min_z.min(b.min_z),
        a.max_x.max(b.max_x),
        a.max_y.max(b.max_y),
        a.max_z.max(b.max_z),
    )
}

/// `Shapes.join(allowed, solids, ONLY_FIRST).closestPointTo(point)`：按所有盒子的边把
/// 允许盒切成格子，没被实心盒盖住的格子里取钳制后最近的点。
///
/// `Shapes.join(allowed, solids, ONLY_FIRST).closestPointTo(point)`: cut the allowed
/// box along every box edge and take the nearest clamped point among uncovered cells.
fn closest_free_point(allowed: Aabb, solids: &[Aabb], point: Vec3) -> Option<Vec3> {
    if solids.is_empty() {
        return Some(Vec3::new(
            mth::clamp(point.x, allowed.min_x, allowed.max_x),
            mth::clamp(point.y, allowed.min_y, allowed.max_y),
            mth::clamp(point.z, allowed.min_z, allowed.max_z),
        ));
    }
    let cuts = |axis: Axis| {
        let (low, high) = (allowed.min(axis), allowed.max(axis));
        let mut values = vec![low, high];
        for solid in solids {
            for value in [solid.min(axis), solid.max(axis)] {
                if value > low && value < high {
                    values.push(value);
                }
            }
        }
        values.sort_by(f64::total_cmp);
        values.dedup_by(|next, last| *last >= *next - 1.0e-7);
        values
    };
    let (xs, ys, zs) = (cuts(Axis::X), cuts(Axis::Y), cuts(Axis::Z));
    let (nx, ny, nz) = (xs.len() - 1, ys.len() - 1, zs.len() - 1);
    let count = nx.checked_mul(ny)?.checked_mul(nz)?;
    let mut local = [false; 256];
    let mut large;
    let free = if count <= local.len() {
        &mut local[..count]
    } else {
        large = vec![false; count];
        &mut large[..]
    };
    let index = |x, y, z| (y * nx + x) * nz + z;
    for (y, yr) in ys.windows(2).enumerate() {
        for (x, xr) in xs.windows(2).enumerate() {
            for (z, zr) in zs.windows(2).enumerate() {
                let mid = Vec3::new(
                    (xr[0] + xr[1]) / 2.0,
                    (yr[0] + yr[1]) / 2.0,
                    (zr[0] + zr[1]) / 2.0,
                );
                free[index(x, y, z)] = !solids.iter().any(|solid| {
                    solid.min_x < mid.x
                        && mid.x < solid.max_x
                        && solid.min_y < mid.y
                        && mid.y < solid.max_y
                        && solid.min_z < mid.z
                        && mid.z < solid.max_z
                });
            }
        }
    }

    // 同距时只保留第一个盒子。按 Y、X、Z 找起点，先取整条 Z，再把它沿 X、Y 扩展。
    // Equal distances keep the first box. Scan Y, X, Z and extend each Z strip along X then Y.
    let mut best: Option<(f64, Vec3)> = None;
    for y in 0..ny {
        for x in 0..nx {
            for z in 0..nz {
                if !free[index(x, y, z)] {
                    continue;
                }
                let mut end_z = z + 1;
                while end_z < nz && free[index(x, y, end_z)] {
                    end_z += 1;
                }
                let strip = |x, y| index(x, y, z)..index(x, y, end_z);
                let full = |x, y| free[strip(x, y)].iter().all(|cell| *cell);
                let mut end_x = x + 1;
                while end_x < nx && full(end_x, y) {
                    end_x += 1;
                }
                let mut end_y = y + 1;
                while end_y < ny && (x..end_x).all(|x| full(x, end_y)) {
                    end_y += 1;
                }
                for row in y..end_y {
                    for column in x..end_x {
                        free[strip(column, row)].fill(false);
                    }
                }
                let clamped = Vec3::new(
                    mth::clamp(point.x, xs[x], xs[end_x]),
                    mth::clamp(point.y, ys[y], ys[end_y]),
                    mth::clamp(point.z, zs[z], zs[end_z]),
                );
                let distance = point.distance_to_sqr(clamped);
                if best.is_none_or(|(nearest, _)| distance < nearest) {
                    best = Some((distance, clamped));
                }
            }
        }
    }
    best.map(|(_, clamped)| clamped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hatch_tie_prefers_the_first_merged_box_below_the_obstacle() {
        let allowed = Aabb::new(0., 0., 0., 3., 3., 1.);
        let middle = Aabb::new(1., 1., 0., 2., 2., 1.);
        // 最低一排先沿 X 拼成一个盒子，四条边同距时保留这一排的点。
        // The bottom row merges along X first, winning the four-way tie.
        assert_eq!(
            closest_free_point(allowed, &[middle], Vec3::new(1.5, 1.5, 0.5)),
            Some(Vec3::new(1.5, 1., 0.5))
        );
    }

    #[test]
    fn hatch_search_discards_a_slit_within_the_shape_merge_tolerance() {
        let allowed = Aabb::new(0., 0., 0., 1., 1., 1.);
        let left = Aabb::new(0., 0., 0., 0.5, 1., 1.);
        let point = Vec3::new(0.5, 0.5, 0.5);
        let search = |gap| {
            let right = Aabb::new(0.5 + gap, 0., 0., 1., 1., 1.);
            closest_free_point(allowed, &[left, right], point)
        };
        assert_eq!(search(0.5e-7), None);
        assert_eq!(search(2.0e-7), Some(point));
    }

    #[test]
    fn the_free_spot_search_lifts_the_centre_out_of_the_floor() {
        let allowed = of_size(
            Vec3::new(0.5, 64.0, 0.5),
            0.2 + 1.0e-6,
            0.35 + 1.0e-6,
            0.2 + 1.0e-6,
        );
        let floor = Aabb::new(0.0, 63.0, 0.0, 1.0, 64.0, 1.0).inflate(0.1, 0.175, 0.1);
        let free = closest_free_point(allowed, &[floor], Vec3::new(0.5, 64.0, 0.5)).unwrap();
        assert_eq!(free, Vec3::new(0.5, 64.0 + 0.175, 0.5));
        let buried = Aabb::new(-5.0, 60.0, -5.0, 5.0, 70.0, 5.0);
        assert_eq!(
            closest_free_point(allowed, &[buried], Vec3::new(0.5, 64.0, 0.5)),
            None
        );
    }
}
