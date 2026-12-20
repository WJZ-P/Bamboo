//! Exercise a real command, two independent zombies and the deferred entity callback.
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use bamboo_plugin_test::{Output, World};
use std::sync::atomic::{AtomicU64, Ordering};

struct Guard {
    api: Api,
    protected: AtomicU64,
}

impl Plugin for Guard {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        registrar.command("guard", 0, 0)?;
        registrar.event(abi::TARGET_CHANGE, abi::NORMAL, false, 0)?;
        Ok(Self {
            api: registrar.api(),
            protected: AtomicU64::new(0),
        })
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if let EventData::TargetChange(change) = event.data
            && change.proposed != 0
            && change.subject.entity == self.protected.load(Ordering::Relaxed)
        {
            event.set_cancelled(true);
        }
        Ok(())
    }
    fn on_command(&self, player: u64, _: &str, _: u64) -> Result<(), Status> {
        let api = self.api;
        api.set_game_mode(player, 0)?;
        let p = api.player(player)?;
        let pos = abi::Location {
            dimension: p.dimension,
            x: p.x + 2.0,
            y: p.y,
            z: p.z,
        };
        let zombie = api.registry_id(abi::REGISTRY_ENTITY_TYPE, "minecraft:zombie")?;
        let first = api.spawn_entity(zombie, pos)?;
        let other = api.spawn_entity(
            zombie,
            abi::Location {
                x: p.x - 2.0,
                ..pos
            },
        )?;
        self.protected.store(first, Ordering::Relaxed);
        assert!(api.entity_ai(first)?);
        api.set_entity_ai(first, false)?;
        assert!(!api.entity_ai(first)?);
        assert!(api.entity_ai(other)?);
        let slot = abi::DataTarget::entity(first);
        let helmet = api.new_item(
            api.registry_id(abi::REGISTRY_ITEM, "minecraft:iron_helmet")?,
            1,
        )?;
        api.write_slot(slot, 103, helmet)?;
        assert!(api.item_matches(helmet, api.copy_slot(slot, 103)?, false)?);
        assert_eq!(api.write_slot(slot, 100, helmet), Err(Status::REFUSED));
        assert_eq!(api.write_slot(slot, 104, helmet), Err(Status::INVALID));
        assert_eq!(api.show_dialog(player, "{}"), Err(Status::INVALID));
        assert_eq!(api.show_dialog(0, "{}"), Err(Status::INVALID));
        api.run_on_entity(api.entity_subject(first)?.uuid, 2, player)?;
        Ok(())
    }
    fn on_task(&self, entity: u64, player: u64) -> Result<(), Status> {
        assert_eq!(entity, self.protected.load(Ordering::Relaxed));
        assert!(!self.api.entity_ai(entity)?);
        let item = self.api.copy_slot(abi::DataTarget::entity(entity), 103)?;
        assert_eq!(
            item.info(self.api)?.id,
            self.api
                .registry_id(abi::REGISTRY_ITEM, "minecraft:iron_helmet")?
        );
        self.api.set_entity_ai(entity, true)?;
        assert!(self.api.entity_ai(entity)?);
        self.api.message(player, "guard ready")
    }
}

bamboo_plugin::export_plugin!(Guard, static_when = test);

#[test]
fn ai_and_equipment_follow_only_the_selected_mob() {
    let dir = tempfile::tempdir().unwrap();
    let mut builder = World::builder();
    unsafe { builder.register("guard", dir.path(), bamboo_plugin_v1) };
    let mut world = builder.build().unwrap();
    let player = world.join("Alex").unwrap();
    assert!(world.command(player, "/guard"));
    world.tick(6);
    let output = world.take_output(player);
    assert!(output.iter().any(|o| matches!(o, Output::SystemMessage { text, .. } if text.literal()==Some("guard ready"))), "{output:?}");
    world.tick(100);
    let decisions: Vec<_> = world
        .take_events()
        .into_iter()
        .filter(|e| e.kind == abi::TARGET_CHANGE)
        .collect();
    assert!(decisions.iter().any(|d| d.cancelled), "{decisions:?}");
    assert!(decisions.iter().any(|d| !d.cancelled), "{decisions:?}");
}

#[path = "mob_hooks/targets.rs"]
mod targets;
