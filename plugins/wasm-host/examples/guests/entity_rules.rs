//! 禁止幻翼生成，在死亡所在的岛计数并奖励击杀者，和原生示例 `entity_rules` 行为相同。
//! Block phantoms, count kills on the victim's island and reward the killer, matching the
//! native `entity_rules`.
use bamboo_wasm::{
    DataTarget, Event, EventData, IslandLocal, Manifest, PersistentKey, Plugin, Registrar, Status,
    api, kind, priority,
};

// 游戏 26.3 的注册编号。 / Registry numbers of game version 26.3.
const PHANTOM: i32 = 100;
const EMERALD: i32 = 1013;

const KILLS: IslandLocal<u64> = IslandLocal::new(0);
const PLAYER_KILLS: PersistentKey<i64> = PersistentKey::new("kills");
const REWARD: PersistentKey<i8> = PersistentKey::new("reward");

struct Rules;

impl Plugin for Rules {
    const MANIFEST: Manifest = Manifest::new("entity_rules", "1.0.0")
        .name("Entity Rules")
        .pooled();

    fn load(_: &str, registrar: &Registrar) -> Result<Self, Status> {
        registrar.event(kind::ENTITY_SPAWN, priority::NORMAL, false, 0)?;
        registrar.monitor(kind::ENTITY_DEATH, false, 0)?;
        registrar.command("islandkills", 0, 0)?;
        Ok(Self)
    }

    fn on_event(&mut self, event: &mut Event, _: u64) -> Result<(), Status> {
        match &event.data {
            EventData::EntitySpawn(spawn) if spawn.subject.entity_type == PHANTOM => {
                event.set_cancelled(true);
            }
            EventData::EntityDeath(death) if death.player != 0 => {
                KILLS.set(&KILLS.get()?.saturating_add(1))?;
                api::run_on_player(death.attacker_uuid, 1, 0)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn on_task(&mut self, player: u64, _: u64) -> Result<(), Status> {
        let target = DataTarget::player(player);
        let kills = PLAYER_KILLS.get(target)?.unwrap_or(0).saturating_add(1);
        PLAYER_KILLS.set(target, &kills)?;
        for slot in 0..36 {
            let summary = api::inventory_slot(player, slot)?;
            if summary.count == 0 {
                let reward = api::new_item(EMERALD, 1)?;
                reward.set_lore(r#"["Creature kill reward"]"#)?;
                REWARD.set(reward.target(), &1)?;
                return api::write_slot(target, slot, reward);
            }
            if summary.id == EMERALD && summary.count < 64 {
                let reward = api::copy_slot(target, slot)?;
                if REWARD.get(reward.target())? == Some(1) {
                    reward.set_count(summary.count + 1)?;
                    return api::write_slot(target, slot, reward);
                }
            }
        }
        api::message(player, "No room for the kill reward.")
    }

    fn on_command(&mut self, player: u64, _: &str, _: u64) -> Result<(), Status> {
        if player != 0 {
            let kills = PLAYER_KILLS.get(DataTarget::player(player))?.unwrap_or(0);
            api::message(player, &format!("Player kills: {kills}"))?;
            api::message(player, &format!("Island kills: {}", KILLS.get()?))?;
        }
        Ok(())
    }
}

bamboo_wasm::export!(Rules);
