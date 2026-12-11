//! 区域保护和跟随玩家的延时任务。 / Protected box and a delayed task that follows its player.
use bamboo_plugin::{Api, Event, EventData, Logger, Plugin, Registrar, Status, abi, export_plugin};
use std::{fs, io, sync::OnceLock};

/// 出生点保护示例的静态登记入口。 / Static entry for the spawn protection example.
#[cfg(feature = "static-registration")]
#[path = "../examples/spawn_guard/plugin.rs"]
pub mod spawn_guard;

/// 实体规则示例的静态登记入口。 / Static entry for the entity rules example.
#[cfg(feature = "static-registration")]
#[path = "../examples/entity_rules/plugin.rs"]
pub mod entity_rules;

/// 领地保护示例的静态登记入口。 / Static entry for the land claims example.
#[cfg(feature = "static-registration")]
#[path = "../examples/claims/plugin.rs"]
pub mod claims;

struct Protected {
    dimension: u64,
    min: [i32; 3],
    max: [i32; 3],
}
impl Protected {
    fn read(table: &toml::Table) -> Result<Self, Status> {
        let corner = |key: &str| -> Result<[i32; 3], Status> {
            let values = table
                .get(key)
                .and_then(|v| v.as_array())
                .ok_or(Status::INVALID)?;
            let [x, y, z] = values.as_slice() else {
                return Err(Status::INVALID);
            };
            let integer = |v: &toml::Value| {
                v.as_integer()
                    .and_then(|n| i32::try_from(n).ok())
                    .ok_or(Status::INVALID)
            };
            Ok([integer(x)?, integer(y)?, integer(z)?])
        };
        let min = corner("min")?;
        let max = corner("max")?;
        if min.iter().zip(max).any(|(&lo, hi)| lo > hi) {
            return Err(Status::INVALID);
        }
        let dimension = match table.get("dimension").map(|v| v.as_str()) {
            None | Some(Some("minecraft:overworld")) => 0,
            Some(Some("minecraft:the_nether")) => 1,
            Some(Some("minecraft:the_end")) => 2,
            _ => return Err(Status::INVALID),
        };
        Ok(Self {
            dimension,
            min,
            max,
        })
    }
    fn contains(&self, dim: u64, pos: abi::BlockPos) -> bool {
        dim == self.dimension
            && [pos.x, pos.y, pos.z]
                .into_iter()
                .enumerate()
                .all(|(i, n)| (self.min[i]..=self.max[i]).contains(&n))
    }
}

struct Guard {
    log: Logger,
    api: Api,
    protected: Option<Protected>,
    mark_name: String,
    mark: OnceLock<abi::Handle>,
    panic_on_enable: bool,
}

impl Plugin for Guard {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        let log = registrar.logger();
        log.log(abi::LOG_INFO, "guard loaded");
        let config = match fs::read_to_string(registrar.plugin_dir().join("config.toml")) {
            Ok(text) => text.parse::<toml::Table>().map_err(|_| Status::INVALID)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => toml::Table::new(),
            Err(_) => return Err(Status::INVALID),
        };
        let panic_on_enable = config
            .get("panic_on_enable")
            .map(|v| v.as_bool().ok_or(Status::INVALID))
            .transpose()?
            .unwrap_or(false);
        let protected = config
            .get("box")
            .map(|v| Protected::read(v.as_table().ok_or(Status::INVALID)?))
            .transpose()?;
        let mark_name = config
            .get("mark_block")
            .map(|v| v.as_str().ok_or(Status::INVALID))
            .transpose()?
            .unwrap_or("minecraft:gold_block")
            .to_owned();
        for kind in [abi::PLAYER_JOIN, abi::BLOCK_BREAK, abi::BLOCK_PLACE] {
            registrar.event(kind, abi::NORMAL, true, 0)?;
        }
        registrar.command("hello", 0, 0)?;
        registrar.command("guard", 0, 1)?;
        Ok(Self {
            log,
            api: registrar.api(),
            protected,
            mark_name,
            mark: OnceLock::new(),
            panic_on_enable,
        })
    }
    fn on_enable(&self) -> Status {
        assert!(!self.panic_on_enable, "guard panic_on_enable");
        let mark = match self.api.find_block(&self.mark_name) {
            Ok(b) => b,
            Err(s) => return s,
        };
        if self.mark.set(mark).is_err() {
            return Status::INVALID;
        }
        self.log.log(abi::LOG_INFO, "guard enabled");
        Status::OK
    }
    fn on_disable(&self) -> Status {
        self.log.log(abi::LOG_INFO, "guard disabled");
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        match event.data {
            EventData::Join => self.api.message(
                event.player,
                &format!("Welcome, {}!", self.api.player_name(event.player)?),
            ),
            EventData::Break(dim, pos, _) | EventData::Place(dim, pos, _, _)
                if self
                    .protected
                    .as_ref()
                    .is_some_and(|b| b.contains(dim, pos)) =>
            {
                event.set_cancelled(true);
                self.api.message(event.player, "This block is protected.")
            }
            _ => Ok(()),
        }
    }
    fn on_command(&self, player: abi::Handle, args: &str, command: u64) -> Result<(), Status> {
        if player == 0 {
            self.log.log(abi::LOG_INFO, "This command needs a player.");
            return Ok(());
        }
        match (command, args.trim()) {
            (0, _) => self.api.message(player, "Hello!"),
            (1, "mark") => self.api.run_on_player(self.api.player(player)?.uuid, 20, 0),
            _ => self.api.message(player, "Usage: /guard mark"),
        }
    }
    fn on_task(&self, player: abi::Handle, _: u64) -> Result<(), Status> {
        let info = self.api.player(player)?;
        let pos = abi::BlockPos {
            x: info.x.floor() as i32,
            y: (info.y.floor() as i32).saturating_sub(1),
            z: info.z.floor() as i32,
        };
        match self.api.write_block(
            info.dimension,
            pos,
            *self.mark.get().ok_or(Status::INVALID)?,
        ) {
            Err(Status::NOT_OWNED) => Ok(()),
            status => status,
        }
    }
}
export_plugin!(Guard, static_when = feature = "static-registration");
