//! Plugin paths are planned against the owning island and followed by the mob's move controller.
use super::*;
use mc_bamboo_blocks::entity::mob::{
    Mob, MobType,
    plugin_control::{self, Control, Goal, Journey, Motion},
};
use mc_bamboo_core::Vec3;
use std::sync::atomic::Ordering;

fn supported(m: &Mob) -> Result<(), Status> {
    combat::require_ai(m.mob_type)?;
    if m.no_ai || m.brain.is_some() || matches!(m.mob_type, MobType::EnderDragon | MobType::Wither)
    {
        return Err(Status::REFUSED);
    }
    Ok(())
}
pub(super) fn speed(value: f64) -> Result<(), Status> {
    if !(0.05..=4.).contains(&value) {
        return Err(fail!(INVALID, "speed {value} is not 0.05 to 4"));
    }
    Ok(())
}
pub(super) fn info(j: &Journey) -> abi::NavigationInfo {
    let dest = j.destination;
    let (nodes, next) = j
        .route
        .path
        .as_ref()
        .map_or((0, 0), |p| (p.nodes.len() as u32, p.next_node_index));
    let state = match j.state {
        Motion::Moving => abi::NAV_MOVING,
        Motion::Arrived => abi::NAV_ARRIVED,
        Motion::Stuck => abi::NAV_STUCK,
        Motion::Stopped => abi::NAV_STOPPED,
        Motion::Timeout => abi::NAV_TIMEOUT,
        Motion::Paused => abi::NAV_PAUSED,
    };
    abi::NavigationInfo {
        target: abi::Location {
            dimension: j.dimension,
            x: dest.x as f64 + 0.5,
            y: dest.y as f64,
            z: dest.z as f64 + 0.5,
        },
        speed: j.route.speed_modifier,
        nodes,
        next,
        remaining: j.remaining,
        reach: j.reach,
        state,
    }
}
pub(super) fn goal_mut(
    control: &mut Control,
    owner: usize,
    user: u64,
) -> Result<&mut Goal, Status> {
    control
        .goals
        .iter_mut()
        .find(|g| g.owner == owner && g.user == user)
        .ok_or(Status::NOT_FOUND)
}
pub(super) fn authorize(m: &Mob, owner: usize) -> Result<Option<u64>, Status> {
    supported(m)?;
    let c = m.plugin_control.as_deref();
    if let Some(g) = c.and_then(Control::winner) {
        return if g.owner == owner {
            Ok(Some(g.timer))
        } else {
            Err(Status::REFUSED)
        };
    }
    if c.and_then(|c| c.journey.as_ref())
        .is_some_and(|j| j.active() && j.owner != owner)
    {
        return Err(Status::REFUSED);
    }
    Ok(None)
}
impl Call<'_, '_> {
    pub(super) fn mark_control(&self) {
        if let Some(bridge) = self.local {
            bridge
                .session()
                .controls_used
                .store(true, Ordering::Release)
        }
    }
    pub(super) fn control(&mut self, h: Handle) -> Result<Option<&Control>, Status> {
        let (r, uid) = self.entity_owner(h)?;
        let (_, m) = combat::mob_row(r, uid)?;
        Ok(m.plugin_control.as_deref())
    }
    pub(super) fn edit_control<T>(
        &mut self,
        h: Handle,
        edit: impl FnOnce(&mut Control) -> Result<T, Status>,
    ) -> Result<T, Status> {
        self.mark_control();
        self.mutate_entity(h, |e| {
            let m = combat::live_mob(e)?;
            combat::require_ai(m.mob_type)?;
            let mut ctl = m.plugin_control.take().unwrap_or_default();
            let answer = edit(&mut ctl);
            ctl.reconcile();
            if !ctl.goals.is_empty() || !ctl.homes.is_empty() || ctl.journey.is_some() {
                m.plugin_control = Some(ctl)
            }
            answer
        })
    }
    pub(super) fn route_change(
        &mut self,
        owner: usize,
        h: Handle,
        edit: impl FnOnce(&mut Journey) -> Result<(), Status>,
    ) -> Result<(), Status> {
        self.edit_control(h, |c| {
            let j = c
                .journey
                .as_mut()
                .filter(|j| j.active())
                .ok_or(Status::NOT_FOUND)?;
            if j.owner != owner {
                return Err(Status::REFUSED);
            }
            edit(j)
        })
    }
    pub(super) fn point_for(&mut self, h: Handle, point: abi::Location) -> Result<Vec3, Status> {
        let whole = matches!(self.access, Access::World(_));
        let (r, _) = self.entity_owner(h)?;
        entity_api::valid_position(r, point, whole)
    }
    pub(super) fn plan_route(
        &mut self,
        owner: usize,
        h: Handle,
        point: abi::Location,
        multiplier: f64,
        reach: i32,
        timeout: u32,
    ) -> Result<Option<Journey>, Status> {
        speed(multiplier)?;
        if !(0..=8).contains(&reach) || !(1..=12000).contains(&timeout) {
            return Err(fail!(INVALID, "reach is 0 to 8 and the timeout 1 to 12000"));
        }
        let dest = self.point_for(h, point)?;
        let pos = BlockPos::containing(dest);
        let now = self.now;
        let (r, uid) = self.entity_owner(h)?;
        let (row, m) = combat::mob_row(r, uid)?;
        let goal = authorize(m, owner)?;
        if row.public.vehicle.is_some() || row.public.position.distance_to_sqr(dest) > 64. * 64. {
            return Err(Status::REFUSED);
        }
        let local = r.plugins.as_mut().ok_or(Status::UNAVAILABLE)?;
        if local.searches.0 != now {
            local.searches = (now, 0)
        }
        if local.searches.1 >= 16 {
            return Err(Status::REFUSED);
        }
        local.searches.1 += 1;
        // The world view borrows the region; take a read-only copy for the bounded search.
        let mut e = r.entities.get(uid).ok_or(Status::NOT_OWNED)?;
        let result = entity_api::block_world(r, |world| {
            e.with_mob(|me, m| plugin_control::plan(me, m, world, pos, multiplier, reach))
                .flatten()
        });
        let Some(route) = result else { return Ok(None) };
        let path = route.path.as_ref().ok_or(Status::NOT_FOUND)?;
        for node in &path.nodes {
            let at = BlockPos::new(node.x, node.y, node.z);
            if !r.chunks.is_loaded(at.chunk())
                || r.plugins
                    .as_ref()
                    .and_then(|p| p.owner.as_ref())
                    .is_some_and(|o| !o.owns(at))
            {
                return Err(Status::NOT_OWNED);
            }
        }
        Ok(Some(Journey {
            owner,
            goal,
            destination: path.target,
            dimension: point.dimension,
            route,
            remaining: timeout,
            reach,
            state: Motion::Moving,
        }))
    }
    pub(super) fn attach_goal(
        &mut self,
        owner: usize,
        h: Handle,
        priority: u8,
        interval: u32,
        task: abi::Task,
    ) -> Result<(), Status> {
        let user = task.user;
        let subject = self.subject_by_handle(h)?;
        let hooks = self
            .local
            .ok_or(Status::UNAVAILABLE)?
            .session()
            .hooks
            .clone();
        let (scheduled, timer) = hooks.goal_timer(owner, subject.uuid, interval, task)?;
        let result = self.edit_control(h, |c| {
            if c.goals.len() >= 16 || c.goals.iter().any(|g| g.owner == owner && g.user == user) {
                return Err(Status::REFUSED);
            }
            c.goals.push(Goal {
                owner,
                user,
                priority,
                interval,
                timer,
                enabled: true,
            });
            Ok(())
        });
        if let Err(s) = result {
            hooks.discard_goal_timer(scheduled);
            return Err(s);
        }
        self.schedule(scheduled);
        Ok(())
    }
}
