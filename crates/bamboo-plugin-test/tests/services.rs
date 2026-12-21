//! A shop talks to a separately loaded bank. No borrowed objects cross callbacks.
use bamboo_plugin::{Api, Plugin, Registrar, Status, abi};
use bamboo_plugin_test::{Mode, Output, Player, World};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
static REQUEST: AtomicU64 = AtomicU64::new(0);
static MOB: AtomicU64 = AtomicU64::new(0);
const A: abi::Uuid = abi::Uuid { high: 1, low: 2 };
const B: abi::Uuid = abi::Uuid { high: 3, low: 4 };
const SERVICE: &str = "bank.payment";

mod provider {
    use super::*;
    struct Bank(Api);
    impl Plugin for Bank {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.command("bank", 0, 0)?;
            Ok(Self(reg.api()))
        }
        fn on_enable(&self) -> Status {
            self.0.register_service(SERVICE, 2).unwrap();
            self.0.open_currency("coins", 2).unwrap();
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_command(&self, player: u64, args: &str, _: u64) -> Result<(), Status> {
            let api = self.0;
            let op = args.trim();
            match op {
                "init" => {
                    assert_eq!(api.balance("coins", A).unwrap(), 0);
                    assert_eq!(api.open_currency("../bad", 2), Err(Status::INVALID));
                    assert_eq!(api.open_currency("coins", 3), Err(Status::REFUSED));
                    assert_eq!(api.deposit("coins", A, 500, 1).unwrap(), 1);
                    assert_eq!(api.deposit("coins", A, 500, 1).unwrap(), 1);
                    assert_eq!(api.deposit("coins", B, 500, 1), Err(Status::REFUSED));
                    assert_eq!(api.withdraw("coins", A, 501, 2), Err(Status::REFUSED));
                    assert_eq!(api.withdraw("coins", A, 50, 2)?, 2);
                    assert_eq!(api.deposit("coins", A, i64::MAX, 3), Err(Status::REFUSED));
                    assert_eq!(api.transfer("coins", A, A, 5, 3), Err(Status::INVALID));
                    assert_eq!(api.transfer("coins", A, B, -1, 3), Err(Status::INVALID));
                    assert_eq!(api.transfer("coins", A, B, 50, 0), Err(Status::INVALID));
                }
                "pay" => {
                    assert_eq!(api.service_pending(SERVICE)?, 1);
                    let request = api.service_next(SERVICE)?;
                    assert_eq!(api.service_sender(request)?, "shop");
                    assert_eq!(api.service_payload(request)?, "a".repeat(512));
                    assert_eq!(api.service_next(SERVICE), Err(Status::NOT_FOUND));
                    assert_eq!(api.service_cancel(request), Err(Status::REFUSED));
                    assert_eq!(api.transfer("coins", A, B, 120, 3)?, 3);
                    assert_eq!(api.transfer("coins", A, B, 120, 3)?, 3);
                    assert_eq!(api.transaction_id("coins", 3)?, 3);
                    assert_eq!(api.service_response(request), Err(Status::REFUSED));
                    api.service_reply(request, &"b".repeat(512))?;
                    assert_eq!(api.service_reply(request, "again"), Err(Status::REFUSED));
                }
                "persisted" => {
                    assert_eq!(api.account("coins", A)?.balance, 330);
                    assert_eq!(api.balance("coins", B)?, 120);
                    assert_eq!(api.transfer("coins", A, B, 120, 3)?, 3);
                    assert_eq!(api.account("coins", A)?.revision, 3);
                    assert_eq!(api.currency_accounts("coins")?, 2);
                    assert_eq!(api.currency_supply("coins")?, 450);
                }
                "hide" => api.hide_from(player, abi::DataTarget::entity(MOB.load(SeqCst)))?,
                "show" => api.show_to(player, abi::DataTarget::entity(MOB.load(SeqCst)))?,
                "close" => api.unregister_service(SERVICE)?,
                _ => unreachable!(),
            }
            api.message(player, op)
        }
    }
    bamboo_plugin::export_plugin!(Bank, static_when = test);
}

struct Shop(Api);
impl Plugin for Shop {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("shop", 0, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_command(&self, p: u64, args: &str, _: u64) -> Result<(), Status> {
        let api = self.0;
        let op = args.trim();
        let request = REQUEST.load(SeqCst);
        let target = abi::DataTarget::entity(MOB.load(SeqCst));
        match op {
            "order" => {
                assert_eq!(api.plugin_count()?, 2);
                assert!(api.plugin_enabled("bank")?);
                assert_eq!(api.plugin_id(0)?, "bank");
                assert_eq!(api.service_provider(SERVICE)?, "bank");
                assert_eq!(api.service_version(SERVICE)?, 2);
                assert_eq!(api.register_service(SERVICE, 1), Err(Status::REFUSED));
                assert_eq!(api.unregister_service(SERVICE), Err(Status::REFUSED));
                assert_eq!(api.service_next(SERVICE), Err(Status::REFUSED));
                assert_eq!(
                    api.service_request(SERVICE, 1, "old", 10),
                    Err(Status::TOO_OLD)
                );
                assert_eq!(
                    api.service_request(SERVICE, 2, &"a".repeat(4097), 10),
                    Err(Status::INVALID)
                );
                assert_eq!(api.currency_provider("coins")?, "bank");
                assert_eq!(api.currency_decimals("coins")?, 2);
                assert!(api.can_afford("coins", A, 450)?);
                assert!(!api.can_afford("coins", A, 451)?);
                assert_eq!(api.deposit("coins", A, 1, 99), Err(Status::REFUSED));
                assert_eq!(api.transfer("coins", A, B, 1, 99), Err(Status::REFUSED));
                let id = api.service_request(SERVICE, 2, &"a".repeat(512), 50)?;
                assert_eq!(api.service_response(id), Err(Status::UNAVAILABLE));
                assert_eq!(api.service_payload(id), Err(Status::REFUSED));
                REQUEST.store(id, SeqCst);
            }
            "receive" => {
                assert_eq!(api.service_response(request)?, "b".repeat(512));
                api.service_cancel(request)?;
                assert_eq!(api.service_response(request), Err(Status::NOT_FOUND));
                REQUEST.store(api.service_request(SERVICE, 2, "expire", 1)?, SeqCst);
            }
            "expired" => assert_eq!(api.service_response(request), Err(Status::NOT_FOUND)),
            "closed" => assert_eq!(api.service_version(SERVICE), Err(Status::NOT_FOUND)),
            "hide" => {
                let pos = api.player(p)?;
                let cow = api.spawn_entity(
                    api.registry_id(abi::REGISTRY_ENTITY_TYPE, "minecraft:cow")?,
                    abi::Location {
                        x: pos.x + 1.,
                        y: pos.y,
                        z: pos.z,
                        dimension: pos.dimension,
                    },
                )?;
                MOB.store(cow, SeqCst);
                api.hide_from(p, abi::DataTarget::entity(cow))?;
                assert_eq!(api.hidden_count(p)?, 1);
            }
            "reveal" => {
                assert!(api.is_hidden_by_me(p, target)?);
                assert_eq!(api.clear_hidden(p)?, 1);
                assert!(!api.is_hidden_by_me(p, target)?);
                assert!(api.is_hidden_from(p, target)?);
            }
            "visible" => assert!(!api.is_hidden_from(p, target)?),
            "world" => {
                assert_eq!(api.set_clock_rate(0, f32::INFINITY), Err(Status::INVALID));
                assert_eq!(api.set_weather(0, 255, 100), Err(Status::INVALID));
                assert_eq!(api.set_border_size(0, 0., 0), Err(Status::INVALID));
                assert_eq!(
                    api.set_border_center(0, 30_000_000., 0.),
                    Err(Status::INVALID)
                );
                api.set_clock_paused(0, true)?;
                api.set_world_time(0, 6000)?;
                api.add_world_time(0, 250)?;
                api.set_clock_rate(0, 0.5)?;
                api.set_weather(0, abi::WEATHER_THUNDER, 500)?;
                api.set_border_center(0, 10., 12.)?;
                api.set_border_size(0, 512., 0)?;
                api.set_border_warning(0, 6, 20)?;
                api.set_border_damage(0, 0.25, 6.)?;
            }
            "snapshot" => {
                let c = api.world_clock(0)?;
                assert_eq!((c.ticks, c.paused, c.rate), (6250, 1, 0.5));
                let w = api.world_weather(0)?;
                assert_eq!(w.kind, abi::WEATHER_THUNDER);
                assert!(w.thunder_time > 0);
                let b = api.world_border(0)?;
                assert_eq!((b.x, b.z, b.size), (10., 12., 512.));
                assert_eq!(
                    (b.damage, b.buffer, b.warning_blocks, b.warning_seconds),
                    (0.25, 6., 6, 20)
                );
                api.set_clock_paused(0, false)?;
                api.set_border_size(0, 450., 100)?;
            }
            "progress" => {
                assert!(api.world_clock(0)?.ticks > 6250);
                let b = api.world_border(0)?;
                assert_eq!(b.target, 450.);
                assert!(b.remaining > 0 && b.size < 512.);
            }
            _ => unreachable!(),
        }
        api.message(p, op)
    }
}
bamboo_plugin::export_plugin!(Shop, static_when = test);

fn cmd(w: &mut World, p: Player, command: &str) {
    assert!(w.command(p, command));
    w.tick(3);
    let expected = command.split_once(' ').unwrap().1;
    assert!(
        w.take_output(p)
            .iter()
            .any(|o| matches!(o,Output::SystemMessage{text,..} if text.literal()==Some(expected))),
        "failed {command}"
    );
}

#[test]
fn two_plugins_and_a_restart() {
    let root = tempfile::tempdir().unwrap();
    for restart in [false, true] {
        let mut b = World::builder().mode(if restart {
            Mode::ParallelIslands(2)
        } else {
            Mode::Lockstep
        });
        unsafe {
            b.register("bank", root.path(), provider::bamboo_plugin_v1);
            b.register("shop", root.path(), bamboo_plugin_v1);
        }
        let mut w = b.build().unwrap();
        let player = w.join("Alex").unwrap();
        if !restart {
            for action in [
                "bank init",
                "shop order",
                "bank pay",
                "shop receive",
                "shop expired",
                "bank close",
                "shop closed",
                "shop hide",
                "bank hide",
                "shop reveal",
                "bank show",
                "shop visible",
                "shop world",
                "shop snapshot",
                "shop progress",
            ] {
                if action == "shop hide" {
                    w.tick(160);
                }
                cmd(&mut w, player, action)
            }
        }
        cmd(&mut w, player, "bank persisted");
    }
}
