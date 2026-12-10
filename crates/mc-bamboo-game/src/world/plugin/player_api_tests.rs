use super::super::tests::Harness;
use super::*;
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_data::{packets::play::clientbound, registries::mob_effect};

struct Listener(Api);
impl Plugin for Listener {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("playerapi", 0, 0)?;
        reg.event(abi::FOOD_CHANGE, abi::NORMAL, false, 0)?;
        reg.event(abi::EXPERIENCE_CHANGE, abi::NORMAL, false, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        match event.data {
            EventData::FoodChange(e) if e.proposed == 13 => {
                assert_eq!(e.previous, 14);
                assert_eq!(self.0.food(e.player).unwrap_err(), Status::UNAVAILABLE);
                event.set_cancelled(true);
            }
            EventData::ExperienceChange(e) if e.level == 9 => {
                assert_eq!(e.old_level, 8);
                event.set_cancelled(true);
            }
            _ => {}
        }
        Ok(())
    }
    fn on_command(&self, p: u64, args: &str, _: u64) -> Result<(), Status> {
        let uuid = self.0.player(p)?.uuid;
        self.0.run_on_player(
            uuid,
            1,
            match args.trim() {
                "kick" => 1,
                "zero" => 2,
                _ => 0,
            },
        )
    }
    fn on_task(&self, p: u64, cookie: u64) -> Result<(), Status> {
        if cookie == 1 {
            return self.0.kick(p, "farewell");
        }
        if cookie == 2 {
            return self.0.set_health(p, 0.0);
        }
        self.0.set_health(p, 11.0)?;
        assert_eq!(self.0.health(p)?, 11.0);
        assert_eq!(self.0.set_health(p, f32::NAN), Err(Status::INVALID));
        let food = abi::Food {
            level: 14,
            saturation: 3.0,
        };
        self.0.set_food(p, food)?;
        assert_eq!(
            self.0.set_food(p, abi::Food { level: 13, ..food }),
            Err(Status::REFUSED)
        );
        let food = self.0.food(p)?;
        assert_eq!((food.level, food.saturation), (14, 3.0));
        let xp = abi::Experience {
            level: 8,
            total: 42,
            progress: 0.25,
        };
        self.0.set_experience(p, xp)?;
        assert_eq!(
            self.0.set_experience(p, abi::Experience { level: 9, ..xp }),
            Err(Status::REFUSED)
        );
        let xp = self.0.experience(p)?;
        assert_eq!((xp.level, xp.total, xp.progress), (8, 42, 0.25));
        self.0.set_game_mode(p, 2)?;
        assert_eq!(self.0.player(p)?.game_mode, 2);
        let speed = mob_effect::SPEED;
        let effect = abi::MobEffect {
            id: speed,
            duration: 100,
            amplifier: 1,
            particles: 1,
            icon: 0,
            ambient: 1,
        };
        self.0.add_effect(p, effect)?;
        let e = self.0.effect(p, speed)?;
        assert_eq!(
            (
                e.id,
                e.duration,
                e.amplifier,
                e.particles,
                e.icon,
                e.ambient
            ),
            (speed, 100, 1, 1, 0, 1)
        );
        self.0.remove_effect(p, speed)?;
        assert_eq!(self.0.effect(p, speed).err(), Some(Status::NOT_FOUND));
        self.0.title(p, "Heading", "Subtitle")?;
        self.0.action_bar(p, "Action")?;
        self.0.sound(p, 0, 0.5, 1.25)?;
        assert_eq!(
            self.0.particles(p, "missing_particle", 2),
            Err(Status::INVALID)
        );
        self.0.particles(p, "minecraft:flame", 2)?;
        self.0.message(p, "player functions verified")
    }
}
bamboo_plugin::export_plugin!(Listener, static_when = test);

#[test]
fn player_state_updates_and_packets_run_on_the_subject_island() {
    for threads in [0, 2] {
        let mut h = Harness::new_islands(2, threads);
        if let Some(session) = h.world.plugins.take() {
            session.hooks.disable();
            h.world.master.global.plugin_timers = Default::default();
        }
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe {
            loader
                .register("playerapi", std::path::Path::new("."), bamboo_plugin_v1())
                .unwrap();
        }
        h.world.install_plugins(loader.freeze().unwrap(), true);
        let c = h.join_and_settle("Guest");
        c.take_frames();
        h.request(&c, PlayRequest::unsigned_command("playerapi"));
        for _ in 0..4 {
            h.tick();
        }
        let frames = c.take_frames();
        assert!(super::tests::has_message(
            &frames,
            "player functions verified"
        ));
        for expected in [
            clientbound::SET_TITLE_TEXT,
            clientbound::SET_SUBTITLE_TEXT,
            clientbound::SET_ACTION_BAR_TEXT,
            clientbound::SOUND,
            clientbound::LEVEL_PARTICLES,
        ] {
            assert!(
                frames.iter().any(|f| f.id == expected),
                "missing packet {expected}"
            );
        }
        assert_eq!(h.player(&c).experience.level, 8);
        let p = h.player_region(&c).players.get_mut(&c.id).unwrap();
        p.is_op = true;
        p.permission_level = 4;
        h.request(&c, PlayRequest::unsigned_command("xp add Guest 1 levels"));
        h.tick();
        assert_eq!(h.player(&c).experience.level, 8);
        h.request(&c, PlayRequest::unsigned_command("playerapi zero"));
        for _ in 0..4 {
            h.tick();
        }
        assert!(h.player(&c).dead);
        h.request(&c, PlayRequest::unsigned_command("playerapi kick"));
        for _ in 0..4 {
            h.tick();
        }
        assert!(
            c.take_frames()
                .iter()
                .any(|f| f.id == clientbound::DISCONNECT)
        );
        h.shut_down();
    }
}
