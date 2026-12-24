use super::super::tests::Harness;
use super::*;
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use std::sync::Mutex;

static EVENTS: Mutex<Vec<(u16, i32)>> = Mutex::new(Vec::new());
struct Listener(Api);

impl Plugin for Listener {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [
            abi::PLAYER_HURT,
            abi::PLAYER_DEATH,
            abi::MOVE_BLOCK,
            abi::MOVE_CHUNK,
            abi::CHANGE_GAME_MODE,
            abi::PLAYER_RESPAWN,
        ] {
            reg.event(kind, abi::NORMAL, false, 0)?;
        }
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let info = self.0.player(event.player)?;
        assert_eq!(self.0.player_name(event.player)?, "Guest");
        if !matches!(event.data, EventData::PlayerRespawn(_)) {
            assert_eq!(
                self.0.inventory_slot(event.player, 0).err(),
                Some(Status::UNAVAILABLE)
            );
            assert_eq!(
                self.0
                    .read_block(info.dimension, abi::BlockPos::default())
                    .err(),
                Some(Status::UNAVAILABLE)
            );
        }
        let sample = match event.data {
            EventData::MoveBlock(e) => {
                assert_eq!(info.x, e.from.x);
                (abi::MOVE_BLOCK, e.to.x.floor() as i32)
            }
            EventData::MoveChunk(e) => {
                event.set_cancelled(true);
                (abi::MOVE_CHUNK, e.to.x.floor() as i32)
            }
            EventData::ChangeGameMode(e) => {
                event.set_cancelled(true);
                (abi::CHANGE_GAME_MODE, i32::from(e.proposed))
            }
            EventData::PlayerRespawn(e) => {
                event.set_cancelled(true);
                assert!(!event.cancelled());
                assert_eq!(info.x, e.location.x);
                self.0.inventory_slot(event.player, 0)?;
                (abi::PLAYER_RESPAWN, e.location.dimension as i32)
            }
            EventData::PlayerHurt(e) => {
                if e.amount == 3.0 {
                    event.set_cancelled(true);
                    self.0.run_on_player(info.uuid, 1, 0)?;
                }
                (abi::PLAYER_HURT, e.damage_type)
            }
            EventData::PlayerDeath(e) => {
                event.set_cancelled(true);
                assert!(!event.cancelled());
                (abi::PLAYER_DEATH, e.damage_type)
            }
            _ => return Err(Status::INVALID),
        };
        EVENTS.lock().unwrap().push(sample);
        Ok(())
    }
    fn on_task(&self, player: u64, _: u64) -> Result<(), Status> {
        self.0.inventory_slot(player, 0)?;
        self.0.message(player, "inventory accessible")
    }
}
bamboo_plugin::export_plugin!(Listener, static_when = test);

#[test]
fn damage_can_be_refused_before_settlement_and_death_is_read_only() {
    use mc_bamboo_protocol::packet::play::GameMode;
    for threads in [0, 2] {
        let mut h = Harness::new_islands(2, threads);
        if let Some(session) = h.world.plugins.take() {
            session.hooks.disable();
            h.world.master.global.plugin_timers = Default::default();
        }
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe {
            loader
                .register("state", std::path::Path::new("."), bamboo_plugin_v1())
                .unwrap();
        }
        h.world.install_plugins(loader.freeze().unwrap(), true);
        let c = h.join_and_settle("Guest");
        let p = h.player_region(&c).players.get_mut(&c.id).unwrap();
        p.game_mode = GameMode::Survival;
        p.permission_level = 4;
        p.is_op = true;
        p.health.invulnerable_time = 0;
        h.request(&c, PlayRequest::unsigned_command("gamemode creative Guest"));
        h.tick();
        assert_eq!(h.player(&c).game_mode, GameMode::Survival);
        // 界面改的也问插件一次，被拦下就说没改成。
        // A change from the panel asks the plugin once too and says it was refused.
        let (send, answer) = std::sync::mpsc::channel();
        let mut set = |mode| {
            let send = send.clone();
            let action = crate::management::panel::PlayerAction::Mode(mode);
            h.world
                .accept_message(crate::management::panel::player_action(
                    vec![c.uuid],
                    action,
                    move |outcome| send.send(outcome).unwrap(),
                ));
            h.tick();
            answer.try_recv().unwrap()
        };
        let refused = set(GameMode::Creative);
        assert_eq!((refused.done.len(), refused.failed.len()), (0, 1));
        assert_eq!(set(GameMode::Survival).done.len(), 1);
        assert_eq!(h.player(&c).game_mode, GameMode::Survival);
        let start = h.player(&c).position();
        for x in [8.75, 12.5, 16.5] {
            h.request(
                &c,
                PlayRequest::MovePlayer {
                    position: Some(mc_bamboo_core::Vec3::new(x, start.y, start.z)),
                    rotation: None,
                    on_ground: true,
                    horizontal_collision: false,
                },
            );
            h.client_tick_end(&c);
            h.tick();
        }
        assert_eq!(h.player(&c).position().x, 12.5);
        h.request(&c, PlayRequest::unsigned_command("damage Guest 3"));
        h.tick();
        assert_eq!(h.player(&c).health.health, 20.0);
        for _ in 0..3 {
            h.tick();
        }
        assert!(super::tests::has_message(
            &c.take_frames(),
            "inventory accessible"
        ));
        h.request(&c, PlayRequest::unsigned_command("kill Guest"));
        h.tick();
        assert!(h.player(&c).dead);
        h.request(
            &c,
            PlayRequest::ClientCommand {
                action: mc_bamboo_protocol::packet::play::ClientCommandKind::PerformRespawn,
            },
        );
        h.tick();
        assert!(!h.player(&c).dead);
        let generic = mc_bamboo_data::damage_type_id("minecraft:generic").unwrap();
        let kill = mc_bamboo_data::damage_type_id("minecraft:generic_kill").unwrap();
        assert_eq!(
            std::mem::take(&mut *EVENTS.lock().unwrap()),
            [
                (abi::CHANGE_GAME_MODE, GameMode::Creative as i32),
                (abi::CHANGE_GAME_MODE, GameMode::Creative as i32),
                (abi::MOVE_BLOCK, 12),
                (abi::MOVE_BLOCK, 16),
                (abi::MOVE_CHUNK, 16),
                (abi::PLAYER_HURT, generic),
                (abi::PLAYER_HURT, kill),
                (abi::PLAYER_DEATH, kill),
                (abi::PLAYER_RESPAWN, 0)
            ]
        );
        h.shut_down();
    }
}
