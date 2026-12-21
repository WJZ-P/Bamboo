//! Transient controls travel with a mob. They hold no plugin pointers and are never saved.
use super::{Mob, navigation::Navigation};
use crate::entity::{Entity, ctx::BlockView};
use mc_bamboo_core::{BlockPos, Vec3};

#[derive(Clone, Debug, PartialEq)]
pub struct Goal {
    pub owner: usize,
    pub user: u64,
    pub timer: u64,
    pub priority: u8,
    pub interval: u32,
    pub enabled: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Moving,
    Paused,
    Arrived,
    Stuck,
    Stopped,
    Timeout,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Journey {
    pub owner: usize,
    pub goal: Option<u64>,
    pub route: Navigation,
    pub destination: BlockPos,
    pub dimension: u64,
    pub remaining: u32,
    pub reach: i32,
    pub state: Motion,
}
impl Journey {
    pub fn active(&self) -> bool {
        matches!(self.state, Motion::Moving | Motion::Paused)
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Control {
    pub goals: Vec<Goal>,
    pub homes: Vec<(usize, u64, Vec3)>,
    pub journey: Option<Journey>,
}
impl Control {
    pub fn winner(&self) -> Option<&Goal> {
        self.goals
            .iter()
            .filter(|g| g.enabled)
            .min_by_key(|g| (g.priority, g.owner, g.user))
    }
    pub fn reconcile(&mut self) {
        let winner = self.winner().map(|g| (g.owner, g.timer));
        if let Some(j) = &mut self.journey
            && j.active()
            && (j.goal.is_some() && j.goal != winner.map(|x| x.1)
                || winner.is_some_and(|g| g.0 != j.owner))
        {
            j.state = Motion::Stopped;
        }
    }
}

/// Use the same block view, evaluator, clearance and surface rules as native goals.
/// Never enqueue a deferred path request or consume world randomness.
pub fn plan(
    me: &Entity,
    mob: &Mob,
    view: &dyn BlockView,
    target: BlockPos,
    speed: f64,
    reach: i32,
) -> Option<Navigation> {
    let mut nav = mob.navigation.clone();
    nav.stop();
    nav.is_stuck = false;
    nav.has_delayed_recomputation = false;
    nav.max_visited_nodes = nav.max_visited_nodes.clamp(64, 1024);
    nav.max_visited_nodes_multiplier = 1.;
    let mut input = super::living::nav_mob_own(me, mob, view);
    input.follow_range = input.follow_range.min(64.);
    let path = nav.create_path_now(view, &input, target, reach)?;
    if !path.reached || !nav.move_to_path(view, &input, Some(path), speed) {
        return None;
    }
    Some(nav)
}

/// The controller owns movement only while a route is active. Vanilla selectors and
/// navigation are retained, and resume on the following tick.
pub(super) fn advance(me: &mut Entity, mob: &mut Mob, view: &dyn BlockView) -> bool {
    let Some(j) = mob
        .plugin_control
        .as_ref()
        .and_then(|c| c.journey.as_ref())
        .filter(|j| j.active())
    else {
        return false;
    };
    let paused = j.state == Motion::Paused;
    let nav = super::living::nav_mob_own(me, mob, view);
    let j = mob
        .plugin_control
        .as_mut()
        .unwrap()
        .journey
        .as_mut()
        .unwrap();
    if view.dimension().dim.index() as u64 != j.dimension
        || nav.passenger
        || mob.borrowed_own_navigation.is_some()
        || !view.is_loaded(j.destination)
    {
        j.state = Motion::Stopped;
        return false;
    }
    if paused {
        mob.mover.operation = super::control::Operation::Wait;
        return true;
    }
    let next = j.route.tick(view, nav.with_random(&mut me.random));
    j.remaining = j.remaining.saturating_sub(1);
    if j.route.is_done() {
        let d = j.destination;
        let dx = me.position.x - (f64::from(d.x) + 0.5);
        let dz = me.position.z - (f64::from(d.z) + 0.5);
        let close = dx * dx + dz * dz <= (f64::from(j.reach) + 1.0).powi(2)
            && (me.position.y - f64::from(d.y)).abs() <= f64::from(j.reach) + 1.5;
        j.state = if close {
            Motion::Arrived
        } else {
            Motion::Stuck
        };
    } else if j.remaining == 0 {
        j.state = Motion::Timeout;
    } else if let Some((p, speed)) = next {
        mob.mover.set_wanted_position(p.x, p.y, p.z, speed);
    }
    true
}
