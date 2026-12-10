//! 禁止幻翼生成，在死亡岛计数并奖励击杀者。 / Block phantoms, count local kills and reward the killer.
use bamboo_plugin::{Api, Event, EventData, IslandLocal, Plugin, Registrar, Status, abi};
use mc_bamboo_data::{items, registries::entity_type};
const KILLS: IslandLocal<u64> = IslandLocal::new(0);

struct Rules(Api);
impl Plugin for Rules {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::ENTITY_SPAWN, abi::NORMAL, false, 0)?;
        reg.monitor(abi::ENTITY_DEATH, false, 0)?;
        reg.command("islandkills", 0, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if let EventData::EntitySpawn(s) = event.data
            && s.subject.entity_type == entity_type::PHANTOM
        {
            event.set_cancelled(true);
        }
        Ok(())
    }
    fn on_monitor(&self, event: &Event<'_>, _: u64) -> Result<(), Status> {
        if let EventData::EntityDeath(d) = event.data
            && d.player != 0
        {
            KILLS.set(self.0, &KILLS.get(self.0)?.saturating_add(1))?;
            self.0.run_on_player(d.attacker_uuid, 1, 0)?;
        }
        Ok(())
    }
    fn on_task(&self, player: u64, _: u64) -> Result<(), Status> {
        for slot in 0..36 {
            let item = self.0.inventory_slot(player, slot)?;
            if item.count == 0 || (item.id == items::EMERALD && item.count < 64) {
                return self.0.set_inventory_slot(
                    player,
                    slot,
                    abi::Item {
                        id: items::EMERALD,
                        count: item.count + 1,
                    },
                );
            }
        }
        self.0.message(player, "No room for the kill reward.")
    }
    fn on_command(&self, player: u64, _: &str, _: u64) -> Result<(), Status> {
        if player != 0 {
            self.0
                .message(player, &format!("Island kills: {}", KILLS.get(self.0)?))?;
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Rules, static_when = feature = "static-registration");
