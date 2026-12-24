//! 区域保护和跟随玩家的延时任务，和原生示例 `guard` 行为相同。
//! Protected box and a delayed task that follows its player, matching the native `guard`.
use bamboo_wasm::{
    BlockPos, Event, EventData, Manifest, Plugin, Registrar, Status, api, kind, log, priority,
};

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
    fn contains(&self, dimension: u64, pos: BlockPos) -> bool {
        dimension == self.dimension
            && [pos.x, pos.y, pos.z]
                .into_iter()
                .enumerate()
                .all(|(i, n)| (self.min[i]..=self.max[i]).contains(&n))
    }
}

struct Guard {
    protected: Option<Protected>,
    mark_name: String,
    // 每个实例各自缓存，第一次用到时才查。 / Cached per instance on first use.
    mark: Option<u64>,
}

impl Plugin for Guard {
    const MANIFEST: Manifest = Manifest::new("guard", "1.0.0")
        .name("Guard")
        .description("Protects a configured box and marks the block under a player.")
        .pooled();

    fn load(config: &str, registrar: &Registrar) -> Result<Self, Status> {
        api::log(log::INFO, "guard loaded");
        let config = config.parse::<toml::Table>().map_err(|_| Status::INVALID)?;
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
        for kind in [kind::PLAYER_JOIN, kind::BLOCK_BREAK, kind::BLOCK_PLACE] {
            registrar.event(kind, priority::NORMAL, true, 0)?;
        }
        registrar.command("hello", 0, 0)?;
        registrar.command("guard", 0, 1)?;
        Ok(Self {
            protected,
            mark_name,
            mark: None,
        })
    }
    fn enable(&mut self) -> Result<(), Status> {
        // 名字写错时在启用阶段就报出来。 / Report a wrong block name at enable time.
        api::find_block(&self.mark_name)?;
        api::log(log::INFO, "guard enabled");
        Ok(())
    }
    fn disable(&mut self) -> Result<(), Status> {
        api::log(log::INFO, "guard disabled");
        Ok(())
    }
    fn on_event(&mut self, event: &mut Event, _: u64) -> Result<(), Status> {
        let (dimension, pos) = match &event.data {
            EventData::PlayerJoin(_) => {
                let name = api::player_name(event.player)?;
                return api::message(event.player, &format!("Welcome, {name}!"));
            }
            EventData::BlockBreak(e) => (e.dimension, e.pos),
            EventData::BlockPlace(e) => (e.dimension, e.pos),
            _ => return Ok(()),
        };
        if self
            .protected
            .as_ref()
            .is_some_and(|b| b.contains(dimension, pos))
        {
            event.set_cancelled(true);
            api::message(event.player, "This block is protected.")?;
        }
        Ok(())
    }
    fn on_command(&mut self, player: u64, arguments: &str, command: u64) -> Result<(), Status> {
        if player == 0 {
            api::log(log::INFO, "This command needs a player.");
            return Ok(());
        }
        match (command, arguments.trim()) {
            (0, _) => api::message(player, "Hello!"),
            (1, "mark") => api::run_on_player(api::player(player)?.uuid, 20, 0),
            _ => api::message(player, "Usage: /guard mark"),
        }
    }
    fn on_task(&mut self, player: u64, _: u64) -> Result<(), Status> {
        let info = api::player(player)?;
        let pos = BlockPos {
            x: info.x.floor() as i32,
            y: (info.y.floor() as i32).saturating_sub(1),
            z: info.z.floor() as i32,
        };
        let mark = match self.mark {
            Some(mark) => mark,
            None => *self.mark.insert(api::find_block(&self.mark_name)?),
        };
        match api::write_block(info.dimension, pos, mark) {
            Err(Status::NOT_OWNED) => Ok(()),
            status => status,
        }
    }
}

bamboo_wasm::export!(Guard);
