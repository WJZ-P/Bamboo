//! 测试用：和测试世界自带的原生 `Inspection` 插件做同样的事。
//! Test fixture mirroring the native `Inspection` plugin of the test world crate.
use bamboo_wasm::{
    BlockPos, Event, EventData, Manifest, Plugin, Registrar, Status, api, kind, priority,
};

const REMOTE: BlockPos = BlockPos {
    x: 408,
    y: -61,
    z: 8,
};

struct Inspection {
    diamond: i32,
    timer: u64,
    runs: i32,
}

impl Plugin for Inspection {
    const MANIFEST: Manifest = Manifest::new("inspect", "1.0.0").single();

    fn load(config: &str, registrar: &Registrar) -> Result<Self, Status> {
        let config = config.parse::<toml::Table>().map_err(|_| Status::INVALID)?;
        let diamond = config
            .get("diamond")
            .and_then(toml::Value::as_integer)
            .and_then(|id| i32::try_from(id).ok())
            .ok_or(Status::INVALID)?;
        registrar.event(kind::PLAYER_CHAT, priority::NORMAL, false, 0)?;
        registrar.event(kind::PLAYER_CHAT, priority::HIGH, false, 1)?;
        registrar.event(kind::USE_BLOCK, priority::NORMAL, false, 0)?;
        registrar.command("reward", 0, 0)?;
        Ok(Self {
            diamond,
            timer: 0,
            runs: 0,
        })
    }

    fn on_event(&mut self, event: &mut Event, user: u64) -> Result<(), Status> {
        match &event.data {
            EventData::PlayerChat(chat) if user == 1 => {
                assert!(event.cancelled());
                let through = chat.text == "let through";
                event.set_cancelled(!through);
            }
            EventData::PlayerChat(_) => {
                let ownership = match api::read_block(0, REMOTE) {
                    Ok(_) => "owned",
                    Err(Status::NOT_OWNED) => "not owned",
                    Err(status) => return Err(status),
                };
                api::message(event.player, ownership)?;
                event.set_cancelled(true);
            }
            EventData::UseBlock(_) => event.set_cancelled(true),
            _ => {}
        }
        Ok(())
    }

    fn on_command(&mut self, player: u64, _: &str, _: u64) -> Result<(), Status> {
        api::title(player, "Reward", "For testing")?;
        use api::SlotEdit;
        use bamboo_wasm::{Area, DataTarget, registry};
        assert_eq!(
            api::registry_id(registry::ITEM, "minecraft:diamond")?,
            self.diamond
        );
        assert_eq!(
            api::registry_key(registry::ITEM, self.diamond)?,
            "minecraft:diamond"
        );
        let log = api::parse_state("minecraft:oak_log[axis=x]")?;
        assert_eq!(api::format_state(log)?, "minecraft:oak_log[axis=x]");
        let here = api::player(player)?;
        let (x, y, z) = (
            here.x.floor() as i32,
            here.y.floor() as i32,
            here.z.floor() as i32,
        );
        let min = BlockPos { x, y, z };
        let bounds = Area {
            dimension: here.dimension,
            min,
            max: BlockPos {
                x: x + 1,
                y: y + 1,
                z: z + 1,
            },
        };
        assert!(api::owns_chunk(here.dimension, x >> 4, z >> 4)?);
        assert!(api::players_in(bounds)?.contains(&player));
        assert_eq!(
            api::snapshot_blocks(bounds)?,
            [Some(api::read_block(here.dimension, min)?)]
        );
        let _ = api::food(player)?;
        let _ = api::experience(player)?;
        let target = DataTarget::player(player);
        let prize = api::new_item(self.diamond, 3)?;
        let one = api::new_item(self.diamond, 1)?;
        assert!(api::item_matches(prize, one, true)?);
        assert!(!api::item_matches(prize, one, false)?);
        let award = SlotEdit {
            slot: 0,
            expected: None,
            replacement: Some(prize),
        };
        let stale = SlotEdit {
            slot: 1,
            expected: Some(one),
            replacement: None,
        };
        assert_eq!(api::commit_slots(target, &[award, stale])?, Some(1));
        assert_eq!(api::inventory_slot(player, 0)?.count, 0);
        assert_eq!(
            api::commit_slots(target, &[award, award]),
            Err(Status::INVALID)
        );
        assert_eq!(api::commit_slots(target, &[award])?, None);
        assert_eq!(api::commit_slots(target, &[award])?, Some(0));
        let plan = bamboo_wasm::TaskPlan {
            kind: bamboo_wasm::task::PLAYER,
            period: 2,
            delay: 3,
            dimension: 0,
            chunk_x: 0,
            chunk_z: 0,
            id: here.uuid,
        };
        let skipped = api::schedule(plan, 0)?;
        assert!(api::cancel_task(skipped)?);
        assert!(!api::cancel_task(skipped)?);
        self.timer = api::schedule(plan, 42)?;
        Ok(())
    }

    fn on_task(&mut self, player: u64, user: u64) -> Result<(), Status> {
        assert_eq!(user, 42);
        self.runs += 1;
        api::set_inventory_slot(
            player,
            1,
            bamboo_wasm::Item {
                id: self.diamond,
                count: self.runs,
            },
        )?;
        if self.runs == 3 {
            assert!(api::cancel_task(self.timer)?);
        }
        Ok(())
    }
}

bamboo_wasm::export!(Inspection);
