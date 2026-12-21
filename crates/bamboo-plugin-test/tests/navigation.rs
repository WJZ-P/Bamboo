//! In-process AI plugin: take the real ground path around a two-high wall and return.
use bamboo_plugin::{Api, Plugin, Registrar, Status, abi};
use bamboo_plugin_test::{Mode, Output, Player, World};
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering::SeqCst},
};

static ARRIVED: AtomicU64 = AtomicU64::new(0);
static MOB: AtomicU64 = AtomicU64::new(0);
static TASKS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
// A second plugin may take priority, but never owns Patrol's route or callbacks.
mod override_ai {
    use super::*;
    struct Override(Api);
    impl Plugin for Override {
        fn on_load(r: &Registrar) -> Result<Self, Status> {
            r.command("interrupt", 0, 0)?;
            Ok(Self(r.api()))
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_command(&self, p: u64, _: &str, _: u64) -> Result<(), Status> {
            let id = MOB.load(SeqCst);
            assert_eq!(self.0.stop_navigation(id), Err(Status::REFUSED));
            assert_eq!(self.0.navigation(id)?.state, abi::NAV_IDLE);
            assert_eq!(self.0.goal_count(id)?, 0);
            assert_eq!(self.0.home(id).unwrap_err(), Status::NOT_FOUND);
            self.0.add_goal(id, 0, 1, 42)?;
            self.0.remove_goal(id, 42)?;
            self.0.add_goal(id, 0, 1, 42)?;
            self.0.message(p, "interrupt")
        }
        fn on_task(&self, id: u64, user: u64) -> Result<(), Status> {
            assert_eq!(user, 42);
            TASKS.lock().unwrap().push(99);
            self.0.remove_goal(id, user)
        }
    }
    bamboo_plugin::export_plugin!(Override, static_when = test);
}

struct Patrol(Api);
fn point(x: f64) -> abi::Location {
    abi::Location {
        dimension: 0,
        x,
        y: -60.,
        z: 8.5,
    }
}
impl Plugin for Patrol {
    fn on_load(r: &Registrar) -> Result<Self, Status> {
        r.command("patrol", 0, 0)?;
        Ok(Self(r.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_task(&self, mob: u64, user: u64) -> Result<(), Status> {
        assert_eq!(mob, MOB.load(SeqCst));
        assert!(self.0.goal(mob, user)?.running != 0);
        TASKS.lock().unwrap().push(user);
        if self.0.navigation(mob)?.state == abi::NAV_ARRIVED {
            ARRIVED.store(1, SeqCst);
        }
        if user == 42 && self.0.navigation(mob)?.state == abi::NAV_IDLE {
            self.0.navigate_to(mob, point(13.5), 1.1, 0, 220)?;
        }
        Ok(())
    }
    fn on_command(&self, p: u64, args: &str, _: u64) -> Result<(), Status> {
        let op = args.trim();
        let api = self.0;
        let e = MOB.load(SeqCst);
        match op {
            "spawn" => {
                let cow = api.registry_id(abi::REGISTRY_ENTITY_TYPE, "minecraft:cow")?;
                let h = api.spawn_entity(cow, point(3.5))?;
                MOB.store(h, SeqCst);
                api.set_home(h, point(3.5))?;
            }
            "foreign" => {
                assert_eq!(api.goal_count(e), Err(Status::NOT_OWNED));
                assert_eq!(
                    api.navigate_to(e, point(5.5), 1., 0, 80),
                    Err(Status::NOT_OWNED)
                );
            }
            "start" => {
                assert_eq!(api.goal_count(e)?, 0);
                assert_eq!(api.navigation(e)?.state, abi::NAV_IDLE);
                assert_eq!(
                    api.navigate_to(e, point(11.), f64::NAN, 0, 1),
                    Err(Status::INVALID)
                );
                assert_eq!(api.add_goal(e, 0, 0, 3), Err(Status::INVALID));
                assert!(api.can_navigate_to(e, point(13.5), 0)?);
                api.add_goal(e, 5, 2, 7)?;
                api.add_goal(e, 1, 2, 42)?;
                assert_eq!(api.add_goal(e, 5, 5, 42), Err(Status::REFUSED));
                assert_eq!(api.goal_count(e)?, 2);
                assert_eq!(api.goal(e, 7)?.running, 0);
            }
            "pause" => {
                let n = api.navigation(e)?;
                assert_eq!(n.state, abi::NAV_MOVING);
                let route = (0..n.nodes)
                    .map(|i| api.navigation_node(e, i))
                    .collect::<Result<Vec<_>, _>>()?;
                assert!(
                    route.iter().any(|p| p.x == 8 && !(7..=9).contains(&p.z)),
                    "{route:?}"
                );
                assert_eq!(
                    api.navigation_node(e, n.nodes).unwrap_err(),
                    Status::NOT_FOUND
                );
                api.pause_navigation(e)?;
            }
            "resume" => {
                assert_eq!(api.navigation(e)?.state, abi::NAV_PAUSED);
                api.set_navigation_speed(e, 1.2)?;
                api.resume_navigation(e)?;
            }
            "arrived" => {
                let loc = api.entity_subject(e)?.location;
                assert_eq!(api.navigation(e)?.state, abi::NAV_ARRIVED);
                assert!((loc.x - 13.5).abs() < 1.6 && (loc.z - 8.5).abs() < 1.6);
                api.set_goal_priority(e, 7, 0)?;
                assert_eq!(api.goal(e, 7)?.running, 1);
                api.look_at(e, point(4.5))?;
                api.mob_jump(e)?;
            }
            "home" => {
                api.set_goal_enabled(e, 7, false)?;
                assert_eq!(api.goal(e, 42)?.running, 1);
                assert_eq!(api.home(e)?.x, 3.5);
                api.return_home(e, 1.1, 0, 220)?;
            }
            "interrupted" => {
                assert_eq!(api.navigation(e)?.state, abi::NAV_STOPPED);
                assert_eq!(api.goal(e, 42)?.running, 1);
                api.return_home(e, 1.1, 0, 220)?;
            }
            "stop" => {
                api.stop_navigation(e)?;
                assert_eq!(api.navigation(e)?.state, abi::NAV_STOPPED);
                api.return_home(e, 1.1, 0, 220)?;
            }
            "finish" => {
                let loc = api.entity_subject(e)?.location;
                assert_eq!(api.navigation(e)?.state, abi::NAV_ARRIVED);
                assert!((loc.x - 3.5).abs() < 1.6);
                api.clear_home(e)?;
                assert_eq!(api.home(e).unwrap_err(), Status::NOT_FOUND);
                api.remove_goal(e, 42)?;
                assert_eq!(api.clear_goals(e)?, 1);
                assert_eq!(api.goal_count(e)?, 0);
            }
            "budget" => {
                for _ in 0..16 {
                    api.can_navigate_to(e, point(4.5), 0)?;
                }
                assert_eq!(api.can_navigate_to(e, point(4.5), 0), Err(Status::REFUSED));
            }
            _ => unreachable!(),
        }
        api.message(p, op)
    }
}
bamboo_plugin::export_plugin!(Patrol, static_when = test);
fn command(w: &mut World, p: Player, cmd: &str) {
    assert!(w.command(p, &format!("patrol {cmd}")));
    w.tick(2);
    assert!(
        w.take_output(p)
            .iter()
            .any(|o| matches!(o,Output::SystemMessage{text,..} if text.literal()==Some(cmd))),
        "command {cmd} failed"
    );
}
fn wait_for_arrival(w: &mut World) {
    ARRIVED.store(0, SeqCst);
    for _ in 0..220 {
        w.tick(1);
        if ARRIVED.load(SeqCst) != 0 {
            return;
        }
    }
    panic!("no arrival within the route deadline")
}
#[test]
fn plugin_goal_navigates_and_yields() {
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        TASKS.lock().unwrap().clear();
        let dir = tempfile::tempdir().unwrap();
        let mut b = World::builder().mode(mode);
        unsafe {
            b.register("patrol", dir.path(), bamboo_plugin_v1);
            b.register("override_ai", dir.path(), override_ai::bamboo_plugin_v1);
        }
        let mut w = b.build().unwrap();
        let p = w.join("Alex").unwrap();
        let other = w.join("Other").unwrap();
        assert!(w.move_player(p, [8.5, -60., 4.5], true));
        for z in 7..=9 {
            for y in -60..=-59 {
                assert!(w.set_block([8, y, z], "minecraft:stone"));
            }
        }
        command(&mut w, p, "spawn");
        w.tick(4);
        if mode != Mode::Lockstep {
            command(&mut w, other, "foreign");
        }
        command(&mut w, p, "start");
        w.tick(4);
        command(&mut w, p, "pause");
        w.tick(6);
        command(&mut w, p, "resume");
        wait_for_arrival(&mut w);
        let turns = std::mem::take(&mut *TASKS.lock().unwrap());
        assert!(
            !turns.is_empty() && turns.iter().all(|&n| n == 42),
            "{turns:?}"
        );
        command(&mut w, p, "arrived");
        w.tick(18);
        let turns = std::mem::take(&mut *TASKS.lock().unwrap());
        assert!(turns.len() >= 4 && turns.contains(&7));
        command(&mut w, p, "home");
        w.tick(4);
        assert!(w.command(p, "interrupt"));
        w.tick(5);
        assert!(w.take_output(p).iter().any(
            |o| matches!(o,Output::SystemMessage{text,..} if text.literal()==Some("interrupt"))
        ));
        assert_eq!(
            TASKS.lock().unwrap().iter().filter(|&&t| t == 99).count(),
            1
        );
        command(&mut w, p, "interrupted");
        w.tick(4);
        command(&mut w, p, "stop");
        wait_for_arrival(&mut w);
        command(&mut w, p, "finish");
        TASKS.lock().unwrap().clear();
        w.tick(10);
        assert!(TASKS.lock().unwrap().is_empty());
        command(&mut w, p, "budget");
    }
}
