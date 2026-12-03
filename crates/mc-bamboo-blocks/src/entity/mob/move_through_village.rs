//! 僵尸夜间寻找尚未访问的村庄兴趣点。 / Zombie visits to village points of interest at night.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::poi::POI_TYPES;

use super::{Mob, goals, living, path::Path};
use crate::entity::{Entity, ctx::BlockView};

const VILLAGE: u32 = {
    let mut mask = 0;
    let mut i = 0;
    while i < POI_TYPES.len() {
        if POI_TYPES[i].village {
            mask |= 1 << i;
        }
        i += 1;
    }
    mask
};

/// 当前目的地、待启用的路线和最近访问的兴趣点。 / Destination, pending path and recent visits.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MoveThroughVillage {
    poi: Option<BlockPos>,
    path: Option<Path>,
    visited: Vec<BlockPos>,
}

fn center(pos: BlockPos) -> Vec3 {
    Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.5,
        f64::from(pos.z) + 0.5,
    )
}

impl MoveThroughVillage {
    fn find(&self, view: &dyn BlockView, at: BlockPos) -> Option<BlockPos> {
        view.poi_in_range(at, 10, VILLAGE, 1)
            .into_iter()
            .map(|(_, pos)| pos)
            .find(|pos| !self.visited.contains(pos))
    }

    fn path_to(me: &Entity, mob: &mut Mob, view: &dyn BlockView, pos: BlockPos) -> Option<Path> {
        mob.navigation.flags.can_open_doors = mob.can_break_doors;
        let nav = living::nav_mob(me, mob, view);
        let path = mob.navigation.create_path_now(view, &nav, pos, 0);
        // 官方在搜路后无条件允许开门。 / Vanilla enables opening doors after each search.
        mob.navigation.flags.can_open_doors = true;
        path
    }

    pub(super) fn can_use(&mut self, me: &mut Entity, mob: &mut Mob, view: &dyn BlockView) -> bool {
        let flags = mob.navigation.flags;
        if flags.fly || flags.swim.is_some() || flags.amphibious {
            return false;
        }
        if self.visited.len() > 15 {
            self.visited.remove(0);
        }
        let origin = BlockPos::containing(me.position);
        if view.is_bright_outside() || !view.poi_is_close_to_village(origin, 6) {
            return false;
        }
        let candidate = goals::land_random_pos_weighted(me, mob, view, 15, 7, |at| {
            if !view.poi_is_close_to_village(at, 1) {
                return f64::NEG_INFINITY;
            }
            self.find(view, at).map_or(f64::NEG_INFINITY, |poi| {
                -center(origin).distance_to_sqr(center(poi))
            })
        });
        let Some(poi) = candidate.and_then(|at| self.find(view, BlockPos::containing(at))) else {
            return false;
        };
        self.poi = Some(poi);
        let path = Self::path_to(me, mob, view, poi).or_else(|| {
            let towards = Vec3::new(
                f64::from(poi.x) + 0.5,
                f64::from(poi.y),
                f64::from(poi.z) + 0.5,
            );
            let at = goals::default_random_pos_towards(
                me,
                mob,
                view,
                10,
                7,
                towards,
                std::f32::consts::FRAC_PI_2,
            )?;
            Self::path_to(me, mob, view, BlockPos::containing(at))
        });
        let Some(path) = path else {
            return false;
        };
        let door = path
            .nodes
            .iter()
            .map(|node| BlockPos::new(node.x, node.y, node.z))
            .find(|pos| goals::is_wooden_door(view, pos.above()));
        self.path = if let Some(pos) = door {
            let nav = living::nav_mob(me, mob, view);
            mob.navigation.create_path_now(view, &nav, pos, 0)
        } else {
            Some(path)
        };
        self.path.is_some()
    }

    pub(super) fn can_continue(&self, me: &Entity, mob: &Mob) -> bool {
        let radius = f64::from(mob.dimensions().0 + 4.0);
        !mob.navigation.is_done()
            && self
                .poi
                .is_some_and(|pos| center(pos).distance_to_sqr(me.position) >= radius * radius)
    }

    pub(super) fn start(&mut self, me: &Entity, mob: &mut Mob, view: &dyn BlockView) {
        let nav = living::nav_mob(me, mob, view);
        mob.navigation
            .move_to_path(view, &nav, self.path.take(), 1.0);
    }

    pub(super) fn stop(&mut self, me: &Entity, mob: &Mob) {
        if let Some(pos) = self.poi
            && (mob.navigation.is_done() || center(pos).distance_to_sqr(me.position) < 16.0)
        {
            self.visited.push(pos);
        }
    }
}
