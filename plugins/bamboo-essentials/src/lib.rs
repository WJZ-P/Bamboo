//! Personal homes and return trips for Bamboo.

use std::{collections::HashMap, sync::Mutex};

use abi::Handle;
use bamboo_plugin::{
    Api, Compound, DataTarget, Event, PersistentKey, Plugin, Registrar, Status, Tag, abi,
    export_plugin,
};

const HOME: PersistentKey<Compound> = PersistentKey::new("home");
const BACK: PersistentKey<Compound> = PersistentKey::new("back");
const SET_HOME: u64 = 1;
const GO_HOME: u64 = 2;
const DEL_HOME: u64 = 3;
const GO_BACK: u64 = 4;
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
    to: Place,
    ticket: Handle,
    stage: Stage,
}

struct Essentials {
    api: Api,
    // Only one live operation per connection. The host calls either on_task
    // or on_retired, never both. Never hold this lock while calling the host.
    trips: Mutex<HashMap<Handle, Trip>>,
}

impl Essentials {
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
        let to = trip.to;
        let result = match trip.stage {
            Stage::Check { tries } => self.api.run_at(
                to.dimension,
                to.x >> 4,
                to.z >> 4,
                if tries == 0 { 1 } else { 5 },
                who,
            ),
            Stage::Depart => self.api.run_on_player(trip.owner, 1, who),
            Stage::Arrive { .. } => self
                .api
                .request_teleport(who, to.destination(), 0.0, 0.0, who),
        };
        if result.is_err() {
            return self.finish(who, "传送请求未被接受，请稍后再试。");
        }
        Ok(())
    }
}

impl Plugin for Essentials {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::PLAYER_QUIT, abi::NORMAL, false, 0)?;
        for (name, id) in [
            ("sethome", SET_HOME),
            ("home", GO_HOME),
            ("delhome", DEL_HOME),
            ("back", GO_BACK),
        ] {
            reg.command(name, 0, id)?;
        }
        Ok(Self {
            api: reg.api(),
            trips: Mutex::default(),
        })
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        self.release(event.player)
    }

    fn on_command(&self, who: Handle, args: &str, action: u64) -> Result<(), Status> {
        let api = self.api;
        if who == 0 {
            return Ok(());
        }
        if !args.trim().is_empty() {
            return api.message(who, "这条命令不接受参数，只能操作自己的位置。");
        }
        if self.trips.lock().unwrap().contains_key(&who) {
            return api.message(who, "上一次传送还没结束。");
        }
        let player = api.player(who)?;
        let target = DataTarget::player(who);
        if action == DEL_HOME {
            if !HOME.has(api, target)? {
                return api.message(who, "你还没有设置家。");
            }
            HOME.remove(api, target)?;
            return api.message(who, "已删除家。");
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
            if HOME.set(api, target, &place.encode()).is_err() {
                return api.message(who, "未能保存家，请检查玩家存档。");
            }
            return api.message(
                who,
                &format!(
                    "已设置家：{} {} {}。输入 /home 返回。",
                    place.x, place.y, place.z
                ),
            );
        }
        let (key, missing) = match action {
            GO_HOME => (HOME, "请先用 /sethome 设置家。"),
            GO_BACK => (BACK, "还没有返回点。使用 /home 后可用 /back 返回。"),
            _ => return Ok(()),
        };
        let tag = match key.get(api, target) {
            Ok(Some(tag)) => tag,
            Ok(None) => return api.message(who, missing),
            Err(_) => return api.message(who, "未能读取存档里的位置。"),
        };
        let Some(to) = Place::decode(&tag) else {
            return api.message(who, "存档里的位置无效。");
        };
        let Ok(ticket) = api.acquire_chunk_ticket(to.dimension, to.x >> 4, to.z >> 4) else {
            return api.message(who, "暂时无法加载目的地。");
        };
        self.schedule(
            who,
            Trip {
                owner: player.uuid,
                to,
                ticket,
                stage: Stage::Check { tries: 0 },
            },
        )
    }

    fn on_task(&self, player: Handle, who: u64) -> Result<(), Status> {
        let Some(trip) = self.trips.lock().unwrap().get(&who).copied() else {
            return Ok(());
        };
        match trip.stage {
            Stage::Check { .. } => {
                if trip.to.clear(self.api) != Ok(true) {
                    return self.finish(who, "目的地被挡住或没有安全的落脚处，已取消传送。");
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
        if let Stage::Check { tries } = trip.stage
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
