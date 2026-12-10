//! 禁止幻翼生成，在死亡岛计数并奖励击杀者。 / Block phantoms, count local kills and reward the killer.
use bamboo_plugin::{
    Api, DataTarget, Event, EventData, IslandLocal, PersistentKey, Plugin, Registrar, Status, abi,
};
use mc_bamboo_data::{items, registries::entity_type};
const KILLS: IslandLocal<u64> = IslandLocal::new(0);

const PLAYER_KILLS: PersistentKey<i64> = PersistentKey::new("kills");
const REWARD: PersistentKey<i8> = PersistentKey::new("reward");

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
        let target = DataTarget::player(player);
        let kills = PLAYER_KILLS
            .get(self.0, target)?
            .unwrap_or(0)
            .saturating_add(1);
        PLAYER_KILLS.set(self.0, target, &kills)?;
        for slot in 0..36 {
            let summary = self.0.inventory_slot(player, slot)?;
            if summary.count == 0 {
                let reward = self.0.new_item(items::EMERALD, 1)?;
                reward.set_lore(self.0, r#"["Creature kill reward"]"#)?;
                REWARD.set(self.0, reward.target(), &1)?;
                return self.0.write_slot(target, slot, reward);
            }
            if summary.id == items::EMERALD && summary.count < 64 {
                let reward = self.0.copy_slot(target, slot)?;
                if REWARD.get(self.0, reward.target())? == Some(1) {
                    reward.set_count(self.0, summary.count + 1)?;
                    return self.0.write_slot(target, slot, reward);
                }
            }
        }
        self.0.message(player, "No room for the kill reward.")
    }
    fn on_command(&self, player: u64, _: &str, _: u64) -> Result<(), Status> {
        if player != 0 {
            let kills = PLAYER_KILLS
                .get(self.0, DataTarget::player(player))?
                .unwrap_or(0);
            self.0.message(player, &format!("Player kills: {kills}"))?;
            self.0
                .message(player, &format!("Island kills: {}", KILLS.get(self.0)?))?;
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Rules, static_when = feature = "static-registration");
