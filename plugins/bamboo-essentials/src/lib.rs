//! Personal homes and return trips for Bamboo.

mod homes;
mod requests;

use std::{collections::HashMap, sync::Mutex};

use abi::Handle;
use bamboo_plugin::{
    Api, Compound, DataTarget, Event, PersistentKey, Plugin, Registrar, Status, Tag, abi,
    export_plugin,
};

use homes::{BACK, Homes};
use requests::{ACCEPT, ASK, CANCEL, DENY, Requests, TOGGLE, Visit};
const SET_HOME: u64 = 1;
const GO_HOME: u64 = 2;
const DEL_HOME: u64 = 3;
const GO_BACK: u64 = 4;
const LIST_HOMES: u64 = 5;
const DIMENSIONS: [&str; 3] = [
    "minecraft:overworld",
    "minecraft:the_nether",
    "minecraft:the_end",
];

// Save a block, not a fractional position straddling two blocks. A centred
// destination only needs one column of headroom and one chunk ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    dimension: Handle,
    x: i32,
    y: i32,
    z: i32,
}

impl Place {
    fn checked(dimension: Handle, x: i32, y: i32, z: i32) -> Option<Self> {
        let height = match dimension {
            0 => -63..319,
            1 | 2 => 1..255,
            _ => return None,
        };
        let edge = -29_999_984..29_999_984;
        (edge.contains(&x) && edge.contains(&z) && height.contains(&y)).then_some(Self {
            dimension,
            x,
            y,
            z,
        })
    }

    fn here(p: abi::PlayerInfo) -> Option<Self> {
        if !p.x.is_finite() || !p.y.is_finite() || !p.z.is_finite() {
            return None;
        }
        Self::checked(
            p.dimension,
            p.x.floor() as i32,
            p.y.floor() as i32,
            p.z.floor() as i32,
        )
    }

    fn encode(self) -> Compound {
        vec![
            (
                "world".into(),
                Tag::String(DIMENSIONS[self.dimension as usize].into()),
            ),
            ("x".into(), Tag::Int(self.x)),
            ("y".into(), Tag::Int(self.y)),
            ("z".into(), Tag::Int(self.z)),
        ]
    }

    fn decode(tag: &Compound) -> Option<Self> {
        let field = |key| tag.iter().find(|(k, _)| k == key).map(|(_, v)| v);
        let (Tag::String(name), Tag::Int(x), Tag::Int(y), Tag::Int(z)) =
            (field("world")?, field("x")?, field("y")?, field("z")?)
        else {
            return None;
        };
        let dim = DIMENSIONS.iter().position(|d| *d == name)?;
        Self::checked(dim as Handle, *x, *y, *z)
    }

    fn destination(self) -> abi::Location {
        abi::Location {
            dimension: self.dimension,
            x: self.x as f64 + 0.5,
            y: self.y as f64,
            z: self.z as f64 + 0.5,
        }
    }

    fn label(self) -> String {
        let world = ["主世界", "下界", "末地"][self.dimension as usize];
        format!("{world} {} {} {}", self.x, self.y, self.z)
    }

    fn clear(self, api: Api) -> Result<bool, Status> {
        let name = |y| {
            let pos = abi::BlockPos {
                x: self.x,
                y,
                z: self.z,
            };
            api.block_name(api.read_block(self.dimension, pos)?)
        };
        for y in [self.y, self.y + 1] {
            if !matches!(name(y)?.as_str(), "minecraft:air" | "minecraft:cave_air") {
                return Ok(false);
            }
        }
        // The SDK exposes block names, not collision shapes. Fail closed on
        // unfamiliar surfaces instead of guessing that all non-air is solid.
        let ground = name(self.y - 1)?;
        let Some(block) = ground.strip_prefix("minecraft:") else {
            return Ok(false);
        };
        Ok(matches!(
            block,
            "grass_block"
                | "dirt"
                | "coarse_dirt"
                | "rooted_dirt"
                | "podzol"
                | "mycelium"
                | "stone"
                | "smooth_stone"
                | "cobblestone"
                | "mossy_cobblestone"
                | "granite"
                | "andesite"
                | "diorite"
                | "deepslate"
                | "cobbled_deepslate"
                | "tuff"
                | "sand"
                | "red_sand"
                | "gravel"
                | "sandstone"
                | "red_sandstone"
                | "snow_block"
                | "clay"
                | "obsidian"
                | "bedrock"
                | "glass"
                | "terracotta"
                | "bricks"
                | "netherrack"
                | "blackstone"
                | "end_stone"
                | "quartz_block"
                | "iron_block"
                | "gold_block"
                | "diamond_block"
                | "emerald_block"
        ) || [
            "_planks",
            "_log",
            "_wood",
            "_bricks",
            "_concrete",
            "_terracotta",
            "_wool",
            "_ore",
            "_stained_glass",
        ]
        .iter()
        .any(|suffix| block.ends_with(suffix)))
    }
}

#[derive(Clone, Copy)]
enum Stage {
    Check { tries: u8 },
    Depart,
    Arrive { from: Option<Place> },
}

#[derive(Clone, Copy)]
struct Trip {
    owner: abi::Uuid,
    visit: Option<Visit>,
    to: Place,
    ticket: Handle,
    stage: Stage,
}

struct Essentials {
    api: Api,
    requests: Mutex<Requests>,
    // Only one live operation per connection. The host calls either on_task
    // or on_retired, never both. Never hold this lock while calling the host.
    trips: Mutex<HashMap<Handle, Trip>>,
}

impl Essentials {
    fn start_trip(
        &self,
        who: Handle,
        owner: abi::Uuid,
        to: Place,
        visit: Option<Visit>,
    ) -> Result<(), Status> {
        let Ok(ticket) = self
            .api
            .acquire_chunk_ticket(to.dimension, to.x >> 4, to.z >> 4)
        else {
            return self.api.message(who, "暂时无法加载目的地。");
        };
        self.schedule(
            who,
            Trip {
                owner,
                visit,
                to,
                ticket,
                stage: Stage::Check { tries: 0 },
            },
        )
    }

    fn release(&self, who: Handle) -> Result<(), Status> {
        let trip = self.trips.lock().unwrap().remove(&who);
        if let Some(trip) = trip {
            self.api.release_chunk_ticket(trip.ticket)?;
        }
        Ok(())
    }

    fn finish(&self, who: Handle, text: &str) -> Result<(), Status> {
        self.release(who)?;
        self.api.message(who, text)
    }

    fn schedule(&self, who: Handle, trip: Trip) -> Result<(), Status> {
        // A quit can race with the check on a distant island. Only the
        // original command may create a trip; callbacks never recreate one.
        {
            let mut trips = self.trips.lock().unwrap();
            if matches!(trip.stage, Stage::Check { tries: 0 }) {
                trips.insert(who, trip);
            } else if let Some(current) = trips.get_mut(&who)
                && current.ticket == trip.ticket
            {
                current.stage = trip.stage;
            } else {
                return Ok(());
            }
        }
        // request_teleport transfers control to the host. A TPA is revocable
        // up to this hand-off, not after the host has committed the movement.
        if let Some(visit) = trip.visit
            && !self.requests.lock().unwrap().valid(visit)
        {
            return self.finish(who, "玩家已离线或状态改变，传送已取消。");
        }
        let to = trip.to;
        let result = match (trip.stage, trip.visit) {
            (Stage::Check { .. }, Some(visit)) => self.api.run_on_player(visit.host.uuid(), 1, who),
            (Stage::Check { tries }, None) => self.api.run_at(
                to.dimension,
                to.x >> 4,
                to.z >> 4,
                if tries == 0 { 1 } else { 5 },
                who,
            ),
            (Stage::Depart, _) => self.api.run_on_player(trip.owner, 1, who),
            (Stage::Arrive { .. }, _) => {
                self.api
                    .request_teleport(who, to.destination(), 0.0, 0.0, who)
            }
        };
        if result.is_err() {
            return self.finish(who, "传送请求未被接受，请稍后再试。");
        }
        Ok(())
    }
}

impl Plugin for Essentials {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [
            abi::PLAYER_JOIN,
            abi::PLAYER_QUIT,
            abi::PLAYER_DEATH,
            abi::PLAYER_RESPAWN,
        ] {
            reg.event(kind, abi::NORMAL, false, 0)?;
        }
        reg.monitor(abi::CHANGE_GAME_MODE, true, 0)?;
        for (name, id) in [
            ("sethome", SET_HOME),
            ("home", GO_HOME),
            ("delhome", DEL_HOME),
            ("back", GO_BACK),
            ("homes", LIST_HOMES),
            ("tpa", ASK),
            ("tpaccept", ACCEPT),
            ("tpdeny", DENY),
            ("tpacancel", CANCEL),
            ("tpatoggle", TOGGLE),
        ] {
            reg.command(name, 0, id)?;
        }
        Ok(Self {
            api: reg.api(),
            trips: Mutex::default(),
            requests: Mutex::default(),
        })
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let who = event.player;
        match event.data {
            bamboo_plugin::EventData::Join => {
                if let (Ok(name), Ok(info)) = (self.api.player_name(who), self.api.player(who)) {
                    // Only the owning island reads this player's persistent data.
                    let receiving = requests::receiving(self.api, who);
                    self.requests
                        .lock()
                        .unwrap()
                        .join(who, name, info, receiving.unwrap_or(false));
                    if receiving.is_err() {
                        let _ = self.api.message(who, requests::INVALID_PREFERENCE);
                    }
                }
            }
            bamboo_plugin::EventData::Quit => {
                self.requests.lock().unwrap().leave(who);
                self.release(who)?;
            }
            bamboo_plugin::EventData::PlayerDeath(_) => {
                self.requests.lock().unwrap().status(who, Some(true), None)
            }
            bamboo_plugin::EventData::PlayerRespawn(_) => {
                self.requests.lock().unwrap().status(who, Some(false), None)
            }
            _ => {}
        }
        Ok(())
    }

    fn on_monitor(&self, event: &Event<'_>, _: u64) -> Result<(), Status> {
        if let bamboo_plugin::EventData::ChangeGameMode(change) = event.data {
            self.requests
                .lock()
                .unwrap()
                .status(event.player, None, Some(change.proposed == 3));
        }
        Ok(())
    }

    fn on_command(&self, who: Handle, args: &str, action: u64) -> Result<(), Status> {
        let api = self.api;
        if who == 0 {
            return Ok(());
        }
        let name = args.trim();
        if action == TOGGLE {
            return self.toggle_requests(who, name);
        }
        if matches!(action, ASK | ACCEPT | DENY | CANCEL) {
            return self.tpa(action, who, name);
        }
        if !name.is_empty() {
            if matches!(action, LIST_HOMES | GO_BACK) {
                return api.message(who, "这条命令不接受参数，只能操作自己的位置。");
            }
            if !homes::valid_name(name) {
                return api.message(who, "家的名字限 1–24 个字母、汉字、数字、短横线或下划线。");
            }
        }
        let target = DataTarget::player(who);
        let homes = Homes { api, target };
        if action == LIST_HOMES {
            return match homes.list() {
                Ok(text) => api.message(who, &text),
                Err(reason) => api.message(who, reason),
            };
        }
        if self.trips.lock().unwrap().contains_key(&who) {
            return api.message(who, "上一次传送还没结束。");
        }
        let player = api.player(who)?;
        if action == DEL_HOME {
            if let Err(reason) = homes.change(name, None) {
                return api.message(who, reason);
            }
            return if name.is_empty() {
                api.message(who, "已删除家。")
            } else {
                api.message(who, &format!("已删除家「{name}」。"))
            };
        }
        if player.game_mode == 3 || api.health(who)? <= 0.0 {
            return api.message(who, "请先退出旁观模式或重生。");
        }
        if action == SET_HOME {
            let Some(place) = Place::here(player).filter(|p| p.clear(api) == Ok(true)) else {
                return api.message(
                    who,
                    "请站在平整的地面上，脚下要有支撑，身边要留出两格空气。",
                );
            };
            if let Err(reason) = homes.change(name, Some(place)) {
                return api.message(who, reason);
            }
            let command = if name.is_empty() {
                "/home".to_owned()
            } else {
                format!("/home {name}")
            };
            return api.message(
                who,
                &format!("已设置家：{}。输入 {command} 返回。", place.label()),
            );
        }
        let to = match action {
            GO_HOME => match homes.destination(name) {
                Ok(to) => to,
                Err(reason) => return api.message(who, reason),
            },
            GO_BACK => match BACK.get(api, target) {
                Ok(Some(tag)) => {
                    let Some(to) = Place::decode(&tag) else {
                        return api.message(who, "存档里的位置无效。");
                    };
                    to
                }
                Ok(None) => {
                    return api.message(who, "还没有返回点。使用 /home 后可用 /back 返回。");
                }
                Err(_) => return api.message(who, "未能读取存档里的位置。"),
            },
            _ => return Ok(()),
        };
        self.start_trip(who, player.uuid, to, None)
    }

    fn on_task(&self, player: Handle, who: u64) -> Result<(), Status> {
        let Some(trip) = self.trips.lock().unwrap().get(&who).copied() else {
            return Ok(());
        };
        match trip.stage {
            Stage::Check { .. } => {
                if let Some(visit) = trip.visit
                    && !self.host_ready(visit, player, trip.to)
                {
                    return self.finish(who, "对方已移动或状态改变，传送已取消。");
                }
                match trip.to.clear(self.api) {
                    Ok(true) => (),
                    Err(Status::NOT_OWNED) => return self.on_retired(who),
                    _ => return self.finish(who, "目的地被挡住或没有安全的落脚处，已取消传送。"),
                }
                self.schedule(
                    who,
                    Trip {
                        stage: Stage::Depart,
                        ..trip
                    },
                )
            }
            Stage::Depart => {
                let Ok(info) = self.api.player(player) else {
                    return self.finish(who, "传送已取消。");
                };
                if player != who
                    || info.game_mode == 3
                    || !self.api.health(player).is_ok_and(|h| h > 0.0)
                    || (info.uuid.high, info.uuid.low) != (trip.owner.high, trip.owner.low)
                {
                    return self.finish(who, "传送已取消。");
                }
                let here = Place::here(info);
                if here == Some(trip.to) {
                    return self.finish(who, "你已经在这里了。");
                }
                // Do not strand a player just because the origin is unsafe.
                // Check on the source island while it still owns the player.
                let from = here.filter(|place| place.clear(self.api) == Ok(true));
                self.schedule(
                    who,
                    Trip {
                        stage: Stage::Arrive { from },
                        ..trip
                    },
                )
            }
            Stage::Arrive { from } => {
                if player != who {
                    return self.finish(who, "传送已取消。");
                }
                let Some(from) = from else {
                    return self.finish(who, "已到达。出发点不适合落脚，已保留原返回点。");
                };
                if BACK
                    .set(self.api, DataTarget::player(who), &from.encode())
                    .is_err()
                {
                    return self.finish(who, "已到达，但未能保存返回点。");
                }
                self.finish(who, "已到达。输入 /back 返回出发点。")
            }
        }
    }

    fn on_retired(&self, who: u64) -> Result<(), Status> {
        let Some(trip) = self.trips.lock().unwrap().get(&who).copied() else {
            return Ok(());
        };
        if trip.visit.is_none()
            && let Stage::Check { tries } = trip.stage
            && tries < 20
        {
            return self.schedule(
                who,
                Trip {
                    stage: Stage::Check { tries: tries + 1 },
                    ..trip
                },
            );
        }
        self.finish(who, "传送取消或超时，原返回点不变。")
    }
}

export_plugin!(Essentials, static_when = test);

#[cfg(test)]
mod tests;
