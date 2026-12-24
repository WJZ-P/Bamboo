//! 排任务的上限、关服后的拒绝，以及没能执行的任务说得出原因。
//! The cap on waiting tasks, refusals during shutdown, and why a task never ran.
use bamboo_plugin::{Api, Plugin, Registrar, Status, abi};
use bamboo_plugin_test::{Mode, World};
use mc_bamboo_plugin::{PENDING_TASKS, RetireReason, retire_reason};
use std::sync::{
    Mutex,
    atomic::{AtomicU32, Ordering::SeqCst},
};

static RAN: AtomicU32 = AtomicU32::new(0);
static ACCEPTED: AtomicU32 = AtomicU32::new(0);
static MISSED: Mutex<Vec<(u64, Option<RetireReason>)>> = Mutex::new(Vec::new());
static CLOSING: Mutex<Vec<Status>> = Mutex::new(Vec::new());

const FAR: abi::Location = abi::Location {
    dimension: 0,
    x: 4000.,
    y: 200.,
    z: 4000.,
};

struct Tasks(Api);
impl Tasks {
    fn every_way(&self, user: u64) -> [Result<(), Status>; 5] {
        let api = self.0;
        [
            api.run_global(3, user),
            api.run_at(0, 0, 0, 3, user),
            api.run_on_player(abi::Uuid::default(), 3, user),
            api.run_on_entity(abi::Uuid::default(), 3, user),
            api.run_exclusive(3, user),
        ]
    }
}
impl Plugin for Tasks {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("tasks", 0, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_disable(&self) -> Status {
        let plan = abi::TaskPlan {
            kind: abi::TASK_GLOBAL,
            ..Default::default()
        };
        let mut told: Vec<_> = self
            .every_way(0)
            .into_iter()
            .filter_map(Result::err)
            .collect();
        told.extend(self.0.schedule(plan, 0).err());
        *CLOSING.lock().unwrap() = told;
        Status::OK
    }
    fn on_command(&self, player: u64, step: &str, _: u64) -> Result<(), Status> {
        let api = self.0;
        match step {
            "flood" => {
                let mut accepted = 0;
                loop {
                    // 五种接口合着算一份。 / The five calls share one allowance.
                    match self.every_way(0)[accepted % 5] {
                        Ok(()) => accepted += 1,
                        Err(status) => {
                            ACCEPTED.store(accepted as u32, SeqCst);
                            return Err(status);
                        }
                    }
                }
            }
            "miss" => {
                assert_eq!(retire_reason(), None);
                api.run_at(0, 5000, 5000, 1, 1)?;
                api.run_on_player(abi::Uuid { high: 7, low: 7 }, 1, 2)?;
                api.run_on_entity(abi::Uuid { high: 7, low: 7 }, 1, 6)?;
                api.request_teleport(player, FAR, 0., 0., 4)?;
                api.request_teleport(player, FAR, 0., 0., 0)
            }
            _ => api.request_teleport(player, FAR, 0., 0., 2),
        }
    }
    fn on_task(&self, _: u64, _: u64) -> Result<(), Status> {
        RAN.fetch_add(1, SeqCst);
        assert_eq!(retire_reason(), None);
        Ok(())
    }
    fn on_retired(&self, user: u64) -> Result<(), Status> {
        RAN.fetch_add(1, SeqCst);
        if user != 0 {
            MISSED.lock().unwrap().push((user, retire_reason()));
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Tasks, static_when = test);

#[test]
fn waiting_tasks_are_capped_and_missed_ones_say_why() {
    let root = tempfile::tempdir().unwrap();
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        let mut b = World::builder().mode(mode);
        unsafe { b.register("tasks", root.path(), bamboo_plugin_v1) };
        let mut w = b.build().unwrap();
        let player = w.join("Alex").unwrap();
        w.tick(3);
        for _ in 0..2 {
            RAN.store(0, SeqCst);
            assert!(w.command(player, "tasks flood"));
            w.tick(2);
            let accepted = ACCEPTED.swap(0, SeqCst);
            // `every_way` 每轮排五件，一直排到名额用完。
            // `every_way` submits five each round until the allowance is gone.
            assert!(accepted > 0);
            w.tick(8);
            // 跑完就还名额，第二轮又能排满。 / Running gives the allowance back for round two.
            assert_eq!(RAN.load(SeqCst) as usize, PENDING_TASKS, "{mode:?}");
        }
        MISSED.lock().unwrap().clear();
        assert!(w.command(player, "tasks miss"));
        w.tick(5);
        let mut missed = std::mem::take(&mut *MISSED.lock().unwrap());
        missed.sort_by_key(|entry| entry.0);
        assert_eq!(
            missed,
            [
                (1, Some(RetireReason::NotLoaded)),
                (2, Some(RetireReason::Offline)),
                (4, Some(RetireReason::Replaced)),
                (6, Some(RetireReason::Gone)),
            ],
            "{mode:?}"
        );
        assert!(w.command(player, "tasks leave"));
        w.tick(1);
        w.leave(player);
        w.tick(5);
        let missed = std::mem::take(&mut *MISSED.lock().unwrap());
        assert!(
            missed.contains(&(2, Some(RetireReason::Offline))),
            "{mode:?} {missed:?}"
        );
        drop(w);
        assert_eq!(*CLOSING.lock().unwrap(), [Status::NO_CONTEXT; 6]);
    }
}
