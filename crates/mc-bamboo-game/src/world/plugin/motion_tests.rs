use super::super::tests::{Harness, frames_with_id};
use crate::movement;
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_core::Vec3;
use mc_bamboo_data::packets::play::clientbound;
use std::{path::Path, sync::Mutex};

struct Motion;
static SEEN: Mutex<Vec<(u16, f32)>> = Mutex::new(Vec::new());
impl Plugin for Motion {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for k in [abi::PLAYER_MOVE, abi::MOVE_BLOCK, abi::MOVE_CHUNK] {
            reg.event(k, abi::NORMAL, false, 0)?;
        }
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let pair = match event.data {
            EventData::PlayerMove(e) => {
                if e.yaw == 45.0 {
                    assert_eq!(e.pitch, 90.0);
                    assert_eq!(e.from.x, e.to.x);
                }
                if e.yaw == 60.0 {
                    assert_eq!(event.set_cancelled(true), Status::OK);
                }
                (abi::PLAYER_MOVE, e.yaw)
            }
            EventData::MoveBlock(_) => (abi::MOVE_BLOCK, 0.0),
            EventData::MoveChunk(_) => (abi::MOVE_CHUNK, 0.0),
            _ => unreachable!(),
        };
        SEEN.lock().unwrap().push(pair);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Motion, static_when = test);

#[test]
fn validated_motion_coalesces_duplicates_and_restores_the_entire_pose() {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let c = h.join_and_settle("Pine");
    let id = c.id;
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("motion", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    c.take_frames();
    let r = h.region();
    let start = r.players[&id].position();
    let near = Vec3::new(start.x + 0.125, start.y, start.z);
    movement::on_move_player(r, id, Some(near), Some((30.0, 0.0)), true, false);
    movement::on_client_tick_end(r, id);
    for _ in 0..2 {
        movement::on_move_player(r, id, None, Some((405.0, 120.0)), true, false);
    }
    movement::on_move_player(r, id, Some(start), Some((60.0, 0.0)), true, false);
    let p = &r.players[&id];
    assert_eq!((p.position(), p.yaw, p.pitch), (near, 45.0, 90.0));
    assert_eq!(p.teleport.awaiting_position, Some(near));
    let ack = p.teleport.latest_id;
    movement::on_accept_teleportation(r, id, ack, near, (31.0, 0.0));
    movement::on_client_tick_end(r, id);
    movement::on_move_player(
        r,
        id,
        Some(Vec3::new(16.5, start.y, start.z)),
        None,
        true,
        false,
    );
    assert_eq!(
        *SEEN.lock().unwrap(),
        [
            (abi::PLAYER_MOVE, 30.0),
            (abi::PLAYER_MOVE, 45.0),
            (abi::PLAYER_MOVE, 60.0),
            (abi::PLAYER_MOVE, 31.0),
            (abi::MOVE_BLOCK, 0.0),
            (abi::MOVE_CHUNK, 0.0)
        ]
    );
    h.tick();
    assert_eq!(
        frames_with_id(&c.take_frames(), clientbound::PLAYER_POSITION).len(),
        1
    );
}

#[test]
fn jump_veto_precedes_impulse_statistics_and_movement() {
    use mc_bamboo_data::registries::custom_stat;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Jump;
    static JUMPS: AtomicUsize = AtomicUsize::new(0);
    impl Plugin for Jump {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.event(abi::PLAYER_JUMP, abi::NORMAL, false, 0)?;
            Ok(Self)
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
            let EventData::PlayerJump(e) = event.data else {
                unreachable!()
            };
            assert_eq!(e.to.y, e.from.y + 0.42);
            if JUMPS.fetch_add(1, Ordering::Relaxed) == 0 {
                assert_eq!(event.set_cancelled(true), Status::OK);
            }
            Ok(())
        }
    }
    bamboo_plugin::export_plugin!(Jump, static_when = test);
    let mut h = Harness::new(2);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("jump", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let id = h.join_and_settle("Maple").id;
    let r = h.region();
    let start = r.players[&id].position();
    let up = Vec3::new(start.x, start.y + 0.42, start.z);
    let stat = crate::stats::Stat::custom(custom_stat::JUMP);
    movement::on_move_player(r, id, Some(start), None, true, false);
    movement::on_client_tick_end(r, id);
    let velocity = r.players[&id].motion.delta;
    movement::on_move_player(r, id, Some(up), None, false, false);
    let p = &r.players[&id];
    assert_eq!(p.position(), start);
    assert_eq!(p.motion.delta, velocity);
    assert_eq!(p.item_use_stats.counter.get(stat), 0);
    assert_eq!(p.teleport.awaiting_position, Some(start));
    let ack = p.teleport.latest_id;
    movement::on_accept_teleportation(r, id, ack, start, (0.0, 0.0));
    movement::on_client_tick_end(r, id);
    movement::on_move_player(r, id, Some(start), None, true, false);
    movement::on_client_tick_end(r, id);
    movement::on_move_player(r, id, Some(up), None, false, false);
    assert_eq!(r.players[&id].position(), up);
    assert_eq!(r.players[&id].item_use_stats.counter.get(stat), 1);
    assert_eq!(JUMPS.load(Ordering::Relaxed), 2);
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
