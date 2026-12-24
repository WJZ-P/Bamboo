use super::super::tests::Harness;
use super::*;
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use std::sync::Mutex;

struct Listener(Api);
static CALLBACKS: Mutex<Vec<(u64, String, i32)>> = Mutex::new(Vec::new());
static EVENTS: Mutex<Vec<(u16, u64, u64)>> = Mutex::new(Vec::new());
impl Plugin for Listener {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("travel", 0, 0)?;
        for event in [abi::PLAYER_TELEPORT, abi::CHANGE_DIMENSION] {
            reg.event(event, abi::NORMAL, false, 0)?;
        }
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_command(&self, p: u64, args: &str, _: u64) -> Result<(), Status> {
        let here = self.0.player(p)?;
        let mut destination = abi::Location {
            dimension: here.dimension,
            x: 408.5,
            y: here.y,
            z: 8.5,
        };
        let action = args.trim();
        if matches!(action, "refuse" | "nether") {
            destination.dimension = DimId::Nether.index() as u64;
        }
        if action == "nether" {
            destination.x = 24.5;
            destination.y = 5.0;
        }
        if args.trim() == "replace" {
            self.0.request_teleport(p, destination, 0.0, 0.0, 3)?;
        }
        self.0.request_teleport(
            p,
            destination,
            35.0,
            -7.0,
            match action {
                "refuse" => 2,
                "nether" => 4,
                _ => 1,
            },
        )
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if self.0.player_name(event.player)? != "Guest" {
            return Ok(());
        }
        match event.data {
            EventData::PlayerTeleport(e) => EVENTS.lock().unwrap().push((
                abi::PLAYER_TELEPORT,
                e.from.dimension,
                e.to.dimension,
            )),
            EventData::ChangeDimension(e) => {
                EVENTS.lock().unwrap().push((
                    abi::CHANGE_DIMENSION,
                    e.from.dimension,
                    e.to.dimension,
                ));
                event.set_cancelled(e.to.x == 408.5);
            }
            _ => {}
        }
        Ok(())
    }
    fn on_task(&self, p: u64, user: u64) -> Result<(), Status> {
        let here = self.0.player(p)?;
        self.0.read_block(
            here.dimension,
            abi::BlockPos {
                x: here.x.floor() as i32,
                y: if user == 4 { 4 } else { -62 },
                z: 8,
            },
        )?;
        CALLBACKS.lock().unwrap().push((
            user,
            std::thread::current().name().unwrap().to_owned(),
            here.x.floor() as i32,
        ));
        Ok(())
    }
    fn on_retired(&self, user: u64) -> Result<(), Status> {
        CALLBACKS.lock().unwrap().push((
            user,
            std::thread::current().name().unwrap().to_owned(),
            0,
        ));
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Listener, static_when = test);

#[test]
fn requested_teleports_complete_on_the_destination_island_or_retire_on_the_master() {
    for threads in [0, 2] {
        let mut h = Harness::new_islands(2, threads);
        if let Some(s) = h.world.plugins.take() {
            s.hooks.disable();
            h.world.master.global.plugin_timers = Default::default();
        }
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe {
            loader
                .register("travel", std::path::Path::new("."), bamboo_plugin_v1())
                .unwrap();
        }
        h.world.install_plugins(loader.freeze().unwrap(), true);
        let c = h.join_and_settle("Guest");
        let remote = h.join_and_settle("Remote");
        h.move_to(&remote, 408.5, 8.5);
        h.receive_all_chunks(&remote);
        let dest = h.world.islands.island_of_player(remote.id);
        assert_ne!(dest, h.world.islands.island_of_player(c.id));
        h.request(&c, PlayRequest::unsigned_command("travel replace"));
        for _ in 0..8 {
            h.tick();
        }
        assert_eq!(h.player(&c).position().x, 408.5);
        assert_eq!(h.world.islands.island_of_player(c.id), dest);
        h.request(&c, PlayRequest::unsigned_command("travel refuse"));
        for _ in 0..8 {
            h.tick();
        }
        h.request(&c, PlayRequest::unsigned_command("travel nether"));
        for _ in 0..64 {
            h.tick();
            if CALLBACKS.lock().unwrap().len() == 4 {
                break;
            }
        }
        assert_eq!(h.player(&c).dim, DimId::Nether);
        let main = std::thread::current().name().unwrap().to_string();
        let results = std::mem::take(&mut *CALLBACKS.lock().unwrap());
        assert_eq!(results.len(), 4, "{results:?}");
        assert_eq!(results[0], (3, main.clone(), 0));
        assert_eq!((results[1].0, results[1].2), (1, 408));
        assert_eq!(results[1].1.starts_with("bamboo-island-"), threads > 0);
        assert_eq!(results[2], (2, main, 0));
        assert_eq!((results[3].0, results[3].2), (4, 24));
        assert_eq!(results[3].1.starts_with("bamboo-island-"), threads > 0);
        let over = DimId::Overworld.index() as u64;
        let nether = DimId::Nether.index() as u64;
        assert_eq!(
            std::mem::take(&mut *EVENTS.lock().unwrap()),
            [
                (abi::PLAYER_TELEPORT, over, over),
                (abi::PLAYER_TELEPORT, over, nether),
                (abi::CHANGE_DIMENSION, over, nether),
                (abi::PLAYER_TELEPORT, over, nether),
                (abi::CHANGE_DIMENSION, over, nether)
            ]
        );
        h.shut_down();
    }
}

#[test]
fn spawn_guard_protects_visitors_and_announces_death_across_islands() {
    for threads in [0, 2] {
        let mut h = Harness::new_islands(2, threads);
        if let Some(s) = h.world.plugins.take() {
            s.hooks.disable();
            h.world.master.global.plugin_timers = Default::default();
        }
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe {
            loader
                .register(
                    "spawn_guard",
                    std::path::Path::new("."),
                    guard::spawn_guard::bamboo_plugin_v1(),
                )
                .unwrap();
        }
        h.world.install_plugins(loader.freeze().unwrap(), true);
        let guard = h.join_and_settle("Keeper");
        let traveller = h.join_and_settle("Traveller");
        h.move_to(&traveller, 408.5, 8.5);
        h.receive_all_chunks(&traveller);
        assert_ne!(
            h.world.islands.island_of_player(guard.id),
            h.world.islands.island_of_player(traveller.id)
        );
        let p = h.player_region(&guard).players.get_mut(&guard.id).unwrap();
        let slot = p.inventory.hand_slot(mc_bamboo_core::Hand::Main);
        p.inventory.slots[slot] =
            mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::STICK, 1);
        h.request(
            &guard,
            PlayRequest::UseItem {
                hand: mc_bamboo_core::Hand::Main,
                sequence: 1,
                yaw: 0.0,
                pitch: 0.0,
            },
        );
        h.tick();
        assert!(super::tests::has_message(
            &guard.take_frames(),
            "Spawn is protected."
        ));
        let p = h.player_region(&guard).players.get_mut(&guard.id).unwrap();
        p.is_op = true;
        p.permission_level = 4;
        h.request(&guard, PlayRequest::unsigned_command("kill Keeper"));
        for _ in 0..4 {
            h.tick();
        }
        assert!(super::tests::has_message(
            &traveller.take_frames(),
            "Keeper died."
        ));
        h.request(&traveller, PlayRequest::unsigned_command("spawn"));
        for _ in 0..10 {
            h.tick();
        }
        assert_eq!(
            h.player(&traveller).position(),
            mc_bamboo_core::Vec3::new(8.5, 64.0, 8.5)
        );
        assert!(super::tests::has_message(
            &traveller.take_frames(),
            "Arrived at spawn."
        ));
        h.shut_down();
    }
}

/// 骑着东西时的 `request_teleport`。 / `request_teleport` while riding something.
mod riders {
    use super::{Event, EventData, Harness, PlayRequest, Plugin, Registrar, Status, abi};
    use bamboo_plugin::Api;
    use mc_bamboo_blocks::entity::{Entity, minecart::MinecartKind, mob::MobType};
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::registries::entity_type;
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    };

    #[derive(Debug, PartialEq)]
    enum Seen {
        /// 上车为真，下车为假。 / True getting on, false getting off.
        Ride(bool),
        Landed(f64),
        Retired,
    }
    static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());
    static REFUSE: AtomicBool = AtomicBool::new(false);

    struct Ferry(Api);
    impl Plugin for Ferry {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.command("hop", 0, 0)?;
            reg.event(abi::PLAYER_TELEPORT, abi::NORMAL, false, 0)?;
            reg.event(abi::ENTITY_RIDE, abi::NORMAL, false, 0)?;
            Ok(Self(reg.api()))
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_command(&self, player: abi::Handle, _: &str, _: u64) -> Result<(), Status> {
            let mut to = self.0.player(player)?;
            to.x += 6.0;
            let to = abi::Location {
                dimension: to.dimension,
                x: to.x,
                y: to.y,
                z: to.z,
            };
            self.0.request_teleport(player, to, 0.0, 0.0, 0)
        }
        fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
            match event.data {
                EventData::PlayerTeleport(e) => {
                    assert_eq!(e.cause, abi::TELEPORT_BY_PLUGIN);
                    event.set_cancelled(REFUSE.load(Relaxed));
                }
                EventData::EntityRide(e) => SEEN.lock().unwrap().push(Seen::Ride(e.mounting != 0)),
                _ => {}
            }
            Ok(())
        }
        fn on_task(&self, player: abi::Handle, _: u64) -> Result<(), Status> {
            let x = self.0.player(player)?.x;
            SEEN.lock().unwrap().push(Seen::Landed(x));
            Ok(())
        }
        fn on_retired(&self, _: u64) -> Result<(), Status> {
            SEEN.lock().unwrap().push(Seen::Retired);
            Ok(())
        }
    }
    bamboo_plugin::export_plugin!(Ferry, static_when = test);

    /// 坐船、骑马、坐矿车都传得走：先问 14，被拒时坐骑和人都不动；通过了先下来、到那边，
    /// 之后几刻不会被坐骑拉回去，浮空计时清零。
    ///
    /// A boat, a horse and a minecart all let go: event 14 is asked first and a refusal moves
    /// neither rider nor mount; otherwise the rider gets off, arrives, is not pulled back over
    /// the next ticks, and the flying counter restarts.
    #[test]
    fn a_requested_teleport_gets_the_rider_off_first() {
        for threads in [0, 2] {
            let mut h = Harness::new_islands(2, threads);
            if let Some(session) = h.world.plugins.take() {
                session.hooks.disable();
                h.world.master.global.plugin_timers = Default::default();
            }
            let mut loader = mc_bamboo_plugin::Loader::default();
            unsafe {
                loader
                    .register("ferry", std::path::Path::new("."), bamboo_plugin_v1())
                    .unwrap();
            }
            h.world.install_plugins(loader.freeze().unwrap(), true);
            let c = h.join_and_settle("Guest");
            for vehicle in ["boat", "horse", "minecart"] {
                let start = h.player(&c).position();
                let region = h.player_region(&c);
                let vehicle_at = start.add(Vec3::new(0.0, 0.0, 1.0));
                let mut entity = match vehicle {
                    "boat" => Entity::boat(entity_type::OAK_BOAT, vehicle_at),
                    "horse" => Entity::by_mob_type(MobType::Horse, vehicle_at),
                    _ => Entity::minecart(MinecartKind::Rideable, vehicle_at),
                };
                entity.with_mob(|_, mob| mob.no_ai = true);
                let uid = region.entities.spawn(entity);
                // 矿车先落到地上。 / Let the minecart settle on the ground.
                for _ in 0..10 {
                    h.tick();
                }
                for refuse in [true, false] {
                    REFUSE.store(refuse, Relaxed);
                    let region = h.player_region(&c);
                    if refuse {
                        crate::riding::mount(region, c.id, uid);
                    }
                    region
                        .players
                        .get_mut(&c.id)
                        .unwrap()
                        .motion
                        .above_ground_ticks = 70;
                    h.tick();
                    assert_eq!(h.player(&c).riding.vehicle, Some(uid), "{vehicle}");
                    let (rider, mount) = (
                        h.player(&c).position(),
                        h.player_region(&c)
                            .entities
                            .public_at(uid)
                            .unwrap()
                            .position,
                    );
                    SEEN.lock().unwrap().clear();
                    h.request(&c, PlayRequest::unsigned_command("hop"));
                    for _ in 0..6 {
                        h.tick();
                    }
                    let seen = std::mem::take(&mut *SEEN.lock().unwrap());
                    let player = h.player(&c);
                    let (at, riding, flying) = (
                        player.position(),
                        player.riding.vehicle,
                        player.motion.above_ground_ticks,
                    );
                    let public = h.player_region(&c).entities.public_at(uid).unwrap().clone();
                    let case = format!("threads {threads}, {vehicle}, refuse {refuse}");
                    assert_eq!(public.position, mount, "{case}");
                    if refuse {
                        assert_eq!(seen, [Seen::Retired], "{case}");
                        assert_eq!((at, riding), (rider, Some(uid)), "{case}");
                        assert_eq!(public.passengers.to_vec(), [c.id.0], "{case}");
                    } else {
                        let there = rider.add(Vec3::new(6.0, 0.0, 0.0));
                        assert_eq!(seen, [Seen::Ride(false), Seen::Landed(there.x)], "{case}");
                        assert_eq!((at, riding), (there, None), "{case}");
                        assert!(public.passengers.is_empty(), "{case}");
                        assert!(flying < 70, "{case}: {flying}");
                    }
                }
                h.player_region(&c).entities.remove(uid);
            }
            h.shut_down();
        }
    }
}
